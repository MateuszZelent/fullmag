"""Audit one joint and its eight controls in two exported Fullmag meshes.

Run in a directory with Ni-28.fmce (CAD catalog), Ni-{A,B}.fmmt
(shared-domain topology), Ni-{A,B}.json (manifest, fields, sha256).
The two JSON objects hold the unmodified API resources and the SHA-256
of the corresponding FMMT bytes. All measurements below are in nm.
"""
import argparse
from collections import defaultdict
from hashlib import sha256
from itertools import combinations
import json
from pathlib import Path

import numpy as np
from scipy.sparse import coo_matrix
from scipy.sparse.csgraph import connected_components


CENTERS = [np.arange(4 - i // 2 % 2) * 1000 - (3 - i // 2 % 2) * 500 for i in range(8)]


def layer_heights(penetration_nm):
    spacing = 760 - penetration_nm
    repeat = 500 * np.sqrt(2)
    if not 0 < spacing < repeat:
        raise ValueError("the two Ni sublayers must stay within the pair repeat")
    return [(i // 2 - 1.5) * repeat + (i % 2 - .5) * spacing for i in range(8)]


def residual(points, layer, rod, inset, z):
    distance = points[:, layer % 2] - CENTERS[layer][rod]
    height = points[:, 2] - z[layer]
    return np.abs(np.hypot(distance / (155 - inset), height / (380 - inset)) - 1)


def intersections(*, penetration_nm=410.):
    z = layer_heights(penetration_nm)
    data = Path("Ni-28.fmce").read_bytes()
    assert data[:4] == b"FMCE"
    start = 8 + int.from_bytes(data[4:8], "little")
    header = json.loads(data[8:start])
    points = np.frombuffer(data, offset=start, dtype="<f8").reshape(-1, 3) * 1e9
    groups = defaultdict(dict)
    for edge in header["entities"]:
        if edge["level"] != "edge" or not edge["intersection"]:
            continue
        curve = points[edge["offset"]:edge["offset"] + edge["count"]]
        assert len(curve) == edge["count"] >= 2
        hits = [
            (layer, rod, inset)
            for inset in (0, 30)
            for layer in range(8)
            for rod in range(len(CENTERS[layer]))
            if residual(curve, layer, rod, inset, z).max() < .003
        ]
        assert len(hits) == 2 and hits[0][0] + 1 == hits[1][0] and hits[0][2] == hits[1][2]
        length = np.linalg.norm(np.diff(curve, axis=0), axis=1).sum()
        groups[tuple(hits)][edge["id"]] = length
    assert len(groups) == 172 and all(len(group) == 4 for group in groups.values())
    return groups


def read_mesh(name, selected):
    meta = json.loads(Path(name + ".json").read_text())
    data = Path(name + ".fmmt").read_bytes()
    assert data[:6] == b"FMMT\x02\x01" and sha256(data).hexdigest() == meta["sha256"]
    manifest, fields = meta["manifest"], meta["fields"]
    assert fields["mesh_generation_id"] == manifest["generation_id"]
    rows = [r for r in fields["realized_size_fields"]["fields"] if r.get("rule_id") == "ni-crossing-2-3"]
    assert len(rows) == len(selected) and {r["hit_id"] for r in rows} == set(selected)
    assert all(r["status"] == "applied" and r["measurement"]["status"] == "measured" for r in rows)
    n, t, _, count = np.frombuffer(data, dtype="<u4", offset=8, count=4).astype(int)
    assert n == manifest["topology_counts"]["node_count"]
    assert count == t * 4 and t == manifest["topology_counts"]["element_count"]
    p = np.frombuffer(data, dtype="<f8", offset=64, count=n * 3).reshape(-1, 3) * 1e9
    offset = 64 + 24 * n + ((t + 1) // 2) * 8
    offsets = np.frombuffer(data, dtype="<u4", offset=offset, count=t + 1)
    assert offsets[0] == 0 and (np.diff(offsets) == 4).all()
    cells = np.frombuffer(data, dtype="<u4", offset=offset + ((t + 2) // 2) * 8, count=count).reshape(-1, 4)
    assert cells.max() < n
    pairs = cells[:, list(combinations(range(4), 2))].reshape(-1, 2)
    return p, np.unique(np.sort(pairs, axis=1), axis=0)


def loops(mesh, groups, *, penetration_nm=410.):
    z = layer_heights(penetration_nm)
    points, links = mesh
    stats = {}
    for i, x in enumerate(CENTERS[2]):
        for j, y in enumerate(CENTERS[3]):
            # Only use the straight spans near this joint, away from the rounded ends.
            mask = (np.abs(points[:, 0] - x) < 156) & (np.abs(points[:, 1] - y) < 156)
            # The intersection reaches half the penetration on either side
            # of the midpoint. Keep the 6 nm search margin of the 410 nm case.
            mask &= np.abs(points[:, 2] - (z[2] + z[3]) / 2) < penetration_nm / 2 + 6
            nearby = points[mask]
            mask[mask] = (residual(nearby, 2, i, 0, z) < .003) & (residual(nearby, 3, j, 0, z) < .003)
            segments = links[mask[links].all(axis=1)]
            ids, inverse, degrees = np.unique(segments, return_inverse=True, return_counts=True)
            assert len(ids) >= 3 and (degrees == 2).all()
            a, b = inverse.reshape(-1, 2).T
            graph = coo_matrix((np.ones(len(a)), (a, b)), shape=(len(ids), len(ids)))
            assert connected_components(graph, directed=False, return_labels=False) == 1
            arc = sum(groups[((2, i, 0), (3, j, 0))].values())
            lengths = np.linalg.norm(points[segments[:, 0]] - points[segments[:, 1]], axis=1)
            ratio = float(lengths.sum() / arc)
            assert abs(ratio - 1) <= .05
            stats[f"{i}/{j}"] = dict(segments=len(segments), median_nm=float(np.median(lengths)), ratio=ratio)
    return stats


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--penetration-nm", type=float, default=410., help="outer overlap inside each pair in nm")
    depth = parser.parse_args().penetration_nm
    curves = intersections(penetration_nm=depth)
    before = loops(read_mesh("Ni-A", ()), curves, penetration_nm=depth)
    after = loops(read_mesh("Ni-B", curves[((2, 1, 0), (3, 1, 0))]), curves, penetration_nm=depth)
    for joint, baseline in before.items():
        change = after[joint]["median_nm"] / baseline["median_nm"] - 1
        assert (change <= -.2 if joint == "1/1" else abs(change) <= .15), (joint, change)
    print(json.dumps({"penetration_nm": depth, "A": before, "B": after}, indent=2, allow_nan=False))
