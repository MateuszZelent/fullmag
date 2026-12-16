from __future__ import annotations

import math

import numpy as np
from typing import Any

from fullmag.model._antenna_terminal import antenna_terminal_marker
from fullmag.model.geometry import (
    AntennaLayout,
    ArchWaveguide,
    CPWAntennaLayout,
    MicrostripAntennaLayout,
    SinWaveguide,
    WrinkleShell,
)


def add_arch_waveguide_to_occ(
    gmsh: Any,
    geometry: ArchWaveguide,
    *,
    scale: float = 1.0,
    sections: int = 65,
) -> list[tuple[int, int]]:
    """Create an ArchWaveguide OCC solid from rectangular vertical sections."""
    n_sections = max(3, int(sections))
    length = geometry.length * scale
    width = geometry.width * scale
    height = geometry.height * scale
    arch_height = geometry.arch_height * scale
    z0 = geometry.z0 * scale
    half_l = length * 0.5
    half_w = width * 0.5
    half_h = height * 0.5

    if math.isclose(arch_height, 0.0, abs_tol=max(abs(height), abs(length), 1.0) * 1e-15):
        tag = gmsh.model.occ.addBox(
            -half_l,
            -half_w,
            z0 - half_h,
            length,
            width,
            height,
        )
        return [(3, tag)]

    wires: list[int] = []
    for index in range(n_sections):
        t = index / (n_sections - 1)
        x = -half_l + t * length
        z_center = z0 + arch_height * math.sin(math.pi * t)
        z_min = z_center - half_h
        z_max = z_center + half_h
        points = [
            gmsh.model.occ.addPoint(x, -half_w, z_min),
            gmsh.model.occ.addPoint(x, half_w, z_min),
            gmsh.model.occ.addPoint(x, half_w, z_max),
            gmsh.model.occ.addPoint(x, -half_w, z_max),
        ]
        lines = [
            gmsh.model.occ.addLine(points[0], points[1]),
            gmsh.model.occ.addLine(points[1], points[2]),
            gmsh.model.occ.addLine(points[2], points[3]),
            gmsh.model.occ.addLine(points[3], points[0]),
        ]
        wires.append(gmsh.model.occ.addWire(lines))

    return list(gmsh.model.occ.addThruSections(wires, makeSolid=True, makeRuled=True))


def add_sin_waveguide_to_occ(
    gmsh: Any,
    geometry: SinWaveguide,
    *,
    scale: float = 1.0,
    sections: int | None = None,
) -> list[tuple[int, int]]:
    """Create a SinWaveguide OCC solid from rectangular vertical sections."""
    length = geometry.length * scale
    width = geometry.width * scale
    height = geometry.height * scale
    period = geometry.period * scale
    amplitude = geometry.amplitude * scale
    phase = geometry.phase
    z0 = geometry.z0 * scale
    half_l = length * 0.5
    half_w = width * 0.5
    half_h = height * 0.5

    if math.isclose(amplitude, 0.0, abs_tol=max(abs(height), abs(length), 1.0) * 1e-15):
        tag = gmsh.model.occ.addBox(
            -half_l,
            -half_w,
            z0 - half_h,
            length,
            width,
            height,
        )
        return [(3, tag)]

    if sections is None:
        periods = max(1.0, abs(length / period))
        n_sections = min(257, max(33, int(math.ceil(periods * 24.0)) + 1))
    else:
        n_sections = max(3, int(sections))

    wires: list[int] = []
    for index in range(n_sections):
        t = index / (n_sections - 1)
        x = -half_l + t * length
        z_center = z0 + amplitude * math.sin((2.0 * math.pi / period) * x + phase)
        z_min = z_center - half_h
        z_max = z_center + half_h
        points = [
            gmsh.model.occ.addPoint(x, -half_w, z_min),
            gmsh.model.occ.addPoint(x, half_w, z_min),
            gmsh.model.occ.addPoint(x, half_w, z_max),
            gmsh.model.occ.addPoint(x, -half_w, z_max),
        ]
        lines = [
            gmsh.model.occ.addLine(points[0], points[1]),
            gmsh.model.occ.addLine(points[1], points[2]),
            gmsh.model.occ.addLine(points[2], points[3]),
            gmsh.model.occ.addLine(points[3], points[0]),
        ]
        wires.append(gmsh.model.occ.addWire(lines))

    return list(gmsh.model.occ.addThruSections(wires, makeSolid=True, makeRuled=True))


