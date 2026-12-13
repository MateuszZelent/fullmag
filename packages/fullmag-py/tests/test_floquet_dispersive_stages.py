from __future__ import annotations

import copy
import json
import textwrap
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import fullmag as fm
from fullmag.runtime.scene_document import build_scene_document_from_builder
from fullmag.runtime.scene_document_ir import scene_document_to_execution_config
from fullmag.runtime.script_builder import (
    export_builder_draft,
    render_scene_document_as_script,
    rewrite_loaded_problem_script,
)
from fullmag.model.study import DispersiveNep, FloquetStability


_WAVEGUIDE_MESH_PATH = (
    Path(__file__).resolve().parents[3]
    / "crates/fullmag-ir/tests/fixtures/waveguide_cross_section_mesh.v1.json"
)
_WAVEGUIDE_MESH = json.loads(_WAVEGUIDE_MESH_PATH.read_text(encoding="utf-8"))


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


def _load(script: str):
    with TemporaryDirectory() as tmp_dir:
        path = Path(tmp_dir) / "spectral_stages.py"
        path.write_text(textwrap.dedent(script), encoding="utf-8")
        return fm.load_problem_from_script(path, lightweight_assets=True)


_MAGNETIC_PREFIX = """
import fullmag as fm
study = fm.study("spectral-stage-roundtrip")
study.engine("fem")
film = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="film", object_id="film-id")
film.Ms = 800e3
film.Aex = 13e-12
film.alpha = 0.01
film.m = fm.texture.uniform(0, 0, 1)
"""


_AUTO_OSCILLATOR_CPP = """
study.spin_torque(
    fm.SlonczewskiSTT(
        id="stt_nc",
        target=fm.RegionRef("film"),
        stack_normal=(0.0, 0.0, 1.0),
        current_density=(0.0, 0.0, 1.8e11),
        spin_polarization=(0.0, 0.0, 1.0),
        degree=0.55,
        lambda_asymmetry=1.2,
        free_layer_thickness_m=5e-9,
    )
)
"""


_MAGNETOELASTIC_PREFIX = _MAGNETIC_PREFIX + """
film.elasticity = fm.Elasticity(
    symmetry="cubic", rho=7800.0, C11=200e9, C12=120e9, C44=80e9
)
film.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=1.1e6, B2=-2.2e6)
film.mechanical_bc.clamped(faces=("z-",))
"""


def _compiled_pipeline(loaded):
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    return scene, scene_document_to_execution_config(
        scene,
        requested_backend="fem",
        requested_device="cpu",
        requested_precision="double",
        requested_mode="strict",
    )


