"""Independent full-RHS oracle for the small FEM periodic driven 2B case.

It reads the published FRC phase samples, spectra, and resolved source plan;
reconstructs the rotating-frame macrospin state; assembles the reduced P1
Bloch stiffness and mass as C(Q)^H K C(Q) and C(Q)^H M C(Q); and compares
Floquet multipliers with the exact rotating-frame tangent of the full Gilbert
LLG RHS.
"""

from __future__ import annotations

import argparse
import cmath
import hashlib
import json
import math
import struct
from pathlib import Path
from typing import Any

import numpy as np
from scipy.linalg import eigvalsh
from scipy.optimize import linear_sum_assignment

if __package__:
    from ._fem_execution_attestation import (
        require_fem_execution,
        require_hill_device,
        require_orbit_point_identity,
        require_source_manifest_pin,
    )
    from ._fem_spectral_certificates import bounded, check_hill_certificates
else:
    from _fem_execution_attestation import (
        require_fem_execution,
        require_hill_device,
        require_orbit_point_identity,
        require_source_manifest_pin,
    )
    from _fem_spectral_certificates import bounded, check_hill_certificates

MU0 = 4.0e-7 * math.pi
GAMMA0 = 2.211e5
MS = 800.0e3
AEX = 13.0e-12
HK = 40.0e3
HB = 60.0e3
HD = 900.0
ALPHA = 0.018
CELL_X = 40.0e-9
QX = math.pi / (2.0 * CELL_X)
Q_LONG = math.pi / (6.0 * CELL_X)
BRANCH_POINTS = (32, 320, 460)
SPATIAL_POINT = 140
MULTIPLIER_RTOL = 1.0e-7


def require(condition: bool, message: str) -> None:
    if not condition:
        raise AssertionError(message)


def relative_error(actual: complex, expected: complex) -> float:
    return abs(actual - expected) / max(abs(expected), 1.0e-30)


def read_json(path: Path) -> Any:
    return json.loads(path.read_text(encoding="utf-8"))


def dot(a: list[float], b: list[float]) -> float:
    return sum(x * y for x, y in zip(a, b))


def cross(a: list[float], b: list[float]) -> list[float]:
    return [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]


def norm(a: list[float]) -> float:
    return math.sqrt(dot(a, a))


def scale(a: list[float], factor: float) -> list[float]:
    return [factor * value for value in a]


def add(a: list[float], b: list[float]) -> list[float]:
    return [x + y for x, y in zip(a, b)]


def rotate_z(vector: list[float], angle: float) -> list[float]:
    c = math.cos(angle)
    s = math.sin(angle)
    return [c * vector[0] - s * vector[1], s * vector[0] + c * vector[1], vector[2]]


def check_branch_history(manifest: dict[str, Any], rows: list[dict[str, Any]]) -> None:
    """Check the complete branch, including points not selected for Hill analysis."""
    require(type(manifest.get("point_count")) is int and manifest["point_count"] == len(rows) >= 2, "wrong FRC branch length")
    parameters = manifest["provenance"]["parameters"]
    drive = parameters["driven_response"]
    policy = drive["continuation"]
    start, stop = (math.tau * drive[f"frequency_{name}_hz"] for name in ("start", "stop"))
    require(start != stop and len(rows) <= policy["max_steps"] + 2, "invalid FRC continuation bounds")
    turns = []
    peak = 0.0
    for i, row in enumerate(rows):
        require("execution" not in row, "unexpected execution record in an FRC point")
        require(type(row["index"]) is int and row["index"] == i, "unexpected FRC row index")
        require(row["field_array"] == f"stages/stage_{i:04d}_orbit/fields/m", f"wrong FRC stage at {i}")
        omega = bounded(row["angular_frequency_rad_s"], f"FRC frequency at {i}", math.inf)
        require(omega > 0 and row["frequency_hz"] == omega / math.tau, f"inconsistent FRC frequency at {i}")
        require((omega >= stop if stop > start else omega <= stop) == (i == len(rows) - 1),
                f"incorrect FRC stop-frequency crossing at {i}")
        peak = max(peak, bounded(row["relative_llg_residual"], f"FRC point {i} LLG residual",
                                 min(parameters["llg_residual_rtol"], 1.0e-8)))
        bounded(row["projected_residual"], f"FRC point {i} projected residual",
                min(policy["newton_rtol"], 1.0e-10))
        kind = ("first_fixed_frequency", "second_fixed_frequency")[i] if i < 2 else "palc_corrector"
        require(row["point_kind"] == kind, f"wrong FRC point kind at {i}")
        s = bounded(row["cumulative_arclength"], f"FRC cumulative arc at {i}", math.inf)
        ds = bounded(row["accepted_arc_step"], f"FRC step at {i}", policy["max_arc_step"])
        if i < 2:
            require(ds == 0.0, "fixed-frequency anchors have no PALC step")
        if i == 0:
            require(omega == start and s == 0.0 and row["frequency_direction"] == 0,
                    "invalid first FRC anchor")
            continue
        before = rows[i - 1]
        delta = omega - before["angular_frequency_rad_s"]
        direction = (delta > 0.0) - (delta < 0.0)
        require(row["frequency_direction"] == direction, f"wrong frequency direction at {i}")
        require(s > before["cumulative_arclength"], f"FRC arclength did not advance at {i}")
        if i == 1:
            require(direction == (1 if stop > start else -1), "second anchor has the wrong direction")
            continue
        require(ds >= policy["min_arc_step"] and s == before["cumulative_arclength"] + ds,
                f"inconsistent PALC step at {i}")
        if before["frequency_direction"] * direction < 0:
            frequencies = [r["frequency_hz"] for r in rows[i - 2:i + 1]]
            turns.append({
                "kind": "minimum_frequency" if direction > 0 else "maximum_frequency",
                "point_indices": [i - 2, i - 1, i],
                "arclength_bounds": [rows[i - 2]["cumulative_arclength"], s],
                "frequencies_hz": frequencies,
                "frequency_envelope_hz": [min(frequencies), max(frequencies)],
            })
    require(manifest["max_relative_llg_residual"] == peak, "wrong branch maximum LLG residual")
    require(manifest["fold_brackets"] == turns, "FRC fold brackets disagree with the branch history")