def add_wrinkle_shell_to_occ(
    gmsh: Any,
    geometry: WrinkleShell,
    *,
    scale: float = 1.0,
    sections_x: int = 65,
    sections_y: int = 17,
) -> list[tuple[int, int]]:
    """Create a constant normal-thickness WrinkleShell OCC solid.

    For 1D ridges ``z = z0 + f(x)`` (invariant along ``y``), builds a smooth
    B-spline normal-offset planar cross-section at ``y = -period_y/2`` and
    extrudes strictly along ``+y`` by ``period_y``. This guarantees identical
    planar end caps on ``y = +/- period_y/2`` for conformal periodic meshing.
    """
    width = geometry.width * scale
    period_y = geometry.period_y * scale
    thickness = geometry.thickness * scale
    z0_scaled = geometry.z0 * scale
    half_w = 0.5 * width
    half_py = 0.5 * period_y
    half_h = 0.5 * thickness

    n_x = max(9, int(sections_x))
    xs = np.linspace(-0.5 * geometry.width, 0.5 * geometry.width, n_x, dtype=np.float64)

    if not geometry.uses_y_coordinate:
        zs = np.asarray(geometry.mid_surface_z(xs, 0.0), dtype=np.float64)
        if float(np.max(np.abs(zs - geometry.z0))) <= max(geometry.thickness, geometry.width, 1.0) * 1.0e-15:
            tag = gmsh.model.occ.addBox(
                -half_w,
                -half_py,
                z0_scaled - half_h,
                width,
                period_y,
                thickness,
            )
            return [(3, tag)]

        normals = np.asarray(geometry.surface_normal(xs, 0.0), dtype=np.float64)
        nx_arr = normals[:, 0]
        nz_arr = normals[:, 2]
        h_half_phys = 0.5 * geometry.thickness
        x_top = (xs + h_half_phys * nx_arr) * scale
        z_top = (zs + h_half_phys * nz_arr) * scale
        x_bot = (xs - h_half_phys * nx_arr) * scale
        z_bot = (zs - h_half_phys * nz_arr) * scale

        y_start = -half_py
        top_pts = [
            gmsh.model.occ.addPoint(float(x_top[i]), y_start, float(z_top[i]))
            for i in range(n_x)
        ]
        bot_pts = [
            gmsh.model.occ.addPoint(float(x_bot[i]), y_start, float(z_bot[i]))
            for i in range(n_x)
        ]
        c_top = gmsh.model.occ.addBSpline(top_pts)
        c_right = gmsh.model.occ.addLine(top_pts[-1], bot_pts[-1])
        c_bot = gmsh.model.occ.addBSpline(list(reversed(bot_pts)))
        c_left = gmsh.model.occ.addLine(bot_pts[0], top_pts[0])
        wire = gmsh.model.occ.addWire([c_top, c_right, c_bot, c_left])
        face = gmsh.model.occ.addPlaneSurface([wire])
        extruded = gmsh.model.occ.extrude([(2, face)], 0.0, period_y, 0.0)
        return [(int(dim), int(tag)) for dim, tag in extruded if int(dim) == 3]

    # General 2D profile z(x, y): loft smooth normal-offset cross-sections along y
    n_y = max(5, int(sections_y))
    ys = np.linspace(-0.5 * geometry.period_y, 0.5 * geometry.period_y, n_y, dtype=np.float64)
    h_half_phys = 0.5 * geometry.thickness
    wires: list[int] = []
    for y_val in ys:
        y_arr = np.full_like(xs, float(y_val))
        zs = np.asarray(geometry.mid_surface_z(xs, y_arr), dtype=np.float64)
        normals = np.asarray(geometry.surface_normal(xs, y_arr), dtype=np.float64)
        x_top = (xs + h_half_phys * normals[:, 0]) * scale
        y_top = (y_arr + h_half_phys * normals[:, 1]) * scale
        z_top = (zs + h_half_phys * normals[:, 2]) * scale
        x_bot = (xs - h_half_phys * normals[:, 0]) * scale
        y_bot = (y_arr - h_half_phys * normals[:, 1]) * scale
        z_bot = (zs - h_half_phys * normals[:, 2]) * scale

        top_pts = [
            gmsh.model.occ.addPoint(float(x_top[i]), float(y_top[i]), float(z_top[i]))
            for i in range(n_x)
        ]
        bot_pts = [
            gmsh.model.occ.addPoint(float(x_bot[i]), float(y_bot[i]), float(z_bot[i]))
            for i in range(n_x)
        ]
        c_top = gmsh.model.occ.addBSpline(top_pts)
        c_right = gmsh.model.occ.addLine(top_pts[-1], bot_pts[-1])
        c_bot = gmsh.model.occ.addBSpline(list(reversed(bot_pts)))
        c_left = gmsh.model.occ.addLine(bot_pts[0], top_pts[0])
        wires.append(gmsh.model.occ.addWire([c_top, c_right, c_bot, c_left]))
    return list(gmsh.model.occ.addThruSections(wires, makeSolid=True, makeRuled=False))


