#!/usr/bin/env python3
"""Offline acceptance packager tests: never query identity or sign an app."""

import contextlib
import datetime as dt
import io
import importlib.util
from pathlib import Path
import plistlib
import tempfile
import unittest
from unittest import mock

spec = importlib.util.spec_from_file_location("acceptance_build", Path(__file__).with_name("build.py"))
b = importlib.util.module_from_spec(spec)
spec.loader.exec_module(b)

TEAM = "TEAM000001"
APP = "example.otto-acceptance"
GROUP = TEAM + ".otto-session-acceptance"


def fixture():
    return {
        "TeamIdentifier": [TEAM], "Platform": ["OSX"],
        "ExpirationDate": dt.datetime(2040, 1, 1), "ProvisionsAllDevices": True,
        "DeveloperCertificates": [b"offline synthetic certificate"],
        "Entitlements": {"com.apple.application-identifier": TEAM + "." + APP,
                         "com.apple.developer.team-identifier": TEAM,
                         "keychain-access-groups": [GROUP], "get-task-allow": False},
    }


class ProfileTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.primary = Path(scratch.name).resolve()
        self.checkout = self.primary / '.worktree' / 'test-feature'
        self.checkout.mkdir(parents=True)
        self.build_root = self.primary / 'build-encrypted-sessions'
        self.build_root.mkdir()
        patch = mock.patch.object(b, 'ROOT', self.checkout)
        patch.start()
        self.addCleanup(patch.stop)

    def test_valid_fixture_parses_real_plist_validator(self):
        profile = plistlib.loads(plistlib.dumps(fixture()))
        ent, certs = b.validate_profile(profile, APP, GROUP)
        self.assertEqual(ent["keychain-access-groups"], [GROUP])
        self.assertFalse(ent["get-task-allow"])
        self.assertEqual(certs, fixture()["DeveloperCertificates"])

    def reject(self, update, *, bundle=APP, group=GROUP):
        profile = fixture()
        update(profile)
        with self.assertRaises(b.Rejected):
            b.validate_profile(plistlib.loads(plistlib.dumps(profile)), bundle, group)

    def test_wildcard_application(self):
        self.reject(lambda p: p["Entitlements"].update({"com.apple.application-identifier": TEAM + ".*"}))

    def test_debug_profile(self):
        self.reject(lambda p: p["Entitlements"].update({"get-task-allow": True}))

    def test_adhoc_profile(self):
        self.reject(lambda p: p.update({"ProvisionedDevices": ["synthetic-device"]}))

    def test_not_distributable(self):
        self.reject(lambda p: p.update({"ProvisionsAllDevices": False}))

    def test_permission_claim(self):
        self.reject(lambda p: p["Entitlements"].update({"com.apple.security.network.client": True}))

    def test_multiple_groups(self):
        self.reject(lambda p: p["Entitlements"].update({"keychain-access-groups": [GROUP, TEAM + ".other"]}))

    def test_group_suffix_and_team(self):
        self.reject(lambda p: None, group=TEAM + ".unrelated")
        self.reject(lambda p: None, group="OTHER0001.otto-session-acceptance")

    def test_expired(self):
        self.reject(lambda p: p.update({"ExpirationDate": dt.datetime(2001, 1, 1)}))

    def test_invalid_platform(self):
        self.reject(lambda p: p.update({"Platform": ["iOS"]}))

    def test_missing_cert(self):
        self.reject(lambda p: p.update({"DeveloperCertificates": []}))

    def test_decoder_path_and_failure_sanitized(self):
        with tempfile.TemporaryDirectory() as temp, mock.patch.object(b, "run") as run:
            path = Path(temp) / "profile"
            run.return_value = plistlib.dumps(fixture())
            self.assertEqual(b.validate_profile(b.decode_profile(path), APP, GROUP)[1], fixture()["DeveloperCertificates"])
            self.assertEqual(run.call_args.args[0], ["openssl", "cms", "-verify", "-inform", "DER", "-in", str(path)])
            run.return_value = b"not a plist; private material"
            with self.assertRaisesRegex(b.Rejected, "invalid provisioning profile") as error:
                b.decode_profile(path)
            self.assertNotIn("private material", str(error.exception))

    def test_cli_preflight_rejects_mismatched_team_without_signing(self):
        with tempfile.TemporaryDirectory(dir=self.build_root) as temp:
            directory = Path(temp)
            profile = directory / "synthetic.mobileprovision"
            profile.write_bytes(b"synthetic-not-a-real-profile")
            args = ["preflight", "--bundle-id", APP, "--access-group", GROUP,
                    "--output", str(directory / "Acceptance.app")]
            env = {"OTTO_MACOS_SIGNING_IDENTITY": "Developer ID Application: Synthetic (WRONG00001)",
                   "OTTO_MACOS_PROVISIONING_PROFILE": str(profile)}
            with mock.patch.object(b.sys, "platform", "darwin"), mock.patch.dict(b.os.environ, env), \
                    mock.patch.object(b, "decode_profile", return_value=fixture()), \
                    mock.patch.object(b, "build") as sign, contextlib.redirect_stderr(io.StringIO()) as stderr:
                self.assertEqual(b.main(args), 1)
                sign.assert_not_called()
                self.assertIn("mismatch", stderr.getvalue())
                self.assertNotIn("Synthetic", stderr.getvalue())

    def test_packager_compiles_state_machine_not_test_runner(self):
        with tempfile.TemporaryDirectory(dir=self.build_root) as temp:
            directory = Path(temp)
            profile = directory / "synthetic.mobileprovision"
            profile.write_bytes(b"synthetic profile; no real signing")

            def command(command, **kwargs):
                if command[:4] == ["codesign", "-d", "--entitlements", ":-"]:
                    return plistlib.dumps({})
                if command[:2] == ["codesign", "-d"] and command[2].startswith("--extract-certificates="):
                    Path(command[2].split("=", 1)[1] + "0").write_bytes(b"synthetic certificate")
                return b""

            with mock.patch.object(b, "run", side_effect=command) as run, \
                    mock.patch.object(b.platform, "machine", return_value="arm64"):
                b.build(directory / "Acceptance.app", profile, "unused synthetic identity", APP,
                        {}, [b"synthetic certificate"])
            compiler = run.call_args_list[0].args[0]
            sources = [Path(argument).name for argument in compiler if argument.endswith(".swift")]
            self.assertEqual(sources, ["AcceptanceState.swift", "KeyStore.swift", "main.swift"])
            self.assertNotIn("StateTests.swift", sources)
            self.assertTrue((directory / "Acceptance.app/Contents/Info.plist").is_file())

    def test_output_prevents_overwrite_hidden_and_symlink(self):
        with self.assertRaises(b.Rejected):
            b.validated_output(str(self.checkout / 'test.app'))
        with tempfile.TemporaryDirectory(dir=self.build_root) as temp:
            parent = Path(temp)
            # TemporaryDirectory's random name can be hidden only if requested.
            output = parent / "Acceptance.app"
            self.assertEqual(b.validated_output(str(output)), output)
            output.mkdir()
            with self.assertRaises(b.Rejected):
                b.validated_output(str(output))
            with self.assertRaises(b.Rejected):
                b.validated_output(str(parent / ".secret.app"))
            link = parent / "link"
            link.symlink_to(parent, target_is_directory=True)
            with self.assertRaises(b.Rejected):
                b.validated_output(str(link / "new.app"))


if __name__ == "__main__":
    unittest.main()
