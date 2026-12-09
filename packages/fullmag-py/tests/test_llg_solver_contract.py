from __future__ import annotations

import json
import math
import inspect
import pickle
import textwrap
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

import fullmag as fm
import fullmag.world as flat_world
from fullmag.runtime.scene_document import (
    build_scene_document_from_builder,
    builder_overrides_from_scene_document,
)
from fullmag.runtime.loader import LoadedProblem
from fullmag.runtime.script_builder import export_builder_draft, rewrite_loaded_problem_script


class CanonicalLlgSolverContractTests(unittest.TestCase):
    def tearDown(self) -> None:
        fm.reset()

    def _configure_study(self) -> object:
        study = fm.study("llg_solver_contract")
        study.engine("fdm")
        study.cell(5e-9, 5e-9, 5e-9)
        body = study.geometry(fm.Box(100e-9, 20e-9, 5e-9), name="track")
        body.Ms = 800e3
        body.Aex = 13e-12
        body.alpha = 0.1
        body.m = fm.texture.uniform(1, 0, 0)
        return study

    def _dynamics_ir(self) -> dict[str, object]:
        return flat_world._build_problem().to_ir(include_geometry_assets=False)["study"][
            "dynamics"
        ]

    def _solver_state(self) -> tuple[object, ...]:
        state = flat_world._state
        return (
            state._fixed_timestep,
            state._adaptive_timestep_policy,
            state._integrator,
            state._gamma,
            state._demag_interval_s,
        )

    def test_fixed_policy_uses_fix_dt_with_staged_run(self) -> None:
        study = self._configure_study()
        study.solver(integrator="rk45", fix_dt=1e-15, g=2.115)
        study.stages.add_run(until=2e-12)

        dynamics = self._dynamics_ir()

        self.assertEqual(dynamics["integrator"], "rk45")
        self.assertEqual(dynamics["fixed_timestep"], 1e-15)
        self.assertIsNone(dynamics.get("adaptive_timestep"))
        self.assertGreater(dynamics["gyromagnetic_ratio"], 0.0)

    def test_adaptive_policy_preserves_explicit_initial_and_bounds(self) -> None:
        study = self._configure_study()
        study.solver(
            integrator="rk45",
            dt_initial=1e-15,
            dt_min=1e-16,
            dt_max=1e-14,
            max_err=1e-6,
            g=2.115,
        )
        study.stages.add_run(until=2e-12)

        adaptive = self._dynamics_ir()["adaptive_timestep"]

        self.assertEqual(adaptive["dt_initial"], 1e-15)
        self.assertEqual(adaptive["dt_min"], 1e-16)
        self.assertEqual(adaptive["dt_max"], 1e-14)
        self.assertEqual(adaptive["atol"], 1e-6)
        self.assertEqual(adaptive["rtol"], 0.0)

    def test_adaptive_policy_preserves_omitted_initial(self) -> None:
        study = self._configure_study()
        study.solver(
            integrator="rk23",
            dt_min=1e-16,
            dt_max=1e-14,
            max_err=1e-6,
        )

        adaptive = self._dynamics_ir()["adaptive_timestep"]

        self.assertIsNone(adaptive["dt_initial"])

    def test_adaptive_policy_preserves_initial_equal_to_minimum(self) -> None:
        study = self._configure_study()
        study.solver(
            integrator="rk45",
            dt_initial=1e-16,
            dt_min=1e-16,
            dt_max=1e-14,
            max_err=1e-6,
        )

        adaptive = self._dynamics_ir()["adaptive_timestep"]

        self.assertEqual(adaptive["dt_initial"], 1e-16)
        self.assertEqual(adaptive["dt_min"], 1e-16)

    def test_rejects_fixed_adaptive_and_deprecated_alias_conflicts(self) -> None:
        conflict_cases = (
            {"fix_dt": 1e-15, "dt_initial": 1e-15},
            {"fix_dt": 1e-15, "dt_min": 1e-16},
            {"fix_dt": 1e-15, "dt_max": 1e-14},
            {"fix_dt": 1e-15, "max_err": 1e-6},
            {"dt": 1e-15, "fix_dt": 1e-15},
            {"max_error": 1e-6, "max_err": 1e-6},
        )
        for kwargs in conflict_cases:
            with self.subTest(kwargs=kwargs), self.assertRaises(ValueError):
                fm.solver(**kwargs)

    def test_rejects_invalid_values_bounds_and_integrators(self) -> None:
        invalid_cases = (
            {"fix_dt": 0.0},
            {"fix_dt": math.inf},
            {"dt_initial": -1e-15, "max_err": 1e-6},
            {"dt_min": 0.0, "max_err": 1e-6},
            {"dt_max": math.nan, "max_err": 1e-6},
            {"max_err": -1e-6},
            {"dt_min": 1e-14, "dt_max": 1e-16, "max_err": 1e-6},
            {
                "dt_initial": 1e-15,
                "dt_min": 2e-15,
                "dt_max": 1e-14,
                "max_err": 1e-6,
            },
            {
                "dt_initial": 2e-14,
                "dt_min": 1e-16,
                "dt_max": 1e-14,
                "max_err": 1e-6,
            },
            {"integrator": "rk4", "max_err": 1e-6},
            {"integrator": "bogus"},
        )
        for kwargs in invalid_cases:
            with self.subTest(kwargs=kwargs), self.assertRaises(ValueError):
                fm.solver(**kwargs)

    def test_deprecated_aliases_are_deterministic(self) -> None:
        self._configure_study()
        with self.assertWarns(DeprecationWarning):
            fm.solver(dt=2e-15, max_error=1e-6, dt_min=1e-16, integrator="rk23")

        adaptive = self._dynamics_ir()["adaptive_timestep"]

        self.assertEqual(adaptive["dt_initial"], 2e-15)
        self.assertEqual(adaptive["atol"], 1e-6)
        self.assertEqual(adaptive["rtol"], 0.0)

    def test_solver_validation_is_atomic_and_uses_prior_integrator(self) -> None:
        self._configure_study()
        fm.solver(integrator="rk4", fix_dt=2e-15, gamma=2.1e5)
        before = self._solver_state()

        with self.assertRaisesRegex(ValueError, "adaptive timestep requires"):
            fm.solver(dt_min=1e-16, dt_max=1e-14, max_err=1e-6)

        self.assertEqual(self._solver_state(), before)

    def test_chained_integrator_change_cannot_invalidate_existing_policy(self) -> None:
        self._configure_study()
        fm.solver(integrator="rk45", dt_min=1e-16, dt_max=1e-14, max_err=1e-6)
        before = self._solver_state()

        with self.assertRaisesRegex(ValueError, "adaptive timestep requires"):
            fm.solver(integrator="rk4")

        self.assertEqual(self._solver_state(), before)

    def test_nonfinite_auxiliary_solver_values_leave_state_unchanged(self) -> None:
        self._configure_study()
        fm.solver(fix_dt=2e-15, gamma=2.1e5, demag_interval_s=1e-13)
        for kwargs in ({"gamma": math.inf}, {"g": math.nan}, {"demag_interval_s": math.inf}):
            before = self._solver_state()
            with self.subTest(kwargs=kwargs), self.assertRaises(ValueError):
                fm.solver(**kwargs)
            self.assertEqual(self._solver_state(), before)

    def test_advanced_timestep_accepts_one_zero_tolerance_and_rejects_invalid_values(self) -> None:
        self.assertEqual(fm.AdaptiveTimestep(atol=0.0, rtol=1e-4).atol, 0.0)
        self.assertEqual(fm.AdaptiveTimestep(atol=1e-6, rtol=0.0).rtol, 0.0)
        invalid = (
            {"atol": 0.0, "rtol": 0.0},
            {"atol": math.nan, "rtol": 1e-4},
            {"atol": 1e-6, "rtol": math.inf},
            {"atol": 1e-6, "rtol": 1e-4, "growth_limit": math.nan},
        )
        for kwargs in invalid:
            with self.subTest(kwargs=kwargs), self.assertRaises(ValueError):
                fm.AdaptiveTimestep(**kwargs)

    def test_advanced_timestep_round_trip_is_lossless(self) -> None:
        source = """
        import fullmag as fm

        study = fm.study("advanced_adaptive")
        study.engine("fdm")
        study.cell(5e-9, 5e-9, 5e-9)
        body = study.geometry(fm.Box(100e-9, 20e-9, 5e-9), name="track")
        body.Ms = 800e3
        body.Aex = 13e-12
        body.alpha = 0.1
        body.m = fm.texture.uniform(1, 0, 0)
        study.solver(
            integrator="rk45",
            adaptive_timestep=fm.AdaptiveTimestep(
                atol=2e-7,
                rtol=3e-5,
                dt_initial=None,
                dt_min=1e-16,
                dt_max=1e-13,
                safety=0.8,
                growth_limit=1.7,
                shrink_limit=0.3,
                max_spin_rotation=0.2,
                norm_tolerance=1e-5,
            ),
        )
        study.stages.add_run(until=2e-12)
        """
        with TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "advanced.py"
            path.write_text(textwrap.dedent(source), encoding="utf-8")
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)
            draft = export_builder_draft(loaded)
            scene = build_scene_document_from_builder(draft)
            overrides = builder_overrides_from_scene_document(scene)
            rewritten = rewrite_loaded_problem_script(loaded, overrides=overrides)[
                "rendered_source"
            ]
            rewritten_path = Path(tmp_dir) / "advanced_rewritten.py"
            rewritten_path.write_text(rewritten, encoding="utf-8")
            reloaded = fm.load_problem_from_script(rewritten_path, lightweight_assets=True)

        self.assertIn("adaptive_timestep=fm.AdaptiveTimestep(", rewritten)
        expected = loaded.problem.study.to_ir()["dynamics"]["adaptive_timestep"]
        actual = reloaded.problem.study.to_ir()["dynamics"]["adaptive_timestep"]
        self.assertEqual(actual, expected)

    def test_fixed_step_abm3_round_trip_is_lossless(self) -> None:
        source = """
        import fullmag as fm

        study = fm.study("fixed_step_abm3")
        study.engine("fdm")
        study.cell(5e-9, 5e-9, 5e-9)
        body = study.geometry(fm.Box(100e-9, 20e-9, 5e-9), name="track")
        body.Ms = 800e3
        body.Aex = 13e-12
        body.alpha = 0.1
        body.m = fm.texture.uniform(1, 0, 0)
        study.solver(integrator="abm3", fix_dt=2e-15)
        study.stages.add_run(until=2e-12)
        """
        with TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "abm3.py"
            path.write_text(textwrap.dedent(source), encoding="utf-8")
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)
            draft = export_builder_draft(loaded)
            scene = build_scene_document_from_builder(draft)
            overrides = builder_overrides_from_scene_document(scene)
            rewritten = rewrite_loaded_problem_script(loaded, overrides=overrides)[
                "rendered_source"
            ]
            rewritten_path = Path(tmp_dir) / "abm3_rewritten.py"
            rewritten_path.write_text(rewritten, encoding="utf-8")
            reloaded = fm.load_problem_from_script(rewritten_path, lightweight_assets=True)

        expected = loaded.problem.study.to_ir()["dynamics"]
        actual = reloaded.problem.study.to_ir()["dynamics"]
        self.assertEqual(expected["integrator"], "abm3")
        self.assertEqual(expected["fixed_timestep"], 2e-15)
        self.assertIsNone(expected.get("adaptive_timestep"))
        self.assertEqual(actual, expected)
        self.assertIn('integrator="abm3"', rewritten)
        self.assertIn("fix_dt=2e-15", rewritten)

    def test_advanced_timestep_rejects_convenience_mix_without_mutation(self) -> None:
        self._configure_study()
        fm.solver(fix_dt=2e-15)
        before = self._solver_state()

        with self.assertRaises(ValueError):
            fm.solver(
                max_err=1e-6,
                adaptive_timestep=fm.AdaptiveTimestep(atol=1e-6, rtol=1e-4),
            )

        self.assertEqual(self._solver_state(), before)

    def test_stage_overrides_export_convenience_and_advanced_adaptive_policies(self) -> None:
        source = """
        import fullmag as fm

        study = fm.study("stage_policy_export")
        study.engine("fdm")
        study.cell(5e-9, 5e-9, 5e-9)
        body = study.geometry(fm.Box(100e-9, 20e-9, 5e-9), name="track")
        body.Ms = 800e3
        body.Aex = 13e-12
        body.alpha = 0.1
        body.m = fm.texture.uniform(1, 0, 0)
        study.solver(integrator="rk45", fix_dt=1e-15)
        study.stages.add_relax(
            stage_id="relax", algorithm="llg_overdamped", solver="rk45", dt=1e-15
        )
        """
        with TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "stage_policy.py"
            path.write_text(textwrap.dedent(source), encoding="utf-8")
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)

            convenience = rewrite_loaded_problem_script(
                loaded,
                overrides={
                    "stages": [
                        {
                            "kind": "relax",
                            "integrator": "rk45",
                            "fixed_timestep": None,
                            "adaptive_timestep": {
                                "tolerance_mode": "max_error",
                                "atol": 1e-6,
                                "rtol": 0.0,
                                "dt_initial": 2e-15,
                                "dt_min": 1e-16,
                                "dt_max": 1e-13,
                                "safety": 0.9,
                                "growth_limit": 2.0,
                                "shrink_limit": 0.2,
                            },
                        }
                    ]
                },
            )["rendered_source"]
            self.assertIn("max_err=1e-06", convenience)
            self.assertIn("dt_initial=2e-15", convenience)
            self.assertIn("dt_min=1e-16", convenience)
            self.assertIn("dt_max=1e-13", convenience)
            self.assertNotIn("_from_max_error", convenience)
            convenience_path = Path(tmp_dir) / "stage_policy_convenience.py"
            convenience_path.write_text(convenience, encoding="utf-8")
            reloaded = fm.load_problem_from_script(
                convenience_path, lightweight_assets=True
            )
            stage_policy = reloaded.stages[0].problem.study.to_ir()["dynamics"][
                "adaptive_timestep"
            ]
            self.assertEqual(stage_policy["tolerance_mode"], "max_error")
            self.assertEqual(stage_policy["dt_initial"], 2e-15)
            self.assertEqual(stage_policy["dt_min"], 1e-16)
            self.assertEqual(stage_policy["atol"], 1e-6)
            self.assertEqual(stage_policy["rtol"], 0.0)

            advanced = rewrite_loaded_problem_script(
                loaded,
                overrides={
                    "stages": [
                        {
                            "kind": "relax",
                            "integrator": "rk45",
                            "fixed_timestep": None,
                            "adaptive_timestep": {
                                "tolerance_mode": "advanced",
                                "atol": 1e-8,
                                "rtol": 1e-5,
                                "dt_initial": None,
                                "dt_min": 1e-16,
                                "dt_max": 1e-13,
                                "safety": 0.9,
                                "growth_limit": 2.0,
                                "shrink_limit": 0.2,
                            },
                        }
                    ]
                },
            )["rendered_source"]
            self.assertIn("adaptive_timestep=fm.AdaptiveTimestep(", advanced)
            self.assertIn("rtol=1e-05", advanced)
            advanced_path = Path(tmp_dir) / "stage_policy_advanced.py"
            advanced_path.write_text(advanced, encoding="utf-8")
            reloaded = fm.load_problem_from_script(advanced_path, lightweight_assets=True)
            stage_policy = reloaded.stages[0].problem.study.to_ir()["dynamics"][
                "adaptive_timestep"
            ]
            self.assertEqual(stage_policy["tolerance_mode"], "advanced")
            self.assertEqual(stage_policy["atol"], 1e-8)
            self.assertEqual(stage_policy["rtol"], 1e-5)

    def test_stage_convenience_policy_constructs_lowers_and_rejects_legacy_mixing(self) -> None:
        study = self._configure_study()
        stage = fm.relax_stage(
            solver="rk45",
            dt_initial=2e-15,
            dt_min=1e-16,
            dt_max=1e-13,
            max_err=1e-6,
        )
        self.assertEqual(stage.dt_initial, 2e-15)
        self.assertEqual(stage.max_err, 1e-6)
        study.stages.add_relax(
            stage_id="relax",
            solver="rk45",
            dt_initial=2e-15,
            dt_min=1e-16,
            dt_max=1e-13,
            max_err=1e-6,
        )

        adaptive = flat_world._state._declared_stages[0].problem.study.to_ir()[
            "dynamics"
        ]["adaptive_timestep"]
        self.assertEqual(adaptive["tolerance_mode"], "max_error")
        self.assertEqual(adaptive["dt_initial"], 2e-15)
        self.assertEqual(adaptive["dt_min"], 1e-16)
        self.assertEqual(adaptive["dt_max"], 1e-13)
        self.assertEqual(adaptive["atol"], 1e-6)

        conflicts = (
            {"solver": "rk45", "dt_initial": 2e-15, "dt": 1e-15, "max_err": 1e-6},
            {"solver": "rk45", "max_err": 1e-6, "max_error": 1e-6},
            {"solver": "rk45", "dt_initial": 2e-15, "max_error": 1e-6},
            {
                "solver": "rk45",
                "max_err": 1e-6,
                "adaptive_timestep": fm.AdaptiveTimestep(atol=1e-6),
            },
        )
        for kwargs in conflicts:
            with self.subTest(kwargs=kwargs), self.assertRaises(ValueError):
                fm.relax_stage(**kwargs)

        incomplete = (
            {"solver": "rk45", "dt_max": 1e-13, "max_err": 1e-6},
            {"solver": "rk45", "dt_min": 1e-16, "max_err": 1e-6},
            {
                "solver": "rk45",
                "adaptive_timestep": fm.AdaptiveTimestep(
                    atol=1e-8,
                    rtol=1e-5,
                    dt_min=1e-16,
                    dt_max=None,
                ),
            },
        )
        for kwargs in incomplete:
            with self.subTest(kwargs=kwargs), self.assertRaisesRegex(
                ValueError, "dt_min and dt_max"
            ):
                fm.relax_stage(**kwargs)

    def test_llg_relax_stage_rejects_implicit_or_bounds_only_adaptive_policy(self) -> None:
        study = self._configure_study()
        before = len(flat_world._state._declared_stages)

        for kwargs in (
            {"solver": "rk45"},
            {"solver": "rk45", "dt_min": 1e-16, "dt_max": 1e-13},
        ):
            with self.subTest(kwargs=kwargs), self.assertRaisesRegex(
                ValueError,
                "explicit fixed or complete adaptive timestep policy",
            ):
                fm.relax_stage(**kwargs)

        with self.assertRaisesRegex(
            ValueError,
            "explicit fixed or complete adaptive timestep policy",
        ):
            study.stages.add_relax(stage_id="implicit", solver="rk45")
        self.assertEqual(len(flat_world._state._declared_stages), before)

    def test_flat_relax_preserves_implicit_default_policy(self) -> None:
        source = """
        import fullmag as fm

        fm.engine("fdm")
        fm.cell(5e-9, 5e-9, 5e-9)
        body = fm.geometry(fm.Box(100e-9, 20e-9, 5e-9), name="track")
        body.Ms = 800e3
        body.Aex = 13e-12
        body.alpha = 0.1
        fm.relax(max_steps=2)
        """
        with TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "flat_relax_default.py"
            path.write_text(textwrap.dedent(source), encoding="utf-8")
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)

        dynamics = loaded.problem.study.dynamics
        self.assertEqual(dynamics.integrator, "rk23")
        self.assertIsNone(dynamics.fixed_timestep)
        self.assertEqual(dynamics.adaptive_timestep.dt_min, 1e-15)
        self.assertIsNone(dynamics.adaptive_timestep.dt_max)

    def test_public_relax_stages_survive_builder_export_rewrite_and_reload(self) -> None:
        cases = {
            "fixed": (
                "dt=2e-15",
                {"fixed_timestep": 2e-15, "adaptive_timestep": None},
            ),
            "max_error_explicit_initial": (
                "dt_initial=2e-15, dt_min=1e-16, dt_max=1e-13, max_err=1e-6",
                {
                    "fixed_timestep": None,
                    "adaptive_timestep": {
                        "tolerance_mode": "max_error",
                        "atol": 1e-6,
                        "rtol": 0.0,
                        "dt_initial": 2e-15,
                        "dt_min": 1e-16,
                        "dt_max": 1e-13,
                        "safety": 0.9,
                        "growth_limit": 2.0,
                        "shrink_limit": 0.2,
                    },
                },
            ),
            "max_error_omitted_initial": (
                "dt_min=1e-16, dt_max=1e-13, max_err=2e-6",
                {
                    "fixed_timestep": None,
                    "adaptive_timestep": {
                        "tolerance_mode": "max_error",
                        "atol": 2e-6,
                        "rtol": 0.0,
                        "dt_initial": None,
                        "dt_min": 1e-16,
                        "dt_max": 1e-13,
                        "safety": 0.9,
                        "growth_limit": 2.0,
                        "shrink_limit": 0.2,
                    },
                },
            ),
            "advanced": (
                "adaptive_timestep=fm.AdaptiveTimestep("
                "atol=3e-8, rtol=4e-5, dt_initial=None, dt_min=1e-16, "
                "dt_max=1e-13, safety=0.75, growth_limit=1.6, "
                "shrink_limit=0.35, max_spin_rotation=0.15, norm_tolerance=2e-6)",
                {
                    "fixed_timestep": None,
                    "adaptive_timestep": {
                        "tolerance_mode": "advanced",
                        "atol": 3e-8,
                        "rtol": 4e-5,
                        "dt_initial": None,
                        "dt_min": 1e-16,
                        "dt_max": 1e-13,
                        "safety": 0.75,
                        "growth_limit": 1.6,
                        "shrink_limit": 0.35,
                        "max_spin_rotation": 0.15,
                        "norm_tolerance": 2e-6,
                    },
                },
            ),
        }
        for name, (stage_policy, expected) in cases.items():
            with self.subTest(name=name), TemporaryDirectory() as tmp_dir:
                source = f"""
                import fullmag as fm

                study = fm.study("stage_{name}")
                study.engine("fdm")
                study.cell(5e-9, 5e-9, 5e-9)
                body = study.geometry(fm.Box(100e-9, 20e-9, 5e-9), name="track")
                body.Ms = 800e3
                body.Aex = 13e-12
                body.alpha = 0.1
                body.m = fm.texture.uniform(1, 0, 0)
                study.solver(integrator="rk45", fix_dt=9e-15)
                study.stages.add_relax(
                    stage_id="relax",
                    algorithm="llg_overdamped",
                    solver="rk45",
                    {stage_policy},
                )
                """
                path = Path(tmp_dir) / f"{name}.py"
                path.write_text(textwrap.dedent(source), encoding="utf-8")
                loaded = fm.load_problem_from_script(path, lightweight_assets=True)
                draft = export_builder_draft(loaded)
                rewritten = rewrite_loaded_problem_script(loaded, overrides=draft)[
                    "rendered_source"
                ]
                rewritten_path = Path(tmp_dir) / f"{name}_rewritten.py"
                rewritten_path.write_text(rewritten, encoding="utf-8")
                reloaded = fm.load_problem_from_script(
                    rewritten_path, lightweight_assets=True
                )

                dynamics = reloaded.stages[0].problem.study.to_ir()["dynamics"]
                self.assertEqual(dynamics["fixed_timestep"], expected["fixed_timestep"])
                self.assertEqual(
                    dynamics.get("adaptive_timestep"), expected["adaptive_timestep"]
                )
                self.assertNotIn("_from_max_error", rewritten)

    def test_explicit_advanced_policy_is_not_rewritten_as_convenience_mode(self) -> None:
        study = self._configure_study()
        study.solver(
            integrator="rk45",
            adaptive_timestep=fm.AdaptiveTimestep(
                atol=1e-6,
                rtol=0.0,
                dt_min=1e-16,
                dt_max=1e-14,
            ),
        )
        study.stages.add_run(until=2e-12)
        with TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "explicit_advanced.py"
            loaded = LoadedProblem(
                problem=flat_world._build_problem(),
                source_path=path,
                script_source="",
                entrypoint_kind="workspace",
                default_until_seconds=2e-12,
            )
            rewritten = rewrite_loaded_problem_script(loaded)["rendered_source"]

        self.assertIn("adaptive_timestep=fm.AdaptiveTimestep(", rewritten)
        self.assertNotIn("max_err=", rewritten)

    def test_tolerance_mode_is_not_public_constructor_repr_or_equality_state(self) -> None:
        self.assertNotIn("_tolerance_mode", inspect.signature(fm.AdaptiveTimestep).parameters)
        advanced = fm.AdaptiveTimestep(atol=1e-6, rtol=0.0)
        convenience = fm.AdaptiveTimestep._from_max_error(max_err=1e-6)

        self.assertNotIn("tolerance_mode", repr(convenience))
        self.assertEqual(advanced, convenience)
        self.assertEqual(advanced.to_ir()["tolerance_mode"], "advanced")
        self.assertEqual(convenience.to_ir()["tolerance_mode"], "max_error")
        self.assertEqual(dict(convenience.to_ir())["tolerance_mode"], "max_error")
        with self.assertRaises(TypeError):
            fm.AdaptiveTimestep(atol=1e-6, _tolerance_mode="max_error")

        restored = pickle.loads(pickle.dumps(advanced))
        self.assertEqual(restored, advanced)
        self.assertEqual(repr(restored), repr(advanced))

    def test_advanced_stage_requires_explicit_dt_min_without_changing_public_signature(self) -> None:
        signature = inspect.signature(fm.AdaptiveTimestep)
        self.assertEqual(signature.parameters["dt_min"].default, 1e-15)

        implicit_minimum = fm.AdaptiveTimestep(dt_max=1e-13)
        with self.assertRaisesRegex(ValueError, "explicit dt_min and dt_max"):
            fm.relax_stage(solver="rk45", adaptive_timestep=implicit_minimum)

        explicit_default_minimum = fm.AdaptiveTimestep(
            dt_min=1e-15,
            dt_max=1e-13,
        )
        stage = fm.relax_stage(
            solver="rk45",
            adaptive_timestep=explicit_default_minimum,
        )
        self.assertIs(stage.adaptive_timestep, explicit_default_minimum)

        study = self._configure_study()
        study.solver(integrator="rk45", adaptive_timestep=implicit_minimum)
        self.assertIs(flat_world._state._adaptive_timestep_policy, implicit_minimum)

    def test_real_scene_stage_policy_edits_clear_loaded_fallbacks(self) -> None:
        source = """
        import fullmag as fm

        study = fm.study("stage_scene_edits")
        study.engine("fdm")
        study.cell(5e-9, 5e-9, 5e-9)
        body = study.geometry(fm.Box(100e-9, 20e-9, 5e-9), name="track")
        body.Ms = 800e3
        body.Aex = 13e-12
        body.alpha = 0.1
        study.solver(integrator="rk45", fix_dt=1e-15)
        study.stages.add_relax(
            stage_id="relax",
            algorithm="llg_overdamped",
            solver="rk45",
            adaptive_timestep=fm.AdaptiveTimestep(
                atol=2e-7,
                rtol=3e-5,
                dt_min=1e-15,
                dt_max=1e-13,
            ),
        )
        study.stages.add_relax(
            stage_id="fixed",
            algorithm="llg_overdamped",
            solver="rk45",
            dt=3e-15,
        )
        """
        with TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "stage_scene_edits.py"
            path.write_text(textwrap.dedent(source), encoding="utf-8")
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)

            fixed_scene = build_scene_document_from_builder(export_builder_draft(loaded))
            fixed_scene["study"]["stages"][0]["fixed_timestep"] = 2e-15
            fixed_scene["study"]["stages"][0]["adaptive_timestep"] = None
            fixed_overrides = builder_overrides_from_scene_document(fixed_scene)
            self.assertIn("adaptive_timestep", fixed_overrides["stages"][0])
            fixed = rewrite_loaded_problem_script(loaded, overrides=fixed_overrides)[
                "rendered_source"
            ]
            fixed_line = next(line for line in fixed.splitlines() if ".stages.add_relax(" in line)
            self.assertIn("dt=2e-15", fixed_line)
            self.assertNotIn("adaptive_timestep=", fixed_line)

            auto_scene = build_scene_document_from_builder(export_builder_draft(loaded))
            auto_scene["study"]["stages"][0]["fixed_timestep"] = None
            auto_scene["study"]["stages"][0]["adaptive_timestep"] = None
            auto = rewrite_loaded_problem_script(
                loaded,
                overrides=builder_overrides_from_scene_document(auto_scene),
            )["rendered_source"]
            auto_line = next(line for line in auto.splitlines() if ".stages.add_relax(" in line)
            self.assertNotIn("dt=", auto_line)
            self.assertNotIn("adaptive_timestep=", auto_line)
            auto_path = Path(tmp_dir) / "stage_scene_auto.py"
            auto_path.write_text(auto, encoding="utf-8")
            with self.assertRaisesRegex(
                ValueError,
                "explicit fixed or complete adaptive timestep policy",
            ):
                fm.load_problem_from_script(auto_path, lightweight_assets=True)

            missing_scene = build_scene_document_from_builder(export_builder_draft(loaded))
            missing_scene["study"]["stages"][0].pop("adaptive_timestep")
            missing = rewrite_loaded_problem_script(
                loaded,
                overrides=builder_overrides_from_scene_document(missing_scene),
            )["rendered_source"]
            missing_line = next(
                line
                for line in missing.splitlines()
                if 'stage_id="relax"' in line and ".stages.add_relax(" in line
            )
            self.assertIn("adaptive_timestep=fm.AdaptiveTimestep(", missing_line)

            adaptive_scene = build_scene_document_from_builder(export_builder_draft(loaded))
            adaptive_scene["study"]["stages"][1]["fixed_timestep"] = None
            adaptive_scene["study"]["stages"][1]["adaptive_timestep"] = {
                "tolerance_mode": "advanced",
                "atol": 4e-8,
                "rtol": 5e-5,
                "dt_initial": None,
                "dt_min": 1e-15,
                "dt_max": 8e-14,
                "safety": 0.8,
                "growth_limit": 1.8,
                "shrink_limit": 0.25,
            }
            adaptive = rewrite_loaded_problem_script(
                loaded,
                overrides=builder_overrides_from_scene_document(adaptive_scene),
            )["rendered_source"]
            adaptive_line = next(
                line
                for line in adaptive.splitlines()
                if 'stage_id="fixed"' in line and ".stages.add_relax(" in line
            )
            self.assertNotIn("dt=", adaptive_line)
            self.assertIn("adaptive_timestep=fm.AdaptiveTimestep(", adaptive_line)
            self.assertIn("atol=4e-08", adaptive_line)
            adaptive_path = Path(tmp_dir) / "stage_scene_adaptive.py"
            adaptive_path.write_text(adaptive, encoding="utf-8")
            reloaded = fm.load_problem_from_script(
                adaptive_path, lightweight_assets=True
            )
            reloaded_policy = reloaded.stages[1].problem.study.dynamics.adaptive_timestep
            self.assertEqual(reloaded_policy.dt_min, 1e-15)
            self.assertEqual(reloaded_policy.dt_max, 8e-14)
            self.assertEqual(reloaded_policy.atol, 4e-8)

    def test_rust_canonical_scene_stage_algorithm_edit_rewrites_and_reloads(self) -> None:
        source = """
        import fullmag as fm

        study = fm.study("canonical_algorithm_edit")
        study.engine("fdm")
        study.cell(5e-9, 5e-9, 5e-9)
        body = study.geometry(fm.Box(100e-9, 20e-9, 5e-9), name="track")
        body.Ms = 800e3
        body.Aex = 13e-12
        body.alpha = 0.1
        study.stages.add_relax(
            stage_id="relax",
            algorithm="projected_gradient_bb",
        )
        """
        with TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "canonical_algorithm_edit.py"
            path.write_text(textwrap.dedent(source), encoding="utf-8")
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)

            scene = json.loads(
                json.dumps(
                    build_scene_document_from_builder(export_builder_draft(loaded))
                )
            )
            stage = scene["study"]["stages"][0]
            self.assertEqual(stage["algorithm"], "projected_gradient_bb")
            self.assertNotIn("relax_algorithm", stage)
            stage["algorithm"] = "nonlinear_cg"
            overrides = builder_overrides_from_scene_document(scene)
            self.assertEqual(overrides["stages"][0]["relax_algorithm"], "nonlinear_cg")

            rendered = rewrite_loaded_problem_script(loaded, overrides=overrides)[
                "rendered_source"
            ]
            self.assertIn('algorithm="nonlinear_cg"', rendered)
            rewritten_path = Path(tmp_dir) / "canonical_algorithm_rewritten.py"
            rewritten_path.write_text(rendered, encoding="utf-8")
            reloaded = fm.load_problem_from_script(
                rewritten_path, lightweight_assets=True
            )
            self.assertEqual(
                reloaded.stages[0].problem.study.algorithm,
                "nonlinear_cg",
            )

            rebuilt_scene = build_scene_document_from_builder(
                export_builder_draft(reloaded)
            )
            rebuilt_stage = rebuilt_scene["study"]["stages"][0]
            self.assertEqual(rebuilt_stage["algorithm"], "nonlinear_cg")
            self.assertNotIn("relax_algorithm", rebuilt_stage)

            legacy_scene = build_scene_document_from_builder(
                export_builder_draft(loaded)
            )
            legacy_stage = legacy_scene["study"]["stages"][0]
            legacy_stage["relax_algorithm"] = legacy_stage.pop("algorithm")
            legacy_overrides = builder_overrides_from_scene_document(legacy_scene)
            self.assertEqual(
                legacy_overrides["stages"][0]["relax_algorithm"],
                "projected_gradient_bb",
            )

            ambiguous_scene = build_scene_document_from_builder(
                export_builder_draft(loaded)
            )
            ambiguous_scene["study"]["stages"][0]["relax_algorithm"] = (
                "projected_gradient_bb"
            )
            with self.assertRaisesRegex(ValueError, "algorithm.*relax_algorithm"):
                builder_overrides_from_scene_document(ambiguous_scene)

    def test_partial_advanced_scene_override_merges_and_preserves_presence(self) -> None:
        source = """
        import fullmag as fm

        study = fm.study("advanced_partial")
        study.engine("fdm")
        study.cell(5e-9, 5e-9, 5e-9)
        body = study.geometry(fm.Box(100e-9, 20e-9, 5e-9), name="track")
        body.Ms = 800e3
        body.Aex = 13e-12
        body.alpha = 0.1
        study.solver(integrator="rk45", adaptive_timestep=fm.AdaptiveTimestep(
            atol=2e-7, rtol=3e-5, dt_initial=2e-16, dt_min=1e-16,
            dt_max=1e-13, safety=0.8, growth_limit=1.7, shrink_limit=0.3,
            max_spin_rotation=0.2, norm_tolerance=1e-5,
        ))
        study.stages.add_run(until=2e-12)
        """
        with TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "advanced_partial.py"
            path.write_text(textwrap.dedent(source), encoding="utf-8")
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)
            scene = build_scene_document_from_builder(export_builder_draft(loaded))
            scene["study"]["solver"]["adaptive_timestep"] = {
                "safety": 0.75,
                "dt_initial": None,
            }
            overrides = builder_overrides_from_scene_document(scene)
            advanced_override = overrides["solver"]["adaptive_timestep"]
            self.assertEqual(set(advanced_override), {"safety", "dt_initial"})
            rewritten = rewrite_loaded_problem_script(loaded, overrides=overrides)[
                "rendered_source"
            ]
            rewritten_path = Path(tmp_dir) / "advanced_partial_rewritten.py"
            rewritten_path.write_text(rewritten, encoding="utf-8")
            reloaded = fm.load_problem_from_script(rewritten_path, lightweight_assets=True)

        adaptive = reloaded.problem.study.dynamics.adaptive_timestep
        self.assertEqual(adaptive.atol, 2e-7)
        self.assertEqual(adaptive.rtol, 3e-5)
        self.assertIsNone(adaptive.dt_initial)
        self.assertEqual(adaptive.dt_min, 1e-16)
        self.assertEqual(adaptive.dt_max, 1e-13)
        self.assertEqual(adaptive.safety, 0.75)
        self.assertEqual(adaptive.growth_limit, 1.7)
        self.assertEqual(adaptive.max_spin_rotation, 0.2)

    def test_partial_convenience_override_merges_and_validates_bounds(self) -> None:
        source = """
        import fullmag as fm

        study = fm.study("convenience_partial")
        study.engine("fdm")
        study.cell(5e-9, 5e-9, 5e-9)
        body = study.geometry(fm.Box(100e-9, 20e-9, 5e-9), name="track")
        body.Ms = 800e3
        body.Aex = 13e-12
        body.alpha = 0.1
        study.solver(integrator="rk45", dt_initial=2e-16, dt_min=1e-16,
                     dt_max=1e-13, max_err=1e-6)
        study.stages.add_run(until=2e-12)
        """
        with TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "convenience_partial.py"
            path.write_text(textwrap.dedent(source), encoding="utf-8")
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)
            scene = build_scene_document_from_builder(export_builder_draft(loaded))
            scene["study"]["solver"] = {"dt_initial": None, "dt_max": 5e-14}
            overrides = builder_overrides_from_scene_document(scene)
            self.assertEqual(
                set(overrides["solver"]), {"dt_initial", "dt_max", "relax"}
            )
            rewritten = rewrite_loaded_problem_script(loaded, overrides=overrides)[
                "rendered_source"
            ]
            self.assertIn("dt_min=1e-16", rewritten)
            self.assertIn("dt_max=5e-14", rewritten)
            self.assertIn("max_err=1e-06", rewritten)

            scene["study"]["solver"] = {"dt_min": 2e-13}
            bad_bounds = builder_overrides_from_scene_document(scene)
            with self.assertRaises(ValueError):
                rewrite_loaded_problem_script(loaded, overrides=bad_bounds)

            scene["study"]["solver"] = {"max_err": None}
            invalid_clear = builder_overrides_from_scene_document(scene)
            with self.assertRaises(ValueError):
                rewrite_loaded_problem_script(loaded, overrides=invalid_clear)

    def test_chained_convenience_updates_preserve_unspecified_policy_values(self) -> None:
        self._configure_study()
        fm.solver(
            integrator="rk45",
            dt_initial=2e-16,
            dt_min=1e-16,
            dt_max=1e-13,
            max_err=1e-6,
        )

        fm.solver(max_err=2e-6)
        policy = flat_world._state._adaptive_timestep_policy
        self.assertEqual(policy.dt_initial, 2e-16)
        self.assertEqual(policy.dt_min, 1e-16)
        self.assertEqual(policy.dt_max, 1e-13)
        self.assertEqual(policy.atol, 2e-6)

        fm.solver(dt_max=5e-14)
        policy = flat_world._state._adaptive_timestep_policy
        self.assertEqual(policy.dt_initial, 2e-16)
        self.assertEqual(policy.dt_min, 1e-16)
        self.assertEqual(policy.dt_max, 5e-14)
        self.assertEqual(policy.atol, 2e-6)

    def test_script_override_switches_adaptive_base_to_fixed_policy(self) -> None:
        study = self._configure_study()
        study.solver(
            integrator="rk45", dt_min=1e-16, dt_max=1e-13, max_err=1e-6
        )
        loaded = LoadedProblem(
            problem=flat_world._build_problem(),
            source_path=Path("adaptive_to_fixed.py"),
            script_source="",
            entrypoint_kind="workspace",
            default_until_seconds=2e-12,
        )

        rewritten = rewrite_loaded_problem_script(
            loaded, overrides={"solver": {"fixed_timestep": 2e-15}}
        )["rendered_source"]

        solver_line = next(line for line in rewritten.splitlines() if ".solver(" in line)
        self.assertIn("fix_dt=2e-15", solver_line)
        self.assertNotIn("max_err=", solver_line)
        self.assertNotIn("adaptive_timestep=", solver_line)

    def test_script_override_switches_fixed_base_to_adaptive_policy(self) -> None:
        study = self._configure_study()
        study.solver(integrator="rk45", fix_dt=2e-15)
        loaded = LoadedProblem(
            problem=flat_world._build_problem(),
            source_path=Path("fixed_to_adaptive.py"),
            script_source="",
            entrypoint_kind="workspace",
            default_until_seconds=2e-12,
        )

        rewritten = rewrite_loaded_problem_script(
            loaded,
            overrides={
                "solver": {
                    "dt_min": 1e-16,
                    "dt_max": 1e-13,
                    "max_err": 1e-6,
                }
            },
        )["rendered_source"]

        solver_line = next(line for line in rewritten.splitlines() if ".solver(" in line)
        self.assertIn("dt_min=1e-16", solver_line)
        self.assertIn("max_err=1e-06", solver_line)
        self.assertNotIn("fix_dt=", solver_line)

    def test_fixed_builder_scene_round_trip_ignores_empty_adaptive_keys(self) -> None:
        source = """
        import fullmag as fm

        study = fm.study("fixed_round_trip")
        study.engine("fdm")
        study.cell(5e-9, 5e-9, 5e-9)
        body = study.geometry(fm.Box(100e-9, 20e-9, 5e-9), name="track")
        body.Ms = 800e3
        body.Aex = 13e-12
        body.alpha = 0.1
        study.solver(integrator="rk45", fix_dt=2e-15)
        study.stages.add_run(until=2e-12)
        """
        with TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "fixed_round_trip.py"
            path.write_text(textwrap.dedent(source), encoding="utf-8")
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)
            draft = export_builder_draft(loaded)
            draft["solver"].update(
                {
                    "dt_initial": None,
                    "dt_min": None,
                    "dt_max": None,
                    "max_err": None,
                    "adaptive_timestep": None,
                }
            )
            scene = build_scene_document_from_builder(draft)
            overrides = builder_overrides_from_scene_document(scene)
            rewritten = rewrite_loaded_problem_script(loaded, overrides=overrides)[
                "rendered_source"
            ]
            rewritten_path = Path(tmp_dir) / "fixed_rewritten.py"
            rewritten_path.write_text(rewritten, encoding="utf-8")
            reloaded = fm.load_problem_from_script(rewritten_path, lightweight_assets=True)

        solver_line = next(line for line in rewritten.splitlines() if ".solver(" in line)
        self.assertIn("fix_dt=2e-15", solver_line)
        self.assertNotIn("max_err=", solver_line)
        dynamics = reloaded.problem.study.dynamics
        self.assertEqual(dynamics.fixed_timestep, 2e-15)
        self.assertIsNone(dynamics.adaptive_timestep)

    def test_script_override_rejects_advanced_and_active_convenience_mix(self) -> None:
        study = self._configure_study()
        study.solver(
            integrator="rk45",
            adaptive_timestep=fm.AdaptiveTimestep(atol=1e-6, rtol=1e-4),
        )
        loaded = LoadedProblem(
            problem=flat_world._build_problem(),
            source_path=Path("mixed_override.py"),
            script_source="",
            entrypoint_kind="workspace",
            default_until_seconds=2e-12,
        )

        with self.assertRaisesRegex(ValueError, "exactly one timestep policy"):
            rewrite_loaded_problem_script(
                loaded,
                overrides={
                    "solver": {
                        "adaptive_timestep": {"safety": 0.75},
                        "max_err": 2e-6,
                    }
                },
            )

    def test_script_override_rejects_incompatible_effective_integrator(self) -> None:
        study = self._configure_study()
        study.solver(
            integrator="rk45", dt_min=1e-16, dt_max=1e-13, max_err=1e-6
        )
        loaded = LoadedProblem(
            problem=flat_world._build_problem(),
            source_path=Path("invalid_integrator_override.py"),
            script_source="",
            entrypoint_kind="workspace",
            default_until_seconds=2e-12,
        )

        with self.assertRaisesRegex(ValueError, "adaptive timestep requires"):
            rewrite_loaded_problem_script(
                loaded, overrides={"solver": {"integrator": "rk4"}}
            )

    def test_canonical_script_and_scene_round_trip_preserve_omitted_initial(self) -> None:
        source = """
        import fullmag as fm

        study = fm.study("canonical_adaptive")
        study.engine("fdm")
        study.cell(5e-9, 5e-9, 5e-9)
        body = study.geometry(fm.Box(100e-9, 20e-9, 5e-9), name="track")
        body.Ms = 800e3
        body.Aex = 13e-12
        body.alpha = 0.1
        body.m = fm.texture.uniform(1, 0, 0)
        study.solver(integrator="rk45", dt_min=1e-16, dt_max=1e-14, max_err=1e-6)
        study.stages.add_run(until=2e-12)
        """
        with TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "canonical_adaptive.py"
            path.write_text(textwrap.dedent(source), encoding="utf-8")
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)
            draft = export_builder_draft(loaded)
            scene = build_scene_document_from_builder(draft)
            overrides = builder_overrides_from_scene_document(scene)
            rewritten = rewrite_loaded_problem_script(loaded, overrides=overrides)[
                "rendered_source"
            ]
            rewritten_path = Path(tmp_dir) / "canonical_adaptive_rewritten.py"
            rewritten_path.write_text(rewritten, encoding="utf-8")
            reloaded = fm.load_problem_from_script(rewritten_path, lightweight_assets=True)

        solver_line = next(line for line in rewritten.splitlines() if ".solver(" in line)
        self.assertIn("dt_min=1e-16", solver_line)
        self.assertIn("dt_max=1e-14", solver_line)
        self.assertIn("max_err=1e-06", solver_line)
        self.assertNotIn("dt_initial=", solver_line)
        adaptive = reloaded.problem.study.to_ir()["dynamics"]["adaptive_timestep"]
        self.assertIsNone(adaptive["dt_initial"])

    def test_switch_advanced_adaptive_to_max_error_mode_lowers_canonically_and_rejects_advanced_controls(
        self,
    ) -> None:
        source = """
        import fullmag as fm

        study = fm.study("switch_to_max_error")
        study.engine("fdm")
        study.cell(5e-9, 5e-9, 5e-9)
        body = study.geometry(fm.Box(100e-9, 20e-9, 5e-9), name="track")
        body.Ms = 800e3
        body.Aex = 13e-12
        body.alpha = 0.1
        body.m = fm.texture.uniform(1, 0, 0)
        study.solver(
            integrator="rk45",
            adaptive_timestep=fm.AdaptiveTimestep(
                atol=1e-6, rtol=1e-4, dt_min=2e-15, safety=0.9, growth_limit=5.0, shrink_limit=0.1
            ),
        )
        study.stages.add_run(until=2e-12)
        """
        with TemporaryDirectory() as tmp_dir:
            path = Path(tmp_dir) / "switch_to_max_error.py"
            path.write_text(textwrap.dedent(source), encoding="utf-8")
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)
            rewritten = rewrite_loaded_problem_script(
                loaded,
                overrides={
                    "solver": {
                        "adaptive_timestep": {
                            "tolerance_mode": "max_error",
                            "atol": 5e-7,
                            "dt_min": 2e-15,
                        }
                    }
                },
            )["rendered_source"]
            solver_line = next(line for line in rewritten.splitlines() if ".solver(" in line)
            self.assertIn("max_err=5e-07", solver_line)
            self.assertIn("dt_min=2e-15", solver_line)
            self.assertNotIn("fm.AdaptiveTimestep(", solver_line)
            with self.assertRaisesRegex(ValueError, "unrenderable advanced controls"):
                rewrite_loaded_problem_script(
                    loaded,
                    overrides={
                        "solver": {
                            "adaptive_timestep": {
                                "tolerance_mode": "max_error",
                                "atol": 5e-7,
                                "safety": 0.75,
                            }
                        }
                    },
                )

    def test_stage_local_relax_dt_preserves_global_solver_and_inheriting_run_follows_global_switch(
        self,
    ) -> None:
        # P1 #1: two add_relax stages (2e-15, 8e-15) with global auto/no fixed step ->
        # unrelated PBC rewrite must NOT pollute global solver for an appended 3rd stage.
        relax_src = textwrap.dedent(
            """
            import fullmag as fm
            study = fm.study("two_relax_no_global_dt")
            study.engine("fdm")
            film = study.geometry(fm.Box(80e-9, 60e-9, 20e-9), name="film")
            film.Ms = 800e3
            film.Aex = 13e-12
            film.alpha = 0.02
            film.m = fm.texture.uniform(1, 0, 0)
            study.stages.add_relax(algorithm="llg_overdamped", tolT=1e-4, dt=2e-15)
            study.stages.add_relax(algorithm="llg_overdamped", tolT=1e-5, dt=8e-15)
            """
        )
        with TemporaryDirectory() as tmp_dir:
            p = Path(tmp_dir) / "two_relax.py"
            p.write_text(relax_src, encoding="utf-8")
            loaded = fm.load_problem_from_script(p, lightweight_assets=True)
            scene = build_scene_document_from_builder(export_builder_draft(loaded))
            overrides = builder_overrides_from_scene_document(scene)
            overrides["pbc"] = {
                "axes": ["periodic", "periodic", "open"],
                "demag": "truncated_images",
                "image_counts": [2, 2, 0],
            }
            rewritten = rewrite_loaded_problem_script(loaded, overrides=overrides)[
                "rendered_source"
            ]
            append_third = '\nstudy.stages.add_run(stage_id="third", until=1e-10)\n'
            p_orig = Path(tmp_dir) / "orig_third.py"
            p_rew = Path(tmp_dir) / "rew_third.py"
            p_orig.write_text(relax_src + append_third, encoding="utf-8")
            p_rew.write_text(rewritten + append_third, encoding="utf-8")
            orig_doc = build_scene_document_from_builder(
                export_builder_draft(fm.load_problem_from_script(p_orig, lightweight_assets=True))
            )
            rew_doc = build_scene_document_from_builder(
                export_builder_draft(fm.load_problem_from_script(p_rew, lightweight_assets=True))
            )
            self.assertEqual(rew_doc["study"]["solver"]["integrator"], "auto")
            self.assertEqual(rew_doc["study"]["solver"].get("fixed_timestep", ""), "")
            self.assertEqual(orig_doc["study"]["stages"][2]["integrator"], "auto")
            self.assertEqual(rew_doc["study"]["stages"][2]["integrator"], "auto")
            self.assertEqual(rew_doc["study"]["stages"][2].get("fixed_timestep", ""), "")

        # P1 #2: global rk45 advanced + inheriting plain add_run -> switch to max_error=5e-7
        # even when SceneDocument still carries the pre-switch stage snapshot.
        run_src = textwrap.dedent(
            """
            import fullmag as fm
            study = fm.study("inheriting_run_max_error")
            study.engine("fdm")
            film = study.geometry(fm.Box(80e-9, 60e-9, 20e-9), name="film")
            film.Ms = 800e3
            film.Aex = 13e-12
            film.alpha = 0.02
            film.m = fm.texture.uniform(1, 0, 0)
            study.solver(
                integrator="rk45",
                adaptive_timestep=fm.AdaptiveTimestep(atol=1e-6, rtol=1e-4, dt_min=1e-15),
            )
            study.stages.add_run(1e-12)
            """
        )
        with TemporaryDirectory() as tmp_dir:
            p = Path(tmp_dir) / "inheriting_run.py"
            p.write_text(run_src, encoding="utf-8")
            loaded = fm.load_problem_from_script(p, lightweight_assets=True)
            scene = build_scene_document_from_builder(export_builder_draft(loaded))
            overrides = builder_overrides_from_scene_document(scene)
            overrides["solver"] = {
                "integrator": "rk45",
                "adaptive_timestep": {
                    "tolerance_mode": "max_error",
                    "atol": 5e-7,
                    "dt_min": 1e-15,
                },
            }
            rewritten = rewrite_loaded_problem_script(loaded, overrides=overrides)[
                "rendered_source"
            ]
            p_out = Path(tmp_dir) / "inheriting_run_out.py"
            p_out.write_text(rewritten, encoding="utf-8")
            reloaded_doc = build_scene_document_from_builder(
                export_builder_draft(fm.load_problem_from_script(p_out, lightweight_assets=True))
            )
            self.assertAlmostEqual(float(reloaded_doc["study"]["solver"]["max_err"]), 5e-7, places=14)
            self.assertIsNone(reloaded_doc["study"]["solver"].get("adaptive_timestep"))
            run_stage = reloaded_doc["study"]["stages"][0]
            self.assertEqual(run_stage["adaptive_timestep"]["tolerance_mode"], "max_error")
            self.assertAlmostEqual(float(run_stage["adaptive_timestep"]["atol"]), 5e-7, places=14)
            self.assertAlmostEqual(float(run_stage["adaptive_timestep"]["rtol"]), 0.0, places=14)

    def test_inheriting_run_with_null_stage_timestep_placeholders_retains_global_policy(
        self,
    ) -> None:
        src = textwrap.dedent(
            """
            import fullmag as fm
            study = fm.study("fixed_global_inheriting_run")
            study.engine("fdm")
            film = study.geometry(fm.Box(300e-9, 300e-9, 5e-9), name="Py Layer")
            film.Ms = 800e3
            film.Aex = 13e-12
            film.alpha = 0.01
            film.m = fm.texture.uniform(1, 0, 0)
            study.solver(integrator="rk45", fix_dt=1e-13)
            study.stages.add_relax(stage_id="relax_1", algorithm="llg_overdamped", tolA=1e-4, max_steps=50000, relax_alpha=1, dt=5e-14)
            study.stages.add_run(stage_id="run_2", until=1e-9)
            """
        )
        with TemporaryDirectory() as tmp_dir:
            p = Path(tmp_dir) / "fixed_global_run.py"
            p.write_text(src, encoding="utf-8")
            loaded = fm.load_problem_from_script(p, lightweight_assets=True)
            scene = build_scene_document_from_builder(export_builder_draft(loaded))
            overrides = builder_overrides_from_scene_document(scene)
            # Simulate SceneDocument projecting explicit null timestep placeholders
            # on a plain inheriting add_run stage after an add_relax stage.
            overrides["stages"][1]["fixed_timestep"] = None
            overrides["stages"][1]["adaptive_timestep"] = None
            rewritten = rewrite_loaded_problem_script(loaded, overrides=overrides)[
                "rendered_source"
            ]
            self.assertNotIn('study.solver(integrator="rk45")\n', rewritten)
            p_out = Path(tmp_dir) / "fixed_global_run_out.py"
            p_out.write_text(rewritten, encoding="utf-8")
            reloaded = fm.load_problem_from_script(p_out, lightweight_assets=True)
            self.assertEqual(reloaded.stages[1].problem.study.dynamics.integrator, "rk45")
            self.assertAlmostEqual(
                float(reloaded.stages[1].problem.study.dynamics.fixed_timestep),
                1e-13,
                places=20,
            )


if __name__ == "__main__":
    unittest.main()
