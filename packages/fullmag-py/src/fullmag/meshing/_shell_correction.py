"""Bounded correction of the shared P2 edge nodes of an OCC shell.

All private work arrays use the OCC length scale (nm). The independent
Fullmag determinant check and the public diagnostics use SI.
"""
from __future__ import annotations

from itertools import product
from math import factorial

import numpy as np
from numpy.typing import NDArray

from ._quadratic_geometry import tet10_quality
from ._quadratic_mesh import _TET
from ._quadratic_projection import _NEIGHBOURS, _SLOTS

# Scale variables on the interface by 1/20 in the minimum-norm update.
_INTERFACE_SCALE = .05
_PENALTY = 5e-5
_CHUNK = 4096


def _det(rows: NDArray) -> NDArray:
    return (np.cross(rows[..., 0, :], rows[..., 1, :]) * rows[..., 2, :]).sum(axis=-1)


def _corner_step(
    displacements: NDArray, mobility: NDArray, incident: NDArray,
    chords: NDArray, reference: NDArray,
) -> NDArray:
    """Minimize the squared negative part of the linearization-scaled corner bounds."""
    from scipy.optimize import minimize

    edges, index = np.unique(incident, return_inverse=True)
    index = index.reshape(-1, 3)
    weight = mobility[edges, None]
    origin = displacements[edges]

    def constraints(x: NDArray) -> tuple[NDArray, NDArray]:
        # At vertex i the three outgoing rows are chord_ij + 4 delta_ij.
        rows = chords + 4 * (origin + weight * x.reshape(-1, 3))[index]
        cofactor = np.cross(rows[:, [1, 2, 0]], rows[:, [2, 0, 1]])
        gradient = cofactor * (4 / reference)[:, None, None]
        relative = (rows[:, 0] * gradient[:, 0]).sum(axis=1) * .25
        return np.minimum(relative - .14, 0.), gradient

    initial = np.zeros(3 * len(edges))
    _, gradient = constraints(initial)
    norm = 1. / np.maximum(np.sum((gradient * weight[index])**2, axis=(1, 2)), 1.e-10)

    def objective(x: NDArray) -> tuple[float, NDArray]:
        residual, local = constraints(x)
        scaled = norm * residual
        value = scaled @ residual + _PENALTY * (x @ x)
        # Each edge is a single unknown, even across a material jump.
        contributions = scaled[:, None, None] * local
        grad = np.array([
            np.bincount(index.ravel(), weights=axis.ravel(), minlength=len(edges))
            for axis in contributions.transpose(2, 0, 1)
        ]).T * weight
        return .5 * value, grad.ravel() + _PENALTY * x

    result = minimize(
        objective, initial, jac=True, method="L-BFGS-B",
        options={"maxiter": 125, "ftol": 1.e-12, "gtol": 1.e-7},
    )
    # A finite intermediate step may be useful at the iteration limit. Only
    # the subsequent all-cell test can certify the result.
    if not np.isfinite(result.x).all() or not np.isfinite(result.fun):
        raise ValueError(f"Nonfinite shell corner correction: {result.message}")
    displacements[edges] += weight * result.x.reshape(-1, 3)
    return edges


def _protect_corners(
    vertices: NDArray, cells: NDArray, edge_ids: NDArray,
    displacements: NDArray, mobility: NDArray,
) -> int:
    """Add constraints near a fold, retaining them while adjacent cells move."""
    full = np.arange(len(cells))
    pool = full
    active = np.zeros((4, len(cells)), dtype=bool)
    steps = 0
    for _ in range(18):
        incidents, chords, references = [], [], []
        minimum = 1.
        for i, others in enumerate(_NEIGHBOURS):
            group = cells[pool]
            incident = edge_ids[pool][:, _SLOTS[i, others]]
            chord = vertices[group[:, others]] - vertices[group[:, [i]]]
            reference = _det(chord)
            ratio = _det(chord + 4 * displacements[incident]) / reference
            minimum = min(minimum, float(ratio.min()))
            active[i, pool[ratio < .18]] = True
            selected = active[i, pool] & (mobility[incident] > 0.).any(axis=1)
            if np.any(selected):
                incidents.append(incident[selected])
                chords.append(chord[selected])
                references.append(reference[selected])
        if minimum > .11:
            if len(pool) == len(full):
                return steps
            pool = full
            continue
        if not incidents:
            break
        moved = _corner_step(
            displacements, mobility, np.concatenate(incidents),
            np.concatenate(chords), np.concatenate(references),
        )
        steps += 1
        affected = np.zeros(len(displacements), dtype=bool)
        affected[moved] = True
        pool = np.flatnonzero(affected[edge_ids].any(axis=1) | active.any(axis=0))
    raise ValueError(f"Shell corner correction failed at relative determinant {minimum:.6g}")


