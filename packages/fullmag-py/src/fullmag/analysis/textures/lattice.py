"""2D/1D magnetic-texture lattice structure, order parameters, defects, and strain (Task 11).

Supports skyrmion lattices, 1D chains, and nanodisk vortex arrays under open or
periodic boundary conditions. Accepts NumPy coordinate arrays, mappings, or
duck-typed ``TextureDetectionV1`` / ``TextureTrackSampleV1`` objects without
importing ``models.py``.
"""

from __future__ import annotations

from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field
import math
from typing import Any, Literal

import numpy as np
from numpy.typing import NDArray

ConvexHull: Any = None
Delaunay: Any = None
QhullError: Any = RuntimeError
Voronoi: Any = None


SymmetryKind = Literal["auto", "hexagonal", "square", "chain", "chain_1d"]

_UNCERTAIN_QUALITY_CODES = frozenset(
    {
        "ambiguous",
        "under_resolved",
        "not_identifiable",
        "insufficient_sampling",
        "missing_frame",
    }
)


def _require_scipy_spatial() -> None:
    global ConvexHull, Delaunay, QhullError, Voronoi
    if Voronoi is not None and Delaunay is not None and ConvexHull is not None:
        return
    try:
        from scipy.spatial import (
            ConvexHull as _ConvexHull,
            Delaunay as _Delaunay,
            QhullError as _QhullError,
            Voronoi as _Voronoi,
        )
    except ImportError as exc:
        raise RuntimeError(
            "fullmag.analysis.textures.lattice requires scipy (install optional "
            "dependency group 'fullmag[textures]')."
        ) from exc
    ConvexHull = _ConvexHull
    Delaunay = _Delaunay
    QhullError = _QhullError
    Voronoi = _Voronoi


def _get_attr_or_key(item: Any, *names: str, default: Any = None) -> Any:
    if isinstance(item, Mapping):
        for name in names:
            if name in item and item[name] is not None:
                return item[name]
        return default
    for name in names:
        val = getattr(item, name, None)
        if val is not None:
            return val
    return default


def _extract_2d_point(item: Any) -> tuple[float, float]:
    pt = _get_attr_or_key(item, "unwrapped_m", "center_m", "centre_m", "wrapped_m", "position_m")
    if pt is not None:
        arr = np.asarray(pt, dtype=np.float64).ravel()
        if arr.size < 2 or not np.all(np.isfinite(arr[:2])):
            raise ValueError("Detection/sample position must contain at least 2 finite coordinates")
        return float(arr[0]), float(arr[1])
    x = _get_attr_or_key(item, "x_m", "x")
    y = _get_attr_or_key(item, "y_m", "y")
    if x is not None and y is not None:
        xf, yf = float(x), float(y)
        if not (math.isfinite(xf) and math.isfinite(yf)):
            raise ValueError("Detection/sample x_m, y_m must be finite")
        return xf, yf
    arr = np.asarray(item, dtype=np.float64).ravel()
    if arr.size != 2 or not np.all(np.isfinite(arr)):
        raise ValueError("Expected a 2D coordinate pair or duck-typed detection object")
    return float(arr[0]), float(arr[1])


@dataclass(frozen=True)
class LatticeAnalysisConfig:
    """Configuration for 2D/1D magnetic-texture lattice analysis."""

    expected_symmetry: SymmetryKind = "auto"
    symmetry: SymmetryKind | None = None
    period_vectors_m: NDArray[np.float64] | Sequence[Sequence[float]] | None = None
    periodic_axes: tuple[bool, bool] = (False, False)
    bounds_m: tuple[tuple[float, float], tuple[float, float]] | None = None
    min_ridge_fraction: float = 0.14
    max_shell_distance_ratio: float = 1.55
    quad_diagonal_distance_ratio: float = 1.30
    square_shell_cutoff_ratio: float | None = None
    quad_diagonal_angle_sum_rad: float = math.radians(155.0)
    exclude_boundary_cells: bool = True
    boundary_margin_lattice_units: float = 1.15
    vacancy_circumradius_ratio: float = 0.84
    pair_correlation_bins: int = 32
    gr_bin_width_m: float | None = None

    def __post_init__(self) -> None:
        sym = self.symmetry if self.symmetry is not None else self.expected_symmetry
        if sym == "chain_1d":
            sym = "chain"
        if sym not in ("auto", "hexagonal", "square", "chain"):
            raise ValueError(f"Unsupported symmetry {sym!r}")
        object.__setattr__(self, "expected_symmetry", sym)
        object.__setattr__(self, "symmetry", sym)
        if self.square_shell_cutoff_ratio is not None:
            ratio = float(self.square_shell_cutoff_ratio)
            if not (1.05 <= ratio < 1.40):
                raise ValueError("square_shell_cutoff_ratio must lie in [1.05, 1.40)")
            object.__setattr__(self, "quad_diagonal_distance_ratio", ratio)
        if self.gr_bin_width_m is not None and float(self.gr_bin_width_m) <= 0.0:
            raise ValueError("gr_bin_width_m must be positive")


@dataclass(frozen=True)
class LatticeNeighborBond:
    """Directed first-shell bond from primary site ``source_index`` to ``target_index``."""

    source_index: int
    target_index: int
    source_id: str
    target_id: str
    image_shift: tuple[int, int]
    displacement_m: tuple[float, float]
    distance_m: float
    angle_rad: float
    voronoi_ridge_length_m: float


@dataclass(frozen=True)
class BurgersCircuitResult:
    """Topological Burgers circuit around a candidate defect core."""

    center_indices: tuple[int, ...]
    circuit_indices: tuple[int, ...]
    burgers_lattice_steps: tuple[int, int]
    burgers_vector_m: NDArray[np.float64]
    reference_basis_m: NDArray[np.float64]
    mean_step_snap_residual_m: float


@dataclass(frozen=True)
class BulkDisclination:
    """Bulk coordination defect (excluded on open boundaries)."""

    site_index: int
    site_id: str
    position_m: tuple[float, float]
    coordination: int
    reference_coordination: int
    disclination_charge: int


@dataclass(frozen=True)
class DislocationPair57:
    """Paired 5-7 disclination dipole candidate in a 6-coordinated lattice."""

    index_5: int
    index_7: int
    id_5: str
    id_7: str
    separation_m: float
    dipole_vector_m: tuple[float, float]
    burgers_circuit: BurgersCircuitResult | None


@dataclass(frozen=True)
class PairCorrelationResult:
    """Radial pair distribution function g(r) normalized by available ring area."""

    r_edges_m: NDArray[np.float64]
    r_centers_m: NDArray[np.float64]
    g_r: NDArray[np.float64]
    mean_available_ring_area_m2: NDArray[np.float64]
    density_per_m2: float


@dataclass(frozen=True)
class StructureFactorResult:
    """Static structure factor of texture centers S_R(k) = |sum_j exp(-i k . R_j)|^2 / N."""

    k_vectors_rad_m: NDArray[np.float64]
    s_k: NDArray[np.float64]
    complex_amplitudes: NDArray[np.complex128]


@dataclass(frozen=True)
class StrainFieldResult:
    """Local and global deformation gradient and strain relative to a reference lattice."""

    local_deformation_gradients: NDArray[np.float64]
    local_small_strains: NDArray[np.float64]
    local_green_lagrange_strains: NDArray[np.float64]
    local_rotations_rad: NDArray[np.float64]
    fit_residual_rms_m: NDArray[np.float64]
    global_deformation_gradient: NDArray[np.float64]
    global_small_strain: NDArray[np.float64]
    global_residual_rms_m: float


@dataclass(frozen=True)
class ChainOrderResult:
    """1D chain spacing, transverse wandering, rank ordering, and translational order."""

    axis_unit: NDArray[np.float64]
    longitudinal_s_m: NDArray[np.float64]
    transverse_u_m: NDArray[np.float64]
    ordered_indices: NDArray[np.int64]
    ordered_ids: tuple[str, ...]
    spacings_m: NDArray[np.float64]
    mean_spacing_m: float
    spacing_std_m: float
    spacing_cv: float
    transverse_rms_m: float
    rank_inversions: int
    translational_order_modulus: float


@dataclass(frozen=True)
class LatticeResult:
    """Complete structural and defect summary of a 2D/1D magnetic texture assembly."""

    schema_version: str
    site_ids: tuple[str, ...]
    object_ids: tuple[str | None, ...]
    positions_m: NDArray[np.float64]
    site_count: int
    resolved_symmetry: str
    first_shell_criterion: str
    is_boundary: NDArray[np.bool_]
    cell_quality: tuple[str, ...]
    voronoi_cell_areas_m2: NDArray[np.float64]
    voronoi_polygons_m: tuple[NDArray[np.float64] | None, ...]
    delaunay_simplices: NDArray[np.int64]
    neighbors: tuple[tuple[LatticeNeighborBond, ...], ...]
    coordination_numbers: NDArray[np.int64]
    nearest_neighbor_distances_m: NDArray[np.float64]
    lattice_constant_median_m: float
    lattice_constant_std_m: float
    bond_angles_rad: NDArray[np.float64]
    psi4_local: NDArray[np.complex128]
    psi6_local: NDArray[np.complex128]
    psi4_mean_complex: complex
    psi6_mean_complex: complex
    psi4_modulus_of_mean: float
    psi4_mean_of_modulus: float
    psi6_modulus_of_mean: float
    psi6_mean_of_modulus: float
    domain_orientation_psi4_rad: float
    domain_orientation_psi6_rad: float
    bulk_disclinations: tuple[BulkDisclination, ...]
    dislocation_pairs_5_7: tuple[DislocationPair57, ...]
    vacancy_candidates_m: NDArray[np.float64]
    uncertain_detection_ids: tuple[str, ...]
    pair_correlation: PairCorrelationResult | None = None
    chain_order: ChainOrderResult | None = None
    strain: StrainFieldResult | None = None
    metadata: dict[str, Any] = field(default_factory=dict)


