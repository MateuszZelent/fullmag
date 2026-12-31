"""Exercise the actual read-only control probe against synthetic retained data."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from docker_build_control import BuildControlError
from test_docker_cache_retirement import FakeControl, FakeDocker
import docker_group_preservation as preservation

TOKEN = "a" * 32
HELPER = "b" * 64


@unittest.skipUnless(os.name == "posix" and shutil.which("flock"), "requires Linux file locks")
class PreservationTests(unittest.TestCase):
    def setUp(self):
        import fcntl
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.control = control = FakeControl(self.root)
        self.docker = FakeDocker()
        control.shared_labels = {"com.fullmag.toolchain.control.project": control.project}
        self.docker.add_volume(control.volume, control.shared_labels)
        control.namespace_registry_sha256 = None
        control._namespace_guard = lambda script: script
        control._assert_live_operation_helper = lambda operation: HELPER
        control.helper_args = lambda script: ["dummy", "run", "--mount",
            "type=volume,src=" + control.volume + ",dst=/control,volume-nocopy", "-c", script]
        self.operation = {"receipt": {"attempt": TOKEN, "phase": "cache-retirement"}}
        self.plan = {"private_group_cache": {"volume_name": control.volume}}
        self.ledger = self.root / "private/ledger/ledger"
        self.ledger.mkdir(parents=True)
        self.record = self.ledger / "HOST_RESOURCE_LEDGER.json"
        self.record.write_text('{"schema_version":"host_resource_ledger.v4","reservations":[]}')
        self.writer = self.ledger / "WRITER.lock"
        self.writer.touch()
        self.archive = self.root / "runtime-archives"
        self.archive.mkdir()
        (self.archive / "prior").write_bytes(b"old")
        (self.root / "active").write_text(TOKEN + "\n")
        self.lock = (self.root / "operation.lock").open("w")
        self.addCleanup(self.lock.close)
        fcntl.flock(self.lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        for obj in (patch.object(preservation, "bounded_capture", side_effect=self.launch),
                    patch.object(preservation, "docker_argv", side_effect=lambda *args: ["dummy", *args])):
            obj.start()
            self.addCleanup(obj.stop)

    def launch(self, argv, **kwargs):
        if argv[1] == "exec":
            self.assertIn(HELPER, argv)
        else:
            self.assertIn("readonly", argv[argv.index("--mount") + 1])
        script = argv[-1].replace("/control", self.root.as_posix())
        return subprocess.run(["bash", "-euo", "pipefail", "-c", script], capture_output=True, timeout=5)

    def capture(self, replay=False):
        return preservation.capture(self.control, None if replay else self.operation, self.plan,
                                    docker=self.docker, measure=True)

    def test_locked_probe_reports_allocations_and_replay_revalidates_exact_identity(self):
        result = self.capture()
        self.assertEqual(result["state"], "control_preserved")
        self.assertFalse(result["external_archive_verified"])
        self.assertFalse(result["removal_authorized"])
        self.assertEqual(result["pin"]["ledger_sha256"], hashlib.sha256(self.record.read_bytes()).hexdigest())
        self.assertGreater(result["allocated_bytes"], 0)
        self.assertGreater(result["content_bytes"]["private/ledger"], 0)
        self.assertGreater(result["content_bytes"]["runtime-archives"], 0)
        self.assertGreater(result["content_bytes"]["control_records"], 0)
        self.assertLess(result["content_bytes"]["control_records"], result["allocated_bytes"])
        self.assertEqual(result["external_export"], "not-implemented")
        self.lock.close()
        (self.root / "active").unlink()
        self.assertEqual(self.capture(replay=True)["pin"], result["pin"])

    def test_toolchain_only_does_not_invent_a_ledger(self):
        shutil.rmtree(self.root / "private")
        self.plan = {}
        result = self.capture()
        self.assertIsNone(result["pin"]["ledger_sha256"])
        self.assertEqual(result["content_bytes"]["private/ledger"], 0)

    def test_rejects_replaced_missing_partial_or_active_ledger(self):
        import fcntl
        for reason in ("active", "unknown", "bad-json", "alias", "missing", "locked", "inventory"):
            with self.subTest(reason=reason):
                if self.record.is_symlink():
                    self.record.unlink()
                self.record.write_text(json.dumps({"schema_version": "host_resource_ledger.v4",
                    "reservations": [{"state": reason if reason in ("active", "unknown") else "released"}]}))
                if reason == "bad-json":
                    self.record.write_bytes(b"{")
                if reason in ("alias", "missing"):
                    self.record.unlink()
                if reason == "alias":
                    self.record.symlink_to(self.root / "active")
                path = self.ledger / "HOST_INVENTORY_OWNER.lock" if reason == "inventory" else self.writer
                with path.open("a") as stream:
                    if reason in ("locked", "inventory"):
                        fcntl.flock(stream, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    with self.assertRaises(BuildControlError):
                        self.capture()

    def test_missing_role_dangling_links_mismatched_attempt_and_unheld_lease_block(self):
        self.ledger.parent.rename(self.root / "other")
        with self.assertRaises(BuildControlError):
            self.capture()
        (self.root / "private/ledger").symlink_to(self.root / "other")
        with self.assertRaises(BuildControlError):
            self.capture()
        (self.root / "private/ledger").unlink()
        (self.root / "other").rename(self.ledger.parent)
        (self.root / "active").write_text("f" * 32 + "\n")
        with self.assertRaises(BuildControlError):
            self.capture()
        (self.root / "active").write_text(TOKEN + "\n")
        self.lock.close()
        with self.assertRaises(BuildControlError):
            self.capture()

    def test_replay_never_accepts_an_active_helper_or_partial_export(self):
        with self.assertRaises(BuildControlError):
            self.capture(replay=True)
        self.control.records["group-ledger-generation.json"] = {
            "schema": "fullmag.docker-group-ledger-generation.v1", "generation": TOKEN,
            "compose_project": self.control.project, "archive_terminal_sha256": "c" * 64,
            "archive_terminal_path": "recreate-services/attempts/" + TOKEN + "/runtime-control-archive-terminal.json"}
        with self.assertRaises(BuildControlError):
            self.capture()

    def test_local_archive_must_retain_the_original_ledger_directory(self):
        old = self.archive / TOKEN
        old_ledger = old / "group-ledger"
        old_ledger.mkdir(parents=True)
        def pin(path):
            return str(path.stat().st_dev) + ":" + str(path.stat().st_ino)
        archive = {"generation": TOKEN, "external": False,
                   "archived_runtime_control_device_inode": pin(old),
                   "archived_group_ledger_device_inode": pin(old_ledger),
                   "fresh_group_ledger_device_inode": pin(self.ledger)}
        with patch.object(preservation, "retained_archive_pin", return_value=archive):
            self.assertEqual(self.capture()["pin"]["local_archive"], archive)
            old_ledger.rename(old / "retained")
            old_ledger.mkdir()
            with self.assertRaises(BuildControlError):
                self.capture()

    def test_readback_binds_complete_records_to_the_external_digest(self):
        rows = preservation.critical_records(TOKEN)
        files = {path: b"" for path in rows}
        files["private/ledger/ledger/HOST_RESOURCE_LEDGER.json"] = self.record.read_bytes()
        terminal = json.dumps(dict(schema="fullmag.docker-build-operation.v1", phase="development",
                                   state="succeeded", attempt=TOKEN, compose_project=self.control.project,
                                   control_volume=self.control.volume)).encode()
        files["development/current.json"] = files[rows[-1]] = terminal
        def verify(files, pin):
            return preservation.verify_readback(files, pin, self.control.project, self.control.volume, TOKEN)
        pin = preservation.readback_digest(files)
        self.assertFalse(verify(files, pin)["removal_authorized"])
        for path in files:
            modified = dict(files)
            modified.pop(path)
            with self.subTest(path=path), self.assertRaises(BuildControlError):
                verify(modified, preservation.readback_digest(modified))
        for path, data in (("active", b"busy"), ("../outside", b"unbound"),
                           (rows[-1], terminal + b" "), ("operation.lock", b"busy"),
                           ("private/ledger/ledger/HOST_RESOURCE_LEDGER.json",
                            b'{"schema_version":"host_resource_ledger.v4","reservations":[{"state":"active"}]}')):
            changed = {**files, path: data}
            with self.subTest(path=path), self.assertRaises(BuildControlError):
                verify(changed, preservation.readback_digest(changed))
        with self.assertRaises(BuildControlError):
            verify(files, "0" * 64)

    def test_mismatch_with_the_managed_stop_ledger_blocks_close(self):
        self.plan["group_close"] = {"evidence": {"ledger_sha256": "a" * 64}}
        with self.assertRaises(BuildControlError):
            self.capture()


if __name__ == "__main__":
    unittest.main()
