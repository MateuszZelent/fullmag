from __future__ import annotations

import hashlib
import importlib.util
import json
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
MODULE_PATH = ROOT / "scripts" / "verify_mtj_qualification.py"
SPEC = importlib.util.spec_from_file_location("verify_mtj_qualification", MODULE_PATH)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


def scope_document() -> dict:
    return MODULE.load_scope(ROOT / "docs" / "validation" / "mtj-v1-scope.yaml")


def make_receipt(
    directory: Path,
    evidence_id: str = "MTJ-EV-TEST-001",
    *,
    execution: str = "cpu+gpu",
    device_type: str = "gpu",
) -> tuple[Path, dict]:
    log_dir = directory / "logs"
    log_dir.mkdir(parents=True, exist_ok=True)
    artifact = log_dir / f"{evidence_id}.log"
    artifact.write_text("test result: ok. 5 passed; 0 failed; 0 ignored;\n", encoding="utf-8")
    artifact_sha = hashlib.sha256(artifact.read_bytes()).hexdigest()
    receipt = {
        "schema": MODULE.RECEIPT_SCHEMA,
        "status": "PASS",
        "timestamp_utc": "2026-12-08T01:00:00Z",
        "evidence_id": evidence_id,
        "source_snapshot_id": "sha256:" + "9" * 64,
        "source": {
            "git_sha": "a" * 40,
            "tree_sha": "b" * 40,
            "tracked_diff_sha256": "0" * 64,
            "staged_diff_sha256": "0" * 64,
            "untracked_manifest_sha256": "0" * 64,
            "git_dirty": False,
            "submodule_identities": {},
        },
        "runtime": {
            "recipe": "just run-mtj-qualification",
            "image_digest": "sha256:" + "c" * 64,
            "build_manifest": "sha256:" + "d" * 64,
        },
        "execution_evidence": {
            "cwd": "/opt/fullmag/source",
            "started_at_utc": "2026-12-08T00:59:00Z",
            "finished_at_utc": "2026-12-08T01:00:00Z",
            "exit_code": 0,
            "stdout_sha256": "1" * 64,
            "stderr_sha256": "2" * 64,
            "environment": {"FULLMAG_REQUIRE_CUDA_TESTS": "1"},
        },
        "hardware": {
            "device_type": device_type,
            "device_name": "NVIDIA GeForce RTX 3080",
            "driver": "560.94",
            "pci_bus_id": "00000000:09:00.0",
        },
        "qualification_tuple": {
            "backend": "fdm+fem",
            "execution": execution,
            "precision": "fp64",
            "milestone": "M1-M3.4",
            "benchmarks": ["B1", "B2", "B3", "B4", "B5", "B6"],
            "active_physics": ["exchange", "tunnel_barrier", "external_circuit"],
        },
        "contract": {
            "requested_vs_resolved_preserved": True,
            "fallback_used": False,
            "require_cuda_enforced": True,
        },
        "results": {
            "tests_passed": 85,
            "tests_failed": 0,
            "tests_ignored": 0,
            "fallback_count": 0,
            "oracle_result": "PASS",
            "test_case_ids": sorted(MODULE.required_test_case_ids(scope_document())),
        },
        "command": "cargo test -p fullmag-runner --release --features cuda,fem-gpu",
        "binary_sha256": "e" * 64,
        "toolchain": "rustc 1.92.0-nightly",
        "artifacts": [{"path": f"logs/{evidence_id}.log", "sha256": artifact_sha}],
    }
    receipt["receipt_sha256"] = MODULE.receipt_payload_sha256(receipt)
    path = directory / f"{evidence_id}.json"
    path.write_text(json.dumps(receipt), encoding="utf-8")
    return path, receipt


def source_identity_for(receipt: dict) -> dict:
    return {
        "schema": MODULE.SOURCE_IDENTITY_SCHEMA,
        "source_snapshot_id": receipt["source_snapshot_id"],
        "source": receipt["source"],
    }


