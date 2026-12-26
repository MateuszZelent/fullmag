from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path
from typing import Any

import numpy as np
from numpy.typing import NDArray

from fullmag.model.geometry import (
    ArchWaveguide,
    Array3D,
    Box,
    Cone,
    Cylinder,
    Difference,
    Ellipse,
    Ellipsoid,
    Geometry,
    ImportedGeometry,
    Intersection,
    MAX_ARRAY_FDM_CANDIDATES_PER_QUERY,
    PolygonPrism,
    SinWaveguide,
    SlicePlane,
    Torus,
    Transform,
    Translate,
    Union,
    Woodpile,
    WrinkleShell,
    Xor,
    rotation_matrix_from_quaternion,
)


def _normalize_import_scale(
    scale: float | tuple[float, float, float],
) -> NDArray[np.float64]:
    if isinstance(scale, (int, float)):
        value = float(scale)
        return np.asarray([value, value, value], dtype=np.float64)
    scale_xyz = np.asarray(scale, dtype=np.float64)
    if scale_xyz.shape != (3,):
        raise ValueError("imported geometry scale must be a scalar or a 3-tuple")
    return scale_xyz


def _import_trimesh() -> Any:
    try:
        import trimesh  # type: ignore
    except ImportError as exc:  # pragma: no cover - depends on optional extra
        raise ImportError(
            "trimesh is required for STL voxelization helpers. "
            "Install with: python -m pip install 'trimesh>=4.12,<5'"
        ) from exc
    return trimesh


def _import_trimesh_voxelization_stack() -> Any:
    trimesh = _import_trimesh()
    try:
        import scipy.sparse  # type: ignore  # noqa: F401
    except ImportError as exc:  # pragma: no cover - depends on optional extra
        raise ImportError(
            "scipy is required for STL voxelization through trimesh. "
            "Install with: python -m pip install 'scipy>=1.17,<2'"
        ) from exc
    return trimesh


def _load_stl_triangles(path: Path) -> NDArray[np.float64]:
    data = path.read_bytes()
    if len(data) >= 84:
        triangle_count = int.from_bytes(data[80:84], byteorder="little", signed=False)
        expected_size = 84 + triangle_count * 50
        if expected_size == len(data):
            return _load_binary_stl_triangles(data, triangle_count)
    return _load_ascii_stl_triangles(data.decode("utf-8", errors="ignore"))


def _load_binary_stl_triangles(data: bytes, triangle_count: int) -> NDArray[np.float64]:
    triangles = np.empty((triangle_count, 3, 3), dtype=np.float64)
    offset = 84
    for index in range(triangle_count):
        record = data[offset : offset + 50]
        floats = np.frombuffer(record, dtype="<f4", count=12)
        triangles[index] = floats[3:].reshape(3, 3)
        offset += 50
    return triangles


def _load_ascii_stl_triangles(text: str) -> NDArray[np.float64]:
    vertices: list[tuple[float, float, float]] = []
    for raw_line in text.splitlines():
        stripped = raw_line.strip()
        if not stripped:
            continue
        parts = stripped.split()
        if len(parts) == 4 and parts[0].lower() == "vertex":
            vertices.append((float(parts[1]), float(parts[2]), float(parts[3])))
    if not vertices or len(vertices) % 3 != 0:
        raise ValueError("could not parse STL triangles from imported geometry")
    return np.asarray(vertices, dtype=np.float64).reshape(-1, 3, 3)


def _merge_sorted_intersections(
    intersections: NDArray[np.float64],
    *,
    tolerance: float,
) -> NDArray[np.float64]:
    if intersections.size == 0:
        return intersections
    merged = [float(intersections[0])]
    for value in intersections[1:]:
        if abs(float(value) - merged[-1]) > tolerance:
            merged.append(float(value))
    return np.asarray(merged, dtype=np.float64)


def _voxelize_tetra_mesh(
    nodes: NDArray[np.float64],
    elements: NDArray[np.int32],
    cell_size: tuple[float, float, float],
) -> VoxelMaskData:
    mins = nodes.min(axis=0)
    maxs = nodes.max(axis=0)
    cell = np.asarray(cell_size, dtype=np.float64)
    extent = np.maximum(maxs - mins, cell)
    cells = np.maximum(1, np.ceil(extent / cell).astype(int))
    nx, ny, nz = int(cells[0]), int(cells[1]), int(cells[2])

    x_centers = mins[0] + (np.arange(nx, dtype=np.float64) + 0.5) * cell_size[0]
    y_centers = mins[1] + (np.arange(ny, dtype=np.float64) + 0.5) * cell_size[1]
    z_centers = mins[2] + (np.arange(nz, dtype=np.float64) + 0.5) * cell_size[2]
    mask = np.zeros((nz, ny, nx), dtype=np.bool_)
    bary_tolerance = float(cell.min() * 1e-9 + 1e-15)

    for tet in elements:
        tetra = nodes[tet]
        tet_min = tetra.min(axis=0)
        tet_max = tetra.max(axis=0)

        ix0 = max(0, int(np.floor((tet_min[0] - mins[0]) / cell_size[0] - 0.5)))
        ix1 = min(nx - 1, int(np.ceil((tet_max[0] - mins[0]) / cell_size[0] - 0.5)))
        iy0 = max(0, int(np.floor((tet_min[1] - mins[1]) / cell_size[1] - 0.5)))
        iy1 = min(ny - 1, int(np.ceil((tet_max[1] - mins[1]) / cell_size[1] - 0.5)))
        iz0 = max(0, int(np.floor((tet_min[2] - mins[2]) / cell_size[2] - 0.5)))
        iz1 = min(nz - 1, int(np.ceil((tet_max[2] - mins[2]) / cell_size[2] - 0.5)))
        if ix0 > ix1 or iy0 > iy1 or iz0 > iz1:
            continue

        matrix = np.column_stack(
            (
                tetra[1] - tetra[0],
                tetra[2] - tetra[0],
                tetra[3] - tetra[0],
            )
        )
        det = np.linalg.det(matrix)
        det_tolerance = max(float(np.linalg.norm(matrix, ord=np.inf) ** 3 * 1e-12), 1e-30)
        if abs(det) <= det_tolerance:
            continue
        inverse = np.linalg.inv(matrix)

        local_x = x_centers[ix0 : ix1 + 1]
        local_y = y_centers[iy0 : iy1 + 1]
        local_z = z_centers[iz0 : iz1 + 1]
        xx, yy, zz = np.meshgrid(local_x, local_y, local_z, indexing="xy")
        points = np.stack((xx, yy, zz), axis=-1).reshape(-1, 3)
        bary = (points - tetra[0]) @ inverse.T
        l1 = bary[:, 0]
        l2 = bary[:, 1]
        l3 = bary[:, 2]
        l0 = 1.0 - l1 - l2 - l3
        inside = (
            (l0 >= -bary_tolerance)
            & (l1 >= -bary_tolerance)
            & (l2 >= -bary_tolerance)
            & (l3 >= -bary_tolerance)
        )
        if not np.any(inside):
            centroid = tetra.mean(axis=0)
            ix = int(np.clip(np.floor((centroid[0] - mins[0]) / cell_size[0]), 0, nx - 1))
            iy = int(np.clip(np.floor((centroid[1] - mins[1]) / cell_size[1]), 0, ny - 1))
            iz = int(np.clip(np.floor((centroid[2] - mins[2]) / cell_size[2]), 0, nz - 1))
            mask[iz, iy, ix] = True
            continue

        local_mask = inside.reshape(local_y.size, local_x.size, local_z.size).transpose(2, 0, 1)
        mask[iz0 : iz1 + 1, iy0 : iy1 + 1, ix0 : ix1 + 1] |= local_mask

    return VoxelMaskData(
        mask=mask,
        cell_size=cell_size,
        origin=(float(mins[0]), float(mins[1]), float(mins[2])),
    )


