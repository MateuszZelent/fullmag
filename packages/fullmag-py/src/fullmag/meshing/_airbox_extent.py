"""Field-guided airbox extent selection with physical boundary corrections.

This module solves only the smooth harmonic correction to a free-space
magnetostatic reference.  A cell-centred finite-volume discretization is used
for both Dirichlet and Robin boundaries, so candidate errors are evaluated
with the same boundary data and coefficient used by the requested solve.
"""

from __future__ import annotations

from dataclasses import dataclass
import json
from collections.abc import Mapping
from typing import Any, Protocol

import numpy as np
from numpy.typing import ArrayLike, NDArray


_REFERENCE_QUADRATURE = 8
_DEFAULT_MAX_DOFS = 100_000
_CG_RTOL = 1.0e-10


class _Reference(Protocol):
    def sample(
        self, points_m: ArrayLike, quadrature: int | None = None
    ) -> tuple[NDArray[np.float64], NDArray[np.float64]]: ...


@dataclass(frozen=True)
class AirboxResult:
    """Chosen bounds and JSON-serializable evidence for the tested candidates."""

    bounds_m: tuple[NDArray[np.float64], NDArray[np.float64]]
    report: dict[str, Any]

    @property
    def report_json(self) -> str:
        """Serialize the report with stable key ordering and no NaN values."""
        return json.dumps(self.report, sort_keys=True, separators=(",", ":"), allow_nan=False)


@dataclass(frozen=True)
class _BoundaryLayout:
    points_m: NDArray[np.float64]
    cell_ids: NDArray[np.int64]
    normals: NDArray[np.float64]
    areas_m2: NDArray[np.float64]
    half_spacing_m: NDArray[np.float64]


class _BudgetExceeded(RuntimeError):
    def __init__(self, reason: str, required: int, limit: int) -> None:
        super().__init__(f"{reason}: required {required:,}, limit {limit:,}")
        self.reason = reason
        self.required = required
        self.limit = limit


def _vector3(value: ArrayLike, name: str) -> NDArray[np.float64]:
    result = np.asarray(value, dtype=np.float64)
    if result.shape != (3,) or not np.all(np.isfinite(result)):
        raise ValueError(f"{name} must be a finite length-3 SI vector")
    return result


def _bounds(value: Any, name: str) -> tuple[NDArray[np.float64], NDArray[np.float64]]:
    if not isinstance(value, (tuple, list)) or len(value) != 2:
        raise ValueError(f"{name} must be a (lo, hi) pair")
    lo, hi = _vector3(value[0], f"{name}[0]"), _vector3(value[1], f"{name}[1]")
    if np.any(hi <= lo):
        raise ValueError(f"{name} must have strictly positive extent on every axis")
    return lo, hi


def _probe_mapping(value: Mapping[str, ArrayLike]) -> dict[str, NDArray[np.float64]]:
    if not isinstance(value, Mapping) or not value:
        raise ValueError("probes_m must be a nonempty mapping of ROI names to (N, 3) points")
    probes: dict[str, NDArray[np.float64]] = {}
    for raw_name, raw_points in value.items():
        if not isinstance(raw_name, str) or not raw_name.strip():
            raise ValueError("each probe ROI must have a nonempty string name")
        points = np.asarray(raw_points, dtype=np.float64)
        if points.ndim != 2 or points.shape[1] != 3 or points.shape[0] == 0:
            raise ValueError(f"probes_m[{raw_name!r}] must have shape (N, 3), N >= 1")
        if not np.all(np.isfinite(points)):
            raise ValueError(f"probes_m[{raw_name!r}] must contain only finite coordinates")
        probes[raw_name] = points.copy()
    return probes


