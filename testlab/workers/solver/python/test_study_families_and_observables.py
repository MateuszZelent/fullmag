"""Unit tests for 13-family StudyIR dispatch, StepStats DMI/solver scalars,
parametric energy conservation, and heterogeneous Ms dual magnetization averaging.

Pure stdlib unittest suite (compatible with both `python3 -m unittest` and `pytest`).
"""
from __future__ import annotations

import json
import math
import os
import stat
import struct
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import fullmagvalid_harness as harness


class Eigenmodes:
    """Top-level picklable Eigenmodes study stand-in for fullmag-bin subprocess tests."""


class PicklableNativeProblem:
    """Top-level picklable Problem stand-in for fullmag-bin subprocess tests."""

    def __init__(self, *, study: object, backend: str = "fem", device: str = "cpu", precision: str = "double") -> None:
        self.runtime = SimpleNamespace(
            backend_target=backend,
            device_target=device,
            execution_precision=precision,
            execution_mode="strict",
        )
        self.study = study
        self.magnets: list[object] = []
        self.energy: list[object] = []


NON_TIME_STUDY_KINDS: tuple[str, ...] = (
    "hysteresis",
    "field_only",
    "eigenmodes",
    "frequency_response",
    "nonlinear_dispersion",
    "floquet_stability",
    "dispersive_nep",
    "antenna_field_solve",
    "iv_sweep",
    "bias_current_sweep",
    "rf_frequency_sweep",
)

NON_TIME_DSL_CLASS_NAMES: tuple[str, ...] = (
    "Hysteresis",
    "FieldOnly",
    "Eigenmodes",
    "FrequencyResponse",
    "NonlinearDispersion",
    "NonlinearFrequencyResponse",
    "FloquetStability",
    "DispersiveNep",
    "AntennaFieldSolve",
    "IvSweep",
    "BiasCurrentSweep",
    "RfFrequencySweep",
)


def make_dummy_problem_ir(study_kind: str) -> dict[str, object]:
    return {
        "problem_meta": {"name": f"dummy_{study_kind}", "runtime_metadata": {}},
        "study": {"kind": study_kind},
    }


def make_dummy_dsl_problem(class_name: str, **study_attrs: object) -> SimpleNamespace:
    study_cls = type(class_name, (), {})
    study_inst = study_cls()
    for k, v in study_attrs.items():
        setattr(study_inst, k, v)
    return SimpleNamespace(
        runtime=SimpleNamespace(
            backend_target="fem",
            device_target="cpu",
            execution_precision="double",
            execution_mode="strict",
        ),
        magnets=[],
        energy=[],
        study=study_inst,
    )


def _write_native_stage_boilerplate(
    root: Path,
    *,
    run_id: str,
    backend: str = "fem",
    device: str = "cpu",
    precision: str = "double",
    study_kind: str | None = None,
    backend_plan: dict[str, object] | None = None,
    fem_gpu_receipt: dict[str, object] | None = None,
    gpu_uuid: str | None = None,
) -> None:
    root.mkdir(parents=True, exist_ok=True)
    storage = {"run_id": run_id, "output_dir": str(root), "data_format": "zarr"}
    engine = (
        "fem_native_gpu"
        if (backend == "fem" and device == "gpu")
        else (
            "fem_cpu_native"
            if backend == "fem"
            else ("cuda_fdm" if device == "gpu" else "cpu_reference")
        )
    )
    prov: dict[str, object] = {
        "execution_engine": engine,
        "precision": precision,
        "resolved_integrator": "rk4",
        "execution_resolution": {
            "resolved_execution": {
                "backend": backend,
                "device": device,
                "precision": precision,
                "mode": "strict",
            },
            "fallback_occurred": False,
            "fallback_reason": None,
        },
    }
    if device == "gpu" and gpu_uuid:
        prov["device_name"] = "NVIDIA RTX 4090"
        prov["gpu_selection"] = {
            "resolved_gpu_uuid": gpu_uuid,
            "resolved_gpu_name": "NVIDIA RTX 4090",
        }
    if fem_gpu_receipt is not None:
        prov["fem_gpu_execution_receipt"] = fem_gpu_receipt
    meta: dict[str, object] = {
        "status": "completed",
        "execution_provenance": prov,
        "problem_meta": {"runtime_metadata": {"resolved_output_storage": dict(storage)}},
    }
    if study_kind is not None:
        meta["study_kind"] = study_kind
    if backend == "fem":
        meta["demag_runtime"] = {"model": "airbox", "boundary_variant": "robin"}
    if backend_plan is not None:
        meta["execution_plan"] = {"backend_plan": backend_plan}
    receipt = {
        "schema": "fullmag.output_storage.resolved.v1",
        "state": "succeeded",
        "resolved": storage,
    }
    (root / "metadata.json").write_text(json.dumps(meta), encoding="utf-8")
    (root / "output-storage.json").write_text(json.dumps(receipt), encoding="utf-8")


