from __future__ import annotations

import ast
import hashlib
import json
from pathlib import Path

import numpy as np
import pytest

from examples.validation._fem_autonomous_2c_gpu import (
    require_2c_floquet_engine,
    require_2c_gpu_autonomous_execution,
    require_2c_gpu_hill_execution,
)


REPO_ROOT = Path(__file__).resolve().parents[3]
DEVICE_UUID = "0123456789abcdef0123456789abcdef"


def _execution(executor: str, *, demag: bool, linear_solve_count: int) -> dict:
    if executor == "mfem_cuda_autonomous_orbit_hbm_v1":
        solver, solver_execution = "cusolverDnDgetrf_getrs", "cuda"
    else:
        solver, solver_execution = "cusolverDnXgeev", "cuda_with_host_workspace"
    requested = {"device": "gpu", "precision": "double", "mode": "strict"}
    resolved = {
        "backend": "fem",
        "device": "gpu",
        "precision": "double",
        "executor": executor,
        "linear_solver": solver,
        "linear_solver_execution": solver_execution,
        "host_solver_fallback": False,
        "device_ordinal": 0,
        "compute_capability": [8, 6],
        "device_uuid": DEVICE_UUID,
        "fallback": None,
    }
    if demag:
        requested.update(
            demag_solver="CG",
            demag_preconditioner="AMG",
            demag_relative_tolerance=1.0e-12,
            demag_has_absolute_tolerance=False,
            demag_absolute_tolerance=None,
            demag_max_iterations=1000,
        )
        resolved.update(
            poisson_solver="cusolverDnDgetrf_getrs",
            poisson_solver_execution="cuda",
            poisson_solver_kind="dense_direct",
            poisson_requested_policy_honored=False,
            poisson_rhs_count=6,
            poisson_max_relative_residual=1.0e-10,
            poisson_residual_tolerance=1.0e-8,
        )
    else:
        resolved.update(
            poisson_solver=None,
            poisson_solver_execution="none",
            poisson_solver_kind="none",
            poisson_requested_policy_honored=True,
            poisson_rhs_count=0,
            poisson_max_relative_residual=0.0,
            poisson_residual_tolerance=0.0,
        )
    result = {
        "requested_execution": requested,
        "resolved_execution": resolved,
        "receipt": {
            "abi_version": 1,
            "struct_size": 128,
            "precision": "double",
            "compute_major": 8,
            "compute_minor": 6,
            "device_ordinal": 0,
            "device_uuid": DEVICE_UUID,
            "kernel_count": 1,
            "linear_solve_count": linear_solve_count,
            "h2d_bytes": 0,
            "d2h_bytes": 0,
            "peak_workspace_bytes": 0,
            "fallback_count": 0,
            "preparation_seconds": 0.0,
            "assembly_seconds": 0.0,
            "iteration_seconds": 0.0,
            "linear_solve_seconds": 0.0,
            "total_seconds": 1.0,
        },
    }
    if executor == "mfem_cuda_autonomous_orbit_hbm_v1":
        result["host_point_publication"] = {"point_count": 1, "wall_seconds": 0.3}
    return result


