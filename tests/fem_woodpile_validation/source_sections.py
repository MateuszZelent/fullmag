"""Audit only the exact, hash-pinned mesh in Zenodo 18552513. No COMSOL execution.

Data by M. Gołębiewski and M. Krawczyk, doi:10.5281/zenodo.18552513 (CC BY 4.0).
Run with Python, NumPy and SciPy in the directory containing the four original files.
Coordinate units are nm for the linked geom1 and assumed nm for the unitless STL.
The linear faces of the archived mesh approximate the CAD. The indices and layout
below refer only to this one 6.1 file, not to the general MPH file format.
"""
from pathlib import Path
import hashlib
import json
from xml.etree import ElementTree
import zipfile

import numpy as np
from scipy.signal import find_peaks


PINS = {
    "8_sublayers.stl": "118973b42894c18a176936c8f1879a6bd7db54b265edd3c24227f05ea2feaa97",
    "woodpile_14GHz_FULL_ROT.mph": "1452b3224f669591a9f10c12ca4aa31c43f911bb4561c36f4f2a975e88296038",
    "fmr_rot_re_im_8subs_14GHz_CAPS.txt": "8105081694d726c76ce7956ca52e43ac3560194daca8bc82fa44c39c73adeb6a",
    "fmr_rot_re_im_8subs_14GHz_FINAL.txt": "d3bacc8d0bb12a230f53876ad6416d4b529e572430d350359987856c4f50c528",
}


def source(name):
    data = Path(name).read_bytes()
    if hashlib.sha256(data).hexdigest() != PINS[name]:
        raise ValueError(f"Different source {name}")
    return data


def mph_mesh():
    import io

    with zipfile.ZipFile(io.BytesIO(source("woodpile_14GHz_FULL_ROT.mph"))) as archive:
        model = ElementTree.fromstring(archive.read("dmodel.xml"))
        assert model.findtext(".//GeomSequence[@tag='geom1']/lengthUnit") == "nm"
        mesh = archive.read("mesh2.mphbin")
        assert archive.read("fileversion") == b"1745:COMSOL 6.1.0.357"

    def vector(start, count, dtype="<i4"):
        return np.frombuffer(mesh, dtype=dtype, count=count, offset=start)

    def columns(start, count, width, dtype="<i4"):
        step = 4 + np.dtype(dtype).itemsize * count
        bases = [start + i * step for i in range(width)]
        assert all(vector(x, 1)[0] == count for x in bases)
        return np.stack([vector(x + 4, count, dtype) for x in bases], axis=1)

    def elements(kind, width, count):
        start = mesh.index(kind.encode("utf-32-le")) + len(kind) * 4
        assert vector(start, 1)[0] == width
        indices = columns(start + 4, count, width)
        assert indices.min() >= 0 and indices.max() < len(vertices)
        return indices, start + 4 + width * (4 + 4 * count)

    vertices = columns(102, 62002, 3, "<f8")
    triangles, _ = elements("tri", 3, 98654)
    tets, end = elements("tet", 4, 361713)
    assert vector(end, 4).tolist() == [4, 0, len(tets), len(tets)]
    domains = vector(end + 16, len(tets))
    assert np.unique(domains).tolist() == [1, 2, 3]
    assert np.isfinite(vertices).all()
    # Recover the two interfaces of the coating and verify each against
    # the explicit face block and both adjacent tetrahedral regions.
    def face_ids(faces):
        a, b, c = np.sort(faces.astype(np.int64), axis=1).T
        return (a * len(vertices) + b) * len(vertices) + c

    ids = face_ids(triangles)
    assert len(np.unique(ids)) == len(ids)
    face_sets = {}
    stats = {}
    for i in (1, 2, 3):
        part = tets[domains == i]
        faces = part[:, [[0, 1, 2], [1, 2, 3], [0, 2, 3], [0, 1, 3]]].reshape(-1, 3)
        face, times = np.unique(face_ids(faces), return_counts=True)
        assert times.max() == 2 and np.isin(face[times == 1], ids).all()
        face_sets[i] = face[times == 1]
        p = vertices[part]
        volumes = np.linalg.det(p[:, 1:] - p[:, :1]) / 6
        assert np.all(np.abs(volumes) > 0)
        stats[i] = dict(tets=len(part), volume_nm3=float(np.abs(volumes).sum()),
                        span_nm=np.ptp(p.reshape(-1, 3), axis=0).tolist())
    assert np.array_equal(np.union1d(face_sets[1], face_sets[3]), np.sort(ids))
    assert np.intersect1d(face_sets[1], face_sets[3]).size == 0
    assert np.isin(face_sets[3], face_sets[2]).all()
    return vertices[triangles[np.isin(ids, face_sets[2])]], stats


