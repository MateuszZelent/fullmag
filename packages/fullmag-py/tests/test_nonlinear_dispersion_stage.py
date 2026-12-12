from __future__ import annotations

import copy
import json
import textwrap
import unittest
from unittest.mock import patch
from pathlib import Path
from tempfile import TemporaryDirectory

import fullmag as fm
from fullmag.runtime.script_builder import (
    export_builder_draft,
    render_scene_document_as_script,
    rewrite_loaded_problem_script,
)
from fullmag.runtime.scene_document import build_scene_document_from_builder


def _load(script: str):
    with TemporaryDirectory() as tmp_dir:
        path = Path(tmp_dir) / "nonlinear_dispersion.py"
        path.write_text(textwrap.dedent(script), encoding="utf-8")
        return fm.load_problem_from_script(path, lightweight_assets=True)


_MESH_FIXTURE_PATH = (
    Path(__file__).resolve().parents[3]
    / "crates/fullmag-ir/tests/fixtures/waveguide_cross_section_mesh.v1.json"
)
_WAVEGUIDE_MESH = json.loads(_MESH_FIXTURE_PATH.read_text(encoding="utf-8"))


def _waveguide() -> dict[str, object]:
    reference = [[0.0, 0.0, 0.0] for _ in _WAVEGUIDE_MESH["nodes_uv_m"]]
    for node in (5, 6, 9, 10):
        reference[node] = [1.0, 0.0, 0.0]
    return {
        "frame": {
            "origin_m": [0.0, 0.0, 0.0],
            "e_u": [1.0, 0.0, 0.0],
            "e_v": [0.0, 1.0, 0.0],
            "axis_unit": [0.0, 0.0, 1.0],
        },
        "cross_section_mesh": copy.deepcopy(_WAVEGUIDE_MESH),
        "k_vector_rad_per_m": [0.0, 0.0, 2.5e6],
        "magnetostatic_bc": {
            "kind": "finite_air_cross_section_dirichlet",
            "boundary_component_ids": ["boundary-air-outer"],
        },
        "reference_m_xyz": reference,
        "action_target_j_s_per_m": 3.25e-18,
    }


_PREFIX = """
import fullmag as fm
study = fm.study("nonlinear-orbit")
study.engine("fem")
film = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="film")
film.Ms = 800e3
film.Aex = 13e-12
film.alpha = 0.0
film.m = fm.texture.uniform(0, 0, 1)
"""


_CPP_AUTO_OSCILLATOR = """
study.spin_torque(
    fm.SlonczewskiSTT(
        id="stt_nc",
        target=fm.RegionRef("film"),
        stack_normal=(0.0, 0.0, 1.0),
        current_density=(0.0, 0.0, 1.8e11),
        spin_polarization=(0.0, 0.0, 1.0),
        degree=0.55,
        lambda_asymmetry=1.2,
        epsilon_prime=0.0,
        free_layer_thickness_m=5e-9,
    )
)
"""

_SOT_AUTO_OSCILLATOR = """
study.spin_torque(
    fm.PrescribedSpinOrbitTorque(
        name="sot_shno",
        target=fm.RegionRef("film"),
        drive=fm.SignedScalarDrive(
            current_density_Apm2=-1.8e11,
            sigma=(0.0, 0.0, 1.0),
        ),
        xi_dl=0.18,
        xi_fl=0.07,
        free_layer_thickness_m=5e-9,
    )
)
"""

_AUTO_OSCILLATOR_BASE = _PREFIX.replace("film.alpha = 0.0", "film.alpha = 0.02")


