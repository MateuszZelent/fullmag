"""Shared-domain FEM mesh build for the live workspace (ADR 0074).

For ordinary scenes, the Control Room builds the solver mesh from the scene
geometry, universe and mesh policies alone (materials, initial state,
interactions and study stages are not read; Compute validates them later).
When ``study.automatic_mesh`` is active, the Control Room supplies the
canonical ``automatic_scene`` subset so ``realize_automatic_mesh`` can compute
field-guided sizing without creating a ``RunIntent`` or requiring study stages.

Input (``--payload-json <path>`` or stdin JSON)::

    {
      "geometries": [GeometryEntryIR, ...],      # geometry name == object_id
      "geometry_object_ids": {name: object_id},
      "object_regions": [...],                  # ordinary Build, mesh inputs only
      "declared_universe": {...},                # scene universe policy
      "hmax": float | null,                      # body maximum element size
      "order": int,
      "geometry_order": "auto" | "linear" | "quadratic",  # optional
      "mesh_name": str,
      "mesh_options": {...},                     # shared-domain policy + per_geometry
      "automatic_scene": {...},                  # optional, only when study.automatic_mesh is active
      "shared_domain_mesh_source": {...},       # explicit domain instead of a generated mesh
      "source_root": str                         # script asset parent, supplied by the API
    }

Output (stdout JSON): ``mesh`` in the canonical ``MeshIR`` layout plus the
region markers, quality summaries, statistics and build provenance that the
Rust API publishes into the live mesh workspace.
"""

from __future__ import annotations

import argparse
import json
import math
import os
import sys
from collections.abc import Mapping, Sequence
from pathlib import Path
from typing import Any

from ..model import BackendTarget
from ..model.discretization import FEM, validate_fem_geometry_order
from .asset_pipeline import realize_fem_domain_mesh_asset_from_components_with_report
from .remesh_cli import _geometry_from_ir, _mesh_result_payload

GEOMETRY_MESH_BUILD_SCHEMA = "fullmag.geometry_mesh_build.v1"
GENERATION_MODE = "geometry_only_shared_domain"

# Flat topology keys of ``_mesh_result_payload`` regrouped into ``MeshIR``.
_CELL_KEYS = {
    "cell_types": "types",
    "cell_offsets": "offsets",
    "cell_nodes": "nodes",
    "cell_global_ordinals": "global_ordinals",
    "cell_mesh_parts": "mesh_parts",
}
_FACET_KEYS = {
    "facet_types": "types",
    "facet_roles": "roles",
    "facet_offsets": "offsets",
    "facet_nodes": "nodes",
    "facet_global_ordinals": "global_ordinals",
}


class GeometryMeshBuildError(ValueError):
    """An authored input that cannot be meshed; the message is user-facing."""


def _universe_has_air(universe: Mapping[str, object]) -> bool:
    size = universe.get("size")
    if isinstance(size, (list, tuple)) and len(size) == 3:
        return True
    padding = universe.get("padding")
    return isinstance(padding, (list, tuple)) and any(
        isinstance(value, (int, float)) and value > 0.0 for value in padding
    )


def _validated_payload(
    payload: Mapping[str, Any],
) -> tuple[list[Any], Mapping[str, object], float | None, int]:
    has_automatic = isinstance(payload.get("automatic_scene"), Mapping)
    raw_geometries = payload.get("geometries")
    if not isinstance(raw_geometries, list) or not raw_geometries:
        raise GeometryMeshBuildError("Add at least one object before building the mesh.")
    universe = payload.get("declared_universe")
    if not has_automatic and (not isinstance(universe, Mapping) or not _universe_has_air(universe)):
        raise GeometryMeshBuildError(
            "The FEM mesh needs a surrounding air domain: set the Universe size "
            "(Manual) or a positive Auto padding before building."
        )
    if not isinstance(universe, Mapping):
        universe = {}
    hmax = payload.get("hmax")
    valid_hmax = (not isinstance(hmax, bool) and isinstance(hmax, (int, float))
                  and math.isfinite(float(hmax)) and float(hmax) > 0.0)
    if not valid_hmax and not isinstance(payload.get("automatic_scene"), Mapping):
        raise GeometryMeshBuildError(
            "Set the maximum element size (h_max) of the shared-domain mesh policy before building."
        )
    parsed_hmax = float(hmax) if valid_hmax else None
    order = int(payload.get("order") or 1)
    for region in payload.get("object_regions") or ():
        if isinstance(region, Mapping) and region.get("enabled", True):
            policy = region.get("mesh_policy")
            if isinstance(policy, Mapping) and policy.get("order") is not None:
                from ._size_field_plan import _validate_region_mesh_policy_order
                _validate_region_mesh_policy_order(str(region.get("region_id") or ""), policy)
    if order not in (1, 2):
        raise GeometryMeshBuildError("FEM polynomial order must be 1 (P1) or 2 (P2).")
    geometries = [_geometry_from_ir(entry) for entry in raw_geometries]
    return geometries, universe, parsed_hmax, order


def _normalized_object_regions(raw: object) -> list[dict[str, Any]]:
    if not isinstance(raw, list):
        return []
    result: list[dict[str, Any]] = []
    for item in raw:
        if not isinstance(item, Mapping):
            continue
        result.append(dict(item))
    return result


def _canonical_object_region_key(region: Mapping[str, Any]) -> dict[str, Any]:
    return {
        "region_id": region.get("region_id"),
        "owner_object": region.get("owner_object"),
        "shape": region.get("shape"),
        "frame": region.get("frame", "object"),
        "enabled": bool(region.get("enabled", True)),
        "priority": int(region.get("priority") or 0),
        "realization_policy": region.get("realization_policy") or "inherit",
        "mesh_policy": region.get("mesh_policy"),
    }