def _reference_sample(
    reference: _Reference, points: NDArray[np.float64], *, quadrature: int
) -> tuple[NDArray[np.float64], NDArray[np.float64]]:
    phi, field = reference.sample(points, quadrature=quadrature)
    phi_array = np.asarray(phi, dtype=np.float64)
    field_array = np.asarray(field, dtype=np.float64)
    if phi_array.shape != (points.shape[0],) or field_array.shape != (points.shape[0], 3):
        raise ValueError("reference.sample must return phi (N,) and H (N, 3)")
    if not np.all(np.isfinite(phi_array)) or not np.all(np.isfinite(field_array)):
        raise ValueError("reference.sample returned non-finite potential or field values")
    return phi_array, field_array


def _grid_counts(bounds: tuple[NDArray[np.float64], NDArray[np.float64]], h_m: float) -> NDArray[np.int64]:
    lo, hi = bounds
    return np.maximum(3, np.ceil((hi - lo) / h_m).astype(np.int64))


def _grid_spacing_with_budget(
    bounds: tuple[NDArray[np.float64], NDArray[np.float64]],
    preferred_h_m: float,
    max_dofs: int,
) -> tuple[float, NDArray[np.int64], bool]:
    """Use preferred spacing unless it exceeds the dof cap, then fit the grid."""
    counts = _grid_counts(bounds, preferred_h_m)
    if int(np.prod(counts)) <= max_dofs:
        return preferred_h_m, counts, False
    if max_dofs < 27:
        return preferred_h_m, counts, True
    low, high = preferred_h_m, preferred_h_m * 1.1
    while int(np.prod(_grid_counts(bounds, high))) > max_dofs:
        high *= 1.25
    for _ in range(60):
        middle = 0.5 * (low + high)
        if int(np.prod(_grid_counts(bounds, middle))) <= max_dofs:
            high = middle
        else:
            low = middle
    return high, _grid_counts(bounds, high), True


def _estimated_reference_work(
    reference: _Reference,
    points: NDArray[np.float64],
    quadrature: int,
) -> int:
    estimator = getattr(reference, "estimate_work", None)
    if callable(estimator):
        return int(estimator(points, quadrature=quadrature))
    face_count = int(getattr(reference, "face_count", 0))
    return int(points.shape[0]) * face_count * 7


def _boundary_layout(
    bounds: tuple[NDArray[np.float64], NDArray[np.float64]], counts: NDArray[np.int64]
) -> tuple[_BoundaryLayout, NDArray[np.float64]]:
    lo, hi = bounds
    lengths = hi - lo
    spacing = lengths / counts
    centers = [lo[axis] + (np.arange(counts[axis]) + 0.5) * spacing[axis] for axis in range(3)]
    cell_ids = np.arange(int(np.prod(counts)), dtype=np.int64).reshape(tuple(counts))
    all_points: list[NDArray[np.float64]] = []
    all_ids: list[NDArray[np.int64]] = []
    all_normals: list[NDArray[np.float64]] = []
    all_areas: list[NDArray[np.float64]] = []
    all_half_steps: list[NDArray[np.float64]] = []

    for axis in range(3):
        tangent = [a for a in range(3) if a != axis]
        grid0, grid1 = np.meshgrid(centers[tangent[0]], centers[tangent[1]], indexing="ij")
        count_face = grid0.size
        face_area = spacing[tangent[0]] * spacing[tangent[1]]
        for side in (-1, 1):
            points = np.empty((count_face, 3), dtype=np.float64)
            points[:, axis] = lo[axis] if side < 0 else hi[axis]
            points[:, tangent[0]] = grid0.ravel()
            points[:, tangent[1]] = grid1.ravel()
            selector = [slice(None)] * 3
            selector[axis] = 0 if side < 0 else int(counts[axis] - 1)
            ids = cell_ids[tuple(selector)].ravel()
            normal = np.zeros((count_face, 3), dtype=np.float64)
            normal[:, axis] = side
            all_points.append(points)
            all_ids.append(ids)
            all_normals.append(normal)
            all_areas.append(np.full(count_face, face_area, dtype=np.float64))
            all_half_steps.append(np.full(count_face, spacing[axis] * 0.5, dtype=np.float64))

    layout = _BoundaryLayout(
        points_m=np.concatenate(all_points),
        cell_ids=np.concatenate(all_ids),
        normals=np.concatenate(all_normals),
        areas_m2=np.concatenate(all_areas),
        half_spacing_m=np.concatenate(all_half_steps),
    )
    return layout, spacing


