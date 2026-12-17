"""FullMagValid v4 Worker-Side 3D Spatial Field Comparator (`OVF 2.0 <-> Zarr`).

Implements Spec §5.5 spatial reduction on the solver worker so multi-megabyte raw
Zarr / OVF 3D fields are compared locally in `TESTLAB_SCRATCH_DIR` and reduced to
`< 500 KiB` artifacts (`field3d_comparison.json` + `field3d_slice_{xy,xz,yz}.png`).

Pre-flight Ruling P2-R3: Uses optional `numpy` / `scipy.ndimage.distance_transform_edt`
acceleration when available inside solver containers, with a 100% exact pure-stdlib
fallback (`struct`, `zlib`, `math`, `json`, `csv`, `hashlib`) for stdlib-only hosts.
"""
from __future__ import annotations

import argparse
import csv
import hashlib
import json
import math
import re
import struct
import sys
import zlib
from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

try:
    import numpy as _np  # type: ignore[import-not-found]
except ImportError:  # pragma: no cover - stdlib-only host fallback
    _np = None

try:
    from scipy.ndimage import distance_transform_edt as _scipy_edt  # type: ignore[import-not-found]
except ImportError:  # pragma: no cover - stdlib-only host fallback
    _scipy_edt = None


BBOX_SPAN_ATOL_M = 1.0e-13
ACTIVE_NORM_EPS = 1.0e-12
MAX_TOTAL_ARTIFACT_BYTES = 500 * 1024
OVF_BIN4_MAGIC = 1234567.0
OVF_BIN8_MAGIC = 123456789012345.0
MAX_OVF_CELLS = 50_000_000

VALID_INVARIANCES = frozenset(
    ("none", "collective_shift", "discrete_group", "zero_mean_gauge", "u1_complex_phase")
)

_OVF_LENGTH_UNITS: dict[str, float] = {
    "m": 1.0,
    "cm": 1.0e-2,
    "mm": 1.0e-3,
    "um": 1.0e-6,
    "\u00b5m": 1.0e-6,
    "\u03bcm": 1.0e-6,
    "nm": 1.0e-9,
    "pm": 1.0e-12,
    "\u00c5": 1.0e-10,
}

# 4-point symmetric Gauss quadrature on tetrahedron (degree 2 exact)
_TET_ALPHA = (5.0 - math.sqrt(5.0)) / 20.0
_TET_BETA = 1.0 - 3.0 * _TET_ALPHA
_TET4_GAUSS_BARY: tuple[tuple[float, float, float, float], ...] = (
    (_TET_BETA, _TET_ALPHA, _TET_ALPHA, _TET_ALPHA),
    (_TET_ALPHA, _TET_BETA, _TET_ALPHA, _TET_ALPHA),
    (_TET_ALPHA, _TET_ALPHA, _TET_BETA, _TET_ALPHA),
    (_TET_ALPHA, _TET_ALPHA, _TET_ALPHA, _TET_BETA),
)

# 6-point Gauss quadrature on triangular prism: 3-pt symmetric triangle x 2-pt Gauss-Legendre [-1, 1]
_INV_SQRT3 = 1.0 / math.sqrt(3.0)
_PRISM6_GAUSS_PTS: tuple[tuple[float, float, float, float], ...] = (
    (2.0 / 3.0, 1.0 / 6.0, 1.0 / 6.0, -_INV_SQRT3),
    (1.0 / 6.0, 2.0 / 3.0, 1.0 / 6.0, -_INV_SQRT3),
    (1.0 / 6.0, 1.0 / 6.0, 2.0 / 3.0, -_INV_SQRT3),
    (2.0 / 3.0, 1.0 / 6.0, 1.0 / 6.0, +_INV_SQRT3),
    (1.0 / 6.0, 2.0 / 3.0, 1.0 / 6.0, +_INV_SQRT3),
    (1.0 / 6.0, 1.0 / 6.0, 2.0 / 3.0, +_INV_SQRT3),
)

# Kuhn 5-tetrahedra decomposition of hex8 [0..7]
_HEX8_SUBTETS: tuple[tuple[int, int, int, int], ...] = (
    (0, 1, 3, 4),
    (1, 2, 3, 6),
    (1, 3, 4, 6),
    (1, 4, 5, 6),
    (3, 4, 6, 7),
)

# 2-tetrahedra decomposition of pyramid5 [0, 1, 2, 3, apex=4]
_PYRAMID5_SUBTETS: tuple[tuple[int, int, int, int], ...] = (
    (0, 1, 2, 4),
    (0, 2, 3, 4),
)

_FEM_ARITIES: dict[str, int] = {
    "tet4": 4,
    "tet10": 10,
    "pyramid5": 5,
    "pyr5": 5,
    "prism6": 6,
    "wedge6": 6,
    "prism15": 15,
    "prism18": 18,
    "hex8": 8,
}


def _finite_float(val: Any) -> float | None:
    if isinstance(val, bool) or val is None:
        return None
    try:
        num = float(val)
    except (TypeError, ValueError):
        return None
    return num if math.isfinite(num) else None


def _finite_vec3(val: Any) -> tuple[float, float, float] | None:
    if not isinstance(val, (list, tuple)) or len(val) != 3:
        return None
    x = _finite_float(val[0])
    y = _finite_float(val[1])
    z = _finite_float(val[2])
    if x is None or y is None or z is None:
        return None
    return (x, y, z)


def _strict_nonneg_int(val: Any) -> int | None:
    if isinstance(val, bool) or not isinstance(val, int) or val < 0:
        return None
    return int(val)


def _read_json_dict(path: Path) -> dict[str, Any] | None:
    try:
        if not path.is_file() or path.is_symlink():
            return None
        parsed = json.loads(path.read_text(encoding="utf-8"))
        return parsed if isinstance(parsed, dict) else None
    except Exception:
        return None


@dataclass(frozen=True)
class RegularGridLayer:
    grid_nodes: tuple[int, int, int]
    cell_size_m: tuple[float, float, float]
    origin_m: tuple[float, float, float]
    values: tuple[tuple[Any, ...], ...]
    active_mask: tuple[bool, ...]
    ms_values: tuple[float, ...] | None = None


@dataclass(frozen=True)
class Field3dDataset:
    """Unified 3D spatial field representation for OVF 2.0, FDM Zarr, and FEM Zarr."""

    kind: str  # "ovf2" | "fdm" | "fdm_multilayer" | "fem"
    quantity: str
    valuedim: int
    is_complex: bool = False
    dmi_active: bool = False
    # Regular-grid representation (OVF 2.0 / single-grid FDM)
    grid_nodes: tuple[int, int, int] | None = None
    cell_size_m: tuple[float, float, float] | None = None
    origin_m: tuple[float, float, float] | None = None
    values: tuple[tuple[Any, ...], ...] = ()
    active_mask: tuple[bool, ...] = ()
    ms_values: tuple[float, ...] | None = None
    # Multilayer FDM blocks
    layers: tuple[RegularGridLayer, ...] = ()
    # Unstructured FEM representation
    nodes_m: tuple[tuple[float, float, float], ...] = ()
    cell_types: tuple[str, ...] = ()
    cell_offsets: tuple[int, ...] = ()
    cell_nodes: tuple[int, ...] = ()
    element_markers: tuple[int, ...] = ()
    element_ms: tuple[float, ...] = ()
    fe_order: int = 1
    topology_fingerprint: str | None = None

    @classmethod
    def from_regular_grid(
        cls,
        *,
        grid_nodes: Sequence[int],
        cell_size_m: Sequence[float],
        origin_m: Sequence[float],
        values: Sequence[Sequence[Any]],
        active_mask: Sequence[bool] | None = None,
        ms_values: Sequence[float] | None = None,
        quantity: str = "m",
        kind: str = "ovf2",
        is_complex: bool = False,
        dmi_active: bool = False,
    ) -> Field3dDataset:
        if len(grid_nodes) != 3 or any(int(n) <= 0 for n in grid_nodes):
            raise ValueError(f"Invalid grid_nodes: {grid_nodes!r}")
        nx, ny, nz = int(grid_nodes[0]), int(grid_nodes[1]), int(grid_nodes[2])
        dx, dy, dz = float(cell_size_m[0]), float(cell_size_m[1]), float(cell_size_m[2])
        if not (
            math.isfinite(dx)
            and math.isfinite(dy)
            and math.isfinite(dz)
            and dx > 0.0
            and dy > 0.0
            and dz > 0.0
        ):
            raise ValueError(f"Invalid cell_size_m: {cell_size_m!r}")
        ox, oy, oz = float(origin_m[0]), float(origin_m[1]), float(origin_m[2])
        if not (math.isfinite(ox) and math.isfinite(oy) and math.isfinite(oz)):
            raise ValueError(f"Invalid origin_m: {origin_m!r}")

        total = nx * ny * nz
        if len(values) != total:
            raise ValueError(f"Expected {total} grid values, got {len(values)}")
        if total == 0:
            raise ValueError("Empty grid")

        first = values[0]
        vdim = len(first)
        if vdim <= 0:
            raise ValueError("valuedim must be >= 1")

        clean_vals: list[tuple[Any, ...]] = []
        if is_complex:
            for row in values:
                if len(row) != vdim:
                    raise ValueError("Inconsistent component count in complex grid values")
                crow = tuple(complex(c) for c in row)
                if any(not (math.isfinite(c.real) and math.isfinite(c.imag)) for c in crow):
                    raise ValueError("Non-finite complex field value")
                clean_vals.append(crow)
        else:
            for row in values:
                if len(row) != vdim:
                    raise ValueError("Inconsistent component count in grid values")
                frow = tuple(float(c) for c in row)
                if any(not math.isfinite(c) for c in frow):
                    raise ValueError("Non-finite float field value")
                clean_vals.append(frow)

        if active_mask is not None:
            if len(active_mask) != total:
                raise ValueError(f"active_mask length {len(active_mask)} != {total}")
            mask_tuple = tuple(bool(a) for a in active_mask)
        elif not is_complex and vdim == 3 and quantity.strip().lower() in ("m", "magnetization"):
            mask_tuple = tuple(
                math.sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2]) > ACTIVE_NORM_EPS
                for v in clean_vals
            )
        else:
            mask_tuple = (True,) * total

        ms_tuple: tuple[float, ...] | None = None
        if ms_values is not None:
            if len(ms_values) != total:
                raise ValueError(f"ms_values length {len(ms_values)} != {total}")
            ms_tuple = tuple(float(m) for m in ms_values)
            mask_tuple = tuple(a and (m > 0.0) for a, m in zip(mask_tuple, ms_tuple))

        return cls(
            kind=kind,
            quantity=quantity,
            valuedim=vdim,
            is_complex=is_complex,
            dmi_active=dmi_active,
            grid_nodes=(nx, ny, nz),
            cell_size_m=(dx, dy, dz),
            origin_m=(ox, oy, oz),
            values=tuple(clean_vals),
            active_mask=mask_tuple,
            ms_values=ms_tuple,
        )

    @classmethod
    def from_fem_mesh(
        cls,
        *,
        nodes_m: Sequence[Sequence[float]],
        cell_types: Sequence[str],
        cell_offsets: Sequence[int],
        cell_nodes: Sequence[int],
        values: Sequence[Sequence[Any]],
        element_markers: Sequence[int] | None = None,
        element_ms: Sequence[float] | None = None,
        fe_order: int = 1,
        quantity: str = "m",
        is_complex: bool = False,
        dmi_active: bool = False,
        topology_fingerprint: str | None = None,
    ) -> Field3dDataset:
        if not nodes_m:
            raise ValueError("FEM mesh has no nodes")
        clean_nodes: list[tuple[float, float, float]] = []
        for nd in nodes_m:
            vec = _finite_vec3(nd)
            if vec is None:
                raise ValueError(f"Non-finite FEM node coordinate: {nd!r}")
            clean_nodes.append(vec)
        n_nodes = len(clean_nodes)

        n_elems = len(cell_types)
        if n_elems <= 0 or len(cell_offsets) != n_elems + 1:
            raise ValueError("Invalid FEM CSR cell_types / cell_offsets")
        clean_offsets = [int(o) for o in cell_offsets]
        if clean_offsets[0] != 0 or clean_offsets[-1] != len(cell_nodes):
            raise ValueError("FEM cell_offsets boundaries disagree with cell_nodes")

        clean_types: list[str] = []
        for idx, ct in enumerate(cell_types):
            ct_norm = str(ct).strip().lower()
            if ct_norm not in _FEM_ARITIES:
                raise ValueError(f"Unsupported FEM cell type {ct!r}")
            arity = clean_offsets[idx + 1] - clean_offsets[idx]
            if arity != _FEM_ARITIES[ct_norm]:
                raise ValueError(
                    f"FEM cell {idx} ({ct_norm}) has {arity} vertices, expected {_FEM_ARITIES[ct_norm]}"
                )
            clean_types.append(ct_norm)

        clean_conn = [int(v) for v in cell_nodes]
        if any(v < 0 or v >= n_nodes for v in clean_conn):
            raise ValueError("FEM cell connectivity index out of bounds")

        markers = (
            tuple(int(m) for m in element_markers)
            if element_markers is not None
            else (1,) * n_elems
        )
        if len(markers) != n_elems:
            raise ValueError(f"element_markers length {len(markers)} != {n_elems}")

        if element_ms is not None:
            if len(element_ms) != n_elems:
                raise ValueError(f"element_ms length {len(element_ms)} != {n_elems}")
            ms_tup = tuple(float(m) for m in element_ms)
        else:
            ms_tup = tuple(1.0 if mk > 0 else 0.0 for mk in markers)

        if len(values) not in (n_nodes, n_elems):
            raise ValueError(
                f"FEM field value count {len(values)} matches neither n_nodes={n_nodes} nor n_elems={n_elems}"
            )
        vdim = len(values[0])
        if vdim <= 0:
            raise ValueError("FEM field valuedim must be >= 1")
        clean_vals: list[tuple[Any, ...]] = []
        if is_complex:
            for row in values:
                if len(row) != vdim:
                    raise ValueError("Inconsistent component count in complex FEM field")
                crow = tuple(complex(c) for c in row)
                if any(not (math.isfinite(c.real) and math.isfinite(c.imag)) for c in crow):
                    raise ValueError("Non-finite complex value in FEM field")
                clean_vals.append(crow)
        else:
            for row in values:
                if len(row) != vdim:
                    raise ValueError("Inconsistent component count in FEM field")
                frow = tuple(float(c) for c in row)
                if any(not math.isfinite(c) for c in frow):
                    raise ValueError("Non-finite float value in FEM field")
                clean_vals.append(frow)

        return cls(
            kind="fem",
            quantity=quantity,
            valuedim=vdim,
            is_complex=is_complex,
            dmi_active=dmi_active,
            values=tuple(clean_vals),
            nodes_m=tuple(clean_nodes),
            cell_types=tuple(clean_types),
            cell_offsets=tuple(clean_offsets),
            cell_nodes=tuple(clean_conn),
            element_markers=markers,
            element_ms=ms_tup,
            fe_order=int(fe_order),
            topology_fingerprint=topology_fingerprint,
        )

    def is_regular_grid(self) -> bool:
        return self.kind in ("ovf2", "fdm") and self.grid_nodes is not None

    def magnetic_bounds(self) -> tuple[tuple[float, float, float], tuple[float, float, float]]:
        """Compute exact bounding box ((xmin, ymin, zmin), (xmax, ymax, zmax)) of active magnetic support."""
        if self.is_regular_grid():
            assert self.grid_nodes is not None and self.cell_size_m is not None and self.origin_m is not None
            nx, ny, nz = self.grid_nodes
            dx, dy, dz = self.cell_size_m
            ox, oy, oz = self.origin_m
            ix_min, iy_min, iz_min = nx, ny, nz
            ix_max, iy_max, iz_max = -1, -1, -1
            idx = 0
            for iz in range(nz):
                for iy in range(ny):
                    for ix in range(nx):
                        if self.active_mask[idx]:
                            if ix < ix_min:
                                ix_min = ix
                            if ix > ix_max:
                                ix_max = ix
                            if iy < iy_min:
                                iy_min = iy
                            if iy > iy_max:
                                iy_max = iy
                            if iz < iz_min:
                                iz_min = iz
                            if iz > iz_max:
                                iz_max = iz
                        idx += 1
            if ix_max < 0:
                raise ValueError("Regular grid dataset has zero active magnetic cells")
            return (
                (ox + ix_min * dx, oy + iy_min * dy, oz + iz_min * dz),
                (ox + (ix_max + 1) * dx, oy + (iy_max + 1) * dy, oz + (iz_max + 1) * dz),
            )

        if self.kind == "fdm_multilayer" and self.layers:
            mins = [math.inf, math.inf, math.inf]
            maxs = [-math.inf, -math.inf, -math.inf]
            found = False
            for layer in self.layers:
                nx, ny, nz = layer.grid_nodes
                dx, dy, dz = layer.cell_size_m
                ox, oy, oz = layer.origin_m
                idx = 0
                for iz in range(nz):
                    for iy in range(ny):
                        for ix in range(nx):
                            if layer.active_mask[idx]:
                                found = True
                                mins[0] = min(mins[0], ox + ix * dx)
                                maxs[0] = max(maxs[0], ox + (ix + 1) * dx)
                                mins[1] = min(mins[1], oy + iy * dy)
                                maxs[1] = max(maxs[1], oy + (iy + 1) * dy)
                                mins[2] = min(mins[2], oz + iz * dz)
                                maxs[2] = max(maxs[2], oz + (iz + 1) * dz)
                            idx += 1
            if not found:
                raise ValueError("Multilayer FDM dataset has zero active magnetic cells")
            return ((mins[0], mins[1], mins[2]), (maxs[0], maxs[1], maxs[2]))

        if self.kind == "fem":
            xmin = ymin = zmin = math.inf
            xmax = ymax = zmax = -math.inf
            found = False
            n_elems = len(self.cell_types)
            for e_idx in range(n_elems):
                if self.element_markers[e_idx] <= 0 or self.element_ms[e_idx] <= 0.0:
                    continue
                s = self.cell_offsets[e_idx]
                e = self.cell_offsets[e_idx + 1]
                for v_idx in self.cell_nodes[s:e]:
                    px, py, pz = self.nodes_m[v_idx]
                    found = True
                    if px < xmin:
                        xmin = px
                    if px > xmax:
                        xmax = px
                    if py < ymin:
                        ymin = py
                    if py > ymax:
                        ymax = py
                    if pz < zmin:
                        zmin = pz
                    if pz > zmax:
                        zmax = pz
            if not found:
                raise ValueError("FEM dataset has zero active magnetic elements after Airbox excision")
            return ((xmin, ymin, zmin), (xmax, ymax, zmax))

        raise ValueError(f"Unsupported dataset kind {self.kind!r}")

    def max_unit_norm_defect(self) -> float:
        """Compute max | ||m||_2 - 1 | across active magnetic DOFs (excising Airbox / inactive cells)."""
        if self.is_complex or self.valuedim != 3 or self.quantity.strip().lower() not in ("m", "magnetization"):
            return 0.0
        max_defect = 0.0
        if self.is_regular_grid():
            for active, vec in zip(self.active_mask, self.values):
                if not active:
                    continue
                norm = math.sqrt(vec[0] * vec[0] + vec[1] * vec[1] + vec[2] * vec[2])
                err = abs(norm - 1.0)
                if err > max_defect:
                    max_defect = err
            return max_defect

        if self.kind == "fdm_multilayer" and self.layers:
            for layer in self.layers:
                for active, vec in zip(layer.active_mask, layer.values):
                    if not active:
                        continue
                    norm = math.sqrt(vec[0] * vec[0] + vec[1] * vec[1] + vec[2] * vec[2])
                    err = abs(norm - 1.0)
                    if err > max_defect:
                        max_defect = err
            return max_defect

        if self.kind == "fem":
            nodal_mode = len(self.values) == len(self.nodes_m)
            active_indices: set[int] = set()
            for e_idx in range(len(self.cell_types)):
                if self.element_markers[e_idx] <= 0 or self.element_ms[e_idx] <= 0.0:
                    continue
                if nodal_mode:
                    s = self.cell_offsets[e_idx]
                    e = self.cell_offsets[e_idx + 1]
                    active_indices.update(self.cell_nodes[s:e])
                else:
                    active_indices.add(e_idx)
            for idx in active_indices:
                vec = self.values[idx]
                norm = math.sqrt(vec[0] * vec[0] + vec[1] * vec[1] + vec[2] * vec[2])
                err = abs(norm - 1.0)
                if err > max_defect:
                    max_defect = err
            return max_defect

        return 0.0


@dataclass(frozen=True)
class Field3dComparisonResult:
    rel_l2_global: float
    linf_global: float
    rel_l2_interior: float
    linf_interior: float
    rel_l2_boundary: float
    core_shift_nm: float
    skyrmion_charge_q: float
    skyrmion_charge_err: float
    max_unit_norm_defect: float
    volume_overlap_ratio: float
    linf_boundary: float = 0.0
    skyrmion_charge_ref: float = 0.0
    rel_l2_global_moment_weighted: float | None = None
    invariance: str = "none"
    interior_margin_cells: float = 2.0
    quantity: str = "m"
    candidate_kind: str = "unknown"
    reference_kind: str = "unknown"
    affine_center_shift_m: tuple[float, float, float] = (0.0, 0.0, 0.0)
    applied_shift_m: tuple[float, float, float] = (0.0, 0.0, 0.0)
    discrete_group_op: str | None = None
    phase_angle_rad: float = 0.0
    gauge_offset: float = 0.0
    gauge_shifts: tuple[Any, ...] = ()

    def to_dict(self) -> dict[str, Any]:
        doc: dict[str, Any] = {
            "quantity": self.quantity,
            "invariance": self.invariance,
            "interior_margin_cells": self.interior_margin_cells,
            "rel_l2_global": self.rel_l2_global,
            "linf_global": self.linf_global,
            "rel_l2_interior": self.rel_l2_interior,
            "linf_interior": self.linf_interior,
            "rel_l2_boundary": self.rel_l2_boundary,
            "linf_boundary": self.linf_boundary,
            "core_shift_nm": self.core_shift_nm,
            "skyrmion_charge_q": self.skyrmion_charge_q,
            "skyrmion_charge_ref": self.skyrmion_charge_ref,
            "skyrmion_charge_err": self.skyrmion_charge_err,
            "max_unit_norm_defect": self.max_unit_norm_defect,
            "volume_overlap_ratio": self.volume_overlap_ratio,
            "candidate_kind": self.candidate_kind,
            "reference_kind": self.reference_kind,
            "affine_center_shift_m": list(self.affine_center_shift_m),
            "applied_shift_m": list(self.applied_shift_m),
        }
        if self.rel_l2_global_moment_weighted is not None:
            doc["rel_l2_global_moment_weighted"] = self.rel_l2_global_moment_weighted
        if self.discrete_group_op is not None:
            doc["discrete_group_op"] = self.discrete_group_op
        if self.invariance == "u1_complex_phase":
            doc["phase_angle_rad"] = self.phase_angle_rad
        if self.invariance == "zero_mean_gauge":
            doc["gauge_offset"] = self.gauge_offset
            if self.gauge_shifts:
                doc["gauge_shifts"] = [
                    [float(v.real), float(v.imag)] if isinstance(v, complex) else float(v)
                    for v in self.gauge_shifts
                ]
        return doc


