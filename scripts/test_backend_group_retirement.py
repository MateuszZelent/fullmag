"""Regression checks for exact group retirement and interrupted cleanup."""
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'docker/all-in-one'))
import backend_group_retirement as retirement
import backend_shared_store as shared


class GroupRetirementTests(unittest.TestCase):
    def fixture(self, root, key='a'*64):
        store = root / 'store'
        store.mkdir(exist_ok=True)
        shared.Store(store)
        archive = root / 'archive'
        archive.mkdir(exist_ok=True)
        group = store / 'groups' / key
        marker = group / retirement.MARKER
        marker.parent.mkdir(parents=True)
        marker.write_text(json.dumps(dict(schema='fullmag.backend-build-cache-owner.v2', state='owned',
            unit_key=key, owner_id=key, role='package', volume_name='packages', uid=65532, gid=65532)))
        (group / 'payload').write_bytes(b'disposable build')
        return store, archive, group, key

    def test_sealed_content_modified_after_publication_is_preserved(self):
        with tempfile.TemporaryDirectory() as tmp:
            store, archive, group, key = self.fixture(Path(tmp))
            payload = group / "payload"
            original = payload.stat()
            publish = retirement._publish
            with payload.open("r+b", buffering=0) as writer:
                payload.chmod(0o444)

                def changed(*args):
                    publish(*args)
                    writer.write(b"X")
                    os.utime(writer.fileno(), ns=(original.st_atime_ns, original.st_mtime_ns))

                with patch.object(retirement, "_publish", changed), self.assertRaisesRegex(
                        shared.StoreError, "changed before unlink"):
                    retirement.retire(store, [key], "packages", archive)
            self.assertEqual(payload.read_bytes(), b"Xisposable build")
            self.assertTrue((group / retirement.MARKER).exists())

    def test_candidate_rejection_before_any_intent_can_be_retried(self):
        with tempfile.TemporaryDirectory() as tmp:
            store, archive, group, key = self.fixture(Path(tmp))
            pending = group / ".development/rotation.pending.json"
            pending.write_bytes(b"pending")
            with self.assertRaises(retirement.GroupPreflightRejected):
                retirement.retire(store, [key], "packages", archive)
            self.assertFalse(list(archive.iterdir()))
            self.assertTrue((group / "payload").exists())
            pending.unlink()
            self.assertEqual(retirement.retire(store, [key], "packages", archive)["state"], "succeeded")

    def test_removes_only_selected_group_and_preserves_shared_hardlinks(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            store, archive, group, key = self.fixture(root)
            other = store / 'groups' / ('b'*64)
            other.mkdir()
            os.link(group / 'payload', other / 'current')
            result = retirement.retire(store, [key], 'packages', archive)
            self.assertEqual(result['state'], 'succeeded')
            self.assertFalse(group.exists())
            self.assertEqual((other / 'current').read_bytes(), b'disposable build')
            self.assertTrue((archive / (key+'.json')).exists())
            self.assertEqual(retirement.retire(store, [key], 'packages', archive)['groups'][0]['state'], 'absent')

    def test_foreign_marker_and_symlink_refuse_before_unlink(self):
        for corruption in ('marker', 'symlink', 'pending'):
            with self.subTest(corruption=corruption), tempfile.TemporaryDirectory() as tmp:
                store, archive, group, key = self.fixture(Path(tmp))
                if corruption == 'marker':
                    (group / retirement.MARKER).write_text('{}')
                elif corruption == 'symlink':
                    (group / 'escape').symlink_to(archive, target_is_directory=True)
                else:
                    (group / '.development/rotation.pending.json').write_text('{}')
                with self.assertRaises(shared.StoreError):
                    retirement.retire(store, [key], 'packages', archive)
                self.assertTrue((group / 'payload').exists())

    def test_interrupted_unlink_can_resume_from_durable_intent(self):
        with tempfile.TemporaryDirectory() as tmp:
            store, archive, group, key = self.fixture(Path(tmp))
            (group / 'second').write_bytes(b'next')
            unlink = os.unlink
            def interrupted(path, *args, **kwargs):
                if path == 'second':
                    raise OSError('interrupted after first unlink')
                return unlink(path, *args, **kwargs)
            with patch.object(os, 'unlink', interrupted):
                with self.assertRaises(OSError):
                    retirement.retire(store, [key], 'packages', archive)
            self.assertTrue((group / retirement.MARKER).exists())
            retirement.retire(store, [key], 'packages', archive)
            self.assertFalse(group.exists())

    def test_crash_before_intent_publish_does_not_block_next_attempt(self):
        with tempfile.TemporaryDirectory() as tmp:
            store, archive, group, key = self.fixture(Path(tmp))
            with patch.object(retirement.os, 'replace', side_effect=OSError('crash before rename')):
                with self.assertRaises(OSError):
                    retirement.retire(store, [key], 'packages', archive)
            self.assertTrue((group / 'payload').exists())
            self.assertTrue(list(archive.glob('*.tmp')))
            retirement.retire(store, [key], 'packages', archive)
            self.assertFalse(group.exists())

    def test_retry_after_marker_unlink_and_incomplete_directory_removal(self):
        with tempfile.TemporaryDirectory() as tmp:
            store, archive, group, key = self.fixture(Path(tmp))
            rmdir = os.rmdir
            def interrupted(path, *args, **kwargs):
                if path == retirement.MARKER.parent.name:
                    raise OSError('crash after owner marker unlink')
                return rmdir(path, *args, **kwargs)
            with patch.object(os, 'rmdir', interrupted):
                with self.assertRaises(OSError):
                    retirement.retire(store, [key], 'packages', archive)
            self.assertFalse((group / retirement.MARKER).exists())
            retirement.retire(store, [key], 'packages', archive)
            self.assertFalse(group.exists())

    def test_changed_group_inode_is_not_adopted_from_old_intent(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            store, archive, group, key = self.fixture(root)
            with patch.object(os, 'unlink', side_effect=OSError('crash before deletion')):
                with self.assertRaises(OSError):
                    retirement.retire(store, [key], 'packages', archive)
            group.rename(root / 'preserved-old-group')
            self.fixture(root, key)
            with self.assertRaises(shared.StoreError):
                retirement.retire(store, [key], 'packages', archive)
            self.assertTrue((group / 'payload').exists())

    def interrupt(self, store, archive, group, key, **options):
        with patch.object(os, "unlink", side_effect=OSError("interrupted")), self.assertRaises(OSError):
            retirement.retire(store, [key], "packages", archive, **options)
        self.assertTrue((archive / (key + ".json")).is_file())

    def test_retry_rejects_replaced_or_new_entries_even_in_the_same_directory(self):
        for fault in ("content", "mode", "marker", "candidate", "rotation", "file", "symlink", "empty-dir"):
            with self.subTest(fault=fault), tempfile.TemporaryDirectory() as tmp:
                store, archive, group, key = self.fixture(Path(tmp))
                self.interrupt(store, archive, group, key)
                payload = group / "payload"
                marker = group / retirement.MARKER
                old = payload.stat()
                if fault == "content":
                    payload.write_bytes(b"X" * old.st_size)
                    os.utime(payload, ns=(old.st_atime_ns, old.st_mtime_ns))
                elif fault == "mode":
                    payload.chmod(0o755)
                elif fault == "marker":
                    marker.write_text("{}")
                elif fault == "candidate":
                    (group / ".development/candidates/new").mkdir(parents=True)
                elif fault == "rotation":
                    (group / ".development/rotation.pending.json").write_text("{}")
                elif fault == "file":
                    (group / "new").write_bytes(b"keep")
                elif fault == "symlink":
                    (group / "new").symlink_to(archive)
                elif fault == "empty-dir":
                    (group / "new").mkdir()
                with self.assertRaises(shared.StoreError):
                    retirement.retire(store, [key], "packages", archive)
                self.assertTrue(payload.exists())
                self.assertTrue(marker.exists())

    def test_retry_checks_original_plan_digest_and_preserves_a_legacy_intent(self):
        with tempfile.TemporaryDirectory() as tmp:
            store, archive, group, key = self.fixture(Path(tmp))
            self.interrupt(store, archive, group, key, plan_sha256="b" * 64)
            with self.assertRaises(shared.StoreError):
                retirement.retire(store, [key], "packages", archive, plan_sha256="c" * 64)
            target = archive / (key + ".json")
            old = {"schema": "fullmag.shared-group-retirement.v1", "unit_key": key, "volume_name": "packages",
                   "directory_identity": [group.stat().st_dev, group.stat().st_ino]}
            raw = shared.canonical(old)
            target.write_bytes(raw)
            with self.assertRaises(shared.StoreError):
                retirement.retire(store, [key], "packages", archive)
            self.assertEqual(target.read_bytes(), raw)
            self.assertTrue((group / "payload").exists())

    def test_sealed_hardlink_count_change_does_not_invalidate_manifest(self):
        with tempfile.TemporaryDirectory() as tmp:
            store, archive, group, key = self.fixture(Path(tmp))
            (group / "payload").chmod(0o444)
            self.interrupt(store, archive, group, key)
            other = store / "artifacts" / "sealed"
            os.link(group / "payload", other)
            expected = other.read_bytes()
            retirement.retire(store, [key], "packages", archive)
            self.assertEqual(other.read_bytes(), expected)
            self.assertFalse(group.exists())

    def test_crash_after_removing_the_group_is_reconciled_without_another_unlink(self):
        with tempfile.TemporaryDirectory() as tmp:
            store, archive, group, key = self.fixture(Path(tmp))
            rmdir = os.rmdir
            def interrupted(path, *args, **kwargs):
                rmdir(path, *args, **kwargs)
                if path == key:
                    raise OSError("group already removed")
            with patch.object(os, "rmdir", interrupted), self.assertRaises(OSError):
                retirement.retire(store, [key], "packages", archive)
            self.assertFalse(group.exists())
            with patch.object(os, "unlink", side_effect=AssertionError):
                result = retirement.retire(store, [key], "packages", archive)
            self.assertEqual(result["groups"][0]["state"], "absent")

    def test_active_directory_lock_and_an_unsafe_second_group_block_all_removals(self):
        import fcntl
        with tempfile.TemporaryDirectory() as tmp:
            store, archive, group, key = self.fixture(Path(tmp))
            descriptor = os.open(group, os.O_DIRECTORY)
            try:
                fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
                with self.assertRaises(shared.StoreError):
                    retirement.retire(store, [key], "packages", archive)
            finally:
                os.close(descriptor)
            _, _, other, second = self.fixture(Path(tmp), "b" * 64)
            (other / retirement.MARKER).write_text("{}")
            with self.assertRaises(shared.StoreError):
                retirement.retire(store, [key, second], "packages", archive)
            self.assertTrue((group / "payload").exists())
            self.assertEqual(list(archive.iterdir()), [])

    def test_busy_gc_lock_precedes_every_intent_and_allows_clean_retry(self):
        with tempfile.TemporaryDirectory() as tmp:
            store, archive, group, key = self.fixture(Path(tmp))
            marker = (group / retirement.MARKER).read_bytes()
            with shared.locked(store / '.gc.lock', exclusive=True, timeout=0):
                with self.assertRaises(shared.StoreBusy):
                    retirement.retire(store, [key], 'packages', archive)
                self.assertEqual(list(archive.iterdir()), [])
                self.assertEqual((group / retirement.MARKER).read_bytes(), marker)
                self.assertEqual((group / 'payload').read_bytes(), b'disposable build')
            result = retirement.retire(store, [key], 'packages', archive)
            self.assertEqual(result['groups'][0]['state'], 'removed')
            self.assertTrue((archive / (key + '.json')).is_file())

    def test_retirement_does_not_need_global_exclusive_gc_lock(self):
        with tempfile.TemporaryDirectory() as tmp:
            store, archive, group, key = self.fixture(Path(tmp))
            with shared.Store(store).claim({'another-group': True}):
                retirement.retire(store, [key], 'packages', archive)
            self.assertFalse(group.exists())


if __name__ == '__main__':
    unittest.main()
