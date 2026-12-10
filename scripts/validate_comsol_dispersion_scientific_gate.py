#!/usr/bin/env python3
"""Fail-closed scientific gate for the COMSOL-aligned FEM dispersion run.

The managed runner is responsible for source/runtime identity and for checking
that the expected files were written.  This module is the separate scientific
gate.  It consumes the numeric FEM artifacts, recomputes the analytic control
values from the canonical SI parameter file, and requires an explicitly
bound evidence bundle for the mesh, airbox, and requested-mode-count checks.

An analytic reference is allowed as a comparison oracle, but it can never be
accepted as the source of the FEM frequencies.  Missing or incomplete evidence
is reported as ``NOT VERIFIED`` rather than being inferred from file presence.
"""

from __future__ import annotations

import csv
import hashlib
import io
import json
import math
import sys
from pathlib import Path, PurePosixPath
from typing import Any, Mapping, Sequence

from comsol_magnetic_support import magnetic_element_indices, tet4_cells
from comsol_modal_field_certificate import ArtifactBundleReader
from comsol_n0_field_certificate import measure_n0_field
from comsol_signed_k_replay import replay_signed_k_spectra
from comsol_tracking_replay import replay_tracking_fields
import frequency_domain_generation as artifact_generation
from verify_fem_frequency_domain_eigen_artifacts import (
    p00_demag_factor,
    require_kalinikos_slab_n0_material_and_bias,
    validate_mode_diagnostics_fields,
    validate_tracking_edge_provenance,
)


GATE_SCHEMA = "fullmag.comsol-dispersion-scientific-gate.v2"
EVIDENCE_SCHEMA = "fullmag.comsol-dispersion-scientific-evidence.v2"
EVIDENCE_RELATIVE_PATH = Path("validation/scientific_gate.v1.json")
EXPECTED_CASES = ("c0", "c1", "a1")
PATH_CASES = frozenset(("c1", "a1"))
EXPECTED_PATH_SAMPLE_COUNT = 61
CANONICAL_KPATH = Path(__file__).resolve().parents[1] / "docs/guides/comsol-dispersion-benchmark/kpath.csv"
EXPECTED_TARGET_BANDS = 8
EXPECTED_CONTROL_SAMPLES = (0, 10, 20, 30, 40, 50, 60)
KITTEL_RELATIVE_TOLERANCE = 1.0e-3
# Independently verified (see scripts/test_validate_comsol_dispersion_scientific_gate.py
# and the audit note below) with the Kalinikos-Slavin n=0 formula: across the C1
# benchmark's Gamma-X segment (pure backward-volume geometry, k parallel to M), the
# physical dispersion excursion is only ~1.4649% (9.2428 GHz at Gamma-adjacent low-k
# to 9.3782 GHz at X, both slightly below the Gamma value due to the small
# demagnetizing dip before exchange stiffening dominates). A 2.0e-2 (2%) tolerance is
# therefore LARGER than the entire physical signal it is meant to gate: a solver that
# returns a k-independent (flat) frequency at every sample would pass unnoticed. This
# value is chosen to sit at roughly 1/5 of the smallest branch excursion (comfortably
# under the audit's suggested 1/4-1/3 ceiling) while remaining 3x looser than
# KITTEL_RELATIVE_TOLERANCE to allow for legitimate FEM discretization/mesh noise
# accumulated across 61 k-samples and off-axis propagation angles (the single-point
# Gamma Kittel check has no such accumulation).
KS_RELATIVE_TOLERANCE = 3.0e-3
KS_FREQUENCY_CONTINUITY_TOLERANCE = 2.0 * KS_RELATIVE_TOLERANCE
# Mesh and requested-mode convergence compare like-for-like finite domains and can
# use the strict 2e-4 threshold.  An airbox sweep is itself a convergence study
# for the open-boundary approximation, but each height is a distinct finite
# Dirichlet boundary-value problem and its spectrum is expected to move.  The
# published COMSOL procedure already budgets 0.5% for that boundary sweep
# (docs/guides/comsol-nonzero-k-dispersion-benchmark.md, original line 226).
# Compare adjacent heights and require decreasing increments; this campaign
# budget does not qualify the primary spectrum against the KS 3e-3 oracle.
CONVERGENCE_RELATIVE_TOLERANCE = 2.0e-4
AIRBOX_CONVERGENCE_RELATIVE_TOLERANCE = 5.0e-3
MAX_IMAGINARY_TO_REAL_RATIO = 1.0e-6
MAX_TANGENT_LEAKAGE = 1.0e-6
MAX_EIGEN_RESIDUAL = 1.0e-6
# Keep the scientific gate aligned with the independently recomputed Bloch
# field certificate.  A looser value here would allow a field to pass the
# bundle-level gate after the certificate has rejected the same phase error.
MAX_PHASE_RESIDUAL = 1.0e-8
NUMERIC_FREQUENCY_SOURCE = "numeric_modal_solver_with_analytic_comparison"
PRODUCTION_SOLVER_MODEL = "slepc_multi_shift_invert_production_cpu_dense"
GPU_CUDSS_SOLVER_MODELS = frozenset({
    "floquet_airbox_gpu_augmented_cudss",
    "k0_poisson_airbox_gpu_augmented_cudss",
})
PRODUCTION_SOLVER_MODELS = frozenset(
    {
        # Historical public token retained for existing bundles.
        PRODUCTION_SOLVER_MODEL,
        # Current native PETSc/SLEPc payload identifies the sparse CSR
        # operator actually handed to the managed CPU adapter.
        "slepc_multi_shift_invert_production_cpu_sparse_csr",
        # Native shared-domain production adapters used by the demagnetizing
        # C1/A1 lanes (CPU Schur SLEPc and GPU augmented cuDSS).
        "floquet_airbox_cpu_schur_slepc",
        "k0_poisson_airbox_cpu_schur_slepc",
        "k0_poisson_airbox_cpu_full_coupled_slepc",
        *GPU_CUDSS_SOLVER_MODELS,
    }
)
_REQUIRED_ARTIFACTS = (
    Path("metadata.json"),
    Path("eigen/spectrum.v2.json"),
    Path("eigen/branches.v2.json"),
    Path("eigen/dispersion.csv"),
    Path("frequency_domain/manifest.v1.json"),
    Path("eigen/diagnostics/solver.v1.json"),
)
_PRIMARY_GENERATION_JSON_ARTIFACTS = frozenset(
    relative for relative in _REQUIRED_ARTIFACTS if relative.suffix == ".json"
)
_PRIMARY_GENERATION_ARTIFACTS = frozenset(_REQUIRED_ARTIFACTS)
# Bounded input-memory budget for the primary 61-sample dispersion table.
# It leaves substantial room for the current wider native mode diagnostics;
# this is a resource limit, not a scientific acceptance threshold.
MAX_PRIMARY_DISPERSION_CSV_BYTES = 16 * 1024 * 1024


class ScientificGateError(RuntimeError):
    """Raised only for invalid direct API arguments, never for failed gates."""


def _finite(value: object) -> bool:
    return isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(float(value))


def _finite_positive(value: object) -> bool:
    return _finite(value) and float(value) > 0.0


def _relative_error(actual: float, expected: float) -> float:
    scale = max(abs(actual), abs(expected), 1.0e-30)
    return abs(actual - expected) / scale


def _sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def _load_json(path: Path) -> tuple[dict[str, Any] | None, str | None]:
    try:
        value = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, UnicodeError, ValueError) as error:
        return None, f"cannot read valid JSON from {path}: {error}"
    if not isinstance(value, dict):
        return None, f"JSON root must be an object: {path}"
    return value, None


def _nested(value: Mapping[str, Any], *keys: str) -> object:
    current: object = value
    for key in keys:
        if not isinstance(current, Mapping):
            return None
        current = current.get(key)
    return current


def _is_production_solver_model(value: object) -> bool:
    return isinstance(value, str) and value in PRODUCTION_SOLVER_MODELS


def _gpu_solver_evidence_present(diagnostics: Mapping[str, Any]) -> bool:
    model = diagnostics.get("solver_model")
    if not isinstance(model, str) or model not in GPU_CUDSS_SOLVER_MODELS:
        return True
    return (
        diagnostics.get("execution_lane") == "production_gpu"
        and diagnostics.get("fallback_used") is False
        and diagnostics.get("device_residency_verified") is True
    )


def _number(value: object, label: str, reasons: list[str]) -> float | None:
    if not _finite(value):
        reasons.append(f"{label} is missing or non-finite")
        return None
    return float(value)


def _path_rows(kpath_path: Path) -> tuple[dict[int, tuple[float, float, float]], list[str]]:
    expected: dict[int, tuple[float, float, float]] = {}
    reasons: list[str] = []
    try:
        with kpath_path.open("r", encoding="utf-8-sig", newline="") as stream:
            for row in csv.DictReader(stream):
                try:
                    index = int(row["jpath"])
                    vector = tuple(float(row[key]) for key in ("kx_rad_per_m", "ky_rad_per_m", "kz_rad_per_m"))
                except (KeyError, TypeError, ValueError) as error:
                    reasons.append(f"canonical k-path contains an invalid row: {error}")
                    continue
                if len(vector) != 3 or not all(math.isfinite(item) for item in vector):
                    reasons.append(f"canonical k-path sample {index} is non-finite")
                    continue
                if index in expected:
                    reasons.append(f"canonical k-path has duplicate sample index {index}")
                    continue
                expected[index] = vector  # type: ignore[assignment]
    except (OSError, UnicodeError, csv.Error) as error:
        reasons.append(f"cannot read canonical k-path {kpath_path}: {error}")
    return expected, reasons



def _canonical_path_rows(
    kpath_path: Path,
) -> tuple[dict[int, tuple[float, float, float]], dict[str, Any], list[str]]:
    """Keep repository vectors authoritative even when the caller CSV fails."""
    expected, reasons = _path_rows(CANONICAL_KPATH)
    if set(expected) != set(range(EXPECTED_PATH_SAMPLE_COUNT)):
        reasons.append("repository canonical k-path must contain exactly indices 0..60")
    supplied, supplied_reasons = _path_rows(kpath_path)
    reasons.extend(supplied_reasons)
    if set(supplied) != set(expected):
        reasons.append("supplied k-path indices do not match the repository benchmark")
    for index in sorted(set(supplied) & set(expected)):
        if supplied[index] != expected[index]:
            reasons.append(f"supplied k-path sample {index} vector differs from the repository benchmark")
    check = _new_check(
        "fail" if reasons else "pass",
        reference_path="docs/guides/comsol-dispersion-benchmark/kpath.csv",
        input_path=str(kpath_path),
        comparison="exact_parsed_index_and_float64_vector",
        reference_sample_count=len(expected),
        supplied_sample_count=len(supplied),
    )
    return expected, check, reasons

def _load_parameters(parameters_path: Path) -> tuple[dict[str, Any] | None, list[str]]:
    value, error = _load_json(parameters_path)
    if error:
        return None, [error]
    assert value is not None
    required = (
        ("geometry", "film_thickness_m"),
        ("geometry", "air_padding_each_side_m"),
        ("material", "Ms_A_per_m"),
        ("material", "Aex_J_per_m"),
        ("material", "mu0_H_per_m"),
        ("material", "gamma0_m_per_A_s"),
        ("bias_H_A_per_m",),
        ("controls_infinite_film_hz", "no_demag_gamma"),
        ("controls_finite_dirichlet_box", "with_demag_gamma_hz"),
    )
    reasons = []
    for keys in required:
        if _nested(value, *keys) is None:
            reasons.append(f"canonical parameters are missing {'.'.join(keys)}")
    return value, reasons


def _metadata_benchmark_block(metadata: Mapping[str, Any]) -> Mapping[str, Any] | None:
    """Return the benchmark contract emitted by the native metadata writer.

    ``metadata.json`` is produced by the runner from ``ProblemIR``.  The
    benchmark authoring contract is therefore read from its real
    ``problem_meta.runtime_metadata`` location; a validator-local copy of the
    material or geometry is deliberately not accepted as provenance.
    """

    runtime = _nested(metadata, "problem_meta", "runtime_metadata")
    if isinstance(runtime, Mapping):
        value = runtime.get("comsol_nonzero_k_dispersion")
        if isinstance(value, Mapping):
            return value
    return None


def _metadata_backend_plan(metadata: Mapping[str, Any]) -> Mapping[str, Any] | None:
    """Return the resolved FEM eigen plan emitted by the native runner."""

    value = _nested(metadata, "execution_plan", "backend_plan")
    return value if isinstance(value, Mapping) else None


def _backend_airbox_value(plan: Mapping[str, Any]) -> float | None:
    """Resolve symmetric z padding in metres from the actual domain bounds.

    AirBoxConfig.factor is dimensionless authoring intent, not a measurement
    of the generated domain. This benchmark requires equal padding both sides.
    """
    frame = plan.get("domain_frame")
    if not isinstance(frame, Mapping):
        return None
    bounds = [frame.get(name) for name in (
        "object_bounds_min", "object_bounds_max", "mesh_bounds_min", "mesh_bounds_max",
    )]
    if any(not isinstance(bound, list) or len(bound) != 3 or not all(_finite(value) for value in bound) for bound in bounds):
        return None
    object_min, object_max, mesh_min, mesh_max = bounds
    if any(float(hi) <= float(lo) for lo, hi in zip(object_min, object_max)) or any(float(hi) <= float(lo) for lo, hi in zip(mesh_min, mesh_max)):
        return None
    below = float(object_min[2]) - float(mesh_min[2])
    above = float(mesh_max[2]) - float(object_max[2])
    if not _finite_positive(below) or not _finite_positive(above):
        return None
    if abs(below - above) > 1e-8 * max(below, above):
        return None
    return 0.5 * (below + above)


def _backend_mesh_hmax(plan: Mapping[str, Any]) -> float | None:
    for candidate in (
        plan.get("hmax"),
        _nested(plan, "mesh", "hmax"),
        _nested(plan, "mesh", "maximum_element_size"),
        _nested(plan, "mesh", "interface_hmax"),
    ):
        if _finite_positive(candidate):
            return float(candidate)
    return None


def _validate_resolved_backend_plan(
    metadata: Mapping[str, Any],
    case: str,
    parameters: Mapping[str, Any],
    label: str,
    reasons: list[str],
    *,
    require_uniform_slab: bool,
    allow_airbox_change: bool,
) -> bool:
    """Bind the gate to resolved producer metadata rather than authoring flags."""

    plan = _metadata_backend_plan(metadata)
    if plan is None:
        reasons.append(f"{label} lacks metadata.execution_plan.backend_plan from the native runner")
        return False
    valid = True
    if plan.get("kind") != "fem_eigen":
        reasons.append(f"{label} backend_plan.kind is not fem_eigen")
        valid = False
    if not _validate_explicit_eigen_solver_policy(
        plan.get("solver_policy"),
        parameters,
        f"{label}.backend_plan.solver_policy",
        reasons,
        tolerance_field="residual_tolerance",
    ):
        valid = False
    canonical_material = parameters.get("material")
    canonical_bias = parameters.get("bias_H_A_per_m")
    if not isinstance(canonical_material, Mapping) or not isinstance(canonical_bias, list):
        reasons.append("canonical parameters cannot provide the resolved backend signature")
        return False
    material = plan.get("material")
    if not isinstance(material, Mapping):
        reasons.append(f"{label} backend_plan.material is missing")
        valid = False
    else:
        for actual_field, canonical_field in (
            ("saturation_magnetisation", "Ms_A_per_m"),
            ("exchange_stiffness", "Aex_J_per_m"),
        ):
            if not _require_metadata_number(
                material.get(actual_field),
                canonical_material.get(canonical_field),
                f"{label}.backend_plan.material.{actual_field}",
                reasons,
            ):
                valid = False
        if material.get("interfacial_dmi") not in (None, 0, 0.0) or material.get("bulk_dmi") not in (None, 0, 0.0):
            reasons.append(f"{label} resolved material enables DMI")
            valid = False
        if any(
            material.get(field) not in (None, 0, 0.0)
            for field in ("uniaxial_anisotropy", "uniaxial_anisotropy_k2", "cubic_anisotropy_kc1", "cubic_anisotropy_kc2", "cubic_anisotropy_kc3")
        ):
            reasons.append(f"{label} resolved material enables anisotropy")
            valid = False
    if not _require_metadata_number(
        plan.get("gyromagnetic_ratio"),
        canonical_material.get("gamma0_m_per_A_s"),
        f"{label}.backend_plan.gyromagnetic_ratio",
        reasons,
    ):
        valid = False
    external_field = plan.get("external_field")
    if not isinstance(external_field, list) or len(external_field) != 3 or len(canonical_bias) != 3:
        reasons.append(f"{label} backend_plan.external_field must be a length-3 vector")
        valid = False
    else:
        for index, (actual, expected) in enumerate(zip(external_field, canonical_bias)):
            if not _require_metadata_number(actual, expected, f"{label}.backend_plan.external_field[{index}]", reasons):
                valid = False
    operator = plan.get("operator")
    expected_demag = case in PATH_CASES
    if not isinstance(operator, Mapping) or operator.get("kind") != "full_2x2" or operator.get("include_demag") is not expected_demag:
        reasons.append(f"{label} backend_plan.operator does not match the {case} full_2x2 demag contract")
        valid = False
    if plan.get("enable_demag") is not expected_demag:
        reasons.append(f"{label} backend_plan.enable_demag does not match case {case}")
        valid = False
    equilibrium = plan.get("equilibrium_magnetization")
    if not isinstance(equilibrium, list) or not equilibrium:
        reasons.append(f"{label} backend_plan.equilibrium_magnetization is missing resolved field samples")
        valid = False
    elif require_uniform_slab:
        for index, vector in enumerate(equilibrium):
            if not isinstance(vector, list) or len(vector) != 3 or not all(_finite(value) for value in vector):
                reasons.append(f"{label} resolved equilibrium vector {index} is invalid")
                valid = False
                continue
            if _relative_error(float(vector[0]), 1.0) > 1.0e-6 or abs(float(vector[1])) > 1.0e-6 or abs(float(vector[2])) > 1.0e-6:
                reasons.append(f"{label} resolved equilibrium is not uniformly x-aligned")
                valid = False
                break
        # Reuse the production oracle's material-field checks.  Scalar
        # saturation/exchange values do not establish a homogeneous slab when
        # the resolved plan also carries spatial overrides such as ms_field or
        # a_field.  The helper deliberately fails closed via SystemExit.
        if valid and isinstance(material, Mapping) and isinstance(equilibrium, list):
            first = equilibrium[0]
            if isinstance(first, list) and len(first) == 3 and all(_finite(value) for value in first):
                norm = math.sqrt(sum(float(value) * float(value) for value in first))
                if norm > 0.0:
                    try:
                        require_kalinikos_slab_n0_material_and_bias(
                            dict(plan),
                            dict(material),
                            tuple(float(value) / norm for value in first),
                        )
                    except (SystemExit, ValueError, TypeError) as error:
                        reasons.append(f"{label} resolved material is outside homogeneous-slab KS applicability: {error}")
                        valid = False
    if plan.get("damping_policy") not in (None, "ignore"):
        reasons.append(f"{label} resolved eigen plan does not disable damping")
        valid = False
    spin_bc = plan.get("spin_wave_bc")
    if expected_demag:
        if not isinstance(spin_bc, Mapping) or spin_bc.get("kind") != "floquet":
            reasons.append(f"{label} resolved spin-wave boundary is not Floquet")
            valid = False
        if plan.get("demag_realization") not in (None, "poisson_dirichlet"):
            reasons.append(f"{label} resolved demag realization is not poisson_dirichlet")
            valid = False
        if _backend_airbox_value(plan) is None:
            reasons.append(f"{label} resolved backend plan has no finite airbox identity")
            valid = False
        frame = plan.get("domain_frame")
        if not isinstance(frame, Mapping):
            reasons.append(f"{label} resolved backend plan has no DomainFrameIR airbox bounds")
            valid = False
        else:
            object_min = frame.get("object_bounds_min")
            object_max = frame.get("object_bounds_max")
            mesh_min = frame.get("mesh_bounds_min")
            mesh_max = frame.get("mesh_bounds_max")
            if not all(
                isinstance(vector, list) and len(vector) == 3 and all(_finite(value) for value in vector)
                for vector in (object_min, object_max, mesh_min, mesh_max)
            ):
                reasons.append(f"{label} DomainFrameIR does not expose finite object and mesh bounds")
                valid = False
            else:
                lower = float(object_min[2]) - float(mesh_min[2])
                upper = float(mesh_max[2]) - float(object_max[2])
                if lower <= 0.0 or upper <= 0.0 or _relative_error(lower, upper) > 1.0e-8:
                    reasons.append(f"{label} DomainFrameIR does not prove symmetric positive z air padding")
                    valid = False
    elif not isinstance(spin_bc, Mapping) or spin_bc.get("kind") not in ("periodic", "periodic_bc"):
        reasons.append(f"{label} resolved C0 spin-wave boundary is not periodic")
        valid = False
    if allow_airbox_change and _backend_airbox_value(plan) is None:
        reasons.append(f"{label} varied airbox run has no resolved airbox value")
        valid = False
    if _backend_mesh_hmax(plan) is None:
        reasons.append(f"{label} resolved backend plan has no finite mesh hmax")
        valid = False
    return valid


def _a1_geometry_roundoff_tolerance(*values: float) -> float:
    """Bound coordinate comparisons by floating-point representation error."""

    scale = max((abs(float(value)) for value in values), default=0.0)
    return 128.0 * math.ulp(scale if scale > 0.0 else 1.0)


def _validate_a1_realized_geometry(
    metadata: Mapping[str, Any],
    parameters: Mapping[str, Any],
    label: str,
    reasons: list[str],
) -> bool:
    """Validate A1 geometry against the resolved conforming magnetic Tet4 complex.

    The native benchmark metadata is necessary but insufficient: the magnetic
    support is resolved from the backend mesh-part selectors, then the exposed
    cylindrical wall and its volume are reconstructed from serialized node
    coordinates and cell connectivity. Linear facets inscribe the analytic
    circle. Their admissible volume deficit is derived from their measured
    angular spacing, bounded by the authored near-film hmax. These structural
    checks validate the serialized positive Tet4 complex and its canonical
    boundary; they are not a general geometric self-intersection detector.
    """

    initial_reason_count = len(reasons)
    benchmark = _metadata_benchmark_block(metadata)
    parameter_geometry = parameters.get("geometry")
    if benchmark is None:
        reasons.append(f"{label} cannot verify A1 geometry without native benchmark metadata")
        return False
    if not isinstance(parameter_geometry, Mapping):
        reasons.append("canonical parameters cannot provide the A1 geometry signature")
        return False
    geometry = benchmark.get("geometry")
    mesh_contract = benchmark.get("mesh")
    if not isinstance(geometry, Mapping):
        reasons.append(f"{label} A1 geometry metadata is missing")
        return False
    if not isinstance(mesh_contract, Mapping):
        reasons.append(f"{label} A1 benchmark mesh contract is missing")
        return False

    period_x = parameter_geometry.get("period_x_m")
    period_y = parameter_geometry.get("period_y_m")
    thickness = parameter_geometry.get("film_thickness_m")
    hole_shape = parameter_geometry.get("hole_shape")
    hole_radius = parameter_geometry.get("hole_radius_m")
    canonical_volume = parameter_geometry.get("magnetic_volume_m3")
    if not all(_finite_positive(value) for value in (period_x, period_y, thickness, hole_radius)):
        reasons.append("canonical A1 geometry requires finite positive periods, thickness, and hole radius")
        return False
    if hole_shape != "circular_cylinder":
        reasons.append("canonical A1 geometry.hole_shape must be 'circular_cylinder'")
        return False
    period_x, period_y, thickness, hole_radius = map(
        float, (period_x, period_y, thickness, hole_radius)
    )
    if not _finite_positive(canonical_volume):
        reasons.append("canonical parameters.geometry.magnetic_volume_m3 is missing or non-positive")
        return False
    canonical_volume = float(canonical_volume)
    expected_volume = (
        period_x * period_y - math.pi * hole_radius * hole_radius
    ) * thickness
    if _relative_error(canonical_volume, expected_volume) > 1.0e-12:
        reasons.append("canonical A1 magnetic volume is inconsistent with its circular through-hole geometry")

    center = geometry.get("film_center_m")
    coordinate_scale = max(period_x, period_y, thickness, hole_radius)
    coordinate_tolerance = _a1_geometry_roundoff_tolerance(coordinate_scale)
    if (
        not isinstance(center, list)
        or len(center) != 3
        or any(not _finite(value) for value in center)
        or any(abs(float(value)) > coordinate_tolerance for value in center)
    ):
        reasons.append(f"{label} A1 film_center_m must be the canonical origin [0, 0, 0]")
    if not _require_metadata_number(
        geometry.get("hole_radius_m"),
        hole_radius,
        f"{label}.geometry.hole_radius_m",
        reasons,
    ):
        pass
    if geometry.get("air_in_hole") is not True:
        reasons.append(f"{label}.geometry.air_in_hole must be true for A1")
    if not _require_metadata_number(
        geometry.get("magnetic_volume_m3"),
        canonical_volume,
        f"{label}.geometry.magnetic_volume_m3",
        reasons,
    ):
        pass

    interface_hmax = mesh_contract.get("near_film_hmax_m")
    if not _finite_positive(interface_hmax):
        reasons.append(f"{label}.mesh.near_film_hmax_m is missing or non-positive")
        return False
    interface_hmax = float(interface_hmax)
    # The canonical A1 mesh requests 5 nm at a 50 nm hole boundary (R/10).
    # Keep this geometry-derived resolution bound so a sparse polygon cannot
    # impersonate the cylindrical CAD support.
    if interface_hmax > hole_radius / 10.0 + coordinate_tolerance:
        reasons.append(
            f"{label}.mesh.near_film_hmax_m exceeds one tenth of the canonical A1 hole radius"
        )

    plan = _metadata_backend_plan(metadata)
    if plan is None:
        reasons.append(f"{label} A1 geometry lacks the resolved backend mesh")
        return False
    mesh = plan.get("mesh")
    try:
        cells = tet4_cells(mesh)
        magnetic_elements = magnetic_element_indices(mesh, plan.get("mesh_parts"))
    except (TypeError, ValueError, KeyError) as error:
        reasons.append(f"{label} A1 resolved magnetic mesh support is invalid: {error}")
        return False
    if not isinstance(mesh, Mapping):
        reasons.append(f"{label} A1 resolved mesh is not an object")
        return False

    nodes = mesh.get("nodes")
    if not isinstance(nodes, list) or not nodes:
        reasons.append(f"{label} A1 resolved mesh has no node coordinates")
        return False
    markers = mesh.get("element_markers")
    if (
        not isinstance(markers, list)
        or len(markers) != len(cells)
        or any(type(marker) is not int or marker < 0 for marker in markers)
    ):
        reasons.append(f"{label} A1 resolved mesh element_markers do not cover its volume cells")

    mesh_cell_parts = _nested(mesh, "cells", "mesh_parts")
    if isinstance(mesh_cell_parts, list) and mesh_cell_parts:
        magnetic_set = set(magnetic_elements)
        if len(mesh_cell_parts) != len(cells):
            reasons.append(f"{label} A1 mesh.cells.mesh_parts do not cover its volume cells")
        else:
            for index, role in enumerate(mesh_cell_parts):
                if not isinstance(role, str) or role not in {"magnetic", "transition_air", "far_air"}:
                    reasons.append(f"{label} A1 mesh.cells.mesh_parts[{index}] has an unsupported role")
                    break
                if (index in magnetic_set) != (role == "magnetic"):
                    reasons.append(
                        f"{label} A1 mesh.cells.mesh_parts contradict the resolved magnetic support selectors"
                    )
                    break

    # Validate the entire shared-domain mesh, including air-only nodes. The
    # native degeneracy scale below uses this full coordinate set.
    coordinates: list[tuple[float, float, float]] = []
    for node_index, raw in enumerate(nodes):
        if (
            not isinstance(raw, list)
            or len(raw) != 3
            or any(not _finite(value) for value in raw)
        ):
            reasons.append(f"{label} A1 resolved mesh node {node_index} has invalid coordinates")
            return False
        coordinates.append(tuple(float(value) for value in raw))

    cell_nodes: set[int] = set()
    for element_index in magnetic_elements:
        if not 0 <= element_index < len(cells):
            reasons.append(f"{label} A1 magnetic selector references a cell outside the resolved mesh")
            return False
        cell = cells[element_index]
        if len(cell) != 4 or len(set(cell)) != 4:
            reasons.append(f"{label} A1 magnetic cell {element_index} is not a nondegenerate Tet4")
            return False
        for node_index in cell:
            if not 0 <= node_index < len(nodes):
                reasons.append(f"{label} A1 magnetic cell {element_index} references a missing node")
                return False
            cell_nodes.add(node_index)

    if not magnetic_elements or not cell_nodes:
        reasons.append(f"{label} A1 resolved mesh has no magnetic Tet4 support")
        return False

    # Canonical film bounds remain scoped to the resolved magnetic support;
    # shared air padding must not expand the authored magnetic geometry.
    bounds = (
        (-0.5 * period_x, 0.5 * period_x),
        (-0.5 * period_y, 0.5 * period_y),
        (-0.5 * thickness, 0.5 * thickness),
    )
    for axis, (minimum, maximum) in enumerate(bounds):
        actual_values = [coordinates[index][axis] for index in cell_nodes]
        actual_minimum, actual_maximum = min(actual_values), max(actual_values)
        if (
            abs(actual_minimum - minimum) > coordinate_tolerance
            or abs(actual_maximum - maximum) > coordinate_tolerance
        ):
            axis_name = "xyz"[axis]
            reasons.append(
                f"{label} A1 realized magnetic support does not span the canonical {axis_name} bounds"
            )
    coordinate_owner: dict[tuple[float, float, float], int] = {}
    for node_index in cell_nodes:
        point = coordinates[node_index]
        prior = coordinate_owner.get(point)
        if prior is not None:
            reasons.append(
                f"{label} A1 magnetic support has coincident mesh nodes {prior} and {node_index}"
            )
            return False
        coordinate_owner[point] = node_index
    radial_tolerance = _a1_geometry_roundoff_tolerance(coordinate_scale, hole_radius)
    for node_index in cell_nodes:
        x, y, _ = coordinates[node_index]
        if math.hypot(x, y) < hole_radius - radial_tolerance:
            reasons.append(
                f"{label} A1 realized magnetic support contains a node inside the canonical through-hole"
            )
            break

    def tet_signed_volume_m3(cell: Sequence[int]) -> float:
        a, b, c, d = (coordinates[index] for index in cell)
        ab = (b[0] - a[0], b[1] - a[1], b[2] - a[2])
        ac = (c[0] - a[0], c[1] - a[1], c[2] - a[2])
        ad = (d[0] - a[0], d[1] - a[1], d[2] - a[2])
        determinant = (
            ab[0] * (ac[1] * ad[2] - ac[2] * ad[1])
            - ab[1] * (ac[0] * ad[2] - ac[2] * ad[0])
            + ab[2] * (ac[0] * ad[1] - ac[1] * ad[0])
        )
        return determinant / 6.0

    # Match the native mesh-scale epsilon using the full shared mesh, not only
    # magnetic nodes. All entries are non-optional after the validation above.
    mesh_extents = tuple(
        max(point[axis] for point in coordinates) - min(point[axis] for point in coordinates)
        for axis in range(3)
    )
    if any(not _finite(extent) for extent in mesh_extents):
        reasons.append(
            f"{label} A1 resolved full shared-mesh coordinate extent is non-finite"
        )
        return False
    mesh_scale = max(mesh_extents)
    if mesh_scale <= 0.0:
        mesh_scale = 1.0
    try:
        mesh_scale_cubed = mesh_scale**3
    except OverflowError:
        reasons.append(
            f"{label} A1 resolved full shared-mesh scale cannot represent native Tet4-volume epsilon"
        )
        return False
    if not _finite(mesh_scale_cubed):
        reasons.append(
            f"{label} A1 resolved full shared-mesh scale cannot represent native Tet4-volume epsilon"
        )
        return False
    mesh_volume_epsilon = max(mesh_scale_cubed * 1.0e-18, sys.float_info.min)

    # Match FemCellGeometry evidence ordering: these four faces are outward
    # oriented for a positive Tet4 determinant and shared faces must oppose.
    face_patterns = ((0, 1, 3), (1, 2, 3), (2, 0, 3), (0, 2, 1))
    cell_keys: set[tuple[int, int, int, int]] = set()
    parents = {element_index: element_index for element_index in magnetic_elements}
    ranks = {element_index: 0 for element_index in magnetic_elements}

    def find_root(element_index: int) -> int:
        root = element_index
        while parents[root] != root:
            root = parents[root]
        while parents[element_index] != element_index:
            parent = parents[element_index]
            parents[element_index] = root
            element_index = parent
        return root

    def join_components(left: int, right: int) -> None:
        left_root, right_root = find_root(left), find_root(right)
        if left_root == right_root:
            return
        if ranks[left_root] < ranks[right_root]:
            left_root, right_root = right_root, left_root
        parents[right_root] = left_root
        if ranks[left_root] == ranks[right_root]:
            ranks[left_root] += 1

    # Each entry stores the first incident cell, its oriented-face parity,
    # incidence count, and native-order face. This is O(number of cells), not
    # an all-cell pair search.
    face_incidence: dict[
        tuple[int, int, int], tuple[int, int, int, tuple[int, int, int]]
    ] = {}
    signed_cell_volumes: list[float] = []
    for element_index in magnetic_elements:
        cell = cells[element_index]
        cell_key = tuple(sorted(cell))
        if cell_key in cell_keys:
            reasons.append(f"{label} A1 magnetic support contains duplicate Tet4 cells")
            return False
        cell_keys.add(cell_key)
        signed_volume = tet_signed_volume_m3(cell)
        if not _finite(signed_volume) or abs(signed_volume) <= mesh_volume_epsilon:
            reasons.append(
                f"{label} A1 magnetic Tet4 {element_index} is degenerate under the native mesh-volume epsilon"
            )
            return False
        if signed_volume < 0.0:
            reasons.append(
                f"{label} A1 magnetic Tet4 {element_index} has negative tetra orientation"
            )
            return False
        signed_cell_volumes.append(signed_volume)

        for pattern in face_patterns:
            oriented_face = tuple(cell[index] for index in pattern)
            face_key = tuple(sorted(oriented_face))
            permutation = [face_key.index(node_index) for node_index in oriented_face]
            inversions = sum(
                permutation[left] > permutation[right]
                for left in range(3)
                for right in range(left + 1, 3)
            )
            orientation = -1 if inversions % 2 else 1
            previous = face_incidence.get(face_key)
            if previous is None:
                face_incidence[face_key] = (
                    element_index, orientation, 1, oriented_face,
                )
            elif previous[2] == 1:
                if previous[1] == orientation:
                    reasons.append(
                        f"{label} A1 paired Tet4 face has inconsistent outward orientation"
                    )
                    return False
                join_components(previous[0], element_index)
                face_incidence[face_key] = (
                    previous[0], previous[1], 2, previous[3],
                )
            else:
                reasons.append(f"{label} A1 magnetic mesh has a non-manifold Tet4 face")
                return False

    if len({find_root(element_index) for element_index in magnetic_elements}) != 1:
        reasons.append(f"{label} A1 resolved magnetic Tet4 support is disconnected")
        return False

    exposed_faces = [entry[3] for entry in face_incidence.values() if entry[2] == 1]
    if not exposed_faces:
        reasons.append(f"{label} A1 magnetic Tet4 support has no exposed boundary")
        return False

    realized_volume = math.fsum(signed_cell_volumes)
    boundary_edge_incidence: dict[tuple[int, int], tuple[int, int]] = {}
    boundary_volume_terms: list[float] = []
    wall_faces: list[tuple[int, int, int]] = []
    half_x, half_y, half_z = 0.5 * period_x, 0.5 * period_y, 0.5 * thickness
    for face in exposed_faces:
        points = [coordinates[index] for index in face]
        radii = [math.hypot(point[0], point[1]) for point in points]
        z_values = [point[2] for point in points]
        is_hole_wall = (
            max(z_values) - min(z_values) > coordinate_tolerance
            and all(abs(radius - hole_radius) <= radial_tolerance for radius in radii)
        )
        on_film_top = all(abs(value - half_z) <= coordinate_tolerance for value in z_values)
        on_film_bottom = all(abs(value + half_z) <= coordinate_tolerance for value in z_values)
        on_outer_side = any(
            all(abs(point[axis] - bound) <= coordinate_tolerance for point in points)
            for axis, bound in (
                (0, -half_x), (0, half_x), (1, -half_y), (1, half_y),
            )
        )
        if is_hole_wall:
            wall_faces.append(face)
        elif on_film_top or on_film_bottom:
            centroid_radius = math.hypot(
                math.fsum(point[0] for point in points) / 3.0,
                math.fsum(point[1] for point in points) / 3.0,
            )
            if centroid_radius < hole_radius - radial_tolerance:
                reasons.append(
                    f"{label} A1 exposed film face caps the canonical through-hole"
                )
                return False
        elif on_outer_side:
            pass
        else:
            reasons.append(
                f"{label} A1 resolved magnetic mesh has an exposed face inside the canonical support"
            )
            return False

        a, b, c = points
        boundary_volume_terms.append(
            (
                a[0] * (b[1] * c[2] - b[2] * c[1])
                - a[1] * (b[0] * c[2] - b[2] * c[0])
                + a[2] * (b[0] * c[1] - b[1] * c[0])
            )
            / 6.0
        )
        for left, right in ((face[0], face[1]), (face[1], face[2]), (face[2], face[0])):
            edge_key = tuple(sorted((left, right)))
            direction = 1 if left < right else -1
            count, orientation_sum = boundary_edge_incidence.get(edge_key, (0, 0))
            boundary_edge_incidence[edge_key] = (count + 1, orientation_sum + direction)

    if not wall_faces:
        reasons.append(
            f"{label} A1 realized mesh has no exposed cylindrical through-hole boundary at the canonical center and radius"
        )
        return False
    if any(count != 2 or orientation_sum != 0 for count, orientation_sum in boundary_edge_incidence.values()):
        reasons.append(f"{label} A1 exposed support boundary is not a closed oriented manifold")
        return False
    boundary_volume = math.fsum(boundary_volume_terms)
    volume_relative_tolerance = 128.0 * math.ulp(1.0) * max(
        1, len(signed_cell_volumes), len(boundary_volume_terms)
    )
    volume_tolerance = volume_relative_tolerance * max(
        abs(realized_volume), abs(boundary_volume), abs(canonical_volume), 1.0e-300
    )
    if (
        not _finite_positive(boundary_volume)
        or abs(realized_volume - boundary_volume) > volume_tolerance
    ):
        # This consistency check follows the conforming face-complex checks; it
        # is not, by itself, a test for arbitrary geometric self-intersections.
        reasons.append(
            f"{label} A1 signed Tet4 volume does not match its reconstructed oriented boundary volume"
        )
        return False

    wall_nodes = {index for face in wall_faces for index in face}
    wall_neighbors: dict[int, set[int]] = {index: set() for index in wall_nodes}
    max_projected_edge = 0.0
    max_wall_face_angle = 0.0
    for face in wall_faces:
        face_angles = sorted(
            math.atan2(coordinates[index][1], coordinates[index][0]) % math.tau
            for index in face
        )
        face_gaps = [
            (face_angles[(index + 1) % len(face_angles)] - face_angles[index]) % math.tau
            for index in range(len(face_angles))
        ]
        max_wall_face_angle = max(max_wall_face_angle, math.tau - max(face_gaps))
        for left_position, left in enumerate(face):
            for right in face[left_position + 1 :]:
                wall_neighbors[left].add(right)
                wall_neighbors[right].add(left)
                left_point, right_point = coordinates[left], coordinates[right]
                projected_length = math.hypot(
                    left_point[0] - right_point[0], left_point[1] - right_point[1]
                )
                max_projected_edge = max(max_projected_edge, projected_length)
    pending = [next(iter(wall_nodes))]
    connected_wall_nodes: set[int] = set()
    while pending:
        current = pending.pop()
        if current in connected_wall_nodes:
            continue
        connected_wall_nodes.add(current)
        pending.extend(wall_neighbors[current] - connected_wall_nodes)
    wall_z = [coordinates[index][2] for index in wall_nodes]
    if connected_wall_nodes != wall_nodes:
        reasons.append(f"{label} A1 cylindrical wall boundary is disconnected")
    if (
        abs(min(wall_z) + 0.5 * thickness) > coordinate_tolerance
        or abs(max(wall_z) - 0.5 * thickness) > coordinate_tolerance
    ):
        reasons.append(f"{label} A1 cylindrical wall does not pass through the full film thickness")
    if max_projected_edge > interface_hmax + coordinate_tolerance:
        reasons.append(
            f"{label} A1 cylindrical wall mesh edge exceeds the canonical near-film hmax"
        )

    ring_max_angle = 0.0
    ring_edge_sets: list[set[tuple[int, int]]] = []
    for target_z, ring_name in (
        (-0.5 * thickness, "bottom"),
        (0.5 * thickness, "top"),
    ):
        ring_edges: set[tuple[int, int]] = set()
        for face in wall_faces:
            on_plane = [
                index
                for index in face
                if abs(coordinates[index][2] - target_z) <= coordinate_tolerance
            ]
            if len(on_plane) == 2:
                ring_edges.add(tuple(sorted(on_plane)))
        ring_nodes = {index for edge in ring_edges for index in edge}
        adjacency: dict[int, set[int]] = {index: set() for index in ring_nodes}
        for left, right in ring_edges:
            adjacency[left].add(right)
            adjacency[right].add(left)
        if len(ring_nodes) < 8 or not ring_edges or any(len(neighbors) != 2 for neighbors in adjacency.values()):
            reasons.append(f"{label} A1 {ring_name} hole boundary is not a closed, resolved ring")
            continue
        ring_pending = [next(iter(ring_nodes))]
        ring_connected: set[int] = set()
        while ring_pending:
            current = ring_pending.pop()
            if current in ring_connected:
                continue
            ring_connected.add(current)
            ring_pending.extend(adjacency[current] - ring_connected)
        if ring_connected != ring_nodes or len(ring_edges) != len(ring_nodes):
            reasons.append(f"{label} A1 {ring_name} hole boundary is not one closed ring")
            continue
        ring_edge_sets.append(ring_edges)
        ordered = sorted(
            (
                (math.atan2(coordinates[index][1], coordinates[index][0]) % math.tau, index)
                for index in ring_nodes
            )
        )
        angles = [entry[0] for entry in ordered]
        index_order = [entry[1] for entry in ordered]
        gaps = [
            (angles[(index + 1) % len(angles)] - angles[index]) % math.tau
            for index in range(len(angles))
        ]
        if any(gap <= coordinate_tolerance / hole_radius for gap in gaps):
            reasons.append(f"{label} A1 {ring_name} hole boundary has duplicate angular vertices")
            continue
        ring_max_angle = max(ring_max_angle, max(gaps))
        for index, left in enumerate(index_order):
            right = index_order[(index + 1) % len(index_order)]
            if tuple(sorted((left, right))) not in ring_edges:
                reasons.append(f"{label} A1 {ring_name} ring connectivity does not follow its circular boundary")
                break
        polygon_area = 0.5 * abs(
            math.fsum(
                coordinates[index_order[index]][0]
                * coordinates[index_order[(index + 1) % len(index_order)]][1]
                - coordinates[index_order[(index + 1) % len(index_order)]][0]
                * coordinates[index_order[index]][1]
                for index in range(len(index_order))
            )
        )
        chord_segment_area = 0.5 * hole_radius * hole_radius * math.fsum(
            gap - math.sin(gap) for gap in gaps
        )
        polygon_roundoff = (
            512.0 * math.ulp(1.0) * math.pi * hole_radius * hole_radius
            + 2.0 * math.pi * hole_radius * radial_tolerance
        )
        if (
            polygon_area <= 0.0
            or abs(math.pi * hole_radius * hole_radius - polygon_area - chord_segment_area)
            > polygon_roundoff
        ):
            reasons.append(f"{label} A1 {ring_name} ring does not realize a circular chord boundary")

    if len(ring_edge_sets) == 2:
        wall_edge_counts: dict[tuple[int, int], int] = {}
        for face in wall_faces:
            for left_position, left in enumerate(face):
                for right in face[left_position + 1 :]:
                    edge = tuple(sorted((left, right)))
                    wall_edge_counts[edge] = wall_edge_counts.get(edge, 0) + 1
        if any(count > 2 for count in wall_edge_counts.values()):
            reasons.append(f"{label} A1 cylindrical wall surface has a non-manifold edge")
        exposed_wall_edges = {edge for edge, count in wall_edge_counts.items() if count == 1}
        if exposed_wall_edges != ring_edge_sets[0] | ring_edge_sets[1]:
            reasons.append(
                f"{label} A1 cylindrical wall has a gap, cap, or internal boundary before the opposite film face"
            )

    if ring_max_angle <= 0.0:
        reasons.append(f"{label} A1 through-hole has no measurable full-circumference boundary")
        return False
    maximum_allowed_angle = 2.0 * math.asin(
        min(1.0, interface_hmax / (2.0 * hole_radius))
    )
    maximum_wall_angle = max(ring_max_angle, max_wall_face_angle)
    if maximum_wall_angle > maximum_allowed_angle + coordinate_tolerance / hole_radius:
        reasons.append(
            f"{label} A1 through-hole wall angular span exceeds the canonical near-film hmax"
        )

    sagitta = hole_radius * (1.0 - math.cos(0.5 * maximum_wall_angle))
    maximum_chord_deficit = (
        math.pi
        * (hole_radius * hole_radius - (hole_radius - sagitta) ** 2)
        * thickness
    )
    maximum_realized_volume = canonical_volume + maximum_chord_deficit
    if (
        realized_volume < canonical_volume - volume_tolerance
        or realized_volume > maximum_realized_volume + volume_tolerance
    ):
        reasons.append(
            f"{label} A1 realized magnetic Tet4 volume is inconsistent with the canonical circular support and measured chord error"
        )
    return len(reasons) == initial_reason_count


