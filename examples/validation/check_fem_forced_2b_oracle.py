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
from pathlib import Path
from typing import Any

import numpy as np
from scipy.linalg import eigh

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
Q_GRID = {(0.0, 0.0, 0.0), (+QX, 0.0, 0.0), (-QX, 0.0, 0.0)}
SELECTED_POINTS = (32, 320, 460)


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


def read_frc_frames(
    frc_dir: Path,
    point_index: int,
    expected_nodes: int,
    expected_magnetic_nodes: int,
) -> tuple[list[list[list[float]]], str, dict[str, Any]]:
    manifest = read_json(frc_dir / "frc_manifest.json")
    require(manifest.get("schema_version") == "fullmag.driven_frc.v1", "wrong FRC schema")
    require(manifest.get("state") == "completed", "source FRC branch is not completed")
    provenance = manifest["provenance"]
    require(provenance.get("resolved_backend") == "fem", "source orbit is not FEM")
    require(provenance.get("resolved_device") == "cpu", "source orbit is not CPU")
    require(provenance.get("resolved_precision") == "double", "source orbit is not FP64")
    require(provenance.get("method") == "hbm_s2", "source orbit is not HBM S2")
    require(provenance.get("regime") == "driven_frc", "source orbit is not driven FRC")
    require(provenance.get("magnetization_layout") == "phase-major, then node-major interleaved xyz", "unexpected FRC field layout")
    require(int(provenance.get("node_count", -1)) == expected_nodes, "FRC mesh node count differs from the resolved plan")
    require(
        int(provenance.get("magnetic_node_count", -1)) == expected_magnetic_nodes,
        "FRC active-node count differs from the magnetic P1 segment",
    )
    phase_grid = provenance["orbital_phase_rad"]
    phase_count = int(phase_grid["count"])
    require(phase_grid["start"] == 0.0, "FRC phase grid does not start at zero")
    require(math.isclose(float(phase_grid["step"]), math.tau / phase_count, rel_tol=0.0, abs_tol=1.0e-14), "FRC phase grid is not uniform")
    require(phase_count == 24, "unexpected FRC output phase count")

    index_path = frc_dir / str(manifest["points"])
    point_rows: dict[int, tuple[dict[str, Any], bytes]] = {}
    for raw in index_path.read_bytes().splitlines(keepends=True):
        require(raw.endswith(b"\n"), "FRC point index contains an unsealed row")
        row = json.loads(raw)
        point_rows[int(row["index"])] = (row, raw)
    require(point_index in point_rows, f"selected FRC point {point_index} is absent")
    point, point_bytes = point_rows[point_index]
    require(float(point["relative_llg_residual"]) <= 1.0e-8, f"FRC point {point_index} residual is too large")
    stage_dir = frc_dir / "stages" / f"stage_{point_index:04d}_orbit"
    stage_manifest = read_json(stage_dir / "manifest.json")
    require(stage_manifest.get("complete") is True, f"FRC point {point_index} phase samples are incomplete")
    require(stage_manifest.get("field_sample_count") == phase_count, f"FRC point {point_index} phase count changed")
    array_dir = stage_dir / "fields" / "m"
    array_meta = read_json(array_dir / ".zarray")
    width = 3 * expected_nodes
    require(array_meta.get("zarr_format") == 2, "unsupported FRC Zarr format")
    require(array_meta.get("shape") == [phase_count, width], "FRC phase-array shape changed")
    require(array_meta.get("chunks") == [1, width], "FRC phase-array chunk layout changed")
    require(array_meta.get("dtype") == "<f8" and array_meta.get("order") == "C", "FRC phase-array encoding changed")
    require(array_meta.get("compressor") is None and array_meta.get("filters") is None, "FRC phase array is compressed unexpectedly")
    phase_bytes: list[bytes] = []
    frames: list[list[list[float]]] = []
    digest = hashlib.sha256()
    for phase in range(phase_count):
        chunk = (array_dir / f"{phase}.0").read_bytes()
        require(len(chunk) == width * 8, f"phase {phase} has the wrong FRC chunk length")
        phase_bytes.append(chunk)
        digest.update(chunk)
        values = [value[0] for value in __import__("struct").iter_unpack("<d", chunk)]
        frames.append([values[3 * node : 3 * node + 3] for node in range(expected_nodes)])
    return frames, digest.hexdigest(), {
        "manifest": manifest,
        "provenance": provenance,
        "point": point,
        "point_row_sha256": hashlib.sha256(point_bytes).hexdigest(),
        "phase_count": phase_count,
        "phase_frames": frames,
    }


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