def _bernstein_basis() -> tuple[NDArray, NDArray]:
    """Edge shape derivatives and cubic interpolation for the correction gradient."""
    powers = np.array([a for a in product(range(4), repeat=4) if sum(a) == 3])
    grid = powers / 3.
    factor = np.array([6. / np.prod([factorial(p) for p in a]) for a in powers])
    basis = factor * np.prod(grid[:, None, :]**powers, axis=2)
    derivative = np.vstack((-np.ones((1, 3)), np.eye(3)))
    i, j = _TET
    jac = 4 * (grid[:, i, None] * derivative[j] + grid[:, j, None] * derivative[i])
    return jac, np.linalg.inv(basis)


def _repair_mixed(
    vertices: NDArray, cells: NDArray, edge_ids: NDArray, midpoints: NDArray,
    displacements: NDArray, skin: NDArray, fixed: NDArray,
) -> int:
    """Project threatened mixed Bernstein coefficients, averaging over each edge star."""
    jac, transform = _bernstein_basis()
    full = np.arange(len(cells))
    pool = full
    steps = 0
    for _ in range(120):
        lower = _lower_bounds(vertices, cells[pool], edge_ids[pool], midpoints + displacements)
        if lower.min() > .105:
            if len(pool) == len(full):
                return steps
            pool = full
            continue
        selected = pool[lower < .112]
        corners = vertices[cells[selected]]
        affine = corners[:, 1:] - corners[:, :1]
        reference = _det(affine)
        edges = edge_ids[selected]
        rows = affine[:, None] + np.einsum("qij,tik->tqjk", jac, displacements[edges])
        coefficients = (_det(rows) @ transform.T) / reference[:, None]
        cofactor = np.cross(rows[:, :, [1, 2, 0]], rows[:, :, [2, 0, 1]])
        cofactor /= reference[:, None, None, None]
        t, k = np.nonzero(coefficients < .115)
        # Differentiate the full cubic determinant, including mixed terms.
        gradient = np.einsum("tq,qej,tqjk->tek", transform[k], jac, cofactor[t])
        incident = edges[t]
        gradient[fixed[incident]] = 0.
        weight = np.where(skin[incident], .0025, 1.)
        norm = (weight * (gradient * gradient).sum(axis=2)).sum(axis=1)
        if not len(norm) or np.any(norm <= 0.):
            raise ValueError("No admissible displacement for the shell Bernstein constraint")
        step = (.119 - coefficients[t, k]) / norm
        proposals = step[:, None, None] * gradient * weight[:, :, None]
        moved, index = np.unique(incident, return_inverse=True)
        delta = np.zeros((len(moved), 3))
        np.add.at(delta, index.ravel(), proposals.reshape(-1, 3))
        displacements[moved] += .85 * delta / np.bincount(index.ravel())[:, None]
        steps += 1
        affected = np.zeros(len(displacements), dtype=bool)
        affected[moved] = True
        pool = np.flatnonzero(affected[edge_ids].any(axis=1))
    raise ValueError(f"Shell Bernstein correction failed at relative bound {lower.min():.6g}")


def _lower_bounds(
    vertices: NDArray, cells: NDArray, edge_ids: NDArray, points: NDArray,
) -> NDArray:
    """Use Fullmag's independent polarization of det J, checking all 20 coefficients."""
    lower = np.empty(len(cells))
    for start in range(0, len(cells), _CHUNK):
        batch = slice(start, start + _CHUNK)
        local = np.concatenate((vertices[cells[batch]], points[edge_ids[batch]]), axis=1)
        quality = tet10_quality(local * 1e-9)
        lower[batch] = quality.lower_bound - quality.roundoff_margin
    return lower