def _require_metadata_number(
    value: object,
    expected: object,
    label: str,
    reasons: list[str],
    *,
    tolerance: float = 1.0e-12,
) -> bool:
    if not _finite(value) or not _finite(expected):
        reasons.append(f"{label} is missing or non-finite in native benchmark metadata")
        return False
    if _relative_error(float(value), float(expected)) > tolerance:
        reasons.append(
            f"{label}={float(value)!r} does not match canonical value {float(expected)!r}"
        )
        return False
    return True


def _validate_explicit_eigen_solver_policy(
    value: object,
    parameters: Mapping[str, Any],
    label: str,
    reasons: list[str],
    *,
    tolerance_field: str = "relative_tolerance",
) -> bool:
    """Require authoring and resolved plans to carry the same EPS/KSP budget."""

    search = parameters.get("eigen_search")
    if not isinstance(search, Mapping):
        reasons.append(f"canonical parameters lack eigen_search for {label}")
        return False
    expected = {
        "relative_tolerance": search.get("relative_tolerance"),
        "max_outer_iterations": search.get("max_outer_iterations"),
        "max_linear_iterations": search.get("max_linear_iterations"),
    }
    if not isinstance(value, Mapping):
        reasons.append(f"{label} must expose the explicit EPS/KSP policy")
        return False
    valid = _require_metadata_number(
        value.get(tolerance_field),
        expected["relative_tolerance"],
        f"{label}.{tolerance_field}",
        reasons,
    )
    for field in ("max_outer_iterations", "max_linear_iterations"):
        actual = value.get(field)
        wanted = expected[field]
        if (
            isinstance(actual, bool)
            or not isinstance(actual, int)
            or actual <= 0
            or not isinstance(wanted, int)
            or wanted <= 0
            or actual != wanted
        ):
            reasons.append(
                f"{label}.{field}={actual!r} does not match the explicit positive canonical limit {wanted!r}"
            )
            valid = False
    return valid


def _canonical_primary_search(
    parameters: Mapping[str, Any], case: str, reasons: list[str],
) -> tuple[int | None, tuple[float, float] | None]:
    search = parameters.get("eigen_search")
    if not isinstance(search, Mapping):
        reasons.append("canonical parameters lack eigen_search for the primary modal request")
        return None, None
    count_field = "gamma_requested_modes" if case == "c0" else "initial_requested_modes"
    count = search.get(count_field)
    if type(count) is not int or count <= 0:
        reasons.append(f"canonical eigen_search.{count_field} must be a positive integer")
        count = None
    window = search.get("frequency_window_hz")
    if (
        not isinstance(window, list)
        or len(window) != 2
        or not all(_finite(value) and float(value) > 0.0 for value in window)
        or float(window[0]) >= float(window[1])
    ):
        reasons.append("canonical eigen_search.frequency_window_hz must contain two finite positive increasing bounds")
        resolved_window = None
    else:
        resolved_window = (float(window[0]), float(window[1]))
    return count, resolved_window


def _validate_primary_search_parameters(
    metadata: Mapping[str, Any],
    diagnostics: Mapping[str, Any],
    case: str,
    parameters: Mapping[str, Any],
    reasons: list[str],
) -> dict[str, Any]:
    """Bind authored, resolved and per-sample primary search requests."""

    local_reasons: list[str] = []
    requested_count, requested_window = _canonical_primary_search(
        parameters, case, local_reasons,
    )
    if requested_count is None or requested_window is None:
        reasons.extend(local_reasons)
        return _new_check("fail", reasons=local_reasons)

    def require_count(value: object, label: str) -> None:
        if type(value) is not int or value != requested_count:
            local_reasons.append(
                f"{label}={value!r} does not match canonical requested mode cap {requested_count}"
            )

    def require_window(value: object, label: str) -> None:
        if (
            not isinstance(value, list)
            or len(value) != 2
            or not all(_finite(item) for item in value)
        ):
            local_reasons.append(f"{label} must contain two finite Hz bounds")
            return
        if any(
            _relative_error(float(actual), expected) > 1.0e-12
            for actual, expected in zip(value, requested_window)
        ):
            local_reasons.append(
                f"{label}={value!r} does not match canonical requested window {list(requested_window)!r}"
            )

    def require_resolved_window(value: object, label: str) -> None:
        if (
            not isinstance(value, list)
            or len(value) != 2
            or not all(_finite(item) for item in value)
            or float(value[0]) < 0.0
            or float(value[0]) >= float(value[1])
        ):
            local_reasons.append(f"{label} must contain two finite increasing Hz bounds with a nonnegative lower bound")
            return
        if float(value[0]) > requested_window[0] or float(value[1]) < requested_window[1]:
            local_reasons.append(
                f"{label}={value!r} does not cover canonical requested window {list(requested_window)!r}"
            )

    benchmark = _metadata_benchmark_block(metadata)
    eigensolve = benchmark.get("eigensolve") if isinstance(benchmark, Mapping) else None
    if not isinstance(eigensolve, Mapping):
        local_reasons.append("primary authored metadata lacks eigensolve search parameters")
    else:
        if eigensolve.get("target") != "frequency_window":
            local_reasons.append("primary authored eigensolve.target must be frequency_window")
        require_count(eigensolve.get("requested_mode_count"), "primary authored requested_mode_count")
        require_window(eigensolve.get("frequency_window_hz"), "primary authored frequency_window_hz")

    plan = _metadata_backend_plan(metadata)
    if not isinstance(plan, Mapping):
        local_reasons.append("primary metadata lacks resolved execution_plan.backend_plan")
    else:
        require_count(plan.get("count"), "primary backend_plan.count")
        target = plan.get("target")
        if not isinstance(target, Mapping) or target.get("kind") != "frequency_window":
            local_reasons.append("primary backend_plan.target.kind must be frequency_window")
        else:
            require_window(
                [target.get("frequency_min_hz"), target.get("frequency_max_hz")],
                "primary backend_plan.target frequency bounds",
            )

    require_count(diagnostics.get("requested_mode_count"), "primary solver requested_mode_count")
    require_window(diagnostics.get("requested_window_hz"), "primary solver requested_window_hz")
    require_resolved_window(
        diagnostics.get("resolved_search_window_hz"),
        "primary solver resolved_search_window_hz",
    )

    sample_diagnostics = diagnostics.get("sample_solver_diagnostics")
    if case in PATH_CASES and not isinstance(sample_diagnostics, list):
        local_reasons.append("primary path solver diagnostics lack per-sample search requests")
    if isinstance(sample_diagnostics, list):
        expected_indices = set(range(EXPECTED_PATH_SAMPLE_COUNT)) if case in PATH_CASES else {0}
        observed_indices: set[int] = set()
        for ordinal, entry in enumerate(sample_diagnostics):
            label = f"primary sample_solver_diagnostics[{ordinal}]"
            if not isinstance(entry, Mapping):
                local_reasons.append(f"{label} must be an object")
                continue
            sample_index = entry.get("sample_index")
            if type(sample_index) is not int or sample_index < 0:
                local_reasons.append(f"{label}.sample_index must be a nonnegative integer")
                continue
            if sample_index in observed_indices:
                local_reasons.append(f"{label} duplicates sample_index {sample_index}")
            observed_indices.add(sample_index)
            sample = entry.get("diagnostics")
            if not isinstance(sample, Mapping):
                local_reasons.append(f"{label}.diagnostics must be an object")
                continue
            require_count(sample.get("requested_mode_count"), f"{label}.diagnostics.requested_mode_count")
            require_window(sample.get("requested_window_hz"), f"{label}.diagnostics.requested_window_hz")
            require_resolved_window(
                sample.get("resolved_search_window_hz"),
                f"{label}.diagnostics.resolved_search_window_hz",
            )
        if observed_indices != expected_indices:
            local_reasons.append(
                "primary per-sample solver diagnostics do not cover the expected sample indices exactly"
            )

    reasons.extend(local_reasons)
    return _new_check(
        "fail" if local_reasons else "pass",
        requested_mode_count=requested_count,
        requested_window_hz=list(requested_window),
        sample_diagnostic_count=len(sample_diagnostics) if isinstance(sample_diagnostics, list) else 0,
        reasons=local_reasons,
    )


def _window_certificate_issue(
    completeness: object,
    label: str,
    *,
    minimum_observed_modes: int,
    requested_mode_count: int | None,
    require_exact_counts: bool,
) -> tuple[str, str | None]:
    """Return whether native diagnostics prove complete search coverage."""

    if not isinstance(completeness, Mapping):
        return "not_verified", f"{label} has no window_completeness object"
    status = completeness.get("status")
    if status != "certified":
        return "not_verified", f"{label} window status {status!r} is not certified"
    if completeness.get("certification_method") != "contour_interval_count":
        return "fail", f"{label} certified status lacks the native contour_interval_count method"
    if completeness.get("additional_modes_may_exist") is not False:
        return "fail", f"{label} claims certification while additional modes may exist or the field is missing"
    if completeness.get("result_truncated") is not False:
        return "fail", f"{label} claims certification while result_truncated is true or missing"
    if not require_exact_counts:
        return "pass", None

    count_fields = (
        "estimated_modes_in_window",
        "certified_modes_in_window",
        "returned_modes",
    )
    counts = [completeness.get(field) for field in count_fields]
    if any(type(value) is not int or value < 0 for value in counts):
        return "fail", f"{label} certified status lacks exact nonnegative native mode counts"
    estimated, certified, returned = counts
    if not (estimated == certified == returned and certified >= minimum_observed_modes):
        return "fail", f"{label} certified counts contradict each other or the published modes"
    if type(requested_mode_count) is not int or requested_mode_count <= 0:
        return "fail", f"{label} cannot bind its returned count to the canonical positive mode cap"
    if returned > requested_mode_count:
        return "fail", f"{label} returned mode count exceeds the canonical requested mode cap"
    if "accepted_modes_before_cap" in completeness:
        before_cap = completeness.get("accepted_modes_before_cap")
        if type(before_cap) is not int or before_cap < 0 or before_cap != returned:
            return "fail", f"{label} accepted_modes_before_cap contradicts the certified returned count"
    return "pass", None


def _validate_primary_window_completeness(
    diagnostics: Mapping[str, Any],
    spectrum: Mapping[str, Any],
    case: str,
    reasons: list[str],
    *,
    requested_mode_count: int | None,
) -> dict[str, Any]:
    """Require an explicit, internally consistent native certificate per k sample."""

    local_reasons: list[str] = []
    raw_samples = spectrum.get("samples")
    if not isinstance(raw_samples, list):
        local_reasons.append("primary spectrum samples must be an array before window completeness can be checked")
        raw_samples = []
    sample_counts = {
        sample.get("sample_index"): len(sample.get("modes", []))
        for sample in raw_samples
        if isinstance(sample, Mapping) and type(sample.get("sample_index")) is int
        and isinstance(sample.get("modes"), list)
    }
    is_path = case in PATH_CASES
    aggregate_issue_status, aggregate_issue = _window_certificate_issue(
        diagnostics.get("window_completeness"),
        "primary aggregate",
        minimum_observed_modes=max(sample_counts.values(), default=0),
        requested_mode_count=requested_mode_count,
        require_exact_counts=not is_path,
    )
    if aggregate_issue is not None:
        local_reasons.append(aggregate_issue)

    per_sample_statuses: dict[int, str] = {}
    sample_diagnostics = diagnostics.get("sample_solver_diagnostics")
    if is_path:
        if not isinstance(sample_diagnostics, list) or len(sample_diagnostics) != EXPECTED_PATH_SAMPLE_COUNT:
            local_reasons.append("primary path completeness requires diagnostics for all 61 samples")
        else:
            observed: set[int] = set()
            for ordinal, entry in enumerate(sample_diagnostics):
                if not isinstance(entry, Mapping) or type(entry.get("sample_index")) is not int:
                    local_reasons.append(f"primary sample completeness entry {ordinal} has no integer sample_index")
                    continue
                sample_index = entry["sample_index"]
                if sample_index in observed:
                    local_reasons.append(f"primary sample completeness duplicates index {sample_index}")
                    continue
                observed.add(sample_index)
                sample = entry.get("diagnostics")
                status, issue = _window_certificate_issue(
                    sample.get("window_completeness") if isinstance(sample, Mapping) else None,
                    f"primary sample {sample_index}",
                    minimum_observed_modes=sample_counts.get(sample_index, 0),
                    requested_mode_count=requested_mode_count,
                    require_exact_counts=True,
                )
                per_sample_statuses[sample_index] = status
                if issue is not None:
                    local_reasons.append(issue)
            if observed != set(range(EXPECTED_PATH_SAMPLE_COUNT)):
                local_reasons.append("primary sample completeness does not cover indices 0 through 60 exactly")
    elif isinstance(sample_diagnostics, list):
        if (
            len(sample_diagnostics) != 1
            or not isinstance(sample_diagnostics[0], Mapping)
            or type(sample_diagnostics[0].get("sample_index")) is not int
            or sample_diagnostics[0].get("sample_index") != 0
        ):
            local_reasons.append("C0 sample completeness diagnostics must identify its sole Gamma sample")
        else:
            sample = sample_diagnostics[0].get("diagnostics")
            status, issue = _window_certificate_issue(
                sample.get("window_completeness") if isinstance(sample, Mapping) else None,
                "C0 Gamma sample",
                minimum_observed_modes=sample_counts.get(0, 0),
                requested_mode_count=requested_mode_count,
                require_exact_counts=True,
            )
            per_sample_statuses[0] = status
            if issue is not None:
                local_reasons.append(issue)

    if local_reasons:
        reasons.extend(local_reasons)
    if aggregate_issue_status == "fail" or "fail" in per_sample_statuses.values():
        status = "fail"
    elif local_reasons or aggregate_issue_status != "pass" or any(
        sample_status != "pass" for sample_status in per_sample_statuses.values()
    ):
        status = "not_verified"
    else:
        status = "pass"
    return _new_check(
        status,
        aggregate_status=(
            diagnostics.get("window_completeness", {}).get("status")
            if isinstance(diagnostics.get("window_completeness"), Mapping)
            else "missing"
        ),
        per_sample_statuses={str(index): value for index, value in sorted(per_sample_statuses.items())},
        reasons=local_reasons,
    )


def _validate_benchmark_metadata(
    metadata: Mapping[str, Any],
    case: str,
    parameters: Mapping[str, Any],
    label: str,
    reasons: list[str],
    *,
    require_uniform_slab: bool,
    allow_airbox_change: bool = False,
) -> bool:
    """Validate material/geometry/equilibrium from the native metadata graph."""

    benchmark = _metadata_benchmark_block(metadata)
    if benchmark is None:
        reasons.append(f"{label} lacks problem_meta.runtime_metadata.comsol_nonzero_k_dispersion")
        return False
    valid = True
    if benchmark.get("schema_version") != "fullmag.comsol_nonzero_k_benchmark.v1":
        reasons.append(f"{label} has an unsupported benchmark metadata schema")
        valid = False
    if benchmark.get("benchmark_id") != parameters.get("benchmark_id"):
        reasons.append(f"{label} benchmark_id does not match canonical parameters")
        valid = False
    if benchmark.get("case_id") != case:
        reasons.append(f"{label} case_id does not match {case}")
        valid = False

    geometry = benchmark.get("geometry")
    material = benchmark.get("material")
    equilibrium = benchmark.get("equilibrium")
    eigensolve = benchmark.get("eigensolve")
    if not all(isinstance(value, Mapping) for value in (geometry, material, equilibrium, eigensolve)):
        reasons.append(f"{label} is missing native geometry/material/equilibrium/eigensolve metadata")
        return False
    canonical_geometry = parameters.get("geometry")
    canonical_material = parameters.get("material")
    canonical_bias = parameters.get("bias_H_A_per_m")
    if not isinstance(canonical_geometry, Mapping) or not isinstance(canonical_material, Mapping):
        reasons.append("canonical parameters cannot provide a material/geometry signature")
        return False
    if not _validate_resolved_backend_plan(
        metadata,
        case,
        parameters,
        label,
        reasons,
        require_uniform_slab=require_uniform_slab,
        allow_airbox_change=allow_airbox_change,
    ):
        valid = False
    canonical_thickness = canonical_geometry.get("film_thickness_m")
    actual_thickness = geometry.get("film_thickness_m")
    film_size_candidate = geometry.get("film_size_m")
    if actual_thickness is None and isinstance(film_size_candidate, list) and len(film_size_candidate) == 3:
        actual_thickness = film_size_candidate[-1]
    if not _require_metadata_number(actual_thickness, canonical_thickness, f"{label}.geometry.film_thickness_m", reasons):
        valid = False
    airbox = geometry.get("air_padding_each_side_m")
    if allow_airbox_change:
        if not _finite(airbox) or float(airbox) <= 0.0:
            reasons.append(f"{label}.geometry.air_padding_each_side_m must be finite and positive")
            valid = False
    elif not _require_metadata_number(
        airbox,
        canonical_geometry.get("air_padding_each_side_m"),
        f"{label}.geometry.air_padding_each_side_m",
        reasons,
    ):
        valid = False
    if case in PATH_CASES and isinstance(_metadata_backend_plan(metadata), Mapping):
        frame = _metadata_backend_plan(metadata).get("domain_frame")
        if isinstance(frame, Mapping):
            object_min = frame.get("object_bounds_min")
            object_max = frame.get("object_bounds_max")
            mesh_min = frame.get("mesh_bounds_min")
            mesh_max = frame.get("mesh_bounds_max")
            if all(
                isinstance(vector, list) and len(vector) == 3 and all(_finite(value) for value in vector)
                for vector in (object_min, object_max, mesh_min, mesh_max)
            ):
                lower = float(object_min[2]) - float(mesh_min[2])
                upper = float(mesh_max[2]) - float(object_max[2])
                if _finite(airbox) and (_relative_error(lower, float(airbox)) > 1.0e-8 or _relative_error(upper, float(airbox)) > 1.0e-8):
                    reasons.append(f"{label} DomainFrameIR z padding does not match geometry.air_padding_each_side_m")
    film_size = geometry.get("film_size_m")
    thickness = canonical_geometry.get("film_thickness_m")
    if not isinstance(film_size, list) or len(film_size) != 3 or not _finite(film_size[-1]) or not _finite(thickness):
        reasons.append(f"{label}.geometry.film_size_m must expose a finite z thickness")
        valid = False
    elif _relative_error(float(film_size[-1]), float(thickness)) > 1.0e-12:
        reasons.append(f"{label}.geometry.film_size_m[2] does not match canonical film thickness")
        valid = False
    if case in PATH_CASES:
        expected_sampling = f"Gamma-X-M-Gamma, {EXPECTED_PATH_SAMPLE_COUNT} samples"
        if eigensolve.get("k_sampling") != expected_sampling:
            reasons.append(
                f"{label}.eigensolve.k_sampling must declare the canonical {expected_sampling!r} path"
            )
            valid = False
        canonical_periods = (
            canonical_geometry.get("period_x_m"),
            canonical_geometry.get("period_y_m"),
        )
        actual_period = geometry.get("lattice_period_m")
        if not _finite(actual_period) or not all(_finite(value) for value in canonical_periods):
            reasons.append(f"{label}.geometry.lattice_period_m must expose the canonical in-plane cell")
            valid = False
        elif any(
            _relative_error(float(actual_period), float(value)) > 1.0e-12
            for value in canonical_periods
        ):
            reasons.append(f"{label}.geometry.lattice_period_m does not match the canonical x/y periods")
            valid = False
        if isinstance(film_size, list) and len(film_size) == 3:
            for actual, expected, name in zip(
                film_size[:2], canonical_periods, ("x", "y")
            ):
                if not _require_metadata_number(
                    actual,
                    expected,
                    f"{label}.geometry.film_size_m[{name}] (in-plane cell size)",
                    reasons,
                    tolerance=1.0e-12,
                ):
                    valid = False
    for actual_field, canonical_field in (
        ("Ms_A_per_m", "Ms_A_per_m"),
        ("Aex_J_per_m", "Aex_J_per_m"),
        ("mu0_H_per_m", "mu0_H_per_m"),
        # The public guide calls this gamma_m_per_A_s while the canonical
        # parameter sheet uses the explicit gamma0_m_per_A_s name.
        ("gamma_m_per_A_s", "gamma0_m_per_A_s"),
    ):
        expected = canonical_material.get(canonical_field)
        if not _require_metadata_number(material.get(actual_field), expected, f"{label}.material.{actual_field}", reasons):
            valid = False
    bias = material.get("bias_field_A_per_m")
    if not isinstance(bias, list) or len(bias) != 3 or not isinstance(canonical_bias, list) or len(canonical_bias) != 3:
        reasons.append(f"{label}.material.bias_field_A_per_m must be a canonical length-3 vector")
        valid = False
    else:
        for index, (actual, expected) in enumerate(zip(bias, canonical_bias)):
            if not _require_metadata_number(actual, expected, f"{label}.material.bias_field_A_per_m[{index}]", reasons):
                valid = False
    dmi_disabled = (
        material.get("DMI") is False
        or material.get("dmi") in {"disabled", "off", "none", 0, 0.0}
    )
    surface_anisotropy_disabled = (
        material.get("surface_anisotropy") is False
        or material.get("Ks_surface_A") in (0, 0.0)
    )
    volume_anisotropy_disabled = material.get("K_volume_A_per_m") in (0, 0.0)
    if not dmi_disabled or not surface_anisotropy_disabled or not volume_anisotropy_disabled:
        reasons.append(f"{label} must prove DMI and surface anisotropy are disabled")
        valid = False
    initial_magnetization = equilibrium.get("initial_magnetization")
    if initial_magnetization != [1.0, 0.0, 0.0]:
        reasons.append(f"{label}.equilibrium.initial_magnetization is not the canonical x-aligned state")
        valid = False
    if equilibrium.get("reuse_for_all_k") is not True:
        reasons.append(f"{label}.equilibrium.reuse_for_all_k must be true")
        valid = False
    if eigensolve.get("operator") != "full_2x2" or eigensolve.get("complex_arithmetic") is not True:
        reasons.append(f"{label} does not prove the complex full_2x2 modal operator")
        valid = False
    if eigensolve.get("alpha") != 0 or eigensolve.get("damping_policy") != "ignore":
        reasons.append(f"{label} does not prove the zero-damping eigen solve")
        valid = False
    if not _validate_explicit_eigen_solver_policy(
        eigensolve.get("eigen_solver"),
        parameters,
        f"{label}.eigensolve.eigen_solver",
        reasons,
    ):
        valid = False
    if require_uniform_slab:
        hole_radius = geometry.get("hole_radius_m")
        if hole_radius is not None:
            reasons.append(f"{label} has a hole and is outside homogeneous-slab analytic applicability")
            valid = False
        if eigensolve.get("magnetostatic_bc") != "floquet_airbox":
            reasons.append(f"{label} does not use the finite Floquet airbox required by C1 KS control")
            valid = False
    if case == "c0" and eigensolve.get("magnetostatic_bc") != "open":
        reasons.append(f"{label} C0 magnetostatic_bc is not open")
        valid = False
    if case == "a1" and not _validate_a1_realized_geometry(
        metadata, parameters, label, reasons
    ):
        valid = False
    return valid


def _kalinikos_frequency_hz_general_phi(
    k: float,
    sin_squared_phi: float,
    parameters: Mapping[str, Any],
) -> float | None:
    """Kalinikos-Slavin n=0 dipole-exchange dispersion at an arbitrary in-plane
    propagation angle ``phi`` between the wavevector ``k`` and the (in-plane)
    equilibrium magnetization, given here through ``sin_squared_phi = sin(phi)**2``.

    General published form (theta = 90 deg: both M and k in-plane):

        X    = H + omega_M-equivalent exchange field, i.e. (bias + 2*Aex*k^2/(mu0*Ms))
        P00  = p00_demag_factor(k, film_thickness_m)   (0 at k=0, 1 as k*d -> inf)
        F00  = X + Ms*(1 - P00)          (angle-independent factor)
        F90  = X + Ms*P00*sin^2(phi)     (angle-dependent factor)
        omega^2 = F00 * F90

    This reduces EXACTLY (verified numerically to machine precision for many k
    spanning the C1 benchmark's 0..X-point range) to the existing backward-volume
    special case at phi=0 (sin^2(phi)=0, giving omega^2 = X*(X+Ms*(1-P00))) and to
    the existing damon-eshbach special case at phi=pi/2 (sin^2(phi)=1, giving
    omega^2 = (X+Ms*(1-P00))*(X+Ms*P00)) -- i.e. exactly the two dispatched
    formulas this function replaces, for all k, not just in a limit.

    A candidate general formula quoted from an external audit note (of the form
    F00 = P + sin^2(phi)*(1 - P*(1+cos^2(phi)) + omega_M*P*(1-P)*sin^2(phi)/X),
    used as omega^2 = X*(X+omega_M*F00)) was checked numerically against both
    special cases and found NOT to reduce correctly at phi=0 (it collapses to the
    open, no-demag Kittel value instead of the backward-volume value; the diff
    was ~6.5 GHz on this benchmark, nowhere near zero). It was discarded in favor
    of the form implemented here, which does reduce correctly.

    The finite Dirichlet airbox is intentionally not folded into this oracle;
    the angle-independent factor ``F00`` uses the open-film term.
    The finite-airbox offset and its convergence are checked independently by
    the Gamma-point Kittel and airbox controls.  A uniform Nz substitution is
    not an exact finite-airbox Green function, so it must not be presented as a
    nonzero-k analytic reference.
    """
    thickness = _nested(parameters, "geometry", "film_thickness_m")
    ms = _nested(parameters, "material", "Ms_A_per_m")
    aex = _nested(parameters, "material", "Aex_J_per_m")
    mu0 = _nested(parameters, "material", "mu0_H_per_m")
    gamma0 = _nested(parameters, "material", "gamma0_m_per_A_s")
    bias_values = _nested(parameters, "bias_H_A_per_m")
    bias = bias_values[0] if isinstance(bias_values, list) and bias_values else None
    if not all(_finite(value) for value in (k, thickness, ms, aex, mu0, gamma0, bias, sin_squared_phi)):
        return None
    if k < 0.0 or not (-1.0e-9 <= sin_squared_phi <= 1.0 + 1.0e-9):
        return None
    sin_squared_phi = min(max(sin_squared_phi, 0.0), 1.0)
    try:
        p_factor = p00_demag_factor(float(k), float(thickness))
    except ValueError:
        return None
    exchange_field = 2.0 * float(aex) * float(k) * float(k) / (float(mu0) * float(ms))
    common = float(bias) + exchange_field
    angle_independent = common + float(ms) * (1.0 - p_factor)
    angle_dependent = common + float(ms) * p_factor * sin_squared_phi
    if angle_independent <= 0.0 or angle_dependent <= 0.0:
        return None
    return float(gamma0) * math.sqrt(angle_independent * angle_dependent) / (2.0 * math.pi)


