"""R0 source checks and R3 reconstruction. No download, solver call, or implicit unit conversion."""

from __future__ import annotations

import argparse
import hashlib
import json
import math
from pathlib import Path

import numpy as np
from scipy.sparse import coo_matrix
from scipy.sparse.csgraph import connected_components
from scipy.signal import find_peaks

from qualify import CASES

# Zenodo record 18552513 v1, as published. MD5 checks accidental corruption only.
PUBLISHED_MD5 = {
    "8_sublayers.stl": "a5e3d052b4354f7976defc5272861817",
    "woodpile_14GHz_FULL_ROT.mph": "8e7c59c4b58795a38681d2b99c3916ac",
    "fmr_rot_re_im_8subs_14GHz_CAPS.txt": "5a816b377de04dae37f50d1432404c59",
    "fmr_rot_re_im_8subs_14GHz_FINAL.txt": "55070193a59adaa6e95df1076fe1a3a4",
}
SCALES = {"m": 1., "mm": 1e-3, "um": 1e-6, "nm": 1e-9}
STACK = CASES["R2-both"].spec
MU0 = 4e-7 * math.pi


def _hashes(path):
    md5, sha = hashlib.md5(usedforsecurity=False), hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            md5.update(chunk)
            sha.update(chunk)
    return dict(md5=md5.hexdigest(), sha256=sha.hexdigest())


def check_hashes(directory):
    results = {}
    for filename, expected in PUBLISHED_MD5.items():
        path = Path(directory) / filename
        if not path.is_file():
            results[filename] = {"status": "missing", "expected_md5": expected}
            continue
        hashes = _hashes(path)
        status = "match" if hashes["md5"] == expected else "mismatch"
        results[filename] = dict(status=status, expected_md5=expected, **hashes)
    return results