def _validated_object_regions(
    payload: Mapping[str, Any], geometries: list[Any],
) -> list[dict[str, Any]]:
    from ..model.structure import ObjectRegion

    regions = payload.get("object_regions", [])
    if not isinstance(regions, list):
        raise GeometryMeshBuildError("object_regions must be a list.")
    owners = {geometry.geometry_name for geometry in geometries}
    seen: set[str] = set()
    for region in regions:
        if not isinstance(region, dict):
            raise GeometryMeshBuildError("Each object region must be a mapping.")
        region_id = region.get("region_id")
        if not isinstance(region_id, str) or not region_id.strip() or region_id in seen:
            raise GeometryMeshBuildError(f"Missing or duplicate mesh region ID: {region_id!r}.")
        seen.add(region_id)
        owner = region.get("owner_object")
        if not isinstance(owner, str) or owner not in owners or region.get("owner_geometry_name") != owner:
            raise GeometryMeshBuildError(f"Mesh region {region_id!r} has no matching owner geometry.")
        policy = region.get("mesh_policy")
        if not region.get("enabled", True) or policy is None:
            continue
        shape = region.get("shape")
        if not isinstance(policy, Mapping) or not isinstance(shape, Mapping):
            raise GeometryMeshBuildError(f"Mesh region {region_id!r} requires a shape and a policy mapping.")
        if policy and shape.get("kind") not in {"box", "cylinder", "sphere"}:
            raise GeometryMeshBuildError(f"Mesh region {region_id!r} cannot size shape {shape.get('kind')!r}.")
        # Match the public Python validator without materializing a study or any physics.
        try:
            ObjectRegion(owner, region_id, dict(shape), region_id=region_id).mesh(**policy)
        except (ValueError, TypeError) as exc:
            raise GeometryMeshBuildError(f"Mesh region {region_id!r}: {exc}") from exc
    return regions


def _validate_automatic_scene_inputs(scene: Mapping[str, Any]) -> None:
    raw_objects = scene.get("objects")
    if not isinstance(raw_objects, list) or not raw_objects:
        raise GeometryMeshBuildError("Add at least one object before building the mesh.")
    study = scene.get("study")
    study_map = study if isinstance(study, Mapping) else {}
    automatic = study_map.get("automatic_mesh")
    automatic_map = automatic if isinstance(automatic, Mapping) else {}
    if automatic_map.get("airbox") is None:
        universe = study_map.get("universe_mesh")
        if not isinstance(universe, Mapping):
            universe = scene.get("universe") if isinstance(scene.get("universe"), Mapping) else {}
        if not _universe_has_air(universe):
            raise GeometryMeshBuildError(
                "The FEM mesh needs a surrounding air domain: set the Universe size "
                "(Manual), a positive Auto padding, or enable automatic Airbox sizing before building."
            )
    materials_by_id = {
        str(entry.get("id")): entry
        for entry in (scene.get("materials") or [])
        if isinstance(entry, Mapping) and entry.get("id")
    }
    mag_assets_by_id = {
        str(entry.get("id")): entry
        for entry in (scene.get("magnetization_assets") or [])
        if isinstance(entry, Mapping) and entry.get("id")
    }
    magnets = [
        obj for obj in raw_objects
        if isinstance(obj, Mapping) and str(obj.get("role") or "magnet").lower() == "magnet"
    ]
    if not magnets:
        raise GeometryMeshBuildError(
            "Automatic FEM mesh preparation requires at least one magnetic object."
        )
    for obj in magnets:
        label = str(obj.get("name") or obj.get("id") or "magnetic object")
        mat = obj.get("material")
        if not isinstance(mat, Mapping):
            mat_asset = materials_by_id.get(str(obj.get("material_ref") or ""))
            mat = mat_asset.get("properties") if isinstance(mat_asset, Mapping) else None
        ms = mat.get("Ms") if isinstance(mat, Mapping) else None
        aex = mat.get("Aex") if isinstance(mat, Mapping) else None
        if (
            isinstance(ms, bool)
            or isinstance(aex, bool)
            or not isinstance(ms, (int, float))
            or not isinstance(aex, (int, float))
            or not math.isfinite(float(ms))
            or not math.isfinite(float(aex))
            or not (float(ms) > 0.0 and float(aex) > 0.0)
        ):
            raise GeometryMeshBuildError(
                f"Assign a magnetic material with positive Ms and Aex to '{label}' "
                "before building an automatic FEM mesh."
            )
        has_mag = (
            isinstance(obj.get("magnetization"), Mapping)
            or isinstance(obj.get("initial_state"), Mapping)
            or str(obj.get("magnetization_ref") or "") in mag_assets_by_id
        )
        if not has_mag:
            raise GeometryMeshBuildError(
                f"Assign an initial magnetization to '{label}' "
                "before building an automatic FEM mesh."
            )