# ============================================================================
# Exact 3D Separable Felzenszwalb-Huttenlocher Squared Euclidean Distance Transform
# ============================================================================


def _edt_1d_squared(f: Sequence[float], step_sq: float, inf_threshold: float = 1.0e290) -> list[float]:
    """Exact 1D lower envelope g[q] = min_p (f[p] + step_sq * (q - p)^2) in O(n) time."""
    n = len(f)
    if n == 0:
        return []
    sites = [p for p in range(n) if f[p] < inf_threshold]
    if not sites:
        return [math.inf] * n
    if len(sites) == 1:
        p0 = sites[0]
        fp0 = f[p0]
        return [fp0 + step_sq * ((q - p0) ** 2) for q in range(n)]

    v: list[int] = [sites[0]]
    z: list[float] = [-math.inf, math.inf]
    two_w = 2.0 * step_sq

    for p in sites[1:]:
        fp = f[p]
        while True:
            pa = v[-1]
            s = (fp - f[pa]) / (two_w * (p - pa)) + 0.5 * (pa + p)
            if s <= z[-2]:
                v.pop()
                z.pop()
                if not v:
                    break
            else:
                break
        v.append(p)
        if len(v) == 1:
            z = [-math.inf, math.inf]
        else:
            z[-1] = s
            z.append(math.inf)

    out = [0.0] * n
    k = 0
    last_k = len(v) - 1
    for q in range(n):
        while k < last_k and z[k + 1] < q:
            k += 1
        pk = v[k]
        dq = q - pk
        out[q] = f[pk] + step_sq * (dq * dq)
    return out


def euclidean_distance_transform_3d(
    mask: Sequence[bool],
    *,
    grid_nodes: tuple[int, int, int],
    sampling: tuple[float, float, float] = (1.0, 1.0, 1.0),
    force_pure_python: bool = False,
) -> list[float]:
    """Compute exact 3D anisotropic Euclidean distance from True cells to nearest False cell.

    Flat index ordering is `(iz * ny + iy) * nx + ix` (x fastest, y middle, z slowest).
    """
    nx, ny, nz = int(grid_nodes[0]), int(grid_nodes[1]), int(grid_nodes[2])
    sx, sy, sz = float(sampling[0]), float(sampling[1]), float(sampling[2])
    total = nx * ny * nz
    if len(mask) != total:
        raise ValueError(f"EDT mask length {len(mask)} != {total}")
    if sx <= 0.0 or sy <= 0.0 or sz <= 0.0:
        raise ValueError(f"EDT sampling must be positive: {sampling!r}")

    if all(mask):
        return [math.inf] * total
    if not any(mask):
        return [0.0] * total

    if _np is not None and _scipy_edt is not None and not force_pure_python:
        arr = _np.asarray(mask, dtype=bool).reshape((nz, ny, nx))
        dist = _scipy_edt(arr, sampling=(sz, sy, sx))
        return [float(x) for x in dist.ravel()]

    inf_val = 1.0e300
    d2 = [inf_val if b else 0.0 for b in mask]
    wx = sx * sx
    wy = sy * sy
    wz = sz * sz

    # Pass 1: along x (stride 1)
    if nx > 1:
        for iz in range(nz):
            z_base = iz * ny * nx
            for iy in range(ny):
                row_start = z_base + iy * nx
                d2[row_start : row_start + nx] = _edt_1d_squared(
                    d2[row_start : row_start + nx], wx
                )

    # Pass 2: along y (stride nx)
    if ny > 1:
        for iz in range(nz):
            z_base = iz * ny * nx
            for ix in range(nx):
                col = [d2[z_base + iy * nx + ix] for iy in range(ny)]
                res_col = _edt_1d_squared(col, wy)
                for iy in range(ny):
                    d2[z_base + iy * nx + ix] = res_col[iy]

    # Pass 3: along z (stride ny * nx)
    if nz > 1:
        xy_stride = ny * nx
        for iy in range(ny):
            y_off = iy * nx
            for ix in range(nx):
                base = y_off + ix
                pillar = [d2[iz * xy_stride + base] for iz in range(nz)]
                res_pil = _edt_1d_squared(pillar, wz)
                for iz in range(nz):
                    d2[iz * xy_stride + base] = res_pil[iz]

    return [math.sqrt(v) if v < 1.0e290 else math.inf for v in d2]


def _compute_grid_boundary_distances_and_hovf(
    active_mask: Sequence[bool],
    grid_nodes: tuple[int, int, int],
    cell_size_m: tuple[float, float, float],
    interior_margin_cells: float,
) -> tuple[list[float], float]:
    """Compute distance to magnetic boundary partial-Omega_mag on a regular grid.

    Pads resolved axes (`nodes[a] > 2 * interior_margin_cells`) with a 1-voxel False ring
    so outer box/rim boundaries are detected without collapsing thin-film z-layers.
    """
    nx, ny, nz = grid_nodes
    dx, dy, dz = cell_size_m
    margin = max(0.0, float(interior_margin_cells))
    pad_x = 1 if nx > 2.0 * margin else 0
    pad_y = 1 if ny > 2.0 * margin else 0
    pad_z = 1 if nz > 2.0 * margin else 0

    resolved_steps = [
        step
        for n_ax, pad_ax, step in ((nx, pad_x, dx), (ny, pad_y, dy), (nz, pad_z, dz))
        if pad_ax > 0 and n_ax > 1
    ]
    if not resolved_steps:
        non_singleton = [
            step for n_ax, step in ((nx, dx), (ny, dy), (nz, dz)) if n_ax > 1
        ]
        h_ovf = max(non_singleton) if non_singleton else min(dx, dy, dz)
    else:
        h_ovf = max(resolved_steps)

    px = nx + 2 * pad_x
    py = ny + 2 * pad_y
    pz = nz + 2 * pad_z
    padded = [False] * (px * py * pz)

    for iz in range(nz):
        for iy in range(ny):
            src_base = (iz * ny + iy) * nx
            dst_base = ((iz + pad_z) * py + (iy + pad_y)) * px + pad_x
            padded[dst_base : dst_base + nx] = active_mask[src_base : src_base + nx]

    padded_dist = euclidean_distance_transform_3d(
        padded,
        grid_nodes=(px, py, pz),
        sampling=(dx, dy, dz),
    )

    out = [0.0] * (nx * ny * nz)
    for iz in range(nz):
        for iy in range(ny):
            src_base = ((iz + pad_z) * py + (iy + pad_y)) * px + pad_x
            dst_base = (iz * ny + iy) * nx
            out[dst_base : dst_base + nx] = padded_dist[src_base : src_base + nx]
    return out, h_ovf


# ============================================================================
# OVF 2.0 & Zarr v2 Readers + FEM MeshIR Cross-Verification
# ============================================================================


def _find_bytes_line(buf: bytes, needle: str, start: int = 0) -> tuple[int, int, str] | None:
    target = needle.lower()
    cursor = start
    n = len(buf)
    while cursor < n:
        nl = buf.find(b"\n", cursor)
        if nl == -1:
            nl = n
        raw_end = nl - 1 if (nl > cursor and buf[nl - 1] == 0x0D) else nl
        text = buf[cursor:raw_end].decode("latin1").strip()
        if text.lower().startswith(target):
            return cursor, (nl + 1 if nl < n else nl), text
        cursor = nl + 1
    return None


def load_ovf2_dataset(path: str | Path, *, quantity: str = "m") -> Field3dDataset:
    """Parse an OOMMF OVF 2.0 file (`Binary 4`, `Binary 8`, or `Text`) with world bounds."""
    ovf_path = Path(path)
    if not ovf_path.is_file():
        raise FileNotFoundError(f"OVF 2.0 file not found: {ovf_path}")
    buf = ovf_path.read_bytes()
    if len(buf) < 32:
        raise ValueError("OVF 2.0 buffer is empty or truncated")

    begin_data = _find_bytes_line(buf, "# Begin: Data")
    if begin_data is None:
        raise ValueError("Invalid OVF 2.0 file: missing '# Begin: Data' marker")
    line_start, data_offset, begin_text = begin_data

    header_lines = buf[:line_start].decode("utf-8", errors="replace").splitlines()
    first_nonempty = next((ln.strip() for ln in header_lines if ln.strip()), "")
    if not re.match(r"^#\s*OOMMF\s+OVF\s+2\.0\b", first_nonempty, flags=re.IGNORECASE):
        raise ValueError(f"Unsupported OVF header: {first_nonempty[:60]!r}")

    meta: dict[str, str] = {}
    for ln in header_lines:
        m = re.match(r"^#\s*([A-Za-z0-9_ ]+?)\s*:\s*(.*)$", ln)
        if not m:
            continue
        meta[m.group(1).strip().lower()] = m.group(2).split("##", 1)[0].strip()

    if meta.get("meshtype", "").lower() != "rectangular":
        raise ValueError("OVF 2.0 requires meshtype: rectangular")

    def parse_pos_int(key: str) -> int:
        raw = meta.get(key)
        if raw is None:
            raise ValueError(f"Missing OVF 2.0 header field '{key}'")
        try:
            val = int(raw)
        except ValueError as exc:
            raise ValueError(f"Invalid OVF 2.0 integer '{key}': {raw!r}") from exc
        if val <= 0:
            raise ValueError(f"Non-positive OVF 2.0 field '{key}': {val}")
        return val

    def parse_pos_float(key: str) -> float:
        raw = meta.get(key)
        if raw is None:
            raise ValueError(f"Missing OVF 2.0 header field '{key}'")
        try:
            val = float(raw)
        except ValueError as exc:
            raise ValueError(f"Invalid OVF 2.0 float '{key}': {raw!r}") from exc
        if not math.isfinite(val) or val <= 0.0:
            raise ValueError(f"Invalid OVF 2.0 positive float '{key}': {raw!r}")
        return val

    valuedim = parse_pos_int("valuedim")
    if valuedim not in (1, 2, 3, 6):
        raise ValueError(f"Unsupported OVF 2.0 valuedim={valuedim}")

    nx = parse_pos_int("xnodes")
    ny = parse_pos_int("ynodes")
    nz = parse_pos_int("znodes")
    total_cells = nx * ny * nz
    if total_cells <= 0 or total_cells > MAX_OVF_CELLS:
        raise ValueError(f"Invalid OVF 2.0 cell count {total_cells}")

    meshunit = meta.get("meshunit", "m")
    scale = _OVF_LENGTH_UNITS.get(meshunit)
    if scale is None:
        raise ValueError(f"Unknown OVF 2.0 meshunit: {meshunit!r}")

    dx = parse_pos_float("xstepsize") * scale
    dy = parse_pos_float("ystepsize") * scale
    dz = parse_pos_float("zstepsize") * scale

    def parse_opt_scaled(key: str) -> float | None:
        if key not in meta:
            return None
        raw = meta[key]
        if not raw:
            raise ValueError(f"Empty OVF 2.0 header field '{key}'")
        try:
            num = float(raw)
        except ValueError as exc:
            raise ValueError(f"Invalid OVF 2.0 float '{key}': {raw!r}") from exc
        scaled = num * scale
        if not math.isfinite(num) or not math.isfinite(scaled):
            raise ValueError(f"Non-finite OVF 2.0 header field '{key}': {raw!r}")
        return 0.0 if scaled == 0.0 else scaled

    def resolve_axis(axis: str, nodes: int, step_m: float) -> float:
        raw_min = parse_opt_scaled(f"{axis}min")
        raw_max = parse_opt_scaled(f"{axis}max")
        raw_base = parse_opt_scaled(f"{axis}base")
        span = nodes * step_m
        if raw_min is not None and raw_max is not None:
            amin, amax = raw_min, raw_max
        elif raw_min is not None:
            amin, amax = raw_min, raw_min + span
        elif raw_max is not None:
            amax, amin = raw_max, raw_max - span
        elif raw_base is not None:
            amin = raw_base - 0.5 * step_m
            amax = amin + span
        else:
            amin, amax = 0.0, span

        if not (math.isfinite(amin) and math.isfinite(amax) and amax > amin):
            raise ValueError(f"Invalid OVF 2.0 world bounds on {axis}-axis: [{amin}, {amax}]")
        if abs((amax - amin) - span) > 1.0e-3 * span:
            raise ValueError(
                f"Inconsistent OVF 2.0 {axis}-axis span: {amax - amin} vs {span}"
            )
        derived_base = amin + 0.5 * step_m
        base = raw_base if raw_base is not None else derived_base
        if not math.isfinite(base) or abs(base - derived_base) > 1.0e-3 * step_m:
            raise ValueError(
                f"Inconsistent OVF 2.0 {axis}base: got {base}, expected {derived_base}"
            )
        return 0.0 if amin == 0.0 else amin

    xmin = resolve_axis("x", nx, dx)
    ymin = resolve_axis("y", ny, dy)
    zmin = resolve_axis("z", nz, dz)

    fmt_m = re.match(
        r"^#\s*Begin:\s*Data\s+(Binary\s+4|Binary\s+8|Text)\s*$",
        begin_text,
        flags=re.IGNORECASE,
    )
    if not fmt_m:
        raise ValueError(f"Unsupported OVF 2.0 data format marker: {begin_text!r}")
    fmt_key = re.sub(r"\s+", " ", fmt_m.group(1)).lower()

    n_scalars = total_cells * valuedim
    if fmt_key in ("binary 4", "binary 8"):
        stride = 4 if fmt_key == "binary 4" else 8
        expected_bytes = stride * (1 + n_scalars)
        if len(buf) - data_offset < expected_bytes:
            raise ValueError(
                f"OVF 2.0 {fmt_key} payload truncated: expected {expected_bytes} bytes, got {len(buf) - data_offset}"
            )
        if fmt_key == "binary 4":
            le_magic = struct.unpack_from("<f", buf, data_offset)[0]
            be_magic = struct.unpack_from(">f", buf, data_offset)[0]
            if abs(le_magic - OVF_BIN4_MAGIC) <= 1.0e-2:
                endian = "<"
            elif abs(be_magic - OVF_BIN4_MAGIC) <= 1.0e-2:
                endian = ">"
            else:
                raise ValueError(f"OVF 2.0 Binary 4 magic mismatch (LE={le_magic}, BE={be_magic})")
            code = f"{endian}{valuedim}f"
            payload = memoryview(buf)[data_offset + 4 : data_offset + expected_bytes]
        else:
            le_magic = struct.unpack_from("<d", buf, data_offset)[0]
            be_magic = struct.unpack_from(">d", buf, data_offset)[0]
            if abs(le_magic - OVF_BIN8_MAGIC) <= 1.0:
                endian = "<"
            elif abs(be_magic - OVF_BIN8_MAGIC) <= 1.0:
                endian = ">"
            else:
                raise ValueError(f"OVF 2.0 Binary 8 magic mismatch (LE={le_magic}, BE={be_magic})")
            code = f"{endian}{valuedim}d"
            payload = memoryview(buf)[data_offset + 8 : data_offset + expected_bytes]

        rows = [tuple(float(c) for c in tup) for tup in struct.iter_unpack(code, payload)]
    else:
        end_data = _find_bytes_line(buf, "# End: Data", data_offset)
        slice_end = end_data[0] if end_data is not None else len(buf)
        tokens = buf[data_offset:slice_end].decode("utf-8", errors="replace").split()
        if len(tokens) < n_scalars:
            raise ValueError(
                f"OVF 2.0 Text payload truncated: expected {n_scalars} numbers, got {len(tokens)}"
            )
        floats = [float(tok) for tok in tokens[:n_scalars]]
        rows = [
            tuple(floats[i * valuedim : (i + 1) * valuedim])
            for i in range(total_cells)
        ]

    is_complex = valuedim in (2, 6) and "complex" in meta.get("title", "").lower()
    if is_complex:
        half = valuedim // 2
        crows = [
            tuple(complex(r[2 * c], r[2 * c + 1]) for c in range(half))
            for r in rows
        ]
        return Field3dDataset.from_regular_grid(
            grid_nodes=(nx, ny, nz),
            cell_size_m=(dx, dy, dz),
            origin_m=(xmin, ymin, zmin),
            values=crows,
            quantity=quantity,
            kind="ovf2",
            is_complex=True,
        )

    return Field3dDataset.from_regular_grid(
        grid_nodes=(nx, ny, nz),
        cell_size_m=(dx, dy, dz),
        origin_m=(xmin, ymin, zmin),
        values=rows,
        quantity=quantity,
        kind="ovf2",
    )


def _compute_fem_mesh_topology_fingerprints(mesh_ir: Mapping[str, Any]) -> set[str]:
    """Compute canonical Fullmag v2 / ryu-v2 / binary-v3 topology fingerprints from MeshIR geometry."""
    candidates: set[str] = set()

    raw_nodes = mesh_ir.get("nodes")
    cells = mesh_ir.get("cells")
    if not isinstance(raw_nodes, list) or not isinstance(cells, Mapping):
        return candidates

    nodes_f: list[list[float]] = []
    for nd in raw_nodes:
        nv = _finite_vec3(nd)
        if nv is None:
            return candidates
        nodes_f.append([nv[0], nv[1], nv[2]])

    facets = mesh_ir.get("facets") if isinstance(mesh_ir.get("facets"), Mapping) else {}
    payload = {
        "nodes": nodes_f,
        "cells": {
            "types": [str(t) for t in (cells.get("types") or [])],
            "offsets": [int(x) for x in (cells.get("offsets") or [0])],
            "nodes": [int(x) for x in (cells.get("nodes") or [])],
            "global_ordinals": [int(x) for x in (cells.get("global_ordinals") or [])],
            "mesh_parts": [str(p) for p in (cells.get("mesh_parts") or [])],
        },
        "element_markers": [int(m) for m in (mesh_ir.get("element_markers") or [])],
        "facets": {
            "types": [str(t) for t in (facets.get("types") or [])],
            "roles": [str(r) for r in (facets.get("roles") or [])],
            "offsets": [int(x) for x in (facets.get("offsets") or [0])],
            "nodes": [int(x) for x in (facets.get("nodes") or [])],
            "global_ordinals": [int(x) for x in (facets.get("global_ordinals") or [])],
        },
        "boundary_markers": [int(b) for b in (mesh_ir.get("boundary_markers") or [])],
        "periodic_boundary_pairs": list(mesh_ir.get("periodic_boundary_pairs") or []),
        "periodic_node_pairs": list(mesh_ir.get("periodic_node_pairs") or []),
    }

    try:
        enc_py = json.dumps(payload, separators=(",", ":"), ensure_ascii=False, allow_nan=False)
        candidates.add(
            "sha256:"
            + hashlib.sha256(
                b"fullmag:fem-mesh-topology-fingerprint:v2" + enc_py.encode("utf-8")
            ).hexdigest()
        )
        enc_ryu = re.sub(
            r"([0-9])e\+0*([0-9]+)",
            r"\1e\2",
            re.sub(r"([0-9])e-0*([0-9]+)", r"\1e-\2", enc_py),
        )
        candidates.add(
            "sha256:"
            + hashlib.sha256(
                b"fullmag:fem-mesh-topology-fingerprint:v2" + enc_ryu.encode("utf-8")
            ).hexdigest()
        )
    except (TypeError, ValueError):
        pass

    try:
        buf = bytearray(b"fullmag:fem-mesh-topology-fingerprint:v3")
        buf.extend(struct.pack("<Q", len(nodes_f)))
        for pt in nodes_f:
            buf.extend(struct.pack("<3d", pt[0], pt[1], pt[2]))
        cell_type_map = {"tet4": 1, "prism6": 2, "pyramid5": 3, "hex8": 4}
        c_types = payload["cells"]["types"]
        buf.extend(struct.pack("<Q", len(c_types)))
        for ct in c_types:
            buf.extend(struct.pack("<B", cell_type_map[ct]))
        for u32_seq in (payload["cells"]["offsets"], payload["cells"]["nodes"]):
            buf.extend(struct.pack("<Q", len(u32_seq)))
            for v in u32_seq:
                buf.extend(struct.pack("<I", v))
        c_ords = payload["cells"]["global_ordinals"]
        buf.extend(struct.pack("<Q", len(c_ords)))
        for v in c_ords:
            buf.extend(struct.pack("<Q", v))
        part_map = {"magnetic": 1, "transition_air": 2, "far_air": 3}
        c_parts = payload["cells"]["mesh_parts"]
        buf.extend(struct.pack("<Q", len(c_parts)))
        for p in c_parts:
            buf.extend(struct.pack("<B", part_map[p]))
        e_markers = payload["element_markers"]
        buf.extend(struct.pack("<Q", len(e_markers)))
        for v in e_markers:
            buf.extend(struct.pack("<I", v))
        facet_type_map = {"tri3": 1, "quad4": 2}
        f_types = payload["facets"]["types"]
        buf.extend(struct.pack("<Q", len(f_types)))
        for ft in f_types:
            buf.extend(struct.pack("<B", facet_type_map[ft]))
        role_map = {"exterior": 1, "material_interface": 2, "periodic_seam": 3}
        f_roles = payload["facets"]["roles"]
        buf.extend(struct.pack("<Q", len(f_roles)))
        for fr in f_roles:
            buf.extend(struct.pack("<B", role_map[fr]))
        for u32_seq in (payload["facets"]["offsets"], payload["facets"]["nodes"]):
            buf.extend(struct.pack("<Q", len(u32_seq)))
            for v in u32_seq:
                buf.extend(struct.pack("<I", v))
        f_ords = payload["facets"]["global_ordinals"]
        buf.extend(struct.pack("<Q", len(f_ords)))
        for v in f_ords:
            buf.extend(struct.pack("<Q", v))
        b_markers = payload["boundary_markers"]
        buf.extend(struct.pack("<Q", len(b_markers)))
        for v in b_markers:
            buf.extend(struct.pack("<I", v))

        def _pack_v3_str(s: str) -> None:
            raw_b = s.encode("utf-8")
            buf.extend(struct.pack("<Q", len(raw_b)))
            buf.extend(raw_b)

        pb_pairs = payload["periodic_boundary_pairs"]
        buf.extend(struct.pack("<Q", len(pb_pairs)))
        for pair in pb_pairs:
            if not isinstance(pair, Mapping):
                raise TypeError("periodic_boundary_pair must be a mapping")
            _pack_v3_str(str(pair["pair_id"]))
            for opt_s_key in ("source_marker", "destination_marker"):
                sv = pair.get(opt_s_key)
                if sv is None:
                    buf.extend(b"\x00")
                else:
                    buf.extend(b"\x01")
                    _pack_v3_str(str(sv))
            buf.extend(struct.pack("<II", int(pair.get("marker_a", 0)), int(pair.get("marker_b", 0))))
            tr = pair.get("translation")
            if tr is None:
                buf.extend(b"\x00")
            else:
                tv = _finite_vec3(tr)
                if tv is None:
                    raise ValueError("non-finite periodic translation")
                buf.extend(b"\x01")
                buf.extend(struct.pack("<3d", tv[0], tv[1], tv[2]))
            tol = pair.get("tolerance", pair.get("tolerance_m"))
            if tol is None:
                buf.extend(b"\x00")
            else:
                tf = _finite_float(tol)
                if tf is None:
                    raise ValueError("non-finite periodic tolerance")
                buf.extend(b"\x01")
                buf.extend(struct.pack("<d", tf))
            for opt_s_key in ("axis_hint", "orientation", "pairing_policy"):
                sv = pair.get(opt_s_key)
                if sv is None:
                    buf.extend(b"\x00")
                else:
                    buf.extend(b"\x01")
                    _pack_v3_str(str(sv))

        pn_pairs = payload["periodic_node_pairs"]
        buf.extend(struct.pack("<Q", len(pn_pairs)))
        for pair in pn_pairs:
            if not isinstance(pair, Mapping):
                raise TypeError("periodic_node_pair must be a mapping")
            _pack_v3_str(str(pair["pair_id"]))
            buf.extend(struct.pack("<II", int(pair["node_a"]), int(pair["node_b"])))

        candidates.add(f"sha256:{hashlib.sha256(buf).hexdigest()}")
    except (KeyError, struct.error, TypeError, ValueError):
        pass

    return candidates


