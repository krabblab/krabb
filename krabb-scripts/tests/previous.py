"""The update test starts from the newest release older than the candidate."""

import importlib.util
from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location('previous', ROOT / 'krabb-scripts/previous.py')
previous = importlib.util.module_from_spec(SPEC)

SPEC.loader.exec_module(previous)

TAGS = ['v0.1.0-rc.8', 'v0.1.0-rc.10', 'v0.1.0-rc.9', 'v0.0.9', 'nightly', 'v0.1.0']


class PreviousTests(unittest.TestCase):
    def test_the_newest_older_pre_release_comes_before_the_candidate(self):
        self.assertEqual(previous.previous('0.1.0-rc.10', TAGS), '0.1.0-rc.9')
        self.assertEqual(previous.previous('0.1.0-rc.9', TAGS), '0.1.0-rc.8')

    def test_a_release_updates_from_its_last_pre_release(self):
        self.assertEqual(previous.previous('0.1.0', TAGS), '0.1.0-rc.10')

    def test_a_newer_patch_updates_from_the_release_before_it(self):
        self.assertEqual(previous.previous('0.1.1-rc.1', TAGS), '0.1.0')

    def test_nothing_older_means_no_previous_release(self):
        self.assertIsNone(previous.previous('0.0.9', TAGS))

    def test_the_candidate_must_be_a_release_version(self):
        with self.assertRaises(ValueError):
            previous.previous('main', TAGS)


if __name__ == '__main__':
    unittest.main()