@dataclass(frozen=True)
class VortexArrayResult:
    """Separates fixed nanodisk array geometry from internal vortex-core displacements."""

    disk_ids: tuple[str, ...]
    core_ids: tuple[str, ...]
    disk_centers_m: NDArray[np.float64]
    core_positions_m: NDArray[np.float64]
    core_displacements_m: NDArray[np.float64]
    normalized_core_shifts: NDArray[np.float64] | None
    polarities: NDArray[np.int64]
    circulations: NDArray[np.int64]
    disk_lattice: LatticeResult
    nearest_neighbor_polarity_correlation: float | None
    nearest_neighbor_displacement_correlation: float | None


def _unwrap_texture_result_detections(
    detections_or_positions: Any,
    *,
    frame_id: str | None = None,
    frame_index: int = 0,
) -> Any:
    """Extract single-frame detections when given a TextureResultV1 or TextureFrameResultV1."""
    if isinstance(detections_or_positions, np.ndarray):
        return detections_or_positions

    # TextureFrameResultV1-like object
    if hasattr(detections_or_positions, "detections") and hasattr(
        detections_or_positions, "scene_class"
    ):
        return [
            d
            for d in getattr(detections_or_positions, "detections", ())
            if _get_attr_or_key(d, "center_m", "unwrapped_m", "wrapped_m") is not None
        ]

    is_result_obj = hasattr(detections_or_positions, "detections_for_frame") or (
        hasattr(detections_or_positions, "detections")
        and hasattr(detections_or_positions, "tracks")
    )
    is_result_map = (
        isinstance(detections_or_positions, Mapping)
        and detections_or_positions.get("schema") == "fullmag.magnetic_textures.v1"
    )
    if not (is_result_obj or is_result_map):
        return detections_or_positions

    all_dets = list(_get_attr_or_key(detections_or_positions, "detections", default=()) or ())
    all_trks = list(_get_attr_or_key(detections_or_positions, "tracks", default=()) or ())
    f_sums = list(_get_attr_or_key(detections_or_positions, "frame_summaries", default=()) or ())

    target_fid = frame_id
    if target_fid is None and f_sums:
        if not (-len(f_sums) <= frame_index < len(f_sums)):
            raise IndexError("frame_index out of range for TextureResultV1.frame_summaries")
        target_fid = _get_attr_or_key(f_sums[frame_index], "frame_id")

    selected: list[Any] = []
    if target_fid is not None:
        if hasattr(detections_or_positions, "detections_for_frame"):
            selected = list(detections_or_positions.detections_for_frame(target_fid))
        else:
            selected = [d for d in all_dets if _get_attr_or_key(d, "frame_id") == target_fid]
        if not selected and f_sums:
            for fs in f_sums:
                if _get_attr_or_key(fs, "frame_id") == target_fid:
                    selected = list(_get_attr_or_key(fs, "detections", default=()) or ())
                    break
        if not selected and all_trks:
            selected = [s for s in all_trks if _get_attr_or_key(s, "frame_id") == target_fid]
    elif all_dets:
        first_fid = _get_attr_or_key(all_dets[0], "frame_id")
        selected = (
            [d for d in all_dets if _get_attr_or_key(d, "frame_id") == first_fid]
            if first_fid
            else all_dets
        )
    elif all_trks:
        first_fid = _get_attr_or_key(all_trks[0], "frame_id")
        selected = (
            [s for s in all_trks if _get_attr_or_key(s, "frame_id") == first_fid]
            if first_fid
            else all_trks
        )

    return [
        item
        for item in selected
        if _get_attr_or_key(item, "unwrapped_m", "center_m", "centre_m", "wrapped_m", "x_m")
        is not None
    ]


def _parse_sites(
    detections_or_positions: Any,
    *,
    ids: Sequence[str] | None = None,
    frame_id: str | None = None,
    frame_index: int = 0,
) -> tuple[
    NDArray[np.float64],
    tuple[str, ...],
    tuple[str | None, ...],
    tuple[str, ...],
    NDArray[np.int64],
    NDArray[np.int64],
]:
    detections_or_positions = _unwrap_texture_result_detections(
        detections_or_positions, frame_id=frame_id, frame_index=frame_index
    )
    if isinstance(detections_or_positions, np.ndarray) and detections_or_positions.ndim == 2:
        if detections_or_positions.shape[1] != 2:
            raise ValueError("Coordinate array must have shape (N, 2)")
        positions = np.asarray(detections_or_positions, dtype=np.float64)
        if not np.all(np.isfinite(positions)):
            raise ValueError("All site coordinates must be finite")
        n = len(positions)
        site_ids = tuple(ids) if ids is not None else tuple(f"site_{i}" for i in range(n))
        if len(site_ids) != n:
            raise ValueError("ids length must match number of positions")
        return (
            positions,
            site_ids,
            tuple([None] * n),
            tuple(),
            np.ones(n, dtype=np.int64),
            np.ones(n, dtype=np.int64),
        )

    seq = list(detections_or_positions)
    n = len(seq)
    if n == 0:
        return (
            np.zeros((0, 2), dtype=np.float64),
            tuple(),
            tuple(),
            tuple(),
            np.zeros(0, dtype=np.int64),
            np.zeros(0, dtype=np.int64),
        )

    coords = np.empty((n, 2), dtype=np.float64)
    extracted_ids: list[str] = []
    object_ids: list[str | None] = []
    uncertain: list[str] = []
    polarities = np.ones(n, dtype=np.int64)
    circulations = np.ones(n, dtype=np.int64)

    for idx, item in enumerate(seq):
        coords[idx] = _extract_2d_point(item)
        raw_id = (
            ids[idx]
            if ids is not None
            else _get_attr_or_key(item, "detection_id", "track_id", "id", default=f"site_{idx}")
        )
        sid = str(raw_id)
        extracted_ids.append(sid)
        obj_id = _get_attr_or_key(item, "object_id")
        object_ids.append(str(obj_id) if obj_id is not None else None)

        quality = _get_attr_or_key(item, "quality", "status")
        reason_codes = _get_attr_or_key(item, "reason_codes", default=())
        is_unc = False
        if isinstance(quality, str) and quality in _UNCERTAIN_QUALITY_CODES:
            is_unc = True
        elif isinstance(quality, Mapping):
            is_unc = any(str(v) in _UNCERTAIN_QUALITY_CODES for v in quality.values())
        if isinstance(reason_codes, (list, tuple, set)):
            if any(str(code) in _UNCERTAIN_QUALITY_CODES for code in reason_codes):
                is_unc = True
        if is_unc:
            uncertain.append(sid)

        pol = _get_attr_or_key(item, "polarity", default=1)
        circ = _get_attr_or_key(item, "circulation", default=1)
        polarities[idx] = -1 if float(pol) < 0.0 else 1
        circulations[idx] = -1 if float(circ) < 0.0 else 1

    return (
        coords,
        tuple(extracted_ids),
        tuple(object_ids),
        tuple(uncertain),
        polarities,
        circulations,
    )


def _validate_period_vectors(
    period_vectors_m: NDArray[np.float64] | Sequence[Sequence[float]] | None,
    periodic_axes: tuple[bool, bool],
) -> NDArray[np.float64] | None:
    if not any(periodic_axes):
        return None
    if period_vectors_m is None:
        raise ValueError(
            "period_vectors_m is required when periodic_axes enables PBC; "
            "PBC is never inferred implicitly from a bounding box."
        )
    mat = np.asarray(period_vectors_m, dtype=np.float64)
    if mat.shape != (2, 2) or not np.all(np.isfinite(mat)):
        raise ValueError("period_vectors_m must be a finite 2x2 matrix of row lattice vectors")
    det = float(np.linalg.det(mat))
    if abs(det) <= 1.0e-30:
        raise ValueError("period_vectors_m must be linearly independent (non-zero area)")
    return mat


def _wrap_periodic_positions(
    positions_m: NDArray[np.float64],
    period_matrix: NDArray[np.float64] | None,
    periodic_axes: tuple[bool, bool],
) -> NDArray[np.float64]:
    if period_matrix is None or not any(periodic_axes):
        return positions_m.copy()
    # Row vectors a1 = period_matrix[0], a2 = period_matrix[1]: R = frac @ period_matrix
    inv_period = np.linalg.inv(period_matrix)
    frac = positions_m @ inv_period
    for axis in range(2):
        if periodic_axes[axis]:
            frac[:, axis] = np.mod(frac[:, axis], 1.0)
    return frac @ period_matrix


