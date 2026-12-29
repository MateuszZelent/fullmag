"""Tests for HysteresisSupervisor Python DSL, apply_realism, IR parity, and round-trip."""

from __future__ import annotations

import copy
import math
import tempfile
import textwrap
import unittest
from pathlib import Path

import fullmag as fm
from fullmag.runtime.loader import load_problem_from_script
from fullmag.runtime.scene_document import build_scene_document_from_builder
from fullmag.runtime.script_builder import (
    export_builder_draft,
    render_scene_document_as_script,
    rewrite_loaded_problem_script,
)
from fullmag.runtime.script_builder.direct_problem import (
    _build_hysteresis_kwargs,
    materialize_loaded_problem,
)
from fullmag.runtime.script_builder.domains.stages import (
    _render_hysteresis_payload_args,
    _render_hysteresis_supervisor,
)


def _load(script: str):
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "study.py"
        path.write_text(textwrap.dedent(script), encoding="utf-8")
        return load_problem_from_script(path, lightweight_assets=True)


def _base_film_script(stage_call: str, *, extra_magnet_lines: str = "") -> str:
    return textwrap.dedent(
        f"""
        import fullmag as fm

        study = fm.study("hysteresis_supervisor_test")
        study.engine("fdm")
        study.device("cpu")
        study.mode("strict")
        study.universe(mode="manual", size=(100e-9, 100e-9, 10e-9), center=(0.0, 0.0, 0.0))
        study.cell(10e-9, 10e-9, 10e-9)

        film = study.geometry(fm.Box(size=(100e-9, 100e-9, 10e-9), name="film"), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.02
        film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
        {extra_magnet_lines}
        study.exchange()
        study.demag()

        {stage_call}
        """
    )