class NonlinearDispersionStageTests(unittest.TestCase):
    def test_stage_lowers_canonical_nonlinear_dispersion_study_ir(self) -> None:
        loaded = _load(
            _PREFIX
            + "study.stages.add_nonlinear_dispersion("
            + "stage_id='orbit', seed_angle_rad=0.25, frequency_seed_rad_s=2.5e9)"
        )

        stage = loaded.stages[0]
        study_ir = stage.problem.to_ir(include_geometry_assets=False)["study"]
        self.assertEqual(
            study_ir,
            {
                "kind": "nonlinear_dispersion",
                "dynamics": fm.LLG().to_ir(),
                "method": "hbm_s2",
                "regime": "conservative_nnm",
                "seed_angle_rad": 0.25,
                "frequency_seed_rad_s": 2.5e9,
                "harmonics": 8,
                "output_phase_count": 64,
                "llg_residual_rtol": 1e-8,
                "sampling": {"outputs": []},
            },
        )
        self.assertEqual(stage.stage_id, "orbit")

    def test_optional_sampling_and_action_fields_round_trip_through_exported_script(self) -> None:
        loaded = _load(
            _PREFIX
            + "study.save('m', every=2e-12)\n"
            + "study.stages.add_nonlinear_dispersion("
            + "seed_angle_rad=0.4, frequency_seed_rad_s=3e9, "
            + "action_target_j_s=2e-26, harmonics=3, phase_samples=17, "
            + "validation_samples=35, output_phase_count=9, llg_residual_rtol=2e-7)\n"
            + "study.stages.add_run(stage_id='after-orbit', until=1e-12)"
        )
        expected = loaded.stages[0].problem.to_ir(include_geometry_assets=False)["study"]
        following_run_outputs = loaded.stages[1].problem.to_ir(
            include_geometry_assets=False
        )["study"]["sampling"]["outputs"]

        for source in (
            rewrite_loaded_problem_script(loaded)["rendered_source"],
            render_scene_document_as_script(
                build_scene_document_from_builder(export_builder_draft(loaded))
            ),
        ):
            replayed = _load(source)
            actual = replayed.stages[0].problem.to_ir(include_geometry_assets=False)["study"]
            self.assertEqual(actual, expected)
            self.assertEqual(
                replayed.stages[1].problem.to_ir(include_geometry_assets=False)
                ["study"]["sampling"]["outputs"],
                following_run_outputs,
            )
            self.assertEqual(actual["kind"], "nonlinear_dispersion")
            self.assertNotIn("operator", actual)
            self.assertNotIn("equilibrium", actual)

        self.assertEqual(expected["method"], "hbm_s2")
        self.assertEqual(expected["regime"], "conservative_nnm")
        self.assertEqual(expected["action_target_j_s"], 2e-26)
        self.assertEqual(expected["phase_samples"], 17)
        self.assertEqual(expected["validation_samples"], 35)
        self.assertEqual(expected["sampling"]["outputs"], [])

    def test_long_seed_values_survive_draft_and_script_round_trips_exactly(self) -> None:
        seed_angle = 1.1344640137963142
        frequency_seed = 3040343244.0822
        loaded = _load(
            _PREFIX
            + f"study.stages.add_nonlinear_dispersion(seed_angle_rad={seed_angle!r}, "
            + f"frequency_seed_rad_s={frequency_seed!r})"
        )
        draft = export_builder_draft(loaded)
        payload = draft["study_pipeline"]["nodes"][0]["payload"]
        self.assertEqual(payload["seed_angle_rad"], seed_angle)
        self.assertEqual(payload["frequency_seed_rad_s"], frequency_seed)
        self.assertNotIn("action_target_j_s", payload)

        sources = (
            rewrite_loaded_problem_script(loaded)["rendered_source"],
            render_scene_document_as_script(
                build_scene_document_from_builder(draft)
            ),
        )
        for source in sources:
            replayed = _load(source)
            study_ir = replayed.stages[0].problem.to_ir(
                include_geometry_assets=False
            )["study"]
            self.assertEqual(study_ir["seed_angle_rad"], seed_angle)
            self.assertEqual(study_ir["frequency_seed_rad_s"], frequency_seed)
            self.assertNotIn("action_target_j_s", study_ir)

    def test_nonlinear_solver_stage_does_not_require_a_time_stop(self) -> None:
        from fullmag.runtime.cli import _resolve_until_seconds

        loaded = _load(
            _PREFIX
            + "study.stages.add_nonlinear_dispersion("
            + "seed_angle_rad=0.25, frequency_seed_rad_s=2.5e9)"
        )
        self.assertEqual(_resolve_until_seconds(loaded.stages[0].problem.study, None), 0.0)

    def test_forced_frequency_response_lowers_driven_frc_without_2a_seed_fields(self) -> None:
        loaded = _load(
            _PREFIX
            + "study.stages.add_nonlinear_frequency_response("
            + "frequency_start_hz=3.6e9, frequency_stop_hz=4.4e9, "
            + "excitation_field_a_per_m=(1200.0, 0.0, 0.0))"
        )

        study_ir = loaded.stages[0].problem.to_ir(
            include_geometry_assets=False
        )["study"]
        self.assertEqual(study_ir["kind"], "nonlinear_dispersion")
        self.assertEqual(study_ir["method"], "hbm_s2")
        self.assertEqual(study_ir["regime"], "driven_frc")
        self.assertNotIn("seed_angle_rad", study_ir)
        self.assertNotIn("frequency_seed_rad_s", study_ir)
        self.assertEqual(
            study_ir["driven_response"],
            {
                "frequency_start_hz": 3.6e9,
                "frequency_stop_hz": 4.4e9,
                "excitation_field_a_per_m": [1200.0, 0.0, 0.0],
                "excitation_quadrature_field_a_per_m": [0.0, 0.0, 0.0],
                "excitation_phase_rad": 0.0,
                "continuation": {
                    "initial_arc_step": 0.01,
                    "min_arc_step": 1e-5,
                    "max_arc_step": 0.05,
                    "max_steps": 160,
                    "newton_rtol": 1e-10,
                    "max_newton_iterations": 20,
                },
            },
        )
        self.assertEqual(study_ir["harmonics"], 5)
        self.assertEqual(study_ir["output_phase_count"], 64)
        self.assertEqual(study_ir["llg_residual_rtol"], 1e-8)

    def test_forced_frequency_response_round_trips_through_both_script_exports(self) -> None:
        loaded = _load(
            _PREFIX
            + "study.stages.add_nonlinear_frequency_response("
            + "stage_id='frc', method='hbm_s2', frequency_start_hz=4.4e9, "
            + "frequency_stop_hz=3.6e9, excitation_field_a_per_m=(1200.0, 0.0, 0.0), "
            + "excitation_quadrature_field_a_per_m=(0.0, 25.0, 0.0), "
            + "excitation_phase_rad=0.25, "
            + "continuation=fm.PalcContinuationPolicy(initial_arc_step=0.02, "
            + "min_arc_step=1e-4, max_arc_step=0.1, max_steps=45, "
            + "newton_rtol=2e-10, max_newton_iterations=18), "
            + "harmonics=3, phase_samples=17, validation_samples=35, "
            + "output_phase_count=9, llg_residual_rtol=2e-7)"
        )
        expected = loaded.stages[0].problem.to_ir(
            include_geometry_assets=False
        )["study"]
        draft = export_builder_draft(loaded)
        payload = draft["study_pipeline"]["nodes"][0]["payload"]
        self.assertEqual(payload["regime"], "driven_frc")
        self.assertNotIn("seed_angle_rad", payload)
        self.assertNotIn("frequency_seed_rad_s", payload)
        self.assertEqual(
            payload["driven_response"]["excitation_quadrature_field_a_per_m"],
            [0.0, 25.0, 0.0],
        )

        sources = (
            rewrite_loaded_problem_script(loaded)["rendered_source"],
            render_scene_document_as_script(
                build_scene_document_from_builder(draft)
            ),
        )
        for source in sources:
            replayed = _load(source)
            actual = replayed.stages[0].problem.to_ir(
                include_geometry_assets=False
            )["study"]
            self.assertEqual(actual, expected)
            self.assertEqual(actual["regime"], "driven_frc")
            self.assertNotIn("seed_angle_rad", actual)
            self.assertNotIn("frequency_seed_rad_s", actual)

    def test_forced_frequency_response_validation_rejects_bad_windows_fields_and_palc(self) -> None:
        defaults = {
            "frequency_start_hz": 3.6e9,
            "frequency_stop_hz": 4.4e9,
            "excitation_field_a_per_m": (1200.0, 0.0, 0.0),
        }
        for overrides in (
            {"frequency_start_hz": 0.0},
            {"frequency_stop_hz": float("inf")},
            {"frequency_stop_hz": 1e308},
            {"frequency_start_hz": 4.4e9, "frequency_stop_hz": 4.4e9},
            {
                "frequency_start_hz": 3_000_000_000.000_002,
                "frequency_stop_hz": 3_000_000_000.000_002_4,
            },
            {
                "excitation_field_a_per_m": (0.0, 0.0, 0.0),
                "excitation_quadrature_field_a_per_m": (0.0, 0.0, 0.0),
            },
            {"excitation_field_a_per_m": (1.0, float("nan"), 0.0)},
            {"excitation_field_a_per_m": (True, 0.0, 0.0)},
            {"excitation_quadrature_field_a_per_m": (1.0, 2.0)},
            {"excitation_phase_rad": float("nan")},
            {"continuation": {"initial_arc_step": 0.1, "max_arc_step": 0.05}},
            {"continuation": {"future_field": 1}},
        ):
            with self.subTest(overrides=overrides), self.assertRaises((ValueError, TypeError)):
                fm.NonlinearFrequencyResponse(**dict(defaults, **overrides))

        with self.assertRaisesRegex(ValueError, "method='hbm_s2'"):
            _load(
                _PREFIX
                + "study.stages.add_nonlinear_frequency_response("
                + "method='tw_bloch_s2', frequency_start_hz=3.6e9, "
                + "frequency_stop_hz=4.4e9, excitation_field_a_per_m=(1200.0, 0.0, 0.0))"
            )

        with self.assertRaisesRegex(ValueError, "initial_arc_step"):
            fm.PalcContinuationPolicy(initial_arc_step=0.2, max_arc_step=0.1)
        with self.assertRaisesRegex(ValueError, "max_steps"):
            fm.PalcContinuationPolicy(max_steps=10001)
        with self.assertRaisesRegex(ValueError, "max_newton_iterations"):
            fm.PalcContinuationPolicy(max_newton_iterations=201)
        with self.assertRaisesRegex(ValueError, "newton_rtol"):
            fm.PalcContinuationPolicy(newton_rtol=1.0)

    def test_script_exports_reject_mixed_conservative_and_driven_fields(self) -> None:
        driven = (
            "study.stages.add_nonlinear_frequency_response(frequency_start_hz=3.6e9, "
            "frequency_stop_hz=4.4e9, excitation_field_a_per_m=(1200.0, 0.0, 0.0))"
        )
        conservative = (
            "study.stages.add_nonlinear_dispersion("
            "seed_angle_rad=0.25, frequency_seed_rad_s=2.5e9)"
        )
        for stage, invalid in (
            (driven, {"action_target_j_s": 1.0e-26}),
            (driven, {"seed_angle_rad": 0.2}),
            (driven, {"waveguide": _waveguide()}),
            (conservative, {"driven_response": {}}),
        ):
            loaded = _load(_PREFIX + stage)
            draft = export_builder_draft(loaded)
            draft["study_pipeline"]["nodes"][0]["payload"].update(invalid)
            with self.subTest(field=next(iter(invalid)), route="scene"), self.assertRaises(ValueError):
                render_scene_document_as_script(build_scene_document_from_builder(draft))
            with self.subTest(field=next(iter(invalid)), route="rewrite"), self.assertRaises(ValueError):
                rewrite_loaded_problem_script(
                    loaded, overrides={"stages": [dict(invalid, kind="nonlinear_dispersion")]}
                )

    def test_forced_frequency_response_accepts_sine_only_excitation(self) -> None:
        study = fm.NonlinearFrequencyResponse(
            frequency_start_hz=3.6e9,
            frequency_stop_hz=4.4e9,
            excitation_field_a_per_m=(0.0, 0.0, 0.0),
            excitation_quadrature_field_a_per_m=(0.0, 25.0, 0.0),
        )
        response = study.to_ir()["driven_response"]
        self.assertEqual(response["excitation_field_a_per_m"], [0.0, 0.0, 0.0])
        self.assertEqual(
            response["excitation_quadrature_field_a_per_m"], [0.0, 25.0, 0.0]
        )

    def test_forced_nonlinear_solver_stage_does_not_require_a_time_stop(self) -> None:
        from fullmag.runtime.cli import _resolve_until_seconds

        loaded = _load(
            _PREFIX
            + "study.stages.add_nonlinear_frequency_response("
            + "frequency_start_hz=3.6e9, frequency_stop_hz=4.4e9, "
            + "excitation_field_a_per_m=(1200.0, 0.0, 0.0))"
        )
        self.assertEqual(_resolve_until_seconds(loaded.stages[0].problem.study, None), 0.0)

    def test_waveguide_model_selects_tw_bloch_and_keeps_action_units_distinct(self) -> None:
        waveguide = _waveguide()
        typed_waveguide = fm.WaveguideOrbit(**waveguide)
        self.assertEqual(typed_waveguide.to_ir(), waveguide)
        study = fm.NonlinearDispersion(
            seed_angle_rad=1.1344640137963142,
            frequency_seed_rad_s=3040343244.0822,
            waveguide=typed_waveguide,
        )

        payload = study.to_ir()
        self.assertEqual(payload["method"], "tw_bloch_s2")
        self.assertEqual(payload["waveguide"], waveguide)
        self.assertEqual(payload["seed_angle_rad"], 1.1344640137963142)
        self.assertEqual(payload["frequency_seed_rad_s"], 3040343244.0822)
        self.assertNotIn("action_target_j_s", payload)
        self.assertEqual(
            payload["waveguide"]["action_target_j_s_per_m"], 3.25e-18
        )

    def test_waveguide_stage_round_trips_exactly_through_both_script_exports(self) -> None:
        waveguide = _waveguide()
        loaded = _load(
            _PREFIX
            + "study.stages.add_nonlinear_dispersion("
            + "seed_angle_rad=1.1344640137963142, "
            + "frequency_seed_rad_s=3040343244.0822, "
            + f"waveguide=fm.WaveguideOrbit(**{waveguide!r}))"
        )
        expected = loaded.stages[0].problem.to_ir(
            include_geometry_assets=False
        )["study"]
        draft = export_builder_draft(loaded)
        stage_payload = draft["study_pipeline"]["nodes"][0]["payload"]
        self.assertEqual(stage_payload["method"], "tw_bloch_s2")
        self.assertNotIn("until_seconds", stage_payload)
        self.assertEqual(stage_payload["waveguide"], waveguide)
        self.assertNotIn("action_target_j_s", stage_payload)
        mismatched_draft = copy.deepcopy(draft)
        mismatched_draft["study_pipeline"]["nodes"][0]["payload"]["method"] = "hbm_s2"
        with self.assertRaisesRegex(ValueError, "method must match"):
            render_scene_document_as_script(
                build_scene_document_from_builder(mismatched_draft)
            )

        sources = (
            rewrite_loaded_problem_script(loaded)["rendered_source"],
            render_scene_document_as_script(build_scene_document_from_builder(draft)),
        )
        for source in sources:
            replayed = _load(source)
            actual = replayed.stages[0].problem.to_ir(
                include_geometry_assets=False
            )["study"]
            self.assertEqual(actual, expected)
            self.assertEqual(actual["method"], "tw_bloch_s2")
            self.assertNotIn("action_target_j_s", actual)
            self.assertEqual(
                actual["waveguide"]["cross_section_mesh"]["nodes_uv_m"][3][0],
                3.0000000000000004e-9,
            )

    def test_waveguide_validation_rejects_ambiguous_or_malformed_requests(self) -> None:
        valid = dict(seed_angle_rad=0.25, frequency_seed_rad_s=2.5e9)
        waveguide = _waveguide()
        with self.assertRaisesRegex(ValueError, "action_target_j_s"):
            fm.NonlinearDispersion(
                **valid, action_target_j_s=2e-26, waveguide=waveguide
            )

        for malformed in (
            waveguide | {"future_field": True},
            waveguide | {"action_target_j_s_per_m": 0.0},
            waveguide | {"reference_m_xyz": [[0.0, 0.0, 0.0]]},
            waveguide | {"frame": {"origin_m": [0.0, 0.0, 0.0]}},
            waveguide
            | {
                "cross_section_mesh": waveguide["cross_section_mesh"]
                | {"future_field": True}
            },
            waveguide
            | {
                "reference_m_xyz": [
                    [0.0, 0.0, 0.0] if index == 5 else value
                    for index, value in enumerate(waveguide["reference_m_xyz"])
                ]
            },
            waveguide
            | {
                "reference_m_xyz": [
                    [1.0, 0.0, 0.0] if index == 0 else value
                    for index, value in enumerate(waveguide["reference_m_xyz"])
                ]
            },
        ):
            with self.subTest(waveguide=malformed), self.assertRaises((ValueError, TypeError)):
                fm.NonlinearDispersion(**valid, waveguide=malformed)

    def test_waveguide_rejects_ambiguous_frames_regions_and_air_boundaries(self) -> None:
        waveguide = _waveguide()
        frame = waveguide["frame"]
        mesh = waveguide["cross_section_mesh"]
        regions = mesh["regions"]
        bc = waveguide["magnetostatic_bc"]
        for field in (
            {"frame": frame | {"axis_unit": [0.0, 0.0, -1.0]}},
            {"frame": frame | {"e_v": [0.0, 2.0, 0.0]}},
            {"frame": frame | {"e_u": frame["e_v"]}},
            {"k_vector_rad_per_m": [1.0, 0.0, 2.5e6]},
            {"cross_section_mesh": mesh | {"regions": [*regions, regions[0]]}},
            {"magnetostatic_bc": bc | {"boundary_component_ids": []}},
            {"magnetostatic_bc": bc | {"boundary_component_ids": ["boundary-air-outer"] * 2}},
            {"magnetostatic_bc": bc | {"boundary_component_ids": ["boundary-air-hole"]}},
        ):
            with self.subTest(field=next(iter(field))), self.assertRaises(ValueError):
                fm.WaveguideOrbit(**(waveguide | field))

    def test_waveguide_ir_does_not_materialize_a_3d_fem_mesh(self) -> None:
        waveguide = _waveguide()
        loaded = _load(
            _PREFIX
            + "study.stages.add_nonlinear_dispersion("
            + "seed_angle_rad=0.25, frequency_seed_rad_s=2.5e9, "
            + f"waveguide={waveguide!r})"
        )
        stage = loaded.stages[0]
        with patch(
            "fullmag.model.problem.build_geometry_assets_for_request",
            side_effect=AssertionError("waveguide-only IR should not build a 3D mesh"),
        ):
            stage_ir = stage.problem.to_ir(
                requested_backend=fm.BackendTarget.FEM,
                execution_mode=fm.ExecutionMode.STRICT,
                execution_precision=fm.ExecutionPrecision.DOUBLE,
                script_source=loaded.script_source,
                source_root=loaded.source_path.parent,
                include_geometry_assets=True,
            )
            base_ir = loaded.to_ir(
                requested_backend=fm.BackendTarget.FEM,
                execution_mode=fm.ExecutionMode.STRICT,
                execution_precision=fm.ExecutionPrecision.DOUBLE,
                include_geometry_assets=True,
            )
        self.assertIsNone(stage_ir["geometry_assets"])
        self.assertEqual(len(stage_ir["magnets"]), 1)
        self.assertEqual(
            stage_ir["problem_meta"]["runtime_metadata"]["runtime_selection"]["backend"],
            "fem",
        )
        self.assertIsNone(base_ir["geometry_assets"])

    def test_derived_validation_grid_must_fit_the_native_certificate(self) -> None:
        for cls, options in (
            (fm.NonlinearDispersion, dict(seed_angle_rad=0.25, frequency_seed_rad_s=1e9)),
            (fm.NonlinearFrequencyResponse, dict(
                frequency_start_hz=3.0e9, frequency_stop_hz=4.0e9,
                excitation_field_a_per_m=(1.0, 0.0, 0.0),
            )),
        ):
            with self.subTest(model=cls.__name__):
                cls(**options, phase_samples=2**31 - 1)
                with self.assertRaisesRegex(ValueError, "validation_samples"):
                    cls(**options, phase_samples=2**31)
                with self.assertRaisesRegex(ValueError, "validation_samples"):
                    cls(**options, harmonics=2**28, output_phase_count=2**30)

    def test_seed_and_sampling_validation(self) -> None:
        valid = dict(seed_angle_rad=0.2, frequency_seed_rad_s=1e9)
        for angle in (0.0, -0.1, 3.141592653589793, float("nan"), float("inf")):
            with self.subTest(seed_angle_rad=angle), self.assertRaises((ValueError, TypeError)):
                fm.NonlinearDispersion(**(valid | {"seed_angle_rad": angle}))
        for frequency in (0.0, -1.0, float("nan"), float("inf")):
            with self.subTest(frequency_seed_rad_s=frequency), self.assertRaises((ValueError, TypeError)):
                fm.NonlinearDispersion(**(valid | {"frequency_seed_rad_s": frequency}))
        with self.assertRaises((ValueError, TypeError)):
            fm.NonlinearDispersion(**(valid | {"action_target_j_s": 0.0}))
        with self.assertRaisesRegex(ValueError, "output_phase_count"):
            fm.NonlinearDispersion(**(valid | {"output_phase_count": 16}))
        with self.assertRaisesRegex(ValueError, "phase_samples"):
            fm.NonlinearDispersion(**(valid | {"phase_samples": 32}))
        with self.assertRaisesRegex(ValueError, "validation_samples"):
            fm.NonlinearDispersion(**(valid | {"harmonics": 3, "phase_samples": 17, "validation_samples": 34}))
        fm.NonlinearDispersion(**(valid | {"harmonics": 3, "phase_samples": 17, "validation_samples": 35}))
        with self.assertRaisesRegex(ValueError, "validation_samples"):
            fm.NonlinearDispersion(**(valid | {"validation_samples": 130}))
        fm.NonlinearDispersion(**(valid | {"validation_samples": 131}))


