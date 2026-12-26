"""Local diagnostics for realized shared-domain meshes, in SI units.

Only cad_catalog invokes OCC. Diagnostics on realized meshes never start a solver.
"""
from __future__ import annotations

from collections import defaultdict
from collections.abc import Mapping, Sequence
import json
import math
from pathlib import Path
import re
from typing import Any

import numpy as np

from .meshing._section import line_probe, minimum_chord, section_mesh
from .meshing._suggestions import suggest_magnetization_angle, suggest_quality

__all__ = ["cad_catalog", "suggest_magnetization_angle", "suggest_quality", "section_mesh", "line_probe", "minimum_chord", "inspect_stl", "measure_hits", "weak_clusters", "compare_resolutions", "save_convergence"]


def cad_catalog(*geometries, geometry_object_ids=None, geometry_material_ids=None,
                declared_universe=None, object_regions=()) -> dict[str, Any]:
    """Return selectable OCC entities and display points in metres before meshing.

    Pass all bodies of the shared domain, mapping geometry names to persistent
    object IDs and those IDs to material names as in the study. Use entity IDs
    in the CAD target's include/exclude lists. Requires the Gmsh Python package.
    """
    from .meshing._cad_entities import build_cad_catalog

    return build_cad_catalog(dict(
        geometries=[g.to_ir() for g in geometries], geometry_object_ids=geometry_object_ids or {},
        geometry_material_ids=geometry_material_ids or {}, declared_universe=declared_universe,
        object_regions=list(object_regions),
    ))

_CHUNK = 32768
_SCHEMA = "fullmag.mesh-convergence.v1"
_Row = dict[str, Any]


def inspect_stl(geometry: Any, *, source_root: str | Path | None = None) -> _Row:
    """Inspect one imported STL in metres, without repairing geometry or invoking Gmsh.

    Use ImportedGeometry(units=..., scale=...) to declare the source coordinates.
    A closed outer surface alone does not establish a coating thickness.
    Open, intersecting and ambiguous shell boundaries raise ValueError.
    """
    from .model.geometry import ImportedGeometry
    from .meshing._stl_shells import stl_summary
    from .meshing.surface_assets import _load_stl_triangles, _resolve_surface_asset_path

    if not isinstance(geometry, ImportedGeometry) or Path(geometry.source).suffix.lower() != ".stl":
        raise ValueError("inspect_stl requires an ImportedGeometry with an STL source")
    path = _resolve_surface_asset_path(geometry.source, source_root=source_root)
    triangles = _load_stl_triangles(path) * geometry.scale
    return stl_summary(triangles, geometry.scale, owner=geometry.geometry_name)


def _cell_metrics(xyz: np.ndarray) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    """The same Tet4 convention as tests/fem_woodpile_validation/qualify.py."""
    volume = np.linalg.det(xyz[:, 1:] - xyz[:, :1]) / 6.
    total = np.zeros(len(xyz))
    longest = np.zeros(len(xyz))
    for i in range(1, 4):
        for j in range(i):
            squared = np.sum((xyz[:, i] - xyz[:, j]) ** 2, axis=1)
            total += squared
            np.maximum(longest, squared, out=longest)
    score = 12 * np.cbrt(3 * np.abs(volume)) ** 2 / np.maximum(total, np.finfo(float).tiny)
    return np.sqrt(longest), score, volume <= 0.


def _groups(nodes, cells, weak, weak_count: int) -> _Row:
    """Union only weak neighbors sharing all three face vertices."""
    if weak_count > len(weak):
        return dict(weak_count=weak_count, weak_groups=[], weak_groups_truncated=True)
    parent = list(range(weak_count))

    def find(i):
        while parent[i] != i:
            parent[i] = parent[parent[i]]
            i = parent[i]
        return i

    faces = {}
    for i, (cell_id, _, _) in enumerate(weak):
        vertices = sorted(cells[cell_id].tolist())
        for j in range(4):
            face = tuple(vertices[:j] + vertices[j + 1:])
            previous = faces.setdefault(face, i)
            if previous != i:
                parent[find(i)] = find(previous)
    groups = defaultdict(list)
    for i, entry in enumerate(weak):
        groups[find(i)].append(entry)
    summaries = []
    for group in groups.values():
        ids, scores, invalid = zip(*group)
        points = nodes[cells[list(ids)]].reshape(-1, 3)
        low, high = points.min(axis=0), points.max(axis=0)
        summaries.append(dict(
            count=len(ids), min_mean_ratio=min(scores), invalid_count=sum(invalid),
            center_m=((low + high) / 2).tolist(), size_m=(high - low).tolist(),
        ))
    summaries.sort(key=lambda g: (-g["invalid_count"], g["min_mean_ratio"], -g["count"]))
    return dict(weak_count=weak_count, weak_groups=summaries[:8], weak_groups_truncated=len(summaries) > 8)


