"""Dual-pass terrain-following MFM post-processing and dipolar tip back-action field.

Implements Section 2.5 (Eqs. ``eq-vdw-mfm-phase-signal`` and ``eq-vdw-mfm-kernel-and-tip``)
from ``docs/physics/1070-strained-vdw-curvilinear-shells-thermodynamics-llb-and-mfm.md``:

- Exact analytical vacuum dipolar stray field ``H_z``, first vertical derivative
  ``dH_z / dz``, and second vertical derivative ``d^2 H_z / dz^2`` (plus full vector
  ``d^2 H / dz^2`` for tilted tips) with 1D/2D periodic boundary-condition (PBC)
  image summation.
- Terrain-following dual-pass scan surfaces ``r_scan(x, y) = (x, y, z_top(x, y) + lift_m)``
  for both FEM (``tet4``/``prism6`` element-integrated or nodal-lumped moments) and
  FDM (Cartesian voxel) states, including paramagnetic ``Ms >= 0`` subdomains and
  unprojected ``R^3`` LLB magnetization states.
- Fail-closed validation rejecting ``lift_m <= 0`` or scan-point collisions inside
  or beneath the magnetic body.
- Optional cross-check against FEM airbox ``H_demag`` and/or ``demag_phi`` fields.
- Analytical monopole + dipole MFM tip stray field ``evaluate_dipolar_tip_field``.
"""

from __future__ import annotations

from collections.abc import Callable, Mapping, Sequence
from dataclasses import dataclass, field
import math
from typing import Any, Literal

import numpy as np
from numpy.typing import ArrayLike, NDArray

from fullmag.analysis.magnetization_comparison import (
    CartesianGrid,
    FEMMagnetizationState,
    StructuredMagnetization,
)

MU0: float = 4.0e-7 * math.pi
DEFAULT_MFM_LIFT_M: float = 40.0e-9
DEFAULT_MIN_CLEARANCE_M: float = 1.0e-12
_INV_4PI: float = 1.0 / (4.0 * math.pi)
_BARY_TOL: float = 1.0e-9


class MfmAnalysisError(ValueError):
    """Raised when an MFM post-processing input violates its physical contract."""


class MfmCollisionError(MfmAnalysisError):
    """Raised fail-closed when scan or evaluation points collide with a magnetic body or tip."""


def _require_finite_float(
    value: object,
    name: str,
    *,
    strictly_positive: bool = False,
    nonnegative: bool = False,
) -> float:
    if isinstance(value, bool):
        raise ValueError(f"{name} must be a real finite number, not bool")
    try:
        scalar = float(value)  # type: ignore[arg-type]
    except (TypeError, ValueError) as exc:
        raise ValueError(f"{name} must be a finite real number, got {value!r}") from exc
    if not math.isfinite(scalar):
        raise ValueError(f"{name} must be finite, got {value!r}")
    if strictly_positive and scalar <= 0.0:
        raise ValueError(f"{name} must be strictly positive, got {scalar!r}")
    if nonnegative and scalar < 0.0:
        raise ValueError(f"{name} must be non-negative, got {scalar!r}")
    return scalar


def _normalize_moment(
    value: object,
    name: str,
) -> float | tuple[float, float, float]:
    if isinstance(value, bool):
        raise ValueError(f"{name} must be a finite float or 3-vector, not bool")
    if isinstance(value, (int, float, np.floating, np.integer)):
        return _require_finite_float(value, name)
    arr = np.asarray(value, dtype=np.float64)
    if arr.ndim == 0:
        return _require_finite_float(float(arr), name)
    if arr.shape != (3,) or not np.all(np.isfinite(arr)):
        raise ValueError(f"{name} must be a finite scalar or 3-element vector, got shape {arr.shape}")
    return (float(arr[0]), float(arr[1]), float(arr[2]))


def _normalize_vector3(value: ArrayLike, name: str) -> NDArray[np.float64]:
    if isinstance(value, bool):
        raise ValueError(f"{name} must be a 3-element finite vector")
    arr = np.asarray(value, dtype=np.float64)
    if arr.shape != (3,) or not np.all(np.isfinite(arr)):
        raise ValueError(f"{name} must be a 3-element finite vector, got shape {arr.shape}")
    return arr.copy()


@dataclass(frozen=True, slots=True)
class MfmTipSpec:
    """Point-dipole + point-monopole MFM probe and cantilever specification.

    Parameters
    ----------
    tip_moment_Am2 : float | tuple[float, float, float]
        Effective magnetic dipole moment of the MFM tip in ``A * m^2``. A scalar
        is interpreted as vertically polarized ``(0, 0, tip_moment_Am2)``.
    tip_monopole_Am : float
        Effective magnetic monopole charge ``q_tip`` in ``A * m``.
    cantilever_q_over_k : float
        Cantilever quality factor divided by spring constant ``Q_c / k_c`` in ``m / N``.
    """

    tip_moment_Am2: float | tuple[float, float, float] = 1.0e-16
    tip_monopole_Am: float = 0.0
    cantilever_q_over_k: float = 1.0e3

    def __post_init__(self) -> None:
        moment = _normalize_moment(self.tip_moment_Am2, "tip_moment_Am2")
        monopole = _require_finite_float(self.tip_monopole_Am, "tip_monopole_Am")
        q_over_k = _require_finite_float(
            self.cantilever_q_over_k,
            "cantilever_q_over_k",
            strictly_positive=True,
        )
        object.__setattr__(self, "tip_moment_Am2", moment)
        object.__setattr__(self, "tip_monopole_Am", monopole)
        object.__setattr__(self, "cantilever_q_over_k", q_over_k)

    @property
    def tip_moment_vector_Am2(self) -> tuple[float, float, float]:
        if isinstance(self.tip_moment_Am2, tuple):
            return self.tip_moment_Am2
        return (0.0, 0.0, float(self.tip_moment_Am2))

    @property
    def tip_moment_z_Am2(self) -> float:
        if isinstance(self.tip_moment_Am2, tuple):
            return self.tip_moment_Am2[2]
        return float(self.tip_moment_Am2)

    def to_dict(self) -> dict[str, object]:
        moment_payload: float | list[float] = (
            list(self.tip_moment_Am2)
            if isinstance(self.tip_moment_Am2, tuple)
            else float(self.tip_moment_Am2)
        )
        return {
            "tip_moment_Am2": moment_payload,
            "tip_moment_vector_Am2": list(self.tip_moment_vector_Am2),
            "tip_monopole_Am": self.tip_monopole_Am,
            "cantilever_q_over_k": self.cantilever_q_over_k,
        }


@dataclass(frozen=True, slots=True)
class MfmAirboxCrossCheck:
    """Cross-check comparing dipolar vacuum ``H_z`` against FEM airbox ``H_demag``/``demag_phi``."""

    sampled_count: int
    total_scan_points: int
    airbox_Hz_Apm: NDArray[np.float64]
    max_abs_diff_Apm: float
    rms_diff_Apm: float
    rel_l2_diff: float
    phi_grad_Hz_Apm: NDArray[np.float64] | None = None
    phi_rel_l2_diff: float | None = None

    def to_dict(self) -> dict[str, object]:
        return {
            "sampled_count": int(self.sampled_count),
            "total_scan_points": int(self.total_scan_points),
            "airbox_Hz_Apm": self.airbox_Hz_Apm.tolist(),
            "max_abs_diff_Apm": float(self.max_abs_diff_Apm),
            "rms_diff_Apm": float(self.rms_diff_Apm),
            "rel_l2_diff": float(self.rel_l2_diff),
            "phi_grad_Hz_Apm": (
                None if self.phi_grad_Hz_Apm is None else self.phi_grad_Hz_Apm.tolist()
            ),
            "phi_rel_l2_diff": (
                None if self.phi_rel_l2_diff is None else float(self.phi_rel_l2_diff)
            ),
        }


@dataclass(frozen=True, slots=True)
class MfmScanResult:
    """Result of a dual-pass terrain-following periodic MFM lift scan."""

    scan_points_m: NDArray[np.float64]
    Hz_Apm: NDArray[np.float64]
    dHz_dz: NDArray[np.float64]
    d2Hz_dz2: NDArray[np.float64]
    dFz_dz: NDArray[np.float64]
    phase_rad: NDArray[np.float64]
    phase_deg: NDArray[np.float64]
    lift_m: float
    top_surface_z_m: NDArray[np.float64]
    tip_spec: MfmTipSpec = field(default_factory=MfmTipSpec)
    pbc_periods_m: tuple[float | None, float | None] = (None, None)
    pbc_images: tuple[int, int] = (0, 0)
    source_kind: str = "dipoles"
    source_count: int = 0
    active_source_count: int = 0
    airbox_cross_check: MfmAirboxCrossCheck | None = None

    @property
    def phase_peak_to_peak_rad(self) -> float:
        if self.phase_rad.size == 0:
            return 0.0
        return float(np.max(self.phase_rad) - np.min(self.phase_rad))

    @property
    def phase_peak_to_peak_deg(self) -> float:
        if self.phase_deg.size == 0:
            return 0.0
        return float(np.max(self.phase_deg) - np.min(self.phase_deg))

    @property
    def min_clearance_m(self) -> float:
        if self.scan_points_m.size == 0:
            return float(self.lift_m)
        return float(np.min(self.scan_points_m[..., 2] - self.top_surface_z_m))

    def to_dict(self) -> dict[str, object]:
        return {
            "scan_points_m": self.scan_points_m.tolist(),
            "Hz_Apm": self.Hz_Apm.tolist(),
            "dHz_dz": self.dHz_dz.tolist(),
            "d2Hz_dz2": self.d2Hz_dz2.tolist(),
            "dFz_dz": self.dFz_dz.tolist(),
            "phase_rad": self.phase_rad.tolist(),
            "phase_deg": self.phase_deg.tolist(),
            "lift_m": float(self.lift_m),
            "top_surface_z_m": self.top_surface_z_m.tolist(),
            "tip_spec": self.tip_spec.to_dict(),
            "pbc_periods_m": [
                None if self.pbc_periods_m[0] is None else float(self.pbc_periods_m[0]),
                None if self.pbc_periods_m[1] is None else float(self.pbc_periods_m[1]),
            ],
            "pbc_images": [int(self.pbc_images[0]), int(self.pbc_images[1])],
            "source_kind": self.source_kind,
            "source_count": int(self.source_count),
            "active_source_count": int(self.active_source_count),
            "phase_peak_to_peak_rad": self.phase_peak_to_peak_rad,
            "phase_peak_to_peak_deg": self.phase_peak_to_peak_deg,
            "min_clearance_m": self.min_clearance_m,
            "airbox_cross_check": (
                None if self.airbox_cross_check is None else self.airbox_cross_check.to_dict()
            ),
        }


