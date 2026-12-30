from pathlib import Path
import os
import tempfile
import unittest

import podman_storage_watch as watch


class WatchTests(unittest.TestCase):
    def test_calendar_never_backfills_or_claims_early_success(self):
        start = 1800000000
        self.assertEqual(watch.slot(start, start + 86399), 0)
        self.assertEqual(watch.slot(start, start + 86400), 1)
        self.assertEqual(watch.slot(start, start + 14 * 86400), 14)
        self.assertGreater(watch.slot(start, start + 15 * 86400), 14)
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

    def test_partial_reads_and_unclassified_payload_never_qualify(self):
        row = dict(quality="stable", unresolved=0, unknown_bytes=0)
        self.assertTrue(watch.stable([row], 123, 123, 123))
        self.assertFalse(watch.stable([row], None, 123, 123))
        self.assertFalse(watch.stable([row], 123, None, 123))
        self.assertFalse(watch.stable([dict(row, unknown_bytes=4096)], 123, 123, 123))

    def test_recover_exact_pair_after_process_death_only(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            watch.publish(root, 0, {"sample": 1})
            path = watch.path_for(root, 0)
            pending = root / (".pending-" + "0" * 32)
            os.link(path, pending)
            with self.assertRaises(ValueError):
                watch.read(root, 0)
            self.assertEqual(watch.read(root, 0, recover=True), {"sample": 1})
            self.assertFalse(pending.exists())
            os.link(path, root / "foreign")
            with self.assertRaises(ValueError):
                watch.read(root, 0, recover=True)
