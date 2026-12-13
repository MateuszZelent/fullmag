from __future__ import annotations

import hashlib
import json
import math
from itertools import product
from pathlib import Path

import numpy as np
import pytest

from examples.validation.check_fem_2a_larmor import check_larmor_2a

MU0 = 4.0e-7 * math.pi
GAMMA = 221100.0
BIAS_T = 0.018
H = BIAS_T / MU0
ANGLE = 0.65


def _execution(executor: str, solves: int) -> dict:
    uuid = "0123456789abcdef0123456789abcdef"
    return {
        "requested_execution": {
            "device": "gpu",
            "precision": "double",
            "mode": "strict",
        },
        "resolved_execution": {
            "backend": "fem",
            "device": "gpu",
            "precision": "double",
            "executor": executor,
            "linear_solver": "cusolverDnDgetrf_getrs"
            if "orbit" in executor
            else "cusolverDnXgeev",
            "linear_solver_execution": "cuda"
            if "orbit" in executor
            else "cuda_with_host_workspace",
            "host_solver_fallback": False,
            "device_ordinal": 0,
            "compute_capability": [8, 9],
            "device_uuid": uuid,
            "fallback": None,
        },
        "receipt": {
            "abi_version": 1,
            "struct_size": 128,
            "precision": "double",
            "compute_major": 8,
            "compute_minor": 9,
            "device_ordinal": 0,
            "device_uuid": uuid,
            "kernel_count": 4,
            "linear_solve_count": solves,
            "h2d_bytes": 128,
            "d2h_bytes": 64,
            "peak_workspace_bytes": 256,
            "fallback_count": 0,
            "preparation_seconds": 0.01,
            "assembly_seconds": 0.02,
            "iteration_seconds": 0.03,
            "linear_solve_seconds": 0.04,
            "total_seconds": 0.1,
        },
    }


