from __future__ import annotations

from dataclasses import replace as _dc_replace
import itertools
import math
from pathlib import Path

import numpy as np

from fullmag.model.geometry import (
    ANTENNA_LAYOUT_TYPES,
    ArchWaveguide,
    Array3D,
    Box,
    CPWAntennaLayout,
    Cone,
    Cylinder,
    Difference,
    Ellipse,
    Ellipsoid,
    Geometry,
    ImportedGeometry,
    InductiveLoopLayout,
    Intersection,
    MAX_ARRAY_INSTANCES_FEM_OCC,
    MeanderAntennaLayout,
    MicrostripAntennaLayout,
    PiecewisePath3DLayout,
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
)
from fullmag._progress import emit_progress
from ._gmsh_types import (
    ALGO_3D_DELAUNAY, ALGO_3D_HXT, RF_P1_VOLUME_FLOOR_M3, MeshData, SharedDomainMeshResult,
)
from ._gmsh_adaptive import generate_certified_occ_mesh
from ._gmsh_quadratic import CAD_SUFFIXES, GeometryOrder, geometry_order_options
from ._region_geometry import world_region_shape
from ._gmsh_infra import _quality_volumes_in_si
from ._airbox_feature_fields import add_airbox_feature_fields
from ._airbox_grading import (
    _add_airbox_grading_field,
    _airbox_boundary_distance_from_bbox,
    _component_interface_size_targets,
)
from .gmsh_bridge import AirboxOptions, MeshOptions, _import_gmsh


def _region_uses_conformal_occ_realization(region: dict[str, object]) -> bool:
    policy = region.get("realization_policy")
    return policy == "conformal"


def _airbox_interface_dist_max(
    *,
    default_h_inner: float,
    h_inner: float,
    fallback_dist_max: float,
) -> float:
    return max(fallback_dist_max, default_h_inner, h_inner)


def _radius_from_center_to_bbox_corner(
    center: tuple[float, float, float],
    bounds_min: tuple[float, float, float],
    bounds_max: tuple[float, float, float],
) -> float:
    return max(
        math.dist(center, corner)
        for corner in itertools.product(
            [float(bounds_min[0]), float(bounds_max[0])],
            [float(bounds_min[1]), float(bounds_max[1])],
            [float(bounds_min[2]), float(bounds_max[2])],
        )
    )


def _entity_bounds(
    gmsh: object,
    dimtags: list[tuple[int, int]],
) -> tuple[tuple[float, float, float], tuple[float, float, float]] | None:
    bounds: list[tuple[float, float, float, float, float, float]] = []
    for dim, tag in dimtags:
        try:
            raw = gmsh.model.getBoundingBox(int(dim), int(tag))  # type: ignore[attr-defined]
        except Exception:
            continue
        if len(raw) == 6:
            bounds.append(tuple(float(value) for value in raw))  # type: ignore[arg-type]
    if not bounds:
        return None

    return (
        (
            min(bound[0] for bound in bounds),
            min(bound[1] for bound in bounds),
            min(bound[2] for bound in bounds),
        ),
        (
            max(bound[3] for bound in bounds),
            max(bound[4] for bound in bounds),
            max(bound[5] for bound in bounds),
        ),
    )


AUTOMATIC_AIR_OWNER = "__fullmag_airbox__"


def is_occ_compatible(
    geometries: list[Geometry], *, allow_cad_imports: bool = False,
) -> bool:
    """Check if all geometries are standard shapes compatible with native OCC pipeline."""
    def compatible(children: list[Geometry]) -> bool:
        return is_occ_compatible(children, allow_cad_imports=allow_cad_imports)

    for geometry in geometries:
        if isinstance(geometry, ImportedGeometry):
            if (allow_cad_imports and geometry.volume == "full"
                    and Path(geometry.source).suffix.lower() in CAD_SUFFIXES):
                continue
            return False
        if isinstance(geometry, Cylinder):
            continue
        if isinstance(
            geometry,
            (
                Box,
                Ellipsoid,
                Ellipse,
                Cone,
                Torus,
                PolygonPrism,
                ArchWaveguide,
                SinWaveguide,
                Woodpile,
                WrinkleShell,
                *ANTENNA_LAYOUT_TYPES,
            ),
        ):
            continue
        if isinstance(geometry, Translate):
            if not compatible([geometry.geometry]):
                return False
            continue
        if isinstance(geometry, (Transform, SlicePlane)):
            if not compatible([geometry.child]):
                return False
            continue
        if isinstance(geometry, Array3D):
            if geometry.total_instances > MAX_ARRAY_INSTANCES_FEM_OCC:
                return False
            if not compatible([geometry.child]):
                return False
            continue
        if isinstance(geometry, Difference):
            if not compatible([geometry.base, geometry.tool]):
                return False
            continue
        if isinstance(geometry, Union):
            if not compatible([geometry.a, geometry.b]):
                return False
            continue
        if isinstance(geometry, Intersection):
            if not compatible([geometry.a, geometry.b]):
                return False
            continue
        if isinstance(geometry, Xor):
            if not compatible([geometry.left, geometry.right]):
                return False
            continue
        return False
    return True


def _requires_rod_provenance(geometry: Geometry) -> bool:
    """Only transforms keep the rod IDs and the original OCC volume handles."""
    if isinstance(geometry, Woodpile):
        return geometry.mode in ("partition", "separate")
    if isinstance(geometry, Translate):
        return _requires_rod_provenance(geometry.geometry)
    if isinstance(geometry, Transform):
        return _requires_rod_provenance(geometry.child)
    if isinstance(geometry, (SlicePlane, Array3D)):
        children = (geometry.child,)
    elif isinstance(geometry, (Intersection, Union)):
        children = (geometry.a, geometry.b)
    elif isinstance(geometry, Difference):
        children = (geometry.base, geometry.tool)
    elif isinstance(geometry, Xor):
        children = (geometry.left, geometry.right)
    else:
        return False
    if any(_requires_rod_provenance(child) for child in children):
        raise ValueError("woodpile rod ownership cannot be preserved through nested CSG or arrays")
    return False


def _woodpile_descendants(name, inputs, owners, children):
    """Propagate the magnetic operand map through the shared Airbox fragment."""
    if len(inputs) != len(children) or set(owners) != {tag for dim, tag in inputs if dim == 3}:
        raise ValueError(f"woodpile '{name}' lost OCC fragment ownership")
    descendants = {}
    for (_, source), group in zip(inputs, children, strict=True):
        volumes = {int(tag) for dim, tag in group if dim == 3}
        if not volumes:
            raise ValueError(f"woodpile '{name}' lost volume {source} in Airbox fragmentation")
        for volume in volumes:
            if volume in descendants:
                raise ValueError(f"woodpile '{name}' has ambiguous ownership of volume {volume}")
            descendants[volume] = (name, owners[source])
    return descendants


def _woodpile_fragment_rows(owners, volume_cell_ranges):
    """Link one OCC fragment to its stable ordinal range, independent of solver packing."""
    rows = []
    for volume, (name, rod_id) in sorted(owners.items()):
        start, count, marker = volume_cell_ranges.get(volume, (0, 0, 0))
        if count <= 0 or marker <= 0:
            raise ValueError(f"woodpile '{name}' rod {rod_id} has no magnetic cells in volume {volume}")
        rows.append(dict(kind="woodpile_fragment", geometry_name=name, rod_id=rod_id,
                         volume_tag=volume, marker=marker, global_ordinal_start=start, cell_count=count))
    return rows


def _contains_boolean_csg(geometry: Geometry) -> bool:
    if isinstance(geometry, Translate):
        return _contains_boolean_csg(geometry.geometry)
    if isinstance(geometry, Transform):
        return _contains_boolean_csg(geometry.child)
    if isinstance(geometry, (Difference, Intersection, Union, Xor, SlicePlane, Array3D)):
        return True
    return False