def _voxelize_stl_without_trimesh(
    path: Path,
    cell_size: tuple[float, float, float],
    *,
    scale: float | tuple[float, float, float] = 1.0,
) -> VoxelMaskData:
    triangles = _load_stl_triangles(path)
    scale_xyz = _normalize_import_scale(scale)
    if not np.allclose(scale_xyz, 1.0):
        triangles = triangles * scale_xyz.reshape(1, 1, 3)
    mins = triangles.min(axis=(0, 1))
    maxs = triangles.max(axis=(0, 1))
    dx, dy, dz = cell_size

    extent = np.maximum(maxs - mins, np.asarray(cell_size, dtype=np.float64))
    cells = np.maximum(1, np.ceil(extent / np.asarray(cell_size, dtype=np.float64)).astype(int))
    nx, ny, nz = int(cells[0]), int(cells[1]), int(cells[2])

    x_centers = mins[0] + (np.arange(nx, dtype=np.float64) + 0.5) * dx
    y_centers = mins[1] + (np.arange(ny, dtype=np.float64) + 0.5) * dy
    z_centers = mins[2] + (np.arange(nz, dtype=np.float64) + 0.5) * dz

    y_min = triangles[:, :, 1].min(axis=1)
    y_max = triangles[:, :, 1].max(axis=1)
    z_min = triangles[:, :, 2].min(axis=1)
    z_max = triangles[:, :, 2].max(axis=1)

    mask = np.zeros((nz, ny, nx), dtype=np.bool_)
    ray_origin_x = float(mins[0] - dx)
    direction = np.asarray([1.0, 0.0, 0.0], dtype=np.float64)
    # Use a spatial tolerance for coordinate comparisons, but keep the
    # Moller-Trumbore determinant tolerance much smaller. After scaling STL
    # coordinates from e.g. nanometers to meters, a geometry can be perfectly
    # valid while its triangle determinants are around 1e-16 .. 1e-18. The
    # old single tolerance rejected every triangle as "parallel", producing a
    # silently empty active mask.
    spatial_tolerance = max(dx, dy, dz) * 1e-9 + 1e-15
    det_tolerance = max(dx, dy, dz) ** 2 * 1e-12

    for iz, z in enumerate(z_centers):
        for iy, y in enumerate(y_centers):
            candidate = (
                (y >= (y_min - spatial_tolerance))
                & (y <= (y_max + spatial_tolerance))
                & (z >= (z_min - spatial_tolerance))
                & (z <= (z_max + spatial_tolerance))
            )
            if not np.any(candidate):
                continue

            subset = triangles[candidate]
            v0 = subset[:, 0, :]
            v1 = subset[:, 1, :]
            v2 = subset[:, 2, :]
            edge1 = v1 - v0
            edge2 = v2 - v0
            pvec = np.cross(np.broadcast_to(direction, edge2.shape), edge2)
            det = np.einsum("ij,ij->i", edge1, pvec)
            valid = np.abs(det) > det_tolerance
            if not np.any(valid):
                continue

            v0 = v0[valid]
            edge1 = edge1[valid]
            edge2 = edge2[valid]
            pvec = pvec[valid]
            det = det[valid]
            inv_det = 1.0 / det

            origin = np.asarray([ray_origin_x, y, z], dtype=np.float64)
            tvec = origin - v0
            u = np.einsum("ij,ij->i", tvec, pvec) * inv_det
            qvec = np.cross(tvec, edge1)
            v = qvec[:, 0] * inv_det
            t = np.einsum("ij,ij->i", edge2, qvec) * inv_det

            hit = (
                (u >= -spatial_tolerance)
                & (v >= -spatial_tolerance)
                & ((u + v) <= (1.0 + spatial_tolerance))
                & (t >= -spatial_tolerance)
            )
            if not np.any(hit):
                continue

            intersections = np.sort(ray_origin_x + t[hit])
            intersections = _merge_sorted_intersections(
                intersections,
                tolerance=spatial_tolerance,
            )
            if intersections.size < 2:
                continue
            if intersections.size % 2 == 1:
                intersections = intersections[:-1]
            if intersections.size == 0:
                continue

            row = mask[iz, iy, :]
            for start, end in intersections.reshape(-1, 2):
                row |= (x_centers >= (start - spatial_tolerance)) & (
                    x_centers <= (end + spatial_tolerance)
                )

    return VoxelMaskData(
        mask=mask,
        cell_size=cell_size,
        origin=(float(mins[0]), float(mins[1]), float(mins[2])),
    )


