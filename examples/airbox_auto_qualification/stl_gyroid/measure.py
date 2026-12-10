"""Check interface identity, volume partitions, mesh quality and achieved resolution."""
from collections import defaultdict
from itertools import combinations
from pathlib import Path
from types import SimpleNamespace
import json
import sys

import numpy as np
from scipy.spatial import cKDTree
from scipy.sparse import coo_matrix
from scipy.sparse.csgraph import connected_components
from fullmag.meshing._mesh_features import Feature, measure_features
from surface import read_stl, surface_data


def face_codes(rows, base):
    if base**3 >= 2**63:
        raise OverflowError("Too many node IDs to encode a face in 64 bits.")
    a, b, c = np.sort(rows.astype(np.int64), axis=1).T
    return (a*base+b)*base+c


def topology_check(nodes, cells, parts, air, tri, meta, side):
    xyz = nodes[cells]*1e9
    vol = np.linalg.det(xyz[:, 1:]-xyz[:, :1])/6
    if np.any(vol <= 0.) or not np.isfinite(vol).all():
        raise ValueError("Invalid signed tetrahedron volume.")
    edges_sq = sum(np.square(xyz[:, i]-xyz[:, j]).sum(axis=1) for i, j in combinations(range(4), 2))
    q = 12.*(3.*vol)**(2./3.)/edges_sq
    shells = np.abs([c["signed_volume_m3"] for c in meta["components"]])*1e27
    expected = np.r_[shells, side**3-shells.sum()]
    measured = np.bincount(parts, weights=vol)
    if not np.allclose(measured, expected, rtol=1e-8, atol=1e-10):
        raise ValueError(f"Per-part volume mismatch {measured}, {expected}")
    source, faces, _, _, labels = surface_data(tri)
    distance, ids = cKDTree(nodes).query(source)
    if distance.max() > 1e-18 or len(np.unique(ids)) != len(ids):
        raise ValueError("Input vertex was moved, removed or merged.")
    # Group unordered faces, then inspect each side's tetrahedron and phase.
    triangles = cells[:, [[1,2,3],[0,3,2],[0,1,3],[0,2,1]]].reshape(-1,3)
    codes = face_codes(triangles, len(nodes))
    order = np.argsort(codes)
    unique, first, counts = np.unique(codes[order], return_index=True, return_counts=True)
    if counts.max() > 2:
        raise ValueError("A face belongs to more than two tetrahedra.")
    outer = order[first[counts == 1]]
    boundary = nodes[triangles[outer]]*1e9
    on_box = np.any(np.all(abs(boundary-side/2) < 1e-8, axis=1) |
                    np.all(abs(boundary+side/2) < 1e-8, axis=1), axis=1)
    if not on_box.all() or np.any(parts[outer//4] != air):
        raise ValueError("Hole detected inside the domain.")
    paired = first[counts == 2]
    left, right = order[paired]//4, order[paired+1]//4
    cross = parts[left] != parts[right]
    if not np.all(np.maximum(parts[left[cross]], parts[right[cross]]) == air):
        raise ValueError("Unexpected contact between material domains.")
    source_codes = face_codes(ids[faces], len(nodes))
    interface = codes[order[paired[cross]]]
    if not np.array_equal(np.sort(source_codes), interface):
        raise ValueError(f"Different common interface: {len(source_codes)} vs {len(interface)} faces")
    owners = np.minimum(parts[left[cross]], parts[right[cross]])
    if not np.array_equal(labels[np.argsort(source_codes)], owners):
        raise ValueError("Lost the association between shell and volume.")
    adjacency = coo_matrix((np.ones(np.count_nonzero(~cross),dtype=np.int8),
                           (left[~cross],right[~cross])),shape=(len(cells),len(cells)))
    components = connected_components(adjacency,directed=False,return_labels=False)
    if components != air+1:
        raise ValueError("Unexpected disconnected tetrahedral domain.")
    return dict(nodes=len(nodes), tets=len(cells), matched_interface=len(interface),
                volume_nm3=measured.tolist(), max_rel_volume_error=float(np.max(abs(measured/expected-1))),
                min_signed_volume_nm3=float(vol.min()), connected_parts_including_air=components,
                mean_ratio_min=float(q.min()), mean_ratio_p01=float(np.percentile(q,1)),
                mean_ratio_median=float(np.median(q)), mean_ratio_below_01=int(np.sum(q < .1)))


def statistics(values):
    return dict(n=len(values), passed=sum(int(v["pass"]) for v in values),
                min_coverage=min(v["coverage_fraction"] for v in values),
                median_max_chord_nm=float(np.median([v["maximum_chord_m"] for v in values]))*1e9,
                median_ratio=float(np.median([v["maximum_normalized_chord"] for v in values])),
                max_ratio=max(v["maximum_normalized_chord"] for v in values))


def audit(path, mode):
    tri, sha = read_stl(path, 1.)
    meta = json.loads(path.with_suffix(".topology.json").read_text())
    info = ".discrete.json" if mode == "volume" else "." + mode + ".json"
    generated = json.loads(path.with_suffix(info).read_text())
    assert sha == meta["sha256"] == generated["sha256"]
    mesh_data = np.load(path.with_suffix("."+mode+".npz"), allow_pickle=False)
    nodes, cells, parts = [mesh_data[k] for k in ("nodes_m","tets","parts")]
    air = int(mesh_data["air_part"])
    report = topology_check(nodes, cells, parts, air, tri, meta, generated['fixed_box_nm'])
    print(path.name, mode, "interface", report, flush=True)
    mesh = SimpleNamespace(nodes=nodes, cell_types=np.full(len(cells), "tet4"),
                           cell_offsets=np.arange(0, cells.size+1, 4), cell_nodes=cells.ravel(),
                           element_markers=(parts != air).astype(int))
    rows, features = [], []
    for series in ("probes", "validation"):
        data = json.loads(path.with_suffix("."+series+".json").read_text())
        assert sha == data["sha256"]
        for row in data["chords"]:
            wall = row["medium"]=="wall"
            rows.append((series, row))
            features.append(Feature(row["start_m"], row["end_m"], int(wall),
                                    row["target_m"], "ferromagnet" if wall else "air_gap"))
    result = measure_features(mesh, features, geometry_tolerance_m=0.)
    groups = defaultdict(list)
    details = []
    for (series, row), measurement in zip(rows, result["features"], strict=True):
        measurement.pop("cell_lengths_m")
        core = bool(np.abs([row["start_m"],row["end_m"]]).max() < 17e-9)
        measurement.update(series=series, source=row["source"], core=core, resolution=row["resolution"])
        details.append(measurement)
        name = series+"/"+row["medium"]
        groups[name+"/all"].append(measurement)
        if core:
            groups[name+"/core"].append(measurement)
        if row["resolution"] == "candidate":
            groups[name+"/candidate"].append(measurement)
    summary = {k:statistics(group) for k, group in groups.items()}
    report.update(sha256=sha, groups=summary, raw=details)
    path.with_suffix("."+mode+".checks.json").write_text(json.dumps(report,indent=2,allow_nan=False)+"\n")
    for k, v in summary.items():
        if k.endswith("/core"):
            print(k, v, flush=True)


if __name__=="__main__":
    for item in sys.argv[1:]:
        number, mode = item.split("/")
        audit(Path(__file__).parent/("gyroid-"+number+".stl"), mode)