def evaluate_dipolar_tip_field(
    points_m: ArrayLike,
    position_m: ArrayLike,
    moment_Am2: float | Sequence[float] = (0.0, 0.0, 0.0),
    monopole_Am: float = 0.0,
    *,
    min_distance_m: float = DEFAULT_MIN_CLEARANCE_M,
) -> NDArray[np.float64]:
    """Evaluate the analytical monopole + dipole MFM tip magnetic field ``H_tip(r)`` in A/m.

    Implements Eq. ``eq-vdw-mfm-kernel-and-tip``:

    .. math::
        \\mathbf{H}_{\\mathrm{tip}}(\\mathbf{r}; \\mathbf{r}_{\\mathrm{tip}}) =
        \\frac{1}{4\\pi}\\left[
            \\frac{q_{\\mathrm{tip}}\\mathbf{R}'}{r'^3}
            + \\frac{3(\\mathbf{m}_{\\mathrm{tip}}\\cdot\\mathbf{R}')\\mathbf{R}'}{r'^5}
            - \\frac{\\mathbf{m}_{\\mathrm{tip}}}{r'^3}
        \\right], \\qquad \\mathbf{R}' = \\mathbf{r} - \\mathbf{r}_{\\mathrm{tip}}.

    Parameters
    ----------
    points_m : array_like, shape ``(3,)`` or ``(..., 3)``
        Evaluation coordinates in meters.
    position_m : array_like, shape ``(3,)``
        Tip dipole/monopole position ``r_tip`` in meters.
    moment_Am2 : float | Sequence[float]
        Tip magnetic dipole moment in ``A * m^2``. A scalar is treated as ``(0, 0, moment_Am2)``.
    monopole_Am : float
        Tip effective magnetic monopole charge ``q_tip`` in ``A * m``.
    min_distance_m : float
        Minimum allowed separation ``r'`` in meters; closer points raise ``MfmCollisionError``.
    """
    pts = np.asarray(points_m, dtype=np.float64)
    if pts.ndim < 1 or pts.shape[-1] != 3:
        raise ValueError(f"points_m must have trailing dimension 3, got shape {pts.shape}")
    if not np.all(np.isfinite(pts)):
        raise ValueError("points_m contains non-finite values")

    pos = _normalize_vector3(position_m, "position_m")
    mom_norm = _normalize_moment(moment_Am2, "moment_Am2")
    mom = np.array(
        mom_norm if isinstance(mom_norm, tuple) else (0.0, 0.0, float(mom_norm)),
        dtype=np.float64,
    )
    q = _require_finite_float(monopole_Am, "monopole_Am")
    min_dist = _require_finite_float(min_distance_m, "min_distance_m", strictly_positive=True)

    orig_shape = pts.shape
    pts_flat = pts.reshape(-1, 3)
    if pts_flat.shape[0] == 0:
        return np.zeros(orig_shape, dtype=np.float64)

    R = pts_flat - pos[None, :]
    r2 = np.sum(R * R, axis=-1)
    min_r = math.sqrt(float(np.min(r2)))
    if min_r <= min_dist:
        raise MfmCollisionError(
            f"evaluation point collides with MFM tip position (min distance {min_r:.3e} m <= {min_dist:.3e} m)"
        )

    inv_r = 1.0 / np.sqrt(r2)
    inv_r2 = inv_r * inv_r
    inv_r3 = inv_r2 * inv_r
    inv_r5 = inv_r3 * inv_r2

    m_dot_R = np.sum(R * mom[None, :], axis=-1)
    H = _INV_4PI * (
        (q * inv_r3)[:, None] * R
        + (3.0 * m_dot_R * inv_r5)[:, None] * R
        - inv_r3[:, None] * mom[None, :]
    )
    return H.reshape(orig_shape)


# ---------------------------------------------------------------------------
# Internal geometry & state extraction
# ---------------------------------------------------------------------------


@dataclass(slots=True)
class _FemBodyGeometry:
    nodes: NDArray[np.float64]
    all_tets: NDArray[np.int32]
    all_tet_markers: NDArray[np.int64]
    mag_tets: NDArray[np.int32]
    boundary_triangles: NDArray[np.int32]  # (N_tri, 3) indices into nodes


@dataclass(slots=True)
class _FdmBodyGeometry:
    origin_xyz: tuple[float, float, float]
    cell_size_xyz: tuple[float, float, float]
    shape_zyx: tuple[int, int, int]
    active_mask_zyx: NDArray[np.bool_]
    column_top_z_yx: NDArray[np.float64]  # NaN where column has no active cells


@dataclass(slots=True)
class _DipoleExtentGeometry:
    centers_m: NDArray[np.float64]
    half_extents_m: NDArray[np.float64] | None


@dataclass(slots=True)
class _ExtractedSources:
    positions_m: NDArray[np.float64]
    moments_Am2: NDArray[np.float64]
    source_kind: str
    fem_geometry: _FemBodyGeometry | None = None
    fdm_geometry: _FdmBodyGeometry | None = None
    dipole_geometry: _DipoleExtentGeometry | None = None


def _tet_signed_volumes(nodes: NDArray[np.float64], tets: NDArray[np.int32]) -> NDArray[np.float64]:
    p0 = nodes[tets[:, 0]]
    e1 = nodes[tets[:, 1]] - p0
    e2 = nodes[tets[:, 2]] - p0
    e3 = nodes[tets[:, 3]] - p0
    return np.einsum("ij,ij->i", e1, np.cross(e2, e3)) / 6.0


def _extract_boundary_triangles(tets: NDArray[np.int32]) -> NDArray[np.int32]:
    """Return exterior triangular faces shared by exactly one tetrahedron."""
    if tets.shape[0] == 0:
        return np.zeros((0, 3), dtype=np.int32)
    f0 = tets[:, [0, 1, 2]]
    f1 = tets[:, [0, 1, 3]]
    f2 = tets[:, [0, 2, 3]]
    f3 = tets[:, [1, 2, 3]]
    all_faces = np.concatenate((f0, f1, f2, f3), axis=0)
    sorted_faces = np.sort(all_faces, axis=1)
    _, first_idx, counts = np.unique(sorted_faces, axis=0, return_index=True, return_counts=True)
    exterior_idx = first_idx[counts == 1]
    return all_faces[exterior_idx].astype(np.int32, copy=False)


def _extract_mesh_cells(
    mesh: Any,
) -> tuple[NDArray[np.float64], list[tuple[str, NDArray[np.int32]]], NDArray[np.int64], NDArray[np.str_] | None]:
    """Normalize a ``MeshData`` or mesh-IR mapping into ``(nodes, cell_list, markers, parts)``."""
    if isinstance(mesh, Mapping):
        nodes = np.asarray(mesh.get("nodes"), dtype=np.float64)
        if nodes.ndim != 2 or nodes.shape[1] != 3 or not np.all(np.isfinite(nodes)):
            raise MfmAnalysisError("mesh['nodes'] must be a finite (N, 3) array")
        if "cell_offsets" in mesh and "cell_nodes" in mesh:
            offsets = np.asarray(mesh["cell_offsets"], dtype=np.int64)
            cnodes = np.asarray(mesh["cell_nodes"], dtype=np.int32)
            ctypes_raw = mesh.get("cell_types")
            n_cells = len(offsets) - 1
            ctypes = (
                [str(c) for c in ctypes_raw]
                if ctypes_raw is not None
                else ["tet4" if (offsets[i + 1] - offsets[i]) == 4 else "prism6" for i in range(n_cells)]
            )
            cells = [(ctypes[i], cnodes[offsets[i] : offsets[i + 1]]) for i in range(n_cells)]
        else:
            raw_elems = mesh.get("elements", mesh.get("tets"))
            if raw_elems is None:
                raise MfmAnalysisError("mesh mapping must provide 'elements' (or 'cell_offsets'/'cell_nodes')")
            elems_arr = np.asarray(raw_elems, dtype=np.int32)
            if elems_arr.ndim != 2 or elems_arr.shape[1] not in (4, 6):
                raise MfmAnalysisError(f"unsupported mesh elements shape {elems_arr.shape}; expected (M, 4) or (M, 6)")
            ctype = "tet4" if elems_arr.shape[1] == 4 else "prism6"
            cells = [(ctype, elems_arr[i]) for i in range(elems_arr.shape[0])]
        raw_markers = mesh.get("element_markers")
        if raw_markers is None:
            markers = np.ones((len(cells),), dtype=np.int64)
        else:
            markers = np.asarray(raw_markers, dtype=np.int64)
            if markers.shape != (len(cells),):
                raise MfmAnalysisError("element_markers length does not match cell count")
        raw_parts = mesh.get("cell_mesh_parts")
        parts = None if raw_parts is None else np.asarray(raw_parts, dtype=np.str_)
        return nodes, cells, markers, parts

    # MeshData or duck-typed FEM mesh object
    if not (hasattr(mesh, "nodes") and hasattr(mesh, "cell_offsets") and hasattr(mesh, "cell_nodes")):
        raise MfmAnalysisError(f"unsupported FEM mesh object: {type(mesh).__name__}")
    nodes = np.asarray(mesh.nodes, dtype=np.float64)
    offsets = np.asarray(mesh.cell_offsets, dtype=np.int64)
    cnodes = np.asarray(mesh.cell_nodes, dtype=np.int32)
    ctypes = np.asarray(mesh.cell_types, dtype=np.str_)
    n_cells = len(ctypes)
    cells = [(str(ctypes[i]), cnodes[offsets[i] : offsets[i + 1]]) for i in range(n_cells)]
    markers = np.asarray(mesh.element_markers, dtype=np.int64)
    raw_parts = getattr(mesh, "cell_mesh_parts", None)
    parts = None if raw_parts is None or len(raw_parts) != n_cells else np.asarray(raw_parts, dtype=np.str_)
    return nodes, cells, markers, parts


def _select_magnetic_cell_mask(
    markers: NDArray[np.int64],
    parts: NDArray[np.str_] | None,
    magnetic_markers: Sequence[int] | None,
) -> NDArray[np.bool_]:
    n_cells = len(markers)
    if magnetic_markers is not None:
        wanted = [int(m) for m in magnetic_markers]
        if not wanted:
            raise ValueError("magnetic_markers must not be empty")
        mask = np.isin(markers, wanted)
    else:
        if np.any(markers > 0):
            mask = markers > 0
        else:
            mask = np.ones((n_cells,), dtype=bool)
        if parts is not None and len(parts) == n_cells:
            lowered = np.char.lower(parts)
            is_air = (lowered == "airbox") | (lowered == "vacuum") | (lowered == "air")
            mask = mask & (~is_air)
    if not np.any(mask):
        raise MfmAnalysisError("FEM mesh contains no magnetic cells matching the selected markers")
    return mask


