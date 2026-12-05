"""Verify state-runner output placement without invoking Swift or the Keychain."""

import contextlib
import importlib.util
import io
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest import mock

RUNNER = Path("native/macos/keychain-acceptance/test_state.py")


class StateOutputTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.primary = Path(scratch.name).resolve()
        self.checkout = self.primary / ".worktree" / "feature"
        script = self.checkout / RUNNER
        script.parent.mkdir(parents=True)
        shutil.copyfile(Path(__file__).resolve().parents[2] / RUNNER, script)
        spec = importlib.util.spec_from_file_location("state_runner", script)
        self.runner = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.runner)

    def start_runner(self, command):
        with mock.patch.object(self.runner.sys, "platform", "darwin"), \
                mock.patch.object(self.runner.platform, "machine", return_value="arm64"), \
                mock.patch.object(self.runner, "run", command), contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(self.runner.main(), 1)

    def test_worktree_owns_output_and_compiler_environment(self):
        command = mock.Mock(side_effect=RuntimeError("stop before invoking xcrun"))
        self.start_runner(command)
        command.assert_called_once()
        output = self.checkout / "target" / "keychain-state-tests"
        self.assertTrue(output.is_dir())
        env = command.call_args.args[1]
        self.assertEqual(Path(env["TMPDIR"]), output)
        self.assertEqual(Path(env["CLANG_MODULE_CACHE_PATH"]).parent, output)
        self.assertEqual(list(self.primary.iterdir()), [self.primary / ".worktree"])

    def test_symlink_to_primary_is_rejected_before_writing(self):
        (self.checkout / "target").symlink_to(self.primary, target_is_directory=True)
        command = mock.Mock(side_effect=RuntimeError("unexpected compiler invocation"))
        self.start_runner(command)
        command.assert_not_called()
        self.assertEqual(list(self.primary.iterdir()), [self.primary / ".worktree"])