def _minimum_image_delta(
    delta_m: NDArray[np.float64],
    period_matrix: NDArray[np.float64] | None,
    periodic_axes: tuple[bool, bool],
) -> NDArray[np.float64]:
    if period_matrix is None or not any(periodic_axes):
        return delta_m
    # Reduce the active lattice basis before testing neighboring images. Rounding
    # fractional coordinates separately is incorrect for oblique cells.
    vectors = [np.asarray(period_matrix[i], dtype=np.float64).copy()
               for i in range(2) if periodic_axes[i]]
    if len(vectors) == 1:
        v = vectors[0]
        shift = np.rint(np.sum(delta_m * v, axis=-1) / float(v @ v))
        return delta_m - shift[..., None] * v
    a, b = vectors
    for _ in range(100):
        if float(b @ b) < float(a @ a):
            a, b = b, a
        mu = int(np.rint(float(a @ b) / float(a @ a)))
        if mu == 0:
            break
        b = b - mu * a
    else:
        raise ValueError("Periodic lattice basis reduction did not converge")
    basis = np.stack((a, b))
    frac = delta_m @ np.linalg.inv(basis)
    center = np.rint(frac)
    best = np.asarray(delta_m - center @ basis)
    best_sq = np.sum(best * best, axis=-1)
    for i in (-1, 0, 1):
        for j in (-1, 0, 1):
            candidate = delta_m - (center + np.array([i, j])) @ basis
            sq = np.sum(candidate * candidate, axis=-1)
            use = sq < best_sq
            best = np.where(use[..., None], candidate, best)
            best_sq = np.where(use, sq, best_sq)
    return best


def _circle_box_arc_fraction(
    cx: float,
    cy: float,
    radius: float,
    x_min: float,
    x_max: float,
    y_min: float,
    y_max: float,
) -> float:
    """Exact fraction of circle perimeter (cx + r cos t, cy + r sin t) inside [x_min, x_max] x [y_min, y_max]."""
    if radius <= 0.0:
        return 1.0 if (x_min <= cx <= x_max and y_min <= cy <= y_max) else 0.0
    if (
        cx - radius >= x_min
        and cx + radius <= x_max
        and cy - radius >= y_min
        and cy + radius <= y_max
    ):
        return 1.0
    if (
        cx + radius <= x_min
        or cx - radius >= x_max
        or cy + radius <= y_min
        or cy - radius >= y_max
    ):
        return 0.0

    # Collect all boundary-crossing angles on [0, 2*pi) and test exact midpoint of each arc!
    angles: list[float] = [0.0, 2.0 * math.pi]

    def _add_x_Boundary(xb: float) -> None:
        u = (xb - cx) / radius
        if -1.0 < u < 1.0:
            a = math.acos(u)
            angles.append(a)
            angles.append(2.0 * math.pi - a)

    def _add_y_boundary(yb: float) -> None:
        v = (yb - cy) / radius
        if -1.0 < v < 1.0:
            a = math.asin(v)
            a1 = a if a >= 0.0 else a + 2.0 * math.pi
            a2 = (math.pi - a) % (2.0 * math.pi)
            angles.append(a1)
            angles.append(a2)

    _add_x_Boundary(x_min)
    _add_x_Boundary(x_max)
    _add_y_boundary(y_min)
    _add_y_boundary(y_max)

    angles.sort()
    inside_rad = 0.0
    eps = 1.0e-12
    for k in range(len(angles) - 1):
        t0, t1 = angles[k], angles[k + 1]
        if t1 - t0 <= eps:
            continue
        tm = 0.5 * (t0 + t1)
        px = cx + radius * math.cos(tm)
        py = cy + radius * math.sin(tm)
        if (x_min - 1.0e-15 <= px <= x_max + 1.0e-15) and (
            y_min - 1.0e-15 <= py <= y_max + 1.0e-15
        ):
            inside_rad += t1 - t0
    return max(0.0, min(1.0, inside_rad / (2.0 * math.pi)))


def _available_annulus_area_box(
    cx: float,
    cy: float,
    r_inner: float,
    r_outer: float,
    bounds_m: tuple[tuple[float, float], tuple[float, float]],
) -> float:
    """4-point Gauss-Legendre radial quadrature of exact analytic circle-box arc length."""
    (x_min, x_max), (y_min, y_max) = bounds_m
    nodes = (-0.8611363115940526, -0.3399810435848563, 0.3399810435848563, 0.8611363115940526)
    weights = (0.3478548451374538, 0.6521451548625461, 0.6521451548625461, 0.3478548451374538)
    half = 0.5 * (r_outer - r_inner)
    mid = 0.5 * (r_outer + r_inner)
    area = 0.0
    for xi, wi in zip(nodes, weights):
        r = mid + half * xi
        frac = _circle_box_arc_fraction(cx, cy, r, x_min, x_max, y_min, y_max)
        area += wi * (2.0 * math.pi * r * frac)
    return half * area


def compute_pair_correlation(
    detections_or_positions: Sequence[Any] | NDArray[np.floating],
    *,
    r_edges_m: Sequence[float] | NDArray[np.floating] | None = None,
    n_bins: int = 32,
    r_max_m: float | None = None,
    bounds_m: tuple[tuple[float, float], tuple[float, float]] | None = None,
    period_vectors_m: NDArray[np.float64] | Sequence[Sequence[float]] | None = None,
    periodic_axes: tuple[bool, bool] = (False, False),
) -> PairCorrelationResult:
    """Compute g(r) normalized by exact available ring area inside the sample domain."""
    positions, _, _, _, _, _ = _parse_sites(detections_or_positions)
    n = len(positions)
    if n < 2:
        edges = (
            np.asarray(r_edges_m, dtype=np.float64)
            if r_edges_m is not None
            else np.linspace(0.0, 1.0e-9, max(2, n_bins + 1))
        )
        centers = 0.5 * (edges[:-1] + edges[1:])
        return PairCorrelationResult(
            r_edges_m=edges,
            r_centers_m=centers,
            g_r=np.zeros_like(centers),
            mean_available_ring_area_m2=np.zeros_like(centers),
            density_per_m2=0.0,
        )

    period_mat = _validate_period_vectors(period_vectors_m, periodic_axes)
    pos = _wrap_periodic_positions(positions, period_mat, periodic_axes)

    if period_mat is not None and all(periodic_axes):
        domain_area = abs(float(np.linalg.det(period_mat)))
        inferred_rmax = 0.48 * min(
            float(np.linalg.norm(period_mat[0])),
            float(np.linalg.norm(period_mat[1])),
        )
        effective_bounds = None
    else:
        if bounds_m is not None:
            (x_min, x_max), (y_min, y_max) = bounds_m
        else:
            x_min, y_min = np.min(pos, axis=0)
            x_max, y_max = np.max(pos, axis=0)
        dx = max(float(x_max - x_min), 1.0e-18)
        dy = max(float(y_max - y_min), 1.0e-18)
        domain_area = dx * dy
        inferred_rmax = 0.48 * min(dx, dy)
        effective_bounds = ((float(x_min), float(x_max)), (float(y_min), float(y_max)))

    if r_edges_m is not None:
        edges = np.asarray(r_edges_m, dtype=np.float64)
        if edges.ndim != 1 or edges.size < 2 or np.any(np.diff(edges) <= 0.0):
            raise ValueError("r_edges_m must be a strictly increasing 1D array")
    else:
        rmax = float(r_max_m) if r_max_m is not None else max(inferred_rmax, 1.0e-12)
        edges = np.linspace(0.0, rmax, n_bins + 1, dtype=np.float64)

    centers = 0.5 * (edges[:-1] + edges[1:])
    nb = len(centers)
    density = (n - 1) / domain_area

    diff = pos[None, :, :] - pos[:, None, :]
    diff = _minimum_image_delta(diff, period_mat, periodic_axes)
    dists = np.linalg.norm(diff, axis=-1)

    g_accum = np.zeros(nb, dtype=np.float64)
    weight_counts = np.zeros(nb, dtype=np.int64)
    area_accum = np.zeros(nb, dtype=np.float64)

    full_areas = math.pi * (edges[1:] ** 2 - edges[:-1] ** 2)

    for i in range(n):
        row = np.delete(dists[i], i)
        counts, _ = np.histogram(row, bins=edges)
        for b in range(nb):
            if effective_bounds is None:
                avail_area = float(full_areas[b])
            elif any(periodic_axes):
                # 1D periodic, 1D open strip along open axis
                (x_min, x_max), (y_min, y_max) = effective_bounds
                r_hi = float(edges[b + 1])
                box_1d = (
                    ((-10.0 * r_hi + pos[i, 0], 10.0 * r_hi + pos[i, 0]), (y_min, y_max))
                    if periodic_axes[0]
                    else ((x_min, x_max), (-10.0 * r_hi + pos[i, 1], 10.0 * r_hi + pos[i, 1]))
                )
                avail_area = _available_annulus_area_box(
                    float(pos[i, 0]), float(pos[i, 1]), float(edges[b]), float(edges[b + 1]), box_1d
                )
            else:
                avail_area = _available_annulus_area_box(
                    float(pos[i, 0]),
                    float(pos[i, 1]),
                    float(edges[b]),
                    float(edges[b + 1]),
                    effective_bounds,
                )
            if avail_area > 1.0e-30 * float(full_areas[b]):
                g_accum[b] += counts[b] / (density * avail_area)
                area_accum[b] += avail_area
                weight_counts[b] += 1

    g_r = np.divide(
        g_accum,
        weight_counts,
        out=np.zeros(nb, dtype=np.float64),
        where=weight_counts > 0,
    )
    mean_areas = np.divide(
        area_accum,
        weight_counts,
        out=np.zeros(nb, dtype=np.float64),
        where=weight_counts > 0,
    )
    return PairCorrelationResult(
        r_edges_m=edges,
        r_centers_m=centers,
        g_r=g_r,
        mean_available_ring_area_m2=mean_areas,
        density_per_m2=float(n / domain_area),
    )