def _expand_cells_to_tets(
    cells: list[tuple[str, NDArray[np.int32]]],
    markers: NDArray[np.int64],
) -> tuple[NDArray[np.int32], NDArray[np.int64], NDArray[np.int64]]:
    """Split ``tet4`` and ``prism6`` cells into conformal tetrahedra.

    Returns ``(tets, tet_markers, tet_to_cell_index)``.
    """
    tet_list: list[NDArray[np.int32]] = []
    marker_list: list[int] = []
    parent_list: list[int] = []
    for cid, (ctype, nids) in enumerate(cells):
        marker = int(markers[cid])
        if ctype == "tet4":
            if len(nids) != 4:
                raise MfmAnalysisError(f"tet4 cell {cid} has {len(nids)} nodes")
            tet_list.append(nids)
            marker_list.append(marker)
            parent_list.append(cid)
        elif ctype == "prism6":
            if len(nids) != 6:
                raise MfmAnalysisError(f"prism6 cell {cid} has {len(nids)} nodes")
            b0, b1, b2, t0, t1, t2 = (int(v) for v in nids)
            for sub in (
                np.array([b0, b1, b2, t0], dtype=np.int32),
                np.array([b1, b2, t0, t1], dtype=np.int32),
                np.array([b2, t0, t1, t2], dtype=np.int32),
            ):
                tet_list.append(sub)
                marker_list.append(marker)
                parent_list.append(cid)
        else:
            raise MfmAnalysisError(
                f"unsupported FEM cell type {ctype!r} for MFM post-processing; supported types are 'tet4' and 'prism6'"
            )
    if not tet_list:
        raise MfmAnalysisError("FEM mesh contains no volume cells")
    return (
        np.asarray(tet_list, dtype=np.int32),
        np.asarray(marker_list, dtype=np.int64),
        np.asarray(parent_list, dtype=np.int64),
    )


def _extract_fem_sources(
    mesh: Any,
    m_raw: ArrayLike,
    ms_raw: float | ArrayLike | None,
    *,
    moment_mode: Literal["element", "nodal"],
    magnetic_markers: Sequence[int] | None,
) -> _ExtractedSources:
    if ms_raw is None:
        raise MfmAnalysisError("Ms (saturation magnetization in A/m) must be provided for FEM states")

    nodes, cells, markers, parts = _extract_mesh_cells(mesh)
    n_nodes = nodes.shape[0]
    n_cells = len(cells)
    mag_cell_mask = _select_magnetic_cell_mask(markers, parts, magnetic_markers)
    mag_cell_indices = np.flatnonzero(mag_cell_mask)
    n_mag_cells = int(mag_cell_indices.size)

    all_tets, all_tet_markers, tet_to_cell = _expand_cells_to_tets(cells, markers)
    mag_tet_mask = mag_cell_mask[tet_to_cell]
    mag_tets = all_tets[mag_tet_mask]
    mag_tet_vols = np.abs(_tet_signed_volumes(nodes, mag_tets))

    m_arr = np.asarray(m_raw, dtype=np.float64)
    if m_arr.ndim != 2 or m_arr.shape[1] != 3 or not np.all(np.isfinite(m_arr)):
        raise MfmAnalysisError(f"FEM magnetization m must be finite with shape (N, 3), got {m_arr.shape}")

    if m_arr.shape[0] == n_nodes:
        m_scope = "nodal"
    elif m_arr.shape[0] == n_cells:
        m_scope = "all_cells"
    elif m_arr.shape[0] == n_mag_cells:
        m_scope = "mag_cells"
    else:
        raise MfmAnalysisError(
            f"FEM magnetization length {m_arr.shape[0]} matches neither node count ({n_nodes}), "
            f"cell count ({n_cells}), nor magnetic cell count ({n_mag_cells})"
        )

    # Normalize Ms (allow Ms >= 0 for paramagnetic subdomains, reject < 0 or non-finite)
    if isinstance(ms_raw, (int, float, np.floating, np.integer)) and not isinstance(ms_raw, bool):
        ms_scalar = _require_finite_float(ms_raw, "Ms", nonnegative=True)
        ms_scope = "scalar"
        ms_arr = np.empty((0,), dtype=np.float64)
    else:
        ms_arr = np.asarray(ms_raw, dtype=np.float64).reshape(-1)
        if not np.all(np.isfinite(ms_arr)) or np.any(ms_arr < 0.0):
            raise MfmAnalysisError("Ms must contain finite non-negative values (Ms >= 0)")
        ms_scalar = 0.0
        if ms_arr.size == 1:
            ms_scalar = float(ms_arr[0])
            ms_scope = "scalar"
        elif ms_arr.shape[0] == n_nodes:
            ms_scope = "nodal"
        elif ms_arr.shape[0] == n_cells:
            ms_scope = "all_cells"
        elif ms_arr.shape[0] == n_mag_cells:
            ms_scope = "mag_cells"
        else:
            raise MfmAnalysisError(
                f"FEM Ms length {ms_arr.shape[0]} matches neither node count ({n_nodes}), "
                f"cell count ({n_cells}), nor magnetic cell count ({n_mag_cells})"
            )

    boundary_triangles = _extract_boundary_triangles(mag_tets)
    fem_geom = _FemBodyGeometry(
        nodes=nodes,
        all_tets=all_tets,
        all_tet_markers=all_tet_markers,
        mag_tets=mag_tets,
        boundary_triangles=boundary_triangles,
    )

    if moment_mode == "nodal":
        if m_scope != "nodal":
            raise MfmAnalysisError("moment_mode='nodal' requires nodal magnetization of shape (n_nodes, 3)")
        if ms_scope not in {"scalar", "nodal"}:
            raise MfmAnalysisError("moment_mode='nodal' requires scalar or nodal Ms")
        # Compute lumped volume per node over magnetic cells (exact 1/n_verts share per cell)
        cell_vols = np.zeros((n_cells,), dtype=np.float64)
        np.add.at(cell_vols, tet_to_cell[mag_tet_mask], mag_tet_vols)
        nodal_vols = np.zeros((n_nodes,), dtype=np.float64)
        for cid in mag_cell_indices:
            _, nids = cells[int(cid)]
            nodal_vols[nids] += cell_vols[int(cid)] / float(len(nids))
        active_nodes = np.flatnonzero(nodal_vols > 0.0)
        ms_nodes = (
            np.full((active_nodes.size,), ms_scalar, dtype=np.float64)
            if ms_scope == "scalar"
            else ms_arr[active_nodes]
        )
        positions = nodes[active_nodes]
        moments = (ms_nodes * nodal_vols[active_nodes])[:, None] * m_arr[active_nodes]
        return _ExtractedSources(
            positions_m=positions,
            moments_Am2=moments,
            source_kind="fem_nodal",
            fem_geometry=fem_geom,
        )

    if moment_mode != "element":
        raise ValueError(f"moment_mode must be 'element' or 'nodal', got {moment_mode!r}")

    # Element-integrated magnetic moments (exact P1 integral on each sub-tet, aggregated per magnetic cell)
    mag_tet_parents = tet_to_cell[mag_tet_mask]
    cell_to_local = np.full((n_cells,), -1, dtype=np.int64)
    cell_to_local[mag_cell_indices] = np.arange(n_mag_cells, dtype=np.int64)
    sub_local_idx = cell_to_local[mag_tet_parents]

    # Sub-tet centroids & volume-weighted cell centroids
    tet_centroids = np.mean(nodes[mag_tets], axis=1)  # (N_mag_tets, 3)
    cell_vols = np.zeros((n_mag_cells,), dtype=np.float64)
    cell_weighted_pos = np.zeros((n_mag_cells, 3), dtype=np.float64)
    np.add.at(cell_vols, sub_local_idx, mag_tet_vols)
    np.add.at(cell_weighted_pos, sub_local_idx, mag_tet_vols[:, None] * tet_centroids)
    safe_vols = np.where(cell_vols > 0.0, cell_vols, 1.0)
    cell_centroids = cell_weighted_pos / safe_vols[:, None]

    # Sub-tet moment integral int_tet Ms(x) * m(x) dV
    if m_scope == "nodal" and ms_scope == "nodal":
        # Exact P1 bilinear product integral on tet4: (V / 20) * [(sum Ms_a)(sum m_b) + sum Ms_a m_a]
        m_vert = m_arr[mag_tets]  # (N_mag_tets, 4, 3)
        ms_vert = ms_arr[mag_tets]  # (N_mag_tets, 4)
        sum_ms = np.sum(ms_vert, axis=1)  # (N_mag_tets,)
        sum_m = np.sum(m_vert, axis=1)  # (N_mag_tets, 3)
        diag_term = np.einsum("ij,ijk->ik", ms_vert, m_vert)
        tet_moments = (mag_tet_vols / 20.0)[:, None] * (sum_ms[:, None] * sum_m + diag_term)
    else:
        if m_scope == "nodal":
            tet_m = np.mean(m_arr[mag_tets], axis=1)
        elif m_scope == "all_cells":
            tet_m = m_arr[mag_tet_parents]
        else:
            tet_m = m_arr[sub_local_idx]

        if ms_scope == "scalar":
            tet_ms = np.full((mag_tets.shape[0],), ms_scalar, dtype=np.float64)
        elif ms_scope == "nodal":
            tet_ms = np.mean(ms_arr[mag_tets], axis=1)
        elif ms_scope == "all_cells":
            tet_ms = ms_arr[mag_tet_parents]
        else:
            tet_ms = ms_arr[sub_local_idx]

        tet_moments = (mag_tet_vols * tet_ms)[:, None] * tet_m

    cell_moments = np.zeros((n_mag_cells, 3), dtype=np.float64)
    np.add.at(cell_moments, sub_local_idx, tet_moments)

    return _ExtractedSources(
        positions_m=cell_centroids,
        moments_Am2=cell_moments,
        source_kind="fem_element",
        fem_geometry=fem_geom,
    )


