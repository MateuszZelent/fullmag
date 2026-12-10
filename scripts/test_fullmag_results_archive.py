#!/usr/bin/env python3
"""Focused tests for the host-only archived-result broker."""

from __future__ import annotations

import hashlib
import io
import json
import os
import stat
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import fullmag_results_archive as broker_module


ARCHIVE_KEY = "a" * 64
RUN_ID = "run-live-archive-broker-test"
PREFIX = "propagate-attempt-1"
FINISHED_AT = "2026-12-01T10:20:30+00:00"


def _file_member(archive: tarfile.TarFile, name: str, data: bytes) -> None:
    member = tarfile.TarInfo(name)
    member.type = tarfile.REGTYPE
    member.mode = 0o600
    member.size = len(data)
    archive.addfile(member, io.BytesIO(data))


def _directory_member(archive: tarfile.TarFile, name: str) -> None:
    member = tarfile.TarInfo(name)
    member.type = tarfile.DIRTYPE
    member.mode = 0o700
    member.size = 0
    archive.addfile(member)


class ResultArchiveBrokerTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temporary = tempfile.TemporaryDirectory(prefix="result-archive-broker-")
        self.base = Path(self.temporary.name)
        self.storage = self.base / "storage"
        self.user_data = self.storage / "user-data"
        self.workspace = self.user_data / "fullmag-worktree-broker-test"
        self.archive_root = self.base / "remote-share"
        self.storage.mkdir()
        self.user_data.mkdir()
        self.workspace.mkdir()
        os.chmod(self.workspace, 0o750)
        self.archive_root.mkdir()
        self.record = self._write_fixture()
        self.broker = broker_module.ResultArchiveBroker(
            self.storage, self.archive_root, self.workspace
        )
        self.broker._check_remote_archive_root = self._open_fixture_archive_root

    def tearDown(self) -> None:
        self.temporary.cleanup()

    def _open_fixture_archive_root(self):
        descriptor = os.open(
            self.archive_root,
            os.O_RDONLY | getattr(os, "O_DIRECTORY", 0) | getattr(os, "O_NOFOLLOW", 0),
        )
        return descriptor, self.archive_root

    def _write_fixture(self) -> dict:
        run_manifest = {
            "schema": broker_module.RUN_SCHEMA,
            "status": "completed",
            "run_id": RUN_ID,
            "finished_at": FINISHED_AT,
            "exit_code": 0,
            "source": {"kind": "script", "path": "/old/project/sweep.py"},
            "outputs": [{"kind": "zarr", "path": "result.zarr"}],
        }
        manifest_raw = (json.dumps(run_manifest, sort_keys=True) + "\n").encode()
        archive_stream = io.BytesIO()
        with tarfile.open(fileobj=archive_stream, mode="w", format=tarfile.PAX_FORMAT) as archive:
            _directory_member(archive, PREFIX)
            _directory_member(archive, f"{PREFIX}/result.zarr")
            _file_member(archive, f"{PREFIX}/fullmag-run.json", manifest_raw)
            _file_member(archive, f"{PREFIX}/result.zarr/.zgroup", b'{"zarr_format":2}\n')
            _file_member(archive, "sweep.py", b"from fullmag import Study\n")
        archive_raw = archive_stream.getvalue()
        archive_sha = hashlib.sha256(archive_raw).hexdigest()
        manifest_sha = hashlib.sha256(manifest_raw).hexdigest()
        archive_relative = "2026-12-01/sweep-result/result.tar"
        tar_path = self.archive_root / archive_relative
        tar_path.parent.mkdir(parents=True)
        tar_path.write_bytes(archive_raw)
        receipt = {
            "key": ARCHIVE_KEY,
            "source_folder": "/old/project/propagate-attempt-1",
            "run_id": RUN_ID,
            "finished_at": FINISHED_AT,
            "manifest_sha256": manifest_sha,
            "archive_sha256": archive_sha,
            "archive_bytes": len(archive_raw),
            "members": 5,
            "neighboring_script": "/old/project/sweep.py",
            "neighboring_script_sha256": None,
        }
        (tar_path.parent / "archive.json").write_text(json.dumps(receipt), encoding="utf-8")
        (tar_path.parent / "SHA256SUMS").write_text(
            f"{archive_sha}  result.tar\n", encoding="ascii"
        )
        row = {
            "status": "local_copy_removed",
            "restore_verified": True,
            "run_id": RUN_ID,
            "source_folder": "/old/project/propagate-attempt-1",
            "completed_at": FINISHED_AT,
            "archive_bytes": len(archive_raw),
            "archive_relative_path": archive_relative,
            "archive_sha256": archive_sha,
            "manifest_sha256": manifest_sha,
            "original_prefix": PREFIX,
            "source_files_verified": 7,
            "checks": {},
        }
        self._write_catalog(row)
        return row

    def _write_catalog(self, row: dict) -> None:
        catalog = {
            "schema": broker_module.CATALOG_SCHEMA,
            "archive_root_env": "FULLMAG_RESULTS_ARCHIVE_ROOT",
            "results": {ARCHIVE_KEY: row},
        }
        (self.storage / broker_module.CATALOG_NAME).write_text(
            json.dumps(catalog), encoding="utf-8"
        )

    def test_list_reads_local_catalog_without_touching_archive_root(self) -> None:
        missing_root = self.base / "not-mounted"
        broker = broker_module.ResultArchiveBroker(self.storage, missing_root, self.workspace)
        rows = broker.list_entries()
        self.assertEqual(len(rows), 1)
        self.assertEqual(rows[0]["id"], ARCHIVE_KEY)
        self.assertEqual(rows[0]["run_id"], RUN_ID)
        self.assertEqual(rows[0]["name"], PREFIX)
        self.assertIsNone(rows[0]["restored_path"])
        self.assertFalse(missing_root.exists())

    def test_restore_publishes_complete_bundle_and_duplicate_reuses_it(self) -> None:
        restored = self.broker.restore(ARCHIVE_KEY)
        self.assertEqual(restored, f"archive-restores/{ARCHIVE_KEY}/{PREFIX}")
        restore_root = self.workspace / restored
        self.assertEqual(
            (restore_root / "result.zarr" / ".zgroup").read_bytes(),
            b'{"zarr_format":2}\n',
        )
        self.assertEqual(
            (self.workspace / "archive-restores" / ARCHIVE_KEY / "sweep.py").read_bytes(),
            b"from fullmag import Study\n",
        )
        manifest = restore_root / "fullmag-run.json"
        self.assertEqual(
            hashlib.sha256(manifest.read_bytes()).hexdigest(),
            self.record["manifest_sha256"],
        )
        marker = self.workspace / "archive-restores" / ARCHIVE_KEY / broker_module.RESTORE_MARKER
        self.assertTrue(marker.is_file())
        self.assertEqual(
            self.broker.list_entries()[0]["restored_path"],
            f"archive-restores/{ARCHIVE_KEY}/{PREFIX}",
        )

        def unexpected_share_access():
            raise AssertionError("verified duplicate restore must not access the archive share")

        self.broker._check_remote_archive_root = unexpected_share_access
        self.assertEqual(self.broker.restore(ARCHIVE_KEY), restored)

    def test_failed_manifest_check_leaves_no_published_or_staging_data(self) -> None:
        changed = dict(self.record)
        changed["manifest_sha256"] = "f" * 64
        self._write_catalog(changed)
        receipt_path = self.archive_root / self.record["archive_relative_path"]
        receipt = json.loads((receipt_path.parent / "archive.json").read_text(encoding="utf-8"))
        receipt["manifest_sha256"] = changed["manifest_sha256"]
        (receipt_path.parent / "archive.json").write_text(json.dumps(receipt), encoding="utf-8")
        broker = broker_module.ResultArchiveBroker(self.storage, self.archive_root, self.workspace)
        broker._check_remote_archive_root = self._open_fixture_archive_root

        with self.assertRaises(broker_module.BrokerError) as caught:
            broker.restore(ARCHIVE_KEY)
        self.assertEqual(caught.exception.kind, "invalid_archive")
        root = self.workspace / "archive-restores"
        self.assertFalse((root / ARCHIVE_KEY).exists())
        self.assertEqual(list(root.glob(".staging-*")), [])

    def test_local_copy_conflict_does_not_replace_existing_files(self) -> None:
        restored = self.workspace / self.broker.restore(ARCHIVE_KEY)
        archive_file = restored / "result.zarr" / ".zgroup"
        archive_file.write_bytes(b"locally modified")

        with self.assertRaises(broker_module.BrokerError) as caught:
            self.broker.restore(ARCHIVE_KEY)
        self.assertEqual(caught.exception.kind, "invalid_archive")
        self.assertEqual(archive_file.read_bytes(), b"locally modified")

    def test_hashes_exact_tar_stream_before_any_publication(self) -> None:
        tar_path = self.archive_root / self.record["archive_relative_path"]
        raw = tar_path.read_bytes()
        self.assertIn(b'{"zarr_format":2}\n', raw)
        tar_path.write_bytes(raw.replace(b'{"zarr_format":2}\n', b'{"zarr_format":3}\n', 1))

        with self.assertRaises(broker_module.BrokerError) as caught:
            self.broker.restore(ARCHIVE_KEY)
        self.assertEqual(caught.exception.kind, "invalid_archive")
        root = self.workspace / "archive-restores"
        self.assertFalse((root / ARCHIVE_KEY).exists())
        self.assertEqual(list(root.glob(".staging-*")), [])


if __name__ == "__main__":
    unittest.main()
