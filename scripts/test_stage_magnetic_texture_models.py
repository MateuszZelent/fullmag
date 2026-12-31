"""Offline regression tests for isolated qualification model staging."""
import hashlib
import os
from pathlib import Path, PurePosixPath
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE / "analysis"))
import stage_magnetic_texture_models as stage
from prepare_magnetic_waveguide_smoke import render as render_wave
from prepare_magnetic_waveguide_dispersion import render as render_dispersion

ROOT = Path(os.environ.get("FULLMAG_TEST_REPO_ROOT", HERE.parent))
RESULTS = PurePosixPath("/opt/fullmag/script-output/magnetic_textures/qualification/waves")


class StageTests(unittest.TestCase):
    def setUp(self):
        from prepare_magnetic_waveguide_smoke import render as render_wave

        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.templates = Path(directory.name)
        template = (ROOT / "examples/magnetic_textures/waveguide_controls.py").read_text()
        for label in ("w0", "w1"):
            model = render_wave(template, label, Path("/opt/fullmag/script-output/waves"), "gpu")
            (self.templates / (label + ".py")).write_text(model, encoding="utf-8")

    def make_source(self, directory, label, kind="waves"):
        if kind == "waves":
            template = (ROOT / "examples/magnetic_textures/waveguide_controls.py").read_text()
            content = render_wave(template, label, Path(str(RESULTS)), "gpu")
        else:
            template = self.templates
            content = render_dispersion(template, label, Path(str(RESULTS)), "gpu")
        path = directory / (label + ".py")
        path.write_text(content, encoding="utf-8")
        return path

    def test_only_script_is_staged_and_original_output_is_preserved(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            models, launch = root / "models", root / "launch"
            models.mkdir()
            source = self.make_source(models, "w1")
            (models / "w1.zarr").mkdir()
            (models / "w1.zarr/field.bin").write_bytes(b"not a source")
            records = stage.stage_models(repo_root=ROOT, models_dir=models, launch_dir=launch,
                results_dir=RESULTS, device="gpu", kind="waves", labels=["w1"])
            self.assertEqual(list((launch / "w1").iterdir()), [launch / "w1/w1.py"])
            self.assertEqual((launch / "w1/w1.py").read_bytes(), source.read_bytes())
            self.assertEqual(records[0]["results"], str(RESULTS / "w1.zarr"))
            self.assertEqual(records[0]["source_sha256"], hashlib.sha256(source.read_bytes()).hexdigest())
            self.assertTrue((models / "w1.zarr/field.bin").is_file())
            with self.assertRaises(FileExistsError):
                stage.stage_models(repo_root=ROOT, models_dir=models, launch_dir=launch,
                    results_dir=RESULTS, device="gpu", kind="waves", labels=["w1"])

    def test_modified_model_local_import_and_wrong_destination_are_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            models = root / "models"
            models.mkdir()
            source = self.make_source(models, "w1")
            original = source.read_text()
            for modified in (original + "\nimport local_helper\n",
                             original.replace("/waves/w1.zarr", "/other/w1.zarr")):
                source.write_text(modified)
                with self.assertRaises(ValueError):
                    stage.stage_models(repo_root=ROOT, models_dir=models, launch_dir=root / "launch",
                        results_dir=RESULTS, device="gpu", kind="waves", labels=["w1"])
            self.assertFalse((root / "launch").exists())
            with self.assertRaises(ValueError):
                stage.validate_standalone(original + "\nfrom local_helper import thing\n", RESULTS / "w1.zarr")

    def test_frozen_recipe_requires_matching_generated_model(self):
        from prepare_magnetic_waveguide_smoke import RECIPE_SCHEMA
        recipe = {"schema": RECIPE_SCHEMA, "drive_frequency_hz": 62.5e9, "probe_spacing_m": 8e-9,
                  "sample_period_s": 1e-12, "duration_s": .8e-9, "max_abs_k_rad_m": .08e9,
                  "dispersion_evidence_sha256": "a" * 64}
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            models = root / "models"
            models.mkdir()
            template = (ROOT / "examples/magnetic_textures/waveguide_controls.py").read_text()
            (models / "w1.py").write_text(render_wave(template, "w1", Path(str(RESULTS)), "gpu", recipe))
            kwargs = dict(repo_root=ROOT, models_dir=models, launch_dir=root / "launch",
                          results_dir=RESULTS, device="gpu", kind="waves", labels=["w1"])
            with self.assertRaisesRegex(ValueError, "differs"):
                stage.stage_models(**kwargs)
            staged = stage.stage_models(**kwargs, recipe=recipe)
            self.assertEqual(staged[0]["results"], str(RESULTS / "w1.zarr"))
            self.assertEqual((root / "launch/w1/w1.py").read_bytes(), (models / "w1.py").read_bytes())


    def test_dispersion_dry_run_and_path_guards(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            models = root / "models"
            models.mkdir()
            self.make_source(models, "dispersion_pulse", "dispersion")
            kwargs = dict(repo_root=ROOT, models_dir=models, launch_dir=root / "launch",
                          results_dir=RESULTS, device="gpu", kind="dispersion", labels=["dispersion_pulse"],
                          templates_dir=self.templates)
            rows = stage.stage_models(**kwargs, dry_run=True)
            self.assertEqual(rows[0]["label"], "dispersion_pulse")
            self.assertFalse((root / "launch").exists())
            with self.assertRaises(ValueError):
                stage.stage_models(**{**kwargs, "results_dir": PurePosixPath("/tmp/other")})
            with self.assertRaises(ValueError):
                stage.stage_models(**{**kwargs, "labels": ["../w1"]})


if __name__ == "__main__":
    unittest.main()