def _extract_fdm_sources(
    m_zyx: NDArray[np.float64],
    active_mask_zyx: NDArray[np.bool_],
    origin_xyz: tuple[float, float, float],
    cell_size_xyz: tuple[float, float, float],
    ms_raw: float | ArrayLike | None,
    *,
    axis_order: str = "zyx",
) -> _ExtractedSources:
    if ms_raw is None:
        raise MfmAnalysisError("Ms (saturation magnetization in A/m) must be provided for FDM states")
    nz, ny, nx, comp = m_zyx.shape
    if comp != 3:
        raise MfmAnalysisError(f"FDM magnetization must have 3 components, got {comp}")
    if active_mask_zyx.shape != (nz, ny, nx):
        raise MfmAnalysisError(
            f"FDM active mask shape {active_mask_zyx.shape} does not match grid {(nz, ny, nx)}"
        )
    if not np.any(active_mask_zyx):
        raise MfmAnalysisError("FDM state contains no active physical body cells")
    if not np.all(np.isfinite(m_zyx[active_mask_zyx])):
        raise MfmAnalysisError("FDM magnetization contains non-finite values on active cells")

    dx, dy, dz = (
        _require_finite_float(cell_size_xyz[0], "dx", strictly_positive=True),
        _require_finite_float(cell_size_xyz[1], "dy", strictly_positive=True),
        _require_finite_float(cell_size_xyz[2], "dz", strictly_positive=True),
    )
    x0, y0, z0 = (
        _require_finite_float(origin_xyz[0], "origin_x"),
        _require_finite_float(origin_xyz[1], "origin_y"),
        _require_finite_float(origin_xyz[2], "origin_z"),
    )

    # Normalize Ms onto (nz, ny, nx)
    if isinstance(ms_raw, (int, float, np.floating, np.integer)) and not isinstance(ms_raw, bool):
        ms_grid = np.full((nz, ny, nx), _require_finite_float(ms_raw, "Ms", nonnegative=True), dtype=np.float64)
    else:
        ms_arr = np.asarray(ms_raw, dtype=np.float64)
        if axis_order == "xyz" and ms_arr.shape == (nx, ny, nz):
            ms_arr = np.transpose(ms_arr, (2, 1, 0))
        if ms_arr.shape != (nz, ny, nx):
            raise MfmAnalysisError(
                f"FDM Ms array shape {ms_arr.shape} does not match grid {(nz, ny, nx)}"
            )
        if not np.all(np.isfinite(ms_arr[active_mask_zyx])) or np.any(ms_arr[active_mask_zyx] < 0.0):
            raise MfmAnalysisError("FDM Ms must contain finite non-negative values (Ms >= 0)")
        ms_grid = ms_arr

    # Build active cell centers & moments
    iz_idx, iy_idx, ix_idx = np.nonzero(active_mask_zyx)
    cx = x0 + (ix_idx.astype(np.float64) + 0.5) * dx
    cy = y0 + (iy_idx.astype(np.float64) + 0.5) * dy
    cz = z0 + (iz_idx.astype(np.float64) + 0.5) * dz
    positions = np.column_stack((cx, cy, cz))

    voxel_vol = dx * dy * dz
    moments = (ms_grid[iz_idx, iy_idx, ix_idx] * voxel_vol)[:, None] * m_zyx[iz_idx, iy_idx, ix_idx]

    # Precompute exact column top-surface height z_top[iy, ix] = max_{iz active}(z0 + (iz + 1)*dz)
    z_top_per_iz = z0 + (np.arange(nz, dtype=np.float64) + 1.0) * dz
    z_top_masked = np.where(active_mask_zyx, z_top_per_iz[:, None, None], -np.inf)
    col_top_z = np.max(z_top_masked, axis=0)
    col_top_z = np.where(np.isfinite(col_top_z), col_top_z, np.nan)

    fdm_geom = _FdmBodyGeometry(
        origin_xyz=(x0, y0, z0),
        cell_size_xyz=(dx, dy, dz),
        shape_zyx=(nz, ny, nx),
        active_mask_zyx=active_mask_zyx.copy(),
        column_top_z_yx=col_top_z,
    )
    return _ExtractedSources(
        positions_m=positions,
        moments_Am2=moments,
        source_kind="fdm",
        fdm_geometry=fdm_geom,
    )


def _extract_sources(
    state: Any,
    *,
    ms_Apm: float | ArrayLike | None,
    moment_mode: Literal["element", "nodal"],
    magnetic_markers: Sequence[int] | None,
) -> _ExtractedSources:
    # 1. FEMMagnetizationState
    if isinstance(state, FEMMagnetizationState):
        return _extract_fem_sources(
            state.mesh,
            state.values,
            ms_Apm,
            moment_mode=moment_mode,
            magnetic_markers=magnetic_markers,
        )

    # 2. StructuredMagnetization (FDM)
    if isinstance(state, StructuredMagnetization):
        final = state.final_values  # MaskedArray (nz, ny, nx, 3)
        data = np.asarray(np.ma.getdata(final), dtype=np.float64)
        mask = np.ma.getmaskarray(final)
        active = ~np.any(mask, axis=-1) if mask.ndim == 4 else np.ones(data.shape[:3], dtype=bool)
        ms_val = ms_Apm if ms_Apm is not None else state.metadata.get("Ms", state.metadata.get("ms_Apm"))
        return _extract_fdm_sources(
            data,
            active,
            state.grid.bounds_min_xyz,
            state.grid.cell_size_xyz,
            ms_val,
            axis_order="zyx",
        )

    # 3. Mapping-based state (FEM, FDM, or explicit dipoles)
    if isinstance(state, Mapping):
        ms_val = (
            ms_Apm
            if ms_Apm is not None
            else state.get("Ms", state.get("ms", state.get("ms_Apm")))
        )

        # 3a. FEM mapping
        if "mesh" in state or ("nodes" in state and ("elements" in state or "tets" in state or "cell_nodes" in state)):
            mesh_obj = state["mesh"] if "mesh" in state else state
            m_val = state.get("m", state.get("values", state.get("magnetization")))
            if m_val is None:
                raise MfmAnalysisError("FEM state mapping must contain 'm' (or 'values'/'magnetization')")
            return _extract_fem_sources(
                mesh_obj,
                m_val,
                ms_val,
                moment_mode=moment_mode,
                magnetic_markers=magnetic_markers,
            )

        # 3b. Direct dipole collection
        if "cell_centers_m" in state or "positions_m" in state:
            pos_raw = state.get("cell_centers_m", state.get("positions_m"))
            positions = np.asarray(pos_raw, dtype=np.float64)
            if positions.ndim != 2 or positions.shape[1] != 3 or not np.all(np.isfinite(positions)):
                raise MfmAnalysisError(f"source positions must have finite shape (M, 3), got {positions.shape}")
            if "moments_Am2" in state or "moments" in state:
                mom_raw = state.get("moments_Am2", state.get("moments"))
                moments = np.asarray(mom_raw, dtype=np.float64)
                if moments.shape != positions.shape or not np.all(np.isfinite(moments)):
                    raise MfmAnalysisError("moments_Am2 must be finite and match positions shape (M, 3)")
            else:
                m_raw = state.get("m", state.get("magnetization"))
                vol_raw = state.get("volumes_m3", state.get("volumes"))
                if m_raw is None or vol_raw is None or ms_val is None:
                    raise MfmAnalysisError(
                        "dipole state must provide either 'moments_Am2' or ('m', 'Ms', 'volumes_m3')"
                    )
                m_arr = np.asarray(m_raw, dtype=np.float64)
                if m_arr.shape != positions.shape or not np.all(np.isfinite(m_arr)):
                    raise MfmAnalysisError("dipole 'm' must be finite with shape (M, 3)")
                vol_arr = np.asarray(vol_raw, dtype=np.float64).reshape(-1)
                if vol_arr.size == 1:
                    vol_arr = np.full((positions.shape[0],), float(vol_arr[0]), dtype=np.float64)
                if vol_arr.shape != (positions.shape[0],) or not np.all(np.isfinite(vol_arr)) or np.any(vol_arr < 0.0):
                    raise MfmAnalysisError("volumes_m3 must be finite and non-negative with length M")
                if isinstance(ms_val, (int, float, np.floating, np.integer)) and not isinstance(ms_val, bool):
                    ms_arr = np.full(
                        (positions.shape[0],),
                        _require_finite_float(ms_val, "Ms", nonnegative=True),
                        dtype=np.float64,
                    )
                else:
                    ms_arr = np.asarray(ms_val, dtype=np.float64).reshape(-1)
                    if ms_arr.shape != (positions.shape[0],) or not np.all(np.isfinite(ms_arr)) or np.any(ms_arr < 0.0):
                        raise MfmAnalysisError("Ms must be finite and non-negative with length M")
                moments = (ms_arr * vol_arr)[:, None] * m_arr

            half_extents: NDArray[np.float64] | None = None
            if "half_extents_m" in state and state["half_extents_m"] is not None:
                he = np.asarray(state["half_extents_m"], dtype=np.float64)
                if he.shape == (3,):
                    he = np.broadcast_to(he[None, :], positions.shape).copy()
                elif he.shape != positions.shape:
                    raise MfmAnalysisError("half_extents_m must have shape (3,) or (M, 3)")
                if not np.all(np.isfinite(he)) or np.any(he < 0.0):
                    raise MfmAnalysisError("half_extents_m must be finite and non-negative")
                half_extents = he

            return _ExtractedSources(
                positions_m=positions,
                moments_Am2=moments,
                source_kind="dipoles",
                dipole_geometry=_DipoleExtentGeometry(centers_m=positions, half_extents_m=half_extents),
            )

        # 3c. FDM mapping
        if "m" in state and ("cell_size_m" in state or "cell_size" in state or "grid" in state):
            axis_order = str(state.get("axis_order", "zyx")).strip().lower()
            if axis_order not in {"zyx", "xyz"}:
                raise MfmAnalysisError(f"unsupported FDM axis_order {axis_order!r}; expected 'zyx' or 'xyz'")
            m_arr = np.asarray(state["m"], dtype=np.float64)
            if m_arr.ndim == 5:
                m_arr = m_arr[-1]
            if m_arr.ndim != 4 or m_arr.shape[-1] != 3:
                raise MfmAnalysisError(f"FDM state 'm' must have shape (nz, ny, nx, 3) or (nx, ny, nz, 3), got {m_arr.shape}")
            if axis_order == "xyz":
                m_zyx = np.transpose(m_arr, (2, 1, 0, 3))
            else:
                m_zyx = m_arr

            grid_obj = state.get("grid")
            if isinstance(grid_obj, CartesianGrid):
                origin_xyz = grid_obj.bounds_min_xyz
                cell_size_xyz = grid_obj.cell_size_xyz
            else:
                cs_raw = state.get("cell_size_m", state.get("cell_size"))
                cs_vec = _normalize_vector3(cs_raw, "cell_size_m")
                cell_size_xyz = (float(cs_vec[0]), float(cs_vec[1]), float(cs_vec[2]))
                orig_raw = state.get("origin_m", state.get("origin", (0.0, 0.0, 0.0)))
                orig_vec = _normalize_vector3(orig_raw, "origin_m")
                origin_xyz = (float(orig_vec[0]), float(orig_vec[1]), float(orig_vec[2]))

            mask_raw = state.get("active_mask", state.get("mask"))
            if mask_raw is None:
                active = np.ones(m_zyx.shape[:3], dtype=bool)
            else:
                active = np.asarray(mask_raw, dtype=bool)
                if axis_order == "xyz" and active.shape == (m_zyx.shape[2], m_zyx.shape[1], m_zyx.shape[0]):
                    active = np.transpose(active, (2, 1, 0))
            return _extract_fdm_sources(
                m_zyx,
                active,
                origin_xyz,
                cell_size_xyz,
                ms_val,
                axis_order=axis_order,
            )

    raise MfmAnalysisError(
        f"unsupported state type {type(state).__name__}; expected FEMMagnetizationState, "
        "StructuredMagnetization, or a FEM/FDM/dipole state mapping"
    )