def _dimtags_bounding_box(
    gmsh: object,
    dimtags: list[tuple[int, int]],
) -> tuple[float, float, float, float, float, float]:
    bounds = [
        gmsh.model.getBoundingBox(dim, tag)  # type: ignore[attr-defined]
        for dim, tag in dimtags
    ]
    return (
        min(bound[0] for bound in bounds),
        min(bound[1] for bound in bounds),
        min(bound[2] for bound in bounds),
        max(bound[3] for bound in bounds),
        max(bound[4] for bound in bounds),
        max(bound[5] for bound in bounds),
    )


def _axis_from_periodic_pair_id(pair_id: str) -> int | None:
    normalized = pair_id.strip().lower().replace("-", "_")
    if normalized in {"x", "x_face", "x_faces", "x_periodic"}:
        return 0
    if normalized in {"y", "y_face", "y_faces", "y_periodic"}:
        return 1
    if normalized in {"z", "z_face", "z_faces", "z_periodic"}:
        return 2
    return None


def _surface_center_key(
    bbox: tuple[float, float, float, float, float, float],
    axis: int,
) -> tuple[float, float, float, float]:
    other_axes = [candidate for candidate in range(3) if candidate != axis]
    return (
        0.5 * (bbox[other_axes[0]] + bbox[other_axes[0] + 3]),
        0.5 * (bbox[other_axes[1]] + bbox[other_axes[1] + 3]),
        bbox[other_axes[0] + 3] - bbox[other_axes[0]],
        bbox[other_axes[1] + 3] - bbox[other_axes[1]],
    )


def _configure_axis_periodic_surfaces(
    gmsh: object,
    *,
    surface_tags: list[int],
    pair_ids: list[str],
) -> list[dict[str, object]]:
    if not pair_ids:
        return []
    if not surface_tags:
        raise ValueError("periodic mesh generation requires outer boundary surfaces")

    surface_bounds = {
        int(tag): tuple(float(value) for value in gmsh.model.getBoundingBox(2, int(tag)))  # type: ignore[attr-defined]
        for tag in surface_tags
    }
    bounds_min, bounds_max = _entity_bounds(
        gmsh,
        [(2, int(tag)) for tag in surface_tags],
    ) or ((0.0, 0.0, 0.0), (0.0, 0.0, 0.0))
    span = tuple(bounds_max[index] - bounds_min[index] for index in range(3))
    tol = max(max(abs(value) for value in span) * 1.0e-6, 1.0e-6)

    specs: list[dict[str, object]] = []
    for pair_id in pair_ids:
        axis = _axis_from_periodic_pair_id(pair_id)
        if axis is None:
            raise ValueError(
                f"unsupported periodic_pair_ids entry {pair_id!r}; expected x_faces, y_faces, or z_faces"
            )
        axis_label = ("x", "y", "z")[axis]
        if span[axis] <= tol:
            raise ValueError(f"periodic pair '{pair_id}' has zero domain span")
        min_surfaces = [
            tag
            for tag, bbox in surface_bounds.items()
            if abs(bbox[axis] - bounds_min[axis]) <= tol
            and abs(bbox[axis + 3] - bounds_min[axis]) <= tol
        ]
        max_surfaces = [
            tag
            for tag, bbox in surface_bounds.items()
            if abs(bbox[axis] - bounds_max[axis]) <= tol
            and abs(bbox[axis + 3] - bounds_max[axis]) <= tol
        ]
        if not min_surfaces or not max_surfaces or len(min_surfaces) != len(max_surfaces):
            samples = sorted(
                (
                    (
                        tag,
                        surface_bounds[tag][axis],
                        surface_bounds[tag][axis + 3],
                    )
                    for tag in surface_bounds
                ),
                key=lambda item: min(
                    abs(item[1] - bounds_min[axis]),
                    abs(item[2] - bounds_min[axis]),
                    abs(item[1] - bounds_max[axis]),
                    abs(item[2] - bounds_max[axis]),
                ),
            )[:8]
            raise ValueError(
                f"periodic pair '{pair_id}' requires matching min/max outer surfaces; "
                f"found {len(min_surfaces)} and {len(max_surfaces)} "
                f"(axis_bounds=({bounds_min[axis]:.9g},{bounds_max[axis]:.9g}), "
                f"tol={tol:.3g}, sample_axis_bboxes={samples})"
            )
        min_ordered = sorted(
            min_surfaces,
            key=lambda tag: _surface_center_key(surface_bounds[tag], axis),
        )
        max_ordered = sorted(
            max_surfaces,
            key=lambda tag: _surface_center_key(surface_bounds[tag], axis),
        )
        axis_translation = 0.5 * (
            surface_bounds[max_ordered[0]][axis]
            + surface_bounds[max_ordered[0]][axis + 3]
            - surface_bounds[min_ordered[0]][axis]
            - surface_bounds[min_ordered[0]][axis + 3]
        )
        translation = [0.0, 0.0, 0.0]
        translation[axis] = float(axis_translation)
        affine = [
            1.0,
            0.0,
            0.0,
            translation[0],
            0.0,
            1.0,
            0.0,
            translation[1],
            0.0,
            0.0,
            1.0,
            translation[2],
            0.0,
            0.0,
            0.0,
            1.0,
        ]
        gmsh.model.mesh.setPeriodic(2, max_ordered, min_ordered, affine)  # type: ignore[attr-defined]
        for master_tag, slave_tag in zip(min_ordered, max_ordered, strict=True):
            specs.append(
                {
                    "pair_id": pair_id,
                    "master_tag": int(master_tag),
                    "slave_tag": int(slave_tag),
                    "marker_a": int(master_tag),
                    "marker_b": int(slave_tag),
                    "axis_hint": axis_label,
                    "translation": list(translation),
                    "tolerance_m": tol,
                }
            )

    return specs


def _periodic_candidate_surface_tags(
    *,
    gamma_out: list[int],
    component_surface_tags: dict[str, list[int]],
    has_airbox: bool,
    all_surface_tags: list[int] | None = None,
) -> list[int]:
    """Return boundary surfaces that may carry axis-periodic constraints."""
    if all_surface_tags:
        return sorted({int(tag) for tag in all_surface_tags})
    if has_airbox:
        return sorted(int(tag) for tag in gamma_out)
    return sorted(
        {
            int(tag)
            for tags in component_surface_tags.values()
            for tag in tags
        }
    )


def _add_periodic_boundary_physical_groups(
    gmsh: object,
    specs: list[dict[str, object]],
    *,
    reserved_markers: set[int],
) -> set[int]:
    """Assign physical boundary markers to periodic surfaces and update specs."""
    periodic_surface_tags: set[int] = set()
    if not specs:
        return periodic_surface_tags

    next_marker = max(reserved_markers | {0}) + 1
    surface_markers: dict[int, int] = {}

    def marker_for_surface(surface_tag: int) -> int:
        nonlocal next_marker
        existing = surface_markers.get(surface_tag)
        if existing is not None:
            return existing
        while next_marker in reserved_markers or next_marker in surface_markers.values():
            next_marker += 1
        marker = next_marker
        surface_markers[surface_tag] = marker
        reserved_markers.add(marker)
        next_marker += 1
        return marker

    for spec in specs:
        master_tag = int(spec["master_tag"])
        slave_tag = int(spec["slave_tag"])
        marker_a = marker_for_surface(master_tag)
        marker_b = marker_for_surface(slave_tag)
        spec["marker_a"] = marker_a
        spec["marker_b"] = marker_b
        periodic_surface_tags.update((master_tag, slave_tag))

    for surface_tag, marker in sorted(surface_markers.items(), key=lambda item: item[1]):
        gmsh.model.addPhysicalGroup(2, [surface_tag], tag=marker)  # type: ignore[attr-defined]
        gmsh.model.setPhysicalName(  # type: ignore[attr-defined]
            2,
            marker,
            f"periodic_boundary_{surface_tag}",
        )

    return periodic_surface_tags


def _scale_periodic_boundary_pairs(
    pairs: list[dict[str, object]],
    *,
    scale: float,
) -> list[dict[str, object]]:
    scaled: list[dict[str, object]] = []
    for pair in pairs:
        item = dict(pair)
        translation = item.get("translation")
        if isinstance(translation, list):
            item["translation"] = [float(value) / scale for value in translation]
        if "tolerance_m" in item:
            item["tolerance_m"] = float(item["tolerance_m"]) / scale
        scaled.append(item)
    return scaled