def _remap_report_geometry_owners(
    region_markers: list[dict[str, Any]],
    report_payload: dict[str, Any],
    owner_by_geometry_name: Mapping[str, str],
) -> tuple[list[dict[str, Any]], dict[str, Any]]:
    remapped_markers = [
        {
            **marker,
            "geometry_name": owner_by_geometry_name.get(
                str(marker.get("geometry_name") or ""),
                str(marker.get("geometry_name") or ""),
            ),
        }
        for marker in region_markers
    ]
    updated_report = dict(report_payload)
    updated_report["region_markers"] = [dict(marker) for marker in remapped_markers]
    raw_object_markers = updated_report.get("object_region_markers")
    if isinstance(raw_object_markers, list):
        remapped_object_markers = []
        for entry in raw_object_markers:
            if not isinstance(entry, Mapping):
                remapped_object_markers.append(entry)
                continue
            remapped_entry = dict(entry)
            for key in ("geometry_name", "owner_geometry"):
                raw_name = remapped_entry.get(key)
                if isinstance(raw_name, str) and raw_name:
                    remapped_entry[key] = owner_by_geometry_name.get(raw_name, raw_name)
            remapped_object_markers.append(remapped_entry)
        updated_report["object_region_markers"] = remapped_object_markers
    resolutions = updated_report.get("selector_resolution")
    if isinstance(resolutions, list):
        remapped = []
        for entry in resolutions:
            if isinstance(entry, Mapping) and entry.get("kind") == "woodpile_fragment":
                name = str(entry["geometry_name"])
                owner = owner_by_geometry_name.get(name, entry.get("owner_object_id", name))
                entry = {**entry, "geometry_name": owner, "owner_object_id": owner}
            remapped.append(entry)
        updated_report["selector_resolution"] = remapped
    per_object_targets = updated_report.get("effective_per_object_targets")
    if isinstance(per_object_targets, Mapping):
        updated_report["effective_per_object_targets"] = {
            owner_by_geometry_name.get(str(name), str(name)): target
            for name, target in per_object_targets.items()
        }
    return remapped_markers, updated_report


def _realized_automatic_mesh_options(report_payload: Mapping[str, Any]) -> dict[str, Any]:
    realized: dict[str, Any] = {}
    statuses = report_payload.get("operation_statuses")
    auto_details: Mapping[str, Any] | None = None
    if isinstance(statuses, list):
        for entry in statuses:
            if isinstance(entry, Mapping) and entry.get("kind") == "automatic_mesh":
                details = entry.get("details")
                if isinstance(details, Mapping):
                    auto_details = details
                    break
    effective = auto_details.get("effective_settings") if isinstance(auto_details, Mapping) else None
    if isinstance(effective, Mapping):
        algorithm_3d = effective.get("algorithm_3d")
        if isinstance(algorithm_3d, int) and not isinstance(algorithm_3d, bool):
            realized["algorithm_3d"] = algorithm_3d
        optimize = effective.get("optimize")
        if isinstance(optimize, str) and optimize.strip():
            realized["optimize"] = optimize.strip()
        optimize_iters = effective.get("optimize_iterations")
        if isinstance(optimize_iters, int) and not isinstance(optimize_iters, bool) and optimize_iters > 0:
            realized["optimize_iterations"] = optimize_iters
        airbox = effective.get("airbox")
        if isinstance(airbox, Mapping):
            growth = airbox.get("airbox_growth_rate")
            if (
                not isinstance(growth, bool)
                and isinstance(growth, (int, float))
                and math.isfinite(float(growth))
                and float(growth) > 0.0
            ):
                realized["growth_rate"] = float(growth)
    return realized


_OPTIONAL_STUDY_OBJECT_KEYS = frozenset({
    "automatic_mesh",
    "demag_realization",
    "fem_domain_mesh",
    "initial_state",
    "rotated_interfacial_dmi",
    "rotated_interfacial_dmi_object_ids",
    "shared_domain_mesh_source",
    "universe_mesh",
})

_OPTIONAL_SCENE_OBJECT_KEYS = frozenset({
    "absorbing_boundary",
    "magnetization_ref",
    "mesh_override",
    "notes",
    "object_mesh",
    "region_name",
})


def _sanitize_automatic_scene_document(automatic_scene: Mapping[str, Any]) -> dict[str, Any]:
    cleaned: dict[str, Any] = {
        key: value
        for key, value in automatic_scene.items()
        if not (key == "universe" and value is None)
    }
    raw_objects = cleaned.get("objects")
    if isinstance(raw_objects, list):
        cleaned["objects"] = [
            {
                key: value
                for key, value in item.items()
                if not (key in _OPTIONAL_SCENE_OBJECT_KEYS and value is None)
            }
            if isinstance(item, Mapping)
            else item
            for item in raw_objects
        ]
    raw_study = cleaned.get("study")
    if isinstance(raw_study, Mapping):
        cleaned["study"] = {
            key: value
            for key, value in raw_study.items()
            if not (key in _OPTIONAL_STUDY_OBJECT_KEYS and value is None)
        }
    return cleaned


def _build_automatic_scene_mesh(payload: Mapping[str, Any], automatic_scene: Mapping[str, Any]) -> tuple[Any, list[dict[str, Any]], dict[str, Any], float, int]:
    from ..runtime.script_builder.direct_problem import materialize_loaded_problem

    sanitized_scene = _sanitize_automatic_scene_document(automatic_scene)
    _validate_automatic_scene_inputs(sanitized_scene)
    raw_source_root = payload.get("source_root")
    resolved_root = (
        Path(raw_source_root).resolve()
        if isinstance(raw_source_root, str) and raw_source_root.strip()
        else Path.cwd().resolve()
    )
    try:
        loaded = materialize_loaded_problem(
            sanitized_scene,
            source_root=resolved_root,
            lightweight_assets=True,
            include_authored_stages=False,
            include_legacy_relax_stages=False,
            load_pinned_mesh=False,
        )
        owner_by_geometry_name = loaded.problem._geometry_object_ids()
        built = loaded.problem.to_ir(
            requested_backend=BackendTarget.FEM,
            source_root=resolved_root,
            _domain_mesh_build_only=True,
        )
    except (ValueError, TypeError) as exc:
        raise GeometryMeshBuildError(str(exc)) from exc

    raw_report = built.get("build_report")
    if not isinstance(raw_report, Mapping):
        raise GeometryMeshBuildError("Automatic FEM mesh preparation did not return a build report.")
    raw_markers = built.get("region_markers")
    markers_list = [dict(item) for item in raw_markers] if isinstance(raw_markers, list) else []
    region_markers, report_payload = _remap_report_geometry_owners(
        markers_list,
        dict(raw_report),
        owner_by_geometry_name,
    )
    return (
        built["domain_mesh"],
        region_markers,
        report_payload,
        float(built["hmax"]),
        int(built["order"]),
    )


