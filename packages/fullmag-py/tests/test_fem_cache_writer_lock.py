"""Cross-process exclusion and ownership checks for FEM cache publication."""
from __future__ import annotations

import json
import multiprocessing
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import time
import types
import unittest
from unittest.mock import Mock, call, patch

from fullmag.model import problem


def _hold_until_exit(target: Path, ready, release) -> None:
    with problem._fem_cache_write_lock(target, timeout_s=2.0):
        ready.set()
        if not release.wait(10.0):
            raise TimeoutError("test owner was not released")
        # Simulate a crash after publishing the metadata, without cleaning it up.
        os._exit(0)


class FemCacheWriterLockTests(unittest.TestCase):
    def setUp(self) -> None:
        directory = TemporaryDirectory(dir=os.environ.get("FULLMAG_TEST_TEMP_ROOT"))
        self.addCleanup(directory.cleanup)
        self.target = Path(directory.name) / "object.npz"
        self.marker = self.target.with_name(f".{self.target.name}.lock")

    def _install_owner(self, token: str, *, stale: bool = False) -> bytes:
        data = json.dumps({
            "schema": "fullmag.fem.cache-lock.v1",
            "token": token,
            "heartbeat_unix_ns": 1 if stale else time.time_ns(),
        }).encode()
        sibling = self.marker.with_suffix(".replacement")
        sibling.write_bytes(data)
        os.replace(sibling, self.marker)
        return data

    def test_failed_quarantine_obeys_deadline_without_busy_loop(self) -> None:
        original = self._install_owner("old", stale=True)
        attempts = 0

        def unavailable(*args, **kwargs):
            nonlocal attempts
            attempts += 1
            if attempts > 4:
                self.fail("failed quarantine bypassed the wait budget")
            return None

        with patch.object(problem, "_quarantine_fem_mesh_cache_entry", unavailable):
            with self.assertRaisesRegex(TimeoutError, "quarantin"):
                with problem._fem_cache_write_lock(self.target, timeout_s=0.03):
                    self.fail("an unquarantined marker cannot be acquired")
        self.assertGreater(attempts, 0)
        self.assertEqual(self.marker.read_bytes(), original)

    def test_replaced_stale_marker_is_not_quarantined(self) -> None:
        self._install_owner("old", stale=True)
        quarantine = problem._quarantine_fem_mesh_cache_entry
        replacement = []

        def replace_before_quarantine(*args, **kwargs):
            replacement.append(self._install_owner("new"))
            return quarantine(*args, **kwargs)

        with patch.object(problem, "_quarantine_fem_mesh_cache_entry", replace_before_quarantine):
            with self.assertRaises(TimeoutError):
                with problem._fem_cache_write_lock(self.target, timeout_s=0.08):
                    self.fail("acquired a replacement owner's marker")
        self.assertEqual(replacement, [self.marker.read_bytes()])
        self.assertEqual(list(self.target.parent.glob("quarantine/*.corrupt")), [])

    def test_live_process_fences_stale_heartbeat_until_process_exit(self) -> None:
        context = multiprocessing.get_context("spawn")
        ready, release = context.Event(), context.Event()
        child = context.Process(target=_hold_until_exit, args=(self.target, ready, release))
        child.start()
        try:
            self.assertTrue(ready.wait(15.0), "child never acquired the cache lock")
            before = self.marker.read_bytes()
            with self.assertRaises(TimeoutError):
                with problem._fem_cache_write_lock(
                    self.target, timeout_s=0.08, stale_after_s=1e-9,
                ):
                    self.fail("age alone transferred a live writer's lock")
            self.assertEqual(self.marker.read_bytes(), before)
        finally:
            release.set()
            child.join(15.0)
        self.assertEqual(child.exitcode, 0)
        with problem._fem_cache_write_lock(self.target, timeout_s=1.0, stale_after_s=1e-9):
            self.assertNotEqual(self.marker.read_bytes(), before)
        self.assertFalse(self.marker.exists())

    def test_late_heartbeat_cannot_replace_another_token(self) -> None:
        owner = json.loads(self._install_owner("old"))
        replacement = []

        def replace_during_flush(_temporary):
            replacement.append(self._install_owner("new"))

        with patch.object(problem, "_fsync_cache_file", replace_during_flush):
            with self.assertRaisesRegex(RuntimeError, "ownership"):
                problem._write_fem_cache_lock_metadata(self.marker, owner)
        self.assertEqual(replacement, [self.marker.read_bytes()])

    def test_lost_owner_cannot_publish_archive_or_remove_new_marker(self) -> None:
        self.target.write_bytes(b"newer complete archive")
        replacement = []

        def save(path):
            path.write_bytes(b"old writer")
            replacement.append(self._install_owner("new"))

        mesh = Mock()
        mesh.save.side_effect = save
        with self.assertRaisesRegex(RuntimeError, "ownership"):
            problem._save_fem_mesh_cache_atomically(mesh, self.target)
        self.assertEqual(self.target.read_bytes(), b"newer complete archive")
        self.assertEqual(replacement, [self.marker.read_bytes()])

    def test_permission_error_during_quarantine_is_not_contention(self) -> None:
        original = self._install_owner("old", stale=True)
        attempts = 0

        def deny(*args):
            nonlocal attempts
            attempts += 1
            if attempts > 3:
                self.fail("permission error was swallowed")
            raise PermissionError("test quarantine denied")

        with patch.object(problem.os, "replace", deny):
            with self.assertRaisesRegex(PermissionError, "test quarantine denied"):
                with problem._fem_cache_write_lock(self.target, timeout_s=0.05):
                    self.fail("permission error must not grant ownership")
        self.assertEqual(self.marker.read_bytes(), original)

    def test_wait_does_not_sleep_beyond_the_remaining_budget(self) -> None:
        self._install_owner("busy")
        elapsed = [0.0]

        def advance(delay):
            elapsed[0] += delay

        with patch.object(problem, "time", wraps=time) as clock:
            clock.monotonic.side_effect = lambda: elapsed[0]
            clock.sleep.side_effect = advance
            with self.assertRaises(TimeoutError):
                with problem._fem_cache_write_lock(self.target, timeout_s=0.012):
                    self.fail("fresh owner must block")
        self.assertAlmostEqual(elapsed[0], 0.012)

    def test_stale_legacy_metadata_cannot_evict_a_live_owner(self) -> None:
        record = {
            "schema": "fullmag.fem.cache-lock.v1",
            "host": os.environ.get("COMPUTERNAME") or os.environ.get("HOSTNAME") or "unknown",
            "pid": os.getpid(), "token": "legacy", "heartbeat_unix_ns": 1,
        }
        original = json.dumps(record).encode()
        self.marker.write_bytes(original)
        with self.assertRaises(TimeoutError):
            with problem._fem_cache_write_lock(self.target, timeout_s=0.03):
                self.fail("a live pre-upgrade owner cannot be evicted by age")
        self.assertEqual(self.marker.read_bytes(), original)

    @unittest.skipUnless(os.name == "posix", "POSIX file modes and symbolic links")
    def test_native_descriptor_is_stable_private_and_does_not_follow_links(self) -> None:
        with problem._fem_cache_write_lock(self.target):
            pass
        files = list(self.target.parent.iterdir())
        self.assertEqual(len(files), 1)
        guard = files[0]
        self.assertEqual(guard.stat().st_mode & 0o077, 0)
        identity = guard.stat()
        with problem._fem_cache_write_lock(self.target):
            self.assertTrue(os.path.samestat(identity, guard.stat()))
        guard.unlink()
        self.target.write_bytes(b"untouched")
        guard.symlink_to(self.target)
        with self.assertRaises(OSError):
            with problem._fem_cache_write_lock(self.target):
                self.fail("guard was redirected")
        self.assertEqual(self.target.read_bytes(), b"untouched")

    def test_failed_initial_sync_removes_only_the_marker_we_created(self) -> None:
        # Windows denies replacement while the owner still has the file open.
        for replace in ((False, True) if os.name == "posix" else (False,)):
            with self.subTest(replace=replace):
                replacement = []

                def fail_sync(_descriptor):
                    if replace:
                        replacement.append(self._install_owner("new"))
                    raise OSError("test owner sync failed")

                with patch.object(problem.os, "fsync", fail_sync):
                    with self.assertRaisesRegex(OSError, "test owner sync failed"):
                        with problem._fem_cache_write_lock(self.target, timeout_s=0.1):
                            self.fail("unsynced metadata cannot grant ownership")
                if replace:
                    self.assertEqual(replacement, [self.marker.read_bytes()])
                else:
                    self.assertFalse(self.marker.exists())

    def test_quarantine_disappearance_does_not_spend_a_short_timeout(self) -> None:
        self._install_owner("old", stale=True)

        def remove_stale(*args, **kwargs):
            self.marker.unlink()
            return None

        with patch.object(problem, "_quarantine_fem_mesh_cache_entry", remove_stale), patch.object(
            problem, "time", wraps=time,
        ) as clock:
            clock.sleep.side_effect = AssertionError("a missing marker needs no backoff")
            with problem._fem_cache_write_lock(self.target, timeout_s=1.0):
                self.assertNotEqual(json.loads(self.marker.read_bytes())["token"], "old")
        self.assertFalse(self.marker.exists())

    def test_windows_adapter_uses_nonblocking_lock_and_unlock_on_the_same_byte(self) -> None:
        crt = types.SimpleNamespace(LK_NBLCK=2, LK_UNLCK=0, locking=Mock())
        with patch.dict("sys.modules", {"msvcrt": crt}), patch.object(
            problem, "os", types.SimpleNamespace(name="nt"),
        ):
            problem._set_fem_cache_guard(42, release=False)
            problem._set_fem_cache_guard(42, release=True)
        self.assertEqual(crt.locking.call_args_list, [call(42, 2, 1), call(42, 0, 1)])
