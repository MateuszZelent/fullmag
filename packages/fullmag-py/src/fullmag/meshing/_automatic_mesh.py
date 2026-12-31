"""Pre-solve automatic mesh sizing for isolated conforming Tet4 domains."""

from __future__ import annotations

from collections import Counter, defaultdict
from collections.abc import Mapping
from dataclasses import dataclass
from time import monotonic

import numpy as np
from scipy.spatial import cKDTree

from fullmag._progress import emit_progress_event
from fullmag.model.domain_frame import geometry_bounds
from fullmag.runtime.initial_state import prepare_initial_magnetization

from ._field_mesh_size import (
    air_neighbor_growth,
    field_error_on_tetrahedra,
    potential_dofs,
    texture_error_on_tetrahedra,
)
from ._gmsh_occ import AUTOMATIC_AIR_OWNER as AIR_OWNER, is_occ_compatible
from ._gmsh_types import MeshData
from ._mesh_features import (
    AIR_GAP_CELLS, MAGNETIC_LAYER_CELLS, discover_features, measure_features,
    retrace_same_body_clearances,
)
from ._mesh_targets import SharedDomainBuildReport, _resolve_requested_partition_hmaxs


ALGORITHM = "fullmag.automatic-fem-mesh.v11"
CAVITY_PILOT_CURVATURE = 0.60
GROWTH_PROFILES = (1.50, 1.30, 1.15)
LAYERED_GROWTH_PROFILES = (2.20, *GROWTH_PROFILES)
_AIR_SIZING_KEYS = {
    "airbox_hmin", "airbox_hmax", "airbox_growth_rate", "airbox_grading",
    "airbox_curvature_factor", "airbox_narrow_region_resolution",
}
_BODY_SIZING_KEYS = {
    "hmin", "minimum_element_size", "hmax", "maximum_element_size", "bulk_hmax",
    "growth_rate", "maximum_element_growth_rate", "size_factor", "size_preset", "calibrate_for",
    "size_from_curvature", "curvature_factor", "narrow_regions", "narrow_region_resolution",
    "surface_maximum_element_size", "surface_hmax", "interface_maximum_element_size",
    "interface_hmax", "interface_thickness", "transition_distance", "transition_growth",
    "edge_hmax", "edge_maximum_element_size", "edge_thickness", "edge_transition_distance",
    "corner_hmax", "corner_maximum_element_size", "corner_extent", "corner_transition_distance",
}

MAX_PROFILE_ATTEMPTS = 3
MAX_LAYERED_PROFILE_ATTEMPTS = 9
DEFAULT_FIELD_ATOL = 1000.0
DEFAULT_FIELD_RTOL = 0.02
MAX_GEOMETRY_PROBES = 96
MAX_FIELD_PROBES = 24
MAX_ESTIMATE_NOMINAL_CELLS = 1_000_000


@dataclass(frozen=True)
class _NormalCylinder:
    axis: np.ndarray
    radius_m: float
    height_m: float


@dataclass(frozen=True)
class LocalSize:
    owner: str
    minimum_m: np.ndarray
    maximum_m: np.ndarray
    target_m: float
    reason: str
    cylinder: _NormalCylinder | None = None
    seed_m: np.ndarray | None = None


def _bounds(geometries):
    parts = [geometry_bounds(geometry) for geometry in geometries]
    if any(low is None or high is None for low, high in parts):
        raise ValueError("automatic FEM mesh requires finite CAD bounds")
    return np.min([low for low, _ in parts], axis=0), np.max([high for _, high in parts], axis=0)


def _universe(base, low, high, far, *, automatic_air):
    result = {
        **base, "size": (high - low).tolist(), "center": (0.5 * (low + high)).tolist(),
        "mode": "manual", "airbox_hmax": float(far),
    }
    if automatic_air and result.get("airbox_curvature_factor") is None:
        result["airbox_curvature_factor"] = 0.15
    return result


def _samples(mesh, markers, magnetic_names, source_inputs, materials):
    cells = mesh.cell_nodes.reshape(-1, 4)
    for name in magnetic_names:
        marker = markers[name]
        indices = np.flatnonzero(mesh.element_markers == marker)
        if not len(indices):
            raise ValueError(f"automatic mesh found no magnetic cells for {name!r}")
        material = materials[name]
        source = source_inputs["textures"][name]
        kind = source["spec"]["kind"]
        if kind not in {"uniform", "preset_texture"}:
            raise ValueError(f"automatic mesh requires an analytic texture for {name!r}, got {kind!r}")
        if source["spec"].get("preset_kind") in {"random", "random_seeded"}:
            raise ValueError(f"automatic mesh requires a spatially resolved texture for {name!r}")
        def sample(points, source=source):
            return prepare_initial_magnetization(
                source["spec"], points,
                object_transform=source["transform"], target_bounds=source["bounds"],
            )
        yield name, indices, cells[indices], material, sample


def _probe_cells(mesh, mask, *, near_points=None, count=MAX_FIELD_PROBES):
    indices = np.flatnonzero(mask)
    if len(indices) <= count:
        return indices
    if near_points is None:
        return indices[np.linspace(0, len(indices) - 1, count).astype(int)]
    centers = mesh.nodes[mesh.cell_nodes.reshape(-1, 4)[indices]].mean(axis=1)
    distance, _ = cKDTree(near_points).query(centers)
    # Cover the boundary layer as well as less strongly varying outer air.
    order = np.argsort(distance, kind="stable")
    ranks = np.unique(np.geomspace(1, len(order), count).astype(int) - 1)
    return indices[order[ranks]]


def _subcell_cavity(feature, hmax):
    return (feature.same_body_marker is not None
            and AIR_GAP_CELLS * feature.target_element_size_m < hmax)


def _size_for_normal(feature, owner, factor=0.59, *, confined=False):
    # Leave room for variation in Tet4 chords around the requested Gmsh
    # size. Acceptance still uses the full measured gap and thickness limits.
    start, end = np.asarray(feature.start_m), np.asarray(feature.end_m)
    span = np.linalg.norm(end - start)
    direction = (end - start) / span
    target = float(feature.target_element_size_m) * factor
    # A long ray from a small bore can reach the opposite end of the
    # strip. Bound its transverse influence by the local curvature scale.
    tangent_extent = np.sqrt(np.maximum(0.0, 1.0 - direction**2))
    if confined:
        if feature.kind == "air_gap":
            target *= 0.5
            footprint = AIR_GAP_CELLS * target
        else:
            footprint = min(span, MAGNETIC_LAYER_CELLS * feature.target_element_size_m)
        radius = 1.5 * target + 0.65 * footprint
        height = span + 3.0 * target
        center = 0.5 * (start + end)
        extent = 0.5 * height * np.abs(direction) + radius * tangent_extent
        return LocalSize(owner, center - extent, center + extent, target, feature.kind,
                         _NormalCylinder(direction, radius, height))
    margin = 1.5 * target + 0.65 * span * tangent_extent
    return LocalSize(owner, np.minimum(start, end) - margin,
                     np.maximum(start, end) + margin, target, feature.kind)