def _bounding_box_contains(
    outer: tuple[float, float, float, float, float, float],
    inner: tuple[float, float, float, float, float, float],
) -> bool:
    characteristic_length = max(
        *(abs(value) for value in outer),
        *(abs(value) for value in inner),
        outer[3] - outer[0],
        outer[4] - outer[1],
        outer[5] - outer[2],
        1.0,
    )
    tolerance = characteristic_length * 1.0e-7
    return all(
        inner[axis] >= outer[axis] - tolerance
        and inner[axis + 3] <= outer[axis + 3] + tolerance
        for axis in range(3)
    )


def _add_conformal_region_to_occ(
    gmsh: object,
    region: dict[str, object],
    owner_geometry: Geometry,
    *,
    scale: float,
) -> tuple[int, int]:
    shape = world_region_shape(region, owner_geometry)
    center_scaled = tuple(value * scale for value in shape["center"])
    kind = shape.get("kind")
    if kind == "box":
        size = tuple(value * scale for value in shape["size"])
        tag = gmsh.model.occ.addBox(  # type: ignore[attr-defined]
            center_scaled[0] - size[0] / 2.0,
            center_scaled[1] - size[1] / 2.0,
            center_scaled[2] - size[2] / 2.0,
            size[0],
            size[1],
            size[2],
        )
        return (3, int(tag))
    if kind == "cylinder":
        radius = shape["radius"] * scale
        height = shape["height"] * scale
        unit = shape["axis"]
        base = tuple(
            center_scaled[index] - 0.5 * height * unit[index]
            for index in range(3)
        )
        direction = tuple(height * value for value in unit)
        tag = gmsh.model.occ.addCylinder(  # type: ignore[attr-defined]
            base[0],
            base[1],
            base[2],
            direction[0],
            direction[1],
            direction[2],
            radius,
        )
        return (3, int(tag))
    raise ValueError(
        f"automatic conformal object-region meshing supports box/cylinder, got {kind!r}"
    )


def _unwrap_translated_geometry(
    geometry: Geometry,
) -> tuple[Geometry, tuple[float, float, float]]:
    """Unwrap nested Translate nodes into (base_geometry, (dx, dy, dz))."""
    tx = ty = tz = 0.0
    current = geometry
    while isinstance(current, Translate):
        tx += float(current.offset[0])
        ty += float(current.offset[1])
        tz += float(current.offset[2])
        current = current.geometry
    return current, (tx, ty, tz)


def _occ_cumulative_layer_heights(
    n_layers: int,
    length: float,
    *,
    distribution: str = "fixed",
    element_ratio: float = 1.0,
    symmetric: bool = False,
) -> list[float]:
    from ._gmsh_swept import _compute_layer_heights

    fracs = _compute_layer_heights(
        max(1, int(n_layers)),
        max(float(length), 1.0e-18),
        distribution=distribution or "fixed",
        element_ratio=float(element_ratio) if element_ratio is not None else 1.0,
        symmetric=bool(symmetric),
    )
    cum: list[float] = []
    acc = 0.0
    for frac in fracs:
        acc += float(frac)
        cum.append(min(1.0, acc))
    cum[-1] = 1.0
    return cum


def _add_swept_prism_occ_entity(
    gmsh: object,
    base_geom: Geometry,
    offset: tuple[float, float, float],
    *,
    sweep_axis: int,
    n_layers: int,
    distribution: str,
    element_ratio: float,
    symmetric: bool,
    scale: float,
) -> list[tuple[int, int]]:
    occ = gmsh.model.occ  # type: ignore[attr-defined]
    n_layers = max(1, int(n_layers))
    if isinstance(base_geom, Box):
        dims = [float(v) * scale for v in base_geom.size]
        center = [float(v) * scale for v in offset]
        w_axis = int(sweep_axis)
        u_axis = (w_axis + 1) % 3
        v_axis = (w_axis + 2) % 3
        u0 = center[u_axis] - 0.5 * dims[u_axis]
        u1 = center[u_axis] + 0.5 * dims[u_axis]
        v0 = center[v_axis] - 0.5 * dims[v_axis]
        v1 = center[v_axis] + 0.5 * dims[v_axis]
        w0 = center[w_axis] - 0.5 * dims[w_axis]
        l_w = dims[w_axis]

        def _pt(u: float, v: float, w: float) -> tuple[float, float, float]:
            c = [0.0, 0.0, 0.0]
            c[u_axis] = u
            c[v_axis] = v
            c[w_axis] = w
            return (c[0], c[1], c[2])

        p = [
            occ.addPoint(*_pt(u0, v0, w0)),
            occ.addPoint(*_pt(u1, v0, w0)),
            occ.addPoint(*_pt(u1, v1, w0)),
            occ.addPoint(*_pt(u0, v1, w0)),
        ]
        lines = [occ.addLine(p[i], p[(i + 1) % 4]) for i in range(4)]
        cl = occ.addCurveLoop(lines)
        s_base = occ.addPlaneSurface([cl])
        vec = [0.0, 0.0, 0.0]
        vec[w_axis] = l_w
        cum_heights = _occ_cumulative_layer_heights(
            n_layers,
            l_w,
            distribution=distribution,
            element_ratio=element_ratio,
            symmetric=symmetric,
        )
        ext = occ.extrude(
            [(2, s_base)],
            vec[0],
            vec[1],
            vec[2],
            numElements=[1] * n_layers,
            heights=cum_heights,
            recombine=True,
        )
        return [(int(dim), int(tag)) for dim, tag in ext if int(dim) == 3]

    if isinstance(base_geom, Cylinder):
        r = float(base_geom.radius) * scale
        h = float(base_geom.height) * scale
        axis = np.asarray(base_geom.axis, dtype=np.float64)
        axis_norm = float(np.linalg.norm(axis))
        if axis_norm <= 0.0:
            raise ValueError("swept_prism Cylinder requires a non-zero axis")
        unit = axis / axis_norm
        center = np.asarray(offset, dtype=np.float64) * scale
        base_center = center - 0.5 * h * unit
        disk = occ.addDisk(
            float(base_center[0]),
            float(base_center[1]),
            float(base_center[2]),
            r,
            r,
        )
        z_unit = np.array([0.0, 0.0, 1.0], dtype=np.float64)
        dot = float(np.clip(np.dot(z_unit, unit), -1.0, 1.0))
        if abs(dot - 1.0) > 1.0e-9:
            if abs(dot + 1.0) <= 1.0e-9:
                rot_axis = np.array([1.0, 0.0, 0.0], dtype=np.float64)
                angle = math.pi
            else:
                rot_axis = np.cross(z_unit, unit)
                rot_axis /= float(np.linalg.norm(rot_axis))
                angle = math.acos(dot)
            occ.rotate(
                [(2, disk)],
                float(base_center[0]),
                float(base_center[1]),
                float(base_center[2]),
                float(rot_axis[0]),
                float(rot_axis[1]),
                float(rot_axis[2]),
                float(angle),
            )
        cum_heights = _occ_cumulative_layer_heights(
            n_layers,
            h,
            distribution=distribution,
            element_ratio=element_ratio,
            symmetric=symmetric,
        )
        vec = h * unit
        ext = occ.extrude(
            [(2, disk)],
            float(vec[0]),
            float(vec[1]),
            float(vec[2]),
            numElements=[1] * n_layers,
            heights=cum_heights,
            recombine=True,
        )
        return [(int(dim), int(tag)) for dim, tag in ext if int(dim) == 3]

    raise ValueError(
        "swept_prism requires an axis-aligned Box or Cylinder geometry; "
        f"got {type(base_geom).__name__}."
    )