def _sin_squared_phi_from_k_vector(vector: Sequence[float]) -> float | None:
    """sin^2(phi) between an in-plane wavevector and the canonical x-aligned
    equilibrium magnetization (validated elsewhere as [1, 0, 0]).  At k=0 the
    angle is undefined but immaterial (both KS factors coincide with the
    Kittel value regardless of phi), so 0.0 is returned.
    """
    if len(vector) != 3 or not all(_finite(value) for value in vector):
        return None
    kx, ky, kz = (float(value) for value in vector)
    in_plane_scale = max(1.0, abs(kx), abs(ky))
    if abs(kz) > 1.0e-8 * in_plane_scale:
        return None
    denominator = kx * kx + ky * ky
    if denominator <= 0.0:
        return 0.0
    return (ky * ky) / denominator


def _kalinikos_frequency_hz(
    k: float,
    geometry: str,
    parameters: Mapping[str, Any],
) -> float | None:
    """Backward-compatible BV/DE dispatch, re-expressed as the two special
    cases (phi=0, phi=pi/2) of :func:`_kalinikos_frequency_hz_general_phi` so
    there is a single implementation of the underlying physics to maintain."""
    if geometry not in {"backward_volume", "damon_eshbach"} or not _finite(k) or k < 0.0:
        return None
    sin_squared_phi = 0.0 if geometry == "backward_volume" else 1.0
    return _kalinikos_frequency_hz_general_phi(k, sin_squared_phi, parameters)


def _new_check(status: str, **values: Any) -> dict[str, Any]:
    return {"status": status, **values}


def _read_captured_member_bytes(
    bundle_reader: ArtifactBundleReader,
    logical: str,
    *,
    json_limit: bool = False,
    maximum_bytes: int | None = None,
) -> bytes:
    """Read one logical member through the shared captured-byte cache."""
    if json_limit:
        maximum_bytes = (
            artifact_generation.DEFAULT_MAX_JSON_BYTES
            if maximum_bytes is None
            else min(maximum_bytes, artifact_generation.DEFAULT_MAX_JSON_BYTES)
        )
    capture = bundle_reader.generation
    if capture is not None:
        member = capture.members.get(logical)
        if member is not None:
            declared_length = member.byte_length
            maximum_bytes = (
                declared_length
                if maximum_bytes is None
                else min(maximum_bytes, declared_length)
            )
    return bundle_reader.read_bytes(logical, maximum_bytes=maximum_bytes)


def _artifact_map(
    case_dir: Path,
    *,
    bundle_reader: ArtifactBundleReader | None = None,
    generation_capture_error: BaseException | None = None,
) -> tuple[dict[Path, dict[str, Any]], list[str]]:
    artifacts: dict[Path, dict[str, Any]] = {}
    reasons: list[str] = []
    for relative in _REQUIRED_ARTIFACTS:
        if relative in _PRIMARY_GENERATION_ARTIFACTS:
            if generation_capture_error is not None:
                continue
            if bundle_reader is not None:
                logical = relative.as_posix()
                try:
                    payload = _read_captured_member_bytes(
                        bundle_reader,
                        logical,
                        json_limit=relative in _PRIMARY_GENERATION_JSON_ARTIFACTS,
                        maximum_bytes=(
                            MAX_PRIMARY_DISPERSION_CSV_BYTES
                            if relative == Path("eigen/dispersion.csv")
                            else None
                        ),
                    )
                    record = bundle_reader.record_for(logical)
                except (OSError, ValueError) as error:
                    reasons.append(
                        f"required artifact could not be read from the captured generation: "
                        f"{logical}: {error}"
                    )
                    continue
                if not payload:
                    reasons.append(f"required artifact is empty: {logical}")
                    continue
                digest = record.get("sha256")
                if isinstance(digest, str) and digest.startswith("sha256:"):
                    digest = digest[7:]
                if not isinstance(digest, str):
                    reasons.append(f"required artifact has no captured SHA256: {logical}")
                    continue
                artifacts[relative] = {"sha256": digest, "size": len(payload)}
                continue
        path = _safe_relative_path(case_dir, relative.as_posix(), f"required artifact {relative.as_posix()}", reasons)
        if path is None:
            continue
        if path.stat().st_size <= 0:
            reasons.append(f"required artifact is empty: {relative.as_posix()}")
            continue
        artifacts[relative] = {"sha256": _sha256(path), "size": path.stat().st_size}
    return artifacts, reasons


def _read_captured_json(
    bundle_reader: ArtifactBundleReader,
    relative: Path,
    reasons: list[str],
) -> dict[str, Any] | None:
    logical = relative.as_posix()
    try:
        value = bundle_reader.read_json(
            logical,
            maximum_bytes=artifact_generation.DEFAULT_MAX_JSON_BYTES,
        )
    except (OSError, ValueError) as error:
        reasons.append(f"cannot read captured primary JSON {logical}: {error}")
        return None
    if not isinstance(value, dict):
        reasons.append(f"captured primary JSON root must be an object: {logical}")
        return None
    return value


def _tracking_input_hashes(case_dir, artifacts, mode_ids, *, bundle_reader=None):
    """Capture every candidate before long-running scientific checks.

    None is an unavailable snapshot, never permission to accept later bytes.
    The disk replay still performs the field/phase and path certificates.
    """
    hashes = {path.as_posix(): "sha256:" + record["sha256"]
              for path, record in artifacts.items()
              if path.as_posix() in {"metadata.json", "eigen/spectrum.v2.json", "eigen/branches.v2.json"}}
    for sample, raw in sorted(mode_ids):
        for relative in (f"eigen/modes/sample_{sample:04d}/mode_{raw:04d}.json",
                         f"eigen/mode_fields/sample_{sample:04d}/mode_{raw:04d}/vector.bin"):
            try:
                if bundle_reader is not None:
                    bundle_reader.read_bytes(
                        relative,
                        maximum_bytes=(
                            artifact_generation.DEFAULT_MAX_JSON_BYTES
                            if relative.endswith(".json") else None
                        ),
                    )
                    digest = bundle_reader.record_for(relative)["sha256"]
                    hashes[relative] = digest if digest.startswith("sha256:") else "sha256:" + digest
                else:
                    path = _safe_relative_path(case_dir, relative, "tracking snapshot", [])
                    hashes[relative] = "sha256:" + _sha256(path) if path is not None else None
            except (OSError, ValueError):
                hashes[relative] = None
    return hashes


def _sample_frequency(sample: Mapping[str, Any], raw_mode_index: int | None = None) -> float | None:
    modes = sample.get("modes")
    if not isinstance(modes, list):
        return None
    candidates = modes
    if raw_mode_index is not None:
        candidates = [mode for mode in modes if isinstance(mode, Mapping) and mode.get("raw_mode_index", mode.get("index")) == raw_mode_index]
    values = []
    for mode in candidates:
        if not isinstance(mode, Mapping):
            continue
        frequency = mode.get("frequency_real_hz", mode.get("frequency_hz"))
        if _finite_positive(frequency):
            values.append(float(frequency))
    return min(values) if values else None


def _phase_residual(mode: Mapping[str, Any]) -> object:
    for key in (
        "phase_constraint_residual",
        "phase_boundary_residual",
        "phase_residual",
    ):
        if key in mode:
            return mode[key]
    phase = mode.get("phase_constraint")
    if isinstance(phase, Mapping):
        for key in ("residual", "residual_abs", "max_residual"):
            if key in phase:
                return phase[key]
    return None


def _validate_modal_quality(mode: Mapping[str, Any], label: str, reasons: list[str]) -> bool:
    """Validate native per-mode diagnostics without defaulting absent values."""

    frequency = mode.get("frequency_real_hz", mode.get("frequency_hz"))
    imaginary = mode.get("frequency_imag_hz")
    valid = True
    if not _finite_positive(frequency):
        reasons.append(f"{label} has a missing or non-positive real frequency")
        return False
    if not _finite(imaginary):
        reasons.append(f"{label} is missing native frequency_imag_hz")
        valid = False
    else:
        ratio = abs(float(imaginary)) / max(abs(float(frequency)), 1.0)
        if ratio >= MAX_IMAGINARY_TO_REAL_RATIO:
            reasons.append(f"{label} has |Im(f)|/max(|Re(f)|,1Hz)={ratio:.6g} >= {MAX_IMAGINARY_TO_REAL_RATIO:.6g}")
            valid = False
    residual = mode.get("residual_relative_l2")
    if not _finite(residual):
        reasons.append(f"{label} is missing native residual_relative_l2")
        valid = False
    elif float(residual) < 0.0 or float(residual) >= MAX_EIGEN_RESIDUAL:
        reasons.append(f"{label} residual_relative_l2={float(residual)!r} is outside the <{MAX_EIGEN_RESIDUAL:.6g} gate")
        valid = False
    tangent = mode.get("tangent_leakage_max_abs")
    if not _finite(tangent):
        reasons.append(f"{label} is missing native tangent_leakage_max_abs")
        valid = False
    elif float(tangent) < 0.0 or float(tangent) >= MAX_TANGENT_LEAKAGE:
        reasons.append(f"{label} tangent_leakage_max_abs={float(tangent)!r} is outside the <{MAX_TANGENT_LEAKAGE:.6g} gate")
        valid = False
    phase = _phase_residual(mode)
    if _finite(phase) and (float(phase) < 0.0 or float(phase) >= MAX_PHASE_RESIDUAL):
        reasons.append(f"{label} phase constraint residual={float(phase)!r} is outside the <{MAX_PHASE_RESIDUAL:.6g} gate")
        valid = False
    try:
        validate_mode_diagnostics_fields(dict(mode), label, float(frequency))
    except (SystemExit, ValueError, TypeError) as error:
        reasons.append(f"{label} fails native modal diagnostics validation: {error}")
        valid = False
    return valid


def _modal_frequency_matches_spectrum(mode, sample, label, reasons):
    matches = [item for item in sample.get("modes", []) if isinstance(item, Mapping)
               and item.get("raw_mode_index") == mode.get("raw_mode_index")]
    if len(matches) != 1:
        reasons.append(f"{label} has no unique spectrum mode")
        return False
    valid = True
    for key in ("frequency_real_hz", "frequency_imag_hz"):
        actual, expected = mode.get(key), matches[0].get(key)
        if not _finite(actual) or not _finite(expected) or abs(actual - expected) > 1e-9 * max(1.0, abs(expected)):
            reasons.append(f"{label} {key} differs from the numeric spectrum")
            valid = False
    return valid


def _validate_primary_equilibrium(
    case_dir: Path,
    case: str,
    manifest: Mapping[str, Any],
    metadata: Mapping[str, Any],
    sample_map: Mapping[int, Mapping[str, Any]],
    branches: Sequence[Mapping[str, Any]],
    diagnostics: Mapping[str, Any],
    reasons: list[str],
    *,
    bundle_reader: ArtifactBundleReader | None = None,
) -> dict[str, Any]:
    """Bind each selected primary mode to its accepted, content-bound state."""

    local_reasons: list[str] = []
    selections: dict[int, set[int]] = {}
    for branch in branches:
        points = branch.get("points")
        if not isinstance(points, list):
            local_reasons.append("selected branch has no point list")
            continue
        for point in points:
            if not isinstance(point, Mapping):
                local_reasons.append("selected branch contains a non-object point")
                continue
            sample_index = point.get("sample_index")
            raw_mode_index = point.get("raw_mode_index")
            if (
                type(sample_index) is not int
                or sample_index < 0
                or type(raw_mode_index) is not int
                or raw_mode_index < 0
            ):
                local_reasons.append("selected branch has an invalid sample/raw mode identity")
                continue
            if raw_mode_index in selections.setdefault(sample_index, set()):
                local_reasons.append(
                    f"sample {sample_index} raw mode {raw_mode_index} is selected more than once"
                )
            selections[sample_index].add(raw_mode_index)

    expected_samples = set(sample_map)
    if not expected_samples or set(selections) != expected_samples:
        local_reasons.append("selected primary branches do not cover every spectrum sample")
    if not any(selections.values()):
        local_reasons.append("no primary mode was selected for equilibrium binding")

    try:
        from verify_fem_frequency_domain_eigen_artifacts import (
            _declared_r4_sidecar_paths,
            serde_json_compact_bytes,
        )
        from fem_linearization_identity_replay import (
            replay_identity_preimage,
            strict_json_object as strict_identity_json,
        )
        from fem_equilibrium_identity_replay import replay_equilibrium_identity_preimages
        from fem_producer_provenance_replay import (
            ProducerProvenanceReplayError,
            _m0_content_digest,
            _validate_material_preimages_from_exact_bytes,
        )
        from comsol_equilibrium_artifacts import (
            read_sample_equilibrium,
            sample_state_paths,
        )
    except (ImportError, ModuleNotFoundError) as error:
        local_reasons.append(f"primary equilibrium validators are unavailable: {error}")
        reasons.extend(f"primary equilibrium: {item}" for item in local_reasons)
        return _new_check("fail", sample_count=0, selected_mode_count=0, validated_mode_count=0)

    manifest_artifacts = manifest.get("artifacts")
    if not isinstance(manifest_artifacts, dict):
        local_reasons.append("manifest.artifacts is missing")
        manifest_artifacts = {}
    sidecar_root = (
        bundle_reader.generation.member_root
        if bundle_reader is not None and bundle_reader.generation is not None
        else case_dir
    )
    try:
        identity_paths = _declared_r4_sidecar_paths(
            sidecar_root,
            manifest_artifacts,
            "linearization_identity_v2_paths",
            "linearization_identity.v2.json",
        )
        identity_preimage_paths = _declared_r4_sidecar_paths(
            sidecar_root,
            manifest_artifacts,
            "linearization_identity_preimage_v1_paths",
            "linearization_identity_preimage.v1.json",
        )
    except (SystemExit, OSError, ValueError, TypeError) as error:
        local_reasons.append(f"linearization identity manifest binding is invalid: {error}")
        identity_paths = None
        identity_preimage_paths = None
    if identity_paths is None or identity_preimage_paths is None:
        local_reasons.append(
            "primary material-plan binding requires declared linearization identity and exact-preimage sidecars"
        )
        identity_paths = identity_paths or {}
        identity_preimage_paths = identity_preimage_paths or {}
    if set(identity_paths) != expected_samples or set(identity_preimage_paths) != expected_samples:
        local_reasons.append(
            "linearization identity/preimage sidecars must cover every primary spectrum sample"
        )
    identity_hashes = manifest_artifacts.get("linearization_identity_sha256_by_sample")
    if not isinstance(identity_hashes, Mapping):
        local_reasons.append("manifest identity content hashes by sample are missing")
        identity_hashes = {}

    execution_plan = metadata.get("execution_plan")
    plan = execution_plan.get("backend_plan") if isinstance(execution_plan, Mapping) else None
    if not isinstance(plan, Mapping):
        local_reasons.append("primary execution plan is missing its backend plan")
        plan = {}
    mesh = plan.get("mesh")
    plan_material = plan.get("material")
    if not isinstance(mesh, Mapping) or not isinstance(plan_material, Mapping):
        local_reasons.append("primary execution plan is missing its mesh or material")
        mesh = {}
        plan_material = {}

    per_sample_diagnostics: dict[int, Mapping[str, Any]] = {}
    raw_sample_diagnostics = diagnostics.get("sample_solver_diagnostics")
    if raw_sample_diagnostics is not None:
        if not isinstance(raw_sample_diagnostics, list):
            local_reasons.append("solver sample diagnostics are not an array")
        else:
            for entry in raw_sample_diagnostics:
                if not isinstance(entry, Mapping):
                    local_reasons.append("solver sample diagnostics contain a non-object entry")
                    continue
                index = entry.get("sample_index")
                sample_diagnostics = entry.get("diagnostics")
                if type(index) is not int or index < 0 or not isinstance(sample_diagnostics, Mapping):
                    local_reasons.append("solver sample diagnostics lack a valid sample/object binding")
                    continue
                if index in per_sample_diagnostics:
                    local_reasons.append(f"solver sample diagnostics duplicate sample {index}")
                    continue
                per_sample_diagnostics[index] = sample_diagnostics

    root_handoff = diagnostics.get("relax_to_eigen_handoff")
    root_handoff_digest = diagnostics.get("relax_to_eigen_handoff_sha256")
    root_handoff_topology = diagnostics.get("relax_to_eigen_source_mesh_topology_sha256")
    handoff_declared = (
        root_handoff is not None
        or root_handoff_digest is not None
        or any(
            isinstance(value, Mapping)
            and (
                value.get("relax_to_eigen_handoff") is not None
                or value.get("relax_to_eigen_handoff_sha256") is not None
            )
            for value in per_sample_diagnostics.values()
        )
    )

    validated_modes = 0
    validated_samples = 0
    source_stage_bindings: set[str] = set()
    observed_state_schemas: set[tuple[str, str]] = set()
    v1_handoff_samples: set[int] = set()
    for sample_index in sorted(expected_samples & set(selections)):
        expected_mode_indices = selections[sample_index]
        sample = sample_map.get(sample_index)
        if not isinstance(sample, Mapping):
            local_reasons.append(f"sample {sample_index} is absent from the numeric spectrum")
            continue
        loaded_modes: dict[int, Mapping[str, Any]] = {}
        for raw_mode_index in sorted(expected_mode_indices):
            relative_mode_path = (
                f"eigen/modes/sample_{sample_index:04d}/mode_{raw_mode_index:04d}.json"
            )
            mode_path = (
                bundle_reader.logical_path(relative_mode_path)
                if bundle_reader is not None
                else _safe_relative_path(
                    case_dir,
                    relative_mode_path,
                    f"primary mode metadata sample {sample_index} raw mode {raw_mode_index}",
                    local_reasons,
                )
            )
            if mode_path is None:
                continue
            try:
                mode_bytes = (
                    _read_captured_member_bytes(
                        bundle_reader,
                        relative_mode_path,
                        json_limit=True,
                    )
                    if bundle_reader is not None
                    else mode_path.read_bytes()
                )
                mode = json.loads(mode_bytes)
            except (OSError, UnicodeError, ValueError, TypeError) as error:
                local_reasons.append(
                    f"primary mode metadata sample {sample_index} raw mode {raw_mode_index} is invalid: {error}"
                )
                continue
            if not isinstance(mode, Mapping):
                local_reasons.append(
                    f"primary mode metadata sample {sample_index} raw mode {raw_mode_index} is not an object"
                )
                continue
            if type(mode.get("sample_index")) is not int or mode.get("sample_index") != sample_index or type(mode.get("raw_mode_index")) is not int or mode.get("raw_mode_index") != raw_mode_index:
                local_reasons.append(
                    f"primary mode metadata sample {sample_index} raw mode {raw_mode_index} has a mismatched identity"
                )
                continue
            mode_vector = mode.get("k_vector")
            spectrum_vector = sample.get("k_vector")
            if (
                not isinstance(mode_vector, list)
                or not isinstance(spectrum_vector, list)
                or len(mode_vector) != 3
                or len(spectrum_vector) != 3
                or any(not _finite(value) for value in mode_vector)
                or any(not _finite(value) for value in spectrum_vector)
                or any(float(left) != float(right) for left, right in zip(mode_vector, spectrum_vector))
            ):
                local_reasons.append(
                    f"primary mode metadata sample {sample_index} raw mode {raw_mode_index} k-vector differs from the spectrum"
                )
            _modal_frequency_matches_spectrum(
                mode,
                sample,
                f"primary equilibrium sample {sample_index} raw mode {raw_mode_index}",
                local_reasons,
            )
            loaded_modes[raw_mode_index] = mode

        if not loaded_modes:
            continue
        try:
            state_paths = sample_state_paths(manifest, sample_index)
            if len(state_paths) != 2:
                raise ValueError("equilibrium reader did not resolve one equilibrium/state pair")
            first_mode = loaded_modes[min(loaded_modes)]
            state_binding = read_sample_equilibrium(
                case_dir,
                manifest,
                metadata,
                first_mode,
                sample_index,
                bundle_reader=bundle_reader,
            )
            state_hashes = state_binding.get("file_hashes")
            if not isinstance(state_hashes, list) or len(state_hashes) != 2:
                raise ValueError("equilibrium reader did not return both content hashes")
            state_objects: list[Mapping[str, Any]] = []
            for position, relative in enumerate(state_paths):
                state_path = (
                    bundle_reader.logical_path(relative)
                    if bundle_reader is not None
                    else _safe_relative_path(
                        case_dir,
                        relative,
                        f"primary equilibrium state sample {sample_index}",
                        local_reasons,
                    )
                )
                if state_path is None:
                    raise ValueError("equilibrium state path is missing or unsafe")
                state_bytes = (
                    _read_captured_member_bytes(
                        bundle_reader,
                        relative,
                        json_limit=True,
                    )
                    if bundle_reader is not None
                    else state_path.read_bytes()
                )
                actual_hash = "sha256:" + hashlib.sha256(state_bytes).hexdigest()
                if (
                    not isinstance(state_hashes[position], Mapping)
                    or state_hashes[position].get("path") != relative
                    or state_hashes[position].get("sha256") != actual_hash
                ):
                    raise ValueError("equilibrium state changed after accepted-state validation")
                state_value = json.loads(state_bytes)
                if not isinstance(state_value, Mapping):
                    raise ValueError("equilibrium state artifact is not an object")
                state_objects.append(state_value)
            equilibrium, linearization_state = state_objects
        except (OSError, ValueError, TypeError, KeyError, SystemExit, ProducerProvenanceReplayError) as error:
            local_reasons.append(
                f"primary equilibrium sample {sample_index} accepted state failed validation: {error}"
            )
            continue

        equilibrium_relative, state_relative = state_paths
        identity_record = identity_paths.get(sample_index)
        preimage_record = identity_preimage_paths.get(sample_index)
        if identity_record is None or preimage_record is None:
            local_reasons.append(f"sample {sample_index} is missing its declared identity pair")
            continue
        identity_relative, identity_path = identity_record
        preimage_relative, preimage_path = preimage_record
        try:
            identity_bytes = (
                _read_captured_member_bytes(
                    bundle_reader,
                    identity_relative,
                    json_limit=True,
                )
                if bundle_reader is not None
                else identity_path.read_bytes()
            )
            preimage_bytes = (
                _read_captured_member_bytes(
                    bundle_reader,
                    preimage_relative,
                    json_limit=True,
                )
                if bundle_reader is not None
                else preimage_path.read_bytes()
            )
            identity_digest = replay_identity_preimage(identity_bytes, preimage_bytes)
            identity = strict_identity_json(identity_bytes, "primary linearization identity")
            replay_equilibrium_identity_preimages(identity_bytes)
        except (OSError, ValueError, TypeError, SystemExit) as error:
            local_reasons.append(f"sample {sample_index} identity replay failed: {error}")
            continue
        if identity.get("sample_index") != sample_index:
            local_reasons.append(f"sample {sample_index} identity sidecar names another sample")
        if identity_hashes.get(str(sample_index)) != identity_digest:
            local_reasons.append(f"sample {sample_index} identity digest differs from manifest")
        if identity.get("equilibrium_artifact_path") != equilibrium_relative:
            local_reasons.append(f"sample {sample_index} identity points to another equilibrium artifact")
        if identity.get("linearization_state_path") != state_relative:
            local_reasons.append(f"sample {sample_index} identity points to another linearization state")
        if identity.get("equilibrium_artifact_schema") != equilibrium.get("schema_version"):
            local_reasons.append(f"sample {sample_index} equilibrium schema differs from identity")
        if identity.get("linearization_state_schema") != linearization_state.get("schema_version"):
            local_reasons.append(f"sample {sample_index} linearization schema differs from identity")
        if identity.get("equilibrium_artifact_sha256") != equilibrium.get("content_sha256"):
            local_reasons.append(f"sample {sample_index} equilibrium content hash differs from identity")
        if identity.get("linearization_state_sha256") != linearization_state.get("content_sha256"):
            local_reasons.append(f"sample {sample_index} state content hash differs from identity")
        if identity.get("node_count") != len(mesh.get("nodes", [])):
            local_reasons.append(f"sample {sample_index} identity node_count differs from current mesh")
        if identity.get("modal_mesh_topology_fingerprint_v3") != first_mode.get("source_mesh_topology_sha256"):
            local_reasons.append(f"sample {sample_index} modal mesh fingerprint differs from current mesh")
        try:
            if identity.get("equilibrium_content_sha256") != _m0_content_digest(equilibrium.get("m0")):
                local_reasons.append(f"sample {sample_index} equilibrium magnetization digest differs from identity")
        except (TypeError, ValueError, OverflowError, ProducerProvenanceReplayError) as error:
            local_reasons.append(f"sample {sample_index} equilibrium magnetization digest is invalid: {error}")
        source_run_id = identity.get("source_run_id")
        source_stage_id = identity.get("source_stage_id")
        source_stage_kind = identity.get("source_stage_kind")
        if identity.get("handoff_schema_version") not in {
            "AcceptedFemRelaxStageHandoff.v2",
            "AcceptedFemRelaxStageHandoff.v3",
        }:
            local_reasons.append(f"sample {sample_index} has an unsupported source handoff schema")
        if not all(isinstance(value, str) and value.strip() for value in (
            source_run_id, source_stage_id, source_stage_kind
        )):
            local_reasons.append(f"sample {sample_index} source run/stage identity is incomplete")
        elif equilibrium.get("producer_run_id") != source_run_id:
            local_reasons.append(
                f"sample {sample_index} equilibrium producer run differs from accepted source owner"
            )
        if (
            "producer_run_id" in linearization_state
            and linearization_state.get("producer_run_id") != source_run_id
        ):
            local_reasons.append(
                f"sample {sample_index} linearization producer run differs from accepted source owner"
            )
        declared_stage_ids = [
            payload.get(key)
            for payload in (equilibrium, linearization_state)
            for key in ("producer_stage_id", "source_stage_id")
            if key in payload
        ]
        if any(value != source_stage_id for value in declared_stage_ids):
            local_reasons.append(
                f"sample {sample_index} declared producer stage differs from accepted source owner"
            )
        source_stage_bindings.add(
            "producer_stage_bound"
            if declared_stage_ids
            else "stage_id_content_bound_but_not_published_by_equilibrium_state"
        )

        consumer_canonical = plan_material.get("uniaxial_anisotropy") is not None
        expected_kind = (
            "canonical_equilibrium_material.v2"
            if consumer_canonical
            else "raw_material.v1"
        )
        if identity.get("material_identity_kind") != expected_kind:
            local_reasons.append(f"sample {sample_index} material identity family differs from current plan")
        if identity.get("material_provenance_scope") != "materialization_plan":
            local_reasons.append(f"sample {sample_index} material provenance is not plan-scoped")
        if identity.get("equilibrium_material_signature") != identity.get("material_signature") and consumer_canonical:
            local_reasons.append(f"sample {sample_index} canonical physical material signatures differ")
        if identity.get("material_signature") != equilibrium.get("material_signature"):
            local_reasons.append(f"sample {sample_index} equilibrium material signature differs from identity")
        if linearization_state.get("material_signature") != identity.get("material_signature"):
            local_reasons.append(f"sample {sample_index} state material signature differs from identity")
        if consumer_canonical:
            for payload in (equilibrium, linearization_state):
                if payload.get("material_provenance_signature") != identity.get("material_provenance_signature"):
                    local_reasons.append(f"sample {sample_index} accepted state raw material provenance differs from its consumer identity")
        elif (
            identity.get("material_provenance_signature") != identity.get("material_signature")
            or identity.get("producer_material_provenance_signature")
            != identity.get("material_provenance_signature")
        ):
            local_reasons.append(f"sample {sample_index} legacy material signature is not the raw material digest")
        try:
            producer_material = strict_identity_json(
                identity["producer_material_provenance_preimage_json"].encode("utf-8"),
                "producer material identity preimage",
            )
            _validate_material_preimages_from_exact_bytes(
                identity_bytes,
                producer_material,
                consumer_plan_material=plan_material,
            )
        except (KeyError, ValueError, TypeError, SystemExit, ProducerProvenanceReplayError) as error:
            local_reasons.append(f"sample {sample_index} material preimage does not bind to current plan: {error}")

        observed_state_schemas.add(
            (str(equilibrium.get("schema_version")), str(linearization_state.get("schema_version")))
        )

        for raw_mode_index, mode in loaded_modes.items():
            if mode.get("equilibrium_artifact_sha256") != state_binding.get("equilibrium_sha256"):
                local_reasons.append(
                    f"sample {sample_index} raw mode {raw_mode_index} is not bound to the accepted equilibrium"
                )
                continue
            if mode.get("linearization_state_sha256") != state_binding.get("linearization_sha256"):
                local_reasons.append(
                    f"sample {sample_index} raw mode {raw_mode_index} is not bound to the accepted linearization"
                )
                continue
            if mode.get("source_mesh_topology_sha256") != identity.get("modal_mesh_topology_fingerprint_v3"):
                local_reasons.append(
                    f"sample {sample_index} raw mode {raw_mode_index} is not bound to the identity mesh"
                )
                continue

            sample_diagnostics = per_sample_diagnostics.get(sample_index, {})
            handoff = sample_diagnostics.get("relax_to_eigen_handoff", root_handoff)
            sample_handoff_digest = sample_diagnostics.get("relax_to_eigen_handoff_sha256")
            declared_mode_handoff = mode.get("relax_to_eigen_handoff_sha256")
            if not isinstance(handoff, Mapping):
                if declared_mode_handoff is not None or sample_handoff_digest is not None or root_handoff_digest is not None:
                    local_reasons.append(
                        f"sample {sample_index} declares a relaxation handoff digest without its content object"
                    )
                elif handoff_declared:
                    local_reasons.append(f"sample {sample_index} is missing its accepted relaxation handoff object")
                continue
            handoff_preimage = dict(handoff)
            handoff_digest = handoff_preimage.pop("content_sha256", None)
            if handoff.get("schema_version") != "AcceptedFemEigenEquilibriumHandoff.v1":
                local_reasons.append(f"sample {sample_index} has an unsupported equilibrium handoff schema")
                continue
            recomputed_handoff_digest = "sha256:" + hashlib.sha256(
                serde_json_compact_bytes(handoff_preimage)
            ).hexdigest()
            if handoff_digest != recomputed_handoff_digest:
                local_reasons.append(f"sample {sample_index} equilibrium handoff content hash is invalid")
                continue
            for name in (
                "stage_fem_mesh_generation_id",
                "source_mesh_topology_sha256",
                "equilibrium_artifact_sha256",
                "linearization_state_sha256",
            ):
                value = handoff.get(name)
                if not isinstance(value, str) or not value.strip():
                    local_reasons.append(f"sample {sample_index} equilibrium handoff is missing {name}")
            if identity.get("source_mesh_topology_sha256") != handoff.get("source_mesh_topology_sha256"):
                local_reasons.append(f"sample {sample_index} identity source topology differs from accepted handoff")
            mode_mesh_identity = mode.get("source_mesh_identity")
            mode_generation_id = (
                mode_mesh_identity.get("mesh_generation_id")
                if isinstance(mode_mesh_identity, Mapping)
                else None
            )
            if mode_generation_id != handoff.get("stage_fem_mesh_generation_id"):
                local_reasons.append(f"sample {sample_index} handoff mesh generation differs from mode metadata")
            if handoff.get("equilibrium_artifact_sha256") != state_binding.get("equilibrium_sha256"):
                local_reasons.append(f"sample {sample_index} equilibrium handoff points to another equilibrium")
            if handoff.get("linearization_state_sha256") != state_binding.get("linearization_sha256"):
                local_reasons.append(f"sample {sample_index} equilibrium handoff points to another linearization")
            if declared_mode_handoff != handoff_digest:
                local_reasons.append(f"sample {sample_index} raw mode handoff hash differs from diagnostics")
            if sample_handoff_digest is not None and sample_handoff_digest != handoff_digest:
                local_reasons.append(f"sample {sample_index} solver handoff hash differs from its content")
            if root_handoff_digest is not None and root_handoff_digest != handoff_digest:
                local_reasons.append(f"sample {sample_index} root solver handoff hash differs from its content")
            if (
                mode.get("relax_to_eigen_source_mesh_topology_sha256")
                != handoff.get("source_mesh_topology_sha256")
            ):
                local_reasons.append(f"sample {sample_index} handoff source topology differs from mode metadata")
            if root_handoff_topology is not None and root_handoff_topology != handoff.get("source_mesh_topology_sha256"):
                local_reasons.append(f"sample {sample_index} root handoff source topology differs from content")
            v1_handoff_samples.add(sample_index)
            validated_modes += 1
        if not handoff_declared:
            validated_modes += len(loaded_modes)
        validated_samples += 1

    if v1_handoff_samples and v1_handoff_samples != expected_samples:
        local_reasons.append("content-bound equilibrium handoffs do not cover every primary sample")
    if local_reasons:
        reasons.extend(f"primary equilibrium: {item}" for item in local_reasons)
    return _new_check(
        "pass" if not local_reasons else "fail",
        sample_count=validated_samples,
        expected_sample_count=len(expected_samples),
        selected_mode_count=sum(len(values) for values in selections.values()),
        validated_mode_count=validated_modes,
        state_schema_pairs=[list(value) for value in sorted(observed_state_schemas)],
        source_stage_binding=(
            "validated" if source_stage_bindings == {"producer_stage_bound"}
            else "content_bound_but_not_published_by_equilibrium_state"
            if source_stage_bindings
            else "unavailable"
        ),
        handoff_v1_sample_count=len(v1_handoff_samples),
        material_plan_binding="replayed_exact_identity_preimages",
    )