def _air_field_sizes(mesh, reference, anchors, atol, rtol):
    cells = mesh.cell_nodes.reshape(-1, 4)
    indices = np.flatnonzero(mesh.element_markers == 0)
    centers = mesh.nodes[cells[indices]].mean(axis=1)
    _, nearby = cKDTree(centers).query(anchors)
    sampled_vertices = mesh.nodes[cells[indices[np.unique(nearby)]]]
    errors, rms = field_error_on_tetrahedra(reference, sampled_vertices)
    budget = 0.5 * (atol + rtol * rms)
    ratios = errors / budget
    if not np.all(np.isfinite(ratios)):
        raise ValueError("non-finite field interpolation error in automatic grading")
    sizes = []
    for vertices, ratio in zip(sampled_vertices, ratios, strict=True):
        if ratio > 1.0:
            edges = vertices[:, None, :] - vertices[None, :, :]
            diameter = np.linalg.norm(edges, axis=2).max()
            target = 0.60 * diameter / np.sqrt(ratio)
            sizes.append(LocalSize(
                AIR_OWNER, vertices.min(axis=0), vertices.max(axis=0), target, "field_interpolation",
                seed_m=vertices.mean(axis=0),
            ))
    return sizes, {"probes": len(sampled_vertices), "maximum_ratio": float(ratios.max(initial=0)),
                   "maximum_error_Apm": float(errors.max(initial=0))}


def _material_lengths(material):
    exchange, ms, ku = material["Aex"], material["Ms"], material["Ku1"]
    exchange_length = np.sqrt(2 * exchange / (4e-7 * np.pi * ms**2)) if exchange > 0 and ms > 0 else None
    wall_length = np.sqrt(exchange / ku) if exchange > 0 and ku > 0 else None
    return exchange_length, wall_length


def _body_sizes(mesh, samples, selection, hmax, forced_targets=None):
    targets, report = [], {}
    for name, indices, cells, material, sample in samples:
        if name not in selection:
            continue
        exchange = material["Aex"]
        # The exchange length is a starting upper bound, not an error estimate.
        exchange_length, wall_length = _material_lengths(material)
        target = (forced_targets or {}).get(name, hmax)
        material_cap = min([target, *[x for x in (exchange_length, wall_length) if x is not None]])
        all_points = mesh.nodes[np.unique(cells)]
        if material_cap < target:
            targets.append(LocalSize(name, all_points.min(axis=0), all_points.max(axis=0),
                                     float(material_cap), "material_length"))
        probes = cells[np.linspace(0, len(indices) - 1, min(len(indices), MAX_FIELD_PROBES)).astype(int)]
        vertices = mesh.nodes[probes]
        angle, exchange_error, exchange_reference = texture_error_on_tetrahedra(sample, vertices, exchange)
        norm = max(exchange_reference.sum(), 1e-8 * exchange * np.linalg.norm(np.ptp(all_points, axis=0)), 1e-60)
        for vertex, theta, error, expected in zip(vertices, angle, exchange_error, exchange_reference):
            ratio = max(theta / 0.5, error / (0.01 * max(expected, norm / max(len(probes), 1))))
            if ratio > 1:
                diameter = np.linalg.norm(np.ptp(vertex, axis=0))
                targets.append(LocalSize(name, vertex.min(axis=0), vertex.max(axis=0),
                                         float(min(material_cap, 0.65 * diameter / np.sqrt(ratio))), "texture"))
        report[name] = {
            "measured_cells": int(len(probes)),
            "exchange_length_m": None if exchange_length is None else float(exchange_length),
            "wall_length_m": None if wall_length is None else float(wall_length),
            "sampled_direction_error_deg": float(angle.max(initial=0)),
            "exchange_error_sample_J": float(exchange_error.sum()),
            "exchange_reference_sample_J": float(exchange_reference.sum()),
        }
    return targets, report


class _MeshFloorConflict(ValueError):
    """A local size request would violate an authored minimum."""


def resolve_automatic_mesh_recipes(recipes, workflow, object_ids):
    """Keep recipe structure but let forced owners supply new size targets."""
    from dataclasses import fields, replace
    from fullmag.model.discretization import PerObjectMeshRecipe

    forced = set(workflow["automatic"].get("forced_body_object_ids", ()))
    if not recipes or not forced:
        return recipes
    overrides = {
        parameter.name: None
        for parameter in fields(PerObjectMeshRecipe)
        if parameter.name in _BODY_SIZING_KEYS
    }
    return {
        name: replace(recipe, **overrides) if object_ids.get(name) in forced else recipe
        for name, recipe in recipes.items()
    }


def _resolve_forced_sizing(geometries, universe, workflow, materials, object_ids):
    from ._mesh_targets import (
        _geometry_owner_alias_index, _resolve_geometry_owner_name, _resolve_per_geometry_overrides,
    )

    automatic = workflow["automatic"]
    force_air = (automatic.get("airbox") or {}).get("force", False)
    forced_ids = set(automatic.get("forced_body_object_ids", ()))
    if not force_air and not forced_ids:
        return universe, workflow

    forced = {name for name, object_id in object_ids.items() if object_id in forced_ids}
    if force_air:
        universe = {key: value for key, value in universe.items() if key not in _AIR_SIZING_KEYS}
    else:
        universe = dict(universe)
    options = dict(workflow.get("mesh_options") or {})
    global_floor = options.pop("minimum_element_size", None) or options.get("hmin")
    options.pop("hmin", None)
    all_bodies_forced = len(forced) == len(geometries)
    if all_bodies_forced:
        options = {key: value for key, value in options.items() if key not in _BODY_SIZING_KEYS}

    size_fields = options.get("size_fields")
    if isinstance(size_fields, list):
        owners, aliases, _ = _geometry_owner_alias_index(geometries)

        def keep_field(field):
            if not isinstance(field, Mapping):
                return False
            params = field.get("params")
            owner = (params if isinstance(params, Mapping) else field).get("GeometryName")
            if owner == AIR_OWNER:
                return not force_air
            if force_air and all_bodies_forced and owner is None:
                return False
            return _resolve_geometry_owner_name(owner, owner_names=owners, alias_candidates=aliases) not in forced

        options["size_fields"] = [field for field in size_fields if keep_field(field)]

    entries = _resolve_per_geometry_overrides(workflow.get("per_geometry"), geometries=geometries)
    result = []
    for geometry in geometries:
        name = geometry.geometry_name
        entry = dict(entries.get(name, {}), geometry=name)
        if name in forced:
            entry = {key: value for key, value in entry.items() if key not in _BODY_SIZING_KEYS}
            low, high = geometry_bounds(geometry)
            exchange, wall = _material_lengths(materials[name])
            maximum = min(size for size in (float(np.max(np.subtract(high, low))) / 5, exchange, wall)
                          if size is not None)
            entry.update(mode="custom", hmax=maximum, maximum_element_size=maximum)
        elif global_floor is not None:
            authored_floor = entry.get("minimum_element_size") or entry.get("hmin") or 0.
            floor = max(float(global_floor), float(authored_floor))
            entry.update(hmin=floor, minimum_element_size=floor)
        result.append(entry)
    return universe, {**workflow, "per_geometry": result, "mesh_options": options}


