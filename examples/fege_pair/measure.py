"""Recompute both FeGe centres from the supplied 2 nm midplanes using NumPy.

All coordinates are in nm from the lower left. Each frame has [x, y, Q] for
the whole plane and the 32 nm disk. Only the displayed m_z image is quantized.
The reported energy belongs to the entire 3D sample and comes from the CSV.
"""

from __future__ import annotations

import argparse
import base64
import csv
import hashlib
import json
from pathlib import Path

import numpy as np


def moments(m: np.ndarray) -> dict:
    """Integrate signed solid angles on the two triangles of each mesh square."""
    if (m.shape != (50, 100, 3) or not np.isfinite(m).all()
            or np.max(abs(np.linalg.norm(m, axis=-1) - 1)) > 1e-12):
        raise ValueError("Expected 50 by 100 unit vectors on the 2 nm midplane")
    h = 2.
    weight = np.maximum(-m[..., 2], 0.)
    if weight.sum() == 0:
        raise ValueError("Missing reversed core")
    iy, ix = np.indices(weight.shape)
    core = [float(h * (0.5 + np.average(axis, weights=weight))) for axis in (ix, iy)]

    def charge(a, b, c):
        def dot(u, v):
            return np.sum(u * v, axis=-1)

        ab, bc, ca = dot(a, b), dot(b, c), dot(c, a)
        if min(ab.min(), bc.min(), ca.min()) <= 0:
            raise ValueError("A triangle spans at least 90 degrees")
        return np.arctan2(dot(a, np.cross(b, c)), 1 + ab + bc + ca) / (2 * np.pi)

    a, b, c, d = m[:-1, :-1], m[:-1, 1:], m[1:, 1:], m[1:, :-1]
    q = np.stack((charge(a, b, c), charge(a, c, d)))
    y0, x0 = (np.indices(a.shape[:2]) + 1) * h
    x = np.stack((x0 + h / 6, x0 - h / 6))
    y = np.stack((y0 - h / 6, y0 + h / 6))

    def integrate(mask):
        total = float(q[mask].sum())
        if abs(total) < 0.5:
            raise ValueError("Core charge is unresolved")
        return [float((v[mask] * q[mask]).sum() / total) for v in (x, y)] + [total]

    disk = np.hypot(x - core[0], y - core[1]) < 32
    return dict(core=core, local=integrate(disk), plane=integrate(np.ones_like(disk)))


def compare(folder: Path) -> dict:
    """Verify every charge, centre shift and timestamp before exporting the viewer."""
    with (folder / "open-track.csv").open(newline="", encoding="utf-8") as source:
        table = list(csv.DictReader(source))
    if len(table) != 14:
        raise ValueError("Expected 14 saved frames")
    result = {}
    for key in ("fdm", "fem"):
        rows = [r for r in table if r["solver"] == key.upper()]
        with np.load(folder / "fields" / (key + ".npz"), allow_pickle=False) as data:
            t, fields = data["time_ns"], data["m"]
            if (data["h_nm"].item() != 2 or fields.shape != (7, 50, 100, 3)
                    or fields.dtype != np.float64 or len(rows) != 7):
                raise ValueError(f"Incorrect {key} grid or sample count")
        if (t.shape != (7,) or not np.allclose(t, 2.5 * np.arange(7), atol=0.001, rtol=0)
                or not np.allclose(t, [float(r["t_ns"]) for r in rows], atol=1e-9, rtol=0)):
            raise ValueError(f"Inconsistent {key} time axis")

        frames = []
        for i, (row, field) in enumerate(zip(rows, fields)):
            frame = moments(field)
            origin = frames[0] if frames else frame
            for region, columns in (("local", ("x_nm", "y_nm", "q32")),
                                    ("plane", ("x_all_nm", "y_all_nm", "q"))):
                x, y, q = frame[region]
                start_x, start_y, _ = origin[region]
                if not np.allclose([start_x - x, start_y - y, q], [float(row[c]) for c in columns],
                                   rtol=0, atol=1.e-9):
                    raise ValueError(f"Inconsistent {key} {region} moment at frame {i}")
            de = (float(row["e_J"]) - float(rows[0]["e_J"])) * 1e21
            if not np.isfinite(de) or not np.isclose(de, float(row["delta_e_zJ"]), rtol=0, atol=1e-8):
                raise ValueError(f"Inconsistent energy at frame {i}")
            pixels = np.rint(field[..., 2] * 127).astype(np.int8)
            frames.append(dict(frame, time_ns=float(t[i]), dE_zJ=de,
                               mz=base64.b64encode(pixels.tobytes()).decode("ascii")))
        result[key] = frames
    return result


