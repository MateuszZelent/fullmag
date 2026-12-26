from __future__ import annotations

from dataclasses import replace as _dc_replace
import math
from pathlib import Path
from typing import Any, Sequence

import numpy as np
from numpy.typing import NDArray

from fullmag._progress import emit_progress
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
    Intersection,
    MAX_ARRAY_INSTANCES_FEM_OCC,
    MicrostripAntennaLayout,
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

from ._gmsh_types import (
    ALGO_2D_FRONTAL_DELAUNAY,
    ALGO_2D_FRONTAL_QUADS,
    ALGO_3D_DELAUNAY,
    ALGO_3D_FRONTAL,
    ALGO_3D_HXT,
    AirboxOptions,
    ComponentDescriptor,
    MeshData,
    MeshOptions,
    validate_periodic_mesh_options,
    resolve_mesh_size_controls,
    SharedDomainMeshResult,
    SizeFieldData,
)
from ._gmsh_infra import (
    _import_gmsh,
    _peel_translate_chain,
    _configure_gmsh_threads,
    _GmshProgressLogger,
    _normalize_scale_xyz,
    _source_hmax_from_scale,
    _scale_mesh_nodes,
    _quality_volumes_in_si,
)
from ._gmsh_extraction import (
    _extract_mesh_data,
    _extract_quality_metrics,
    _extract_gmsh_connectivity,
    _read_mesh_file,
)
from ._gmsh_fields import _apply_mesh_options, _apply_post_mesh_options
from ._gmsh_quadratic import CAD_SUFFIXES, GeometryOrder, apply_occ_geometry, geometry_order_options
from ._gmsh_selectors import collect_orphan_entity_diagnostics
from ._gmsh_airbox import _add_airbox_and_fragment, _add_airbox_geo
from ._gmsh_swept import should_use_swept, generate_swept_mesh, classify_sweepability
from ._gmsh_waveguides import (
    add_antenna_layout_parts_to_occ,
    add_antenna_layout_terminal_physical_groups,
    add_arch_waveguide_to_occ,
    add_antenna_layout_to_occ,
    add_sin_waveguide_to_occ,
    add_wrinkle_shell_to_occ,
)
from ._gmsh_occ import _configure_axis_periodic_surfaces, _scale_periodic_boundary_pairs

from ._gmsh_stl_shells import (
    StlTopologyError,
    merge_owned_stl,
    classify_owned_stl_shells,
    material_shell_volumes,
)

_NO_OP_FIELD_SIZE = 1.0e22


def _algorithm_3d_name(algorithm: int) -> str:
    return {
        ALGO_3D_DELAUNAY: "Delaunay",
        ALGO_3D_FRONTAL: "Frontal",
        ALGO_3D_HXT: "HXT",
    }.get(int(algorithm), str(int(algorithm)))


def _is_stl_boundary_recovery_failure(exc: Exception) -> bool:
    message = str(exc)
    return (
        "PLC Error" in message
        or "segment and a facet intersect" in message
        or "Recovering boundary" in message
        or "Invalid boundary mesh" in message
        or "overlapping facets" in message
    )


def _stl_meshing_retry_algorithm(
    algorithm_3d: int,
    attempted_algorithms: set[int],
    exc: Exception,
) -> int | None:
    message = str(exc)
    is_boundary_recovery_failure = _is_stl_boundary_recovery_failure(exc)
    is_algorithm_failure = "3D mesh failed" in message
    if not is_boundary_recovery_failure and not is_algorithm_failure:
        return None

    if is_algorithm_failure and int(algorithm_3d) == ALGO_3D_HXT:
        candidates = (ALGO_3D_DELAUNAY, ALGO_3D_FRONTAL)
    elif int(algorithm_3d) == ALGO_3D_DELAUNAY:
        candidates = (ALGO_3D_HXT, ALGO_3D_FRONTAL)
    elif int(algorithm_3d) == ALGO_3D_HXT:
        candidates = (ALGO_3D_FRONTAL,)
    elif int(algorithm_3d) == ALGO_3D_FRONTAL:
        candidates = (ALGO_3D_HXT,)
    else:
        candidates = (ALGO_3D_HXT, ALGO_3D_FRONTAL)

    for candidate in candidates:
        if candidate not in attempted_algorithms:
            return candidate
    return None


def _airbox_volume_tags_for_components(
    gmsh: Any,
    component_volume_tags: dict[str, list[int]],
) -> list[int]:
    component_volumes = {
        int(tag)
        for tags in component_volume_tags.values()
        for tag in tags
    }
    all_volumes = [int(tag) for dim, tag in gmsh.model.getEntities(3) if dim == 3]
    return [tag for tag in all_volumes if tag not in component_volumes]


def _named_single_component_volume_tags(
    geometry_name: str | None,
    volume_tags: Sequence[int],
) -> dict[str, list[int]] | None:
    """Bind only the exact volumes created for one geometry generator."""
    if not isinstance(geometry_name, str) or not geometry_name.strip():
        return None
    resolved = list(dict.fromkeys(int(tag) for tag in volume_tags))
    if not resolved:
        return None
    return {geometry_name: resolved}


def _physical_group_volume_tags(gmsh: Any, marker: int) -> list[int]:
    try:
        return [
            int(tag)
            for tag in gmsh.model.getEntitiesForPhysicalGroup(3, int(marker))
        ]
    except Exception:
        return []


def _add_airbox_volume_clamp_fields(
    gmsh: Any,
    *,
    air_volume_tags: list[int],
    airbox: AirboxOptions,
) -> tuple[list[int], list[int]]:
    upper_bound_fields: list[int] = []
    lower_bound_fields: list[int] = []
    if not air_volume_tags:
        return upper_bound_fields, lower_bound_fields

    if airbox.maximum_element_size is not None:
        f_air_max = gmsh.model.mesh.field.add("Constant")
        gmsh.model.mesh.field.setNumbers(f_air_max, "VolumesList", air_volume_tags)
        gmsh.model.mesh.field.setNumber(f_air_max, "VIn", float(airbox.maximum_element_size))
        gmsh.model.mesh.field.setNumber(f_air_max, "VOut", float(_NO_OP_FIELD_SIZE))
        upper_bound_fields.append(f_air_max)

    return upper_bound_fields, lower_bound_fields


def _scale_airbox_options(
    airbox: AirboxOptions | None,
    scale: float,
) -> AirboxOptions | None:
    """Scale explicit airbox dimensions into the active meshing coordinate system.

    OCC mesh generators in this module often scale geometry from SI metres to
    micrometres for numerical robustness.  When an explicit ``airbox.size`` /
    ``airbox.center`` is provided from study metadata (still in SI), we must
    scale those fields too before calling OCC booleans; otherwise OCC receives
    near-zero box dimensions and can fail or create distorted outer domains.
    """
    if airbox is None:
        return None

    size = (
        tuple(float(component) * scale for component in airbox.size)
        if airbox.size is not None
        else None
    )
    center = (
        tuple(float(component) * scale for component in airbox.center)
        if airbox.center is not None
        else None
    )
    maximum_element_size = (
        float(airbox.maximum_element_size) * scale
        if airbox.maximum_element_size is not None
        else None
    )
    minimum_element_size = (
        float(airbox.minimum_element_size) * scale
        if airbox.minimum_element_size is not None
        else None
    )

    return AirboxOptions(
        padding_factor=float(airbox.padding_factor),
        shape=str(airbox.shape),
        grading_ratio=float(airbox.grading_ratio),
        grading_mode=str(airbox.grading_mode),
        boundary_marker=int(airbox.boundary_marker),
        size=size,
        center=center,
        maximum_element_size=maximum_element_size,
        minimum_element_size=minimum_element_size,
        # Dimensionless controls: no coordinate scaling.
        curvature_factor=airbox.curvature_factor,
        narrow_region_resolution=airbox.narrow_region_resolution,
    )


def _sanitize_volume_mesh_options(
    opts: MeshOptions,
    *,
    context: str,
) -> MeshOptions:
    """Guard against cap-pole singularities in thin-body volume meshing.

    ``Mesh.Algorithm=8`` (Frontal for Quads) can produce severe pole-like
    connectivity spikes and poor through-thickness layering on thin films.
    For 3D tetrahedral workflows we consistently prefer Frontal-Delaunay
    triangles on the surface stage.
    """
    if opts.algorithm_2d != ALGO_2D_FRONTAL_QUADS:
        return opts
    emit_progress(
        f"Gmsh: {context}: algorithm_2d=8 (FrontalQuads) is unstable for 3D thin-film volume meshing; "
        "falling back to algorithm_2d=6 (Frontal-Delaunay)"
    )
    return _dc_replace(opts, algorithm_2d=ALGO_2D_FRONTAL_DELAUNAY)