def read_frc_frames(
    frc_dir: Path,
    manifest: dict[str, Any],
    point_index: int,
    expected_nodes: int,
    active: set[int],
    *,
    expected_backend: str = "fem",
    expected_device: str = "cpu",
) -> tuple[list[list[list[float]]], str]:
    require(manifest.get("schema_version") == "fullmag.driven_frc.v1", "wrong FRC schema")
    require(manifest.get("state") == "completed", "source FRC branch is not completed")
    provenance = manifest["provenance"]
    require(provenance.get("resolved_backend") == expected_backend, "source orbit backend differs from expectation")
    require(provenance.get("resolved_device") == expected_device, "source orbit device differs from expectation")
    require(provenance.get("resolved_precision") == "double", "source orbit is not FP64")
    require_fem_execution(
        provenance,
        expected_backend=expected_backend,
        expected_device=expected_device,
        expected_executor="mfem_cuda_driven_orbit_hbm_v1" if expected_device == "gpu" else None,
        expected_point_count=manifest["point_count"],
        expected_linear_solver="cusolverDnDgetrf_getrs" if expected_device == "gpu" else None,
        expected_linear_solver_execution="cuda" if expected_device == "gpu" else None,
        expected_host_solver_fallback=False if expected_device == "gpu" else None,
        minimum_linear_solve_count=1 if expected_device == "gpu" else 0,
    )
    require(provenance.get("method") == "hbm_s2", "source orbit is not HBM S2")
    require(provenance.get("regime") == "driven_frc", "source orbit is not driven FRC")
    require(provenance.get("magnetization_layout") == "phase-major, then node-major interleaved xyz", "unexpected FRC field layout")
    require(int(provenance.get("node_count", -1)) == expected_nodes, "FRC mesh node count differs from the resolved plan")
    require(
        int(provenance.get("magnetic_node_count", -1)) == len(active),
        "FRC active-node count differs from the magnetic P1 segment",
    )
    phase_grid = provenance["orbital_phase_rad"]
    phase_count = phase_grid["count"]
    require(type(phase_count) is int and phase_count == 24, "unexpected FRC output phase count")
    require(phase_grid["start"] == 0.0, "FRC phase grid does not start at zero")
    require(math.isclose(float(phase_grid["step"]), math.tau / phase_count, rel_tol=0.0, abs_tol=1.0e-14), "FRC phase grid is not uniform")

    require(provenance.get("nonmagnetic_node_magnetization") == "zero", "unexpected FRC air convention")
    stage_dir = frc_dir / "stages" / f"stage_{point_index:04d}_orbit"
    require_orbit_point_identity(
        frc_dir, provenance, point_index, target="nonlinear_frc", phase_count=phase_count
    )
    array_dir = stage_dir / "fields" / "m"
    array_meta = read_json(array_dir / ".zarray")
    width = 3 * expected_nodes
    require(array_meta.get("zarr_format") == 2, "unsupported FRC Zarr format")
    require(array_meta.get("shape") == [phase_count, width], "FRC phase-array shape changed")
    require(array_meta.get("chunks") == [1, width], "FRC phase-array chunk layout changed")
    require(array_meta.get("dtype") == "<f8" and array_meta.get("order") == "C", "FRC phase-array encoding changed")
    require(array_meta.get("compressor") is None and array_meta.get("filters") is None, "FRC phase array is compressed unexpectedly")
    frames: list[list[list[float]]] = []
    digest = hashlib.sha256()
    for phase in range(phase_count):
        chunk = (array_dir / f"{phase}.0").read_bytes()
        require(len(chunk) == width * 8, f"phase {phase} has the wrong FRC chunk length")
        digest.update(chunk)
        values = [value[0] for value in struct.iter_unpack("<d", chunk)]
        frame = [values[3 * node : 3 * node + 3] for node in range(expected_nodes)]
        for node, spin in enumerate(frame):
            if node in active:
                require(abs(dot(spin, spin) - 1.0) <= 2.0e-8, f"off-sphere FRC spin at phase {phase}")
            else:
                require(not any(spin), f"nonzero FRC air node at phase {phase}")
        frames.append(frame)
    return frames, digest.hexdigest()