def _validate_exported_mode_fields(
    case_dir: Path,
    case: str,
    branches: Sequence[Mapping[str, Any]],
    sample_map: Mapping[int, Mapping[str, Any]],
    reasons: list[str],
    *,
    bundle_reader: ArtifactBundleReader | None = None,
) -> dict[str, Any]:
    """Inspect every branch-selected magnetic field, independently of solver claims."""
    from comsol_modal_field_certificate import validate_modal_field_certificate

    required_sample_indices = {0} if case == "c0" else set(range(EXPECTED_PATH_SAMPLE_COUNT))
    expected_modes_per_sample = 1 if case == "c0" else EXPECTED_TARGET_BANDS
    expected_count = len(required_sample_indices) * expected_modes_per_sample
    raw_modes_by_sample = {index: [] for index in sorted(required_sample_indices)}
    selections = []
    for branch in branches:
        points = branch.get("points", [])
        if not isinstance(points, list):
            continue
        for point in points:
            if not isinstance(point, Mapping):
                continue
            sample = point.get("sample_index")
            raw = point.get("raw_mode_index")
            if (
                not isinstance(sample, int)
                or isinstance(sample, bool)
                or sample not in required_sample_indices
                or not isinstance(raw, int)
                or isinstance(raw, bool)
                or raw < 0
            ):
                continue
            selections.append((sample, raw))
            raw_modes_by_sample[sample].append(raw)

    selected_pairs = set(selections)
    observed_samples = {sample for sample, _raw in selected_pairs}
    missing_sample_indices = sorted(required_sample_indices - observed_samples)
    sample_mode_counts = {
        str(index): len(raw_modes_by_sample[index])
        for index in sorted(required_sample_indices)
    }
    sample_modes_are_complete = all(
        len(raw_modes_by_sample[index]) == expected_modes_per_sample
        and len(set(raw_modes_by_sample[index])) == expected_modes_per_sample
        for index in required_sample_indices
    )
    selection_complete = (
        len(branches) == expected_modes_per_sample
        and not missing_sample_indices
        and sample_modes_are_complete
        and len(selections) == expected_count
        and len(selected_pairs) == expected_count
    )
    selection_coverage: dict[str, Any] = {
        "expected_branch_count": expected_modes_per_sample,
        "selected_branch_count": len(branches),
        "required_sample_indices": sorted(required_sample_indices),
        "expected_sample_count": len(required_sample_indices),
        "observed_sample_indices": sorted(observed_samples),
        "observed_sample_count": len(observed_samples),
        "missing_sample_indices": missing_sample_indices,
        "expected_modes_per_sample": expected_modes_per_sample,
        "selected_raw_mode_count_by_sample": sample_mode_counts,
        "expected_mode_count": expected_count,
        "selected_mode_count": len(selections),
        "unique_selected_mode_count": len(selected_pairs),
        "duplicate_selected_mode_count": len(selections) - len(selected_pairs),
        "selection_complete": selection_complete,
        "certificate_mode_count": 0,
        "validated_mode_count": 0,
        "certificate_selection_matches": False,
        "complete": False,
    }
    if not selection_complete:
        detail = []
        if len(branches) != expected_modes_per_sample:
            detail.append(
                f"selected {len(branches)} branches, expected {expected_modes_per_sample}"
            )
        if missing_sample_indices:
            detail.append(f"missing samples {missing_sample_indices}")
        incomplete_samples = [
            index
            for index in sorted(required_sample_indices)
            if len(raw_modes_by_sample[index]) != expected_modes_per_sample
            or len(set(raw_modes_by_sample[index])) != expected_modes_per_sample
        ]
        if incomplete_samples:
            detail.append(f"incomplete per-sample branch selections {incomplete_samples}")
        if len(selected_pairs) != expected_count:
            detail.append(f"found {len(selected_pairs)} unique pairs, expected {expected_count}")
        message = (
            f"modal field phase requires {expected_count} distinct branch-selected fields "
            f"across {len(required_sample_indices)} samples"
        )
        if detail:
            message += ": " + "; ".join(detail)
        reasons.append(message)
        return _new_check(
            "fail",
            qualification="NOT VERIFIED",
            expected_mode_count=expected_count,
            mode_count=0,
            validated_mode_count=0,
            modes=[],
            file_hashes=[],
            selection_coverage=selection_coverage,
            reasons=[message],
        )

    certificate = validate_modal_field_certificate(
        case_dir, mode_selections=sorted(selected_pairs), phase_tolerance=MAX_PHASE_RESIDUAL,
        bundle_reader=bundle_reader,
        final_fence=bundle_reader is None,
    )
    certificate["expected_mode_count"] = expected_count
    certificate_modes = certificate.get("modes")
    certified_pairs: set[tuple[int, int]] = set()
    if isinstance(certificate_modes, list):
        for mode in certificate_modes:
            if not isinstance(mode, Mapping):
                continue
            sample = mode.get("sample_index")
            raw = mode.get("raw_mode_index")
            if (
                isinstance(sample, int)
                and not isinstance(sample, bool)
                and isinstance(raw, int)
                and not isinstance(raw, bool)
                and raw >= 0
            ):
                certified_pairs.add((sample, raw))
    certificate_mode_count = certificate.get("mode_count")
    validated_mode_count = certificate.get("validated_mode_count")
    certificate_selection_matches = (
        isinstance(certificate_modes, list)
        and len(certificate_modes) == expected_count
        and certified_pairs == selected_pairs
        and isinstance(certificate_mode_count, int)
        and not isinstance(certificate_mode_count, bool)
        and certificate_mode_count == expected_count
    )
    selection_coverage.update({
        "certificate_mode_count": (
            certificate_mode_count
            if isinstance(certificate_mode_count, int) and not isinstance(certificate_mode_count, bool)
            else 0
        ),
        "validated_mode_count": (
            validated_mode_count
            if isinstance(validated_mode_count, int) and not isinstance(validated_mode_count, bool)
            else 0
        ),
        "certificate_unique_pair_count": len(certified_pairs),
        "certificate_selection_matches": certificate_selection_matches,
    })
    certificate["selection_coverage"] = selection_coverage
    if not certificate_selection_matches:
        message = (
            "modal field phase certificate does not contain exactly one result "
            "for every selected sample/raw-mode pair"
        )
        reasons.append(message)
        certificate_reasons = certificate.get("reasons")
        if isinstance(certificate_reasons, list):
            certificate_reasons.append(message)
        certificate["status"] = "fail"
        certificate["qualification"] = "NOT VERIFIED"
    if certificate.get("status") != "pass":
        reasons.extend(f"modal field phase: {reason}" for reason in certificate.get("reasons", []))
        reasons.append("modal field phase certificate did not pass")
    from comsol_mesh_identity import mesh_topology_fingerprint_v3
    mesh_signature = None
    try:
        if bundle_reader is not None:
            metadata_bytes = bundle_reader.read_bytes(
                "metadata.json",
                maximum_bytes=artifact_generation.DEFAULT_MAX_JSON_BYTES,
            )
        else:
            metadata_path = _safe_relative_path(case_dir, "metadata.json", "modal field mesh metadata", reasons)
            if metadata_path is None:
                raise ValueError("unsafe or missing mesh metadata")
            metadata_bytes = metadata_path.read_bytes()
        certified_hashes = {item["path"]: item["sha256"] for item in certificate.get("file_hashes", [])}
        if "sha256:" + hashlib.sha256(metadata_bytes).hexdigest() != certified_hashes.get("metadata.json"):
            raise ValueError("metadata changed after field certification")
        field_metadata = json.loads(metadata_bytes)
        mesh = field_metadata["execution_plan"]["backend_plan"]["mesh"]
        mesh_signature = mesh_topology_fingerprint_v3(mesh)
    except (OSError, ValueError, TypeError, KeyError, SystemExit) as error:
        reasons.append(f"modal field mesh identity could not be verified: {error}")
        certificate["status"] = "fail"
        certificate["qualification"] = "NOT VERIFIED"
    for mode in certificate.get("modes", []):
        if mesh_signature is None or mode.get("source_mesh_topology_sha256") != mesh_signature:
            reasons.append("modal field topology differs from the numeric mesh")
            certificate["status"] = "fail"
            certificate["qualification"] = "NOT VERIFIED"
        index = mode.get("sample_index")
        if not _modal_frequency_matches_spectrum(mode, sample_map.get(index, {}), f"modal field sample {index}", reasons):
            certificate["status"] = "fail"
            certificate["qualification"] = "NOT VERIFIED"
        actual = mode.get("k_vector_rad_per_m")
        expected = sample_map.get(index, {}).get("k_vector")
        if not isinstance(actual, list) or not isinstance(expected, list) or len(actual) != 3 or len(expected) != 3 or any(
            not _finite(a) or not _finite(b) or abs(float(a) - float(b)) > 1e-8 * max(1.0, abs(float(b)))
            for a, b in zip(actual, expected)
        ):
            reasons.append(f"modal field sample {index} wavevector differs from the numeric spectrum")
            certificate["status"] = "fail"
            certificate["qualification"] = "NOT VERIFIED"
    selection_coverage["complete"] = (
        selection_complete
        and certificate_selection_matches
        and certificate.get("mode_count") == expected_count
        and certificate.get("validated_mode_count") == expected_count
        and certificate.get("status") == "pass"
    )
    if not selection_coverage["complete"]:
        certificate["status"] = "fail"
        certificate["qualification"] = "NOT VERIFIED"
    return certificate


def _c0_demag_disabled_contract(
    metadata: Mapping[str, Any],
    manifest: Mapping[str, Any],
    evidence: Mapping[str, Any] | None,
) -> tuple[bool, list[str]]:
    """Validate the published C0 contract before skipping dynamic-potential replay."""
    reasons: list[str] = []
    plan = _nested(metadata, "execution_plan", "backend_plan")
    if not isinstance(plan, Mapping):
        reasons.append("metadata.execution_plan.backend_plan is missing or malformed")
        plan = {}
    operator = plan.get("operator")
    if not isinstance(operator, Mapping) or operator.get("kind") != "full_2x2" or operator.get("include_demag") is not False:
        reasons.append("C0 backend_plan.operator does not prove full_2x2 with include_demag=false")
    if plan.get("enable_demag") is not False:
        reasons.append("C0 backend_plan.enable_demag does not prove dynamic demagnetization is disabled")
    spin_wave_bc = plan.get("spin_wave_bc")
    if not isinstance(spin_wave_bc, Mapping) or spin_wave_bc.get("kind") not in ("periodic", "periodic_bc"):
        reasons.append("C0 backend_plan.spin_wave_bc does not prove the periodic no-demag contract")
    if plan.get("demag_realization") is not None:
        reasons.append("C0 backend_plan declares a demagnetization realization")
    guide = _nested(metadata, "problem_meta", "runtime_metadata", "comsol_nonzero_k_dispersion")
    if not isinstance(guide, Mapping) or _nested(guide, "eigensolve", "magnetostatic_bc") != "open":
        reasons.append("C0 metadata does not declare the open, no-dynamic-demag magnetostatic boundary contract")

    manifest_validation = manifest.get("validation")
    if isinstance(manifest_validation, Mapping) and manifest_validation.get("dynamic_demag_operator_source") is not None:
        reasons.append("C0 frequency-domain manifest declares a dynamic-demagnetization source")
    numeric_run = evidence.get("numeric_run") if isinstance(evidence, Mapping) else None
    if not isinstance(numeric_run, Mapping):
        reasons.append("C0 scientific evidence does not expose numeric_run provenance for applicability")
    elif numeric_run.get("dynamic_demag_operator_source") is not None:
        reasons.append("C0 scientific evidence declares a dynamic-demagnetization source")
    return not reasons, reasons


def _validate_exported_mode_potentials(
    case_dir: Path,
    case: str,
    branches: Sequence[Mapping[str, Any]],
    sample_map: Mapping[int, Mapping[str, Any]],
    *,
    metadata: Mapping[str, Any] | None = None,
    manifest: Mapping[str, Any] | None = None,
    evidence: Mapping[str, Any] | None = None,
    bundle_reader: ArtifactBundleReader | None = None,
) -> dict[str, Any]:
    """Replay full physical phi for the exact branch-selected modes.

    The scalar seam check is kept separate from the magnetic `vector.bin`
    certificate. A seam pass alone cannot verify the Poisson equation or its
    gauge policy, so missing independently replayable gauge evidence remains
    NOT VERIFIED and cannot close the scientific gate.
    """
    if case == "c0":
        demag_disabled, applicability_reasons = _c0_demag_disabled_contract(
            metadata or {}, manifest or {}, evidence,
        )
        if demag_disabled:
            return _new_check(
                "not_applicable",
                applicability_status="validated_demag_disabled",
                phase_status="not_applicable",
                gauge_status="not_applicable",
                reason=(
                    "C0's validated full_2x2 backend contract disables dynamic demagnetization; "
                    "it does not solve a dynamic scalar potential"
                ),
            )
    else:
        applicability_reasons = []

    from comsol_modal_field_certificate import validate_modal_potential_phase_certificate

    required_sample_indices = {0} if case == "c0" else set(range(EXPECTED_PATH_SAMPLE_COUNT))
    expected_modes_per_sample = 1 if case == "c0" else EXPECTED_TARGET_BANDS
    expected_count = len(required_sample_indices) * expected_modes_per_sample
    selections: list[tuple[int, int]] = []
    raw_modes_by_sample = {index: [] for index in sorted(required_sample_indices)}
    for branch in branches:
        points = branch.get("points", [])
        if not isinstance(points, list):
            continue
        for point in points:
            if not isinstance(point, Mapping):
                continue
            sample = point.get("sample_index")
            raw = point.get("raw_mode_index")
            if (
                isinstance(sample, int)
                and not isinstance(sample, bool)
                and sample in required_sample_indices
                and isinstance(raw, int)
                and not isinstance(raw, bool)
                and raw >= 0
            ):
                selections.append((sample, raw))
                raw_modes_by_sample[sample].append(raw)
    selected_pairs = set(selections)
    selection_complete = (
        len(branches) == expected_modes_per_sample
        and len(selections) == expected_count
        and len(selected_pairs) == expected_count
        and all(
            len(raw_modes_by_sample[index]) == expected_modes_per_sample
            and len(set(raw_modes_by_sample[index])) == expected_modes_per_sample
            for index in required_sample_indices
        )
    )
    if not selection_complete:
        message = (
            "full-potential phase replay requires exactly one selected raw mode "
            "per branch and required sample"
        )
        return _new_check(
            "not_verified",
            qualification="NOT VERIFIED",
            phase_status="not_verified",
            gauge_status="not_verified",
            expected_mode_count=expected_count,
            selected_mode_count=len(selections),
            unique_selected_mode_count=len(selected_pairs),
            selection_complete=False,
            modes=[],
            file_hashes=[],
            reasons=[message],
        )

    certificate = validate_modal_potential_phase_certificate(
        case_dir,
        mode_selections=sorted(selected_pairs),
        phase_tolerance=MAX_PHASE_RESIDUAL,
        bundle_reader=bundle_reader,
        final_fence=bundle_reader is None,
    )
    if case == "c0":
        certificate["applicability_status"] = "not_verified"
        certificate.setdefault("reasons", []).insert(
            0,
            "C0 demagnetization-disabled applicability was not established: "
            + "; ".join(applicability_reasons),
        )
    certificate["expected_mode_count"] = expected_count
    certificate["selection_coverage"] = {
        "expected_mode_count": expected_count,
        "selected_mode_count": len(selections),
        "unique_selected_mode_count": len(selected_pairs),
        "selection_complete": selection_complete,
    }
    reported_modes = certificate.get("modes")
    reported_pairs: set[tuple[int, int]] = set()
    if isinstance(reported_modes, list):
        for mode in reported_modes:
            if not isinstance(mode, Mapping):
                continue
            sample = mode.get("sample_index")
            raw = mode.get("raw_mode_index")
            if (
                isinstance(sample, int)
                and not isinstance(sample, bool)
                and isinstance(raw, int)
                and not isinstance(raw, bool)
                and raw >= 0
            ):
                reported_pairs.add((sample, raw))
    if (
        not isinstance(reported_modes, list)
        or len(reported_modes) != expected_count
        or reported_pairs != selected_pairs
        or certificate.get("mode_count") != expected_count
    ):
        certificate.setdefault("reasons", []).append(
            "full-potential certificate does not contain exactly one result for every selected sample/raw-mode pair"
        )
        certificate["status"] = "fail"
        certificate["phase_status"] = "fail"

    identity_reasons: list[str] = []
    mesh_identity_reasons: list[str] = []
    mesh_signature = None
    try:
        from comsol_mesh_identity import mesh_topology_fingerprint_v3

        if bundle_reader is not None:
            metadata_bytes = bundle_reader.read_bytes(
                "metadata.json",
                maximum_bytes=artifact_generation.DEFAULT_MAX_JSON_BYTES,
            )
        else:
            metadata_path = _safe_relative_path(
                case_dir, "metadata.json", "full-potential mesh metadata", mesh_identity_reasons
            )
            if metadata_path is None:
                raise ValueError("unsafe or missing mesh metadata")
            metadata_bytes = metadata_path.read_bytes()
        certified_hashes = {
            item.get("path"): item.get("sha256")
            for item in certificate.get("file_hashes", [])
            if isinstance(item, Mapping)
        }
        metadata_digest = "sha256:" + hashlib.sha256(metadata_bytes).hexdigest()
        if metadata_digest != certified_hashes.get("metadata.json"):
            raise ValueError("metadata changed after potential phase certification")
        mesh_metadata = json.loads(metadata_bytes)
        mesh = mesh_metadata["execution_plan"]["backend_plan"]["mesh"]
        mesh_signature = mesh_topology_fingerprint_v3(mesh)
    except (OSError, ValueError, TypeError, KeyError, SystemExit) as error:
        mesh_identity_reasons.append(f"full-potential mesh identity could not be verified: {error}")

    mesh_identity_matches = (
        mesh_signature is not None
        and isinstance(reported_modes, list)
        and len(reported_modes) == expected_count
    )
    for mode in reported_modes if isinstance(reported_modes, list) else []:
        if not isinstance(mode, Mapping):
            continue
        index = mode.get("sample_index")
        if mesh_signature is None or mode.get("source_mesh_topology_sha256") != mesh_signature:
            mesh_identity_reasons.append(
                f"full potential sample {index} topology differs from the numeric mesh"
            )
            mesh_identity_matches = False
        if not _modal_frequency_matches_spectrum(
            mode,
            sample_map.get(index, {}),
            f"full potential sample {index}",
            identity_reasons,
        ):
            continue
        actual = mode.get("k_vector_rad_per_m")
        expected = sample_map.get(index, {}).get("k_vector")
        if (
            not isinstance(actual, list)
            or not isinstance(expected, list)
            or len(actual) != 3
            or len(expected) != 3
            or any(
                not _finite(a)
                or not _finite(b)
                or abs(float(a) - float(b)) > 1e-8 * max(1.0, abs(float(b)))
                for a, b in zip(actual, expected)
            )
        ):
            identity_reasons.append(
                f"full potential sample {index} wavevector differs from the numeric spectrum"
            )
    identity_reasons.extend(mesh_identity_reasons)
    if identity_reasons:
        certificate.setdefault("reasons", []).extend(identity_reasons)
        certificate["status"] = "fail"
        certificate["phase_status"] = "fail"
    certificate["mesh_identity_status"] = (
        "pass" if mesh_identity_matches and not mesh_identity_reasons else "fail"
    )
    return certificate


def _validate_spectrum(
    spectrum: Mapping[str, Any],
    case: str,
    expected_path: Mapping[int, tuple[float, float, float]],
    reasons: list[str],
) -> tuple[
    dict[int, dict[str, Any]],
    dict[tuple[int, int], float],
    dict[tuple[int, int], float],
]:
    samples = spectrum.get("samples")
    sample_map: dict[int, dict[str, Any]] = {}
    mode_map: dict[tuple[int, int], float] = {}
    quality_admitted: dict[tuple[int, int], float] = {}
    if not isinstance(samples, list):
        reasons.append("spectrum.samples is missing or is not an array")
        return sample_map, mode_map, quality_admitted
    expected_count = 1 if case == "c0" else EXPECTED_PATH_SAMPLE_COUNT
    if len(samples) != expected_count:
        reasons.append(f"{case} requires {expected_count} spectrum samples, found {len(samples)}")
    declared_count = spectrum.get("sample_count")
    if declared_count != len(samples):
        reasons.append("spectrum.sample_count does not match the serialized sample array")
    for sample in samples:
        if not isinstance(sample, Mapping):
            reasons.append("spectrum contains a non-object sample")
            continue
        index = sample.get("sample_index")
        if not isinstance(index, int) or isinstance(index, bool):
            reasons.append("spectrum sample has no integer sample_index")
            continue
        if index in sample_map:
            reasons.append(f"spectrum contains duplicate sample_index {index}")
            continue
        sample_map[index] = dict(sample)
        vector = sample.get("k_vector")
        if not isinstance(vector, list) or len(vector) != 3 or not all(_finite(item) for item in vector):
            reasons.append(f"spectrum sample {index} has a missing or non-finite k_vector")
        elif case in PATH_CASES and index in expected_path:
            expected = expected_path[index]
            if any(abs(float(actual) - wanted) > 1.0e-8 * max(1.0, abs(wanted)) for actual, wanted in zip(vector, expected)):
                reasons.append(f"spectrum sample {index} k_vector does not match the canonical 61-point k-path")
        modes = sample.get("modes")
        if not isinstance(modes, list) or not modes:
            reasons.append(f"spectrum sample {index} has no modes")
            continue
        for mode in modes:
            if not isinstance(mode, Mapping):
                reasons.append(f"spectrum sample {index} contains a non-object mode")
                continue
            raw = mode.get("raw_mode_index", mode.get("index"))
            if not isinstance(raw, int) or isinstance(raw, bool) or raw < 0:
                reasons.append(f"spectrum sample {index} contains a mode without a valid raw_mode_index")
                continue
            frequency = mode.get("frequency_real_hz", mode.get("frequency_hz"))
            imag = mode.get("frequency_imag_hz")
            if not _finite(frequency) or not _finite(imag):
                reasons.append(f"spectrum sample {index} mode {raw} has a missing or non-finite frequency")
                continue
            key = (index, raw)
            if key in mode_map:
                reasons.append(f"spectrum contains duplicate raw_mode_index {raw} at sample {index}")
                continue
            quality_ok = _validate_modal_quality(mode, f"spectrum sample {index} mode {raw}", reasons)
            mode_map[key] = float(frequency)
            if quality_ok and _finite_positive(frequency):
                quality_admitted[key] = float(frequency)
    expected_indices = {0} if case == "c0" else set(range(EXPECTED_PATH_SAMPLE_COUNT))
    if set(sample_map) != expected_indices:
        reasons.append(f"spectrum sample indices are {sorted(sample_map)}, expected {sorted(expected_indices)}")
    return sample_map, mode_map, quality_admitted


def _validate_branch_tracking_evidence(
    branches: Mapping[str, Any],
    selected: Sequence[Mapping[str, Any]],
    sample_order: Sequence[int],
    reasons: list[str],
) -> dict[str, Any]:
    """Require recorded consistent-mass continuity; this does not replay mode fields."""
    start = len(reasons)
    try:
        validate_tracking_edge_provenance(dict(branches), list(sample_order))
    except SystemExit as error:
        reasons.append(f"tracking provenance is invalid: {error}")
        return _new_check("fail", field_metric_replay="NOT VERIFIED")
    if branches.get("tracking_policy_availability") != "complete":
        reasons.append("scientific tracked branches require complete tracking provenance")
        return _new_check("missing", field_metric_replay="NOT VERIFIED")
    positions = {sample: index for index, sample in enumerate(sample_order)}
    edge_count = 0
    for branch in selected:
        for point in branch.get("points", []):
            edge = point.get("tracking_edge")
            label = f"branch {branch.get('branch_id')} sample {point.get('sample_index')}"
            if not isinstance(edge, Mapping):
                reasons.append(f"{label} has no tracking edge evidence")
                continue
            position = positions.get(point.get("sample_index"))
            if position == 0:
                continue  # The shared validator already requires a genuine initial seed.
            if position is None or edge.get("previous_sample_index") != sample_order[position - 1]:
                reasons.append(f"{label} tracking does not connect adjacent path samples")
            if edge.get("score_source") not in {
                "modal_overlap_weighted_score", "modal_subspace_transport_score",
            } or edge.get("metric") != "consistent_p1_tet4_cartesian_nodal_envelope":
                reasons.append(f"{label} requires consistent-mass overlap or subspace evidence")
            if edge.get("skipped_sample_count") != 0:
                reasons.append(f"{label} scientific tracking cannot contain a sample gap")
            edge_count += 1
    if not selected:
        reasons.append("scientific tracking has no selected complete branches")
    return _new_check("pass" if len(reasons) == start else "fail",
                      recorded_edge_count=edge_count, field_metric_replay="NOT VERIFIED")


def _validate_branches(
    branches: Mapping[str, Any],
    case: str,
    mode_map: Mapping[tuple[int, int], float],
    reasons: list[str],
    *,
    quality_mode_map: Mapping[tuple[int, int], float] | None = None,
) -> tuple[list[dict[str, Any]], dict[str, Any]]:
    values = branches.get("branches")
    if not isinstance(values, list):
        reasons.append("branches.branches is missing or is not an array")
        return [], _new_check("fail", branch_count=0, target_band_count=0)
    initial_reason_count = len(reasons)
    parsed: list[dict[str, Any]] = []
    seen_branch_ids: set[int] = set()
    for branch in values:
        if not isinstance(branch, Mapping):
            reasons.append("branches contains a non-object branch")
            continue
        branch_id = branch.get("branch_id")
        points = branch.get("points")
        if not isinstance(branch_id, int) or isinstance(branch_id, bool) or not isinstance(points, list):
            reasons.append("branch is missing an integer branch_id or points array")
            continue
        if branch_id < 0 or branch_id in seen_branch_ids:
            reasons.append(f"branch_id {branch_id} must be nonnegative and unique")
            continue
        seen_branch_ids.add(branch_id)
        parsed.append(dict(branch))
    parsed.sort(key=lambda item: int(item["branch_id"]))
    expected_indices = {0} if case == "c0" else set(range(EXPECTED_PATH_SAMPLE_COUNT))
    target = 1 if case == "c0" else EXPECTED_TARGET_BANDS
    complete: list[dict[str, Any]] = []
    seen_mode_bindings: set[tuple[int, int]] = set()
    branch_for_initial_mode: dict[tuple[int, int], dict[str, Any]] = {}
    for branch in parsed:
        branch_id = int(branch["branch_id"])
        point_map: dict[int, Mapping[str, Any]] = {}
        for point in branch["points"]:
            if not isinstance(point, Mapping):
                reasons.append(f"branch {branch_id} contains a non-object point")
                continue
            index = point.get("sample_index")
            if not isinstance(index, int) or isinstance(index, bool):
                reasons.append(f"branch {branch_id} contains a point without integer sample_index")
                continue
            if index in point_map:
                reasons.append(f"branch {branch_id} contains duplicate sample_index {index}")
                continue
            point_map[index] = point
            frequency = point.get("frequency_real_hz", point.get("frequency_hz"))
            imag = point.get("frequency_imag_hz")
            if not _finite_positive(frequency) or not _finite(imag):
                reasons.append(f"branch {branch_id} sample {index} has a missing, non-finite, or non-positive frequency")
            raw = point.get("raw_mode_index")
            if not isinstance(raw, int) or isinstance(raw, bool) or raw < 0:
                reasons.append(f"branch {branch_id} sample {index} has no valid raw_mode_index")
                continue
            binding = (index, raw)
            if binding in seen_mode_bindings:
                reasons.append(f"raw mode {raw} at sample {index} is assigned to multiple tracked branches")
            else:
                branch_for_initial_mode.setdefault(binding, branch)
            seen_mode_bindings.add(binding)
            if binding not in mode_map:
                reasons.append(f"branch {branch_id} sample {index} references unknown spectrum raw mode {raw}")
            elif _finite(frequency) and _relative_error(float(frequency), mode_map[binding]) > 1.0e-9:
                reasons.append(f"branch {branch_id} sample {index} disagrees with spectrum for raw mode {raw}")
        if set(point_map) == expected_indices:
            complete.append(branch)
    if len(complete) < target:
        reasons.append(f"only {len(complete)} complete tracked branches are available; {target} are required")
    quality_modes = quality_mode_map if isinstance(quality_mode_map, Mapping) else {}
    complete_branch_ids = {int(branch["branch_id"]) for branch in complete}
    seed_modes = sorted(
        (
            (frequency, raw)
            for (sample_index, raw), frequency in quality_modes.items()
            if sample_index == 0 and _finite_positive(frequency)
        ),
        key=lambda item: (item[0], item[1]),
    )
    if len(seed_modes) < target:
        reasons.append(
            f"only {len(seed_modes)} quality-admitted positive seed modes are available; {target} are required"
        )
    selected: list[dict[str, Any]] = []
    for _frequency, raw in seed_modes[:target]:
        binding = (0, raw)
        branch = branch_for_initial_mode.get(binding)
        if branch is None:
            reasons.append(f"lowest-frequency seed mode raw {raw} has no tracked branch")
        elif int(branch["branch_id"]) not in complete_branch_ids:
            reasons.append(
                f"lowest-frequency seed mode raw {raw} has no complete tracked branch; higher modes cannot replace it"
            )
        else:
            selected.append(branch)

    # Branch IDs are bookkeeping, not a physical mode rank.  Select the seed
    # set by the lowest quality-admitted positive frequencies, with raw index
    # used only as a deterministic tie-breaker.  At every sample, retain those
    # branch identities and compare their frequency multiset (including
    # degeneracy multiplicity) with the lowest target frequencies.  Equal
    # frequencies at a cutoff may be represented by any of the tied raw IDs.
    lowest_frequency_multiset_check = "pass"
    if len(selected) != target:
        lowest_frequency_multiset_check = "fail"
    selected_raw_ids_unique = True
    for sample_index in sorted(expected_indices):
        eligible = sorted(
            (
                (frequency, raw)
                for (index, raw), frequency in quality_modes.items()
                if index == sample_index and _finite_positive(frequency)
            ),
            key=lambda item: (item[0], item[1]),
        )
        if len(eligible) < target:
            reasons.append(
                f"sample {sample_index} has only {len(eligible)} quality-admitted positive modes; {target} are required"
            )
            lowest_frequency_multiset_check = "fail"
            continue
        selected_frequencies: list[float] = []
        selected_raw_ids: set[int] = set()
        for branch in selected:
            point = next(
                (
                    item for item in branch.get("points", [])
                    if isinstance(item, Mapping) and item.get("sample_index") == sample_index
                ),
                None,
            )
            raw = point.get("raw_mode_index") if isinstance(point, Mapping) else None
            if not isinstance(raw, int) or isinstance(raw, bool):
                reasons.append(
                    f"selected branch {branch.get('branch_id')} has no valid raw mode at sample {sample_index}"
                )
                lowest_frequency_multiset_check = "fail"
                continue
            if raw in selected_raw_ids:
                reasons.append(f"selected branches reuse raw mode {raw} at sample {sample_index}")
                selected_raw_ids_unique = False
                lowest_frequency_multiset_check = "fail"
                continue
            selected_raw_ids.add(raw)
            binding = (sample_index, raw)
            if binding not in quality_modes:
                reasons.append(
                    f"selected branch {branch.get('branch_id')} raw mode {raw} is not quality-admitted at sample {sample_index}"
                )
                lowest_frequency_multiset_check = "fail"
                continue
            frequency = point.get("frequency_real_hz", point.get("frequency_hz"))
            if not _finite_positive(frequency):
                lowest_frequency_multiset_check = "fail"
                continue
            selected_frequencies.append(float(frequency))
        expected_frequencies = sorted(frequency for frequency, _raw in eligible[:target])
        actual_frequencies = sorted(selected_frequencies)
        if len(actual_frequencies) != target or any(
            _relative_error(actual, expected) > 1.0e-9
            for actual, expected in zip(actual_frequencies, expected_frequencies)
        ):
            reasons.append(
                f"selected branches at sample {sample_index} do not match the lowest {target} quality-admitted frequency multiset"
            )
            lowest_frequency_multiset_check = "fail"

    # C0's Kittel and C1's analytic checks consume selected[0], which must
    # remain fundamental.  A1 has no single-branch oracle, so its tracked set
    # may contain internal frequency crossings while preserving the full rank.
    fundamental_branch_check = "not_applicable"
    if selected and case in {"c0", "c1"}:
        fundamental_branch_check = "pass"
        first_branch = selected[0]
        first_points = {
            point.get("sample_index"): point
            for point in first_branch.get("points", [])
            if isinstance(point, Mapping) and isinstance(point.get("sample_index"), int)
        }
        for sample_index in sorted(expected_indices):
            point = first_points.get(sample_index)
            candidates = [
                frequency
                for (index, _raw), frequency in quality_modes.items()
                if index == sample_index and _finite_positive(frequency)
            ]
            observed = point.get("frequency_real_hz", point.get("frequency_hz")) if point else None
            if point is None or not candidates or not _finite_positive(observed):
                reasons.append(
                    f"selected fundamental branch {first_branch.get('branch_id')} cannot be bound to a positive raw mode at sample {sample_index}"
                )
                fundamental_branch_check = "fail"
                continue
            expected = min(candidates)
            if _relative_error(float(observed), expected) > 1.0e-9:
                reasons.append(
                    f"selected branch {first_branch.get('branch_id')} is not the lowest positive branch at sample {sample_index}"
                )
                fundamental_branch_check = "fail"
    tracking_evidence = _validate_branch_tracking_evidence(
        branches, selected, sorted(expected_indices), reasons,
    ) if case in PATH_CASES else _new_check("not_applicable")
    return selected, _new_check(
        "pass"
        if len(selected) == target
        and fundamental_branch_check != "fail"
        and lowest_frequency_multiset_check != "fail"
        and selected_raw_ids_unique
        and len(reasons) == initial_reason_count
        else "fail",
        branch_count=len(parsed),
        complete_branch_count=len(complete),
        target_band_count=target,
        sample_count=(1 if case == "c0" else EXPECTED_PATH_SAMPLE_COUNT),
        selected_branch_ids=[int(branch["branch_id"]) for branch in selected],
        lowest_frequency_multiset_check=lowest_frequency_multiset_check,
        selected_raw_ids_unique=selected_raw_ids_unique,
        fundamental_branch_check=fundamental_branch_check,
        tracking_provenance=tracking_evidence,
    )


def _open_primary_dispersion_csv(
    path: Path,
    bundle_reader: ArtifactBundleReader | None,
):
    if bundle_reader is None:
        return path.open("r", encoding="utf-8-sig", newline="")
    payload = _read_captured_member_bytes(
        bundle_reader,
        "eigen/dispersion.csv",
        maximum_bytes=MAX_PRIMARY_DISPERSION_CSV_BYTES,
    )
    return io.TextIOWrapper(io.BytesIO(payload), encoding="utf-8-sig", newline="")


def _validate_dispersion_csv(
    path: Path,
    case: str,
    expected_path: Mapping[int, tuple[float, float, float]],
    sample_map: Mapping[int, Mapping[str, Any]],
    mode_map: Mapping[tuple[int, int], float],
    selected_branches: Sequence[Mapping[str, Any]],
    reasons: list[str],
    *,
    bundle_reader: ArtifactBundleReader | None = None,
) -> dict[str, Any]:
    """Cross-check native dispersion rows against the modal spectrum."""

    expected_indices = {0} if case == "c0" else set(range(EXPECTED_PATH_SAMPLE_COUNT))
    before = len(reasons)
    rows = 0
    sample_indices: set[int] = set()
    seen_modes: set[tuple[int, int]] = set()
    branch_by_mode: dict[tuple[int, int], int] = {}
    expected_pairs: set[tuple[int, int]] = set()
    for branch in selected_branches:
        branch_id = branch.get("branch_id")
        points = branch.get("points")
        if not isinstance(branch_id, int) or not isinstance(points, list):
            continue
        for point in points:
            if isinstance(point, Mapping) and isinstance(point.get("sample_index"), int) and isinstance(point.get("raw_mode_index"), int):
                key = (int(point["sample_index"]), int(point["raw_mode_index"]))
                expected_pairs.add(key)
                branch_by_mode[key] = int(branch_id)
    observed_pairs: set[tuple[int, int]] = set()
    try:
        with _open_primary_dispersion_csv(path, bundle_reader) as stream:
            reader = csv.DictReader(stream)
            fieldnames = set(reader.fieldnames or ())
            required = {
                "sample_index",
                "branch_id",
                "raw_mode_index",
                "kx_rad_per_m",
                "ky_rad_per_m",
                "kz_rad_per_m",
            }
            frequency_key = (
                "frequency_real_hz"
                if "frequency_real_hz" in fieldnames
                else "frequency_hz"
            )
            missing = sorted(required - fieldnames)
            if frequency_key not in fieldnames:
                missing.append("frequency_real_hz or frequency_hz")
            if missing:
                reasons.append(f"dispersion.csv is missing columns: {', '.join(missing)}")
                return _new_check("fail", rows=0, sample_count=0, tracked_pairs=0)
            for row_number, row in enumerate(reader, start=1):
                rows += 1
                try:
                    sample_index = int(row["sample_index"])
                    raw_mode_index = int(row["raw_mode_index"])
                except (TypeError, ValueError):
                    reasons.append(f"dispersion.csv row {row_number} has invalid sample_index/raw_mode_index")
                    continue
                sample_indices.add(sample_index)
                key = (sample_index, raw_mode_index)
                if key in seen_modes:
                    reasons.append(f"dispersion.csv contains duplicate sample/raw mode {key}")
                    continue
                seen_modes.add(key)
                try:
                    vector = tuple(float(row[name]) for name in ("kx_rad_per_m", "ky_rad_per_m", "kz_rad_per_m"))
                    frequency = float(row[frequency_key])
                except (TypeError, ValueError):
                    reasons.append(f"dispersion.csv row {row_number} has non-numeric k or frequency")
                    continue
                if not all(math.isfinite(value) for value in (*vector, frequency)):
                    reasons.append(f"dispersion.csv row {row_number} has a non-finite k or frequency")
                    continue
                if frequency <= 0.0:
                    reasons.append(f"dispersion.csv row {row_number} has a non-positive frequency")
                sample = sample_map.get(sample_index)
                if sample is None:
                    reasons.append(f"dispersion.csv row {row_number} references unknown sample {sample_index}")
                    continue
                sample_vector = sample.get("k_vector")
                if not isinstance(sample_vector, list) or len(sample_vector) != 3:
                    reasons.append(f"dispersion.csv row {row_number} cannot bind to sample {sample_index} k_vector")
                elif any(abs(actual - float(wanted)) > 1.0e-8 * max(1.0, abs(float(wanted))) for actual, wanted in zip(vector, sample_vector)):
                    reasons.append(f"dispersion.csv row {row_number} k_vector disagrees with spectrum sample {sample_index}")
                if case in PATH_CASES and sample_index in expected_path:
                    expected = expected_path[sample_index]
                    if any(abs(actual - wanted) > 1.0e-8 * max(1.0, abs(wanted)) for actual, wanted in zip(vector, expected)):
                        reasons.append(f"dispersion.csv row {row_number} k_vector disagrees with canonical k-path")
                expected_frequency = mode_map.get(key)
                if expected_frequency is None:
                    reasons.append(f"dispersion.csv row {row_number} references unknown spectrum raw mode {raw_mode_index} at sample {sample_index}")
                elif _relative_error(frequency, expected_frequency) > 1.0e-9:
                    reasons.append(f"dispersion.csv row {row_number} frequency disagrees with spectrum raw mode {raw_mode_index}")
                if "frequency_imag_hz" in fieldnames:
                    try:
                        frequency_imag = float(row["frequency_imag_hz"])
                    except (TypeError, ValueError):
                        frequency_imag = math.nan
                    if not math.isfinite(frequency_imag):
                        reasons.append(f"dispersion.csv row {row_number} has a non-finite frequency_imag_hz")
                raw_branch = row.get("branch_id", "").strip()
                branch_id = None
                if raw_branch:
                    try:
                        branch_id = int(raw_branch)
                    except ValueError:
                        reasons.append(f"dispersion.csv row {row_number} has an invalid branch_id")
                expected_branch = branch_by_mode.get(key)
                if expected_branch is not None:
                    if branch_id != expected_branch:
                        reasons.append(f"dispersion.csv row {row_number} branch_id does not bind tracked raw mode {raw_mode_index} to branch {expected_branch}")
                    else:
                        observed_pairs.add(key)
    except (OSError, UnicodeError, ValueError) as error:
        reasons.append(f"cannot read dispersion.csv: {error}")
    if sample_indices != expected_indices:
        reasons.append(f"dispersion.csv sample indices are {sorted(sample_indices)}, expected {sorted(expected_indices)}")
    missing_pairs = sorted(expected_pairs - observed_pairs)
    if missing_pairs:
        reasons.append(f"dispersion.csv is missing {len(missing_pairs)} tracked sample/raw-mode rows")
    minimum_modes = 1 if case == "c0" else EXPECTED_TARGET_BANDS
    for index in sorted(expected_indices):
        count = sum(1 for sample, _ in seen_modes if sample == index)
        if count < minimum_modes:
            reasons.append(f"dispersion.csv sample {index} has {count} unique modes; {minimum_modes} are required")
    return _new_check(
        "pass" if len(reasons) == before and bool(expected_pairs) else "fail",
        rows=rows,
        sample_count=len(sample_indices),
        unique_mode_count=len(seen_modes),
        tracked_pairs=len(observed_pairs),
        expected_tracked_pairs=len(expected_pairs),
    )