class MtjQualificationVerifierTests(unittest.TestCase):
    def test_valid_receipt_covering_scope_passes(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            path, receipt = make_receipt(Path(temp))
            errors, covered = MODULE.aggregate(
                scope_document(), [(path, receipt)], source_identity_for(receipt)
            )
            self.assertEqual(errors, [])
            self.assertEqual(covered, MODULE.required_test_case_ids(scope_document()))

    def test_missing_receipt_fails_closed(self) -> None:
        errors, covered = MODULE.aggregate(scope_document(), [])
        self.assertEqual(covered, set())
        self.assertTrue(any("no qualification receipts" in error for error in errors))
        self.assertTrue(any("missing required test case" in error for error in errors))

    def test_dirty_fallback_ignored_placeholder_cuda_guard_and_tampered_artifact_fail(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            path, receipt = make_receipt(Path(temp))
            receipt["status"] = "SKIP"
            receipt["source"]["git_dirty"] = True
            receipt["contract"]["fallback_used"] = True
            receipt["contract"]["require_cuda_enforced"] = False
            receipt["results"]["tests_ignored"] = 1
            receipt["results"]["fallback_count"] = 2
            receipt["hardware"]["driver"] = "unknown"
            receipt["runtime"]["image_digest"] = "cuda_runtime"
            receipt["artifacts"][0]["sha256"] = "f" * 64
            receipt["receipt_sha256"] = MODULE.receipt_payload_sha256(receipt)
            errors = MODULE.validate_receipt(receipt, path)
            for token in (
                "status",
                "git_dirty",
                "fallback_used",
                "require_cuda_enforced",
                "tests_ignored",
                "fallback_count",
                "driver",
                "image_digest",
                "artifact content",
            ):
                self.assertTrue(any(token in err for err in errors), f"expected {token} in {errors}")

    def test_tampered_receipt_sha256_fails(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            path, receipt = make_receipt(Path(temp))
            receipt["receipt_sha256"] = "0" * 64
            errors = MODULE.validate_receipt(receipt, path)
            self.assertTrue(any("receipt_sha256" in err for err in errors))

    def test_mixed_tree_and_duplicate_evidence_id_fail(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            directory = Path(temp)
            first_path, first = make_receipt(directory)
            second_path, second = make_receipt(directory, evidence_id="MTJ-EV-TEST-002")
            second["evidence_id"] = first["evidence_id"]
            second["source"]["tree_sha"] = "f" * 40
            second["receipt_sha256"] = MODULE.receipt_payload_sha256(second)
            errors, _ = MODULE.aggregate(scope_document(), [(first_path, first), (second_path, second)])
            self.assertTrue(any("duplicate evidence_id" in err for err in errors))
            self.assertTrue(any("different source.tree_sha" in err for err in errors))

    def test_receipt_must_match_clean_captured_source_identity(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            path, receipt = make_receipt(Path(temp))
            expected = source_identity_for(receipt)
            expected["source"] = dict(expected["source"])
            expected["source"]["tree_sha"] = "f" * 40
            errors, _ = MODULE.aggregate(scope_document(), [(path, receipt)], expected)
            self.assertTrue(any("source object does not match" in err for err in errors))
            expected["source"]["git_dirty"] = True
            errors, _ = MODULE.aggregate(scope_document(), [(path, receipt)], expected)
            self.assertTrue(any("clean qualification tree" in err for err in errors))

    def test_evidence_ledger_is_append_only_and_idempotent(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            directory = Path(temp)
            path, receipt = make_receipt(directory)
            ledger = directory / "evidence-ledger.jsonl"
            self.assertEqual(MODULE.append_evidence_ledger(ledger, [(path, receipt)]), [])
            original = ledger.read_text(encoding="utf-8")
            self.assertEqual(MODULE.append_evidence_ledger(ledger, [(path, receipt)]), [])
            self.assertEqual(ledger.read_text(encoding="utf-8"), original)
            changed = dict(receipt)
            changed["command"] = "different command"
            errors = MODULE.append_evidence_ledger(ledger, [(path, changed)])
            self.assertTrue(any("immutable" in err for err in errors))
            self.assertEqual(ledger.read_text(encoding="utf-8"), original)


if __name__ == "__main__":
    unittest.main()