@dataclass(frozen=True, slots=True)
class VoxelMaskData:
    mask: NDArray[np.bool_]
    cell_size: tuple[float, float, float]
    origin: tuple[float, float, float]

    def __post_init__(self) -> None:
        object.__setattr__(self, "mask", np.asarray(self.mask, dtype=np.bool_))
        if self.mask.ndim != 3:
            raise ValueError("mask must have shape (nz, ny, nx)")

    @property
    def shape(self) -> tuple[int, int, int]:
        return tuple(int(v) for v in self.mask.shape)

    @property
    def active_cell_count(self) -> int:
        return int(self.mask.sum())

    @property
    def active_fraction(self) -> float:
        return float(self.mask.mean()) if self.mask.size else 0.0

    def save(self, path: str | Path) -> None:
        target = Path(path)
        target.parent.mkdir(parents=True, exist_ok=True)
        np.savez_compressed(
            target,
            mask=self.mask,
            cell_size=np.asarray(self.cell_size, dtype=np.float64),
            origin=np.asarray(self.origin, dtype=np.float64),
            mask_axis_order=np.asarray("zyx"),
        )

    @classmethod
    def load(cls, path: str | Path) -> "VoxelMaskData":
        data = np.load(Path(path))
        mask = np.asarray(data["mask"], dtype=np.bool_)
        axis_order = "zyx"
        if "mask_axis_order" in data.files:
            raw_axis_order = data["mask_axis_order"]
            axis_order = str(raw_axis_order.tolist() if hasattr(raw_axis_order, "tolist") else raw_axis_order)
        if axis_order == "xyz":
            mask = np.transpose(mask, (2, 1, 0))
        elif axis_order != "zyx":
            raise ValueError(f"unsupported voxel mask axis order '{axis_order}'")
        return cls(
            mask=mask,
            cell_size=tuple(float(v) for v in data["cell_size"]),
            origin=tuple(float(v) for v in data["origin"]),
        )

    def to_ir(self, geometry_name: str) -> dict[str, object]:
        nz, ny, nx = self.shape
        return {
            "geometry_name": geometry_name,
            "cells": [nx, ny, nz],
            "cell_size": list(self.cell_size),
            "origin": list(self.origin),
            "active_mask": self.mask.reshape(-1).tolist(),
        }