def _summarize(nodes, cells, ids, *, threshold=.1, limit=4096, lengths=False):
    edges = np.empty(len(ids)) if lengths else None
    invalid_count, weak_count, minimum = 0, 0, 1.
    weak = []
    for start in range(0, len(ids), _CHUNK):
        batch = ids[start:start + _CHUNK]
        longest, scores, invalid = _cell_metrics(nodes[cells[batch]])
        if lengths:
            edges[start:start + len(batch)] = longest
        minimum = min(minimum, float(scores.min()))
        invalid_count += int(invalid.sum())
        poor = np.flatnonzero((scores < threshold) | invalid)
        weak_count += len(poor)
        if weak_count <= limit:
            weak.extend((int(batch[j]), float(scores[j]), int(invalid[j])) for j in poor)
    result = _groups(nodes, cells, weak, weak_count)
    result.update(invalid_count=invalid_count, min_mean_ratio=minimum if len(ids) else None)
    if lengths and len(ids):
        result["max_m"] = float(edges.max())
        median, p95 = np.percentile(edges, [50, 95], overwrite_input=True)
        result.update(median_m=float(median), p95_m=float(p95))
    return result


def weak_clusters(mesh: Any, *, threshold: float = .1, max_weak_cells: int = 4096) -> _Row:
    """Group face-connected weak Tet4 cells across a mesh, returning bounded SI summaries."""
    if not 0 <= threshold <= 1 or type(max_weak_cells) is not int or max_weak_cells < 1:
        raise ValueError("Require threshold in [0,1] and a positive weak cell budget")
    if np.any(np.asarray(mesh.cell_types) != "tet4"):
        raise ValueError("Weak cluster analysis requires Tet4 cells")
    cells = mesh.elements
    return _summarize(mesh.nodes, cells, range(len(cells)), threshold=threshold, limit=max_weak_cells)


def _surface_keys(cells, domains, owner_markers):
    """Find exterior faces of one owner, discarding interior subregion interfaces."""
    selected = np.sort(cells[np.isin(domains, owner_markers)], axis=1)
    faces = np.empty((len(selected), 4, 3), dtype=cells.dtype)
    for i, triplet in enumerate(((0, 1, 2), (0, 1, 3), (0, 2, 3), (1, 2, 3))):
        faces[:, i] = selected[:, triplet]
    # Compare complete sorted triples; no packed-integer overflow or hash collisions.
    keys = faces.view(np.dtype((np.void, cells.dtype.itemsize * 3))).ravel()
    keys.sort()
    interior = keys[1:] == keys[:-1]
    single = np.ones(len(keys), dtype=bool)
    single[1:] &= ~interior
    single[:-1] &= ~interior
    return keys[single]


def _near_triangles(points, triangles, thickness):
    """Exact point-to-triangle distance via plane projection and all three segments."""
    def dot(u, v):
        return np.einsum("ij,ij->i", u, v)

    a, b, c = triangles.transpose(1, 0, 2)
    normal = np.cross(b - a, c - a)
    norm2 = dot(normal, normal)
    inside = (norm2 > 0) & (dot(points - a, normal) ** 2 <= thickness ** 2 * norm2)
    near = np.zeros(len(points), dtype=bool)
    for start, end in ((a, b), (b, c), (c, a)):
        edge, delta = end - start, points - start
        inside &= dot(np.cross(edge, delta), normal) >= 0
        projection = dot(edge, delta) / np.maximum(dot(edge, edge), np.finfo(float).tiny)
        remainder = delta - np.clip(projection, 0., 1.)[:, None] * edge
        near |= dot(remainder, remainder) <= thickness ** 2
    return near | inside


