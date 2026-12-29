from copy import deepcopy
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import fullmag as fm
from fullmag.live import prepare_shared_study
from fullmag.runtime.scene_document import build_scene_document_from_builder
from fullmag.runtime.script_builder import export_builder_draft, render_scene_document_as_script


class SharedStudyTests(unittest.TestCase):
    def setUp(self):
        fm.reset()
        self.addCleanup(fm.reset)
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name) / "study.py"
        self.path.write_text("""
import fullmag as fm
study = fm.study("test")
study.engine("fdm")
study.cell(1e-9, 1e-9, 1e-9)
cube = study.geometry(fm.Box(2e-9, 2e-9, 2e-9), name="cube")
cube.Ms = 800e3
cube.Aex = 13e-12
cube.alpha = 0.01
cube.m = fm.init.UniformMagnetization((1, 0, 0))
study.stages.add_run(stage_id="s", until=1e-12)
""")
        loaded = fm.load_problem_from_script(self.path, lightweight_assets=True)
        self.base = build_scene_document_from_builder(export_builder_draft(loaded))

    def scene(self, kind, **kw):
        scene = deepcopy(self.base)
        stage = {"kind": kind, "stage_id": "s", **kw}
        study = scene["study"]
        study["stages"] = [stage]
        study["study_pipeline"]["nodes"][0].update(stage_kind=kind, payload=deepcopy(stage))
        return scene

    def test_hysteresis_preserves_pipeline_identity(self):
        scene = self.scene("hysteresis", field_min_mT=-1, field_max_mT=1,
                           field_step_mT=1, direction=[1, 0, 0])
        point, = prepare_shared_study(scene)
        self.path.write_text(render_scene_document_as_script(point.scene))
        loaded = fm.load_problem_from_script(self.path, lightweight_assets=True)
        stage, = loaded.stages
        self.assertEqual(stage.stage_id, "s")

    def test_static_operations_roundtrip_without_llg_step(self):
        for kind in ("mesh", "compute_fields", "compute_energies"):
            with self.subTest(kind=kind):
                scene = self.scene(kind)
                if kind == "mesh":
                    scene["study"].update(backend="fem", requested_backend="fem")
                original = deepcopy(scene)
                point, = prepare_shared_study(scene)
                self.assertEqual(scene, original)
                self.assertEqual(point.operation, kind)
                source = render_scene_document_as_script(point.scene)
                self.assertEqual(source, render_scene_document_as_script(scene))
                self.path.write_text(source)
                loaded = fm.load_problem_from_script(self.path, lightweight_assets=True)
                stage, = loaded.stages
                self.assertEqual(stage.stage_id, "s")
                self.assertEqual(stage.default_until_seconds, 0.0)
                self.assertEqual(stage.problem.runtime_metadata["static_field_probe"], {"quantity": "H_eff"})
                if kind == "compute_energies":
                    self.assertIn("e_total", source)

    def test_sweep_has_independent_points_and_preserves_input(self):
        scene = self.scene("parameter_sweep", parameter="alpha", values=[0.02, 0.03, 0.02],
                           stage={"kind": "run", "until_seconds": 1e-12})
        original = deepcopy(scene)
        with self.assertRaisesRegex(ValueError, "separate scripts"):
            render_scene_document_as_script(scene)
        points = list(prepare_shared_study(scene))
        self.assertEqual([p.index for p in points], [0, 1, 2])
        for p in points:
            self.assertIn(f".alpha = {p.value}", render_scene_document_as_script(p.scene))
            self.assertEqual(p.scene["study"]["stages"][0]["kind"], "run")
        points[0].scene["materials"].clear()
        self.assertEqual(points[1].scene["materials"][0]["properties"]["alpha"], 0.03)
        self.assertEqual(original, scene)

    def test_invalid_point_fails_before_first_submission(self):
        for values in ([], [0.02, float("nan")], [True], [-1], [1] * 129):
            with self.assertRaises(ValueError):
                next(prepare_shared_study(self.scene("parameter_sweep", parameter="alpha", values=values)))
        scene = self.scene("compute_fields", quantity="H_demag")
        scene["study"]["study_pipeline"]["nodes"][0]["payload"]["quantity"] = "H_ex"
        with self.assertRaises(ValueError):
            next(prepare_shared_study(scene))

    def test_pass_through(self):
        point, = prepare_shared_study(self.base)
        self.assertEqual(point.scene, self.base)
        self.assertIsNot(point.scene, self.base)