def _size_limits(owners, universe, workflow, owner_name_by_id):
    """Resolve the same owner constraints for the field builder and its report."""
    options = workflow.get("mesh_options") or {}
    floors = {}
    owner_growth = {}
    global_floor = options.get("minimum_element_size") or options.get("hmin")
    for entry in workflow.get("per_geometry") or []:
        owner = owner_name_by_id.get(entry["geometry"], entry["geometry"])
        floor = entry.get("minimum_element_size") or entry.get("hmin")
        rate = entry.get("maximum_element_growth_rate") or entry.get("growth_rate")
        # Older mesh entries use the user-visible name without the _geom suffix.
        for name in (owner, f"{owner}_geom"):
            if floor is not None:
                floors[name] = float(floor)
            if rate is not None:
                owner_growth[name] = float(rate)
    air_growth = float(universe.get("airbox_growth_rate") or 1.3)
    body_growth = options.get("maximum_element_growth_rate") or options.get("growth_rate") or air_growth
    limits = {
        name: (floors.get(name, global_floor), owner_growth.get(name, float(body_growth)))
        for name in owners
    }
    for object_id in (workflow.get("automatic") or {}).get("forced_body_object_ids", ()):
        name = owner_name_by_id.get(object_id)
        if name in owners:
            limits[name] = (None, 1.3)
    limits[AIR_OWNER] = (universe.get("airbox_hmin"), air_growth)
    return limits


@dataclass(frozen=True)
class _LayeredBox:
    in_plane_size_m: float
    layers: int

    def in_plane_probes(self, low, high):
        # Fixed interior and near-edge locations are independent of the mesh.
        fractions = [(x, y) for x in (0.03, 0.49, 0.96) for y in (0.06, 0.47, 0.97)]
        return low[:2] + (high[:2] - low[:2]) * fractions

    def features(self, low, high, marker):
        from ._mesh_features import Feature

        chord = (high[2] - low[2]) / MAGNETIC_LAYER_CELLS
        return [Feature((*xy, low[2]), (*xy, high[2]), marker, chord, "ferromagnet")
                for xy in self.in_plane_probes(low, high)]

    def field_probes(self, low, high):
        xy = self.in_plane_probes(low, high)
        zs = low[2] + (high[2] - low[2]) * np.array([0.25, 0.5, 0.75])
        return np.column_stack((np.repeat(xy, len(zs), axis=0), np.tile(zs, len(xy))))


def _layered_box_workflow(geometries, hints, workflow, materials, object_ids, per_object_recipes):
    from fullmag.model.geometry import Box
    from ._mesh_targets import _resolve_per_geometry_overrides, resolve_object_preview_target
    from ._size_field_plan import _mesh_options_from_runtime_metadata

    if len(geometries) != 1 or not isinstance(geometries[0], Box):
        return None, workflow
    geometry = geometries[0]
    options = _mesh_options_from_runtime_metadata(
        workflow, geometries=geometries, default_hmax=hints.hmax, bounds_by_name=None,
        include_size_fields=False,
    )
    if options.mesh_strategy != "thin_film_tetrahedral":
        return None, workflow
    if options.sweep_direction not in (None, "auto", "z"):
        raise ValueError("automatic thin-film Box meshing requires the film thickness along z")
    if options.sweep_direction != "z":
        from ._gmsh_swept import classify_sweepability

        thin_axis = classify_sweepability(geometry).thin_axis
        if thin_axis in (0, 1) and geometry.size[thin_axis] < geometry.size[2]:
            raise ValueError("automatic thin-film Box meshing requires the film thickness along z")
    if options.periodic_pair_ids or per_object_recipes:
        raise ValueError("automatic thin-film Box meshing requires an isolated shared-domain workflow")
    name = geometry.geometry_name
    in_plane_size = resolve_object_preview_target(
        geometry, hints, mesh_workflow=workflow,
    ).hmax
    layers = options.through_thickness_elements or 1
    selected = object_ids.get(name) in workflow["automatic"].get("body_object_ids", ())
    if not selected:
        return _LayeredBox(in_plane_size, layers), workflow

    exchange, wall = _material_lengths(materials[name])
    in_plane_size = min(x for x in (in_plane_size, exchange, wall) if x is not None)
    floor, _ = _size_limits({name}, {}, workflow, {v: k for k, v in object_ids.items()})[name]
    if floor is not None and float(floor) > in_plane_size:
        raise _MeshFloorConflict(
            f"automatic thin-film in-plane mesh floor conflict on {name!r}: "
            f"needed {in_plane_size:.3e} m but minimum is {float(floor):.3e} m"
        )

    forced = object_ids.get(name) in workflow["automatic"].get("forced_body_object_ids", ())
    layers = MAGNETIC_LAYER_CELLS if forced else max(layers, MAGNETIC_LAYER_CELLS)
    raw_entries = workflow.get("per_geometry") or []
    entries_by_owner = _resolve_per_geometry_overrides(raw_entries, geometries=geometries)
    body = entries_by_owner.get(name, {})
    # A legacy workflow hmax and the canonical maximum both describe XY
    # here. Publish the change only in the resolved build workflow.
    body = {**body, "geometry": name, "hmax": in_plane_size,
            "maximum_element_size": in_plane_size, "through_thickness_elements": layers}
    resolved = {
        **workflow,
        "per_geometry": [body],
        "mesh_options": {
            **(workflow.get("mesh_options") or {}),
            "through_thickness_elements": layers,
        },
    }
    return _LayeredBox(in_plane_size, layers), resolved