def _resolve_stage_dir(scratch_or_stage_dir: str | Path, stage_id: str | None = None) -> Path:
    root = Path(scratch_or_stage_dir)
    if not root.is_dir():
        raise FileNotFoundError(f"Scratch/stage directory does not exist: {root}")

    if root.name.lower().endswith(".zarr") or (root / ".zarray").is_file() or (root / ".zgroup").is_file():
        cur = root
        for _ in range(3):
            parent = cur.parent
            if parent == cur or not parent.is_dir():
                break
            if any(
                (parent / rel).is_file()
                for rel in (
                    "metadata.json",
                    "artifacts/metadata.json",
                    "fem_mesh_ir.json",
                    "artifacts/fem_mesh_ir.json",
                )
            ):
                return parent
            cur = parent
        return root

    def looks_like_stage(d: Path) -> bool:
        return any(
            (d / rel).exists()
            for rel in (
                "fem_mesh_ir.json",
                "metadata.json",
                "artifacts/metadata.json",
                "artifacts/fields",
                "fields",
            )
        ) or any(d.glob("*.zarr"))

    if stage_id is not None and stage_id.strip():
        target = stage_id.strip()
        index = root / "fullmagvalid_stages.json"
        if index.exists() or index.is_symlink():
            doc = _read_json_dict(index)
            if not doc or doc.get("schema") != "fullmagvalid.stages.v1" or not isinstance(doc.get("stages"), list):
                raise ValueError(f"Invalid harness stage map under {root}")
            mapped: dict[str, Path] = {}
            for ordinal, entry in enumerate(doc["stages"]):
                name = entry.get("stage_id") if isinstance(entry, dict) else None
                if not isinstance(name, str) or not name.strip() or name.strip() in mapped:
                    raise ValueError(f"Invalid or duplicate harness stage ID under {root}")
                directory = entry.get("directory")
                prefix = f"stage_{ordinal:04d}"
                if (directory not in (prefix, f"{prefix}_{name}")
                        or "/" in directory or "\\" in directory):
                    raise ValueError(f"Invalid harness stage directory at index {ordinal}")
                mapped[name.strip()] = root / directory
            selected = mapped.get(target)
            if selected is None or selected.is_symlink() or not selected.is_dir():
                raise FileNotFoundError(f"Requested stage_id={target!r} not found under {root}")
            return selected
        if root.name == target or root.name.endswith(f"_{target}"):
            return root
        subdirs = sorted(
            p for p in root.iterdir() if p.is_dir() and not p.is_symlink()
        )
        for sub in subdirs:
            if sub.name == target or sub.name.endswith(f"_{target}"):
                return sub
            meta = _read_json_dict(sub / "metadata.json") or _read_json_dict(
                sub / "artifacts" / "metadata.json"
            )
            if isinstance(meta, Mapping):
                pmeta = meta.get("problem_meta")
                rmeta = pmeta.get("runtime_metadata") if isinstance(pmeta, Mapping) else None
                if isinstance(rmeta, Mapping) and rmeta.get("active_stage_id") == target:
                    return sub
        raise FileNotFoundError(f"Requested stage_id={target!r} not found under {root}")

    if looks_like_stage(root):
        return root

    stage_subdirs = sorted(
        p
        for p in root.iterdir()
        if p.is_dir() and not p.is_symlink() and looks_like_stage(p)
    )
    if not stage_subdirs:
        raise FileNotFoundError(f"No stage directories with spatial artifacts found under {root}")
    return stage_subdirs[-1]


def _load_stage_metadata(stage_dir: Path) -> dict[str, Any]:
    for cand in (stage_dir / "metadata.json", stage_dir / "artifacts" / "metadata.json"):
        doc = _read_json_dict(cand)
        if doc is not None:
            return doc
    return {}


def _detect_dmi_active_from_metadata(metadata: Mapping[str, Any]) -> bool:
    plan = metadata.get("execution_plan")
    bplan = plan.get("backend_plan") if isinstance(plan, Mapping) else None
    owners: list[Mapping[str, Any]] = []
    if isinstance(metadata, Mapping):
        owners.append(metadata)
    if isinstance(bplan, Mapping):
        owners.append(bplan)
        if isinstance(bplan.get("material"), Mapping):
            owners.append(bplan["material"])
        for list_key in ("region_materials", "layers"):
            seq = bplan.get(list_key)
            if isinstance(seq, list):
                for item in seq:
                    if isinstance(item, Mapping):
                        owners.append(item)
                        if isinstance(item.get("material"), Mapping):
                            owners.append(item["material"])

    for owner in owners:
        for dmi_key in (
            "interfacial_dmi",
            "bulk_dmi",
            "rotated_interfacial_dmi",
            "Dind",
            "Dbulk",
        ):
            val = _finite_float(owner.get(dmi_key))
            if val is not None and abs(val) > 0.0:
                return True
        for field_key in ("dind_field", "dbulk_field"):
            fld = owner.get(field_key)
            if isinstance(fld, list) and any((_finite_float(x) or 0.0) != 0.0 for x in fld):
                return True
    return False


def _read_zarr_raw_chunk(chunk_path: Path, zarray: Mapping[str, Any], expected_bytes: int) -> bytes:
    if not chunk_path.is_file() or chunk_path.is_symlink():
        raise FileNotFoundError(f"Missing Zarr chunk: {chunk_path}")
    raw = chunk_path.read_bytes()
    comp = zarray.get("compressor")
    if comp is not None:
        if not isinstance(comp, Mapping) or comp.get("id") not in ("zlib", "gzip"):
            raise ValueError(f"Unsupported Zarr v2 compressor: {comp!r}")
        wbits = 16 + zlib.MAX_WBITS if comp["id"] == "gzip" else zlib.MAX_WBITS
        raw = zlib.decompress(raw, wbits)
    if len(raw) != expected_bytes:
        raise ValueError(
            f"Zarr chunk {chunk_path} size mismatch: got {len(raw)} bytes, expected {expected_bytes}"
        )
    return raw


def _locate_zarr_array_dir(stage_dir: Path, quantity: str) -> Path | None:
    qty = quantity.strip()
    aliases = [qty]
    if qty.lower() in ("m", "magnetization"):
        aliases = ["m", "magnetization"]

    direct_candidates = [
        stage_dir / "artifacts" / "fields" / f"{name}.zarr"
        for name in aliases
    ] + [
        stage_dir / "fields" / f"{name}.zarr"
        for name in aliases
    ]
    for cand in direct_candidates:
        if (cand / ".zarray").is_file():
            return cand

    if (stage_dir / ".zarray").is_file():
        return stage_dir

    zarr_stores = (
        [stage_dir]
        if stage_dir.name.endswith(".zarr")
        else sorted(p for p in stage_dir.glob("*.zarr") if p.is_dir() and not p.is_symlink())
    )
    for store in zarr_stores:
        for name in aliases:
            for sub in (
                store / name,
                store / "fields" / name,
                *sorted(store.glob(f"stages/*/fields/{name}")),
            ):
                if (sub / ".zarray").is_file():
                    return sub
    return None


def _decode_zarr_terminal_field(
    array_dir: Path,
) -> tuple[list[tuple[Any, ...]], bool]:
    """Decode terminal spatial frame from Fullmag Zarr v2 (`soa_component_major` or AoS)."""
    zarray = _read_json_dict(array_dir / ".zarray")
    if not isinstance(zarray, Mapping) or zarray.get("zarr_format") != 2:
        raise ValueError(f"Invalid Zarr v2 .zarray metadata in {array_dir}")
    if zarray.get("order", "C") != "C" or zarray.get("filters"):
        raise ValueError(f"Unsupported Zarr v2 order/filters in {array_dir}")

    shape = zarray.get("shape")
    chunks = zarray.get("chunks")
    dtype = str(zarray.get("dtype") or "")
    sep = str(zarray.get("dimension_separator") or ".")
    if (
        not isinstance(shape, list)
        or not shape
        or not isinstance(chunks, list)
        or len(chunks) != len(shape)
        or any(not isinstance(n, int) or n <= 0 for n in shape)
        or any(not isinstance(c, int) or c <= 0 for c in chunks)
    ):
        raise ValueError(f"Invalid Zarr v2 shape/chunks in {array_dir}: {shape!r} / {chunks!r}")

    dtype_map: dict[str, tuple[str, int, bool]] = {
        "<f4": ("<f", 4, False),
        ">f4": (">f", 4, False),
        "<f8": ("<d", 8, False),
        ">f8": (">d", 8, False),
        "<c8": ("<2f", 8, True),
        ">c8": (">2f", 8, True),
        "<c16": ("<2d", 16, True),
        ">c16": (">2d", 16, True),
    }
    if dtype not in dtype_map:
        raise ValueError(f"Unsupported Zarr v2 dtype {dtype!r} in {array_dir}")
    unpack_fmt, item_bytes, is_complex = dtype_map[dtype]

    zattrs = _read_json_dict(array_dir / ".zattrs") or {}
    storage_layout = str(zattrs.get("storage_layout") or "").strip().lower()

    # Layout 1: Native Fullmag component-major `[n_samples, C, n_points]`
    if storage_layout == "soa_component_major" or (
        len(shape) == 3 and shape[1] in (1, 2, 3, 6) and zattrs.get("axes", [None, None])[1] == "component"
    ):
        if len(shape) != 3:
            raise ValueError(f"soa_component_major requires 3D [sample, component, cell], got {shape!r}")
        n_samples, n_comp, n_pts = shape[0], shape[1], shape[2]
        cs, cc, cp = chunks[0], chunks[1], chunks[2]
        last_s = n_samples - 1

        samples_csv = array_dir / "samples.csv"
        if samples_csv.is_file() and not samples_csv.is_symlink():
            last_row: dict[str, str] | None = None
            with samples_csv.open("r", encoding="utf-8", newline="") as fh:
                for row in csv.DictReader(fh):
                    last_row = row
            if last_row is not None:
                if int(last_row["cell_count"]) != n_pts or int(last_row["sample"]) != last_s:
                    raise ValueError(f"samples.csv metadata mismatch in {array_dir}")

        s_chunk_idx = last_s // cs
        s_local = last_s % cs
        n_c_chunks = (n_comp + cc - 1) // cc
        n_p_chunks = (n_pts + cp - 1) // cp

        comp_arrays: list[list[Any]] = [[0.0] * n_pts for _ in range(n_comp)]
        for c_ci in range(n_c_chunks):
            c_start = c_ci * cc
            c_valid = min(cc, n_comp - c_start)
            for p_ci in range(n_p_chunks):
                p_start = p_ci * cp
                p_valid = min(cp, n_pts - p_start)
                ckey = sep.join((str(s_chunk_idx), str(c_ci), str(p_ci)))
                chunk_elems = cs * cc * cp
                raw = _read_zarr_raw_chunk(array_dir / ckey, zarray, chunk_elems * item_bytes)
                s_offset_elems = s_local * (cc * cp)
                for local_c in range(c_valid):
                    elem_off = (s_offset_elems + local_c * cp) * item_bytes
                    slice_bytes = memoryview(raw)[elem_off : elem_off + p_valid * item_bytes]
                    if is_complex:
                        vals = [complex(float(re_v), float(im_v)) for re_v, im_v in struct.iter_unpack(unpack_fmt, slice_bytes)]
                    else:
                        vals = [float(v[0]) for v in struct.iter_unpack(unpack_fmt, slice_bytes)]
                    comp_arrays[c_start + local_c][p_start : p_start + p_valid] = vals

        rows = [tuple(comp_arrays[c][i] for c in range(n_comp)) for i in range(n_pts)]
        return rows, is_complex

    # Layout 2: Row-major / AoS (`[n, c]`, `[t, n, c]`, `[z, y, x, c]`, `[t, z, y, x, c]`, `[z, y, x]`)
    axes = zattrs.get("axes")
    has_time = (
        (isinstance(axes, list) and len(axes) == len(shape) and str(axes[0]).lower() in ("sample", "time", "t"))
        or len(shape) in (3, 5)
        and shape[-1] in (1, 2, 3, 6)
    )
    has_comp_axis = shape[-1] in (1, 2, 3, 6) and (len(shape) >= 2)
    if chunks != shape and not (has_time and chunks == [1, *shape[1:]]):
        raise ValueError(f"Unsupported non-full AoS Zarr chunking {chunks!r} for shape {shape!r}")

    per_frame = has_time and chunks[0] == 1
    ckey_parts = [shape[0] - 1 if per_frame else 0] + [0] * (len(shape) - 1)
    ckey = sep.join(str(k) for k in ckey_parts)
    chunk_elems = math.prod(chunks)
    raw = _read_zarr_raw_chunk(array_dir / ckey, zarray, chunk_elems * item_bytes)
    frame_elems = math.prod(shape[1:]) if has_time else math.prod(shape)
    frame_bytes = memoryview(raw)[len(raw) - frame_elems * item_bytes :]

    if is_complex:
        scalars = [complex(float(r), float(im)) for r, im in struct.iter_unpack(unpack_fmt, frame_bytes)]
    else:
        scalars = [float(v[0]) for v in struct.iter_unpack(unpack_fmt, frame_bytes)]

    n_comp = shape[-1] if has_comp_axis else 1
    n_pts = len(scalars) // n_comp
    rows = [tuple(scalars[i * n_comp : (i + 1) * n_comp]) for i in range(n_pts)]
    return rows, is_complex


def _load_terminal_field(
    stage_dir: Path, quantity: str, source: Path, array_dir: Path | None
) -> tuple[list[tuple[Any, ...]], bool]:
    # The final state used for stage chaining is authoritative. Scheduled
    # snapshots may end early or contain only the initial condition.
    explicit_zarr = source.name.lower().endswith(".zarr") or (source / ".zarray").is_file()
    if not explicit_zarr and quantity.strip().lower() in ("m", "magnetization"):
        for path in (stage_dir / "artifacts" / "m_final.json", stage_dir / "m_final.json"):
            if not path.exists() and not path.is_symlink():
                continue
            doc = _read_json_dict(path)
            values = doc.get("values") if doc else None
            if not isinstance(values, list) or not values:
                raise ValueError(f"Invalid final magnetization in {path}")
            rows = []
            for row in values:
                vector = _finite_vec3(row)
                if vector is None:
                    raise ValueError(f"Invalid final magnetization vector in {path}")
                rows.append(vector)
            return rows, False
    if array_dir is None:
        raise FileNotFoundError(f"No terminal field for quantity={quantity!r} in {stage_dir}")
    return _decode_zarr_terminal_field(array_dir)