def add_antenna_layout_to_occ(
    gmsh: Any,
    geometry: AntennaLayout,
    *,
    scale: float = 1.0,
) -> list[tuple[int, int]]:
    """Create one finite OCC loft solid for each authored conductor part."""
    return [
        dimtag
        for part_tags in add_antenna_layout_parts_to_occ(
            gmsh,
            geometry,
            scale=scale,
        ).values()
        for dimtag in part_tags
    ]


def add_antenna_layout_parts_to_occ(
    gmsh: Any,
    geometry: AntennaLayout,
    *,
    scale: float = 1.0,
    source_cut_offset_m: float | None = None,
) -> dict[str, list[tuple[int, int]]]:
    """Create OCC loft solids while preserving conductor-part ownership."""
    sections = geometry._sections()
    result: dict[str, list[tuple[int, int]]] = {}
    for part_id in geometry.conductor_part_ids:
        wires: list[int] = []
        for section in sections:
            vertices = section["conductors"][part_id]  # type: ignore[index]
            points = [
                gmsh.model.occ.addPoint(
                    float(vertex[0]) * scale,
                    float(vertex[1]) * scale,
                    float(vertex[2]) * scale,
                )
                for vertex in vertices
            ]
            lines = [
                gmsh.model.occ.addLine(points[index], points[(index + 1) % 4])
                for index in range(4)
            ]
            wires.append(gmsh.model.occ.addWire(lines))
        lofts = gmsh.model.occ.addThruSections(
            wires,
            makeSolid=True,
            makeRuled=True,
        )
        part_tags = [(int(dim), int(tag)) for dim, tag in lofts]
        if not part_tags:
            raise ValueError(
                f"antenna layout '{geometry.geometry_name}' conductor '{part_id}' "
                "has no OCC solid"
            )
        result[part_id] = part_tags
    if isinstance(geometry, MicrostripAntennaLayout) and geometry.closed_loop:
        for side in ("inlet", "outlet"):
            part_id = getattr(geometry, f"{side}_connection_part_id")
            length = getattr(geometry, f"{side}_connection_length_m")
            width = getattr(geometry, f"{side}_connection_width_m")
            offset = getattr(geometry, f"{side}_connection_offset_v_m")
            u0 = -length if side == "inlet" else geometry.length_m
            w0 = -1.5 * geometry.thickness_m - geometry.return_offset_m
            w1 = geometry.thickness_m / 2
            levels = [w0, w1]
            if side == "inlet" and source_cut_offset_m is not None:
                if not -geometry.thickness_m / 2 - geometry.return_offset_m < source_cut_offset_m < -geometry.thickness_m / 2:
                    raise ValueError("source cut must lie strictly between signal and return")
                levels.insert(1, source_cut_offset_m)
            part_tags = []
            for bottom, top in zip(levels, levels[1:]):
                tag = gmsh.model.occ.addBox(u0 * scale, (offset - width / 2) * scale,
                                          bottom * scale, length * scale, width * scale,
                                          (top - bottom) * scale)
                rotation = geometry.transform.rotation_matrix
                translation = geometry.transform.translation_m
                matrix = [value for row in range(3)
                          for value in (*rotation[row], translation[row] * scale)] + [0, 0, 0, 1]
                if matrix != [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]:
                    gmsh.model.occ.affineTransform([(3, tag)], matrix)
                part_tags.append((3, tag))
            result[part_id] = part_tags
    if isinstance(geometry, CPWAntennaLayout) and geometry.closed_loop:
        for part_id, segments in geometry.connection_solids().items():
            part_tags = []
            for index, segment in enumerate(segments):
                sections = [segment["from"]["vertices"], segment["to"]["vertices"]]
                if part_id == geometry.inlet_connection_part_id and index == 0 and source_cut_offset_m is not None:
                    lower = -geometry.inlet_connection_length_m + geometry.inlet_crossbar_length_m
                    if not lower < source_cut_offset_m < 0.0:
                        raise ValueError("GSG source cut must lie strictly inside the central inlet neck")
                    fraction = (source_cut_offset_m - lower) / -lower
                    middle = tuple(tuple(a + fraction * (b - a) for a, b in zip(first, last))
                                   for first, last in zip(sections[0], sections[1]))
                    sections.insert(1, middle)
                for first, last in zip(sections, sections[1:]):
                    wires = []
                    for vertices in (first, last):
                        points = [gmsh.model.occ.addPoint(*(float(v) * scale for v in vertex))
                                  for vertex in vertices]
                        lines = [gmsh.model.occ.addLine(points[i], points[(i + 1) % 4])
                                 for i in range(4)]
                        wires.append(gmsh.model.occ.addWire(lines))
                    part_tags.extend((int(dim), int(tag)) for dim, tag in gmsh.model.occ.addThruSections(
                        wires, makeSolid=True, makeRuled=True))
            if not part_tags:
                raise ValueError("GSG connection has no OCC solid")
            result[part_id] = part_tags
    if geometry.closed_loop:
        solids = [tag for tags in result.values() for tag in tags]
        _, maps = gmsh.model.occ.fragment([solids[0]], solids[1:])
        owners = {}
        position = 0
        for part_id, tags in result.items():
            fragments = sorted({(int(dim), int(tag)) for mapping in maps[position:position + len(tags)]
                                for dim, tag in mapping if int(dim) == 3})
            position += len(tags)
            if not fragments:
                raise ValueError("loop fragmentation lost a conductor part")
            for fragment in fragments:
                if fragment in owners:
                    raise ValueError("loop conductors overlap in volume")
                owners[fragment] = part_id
            result[part_id] = fragments
    if not result:
        raise ValueError(f"antenna layout '{geometry.geometry_name}' has no conductor solids")
    return result