# ---------------------------------------------------------------------------
# Bounding box computation
# ---------------------------------------------------------------------------
def _geometry_bounds(
    geometry: Geometry,
) -> tuple[tuple[float, float, float], tuple[float, float, float]]:
    if isinstance(geometry, Box):
        sx, sy, sz = geometry.size
        return (-sx / 2.0, -sy / 2.0, -sz / 2.0), (sx / 2.0, sy / 2.0, sz / 2.0)
    if isinstance(geometry, Cylinder):
        # Tight box of a cylinder along an arbitrary unit axis: per world
        # axis, the cap disc spans r*sqrt(1 - a_i^2) and the axis h/2*|a_i|.
        r = geometry.radius
        half_height = geometry.height / 2.0
        axis = geometry.axis
        # The transverse norm avoids cancellation in sqrt(1 - a_i^2)
        # for axes that are almost aligned with a world axis.
        extents = tuple(
            r * float(np.hypot(axis[(i + 1) % 3], axis[(i + 2) % 3]))
            + half_height * abs(a)
            for i, a in enumerate(axis)
        )
        return (
            (-extents[0], -extents[1], -extents[2]),
            (extents[0], extents[1], extents[2]),
        )
    if isinstance(geometry, SinWaveguide):
        half_length = geometry.length / 2.0
        half_width = geometry.width / 2.0
        half_height = geometry.height / 2.0
        z_margin = abs(geometry.amplitude) + half_height
        return (
            -half_length,
            -half_width,
            geometry.z0 - z_margin,
        ), (
            half_length,
            half_width,
            geometry.z0 + z_margin,
        )
    if isinstance(geometry, ArchWaveguide):
        half_length = geometry.length / 2.0
        half_width = geometry.width / 2.0
        half_height = geometry.height / 2.0
        z_min = min(geometry.z0, geometry.z0 + geometry.arch_height) - half_height
        z_max = max(geometry.z0, geometry.z0 + geometry.arch_height) + half_height
        return (-half_length, -half_width, z_min), (half_length, half_width, z_max)
    if isinstance(geometry, Woodpile):
        raise ValueError("Woodpile requires FEM and cannot be voxelized for FDM")
    if isinstance(geometry, WrinkleShell):
        return geometry.bounds()
    if isinstance(geometry, Ellipsoid):
        return (-geometry.rx, -geometry.ry, -geometry.rz), (geometry.rx, geometry.ry, geometry.rz)
    if isinstance(geometry, Ellipse):
        half_height = geometry.height / 2.0
        return (-geometry.rx, -geometry.ry, -half_height), (geometry.rx, geometry.ry, half_height)
    if isinstance(geometry, Cone):
        half_height = geometry.height / 2.0
        mins = []
        maxs = []
        for comp in geometry.axis:
            perp = float(np.sqrt(max(0.0, 1.0 - comp * comp)))
            c_bot = -half_height * comp
            c_top = half_height * comp
            mins.append(min(c_bot - geometry.radius_bottom * perp, c_top - geometry.radius_top * perp))
            maxs.append(max(c_bot + geometry.radius_bottom * perp, c_top + geometry.radius_top * perp))
        return tuple(mins), tuple(maxs)
    if isinstance(geometry, Torus):
        extents = tuple(
            geometry.major_radius * float(np.sqrt(max(0.0, 1.0 - comp * comp))) + geometry.minor_radius
            for comp in geometry.axis
        )
        return tuple(-v for v in extents), extents
    if isinstance(geometry, PolygonPrism):
        xs = [pt[0] for pt in geometry.vertices_xy]
        ys = [pt[1] for pt in geometry.vertices_xy]
        half_t = geometry.thickness / 2.0
        return (min(xs), min(ys), -half_t), (max(xs), max(ys), half_t)
    if isinstance(geometry, Difference):
        return _geometry_bounds(geometry.base)
    if isinstance(geometry, Union):
        a_min, a_max = _geometry_bounds(geometry.a)
        b_min, b_max = _geometry_bounds(geometry.b)
        return (
            tuple(min(a_min[i], b_min[i]) for i in range(3)),
            tuple(max(a_max[i], b_max[i]) for i in range(3)),
        )
    if isinstance(geometry, Xor):
        l_min, l_max = _geometry_bounds(geometry.left)
        r_min, r_max = _geometry_bounds(geometry.right)
        return (
            tuple(min(l_min[i], r_min[i]) for i in range(3)),
            tuple(max(l_max[i], r_max[i]) for i in range(3)),
        )
    if isinstance(geometry, Intersection):
        a_min, a_max = _geometry_bounds(geometry.a)
        b_min, b_max = _geometry_bounds(geometry.b)
        c_min = tuple(max(a_min[i], b_min[i]) for i in range(3))
        c_max = tuple(min(a_max[i], b_max[i]) for i in range(3))
        if any(c_max[i] <= c_min[i] for i in range(3)):
            raise ValueError(
                f"empty_geometry_intersection: Intersection '{geometry.geometry_name}' operands do not overlap"
            )
        return c_min, c_max
    if isinstance(geometry, Translate):
        inner_min, inner_max = _geometry_bounds(geometry.geometry)
        ox, oy, oz = geometry.offset
        return (
            inner_min[0] + ox,
            inner_min[1] + oy,
            inner_min[2] + oz,
        ), (
            inner_max[0] + ox,
            inner_max[1] + oy,
            inner_max[2] + oz,
        )
    if isinstance(geometry, Transform):
        child_min, child_max = _geometry_bounds(geometry.child)
        rot = rotation_matrix_from_quaternion(geometry.rotation_quat)
        tx, ty, tz = geometry.translation
        sx, sy, sz = geometry.scale
        px, py, pz = geometry.pivot
        pts: list[tuple[float, float, float]] = []
        for x in (child_min[0], child_max[0]):
            for y in (child_min[1], child_max[1]):
                for z in (child_min[2], child_max[2]):
                    lx = (x - px) * sx
                    ly = (y - py) * sy
                    lz = (z - pz) * sz
                    pts.append(
                        (
                            rot[0][0] * lx + rot[0][1] * ly + rot[0][2] * lz + px + tx,
                            rot[1][0] * lx + rot[1][1] * ly + rot[1][2] * lz + py + ty,
                            rot[2][0] * lx + rot[2][1] * ly + rot[2][2] * lz + pz + tz,
                        )
                    )
        return (
            tuple(min(pt[i] for pt in pts) for i in range(3)),
            tuple(max(pt[i] for pt in pts) for i in range(3)),
        )
    if isinstance(geometry, SlicePlane):
        child_min, child_max = _geometry_bounds(geometry.child)
        ox, oy, oz = geometry.plane_origin
        nx, ny, nz = geometry.plane_normal
        sign = 1.0 if geometry.keep_side == "positive" else -1.0
        corners = [
            (x, y, z)
            for x in (child_min[0], child_max[0])
            for y in (child_min[1], child_max[1])
            for z in (child_min[2], child_max[2])
        ]
        signed = [
            sign * ((pt[0] - ox) * nx + (pt[1] - oy) * ny + (pt[2] - oz) * nz)
            for pt in corners
        ]
        kept = [pt for pt, d in zip(corners, signed) if d >= -1e-18]
        for i in range(8):
            for bit in (1, 2, 4):
                j = i ^ bit
                if j > i:
                    di, dj = signed[i], signed[j]
                    if (di < 0.0 < dj) or (dj < 0.0 < di):
                        t = di / (di - dj)
                        pi, pj = corners[i], corners[j]
                        kept.append(
                            (
                                pi[0] + t * (pj[0] - pi[0]),
                                pi[1] + t * (pj[1] - pi[1]),
                                pi[2] + t * (pj[2] - pi[2]),
                            )
                        )
        if not kept:
            raise ValueError(
                f"empty_geometry_slice: SlicePlane '{geometry.geometry_name}' clips the entire geometry"
            )
        c_min = tuple(min(pt[i] for pt in kept) for i in range(3))
        c_max = tuple(max(pt[i] for pt in kept) for i in range(3))
        if any(c_max[i] <= c_min[i] for i in range(3)):
            raise ValueError(
                f"empty_geometry_slice: SlicePlane '{geometry.geometry_name}' leaves zero-volume geometry"
            )
        return c_min, c_max
    if isinstance(geometry, Array3D):
        child_min, child_max = _geometry_bounds(geometry.child)
        extent = (
            child_max[0] - child_min[0],
            child_max[1] - child_min[1],
            child_max[2] - child_min[2],
        )
        if not geometry.has_step_rotation_or_scale:
            v0 = geometry.axes[0].step_vector(extent)
            v1 = geometry.axes[1].step_vector(extent)
            v2 = geometry.axes[2].step_vector(extent)
            k_ranges = [
                (min(ax.canonical_indices()), max(ax.canonical_indices()))
                for ax in geometry.axes
            ]
            offsets = [
                (
                    kx * v0[0] + ky * v1[0] + kz * v2[0],
                    kx * v0[1] + ky * v1[1] + kz * v2[1],
                    kx * v0[2] + ky * v1[2] + kz * v2[2],
                )
                for kx in k_ranges[0]
                for ky in k_ranges[1]
                for kz in k_ranges[2]
            ]
            off_min = tuple(min(o[i] for o in offsets) for i in range(3))
            off_max = tuple(max(o[i] for o in offsets) for i in range(3))
            return (
                tuple(child_min[i] + off_min[i] for i in range(3)),
                tuple(child_max[i] + off_max[i] for i in range(3)),
            )
        corners = [
            (x, y, z)
            for x in (child_min[0], child_max[0])
            for y in (child_min[1], child_max[1])
            for z in (child_min[2], child_max[2])
        ]
        all_pts: list[tuple[float, float, float]] = []
        for (tx, ty, tz), q, (sx, sy, sz) in geometry.instance_transforms(extent):
            rot = rotation_matrix_from_quaternion(q)
            for cx, cy, cz in corners:
                lx, ly, lz = cx * sx, cy * sy, cz * sz
                all_pts.append(
                    (
                        rot[0][0] * lx + rot[0][1] * ly + rot[0][2] * lz + tx,
                        rot[1][0] * lx + rot[1][1] * ly + rot[1][2] * lz + ty,
                        rot[2][0] * lx + rot[2][1] * ly + rot[2][2] * lz + tz,
                    )
                )
        return (
            tuple(min(pt[i] for pt in all_pts) for i in range(3)),
            tuple(max(pt[i] for pt in all_pts) for i in range(3)),
        )
    if isinstance(geometry, ImportedGeometry):
        raise TypeError(
            "cannot compute bounding box for ImportedGeometry; "
            "use _voxelize_imported_geometry directly"
        )
    raise TypeError(f"unsupported geometry type: {type(geometry)!r}")