def load_fem_zarr_dataset(
    scratch_or_stage_dir: str | Path,
    *,
    stage_id: str | None = None,
    quantity: str = "m",
    fem_mesh_ir_path: str | Path | None = None,
) -> Field3dDataset:
    """Load Fullmag FEM Zarr v2 spatial field + `fem_mesh_ir.json`, cross-checking `metadata.json`."""
    stage_dir = _resolve_stage_dir(scratch_or_stage_dir, stage_id=stage_id)
    mesh_candidates: list[Path] = []
    if fem_mesh_ir_path is not None and str(fem_mesh_ir_path).strip():
        mesh_candidates.append(Path(fem_mesh_ir_path))
    mesh_candidates.extend(
        (
            stage_dir / "fem_mesh_ir.json",
            stage_dir / "artifacts" / "fem_mesh_ir.json",
        )
    )
    mesh_doc: dict[str, Any] | None = None
    for cand in mesh_candidates:
        mesh_doc = _read_json_dict(cand)
        if mesh_doc is not None:
            break
    if mesh_doc is None:
        raise FileNotFoundError(f"Missing fem_mesh_ir.json in FEM stage directory {stage_dir}")

    raw_nodes = mesh_doc.get("nodes")
    if not isinstance(raw_nodes, list) or not raw_nodes:
        raise ValueError(f"fem_mesh_ir.json in {stage_dir} has missing or empty nodes")
    n_nodes = len(raw_nodes)

    cells = mesh_doc.get("cells")
    cell_types: list[str] = []
    cell_offsets: list[int] = [0]
    cell_nodes: list[int] = []
    mesh_parts: list[str] = []

    if isinstance(cells, Mapping) and ("offsets" in cells or "types" in cells):
        raw_types = cells.get("types")
        raw_offsets = cells.get("offsets")
        raw_conn = cells.get("nodes")
        if not isinstance(raw_types, list) or not isinstance(raw_offsets, list) or not isinstance(raw_conn, list):
            raise ValueError(f"Invalid CSR cells in fem_mesh_ir.json ({stage_dir})")
        cell_types = [str(t).strip().lower() for t in raw_types]
        cell_offsets = [int(o) for o in raw_offsets]
        cell_nodes = [int(v) for v in raw_conn]
        if isinstance(cells.get("mesh_parts"), list):
            mesh_parts = [str(p).strip().lower() for p in cells["mesh_parts"]]
    elif isinstance(cells, list):
        arity_to_type = {4: "tet4", 5: "pyramid5", 6: "prism6", 8: "hex8", 10: "tet10"}
        for elem in cells:
            if not isinstance(elem, (list, tuple)) or len(elem) not in arity_to_type:
                raise ValueError(f"Unsupported flat FEM cell connectivity in {stage_dir}")
            cell_types.append(arity_to_type[len(elem)])
            cell_nodes.extend(int(v) for v in elem)
            cell_offsets.append(len(cell_nodes))
    else:
        raise ValueError(f"Unsupported cells schema in fem_mesh_ir.json ({stage_dir})")

    n_elems = len(cell_types)
    if n_elems <= 0 or len(cell_offsets) != n_elems + 1:
        raise ValueError(f"Invalid FEM element count in {stage_dir}")

    raw_markers = mesh_doc.get("element_markers")
    if raw_markers is not None:
        if not isinstance(raw_markers, list) or len(raw_markers) != n_elems:
            raise ValueError(
                f"FEM element_markers length mismatch: expected {n_elems}, got {len(raw_markers) if isinstance(raw_markers, list) else type(raw_markers).__name__}"
            )
        markers = [int(m) for m in raw_markers]
    else:
        markers = [1] * n_elems

    # Treat explicit non-magnetic air mesh_parts as marker=0 Airbox
    if len(mesh_parts) == n_elems:
        for idx_e, part in enumerate(mesh_parts):
            if part in ("transition_air", "far_air", "air", "airbox"):
                markers[idx_e] = 0

    # Cross-check against metadata.json (Spec §5.5.2)
    metadata = _load_stage_metadata(stage_dir)
    meta_mesh = metadata.get("mesh") if isinstance(metadata.get("mesh"), Mapping) else {}
    art_layout = (
        metadata.get("artifact_layout") if isinstance(metadata.get("artifact_layout"), Mapping) else {}
    )

    for src_map, key_n in ((meta_mesh, "node_count"), (meta_mesh, "n_nodes"), (art_layout, "n_nodes")):
        exp_n = _strict_nonneg_int(src_map.get(key_n)) if isinstance(src_map, Mapping) else None
        if exp_n is not None and exp_n != n_nodes:
            raise RuntimeError(
                f"FEM MeshIR node count mismatch in {stage_dir}: len(nodes)={n_nodes}, metadata.{key_n}={exp_n}"
            )

    for src_map, key_e in (
        (meta_mesh, "element_count"),
        (meta_mesh, "n_elements"),
        (art_layout, "n_elements"),
    ):
        exp_e = _strict_nonneg_int(src_map.get(key_e)) if isinstance(src_map, Mapping) else None
        if exp_e is not None and exp_e != n_elems:
            raise RuntimeError(
                f"FEM MeshIR element count mismatch in {stage_dir}: cells={n_elems}, metadata.{key_e}={exp_e}"
            )

    expected_fps = [
        fp.strip()
        for src_map in (meta_mesh, art_layout)
        if isinstance(src_map, Mapping)
        for fp in (src_map.get("topology_fingerprint"),)
        if isinstance(fp, str) and fp.strip()
    ]
    if len(set(expected_fps)) > 1:
        raise RuntimeError(f"Conflicting topology_fingerprint in metadata.json: {expected_fps!r}")

    computed_fps = _compute_fem_mesh_topology_fingerprints(mesh_doc)
    norm_cands = {
        fp if fp.startswith("sha256:") else f"sha256:{fp}" for fp in computed_fps
    }
    explicit_mesh_fp: str | None = (
        str(mesh_doc["topology_fingerprint"]).strip()
        if isinstance(mesh_doc.get("topology_fingerprint"), str)
        and str(mesh_doc["topology_fingerprint"]).strip()
        else None
    )
    norm_explicit = (
        (
            explicit_mesh_fp
            if explicit_mesh_fp.startswith("sha256:")
            else f"sha256:{explicit_mesh_fp}"
        )
        if explicit_mesh_fp is not None
        else None
    )
    verified_fp: str | None = explicit_mesh_fp
    if expected_fps:
        target_fp = expected_fps[0]
        norm_target = target_fp if target_fp.startswith("sha256:") else f"sha256:{target_fp}"
        if norm_explicit is not None and norm_explicit != norm_target:
            raise RuntimeError(
                f"FEM MeshIR explicit topology_fingerprint mismatch in {stage_dir}: "
                f"metadata={target_fp!r}, mesh_ir.topology_fingerprint={explicit_mesh_fp!r}"
            )
        if norm_cands and norm_target not in norm_cands:
            raise RuntimeError(
                f"FEM MeshIR topology_fingerprint mismatch in {stage_dir}: "
                f"metadata={target_fp!r}, recomputed={sorted(norm_cands)!r}"
            )
        verified_fp = target_fp
    elif norm_explicit is not None and norm_cands and norm_explicit not in norm_cands:
        raise RuntimeError(
            f"FEM MeshIR self-inconsistent topology_fingerprint in {stage_dir}: "
            f"mesh_ir.topology_fingerprint={explicit_mesh_fp!r}, recomputed={sorted(norm_cands)!r}"
        )

    # Extract per-element regional Ms for Airbox excision and moment-weighted norms
    plan = metadata.get("execution_plan")
    bplan = plan.get("backend_plan") if isinstance(plan, Mapping) and isinstance(plan.get("backend_plan"), Mapping) else {}
    fe_order = int(art_layout.get("fe_order") or bplan.get("fe_order") or 1)

    marker_ms_map: dict[int, float] = {0: 0.0}
    if isinstance(mesh_doc.get("region_ms_by_marker"), Mapping):
        for raw_k, raw_v in mesh_doc["region_ms_by_marker"].items():
            try:
                mk_i = int(raw_k)
            except (TypeError, ValueError):
                continue
            fv = _finite_float(raw_v)
            if fv is not None:
                marker_ms_map[mk_i] = fv
    for owner in (bplan, mesh_doc):
        if isinstance(owner, Mapping) and isinstance(owner.get("region_materials"), list):
            for rm in owner["region_materials"]:
                if not isinstance(rm, Mapping):
                    continue
                mk = rm.get("element_marker", rm.get("marker", rm.get("domain_marker")))
                mat = rm.get("material", rm)
                ms_v = (
                    _finite_float(mat.get("saturation_magnetisation", mat.get("Ms")))
                    if isinstance(mat, Mapping)
                    else None
                )
                if isinstance(mk, int) and not isinstance(mk, bool) and mk not in marker_ms_map and ms_v is not None:
                    marker_ms_map[mk] = ms_v

    default_ms = 1.0
    if isinstance(bplan.get("material"), Mapping):
        mat_ms = _finite_float(
            bplan["material"].get("saturation_magnetisation", bplan["material"].get("Ms"))
        )
        if mat_ms is not None and mat_ms > 0.0:
            default_ms = mat_ms

    ms_elem_field = (
        bplan.get("ms_element_field")
        if isinstance(bplan.get("ms_element_field"), list) and len(bplan["ms_element_field"]) == n_elems
        else (
            mesh_doc.get("ms_element_field")
            if isinstance(mesh_doc.get("ms_element_field"), list)
            and len(mesh_doc["ms_element_field"]) == n_elems
            else None
        )
    )
    elem_ms: list[float] = []
    for idx_e, mk in enumerate(markers):
        if mk <= 0:
            elem_ms.append(0.0)
        elif ms_elem_field is not None:
            elem_ms.append(max(0.0, _finite_float(ms_elem_field[idx_e]) or 0.0))
        elif mk in marker_ms_map:
            elem_ms.append(max(0.0, marker_ms_map[mk]))
        else:
            elem_ms.append(default_ms)

    array_dir = _locate_zarr_array_dir(stage_dir, quantity)
    rows, is_complex = _load_terminal_field(stage_dir, quantity, Path(scratch_or_stage_dir), array_dir)

    return Field3dDataset.from_fem_mesh(
        nodes_m=raw_nodes,
        cell_types=cell_types,
        cell_offsets=cell_offsets,
        cell_nodes=cell_nodes,
        values=rows,
        element_markers=markers,
        element_ms=elem_ms,
        fe_order=fe_order,
        quantity=quantity,
        is_complex=is_complex,
        dmi_active=_detect_dmi_active_from_metadata(metadata),
        topology_fingerprint=verified_fp,
    )


def load_fdm_zarr_dataset(
    scratch_or_stage_dir: str | Path,
    *,
    stage_id: str | None = None,
    quantity: str = "m",
) -> Field3dDataset:
    """Load Fullmag FDM (or FDM multilayer) Zarr v2 spatial field + `metadata.json`."""
    stage_dir = _resolve_stage_dir(scratch_or_stage_dir, stage_id=stage_id)
    metadata = _load_stage_metadata(stage_dir)
    art_layout = (
        metadata.get("artifact_layout") if isinstance(metadata.get("artifact_layout"), Mapping) else {}
    )
    plan = metadata.get("execution_plan")
    bplan = (
        plan.get("backend_plan")
        if isinstance(plan, Mapping) and isinstance(plan.get("backend_plan"), Mapping)
        else {}
    )
    dmi_active = _detect_dmi_active_from_metadata(metadata)

    array_dir = _locate_zarr_array_dir(stage_dir, quantity)
    rows, is_complex = _load_terminal_field(stage_dir, quantity, Path(scratch_or_stage_dir), array_dir)

    # Multilayer FDM layout check
    layers_meta = (
        art_layout.get("layers")
        if isinstance(art_layout.get("layers"), list) and art_layout.get("layers")
        else (bplan.get("layers") if isinstance(bplan.get("layers"), list) and bplan.get("layers") else None)
    )
    if layers_meta is not None and (
        str(art_layout.get("backend") or bplan.get("kind") or "").lower() == "fdm_multilayer"
    ):
        built_layers: list[RegularGridLayer] = []
        offset = 0
        for layer in layers_meta:
            if not isinstance(layer, Mapping):
                continue
            raw_grid = layer.get("native_grid") or layer.get("grid") or layer.get("grid_cells")
            cells_seq = (
                raw_grid.get("cells")
                if isinstance(raw_grid, Mapping)
                else raw_grid
            )
            csize = _finite_vec3(layer.get("native_cell_size") or layer.get("cell_size"))
            orig = _finite_vec3(layer.get("origin_m") or [0.0, 0.0, 0.0])
            if (
                not isinstance(cells_seq, (list, tuple))
                or len(cells_seq) != 3
                or csize is None
                or orig is None
            ):
                raise ValueError(f"Invalid fdm_multilayer layer descriptor in {stage_dir}")
            lnx, lny, lnz = int(cells_seq[0]), int(cells_seq[1]), int(cells_seq[2])
            lcount = lnx * lny * lnz
            if offset + lcount > len(rows):
                raise ValueError("fdm_multilayer Zarr cell count shorter than layer descriptors")
            lvals = tuple(rows[offset : offset + lcount])
            raw_mask = layer.get("native_active_mask")
            if not isinstance(raw_mask, list):
                raw_mask = layer.get("active_mask")
            if isinstance(raw_mask, list) and len(raw_mask) == lcount:
                lmask = tuple(bool(a) for a in raw_mask)
            else:
                lmask = (True,) * lcount
            built_layers.append(
                RegularGridLayer(
                    grid_nodes=(lnx, lny, lnz),
                    cell_size_m=csize,
                    origin_m=orig,
                    values=lvals,
                    active_mask=lmask,
                )
            )
            offset += lcount
        if not built_layers:
            raise ValueError(f"Empty fdm_multilayer layers in {stage_dir}")
        return Field3dDataset(
            kind="fdm_multilayer",
            quantity=quantity,
            valuedim=len(rows[0]),
            is_complex=is_complex,
            dmi_active=dmi_active,
            layers=tuple(built_layers),
        )

    # Single-grid FDM (including fdm_eigen where grid metadata lives under artifact_layout.grid)
    zarr_attrs = (
        (_read_json_dict(array_dir / ".zattrs") or {})
        if array_dir is not None
        else (_read_json_dict(stage_dir / ".zattrs") or {})
    )
    art_grid = art_layout.get("grid") if isinstance(art_layout.get("grid"), Mapping) else {}
    bplan_grid = bplan.get("grid") if isinstance(bplan.get("grid"), Mapping) else {}
    raw_cells = art_layout.get("grid_cells")
    if raw_cells is None:
        raw_cells = art_grid.get("cells")
    if raw_cells is None:
        raw_cells = bplan_grid.get("cells")
    if raw_cells is None:
        raw_cells = zarr_attrs.get("grid_cells") or zarr_attrs.get("grid_nodes")
    if array_dir is not None and raw_cells is None:
        zarr_meta = _read_json_dict(array_dir / ".zarray") or {}
        shp = zarr_meta.get("shape")
        if isinstance(shp, list) and len(shp) == 4:
            raw_cells = [shp[2], shp[1], shp[0]]
        elif isinstance(shp, list) and len(shp) == 5:
            raw_cells = [shp[3], shp[2], shp[1]]

    if not isinstance(raw_cells, (list, tuple)) or len(raw_cells) != 3:
        raise ValueError(f"Missing FDM grid_cells in metadata.json ({stage_dir})")
    nx, ny, nz = int(raw_cells[0]), int(raw_cells[1]), int(raw_cells[2])

    csize = _finite_vec3(
        art_layout.get("cell_size")
        or art_grid.get("cell_size")
        or bplan.get("cell_size")
        or bplan_grid.get("cell_size")
        or zarr_attrs.get("cell_size")
        or zarr_attrs.get("cell_size_m")
    )
    if csize is None:
        raise ValueError(f"Missing FDM cell_size in metadata.json ({stage_dir})")

    origin = _finite_vec3(
        art_layout.get("origin_m")
        or art_grid.get("origin_m")
        or bplan.get("origin_m")
        or bplan_grid.get("origin_m")
        or zarr_attrs.get("origin_m")
    )
    if origin is None:
        # Default Fullmag centered grid [-Lx/2..+Lx/2]
        origin = (-0.5 * nx * csize[0], -0.5 * ny * csize[1], -0.5 * nz * csize[2])

    raw_mask = art_layout.get("active_mask")
    if not isinstance(raw_mask, list):
        raw_mask = bplan.get("active_mask")
    mask_arg = [bool(a) for a in raw_mask] if isinstance(raw_mask, list) and len(raw_mask) == nx * ny * nz else None

    ms_field: list[float] | None = None
    mat = bplan.get("material") if isinstance(bplan.get("material"), Mapping) else {}
    if isinstance(mat.get("ms_field"), list) and len(mat["ms_field"]) == nx * ny * nz:
        ms_field = [max(0.0, _finite_float(v) or 0.0) for v in mat["ms_field"]]

    return Field3dDataset.from_regular_grid(
        grid_nodes=(nx, ny, nz),
        cell_size_m=csize,
        origin_m=origin,
        values=rows,
        active_mask=mask_arg,
        ms_values=ms_field,
        quantity=quantity,
        kind="fdm",
        is_complex=is_complex,
        dmi_active=dmi_active,
    )


def load_zarr_dataset(
    scratch_or_stage_dir: str | Path,
    *,
    stage_id: str | None = None,
    quantity: str = "m",
    fem_mesh_ir_path: str | Path | None = None,
) -> Field3dDataset:
    stage_dir = _resolve_stage_dir(scratch_or_stage_dir, stage_id=stage_id)
    if (
        (fem_mesh_ir_path is not None and str(fem_mesh_ir_path).strip())
        or (stage_dir / "fem_mesh_ir.json").is_file()
        or (stage_dir / "artifacts" / "fem_mesh_ir.json").is_file()
    ):
        return load_fem_zarr_dataset(
            scratch_or_stage_dir,
            stage_id=stage_id,
            quantity=quantity,
            fem_mesh_ir_path=fem_mesh_ir_path,
        )
    meta = _load_stage_metadata(stage_dir)
    art = meta.get("artifact_layout") if isinstance(meta.get("artifact_layout"), Mapping) else {}
    if str(art.get("backend") or "").strip().lower().startswith("fem"):
        return load_fem_zarr_dataset(
            scratch_or_stage_dir,
            stage_id=stage_id,
            quantity=quantity,
            fem_mesh_ir_path=fem_mesh_ir_path,
        )
    return load_fdm_zarr_dataset(scratch_or_stage_dir, stage_id=stage_id, quantity=quantity)


def load_field3d_dataset(
    path: str | Path,
    *,
    stage_id: str | None = None,
    quantity: str = "m",
    fem_mesh_ir_path: str | Path | None = None,
) -> Field3dDataset:
    p = Path(path)
    if p.is_file():
        return load_ovf2_dataset(p, quantity=quantity)
    if p.is_dir():
        return load_zarr_dataset(
            p,
            stage_id=stage_id,
            quantity=quantity,
            fem_mesh_ir_path=fem_mesh_ir_path,
        )
    raise FileNotFoundError(f"Field3D dataset path not found: {p}")


# ============================================================================
# Quadrature, O(1) Grid Sampling, FEM Spatial Index & Topological Charge
# ============================================================================


def _tet4_signed_det(
    v0: tuple[float, float, float],
    v1: tuple[float, float, float],
    v2: tuple[float, float, float],
    v3: tuple[float, float, float],
) -> float:
    ax, ay, az = v1[0] - v0[0], v1[1] - v0[1], v1[2] - v0[2]
    bx, by, bz = v2[0] - v0[0], v2[1] - v0[1], v2[2] - v0[2]
    cx, cy, cz = v3[0] - v0[0], v3[1] - v0[1], v3[2] - v0[2]
    return ax * (by * cz - bz * cy) - ay * (bx * cz - bz * cx) + az * (bx * cy - by * cx)


def _tet10_basis(l0: float, l1: float, l2: float, l3: float) -> tuple[float, ...]:
    """Quadratic Lagrange P2 basis functions on tet10:
    vertices 0..3, edges (0,1), (1,2), (0,2), (0,3), (1,3), (2,3).
    """
    return (
        l0 * (2.0 * l0 - 1.0),
        l1 * (2.0 * l1 - 1.0),
        l2 * (2.0 * l2 - 1.0),
        l3 * (2.0 * l3 - 1.0),
        4.0 * l0 * l1,
        4.0 * l1 * l2,
        4.0 * l0 * l2,
        4.0 * l0 * l3,
        4.0 * l1 * l3,
        4.0 * l2 * l3,
    )


def _prism6_basis_and_derivs(
    l0: float, l1: float, l2: float, zeta: float
) -> tuple[tuple[float, ...], tuple[float, ...], tuple[float, ...], tuple[float, ...]]:
    """Return (N, dN/dxi, dN/deta, dN/dzeta) for prism6 with l1=xi, l2=eta, l0=1-xi-eta."""
    zm = 0.5 * (1.0 - zeta)
    zp = 0.5 * (1.0 + zeta)
    n_vals = (l0 * zm, l1 * zm, l2 * zm, l0 * zp, l1 * zp, l2 * zp)
    dn_dxi = (-zm, zm, 0.0, -zp, zp, 0.0)
    dn_deta = (-zm, 0.0, zm, -zp, 0.0, zp)
    dn_dzeta = (-0.5 * l0, -0.5 * l1, -0.5 * l2, 0.5 * l0, 0.5 * l1, 0.5 * l2)
    return n_vals, dn_dxi, dn_deta, dn_dzeta


def _prism15_basis(l0: float, l1: float, l2: float, zeta: float) -> tuple[float, ...]:
    """Quadratic 15-node serendipity basis on triangular prism (6 corners + 9 mid-edges)."""
    ls = (l0, l1, l2)
    bot_corners = tuple(0.5 * lam * (1.0 - zeta) * (2.0 * lam - 2.0 - zeta) for lam in ls)
    top_corners = tuple(0.5 * lam * (1.0 + zeta) * (2.0 * lam - 2.0 + zeta) for lam in ls)
    bot_edges = (
        2.0 * l0 * l1 * (1.0 - zeta),
        2.0 * l1 * l2 * (1.0 - zeta),
        2.0 * l2 * l0 * (1.0 - zeta),
    )
    top_edges = (
        2.0 * l0 * l1 * (1.0 + zeta),
        2.0 * l1 * l2 * (1.0 + zeta),
        2.0 * l2 * l0 * (1.0 + zeta),
    )
    vert_edges = tuple(lam * (1.0 - zeta * zeta) for lam in ls)
    return bot_corners + top_corners + bot_edges + top_edges + vert_edges


@dataclass(frozen=True)
class QuadratureSample:
    pos_m: tuple[float, float, float]
    weight_m3: float
    ms: float
    value: tuple[Any, ...]


def _build_fem_quadrature_samples(ds: Field3dDataset) -> tuple[list[QuadratureSample], float]:
    """Generate Gauss quadrature points over all active magnetic FEM elements (excising Airbox)."""
    samples: list[QuadratureSample] = []
    total_vol = 0.0
    nodal_mode = len(ds.values) == len(ds.nodes_m)
    vdim = ds.valuedim
    zero = complex(0.0, 0.0) if ds.is_complex else 0.0

    for e_idx, ct in enumerate(ds.cell_types):
        if ds.element_markers[e_idx] <= 0 or ds.element_ms[e_idx] <= 0.0:
            continue
        ms_val = ds.element_ms[e_idx]
        s = ds.cell_offsets[e_idx]
        e = ds.cell_offsets[e_idx + 1]
        v_ids = ds.cell_nodes[s:e]
        coords = [ds.nodes_m[v] for v in v_ids]

        if ct == "tet4":
            vol = abs(_tet4_signed_det(coords[0], coords[1], coords[2], coords[3])) / 6.0
            if vol <= 0.0:
                continue
            total_vol += vol
            wq = 0.25 * vol
            v_vals = [ds.values[v] for v in v_ids] if nodal_mode else None
            for l0, l1, l2, l3 in _TET4_GAUSS_BARY:
                px = l0 * coords[0][0] + l1 * coords[1][0] + l2 * coords[2][0] + l3 * coords[3][0]
                py = l0 * coords[0][1] + l1 * coords[1][1] + l2 * coords[2][1] + l3 * coords[3][1]
                pz = l0 * coords[0][2] + l1 * coords[1][2] + l2 * coords[2][2] + l3 * coords[3][2]
                if v_vals is not None:
                    val = tuple(
                        l0 * v_vals[0][c] + l1 * v_vals[1][c] + l2 * v_vals[2][c] + l3 * v_vals[3][c]
                        for c in range(vdim)
                    )
                else:
                    val = ds.values[e_idx]
                samples.append(QuadratureSample((px, py, pz), wq, ms_val, val))

        elif ct == "tet10":
            vol = abs(_tet4_signed_det(coords[0], coords[1], coords[2], coords[3])) / 6.0
            if vol <= 0.0:
                continue
            total_vol += vol
            wq = 0.25 * vol
            v_vals = [ds.values[v] for v in v_ids] if nodal_mode else None
            for l0, l1, l2, l3 in _TET4_GAUSS_BARY:
                nb = _tet10_basis(l0, l1, l2, l3)
                px = sum(nb[a] * coords[a][0] for a in range(10))
                py = sum(nb[a] * coords[a][1] for a in range(10))
                pz = sum(nb[a] * coords[a][2] for a in range(10))
                if v_vals is not None:
                    val = tuple(
                        sum((nb[a] * v_vals[a][c] for a in range(10)), zero)
                        for c in range(vdim)
                    )
                else:
                    val = ds.values[e_idx]
                samples.append(QuadratureSample((px, py, pz), wq, ms_val, val))

        elif ct in ("prism6", "wedge6", "prism15", "prism18"):
            v_vals = [ds.values[v] for v in v_ids] if nodal_mode else None
            for l0, l1, l2, zeta in _PRISM6_GAUSS_PTS:
                nb, dxi, deta, dzeta = _prism6_basis_and_derivs(l0, l1, l2, zeta)
                px = sum(nb[a] * coords[a][0] for a in range(6))
                py = sum(nb[a] * coords[a][1] for a in range(6))
                pz = sum(nb[a] * coords[a][2] for a in range(6))

                j00 = sum(dxi[a] * coords[a][0] for a in range(6))
                j10 = sum(dxi[a] * coords[a][1] for a in range(6))
                j20 = sum(dxi[a] * coords[a][2] for a in range(6))

                j01 = sum(deta[a] * coords[a][0] for a in range(6))
                j11 = sum(deta[a] * coords[a][1] for a in range(6))
                j21 = sum(deta[a] * coords[a][2] for a in range(6))

                j02 = sum(dzeta[a] * coords[a][0] for a in range(6))
                j12 = sum(dzeta[a] * coords[a][1] for a in range(6))
                j22 = sum(dzeta[a] * coords[a][2] for a in range(6))

                det_j = abs(
                    j00 * (j11 * j22 - j21 * j12)
                    - j10 * (j01 * j22 - j21 * j02)
                    + j20 * (j01 * j12 - j11 * j02)
                )
                wq = det_j / 6.0
                if wq <= 0.0:
                    continue
                total_vol += wq
                if v_vals is not None:
                    if ct in ("prism15", "prism18") and len(v_vals) >= 15:
                        nb15 = _prism15_basis(l0, l1, l2, zeta)
                        val = tuple(
                            sum((nb15[a] * v_vals[a][c] for a in range(15)), zero)
                            for c in range(vdim)
                        )
                    else:
                        val = tuple(
                            sum((nb[a] * v_vals[a][c] for a in range(6)), zero)
                            for c in range(vdim)
                        )
                else:
                    val = ds.values[e_idx]
                samples.append(QuadratureSample((px, py, pz), wq, ms_val, val))

        elif ct in ("pyramid5", "pyr5", "hex8"):
            subtets = _PYRAMID5_SUBTETS if ct in ("pyramid5", "pyr5") else _HEX8_SUBTETS
            for a0, a1, a2, a3 in subtets:
                c0, c1, c2, c3 = coords[a0], coords[a1], coords[a2], coords[a3]
                vol = abs(_tet4_signed_det(c0, c1, c2, c3)) / 6.0
                if vol <= 0.0:
                    continue
                total_vol += vol
                wq = 0.25 * vol
                sub_vals = (
                    (ds.values[v_ids[a0]], ds.values[v_ids[a1]], ds.values[v_ids[a2]], ds.values[v_ids[a3]])
                    if nodal_mode
                    else None
                )
                for l0, l1, l2, l3 in _TET4_GAUSS_BARY:
                    px = l0 * c0[0] + l1 * c1[0] + l2 * c2[0] + l3 * c3[0]
                    py = l0 * c0[1] + l1 * c1[1] + l2 * c2[1] + l3 * c3[1]
                    pz = l0 * c0[2] + l1 * c1[2] + l2 * c2[2] + l3 * c3[2]
                    if sub_vals is not None:
                        val = tuple(
                            l0 * sub_vals[0][c]
                            + l1 * sub_vals[1][c]
                            + l2 * sub_vals[2][c]
                            + l3 * sub_vals[3][c]
                            for c in range(vdim)
                        )
                    else:
                        val = ds.values[e_idx]
                    samples.append(QuadratureSample((px, py, pz), wq, ms_val, val))

    return samples, total_vol