# ---------------------------------------------------------------------------
# PBC coordinate wrapping, top-surface evaluation, and fail-closed collision
# ---------------------------------------------------------------------------


def _wrap_axis(coords: NDArray[np.float64], origin: float, period: float | None) -> NDArray[np.float64]:
    if period is None:
        return coords
    return origin + np.mod(coords - origin, period)


def _fem_top_surface_at_xy(
    fem: _FemBodyGeometry,
    xy: NDArray[np.float64],
    pbc_periods: tuple[float | None, float | None],
) -> tuple[NDArray[np.float64], NDArray[np.bool_]]:
    """Exact upper surface height ``z_top(x, y)`` of a FEM magnetic body via 2D triangle coverage.

    Returns ``(z_top, covered_mask)`` where ``covered_mask`` is True for points inside the
    lateral xy footprint of the magnetic body; outside points fall back to nearest top vertex.
    """
    n_pts = xy.shape[0]
    tris = fem.boundary_triangles
    nodes = fem.nodes
    if tris.shape[0] == 0:
        raise MfmAnalysisError("FEM magnetic body has no exterior surface triangles")

    tri_pts = nodes[tris]  # (N_tri, 3, 3)
    p0 = tri_pts[:, 0, :]
    p1 = tri_pts[:, 1, :]
    p2 = tri_pts[:, 2, :]

    # Filter out strictly vertical triangles whose xy projection has zero area
    e1x = p1[:, 0] - p0[:, 0]
    e1y = p1[:, 1] - p0[:, 1]
    e2x = p2[:, 0] - p0[:, 0]
    e2y = p2[:, 1] - p0[:, 1]
    det2d = e1x * e2y - e1y * e2x
    non_vert = np.abs(det2d) > 1.0e-30
    if not np.any(non_vert):
        raise MfmAnalysisError("FEM magnetic body has no non-vertical surface triangles")

    p0 = p0[non_vert]
    p1 = p1[non_vert]
    p2 = p2[non_vert]
    e1x, e1y = e1x[non_vert], e1y[non_vert]
    e2x, e2y = e2x[non_vert], e2y[non_vert]
    inv_det = 1.0 / det2d[non_vert]

    tri_xmin = np.minimum(np.minimum(p0[:, 0], p1[:, 0]), p2[:, 0])
    tri_xmax = np.maximum(np.maximum(p0[:, 0], p1[:, 0]), p2[:, 0])
    tri_ymin = np.minimum(np.minimum(p0[:, 1], p1[:, 1]), p2[:, 1])
    tri_ymax = np.maximum(np.maximum(p0[:, 1], p1[:, 1]), p2[:, 1])

    body_xmin = float(np.min(tri_xmin))
    body_ymin = float(np.min(tri_ymin))
    qx = _wrap_axis(xy[:, 0], body_xmin, pbc_periods[0])
    qy = _wrap_axis(xy[:, 1], body_ymin, pbc_periods[1])

    z_top = np.full((n_pts,), -np.inf, dtype=np.float64)
    tol_bb = 1.0e-12 * max(1.0, float(np.max(tri_xmax) - body_xmin), float(np.max(tri_ymax) - body_ymin))

    for idx in range(n_pts):
        x_val = qx[idx]
        y_val = qy[idx]
        cand = np.flatnonzero(
            (tri_xmin - tol_bb <= x_val)
            & (x_val <= tri_xmax + tol_bb)
            & (tri_ymin - tol_bb <= y_val)
            & (y_val <= tri_ymax + tol_bb)
        )
        if cand.size == 0:
            continue
        rx = x_val - p0[cand, 0]
        ry = y_val - p0[cand, 1]
        u = (rx * e2y[cand] - ry * e2x[cand]) * inv_det[cand]
        v = (e1x[cand] * ry - e1y[cand] * rx) * inv_det[cand]
        w = 1.0 - u - v
        inside = (u >= -_BARY_TOL) & (v >= -_BARY_TOL) & (w >= -_BARY_TOL)
        if np.any(inside):
            c_in = cand[inside]
            z_vals = w[inside] * p0[c_in, 2] + u[inside] * p1[c_in, 2] + v[inside] * p2[c_in, 2]
            z_top[idx] = float(np.max(z_vals))

    covered = np.isfinite(z_top)
    if not np.all(covered):
        # Continuous nearest-surface fallback ONLY outside the lateral xy footprint
        surf_node_ids = np.unique(tris.reshape(-1))
        surf_pts = nodes[surf_node_ids]
        uncovered_idx = np.flatnonzero(~covered)
        for idx in uncovered_idx:
            dx = surf_pts[:, 0] - qx[idx]
            dy = surf_pts[:, 1] - qy[idx]
            d2 = dx * dx + dy * dy
            min_d2 = float(np.min(d2))
            near = d2 <= min_d2 + 1.0e-24
            z_top[idx] = float(np.max(surf_pts[near, 2]))

    return z_top, covered


def _fdm_top_surface_at_xy(
    fdm: _FdmBodyGeometry,
    xy: NDArray[np.float64],
    pbc_periods: tuple[float | None, float | None],
) -> tuple[NDArray[np.float64], NDArray[np.bool_]]:
    """Exact upper surface height ``z_top(x, y)`` of an FDM voxel body."""
    _, ny, nx = fdm.shape_zyx
    x0, y0, _ = fdm.origin_xyz
    dx, dy, _ = fdm.cell_size_xyz
    qx = _wrap_axis(xy[:, 0], x0, pbc_periods[0])
    qy = _wrap_axis(xy[:, 1], y0, pbc_periods[1])

    fx = (qx - x0) / dx
    fy = (qy - y0) / dy
    ix = np.floor(fx).astype(np.int64)
    iy = np.floor(fy).astype(np.int64)
    # Handle exact upper boundary x == x0 + nx*dx smoothly
    ix = np.where((ix == nx) & (np.abs(fx - nx) <= 1.0e-9), nx - 1, ix)
    iy = np.where((iy == ny) & (np.abs(fy - ny) <= 1.0e-9), ny - 1, iy)

    in_grid = (ix >= 0) & (ix < nx) & (iy >= 0) & (iy < ny)
    z_top = np.full((xy.shape[0],), np.nan, dtype=np.float64)
    if np.any(in_grid):
        z_top[in_grid] = fdm.column_top_z_yx[iy[in_grid], ix[in_grid]]
    covered = np.isfinite(z_top)

    if not np.all(covered):
        valid_iy, valid_ix = np.nonzero(np.isfinite(fdm.column_top_z_yx))
        col_cx = x0 + (valid_ix.astype(np.float64) + 0.5) * dx
        col_cy = y0 + (valid_iy.astype(np.float64) + 0.5) * dy
        col_z = fdm.column_top_z_yx[valid_iy, valid_ix]
        for idx in np.flatnonzero(~covered):
            d2 = (col_cx - qx[idx]) ** 2 + (col_cy - qy[idx]) ** 2
            z_top[idx] = float(col_z[int(np.argmin(d2))])

    return z_top, covered


def _check_fem_collisions(
    fem: _FemBodyGeometry,
    scan_pts: NDArray[np.float64],
    pbc_periods: tuple[float | None, float | None],
    *,
    enforce_above_body: bool,
    min_clearance_m: float,
) -> None:
    nodes = fem.nodes
    tets = fem.mag_tets
    p0 = nodes[tets[:, 0]]
    p1 = nodes[tets[:, 1]]
    p2 = nodes[tets[:, 2]]
    p3 = nodes[tets[:, 3]]

    tet_min = np.minimum(np.minimum(p0, p1), np.minimum(p2, p3))
    tet_max = np.maximum(np.maximum(p0, p1), np.maximum(p2, p3))
    body_xmin = float(np.min(tet_min[:, 0]))
    body_ymin = float(np.min(tet_min[:, 1]))

    q = scan_pts.copy()
    q[:, 0] = _wrap_axis(q[:, 0], body_xmin, pbc_periods[0])
    q[:, 1] = _wrap_axis(q[:, 1], body_ymin, pbc_periods[1])

    # 1. Exact 3D point-in-tetrahedron collision check (always fail-closed!)
    e1 = p1 - p0
    e2 = p2 - p0
    e3 = p3 - p0
    # M_k = [e1_k, e2_k, e3_k] (3x3 per tet)
    M = np.stack((e1, e2, e3), axis=-1)  # (N_tet, 3, 3)

    tol = max(min_clearance_m, 1.0e-12)
    colliding_indices: list[int] = []
    for idx in range(q.shape[0]):
        pt = q[idx]
        cand = np.flatnonzero(
            (tet_min[:, 0] - tol <= pt[0])
            & (pt[0] <= tet_max[:, 0] + tol)
            & (tet_min[:, 1] - tol <= pt[1])
            & (pt[1] <= tet_max[:, 1] + tol)
            & (tet_min[:, 2] - tol <= pt[2])
            & (pt[2] <= tet_max[:, 2] + tol)
        )
        if cand.size == 0:
            continue
        rhs = pt[None, :] - p0[cand]  # (K, 3)
        try:
            uvw = np.linalg.solve(M[cand], rhs[..., None])[..., 0]
        except np.linalg.LinAlgError:
            continue
        l0 = 1.0 - np.sum(uvw, axis=1)
        inside = (l0 >= -_BARY_TOL) & np.all(uvw >= -_BARY_TOL, axis=1)
        if np.any(inside):
            colliding_indices.append(idx)

    if colliding_indices:
        raise MfmCollisionError(
            f"MFM scan collides with FEM magnetic body at {len(colliding_indices)} scan point(s) "
            f"(first index {colliding_indices[0]} at {scan_pts[colliding_indices[0]].tolist()})"
        )

    # 2. Enforce scan strictly above magnetic top surface over the body footprint
    if enforce_above_body:
        z_body_top, covered = _fem_top_surface_at_xy(fem, scan_pts[:, :2], pbc_periods)
        clearance = scan_pts[:, 2] - z_body_top
        bad = covered & (clearance <= min_clearance_m)
        if np.any(bad):
            first = int(np.flatnonzero(bad)[0])
            raise MfmCollisionError(
                f"MFM scan violates top-surface clearance above FEM magnetic body at "
                f"{int(np.sum(bad))} point(s) (min clearance {float(np.min(clearance[bad])):.3e} m "
                f"<= {min_clearance_m:.3e} m; first index {first})"
            )


