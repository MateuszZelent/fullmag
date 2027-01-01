import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import podman_closed_store as closed


@unittest.skipUnless(os.name == "posix", "rootless Podman")
class ClosedStoreTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        home = Path(temp.name).resolve()
        self.root = home / "source" / "_data"
        self.base = home / "archive" / "_data"
        self.base.mkdir(parents=True)
        self.target = self.root / closed.QA
        self.target.mkdir(parents=True)
        self.pin = b"f" * 64
        (self.target / ".fullmag-qa-abi").write_bytes(self.pin)
        self.lib = self.target / "backend-dev/deps/lib"
        self.lib.parent.mkdir(parents=True)
        self.lib.write_bytes(b"test artifact")
        self.ledger = self.root / closed.LEDGER / "HOST_RESOURCE_LEDGER.json"
        self.ledger.parent.mkdir(parents=True)
        self.ledger.write_bytes(b"ledger")
        self.proof = self.root / "control.json"
        self.proof.write_bytes(b"owner")
        self.token = "0" * 32
        self.row = {"worktree_id": "sample"}
        self.enterContext(patch.object(closed, "QA_UID", os.getuid()))
        self.real_pin = closed.qa_pin
        self.enterContext(patch.object(closed, "qa_pin", return_value=self.pin))

    def export(self):
        return closed.export(self.root, self.base, self.token)

    def test_roundtrip_replay_and_confirmation(self):
        import tarfile
        data = self.export()
        path = self.base / self.token / "records.tar.gz"
        restored = self.base / "readback"
        with tarfile.open(path) as reader:
            reader.extractall(restored, filter="data")
        for entry in self.proof, self.ledger:
            self.assertEqual((restored / entry.relative_to(self.root)).read_bytes(), entry.read_bytes())
        self.assertFalse((restored / closed.QA).exists())
        key = closed.identity(self.target)
        for confirmation in (None, "other"):
            self.assertEqual(closed.retire_qa(self.root, self.row, confirmation, key),
                             "retained-confirmation-required")
            self.assertTrue(self.lib.exists())
        self.assertEqual(closed.retire_qa(self.root, self.row, "sample", key), "retired")
        self.assertFalse(self.target.exists())
        self.assertEqual(self.export(), data)
        self.assertEqual(self.ledger.read_bytes(), b"ledger")

    def test_missing_ledger_or_changed_archive_fails(self):
        self.export()
        path = self.base / self.token / "records.tar.gz"
        data = path.read_bytes()
        path.write_bytes(data + b"x")
        with self.assertRaisesRegex(ValueError, "checksum"):
            self.export()
        path.write_bytes(data)
        self.ledger.unlink()
        with self.assertRaisesRegex(ValueError, "identity"):
            self.export()
        self.assertTrue(self.lib.exists())

    def test_missing_member_rejected_even_with_updated_checksum(self):
        import tarfile
        data = self.export()
        path = self.base / self.token / "records.tar.gz"
        with tarfile.open(path, "w:gz") as reader:
            reader.add(self.proof, "control.json")
        data["sha256"] = closed.digest(path)
        path.with_name("receipt.json").write_text(json.dumps(data))
        with self.assertRaisesRegex(ValueError, "member mismatch"):
            self.export()

    def test_qa_links_foreign_files_and_identity_changes_block_removal(self):
        key = closed.identity(self.target)
        with self.assertRaises(ValueError):
            closed.retire_qa(self.root, self.row, "sample", "foreign")
        with self.assertRaises(ValueError):
            closed.qa_tree(self.target, b"wrong")
        for path, create in (
            (self.root / "alias", lambda p: p.hardlink_to(self.lib)),
            (self.lib.parent / "link", lambda p: p.symlink_to(self.ledger)),
            (self.target / "unknown", lambda p: p.touch()),
        ):
            create(path)
            with self.assertRaises(ValueError):
                closed.retire_qa(self.root, self.row, "sample", key)
            path.unlink()
        self.assertTrue(self.lib.exists())

    def test_independent_contender_cannot_take_held_lock(self):
        from contextlib import ExitStack
        path = self.root / "operation.lock"
        path.touch()
        with ExitStack() as stack:
            closed.lock(stack, path)
            with self.assertRaises(BlockingIOError):
                closed.lock(stack, path)
        with ExitStack() as stack:
            closed.lock(stack, path)

    def test_require_producer_in_same_group_when_last_toolchain_changed(self):
        old = '1' * 32
        new = '2' * 32
        for phase in ("development", "verification"):
            for attempt in (old, new):
                folder = self.root / phase / "attempts" / attempt
                folder.mkdir(parents=True)
                doc = dict(attempt=attempt, phase=phase, state="succeeded",
                           compose_project="example", control_volume="volume",
                           backend_container=attempt * 2, backend_container_id=attempt * 2)
                (folder / "terminal.json").write_text(json.dumps(doc))
            (folder.parents[1] / "current.json").write_text(json.dumps(doc))
        with patch.object(closed, "compose_pin", side_effect=lambda _, d: (
                self.pin if d["attempt"] == old else b"x")):
            self.assertEqual(self.real_pin(self.root), self.pin)
            check = self.root / "verification/attempts" / old / "terminal.json"
            check.write_text(json.dumps(dict(json.loads(check.read_text()), state="failed-confirmed")))
            with self.assertRaisesRegex(ValueError, "producer"):
                self.real_pin(self.root)

    def test_release_requires_separate_matching_operator_pin_and_absent_qa(self):
        from unittest.mock import Mock
        from bootstrap_docker_toolchain import control_volume_name
        project = "fullmag-worktree-sample"
        name = control_volume_name(project)
        binding = Mock(engine="podman", native_argv=lambda *args: list(args))
        proof = dict(sha256="e" * 64, volume=name)
        row = dict(podman_archive=dict(external_archive_verified=True, archive=proof))
        result = dict(archive=proof, qa="retained-confirmation-required")
        with patch.object(closed, "bind", return_value=(project, dict(control_volume=name))), \
                patch.object(closed.subprocess, "check_output", side_effect=[name, "another"]) as run:
            with self.assertRaises(ValueError):
                closed.release_volume(binding, row, result, proof["sha256"])
            result.update(qa="absent")
            with self.assertRaises(ValueError):
                closed.release_volume(binding, row, result, "b" * 64)
            run.assert_not_called()
            closed.release_volume(binding, row, result, proof["sha256"])
            self.assertEqual(run.call_args_list[0].args[0], ["volume", "rm", name])
            self.assertEqual(result["retired_volume"], name)

    def test_isolated_endpoint_is_not_a_primary_archive_source(self):
        socket = f"/run/user/{os.getuid()}/primary.sock"
        with patch("fullmag_storage.storage_dotenv", return_value={"FULLMAG_PODMAN_SOCKET": socket}):
            self.assertTrue(closed.primary_endpoint(self.root, dict(endpoint="unix://" + socket)))
            self.assertFalse(closed.primary_endpoint(self.root, dict(endpoint="unix://" + socket + ".other")))