class RegularGridSampler:
    """O(1) active-aware trilinear & boundary-distance sampler on a regular 3D grid."""

    def __init__(self, ds: Field3dDataset, interior_margin_cells: float) -> None:
        assert ds.grid_nodes is not None and ds.cell_size_m is not None and ds.origin_m is not None
        self.ds = ds
        self.nx, self.ny, self.nz = ds.grid_nodes
        self.dx, self.dy, self.dz = ds.cell_size_m
        self.ox, self.oy, self.oz = ds.origin_m
        self.xmax = self.ox + self.nx * self.dx
        self.ymax = self.oy + self.ny * self.dy
        self.zmax = self.oz + self.nz * self.dz
        self.values = ds.values
        self.active = ds.active_mask
        self.vdim = ds.valuedim
        self.zero = complex(0.0, 0.0) if ds.is_complex else 0.0
        self.cell_vol = self.dx * self.dy * self.dz
        self.active_volume = sum(1 for a in self.active if a) * self.cell_vol

        self.dist_m, self.h_ovf = _compute_grid_boundary_distances_and_hovf(
            self.active,
            ds.grid_nodes,
            ds.cell_size_m,
            interior_margin_cells,
        )
        self.margin_threshold_m = (
            (float(interior_margin_cells) + 1.0e-9) * self.h_ovf
            if interior_margin_cells > 0.0
            else -1.0
        )

    def containing_voxel(self, x: float, y: float, z: float) -> tuple[int, int, int] | None:
        eps_x = 1.0e-12 * self.dx
        eps_y = 1.0e-12 * self.dy
        eps_z = 1.0e-12 * self.dz
        if (
            x < self.ox - eps_x
            or x > self.xmax + eps_x
            or y < self.oy - eps_y
            or y > self.ymax + eps_y
            or z < self.oz - eps_z
            or z > self.zmax + eps_z
        ):
            return None
        ix = min(max(int((x - self.ox) / self.dx), 0), self.nx - 1)
        iy = min(max(int((y - self.oy) / self.dy), 0), self.ny - 1)
        iz = min(max(int((z - self.oz) / self.dz), 0), self.nz - 1)
        return (ix, iy, iz)

    def sample(self, x: float, y: float, z: float) -> tuple[tuple[Any, ...] | None, bool]:
        """Return (interpolated_value, is_interior) at world point (x, y, z), or (None, False) if inactive."""
        vox = self.containing_voxel(x, y, z)
        if vox is None:
            return None, False
        c_ix, c_iy, c_iz = vox
        c_flat = (c_iz * self.ny + c_iy) * self.nx + c_ix
        if not self.active[c_flat]:
            return None, False

        is_interior = self.dist_m[c_flat] > self.margin_threshold_m

        fx = (x - self.ox) / self.dx - 0.5
        fy = (y - self.oy) / self.dy - 0.5
        fz = (z - self.oz) / self.dz - 0.5

        i0 = min(max(math.floor(fx), 0), self.nx - 1)
        j0 = min(max(math.floor(fy), 0), self.ny - 1)
        k0 = min(max(math.floor(fz), 0), self.nz - 1)
        i1 = min(i0 + 1, self.nx - 1)
        j1 = min(j0 + 1, self.ny - 1)
        k1 = min(k0 + 1, self.nz - 1)

        tx = min(max(fx - i0, 0.0), 1.0)
        ty = min(max(fy - j0, 0.0), 1.0)
        tz = min(max(fz - k0, 0.0), 1.0)

        w_sum = 0.0
        acc = [self.zero for _ in range(self.vdim)]
        for dk, wk in ((k0, 1.0 - tz), (k1, tz)):
            if wk <= 0.0 and dk != k0:
                continue
            for dj, wj in ((j0, 1.0 - ty), (j1, ty)):
                if wj <= 0.0 and dj != j0:
                    continue
                wj_k = wk * wj
                row_base = (dk * self.ny + dj) * self.nx
                for di, wi in ((i0, 1.0 - tx), (i1, tx)):
                    if wi <= 0.0 and di != i0:
                        continue
                    w = wj_k * wi
                    if w <= 0.0:
                        continue
                    f_idx = row_base + di
                    if not self.active[f_idx]:
                        continue
                    v = self.values[f_idx]
                    w_sum += w
                    for c in range(self.vdim):
                        acc[c] = acc[c] + w * v[c]

        if w_sum <= 0.0:
            return self.values[c_flat], is_interior
        inv_w = 1.0 / w_sum
        return tuple(acc[c] * inv_w for c in range(self.vdim)), is_interior


class FemSpatialEvaluator:
    """Fast 3D uniform-bucket spatial evaluator for sampling FEM meshes at arbitrary points."""

    def __init__(self, ds: Field3dDataset) -> None:
        self.ds = ds
        self.nodal_mode = len(ds.values) == len(ds.nodes_m)
        self.vdim = ds.valuedim
        self.zero = complex(0.0, 0.0) if ds.is_complex else 0.0
        (self.xmin, self.ymin, self.zmin), (self.xmax, self.ymax, self.zmax) = ds.magnetic_bounds()
        self.lx = max(self.xmax - self.xmin, 1.0e-18)
        self.ly = max(self.ymax - self.ymin, 1.0e-18)
        self.lz = max(self.zmax - self.zmin, 1.0e-18)

        # Decompose magnetic elements into tets for fast exact barycentric lookup
        # Each entry: (v0_coord, inv_T_rows_3x3, elem_idx, sub_v_ids_or_tet10_ids, is_p2)
        self.tets: list[
            tuple[
                tuple[float, float, float],
                tuple[
                    tuple[float, float, float],
                    tuple[float, float, float],
                    tuple[float, float, float],
                ],
                int,
                tuple[int, ...],
                bool,
            ]
        ] = []
        self.total_volume = 0.0

        for e_idx, ct in enumerate(ds.cell_types):
            if ds.element_markers[e_idx] <= 0 or ds.element_ms[e_idx] <= 0.0:
                continue
            s = ds.cell_offsets[e_idx]
            e = ds.cell_offsets[e_idx + 1]
            v_ids = ds.cell_nodes[s:e]
            if ct in ("tet4", "tet10"):
                self._add_tet(e_idx, tuple(v_ids), is_p2=(ct == "tet10"))
            elif ct in ("prism6", "wedge6", "prism15", "prism18"):
                # 3-tet split of prism [0,1,2, 3,4,5]
                for a0, a1, a2, a3 in ((0, 1, 2, 3), (1, 2, 3, 4), (2, 3, 4, 5)):
                    self._add_tet(e_idx, (v_ids[a0], v_ids[a1], v_ids[a2], v_ids[a3]), is_p2=False)
            elif ct in ("pyramid5", "pyr5"):
                for a0, a1, a2, a3 in _PYRAMID5_SUBTETS:
                    self._add_tet(e_idx, (v_ids[a0], v_ids[a1], v_ids[a2], v_ids[a3]), is_p2=False)
            elif ct == "hex8":
                for a0, a1, a2, a3 in _HEX8_SUBTETS:
                    self._add_tet(e_idx, (v_ids[a0], v_ids[a1], v_ids[a2], v_ids[a3]), is_p2=False)

        n_tets = max(len(self.tets), 1)
        side = max(1, min(24, int(round(n_tets ** (1.0 / 3.0)))))
        self.bx = side
        self.by = side
        self.bz = max(1, min(side, int(round(side * (self.lz / max(self.lx, self.ly)))) or 1))
        self.buckets: list[list[int]] = [[] for _ in range(self.bx * self.by * self.bz)]

        for t_idx, (v0, _inv_t, _e_idx, sub_ids, _is_p2) in enumerate(self.tets):
            pts = [ds.nodes_m[sub_ids[k]] for k in range(4)]
            tx0 = min(p[0] for p in pts)
            tx1 = max(p[0] for p in pts)
            ty0 = min(p[1] for p in pts)
            ty1 = max(p[1] for p in pts)
            tz0 = min(p[2] for p in pts)
            tz1 = max(p[2] for p in pts)
            ix0 = self._b_ix(tx0)
            ix1 = self._b_ix(tx1)
            iy0 = self._b_iy(ty0)
            iy1 = self._b_iy(ty1)
            iz0 = self._b_iz(tz0)
            iz1 = self._b_iz(tz1)
            for kz in range(iz0, iz1 + 1):
                for ky in range(iy0, iy1 + 1):
                    for kx in range(ix0, ix1 + 1):
                        self.buckets[(kz * self.by + ky) * self.bx + kx].append(t_idx)

    def _b_ix(self, x: float) -> int:
        return min(max(int(((x - self.xmin) / self.lx) * self.bx), 0), self.bx - 1)

    def _b_iy(self, y: float) -> int:
        return min(max(int(((y - self.ymin) / self.ly) * self.by), 0), self.by - 1)

    def _b_iz(self, z: float) -> int:
        return min(max(int(((z - self.zmin) / self.lz) * self.bz), 0), self.bz - 1)

    def _add_tet(self, e_idx: int, sub_ids: tuple[int, ...], *, is_p2: bool) -> None:
        v0 = self.ds.nodes_m[sub_ids[0]]
        v1 = self.ds.nodes_m[sub_ids[1]]
        v2 = self.ds.nodes_m[sub_ids[2]]
        v3 = self.ds.nodes_m[sub_ids[3]]
        # Columns of T: [v1-v0, v2-v0, v3-v0]
        t00, t10, t20 = v1[0] - v0[0], v1[1] - v0[1], v1[2] - v0[2]
        t01, t11, t21 = v2[0] - v0[0], v2[1] - v0[1], v2[2] - v0[2]
        t02, t12, t22 = v3[0] - v0[0], v3[1] - v0[1], v3[2] - v0[2]
        det = (
            t00 * (t11 * t22 - t21 * t12)
            - t10 * (t01 * t22 - t21 * t02)
            + t20 * (t01 * t12 - t11 * t02)
        )
        if abs(det) <= 1.0e-36:
            return
        self.total_volume += abs(det) / 6.0
        inv_d = 1.0 / det
        r0 = (
            (t11 * t22 - t21 * t12) * inv_d,
            (t02 * t21 - t01 * t22) * inv_d,
            (t01 * t12 - t02 * t11) * inv_d,
        )
        r1 = (
            (t12 * t20 - t10 * t22) * inv_d,
            (t00 * t22 - t02 * t20) * inv_d,
            (t02 * t10 - t00 * t12) * inv_d,
        )
        r2 = (
            (t10 * t21 - t11 * t20) * inv_d,
            (t01 * t20 - t00 * t21) * inv_d,
            (t00 * t11 - t01 * t10) * inv_d,
        )
        self.tets.append((v0, (r0, r1, r2), e_idx, sub_ids, is_p2))

    def sample(self, x: float, y: float, z: float) -> tuple[Any, ...] | None:
        eps_x = 1.0e-9 * self.lx
        eps_y = 1.0e-9 * self.ly
        eps_z = 1.0e-9 * self.lz
        if (
            x < self.xmin - eps_x
            or x > self.xmax + eps_x
            or y < self.ymin - eps_y
            or y > self.ymax + eps_y
            or z < self.zmin - eps_z
            or z > self.zmax + eps_z
        ):
            return None
        b_idx = (self._b_iz(z) * self.by + self._b_iy(y)) * self.bx + self._b_ix(x)
        tol = -1.0e-7
        best_min_bary = -math.inf
        best_hit: tuple[int, tuple[float, float, float, float]] | None = None

        for t_idx in self.buckets[b_idx]:
            v0, (r0, r1, r2), e_idx, sub_ids, is_p2 = self.tets[t_idx]
            rx, ry, rz = x - v0[0], y - v0[1], z - v0[2]
            l1 = r0[0] * rx + r0[1] * ry + r0[2] * rz
            l2 = r1[0] * rx + r1[1] * ry + r1[2] * rz
            l3 = r2[0] * rx + r2[1] * ry + r2[2] * rz
            l0 = 1.0 - l1 - l2 - l3
            min_b = min(l0, l1, l2, l3)
            if min_b >= -1.0e-11:
                best_hit = (t_idx, (l0, l1, l2, l3))
                break
            if min_b >= tol and min_b > best_min_bary:
                best_min_bary = min_b
                best_hit = (t_idx, (l0, l1, l2, l3))

        if best_hit is None:
            return None
        t_idx, (l0, l1, l2, l3) = best_hit
        _v0, _inv_t, e_idx, sub_ids, is_p2 = self.tets[t_idx]
        if not self.nodal_mode:
            return self.ds.values[e_idx]
        if is_p2 and len(sub_ids) == 10:
            nb = _tet10_basis(l0, l1, l2, l3)
            return tuple(
                sum((nb[a] * self.ds.values[sub_ids[a]][c] for a in range(10)), self.zero)
                for c in range(self.vdim)
            )
        v_a = self.ds.values[sub_ids[0]]
        v_b = self.ds.values[sub_ids[1]]
        v_c = self.ds.values[sub_ids[2]]
        v_d = self.ds.values[sub_ids[3]]
        return tuple(
            l0 * v_a[c] + l1 * v_b[c] + l2 * v_c[c] + l3 * v_d[c]
            for c in range(self.vdim)
        )