def time_step(folder: Path) -> dict:
    """Compare the two FDM time steps at the actual sample times on each clock."""
    record = json.loads((folder / "time-step.json").read_bytes())
    run = record["run"]
    table = folder / "step.csv"
    report = folder / "halfdt.skyrmion.json"
    control = folder / "fields/halfdt.npz"
    for path, digest in ((table, record["csv_sha256"]), (control, run["planes_sha256"]),
                         (report, run["report_sha256"])):
        if hashlib.sha256(path.read_bytes()).hexdigest() != digest:
            raise ValueError(f"{path.name} failed its SHA-256 check")
    values = np.loadtxt(table, delimiter=",", skiprows=1)
    if values.shape != (7, 19) or not np.isfinite(values).all():
        raise ValueError("Expected seven paired time-step measurements")
    # Columns in each block are time, dx, dy, Q32, Q and change in 3D energy.
    for index, key in enumerate(("fdm", "halfdt")):
        trace = "open_fdm" if index == 0 else key
        samples = json.loads((folder / f"{trace}.skyrmion.json").read_bytes())["samples"]
        with np.load(folder / f"fields/{key}.npz", allow_pickle=False) as data:
            t, m = data["time_ns"], data["m"]
            if data["h_nm"].item() != 2 or m.shape != (7, 50, 100, 3) or m.dtype != np.float64:
                raise ValueError("Inconsistent time-step grid")
        rows = values[:, index * 6:(index + 1) * 6]
        if (len(samples) != 7 or t.shape != (7,)
                or not np.allclose(t, 2.5 * np.arange(7), atol=0.001, rtol=0)
                or not np.allclose(t, rows[:, 0], atol=1e-9, rtol=0)
                or not np.allclose(t, [s["time_s"] * 1e9 for s in samples], atol=1e-9, rtol=0)):
            raise ValueError(f"Inconsistent {key} time axis")
        if index == 0:
            initial = m[0]
        elif not np.array_equal(initial, m[0]):
            raise ValueError("Initial midplanes differ")
        frames = [moments(field) for field in m]
        x, y, q32 = np.array([f["local"] for f in frames]).T
        q = np.array([f["plane"][2] for f in frames])
        energy = np.array([s["energy_J"] for s in samples])
        measured = np.column_stack((x[0] - x, y[0] - y, q32, q, (energy - energy[0]) * 1e21))
        if (any(s["status"] != "ok" for s in samples)
                or not np.allclose(q, [s["q"] for s in samples], atol=1e-10, rtol=0)
                or not np.allclose(measured, rows[:, 1:], atol=1e-9, rtol=0)):
            raise ValueError(f"Inconsistent {key} moments or energy")

    delta = values[:, 6:12] - values[:, :6]
    distance = np.hypot(delta[:, 1], delta[:, 2])
    if not np.allclose(np.column_stack((delta, distance)), values[:, 12:], atol=1e-12, rtol=0):
        raise ValueError("Time-step differences do not match the two trajectories")
    return dict(max_clock_skew_ps=abs(delta[:, 0]).max() * 1e3, max_distance_nm=distance.max(),
                end_dx_difference_nm=delta[-1, 1], max_energy_change_zJ=abs(delta[:, 5]).max())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path, help="Directory with open-track.csv and fields/")
    parser.add_argument("--viewer", type=Path, help="Write the optional web viewer data")
    parser.add_argument("--time-step", action="store_true", help="Check the second FDM run at 0.08 ps")
    args = parser.parse_args()
    pair = compare(args.folder)
    print("time_ns  FDM_nm  FEM_nm  gap_nm  FDM_Q32  FEM_Q32")
    for i, (fdm, fem) in enumerate(zip(pair["fdm"], pair["fem"])):
        dx = [frames[0]["local"][0] - frames[i]["local"][0] for frames in pair.values()]
        print(f"{2.5*i:7.1f} {dx[0]:7.3f} {dx[1]:7.3f} {abs(dx[0]-dx[1]):7.3f}"
              f" {fdm['local'][2]:8.5f} {fem['local'][2]:8.5f}")
    if args.time_step:
        print(json.dumps(time_step(args.folder), indent=2, allow_nan=False))
    if args.viewer:
        with args.viewer.open("x", encoding="utf-8") as f:
            json.dump(pair, f, allow_nan=False, separators=(",", ":"))
            f.write("\n")