def _geometry_contains_arch_waveguide(geometry: Geometry) -> bool:
    if isinstance(geometry, ArchWaveguide):
        scale = max(abs(geometry.length), abs(geometry.width), abs(geometry.height), 1.0)
        return not math.isclose(geometry.arch_height, 0.0, abs_tol=scale * 1e-15)
    if isinstance(geometry, Translate):
        return _geometry_contains_arch_waveguide(geometry.geometry)
    if isinstance(geometry, Difference):
        return _geometry_contains_arch_waveguide(geometry.base) or _geometry_contains_arch_waveguide(
            geometry.tool
        )
    if isinstance(geometry, (Union, Intersection)):
        return _geometry_contains_arch_waveguide(geometry.a) or _geometry_contains_arch_waveguide(
            geometry.b
        )
    return False


def _sanitize_csg_mesh_options(
    opts: MeshOptions,
    geometry: Geometry,
    *,
    context: str,
) -> MeshOptions:
    resolved = _sanitize_volume_mesh_options(opts, context=context)
    if (
        _geometry_contains_arch_waveguide(geometry)
        and resolved.algorithm_3d == ALGO_3D_DELAUNAY
    ):
        emit_progress(
            f"Gmsh: {context}: algorithm_3d=1 (Delaunay) fails boundary recovery "
            "for lofted ArchWaveguide solids in Gmsh 4.15; falling back to HXT"
        )
        return _dc_replace(resolved, algorithm_3d=ALGO_3D_HXT)
    return resolved


def _sanitize_csg_mesh_options_for_geometries(
    opts: MeshOptions,
    geometries: Sequence[Geometry],
    *,
    context: str,
) -> MeshOptions:
    resolved = _sanitize_volume_mesh_options(opts, context=context)
    if (
        any(_geometry_contains_arch_waveguide(geometry) for geometry in geometries)
        and resolved.algorithm_3d == ALGO_3D_DELAUNAY
    ):
        emit_progress(
            f"Gmsh: {context}: algorithm_3d=1 (Delaunay) fails boundary recovery "
            "for lofted ArchWaveguide solids in Gmsh 4.15; falling back to HXT"
        )
        return _dc_replace(resolved, algorithm_3d=ALGO_3D_HXT)
    return resolved


def generate_mesh(
    geometry: Geometry,
    hmax: float | None = None,
    order: int = 1,
    air_padding: float = 0.0,
    airbox: AirboxOptions | None = None,
    options: MeshOptions | None = None,
    maximum_element_size: float | None = None,
    object_id: str | None = None,
    *,
    geometry_order: GeometryOrder = "linear",
) -> MeshData:
    """Generate a tetrahedral mesh for the given geometry.

    Args:
        geometry: Fullmag geometry descriptor.
        maximum_element_size: Maximum element size (SI metres). ``hmax`` is
                accepted as a compatibility alias.
        order: Finite-element field order (1 = linear, 2 = quadratic).
        geometry_order: Separate CAD interpolation, with opt-in curvature detection.
        air_padding: Scalar padding factor (legacy). Use *airbox* instead.
        airbox: Structured airbox configuration. When given, takes precedence
                over *air_padding*.
        options: Advanced Gmsh options (algorithms, quality, size fields).
        object_id: Immutable owner for antenna terminal markers. Geometry-name
                markers remain the compatibility default for unowned callers.
    """
    geometry_options = geometry_order_options(geometry_order)
    resolved_hmax = maximum_element_size if maximum_element_size is not None else hmax
    if resolved_hmax is None:
        raise TypeError("generate_mesh() requires maximum_element_size")
    resolved_airbox = airbox or (
        AirboxOptions(padding_factor=air_padding) if air_padding > 0 else None
    )
    opts = _sanitize_volume_mesh_options(
        options or MeshOptions(),
        context="volume mesh dispatch",
    )
    validate_periodic_mesh_options(opts, context="volume mesh dispatch")

    # ── Swept mesh dispatch ──
    if should_use_swept(geometry, opts):
        if geometry_options:
            raise ValueError(f"geometry_order={geometry_order!r} requires free tetrahedral OCC meshing")
        n_layers = opts.through_thickness_elements or 6
        distribution = opts.through_thickness_distribution or "fixed"
        element_ratio = opts.through_thickness_element_ratio or 1.0
        symmetric = opts.through_thickness_symmetric
        recombine = opts.sweep_face_meshing == "quadrilateral"
        emit_progress(
            f"Mesh strategy: swept ({n_layers} layers, {distribution}) "
            f"for '{getattr(geometry, 'geometry_name', type(geometry).__name__)}'"
        )
        return generate_swept_mesh(
            geometry, resolved_hmax, n_layers,
            order=order, distribution=distribution,
            element_ratio=element_ratio, symmetric=symmetric,
            recombine=recombine, airbox=resolved_airbox, options=opts,
        )

    # The primitive fast paths omit surface pairing. Route periodic solids
    # through the OCC path that constrains, extracts and certifies the seams.
    if opts.periodic_pair_ids and isinstance(geometry, (Box, Cylinder)):
        return _generate_csg_mesh(
            geometry, resolved_hmax, order, resolved_airbox, options=opts, object_id=object_id,
            **geometry_options,
        )
    if isinstance(geometry, Box):
        return generate_box_mesh(
            geometry.size,
            hmax=resolved_hmax,
            order=order,
            airbox=resolved_airbox,
            options=opts,
            geometry_name=geometry.geometry_name,
            **geometry_options,
        )
    if isinstance(geometry, Cylinder) and geometry.axis == (0.0, 0.0, 1.0):
        return generate_cylinder_mesh(
            geometry.radius,
            geometry.height,
            hmax=resolved_hmax,
            order=order,
            airbox=resolved_airbox,
            options=opts,
            geometry_name=geometry.geometry_name,
            **geometry_options,
        )
    if isinstance(
        geometry,
        (
            Cylinder,
            Cone,
            Torus,
            PolygonPrism,
            Difference,
            Union,
            Intersection,
            Xor,
            Translate,
            Transform,
            SlicePlane,
            Array3D,
            Ellipsoid,
            Ellipse,
            ArchWaveguide,
            SinWaveguide,
            Woodpile,
            WrinkleShell,
            *ANTENNA_LAYOUT_TYPES,
        ),
    ):
        # A chain of Translate wrapping an ImportedGeometry cannot go through
        # the OCC CSG pipeline (OCC cannot ingest STL/NPZ sources). Detect this
        # pattern, mesh the imported file directly, and apply the accumulated
        # translation to the resulting mesh nodes instead.
        if isinstance(geometry, Translate):
            offset, inner = _peel_translate_chain(geometry)
            if isinstance(inner, ImportedGeometry):
                mesh = generate_mesh_from_file(
                    inner.source,
                    hmax=resolved_hmax,
                    order=order,
                    airbox=resolved_airbox,
                    scale=inner.scale,
                    options=opts,
                    geometry_name=geometry.geometry_name,
                    **geometry_options,
                )
                ox, oy, oz = offset
                if ox != 0.0 or oy != 0.0 or oz != 0.0:
                    shift = np.array([ox, oy, oz], dtype=np.float64)
                    mesh = _dc_replace(
                        mesh, nodes=mesh.nodes + shift,
                        quadratic_geometry=(
                            mesh.quadratic_geometry.transformed(shift=shift)
                            if mesh.quadratic_geometry is not None else None
                        ),
                    )
                return mesh
        return _generate_csg_mesh(
            geometry, hmax=resolved_hmax, order=order, airbox=resolved_airbox,
            options=opts, object_id=object_id, **geometry_options,
        )
    if isinstance(geometry, ImportedGeometry):
        return generate_mesh_from_file(
            geometry.source,
            hmax=resolved_hmax,
            order=order,
            air_padding=air_padding,
            airbox=resolved_airbox,
            scale=geometry.scale,
            options=opts,
            geometry_name=geometry.geometry_name,
            **geometry_options,
        )
    raise TypeError(f"unsupported geometry type: {type(geometry)!r}")