def _explicit_mesh_result(payload: Mapping[str, Any], geometry_order: str | None) -> dict[str, Any]:
    """Publish a verified archive through the same topology and statistics path as Build."""
    from ..runtime.domain_mesh_source import _resolve_owner, normalize_shared_domain_mesh_source
    from ..runtime.script_builder.authoring_doc import validate_fem_domain_mesh_reference
    from ..runtime.script_builder.direct_problem import resolve_pinned_fem_mesh_source
    from .persistence import load_mesh_artifact

    root = payload.get("source_root")
    if not isinstance(root, str) or not Path(root).is_absolute():
        raise GeometryMeshBuildError("Explicit mesh requires the script asset root.")
    try:
        source = normalize_shared_domain_mesh_source(payload["shared_domain_mesh_source"])
        if source["kind"] != "explicit":
            raise GeometryMeshBuildError("Missing explicit mesh declaration.")
        path = resolve_pinned_fem_mesh_source(source, source_root=root)
        if path.suffix != ".fullmag-mesh":
            raise GeometryMeshBuildError("For an explicit solver mesh, Build requires a .fullmag-mesh file.")
        if not path.is_file():
            raise GeometryMeshBuildError("The explicit mesh file is unavailable under the script root.")
        digest = None
        if payload.get("fem_domain_mesh") is not None:
            pin = validate_fem_domain_mesh_reference(payload["fem_domain_mesh"])
            if resolve_pinned_fem_mesh_source(pin, source_root=root) != path:
                raise GeometryMeshBuildError("The explicit and pinned mesh sources disagree.")
            digest = pin["sha256"]
        artifact = load_mesh_artifact(path, expected_sha256=digest, _include_source_sha256=True)
    except GeometryMeshBuildError:
        raise
    except OSError as exc:
        raise GeometryMeshBuildError("The explicit mesh file is unavailable under the script root.") from exc
    except ValueError as exc:
        raise GeometryMeshBuildError(str(exc)) from exc

    if (artifact.region_markers != source["region_markers"] or
            ("object_region_markers" in source and
             artifact.object_region_markers != source["object_region_markers"])):
        raise GeometryMeshBuildError("Explicit mesh markers do not match the saved artifact.")
    # Compute inherits a missing subregion table from the archive. Resolve
    # its names using the same ID-first, unique enabled owner rule as Apply.
    root_ids = set(payload["geometry_object_ids"].values())
    if "object_region_markers" not in source and artifact.object_region_markers:
        geometries = list(payload["geometry_object_ids"].items())
        try:
            source["object_region_markers"] = artifact.object_region_markers
            for row in artifact.object_region_markers:
                target = _resolve_owner("object_region_markers", row["geometry_name"],
                                        geometries, payload.get("object_regions", []))
                source["marker_owners"].append({
                    **row, "table": "object_region_markers", "target": target,
                })
            source = normalize_shared_domain_mesh_source(source)
        except ValueError as exc:
            raise GeometryMeshBuildError(str(exc)) from exc

    # Only the viewport projection addresses objects by their immutable IDs.
    markers = {"region_markers": [], "object_region_markers": []}
    for owner in source["marker_owners"]:
        target = owner["target"]
        if target["object_id"] not in root_ids:
            raise GeometryMeshBuildError("Explicit mesh marker owner is missing from the scene.")
        markers[owner["table"]].append({
            "geometry_name": target.get("region_id", target["object_id"]), "marker": owner["marker"],
        })
    if {row["geometry_name"] for row in markers["region_markers"]} != root_ids:
        raise GeometryMeshBuildError("Explicit mesh does not cover all solver object owners.")
    mesh = artifact.mesh
    mapped = mesh.quadratic_geometry is not None
    if geometry_order in ("quadratic", "linear") and mapped != (geometry_order == "quadratic"):
        raise GeometryMeshBuildError("Explicit mesh conflicts with requested geometry_order.")
    return _mesh_result_payload(
        mesh, mesh_name=artifact.mesh_name, generation_mode="explicit_shared_domain_mesh",
        mesh_provenance={
            "geometry_kind": "shared_domain",
            "geometry_order": geometry_order,
            "resolved_geometry_order": 2 if mapped else 1,
            "shared_domain_build_mode": "explicit",
            "source_sha256": artifact.source_sha256,
            "source_topology_fingerprint": artifact.topology_fingerprint,
        },
        region_markers=markers["region_markers"],
        object_region_markers=markers["object_region_markers"],
        inline_topology_max_bytes=sys.maxsize,
    )