def _shells(triangles):
    """Split only at exactly shared edges. Do not repair, weld or close holes."""
    from fullmag.meshing._stl_shells import ShellInput, classify_closed_shells

    _, indices = np.unique(triangles.reshape(-1, 3), axis=0, return_inverse=True)
    corners = indices.reshape(-1, 3)
    edges = np.sort(corners[:, [[0, 1], [1, 2], [2, 0]]].reshape(-1, 2), axis=1)
    order = np.lexsort((edges[:, 1], edges[:, 0]))
    paired = edges[order]
    if (len(order) % 2 or not np.array_equal(paired[::2], paired[1::2])
            or np.any(np.all(paired[1:-1:2] == paired[2::2], axis=1))):
        raise ValueError("STL edge missing its opposite face or shared by more than two faces")
    rows, cols = (order // 3).reshape(-1, 2).T
    graph = coo_matrix((np.ones(len(rows), dtype=np.int8), (rows, cols)),
                       shape=(len(triangles), len(triangles)))
    count, labels = connected_components(graph, directed=False)
    return classify_closed_shells([
        ShellInput("stl", (i + 1,), triangles[labels == i]) for i in range(count)
    ])


def layer_evidence(points):
    """Check both tips at both in-plane extrema. No claim for rotated or flat-ended inputs."""
    spacing = STACK.axis_spacing
    ends = {}
    for axis, key in enumerate("xy"):
        for sign in (-1, 1):
            coords = points[:, axis] * sign
            z = np.sort(points[coords >= coords.max() - .5e-9, 2])
            clusters = np.split(z, np.flatnonzero(np.diff(z) > .5 * spacing) + 1)
            ends[f"{key}{sign:+d}"] = [float((v.min() + v.max()) / 2) for v in clusters]
    agree = all(len(ends[k]) == 4 for k in ends)
    if agree:
        agree = all(np.allclose(ends[k + "-1"], ends[k + "+1"], atol=.05*spacing, rtol=0.)
                    for k in "xy")
    ordered = sorted((z, k) for k in "xy" for z in ends[k + "+1"])
    alternating = all(a != b and abs(hi - lo - spacing) <= .05*spacing
                      for (lo, a), (hi, b) in zip(ordered, ordered[1:]))
    return dict(matches=bool(agree and alternating), sampled_tip_heights_m=ends,
                positive_tip_groups=len(ordered), tolerance_m=.05*spacing)


def audit_stl(path, unit, *, require_reference=True):
    """Inspect an explicitly scaled STL. Keep source identity independent of shape agreement."""
    from fullmag.meshing.surface_assets import _load_stl_triangles

    if unit not in SCALES:
        raise ValueError("explicit STL length unit required")
    path = Path(path)
    digests = _hashes(path)
    matches = digests["md5"] == PUBLISHED_MD5["8_sublayers.stl"]
    if require_reference and not matches:
        raise ValueError("8_sublayers.stl checksum differs from the Zenodo v1 record")
    triangles = _load_stl_triangles(path) * SCALES[unit]
    if _hashes(path) != digests:
        raise ValueError("STL changed during inspection")
    if not len(triangles) or not np.all(np.isfinite(triangles)):
        raise ValueError("STL must have nonempty finite geometry")
    points = triangles.reshape(-1, 3)
    bounds = np.array([points.min(axis=0), points.max(axis=0)])
    expected = np.array([STACK.length, STACK.length,
                         2 * STACK.half_height + (STACK.layers - 1) * STACK.axis_spacing])
    extent = bounds[1] - bounds[0]
    topology = _shells(triangles)
    depths = topology.depths
    signed = topology.signed_volumes
    material = math.fsum((-1)**d * abs(v) for d, v in zip(depths, signed))
    return dict(**digests, source_md5_matches=matches, unit=unit,
                bounds_m=bounds.tolist(), expected_extent_m=expected.tolist(), extent_m=extent.tolist(),
                scale_matches=bool(np.allclose(extent, expected, rtol=.02, atol=0)),
                layers=layer_evidence(points), triangle_count=len(triangles), shell_depths=list(depths),
                parent_indices=list(topology.parent_indices), signed_volumes_m3=list(signed),
                single_connected_coating=sorted(depths) == [0, 1],
                material_volume_m3=material, mph_sections="NOT VERIFIED")


def r3_script(field_t, angle_deg, device, *, case="R2-both", response=False):
    """Return an independent editable study. No implicit solver fallback or inferred field history."""
    if (not math.isfinite(field_t) or not 0 < field_t <= 1.2 or angle_deg not in (0, 45)
            or device not in ("cpu", "gpu") or not case.startswith(("R1", "R2-"))):
        raise ValueError("choose a published in-plane angle, positive field up to 1.2 T, case and device")
    config = CASES[case]
    phi = math.radians(angle_deg)
    # Top sublayer points along +Y. Rotate from the paper's +X convention around +Z.
    direction = (-math.sin(phi), math.cos(phi), 0.)
    field = tuple(field_t * v for v in direction)
    text = f'''import fullmag as fm

fm.reset()
study = fm.study("woodpile-r3-{case}-{field_t:g}T-{angle_deg}deg-{device}")
study.engine("fem")
study.device("{device}", precision="double")
study.mode("strict")
study.universe(mode="manual", size=(6.465e-6, 6.465e-6, 5e-6))
study.universe.mesh(maximum_element_size=300e-9)
shape = fm.Woodpile({", ".join(f"{k}={v!r}" for k, v in config.spec.to_dict().items())})
body = study.geometry(shape, name="sample")
body.Ms = 400e3
body.Aex = 8e-12
body.alpha = .008
body.m = fm.init.UniformMagnetization({direction!r})
body.mesh(maximum_element_size={config.hmax!r}, order=1)
'''
    for kind in config.targets:
        target = (dict(kind="caps", radius=config.spec.half_height) if kind == "caps" else
                  dict(kind="layers", state="overlap", radius=215e-9))
        rule = "caps" if kind == "caps" else "joints"
        text += (f'study.objects.mesh.by_id("sample").local_rule(id="{rule}", name="{kind}", '
                 f'hmax={config.local!r}, target={target!r}, transition=100e-9)\n')
    text += f'''B = {field!r}
study.b_ext(*B)
study.exchange()
study.demag(realization="poisson_robin")
study.solver(fix_dt=1e-13, gamma={193.6e9 * MU0!r})
study.tableautosave(every_steps=1, quantities=["step", "mx", "my", "mz", "E_total", "max_torque_T"])
study.stages.add_relax(algorithm="projected_gradient_bb", max_steps=500, tolA=3e-3)
'''
    if response:
        text += '''study.save_response("m_complex")
study.stages.add_frequency_response(frequencies_hz=[14.26e9], excitation_field_t=(0., 0., 1e-3),
                                    include_demag=True, equilibrium_source="relax",
                                    damping_policy="include", bc="free")
'''
    return text


def response_signal(nodes, cells, mz, *, center=(0., 0., 0.)):
    """Integrate dimensionless complex P1 m_z on Ni-only Tet4 elements. Lengths in metres."""
    nodes, cells, mz = np.asarray(nodes), np.asarray(cells), np.asarray(mz)
    if (nodes.ndim != 2 or nodes.shape[1] != 3 or mz.shape != (len(nodes),)
            or not np.all(np.isfinite(mz)) or not np.all(np.isfinite(nodes))
            or cells.ndim != 2 or cells.shape[1] != 4 or not len(cells)
            or not np.issubdtype(cells.dtype, np.integer) or cells.min() < 0 or cells.max() >= len(nodes)):
        raise ValueError("require finite nodal values and valid Tet4 connectivity")
    total = caps = 0j
    count = 0
    for start in range(0, len(cells), 65536):
        ids = cells[start:start + 65536]
        xyz = nodes[ids] - center
        vol = np.linalg.det(xyz[:, 1:] - xyz[:, :1]) / 6
        if np.any(vol <= 0):
            raise ValueError("inverted or degenerate tetrahedron")
        terms = vol * mz[ids].mean(axis=1)
        at_end = np.abs(xyz.mean(axis=1)[:, :2]).max(axis=1) >= STACK.length / 2 - 255e-9
        count += int(np.count_nonzero(at_end))
        total += terms.sum()
        caps += terms[at_end].sum()
    if not count:
        raise ValueError("no samples in cap mask")
    return dict(total_m6=float(abs(total)**2), caps_m6=float(abs(caps)**2), cap_elements=count)


def spectrum(fields_t, total_m6, caps_m6):
    """Retain raw observations and each discrete local maximum. Endpoints are not peaks."""
    fields = np.asarray(fields_t, dtype=float)
    if fields.ndim != 1 or len(fields) < 3 or not np.all(np.isfinite(fields)) or len(np.unique(fields)) != len(fields):
        raise ValueError("at least three distinct finite field values required")
    order = np.argsort(fields)
    result = {"fields_t": fields[order].tolist()}
    for key, raw in (("total", total_m6), ("caps", caps_m6)):
        signal = np.asarray(raw, dtype=float)
        if signal.shape != fields.shape or not np.all(np.isfinite(signal)) or np.any(signal < 0):
            raise ValueError("one finite nonnegative intensity per field required")
        signal = signal[order]
        peaks, _ = find_peaks(signal)
        result[key] = dict(raw_m6=signal.tolist(), peaks_t=fields[order][peaks].tolist(),
                           normalized=(signal / signal.max()).tolist() if signal.max() else None)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="mode", required=True)
    r0 = modes.add_parser("R0")
    r0.add_argument("directory", type=Path)
    r0.add_argument("--unit", required=True, choices=SCALES)
    r3 = modes.add_parser("R3")
    r3.add_argument("--case", default="R2-both", choices=[k for k in CASES if k.startswith("R")])
    r3.add_argument("--field-t", type=float, required=True)
    r3.add_argument("--angle-deg", type=int, required=True, choices=(0, 45))
    r3.add_argument("--device", required=True, choices=("cpu", "gpu"))
    r3.add_argument("--response", action="store_true")
    args = parser.parse_args()
    if args.mode == "R3":
        print(r3_script(args.field_t, args.angle_deg, args.device, case=args.case, response=args.response), end="")
        return 0
    result = dict(files=check_hashes(args.directory), reproduction="NOT VERIFIED")
    if result["files"]["8_sublayers.stl"]["status"] == "match":
        result["stl"] = audit_stl(args.directory / "8_sublayers.stl", args.unit)
    print(json.dumps(result, indent=2, allow_nan=False))
    stl = result.get("stl", {})
    return int(not (all(f["status"] == "match" for f in result["files"].values())
                    and stl.get("layers", {}).get("matches") and stl.get("scale_matches")
                    and stl.get("single_connected_coating")))


if __name__ == "__main__":
    raise SystemExit(main())