def generate_box_mesh(
    size: tuple[float, float, float],
    hmax: float,
    order: int = 1,
    air_padding: float = 0.0,
    airbox: AirboxOptions | None = None,
    options: MeshOptions | None = None,
    geometry_name: str | None = None,
    *,
    geometry_order: GeometryOrder = "linear",
) -> MeshData:
    resolved = airbox or (AirboxOptions(padding_factor=air_padding) if air_padding > 0 else None)
    resolved_scaled = _scale_airbox_options(resolved, 1e6)
    opts = _sanitize_volume_mesh_options(
        options or MeshOptions(),
        context="box mesh",
    )
    SCALE = 1e6  # m → µm for better OCC robustness on thin nano-scale films
    emit_progress("Gmsh: generating box geometry")
    gmsh = _import_gmsh()
    gmsh.initialize()
    gmsh.option.setNumber("General.Terminal", 0)
    try:
        _configure_gmsh_threads(gmsh)
        gmsh.model.add("fullmag_box")
        sx, sy, sz = [dim * SCALE for dim in size]
        body_volume = gmsh.model.occ.addBox(-sx / 2.0, -sy / 2.0, -sz / 2.0, sx, sy, sz)
        gmsh.model.occ.synchronize()
        has_airbox = resolved_scaled is not None
        airbox_field_ids: list[int] = []
        if has_airbox:
            emit_progress("Gmsh: adding airbox domain")
            airbox_field = _add_airbox_and_fragment(
                gmsh, [(3, 1)], resolved_scaled, hmax * SCALE,
            )
            if airbox_field is not None:
                airbox_field_ids.append(airbox_field)
            owner_volumes = _physical_group_volume_tags(gmsh, 1)
        else:
            owner_volumes = [int(body_volume)]
        component_volume_tags = _named_single_component_volume_tags(
            geometry_name,
            owner_volumes,
        )
        emit_progress("Gmsh: generating 3D tetrahedral mesh")
        _apply_mesh_options(
            gmsh,
            hmax * SCALE,
            order,
            opts,
            hscale=SCALE,
            preexisting_field_ids=airbox_field_ids,
            component_volume_tags=component_volume_tags,
            airbox_maximum_element_size=resolved_scaled.maximum_element_size if resolved_scaled is not None and resolved_scaled.maximum_element_size is not None else None,
        )
        with _GmshProgressLogger(gmsh):
            gmsh.model.mesh.generate(3)
        _apply_post_mesh_options(gmsh, opts)
        quality, _pdq = _extract_quality_metrics(gmsh, opts) if opts.compute_quality else (None, None)
        mesh = _extract_mesh_data(gmsh, quality=quality, has_physical_groups=has_airbox, per_domain_quality=_pdq)
        emit_progress(
            f"Gmsh: mesh ready — {mesh.n_nodes} nodes, {mesh.n_elements} elements, {mesh.n_boundary_faces} boundary faces"
        )
        mesh_m = MeshData.from_legacy_tet4(
            nodes=mesh.nodes / SCALE,
            vertex_identity=mesh.vertex_identity,
            elements=mesh.elements,
            element_markers=mesh.element_markers,
            boundary_faces=mesh.boundary_faces,
            boundary_markers=mesh.boundary_markers,
            quality=mesh.quality,
            per_domain_quality=mesh.per_domain_quality,
        )
        return apply_occ_geometry(
            gmsh, mesh_m, geometry_order=geometry_order, scale_to_m=1.0 / SCALE,
        )
    finally:  # pragma: no branch
        gmsh.finalize()


def generate_cylinder_mesh(
    radius: float,
    height: float,
    hmax: float,
    order: int = 1,
    air_padding: float = 0.0,
    airbox: AirboxOptions | None = None,
    options: MeshOptions | None = None,
    geometry_name: str | None = None,
    *,
    geometry_order: GeometryOrder = "linear",
) -> MeshData:
    resolved = airbox or (AirboxOptions(padding_factor=air_padding) if air_padding > 0 else None)
    resolved_scaled = _scale_airbox_options(resolved, 1e6)
    opts = _sanitize_volume_mesh_options(
        options or MeshOptions(),
        context="cylinder mesh",
    )
    SCALE = 1e6  # m → µm for better OCC robustness on thin nano-scale films
    emit_progress("Gmsh: generating cylinder geometry")
    gmsh = _import_gmsh()
    gmsh.initialize()
    gmsh.option.setNumber("General.Terminal", 0)
    try:
        _configure_gmsh_threads(gmsh)
        gmsh.model.add("fullmag_cylinder")
        body_volume = gmsh.model.occ.addCylinder(0.0, 0.0, -height * SCALE / 2.0, 0.0, 0.0, height * SCALE, radius * SCALE)
        gmsh.model.occ.synchronize()
        has_airbox = resolved_scaled is not None
        airbox_field_ids: list[int] = []
        if has_airbox:
            emit_progress("Gmsh: adding airbox domain")
            airbox_field = _add_airbox_and_fragment(
                gmsh, [(3, 1)], resolved_scaled, hmax * SCALE,
            )
            if airbox_field is not None:
                airbox_field_ids.append(airbox_field)
            owner_volumes = _physical_group_volume_tags(gmsh, 1)
        else:
            owner_volumes = [int(body_volume)]
        component_volume_tags = _named_single_component_volume_tags(
            geometry_name,
            owner_volumes,
        )
        emit_progress("Gmsh: generating 3D tetrahedral mesh")
        _apply_mesh_options(
            gmsh,
            hmax * SCALE,
            order,
            opts,
            hscale=SCALE,
            preexisting_field_ids=airbox_field_ids,
            component_volume_tags=component_volume_tags,
            airbox_maximum_element_size=resolved_scaled.maximum_element_size if resolved_scaled is not None and resolved_scaled.maximum_element_size is not None else None,
        )
        with _GmshProgressLogger(gmsh):
            gmsh.model.mesh.generate(3)
        _apply_post_mesh_options(gmsh, opts)
        quality, _pdq = _extract_quality_metrics(gmsh, opts) if opts.compute_quality else (None, None)
        mesh = _extract_mesh_data(gmsh, quality=quality, has_physical_groups=has_airbox, per_domain_quality=_pdq)
        emit_progress(
            f"Gmsh: mesh ready — {mesh.n_nodes} nodes, {mesh.n_elements} elements, {mesh.n_boundary_faces} boundary faces"
        )
        mesh_m = MeshData.from_legacy_tet4(
            nodes=mesh.nodes / SCALE,
            vertex_identity=mesh.vertex_identity,
            elements=mesh.elements,
            element_markers=mesh.element_markers,
            boundary_faces=mesh.boundary_faces,
            boundary_markers=mesh.boundary_markers,
            quality=mesh.quality,
            per_domain_quality=mesh.per_domain_quality,
        )
        return apply_occ_geometry(
            gmsh, mesh_m, geometry_order=geometry_order, scale_to_m=1.0 / SCALE,
        )
    finally:  # pragma: no branch
        gmsh.finalize()


def generate_difference_mesh(
    geometry: Difference,
    hmax: float,
    order: int = 1,
    options: MeshOptions | None = None,
    geometry_name: str | None = None,
    *,
    geometry_order: GeometryOrder = "linear",
) -> MeshData:
    """Mesh a CSG Difference via Gmsh OCC boolean cut.

    OCC has numerical precision limits, so we scale geometry from SI metres
    to micrometres (×1e6) for boolean ops, then scale nodes back (×1e-6).
    """
    opts = _sanitize_volume_mesh_options(
        options or MeshOptions(),
        context="difference mesh",
    )
    SCALE = 1e6  # m → µm
    emit_progress("Gmsh: building OCC difference geometry")
    gmsh = _import_gmsh()
    gmsh.initialize()
    gmsh.option.setNumber("General.Terminal", 0)
    try:
        _configure_gmsh_threads(gmsh)
        gmsh.model.add("fullmag_difference")
        base_tags = _add_geometry_to_occ(gmsh, geometry.base, scale=SCALE)
        tool_tags = _add_geometry_to_occ(gmsh, geometry.tool, scale=SCALE)
        cut_result, _cut_map = gmsh.model.occ.cut(base_tags, tool_tags)
        gmsh.model.occ.synchronize()
        component_volume_tags = _named_single_component_volume_tags(
            geometry_name or geometry.geometry_name,
            [int(tag) for dim, tag in cut_result if int(dim) == 3],
        )
        periodic_pair_specs = _configure_axis_periodic_surfaces(
            gmsh,
            surface_tags=[
                int(tag)
                for dim, tag in gmsh.model.getEntities(2)
                if int(dim) == 2
            ],
            pair_ids=list(opts.periodic_pair_ids),
        )
        emit_progress("Gmsh: generating 3D tetrahedral mesh")
        _apply_mesh_options(
            gmsh,
            hmax * SCALE,
            order,
            opts,
            hscale=SCALE,
            component_volume_tags=component_volume_tags,
        )
        with _GmshProgressLogger(gmsh):
            gmsh.model.mesh.generate(3)
        _apply_post_mesh_options(gmsh, opts)
        quality, _pdq = _extract_quality_metrics(gmsh, opts) if opts.compute_quality else (None, None)
        mesh = _extract_mesh_data(
            gmsh,
            quality=quality,
            per_domain_quality=_pdq,
            periodic_pair_specs=periodic_pair_specs,
        )
        emit_progress(
            f"Gmsh: mesh ready — {mesh.n_nodes} nodes, {mesh.n_elements} elements, {mesh.n_boundary_faces} boundary faces"
        )
        # Scale nodes back to SI metres
        mesh_m = MeshData.from_legacy_tet4(
            nodes=mesh.nodes / SCALE,
            vertex_identity=mesh.vertex_identity,
            elements=mesh.elements,
            element_markers=mesh.element_markers,
            boundary_faces=mesh.boundary_faces,
            boundary_markers=mesh.boundary_markers,
            periodic_boundary_pairs=_scale_periodic_boundary_pairs(
                mesh.periodic_boundary_pairs,
                scale=SCALE,
            ),
            periodic_node_pairs=mesh.periodic_node_pairs,
            quality=quality,
            per_domain_quality=_pdq,
        )
        return apply_occ_geometry(
            gmsh, mesh_m, geometry_order=geometry_order, scale_to_m=1.0 / SCALE,
        )
    finally:  # pragma: no branch
        gmsh.finalize()