def compute_skyrmion_charge_and_core(
    ds: Field3dDataset,
    *,
    interior_margin_cells: float = 2.0,
) -> tuple[float, tuple[float, float, float], str]:
    """Compute 2D topological charge Q = (1/Lz) * iiint (1/(4*pi)) m . (dm/dx x dm/dy) dV
    and core/wall centroid X_core inside the interior region Omega_int.

    Returns `(skyrmion_charge_q, core_centroid_m, core_mode)`.
    """
    if ds.is_complex or ds.valuedim != 3:
        (b0, b1) = ds.magnetic_bounds()
        return (
            0.0,
            (0.5 * (b0[0] + b1[0]), 0.5 * (b0[1] + b1[1]), 0.5 * (b0[2] + b1[2])),
            "bbox_center",
        )

    if ds.is_regular_grid():
        assert ds.grid_nodes is not None and ds.cell_size_m is not None and ds.origin_m is not None
        nx, ny, nz = ds.grid_nodes
        dx, dy, dz = ds.cell_size_m
        ox, oy, oz = ds.origin_m
        vals = ds.values
        active = ds.active_mask
        dist_m, h_ovf = _compute_grid_boundary_distances_and_hovf(
            active, ds.grid_nodes, ds.cell_size_m, interior_margin_cells
        )
        thresh = (float(interior_margin_cells) + 1.0e-9) * h_ovf if interior_margin_cells > 0.0 else -1.0

        inv_4pi = 1.0 / (4.0 * math.pi)
        q_slice_sums: list[float] = []

        # Collect interior weights for centroid detection
        q_cx = q_cy = q_cz = q_wsum = 0.0
        mz_cx = mz_cy = mz_cz = mz_wsum = 0.0
        gr_cx = gr_cy = gr_cz = gr_wsum = 0.0
        mz_min_int = math.inf
        mz_max_int = -math.inf

        has_any_interior = any(
            active[i] and dist_m[i] > thresh for i in range(nx * ny * nz)
        )

        for iz in range(nz):
            z = oz + (iz + 0.5) * dz
            z_base = iz * ny * nx
            q_z = 0.0
            slice_active = False
            for iy in range(ny):
                y = oy + (iy + 0.5) * dy
                row_base = z_base + iy * nx
                for ix in range(nx):
                    idx = row_base + ix
                    if not active[idx]:
                        continue
                    slice_active = True
                    x = ox + (ix + 0.5) * dx
                    m0 = vals[idx]

                    # Active-aware d/dx
                    has_xm = ix > 0 and active[idx - 1]
                    has_xp = ix + 1 < nx and active[idx + 1]
                    if has_xm and has_xp:
                        vp, vm = vals[idx + 1], vals[idx - 1]
                        inv_2dx = 0.5 / dx
                        dmx = ((vp[0] - vm[0]) * inv_2dx, (vp[1] - vm[1]) * inv_2dx, (vp[2] - vm[2]) * inv_2dx)
                    elif has_xp:
                        vp = vals[idx + 1]
                        dmx = ((vp[0] - m0[0]) / dx, (vp[1] - m0[1]) / dx, (vp[2] - m0[2]) / dx)
                    elif has_xm:
                        vm = vals[idx - 1]
                        dmx = ((m0[0] - vm[0]) / dx, (m0[1] - vm[1]) / dx, (m0[2] - vm[2]) / dx)
                    else:
                        dmx = (0.0, 0.0, 0.0)

                    # Active-aware d/dy
                    has_ym = iy > 0 and active[idx - nx]
                    has_yp = iy + 1 < ny and active[idx + nx]
                    if has_ym and has_yp:
                        vp, vm = vals[idx + nx], vals[idx - nx]
                        inv_2dy = 0.5 / dy
                        dmy = ((vp[0] - vm[0]) * inv_2dy, (vp[1] - vm[1]) * inv_2dy, (vp[2] - vm[2]) * inv_2dy)
                    elif has_yp:
                        vp = vals[idx + nx]
                        dmy = ((vp[0] - m0[0]) / dy, (vp[1] - m0[1]) / dy, (vp[2] - m0[2]) / dy)
                    elif has_ym:
                        vm = vals[idx - nx]
                        dmy = ((m0[0] - vm[0]) / dy, (m0[1] - vm[1]) / dy, (m0[2] - vm[2]) / dy)
                    else:
                        dmy = (0.0, 0.0, 0.0)

                    cx_v = dmx[1] * dmy[2] - dmx[2] * dmy[1]
                    cy_v = dmx[2] * dmy[0] - dmx[0] * dmy[2]
                    cz_v = dmx[0] * dmy[1] - dmx[1] * dmy[0]
                    q_dens = inv_4pi * (m0[0] * cx_v + m0[1] * cy_v + m0[2] * cz_v)
                    q_z += q_dens * dx * dy

                    in_int = (dist_m[idx] > thresh) if has_any_interior else True
                    if in_int:
                        mz_val = m0[2]
                        if mz_val < mz_min_int:
                            mz_min_int = mz_val
                        if mz_val > mz_max_int:
                            mz_max_int = mz_val

                        wq_abs = abs(q_dens) * dx * dy * dz
                        q_wsum += wq_abs
                        q_cx += wq_abs * x
                        q_cy += wq_abs * y
                        q_cz += wq_abs * z

                        wmz = (max(0.0, 1.0 - mz_val * mz_val) ** 4) * dx * dy * dz
                        mz_wsum += wmz
                        mz_cx += wmz * x
                        mz_cy += wmz * y
                        mz_cz += wmz * z

                        g2 = (
                            dmx[0] * dmx[0]
                            + dmx[1] * dmx[1]
                            + dmx[2] * dmx[2]
                            + dmy[0] * dmy[0]
                            + dmy[1] * dmy[1]
                            + dmy[2] * dmy[2]
                        )
                        wgr = (g2 * g2) * dx * dy * dz
                        gr_wsum += wgr
                        gr_cx += wgr * x
                        gr_cy += wgr * y
                        gr_cz += wgr * z

            if slice_active:
                q_slice_sums.append(q_z)

        q_total = (sum(q_slice_sums) / len(q_slice_sums)) if q_slice_sums else 0.0
        if abs(q_total) > 0.25 and q_wsum > 1.0e-30:
            return q_total, (q_cx / q_wsum, q_cy / q_wsum, q_cz / q_wsum), "skyrmion_charge"
        if mz_min_int < -0.25 and mz_max_int > 0.25 and mz_wsum > 1.0e-36:
            return q_total, (mz_cx / mz_wsum, mz_cy / mz_wsum, mz_cz / mz_wsum), "domain_wall_mz0"
        if gr_wsum > 1.0e-36:
            return q_total, (gr_cx / gr_wsum, gr_cy / gr_wsum, gr_cz / gr_wsum), "gradient_core"
        (b0, b1) = ds.magnetic_bounds()
        return (
            q_total,
            (0.5 * (b0[0] + b1[0]), 0.5 * (b0[1] + b1[1]), 0.5 * (b0[2] + b1[2])),
            "bbox_center",
        )

    if ds.kind == "fem":
        (b0, b1) = ds.magnetic_bounds()
        lz = max(b1[2] - b0[2], 1.0e-18)
        nodal_mode = len(ds.values) == len(ds.nodes_m)
        inv_4pi = 1.0 / (4.0 * math.pi)
        q_vol_int = 0.0
        q_cx = q_cy = q_cz = q_wsum = 0.0
        mz_cx = mz_cy = mz_cz = mz_wsum = 0.0
        mz_min = math.inf
        mz_max = -math.inf

        def accum_tet(i0: int, i1: int, i2: int, i3: int) -> None:
            nonlocal q_vol_int, q_cx, q_cy, q_cz, q_wsum, mz_cx, mz_cy, mz_cz, mz_wsum, mz_min, mz_max
            v0, v1, v2, v3 = ds.nodes_m[i0], ds.nodes_m[i1], ds.nodes_m[i2], ds.nodes_m[i3]
            t00, t10, t20 = v1[0] - v0[0], v1[1] - v0[1], v1[2] - v0[2]
            t01, t11, t21 = v2[0] - v0[0], v2[1] - v0[1], v2[2] - v0[2]
            t02, t12, t22 = v3[0] - v0[0], v3[1] - v0[1], v3[2] - v0[2]
            det = (
                t00 * (t11 * t22 - t21 * t12)
                - t10 * (t01 * t22 - t21 * t02)
                + t20 * (t01 * t12 - t11 * t02)
            )
            vol = abs(det) / 6.0
            if vol <= 1.0e-36 or not nodal_mode:
                return
            inv_d = 1.0 / det
            # Rows of T^{-1} give gradients of (l1, l2, l3); grad(l0) = -grad(l1+l2+l3)
            g1x, g1y = (t11 * t22 - t21 * t12) * inv_d, (t02 * t21 - t01 * t22) * inv_d
            g2x, g2y = (t12 * t20 - t10 * t22) * inv_d, (t00 * t22 - t02 * t20) * inv_d
            g3x, g3y = (t10 * t21 - t11 * t20) * inv_d, (t01 * t20 - t00 * t21) * inv_d
            g0x, g0y = -(g1x + g2x + g3x), -(g1y + g2y + g3y)

            m_a, m_b, m_c, m_d = ds.values[i0], ds.values[i1], ds.values[i2], ds.values[i3]
            dmx = tuple(g0x * m_a[c] + g1x * m_b[c] + g2x * m_c[c] + g3x * m_d[c] for c in range(3))
            dmy = tuple(g0y * m_a[c] + g1y * m_b[c] + g2y * m_c[c] + g3y * m_d[c] for c in range(3))
            cx_v = dmx[1] * dmy[2] - dmx[2] * dmy[1]
            cy_v = dmx[2] * dmy[0] - dmx[0] * dmy[2]
            cz_v = dmx[0] * dmy[1] - dmx[1] * dmy[0]

            wq = 0.25 * vol
            for l0, l1, l2, l3 in _TET4_GAUSS_BARY:
                px = l0 * v0[0] + l1 * v1[0] + l2 * v2[0] + l3 * v3[0]
                py = l0 * v0[1] + l1 * v1[1] + l2 * v2[1] + l3 * v3[1]
                pz = l0 * v0[2] + l1 * v1[2] + l2 * v2[2] + l3 * v3[2]
                mx_q = l0 * m_a[0] + l1 * m_b[0] + l2 * m_c[0] + l3 * m_d[0]
                my_q = l0 * m_a[1] + l1 * m_b[1] + l2 * m_c[1] + l3 * m_d[1]
                mz_q = l0 * m_a[2] + l1 * m_b[2] + l2 * m_c[2] + l3 * m_d[2]
                q_dens = inv_4pi * (mx_q * cx_v + my_q * cy_v + mz_q * cz_v)
                q_vol_int += q_dens * wq

                wq_abs = abs(q_dens) * wq
                q_wsum += wq_abs
                q_cx += wq_abs * px
                q_cy += wq_abs * py
                q_cz += wq_abs * pz

                mz_min = min(mz_min, mz_q)
                mz_max = max(mz_max, mz_q)
                wmz = (max(0.0, 1.0 - mz_q * mz_q) ** 4) * wq
                mz_wsum += wmz
                mz_cx += wmz * px
                mz_cy += wmz * py
                mz_cz += wmz * pz

        for e_idx, ct in enumerate(ds.cell_types):
            if ds.element_markers[e_idx] <= 0 or ds.element_ms[e_idx] <= 0.0:
                continue
            s = ds.cell_offsets[e_idx]
            e = ds.cell_offsets[e_idx + 1]
            v_ids = ds.cell_nodes[s:e]
            if ct in ("tet4", "tet10"):
                accum_tet(v_ids[0], v_ids[1], v_ids[2], v_ids[3])
            elif ct in ("prism6", "wedge6", "prism15", "prism18"):
                for a0, a1, a2, a3 in ((0, 1, 2, 3), (1, 2, 3, 4), (2, 3, 4, 5)):
                    accum_tet(v_ids[a0], v_ids[a1], v_ids[a2], v_ids[a3])
            elif ct in ("pyramid5", "pyr5"):
                for a0, a1, a2, a3 in _PYRAMID5_SUBTETS:
                    accum_tet(v_ids[a0], v_ids[a1], v_ids[a2], v_ids[a3])
            elif ct == "hex8":
                for a0, a1, a2, a3 in _HEX8_SUBTETS:
                    accum_tet(v_ids[a0], v_ids[a1], v_ids[a2], v_ids[a3])

        q_total = q_vol_int / lz
        if abs(q_total) > 0.25 and q_wsum > 1.0e-30:
            return q_total, (q_cx / q_wsum, q_cy / q_wsum, q_cz / q_wsum), "skyrmion_charge"
        if mz_min < -0.25 and mz_max > 0.25 and mz_wsum > 1.0e-36:
            return q_total, (mz_cx / mz_wsum, mz_cy / mz_wsum, mz_cz / mz_wsum), "domain_wall_mz0"
        return (
            q_total,
            (0.5 * (b0[0] + b1[0]), 0.5 * (b0[1] + b1[1]), 0.5 * (b0[2] + b1[2])),
            "bbox_center",
        )

    (b0, b1) = ds.magnetic_bounds()
    return (
        0.0,
        (0.5 * (b0[0] + b1[0]), 0.5 * (b0[1] + b1[1]), 0.5 * (b0[2] + b1[2])),
        "bbox_center",
    )


def _refine_collective_shift_gauss_newton(
    cand_int_pts: Sequence[tuple[tuple[float, float, float], float, tuple[Any, ...]]],
    ref_sampler: RegularGridSampler,
    delta_c: tuple[float, float, float],
    seed_shift: tuple[float, float, float],
) -> tuple[float, float, float]:
    """Sub-voxel Gauss-Newton translation refinement on Omega_int starting from centroid seed."""
    if not cand_int_pts:
        return seed_shift

    sx, sy, sz = seed_shift
    hx = 0.25 * ref_sampler.dx
    hy = 0.25 * ref_sampler.dy
    hz = 0.25 * ref_sampler.dz
    enable_z = ref_sampler.nz > 2
    vdim = ref_sampler.vdim
    max_step = 2.5 * max(ref_sampler.dx, ref_sampler.dy)

    for _it in range(4):
        ata00 = ata01 = ata02 = ata11 = ata12 = ata22 = 0.0
        atb0 = atb1 = atb2 = 0.0
        valid_count = 0

        for (px, py, pz), w, u_cand in cand_int_pts:
            rx = px + delta_c[0] - sx
            ry = py + delta_c[1] - sy
            rz = pz + delta_c[2] - sz
            u_ref, is_int = ref_sampler.sample(rx, ry, rz)
            if u_ref is None or not is_int:
                continue
            ux_p, _ = ref_sampler.sample(rx + hx, ry, rz)
            ux_m, _ = ref_sampler.sample(rx - hx, ry, rz)
            uy_p, _ = ref_sampler.sample(rx, ry + hy, rz)
            uy_m, _ = ref_sampler.sample(rx, ry - hy, rz)
            if ux_p is None or ux_m is None or uy_p is None or uy_m is None:
                continue
            du_dx = tuple((ux_p[c] - ux_m[c]) / (2.0 * hx) for c in range(vdim))
            du_dy = tuple((uy_p[c] - uy_m[c]) / (2.0 * hy) for c in range(vdim))
            if enable_z:
                uz_p, _ = ref_sampler.sample(rx, ry, rz + hz)
                uz_m, _ = ref_sampler.sample(rx, ry, rz - hz)
                du_dz = (
                    tuple((uz_p[c] - uz_m[c]) / (2.0 * hz) for c in range(vdim))
                    if (uz_p is not None and uz_m is not None)
                    else (0.0,) * vdim
                )
            else:
                du_dz = (0.0,) * vdim

            # Residual: u_ref(x_ref - ds_delta) - u_cand ~ u_ref - du/dx * ds_delta - u_cand => J = du/dx, r = u_ref - u_cand
            valid_count += 1
            for c in range(vdim):
                jx, jy, jz = float(du_dx[c]), float(du_dy[c]), float(du_dz[c])
                rc = float(u_ref[c]) - float(u_cand[c])
                ata00 += w * jx * jx
                ata01 += w * jx * jy
                ata02 += w * jx * jz
                ata11 += w * jy * jy
                ata12 += w * jy * jz
                ata22 += w * jz * jz
                atb0 += w * jx * rc
                atb1 += w * jy * rc
                atb2 += w * jz * rc

        if valid_count < 4:
            break
        trace = ata00 + ata11 + ata22
        if trace <= 1.0e-30:
            break

        # Tychonoff-regularized 2D / 3D normal system so invariant directions get 0 update
        reg = 1.0e-4 * trace
        a00 = ata00 + reg
        a11 = ata11 + reg
        det2 = a00 * a11 - ata01 * ata01
        if det2 <= 1.0e-60:
            break
        dsx = (a11 * atb0 - ata01 * atb1) / det2 if ata00 > 1.0e-3 * trace else 0.0
        dsy = (a00 * atb1 - ata01 * atb0) / det2 if ata11 > 1.0e-3 * trace else 0.0
        dsz = (atb2 / (ata22 + reg)) if (enable_z and ata22 > 1.0e-3 * trace) else 0.0

        step_norm = math.sqrt(dsx * dsx + dsy * dsy + dsz * dsz)
        if step_norm > max_step:
            scale = max_step / step_norm
            dsx *= scale
            dsy *= scale
            dsz *= scale

        sx += dsx
        sy += dsy
        sz += dsz
        if step_norm < 1.0e-13:
            break

    return (sx, sy, sz)


# ============================================================================
# Exact Multi-Resolution Voxel-Intersection Pair Sampling (`FDM <-> OVF`)
# ============================================================================


def _compute_1d_box_overlaps(
    n_a: int,
    orig_a: float,
    step_a: float,
    n_b: int,
    orig_b: float,
    step_b: float,
) -> list[list[tuple[int, float]]]:
    """For each cell i in grid A, list `(j_in_B, overlap_length_m)` with positive overlap."""
    overlaps: list[list[tuple[int, float]]] = []
    eps = 1.0e-15 * min(step_a, step_b)
    for i in range(n_a):
        a0 = orig_a + i * step_a
        a1 = a0 + step_a
        j_start = max(0, int(math.floor((a0 - orig_b) / step_b)))
        j_end = min(n_b - 1, int(math.floor((a1 - orig_b) / step_b)))
        row: list[tuple[int, float]] = []
        for j in range(j_start, j_end + 1):
            b0 = orig_b + j * step_b
            b1 = b0 + step_b
            ov = min(a1, b1) - max(a0, b0)
            if ov > eps:
                row.append((j, ov))
        overlaps.append(row)
    return overlaps


@dataclass(frozen=True)
class PairedSample:
    cand_val: tuple[Any, ...]
    ref_val: tuple[Any, ...]
    weight_m3: float
    ms_weight: float
    is_interior: bool
    pos_ref_m: tuple[float, float, float]


def _pair_regular_grids_exact(
    cand: Field3dDataset,
    ref: Field3dDataset,
    *,
    delta_c: tuple[float, float, float],
    shift_m: tuple[float, float, float],
    interior_margin_cells: float,
) -> tuple[list[PairedSample], float]:
    """Pair two regular grids via fast 1-to-1 matching, exact 3D voxel-intersection volume
    averaging (multi-resolution), or active-aware trilinear sampling (fractional shift).
    """
    assert cand.grid_nodes is not None and cand.cell_size_m is not None and cand.origin_m is not None
    assert ref.grid_nodes is not None and ref.cell_size_m is not None and ref.origin_m is not None

    cnx, cny, cnz = cand.grid_nodes
    cdx, cdy, cdz = cand.cell_size_m
    cox = cand.origin_m[0] + delta_c[0] - shift_m[0]
    coy = cand.origin_m[1] + delta_c[1] - shift_m[1]
    coz = cand.origin_m[2] + delta_c[2] - shift_m[2]

    rnx, rny, rnz = ref.grid_nodes
    rdx, rdy, rdz = ref.cell_size_m
    rox, roy, roz = ref.origin_m

    cand_cell_vol = cdx * cdy * cdz
    ref_cell_vol = rdx * rdy * rdz
    cand_active_vol = sum(1 for a in cand.active_mask if a) * cand_cell_vol
    ref_active_vol = sum(1 for a in ref.active_mask if a) * ref_cell_vol

    has_shift = (abs(shift_m[0]) + abs(shift_m[1]) + abs(shift_m[2])) > 1.0e-18
    same_grid = (
        not has_shift
        and cand.grid_nodes == ref.grid_nodes
        and abs(cdx - rdx) <= 1.0e-15
        and abs(cdy - rdy) <= 1.0e-15
        and abs(cdz - rdz) <= 1.0e-15
        and abs(cox - rox) <= 1.0e-13
        and abs(coy - roy) <= 1.0e-13
        and abs(coz - roz) <= 1.0e-13
    )

    ref_dist_m, ref_hovf = _compute_grid_boundary_distances_and_hovf(
        ref.active_mask, ref.grid_nodes, ref.cell_size_m, interior_margin_cells
    )
    ref_thresh = (float(interior_margin_cells) + 1.0e-9) * ref_hovf if interior_margin_cells > 0.0 else -1.0

    # Path 1: Identical aligned grids -> direct 1-to-1 voxel comparison
    if same_grid:
        pairs: list[PairedSample] = []
        ov_vol = 0.0
        idx = 0
        for iz in range(rnz):
            z = roz + (iz + 0.5) * rdz
            for iy in range(rny):
                y = roy + (iy + 0.5) * rdy
                for ix in range(rnx):
                    if cand.active_mask[idx] and ref.active_mask[idx]:
                        x = rox + (ix + 0.5) * rdx
                        ms_val = cand.ms_values[idx] if cand.ms_values is not None else 1.0
                        ov_vol += ref_cell_vol
                        pairs.append(
                            PairedSample(
                                cand_val=cand.values[idx],
                                ref_val=ref.values[idx],
                                weight_m3=ref_cell_vol,
                                ms_weight=ref_cell_vol * ms_val,
                                is_interior=(ref_dist_m[idx] > ref_thresh),
                                pos_ref_m=(x, y, z),
                            )
                        )
                    idx += 1
        union_vol = cand_active_vol + ref_active_vol - ov_vol
        iou = (ov_vol / union_vol) if union_vol > 0.0 else 0.0
        return pairs, min(1.0, max(0.0, iou))

    # Path 2: Fractional collective shift -> active-aware trilinear sampling with dual interior guard
    if has_shift:
        cand_dist_m, cand_hovf = _compute_grid_boundary_distances_and_hovf(
            cand.active_mask, cand.grid_nodes, cand.cell_size_m, interior_margin_cells
        )
        cand_thresh = (
            (float(interior_margin_cells) + 1.0e-9) * cand_hovf if interior_margin_cells > 0.0 else -1.0
        )
        ref_sampler = RegularGridSampler(ref, interior_margin_cells)
        pairs = []
        ov_vol = 0.0
        idx = 0
        for iz in range(cnz):
            zc = cand.origin_m[2] + (iz + 0.5) * cdz
            for iy in range(cny):
                yc = cand.origin_m[1] + (iy + 0.5) * cdy
                for ix in range(cnx):
                    if cand.active_mask[idx]:
                        xc = cand.origin_m[0] + (ix + 0.5) * cdx
                        xr = xc + delta_c[0] - shift_m[0]
                        yr = yc + delta_c[1] - shift_m[1]
                        zr = zc + delta_c[2] - shift_m[2]
                        u_ref, ref_is_int = ref_sampler.sample(xr, yr, zr)
                        if u_ref is not None:
                            ov_vol += cand_cell_vol
                            cand_is_int = cand_dist_m[idx] > cand_thresh
                            ms_val = cand.ms_values[idx] if cand.ms_values is not None else 1.0
                            pairs.append(
                                PairedSample(
                                    cand_val=cand.values[idx],
                                    ref_val=u_ref,
                                    weight_m3=cand_cell_vol,
                                    ms_weight=cand_cell_vol * ms_val,
                                    is_interior=(cand_is_int and ref_is_int),
                                    pos_ref_m=(xr, yr, zr),
                                )
                            )
                    idx += 1
        ov_capped = min(ov_vol, cand_active_vol, ref_active_vol)
        union_vol = cand_active_vol + ref_active_vol - ov_capped
        iou = (ov_capped / union_vol) if union_vol > 0.0 else 0.0
        return pairs, min(1.0, max(0.0, iou))

    # Path 3: Multi-resolution unshifted grids -> exact 3D voxel-intersection volume averaging
    # Project finer grid onto coarser grid cells C_I: (1/|C_I|) int_{C_I} u_fine(x) dV
    vdim = cand.valuedim
    zero = complex(0.0, 0.0) if cand.is_complex else 0.0
    pairs = []
    ov_vol = 0.0

    if cand_cell_vol < ref_cell_vol:
        # Candidate is fine, Reference is coarse -> average candidate over each coarse reference cell
        ov_x = _compute_1d_box_overlaps(rnx, rox, rdx, cnx, cox, cdx)
        ov_y = _compute_1d_box_overlaps(rny, roy, rdy, cny, coy, cdy)
        ov_z = _compute_1d_box_overlaps(rnz, roz, rdz, cnz, coz, cdz)
        r_idx = 0
        for rz in range(rnz):
            zr = roz + (rz + 0.5) * rdz
            z_list = ov_z[rz]
            for ry in range(rny):
                yr = roy + (ry + 0.5) * rdy
                y_list = ov_y[ry]
                for rx in range(rnx):
                    if ref.active_mask[r_idx]:
                        xr = rox + (rx + 0.5) * rdx
                        x_list = ov_x[rx]
                        w_cell = 0.0
                        ms_cell = 0.0
                        acc = [zero for _ in range(vdim)]
                        for cz_i, lz_ov in z_list:
                            cz_base = cz_i * cny * cnx
                            for cy_i, ly_ov in y_list:
                                lzy = lz_ov * ly_ov
                                cy_base = cz_base + cy_i * cnx
                                for cx_i, lx_ov in x_list:
                                    c_flat = cy_base + cx_i
                                    if not cand.active_mask[c_flat]:
                                        continue
                                    sub_v = lzy * lx_ov
                                    w_cell += sub_v
                                    c_ms = cand.ms_values[c_flat] if cand.ms_values is not None else 1.0
                                    ms_cell += sub_v * c_ms
                                    cv = cand.values[c_flat]
                                    for c in range(vdim):
                                        acc[c] = acc[c] + sub_v * cv[c]
                        if w_cell > 0.0:
                            ov_vol += w_cell
                            inv_w = 1.0 / w_cell
                            avg_cand = tuple(acc[c] * inv_w for c in range(vdim))
                            pairs.append(
                                PairedSample(
                                    cand_val=avg_cand,
                                    ref_val=ref.values[r_idx],
                                    weight_m3=w_cell,
                                    ms_weight=ms_cell,
                                    is_interior=(ref_dist_m[r_idx] > ref_thresh),
                                    pos_ref_m=(xr, yr, zr),
                                )
                            )
                    r_idx += 1
    else:
        # Candidate is coarse (or anisotropic equal volume), Reference is fine -> average reference over each candidate cell
        cand_dist_m, cand_hovf = _compute_grid_boundary_distances_and_hovf(
            cand.active_mask, cand.grid_nodes, cand.cell_size_m, interior_margin_cells
        )
        cand_thresh = (
            (float(interior_margin_cells) + 1.0e-9) * cand_hovf if interior_margin_cells > 0.0 else -1.0
        )
        ov_x = _compute_1d_box_overlaps(cnx, cox, cdx, rnx, rox, rdx)
        ov_y = _compute_1d_box_overlaps(cny, coy, cdy, rny, roy, rdy)
        ov_z = _compute_1d_box_overlaps(cnz, coz, cdz, rnz, roz, rdz)
        c_idx = 0
        for cz_i in range(cnz):
            zr = coz + (cz_i + 0.5) * cdz
            z_list = ov_z[cz_i]
            for cy_i in range(cny):
                yr = coy + (cy_i + 0.5) * cdy
                y_list = ov_y[cy_i]
                for cx_i in range(cnx):
                    if cand.active_mask[c_idx]:
                        xr = cox + (cx_i + 0.5) * cdx
                        x_list = ov_x[cx_i]
                        w_cell = 0.0
                        all_ref_int = True
                        acc = [zero for _ in range(vdim)]
                        for rz_i, lz_ov in z_list:
                            rz_base = rz_i * rny * rnx
                            for ry_i, ly_ov in y_list:
                                lzy = lz_ov * ly_ov
                                ry_base = rz_base + ry_i * rnx
                                for rx_i, lx_ov in x_list:
                                    r_flat = ry_base + rx_i
                                    if not ref.active_mask[r_flat]:
                                        continue
                                    if ref_dist_m[r_flat] <= ref_thresh:
                                        all_ref_int = False
                                    sub_v = lzy * lx_ov
                                    w_cell += sub_v
                                    rv = ref.values[r_flat]
                                    for c in range(vdim):
                                        acc[c] = acc[c] + sub_v * rv[c]
                        if w_cell > 0.0:
                            ov_vol += w_cell
                            inv_w = 1.0 / w_cell
                            avg_ref = tuple(acc[c] * inv_w for c in range(vdim))
                            c_ms = cand.ms_values[c_idx] if cand.ms_values is not None else 1.0
                            pairs.append(
                                PairedSample(
                                    cand_val=cand.values[c_idx],
                                    ref_val=avg_ref,
                                    weight_m3=w_cell,
                                    ms_weight=w_cell * c_ms,
                                    is_interior=(cand_dist_m[c_idx] > cand_thresh and all_ref_int),
                                    pos_ref_m=(xr, yr, zr),
                                )
                            )
                    c_idx += 1

    ov_capped = min(ov_vol, cand_active_vol, ref_active_vol)
    union_vol = cand_active_vol + ref_active_vol - ov_capped
    iou = (ov_capped / union_vol) if union_vol > 0.0 else 0.0
    return pairs, min(1.0, max(0.0, iou))