def _apply_swept_hex_transfinite_constraints(
    gmsh: object,
    hex_specs: list[tuple[str, Box, dict[str, object]]],
    component_volume_tags: dict[str, list[int]],
    *,
    default_hmax: float,
    scale: float,
) -> None:
    """Apply transfinite + recombine hex8 constraints onto post-fragment OCC Box volumes."""
    if not hex_specs:
        return
    curve_nodes: dict[int, int] = {}
    curve_grading: dict[int, tuple[str, float]] = {}
    volume_surfaces: list[tuple[int, list[int]]] = []
    quad_opposite_pairs: list[tuple[int, int]] = []

    for geom_name, base_box, spec in hex_specs:
        vols = component_volume_tags.get(geom_name, [])
        if len(vols) != 1:
            raise ValueError(
                f"swept_hex volume '{geom_name}' was fragmented into {len(vols)} sub-volumes; "
                "align touching footprints, add a gap, or use free_tetrahedral/swept_prism."
            )
        v_tag = int(vols[0])
        surfs = sorted(
            {
                abs(int(tag))
                for dim, tag in gmsh.model.getBoundary([(3, v_tag)], oriented=False)  # type: ignore[attr-defined]
                if int(dim) == 2
            }
        )
        if len(surfs) != 6:
            raise ValueError(
                f"swept_hex volume '{geom_name}' has {len(surfs)} faces after OCC fragment "
                "(expected 6 rectangular faces); a partial-footprint touching neighbor split "
                "a face. Align footprints, add a gap, or use free_tetrahedral/swept_prism."
            )
        dims = [float(v) for v in base_box.size]
        req_dir = spec.get("sweep_direction")
        if req_dir in ("x", "y", "z"):
            w_axis = {"x": 0, "y": 1, "z": 2}[str(req_dir)]
        else:
            w_axis = int(np.argmin(np.asarray(dims, dtype=np.float64)))
        n_layers = max(1, int(spec.get("through_thickness_elements") or 1))
        body_hmax = float(spec.get("hmax") or default_hmax)
        if not math.isfinite(body_hmax) or body_hmax <= 0.0:
            body_hmax = float(default_hmax)
        distribution = str(spec.get("through_thickness_distribution") or "fixed").strip().lower()
        element_ratio = float(spec.get("through_thickness_element_ratio") or 1.0)
        symmetric = bool(spec.get("through_thickness_symmetric", False))

        axis_nodes = [
            max(2, int(math.ceil(dims[axis] / body_hmax)) + 1)
            for axis in range(3)
        ]
        axis_nodes[w_axis] = max(2, n_layers + 1)

        vol_curves: set[int] = set()
        for s_tag in surfs:
            s_curves = sorted(
                {
                    abs(int(tag))
                    for dim, tag in gmsh.model.getBoundary([(2, s_tag)], oriented=False)  # type: ignore[attr-defined]
                    if int(dim) == 1
                }
            )
            if len(s_curves) != 4:
                raise ValueError(
                    f"swept_hex volume '{geom_name}' has a face with {len(s_curves)} edges "
                    "after OCC fragment (expected 4); align touching footprints, add a gap, "
                    "or use free_tetrahedral/swept_prism."
                )
            vol_curves.update(s_curves)
            curve_pts = {
                c: {
                    abs(int(pt))
                    for d, pt in gmsh.model.getBoundary([(1, c)], oriented=False)  # type: ignore[attr-defined]
                    if int(d) == 0
                }
                for c in s_curves
            }
            for i in range(4):
                for j in range(i + 1, 4):
                    c1, c2 = s_curves[i], s_curves[j]
                    if curve_pts[c1].isdisjoint(curve_pts[c2]):
                        quad_opposite_pairs.append((c1, c2))

        for c_tag in vol_curves:
            bb = gmsh.model.getBoundingBox(1, c_tag)  # type: ignore[attr-defined]
            spans = [abs(bb[3] - bb[0]), abs(bb[4] - bb[1]), abs(bb[5] - bb[2])]
            c_axis = int(np.argmax(spans))
            target_n = axis_nodes[c_axis]
            prev = curve_nodes.get(c_tag)
            curve_nodes[c_tag] = target_n if prev is None else max(prev, target_n)
            if (
                c_axis == w_axis
                and distribution not in ("fixed", "uniform")
                and abs(element_ratio - 1.0) > 1.0e-6
                and n_layers > 1
            ):
                if symmetric:
                    bump_coef = (
                        1.0 / element_ratio if element_ratio > 1.0 else element_ratio
                    )
                    curve_grading[c_tag] = ("Bump", float(bump_coef))
                else:
                    step_coef = float(element_ratio) ** (1.0 / max(n_layers - 1, 1))
                    pts_oriented = gmsh.model.getBoundary([(1, c_tag)], oriented=True)  # type: ignore[attr-defined]
                    if len(pts_oriented) >= 2:
                        p0_coords = gmsh.model.getValue(0, abs(int(pts_oriented[0][1])), [])  # type: ignore[attr-defined]
                        p1_coords = gmsh.model.getValue(0, abs(int(pts_oriented[1][1])), [])  # type: ignore[attr-defined]
                        if len(p0_coords) == 3 and len(p1_coords) == 3 and p1_coords[w_axis] < p0_coords[w_axis]:
                            step_coef = 1.0 / step_coef
                    curve_grading[c_tag] = ("Progression", float(step_coef))

        volume_surfaces.append((v_tag, surfs))

    # Propagate max node counts across opposite edges so touching hex bodies match cleanly.
    changed = True
    while changed:
        changed = False
        for c1, c2 in quad_opposite_pairs:
            n1 = curve_nodes[c1]
            n2 = curve_nodes[c2]
            if n1 != n2:
                shared_n = max(n1, n2)
                curve_nodes[c1] = shared_n
                curve_nodes[c2] = shared_n
                changed = True

    for c_tag, n_nodes in curve_nodes.items():
        grading = curve_grading.get(c_tag)
        if grading is not None:
            gmsh.model.mesh.setTransfiniteCurve(c_tag, int(n_nodes), meshType=grading[0], coef=grading[1])  # type: ignore[attr-defined]
        else:
            gmsh.model.mesh.setTransfiniteCurve(c_tag, int(n_nodes))  # type: ignore[attr-defined]

    recombined_surfs: set[int] = set()
    for v_tag, surfs in volume_surfaces:
        for s_tag in surfs:
            if s_tag not in recombined_surfs:
                gmsh.model.mesh.setTransfiniteSurface(s_tag)  # type: ignore[attr-defined]
                gmsh.model.mesh.setRecombine(2, s_tag)  # type: ignore[attr-defined]
                recombined_surfs.add(s_tag)
        gmsh.model.mesh.setTransfiniteVolume(v_tag)  # type: ignore[attr-defined]
        gmsh.model.mesh.setRecombine(3, v_tag)  # type: ignore[attr-defined]


def _repair_local_tet_slivers(native_mesh, scale: float) -> bool:
    """Repair small positive Tet4 volumes before extracting any dependent data."""
    tags = native_mesh.getElementsByType(4)[0]
    if not len(tags):
        return False
    volumes = np.asarray(native_mesh.getElementQualities(tags, "volume"))
    if not np.all(np.isfinite(volumes)) or np.any(volumes <= 0):
        return False
    count = int(np.count_nonzero(volumes <= RF_P1_VOLUME_FLOOR_M3 * scale**3))
    if not count:
        return False
    emit_progress(f"Gmsh: optimizing {count} local Tet4 slivers before strict validation")
    native_mesh.optimize("", niter=3)
    return True