def intersections(tri, axis, point):
    """Use a generic interior ray. Reject a hit on a tessellation edge."""
    i, j = [d for d in range(3) if d != axis]
    p = tri[(tri[:, :, i].min(1) <= point[i]) & (tri[:, :, i].max(1) >= point[i])
            & (tri[:, :, j].min(1) <= point[j]) & (tri[:, :, j].max(1) >= point[j])]
    u, v = p[:, 1] - p[:, 0], p[:, 2] - p[:, 0]
    k = (u[:, i] * v[:, j] - u[:, j] * v[:, i]) != 0
    q = p[k, 0]
    m = np.stack((u[k], v[k]), axis=2)[:, [i, j]]
    weights = np.linalg.solve(m, (point - q)[:, [i, j], None])[:, :, 0]
    w = np.column_stack((1 - weights.sum(1), weights))
    assert np.all(np.abs(w.min(1)) > 1e-10)
    hits = np.sort((w * p[k, :, axis]).sum(1)[w.min(1) > 0])
    assert len(hits) > 0 and len(hits) % 2 == 0 and np.all(np.diff(hits) > 1e-6)
    return hits


def inspect(tri):
    points = tri.reshape(-1, 3)
    span = np.ptp(points, axis=0)
    tips = []
    for axis in (0, 1):
        p = points[points[:, axis] >= points[:, axis].max() - .02]
        z_order = p[np.argsort(p[:, 2])]
        for group in np.split(z_order, np.flatnonzero(np.diff(z_order[:, 2]) > 100.) + 1):
            values = np.sort(group[:, 1 - axis])
            centers = [float((v.min() + v.max()) / 2)
                       for v in np.split(values, np.flatnonzero(np.diff(values) > 200.) + 1)]
            tips.append(dict(axis="xy"[axis], z_nm=float(np.median(group[:, 2])), centers_nm=centers))
    tips.sort(key=lambda t: t["z_nm"])
    assert len(tips) == 8 and tips[0]["axis"] == "y" and tips[1]["axis"] == "x"
    z = tips[0]["z_nm"]
    # Offsets prevent sampling CAD vertices. Use the same registered rays in both sources.
    x = -1500.
    straight = intersections(tri, 0, np.array([0., 1751.73, z + 2.37])) - x
    joint = intersections(tri, 2, np.array([x + 2.37, -1496.83, 0.])) - z
    cap = intersections(tri, 1, np.array([x + 2.37, 0., z + 3.17]))
    return dict(extent_nm=span.tolist(), layers=tips, coating_faces=len(tri),
                straight_x_nm=straight[np.abs(straight) < 225].tolist(),
                crossing_z_nm=joint.tolist(), positive_cap_y_nm=cap[cap > 1800].tolist())


def peaks():
    result = {}
    for region in ("FINAL", "CAPS"):
        data = np.loadtxt(source(f"fmr_rot_re_im_8subs_14GHz_{region}.txt").splitlines())
        assert data.shape == (500, 4) and np.isfinite(data).all()
        for angle in (0, 45):
            subset = data[data[:, 0] == angle]
            assert len(subset) == 50 and np.all(np.diff(subset[:, 1]) > 0)
            signal = (subset[:, 2:] ** 2).sum(axis=1)
            fields = subset[:, 1] * (4 * np.pi * 1e-7)
            result[f"{region}_{angle}"] = dict(peaks_T=fields[find_peaks(signal)[0]].tolist(),
                                                largest_sample_T=float(fields[np.argmax(signal)]))
    return result


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run with assertions enabled to verify the archived topology")
    raw = source("8_sublayers.stl")
    stl = np.frombuffer(raw, offset=84, dtype=[("normal", "3<f4"), ("points", "(3,3)<f4"), ("attribute", "<u2")])
    assert len(stl) == int.from_bytes(raw[80:84], "little") == 447012
    faces, regions = mph_mesh()
    print(json.dumps(dict(sources=PINS, stl_assumed_nm=inspect(stl["points"].astype(float)),
                          mph_nm=inspect(faces), mph_domains=regions, zenodo=peaks()),
                     indent=2, allow_nan=False))