def test_2c_gpu_examples_are_self_contained_and_match_cpu_problem_ir():
    import fullmag as fm

    stems = (
        "fem_autonomous_2c_cpp_fold",
        "fem_autonomous_2c_cpp_tilted",
        "fem_autonomous_2c_cpp_gradient",
        "fem_autonomous_2c_cpp_demag",
        "fem_autonomous_2c_sot",
    )
    for stem in stems:
        cpu_path = REPO_ROOT / "examples/validation" / f"{stem}.py"
        gpu_path = REPO_ROOT / "examples/validation" / f"{stem}_gpu.py"
        tree = ast.parse(gpu_path.read_text(encoding="utf-8"), filename=str(gpu_path))
        imports = {
            alias.name.split(".")[0]
            for node in ast.walk(tree) if isinstance(node, ast.Import)
            for alias in node.names
        }
        imports.update(
            node.module.split(".")[0]
            for node in ast.walk(tree) if isinstance(node, ast.ImportFrom) and node.module
        )
        assert "runpy" not in imports

        cpu = fm.load_problem_from_script(cpu_path, lightweight_assets=True)
        gpu = fm.load_problem_from_script(gpu_path, lightweight_assets=True)
        assert len(cpu.stages) == len(gpu.stages)
        for cpu_stage, gpu_stage in zip(cpu.stages, gpu.stages, strict=True):
            cpu_ir = cpu_stage.to_ir(
                requested_backend="fem", execution_mode="strict", execution_precision="double",
                include_geometry_assets=False, script_source=cpu.script_source,
            )
            gpu_ir = gpu_stage.to_ir(
                requested_backend="fem", execution_mode="strict", execution_precision="double",
                include_geometry_assets=False, script_source=gpu.script_source,
            )
            cpu_selection = cpu_ir["problem_meta"]["runtime_metadata"]["runtime_selection"]
            gpu_selection = gpu_ir["problem_meta"]["runtime_metadata"]["runtime_selection"]
            assert cpu_selection["device"] == "cpu"
            assert gpu_selection["device"] == "gpu"
            assert gpu_selection["execution_precision"] == "double"
            assert gpu_selection["execution_mode"] == "strict"
            for ir, selection in ((cpu_ir, cpu_selection), (gpu_ir, gpu_selection)):
                selection["device"] = "same-physical-study"
                metadata = ir["problem_meta"]
                metadata.pop("script_source", None)
                metadata.pop("source_hash", None)
                metadata.pop("runtime_metadata", None)
            assert cpu_ir == gpu_ir


def test_2c_gpu_hill_manifest_requires_the_dc_gpu_engine():
    manifest = {
        "engine": "mfem_cuda_dc_fourier_hill_v1",
        "requested_device": "gpu",
        "resolved_backend": "fem",
        "resolved_device": "gpu",
        "resolved_precision": "double",
    }
    require_2c_floquet_engine(manifest, expected_device="gpu")
    manifest["engine"] = "fem_cpu_llgs_fourier_hill"
    with pytest.raises(ValueError, match="Hill engine"):
        require_2c_floquet_engine(manifest, expected_device="gpu")
    manifest["engine"] = "mfem_cuda_dc_fourier_hill_v1"
    manifest["requested_device"] = "cpu"
    with pytest.raises(ValueError, match="requested GPU"):
        require_2c_floquet_engine(manifest, expected_device="gpu")


def test_2c_gpu_floquet_manifest_keeps_the_strict_cpu_default():
    manifest = {
        "engine": "fem_cpu_llgs_fourier_hill",
        "resolved_backend": "fem",
        "resolved_device": "cpu",
        "resolved_precision": "double",
    }
    require_2c_floquet_engine(manifest, expected_device="cpu")
    manifest["resolved_device"] = "gpu"
    with pytest.raises(ValueError):
        require_2c_floquet_engine(manifest, expected_device="cpu")


@pytest.mark.parametrize(
    "change",
    [
        {},
        {"host_point_publication": None},
        {"host_point_publication": []},
        {"host_point_publication": {"point_count": 1}},
        {"host_point_publication": {"wall_seconds": 0.1}},
        *[
            {"host_point_publication": {"point_count": count, "wall_seconds": 0.1}}
            for count in (True, 1.0, 0, 23)
        ],
        *[
            {"host_point_publication": {"point_count": 1, "wall_seconds": elapsed}}
            for elapsed in (False, None, "0.5", -1.0, 1.01, float("nan"), float("inf"))
        ],
    ],
)
def test_completed_autonomous_execution_requires_bound_publication_time(change):
    execution = _execution("mfem_cuda_autonomous_orbit_hbm_v1", demag=False, linear_solve_count=0)
    execution.pop("host_point_publication")
    execution.update(change)
    with pytest.raises(ValueError, match="publication"):
        require_2c_gpu_autonomous_execution({"execution": execution}, demag=False, point_count=1)