def compute_structure_factor(
    detections_or_positions: Sequence[Any] | NDArray[np.floating],
    *,
    k_vectors_rad_m: NDArray[np.floating] | Sequence[Sequence[float]],
) -> StructureFactorResult:
    """Compute center structure factor S_R(k) = |sum_j exp(-i k . R_j)|^2 / N."""
    positions, _, _, _, _, _ = _parse_sites(detections_or_positions)
    k_arr = np.asarray(k_vectors_rad_m, dtype=np.float64)
    if k_arr.ndim != 2 or k_arr.shape[1] != 2:
        raise ValueError("k_vectors_rad_m must have shape (Nk, 2)")
    n = len(positions)
    if n == 0:
        return StructureFactorResult(
            k_vectors_rad_m=k_arr,
            s_k=np.zeros(len(k_arr), dtype=np.float64),
            complex_amplitudes=np.zeros(len(k_arr), dtype=np.complex128),
        )
    phases = k_arr @ positions.T  # (Nk, N)
    amps = np.sum(np.exp(-1j * phases), axis=1)
    s_k = (np.abs(amps) ** 2) / float(n)
    return StructureFactorResult(
        k_vectors_rad_m=k_arr,
        s_k=np.asarray(s_k, dtype=np.float64),
        complex_amplitudes=np.asarray(amps, dtype=np.complex128),
    )


def analyze_chain_order(
    detections_or_positions: Sequence[Any] | NDArray[np.floating],
    *,
    ids: Sequence[str] | None = None,
    chain_axis: Sequence[float] | None = None,
    periodic_length_m: float | None = None,
) -> ChainOrderResult:
    """Measure 1D chain spacing, transverse wandering, rank inversions, and order."""
    positions, site_ids, _, _, _, _ = _parse_sites(detections_or_positions, ids=ids)
    n = len(positions)
    if n == 0:
        raise ValueError("analyze_chain_order requires at least 1 site")

    centroid = np.mean(positions, axis=0)
    centered = positions - centroid
    if chain_axis is not None:
        axis = np.asarray(chain_axis, dtype=np.float64).ravel()
        if axis.size != 2 or np.linalg.norm(axis) <= 0.0:
            raise ValueError("chain_axis must be a non-zero 2D vector")
        axis = axis / float(np.linalg.norm(axis))
    elif n >= 2:
        _, _, vt = np.linalg.svd(centered, full_matrices=False)
        axis = vt[0]
        # Canonically orient axis so final-minus-initial projection is non-negative
        if float((positions[-1] - positions[0]) @ axis) < 0.0:
            axis = -axis
    else:
        axis = np.array([1.0, 0.0], dtype=np.float64)

    normal = np.array([-axis[1], axis[0]], dtype=np.float64)
    s_raw = (positions - positions[0]) @ axis
    u_raw = centered @ normal

    if periodic_length_m is not None:
        if periodic_length_m <= 0.0:
            raise ValueError("periodic_length_m must be positive")
        s_raw = np.mod(s_raw, float(periodic_length_m))

    order = np.argsort(s_raw, kind="mergesort")
    s_sorted = s_raw[order]
    ordered_ids = tuple(site_ids[int(k)] for k in order)

    # Count rank inversions relative to input ordering
    inversions = 0
    for a in range(n):
        for b in range(a + 1, n):
            if int(order[a]) > int(order[b]):
                inversions += 1

    if n >= 2:
        spacings = np.diff(s_sorted)
        if periodic_length_m is not None:
            wrap_gap = float(periodic_length_m) - (s_sorted[-1] - s_sorted[0])
            spacings = np.append(spacings, wrap_gap)
        mean_sp = float(np.mean(spacings))
        std_sp = float(np.std(spacings))
        cv = std_sp / mean_sp if mean_sp > 0.0 else 0.0
        if mean_sp > 0.0:
            q_1d = 2.0 * math.pi / mean_sp
            trans_order = float(np.abs(np.mean(np.exp(1j * q_1d * (s_sorted - s_sorted[0])))))
        else:
            trans_order = 0.0
    else:
        spacings = np.zeros(0, dtype=np.float64)
        mean_sp = 0.0
        std_sp = 0.0
        cv = 0.0
        trans_order = 1.0

    return ChainOrderResult(
        axis_unit=axis,
        longitudinal_s_m=s_raw,
        transverse_u_m=u_raw,
        ordered_indices=np.asarray(order, dtype=np.int64),
        ordered_ids=ordered_ids,
        spacings_m=spacings,
        mean_spacing_m=mean_sp,
        spacing_std_m=std_sp,
        spacing_cv=cv,
        transverse_rms_m=float(np.sqrt(np.mean(u_raw**2))),
        rank_inversions=inversions,
        translational_order_modulus=trans_order,
    )


def compute_strain_field(
    detections_or_positions: Sequence[Any] | NDArray[np.floating],
    *,
    reference_positions_m: Sequence[Any] | NDArray[np.floating],
    neighbor_indices: Sequence[Sequence[int]] | None = None,
    period_vectors_m: NDArray[np.float64] | Sequence[Sequence[float]] | None = None,
    periodic_axes: tuple[bool, bool] = (False, False),
) -> StrainFieldResult:
    """Fit local and global deformation gradients F against an explicit reference lattice."""
    pos, _, _, _, _, _ = _parse_sites(detections_or_positions)
    ref, _, _, _, _, _ = _parse_sites(reference_positions_m)
    if pos.shape != ref.shape:
        raise ValueError("Current and reference positions must have identical shape (N, 2)")
    n = len(pos)
    if n < 3:
        raise ValueError("compute_strain_field requires at least 3 non-collinear sites")

    period_mat = _validate_period_vectors(period_vectors_m, periodic_axes)

    # Global affine fit (pos - mean_pos) ~= (ref - mean_ref) @ F^T
    ref_c = ref - np.mean(ref, axis=0)
    # Unwrap each site relative to its reference before removing translation.
    # This assumes each displacement is within the reference image's Voronoi cell.
    pos_unwrapped = ref + _minimum_image_delta(pos - ref, period_mat, periodic_axes)
    pos_c = pos_unwrapped - np.mean(pos_unwrapped, axis=0)
    gram_global = ref_c.T @ ref_c
    if abs(float(np.linalg.det(gram_global))) <= 1.0e-36:
        raise ValueError("Reference lattice is collinear; 2D strain tensor is underdetermined")
    f_global = (pos_c.T @ ref_c) @ np.linalg.inv(gram_global)
    global_eps = 0.5 * (f_global + f_global.T) - np.eye(2)
    global_res = float(np.sqrt(np.mean(np.sum((pos_c - ref_c @ f_global.T) ** 2, axis=1))))

    if neighbor_indices is None:
        # Use k-nearest reference neighbors (first shell up to 6 neighbors)
        dmat = np.linalg.norm(
            _minimum_image_delta(ref[None, :, :] - ref[:, None, :], period_mat, periodic_axes),
            axis=-1,
        )
        np.fill_diagonal(dmat, np.inf)
        nn_scale = float(np.median(np.min(dmat, axis=1)))
        nbrs_list: list[list[int]] = []
        for i in range(n):
            close = np.flatnonzero(dmat[i] <= 1.36 * nn_scale).tolist()
            if len(close) < 2:
                close = np.argsort(dmat[i])[: min(6, n - 1)].tolist()
            nbrs_list.append(close)
    else:
        nbrs_list = [list(nb) for nb in neighbor_indices]

    local_f = np.zeros((n, 2, 2), dtype=np.float64)
    local_eps = np.zeros((n, 2, 2), dtype=np.float64)
    local_gl = np.zeros((n, 2, 2), dtype=np.float64)
    local_rot = np.zeros(n, dtype=np.float64)
    local_res = np.zeros(n, dtype=np.float64)

    for i in range(n):
        nbrs = nbrs_list[i]
        d_ref = _minimum_image_delta(ref[nbrs] - ref[i], period_mat, periodic_axes)
        raw_cur = pos_unwrapped[nbrs] - pos_unwrapped[i]
        d_cur = d_ref + _minimum_image_delta(raw_cur - d_ref, period_mat, periodic_axes)
        g_loc = d_ref.T @ d_ref
        if len(nbrs) >= 2 and abs(float(np.linalg.det(g_loc))) > 1.0e-36:
            fi = (d_cur.T @ d_ref) @ np.linalg.inv(g_loc)
            pred = d_ref @ fi.T
            res_i = float(np.sqrt(np.mean(np.sum((d_cur - pred) ** 2, axis=1))))
        else:
            fi = f_global.copy()
            res_i = float("nan")
        local_f[i] = fi
        local_eps[i] = 0.5 * (fi + fi.T) - np.eye(2)
        local_gl[i] = 0.5 * (fi.T @ fi - np.eye(2))
        u_svd, _, vt_svd = np.linalg.svd(fi)
        rot_m = u_svd @ vt_svd
        if np.linalg.det(rot_m) < 0.0:
            u_svd[:, -1] *= -1.0
            rot_m = u_svd @ vt_svd
        local_rot[i] = math.atan2(float(rot_m[1, 0]), float(rot_m[0, 0]))
        local_res[i] = res_i

    return StrainFieldResult(
        local_deformation_gradients=local_f,
        local_small_strains=local_eps,
        local_green_lagrange_strains=local_gl,
        local_rotations_rad=local_rot,
        fit_residual_rms_m=local_res,
        global_deformation_gradient=f_global,
        global_small_strain=global_eps,
        global_residual_rms_m=global_res,
    )