# ---------------------------------------------------------------------------
# SDF-based containment test (vectorized numpy)
# ---------------------------------------------------------------------------
def _contains(
    geometry: Geometry,
    xx: NDArray[np.float64],
    yy: NDArray[np.float64],
    zz: NDArray[np.float64],
) -> NDArray[np.bool_]:
    """Return boolean mask of cells contained in the geometry.

    xx, yy, zz are 3D arrays of cell center coordinates (shape nz, ny, nx).
    """
    if isinstance(geometry, Box):
        sx, sy, sz = geometry.size
        return (
            (np.abs(xx) <= sx / 2.0)
            & (np.abs(yy) <= sy / 2.0)
            & (np.abs(zz) <= sz / 2.0)
        )

    if isinstance(geometry, Cylinder):
        r = geometry.radius
        half_height = geometry.height / 2.0
        ax, ay, az = geometry.axis
        axial = xx * ax + yy * ay + zz * az
        radial_sq = (
            (xx * xx + yy * yy + zz * zz)
            - axial * axial
        )
        return (radial_sq <= r * r) & (np.abs(axial) <= half_height)

    if isinstance(geometry, SinWaveguide):
        half_length = geometry.length / 2.0
        half_width = geometry.width / 2.0
        half_height = geometry.height / 2.0
        z_center = geometry.z0 + geometry.amplitude * np.sin(
            (2.0 * np.pi / geometry.period) * xx + geometry.phase
        )
        return (
            (xx >= -half_length)
            & (xx <= half_length)
            & (yy >= -half_width)
            & (yy <= half_width)
            & (zz >= z_center - half_height)
            & (zz < z_center + half_height)
        )

    if isinstance(geometry, ArchWaveguide):
        half_length = geometry.length / 2.0
        half_width = geometry.width / 2.0
        half_height = geometry.height / 2.0
        t = (xx + half_length) / geometry.length
        z_center = geometry.z0 + geometry.arch_height * np.sin(np.pi * t)
        return (
            (xx >= -half_length)
            & (xx <= half_length)
            & (yy >= -half_width)
            & (yy <= half_width)
            & (zz >= z_center - half_height)
            & (zz < z_center + half_height)
        )

    if isinstance(geometry, Woodpile):
        raise ValueError("Woodpile requires FEM and cannot be voxelized for FDM")
    if isinstance(geometry, WrinkleShell):
        x0, y0, xi, _ = geometry.project_foot_point(xx, yy, zz)
        half_w = 0.5 * geometry.width
        half_py = 0.5 * geometry.period_y
        half_h = 0.5 * geometry.thickness
        # Check exact normal-offset membership with lateral projection residual check
        z0 = np.asarray(geometry.mid_surface_z(x0, y0), dtype=np.float64)
        normals = np.asarray(geometry.surface_normal(x0, y0), dtype=np.float64)
        rx = x0 + xi * normals[..., 0]
        ry = y0 + xi * normals[..., 1]
        rz = z0 + xi * normals[..., 2]
        lat_err = np.sqrt((xx - rx) ** 2 + (yy - ry) ** 2 + (zz - rz) ** 2)
        tol = 1.0e-9 * max(geometry.width, geometry.period_y, geometry.thickness)
        return (
            (np.abs(xi) <= half_h + tol)
            & (np.abs(x0) <= half_w + tol)
            & (np.abs(y0) <= half_py + tol)
            & (lat_err <= tol + 1.0e-6 * geometry.thickness)
        )

    if isinstance(geometry, Ellipsoid):
        rx, ry, rz = geometry.rx, geometry.ry, geometry.rz
        return (xx / rx) ** 2 + (yy / ry) ** 2 + (zz / rz) ** 2 <= 1.0

    if isinstance(geometry, Ellipse):
        rx, ry, h = geometry.rx, geometry.ry, geometry.height
        return ((xx / rx) ** 2 + (yy / ry) ** 2 <= 1.0) & (np.abs(zz) <= h / 2.0)

    if isinstance(geometry, Cone):
        half_h = geometry.height / 2.0
        ax, ay, az = geometry.axis
        axial = xx * ax + yy * ay + zz * az
        radial_sq = np.maximum(0.0, (xx * xx + yy * yy + zz * zz) - axial * axial)
        t = (axial + half_h) / geometry.height
        r_at_t = geometry.radius_bottom * (1.0 - t) + geometry.radius_top * t
        return (np.abs(axial) <= half_h) & (radial_sq <= r_at_t * r_at_t)

    if isinstance(geometry, Torus):
        ax, ay, az = geometry.axis
        axial = xx * ax + yy * ay + zz * az
        radial = np.sqrt(np.maximum(0.0, (xx * xx + yy * yy + zz * zz) - axial * axial))
        return (radial - geometry.major_radius) ** 2 + axial * axial <= geometry.minor_radius ** 2

    if isinstance(geometry, PolygonPrism):
        in_z = np.abs(zz) <= geometry.thickness / 2.0
        inside = np.zeros(xx.shape, dtype=np.bool_)
        on_edge = np.zeros(xx.shape, dtype=np.bool_)
        verts = geometry.vertices_xy
        n_verts = len(verts)
        scale_ref = max(max(abs(x), abs(y)) for x, y in verts)
        edge_tol_sq = (max(scale_ref, 1.0) * 1e-12) ** 2
        for i in range(n_verts):
            x1, y1 = verts[i]
            x2, y2 = verts[(i + 1) % n_verts]
            # Ray-casting crossing test
            cond = (y1 > yy) != (y2 > yy)
            dy = y2 - y1
            if dy != 0.0:
                x_intersect = x1 + (yy - y1) * (x2 - x1) / dy
                inside ^= cond & (xx < x_intersect)
            # Point-on-segment boundary test
            dx_e = x2 - x1
            dy_e = y2 - y1
            len_sq = dx_e * dx_e + dy_e * dy_e
            if len_sq > 0.0:
                proj = np.clip(((xx - x1) * dx_e + (yy - y1) * dy_e) / len_sq, 0.0, 1.0)
                dist_sq = (xx - (x1 + proj * dx_e)) ** 2 + (yy - (y1 + proj * dy_e)) ** 2
                on_edge |= dist_sq <= edge_tol_sq
        return in_z & (inside | on_edge)

    if isinstance(geometry, Difference):
        base_mask = _contains(geometry.base, xx, yy, zz)
        tool_mask = _contains(geometry.tool, xx, yy, zz)
        return base_mask & ~tool_mask

    if isinstance(geometry, Union):
        return _contains(geometry.a, xx, yy, zz) | _contains(geometry.b, xx, yy, zz)

    if isinstance(geometry, Intersection):
        return _contains(geometry.a, xx, yy, zz) & _contains(geometry.b, xx, yy, zz)

    if isinstance(geometry, Xor):
        return _contains(geometry.left, xx, yy, zz) ^ _contains(geometry.right, xx, yy, zz)

    if isinstance(geometry, Translate):
        ox, oy, oz = geometry.offset
        return _contains(geometry.geometry, xx - ox, yy - oy, zz - oz)

    if isinstance(geometry, Transform):
        # Exact inverse of M = T(t + p) R S T(-p):
        # q_local = p + S^{-1} * (R^T @ (q_world - t - p))
        rot = rotation_matrix_from_quaternion(geometry.rotation_quat)
        tx, ty, tz = geometry.translation
        px, py, pz = geometry.pivot
        sx, sy, sz = geometry.scale
        dx = xx - (tx + px)
        dy = yy - (ty + py)
        dz = zz - (tz + pz)
        rx = rot[0][0] * dx + rot[1][0] * dy + rot[2][0] * dz
        ry = rot[0][1] * dx + rot[1][1] * dy + rot[2][1] * dz
        rz = rot[0][2] * dx + rot[1][2] * dy + rot[2][2] * dz
        lx = px + rx / sx
        ly = py + ry / sy
        lz = pz + rz / sz
        return _contains(geometry.child, lx, ly, lz)

    if isinstance(geometry, SlicePlane):
        ox, oy, oz = geometry.plane_origin
        nx, ny, nz = geometry.plane_normal
        signed = (xx - ox) * nx + (yy - oy) * ny + (zz - oz) * nz
        halfspace = signed >= 0.0 if geometry.keep_side == "positive" else signed <= 0.0
        return _contains(geometry.child, xx, yy, zz) & halfspace

    if isinstance(geometry, Array3D):
        return _contains_array3d(geometry, xx, yy, zz)

    raise TypeError(f"unsupported geometry type for containment test: {type(geometry)!r}")