def build_geometry_only_mesh(payload: Mapping[str, Any]) -> dict[str, Any]:
    geometry_order = payload.get("geometry_order")
    if geometry_order is not None:
        geometry_order = validate_fem_geometry_order(geometry_order)
    if payload.get("shared_domain_mesh_source") is not None:
        return _geometry_mesh_output(_explicit_mesh_result(payload, geometry_order))
    mesh_name = str(payload.get("mesh_name") or "study_domain")
    raw_options = payload.get("mesh_options")
    mesh_options = dict(raw_options) if isinstance(raw_options, Mapping) else {}
    automatic_scene = payload.get("automatic_scene")
    if isinstance(automatic_scene, Mapping):
        if (automatic_scene.get("study") or {}).get("fem_geometry_order") != geometry_order:
            raise GeometryMeshBuildError("Automatic mesh and study disagree on geometry_order")
        mesh_data, region_markers, report_payload, hmax, order = _build_automatic_scene_mesh(
            payload,
            automatic_scene,
        )
        build_mode = report_payload.get("build_mode")
        object_region_markers = list(report_payload.get("object_region_markers") or [])
        provenance_mesh_options = _realized_automatic_mesh_options(report_payload)
    else:
        from ._curved_workflow import geometry_build_workflow

        geometries, universe, hmax, order = _validated_payload(payload)
        assert hmax is not None
        per_geometry = mesh_options.get("per_geometry")
        raw_object_ids = payload.get("geometry_object_ids")
        if payload.get("mesh_interfaces"):
            from ._local_rules import with_interface_fields
            policies = {g.geometry_name: None for g in geometries}
            policies.update({p["geometry"]: p for p in per_geometry or ()})
            resolved = with_interface_fields(policies, payload["mesh_interfaces"])
            per_geometry = [dict(p, geometry=owner, object_id=owner) for owner, p in resolved.items() if p]
            mesh_options["per_geometry"] = per_geometry
        mesh_data, region_markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
            geometries,
            FEM(order=order, maximum_element_size=hmax, geometry_order=geometry_order),
            **({"geometry_order": geometry_order} if geometry_order is not None else {}),
            study_universe=universe,
            mesh_workflow={
                **geometry_build_workflow(mesh_options),
                **({"geometry_material_ids": payload["geometry_material_ids"]}
                   if payload.get("geometry_material_ids") else {}),
            },
            geometry_object_ids=dict(raw_object_ids) if isinstance(raw_object_ids, Mapping) else None,
            object_regions=_validated_object_regions(payload, geometries),
        )
        report_payload = report.to_dict()
        build_mode = report.build_mode
        object_region_markers = report.object_region_markers
        provenance_mesh_options = mesh_options
    mapped = getattr(mesh_data, "quadratic_geometry", None) is not None
    if geometry_order in ("quadratic", "linear") and mapped != (geometry_order == "quadratic"):
        raise GeometryMeshBuildError("Generated mesh conflicts with requested geometry_order")
    result = _mesh_result_payload(
        mesh_data,
        mesh_name=mesh_name,
        generation_mode=GENERATION_MODE,
        mesh_provenance={
            "geometry_kind": "shared_domain",
            **({"geometry_order": geometry_order} if geometry_order is not None else {}),
            "resolved_geometry_order": 2 if mapped else 1,
            "order": order,
            "hmax": hmax,
            "mesh_options": provenance_mesh_options,
            "shared_domain_build_mode": build_mode,
            "fallbacks_triggered": report_payload["fallbacks_triggered"],
            "effective_airbox_target": report_payload["effective_airbox_target"],
            "effective_per_object_targets": report_payload["effective_per_object_targets"],
            "used_size_field_kinds": report_payload["used_size_field_kinds"],
            "operation_statuses": report_payload["operation_statuses"],
            "size_fields_realized": report_payload.get("size_fields_realized", []),
            "shared_domain_build_report": report_payload,
        },
        region_markers=region_markers,
        object_region_markers=object_region_markers,
        # The API reads one stdout document; a separate topology file would
        # need its own ownership and cleanup contract.
        inline_topology_max_bytes=sys.maxsize,
    )
    return _geometry_mesh_output(result)


def _geometry_mesh_output(result: dict[str, Any]) -> dict[str, Any]:
    mesh: dict[str, Any] = {
        "mesh_name": result.pop("mesh_name"),
        "nodes": result.pop("nodes"),
        "cells": {target: result.pop(source) for source, target in _CELL_KEYS.items()},
        "element_markers": result.pop("element_markers"),
        "facets": {target: result.pop(source) for source, target in _FACET_KEYS.items()},
        "boundary_markers": result.pop("boundary_markers"),
    }
    if "quadratic_geometry" in result:
        mesh["quadratic_geometry"] = result.pop("quadratic_geometry")
    for key in ("periodic_boundary_pairs", "periodic_node_pairs"):
        pairs = result.pop(key)
        if pairs:
            mesh[key] = pairs
    return {"schema": GEOMETRY_MESH_BUILD_SCHEMA, "mesh": mesh, **result}


# Unset fields carried across the Rust SceneDocument boundary by the per-object
# mesh form. Keep this list explicit: a new mesh option must qualify separately.
_UNSET_INHERITED_MESH_TEXT = frozenset({
    "hmax", "hmin", "maximum_element_size", "minimum_element_size",
    "curvature_factor", "growth_rate", "maximum_element_growth_rate",
    "narrow_region_resolution", "interface_hmax", "interface_thickness",
    "transition_distance", "edge_maximum_element_size", "edge_thickness",
    "edge_transition_distance", "corner_maximum_element_size", "corner_extent",
    "corner_transition_distance", "resolved_growth_rate",
})


