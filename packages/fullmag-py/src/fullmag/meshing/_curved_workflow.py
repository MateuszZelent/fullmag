"""Validate and execute a single ordered shared-domain shell recipe."""

from __future__ import annotations

import math
from collections.abc import Mapping
from dataclasses import dataclass

from fullmag.model.geometry import Geometry

from ._curved_operations import CURVED_OPERATIONS, normalize_operation, validate_curved_sequence
from ._gmsh_types import AirboxOptions, MeshData
from ._mesh_targets import MeshOperationStatus


def has_curved_operations(workflow: Mapping[str, object] | None) -> bool:
    if not isinstance(workflow, Mapping):
        return False
    entries = workflow.get("per_geometry")
    for entry in (workflow, workflow.get("default_mesh"), *(entries if isinstance(entries, list) else ())):
        ops = entry.get("operations") if isinstance(entry, Mapping) else None
        if isinstance(ops, list) and any(
            isinstance(op, Mapping) and op.get("kind") in CURVED_OPERATIONS for op in ops
        ):
            return True
    return False


def geometry_build_workflow(options: dict[str, object]) -> dict[str, object]:
    """Recover the same recipe from Control Room's object-ID keyed mesh form."""
    entries = options.get("per_geometry")
    workflow = {"mesh_options": options, "per_geometry": entries if isinstance(entries, list) else []}
    if not has_curved_operations(workflow):
        return workflow
    if not isinstance(entries, list) or len(entries) != 1 or not isinstance(entries[0], Mapping):
        raise ValueError("woodpile_shell requires one magnetic object")

    # The scene includes the inactive adaptive settings and the defaults of
    # ScriptBuilderMeshState even when the script sets no global controls.
    from ._gmsh_types import _NEUTRAL_OBJECT_MESH_CONTROLS

    for key, value in options.items():
        if key in {"per_geometry", "domain_mesh_mode", "build_requested", "object_name_aliases"}:
            continue
        if key.startswith("adaptive_") and not options.get("adaptive_enabled"):
            continue
        if key in _NEUTRAL_OBJECT_MESH_CONTROLS and value == _NEUTRAL_OBJECT_MESH_CONTROLS[key]:
            continue
        if value is not None and value != "" and value != []:
            raise ValueError(f"woodpile_shell does not support global option {key}")

    entry = {key: value for key, value in entries[0].items() if value is not None and value != "" and value != []}
    owner = entry.get("object_id")
    if not owner or entry.get("geometry") != owner or entry.pop("geometry_name", owner) != owner:
        raise ValueError("inconsistent Control Room geometry and object_id")
    # Control Room sends display metadata alongside the stable owner ID.
    # It must never redirect shell operations or enter the sizing recipe.
    name = entry.pop("object_name", owner)
    aliases = options.get("object_name_aliases", {})
    if not isinstance(name, str) or not name.strip():
        raise ValueError("invalid Control Room object_name")
    if not isinstance(aliases, Mapping) or (aliases and aliases != {name.strip(): owner}):
        raise ValueError("inconsistent Control Room object_name_aliases and object_id")
    for key in ("hmax", "hmin", "minimum_element_size", "maximum_element_size"):
        if isinstance(entry.get(key), str):
            entry[key] = float(entry[key])
    ops = entry.get("operations")
    if not isinstance(ops, list) or not all(isinstance(op, Mapping) for op in ops):
        raise ValueError("woodpile_shell requires an ordered list of object operations")
    return {
        "build_target": "domain",
        "domain_mesh_mode": options.get("domain_mesh_mode", "generated_shared_domain_mesh"),
        "per_geometry": [entry],
        "operations": [dict(op, geometry=owner, object_id=owner) for op in ops],
    }


def _size(entry: Mapping[str, object], key: str, alias: str | None = None) -> float:
    alias = alias or key
    x = entry.get(key, entry.get(alias))
    if (isinstance(x, bool) or not isinstance(x, (int, float))
            or not math.isfinite(x) or x <= 0 or entry.get(alias, x) != x):
        raise ValueError(f"woodpile_shell requires a consistent positive {key} in metres")
    return float(x)


@dataclass(frozen=True)
class ShellRecipe:
    hmax: float
    hmin: float
    profile: dict[str, object]
    refinements: list[dict[str, object]]


