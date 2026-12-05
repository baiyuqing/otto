#!/usr/bin/env python3
"""Offline state tests + actual arm64/x86_64 app compile. Never launch or sign.

Run from any directory. Outputs and caches stay in the checkout containing this
script, under the Git-ignored target/keychain-state-tests directory.
Only StateTests.swift is executed; it links no Keychain/UI frameworks. Compiled
app executables have ad-hoc signing disabled and are deliberately not launched.
"""

import os
from pathlib import Path
import platform
import subprocess
import sys

SOURCE = Path(__file__).resolve().parent
ROOT = SOURCE.parents[2]
OUTPUT = ROOT / "target" / "keychain-state-tests"
APP_SOURCES = ("AcceptanceState.swift", "KeyStore.swift", "main.swift")


def run(command, env):
    result = subprocess.run(command, env=env, stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE, text=True)
    if result.returncode:
        # Compiler/test diagnostics only: no credential or signing commands run.
        # Keep machine-local checkout paths out of diagnostics copied into PRs.
        diagnostics = (result.stdout + result.stderr).replace(str(ROOT), "<workspace>")
        print(diagnostics[-6000:], file=sys.stderr)
        raise RuntimeError("offline acceptance verification failed")
    return result.stdout.strip()


def main():
    if sys.platform != "darwin" or platform.machine() not in ("arm64", "x86_64"):
        print("Requires macOS Swift toolchain; no tests were run.", file=sys.stderr)
        return 1
    env = os.environ.copy()
    standalone = Path("/Library/Developer/CommandLineTools")
    if "DEVELOPER_DIR" not in env and standalone.is_dir():
        env["DEVELOPER_DIR"] = str(standalone)
    try:
        if OUTPUT.resolve() != OUTPUT:
            raise RuntimeError("state test output directory cannot contain symlinks")
        OUTPUT.mkdir(parents=True, exist_ok=True)
        env["TMPDIR"] = str(OUTPUT)
        env["CLANG_MODULE_CACHE_PATH"] = str(OUTPUT / "clang-cache")
        swift = run(["xcrun", "--find", "swiftc"], env)
        sdk = run(["xcrun", "--show-sdk-path"], env)
        common = [swift, "-sdk", sdk, "-module-cache-path", str(OUTPUT / "swift-cache")]
        runner = OUTPUT / "StateTests"
        # The test runner may need the platform's normal linker-generated local
        # signature to execute on arm64; no codesign tool, identity or profile is
        # used. The two app binaries below explicitly disable even ad-hoc signing.
        run([*common, str(SOURCE / "AcceptanceState.swift"), str(SOURCE / "StateTests.swift"),
             "-o", str(runner)], env)
        print(run([str(runner)], env))
        for architecture in ("arm64", "x86_64"):
            executable = OUTPUT / ("KeychainAcceptance-" + architecture)
            run([*common, "-target", architecture + "-apple-macosx13.0",
                 "-framework", "AppKit", "-framework", "Security", "-framework", "LocalAuthentication",
                 *(str(SOURCE / name) for name in APP_SOURCES),
                 "-Xlinker", "-no_adhoc_codesign", "-o", str(executable)], env)
            header = run(["otool", "-hv", str(executable)], env)
            expected = "ARM64" if architecture == "arm64" else "X86_64"
            if expected not in header:
                raise RuntimeError("compiled app architecture did not match target")
            load_commands = run(["otool", "-l", str(executable)], env)
            if "LC_CODE_SIGNATURE" in load_commands:
                raise RuntimeError("compile-only app unexpectedly contains a signature")
        print("PASS: actual app compiled arm64 + x86_64 (unsigned, not launched).")
        print(f"Artifacts: {OUTPUT.relative_to(ROOT)} (current checkout).")
        return 0
    except (OSError, RuntimeError) as error:
        print(str(error).replace(str(ROOT), "<workspace>"), file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