def _validate_primary_analytic_columns(
    path: Path,
    expected_path: Mapping[int, tuple[float, float, float]],
    parameters: Mapping[str, Any],
    reasons: list[str],
    *,
    bundle_reader: ArtifactBundleReader | None = None,
) -> dict[str, Any]:
    """Recompute every exported analytic CSV value from the native k row.

    The analytic columns are postsolve annotations.  They must never be the
    frequency source, but once present they are part of the auditable
    comparison contract and cannot be accepted as merely non-empty strings.
    This check covers every mode row in the primary C1 artifact, while the
    fundamental-branch check below remains the qualification criterion.
    """
    before = len(reasons)
    required = {
        "sample_index",
        "kx_rad_per_m",
        "ky_rad_per_m",
        "kz_rad_per_m",
        "analytic_frequency_hz",
        "relative_error",
        "validation_geometry",
    }
    rows = 0
    with _open_primary_dispersion_csv(path, bundle_reader) as stream:
        reader = csv.DictReader(stream)
        fieldnames = set(reader.fieldnames or ())
        missing = sorted(required - fieldnames)
        frequency_key = (
            "frequency_real_hz" if "frequency_real_hz" in fieldnames else "frequency_hz"
        )
        if frequency_key not in fieldnames:
            missing.append("frequency_real_hz or frequency_hz")
        if missing:
            reasons.append(
                "C1 dispersion.csv is missing postsolve analytic columns: "
                + ", ".join(missing)
            )
            return _new_check("fail", rows=0, expected_rows=None)
        for row_number, row in enumerate(reader, start=1):
            rows += 1
            try:
                sample_index = int(row["sample_index"])
                vector = tuple(
                    float(row[name])
                    for name in ("kx_rad_per_m", "ky_rad_per_m", "kz_rad_per_m")
                )
                observed_frequency = float(row[frequency_key])
                analytic_frequency = float(row["analytic_frequency_hz"])
                row_relative_error = float(row["relative_error"])
            except (TypeError, ValueError, KeyError):
                reasons.append(
                    f"C1 dispersion.csv row {row_number} has invalid postsolve analytic values"
                )
                continue
            if not all(
                math.isfinite(value)
                for value in (*vector, observed_frequency, analytic_frequency, row_relative_error)
            ):
                reasons.append(f"C1 dispersion.csv row {row_number} has non-finite analytic values")
                continue
            canonical_vector = expected_path.get(sample_index)
            if canonical_vector is None:
                reasons.append(
                    f"C1 dispersion.csv row {row_number} references unknown canonical sample {sample_index}"
                )
                continue
            if any(
                abs(actual - wanted) > 1.0e-8 * max(1.0, abs(wanted))
                for actual, wanted in zip(vector, canonical_vector)
            ):
                reasons.append(
                    f"C1 dispersion.csv row {row_number} k-vector disagrees with canonical sample {sample_index}"
                )
            sin_squared_phi = _sin_squared_phi_from_k_vector(canonical_vector)
            expected = (
                _kalinikos_frequency_hz_general_phi(
                    _vector_norm(canonical_vector), sin_squared_phi, parameters
                )
                if sin_squared_phi is not None
                else None
            )
            if not _finite_positive(expected):
                reasons.append(
                    f"C1 dispersion.csv row {row_number} has no finite analytic reference"
                )
                continue
            expected = float(expected)
            if _relative_error(analytic_frequency, expected) > 1.0e-12:
                reasons.append(
                    f"C1 dispersion.csv row {row_number} analytic_frequency_hz does not match the postsolve oracle"
                )
            expected_relative_error = _relative_error(observed_frequency, expected)
            if abs(row_relative_error - expected_relative_error) > 1.0e-12:
                reasons.append(
                    f"C1 dispersion.csv row {row_number} relative_error is not bound to its numeric frequency"
                )
            sin_squared_phi = float(sin_squared_phi)
            expected_geometry = (
                "backward_volume"
                if sin_squared_phi <= 1.0e-12
                else "damon_eshbach"
                if abs(sin_squared_phi - 1.0) <= 1.0e-12
                else "oblique"
            )
            if row.get("validation_geometry", "").strip() != expected_geometry:
                reasons.append(
                    f"C1 dispersion.csv row {row_number} validation_geometry is {row.get('validation_geometry')!r}, expected {expected_geometry!r}"
                )
    return _new_check(
        "pass" if len(reasons) == before and rows > 0 else "fail",
        rows=rows,
        expected_rows=len(expected_path) * EXPECTED_TARGET_BANDS,
        analytic_model="kalinikos_slab_n0",
    )

def _validate_numeric_source(
    manifest: Mapping[str, Any],
    diagnostics: Mapping[str, Any],
    case: str,
    reasons: list[str],
) -> dict[str, Any]:
    before = len(reasons)
    source = _nested(manifest, "validation", "dispersion_frequency_source")
    dynamic_source = _nested(manifest, "validation", "dynamic_demag_operator_source")
    solver_model = diagnostics.get("solver_model")
    native_execution = (
        _is_production_solver_model(solver_model)
        and _gpu_solver_evidence_present(diagnostics)
        and diagnostics.get("production_native_solver_available") is True
        and diagnostics.get("validation_only") is not True
    )
    native_attested = (
        source is None and native_execution
        and _nested(manifest, "resolved_execution", "reference_or_production") == "production"
    )
    if not native_execution:
        reasons.append("native production solver execution is unavailable or validation-only")
    if source == "analytic_reference_model":
        reasons.append("analytic reference is declared as the frequency source; an analytic source cannot qualify a FEM run")
    elif source != NUMERIC_FREQUENCY_SOURCE and not native_attested:
        reasons.append(f"frequency source {source!r} is neither the numeric comparison source nor a native production attestation")
    if not _is_production_solver_model(solver_model):
        reasons.append(f"solver_model {solver_model!r} is not the managed production modal solver")
    if case in {"c1", "a1"} and dynamic_source != "numeric_modal_solver":
        reasons.append("dynamic demagnetization source is not declared as numeric_modal_solver")
    if case == "c0" and dynamic_source is not None:
        reasons.append("C0 dynamic-demagnetization source contradicts the disabled backend contract")
    return _new_check(
        "pass" if len(reasons) == before else "fail",
        frequency_source=source,
        dynamic_demag_operator_source=dynamic_source,
        solver_model=solver_model,
        native_production_attestation=native_execution,
    )


def _validate_kittel(
    case: str,
    selected_branches: Sequence[Mapping[str, Any]],
    parameters: Mapping[str, Any],
    reasons: list[str],
) -> dict[str, Any]:
    if case == "a1":
        return _new_check("not_applicable", reason="the antidot breaks the homogeneous-film Kittel control; c0 and c1 must be supplied")
    if not selected_branches:
        reasons.append(f"{case} Kittel control has no selected numeric branch")
        return _new_check("fail")
    point = next((point for point in selected_branches[0].get("points", []) if isinstance(point, Mapping) and point.get("sample_index") == 0), None)
    observed = point.get("frequency_real_hz", point.get("frequency_hz")) if isinstance(point, Mapping) else None
    expected_key = "no_demag_gamma" if case == "c0" else "with_demag_gamma_hz"
    expected = _nested(parameters, "controls_infinite_film_hz", expected_key) if case == "c0" else _nested(parameters, "controls_finite_dirichlet_box", expected_key)
    if not _finite_positive(observed) or not _finite_positive(expected):
        reasons.append(f"{case} Kittel control lacks finite positive observed/expected frequency")
        return _new_check("fail", observed_frequency_hz=observed, expected_frequency_hz=expected)
    relative_error = _relative_error(float(observed), float(expected))
    if relative_error > KITTEL_RELATIVE_TOLERANCE:
        reasons.append(f"{case} Kittel relative error {relative_error:.6g} exceeds {KITTEL_RELATIVE_TOLERANCE:.6g}")
    return _new_check(
        "pass" if relative_error <= KITTEL_RELATIVE_TOLERANCE else "fail",
        observed_frequency_hz=float(observed),
        expected_frequency_hz=float(expected),
        relative_error=relative_error,
        tolerance=KITTEL_RELATIVE_TOLERANCE,
    )


def _validate_dispersion_analytic_coverage(
    case: str,
    selected_branches: Sequence[Mapping[str, Any]],
    expected_path: Mapping[int, tuple[float, float, float]],
    parameters: Mapping[str, Any],
    reasons: list[str],
) -> dict[str, Any]:
    """Compare EVERY canonical k-path sample's fundamental-branch frequency
    against the Kalinikos-Slavin n=0 analytic oracle at that sample's actual
    (possibly oblique) propagation angle.

    Unlike ``_validate_ks`` (which only checks producer-supplied evidence
    samples and can be satisfied by as few as two, from auxiliary runs), this
    check has no external "evidence" dependency: it is self-contained and runs
    against the PRIMARY qualified run's own dispersion.csv/branches.v2.json
    data for every one of the EXPECTED_PATH_SAMPLE_COUNT (61) samples. A
    solver whose dispersion is wrong or constant on any sample of the tracked
    fundamental branch is caught here, regardless of what (if anything) a
    producer chose to supply as separate KS evidence.

    Only applicable to c1: c0 has a single Gamma sample (already covered by
    the Kittel control) and a1's antidot lattice breaks the homogeneous-slab
    analytic applicability (same restriction as ``_validate_kittel``).
    """
    if case != "c1":
        return _new_check(
            "not_applicable",
            reason="the homogeneous slab KS oracle covers c1's full k-path only; c0 has one sample (Kittel) and a1's antidot breaks homogeneous-slab applicability",
        )
    initial_reason_count = len(reasons)
    if not selected_branches:
        reasons.append("dispersion analytic coverage has no selected fundamental branch")
        return _new_check("fail")
    fundamental = selected_branches[0]
    points = fundamental.get("points")
    point_map: dict[int, Mapping[str, Any]] = {
        point["sample_index"]: point
        for point in (points if isinstance(points, list) else [])
        if isinstance(point, Mapping) and isinstance(point.get("sample_index"), int)
    }
    expected_indices = set(range(EXPECTED_PATH_SAMPLE_COUNT))
    missing_samples = sorted(expected_indices - set(point_map))
    if missing_samples:
        reasons.append(f"dispersion analytic coverage is missing fundamental-branch samples {missing_samples}")
    errors: list[tuple[int, float, float, float]] = []
    for index in sorted(expected_indices & set(point_map)):
        point = point_map[index]
        vector = expected_path.get(index)
        if vector is None:
            reasons.append(f"dispersion analytic coverage sample {index} has no canonical k-vector")
            continue
        observed = point.get("frequency_real_hz", point.get("frequency_hz"))
        if not _finite_positive(observed):
            reasons.append(f"dispersion analytic coverage sample {index} has no finite positive fundamental-branch frequency")
            continue
        sin_squared_phi = _sin_squared_phi_from_k_vector(vector)
        if sin_squared_phi is None:
            reasons.append(f"dispersion analytic coverage sample {index} k-vector is not in-plane")
            continue
        k_actual = _vector_norm(vector)
        expected = _kalinikos_frequency_hz_general_phi(k_actual, sin_squared_phi, parameters)
        if not _finite_positive(expected):
            reasons.append(f"dispersion analytic coverage sample {index} has no finite analytic reference")
            continue
        error = _relative_error(float(observed), float(expected))
        errors.append((index, error, float(observed), float(expected)))
        if error > KS_RELATIVE_TOLERANCE:
            reasons.append(
                f"dispersion analytic coverage sample {index} fundamental-branch frequency "
                f"{float(observed):.6g} Hz deviates from the Kalinikos-Slavin n=0 prediction "
                f"{float(expected):.6g} Hz by {error:.6g}, exceeds {KS_RELATIVE_TOLERANCE:.6g}"
            )
    worst = max(errors, key=lambda item: item[1], default=None)
    complete = not missing_samples and len(errors) == EXPECTED_PATH_SAMPLE_COUNT
    return _new_check(
        "pass" if len(reasons) == initial_reason_count and complete else "fail",
        sample_count=len(errors),
        expected_sample_count=EXPECTED_PATH_SAMPLE_COUNT,
        tolerance=KS_RELATIVE_TOLERANCE,
        max_relative_error=worst[1] if worst else None,
        max_error_sample_index=worst[0] if worst else None,
    )


def _safe_relative_path(case_dir: Path, value: object, label: str, reasons: list[str], *, directory: bool = False) -> Path | None:
    if not isinstance(value, str) or not value or "\\" in value or "\x00" in value:
        reasons.append(f"{label} is not a safe relative path")
        return None
    relative = PurePosixPath(value)
    if relative.is_absolute() or any(part in {"", ".", ".."} for part in relative.parts):
        reasons.append(f"{label} escapes the case output directory")
        return None
    candidate = case_dir.joinpath(*relative.parts)
    for entry in (candidate, *candidate.parents):
        if entry.is_symlink() or (hasattr(entry, "is_junction") and entry.is_junction()):
            reasons.append(f"{label} contains a symlink or junction")
            return None
        if entry == case_dir:
            break
    try:
        resolved_case = case_dir.resolve()
        resolved_candidate = candidate.resolve()
        resolved_candidate.relative_to(resolved_case)
    except (OSError, ValueError):
        reasons.append(f"{label} escapes the case output directory")
        return None
    if candidate.is_symlink() or not (candidate.is_dir() if directory else candidate.is_file()):
        reasons.append(f"{label} is not a directory" if directory else f"{label} is not a regular file")
        return None
    return candidate


def _validate_payload_schemas(bundle: Mapping[str, Any], label: str, reasons: list[str]) -> None:
    for name, expected in (
        ("spectrum", "eigen_spectrum.v2"),
        ("branches", "eigen_branches.v2"),
        ("manifest", "frequency_domain_manifest.v1"),
    ):
        payload = bundle.get(name)
        if not isinstance(payload, Mapping) or payload.get("schema_version") != expected:
            reasons.append(f"{label}.{name} requires schema_version={expected}")


def _load_numeric_bundle(
    case_dir: Path,
    descriptor: object,
    label: str,
    reasons: list[str],
    *,
    require_demag: bool,
) -> dict[str, Any] | None:
    """Load and hash-bind a comparison run referenced by scientific evidence."""

    if not isinstance(descriptor, Mapping):
        reasons.append(f"{label} is missing a numeric run descriptor")
        return None
    root = descriptor.get("root")
    artifacts = descriptor.get("artifacts")
    if not isinstance(root, str) or not root or not isinstance(artifacts, Mapping):
        reasons.append(f"{label} must contain root and artifacts")
        return None
    bundle_root = _safe_relative_path(case_dir, root, f"{label}.root", reasons, directory=True)
    if bundle_root is None:
        return None
    resolved_bundle_root = bundle_root.resolve()
    default_paths = {
        "metadata": "metadata.json",
        "spectrum": "eigen/spectrum.v2.json",
        "branches": "eigen/branches.v2.json",
        "manifest": "frequency_domain/manifest.v1.json",
        "diagnostics": "eigen/diagnostics/solver.v1.json",
    }
    loaded: dict[str, Any] = {}
    metadata_file: Path | None = None
    metadata_hash: str | None = None
    for logical, default_relative in default_paths.items():
        spec = artifacts.get(logical)
        if not isinstance(spec, Mapping):
            reasons.append(f"{label} is missing artifact binding {logical}")
            continue
        relative = spec.get("path", f"{root.rstrip('/')}/{default_relative}")
        path = _safe_relative_path(case_dir, relative, f"{label}.{logical}", reasons)
        expected_hash = spec.get("sha256")
        if path is None:
            continue
        try:
            path.resolve().relative_to(resolved_bundle_root)
        except (OSError, ValueError):
            reasons.append(f"{label}.{logical} is outside the declared numeric run root")
            continue
        try:
            bound_bytes = path.read_bytes()
        except OSError as error:
            reasons.append(f"{label}.{logical} cannot be read: {error}")
            continue
        if not isinstance(expected_hash, str) or expected_hash != hashlib.sha256(bound_bytes).hexdigest():
            reasons.append(f"{label}.{logical} SHA256 does not match the referenced artifact")
            continue
        try:
            value = json.loads(bound_bytes.decode("utf-8"))
        except (UnicodeError, ValueError) as error:
            reasons.append(f"{label}.{logical} is not valid UTF-8 JSON bound by its SHA256: {error}")
            continue
        if not isinstance(value, dict):
            reasons.append(f"{label}.{logical} JSON root must be an object")
            continue
        loaded[logical] = value
        if logical == "metadata":
            metadata_file, metadata_hash = path, expected_hash
    if set(loaded) != set(default_paths):
        return None
    _validate_payload_schemas(loaded, label, reasons)
    manifest = loaded["manifest"]
    for key, expected in (("analysis_family", "magnetic_frequency_domain"), ("study_product", "modal_eigen")):
        if manifest.get(key) != expected:
            reasons.append(f"{label} manifest {key} must be {expected}")
    diagnostics = loaded["diagnostics"]
    source = _nested(manifest, "validation", "dispersion_frequency_source")
    dynamic_source = _nested(manifest, "validation", "dynamic_demag_operator_source")
    if source != NUMERIC_FREQUENCY_SOURCE:
        native_attested = (
            source is None
            and isinstance(diagnostics, Mapping)
            and _is_production_solver_model(diagnostics.get("solver_model"))
            and diagnostics.get("production_native_solver_available") is True
            and _nested(manifest, "resolved_execution", "reference_or_production") == "production"
        )
        if not native_attested:
            reasons.append(f"{label} frequency source {source!r} is not the numeric FEM source")
    if not isinstance(diagnostics, Mapping) or not _is_production_solver_model(diagnostics.get("solver_model")):
        reasons.append(f"{label} does not identify the managed production modal solver")
    if not isinstance(diagnostics, Mapping) or diagnostics.get("production_native_solver_available") is not True:
        reasons.append(f"{label} lacks the native production solver attestation")
    if isinstance(diagnostics, Mapping) and diagnostics.get("validation_only") is True:
        reasons.append(f"{label} is marked validation_only and cannot supply numeric evidence")
    if isinstance(diagnostics, Mapping) and not _gpu_solver_evidence_present(diagnostics):
        reasons.append(f"{label} lacks GPU device residency or reports CPU fallback")
    if _nested(manifest, "resolved_execution", "reference_or_production") != "production":
        reasons.append(f"{label} is not bound to a production numeric execution")
    if not isinstance(diagnostics, Mapping) or diagnostics.get("schema_version") != "frequency_domain_modal_solver_diagnostics.v1":
        reasons.append(f"{label} lacks the native modal solver diagnostics schema")
    if (
        not isinstance(diagnostics, Mapping)
        or diagnostics.get("complete") is not True
        or diagnostics.get("status") not in {"ready", "ok"}
    ):
        reasons.append(f"{label} native modal solver diagnostics are not complete and ready")
    if require_demag and dynamic_source != "numeric_modal_solver":
        reasons.append(f"{label} does not identify numeric_modal_solver as dynamic-demag source")
    metadata = loaded.get("metadata")
    if not isinstance(metadata, Mapping):
        reasons.append(f"{label} has no native metadata.json object")
    elif _metadata_backend_plan(metadata) is None:
        reasons.append(f"{label} has no metadata.execution_plan.backend_plan")
    loaded["_quality_admitted_mode_map"] = _validate_bundle_modal_payload(loaded, label, reasons)
    _validate_bundle_branches(loaded, label, reasons)
    loaded["_metadata_file"] = str(metadata_file)
    loaded["_metadata_hash"] = metadata_hash
    return loaded


def _validate_bundle_modal_payload(
    bundle: Mapping[str, Any],
    label: str,
    reasons: list[str],
) -> dict[tuple[int, int], float]:
    """Check every numeric comparison mode before it can feed an oracle."""

    spectrum = bundle.get("spectrum")
    diagnostics = bundle.get("diagnostics")
    if not isinstance(spectrum, Mapping) or not isinstance(diagnostics, Mapping):
        return {}
    samples = spectrum.get("samples")
    if not isinstance(samples, list) or not samples:
        reasons.append(f"{label} spectrum has no samples array")
        return {}
    mode_count = 0
    seen: set[tuple[int, int]] = set()
    quality_admitted: dict[tuple[int, int], float] = {}
    sample_ids: set[int] = set()
    for sample in samples:
        if not isinstance(sample, Mapping) or type(sample.get("sample_index")) is not int or sample.get("sample_index", -1) < 0:
            reasons.append(f"{label} spectrum has an invalid sample")
            continue
        sample_index = int(sample["sample_index"])
        if sample_index in sample_ids:
            reasons.append(f"{label} spectrum contains duplicate sample_index {sample_index}")
        sample_ids.add(sample_index)
        vector = sample.get("k_vector")
        if not isinstance(vector, list) or len(vector) != 3 or not all(_finite(value) for value in vector):
            reasons.append(f"{label} spectrum sample {sample_index} has an invalid k_vector")
        modes = sample.get("modes")
        if not isinstance(modes, list) or not modes:
            reasons.append(f"{label} spectrum sample {sample_index} has no modes array")
            continue
        for mode in modes:
            if not isinstance(mode, Mapping) or type(mode.get("raw_mode_index")) is not int or mode.get("raw_mode_index", -1) < 0:
                reasons.append(f"{label} spectrum sample {sample_index} has an invalid raw mode")
                continue
            raw_mode_index = int(mode["raw_mode_index"])
            key = (sample_index, raw_mode_index)
            if key in seen:
                reasons.append(f"{label} spectrum contains duplicate raw mode {key}")
                unique = False
            else:
                unique = True
            seen.add(key)
            mode_count += 1
            quality_ok = _validate_modal_quality(
                mode, f"{label} spectrum sample {sample_index} mode {raw_mode_index}", reasons,
            )
            frequency = mode.get("frequency_real_hz", mode.get("frequency_hz"))
            if unique and quality_ok and _finite_positive(frequency):
                quality_admitted[key] = float(frequency)
    for source_name, source in (("spectrum", spectrum), ("solver diagnostics", diagnostics)):
        for key, expected in (("sample_count", len(samples)), ("mode_count", mode_count)):
            if type(source.get(key)) is not int or source[key] != expected:
                reasons.append(f"{label} {source_name} {key} does not match spectrum contents")
    return quality_admitted


def _validate_bundle_branches(bundle, label, reasons):
    """Cross-check every published branch point, not only oracle selections."""
    branches = bundle.get("branches", {}).get("branches")
    samples = bundle.get("spectrum", {}).get("samples")
    if not isinstance(branches, list) or not branches or not isinstance(samples, list):
        reasons.append(f"{label} requires nonempty branches and spectrum samples")
        return
    modes = {(sample.get("sample_index"), mode.get("raw_mode_index")): mode
             for sample in samples if isinstance(sample, Mapping) and type(sample.get("sample_index")) is int
             and isinstance(sample.get("modes"), list)
             for mode in sample["modes"] if isinstance(mode, Mapping) and type(mode.get("raw_mode_index")) is int}
    ids, bindings = set(), set()
    for branch in branches:
        if not isinstance(branch, Mapping):
            reasons.append(f"{label} contains a malformed branch")
            continue
        branch_id = branch.get("branch_id")
        if type(branch_id) is not int or branch_id < 0 or branch_id in ids:
            reasons.append(f"{label} branch_id must be nonnegative and unique")
            continue
        ids.add(branch_id)
        points = branch.get("points")
        if not isinstance(points, list) or not points:
            reasons.append(f"{label} branch {branch_id} has no points")
            continue
        seen_samples = set()
        for point in points:
            if not isinstance(point, Mapping):
                reasons.append(f"{label} contains a malformed branch point")
                continue
            sample, raw = point.get("sample_index"), point.get("raw_mode_index")
            if type(sample) is not int or sample < 0 or type(raw) is not int or raw < 0:
                reasons.append(f"{label} branch point requires nonnegative integer identities")
                continue
            if sample in seen_samples or (sample, raw) in bindings:
                reasons.append(f"{label} contains duplicate branch sample or modal binding")
            seen_samples.add(sample)
            bindings.add((sample, raw))
            reference = modes.get((sample, raw))
            if reference is None:
                reasons.append(f"{label} branch point references an unknown spectrum mode")
                continue
            for key in ("frequency_real_hz", "frequency_imag_hz"):
                a, b = point.get(key), reference.get(key)
                if not _finite(a) or not _finite(b) or abs(a-b) > 1e-9 * max(1.0, abs(b)):
                    reasons.append(f"{label} branch point {key} differs from spectrum")


def _bundle_observation(
    bundle: Mapping[str, Any],
    sample_index: int,
    branch_id: int,
    label: str,
    reasons: list[str],
) -> tuple[float | None, tuple[float, float, float] | None]:
    spectrum = bundle.get("spectrum")
    branches = bundle.get("branches")
    if not isinstance(spectrum, Mapping) or not isinstance(branches, Mapping):
        reasons.append(f"{label} has no spectrum/branches objects")
        return None, None
    samples = spectrum.get("samples")
    vector: tuple[float, float, float] | None = None
    if isinstance(samples, list):
        for sample in samples:
            if isinstance(sample, Mapping) and sample.get("sample_index") == sample_index:
                raw = sample.get("k_vector")
                if isinstance(raw, list) and len(raw) == 3 and all(_finite(item) for item in raw):
                    vector = tuple(float(item) for item in raw)  # type: ignore[assignment]
                break
    if vector is None:
        reasons.append(f"{label} is missing finite k_vector for sample {sample_index}")
    values = branches.get("branches")
    observed: float | None = None
    selected_point: Mapping[str, Any] | None = None
    if isinstance(values, list):
        for branch in values:
            if not isinstance(branch, Mapping) or branch.get("branch_id") != branch_id:
                continue
            points = branch.get("points")
            if isinstance(points, list):
                for point in points:
                    if isinstance(point, Mapping) and point.get("sample_index") == sample_index:
                        value = point.get("frequency_real_hz", point.get("frequency_hz"))
                        if _finite_positive(value):
                            observed = float(value)
                            selected_point = point
                        else:
                            reasons.append(f"{label} branch {branch_id} sample {sample_index} has a non-finite frequency")
                        break
            break
    if observed is None:
        reasons.append(f"{label} is missing branch {branch_id} sample {sample_index}")
    if selected_point is not None:
        raw_mode = selected_point.get("raw_mode_index")
        if not isinstance(raw_mode, int):
            reasons.append(f"{label} branch {branch_id} sample {sample_index} has no raw_mode_index")
        else:
            mode_match: Mapping[str, Any] | None = None
            if isinstance(samples, list):
                for sample in samples:
                    if not isinstance(sample, Mapping) or sample.get("sample_index") != sample_index:
                        continue
                    modes = sample.get("modes")
                    if isinstance(modes, list):
                        mode_match = next(
                            (
                                mode
                                for mode in modes
                                if isinstance(mode, Mapping)
                                and mode.get("raw_mode_index", mode.get("index")) == raw_mode
                            ),
                            None,
                        )
                    break
            mode_frequency = mode_match.get("frequency_real_hz", mode_match.get("frequency_hz")) if mode_match else None
            if not _finite_positive(mode_frequency) or observed is None or _relative_error(observed, float(mode_frequency)) > 1.0e-9:
                reasons.append(f"{label} branch {branch_id} sample {sample_index} is not cross-checked against spectrum raw mode {raw_mode}")
    return observed, vector


def _bundle_branch_is_lowest_positive(
    bundle: Mapping[str, Any],
    sample_index: int,
    branch_id: int,
    label: str,
    reasons: list[str],
) -> bool:
    branches = bundle.get("branches")
    frequencies: list[float] = []
    selected: float | None = None
    if isinstance(branches, Mapping) and isinstance(branches.get("branches"), list):
        for branch in branches["branches"]:
            if not isinstance(branch, Mapping) or not isinstance(branch.get("points"), list):
                continue
            for point in branch["points"]:
                if not isinstance(point, Mapping) or point.get("sample_index") != sample_index:
                    continue
                frequency = point.get("frequency_real_hz", point.get("frequency_hz"))
                if _finite_positive(frequency):
                    value = float(frequency)
                    frequencies.append(value)
                    if branch.get("branch_id") == branch_id:
                        selected = value
                break
    if selected is None or not frequencies:
        reasons.append(f"{label} cannot establish the positive fundamental branch at sample {sample_index}")
        return False
    fundamental = min(frequencies)
    if _relative_error(selected, fundamental) > 1.0e-9:
        reasons.append(f"{label} branch {branch_id} is not the lowest positive branch at sample {sample_index}")
        return False
    return True


def _validate_homogeneous_slab_applicability(
    bundle: Mapping[str, Any],
    label: str,
    parameters: Mapping[str, Any],
    reasons: list[str],
) -> bool:
    metadata = bundle.get("metadata")
    if not isinstance(metadata, Mapping):
        reasons.append(f"{label} has no native metadata for analytic applicability")
        return False
    return _validate_benchmark_metadata(
        metadata,
        "c1",
        parameters,
        label,
        reasons,
        require_uniform_slab=True,
    )


def _vector_norm(vector: Sequence[float]) -> float:
    return math.sqrt(sum(value * value for value in vector))


def _measure_ks_profile(run, sample_index, branch_id, vector, parameters, label, reasons):
    policy = parameters.get("ks_n0_profile")
    keys = ("max_projection_residual", "max_longitudinal_leakage_fraction")
    if not isinstance(policy, Mapping) or any(not _finite(policy.get(key)) or not 0 < policy[key] < 1 for key in keys):
        reasons.append(f"{label} requires explicit finite n0 profile tolerances in (0, 1)")
        return {"status": "unverified"}
    points = [point for branch in run["branches"]["branches"] if isinstance(branch, Mapping) and branch.get("branch_id") == branch_id
              for point in branch.get("points", []) if isinstance(point, Mapping) and point.get("sample_index") == sample_index]
    if len(points) != 1 or type(points[0].get("raw_mode_index")) is not int:
        reasons.append(f"{label} has no unique raw mode for the profile")
        return {"status": "unverified"}
    metadata_file = Path(run["_metadata_file"])
    result = measure_n0_field(metadata_file.parent, sample_index, points[0]["raw_mode_index"], expected_k=vector, equilibrium_manifest=run["manifest"])
    samples = [item for item in run["spectrum"].get("samples", [])
               if isinstance(item, Mapping) and item.get("sample_index") == sample_index]
    if len(samples) != 1:
        reasons.append(f"{label} has no unique spectrum sample for its field")
    else:
        for mode in result.get("phase_certificate", {}).get("modes", []):
            _modal_frequency_matches_spectrum(mode, samples[0], label, reasons)
    hashes = {item["path"]: item["sha256"] for item in result.get("file_hashes", [])}
    if metadata_file.name != "metadata.json" or hashes.get("metadata.json") != "sha256:" + str(run["_metadata_hash"]):
        reasons.append(f"{label} profile metadata is not bound to the numeric run")
    if result.get("status") != "measured":
        reasons.append(f"{label} n0 profile measurement failed: {result.get('reasons')}")
    else:
        metrics = result["metrics"]
        for metric, key in (("projection_residual", keys[0]), ("longitudinal_leakage_fraction", keys[1])):
            if not _finite(metrics.get(metric)) or metrics[metric] > policy[key]:
                reasons.append(f"{label} n0 {metric} exceeds benchmark tolerance {policy[key]}")
    result["acceptance_policy"] = dict(policy)
    return result


def _require_matching_evidence_cell_geometry(
    primary_metadata: Mapping[str, Any] | None,
    run_metadata: Mapping[str, Any] | None,
    label: str,
    reasons: list[str],
) -> None:
    """Reject an auxiliary evidence run whose in-plane simulation cell differs
    from the primary qualified run's own cell.

    Without this, an auxiliary run from a DIFFERENT physical system (a
    different lattice period, hence a different k-path) could be silently
    accepted as Kalinikos-Slavin evidence for an unrelated primary run: only
    material/thickness/airbox were checked against the canonical parameters,
    never the in-plane cell size against the primary run being qualified.
    """
    if not isinstance(primary_metadata, Mapping) or not isinstance(run_metadata, Mapping):
        reasons.append(f"{label} cannot bind evidence cell geometry to the primary run (missing metadata)")
        return
    primary_benchmark = _metadata_benchmark_block(primary_metadata)
    run_benchmark = _metadata_benchmark_block(run_metadata)
    if not isinstance(primary_benchmark, Mapping) or not isinstance(run_benchmark, Mapping):
        reasons.append(f"{label} cannot bind evidence cell geometry to the primary run (missing benchmark metadata)")
        return
    primary_geometry = primary_benchmark.get("geometry")
    run_geometry = run_benchmark.get("geometry")
    if not isinstance(primary_geometry, Mapping) or not isinstance(run_geometry, Mapping):
        reasons.append(f"{label} cannot bind evidence cell geometry to the primary run (missing geometry block)")
        return
    primary_size = primary_geometry.get("film_size_m")
    run_size = run_geometry.get("film_size_m")
    if not isinstance(primary_size, list) or len(primary_size) != 3 or not isinstance(run_size, list) or len(run_size) != 3:
        reasons.append(f"{label} cannot bind evidence cell geometry to the primary run (missing film_size_m)")
        return
    for axis, name in ((0, "x"), (1, "y")):
        _require_metadata_number(
            run_size[axis],
            primary_size[axis],
            f"{label}.geometry.film_size_m[{name}] (in-plane simulation cell size)",
            reasons,
            tolerance=1.0e-8,
        )