def shell_recipe(
    workflow: Mapping[str, object], geometries: list[Geometry], *,
    geometry_object_ids: Mapping[str, str] | None, geometry_order: object,
    universe: Mapping[str, object] | None,
) -> ShellRecipe:
    """Check both persisted operation views before touching the CAD kernel."""
    if geometry_order != "quadratic":
        raise ValueError("woodpile_shell requires fem_geometry_order('quadratic')")
    if (workflow.get("domain_mesh_mode") != "generated_shared_domain_mesh"
            or workflow.get("build_target") != "domain"
            or workflow.get("domain_mesh_source") or workflow.get("frozen_magnetic_submesh_source")):
        raise ValueError("woodpile_shell requires a generated_shared_domain_mesh without imports")
    defaults = workflow.get("default_mesh", {})
    if (not isinstance(defaults, Mapping) or set(defaults) - {"build_requested"}
            or workflow.get("mesh_options") or workflow.get("automatic")):
        raise ValueError("woodpile_shell does not combine with global mesh options or automatic meshing")
    if not universe or universe.get("mode") != "manual" or universe.get("size") is None:
        raise ValueError("woodpile_shell requires a manual study universe with explicit size")
    for key in ("airbox_hmin", "airbox_curvature_factor", "airbox_narrow_region_resolution"):
        if universe.get(key) is not None:
            raise ValueError(f"woodpile_shell does not support {key}")
    if universe.get("airbox_grading") not in (None, "linear") or universe.get("shape", "box") != "box":
        raise ValueError("woodpile_shell requires linear grading in a box")
    _size(universe, "airbox_hmax")
    if _size(universe, "airbox_growth_rate") <= 1:
        raise ValueError("woodpile_shell requires airbox_growth_rate > 1")
    entries = workflow.get("per_geometry")
    if (len(geometries) != 1 or not isinstance(entries, list)
            or len(entries) != 1 or not isinstance(entries[0], Mapping)):
        raise ValueError("woodpile_shell requires one magnetic object")
    entry = entries[0]
    name = geometries[0].geometry_name
    owner = entry.get("object_id")
    if (name != entry.get("geometry") or not isinstance(owner, str) or not owner.strip()
            or (geometry_object_ids is not None and geometry_object_ids.get(name) != owner)):
        raise ValueError("woodpile_shell geometry or object_id is inconsistent with the model")
    unsupported = set(entry) - {
        "geometry", "object_id", "mode", "operations", "build_requested",
        "hmin", "hmax", "minimum_element_size", "maximum_element_size",
    }
    if unsupported or entry.get("mode") != "custom":
        raise ValueError(f"woodpile_shell requires custom sizes without extra options: {sorted(unsupported)}")
    ops = entry.get("operations")
    if not isinstance(ops, list) or not ops or not all(isinstance(op, Mapping) for op in ops):
        raise ValueError("woodpile_shell requires an ordered list of object operations")
    declared = workflow.get("operations")
    expected = [dict(op, geometry=name, object_id=owner) for op in ops]
    if declared != expected:
        raise ValueError("inconsistent operation parameters, order, geometry or object_id")
    validate_curved_sequence(ops)
    params = [normalize_operation(op["kind"], op["params"]) for op in ops]
    return ShellRecipe(
        _size(entry, "maximum_element_size", "hmax"), _size(entry, "minimum_element_size", "hmin"),
        params[0], params[1:],
    )


def build_shell(
    geometry: Geometry, recipe: ShellRecipe, airbox: AirboxOptions,
) -> tuple[MeshData, list[MeshOperationStatus]]:
    from ._gmsh_woodpile_shell import generate_woodpile_shell
    from ._quadratic_refinement import refine_region
    from ._shell_topology import ShellGeometry

    # Keep the original CAD coordinates for sorting nearly tied edge lengths.
    # A round trip through SI can change their order by one floating-point bit.
    work_geometry = ShellGeometry()
    mesh, summary = generate_woodpile_shell(
        geometry, universe_size=airbox.size, universe_center=airbox.center,
        air_hmax=airbox.maximum_element_size, growth_rate=airbox.grading_ratio,
        hmax=recipe.hmax, hmin=recipe.hmin, params=recipe.profile, work_geometry=work_geometry,
    )
    statuses = [MeshOperationStatus(
        kind="woodpile_shell", scope=geometry.geometry_name, requested=True, status="applied",
        actual_method="conformal_occ", details=summary,
    )]
    for rule in recipe.refinements:
        mesh, summary = refine_region(mesh, marker=1, params=rule, work_geometry=work_geometry)
        statuses.append(MeshOperationStatus(
            kind="refine_region", scope=geometry.geometry_name, requested=True, status="applied",
            actual_method="quadratic_edge_bisection", details=summary,
        ))
    return mesh, statuses
