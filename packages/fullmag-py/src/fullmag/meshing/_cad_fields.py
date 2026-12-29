"""Scoped CAD sizing on the final OCC graph and its realized Tet4 mesh."""
from __future__ import annotations

from collections import defaultdict

import numpy as np

from ._cad_entities import _node_index, _selection, _triangles


def _material_volume_groups(row, names, targets, hmax):
    """Keep the same CAD source but grade each side to its own background."""
    groups = defaultdict(list)
    for tag in row["_material_volumes"]:
        name = row["_names"][0] if len(row["_names"]) == 1 else names.get(tag)
        if name not in row["_names"]:
            raise ValueError("missing CAD material volume owner")
        groups[targets.get(name, {}).get("hmax") or hmax].append(tag)
    return groups


def _plans(fields, rows, opts, object_ids, targets, hmax, airbox):
    """Reject conflicting envelopes before allocating any Gmsh fields.

    In one incident volume a geometric overlap cannot be ruled out from the
    descriptor alone. Conservatively check every active target in that volume.
    """
    plans, hits = [], []
    upper, lower = defaultdict(list), defaultdict(list)
    # Only a domain identifies the owner of its volume. The tag and owner
    # lists on a shared edge are independent and can have different lengths.
    names = {row["_tag"]: row["_names"][0] for row in rows if row["level"] == "domain"}
    for field in fields:
        owner = field["owner"]
        p = field["params"]
        target = p["Shape"]
        selected, excluded = _selection(rows, object_ids.get(owner, owner), target)
        groups = defaultdict(list)
        for row in selected:
            active = row["id"] not in excluded
            limits = {}
            volumes = []
            for side in ("material", "air"):
                if target["scope"] not in (side, "both"):
                    continue
                incident = row[f"_{side}_volumes"]
                if not incident:
                    if active and target["scope"] == side:
                        raise ValueError(f"selected CAD {row['level']} has no adjacent {side}")
                    continue
                if side == "air":
                    by_size = {airbox.maximum_element_size or hmax: incident}
                    base = airbox.minimum_element_size
                else:
                    by_size = _material_volume_groups(row, names, targets, hmax)
                    base = None
                for background, tags in by_size.items():
                    length = (0. if row["level"] == "domain" else
                              max(p["Transition"], max(0., background-p["SizeMin"]) / (target["growth"]-1)))
                    limits[side] = max(limits.get(side, 0.), length)
                    if len(by_size) > 1:
                        for tag in tags:
                            name = names[tag]
                            limits["material:" + object_ids.get(name, name)] = length
                    if not active:
                        continue
                    groups[tuple(tags), background, length].append(row["_tag"])
                    volumes.extend(tags)
                    for tag in tags:
                        upper[tag].extend((background, p["SizeMin"]))
                        lower[tag].extend((base or 0., opts.hmin or 0., target["hmin"]))
            if active and not volumes:
                raise ValueError("CAD selection has no incident volume in the requested scope")
            resolved = {key: row[key] for key in ("level", "object_ids", "seam", "intersection", "material", "angle_deg")}
            resolved.update(kind="cad", entity_id=row["id"], scope=target["scope"], thickness=target["thickness"],
                            growth=target["growth"], hmin=target["hmin"], effective_transition=max(limits.values(), default=0.),
                            transition_by_side=limits, geometry_fingerprint=row["_fingerprint"])
            report = dict(hit_id=row["id"], expected_hits=len(selected), excluded_hits=len(excluded),
                          resolved_target=resolved, status="applied" if active else "skipped",
                          reason=None if active else "excluded")
            hits.append((field, row, volumes, report))
        for (volumes, background, length), tags in groups.items():
            plans.append((target, p["SizeMin"], volumes, tags, background, length))

    for row in rows:
        for tag in row["_air_volumes"]:
            names[tag] = "__fullmag_airbox__"
    for field in (*opts.size_fields, *opts.lower_bound_fields):
        if field.get("kind") == "CadSelection" or field.get("_gmsh_status") == "skipped":
            continue
        p = field.get("params", {})
        # GeometryName on a LocalZone or a distance field identifies its
        # source, not a volume restriction. Match the Gmsh Restrict branch.
        owner = field.get("restriction")
        if field.get("kind", "").startswith("Component"):
            owner = p.get("GeometryName")
        for tag in upper:
            if owner and owner != names.get(tag):
                continue
            for key in ("SizeMin", "VIn", "hMin", "hmin", "MaximumElementSize"):
                if isinstance(p.get(key), (int, float)) and p[key] > 0:
                    upper[tag].append(p[key])
            if p.get("MinimumElementSize"):
                lower[tag].append(p["MinimumElementSize"])
    for tag in upper:
        if max(lower[tag]) > min(upper[tag]) * (1 + 1e-12):
            raise ValueError("CAD sizing conflict: minimum exceeds an upper target in an incident volume "
                             "where overlap cannot be excluded. Reduce the minimum or adjust the other target.")
    return plans, hits