def _solve_harmonic(
    reference: _Reference,
    bounds: tuple[NDArray[np.float64], NDArray[np.float64]],
    counts: NDArray[np.int64],
    boundary: str,
    beta_per_m: float | None,
    *,
    quadrature: int = _REFERENCE_QUADRATURE,
) -> tuple[NDArray[np.float64], dict[str, Any]]:
    layout, spacing = _boundary_layout(bounds, counts)
    sample_quadrature = int(quadrature)
    source_budget = getattr(reference, "source_budget", None)
    if source_budget is not None:
        work = _estimated_reference_work(reference, layout.points_m, sample_quadrature)
        if work > int(source_budget):
            raise _BudgetExceeded("source_budget", work, int(source_budget))

    phi_boundary, h_boundary = _reference_sample(
        reference, layout.points_m, quadrature=sample_quadrature
    )
    flat_size = int(np.prod(counts))
    diagonal = np.zeros(tuple(counts), dtype=np.float64)
    rhs = np.zeros(tuple(counts), dtype=np.float64)
    if boundary == "dirichlet":
        face_diagonal = layout.areas_m2 / layout.half_spacing_m
        face_rhs = -face_diagonal * phi_boundary
    else:
        assert beta_per_m is not None
        denominator = 1.0 + beta_per_m * layout.half_spacing_m
        g = np.einsum("pi,pi->p", h_boundary, layout.normals) - beta_per_m * phi_boundary
        face_diagonal = layout.areas_m2 * beta_per_m / denominator
        face_rhs = layout.areas_m2 * g / denominator

    # Edge and corner cells occur once per incident boundary face.
    np.add.at(diagonal.ravel(), layout.cell_ids, face_diagonal)
    np.add.at(rhs.ravel(), layout.cell_ids, face_rhs)

    conductances: list[tuple[int, float]] = []
    for axis in range(3):
        face_area = float(np.prod(np.delete(spacing, axis)))
        conductance = face_area / spacing[axis]
        conductances.append((axis, conductance))
        lower = [slice(None)] * 3
        upper = [slice(None)] * 3
        lower[axis] = slice(0, -1)
        upper[axis] = slice(1, None)
        diagonal[tuple(lower)] += conductance
        diagonal[tuple(upper)] += conductance

    diag_flat = diagonal.ravel()

    def apply(vector: NDArray[np.float64]) -> NDArray[np.float64]:
        values = vector.reshape(tuple(counts))
        result = diagonal * values
        for axis, conductance in conductances:
            lower = [slice(None)] * 3
            upper = [slice(None)] * 3
            lower[axis] = slice(0, -1)
            upper[axis] = slice(1, None)
            result[tuple(lower)] -= conductance * values[tuple(upper)]
            result[tuple(upper)] -= conductance * values[tuple(lower)]
        return result.ravel()

    b = rhs.ravel()
    solution = np.zeros(flat_size, dtype=np.float64)
    bnorm = float(np.linalg.norm(b))
    max_iterations = max(200, 8 * int(np.max(counts)))
    iterations = 0
    residual_norm = bnorm
    converged = bnorm == 0.0
    if not converged:
        residual = b.copy()
        preconditioned = residual / diag_flat
        direction = preconditioned.copy()
        rz = float(np.dot(residual, preconditioned))
        target = _CG_RTOL * bnorm
        for iterations in range(1, max_iterations + 1):
            applied = apply(direction)
            denominator = float(np.dot(direction, applied))
            if not np.isfinite(denominator) or denominator <= 0.0:
                break
            alpha = rz / denominator
            solution += alpha * direction
            residual -= alpha * applied
            residual_norm = float(np.linalg.norm(residual))
            if residual_norm <= target:
                converged = True
                break
            next_preconditioned = residual / diag_flat
            next_rz = float(np.dot(residual, next_preconditioned))
            if not np.isfinite(next_rz) or rz == 0.0:
                break
            direction = next_preconditioned + (next_rz / rz) * direction
            preconditioned = next_preconditioned
            rz = next_rz

    values = solution.reshape(tuple(counts))
    gradients = np.stack(np.gradient(values, *spacing, edge_order=2), axis=0)
    solver_info = {
        "converged": bool(converged),
        "iterations": int(iterations),
        "relative_residual": float(residual_norm / max(bnorm, np.finfo(np.float64).tiny)),
        "max_iterations": int(max_iterations),
        "dofs": int(flat_size),
        "counts": [int(v) for v in counts],
        "spacing_m": [float(v) for v in spacing],
    }
    return gradients, solver_info


