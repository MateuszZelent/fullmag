"""Private ledgers and fake devices only. No driver, live API or user storage."""

import errno
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

import fullmag.gpu_selection as gpu


GPU = "GPU-00000000-0000-0000-0000-000000000001"
OTHER = "GPU-00000000-0000-0000-0000-000000000002"


class LocalReservationTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.ledger = Path(directory.name) / "gpu-reservations.v1.json"
        self.live = self.mock("_active_live_client", return_value=(None, False))
        self.mock("discover_cuda_device_uuids", return_value=[GPU])
        self.mock("_detect_compiled_cuda_architectures", return_value=())
        self.mock("_local_boot_id", return_value=None)
        self.mock("_local_pid_namespace_id", return_value=None)
        telemetry = patch.object(gpu.subprocess, "check_output", return_value=(
            f"0, {GPU}, Fake, 00000000:01:00.0, 8.6, 10240, 8192, 2048, 15, 10, 52"
        ))
        telemetry.start()
        self.addCleanup(telemetry.stop)

    def mock(self, name, **kwargs):
        item = patch.object(gpu, name, **kwargs)
        self.addCleanup(item.stop)
        return item.start()

    def reserve(self):
        return gpu.reserve_gpu(GPU, reservations_path=self.ledger)

    def test_rust_default_empty_reservations_array_is_supported(self):
        # Rust deserializes a missing reservations field using Vec::default().
        header = dict(schema_version=gpu.GPU_RESERVATIONS_SCHEMA_V1, updated_at_unix_ms=1)
        self.ledger.write_text(json.dumps(header))
        self.assertEqual(gpu._local_list_active_reservations(self.ledger), [])
        self.assertEqual(json.loads(self.ledger.read_text()), header)
        with self.reserve() as lease:
            self.assertTrue(lease.active)
        self.assertEqual(gpu._local_list_active_reservations(self.ledger), [])

    def test_bad_existing_ledger_is_never_reinitialized_or_pruned(self):
        header = dict(schema_version=gpu.GPU_RESERVATIONS_SCHEMA_V1, updated_at_unix_ms=1, reservations=[])
        invalid = [
            b"{", b"", b"\xff", b"[]", b'{"reservations":[]}',
            b'{"schema_version":"fullmag.gpu_reservations.v1","updated_at_unix_ms":1,'
            b'"reservations":[{}],"reservations":[]}',
        ]
        for change in (dict(schema_version="future"), dict(updated_at_unix_ms=True),
                       dict(reservations={}), dict(reservations=[{}]),
                       dict(reservations=[{"expires_at_unix_ms": 0}]),
                       dict(pending_handoff_rollbacks="broken"), dict(pending_owner_releases=[None])):
            invalid.append(json.dumps({**header, **change}).encode())
        for data in invalid:
            with self.subTest(data=data):
                self.ledger.write_bytes(data)
                with self.assertRaises(ValueError):
                    self.reserve()
                self.assertEqual(self.ledger.read_bytes(), data)

    def test_unreadable_existing_file_is_not_treated_as_missing(self):
        self.ledger.write_bytes(b"untouched")
        with patch.object(Path, "read_text", side_effect=PermissionError("read denied")):
            with self.assertRaises(PermissionError):
                self.reserve()
        self.assertEqual(self.ledger.read_bytes(), b"untouched")

    def test_failed_pid_query_is_not_evidence_of_a_dead_owner(self):
        with patch.object(os, "kill", side_effect=OSError(errno.EIO, "probe failed")):
            self.assertTrue(gpu._is_local_pid_alive(43))
        with patch.object(os, "kill", side_effect=ProcessLookupError()):
            self.assertFalse(gpu._is_local_pid_alive(43))

    def test_unrelated_lock_error_is_not_retried(self):
        backend = Mock(LOCK_NB=4, LOCK_EX=2, LOCK_UN=8)
        backend.flock.side_effect = OSError(errno.EIO, "storage unavailable")
        with patch.object(gpu, "fcntl", backend):
            with self.assertRaisesRegex(OSError, "storage unavailable"):
                self.reserve()
        backend.flock.assert_called_once()
        self.assertFalse(self.ledger.exists())

    def test_local_release_retries_only_after_failed_publication(self):
        lease = self.reserve()
        before = self.ledger.read_bytes()
        with patch.object(os, "replace", side_effect=OSError(errno.ENOSPC, "full")):
            with self.assertRaises(OSError):
                lease.release()
        self.assertTrue(lease.active)
        self.assertEqual(self.ledger.read_bytes(), before)
        self.assertEqual(list(self.ledger.parent.glob("*.tmp-*")), [])
        lease.release()
        self.assertFalse(lease.active)
        self.assertEqual(json.loads(self.ledger.read_bytes())["reservations"], [])
        with patch.object(gpu, "_locked_reservations", side_effect=AssertionError):
            lease.release()

    def test_stale_local_handle_cannot_renew_or_remove_a_successor(self):
        lease = self.reserve()
        doc = json.loads(self.ledger.read_bytes())
        doc["reservations"][0].update(owner_generation="new", api_instance_id="worker-2")
        changed = json.dumps(doc).encode()
        self.ledger.write_bytes(changed)
        with self.assertRaises(RuntimeError):
            lease.renew(ttl_s=1)
        lease.release()
        self.assertEqual(self.ledger.read_bytes(), changed)

    def test_rust_record_and_recovery_metadata_survive_a_round_trip(self):
        now = gpu._now_unix_ms()
        record = dict(reservation_id="r", gpu_uuid=OTHER, gpu_name="Fake 2", owner_kind="session",
                      owner_id="s", owner_label="session", owner_generation="instance:7",
                      created_at_unix_ms=now, heartbeat_at_unix_ms=now, expires_at_unix_ms=now+60000)
        target = dict(reservation_id="r", owner_generation="instance:7")
        doc = dict(schema_version=gpu.GPU_RESERVATIONS_SCHEMA_V1, updated_at_unix_ms=now,
                   reservations=[record], pending_owner_releases=[
                       dict(owner_kind="session", owner_id="s", targets=[target], requested_at_unix_ms=now)],
                   pending_handoff_rollbacks=[dict(owner_kind="session", new_owner_id="s",
                       remove_target=target, restore_records=[record], recorded_at_unix_ms=now)])
        self.ledger.write_text(json.dumps(doc), encoding="utf-8")
        with self.reserve() as lease:
            lease.renew(ttl_s=60)
            with self.assertRaisesRegex(RuntimeError, "gpu_reservation_conflict"):
                self.reserve()
        after = json.loads(self.ledger.read_bytes())
        self.assertGreaterEqual(after.pop("updated_at_unix_ms"), doc.pop("updated_at_unix_ms"))
        self.assertEqual(after, doc)

    @unittest.skipUnless(gpu.fcntl is not None, "POSIX flock only")
    def test_other_process_holds_rust_sidecar_until_local_timeout(self):
        sidecar = self.ledger.with_name(self.ledger.name + ".lock")
        script = ("import fcntl,sys\nf=open(sys.argv[1],'a+b')\n"
                  "fcntl.flock(f,fcntl.LOCK_EX)\nprint('locked',flush=True)\nsys.stdin.read(1)")
        with subprocess.Popen([sys.executable, "-B", "-c", script, str(sidecar)],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as holder:
            try:
                self.assertEqual(holder.stdout.readline(), b"locked\n")
                flock = gpu.fcntl.flock

                def checked(fd, flags):
                    # A regression must fail this test without hanging the suite.
                    if flags & gpu.fcntl.LOCK_EX:
                        self.assertTrue(flags & gpu.fcntl.LOCK_NB)
                    flock(fd, flags)

                with patch.object(gpu.fcntl, "flock", side_effect=checked), \
                     patch.object(gpu, "_LEDGER_LOCK_TIMEOUT_S", .02, create=True):
                    with self.assertRaisesRegex(TimeoutError, "gpu-reservations"):
                        self.reserve()
                self.assertFalse(self.ledger.exists())
            finally:
                holder.communicate(b"x", timeout=5)
        with self.reserve() as lease:
            self.assertTrue(lease.active)

    def test_windows_lock_contention_and_unsupported_platform(self):
        crt = Mock(LK_NBLCK=2, LK_UNLCK=0)
        crt.locking.side_effect = [OSError(errno.EACCES, "busy"), None, None]
        with patch.object(gpu, "fcntl", None), patch.object(gpu, "msvcrt", crt, create=True):
            with gpu._locked_reservations(self.ledger):
                pass
        self.assertEqual([c.args[1:] for c in crt.locking.call_args_list], [(2, 1), (2, 1), (0, 1)])
        with patch.object(gpu, "fcntl", None), patch.object(gpu, "msvcrt", None, create=True):
            with self.assertRaises(RuntimeError):
                self.reserve()
        self.assertFalse(self.ledger.exists())

    def test_session_delete_without_id_is_not_replayed(self):
        client = Mock()
        self.live.return_value = (client, False)
        client.sessions.reserve_gpu.return_value = dict(reservation=dict(
            reservation_id="a", gpu_uuid=GPU, expires_at_unix_ms=gpu._now_unix_ms()+60000))
        lease = self.reserve()

        def release():
            if client.sessions.release_gpu.call_count == 1:
                lease.release()
            raise OSError("ambiguous response")

        client.sessions.release_gpu.side_effect = release
        lease.release()
        lease.release()
        client.sessions.release_gpu.assert_called_once_with()
