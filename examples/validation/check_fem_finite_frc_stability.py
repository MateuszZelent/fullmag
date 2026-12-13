"""Validate finite-mesh driven-FRC Floquet certificates against full-LLG monodromy."""

from __future__ import annotations

import argparse
import hashlib
import json
import math
from pathlib import Path
from typing import Any

import numpy as np
from scipy.linalg import eigvalsh

if __package__:
    from ._fem_execution_attestation import (
        require_fem_execution,
        require_hill_device,
        require_source_manifest_pin,
    )
    from ._fem_spectral_certificates import check_hill_certificates
    from .check_fem_forced_2b_oracle import (
        GAMMA0, HB, HK, _tet_gradients,
        check_branch_history, check_leading_multipliers, exact_tangent,
        finite_difference_tangent, norm, read_frc_frames, rotating_rhs,
        tangent_multipliers,
    )
else:
    from _fem_execution_attestation import (
        require_fem_execution,
        require_hill_device,
        require_source_manifest_pin,
    )
    from _fem_spectral_certificates import check_hill_certificates
    from check_fem_forced_2b_oracle import (
        GAMMA0, HB, HK, _tet_gradients,
        check_branch_history, check_leading_multipliers, exact_tangent,
        finite_difference_tangent, norm, read_frc_frames, rotating_rhs,
        tangent_multipliers,
    )

SELECTED_POINTS = (32, 320, 460)


def _read_json(path: Path) -> Any:
    return json.loads(path.read_text(encoding="utf-8"))


def _finite_exchange_eigenvalues(plan: dict[str, Any]) -> tuple[list[int], np.ndarray]:
    mesh = plan["mesh"]
    cells = mesh["cells"]
    markers = mesh["element_markers"]
    offsets = cells["offsets"]
    connectivity = cells["nodes"]
    segments = [
        segment for segment in plan.get("object_segments", [])
        if segment.get("object_id") == "macrospin_cube"
    ]
    if len(segments) != 1:
        raise ValueError("finite FRC reference requires its single macrospin_cube P1 segment")
    segment = segments[0]
    start = int(segment["element_start"])
    stop = start + int(segment["element_count"])
    if not (0 <= start < stop <= len(markers)):
        raise ValueError("finite FRC magnetic segment is outside the resolved mesh")
    element_indices = list(range(start, stop))
    if any(cells["types"][i] != "tet4" or markers[i] != 1 for i in element_indices):
        raise ValueError("finite FRC oracle requires magnetic P1 Tet4 elements")
    active = sorted({int(n) for i in element_indices for n in connectivity[offsets[i]:offsets[i + 1]]})
    index = {node: i for i, node in enumerate(active)}
    stiffness = np.zeros((len(active), len(active)), dtype=float)
    mass = np.zeros_like(stiffness)
    points = mesh["nodes"]
    consistent = plan.get("use_consistent_mass") is True
    for element in element_indices:
        lo, hi = int(offsets[element]), int(offsets[element + 1])
        nodes = [int(n) for n in connectivity[lo:hi]]
        if len(nodes) != 4 or any(n not in index for n in nodes):
            raise ValueError("finite FRC contains invalid magnetic tetrahedral connectivity")
        volume, gradients = _tet_gradients([list(map(float, points[n])) for n in nodes])
        for i, ni in enumerate(nodes):
            for j, nj in enumerate(nodes):
                stiffness[index[ni], index[nj]] += volume * sum(gradients[i][a] * gradients[j][a] for a in range(3))
                if consistent:
                    mass[index[ni], index[nj]] += volume * (2.0 if i == j else 1.0) / 20.0
                elif i == j:
                    mass[index[ni], index[nj]] += volume / 4.0
    if not np.all(np.isfinite(stiffness)) or not np.all(np.isfinite(mass)):
        raise ValueError("finite FRC P1 pencil is non-finite")
    eigenvalues = eigvalsh(stiffness, mass, check_finite=True)
    if eigenvalues[0] < -1e-8:
        raise ValueError("finite FRC exchange pencil has a negative eigenvalue")
    return active, np.maximum(eigenvalues, 0.0)