def _local_descriptors(sizes, universe, workflow, far, owner_name_by_id, *, layered_air=False):
    limits = _size_limits({size.owner for size in sizes}, universe, workflow, owner_name_by_id)
    descriptors = []
    for size in sizes:
        limit, growth = limits[size.owner]
        if limit is not None and float(limit) > size.target_m:
            raise _MeshFloorConflict(
                f"automatic mesh floor conflict on {size.owner!r} ({size.reason}): "
                f"needed {size.target_m:.3e} m but minimum is {float(limit):.3e} m"
            )
        center = 0.5 * (size.minimum_m + size.maximum_m)
        # Use a continuous ramp long enough to moderate the near/far transition.
        transition = max(3.0 * size.target_m, (far - size.target_m) / (growth - 1.0))
        params = {
            "GeometryName": size.owner, "VIn": size.target_m, "VOut": max(far, size.target_m),
            "Center": center.tolist(), "TransitionDistance": transition,
            "GrowthRate": growth, "Source": size.reason,
        }
        if size.cylinder is None:
            kind = "ComponentRestrictedGradedBox"
            params["Size"] = np.maximum(size.maximum_m - size.minimum_m, size.target_m).tolist()
            if layered_air and size.owner == AIR_OWNER:
                params["LinearDistance"] = True
                if size.seed_m is not None:
                    params["InteriorSeed"] = size.seed_m.tolist()
        else:
            kind = "ComponentRestrictedGradedCylinder"
            params.update(Axis=size.cylinder.axis.tolist(), Radius=size.cylinder.radius_m,
                          Height=size.cylinder.height_m)
        descriptors.append({"kind": kind, "automatic": True, "params": params})
    return descriptors


def _effective_settings(report, geometries, universe, workflow, object_ids, selected_bodies):
    """Publish the selected mesh's actual targets without changing the authored policy."""
    from .asset_pipeline import _study_universe_airbox_options

    air = _study_universe_airbox_options(geometries, universe)
    by_owner = defaultdict(list)
    for field in report.size_fields_realized:
        if (field["kind"] in {"ComponentRestrictedGradedBox", "ComponentRestrictedGradedCylinder"}
                and field["status"] == "applied"):
            params = field["params"]
            by_owner[params["GeometryName"]].append(field)

    def local_settings(owner):
        fields = by_owner[owner]
        return {
            "refinement_count": len(fields),
            "minimum_local_size_m": min((f["params"]["VIn"] for f in fields), default=None),
            "maximum_transition_distance_m": max((f["params"]["TransitionDistance"] for f in fields), default=None),
            "refinements_by_source": dict(Counter(f["source"] for f in fields)),
        }

    limits = _size_limits(selected_bodies, universe, workflow, {v: k for k, v in object_ids.items()})
    bodies = {}
    for name in sorted(selected_bodies):
        floor, growth = limits[name]
        bodies[object_ids[name]] = {
            "geometry_name": name,
            "maximum_element_size": report.effective_per_object_targets[name].hmax,
            "minimum_element_size": floor,
            "maximum_element_growth_rate": growth,
            "layer_cells": MAGNETIC_LAYER_CELLS,
            **local_settings(name),
        }
    optimizer = next((
        op for op in report.operation_statuses if op.kind == "optimizer" and op.status == "applied"
    ), None)
    return {
        "airbox": {
            "airbox_hmax": report.effective_airbox_target.hmax,
            "airbox_hmin": report.effective_airbox_target.hmin,
            "airbox_growth_rate": air.grading_ratio,
            "airbox_grading": air.grading_mode,
            "airbox_curvature_factor": air.curvature_factor,
            "airbox_narrow_region_resolution": air.narrow_region_resolution,
            "gap_cells": AIR_GAP_CELLS,
            **local_settings(AIR_OWNER),
        },
        "bodies": bodies,
        "algorithm_3d": report.algorithm_3d_effective,
        "optimize": optimizer.actual_method if optimizer else None,
        "optimize_iterations": optimizer.details["optimize_iters"] if optimizer else None,
    }


def _discover(mesh, air_markers, body_markers, *, max_probes=MAX_GEOMETRY_PROBES):
    return [
        *discover_features(mesh, air=True, bodies=air_markers, max_probes=max_probes),
        *discover_features(mesh, air=False, bodies=body_markers, max_probes=max_probes),
    ]


def _feature_namespace(features):
    return {(feature.kind, feature.same_body_marker or feature.marker) for feature in features}


def _geometry_report(report):
    result = dict(report)
    # The per-cell clipping records are local scratch. Keep each physical probe
    # and its measured summary in the published report.
    result["features"] = [
        {key: value for key, value in item.items() if key != "cell_lengths_m"}
        for item in report["features"]
    ]
    return result


@dataclass(frozen=True)
class _GradedMesh:
    attempt: int
    mesh: MeshData
    rows: list[dict]
    mesh_report: SharedDomainBuildReport
    measurements: dict


def _growth_rates(universe, *, automatic_air, layered=False):
    authored = universe.get("airbox_growth_rate")
    if authored is not None or not automatic_air:
        return (authored,)
    return LAYERED_GROWTH_PROFILES if layered else GROWTH_PROFILES


def _select_grading(initial_sizes, *, rates, budget, build, assess, max_attempts=MAX_PROFILE_ATTEMPTS):
    """Compare meshes with a common pilot and independent local correction histories."""
    best = None
    best_score = None
    history = []
    for growth in rates:
        # Reserve the slowest ramp for unresolved targets. It propagates
        # small sizes farther, which is costly on a budget-limited mesh.
        if len(rates) > 1 and growth == GROWTH_PROFILES[-1]:
            if any(row["status"] in {"passed", "budget_exceeded"} for row in history):
                break
        sizes = list(initial_sizes)
        for refinement in range(max_attempts):
            attempt = len(history) + 1
            emit_progress_event({
                "kind": "mesh_build_phase", "phase": "automatic_mesh",
                "message": f"Building automatic FEM mesh, attempt {attempt}",
            })
            entry = {"attempt": attempt, "growth_rate": growth, "refinement": refinement}
            history.append(entry)
            try:
                mesh, rows, mesh_report = build(growth, sizes)
            except _MeshFloorConflict as error:
                # The common pilot requests are mandatory. A later optional
                # refinement must not discard an already admissible mesh.
                if refinement == 0:
                    raise
                entry.update({"status": "floor_conflict", "reason": str(error)})
                break
            dofs = potential_dofs(mesh)
            entry.update({"tetrahedra": int(mesh.n_elements), "potential_dofs": dofs})
            if budget is not None and dofs > budget:
                entry["status"] = "budget_exceeded"
                break

            geometry, field, corrections = assess(mesh, refinement)
            failures = (geometry["failed_features"] + len(geometry["missing_scopes"])
                        + len(geometry.get("missing_clearances", ())))
            field_ratio = field["maximum_ratio"] if field is not None else 0.0
            passed = geometry["pass"] and field_ratio <= 1.0
            magnetic_cells = mesh.cell_nodes.reshape(-1, 4)[mesh.element_markers != 0]
            magnetic_dofs = 3 * int(np.unique(magnetic_cells).size)
            entry.update({
                "status": "passed" if passed else "refinement_required",
                "geometry_failures": failures, "field": field,
                "geometry_probes": geometry["feature_count"],
                "maximum_normalized_chord": geometry["maximum_normalized_chord"],
                "magnetic_p1_dofs": magnetic_dofs,
                "air_neighbor_growth": air_neighbor_growth(mesh),
            })
            # The error terms only rank unresolved meshes. Among passes,
            # minimize actual P2 cost, then magnetic P1 cost and trial order.
            score = (not passed, failures, max(1.0, field_ratio), dofs, magnetic_dofs, attempt)
            if best_score is None or score < best_score:
                best = _GradedMesh(attempt, mesh, rows, mesh_report, geometry)
                best_score = score
            if passed or not corrections:
                break
            sizes.extend(corrections)

    if best is None:
        minimum = min(row["potential_dofs"] for row in history)
        raise ValueError(
            f"automatic mesh needs {minimum} potential DOF, above the requested budget {budget}"
        )
    return best, history


