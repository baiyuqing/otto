#!/usr/bin/env python3
"""Build a profile-bound, signed macOS foreground Keychain acceptance app.

No Keychain enumeration or app launch; preflight decodes the supplied signed CMS
profile, and build signs only with the caller's explicit distribution identity.
"""

import argparse
import datetime as dt
import hashlib
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "native/macos/keychain-acceptance"
APP_ID_KEYS = ("com.apple.application-identifier", "application-identifier")
ALLOWED_PROFILE_ENTITLEMENTS = set(APP_ID_KEYS) | {
    "com.apple.developer.team-identifier", "keychain-access-groups", "get-task-allow"
}
IDENTIFIER = re.compile(r"^[A-Za-z0-9][A-Za-z0-9.-]*$")


class Rejected(Exception):
    """Expected, sanitized input or build failure."""


def run(command, *, env=None):
    try:
        return subprocess.run(command, env=env, stdout=subprocess.PIPE,
                              stderr=subprocess.DEVNULL, check=True).stdout
    except (OSError, subprocess.CalledProcessError) as exc:
        # Never echo command arguments, profile data, Keychain output, or stderr.
        raise Rejected("platform command failed; check tools, signing identity and profile locally") from exc


def decode_profile(path):
    try:
        # Verify the CMS signature and signer trust before parsing its payload.
        data = run(["openssl", "cms", "-verify", "-inform", "DER", "-in", str(path)])
        value = plistlib.loads(data)
    except (ValueError, TypeError, plistlib.InvalidFileException) as exc:
        raise Rejected("invalid provisioning profile") from exc
    if not isinstance(value, dict):
        raise Rejected("invalid provisioning profile")
    return value


def validate_profile(profile, bundle_id, group, *, now=None):
    """Return the narrow entitlements and profile developer certificates."""
    if not all(isinstance(v, str) and IDENTIFIER.fullmatch(v) and ".." not in v
               for v in (bundle_id, group)):
        raise Rejected("invalid app identifier or access group")
    if not group.endswith(".otto-session-acceptance"):
        raise Rejected("access group must end in .otto-session-acceptance")
    teams = profile.get("TeamIdentifier")
    if not isinstance(teams, list) or len(teams) != 1 or not isinstance(teams[0], str):
        raise Rejected("profile must have one explicit team")
    team = teams[0]
    if not re.fullmatch(r"[A-Z0-9]{10}", team) or not group.startswith(team + "."):
        raise Rejected("access group does not match profile team")
    platforms = profile.get("Platform")
    if not isinstance(platforms, list) or not any(p in ("OSX", "macOS") for p in platforms):
        raise Rejected("not a macOS provisioning profile")
    expiration = profile.get("ExpirationDate")
    if not isinstance(expiration, dt.datetime):
        raise Rejected("profile expiration missing")
    now = now or dt.datetime.now(dt.timezone.utc)
    if expiration.replace(tzinfo=expiration.tzinfo or dt.timezone.utc) <= now:
        raise Rejected("provisioning profile expired")
    # Developer ID profiles apply to all devices; device lists indicate development/ad hoc.
    if "ProvisionedDevices" in profile or profile.get("ProvisionsAllDevices") is not True:
        raise Rejected("a Developer ID distribution profile is required")
    ent = profile.get("Entitlements")
    if not isinstance(ent, dict) or set(ent) - ALLOWED_PROFILE_ENTITLEMENTS:
        raise Rejected("profile has unsupported permission claims")
    if ent.get("get-task-allow") is not False:
        raise Rejected("debuggable profiles are not allowed")
    if ent.get("com.apple.developer.team-identifier") != team:
        raise Rejected("profile team entitlement mismatch")
    expected_app_id = team + "." + bundle_id
    keys = [key for key in APP_ID_KEYS if key in ent]
    if len(keys) != 1 or ent[keys[0]] != expected_app_id:
        raise Rejected("profile application identifier must be explicit and match")
    groups = ent.get("keychain-access-groups")
    if not isinstance(groups, list) or groups != [group]:
        raise Rejected("profile must grant exactly the requested dedicated access group")
    certs = profile.get("DeveloperCertificates")
    if not isinstance(certs, list) or not certs or any(not isinstance(c, bytes) or not c for c in certs):
        raise Rejected("profile lacks signing certificates")
    return {keys[0]: expected_app_id, "com.apple.developer.team-identifier": team,
            "keychain-access-groups": [group], "get-task-allow": False}, certs


def validated_output(raw):
    # Do not create or overwrite a build destination chosen by untrusted input.
    path = Path(raw).absolute()
    # Feature worktrees live under the primary checkout's .worktree/. Keep
    # signed bundles, staging and compiler caches outside that hidden tree.
    checkout = ROOT.resolve()
    primary = checkout.parent.parent if checkout.parent.name == '.worktree' else checkout
    root = primary / 'build-encrypted-sessions'
    if root.is_symlink() or not root.is_dir():
        raise Rejected("create the visible build-encrypted-sessions directory first")
    try:
        relative = path.relative_to(root)
    except ValueError as exc:
        raise Rejected("output must be inside the workspace") from exc
    if any(part.startswith(".") for part in relative.parts) or not relative.parts or path.suffix != ".app":
        raise Rejected("output must be a visible .app path inside the workspace")
    current = root
    for part in relative.parts[:-1]:
        current /= part
        if current.is_symlink():
            raise Rejected("output directory cannot contain symlinks")
    if not path.parent.is_dir() or path.exists() or path.is_symlink():
        raise Rejected("output directory must exist, and app must not exist")
    return path