def generate_shared_domain_mesh_via_occ(
    geometries: list[Geometry],
    *,
    hmax: float,
    order: int = 1,
    geometry_order: GeometryOrder = "linear",
    airbox: AirboxOptions | None = None,
    options: MeshOptions | None = None,
    object_regions: list[dict[str, object]] | None = None,
    cad_object_ids: dict[str, str] | None = None,
    cad_materials: dict[str, str] | None = None,
    cad_targets: dict | None = None,
    catalog_request: dict | None = None,
    per_geometry_sweep_specs: dict[str, dict[str, object]] | None = None,
) -> SharedDomainMeshResult | dict:
    """Generate a conformal shared-domain mesh with native OCC fragment."""
    if not geometries:
        raise ValueError("at least one geometry is required")

    geometry_order_options(geometry_order)
    gmsh = _import_gmsh()
    gmsh.initialize()
    gmsh.option.setNumber("General.Terminal", 0)

    # Lazy imports to prevent circular references
    from ._gmsh_generators import (
        _configure_gmsh_threads,
        _add_geometry_to_occ,
        _sanitize_csg_mesh_options_for_geometries,
        _scale_airbox_options,
        _extract_quality_metrics,
        _GmshProgressLogger,
        _apply_post_mesh_options,
        _add_airbox_volume_clamp_fields,
    )
    from ._gmsh_fields import _apply_mesh_options
    from ._gmsh_extraction import _extract_mesh_data

    try:
        _configure_gmsh_threads(gmsh)
        gmsh.model.add("shared_domain_occ")

        opts = _sanitize_csg_mesh_options_for_geometries(
            options or MeshOptions(),
            geometries,
            context="shared-domain OCC mesh",
        )
        sweep_specs = dict(per_geometry_sweep_specs or {})
        has_swept_specs = any(
            isinstance(spec, dict)
            and spec.get("mesh_strategy") in {"swept_hex", "swept_prism"}
            for spec in sweep_specs.values()
        )
        if has_swept_specs:
            if int(order) != 1:
                raise ValueError(
                    "multi-object swept meshing currently supports first-order (P1) elements; "
                    "switch FEM polynomial order to 1."
                )
            # Delaunay 3D is required in Gmsh 4.15 for automatic conforming pyramid5
            # transitions on quad faces of swept_hex/swept_prism bodies, and tet-only
            # post-mesh optimizers (Netgen/Relocate3D) must not run on mixed cells.
            opts = _dc_replace(opts, algorithm_3d=1, optimize=None)

        # Use micrometre scaling (1e6) for OCC CAD numerical stability
        SCALE = 1e6
        airbox_scaled = _scale_airbox_options(airbox, SCALE)

        # 1 - Build OCC entities for each geometry
        magnetic_tags: list[tuple[int, int]] = []
        magnetic_tags_by_geometry: dict[str, list[tuple[int, int]]] = {}
        hex_specs_for_transfinite: list[tuple[str, Box, dict[str, object]]] = []

        rod_inputs: dict[str, dict[int, str]] = {}
        for geom in geometries:
            if _requires_rod_provenance(geom):
                rod_inputs[geom.geometry_name] = {}
                comp_tags = _add_geometry_to_occ(
                    gmsh, geom, scale=SCALE, woodpile_owners=rod_inputs[geom.geometry_name],
                )
            else:
                spec = sweep_specs.get(geom.geometry_name)
                strategy = (
                    str(spec.get("mesh_strategy"))
                    if isinstance(spec, dict) and spec.get("mesh_strategy") is not None
                    else None
                )
                if strategy == "swept_prism":
                    base_geom, offset = _unwrap_translated_geometry(geom)
                    if isinstance(base_geom, Box):
                        req_dir = spec.get("sweep_direction") if isinstance(spec, dict) else None
                        if req_dir in ("x", "y", "z"):
                            w_axis = {"x": 0, "y": 1, "z": 2}[str(req_dir)]
                        else:
                            w_axis = int(np.argmin(np.asarray(base_geom.size, dtype=np.float64)))
                    else:
                        w_axis = 2
                    comp_tags = _add_swept_prism_occ_entity(
                        gmsh,
                        base_geom,
                        offset,
                        sweep_axis=w_axis,
                        n_layers=max(1, int(spec.get("through_thickness_elements") or 1))
                        if isinstance(spec, dict)
                        else 1,
                        distribution=str(spec.get("through_thickness_distribution") or "fixed")
                        if isinstance(spec, dict)
                        else "fixed",
                        element_ratio=float(spec.get("through_thickness_element_ratio") or 1.0)
                        if isinstance(spec, dict)
                        else 1.0,
                        symmetric=bool(spec.get("through_thickness_symmetric", False))
                        if isinstance(spec, dict)
                        else False,
                        scale=SCALE,
                    )
                else:
                    if strategy == "swept_hex":
                        base_geom, _offset = _unwrap_translated_geometry(geom)
                        if not isinstance(base_geom, Box):
                            raise ValueError(
                                f"swept_hex on '{geom.geometry_name}' requires an axis-aligned Box "
                                "geometry; use free_tetrahedral for curved CSG or non-box geometries."
                            )
                        hex_specs_for_transfinite.append((geom.geometry_name, base_geom, dict(spec or {})))
                    comp_tags = _add_geometry_to_occ(gmsh, geom, scale=SCALE)
            comp_volume_tags = [(dim, tag) for dim, tag in comp_tags if dim == 3]
            if not comp_volume_tags:
                raise RuntimeError(
                    f"OCC geometry '{geom.geometry_name}' produced no volumes"
                )
            magnetic_tags.extend(comp_volume_tags)
            magnetic_tags_by_geometry[geom.geometry_name] = comp_volume_tags

        geometry_by_name = {geometry.geometry_name: geometry for geometry in geometries}
        conformal_regions = [
            region
            for region in (object_regions or [])
            if region.get("enabled", True)
            and _region_uses_conformal_occ_realization(region)
        ]
        region_tags_by_id: dict[str, tuple[int, int]] = {}
        region_owner_by_id: dict[str, str] = {}
        for region in conformal_regions:
            region_id = str(region.get("region_id", "")).strip()
            owner_geometry_name = str(region.get("owner_geometry_name", "")).strip()
            if not region_id or not owner_geometry_name:
                raise ValueError(
                    "conformal object region requires region_id and owner_geometry_name"
                )
            owner_geometry = geometry_by_name.get(owner_geometry_name)
            if owner_geometry is None:
                raise ValueError(
                    f"conformal object region '{region_id}' references unknown owner geometry "
                    f"'{owner_geometry_name}'"
                )
            region_tags_by_id[region_id] = _add_conformal_region_to_occ(
                gmsh,
                region,
                owner_geometry,
                scale=SCALE,
            )
            region_owner_by_id[region_id] = owner_geometry_name

        gmsh.model.occ.synchronize()

        for region_id, region_dimtag in region_tags_by_id.items():
            owner_bounds = _dimtags_bounding_box(
                gmsh,
                magnetic_tags_by_geometry[region_owner_by_id[region_id]],
            )
            region_bounds = _dimtags_bounding_box(gmsh, [region_dimtag])
            if not _bounding_box_contains(owner_bounds, region_bounds):
                raise ValueError(
                    f"conformal object region '{region_id}' must be fully contained "
                    "inside its owner geometry bounds"
                )

        # 2 - Define Airbox geometry in OCC
        has_airbox = airbox_scaled is not None
        if not has_airbox:
            raise ValueError("Airbox options are required for shared-domain meshing")

        # Compute bounding box of all magnetic bodies
        xmin, ymin, zmin, xmax, ymax, zmax = gmsh.model.getBoundingBox(-1, -1)
        dx, dy, dz = xmax - xmin, ymax - ymin, zmax - zmin
        cx, cy, cz = (xmin + xmax) / 2, (ymin + ymax) / 2, (zmin + zmax) / 2
        pf = airbox_scaled.padding_factor
        airbox_radius: float | None = None

        explicit_size = airbox_scaled.size
        explicit_center = airbox_scaled.center
        if explicit_size is not None:
            ox, oy, oz = explicit_size
            if min(ox, oy, oz) <= 0.0:
                raise ValueError("airbox.size components must be positive")
            if explicit_center is not None:
                cx, cy, cz = explicit_center
            if airbox_scaled.shape == "sphere":
                radius = max(ox, oy, oz) / 2.0
                airbox_radius = float(radius)
                outer_tag = gmsh.model.occ.addSphere(cx, cy, cz, radius)
            else:
                outer_tag = gmsh.model.occ.addBox(
                    cx - ox / 2, cy - oy / 2, cz - oz / 2, ox, oy, oz
                )
        elif airbox_scaled.shape == "sphere":
            R = max(dx, dy, dz) / 2 * pf
            airbox_radius = float(R)
            outer_tag = gmsh.model.occ.addSphere(cx, cy, cz, R)
            ox = oy = oz = 2.0 * R
        else:
            ox, oy, oz = dx * pf, dy * pf, dz * pf
            outer_tag = gmsh.model.occ.addBox(
                cx - ox / 2, cy - oy / 2, cz - oz / 2, ox, oy, oz
            )

        outer_dimtags = [(3, outer_tag)]

        # 3 - Conforming OCC Fragment
        region_input_tags = list(region_tags_by_id.values())
        _result, result_map = gmsh.model.occ.fragment(
            outer_dimtags,
            magnetic_tags + region_input_tags,
        )
        from ._local_rules import prepare_ball_centers
        ball_centers = prepare_ball_centers(gmsh.model.occ, opts.size_fields, SCALE)
        gmsh.model.occ.synchronize()

        if not result_map:
            raise RuntimeError("OCC fragment failed - check geometries")

        # 4 - Identify final volume tags per component
        component_volume_tags: dict[str, list[int]] = {}
        all_magnetic_vols: list[int] = []
        result_map_index = len(outer_dimtags)

        rod_fragments: dict[int, tuple[str, str]] = {}
        for geom in geometries:
            comp_vols: list[int] = []
            input_start = result_map_index
            for _dimtag in magnetic_tags_by_geometry[geom.geometry_name]:
                if result_map_index >= len(result_map):
                    raise RuntimeError("OCC fragment returned an incomplete input map")
                comp_vols.extend(
                    tag for dim, tag in result_map[result_map_index] if dim == 3
                )
                result_map_index += 1
            comp_vols = sorted(set(comp_vols))
            if not comp_vols:
                raise RuntimeError(
                    f"OCC fragment produced no magnetic volumes for '{geom.geometry_name}'"
                )
            if geom.geometry_name in rod_inputs:
                descendants = _woodpile_descendants(
                    geom.geometry_name, magnetic_tags_by_geometry[geom.geometry_name],
                    rod_inputs[geom.geometry_name], result_map[input_start:result_map_index],
                )
                if descendants.keys() & rod_fragments.keys():
                    raise ValueError("woodpile volume is shared between magnetic owners")
                rod_fragments.update(descendants)
            component_volume_tags[geom.geometry_name] = comp_vols
            all_magnetic_vols.extend(comp_vols)

        region_volume_tags: dict[str, list[int]] = {}
        region_result_index = len(outer_dimtags) + len(magnetic_tags)
        for region_id in region_tags_by_id:
            if region_result_index >= len(result_map):
                raise RuntimeError("OCC fragment returned an incomplete object-region map")
            region_vols = sorted(
                {
                    tag
                    for dim, tag in result_map[region_result_index]
                    if dim == 3
                }
            )
            region_result_index += 1
            owner_volumes = set(
                component_volume_tags[region_owner_by_id[region_id]]
            )
            clipped_region_volumes = sorted(set(region_vols).intersection(owner_volumes))
            if not clipped_region_volumes:
                raise ValueError(
                    f"conformal object region '{region_id}' does not intersect "
                    "its owner geometry"
                )
            region_volume_tags[region_id] = clipped_region_volumes

        region_ids = list(region_volume_tags)
        for index, region_id in enumerate(region_ids):
            volumes = set(region_volume_tags[region_id])
            for other_region_id in region_ids[index + 1 :]:
                shared_volumes = volumes.intersection(
                    region_volume_tags[other_region_id]
                )
                if shared_volumes:
                    raise ValueError(
                        "automatic conformal object-region meshing does not support "
                        f"overlapping regions '{region_id}' and '{other_region_id}'"
                    )

        magnetic_volume_set = set(all_magnetic_vols)
        if rod_fragments:
            for name, volumes in component_volume_tags.items():
                if any(tag in rod_fragments and rod_fragments[tag][0] != name for tag in volumes):
                    raise ValueError("woodpile fragment is shared between magnetic owners")
        air_vols = sorted(
            {
                tag
                for dim, tag in result_map[0]
                if dim == 3 and tag not in magnetic_volume_set
            }
        )

        # Validate that we have volumes
        if not all_magnetic_vols:
            raise RuntimeError("OCC fragment produced no magnetic volumes")
        if not air_vols:
            raise RuntimeError(
                "OCC fragment produced no air volumes - check airbox padding/size"
            )

        # CAD fields are installed separately and removed from opts below.
        has_local_rules = opts.has_active_local_rules
        cad_fields = [f for f in opts.size_fields if f.get("kind") == "CadSelection"]
        if catalog_request is not None or cad_fields:
            from ._cad_entities import collect_entities, preview_catalog

            entities = collect_entities(
                gmsh, geometries, component_volume_tags, air_vols,
                cad_object_ids or {}, cad_materials or {}, SCALE,
                region_volume_tags, conformal_regions,
            )
            if catalog_request is not None:
                return preview_catalog(gmsh, entities, catalog_request, SCALE)
        if hex_specs_for_transfinite:
            _apply_swept_hex_transfinite_constraints(
                gmsh,
                hex_specs_for_transfinite,
                component_volume_tags,
                default_hmax=hmax,
                scale=SCALE,
            )

        # 5 - Establish Physical Groups (stable markers for MeshIR)
        component_marker_tags: dict[str, int] = {}
        all_region_volumes = {
            volume
            for volumes in region_volume_tags.values()
            for volume in volumes
        }
        for idx, geom in enumerate(geometries):
            marker = 1 + idx
            component_marker_tags[geom.geometry_name] = marker
            parent_volumes = sorted(
                set(component_volume_tags[geom.geometry_name]) - all_region_volumes
            )
            if not parent_volumes:
                raise ValueError(
                    f"conformal regions consume the complete owner geometry "
                    f"'{geom.geometry_name}'"
                )
            gmsh.model.addPhysicalGroup(
                3,
                parent_volumes,
                tag=marker,
            )
            gmsh.model.setPhysicalName(3, marker, geom.geometry_name)

        object_region_marker_tags: dict[str, int] = {}
        for offset, (region_id, volume_tags) in enumerate(
            region_volume_tags.items(),
            start=1 + len(geometries),
        ):
            object_region_marker_tags[region_id] = offset
            gmsh.model.addPhysicalGroup(3, volume_tags, tag=offset)
            gmsh.model.setPhysicalName(3, offset, region_id)

        air_tag = 1 + len(geometries) + len(region_volume_tags)
        gmsh.model.addPhysicalGroup(3, air_vols, tag=air_tag)
        gmsh.model.setPhysicalName(3, air_tag, "air")

        # Surface markers: Gamma_out and mag_air_interface (plus touching mag-mag interfaces)
        air_boundary = gmsh.model.getBoundary(
            [(3, t) for t in air_vols],
            oriented=False,
        )
        mag_boundary = gmsh.model.getBoundary(
            [(3, t) for t in all_magnetic_vols],
            oriented=False,
        )

        component_surface_tags: dict[str, list[int]] = {}
        component_bounds: dict[
            str,
            tuple[tuple[float, float, float], tuple[float, float, float]],
        ] = {}
        for geom in geometries:
            comp_vols = component_volume_tags[geom.geometry_name]
            comp_boundary = gmsh.model.getBoundary(
                [(3, t) for t in comp_vols],
                oriented=False,
            )
            component_surface_tags[geom.geometry_name] = sorted(
                {abs(tag) for _, tag in comp_boundary}
            )
            bounds = _entity_bounds(gmsh, [(3, tag) for tag in comp_vols])
            if bounds is not None:
                component_bounds[geom.geometry_name] = bounds

        air_surface_tags = {abs(tag) for dim, tag in air_boundary if dim == 2}
        mag_surface_tags = {abs(tag) for dim, tag in mag_boundary if dim == 2}
        air_interface_tags = air_surface_tags & mag_surface_tags
        mag_mag_interface_tags: set[int] = set()
        if len(geometries) > 1:
            comp_surf_sets = [
                set(component_surface_tags.get(geom.geometry_name, ()))
                for geom in geometries
            ]
            for left_idx in range(len(comp_surf_sets)):
                for right_idx in range(left_idx + 1, len(comp_surf_sets)):
                    mag_mag_interface_tags.update(
                        comp_surf_sets[left_idx] & comp_surf_sets[right_idx]
                    )
        interface_tags = air_interface_tags | mag_mag_interface_tags
        gamma_out = sorted(air_surface_tags - air_interface_tags)
        air_interface_list = sorted(air_interface_tags)
        interface_list = sorted(interface_tags)

        # 6 - Graded size field on the airbox
        airbox_field_ids: list[int] = []
        if airbox_scaled.grading_ratio > 1.0 and air_interface_list:
            h_outer = (
                airbox_scaled.maximum_element_size
                if airbox_scaled.maximum_element_size is not None
                else hmax * SCALE * airbox_scaled.grading_ratio ** 4
            )
            default_h_inner = (
                airbox_scaled.minimum_element_size
                if airbox_scaled.minimum_element_size is not None
                else min(hmax * SCALE, h_outer)
            )
            d_outer = _airbox_boundary_distance_from_bbox(
                object_bounds_min=(xmin, ymin, zmin),
                object_bounds_max=(xmax, ymax, zmax),
                airbox_bounds_min=(cx - ox / 2, cy - oy / 2, cz - oz / 2),
                airbox_bounds_max=(cx + ox / 2, cy + oy / 2, cz + oz / 2),
            )
            airbox_bounds_min = (cx - ox / 2, cy - oy / 2, cz - oz / 2)
            airbox_bounds_max = (cx + ox / 2, cy + oy / 2, cz + oz / 2)

            component_size_targets = _component_interface_size_targets(opts)
            covered_interface_tags: set[int] = set()
            fallback_dist_max = max(d_outer, hmax * SCALE)
            for geom in geometries:
                geom_interface = sorted(
                    set(component_surface_tags.get(geom.geometry_name, []))
                    & set(air_interface_list)
                )
                if not geom_interface:
                    continue
                covered_interface_tags.update(geom_interface)
                target = component_size_targets.get(geom.geometry_name)
                h_inner = (
                    default_h_inner
                    if target is None
                    else min(default_h_inner, target * SCALE)
                )
                object_bounds_min, object_bounds_max = component_bounds.get(
                    geom.geometry_name,
                    ((xmin, ymin, zmin), (xmax, ymax, zmax)),
                )
                object_radius = (
                    _radius_from_center_to_bbox_corner(
                        (cx, cy, cz),
                        object_bounds_min,
                        object_bounds_max,
                    )
                    if airbox_scaled.shape == "sphere"
                    else None
                )

                field_id = _add_airbox_grading_field(
                    gmsh,
                    surface_tags=geom_interface,
                    h_inner=h_inner,
                    h_outer=h_outer,
                    grading_ratio=airbox_scaled.grading_ratio,
                    grading_mode=airbox_scaled.grading_mode,
                    dist_max=_airbox_interface_dist_max(
                        default_h_inner=default_h_inner,
                        h_inner=h_inner,
                        fallback_dist_max=fallback_dist_max,
                    ),
                    object_bounds_min=object_bounds_min,
                    object_bounds_max=object_bounds_max,
                    airbox_bounds_min=airbox_bounds_min,
                    airbox_bounds_max=airbox_bounds_max,
                    airbox_shape=airbox_scaled.shape,
                    airbox_center=(cx, cy, cz),
                    object_radius=object_radius,
                    airbox_radius=airbox_radius,
                    air_volume_tags=air_vols,
                )
                if field_id is not None:
                    airbox_field_ids.append(field_id)

            remaining_interface = sorted(set(air_interface_list) - covered_interface_tags)
            if remaining_interface:
                object_radius = (
                    _radius_from_center_to_bbox_corner(
                        (cx, cy, cz),
                        (xmin, ymin, zmin),
                        (xmax, ymax, zmax),
                    )
                    if airbox_scaled.shape == "sphere"
                    else None
                )
                field_id = _add_airbox_grading_field(
                    gmsh,
                    surface_tags=remaining_interface,
                    h_inner=default_h_inner,
                    h_outer=h_outer,
                    grading_ratio=airbox_scaled.grading_ratio,
                    grading_mode=airbox_scaled.grading_mode,
                    dist_max=_airbox_interface_dist_max(
                        default_h_inner=default_h_inner,
                        h_inner=default_h_inner,
                        fallback_dist_max=fallback_dist_max,
                    ),
                    object_bounds_min=(xmin, ymin, zmin),
                    object_bounds_max=(xmax, ymax, zmax),
                    airbox_bounds_min=airbox_bounds_min,
                    airbox_bounds_max=airbox_bounds_max,
                    airbox_shape=airbox_scaled.shape,
                    airbox_center=(cx, cy, cz),
                    object_radius=object_radius,
                    airbox_radius=airbox_radius,
                    air_volume_tags=air_vols,
                )
                if field_id is not None:
                    airbox_field_ids.append(field_id)

        if airbox_scaled is not None:
            interface_set = set(air_interface_list)
            airbox_field_ids.extend(
                add_airbox_feature_fields(
                    gmsh,
                    airbox_scaled,
                    air_volume_tags=air_vols,
                    body_surface_groups={
                        name: sorted(set(tags) & interface_set)
                        for name, tags in component_surface_tags.items()
                    },
                    outer_surface_tags=gamma_out,
                )
            )

        # 7 - Apply Sizing Options & Local Fields
        preexisting = list(airbox_field_ids)
        airbox_lower_bound_field_ids: list[int] = []
        if airbox_scaled is not None:
            clamp_max_fields, clamp_min_fields = _add_airbox_volume_clamp_fields(
                gmsh,
                air_volume_tags=air_vols,
                airbox=airbox_scaled,
            )
            preexisting.extend(clamp_max_fields)
            airbox_lower_bound_field_ids.extend(clamp_min_fields)
        size_field_volumes = component_volume_tags
        if cad_fields:
            from ._cad_fields import apply_cad_fields

            for field in cad_fields:
                field.pop("_cad_hits", None)
            upper, lower, hits = apply_cad_fields(
                gmsh.model, cad_fields, entities, opts, cad_object_ids or {}, cad_targets or {},
                hmax, airbox or AirboxOptions(), SCALE,
            )
            preexisting.extend(upper)
            airbox_lower_bound_field_ids.extend(lower)
            opts = _dc_replace(opts, size_fields=[f for f in opts.size_fields if f["kind"] != "CadSelection"])
        if any(
            field.get("restriction") == AUTOMATIC_AIR_OWNER or (
                field.get("automatic") is True
                and field.get("params", {}).get("GeometryName") == AUTOMATIC_AIR_OWNER
            )
            for field in opts.size_fields
        ):
            if not air_vols or AUTOMATIC_AIR_OWNER in component_volume_tags:
                raise ValueError("automatic mesh requires an unambiguous air volume")
            size_field_volumes = {**component_volume_tags, AUTOMATIC_AIR_OWNER: air_vols}
        report = _apply_mesh_options(
            gmsh,
            hmax * SCALE,
            order,
            opts,
            hscale=SCALE,
            preexisting_field_ids=preexisting,
            preexisting_lower_bound_field_ids=airbox_lower_bound_field_ids,
            component_volume_tags=size_field_volumes,
            ball_centers=ball_centers,
            component_surface_tags=component_surface_tags,
            airbox_maximum_element_size=(
                airbox_scaled.maximum_element_size
                if airbox_scaled is not None
                and airbox_scaled.maximum_element_size is not None
                else None
            ),
        )
        periodic_surface_tags = _periodic_candidate_surface_tags(
            gamma_out=gamma_out,
            component_surface_tags=component_surface_tags,
            has_airbox=has_airbox,
            all_surface_tags=[
                int(tag)
                for dim, tag in gmsh.model.getEntities(2)  # type: ignore[attr-defined]
                if int(dim) == 2
            ],
        )
        periodic_pair_specs = _configure_axis_periodic_surfaces(
            gmsh,
            surface_tags=periodic_surface_tags,
            pair_ids=list(opts.periodic_pair_ids),
        )
        periodic_physical_surfaces = _add_periodic_boundary_physical_groups(
            gmsh,
            periodic_pair_specs,
            reserved_markers={10, int(airbox_scaled.boundary_marker)},
        )
        gamma_out_robin = [
            int(tag) for tag in gamma_out if int(tag) not in periodic_physical_surfaces
        ]
        if gamma_out_robin:
            gmsh.model.addPhysicalGroup(2, gamma_out_robin, tag=airbox_scaled.boundary_marker)
            gmsh.model.setPhysicalName(2, airbox_scaled.boundary_marker, "Gamma_out")
        if interface_list:
            gmsh.model.addPhysicalGroup(2, interface_list, tag=10)
            gmsh.model.setPhysicalName(2, 10, "mag_air_interface")

        from ._gmsh_generators import collect_orphan_entity_diagnostics
        orphan_entities = collect_orphan_entity_diagnostics(gmsh)
        if ball_centers:
            auxiliary = {tag for group in {v[0]: v for v in ball_centers.values()}.values()
                         for tag in group}
            orphan_entities = [entry for entry in orphan_entities
                               if entry["dimension"] != 0 or entry["tag"] not in auxiliary]

        # Rebuild ranges and measurements from the accepted partition only.
        volume_cell_ranges: dict[int, tuple[int, int, int]] = {}
        staged_hits = []

        local_slivers_optimized = False

        def generate_linear() -> MeshData:
            nonlocal local_slivers_optimized
            with _GmshProgressLogger(gmsh):
                gmsh.model.mesh.generate(3)
            # MO-3: libgmsh's Netgen optimizer segfaults (SIGSEGV) if invoked on a
            # mesh containing even a single zero-volume or inverted tetrahedron.
            # Inspect raw tet quality BEFORE post-mesh optimization:
            # - For HXT (algorithm_3d == 10), fail immediately with a retryable
            #   Jacobian error so asset_pipeline switches cleanly to Delaunay (1).
            # - For Delaunay/Frontal, repair zero-volume slivers with Gmsh's native
            #   optimizer first and re-verify before allowing Netgen to run.
            if not has_swept_specs and opts.optimize is not None:
                def _inspect_degenerate_tets() -> tuple[int, float]:
                    etypes_3d, etags_3d, _ = gmsh.model.mesh.getElements(3)
                    tet_tag_arrays = [
                        np.asarray(tags, dtype=np.int64)
                        for etype, tags in zip(etypes_3d, etags_3d, strict=True)
                        if int(etype) in (4, 11) and len(tags) > 0
                    ]
                    if not tet_tag_arrays:
                        return (0, 1.0)
                    all_tet_tags = np.concatenate(tet_tag_arrays)
                    gammas = np.asarray(
                        gmsh.model.mesh.getElementQualities(all_tet_tags.tolist(), "gamma"),
                        dtype=np.float64,
                    )
                    invalid_mask = (~np.isfinite(gammas)) | (gammas <= 1.0e-12)
                    if gammas.size == 0 or not bool(np.any(invalid_mask)):
                        return (0, float(np.nanmin(gammas)) if gammas.size else 1.0)
                    finite_gammas = gammas[np.isfinite(gammas)]
                    min_g = float(np.min(finite_gammas)) if finite_gammas.size else float("nan")
                    return (int(np.sum(invalid_mask)), min_g)

                bad_count, min_gamma = _inspect_degenerate_tets()
                if bad_count > 0:
                    if int(report.algorithm_3d_effective) == 10:
                        raise ValueError(
                            f"HXT produced {bad_count} degenerate tetrahedra with non-positive "
                            f"Jacobian (min gamma={min_gamma:.3e}) before post-mesh optimization"
                        )
                    if str(opts.optimize).strip().lower() == "netgen":
                        gmsh.model.mesh.optimize("Gmsh", force=False, niter=2)
                        bad_count, min_gamma = _inspect_degenerate_tets()
                        if bad_count > 0:
                            raise ValueError(
                                f"OCC 3D mesh retained {bad_count} degenerate tetrahedra with "
                                f"non-positive Jacobian (min gamma={min_gamma:.3e}) before Netgen optimization"
                            )


            if (not has_swept_specs and opts.optimize is None and has_local_rules
                    and report.algorithm_3d_effective in (ALGO_3D_DELAUNAY, ALGO_3D_HXT)):
                local_slivers_optimized = _repair_local_tet_slivers(gmsh.model.mesh, SCALE)
            _apply_post_mesh_options(gmsh, opts)

            # 9 - Extract MeshData and scale back to SI meters
            quality, _pdq = (
                _extract_quality_metrics(gmsh, opts)
                if opts.compute_quality
                else (None, None)
            )
            volume_cell_ranges.clear()
            mesh = _extract_mesh_data(
                gmsh,
                **({"volume_cell_ranges": volume_cell_ranges} if rod_fragments or cad_fields else {}),
                quality=quality,
                has_physical_groups=True,
                per_domain_quality=_pdq,
                periodic_pair_specs=periodic_pair_specs,
            )

            scaled_mesh = _dc_replace(
                mesh,
                nodes=mesh.nodes / SCALE,
                quality=_quality_volumes_in_si(mesh.quality, SCALE),
                per_domain_quality=(
                    {marker: _quality_volumes_in_si(report, SCALE)
                     for marker, report in mesh.per_domain_quality.items()}
                    if mesh.per_domain_quality is not None else None
                ),
                periodic_boundary_pairs=_scale_periodic_boundary_pairs(
                    mesh.periodic_boundary_pairs,
                    scale=SCALE,
                ),
            )

            if cad_fields:
                from ._cad_fields import measure_cad_hits

                # CAD measurements need the linear Line2/Tri3 blocks before
                # elevation. Do not append rejected trials to the Build report.
                staged_hits[:] = [
                    ({}, row, allowed, dict(hit)) for _, row, allowed, hit in hits
                ]
                measure_cad_hits(gmsh.model, staged_hits, scaled_mesh, volume_cell_ranges, SCALE)
            return scaled_mesh

        scaled_mesh = generate_certified_occ_mesh(
            gmsh, generate_linear, geometry_order=geometry_order,
            scale_to_m=1.0 / SCALE, sizing=report,
        )
        if cad_fields:
            for (field, _, _, _), (_, _, _, hit) in zip(hits, staged_hits, strict=True):
                field.setdefault("_cad_hits", []).append(hit)
                field["_gmsh_status"] = "applied"
        if has_swept_specs and scaled_mesh.cell_mesh_parts.size == 0 and scaled_mesh.n_elements > 0:
            scaled_mesh = _dc_replace(scaled_mesh, cell_mesh_parts=np.where(
                scaled_mesh.element_markers == air_tag, "far_air", "magnetic",
            ))
        if has_swept_specs or (
            scaled_mesh.n_elements > 0 and bool(np.any(scaled_mesh.cell_types != "tet4"))
        ):
            scaled_mesh = scaled_mesh.oriented_copy()
        return SharedDomainMeshResult(
            mesh=scaled_mesh,
            component_marker_tags=component_marker_tags,
            component_volume_tags=component_volume_tags,
            component_surface_tags=component_surface_tags,
            interface_surface_tags=interface_list,
            outer_boundary_surface_tags=gamma_out,
            object_region_marker_tags=object_region_marker_tags,
            selector_resolution=[
                *report.selector_resolution,
                *_woodpile_fragment_rows(rod_fragments, volume_cell_ranges),
            ],
            boundary_layer_result=report.boundary_layer_result,
            orphan_entities=orphan_entities,
            local_slivers_optimized=local_slivers_optimized,
            algorithm_3d_requested=report.algorithm_3d_requested,
            algorithm_3d_effective=report.algorithm_3d_effective,
            algorithm_3d_fallback_reason=report.algorithm_3d_fallback_reason,
        )
    finally:
        gmsh.finalize()