def p1_bloch_exchange_eigenvalue(plan: dict[str, Any], qx: float) -> tuple[float, int, str]:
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
    eigenvalue = float(eigh(stiffness, mass, subset_by_index=[0, 0], eigvals_only=True, check_finite=True)[0])
    require(eigenvalue >= -1.0e-8 / (CELL_X * CELL_X), "reduced P1 exchange pencil has a negative minimum eigenvalue")
    eigenvalue = max(eigenvalue, 0.0)
    mass_name = "consistent" if consistent_mass else "lumped"
    continuum = qx * qx
    if qx != 0.0:
        require(0.85 <= eigenvalue / continuum <= 1.15, "resolved P1 Bloch exchange does not resolve the selected Q")
    return eigenvalue, size, mass_name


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
    exchange_field = 2.0 * AEX / (MU0 * MS) * exchange_lambda
    # The Bloch exchange increment vanishes at the source state; retain the
    # full tangent stiffness as an added linear field.
    del exchange_field
    mh = cross(m, h)
    columns: list[list[float]] = []
    for tangent in basis:
        dh = [0.0, 0.0, HK * tangent[2]]
        stiffness = 2.0 * AEX / (MU0 * MS) * exchange_lambda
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


def _decode_pairs(values: list[list[float]]) -> list[complex]:
    return [complex(float(pair[0]), float(pair[1])) for pair in values]


def _check_spectrum_identity(manifest: dict[str, Any], records: list[dict[str, Any]], expected_count: int) -> None:
    require(manifest.get("schema_version") == "fullmag.floquet_stability.v1", "wrong Floquet artifact schema")
    require(manifest.get("state") == "completed", "periodic driven 2B Floquet artifact is not completed")
    require(manifest.get("source_orbit_kind") == "periodic_driven_frc_2b", "source orbit was not classified as driven 2B")
    require(manifest.get("resolved_backend") == "fem" and manifest.get("resolved_device") == "cpu", "result is not FEM CPU")
    require(manifest.get("resolved_precision") == "double", "result is not FP64")
    require(manifest.get("bloch_phase_convention") == "exp_minus_i_q_dot_delta_r", "wrong Bloch phase convention")
    require(manifest.get("goldstone_policy") == "not_applicable_for_driven_2b", "driven 2B incorrectly requests a Goldstone mode")
    require(manifest.get("sample_count") == expected_count, "wrong number of point/Q Floquet records")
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