def _inherits_mesh_options(entry: object) -> bool:
    if not isinstance(entry, Mapping) or entry.get("mode") != "inherit":
        return False
    return all(
        key in {"geometry", "geometry_name", "object_id", "mode"}
        or (key in _UNSET_INHERITED_MESH_TEXT and value == "")
        or (key == "build_requested" and value is False)
        for key, value in entry.items()
    )


def _ordinary_shared_workflow(workflow: Mapping[str, Any]) -> bool:
    if workflow.get("domain_mesh_mode") not in (None, "generated_shared_domain_mesh"):
        return False
    if workflow.get("operations") or workflow.get("domain_mesh_source") or workflow.get("automatic"):
        return False
    return all(_inherits_mesh_options(entry) for entry in workflow.get("per_geometry", ()))


def _geometry_shapes(entries, owner_ids):
    """Compare geometry by stable owner and physical parameters."""
    def shape(entry):
        kind = entry["kind"]
        if kind not in {"box", "cylinder", "ellipsoid", "sphere", "sin_waveguide", "arch_waveguide", "wrinkle_shell", "woodpile", "translate"}:
            raise ValueError("geometry requires its native materialization")
        result = {key: value for key, value in entry.items() if key != "name"}
        if kind == "translate":
            result["base"] = shape(result["base"])
        return result

    return [(owner_ids[entry["name"]], shape(entry)) for entry in entries]


def _canonical_automatic_mesh(raw: Mapping[str, Any]) -> dict[str, Any]:
    """Normalize an automatic_mesh policy identically to world.py:11077-11083."""
    out: dict[str, Any] = {}
    airbox = raw.get("airbox")
    if isinstance(airbox, Mapping):
        clean_air: dict[str, Any] = {}
        for key, value in airbox.items():
            if value is None:
                continue
            if key == "force" and value is False:
                continue
            if key == "max_dofs" and isinstance(value, (int, float)) and not isinstance(value, bool):
                clean_air[str(key)] = int(value)
            elif isinstance(value, (int, float)) and not isinstance(value, bool):
                clean_air[str(key)] = float(value)
            else:
                clean_air[str(key)] = value
        out["airbox"] = clean_air
    body_ids = sorted(
        str(item).strip()
        for item in (raw.get("body_object_ids") or ())
        if isinstance(item, str) and item.strip()
    )
    if body_ids:
        out["body_object_ids"] = body_ids
    forced_ids = sorted(
        str(item).strip()
        for item in (raw.get("forced_body_object_ids") or ())
        if isinstance(item, str) and item.strip()
    )
    if forced_ids:
        out["forced_body_object_ids"] = forced_ids
    return out


def _canonical_study_universe(raw: Mapping[str, Any] | None) -> dict[str, Any]:
    if not isinstance(raw, Mapping):
        return {"mode": "auto"}
    mode = str(raw.get("mode") or "auto").strip().lower()
    out: dict[str, Any] = {"mode": mode}
    for key in (
        "size",
        "center",
        "padding",
        "airbox_hmax",
        "airbox_hmin",
        "airbox_growth_rate",
        "airbox_grading",
        "airbox_curvature_factor",
        "airbox_shape",
    ):
        value = raw.get(key)
        if value is None or (isinstance(value, str) and not value.strip()):
            continue
        if key in ("size", "center", "padding") and isinstance(value, (list, tuple)):
            vec = [float(coord) for coord in value]
            if (
                key == "center"
                and mode == "auto"
                and raw.get("size") is None
                and all(coord == 0.0 for coord in vec)
            ):
                continue
            if key == "padding" and (mode == "manual" or all(coord == 0.0 for coord in vec)):
                continue
            out[key] = vec
        elif key in ("airbox_hmax", "airbox_hmin", "airbox_growth_rate", "airbox_curvature_factor"):
            if isinstance(value, (int, float)) and not isinstance(value, bool):
                out[key] = float(value)
            elif isinstance(value, str):
                try:
                    out[key] = float(value.strip())
                except ValueError:
                    out[key] = value.strip().lower()
            else:
                out[key] = value
        elif isinstance(value, str):
            norm_str = value.strip().lower()
            if key == "airbox_shape" and norm_str == "bbox":
                continue
            if key == "airbox_grading" and norm_str in {"auto", "default"}:
                continue
            out[key] = norm_str
        else:
            out[key] = value
    return out


def _coerce_canonical_value(key: str, value: Any) -> Any:
    if value is None:
        return None
    if isinstance(value, str):
        stripped = value.strip()
        if not stripped:
            return None
        try:
            numeric = float(stripped)
            return numeric
        except ValueError:
            return stripped
    if isinstance(value, bool):
        return value
    if isinstance(value, (int, float)):
        return float(value)
    if isinstance(value, list):
        return [_coerce_canonical_value(key, item) for item in value]
    if isinstance(value, Mapping):
        return {
            str(k): norm
            for k, v in sorted(value.items())
            if (norm := _coerce_canonical_value(str(k), v)) is not None
        }
    return value