def _pilot_workflow(workflow, include_mesh_proposal):
    """Keep pilot constraints but omit explicit post-mesh optimizers at every scope."""
    def pilot_options(options):
        return {key: value for key, value in options.items()
                if key not in {"optimize", "optimize_iterations", "optimize_iters"}}

    settings = dict(workflow or {})
    automatic = settings.get("automatic") or {}
    settings["automatic"] = {"airbox": automatic.get("airbox") or {}}
    if include_mesh_proposal:
        for key in ("body_object_ids", "forced_body_object_ids"):
            if automatic.get(key):
                settings["automatic"][key] = automatic[key]
    for key in ("mesh_options", "default_mesh"):
        if settings.get(key):
            settings[key] = pilot_options(settings[key])
    if settings.get("per_geometry"):
        settings["per_geometry"] = [pilot_options(entry) for entry in settings["per_geometry"]]
    return settings


def _pilot_proposal(sizes, *, features, selected_bodies, object_ids, targets, universe,
                    pilot_tetrahedra, field_probes, rates):
    by_owner = defaultdict(list)
    for size in sizes:
        by_owner[size.owner].append(size.target_m)
    gap_spans = [float(np.linalg.norm(np.subtract(feature.end_m, feature.start_m)))
                 for feature in features if feature.kind == "air_gap"]
    return {
        "far_element_size_m": universe["airbox_hmax"],
        "minimum_local_size_m": min(by_owner[AIR_OWNER], default=None),
        "growth_rates": list(rates),
        # The typed proposal uses a scalar. Zero reports disabled CAD
        # curvature sizing on the layered route.
        "curvature_factor": universe.get("airbox_curvature_factor") or 0.0,
        "gap_cells": AIR_GAP_CELLS,
        "layer_cells": MAGNETIC_LAYER_CELLS,
        "minimum_gap_m": min(gap_spans, default=None),
        "gap_refinements": len(gap_spans),
        "field_refinements": sum(size.reason == "field_interpolation" for size in sizes),
        "field_probes": field_probes,
        "pilot_tetrahedra": int(pilot_tetrahedra),
        "body_targets": [{
            "object_id": object_ids[name],
            "maximum_element_size_m": targets[name],
            "minimum_local_size_m": min(by_owner[name], default=None),
            "refinement_count": len(by_owner[name]),
        } for name in sorted(selected_bodies)],
    }


def estimate_automatic_airbox(geometries, hints, *, universe, workflow, source_inputs,
                              materials, object_ids, build, per_object_recipes=None,
                              include_mesh_proposal=False):
    """Estimate bounds on a screened pilot, optionally sampling initial local targets."""
    settings = _pilot_workflow(workflow, include_mesh_proposal)
    proposal = dict(universe or {})
    proposal.pop("size", None)
    proposal.pop("center", None)

    partition_targets = {}

    def check_pilot(box, pilot_workflow, film):
        # Screen the actual owner overrides before Gmsh can allocate a large
        # mesh. Thin directions still cost at least one cell across the box.
        far, targets = _resolve_requested_partition_hmaxs(
            geometries, hints, airbox_hmax=box["airbox_hmax"],
            mesh_workflow=pilot_workflow, per_object_recipes=per_object_recipes,
        )
        partition_targets.update(targets)
        with np.errstate(over="ignore"):
            work = np.prod(np.maximum(1.0, np.asarray(box["size"]) / far))
            for geometry in geometries:
                low, high = geometry_bounds(geometry)
                size = np.subtract(high, low)
                cells = np.maximum(1.0, size / targets[geometry.geometry_name])
                if film is not None:
                    # The Box extrudes every XY cell through exactly this many z layers.
                    cells[2] = film.layers
                work += np.prod(cells)
        if not np.isfinite(work) or work > MAX_ESTIMATE_NOMINAL_CELLS:
            raise ValueError(
                "The airbox estimate pilot budget was exceeded. "
                "Check the body and air maximum element sizes and padding."
            )

    started = monotonic()
    choice, mesh_proposal = _prepare_automatic_mesh(
        geometries, hints, universe=proposal, workflow=settings, source_inputs=source_inputs,
        materials=materials, object_ids=object_ids, build=build, estimate_only=True, pilot_preflight=check_pilot,
        proposal_targets=partition_targets if include_mesh_proposal else None,
        per_object_recipes=per_object_recipes,
    )
    chosen = next((entry for entry in choice.report["candidates"] if entry["selected"]), None)
    errors = chosen.get("roi_errors", {}) if chosen else {}
    ratios = (
        error["estimated_rms_Apm"] / error["tolerance_Apm"]
        for error in errors.values() if error["tolerance_Apm"] > 0
    )
    return {
        "bounds_m": [np.asarray(point, dtype=float).tolist() for point in choice.bounds_m],
        "converged": bool(choice.report["converged"]),
        "maximum_ratio": max(ratios, default=None),
        **({"mesh_proposal": mesh_proposal} if mesh_proposal is not None else {}),
    }


def realize_automatic_mesh(geometries, hints, *, universe, workflow, source_inputs,
                           materials, object_ids, build, per_object_recipes=None):
    """Run mesh preparation on one authored source snapshot and its constraints."""
    return _prepare_automatic_mesh(
        geometries, hints, universe=universe, workflow=workflow, source_inputs=source_inputs,
        materials=materials, object_ids=object_ids, build=build, estimate_only=False,
        per_object_recipes=per_object_recipes,
    )