@pytest.mark.parametrize("elapsed", [0.0, 0.4, 1.0])
def test_publication_is_timed_within_the_single_native_call(elapsed):
    execution = _execution("mfem_cuda_autonomous_orbit_hbm_v1", demag=False, linear_solve_count=1)
    execution["host_point_publication"] = {"point_count": 18, "wall_seconds": elapsed}
    require_2c_gpu_autonomous_execution({"execution": execution}, demag=False, point_count=18)
    with pytest.raises(ValueError, match="publication"):
        require_2c_gpu_autonomous_execution({"execution": execution}, demag=False, point_count=1)


def test_2c_gpu_demag_poisson_is_linked_to_real_dense_double_solve():
    execution = _execution("mfem_cuda_autonomous_orbit_hbm_v1", demag=True, linear_solve_count=10)
    payload = {
        "requested_device": "gpu",
        "resolved_backend": "fem",
        "resolved_device": "gpu",
        "resolved_precision": "double",
        "execution": execution,
    }
    require_2c_gpu_autonomous_execution(payload, demag=True, point_count=1)
    execution["resolved_execution"]["poisson_solver"] = "CG"
    with pytest.raises(ValueError, match="Poisson solver"):
        require_2c_gpu_autonomous_execution(payload, demag=True, point_count=1)


def test_2c_gpu_demag_branch_requires_solver_count_to_cover_poisson_rhs():
    payload = {
        "execution": _execution("mfem_cuda_autonomous_orbit_hbm_v1", demag=True, linear_solve_count=5)
    }
    with pytest.raises(ValueError, match="linear solve count"):
        require_2c_gpu_autonomous_execution(payload, demag=True, point_count=1)


def test_2c_gpu_autonomous_execution_rejects_a_cpu_resolved_lane():
    payload = {
        "requested_device": "gpu",
        "resolved_backend": "fem",
        "resolved_device": "gpu",
        "resolved_precision": "double",
        "execution": _execution(
            "mfem_cuda_autonomous_orbit_hbm_v1", demag=False, linear_solve_count=0
        ),
    }
    payload["execution"]["resolved_execution"]["device"] = "cpu"
    with pytest.raises(ValueError, match="different backend, device, or precision"):
        require_2c_gpu_autonomous_execution(payload, demag=False, point_count=1)


def test_2c_gpu_no_demag_never_claims_a_poisson_solver():
    payload = {
        "execution": _execution("mfem_cuda_autonomous_orbit_hbm_v1", demag=False, linear_solve_count=0)
    }
    require_2c_gpu_autonomous_execution(payload, demag=False, point_count=1)
    payload["execution"]["resolved_execution"]["poisson_solver"] = "cusolverDnDgetrf_getrs"
    with pytest.raises(ValueError, match="unexpected GPU Poisson execution"):
        require_2c_gpu_autonomous_execution(payload, demag=False, point_count=1)


def test_2c_gpu_demag_hill_requires_exact_p1_rhs_count_and_two_xgeev_solves():
    field_evaluations = 33 * (1 + 2 * 4)
    payload = {
        "analysis": {
            "operator_phase_count": 33,
            "active_node_count": 4,
            "field_evaluations": field_evaluations,
        },
        "execution": _execution(
            "mfem_cuda_dc_fourier_hill_v1",
            demag=True,
            linear_solve_count=2 + field_evaluations,
        ),
    }
    payload["execution"]["resolved_execution"]["poisson_rhs_count"] = field_evaluations
    require_2c_gpu_hill_execution(payload, demag=True)
    payload["execution"]["receipt"]["linear_solve_count"] -= 1
    with pytest.raises(ValueError, match="linear solve count"):
        require_2c_gpu_hill_execution(payload, demag=True)
    payload["execution"]["receipt"]["linear_solve_count"] += 1
    payload["execution"]["resolved_execution"]["poisson_rhs_count"] -= 1
    with pytest.raises(ValueError, match="Poisson RHS count"):
        require_2c_gpu_hill_execution(payload, demag=True)