def _generate_csg_mesh(
    geometry: Geometry,
    hmax: float,
    order: int = 1,
    airbox: AirboxOptions | None = None,
    options: MeshOptions | None = None,
    object_id: str | None = None,
    *,
    geometry_order: GeometryOrder = "linear",
) -> MeshData:
    """Mesh any geometry type via the generic OCC pipeline.

    Uses micrometre scaling (×1e6) for OCC numerical stability.
    """
    opts = _sanitize_csg_mesh_options(
        options or MeshOptions(),
        geometry,
        context="CSG mesh",
    )
    SCALE = 1e6
    airbox_scaled = _scale_airbox_options(airbox, SCALE)
    emit_progress("Gmsh: building OCC geometry")
    gmsh = _import_gmsh()
    gmsh.initialize()
    gmsh.option.setNumber("General.Terminal", 0)
    try:
        _configure_gmsh_threads(gmsh)
        gmsh.model.add("fullmag_csg")
        antenna_part_tags = None
        if isinstance(geometry, ANTENNA_LAYOUT_TYPES):
            antenna_part_tags = add_antenna_layout_parts_to_occ(
                gmsh,
                geometry,
                scale=SCALE,
            )
            mag_tags = [
                dimtag
                for part_tags in antenna_part_tags.values()
                for dimtag in part_tags
            ]
        else:
            mag_tags = _add_geometry_to_occ(gmsh, geometry, scale=SCALE)
        gmsh.model.occ.synchronize()
        has_airbox = airbox_scaled is not None
        airbox_field_ids: list[int] = []
        component_volume_tags: dict[str, list[int]] | None = None
        component_surface_tags: dict[str, list[int]] | None = None
        if has_airbox:
            emit_progress("Gmsh: adding airbox domain")
            airbox_field = _add_airbox_and_fragment(
                gmsh, mag_tags, airbox_scaled, hmax * SCALE,
            )
            if airbox_field is not None:
                airbox_field_ids.append(airbox_field)
            try:
                magnetic_volumes = list(gmsh.model.getEntitiesForPhysicalGroup(3, 1))
            except Exception:
                magnetic_volumes = []
            try:
                interface_surfaces = list(gmsh.model.getEntitiesForPhysicalGroup(2, 10))
            except Exception:
                interface_surfaces = []
            if magnetic_volumes:
                component_volume_tags = {geometry.geometry_name: [int(tag) for tag in magnetic_volumes]}
            if interface_surfaces:
                component_surface_tags = {geometry.geometry_name: [int(tag) for tag in interface_surfaces]}
        else:
            component_volume_tags = _named_single_component_volume_tags(
                geometry.geometry_name,
                [int(tag) for dim, tag in mag_tags if int(dim) == 3],
            )
            if antenna_part_tags is not None:
                add_antenna_layout_terminal_physical_groups(
                    gmsh,
                    geometry,
                    antenna_part_tags,
                    scale=SCALE,
                    object_id=object_id,
                )
        periodic_pair_specs = _configure_axis_periodic_surfaces(
            gmsh,
            surface_tags=[
                int(tag)
                for dim, tag in gmsh.model.getEntities(2)
                if int(dim) == 2
            ],
            pair_ids=list(opts.periodic_pair_ids),
        )
        emit_progress("Gmsh: generating 3D tetrahedral mesh")
        _apply_mesh_options(
            gmsh,
            hmax * SCALE,
            order,
            opts,
            hscale=SCALE,
            preexisting_field_ids=airbox_field_ids,
            airbox_maximum_element_size=airbox_scaled.maximum_element_size if airbox_scaled is not None and airbox_scaled.maximum_element_size is not None else None,
            component_volume_tags=component_volume_tags,
            component_surface_tags=component_surface_tags,
        )
        with _GmshProgressLogger(gmsh):
            gmsh.model.mesh.generate(3)
        _apply_post_mesh_options(gmsh, opts)
        quality, _pdq = _extract_quality_metrics(gmsh, opts) if opts.compute_quality else (None, None)
        mesh = _extract_mesh_data(
            gmsh,
            quality=quality,
            has_physical_groups=has_airbox or antenna_part_tags is not None,
            per_domain_quality=_pdq,
            periodic_pair_specs=periodic_pair_specs,
        )
        emit_progress(
            f"Gmsh: mesh ready — {mesh.n_nodes} nodes, {mesh.n_elements} elements, {mesh.n_boundary_faces} boundary faces"
        )
        mesh_m = MeshData.from_legacy_tet4(
            nodes=mesh.nodes / SCALE,
            vertex_identity=mesh.vertex_identity,
            elements=mesh.elements,
            element_markers=mesh.element_markers,
            boundary_faces=mesh.boundary_faces,
            boundary_markers=mesh.boundary_markers,
            periodic_boundary_pairs=_scale_periodic_boundary_pairs(
                mesh.periodic_boundary_pairs,
                scale=SCALE,
            ),
            periodic_node_pairs=mesh.periodic_node_pairs,
            quality=quality,
            per_domain_quality=_pdq,
        )
        return apply_occ_geometry(
            gmsh, mesh_m, geometry_order=geometry_order, scale_to_m=1.0 / SCALE,
        )
    finally:  # pragma: no branch
        gmsh.finalize()


def _occ_align_z_to_axis(
    gmsh: Any,
    dim_tags: list[tuple[int, int]],
    axis: tuple[float, float, float],
) -> None:
    """Rotate OCC entities from ``+Z`` onto unit vector ``axis`` about the origin."""
    ax, ay, az = axis
    norm = math.sqrt(ax * ax + ay * ay + az * az)
    if norm <= 0.0:
        return
    ax, ay, az = ax / norm, ay / norm, az / norm
    if az > 1.0 - 1e-12:
        return
    if az < -1.0 + 1e-12:
        gmsh.model.occ.rotate(dim_tags, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, math.pi)
        return
    # cross((0, 0, 1), (ax, ay, az)) = (-ay, ax, 0)
    rx, ry, rz = -ay, ax, 0.0
    angle = math.acos(max(-1.0, min(1.0, az)))
    gmsh.model.occ.rotate(dim_tags, 0.0, 0.0, 0.0, rx, ry, rz, angle)


