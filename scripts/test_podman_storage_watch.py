from pathlib import Path
import tempfile
import unittest

import podman_storage_watch as watch


class WatchTests(unittest.TestCase):
    def test_calendar_never_backfills_or_claims_early_success(self):
        start = 1800000000
        self.assertEqual(watch.slot(start, start + 86399), 0)
        self.assertEqual(watch.slot(start, start + 86400), 1)
        self.assertEqual(watch.slot(start, start + 14 * 86400), 14)
        summary = watch.summary({0: {"quality": "stable"}, 14: {"quality": "stable"}})
        self.assertFalse(summary["complete"])
        self.assertIn(7, summary["missing_days"])
        with self.assertRaises(ValueError):
            watch.slot(start, start - 1)

    def test_private_paths_and_unstable_measurements_are_not_exported_as_zeros(self):
        row = dict(name="secret-source", measurement=None, classification="unknown")
        info = watch.package(row)
        self.assertIsNone(info["allocated_unique_bytes"])
        self.assertNotIn(row["name"], str(info))

    def test_duplicate_slot_and_replaced_path_are_not_overwritten(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            watch.publish(root, 0, {"sample": 1})
            with self.assertRaises(FileExistsError):
                watch.publish(root, 0, {"sample": 2})
            self.assertEqual(watch.read(root, 0), {"sample": 1})
            watch.path_for(root, 1).symlink_to(watch.path_for(root, 0))
            with self.assertRaises(OSError):
                watch.read(root, 1)