def check_finite_frc_stability(
    floquet_dir: Path,
    frc_dir: Path,
    *,
    expected_device: str = "cpu",
) -> dict[str, float | int]:
    """Check selected finite-FRC points and return numerical certificate metrics.

    ``frc_dir`` is the source ``nonlinear_frc.zarr`` directory and
    ``floquet_dir`` contains ``manifest.json`` plus ``spectra.jsonl``.
    """
    if expected_device not in {"cpu", "gpu"}:
        raise ValueError("expected_device must be cpu or gpu")
    manifest = _read_json(floquet_dir / "manifest.json")
    records = [json.loads(line) for line in (floquet_dir / "spectra.jsonl").read_text(encoding="utf-8").splitlines() if line.strip()]
    if (manifest.get("schema_version"), manifest.get("state"), manifest.get("resolved_backend"), manifest.get("resolved_device"), manifest.get("resolved_precision")) != (
        "fullmag.floquet_stability.v1", "completed", "fem", expected_device, "double"
    ):
        raise ValueError(f"expected completed finite FEM {expected_device.upper()} FP64 Floquet data")
    if manifest.get("source_orbit_stage_id") != "frc_foldover" or manifest.get("goldstone_policy") not in {
        "not_applicable_for_driven_2b", "autonomous_source_only"
    }:
        raise ValueError("finite FRC source identity or no-Goldstone policy changed")
    if expected_device == "gpu" and (manifest.get("requested_device") != "gpu" or manifest.get("engine") != "mfem_cuda_fourier_hill_v1"):
        raise ValueError("finite GPU Hill manifest has an incomplete request or executor pin")
    if len(records) != len(SELECTED_POINTS) or manifest.get("sample_count") != len(records):
        raise ValueError("finite FRC must contain exactly the three selected point spectra")

    manifest_path = frc_dir / "frc_manifest.json"
    manifest_bytes = manifest_path.read_bytes()
    source = _read_json(manifest_path)
    if source.get("schema_version") != "fullmag.driven_frc.v1" or source.get("state") != "completed":
        raise ValueError("finite FRC source branch is not completed")
    provenance = source.get("provenance")
    if not isinstance(provenance, dict) or provenance.get("active_stage_id") != "frc_foldover":
        raise ValueError("finite FRC manifest does not describe the selected source stage")
    require_fem_execution(provenance, expected_backend="fem", expected_device=expected_device,
        expected_executor="mfem_cuda_driven_orbit_hbm_v1" if expected_device == "gpu" else None,
        expected_point_count=source["point_count"],
        expected_linear_solver="cusolverDnDgetrf_getrs" if expected_device == "gpu" else None,
        expected_linear_solver_execution="cuda" if expected_device == "gpu" else None,
        expected_host_solver_fallback=False if expected_device == "gpu" else None,
        minimum_linear_solve_count=1 if expected_device == "gpu" else 0)
    if expected_device == "gpu":
        require_source_manifest_pin(manifest, manifest_bytes)
    require_hill_device(provenance, records, expected_device=expected_device)
    if manifest.get("source_physics_sha256") != provenance.get("resolved_physics_sha256"):
        raise ValueError("finite Hill result is not pinned to source FRC physics")

    point_lines = (frc_dir / "points.jsonl").read_bytes().splitlines(keepends=True)
    rows = [json.loads(line) for line in point_lines]
    check_branch_history(source, rows)
    plan_bytes = (frc_dir / "resolved_fem_orbit_plan.json").read_bytes()
    if hashlib.sha256(plan_bytes).hexdigest() != provenance.get("resolved_plan_sha256"):
        raise ValueError("finite FRC resolved plan SHA-256 mismatch")
    plan = json.loads(plan_bytes)
    if plan.get("fe_order") != 1 or plan.get("enable_demag") is True or plan.get("enable_exchange") is not True:
        raise ValueError("finite FRC oracle requires P1 exchange without demagnetization")
    active, exchange = _finite_exchange_eigenvalues(plan)
    if len(active) != provenance.get("magnetic_node_count"):
        raise ValueError("finite FRC magnetic mesh differs from its source provenance")
    topology = manifest.get("source_mesh_topology_fingerprint_v6")
    if not isinstance(topology, str) or not topology:
        raise ValueError("finite Hill manifest is missing its source mesh pin")

    by_point: dict[int, dict[str, Any]] = {}
    for record in records:
        index = record.get("source_point_index")
        if type(index) is not int or index in by_point or index not in SELECTED_POINTS:
            raise ValueError("finite FRC spectra contain a duplicate or unexpected point")
        q = record.get("modulation_q_rad_per_m")
        if q != [0.0, 0.0, 0.0]:
            raise ValueError("finite FRC stability must use exactly Gamma")
        if record.get("source_mesh_topology_fingerprint_v6") != topology:
            raise ValueError("finite Hill row uses a different source mesh")
        if expected_device == "gpu" and manifest.get("engine") != "mfem_cuda_fourier_hill_v1":
            raise ValueError("finite Hill row does not use the conservative GPU executor")
        by_point[index] = record
    if set(by_point) != set(SELECTED_POINTS):
        raise ValueError("finite FRC is missing a selected source point")

    maximum_hill_error = 0.0
    maximum_multiplier_error = 0.0
    radii: dict[int, float] = {}
    for point_index in SELECTED_POINTS:
        row = rows[point_index]
        phase_frames, phase_digest = read_frc_frames(
            frc_dir, source, point_index, len(plan["mesh"]["nodes"]), set(active),
            expected_device=expected_device,
        )
        if row.get("phase_samples_sha256") != phase_digest:
            raise ValueError("wrong FRC point phase digest")
        record = by_point[point_index]
        point_digest = hashlib.sha256(point_lines[point_index]).hexdigest()
        if record.get("source_point_certificate_sha256") != point_digest or record.get("source_phase_samples_sha256") != phase_digest:
            raise ValueError("finite Hill row is not pinned to its FRC point and phase samples")
        omega = float(row["angular_frequency_rad_s"])
        analysis = record.get("analysis")
        if not isinstance(analysis, dict):
            raise ValueError("finite Hill row is missing its analysis")
        try:
            check_hill_certificates(
                analysis, temporal_replicas=True, goldstone=False, omega=omega,
                num_exponents=6, saved_phases=24, expected_device=expected_device,
                execution_row=record if expected_device == "gpu" else None,
                expected_executor="mfem_cuda_fourier_hill_v1" if expected_device == "gpu" else None,
            )
        except (AssertionError, KeyError, TypeError, ValueError) as error:
            raise ValueError(f"invalid finite Hill certificate at point {point_index}: {error}") from error
        if analysis.get("active_node_count") != len(active) or analysis.get("hill_harmonics") != 5:
            raise ValueError("finite Hill K truncation or active node count changed")
        if record.get("pump_angular_frequency_rad_s") != omega:
            raise ValueError("finite Hill pump does not match the source orbit")
        if expected_device == "gpu":
            require_fem_execution(record, expected_backend="fem", expected_device="gpu",
                expected_executor="mfem_cuda_fourier_hill_v1", expected_linear_solver="cusolverDnXgeev",
                expected_linear_solver_execution="cuda_with_host_workspace", expected_host_solver_fallback=False,
                minimum_linear_solve_count=2)

        rotating: list[list[float]] = []
        spatial_error = 0.0
        for phase_index, frame in enumerate(phase_frames):
            phase = math.tau * phase_index / len(phase_frames)
            vectors = []
            for node in active:
                x, y, z = frame[node]
                c, s = math.cos(phase), math.sin(phase)
                vectors.append([c*x + s*y, -s*x + c*y, z])
            mean = [sum(v[axis] for v in vectors) / len(vectors) for axis in range(3)]
            spatial_error = max(spatial_error, max(norm([v[a] - mean[a] for a in range(3)]) for v in vectors))
            rotating.append(mean)
        mstar = [sum(v[axis] for v in rotating) / len(rotating) for axis in range(3)]
        temporal_error = max(norm([v[a] - mstar[a] for a in range(3)]) for v in rotating)
        if spatial_error > 2e-4 or temporal_error > 2e-4 or abs(norm(mstar) - 1.0) > 2e-5:
            raise ValueError("finite FRC source orbit is not a uniform unit rotating-frame state")
        if norm(rotating_rhs(mstar, mstar, omega, 0.0)) / max(GAMMA0 * (HB + HK), omega, 1.0) > 2e-5:
            raise ValueError("finite FRC rotating-frame state fails the independent full-LLG residual")

        expected = []
        for lam in exchange:
            tangent = exact_tangent(mstar, omega, float(lam))
            fd = finite_difference_tangent(mstar, omega, float(lam))
            scale = max(max(abs(x) for x in line) for line in tangent)
            if max(abs(tangent[i][j] - fd[i][j]) for i in range(2) for j in range(2)) / max(scale, 1.0) > 2e-6:
                raise ValueError("finite FRC exact tangent disagrees with full-RHS finite difference")
            expected.extend(tangent_multipliers(tangent, math.tau / omega))
        actual = [complex(*pair) for pair in analysis["multipliers"]]
        error = check_leading_multipliers(actual, expected)
        maximum_multiplier_error = max(maximum_multiplier_error, error)
        maximum_hill_error = max(maximum_hill_error, float(analysis["max_backward_error"]))
        radii[point_index] = max(abs(value) for value in actual)

    if not (radii[32] < 1.0 and radii[320] > 1.0 and radii[460] < 1.0):
        raise ValueError("finite Gamma stability does not separate the three FRC branches")
    return {
        "selected_points": len(SELECTED_POINTS),
        "active_nodes": len(active),
        "full_tangent_dimension": 2 * len(active),
        "max_hill_backward_error": maximum_hill_error,
        "max_relative_multiplier_error": maximum_multiplier_error,
        "gamma_spectral_radius_point_32": radii[32],
        "gamma_spectral_radius_point_320": radii[320],
        "gamma_spectral_radius_point_460": radii[460],
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--floquet-dir", required=True, type=Path, help="directory containing manifest.json and spectra.jsonl")
    parser.add_argument("--frc-dir", required=True, type=Path, help="source nonlinear_frc.zarr directory")
    parser.add_argument("--expected-device", choices=("cpu", "gpu"), default="cpu")
    args = parser.parse_args()
    result = check_finite_frc_stability(args.floquet_dir, args.frc_dir, expected_device=args.expected_device)
    print("PASS finite 2B FRC: " + json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