def _check_fdm_collisions(
    fdm: _FdmBodyGeometry,
    scan_pts: NDArray[np.float64],
    pbc_periods: tuple[float | None, float | None],
    *,
    enforce_above_body: bool,
    min_clearance_m: float,
) -> None:
    nz, ny, nx = fdm.shape_zyx
    x0, y0, z0 = fdm.origin_xyz
    dx, dy, dz = fdm.cell_size_xyz

    qx = _wrap_axis(scan_pts[:, 0], x0, pbc_periods[0])
    qy = _wrap_axis(scan_pts[:, 1], y0, pbc_periods[1])
    qz = scan_pts[:, 2]

    # 1. Exact voxel penetration check (always fail-closed!)
    fx = (qx - x0) / dx
    fy = (qy - y0) / dy
    fz = (qz - z0) / dz
    ix = np.floor(fx).astype(np.int64)
    iy = np.floor(fy).astype(np.int64)
    iz = np.floor(fz).astype(np.int64)
    ix = np.where((ix == nx) & (np.abs(fx - nx) <= 1.0e-9), nx - 1, ix)
    iy = np.where((iy == ny) & (np.abs(fy - ny) <= 1.0e-9), ny - 1, iy)
    iz = np.where((iz == nz) & (np.abs(fz - nz) <= 1.0e-9), nz - 1, iz)

    in_bounds = (ix >= 0) & (ix < nx) & (iy >= 0) & (iy < ny) & (iz >= 0) & (iz < nz)
    if np.any(in_bounds):
        inside_active = np.zeros((scan_pts.shape[0],), dtype=bool)
        inside_active[in_bounds] = fdm.active_mask_zyx[iz[in_bounds], iy[in_bounds], ix[in_bounds]]
        if np.any(inside_active):
            first = int(np.flatnonzero(inside_active)[0])
            raise MfmCollisionError(
                f"MFM scan collides with FDM magnetic body voxel at {int(np.sum(inside_active))} "
                f"point(s) (first index {first} at {scan_pts[first].tolist()})"
            )

    # 2. Enforce scan strictly above active FDM column top surface
    if enforce_above_body:
        z_body_top, covered = _fdm_top_surface_at_xy(fdm, scan_pts[:, :2], pbc_periods)
        clearance = qz - z_body_top
        bad = covered & (clearance <= min_clearance_m)
        if np.any(bad):
            first = int(np.flatnonzero(bad)[0])
            raise MfmCollisionError(
                f"MFM scan violates top-surface clearance above FDM magnetic body at "
                f"{int(np.sum(bad))} point(s) (min clearance {float(np.min(clearance[bad])):.3e} m "
                f"<= {min_clearance_m:.3e} m; first index {first})"
            )


def _check_dipole_extent_collisions(
    dip: _DipoleExtentGeometry,
    scan_pts: NDArray[np.float64],
    pbc_periods: tuple[float | None, float | None],
    pbc_images: tuple[int, int],
    *,
    min_clearance_m: float,
) -> None:
    if dip.half_extents_m is None or dip.centers_m.shape[0] == 0:
        return
    he = dip.half_extents_m
    nx_list = range(-pbc_images[0], pbc_images[0] + 1) if pbc_periods[0] is not None else (0,)
    ny_list = range(-pbc_images[1], pbc_images[1] + 1) if pbc_periods[1] is not None else (0,)
    for ix in nx_list:
        sx = ix * (pbc_periods[0] or 0.0)
        for iy in ny_list:
            sy = iy * (pbc_periods[1] or 0.0)
            shifted = dip.centers_m + np.array([[sx, sy, 0.0]], dtype=np.float64)
            for idx in range(scan_pts.shape[0]):
                diff = np.abs(scan_pts[idx][None, :] - shifted)
                hit = np.all(diff <= he + min_clearance_m, axis=1)
                if np.any(hit):
                    raise MfmCollisionError(
                        f"MFM scan collides with source bounding extent at scan index {idx}"
                    )


# ---------------------------------------------------------------------------
# Optional FEM airbox H_demag / demag_phi cross-check
# ---------------------------------------------------------------------------


def _evaluate_airbox_crosscheck(
    *,
    mesh_obj: Any,
    scan_pts: NDArray[np.float64],
    dipole_Hz: NDArray[np.float64],
    pbc_periods: tuple[float | None, float | None],
    airbox_h_demag_Apm: ArrayLike | None,
    airbox_demag_phi_A: ArrayLike | None,
    magnetic_markers: Sequence[int] | None,
) -> MfmAirboxCrossCheck:
    nodes, cells, markers, parts = _extract_mesh_cells(mesh_obj)
    n_nodes = nodes.shape[0]
    all_tets, all_tet_markers, tet_to_cell = _expand_cells_to_tets(cells, markers)

    h_arr: NDArray[np.float64] | None = None
    if airbox_h_demag_Apm is not None:
        h_arr = np.asarray(airbox_h_demag_Apm, dtype=np.float64)
        if h_arr.shape != (n_nodes, 3) or not np.all(np.isfinite(h_arr)):
            raise MfmAnalysisError(
                f"airbox_h_demag_Apm must be finite with shape ({n_nodes}, 3), got {h_arr.shape}"
            )

    phi_arr: NDArray[np.float64] | None = None
    if airbox_demag_phi_A is not None:
        phi_arr = np.asarray(airbox_demag_phi_A, dtype=np.float64).reshape(-1)
        if phi_arr.shape != (n_nodes,) or not np.all(np.isfinite(phi_arr)):
            raise MfmAnalysisError(
                f"airbox_demag_phi_A must be finite with shape ({n_nodes},), got {phi_arr.shape}"
            )

    # Prefer non-magnetic airbox tets if present; otherwise search all tets in airbox_mesh
    if magnetic_markers is not None:
        non_mag = ~np.isin(all_tet_markers, [int(m) for m in magnetic_markers])
    else:
        non_mag = all_tet_markers == 0
        if parts is not None and len(parts) == len(cells):
            lowered = np.char.lower(parts[tet_to_cell])
            non_mag = non_mag | (lowered == "airbox") | (lowered == "vacuum") | (lowered == "air")
    search_tets = all_tets[non_mag] if np.any(non_mag) else all_tets

    p0 = nodes[search_tets[:, 0]]
    p1 = nodes[search_tets[:, 1]]
    p2 = nodes[search_tets[:, 2]]
    p3 = nodes[search_tets[:, 3]]
    tet_min = np.minimum(np.minimum(p0, p1), np.minimum(p2, p3))
    tet_max = np.maximum(np.maximum(p0, p1), np.maximum(p2, p3))
    M = np.stack((p1 - p0, p2 - p0, p3 - p0), axis=-1)

    mesh_xmin = float(np.min(tet_min[:, 0]))
    mesh_ymin = float(np.min(tet_min[:, 1]))
    q = scan_pts.copy()
    q[:, 0] = _wrap_axis(q[:, 0], mesh_xmin, pbc_periods[0])
    q[:, 1] = _wrap_axis(q[:, 1], mesh_ymin, pbc_periods[1])

    n_scan = scan_pts.shape[0]
    sampled_hz = np.full((n_scan,), np.nan, dtype=np.float64)
    sampled_phi_hz = np.full((n_scan,), np.nan, dtype=np.float64) if phi_arr is not None else None
    tol_bb = 1.0e-12 * max(1.0, float(np.max(tet_max) - np.min(tet_min)))

    for idx in range(n_scan):
        pt = q[idx]
        cand = np.flatnonzero(
            (tet_min[:, 0] - tol_bb <= pt[0])
            & (pt[0] <= tet_max[:, 0] + tol_bb)
            & (tet_min[:, 1] - tol_bb <= pt[1])
            & (pt[1] <= tet_max[:, 1] + tol_bb)
            & (tet_min[:, 2] - tol_bb <= pt[2])
            & (pt[2] <= tet_max[:, 2] + tol_bb)
        )
        if cand.size == 0:
            continue
        rhs = pt[None, :] - p0[cand]
        try:
            uvw = np.linalg.solve(M[cand], rhs[..., None])[..., 0]
        except np.linalg.LinAlgError:
            continue
        l0 = 1.0 - np.sum(uvw, axis=1)
        inside = (l0 >= -_BARY_TOL) & np.all(uvw >= -_BARY_TOL, axis=1)
        if not np.any(inside):
            continue
        hit_local = int(np.flatnonzero(inside)[0])
        tet_idx = int(cand[hit_local])
        bary = np.array([l0[hit_local], uvw[hit_local, 0], uvw[hit_local, 1], uvw[hit_local, 2]], dtype=np.float64)
        vids = search_tets[tet_idx]

        if h_arr is not None:
            sampled_hz[idx] = float(np.dot(bary, h_arr[vids, 2]))

        if phi_arr is not None and sampled_phi_hz is not None:
            # Exact P1 gradient: [1, x, y, z] * [c0, gx, gy, gz]^T = phi_v => H_z = -dphi/dz = -gz
            mat4 = np.ones((4, 4), dtype=np.float64)
            mat4[:, 1:] = nodes[vids]
            coeffs = np.linalg.solve(mat4, phi_arr[vids])
            hz_phi = float(-coeffs[3])
            sampled_phi_hz[idx] = hz_phi
            if h_arr is None:
                sampled_hz[idx] = hz_phi

    valid = np.isfinite(sampled_hz)
    sampled_count = int(np.sum(valid))
    if sampled_count == 0:
        raise MfmAnalysisError(
            "airbox cross-check failed: no MFM scan points fall inside the provided FEM airbox mesh"
        )

    diff = sampled_hz[valid] - dipole_Hz[valid]
    ref_norm = float(np.linalg.norm(dipole_Hz[valid]))
    max_abs = float(np.max(np.abs(diff)))
    rms = float(np.sqrt(np.mean(diff * diff)))
    rel_l2 = float(np.linalg.norm(diff) / max(ref_norm, 1.0e-30))

    phi_rel_l2: float | None = None
    if sampled_phi_hz is not None:
        valid_phi = np.isfinite(sampled_phi_hz)
        if np.any(valid_phi):
            pdiff = sampled_phi_hz[valid_phi] - dipole_Hz[valid_phi]
            pref = float(np.linalg.norm(dipole_Hz[valid_phi]))
            phi_rel_l2 = float(np.linalg.norm(pdiff) / max(pref, 1.0e-30))

    return MfmAirboxCrossCheck(
        sampled_count=sampled_count,
        total_scan_points=n_scan,
        airbox_Hz_Apm=sampled_hz,
        max_abs_diff_Apm=max_abs,
        rms_diff_Apm=rms,
        rel_l2_diff=rel_l2,
        phi_grad_Hz_Apm=sampled_phi_hz,
        phi_rel_l2_diff=phi_rel_l2,
    )