def _validate_ks(
    case_dir: Path,
    case: str,
    evidence: Mapping[str, Any] | None,
    parameters: Mapping[str, Any],
    reasons: list[str],
    *,
    primary_metadata: Mapping[str, Any] | None = None,
) -> dict[str, Any]:
    if case != "c1":
        return _new_check("not_applicable", reason="the homogeneous slab KS control is applicable to c1 only")
    initial_reason_count = len(reasons)
    controls = evidence.get("analytic_controls") if isinstance(evidence, Mapping) else None
    ks = controls.get("kalinikos_slab_n0") if isinstance(controls, Mapping) else None
    if not isinstance(ks, Mapping):
        reasons.append("missing analytic_controls.kalinikos_slab_n0 evidence for c1")
        return _new_check("missing")
    samples = ks.get("samples")
    if not isinstance(samples, list):
        reasons.append("Kalinikos–Slavin evidence has no samples array")
        return _new_check("fail")
    control = _nested(parameters, "analytic_controls", "kalinikos_slab_n0")
    control_k = control.get("control_k_rad_per_m") if isinstance(control, Mapping) else None
    control_vectors = {
        "backward_volume": control.get("backward_volume_k_vector_rad_per_m") if isinstance(control, Mapping) else None,
        "damon_eshbach": control.get("damon_eshbach_k_vector_rad_per_m") if isinstance(control, Mapping) else None,
    }
    required_geometries = control.get("required_geometries") if isinstance(control, Mapping) else None
    if (
        not _finite_positive(control_k)
        or not isinstance(required_geometries, list)
        or set(required_geometries) != {"backward_volume", "damon_eshbach"}
        or any(
            not isinstance(vector, list)
            or len(vector) != 3
            or not all(_finite(value) for value in vector)
            for vector in control_vectors.values()
        )
    ):
        reasons.append("Kalinikos–Slavin evidence requires canonical BV/DE control vectors in parameters.analytic_controls")
        return _new_check("fail")
    geometries: set[str] = set()
    errors: list[float] = []
    profiles: list[dict[str, Any]] = []
    frequency_rows_by_geometry: dict[str, list[tuple[float, float, float, int]]] = {}
    for index, sample in enumerate(samples):
        if not isinstance(sample, Mapping):
            reasons.append(f"Kalinikos–Slavin sample {index} is not an object")
            continue
        geometry = sample.get("geometry")
        if geometry not in {"backward_volume", "damon_eshbach"}:
            reasons.append(f"Kalinikos–Slavin sample {index} has unsupported geometry {geometry!r}")
            continue
        run = _load_numeric_bundle(case_dir, sample.get("run"), f"Kalinikos–Slavin sample {index}", reasons, require_demag=True)
        if run is None:
            continue
        _validate_homogeneous_slab_applicability(
            run,
            f"Kalinikos–Slavin sample {index}",
            parameters,
            reasons,
        )
        _require_matching_evidence_cell_geometry(
            primary_metadata,
            run.get("metadata"),
            f"Kalinikos–Slavin sample {index}",
            reasons,
        )
        sample_index = sample.get("sample_index")
        branch_id = sample.get("branch_id", 0)
        if type(sample_index) is not int or type(branch_id) is not int or sample_index < 0 or branch_id < 0:
            reasons.append(f"Kalinikos–Slavin sample {index} lacks integer sample_index/branch_id")
            continue
        observed, vector = _bundle_observation(run, sample_index, branch_id, f"Kalinikos–Slavin sample {index}", reasons)
        if observed is None or vector is None:
            continue
        _bundle_branch_is_lowest_positive(
            run,
            sample_index,
            branch_id,
            f"Kalinikos–Slavin sample {index}",
            reasons,
        )
        profiles.append(_measure_ks_profile(run, sample_index, branch_id, vector, parameters, f"Kalinikos–Slavin sample {index}", reasons))
        k_actual = _vector_norm(vector)
        declared_k = sample.get("k_rad_per_m")
        if not _finite(declared_k) or declared_k < 0:
            reasons.append(f"Kalinikos–Slavin sample {index} requires finite nonnegative k_rad_per_m")
        elif _relative_error(k_actual, float(declared_k)) > 1.0e-8:
            reasons.append(f"Kalinikos–Slavin sample {index} declares k inconsistent with the numeric spectrum")
        expected_vector = control_vectors[geometry]
        if any(
            abs(float(actual) - float(expected)) > 1.0e-8 * max(1.0, abs(float(expected)))
            for actual, expected in zip(vector, expected_vector)
        ) or _relative_error(k_actual, float(control_k)) > 1.0e-8:
            reasons.append(
                f"Kalinikos–Slavin {geometry} sample {index} does not use the canonical auxiliary control k-vector"
            )
        scale = max(1.0, k_actual)
        if abs(vector[2]) > 1.0e-8 * scale:
            reasons.append(f"Kalinikos–Slavin sample {index} is not an in-plane wavevector")
        if geometry == "backward_volume" and (abs(vector[1]) > 1.0e-8 * scale or abs(vector[0]) <= 1.0e-12 * scale):
            reasons.append(f"Kalinikos–Slavin BV sample {index} is not parallel to the bias axis")
        if geometry == "damon_eshbach" and (abs(vector[0]) > 1.0e-8 * scale or abs(vector[1]) <= 1.0e-12 * scale):
            reasons.append(f"Kalinikos–Slavin DE sample {index} is not perpendicular to the bias axis")
        expected = _kalinikos_frequency_hz(k_actual, geometry, parameters)
        if not _finite_positive(expected):
            reasons.append(f"Kalinikos–Slavin sample {index} has no finite analytic reference")
            continue
        error = _relative_error(observed, float(expected))
        geometries.add(geometry)
        errors.append(error)
        frequency_rows_by_geometry.setdefault(geometry, []).append(
            (k_actual, float(observed), float(expected), index)
        )
        if error > KS_RELATIVE_TOLERANCE:
            reasons.append(f"Kalinikos–Slavin {geometry} sample {index} error {error:.6g} exceeds {KS_RELATIVE_TOLERANCE:.6g}")
    frequency_continuity_errors: list[float] = []
    frequency_continuity_pairs: list[dict[str, Any]] = []
    for geometry, rows in frequency_rows_by_geometry.items():
        rows.sort(key=lambda row: (row[0], row[3]))
        for left, right in zip(rows, rows[1:]):
            expected_delta = right[2] - left[2]
            observed_delta = right[1] - left[1]
            continuity_error = abs(observed_delta - expected_delta) / max(
                abs(left[2]), abs(right[2]), 1.0
            )
            frequency_continuity_errors.append(continuity_error)
            frequency_continuity_pairs.append(
                {
                    "geometry": geometry,
                    "left_sample_index": left[3],
                    "right_sample_index": right[3],
                    "left_k_rad_per_m": left[0],
                    "right_k_rad_per_m": right[0],
                    "relative_error": continuity_error,
                }
            )
            if continuity_error > KS_FREQUENCY_CONTINUITY_TOLERANCE:
                reasons.append(
                    f"Kalinikos–Slavin {geometry} frequency continuity between samples "
                    f"{left[3]} and {right[3]} error {continuity_error:.6g} exceeds "
                    f"{KS_FREQUENCY_CONTINUITY_TOLERANCE:.6g}"
                )
    for geometry in ("backward_volume", "damon_eshbach"):
        if geometry not in geometries:
            reasons.append(f"Kalinikos–Slavin evidence is missing a {geometry} applicability sample")
    if ks.get("status") != "pass":
        reasons.append("Kalinikos–Slavin evidence is not explicitly marked pass")
    maximum = max(errors, default=math.inf)
    maximum_continuity = max(frequency_continuity_errors, default=None)
    return _new_check(
        "pass" if len(reasons) == initial_reason_count and geometries == {"backward_volume", "damon_eshbach"} and errors and maximum <= KS_RELATIVE_TOLERANCE and (maximum_continuity is None or maximum_continuity <= KS_FREQUENCY_CONTINUITY_TOLERANCE) and ks.get("status") == "pass" else "fail",
        sample_count=len(samples),
        n0_profiles=profiles,
        geometries=sorted(geometries),
        max_relative_error=maximum if math.isfinite(maximum) else None,
        tolerance=KS_RELATIVE_TOLERANCE,
        frequency_continuity_pairs=frequency_continuity_pairs,
        max_frequency_continuity_error=maximum_continuity,
        frequency_continuity_tolerance=KS_FREQUENCY_CONTINUITY_TOLERANCE,
    )


def _manifest_identity(bundle: Mapping[str, Any], key: str) -> object:
    manifest = bundle.get("manifest")
    if not isinstance(manifest, Mapping):
        return None
    if key == "mesh":
        for candidate in (manifest.get("mesh_identity"), _nested(manifest, "geometry", "mesh_id"), _nested(manifest, "benchmark", "mesh_id")):
            if candidate is not None:
                return candidate
    if key == "airbox":
        for candidate in (
            _nested(manifest, "geometry", "air_padding_each_side_m"),
            manifest.get("airbox_size_m"),
            _nested(manifest, "benchmark", "air_padding_each_side_m"),
        ):
            if candidate is not None:
                return candidate
    return None


def _bundle_identity(bundle: Mapping[str, Any], key: str) -> object:
    metadata = bundle.get("metadata")
    plan = _metadata_backend_plan(metadata) if isinstance(metadata, Mapping) else None
    diagnostics = bundle.get("diagnostics")
    if not isinstance(plan, Mapping):
        return _manifest_identity(bundle, key)
    if key == "mesh":
        return (
            plan.get("mesh_name") or _nested(plan, "mesh", "mesh_name"),
            _backend_mesh_hmax(plan),
        )
    if key == "airbox":
        return _backend_airbox_value(plan)
    if key == "mode_count":
        return (
            plan.get("count"),
            diagnostics.get("requested_mode_count") if isinstance(diagnostics, Mapping) else None,
        )
    return None


def _uniform_nodal_signature(samples: object) -> object:
    """Represent a constant nodal field without its mesh-dependent repetition.

    Nonuniform fields retain their complete values: they need an independent
    spatial transfer check, not an average that could conceal a changed state.
    """
    if not isinstance(samples, list) or not samples:
        return samples
    first = samples[0]
    finite_first = _finite(first) or (
        isinstance(first, list) and len(first) == 3 and all(_finite(value) for value in first)
    )
    if finite_first and all(value == first for value in samples):
        return {"uniform_value": first}
    return samples


def _backend_signature(metadata: Mapping[str, Any], *, vary: str | None = None) -> str | None:
    """Remove only the inputs intentionally varied by this convergence test."""
    plan = _metadata_backend_plan(metadata)
    if not isinstance(plan, Mapping):
        return None
    value = dict(plan)
    if vary in {"mesh", "airbox"}:
        for key in ("mesh", "mesh_name", "mesh_source", "mesh_build_report"):
            value.pop(key, None)
        value["equilibrium_magnetization"] = _uniform_nodal_signature(value.get("equilibrium_magnetization"))
        material = value.get("material")
        if isinstance(material, Mapping):
            value["material"] = {
                key: _uniform_nodal_signature(field) if key.endswith("_field") else field
                for key, field in material.items()
            }
        segments = value.get("object_segments")
        if isinstance(segments, list):
            value["object_segments"] = [
                {key: field for key, field in segment.items() if key not in {
                    "node_start", "node_count", "element_start", "element_count",
                    "boundary_face_start", "boundary_face_count",
                }} if isinstance(segment, Mapping) else segment
                for segment in segments
            ]
        parts = value.get("mesh_parts")
        if isinstance(parts, list):
            value["mesh_parts"] = [
                {key: field for key, field in part.items() if key not in {
                    "element_selector", "boundary_face_selector", "node_selector",
                    "boundary_face_indices", "node_indices", "facet_global_ordinals",
                    "bounds_min", "bounds_max",
                }} if isinstance(part, Mapping) else part
                for part in parts
            ]
    if vary == "mesh":
        value.pop("hmax", None)
        # h-refinement does not authorize changing finite-element order.
    if vary == "airbox":
        air = value.get("air_box_config")
        if isinstance(air, Mapping):
            value["air_box_config"] = {key: field for key, field in air.items() if key in {
                "bc_kind", "boundary_marker", "robin_beta", "grading", "shape",
            }}
        frame = value.get("domain_frame")
        if isinstance(frame, Mapping):
            value["domain_frame"] = {key: frame.get(key) for key in (
                "object_bounds_min", "object_bounds_max",
            )}
    if vary == "mode_count":
        value.pop("count", None)
        # Same mesh, physical state, target and search window; only count varies.
    try:
        return json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False)
    except (TypeError, ValueError):
        return None


def _validate_convergence_coverage(bundle, case, label, reasons):
    samples = bundle["spectrum"].get("samples", [])
    expected = {0} if case == "c0" else set(range(EXPECTED_PATH_SAMPLE_COUNT))
    actual = {sample.get("sample_index") for sample in samples
              if isinstance(sample, Mapping) and type(sample.get("sample_index")) is int}
    if actual != expected:
        reasons.append(f"{label} does not cover the complete benchmark sample set")
    modes = {(sample["sample_index"], mode["raw_mode_index"]): mode["frequency_real_hz"]
             for sample in samples if isinstance(sample, Mapping) and type(sample.get("sample_index")) is int
             and isinstance(sample.get("modes"), list)
             for mode in sample["modes"] if isinstance(mode, Mapping) and type(mode.get("raw_mode_index")) is int
             and _finite(mode.get("frequency_real_hz"))}
    branch_reasons = []
    quality_mode_map = bundle.get("_quality_admitted_mode_map", {})
    if not isinstance(quality_mode_map, Mapping):
        quality_mode_map = {}
    _validate_branches(
        bundle["branches"], case, modes, branch_reasons,
        quality_mode_map=quality_mode_map,
    )
    reasons.extend(f"{label}: {reason}" for reason in branch_reasons)


_SIGNED_K_SCIENTIFIC_BLOCKERS = (
    "hash-bound negative-run files do not establish that the -k spectrum came from an independent solve rather than copied or transformed data",
    "the negative run's resolved m0/equilibrium state is not independently replayed and compared with the primary run",
    "matching backend-plan metadata does not establish identity of the assembled FEM operator or dynamic-demagnetization provider",
    "the negative-k Bloch phase exp(-i*k·r) and its boundary gauge are not independently replayed from negative-run field evidence",
)


def _signed_k_replay_samples(
    spectrum: Mapping[str, Any],
    quality_mode_map: Mapping[tuple[int, int], float],
    label: str,
    reasons: list[str],
) -> list[dict[str, Any]]:
    """Select only quality-admitted complex modes from a serialized spectrum."""

    raw_samples = spectrum.get("samples")
    if not isinstance(raw_samples, list):
        reasons.append(f"{label} spectrum has no samples array")
        return []
    expected_indices = set(range(EXPECTED_PATH_SAMPLE_COUNT))
    samples: list[dict[str, Any]] = []
    seen_indices: set[int] = set()
    for sample in raw_samples:
        if not isinstance(sample, Mapping) or type(sample.get("sample_index")) is not int:
            reasons.append(f"{label} has a sample without a nonnegative integer sample_index")
            continue
        sample_index = sample["sample_index"]
        if sample_index < 0 or sample_index in seen_indices:
            reasons.append(f"{label} has a negative or duplicate sample_index {sample_index}")
            continue
        seen_indices.add(sample_index)
        vector = sample.get("k_vector")
        if not isinstance(vector, list) or len(vector) != 3 or not all(_finite(value) for value in vector):
            reasons.append(f"{label} sample {sample_index} has no finite three-component k_vector")
            continue
        raw_modes = sample.get("modes")
        if not isinstance(raw_modes, list):
            reasons.append(f"{label} sample {sample_index} has no modes array")
            continue
        admitted: list[dict[str, Any]] = []
        for mode in raw_modes:
            if not isinstance(mode, Mapping) or type(mode.get("raw_mode_index")) is not int:
                reasons.append(f"{label} sample {sample_index} has a mode without an integer raw_mode_index")
                continue
            raw_mode_index = mode["raw_mode_index"]
            if raw_mode_index < 0 or (sample_index, raw_mode_index) not in quality_mode_map:
                continue
            real = mode.get("frequency_real_hz", mode.get("frequency_hz"))
            imaginary = mode.get("frequency_imag_hz")
            if not _finite_positive(real) or not _finite(imaginary):
                reasons.append(f"{label} sample {sample_index} mode {raw_mode_index} lacks a finite quality-admitted complex frequency")
                continue
            admitted.append({
                "raw_mode_index": raw_mode_index,
                "frequency_real_hz": float(real),
                "frequency_imag_hz": float(imaginary),
            })
        if len(admitted) < EXPECTED_TARGET_BANDS:
            reasons.append(
                f"{label} sample {sample_index} has {len(admitted)} quality-admitted modes; "
                f"at least {EXPECTED_TARGET_BANDS} are required for signed-k replay"
            )
        samples.append({
            "sample_index": sample_index,
            "k_vector": [float(value) for value in vector],
            "modes": admitted,
        })
    if seen_indices != expected_indices:
        reasons.append(
            f"{label} sample coverage is {sorted(seen_indices)}, expected the complete 61-sample set"
        )
    return samples


def _validate_signed_k_replay(
    case_dir: Path,
    case: str,
    evidence: Mapping[str, Any] | None,
    parameters: Mapping[str, Any],
    primary_bundle: Mapping[str, Any],
    primary_quality_mode_map: Mapping[tuple[int, int], float],
    reasons: list[str],
) -> dict[str, Any]:
    """Replay A1 reciprocal frequencies while keeping physical qualification closed."""

    if case != "a1":
        reason = "signed-k replay is scoped to the A1 reciprocal antidot benchmark"
        return _new_check(
            "not_applicable",
            numeric_status="not_applicable",
            scientific_status="not_applicable",
            input_status="not_applicable",
            reason=reason,
        )

    scientific_blockers = list(_SIGNED_K_SCIENTIFIC_BLOCKERS)
    signed_k = evidence.get("signed_k") if isinstance(evidence, Mapping) else None
    descriptor = signed_k.get("negative_run") if isinstance(signed_k, Mapping) else None
    label = "A1 signed-k negative run"
    local_reasons: list[str] = []
    if not isinstance(descriptor, Mapping):
        local_reasons.append("evidence.signed_k.negative_run is missing")
        reasons.extend(f"{label}: {item}" for item in local_reasons)
        reasons.extend(f"A1 signed-k scientific qualification remains NOT VERIFIED: {item}" for item in scientific_blockers)
        return _new_check(
            "not_verified",
            numeric_status="not_verified",
            scientific_status="not_verified",
            input_status="missing",
            numeric_reasons=local_reasons,
            scientific_blockers=scientific_blockers,
            relative_tolerance=CONVERGENCE_RELATIVE_TOLERANCE,
            target_band_count=EXPECTED_TARGET_BANDS,
        )

    declared_root = _safe_relative_path(
        case_dir, descriptor.get("root"), f"{label}.root", local_reasons, directory=True,
    )
    if declared_root is not None and declared_root.resolve() == case_dir.resolve():
        local_reasons.append(f"{label} must be a distinct numeric run below the case output root")
    negative: dict[str, Any] | None = None
    if not local_reasons:
        try:
            negative = _load_numeric_bundle(
                case_dir, descriptor, label, local_reasons, require_demag=True,
            )
        except (AttributeError, KeyError, OSError, TypeError, ValueError) as error:
            local_reasons.append(f"{label} could not be validated as a native numeric bundle: {error}")
    if negative is None:
        if not local_reasons:
            local_reasons.append(f"{label} could not be loaded from its hash-bound descriptor")
        reasons.extend(f"{label}: {item}" for item in local_reasons)
        reasons.extend(f"A1 signed-k scientific qualification remains NOT VERIFIED: {item}" for item in scientific_blockers)
        return _new_check(
            "not_verified",
            numeric_status="not_verified",
            scientific_status="not_verified",
            input_status="fail",
            numeric_reasons=local_reasons,
            scientific_blockers=scientific_blockers,
            relative_tolerance=CONVERGENCE_RELATIVE_TOLERANCE,
            target_band_count=EXPECTED_TARGET_BANDS,
        )

    for name in ("metadata", "spectrum", "branches", "manifest", "diagnostics"):
        if not isinstance(negative.get(name), Mapping):
            local_reasons.append(f"{label}.{name} is not a JSON object")
    if not local_reasons:
        _validate_numeric_source(negative["manifest"], negative["diagnostics"], case, local_reasons)
        _validate_benchmark_metadata(
            negative["metadata"],
            case,
            parameters,
            label,
            local_reasons,
            require_uniform_slab=False,
        )
        primary_metadata = primary_bundle.get("metadata")
        primary_signature = _backend_signature(primary_metadata) if isinstance(primary_metadata, Mapping) else None
        negative_signature = _backend_signature(negative["metadata"])
        if primary_signature is None or negative_signature is None:
            local_reasons.append(f"{label} cannot be compared with the complete primary backend signature")
        elif primary_signature != negative_signature:
            local_reasons.append(
                f"{label} backend signature differs from the primary run with no fields removed"
            )
        _validate_convergence_coverage(negative, case, label, local_reasons)

    numeric_report: dict[str, Any] | None = None
    numeric_status = "not_verified"
    input_status = "pass" if not local_reasons else "fail"
    primary_spectrum = primary_bundle.get("spectrum")
    negative_spectrum = negative.get("spectrum")
    positive_samples: list[dict[str, Any]] = []
    negative_samples: list[dict[str, Any]] = []
    if not isinstance(primary_spectrum, Mapping) or not isinstance(negative_spectrum, Mapping):
        local_reasons.append("primary or negative spectrum is not a JSON object")
        input_status = "fail"
    else:
        positive_samples = _signed_k_replay_samples(
            primary_spectrum, primary_quality_mode_map, "A1 primary +k run", local_reasons,
        )
        negative_quality = negative.get("_quality_admitted_mode_map")
        if not isinstance(negative_quality, Mapping):
            local_reasons.append(f"{label} has no validated quality-admitted mode map")
            negative_quality = {}
        negative_samples = _signed_k_replay_samples(
            negative_spectrum, negative_quality, label, local_reasons,
        )
        if local_reasons:
            input_status = "fail"
            if any("quality-admitted modes; at least 8 are required" in item for item in local_reasons):
                numeric_status = "fail"

    if not local_reasons:
        try:
            numeric_report = replay_signed_k_spectra(
                positive_samples,
                negative_samples,
                relative_tolerance=CONVERGENCE_RELATIVE_TOLERANCE,
                target_band_count=EXPECTED_TARGET_BANDS,
            )
            numeric_status = str(numeric_report.get("status", "not_verified"))
        except (TypeError, ValueError, OverflowError) as error:
            numeric_status = "fail"
            numeric_report = {"status": "fail", "error": str(error)}

    reasons.extend(f"{label}: {item}" for item in local_reasons)
    if numeric_status == "fail" and numeric_report is not None:
        numeric_error = numeric_report.get("error")
        if isinstance(numeric_error, str) and numeric_error:
            reasons.append(f"A1 signed-k numeric replay failed: {numeric_error}")
    reasons.extend(f"A1 signed-k scientific qualification remains NOT VERIFIED: {item}" for item in scientific_blockers)
    return _new_check(
        "not_verified",
        numeric_status=numeric_status,
        scientific_status="not_verified",
        input_status=input_status,
        numeric_reasons=local_reasons,
        numeric_replay=numeric_report,
        relative_tolerance=CONVERGENCE_RELATIVE_TOLERANCE,
        target_band_count=EXPECTED_TARGET_BANDS,
        scientific_blockers=scientific_blockers,
    )


def _validate_convergence_path(bundle, primary, label, reasons):
    if not isinstance(primary, Mapping):
        reasons.append(f"{label} requires the primary spectrum for path verification")
        return
    primary_spectrum = primary.get("spectrum")
    raw_reference_samples = (
        primary_spectrum.get("samples")
        if isinstance(primary_spectrum, Mapping)
        else None
    )
    reference_samples = raw_reference_samples if isinstance(raw_reference_samples, list) else []
    references = {item["sample_index"]: item.get("k_vector") for item in reference_samples
                  if isinstance(item, Mapping) and type(item.get("sample_index")) is int}
    for sample in bundle["spectrum"].get("samples", []):
        if not isinstance(sample, Mapping) or type(sample.get("sample_index")) is not int:
            continue
        index = sample["sample_index"]
        actual, expected = sample.get("k_vector"), references.get(index)
        if not isinstance(actual, list) or not isinstance(expected, list) or len(actual) != 3 or len(expected) != 3 or any(
            not _finite(a) or not _finite(b) or abs(a-b) > 1e-8 * max(1.0, abs(b)) for a, b in zip(actual, expected)
        ):
            reasons.append(f"{label} sample {index} wavevector differs from the primary path")


_CROSS_RUN_IDENTITY_NOT_VERIFIED_REASON = (
    "Cross-run physical mode identity is NOT VERIFIED: field-similarity replay is "
    "diagnostic-only until policy, physics applicability, and complete expected inventories "
    "are independently established. Equal run-local branch_id and frequency are numeric "
    "diagnostics, not physical identity."
)


def _cross_run_field_not_verified(
    reason: str, *, inventory=None, policy=None, status="not_verified",
) -> dict[str, Any]:
    return {
        "status": status,
        "diagnostic_only": True,
        "qualification": "NOT VERIFIED",
        "physical_identity_status": "not_verified",
        "policy": policy,
        "inventory": inventory or {},
        "reasons": [reason],
        "field_match": None,
    }


def _cross_run_cluster_map(value: object, sample_indices: set[int], label: str) -> dict[int, list[list[int]]]:
    if not isinstance(value, list):
        raise ValueError(f"cross_run_fields.{label} must be a list of sample/group entries")
    result: dict[int, list[list[int]]] = {}
    for index, entry in enumerate(value):
        if not isinstance(entry, Mapping) or set(entry) != {"sample_index", "groups"}:
            raise ValueError(f"cross_run_fields.{label}[{index}] must contain only sample_index and groups")
        sample = entry.get("sample_index")
        groups = entry.get("groups")
        if type(sample) is not int or sample < 0 or sample in result:
            raise ValueError(f"cross_run_fields.{label}[{index}] has an invalid or duplicate sample_index")
        if not isinstance(groups, list) or not groups:
            raise ValueError(f"cross_run_fields.{label}[{index}].groups must be a non-empty list")
        normalized: list[list[int]] = []
        for group_index, group in enumerate(groups):
            if not isinstance(group, list) or not group:
                raise ValueError(f"cross_run_fields.{label}[{index}].groups[{group_index}] must be non-empty")
            if any(type(raw) is not int or raw < 0 for raw in group):
                raise ValueError(f"cross_run_fields.{label}[{index}].groups[{group_index}] has an invalid raw mode ID")
            normalized.append(list(group))
        result[sample] = normalized
    if set(result) != sample_indices:
        raise ValueError(f"cross_run_fields.{label} sample coverage differs from the comparison samples")
    return result


def _cross_run_comparison_raw_mode(
    bundle: Mapping[str, Any], sample_index: int, branch_id: int, label: str,
) -> int:
    branches = bundle.get("branches", {}).get("branches") if isinstance(bundle.get("branches"), Mapping) else None
    if not isinstance(branches, list):
        raise ValueError(f"{label} branches are unavailable for a run-local comparison selector")
    branch_matches = [branch for branch in branches if isinstance(branch, Mapping) and branch.get("branch_id") == branch_id]
    if len(branch_matches) != 1 or not isinstance(branch_matches[0].get("points"), list):
        raise ValueError(f"{label} comparison selector does not resolve to exactly one local branch")
    points = [point for point in branch_matches[0]["points"]
              if isinstance(point, Mapping) and point.get("sample_index") == sample_index]
    if len(points) != 1:
        raise ValueError(f"{label} comparison selector does not resolve to exactly one sample point")
    raw = points[0].get("raw_mode_index")
    if type(raw) is not int or raw < 0:
        raise ValueError(f"{label} selected branch point has no valid raw_mode_index")
    modes = bundle.get("spectrum", {}).get("samples") if isinstance(bundle.get("spectrum"), Mapping) else None
    sample_matches = [sample for sample in modes or []
                      if isinstance(sample, Mapping) and sample.get("sample_index") == sample_index]
    if len(sample_matches) != 1 or not isinstance(sample_matches[0].get("modes"), list):
        raise ValueError(f"{label} comparison sample is absent or duplicated in its spectrum")
    raw_matches = [mode for mode in sample_matches[0]["modes"]
                   if isinstance(mode, Mapping) and mode.get("raw_mode_index") == raw]
    if len(raw_matches) != 1:
        raise ValueError(f"{label} run-local branch selector does not resolve to one published raw mode")
    point_frequency = points[0].get("frequency_real_hz", points[0].get("frequency_hz"))
    mode_frequency = raw_matches[0].get("frequency_real_hz", raw_matches[0].get("frequency_hz"))
    if not _finite_positive(point_frequency) or not _finite_positive(mode_frequency) or abs(
        float(point_frequency) - float(mode_frequency)
    ) > 1.0e-9 * max(1.0, abs(float(point_frequency)), abs(float(mode_frequency))):
        raise ValueError(f"{label} selected branch point frequency differs from its published raw mode")
    return raw


def _cross_run_bundle_artifact(descriptor: object, logical: str) -> tuple[str, str]:
    if not isinstance(descriptor, Mapping):
        raise ValueError("cross-run numeric descriptor is missing")
    root = descriptor.get("root")
    artifacts = descriptor.get("artifacts")
    if not isinstance(root, str) or not root or not isinstance(artifacts, Mapping):
        raise ValueError("cross-run numeric descriptor lacks root/artifacts")
    spec = artifacts.get(logical)
    if not isinstance(spec, Mapping):
        raise ValueError(f"cross-run descriptor is missing {logical} artifact binding")
    relative = spec.get("path", f"{root.rstrip('/')}/{ {'metadata': 'metadata.json', 'spectrum': 'eigen/spectrum.v2.json', 'branches': 'eigen/branches.v2.json'}[logical] }")
    digest = spec.get("sha256")
    if not isinstance(relative, str) or not relative or not isinstance(digest, str) or len(digest) != 64 \
            or any(character not in "0123456789abcdef" for character in digest):
        raise ValueError(f"cross-run {logical} artifact binding is malformed")
    return relative, digest


def _matched_frequency_multiset_comparison(
    match: Mapping[str, Any],
    left_context: Mapping[str, Any],
    right_context: Mapping[str, Any],
    sample_indices: set[int],
    expected_modes_per_sample: int,
) -> dict[str, Any]:
    """Compare real-frequency multisets only after a complete field assignment."""
    if match.get("status") != "pass":
        reasons = match.get("reasons")
        match_status = match.get("status")
        if match_status not in {"fail", "not_verified"}:
            match_status = "fail"
        return {
            "status": match_status,
            "comparison_basis": "same_mesh_field_matched_frequency_multiset",
            "comparison_count": 0,
            "expected_comparison_count": len(sample_indices) * expected_modes_per_sample,
            "relative_changes": {},
            "comparisons": [],
            "per_sample": [],
            "reasons": list(reasons) if isinstance(reasons, list) else ["field assignment is not verified"],
        }
    left_modes = left_context.get("modes")
    right_modes = right_context.get("modes")
    if not isinstance(left_modes, Mapping) or not isinstance(right_modes, Mapping):
        raise ValueError("field-matched frequency comparison has no loaded modes")
    sample_reports = match.get("samples")
    if not isinstance(sample_reports, list):
        raise ValueError("field matcher returned no per-sample assignments")
    sample_map: dict[int, Mapping[str, Any]] = {}
    for entry in sample_reports:
        if not isinstance(entry, Mapping) or type(entry.get("sample_index")) is not int:
            raise ValueError("field matcher returned an invalid sample assignment")
        sample = entry["sample_index"]
        if sample in sample_map:
            raise ValueError("field matcher returned a duplicate sample assignment")
        sample_map[sample] = entry
    if set(sample_map) != sample_indices:
        raise ValueError("field matcher sample coverage differs from mode-count target samples")

    comparisons: list[dict[str, Any]] = []
    relative_changes: dict[str, float] = {}
    per_sample: list[dict[str, Any]] = []
    unmatched_right_clusters: list[dict[str, Any]] = []
    total_left_modes = 0
    total_right_candidates = 0
    total_unmatched_right_modes = 0
    for sample_index in sorted(sample_indices):
        sample_match = sample_map[sample_index]
        if sample_match.get("status") != "pass":
            reasons = sample_match.get("reasons")
            return {
                "status": "not_verified",
                "comparison_basis": "same_mesh_field_matched_frequency_multiset",
                "comparison_count": len(relative_changes),
                "expected_comparison_count": len(sample_indices) * expected_modes_per_sample,
                "relative_changes": relative_changes,
                "comparisons": comparisons,
                "per_sample": per_sample,
                "reasons": (
                    list(reasons) if isinstance(reasons, list)
                    else [f"sample {sample_index} field assignment is not verified"]
                ),
            }
        inventory = sample_match.get("candidate_inventory")
        clusters = sample_match.get("clusters")
        assignment = sample_match.get("assignment")
        if not all(isinstance(value, Mapping) for value in (inventory, clusters, assignment)):
            raise ValueError(f"sample {sample_index} matcher result is missing assignment inventory")
        if inventory.get("all_supplied_left_clusters_assigned") is not True:
            raise ValueError(f"sample {sample_index} field assignment does not cover every target cluster")
        left_cluster_rows, right_cluster_rows = clusters.get("left"), clusters.get("right")
        assigned_pairs = assignment.get("assigned_pairs")
        unmatched_indices = inventory.get("unmatched_right_cluster_indices")
        if not all(isinstance(value, list) for value in (
            left_cluster_rows, right_cluster_rows, assigned_pairs, unmatched_indices,
        )):
            raise ValueError(f"sample {sample_index} matcher result has malformed cluster assignments")
        left_clusters: dict[int, Mapping[str, Any]] = {}
        right_clusters: dict[int, Mapping[str, Any]] = {}
        for rows, output, label in (
            (left_cluster_rows, left_clusters, "left"),
            (right_cluster_rows, right_clusters, "right"),
        ):
            for row in rows:
                if not isinstance(row, Mapping) or type(row.get("cluster_index")) is not int:
                    raise ValueError(f"sample {sample_index} has malformed {label} cluster inventory")
                cluster_index = row["cluster_index"]
                if cluster_index in output:
                    raise ValueError(f"sample {sample_index} has duplicate {label} cluster index")
                raw_ids, rank = row.get("raw_mode_indices"), row.get("rank")
                if not isinstance(raw_ids, list) or not raw_ids or type(rank) is not int or rank != len(raw_ids):
                    raise ValueError(f"sample {sample_index} has malformed {label} cluster rank")
                output[cluster_index] = row

        assigned_left: set[int] = set()
        assigned_right: set[int] = set()
        matched_left_ids: set[int] = set()
        sample_rows: list[dict[str, Any]] = []
        for pair in assigned_pairs:
            if not isinstance(pair, Mapping):
                raise ValueError(f"sample {sample_index} contains a malformed assigned cluster pair")
            left_index, right_index = pair.get("left_cluster_index"), pair.get("right_cluster_index")
            if (
                type(left_index) is not int or type(right_index) is not int
                or left_index not in left_clusters or right_index not in right_clusters
            ):
                raise ValueError(f"sample {sample_index} assignment references an unknown cluster")
            if left_index in assigned_left or right_index in assigned_right:
                raise ValueError(f"sample {sample_index} assignment reuses a cluster")
            assigned_left.add(left_index)
            assigned_right.add(right_index)
            left_group = left_clusters[left_index]["raw_mode_indices"]
            right_group = right_clusters[right_index]["raw_mode_indices"]
            if pair.get("left_raw_mode_indices") != left_group or pair.get("right_raw_mode_indices") != right_group:
                raise ValueError(f"sample {sample_index} assigned pair raw IDs differ from cluster inventory")
            rank = len(left_group)
            if len(right_group) != rank or pair.get("left_rank") != rank or pair.get("right_rank") != rank:
                raise ValueError(f"sample {sample_index} assigned frequency clusters have incompatible ranks")
            if any(type(raw) is not int for raw in left_group + right_group):
                raise ValueError(f"sample {sample_index} assigned cluster contains an invalid raw mode label")
            matched_left_ids.update(left_group)
            left_frequencies = sorted(
                float(left_modes[(sample_index, raw)]["frequency_real_hz"])
                for raw in left_group
                if (sample_index, raw) in left_modes
                and _finite_positive(left_modes[(sample_index, raw)].get("frequency_real_hz"))
            )
            right_frequencies = sorted(
                float(right_modes[(sample_index, raw)]["frequency_real_hz"])
                for raw in right_group
                if (sample_index, raw) in right_modes
                and _finite_positive(right_modes[(sample_index, raw)].get("frequency_real_hz"))
            )
            if len(left_frequencies) != rank or len(right_frequencies) != rank:
                raise ValueError(f"sample {sample_index} matched cluster has missing/non-finite real frequencies")
            ordinal_errors: list[float] = []
            for ordinal, (left_frequency, right_frequency) in enumerate(zip(left_frequencies, right_frequencies)):
                error = _relative_error(right_frequency, left_frequency)
                key = f"{sample_index}:cluster:{left_index}:frequency_ordinal:{ordinal}"
                if key in relative_changes:
                    raise ValueError("field-matched frequency comparison produced a duplicate key")
                relative_changes[key] = error
                ordinal_errors.append(error)
            row = {
                "sample_index": sample_index,
                "left_cluster_index": left_index,
                "right_cluster_index": right_index,
                "rank": rank,
                "baseline_raw_mode_indices": list(left_group),
                "check_raw_mode_indices": list(right_group),
                "baseline_frequency_multiset_hz": left_frequencies,
                "check_frequency_multiset_hz": right_frequencies,
                "frequency_ordinal_relative_changes": ordinal_errors,
                "max_relative_change": max(ordinal_errors, default=math.inf),
                "member_identity": "not_asserted; sorted frequency ordinals are multiset positions",
            }
            comparisons.append(row)
            sample_rows.append(row)
        if assigned_left != set(left_clusters) or len(assigned_pairs) != len(left_clusters):
            raise ValueError(f"sample {sample_index} assignment does not cover all left target clusters")
        if len(matched_left_ids) != expected_modes_per_sample or len(left_clusters) == 0:
            raise ValueError(f"sample {sample_index} matched target mode coverage is not {expected_modes_per_sample}")
        expected_left_ids = {
            raw for sample, raw in left_modes
            if sample == sample_index
        }
        if matched_left_ids != expected_left_ids:
            raise ValueError(f"sample {sample_index} assigned pairs differ from the loaded left target inventory")
        if sum(row["rank"] for row in sample_rows) != expected_modes_per_sample:
            raise ValueError(f"sample {sample_index} comparison rank coverage is not {expected_modes_per_sample}")

        if (
            any(type(index) is not int or index not in right_clusters for index in unmatched_indices)
            or len(set(unmatched_indices)) != len(unmatched_indices)
            or set(unmatched_indices) != (set(right_clusters) - assigned_right)
        ):
            raise ValueError(f"sample {sample_index} unmatched right clusters do not cover candidate extras")
        candidate_count = inventory.get("right_mode_count")
        if type(candidate_count) is not int or candidate_count != sum(row["rank"] for row in right_clusters.values()):
            raise ValueError(f"sample {sample_index} right candidate count differs from the cluster inventory")
        sample_unmatched: list[dict[str, Any]] = []
        for cluster_index in unmatched_indices:
            cluster = right_clusters[cluster_index]
            entry = {
                "sample_index": sample_index,
                "right_cluster_index": cluster_index,
                "right_raw_mode_indices": list(cluster["raw_mode_indices"]),
                "rank": cluster["rank"],
            }
            sample_unmatched.append(entry)
            unmatched_right_clusters.append(entry)
            total_unmatched_right_modes += int(cluster["rank"])
        sample_error = max(
            (row["max_relative_change"] for row in sample_rows),
            default=math.inf,
        )
        per_sample.append({
            "sample_index": sample_index,
            "target_mode_count": expected_modes_per_sample,
            "matched_target_mode_count": len(matched_left_ids),
            "right_candidate_mode_count": candidate_count,
            "unmatched_right_cluster_count": len(sample_unmatched),
            "unmatched_right_mode_count": sum(int(row["rank"]) for row in sample_unmatched),
            "comparison_count": sum(int(row["rank"]) for row in sample_rows),
            "max_relative_change": sample_error,
        })
        total_left_modes += len(matched_left_ids)
        total_right_candidates += candidate_count

    expected_count = len(sample_indices) * expected_modes_per_sample
    if len(relative_changes) != expected_count or total_left_modes != expected_count:
        raise ValueError("field-matched frequency comparison does not cover the complete target inventory")
    maximum = max(relative_changes.values(), default=math.inf)
    reasons = []
    if maximum > CONVERGENCE_RELATIVE_TOLERANCE:
        reasons.append(
            f"field-matched frequency multiset change {maximum:.6g} exceeds "
            f"{CONVERGENCE_RELATIVE_TOLERANCE:.6g}"
        )
    return {
        "status": "fail" if reasons else "pass",
        "comparison_basis": "same_mesh_field_matched_frequency_multiset",
        "comparison_count": len(relative_changes),
        "expected_comparison_count": expected_count,
        "target_mode_count": total_left_modes,
        "right_candidate_mode_count": total_right_candidates,
        "unmatched_right_cluster_count": len(unmatched_right_clusters),
        "unmatched_right_mode_count": total_unmatched_right_modes,
        "unmatched_right_clusters": unmatched_right_clusters,
        "per_sample": per_sample,
        "comparisons": comparisons,
        "relative_changes": relative_changes,
        "max_relative_change": maximum,
        "tolerance": CONVERGENCE_RELATIVE_TOLERANCE,
        "member_identity": "not_asserted; degenerate clusters compare sorted real-frequency multisets",
        "reasons": reasons,
    }