def _within_surface(nodes, faces, points, tree, thickness):
    """Use a conservative bounding sphere, then test candidates in bounded batches."""
    near = np.zeros(len(points), dtype=bool)
    start, batch = 0, 1024
    while start < len(faces):
        triangles = nodes[faces[start:start + batch]]
        mid = triangles.mean(axis=1)
        radius = np.linalg.norm(triangles - mid[:, None], axis=2).max(axis=1) + thickness
        counts = tree.query_ball_point(mid, radius, return_length=True)
        if counts.sum() > _CHUNK and len(triangles) > 1:
            batch = max(1, len(triangles) // 2)
            continue
        start += len(triangles)
        if not counts.sum():
            continue
        neighbors = tree.query_ball_point(mid, radius)
        samples = np.concatenate(neighbors).astype(np.intp, copy=False)
        owners = np.repeat(np.arange(len(triangles)), counts)
        for offset in range(0, len(samples), _CHUNK):
            span = slice(offset, offset + _CHUNK)
            keep = ~near[samples[span]]
            ids = samples[span][keep]
            if len(ids):
                match = _near_triangles(points[ids], triangles[owners[span][keep]], thickness)
                near[ids[match]] = True
        if counts.sum() < _CHUNK // 4:
            batch = min(1024, 2 * batch)
    return near


def _component_count(simplexes, nodes=None, anchor=None):
    """Connectivity across a complete face, or an edge entering an open anchor ball."""
    from scipy.sparse import coo_matrix
    from scipy.sparse.csgraph import connected_components

    n, width = simplexes.shape
    if n < 2:
        return n
    boundary = np.empty((n, width, width - 1), dtype=simplexes.dtype)
    for i in range(width):
        boundary[:, i] = np.delete(simplexes, i, axis=1)
    boundary = boundary.reshape(-1, width - 1)
    boundary.sort(axis=1)
    keys = boundary.view(np.dtype((np.void, simplexes.dtype.itemsize * (width - 1)))).ravel()
    order = np.argsort(keys)
    shared = keys[order[1:]] == keys[order[:-1]]
    left, right = order[:-1][shared], order[1:][shared]
    if anchor is not None:
        center = np.asarray(anchor["center"])
        a, b = nodes[boundary[left]].transpose(1, 0, 2)
        edge = b - a
        length2 = np.einsum("ij,ij->i", edge, edge)
        t = np.einsum("ij,ij->i", edge, center - a) / np.maximum(length2, np.finfo(float).tiny)
        inside = np.linalg.norm(a + np.clip(t, 0., 1.)[:, None] * edge - center, axis=1) < anchor["radius"]
        left, right = left[inside], right[inside]
    graph = coo_matrix((np.ones(len(left), dtype=np.int8), (left // width, right // width)), shape=(n, n))
    return int(connected_components(graph, directed=False, return_labels=False))


def _interface_components(nodes, faces, shape):
    if "center" not in shape:
        return _component_count(faces)
    # Spheres and triangles are convex. Each retained triangle contributes
    # one connected patch. A tangency alone cannot bind a contact patch.
    center, radius = np.asarray(shape["center"]), np.nextafter(shape["radius"], 0.)
    keep = np.empty(len(faces), dtype=bool)
    for start in range(0, len(faces), _CHUNK):
        batch = nodes[faces[start:start + _CHUNK]]
        keep[start:start + _CHUNK] = _near_triangles(np.broadcast_to(center, (len(batch), 3)), batch, radius)
    return _component_count(faces[keep], nodes, shape)


def _surface_selection(row, ids, centers, nodes, cells, domains, markers, surfaces):
    from scipy.spatial import cKDTree

    shape = row["resolved_target"]
    owners = [shape.get("first", row["owner"])]
    if shape["kind"] == "pair":
        owners.append(shape.get("other"))
    for name in owners:
        if not markers.get(name):
            return None, "unresolved_surface"
        if name not in surfaces:
            surfaces[name] = _surface_keys(cells, domains, markers[name])
        if not len(surfaces[name]):
            return None, "unresolved_surface"
    boundaries = [surfaces[name] for name in owners]
    basis = "mesh_wall"
    if len(boundaries) == 2:
        shared = np.intersect1d(*boundaries, assume_unique=True)
        if len(shared):
            boundaries = [shared]
            basis = "shared_mesh_surface"
            row["pair_components"] = _interface_components(nodes, shared.view(cells.dtype).reshape(-1, 3), shape)
            row["pair_component_basis"] = "shared_triangles"
        elif shape.get("shared_only"):
            return None, "no_shared_surface"
        elif "thickness" in shape or "center" in shape:
            basis = "mesh_surface_gap"
        else:
            return None, "no_shared_surface"
    thickness = shape.get("thickness", row["params"].get("SizeMin"))
    for keys in boundaries:
        if not len(ids):
            break
        points = centers[ids]
        faces = keys.view(cells.dtype).reshape(-1, 3)
        keep = _within_surface(nodes, faces, points, cKDTree(points), thickness)
        ids = ids[keep]
    if basis == "mesh_surface_gap" and "center" in shape:
        row["pair_components"] = _component_count(cells[ids])
        row["pair_component_basis"] = "gap_tet4_centroids"
    if shape["kind"] == "pair" and "center" in shape and row["pair_components"] != 1:
        return None, "ambiguous_pair_anchor" if row["pair_components"] else "lost_pair_anchor"
    return ids, basis


def _probe(shape, h):
    """Return a conservative bounding ball and the exact local centroid predicate."""
    kind = shape["kind"]
    if kind in {"object", "wall"} or (kind == "pair" and "center" not in shape):
        return None, None, None
    if "center" not in shape:
        return None
    center = np.asarray(shape["center"], dtype=float)
    radius = shape.get("radius", h)
    if kind == "pair":
        return center, radius, lambda d: np.linalg.norm(d, axis=1) < radius
    if kind in {"ball", "point"}:
        return center, radius, lambda d: np.linalg.norm(d, axis=1) <= radius
    if kind == "box":
        half = np.asarray(shape["size"]) / 2.
        rotation = np.asarray(shape.get("rotation", np.eye(3)))
        return center, np.linalg.norm(half), lambda d: np.all(np.abs(d @ rotation) <= half, axis=1)
    if kind == "rim":
        def in_rim(d):
            local = d @ np.asarray(shape["rotation"])
            lateral = np.max(np.abs(local[:, :2]), axis=1)
            return np.hypot(lateral - radius, local[:, 2]) <= shape["thickness"]
        return center, math.sqrt(2.) * radius + math.sqrt(3.) * shape["thickness"], in_rim
    if kind in {"surface", "cylinder", "edge"}:
        if kind == "edge":
            segment = np.asarray(shape["end"]) - center
            center = center + segment / 2.
            half = np.linalg.norm(segment) / 2.
            axis = segment / (2 * half)
        else:
            axis = np.asarray(shape["axis"])
            half = shape.get("height", shape.get("thickness", h)) / 2.
        def in_cylinder(d):
            along = d @ axis
            radial = np.linalg.norm(d - np.clip(along, -half, half)[:, None] * axis, axis=1)
            return (radial <= radius) & ((np.abs(along) <= half) | (kind == "edge"))
        bound = radius + half if kind == "edge" else math.hypot(radius, half)
        return center, bound, in_cylinder
    return None


def _unmeasured(reason: str) -> _Row:
    return dict(
        metric="tet4_longest_edge", status="excluded" if reason == "excluded" else "unmeasured",
        reason=reason, count=0, magnetic_count=0, air_count=0, median_m=None, p95_m=None,
        max_m=None, min_mean_ratio=None, invalid_count=0, weak_count=0, weak_groups=[],
        weak_groups_truncated=False,
    )


def measure_hits(
    mesh: Any,
    rows: Sequence[Mapping[str, Any]],
    *,
    geometry_object_ids: Mapping[str, str] | None = None,
    region_markers: Sequence[Mapping[str, Any]] = (),
    object_region_markers: Sequence[Mapping[str, Any]] = (),
    object_regions: Sequence[Mapping[str, Any]] = (),
) -> list[_Row]:
    """Annotate realized local rules with a Tet4 centroid census and per-rule coverage.

    Uses one spatial index for repeated probes. No topology or cell index lists
    are copied into the report. Untargeted fields are returned unchanged.
    """
    result = [dict(row) for row in rows]
    rules = defaultdict(list)
    probes = []
    markers = defaultdict(list)
    for entry in region_markers:
        markers[entry["geometry_name"]].append(entry["marker"])
    by_region = {r["region_id"]: r.get("owner_geometry_name") or r.get("owner_object")
                 for r in object_regions if r.get("region_id")}
    for entry in object_region_markers:
        owner = by_region.get(entry["geometry_name"])
        if owner:
            markers[owner].append(entry["marker"])
    markers["__fullmag_airbox__"] = [0]
    for row in result:
        if not row.get("rule_id"):
            continue
        owner = row.get("owner")
        row["owner_object_id"] = (geometry_object_ids or {}).get(owner, owner)
        if not row.get("hit_id"):
            continue
        rules[row["owner_object_id"], row["rule_id"]].append(row)
        shape = row.get("resolved_target") or {}
        if shape.get("kind") == "cad" and row.get("measurement"):
            # Measured while the mesher still had exact entity/volume bindings.
            continue
        if row.get("status") != "applied":
            row["measurement"] = _unmeasured(row.get("reason") or "field_not_applied")
            continue
        params = row.get("params", {})
        probe = _probe(shape, params.get("SizeMin", params.get("VIn"))) if shape.get("kind") else None
        if probe is None:
            row["measurement"] = _unmeasured("requires_surface_distance")
        elif row.get("restriction") and not markers.get(row["restriction"]):
            row["measurement"] = _unmeasured("unresolved_volume")
        else:
            probes.append((row, probe))

    if probes and np.any(np.asarray(mesh.cell_types) != "tet4"):
        for row, _ in probes:
            row["measurement"] = _unmeasured("requires_tet4")
        probes.clear()
    if probes:
        from scipy.spatial import cKDTree

        nodes, cells, domains = mesh.nodes, mesh.elements, mesh.element_markers
        centers = np.empty((len(cells), 3))
        for start in range(0, len(cells), _CHUNK):
            span = slice(start, start + _CHUNK)
            centers[span] = nodes[cells[span]].mean(axis=1)
        tree = cKDTree(centers) if len(probes) >= 8 else None
        surfaces = {}
        for row, (center, bound, predicate) in probes:
            if tree is not None and predicate is not None:
                ids = np.asarray(tree.query_ball_point(center, np.nextafter(bound, np.inf)), dtype=np.intp)
            else:
                ids = np.arange(len(cells))
            if predicate is not None:
                ids = ids[predicate(centers[ids] - center)]
            if row.get("restriction"):
                ids = ids[np.isin(domains[ids], markers[row["restriction"]])]
            basis = "centroid"
            if row["resolved_target"]["kind"] in {"wall", "pair"}:
                ids, basis = _surface_selection(
                    row, ids, centers, nodes, cells, domains, markers, surfaces,
                )
                if ids is None:
                    row["measurement"] = _unmeasured(basis)
                    continue
            if not len(ids):
                row["measurement"] = _unmeasured("no_cell_centroids")
                continue
            air = int(np.count_nonzero(domains[ids] == 0))
            row["measurement"] = dict(
                metric="tet4_longest_edge", status="measured", count=len(ids),
                basis=basis,
                magnetic_count=len(ids) - air, air_count=air,
                **_summarize(nodes, cells, ids, lengths=True),
            )

    for hits in rules.values():
        distinct = {row["hit_id"] for row in hits}
        expected = max(len(distinct), max(row.get("expected_hits", 0) for row in hits))
        excluded = sum(row["measurement"]["status"] == "excluded" for row in hits)
        applied = sum(row["status"] == "applied" for row in hits)
        measured = sum(row["measurement"]["status"] == "measured" for row in hits)
        missing = max(0, expected - excluded - measured)
        complete = (expected == len(distinct) == len(hits) and not missing
                    and all(row.get("excluded_hits", excluded) == excluded for row in hits))
        for row in hits:
            row["coverage"] = dict(expected=expected, found=len(distinct), excluded=excluded,
                                   applied=applied, measured=measured, unmeasured=missing, complete=complete)
    return result


def _hit_map(level: Mapping[str, Any]) -> dict[tuple[str, str, str], Mapping[str, Any]]:
    result = {}
    for row in level["size_fields_realized"]:
        if not row.get("rule_id") or not row.get("hit_id"):
            continue
        key = (row["owner_object_id"], row["rule_id"], row["hit_id"])
        if key in result:
            raise ValueError(f"Ambiguous hit in mesh generation: {key}")
        result[key] = row
    return result


def _measurement_target(row):
    target = row.get("resolved_target")
    if not isinstance(target, Mapping) or target.get("kind") != "cad":
        return target
    # The sampled core is unchanged when only the size ramp or its floor
    # changes. Retain the geometry witness, scope and physical probe width.
    tuning = {"hmin", "growth", "effective_transition", "transition_by_side"}
    return {key: value for key, value in target.items() if key not in tuning}


def _comparison(a, b, tolerances):
    before, after = _hit_map(a), _hit_map(b)
    hits = []
    for key in sorted(before.keys() | after.keys()):
        old, new = before.get(key, {}), after.get(key, {})
        x, y = old.get("measurement", {}), new.get("measurement", {})
        compatible = (
            x.get("status") == y.get("status") == "measured"
            and x.get("metric") == y.get("metric") == "tet4_longest_edge"
            and _measurement_target(old) == _measurement_target(new)
            and old.get("pair_components") == new.get("pair_components")
            and old.get("pair_component_basis") == new.get("pair_component_basis")
            and x.get("basis") == y.get("basis")
        )
        hits.append(dict(
            owner_object_id=key[0], rule_id=key[1], hit_id=key[2],
            status="compared" if compatible else "not_comparable",
            median_ratio=y["median_m"] / x["median_m"] if compatible and x["median_m"] else None,
            p95_ratio=y["p95_m"] / x["p95_m"] if compatible and x["p95_m"] else None,
        ))
    observations = {}
    for name, tol in tolerances.items():
        old = a.get("observables", {}).get(name)
        new = b.get("observables", {}).get(name)
        if old is None or new is None:
            observations[name] = dict(status="missing", within_tolerance=None)
            continue
        if not all(type(v) in (float, int) and math.isfinite(v) for v in (old, new)):
            raise ValueError(f"Invalid observable {name}")
        delta = abs(new - old)
        observations[name] = dict(
            status="compared", absolute_change=delta,
            within_tolerance=delta <= tol["atol"] + tol["rtol"] * abs(new),
        )
    return dict(before=a["generation_id"], after=b["generation_id"], hits=hits, observables=observations)


def compare_resolutions(
    levels: Sequence[Mapping[str, Any]],
    *,
    tolerances: Mapping[str, Mapping[str, Any]] | None = None,
) -> _Row:
    """Compare successive coarse-to-fine snapshots on the same geometry.

    Each level supplies geometry_sha256, generation_id, input_sha256 and
    size_fields_realized. Optional observable values and absolute tolerances
    use the named SI unit. A missing observable never counts as a pass.
    """
    if len(levels) < 2:
        raise ValueError("Provide at least two mesh resolutions")
    geometry = levels[0].get("geometry_sha256")
    if not re.fullmatch("[0-9a-f]{64}", geometry or "") or any(
        item.get("geometry_sha256") != geometry for item in levels
    ):
        raise ValueError("Mesh comparisons require the same geometry SHA-256")
    seen = set()
    snapshots = []
    for level in levels:
        generation = level.get("generation_id")
        if not isinstance(generation, str) or not generation.strip() or generation in seen:
            raise ValueError("Each generation must have a distinct nonempty ID")
        seen.add(generation)
        if not re.fullmatch("[0-9a-f]{64}", level.get("input_sha256", "")):
            raise ValueError("Each mesh requires its input SHA-256")
        fields = level.get("size_fields_realized")
        if not isinstance(fields, list):
            raise ValueError("Missing size_fields_realized for mesh generation")
        snapshots.append(dict(
            generation_id=generation, input_sha256=level["input_sha256"],
            size_fields_realized=[row for row in fields if row.get("rule_id")],
            observables=dict(level.get("observables", {})),
        ))
    limits = dict(tolerances or {})
    for name, tol in limits.items():
        if not isinstance(tol.get("unit"), str) or not tol["unit"].strip() or not all(
            type(tol.get(key)) in (int, float) and math.isfinite(tol[key]) and tol[key] >= 0.
            for key in ("atol", "rtol")
        ):
            raise ValueError(f"Set nonnegative atol, rtol and a unit for {name}")
    return dict(schema=_SCHEMA, geometry_sha256=geometry, levels=snapshots, tolerances=limits,
                comparisons=[_comparison(a, b, limits) for a, b in zip(snapshots, snapshots[1:])])


def save_convergence(report: Mapping[str, Any], path: str | Path) -> None:
    """Write a new UTF-8 comparison report, preserving earlier evidence."""
    if report.get("schema") != _SCHEMA:
        raise ValueError("Unknown mesh convergence schema")
    text = json.dumps(report, allow_nan=False, ensure_ascii=False, indent=2)
    with Path(path).open("x", encoding="utf-8") as stream:
        stream.write(text + "\n")