def _tet_gradients(points: list[list[float]]) -> tuple[float, list[list[float]]]:
    p0, p1, p2, p3 = points
    b1 = [p1[i] - p0[i] for i in range(3)]
    b2 = [p2[i] - p0[i] for i in range(3)]
    b3 = [p3[i] - p0[i] for i in range(3)]
    determinant = dot(b1, cross(b2, b3))
    require(abs(determinant) > 1.0e-45, "degenerate P1 tetrahedron in resolved mesh")
    volume = abs(determinant) / 6.0
    gradients_123 = [
        scale(cross(b2, b3), 1.0 / determinant),
        scale(cross(b3, b1), 1.0 / determinant),
        scale(cross(b1, b2), 1.0 / determinant),
    ]
    gradients = [
        scale(add(add(gradients_123[0], gradients_123[1]), gradients_123[2]), -1.0),
        gradients_123[0],
        gradients_123[1],
        gradients_123[2],
    ]
    return volume, gradients


def magnetic_mesh_topology(plan: dict[str, Any]) -> tuple[list[int], list[int], list[dict[str, Any]]]:
    mesh = plan["mesh"]
    cells = mesh["cells"]
    types = cells["types"]
    offsets = cells["offsets"]
    connectivity = cells["nodes"]
    segments = [
        segment
        for segment in plan.get("object_segments", [])
        if segment.get("object_id") == "periodic_forced_cell"
    ]
    require(len(segments) == 1, "resolved mesh does not have exactly one magnetic source segment")
    segment = segments[0]
    element_start = int(segment["element_start"])
    element_count = int(segment["element_count"])
    element_indices = list(range(element_start, element_start + element_count))
    require(element_indices and element_indices[-1] < len(types), "magnetic source segment is outside the P1 mesh")
    require(
        all(types[index] == "tet4" for index in element_indices),
        "exchange oracle requires magnetic P1 Tet4 elements",
    )
    active_nodes = sorted(
        {
            int(node)
            for element in element_indices
            for node in connectivity[int(offsets[element]) : int(offsets[element + 1])]
        }
    )
    require(active_nodes, "resolved magnetic source mesh has no active nodes")
    pairs = [pair for pair in mesh.get("periodic_node_pairs", []) if pair.get("pair_id") == "x_faces"]
    require(pairs, "resolved source mesh has no x_faces node pairs")
    active_set = set(active_nodes)
    for pair in pairs:
        a = int(pair["node_a"])
        b = int(pair["node_b"])
        require(
            (a in active_set) == (b in active_set),
            "magnetic x-periodic seam is not paired within the same material domain",
        )
    return active_nodes, element_indices, pairs