def _build_paired_samples(
    candidate: Field3dDataset,
    reference: Field3dDataset,
    *,
    delta_c: tuple[float, float, float],
    shift_m: tuple[float, float, float],
    interior_margin_cells: float,
) -> tuple[list[PairedSample], float]:
    """Build paired (candidate, reference) weighted quadrature/voxel samples and overlap IoU."""
    if candidate.is_regular_grid() and reference.is_regular_grid():
        return _pair_regular_grids_exact(
            candidate,
            reference,
            delta_c=delta_c,
            shift_m=shift_m,
            interior_margin_cells=interior_margin_cells,
        )

    if candidate.kind == "fem" and reference.is_regular_grid():
        quad_pts, cand_vol = _build_fem_quadrature_samples(candidate)
        ref_sampler = RegularGridSampler(reference, interior_margin_cells)
        pairs: list[PairedSample] = []
        ov_vol = 0.0
        for qp in quad_pts:
            xr = qp.pos_m[0] + delta_c[0] - shift_m[0]
            yr = qp.pos_m[1] + delta_c[1] - shift_m[1]
            zr = qp.pos_m[2] + delta_c[2] - shift_m[2]
            u_ref, is_int = ref_sampler.sample(xr, yr, zr)
            if u_ref is None:
                continue
            ov_vol += qp.weight_m3
            pairs.append(
                PairedSample(
                    cand_val=qp.value,
                    ref_val=u_ref,
                    weight_m3=qp.weight_m3,
                    ms_weight=qp.weight_m3 * qp.ms,
                    is_interior=is_int,
                    pos_ref_m=(xr, yr, zr),
                )
            )
        ov_capped = min(ov_vol, cand_vol, ref_sampler.active_volume)
        union_vol = cand_vol + ref_sampler.active_volume - ov_capped
        iou = (ov_capped / union_vol) if union_vol > 0.0 else 0.0
        return pairs, min(1.0, max(0.0, iou))

    if candidate.kind == "fdm_multilayer" and reference.is_regular_grid():
        ref_sampler = RegularGridSampler(reference, interior_margin_cells)
        pairs = []
        cand_vol = 0.0
        ov_vol = 0.0
        for layer in candidate.layers:
            lnx, lny, lnz = layer.grid_nodes
            ldx, ldy, ldz = layer.cell_size_m
            lox, loy, loz = layer.origin_m
            cvol = ldx * ldy * ldz
            ldist, lhovf = _compute_grid_boundary_distances_and_hovf(
                layer.active_mask, layer.grid_nodes, layer.cell_size_m, interior_margin_cells
            )
            lthresh = (
                (float(interior_margin_cells) + 1.0e-9) * lhovf if interior_margin_cells > 0.0 else -1.0
            )
            idx = 0
            for iz in range(lnz):
                zc = loz + (iz + 0.5) * ldz
                for iy in range(lny):
                    yc = loy + (iy + 0.5) * ldy
                    for ix in range(lnx):
                        if layer.active_mask[idx]:
                            cand_vol += cvol
                            xc = lox + (ix + 0.5) * ldx
                            xr = xc + delta_c[0] - shift_m[0]
                            yr = yc + delta_c[1] - shift_m[1]
                            zr = zc + delta_c[2] - shift_m[2]
                            u_ref, r_int = ref_sampler.sample(xr, yr, zr)
                            if u_ref is not None:
                                ov_vol += cvol
                                c_ms = layer.ms_values[idx] if layer.ms_values is not None else 1.0
                                pairs.append(
                                    PairedSample(
                                        cand_val=layer.values[idx],
                                        ref_val=u_ref,
                                        weight_m3=cvol,
                                        ms_weight=cvol * c_ms,
                                        is_interior=(ldist[idx] > lthresh and r_int),
                                        pos_ref_m=(xr, yr, zr),
                                    )
                                )
                        idx += 1
        ov_capped = min(ov_vol, cand_vol, ref_sampler.active_volume)
        union_vol = cand_vol + ref_sampler.active_volume - ov_capped
        iou = (ov_capped / union_vol) if union_vol > 0.0 else 0.0
        return pairs, min(1.0, max(0.0, iou))

    if reference.kind == "fem":
        # FEM reference (e.g. baseline_variant FEM_CPU vs candidate FEM_GPU or FDM)
        ref_eval = FemSpatialEvaluator(reference)
        (rb0, rb1) = reference.magnetic_bounds()
        rlx, rly, rlz = rb1[0] - rb0[0], rb1[1] - rb0[1], rb1[2] - rb0[2]
        h_est = (ref_eval.total_volume / max(1, len(ref_eval.tets))) ** (1.0 / 3.0)
        margin_m = max(0.0, float(interior_margin_cells)) * h_est

        def is_inside_fem_margin(px: float, py: float, pz: float) -> bool:
            dx_b = min(px - rb0[0], rb1[0] - px) if rlx > 2.0 * margin_m else math.inf
            dy_b = min(py - rb0[1], rb1[1] - py) if rly > 2.0 * margin_m else math.inf
            dz_b = min(pz - rb0[2], rb1[2] - pz) if rlz > 2.0 * margin_m else math.inf
            return min(dx_b, dy_b, dz_b) > margin_m

        if candidate.kind == "fem":
            quad_pts, cand_vol = _build_fem_quadrature_samples(candidate)
        elif candidate.kind == "fdm_multilayer" and candidate.layers:
            quad_pts = []
            cand_vol = 0.0
            for layer in candidate.layers:
                lnx, lny, lnz = layer.grid_nodes
                ldx, ldy, ldz = layer.cell_size_m
                lox, loy, loz = layer.origin_m
                cvol = ldx * ldy * ldz
                idx = 0
                for iz in range(lnz):
                    zc = loz + (iz + 0.5) * ldz
                    for iy in range(lny):
                        yc = loy + (iy + 0.5) * ldy
                        for ix in range(lnx):
                            if layer.active_mask[idx]:
                                cand_vol += cvol
                                xc = lox + (ix + 0.5) * ldx
                                c_ms = layer.ms_values[idx] if layer.ms_values is not None else 1.0
                                quad_pts.append(QuadratureSample((xc, yc, zc), cvol, c_ms, layer.values[idx]))
                            idx += 1
        else:
            assert candidate.grid_nodes is not None and candidate.cell_size_m is not None and candidate.origin_m is not None
            cnx, cny, cnz = candidate.grid_nodes
            cdx, cdy, cdz = candidate.cell_size_m
            cox, coy, coz = candidate.origin_m
            cvol = cdx * cdy * cdz
            quad_pts = []
            cand_vol = 0.0
            idx = 0
            for iz in range(cnz):
                zc = coz + (iz + 0.5) * cdz
                for iy in range(cny):
                    yc = coy + (iy + 0.5) * cdy
                    for ix in range(cnx):
                        if candidate.active_mask[idx]:
                            cand_vol += cvol
                            xc = cox + (ix + 0.5) * cdx
                            c_ms = candidate.ms_values[idx] if candidate.ms_values is not None else 1.0
                            quad_pts.append(QuadratureSample((xc, yc, zc), cvol, c_ms, candidate.values[idx]))
                        idx += 1

        pairs = []
        ov_vol = 0.0
        for qp in quad_pts:
            xr = qp.pos_m[0] + delta_c[0] - shift_m[0]
            yr = qp.pos_m[1] + delta_c[1] - shift_m[1]
            zr = qp.pos_m[2] + delta_c[2] - shift_m[2]
            u_ref = ref_eval.sample(xr, yr, zr)
            if u_ref is None:
                continue
            ov_vol += qp.weight_m3
            pairs.append(
                PairedSample(
                    cand_val=qp.value,
                    ref_val=u_ref,
                    weight_m3=qp.weight_m3,
                    ms_weight=qp.weight_m3 * qp.ms,
                    is_interior=is_inside_fem_margin(xr, yr, zr),
                    pos_ref_m=(xr, yr, zr),
                )
            )
        ov_capped = min(ov_vol, cand_vol, ref_eval.total_volume)
        union_vol = cand_vol + ref_eval.total_volume - ov_capped
        iou = (ov_capped / union_vol) if union_vol > 0.0 else 0.0
        return pairs, min(1.0, max(0.0, iou))

    raise ValueError(f"Unsupported dataset comparison pair: {candidate.kind} vs {reference.kind}")


# ============================================================================
# Error Reduction & All 5 Invariance Modes (`compare_field3d`)
# ============================================================================


def _evaluate_paired_norms(
    pairs: Sequence[PairedSample],
    *,
    is_complex: bool,
    moment_weighted: bool,
) -> dict[str, float]:
    if not pairs:
        raise ValueError("Zero overlapping active magnetic samples between candidate and reference")

    err2_glob = ref2_glob = w_glob = 0.0
    err2_mom = ref2_mom = w_mom = 0.0
    err2_int = ref2_int = w_int = 0.0
    err2_bnd = ref2_bnd = w_bnd = 0.0
    linf_glob = 0.0
    linf_int = 0.0
    linf_bnd = 0.0

    for p in pairs:
        mu = p.ms_weight if moment_weighted else p.weight_m3
        if is_complex:
            d2 = sum(abs(a - b) ** 2 for a, b in zip(p.cand_val, p.ref_val))
            r2 = sum(abs(b) ** 2 for b in p.ref_val)
        else:
            d2 = sum((a - b) * (a - b) for a, b in zip(p.cand_val, p.ref_val))
            r2 = sum(b * b for b in p.ref_val)
        d_norm = math.sqrt(d2)

        err2_glob += mu * d2
        ref2_glob += mu * r2
        w_glob += mu
        if d_norm > linf_glob:
            linf_glob = d_norm

        err2_mom += p.ms_weight * d2
        ref2_mom += p.ms_weight * r2
        w_mom += p.ms_weight

        if p.is_interior:
            err2_int += mu * d2
            ref2_int += mu * r2
            w_int += mu
            if d_norm > linf_int:
                linf_int = d_norm
        else:
            err2_bnd += mu * d2
            ref2_bnd += mu * r2
            w_bnd += mu
            if d_norm > linf_bnd:
                linf_bnd = d_norm

    def safe_rel_l2(e2: float, r2: float, w_tot: float) -> float:
        if w_tot <= 0.0:
            return 0.0
        denom = r2 if r2 > 1.0e-30 * w_tot else w_tot
        return math.sqrt(max(0.0, e2) / denom)

    rel_glob = safe_rel_l2(err2_glob, ref2_glob, w_glob)
    rel_mom = safe_rel_l2(err2_mom, ref2_mom, w_mom)
    if w_int > 0.0:
        rel_int = safe_rel_l2(err2_int, ref2_int, w_int)
    else:
        rel_int = rel_glob
        linf_int = linf_glob
    rel_bnd = safe_rel_l2(err2_bnd, ref2_bnd, w_bnd) if w_bnd > 0.0 else 0.0

    return {
        "rel_l2_global": rel_glob,
        "linf_global": linf_glob,
        "rel_l2_interior": rel_int,
        "linf_interior": linf_int,
        "rel_l2_boundary": rel_bnd,
        "linf_boundary": linf_bnd,
        "rel_l2_moment": rel_mom,
    }


def compare_field3d(
    candidate: Field3dDataset,
    reference: Field3dDataset,
    *,
    invariance: str = "none",
    interior_margin_cells: float = 2.0,
    dmi_active: bool | None = None,
    moment_weighted: bool = False,
) -> Field3dComparisonResult:
    """Compare a 3D spatial candidate field against a 3D reference field (Spec §5.5)."""
    inv = invariance.strip().lower()
    if inv not in VALID_INVARIANCES:
        raise ValueError(f"Unsupported field3d invariance {invariance!r} (allowed: {sorted(VALID_INVARIANCES)})")
    if candidate.valuedim != reference.valuedim:
        raise ValueError(
            f"Candidate valuedim={candidate.valuedim} != reference valuedim={reference.valuedim}"
        )
    if candidate.is_complex != reference.is_complex:
        raise ValueError("Cannot compare complex field against real field")

    eff_dmi = (
        bool(dmi_active)
        if dmi_active is not None
        else bool(candidate.dmi_active or reference.dmi_active)
    )
    if inv == "discrete_group" and eff_dmi:
        raise ValueError(
            "discrete_group chirality/polarity reflection invariance is forbidden when DMI is active"
        )

    # 1. Affine World Alignment (magnetic bounding box span check <= 1e-13 m)
    (c_min, c_max) = candidate.magnetic_bounds()
    (r_min, r_max) = reference.magnetic_bounds()
    c_span = (c_max[0] - c_min[0], c_max[1] - c_min[1], c_max[2] - c_min[2])
    r_span = (r_max[0] - r_min[0], r_max[1] - r_min[1], r_max[2] - r_min[2])
    for axis_idx, axis_name in enumerate(("x", "y", "z")):
        if abs(c_span[axis_idx] - r_span[axis_idx]) > BBOX_SPAN_ATOL_M:
            raise ValueError(
                f"Magnetic bounding box {axis_name}-span mismatch exceeds {BBOX_SPAN_ATOL_M} m: "
                f"candidate={c_span[axis_idx]:.16e} m, reference={r_span[axis_idx]:.16e} m "
                f"(diff={abs(c_span[axis_idx] - r_span[axis_idx]):.3e} m)"
            )

    c_center = (
        0.5 * (c_min[0] + c_max[0]),
        0.5 * (c_min[1] + c_max[1]),
        0.5 * (c_min[2] + c_max[2]),
    )
    r_center = (
        0.5 * (r_min[0] + r_max[0]),
        0.5 * (r_min[1] + r_max[1]),
        0.5 * (r_min[2] + r_max[2]),
    )
    delta_c = (
        r_center[0] - c_center[0],
        r_center[1] - c_center[1],
        r_center[2] - c_center[2],
    )

    # 2. Topological skyrmion charge & core centroids
    q_cand, core_cand, _mode_c = compute_skyrmion_charge_and_core(
        candidate, interior_margin_cells=interior_margin_cells
    )
    q_ref, core_ref, _mode_r = compute_skyrmion_charge_and_core(
        reference, interior_margin_cells=interior_margin_cells
    )
    unit_norm_defect = candidate.max_unit_norm_defect()

    applied_shift = (0.0, 0.0, 0.0)
    core_shift_nm = 0.0

    # 3. Collective shift detection + sub-voxel refinement on Omega_int
    if inv == "collective_shift":
        seed_shift = (
            (core_cand[0] + delta_c[0]) - core_ref[0],
            (core_cand[1] + delta_c[1]) - core_ref[1],
            (core_cand[2] + delta_c[2]) - core_ref[2],
        )
        if reference.is_regular_grid():
            ref_sampler = RegularGridSampler(reference, interior_margin_cells)
            if candidate.kind == "fem":
                qpts, _ = _build_fem_quadrature_samples(candidate)
                int_pts = [
                    (qp.pos_m, qp.weight_m3, qp.value)
                    for qp in qpts
                    if ref_sampler.sample(
                        qp.pos_m[0] + delta_c[0],
                        qp.pos_m[1] + delta_c[1],
                        qp.pos_m[2] + delta_c[2],
                    )[1]
                ]
            elif candidate.is_regular_grid():
                assert candidate.grid_nodes is not None and candidate.cell_size_m is not None and candidate.origin_m is not None
                cnx, cny, cnz = candidate.grid_nodes
                cdx, cdy, cdz = candidate.cell_size_m
                cox, coy, coz = candidate.origin_m
                cvol = cdx * cdy * cdz
                cdist, chovf = _compute_grid_boundary_distances_and_hovf(
                    candidate.active_mask, candidate.grid_nodes, candidate.cell_size_m, interior_margin_cells
                )
                cthresh = (
                    (float(interior_margin_cells) + 1.0e-9) * chovf
                    if interior_margin_cells > 0.0
                    else -1.0
                )
                int_pts = []
                idx = 0
                for iz in range(cnz):
                    zc = coz + (iz + 0.5) * cdz
                    for iy in range(cny):
                        yc = coy + (iy + 0.5) * cdy
                        for ix in range(cnx):
                            if candidate.active_mask[idx] and cdist[idx] > cthresh:
                                xc = cox + (ix + 0.5) * cdx
                                int_pts.append(((xc, yc, zc), cvol, candidate.values[idx]))
                            idx += 1
            else:
                int_pts = []
            applied_shift = _refine_collective_shift_gauss_newton(
                int_pts, ref_sampler, delta_c, seed_shift
            )
        else:
            applied_shift = seed_shift
        core_shift_nm = (
            math.sqrt(
                applied_shift[0] ** 2 + applied_shift[1] ** 2 + applied_shift[2] ** 2
            )
            * 1.0e9
        )

    # 4. Pair candidate & reference samples
    pairs, overlap_ratio = _build_paired_samples(
        candidate,
        reference,
        delta_c=delta_c,
        shift_m=applied_shift,
        interior_margin_cells=interior_margin_cells,
    )

    discrete_op: str | None = None
    phase_angle_rad = 0.0
    gauge_offset = 0.0
    gauge_shifts: tuple[Any, ...] = ()
    eff_q_cand = q_cand

    # 5. Apply remaining invariance transforms
    if inv == "discrete_group":
        if candidate.is_complex:
            sign_tuples: list[tuple[int, ...]] = [(1,) * candidate.valuedim, (-1,) * candidate.valuedim]
        elif candidate.valuedim == 3:
            sign_tuples = [
                (sx, sy, sz)
                for sx in (1, -1)
                for sy in (1, -1)
                for sz in (1, -1)
            ]
        elif candidate.valuedim == 1:
            sign_tuples = [(1,), (-1,)]
        else:
            sign_tuples = [(1,) * candidate.valuedim, (-1,) * candidate.valuedim]

        best_norms: dict[str, float] | None = None
        best_signs: tuple[int, ...] = sign_tuples[0]
        for signs in sign_tuples:
            transformed = [
                PairedSample(
                    cand_val=tuple(signs[c] * p.cand_val[c] for c in range(candidate.valuedim)),
                    ref_val=p.ref_val,
                    weight_m3=p.weight_m3,
                    ms_weight=p.ms_weight,
                    is_interior=p.is_interior,
                    pos_ref_m=p.pos_ref_m,
                )
                for p in pairs
            ]
            cand_norms = _evaluate_paired_norms(
                transformed, is_complex=candidate.is_complex, moment_weighted=moment_weighted
            )
            if best_norms is None or cand_norms["rel_l2_global"] < best_norms["rel_l2_global"]:
                best_norms = cand_norms
                best_signs = signs

        assert best_norms is not None
        norms = best_norms
        discrete_op = "signs(" + ",".join("+1" if s > 0 else "-1" for s in best_signs) + ")"
        if len(best_signs) == 3:
            # q = (1/4pi) m . (dm/dx x dm/dy) scales by sx * sy * sz under component sign reflections
            eff_q_cand = q_cand * (best_signs[0] * best_signs[1] * best_signs[2])

        # Also check 2D spatial+spin mirror symmetries (e.g. C-state / S-state arch reflection across x_c or y_c)
        if not candidate.is_complex and candidate.valuedim == 3 and norms["rel_l2_global"] > 1.0e-4:
            ref_pt_sampler = _make_dataset_point_sampler(reference)
            for mirror_axis, axis_label, spin_signs in (
                (1, "mirror_y", (1, -1, 1)),
                (1, "mirror_y_negz", (1, -1, -1)),
                (0, "mirror_x", (-1, 1, 1)),
                (0, "mirror_x_negz", (-1, 1, -1)),
            ):
                mir_pairs: list[PairedSample] = []
                ok_mirror = True
                for p in pairs:
                    pt = [p.pos_ref_m[0], p.pos_ref_m[1], p.pos_ref_m[2]]
                    pt[mirror_axis] = 2.0 * r_center[mirror_axis] - pt[mirror_axis]
                    u_mir = ref_pt_sampler(pt[0], pt[1], pt[2])
                    if u_mir is None:
                        ok_mirror = False
                        break
                    mir_pairs.append(
                        PairedSample(
                            cand_val=(
                                spin_signs[0] * p.cand_val[0],
                                spin_signs[1] * p.cand_val[1],
                                spin_signs[2] * p.cand_val[2],
                            ),
                            ref_val=u_mir,
                            weight_m3=p.weight_m3,
                            ms_weight=p.ms_weight,
                            is_interior=p.is_interior,
                            pos_ref_m=(pt[0], pt[1], pt[2]),
                        )
                    )
                if ok_mirror and len(mir_pairs) == len(pairs):
                    mir_norms = _evaluate_paired_norms(
                        mir_pairs, is_complex=False, moment_weighted=moment_weighted
                    )
                    if mir_norms["rel_l2_global"] < norms["rel_l2_global"]:
                        norms = mir_norms
                        discrete_op = axis_label
                        # Spatial mirror flips 1 derivative sign (-1) times spin determinant
                        eff_q_cand = -q_cand * (spin_signs[0] * spin_signs[1] * spin_signs[2])

    elif inv == "zero_mean_gauge":
        w_tot = sum(p.ms_weight if moment_weighted else p.weight_m3 for p in pairs)
        if w_tot <= 0.0:
            raise ValueError("Zero total weight in zero_mean_gauge comparison")
        vdim = candidate.valuedim
        zero = complex(0.0, 0.0) if candidate.is_complex else 0.0
        mean_cand = [zero for _ in range(vdim)]
        mean_ref = [zero for _ in range(vdim)]
        for p in pairs:
            mu = p.ms_weight if moment_weighted else p.weight_m3
            for c in range(vdim):
                mean_cand[c] = mean_cand[c] + mu * p.cand_val[c]
                mean_ref[c] = mean_ref[c] + mu * p.ref_val[c]
        mean_cand = [mc / w_tot for mc in mean_cand]
        mean_ref = [mr / w_tot for mr in mean_ref]
        gauge_shifts = tuple(mean_cand[c] - mean_ref[c] for c in range(vdim))
        first_shift = gauge_shifts[0]
        gauge_offset = (
            float(first_shift.real) if isinstance(first_shift, complex) else float(first_shift)
        )

        gauged_pairs = [
            PairedSample(
                cand_val=tuple(p.cand_val[c] - mean_cand[c] for c in range(vdim)),
                ref_val=tuple(p.ref_val[c] - mean_ref[c] for c in range(vdim)),
                weight_m3=p.weight_m3,
                ms_weight=p.ms_weight,
                is_interior=p.is_interior,
                pos_ref_m=p.pos_ref_m,
            )
            for p in pairs
        ]
        norms = _evaluate_paired_norms(
            gauged_pairs, is_complex=candidate.is_complex, moment_weighted=moment_weighted
        )

    elif inv == "u1_complex_phase":
        # theta* = -arg( int psi_ref^dagger psi_cand dV )
        inner = complex(0.0, 0.0)
        for p in pairs:
            mu = p.ms_weight if moment_weighted else p.weight_m3
            dot_c = sum(
                complex(p.ref_val[c]).conjugate() * complex(p.cand_val[c])
                for c in range(candidate.valuedim)
            )
            inner += mu * dot_c
        if abs(inner) > 0.0:
            phase_angle_rad = -math.atan2(inner.imag, inner.real)
        else:
            phase_angle_rad = 0.0
        rot = complex(math.cos(phase_angle_rad), math.sin(phase_angle_rad))
        rotated_pairs = [
            PairedSample(
                cand_val=tuple(rot * complex(p.cand_val[c]) for c in range(candidate.valuedim)),
                ref_val=tuple(complex(p.ref_val[c]) for c in range(candidate.valuedim)),
                weight_m3=p.weight_m3,
                ms_weight=p.ms_weight,
                is_interior=p.is_interior,
                pos_ref_m=p.pos_ref_m,
            )
            for p in pairs
        ]
        norms = _evaluate_paired_norms(
            rotated_pairs, is_complex=True, moment_weighted=moment_weighted
        )

    else:
        norms = _evaluate_paired_norms(
            pairs, is_complex=candidate.is_complex, moment_weighted=moment_weighted
        )

    return Field3dComparisonResult(
        rel_l2_global=norms["rel_l2_global"],
        linf_global=norms["linf_global"],
        rel_l2_interior=norms["rel_l2_interior"],
        linf_interior=norms["linf_interior"],
        rel_l2_boundary=norms["rel_l2_boundary"],
        linf_boundary=norms["linf_boundary"],
        core_shift_nm=core_shift_nm,
        skyrmion_charge_q=q_cand,
        skyrmion_charge_ref=q_ref,
        skyrmion_charge_err=abs(eff_q_cand - q_ref),
        max_unit_norm_defect=unit_norm_defect,
        volume_overlap_ratio=overlap_ratio,
        rel_l2_global_moment_weighted=norms["rel_l2_moment"],
        invariance=inv,
        interior_margin_cells=float(interior_margin_cells),
        quantity=candidate.quantity,
        candidate_kind=candidate.kind,
        reference_kind=reference.kind,
        affine_center_shift_m=delta_c,
        applied_shift_m=applied_shift,
        discrete_group_op=discrete_op,
        phase_angle_rad=phase_angle_rad,
        gauge_offset=gauge_offset,
        gauge_shifts=gauge_shifts,
    )


