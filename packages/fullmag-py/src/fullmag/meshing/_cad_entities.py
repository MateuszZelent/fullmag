"""Resolve stable CAD selections against the actual, fragmented OCC model.

OCC tags exist only for the lifetime of this model. A persisted manual pick
is a geometric identity, never a Gmsh tag or a triangle in the preview.
"""
from __future__ import annotations

import argparse
from collections import defaultdict
from collections.abc import Mapping
from hashlib import sha256
import json
import math
import os
from pathlib import Path
import sys
from typing import Any

import numpy as np

_LEVELS = ("vertex", "edge", "boundary", "domain")
_MODES = {"all", "object", "manual", "sharp", "intersection", "material"}
_MAX_ENTITIES = 40_000
_MAX_POINTS = 2_000_000
_MIN_INTERSECTION_ANGLE_DEG = 1e-4


def requires_cad(workflow):
    if not isinstance(workflow, Mapping):
        return False
    for policy in workflow.get("per_geometry") or ():
        if not isinstance(policy, Mapping):
            continue
        for field in policy.get("size_fields") or ():
            if not isinstance(field, Mapping) or field.get("kind") != "LocalRule":
                continue
            rule = field.get("params")
            if isinstance(rule, Mapping) and rule.get("enabled", True):
                target = rule.get("target")
                if isinstance(target, Mapping) and target.get("kind") == "cad":
                    return True
    return False


def validate_cad_target(rule):
    from ._local_rules import _number

    target = rule["target"]
    keys = {"kind", "level", "mode", "include", "exclude", "angle_deg", "hmin", "thickness", "growth", "scope"}
    if set(target) != keys or rule.get("exclude", []) != [] or rule.get("overrides", {}) != {}:
        raise ValueError("CAD selectors require target.include and target.exclude and no per-hit overrides")
    level, mode = target["level"], target["mode"]
    if level not in _LEVELS or not isinstance(mode, str) or mode not in _MODES:
        raise ValueError("invalid CAD selection level or mode")
    if mode in ("sharp", "intersection") and level != "edge":
        raise ValueError("CAD sharp and intersection filters require edges")
    if target["scope"] not in ("material", "air", "both") or (level == "domain" and target["scope"] == "air"):
        raise ValueError("invalid CAD scope for the selected entity level")
    if _number(target["angle_deg"], "angle_deg", zero=True) > 180:
        raise ValueError("CAD angle_deg must be between 0 and 180 degrees")
    _number(target["thickness"], "thickness")
    if _number(target["growth"], "growth") <= 1 or _number(target["hmin"], "hmin") > rule["hmax"]:
        raise ValueError("CAD growth must exceed 1 and hmin must not exceed hmax")
    for key in ("include", "exclude"):
        values = target[key]
        if (not isinstance(values, list) or not all(isinstance(v, str) and v and v.strip() == v for v in values)
                or len(set(values)) != len(values)):
            raise ValueError(f"CAD {key} must contain distinct nonempty entity IDs")
        if any(v.startswith("reference:") for v in values):
            raise ValueError("Reference CAD entities are outside the FEM domain")
    if rule["enabled"] and mode == "manual" and not target["include"]:
        raise ValueError("manual CAD selection needs at least one entity")
    if set(target["include"]).intersection(target["exclude"]):
        raise ValueError("the same CAD entity cannot be both included and excluded")


def _selection(rows, owner, target):
    level, mode = target["level"], target["mode"]
    by_id = {r["id"]: r for r in rows if r["level"] == level}
    include, exclude = set(target["include"]), set(target["exclude"])
    missing = (include | exclude) - by_id.keys()
    if missing:
        raise ValueError(f"missing CAD {level} selection {sorted(missing)[:4]}, rebind the rule")

    def accepts(row):
        if row["seam"]:
            return False
        if mode == "object":
            return owner in row["object_ids"]
        if mode == "sharp":
            return row["angle_deg"] is not None and row["angle_deg"] + 1e-8 >= target["angle_deg"]
        if mode in ("intersection", "material"):
            return row[mode]
        return mode == "all"

    # Manual subtraction moves an ID out of include. Keep its explicit
    # exclusion in the build report even when no predicate selects it.
    requested = include | exclude | {key for key, row in by_id.items() if accepts(row)}
    if any(by_id[key]["ambiguous"] for key in requested):
        raise ValueError("ambiguous CAD selection, rebind the rule to unique entities")
    if not requested - exclude:
        raise ValueError(f"no CAD {level} matched {mode} after exclusions, rebind the rule")
    return [by_id[k] for k in sorted(requested)], exclude