def p1_bloch_exchange_eigenvalues(plan: dict[str, Any], qx: float) -> tuple[np.ndarray, int, str]:
    mesh = plan["mesh"]
    nodes = mesh["nodes"]
    cells = mesh["cells"]
    offsets = cells["offsets"]
    connectivity = cells["nodes"]
    active_nodes, element_indices, pairs = magnetic_mesh_topology(plan)
    active_set = set(active_nodes)

    # Identify seam-equivalent magnetic nodes and make the sparse full-node
    # embedding C(Q): only the duplicated seam endpoint gets a Bloch phase.
    parent = {node: node for node in active_nodes}

    def find(node: int) -> int:
        while parent[node] != node:
            parent[node] = parent[parent[node]]
            node = parent[node]
        return node

    for pair in pairs:
        a, b = int(pair["node_a"]), int(pair["node_b"])
        if a in active_set:
            ra, rb = find(a), find(b)
            if ra != rb:
                parent[max(ra, rb)] = min(ra, rb)

    groups: dict[int, list[int]] = {}
    for node in active_nodes:
        groups.setdefault(find(node), []).append(node)
    ordered_groups = sorted(groups.values(), key=min)
    class_index = {node: index for index, group in enumerate(ordered_groups) for node in group}
    representative = {
        node: min(group, key=lambda member: (float(nodes[member][0]), member))
        for group in ordered_groups
        for node in group
    }
    phase = {
        node: cmath.exp(-1j * qx * (float(nodes[node][0]) - float(nodes[representative[node]][0])))
        for node in active_nodes
    }
    for pair in pairs:
        a, b = int(pair["node_a"]), int(pair["node_b"])
        if a in active_set:
            delta_x = float(nodes[b][0]) - float(nodes[a][0])
            require(
                relative_error(phase[b] / phase[a], cmath.exp(-1j * qx * delta_x)) <= 1.0e-12,
                "signed Q does not preserve the P1 seam phase",
            )

    # Native FEM maps optional use_consistent_mass through unwrap_or(false),
    # so a missing/null IR field selects lumped mass like explicit false.
    consistent_mass = plan.get("use_consistent_mass") is True
    size = len(ordered_groups)
    stiffness = np.zeros((size, size), dtype=np.complex128)
    mass = np.zeros((size, size), dtype=np.complex128)
    for element in element_indices:
        lo, hi = int(offsets[element]), int(offsets[element + 1])
        local_nodes = [int(value) for value in connectivity[lo:hi]]
        require(len(local_nodes) == 4 and all(node in active_set for node in local_nodes), "magnetic Tet4 connectivity is invalid")
        volume, gradients = _tet_gradients([list(map(float, nodes[index])) for index in local_nodes])
        for i, node_i in enumerate(local_nodes):
            ci = class_index[node_i]
            for j, node_j in enumerate(local_nodes):
                cj = class_index[node_j]
                k_ij = volume * dot(gradients[i], gradients[j])
                m_ij = volume * ((2.0 if i == j else 1.0) / 20.0) if consistent_mass else (volume / 4.0 if i == j else 0.0)
                phase_factor = phase[node_i].conjugate() * phase[node_j]
                stiffness[ci, cj] += phase_factor * k_ij
                mass[ci, cj] += phase_factor * m_ij

    k_scale = max(float(np.linalg.norm(stiffness)), 1.0e-300)
    m_scale = max(float(np.linalg.norm(mass)), 1.0e-300)
    require(float(np.linalg.norm(stiffness - stiffness.conjugate().T)) / k_scale <= 1.0e-12, "C(Q)^H K C(Q) is not Hermitian")
    require(float(np.linalg.norm(mass - mass.conjugate().T)) / m_scale <= 1.0e-12, "C(Q)^H M C(Q) is not Hermitian")
    eigenvalues = eigvalsh(stiffness, mass, check_finite=True)
    require(eigenvalues[0] >= -1.0e-8 / (CELL_X * CELL_X), "reduced P1 exchange pencil has a negative minimum eigenvalue")
    eigenvalues = np.maximum(eigenvalues, 0.0)
    mass_name = "consistent" if consistent_mass else "lumped"
    continuum = qx * qx
    if qx != 0.0:
        require(0.85 <= eigenvalues[0] / continuum <= 1.15, "resolved P1 Bloch exchange does not resolve the selected Q")
    return eigenvalues, size, mass_name


def rotating_rhs(m: list[float], mstar: list[float], omega: float, exchange_lambda: float) -> list[float]:
    # Full nonlinear Gilbert LLG in the co-rotating frame. The q exchange term
    # is zero at the Gamma source orbit and differentiates to -2A*lambda/(mu0*Ms).
    h = [HD, 0.0, HB + HK * m[2]]
    exchange_field = 2.0 * AEX / (MU0 * MS) * exchange_lambda
    for axis in range(3):
        h[axis] -= exchange_field * (m[axis] - mstar[axis])
    mh = cross(m, h)
    mmh = cross(m, mh)
    rhs = scale(add(mh, scale(mmh, ALPHA)), -GAMMA0 / (1.0 + ALPHA**2))
    rotation = cross([0.0, 0.0, 1.0], m)
    return add(rhs, scale(rotation, -omega))


def tangent_basis(m: list[float]) -> tuple[list[float], list[float]]:
    reference = [0.0, 0.0, 1.0]
    if abs(dot(reference, m)) > 0.9:
        reference = [1.0, 0.0, 0.0]
    first = cross(reference, m)
    first = scale(first, 1.0 / norm(first))
    second = cross(m, first)
    return first, second


def exact_tangent(m: list[float], omega: float, exchange_lambda: float) -> list[list[float]]:
    basis = tangent_basis(m)
    h = [HD, 0.0, HB + HK * m[2]]
    # The exchange field vanishes on the uniform state. Its derivative
    # acts on every P1 Bloch band, including the nonuniform modes.
    stiffness = 2.0 * AEX / (MU0 * MS) * exchange_lambda
    mh = cross(m, h)
    columns: list[list[float]] = []
    for tangent in basis:
        dh = [0.0, 0.0, HK * tangent[2]]
        for axis in range(3):
            dh[axis] -= stiffness * tangent[axis]
        d_mh = add(cross(tangent, h), cross(m, dh))
        d_mmh = add(
            cross(tangent, mh),
            cross(m, add(cross(tangent, h), cross(m, dh))),
        )
        derivative = scale(
            add(d_mh, scale(d_mmh, ALPHA)),
            -GAMMA0 / (1.0 + ALPHA**2),
        )
        derivative = add(derivative, scale(cross([0.0, 0.0, 1.0], tangent), -omega))
        columns.append([dot(basis[0], derivative), dot(basis[1], derivative)])
    return [[columns[column][row] for column in range(2)] for row in range(2)]