def _add_geometry_to_occ(
    gmsh: Any,
    geometry: Geometry,
    scale: float = 1.0,
    *,
    woodpile_owners: dict[int, str] | None = None,
) -> list[tuple[int, int]]:
    """Add a geometry primitive to the Gmsh OCC kernel.

    Returns list of (dim, tag) tuples suitable for boolean operations.
    Supports recursive CSG nesting.
    All dimensions are multiplied by `scale` before passing to OCC.
    """
    if isinstance(geometry, Box):
        sx, sy, sz = [d * scale for d in geometry.size]
        tag = gmsh.model.occ.addBox(-sx / 2.0, -sy / 2.0, -sz / 2.0, sx, sy, sz)
        return [(3, tag)]
    if isinstance(geometry, Cylinder):
        r = geometry.radius * scale
        h = geometry.height * scale
        axis = geometry.axis
        base = tuple(-0.5 * h * component for component in axis)
        direction = tuple(h * component for component in axis)
        tag = gmsh.model.occ.addCylinder(
            base[0], base[1], base[2],
            direction[0], direction[1], direction[2],
            r,
        )
        return [(3, tag)]
    if isinstance(geometry, Ellipsoid):
        # OCC: create sphere with max radius, then dilate to ellipsoid
        rmax = max(geometry.rx, geometry.ry, geometry.rz) * scale
        tag = gmsh.model.occ.addSphere(0.0, 0.0, 0.0, rmax)
        fx = (geometry.rx * scale) / rmax
        fy = (geometry.ry * scale) / rmax
        fz = (geometry.rz * scale) / rmax
        gmsh.model.occ.dilate([(3, tag)], 0.0, 0.0, 0.0, fx, fy, fz)
        return [(3, tag)]
    if isinstance(geometry, Ellipse):
        # Elliptical cylinder: create circular cylinder, then dilate x/y
        rmax = max(geometry.rx, geometry.ry) * scale
        h = geometry.height * scale
        tag = gmsh.model.occ.addCylinder(
            0.0, 0.0, -h / 2.0,
            0.0, 0.0, h,
            rmax,
        )
        fx = (geometry.rx * scale) / rmax
        fy = (geometry.ry * scale) / rmax
        gmsh.model.occ.dilate([(3, tag)], 0.0, 0.0, 0.0, fx, fy, 1.0)
        return [(3, tag)]
    if isinstance(geometry, Cone):
        rb = geometry.radius_bottom * scale
        rt = geometry.radius_top * scale
        h = geometry.height * scale
        axis = geometry.axis
        base = tuple(-0.5 * h * component for component in axis)
        direction = tuple(h * component for component in axis)
        tag = gmsh.model.occ.addCone(
            base[0], base[1], base[2],
            direction[0], direction[1], direction[2],
            rb, rt,
        )
        return [(3, tag)]
    if isinstance(geometry, Torus):
        r_maj = geometry.major_radius * scale
        r_min = geometry.minor_radius * scale
        tag = gmsh.model.occ.addTorus(0.0, 0.0, 0.0, r_maj, r_min)
        dim_tags = [(3, tag)]
        _occ_align_z_to_axis(gmsh, dim_tags, geometry.axis)
        return dim_tags
    if isinstance(geometry, PolygonPrism):
        t_scaled = geometry.thickness * scale
        z_bottom = -0.5 * t_scaled
        pts = [
            gmsh.model.occ.addPoint(x * scale, y * scale, z_bottom)
            for x, y in geometry.vertices_xy
        ]
        n_pts = len(pts)
        lines = [
            gmsh.model.occ.addLine(pts[i], pts[(i + 1) % n_pts])
            for i in range(n_pts)
        ]
        wire = gmsh.model.occ.addWire(lines)
        surface = gmsh.model.occ.addPlaneSurface([wire])
        extruded = gmsh.model.occ.extrude([(2, surface)], 0.0, 0.0, t_scaled)
        return [(int(dim), int(tag)) for dim, tag in extruded if int(dim) == 3]
    if isinstance(geometry, ArchWaveguide):
        return add_arch_waveguide_to_occ(gmsh, geometry, scale=scale)
    if isinstance(geometry, SinWaveguide):
        return add_sin_waveguide_to_occ(gmsh, geometry, scale=scale)
    if isinstance(geometry, Woodpile):
        from ._woodpile import add_woodpile_to_occ
        return add_woodpile_to_occ(gmsh, geometry.spec, scale=scale, owners=woodpile_owners)
    if isinstance(geometry, WrinkleShell):
        return add_wrinkle_shell_to_occ(gmsh, geometry, scale=scale)
    if isinstance(geometry, ANTENNA_LAYOUT_TYPES):
        return add_antenna_layout_to_occ(gmsh, geometry, scale=scale)
    if isinstance(geometry, Difference):
        base_tags = _add_geometry_to_occ(gmsh, geometry.base, scale=scale)
        tool_tags = _add_geometry_to_occ(gmsh, geometry.tool, scale=scale)
        result, _ = gmsh.model.occ.cut(base_tags, tool_tags)
        return result
    if isinstance(geometry, Union):
        a_tags = _add_geometry_to_occ(gmsh, geometry.a, scale=scale)
        b_tags = _add_geometry_to_occ(gmsh, geometry.b, scale=scale)
        result, _ = gmsh.model.occ.fuse(a_tags, b_tags)
        return result
    if isinstance(geometry, Intersection):
        a_tags = _add_geometry_to_occ(gmsh, geometry.a, scale=scale)
        b_tags = _add_geometry_to_occ(gmsh, geometry.b, scale=scale)
        result, _ = gmsh.model.occ.intersect(a_tags, b_tags)
        return result
    if isinstance(geometry, Xor):
        left1 = _add_geometry_to_occ(gmsh, geometry.left, scale=scale)
        right1 = _add_geometry_to_occ(gmsh, geometry.right, scale=scale)
        a_minus_b, _ = gmsh.model.occ.cut(left1, right1)
        right2 = _add_geometry_to_occ(gmsh, geometry.right, scale=scale)
        left2 = _add_geometry_to_occ(gmsh, geometry.left, scale=scale)
        b_minus_a, _ = gmsh.model.occ.cut(right2, left2)
        if a_minus_b and b_minus_a:
            result, _ = gmsh.model.occ.fuse(a_minus_b, b_minus_a)
            return result
        return list(a_minus_b) + list(b_minus_a)
    if isinstance(geometry, Translate):
        inner_tags = _add_geometry_to_occ(
            gmsh, geometry.geometry, scale=scale, woodpile_owners=woodpile_owners,
        )
        ox, oy, oz = [d * scale for d in geometry.offset]
        gmsh.model.occ.translate(inner_tags, ox, oy, oz)
        return inner_tags
    if isinstance(geometry, Transform):
        inner_tags = _add_geometry_to_occ(
            gmsh, geometry.child, scale=scale, woodpile_owners=woodpile_owners,
        )
        px, py, pz = (c * scale for c in geometry.pivot)
        tx, ty, tz = (c * scale for c in geometry.translation)
        sx, sy, sz = geometry.scale
        if px != 0.0 or py != 0.0 or pz != 0.0:
            gmsh.model.occ.translate(inner_tags, -px, -py, -pz)
        if sx != 1.0 or sy != 1.0 or sz != 1.0:
            gmsh.model.occ.dilate(inner_tags, 0.0, 0.0, 0.0, sx, sy, sz)
        qx, qy, qz, qw = geometry.rotation_quat
        if qw < 0.0:
            qx, qy, qz, qw = -qx, -qy, -qz, -qw
        vec_norm = math.sqrt(qx * qx + qy * qy + qz * qz)
        if vec_norm > 1e-15:
            angle = 2.0 * math.atan2(vec_norm, qw)
            if abs(angle) > 1e-15:
                gmsh.model.occ.rotate(
                    inner_tags, 0.0, 0.0, 0.0,
                    qx / vec_norm, qy / vec_norm, qz / vec_norm,
                    angle,
                )
        dx, dy, dz = tx + px, ty + py, tz + pz
        if dx != 0.0 or dy != 0.0 or dz != 0.0:
            gmsh.model.occ.translate(inner_tags, dx, dy, dz)
        return inner_tags
    if isinstance(geometry, SlicePlane):
        child_tags = _add_geometry_to_occ(gmsh, geometry.child, scale=scale)
        if not child_tags:
            return []
        bboxes = [gmsh.model.occ.getBoundingBox(dim, tag) for dim, tag in child_tags]
        xmin = min(b[0] for b in bboxes)
        ymin = min(b[1] for b in bboxes)
        zmin = min(b[2] for b in bboxes)
        xmax = max(b[3] for b in bboxes)
        ymax = max(b[4] for b in bboxes)
        zmax = max(b[5] for b in bboxes)
        ox, oy, oz = (c * scale for c in geometry.plane_origin)
        diag = math.sqrt((xmax - xmin) ** 2 + (ymax - ymin) ** 2 + (zmax - zmin) ** 2)
        cx, cy, cz = 0.5 * (xmin + xmax), 0.5 * (ymin + ymax), 0.5 * (zmin + zmax)
        dist = math.sqrt((cx - ox) ** 2 + (cy - oy) ** 2 + (cz - oz) ** 2)
        extent = max(diag, dist, 1.0) * 4.0
        z0_box = 0.0 if geometry.keep_side == "positive" else -extent
        halfspace_tag = gmsh.model.occ.addBox(
            -extent, -extent, z0_box, 2.0 * extent, 2.0 * extent, extent
        )
        hs_tags = [(3, halfspace_tag)]
        _occ_align_z_to_axis(gmsh, hs_tags, geometry.plane_normal)
        if ox != 0.0 or oy != 0.0 or oz != 0.0:
            gmsh.model.occ.translate(hs_tags, ox, oy, oz)
        result, _ = gmsh.model.occ.intersect(child_tags, hs_tags)
        return result
    if isinstance(geometry, Array3D):
        if geometry.total_instances > MAX_ARRAY_INSTANCES_FEM_OCC:
            raise ValueError(
                f"array_occ_instance_limit_exceeded: Array3D has {geometry.total_instances} "
                f"instances, exceeding OCC limit {MAX_ARRAY_INSTANCES_FEM_OCC}"
            )
        proto_tags = _add_geometry_to_occ(gmsh, geometry.child, scale=scale)
        if not proto_tags:
            return []
        bboxes = [gmsh.model.occ.getBoundingBox(dim, tag) for dim, tag in proto_tags]
        child_extent = (
            (max(b[3] for b in bboxes) - min(b[0] for b in bboxes)) / scale,
            (max(b[4] for b in bboxes) - min(b[1] for b in bboxes)) / scale,
            (max(b[5] for b in bboxes) - min(b[2] for b in bboxes)) / scale,
        )
        instance_groups: list[list[tuple[int, int]]] = []
        for (tx, ty, tz), q, (sx, sy, sz) in geometry.instance_transforms(child_extent):
            copied = [(int(d), int(t)) for d, t in gmsh.model.occ.copy(proto_tags)]
            if sx != 1.0 or sy != 1.0 or sz != 1.0:
                gmsh.model.occ.dilate(copied, 0.0, 0.0, 0.0, sx, sy, sz)
            qx, qy, qz, qw = q
            if qw < 0.0:
                qx, qy, qz, qw = -qx, -qy, -qz, -qw
            vec_norm = math.sqrt(qx * qx + qy * qy + qz * qz)
            if vec_norm > 1e-15:
                angle = 2.0 * math.atan2(vec_norm, qw)
                if abs(angle) > 1e-15:
                    gmsh.model.occ.rotate(
                        copied, 0.0, 0.0, 0.0,
                        qx / vec_norm, qy / vec_norm, qz / vec_norm,
                        angle,
                    )
            dx_s, dy_s, dz_s = tx * scale, ty * scale, tz * scale
            if dx_s != 0.0 or dy_s != 0.0 or dz_s != 0.0:
                gmsh.model.occ.translate(copied, dx_s, dy_s, dz_s)
            instance_groups.append(copied)
        gmsh.model.occ.remove(proto_tags, recursive=True)
        if geometry.merge_overlapping and len(instance_groups) > 1:
            fused, _ = gmsh.model.occ.fuse(
                instance_groups[0],
                [dt for grp in instance_groups[1:] for dt in grp],
            )
            return list(fused)
        return [dt for grp in instance_groups for dt in grp]
    if isinstance(geometry, ImportedGeometry):
        # Only CAD formats (STEP/IGES/BREP) can be loaded into the OCC kernel
        # via importShapes. STL and mesh files must go through the GEO pipeline
        # (see generate_mesh for the Translate-over-ImportedGeometry path).
        source = Path(geometry.source)
        suffix = source.suffix.lower()
        if suffix not in CAD_SUFFIXES:
            raise TypeError(
                f"ImportedGeometry source '{source.name}' cannot be used inside a CSG "
                f"boolean operation — only STEP, IGES, and BREP files are supported in "
                f"the OCC kernel. For STL sources, wrap the geometry only in Translate "
                f"(not boolean ops) and call geometry.mesh().build() directly."
            )
        tags = gmsh.model.occ.importShapes(str(source))
        # Apply the effective scale (unit-adjusted) via OCC dilate
        raw_scale = geometry.scale
        if isinstance(raw_scale, (int, float)):
            sx = sy = sz = float(raw_scale) * scale
        else:
            sx, sy, sz = (float(c) * scale for c in raw_scale)
        if sx != 1.0 or sy != 1.0 or sz != 1.0:
            gmsh.model.occ.dilate(tags, 0.0, 0.0, 0.0, sx, sy, sz)
        return list(tags)
    raise TypeError(
        f"unsupported geometry type for OCC meshing: {type(geometry)!r}"
    )