# ============================================================================
# Pure-Stdlib Diagnostic Midplane Slice PNG Writer (`< 500 KiB` Budget)
# ============================================================================


def _png_chunk(chunk_type: bytes, data: bytes) -> bytes:
    crc = zlib.crc32(chunk_type + data) & 0xFFFFFFFF
    return struct.pack(">I", len(data)) + chunk_type + data + struct.pack(">I", crc)


def encode_rgb_png(width: int, height: int, rgb_rows: Sequence[bytes]) -> bytes:
    """Encode an 8-bit truecolor RGB PNG (`IHDR`/`IDAT`/`IEND`) using pure Python `zlib` + `struct`."""
    if width <= 0 or height <= 0 or len(rgb_rows) != height:
        raise ValueError(f"Invalid PNG dimensions {width}x{height}")
    row_len = width * 3
    scanlines = bytearray()
    for row in rgb_rows:
        if len(row) != row_len:
            raise ValueError(f"PNG scanline byte length {len(row)} != {row_len}")
        scanlines.append(0)  # Filter type 0 (None)
        scanlines.extend(row)

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    compressed = zlib.compress(bytes(scanlines), level=6)
    return (
        b"\x89PNG\r\n\x1a\n"
        + _png_chunk(b"IHDR", ihdr)
        + _png_chunk(b"IDAT", compressed)
        + _png_chunk(b"IEND", b"")
    )


def _error_colormap_rgb(t: float) -> tuple[int, int, int]:
    """Perceptual scientific heatmap for normalized error t in [0, 1] (navy -> teal -> amber -> crimson)."""
    u = min(1.0, max(0.0, t))
    stops = (
        (0.0, (15, 32, 75)),
        (0.35, (24, 144, 168)),
        (0.70, (240, 184, 48)),
        (1.0, (214, 39, 40)),
    )
    for idx in range(len(stops) - 1):
        t0, c0 = stops[idx]
        t1, c1 = stops[idx + 1]
        if u <= t1:
            alpha = (u - t0) / max(1.0e-12, t1 - t0)
            return (
                int(round(c0[0] + alpha * (c1[0] - c0[0]))),
                int(round(c0[1] + alpha * (c1[1] - c0[1]))),
                int(round(c0[2] + alpha * (c1[2] - c0[2]))),
            )
    return stops[-1][1]


def _make_dataset_point_sampler(ds: Field3dDataset):
    if ds.is_regular_grid():
        gs = RegularGridSampler(ds, interior_margin_cells=0.0)
        return lambda x, y, z: gs.sample(x, y, z)[0]
    if ds.kind == "fem":
        fe = FemSpatialEvaluator(ds)
        return fe.sample
    if ds.kind == "fdm_multilayer" and ds.layers:
        layer_samplers = [
            RegularGridSampler(
                Field3dDataset(
                    kind="fdm",
                    quantity=ds.quantity,
                    valuedim=ds.valuedim,
                    is_complex=ds.is_complex,
                    grid_nodes=ly.grid_nodes,
                    cell_size_m=ly.cell_size_m,
                    origin_m=ly.origin_m,
                    values=ly.values,
                    active_mask=ly.active_mask,
                ),
                interior_margin_cells=0.0,
            )
            for ly in ds.layers
        ]

        def sample_ml(x: float, y: float, z: float) -> tuple[Any, ...] | None:
            for ls in layer_samplers:
                val, _ = ls.sample(x, y, z)
                if val is not None:
                    return val
            return None

        return sample_ml
    return lambda _x, _y, _z: None


_DISCRETE_MIRROR_OPS: dict[str, tuple[int, tuple[int, int, int]]] = {
    "mirror_y": (1, (1, -1, 1)),
    "mirror_y_negz": (1, (1, -1, -1)),
    "mirror_x": (0, (-1, 1, 1)),
    "mirror_x_negz": (0, (-1, 1, -1)),
}


def render_midplane_error_slices(
    candidate: Field3dDataset,
    reference: Field3dDataset,
    result: Field3dComparisonResult,
    *,
    max_dim: int = 128,
    min_dim: int = 32,
) -> dict[str, bytes]:
    """Render 3 compact midplane error PNG slices (`xy`, `xz`, `yz`) in pure Python."""
    (rmin, rmax) = reference.magnetic_bounds()
    spans = (rmax[0] - rmin[0], rmax[1] - rmin[1], rmax[2] - rmin[2])
    mids = (
        0.5 * (rmin[0] + rmax[0]),
        0.5 * (rmin[1] + rmax[1]),
        0.5 * (rmin[2] + rmax[2]),
    )
    cand_sampler = _make_dataset_point_sampler(candidate)
    ref_sampler = _make_dataset_point_sampler(reference)

    dc = result.affine_center_shift_m
    sh = result.applied_shift_m
    signs: tuple[int, ...] | None = None
    mirror_axis: int | None = None
    if result.discrete_group_op:
        if result.discrete_group_op.startswith("signs("):
            inner = result.discrete_group_op[6:-1]
            signs = tuple(-1 if tok.strip() == "-1" else 1 for tok in inner.split(","))
        elif result.discrete_group_op in _DISCRETE_MIRROR_OPS:
            mirror_axis, signs = _DISCRETE_MIRROR_OPS[result.discrete_group_op]
    rot = (
        complex(math.cos(result.phase_angle_rad), math.sin(result.phase_angle_rad))
        if result.invariance == "u1_complex_phase"
        else None
    )
    gauge_shifts = (
        result.gauge_shifts
        if result.gauge_shifts
        else (result.gauge_offset,) * max(1, candidate.valuedim)
    )
    err_scale = max(result.linf_global, 1.0e-9)
    bg_rgb = bytes((18, 22, 31))

    plane_specs = {
        "xy": (0, 1, 2),
        "xz": (0, 2, 1),
        "yz": (1, 2, 0),
    }
    png_by_plane: dict[str, bytes] = {}

    for plane_name, (u_ax, v_ax, fixed_ax) in plane_specs.items():
        lu = max(spans[u_ax], 1.0e-18)
        lv = max(spans[v_ax], 1.0e-18)
        if lu >= lv:
            width = max_dim
            height = max(min_dim, min(max_dim, int(round(max_dim * (lv / lu)))))
        else:
            height = max_dim
            width = max(min_dim, min(max_dim, int(round(max_dim * (lu / lv)))))

        rows: list[bytes] = []
        # Image y=0 at top corresponds to v = rmax[v_ax]
        for iy in range(height):
            fv = 1.0 - (iy + 0.5) / height
            coord_v = rmin[v_ax] + fv * spans[v_ax]
            row_buf = bytearray(width * 3)
            for ix in range(width):
                fu = (ix + 0.5) / width
                coord_u = rmin[u_ax] + fu * spans[u_ax]
                pt_ref = [0.0, 0.0, 0.0]
                pt_ref[u_ax] = coord_u
                pt_ref[v_ax] = coord_v
                pt_ref[fixed_ax] = mids[fixed_ax]
                xr, yr, zr = pt_ref[0], pt_ref[1], pt_ref[2]

                # Candidate point corresponding to reference point (xr, yr, zr):
                # Under spatial mirror across mids[mirror_axis], reflect the reference query coordinate first.
                pt_mapped = [xr, yr, zr]
                if mirror_axis is not None:
                    pt_mapped[mirror_axis] = 2.0 * mids[mirror_axis] - pt_mapped[mirror_axis]
                xc = pt_mapped[0] - dc[0] + sh[0]
                yc = pt_mapped[1] - dc[1] + sh[1]
                zc = pt_mapped[2] - dc[2] + sh[2]

                u_r = ref_sampler(xr, yr, zr)
                u_c = cand_sampler(xc, yc, zc)
                pix_off = ix * 3
                if u_r is None or u_c is None:
                    row_buf[pix_off : pix_off + 3] = bg_rgb
                    continue

                if candidate.is_complex:
                    if rot is not None:
                        d2 = sum(abs(rot * complex(a) - complex(b)) ** 2 for a, b in zip(u_c, u_r))
                    elif signs is not None and len(signs) == len(u_c):
                        d2 = sum(
                            abs(signs[k] * complex(u_c[k]) - complex(u_r[k])) ** 2
                            for k in range(len(u_c))
                        )
                    elif result.invariance == "zero_mean_gauge":
                        d2 = sum(
                            abs(
                                complex(u_c[k])
                                - complex(u_r[k])
                                - complex(gauge_shifts[k] if k < len(gauge_shifts) else result.gauge_offset)
                            )
                            ** 2
                            for k in range(len(u_c))
                        )
                    else:
                        d2 = sum(abs(complex(a) - complex(b)) ** 2 for a, b in zip(u_c, u_r))
                else:
                    if signs is not None and len(signs) == len(u_c):
                        d2 = sum(
                            (signs[k] * float(u_c[k]) - float(u_r[k])) ** 2
                            for k in range(len(u_c))
                        )
                    elif result.invariance == "zero_mean_gauge":
                        d2 = sum(
                            (
                                float(u_c[k])
                                - float(u_r[k])
                                - float(gauge_shifts[k] if k < len(gauge_shifts) else result.gauge_offset)
                            )
                            ** 2
                            for k in range(len(u_c))
                        )
                    else:
                        d2 = sum((float(a) - float(b)) ** 2 for a, b in zip(u_c, u_r))

                err_mag = math.sqrt(max(0.0, d2))
                r_b, g_b, b_b = _error_colormap_rgb(err_mag / err_scale)
                row_buf[pix_off] = r_b
                row_buf[pix_off + 1] = g_b
                row_buf[pix_off + 2] = b_b
            rows.append(bytes(row_buf))

        png_by_plane[plane_name] = encode_rgb_png(width, height, rows)

    return png_by_plane


def _parse_assertions_from_spec(spec_raw: Any) -> list[dict[str, Any]]:
    if isinstance(spec_raw, Mapping):
        if isinstance(spec_raw.get("assertions"), list):
            items = [
                dict(a)
                for a in spec_raw["assertions"]
                if isinstance(a, Mapping) and a.get("kind", "field3d.close") == "field3d.close"
            ]
            if items:
                return items
        return [dict(spec_raw)]
    if isinstance(spec_raw, list):
        items = [
            dict(a)
            for a in spec_raw
            if isinstance(a, Mapping) and a.get("kind", "field3d.close") == "field3d.close"
        ]
        if items:
            return items
    return [
        {
            "assertion_id": "field3d_default",
            "kind": "field3d.close",
            "quantity": "m",
            "invariance": "none",
            "interior_margin_cells": 2.0,
        }
    ]


def run_field3d_comparison_to_dir(
    *,
    candidate_scratch: str | Path,
    reference_path: str | Path,
    spec: Any,
    out_dir: str | Path,
    reference_fem_mesh_ir: str | Path | None = None,
) -> dict[str, Any]:
    """Execute one or more `field3d.close` assertions and write `< 500 KiB` output artifacts."""
    assertions = _parse_assertions_from_spec(spec)
    out_root = Path(out_dir)
    out_root.mkdir(parents=True, exist_ok=True)

    dataset_cache: dict[tuple[str, str | None, str, str | None], Field3dDataset] = {}

    def get_ds(
        src: str | Path,
        stg: str | None,
        qty: str,
        mesh_ir_override: str | Path | None = None,
    ) -> Field3dDataset:
        resolved_mesh_ir = (
            str(Path(mesh_ir_override).resolve())
            if mesh_ir_override is not None and str(mesh_ir_override).strip()
            else None
        )
        key = (str(Path(src).resolve()), stg, qty, resolved_mesh_ir)
        if key not in dataset_cache:
            dataset_cache[key] = load_field3d_dataset(
                src,
                stage_id=stg,
                quantity=qty,
                fem_mesh_ir_path=resolved_mesh_ir,
            )
        return dataset_cache[key]

    by_assertion: dict[str, dict[str, Any]] = {}
    primary_res: Field3dComparisonResult | None = None
    primary_cand: Field3dDataset | None = None
    primary_ref: Field3dDataset | None = None

    for idx, rule in enumerate(assertions):
        aid = str(rule.get("assertion_id") or f"field3d_{idx + 1}").strip()
        qty = str(rule.get("quantity") or "m").strip() or "m"
        inv = str(rule.get("invariance") or "none").strip() or "none"
        raw_stage = rule.get("stage_id")
        stg = str(raw_stage).strip() if isinstance(raw_stage, str) and raw_stage.strip() else None
        raw_margin = _finite_float(rule.get("interior_margin_cells"))
        margin = raw_margin if (raw_margin is not None and raw_margin >= 0.0) else 2.0
        dmi_flag = rule.get("dmi_active") if isinstance(rule.get("dmi_active"), bool) else None
        mom_flag = bool(rule.get("moment_weighted", False))
        rule_ref = rule.get("reference_path")
        eff_ref_path = (
            Path(rule_ref)
            if isinstance(rule_ref, str) and rule_ref.strip()
            else Path(reference_path)
        )
        rule_ref_mesh = rule.get("reference_fem_mesh_ir") or rule.get("reference_fem_mesh_ir_path")
        eff_ref_mesh = (
            Path(rule_ref_mesh)
            if isinstance(rule_ref_mesh, str) and rule_ref_mesh.strip()
            else (
                Path(reference_fem_mesh_ir)
                if reference_fem_mesh_ir is not None and str(reference_fem_mesh_ir).strip()
                else None
            )
        )

        cand_ds = get_ds(candidate_scratch, stg, qty)
        ref_ds = get_ds(
            eff_ref_path,
            stg if eff_ref_path.is_dir() else None,
            qty,
            eff_ref_mesh if eff_ref_path.is_dir() else None,
        )
        comp_res = compare_field3d(
            cand_ds,
            ref_ds,
            invariance=inv,
            interior_margin_cells=margin,
            dmi_active=dmi_flag,
            moment_weighted=mom_flag,
        )
        entry_doc = comp_res.to_dict()
        entry_doc["assertion_id"] = aid
        if stg is not None:
            entry_doc["stage_id"] = stg
        by_assertion[aid] = entry_doc
        if primary_res is None:
            primary_res = comp_res
            primary_cand = cand_ds
            primary_ref = ref_ds

    assert primary_res is not None and primary_cand is not None and primary_ref is not None

    report_doc: dict[str, Any] = {
        "schema_version": "fullmagvalid.field3d_comparison.v1",
        **primary_res.to_dict(),
        "by_assertion": by_assertion,
        "assertions": by_assertion,
    }
    json_bytes = (json.dumps(report_doc, indent=2, sort_keys=True) + "\n").encode("utf-8")

    # Enforce strict < 500 KiB total artifact cap across JSON + 3 PNG slices
    slices: dict[str, bytes] = {}
    for max_dim in (128, 96, 64, 48):
        slices = render_midplane_error_slices(
            primary_cand, primary_ref, primary_res, max_dim=max_dim, min_dim=min(32, max_dim)
        )
        total_bytes = len(json_bytes) + sum(len(b) for b in slices.values())
        if total_bytes < MAX_TOTAL_ARTIFACT_BYTES:
            break
    else:
        total_bytes = len(json_bytes) + sum(len(b) for b in slices.values())
        if total_bytes >= MAX_TOTAL_ARTIFACT_BYTES:
            raise RuntimeError(
                f"Field3D artifacts ({total_bytes} bytes) exceed 500 KiB cap ({MAX_TOTAL_ARTIFACT_BYTES} bytes)"
            )

    (out_root / "field3d_comparison.json").write_bytes(json_bytes)
    for plane, png_data in slices.items():
        (out_root / f"field3d_slice_{plane}.png").write_bytes(png_data)

    return report_doc


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="python3 -m fullmagvalid_field3d",
        description="FullMagValid v4 Worker-Side 3D Spatial Field Comparator (OVF 2.0 <-> Zarr)",
    )
    parser.add_argument(
        "--candidate-scratch",
        required=True,
        help="Path to candidate TESTLAB_SCRATCH_DIR or stage directory containing Zarr + fem_mesh_ir.json",
    )
    parser.add_argument(
        "--reference",
        required=True,
        help="Path to reference OVF 2.0 file (final_m.ovf) or baseline Zarr scratch/store directory",
    )
    parser.add_argument(
        "--reference-fem-mesh-ir",
        default="",
        help="Optional explicit path to reference fem_mesh_ir.json when --reference is a FEM Zarr directory",
    )
    parser.add_argument(
        "--spec-json",
        default="{}",
        help="JSON string specifying Field3dCloseAssertion or {'assertions': [...]}",
    )
    parser.add_argument(
        "--out-dir",
        required=True,
        help="Destination ctx.outputDir for field3d_comparison.json and field3d_slice_{xy,xz,yz}.png",
    )
    args = parser.parse_args(list(argv) if argv is not None else None)
    spec_obj = json.loads(args.spec_json) if args.spec_json.strip() else {}
    run_field3d_comparison_to_dir(
        candidate_scratch=args.candidate_scratch,
        reference_path=args.reference,
        spec=spec_obj,
        out_dir=args.out_dir,
        reference_fem_mesh_ir=args.reference_fem_mesh_ir.strip() or None,
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
