"""Check signed-Q symmetries and an independent demag reference for the 2B example.

Usage: pass the Floquet artifact directory and the source stage directory that
contains ``nonlinear_frc.zarr``. Set ``--recompute`` to independently assemble
P1 exchange and P2 Poisson, solve the driven orbit, and propagate all tangent
columns. Set OPENBLAS_NUM_THREADS=1 for the small dense linear systems.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
from pathlib import Path

import numpy as np
from scipy.optimize import linear_sum_assignment

if __package__:
    from ._fem_execution_attestation import (
        require_fem_execution,
        require_orbit_point_identity,
        require_hill_device,
        require_source_manifest_pin,
    )
    from ._fem_spectral_certificates import check_hill_certificates
    from ._fem_forced_2b_monodromy import REFERENCE_MULTIPLIER_ABS_TOL, recompute as integrate
else:
    from _fem_execution_attestation import (
        require_fem_execution,
        require_orbit_point_identity,
        require_hill_device,
        require_source_manifest_pin,
    )
    from _fem_spectral_certificates import check_hill_certificates
    from _fem_forced_2b_monodromy import REFERENCE_MULTIPLIER_ABS_TOL, recompute as integrate

CELL_LENGTH_M = 40.0e-9
MAGNETIC_WIDTH_M = 8.0e-9
AIRBOX_HALO_M = 8.0e-9
ELEMENT_SIZE_M = 14.0e-9
MS_A_PER_M = 140.0e3
AEX_J_PER_M = 3.7e-12
ALPHA = 0.024
BIAS_B_T = 0.32
RF_COS_A_PER_M = [1.0e3, 0.0, 0.0]
RF_SIN_A_PER_M = [0.0, 1.0e3, 0.0]
PUMP_FREQUENCY_HZ = 13.9e9
REFERENCE_NODE_COUNT = 66
REFERENCE_TET4_COUNT = 220
REFERENCE_MAGNETIC_TET4_COUNT = 60
REFERENCE_MAGNETIC_NODE_COUNT = 30
QX_RAD_PER_M = math.pi / (2.0 * CELL_LENGTH_M)

# Independent Python source-mesh / monodromy reference from audit #773. The
# 5e-4 absolute tolerance is >1e9 times the measured Hill/monodromy difference
# (1.68e-13) yet about 19 times smaller than the nearest scale mutation's
# radius shift (0.009762 for scale=2).
REFERENCE_SPECTRAL_RADIUS = {
    0.0: 0.917244672217,
    1.0e2: 0.917244672233,
    -QX_RAD_PER_M: 0.894639255042,
    QX_RAD_PER_M: 0.894639255042,
}
REFERENCE_RADIUS_ABS_TOL = 5.0e-4

# Leading six multipliers from independent P1/P2 assembly and direct
# integration of the tangent equation for one 13.9 GHz drive period.
# Conjugate sectors are unordered, including the nearly degenerate pairs.
REFERENCE_MULTIPLIERS = {
    0.0: [
        [-0.8338942904374465, 0.3820446323223835],
        [-0.8338942904374465, -0.3820446323223835],
        [0.4751307375556746, -0.4066434544852253],
        [0.4751307375556746, 0.4066434544852253],
        [0.4570723689612931, -0.4259104007746565],
        [0.4570723689612931, 0.4259104007746565],
    ],
    1.0e2: [
        [-0.8338942907348310, -0.3820446317124686],
        [-0.8338942901345681, 0.3820446329435692],
        [0.4751310475977809, 0.4066431095386159],
        [0.4751304344208117, -0.4066437917415228],
        [0.4570726864816484, -0.4259100761932351],
        [0.4570720442178580, 0.4259107327441241],
    ],
    QX_RAD_PER_M: [
        [-0.08221382591299996, -0.8908536824251403],
        [-0.08183191668402046, 0.8908796673815129],
        [0.7111863630683533, 0.1859000517513904],
        [0.7110325959972823, -0.1864334365964863],
        [-0.07680437269874003, -0.5193243331683314],
        [-0.07772478716150573, 0.5191645622309389],
    ],
}
REFERENCE_MULTIPLIERS[-QX_RAD_PER_M] = [[x, -y] for x, y in REFERENCE_MULTIPLIERS[QX_RAD_PER_M]]


def _axial_q(vector: object) -> float:
    if (
        not isinstance(vector, list)
        or len(vector) != 3
        or any(type(value) not in (int, float) or not math.isfinite(value) for value in vector)
        or vector[1:] != [0.0, 0.0]
    ):
        raise ValueError("expected a finite axial modulation vector")
    return float(vector[0])


def _multiset_error(left: list[list[float]], right: list[list[float]]) -> float:
    x = np.asarray(left, dtype=float)
    y = np.asarray(right, dtype=float)
    if x.shape != y.shape or x.ndim != 2 or x.shape[1] != 2 or len(x) == 0:
        raise ValueError("the sectors must have equally sized nonempty complex spectra")
    if not np.isfinite(x).all() or not np.isfinite(y).all():
        raise ValueError("the sectors must contain finite multipliers")
    error = np.linalg.norm(x[:, None] - y[None, :], axis=2)
    rows, columns = linear_sum_assignment(error)
    return float(np.max(error[rows, columns]))


def _read_json(path: Path) -> dict:
    value = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(value, dict):
        raise ValueError(f"expected a JSON object in {path.name}")
    return value


def _require_vector_close(actual: object, expected: list[float], *, label: str, abs_tol: float = 1e-15) -> None:
    if not isinstance(actual, list) or len(actual) != len(expected):
        raise ValueError(f"{label} has the wrong vector shape")
    values = np.asarray(actual, dtype=float)
    target = np.asarray(expected, dtype=float)
    if not np.isfinite(values).all() or not np.allclose(values, target, rtol=1e-12, atol=abs_tol):
        raise ValueError(f"{label} does not match the independent reference configuration")


def _periodic_faces(pairs: object, translation_key: str) -> set[tuple[int, int]]:
    """One geometric translation covers two physical patches, magnet and air."""
    if not isinstance(pairs, list) or len(pairs) != 2:
        raise ValueError("the period needs both magnetic and air boundary pairs")
    markers: set[int] = set()
    result = set()
    for pair in pairs:
        if not isinstance(pair, dict) or pair.get("pair_id") != "x_faces" or pair.get("axis_hint") != "x":
            raise ValueError("expected the x_faces period along the x axis")
        _require_vector_close(
            pair.get(translation_key), [CELL_LENGTH_M, 0.0, 0.0], label="period translation"
        )
        a, b = pair.get("marker_a"), pair.get("marker_b")
        if type(a) is not int or type(b) is not int or a == b or a in markers or b in markers:
            raise ValueError("period markers must name four distinct boundary patches")
        markers.update((a, b))
        result.add((a, b))
    return result


def _check_periodic_facets(mesh: dict, nodes: np.ndarray, magnetic: np.ndarray) -> None:
    pairs = _periodic_faces(mesh.get("periodic_boundary_pairs"), "translation")
    facets = mesh.get("facets")
    indices = np.asarray(facets.get("nodes", []) if isinstance(facets, dict) else [])
    markers = np.asarray(mesh.get("boundary_markers", []))
    if (
        markers.ndim != 1
        or markers.dtype.kind not in "iu"
        or indices.dtype.kind not in "iu"
        or indices.shape != (3 * len(markers),)
        or np.any(indices < 0)
        or np.any(indices >= len(nodes))
    ):
        raise ValueError("source plan has invalid periodic surface connectivity")
    faces = indices.reshape(-1, 3)
    kinds = set()
    for a, b in pairs:
        left, right = faces[markers == a], faces[markers == b]
        if (
            not len(left) or len(left) != len(right)
            or np.any(abs(nodes[left, 0] + CELL_LENGTH_M / 2) > 1e-15)
            or np.any(abs(nodes[right, 0] - CELL_LENGTH_M / 2) > 1e-15)
        ):
            raise ValueError("period markers do not identify opposite signed cell faces")
        is_magnetic = np.all(magnetic[np.concatenate((left, right))], axis=1)
        if not np.all(is_magnetic == is_magnetic[0]):
            raise ValueError("a periodic boundary pair mixes magnetic and air facets")
        kinds.add(bool(is_magnetic[0]))
    if kinds != {True, False}:
        raise ValueError("the periodic faces must cover magnet and air")


def _assert_source_plan(plan: dict) -> np.ndarray:
    if (
        plan.get("fe_order") != 1
        or plan.get("enable_exchange") is not True
        or plan.get("enable_demag") is not True
        or plan.get("demag_realization") != "poisson_dirichlet"
        or plan.get("precision") != "double"
    ):
        raise ValueError("source plan is not the reference P1 FP64 exchange/demag problem")
    if not math.isclose(float(plan.get("hmax", math.nan)), ELEMENT_SIZE_M, rel_tol=1e-12, abs_tol=0.0):
        raise ValueError("source plan element size differs from the reference problem")

    material = plan.get("material")
    if not isinstance(material, dict) or any(
        not math.isclose(float(material.get(key, math.nan)), expected, rel_tol=1e-12, abs_tol=0.0)
        for key, expected in (
            ("saturation_magnetisation", MS_A_PER_M),
            ("exchange_stiffness", AEX_J_PER_M),
            ("damping", ALPHA),
        )
    ):
        raise ValueError("source plan material differs from the reference problem")
    expected_bias = BIAS_B_T / (4.0e-7 * math.pi)
    _require_vector_close(
        plan.get("external_field"), [0.0, 0.0, expected_bias], label="source plan bias field"
    )
    if not math.isclose(float(plan.get("gyromagnetic_ratio", math.nan)), 2.211e5, rel_tol=1e-12):
        raise ValueError("source plan gyromagnetic ratio differs from the reference problem")

    mesh = plan.get("mesh")
    if not isinstance(mesh, dict):
        raise ValueError("source plan is missing its resolved FEM mesh")
    nodes = np.asarray(mesh.get("nodes", []), dtype=float)
    cells = mesh.get("cells")
    if nodes.ndim != 2 or nodes.shape[1] != 3 or len(nodes) == 0 or not np.isfinite(nodes).all():
        raise ValueError("source plan mesh nodes are invalid")
    airbox_half = [CELL_LENGTH_M / 2, MAGNETIC_WIDTH_M / 2 + AIRBOX_HALO_M, MAGNETIC_WIDTH_M / 2 + AIRBOX_HALO_M]
    if not np.allclose(nodes.min(axis=0), -np.asarray(airbox_half), rtol=0.0, atol=1e-15) or not np.allclose(
        nodes.max(axis=0), airbox_half, rtol=0.0, atol=1e-15
    ):
        raise ValueError("source plan airbox geometry differs from the reference problem")
    if not isinstance(cells, dict):
        raise ValueError("source plan mesh is missing FEM connectivity")
    offsets = cells.get("offsets")
    connectivity = cells.get("nodes")
    markers = mesh.get("element_markers")
    if (
        not isinstance(offsets, list)
        or not isinstance(connectivity, list)
        or not isinstance(markers, list)
        or len(offsets) != len(markers) + 1
        or not markers
        or offsets[0] != 0
        or offsets[-1] != len(connectivity)
    ):
        raise ValueError("source plan mesh connectivity and material markers disagree")
    if (
        len(nodes) != REFERENCE_NODE_COUNT
        or len(markers) != REFERENCE_TET4_COUNT
        or any(offsets[element + 1] - offsets[element] != 4 for element in range(len(markers)))
    ):
        raise ValueError("source plan mesh counts differ from the 66-node, 220-tet4 reference mesh")
    magnetic_node_ids: set[int] = set()
    for element, marker in enumerate(markers):
        if marker != 1:
            continue
        start, stop = offsets[element], offsets[element + 1]
        if type(start) is not int or type(stop) is not int or not (0 <= start < stop <= len(connectivity)):
            raise ValueError("source plan has invalid magnetic element connectivity")
        magnetic_node_ids.update(connectivity[start:stop])
    if (
        markers.count(1) != REFERENCE_MAGNETIC_TET4_COUNT
        or len(magnetic_node_ids) != REFERENCE_MAGNETIC_NODE_COUNT
        or any(type(index) is not int or not 0 <= index < len(nodes) for index in magnetic_node_ids)
    ):
        raise ValueError("source plan magnetic mesh differs from the 60-tet4, 30-node reference body")
    magnetic_nodes = nodes[sorted(magnetic_node_ids)]
    body_half = [CELL_LENGTH_M / 2, MAGNETIC_WIDTH_M / 2, MAGNETIC_WIDTH_M / 2]
    if not np.allclose(magnetic_nodes.min(axis=0), -np.asarray(body_half), rtol=0.0, atol=1e-15) or not np.allclose(
        magnetic_nodes.max(axis=0), body_half, rtol=0.0, atol=1e-15
    ):
        raise ValueError("source plan magnetic body geometry differs from the reference problem")

    magnetic = np.zeros(len(nodes), dtype=bool)
    magnetic[sorted(magnetic_node_ids)] = True
    _check_periodic_facets(mesh, nodes, magnetic)
    return magnetic


def _source_orbit_identity(
    source_stage: Path,
    manifest: dict,
    records: list[dict],
    *,
    expected_backend: str,
    expected_device: str,
) -> tuple[dict, np.ndarray]:
    store = source_stage / "nonlinear_frc.zarr"
    frc_manifest_path = store / "frc_manifest.json"
    frc_manifest_bytes = frc_manifest_path.read_bytes()
    frc_manifest = json.loads(frc_manifest_bytes)
    if (
        frc_manifest.get("schema_version") != "fullmag.driven_frc.v1"
        or frc_manifest.get("state") != "completed"
        or frc_manifest.get("points") != "points.jsonl"
        or type(frc_manifest.get("point_count")) is not int
        or frc_manifest["point_count"] < 1
    ):
        raise ValueError("source stage is not a completed driven FRC result")
    provenance = frc_manifest.get("provenance")
    if not isinstance(provenance, dict) or provenance.get("active_stage_id") != manifest.get("source_orbit_stage_id"):
        raise ValueError("Floquet artifact and source FRC stage ID disagree")
    if (
        provenance.get("schema_version") != "fullmag.nonlinear_spin_wave_orbit.v1"
        or provenance.get("method") != "hbm_s2"
        or provenance.get("resolved_plan_descriptor") != "resolved_fem_orbit_plan.json"
        or provenance.get("resolved_backend") != expected_backend
        or provenance.get("resolved_device") != expected_device
        or provenance.get("resolved_precision") != "double"
    ):
        raise ValueError(f"source FRC provenance differs from the reference FEM {expected_device.upper()} FP64 orbit")
    require_fem_execution(
        provenance,
        expected_backend=expected_backend,
        expected_device=expected_device,
        expected_executor="mfem_cuda_driven_orbit_hbm_v1" if expected_device == "gpu" else None,
        expected_point_count=frc_manifest["point_count"],
        expected_linear_solver="cusolverDnDgetrf_getrs" if expected_device == "gpu" else None,
        expected_linear_solver_execution="cuda" if expected_device == "gpu" else None,
        expected_host_solver_fallback=False if expected_device == "gpu" else None,
        minimum_linear_solve_count=1 if expected_device == "gpu" else 0,
    )
    if expected_device == "gpu":
        _check_gpu_demag_execution(
            provenance, complex_operator=False, expected_poisson_rhs_count=None
        )
        require_source_manifest_pin(manifest, frc_manifest_bytes)
    require_hill_device(provenance, records, expected_device=expected_device)
    parameters = provenance.get("parameters")
    if (
        not isinstance(parameters, dict)
        or parameters.get("method") != "hbm_s2"
        or parameters.get("regime") != "driven_frc"
        or parameters.get("harmonics") != 3
        or parameters.get("phase_samples") != 17
        or parameters.get("validation_samples") != 35
        or parameters.get("output_phase_count") != 32
    ):
        raise ValueError("source FRC orbit discretization differs from the reference problem")
    drive = parameters.get("driven_response")
    if (
        not isinstance(drive, dict)
        or drive.get("frequency_start_hz") != PUMP_FREQUENCY_HZ
        or drive.get("frequency_stop_hz") != 14.0e9
    ):
        raise ValueError("source FRC frequency range differs from the reference problem")
    if provenance.get("laboratory_rf_cos_a_per_m") != RF_COS_A_PER_M or provenance.get(
        "laboratory_rf_sin_a_per_m"
    ) != RF_SIN_A_PER_M:
        raise ValueError("source FRC RF quadratures differ from the reference problem")

    plan_path = store / "resolved_fem_orbit_plan.json"
    plan_bytes = plan_path.read_bytes()
    if hashlib.sha256(plan_bytes).hexdigest() != provenance.get("resolved_plan_sha256"):
        raise ValueError("source FRC plan does not match its saved SHA-256 pin")
    plan = json.loads(plan_bytes)
    magnetic = _assert_source_plan(plan)
    node_count = len(magnetic)
    if node_count != provenance.get("node_count"):
        raise ValueError("source plan node count differs from FRC provenance")
    if provenance.get("resolved_physics_sha256") != manifest.get("source_physics_sha256"):
        raise ValueError("Floquet spectrum is not pinned to this source plan and RF")

    source_rf_cos = manifest.get("source_rf_cos_a_per_m")
    source_rf_sin = manifest.get("source_rf_sin_a_per_m")
    if source_rf_cos != RF_COS_A_PER_M or source_rf_sin != RF_SIN_A_PER_M:
        raise ValueError("Floquet manifest RF quadratures differ from the reference problem")
    parameters = manifest.get("parameters")
    if not isinstance(parameters, dict) or parameters.get("arc_step_selector") != [0]:
        raise ValueError("Floquet stage must select accepted FRC point zero for the reference pump")
    if _periodic_faces(manifest.get("periodic_pairs"), "translation_m") != _periodic_faces(
        plan["mesh"]["periodic_boundary_pairs"], "translation"
    ):
        raise ValueError("Floquet period markers differ from the magnetic and air boundary pairs")

    points_path = store / "points.jsonl"
    point_lines = points_path.read_bytes().splitlines(keepends=True)
    if len(point_lines) != frc_manifest["point_count"] or not all(line.endswith(b"\n") for line in point_lines):
        raise ValueError("source FRC point index is incomplete")
    point_index = 0
    point_line = point_lines[point_index]
    point = json.loads(point_line)
    expected_field_array = f"stages/stage_{point_index:04d}_orbit/fields/m"
    if (
        "execution" in point
        or type(point.get("index")) is not int
        or point["index"] != point_index
        or point.get("field_array") != expected_field_array
    ):
        raise ValueError("source FRC point-zero index is malformed")
    source_point_digest = hashlib.sha256(point_line).hexdigest()
    omega = float(point.get("angular_frequency_rad_s", math.nan))
    if not math.isclose(omega, math.tau * PUMP_FREQUENCY_HZ, rel_tol=1e-12, abs_tol=0.0):
        raise ValueError("source FRC point zero is not at exactly the 13.9 GHz reference pump")

    if not 0.0 <= float(point.get("relative_llg_residual", math.nan)) <= 1.0e-8:
        raise ValueError("the source LLG residual is missing or out of tolerance")
    array_dir = store / expected_field_array
    array_meta = _read_json(array_dir / ".zarray")
    width = 3 * node_count
    if (
        array_meta.get("zarr_format") != 2
        or array_meta.get("shape") != [32, width]
        or array_meta.get("chunks") != [1, width]
        or array_meta.get("dtype") != "<f8"
        or array_meta.get("order") != "C"
        or array_meta.get("compressor") is not None
        or array_meta.get("filters") is not None
    ):
        raise ValueError("source FRC phase samples do not use the reference array layout")
    phase_digest = hashlib.sha256()
    stored = np.empty((32, node_count, 3))
    for phase in range(32):
        chunk = (array_dir / f"{phase}.0").read_bytes()
        if len(chunk) != width * 8:
            raise ValueError(f"source FRC phase sample {phase} has the wrong byte length")
        spins = np.frombuffer(chunk, dtype="<f8").reshape(-1, 3)
        if (
            not np.isfinite(spins).all()
            or np.any(spins[~magnetic] != 0.0)
            or np.max(np.abs(np.sum(spins[magnetic] ** 2, axis=1) - 1.0)) > 2.0e-8
        ):
            raise ValueError(f"source FRC phase {phase} has invalid magnetization")
        stored[phase] = spins
        phase_digest.update(chunk)
    expected_phase_digest = phase_digest.hexdigest()
    if point.get("phase_samples_sha256") != expected_phase_digest:
        raise ValueError("wrong FRC point phase digest")
    require_orbit_point_identity(
        store, provenance, point_index, target="nonlinear_frc", phase_count=32
    )

    for record in records:
        if (
            record.get("source_point_index") != point_index
            or record.get("source_point_certificate_sha256") != source_point_digest
            or record.get("source_phase_samples_sha256") != expected_phase_digest
            or not math.isclose(float(record.get("pump_angular_frequency_rad_s", math.nan)), omega, rel_tol=1e-12)
            or record.get("pump_rf_cos_a_per_m") != RF_COS_A_PER_M
            or record.get("pump_rf_sin_a_per_m") != RF_SIN_A_PER_M
        ):
            raise ValueError("Floquet spectrum does not use the pinned FRC point zero and phase samples")

    return plan["mesh"], stored


def _check_gpu_demag_execution(
    payload: dict,
    *,
    complex_operator: bool,
    expected_poisson_rhs_count: int | None,
) -> None:
    execution = payload.get("execution")
    if not isinstance(execution, dict):
        raise ValueError("GPU demag result is missing execution provenance")
    requested = execution.get("requested_execution")
    resolved = execution.get("resolved_execution")
    if not isinstance(requested, dict) or not isinstance(resolved, dict):
        raise ValueError("GPU demag result is missing requested/resolved execution")
    if (
        requested.get("demag_solver") != "CG"
        or requested.get("demag_preconditioner") != "AMG"
        or requested.get("demag_relative_tolerance") != 1.0e-12
        or requested.get("demag_has_absolute_tolerance") is not False
        or requested.get("demag_absolute_tolerance") is not None
        or requested.get("demag_max_iterations") != 1000
    ):
        raise ValueError("GPU demag request differs from the source CG/AMG policy")
    expected_solver = (
        ["cusolverDnDgetrf_getrs", "cusolverDnZgetrf_getrs"]
        if complex_operator else "cusolverDnDgetrf_getrs"
    )
    if (
        resolved.get("poisson_solver") != expected_solver
        or resolved.get("poisson_solver_execution") != "cuda"
        or resolved.get("poisson_solver_kind") != "dense_direct"
        or resolved.get("poisson_requested_policy_honored") is not False
        or resolved.get("poisson_residual_tolerance") != 1.0e-8
    ):
        raise ValueError("GPU demag resolved Poisson solver or residual contract differs")
    rhs_count = resolved.get("poisson_rhs_count")
    residual = resolved.get("poisson_max_relative_residual")
    if type(rhs_count) is not int or rhs_count < 1:
        raise ValueError("GPU demag Poisson RHS count is missing or zero")
    if expected_poisson_rhs_count is not None and rhs_count != expected_poisson_rhs_count:
        raise ValueError("GPU demag Poisson RHS count differs from the verified field work")
    eigensolves = 2 if expected_poisson_rhs_count is not None else 0
    count = execution["receipt"]["linear_solve_count"]
    if type(count) is not int or count < rhs_count + eigensolves:
        raise ValueError("GPU demag aggregate work omits Poisson RHS or Hill eigensolves")
    if (
        isinstance(residual, bool)
        or not isinstance(residual, (int, float))
        or not math.isfinite(float(residual))
        or not 0.0 <= float(residual) <= 1.0e-8
    ):
        raise ValueError("GPU demag Poisson residual is missing or exceeds tolerance")


def _spectral_radius(multipliers: list[list[float]]) -> float:
    values = np.asarray(multipliers, dtype=float)
    if values.ndim != 2 or values.shape[1] != 2 or len(values) == 0 or not np.isfinite(values).all():
        raise ValueError("the sector must contain a nonempty finite complex multiplier spectrum")
    return float(np.max(np.hypot(values[:, 0], values[:, 1])))


def check_bloch_demag(
    artifact: Path,
    source_stage: Path,
    *,
    recompute: bool = False,
    expected_backend: str = "fem",
    expected_device: str = "cpu",
) -> dict[str, float]:
    manifest = _read_json(artifact / "manifest.json")
    if (
        manifest.get("schema_version"), manifest.get("state"), manifest.get("source_orbit_kind"),
        manifest.get("resolved_backend"), manifest.get("resolved_device"), manifest.get("resolved_precision"),
        manifest.get("goldstone_policy"),
    ) != (
        "fullmag.floquet_stability.v1", "completed", "periodic_driven_frc_2b", expected_backend, expected_device, "double",
        "not_applicable_for_driven_2b",
    ):
        raise ValueError(f"expected completed periodic driven FEM {expected_device.upper()} FP64 Floquet data")
    if manifest.get("fixed_pump_phase_rad") != 0.0:
        raise ValueError("the reference 2B source has zero fixed pump phase")
    if expected_device == "gpu" and (
        manifest.get("requested_device") != "gpu"
        or manifest.get("engine") != "mfem_cuda_periodic_fourier_hill_v1"
    ):
        raise ValueError("periodic GPU Hill manifest has an incomplete request or executor pin")

    records = [
        json.loads(line)
        for line in (artifact / "spectra.jsonl").read_text(encoding="utf-8").splitlines()
        if line.strip()
    ]
    if len(records) != 4 or manifest.get("sample_count") != len(records):
        raise ValueError("expected exactly four certified signed-Q sectors")
    mesh, samples = _source_orbit_identity(
        source_stage,
        manifest,
        records,
        expected_backend=expected_backend,
        expected_device=expected_device,
    )
    topology = manifest.get("source_mesh_topology_fingerprint_v6")
    if not isinstance(topology, str) or not topology:
        raise ValueError("Floquet manifest is missing its source mesh topology pin")
    if (
        len({record.get("source_mesh_topology_fingerprint_v6") for record in records}) != 1
        or any(record.get("source_mesh_topology_fingerprint_v6") != topology for record in records)
    ):
        raise ValueError("all four sectors must share the pinned source mesh")

    by_q: dict[float, list[list[float]]] = {}
    for record in records:
        if expected_device == "gpu":
            require_fem_execution(
                record,
                expected_backend=expected_backend,
                expected_device=expected_device,
                expected_executor="mfem_cuda_periodic_fourier_hill_v1",
                minimum_linear_solve_count=2,
            )
        q_value = record.get("modulation_q_rad_per_m")
        q = _axial_q(q_value)
        if q in by_q:
            raise ValueError("expected distinct signed x sectors")
        expected_operator = None if q == 0.0 else "source_dirichlet_poisson"
        if record.get("spatial_bloch_demag") != expected_operator:
            raise ValueError("native Floquet data did not attest the requested Bloch demag operator")
        if expected_device == "gpu":
            _check_gpu_demag_execution(
                record,
                complex_operator=q != 0.0,
                # One real Gamma field per phase, then 50 complex directions.
                # At Gamma the real solver handles the two parts separately.
                expected_poisson_rhs_count=33 * (1 + 2 * 25 * (2 if q == 0.0 else 1)),
            )
        analysis = record.get("analysis")
        if not isinstance(analysis, dict):
            raise ValueError("Floquet record is missing its analysis")
        try:
            check_hill_certificates(
                analysis, temporal_replicas=True, goldstone=False,
                omega=record["pump_angular_frequency_rad_s"], num_exponents=6,
                saved_phases=32, reduced_nodes=25,
                expected_device=expected_device,
                execution_row=record if expected_device == "gpu" else None,
                expected_executor=(
                    "mfem_cuda_periodic_fourier_hill_v1"
                    if expected_device == "gpu"
                    else None
                ),
                uses_periodic_bloch_demag=(
                    expected_device == "gpu" and q != 0.0
                ),
            )
        except (AssertionError, KeyError, TypeError, ValueError) as exc:
            raise ValueError(f"invalid Hill certificate at Q={q:g}: {exc}") from exc
        if analysis["active_node_count"] != REFERENCE_MAGNETIC_NODE_COUNT or analysis["hill_harmonics"] != 3:
            raise ValueError("the Hill truncation or active mesh differs from the reference problem")
        by_q[q] = analysis["multipliers"]

    requested = manifest["parameters"].get("modulation_q_grid")
    if not isinstance(requested, list) or sorted(map(_axial_q, requested)) != sorted(by_q):
        raise ValueError("published sectors differ from the requested modulation grid")
    if len(by_q) != len(REFERENCE_SPECTRAL_RADIUS) or any(
        not any(math.isclose(q, expected, rel_tol=1e-12, abs_tol=1e-7) for q in by_q)
        for expected in REFERENCE_SPECTRAL_RADIUS
    ):
        raise ValueError("expected Gamma, small-Q, and signed reference-Q sectors")
    q_by_expected = {
        expected: next(q for q in by_q if math.isclose(q, expected, rel_tol=1e-12, abs_tol=1e-7))
        for expected in REFERENCE_SPECTRAL_RADIUS
    }
    minus_q, gamma, near_q, plus_q = [q_by_expected[q] for q in (-QX_RAD_PER_M, 0.0, 1.0e2, QX_RAD_PER_M)]
    if not (gamma == 0.0 and near_q == 1.0e2 and plus_q == -minus_q and plus_q > 1e6):
        raise ValueError("expected Gamma, the small positive Q, and opposite finite Q sectors")

    conjugate_of_minus = [[real, -imag] for real, imag in by_q[minus_q]]
    conjugacy_error = _multiset_error(by_q[plus_q], conjugate_of_minus)
    gamma_limit_error = _multiset_error(by_q[near_q], by_q[gamma])
    if conjugacy_error > 5e-5 or gamma_limit_error > 5e-5:
        raise ValueError(
            f"unexpected multiplier error: conjugacy={conjugacy_error:.3e}, "
            f"small-Q limit={gamma_limit_error:.3e}"
        )

    radius_errors = {
        expected_q: abs(_spectral_radius(by_q[q_by_expected[expected_q]]) - reference)
        for expected_q, reference in REFERENCE_SPECTRAL_RADIUS.items()
    }
    absolute_reference_error = max(radius_errors.values())
    if absolute_reference_error > REFERENCE_RADIUS_ABS_TOL:
        raise ValueError(
            f"absolute demag reference mismatch: max spectral-radius error={absolute_reference_error:.6e} "
            f"exceeds {REFERENCE_RADIUS_ABS_TOL:.1e}"
        )
    multiplier_errors = {
        q: _multiset_error(by_q[q_by_expected[q]], expected)
        for q, expected in REFERENCE_MULTIPLIERS.items()
    }
    worst_q = max(multiplier_errors, key=multiplier_errors.get)
    maximum_multiplier_error = multiplier_errors[worst_q]
    if maximum_multiplier_error > REFERENCE_MULTIPLIER_ABS_TOL:
        raise ValueError(
            f"independent monodromy mismatch at Q={worst_q:g} rad/m: "
            f"{maximum_multiplier_error:.6e} exceeds {REFERENCE_MULTIPLIER_ABS_TOL:.1e}"
        )
    result = {
        "maximum_multiplier_error": maximum_multiplier_error,
        "conjugacy_error": conjugacy_error,
        "gamma_limit_error": gamma_limit_error,
        "absolute_reference_error": absolute_reference_error,
    }
    if recompute:
        result.update(integrate(mesh, samples, by_q))
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("artifact", type=Path, help="directory containing the Floquet manifest and spectra")
    parser.add_argument(
        "source_stage",
        type=Path,
        help="completed source stage containing nonlinear_frc.zarr and its pinned plan/orbit data",
    )
    parser.add_argument("--recompute", action="store_true", help="solve LLG and integrate monodromy independently")
    parser.add_argument("--expected-device", choices=("cpu", "gpu"), default="cpu")
    args = parser.parse_args()
    result = check_bloch_demag(
        args.artifact,
        args.source_stage,
        recompute=args.recompute,
        expected_device=args.expected_device,
    )
    print(json.dumps(result, indent=2, allow_nan=False))