def generate_mesh_from_file(
    source: str | Path,
    hmax: float,
    order: int = 1,
    air_padding: float = 0.0,
    airbox: AirboxOptions | None = None,
    scale: float | tuple[float, float, float] = 1.0,
    options: MeshOptions | None = None,
    *,
    provisional_interface_markers: set[int] | None = None,
    geometry_name: str | None = None,
    geometry_order: GeometryOrder = "linear",
) -> MeshData:
    geometry_options = geometry_order_options(geometry_order)
    resolved = airbox or (AirboxOptions(padding_factor=air_padding) if air_padding > 0 else None)
    opts = options or MeshOptions()
    path = Path(source)
    suffix = path.suffix.lower()
    scale_xyz = _normalize_scale_xyz(scale)
    source_hmax = _source_hmax_from_scale(hmax, scale_xyz)
    if suffix in {".json", ".npz"}:
        emit_progress(f"Loading pre-generated FEM mesh from {path.name}")
        mesh = MeshData.load(path)
        if geometry_order == "quadratic" and mesh.quadratic_geometry is None:
            raise ValueError(f"geometry_order='quadratic' requires geometry points in {path.name}")
        return _scale_mesh_nodes(mesh, scale_xyz)
    if geometry_order == "quadratic" and suffix not in CAD_SUFFIXES:
        raise ValueError(
            f"geometry_order='quadratic' requires OCC CAD or saved quadratic geometry, got {suffix}"
        )
    if suffix in {".msh", ".vtk", ".vtu", ".xdmf"}:
        emit_progress(f"Loading external mesh file {path.name}")
        return _scale_mesh_nodes(_read_mesh_file(path), scale_xyz)
    if suffix in {".step", ".stp", ".iges", ".igs"} or (
        geometry_options and suffix == ".brep"
    ):
        emit_progress(f"Gmsh: meshing CAD file {path.name}")
        return _mesh_cad_file(
            path,
            hmax=source_hmax,
            order=order,
            airbox=resolved,
            scale_xyz=scale_xyz,
            options=opts,
            geometry_name=geometry_name,
            **geometry_options,
        )
    if suffix == ".stl":
        if geometry_order == "auto":
            emit_progress("Gmsh: supplied STL has no CAD curvature, retaining faceted geometry")
        emit_progress(f"Gmsh: meshing STL surface {path.name}")
        return _mesh_stl_surface(
            path,
            hmax=source_hmax,
            order=order,
            airbox=resolved,
            scale_xyz=scale_xyz,
            options=opts,
            provisional_interface_markers=provisional_interface_markers,
            geometry_name=geometry_name,
        )
    raise ValueError(f"unsupported mesh/geometry source format: {path.suffix}")


def _mesh_cad_file(
    path: Path,
    hmax: float,
    order: int,
    airbox: AirboxOptions | None = None,
    scale_xyz: NDArray[np.float64] = np.ones(3),
    options: MeshOptions | None = None,
    geometry_name: str | None = None,
    *,
    geometry_order: GeometryOrder = "linear",
) -> MeshData:
    opts = _sanitize_volume_mesh_options(
        options or MeshOptions(),
        context=f"CAD mesh ({path.name})",
    )
    gmsh = _import_gmsh()
    gmsh.initialize()
    gmsh.option.setNumber("General.Terminal", 0)
    try:
        _configure_gmsh_threads(gmsh)
        gmsh.model.add(path.stem)
        emit_progress("Gmsh: importing CAD shapes")
        imported_entities = gmsh.model.occ.importShapes(str(path))
        gmsh.model.occ.synchronize()
        imported_volumes = [
            int(tag) for dim, tag in imported_entities if int(dim) == 3
        ]
        has_airbox = airbox is not None
        airbox_field_ids: list[int] = []
        if has_airbox:
            emit_progress("Gmsh: adding airbox domain")
            volumes = gmsh.model.getEntities(dim=3)
            airbox_field = _add_airbox_and_fragment(gmsh, volumes, airbox, hmax)
            if airbox_field is not None:
                airbox_field_ids.append(airbox_field)
            owner_volumes = _physical_group_volume_tags(gmsh, 1)
        else:
            owner_volumes = imported_volumes
        component_volume_tags = _named_single_component_volume_tags(
            geometry_name,
            owner_volumes,
        )
        emit_progress("Gmsh: generating 3D tetrahedral mesh")
        _apply_mesh_options(
            gmsh,
            hmax,
            order,
            opts,
            preexisting_field_ids=airbox_field_ids,
            airbox_maximum_element_size=(
                airbox.maximum_element_size if airbox is not None else None
            ),
            component_volume_tags=component_volume_tags,
        )
        with _GmshProgressLogger(gmsh):
            gmsh.model.mesh.generate(3)
        _apply_post_mesh_options(gmsh, opts)
        quality, _pdq = _extract_quality_metrics(gmsh, opts) if opts.compute_quality else (None, None)
        mesh = _scale_mesh_nodes(
            _extract_mesh_data(gmsh, quality=quality, has_physical_groups=has_airbox, per_domain_quality=_pdq),
            scale_xyz,
        )
        emit_progress(
            f"Gmsh: mesh ready — {mesh.n_nodes} nodes, {mesh.n_elements} elements, {mesh.n_boundary_faces} boundary faces"
        )
        return apply_occ_geometry(
            gmsh, mesh, geometry_order=geometry_order, scale_to_m=scale_xyz,
        )
    finally:  # pragma: no branch
        gmsh.finalize()


def _build_stl_volume_model(
    gmsh: Any,
    path: Path,
    *,
    return_topology: bool = False,
    force_reparametrize: bool = False,
    reparametrize_log: list[bool] | None = None,
):
    """Recover strict material domains, retaining nested shells as cavities.

    The default pair remains compatible with adaptive remeshing. Initial mesh
    generation explicitly requests the topology for airbox construction, so the
    expensive geometric classification is shared rather than repeated.
    """
    for reparametrize in ((True,) if force_reparametrize else (False, True)):
        if reparametrize:
            emit_progress('Gmsh: retrying STL geometry recovery with reparametrized surfaces')
            gmsh.clear()
            gmsh.model.add(path.stem)
        owners: dict[int,str] = {}
        emit_progress('Gmsh: importing STL surface')
        merge_owned_stl(gmsh,path,path.stem,owners)
        emit_progress('Gmsh: classifying STL surfaces')
        # Validate actual source triangles before parametrization can fail
        # or before higher-level fallback can reinterpret the domain.
        topology = classify_owned_stl_shells(gmsh,owners,reparametrize=reparametrize)
        emit_progress('Gmsh: creating geometry from classified surfaces')
        try:
            gmsh.model.mesh.createGeometry()
            break
        except Exception as exc:
            if not reparametrize and 'Wrong topology of boundary mesh for parametrization' in str(exc):
                continue
            raise
    if reparametrize_log is not None:
        reparametrize_log.append(reparametrize)
    volume_groups,surface_groups = material_shell_volumes(gmsh,topology)
    volumes = [tag for tags in volume_groups.values() for tag in tags]
    surfaces = [tag for tags in surface_groups.values() for tag in tags]
    return (volumes,surfaces,topology) if return_topology else (volumes,surfaces)