def _complete_orthonormal_basis(
    active_columns: dict[int, NDArray[np.float64]],
) -> NDArray[np.float64] | None:
    """Complete a 3x3 basis matrix with Gram-Schmidt orthonormal vectors for inactive axes."""
    basis = np.zeros((3, 3), dtype=np.float64)
    orthonormal: list[NDArray[np.float64]] = []
    for col_idx in sorted(active_columns.keys()):
        vec = active_columns[col_idx]
        basis[:, col_idx] = vec
        # Gram-Schmidt check for linear independence of active lattice vectors
        proj = vec.copy()
        for prev in orthonormal:
            proj = proj - float(np.dot(proj, prev)) * prev
        norm_p = float(np.linalg.norm(proj))
        norm_v = float(np.linalg.norm(vec))
        if norm_v <= 0.0 or norm_p <= 1e-12 * norm_v:
            return None
        orthonormal.append(proj / norm_p)

    # Fill inactive columns (N_a == 1) with an orthonormal complement
    inactive = [idx for idx in (0, 1, 2) if idx not in active_columns]
    unit_axes = [
        np.array([1.0, 0.0, 0.0], dtype=np.float64),
        np.array([0.0, 1.0, 0.0], dtype=np.float64),
        np.array([0.0, 0.0, 1.0], dtype=np.float64),
    ]
    for col_idx in inactive:
        chosen: NDArray[np.float64] | None = None
        # Prefer standard axis matching col_idx first for well-conditioned diagonal blocks
        candidates = [unit_axes[col_idx]] + [u for i, u in enumerate(unit_axes) if i != col_idx]
        for cand in candidates:
            proj = cand.copy()
            for prev in orthonormal:
                proj = proj - float(np.dot(proj, prev)) * prev
            norm_p = float(np.linalg.norm(proj))
            if norm_p > 1e-6:
                chosen = proj / norm_p
                break
        if chosen is None:
            return None
        basis[:, col_idx] = chosen
        orthonormal.append(chosen)
    return basis