def _cross_run_field_match_diagnostic(
    case_dir: Path,
    section: Mapping[str, Any],
    left: Mapping[str, Any],
    right: Mapping[str, Any],
    left_descriptor: object,
    right_descriptor: object,
    comparisons: list[Any],
    case: str,
    key: str,
) -> dict[str, Any]:
    """Replay hash-bound same-mesh field matching and mode-count frequency multisets."""
    supplied = section.get("cross_run_fields")
    if supplied is None:
        return _cross_run_field_not_verified("convergence section has no explicit cross_run_fields evidence")
    if not isinstance(supplied, Mapping) or set(supplied) != {
        "policy", "baseline_clusters", "check_clusters",
    }:
        return _cross_run_field_not_verified(
            "cross_run_fields must contain only policy, baseline_clusters, and check_clusters",
            status="fail",
        )

    policy = supplied.get("policy")
    if not isinstance(policy, Mapping) or set(policy) != {
        "overlap_floor", "ambiguity_tolerance", "degeneration_relative_tolerance",
    }:
        return _cross_run_field_not_verified(
            "cross_run_fields.policy is missing explicit matcher thresholds", status="fail",
        )
    floor = policy.get("overlap_floor")
    ambiguity = policy.get("ambiguity_tolerance")
    degeneration = policy.get("degeneration_relative_tolerance")
    if not all(_finite(value) for value in (floor, ambiguity, degeneration)) \
            or float(floor) <= 0.0 or float(floor) > 1.0 \
            or float(ambiguity) < 0.0 or float(degeneration) < 0.0:
        return _cross_run_field_not_verified(
            "cross_run_fields.policy thresholds are outside the matcher's explicit domain", status="fail",
        )
    normalized_policy = {
        "overlap_floor": float(floor),
        "ambiguity_tolerance": float(ambiguity),
        "degeneration_relative_tolerance": float(degeneration),
    }

    sample_indices = set(EXPECTED_CONTROL_SAMPLES if case in PATH_CASES else (0,))
    expected_per_sample = EXPECTED_TARGET_BANDS if case in PATH_CASES else 1
    expected_pairs = {
        (sample, band)
        for sample in sample_indices
        for band in range(expected_per_sample)
    }
    selected_raw: dict[int, list[int]] = {sample: [] for sample in sample_indices}
    selection_errors: list[str] = []
    observed_pairs: set[tuple[int, int]] = set()
    for index, comparison in enumerate(comparisons):
        if not isinstance(comparison, Mapping):
            selection_errors.append(f"comparison {index} is not an object")
            continue
        sample, band = comparison.get("sample_index"), comparison.get("branch_id")
        if type(sample) is not int or type(band) is not int:
            selection_errors.append(f"comparison {index} has no integer sample/selector")
            continue
        pair = (sample, band)
        if pair not in expected_pairs or pair in observed_pairs:
            selection_errors.append(f"comparison {index} is outside or duplicates the expected target inventory")
            continue
        observed_pairs.add(pair)
        try:
            selected_raw[sample].append(
                _cross_run_comparison_raw_mode(left, sample, band, "baseline")
            )
        except (ValueError, TypeError, KeyError, IndexError) as error:
            selection_errors.append(str(error))
    if observed_pairs != expected_pairs or any(
        len(raws) != expected_per_sample or len(set(raws)) != expected_per_sample
        for raws in selected_raw.values()
    ):
        selection_errors.append("baseline comparison selectors do not resolve to the complete unique target inventory")

    left_quality = left.get("_quality_admitted_mode_map")
    right_quality = right.get("_quality_admitted_mode_map")
    if not isinstance(left_quality, Mapping) or not isinstance(right_quality, Mapping):
        selection_errors.append("numeric bundle quality-admitted mode maps are unavailable")
        left_quality, right_quality = {}, {}
    left_selections = sorted(
        (sample, raw)
        for sample, raws in selected_raw.items()
        for raw in raws
        if (sample, raw) in left_quality
    )
    if len(left_selections) != sum(len(raws) for raws in selected_raw.values()):
        selection_errors.append("a selected baseline target is not quality-admitted with a positive published frequency")
    right_selections = sorted(
        (sample, raw)
        for sample in sample_indices
        for candidate_sample, raw in right_quality
        if candidate_sample == sample
    )

    def sample_counts(bundle: Mapping[str, Any], quality: Mapping[Any, Any], sample_index: int) -> dict[str, Any]:
        samples = bundle.get("spectrum", {}).get("samples") if isinstance(bundle.get("spectrum"), Mapping) else None
        matches = [item for item in samples or []
                   if isinstance(item, Mapping) and item.get("sample_index") == sample_index]
        published_modes = matches[0].get("modes") if len(matches) == 1 else None
        published_count = len(published_modes) if isinstance(published_modes, list) else 0
        quality_count = sum(1 for candidate_sample, _raw in quality if candidate_sample == sample_index)
        return {
            "published_mode_count": published_count,
            "quality_admitted_positive_frequency_mode_count": quality_count,
        }

    left_requested = _bundle_identity(left, "mode_count")
    right_requested = _bundle_identity(right, "mode_count")
    inventory = {
        "target_samples": sorted(sample_indices),
        "target_count_per_sample": expected_per_sample,
        "baseline_requested_mode_count": left_requested[0] if isinstance(left_requested, tuple) else None,
        "baseline_diagnostics_requested_mode_count": left_requested[1] if isinstance(left_requested, tuple) and len(left_requested) > 1 else None,
        "check_requested_mode_count": right_requested[0] if isinstance(right_requested, tuple) else None,
        "check_diagnostics_requested_mode_count": right_requested[1] if isinstance(right_requested, tuple) and len(right_requested) > 1 else None,
        "per_sample": [],
    }
    for sample in sorted(sample_indices):
        left_counts = sample_counts(left, left_quality, sample)
        right_counts = sample_counts(right, right_quality, sample)
        inventory["per_sample"].append({
            "sample_index": sample,
            "baseline_selected_target_count": len(selected_raw[sample]),
            "baseline_selected_quality_admitted_count": sum((sample, raw) in left_quality for raw in selected_raw[sample]),
            **{f"baseline_{name}": value for name, value in left_counts.items()},
            "check_candidate_count": right_counts["quality_admitted_positive_frequency_mode_count"],
            **{f"check_{name}": value for name, value in right_counts.items()},
        })

    if selection_errors:
        return _cross_run_field_not_verified(
            "; ".join(selection_errors), inventory=inventory, policy=normalized_policy, status="fail",
        )
    if not left_selections or not right_selections:
        return _cross_run_field_not_verified(
            "cross-run field selection produced an empty quality-admitted inventory",
            inventory=inventory, policy=normalized_policy, status="fail",
        )

    try:
        baseline_metadata_path, baseline_metadata_hash = _cross_run_bundle_artifact(left_descriptor, "metadata")
        baseline_spectrum_path, baseline_spectrum_hash = _cross_run_bundle_artifact(left_descriptor, "spectrum")
        check_metadata_path, check_metadata_hash = _cross_run_bundle_artifact(right_descriptor, "metadata")
        check_spectrum_path, check_spectrum_hash = _cross_run_bundle_artifact(right_descriptor, "spectrum")
        left_root_value = left_descriptor.get("root") if isinstance(left_descriptor, Mapping) else None
        right_root_value = right_descriptor.get("root") if isinstance(right_descriptor, Mapping) else None
        left_root = _safe_relative_path(case_dir, left_root_value, "cross_run_fields.baseline.root", [], directory=True)
        right_root = _safe_relative_path(case_dir, right_root_value, "cross_run_fields.check.root", [], directory=True)
        if left_root is None or right_root is None:
            raise ValueError("cross-run field bundle root is unavailable")
        expected_left_metadata = f"{str(left_root_value).rstrip('/')}/metadata.json"
        expected_right_metadata = f"{str(right_root_value).rstrip('/')}/metadata.json"
        if baseline_metadata_path != expected_left_metadata or check_metadata_path != expected_right_metadata:
            raise ValueError("load_tracking_fields requires the exact descriptor-bound root metadata.json")

        baseline_clusters = _cross_run_cluster_map(
            supplied["baseline_clusters"], sample_indices, "baseline_clusters",
        )
        check_clusters = _cross_run_cluster_map(
            supplied["check_clusters"], sample_indices, "check_clusters",
        )
        from comsol_tracking_fields import load_tracking_fields
        from comsol_cross_run_matching import match_cross_run_modes

        left_fields = load_tracking_fields(left_root, left_selections, phase_tolerance=MAX_PHASE_RESIDUAL)
        right_fields = load_tracking_fields(right_root, right_selections, phase_tolerance=MAX_PHASE_RESIDUAL)

        def bind_loaded_metadata_hash(context: Mapping[str, Any], expected_hash: str, label: str) -> None:
            file_hashes = context.get("file_hashes")
            if not isinstance(file_hashes, list):
                raise ValueError(f"{label} field loader did not return certificate file hashes")
            metadata_entries = [
                entry for entry in file_hashes
                if isinstance(entry, Mapping) and entry.get("path") == "metadata.json"
            ]
            if len(metadata_entries) != 1:
                raise ValueError(f"{label} field loader must return exactly one metadata.json hash")
            if metadata_entries[0].get("sha256") != f"sha256:{expected_hash}":
                raise ValueError(f"{label} field loader metadata hash differs from numeric bundle descriptor")

        bind_loaded_metadata_hash(left_fields, baseline_metadata_hash, "baseline")
        bind_loaded_metadata_hash(right_fields, check_metadata_hash, "check")

        def bind_loaded_modes(bundle: Mapping[str, Any], context: Mapping[str, Any], selected: list[tuple[int, int]], label: str) -> None:
            spectrum = bundle.get("spectrum")
            samples = spectrum.get("samples") if isinstance(spectrum, Mapping) else None
            if not isinstance(samples, list):
                raise ValueError(f"{label} hash-bound spectrum samples are unavailable")
            sample_map = {item.get("sample_index"): item for item in samples if isinstance(item, Mapping)}
            context_modes = context.get("modes")
            if not isinstance(context_modes, Mapping) or set(context_modes) != set(selected):
                raise ValueError(f"{label} loaded field identity set differs from its explicit selection")
            for sample_index, raw in selected:
                sample = sample_map.get(sample_index)
                modes = sample.get("modes") if isinstance(sample, Mapping) else None
                candidates = [item for item in modes or []
                              if isinstance(item, Mapping) and item.get("raw_mode_index") == raw]
                if len(candidates) != 1:
                    raise ValueError(f"{label} selected field is absent or duplicated in bound spectrum")
                spectrum_mode = candidates[0]
                loaded_mode = context_modes[(sample_index, raw)]
                if not _finite_positive(loaded_mode.get("frequency_real_hz")) \
                        or not _finite(loaded_mode.get("frequency_imag_hz")):
                    raise ValueError(f"{label} loaded field lacks finite complex frequency metadata")
                real = spectrum_mode.get("frequency_real_hz", spectrum_mode.get("frequency_hz"))
                imaginary = spectrum_mode.get("frequency_imag_hz")
                if not _finite_positive(real) or not _finite(imaginary) \
                        or abs(float(loaded_mode["frequency_real_hz"]) - float(real)) > 1.0e-9 * max(1.0, abs(float(real))) \
                        or abs(float(loaded_mode["frequency_imag_hz"]) - float(imaginary)) > 1.0e-9 * max(1.0, abs(float(imaginary))):
                    raise ValueError(f"{label} loaded field frequency differs from its quality-admitted bound spectrum")
                sample_k = sample.get("k_vector")
                loaded_k = loaded_mode.get("k_vector_rad_per_m")
                if not isinstance(sample_k, list) or len(sample_k) != 3 or not all(_finite(item) for item in sample_k) \
                        or not isinstance(loaded_k, (list, tuple)) or tuple(float(item) for item in sample_k) != tuple(float(item) for item in loaded_k):
                    raise ValueError(f"{label} loaded field signed k differs from its bound spectrum")

        bind_loaded_modes(left, left_fields, left_selections, "baseline")
        bind_loaded_modes(right, right_fields, right_selections, "check")
        match = match_cross_run_modes(
            left_fields,
            right_fields,
            left_clusters=baseline_clusters,
            right_clusters=check_clusters,
            overlap_floor=normalized_policy["overlap_floor"],
            ambiguity_tolerance=normalized_policy["ambiguity_tolerance"],
            degeneration_relative_tolerance=normalized_policy["degeneration_relative_tolerance"],
        )
        frequency_comparison = (
            _matched_frequency_multiset_comparison(
                match, left_fields, right_fields, sample_indices, expected_per_sample,
            )
            if key == "mode_count" else None
        )
        return {
            "status": match.get("status") if match.get("status") in {"pass", "not_verified", "fail"} else "fail",
            "diagnostic_only": True,
            "qualification": "NOT VERIFIED",
            "physical_identity_status": "not_verified",
            "policy": normalized_policy,
            "inventory": inventory,
            "spectrum_bindings": {
                "baseline": {"path": baseline_spectrum_path, "sha256": baseline_spectrum_hash},
                "check": {"path": check_spectrum_path, "sha256": check_spectrum_hash},
            },
            "field_match": match,
            "frequency_comparison": frequency_comparison,
            "reasons": list(match.get("reasons", [])) if isinstance(match.get("reasons"), list) else [],
        }
    except (OSError, ValueError, TypeError, KeyError, IndexError, OverflowError, RuntimeError, AttributeError) as error:
        message = str(error)
        status = "not_verified" if any(token in message.lower() for token in ("mesh", "metric", "topology", "signed k")) else "fail"
        return {
            "status": status,
            "diagnostic_only": True,
            "qualification": "NOT VERIFIED",
            "physical_identity_status": "not_verified",
            "policy": normalized_policy,
            "inventory": inventory,
            "spectrum_bindings": {
                "baseline": {"path": baseline_spectrum_path, "sha256": baseline_spectrum_hash}
                if "baseline_spectrum_path" in locals() else None,
                "check": {"path": check_spectrum_path, "sha256": check_spectrum_hash}
                if "check_spectrum_path" in locals() else None,
            },
            "field_match": None,
            "reasons": [f"cross-run field evidence could not be replayed: {message}"],
        }


def _validate_convergence_pair(
    case_dir: Path,
    evidence: Mapping[str, Any] | None,
    key: str,
    case: str,
    primary_metadata: Mapping[str, Any] | None,
    reasons: list[str],
    *,
    primary_bundle: Mapping[str, Any] | None = None,
) -> dict[str, Any]:
    reason_count = len(reasons)
    numeric_basis = (
        "same_mesh_field_matched_frequency_multiset"
        if key == "mode_count" else "legacy_run_local_branch_id"
    )
    convergence = evidence.get("convergence") if isinstance(evidence, Mapping) else None
    section = convergence.get(key) if isinstance(convergence, Mapping) else None
    if key == "airbox" and case == "c0":
        if isinstance(section, Mapping) and section.get("status") == "not_applicable" and isinstance(section.get("reason"), str) and section["reason"].strip():
            return _new_check(
                "not_applicable",
                numeric_status="not_applicable",
                physical_identity_status="not_applicable",
                reason=section["reason"],
            )
        reasons.append("c0 airbox convergence must be explicitly marked not_applicable with a reason")
        return _new_check(
            "missing",
            numeric_status="missing",
            numeric_basis=numeric_basis,
            physical_identity_status="not_verified",
            physical_identity_reason=_CROSS_RUN_IDENTITY_NOT_VERIFIED_REASON,
        )
    if not isinstance(section, Mapping):
        reasons.append(f"missing convergence.{key} evidence")
        return _new_check(
            "missing",
            numeric_status="missing",
            numeric_basis=numeric_basis,
            physical_identity_status="not_verified",
            physical_identity_reason=_CROSS_RUN_IDENTITY_NOT_VERIFIED_REASON,
        )
    if section.get("status") != "pass":
        reasons.append(f"convergence.{key} is not explicitly marked pass")
    runs = section.get("runs")
    if not isinstance(runs, Mapping):
        reasons.append(f"convergence.{key} is missing numeric run bundles")
        return _new_check(
            "missing",
            numeric_status="missing",
            numeric_basis=numeric_basis,
            physical_identity_status="not_verified",
            physical_identity_reason=_CROSS_RUN_IDENTITY_NOT_VERIFIED_REASON,
        )
    left_name, right_name = (("coarse", "fine") if key in {"mesh", "airbox"} else ("baseline", "check"))
    left = _load_numeric_bundle(case_dir, runs.get(left_name), f"convergence.{key}.{left_name}", reasons, require_demag=case in PATH_CASES)
    right = _load_numeric_bundle(case_dir, runs.get(right_name), f"convergence.{key}.{right_name}", reasons, require_demag=case in PATH_CASES)
    if left is None or right is None:
        return _new_check(
            "fail",
            numeric_status="fail",
            numeric_basis=numeric_basis,
            physical_identity_status="not_verified",
            physical_identity_reason=_CROSS_RUN_IDENTITY_NOT_VERIFIED_REASON,
        )
    _validate_convergence_coverage(left, case, f"convergence.{key}.{left_name}", reasons)
    _validate_convergence_coverage(right, case, f"convergence.{key}.{right_name}", reasons)
    _validate_convergence_path(left, primary_bundle, f"convergence.{key}.{left_name}", reasons)
    _validate_convergence_path(right, primary_bundle, f"convergence.{key}.{right_name}", reasons)
    if key in {"mesh", "airbox"}:
        left_identity = _bundle_identity(left, key)
        right_identity = _bundle_identity(right, key)
        if left_identity is None or right_identity is None:
            reasons.append(f"convergence.{key} native metadata does not expose the varied {key} identity")
        elif left_identity == right_identity:
            reasons.append(f"convergence.{key} runs have identical {key} identities")
        elif key == "mesh":
            left_hmax = left_identity[1] if isinstance(left_identity, tuple) else None
            right_hmax = right_identity[1] if isinstance(right_identity, tuple) else None
            if not _finite_positive(left_hmax) or not _finite_positive(right_hmax) or not float(right_hmax) < float(left_hmax):
                reasons.append("convergence.mesh fine run does not prove a smaller resolved hmax")
        elif key == "airbox":
            if not _finite_positive(left_identity) or not _finite_positive(right_identity) or not float(right_identity) > float(left_identity):
                reasons.append("convergence.airbox fine run does not prove a larger resolved airbox")
    if primary_metadata is None:
        reasons.append(f"convergence.{key} cannot bind comparison runs to the primary native metadata")
    else:
        primary_signature = _backend_signature(primary_metadata, vary=key)
        left_metadata = left.get("metadata")
        right_metadata = right.get("metadata")
        left_signature = _backend_signature(left_metadata, vary=key) if isinstance(left_metadata, Mapping) else None
        right_signature = _backend_signature(right_metadata, vary=key) if isinstance(right_metadata, Mapping) else None
        if primary_signature is None or left_signature != primary_signature or right_signature != primary_signature:
            reasons.append(f"convergence.{key} runs do not hold the resolved FEM physics inputs fixed")
    if key == "mode_count":
        if section.get("baseline_requested_modes") != 24 or section.get("check_requested_modes") != 48:
            reasons.append("mode-count convergence must compare requested modes 24 against 48")
        for name, bundle, expected in ((left_name, left, 24), (right_name, right, 48)):
            actual = _bundle_identity(bundle, "mode_count")
            actual_count = actual[0] if isinstance(actual, tuple) else None
            diagnostics_count = actual[1] if isinstance(actual, tuple) else None
            if actual_count != expected or diagnostics_count != expected:
                reasons.append(f"convergence.mode_count.{name} resolved requested mode count is {(actual_count, diagnostics_count)!r}, expected {expected}")
    comparisons = section.get("comparisons")
    if not isinstance(comparisons, list):
        reasons.append(f"convergence.{key}.comparisons is missing")
        return _new_check(
            "fail",
            numeric_status="fail",
            numeric_basis=numeric_basis,
            physical_identity_status="not_verified",
            physical_identity_reason=_CROSS_RUN_IDENTITY_NOT_VERIFIED_REASON,
        )
    expected_pairs = {(sample, band) for sample in (EXPECTED_CONTROL_SAMPLES if case in PATH_CASES else (0,)) for band in range(EXPECTED_TARGET_BANDS if case in PATH_CASES else 1)}
    observed_pairs: set[tuple[int, int]] = set()
    errors: list[float] = []
    changes: dict[str, float] = {}
    legacy_rows: list[dict[str, Any]] = []
    legacy_changes: dict[str, float] = {}
    legacy_errors: list[float] = []
    legacy_primary_changes: dict[str, float] = {}
    legacy_primary_errors: list[float] = []
    legacy_check_primary_changes: dict[str, float] = {}
    legacy_check_primary_errors: list[float] = []
    is_mode_count = key == "mode_count"
    for index, comparison in enumerate(comparisons):
        if not isinstance(comparison, Mapping):
            reasons.append(f"convergence.{key} comparison {index} is not an object")
            continue
        sample = comparison.get("sample_index")
        band = comparison.get("branch_id")
        if not isinstance(sample, int) or isinstance(sample, bool) or not isinstance(band, int) or isinstance(band, bool):
            reasons.append(f"convergence.{key} comparison {index} lacks integer sample_index/branch_id")
            continue
        pair = (sample, band)
        if pair in observed_pairs:
            reasons.append(f"convergence.{key} comparison {index} duplicates sample/band pair {pair}")
            continue
        observed_pairs.add(pair)

        if is_mode_count:
            baseline_reasons: list[str] = []
            baseline_frequency, baseline_k = _bundle_observation(
                left, sample, band, f"convergence.{key}.{left_name}", baseline_reasons,
            )
            if baseline_frequency is None or baseline_k is None:
                reasons.extend(baseline_reasons)
                continue

            check_reasons: list[str] = []
            check_frequency, check_k = _bundle_observation(
                right, sample, band, f"convergence.{key}.{right_name}", check_reasons,
            )
            if check_k is None:
                reasons.extend(reason for reason in check_reasons if "k_vector" in reason)

            primary_frequency = None
            primary_k = None
            if primary_bundle is not None:
                primary_reasons: list[str] = []
                primary_frequency, primary_k = _bundle_observation(
                    primary_bundle, sample, band, f"convergence.{key}.primary", primary_reasons,
                )
                if primary_k is None:
                    reasons.extend(reason for reason in primary_reasons if "k_vector" in reason)
                elif any(
                    abs(a - b) > 1.0e-8 * max(1.0, abs(a), abs(b))
                    for a, b in zip(primary_k, baseline_k)
                ) or (check_k is not None and any(
                    abs(a - b) > 1.0e-8 * max(1.0, abs(a), abs(b))
                    for a, b in zip(primary_k, check_k)
                )):
                    reasons.append(
                        f"convergence.{key} comparison {index} does not use the primary k vector"
                    )
            if check_k is not None and any(
                abs(a - b) > 1.0e-8 * max(1.0, abs(a), abs(b))
                for a, b in zip(baseline_k, check_k)
            ):
                reasons.append(f"convergence.{key} comparison {index} uses different k vectors")

            legacy_error = None
            if check_frequency is not None:
                legacy_error = _relative_error(baseline_frequency, check_frequency)
                if math.isfinite(legacy_error):
                    legacy_errors.append(legacy_error)
                    legacy_changes[f"{sample}:{band}"] = legacy_error
            primary_error = (
                _relative_error(baseline_frequency, primary_frequency)
                if primary_frequency is not None else None
            )
            if primary_error is not None and math.isfinite(primary_error):
                legacy_primary_errors.append(primary_error)
                legacy_primary_changes[f"{sample}:{band}"] = primary_error
            check_primary_error = (
                _relative_error(check_frequency, primary_frequency)
                if check_frequency is not None and primary_frequency is not None else None
            )
            if check_primary_error is not None and math.isfinite(check_primary_error):
                legacy_check_primary_errors.append(check_primary_error)
                legacy_check_primary_changes[f"{sample}:{band}"] = check_primary_error
            legacy_rows.append({
                "basis": "legacy_run_local_branch_id",
                "sample_index": sample,
                "run_local_branch_ids": {
                    "baseline": band,
                    "check": band,
                    "primary": band if primary_bundle is not None else None,
                },
                "baseline_frequency_real_hz": baseline_frequency,
                "check_frequency_real_hz": check_frequency,
                "primary_frequency_real_hz": primary_frequency,
                "baseline_to_check_relative_change": legacy_error,
                "baseline_to_primary_relative_change": primary_error,
                "check_to_primary_relative_change": check_primary_error,
                "check_branch_observation_reasons": check_reasons,
            })
            continue

        coarse, coarse_k = _bundle_observation(left, sample, band, f"convergence.{key}.coarse", reasons)
        fine, fine_k = _bundle_observation(right, sample, band, f"convergence.{key}.fine", reasons)
        if coarse is None or fine is None or coarse_k is None or fine_k is None:
            continue
        # Mesh/airbox legacy convergence keeps its existing run-local branch-ID semantics.
        # An airbox sweep intentionally changes the finite-boundary problem.
        if primary_bundle is not None and key != "airbox":
            primary, primary_k = _bundle_observation(
                primary_bundle,
                sample,
                band,
                f"convergence.{key}.primary",
                reasons,
            )
            if primary is not None and primary_k is not None:
                if any(
                    abs(a - b) > 1.0e-8 * max(1.0, abs(a), abs(b))
                    for a, b in zip(primary_k, coarse_k)
                ) or any(
                    abs(a - b) > 1.0e-8 * max(1.0, abs(a), abs(b))
                    for a, b in zip(primary_k, fine_k)
                ):
                    reasons.append(
                        f"convergence.{key} comparison {index} does not use the primary k vector"
                    )
                for run_name, observed in (("coarse", coarse), ("fine", fine)):
                    primary_error = _relative_error(observed, primary)
                    if primary_error > CONVERGENCE_RELATIVE_TOLERANCE:
                        reasons.append(
                            f"convergence.{key}.{run_name} comparison {index} differs from the primary numeric spectrum by {primary_error:.6g}"
                        )
        if any(abs(a - b) > 1.0e-8 * max(1.0, abs(a), abs(b)) for a, b in zip(coarse_k, fine_k)):
            reasons.append(f"convergence.{key} comparison {index} uses different k vectors")
        error = _relative_error(coarse, fine)
        errors.append(error)
        changes[f"{sample}:{band}"] = error
        tolerance = AIRBOX_CONVERGENCE_RELATIVE_TOLERANCE if key == "airbox" else CONVERGENCE_RELATIVE_TOLERANCE
        if error > tolerance:
            reasons.append(f"convergence.{key} comparison {index} change {error:.6g} exceeds {tolerance:.6g}")

    missing = sorted(expected_pairs - observed_pairs)
    if missing:
        reasons.append(f"convergence.{key} is missing {len(missing)} required sample/band comparisons")
    structural_reasons = list(reasons[reason_count:])

    cross_run_field_match = _cross_run_field_match_diagnostic(
        case_dir,
        section,
        left,
        right,
        runs.get(left_name),
        runs.get(right_name),
        comparisons,
        case,
        key,
    )
    frequency_comparison = cross_run_field_match.get("frequency_comparison")
    if is_mode_count and isinstance(frequency_comparison, Mapping):
        matched_reasons = frequency_comparison.get("reasons")
        if isinstance(matched_reasons, list):
            reasons.extend(str(reason) for reason in matched_reasons)

    if is_mode_count:
        matched_changes = (
            dict(frequency_comparison.get("relative_changes", {}))
            if isinstance(frequency_comparison, Mapping)
            and isinstance(frequency_comparison.get("relative_changes"), Mapping)
            else {}
        )
        matched_errors = list(matched_changes.values())
        maximum = max(matched_errors, default=math.inf)
        structural_failure = bool(structural_reasons) or bool(missing)
        match_status = cross_run_field_match.get("status")
        frequency_status = frequency_comparison.get("status") if isinstance(frequency_comparison, Mapping) else None
        if structural_failure or match_status == "fail" or frequency_status == "fail":
            numeric_status = "fail"
        elif match_status == "pass" and frequency_status == "pass":
            numeric_status = "pass"
        else:
            numeric_status = "not_verified"
        reported_changes = matched_changes
        reported_count = len(matched_changes)
        numeric_reasons = structural_reasons + (
            list(frequency_comparison.get("reasons", []))
            if isinstance(frequency_comparison, Mapping)
            else list(cross_run_field_match.get("reasons", []))
        )
        comparison_reference = "same_mesh_field_matched_frequency_multiset"
        numeric_basis = "same_mesh_field_matched_frequency_multiset"
    else:
        maximum = max(errors, default=math.inf)
        numeric_status = (
            "pass"
            if len(reasons) == reason_count
            and section.get("status") == "pass"
            and not missing
            and errors
            and maximum <= (AIRBOX_CONVERGENCE_RELATIVE_TOLERANCE if key == "airbox" else CONVERGENCE_RELATIVE_TOLERANCE)
            else "fail"
        )
        reported_changes = changes
        reported_count = len(comparisons)
        numeric_reasons = []
        comparison_reference = "adjacent_airbox_boundary_sweep" if key == "airbox" else "primary_same_physics"
        numeric_basis = "legacy_run_local_branch_id"

    physical_identity_status = "not_verified"
    status = numeric_status if numeric_status != "pass" else physical_identity_status
    return _new_check(
        status,
        numeric_status=numeric_status,
        numeric_basis=numeric_basis,
        numeric_reasons=numeric_reasons,
        physical_identity_status=physical_identity_status,
        physical_identity_reason=_CROSS_RUN_IDENTITY_NOT_VERIFIED_REASON,
        cross_run_field_match=cross_run_field_match,
        frequency_comparison=frequency_comparison if is_mode_count else None,
        relative_changes=reported_changes,
        comparison_count=reported_count,
        expected_comparison_count=len(expected_pairs),
        max_relative_change=maximum if math.isfinite(maximum) else None,
        tolerance=(AIRBOX_CONVERGENCE_RELATIVE_TOLERANCE if key == "airbox" else CONVERGENCE_RELATIVE_TOLERANCE),
        comparison_reference=comparison_reference,
        legacy_run_local_comparisons=legacy_rows if is_mode_count else None,
        legacy_run_local_relative_changes=legacy_changes if is_mode_count else None,
        legacy_run_local_max_relative_change=(
            max(legacy_errors, default=None) if is_mode_count else None
        ),
        legacy_run_local_primary_relative_changes=(
            legacy_primary_changes if is_mode_count else None
        ),
        legacy_run_local_primary_max_relative_change=(
            max(legacy_primary_errors, default=None) if is_mode_count else None
        ),
        legacy_run_local_check_to_primary_relative_changes=(
            legacy_check_primary_changes if is_mode_count else None
        ),
        legacy_run_local_check_to_primary_max_relative_change=(
            max(legacy_check_primary_errors, default=None) if is_mode_count else None
        ),
        legacy_comparison_count=len(legacy_rows) if is_mode_count else None,
    )