class FloquetStabilityStageTests(unittest.TestCase):
    def test_spectral_stages_have_public_models_and_no_time_stop(self) -> None:
        from fullmag.runtime.cli import _resolve_until_seconds

        self.assertIs(fm.FloquetStability, FloquetStability)
        self.assertIs(fm.DispersiveNep, DispersiveNep)
        for study in (FloquetStability("orbit"), DispersiveNep(1e9, 8e9)):
            self.assertEqual(_resolve_until_seconds(study, None), 0.0)

    def test_waveguide_floquet_uses_only_the_authored_section_and_keeps_edits(self) -> None:
        loaded = _load(
            _MAGNETIC_PREFIX
            + "film.alpha = 0.0\n"
            + "study.stages.add_nonlinear_dispersion(stage_id='orbit', "
            + "seed_angle_rad=0.25, frequency_seed_rad_s=2.5e9, harmonics=3, "
            + f"waveguide={_waveguide()!r})\n"
            + "study.stages.add_floquet_stability(orbit_stage_id='orbit', hill_harmonics=3)"
        )
        with patch(
            "fullmag.model.problem.build_geometry_assets_for_request",
            side_effect=AssertionError("TW Floquet must not request a 3D mesh"),
        ):
            base = loaded.to_ir(
                requested_backend=fm.BackendTarget.FEM,
                execution_mode=fm.ExecutionMode.STRICT,
                execution_precision=fm.ExecutionPrecision.DOUBLE,
            )
            self.assertIsNone(base["geometry_assets"])
            self.assertIsNone(loaded.stages[1].problem.to_ir()["geometry_assets"])

        override = {
            "kind": "floquet_stability",
            "hill_harmonics": 8,
            "modulation_q_grid": [[0.0, 0.0, -1.0e6]],
        }
        source = rewrite_loaded_problem_script(
            loaded, overrides={"stages": [{}, override]}
        )["rendered_source"]
        replay = _load(source).stages[1].problem.study.to_ir()
        for key, value in override.items():
            self.assertEqual(replay[key], value)

    def test_hill_order_defaults_to_a_resolvable_band_and_rejects_bad_sources(self) -> None:
        def load_band(orbit: str, hill: str = ""):
            return _load(
                _MAGNETIC_PREFIX
                + "film.alpha = 0.0\n"
                + "study.stages.add_nonlinear_dispersion(stage_id='orbit', "
                + f"seed_angle_rad=0.25, frequency_seed_rad_s=2.5e9{orbit})\n"
                + f"study.stages.add_floquet_stability(orbit_stage_id='orbit'{hill})"
            )

        for source, expected in (
            ("", 8),
            (", harmonics=2", 5),
            (", harmonics=1, output_phase_count=3", 1),
            (", harmonics=2, output_phase_count=128", 5),
        ):
            with self.subTest(source=source):
                loaded = load_band(source)
                self.assertEqual(loaded.stages[1].problem.study.hill_harmonics, expected)
                rendered = rewrite_loaded_problem_script(loaded)["rendered_source"]
                self.assertEqual(_load(rendered).stages[1].problem.study.hill_harmonics, expected)

        for source, hill, message in (
            ("", ", hill_harmonics=7", "cover.*harmonics"),
            ("", ", modulation_q_grid=[(0,0,0), (0,0,0)]", "single Q=0"),
            (", harmonics=3, output_phase_count=8", ", hill_harmonics=4", "output_phase_count"),
            (", output_phase_count=129", "", "output_phase_count"),
        ):
            with self.subTest(source=source, hill=hill), self.assertRaisesRegex(ValueError, message):
                load_band(source, hill)

    def test_rotated_waveguide_checks_the_global_modulation_direction(self) -> None:
        section = _waveguide()
        diagonal = 0.5**0.5
        section["frame"].update(
            e_u=[0.0, 0.0, 1.0],
            e_v=[diagonal, -diagonal, 0.0],
            axis_unit=[diagonal, diagonal, 0.0],
        )
        section["k_vector_rad_per_m"] = [1e6, 1e6, 0.0]
        script = (
            _MAGNETIC_PREFIX
            + "film.alpha = 0.0\n"
            + "study.stages.add_nonlinear_dispersion(stage_id='orbit', "
            + "seed_angle_rad=0.25, frequency_seed_rad_s=2.5e9, "
            + f"waveguide={section!r})\n"
            + "study.stages.add_floquet_stability(orbit_stage_id='orbit', modulation_q_grid="
        )
        _load(script + "[(1e6, 1e6, 0), (-1e6, -1e6, 0)])")
        with self.assertRaisesRegex(ValueError, "must be axial"):
            _load(script + "[(1e6, -1e6, 0)])")

    def test_source_method_is_part_of_floquet_identity(self) -> None:
        self.assertNotEqual(
            FloquetStability("orbit", orbit_method="hbm_s2"),
            FloquetStability("orbit", orbit_method="tw_bloch_s2"),
        )
    def test_ir_config_and_both_script_exports_preserve_the_orbit_reference(self) -> None:
        loaded = _load(
            _MAGNETIC_PREFIX
            + "film.alpha = 0.0\n"
            + "study.stages.add_nonlinear_dispersion("
            + "stage_id='orbit-2a', seed_angle_rad=0.25, frequency_seed_rad_s=2.5e9, harmonics=7, "
            + f"waveguide={_waveguide()!r})\n"
            + "study.stages.add_floquet_stability("
            + "stage_id='floquet', orbit_stage_id='orbit-2a', arc_step_selector=[1, 3], "
            + "modulation_q_grid=[(0.0, 0.0, 0.0), (0.0, 0.0, -1e7)], "
            + "hill_harmonics=7, num_exponents=20, goldstone_multiplier_tol=2e-6)"
        )
        expected = loaded.stages[1].problem.to_ir(include_geometry_assets=False)["study"]
        self.assertEqual(
            expected,
            {
                "kind": "floquet_stability",
                "dynamics": fm.LLG().to_ir(),
                "orbit_stage_id": "orbit-2a",
                "orbit_method": "tw_bloch_s2",
                "arc_step_selector": [1, 3],
                "modulation_q_grid": [[0.0, 0.0, 0.0], [0.0, 0.0, -1e7]],
                "hill_harmonics": 7,
                "num_exponents": 20,
                "goldstone_multiplier_tol": 2e-6,
                "sampling": {"outputs": []},
            },
        )
        self.assertEqual([stage.stage_id for stage in loaded.stages], ["orbit-2a", "floquet"])

        scene, config = _compiled_pipeline(loaded)
        nodes = config["study_pipeline"]["nodes"]
        self.assertEqual([node["id"] for node in nodes], ["orbit-2a", "floquet"])
        self.assertEqual(nodes[1]["payload"]["orbit_stage_id"], "orbit-2a")
        self.assertEqual(nodes[1]["payload"]["orbit_method"], "tw_bloch_s2")
        self.assertEqual(nodes[1]["payload"]["arc_step_selector"], [1, 3])
        self.assertEqual(
            nodes[1]["payload"]["modulation_q_grid"],
            [[0.0, 0.0, 0.0], [0.0, 0.0, -1e7]],
        )

        for source in (
            rewrite_loaded_problem_script(loaded)["rendered_source"],
            render_scene_document_as_script(scene),
        ):
            replayed = _load(source)
            self.assertEqual(
                replayed.stages[1].problem.to_ir(include_geometry_assets=False)["study"],
                expected,
            )
            self.assertEqual(replayed.stages[1].stage_id, "floquet")

    def test_orbit_reference_must_name_a_prior_2a_or_2b_stage(self) -> None:
        with self.assertRaisesRegex(ValueError, "previously authored stage"):
            _load(
                _MAGNETIC_PREFIX
                + "study.stages.add_floquet_stability(orbit_stage_id='missing')"
            )
        with self.assertRaisesRegex(ValueError, "Tier 2A, 2B, or 2C"):
            _load(
                _MAGNETIC_PREFIX
                + "study.stages.add_relax(stage_id='not-an-orbit', dt=1e-13)\n"
                + "study.stages.add_floquet_stability(orbit_stage_id='not-an-orbit')"
            )

        loaded = _load(
            _MAGNETIC_PREFIX
            + "study.stages.add_nonlinear_frequency_response("
            + "stage_id='orbit-2b', frequency_start_hz=1e9, frequency_stop_hz=2e9, "
            + "excitation_field_a_per_m=(1.0, 0.0, 0.0))\n"
            + "study.stages.add_floquet_stability(orbit_stage_id='orbit-2b')"
        )
        self.assertEqual(loaded.stages[1].problem.study.orbit_stage_id, "orbit-2b")
        self.assertNotIn(
            "orbit_method",
            loaded.stages[1].problem.to_ir(include_geometry_assets=False)["study"],
        )

    def test_auto_oscillator_floquet_round_trips_supported_arc_selectors(self) -> None:
        source = (
            _MAGNETIC_PREFIX
            + _AUTO_OSCILLATOR_CPP
            + "study.stages.add_nonlinear_auto_oscillator("
            + "stage_id='orbit-2c', seed_angle_rad=0.25, "
            + "frequency_seed_rad_s=2.5e9, current_density_a_per_m2=1.8e11, "
            + "second_current_density_a_per_m2=2.2e11, second_seed_angle_rad=0.4, "
            + "second_frequency_seed_rad_s=2.8e9, "
            + "continuation=fm.PalcContinuationPolicy(max_steps=7), "
            + "harmonics=3)\n"
        )
        for selector in ("all", "last", [0, 8]):
            with self.subTest(selector=selector):
                loaded = _load(
                    source
                    + "study.stages.add_floquet_stability("
                    + "stage_id='floquet', orbit_stage_id='orbit-2c', "
                    + f"arc_step_selector={selector!r}, "
                    + "modulation_q_grid=[(0.0, 0.0, 0.0)], "
                    + "hill_harmonics=3, num_exponents=8)"
                )
                orbit_ir = loaded.stages[0].problem.to_ir(
                    include_geometry_assets=False
                )
                self.assertEqual(
                    orbit_ir["study"]["auto_oscillator"]["continuation"]["max_steps"],
                    7,
                )
                expected = loaded.stages[1].problem.to_ir(
                    include_geometry_assets=False
                )["study"]
                self.assertEqual(expected["orbit_stage_id"], "orbit-2c")
                self.assertEqual(expected["arc_step_selector"], selector)
                self.assertEqual(expected["modulation_q_grid"], [[0.0, 0.0, 0.0]])
                self.assertEqual(expected["hill_harmonics"], 3)
                self.assertEqual(expected["num_exponents"], 8)

                scene, config = _compiled_pipeline(loaded)
                nodes = config["study_pipeline"]["nodes"]
                self.assertEqual([node["id"] for node in nodes], ["orbit-2c", "floquet"])
                self.assertEqual(nodes[1]["payload"]["arc_step_selector"], selector)
                self.assertEqual(nodes[1]["payload"]["modulation_q_grid"], [[0.0, 0.0, 0.0]])
                for script in (
                    rewrite_loaded_problem_script(loaded)["rendered_source"],
                    render_scene_document_as_script(scene),
                ):
                    replayed = _load(script)
                    replayed_floquet = replayed.stages[1].problem.to_ir(
                        include_geometry_assets=False
                    )["study"]
                    self.assertEqual(replayed_floquet, expected)
                    self.assertEqual(
                        replayed.stages[0].problem.to_ir(include_geometry_assets=False)[
                            "study"
                        ]["auto_oscillator"]["continuation"]["max_steps"],
                        7,
                    )

        # Two anchors followed by seven correctors have indices 0 through 8.
        with self.assertRaisesRegex(ValueError, "outside the source point range 0..9"):
            _load(
                source
                + "study.stages.add_floquet_stability(orbit_stage_id='orbit-2c', "
                + "arc_step_selector=[0, 9], hill_harmonics=3)"
            )

    def test_auto_oscillator_floquet_requires_single_q_zero_and_sufficient_hill_order(self) -> None:
        source = (
            _MAGNETIC_PREFIX
            + _AUTO_OSCILLATOR_CPP
            + "study.stages.add_nonlinear_auto_oscillator("
            + "stage_id='orbit-2c', seed_angle_rad=0.25, "
            + "frequency_seed_rad_s=2.5e9, current_density_a_per_m2=1.8e11, "
            + "harmonics=3)\n"
        )
        with self.assertRaisesRegex(ValueError, "outside the source point range 0..1"):
            _load(
                source
                + "study.stages.add_floquet_stability(orbit_stage_id='orbit-2c', "
                + "arc_step_selector=[1], hill_harmonics=3)"
            )
        for q_grid in (
            "[(1.0, 0.0, 0.0)]",
            "[(0.0, 0.0, 0.0), (0.0, 0.0, 0.0)]",
        ):
            with self.subTest(q_grid=q_grid), self.assertRaisesRegex(
                ValueError, "auto-oscillator Floquet requires exactly one Q=0 sector"
            ):
                _load(
                    source
                    + "study.stages.add_floquet_stability(orbit_stage_id='orbit-2c', "
                    + f"modulation_q_grid={q_grid}, hill_harmonics=3)"
                )
        with self.assertRaisesRegex(ValueError, "hill_harmonics must cover the source orbit harmonics"):
            _load(
                source
                + "study.stages.add_floquet_stability(orbit_stage_id='orbit-2c', "
                + "hill_harmonics=2)"
            )

    def test_floquet_q_grid_distinguishes_signed_and_close_sectors_only(self) -> None:
        q = (1.0, 0.0, 0.0)
        opposite = (-1.0, 0.0, 0.0)
        nearby = (1.0000000000000002, 0.0, 0.0)
        for method in ("hbm_s2", "tw_bloch_s2"):
            with self.subTest(method=method):
                distinct = FloquetStability(
                    "orbit", orbit_method=method, modulation_q_grid=[q, opposite, nearby]
                )
                self.assertEqual(distinct.modulation_q_grid, (q, opposite, nearby))
                with self.assertRaisesRegex(ValueError, "distinct"):
                    FloquetStability(
                        "orbit", orbit_method=method, modulation_q_grid=[q, opposite, (1, -0.0, 0)]
                    )

        with self.assertRaisesRegex(ValueError, "distinct"):
            _load(
                _MAGNETIC_PREFIX
                + "study.pbc(x=True)\n"
                + "study.stages.add_nonlinear_frequency_response("
                + "stage_id='frc', frequency_start_hz=1e9, frequency_stop_hz=2e9, "
                + "excitation_field_a_per_m=(0.0, 100.0, 0.0))\n"
                + "study.stages.add_floquet_stability(orbit_stage_id='frc', "
                + "modulation_q_grid=[(1e7,0,0), (-1e7,0,0), (1e7,0,-0.0)])"
            )

    def test_periodic_driven_2b_signed_q_is_pinned_and_round_trips(self) -> None:
        loaded = _load(
            _MAGNETIC_PREFIX
            + "study.pbc(x=True)\n"
            + "study.stages.add_nonlinear_frequency_response("
            + "stage_id='orbit-2b', frequency_start_hz=1e9, frequency_stop_hz=2e9, "
            + "excitation_field_a_per_m=(0.0, 100.0, 0.0), "
            + "excitation_quadrature_field_a_per_m=(0.0, 0.0, 100.0))\n"
            + "study.stages.add_floquet_stability("
            + "stage_id='floquet', orbit_stage_id='orbit-2b', "
            + "modulation_q_grid=[(1e7, 0.0, 0.0), (-1e7, 0.0, 0.0)])"
        )
        expected = loaded.stages[1].problem.to_ir(include_geometry_assets=False)["study"]
        self.assertEqual(expected["orbit_method"], "hbm_s2")
        self.assertEqual(
            expected["modulation_q_grid"],
            [[1e7, 0.0, 0.0], [-1e7, 0.0, 0.0]],
        )

        scene, config = _compiled_pipeline(loaded)
        payload = config["study_pipeline"]["nodes"][1]["payload"]
        self.assertEqual(payload["orbit_method"], "hbm_s2")
        self.assertEqual(payload["modulation_q_grid"], expected["modulation_q_grid"])

        for source in (
            rewrite_loaded_problem_script(loaded)["rendered_source"],
            render_scene_document_as_script(scene),
        ):
            replayed = _load(source)
            self.assertEqual(
                replayed.stages[1].problem.to_ir(include_geometry_assets=False)["study"],
                expected,
            )

    def test_nonzero_q_requires_tw_or_forced_hbm_and_axial_nonzero_carrier(self) -> None:
        with self.assertRaisesRegex(ValueError, "nonzero modulation_q_grid.*tw_bloch_s2.*driven hbm_s2"):
            _load(
                _MAGNETIC_PREFIX
                + "study.stages.add_nonlinear_dispersion("
                + "stage_id='orbit', seed_angle_rad=0.25, frequency_seed_rad_s=2.5e9)\n"
                + "study.stages.add_floquet_stability(orbit_stage_id='orbit', "
                + "modulation_q_grid=[(0.0, 0.0, 1.0)])"
            )
        with self.assertRaisesRegex(ValueError, "must be axial"):
            _load(
                _MAGNETIC_PREFIX
                + "film.alpha = 0.0\n"
                + "study.stages.add_nonlinear_dispersion("
                + "stage_id='orbit', seed_angle_rad=0.25, frequency_seed_rad_s=2.5e9, "
                + f"waveguide={_waveguide()!r})\n"
                + "study.stages.add_floquet_stability(orbit_stage_id='orbit', "
                + "modulation_q_grid=[(1.0, 0.0, 0.0)])"
            )
        zero_carrier = _waveguide()
        zero_carrier["k_vector_rad_per_m"] = [0.0, 0.0, 0.0]
        with self.assertRaisesRegex(ValueError, "nonzero carrier wave number k0"):
            _load(
                _MAGNETIC_PREFIX
                + "film.alpha = 0.0\n"
                + "study.stages.add_nonlinear_dispersion("
                + "stage_id='orbit', seed_angle_rad=0.25, frequency_seed_rad_s=2.5e9, "
                + f"waveguide={zero_carrier!r})\n"
                + "study.stages.add_floquet_stability(orbit_stage_id='orbit')"
            )

    def test_selector_grid_and_spectral_bounds_are_validated(self) -> None:
        legacy = FloquetStability("orbit", fm.LLG())
        self.assertEqual(legacy.dynamics, fm.LLG())
        self.assertNotIn("orbit_method", legacy.to_ir())
        for selector in ([], [1, 1], [2, 1], [-1], [2**64]):
            with self.subTest(selector=selector), self.assertRaises((ValueError, TypeError)):
                FloquetStability(orbit_stage_id="orbit", arc_step_selector=selector)
        for q_grid in ([], [(0.0, 1.0)], [(0.0, float("nan"), 0.0)]):
            with self.subTest(q_grid=q_grid), self.assertRaises((ValueError, TypeError)):
                FloquetStability(orbit_stage_id="orbit", modulation_q_grid=q_grid)
        with self.assertRaisesRegex(ValueError, "nonzero modulation_q_grid.*hbm_s2.*tw_bloch_s2"):
            FloquetStability(
                orbit_stage_id="orbit", modulation_q_grid=[(0.0, 0.0, -1.0)]
            )
        explicit_hbm = FloquetStability(
            orbit_stage_id="orbit",
            orbit_method="hbm_s2",
            modulation_q_grid=[(0.0, 0.0, -1.0)],
        )
        self.assertEqual(explicit_hbm.to_ir()["orbit_method"], "hbm_s2")
        for overrides in (
            {"hill_harmonics": 0},
            {"hill_harmonics": 32},
            {"num_exponents": 257},
            {"goldstone_multiplier_tol": 0.0},
            {"goldstone_multiplier_tol": 1.01e-2},
        ):
            with self.subTest(overrides=overrides), self.assertRaises((ValueError, TypeError)):
                FloquetStability(orbit_stage_id="orbit", **overrides)