def _contains_array3d(
    geometry: Array3D,
    xx: NDArray[np.float64],
    yy: NDArray[np.float64],
    zz: NDArray[np.float64],
) -> NDArray[np.bool_]:
    """O(1 + K * C) vectorized inverse lattice evaluator for Array3D."""
    cmin, cmax = _geometry_bounds(geometry.child)
    extent = (cmax[0] - cmin[0], cmax[1] - cmin[1], cmax[2] - cmin[2])

    # Non-translational (stepped rotation/scale): direct instance evaluation
    if geometry.has_step_rotation_or_scale:
        result = np.zeros(xx.shape, dtype=np.bool_)
        for (tx, ty, tz), q, (sx, sy, sz) in geometry.instance_transforms(extent):
            inst = Transform(
                child=geometry.child,
                translation=(tx, ty, tz),
                rotation_quat=q,
                scale=(sx, sy, sz),
            )
            result |= _contains(inst, xx, yy, zz)
        return result

    counts = tuple(ax.effective_count() for ax in geometry.axes)
    active_axes = [idx for idx in (0, 1, 2) if counts[idx] > 1]
    if not active_axes:
        return _contains(geometry.child, xx, yy, zz)

    step_vecs = tuple(np.asarray(ax.step_vector(extent), dtype=np.float64) for ax in geometry.axes)
    k_starts = tuple(ax.index_min_offset() for ax in geometry.axes)
    o_base = (
        k_starts[0] * step_vecs[0]
        + k_starts[1] * step_vecs[1]
        + k_starts[2] * step_vecs[2]
    )
    c_child = np.array(
        [
            0.5 * (cmin[0] + cmax[0]),
            0.5 * (cmin[1] + cmax[1]),
            0.5 * (cmin[2] + cmax[2]),
        ],
        dtype=np.float64,
    )
    h_child = np.array(
        [0.5 * extent[0], 0.5 * extent[1], 0.5 * extent[2]],
        dtype=np.float64,
    )

    basis = _complete_orthonormal_basis({idx: step_vecs[idx] for idx in active_axes})
    if basis is None:
        # Degenerate/collinear active lattice vectors: fall back only within candidate budget
        if geometry.total_instances > MAX_ARRAY_FDM_CANDIDATES_PER_QUERY:
            raise ValueError(
                f"degenerate_array_basis: Array3D '{geometry.geometry_name}' has linearly dependent "
                f"active lattice vectors with {geometry.total_instances} instances "
                f"(exceeds fallback budget {MAX_ARRAY_FDM_CANDIDATES_PER_QUERY})"
            )
        result = np.zeros(xx.shape, dtype=np.bool_)
        for (tx, ty, tz), _q, _s in geometry.instance_transforms(extent):
            result |= _contains(geometry.child, xx - tx, yy - ty, zz - tz)
        return result

    b_inv = np.linalg.inv(basis)
    radii = [
        (
            float(np.sum(np.abs(b_inv[a, :]) * h_child))
            + 1e-9 * max(1.0, float(counts[a]))
            if a in active_axes
            else 0.0
        )
        for a in range(3)
    ]

    dx = xx - float(o_base[0] + c_child[0])
    dy = yy - float(o_base[1] + c_child[1])
    dz = zz - float(o_base[2] + c_child[2])

    m_lo: list[NDArray[np.int64]] = []
    m_hi: list[NDArray[np.int64]] = []
    spans: list[NDArray[np.int64]] = []
    for a in range(3):
        if a in active_axes:
            xi_a = b_inv[a, 0] * dx + b_inv[a, 1] * dy + b_inv[a, 2] * dz
            lo_a = np.maximum(0, np.ceil(xi_a - radii[a]).astype(np.int64))
            hi_a = np.minimum(counts[a] - 1, np.floor(xi_a + radii[a]).astype(np.int64))
            m_lo.append(lo_a)
            m_hi.append(hi_a)
            spans.append(np.maximum(0, hi_a - lo_a + 1))
        else:
            zeros = np.zeros(xx.shape, dtype=np.int64)
            m_lo.append(zeros)
            m_hi.append(zeros)
            spans.append(np.ones(xx.shape, dtype=np.int64))

    cand_counts = spans[0] * spans[1] * spans[2]
    max_cand = int(np.max(cand_counts)) if cand_counts.size else 0
    if max_cand > MAX_ARRAY_FDM_CANDIDATES_PER_QUERY:
        raise ValueError(
            f"array_candidate_budget_exceeded: Array3D '{geometry.geometry_name}' requires up to "
            f"{max_cand} candidates per query (limit {MAX_ARRAY_FDM_CANDIDATES_PER_QUERY})"
        )
    if max_cand == 0:
        return np.zeros(xx.shape, dtype=np.bool_)

    max_span_0 = int(np.max(spans[0]))
    max_span_1 = int(np.max(spans[1]))
    max_span_2 = int(np.max(spans[2]))
    v0, v1, v2 = step_vecs
    result = np.zeros(xx.shape, dtype=np.bool_)

    for dm0 in range(max_span_0):
        m0 = m_lo[0] + dm0
        valid0 = m0 <= m_hi[0]
        for dm1 in range(max_span_1):
            m1 = m_lo[1] + dm1
            valid01 = valid0 & (m1 <= m_hi[1])
            for dm2 in range(max_span_2):
                m2 = m_lo[2] + dm2
                active = valid01 & (m2 <= m_hi[2]) & (~result)
                if not np.any(active):
                    continue
                m0_a = m0[active].astype(np.float64)
                m1_a = m1[active].astype(np.float64)
                m2_a = m2[active].astype(np.float64)
                ox = o_base[0] + m0_a * v0[0] + m1_a * v1[0] + m2_a * v2[0]
                oy = o_base[1] + m0_a * v0[1] + m1_a * v1[1] + m2_a * v2[1]
                oz = o_base[2] + m0_a * v0[2] + m1_a * v1[2] + m2_a * v2[2]
                hit = _contains(
                    geometry.child,
                    xx[active] - ox,
                    yy[active] - oy,
                    zz[active] - oz,
                )
                result[active] |= hit
    return result