class HysteresisSupervisorDslTests(unittest.TestCase):
    def test_top_level_exports_and_presets(self) -> None:
        for symbol in (
            "HysteresisSupervisor",
            "AdaptiveFieldStep",
            "SaddleProbe",
            "ThermalKickPolicy",
            "IsothermalPolicy",
            "GrainsPreset",
            "NucleationSpot",
            "SupervisorBudget",
        ):
            self.assertTrue(hasattr(fm, symbol), f"missing top-level export fm.{symbol}")
            self.assertIn(symbol, fm.__all__)

        self.assertEqual(fm.HysteresisSupervisor.off().to_ir(), {"mode": "off"})
        self.assertEqual(fm.HysteresisSupervisor.conservative().to_ir(), {"mode": "conservative"})
        self.assertEqual(fm.HysteresisSupervisor.auto().to_ir(), {"mode": "auto"})
        self.assertEqual(fm.HysteresisSupervisor.pbc_realistic().to_ir(), {"mode": "pbc_realistic"})

        custom_pbc = fm.HysteresisSupervisor.pbc_realistic(
            grains_preset=fm.GrainsPreset(grain_size_m=18e-9, seed=99)
        )
        self.assertEqual(custom_pbc.mode, "pbc_realistic")
        self.assertEqual(custom_pbc.grains_preset.grain_size_m, 18e-9)  # type: ignore[union-attr]
        self.assertEqual(fm.HysteresisSupervisor.from_ir(custom_pbc.to_ir()), custom_pbc)

        for preset_name in ("off", "conservative", "auto", "pbc_realistic"):
            preset_obj = getattr(fm.HysteresisSupervisor, preset_name)()
            self.assertEqual(fm.HysteresisSupervisor.from_ir(preset_name), preset_obj)
            self.assertEqual(fm.HysteresisSupervisor.from_ir(preset_obj.to_ir()), preset_obj)

    def test_supervisor_none_omitted_and_string_shortcuts_expand(self) -> None:
        outputs = (fm.SaveScalar(scalar="E_total", every=1e-12),)
        plain = fm.Hysteresis(
            outputs=outputs,
            field_min_mT=-80.0,
            field_max_mT=80.0,
            field_step_mT=5.0,
            direction=(1.0, 0.0, 0.0),
        )
        self.assertIsNone(plain.supervisor)
        self.assertNotIn("supervisor", plain.to_ir())
        self.assertFalse(
            any(arg.startswith("supervisor=") for arg in _render_hysteresis_payload_args(plain.to_ir()))
        )

        for shortcut in ("off", "conservative", "auto", "pbc_realistic", " AUTO "):
            stage = fm.Hysteresis(
                outputs=outputs,
                field_min_mT=-80.0,
                field_max_mT=80.0,
                field_step_mT=5.0,
                direction=(1.0, 0.0, 0.0),
                supervisor=shortcut,
            )
            expected_mode = shortcut.strip().lower()
            self.assertIsInstance(stage.supervisor, fm.HysteresisSupervisor)
            self.assertEqual(stage.supervisor.mode, expected_mode)  # type: ignore[union-attr]
            self.assertEqual(stage.to_ir()["supervisor"], {"mode": expected_mode})

        with self.assertRaises(ValueError):
            fm.Hysteresis(outputs=outputs, field_min_mT=-10.0, field_max_mT=10.0, supervisor="custom")
        with self.assertRaises(ValueError):
            fm.Hysteresis(outputs=outputs, field_min_mT=-10.0, field_max_mT=10.0, supervisor="magic")
        with self.assertRaises(TypeError):
            fm.Hysteresis(outputs=outputs, field_min_mT=-10.0, field_max_mT=10.0, supervisor=123)  # type: ignore[arg-type]

    def test_custom_config_ir_schema_and_from_ir_parity(self) -> None:
        sup = fm.HysteresisSupervisor(
            mode="custom",
            adaptive_step=fm.AdaptiveFieldStep(
                enable_shrink=True,
                enable_grow=False,
                min_step_mT=0.25,
                max_step_mT=12.0,
                max_dm=0.05,
                max_angle_deg=12.0,
                max_structural_energy_jump_rel=0.08,
                flat_dm=0.003,
                flat_chi_per_mT=0.002,
                flat_streak=4,
                grow_factor=1.5,
                shrink_factor=0.4,
                rollback_depth=3,
                preserve_exact_fields_mT=(0.0, 5.0),
            ),
            solver_escalation="auto",
            perturbation_probe=fm.SaddleProbe(
                policy="auto",
                angle_rad=0.03,
                include_low_k_modes=True,
                min_energy_drop_rel=2e-6,
                min_energy_drop_abs_j=1e-21,
                probe_every_n_locked=3,
                seed=777,
            ),
            thermal_kick=fm.ThermalKickPolicy(
                policy="advise",
                temperature_K=200.0,
                duration_s=40e-12,
                timestep_s=2e-13,
                quench_to_zero_K=True,
                seed=888,
            ),
            isothermal=fm.IsothermalPolicy(
                temperature_K=300.0,
                dwell_time_s=600e-12,
                average_window_s=150e-12,
                timestep_s=1e-13,
                seed=999,
            ),
            grains_policy="preflight_auto",
            grains_preset=fm.GrainsPreset(
                grain_size_m=20e-9,
                seed=2026,
                ms_std_rel=0.04,
                ku1_std_rel=0.06,
                axis_distribution="uniform_in_plane",
                cone_angle_rad=0.08,
                gb_exchange_scale=0.9,
                object_ids=("film",),
            ),
            nucleation_spot_policy="advise",
            nucleation_spot=fm.NucleationSpot(
                position_frac=(0.2, 0.3, 0.5),
                radius_m=15e-9,
                parameter="ku1",
                scale=0.8,
                object_id="film",
            ),
            budget=fm.SupervisorBudget(
                max_rollbacks_per_branch=25,
                max_probes_per_branch=10,
                max_points_per_branch=300,
                max_restarts=2,
            ),
        )
        ir = sup.to_ir()
        self.assertEqual(
            set(ir.keys()),
            {
                "mode",
                "adaptive_step",
                "solver_escalation",
                "perturbation_probe",
                "thermal_kick",
                "isothermal",
                "grains_policy",
                "grains_preset",
                "nucleation_spot_policy",
                "nucleation_spot",
                "budget",
            },
        )
        self.assertEqual(ir["adaptive_step"]["preserve_exact_fields_mT"], [0.0, 5.0])  # type: ignore[index]
        self.assertEqual(ir["grains_preset"]["object_ids"], ["film"])  # type: ignore[index]
        self.assertEqual(ir["nucleation_spot"]["position_frac"], [0.2, 0.3, 0.5])  # type: ignore[index]
        self.assertEqual(ir["nucleation_spot"]["object_id"], "film")  # type: ignore[index]
        self.assertEqual(fm.HysteresisSupervisor.from_ir(ir), sup)

    def test_validation_errors(self) -> None:
        # Bad rollback_depth
        with self.assertRaises(ValueError):
            fm.AdaptiveFieldStep(rollback_depth=0)
        with self.assertRaises(ValueError):
            fm.AdaptiveFieldStep(rollback_depth=5)
        with self.assertRaises(TypeError):
            fm.AdaptiveFieldStep(rollback_depth=True)  # type: ignore[arg-type]

        # Bad step bounds / factors
        with self.assertRaises(ValueError):
            fm.AdaptiveFieldStep(min_step_mT=10.0, max_step_mT=5.0)
        with self.assertRaises(ValueError):
            fm.AdaptiveFieldStep(min_step_mT=0.0)
        with self.assertRaises(ValueError):
            fm.AdaptiveFieldStep(grow_factor=1.0)
        with self.assertRaises(ValueError):
            fm.AdaptiveFieldStep(shrink_factor=1.0)
        with self.assertRaises(ValueError):
            fm.AdaptiveFieldStep(max_dm=2.5)
        with self.assertRaises(ValueError):
            fm.AdaptiveFieldStep(flat_streak=0)
        with self.assertRaises(ValueError):
            fm.AdaptiveFieldStep(preserve_exact_fields_mT=(math.nan,))

        # Negative / zero / invalid temperatures and time windows
        with self.assertRaises(ValueError):
            fm.ThermalKickPolicy(temperature_K=-10.0)
        with self.assertRaises(ValueError):
            fm.ThermalKickPolicy(temperature_K=0.0)
        with self.assertRaises(ValueError):
            fm.ThermalKickPolicy(duration_s=1e-13, timestep_s=2e-13)
        with self.assertRaises(ValueError):
            fm.IsothermalPolicy(temperature_K=-300.0)
        with self.assertRaises(ValueError):
            fm.IsothermalPolicy(temperature_K=0.0)
        with self.assertRaises(ValueError):
            fm.IsothermalPolicy(temperature_K=300.0, dwell_time_s=100e-12, average_window_s=200e-12)
        with self.assertRaises(ValueError):
            fm.IsothermalPolicy(temperature_K=300.0, average_window_s=1e-13, timestep_s=2e-13)

        # Invalid policies & enum values
        with self.assertRaises(ValueError):
            fm.HysteresisSupervisor(mode="turbo")
        with self.assertRaises(ValueError):
            fm.HysteresisSupervisor(mode="custom", solver_escalation="always")
        with self.assertRaises(ValueError):
            fm.HysteresisSupervisor(mode="custom", grains_policy="mid_branch")
        with self.assertRaises(ValueError):
            fm.HysteresisSupervisor(mode="custom", nucleation_spot_policy="invalid")
        with self.assertRaises(ValueError):
            fm.SaddleProbe(policy="invalid")
        with self.assertRaises(ValueError):
            fm.ThermalKickPolicy(policy="invalid")
        with self.assertRaises(ValueError):
            fm.GrainsPreset(axis_distribution="hexagonal")
        with self.assertRaises(ValueError):
            fm.GrainsPreset(ms_std_rel=0.6)
        with self.assertRaises(ValueError):
            fm.GrainsPreset(object_ids=())
        with self.assertRaises(ValueError):
            fm.NucleationSpot(parameter="aex")
        with self.assertRaises(ValueError):
            fm.NucleationSpot(position_frac=(1.2, 0.5, 0.5))
        with self.assertRaises(ValueError):
            fm.NucleationSpot(scale=0.0)
        with self.assertRaises(ValueError):
            fm.SupervisorBudget(max_points_per_branch=0)
        with self.assertRaises(ValueError):
            fm.SaddleProbe(seed=-1)

    def test_magnet_apply_realism_uniaxial_and_soft_py(self) -> None:
        # 1) Uniaxial magnet (Ku1 > 0): lowers grains to Voronoi + spot to Ku1 radial field
        with fm.execution_context():
            s = fm.study("realism_uniaxial")
            s.engine("fdm").device("cpu").mode("strict")
            s.cell(10e-9, 10e-9, 2e-9)
            film = s.geometry(
                fm.Translate(fm.Box(size=(200e-9, 100e-9, 2e-9), name="film"), (50e-9, 0.0, 0.0)),
                "film",
            )
            film.Ms = 1.0e6
            film.Aex = 15e-12
            film.Ku1 = 8.0e5
            film.anisU = (0.0, 0.0, 1.0)
            film.m = fm.texture.uniform(0, 0, 1)
            ret = film.apply_realism(
                grains=fm.GrainsPreset(
                    grain_size_m=20e-9,
                    seed=42,
                    ms_std_rel=0.03,
                    ku1_std_rel=0.05,
                    axis_distribution="cone",
                    cone_angle_rad=0.07,
                    gb_exchange_scale=0.95,
                ),
                nucleation_spot=fm.NucleationSpot(
                    position_frac=(0.25, 0.25, 0.5),
                    radius_m=15e-9,
                    parameter="auto",
                    scale=0.80,
                ),
            )
            self.assertIs(ret, film)
            ir = s.to_ir()
            self.assertEqual(len(ir["voronoi_fields"]), 1)
            vf = ir["voronoi_fields"][0]
            self.assertEqual(vf["object_id"], "film")
            self.assertEqual(vf["grain_size"], 20e-9)
            self.assertEqual(vf["seed"], 42)
            self.assertEqual(vf["ms_std"], 0.03)
            self.assertEqual(vf["ku1_mean"], 8.0e5)
            self.assertAlmostEqual(vf["ku1_std"], 4.0e4)
            self.assertEqual(vf["axis_distribution"], "cone_around_axis")
            self.assertEqual(vf["cone_angle_rad"], 0.07)
            self.assertEqual(vf["cone_axis"], [0.0, 0.0, 1.0])
            self.assertEqual(vf["gb_exchange_scale"], 0.95)

            self.assertEqual(len(ir["material_parameter_fields"]), 1)
            mpf = ir["material_parameter_fields"][0]
            self.assertEqual(mpf["owner_object"], "film")
            self.assertEqual(mpf["parameter"], "ku1")
            val = mpf["value"]
            self.assertEqual(val["kind"], "radial")
            self.assertEqual(val["frame"], "world")
            # Box x in [-50, 150] nm -> 0.25 -> 0.0 nm; y in [-50, 50] nm -> 0.25 -> -25 nm; z -> 0
            self.assertAlmostEqual(val["center"][0], 0.0)
            self.assertAlmostEqual(val["center"][1], -25e-9)
            self.assertAlmostEqual(val["center"][2], 0.0)
            self.assertEqual(val["radius"], 15e-9)
            self.assertAlmostEqual(val["inside"], 6.4e5)
            self.assertAlmostEqual(val["outside"], 8.0e5)

        # 2) Soft Permalloy (Ku1 == 0): auto spot lowers to Ms radial field; explicit ku1 raises
        with fm.execution_context():
            s = fm.study("realism_soft_py")
            s.engine("fdm").device("cpu").mode("strict")
            s.cell(10e-9, 10e-9, 10e-9)
            py = s.geometry(fm.Box(size=(500e-9, 500e-9, 10e-9), name="py"), "py")
            py.Ms = 800e3
            py.Aex = 13e-12
            py.Ku1 = 0.0
            py.m = fm.texture.uniform(1, 0, 0)
            with self.assertRaises(ValueError):
                py.apply_realism(nucleation_spot=fm.NucleationSpot(parameter="ku1"))

            py.apply_realism(
                nucleation_spot=fm.NucleationSpot(
                    position_frac=(0.25, 0.25, 0.5),
                    radius_m=20e-9,
                    parameter="auto",
                    scale=0.85,
                )
            )
            ir = s.to_ir()
            self.assertEqual(len(ir["material_parameter_fields"]), 1)
            mpf = ir["material_parameter_fields"][0]
            self.assertEqual(mpf["parameter"], "ms")
            val = mpf["value"]
            self.assertEqual(val["kind"], "radial")
            self.assertAlmostEqual(val["center"][0], -125e-9)
            self.assertAlmostEqual(val["center"][1], -125e-9)
            self.assertAlmostEqual(val["center"][2], 0.0)
            self.assertAlmostEqual(val["inside"], 680e3)
            self.assertAlmostEqual(val["outside"], 800e3)

        # 3) Script round-trip of apply_realism lowering (Voronoi + radial material field)
        loaded_real = _load(
            _base_film_script(
                'study.stages.add_hysteresis_sweep(field_min_mT=-80.0, field_max_mT=80.0, field_step_mT=5.0, direction=(1.0, 0.0, 0.0), supervisor="auto")',
                extra_magnet_lines=(
                    'film.apply_realism('
                    'grains=fm.GrainsPreset(grain_size_m=20e-9, seed=1337, ms_std_rel=0.03), '
                    'nucleation_spot=fm.NucleationSpot(position_frac=(0.25, 0.25, 0.5), radius_m=15e-9, scale=0.85)'
                    ')'
                ),
            )
        )
        orig_ir = loaded_real.problem.to_ir(include_geometry_assets=False)
        scene_real = build_scene_document_from_builder(export_builder_draft(loaded_real))
        rendered_real = render_scene_document_as_script(scene_real)
        self.assertIn("fm.fields.voronoi(", rendered_real)
        self.assertIn("fm.fields.radial(", rendered_real)
        reloaded_real = _load(rendered_real)
        reloaded_ir = reloaded_real.problem.to_ir(include_geometry_assets=False)
        self.assertEqual(reloaded_ir["voronoi_fields"], orig_ir["voronoi_fields"])
        self.assertEqual(
            reloaded_ir["material_parameter_fields"],
            orig_ir["material_parameter_fields"],
        )

    def test_script_builder_extractor_and_direct_problem_roundtrip(self) -> None:
        cases = (
            (
                "preset_auto",
                'study.stages.add_hysteresis_sweep(field_min_mT=-80.0, field_max_mT=80.0, field_step_mT=5.0, direction=(1.0, 0.0, 0.0), supervisor="auto")',
                "supervisor=fm.HysteresisSupervisor.auto()",
            ),
            (
                "preset_pbc_realistic",
                'study.stages.add_hysteresis_sweep(field_min_mT=-80.0, field_max_mT=80.0, field_step_mT=5.0, direction=(1.0, 0.0, 0.0), supervisor=fm.HysteresisSupervisor.pbc_realistic())',
                "supervisor=fm.HysteresisSupervisor.pbc_realistic()",
            ),
            (
                "custom_full",
                """study.stages.add_hysteresis_sweep(
                    field_min_mT=-80.0,
                    field_max_mT=80.0,
                    field_step_mT=5.0,
                    direction=(1.0, 0.0, 0.0),
                    bias_field_mT=(0.0, 0.1, 0.0),
                    supervisor=fm.HysteresisSupervisor(
                        mode="custom",
                        adaptive_step=fm.AdaptiveFieldStep(
                            enable_shrink=True,
                            enable_grow=True,
                            min_step_mT=0.5,
                            max_step_mT=10.0,
                            rollback_depth=2,
                            preserve_exact_fields_mT=(0.0,),
                        ),
                        solver_escalation="auto",
                        perturbation_probe=fm.SaddleProbe(policy="auto", angle_rad=0.025, seed=123),
                        thermal_kick=fm.ThermalKickPolicy(policy="advise", temperature_K=120.0),
                        grains_policy="preflight_auto",
                        grains_preset=fm.GrainsPreset(grain_size_m=22e-9, seed=55),
                        nucleation_spot_policy="advise",
                        nucleation_spot=fm.NucleationSpot(position_frac=(0.25, 0.25, 0.5), radius_m=18e-9, scale=0.85),
                        budget=fm.SupervisorBudget(max_rollbacks_per_branch=30, max_points_per_branch=250),
                    ),
                )""",
                'fm.HysteresisSupervisor(mode="custom"',
            ),
        )

        for label, stage_call, expected_snippet in cases:
            with self.subTest(case=label):
                loaded = _load(_base_film_script(stage_call))
                orig_study_ir = loaded.stages[0].problem.to_ir()["study"]
                self.assertIn("supervisor", orig_study_ir)

                # 1. Problem -> SceneDocument (extractor)
                scene = build_scene_document_from_builder(export_builder_draft(loaded))
                scene_stage = scene["study"]["stages"][0]
                self.assertEqual(scene_stage["supervisor"], orig_study_ir["supervisor"])

                # 2. Problem rewrite -> reload
                rewritten = rewrite_loaded_problem_script(loaded)["rendered_source"]
                self.assertIn(expected_snippet, rewritten)
                reloaded_problem = _load(rewritten)
                self.assertEqual(
                    reloaded_problem.stages[0].problem.to_ir()["study"]["supervisor"],
                    orig_study_ir["supervisor"],
                )

                # 3. SceneDocument -> Canonical Python Script -> reload -> SceneDocument
                rendered_scene_script = render_scene_document_as_script(scene)
                self.assertIn(expected_snippet, rendered_scene_script)
                reloaded_scene_script = _load(rendered_scene_script)
                self.assertEqual(
                    reloaded_scene_script.stages[0].problem.to_ir()["study"]["supervisor"],
                    orig_study_ir["supervisor"],
                )
                scene2 = build_scene_document_from_builder(
                    export_builder_draft(reloaded_scene_script)
                )
                self.assertEqual(scene2["study"]["stages"][0]["supervisor"], orig_study_ir["supervisor"])

                # 4. Direct SceneDocument -> LoadedProblem (direct_problem parity)
                direct_loaded = materialize_loaded_problem(copy.deepcopy(scene), lightweight_assets=True)
                self.assertEqual(
                    direct_loaded.stages[0].problem.to_ir()["study"]["supervisor"],
                    orig_study_ir["supervisor"],
                )

        self.assertEqual(
            _render_hysteresis_supervisor("conservative"),
            "fm.HysteresisSupervisor.conservative()",
        )

    def test_audited_ui_hysteresis_authoring_fixes(self) -> None:
        # Build a baseline scene document with one hysteresis stage
        loaded = _load(
            _base_film_script(
                'study.stages.add_hysteresis_sweep(field_min_mT=-80.0, field_max_mT=80.0, field_step_mT=5.0, direction=(1.0, 0.0, 0.0))'
            )
        )
        base_scene = build_scene_document_from_builder(export_builder_draft(loaded))

        # Fix A: torque_tolerance / hysteresis_torque_tolerance + bias_field_mT + FieldOrientation global/sample
        # Exercise both scene['study']['stages'] (bootstrap path, no pipeline) and pipeline node path.
        for strip_pipeline in (True, False):
            with self.subTest(strip_pipeline=strip_pipeline):
                scene_a = copy.deepcopy(base_scene)
                if strip_pipeline:
                    scene_a["study"].pop("study_pipeline", None)
                targets = [scene_a["study"]["stages"][0]]
                if not strip_pipeline and "study_pipeline" in scene_a["study"]:
                    targets.append(scene_a["study"]["study_pipeline"]["nodes"][0]["payload"])
                for stage_a in targets:
                    stage_a["torque_tolerance"] = 1e-4
                    stage_a["bias_field_mT"] = [0.0, 0.5, 0.0]
                    stage_a["orientation"] = {"kind": "global", "vector": [1.0, 0.0, 0.0]}
                    stage_a["supervisor"] = "auto"

                script_a = render_scene_document_as_script(scene_a)
                self.assertIn("torque_tolerance=0.0001", script_a)
                self.assertIn("bias_field_mT=(0, 0.5, 0)", script_a)
                self.assertIn("fm.FieldOrientation.global_vector([1, 0, 0])", script_a)
                self.assertIn("supervisor=fm.HysteresisSupervisor.auto()", script_a)

                direct_a = materialize_loaded_problem(copy.deepcopy(scene_a), lightweight_assets=True)
                study_a = direct_a.stages[0].problem.to_ir()["study"]
                self.assertEqual(study_a["bias_field_mT"], [0.0, 0.5, 0.0])
                self.assertEqual(study_a["settle_pipeline"]["steps"][0]["torque_tolerance"], 1e-4)
                self.assertEqual(study_a["orientation"], {"kind": "global", "vector": [1.0, 0.0, 0.0]})
                self.assertEqual(study_a["supervisor"], {"mode": "auto"})

        # Fix B: SettleTree with wrapped steps + editor-only keys (step_id, branch_id, _rowId) + sample theta/phi
        scene_b = copy.deepcopy(base_scene)
        scene_b["study"].pop("study_pipeline", None)
        stage_b = scene_b["study"]["stages"][0]
        stage_b["orientation"] = {"kind": "sample", "theta": 30.0, "phi": 45.0}
        stage_b["settle_pipeline"] = {
            "kind": "tree",
            "default": {
                "steps": [
                    {
                        "kind": "minimize",
                        "step_id": "s0",
                        "_rowId": "r0",
                        "method": "projected_gradient_bb",
                        "torque_tolerance": None,
                        "energy_tolerance": 1e-20,
                        "max_steps": 500,
                        "on_non_convergence": "run_next_algorithm",
                        "alpha": 1.0,  # irrelevant editor leftover on minimize step
                    }
                ]
            },
            "branches": [
                {
                    "when": "non_converged",
                    "branch_id": "b0",
                    "run": {
                        "kind": "dynamics",
                        "step_id": "s1",
                        "alpha": 0.5,
                        "max_steps": 1000,
                        "on_non_convergence": "continue_with_warning",
                    },
                }
            ],
        }
        stage_b["hysteresis_torque_tolerance"] = 5e-5

        kwargs_b = _build_hysteresis_kwargs(stage_b)
        self.assertIsInstance(kwargs_b["orientation"], fm.FieldOrientation)
        self.assertEqual(kwargs_b["orientation"].theta_deg, 30.0)
        self.assertIsInstance(kwargs_b["settle_pipeline"], fm.SettleTree)
        self.assertIsInstance(kwargs_b["settle_pipeline"].default, fm.MinimizeStep)
        self.assertIsInstance(kwargs_b["settle_pipeline"].branches[0].run, fm.DynamicsSettleStep)
        self.assertEqual(kwargs_b["settle_pipeline"].branches[0].run.damping, 0.5)

        script_b = render_scene_document_as_script(scene_b)
        reloaded_b = _load(script_b)
        direct_b = materialize_loaded_problem(copy.deepcopy(scene_b), lightweight_assets=True)
        self.assertEqual(
            reloaded_b.stages[0].problem.to_ir()["study"]["settle_pipeline"],
            direct_b.stages[0].problem.to_ir()["study"]["settle_pipeline"],
        )


if __name__ == "__main__":
    unittest.main()