def _validate_convergence(
    case_dir: Path,
    evidence: Mapping[str, Any] | None,
    key: str,
    case: str,
    primary_metadata: Mapping[str, Any] | None,
    reasons: list[str],
    *,
    primary_bundle: Mapping[str, Any] | None = None,
) -> dict[str, Any]:
    """Require three resolved levels and measure both adjacent increments."""
    if key == "mode_count" or (key == "airbox" and case == "c0"):
        return _validate_convergence_pair(
            case_dir, evidence, key, case, primary_metadata, reasons,
            primary_bundle=primary_bundle,
        )
    convergence = evidence.get("convergence") if isinstance(evidence, Mapping) else None
    section = convergence.get(key) if isinstance(convergence, Mapping) else None
    runs = section.get("runs") if isinstance(section, Mapping) else None
    if not isinstance(runs, Mapping) or any(not isinstance(runs.get(name), Mapping) for name in ("coarse", "medium", "fine")):
        reasons.append(f"missing convergence.{key} three-level evidence: coarse, medium, fine numeric bundles are required")
        return _new_check(
            "fail",
            numeric_status="fail",
            numeric_basis="legacy_run_local_branch_id",
            physical_identity_status="not_verified",
            physical_identity_reason=_CROSS_RUN_IDENTITY_NOT_VERIFIED_REASON,
            required_level_count=3,
        )
    initial_reason_count = len(reasons)
    checks = []
    for left_name, right_name in (("coarse", "medium"), ("medium", "fine")):
        pair_section = dict(section)
        pair_section["runs"] = {"coarse": runs[left_name], "fine": runs[right_name]}
        pair_evidence = dict(evidence)
        pair_evidence["convergence"] = {**convergence, key: pair_section}
        check = _validate_convergence_pair(
            case_dir, pair_evidence, key, case, primary_metadata, reasons,
            primary_bundle=primary_bundle,
        )
        check["levels"] = [left_name, right_name]
        checks.append(check)
    first = checks[0].get("relative_changes", {})
    second = checks[1].get("relative_changes", {})
    # This small dimensionless margin avoids treating roundoff-sized variation
    # as divergence. It is not an estimate of continuum or analytic-model error.
    trend_margin = 1.0e-8
    for pair in sorted(first.keys() & second.keys()):
        if second[pair] > first[pair] + trend_margin:
            reasons.append(f"convergence.{key} sample/band {pair} increments grow from {first[pair]:.6g} to {second[pair]:.6g}")
    numeric_status = (
        "pass"
        if len(reasons) == initial_reason_count
        and all(check.get("numeric_status") == "pass" for check in checks)
        else "fail"
    )
    physical_identity_status = (
        "pass"
        if all(check.get("physical_identity_status") == "pass" for check in checks)
        else "not_verified"
    )
    status = numeric_status if numeric_status != "pass" else physical_identity_status
    return _new_check(
        status,
        numeric_status=numeric_status,
        numeric_basis="legacy_run_local_branch_id",
        physical_identity_status=physical_identity_status,
        physical_identity_reason=_CROSS_RUN_IDENTITY_NOT_VERIFIED_REASON,
        required_level_count=3,
        adjacent_comparisons=checks,
        trend_margin=trend_margin,
        continuum_error_estimate=None,
    )


def _validate_evidence_binding(
    case_dir: Path,
    evidence: Mapping[str, Any] | None,
    artifacts: Mapping[Path, Mapping[str, Any]],
    case: str,
    reasons: list[str],
) -> dict[str, Any]:
    if evidence is None:
        reasons.append(f"missing scientific evidence bundle: {EVIDENCE_RELATIVE_PATH.as_posix()}")
        return _new_check("missing", path=EVIDENCE_RELATIVE_PATH.as_posix())
    reason_start = len(reasons)
    if evidence.get("schema_version") != EVIDENCE_SCHEMA:
        reasons.append("scientific evidence bundle has an unsupported schema_version")
    if evidence.get("case_id") != case:
        reasons.append("scientific evidence bundle case_id does not match the output directory")
    numeric = evidence.get("numeric_run")
    if not isinstance(numeric, Mapping):
        reasons.append("scientific evidence is missing numeric_run provenance")
    else:
        if numeric.get("frequency_source") not in {NUMERIC_FREQUENCY_SOURCE, "native_solver_attested"}:
            reasons.append("scientific evidence does not identify the native numeric FEM solver as frequency source")
        if numeric.get("analytic_solver_used_for_frequencies") is not False:
            reasons.append("scientific evidence does not prove that the analytic solver was excluded from FEM frequencies")
        if case in {"c1", "a1"} and numeric.get("dynamic_demag_operator_source") != "numeric_modal_solver":
            reasons.append("scientific evidence does not identify numeric_modal_solver as dynamic-demag source")
        if case == "c0" and numeric.get("dynamic_demag_operator_source") is not None:
            reasons.append("C0 scientific evidence contradicts the disabled dynamic-demagnetization contract")
    bindings = evidence.get("artifact_bindings")
    if not isinstance(bindings, Mapping):
        reasons.append("scientific evidence is missing artifact_bindings")
    else:
        expected_keys = {
            "metadata.json": "metadata_sha256",
            "eigen/spectrum.v2.json": "spectrum_v2_sha256",
            "eigen/branches.v2.json": "branches_v2_sha256",
            "eigen/dispersion.csv": "dispersion_csv_sha256",
            "frequency_domain/manifest.v1.json": "manifest_sha256",
            "eigen/diagnostics/solver.v1.json": "solver_diagnostics_sha256",
        }
        for relative, key in expected_keys.items():
            actual = artifacts.get(Path(relative), {}).get("sha256")
            if bindings.get(key) != actual:
                reasons.append(f"scientific evidence binding does not match current {relative}")
    return _new_check("pass" if len(reasons) == reason_start else "fail", path=EVIDENCE_RELATIVE_PATH.as_posix())


def _validate_a1_comsol_reference(
    case_dir: Path,
    evidence: Mapping[str, Any] | None,
    parameters: Mapping[str, Any],
    sample_map: Mapping[int, Mapping[str, Any]],
    reasons: list[str],
) -> dict[str, Any]:
    """Recompute A1 frequency evidence without pretending to verify COMSOL physics.

    Hash binding and numerical agreement are necessary, but do not prove the
    external operator/equilibrium/phase equivalence. That verifier is pending.
    """
    from compare_comsol_a1_frequency_reference import read_reference

    local_reasons: list[str] = []
    pending: list[str] = []
    schema = "fullmag.comsol-a1-reference.v1"
    policy = "lowest_positive_frequency_multiset_at_each_k"
    config = parameters.get("external_frequency_comparison")
    threshold = None
    if not isinstance(config, Mapping):
        pending.append("A1 COMSOL comparison threshold/configuration is missing")
    else:
        if config.get("policy") != policy or type(config.get("target_modes_per_sample")) is not int \
                or config.get("target_modes_per_sample") != EXPECTED_TARGET_BANDS:
            local_reasons.append("A1 COMSOL comparison requires the canonical policy and eight modes per sample")
        value = config.get("max_relative_error")
        try:
            valid_threshold = _finite_positive(value)
        except (OverflowError, ValueError):
            valid_threshold = False
        if value is None:
            pending.append("A1 COMSOL max_relative_error is unset; no comparison tolerance is assumed")
        elif not valid_threshold:
            local_reasons.append("A1 COMSOL max_relative_error must be finite, positive and non-boolean")
        else:
            threshold = float(value)

    descriptor = evidence.get("external_frequency_reference") if isinstance(evidence, Mapping) else None
    manifest_path = None
    if not isinstance(descriptor, Mapping):
        pending.append("A1 requires hash-bound external_frequency_reference evidence")
    elif descriptor.get("schema_version") != schema:
        local_reasons.append("A1 COMSOL reference descriptor has an unsupported schema_version")
    else:
        manifest_path = _safe_relative_path(
            case_dir, descriptor.get("manifest_path"), "A1 COMSOL reference manifest", local_reasons,
        )

    def bound_hash(path: Path, declared: object, label: str) -> bool:
        if not isinstance(declared, str) or len(declared) != 64 \
                or any(character not in "0123456789abcdef" for character in declared):
            local_reasons.append(f"{label} requires a lowercase SHA256 digest")
            return False
        try:
            actual = _sha256(path)
        except OSError as error:
            local_reasons.append(f"{label} cannot be read: {error}")
            return False
        if actual != declared:
            local_reasons.append(f"{label} SHA256 does not match the current artifact")
            return False
        return True

    manifest: Mapping[str, Any] = {}
    manifest_bound = False
    if manifest_path is not None and bound_hash(
            manifest_path, descriptor.get("manifest_sha256"), "A1 COMSOL reference manifest"):
        manifest_bound = True
        loaded, error = _load_json(manifest_path)
        if error:
            local_reasons.append(error)
        elif not isinstance(loaded, Mapping) or loaded.get("schema_version") != schema:
            local_reasons.append("A1 COMSOL reference manifest has an unsupported schema_version")
        else:
            manifest = loaded
    required_artifacts = (
        "frequency_csv", "original_export", "model_mph", "resolved_model",
        "execution_provenance", "equilibrium", "boundary_phase", "lowest_mode_selection",
    )
    paths: dict[str, Path] = {}
    artifact_hashes: dict[str, str] = {}
    if manifest:
        artifacts = manifest.get("artifacts")
        if not isinstance(artifacts, Mapping) or set(artifacts) != set(required_artifacts):
            local_reasons.append("A1 COMSOL manifest requires the exact external artifact set")
        if isinstance(artifacts, Mapping):
            for key in required_artifacts:
                record = artifacts.get(key)
                if not isinstance(record, Mapping):
                    local_reasons.append(f"A1 COMSOL {key} artifact descriptor is missing")
                    continue
                path = _safe_relative_path(case_dir, record.get("path"), f"A1 COMSOL {key}", local_reasons)
                if path is not None and bound_hash(path, record.get("sha256"), f"A1 COMSOL {key}"):
                    paths[key] = path
                    artifact_hashes[key] = record["sha256"]

    reference: dict[int, list[float]] = {}
    if "frequency_csv" in paths:
        try:
            reference = read_reference(paths["frequency_csv"])
            if any(not _finite_positive(frequency) for modes in reference.values() for frequency in modes):
                raise ValueError("COMSOL converted frequencies must be finite and positive")
        except (OSError, UnicodeError, ValueError, csv.Error, OverflowError) as error:
            local_reasons.append(f"A1 COMSOL frequency CSV is invalid: {error}")
            reference = {}
    expected_path, _path_check, path_reasons = _canonical_path_rows(CANONICAL_KPATH)
    local_reasons.extend(path_reasons)
    if any(type(index) is not int for index in sample_map) or set(sample_map) != set(range(EXPECTED_PATH_SAMPLE_COUNT)):
        local_reasons.append("A1 COMSOL comparison requires all 61 native spectrum samples")
    pairs: list[dict[str, Any]] = []
    for index in range(EXPECTED_PATH_SAMPLE_COUNT):
        sample = sample_map.get(index)
        if not isinstance(sample, Mapping) or type(sample.get("sample_index")) is not int or sample.get("sample_index") != index:
            local_reasons.append(f"A1 COMSOL native sample {index} is missing or has inconsistent identity")
            continue
        vector = sample.get("k_vector")
        expected = expected_path.get(index)
        if not isinstance(vector, list) or len(vector) != 3 or not all(_finite(value) for value in vector) \
                or expected is None or any(abs(float(value) - wanted) > 1.0e-8 * max(1.0, abs(wanted))
                                          for value, wanted in zip(vector, expected)):
            local_reasons.append(f"A1 COMSOL native sample {index} does not match canonical k")
            continue
        modes = sample.get("modes")
        if not isinstance(modes, list):
            local_reasons.append(f"A1 COMSOL native sample {index} has no mode array")
            continue
        numeric: list[tuple[float, int]] = []
        raw_ids: set[int] = set()
        invalid = False
        for mode in modes:
            if not isinstance(mode, Mapping):
                invalid = True
                continue
            raw = mode.get("raw_mode_index", mode.get("index"))
            frequency = mode.get("frequency_real_hz", mode.get("frequency_hz"))
            if type(raw) is not int or raw < 0 or raw in raw_ids or not _finite(frequency):
                invalid = True
                continue
            raw_ids.add(raw)
            if float(frequency) > 0.0:
                numeric.append((float(frequency), raw))
        if invalid or len(numeric) < EXPECTED_TARGET_BANDS:
            local_reasons.append(f"A1 COMSOL native sample {index} requires eight finite positive modes with unique raw IDs")
            continue
        if index not in reference:
            continue
        # Sorting preserves multiplicity; never infer physical band identity or
        # choose a better matching subset of the reference spectrum.
        for rank, (frequency, raw) in enumerate(sorted(numeric)[:EXPECTED_TARGET_BANDS], 1):
            frequency_reference = reference[index][rank - 1]
            relative_error = abs(frequency - frequency_reference) / frequency_reference
            passed = math.isfinite(relative_error) and threshold is not None and relative_error <= threshold
            pairs.append({
                "sample_index": index, "frequency_order": rank, "raw_mode_index": raw,
                "numeric_frequency_hz": frequency, "reference_frequency_hz": frequency_reference,
                "absolute_difference_hz": abs(frequency - frequency_reference),
                "relative_error": relative_error if math.isfinite(relative_error) else None,
                "within_threshold": passed if threshold is not None else None,
            })
            if not math.isfinite(relative_error) or (threshold is not None and not passed):
                local_reasons.append(f"A1 COMSOL sample {index} rank {rank} exceeds max_relative_error")
    expected_pairs = EXPECTED_PATH_SAMPLE_COUNT * EXPECTED_TARGET_BANDS
    if reference and len(pairs) != expected_pairs:
        local_reasons.append(f"A1 COMSOL comparison requires all {expected_pairs} frequency pairs")
    # Recapture after parsing/comparison so changed inputs cannot yield a bound
    # comparison verdict. This detects endpoint changes, not an atomic snapshot
    # or a transient replacement restored between the two observations.
    if "frequency_csv" in paths and not bound_hash(
            paths["frequency_csv"], artifact_hashes["frequency_csv"], "A1 COMSOL frequency_csv after comparison"):
        artifact_hashes.pop("frequency_csv", None)
    if manifest_bound:
        manifest_bound = bound_hash(
            manifest_path, descriptor.get("manifest_sha256"), "A1 COMSOL reference manifest after comparison")
    pending.append("A1 COMSOL external operator/equilibrium/phase equivalence verifier is not implemented; "
                   "hashes, frequency agreement and declared verified/pass statuses cannot establish equivalence")
    reasons.extend(local_reasons + pending)
    finite_errors = [pair["relative_error"] for pair in pairs if pair["relative_error"] is not None]
    comparison_pass = len(pairs) == expected_pairs and threshold is not None and all(
        pair["within_threshold"] is True for pair in pairs
    )
    return _new_check(
        "fail" if local_reasons else "not_verified", qualification="NOT VERIFIED",
        comparison_policy=policy, max_relative_error=threshold,
        required_sample_count=EXPECTED_PATH_SAMPLE_COUNT, required_modes_per_sample=EXPECTED_TARGET_BANDS,
        expected_pair_count=expected_pairs, compared_pair_count=len(pairs), pairs=pairs,
        measured_max_relative_error=max(finite_errors) if finite_errors else None,
        frequency_comparison_status="pass" if comparison_pass and not local_reasons else
            ("fail" if local_reasons else "not_verified"),
        external_equivalence_status="not_verified_verifier_unavailable",
        binding_observation="before_and_after_comparison_hash_checks_no_atomic_snapshot",
        external_reference_manifest_sha256=descriptor.get("manifest_sha256") if manifest_bound else None,
        external_artifact_hashes=artifact_hashes, reasons=local_reasons + pending,
    )

def validate_case(
    case_dir: Path,
    case: str,
    *,
    parameters_path: Path,
    kpath_path: Path | None = None,
    bundle_reader: ArtifactBundleReader | None = None,
) -> dict[str, Any]:
    """Validate one numeric case and return a JSON-serializable gate report."""

    if case not in EXPECTED_CASES:
        raise ScientificGateError(f"unsupported benchmark case: {case}")
    reasons: list[str] = []
    generation_capture_error: OSError | ValueError | None = None
    if bundle_reader is None:
        try:
            bundle_reader = ArtifactBundleReader(case_dir)
        except (OSError, ValueError) as error:
            generation_capture_error = error
            reasons.append(f"primary artifact generation capture failed: {error}")
    elif bundle_reader.root != Path(case_dir).absolute():
        raise ScientificGateError("shared artifact reader belongs to a different case output directory")
    artifacts, artifact_reasons = _artifact_map(
        case_dir,
        bundle_reader=bundle_reader,
        generation_capture_error=generation_capture_error,
    )
    reasons.extend(artifact_reasons)
    parameters, parameter_reasons = _load_parameters(parameters_path)
    reasons.extend(parameter_reasons)
    expected_path: dict[int, tuple[float, float, float]] = {}
    if kpath_path is None:
        kpath_path = parameters_path.parent / "kpath.csv"
    canonical_path_check = _new_check("not_applicable")
    if case in PATH_CASES:
        expected_path, canonical_path_check, path_reasons = _canonical_path_rows(kpath_path)
        reasons.extend(path_reasons)
    spectrum: dict[str, Any] = {}
    branches: dict[str, Any] = {}
    manifest: dict[str, Any] = {}
    metadata: dict[str, Any] = {}
    diagnostics: dict[str, Any] = {}
    if bundle_reader is not None:
        if Path("metadata.json") in artifacts:
            metadata = _read_captured_json(bundle_reader, Path("metadata.json"), reasons) or {}
        if Path("eigen/spectrum.v2.json") in artifacts:
            spectrum = _read_captured_json(bundle_reader, Path("eigen/spectrum.v2.json"), reasons) or {}
        if Path("eigen/branches.v2.json") in artifacts:
            branches = _read_captured_json(bundle_reader, Path("eigen/branches.v2.json"), reasons) or {}
        if Path("frequency_domain/manifest.v1.json") in artifacts:
            manifest = _read_captured_json(bundle_reader, Path("frequency_domain/manifest.v1.json"), reasons) or {}
        if Path("eigen/diagnostics/solver.v1.json") in artifacts:
            diagnostics = _read_captured_json(
                bundle_reader, Path("eigen/diagnostics/solver.v1.json"), reasons,
            ) or {}
    _validate_payload_schemas(
        {"spectrum": spectrum, "branches": branches, "manifest": manifest}, "primary", reasons,
    )
    primary_search_check = _validate_primary_search_parameters(
        metadata, diagnostics, case, parameters or {}, reasons,
    )
    primary_window_check = _validate_primary_window_completeness(
        diagnostics, spectrum, case, reasons,
        requested_mode_count=primary_search_check.get("requested_mode_count"),
    )
    sample_map: dict[int, dict[str, Any]] = {}
    mode_map: dict[tuple[int, int], float] = {}
    quality_mode_map: dict[tuple[int, int], float] = {}
    if spectrum:
        sample_map, mode_map, quality_mode_map = _validate_spectrum(spectrum, case, expected_path, reasons)
    tracking_input_hashes = (
        _tracking_input_hashes(case_dir, artifacts, mode_map, bundle_reader=bundle_reader)
        if case in PATH_CASES and bundle_reader is not None else {}
    )
    selected_branches: list[dict[str, Any]] = []
    branch_check = _new_check("missing")
    if branches:
        selected_branches, branch_check = _validate_branches(
            branches, case, mode_map, reasons,
            quality_mode_map=quality_mode_map,
        )
    csv_check = _new_check("missing")
    if Path("eigen/dispersion.csv") in artifacts:
        csv_check = _validate_dispersion_csv(
            case_dir / "eigen/dispersion.csv",
            case,
            expected_path,
            sample_map,
            mode_map,
            selected_branches,
            reasons,
            bundle_reader=bundle_reader,
        )
    evidence: dict[str, Any] | None = None
    evidence_sha256: str | None = None
    evidence_byte_length: int | None = None
    evidence_in_generation = bool(
        bundle_reader is not None
        and bundle_reader.generation is not None
        and EVIDENCE_RELATIVE_PATH.as_posix() in bundle_reader.generation.members
    )
    evidence_source = (
        "captured_generation_member"
        if evidence_in_generation
        else "runner_generated_external_receipt"
    )
    evidence_bytes: bytes | None = None
    evidence_record: Mapping[str, Any] | None = None
    if evidence_in_generation:
        assert bundle_reader is not None
        try:
            evidence_bytes = bundle_reader.read_bytes(
                EVIDENCE_RELATIVE_PATH.as_posix(),
                maximum_bytes=artifact_generation.DEFAULT_MAX_JSON_BYTES,
            )
            evidence_record = bundle_reader.record_for(EVIDENCE_RELATIVE_PATH.as_posix())
            evidence_digest = evidence_record.get("sha256")
            if not isinstance(evidence_digest, str):
                raise ValueError("captured receipt has no verified SHA256 record")
            if evidence_record.get("size_bytes") != len(evidence_bytes):
                raise ValueError("captured receipt byte length is inconsistent")
        except (OSError, ValueError) as error:
            reasons.append(f"captured scientific receipt could not be read: {error}")
    else:
        external_evidence_path = _safe_relative_path(
            case_dir,
            EVIDENCE_RELATIVE_PATH.as_posix(),
            "runner-generated external scientific receipt",
            reasons,
        )
        if external_evidence_path is not None:
            try:
                with external_evidence_path.open("rb") as stream:
                    evidence_bytes = stream.read(artifact_generation.DEFAULT_MAX_JSON_BYTES + 1)
            except OSError as error:
                reasons.append(f"runner-generated external scientific receipt could not be read: {error}")
    if evidence_bytes is not None:
        if len(evidence_bytes) > artifact_generation.DEFAULT_MAX_JSON_BYTES:
            if evidence_in_generation:
                reasons.append("captured scientific receipt exceeds its bounded JSON byte limit")
            else:
                reasons.append(
                    "runner-generated external scientific receipt exceeds its bounded JSON byte limit"
                )
        else:
            try:
                evidence_value = json.loads(evidence_bytes.decode("utf-8"))
            except (UnicodeError, ValueError) as error:
                if evidence_in_generation:
                    reasons.append(f"captured scientific receipt is not valid UTF-8 JSON: {error}")
                else:
                    reasons.append(
                        f"runner-generated external scientific receipt is not valid UTF-8 JSON: {error}"
                    )
            else:
                if not isinstance(evidence_value, dict):
                    if evidence_in_generation:
                        reasons.append("captured scientific receipt root must be an object")
                    else:
                        reasons.append("runner-generated external scientific receipt root must be an object")
                else:
                    evidence = evidence_value
                    evidence_byte_length = len(evidence_bytes)
                    if evidence_record is not None:
                        evidence_sha256 = evidence_record["sha256"].removeprefix("sha256:")
                    else:
                        evidence_sha256 = hashlib.sha256(evidence_bytes).hexdigest()
    analytic_columns_check = _new_check("not_applicable")
    if case == "c1" and Path("eigen/dispersion.csv") in artifacts and parameters:
        analytic_columns_check = _validate_primary_analytic_columns(
            case_dir / "eigen/dispersion.csv",
            expected_path,
            parameters,
            reasons,
            bundle_reader=bundle_reader,
        )
    source_check = _new_check("missing")
    if manifest and diagnostics:
        source_check = _validate_numeric_source(manifest, diagnostics, case, reasons)
    if parameters and metadata:
        _validate_benchmark_metadata(
            metadata,
            case,
            parameters,
            "primary case",
            reasons,
            require_uniform_slab=case == "c1",
        )
    if bundle_reader is not None:
        field_check = _validate_exported_mode_fields(
            case_dir, case, selected_branches, sample_map, reasons, bundle_reader=bundle_reader,
        )
        potential_phase_check = _validate_exported_mode_potentials(
            case_dir,
            case,
            selected_branches,
            sample_map,
            metadata=metadata,
            manifest=manifest,
            evidence=evidence,
            bundle_reader=bundle_reader,
        )
    else:
        capture_reason = f"primary artifact generation is unavailable: {generation_capture_error}"
        field_check = _new_check("not_verified", qualification="NOT VERIFIED", reasons=[capture_reason])
        potential_phase_check = _new_check(
            "not_verified", qualification="NOT VERIFIED", phase_status="not_verified",
            gauge_status="not_verified", reasons=[capture_reason],
        )
    if bundle_reader is not None:
        primary_equilibrium_check = _validate_primary_equilibrium(
            case_dir,
            case,
            manifest,
            metadata,
            sample_map,
            selected_branches,
            diagnostics,
            reasons,
            bundle_reader=bundle_reader,
        )
    else:
        capture_reason = f"primary artifact generation is unavailable: {generation_capture_error}"
        primary_equilibrium_check = _new_check(
            "not_verified",
            qualification="NOT VERIFIED",
            sample_count=0,
            selected_mode_count=0,
            validated_mode_count=0,
            reasons=[capture_reason],
        )
    evidence_check = _validate_evidence_binding(case_dir, evidence, artifacts, case, reasons)
    kittel_check = _validate_kittel(case, selected_branches, parameters or {}, reasons) if parameters else _new_check("missing")
    ks_check = _validate_ks(case_dir, case, evidence, parameters or {}, reasons, primary_metadata=metadata or None) if parameters else _new_check("missing")
    dispersion_analytic_check = (
        _validate_dispersion_analytic_coverage(case, selected_branches, expected_path, parameters or {}, reasons)
        if parameters else _new_check("missing")
    )
    convergence = {
        key: _validate_convergence(
            case_dir,
            evidence,
            key,
            case,
            metadata if metadata else None,
            reasons,
            primary_bundle={
                "metadata": metadata,
                "spectrum": spectrum,
                "branches": branches,
                "manifest": manifest,
                "diagnostics": diagnostics,
            },
        )
        for key in ("mesh", "airbox", "mode_count")
    }
    finite_check = _new_check(
        "pass" if not any("non-finite" in reason for reason in reasons) else "fail",
        sample_count=len(sample_map),
        mode_count=len(mode_map),
    )
    campaign_contract_status = "pass" if not reasons else "fail"
    generation_coverage_reason = (
        "primary artifact-generation coverage is PARTIAL: primary CSV and selected equilibrium/state "
        "inputs are read through the shared reader when capture succeeds, while auxiliary comparison "
        "artifacts and referenced external scientific evidence remain outside this generation"
    )
    reasons.append(generation_coverage_reason)
    # Signed-k proof is also a scientific gate, separate from the primary campaign contract.
    signed_k_check = _validate_signed_k_replay(
        case_dir,
        case,
        evidence,
        parameters or {},
        {
            "metadata": metadata,
            "spectrum": spectrum,
            "branches": branches,
            "manifest": manifest,
            "diagnostics": diagnostics,
        },
        quality_mode_map,
        reasons,
    )
    # External COMSOL proof is a scientific gate after the source/campaign contract.
    comsol_reference_check = (
        _validate_a1_comsol_reference(case_dir, evidence, parameters or {}, sample_map, reasons)
        if case == "a1" else _new_check("not_applicable")
    )
    # Execute from actual disk inputs; never trust a supplied replay verdict.
    # Assignment has its own executed, full-path certificate.
    tracking_replay = _new_check("not_applicable")
    assignment_replay = _new_check("not_applicable")
    if case in PATH_CASES:
        if bundle_reader is not None:
            tracking_replay = replay_tracking_fields(
                case_dir,
                selected_branch_ids=[branch["branch_id"] for branch in selected_branches],
                expected_hashes=tracking_input_hashes,
                bundle_reader=bundle_reader,
                final_fence=False,
            )
        else:
            tracking_replay = _new_check(
                "fail", qualification="NOT VERIFIED",
                reasons=[f"primary artifact generation is unavailable: {generation_capture_error}"],
            )
        if tracking_replay["status"] != "pass":
            reasons.append(
                "scientific tracking qualification requires executed hash-bound field-metric replay; "
                + "; ".join(tracking_replay.get("reasons", []))
            )
        steps = tracking_replay.get("global_assignment_verification", [])
        expected_steps = sorted(sample_map)[1:]
        coverage = tracking_replay.get("candidate_field_coverage", {})
        lifecycle = tracking_replay.get("branch_lifecycle_replay", {})
        lifecycle_pass = tracking_replay.get("branch_lifecycle_scope") == "complete_continuous" or (
            tracking_replay.get("branch_lifecycle_scope") == "complete_history" and
            isinstance(lifecycle, dict) and lifecycle.get("status") == "pass" and
            type(lifecycle.get("verified_sample_count")) is int and
            lifecycle["verified_sample_count"] == len(sample_map))
        assignment_pass = tracking_replay.get("assignment_replay") == "pass" and \
            tracking_replay.get("replayed_branch_scope") == "all_candidates" and \
            lifecycle_pass and \
            isinstance(coverage, dict) and coverage.get("status") == "pass" and \
            type(coverage.get("exported_candidate_count")) is int and coverage["exported_candidate_count"] == len(mode_map) and \
            isinstance(steps, list) and len(steps) == len(expected_steps) and bool(steps) and \
            all(isinstance(step, dict) and step.get("status") == "pass" and step.get("sample_index") == sample
                for step, sample in zip(steps, expected_steps))
        assignment_replay = _new_check("pass" if assignment_pass else "missing",
                                      qualification="NOT VERIFIED", verified_step_count=len(steps) if isinstance(steps, list) else 0)
        if not assignment_pass:
            reasons.append("scientific tracking assignment/cluster-selection replay remains NOT VERIFIED")
    generation_fence_error: str | None = None
    if bundle_reader is not None:
        try:
            bundle_reader.ensure_current()
        except (OSError, ValueError) as error:
            generation_fence_error = str(error)
            reasons.append(f"primary artifact generation final fence failed: {error}")
            campaign_contract_status = "fail"
        generation_descriptor = bundle_reader.generation_descriptor()
        generation_fence_check = _new_check(
            "fail" if generation_fence_error else "pass",
            final_fence="failed" if generation_fence_error else "current",
            reasons=[generation_fence_error] if generation_fence_error else [],
        )
    else:
        generation_descriptor = {
            "generation_binding_status": "not_verified",
            "generation_id": None,
            "schema_version": None,
            "immutable": False,
            "marker_path": None,
            "marker_sha256": None,
            "producer": None,
            "current_fence_status": "capture_failed",
        }
        generation_fence_check = _new_check(
            "fail",
            final_fence="not_run",
            reasons=[f"primary artifact generation capture failed: {generation_capture_error}"],
        )
    for nested_check in (field_check, potential_phase_check, tracking_replay):
        if isinstance(nested_check, dict) and "artifact_generation" in nested_check:
            nested_check["artifact_generation"] = generation_descriptor
    generation_coverage = {
        "status": "not_verified",
        "coverage": "partial",
        "whole_gate_immutable_snapshot_verified": False,
        "required_primary_native_json_members": sorted(
            path.as_posix() for path in _PRIMARY_GENERATION_JSON_ARTIFACTS
        ),
        "bound_primary_native_json_members": sorted(
            path.as_posix() for path in artifacts if path in _PRIMARY_GENERATION_JSON_ARTIFACTS
        ),
        "primary_dispersion_csv_member": "eigen/dispersion.csv",
        "primary_dispersion_csv_member_bound": Path("eigen/dispersion.csv") in artifacts,
        "primary_equilibrium_inputs_routed_through_shared_reader": bundle_reader is not None,
        "primary_equilibrium_reader_scope": (
            "selected_mode_metadata_state_pairs_identity_preimages"
        ),
        "primary_equilibrium_member_inventory_complete": False,
        "case_local_evidence_descriptor": EVIDENCE_RELATIVE_PATH.as_posix(),
        "case_local_evidence_loaded": evidence is not None,
        "case_local_evidence_descriptor_bound": evidence_check.get("status") == "pass",
        "case_local_evidence_artifact_binding_status": evidence_check.get("status", "missing"),
        "case_local_evidence_descriptor_in_generation": evidence_in_generation,
        "case_local_evidence_source": evidence_source,
        "case_local_evidence_byte_length": evidence_byte_length,
        "case_local_evidence_sha256": evidence_sha256,
        "referenced_external_evidence_files_in_generation": False,
        "excluded_inputs": [
            "auxiliary_convergence_and_control_runs",
            "external_scientific_evidence_referenced_by_case_descriptor",
        ],
        "reasons": [generation_coverage_reason],
    }
    checks = {
        "artifact_generation_current_fence": generation_fence_check,
        "artifact_generation_coverage": {
            **generation_coverage,
            "qualification": "NOT VERIFIED",
        },
        "canonical_kpath": canonical_path_check,
        "artifact_binding": evidence_check,
        "numeric_source": source_check,
        "primary_search_parameters": primary_search_check,
        "primary_window_completeness": primary_window_check,
        "modal_field_phase": field_check,
        "modal_potential_phase": potential_phase_check,
        "primary_equilibrium": primary_equilibrium_check,
        "finite_values": finite_check,
        "spectrum_samples": _new_check("pass" if len(sample_map) == (1 if case == "c0" else EXPECTED_PATH_SAMPLE_COUNT) else "fail", sample_count=len(sample_map)),
        "tracked_branches": branch_check,
        "tracking_field_metric_replay": tracking_replay,
        "tracking_assignment_replay": assignment_replay,
        "dispersion_csv": csv_check,
        "postsolve_analytic_columns": analytic_columns_check,
        "comsol_a1_reference": comsol_reference_check,
        "kittel": kittel_check,
        "kalinikos_slab_n0": ks_check,
        "dispersion_analytic_coverage": dispersion_analytic_check,
        "mesh_convergence": convergence["mesh"],
        "airbox_convergence": convergence["airbox"],
        "mode_count_convergence": convergence["mode_count"],
        "signed_k_replay": signed_k_check,
    }
    for name, check in checks.items():
        if check.get("status") not in {"pass", "not_applicable"}:
            reasons.append(f"required scientific check {name} did not pass: {check.get('status')!r}")
    status = "qualified" if not reasons else "not_qualified"
    return {
        "schema_version": GATE_SCHEMA,
        "case_id": case,
        "status": status,
        "qualification": "QUALIFIED" if status == "qualified" else "NOT VERIFIED",
        "campaign_contract_status": campaign_contract_status,
        "scientific_qualification": "qualified" if status == "qualified" else "not_verified",
        "reasons": reasons,
        "checks": checks,
        "artifact_generation": generation_descriptor,
        "artifact_generation_coverage": generation_coverage,
        "artifact_bindings": {path.as_posix(): record for path, record in artifacts.items()},
        "evidence_path": EVIDENCE_RELATIVE_PATH.as_posix(),
        "parameters_path": str(parameters_path),
    }


def validate_requested_cases(case_results: Mapping[str, Mapping[str, Any]], cases: Sequence[str]) -> dict[str, Any]:
    """Combine case gates without allowing a partial case selection to qualify."""

    reasons: list[str] = []
    requested = tuple(cases)
    if len(requested) != len(EXPECTED_CASES) or set(requested) != set(EXPECTED_CASES):
        reasons.append(f"complete COMSOL qualification requires cases {','.join(EXPECTED_CASES)}; requested {','.join(requested)}")
    for case in requested:
        result = case_results.get(case)
        if not isinstance(result, Mapping):
            reasons.append(f"scientific gate result is missing for case {case}")
        elif result.get("status") != "qualified" or result.get("reasons") != [] \
                or result.get("scientific_qualification") != "qualified":
            # A failed/missing status fails independently of optional prose.
            # Empty reasons must never promote an unsuccessful child to pass.
            reasons.append(f"{case}: scientific gate status is {result.get('status')!r}, expected 'qualified' with an empty reason list and verified scientific qualification")
            child_reasons = result.get("reasons")
            if isinstance(child_reasons, list):
                reasons.extend(f"{case}: {reason}" for reason in child_reasons if isinstance(reason, str) and reason)
            elif isinstance(child_reasons, str) and child_reasons:
                reasons.append(f"{case}: {child_reasons}")
    status = "qualified" if not reasons else "not_qualified"
    return {
        "schema_version": GATE_SCHEMA,
        "status": status,
        "qualification": "QUALIFIED" if status == "qualified" else "NOT VERIFIED",
        "requested_cases": list(requested),
        "required_cases": list(EXPECTED_CASES),
        "reasons": reasons,
    }


def main(argv: Sequence[str] | None = None) -> int:
    import argparse

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("case_dir", type=Path)
    parser.add_argument("--case", required=True, choices=EXPECTED_CASES)
    parser.add_argument("--parameters", type=Path, required=True)
    parser.add_argument("--kpath", type=Path)
    args = parser.parse_args(argv)
    report = validate_case(args.case_dir, args.case, parameters_path=args.parameters, kpath_path=args.kpath)
    print(json.dumps(report, ensure_ascii=False, indent=2, sort_keys=True))
    return 0 if report["status"] == "qualified" else 1


if __name__ == "__main__":
    raise SystemExit(main())