class DispersiveNepStageTests(unittest.TestCase):
    def test_nep_rewrite_keeps_frequency_and_wavevector_edits(self) -> None:
        loaded = _load(
            _MAGNETOELASTIC_PREFIX
            + "study.stages.add_relax(mechanics='quasistatic', dt=1e-13)\n"
            + "study.stages.add_dispersive_nep(frequency_min_hz=1e9, frequency_max_hz=8e9)"
        )
        override = {
            "kind": "dispersive_nep",
            "frequency_min_hz": 2e9,
            "k_vector": [0.0, 3.8e6, 0.0],
        }
        source = rewrite_loaded_problem_script(
            loaded, overrides={"stages": [{}, override]}
        )["rendered_source"]
        replay = _load(source).stages[1].problem.study.to_ir()
        for key, value in override.items():
            self.assertEqual(replay[key], value)

    def test_nep_requires_one_unambiguous_mechanical_equilibrium_source(self) -> None:
        with self.assertRaisesRegex(ValueError, "u0_sha256 is required"):
            _load(
                _MAGNETOELASTIC_PREFIX
                + "study.stages.add_dispersive_nep(equilibrium_source='provided', "
                + "frequency_min_hz=1e9, frequency_max_hz=8e9)"
            )
        with self.assertRaisesRegex(ValueError, "only valid.*provided"):
            _load(
                _MAGNETOELASTIC_PREFIX
                + "study.stages.add_relax(mechanics='quasistatic', dt=1e-13)\n"
                + "study.stages.add_dispersive_nep(frequency_min_hz=1e9, frequency_max_hz=8e9, "
                + "equilibrium_source='relax', equilibrium_mechanics="
                + "fm.EquilibriumMechanicalState(u0_tensor_id='frozen', "
                + "elastic_residual_norm=1e-12, u0_sha256='a'*64))"
            )

    def test_nep_rejects_window_that_collapses_in_radians_per_second(self) -> None:
        with self.assertRaisesRegex(ValueError, "rad/s"):
            DispersiveNep(3_000_000_000.000_002, 3_000_000_000.000_002_4)
    def test_ir_config_and_both_script_exports_preserve_nep_and_relax_handoff(self) -> None:
        loaded = _load(
            _MAGNETOELASTIC_PREFIX
            + "study.stages.add_relax("
            + "stage_id='relax-eq', dt=1e-13, mechanics='quasistatic', elastic_rtol=1e-11)\n"
            + "study.stages.add_dispersive_nep("
            + "stage_id='nep', frequency_min_hz=1e9, frequency_max_hz=8e9, "
            + "engine='slepc_real_eps_rational', max_candidates=30, k_vector=(-2e6, 3e6, 0), "
            + "backward_error_tol=2e-7, min_magnetic_participation=3e-7)"
        )
        expected = loaded.stages[1].problem.to_ir(include_geometry_assets=False)["study"]
        self.assertNotIn(
            "equilibrium_mechanical_state",
            loaded.stages[1].problem.to_ir(include_geometry_assets=False),
        )
        self.assertEqual(
            expected,
            {
                "kind": "dispersive_nep",
                "dynamics": fm.LLG().to_ir(),
                "equilibrium_source": "relax",
                "frequency_min_hz": 1e9,
                "frequency_max_hz": 8e9,
                "k_vector": [-2e6, 3e6, 0.0],
                "provider": "finite_elastic_slab",
                "engine": "slepc_real_eps_rational",
                "max_candidates": 30,
                "backward_error_tol": 2e-7,
                "min_magnetic_participation": 3e-7,
                "sampling": {"outputs": []},
            },
        )

        scene, config = _compiled_pipeline(loaded)
        nodes = config["study_pipeline"]["nodes"]
        self.assertEqual([node["id"] for node in nodes], ["relax-eq", "nep"])
        self.assertEqual(nodes[0]["payload"]["mechanics"], "quasistatic")
        self.assertEqual(nodes[1]["payload"]["equilibrium_source"], "relax")
        self.assertNotIn("equilibrium_mechanics", nodes[1]["payload"])
        self.assertEqual(nodes[1]["payload"]["frequency_min_hz"], 1e9)
        self.assertEqual(nodes[1]["payload"]["frequency_max_hz"], 8e9)
        self.assertEqual(nodes[1]["payload"]["k_vector"], [-2e6, 3e6, 0.0])

        for source in (
            rewrite_loaded_problem_script(loaded)["rendered_source"],
            render_scene_document_as_script(scene),
        ):
            replayed = _load(source)
            self.assertEqual(
                replayed.stages[1].problem.to_ir(include_geometry_assets=False)["study"],
                expected,
            )
            self.assertEqual(replayed.stages[1].stage_id, "nep")
            self.assertEqual(
                replayed.stages[0].problem.to_ir(include_geometry_assets=False)["study"]["mechanics"]["kind"],
                "quasistatic_elasticity",
            )

    def test_equilibrium_certificate_never_coerces_invalid_json_values(self) -> None:
        baseline = {
            "u0_tensor_id": "u0-frozen",
            "eps0_tensor_id": "eps0-frozen",
            "elastic_residual_norm": 0.0,
            "u0_sha256": "1" * 64,
        }
        for field, value in (
            ("u0_tensor_id", 17),
            ("eps0_tensor_id", True),
            ("u0_sha256", int("1" * 64)),
            ("elastic_residual_norm", False),
            ("elastic_residual_norm", "0.0"),
            ("elastic_residuum_norm", 1.0),
        ):
            with self.subTest(field=field, value=value), self.assertRaisesRegex(
                (TypeError, ValueError), field
            ):
                fm.EquilibriumMechanicalState.from_ir({**baseline, field: value})
        self.assertEqual(fm.EquilibriumMechanicalState.from_ir(baseline).to_ir(), baseline)

    def test_provided_equilibrium_mechanics_is_pinned_and_round_trips(self) -> None:
        equilibrium_mechanics = fm.EquilibriumMechanicalState(
            u0_tensor_id="u0-frozen",
            eps0_tensor_id="eps0-frozen",
            elastic_residual_norm=2e-12,
            u0_sha256="a" * 64,
        )
        loaded = _load(
            _MAGNETOELASTIC_PREFIX
            + "study.stages.add_dispersive_nep("
            + "stage_id='nep-provided', frequency_min_hz=1e9, frequency_max_hz=8e9, "
            + "equilibrium_source='provided', equilibrium_mechanics="
            + "fm.EquilibriumMechanicalState(u0_tensor_id='u0-frozen', "
            + "eps0_tensor_id='eps0-frozen', elastic_residual_norm=2e-12, "
            + f"u0_sha256={'a' * 64!r}))"
        )
        expected_mechanics = equilibrium_mechanics.to_ir()
        problem_ir = loaded.stages[0].problem.to_ir(include_geometry_assets=False)
        self.assertEqual(problem_ir["equilibrium_mechanical_state"], expected_mechanics)
        self.assertEqual(problem_ir["study"]["equilibrium_source"], "provided")

        scene, config = _compiled_pipeline(loaded)
        node = config["study_pipeline"]["nodes"][0]
        self.assertEqual(node["payload"]["equilibrium_mechanics"], expected_mechanics)
        for source in (
            rewrite_loaded_problem_script(loaded)["rendered_source"],
            render_scene_document_as_script(scene),
        ):
            replayed = _load(source)
            replayed_ir = replayed.stages[0].problem.to_ir(include_geometry_assets=False)
            self.assertEqual(replayed_ir["equilibrium_mechanical_state"], expected_mechanics)
            self.assertEqual(replayed_ir["study"]["equilibrium_source"], "provided")

    def test_provided_equilibrium_mechanics_requires_a_u0_hash_pin(self) -> None:
        with self.assertRaisesRegex(ValueError, "u0_sha256 is required"):
            _load(
                _MAGNETOELASTIC_PREFIX
                + "study.stages.add_dispersive_nep("
                + "frequency_min_hz=1e9, frequency_max_hz=8e9, "
                + "equilibrium_source='provided', equilibrium_mechanics="
                + "fm.EquilibriumMechanicalState(u0_tensor_id='u0-frozen', "
                + "elastic_residual_norm=2e-12))"
            )

    def test_relax_equilibrium_requires_a_prior_relaxation_stage(self) -> None:
        with self.assertRaisesRegex(ValueError, "previously authored relaxation stage"):
            _load(
                _MAGNETOELASTIC_PREFIX
                + "study.stages.add_dispersive_nep("
                + "frequency_min_hz=1e9, frequency_max_hz=8e9)"
            )

    def test_nep_frequency_window_k_vector_and_tolerances_are_validated(self) -> None:
        base = {"frequency_min_hz": 1e9, "frequency_max_hz": 8e9}
        for overrides in (
            {"frequency_min_hz": 8e9, "frequency_max_hz": 8e9},
            {"frequency_min_hz": 0.0},
            {"frequency_max_hz": float("inf")},
            {"k_vector": (0.0, 0.0, float("nan"))},
            {"provider": "analytic_half_space"},
            {"engine": "unknown"},
            {"max_candidates": 257},
            {"backward_error_tol": 1e-3 + 1e-12},
            {"min_magnetic_participation": 1.01},
        ):
            with self.subTest(overrides=overrides), self.assertRaises((ValueError, TypeError)):
                DispersiveNep(**dict(base, **overrides))


if __name__ == "__main__":
    unittest.main()