def _polygon_area_2d(poly: NDArray[np.float64]) -> float:
    if len(poly) < 3:
        return 0.0
    x = poly[:, 0]
    y = poly[:, 1]
    return 0.5 * abs(float(np.dot(x, np.roll(y, -1)) - np.dot(y, np.roll(x, -1))))


def _delaunay_edge_opposite_angle_sums(
    points: NDArray[np.float64],
    simplices: NDArray[np.int64],
) -> dict[tuple[int, int], float]:
    edge_angles: dict[tuple[int, int], float] = {}
    for tri in simplices:
        ia, ib, ic = int(tri[0]), int(tri[1]), int(tri[2])
        pa, pb, pc = points[ia], points[ib], points[ic]

        def _angle_at(vertex: NDArray[np.float64], p1: NDArray[np.float64], p2: NDArray[np.float64]) -> float:
            v1 = p1 - vertex
            v2 = p2 - vertex
            n1 = float(np.linalg.norm(v1))
            n2 = float(np.linalg.norm(v2))
            if n1 <= 1.0e-30 or n2 <= 1.0e-30:
                return 0.0
            cos_a = max(-1.0, min(1.0, float(np.dot(v1, v2)) / (n1 * n2)))
            return math.acos(cos_a)

        for u, v, opp_pt, p_u, p_v in (
            (ia, ib, pc, pa, pb),
            (ib, ic, pa, pb, pc),
            (ic, ia, pb, pc, pa),
        ):
            key = (u, v) if u < v else (v, u)
            edge_angles[key] = edge_angles.get(key, 0.0) + _angle_at(opp_pt, p_u, p_v)
    return edge_angles


def _crystal_basis_matrix(symmetry: str, a0: float, theta_rad: float) -> NDArray[np.float64]:
    """Columns are primitive Bravais vectors [a1, a2] in meters."""
    a1 = a0 * np.array([math.cos(theta_rad), math.sin(theta_rad)], dtype=np.float64)
    step_angle = math.pi / 2.0 if symmetry == "square" else math.pi / 3.0
    a2 = a0 * np.array(
        [math.cos(theta_rad + step_angle), math.sin(theta_rad + step_angle)],
        dtype=np.float64,
    )
    return np.column_stack([a1, a2])


def compute_burgers_circuit(
    lattice: LatticeResult,
    *,
    center_indices: Sequence[int],
    reference_basis_m: NDArray[np.float64] | None = None,
) -> BurgersCircuitResult:
    """Evaluate a closed CCW Burgers circuit around ``center_indices`` in the Delaunay graph."""
    core_set = {int(idx) for idx in center_indices}
    if not core_set:
        raise ValueError("center_indices must be non-empty")

    pts = lattice.positions_m
    simplices = lattice.delaunay_simplices
    if len(simplices) == 0:
        raise ValueError("Delaunay triangulation unavailable for Burgers circuit")

    # Orient all triangles touching core_set counter-clockwise and extract outer boundary cycle
    directed_edges: set[tuple[int, int]] = set()
    for tri in simplices:
        verts = [int(tri[0]), int(tri[1]), int(tri[2])]
        if not any(v in core_set for v in verts):
            continue
        p0, p1, p2 = pts[verts[0]], pts[verts[1]], pts[verts[2]]
        cross = (p1[0] - p0[0]) * (p2[1] - p0[1]) - (p1[1] - p0[1]) * (p2[0] - p0[0])
        if cross < 0.0:
            verts = [verts[0], verts[2], verts[1]]
        for k in range(3):
            directed_edges.add((verts[k], verts[(k + 1) % 3]))

    boundary_next: dict[int, list[int]] = {}
    for u, v in directed_edges:
        if (v, u) not in directed_edges:
            boundary_next.setdefault(u, []).append(v)

    if not boundary_next:
        raise ValueError("Could not extract a closed boundary circuit around center_indices")

    start = min(boundary_next.keys())
    circuit: list[int] = [start]
    curr = start
    visited_edges: set[tuple[int, int]] = set()
    while True:
        candidates = boundary_next.get(curr, [])
        nxt = None
        for c in candidates:
            if (curr, c) not in visited_edges:
                nxt = c
                break
        if nxt is None:
            break
        visited_edges.add((curr, nxt))
        circuit.append(nxt)
        curr = nxt
        if curr == start:
            break

    if len(circuit) < 4 or circuit[-1] != circuit[0]:
        raise ValueError("Burgers circuit touches open sample boundary and is not closed")

    sym = "square" if lattice.resolved_symmetry == "square" else "hexagonal"
    n_fold = 4 if sym == "square" else 6
    a0 = lattice.lattice_constant_median_m
    theta_global = (
        lattice.domain_orientation_psi4_rad
        if sym == "square"
        else lattice.domain_orientation_psi6_rad
    )
    ref_basis = (
        np.asarray(reference_basis_m, dtype=np.float64)
        if reference_basis_m is not None
        else _crystal_basis_matrix(sym, a0, theta_global)
    )

    # Parallel-transport local bond orientation smoothly around the loop (zero holonomy for neutral dipole!)
    psi_arr = lattice.psi4_local if sym == "square" else lattice.psi6_local
    period_mat = lattice.metadata.get("period_matrix")
    periodic_axes = lattice.metadata.get("periodic_axes", (False, False))

    theta_curr = theta_global
    v0 = circuit[0]
    if abs(psi_arr[v0]) > 0.1:
        d_ang = math.atan2(
            math.sin(float(np.angle(psi_arr[v0])) - n_fold * theta_global),
            math.cos(float(np.angle(psi_arr[v0])) - n_fold * theta_global),
        )
        theta_curr = theta_global + d_ang / n_fold

    lattice_sum = np.zeros(2, dtype=np.int64)
    residuals: list[float] = []

    for k in range(len(circuit) - 1):
        u_idx = circuit[k]
        v_idx = circuit[k + 1]
        psi_u = psi_arr[u_idx]
        psi_v = psi_arr[v_idx]
        theta_step = theta_curr
        if abs(psi_u) > 0.1 and abs(psi_v) > 0.1:
            psi_mid = 0.5 * (psi_u + psi_v)
            if abs(psi_mid) > 0.05:
                d_ang = math.atan2(
                    math.sin(float(np.angle(psi_mid)) - n_fold * theta_curr),
                    math.cos(float(np.angle(psi_mid)) - n_fold * theta_curr),
                )
                theta_step = theta_curr + d_ang / n_fold
            d_next = math.atan2(
                math.sin(float(np.angle(psi_v)) - n_fold * theta_curr),
                math.cos(float(np.angle(psi_v)) - n_fold * theta_curr),
            )
            theta_curr = theta_curr + d_next / n_fold

        local_basis = (
            _crystal_basis_matrix(sym, a0, theta_step)
            if reference_basis_m is None
            else ref_basis
        )
        dr = _minimum_image_delta(pts[v_idx] - pts[u_idx], period_mat, periodic_axes)
        frac_step = np.linalg.solve(local_basis, dr)
        int_step = np.rint(frac_step).astype(np.int64)
        lattice_sum += int_step
        snapped = local_basis @ int_step.astype(np.float64)
        residuals.append(float(np.linalg.norm(dr - snapped)))

    b_steps = (int(lattice_sum[0]), int(lattice_sum[1]))
    b_vec_m = ref_basis @ lattice_sum.astype(np.float64)
    return BurgersCircuitResult(
        center_indices=tuple(sorted(core_set)),
        circuit_indices=tuple(circuit),
        burgers_lattice_steps=b_steps,
        burgers_vector_m=b_vec_m,
        reference_basis_m=ref_basis,
        mean_step_snap_residual_m=float(np.mean(residuals)) if residuals else 0.0,
    )


def _chain_period_length(
    positions: NDArray[np.float64], period_mat: NDArray[np.float64] | None,
    axes: tuple[bool, bool],
) -> float | None:
    if period_mat is None or len(positions) < 2:
        return None
    _, _, vt = np.linalg.svd(positions - np.mean(positions, axis=0), full_matrices=False)
    axis = vt[0]
    for i in range(2):
        if axes[i]:
            vec = period_mat[i]
            length = float(np.linalg.norm(vec))
            if length > 0 and abs(float(axis[0] * vec[1] - axis[1] * vec[0])) <= 1e-6 * length:
                return length
    return None