# ---------------------------------------------------------------------------
# Main voxelization entry point
# ---------------------------------------------------------------------------
def voxelize_geometry(
    geometry: Geometry,
    cell_size: tuple[float, float, float],
) -> VoxelMaskData:
    """Convert any Geometry into a VoxelMaskData using SDF containment.

    For ImportedGeometry, delegates to file-based loading.
    For all other types, uses recursive ``_contains`` evaluation.
    """
    if isinstance(geometry, ImportedGeometry):
        return _voxelize_imported_geometry(geometry.source, cell_size, scale=geometry.scale)

    # Compute bounding box and grid
    bounds_min, bounds_max = _geometry_bounds(geometry)
    sx = bounds_max[0] - bounds_min[0]
    sy = bounds_max[1] - bounds_min[1]
    sz = bounds_max[2] - bounds_min[2]
    if sx <= 0.0 or sy <= 0.0 or sz <= 0.0:
        raise ValueError(
            f"empty_geometry_bounds: geometry '{geometry.geometry_name}' has non-positive bounding box ({sx}, {sy}, {sz})"
        )
    dx, dy, dz = cell_size
    nx = max(1, int(round(sx / dx)))
    ny = max(1, int(round(sy / dy)))
    nz = max(1, int(round(sz / dz)))

    # Cell center coordinates
    xs = bounds_min[0] + (np.arange(nx, dtype=np.float64) + 0.5) * dx
    ys = bounds_min[1] + (np.arange(ny, dtype=np.float64) + 0.5) * dy
    zs = bounds_min[2] + (np.arange(nz, dtype=np.float64) + 0.5) * dz

    # 3D meshgrid: xx[iz, iy, ix], yy[iz, iy, ix], zz[iz, iy, ix]
    xx_2d, yy_2d = np.meshgrid(xs, ys, indexing="xy")
    xx = np.broadcast_to(xx_2d[np.newaxis, :, :], (nz, ny, nx)).copy()
    yy = np.broadcast_to(yy_2d[np.newaxis, :, :], (nz, ny, nx)).copy()
    zz = np.broadcast_to(
        zs[:, np.newaxis, np.newaxis], (nz, ny, nx)
    ).copy()

    mask = _contains(geometry, xx, yy, zz)
    if not np.any(mask):
        raise ValueError(
            f"empty_voxel_mask: geometry '{geometry.geometry_name}' produced zero active cells "
            f"at cell_size={cell_size}"
        )

    return VoxelMaskData(
        mask=mask,
        cell_size=cell_size,
        origin=bounds_min,
    )


# ---------------------------------------------------------------------------
# Imported geometry (NPZ / STL)
# ---------------------------------------------------------------------------
def _voxelize_imported_geometry(
    source: str | Path,
    cell_size: tuple[float, float, float],
    *,
    scale: float | tuple[float, float, float] = 1.0,
) -> VoxelMaskData:
    path = Path(source)
    scale_xyz = _normalize_import_scale(scale)
    if path.suffix.lower() == ".npz":
        if not np.allclose(scale_xyz, 1.0):
            raise ValueError("scale is not supported for precomputed .npz voxel assets")
        mask_data = VoxelMaskData.load(path)
        if any(
            not np.isclose(mask_data.cell_size[index], cell_size[index])
            for index in range(3)
        ):
            raise ValueError(
                "precomputed voxel mask cell size does not match requested FDM cell size"
            )
        return mask_data
    if path.suffix.lower() != ".stl":
        raise ValueError(
            "initial imported-geometry voxelization scaffold supports only STL or precomputed .npz voxel assets"
        )

    dx, dy, dz = cell_size
    if dx <= 0.0 or dy <= 0.0 or dz <= 0.0:
        raise ValueError(
            f"STL voxelization cell_size entries must be strictly positive, got {cell_size}"
        )

    try:
        trimesh = _import_trimesh_voxelization_stack()
    except ImportError:
        try:
            from .gmsh_bridge import generate_mesh_from_file

            mesh = generate_mesh_from_file(
                path,
                hmax=float(
                    min(
                        cell_size[index] / scale_xyz[index]
                        for index in range(3)
                    )
                ),
                order=1,
            )
            nodes = mesh.nodes if np.allclose(scale_xyz, 1.0) else mesh.nodes * scale_xyz
            return _voxelize_tetra_mesh(nodes, mesh.elements, (dx, dy, dz))
        except Exception:
            return _voxelize_stl_without_trimesh(path, (dx, dy, dz), scale=scale)

    mesh = trimesh.load_mesh(path, force="mesh")
    isotropic = bool(
        np.isclose(dx, dy, rtol=1e-9, atol=0.0) and np.isclose(dx, dz, rtol=1e-9, atol=0.0)
    )
    if isotropic:
        if not np.allclose(scale_xyz, 1.0):
            mesh = mesh.copy()
            scale_transform = np.eye(4, dtype=np.float64)
            scale_transform[0, 0] = scale_xyz[0]
            scale_transform[1, 1] = scale_xyz[1]
            scale_transform[2, 2] = scale_xyz[2]
            mesh.apply_transform(scale_transform)
        voxel_grid = mesh.voxelized(dx).fill()
        translation = np.asarray(voxel_grid.transform[:3, 3], dtype=np.float64)
    else:
        # Map physical STL coordinates into dimensionless unit-voxel space
        # (u, v, w) = (x*sx/dx, y*sy/dy, z*sz/dz), voxelize at pitch=1.0,
        # and scale the voxel origin back by (dx, dy, dz).
        mesh = mesh.copy()
        aniso_transform = np.eye(4, dtype=np.float64)
        aniso_transform[0, 0] = scale_xyz[0] / dx
        aniso_transform[1, 1] = scale_xyz[1] / dy
        aniso_transform[2, 2] = scale_xyz[2] / dz
        mesh.apply_transform(aniso_transform)
        voxel_grid = mesh.voxelized(1.0).fill()
        unit_translation = np.asarray(voxel_grid.transform[:3, 3], dtype=np.float64)
        translation = np.asarray(
            [unit_translation[0] * dx, unit_translation[1] * dy, unit_translation[2] * dz],
            dtype=np.float64,
        )
    matrix = np.asarray(voxel_grid.matrix, dtype=np.bool_)
    # trimesh exposes dense voxel grids in (x, y, z) order, while the rest of
    # Fullmag uses canonical (z, y, x) masks so flattening stays x-fastest.
    matrix = np.transpose(matrix, (2, 1, 0))

    return VoxelMaskData(
        mask=matrix,
        cell_size=(dx, dy, dz),
        origin=(float(translation[0]), float(translation[1]), float(translation[2])),
    )
