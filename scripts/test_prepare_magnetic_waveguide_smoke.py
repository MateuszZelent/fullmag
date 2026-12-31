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


class QualificationRecipeTests(unittest.TestCase):
    def recipe(self, evidence_hash="a" * 64):
        return {"schema": MODULE.RECIPE_SCHEMA, "drive_frequency_hz": 62.5e9, "probe_spacing_m": 8e-9,
                "sample_period_s": 1e-12, "duration_s": .8e-9, "max_abs_k_rad_m": .08e9,
                "dispersion_evidence_sha256": evidence_hash}

    def test_amplitude_changes_source_and_qualified_identity(self):
        recipe = self.recipe()
        weaker = dict(recipe, drive_amplitude_t=0.75e-3)
        self.assertNotEqual(MODULE.recipe_sha256(recipe), MODULE.recipe_sha256(weaker))
        root = Path("/opt/fullmag/script-output/qualification/low")
        for label in ("w0", "w1_reverse", "w4", "w5"):
            text = MODULE.render(MODULE.TEMPLATE.read_text(), label, root, "gpu", weaker)
            self.assertIn("DRIVE_AMP_T = 0.00075", text)
            self.assertIn('"drive_amplitude_t": DRIVE_AMP_T if HAS_WAVE else 0.0', text)
            self.assertIn(MODULE.recipe_sha256(weaker), text)
        for amp in (0, True, float("inf"), -0.003):
            with self.assertRaisesRegex(ValueError, "drive_amplitude_t"):
                MODULE.validate_recipe(dict(recipe, drive_amplitude_t=amp))

    def test_recipe_models_and_api_share_digest_and_legacy_is_unchanged(self):
        recipe = self.recipe()
        template = MODULE.TEMPLATE.read_text()
        root = Path("/opt/fullmag/script-output/qualification/new")
        digest = MODULE.recipe_sha256(recipe)
        for label in (*MODULE.CASES, *MODULE.EXTRA_CASES):
            model = MODULE.render(template, label, root, "gpu", recipe)
            self.assertIn(digest, model)
            self.assertIn("DRIVE_FREQ_HZ = 62500000000.0", model)
            self.assertIn("PROBE_SAMPLE_DT_S = 1e-12", model)
            self.assertIn("PROPAGATE_UNTIL_S = 8e-10", model)
            ast.parse(model)
        requests = MODULE.requests(root, False, recipe=recipe, incident_controls=True)
        for req in requests["requests"].values():
            self.assertEqual(req["parameters"]["protocol"]["qualification_recipe_sha256"], digest)
            for actual, expected in zip(req["parameters"]["waveguide_probes"]["left_s_m"], [250, 258, 266]):
                self.assertAlmostEqual(actual / 1e-9, expected)
        self.assertIn("DRIVE_FREQ_HZ = 18.0e9", MODULE.render(template, "w1", root))

    def test_material_choice_is_bound_to_all_controls_and_recipe(self):
        recipe = self.recipe()
        changed = dict(recipe, guide_dind_j_m2=3.65e-3)
        self.assertNotEqual(MODULE.recipe_sha256(recipe), MODULE.recipe_sha256(changed))
        template = MODULE.TEMPLATE.read_text()
        for label in MODULE.CASES | MODULE.EXTRA_CASES:
            source = MODULE.render(template, label, Path("/results"), "gpu", changed)
            self.assertIn("guide.Dind = 0.00365", source)
            self.assertIn(MODULE.recipe_sha256(changed), source)
        for invalid in (False, float("nan"), -1, 0, "0.00365"):
            with self.assertRaisesRegex(ValueError, "guide_dind"):
                MODULE.validate_recipe(dict(recipe, guide_dind_j_m2=invalid))
        with self.assertRaisesRegex(ValueError, "frozen recipe"):
            MODULE.render(template, "w1", Path("/results"), "gpu", changed, guide_dind_j_m2=2.8e-3)

    def test_evidence_digest_and_resolution_and_alias_rejected(self):
        import hashlib
        with tempfile.TemporaryDirectory() as tmp:
            report = Path(tmp) / "report.json"
            report.write_text(json.dumps({"schema": "fullmag.empty_guide_dispersion_probe.v1",
                "frequency_resolution_hz": 2.5e9, "frequencies": [
                {"frequency_hz": 62.34e9, "k_rad_m": .057e9, "candidate": True}]}))
            recipe = self.recipe(hashlib.sha256(report.read_bytes()).hexdigest())
            MODULE.verify_dispersion_evidence(recipe, report)
            with self.assertRaisesRegex(ValueError, "different interfacial DMI"):
                MODULE.verify_dispersion_evidence(dict(recipe, guide_dind_j_m2=3.65e-3), report)
            with self.assertRaisesRegex(ValueError, "alias"):
                MODULE.validate_recipe({**recipe, "max_abs_k_rad_m": 1e9})
            with self.assertRaisesRegex(ValueError, "samples"):
                MODULE.validate_recipe({**recipe, "sample_period_s": 10e-12})
            report.write_text(report.read_text() + " ")
            with self.assertRaisesRegex(ValueError, "digest"):
                MODULE.verify_dispersion_evidence(recipe, report)


if __name__ == "__main__":
    unittest.main()