def build(output, profile_path, identity, bundle_id, entitlements, certs):
    sources = [SOURCE / "AcceptanceState.swift", SOURCE / "KeyStore.swift", SOURCE / "main.swift"]
    if not all(path.is_file() for path in sources):
        raise Rejected("native Swift acceptance sources missing")
    architecture = platform.machine()
    if architecture not in ("arm64", "x86_64"):
        raise Rejected("unsupported macOS architecture")
    # Temporary staging is removed on failure; never delete the caller's output.
    with tempfile.TemporaryDirectory(prefix="keychain-acceptance-", dir=output.parent) as temp:
        app = Path(temp) / output.name
        contents = app / "Contents"
        executable = contents / "MacOS" / "KeychainAcceptance"
        executable.parent.mkdir(parents=True)
        plist = {"CFBundleIdentifier": bundle_id, "CFBundleExecutable": executable.name,
                 "CFBundleName": "Otto Keychain Acceptance", "CFBundlePackageType": "APPL",
                 "CFBundleVersion": "1", "CFBundleShortVersionString": "1.0",
                 "LSMinimumSystemVersion": "13.0", "LSUIElement": False}
        (contents / "Info.plist").write_bytes(plistlib.dumps(plist))
        shutil.copyfile(profile_path, contents / "embedded.provisionprofile")
        ent_path = Path(temp) / "entitlements.plist"
        ent_path.write_bytes(plistlib.dumps(entitlements))
        compiler_env = os.environ.copy()
        compiler_env["TMPDIR"] = temp
        compiler_env["CLANG_MODULE_CACHE_PATH"] = str(Path(temp) / "clang-cache")
        run(["xcrun", "swiftc", "-module-cache-path", str(Path(temp) / "swift-cache"),
             "-target", architecture + "-apple-macosx13.0",
             "-framework", "AppKit", "-framework", "Security", "-framework",
             "LocalAuthentication", *map(str, sources), "-o", str(executable)], env=compiler_env)
        run(["codesign", "--sign", identity, "--options", "runtime", "--timestamp",
             "--entitlements", str(ent_path), str(app)])
        run(["codesign", "--verify", "--strict", "--verbose=2", str(app)])
        actual_entitlements = plistlib.loads(run(["codesign", "-d", "--entitlements", ":-", str(app)]))
        if actual_entitlements != entitlements:
            raise Rejected("signed entitlements do not match validated profile")
        prefix = Path(temp) / "signing-cert-"
        run(["codesign", "-d", "--extract-certificates=" + str(prefix), str(app)])
        leaf = Path(str(prefix) + "0")
        if not leaf.is_file() or hashlib.sha256(leaf.read_bytes()).digest() not in {
                hashlib.sha256(cert).digest() for cert in certs}:
            raise Rejected("signing certificate does not match provisioning profile")
        # copytree uses exclusive mkdir for the final app: never replace an existing path.
        # If copying fails, preserve the partial output for the operator to examine/remove.
        try:
            shutil.copytree(app, output)
        except FileExistsError as exc:
            raise Rejected("output app already exists") from exc


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("preflight", "build"))
    parser.add_argument("--bundle-id", required=True)
    parser.add_argument("--access-group", required=True)
    parser.add_argument("--output", required=True, help="new visible workspace .app path")
    args = parser.parse_args(argv)
    try:
        if sys.platform != "darwin":
            raise Rejected("requires macOS")
        identity = os.getenv("OTTO_MACOS_SIGNING_IDENTITY", "")
        profile = os.getenv("OTTO_MACOS_PROVISIONING_PROFILE", "")
        if not re.fullmatch(r"Developer ID Application: [^\r\n]+ \([A-Z0-9]{10}\)", identity) or not profile:
            raise Rejected("configure a Developer ID Application identity and provisioning profile")
        profile_path = Path(profile)
        if not profile_path.is_file():
            raise Rejected("provisioning profile is not a readable file")
        output = validated_output(args.output)
        entitlements, certs = validate_profile(decode_profile(profile_path), args.bundle_id, args.access_group)
        team = entitlements["com.apple.developer.team-identifier"]
        if not identity.endswith(" (" + team + ")"):
            raise Rejected("signing identity and profile team mismatch")
        if args.mode == "build":
            build(output, profile_path, identity, args.bundle_id, entitlements, certs)
            print("Signed app built and verified at " + str(output))
        else:
            print("Preflight passed (profile claims only; signature and identity checked by build).")
        return 0
    except (Rejected, OSError, plistlib.InvalidFileException) as exc:
        print("Keychain acceptance: " + (str(exc) if isinstance(exc, Rejected) else "filesystem failure"), file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
