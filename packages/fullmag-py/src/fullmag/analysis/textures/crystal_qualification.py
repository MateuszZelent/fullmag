"""Conservative finite-window evidence for a two-dimensional texture crystal."""
from __future__ import annotations

import math
from typing import Any

import numpy as np


def qualify_periodic_crystal(
    positions_m: np.ndarray, valid: np.ndarray, k_vectors_rad_m: np.ndarray, *,
    periodic_axes: tuple[bool, bool], period_vectors_m: Any, primitive_vectors_m: Any,
) -> dict[str, Any]:
    """Check a fully occupied one-site Bravais lattice on a periodic supercell.

    This qualifies a finite simulation window under explicit tolerances. It does
    not establish thermodynamic crystalline order.
    """
    def no(reason: str) -> dict[str, Any]:
        return {"qualified": False, "reason": reason}

    if primitive_vectors_m is None:
        return no("primitive_vectors_not_supplied")
    if not any(periodic_axes) or period_vectors_m is None:
        return no("periodic_support_required")
    positions = np.asarray(positions_m, dtype=float)
    mask = np.asarray(valid, dtype=bool)
    if (positions.ndim != 3 or positions.shape[2] != 2 or positions.shape[0] < 2
            or mask.shape != positions.shape[:2] or not np.all(mask)
            or not np.all(np.isfinite(positions)) or positions.shape[1] < 4):
        return no("complete_population_required")
    relative = positions - positions[0:1]
    relative -= np.mean(relative, axis=1, keepdims=True)
    reference = positions[0] + np.mean(relative, axis=0)
    fluctuations = relative - np.mean(relative, axis=0, keepdims=True)
    k = np.asarray(k_vectors_rad_m, dtype=float)
    if k.ndim != 2 or k.shape[1] != 2 or not np.all(np.isfinite(k)):
        return no("invalid_wave_vectors")
    if tuple(periodic_axes) != (True, True):
        axis = 0 if periodic_axes[0] else 1
        try:
            period = np.asarray(period_vectors_m[axis], dtype=float)
            primitive = np.asarray(primitive_vectors_m, dtype=float)
            if primitive.shape == (1, 2):
                primitive = primitive[0]
        except (ValueError, TypeError, IndexError):
            return no("invalid_lattice_vectors")
        if (period.shape != (2,) or primitive.shape != (2,) or not np.all(np.isfinite(period))
                or not np.all(np.isfinite(primitive))):
            return no("invalid_lattice_vectors")
        a_norm = float(np.linalg.norm(primitive))
        if a_norm <= 0:
            return no("degenerate_lattice_vectors")
        cells = float(period @ primitive / (a_norm * a_norm))
        count = int(round(cells))
        if (count < 4 or count != positions.shape[1] or abs(cells - count) > 1e-6
                or np.linalg.norm(period - count * primitive) > 1e-6 * a_norm):
            return no("incommensurate_supercell")
        offsets = reference - reference[0]
        indices = np.rint(offsets @ primitive / (a_norm * a_norm))
        if np.max(np.linalg.norm(offsets - indices[:, None] * primitive, axis=1)) > 1e-3 * a_norm:
            return no("reference_positions_not_on_primitive_lattice")
        if len(set((indices.astype(np.int64) % count).tolist())) != count:
            return no("duplicate_or_missing_primitive_cells")
        q = k @ period / (2 * math.pi)
        if not np.allclose(q, np.rint(q), atol=1e-6, rtol=0):
            return no("wave_vectors_not_on_supercell_reciprocal_grid")
        relative_max = float(np.max(np.linalg.norm(fluctuations, axis=2))) / a_norm
        if relative_max > 0.1:
            return no("relative_displacement_exceeds_linear_window")
        return {"qualified": True, "reason": "verified_finite_window_bravais_chain",
                "dimension": 1, "cell_count": count, "max_relative_displacement": relative_max,
                "reference_tolerance_relative": 1e-3, "displacement_limit_relative": 0.1,
                "reciprocal_grid_tolerance": 1e-6}
    try:
        p = np.asarray(period_vectors_m, dtype=float)
        a = np.asarray(primitive_vectors_m, dtype=float)
    except (ValueError, TypeError):
        return no("invalid_lattice_vectors")
    if (p.shape != (2, 2) or a.shape != (2, 2) or not np.all(np.isfinite(p))
            or not np.all(np.isfinite(a))):
        return no("invalid_lattice_vectors")
    for mat in (p, a):
        scale = float(np.linalg.norm(mat[0]) * np.linalg.norm(mat[1]))
        if scale <= 0 or abs(float(np.linalg.det(mat))) <= 1e-10 * scale:
            return no("degenerate_lattice_vectors")
    cells = p @ np.linalg.inv(a)
    if not np.allclose(cells, np.rint(cells), atol=1e-6, rtol=0):
        return no("incommensurate_supercell")
    cell_count = int(round(abs(float(np.linalg.det(np.rint(cells))))))
    if cell_count < 4 or cell_count != positions.shape[1]:
        return no("one_site_per_primitive_cell_required")
    # Use a short lattice vector as the scale for the geometric tolerance.
    shortest = min(float(np.linalg.norm(i*a[0] + j*a[1]))
                   for i in range(-2, 3) for j in range(-2, 3) if i or j)
    if shortest <= 0:
        return no("degenerate_lattice_vectors")
    offset = reference - reference[0]
    lattice_index = np.rint(offset @ np.linalg.inv(a))
    error = np.linalg.norm(offset - lattice_index @ a, axis=1)
    if float(np.max(error)) > 1e-3 * shortest:
        return no("reference_positions_not_on_primitive_lattice")
    # Distinct lattice points modulo the supercell must cover every cell.
    fraction = (lattice_index @ a) @ np.linalg.inv(p)
    fraction = np.mod(fraction, 1.0)
    fraction[np.isclose(fraction, 1.0, atol=1e-8, rtol=0)] = 0.0
    if len({tuple(row) for row in np.round(fraction, 8)}) != cell_count:
        return no("duplicate_or_missing_primitive_cells")
    k = np.asarray(k_vectors_rad_m, dtype=float)
    if k.ndim != 2 or k.shape[1] != 2 or not np.all(np.isfinite(k)):
        return no("invalid_wave_vectors")
    indices = k @ p.T / (2 * math.pi)
    if not np.allclose(indices, np.rint(indices), atol=1e-6, rtol=0):
        return no("wave_vectors_not_on_supercell_reciprocal_grid")
    relative_max = float(np.max(np.linalg.norm(fluctuations, axis=2))) / shortest
    if relative_max > 0.1:
        return no("relative_displacement_exceeds_linear_window")
    return {"qualified": True, "reason": "verified_finite_window_bravais_lattice",
            "dimension": 2, "cell_count": cell_count, "max_relative_displacement": relative_max,
            "reference_tolerance_relative": 1e-3, "displacement_limit_relative": 0.1,
            "reciprocal_grid_tolerance": 1e-6}
