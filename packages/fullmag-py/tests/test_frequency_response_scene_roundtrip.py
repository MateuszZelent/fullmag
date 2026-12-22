from __future__ import annotations

import math
from pathlib import Path
import unittest

import fullmag as fm
from fullmag.runtime.loader import LoadedProblem, LoadedStage
from fullmag.runtime.scene_document import build_scene_document_from_builder
from fullmag.runtime.script_builder import (
    export_builder_draft,
    materialize_loaded_problem,
    render_scene_document_as_script,
)


class TestFrequencyResponseSceneRoundtrip(unittest.TestCase):
    def tearDown(self) -> None:
        fm.reset()

    def test_frequency_response_defaults_cross_bc_and_observable_contracts(self) -> None:
        fr_default = fm.FrequencyResponse(
            outputs=(fm.SaveResponse("susceptibility_tensor"),),
            frequencies_hz=(8.0e9, 10.0e9),
            excitation_field_t=(0.0, 1.0e-4, 0.0),
        )
        self.assertEqual(fr_default.damping_policy, "include")
        self.assertEqual(fr_default.to_ir()["damping_policy"], "include")

        # SaveResponse must reject unsupported eigen/piezoelectric quantities
        with self.assertRaises(ValueError):
            fm.SaveResponse("phi_e_complex")
        with self.assertRaises(ValueError):
            fm.SaveResponse("mode_hybridization_index")

        # Finite-layer BC rejects non-zero k_vector
        with self.assertRaises(ValueError):
            fm.FrequencyResponse(
                outputs=(fm.SaveResponse("m_complex"),),
                frequencies_hz=(8.0e9,),
                excitation_field_t=(0.0, 1.0e-4, 0.0),
                spin_wave_bc="free",
                k_vector=(12.5e6, 0.0, 0.0),
            )

        # FloquetAirbox requires FloquetBC + include_demag=True
        with self.assertRaises(ValueError):
            fm.FrequencyResponse(
                outputs=(fm.SaveResponse("m_complex"),),
                frequencies_hz=(8.0e9,),
                excitation_field_t=(0.0, 1.0e-4, 0.0),
                include_demag=True,
                spin_wave_bc="periodic",
                magnetostatic_bc="floquet_airbox",
            )

    def test_control_room_ui_authored_frequency_response_scene_document_roundtrip(self) -> None:
        study = fm.study("ui_authored_fmr")
        study.engine("fem")
        study.device("auto", precision="double")
        film = study.geometry(fm.Box(size=(100e-9, 50e-9, 5e-9), name="film"), name="film")
        film.Ms = 800e3
        film.Aex = 13e-12
        film.alpha = 0.01
        film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
        study.b_ext(0.1, 0.0, 0.0)
        study.stages.add_relax(algorithm="nonlinear_cg")
        base_prob = study.to_problem()

        loaded_seed = LoadedProblem(
            problem=base_prob,
            source_path=Path("ui_authored_fmr.py"),
            script_source="",
            entrypoint_kind="flat_relax",
            stages=(
                LoadedStage(
                    stage_id="relax-1",
                    problem=base_prob,
                    entrypoint_kind="flat_relax",
                    default_until_seconds=None,
                ),
            ),
        )
        scene_doc = build_scene_document_from_builder(export_builder_draft(loaded_seed))
        relax_scene_stage = dict(scene_doc["study"]["stages"][0])
        raw_fmr_stage = {
            "stage_id": "fmr-ui-stage",
            "kind": "frequency_response",
            "entrypoint_kind": "flat_frequency_response",
            "calculation_mode": "fmr_response",
            "equilibrium_source": "relax",
            "frequency_values_hz": "8.5e9, 9.25e9, 10.0e9",
            "excitation_field_au_per_m": [0.0, 795.77, 0.0],
            "excitation_phase_rad": 0.125,
            "excitation_spatial_profile": {
                "kind": "gaussian_spot",
                "center_m": [10e-9, 0.0, 0.0],
                "sigma_m": 25e-9,
                "k_src_rad_per_m": [5.0e6, 0.0, 0.0],
            },
            "damping_policy": "include",
            "include_demag": False,
            "normalization": "unit_l2",
            "spin_wave_bc": "floquet",
            "spin_wave_bc_config": {
                "kind": "floquet",
                "pair_ids": ["x_faces"],
            },
            "magnetostatic_bc": "open",
            "k_vector": [5.0e6, 0.0, 0.0],
            "observable": "susceptibility_tensor",
            "solver_method": "gpu_sparse_direct",
            "solver_rtol": 1e-8,
            "solver_max_iterations": 250,
        }

        # 1) Flat stages mode (study_pipeline cleared)
        scene_doc["study"]["study_pipeline"] = None
        scene_doc["study"]["stages"] = [relax_scene_stage, raw_fmr_stage]

        loaded = materialize_loaded_problem(scene_doc, lightweight_assets=True)
        self.assertEqual(len(loaded.stages), 2)
        self.assertEqual(loaded.stages[1].stage_id, "fmr-ui-stage")

        fmr_ir = loaded.stages[1].problem.to_ir(include_geometry_assets=False)["study"]
        self.assertEqual(fmr_ir["kind"], "frequency_response")
        self.assertEqual(fmr_ir["equilibrium"], {"kind": "relaxed_initial_state"})
        self.assertEqual(fmr_ir["damping_policy"], "include")
        self.assertEqual(fmr_ir["operator"], {"kind": "linearized_llg", "include_demag": False})
        self.assertEqual(fmr_ir["magnetostatic_bc"], "open")
        self.assertEqual(
            fmr_ir["spin_wave_bc"],
            {
                "kind": "floquet",
                "pair_ids": ["x_faces"],
                "phase_convention": "exp_minus_i_k_dot_delta_r",
            },
        )
        self.assertEqual(
            fmr_ir["k_sampling"],
            {"kind": "single", "k_vector": [5.0e6, 0.0, 0.0]},
        )
        self.assertEqual(
            fmr_ir["frequencies_hz"],
            {"values_hz": [8.5e9, 9.25e9, 10.0e9]},
        )
        self.assertTrue(
            math.isclose(fmr_ir["excitation"]["field_au_per_m"][1], 795.77, rel_tol=1e-12)
        )
        self.assertEqual(
            fmr_ir["excitation"]["spatial_profile"],
            {
                "kind": "gaussian_spot",
                "center_m": [10e-9, 0.0, 0.0],
                "sigma_m": 25e-9,
                "k_src_rad_per_m": [5.0e6, 0.0, 0.0],
            },
        )
        self.assertEqual(fmr_ir["solver_policy"]["method"], "gpu_sparse_direct")
        self.assertEqual(fmr_ir["solver_policy"]["max_iterations"], 250)
        self.assertTrue(math.isclose(fmr_ir["solver_policy"]["rtol"], 1e-8, rel_tol=1e-12))

        rendered_py = render_scene_document_as_script(scene_doc)
        self.assertIn("add_frequency_response(", rendered_py)
        self.assertIn('stage_id="fmr-ui-stage"', rendered_py)
        self.assertIn("fm.SpatialRfProfile.gaussian_spot(", rendered_py)
        self.assertIn("fm.FloquetBC(", rendered_py)
        self.assertIn('equilibrium_source="relax"', rendered_py)
        self.assertNotIn('region_id=""', rendered_py)

        # 2) Canonical study_pipeline mode (matching StudyStageAuthoringModel pipeline editor)
        pipeline_doc = dict(scene_doc)
        pipeline_doc["study"] = dict(scene_doc["study"])
        pipeline_doc["study"]["study_pipeline"] = {
            "version": "study_pipeline.v1",
            "nodes": [
                {
                    "id": "relax-1",
                    "label": "Relax 1",
                    "enabled": True,
                    "source": "authored",
                    "node_kind": "primitive",
                    "stage_kind": "relax",
                    "payload": relax_scene_stage,
                },
                {
                    "id": "fmr-ui-stage",
                    "label": "FMR Sweep",
                    "enabled": True,
                    "source": "authored",
                    "node_kind": "primitive",
                    "stage_kind": "frequency_response",
                    "payload": raw_fmr_stage,
                },
            ],
        }
        pipeline_loaded = materialize_loaded_problem(pipeline_doc, lightweight_assets=True)
        self.assertEqual(len(pipeline_loaded.stages), 2)
        self.assertEqual(
            pipeline_loaded.stages[1].problem.to_ir(include_geometry_assets=False)["study"],
            fmr_ir,
        )

        # Round-trip the rendered canonical Python script back through load_problem_from_script
        import tempfile

        with tempfile.TemporaryDirectory() as tmpdir:
            script_file = Path(tmpdir) / "canonical.py"
            script_file.write_text(rendered_py, encoding="utf-8")
            reloaded = fm.load_problem_from_script(script_file, lightweight_assets=True)
            self.assertEqual(len(reloaded.stages), 2)
            self.assertEqual(reloaded.stages[1].stage_id, "fmr-ui-stage")
            reloaded_ir = reloaded.stages[1].problem.to_ir(include_geometry_assets=False)["study"]
            self.assertEqual(reloaded_ir, fmr_ir)


if __name__ == "__main__":
    unittest.main()
