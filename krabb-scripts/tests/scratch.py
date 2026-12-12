"""Test runs get a scratch temporary directory that is removed whatever the outcome."""

import os
from pathlib import Path
import subprocess
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / 'scratch.sh'


class Scratch(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix='krabb scratch ')

        self.addCleanup(self.directory.cleanup)

        self.parent = Path(self.directory.name)
        self.env = dict(os.environ, TMPDIR=str(self.parent))

    def run_script(self, *args):
        return subprocess.run(['bash', str(SCRIPT), *args], env=self.env,
                              capture_output=True, text=True, timeout=30)

    def test_command_runs_in_a_scratch_directory_that_is_removed(self):
        command = 'printf "%s\\n%s\\n%s" "$TMPDIR" "$TMP" "$TEMP"; mkdir "$TMPDIR/leftover"'

        result = self.run_script('bash', '-c', command)

        self.assertEqual(result.returncode, 0, result.stderr)

        scratch, tmp, temp = result.stdout.splitlines()

        self.assertEqual(Path(scratch).parent, self.parent)
        self.assertEqual({tmp, temp}, {scratch})
        self.assertFalse(Path(scratch).exists())
        self.assertEqual(list(self.parent.iterdir()), [])

    def test_failure_keeps_its_status_and_still_cleans_up(self):
        result = self.run_script('bash', '-c', 'touch "$TMPDIR/file"; exit 7')

        self.assertEqual(result.returncode, 7)
        self.assertEqual(list(self.parent.iterdir()), [])

    # Root removes locked folders regardless, so only another user proves the cleanup.
    @unittest.skipIf(getattr(os, 'geteuid', lambda: 1)() == 0, 'root ignores folder modes')
    def test_a_locked_leftover_is_removed_without_changing_the_status(self):
        command = 'mkdir -p "$TMPDIR/locked/inner"; chmod 000 "$TMPDIR/locked"'

        result = self.run_script('bash', '-c', command)

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(list(self.parent.iterdir()), [])

    def test_missing_command_prints_usage(self):
        result = self.run_script()

        self.assertEqual(result.returncode, 2)
        self.assertIn('Usage:', result.stderr)
        self.assertEqual(list(self.parent.iterdir()), [])


if __name__ == '__main__':
    unittest.main()