def analyze_lattice(
    detections_or_positions: Any,
    *,
    config: LatticeAnalysisConfig | None = None,
    reference_positions_m: Any | None = None,
    frame_id: str | None = None,
    frame_index: int = 0,
) -> LatticeResult:
    """Analyze 2D/1D magnetic-texture lattice neighbors, order parameters, and defects."""
    _require_scipy_spatial()
    if config is None and hasattr(detections_or_positions, "support"):
        sup = getattr(detections_or_positions, "support")
        p_axes = tuple(bool(x) for x in getattr(sup, "periodic_axes", (False, False)))
        p_vecs = getattr(sup, "period_vectors_uv_m", (None, None))
        if any(p_axes) and p_vecs and p_vecs[0] is not None and p_vecs[1] is not None:
            cfg = LatticeAnalysisConfig(
                period_vectors_m=np.asarray([p_vecs[0], p_vecs[1]], dtype=np.float64),
                periodic_axes=(p_axes[0], p_axes[1]),
            )
        else:
            cfg = LatticeAnalysisConfig()
    else:
        cfg = config or LatticeAnalysisConfig()
    positions_raw, site_ids, object_ids, uncertain_ids, _, _ = _parse_sites(
        detections_or_positions, frame_id=frame_id, frame_index=frame_index
    )
    n = len(positions_raw)

    period_mat = _validate_period_vectors(cfg.period_vectors_m, cfg.periodic_axes)
    positions = _wrap_periodic_positions(positions_raw, period_mat, cfg.periodic_axes)

    first_shell_criterion = (
        f"voronoi_ridge_frac>={cfg.min_ridge_fraction:.2f}_shell_ratio<={cfg.max_shell_distance_ratio:.2f}"
        f"_quad_diag_screen(r>{cfg.quad_diagonal_distance_ratio:.2f},ang>{math.degrees(cfg.quad_diagonal_angle_sum_rad):.0f}deg)"
    )

    if n < 3:
        chain = analyze_chain_order(positions, ids=site_ids,
                                    periodic_length_m=_chain_period_length(positions, period_mat, cfg.periodic_axes)) if n >= 1 else None
        return LatticeResult(
            schema_version="texture_lattice.v1",
            site_ids=site_ids,
            object_ids=object_ids,
            positions_m=positions,
            site_count=n,
            resolved_symmetry="chain",
            first_shell_criterion=first_shell_criterion,
            is_boundary=np.ones(n, dtype=np.bool_),
            cell_quality=tuple(["insufficient_sites"] * n),
            voronoi_cell_areas_m2=np.full(n, np.nan, dtype=np.float64),
            voronoi_polygons_m=tuple([None] * n),
            delaunay_simplices=np.zeros((0, 3), dtype=np.int64),
            neighbors=tuple([tuple()] * n),
            coordination_numbers=np.zeros(n, dtype=np.int64),
            nearest_neighbor_distances_m=np.full(n, np.nan, dtype=np.float64),
            lattice_constant_median_m=chain.mean_spacing_m if chain else 0.0,
            lattice_constant_std_m=chain.spacing_std_m if chain else 0.0,
            bond_angles_rad=np.zeros(0, dtype=np.float64),
            psi4_local=np.zeros(n, dtype=np.complex128),
            psi6_local=np.zeros(n, dtype=np.complex128),
            psi4_mean_complex=0j,
            psi6_mean_complex=0j,
            psi4_modulus_of_mean=0.0,
            psi4_mean_of_modulus=0.0,
            psi6_modulus_of_mean=0.0,
            psi6_mean_of_modulus=0.0,
            domain_orientation_psi4_rad=0.0,
            domain_orientation_psi6_rad=0.0,
            bulk_disclinations=tuple(),
            dislocation_pairs_5_7=tuple(),
            vacancy_candidates_m=np.zeros((0, 2), dtype=np.float64),
            uncertain_detection_ids=uncertain_ids,
            chain_order=chain,
        )

    # Check if configuration is strictly 1D collinear (or explicitly requested as chain)
    centered = positions - np.mean(positions, axis=0)
    _, svals, _ = np.linalg.svd(centered, full_matrices=False)
    is_collinear = svals[1] <= 1.0e-6 * max(svals[0], 1.0e-30)
    if is_collinear:
        chain = analyze_chain_order(positions, ids=site_ids,
                                    periodic_length_m=_chain_period_length(positions, period_mat, cfg.periodic_axes))
        return LatticeResult(
            schema_version="texture_lattice.v1",
            site_ids=site_ids,
            object_ids=object_ids,
            positions_m=positions,
            site_count=n,
            resolved_symmetry="chain",
            first_shell_criterion="1d_chain_projection",
            is_boundary=np.array([i in (0, n - 1) for i in range(n)], dtype=np.bool_),
            cell_quality=tuple(["chain_site"] * n),
            voronoi_cell_areas_m2=np.full(n, np.nan, dtype=np.float64),
            voronoi_polygons_m=tuple([None] * n),
            delaunay_simplices=np.zeros((0, 3), dtype=np.int64),
            neighbors=tuple([tuple()] * n),
            coordination_numbers=np.array([1 if i in (0, n - 1) else 2 for i in range(n)], dtype=np.int64),
            nearest_neighbor_distances_m=np.full(n, chain.mean_spacing_m, dtype=np.float64),
            lattice_constant_median_m=chain.mean_spacing_m,
            lattice_constant_std_m=chain.spacing_std_m,
            bond_angles_rad=np.zeros(0, dtype=np.float64),
            psi4_local=np.zeros(n, dtype=np.complex128),
            psi6_local=np.zeros(n, dtype=np.complex128),
            psi4_mean_complex=0j,
            psi6_mean_complex=0j,
            psi4_modulus_of_mean=0.0,
            psi4_mean_of_modulus=0.0,
            psi6_modulus_of_mean=0.0,
            psi6_mean_of_modulus=0.0,
            domain_orientation_psi4_rad=0.0,
            domain_orientation_psi6_rad=0.0,
            bulk_disclinations=tuple(),
            dislocation_pairs_5_7=tuple(),
            vacancy_candidates_m=np.zeros((0, 2), dtype=np.float64),
            uncertain_detection_ids=uncertain_ids,
            chain_order=chain,
        )

    # Build periodic image tiles (with (0, 0) guaranteed at tile index 0 -> primary indices 0..N-1)
    sx_vals = (0, -1, 1) if cfg.periodic_axes[0] else (0,)
    sy_vals = (0, -1, 1) if cfg.periodic_axes[1] else (0,)
    shifts: list[tuple[int, int]] = []
    for sx in sx_vals:
        for sy in sy_vals:
            shifts.append((sx, sy))

    if period_mat is not None and len(shifts) > 1:
        tiles = [
            positions + (sx * period_mat[0] + sy * period_mat[1])[None, :]
            for sx, sy in shifts
        ]
        tiled_pts = np.vstack(tiles)
    else:
        tiled_pts = positions

    vor = Voronoi(tiled_pts)
    tri = Delaunay(tiled_pts)

    # Voronoi cells & areas for primary sites 0..N-1
    vor_areas = np.full(n, np.nan, dtype=np.float64)
    vor_polys: list[NDArray[np.float64] | None] = [None] * n
    unbounded_voronoi = np.zeros(n, dtype=np.bool_)

    for i in range(n):
        reg_idx = int(vor.point_region[i])
        reg = vor.regions[reg_idx]
        if not reg or -1 in reg:
            unbounded_voronoi[i] = True
            continue
        poly = vor.vertices[np.asarray(reg, dtype=np.int64)]
        if cfg.bounds_m is not None and not all(cfg.periodic_axes):
            (x_min, x_max), (y_min, y_max) = cfg.bounds_m
            if (
                np.any(poly[:, 0] < x_min)
                or np.any(poly[:, 0] > x_max)
                or np.any(poly[:, 1] < y_min)
                or np.any(poly[:, 1] > y_max)
            ):
                unbounded_voronoi[i] = True
        vor_polys[i] = poly
        vor_areas[i] = _polygon_area_2d(poly)

    # Opposite angle sum for every tiled Delaunay edge (to screen cocircular square diagonals)
    opp_angle_sums = _delaunay_edge_opposite_angle_sums(tiled_pts, tri.simplices)

    # Collect raw Voronoi ridge candidates for primary sites 0..N-1
    # Each entry: (target_tiled_idx, ridge_length)
    raw_cands: list[list[tuple[int, float]]] = [[] for _ in range(n)]
    for (p_idx, q_idx), r_verts in zip(vor.ridge_points, vor.ridge_vertices):
        p = int(p_idx)
        q = int(q_idx)
        if p >= n and q >= n:
            continue
        if r_verts[0] >= 0 and r_verts[1] >= 0:
            r_len = float(np.linalg.norm(vor.vertices[r_verts[0]] - vor.vertices[r_verts[1]]))
        else:
            r_len = float("inf")
        if p < n:
            raw_cands[p].append((q, r_len))
        if q < n:
            raw_cands[q].append((p, r_len))

    # Global nearest-neighbor lattice constant estimate a0
    min_dists = np.empty(n, dtype=np.float64)
    for i in range(n):
        dists_i = [
            float(np.linalg.norm(tiled_pts[q_t] - tiled_pts[i]))
            for q_t, _ in raw_cands[i]
            if (q_t % n != i or shifts[q_t // n] != (0, 0))
        ]
        min_dists[i] = min(dists_i) if dists_i else float("nan")
    a0_est = float(np.nanmedian(min_dists))

    # Determine open-boundary sites strictly (convex hull + Voronoi cell + margin to open bounds)
    is_boundary = np.zeros(n, dtype=np.bool_)
    if not all(cfg.periodic_axes):
        if not any(cfg.periodic_axes):
            hull = ConvexHull(positions)
            hull_verts = np.unique(hull.vertices)
            is_boundary[hull_verts] = True
            is_boundary |= unbounded_voronoi
            # Sites whose Voronoi cell area exceeds 1.8x median interior cell area or sits within margin of hull edges
            hull_pts = positions[hull.vertices]
            n_h = len(hull_pts)
            margin = cfg.boundary_margin_lattice_units * a0_est
            for k in range(n_h):
                a_pt = hull_pts[k]
                b_pt = hull_pts[(k + 1) % n_h]
                ab = b_pt - a_pt
                ab_len2 = float(np.dot(ab, ab))
                if ab_len2 <= 1.0e-30:
                    continue
                t_proj = np.clip(((positions - a_pt) @ ab) / ab_len2, 0.0, 1.0)
                proj = a_pt[None, :] + t_proj[:, None] * ab[None, :]
                seg_dist = np.linalg.norm(positions - proj, axis=1)
                is_boundary |= seg_dist < 0.75 * a0_est
        else:
            # 1D periodic, 1D open strip: open axis extremes within margin are boundary
            open_axis = 1 if cfg.periodic_axes[0] else 0
            coord = positions[:, open_axis]
            c_min, c_max = float(np.min(coord)), float(np.max(coord))
            if cfg.bounds_m is not None:
                c_min, c_max = cfg.bounds_m[open_axis]
            margin = cfg.boundary_margin_lattice_units * a0_est
            is_boundary |= (coord - c_min < margin) | (c_max - coord < margin) | unbounded_voronoi

        if cfg.bounds_m is not None:
            margin = cfg.boundary_margin_lattice_units * a0_est
            for axis in range(2):
                if not cfg.periodic_axes[axis]:
                    b_lo, b_hi = cfg.bounds_m[axis]
                    is_boundary |= (positions[:, axis] - b_lo < margin) | (
                        b_hi - positions[:, axis] < margin
                    )

    # Filter first-shell neighbors for each primary site
    neighbors_per_site: list[tuple[LatticeNeighborBond, ...]] = []
    coord_nums = np.zeros(n, dtype=np.int64)
    nn_dists = np.full(n, np.nan, dtype=np.float64)
    all_first_shell_dists: list[float] = []
    all_bond_angles: list[float] = []

    for i in range(n):
        cands = raw_cands[i]
        if not cands:
            neighbors_per_site.append(tuple())
            continue

        # Compute local nearest-neighbor distance scale d0_i (median of up to 4 shortest Voronoi bonds)
        cand_records: list[tuple[int, float, NDArray[np.float64], float]] = []
        for q_t, r_len in cands:
            q_base = q_t % n
            sh = shifts[q_t // n]
            if q_base == i and sh == (0, 0):
                continue
            dr = tiled_pts[q_t] - tiled_pts[i]
            dist = float(np.linalg.norm(dr))
            cand_records.append((q_t, r_len, dr, dist))

        if not cand_records:
            neighbors_per_site.append(tuple())
            continue

        sorted_dists = sorted(rec[3] for rec in cand_records)
        d0_i = float(np.median(sorted_dists[: min(4, len(sorted_dists))]))
        finite_ridges = sorted((rec[1] for rec in cand_records if math.isfinite(rec[1])), reverse=True)
        l_ref_i = (
            float(np.median(finite_ridges[: min(4, len(finite_ridges))]))
            if finite_ridges
            else 0.0
        )

        selected: list[LatticeNeighborBond] = []
        seen_targets: set[tuple[int, tuple[int, int]]] = set()
        for q_t, r_len, dr, dist in cand_records:
            # 1. Hard second-shell / cross-vacancy distance gate
            if dist > cfg.max_shell_distance_ratio * a0_est or dist > cfg.max_shell_distance_ratio * d0_i:
                continue
            # 2. Finite Voronoi ridge fraction gate (eliminates cocircular square diagonals!)
            if math.isfinite(r_len) and l_ref_i > 0.0 and r_len < cfg.min_ridge_fraction * l_ref_i:
                continue
            # 3. Delaunay opposite-angle quadrilateral diagonal gate
            edge_key = (i, q_t) if i < q_t else (q_t, i)
            ang_sum = opp_angle_sums.get(edge_key, 0.0)
            if (
                dist > cfg.quad_diagonal_distance_ratio * d0_i
                and ang_sum >= cfg.quad_diagonal_angle_sum_rad
            ):
                continue
            if cfg.expected_symmetry == "square" and dist > cfg.quad_diagonal_distance_ratio * d0_i:
                continue

            q_base = q_t % n
            sh = shifts[q_t // n]
            target_key = (q_base, sh)
            if target_key in seen_targets:
                continue
            seen_targets.add(target_key)

            ang = math.atan2(float(dr[1]), float(dr[0]))
            selected.append(
                LatticeNeighborBond(
                    source_index=i,
                    target_index=q_base,
                    source_id=site_ids[i],
                    target_id=site_ids[q_base],
                    image_shift=sh,
                    displacement_m=(float(dr[0]), float(dr[1])),
                    distance_m=dist,
                    angle_rad=ang,
                    voronoi_ridge_length_m=r_len,
                )
            )
            all_first_shell_dists.append(dist)
            all_bond_angles.append(ang)

        selected.sort(key=lambda b: b.angle_rad)
        neighbors_per_site.append(tuple(selected))
        coord_nums[i] = len(selected)
        if selected:
            nn_dists[i] = min(b.distance_m for b in selected)

    lattice_a_med = float(np.median(all_first_shell_dists)) if all_first_shell_dists else a0_est
    lattice_a_std = float(np.std(all_first_shell_dists)) if all_first_shell_dists else 0.0

    # Bond-orientational order parameters psi_4(i) and psi_6(i)
    psi4 = np.zeros(n, dtype=np.complex128)
    psi6 = np.zeros(n, dtype=np.complex128)
    for i, bonds in enumerate(neighbors_per_site):
        if not bonds:
            continue
        thetas = np.array([b.angle_rad for b in bonds], dtype=np.float64)
        psi4[i] = np.mean(np.exp(1j * 4.0 * thetas))
        psi6[i] = np.mean(np.exp(1j * 6.0 * thetas))

    eval_mask = (
        (~is_boundary if np.any(~is_boundary) else np.ones(n, dtype=np.bool_))
        if cfg.exclude_boundary_cells
        else np.ones(n, dtype=np.bool_)
    )
    psi4_eval = psi4[eval_mask]
    psi6_eval = psi6[eval_mask]

    psi4_mean = complex(np.mean(psi4_eval)) if psi4_eval.size else 0j
    psi6_mean = complex(np.mean(psi6_eval)) if psi6_eval.size else 0j
    psi4_mod_of_mean = abs(psi4_mean)
    psi6_mod_of_mean = abs(psi6_mean)
    psi4_mean_of_mod = float(np.mean(np.abs(psi4_eval))) if psi4_eval.size else 0.0
    psi6_mean_of_mod = float(np.mean(np.abs(psi6_eval))) if psi6_eval.size else 0.0

    orient4 = (math.atan2(psi4_mean.imag, psi4_mean.real) / 4.0) if psi4_mod_of_mean > 1.0e-12 else 0.0
    orient6 = (math.atan2(psi6_mean.imag, psi6_mean.real) / 6.0) if psi6_mod_of_mean > 1.0e-12 else 0.0

    if cfg.expected_symmetry == "auto":
        resolved_sym = "square" if psi4_mean_of_mod > psi6_mean_of_mod else "hexagonal"
    else:
        resolved_sym = cfg.expected_symmetry

    z_ref = 4 if resolved_sym == "square" else 6

    cell_quality = tuple(
        "boundary_incomplete" if is_boundary[i] else "bulk_complete" for i in range(n)
    )

    # Primary Delaunay simplices (for Burgers circuits & vacancy circumcircle check)
    primary_tri = Delaunay(positions) if not any(cfg.periodic_axes) else tri
    primary_simplices = (
        np.asarray(primary_tri.simplices, dtype=np.int64)
        if not any(cfg.periodic_axes)
        else np.asarray(
            [s % n for s in tri.simplices if np.any(s < n)],
            dtype=np.int64,
        )
    )

    # Vacancy candidates: internal non-boundary Delaunay triangles with oversized empty circumcircle
    vacancy_centers: list[NDArray[np.float64]] = []
    if not any(cfg.periodic_axes):
        for simp in primary_tri.simplices:
            ia, ib, ic = int(simp[0]), int(simp[1]), int(simp[2])
            if is_boundary[ia] and is_boundary[ib] and is_boundary[ic]:
                continue
            pa, pb, pc = positions[ia], positions[ib], positions[ic]
            ax, ay = pa[0], pa[1]
            bx, by = pb[0] - ax, pb[1] - ay
            cx, cy = pc[0] - ax, pc[1] - ay
            d_det = 2.0 * (bx * cy - by * cx)
            if abs(d_det) <= 1.0e-30:
                continue
            b2 = bx * bx + by * by
            c2 = cx * cx + cy * cy
            ux = (cy * b2 - by * c2) / d_det
            uy = (bx * c2 - cx * b2) / d_det
            r_circ = math.hypot(ux, uy)
            cc = np.array([ax + ux, ay + uy], dtype=np.float64)
            if r_circ >= cfg.vacancy_circumradius_ratio * lattice_a_med:
                # Confirm circumcenter lies strictly inside the bulk (away from hull edges)
                min_to_boundary = (
                    float(np.min(np.linalg.norm(positions[is_boundary] - cc, axis=1)))
                    if np.any(is_boundary)
                    else float("inf")
                )
                if min_to_boundary > 0.9 * lattice_a_med:
                    if not any(
                        float(np.linalg.norm(cc - prev)) < 0.65 * lattice_a_med
                        for prev in vacancy_centers
                    ):
                        vacancy_centers.append(cc)

    vacancy_arr = (
        np.vstack(vacancy_centers) if vacancy_centers else np.zeros((0, 2), dtype=np.float64)
    )

    # Bulk disclinations (excluding boundary cells when exclude_boundary_cells=True)
    disclinations: list[BulkDisclination] = []
    for i in range(n):
        if cfg.exclude_boundary_cells and is_boundary[i]:
            continue
        zi = int(coord_nums[i])
        if zi != z_ref:
            disclinations.append(
                BulkDisclination(
                    site_index=i,
                    site_id=site_ids[i],
                    position_m=(float(positions[i, 0]), float(positions[i, 1])),
                    coordination=zi,
                    reference_coordination=z_ref,
                    disclination_charge=z_ref - zi,
                )
            )

    r_edges_cfg: NDArray[np.float64] | None = None
    if cfg.gr_bin_width_m is not None:
        span_est = max(float(np.ptp(positions[:, 0])), float(np.ptp(positions[:, 1])), lattice_a_med)
        r_hi_est = max(2.0 * float(cfg.gr_bin_width_m), 0.48 * span_est)
        n_b = max(2, int(round(r_hi_est / float(cfg.gr_bin_width_m))))
        r_edges_cfg = np.linspace(0.0, n_b * float(cfg.gr_bin_width_m), n_b + 1, dtype=np.float64)

    gr = compute_pair_correlation(
        positions,
        r_edges_m=r_edges_cfg,
        n_bins=cfg.pair_correlation_bins,
        bounds_m=cfg.bounds_m,
        period_vectors_m=period_mat,
        periodic_axes=cfg.periodic_axes,
    )
    chain_res = (
        analyze_chain_order(positions, ids=site_ids,
                                    periodic_length_m=_chain_period_length(positions, period_mat, cfg.periodic_axes)) if resolved_sym == "chain" else None
    )
    strain_res = (
        compute_strain_field(
            positions,
            reference_positions_m=reference_positions_m,
            period_vectors_m=period_mat,
            periodic_axes=cfg.periodic_axes,
        )
        if reference_positions_m is not None
        else None
    )

    provisional_result = LatticeResult(
        schema_version="texture_lattice.v1",
        site_ids=site_ids,
        object_ids=object_ids,
        positions_m=positions,
        site_count=n,
        resolved_symmetry=resolved_sym,
        first_shell_criterion=first_shell_criterion,
        is_boundary=is_boundary,
        cell_quality=cell_quality,
        voronoi_cell_areas_m2=vor_areas,
        voronoi_polygons_m=tuple(vor_polys),
        delaunay_simplices=primary_simplices,
        neighbors=tuple(neighbors_per_site),
        coordination_numbers=coord_nums,
        nearest_neighbor_distances_m=nn_dists,
        lattice_constant_median_m=lattice_a_med,
        lattice_constant_std_m=lattice_a_std,
        bond_angles_rad=np.asarray(all_bond_angles, dtype=np.float64),
        psi4_local=psi4,
        psi6_local=psi6,
        psi4_mean_complex=psi4_mean,
        psi6_mean_complex=psi6_mean,
        psi4_modulus_of_mean=psi4_mod_of_mean,
        psi4_mean_of_modulus=psi4_mean_of_mod,
        psi6_modulus_of_mean=psi6_mod_of_mean,
        psi6_mean_of_modulus=psi6_mean_of_mod,
        domain_orientation_psi4_rad=orient4,
        domain_orientation_psi6_rad=orient6,
        bulk_disclinations=tuple(disclinations),
        dislocation_pairs_5_7=tuple(),
        vacancy_candidates_m=vacancy_arr,
        uncertain_detection_ids=uncertain_ids,
        pair_correlation=gr,
        chain_order=chain_res,
        strain=strain_res,
        metadata={"period_matrix": period_mat, "periodic_axes": cfg.periodic_axes},
    )

    # Pair adjacent 5-7 bulk disclinations and compute Burgers circuit around each pair
    pairs_57: list[DislocationPair57] = []
    if z_ref == 6:
        sites_5 = [d.site_index for d in disclinations if d.coordination == 5]
        sites_7 = [d.site_index for d in disclinations if d.coordination == 7]
        used_7: set[int] = set()
        for i5 in sites_5:
            best_j7 = None
            best_dist = float("inf")
            best_dr = (0.0, 0.0)
            for bond in neighbors_per_site[i5]:
                if bond.target_index in sites_7 and bond.target_index not in used_7:
                    if bond.distance_m < best_dist:
                        best_dist = bond.distance_m
                        best_j7 = bond.target_index
                        best_dr = bond.displacement_m
            if best_j7 is not None:
                used_7.add(best_j7)
                try:
                    circuit = compute_burgers_circuit(
                        provisional_result, center_indices=[i5, best_j7]
                    )
                except ValueError:
                    circuit = None
                pairs_57.append(
                    DislocationPair57(
                        index_5=i5,
                        index_7=best_j7,
                        id_5=site_ids[i5],
                        id_7=site_ids[best_j7],
                        separation_m=best_dist,
                        dipole_vector_m=best_dr,
                        burgers_circuit=circuit,
                    )
                )

    return LatticeResult(
        **{
            **provisional_result.__dict__,
            "dislocation_pairs_5_7": tuple(pairs_57),
        }
    )


def analyze_vortex_array(
    detections: Sequence[Any],
    *,
    disk_centers_m: Mapping[str, Sequence[float]] | Sequence[Sequence[float]],
    disk_radius_m: float | Sequence[float] | None = None,
    expected_symmetry: SymmetryKind = "auto",
) -> VortexArrayResult:
    """Analyze a nanodisk vortex array, separating disk lattice geometry from core shifts."""
    core_pos, core_ids, object_ids, _, polarities, circulations = _parse_sites(detections)
    n = len(core_pos)
    if n == 0:
        raise ValueError("analyze_vortex_array requires at least 1 vortex detection")

    disk_pos = np.empty((n, 2), dtype=np.float64)
    disk_ids: list[str] = []
    if isinstance(disk_centers_m, Mapping):
        for i in range(n):
            oid = object_ids[i]
            if oid is None or oid not in disk_centers_m:
                raise ValueError(f"Detection {core_ids[i]!r} missing object_id in disk_centers_m")
            c = np.asarray(disk_centers_m[oid], dtype=np.float64).ravel()
            disk_pos[i] = c[:2]
            disk_ids.append(oid)
    else:
        arr = np.asarray(disk_centers_m, dtype=np.float64)
        if arr.shape != (n, 2):
            raise ValueError("Sequence disk_centers_m must have shape (N, 2)")
        disk_pos[:] = arr
        disk_ids = [object_ids[i] or f"disk_{i}" for i in range(n)]

    displacements = core_pos - disk_pos
    if disk_radius_m is not None:
        r_arr = np.asarray(disk_radius_m, dtype=np.float64)
        if np.any(r_arr <= 0.0):
            raise ValueError("disk_radius_m must be strictly positive")
        norm_shifts: NDArray[np.float64] | None = np.linalg.norm(displacements, axis=1) / r_arr
    else:
        norm_shifts = None

    disk_lattice = analyze_lattice(
        disk_pos,
        config=LatticeAnalysisConfig(expected_symmetry=expected_symmetry),
    )

    pol_products: list[float] = []
    disp_corrs: list[float] = []
    disp_norms = np.linalg.norm(displacements, axis=1)
    for i, bonds in enumerate(disk_lattice.neighbors):
        for b in bonds:
            j = b.target_index
            if i < j:
                pol_products.append(float(polarities[i] * polarities[j]))
                if disp_norms[i] > 1.0e-30 and disp_norms[j] > 1.0e-30:
                    disp_corrs.append(
                        float(np.dot(displacements[i], displacements[j]))
                        / float(disp_norms[i] * disp_norms[j])
                    )

    return VortexArrayResult(
        disk_ids=tuple(disk_ids),
        core_ids=core_ids,
        disk_centers_m=disk_pos,
        core_positions_m=core_pos,
        core_displacements_m=displacements,
        normalized_core_shifts=norm_shifts,
        polarities=polarities,
        circulations=circulations,
        disk_lattice=disk_lattice,
        nearest_neighbor_polarity_correlation=(
            float(np.mean(pol_products)) if pol_products else None
        ),
        nearest_neighbor_displacement_correlation=(
            float(np.mean(disp_corrs)) if disp_corrs else None
        ),
    )
