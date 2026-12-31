"""A lost QA observer cannot authorize disk settlement on its own."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from docker_build_control import canonical
from docker_verification_timeout import failed_receipt, inode, sha
import podman_verification_settlement as recovery


@unittest.skipUnless(sys.platform == "linux", "Podman lock witness")
class EvidenceTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.build = self.root / "private/backend"
        self.build.mkdir(parents=True)
        self.attempt = "a" * 32
        self.folder = self.root / "verification/attempts" / self.attempt
        self.archive = self.folder / "interrupted"
        self.archive.mkdir(parents=True)
        self.leases = [self.root / "operation.lock", self.build / ".fullmag-backend-runtime.lock"]
        keys = []
        for path in self.leases:
            with path.open("wb") as fd:
                keys.append(inode(fd.fileno()))
        self.raw = canonical({"state": "outcome-unknown-resources-retained", "phase": "verification"})
        self.plan = dict(pin=dict(attempt=self.attempt, lease_inode=keys[0], started_at=100,
                                  iteration_sha256=sha(b"iteration"), verified=sha(b"prior"),
                                  original_sha256=sha(self.raw)),
                         witness=dict(boot=Path("/proc/sys/kernel/random/boot_id").read_text().strip(),
                                      processes=[[1, 45]]), runtime_lock=keys[1])
        self.digest = sha(canonical(self.plan))
        self.terminal = failed_receipt(self.raw, self.digest)
        self.files = {
            "iteration/current.json": b"iteration",
            "verification/current.json": self.terminal,
            "verification/verified.json": b"prior",
            self.folder / "build.log": b"",
            self.folder / "receipt.json": self.terminal,
            self.folder / "terminal.json": self.terminal,
            self.archive / "plan.json": canonical(self.plan),
            self.archive / "previous-current.json": b"prior",
            self.archive / "original.json": self.raw,
        }
        for path, data in self.files.items():
            (self.root / path).parent.mkdir(parents=True, exist_ok=True)
            (self.root / path).write_bytes(data)

    def verify(self, rows=None):
        with patch.object(recovery, "processes", return_value=[[1, 45]] if rows is None else rows):
            recovery.witness(self.root, self.build, self.attempt, self.digest, sha(self.terminal), lambda stable: stable())

    def test_requires_matching_documents_and_unchanged_process_set(self):
        self.verify()
        for path, data in self.files.items():
            with self.subTest(path=path):
                (self.root / path).write_bytes(b"changed")
                with self.assertRaises((RuntimeError, ValueError)):
                    self.verify()
                (self.root / path).write_bytes(data)
        with self.assertRaises(RuntimeError):
            self.verify([[1, 45], [50, 200]])

    def test_fifo_cannot_hold_the_verification_locks(self):
        path = self.folder / "build.log"
        path.unlink()
        os.mkfifo(path)
        # Use a subprocess so a regression cannot block the test suite.
        result = subprocess.run(
            [sys.executable, "-B", "-c",
             "from docker_volume_verification_interrupted import _read_regular\n"
             "from pathlib import Path\n"
             f"_read_regular(Path({str(path)!r}))\n"],
            cwd=Path(__file__).resolve().parent, capture_output=True, timeout=3,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"not bounded regular data", result.stderr)

    def test_guest_deadline_releases_lock_if_observer_never_replies(self):
        # Exercise the guest lifetime with a short deadline and a lost peer.
        import signal
        code = recovery.guest_code().split("\nwitness(Path(")[0]
        code += "\nhold(lambda: None)\n"
        with subprocess.Popen([sys.executable, "-B", "-c", code.replace("signal.alarm(180)", "signal.alarm(1)")],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as guard:
            try:
                self.assertEqual(guard.stdout.readline(), b"LOCKED\n")
                self.assertEqual(guard.wait(timeout=4), -signal.SIGALRM)
            finally:
                guard.stdin.close()

    def test_no_active_lease_and_no_replaced_lock(self):
        import fcntl
        (self.root / "active").write_bytes(b"other")
        with self.assertRaises(RuntimeError):
            self.verify()
        (self.root / "active").unlink()
        for path in self.leases:
            with path.open("rb") as fd:
                fcntl.flock(fd, fcntl.LOCK_EX)
                with self.assertRaises(BlockingIOError):
                    self.verify()
        self.leases[0].rename(self.root / "former")
        self.leases[0].touch()
        with self.assertRaises(RuntimeError):
            self.verify()