def test_2c_gpu_no_demag_hill_keeps_two_xgeev_solves_and_zero_poisson_rhs():
    field_evaluations = 33 * (1 + 2 * 4)
    payload = {
        "analysis": {
            "operator_phase_count": 33,
            "active_node_count": 4,
            "field_evaluations": field_evaluations,
        },
        "execution": _execution(
            "mfem_cuda_dc_fourier_hill_v1", demag=False, linear_solve_count=2
        ),
    }
    require_2c_gpu_hill_execution(payload, demag=False)
    payload["execution"]["resolved_execution"]["poisson_rhs_count"] = 1
    with pytest.raises(ValueError, match="unexpected GPU Poisson execution"):
        require_2c_gpu_hill_execution(payload, demag=False)


@pytest.mark.parametrize("mutation", ["policy", "residual", "rhs_count", "fallback", "abi"])
def test_2c_gpu_demag_mutations_fail_closed(mutation):
    payload = {
        "execution": _execution("mfem_cuda_autonomous_orbit_hbm_v1", demag=True, linear_solve_count=10)
    }
    execution = payload["execution"]
    if mutation == "policy":
        execution["requested_execution"]["demag_solver"] = "GMRES"
    elif mutation == "residual":
        execution["resolved_execution"]["poisson_max_relative_residual"] = 1.1e-8
    elif mutation == "rhs_count":
        execution["receipt"]["linear_solve_count"] = 5
    elif mutation == "fallback":
        execution["receipt"]["fallback_count"] = 1
    else:
        execution["receipt"]["struct_size"] = 120
    with pytest.raises(ValueError):
        require_2c_gpu_autonomous_execution(payload, demag=True, point_count=1)


def _floquet_run(tmp_path, monkeypatch):
    from examples.validation import check_fem_autonomous_2c_floquet as checker

    folder = tmp_path / "sot_gpu.zarr"
    store = folder / "stages/stage_00_sot_anchor/nonlinear_auto_oscillator.zarr"
    store.mkdir(parents=True)
    physics_sha = "b" * 64
    current = -3.0e11
    omega = 7.0e9
    phase_digest = "c" * 64
    parameters = {"harmonics": 1, "output_phase_count": 32}
    source_info = {
        "active_stage_id": "sot_anchor",
        "resolved_physics_sha256": physics_sha,
        "resolved_backend": "fem",
        "resolved_device": "gpu",
        "resolved_precision": "double",
        "parameters": parameters,
        "execution": _execution(
            "mfem_cuda_autonomous_orbit_hbm_v1", demag=False, linear_solve_count=0
        ),
    }
    source_manifest_bytes = json.dumps(
        {"schema_version": "fullmag.autonomous_orbit.v1", "point_count": 1, "provenance": source_info},
        separators=(",", ":"),
    ).encode()
    (store / "auto_oscillator_manifest.json").write_bytes(source_manifest_bytes)
    (store / "resolved_fem_orbit_plan.json").write_text("{}", encoding="utf-8")
    point = {
        "index": 0,
        "angular_frequency_rad_s": omega,
        "current_density_a_per_m2": current,
        "phase_samples_sha256": phase_digest,
        "relative_llgs_residual": 1.0e-12,
    }
    point_line = json.dumps(point, separators=(",", ":")).encode() + b"\n"
    (store / "points.jsonl").write_bytes(point_line)

    record = {
        "source_point_index": 0,
        "source_current_density_a_per_m2": current,
        "dc_torque_linearized": True,
        "source_phase_samples_sha256": phase_digest,
        "source_point_certificate_sha256": hashlib.sha256(point_line).hexdigest(),
        "source_angular_frequency_rad_s": omega,
        "pump_angular_frequency_rad_s": omega,
        "source_relative_llgs_residual": 1.0e-12,
        "modulation_q_rad_per_m": [0.0, 0.0, 0.0],
        "fixed_pump_phase_rad": None,
        "pump_rf_cos_a_per_m": [0.0, 0.0, 0.0],
        "pump_rf_sin_a_per_m": [0.0, 0.0, 0.0],
        "source_mesh_topology_fingerprint_v6": "mesh-2c-test",
        "analysis": {},
        "execution": _execution(
            "mfem_cuda_dc_fourier_hill_v1", demag=False, linear_solve_count=2
        ),
    }
    floquet_manifest = {
        "state": "completed",
        "failure": None,
        "engine": "mfem_cuda_dc_fourier_hill_v1",
        "requested_device": "gpu",
        "source_orbit_kind": "auto_oscillator",
        "resolved_backend": "fem",
        "resolved_device": "gpu",
        "resolved_precision": "double",
        "goldstone_policy": "autonomous_source_only",
        "source_physics_sha256": physics_sha,
        "source_orbit_stage_id": "sot_anchor",
        "source_orbit_parameters": parameters,
        "source_orbit_manifest_sha256": hashlib.sha256(source_manifest_bytes).hexdigest(),
        "source_mesh_topology_fingerprint_v6": "mesh-2c-test",
        "sample_count": 1,
        "parameters": {"modulation_q_grid": [[0.0, 0.0, 0.0]]},
    }
    artifact = folder / "artifacts/floquet_stability"
    artifact.mkdir(parents=True)
    (artifact / "manifest.json").write_text(json.dumps(floquet_manifest), encoding="utf-8")
    (artifact / "spectra.jsonl").write_text(json.dumps(record) + "\n", encoding="utf-8")

    monkeypatch.setattr(
        checker.llgs,
        "check_plan",
        lambda plan, info: (np.array([True]), None, np.zeros((1, 1)), np.array([4.0e4]), False, False, current, 0.0),
    )
    monkeypatch.setattr(checker.llgs, "read_frames", lambda *args: np.tile([[[0.0, 0.0, 1.0]]], (32, 1, 1)))
    monkeypatch.setattr(checker, "check_2c_hill_certificate", lambda *args, **kwargs: None)
    monkeypatch.setattr(
        checker,
        "reference_spectrum",
        lambda *args: (omega, np.ones(8, dtype=complex), 0.0, 0.0),
    )
    monkeypatch.setattr(
        checker,
        "compare_spectrum",
        lambda *args: {
            "phase_error": 0.0,
            "multiplier_error": 0.0,
            "transverse_radius": 0.9,
            "reference_transverse_radius": 0.9,
            "transverse_growth_per_s": -1.0,
        },
    )
    return checker, folder, floquet_manifest, record