def check(floquet_dir: Path, frc_dir: Path) -> None:
    manifest = read_json(floquet_dir / "manifest.json")
    records = [json.loads(line) for line in (floquet_dir / "spectra.jsonl").read_text(encoding="utf-8").splitlines() if line.strip()]
    expected_count = len(SELECTED_POINTS) * len(Q_GRID)
    _check_spectrum_identity(manifest, records, expected_count)

    plan_bytes = (frc_dir / "resolved_fem_orbit_plan.json").read_bytes()
    frc_manifest = read_json(frc_dir / "frc_manifest.json")
    folds = frc_manifest.get("fold_brackets", [])
    require(
        [fold["kind"] for fold in folds] == ["minimum_frequency", "maximum_frequency"],
        "PALC did not cross the two FRC folds",
    )
    require(
        SELECTED_POINTS[0] < min(folds[0]["point_indices"])
        and max(folds[0]["point_indices"]) < SELECTED_POINTS[1] < min(folds[1]["point_indices"])
        and max(folds[1]["point_indices"]) < SELECTED_POINTS[2],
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
    exchange_by_q: dict[float, tuple[float, int, str]] = {}
    for qx in (0.0, +QX, -QX):
        exchange_by_q[qx] = p1_bloch_exchange_eigenvalue(plan, qx)
    reduction_count = exchange_by_q[0.0][1]
    require(reduction_count <= 28, f"K=3/K+1 Hill dimension exceeds the native cap: N_reduced={reduction_count}")
    require(exchange_by_q[0.0][0] <= 1.0e-8 / (CELL_X * CELL_X), "Gamma P1 exchange pencil has a nonzero constant mode")
    require(abs(exchange_by_q[+QX][0] - exchange_by_q[-QX][0]) <= 1.0e-12 * exchange_by_q[+QX][0], "P1 exchange spectra are not reciprocal in signed Q")

    by_key: dict[tuple[int, tuple[float, float, float]], dict[str, Any]] = {}
    for record in records:
        point_index = int(record["source_point_index"])
        q = tuple(float(value) for value in record["modulation_q_rad_per_m"])
        require(len(q) == 3 and q in Q_GRID, f"unexpected signed modulation Q {q!r}")
        key = (point_index, q)
        require(key not in by_key, f"duplicate source point/Q result {key!r}")
        require(record.get("source_mesh_topology_fingerprint_v6") == source_fingerprint, "Floquet record uses another source mesh")
        by_key[key] = record
    require(set(by_key) == {(point, q) for point in SELECTED_POINTS for q in Q_GRID}, "selected source points or signed Q sectors are missing")

    maximum_hill_error = 0.0
    maximum_multiplier_error = 0.0
    spectral_radii: dict[tuple[int, float], float] = {}
    for point_index in SELECTED_POINTS:
        frames, phase_digest, source = read_frc_frames(frc_dir, point_index, len(nodes), len(active_nodes))
        point = source["point"]
        point_hash = source["point_row_sha256"]
        omega = float(point["angular_frequency_rad_s"])
        period = math.tau / omega
        require(omega > 0.0 and math.isfinite(omega), f"source point {point_index} has invalid pump frequency")
        for q in Q_GRID:
            record = by_key[(point_index, q)]
            require(record.get("source_point_certificate_sha256") == point_hash, f"source point {point_index} certificate digest changed")
            require(record.get("source_phase_samples_sha256") == phase_digest, f"source point {point_index} phase bytes changed")
            require(math.isclose(float(record["pump_angular_frequency_rad_s"]), omega, rel_tol=1.0e-12), "pump frequency differs from the pinned source point")
            require(record.get("pump_rf_cos_a_per_m") == [HD, 0.0, 0.0], "per-record RF cosine changed")
            require(record.get("pump_rf_sin_a_per_m") == [0.0, HD, 0.0], "per-record RF sine changed")
            analysis = record["analysis"]
            hill_error = float(analysis["max_backward_error"])
            maximum_hill_error = max(maximum_hill_error, hill_error)
            require(hill_error <= 1.0e-8, f"Hill residual failed at point {point_index}, Q={q}")
            require(float(analysis["spectrum_refinement_relative_error"]) <= 1.0e-5, f"K/K+1 refinement failed at point {point_index}, Q={q}")
            require(float(analysis["maximum_outer_harmonic_fraction"]) <= 1.0e-3, f"outer Hill tail too large at point {point_index}, Q={q}")
            replica = analysis.get("replica_shift_relative_error")
            require(replica is not None and float(replica) <= 1.0e-5, f"temporal replica certificate failed at the same Q={q}")
            require(int(analysis["refinement_hill_harmonics"]) > int(analysis["hill_harmonics"]), "Hill truncation was not refined")
            require(analysis.get("goldstone_multiplier_distance") is None, f"forced 2B Q={q} must not be certified as Goldstone")
            require(int(analysis["active_node_count"]) == len(active_nodes), "Floquet active-node count differs from the magnetic P1 segment")
            require(int(analysis["complex_matrix_dimension"]) <= 512, "reported Floquet matrix exceeds the 512 complex-dimension cap")
            require(
                2 * reduction_count * (2 * int(analysis["refinement_hill_harmonics"]) + 1) <= 512,
                f"K+1 Floquet matrix exceeds the 512 complex-dimension cap at Q={q}",
            )
            exponents = _decode_pairs(analysis["exponents_per_s"])
            multipliers = _decode_pairs(analysis["multipliers"])
            require(exponents and len(exponents) == len(multipliers), "empty or misaligned Floquet spectrum")
            for exponent, multiplier in zip(exponents, multipliers):
                expected = cmath.exp(exponent * period)
                require(relative_error(multiplier, expected) <= 2.0e-8, f"multiplier != exp(mu*T) at point {point_index}, Q={q}")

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

        for qx in (0.0, +QX, -QX):
            q = (qx, 0.0, 0.0)
            exchange_lambda, _, _mass_method = exchange_by_q[qx]
            analytic = exact_tangent(mstar, omega, exchange_lambda)
            finite_difference = finite_difference_tangent(mstar, omega, exchange_lambda)
            matrix_scale = max(max(abs(value) for row in analytic for value in row), 1.0)
            tangent_error = max(
                abs(analytic[i][j] - finite_difference[i][j])
                for i in range(2)
                for j in range(2)
            ) / matrix_scale
            require(tangent_error <= 2.0e-6, f"exact tangent differs from full-RHS differential at point {point_index}, Q={q}")
            expected_multipliers = tangent_multipliers(analytic, period)
            actual_multipliers = _decode_pairs(by_key[(point_index, q)]["analysis"]["multipliers"])
            spectral_radii[(point_index, qx)] = max(abs(value) for value in actual_multipliers)
            available = actual_multipliers[:]
            for expected in expected_multipliers:
                index = min(range(len(available)), key=lambda candidate: relative_error(available[candidate], expected))
                actual = available.pop(index)
                error = relative_error(actual, expected)
                maximum_multiplier_error = max(maximum_multiplier_error, error)
                require(error <= 5.0e-2, f"full-LLG tangent multiplier mismatch at point {point_index}, Q={q}: relative error={error:.3g}")

        plus = _decode_pairs(by_key[(point_index, (QX, 0.0, 0.0))]["analysis"]["multipliers"])
        minus = _decode_pairs(by_key[(point_index, (-QX, 0.0, 0.0))]["analysis"]["multipliers"])
        require(len(plus) == len(minus), "signed Q spectra have different sizes")
        for value in plus:
            index = min(range(len(minus)), key=lambda candidate: min(relative_error(minus[candidate], value), relative_error(minus[candidate], value.conjugate())))
            matched = minus.pop(index)
            require(min(relative_error(matched, value), relative_error(matched, value.conjugate())) <= 5.0e-5, f"signed +/-Q Bloch multiplier spectra disagree at point {point_index}")

    gamma_radii = [spectral_radii[(index, 0.0)] for index in SELECTED_POINTS]
    require(gamma_radii[0] < 1.0 < gamma_radii[1] and gamma_radii[2] < 1.0,
            "Gamma stability does not separate the three FRC branches")
    require(
        all(spectral_radii[(index, q)] < 1.0 for index in SELECTED_POINTS for q in (+QX, -QX)),
        "unexpected nonzero-Q instability in the exchange-controlled example",
    )
    mass_name = exchange_by_q[0.0][2]
    exchange_ratio = exchange_by_q[+QX][0] / (QX * QX)
    print(
        "PASS forced 2B oracle: "
        f"active_nodes={len(active_nodes)}, N_reduced={reduction_count}, "
        f"K+1 dimension={2 * reduction_count * 9}, Ms mass={mass_name}, "
        f"lambda_min(Q)/Q^2={exchange_ratio:.6g}, "
        f"max Hill backward error={maximum_hill_error:.4e}, "
        f"max relative tangent multiplier error={maximum_multiplier_error:.4e}, "
        f"Gamma spectral radii={[round(radius, 8) for radius in gamma_radii]}, "
        "pinned Gamma pump, signed seam phases, exact full-LLG tangent, "
        "K/K+1 and no-Goldstone certificate"
    )


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--floquet-dir", required=True, type=Path, help="directory containing floquet_stability/manifest.json and spectra.jsonl")
    parser.add_argument("--frc-dir", required=True, type=Path, help="nonlinear_frc.zarr directory from the same run")
    args = parser.parse_args()
    check(args.floquet_dir, args.frc_dir)


if __name__ == "__main__":
    main()