def _surface_center(gmsh: Any, surface_tag: int) -> tuple[float, float, float]:
    """Return a stable geometric center with a bounding-box fallback."""
    for owner in (gmsh.model.occ, gmsh.model):
        getter = getattr(owner, "getCenterOfMass", None)
        if getter is not None:
            try:
                center = getter(2, int(surface_tag))
            except Exception:
                continue
            if len(center) == 3 and all(math.isfinite(float(value)) for value in center):
                return tuple(float(value) for value in center)
    bounds = gmsh.model.getBoundingBox(2, int(surface_tag))
    return tuple(
        0.5 * (float(bounds[index]) + float(bounds[index + 3]))
        for index in range(3)
    )


def _cap_frame_from_quad(
    quad_m: Any,
    adj_quad_m: Any,
    *,
    scale: float,
    characteristic_length: float,
) -> tuple[
    tuple[float, float, float],
    tuple[float, float, float],
    tuple[float, float, float],
    tuple[float, float, float],
    float,
    float,
    float,
]:
    """Compute scaled centroid, orthonormal (u, v, n) frame, half-extents, and tolerance for a 4-vertex cap quad."""
    pts = [
        (float(v[0]) * scale, float(v[1]) * scale, float(v[2]) * scale)
        for v in quad_m
    ]
    adj_pts = [
        (float(v[0]) * scale, float(v[1]) * scale, float(v[2]) * scale)
        for v in adj_quad_m
    ]
    if len(pts) != 4:
        raise ValueError("antenna conductor terminal section must have 4 vertices")

    center = (
        0.25 * sum(p[0] for p in pts),
        0.25 * sum(p[1] for p in pts),
        0.25 * sum(p[2] for p in pts),
    )
    adj_center = (
        0.25 * sum(p[0] for p in adj_pts),
        0.25 * sum(p[1] for p in adj_pts),
        0.25 * sum(p[2] for p in adj_pts),
    )
    seg_dist = math.dist(center, adj_center)

    e1 = (pts[1][0] - pts[0][0], pts[1][1] - pts[0][1], pts[1][2] - pts[0][2])
    e3 = (pts[3][0] - pts[0][0], pts[3][1] - pts[0][1], pts[3][2] - pts[0][2])
    w_len = math.hypot(*e1)
    t_len = math.hypot(*e3)
    cross = (
        e1[1] * e3[2] - e1[2] * e3[1],
        e1[2] * e3[0] - e1[0] * e3[2],
        e1[0] * e3[1] - e1[1] * e3[0],
    )
    cross_len = math.hypot(*cross)
    if w_len <= 0.0 or t_len <= 0.0 or cross_len <= 0.0:
        raise ValueError("antenna conductor terminal cap is degenerate")

    u_axis = (e1[0] / w_len, e1[1] / w_len, e1[2] / w_len)
    n_axis = (cross[0] / cross_len, cross[1] / cross_len, cross[2] / cross_len)
    v_axis = (
        n_axis[1] * u_axis[2] - n_axis[2] * u_axis[1],
        n_axis[2] * u_axis[0] - n_axis[0] * u_axis[2],
        n_axis[0] * u_axis[1] - n_axis[1] * u_axis[0],
    )

    u_half = max(
        abs(sum((p[c] - center[c]) * u_axis[c] for c in range(3))) for p in pts
    )
    v_half = max(
        abs(sum((p[c] - center[c]) * v_axis[c] for c in range(3))) for p in pts
    )
    min_feature = min(w_len, t_len, seg_dist) if seg_dist > 0.0 else min(w_len, t_len)
    max_feature = max(w_len, t_len, abs(characteristic_length))
    tol = min(
        0.05 * min_feature,
        max(max_feature * 1.0e-6, min_feature * 1.0e-4),
    )
    tol = max(tol, min_feature * 1.0e-9)
    return center, u_axis, v_axis, n_axis, u_half, v_half, tol