def test_2c_floquet_checker_binds_dc_point_source_and_gpu_identity(tmp_path, monkeypatch):
    checker, folder, _, _ = _floquet_run(tmp_path, monkeypatch)
    result = checker.check_2c_floquet(folder, check_source=False, expected_device="gpu")
    assert result["points"][0]["current_density_a_per_m2"] == -3.0e11
    assert result["max_multiplier_error"] == 0.0


@pytest.mark.parametrize("mutation", ["engine", "current", "dc", "source_pin", "device_identity"])
def test_2c_floquet_checker_rejects_gpu_source_and_dc_identity_substitutions(
    tmp_path, monkeypatch, mutation
):
    checker, folder, manifest, record = _floquet_run(tmp_path, monkeypatch)
    if mutation == "engine":
        manifest["engine"] = "fem_cpu_llgs_fourier_hill"
        (folder / "artifacts/floquet_stability/manifest.json").write_text(json.dumps(manifest))
    elif mutation == "source_pin":
        manifest["source_orbit_manifest_sha256"] = "0" * 64
        (folder / "artifacts/floquet_stability/manifest.json").write_text(json.dumps(manifest))
    else:
        if mutation == "current":
            record["source_current_density_a_per_m2"] += 1.0
        elif mutation == "dc":
            record["dc_torque_linearized"] = False
        else:
            foreign = "a" * 32
            record["execution"]["resolved_execution"]["device_uuid"] = foreign
            record["execution"]["receipt"]["device_uuid"] = foreign
        (folder / "artifacts/floquet_stability/spectra.jsonl").write_text(
            json.dumps(record) + "\n", encoding="utf-8"
        )
    with pytest.raises(ValueError):
        checker.check_2c_floquet(folder, check_source=False, expected_device="gpu")