def finite_difference_tangent(m: list[float], omega: float, exchange_lambda: float) -> list[list[float]]:
    basis = tangent_basis(m)
    epsilon = 1.0e-6
    columns: list[list[float]] = []
    for tangent in basis:
        plus = [m[i] + epsilon * tangent[i] for i in range(3)]
        minus = [m[i] - epsilon * tangent[i] for i in range(3)]
        fp = rotating_rhs(plus, m, omega, exchange_lambda)
        fm = rotating_rhs(minus, m, omega, exchange_lambda)
        derivative = [(fp[i] - fm[i]) / (2.0 * epsilon) for i in range(3)]
        columns.append([dot(basis[0], derivative), dot(basis[1], derivative)])
    return [[columns[column][row] for column in range(2)] for row in range(2)]


def tangent_multipliers(jacobian: list[list[float]], period: float) -> tuple[complex, complex]:
    trace = jacobian[0][0] + jacobian[1][1]
    determinant = jacobian[0][0] * jacobian[1][1] - jacobian[0][1] * jacobian[1][0]
    discriminant = cmath.sqrt(complex(trace * trace - 4.0 * determinant, 0.0))
    eigenvalues = ((trace + discriminant) / 2.0, (trace - discriminant) / 2.0)
    return tuple(cmath.exp(value * period) for value in eigenvalues)  # type: ignore[return-value]


def check_leading_multipliers(actual: list[complex], full_spectrum: list[complex]) -> float:
    """Match without reusing a mode, allowing genuine ties at the cutoff."""
    count = len(actual)
    require(0 < count <= len(full_spectrum), "invalid number of leading multipliers")
    reference = np.asarray(full_spectrum, dtype=complex)
    observed = np.asarray(actual, dtype=complex)
    require(np.isfinite(reference).all() and np.isfinite(observed).all(), "non-finite multiplier")
    # Matching alone would allow an exact but subleading pair to replace a
    # requested leading pair. Check ordered radii as well as complex values.
    radii = np.sort(np.abs(reference))[::-1][:count]
    observed_radii = np.sort(np.abs(observed))[::-1]
    rank_error = np.max(np.abs(radii - observed_radii) / np.maximum(radii, 1.0e-30))
    distances = np.abs(observed[:, None] - reference) / np.maximum(np.abs(reference), 1.0e-30)
    rows, cols = linear_sum_assignment(distances)
    error = float(max(rank_error, np.max(distances[rows, cols])))
    require(error <= MULTIPLIER_RTOL, f"leading full-LLG tangent multiplier mismatch: {error:.3g}")
    return error


def _decode_pairs(values: list[list[float]]) -> list[complex]:
    return [complex(float(pair[0]), float(pair[1])) for pair in values]


def _check_spectrum_identity(
    manifest: dict[str, Any],
    records: list[dict[str, Any]],
    expected_count: int,
    *,
    expected_backend: str,
    expected_device: str,
) -> None:
    require(manifest.get("schema_version") == "fullmag.floquet_stability.v1", "wrong Floquet artifact schema")
    require(manifest.get("state") == "completed", "periodic driven 2B Floquet artifact is not completed")
    require(manifest.get("source_orbit_kind") == "periodic_driven_frc_2b", "source orbit was not classified as driven 2B")
    require(
        manifest.get("resolved_backend") == expected_backend
        and manifest.get("resolved_device") == expected_device,
        f"result is not FEM {expected_device.upper()}",
    )
    require(manifest.get("resolved_precision") == "double", "result is not FP64")
    if expected_device == "gpu":
        require(manifest.get("requested_device") == "gpu", "Hill manifest lost the explicit GPU request")
        require(
            manifest.get("engine") == "mfem_cuda_periodic_fourier_hill_v1",
            "periodic Hill manifest reports the wrong GPU executor",
        )
    require(manifest.get("bloch_phase_convention") == "exp_minus_i_q_dot_delta_r", "wrong Bloch phase convention")
    require(manifest.get("goldstone_policy") == "not_applicable_for_driven_2b", "driven 2B incorrectly requests a Goldstone mode")
    require(manifest.get("sample_count") == len(records) == expected_count, "wrong number of point/Q Floquet records")
    require(manifest.get("source_rf_cos_a_per_m") == [HD, 0.0, 0.0], "RF cosine quadrature changed")
    require(manifest.get("source_rf_sin_a_per_m") == [0.0, HD, 0.0], "RF sine quadrature changed")
    pairs = manifest.get("periodic_pairs")
    require(isinstance(pairs, list) and pairs, "source orbit is missing periodic seam pairs")
    require({pair.get("pair_id") for pair in pairs} == {"x_faces"}, "source orbit does not use only x_faces seams")
    for pair in pairs:
        translation = pair.get("translation_m")
        require(isinstance(translation, list) and len(translation) == 3, "missing periodic translation")
        require(math.isclose(float(translation[0]), CELL_X, rel_tol=0.0, abs_tol=1.0e-14), "x period changed")
        require(abs(float(translation[1])) <= 1.0e-14 and abs(float(translation[2])) <= 1.0e-14, "periodic translation is not x-only")
    certificate = manifest.get("periodic_mesh_certificate")
    require(isinstance(certificate, dict) and certificate.get("certificate_status") == "accepted", "periodic mesh certificate is missing/unaccepted")