def _point_lies_on_cap_quad(
    point: tuple[float, float, float],
    center: tuple[float, float, float],
    u_axis: tuple[float, float, float],
    v_axis: tuple[float, float, float],
    n_axis: tuple[float, float, float],
    u_half: float,
    v_half: float,
    tol: float,
) -> bool:
    dx = float(point[0]) - center[0]
    dy = float(point[1]) - center[1]
    dz = float(point[2]) - center[2]
    dn = abs(dx * n_axis[0] + dy * n_axis[1] + dz * n_axis[2])
    if dn > tol:
        return False
    du = abs(dx * u_axis[0] + dy * u_axis[1] + dz * u_axis[2])
    if du > u_half + tol:
        return False
    dv = abs(dx * v_axis[0] + dy * v_axis[1] + dz * v_axis[2])
    return dv <= v_half + tol


def add_antenna_layout_terminal_physical_groups(
    gmsh: Any,
    geometry: AntennaLayout,
    part_tags_by_id: dict[str, list[tuple[int, int]]],
    *,
    scale: float = 1.0,
    object_id: str | None = None,
) -> dict[tuple[str, str], int]:
    """Publish volume and inlet/outlet physical groups for a conductor mesh.

    This helper is intended for the independent conductor mesh (without an
    airbox fragment).  Every boundary surface is assigned exactly one group:
    marker ``1`` for ordinary conductor surfaces, or a stable high marker for
    one terminal face.  Overlapping part ownership or missing terminal caps is
    rejected before mesh generation.
    """
    if geometry.closed_loop:
        parts = (*geometry.conductor_part_ids,
                 geometry.inlet_connection_part_id, geometry.outlet_connection_part_id)
        for marker, part_id in enumerate(parts, 1):
            gmsh.model.addPhysicalGroup(3, [tag for dim, tag in part_tags_by_id[part_id]], tag=marker)
            gmsh.model.setPhysicalName(3, marker, part_id)
        solids = [tag for tags in part_tags_by_id.values() for tag in tags]
        surfaces = [abs(tag) for dim, tag in gmsh.model.getBoundary(solids, combined=True, oriented=False)
                    if dim == 2]
        gmsh.model.addPhysicalGroup(2, surfaces, tag=1)
        gmsh.model.setPhysicalName(2, 1, "loop_exterior")
        markers = {}
        inverse = np.linalg.inv(geometry.transform.rotation_matrix)
        origin = [value * scale for value in geometry.transform.translation_m]
        tolerance = max(geometry.length_m * scale, 1.0) * 1e-12
        for part_id in geometry.conductor_part_ids:
            part_surfaces = {abs(tag) for dim, tag in gmsh.model.getBoundary(
                part_tags_by_id[part_id], combined=True, oriented=False) if dim == 2}
            for selector, side, plane in (("local_u_min", "inlet", 0.0),
                                          ("local_u_max", "outlet", geometry.length_m * scale)):
                bridge_surfaces = {abs(tag) for dim, tag in gmsh.model.getBoundary(
                    part_tags_by_id[getattr(geometry, f"{side}_connection_part_id")],
                    combined=True, oriented=False) if dim == 2}
                selected = sorted(part_surfaces & bridge_surfaces)
                if not selected:
                    raise ValueError(f"loop has no actual {part_id}/{side} contact interface")
                for surface in selected:
                    vertices = gmsh.model.getBoundary([(2, surface)], recursive=True, oriented=False)
                    points = [gmsh.model.getValue(0, abs(tag), []) for dim, tag in vertices if dim == 0]
                    if not points or any(abs(sum(inverse[0][i] * (point[i] - origin[i])
                                                   for i in range(3)) - plane) > tolerance for point in points):
                        raise ValueError("loop contact interface is not on the authored local-u plane")
                    if gmsh.model.occ.getMass(2, surface) <= 0.0:
                        raise ValueError("loop contact interface must have positive area")
                marker = antenna_terminal_marker(object_id or geometry.geometry_name, part_id, selector)
                if marker in {1, 2} or marker in markers.values():
                    raise ValueError("loop terminal marker collision")
                gmsh.model.addPhysicalGroup(2, selected, tag=marker)
                gmsh.model.setPhysicalName(2, marker, f"antenna_terminal:{part_id}:{selector}")
                markers[(part_id, selector)] = marker
        return markers
    all_volume_tags = [
        int(tag)
        for part_tags in part_tags_by_id.values()
        for dim, tag in part_tags
        if int(dim) == 3
    ]
    if not all_volume_tags:
        raise ValueError(
            f"antenna layout '{geometry.geometry_name}' has no volume tags for physical groups"
        )
    gmsh.model.addPhysicalGroup(3, all_volume_tags, tag=1)
    gmsh.model.setPhysicalName(3, 1, "magnetic")

    sections = geometry._sections()
    if len(sections) < 2:
        raise ValueError(
            f"antenna layout '{geometry.geometry_name}' requires at least two cross-sections"
        )
    length = float(geometry.length_m) * scale

    surfaces_by_part: dict[str, list[int]] = {}
    surface_owner: dict[int, str] = {}
    for part_id in geometry.conductor_part_ids:
        volume_tags = [
            (3, int(tag))
            for dim, tag in part_tags_by_id.get(part_id, [])
            if int(dim) == 3
        ]
        surfaces = sorted(
            {
                abs(int(tag))
                for dim, tag in gmsh.model.getBoundary(volume_tags, oriented=False)
                if int(dim) == 2
            }
        )
        if not surfaces:
            raise ValueError(
                f"antenna layout '{geometry.geometry_name}' conductor '{part_id}' "
                "has no boundary surfaces"
            )
        surfaces_by_part[part_id] = surfaces
        for surface_tag in surfaces:
            previous = surface_owner.setdefault(surface_tag, part_id)
            if previous != part_id:
                raise ValueError(
                    f"antenna layout '{geometry.geometry_name}' shares OCC surface "
                    f"{surface_tag} between conductors '{previous}' and '{part_id}'"
                )

    get_value = getattr(gmsh.model, "getValue", None)
    terminal_tags: dict[tuple[str, str], list[int]] = {}
    for part_id, surfaces in surfaces_by_part.items():
        inlet_quad = sections[0]["conductors"][part_id]  # type: ignore[index]
        inlet_adj = sections[1]["conductors"][part_id]  # type: ignore[index]
        outlet_quad = sections[-1]["conductors"][part_id]  # type: ignore[index]
        outlet_adj = sections[-2]["conductors"][part_id]  # type: ignore[index]
        cap_specs = (
            ("local_u_min", inlet_quad, inlet_adj),
            ("local_u_max", outlet_quad, outlet_adj),
        )
        for selector, cap_quad, adj_quad in cap_specs:
            center, u_axis, v_axis, n_axis, u_half, v_half, tol = _cap_frame_from_quad(
                cap_quad,
                adj_quad,
                scale=scale,
                characteristic_length=length,
            )
            selected: list[int] = []
            for surface_tag in surfaces:
                surf_center = _surface_center(gmsh, surface_tag)
                if not _point_lies_on_cap_quad(
                    surf_center, center, u_axis, v_axis, n_axis, u_half, v_half, tol
                ):
                    continue
                if callable(get_value):
                    vertices = gmsh.model.getBoundary(
                        [(2, surface_tag)], recursive=True, oriented=False
                    )
                    corner_pts = [
                        tuple(float(c) for c in get_value(0, abs(int(tag)), []))
                        for dim, tag in vertices
                        if int(dim) == 0
                    ]
                    if not corner_pts or not all(
                        _point_lies_on_cap_quad(
                            pt, center, u_axis, v_axis, n_axis, u_half, v_half, tol
                        )
                        for pt in corner_pts
                    ):
                        continue
                selected.append(surface_tag)
            if not selected:
                raise ValueError(
                    f"antenna layout '{geometry.geometry_name}' conductor '{part_id}' "
                    f"has no OCC surface for terminal selector '{selector}'"
                )
            terminal_tags[(part_id, selector)] = sorted(set(selected))
        if set(terminal_tags[(part_id, "local_u_min")]) & set(
            terminal_tags[(part_id, "local_u_max")]
        ):
            raise ValueError(
                f"antenna layout '{geometry.geometry_name}' conductor '{part_id}' "
                "inlet and outlet terminal surfaces overlap"
            )

    terminal_surface_set = {
        surface_tag
        for selected in terminal_tags.values()
        for surface_tag in selected
    }
    ordinary_surfaces = sorted(
        surface_tag
        for surface_tag in surface_owner
        if surface_tag not in terminal_surface_set
    )
    if ordinary_surfaces:
        gmsh.model.addPhysicalGroup(2, ordinary_surfaces, tag=1)
        gmsh.model.setPhysicalName(2, 1, "magnetic_surface")

    markers: dict[tuple[str, str], int] = {}
    seen_markers: dict[int, tuple[str, str]] = {}
    for (part_id, selector), surfaces in sorted(terminal_tags.items()):
        marker = antenna_terminal_marker(
            geometry.geometry_name if object_id is None else object_id,
            part_id,
            selector,
        )
        previous = seen_markers.get(marker)
        if previous is not None and previous != (part_id, selector):
            raise ValueError(
                f"antenna terminal marker collision {marker} between {previous} "
                f"and {(part_id, selector)}"
            )
        seen_markers[marker] = (part_id, selector)
        gmsh.model.addPhysicalGroup(2, surfaces, tag=marker)
        gmsh.model.setPhysicalName(
            2,
            marker,
            f"antenna_terminal:{part_id}:{selector}",
        )
        markers[(part_id, selector)] = marker
    return markers
