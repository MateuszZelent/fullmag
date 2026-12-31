from pathlib import Path
import os
import tempfile
import unittest
from unittest.mock import Mock, patch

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

    def test_unavailable_posix_locking_refuses_before_creating_metadata(self):
        with patch.object(watch.os, "name", "nt"), patch.object(watch, "metadata_volume") as metadata:
            with self.assertRaisesRegex(ValueError, "POSIX"):
                watch.run(Mock(), Mock())
            metadata.assert_not_called()

    def test_change_balances_owners_and_hardlinks_but_never_invents_legacy_history(self):
        def sample(logical, physical, duplicate, owners):
            return dict(name="private", classification="active", measurement=dict(
                quality="stable", logical_bytes=logical, allocated_unique_bytes=physical,
                unknown_bytes=0, accounting=dict(duplicate_logical_bytes=duplicate,
                    allocation_delta_bytes=physical - logical + duplicate, by_owner=owners, cache={})))
        left = watch.package(sample(100, 40, 60, {"cache-only": 40}))
        right = watch.package(sample(90, 72, 20, {"cache-only": 12, "multiple-groups": 60}))
        change = watch.package_change(left, right)
        self.assertEqual(change["by_owner"], {"cache-only": -28, "multiple-groups": 60})
        self.assertEqual(change["allocated_unique_bytes"], 32)
        self.assertEqual(change["logical_bytes"], -10)
        self.assertEqual(change["duplicate_logical_bytes"], -40)
        self.assertEqual(change["allocation_delta_bytes"], 2)
        self.assertIsNone(watch.package_change(left, dict(right, id="other")))
        self.assertIsNone(watch.package_change(left, dict(right, accounting=None)))
        self.assertIsNone(watch.package_change(left, dict(right, quality="unstable")))
        self.assertIsNone(watch.package_change(left, dict(right, allocated_unique_bytes=0)))
        self.assertNotIn("private", str(change))
        self.assertEqual(change["attribution"], "resolved-groups")
        partial = watch.package_change(dict(left, unresolved=1), right)
        self.assertEqual(partial["attribution"], "namespace-only")
        self.assertNotIn("by_owner", partial)
        self.assertEqual(sum(partial["by_namespace"].values()), 32)

    @unittest.skipUnless(os.name == "posix", "Podman journal uses O_NOFOLLOW and POSIX ownership")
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

    def test_sample_requires_a_backing_disk_reading_only_on_nested_filesystems(self):
        binding = Mock()
        report = dict(
            volumes=[dict(name="packages", classification="shared", measurement=dict(
                quality="stable", groups={}, unknown_bytes=0))],
            disk_budget=dict(podman_graph_root=dict(available_bytes=123)),
            volume_list_changed=False,
        )
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "maintenance-v1").mkdir()
            domain = Mock(journal_root=root)
            with (patch.object(watch, "podman_graph_capacity", return_value=dict(
                      available_bytes=123, available_inodes=10)),
                  patch.object(watch, "scan_storage", return_value=report),
                  patch.object(watch, "coordinator", return_value=(domain, {})),
                  patch.object(watch.disk, "inspect_budget", return_value={})):
                for required, parent, quality in (
                    (False, None, "stable"), (True, None, "partial"),
                    (True, 123, "stable"), (True, -1, "partial"), (False, False, "partial"),
                ):
                    with self.subTest(required=required, parent=parent):
                        domain.observe.return_value = Mock(parent_required=required, parent_free_bytes=parent)
                        sample = watch.sample(binding)
                        self.assertEqual(sample["quality"], quality)
                        self.assertEqual(sample["parent_available_bytes"], parent)

    @unittest.skipUnless(os.name == "posix", "Podman recovery requires POSIX file identities")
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
