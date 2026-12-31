"""Lightweight tests for the read-only reference preflight. No Fullmag imports."""
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

SCRIPT = Path(__file__).parent / "analysis/audit_magnetic_reference_inputs.py"
SPEC = importlib.util.spec_from_file_location("magnetic_reference_audit", SCRIPT)
audit = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(audit)


def write_json(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data), encoding="utf-8")


def stage(root, stage_id, problem="skyrmion_fege", times=(0.0, 1e-10)):
    folder = root / "stages" / stage_id
    write_json(folder / "manifest.json", {
        "stage_id": stage_id, "complete": True,
        "provenance": {"problem_name": problem, "execution_engine": "cuda_fdm",
                       "lossy_fallback_used": False, "source_hash": "fixture",
                       "layout": {"backend": "fdm", "grid_cells": [2, 2, 1]}},
    })
    field = folder / "fields/m"
    write_json(field / ".zarray", {"shape": [len(times), 12], "chunks": [len(times), 12]})
    write_json(field / ".zattrs", {"quantity": "m", "unit": "dimensionless", "time_s": times})
    (field / "0.0").write_bytes(b"fixture")
    return folder


class ReferenceAuditTests(unittest.TestCase):
    def test_existing_sources_and_legacy_evidence(self):
        for scenario in audit.SCRIPTS:
            with self.subTest(scenario=scenario):
                facts = audit.source_check(audit.ROOT, scenario, {})
                self.assertTrue(facts["source_preflight_passed"], facts)
                self.assertFalse(facts["runtime_verified"])
                self.assertEqual(len(facts["sha256"]), 64)
        legacy = audit.legacy_fege(audit.ROOT)
        self.assertTrue(legacy["clock_valid"])
        self.assertEqual(legacy["samples"], 151)
        self.assertFalse(legacy["raw_source_present_beside_report"])

    def test_static_read_does_not_execute_example(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target = root / audit.SCRIPTS["fege"]
            target.parent.mkdir(parents=True)
            original = (audit.ROOT / audit.SCRIPTS["fege"]).read_text()
            target.write_text(original + "\nraise RuntimeError('must never execute')\n")
            self.assertTrue(audit.source_check(root, "fege", {})["source_preflight_passed"])
            target.write_text(original.replace('study.mode("strict")', 'study.mode("auto")'))
            facts = audit.source_check(root, "fege", {})
            self.assertEqual(facts["requested_execution"]["mode"], "auto")
            self.assertFalse(facts["source_preflight_passed"])

    def test_declared_parameters_and_loop_saves(self):
        fege = audit.source_check(audit.ROOT, "fege", {"FULLMAG_SKYRMION_PROFILE": "paper"})
        self.assertEqual(fege["parameters"]["grid_cells_nominal"], [500, 50, 75])
        race = audit.source_check(audit.ROOT, "racetrack", {
            "FULLMAG_RACETRACK_AMPLITUDES": "5.1e11,5.2e11,1.0e12"})
        self.assertFalse(race["source_preflight_passed"])
        self.assertIn("J_charge", race["saved_quantities"])
        with self.assertRaises(ValueError):
            audit.source_check(audit.ROOT, "racetrack", {"FULLMAG_RACETRACK_AMPLITUDES": "nan,1,2"})

    def test_result_metadata_does_not_qualify_runtime(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            stage(root, "pulse")
            stage(root, "free")
            result = audit.inspect_result(root, "fege")
            self.assertEqual(result["metadata_issues"], [])
            self.assertFalse(result["runtime_qualified"])
            self.assertEqual(result["stages"][0]["fields"]["m"]["grid"]["grid_cells"], [2, 2, 1])
            stage(root, "free", problem="another_study", times=(0.0, 0.0))
            result = audit.inspect_result(root, "fege")
            self.assertTrue(any("unexpected problem identity" in s for s in result["metadata_issues"]))
            self.assertTrue(any("missing usable m" in s for s in result["metadata_issues"]))

    def test_hash_budget_and_symlinks(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "store"
            root.mkdir()
            (root / "a").write_bytes(b"abc")
            self.assertEqual(audit.digest_store(root, 2)["status"], "not_hashed_budget_exceeded")
            first = audit.digest_store(root, 100)
            self.assertEqual(first["status"], "hashed")
            (root / "a").write_bytes(b"abd")
            self.assertNotEqual(first["sha256"], audit.digest_store(root, 100)["sha256"])
            (root / "link").symlink_to(root / "a")
            self.assertEqual(audit.digest_store(root, 100)["status"], "not_hashed_symlink")
            with self.assertRaises(ValueError):
                audit.safe_member(root, root / "link")

    def test_path_scope_and_evaluator(self):
        with self.assertRaises(ValueError):
            audit.permitted_path(audit.ROOT, "/etc/passwd")
        import ast
        with self.assertRaises(ValueError):
            audit.value(ast.parse("__import__('os').system('false')", mode="eval").body, {}, {})
        with self.assertRaises(ValueError):
            audit.value(ast.parse("'x' * 1000000000", mode="eval").body, {}, {})


if __name__ == "__main__":
    unittest.main()
