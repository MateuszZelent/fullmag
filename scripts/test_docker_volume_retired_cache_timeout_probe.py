"""Refusals for the pre-Compose cache timeout after an exact native retirement."""
import tempfile
from types import SimpleNamespace
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

import docker_volume_retired_cache_timeout_probe as probe


class EvidenceTests(unittest.TestCase):
    def test_only_the_partial_proof_may_appear_in_the_attempt(self):
        names = sorted(probe.ATTEMPT_FILES | {probe.PROOF})
        self.assertEqual(probe.attempt_entries(names), sorted(probe.ATTEMPT_FILES))
        for name in ("terminal.json", "compose.json", "unknown-receipt.json", ".publish.abc", "group-ledger.json"):
            with self.subTest(name=name), self.assertRaises(ValueError):
                probe.attempt_entries(names + [name])
        with self.assertRaises(ValueError):
            probe.attempt_entries(sorted(probe.ATTEMPT_FILES - {"backend-cache.json"}))

    def test_cache_diff_is_only_the_original_helper(self):
        helper = "1" * 64
        old = {"group_helper_id": "2" * 64, "unit_key": "unit"}
        fresh = dict(old, group_helper_id=helper)
        registry = {"schema": "fullmag.private-group-cache-registry.v1", "state": "ready", "profile": old}
        probe.match_historical_cache(old, fresh, registry, helper)
        for previous, result, stored in (
            (old, dict(fresh, unit_key="other"), registry),
            (old, fresh, dict(registry, profile=fresh)),
            (fresh, fresh, dict(registry, profile=fresh)),
            (old, dict(fresh, group_helper_id="3" * 64), registry),
        ):
            with self.subTest(previous=previous, result=result), self.assertRaises(ValueError):
                probe.match_historical_cache(previous, result, stored, helper)

    def test_literal_network_from_both_stopped_roles_is_required(self):
        name, net = "test_fullmag", "3" * 64
        pair = {role: {"HostConfig": {"NetworkMode": name}, "NetworkSettings": {
            "Networks": {name: {"NetworkID": net, "EndpointID": ""}}}} for role in ("backend", "frontend")}
        self.assertEqual(probe.historical_network(pair, name), net)
        for key, wrong in (("EndpointID", "4" * 64), ("NetworkID", "5" * 64)):
            with self.subTest(key=key):
                original = pair["backend"]["NetworkSettings"]["Networks"][name][key]
                pair["backend"]["NetworkSettings"]["Networks"][name][key] = wrong
                with self.assertRaises(ValueError):
                    probe.historical_network(pair, name)
                pair["backend"]["NetworkSettings"]["Networks"][name][key] = original

    def test_volume_reads_refuse_symlinks_hardlinks_and_oversize(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root / "ordinary").write_bytes(b"abc")
            (root / "link").symlink_to(root / "ordinary")
            (root / "dir").symlink_to(root, target_is_directory=True)
            reader = probe.VolumeTree(root)
            self.assertEqual(reader.read("ordinary"), b"abc")
            for invalid in ("link", "dir/ordinary", "../ordinary"):
                with self.subTest(invalid=invalid), self.assertRaises((ValueError, OSError)):
                    reader.read(invalid)
            with patch.object(probe, "LIMIT", 2), self.assertRaises(ValueError):
                reader.read("ordinary")
            (root / "hard").hardlink_to(root / "ordinary")
            with self.assertRaises(ValueError):
                reader.read("ordinary")

    def test_owner_process_ledger_and_provenance_match_cold_stop_bytes(self):
        arc, old = "archive", "old/"
        owner = "owner"
        docs = {
            "archive/runtime-services/OWNER.json": {"owner_token": owner},
            "archive/runtime-service/process-tree.json": {"state": "shutdown_unknown"},
            "backend/runtime-provenance.json": {"commit": "old-commit", "source_snapshot_sha256": "source",
                                                "build_receipt_sha256": "build"},
        }
        hashes = {
            "archive/runtime-services/OWNER.json": "owner", "archive/runtime-service/process-tree.json": "process",
            "archive/runtime-service/docker-all.json": "config", "old/provenance.json": "provenance",
            "backend/runtime-provenance.json": "provenance", "old/backend-build-receipt.json": "build",
            "archive/runtime-services/owner/prepare": "log", "archive/group-ledger/reservation": "empty",
        }
        cold = {
            "owner_sha256": "owner", "process_sha256": "process", "config_sha256": "config",
            "process": {"state": "shutdown_unknown"}, "ledger": {"reservation_count": 0, "files": {"reservation": "empty"}},
            "backend_id": "backend", "build_commit": "old-commit", "source_snapshot_sha256": "source",
            "package": {"runtime_provenance_sha256": "provenance", "build_receipt_sha256": "build"},
            "scheduler_log_hashes": {"prepare": "log"},
        }
        ids = {"backend": "backend"}
        probe._check_archive_records(docs, hashes, arc, old, ids, cold)
        for path in hashes:
            with self.subTest(path=path), self.assertRaises(ValueError):
                probe._check_archive_records(docs, dict(hashes, **{path: "changed"}), arc, old, ids, cold)
        for change in ({"backend_id": "other"}, {"process": {"state": "ready"}}, {"build_commit": "new-commit"},
                       {"source_snapshot_sha256": "other"}, {"ledger": {"reservation_count": 1}}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                probe._check_archive_records(docs, hashes, arc, old, ids, dict(cold, **change))

    def test_activation_or_replaced_empty_ledger_cannot_count_as_absent(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            tree = probe.VolumeTree(root)
            tree.absent("activation/active")
            (root / "activation").mkdir()
            (root / "activation" / "active").write_text("new attempt")
            with self.assertRaises(ValueError):
                tree.absent("activation/active")
            (root / "invalid").symlink_to(root / "absent")
            with self.assertRaises(ValueError):
                tree.absent("invalid")
            (root / "ledger").mkdir()
            self.assertEqual(tree.directory("ledger")[0], [])
            before = tree.directory("ledger")[1]
            (root / "ledger").rename(root / "old-ledger")
            (root / "ledger").mkdir()
            self.assertNotEqual(before, tree.directory("ledger")[1])

    def test_historical_current_must_still_equal_the_original_terminal(self):
        old = "a" * 32
        path = "development/attempts/" + old + "/"
        terminal = {"schema": "fullmag.docker-build-operation.v1", "phase": "development", "state": "failed-confirmed",
                    "attempt": old, "compose_project": "group", "control_volume": "volume"}
        snap = {"previous": old, "retire": "b" * 32, "stop": "c" * 32, "documents": {path + "terminal.json": terminal},
                "files_sha256": {path + "receipt.json": "old", path + "terminal.json": "old",
                                 "development/current.json": "new"}}
        with self.assertRaisesRegex(ValueError, "original terminal or publication differs"):
            probe._check_history(SimpleNamespace(project="group", volume="volume"), Path("/source"), snap, "archive", "image")

    def test_incomplete_receipt_or_a_later_service_phase_is_refused(self):
        attempt = "a" * 32
        root = "development/attempts/" + attempt + "/"
        receipt = {"inputs": {}, "backend_container": "new"}
        snap = {"documents": {root + "receipt.json": receipt}, "files_sha256": {root + "receipt.json": "digest"},
                "previous": "b" * 32}
        for pin in ("different", "digest"):
            with self.subTest(pin=pin), self.assertRaisesRegex(ValueError, "wrong receipt"):
                probe._check_attempt(SimpleNamespace(identity={}), Path("/source"), snap, attempt, "helper", pin)

    def test_running_exec_or_retired_incarnation_refuses_before_reading_the_volume(self):
        import docker_volume_activation_reconcile as activation
        import docker_volume_network_failure_reconcile as inventory
        helper = "1" * 64
        old = "2" * 64
        control = SimpleNamespace(project="group", volume="volume", identity={"network_name": "group_fullmag"},
                                  _inspect_operation_helper=Mock(return_value=helper))
        for rows, denied, message in (([{"Id": helper, "ExecIDs": ["3" * 64]}], [], "active exec"),
                                      ([{"Id": helper}, {"Id": old}], [old], "retired container ID")):
            with self.subTest(message=message), patch.object(activation, "_validate_helper_logged", return_value="READY\nLOGGED\n"), \
                    patch.object(inventory, "_control_volume_evidence", return_value={"control_volume_mountpoint": "/data"}), \
                    patch.object(inventory, "_container_inventory", return_value=rows), \
                    patch.object(inventory, "validate_container_inventory", return_value=[]), \
                    self.assertRaisesRegex(ValueError, message):
                probe._host(control, "a" * 32, helper, denied)

    def test_dirty_source_or_changed_scope_does_not_authorize_an_existing_receipt(self):
        with tempfile.TemporaryDirectory() as folder:
            selected = Path(folder)
            ctl = SimpleNamespace(identity={"source_root": folder}, namespace="", namespace_registry_sha256=None)
            with patch("fullmag_storage.git", side_effect=["a" * 40, " M changed"]), self.assertRaisesRegex(ValueError, "checkout changed"):
                probe._source(ctl, selected)
            ctl.namespace = "namespaces/" + "f" * 32
            with self.assertRaisesRegex(ValueError, "unsupported source"):
                probe._source(ctl, selected)


if __name__ == "__main__":
    unittest.main()