def check(
    floquet_dir: Path,
    frc_dir: Path,
    *,
    original_grid: bool = False,
    expected_backend: str = "fem",
    expected_device: str = "cpu",
) -> dict[str, Any]:
    selected = BRANCH_POINTS if original_grid else tuple(sorted((*BRANCH_POINTS, SPATIAL_POINT)))
    signed = (QX,) if original_grid else (QX, Q_LONG)
    sectors = (0.0, *(sign * wave for wave in signed for sign in (+1, -1)))
    grid = {(qx, 0.0, 0.0) for qx in sectors}
    manifest = read_json(floquet_dir / "manifest.json")
    records = [json.loads(line) for line in (floquet_dir / "spectra.jsonl").read_text(encoding="utf-8").splitlines() if line.strip()]
    expected_count = len(selected) * len(grid)
    _check_spectrum_identity(
        manifest,
        records,
        expected_count,
        expected_backend=expected_backend,
        expected_device=expected_device,
    )
    if expected_device == "gpu":
        for record in records:
            require_fem_execution(
                record,
                expected_backend=expected_backend,
                expected_device=expected_device,
                expected_executor="mfem_cuda_periodic_fourier_hill_v1",
                minimum_linear_solve_count=2,
            )

    plan_bytes = (frc_dir / "resolved_fem_orbit_plan.json").read_bytes()
    frc_manifest_bytes = (frc_dir / "frc_manifest.json").read_bytes()
    frc_manifest = json.loads(frc_manifest_bytes)
    if expected_device == "gpu":
        require_source_manifest_pin(manifest, frc_manifest_bytes)
    require_hill_device(frc_manifest.get("provenance"), records, expected_device=expected_device)
    require(frc_manifest.get("points") == "points.jsonl", "unexpected FRC index")
    raw_rows = (frc_dir / "points.jsonl").read_bytes().splitlines(keepends=True)
    require(all(line.endswith(b"\n") for line in raw_rows), "unsealed FRC point index")
    rows = [json.loads(line) for line in raw_rows]
    check_branch_history(frc_manifest, rows)
    folds = frc_manifest["fold_brackets"]
    require(
        [fold["kind"] for fold in folds] == ["minimum_frequency", "maximum_frequency"],
        "PALC did not cross the two FRC folds",
    )
    require(
        BRANCH_POINTS[0] < min(folds[0]["point_indices"])
        and max(folds[0]["point_indices"]) < BRANCH_POINTS[1] < min(folds[1]["point_indices"])
        and max(folds[1]["point_indices"]) < BRANCH_POINTS[2],
        "Floquet samples do not cover the three branches separated by the PALC folds",
    )
    provenance = frc_manifest.get("provenance", {})
    require(
        hashlib.sha256(plan_bytes).hexdigest() == provenance.get("resolved_plan_sha256"),
        "saved source FEM plan does not match the FRC source-plan SHA pin",
    )
    require(
        manifest.get("source_physics_sha256") == provenance.get("resolved_physics_sha256"),
        "Floquet stage and FRC source do not share the same source-physics digest",
    )
    plan = json.loads(plan_bytes)
    require(
        plan.get("use_consistent_mass") is None or isinstance(plan.get("use_consistent_mass"), bool),
        "source plan has an invalid consistent-mass selection",
    )
    mesh = plan["mesh"]
    nodes = mesh["nodes"]
    require(len(nodes) > 0, "resolved P1 source mesh is empty")
    require(plan.get("fe_order") == 1, "source orbit is not P1")
    source_fingerprint = manifest["source_mesh_topology_fingerprint_v6"]
    active_nodes, _magnetic_elements, pairs = magnetic_mesh_topology(plan)
    magnetic_set = set(active_nodes)
    exchange_by_q = {qx: p1_bloch_exchange_eigenvalues(plan, qx) for qx in sectors}
    reduction_count = exchange_by_q[0.0][1]
    require(reduction_count <= 28, f"K=3/K+1 Hill dimension exceeds the native cap: N_reduced={reduction_count}")
    require(exchange_by_q[0.0][0][0] <= 1.0e-8 / (CELL_X * CELL_X), "Gamma P1 exchange pencil has a nonzero constant mode")
    for wave in signed:
        require(
            np.allclose(exchange_by_q[wave][0], exchange_by_q[-wave][0], rtol=1.0e-10, atol=0.0),
            "P1 exchange spectra are not reciprocal in signed Q",
        )

    by_key: dict[tuple[int, tuple[float, float, float]], dict[str, Any]] = {}
    for record in records:
        point_index = record["source_point_index"]
        require(type(point_index) is int, "invalid source point index")
        q = tuple(
            bounded(value, "modulation Q", math.inf, low=-math.inf)
            for value in record["modulation_q_rad_per_m"]
        )
        require(len(q) == 3 and q in grid, f"unexpected signed modulation Q {q!r}")
        key = (point_index, q)
        require(key not in by_key, f"duplicate source point/Q result {key!r}")
        require(record.get("source_mesh_topology_fingerprint_v6") == source_fingerprint, "Floquet record uses another source mesh")
        by_key[key] = record
    require(set(by_key) == {(point, q) for point in selected for q in grid}, "selected source points or signed Q sectors are missing")

    maximum_hill_error = 0.0
    maximum_multiplier_error = 0.0
    spectral_radii: dict[tuple[int, float], float] = {}
    for point_index in selected:
        frames, phase_digest = read_frc_frames(
            frc_dir,
            frc_manifest,
            point_index,
            len(nodes),
            magnetic_set,
            expected_backend=expected_backend,
            expected_device=expected_device,
        )
        point = rows[point_index]
        require(point.get("phase_samples_sha256") == phase_digest, "wrong FRC point phase digest")
        point_hash = hashlib.sha256(raw_rows[point_index]).hexdigest()
        omega = float(point["angular_frequency_rad_s"])
        require(omega > 0.0 and math.isfinite(omega), f"source point {point_index} has invalid pump frequency")
        period = math.tau / omega
        for q in grid:
            record = by_key[(point_index, q)]
            require(record.get("source_point_certificate_sha256") == point_hash, f"source point {point_index} certificate digest changed")
            require(record.get("source_phase_samples_sha256") == phase_digest, f"source point {point_index} phase bytes changed")
            require(math.isclose(float(record["pump_angular_frequency_rad_s"]), omega, rel_tol=1.0e-12), "pump frequency differs from the pinned source point")
            require(record.get("fixed_pump_phase_rad") == 0.0, "fixed pump phase changed")
            require(record.get("source_relative_llg_residual") == point["relative_llg_residual"], "source residual differs")
            require(record.get("pump_rf_cos_a_per_m") == [HD, 0.0, 0.0], "per-record RF cosine changed")
            require(record.get("pump_rf_sin_a_per_m") == [0.0, HD, 0.0], "per-record RF sine changed")
            analysis = record["analysis"]
            check_hill_certificates(
                analysis, temporal_replicas=True, goldstone=False, omega=omega,
                num_exponents=6, saved_phases=len(frames), reduced_nodes=reduction_count,
                expected_device=expected_device,
                execution_row=record if expected_device == "gpu" else None,
                expected_executor=(
                    "mfem_cuda_periodic_fourier_hill_v1"
                    if expected_device == "gpu"
                    else None
                ),
            )
            maximum_hill_error = max(maximum_hill_error, analysis["max_backward_error"])
            require(analysis["active_node_count"] == len(active_nodes), "magnetic P1 node count differs")
            require(analysis["hill_harmonics"] == 3, "expected the K=3 forced-response example")

        # Ignore the explicit air halo. The homogeneous magnetic body and
        # uniaxial law make its rotating-frame state one static vector.
        rotating_samples: list[list[float]] = []
        max_spatial_variation = 0.0
        for phase_index, frame in enumerate(frames):
            phase = math.tau * phase_index / len(frames)
            rotated = [rotate_z(frame[node], -phase) for node in active_nodes]
            mean = [sum(vector[axis] for vector in rotated) / len(rotated) for axis in range(3)]
            max_spatial_variation = max(
                max_spatial_variation,
                max(norm([vector[axis] - mean[axis] for axis in range(3)]) for vector in rotated),
            )
            rotating_samples.append(mean)
            for pair in pairs:
                node_a, node_b = int(pair["node_a"]), int(pair["node_b"])
                if node_a not in magnetic_set:
                    continue
                mismatch = norm([frame[node_a][axis] - frame[node_b][axis] for axis in range(3)])
                require(mismatch <= 1.0e-6, f"source Gamma orbit is discontinuous at x seam, point {point_index}")
        mstar = [sum(vector[axis] for vector in rotating_samples) / len(rotating_samples) for axis in range(3)]
        max_time_variation = max(
            norm([vector[axis] - mstar[axis] for axis in range(3)]) for vector in rotating_samples
        )
        require(max_spatial_variation <= 2.0e-4, f"source orbit is not spatially uniform at point {point_index}")
        require(max_time_variation <= 2.0e-4, f"source orbit is not stationary in the rotating frame at point {point_index}")
        require(abs(norm(mstar) - 1.0) <= 2.0e-5, f"rotating-frame source magnetization is not unit length at point {point_index}")
        rhs = rotating_rhs(mstar, mstar, omega, 0.0)
        rhs_scale = max(GAMMA0 * (HB + HK), omega, 1.0)
        require(norm(rhs) / rhs_scale <= 2.0e-5, f"independent full-LLG rotating-frame residual failed at point {point_index}")

        for qx in sectors:
            q = (qx, 0.0, 0.0)
            eigenvalues, _, _mass_method = exchange_by_q[qx]
            exchange_lambda = float(eigenvalues[0])
            analytic = exact_tangent(mstar, omega, exchange_lambda)
            finite_difference = finite_difference_tangent(mstar, omega, exchange_lambda)
            matrix_scale = max(max(abs(value) for row in analytic for value in row), 1.0)
            tangent_error = max(
                abs(analytic[i][j] - finite_difference[i][j])
                for i in range(2)
                for j in range(2)
            ) / matrix_scale
            require(tangent_error <= 2.0e-6, f"exact tangent differs from full-RHS differential at point {point_index}, Q={q}")
            # The uniform circular pump separates in the P1 exchange basis.
            # Collect both tangent roots of every band before sorting by growth.
            expected_multipliers = [
                value
                for lam in eigenvalues
                for value in tangent_multipliers(exact_tangent(mstar, omega, float(lam)), period)
            ]
            actual_multipliers = _decode_pairs(by_key[(point_index, q)]["analysis"]["multipliers"])
            spectral_radii[(point_index, qx)] = max(abs(value) for value in actual_multipliers)
            try:
                error = check_leading_multipliers(actual_multipliers, expected_multipliers)
            except AssertionError as exc:
                raise AssertionError(f"point {point_index}, Q={q}: {exc}") from exc
            maximum_multiplier_error = max(maximum_multiplier_error, error)

        for wave in signed:
            plus = _decode_pairs(by_key[(point_index, (wave, 0.0, 0.0))]["analysis"]["multipliers"])
            minus = _decode_pairs(by_key[(point_index, (-wave, 0.0, 0.0))]["analysis"]["multipliers"])
            check_leading_multipliers(plus, [value.conjugate() for value in minus])

    gamma_radii = [spectral_radii[(index, 0.0)] for index in selected]
    require(
        all((radius > 1.0 if i == BRANCH_POINTS[1] else radius < 1.0)
            for i, radius in zip(selected, gamma_radii)),
        "Gamma stability does not separate the three FRC branches",
    )
    require(
        all(spectral_radii[(index, q)] < 1.0 for index in selected for q in (+QX, -QX)),
        "unexpected instability for the 160 nm modulation",
    )
    spatial_metrics: dict[str, float] | None = None
    if not original_grid:
        for index in selected:
            grows = index in (SPATIAL_POINT, BRANCH_POINTS[1])
            for q in (+Q_LONG, -Q_LONG):
                radius = spectral_radii[(index, q)]
                require(radius > 1.0 if grows else radius < 1.0,
                        f"wrong 480 nm stability at point {index}, Q={q}")
        spatial_metrics = {
            "gamma": spectral_radii[SPATIAL_POINT, 0.0],
            "q_480nm": spectral_radii[SPATIAL_POINT, Q_LONG],
            "q_160nm": spectral_radii[SPATIAL_POINT, QX],
        }
    mass_name = exchange_by_q[0.0][2]
    exchange_ratio = exchange_by_q[+QX][0][0] / (QX * QX)
    return {
        "active_nodes": len(active_nodes),
        "reduced_nodes": reduction_count,
        "k_plus_1_complex_dimension": 2 * reduction_count * 9,
        "mass_method": mass_name,
        "lambda_min_q_over_q_squared": float(exchange_ratio),
        "max_hill_backward_error": maximum_hill_error,
        "max_relative_tangent_multiplier_error": maximum_multiplier_error,
        "gamma_spectral_radii": [float(radius) for radius in gamma_radii],
        "matched_multipliers": 6 * len(records),
        "goldstone_certified": False,
        "spatial_point_radii": spatial_metrics,
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--floquet-dir", required=True, type=Path, help="directory containing floquet_stability/manifest.json and spectra.jsonl")
    parser.add_argument("--frc-dir", required=True, type=Path, help="nonlinear_frc.zarr directory from the same run")
    parser.add_argument(
        "--original-grid", action="store_true",
        help="check the archived three-point, three-sector case without the 480 nm regression",
    )
    parser.add_argument("--expected-device", choices=("cpu", "gpu"), default="cpu")
    args = parser.parse_args()
    result = check(
        args.floquet_dir,
        args.frc_dir,
        original_grid=args.original_grid,
        expected_device=args.expected_device,
    )
    print("PASS forced 2B oracle: " + json.dumps(result, sort_keys=True, allow_nan=False))


if __name__ == "__main__":
    main()