def _canonical_per_geometry_map(
    entries: object,
    *,
    geometry_object_ids: Mapping[str, str],
    object_name_aliases: Mapping[str, str] | None = None,
) -> dict[str, dict[str, Any]]:
    """Index custom per-geometry mesh overrides by canonical owner object_id."""
    if not isinstance(entries, (list, tuple)):
        return {}
    alias_to_owner: dict[str, str] = {}
    for geom_name, owner_id in geometry_object_ids.items():
        g_str = str(geom_name).strip()
        o_str = str(owner_id).strip()
        if not o_str:
            continue
        alias_to_owner[o_str] = o_str
        if g_str:
            alias_to_owner[g_str] = o_str
            if g_str.endswith("_geom") and len(g_str) > 5:
                alias_to_owner[g_str[:-5]] = o_str
    for alias, owner_id in (object_name_aliases or {}).items():
        if isinstance(alias, str) and alias.strip() and isinstance(owner_id, str) and owner_id.strip():
            alias_to_owner[alias.strip()] = owner_id.strip()

    ignored_keys = {
        "geometry",
        "geometry_name",
        "object_id",
        "object_name",
        "mode",
        "build_requested",
        "resolved_size_from_curvature",
        "resolved_narrow_regions",
        "resolved_growth_rate",
    }
    key_aliases = {
        "maximum_element_size": "hmax",
        "minimum_element_size": "hmin",
        "optimize_iters": "optimize_iterations",
        "maximum_element_growth_rate": "growth_rate",
    }
    normalized: dict[str, dict[str, Any]] = {}
    for entry in entries:
        if not isinstance(entry, Mapping):
            continue
        mode = str(entry.get("mode") or "").strip().lower()
        if mode == "inherit":
            continue
        raw_owner = (
            entry.get("object_id")
            or entry.get("geometry")
            or entry.get("geometry_name")
            or entry.get("object_name")
        )
        owner_key = alias_to_owner.get(str(raw_owner or "").strip(), str(raw_owner or "").strip())
        if not owner_key:
            continue
        clean: dict[str, Any] = {}
        for raw_key, raw_val in entry.items():
            key = key_aliases.get(str(raw_key), str(raw_key))
            if key in ignored_keys:
                continue
            val = _coerce_canonical_value(key, raw_val)
            if val is None or val == [] or val == {}:
                continue
            if key == "size_factor" and val == 1.0:
                continue
            if key in ("size_from_curvature", "narrow_regions") and val == 0.0:
                continue
            clean[key] = val
        if clean.get("optimize") is None:
            clean.pop("optimize_iterations", None)
        if clean:
            normalized[owner_key] = clean
    return normalized


def _canonical_auto_mesh_options(
    workflow: Mapping[str, Any],
    *,
    geometries: list[Any],
    default_hmax: float,
    options_loader: Any,
) -> tuple[Any, list[Any]]:
    from dataclasses import replace as _dc_replace

    raw_opts = workflow.get("mesh_options")
    global_only_workflow = {
        "mesh_options": dict(raw_opts) if isinstance(raw_opts, Mapping) else {},
        "per_geometry": [],
    }
    resolved = options_loader(
        global_only_workflow,
        geometries=geometries,
        default_hmax=default_hmax,
        include_size_fields=False,
    )
    if resolved.optimize is None:
        resolved = _dc_replace(resolved, optimize_iters=1)
    raw_sf = raw_opts.get("size_fields") if isinstance(raw_opts, Mapping) else None
    clean_sf = (
        [_coerce_canonical_value("size_fields", item) for item in raw_sf if isinstance(item, Mapping)]
        if isinstance(raw_sf, list)
        else []
    )
    return (resolved, clean_sf)