def select_entities(rows, owner, target):
    requested, excluded = _selection(rows, owner, target)
    return [r for r in requested if r["id"] not in excluded]


def _edge_samples(model, tag, count):
    low, high = model.getParametrizationBounds(1, tag)
    parameters = np.linspace(float(low[0]), float(high[0]), count)
    return np.asarray(model.getValue(1, tag, parameters), dtype=float).reshape(-1, 3)


def _dihedral(model, surfaces, samples):
    if len(surfaces) < 2:
        return None
    # Stay away from end vertices where neighbouring faces need not be regular.
    points = samples[[len(samples)//4, len(samples)//2, 3*len(samples)//4]].reshape(-1)
    normals = []
    for surface in sorted(surfaces):
        uv = model.getParametrization(2, surface, points)
        n = np.asarray(model.getNormal(surface, uv), dtype=float).reshape(-1, 3)
        lengths = np.linalg.norm(n, axis=1)
        if n.shape != (3, 3) or not np.all(np.isfinite(lengths) & (lengths > 0)):
            raise ValueError("CAD face normal is undefined, rebind the edge selection")
        normals.append(n / lengths[:, None])
    return max(float(np.degrees(np.arccos(np.clip(np.sum(a*b, axis=1), -1., 1.))).max())
               for i, a in enumerate(normals) for b in normals[:i])


def _owner_local_points(body, points):
    """Undo outer placements while preserving transforms of Boolean operands."""
    from fullmag.model.geometry import Transform, Translate, rotation_matrix_from_quaternion

    while isinstance(body, (Transform, Translate)):
        if isinstance(body, Translate):
            points = points - body.offset
            body = body.geometry
        else:
            rotation = rotation_matrix_from_quaternion(body.rotation_quat)
            points = (points - body.translation - body.pivot) @ rotation / body.scale + body.pivot
            body = body.child
    return body, points


def _woodpile_crossing(body, samples):
    from ._woodpile import WoodpileSpec

    base, local = _owner_local_points(body, samples)
    spec = getattr(base, "spec", None)
    if not isinstance(spec, WoodpileSpec) or spec.layers < 2 or spec.contact_state != "overlap":
        return None
    # A crossing lies on BOTH rod skins. In particular end-cap joins and
    # longitudinal parameter seams never qualify by proximity to a centre.
    mid = local[len(local)//2]
    z = mid[2] / spec.axis_spacing + (spec.layers - 1) / 2
    # Only the two-layer case admits spacing below half-height. Its
    # intersection can extend beyond either axis plane.
    layer = 0 if spec.layers == 2 else math.floor(z)
    if not 0 <= layer < spec.layers - 1:
        return None
    ids, surfaces, portions = [], [], []
    for index in (layer, layer + 1):
        across = 0 if index % 2 else 1
        shift = spec.stagger if index % 4 >= 2 else 0.
        rod = round((mid[across] - shift) / spec.pitch + (spec.rods_per_layer - 1) / 2)
        if not 0 <= rod < spec.rods_per_layer:
            return None
        u = local[:, across] - (shift + (rod - (spec.rods_per_layer - 1) / 2) * spec.pitch)
        # A seam may split one closed crossing into half- or quarter-arcs.
        # Identify the portion in rod coordinates without relying on OCC order.
        mean = (u[:-1] + u[1:]).mean() / 2
        portions.append("0" if abs(mean) <= .05 * np.abs(u).max() else "+" if mean > 0 else "-")
        v = local[:, 2] - (index - (spec.layers - 1) / 2) * spec.axis_spacing
        # A horizontal section is a stadium. The central contact square
        # fits on the straight spans, but the full 3D curve may reach a cap.
        extension = np.maximum(0., np.abs(local[:, 1-across]) - spec.straight_half_length)
        rho = np.hypot(u, extension)
        residual = np.abs(np.hypot(rho / spec.radius, v / spec.half_height) - 1.)
        if np.max(residual) < .003:
            surfaces.append("outer")
        elif spec.shell_thickness and spec.inner_state == "overlap":
            # Inner faces use a normal offset, not an ellipse of smaller axes.
            from ._woodpile import normal_profile
            profile = np.array([normal_profile(spec, a, inner=True)
                                for a in np.linspace(-math.pi/2, math.pi/2, 513)])
            from scipy.spatial import cKDTree
            if cKDTree(profile).query(np.column_stack((rho, v)))[0].max() > .005 * max(spec.radius, spec.half_height):
                return None
            surfaces.append("inner")
        else:
            return None
        ids.append(f"L{index}:R{rod}")
    if np.linalg.norm(local[0] - local[-1]) <= 1e-12:
        portions = ["closed"]
    return "/".join(ids + surfaces + portions)


def _operands(body):
    from dataclasses import replace
    from fullmag.model.geometry import Difference, Intersection, Transform, Translate, Union, Xor

    if isinstance(body, (Transform, Translate)):
        key = "child" if isinstance(body, Transform) else "geometry"
        for leaf in _operands(getattr(body, key)):
            yield replace(body, **{key: leaf})
        return
    if isinstance(body, (Union, Intersection)):
        parts = (body.a, body.b)
    elif isinstance(body, Difference):
        parts = (body.base, body.tool)
    elif isinstance(body, Xor):
        parts = (body.left, body.right)
    else:
        yield body
        return
    for part in parts:
        yield from _operands(part)


def _straight_layer_crossings(operands, rows, scale):
    """Prove transverse intersections on rigid, solid, single-layer operands.

    Test the actual sampled OCC curves in each operand frame. If even one
    edge cannot be certified, defer the whole assembly to OCC projection.
    """
    from ._local_rules import _frame
    from ._woodpile import WoodpileSpec

    layers = []
    for part in operands:
        try:
            base, rotation, origin = _frame(part)
        except ValueError:
            return False
        spec = getattr(base, "spec", None)
        if not isinstance(spec, WoodpileSpec) or spec.layers != 1 or spec.shell_thickness:
            return False
        layers.append((spec, rotation, origin))

    for row in rows:
        normals = []
        for spec, rotation, origin in layers:
            local = (row["_points"] - origin) @ rotation
            middle = (spec.rods_per_layer - 1) / 2
            rod = round(local[len(local) // 2, 1] / spec.pitch + middle)
            if not 0 <= rod < spec.rods_per_layer or np.max(np.abs(local[:, 0])) > spec.straight_half_length:
                continue
            u = local[:, 1] - (rod - middle) * spec.pitch
            v = local[:, 2]
            residual = np.abs(np.hypot(u / spec.radius, v / spec.half_height) - 1.)
            # Radial projection gives an upper bound on the distance to the skin.
            if not residual.max() * max(spec.radius, spec.half_height) * scale <= 1.e-6:
                continue
            n = np.column_stack((np.zeros_like(u), u / spec.radius**2, v / spec.half_height**2))
            n = (n / np.linalg.norm(n, axis=1)[:, None]) @ rotation.T
            if any(np.linalg.norm(np.cross(n, other), axis=1).min() > 1.e-5 for other in normals):
                break
            normals.append(n)
        else:
            return False
    return True


def _mark_boolean_edges(gmsh, body, rows, scale):
    """Witness each intersection on independent operand skins in an isolated OCC model."""
    from ._gmsh_generators import _add_geometry_to_occ

    operands = list(_operands(body))
    if len(operands) < 2:
        return
    if _straight_layer_crossings(operands, rows, scale):
        for row in rows:
            row["intersection"] = True
        return
    model = gmsh.model
    original = model.getCurrent()
    model.add("cad_source_surfaces")
    try:
        volumes = [_add_geometry_to_occ(gmsh, part, scale=scale) for part in operands]
        model.occ.synchronize()
        surfaces = []
        for i, tags in enumerate(volumes):
            for _, tag in model.getBoundary(tags, combined=False, oriented=False):
                box = np.array(model.getBoundingBox(2, tag)).reshape(2, 3)
                surfaces.append((i, tag, box))
        # OCC's native linear tolerance for the micrometre-scaled model.
        tol = 1.e-6
        for row in rows:
            samples = row["_points"][[8, 16, 24]] * scale
            witnesses = []
            for i, tag, box in surfaces:
                if (samples < box[0]-tol).any() or (samples > box[1]+tol).any():
                    continue
                projection, _ = model.getClosestPoint(2, tag, samples.ravel())
                projected = np.asarray(projection).reshape(-1, 3)
                if projected.shape != samples.shape or np.linalg.norm(projected-samples, axis=1).max() > tol:
                    continue
                uv = model.getParametrization(2, tag, projected.ravel())
                if model.isInside(2, tag, uv, parametric=True) != len(samples):
                    continue
                normal = np.asarray(model.getNormal(tag, uv)).reshape(-1, 3)
                if any(j != i and np.linalg.norm(np.cross(normal, other), axis=1).min() > 1.e-5
                       for j, other in witnesses):
                    row["intersection"] = True
                    break
                witnesses.append((i, normal))
    finally:
        model.remove()
        model.setCurrent(original)


def _identity(level, owners, kind, witness):
    # Ordered samples distinguish the two arcs of a closed curve. Canonicalize
    # direction to keep OCC renumbering and reversed orientations immaterial.
    xyz = np.asarray(witness, dtype=float)
    if not np.all(np.isfinite(xyz)):
        raise ValueError("nonfinite CAD geometry")
    signature = np.rint(xyz * 1e14).astype(np.int64).tolist()
    if level == "edge":
        signature = min(signature, signature[::-1])
    raw = json.dumps([level, owners, kind, signature], separators=(",", ":"), ensure_ascii=False)
    return "cad-" + level + "-" + sha256(raw.encode()).hexdigest()[:32]


def _point_entity_id(level, owners, kind, witness, fingerprint, placements):
    """Match sampled curves and vertices in every incident owner's coordinates."""
    identities = []
    for owner in owners:
        body = placements.get(owner)
        if body is None:
            identities.append(fingerprint)
            continue
        _, local = _owner_local_points(body, witness)
        identities.append(_identity(level, owners, kind, local))
    # Keep the original key when all owner frames agree, including at rest.
    if len(set(identities)) == 1:
        return identities[0]
    return _identity(level, owners, identities, [])


def _volume_materials(volume_names, labels, materials, region_volumes, regions):
    """Distinguish assigned policies, independent of display names and rule order."""
    overrides = {}
    for region in regions:
        tags = region_volumes.get(region["region_id"], ())
        entries = region.get("material_overrides") or ()
        if not tags or not entries:
            continue
        signature = tuple(sorted(
            (entry["parameter"], json.dumps(entry["value"], sort_keys=True, allow_nan=False))
            for entry in entries
        ))
        for tag in tags:
            overrides[tag] = signature
    return {tag: (materials.get(labels[name]), overrides.get(tag, ())) for tag, name in volume_names.items()}


def collect_entities(gmsh, geometries, volumes, air, object_ids, materials, scale,
                     region_volumes, regions):
    """Traverse downward from material volumes only, retaining the incident volumes."""
    from fullmag.model.geometry import Transform, Translate, Woodpile

    model = gmsh.model
    labels = {name: object_ids.get(name, name) for name in volumes}
    if not all(labels.values()) or len(set(labels.values())) != len(labels):
        raise ValueError("ambiguous CAD object identity")
    by_name = {g.geometry_name: g for g in geometries}
    placements = {labels[name]: body for name, body in by_name.items()
                  if name in labels and isinstance(body, (Transform, Translate))}
    woodpiles = set()
    for name, body in by_name.items():
        while isinstance(body, (Transform, Translate)):
            body = body.child if isinstance(body, Transform) else body.geometry
        if isinstance(body, Woodpile):
            woodpiles.add(name)
    incident = [defaultdict(set) for _ in _LEVELS]
    parents = [defaultdict(set) for _ in _LEVELS]
    children = {}
    volume_names = {}
    for name, tags in volumes.items():
        for tag in tags:
            if tag in volume_names:
                raise ValueError("ambiguous CAD material ownership of an overlapping volume")
            volume_names[tag] = name
            incident[3][tag].add(tag)
    for tag in air:
        incident[3][tag].add(tag)
    for dim in (3, 2, 1):
        for tag, owners in incident[dim].items():
            parts = model.getBoundary([(dim, tag)], combined=False, oriented=False)
            children[dim, tag] = {abs(int(t)) for d, t in parts if d == dim-1}
            for child in children[dim, tag]:
                incident[dim-1][child].update(owners)
                parents[dim-1][child].add(tag)
    if sum(map(len, incident)) > _MAX_ENTITIES:
        raise ValueError(f"CAD entity catalog exceeds {_MAX_ENTITIES} entities, simplify the assembly")
    interfaces = set()
    volume_materials = _volume_materials(volume_names, labels, materials, region_volumes, regions)
    for surface, tags in incident[2].items():
        refs = {volume_materials[v] for v in tags if v in volume_names}
        if len(refs) > 1:
            interfaces.add(surface)
    rows = []
    signatures = defaultdict(list)
    for dim, level in enumerate(_LEVELS):
        for tag, tags in incident[dim].items():
            names = sorted({volume_names[v] for v in tags if v in volume_names})
            if not names:
                continue
            owners = sorted(labels[n] for n in names)
            surfaces = (children[3, tag] if dim == 3 else {tag} if dim == 2 else parents[1][tag] if dim == 1
                        else {s for edge in parents[0][tag] for s in parents[1][edge]})
            kind = model.getType(dim, tag)
            angle, seam, crossing, points = None, False, False, None
            crossing_id = None
            if dim == 0:
                points = np.asarray(model.getValue(0, tag, []), dtype=float).reshape(1, 3) / scale
                witness = points
            elif dim == 1:
                if float(model.occ.getMass(1, tag)) <= 1e-12:
                    continue
                points = _edge_samples(model, tag, 33) / scale
                angle = _dihedral(model, surfaces, points * scale)
                # A seam stays on one face. A tangential join between
                # distinct faces remains a geometric edge for sizing.
                seam = len(surfaces) < 2
                if angle is not None and angle > _MIN_INTERSECTION_ANGLE_DEG:
                    crossing = len(names) > 1 or len(surfaces) > 2
                    for name in names:
                        if name in woodpiles:
                            crossing_id = _woodpile_crossing(by_name[name], points)
                            crossing |= crossing_id is not None
                witness = points[::4]
            else:
                center = np.asarray(model.occ.getCenterOfMass(dim, tag)) / scale
                bounds = np.asarray(model.getBoundingBox(dim, tag)) / scale
                witness = np.vstack((bounds.reshape(2, 3), center))
            fingerprint = _identity(level, owners, kind, witness)
            key = fingerprint
            if crossing_id:
                key = _identity(level, owners, crossing_id, [])
            elif dim <= 1 and placements:
                key = _point_entity_id(level, owners, kind, witness, fingerprint, placements)
            row = dict(id=key, _fingerprint=fingerprint, object_ids=owners, level=level, angle_deg=angle,
                       intersection=bool(crossing), material=bool(interfaces & surfaces),
                       seam=bool(seam), ambiguous=False, _names=names, _tag=tag, _dim=dim,
                       _points=points, _material_volumes=sorted(tags & volume_names.keys()),
                       _air_volumes=sorted(tags - volume_names.keys()), _surfaces=sorted(surfaces))
            # Keep the same material identity used for the interface selector
            # until measurement. The catalog and report omit these private keys.
            if len(row["_material_volumes"]) > 1:
                row["_material_refs"] = {v: volume_materials[v] for v in row["_material_volumes"]}
            rows.append(row)
            signatures[key].append(row)
    for name, body in by_name.items():
        candidates = [r for r in rows if r["level"] == "edge" and name in r["_names"]
                      and not r["intersection"] and r["angle_deg"] is not None
                      and r["angle_deg"] > _MIN_INTERSECTION_ANGLE_DEG]
        if candidates:
            _mark_boolean_edges(gmsh, body, candidates, scale)
    for key, duplicates in signatures.items():
        if len(duplicates) > 1:
            for index, row in enumerate(duplicates):
                row.update(ambiguous=True, id=f"{key}-ambiguous-{index}")
    return sorted(rows, key=lambda row: row["id"])


def _triangles(model, surface, scale, node_index):
    tags, order, xyz = node_index
    _, nodes = model.mesh.getElementsByType(2, surface)
    nodes = np.asarray(nodes, dtype=tags.dtype)
    if not len(nodes):
        raise ValueError("CAD boundary preview lacks a triangular tessellation")
    return xyz[order[np.searchsorted(tags, nodes)]] / scale


def _node_index(model):
    tags, coords, _ = model.mesh.getNodes()
    order = np.argsort(tags)
    return np.asarray(tags)[order], order, np.asarray(coords, dtype=float).reshape(-1, 3)


def preview_catalog(gmsh, rows, request, scale):
    from ._local_rules import validate_rule

    owners = {oid for r in rows for oid in r["object_ids"]}
    for item in request.get("validate_rules", []):
        rule = item["params"]
        validate_rule(rule)
        if item["geometry"] not in owners or rule["target"]["kind"] != "cad":
            raise ValueError("CAD validation needs a known owner and a CAD target")
        if rule["enabled"]:
            selected = select_entities(rows, item["geometry"], rule["target"])
            if rule["target"]["scope"] == "air" and any(not r["_air_volumes"] for r in selected):
                raise ValueError("selected CAD entity has no adjacent air, choose material scope")
    result = {"version": 1, "entities": []}
    if request.get("validate_only"):
        return result

    # Display-only face triangulation. Edges were obtained from the CAD graph
    # before any 2D elements existed. No solver mesh or study state is created.
    gmsh.option.setNumber("Mesh.MeshSizeFromCurvature", 10)
    gmsh.option.setNumber("Mesh.MeshSizeExtendFromBoundary", 0)
    gmsh.option.setNumber("Mesh.ElementOrder", 1)
    gmsh.model.mesh.generate(2)
    index = _node_index(gmsh.model)
    faces = {}
    total = 0
    for row in rows:
        points = row["_points"]
        if points is None:
            pieces = []
            for face in row["_surfaces"]:
                if face not in faces:
                    faces[face] = _triangles(gmsh.model, face, scale, index)
                pieces.append(faces[face])
            points = np.concatenate(pieces)
        total += len(points)
        if total > _MAX_POINTS:
            raise ValueError("CAD preview exceeds the point budget, simplify the assembly")
        result["entities"].append({**{k: v for k, v in row.items() if not k.startswith("_")},
                                   "points": points.tolist()})
    return result


class _UnsupportedCadGeometry(ValueError):
    """The input has no exact OCC entities for the CAD catalog."""


def build_cad_catalog(payload: Mapping[str, Any], *, validate_only=False) -> dict[str, Any]:
    """Build the same CAD topology as the common FEM route, without a 3D mesh."""
    references = payload.get("reference_catalogs")
    if references and not validate_only:
        result = (_domain_catalog(payload, False) if payload.get("geometries")
                  else {"version": 1, "entities": []})
        rows = result["entities"]
        count = sum(len(r["points"]) for r in rows)
        omitted = set()
        for reference in references:
            try:
                reference_rows = _domain_catalog(reference, False)["entities"]
            except _UnsupportedCadGeometry:
                # A tessellated reference has no CAD edges to show.
                omitted.update(reference.get("geometry_object_ids", {}).values())
                continue
            for row in reference_rows:
                count += len(row["points"])
                if len(rows) >= _MAX_ENTITIES or count > _MAX_POINTS:
                    raise ValueError("CAD preview exceeds the catalog budget, simplify the assembly")
                rows.append(dict(row, id="reference:" + row["id"],
                                 unavailable_reason="Reference solid is not part of the FEM domain."))
        if omitted:
            result["omitted_reference_owners"] = sorted(omitted)
        return result
    return _domain_catalog(payload, validate_only)


def _domain_catalog(payload, validate_only):
    from .asset_pipeline import _study_universe_airbox_options
    from ._gmsh_occ import generate_shared_domain_mesh_via_occ, is_occ_compatible
    from ._gmsh_types import AirboxOptions
    from .remesh_cli import _geometry_from_ir

    geometries = [_geometry_from_ir(entry) for entry in payload.get("geometries", ())]
    if not geometries or not is_occ_compatible(geometries):
        raise _UnsupportedCadGeometry(
            "CAD selection requires OCC-compatible geometries, use a manual spatial zone for STL"
        )
    airbox = _study_universe_airbox_options(geometries, payload.get("declared_universe"))
    request = dict(validate_only=validate_only, validate_rules=payload.get("validate_rules", []))
    return generate_shared_domain_mesh_via_occ(
        geometries, hmax=1., airbox=airbox or AirboxOptions(), object_regions=payload.get("object_regions"),
        cad_object_ids=payload.get("geometry_object_ids") or {},
        cad_materials=payload.get("geometry_material_ids") or {}, catalog_request=request,
    )


def main(argv=None):
    parser = argparse.ArgumentParser()
    parser.add_argument("--payload-json")
    parser.add_argument("--validate-only", action="store_true")
    args = parser.parse_args(argv)
    try:
        payload = json.loads(Path(args.payload_json).read_text(encoding="utf-8") if args.payload_json else sys.stdin.read())
        original = os.dup(1)
        try:
            with open(os.devnull, "w") as sink:
                os.dup2(sink.fileno(), 1)
            catalog = build_cad_catalog(payload, validate_only=args.validate_only)
        finally:
            sys.stdout.flush()
            os.dup2(original, 1)
            os.close(original)
        json.dump(catalog, sys.stdout, separators=(",", ":"), allow_nan=False)
    except Exception as exc:
        print(json.dumps({"error": str(exc), "user_facing": True}), file=sys.stderr)
        raise SystemExit(2) from exc


if __name__ == "__main__":
    main()