def _prepare_automatic_mesh(geometries, hints, *, universe, workflow, source_inputs,
                            materials, object_ids, build, estimate_only, proposal_targets=None,
                            per_object_recipes=None, pilot_preflight=None):
    started = monotonic()
    automatic = workflow["automatic"]
    air = automatic.get("airbox")
    do_air = air is not None
    qualified = source_inputs["boundary"]
    if do_air and qualified not in {"dirichlet", "robin"}:
        raise ValueError("study.airbox.auto requires isolated Dirichlet or dipole Robin Poisson demag")
    if not geometries or len(geometries) != len(materials) or not is_occ_compatible(geometries):
        raise ValueError("automatic mesh preparation requires native OCC magnetic bodies")
    if hints.order != 1 or hints.mesh is not None:
        raise ValueError("automatic mesh preparation requires generated first-order tetrahedra")
    base, workflow = _resolve_forced_sizing(geometries, dict(universe or {}), workflow, materials, object_ids)
    film, workflow = _layered_box_workflow(
        geometries, hints, workflow, materials, object_ids, per_object_recipes,
    )
    forced_ids = set(automatic.get("forced_body_object_ids", ()))
    reference_hmax = float(hints.hmax)
    if forced_ids:
        # The FEM hint still contains the original user target. Derive shared
        # pilot distances from the active sizes of all magnetic partitions.
        _, body_targets = _resolve_requested_partition_hmaxs(
            geometries, hints, airbox_hmax=None, mesh_workflow=workflow,
            per_object_recipes=per_object_recipes,
        )
        reference_hmax = max(body_targets.values())
    force_air = (air or {}).get("force", False)
    rates = _growth_rates(base, automatic_air=do_air, layered=film is not None and force_air)
    body_low, body_high = _bounds(geometries)
    span = body_high - body_low
    uniform_box = None
    if do_air and film is not None:
        from ._box_reference import UniformBoxReference

        name = geometries[0].geometry_name
        source = source_inputs["textures"][name]
        if source["spec"]["kind"] == "uniform":
            center = (0.5 * (body_low + body_high))[None, :]
            direction = prepare_initial_magnetization(
                source["spec"], center,
                object_transform=source["transform"], target_bounds=source["bounds"],
            )[0]
            uniform_box = UniformBoxReference(body_low, body_high, materials[name]["Ms"] * direction)
    if base.get("size") is not None:
        size = np.asarray(base["size"], dtype=float)
        center = np.asarray(base.get("center", (0, 0, 0)), dtype=float)
        fixed = (center - size / 2, center + size / 2)
        pilot_low, pilot_high = fixed
    else:
        fixed = None
        minimum = np.asarray(base.get("padding") or (0, 0, 0), dtype=float)
        margin = np.maximum(minimum, max(reference_hmax, float(np.max(span)) * 0.15))
        if not do_air and np.all(minimum > 0):
            margin = minimum
        pilot_low, pilot_high = body_low - margin, body_high + margin

    if not (np.all(pilot_low < body_low) and np.all(pilot_high > body_high)):
        raise ValueError("automatic FEM mesh requires positive clearance on all open faces")
    if estimate_only and proposal_targets is None and uniform_box is not None:
        from ._airbox_extent import choose_airbox

        choice = choose_airbox(
            uniform_box, (body_low, body_high),
            {geometries[0].geometry_name: film.field_probes(body_low, body_high)},
            padding_m=np.maximum(base.get("padding") or (0, 0, 0), np.max(span) * 0.125),
            fixed_bounds_m=fixed, boundary=qualified,
            field_atol=0.3 * air.get("field_atol", DEFAULT_FIELD_ATOL),
            field_rtol=0.3 * air.get("field_rtol", DEFAULT_FIELD_RTOL),
        )
        return choice, None

    air_scale = float(np.max(span)) / 5
    far = air_scale if force_air else float(base.get("airbox_hmax") or max(reference_hmax, air_scale))
    pilot_universe = _universe(base, pilot_low, pilot_high, far, automatic_air=False)
    pilot_workflow_effective = workflow
    if estimate_only:
        # Run budget screen on the authored parameters first so excessive
        # authored targets fail closed before any interactive pilot relaxation.
        if pilot_preflight is not None:
            pilot_preflight(pilot_universe, workflow, film)
        # Unconditionally coarsen the interactive estimate-only pilot so curved
        # perforated CSG shells stay well under the interactive deadline even
        # when authored hmax is already >= span/10.
        pilot_hmax = max(reference_hmax, float(np.max(span)) / 5.0)
        pilot_opts = dict(workflow.get("mesh_options") or {})
        pilot_opts["hmax"] = pilot_hmax
        pilot_opts["maximum_element_size"] = pilot_hmax
        for key in (
            "hmin",
            "minimum_element_size",
            "narrow_regions",
            "narrow_region_resolution",
            "size_from_curvature",
            "optimize",
            "optimize_iterations",
            "optimize_iters",
            "size_preset",
            "size_factor",
        ):
            pilot_opts.pop(key, None)
        existing_body_curv = pilot_opts.get("curvature_factor")
        if film is None:
            pilot_opts["curvature_factor"] = max(
                float(existing_body_curv) if existing_body_curv is not None else 0.75, 0.75,
            )
        else:
            pilot_opts.pop("curvature_factor", None)
        pilot_opts["compute_quality"] = False
        pilot_opts["per_element_quality"] = False
        coarsened_per_geometry = []
        for entry in workflow.get("per_geometry") or []:
            if not isinstance(entry, Mapping):
                coarsened_per_geometry.append(entry)
                continue
            pg = dict(entry)
            for key in (
                "hmin",
                "minimum_element_size",
                "narrow_regions",
                "narrow_region_resolution",
                "size_from_curvature",
                "optimize",
                "optimize_iterations",
                "optimize_iters",
                "size_preset",
                "size_factor",
            ):
                pg.pop(key, None)
            for size_key in ("hmax", "maximum_element_size"):
                raw_size = pg.get(size_key)
                if raw_size not in (None, ""):
                    try:
                        pg[size_key] = max(float(raw_size), pilot_hmax)
                    except (TypeError, ValueError):
                        pg[size_key] = pilot_hmax
            existing_pg_curv = pg.get("curvature_factor")
            if existing_pg_curv is not None:
                try:
                    pg["curvature_factor"] = max(float(existing_pg_curv), 0.75)
                except (TypeError, ValueError):
                    pg["curvature_factor"] = 0.75
            pg["compute_quality"] = False
            pg["per_element_quality"] = False
            coarsened_per_geometry.append(pg)
        pilot_workflow_effective = {
            **workflow,
            "mesh_options": pilot_opts,
            **(
                {"per_geometry": coarsened_per_geometry}
                if workflow.get("per_geometry") is not None
                else {}
            ),
        }
        pilot_universe = dict(pilot_universe)
        pilot_universe.pop("airbox_hmin", None)
        existing_curv = pilot_universe.get("airbox_curvature_factor")
        if film is None:
            pilot_universe["airbox_curvature_factor"] = max(
                float(existing_curv) if existing_curv is not None else 0.75, 0.75,
            )
        else:
            pilot_universe.pop("airbox_curvature_factor", None)
        pilot_air_floor = max(pilot_hmax * 2.0, float(np.max(span)) / 3.0)
        pilot_universe["airbox_hmax"] = max(
            float(pilot_universe.get("airbox_hmax") or 0.0),
            pilot_air_floor,
        )
        pilot_preflight_checked = True
    else:
        pilot_preflight_checked = False

    def build_pilot(box):
        if pilot_preflight is not None and not pilot_preflight_checked:
            pilot_preflight(box, pilot_workflow_effective, film)
        mesh, rows, report = build(box, pilot_workflow_effective)
        if report.degraded or np.any(mesh.cell_types != "tet4"):
            raise ValueError("automatic mesh preparation requires conforming Tet4")
        if film is not None and report.build_mode != "single_geometry_geo_layered_box":
            raise ValueError("automatic thin-film preparation requires the layered Tet4 route")
        return mesh, {item["geometry_name"]: item["marker"] for item in rows}

    pilot, marker_by_name = build_pilot(pilot_universe)
    name_by_marker = {marker: name for name, marker in marker_by_name.items()}
    name_by_id = {object_id: name for name, object_id in object_ids.items()}
    selected_bodies = set()
    for object_id in automatic.get("body_object_ids", ()):
        if object_id not in name_by_id:
            raise ValueError(f"automatic magnetic meshing requested for unknown object {object_id!r}")
        selected_bodies.add(name_by_id[object_id])
    air_markers = set(marker_by_name.values()) if do_air else set()
    body_markers = {marker_by_name[name] for name in selected_bodies}

    film_probes = film.features(body_low, body_high, next(iter(body_markers))) if film and body_markers else []

    def inspect_pilot(mesh):
        if film is not None:
            # One convex Box has no inter-body gap or cavity.
            return film_probes, set()
        # For body-only sizing, use the air rays to detect concavity without
        # applying any of their size requests to the manual air domain.
        probe_limit = 256 if estimate_only else MAX_GEOMETRY_PROBES
        observed = _discover(mesh, air_markers or body_markers, body_markers, max_probes=probe_limit)
        return observed, {f.same_body_marker for f in observed if _subcell_cavity(f, reference_hmax)}

    features, cavity_markers = inspect_pilot(pilot)
    screen_tetrahedra = int(pilot.n_elements)
    curvature = pilot_universe.get("airbox_curvature_factor")
    skip_expensive_cavity_rebuild = estimate_only
    if not skip_expensive_cavity_rebuild and cavity_markers and (curvature is None or curvature > CAVITY_PILOT_CURVATURE):
        curvature = CAVITY_PILOT_CURVATURE
        pilot, refined_markers = build_pilot({**pilot_universe, "airbox_curvature_factor": curvature})
        if refined_markers != marker_by_name:
            raise ValueError("curvature pilot changed magnetic marker identities")
        previous = [f for f in features if f.same_body_marker is not None]
        features, _ = inspect_pilot(pilot)
        retraced, missing = retrace_same_body_clearances(pilot, previous)
        if missing:
            first = missing[0]
            raise ValueError(
                f"curvature pilot lost a sampled same-body clearance on marker {first.same_body_marker} "
                f"at {first.start_m} to {first.end_m}"
            )
        features = list(dict.fromkeys([*features, *retraced]))
        cavity_markers = {f.same_body_marker for f in features if _subcell_cavity(f, reference_hmax)}
    clearance_anchors = [f for f in features if f.same_body_marker is not None]
    if not do_air:
        features = [f for f in features if f.kind == "ferromagnet"]
    sampled_names = materials if do_air else sorted(selected_bodies)
    samples = list(_samples(pilot, marker_by_name, sampled_names, source_inputs, materials))
    air_sizes = []

    reference = None
    reference_method = None
    extent_report = None
    resolution_atol = DEFAULT_FIELD_ATOL
    resolution_rtol = DEFAULT_FIELD_RTOL
    field_anchors = None
    budget = None
    bounds = (pilot_low, pilot_high)
    if do_air:
        from ._airbox_extent import choose_airbox
        from ._magnetostatic_reference import MagnetostaticReference

        resolution_atol = air.get("field_atol", DEFAULT_FIELD_ATOL)
        resolution_rtol = air.get("field_rtol", DEFAULT_FIELD_RTOL)
        budget = air.get("max_dofs")
        magnetic_cells = np.concatenate([cell for _, _, cell, _, _ in samples])
        magnetic_nodes, indexed_cells = np.unique(magnetic_cells, return_inverse=True)
        near_points = pilot.nodes[magnetic_nodes]
        if uniform_box is not None:
            reference = uniform_box
            reference_method = "uniform_box_rectangular_faces"
        else:
            m = np.concatenate([
                material["Ms"] * sample(pilot.nodes[cell].reshape(-1, 3)).reshape(len(cell), 4, 3)
                for _, _, cell, material, sample in samples
            ])
            reference = MagnetostaticReference(near_points, indexed_cells.reshape(-1, 4), m)
            reference_method = "tetrahedral_sources"
        probes = {}
        for name, _, cells, _, _ in samples:
            if film is not None:
                probes[name] = film.field_probes(body_low, body_high)
            else:
                selected = cells[np.linspace(0, len(cells) - 1, min(len(cells), 24)).astype(int)]
                probes[name] = pilot.nodes[selected].mean(axis=1)
        gaps = [0.5 * (np.asarray(f.start_m) + np.asarray(f.end_m)) for f in features if f.kind == "air_gap"]
        if gaps:
            gap_cap = 8 if estimate_only else 32
            probes["gaps"] = np.asarray(gaps)[np.linspace(0, len(gaps) - 1, min(len(gaps), gap_cap)).astype(int)]
        choose_kwargs: dict[str, object] = {}
        if estimate_only:
            choose_kwargs["max_dofs"] = min(int(budget), 4_096) if budget is not None else 4_096
            choose_kwargs["reference_quadrature"] = 6
        choice = choose_airbox(
            reference, (body_low, body_high), probes,
            padding_m=np.maximum(base.get("padding") or (0, 0, 0), np.max(span) * 0.125),
            fixed_bounds_m=fixed, boundary=qualified, field_atol=0.3 * resolution_atol,
            field_rtol=0.3 * resolution_rtol,
            **choose_kwargs,
        )
        if estimate_only and proposal_targets is None:
            return choice, None
        bounds = tuple(np.asarray(point, dtype=float) for point in choice.bounds_m)
        extent_report = choice.report
        pilot_cells = _probe_cells(
            pilot,
            pilot.element_markers == 0,
            near_points=near_points,
            count=12 if estimate_only else 32,
        )
        field_anchors = pilot.nodes[pilot.cell_nodes.reshape(-1, 4)[pilot_cells]].mean(axis=1)
        if gaps:
            field_anchors = np.concatenate((field_anchors, probes["gaps"]))
        air_sizes, pilot_field = _air_field_sizes(
            pilot, reference, field_anchors, resolution_atol, resolution_rtol,
        )

    def normal_size(feature, factor=0.59):
        if feature.kind == "air_gap":
            return _size_for_normal(feature, AIR_OWNER, factor, confined=_subcell_cavity(feature, reference_hmax))
        return _size_for_normal(feature, name_by_marker[feature.marker], factor,
                                confined=feature.marker in cavity_markers)

    # Exact layer planes enforce the normal chord independently of XY.
    sizes = [] if film is not None else [normal_size(feature) for feature in features]
    body_hmax = film.in_plane_size_m if film is not None else reference_hmax
    forced_targets = {
        entry["geometry"]: entry["hmax"]
        for entry in workflow.get("per_geometry") or []
        if object_ids.get(entry["geometry"]) in forced_ids
    }
    body_sizes, body_report = _body_sizes(
        pilot, samples, selected_bodies, body_hmax, forced_targets,
    )
    sizes.extend(body_sizes)
    sizes.extend(air_sizes)

    final_universe = _universe(base, *bounds, far, automatic_air=do_air and film is None)
    if estimate_only:
        # Check authored floors using the same rules as the first real candidate.
        trial = {**final_universe, "airbox_growth_rate": rates[0]}
        _local_descriptors(
            sizes, trial, workflow, max(far, reference_hmax), name_by_id, layered_air=film is not None,
        )
        return choice, _pilot_proposal(
            sizes, features=features, selected_bodies=selected_bodies, object_ids=object_ids,
            targets=proposal_targets, universe=final_universe, pilot_tetrahedra=pilot.n_elements,
            field_probes=pilot_field["probes"], rates=rates,
        )
    raw_authored_options = {
        **(workflow.get("default_mesh") or {}),
        **(workflow.get("mesh_options") or {}),
    }
    authored_options = {
        key: value
        for key, value in raw_authored_options.items()
        if not (value is None and key in {"algorithm_3d", "optimize_iterations", "optimize_iters"})
    }

    def build_candidate(growth, local_sizes):
        candidate = dict(final_universe)
        if growth is not None:
            candidate["airbox_growth_rate"] = growth
        descriptors = _local_descriptors(
            local_sizes, candidate, workflow, max(far, reference_hmax), name_by_id, layered_air=film is not None,
        )
        default_options = (
            {"algorithm_3d": 10, "optimize": "Relocate3D", "optimize_iterations": 2}
            if film is None else {}
        )
        prepared_options = {
            **default_options,
            **authored_options,
            "size_fields": list(authored_options.get("size_fields") or []) + descriptors,
        }
        mesh, rows, mesh_report = build(candidate, {**workflow, "mesh_options": prepared_options})
        if mesh_report.degraded or np.any(mesh.cell_types != "tet4"):
            raise ValueError("automatic mesh attempt did not produce conforming Tet4")
        if film is not None and mesh_report.build_mode != "single_geometry_geo_layered_box":
            raise ValueError("automatic mesh attempt did not preserve the layered Tet4 route")
        if {item["geometry_name"]: item["marker"] for item in rows} != marker_by_name:
            raise ValueError("automatic mesh changed the marker identities of its pilot")
        return mesh, rows, mesh_report

    def assess_candidate(mesh, refinement):
        # Measure newly traced normals on the realized interfaces, whose
        # position can move with CAD faceting. Keep the field anchors fixed.
        final_features = film_probes if film is not None else _discover(mesh, air_markers, body_markers)
        retraced, missing = retrace_same_body_clearances(mesh, clearance_anchors)
        if do_air:
            final_features = list(dict.fromkeys([*final_features, *retraced]))
        missing_scopes = sorted(_feature_namespace(features) - _feature_namespace(final_features))
        measurements = measure_features(mesh, final_features)
        failed = [row for row in measurements["features"] if not row["pass"]]
        measurements["missing_scopes"] = missing_scopes
        measurements["missing_clearances"] = [
            {"same_body_marker": f.same_body_marker, "start_m": list(f.start_m), "end_m": list(f.end_m)}
            for f in missing
        ]
        measurements["pass"] = not (failed or missing_scopes or missing)
        corrections = []
        field = None
        if reference is not None:
            corrections, field = _air_field_sizes(
                mesh, reference, field_anchors, resolution_atol, resolution_rtol,
            )
        if film is None:
            for row in failed:
                feature = final_features[row["feature_index"]]
                corrections.append(normal_size(feature, factor=0.56 / (1.3 ** refinement)))
        return measurements, field, corrections

    best, history = _select_grading(
        sizes, rates=rates, budget=budget, build=build_candidate, assess=assess_candidate,
        max_attempts=MAX_LAYERED_PROFILE_ATTEMPTS if film is not None and do_air else MAX_PROFILE_ATTEMPTS,
    )
    selected = history[best.attempt - 1]
    if selected["growth_rate"] is not None:
        final_universe["airbox_growth_rate"] = selected["growth_rate"]
    report = {
        "schema_version": ALGORITHM,
        "bounds_m": [point.tolist() for point in bounds],
        "far_element_size_m": far,
        "growth_rate": selected["growth_rate"],
        "growth_rate_source": (
            "authored" if base.get("airbox_growth_rate") is not None
            else "automatic" if do_air else "default"
        ),
        "extent": extent_report,
        "geometry": _geometry_report(best.measurements),
        "texture_pilot": body_report,
        "reference_method": reference_method,
        "force": {
            "airbox": force_air,
            "body_object_ids": list(automatic.get("forced_body_object_ids", ())),
        },
        **({"thin_film": {"in_plane_maximum_element_size_m": film.in_plane_size_m,
                         "through_thickness_elements": film.layers}} if film is not None else {}),
        "pilot_tetrahedra": int(pilot.n_elements),
        "cavity_screen": {
            "initial_tetrahedra": screen_tetrahedra,
            "subcell_body_markers": sorted(cavity_markers),
            "pilot_curvature_factor": curvature,
        },
        "potential_order": 2 if do_air else None,
        "max_potential_dofs": budget,
        "effective_settings": _effective_settings(
            best.mesh_report, geometries, final_universe, workflow, object_ids, selected_bodies,
        ),
        "attempts": history,
        "selected_attempt": best.attempt,
        "seconds": monotonic() - started,
        "sample_state": "prescribed_initial_magnetization",
        "status": (
            "tolerance_unmet" if selected["status"] != "passed" or
            (extent_report is not None and not extent_report["converged"]) else "measured"
        ),
    }
    emit_progress_event({
        "kind": "automatic_fem_mesh_summary", "status": report["status"],
        "message": f"Automatic FEM mesh: {report['status']}",
    })
    result = best.mesh_report.to_dict()
    result["operation_statuses"].append({
        "kind": "automatic_mesh",
        "scope": "global",
        "requested": True,
        "status": "applied" if report["status"] == "measured" else "degraded",
        "details": report,
    })
    return best.mesh, best.rows, result