def matches_solver_geometry_reuse(payload: Mapping[str, Any], recipes: list[dict]) -> bool:
    """Qualify a geometry-only publication against the actual solver recipes.

    Nontrivial object recipes, conformal regions, imported sources, and mixed
    topology go through their canonical geometry preparation.
    """
    from ._gmsh_swept import _disconnected_mixed_p1_pair
    from .asset_pipeline import (
        _mesh_options_from_runtime_metadata,
        _resolve_requested_partition_hmaxs,
        _shared_domain_size_field_default_hmax,
        _study_universe_airbox_options,
        _validate_domain_mesh_workflow,
    )

    try:
        if (payload.get("shared_domain_mesh_source") is not None
                or payload.get("automatic_scene") is not None or payload.get("object_regions")
                or payload.get("mesh_interfaces")):
            return False
        geometries, universe, hmax, order = _validated_payload(payload)
        build_shapes = _geometry_shapes(payload["geometries"], payload["geometry_object_ids"])
        build_regions = [
            _canonical_object_region_key(r)
            for r in _normalized_object_regions(payload.get("object_regions"))
        ]
        if order != 1 or not recipes or _disconnected_mixed_p1_pair(geometries) is not None:
            return False
        build_options = payload["mesh_options"]
        build_workflow = {
            "mesh_options": build_options,
            "per_geometry": build_options.get("per_geometry", ()),
        }
        if build_options.get("adaptive_enabled"):
            return False
        if isinstance(payload.get("automatic_mesh"), Mapping):
            if build_workflow.get("domain_mesh_mode") not in (None, "generated_shared_domain_mesh"):
                return False
            if build_workflow.get("operations") or build_workflow.get("domain_mesh_source"):
                return False
            raw_auto = payload.get("automatic_mesh")
            if not isinstance(raw_auto, Mapping):
                return False
            payload_auto = _canonical_automatic_mesh(raw_auto)
            build_universe = _canonical_study_universe(universe)
            ref_hmax = float(hmax) if hmax is not None else 1.0
            build_auto_opts = _canonical_auto_mesh_options(
                build_workflow,
                geometries=geometries,
                default_hmax=ref_hmax,
                options_loader=_mesh_options_from_runtime_metadata,
            )
            raw_aliases = build_options.get("object_name_aliases")
            aliases = (
                {str(k): str(v) for k, v in raw_aliases.items()}
                if isinstance(raw_aliases, Mapping)
                else None
            )
            build_per_geo = _canonical_per_geometry_map(
                build_workflow.get("per_geometry"),
                geometry_object_ids=payload["geometry_object_ids"],
                object_name_aliases=aliases,
            )
            for recipe in recipes:
                workflow = recipe.get("mesh_workflow")
                if not isinstance(workflow, Mapping):
                    return False
                if workflow.get("domain_mesh_mode") not in (None, "generated_shared_domain_mesh"):
                    return False
                if workflow.get("operations") or workflow.get("domain_mesh_source"):
                    return False
                if _validate_domain_mesh_workflow(workflow) is not None:
                    return False
                recipe_auto = workflow.get("automatic")
                if not isinstance(recipe_auto, Mapping):
                    return False
                if _canonical_automatic_mesh(recipe_auto) != payload_auto:
                    return False
                if recipe.get("order") != 1 or recipe.get("mesh") is not None:
                    return False
                if hmax is not None:
                    recipe_hmax = recipe.get("hmax")
                    if (
                        not isinstance(recipe_hmax, (int, float))
                        or isinstance(recipe_hmax, bool)
                        or abs(float(recipe_hmax) - float(hmax)) > 1.0e-12 * max(1.0, abs(float(hmax)))
                    ):
                        return False
                if _geometry_shapes(recipe["geometries"], recipe["geometry_object_ids"]) != build_shapes:
                    return False
                recipe_regions = [
                    _canonical_object_region_key(r)
                    for r in _normalized_object_regions(recipe.get("object_regions"))
                ]
                if recipe_regions != build_regions:
                    return False
                if _canonical_study_universe(recipe.get("study_universe")) != build_universe:
                    return False
                recipe_auto_opts = _canonical_auto_mesh_options(
                    workflow,
                    geometries=geometries,
                    default_hmax=ref_hmax,
                    options_loader=_mesh_options_from_runtime_metadata,
                )
                if recipe_auto_opts != build_auto_opts:
                    return False
                recipe_per_geo = _canonical_per_geometry_map(
                    workflow.get("per_geometry"),
                    geometry_object_ids=recipe["geometry_object_ids"],
                    object_name_aliases=aliases,
                )
                if recipe_per_geo != build_per_geo:
                    return False
            return True

        if hmax is None:
            return False
        if not _ordinary_shared_workflow(build_workflow):
            return False
        hints = FEM(order=order, maximum_element_size=hmax, geometry_order=payload.get("geometry_order"))
        build_airbox = _study_universe_airbox_options(geometries, universe)
        if build_airbox is None:
            return False

        def options(workflow):
            return (
                _mesh_options_from_runtime_metadata(
                    workflow, geometries=geometries, default_hmax=hmax,
                    include_size_fields=False,
                ),
                _mesh_options_from_runtime_metadata(
                    workflow, geometries=geometries,
                    default_hmax=_shared_domain_size_field_default_hmax(hints, build_airbox),
                    component_aware=True,
                ),
                _resolve_requested_partition_hmaxs(
                    geometries, hints, airbox=build_airbox,
                    mesh_workflow=workflow, per_object_recipes=None,
                ),
            )

        build_resolved = options(build_workflow)
        if build_resolved[0].mesh_strategy not in (None, "auto", "free_tetrahedral"):
            return False
        for recipe in recipes:
            if recipe.get("object_regions"):
                return False
            workflow = recipe["mesh_workflow"]
            if not isinstance(workflow, Mapping) or not _ordinary_shared_workflow(workflow):
                return False
            if _validate_domain_mesh_workflow(workflow) is not None:
                return False
            if recipe.get("geometry_order") != hints.geometry_order:
                return False
            if recipe["order"] != order or recipe["hmax"] != hmax or recipe["mesh"] is not None:
                return False
            if _geometry_shapes(recipe["geometries"], recipe["geometry_object_ids"]) != build_shapes:
                return False
            recipe_regions = [
                _canonical_object_region_key(r)
                for r in _normalized_object_regions(recipe.get("object_regions"))
            ]
            if recipe_regions != build_regions:
                return False
            if _study_universe_airbox_options(geometries, recipe["study_universe"]) != build_airbox:
                return False
            if options(workflow) != build_resolved:
                return False
        return True
    except (KeyError, TypeError, ValueError):
        return False


def main(argv: Sequence[str] | None = None) -> None:
    try:
        parser = argparse.ArgumentParser(add_help=False)
        parser.add_argument("--payload-json", dest="payload_json", default=None)
        args, _unknown = parser.parse_known_args(argv)
        if args.payload_json:
            payload = json.loads(Path(args.payload_json).read_text(encoding="utf-8"))
        else:
            payload = json.loads(sys.stdin.read())
        # C mesh libraries print banners to fd 1; keep stdout for the JSON.
        real_stdout_fd = os.dup(1)
        devnull_fd = os.open(os.devnull, os.O_WRONLY)
        os.dup2(devnull_fd, 1)
        os.close(devnull_fd)
        try:
            result = build_geometry_only_mesh(payload)
        finally:
            sys.stdout.flush()
            os.dup2(real_stdout_fd, 1)
            os.close(real_stdout_fd)
        json.dump(result, sys.stdout, separators=(",", ":"))
        sys.stdout.flush()
    except GeometryMeshBuildError as exc:
        print(json.dumps({"error": str(exc), "user_facing": True}), file=sys.stderr)
        sys.exit(2)
    except Exception as exc:  # noqa: BLE001 - reported to the API caller
        import traceback

        print(json.dumps({"error": str(exc), "traceback": traceback.format_exc()}), file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