def apply_cad_fields(model, fields, rows, opts, object_ids, targets, hmax, airbox, scale):
    plans, hits = _plans(fields, rows, opts, object_ids, targets, hmax, airbox)
    api = model.mesh.field
    upper, lower = [], []

    def constant(volumes, inside, outside):
        fid = api.add("Constant")
        api.setNumbers(fid, "VolumesList", list(volumes))
        api.setNumber(fid, "VIn", inside)
        api.setNumber(fid, "VOut", outside)
        return fid

    for target, size, volumes, tags, background, length in plans:
        level = target["level"]
        minimum = constant(volumes, target["hmin"] * scale, 0.)
        if level == "domain":
            lower.append(minimum)
            upper.append(constant(volumes, size * scale, 1.e22))
            continue
        distance = api.add("Distance")
        key = {"edge": "CurvesList", "vertex": "PointsList", "boundary": "SurfacesList"}[level]
        api.setNumbers(distance, key, sorted(set(tags)))
        width = target["thickness"] * scale
        if level != "vertex":
            dim = 1 if level == "edge" else 2
            span = max(model.occ.getMass(dim, tag) ** (1 / dim) for tag in tags)
            # Sample each source curve/surface independently of the preview.
            count = np.ceil(2 * span / min(size * scale, width))
            api.setNumber(distance, "Sampling", float(np.clip(count, 32, 512)))
        threshold = api.add("Threshold")
        eps = max(width * 1e-9, 1e-15)
        for key, value in (("InField", distance), ("SizeMin", size * scale),
                           ("SizeMax", max(background, size) * scale), ("DistMin", width),
                           ("DistMax", width + max(eps, length * scale)), ("StopAtDistMax", 1)):
            api.setNumber(threshold, key, value)
        restricted = api.add("Restrict")
        api.setNumber(restricted, "InField", threshold)
        api.setNumbers(restricted, "VolumesList", list(volumes))
        upper.append(restricted)
        # Restrict returns a very large outside value. The Max-composed lower
        # branch instead needs a neutral zero outside the core and its volume.
        clamp = api.add("MathEval")
        api.setString(clamp, "F", f"F{minimum}*Max(0,1-Max(0,F{distance}-{width:.17g})/{eps:.17g})")
        lower.append(clamp)
    return upper, lower, hits


def _all_material_sides_sampled(row, required, sampled, volume_ranges):
    """Treat fragments of the same assigned material and overrides as one side."""
    refs = row.get("_material_refs", {})

    def identity(tag):
        ref = refs.get(tag)
        if ref is not None and ref[0]:
            return ref
        # A geometry-only build may have no material assignments. Distinct
        # semantic cell markers then provide the conservative partition.
        return volume_ranges[tag][2] if tag in volume_ranges else None

    present = required.intersection(np.unique(sampled))
    return {identity(v) for v in required} <= {identity(v) for v in present}


def measure_cad_hits(model, hits, mesh, volume_ranges, scale):
    from scipy.spatial import cKDTree
    from ..mesh_diagnostics import _CHUNK, _summarize, _unmeasured, _within_surface

    if np.any(np.asarray(mesh.cell_types) != "tet4"):
        raise ValueError("CAD sizing measurements require a conformal Tet4 mesh")
    cells, nodes = mesh.elements, mesh.nodes
    centers = np.empty((len(cells), 3))
    volumes = np.full(len(cells), -1, dtype=np.int64)
    for tag, (start, count, _) in volume_ranges.items():
        volumes[start:start+count] = tag
    if np.any(volumes < 0):
        raise ValueError("missing CAD volume ownership in extracted mesh")
    for start in range(0, len(cells), _CHUNK):
        span = slice(start, start+_CHUNK)
        centers[span] = nodes[cells[span]].mean(axis=1)
    tree = cKDTree(centers)
    index = _node_index(model)

    def candidates(row, width):
        level, tag = row["level"], row["_tag"]
        if level == "domain":
            start, count, _ = volume_ranges[tag]
            return np.arange(start, start + count)
        if level == "vertex":
            return np.asarray(tree.query_ball_point(row["_points"][0], width), dtype=np.intp)
        if level == "boundary":
            xyz = _triangles(model, tag, scale, index)
            faces = np.arange(len(xyz)).reshape(-1, 3)
        else:
            tags, order, coords = index
            _, node_ids = model.mesh.getElementsByType(1, tag)
            if not len(node_ids):
                raise ValueError("selected CAD curve has no mesh segments")
            xyz = coords[order[np.searchsorted(tags, node_ids)]] / scale
            # Repeated endpoint gives a segment, handled by _near_triangles.
            faces = np.arange(len(xyz)).reshape(-1, 2)[:, [0, 1, 1]]
        origin = (xyz.min(axis=0) + xyz.max(axis=0)) / 2
        radius = np.linalg.norm(xyz-origin, axis=1).max() + width
        ids = np.asarray(tree.query_ball_point(origin, radius), dtype=np.intp)
        points = centers[ids]
        return ids[_within_surface(xyz, faces, points, cKDTree(points), width)]

    for field, row, allowed, hit in hits:
        if not allowed:
            measurement = _unmeasured("excluded")
        else:
            ids = candidates(row, hit["resolved_target"]["thickness"])
            ids = ids[np.isin(volumes[ids], allowed)]
            if len(ids):
                sampled = volumes[ids]
                air = int(np.isin(sampled, row["_air_volumes"]).sum())
                required_air = set(allowed).intersection(row["_air_volumes"])
                required_material = set(allowed).difference(required_air)
                reason = None
                if required_air and not air:
                    reason = "no_air_cell_centroids"
                elif required_material and air == len(ids):
                    reason = "no_material_cell_centroids"
                elif len(required_material) > 1 and not _all_material_sides_sampled(
                    row, required_material, sampled, volume_ranges,
                ):
                    reason = "missing_material_side_centroids"
                if reason:
                    measurement = _unmeasured(reason)
                    measurement.update(count=len(ids), magnetic_count=len(ids)-air, air_count=air)
                else:
                    measurement = dict(metric="tet4_longest_edge", status="measured", count=len(ids),
                                       magnetic_count=len(ids)-air, air_count=air,
                                       **_summarize(nodes, cells, ids, lengths=True))
            else:
                measurement = _unmeasured("no_cell_centroids")
        hit["measurement"] = dict(measurement, basis="cad_" + row["level"])
        field.setdefault("_cad_hits", []).append(hit)
        field["_gmsh_status"] = "applied"