def _mesh_stl_surface(
    path: Path,
    hmax: float,
    order: int,
    airbox: AirboxOptions | None = None,
    scale_xyz: NDArray[np.float64] = np.ones(3),
    options: MeshOptions | None = None,
    provisional_interface_markers: set[int] | None = None,
    geometry_name: str | None = None,
) -> MeshData:
    opts = options or MeshOptions()
    stl_opts = _sanitize_volume_mesh_options(opts, context="STL mesh")
    attempted_algorithms: set[int] = set()
    force_reparametrize = False
    while True:
        attempted_algorithms.add(int(stl_opts.algorithm_3d))
        reparametrize_log: list[bool] = []
        try:
            return _mesh_stl_surface_once(
                path,
                hmax,
                order=order,
                airbox=airbox,
                scale_xyz=scale_xyz,
                options=stl_opts,
                provisional_interface_markers=provisional_interface_markers,
                geometry_name=geometry_name,
                force_reparametrize=force_reparametrize,
                reparametrize_log=reparametrize_log,
            )
        except Exception as exc:
            # Ordinary classified patches can be too large to remesh without
            # folding (overlapping facets between patches). Reparametrized
            # patches are the geometric remedy; try them before another
            # tetrahedralizer, which cannot repair a folded boundary mesh.
            if (_is_stl_boundary_recovery_failure(exc)
                    and reparametrize_log == [False]):
                emit_progress(
                    f"Gmsh: STL boundary mesh is invalid after ordinary surface "
                    f"classification ({exc}); retrying with reparametrized surfaces"
                )
                force_reparametrize = True
                attempted_algorithms.discard(int(stl_opts.algorithm_3d))
                continue
            retry_algorithm = _stl_meshing_retry_algorithm(
                int(stl_opts.algorithm_3d),
                attempted_algorithms,
                exc,
            )
            if retry_algorithm is None:
                raise
            emit_progress(
                "Gmsh: STL meshing failed "
                f"({_algorithm_3d_name(int(stl_opts.algorithm_3d))}: {exc}); "
                f"retrying with {_algorithm_3d_name(retry_algorithm)}"
            )
            stl_opts = _dc_replace(stl_opts, algorithm_3d=retry_algorithm)


def _mesh_stl_surface_once(
    path: Path,
    hmax: float,
    *,
    order: int,
    airbox: AirboxOptions | None,
    scale_xyz: NDArray[np.float64],
    options: MeshOptions,
    provisional_interface_markers: set[int] | None = None,
    geometry_name: str | None = None,
    force_reparametrize: bool = False,
    reparametrize_log: list[bool] | None = None,
) -> MeshData:
    stl_opts = options
    gmsh = _import_gmsh()
    gmsh.initialize()
    gmsh.option.setNumber("General.Terminal", 0)
    try:
        _configure_gmsh_threads(gmsh)
        gmsh.model.add(path.stem)
        body_vols, body_surfs, shell_topology = _build_stl_volume_model(
            gmsh,
            path,
            return_topology=True,
            force_reparametrize=force_reparametrize,
            reparametrize_log=reparametrize_log,
        )
        has_airbox = airbox is not None
        airbox_field_ids: list[int] = []
        if has_airbox:
            emit_progress("Gmsh: adding airbox domain")
            airbox_field = _add_airbox_geo(
                gmsh,body_vols,body_surfs,airbox,hmax,
                component_volume_groups={geometry_name or path.stem:body_vols},
                component_surface_groups={geometry_name or path.stem:body_surfs},
                shell_topology=shell_topology,
            )
            if airbox_field is not None:
                airbox_field_ids.append(airbox_field)
        component_volume_tags = _named_single_component_volume_tags(
            geometry_name,
            body_vols,
        )
        emit_progress("Gmsh: generating 3D tetrahedral mesh")
        _apply_mesh_options(
            gmsh,
            hmax,
            order,
            stl_opts,
            preexisting_field_ids=airbox_field_ids,
            airbox_maximum_element_size=airbox.maximum_element_size if airbox is not None else None,
            component_volume_tags=component_volume_tags,
        )
        with _GmshProgressLogger(gmsh):
            gmsh.model.mesh.generate(3)
        _apply_post_mesh_options(gmsh, stl_opts)
        quality, _pdq = (
            _extract_quality_metrics(gmsh, stl_opts) if stl_opts.compute_quality else (None, None)
        )
        mesh = _scale_mesh_nodes(
            _extract_mesh_data(
                gmsh,
                quality=quality,
                has_physical_groups=has_airbox,
                per_domain_quality=_pdq,
                provisional_interface_markers=provisional_interface_markers,
            ),
            scale_xyz,
        )
        emit_progress(
            f"Gmsh: mesh ready — {mesh.n_nodes} nodes, {mesh.n_elements} elements, {mesh.n_boundary_faces} boundary faces"
        )
        return mesh
    finally:  # pragma: no branch
        gmsh.finalize()


# ---------------------------------------------------------------------------
# Component-aware shared-domain mesh generation (Commit 1)
# ---------------------------------------------------------------------------


def _build_stl_volume_model_for_component(
    gmsh: Any,
    path: Path,
) -> tuple[list[int],list[int]]:
    """Legacy single-component importer using the same strict shell rules."""
    owners: dict[int,str] = {}
    merge_owned_stl(gmsh,path,path.stem,owners)
    topology = classify_owned_stl_shells(gmsh,owners)
    gmsh.model.mesh.createGeometry()
    volume_groups,surface_groups = material_shell_volumes(gmsh,topology)
    return volume_groups[path.stem],surface_groups[path.stem]


def _stl_work_coordinate_scale(options: MeshOptions) -> float:
    """Condition typed numeric sizing without reinterpreting raw Gmsh fields."""
    supported = {
        "ComponentVolumeConstant", "ComponentRestrictedBox",
        "ComponentRestrictedRectangularPerimeter", "ComponentRestrictedCylinder",
        "ComponentRestrictedSphere", "ComponentRestrictedGradedBox",
        "ComponentRestrictedGradedCylinder", "ComponentRestrictedGradedSphere",
        "AxisAlignedBoxDistanceThreshold", "EdgeDistanceThreshold",
        "CornerDistanceThreshold", "BoundsSurfaceThreshold",
    }
    # Optional selectors and feature controls currently evaluate in their own
    # SI frame. Keep that contract until their adapters support work units.
    controls = resolve_mesh_size_controls(options)
    if (
        options.boundary_layer_target_surface_selectors
        or options.boundary_layer_target_curve_selectors
        or int(controls["resolved_size_from_curvature"]) > 0
        or int(controls["resolved_narrow_regions"]) > 0
    ):
        return 1.0
    # The existing lower-only field stack and arbitrary expressions have their
    # own coordinate contracts. Retain their SI behavior rather than guessing.
    if options.lower_bound_fields or any(
        config.get("kind") not in supported for config in options.size_fields
    ):
        return 1.0
    return 1e6


def _scale_stl_source_nodes(gmsh: Any, coordinate_scale: float) -> None:
    if coordinate_scale != 1.0:
        gmsh.model.mesh.affineTransform([
            coordinate_scale,0.,0.,0., 0.,coordinate_scale,0.,0.,
            0.,0.,coordinate_scale,0.,
        ])


def _stl_mesh_in_si(mesh: MeshData, coordinate_scale: float) -> MeshData:
    if coordinate_scale == 1.0:
        return mesh
    return _dc_replace(
        mesh,
        nodes=mesh.nodes / coordinate_scale,
        quality=_quality_volumes_in_si(mesh.quality, coordinate_scale),
        per_domain_quality=(
            {marker: _quality_volumes_in_si(report, coordinate_scale)
             for marker, report in mesh.per_domain_quality.items()}
            if mesh.per_domain_quality is not None else None
        ),
    )