class StudyFamiliesAndObservablesTests(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def test_all_11_non_time_study_families_resolve_to_zero_until_and_relaxation_resolves_stop_bounds_or_inf(self) -> None:
        resolve_fn = harness._resolve_stage_until_seconds
        self.assertEqual(len(NON_TIME_STUDY_KINDS), 11)
        self.assertNotIn("relaxation", harness._NON_TIME_STUDY_KINDS)
        self.assertEqual(len(harness._NON_TIME_STUDY_KINDS), 11)
        for study_kind in NON_TIME_STUDY_KINDS:
            with self.subTest(ir_study_kind=study_kind):
                until = resolve_fn(make_dummy_problem_ir(study_kind=study_kind))
                self.assertIsNotNone(until)
                self.assertIsInstance(until, float)
                self.assertEqual(until, 0.0)

        for cls_name in NON_TIME_DSL_CLASS_NAMES:
            with self.subTest(dsl_class=cls_name):
                prob = make_dummy_dsl_problem(cls_name)
                until = resolve_fn(prob)
                self.assertIsNotNone(until)
                self.assertIsInstance(until, float)
                self.assertEqual(until, 0.0)

        # Relaxation resolves max_physical_time_s -> max_pseudotime_s -> float("inf"), never 0.0
        self.assertEqual(
            resolve_fn(make_dummy_dsl_problem("Relaxation", max_physical_time_s=1.0e-12, max_pseudotime_s=5.0e-12)),
            1.0e-12,
        )
        self.assertEqual(
            resolve_fn(make_dummy_dsl_problem("Relaxation", max_pseudotime_s=5.0e-12)),
            5.0e-12,
        )
        self.assertEqual(
            resolve_fn(
                make_dummy_dsl_problem(
                    "Relaxation",
                    stop=SimpleNamespace(max_physical_time_s=2.5e-12, max_pseudotime_s=8.0e-12),
                )
            ),
            2.5e-12,
        )
        self.assertEqual(
            resolve_fn({"study": {"kind": "relaxation", "stop": {"max_pseudotime_s": 3.5e-12}}}),
            3.5e-12,
        )
        self.assertEqual(
            resolve_fn({"study": {"kind": "relaxation", "stop": {"max_relaxation_time_s": 1.0e-12}}}),
            1.0e-12,
        )
        unbounded_dsl = resolve_fn(make_dummy_dsl_problem("Relaxation"))
        self.assertTrue(math.isinf(unbounded_dsl) and unbounded_dsl > 0.0)
        unbounded_ir = resolve_fn(make_dummy_problem_ir(study_kind="relaxation"))
        self.assertTrue(math.isinf(unbounded_ir) and unbounded_ir > 0.0)

        # default_until handling on Relaxation
        self.assertEqual(resolve_fn(make_dummy_dsl_problem("Relaxation"), 4.0e-12), 4.0e-12)
        explicit_inf = resolve_fn(make_dummy_dsl_problem("Relaxation"), float("inf"))
        self.assertTrue(math.isinf(explicit_inf) and explicit_inf > 0.0)
        self.assertEqual(
            resolve_fn(make_dummy_dsl_problem("Relaxation", max_physical_time_s=1.0e-12), 0.0),
            1.0e-12,
        )
        zero_fallthrough_inf = resolve_fn(make_dummy_dsl_problem("Relaxation"), 0.0)
        self.assertTrue(math.isinf(zero_fallthrough_inf) and zero_fallthrough_inf > 0.0)
        for bad_until in (-1.0e-12, float("-inf"), float("nan"), True):
            with self.assertRaises(ValueError):
                resolve_fn(make_dummy_dsl_problem("Relaxation"), bad_until)

    def test_time_evolution_resolves_positive_until_and_rejects_missing_or_zero(self) -> None:
        resolve_fn = harness._resolve_stage_until_seconds
        prob = make_dummy_dsl_problem("TimeEvolution")
        self.assertEqual(resolve_fn(prob, 2.5e-9), 2.5e-9)
        with self.assertRaises(ValueError):
            resolve_fn(prob)
        with self.assertRaises(ValueError):
            resolve_fn(make_dummy_problem_ir("time_evolution"), 0.0)

    def test_non_time_study_families_execute_with_empty_steps_and_emit_canonical_artifacts(self) -> None:
        observed_untils: dict[str, float] = {}

        # 1. Hysteresis -> hysteresis.json
        hyst_prob = make_dummy_dsl_problem("Hysteresis")

        class HysteresisSim:
            def __init__(self, _: object) -> None:
                pass

            def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                observed_untils["hysteresis"] = until
                out = Path(output_dir).resolve()
                _write_native_stage_boilerplate(out, run_id="run-hyst-1", study_kind="Hysteresis")
                (out / "hysteresis_points.json").write_text(
                    json.dumps(
                        [
                            {"point_id": 0, "field_value_mT": 100.0, "m_parallel": 0.98, "m_avg": [0.98, 0.0, 0.0]},
                            {"point_id": 1, "field_value_mT": 0.0, "m_parallel": 0.90, "m_avg": [0.90, 0.0, 0.0]},
                            {"point_id": 2, "field_value_mT": -50.0, "m_parallel": 0.0, "m_avg": [0.0, 0.9, 0.0]},
                            {"point_id": 3, "field_value_mT": -100.0, "m_parallel": -0.98, "m_avg": [-0.98, 0.0, 0.0]},
                            {"point_id": 4, "field_value_mT": 0.0, "m_parallel": -0.90, "m_avg": [-0.90, 0.0, 0.0]},
                            {"point_id": 5, "field_value_mT": 50.0, "m_parallel": 0.0, "m_avg": [0.0, -0.9, 0.0]},
                        ]
                    ),
                    encoding="utf-8",
                )
                (out / "hysteresis_metrics.json").write_text(
                    json.dumps(
                        {
                            "H_c_plus": 50.0,
                            "H_c_minus": -50.0,
                            "H_c": 50.0,
                            "H_eb": 0.0,
                            "M_r_plus": 0.90,
                            "M_r_minus": -0.90,
                            "loop_area": 180.0,
                        }
                    ),
                    encoding="utf-8",
                )
                return SimpleNamespace(status="completed", output_dir=str(out), steps=[], final_magnetization=[[0.0, -0.9, 0.0]])

        hyst_dir = self.root / "hyst_out"
        with patch.dict(os.environ, {}, clear=True):
            harness.execute_captured_study(
                fm_module=SimpleNamespace(Simulation=HysteresisSim),
                captured_stages=[SimpleNamespace(stage_id="hyst_stage", problem=hyst_prob, default_until_seconds=None)],
                workspace_problem=None,
                script_globals={},
                out_dir=hyst_dir,
                spec={"discretization": "fem", "device": "cpu", "precision": "double"},
            )
        self.assertEqual(observed_untils["hysteresis"], 0.0)
        self.assertTrue((hyst_dir / "hysteresis.json").is_file())
        hyst_payload = json.loads((hyst_dir / "hysteresis.json").read_text(encoding="utf-8"))
        self.assertAlmostEqual(hyst_payload["hc_t"], 0.050, places=12)
        self.assertAlmostEqual(hyst_payload["mr"], 0.90, places=12)
        hyst_obs = json.loads((hyst_dir / "observables.json").read_text(encoding="utf-8"))
        self.assertEqual(hyst_obs["hysteresis_point_count"], 6)
        self.assertAlmostEqual(hyst_obs["hc_t"], 0.050, places=12)

        # 2. Spectral families (Eigenmodes, FrequencyResponse, NonlinearDispersion, FloquetStability, DispersiveNep) -> spectrum.json
        for idx, (cls_name, writer_fn) in enumerate(
            (
                (
                    "Eigenmodes",
                    lambda out: (
                        (out / "eigen").mkdir(parents=True, exist_ok=True),
                        (out / "eigen" / "spectrum.v2.json").write_text(
                            json.dumps(
                                {
                                    "modes": [
                                        {"mode_index": 0, "frequency_hz": 8.5e9, "fwhm_hz": 0.12e9},
                                        {"mode_index": 1, "frequency_hz": 12.25e9, "fwhm_hz": 0.18e9},
                                    ]
                                }
                            ),
                            encoding="utf-8",
                        ),
                    ),
                ),
                (
                    "FrequencyResponse",
                    lambda out: (
                        (out / "response").mkdir(parents=True, exist_ok=True),
                        (out / "response" / "magnetic_response_sweep.v2.json").write_text(
                            json.dumps(
                                {
                                    "points": [
                                        {"frequency_hz": 7.0e9, "power_absorption": 0.1},
                                        {"frequency_hz": 9.2e9, "power_absorption": 4.8},
                                        {"frequency_hz": 11.0e9, "power_absorption": 0.2},
                                    ]
                                }
                            ),
                            encoding="utf-8",
                        ),
                    ),
                ),
                (
                    "NonlinearDispersion",
                    lambda out: (
                        (out / "results.zarr" / "stages" / "stage_0000_orbit").mkdir(parents=True, exist_ok=True),
                        (out / "results.zarr" / "stages" / "stage_0000_orbit" / "manifest.json").write_text(
                            json.dumps(
                                {
                                    "provenance": {
                                        "schema_version": "fullmag.nonlinear_spin_wave_orbit.v1",
                                        "angular_frequency_rad_s": 2.0 * math.pi * 10.5e9,
                                        "action_j_s": 1.2e-33,
                                    }
                                }
                            ),
                            encoding="utf-8",
                        ),
                    ),
                ),
                (
                    "FloquetStability",
                    lambda out: (
                        (out / "manifest.json").write_text(
                            json.dumps({"schema_version": "fullmag.floquet_stability.v1", "state": "completed", "sample_count": 2}),
                            encoding="utf-8",
                        ),
                        (out / "spectra.jsonl").write_text(
                            json.dumps({"modulation_q": [0.0, 0.0, 0.0], "max_multiplier_modulus": 0.999998, "frequency_hz": 6.4e9}) + "\n"
                            + json.dumps({"modulation_q": [1.0e7, 0.0, 0.0], "max_multiplier_modulus": 1.0025, "frequency_hz": 6.8e9}) + "\n",
                            encoding="utf-8",
                        ),
                    ),
                ),
                (
                    "DispersiveNep",
                    lambda out: (out / "spectrum.json").write_text(
                        json.dumps(
                            {
                                "schema_version": "fullmag.dispersive_nep.v1",
                                "modes": [{"frequency_hz": 14.0e9}],
                            }
                        ),
                        encoding="utf-8",
                    ),
                ),
            )
        ):
            with self.subTest(spectral_family=cls_name):
                prob = make_dummy_dsl_problem(cls_name)

                class SpecSim:
                    def __init__(self, _: object) -> None:
                        pass

                    def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                        self_until = until
                        out = Path(output_dir).resolve()
                        _write_native_stage_boilerplate(out, run_id=f"run-spec-{idx}", study_kind=cls_name)
                        writer_fn(out)
                        return SimpleNamespace(status="completed", output_dir=str(out), steps=[], until_seen=self_until)

                spec_dir = self.root / f"spec_{cls_name}"
                with patch.dict(os.environ, {}, clear=True):
                    harness.execute_captured_study(
                        fm_module=SimpleNamespace(Simulation=SpecSim),
                        captured_stages=[SimpleNamespace(stage_id="spec_stage", problem=prob, default_until_seconds=None)],
                        workspace_problem=None,
                        script_globals={},
                        out_dir=spec_dir,
                        spec={"discretization": "fem", "device": "cpu", "precision": "double"},
                    )
                self.assertTrue((spec_dir / "spectrum.json").is_file(), f"Missing spectrum.json for {cls_name}")
                sp = json.loads((spec_dir / "spectrum.json").read_text(encoding="utf-8"))
                self.assertGreaterEqual(len(sp["frequencies_ghz"]), 1)
                sp_obs = json.loads((spec_dir / "observables.json").read_text(encoding="utf-8"))
                self.assertIn("fundamental_frequency_ghz", sp_obs)

        # 3. FieldOnly & AntennaFieldSolve -> field_solve.json
        for idx, cls_name in enumerate(("FieldOnly", "AntennaFieldSolve")):
            with self.subTest(field_family=cls_name):
                prob = make_dummy_dsl_problem(cls_name)

                class FieldSim:
                    def __init__(self, _: object) -> None:
                        pass

                    def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                        assert until == 0.0
                        out = Path(output_dir).resolve()
                        _write_native_stage_boilerplate(out, run_id=f"run-fld-{idx}", study_kind=cls_name)
                        sol_dir = out / "antenna" / "field_solutions" / "cpw_mode0"
                        sol_dir.mkdir(parents=True, exist_ok=True)
                        (sol_dir / "manifest.v1.json").write_text(
                            json.dumps({"stage_id": "ant_1", "port_mode_id": "mode0", "max_h_a_per_m": 1250.0}),
                            encoding="utf-8",
                        )
                        return SimpleNamespace(status="completed", output_dir=str(out), steps=[])

                fld_dir = self.root / f"fld_{cls_name}"
                with patch.dict(os.environ, {}, clear=True):
                    harness.execute_captured_study(
                        fm_module=SimpleNamespace(Simulation=FieldSim),
                        captured_stages=[SimpleNamespace(stage_id="fld_stage", problem=prob, default_until_seconds=None)],
                        workspace_problem=None,
                        script_globals={},
                        out_dir=fld_dir,
                        spec={"discretization": "fem", "device": "cpu", "precision": "double"},
                    )
                self.assertTrue((fld_dir / "field_solve.json").is_file())
                fld_obs = json.loads((fld_dir / "observables.json").read_text(encoding="utf-8"))
                self.assertEqual(fld_obs["field_solution_count"], 1)

        # 4. IvSweep, BiasCurrentSweep, RfFrequencySweep -> transport_sweep.json
        for idx, (cls_name, pts_file, pts_data) in enumerate(
            (
                (
                    "IvSweep",
                    "iv_sweep_points.json",
                    [
                        {"point_index": 0, "mtj_voltage_v": 0.1, "mtj_current_a": 1e-4, "mtj_resistance_ohm": 1000.0, "mtj_tmr": 1.2, "mtj_breakdown_ratio": 0.1},
                        {"point_index": 1, "mtj_voltage_v": 0.5, "mtj_current_a": 2.5e-4, "mtj_resistance_ohm": 2000.0, "mtj_tmr": 1.2, "mtj_breakdown_ratio": 0.5},
                    ],
                ),
                (
                    "BiasCurrentSweep",
                    "bias_current_sweep_points.json",
                    [
                        {"point_index": 0, "current_a": 1e-3, "mtj_resistance_ohm": 1200.0, "mtj_tmr": 1.1, "f_peak_hz": 5.2e9, "p_rf_w": 2.5e-9, "mtj_breakdown_ratio": 0.2},
                    ],
                ),
                (
                    "RfFrequencySweep",
                    "spin_diode_sweep_points.json",
                    [
                        {"point_index": 0, "frequency_hz": 6.0e9, "spin_diode_rectified_voltage_v": 4.5e-5, "mtj_resistance_ohm": 1150.0, "mtj_tmr": 1.05, "mtj_breakdown_ratio": 0.15},
                    ],
                ),
            )
        ):
            with self.subTest(transport_family=cls_name):
                prob = make_dummy_dsl_problem(cls_name)

                class SweepSim:
                    def __init__(self, _: object) -> None:
                        pass

                    def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                        assert until == 0.0
                        out = Path(output_dir).resolve()
                        _write_native_stage_boilerplate(out, run_id=f"run-swp-{idx}", study_kind=cls_name)
                        (out / pts_file).write_text(json.dumps(pts_data), encoding="utf-8")
                        (out / "mtj_sweep_manifest.v1.json").write_text(
                            json.dumps(
                                {
                                    "schema_version": "mtj_sweep_manifest.v1",
                                    "study_kind": cls_name,
                                    "status": "completed",
                                    "point_count": len(pts_data),
                                    "completed_points": len(pts_data),
                                    "max_breakdown_ratio": 0.5,
                                    "points_json": pts_file,
                                }
                            ),
                            encoding="utf-8",
                        )
                        return SimpleNamespace(status="completed", output_dir=str(out), steps=[])

                swp_dir = self.root / f"swp_{cls_name}"
                with patch.dict(os.environ, {}, clear=True):
                    harness.execute_captured_study(
                        fm_module=SimpleNamespace(Simulation=SweepSim),
                        captured_stages=[SimpleNamespace(stage_id="swp_stage", problem=prob, default_until_seconds=None)],
                        workspace_problem=None,
                        script_globals={},
                        out_dir=swp_dir,
                        spec={"discretization": "fem", "device": "cpu", "precision": "double"},
                    )
                self.assertTrue((swp_dir / "transport_sweep.json").is_file())
                swp_obs = json.loads((swp_dir / "observables.json").read_text(encoding="utf-8"))
                self.assertEqual(swp_obs["sweep_point_count"], len(pts_data))
                self.assertIn("r_min_ohm", swp_obs)

    def test_step_stats_extracts_dmi_torques_and_poisson_diagnostics_into_series_and_observables(self) -> None:
        prob = make_dummy_dsl_problem("TimeEvolution")

        class DmiSim:
            def __init__(self, _: object) -> None:
                pass

            def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                out = Path(output_dir).resolve()
                _write_native_stage_boilerplate(out, run_id="run-dmi-1", study_kind="TimeEvolution")
                steps = [
                    SimpleNamespace(
                        step=0,
                        time=0.0,
                        mx=0.0,
                        my=0.0,
                        mz=1.0,
                        e_total=-3.2e-19,
                        e_ex=1.0e-20,
                        e_demag=4.0e-20,
                        e_ani=-2.0e-19,
                        e_dmi=-1.2e-19,
                        e_rotated_dmi=-0.5e-19,
                        max_dm_dt=2.5e9,
                        max_torque_T=0.042,
                        poisson_iterations=14,
                        poisson_final_residual=3.1e-11,
                    ),
                    SimpleNamespace(
                        step=10,
                        time=until,
                        mx=0.1,
                        my=0.0,
                        mz=0.99498743710662,
                        e_total=-3.5e-19,
                        e_ex=1.2e-20,
                        e_demag=3.8e-20,
                        e_ani=-2.1e-19,
                        e_dmi=-1.4e-19,
                        e_rotated_dmi=-0.5e-19,
                        max_dm_dt=1.1e8,
                        max_torque_T=0.0019,
                        poisson_iterations=9,
                        poisson_final_residual=8.4e-12,
                    ),
                ]
                return SimpleNamespace(status="completed", output_dir=str(out), steps=steps)

        dmi_dir = self.root / "dmi_out"
        with patch.dict(os.environ, {}, clear=True):
            harness.execute_captured_study(
                fm_module=SimpleNamespace(Simulation=DmiSim),
                captured_stages=[SimpleNamespace(stage_id="dyn_1", problem=prob, default_until_seconds=1.0e-10)],
                workspace_problem=None,
                script_globals={},
                out_dir=dmi_dir,
                spec={"discretization": "fem", "device": "cpu", "precision": "double"},
            )
        obs = json.loads((dmi_dir / "observables.json").read_text(encoding="utf-8"))
        series = json.loads((dmi_dir / "series.json").read_text(encoding="utf-8"))

        self.assertAlmostEqual(obs["e_dmi_final"], -1.4e-19, places=30)
        self.assertAlmostEqual(obs["e_rotated_dmi_final"], -0.5e-19, places=30)
        self.assertAlmostEqual(obs["max_dm_dt_final"], 1.1e8, places=6)
        self.assertAlmostEqual(obs["max_torque_T_final"], 0.0019, places=12)
        self.assertEqual(obs["poisson_iterations_final"], 9)
        self.assertAlmostEqual(obs["poisson_final_residual_final"], 8.4e-12, places=20)

        channels = series["channels"]
        self.assertEqual(channels["e_dmi"]["unit"], "J")
        self.assertEqual(channels["e_dmi"]["values"], [-1.2e-19, -1.4e-19])
        self.assertEqual(channels["e_rotated_dmi"]["unit"], "J")
        self.assertEqual(channels["max_dm_dt"]["unit"], "1/s")
        self.assertEqual(channels["max_torque_T"]["unit"], "T")
        self.assertEqual(channels["poisson_iterations"]["values"], [14.0, 9.0])
        self.assertEqual(channels["poisson_final_residual"]["values"], [3.1e-11, 8.4e-12])

    def test_heterogeneous_ms_emits_both_averages_and_blocks_ambiguous_alias(self) -> None:
        # Two equal-volume regions: Ms1 = 500e3 with m=(+1,0,0), Ms2 = 1500e3 with m=(-1,0,0)
        # Volume average (MuMax3 m.Average()) = 0.0; Moment average (Fullmag StepStats) = -0.5
        obs, checks = harness.compute_magnetization_averages(
            region_volumes=[1.0e-24, 1.0e-24],
            region_ms=[500e3, 1500e3],
            region_mean_m=[(1.0, 0.0, 0.0), (-1.0, 0.0, 0.0)],
            requested_fields=["mx_final"],
        )
        self.assertLess(abs(obs["mx_volume_weighted"] - 0.0), 1e-12)
        self.assertLess(abs(obs["mx_moment_weighted"] - (-0.5)), 1e-12)
        self.assertTrue(
            any(c["check_id"] == "HETEROGENEOUS_MS_AVERAGING_AMBIGUITY" and not c["passed"] for c in checks)
        )

        # Explicit volume-weighted request or homogeneous Ms must NOT emit ambiguity failure
        _, clean_checks = harness.compute_magnetization_averages(
            region_volumes=[1.0e-24, 1.0e-24],
            region_ms=[500e3, 1500e3],
            region_mean_m=[(1.0, 0.0, 0.0), (-1.0, 0.0, 0.0)],
            requested_fields=["mx_volume_weighted"],
        )
        self.assertEqual(clean_checks, [])

        _, homog_checks = harness.compute_magnetization_averages(
            region_volumes=[1.0e-24, 2.0e-24],
            region_ms=[800e3, 800e3],
            region_mean_m=[(1.0, 0.0, 0.0), (-1.0, 0.0, 0.0)],
            requested_fields=["mx_final"],
        )
        self.assertEqual(homog_checks, [])

    def test_execute_captured_study_computes_dual_ms_averages_on_fdm_zarr_and_fem_mesh_ir_and_flags_mumax3_ambiguity(self) -> None:
        # Part A: FDM Zarr field with heterogeneous ms_field (including a non-magnetic spacer cell Ms=0)
        pkg_dir = self.root / "pkg_fdm_hetero"
        pkg_dir.mkdir(parents=True)
        (pkg_dir / "scenario.yaml").write_text(
            "schema_version: testlab/v1\n"
            "scenario_id: hetero-ms-check\n"
            "assertions:\n"
            "  - assertion_id: bad_mx_alias\n"
            "    kind: parity.close\n"
            "    actual: { artifact: observables.json, field: mx_final }\n"
            "    baseline: { source: oracle_mumax3, field: mx_final }\n"
            "    unit: '1'\n"
            "    atol: 1e-4\n"
            "    rtol: 0\n",
            encoding="utf-8",
        )
        fdm_prob = make_dummy_dsl_problem("TimeEvolution")

        class HeteroFdmZarrSim:
            def __init__(self, _: object) -> None:
                pass

            def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                out = Path(output_dir).resolve()
                bplan = {
                    "kind": "fdm",
                    "grid": {"cells": [3, 1, 1]},
                    "cell_size": [2.0e-9, 2.0e-9, 1.0e-9],
                    "enable_exchange": False,
                    "material": {
                        "saturation_magnetisation": 500e3,
                        "exchange_stiffness": 0.0,
                        # Cell 0: 500 kA/m, Cell 1: 0 (spacer), Cell 2: 1500 kA/m
                        "ms_field": [500e3, 0.0, 1500e3],
                    },
                }
                _write_native_stage_boilerplate(
                    out, run_id="run-fdm-het-1", backend="fdm", study_kind="TimeEvolution", backend_plan=bplan
                )
                m_zarr = out / "fields" / "m.zarr"
                m_zarr.mkdir(parents=True)
                (m_zarr / ".zattrs").write_text(
                    json.dumps(
                        {
                            "observable": "m",
                            "unit": "1",
                            "axes": ["sample", "component", "cell"],
                            "component_order": ["x", "y", "z"],
                            "storage_layout": "soa_component_major",
                            "sample_index_file": "samples.csv",
                        }
                    ),
                    encoding="utf-8",
                )
                (m_zarr / ".zarray").write_text(
                    json.dumps(
                        {
                            "zarr_format": 2,
                            "shape": [1, 3, 3],
                            "chunks": [1, 3, 3],
                            "dtype": "<f8",
                            "compressor": None,
                            "filters": None,
                            "order": "C",
                            "dimension_separator": ".",
                        }
                    ),
                    encoding="utf-8",
                )
                # Component-major: x=[+1, 0, -1], y=[0, 0, 0], z=[0, 0, 0]
                (m_zarr / "0.0.0").write_bytes(struct.pack("<9d", 1.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0))
                (m_zarr / "samples.csv").write_text(
                    f"sample,step,time,solver_dt,chunk_key,dtype,scalar_bytes,cell_count\n0,5,{until},1e-13,0.0.0,<f8,8,3\n",
                    encoding="utf-8",
                )
                return SimpleNamespace(
                    status="completed",
                    output_dir=str(out),
                    steps=[{"step": 5, "time": until, "mx": -0.5, "my": 0.0, "mz": 0.0, "e_total": -1.0e-19}],
                    final_magnetization=None,
                )

        fdm_out = self.root / "fdm_het_out"
        with patch.dict(os.environ, {"TESTLAB_PACKAGE_DIR": str(pkg_dir)}, clear=True):
            exec_path = harness.execute_captured_study(
                fm_module=SimpleNamespace(Simulation=HeteroFdmZarrSim),
                captured_stages=[SimpleNamespace(stage_id="s1", problem=fdm_prob, default_until_seconds=1.0e-12)],
                workspace_problem=None,
                script_globals={},
                out_dir=fdm_out,
                spec={"discretization": "fdm", "device": "cpu", "precision": "double"},
            )
        fdm_obs = json.loads((fdm_out / "observables.json").read_text(encoding="utf-8"))
        fdm_exec = json.loads(exec_path.read_text(encoding="utf-8"))
        self.assertAlmostEqual(fdm_obs["mx_volume_weighted"], 0.0, places=12)
        self.assertAlmostEqual(fdm_obs["mx_moment_weighted"], -0.5, places=12)
        self.assertEqual(fdm_exec["fidelity_status"], "diverged")
        self.assertIn(
            "HETEROGENEOUS_MS_AVERAGING_AMBIGUITY",
            [c["check_id"] for c in fdm_exec["fidelity_checks"] if not c["passed"]],
        )

        # Part B: FEM stage with fem_mesh_ir.json (2 magnetic Tet4 elements of unequal volume + 1 air Tet4 marker=0)
        fem_prob = make_dummy_dsl_problem("TimeEvolution")

        class HeteroFemMeshSim:
            def __init__(self, _: object) -> None:
                pass

            def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                out = Path(output_dir).resolve()
                # Node 0..3: Tet0 volume = 1/6 * (1e-9)^3, marker=1 (Ms=500e3), m=(+1,0,0)
                # Node 4..7: Tet1 volume = 1/6 * 2*(1e-9)^3 (2x volume!), marker=2 (Ms=1500e3), m=(-1,0,0)
                # Node 8..11: Air Tet2 marker=0 (ignored)
                fem_mesh = {
                    "mesh_name": "two_region_tet",
                    "nodes": [
                        [0.0, 0.0, 0.0],
                        [1e-9, 0.0, 0.0],
                        [0.0, 1e-9, 0.0],
                        [0.0, 0.0, 1e-9],
                        [0.0, 0.0, 0.0],
                        [2e-9, 0.0, 0.0],
                        [0.0, 1e-9, 0.0],
                        [0.0, 0.0, 1e-9],
                        [0.0, 0.0, 0.0],
                        [5e-9, 0.0, 0.0],
                        [0.0, 5e-9, 0.0],
                        [0.0, 0.0, 5e-9],
                    ],
                    "cells": {
                        "types": ["tet4", "tet4", "tet4"],
                        "offsets": [0, 4, 8, 12],
                        "nodes": [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
                    },
                    "element_markers": [1, 2, 0],
                }
                (out).mkdir(parents=True, exist_ok=True)
                (out / "fem_mesh_ir.json").write_text(json.dumps(fem_mesh), encoding="utf-8")
                bplan = {
                    "kind": "fem",
                    "enable_exchange": False,
                    "material": {"saturation_magnetisation": 500e3, "exchange_stiffness": 0.0},
                    "ms_element_field": [500e3, 1500e3, 0.0],
                }
                _write_native_stage_boilerplate(
                    out, run_id="run-fem-het-1", backend="fem", study_kind="TimeEvolution", backend_plan=bplan
                )
                nodal_m = (
                    [[1.0, 0.0, 0.0]] * 4
                    + [[-1.0, 0.0, 0.0]] * 4
                    + [[0.0, 0.0, 0.0]] * 4
                )
                return SimpleNamespace(
                    status="completed",
                    output_dir=str(out),
                    steps=[{"step": 3, "time": until, "e_total": -2.0e-19}],
                    final_magnetization=nodal_m,
                )

        fem_out = self.root / "fem_het_out"
        with patch.dict(os.environ, {}, clear=True):
            harness.execute_captured_study(
                fm_module=SimpleNamespace(Simulation=HeteroFemMeshSim),
                captured_stages=[SimpleNamespace(stage_id="s1", problem=fem_prob, default_until_seconds=1.0e-12)],
                workspace_problem=None,
                script_globals={},
                out_dir=fem_out,
                spec={"discretization": "fem", "device": "cpu", "precision": "double"},
            )
        fem_obs = json.loads((fem_out / "observables.json").read_text(encoding="utf-8"))
        # V1 = 1 unit, m1 = +1; V2 = 2 units, m2 = -1 -> volume avg = (1 - 2) / 3 = -1/3
        # Moment: 500*1*(+1) + 1500*2*(-1) = -2500 over (500 + 3000) = 3500 -> moment avg = -5/7
        self.assertAlmostEqual(fem_obs["mx_volume_weighted"], -1.0 / 3.0, places=12)
        self.assertAlmostEqual(fem_obs["mx_moment_weighted"], -5.0 / 7.0, places=12)

    def test_parametric_energy_conservation_accepts_arbitrary_geometry_with_demag_and_dmi(self) -> None:
        ev = harness.extract_parametric_energy_conservation(
            stage_model={"alpha": 0.0, "time_dependent_drive": False, "spin_driven": False, "temperature_K": 0.0},
            e_start=2.400000e-18,
            e_end=2.400001e-18,
            ms_max=800e3,
            v_mag=64e-24,
        )
        self.assertTrue(ev["applicable"])
        self.assertLess(ev["energy_drift_rel"], 1e-6)

        # Also handles e_start == 0.0 cleanly via magnetostatic scale 0.5 * mu0 * Ms_max^2 * V_mag
        ev_zero = harness.extract_parametric_energy_conservation(
            stage_model={"alpha": 0.0, "time_dependent_drive": False, "spin_driven": False, "temperature_K": 0.0},
            e_start=0.0,
            e_end=1.0e-24,
            ms_max=800e3,
            v_mag=64e-24,
        )
        self.assertTrue(ev_zero["applicable"])
        self.assertLess(ev_zero["energy_drift_rel"], 1e-6)

        # Non-conservative stages are marked not applicable
        for non_cons in (
            {"alpha": 0.02, "time_dependent_drive": False, "spin_driven": False, "temperature_K": 0.0},
            {"alpha": 0.0, "time_dependent_drive": True, "spin_driven": False, "temperature_K": 0.0},
            {"alpha": 0.0, "time_dependent_drive": False, "spin_driven": True, "temperature_K": 0.0},
            {"alpha": 0.0, "time_dependent_drive": False, "spin_driven": False, "temperature_K": 300.0},
        ):
            ev_nc = harness.extract_parametric_energy_conservation(
                stage_model=non_cons,
                e_start=2.4e-18,
                e_end=1.2e-18,
                ms_max=800e3,
                v_mag=64e-24,
            )
            self.assertFalse(ev_nc["applicable"])

    def test_execute_captured_study_enforces_energy_conservation_spec_on_fem_gpu_arbitrary_geometry(self) -> None:
        gpu_uuid = "GPU-99999999-8888-7777-6666-555555555555"
        fem_prob = SimpleNamespace(
            runtime=SimpleNamespace(
                backend_target="fem",
                device_target="gpu",
                execution_precision="double",
                execution_mode="strict",
            ),
            magnets=[
                SimpleNamespace(
                    name="disk",
                    geometry=SimpleNamespace(size=(100e-9, 100e-9, 10e-9)),
                    material=SimpleNamespace(
                        alpha=0.0,
                        Ms=800e3,
                        A=13e-12,
                        Ku1=400e3,
                        Kc1=-10e3,
                        Dind=1.5e-3,
                        anisU=(0.0, 0.0, 1.0),
                    ),
                    m0=SimpleNamespace(value=(0.6, 0.8, 0.0)),
                )
            ],
            energy=[
                type("Exchange", (), {})(),
                type("Demag", (), {})(),
                type("Zeeman", (), {"B": (0.05, 0.0, 0.0)})(),
            ],
            study=make_dummy_dsl_problem("TimeEvolution").study,
        )

        def run_with_end_energy(e_end: float) -> tuple[dict[str, object], dict[str, object]]:
            class FemGpuConservativeSim:
                def __init__(self, _: object) -> None:
                    pass

                def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                    out = Path(output_dir).resolve()
                    bplan = {
                        "kind": "fem",
                        "enable_exchange": True,
                        "enable_demag": True,
                        "external_field": [0.05, 0.0, 0.0],
                        "interfacial_dmi": 1.5e-3,
                        "body_hmax": 2.0e-9,
                        "material": {
                            "damping": 0.0,
                            "saturation_magnetisation": 800e3,
                            "exchange_stiffness": 13e-12,
                            "uniaxial_anisotropy": 400e3,
                            "cubic_anisotropy_kc1": -10e3,
                            "anisotropy_axis": [0.0, 0.0, 1.0],
                        },
                    }
                    fem_receipt = {
                        "execution_class": "device_resident",
                        "resolved_host_operator_mask": 0,
                        "executed_host_operator_mask": 0,
                        "fallback_count": 0,
                        "hot_loop_compute_h2d_bytes": 0,
                        "hot_loop_compute_d2h_bytes": 0,
                        "accounting_valid": True,
                    }
                    _write_native_stage_boilerplate(
                        out,
                        run_id="run-fem-gpu-cons-1",
                        backend="fem",
                        device="gpu",
                        study_kind="TimeEvolution",
                        backend_plan=bplan,
                        fem_gpu_receipt=fem_receipt,
                        gpu_uuid=gpu_uuid,
                    )
                    return SimpleNamespace(
                        status="completed",
                        output_dir=str(out),
                        steps=[
                            {"step": 0, "time": 0.0, "mx": 0.6, "my": 0.8, "mz": 0.0, "e_total": 2.400000e-18},
                            {"step": 100, "time": until, "mx": -0.6, "my": 0.8, "mz": 0.0, "e_total": e_end},
                        ],
                    )

            sub_out = self.root / f"fem_gpu_cons_{abs(hash(e_end))}"
            with patch.dict(os.environ, {"TESTLAB_ALLOCATED_GPU_UUID": gpu_uuid}, clear=True):
                exec_path = harness.execute_captured_study(
                    fm_module=SimpleNamespace(Simulation=FemGpuConservativeSim),
                    captured_stages=[SimpleNamespace(stage_id="cons_1", problem=fem_prob, default_until_seconds=5.0e-10)],
                    workspace_problem=None,
                    script_globals={},
                    out_dir=sub_out,
                    spec={
                        "discretization": "fem",
                        "device": "gpu",
                        "precision": "double",
                        "energy_conservation_spec": {"max_relative_drift": 1.0e-5},
                    },
                )
            return (
                json.loads(exec_path.read_text(encoding="utf-8")),
                json.loads((sub_out / "observables.json").read_text(encoding="utf-8")),
            )

        ok_exec, ok_obs = run_with_end_energy(2.400001e-18)
        self.assertEqual(ok_exec["fidelity_status"], "verified")
        self.assertLess(ok_obs["energy_drift_rel"], 1.0e-5)

        bad_exec, _ = run_with_end_energy(5.0e-17)
        self.assertEqual(bad_exec["fidelity_status"], "diverged")

    def test_time_evolution_empty_steps_fails_closed(self) -> None:
        prob = make_dummy_dsl_problem("TimeEvolution")

        class EmptyStepsTimeSim:
            def __init__(self, _: object) -> None:
                pass

            def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                out = Path(output_dir).resolve()
                _write_native_stage_boilerplate(out, run_id="run-empty-te", study_kind="TimeEvolution")
                return SimpleNamespace(status="completed", output_dir=str(out), steps=[])

        with patch.dict(os.environ, {}, clear=True):
            with self.assertRaisesRegex(RuntimeError, "steps=0"):
                harness.execute_captured_study(
                    fm_module=SimpleNamespace(Simulation=EmptyStepsTimeSim),
                    captured_stages=[SimpleNamespace(stage_id="te_empty", problem=prob, default_until_seconds=1.0e-11)],
                    workspace_problem=None,
                    script_globals={},
                    out_dir=self.root / "te_empty_out",
                    spec={"discretization": "fem", "device": "cpu", "precision": "double"},
                )

    def test_fullmag_bin_non_time_eigenmodes_stage_runs_without_default_until_or_scalars_csv(self) -> None:
        fake_bin = self.root / "fake-fullmag-bin-eigen"
        this_dir = str(Path(__file__).resolve().parent)
        repo_root = str(Path(__file__).resolve().parents[4])
        fake_bin.write_text(
            f"#!{sys.executable}\n"
            "import hashlib, json, runpy, sys\n"
            "from pathlib import Path\n"
            f"sys.path[:0] = [{this_dir!r}, {repo_root!r}]\n"
            "runner_py = Path(sys.argv[1])\n"
            "out_idx = sys.argv.index('--output-dir') + 1\n"
            "out_dir = Path(sys.argv[out_idx]).resolve()\n"
            "ns = runpy.run_path(str(runner_py))\n"
            "assert 'DEFAULT_UNTIL' not in ns, f'Unexpected DEFAULT_UNTIL={ns.get(\"DEFAULT_UNTIL\")}'\n"
            "art_dir = out_dir / 'artifacts'\n"
            "(art_dir / 'eigen').mkdir(parents=True, exist_ok=True)\n"
            "run_id = 'run-bin-eigen-1'\n"
            "meta = {\n"
            "    'status': 'completed',\n"
            "    'study_kind': 'Eigenmodes',\n"
            "    'demag_runtime': {'model': 'airbox', 'boundary_variant': 'robin'},\n"
            "    'execution_provenance': {\n"
            "        'execution_engine': 'fem_eigen_cpu_baseline',\n"
            "        'precision': 'double',\n"
            "        'resolved_integrator': 'not_used',\n"
            "        'execution_resolution': {\n"
            "            'resolved_execution': {'backend': 'fem', 'device': 'cpu', 'precision': 'double', 'mode': 'strict'},\n"
            "            'fallback_occurred': False,\n"
            "            'fallback_reason': None,\n"
            "        },\n"
            "    },\n"
            "    'problem_meta': {'runtime_metadata': {'resolved_output_storage': {'run_id': run_id, 'output_dir': str(out_dir), 'data_format': 'zarr'}}},\n"
            "}\n"
            "meta_bytes = json.dumps(meta).encode('utf-8')\n"
            "(art_dir / 'metadata.json').write_bytes(meta_bytes)\n"
            "(art_dir / 'eigen' / 'spectrum.v2.json').write_text(\n"
            "    json.dumps({'modes': [{'mode_index': 0, 'frequency_hz': 9.75e9}, {'mode_index': 1, 'frequency_hz': 13.5e9}]}),\n"
            "    encoding='utf-8',\n"
            ")\n"
            "att = {\n"
            "    'schema': 'fullmag.run_artifact_attestation.v1',\n"
            "    'status': 'completed',\n"
            "    'exit_code': 0,\n"
            "    'run_id': run_id,\n"
            "    'metadata_relative_path': 'artifacts/metadata.json',\n"
            "    'metadata_sha256': hashlib.sha256(meta_bytes).hexdigest(),\n"
            "}\n"
            "(out_dir / '.fullmag-run-artifacts.v1.json').write_text(json.dumps(att), encoding='utf-8')\n"
            "print(json.dumps({'status': 'completed', 'workspace_dir': str(out_dir), 'artifact_dir': str(art_dir)}))\n",
            encoding="utf-8",
        )
        fake_bin.chmod(fake_bin.stat().st_mode | stat.S_IEXEC)

        prob = PicklableNativeProblem(study=Eigenmodes(), backend="fem", device="cpu", precision="double")
        bin_out = self.root / "bin_eigen_out"
        with patch.dict(os.environ, {"FULLMAG_BIN": str(fake_bin)}, clear=True):
            exec_path = harness.execute_captured_study(
                fm_module=SimpleNamespace(Problem=PicklableNativeProblem),
                captured_stages=[SimpleNamespace(stage_id="eig_bin", problem=prob, default_until_seconds=None)],
                workspace_problem=None,
                script_globals={},
                out_dir=bin_out,
                spec={"discretization": "fem", "device": "cpu", "precision": "double"},
            )
        exec_doc = json.loads(exec_path.read_text(encoding="utf-8"))
        self.assertEqual(exec_doc["fidelity_status"], "not_applicable")
        self.assertEqual(exec_doc["fidelity_checks"], [])
        self.assertTrue(exec_doc["provenance_verified"])
        self.assertEqual(exec_doc["resolved_solver_spec"]["discretization"], "fem")
        self.assertEqual(exec_doc["stages_provenance"][0]["study_kind"], "Eigenmodes")
        self.assertTrue((bin_out / "spectrum.json").is_file())
        obs = json.loads((bin_out / "observables.json").read_text(encoding="utf-8"))
        self.assertAlmostEqual(obs["fundamental_frequency_ghz"], 9.75, places=12)
        self.assertEqual(obs["spectrum_mode_count"], 2)

    def test_fem_prism6_region_materials_with_stepless_relaxation_zarr_and_missing_field_fail_closed(self) -> None:
        # Part 1: FEM Relaxation (steps=[], until=+inf) with 2 Prism6 elements + region_materials + Zarr m.zarr
        relax_prob = make_dummy_dsl_problem("Relaxation")

        class Prism6RelaxZarrSim:
            def __init__(self, _: object) -> None:
                pass

            def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                assert math.isinf(until) and until > 0.0
                out = Path(output_dir).resolve()
                # Prism0: base triangle area 0.5*(1e-9)^2, height 1e-9 -> V0 = 0.5e-27, marker=1 (Ms=400e3), m=(+1,0,0)
                # Prism1: base triangle area 0.5*(1e-9)^2, height 3e-9 -> V1 = 1.5e-27, marker=2 (Ms=1200e3), m=(-1,0,0)
                fem_mesh = {
                    "mesh_name": "two_prism6",
                    "nodes": [
                        [0.0, 0.0, 0.0],
                        [1e-9, 0.0, 0.0],
                        [0.0, 1e-9, 0.0],
                        [0.0, 0.0, 1e-9],
                        [1e-9, 0.0, 1e-9],
                        [0.0, 1e-9, 1e-9],
                        [0.0, 0.0, 0.0],
                        [1e-9, 0.0, 0.0],
                        [0.0, 1e-9, 0.0],
                        [0.0, 0.0, 3e-9],
                        [1e-9, 0.0, 3e-9],
                        [0.0, 1e-9, 3e-9],
                    ],
                    "cells": {
                        "types": ["prism6", "prism6"],
                        "offsets": [0, 6, 12],
                        "nodes": list(range(12)),
                    },
                    "element_markers": [1, 2],
                }
                bplan = {
                    "kind": "fem",
                    "relaxation": {"algorithm": "lbfgs"},
                    "enable_exchange": False,
                    "mesh": fem_mesh,
                    "material": {"saturation_magnetisation": 400e3, "exchange_stiffness": 0.0},
                    "region_materials": [
                        {"element_marker": 1, "material": {"saturation_magnetisation": 400e3}},
                        {"element_marker": 2, "material": {"saturation_magnetisation": 1200e3}},
                    ],
                }
                _write_native_stage_boilerplate(
                    out, run_id="run-fem-prism-relax", backend="fem", study_kind="Relaxation", backend_plan=bplan
                )
                m_zarr = out / "fields" / "m.zarr"
                m_zarr.mkdir(parents=True)
                (m_zarr / ".zattrs").write_text(
                    json.dumps(
                        {
                            "observable": "m",
                            "unit": "1",
                            "axes": ["sample", "component", "cell"],
                            "component_order": ["x", "y", "z"],
                            "storage_layout": "soa_component_major",
                            "sample_index_file": "samples.csv",
                        }
                    ),
                    encoding="utf-8",
                )
                (m_zarr / ".zarray").write_text(
                    json.dumps(
                        {
                            "zarr_format": 2,
                            "shape": [1, 3, 12],
                            "chunks": [1, 3, 12],
                            "dtype": "<f8",
                            "compressor": None,
                            "filters": None,
                            "order": "C",
                            "dimension_separator": ".",
                        }
                    ),
                    encoding="utf-8",
                )
                xs = [1.0] * 6 + [-1.0] * 6
                ys = [0.0] * 12
                zs = [0.0] * 12
                (m_zarr / "0.0.0").write_bytes(struct.pack("<36d", *(xs + ys + zs)))
                (m_zarr / "samples.csv").write_text(
                    "sample,step,time,solver_dt,chunk_key,dtype,scalar_bytes,cell_count\n0,0,0.0,0.0,0.0.0,<f8,8,12\n",
                    encoding="utf-8",
                )
                return SimpleNamespace(status="completed", output_dir=str(out), steps=[], final_magnetization=None)

        prism_out = self.root / "prism_relax_out"
        with patch.dict(os.environ, {}, clear=True):
            harness.execute_captured_study(
                fm_module=SimpleNamespace(Simulation=Prism6RelaxZarrSim),
                captured_stages=[SimpleNamespace(stage_id="rel_prism", problem=relax_prob, default_until_seconds=None)],
                workspace_problem=None,
                script_globals={},
                out_dir=prism_out,
                spec={"discretization": "fem", "device": "cpu", "precision": "double"},
            )
        prism_obs = json.loads((prism_out / "observables.json").read_text(encoding="utf-8"))
        prism_sum = json.loads((prism_out / "final_m_summary.json").read_text(encoding="utf-8"))
        # V0=0.5 (+1), V1=1.5 (-1) -> volume avg = (0.5 - 1.5)/2.0 = -0.5
        # Moment: 400*0.5*(+1)=+200, 1200*1.5*(-1)=-1800 -> (-1600)/(2000) = -0.8
        self.assertAlmostEqual(prism_obs["mx_volume_weighted"], -0.5, places=12)
        self.assertAlmostEqual(prism_obs["mx_moment_weighted"], -0.8, places=12)
        self.assertEqual(prism_sum["source"], "zarr")

        # Part 2: Fail-closed HETEROGENEOUS_MS_AVERAGING_AMBIGUITY even when no spatial Zarr field was saved
        class NoSpatialFieldHeteroSim:
            def __init__(self, _: object) -> None:
                pass

            def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                out = Path(output_dir).resolve()
                bplan = {
                    "kind": "fdm",
                    "enable_exchange": False,
                    "material": {"saturation_magnetisation": 500e3, "ms_field": [500e3, 1500e3]},
                }
                _write_native_stage_boilerplate(
                    out, run_id="run-no-field-het", backend="fdm", study_kind="TimeEvolution", backend_plan=bplan
                )
                return SimpleNamespace(
                    status="completed",
                    output_dir=str(out),
                    steps=[{"step": 2, "time": until, "mx": -0.5, "my": 0.0, "mz": 0.0, "e_total": -1e-19}],
                    final_magnetization=None,
                )

        nf_out = self.root / "no_field_het_out"
        with patch.dict(os.environ, {}, clear=True):
            nf_exec_path = harness.execute_captured_study(
                fm_module=SimpleNamespace(Simulation=NoSpatialFieldHeteroSim),
                captured_stages=[
                    SimpleNamespace(stage_id="s1", problem=make_dummy_dsl_problem("TimeEvolution"), default_until_seconds=1e-12)
                ],
                workspace_problem=None,
                script_globals={},
                out_dir=nf_out,
                spec={
                    "discretization": "fdm",
                    "device": "cpu",
                    "precision": "double",
                    "assertions": [
                        {
                            "assertion_id": "ambig_check",
                            "kind": "parity.close",
                            "actual": {"artifact": "observables.json", "field": "mx_final"},
                            "baseline": {"source": "oracle_mumax3", "field": "mx_final"},
                        }
                    ],
                },
            )
        nf_exec = json.loads(nf_exec_path.read_text(encoding="utf-8"))
        self.assertEqual(nf_exec["fidelity_status"], "diverged")
        self.assertIn(
            "HETEROGENEOUS_MS_AVERAGING_AMBIGUITY",
            [c["check_id"] for c in nf_exec["fidelity_checks"] if not c["passed"]],
        )

    def test_two_stage_parametric_energy_conservation_emits_energy_ratio_r_on_arbitrary_geometry(self) -> None:
        def make_stage_prob(alpha: float) -> SimpleNamespace:
            return SimpleNamespace(
                runtime=SimpleNamespace(
                    backend_target="fem",
                    device_target="cpu",
                    execution_precision="double",
                    execution_mode="strict",
                ),
                magnets=[
                    SimpleNamespace(
                        name="ellipsoid",
                        geometry=SimpleNamespace(size=(80e-9, 50e-9, 12e-9)),
                        material=SimpleNamespace(alpha=alpha, Ms=950e3, A=0.0, Ku1=350e3),
                        m0=SimpleNamespace(value=(0.8, 0.6, 0.0)),
                    )
                ],
                energy=[],
                study=make_dummy_dsl_problem("TimeEvolution").study,
            )

        p_damped = make_stage_prob(0.5)
        p_undamped = make_stage_prob(0.0)

        class TwoStageParametricSim:
            call_idx = 0

            def __init__(self, problem: SimpleNamespace) -> None:
                self._alpha = problem.magnets[0].material.alpha

            def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                TwoStageParametricSim.call_idx += 1
                idx = TwoStageParametricSim.call_idx
                out = Path(output_dir).resolve()
                bplan = {
                    "kind": "fem",
                    "enable_exchange": False,
                    "enable_demag": True,
                    "material": {
                        "damping": self._alpha,
                        "saturation_magnetisation": 950e3,
                        "exchange_stiffness": 0.0,
                        "uniaxial_anisotropy": 350e3,
                    },
                }
                _write_native_stage_boilerplate(
                    out,
                    run_id=f"run-two-stage-param-{idx}",
                    backend="fem",
                    device="cpu",
                    study_kind="TimeEvolution",
                    backend_plan=bplan,
                )
                if self._alpha > 0.0:
                    steps = [
                        {"step": 0, "time": 0.0, "mx": 0.8, "my": 0.6, "mz": 0.0, "e_total": 1.0e-18},
                        {"step": 50, "time": until, "mx": 0.0, "my": 0.0, "mz": 1.0, "e_total": -3.0e-18},
                    ]
                else:
                    steps = [
                        {"step": 0, "time": 0.0, "mx": 0.8, "my": 0.6, "mz": 0.0, "e_total": 1.0e-18},
                        {"step": 50, "time": until, "mx": -0.8, "my": 0.6, "mz": 0.0, "e_total": 1.000004e-18},
                    ]
                return SimpleNamespace(status="completed", output_dir=str(out), steps=steps)

        ts_out = self.root / "two_stage_param_out"
        with patch.dict(os.environ, {}, clear=True):
            ts_exec_path = harness.execute_captured_study(
                fm_module=SimpleNamespace(Simulation=TwoStageParametricSim),
                captured_stages=[
                    SimpleNamespace(stage_id="damped_ref", problem=p_damped, default_until_seconds=5e-10),
                    SimpleNamespace(
                        stage_id="undamped_test",
                        problem=p_undamped,
                        default_until_seconds=5e-10,
                        magnetization_assignments=[SimpleNamespace(object_id="ellipsoid")],
                    ),
                ],
                workspace_problem=None,
                script_globals={},
                out_dir=ts_out,
                spec={
                    "discretization": "fem",
                    "device": "cpu",
                    "precision": "double",
                    "energy_conservation_spec": {
                        "max_relative_drift": 1.0e-5,
                        "max_energy_ratio_R": 1.0e-5,
                    },
                },
            )
        ts_exec = json.loads(ts_exec_path.read_text(encoding="utf-8"))
        ts_obs = json.loads((ts_out / "observables.json").read_text(encoding="utf-8"))
        self.assertEqual(ts_exec["fidelity_status"], "verified")
        # |1.000004e-18 - 1.0e-18| / |-3.0e-18 - 1.0e-18| = 4e-24 / 4e-18 = 1e-6
        self.assertAlmostEqual(ts_obs["energy_ratio_R"], 1.0e-6, places=12)

    def test_real_runner_spectral_schemas_dispersive_nep_fmr_nonlinear_orbit_frc_and_floquet(self) -> None:
        # 1. DispersiveNep -> dispersive_nep/spectrum.json
        nep_prob = make_dummy_dsl_problem("DispersiveNep")

        class RealNepSim:
            def __init__(self, _: object) -> None:
                pass

            def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                assert until == 0.0
                out = Path(output_dir).resolve()
                _write_native_stage_boilerplate(out, run_id="run-real-nep", study_kind="DispersiveNep")
                (out / "dispersive_nep").mkdir(parents=True, exist_ok=True)
                (out / "dispersive_nep" / "spectrum.json").write_text(
                    json.dumps(
                        {
                            "schema_version": "fullmag.dispersive_nep.v1",
                            "state": "completed",
                            "modes": [
                                {
                                    "mode_index": 0,
                                    "frequency_hz": 14.2e9,
                                    "omega_rad_s": [2.0 * math.pi * 14.2e9, 1.5e7],
                                    "decay_rate_per_s": 1.5e7,
                                }
                            ],
                        }
                    ),
                    encoding="utf-8",
                )
                return SimpleNamespace(status="completed", output_dir=str(out), steps=[])

        nep_out = self.root / "real_nep_out"
        with patch.dict(os.environ, {}, clear=True):
            harness.execute_captured_study(
                fm_module=SimpleNamespace(Simulation=RealNepSim),
                captured_stages=[SimpleNamespace(stage_id="nep_s", problem=nep_prob, default_until_seconds=None)],
                workspace_problem=None,
                script_globals={},
                out_dir=nep_out,
                spec={"discretization": "fem", "device": "cpu", "precision": "double"},
            )
        nep_obs = json.loads((nep_out / "observables.json").read_text(encoding="utf-8"))
        self.assertEqual(nep_obs["spectrum_mode_count"], 1)
        self.assertAlmostEqual(nep_obs["fundamental_frequency_ghz"], 14.2, places=12)

        # 2. FrequencyResponse -> absorbed_power_density and array response_amplitude
        for sub_name, pts_payload, expected_ghz in (
            (
                "absorbed_power_density",
                [
                    {"frequency_index": 0, "frequency_hz": 7.0e9, "absorbed_power_density": 0.05, "max_response_amplitude": 0.01},
                    {"frequency_index": 1, "frequency_hz": 9.6e9, "absorbed_power_density": 18.4, "max_response_amplitude": 0.35},
                    {"frequency_index": 2, "frequency_hz": 12.0e9, "absorbed_power_density": 0.08, "max_response_amplitude": 0.02},
                ],
                9.6,
            ),
            (
                "response_amplitude_list",
                [
                    {"frequency_index": 0, "frequency_hz": 7.0e9, "response_amplitude": [0.01, 0.02]},
                    {"frequency_index": 1, "frequency_hz": 10.1e9, "response_amplitude": [0.45, 0.92]},
                ],
                10.1,
            ),
        ):
            with self.subTest(fmr_schema=sub_name):
                fmr_prob = make_dummy_dsl_problem("FrequencyResponse")

                class RealFmrSim:
                    def __init__(self, _: object) -> None:
                        pass

                    def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                        out = Path(output_dir).resolve()
                        _write_native_stage_boilerplate(out, run_id=f"run-fmr-{sub_name}", study_kind="FrequencyResponse")
                        (out / "response").mkdir(parents=True, exist_ok=True)
                        (out / "response" / "magnetic_response_sweep.v2.json").write_text(
                            json.dumps({"schema_version": "magnetic_response_sweep.v2", "points": pts_payload}),
                            encoding="utf-8",
                        )
                        return SimpleNamespace(status="completed", output_dir=str(out), steps=[])

                fmr_out = self.root / f"real_fmr_{sub_name}"
                with patch.dict(os.environ, {}, clear=True):
                    harness.execute_captured_study(
                        fm_module=SimpleNamespace(Simulation=RealFmrSim),
                        captured_stages=[SimpleNamespace(stage_id="fmr_s", problem=fmr_prob, default_until_seconds=None)],
                        workspace_problem=None,
                        script_globals={},
                        out_dir=fmr_out,
                        spec={"discretization": "fem", "device": "cpu", "precision": "double"},
                    )
                fmr_obs = json.loads((fmr_out / "observables.json").read_text(encoding="utf-8"))
                self.assertAlmostEqual(fmr_obs["fundamental_frequency_ghz"], expected_ghz, places=12)

        # 3a. NonlinearDispersion waveguide orbit -> nonlinear_orbit.zarr/stages/stage_0000_orbit/manifest.json
        orb_prob = make_dummy_dsl_problem("NonlinearDispersion")

        class RealWaveguideOrbitSim:
            def __init__(self, _: object) -> None:
                pass

            def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                out = Path(output_dir).resolve()
                _write_native_stage_boilerplate(out, run_id="run-wg-orb", study_kind="NonlinearDispersion")
                st_dir = out / "nonlinear_orbit.zarr" / "stages" / "stage_0000_orbit"
                st_dir.mkdir(parents=True, exist_ok=True)
                (st_dir / "manifest.json").write_text(
                    json.dumps(
                        {
                            "schema_version": "fullmag.stage_autosave.v1",
                            "target": "nonlinear_orbit",
                            "provenance": {
                                "angular_frequency_rad_s": 2.0 * math.pi * 11.25e9,
                                "action_j_s_per_m": 3.4e-25,
                            },
                        }
                    ),
                    encoding="utf-8",
                )
                return SimpleNamespace(status="completed", output_dir=str(out), steps=[])

        orb_out = self.root / "real_wg_orb"
        with patch.dict(os.environ, {}, clear=True):
            harness.execute_captured_study(
                fm_module=SimpleNamespace(Simulation=RealWaveguideOrbitSim),
                captured_stages=[SimpleNamespace(stage_id="orb_s", problem=orb_prob, default_until_seconds=None)],
                workspace_problem=None,
                script_globals={},
                out_dir=orb_out,
                spec={"discretization": "fem", "device": "cpu", "precision": "double"},
            )
        orb_obs = json.loads((orb_out / "observables.json").read_text(encoding="utf-8"))
        self.assertAlmostEqual(orb_obs["fundamental_frequency_ghz"], 11.25, places=12)
        self.assertAlmostEqual(orb_obs["orbit_action_j_s_per_m"], 3.4e-25, places=32)

        # 3b. NonlinearDispersion driven FRC -> nonlinear_frc.zarr/.zattrs + points.jsonl
        frc_prob = make_dummy_dsl_problem("NonlinearDispersion")

        class RealDrivenFrcSim:
            def __init__(self, _: object) -> None:
                pass

            def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                out = Path(output_dir).resolve()
                _write_native_stage_boilerplate(out, run_id="run-frc-1", study_kind="NonlinearDispersion")
                frc_dir = out / "nonlinear_frc.zarr"
                frc_dir.mkdir(parents=True, exist_ok=True)
                (frc_dir / ".zattrs").write_text(
                    json.dumps(
                        {"provenance": {"schema_version": "fullmag.nonlinear_spin_wave_orbit.v1", "regime": "driven_frc"}}
                    ),
                    encoding="utf-8",
                )
                rows = [
                    {"index": 0, "angular_frequency_rad_s": 2.0 * math.pi * 9.8e9, "frequency_hz": 9.8e9, "fundamental_rms": 0.04},
                    {"index": 1, "angular_frequency_rad_s": 2.0 * math.pi * 10.8e9, "frequency_hz": 10.8e9, "fundamental_rms": 0.31},
                    {"index": 2, "angular_frequency_rad_s": 2.0 * math.pi * 11.4e9, "frequency_hz": 11.4e9, "fundamental_rms": 0.09},
                ]
                (frc_dir / "points.jsonl").write_text(
                    "\n".join(json.dumps(r) for r in rows) + "\n",
                    encoding="utf-8",
                )
                return SimpleNamespace(status="completed", output_dir=str(out), steps=[])

        frc_out = self.root / "real_frc_out"
        with patch.dict(os.environ, {}, clear=True):
            harness.execute_captured_study(
                fm_module=SimpleNamespace(Simulation=RealDrivenFrcSim),
                captured_stages=[SimpleNamespace(stage_id="frc_s", problem=frc_prob, default_until_seconds=None)],
                workspace_problem=None,
                script_globals={},
                out_dir=frc_out,
                spec={"discretization": "fem", "device": "cpu", "precision": "double"},
            )
        frc_obs = json.loads((frc_out / "observables.json").read_text(encoding="utf-8"))
        frc_spec = json.loads((frc_out / "spectrum.json").read_text(encoding="utf-8"))
        self.assertEqual(len(frc_spec["frequencies_ghz"]), 3)
        self.assertAlmostEqual(frc_obs["fundamental_frequency_ghz"], 10.8, places=12)

        # 4. FloquetStability -> pump_angular_frequency_rad_s + analysis.multipliers
        fl_prob = make_dummy_dsl_problem("FloquetStability")

        class RealFloquetSim:
            def __init__(self, _: object) -> None:
                pass

            def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                out = Path(output_dir).resolve()
                _write_native_stage_boilerplate(out, run_id="run-real-floquet", study_kind="FloquetStability")
                (out / "manifest.json").write_text(
                    json.dumps({"schema_version": "fullmag.floquet_stability.v1", "state": "completed"}),
                    encoding="utf-8",
                )
                row = {
                    "source_point_index": 0,
                    "pump_angular_frequency_rad_s": 2.0 * math.pi * 6.5e9,
                    "modulation_q_rad_per_m": [1.0e7, 0.0, 0.0],
                    "analysis": {
                        "multipliers": [[0.6, 0.8], [-1.03, 0.04]],
                        "exponents_per_s": [[0.0, 1.0e9], [2.1e7, 2.04e10]],
                        "max_growth_per_s": 2.1e7,
                        "leading_exponent_sign": "positive",
                    },
                }
                (out / "spectra.jsonl").write_text(json.dumps(row) + "\n", encoding="utf-8")
                return SimpleNamespace(status="completed", output_dir=str(out), steps=[])

        fl_out = self.root / "real_floquet_out"
        with patch.dict(os.environ, {}, clear=True):
            harness.execute_captured_study(
                fm_module=SimpleNamespace(Simulation=RealFloquetSim),
                captured_stages=[SimpleNamespace(stage_id="fl_s", problem=fl_prob, default_until_seconds=None)],
                workspace_problem=None,
                script_globals={},
                out_dir=fl_out,
                spec={"discretization": "fem", "device": "cpu", "precision": "double"},
            )
        fl_obs = json.loads((fl_out / "observables.json").read_text(encoding="utf-8"))
        self.assertAlmostEqual(fl_obs["fundamental_frequency_ghz"], 6.5, places=12)
        self.assertAlmostEqual(fl_obs["floquet_max_multiplier_modulus"], math.hypot(-1.03, 0.04), places=12)
        self.assertAlmostEqual(fl_obs["floquet_max_growth_per_s"], 2.1e7, places=6)

    def test_yaml_mumax3_parity_scanner_ignores_baseline_mx_final_when_actual_uses_volume_weighted(self) -> None:
        for style, yaml_body in (
            (
                "inline_flow",
                "schema_version: testlab/v1\n"
                "scenario_id: valid-vol-inline\n"
                "assertions:\n"
                "  - assertion_id: valid_mx_vol\n"
                "    kind: parity.close\n"
                "    actual: { artifact: observables.json, field: mx_volume_weighted }\n"
                "    baseline: { source: oracle_mumax3, field: mx_final }\n",
            ),
            (
                "block_indented",
                "schema_version: testlab/v1\n"
                "scenario_id: valid-vol-block\n"
                "assertions:\n"
                "  - assertion_id: valid_mx_vol\n"
                "    kind: parity.close\n"
                "    tags:\n"
                "      - heterogeneous\n"
                "      - mumax3\n"
                "    actual:\n"
                "      artifact: observables.json\n"
                "      field: mx_volume_weighted\n"
                "    baseline:\n"
                "      source: oracle_mumax3\n"
                "      field: mx_final\n",
            ),
        ):
            with self.subTest(yaml_style=style):
                pkg_dir = self.root / f"pkg_yaml_{style}"
                pkg_dir.mkdir(parents=True)
                (pkg_dir / "scenario.yaml").write_text(yaml_body, encoding="utf-8")

                class ValidHeteroSim:
                    def __init__(self, _: object) -> None:
                        pass

                    def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                        out = Path(output_dir).resolve()
                        bplan = {
                            "kind": "fdm",
                            "cell_size": [2e-9, 2e-9, 1e-9],
                            "enable_exchange": False,
                            "material": {"saturation_magnetisation": 500e3, "ms_field": [500e3, 1500e3]},
                        }
                        _write_native_stage_boilerplate(
                            out, run_id=f"run-valid-yaml-{style}", backend="fdm", study_kind="TimeEvolution", backend_plan=bplan
                        )
                        return SimpleNamespace(
                            status="completed",
                            output_dir=str(out),
                            steps=[{"step": 1, "time": until, "mx": -0.5, "my": 0.0, "mz": 0.0, "e_total": -1e-19}],
                            final_magnetization=[(1.0, 0.0, 0.0), (-1.0, 0.0, 0.0)],
                        )

                out_dir = self.root / f"valid_yaml_out_{style}"
                with patch.dict(os.environ, {"TESTLAB_PACKAGE_DIR": str(pkg_dir)}, clear=True):
                    exec_path = harness.execute_captured_study(
                        fm_module=SimpleNamespace(Simulation=ValidHeteroSim),
                        captured_stages=[
                            SimpleNamespace(stage_id="s1", problem=make_dummy_dsl_problem("TimeEvolution"), default_until_seconds=1e-12)
                        ],
                        workspace_problem=None,
                        script_globals={},
                        out_dir=out_dir,
                        spec={"discretization": "fdm", "device": "cpu", "precision": "double"},
                    )
                exec_doc = json.loads(exec_path.read_text(encoding="utf-8"))
                self.assertNotIn(
                    "HETEROGENEOUS_MS_AVERAGING_AMBIGUITY",
                    [c["check_id"] for c in exec_doc["fidelity_checks"]],
                )

    def test_fdm_multilayer_real_plan_ir_native_grid_and_active_mask_and_pyramid5_quadrature(self) -> None:
        # Part 1: Real FdmMultilayerPlanIR with native_grid: [nx, ny, nz] and native_active_mask
        ml_prob = make_dummy_dsl_problem("TimeEvolution")

        class RealMultilayerSim:
            def __init__(self, _: object) -> None:
                pass

            def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                out = Path(output_dir).resolve()
                c_vol = 2.0e-9 * 2.0e-9 * 1.0e-9  # 4e-27 m^3
                _ = c_vol
                bplan = {
                    "kind": "fdm_multilayer",
                    "enable_exchange": False,
                    "layers": [
                        {
                            "layer_id": "free",
                            "object_id": "obj_free",
                            "native_grid": [2, 1, 1],
                            "native_cell_size": [2.0e-9, 2.0e-9, 1.0e-9],
                            "native_active_mask": [True, False],
                            "material": {"saturation_magnetisation": 500e3, "damping": 0.0, "exchange_stiffness": 0.0},
                        },
                        {
                            "layer_id": "pinned",
                            "object_id": "obj_pinned",
                            "native_grid": [2, 1, 1],
                            "native_cell_size": [2.0e-9, 2.0e-9, 1.0e-9],
                            "native_active_mask": [True, True],
                            "material": {"saturation_magnetisation": 1500e3, "damping": 0.0, "exchange_stiffness": 0.0},
                        },
                    ],
                }
                _write_native_stage_boilerplate(
                    out, run_id="run-ml-het-1", backend="fdm", study_kind="TimeEvolution", backend_plan=bplan
                )
                return SimpleNamespace(
                    status="completed",
                    output_dir=str(out),
                    steps=[
                        {"step": 0, "time": 0.0, "e_total": 0.0},
                        {"step": 5, "time": until, "e_total": 0.0},
                    ],
                    # Layer 0: cell 0 active (+1,0,0), cell 1 inactive (0,0,0)
                    # Layer 1: cells 0,1 active (-1,0,0), (-1,0,0)
                    final_magnetization=[
                        (1.0, 0.0, 0.0),
                        (0.0, 0.0, 0.0),
                        (-1.0, 0.0, 0.0),
                        (-1.0, 0.0, 0.0),
                    ],
                )

        ml_out = self.root / "ml_real_out"
        with patch.dict(os.environ, {}, clear=True):
            harness.execute_captured_study(
                fm_module=SimpleNamespace(Simulation=RealMultilayerSim),
                captured_stages=[SimpleNamespace(stage_id="ml_s", problem=ml_prob, default_until_seconds=1e-11)],
                workspace_problem=None,
                script_globals={},
                out_dir=ml_out,
                spec={"discretization": "fdm_multilayer", "device": "cpu", "precision": "double"},
            )
        ml_obs = json.loads((ml_out / "observables.json").read_text(encoding="utf-8"))
        # 1 active cell at +1 (Ms=500e3) and 2 active cells at -1 (Ms=1500e3):
        # Volume avg = (1 - 2) / 3 = -1/3; Moment avg = (500 - 3000) / 3500 = -5/7
        self.assertAlmostEqual(ml_obs["mx_volume_weighted"], -1.0 / 3.0, places=12)
        self.assertAlmostEqual(ml_obs["mx_moment_weighted"], -5.0 / 7.0, places=12)
        expected_scale = 0.5 * (4.0 * math.pi * 1.0e-7) * (1500e3 ** 2) * (3.0 * 4.0e-27)
        self.assertAlmostEqual(ml_obs["energy_scale_j"], expected_scale, delta=1e-33)

        # Part 2: Pyramid5 FEM exact nodal quadrature weights (3/16, 3/16, 3/16, 3/16, 1/4)
        pyr_prob = make_dummy_dsl_problem("Relaxation")

        class Pyramid5FemSim:
            def __init__(self, _: object) -> None:
                pass

            def run(self, *, until: float, output_dir: str) -> SimpleNamespace:
                out = Path(output_dir).resolve()
                # Pyramid0: unit square base z=0, apex at (0.5, 0.5, 1) -> V = 1/3 (nm^3), Ms=500e3
                # Nodal mz: 0 on base (nodes 0..3), 1.0 at apex (node 4) -> exact volume mean mz = 1/4 = 0.25
                # Pyramid1: same volume V = 1/3 (nm^3), Ms=1500e3, constant mz = 0.25
                fem_mesh = {
                    "mesh_name": "two_pyramid5",
                    "nodes": [
                        [0.0, 0.0, 0.0],
                        [1e-9, 0.0, 0.0],
                        [1e-9, 1e-9, 0.0],
                        [0.0, 1e-9, 0.0],
                        [0.5e-9, 0.5e-9, 1e-9],
                        [0.0, 0.0, 0.0],
                        [1e-9, 0.0, 0.0],
                        [1e-9, 1e-9, 0.0],
                        [0.0, 1e-9, 0.0],
                        [0.5e-9, 0.5e-9, 1e-9],
                    ],
                    "cells": {
                        "types": ["pyramid5", "pyramid5"],
                        "offsets": [0, 5, 10],
                        "nodes": list(range(10)),
                    },
                    "element_markers": [1, 2],
                }
                bplan = {
                    "kind": "fem",
                    "relaxation": {"algorithm": "lbfgs"},
                    "enable_exchange": False,
                    "mesh": fem_mesh,
                    "material": {"saturation_magnetisation": 500e3},
                    "ms_element_field": [500e3, 1500e3],
                }
                _write_native_stage_boilerplate(
                    out, run_id="run-pyr5-fem", backend="fem", study_kind="Relaxation", backend_plan=bplan
                )
                nodal_m = (
                    [(1.0, 0.0, 0.0)] * 4
                    + [(0.0, 0.0, 1.0)]
                    + [(0.75, 0.0, 0.25)] * 5
                )
                return SimpleNamespace(status="completed", output_dir=str(out), steps=[], final_magnetization=nodal_m)

        pyr_out = self.root / "pyr5_out"
        with patch.dict(os.environ, {}, clear=True):
            harness.execute_captured_study(
                fm_module=SimpleNamespace(Simulation=Pyramid5FemSim),
                captured_stages=[SimpleNamespace(stage_id="pyr_s", problem=pyr_prob, default_until_seconds=None)],
                workspace_problem=None,
                script_globals={},
                out_dir=pyr_out,
                spec={"discretization": "fem", "device": "cpu", "precision": "double"},
            )
        pyr_obs = json.loads((pyr_out / "observables.json").read_text(encoding="utf-8"))
        self.assertAlmostEqual(pyr_obs["mz_volume_weighted"], 0.25, places=12)
        self.assertAlmostEqual(pyr_obs["mz_moment_weighted"], 0.25, places=12)

    def test_fullmag_bin_merges_poisson_diagnostics_from_solver_steps_csv_and_enriches_stage_boundaries(self) -> None:
        this_dir = str(Path(__file__).resolve().parent)
        repo_root = str(Path(__file__).resolve().parents[4])
        fake_bin = self.root / "fake-fullmag-bin-poisson"
        fake_bin.write_text(
            f"#!{sys.executable}\n"
            "import hashlib, json, os, runpy, sys\n"
            "from pathlib import Path\n"
            f"sys.path[:0] = [{this_dir!r}, {repo_root!r}]\n"
            "runner_py = Path(sys.argv[1])\n"
            "out_idx = sys.argv.index('--output-dir') + 1\n"
            "out_dir = Path(sys.argv[out_idx]).resolve()\n"
            "ns = runpy.run_path(str(runner_py))\n"
            "until = ns['DEFAULT_UNTIL']\n"
            "art_dir = out_dir / 'artifacts'\n"
            "art_dir.mkdir(parents=True, exist_ok=True)\n"
            "omit_step0 = os.environ.get('FAKE_OMIT_SOLVER_STEP0') == '1'\n"
            "run_id = 'run-bin-poisson-2' if omit_step0 else 'run-bin-poisson-1'\n"
            "meta = {\n"
            "    'status': 'completed',\n"
            "    'study_kind': 'TimeEvolution',\n"
            "    'demag_runtime': {'model': 'airbox', 'boundary_variant': 'robin'},\n"
            "    'execution_plan': {\n"
            "        'backend_plan': {\n"
            "            'kind': 'fem',\n"
            "            'enable_exchange': True,\n"
            "            'enable_demag': True,\n"
            "            'material': {'damping': 0.0, 'saturation_magnetisation': 800e3, 'exchange_stiffness': 13e-12},\n"
            "        }\n"
            "    },\n"
            "    'execution_provenance': {\n"
            "        'execution_engine': 'fem_cpu_native',\n"
            "        'precision': 'double',\n"
            "        'resolved_integrator': 'rk4',\n"
            "        'execution_resolution': {\n"
            "            'resolved_execution': {'backend': 'fem', 'device': 'cpu', 'precision': 'double', 'mode': 'strict'},\n"
            "            'fallback_occurred': False,\n"
            "            'fallback_reason': None,\n"
            "        },\n"
            "    },\n"
            "    'problem_meta': {'runtime_metadata': {'resolved_output_storage': {'run_id': run_id, 'output_dir': str(out_dir), 'data_format': 'zarr'}}},\n"
            "}\n"
            "meta_bytes = json.dumps(meta).encode('utf-8')\n"
            "(art_dir / 'metadata.json').write_bytes(meta_bytes)\n"
            "if omit_step0:\n"
            "    (art_dir / 'scalars.csv').write_text(\n"
            "        'step,time,mx,my,mz,E_total\\n'\n"
            "        '0,0.0,1.0,0.0,0.0,2.400000e-18\\n'\n"
            "        f'1,{until * 0.5},0.9,0.43588989435,0.0,2.4000005e-18\\n'\n"
            "        f'4,{until},0.8,0.6,0.0,2.400001e-18\\n',\n"
            "        encoding='utf-8',\n"
            "    )\n"
            "    (art_dir / 'solver_steps.csv').write_text(\n"
            "        'step,t_s,dt_s,demag_solves,demag_iterations,demag_residual,accepted\\n'\n"
            "        f'1,{until * 0.5},1e-13,1,10,1.8e-11,true\\n'\n"
            "        f'4,{until},1e-13,1,7,4.2e-12,true\\n',\n"
            "        encoding='utf-8',\n"
            "    )\n"
            "else:\n"
            "    (art_dir / 'scalars.csv').write_text(\n"
            "        'step,time,mx,my,mz,E_total\\n'\n"
            "        '0,0.0,1.0,0.0,0.0,2.400000e-18\\n'\n"
            "        f'4,{until},0.8,0.6,0.0,2.400001e-18\\n',\n"
            "        encoding='utf-8',\n"
            "    )\n"
            "    (art_dir / 'solver_steps.csv').write_text(\n"
            "        'step,t_s,dt_s,demag_solves,demag_iterations,demag_residual,accepted\\n'\n"
            "        '0,0.0,1e-13,1,12,2.5e-11,false\\n'\n"
            "        f'4,{until},1e-13,1,7,4.2e-12,true\\n'\n"
            "        f'4,{until},1e-13,0,99,9.9e-9,false\\n',\n"
            "        encoding='utf-8',\n"
            "    )\n"
            "att = {\n"
            "    'schema': 'fullmag.run_artifact_attestation.v1',\n"
            "    'status': 'completed',\n"
            "    'exit_code': 0,\n"
            "    'run_id': run_id,\n"
            "    'metadata_relative_path': 'artifacts/metadata.json',\n"
            "    'metadata_sha256': hashlib.sha256(meta_bytes).hexdigest(),\n"
            "}\n"
            "(out_dir / '.fullmag-run-artifacts.v1.json').write_text(json.dumps(att), encoding='utf-8')\n"
            "print(json.dumps({'status': 'completed', 'workspace_dir': str(out_dir), 'artifact_dir': str(art_dir)}))\n",
            encoding="utf-8",
        )
        fake_bin.chmod(fake_bin.stat().st_mode | stat.S_IEXEC)

        te_cls = type("TimeEvolution", (), {})
        prob = PicklableNativeProblem(study=None, backend="fem", device="cpu", precision="double")
        # Use picklable SimpleNamespace with dynamics to identify TimeEvolution cleanly
        prob.study = SimpleNamespace(kind="time_evolution", until=1.0e-11)

        bin_out = self.root / "bin_poisson_out"
        with patch.dict(os.environ, {"FULLMAG_BIN": str(fake_bin)}, clear=True):
            exec_path = harness.execute_captured_study(
                fm_module=SimpleNamespace(Problem=PicklableNativeProblem),
                captured_stages=[SimpleNamespace(stage_id="te_bin", problem=prob, default_until_seconds=1.0e-11)],
                workspace_problem=None,
                script_globals={},
                out_dir=bin_out,
                spec={
                    "discretization": "fem",
                    "device": "cpu",
                    "precision": "double",
                    "energy_conservation_spec": {
                        "max_abs_drift_j": 5.0e-24,
                        "v_mag_m3": 64.0e-24,
                    },
                },
            )
        _ = te_cls
        exec_doc = json.loads(exec_path.read_text(encoding="utf-8"))
        obs = json.loads((bin_out / "observables.json").read_text(encoding="utf-8"))
        series = json.loads((bin_out / "series.json").read_text(encoding="utf-8"))

        self.assertEqual(exec_doc["fidelity_status"], "verified")
        self.assertEqual(obs["poisson_iterations_final"], 7)
        self.assertAlmostEqual(obs["poisson_final_residual_final"], 4.2e-12, places=20)
        self.assertEqual(series["channels"]["poisson_iterations"]["values"], [12.0, 7.0])
        self.assertEqual(series["channels"]["poisson_final_residual"]["values"], [2.5e-11, 4.2e-12])

        # Case B: solver_steps.csv starts at step=1 while scalars.csv includes initial step=0
        bin_out_step1 = self.root / "bin_poisson_step1_out"
        with patch.dict(os.environ, {"FULLMAG_BIN": str(fake_bin), "FAKE_OMIT_SOLVER_STEP0": "1"}, clear=True):
            harness.execute_captured_study(
                fm_module=SimpleNamespace(Problem=PicklableNativeProblem),
                captured_stages=[SimpleNamespace(stage_id="te_bin", problem=prob, default_until_seconds=1.0e-11)],
                workspace_problem=None,
                script_globals={},
                out_dir=bin_out_step1,
                spec={"discretization": "fem", "device": "cpu", "precision": "double"},
            )
        series_step1 = json.loads((bin_out_step1 / "series.json").read_text(encoding="utf-8"))
        self.assertEqual(series_step1["channels"]["poisson_iterations"]["values"], [0.0, 10.0, 7.0])
        self.assertEqual(series_step1["channels"]["poisson_final_residual"]["values"], [0.0, 1.8e-11, 4.2e-12])

        bnd = series["stage_boundaries"][0]
        self.assertEqual(bnd["discretization"], "fem")
        self.assertEqual(bnd["device"], "cpu")
        self.assertEqual(bnd["precision"], "double")
        self.assertEqual(bnd["sample_count"], 2)
        self.assertEqual(bnd["e_total_samples"], [2.400000e-18, 2.400001e-18])
        self.assertEqual(bnd["model"]["alpha"], 0.0)
        self.assertEqual(bnd["model"]["temperature_K"], 0.0)
        self.assertFalse(bnd["model"]["time_dependent_drive"])
        self.assertFalse(bnd["model"]["spin_driven"])
        self.assertTrue(bnd["model"]["precessional"])

        # Worker-side max_abs_drift_j and require_damped_reference_stage enforcement
        ev_abs_fail = harness.extract_parametric_energy_conservation(
            stage_model={"alpha": 0.0, "time_dependent_drive": False, "spin_driven": False, "temperature_K": 0.0},
            e_start=2.400000e-18,
            e_end=2.400010e-18,
            ms_max=800e3,
            v_mag=64e-24,
            max_abs_drift_j=2.0e-24,
        )
        self.assertFalse(ev_abs_fail["passed"])

        ev_req_damped_fail = harness.extract_parametric_energy_conservation(
            stage_model={"alpha": 0.0, "time_dependent_drive": False, "spin_driven": False, "temperature_K": 0.0},
            e_start=2.400000e-18,
            e_end=2.400001e-18,
            ms_max=800e3,
            v_mag=64e-24,
            require_damped_reference_stage=True,
        )
        self.assertFalse(ev_req_damped_fail["passed"])


if __name__ == "__main__":
    unittest.main()