def _interpolate_vector_field(
    values: NDArray[np.float64],
    bounds: tuple[NDArray[np.float64], NDArray[np.float64]],
    counts: NDArray[np.int64],
    points: NDArray[np.float64],
) -> NDArray[np.float64]:
    lo, hi = bounds
    spacing = (hi - lo) / counts
    centers0 = lo + 0.5 * spacing
    coordinate = (points - centers0) / spacing
    base = np.floor(coordinate).astype(np.int64)
    fraction = coordinate - base
    base_clipped = np.empty_like(base)
    upper = np.empty_like(base)
    for axis in range(3):
        base_clipped[:, axis] = np.clip(base[:, axis], 0, int(counts[axis]) - 1)
        upper[:, axis] = np.clip(base[:, axis] + 1, 0, int(counts[axis]) - 1)
        fraction[base[:, axis] < 0, axis] = 0.0
        fraction[base[:, axis] >= int(counts[axis]) - 1, axis] = 0.0

    result = np.zeros((points.shape[0], 3), dtype=np.float64)
    for bx in (0, 1):
        ix = upper[:, 0] if bx else base_clipped[:, 0]
        wx = fraction[:, 0] if bx else 1.0 - fraction[:, 0]
        for by in (0, 1):
            iy = upper[:, 1] if by else base_clipped[:, 1]
            wy = fraction[:, 1] if by else 1.0 - fraction[:, 1]
            for bz in (0, 1):
                iz = upper[:, 2] if bz else base_clipped[:, 2]
                wz = fraction[:, 2] if bz else 1.0 - fraction[:, 2]
                weight = wx * wy * wz
                result += values[:, ix, iy, iz].T * weight[:, None]
    return result


def _rms_vector(values: NDArray[np.float64]) -> float:
    return float(np.sqrt(np.mean(np.einsum("pi,pi->p", values, values))))


def _evaluate_roi_errors(
    correction: NDArray[np.float64],
    discretization: NDArray[np.float64],
    reference_field: NDArray[np.float64],
    field_atol: float,
    field_rtol: float,
) -> dict[str, Any]:
    cutoff_rms = _rms_vector(correction)
    discretization_rms = _rms_vector(discretization)
    reference_rms = _rms_vector(reference_field)
    tolerance = field_atol + field_rtol * reference_rms
    return {
        "rms_Apm": cutoff_rms,
        "max_Apm": float(np.max(np.linalg.norm(correction, axis=1))),
        "discretization_rms_Apm": discretization_rms,
        "estimated_rms_Apm": cutoff_rms + discretization_rms,
        "reference_rms_Apm": reference_rms,
        "tolerance_Apm": float(tolerance),
        "passed": bool(cutoff_rms + discretization_rms <= tolerance),
    }