def _build_stl_volume_models_for_components(
    gmsh: Any,
    components: list[ComponentDescriptor],
    *,
    return_topology: bool = False,
    coordinate_scale: float = 1.0,
    force_reparametrize: bool = False,
    reparametrize_log: list[bool] | None = None,
):
    """Recover owned STL shells with a bounded geometry-parametrization retry."""
    names = [component.geometry_name for component in components]
    if len(names) != len(set(names)):
        raise StlTopologyError('STL source-component identities must be unique')
    # Sparse closed surfaces can stall Gmsh's forced single-map partitioning.
    # Use ordinary classified patches first, matching the single-STL importer.
    for reparametrize in ((True,) if force_reparametrize else (False, True)):
        if reparametrize:
            emit_progress('Gmsh: retrying component STL geometry with reparametrized surfaces')
            gmsh.clear()
            gmsh.model.add('shared_domain_components')
        owners: dict[int,str] = {}
        for component in components:
            merge_owned_stl(gmsh,component.stl_path,component.geometry_name,owners)
        # Every retry imports fresh source nodes, so SI conditioning is applied once.
        _scale_stl_source_nodes(gmsh, coordinate_scale)
        topology = classify_owned_stl_shells(gmsh,owners,reparametrize=reparametrize)
        try:
            gmsh.model.mesh.createGeometry()
            break
        except Exception as exc:
            if (not reparametrize
                    and 'Wrong topology of boundary mesh for parametrization' in str(exc)):
                continue
            raise
    if reparametrize_log is not None:
        reparametrize_log.append(reparametrize)
    volumes,surfaces = material_shell_volumes(gmsh,topology)
    if set(volumes) != set(names):
        raise StlTopologyError('Could not recover all imported STL source-component identities')
    # Physical marker ordering follows the authored component order.
    volumes = {name:volumes[name] for name in names}
    surfaces = {name:surfaces[name] for name in names}
    return (volumes,surfaces,topology) if return_topology else (volumes,surfaces)


def generate_shared_domain_mesh_from_components(
    components: list[ComponentDescriptor],
    *,
    hmax: float,
    order: int = 1,
    geometry_order: GeometryOrder = "linear",
    airbox: AirboxOptions | None = None,
    options: MeshOptions | None = None,
) -> SharedDomainMeshResult:
    """Generate a shared-domain FEM mesh with per-component identity preserved.

    Instead of concatenating all geometries into one anonymous STL file, each
    component is imported as a separate set of GEO entities.  The resulting
    volume → geometry_name mapping is established *before* mesh generation,
    giving downstream code a stable identity without bbox/centroid heuristics.
    """
    if geometry_order_options(geometry_order):
        if geometry_order == "quadratic":
            raise ValueError("geometry_order='quadratic' is unavailable for STL components")
        emit_progress("Gmsh: supplied STL components have no CAD curvature, retaining facets")
    reparametrize_log: list[bool] = []
    try:
        return _generate_shared_domain_mesh_from_components_once(
            components,
            hmax=hmax,
            order=order,
            airbox=airbox,
            options=options,
            force_reparametrize=False,
            reparametrize_log=reparametrize_log,
        )
    except Exception as exc:
        # Ordinary classified patches can be too large to remesh without
        # folding; Gmsh then rejects overlapping boundary facets. Rebuild
        # the shells from reparametrized patches before any fallback.
        if not (_is_stl_boundary_recovery_failure(exc) and reparametrize_log == [False]):
            raise
        emit_progress(
            f"Gmsh: component STL boundary mesh is invalid after ordinary surface "
            f"classification ({exc}); retrying with reparametrized surfaces"
        )
    return _generate_shared_domain_mesh_from_components_once(
        components,
        hmax=hmax,
        order=order,
        airbox=airbox,
        options=options,
        force_reparametrize=True,
        reparametrize_log=None,
    )


def _generate_shared_domain_mesh_from_components_once(
    components: list[ComponentDescriptor],
    *,
    hmax: float,
    order: int,
    airbox: AirboxOptions | None,
    options: MeshOptions | None,
    force_reparametrize: bool,
    reparametrize_log: list[bool] | None,
) -> SharedDomainMeshResult:
    if not components:
        raise ValueError("at least one component is required")

    opts = options or MeshOptions()
    shared_stl_opts = _sanitize_volume_mesh_options(
        opts,
        context="shared-domain STL mesh",
    )
    coordinate_scale = _stl_work_coordinate_scale(shared_stl_opts)
    hmax = hmax * coordinate_scale
    airbox = _scale_airbox_options(airbox, coordinate_scale)
    emit_progress(f"Gmsh: STL working coordinate scale from SI = {coordinate_scale:g}")
    gmsh = _import_gmsh()
    gmsh.initialize()
    gmsh.option.setNumber("General.Terminal", 0)
    try:
        _configure_gmsh_threads(gmsh)
        gmsh.model.add("shared_domain_components")

        all_body_vols: list[int] = []
        all_body_surfs: list[int] = []
        component_marker_tags: dict[str, int] = {}
        component_volume_tags: dict[str, list[int]] = {}
        component_surface_tags: dict[str, list[int]] = {}

        component_volume_tags, component_surface_tags, shell_topology = _build_stl_volume_models_for_components(
            gmsh,
            components,
            return_topology=True,
            coordinate_scale=coordinate_scale,
            force_reparametrize=force_reparametrize,
            reparametrize_log=reparametrize_log,
        )
        for component_index, comp in enumerate(components, start=1):
            new_vols = component_volume_tags[comp.geometry_name]
            new_surfs = component_surface_tags[comp.geometry_name]
            component_marker_tags[comp.geometry_name] = component_index
            all_body_vols.extend(new_vols)
            all_body_surfs.extend(new_surfs)

            emit_progress(
                f"Component '{comp.geometry_name}': "
                f"{len(new_vols)} volume(s), {len(new_surfs)} surface(s)"
            )

        has_airbox = airbox is not None
        airbox_field_ids: list[int] = []
        airbox_lower_bound_field_ids: list[int] = []
        interface_surface_tags: list[int] = list(all_body_surfs)
        outer_boundary_surface_tags: list[int] = []

        if has_airbox:
            emit_progress("Gmsh: adding airbox domain around components")
            airbox_field = _add_airbox_geo(
                gmsh,
                all_body_vols,
                all_body_surfs,
                airbox,
                hmax,
                component_volume_groups=component_volume_tags,
                component_surface_groups=component_surface_tags,
                mesh_options=shared_stl_opts,
                shell_topology=shell_topology,
            )
            if airbox_field is not None:
                airbox_field_ids.append(airbox_field)
            air_volume_tags = _airbox_volume_tags_for_components(gmsh, component_volume_tags)
            clamp_max_fields, clamp_min_fields = _add_airbox_volume_clamp_fields(
                gmsh,
                air_volume_tags=air_volume_tags,
                airbox=airbox,
            )
            airbox_field_ids.extend(clamp_max_fields)
            airbox_lower_bound_field_ids.extend(clamp_min_fields)
            # The airbox creates 6 outer boundary surfaces — collect them
            for _, phys_tag in gmsh.model.getPhysicalGroups(dim=2):
                if phys_tag == airbox.boundary_marker:
                    entities = gmsh.model.getEntitiesForPhysicalGroup(2, phys_tag)
                    outer_boundary_surface_tags = list(entities)
                    break
        else:
            for comp in components:
                marker = component_marker_tags[comp.geometry_name]
                gmsh.model.addPhysicalGroup(
                    3,component_volume_tags[comp.geometry_name],tag=marker)
                gmsh.model.setPhysicalName(3,marker,comp.geometry_name)

        emit_progress("Gmsh: generating 3D tetrahedral mesh (component-aware)")
        application_report = _apply_mesh_options(
            gmsh,
            hmax,
            order,
            shared_stl_opts,
            hscale=coordinate_scale,
            preexisting_field_ids=airbox_field_ids,
            preexisting_lower_bound_field_ids=airbox_lower_bound_field_ids,
            component_volume_tags=component_volume_tags,
            component_surface_tags=component_surface_tags,
            airbox_maximum_element_size=airbox.maximum_element_size if airbox is not None else None,
        )
        orphan_entities = collect_orphan_entity_diagnostics(gmsh)
        with _GmshProgressLogger(gmsh):
            gmsh.model.mesh.generate(3)
        _apply_post_mesh_options(gmsh, shared_stl_opts)
        quality, per_domain_quality = (
            _extract_quality_metrics(gmsh, shared_stl_opts)
            if shared_stl_opts.compute_quality
            else (None, None)
        )
        mesh = _extract_mesh_data(
            gmsh,
            quality=quality,
            has_physical_groups=True,
            per_domain_quality=per_domain_quality,
        )
        mesh = _stl_mesh_in_si(mesh, coordinate_scale)
        emit_progress(
            f"Gmsh: component-aware mesh ready — "
            f"{mesh.n_nodes} nodes, {mesh.n_elements} elements, "
            f"{mesh.n_boundary_faces} boundary faces"
        )
        return SharedDomainMeshResult(
            mesh=mesh,
            component_marker_tags=component_marker_tags,
            component_volume_tags=component_volume_tags,
            component_surface_tags=component_surface_tags,
            interface_surface_tags=interface_surface_tags,
            outer_boundary_surface_tags=outer_boundary_surface_tags,
            selector_resolution=application_report.selector_resolution,
            boundary_layer_result=application_report.boundary_layer_result,
            orphan_entities=orphan_entities,
            algorithm_3d_requested=application_report.algorithm_3d_requested,
            algorithm_3d_effective=application_report.algorithm_3d_effective,
            algorithm_3d_fallback_reason=application_report.algorithm_3d_fallback_reason,
        )
    finally:
        gmsh.finalize()
