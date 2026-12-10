"""Estimate wall and void chords using only validated STL triangles in SI units."""
import argparse
from collections import Counter
import json
from pathlib import Path

import numpy as np

from surface import read_stl, surface_data, verify
from fullmag.meshing._mesh_features import (
    _AABBTree, _Surface, _curvature_limited_size, _probe_epsilon,
    _ray_triangle_hits, _sample_surface_ids, _surface_curvature_radii,
)


def sample_ids(tri, normals, labels, weights, budget):
    # Reserve a probe per normal bin for each component, distribute the rest by area.
    areas = np.bincount(labels, weights=weights)
    reserve = np.minimum(6, np.bincount(labels))
    if reserve.sum() > budget:
        raise ValueError("Increase the probe budget to cover all shells.")
    shares = (budget - reserve.sum()) * areas / areas.sum()
    allocation = reserve + np.floor(shares).astype(int)
    order = np.argsort(np.floor(shares)-shares, kind="stable")
    allocation[order[:budget-allocation.sum()]] += 1
    selected = []
    for part, count in enumerate(allocation):
        ids = np.flatnonzero(labels == part)
        bounds = tri[ids].min(axis=(0, 1)), tri[ids].max(axis=(0, 1))
        selected.extend(_sample_surface_ids(ids, tri, normals, int(count), bounds))
    return np.asarray(sorted(selected))


def analyze(tri, topology, budget):
    points, faces, _, count, labels = surface_data(tri)
    if count != len(topology["components"]):
        raise ValueError("Topology does not match face connectivity.")
    normal = np.cross(tri[:, 1]-tri[:, 0], tri[:, 2]-tri[:, 0])
    weights = np.linalg.norm(normal, axis=1)
    sense = np.array([np.sign(comp["signed_volume_m3"])*(-1)**comp["depth"]
                      for comp in topology["components"]])
    normal *= (sense[labels]/weights)[:, None]
    span = float(np.ptp(points, axis=0).max())
    reach = float(np.linalg.norm(np.ptp(points, axis=0))) * 1.01
    diam = np.linalg.norm(tri-np.roll(tri, 1, axis=1), axis=2).max(axis=1)
    surfaces = [_Surface(tuple(f), 1, xyz, n) for f, xyz, n in zip(faces, tri, normal, strict=True)]
    radii = _surface_curvature_radii(surfaces, span)
    tree = _AABBTree(tri.min(axis=1), tri.max(axis=1))
    sampled = sample_ids(tri, normal, labels, weights, budget)
    checks = np.array([[1., .389, .773], [-.643, 1., .251], [.419, -.587, 1.]])
    checks /= np.linalg.norm(checks, axis=1)[:, None]

    def intersections(origin, direction, distance):
        ids = tree.query_ray(origin, direction, distance)
        return _ray_triangle_hits(origin, direction, distance, ids, tri)

    def same_medium(point, material, eps):
        for ray in checks:
            _, d = intersections(point, ray, reach)
            if len(d) and (d[0] <= eps or np.any(np.diff(d) < 4*eps)):
                return False
            if bool(len(d) % 2) != material:
                return False
        return True

    def probe(i, material):
        start = tri[i].mean(axis=0)
        direction = -normal[i] if material else normal[i]
        eps = _probe_epsilon(start, tri[i], span)
        ids, d = intersections(start+eps*direction, direction, reach)
        if not len(ids):
            return "missing_exit" if material else "open_ray"
        j = int(ids[0])
        width = float(d[0]+eps)
        if width <= 8*eps or j == i or (len(ids) > 1 and d[1]-d[0] <= 4*eps):
            return "ambiguous_hit"
        if np.dot(normal[i], normal[j]) >= -0.15:
            return "grazing_or_fold"
        end = start+width*direction
        reverse, distances = intersections(end-eps*direction, -direction, width+4*eps)
        if not len(reverse) or reverse[0] != i or abs(distances[0]+eps-width) > 4*eps:
            return "non_reciprocal"
        if not same_medium(0.5*(start+end), material, eps):
            return "uncertain_medium"
        base = width/(3 if material else 4)
        radius = float(min(radii[i], radii[j]))
        target = _curvature_limited_size(base, radius, span) if material else base
        facet = float(max(diam[i], diam[j]))
        return dict(medium="wall" if material else "channel", start_m=start.tolist(),
                    end_m=end.tolist(), source=int(i), destination=j, width_m=width,
                    parts=[int(labels[i]), int(labels[j])], facet_m=facet, base_m=base,
                    radius_m=radius if np.isfinite(radius) else None, target_m=target,
                    resolution="review" if width <= facet else "candidate")

    records = []
    reasons = Counter()
    for i in sampled:
        for material in (True, False):
            result = probe(i, material)
            if isinstance(result, str):
                reasons[("wall/" if material else "channel/")+result] += 1
            else:
                records.append(result)
    assert len(records)+sum(reasons.values()) == 2*len(sampled)
    return dict(sha256=topology["sha256"], unit_m=topology["unit_m"], budget_per_medium=budget,
                probes_per_component=np.bincount(labels[sampled]).tolist(),
                rejections=dict(reasons), chords=records)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("files", nargs="+", type=Path)
    parser.add_argument("--unit-m", required=True, type=float, help="Metres per coordinate unit.")
    parser.add_argument("--budget", default=384, type=int)
    parser.add_argument("--reuse-verified", action="store_true",
                        help="Use only a trusted local topology report previously made by surface.py.")
    args = parser.parse_args()
    for path in args.files:
        tri, digest = read_stl(path, args.unit_m)
        report_path = path.with_suffix(".topology.json")
        if args.reuse_verified:
            topology = json.loads(report_path.read_text())
            if (topology["sha256"] != digest or topology["unit_m"] != args.unit_m
                    or topology["status"] != "closed_shells_verified"):
                raise ValueError("Stale or incompatible topology report.")
        else:
            topology = verify(tri, digest)
            topology["unit_m"] = args.unit_m
            report_path.write_text(json.dumps(topology, indent=2)+"\n")
        data = analyze(tri, topology, args.budget)
        print(path.name, "probes", data["probes_per_component"], "chords", len(data["chords"]),
              "excluded", data["rejections"], flush=True)
        path.with_suffix(".probes.json").write_text(json.dumps(data, indent=2, allow_nan=False)+"\n")


if __name__ == "__main__":
    main()