def choose_airbox(
    reference: _Reference,
    bounds_m: tuple[ArrayLike, ArrayLike],
    probes_m: Mapping[str, ArrayLike],
    *,
    padding_m: float | ArrayLike | None = None,
    fixed_bounds_m: tuple[ArrayLike, ArrayLike] | None = None,
    boundary: str = "dirichlet",
    field_atol: float = 1_000.0,
    field_rtol: float = 0.02,
    max_dofs: int | None = None,
    reference_quadrature: int | None = None,
) -> AirboxResult:
    """Choose the smallest tested airbox whose physical correction meets ROI tolerances.

    The auxiliary finite-volume unknowns are limited by ``max_dofs`` (default
    100,000).  In automatic mode, symmetric margins are tested at factors
    ``1, 2, 4, 8, 16`` from the requested or inferred starting padding.  With
    ``fixed_bounds_m``, exactly those boundaries are evaluated.  If no tested
    candidate passes, the best tested candidate is returned with
    ``report['converged'] == False`` and its failure/budget evidence.
    """
    base_bounds = _bounds(bounds_m, "bounds_m")
    rois = _probe_mapping(probes_m)
    if boundary not in {"dirichlet", "robin"}:
        raise ValueError("boundary must be 'dirichlet' or 'robin'")
    try:
        atol = float(field_atol)
        rtol = float(field_rtol)
    except (TypeError, ValueError) as exc:
        raise ValueError("field_atol and field_rtol must be finite numbers") from exc
    if not np.isfinite(atol) or atol <= 0.0:
        raise ValueError("field_atol must be finite and positive in A/m")
    if not np.isfinite(rtol) or rtol < 0.0:
        raise ValueError("field_rtol must be finite and nonnegative")
    if max_dofs is None:
        dof_limit = _DEFAULT_MAX_DOFS
    elif isinstance(max_dofs, bool) or not isinstance(max_dofs, (int, np.integer)) or max_dofs <= 0:
        raise ValueError("max_dofs must be a positive integer when provided")
    else:
        dof_limit = int(max_dofs)
    if reference_quadrature is None:
        effective_quadrature = _REFERENCE_QUADRATURE
        roi_quadrature = 12
    elif (
        isinstance(reference_quadrature, bool)
        or not isinstance(reference_quadrature, (int, np.integer))
        or int(reference_quadrature) <= 0
    ):
        raise ValueError("reference_quadrature must be a positive integer when provided")
    else:
        effective_quadrature = int(reference_quadrature)
        roi_quadrature = min(12, max(effective_quadrature, 6))

    source_points = getattr(reference, "points_m", None)
    if source_points is None:
        source_lo, source_hi = base_bounds
    else:
        source_points_array = np.asarray(source_points, dtype=np.float64)
        if source_points_array.ndim != 2 or source_points_array.shape[1] != 3 or not np.all(np.isfinite(source_points_array)):
            raise ValueError("reference.points_m must be a finite (N, 3) source mesh")
        source_lo = np.min(source_points_array, axis=0)
        source_hi = np.max(source_points_array, axis=0)

    all_probe_points = np.concatenate(tuple(rois.values()), axis=0)
    envelope_lo = np.minimum.reduce((base_bounds[0], source_lo, np.min(all_probe_points, axis=0)))
    envelope_hi = np.maximum.reduce((base_bounds[1], source_hi, np.max(all_probe_points, axis=0)))
    envelope = (envelope_lo, envelope_hi)
    envelope_span = envelope_hi - envelope_lo
    if np.any(envelope_span <= 0.0) or not np.all(np.isfinite(envelope_span)):
        raise ValueError("source/ROI envelope must have positive finite extent on every axis")

    if fixed_bounds_m is not None:
        fixed = _bounds(fixed_bounds_m, "fixed_bounds_m")
        if np.any(fixed[0] >= envelope_lo) or np.any(fixed[1] <= envelope_hi):
            raise ValueError("fixed_bounds_m must strictly contain all source and probe points")
        candidate_margins = [(envelope_lo - fixed[0], fixed[1] - envelope_hi)]
        candidates = [fixed]
    else:
        if padding_m is None:
            base_padding = np.full(3, 0.125 * float(np.max(envelope_span)), dtype=np.float64)
        elif np.asarray(padding_m).ndim == 0:
            scalar_padding = float(padding_m)
            if not np.isfinite(scalar_padding) or scalar_padding <= 0.0:
                raise ValueError("padding_m must be finite and positive")
            base_padding = np.full(3, scalar_padding, dtype=np.float64)
        else:
            base_padding = _vector3(padding_m, "padding_m")
            if np.any(base_padding <= 0.0):
                raise ValueError("each padding_m component must be positive")
        factors = (1.0, 2.0, 4.0, 8.0, 16.0)
        candidates = []
        candidate_margins = []
        for factor in factors:
            margin = base_padding * factor
            candidates.append((envelope_lo - margin, envelope_hi + margin))
            candidate_margins.append((margin.copy(), margin.copy()))

    source_span = float(np.max(envelope_span))
    preferred_fine_h = source_span / 24.0
    roi_reference: dict[str, NDArray[np.float64]] = {}
    roi_points: dict[str, NDArray[np.float64]] = {}
    for name, points in rois.items():
        _, field = _reference_sample(reference, points, quadrature=roi_quadrature)
        roi_points[name] = points
        roi_reference[name] = field

    raw_source_count = getattr(reference, "face_count", None)
    source_count = None if raw_source_count is None else int(raw_source_count)
    source_budget = getattr(reference, "source_budget", None)
    source_budget_int = None if source_budget is None else int(source_budget)
    candidate_reports: list[dict[str, Any]] = []
    successful: list[tuple[float, int, tuple[NDArray[np.float64], NDArray[np.float64]]]] = []
    best: tuple[float, int, tuple[NDArray[np.float64], NDArray[np.float64]]] | None = None
    budget_reasons: set[str] = set()

    for index, (candidate, margins) in enumerate(zip(candidates, candidate_margins, strict=True)):
        lengths = candidate[1] - candidate[0]
        fine_h, fine_counts, spacing_adapted = _grid_spacing_with_budget(
            candidate, preferred_fine_h, dof_limit
        )
        coarse_counts = _grid_counts(candidate, 2.0 * fine_h)
        fine_dofs = int(np.prod(fine_counts))
        coarse_dofs = int(np.prod(coarse_counts))
        beta = None if boundary == "dirichlet" else 4.0 / float(np.max(lengths))
        entry: dict[str, Any] = {
            "index": int(index),
            "bounds_m": [candidate[0].tolist(), candidate[1].tolist()],
            "margins_m": [margins[0].tolist(), margins[1].tolist()],
            "boundary": boundary,
            "beta_per_m": None if beta is None else float(beta),
            "coarse_counts": [int(v) for v in coarse_counts],
            "fine_counts": [int(v) for v in fine_counts],
            "coarse_dofs": coarse_dofs,
            "fine_dofs": fine_dofs,
            "fine_spacing_m": float(fine_h),
            "spacing_adapted_to_budget": bool(spacing_adapted),
            "roi_errors": {},
            "status": "not_evaluated",
        }
        if fine_dofs > dof_limit:
            entry["status"] = "budget_exceeded"
            entry["budget_reason"] = "max_dofs"
            entry["budget_required"] = fine_dofs
            entry["budget_limit"] = dof_limit
            candidate_reports.append(entry)
            budget_reasons.add("max_dofs")
            continue

        if source_budget_int is not None:
            fine_layout, _ = _boundary_layout(candidate, fine_counts)
            work = _estimated_reference_work(
                reference, fine_layout.points_m, effective_quadrature
            )
            if work > source_budget_int:
                entry["status"] = "budget_exceeded"
                entry["budget_reason"] = "source_budget"
                entry["budget_required"] = int(work)
                entry["budget_limit"] = source_budget_int
                candidate_reports.append(entry)
                budget_reasons.add("source_budget")
                continue

        try:
            coarse_gradient, coarse_info = _solve_harmonic(
                reference, candidate, coarse_counts, boundary, beta,
                quadrature=effective_quadrature,
            )
            fine_gradient, fine_info = _solve_harmonic(
                reference, candidate, fine_counts, boundary, beta,
                quadrature=effective_quadrature,
            )
        except _BudgetExceeded as exc:
            entry["status"] = "budget_exceeded"
            entry["budget_reason"] = exc.reason
            entry["budget_required"] = int(exc.required)
            entry["budget_limit"] = int(exc.limit)
            candidate_reports.append(entry)
            budget_reasons.add(exc.reason)
            continue
        except (RuntimeError, ValueError, np.linalg.LinAlgError) as exc:
            entry["status"] = "solver_nonconvergence"
            entry["failure"] = str(exc)
            candidate_reports.append(entry)
            continue

        entry["coarse_solver"] = coarse_info
        entry["fine_solver"] = fine_info
        if not coarse_info["converged"] or not fine_info["converged"]:
            entry["status"] = "solver_nonconvergence"
            candidate_reports.append(entry)
            continue

        passed_all = True
        candidate_score = 0.0
        for name, points in roi_points.items():
            coarse_correction = -_interpolate_vector_field(
                coarse_gradient, candidate, coarse_counts, points
            )
            fine_correction = -_interpolate_vector_field(
                fine_gradient, candidate, fine_counts, points
            )
            error = _evaluate_roi_errors(
                fine_correction,
                fine_correction - coarse_correction,
                roi_reference[name],
                atol,
                rtol,
            )
            entry["roi_errors"][name] = error
            passed_all = passed_all and bool(error["passed"])
            candidate_score = max(
                candidate_score,
                float(error["estimated_rms_Apm"]) / float(error["tolerance_Apm"]),
            )
        entry["status"] = "passed" if passed_all else "tolerance_not_met"
        entry["cost_m3"] = float(np.prod(lengths))
        candidate_reports.append(entry)
        summary = (candidate_score, index, candidate)
        if best is None or summary[0] < best[0]:
            best = summary
        if passed_all:
            successful.append((float(np.prod(lengths)), index, candidate))
            # Candidate margins increase monotonically; stop at the first
            # passing candidate instead of paying for larger boxes.
            break

    if successful:
        _, selected_index, selected_bounds = min(successful, key=lambda item: (item[0], item[1]))
        status = "converged"
        converged = True
    elif best is not None:
        _, selected_index, selected_bounds = best
        status = "tolerance_not_met"
        converged = False
    else:
        selected_index = 0
        selected_bounds = candidates[0]
        status = "budget_exceeded" if budget_reasons else "solver_nonconvergence"
        converged = False

    for entry in candidate_reports:
        entry["selected"] = bool(entry["index"] == selected_index)
    selected_entry = next(
        (entry for entry in candidate_reports if entry["index"] == selected_index), None
    )
    if selected_entry is not None and selected_entry["status"] == "budget_exceeded":
        status = "budget_exceeded"
        converged = False
    report: dict[str, Any] = {
        "schema": "airbox-extent-report.v1",
        "status": status,
        "converged": converged,
        "boundary": boundary,
        "field_atol_Apm": atol,
        "field_rtol": rtol,
        "max_dofs": dof_limit,
        "reference_quadrature": effective_quadrature,
        "source_count_faces": source_count,
        "source_budget": source_budget_int,
        "envelope_bounds_m": [envelope_lo.tolist(), envelope_hi.tolist()],
        "selected_index": int(selected_index),
        "selected_bounds_m": [selected_bounds[0].tolist(), selected_bounds[1].tolist()],
        "selected_beta_per_m": None if boundary == "dirichlet" else 4.0 / float(np.max(selected_bounds[1] - selected_bounds[0])),
        "candidates": candidate_reports,
    }
    return AirboxResult(
        bounds_m=(selected_bounds[0].copy(), selected_bounds[1].copy()),
        report=report,
    )


__all__ = ["AirboxResult", "choose_airbox"]