class NonlinearAutoOscillatorStageTests(unittest.TestCase):
    def test_single_point_lowers_expected_ir_and_retains_cpp_module(self) -> None:
        loaded = _load(
            _AUTO_OSCILLATOR_BASE
            + _CPP_AUTO_OSCILLATOR
            + "study.stages.add_nonlinear_auto_oscillator("
            + "stage_id='stno', seed_angle_rad=0.25, "
            + "frequency_seed_rad_s=2.5e10, current_density_a_per_m2=1.8e11)"
        )
        stage = loaded.stages[0]
        problem_ir = stage.problem.to_ir(include_geometry_assets=False)
        study_ir = problem_ir["study"]
        self.assertEqual(study_ir["kind"], "nonlinear_dispersion")
        self.assertEqual(study_ir["method"], "hbm_s2")
        self.assertEqual(study_ir["regime"], "auto_oscillator")
        self.assertEqual(study_ir["seed_angle_rad"], 0.25)
        self.assertEqual(study_ir["frequency_seed_rad_s"], 2.5e10)
        self.assertEqual(
            study_ir["auto_oscillator"],
            {
                "current_density_a_per_m2": 1.8e11,
                "power_balance_rtol": 1e-6,
            },
        )
        self.assertNotIn("action_target_j_s", study_ir)
        self.assertNotIn("waveguide", study_ir)
        self.assertNotIn("driven_response", study_ir)
        modules = problem_ir["spin_torque_modules"]
        self.assertEqual(len(modules), 1)
        self.assertEqual(modules[0]["formula_version"], "slonczewski.fullmag.v2")
        self.assertEqual(modules[0]["current_density"], [0.0, 0.0, 1.8e11])
        self.assertEqual(stage.stage_id, "stno")

    def test_auto_oscillator_can_be_a_single_q_zero_floquet_source(self) -> None:
        loaded = _load(
            _AUTO_OSCILLATOR_BASE
            + _CPP_AUTO_OSCILLATOR
            + "study.stages.add_nonlinear_auto_oscillator("
            + "stage_id='stno', seed_angle_rad=0.25, "
            + "frequency_seed_rad_s=2.5e10, "
            + "current_density_a_per_m2=1.8e11, harmonics=3)\n"
            + "study.stages.add_floquet_stability("
            + "orbit_stage_id='stno', hill_harmonics=3, num_exponents=8)"
        )
        floquet = loaded.stages[1].problem.study
        self.assertEqual(floquet.orbit_method, "hbm_s2")
        self.assertEqual(floquet.modulation_q_grid, ((0.0, 0.0, 0.0),))
        self.assertEqual(floquet.hill_harmonics, 3)
        self.assertEqual(floquet.num_exponents, 8)

    def test_cpp_palc_fields_round_trip_through_both_script_exports(self) -> None:
        loaded = _load(
            _AUTO_OSCILLATOR_BASE
            + _CPP_AUTO_OSCILLATOR
            + "study.stages.add_nonlinear_auto_oscillator("
            + "stage_id='stno', seed_angle_rad=0.25, "
            + "frequency_seed_rad_s=2.5e10, current_density_a_per_m2=1.8e11, "
            + "power_balance_rtol=2e-8, second_current_density_a_per_m2=2.2e11, "
            + "second_seed_angle_rad=0.4, second_frequency_seed_rad_s=2.8e10, "
            + "continuation=fm.PalcContinuationPolicy(max_steps=7, "
            + "initial_arc_step=0.02, min_arc_step=1e-5, max_arc_step=0.08), "
            + "harmonics=3, phase_samples=17, validation_samples=35, "
            + "output_phase_count=9, llg_residual_rtol=2e-7)"
        )
        expected = loaded.stages[0].problem.to_ir(
            include_geometry_assets=False
        )["study"]
        self.assertEqual(
            expected["auto_oscillator"],
            {
                "current_density_a_per_m2": 1.8e11,
                "power_balance_rtol": 2e-8,
                "second_current_density_a_per_m2": 2.2e11,
                "second_seed_angle_rad": 0.4,
                "second_frequency_seed_rad_s": 2.8e10,
                "continuation": {
                    "initial_arc_step": 0.02,
                    "min_arc_step": 1e-5,
                    "max_arc_step": 0.08,
                    "max_steps": 7,
                    "newton_rtol": 1e-10,
                    "max_newton_iterations": 20,
                },
            },
        )
        self.assertEqual(expected["regime"], "auto_oscillator")
        self.assertEqual(expected["phase_samples"], 17)
        self.assertEqual(expected["validation_samples"], 35)
        self.assertNotIn("driven_response", expected)
        self.assertNotIn("action_target_j_s", expected)

        draft = export_builder_draft(loaded)
        payload = draft["study_pipeline"]["nodes"][0]["payload"]
        self.assertEqual(payload["regime"], "auto_oscillator")
        self.assertEqual(payload["auto_oscillator"], expected["auto_oscillator"])
        self.assertEqual(payload["seed_angle_rad"], 0.25)
        self.assertEqual(payload["frequency_seed_rad_s"], 2.5e10)
        sources = (
            rewrite_loaded_problem_script(loaded)["rendered_source"],
            render_scene_document_as_script(
                build_scene_document_from_builder(draft)
            ),
        )
        expected_modules = loaded.stages[0].problem.to_ir(
            include_geometry_assets=False
        )["spin_torque_modules"]
        for source in sources:
            replayed = _load(source)
            actual_problem = replayed.stages[0].problem.to_ir(
                include_geometry_assets=False
            )
            self.assertEqual(actual_problem["study"], expected)
            self.assertEqual(actual_problem["spin_torque_modules"], expected_modules)

    def test_cpp_torque_and_stage_keep_the_same_signed_current_after_export(self) -> None:
        # The first current of the CPP fold example exceeds twelve significant
        # digits. Rounding just the torque would invalidate the stage anchor.
        current = -10223593474.790697
        loaded = _load(
            _AUTO_OSCILLATOR_BASE
            + f"""
study.spin_torque(fm.SlonczewskiSTT(
    id="cpp", target=fm.RegionRef("film"), stack_normal=(0.0, 0.0, 1.0),
    current_density=(0.0, 0.0, {current!r}), spin_polarization=(0.0, 0.0, -1.0),
    degree=0.412345678901234, lambda_asymmetry=1.987654321098765,
    epsilon_prime=0.012345678901234, free_layer_thickness_m=5.00000000001234e-9,
))
study.stages.add_nonlinear_auto_oscillator(
    seed_angle_rad=0.3, frequency_seed_rad_s=2.1e10,
    current_density_a_per_m2={current!r},
)
"""
        )
        expected = loaded.stages[0].problem.to_ir(include_geometry_assets=False)
        for source in (
            rewrite_loaded_problem_script(loaded)["rendered_source"],
            render_scene_document_as_script(
                build_scene_document_from_builder(export_builder_draft(loaded))
            ),
        ):
            actual = _load(source).stages[0].problem.to_ir(include_geometry_assets=False)
            self.assertEqual(actual["study"]["auto_oscillator"]["current_density_a_per_m2"], current)
            self.assertEqual(actual["spin_torque_modules"][0]["current_density"][2], current)
            self.assertEqual(actual["spin_torque_modules"], expected["spin_torque_modules"])

    def test_signed_scalar_sot_survives_as_signed_dc_current(self) -> None:
        loaded = _load(
            _AUTO_OSCILLATOR_BASE
            + _SOT_AUTO_OSCILLATOR
            + "study.stages.add_nonlinear_auto_oscillator("
            + "seed_angle_rad=0.3, frequency_seed_rad_s=2.1e10, "
            + "current_density_a_per_m2=-1.8e11)"
        )
        problem_ir = loaded.stages[0].problem.to_ir(include_geometry_assets=False)
        self.assertEqual(
            problem_ir["study"]["auto_oscillator"]["current_density_a_per_m2"],
            -1.8e11,
        )
        module = problem_ir["spin_torque_modules"][0]
        self.assertEqual(module["formula_version"], "prescribed_sot.fullmag.v1")
        self.assertEqual(module["drive"]["kind"], "signed_scalar")
        self.assertEqual(module["drive"]["current_density_Apm2"], -1.8e11)
        self.assertNotIn("envelope", module["drive"])

        expected_study = problem_ir["study"]
        draft = export_builder_draft(loaded)
        sources = (
            rewrite_loaded_problem_script(loaded)["rendered_source"],
            render_scene_document_as_script(
                build_scene_document_from_builder(draft)
            ),
        )
        for source in sources:
            replayed = _load(source)
            replayed_ir = replayed.stages[0].problem.to_ir(
                include_geometry_assets=False
            )
            self.assertEqual(replayed_ir["study"], expected_study)
            self.assertEqual(replayed_ir["spin_torque_modules"], [module])

    def test_script_exports_reject_unknown_or_mixed_auto_oscillator_fields(self) -> None:
        loaded = _load(
            _AUTO_OSCILLATOR_BASE
            + _CPP_AUTO_OSCILLATOR
            + "study.stages.add_nonlinear_auto_oscillator("
            + "seed_angle_rad=0.25, frequency_seed_rad_s=2.5e10, "
            + "current_density_a_per_m2=1.8e11)"
        )
        invalid_overrides = (
            {"action_target_j_s": 1e-26},
            {"driven_response": {}},
            {"waveguide": {}},
            {"auto_oscillator": {"current_density_a_per_m2": 1.8e11,
                                  "power_balance_rtol": 1e-6,
                                  "unknown": 1}},
        )
        for invalid in invalid_overrides:
            with self.subTest(field=next(iter(invalid))):
                draft = export_builder_draft(loaded)
                draft["study_pipeline"]["nodes"][0]["payload"].update(invalid)
                with self.assertRaises(ValueError):
                    render_scene_document_as_script(
                        build_scene_document_from_builder(draft)
                    )
                with self.assertRaises(ValueError):
                    rewrite_loaded_problem_script(
                        loaded,
                        overrides={
                            "stages": [dict(invalid, kind="nonlinear_dispersion")]
                        },
                    )

    def test_point_and_two_anchor_validation_is_strict(self) -> None:
        model = fm.NonlinearAutoOscillator(
            seed_angle_rad=0.25,
            frequency_seed_rad_s=2.5e10,
            current_density_a_per_m2=-1.8e11,
        )
        self.assertNotIn(
            "second_current_density_a_per_m2", model.to_ir()["auto_oscillator"]
        )

        two_anchor = fm.NonlinearAutoOscillator(
            seed_angle_rad=0.25,
            frequency_seed_rad_s=2.5e10,
            current_density_a_per_m2=-1.8e11,
            second_current_density_a_per_m2=-2.2e11,
            second_seed_angle_rad=0.4,
            second_frequency_seed_rad_s=2.8e10,
            continuation=fm.PalcContinuationPolicy(max_steps=7),
        )
        self.assertEqual(
            two_anchor.to_ir()["auto_oscillator"]["continuation"]["max_steps"], 7
        )

        invalid_kwargs = (
            {"current_density_a_per_m2": 0.0},
            {"current_density_a_per_m2": True},
            {"current_density_a_per_m2": float("nan")},
            {"seed_angle_rad": 0.0},
            {"seed_angle_rad": 3.141592653589793},
            {"frequency_seed_rad_s": 0.0},
            {"power_balance_rtol": 0.0},
            {"power_balance_rtol": 1.0},
            {"power_balance_rtol": float("nan")},
            {"second_current_density_a_per_m2": -2.2e11},
            {"second_seed_angle_rad": 0.4},
            {"second_frequency_seed_rad_s": 2.8e10},
            {"continuation": fm.PalcContinuationPolicy()},
            {"harmonics": True},
            {"phase_samples": 17.5},
            {"output_phase_count": True},
            {
                "second_current_density_a_per_m2": -2.2e11,
                "second_seed_angle_rad": 0.4,
                "second_frequency_seed_rad_s": 2.8e10,
                "continuation": {"max_steps": 7, "unknown": 1},
            },
            {
                "second_current_density_a_per_m2": 0.0,
                "second_seed_angle_rad": 0.4,
                "second_frequency_seed_rad_s": 2.8e10,
                "continuation": fm.PalcContinuationPolicy(),
            },
            {
                "second_current_density_a_per_m2": 1.8e11,
                "second_seed_angle_rad": 0.4,
                "second_frequency_seed_rad_s": 2.8e10,
                "continuation": fm.PalcContinuationPolicy(),
            },
            {
                "second_current_density_a_per_m2": -1.8e11,
                "second_seed_angle_rad": 0.4,
                "second_frequency_seed_rad_s": 2.8e10,
                "continuation": fm.PalcContinuationPolicy(),
            },
            {
                "second_current_density_a_per_m2": -2.2e11,
                "second_seed_angle_rad": 0.0,
                "second_frequency_seed_rad_s": 2.8e10,
                "continuation": fm.PalcContinuationPolicy(),
            },
            {
                "second_current_density_a_per_m2": -2.2e11,
                "second_seed_angle_rad": 0.4,
                "second_frequency_seed_rad_s": 0.0,
                "continuation": fm.PalcContinuationPolicy(),
            },
        )
        for overrides in invalid_kwargs:
            kwargs = {
                "seed_angle_rad": 0.25,
                "frequency_seed_rad_s": 2.5e10,
                "current_density_a_per_m2": -1.8e11,
            }
            kwargs.update(overrides)
            with self.subTest(overrides=overrides), self.assertRaises((ValueError, TypeError)):
                fm.NonlinearAutoOscillator(**kwargs)


if __name__ == "__main__":
    unittest.main()
