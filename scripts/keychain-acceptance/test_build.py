#!/usr/bin/env python3
"""Offline packager tests: synthetic claims only; never query identities or sign."""

import contextlib
import datetime as dt
import io
import importlib.util
import os
from pathlib import Path
import plistlib
import subprocess
import sys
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
        self.build_root = self.checkout / 'target' / 'keychain-acceptance'
        self.build_root.mkdir(parents=True)
        patch = mock.patch.object(b, 'ROOT', self.checkout)
        patch.start()
        self.addCleanup(patch.stop)

    def claims(self, profile):
        return b.validate_profile(plistlib.loads(plistlib.dumps(profile)), APP, GROUP)

    def test_valid_fixture_parses_real_plist_validator(self):
        ent, certs = self.claims(fixture())
        self.assertEqual(ent["keychain-access-groups"], [GROUP])
        self.assertIs(ent["get-task-allow"], False)
        self.assertEqual(certs, fixture()["DeveloperCertificates"])

    def reject(self, update, *, bundle=APP, group=GROUP):
        profile = fixture()
        update(profile)
        with self.assertRaises(b.Rejected):
            b.validate_profile(plistlib.loads(plistlib.dumps(profile)), bundle, group)

    def test_application_identity_stays_explicit(self):
        for value in (TEAM + ".*", TEAM + ".other", APP, True, [TEAM + "." + APP]):
            with self.subTest(value=value):
                self.reject(lambda p: p["Entitlements"].update({"com.apple.application-identifier": value}))
        self.reject(lambda p: p["Entitlements"].update({"application-identifier": TEAM + "." + APP}))

    def test_exact_and_team_wildcard_allowlists_narrow_to_one_group(self):
        for groups in ([GROUP], [TEAM + ".*"], ["com.apple.token", TEAM + ".*"],
                       [TEAM + ".other", GROUP], [GROUP, TEAM + ".*"]):
            with self.subTest(groups=groups):
                profile = fixture()
                profile["Entitlements"]["keychain-access-groups"] = groups
                ent, _ = self.claims(profile)
                self.assertEqual(ent["keychain-access-groups"], [GROUP])
                self.assertEqual(ent["com.apple.application-identifier"], TEAM + "." + APP)

    def test_unauthorized_or_malformed_allowlists(self):
        for groups in ([], [TEAM + ".other"], ["OTHER00001.*"], ["*"],
                       [GROUP + ".*"], ["com.apple.token"], GROUP, [GROUP, True],
                       [GROUP, TEAM + ".bad..group"], [GROUP, "OTHER00001.group"]):
            with self.subTest(groups=groups):
                self.reject(lambda p: p["Entitlements"].update({"keychain-access-groups": groups}))
        self.reject(lambda p: p["Entitlements"].pop("keychain-access-groups"))

    def test_absent_debug_claim_is_false_but_not_invented_in_signature(self):
        profile = fixture()
        profile["Entitlements"].pop("get-task-allow")
        ent, _ = self.claims(profile)
        self.assertFalse(set(b.DEBUG_KEYS) & set(ent))
        for key in b.DEBUG_KEYS:
            with self.subTest(key=key):
                profile["Entitlements"][key] = False
                ent, _ = self.claims(profile)
                self.assertIs(ent[key], False)
                profile["Entitlements"].pop(key)

    def test_true_and_nonboolean_debug_claims_rejected(self):
        for key in b.DEBUG_KEYS:
            for value in (True, 0, 1, "false", "true", [], {}):
                with self.subTest(key=key, value=value):
                    self.reject(lambda p: p["Entitlements"].update({key: value}))
        profile = fixture()
        profile["Entitlements"]["get-task-allow"] = None
        with self.assertRaises(b.Rejected):
            b.validate_profile(profile, APP, GROUP)

    def test_distribution_claims(self):
        for update in (lambda p: p.update({"ProvisionedDevices": ["synthetic-device"]}),
                       lambda p: p.update({"ProvisionsAllDevices": False}),
                       lambda p: p.update({"ExpirationDate": dt.datetime(2001, 1, 1)}),
                       lambda p: p.update({"Platform": ["iOS"]}),
                       lambda p: p.update({"DeveloperCertificates": []}),
                       lambda p: p["Entitlements"].update({"com.apple.security.network.client": True})):
            self.reject(update)

    def test_group_suffix_team_and_bounds(self):
        for group in (TEAM + ".unrelated", "OTHER0001.otto-session-acceptance", "x" * 300):
            self.reject(lambda p: None, group=group)

    def test_decoder_passes_immutable_bytes_to_native_authenticator(self):
        with mock.patch.object(b, "compile_verifier", return_value=Path("verifier")), \
                mock.patch.object(b, "run", return_value=plistlib.dumps(fixture())) as run:
            self.assertEqual(self.claims(b.decode_profile(b"synthetic CMS"))[1], fixture()["DeveloperCertificates"])
            self.assertEqual(run.call_args.kwargs["data"], b"synthetic CMS")
            self.assertTrue(run.call_args.kwargs["verifier"])
            self.assertEqual(run.call_args.args[0], ["verifier"])
            run.return_value = b"not a plist; private material"
            with self.assertRaisesRegex(b.Rejected, "profile payload") as error:
                b.decode_profile(b"synthetic CMS")
            self.assertNotIn("private material", str(error.exception))

    def test_decoder_never_parses_before_authentication(self):
        with mock.patch.object(b, "compile_verifier", return_value=Path("verifier")), \
                mock.patch.object(b, "run", side_effect=b.Rejected("profile authority: rejected")), \
                mock.patch.object(b.plistlib, "loads") as parse:
            with self.assertRaises(b.Rejected):
                b.decode_profile(b"untrusted CMS")
            parse.assert_not_called()

    def test_command_failure_and_timeout_are_stage_specific_sanitized(self):
        for code, message in b.VERIFIER_ERRORS.items():
            with self.subTest(code=code), mock.patch.object(b.subprocess, "run", return_value=
                    subprocess.CompletedProcess([], code, b"private profile material")) as run:
                with self.assertRaisesRegex(b.Rejected, message):
                    b.run(["verifier"], data=b"private bytes", stage="authentication", verifier=True)
                self.assertEqual(run.call_args.kwargs["timeout"], b.COMMAND_TIMEOUT)
                self.assertEqual(run.call_args.kwargs["stderr"], subprocess.DEVNULL)
        with mock.patch.object(b.subprocess, "run", side_effect=
                subprocess.TimeoutExpired(["sensitive argument"], 1, output=b"private profile")):
            with self.assertRaisesRegex(b.Rejected, "authentication: timed out") as error:
                b.run(["verifier"], stage="authentication")
            self.assertNotIn("private", str(error.exception))
            self.assertNotIn("sensitive", str(error.exception))

    def test_profile_read_is_bounded_and_rejects_special_files(self):
        path = self.primary / "profile"
        path.write_bytes(b"snapshot")
        self.assertEqual(b.read_profile(path), b"snapshot")
        path.write_bytes(b"")
        with self.assertRaises(b.Rejected):
            b.read_profile(path)
        path.write_bytes(b"too large")
        with mock.patch.object(b, "MAX_PROFILE_BYTES", 3), self.assertRaises(b.Rejected):
            b.read_profile(path)
        path.unlink()
        os.mkfifo(path)
        with self.assertRaises(b.Rejected):
            b.read_profile(path)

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

    def test_cli_verifies_and_builds_same_bytes_even_if_profile_replaced(self):
        profile = self.primary / "synthetic.mobileprovision"
        original = b"original verified synthetic CMS"
        profile.write_bytes(original)

        def replace(data, **kwargs):
            self.assertEqual(data, original)
            profile.write_bytes(b"replacement unverified CMS")
            return fixture()

        env = {"OTTO_MACOS_SIGNING_IDENTITY": "Developer ID Application: Synthetic (" + TEAM + ")",
               "OTTO_MACOS_PROVISIONING_PROFILE": str(profile)}
        args = ["build", "--bundle-id", APP, "--access-group", GROUP,
                "--output", str(self.build_root / "Acceptance.app")]
        with mock.patch.object(b.sys, "platform", "darwin"), mock.patch.dict(b.os.environ, env), \
                mock.patch.object(b, "decode_profile", side_effect=replace), mock.patch.object(b, "build") as sign, \
                contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(b.main(args), 0)
            self.assertEqual(sign.call_args.args[1], original)

    def test_packager_embeds_snapshot_and_compiles_only_app_sources(self):
        with tempfile.TemporaryDirectory(dir=self.build_root) as temp:
            directory = Path(temp)
            profile = b"verified synthetic profile snapshot"
            entitlements, _ = self.claims(fixture())

            def command(command, **kwargs):
                if command[:4] == ["codesign", "-d", "--entitlements", ":-"]:
                    return plistlib.dumps(entitlements)
                if command[:2] == ["codesign", "-d"] and command[2].startswith("--extract-certificates="):
                    Path(command[2].split("=", 1)[1] + "0").write_bytes(b"synthetic certificate")
                return b""

            with mock.patch.object(b, "run", side_effect=command) as run, \
                    mock.patch.object(b.platform, "machine", return_value="arm64"):
                b.build(directory / "Acceptance.app", profile, "unused synthetic identity", APP,
                        entitlements, [b"synthetic certificate"])
            compiler = run.call_args_list[0].args[0]
            sources = [Path(argument).name for argument in compiler if argument.endswith(".swift")]
            self.assertEqual(sources, ["AcceptanceState.swift", "KeyStore.swift", "main.swift"])
            contents = directory / "Acceptance.app/Contents"
            self.assertEqual((contents / "embedded.provisionprofile").read_bytes(), profile)
            self.assertTrue((contents / "Info.plist").is_file())

    def test_packager_rejects_primary_checkout_and_redirected_target(self):
        primary_root = self.primary / 'target' / 'keychain-acceptance'
        primary_root.mkdir(parents=True)
        legacy_root = self.primary / 'build-encrypted-sessions'
        legacy_root.mkdir()
        for directory in (primary_root, legacy_root):
            with self.subTest(directory=directory), self.assertRaises(b.Rejected):
                b.validated_output(str(directory / 'Probe.app'))
        self.build_root.rmdir()
        target = self.checkout / 'target'
        target.rmdir()
        target.symlink_to(primary_root.parent, target_is_directory=True)
        with self.assertRaises(b.Rejected):
            b.validated_output(str(self.build_root / 'Probe.app'))

    def test_output_prevents_overwrite_hidden_and_symlink(self):
        with self.assertRaises(b.Rejected):
            b.validated_output(str(self.checkout / 'test.app'))
        with tempfile.TemporaryDirectory(dir=self.build_root) as temp:
            parent = Path(temp)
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
                b.validated_output(str(link / "Escape.app"))


if __name__ == "__main__":
    unittest.main()