def correct_edges_nm(
    vertices: NDArray, cells: NDArray, edge_ids: NDArray, midpoints: NDArray,
    candidate: NDArray, skin: NDArray, fixed: NDArray, *, tolerance_nm: float,
) -> tuple[NDArray, dict[str, object]]:
    """Accept only a globally regular candidate within the total CAD displacement budget."""
    # Load both BLAS providers before asking threadpoolctl to enumerate them.
    # A different dot-product reduction order changes the L-BFGS-B trajectory
    # and thus the P2 coordinates even with the same OCC vertices and cells.
    import scipy.optimize
    from threadpoolctl import threadpool_limits

    with threadpool_limits(limits=1, user_api="blas"):
        points, report = _correct_serial(
            vertices, cells, edge_ids, midpoints, candidate, skin, fixed, tolerance_nm,
        )
    report.update(
        correction_blas_threads=1, numpy_version=np.__version__, scipy_version=scipy.__version__,
    )
    return points, report


def _correct_serial(
    vertices: NDArray, cells: NDArray, edge_ids: NDArray, midpoints: NDArray,
    candidate: NDArray, skin: NDArray, fixed: NDArray, tolerance_nm: float,
) -> tuple[NDArray, dict[str, object]]:
    if not np.isfinite(tolerance_nm) or tolerance_nm < 0:
        raise ValueError("Expected a finite nonnegative interface_tolerance")
    if np.any(skin & fixed):
        raise ValueError("The material interface touches the exterior")
    if not np.isfinite(candidate).all():
        raise ValueError("Nonfinite shell edge coordinates")
    displacement = candidate - midpoints
    # Only the material interface is curved in the source CAD. Treat a planar
    # midpoint residual within 1e-15 m as roundoff in the OCC working coordinates.
    if np.max(np.abs(displacement[~skin]), initial=0.) > 1e-6:
        raise ValueError("Unexpected curvature outside the shell interface")
    displacement[~skin] = 0.
    # A zero displacement budget pins the CAD skin exactly. Permit
    # interior repairs even when a surface correction is forbidden.
    locked = fixed | skin if tolerance_nm == 0. else fixed
    raw = _lower_bounds(vertices, cells, edge_ids, np.where(skin[:, None], candidate, midpoints))
    corner_passes = bernstein_passes = 0
    if raw.min() <= .1:
        mobility = np.where(locked, 0., np.where(skin, _INTERFACE_SCALE, 1.))
        try:
            with np.errstate(over="raise", divide="raise", invalid="raise"):
                corner_passes = _protect_corners(vertices, cells, edge_ids, displacement, mobility)
                bernstein_passes = _repair_mixed(
                    vertices, cells, edge_ids, midpoints, displacement, skin, locked,
                )
        except FloatingPointError as exc:
            raise ValueError("Shell P2 correction outside finite FP64 range") from exc
    if np.any(displacement[fixed] != 0.):
        raise ValueError("Shell correction displaced the exterior")
    points = midpoints + displacement
    # Subtracting and adding the midpoint may otherwise move an untouched
    # control by one ulp, including in the exact zero-tolerance case.
    unchanged = skin & np.all(displacement == candidate - midpoints, axis=1)
    points[unchanged] = candidate[unchanged]
    shifts = np.linalg.norm(points[skin] - candidate[skin], axis=1)
    maximum = float(shifts.max(initial=0.))
    if maximum > tolerance_nm:
        raise ValueError(
            f"Shell P2 correction {maximum * 1e-9:.9g} m exceeds interface_tolerance "
            f"{tolerance_nm * 1e-9:.9g} m. Refine the base mesh."
        )
    return points, {
        "raw_below_limit_cells": int(np.count_nonzero(raw <= .1)),
        "raw_min_relative_det_j": float(raw.min()),
        "corner_passes": corner_passes, "bernstein_passes": bernstein_passes,
        "interface_nodes": int(shifts.size),
        "corrected_interface_nodes": int(np.count_nonzero(shifts > 1.e-6)),
        "correction_max_m": maximum * 1e-9,
        "correction_rms_m": float(np.sqrt(np.mean(shifts**2))) * 1e-9 if shifts.size else 0.,
    }