# ---------------------------------------------------------------------------
# Public dual-pass MFM lift-scan analyzer
# ---------------------------------------------------------------------------


def _resolve_tip_spec(
    tip: MfmTipSpec | None,
    tip_moment_Am2: float | Sequence[float] | None,
    tip_moment_z: float | None,
    tip_monopole_Am: float | None,
    tip_monopole_q: float | None,
    cantilever_q_over_k: float | None,
) -> MfmTipSpec:
    has_explicit = any(
        val is not None
        for val in (tip_moment_Am2, tip_moment_z, tip_monopole_Am, tip_monopole_q, cantilever_q_over_k)
    )
    if tip is not None:
        if not isinstance(tip, MfmTipSpec):
            raise TypeError(f"tip must be an MfmTipSpec instance, got {type(tip).__name__}")
        if has_explicit:
            raise ValueError("pass either 'tip=MfmTipSpec(...)' or explicit tip parameters, not both")
        return tip
    if tip_moment_Am2 is not None and tip_moment_z is not None:
        raise ValueError("specify only one of 'tip_moment_Am2' or 'tip_moment_z'")
    if tip_monopole_Am is not None and tip_monopole_q is not None:
        raise ValueError("specify only one of 'tip_monopole_Am' or 'tip_monopole_q'")

    moment = (
        tip_moment_Am2
        if tip_moment_Am2 is not None
        else (tip_moment_z if tip_moment_z is not None else 1.0e-16)
    )
    monopole = (
        tip_monopole_Am
        if tip_monopole_Am is not None
        else (tip_monopole_q if tip_monopole_q is not None else 0.0)
    )
    q_over_k = 1.0e3 if cantilever_q_over_k is None else cantilever_q_over_k
    return MfmTipSpec(
        tip_moment_Am2=moment,  # type: ignore[arg-type]
        tip_monopole_Am=monopole,
        cantilever_q_over_k=q_over_k,
    )


def _resolve_pbc(
    pbc_periods: tuple[float | None, float | None] | None,
    period_x_m: float | None,
    period_y_m: float | None,
    images: tuple[int, int] | None,
) -> tuple[tuple[float | None, float | None], tuple[int, int]]:
    if pbc_periods is not None and (period_x_m is not None or period_y_m is not None):
        raise ValueError("specify either 'pbc_periods' or 'period_x_m'/'period_y_m', not both")
    if pbc_periods is not None:
        if len(pbc_periods) != 2:
            raise ValueError("pbc_periods must be a 2-tuple (period_x_m, period_y_m)")
        px_raw, py_raw = pbc_periods
    else:
        px_raw, py_raw = period_x_m, period_y_m

    px = None if px_raw is None else _require_finite_float(px_raw, "period_x_m", strictly_positive=True)
    py = None if py_raw is None else _require_finite_float(py_raw, "period_y_m", strictly_positive=True)

    if images is None:
        ix = 3 if px is not None else 0
        iy = 3 if py is not None else 0
    else:
        if len(images) != 2:
            raise ValueError("images must be a 2-tuple (images_x, images_y)")
        ix_raw, iy_raw = images
        if isinstance(ix_raw, bool) or isinstance(iy_raw, bool) or not isinstance(ix_raw, (int, np.integer)) or not isinstance(iy_raw, (int, np.integer)):
            raise ValueError("images must contain non-negative integers")
        ix, iy = int(ix_raw), int(iy_raw)
        if ix < 0 or iy < 0:
            raise ValueError("images must contain non-negative integers")
        if ix > 0 and px is None:
            raise ValueError("nonzero x image count requires a positive x period")
        if iy > 0 and py is None:
            raise ValueError("nonzero y image count requires a positive y period")

    return (px, py), (ix, iy)


def _evaluate_top_surface(
    top_surface: Any,
    xy_flat: NDArray[np.float64],
    grid_shape: tuple[int, ...],
    extracted: _ExtractedSources,
    pbc_periods: tuple[float | None, float | None],
) -> NDArray[np.float64]:
    if top_surface is None or (isinstance(top_surface, str) and top_surface == "auto"):
        if extracted.fem_geometry is not None:
            z_top, _ = _fem_top_surface_at_xy(extracted.fem_geometry, xy_flat, pbc_periods)
            return z_top
        if extracted.fdm_geometry is not None:
            z_top, _ = _fdm_top_surface_at_xy(extracted.fdm_geometry, xy_flat, pbc_periods)
            return z_top
        raise ValueError("top_surface='auto' requires a FEM mesh or FDM grid; supply an explicit top_surface for raw dipoles")

    if hasattr(top_surface, "top_surface_z") and callable(top_surface.top_surface_z):
        top_surface = top_surface.top_surface_z

    if callable(top_surface):
        x_grid = xy_flat[:, 0].reshape(grid_shape)
        y_grid = xy_flat[:, 1].reshape(grid_shape)
        z_eval = np.asarray(top_surface(x_grid, y_grid), dtype=np.float64)
        if z_eval.shape != grid_shape:
            if z_eval.ndim == 0:
                z_eval = np.full(grid_shape, float(z_eval), dtype=np.float64)
            else:
                raise ValueError(f"top_surface callable returned shape {z_eval.shape}, expected {grid_shape}")
        if not np.all(np.isfinite(z_eval)):
            raise ValueError("top_surface callable returned non-finite values")
        return z_eval.reshape(-1)

    if isinstance(top_surface, (int, float, np.floating, np.integer)) and not isinstance(top_surface, bool):
        val = _require_finite_float(top_surface, "top_surface")
        return np.full((xy_flat.shape[0],), val, dtype=np.float64)

    arr = np.asarray(top_surface, dtype=np.float64)
    if arr.shape != grid_shape:
        if arr.size == xy_flat.shape[0] and arr.ndim == 1 and len(grid_shape) == 1:
            pass
        else:
            raise ValueError(f"top_surface array shape {arr.shape} does not match scan grid shape {grid_shape}")
    if not np.all(np.isfinite(arr)):
        raise ValueError("top_surface array contains non-finite values")
    return arr.reshape(-1)


