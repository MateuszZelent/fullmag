from __future__ import annotations

import tempfile
import textwrap
import unittest
from pathlib import Path

import fullmag as fm
from fullmag.runtime.loader import load_problem_from_script
from fullmag.runtime.script_builder import rewrite_loaded_problem_script
from fullmag.runtime.script_builder.direct_problem import _build_hysteresis_kwargs
from fullmag.runtime.script_builder.domains.stages import _render_hysteresis_payload_args


def _load(script: str):
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "study.py"
        path.write_text(textwrap.dedent(script), encoding="utf-8")
        return load_problem_from_script(path, lightweight_assets=True)


class HysteresisAutoFieldTests(unittest.TestCase):
    def test_auto_sentinels_lower_to_auto_field_schedule_and_preserve_intent(self) -> None:
        loaded = _load(
            """
            import fullmag as fm

            study = fm.study("auto_py_film")
            study.engine("fdm")
            study.device("cpu")
            study.mode("strict")
            study.universe(mode="manual", size=(500e-9, 500e-9, 10e-9), center=(0.0, 0.0, 0.0))
            study.cell(10e-9, 10e-9, 10e-9)

            film = study.geometry(fm.Box(size=(500e-9, 500e-9, 10e-9), name="film"), name="film")
            film.Ms = 800e3
            film.Aex = 13e-12
            film.alpha = 0.02
            film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
            study.exchange()
            study.demag()

            study.stages.add_hysteresis_sweep(
                field_min_mT="auto",
                field_max_mT="auto",
                field_step_mT="auto",
                direction=(1.0, 0.0, 0.0),
            )
            """
        )
        stage_ir = loaded.stages[0].problem.to_ir()["study"]
        self.assertEqual(stage_ir["kind"], "hysteresis")
        self.assertNotIn("field_min_mT", stage_ir)
        self.assertNotIn("field_max_mT", stage_ir)
        self.assertNotIn("field_step_mT", stage_ir)
        auto = stage_ir["auto_field_schedule"]
        self.assertEqual(auto["kind"], "auto_field_schedule")
        self.assertEqual(auto["mode"], "physics_and_probe")
        self.assertTrue(auto["auto_min"])
        self.assertTrue(auto["auto_max"])
        self.assertTrue(auto["auto_step"])
        self.assertAlmostEqual(auto["margin_factor"], 1.25)
        self.assertEqual(auto["target_points_per_branch"], 21)
        self.assertTrue(auto["enable_adaptive_refinement"])
        self.assertEqual(auto["angular_policy"], "per_variant")

    def test_mixed_explicit_bounds_with_auto_step_round_trips(self) -> None:
        loaded = _load(
            """
            import fullmag as fm

            study = fm.study("mixed_auto_step")
            study.engine("fdm")
            study.device("cpu")
            study.mode("strict")
            study.universe(mode="manual", size=(64e-9, 64e-9, 8e-9), center=(0.0, 0.0, 0.0))
            study.cell(8e-9, 8e-9, 8e-9)

            film = study.geometry(fm.Box(size=(64e-9, 64e-9, 8e-9), name="film"), name="film")
            film.Ms = 800e3
            film.Aex = 13e-12
            film.alpha = 0.02
            film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
            study.exchange()
            study.demag()

            study.stages.add_hysteresis_sweep(
                field_min_mT=-80.0,
                field_max_mT=80.0,
                field_step_mT="auto",
                direction=(1.0, 0.0, 0.0),
                auto_field_schedule=fm.AutoFieldSchedule(
                    mode="physics_only",
                    target_points_per_branch=17,
                    enable_adaptive_refinement=False,
                    max_probe_field_mT=1500.0,
                ),
            )
            """
        )
        study_ir = loaded.stages[0].problem.to_ir()["study"]
        self.assertEqual(study_ir["field_min_mT"], -80.0)
        self.assertEqual(study_ir["field_max_mT"], 80.0)
        self.assertNotIn("field_step_mT", study_ir)
        auto = study_ir["auto_field_schedule"]
        self.assertFalse(auto["auto_min"])
        self.assertFalse(auto["auto_max"])
        self.assertTrue(auto["auto_step"])
        self.assertEqual(auto["mode"], "physics_only")
        self.assertEqual(auto["target_points_per_branch"], 17)
        self.assertFalse(auto["enable_adaptive_refinement"])
        self.assertEqual(auto["max_probe_field_mT"], 1500.0)

        # Canonical script export + reload round-trip.
        rendered_args = ", ".join(_render_hysteresis_payload_args(study_ir))
        self.assertIn("fm.AutoFieldSchedule(", rendered_args)
        self.assertIn('mode="physics_only"', rendered_args)
        self.assertIn("auto_min=False", rendered_args)
        self.assertIn("auto_step=True", rendered_args)

        rewritten = rewrite_loaded_problem_script(loaded)["rendered_source"]
        reloaded = _load(rewritten)
        reloaded_study = reloaded.stages[0].problem.to_ir()["study"]
        self.assertEqual(reloaded_study["auto_field_schedule"], study_ir["auto_field_schedule"])
        self.assertEqual(reloaded_study["field_min_mT"], -80.0)
        self.assertEqual(reloaded_study["field_max_mT"], 80.0)

        # Direct scene kwargs import round-trip.
        kwargs = _build_hysteresis_kwargs(study_ir)
        self.assertIsInstance(kwargs["auto_field_schedule"], fm.AutoFieldSchedule)
        self.assertEqual(kwargs["auto_field_schedule"].to_ir(), study_ir["auto_field_schedule"])

    def test_validation_rejects_conflicting_and_invalid_auto_schedule(self) -> None:
        outputs = (fm.SaveScalar(scalar="E_total", every=1e-12),)
        with self.assertRaises(ValueError):
            fm.Hysteresis(
                outputs=outputs,
                field_min_mT=-50.0,
                auto_field_schedule=fm.AutoFieldSchedule(auto_min=True),
            )
        with self.assertRaises(ValueError):
            fm.Hysteresis(
                outputs=outputs,
                field_min_mT="auto",
                field_values_mT=[-10.0, 10.0],
            )
        with self.assertRaises(ValueError):
            fm.AutoFieldSchedule(mode="unknown")
        with self.assertRaises(ValueError):
            fm.AutoFieldSchedule(margin_factor=0.5)
        with self.assertRaises(ValueError):
            fm.AutoFieldSchedule(target_points_per_branch=2)
        with self.assertRaises(ValueError):
            fm.AutoFieldSchedule(adaptive_min_step_ratio=1.0)
        with self.assertRaises(ValueError):
            fm.AutoFieldSchedule(auto_min=False, auto_max=False, auto_step=False)
        with self.assertRaises(ValueError):
            fm.AutoFieldSchedule(angular_policy="invalid")


if __name__ == "__main__":
    unittest.main()