def _write_run(root: Path, *, device: str, multipliers=None, centered=False) -> Path:
    root.mkdir(parents=True)
    requested = {
        "backend": "fem",
        "device": device,
        "mode": "strict",
        "precision": "double",
    }
    (root / "fullmag-run.json").write_text(
        json.dumps(
            {
                "schema": "fullmag.run_manifest.v1",
                "status": "completed",
                "source": {
                    "path": f"/opt/fullmag/source/examples/fem_floquet_larmor_stability{'_gpu' if device == 'gpu' else ''}.py"
                },
                "outputs": [
                    {
                        "path": "stages/stage_00_flat_nonlinear_dispersion/nonlinear_orbit.zarr",
                        "kind": "zarr_store",
                    }
                ],
                "requested": requested,
                "resolved": {
                    "backend": "fem",
                    "device": device,
                    "precision": "double",
                    "mode": "strict",
                    "fallback": None,
                    "requested_effective": requested,
                },
            }
        ),
        encoding="utf-8",
    )
    orbit = root / "stages/stage_00_flat_nonlinear_dispersion/nonlinear_orbit.zarr"
    stage_dir = orbit / "stages/stage_0000_orbit"
    field_dir = stage_dir / "fields/m"
    field_dir.mkdir(parents=True)
    cube_nodes = [
        [0.0, 0.0, 0.0],
        [8e-9, 0.0, 0.0],
        [0.0, 8e-9, 0.0],
        [8e-9, 8e-9, 0.0],
        [0.0, 0.0, 8e-9],
        [8e-9, 0.0, 8e-9],
        [0.0, 8e-9, 8e-9],
        [8e-9, 8e-9, 8e-9],
    ]
    tetrahedra = [
        [0, 1, 3, 7],
        [0, 3, 2, 7],
        [0, 2, 6, 7],
        [0, 6, 4, 7],
        [0, 4, 5, 7],
        [0, 5, 1, 7],
    ]
    if centered:
        cube_nodes, tetrahedra = _face_centered_p1_cube()
    n = len(cube_nodes)
    plan = {
        "fe_order": 1,
        "precision": "double",
        "mfem_device_string": "cuda" if device == "gpu" else "cpu",
        "hmax": 8.0e-9,
        "enable_exchange": True,
        "enable_demag": False,
        "gyromagnetic_ratio": GAMMA,
        "external_field": [0.0, 0.0, H],
        "domain_frame": {"declared_universe": {"mode": "manual", "size": [20e-9] * 3}},
        "material": {
            "saturation_magnetisation": 8.0e5,
            "exchange_stiffness": 1.3e-11,
            "damping": 0.0,
        },
        "mesh": {
            "nodes": cube_nodes,
            "element_markers": [1] * len(tetrahedra),
            "cells": {
                "types": ["tet4"] * len(tetrahedra),
                "offsets": list(range(0, 4 * (len(tetrahedra) + 1), 4)),
                "nodes": [node for tet in tetrahedra for node in tet],
            },
        },
    }
    (orbit / "resolved_fem_orbit_plan.json").write_text(
        json.dumps(plan), encoding="utf-8"
    )
    phases = np.arange(24, dtype=float) * (2.0 * math.pi / 24.0)
    states = np.empty((24, n, 3), dtype="<f8")
    states[:, :, 0] = math.sin(ANGLE) * np.cos(phases)[:, None]
    states[:, :, 1] = math.sin(ANGLE) * np.sin(phases)[:, None]
    states[:, :, 2] = math.cos(ANGLE)
    (field_dir / ".zarray").write_text(
        json.dumps(
            {
                "zarr_format": 2,
                "shape": [24, 3 * n],
                "chunks": [1, 3 * n],
                "dtype": "<f8",
                "compressor": None,
                "filters": None,
                "order": "C",
                "dimension_separator": ".",
            }
        ),
        encoding="utf-8",
    )
    for index in range(24):
        (field_dir / f"{index}.0").write_bytes(states[index].tobytes())
    phase_digest = hashlib.sha256(
        b"".join((field_dir / f"{index}.0").read_bytes() for index in range(24))
    ).hexdigest()
    physics_hash = hashlib.sha256(
        (orbit / "resolved_fem_orbit_plan.json").read_bytes()
    ).hexdigest()
    omega = GAMMA * H
    volume = 8.0e-9**3
    action = MU0 * 8.0e5 * volume / GAMMA * (1.0 - math.cos(ANGLE))
    provenance = {
        "schema_version": "fullmag.nonlinear_spin_wave_orbit.v1",
        "active_stage_id": "larmor_orbit",
        "method": "hbm_s2",
        "angular_frequency_rad_s": omega,
        "period_s": math.tau / omega,
        "action_j_s": action,
        "relative_llg_residual": 0.0,
        "projected_residual": 0.0,
        "requested_device": device,
        "resolved_backend": "fem",
        "resolved_device": device,
        "resolved_precision": "double",
        "resolved_mesh_sha256": "b" * 64,
        "resolved_physics_sha256": physics_hash,
        "resolved_plan_descriptor": "resolved_fem_orbit_plan.json",
        "parameters": {
            "regime": "conservative_nnm",
            "seed_angle_rad": ANGLE,
            "frequency_seed_rad_s": 0.98 * omega,
            "harmonics": 1,
            "output_phase_count": 24,
        },
        "output_phase_count": 24,
        "phase_samples": 64,
        "validation_samples": 129,
    }
    if device == "gpu":
        provenance["execution"] = _execution("mfem_cuda_conservative_orbit_hbm_v1", 1)
    stage_manifest = {
        "schema_version": "fullmag.stage_autosave.v1",
        "target": "nonlinear_orbit",
        "stage_id": "orbit",
        "stage_index": 0,
        "complete": True,
        "field_sample_count": 24,
        "provenance": provenance,
    }
    stage_bytes = json.dumps(stage_manifest, separators=(",", ":")).encode()
    (stage_dir / "manifest.json").write_bytes(stage_bytes)
    (field_dir / ".zattrs").write_text("{}", encoding="utf-8")
    period = math.tau / omega
    pairs = multipliers or [[1.0, 0.0], [1.0, 0.0]]
    exponents = [
        [math.log(math.hypot(re, im)) / period, math.atan2(im, re) / period]
        for re, im in pairs
    ]
    record = {
        "source_phase_samples_sha256": phase_digest,
        "source_point_index": 0,
        "modulation_q_rad_per_m": [0.0, 0.0, 0.0],
        "analysis": {
            "hill_harmonics": 3,
            "refinement_hill_harmonics": 4,
            "active_node_count": n,
            "complex_matrix_dimension": 18 * n,
            "operator_phase_count": 25,
            "field_evaluations": 25 * (1 + (2 if device == "gpu" else 4) * n),
            "max_backward_error": 0.0,
            "spectrum_refinement_relative_error": 0.0,
            "replica_shift_relative_error": 0.0,
            "goldstone_multiplier_distance": 0.0,
            "orbit_relative_gilbert_residual": 0.0,
            "maximum_outer_harmonic_fraction": 0.0,
            "exponents_per_s": exponents,
            "max_growth_per_s": max(pair[0] for pair in exponents),
            "growth_sign_resolution_per_s": omega * 1.0e-8,
            "leading_exponent_sign": "near_neutral",
            "multipliers": pairs,
        },
    }
    if device == "gpu":
        record["execution"] = _execution("mfem_cuda_fourier_hill_v1", 2)
    artifact = root / "artifacts/floquet_stability"
    artifact.mkdir(parents=True)
    manifest = {
        "schema_version": "fullmag.floquet_stability.v1",
        "state": "completed",
        "stage_id": "stage-001",
        "source_orbit_kind": "conservative_nnm",
        "source_orbit_stage_id": "larmor_orbit",
        "source_orbit_manifest_sha256": hashlib.sha256(stage_bytes).hexdigest(),
        "source_physics_sha256": physics_hash,
        "requested_device": device,
        "resolved_backend": "fem",
        "resolved_device": device,
        "resolved_precision": "double",
        "sample_count": 1,
        "parameters": {
            "orbit_stage_id": "larmor_orbit",
            "hill_harmonics": 3,
            "num_exponents": 2,
        },
    }
    (artifact / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
    (artifact / "spectra.jsonl").write_text(json.dumps(record) + "\n", encoding="utf-8")
    return root


def test_gpu_2a_checks_physics_receipts_and_cpu_mesh_spectrum_oracle(tmp_path):
    cpu = _write_run(tmp_path / "cpu", device="cpu")
    gpu = _write_run(tmp_path / "gpu", device="gpu")

    report = check_larmor_2a(gpu, expected_device="gpu", reference_run=cpu)

    assert report["orbit_phase_residual"] < 1e-10
    assert report["orbit_relative_llg_residual"] < 1e-10
    assert report["phase_tangent_relative_residual"] < 1e-10
    assert report["rotating_frame_spectrum_error"] < 1e-8
    assert report["source_physics_sha256"] != report["reference_source_physics_sha256"]
    assert report["spectrum_reference_error"] < 1e-10
    assert report["source_mesh_sha256"] == "b" * 64


def test_cpu_result_cannot_satisfy_an_explicit_gpu_expectation(tmp_path):
    cpu = _write_run(tmp_path / "cpu", device="cpu")

    with pytest.raises(ValueError, match="expected GPU|requested device differs"):
        check_larmor_2a(cpu, expected_device="gpu", reference_run=cpu)


def test_gpu_2a_requires_an_explicit_cpu_mesh_and_spectrum_oracle(tmp_path):
    gpu = _write_run(tmp_path / "gpu", device="gpu")

    with pytest.raises(ValueError, match="requires an explicit CPU source-grid"):
        check_larmor_2a(gpu, expected_device="gpu")


def test_gpu_larmor_checker_rejects_non_larmor_phase_sign(tmp_path):
    gpu = _write_run(tmp_path / "gpu", device="gpu")
    field = (
        gpu
        / "stages/stage_00_flat_nonlinear_dispersion/nonlinear_orbit.zarr/stages/stage_0000_orbit/fields/m/1.0"
    )
    phase1 = np.frombuffer(field.read_bytes(), dtype="<f8").copy().reshape(8, 3)
    phase1[:, 1] *= -1.0
    field.write_bytes(phase1.tobytes())

    with pytest.raises(ValueError, match="Larmor phase|phase sample hash"):
        check_larmor_2a(gpu, expected_device="gpu", reference_run=gpu)


def test_gpu_larmor_checker_rejects_mismatched_cpu_mesh(tmp_path):
    cpu = _write_run(tmp_path / "cpu", device="cpu")
    gpu = _write_run(tmp_path / "gpu", device="gpu")
    cpu_manifest = (
        cpu
        / "stages/stage_00_flat_nonlinear_dispersion/nonlinear_orbit.zarr/stages/stage_0000_orbit/manifest.json"
    )
    cpu_payload = json.loads(cpu_manifest.read_text())
    cpu_payload["provenance"]["resolved_mesh_sha256"] = "c" * 64
    cpu_manifest.write_text(json.dumps(cpu_payload), encoding="utf-8")
    cpu_artifact_manifest = cpu / "artifacts/floquet_stability/manifest.json"
    cpu_artifact = json.loads(cpu_artifact_manifest.read_text())
    cpu_artifact["source_orbit_manifest_sha256"] = hashlib.sha256(
        cpu_manifest.read_bytes()
    ).hexdigest()
    cpu_artifact_manifest.write_text(json.dumps(cpu_artifact), encoding="utf-8")

    with pytest.raises(ValueError, match="source meshes differ"):
        check_larmor_2a(gpu, expected_device="gpu", reference_run=cpu)


def test_gpu_larmor_checker_preserves_multiplicity_against_cpu_oracle(tmp_path):
    cpu = _write_run(tmp_path / "cpu", device="cpu")
    gpu = _write_run(
        tmp_path / "gpu", device="gpu", multipliers=[[-0.7660444428, -0.6427876094]] * 2
    )

    with pytest.raises(ValueError, match="multiset|multiplicity"):
        check_larmor_2a(gpu, expected_device="gpu", reference_run=cpu)


def test_larmor_checker_requires_a_matching_per_device_plan_digest(tmp_path):
    cpu = _write_run(tmp_path / "cpu", device="cpu")
    gpu = _write_run(tmp_path / "gpu", device="gpu")
    descriptor = next(gpu.rglob("resolved_fem_orbit_plan.json"))
    descriptor.write_bytes(descriptor.read_bytes() + b"\n")
    with pytest.raises(ValueError, match="plan digest"):
        check_larmor_2a(gpu, expected_device="gpu", reference_run=cpu)


def test_larmor_checker_compares_non_device_fields_even_with_valid_digests(tmp_path):
    cpu = _write_run(tmp_path / "cpu", device="cpu")
    gpu = _write_run(tmp_path / "gpu", device="gpu")
    descriptor = next(gpu.rglob("resolved_fem_orbit_plan.json"))
    plan = json.loads(descriptor.read_text())
    plan["exchange_bc"] = "incompatible"
    descriptor.write_text(json.dumps(plan))
    digest = hashlib.sha256(descriptor.read_bytes()).hexdigest()
    stage = next(gpu.glob("stages/*/nonlinear_orbit.zarr/stages/*/manifest.json"))
    data = json.loads(stage.read_text())
    data["provenance"]["resolved_physics_sha256"] = digest
    stage.write_text(json.dumps(data))
    hill = gpu / "artifacts/floquet_stability/manifest.json"
    manifest = json.loads(hill.read_text())
    manifest["source_orbit_manifest_sha256"] = hashlib.sha256(
        stage.read_bytes()
    ).hexdigest()
    manifest["source_physics_sha256"] = digest
    hill.write_text(json.dumps(manifest))
    with pytest.raises(ValueError, match="source physics"):
        check_larmor_2a(gpu, expected_device="gpu", reference_run=cpu)


def test_matching_respects_polarization_and_full_multiplicity():
    from examples.validation.check_fem_2a_larmor import _spectrum_subset_error

    eig = np.exp(2j * np.pi * np.arange(14) / 14)
    spectrum = np.repeat(eig, 2)
    assert _spectrum_subset_error(spectrum[::-1], spectrum) == 0.0
    assert _spectrum_subset_error(eig, spectrum) == 0.0
    wrong = spectrum.copy()
    wrong[0] = wrong[2]
    assert _spectrum_subset_error(wrong, spectrum) > 0.4
    # Greedy matching would take the first reference for both requests.
    assert _spectrum_subset_error([0.6, 0.0], [0.4, 1.0]) == pytest.approx(0.4)


def test_full_spectrum_requires_the_higher_hill_cut_and_complete_mesh(tmp_path):
    cpu = _write_run(tmp_path / "cpu", device="cpu", centered=True)
    gpu = _write_run(tmp_path / "gpu", device="gpu", centered=True)
    run = gpu / "fullmag-run.json"
    d = json.loads(run.read_text())
    d["source"]["path"] = "/opt/fullmag/source/examples/validation/fem_floquet_larmor_full_gpu.py"
    run.write_text(json.dumps(d))
    with pytest.raises(ValueError, match="base truncation"):
        check_larmor_2a(
            gpu, expected_device="gpu", reference_run=cpu, full_spectrum=True
        )
    artifact = gpu / "artifacts/floquet_stability"
    manifest = json.loads((artifact / "manifest.json").read_bytes())
    manifest["parameters"].update(hill_harmonics=9, num_exponents=28)
    (artifact / "manifest.json").write_text(json.dumps(manifest))
    row = json.loads((artifact / "spectra.jsonl").read_bytes())
    row["analysis"].update(
        hill_harmonics=9,
        refinement_hill_harmonics=10,
        operator_phase_count=41,
        field_evaluations=41 * 29,
        complex_matrix_dimension=588,
    )
    (artifact / "spectra.jsonl").write_text(json.dumps(row) + "\n")
    with pytest.raises(ValueError, match="multiplicity"):
        check_larmor_2a(
            gpu, expected_device="gpu", reference_run=cpu, full_spectrum=True
        )


def test_2a_rejects_gpu_receipt_with_central_difference_cost(tmp_path):
    cpu = _write_run(tmp_path / "cpu", device="cpu")
    gpu = _write_run(tmp_path / "gpu", device="gpu")
    spectrum = gpu / "artifacts/floquet_stability/spectra.jsonl"
    row = json.loads(spectrum.read_bytes())
    row["analysis"]["field_evaluations"] = 25 * 33
    spectrum.write_text(json.dumps(row) + "\n")
    with pytest.raises(ValueError, match="field evaluation count"):
        check_larmor_2a(gpu, expected_device="gpu", reference_run=cpu)


def test_2a_rejects_an_exponent_of_opposite_frequency(tmp_path):
    cpu = _write_run(tmp_path / "cpu", device="cpu")
    spectrum = cpu / "artifacts/floquet_stability/spectra.jsonl"
    row = json.loads(spectrum.read_bytes())
    row["analysis"]["exponents_per_s"][0][1] = -1.0e7
    spectrum.write_text(json.dumps(row) + "\n")
    with pytest.raises(ValueError, match="multiplier differs"):
        check_larmor_2a(cpu)


def test_gpu_2a_full_hill_band_requires_its_own_script_and_both_polarizations(tmp_path):
    cpu = _write_run(tmp_path / "cpu", device="cpu", centered=True)
    # Exact characteristic polynomial of a^2 M_lump^-1 K on the 24 tetrahedra
    # below. The constant mode is simple, the root 11 triple and the final
    # quadratic contributes two doublets, each with two polarizations.
    spectrum = [0.0, 9.0, 11.0, 11.0, 11.0, 16.0]
    for a, b, c in ((3, 75, 368), (15, 637, 6720), (5, 137, 736), (5, 137, 736)):
        for sign in (-1.0, 1.0):
            spectrum.append((b + sign * math.sqrt(b * b - 4 * a * c)) / (2 * a))
    phase = math.tau * 2.0 * 1.3e-11 / (8.0e5 * BIAS_T * (8.0e-9) ** 2)
    pairs = [
        [math.cos(phase * value), sign * math.sin(phase * value)]
        for value in spectrum
        for sign in (-1.0, 1.0)
    ]
    pairs = [pairs[(13 * i) % 28] for i in range(28)]
    gpu = _write_run(tmp_path / "gpu", device="gpu", centered=True, multipliers=pairs)
    run = gpu / "fullmag-run.json"
    manifest = json.loads(run.read_text())
    manifest["source"]["path"] = (
        "/opt/fullmag/source/examples/validation/fem_floquet_larmor_full_gpu.py"
    )
    run.write_text(json.dumps(manifest))
    artifact = gpu / "artifacts/floquet_stability"
    hill_file = artifact / "manifest.json"
    hill = json.loads(hill_file.read_text())
    hill["parameters"].update(hill_harmonics=9, num_exponents=28)
    hill_file.write_text(json.dumps(hill))
    record_file = artifact / "spectra.jsonl"
    row = json.loads(record_file.read_text())
    row["analysis"].update(
        hill_harmonics=9,
        refinement_hill_harmonics=10,
        complex_matrix_dimension=588,
        operator_phase_count=41,
        field_evaluations=41 * 29,
    )
    record_file.write_text(json.dumps(row) + "\n")
    with pytest.raises(ValueError, match="Larmor example"):
        check_larmor_2a(gpu, expected_device="gpu", reference_run=cpu)
    kwargs = dict(expected_device="gpu", reference_run=cpu, full_spectrum=True)
    report = check_larmor_2a(gpu, check_eigenspaces=True, **kwargs)
    first, second = report["hill_bands"]
    assert [first["harmonics"], second["harmonics"]] == [9, 10]
    copies = first["replicas"] + second["replicas"]
    assert [row["shift"] for row in copies] == [-1, 1, -1, 1]
    for metric in (first["p1"], second["p1"], second["refinement"], *copies):
        assert sorted(metric["ranks"]) == [1] * 12 + [2] * 5 + [3, 3]
        assert metric["max_sine"] < 1e-8
        assert metric["min_common_power"] > 0.99999
    assert report["multiplier_count"] == 28
    assert report["refined_dimension"] == 588
    assert report["rotating_frame_spectrum_error"] < 1e-10
    for key in ("multipliers", "exponents_per_s"):
        row["analysis"][key][9] = row["analysis"][key][0]
    record_file.write_text(json.dumps(row) + "\n")
    with pytest.raises(ValueError, match="multiplicity"):
        check_larmor_2a(gpu, **kwargs)


def test_larmor_replicas_require_both_raw_rates_and_the_opposite_fourier_shift():
    from examples.validation._fem_hill_subspaces import _replicas

    rates = np.array([0.0, 0.21j])
    coefficients = np.zeros((5, 2, 2), dtype=complex)
    coefficients[0] = np.eye(2)
    roots = np.concatenate((rates - 1j, rates + 1j))
    modes = np.zeros((5, 2, 4), dtype=complex)
    modes[3, :, :2] = modes[1, :, 2:] = np.eye(2)
    axis = np.arange(-2, 3)
    exact = rates, coefficients
    copies = _replicas(exact, (roots, modes.reshape(10, -1)), axis)
    assert all(row["max_sine"] == 0 for row in copies)
    for sign in (-1, 1):
        with pytest.raises(ValueError, match="unfolded"):
            _replicas(exact, (np.tile(rates + 1j * sign, 2), modes.reshape(10, -1)), axis)
    with pytest.raises(ValueError, match="polarization"):
        _replicas(exact, (roots, modes[::-1].reshape(10, -1)), axis)


def _face_centered_p1_cube():
    # Eight corners, six face centers, and a z diagonal across the octahedron.
    signs = (-1, 1)
    corners = {v: i for i, v in enumerate(product(signs, repeat=3))}
    nodes = list(corners)
    faces = {}
    for axis, sign in product(range(3), signs):
        faces[axis, sign] = len(nodes)
        nodes.append(tuple(sign if axis == d else 0 for d in range(3)))
    cells = []
    for location, idx in corners.items():
        cells.append([idx, *(faces[d, location[d]] for d in range(3))])
        for axis in range(3):
            if location[axis] < 0:
                other = list(location)
                other[axis] = 1
                adjacent = [faces[d, location[d]] for d in range(3) if d != axis]
                cells.append([idx, corners[tuple(other)], *adjacent])
    for u, v in product(signs, repeat=2):
        cells.append([faces[2, -1], faces[2, 1], faces[0, u], faces[1, v]])
    return (np.asarray(nodes) * 4e-9).tolist(), cells


@pytest.mark.parametrize("value", [False, True, -1.0])
def test_invalid_reported_orbit_defect_is_not_a_certificate(tmp_path, value):
    cpu = _write_run(tmp_path / "cpu", device="cpu")
    stage = next(cpu.glob("stages/*/nonlinear_orbit.zarr/stages/*/manifest.json"))
    manifest = json.loads(stage.read_text())
    manifest["provenance"]["relative_llg_residual"] = value
    stage.write_text(json.dumps(manifest))
    with pytest.raises(ValueError, match="LLG residual"):
        check_larmor_2a(cpu)


def test_full_reference_rejects_smaller_matching_mesh(tmp_path):
    cpu = _write_run(tmp_path / "cpu", device="cpu")
    gpu = _write_run(tmp_path / "gpu", device="gpu")
    run = gpu / "fullmag-run.json"
    d = json.loads(run.read_text())
    d["source"]["path"] = (
        "/opt/fullmag/source/examples/validation/fem_floquet_larmor_full_gpu.py"
    )
    run.write_text(json.dumps(d))
    with pytest.raises(ValueError, match="14 active P1 nodes and 28 multipliers"):
        check_larmor_2a(
            gpu, expected_device="gpu", reference_run=cpu, full_spectrum=True
        )
