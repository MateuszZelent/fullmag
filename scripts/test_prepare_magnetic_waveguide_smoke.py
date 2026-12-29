"""Regression checks for the solver-free waveguide experiment generator."""

import ast
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parent / "analysis/prepare_magnetic_waveguide_smoke.py"
SPEC = importlib.util.spec_from_file_location("prepare_magnetic_waveguide_smoke", SCRIPT)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class WaveguideSmokePreparationTests(unittest.TestCase):
    def test_independent_scripts_and_matched_protocols(self):
        template = MODULE.TEMPLATE.read_text(encoding="utf-8")
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for label, (case, trap) in MODULE.CASES.items():
                source = MODULE.render(template, label, root)
                tree = ast.parse(source)
                values = {
                    node.targets[0].id: node.value.value
                    for node in tree.body
                    if isinstance(node, ast.Assign) and len(node.targets) == 1
                    and isinstance(node.targets[0], ast.Name) and isinstance(node.value, ast.Constant)
                }
                self.assertEqual(values["CASE"], case)
                self.assertEqual(values["HAS_PINNING_TRAP"], trap)
                self.assertIn(str(root / (label + ".zarr")), source)
                self.assertIn("SOURCE_SIGN = " + ("1.0" if label == "w5" else "-1.0"), source)
                self.assertNotIn("FULLMAG_WAVEGUIDE_CASE", source)
                self.assertIn('study.device("cpu", precision="double")', source)
                gpu = MODULE.render(template, label, root, "gpu")
                self.assertIn('study.device("gpu", precision="double")', gpu)
                self.assertNotIn('FULLMAG_DEVICE', gpu)
            requests = MODULE.requests(root, False)["requests"]
            json.dumps(requests, allow_nan=False)
            self.assertEqual(requests["w3_vs_w1_trap"]["parameters"]["protocol"]["reference_case"], "W1_trap")
            self.assertEqual(requests["w1_vs_w0"]["parameters"]["protocol"]["reference_case"], "W0")
            self.assertEqual(requests["w5_vs_w2"]["parameters"]["protocol"]["source_case"], "W5")
            for name in MODULE.CASES:
                (root / (name + ".zarr/main.zarr/stages")).mkdir(parents=True)
            server = Path("/opt/fullmag/script-output/magnetic_textures")
            resolved = MODULE.requests(server, True, local_root=root)["requests"]
            self.assertEqual(resolved["w5_vs_w2"]["source"]["path"], str(server / "w5.zarr/main.zarr"))
            self.assertEqual(resolved["w5_vs_w2"]["source"]["stage_id"], "propagate")
            self.assertEqual(requests["w4_vs_w2"]["parameters"]["protocol"]["reference_case"], "W2")

    def test_resolves_only_unambiguous_existing_stores(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            with self.assertRaises(FileNotFoundError):
                MODULE.source_for(root, "w3", True)
            store = root / "w3.zarr"
            store.mkdir()
            stage = store / "stage_02_flat_run.zarr"
            stage.mkdir()
            self.assertEqual(MODULE.source_for(root, "w3", True)["path"], str(stage))
            (store / "stage_03_flat_run.zarr").mkdir()
            with self.assertRaises(ValueError):
                MODULE.source_for(root, "w3", True)
            (store / "stages").mkdir()
            self.assertEqual(MODULE.source_for(root, "w3", True)["stage_id"], "propagate")



class ReverseIncidentControlTests(unittest.TestCase):
    def test_reverse_model_only_and_resolved_controls(self):
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            out = root / "models"
            results = root / "results"
            with patch("sys.argv", ["prepare", "--output-dir", str(out), "--results-dir", str(results),
                                    "--only", "w1_reverse"]):
                MODULE.main()
            self.assertEqual([p.name for p in out.iterdir()], ["w1_reverse.py"])
            source = (out / "w1_reverse.py").read_text()
            self.assertIn("CASE = 'W1'", source)
            self.assertIn("SOURCE_SIGN = 1.0", source)
            self.assertIn(str(results / "w1_reverse.zarr"), source)
            self.assertNotEqual(source, MODULE.render(MODULE.TEMPLATE.read_text(), "w1", results))
            for label in (*MODULE.CASES, *MODULE.EXTRA_CASES):
                (results / (label + ".zarr/main.zarr/stages")).mkdir(parents=True)
            server = Path("/opt/fullmag/script-output/results")
            req = MODULE.requests(server, True, local_root=results, incident_controls=True)["requests"]
            self.assertEqual(req["w4_vs_w2"]["parameters"]["incident_sources"]["W1"]["path"],
                             str(server / "w1.zarr/main.zarr"))
            self.assertEqual(req["w5_vs_w2"]["parameters"]["incident_sources"]["W1"]["path"],
                             str(server / "w1_reverse.zarr/main.zarr"))
            self.assertEqual(req["w5_vs_w2"]["parameters"]["protocol"]["incident_drive_direction"], -1)
            self.assertNotIn("incident_equilibrium_frame_index", req["w1_vs_w0"]["parameters"]["waveguide_probes"])
            self.assertNotIn("incident_equilibrium_frame_index", req["w3_vs_w1_trap"]["parameters"]["waveguide_probes"])


if __name__ == "__main__":
    unittest.main()