def compute_mfm_lift_scan(
    state: Any,
    top_surface: Callable[[NDArray[np.float64], NDArray[np.float64]], NDArray[np.float64]]
    | ArrayLike
    | float
    | Literal["auto"]
    | Any
    | None = "auto",
    *,
    lift_m: float = DEFAULT_MFM_LIFT_M,
    scan_xy_m: ArrayLike | None = None,
    scan_points_m: ArrayLike | None = None,
    tip: MfmTipSpec | None = None,
    tip_moment_Am2: float | Sequence[float] | None = None,
    tip_moment_z: float | None = None,
    tip_monopole_Am: float | None = None,
    tip_monopole_q: float | None = None,
    cantilever_q_over_k: float | None = None,
    ms_Apm: float | ArrayLike | None = None,
    moment_mode: Literal["element", "nodal"] = "element",
    magnetic_markers: Sequence[int] | None = None,
    pbc_periods: tuple[float | None, float | None] | None = None,
    period_x_m: float | None = None,
    period_y_m: float | None = None,
    images: tuple[int, int] | None = None,
    airbox_h_demag_Apm: ArrayLike | None = None,
    airbox_demag_phi_A: ArrayLike | None = None,
    airbox_mesh: Any | None = None,
    enforce_above_body: bool = True,
    min_clearance_m: float = DEFAULT_MIN_CLEARANCE_M,
    chunk_size: int = 256,
) -> MfmScanResult:
    """Compute analytical dual-pass periodic MFM stray-field gradients and cantilever phase shift.

    Evaluates exact analytical vacuum dipolar stray field ``H_z``, ``dH_z/dz``, ``d^2H_z/dz^2``,
    vertical force gradient ``dF_z/dz``, and cantilever phase shift ``Delta_phi`` along a
    terrain-following curved surface ``r_scan(x, y) = (x, y, z_top(x, y) + lift_m)`` with
    1D/2D periodic image summation (Eqs. ``eq-vdw-mfm-phase-signal`` and ``eq-vdw-mfm-kernel-and-tip``).
    """
    lift = _require_finite_float(lift_m, "lift_m", strictly_positive=True)
    clearance = _require_finite_float(min_clearance_m, "min_clearance_m", strictly_positive=True)
    if isinstance(chunk_size, bool) or not isinstance(chunk_size, int) or chunk_size <= 0:
        raise ValueError("chunk_size must be a positive integer")

    tip_spec = _resolve_tip_spec(
        tip,
        tip_moment_Am2,
        tip_moment_z,
        tip_monopole_Am,
        tip_monopole_q,
        cantilever_q_over_k,
    )
    periods, pbc_imgs = _resolve_pbc(pbc_periods, period_x_m, period_y_m, images)

    extracted = _extract_sources(
        state,
        ms_Apm=ms_Apm,
        moment_mode=moment_mode,
        magnetic_markers=magnetic_markers,
    )

    # Resolve scan points and top-surface heights
    if scan_points_m is not None:
        if scan_xy_m is not None:
            raise ValueError("specify either 'scan_xy_m' or 'scan_points_m', not both")
        pts_arr = np.asarray(scan_points_m, dtype=np.float64)
        if pts_arr.ndim < 2 or pts_arr.shape[-1] != 3 or not np.all(np.isfinite(pts_arr)):
            raise ValueError(f"scan_points_m must be finite with shape (..., 3), got {pts_arr.shape}")
        grid_shape = pts_arr.shape[:-1]
        scan_flat = pts_arr.reshape(-1, 3)
        if top_surface is None or (isinstance(top_surface, str) and top_surface == "auto"):
            if extracted.fem_geometry is not None:
                top_z_flat, _ = _fem_top_surface_at_xy(extracted.fem_geometry, scan_flat[:, :2], periods)
            elif extracted.fdm_geometry is not None:
                top_z_flat, _ = _fdm_top_surface_at_xy(extracted.fdm_geometry, scan_flat[:, :2], periods)
            else:
                top_z_flat = scan_flat[:, 2] - lift
        else:
            top_z_flat = _evaluate_top_surface(top_surface, scan_flat[:, :2], grid_shape, extracted, periods)
            if enforce_above_body and np.any(scan_flat[:, 2] - top_z_flat <= clearance):
                raise MfmCollisionError(
                    "explicit scan_points_m violate clearance above the declared top_surface"
                )
    else:
        if scan_xy_m is not None:
            xy_arr = np.asarray(scan_xy_m, dtype=np.float64)
            if xy_arr.ndim < 2 or xy_arr.shape[-1] != 2 or not np.all(np.isfinite(xy_arr)):
                raise ValueError(f"scan_xy_m must be finite with shape (..., 2), got {xy_arr.shape}")
            grid_shape = xy_arr.shape[:-1]
            xy_flat = xy_arr.reshape(-1, 2)
        elif extracted.fdm_geometry is not None:
            _, ny, nx = extracted.fdm_geometry.shape_zyx
            x0, y0, _ = extracted.fdm_geometry.origin_xyz
            dx, dy, _ = extracted.fdm_geometry.cell_size_xyz
            xs = x0 + (np.arange(nx, dtype=np.float64) + 0.5) * dx
            ys = y0 + (np.arange(ny, dtype=np.float64) + 0.5) * dy
            X, Y = np.meshgrid(xs, ys, indexing="xy")
            grid_shape = (ny, nx)
            xy_flat = np.stack((X, Y), axis=-1).reshape(-1, 2)
        else:
            raise ValueError("scan_xy_m or scan_points_m is required for unstructured FEM/dipole states")

        top_z_flat = _evaluate_top_surface(top_surface, xy_flat, grid_shape, extracted, periods)
        scan_flat = np.column_stack((xy_flat[:, 0], xy_flat[:, 1], top_z_flat + lift))

    # Fail-closed geometric collision validation against the full physical magnetic body
    if extracted.fem_geometry is not None:
        _check_fem_collisions(
            extracted.fem_geometry,
            scan_flat,
            periods,
            enforce_above_body=enforce_above_body,
            min_clearance_m=clearance,
        )
    if extracted.fdm_geometry is not None:
        _check_fdm_collisions(
            extracted.fdm_geometry,
            scan_flat,
            periods,
            enforce_above_body=enforce_above_body,
            min_clearance_m=clearance,
        )
    if extracted.dipole_geometry is not None:
        _check_dipole_extent_collisions(
            extracted.dipole_geometry,
            scan_flat,
            periods,
            pbc_imgs,
            min_clearance_m=clearance,
        )

    # Filter out strictly zero-moment sources (e.g., Ms == 0 paramagnetic cells) AFTER collision validation
    src_pos_all = extracted.positions_m
    src_mom_all = extracted.moments_Am2
    total_sources = int(src_pos_all.shape[0])
    active_src_mask = np.any(src_mom_all != 0.0, axis=1)
    src_pos = src_pos_all[active_src_mask]
    src_mom = src_mom_all[active_src_mask]
    active_sources = int(src_pos.shape[0])

    n_scan = scan_flat.shape[0]
    Hz = np.zeros((n_scan,), dtype=np.float64)
    dHz_dz = np.zeros((n_scan,), dtype=np.float64)
    d2Hz_dz2 = np.zeros((n_scan,), dtype=np.float64)

    mx_tip, my_tip, mz_tip = tip_spec.tip_moment_vector_Am2
    need_xy_second_deriv = (mx_tip != 0.0) or (my_tip != 0.0)
    d2Hx_dz2 = np.zeros((n_scan,), dtype=np.float64) if need_xy_second_deriv else None
    d2Hy_dz2 = np.zeros((n_scan,), dtype=np.float64) if need_xy_second_deriv else None

    min_r2_allowed = clearance * clearance
    nx_list = range(-pbc_imgs[0], pbc_imgs[0] + 1) if periods[0] is not None else (0,)
    ny_list = range(-pbc_imgs[1], pbc_imgs[1] + 1) if periods[1] is not None else (0,)

    # Check raw point-source collision even when sources are active or inactive
    if active_sources > 0 and n_scan > 0:
        max_pairs = 500_000
        scan_step = max(1, min(chunk_size, n_scan))
        src_step = max(1, min(active_sources, max_pairs // scan_step))

        for ix in nx_list:
            shift_x = ix * (periods[0] or 0.0)
            for iy in ny_list:
                shift_y = iy * (periods[1] or 0.0)
                shift = np.array([shift_x, shift_y, 0.0], dtype=np.float64)

                for s0 in range(0, n_scan, scan_step):
                    s1 = min(n_scan, s0 + scan_step)
                    pts_c = scan_flat[s0:s1]

                    for j0 in range(0, active_sources, src_step):
                        j1 = min(active_sources, j0 + src_step)
                        pos_c = src_pos[j0:j1] + shift[None, :]
                        mom_c = src_mom[j0:j1]

                        R = pts_c[:, None, :] - pos_c[None, :, :]
                        Rx = R[..., 0]
                        Ry = R[..., 1]
                        Rz = R[..., 2]
                        r2 = Rx * Rx + Ry * Ry + Rz * Rz

                        if float(np.min(r2)) <= min_r2_allowed:
                            raise MfmCollisionError(
                                f"MFM scan point collides with dipolar source (distance <= {clearance:.3e} m)"
                            )

                        inv_r = 1.0 / np.sqrt(r2)
                        inv_r2 = inv_r * inv_r
                        inv_r3 = inv_r2 * inv_r
                        inv_r5 = inv_r3 * inv_r2
                        inv_r7 = inv_r5 * inv_r2
                        inv_r9 = inv_r7 * inv_r2

                        mx = mom_c[:, 0][None, :]
                        my = mom_c[:, 1][None, :]
                        mz = mom_c[:, 2][None, :]
                        alpha = mx * Rx + my * Ry + mz * Rz
                        Rz2 = Rz * Rz

                        Hz[s0:s1] += _INV_4PI * np.sum(
                            3.0 * alpha * Rz * inv_r5 - mz * inv_r3,
                            axis=1,
                        )
                        dHz_dz[s0:s1] += _INV_4PI * np.sum(
                            3.0 * (2.0 * mz * Rz + alpha) * inv_r5 - 15.0 * alpha * Rz2 * inv_r7,
                            axis=1,
                        )
                        d2Hz_dz2[s0:s1] += _INV_4PI * np.sum(
                            9.0 * mz * inv_r5
                            - 15.0 * (3.0 * mz * Rz2 + 3.0 * alpha * Rz) * inv_r7
                            + 105.0 * alpha * Rz2 * Rz * inv_r9,
                            axis=1,
                        )

                        if need_xy_second_deriv and d2Hx_dz2 is not None and d2Hy_dz2 is not None:
                            d2Hx_dz2[s0:s1] += _INV_4PI * np.sum(
                                3.0 * mx * inv_r5
                                - 15.0 * (2.0 * mz * Rx * Rz + mx * Rz2 + alpha * Rx) * inv_r7
                                + 105.0 * alpha * Rx * Rz2 * inv_r9,
                                axis=1,
                            )
                            d2Hy_dz2[s0:s1] += _INV_4PI * np.sum(
                                3.0 * my * inv_r5
                                - 15.0 * (2.0 * mz * Ry * Rz + my * Rz2 + alpha * Ry) * inv_r7
                                + 105.0 * alpha * Ry * Rz2 * inv_r9,
                                axis=1,
                            )

    if need_xy_second_deriv and d2Hx_dz2 is not None and d2Hy_dz2 is not None:
        dFz_dz = MU0 * (
            tip_spec.tip_monopole_Am * dHz_dz
            + mx_tip * d2Hx_dz2
            + my_tip * d2Hy_dz2
            + mz_tip * d2Hz_dz2
        )
    else:
        dFz_dz = MU0 * (tip_spec.tip_monopole_Am * dHz_dz + mz_tip * d2Hz_dz2)

    phase_rad = -tip_spec.cantilever_q_over_k * dFz_dz
    phase_deg = np.rad2deg(phase_rad)

    # Optional cross-check against FEM airbox H_demag and/or demag_phi
    airbox_check: MfmAirboxCrossCheck | None = None
    if airbox_h_demag_Apm is not None or airbox_demag_phi_A is not None:
        resolved_mesh = airbox_mesh
        if resolved_mesh is None:
            if isinstance(state, FEMMagnetizationState):
                resolved_mesh = state.mesh
            elif isinstance(state, Mapping):
                resolved_mesh = state.get("mesh", state if "nodes" in state else None)
        if resolved_mesh is None:
            raise MfmAnalysisError(
                "airbox cross-check requires an FEM mesh via 'state' or 'airbox_mesh'"
            )
        raw_check = _evaluate_airbox_crosscheck(
            mesh_obj=resolved_mesh,
            scan_pts=scan_flat,
            dipole_Hz=Hz,
            pbc_periods=periods,
            airbox_h_demag_Apm=airbox_h_demag_Apm,
            airbox_demag_phi_A=airbox_demag_phi_A,
            magnetic_markers=magnetic_markers,
        )
        airbox_check = MfmAirboxCrossCheck(
            sampled_count=raw_check.sampled_count,
            total_scan_points=raw_check.total_scan_points,
            airbox_Hz_Apm=raw_check.airbox_Hz_Apm.reshape(grid_shape),
            max_abs_diff_Apm=raw_check.max_abs_diff_Apm,
            rms_diff_Apm=raw_check.rms_diff_Apm,
            rel_l2_diff=raw_check.rel_l2_diff,
            phi_grad_Hz_Apm=(
                None
                if raw_check.phi_grad_Hz_Apm is None
                else raw_check.phi_grad_Hz_Apm.reshape(grid_shape)
            ),
            phi_rel_l2_diff=raw_check.phi_rel_l2_diff,
        )

    return MfmScanResult(
        scan_points_m=scan_flat.reshape(*grid_shape, 3),
        Hz_Apm=Hz.reshape(grid_shape),
        dHz_dz=dHz_dz.reshape(grid_shape),
        d2Hz_dz2=d2Hz_dz2.reshape(grid_shape),
        dFz_dz=dFz_dz.reshape(grid_shape),
        phase_rad=phase_rad.reshape(grid_shape),
        phase_deg=phase_deg.reshape(grid_shape),
        lift_m=lift,
        top_surface_z_m=top_z_flat.reshape(grid_shape),
        tip_spec=tip_spec,
        pbc_periods_m=periods,
        pbc_images=pbc_imgs,
        source_kind=extracted.source_kind,
        source_count=total_sources,
        active_source_count=active_sources,
        airbox_cross_check=airbox_check,
    )


__all__ = [
    "DEFAULT_MFM_LIFT_M",
    "DEFAULT_MIN_CLEARANCE_M",
    "MU0",
    "MfmAirboxCrossCheck",
    "MfmAnalysisError",
    "MfmCollisionError",
    "MfmScanResult",
    "MfmTipSpec",
    "compute_mfm_lift_scan",
    "evaluate_dipolar_tip_field",
]
