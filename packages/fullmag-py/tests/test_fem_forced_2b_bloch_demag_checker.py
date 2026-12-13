from __future__ import annotations

import hashlib
import json
import math
from pathlib import Path

import numpy as np
import pytest

from examples.validation.check_fem_forced_2b_bloch_demag import (
    AEX_J_PER_M,
    ALPHA,
    BIAS_B_T,
    CELL_LENGTH_M,
    ELEMENT_SIZE_M,
    MAGNETIC_WIDTH_M,
    MS_A_PER_M,
    QX_RAD_PER_M,
    REFERENCE_MULTIPLIERS,
    RF_COS_A_PER_M,
    RF_SIN_A_PER_M,
    check_bloch_demag,
)


def _gpu_execution(
    executor: str,
    *,
    linear_solve_count: int,
    poisson_solver: str | list[str] | None = None,
    poisson_rhs_count: int = 0,
) -> dict:
    device_uuid = "0123456789abcdef0123456789abcdef"
    if executor == "mfem_cuda_driven_orbit_hbm_v1":
        linear_solver = "cusolverDnDgetrf_getrs"
        linear_solver_execution = "cuda"
    else:
        linear_solver = "cusolverDnXgeev"
        linear_solver_execution = "cuda_with_host_workspace"
    requested = {"device": "gpu", "precision": "double", "mode": "strict"}
    resolved = {
        "backend": "fem",
        "device": "gpu",
        "precision": "double",
        "executor": executor,
        "linear_solver": linear_solver,
        "linear_solver_execution": linear_solver_execution,
        "host_solver_fallback": False,
        "device_ordinal": 0,
        "compute_capability": [8, 6],
        "device_uuid": device_uuid,
        "fallback": None,
    }
    if poisson_solver is not None:
        requested.update(
            {
                "demag_solver": "CG",
                "demag_preconditioner": "AMG",
                "demag_relative_tolerance": 1.0e-12,
                "demag_has_absolute_tolerance": False,
                "demag_absolute_tolerance": None,
                "demag_max_iterations": 1000,
            }
        )
        resolved.update(
            {
                "poisson_solver": poisson_solver,
                "poisson_solver_execution": "cuda",
                "poisson_solver_kind": "dense_direct",
                "poisson_requested_policy_honored": False,
                "poisson_residual_tolerance": 1.0e-8,
                "poisson_rhs_count": poisson_rhs_count,
                "poisson_max_relative_residual": 1.0e-10,
            }
        )
    return {
        "requested_execution": requested,
        "resolved_execution": resolved,
        "receipt": {
            "abi_version": 1,
            "struct_size": 128,
            "precision": "double",
            "compute_major": 8,
            "compute_minor": 6,
            "device_ordinal": 0,
            "device_uuid": device_uuid,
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


def _write_fixture(
    root: Path,
    *,
    high_q_radius: float = 0.894639255042,
    saturation_magnetization: float = MS_A_PER_M,
    device: str = "cpu",
) -> tuple[Path, Path]:
    artifact = root / "floquet_stability"
    artifact.mkdir()
    source_stage = root / "source_stage"
    store = source_stage / "nonlinear_frc.zarr"
    source_field = store / "stages/stage_0000_orbit/fields/m"
    source_field.mkdir(parents=True)

    body_half = (CELL_LENGTH_M / 2.0, MAGNETIC_WIDTH_M / 2.0, MAGNETIC_WIDTH_M / 2.0)
    air_half = (CELL_LENGTH_M / 2.0, MAGNETIC_WIDTH_M / 2.0 + 8.0e-9, MAGNETIC_WIDTH_M / 2.0 + 8.0e-9)
    magnetic_nodes = [
        [sx * body_half[0], sy * body_half[1], sz * body_half[2]]
        for sx in (-1.0, 1.0)
        for sy in (-1.0, 1.0)
        for sz in (-1.0, 1.0)
    ]
    magnetic_nodes.extend(
        [(-15 + 6 * (index % 6)) * 1.0e-9,
         (-2 + 2 * ((index // 6) % 3)) * 1.0e-9,
         (-2 + 2 * ((index // 18) % 3)) * 1.0e-9]
        for index in range(22)
    )
    airbox_corners = [
        [sx * air_half[0], sy * air_half[1], sz * air_half[2]]
        for sx in (-1.0, 1.0)
        for sy in (-1.0, 1.0)
        for sz in (-1.0, 1.0)
    ]
    remaining_nodes = [[0.0, (index % 2) * 1.0e-9, (index % 3) * 1.0e-9] for index in range(28)]
    nodes = magnetic_nodes + airbox_corners + remaining_nodes
    magnetic_cells = [
        [((index * 3 + offset) % 30) for offset in range(4)]
        for index in range(60)
    ]
    airbox_cells = [[30, 31, 32, 33] for _ in range(160)]
    mesh_cells = magnetic_cells + airbox_cells
    connectivity = [node for cell in mesh_cells for node in cell]
    offsets = list(range(0, len(connectivity) + 1, 4))
    plan = {
        "fe_order": 1,
        "hmax": ELEMENT_SIZE_M,
        "precision": "double",
        "enable_exchange": True,
        "demag_realization": "poisson_dirichlet",
        "enable_demag": True,
        "gyromagnetic_ratio": 2.211e5,
        "external_field": [0.0, 0.0, BIAS_B_T / (4.0e-7 * math.pi)],
        "material": {
            "saturation_magnetisation": saturation_magnetization,
            "exchange_stiffness": AEX_J_PER_M,
            "damping": ALPHA,
        },
        "mesh": {
            "nodes": nodes,
            "element_markers": [1] * 60 + [0] * 160,
            "cells": {"types": ["tet4"] * 220, "offsets": offsets, "nodes": connectivity},
            "periodic_boundary_pairs": [
                {"pair_id": "x_faces", "axis_hint": "x", "marker_a": a, "marker_b": b,
                 "translation": [CELL_LENGTH_M, 0.0, 0.0]}
                for a, b in ((100, 101), (102, 103))
            ],
            "facets": {"nodes": [0, 1, 2, 4, 5, 6, 30, 31, 32, 34, 35, 36]},
            "boundary_markers": [100, 101, 102, 103],
        },
    }
    plan_bytes = json.dumps(plan, sort_keys=True, separators=(",", ":")).encode()
    (store / "resolved_fem_orbit_plan.json").write_bytes(plan_bytes)
    physics_sha = "c" * 64 if saturation_magnetization == MS_A_PER_M else "d" * 64
    point = {
        "index": 0,
        "angular_frequency_rad_s": math.tau * 13.9e9,
        "relative_llg_residual": 1.0e-10,
        "field_array": "stages/stage_0000_orbit/fields/m",
    }
    provenance = {
        "schema_version": "fullmag.nonlinear_spin_wave_orbit.v1",
        "method": "hbm_s2",
        "active_stage_id": "frc",
        "resolved_plan_descriptor": "resolved_fem_orbit_plan.json",
        "resolved_plan_sha256": hashlib.sha256(plan_bytes).hexdigest(),
        "resolved_physics_sha256": physics_sha,
        "resolved_backend": "fem",
        "requested_device": device,
        "resolved_device": device,
        "resolved_precision": "double",
        "laboratory_rf_cos_a_per_m": RF_COS_A_PER_M,
        "laboratory_rf_sin_a_per_m": RF_SIN_A_PER_M,
        "node_count": len(nodes),
        "parameters": {
            "method": "hbm_s2",
            "regime": "driven_frc",
            "harmonics": 3,
            "phase_samples": 17,
            "validation_samples": 35,
            "output_phase_count": 32,
            "driven_response": {
                "frequency_start_hz": 13.9e9,
                "frequency_stop_hz": 14.0e9,
            },
        },
    }
    if device == "gpu":
        provenance["execution"] = _gpu_execution(
            "mfem_cuda_driven_orbit_hbm_v1",
            linear_solve_count=1,
            poisson_solver="cusolverDnDgetrf_getrs",
            poisson_rhs_count=1,
        )
    source_manifest_bytes = json.dumps(
        {
            "schema_version": "fullmag.driven_frc.v1",
            "state": "completed",
            "point_count": 1,
            "points": "points.jsonl",
            "provenance": provenance,
        }
    ).encode()
    (store / "frc_manifest.json").write_bytes(source_manifest_bytes)
    attributes = {
        "schema_version": "fullmag.stage_autosave.v1",
        "target": "nonlinear_frc",
        "provenance": {key: value for key, value in provenance.items() if key != "execution"},
    }
    (store / ".zattrs").write_text(json.dumps(attributes))
    (source_field.parents[1] / "manifest.json").write_text(json.dumps({
        **attributes, "stage_index": 0, "stage_id": "orbit",
        "field_sample_count": 32, "complete": True,
    }))
    array_meta = {
        "zarr_format": 2,
        "shape": [32, 3 * len(nodes)],
        "chunks": [1, 3 * len(nodes)],
        "dtype": "<f8",
        "order": "C",
        "compressor": None,
        "filters": None,
    }
    (source_field / ".zarray").write_text(json.dumps(array_meta), encoding="utf-8")
    state = np.zeros((len(nodes), 3), dtype="<f8")
    state[:len(magnetic_nodes), 2] = 1.0
    phase_sample = state.tobytes()
    for phase in range(32):
        (source_field / f"{phase}.0").write_bytes(phase_sample)
    phase_digest = hashlib.sha256(phase_sample * 32).hexdigest()
    point["phase_samples_sha256"] = phase_digest
    point_line = json.dumps(point, separators=(",", ":")).encode() + b"\n"
    (store / "points.jsonl").write_bytes(point_line)
    point_digest = hashlib.sha256(point_line).hexdigest()

    q_radius = {
        0.0: 0.917244672217,
        1.0e2: 0.917244672233,
        QX_RAD_PER_M: high_q_radius,
        -QX_RAD_PER_M: high_q_radius,
    }
    records = []
    for q, radius in q_radius.items():
        spectrum = np.asarray(REFERENCE_MULTIPLIERS[q], dtype=float)
        spectrum *= radius / max(np.linalg.norm(spectrum, axis=1))
        values = spectrum[:, 0] + 1j * spectrum[:, 1]
        exponents = np.log(values) * 13.9e9
        records.append(
            {
                "source_point_index": 0,
                "source_point_certificate_sha256": point_digest,
                "source_phase_samples_sha256": phase_digest,
                "pump_angular_frequency_rad_s": point["angular_frequency_rad_s"],
                "pump_rf_cos_a_per_m": RF_COS_A_PER_M,
                "pump_rf_sin_a_per_m": RF_SIN_A_PER_M,
                "source_mesh_topology_fingerprint_v6": "mesh-v1",
                "modulation_q_rad_per_m": [q, 0.0, 0.0],
                "spatial_bloch_demag": None if q == 0.0 else "source_dirichlet_poisson",
                "analysis": {
                    "max_backward_error": 0.0,
                    "spectrum_refinement_relative_error": 0.0,
                    "goldstone_multiplier_distance": None,
                    "multipliers": spectrum.tolist(),
                    "exponents_per_s": [[z.real, z.imag] for z in exponents],
                    "max_growth_per_s": float(max(exponents.real)),
                    "growth_sign_resolution_per_s": math.tau * 13.9e9 * 1.0e-8,
                    "leading_exponent_sign": "negative",
                    "orbit_relative_gilbert_residual": 0.0,
                    "maximum_outer_harmonic_fraction": 0.0,
                    "replica_shift_relative_error": 0.0,
                    "hill_harmonics": 3,
                    "refinement_hill_harmonics": 4,
                    "active_node_count": 30,
                    "operator_phase_count": 33,
                    "complex_matrix_dimension": 450,
                    "field_evaluations": 33 * (1 + 4 * 25) if device == "cpu" else 33 * (1 + 2 * 25),
                },
            }
        )
        if device == "gpu":
            solves = 2 + (3333 if q == 0.0 else 1683)
            records[-1]["execution"] = _gpu_execution(
                "mfem_cuda_periodic_fourier_hill_v1",
                linear_solve_count=solves,
                poisson_solver=(
                    "cusolverDnDgetrf_getrs" if q == 0.0
                    else ["cusolverDnDgetrf_getrs", "cusolverDnZgetrf_getrs"]
                ),
                poisson_rhs_count=3333 if q == 0.0 else 1683,
            )
    manifest = {
        "schema_version": "fullmag.floquet_stability.v1",
        "state": "completed",
        "sample_count": 4,
        "source_orbit_stage_id": "frc",
        "source_orbit_kind": "periodic_driven_frc_2b",
        "source_physics_sha256": physics_sha,
        "source_mesh_topology_fingerprint_v6": "mesh-v1",
        "resolved_backend": "fem",
        "requested_device": device,
        "resolved_device": device,
        "resolved_precision": "double",
        "engine": (
            "mfem_cuda_periodic_fourier_hill_v1"
            if device == "gpu"
            else "fem_cpu_periodic_cell_driven_2b_fourier_hill"
        ),
        "fixed_pump_phase_rad": 0.0,
        "goldstone_policy": "not_applicable_for_driven_2b",
        "source_rf_cos_a_per_m": RF_COS_A_PER_M,
        "source_rf_sin_a_per_m": RF_SIN_A_PER_M,
        "parameters": {
            "arc_step_selector": [0],
            "modulation_q_grid": [[q, 0.0, 0.0] for q in q_radius],
        },
        "periodic_pairs": [
            {"pair_id": "x_faces", "axis_hint": "x", "marker_a": a, "marker_b": b,
             "translation_m": [CELL_LENGTH_M, 0.0, 0.0]}
            for a, b in ((102, 103), (100, 101))
        ],
    }
    if device == "gpu":
        manifest["source_orbit_manifest_sha256"] = hashlib.sha256(source_manifest_bytes).hexdigest()
    (artifact / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
    (artifact / "spectra.jsonl").write_text(
        "".join(json.dumps(record) + "\n" for record in records), encoding="utf-8"
    )
    return artifact, source_stage


def test_checker_accepts_the_bound_independent_spectral_radius_reference(tmp_path):
    artifact, source_stage = _write_fixture(tmp_path)

    result = check_bloch_demag(artifact, source_stage)

    assert result["absolute_reference_error"] == pytest.approx(0.0, abs=1e-12)
    assert result["conjugacy_error"] == 0.0
    assert result["maximum_multiplier_error"] < 1e-12
    assert result["gamma_limit_error"] < 5e-5


def test_checker_rejects_the_cpu_oracle_when_gpu_execution_is_required(tmp_path):
    artifact, source_stage = _write_fixture(tmp_path)

    with pytest.raises(ValueError, match="expected completed periodic driven FEM GPU"):
        check_bloch_demag(artifact, source_stage, expected_device="gpu")


def test_checker_accepts_gpu_receipts_pinned_to_the_source_branch(tmp_path):
    artifact, source_stage = _write_fixture(tmp_path, device="gpu")

    result = check_bloch_demag(artifact, source_stage, expected_device="gpu")

    assert result["absolute_reference_error"] == pytest.approx(0.0, abs=1e-12)
    assert result["maximum_multiplier_error"] < 1e-12


@pytest.mark.parametrize("field", ["device_uuid", "device_ordinal", "compute_capability"])
def test_checker_rejects_an_individually_valid_spectrum_from_another_gpu(tmp_path, field):
    artifact, source_stage = _write_fixture(tmp_path, device="gpu")
    spectra = artifact / "spectra.jsonl"
    rows = [json.loads(line) for line in spectra.read_text().splitlines()]
    execution = rows[-1]["execution"]
    resolved, receipt = execution["resolved_execution"], execution["receipt"]
    if field == "compute_capability":
        resolved[field] = [8, 9]
        receipt["compute_minor"] = 9
    else:
        resolved[field] = receipt[field] = "f" * 32 if field == "device_uuid" else 1
    spectra.write_text("".join(json.dumps(row) + "\n" for row in rows))
    with pytest.raises(ValueError, match="Hill GPU differs from the source orbit device"):
        check_bloch_demag(artifact, source_stage, expected_device="gpu")


def test_checker_rejects_mutated_gpu_receipts_and_unattested_analysis(tmp_path):
    artifact, source_stage = _write_fixture(tmp_path, device="gpu")
    spectra_path = artifact / "spectra.jsonl"
    rows = [json.loads(line) for line in spectra_path.read_text().splitlines()]

    rows[0]["execution"]["resolved_execution"]["device"] = "cpu"
    spectra_path.write_text("".join(json.dumps(row) + "\n" for row in rows))
    with pytest.raises(ValueError, match="resolved to a different backend, device, or precision"):
        check_bloch_demag(artifact, source_stage, expected_device="gpu")


@pytest.mark.parametrize(
    "fault",
    ["source_solver", "source_request", "gamma_solver", "complex_solver",
     "missing_base_solver", "poisson_count", "poisson_residual", "gamma_work"],
)
def test_checker_rejects_mutated_gpu_demag_execution_provenance(tmp_path, fault):
    artifact, source_stage = _write_fixture(tmp_path, device="gpu")
    frc_manifest_path = source_stage / "nonlinear_frc.zarr/frc_manifest.json"
    frc_manifest = json.loads(frc_manifest_path.read_text())
    spectra_path = artifact / "spectra.jsonl"
    records = [json.loads(line) for line in spectra_path.read_text().splitlines()]
    if fault == "source_solver":
        frc_manifest["provenance"]["execution"]["resolved_execution"]["poisson_solver"] = "cg"
        frc_manifest_path.write_text(json.dumps(frc_manifest))
    elif fault == "source_request":
        frc_manifest["provenance"]["execution"]["requested_execution"]["demag_solver"] = "GMRES"
        frc_manifest_path.write_text(json.dumps(frc_manifest))
    elif fault == "gamma_solver":
        records[0]["execution"]["resolved_execution"]["poisson_solver"] = "cusolverDnZgetrf_getrs"
        spectra_path.write_text("".join(json.dumps(row) + "\n" for row in records))
    elif fault in {"complex_solver", "missing_base_solver"}:
        records[1]["execution"]["resolved_execution"]["poisson_solver"] = (
            "cusolverDnDgetrf_getrs" if fault == "complex_solver" else "cusolverDnZgetrf_getrs"
        )
        spectra_path.write_text("".join(json.dumps(row) + "\n" for row in records))
    elif fault == "gamma_work":
        records[0]["execution"]["receipt"]["linear_solve_count"] -= 1
        spectra_path.write_text("".join(json.dumps(row) + "\n" for row in records))
    elif fault == "poisson_count":
        records[1]["execution"]["resolved_execution"]["poisson_rhs_count"] -= 1
        spectra_path.write_text("".join(json.dumps(row) + "\n" for row in records))
    else:
        records[1]["execution"]["resolved_execution"]["poisson_max_relative_residual"] = 1.1e-8
        spectra_path.write_text("".join(json.dumps(row) + "\n" for row in records))
    with pytest.raises(ValueError, match="GPU demag"):
        check_bloch_demag(artifact, source_stage, expected_device="gpu")


@pytest.mark.parametrize(
    "device,_operator_scale,mutated_radius",
    [
        (device, scale, radius)
        for device in ("cpu", "gpu")
        for scale, radius in [(0.0, 0.904512), (-1.0, 0.914505), (2.0, 0.884877)]
    ],
)
def test_checker_rejects_the_three_audited_demag_operator_scale_mutations(
    tmp_path, device, _operator_scale, mutated_radius
):
    artifact, source_stage = _write_fixture(
        tmp_path, high_q_radius=mutated_radius, device=device
    )

    with pytest.raises(ValueError) as exc_info:
        check_bloch_demag(artifact, source_stage, expected_device=device)
    assert "absolute demag reference mismatch" in str(exc_info.value), (
        f"operator scale {_operator_scale:g} failed for an unexpected reason: {exc_info.value}"
    )


def test_checker_is_bound_to_the_source_geometry_and_physics(tmp_path):
    artifact, source_stage = _write_fixture(tmp_path, saturation_magnetization=2.0 * MS_A_PER_M)

    with pytest.raises(ValueError, match="source plan material"):
        check_bloch_demag(artifact, source_stage)


def test_checker_rejects_a_source_point_off_the_exact_reference_frequency(tmp_path):
    artifact, source_stage = _write_fixture(tmp_path)
    points_path = source_stage / "nonlinear_frc.zarr/points.jsonl"
    point = json.loads(points_path.read_text(encoding="utf-8"))
    point["angular_frequency_rad_s"] = math.tau * 13.9001e9
    points_path.write_text(json.dumps(point) + "\n", encoding="utf-8")

    with pytest.raises(ValueError, match="point zero is not at exactly the 13.9 GHz"):
        check_bloch_demag(artifact, source_stage)


@pytest.mark.parametrize("device", ["cpu", "gpu"])
@pytest.mark.parametrize("fault", ["wrong_phase", "duplicate", "missing", "growth", "goldstone"])
def test_checker_rejects_symmetric_faults_that_preserve_the_spectral_radius(tmp_path, device, fault):
    artifact, source = _write_fixture(tmp_path, device=device)
    path = artifact / "spectra.jsonl"
    rows = [json.loads(line) for line in path.read_text().splitlines()]
    for row in rows:
        q = row["modulation_q_rad_per_m"][0]
        if abs(q) < 1e6:
            continue
        a = row["analysis"]
        if fault == "growth":
            a["max_growth_per_s"] *= -1
        elif fault == "goldstone":
            a["goldstone_multiplier_distance"] = 0.0
        elif fault == "wrong_phase":
            # Keep +/- Q conjugate and alter only a subdominant phase.
            z = complex(*a["multipliers"][4]) * np.exp(0.02j * np.sign(q))
            mu = np.log(z) * 13.9e9
            a["multipliers"][4] = [z.real, z.imag]
            a["exponents_per_s"][4] = [mu.real, mu.imag]
        elif fault == "duplicate":
            for key in ("multipliers", "exponents_per_s"):
                a[key][4] = a[key][5]
        else:
            for key in ("multipliers", "exponents_per_s"):
                a[key].pop()
    path.write_text("".join(json.dumps(row) + "\n" for row in rows))
    match = "monodromy" if fault in ("duplicate", "wrong_phase") else "Hill"
    with pytest.raises(ValueError, match=match):
        check_bloch_demag(artifact, source, expected_device=device)


@pytest.mark.parametrize("device", ["cpu", "gpu"])
def test_checker_allows_permutation_of_whole_exponent_multiplier_pairs(tmp_path, device):
    artifact, source = _write_fixture(tmp_path, device=device)
    path = artifact / "spectra.jsonl"
    rows = [json.loads(line) for line in path.read_text().splitlines()]
    for key in ("multipliers", "exponents_per_s"):
        rows[-1]["analysis"][key].reverse()
    path.write_text("".join(json.dumps(row) + "\n" for row in reversed(rows)))
    assert check_bloch_demag(
        artifact, source, expected_device=device
    )["maximum_multiplier_error"] < 1e-12


@pytest.mark.parametrize("node,value", [(1, 0.0), (3, float("nan")), (55, 1.0)])
def test_checker_rejects_nonphysical_samples_even_with_recomputed_hash(tmp_path, node, value):
    artifact, source = _write_fixture(tmp_path)
    field = source / "nonlinear_frc.zarr/stages/stage_0000_orbit/fields/m"
    m = np.fromfile(field / "7.0", dtype="<f8").reshape(-1, 3)
    m[node, 2] = value
    m.tofile(field / "7.0")
    digest = hashlib.sha256(b"".join((field / f"{i}.0").read_bytes() for i in range(32))).hexdigest()
    path = artifact / "spectra.jsonl"
    rows = [json.loads(line) for line in path.read_text().splitlines()]
    for row in rows:
        row["source_phase_samples_sha256"] = digest
    path.write_text("".join(json.dumps(row) + "\n" for row in rows))
    with pytest.raises(ValueError, match="magnetization"):
        check_bloch_demag(artifact, source)


@pytest.mark.parametrize("fault", ["missing_air", "repeated", "swapped", "wrong_sign", "foreign_marker"])
def test_checker_binds_both_periodic_boundary_pairs_to_one_signed_period(tmp_path, fault):
    artifact, source = _write_fixture(tmp_path)
    path = artifact / "manifest.json"
    manifest = json.loads(path.read_text())
    pairs = manifest["periodic_pairs"]
    if fault == "missing_air":
        pairs.pop(0)
    elif fault == "repeated":
        pairs[0] = pairs[1]
    elif fault == "swapped":
        pairs[0]["marker_b"], pairs[1]["marker_b"] = pairs[1]["marker_b"], pairs[0]["marker_b"]
    elif fault == "wrong_sign":
        pairs[0]["translation_m"][0] *= -1
    else:
        pairs[0]["marker_b"] = 240
    path.write_text(json.dumps(manifest))
    with pytest.raises(ValueError, match="period"):
        check_bloch_demag(artifact, source)


@pytest.mark.parametrize("fault", ["gamma", "near", "swap", "reverse", "leading_pair", "demag_only"])
def test_checker_distinguishes_near_gamma_bloch_sectors(tmp_path, fault):
    artifact, source = _write_fixture(tmp_path)
    path = artifact / "spectra.jsonl"
    rows = [json.loads(line) for line in path.read_text().splitlines()]
    sectors = {row["modulation_q_rad_per_m"][0]: row["analysis"] for row in rows}
    gamma, near = sectors[0.0], sectors[100.0]
    if fault == "gamma":
        near["multipliers"] = gamma["multipliers"]
    elif fault == "near":
        gamma["multipliers"] = near["multipliers"]
    elif fault == "swap":
        gamma["multipliers"], near["multipliers"] = near["multipliers"], gamma["multipliers"]
    elif fault == "reverse":
        near["multipliers"] = [[x, -y] for x, y in near["multipliers"]]
    elif fault == "leading_pair":
        near["multipliers"][:2] = gamma["multipliers"][:2]
    else:
        # Direct monodromy on the reference cell with exchange at Q=100 rad/m
        # and only the Poisson derivative replaced by its Gamma value.
        near["multipliers"] = [
            [-0.8338942912319006, -0.382044630694246],
            [-0.833894289637586, 0.38204463396161825],
            [0.47513104881836066, 0.4066431081790647],
            [0.47513043324269444, -0.4066437930538517],
            [0.45707268671848467, -0.42591007595274943],
            [0.4570720439368466, 0.4259107330297546],
        ]

    # Keep both the exponent and growth certificates consistent with the
    # wrong operator so that only the independent complex spectrum can reject it.
    for analysis in (gamma, near):
        mu = np.log([complex(x, y) for x, y in analysis["multipliers"]]) * 13.9e9
        analysis["exponents_per_s"] = [[z.real, z.imag] for z in mu]
        analysis["max_growth_per_s"] = float(max(mu.real))
    path.write_text("".join(json.dumps(row) + "\n" for row in rows))
    with pytest.raises(ValueError, match="monodromy"):
        check_bloch_demag(artifact, source)


@pytest.mark.parametrize("wrong_q", [[0, 0, 0], [-100, 0, 0], [100, 1, 0], ["100", 0, 0], [100, 0]])
def test_checker_binds_published_sectors_to_requested_grid(tmp_path, wrong_q):
    artifact, source = _write_fixture(tmp_path)
    path = artifact / "manifest.json"
    manifest = json.loads(path.read_text())
    manifest["parameters"]["modulation_q_grid"][1] = wrong_q
    path.write_text(json.dumps(manifest))
    with pytest.raises(ValueError, match="modulation"):
        check_bloch_demag(artifact, source)


@pytest.mark.parametrize("device", ["cpu", "gpu"])
@pytest.mark.parametrize("name", [".zattrs", "stages/stage_0000_orbit/manifest.json"])
@pytest.mark.parametrize("fault", ["plan", "receipt", "extra_execution", "target", "schema"])
def test_checker_authenticates_the_frc_point_as_published(tmp_path, device, name, fault):
    artifact, source = _write_fixture(tmp_path, device=device)
    path = source / "nonlinear_frc.zarr" / name
    meta = json.loads(path.read_bytes())
    if fault == "plan":
        meta["provenance"]["parameters"]["harmonics"] = 4
    elif fault == "receipt":
        meta["provenance"]["execution"] = {"receipt": {"kernel_count": 1}}
    elif fault == "extra_execution":
        meta["execution"] = None
    elif fault == "target":
        meta["target"] = "nonlinear_auto_oscillator"
    else:
        meta["schema_version"] = "unrelated"
    path.write_text(json.dumps(meta))
    with pytest.raises(ValueError, match="matching provenance|branch attributes"):
        check_bloch_demag(artifact, source, expected_device=device)


@pytest.mark.parametrize("fault", ["digest", "execution", "index"])
def test_checker_rejects_resealed_spectra_from_an_inconsistent_frc_point(tmp_path, fault):
    artifact, source = _write_fixture(tmp_path, device="gpu")
    path = source / "nonlinear_frc.zarr/points.jsonl"
    row = json.loads(path.read_bytes())
    if fault == "digest":
        row["phase_samples_sha256"] = "0" * 64
    elif fault == "execution":
        row["execution"] = {}
    else:
        row["index"] = False
    line = json.dumps(row).encode() + b"\n"
    path.write_bytes(line)
    spectra = artifact / "spectra.jsonl"
    records = [json.loads(entry) for entry in spectra.read_bytes().splitlines()]
    for record in records:
        record["source_point_certificate_sha256"] = hashlib.sha256(line).hexdigest()
    spectra.write_text("".join(json.dumps(record) + "\n" for record in records))
    with pytest.raises(ValueError, match="point-zero index|point phase digest"):
        check_bloch_demag(artifact, source, expected_device="gpu")
