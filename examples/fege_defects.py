"""Audit the four FeGe runs at 38 GA/m² on a common 0–40 ns window.

These formulas use the 2 nm spacing, field, sign convention and material
parameters of the S8b trials. Only x is periodic. All positions are relative
to each starting field. The first run on map 2955 hit its step limit.
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
from pathlib import Path

import numpy as np


VARIANTS = {"s8b": (2954, 2), "smaller": (2954, 1), "relocated": (2955, 2), "extended": (2955, 2)}
COLUMNS = ("exchange_J", "dmi_J", "zeeman_J", "pin_J")


def energies(m, sites):
    """Sum oriented bonds and project the pinning force onto rigid translation."""
    if (m.ndim != 4 or m.shape[0] != 3 or not np.isfinite(m).all()
            or np.max(np.abs(np.sum(m*m, axis=0) - 1)) > 1e-11):
        raise ValueError("Expected unit spins in (component, z, y, x) order")
    sites = np.asarray(sites)
    if (sites.ndim != 1 or sites.dtype.kind not in "iu" or not len(sites)
            or sites.min() < 0 or sites.max() >= m[2].size or len(np.unique(sites)) != len(sites)):
        raise ValueError("Invalid defect mask")
    h = 2.e-9
    exchange = dmi = 0.
    for i, axis in enumerate((3, 2, 1)):
        line = np.moveaxis(m, axis, -1)
        if i == 0:
            a, b = line, np.roll(line, -1, axis=-1)
        else:
            a, b = line[..., :-1], line[..., 1:]
        j, k = (i + 1) % 3, (i + 2) % 3
        exchange += 3.25e-12 * h * np.sum((b - a)**2)
        dmi -= .583e-3 * h**2 * np.sum(a[j] * b[k] - a[k] * b[j])

    z, y, x = np.unravel_index(sites, m[2].shape)

    def pin(offset):
        # d = x(0) - x(t). For +d the pin samples moments further to the right.
        return 2.e4 * h**3 * np.sum(m[2, z, y, (x + offset) % m.shape[3]]**2)

    def force(n):
        return 1e12 * (pin(-n) - pin(n)) / (2 * n * h)

    return dict(exchange_J=exchange, dmi_J=dmi, zeeman_J=-384e3 * .15 * h**3 * m[2].sum(),
                pin_J=pin(0), force_h_pN=force(1), force_2h_pN=force(2))


def compare_case(samples, rows, points):
    """Match the signed moments to all nine energy records before comparison."""
    if len(samples) != 9 or len(rows) != 9 or any(s["status"] != "ok" for s in samples):
        raise ValueError("Expected one resolved core in each of nine frames")
    if (points.shape != (7, 2) or not np.isfinite(points).all()
            or not np.array_equal(points[:, 0], np.arange(10., 41., 5.))):
        raise ValueError("Expected the seven S8b times from 10 to 40 ns")
    t, x, y, q, e = np.array([[s[k] for k in ("time_s", "x_m", "y_m", "q", "energy_J")]
                              for s in samples], dtype=float).T
    t, dx, dy = t * 1e9, (x[0] - x) * 1e9, (y[0] - y) * 1e9
    fields = ("t_ns", "dx_nm", "dy_nm", "Q", "total_J", *COLUMNS, "force_h_pN", "force_2h_pN")
    table = np.array([[r[k] for k in fields] for r in rows], dtype=float)
    if not np.isfinite(table).all() or not np.isfinite([t, dx, dy, q, e]).all():
        raise ValueError("Non-finite measurement")
    if (not np.allclose(t, np.arange(9)*5., atol=.002, rtol=0)
            or not np.allclose(t, table[:, 0], atol=1e-8, rtol=0) or t[0] > 0 or t[-1] < 40. - 1e-9):
        raise ValueError("Incorrect time axis")
    if (np.max(abs(q + 1)) >= .05 or not np.allclose(np.column_stack((dx, dy, q)),
                                                    table[:, 1:4], atol=1e-8, rtol=0)):
        raise ValueError("Inconsistent trajectory or charge")
    residual = table[:, 5:9].sum(axis=1) - e
    if np.max(abs(residual)) > 1e-28 or np.max(abs(table[:, 4] - e)) > 1e-30:
        raise ValueError("The four terms do not reproduce the reported energy")
    if np.any(np.diff(e[1:]) > 1e-27):
        raise ValueError("Total energy increased after switch-off")
    error = np.interp(points[:, 0], t, dx) - points[:, 1]
    return dict(dx5_nm=dx[1], dx40_nm=dx[-1], dy40_nm=dy[-1], mae_nm=np.mean(abs(error)),
                rmse_nm=np.mean(error**2)**.5, max_abs_Q_plus_one=np.max(abs(q+1)),
                drop_after_pulse_zJ=(e[1] - e[-1])*1e21, max_energy_residual_J=np.max(abs(residual)))


def check_relaxation(key, run):
    """Check the published starting field independently of the stage exit code."""
    torque = run["initial_max_torque_T"]
    if not np.isfinite(torque) or torque < 0:
        raise ValueError("Invalid initial torque")
    relaxed = bool(torque <= 1.e-5)
    condition = "torque_converged" if relaxed else "step_limit"
    if (relaxed != (key != "relocated") or run.get("relaxed", relaxed) is not relaxed
            or run.get("starting_condition", condition) != condition
            or run.get("torque_tolerance_T", 1.e-5) != 1.e-5):
        raise ValueError("Unexpected relaxation status in the published comparison")
    return relaxed


def read_study(folder: Path):
    """Check the downloadable tables against the original tracking reports."""
    study = folder / "two-nm"
    controls = json.loads((study / "defects.json").read_bytes())
    original = json.loads((study / "runs.json").read_bytes())

    def checked(path, digest):
        data = path.read_bytes()
        if hashlib.sha256(data).hexdigest() != digest:
            raise ValueError(f"{path.name} failed its SHA-256 check")
        return data

    paper = json.loads(checked(folder / "song-figures.json", original["reference_sha256"]))
    ref = np.asarray(paper["s8b_time_ns_d_nm"])
    points = ref[ref[:, 0] <= 40]
    data = checked(study / "defects.csv", controls["csv_sha256"])
    rows = list(csv.DictReader(data.decode("utf-8").splitlines()))
    if len(rows) != 9 * len(VARIANTS):
        raise ValueError("Expected nine records per trajectory")
    first = controls["runs"]["relocated"]
    repeat = controls["runs"]["extended"]
    if (first["mask_sha256"] != repeat["mask_sha256"]
            or not first["max_relax_steps"] < repeat["relax_steps"] < repeat["max_relax_steps"]):
        raise ValueError("The relaxation control must keep the same map and exceed the first step limit")
    series, results = {}, {}
    for key, (seed, shell) in VARIANTS.items():
        run = original["runs"][key] if key == "s8b" else controls["runs"][key]
        report = json.loads(checked(study / f"{key}.skyrmion.json", run["report_sha256"]))
        case = [r for r in rows if r["variant"] == key]
        if (len(case) != 9 or any(int(r["seed"]) != seed or int(r["cells_per_pin"]) != (7 if shell == 1 else 19)
                                 for r in case)):
            raise ValueError("Wrong map or defect size")
        if (case[0]["field_sha256"] != run["field_sha256"]["initial"]
                or case[1]["field_sha256"] != run["field_sha256"]["switch"]
                or (key != "s8b" and case[-1]["field_sha256"] != run["field_sha256"]["final"])):
            raise ValueError("Mismatched field identifiers")
        series[key] = case
        results[key] = dict(relaxed=check_relaxation(key, run),
                            initial_max_torque_uT=run["initial_max_torque_T"] * 1e6,
                            **compare_case(report["samples"][:9], case, points))
    return series, results, points


def check_zarr(root: Path, key: str, script_sha256: str):
    """Recompute all four energy terms on the user's own GPU output."""
    if hashlib.sha256(root.with_suffix(".py").read_bytes()).hexdigest() != script_sha256:
        raise ValueError(f"Unexpected {key} input script")
    import zarr
    from analyze_skyrmion_fege import _energies, _stages
    from prepare_fege_2nm import centres, indices
    from verify_fege_fields import MS, bonds

    seed, shell = VARIANTS[key]
    sites = indices(centres(seed), shell, 435)
    stages = _stages(root)
    rows = []
    for name, count in (("pulse", 2), ("free", 8)):
        stage = stages[name]
        array = zarr.open_array(str(stage / "fields/m"), mode="r")
        times = np.asarray(array.attrs["time_s"])
        if (array.shape != (len(times), 5625000) or array.dtype != np.dtype("<f8")
                or array.attrs["storage_layout"] != "soa_component_major"
                or len(times) < count or (name == "pulse" and len(times) != 2)):
            raise ValueError(f"Unexpected {name} field layout")
        recorded = _energies(stage, times[:count])
        for i in range(count):
            field = array[i].reshape(3, 75, 50, 500)
            digest = hashlib.sha256(field.tobytes()).hexdigest()
            if name == "free" and i == 0:
                if digest != rows[-1]["field_sha256"]:
                    raise ValueError("Discontinuous switch-off field")
                continue
            t = (times[i] - times[0] + (5.e-9 if name == "free" else 0.)) * 1e9
            if not np.isfinite(t) or abs(t - 5*len(rows)) > .002:
                raise ValueError("Unexpected field time")
            values = energies(field, sites)
            if not rows:
                _, effective = bonds(field, 2.e-9, .15)
                effective[2].flat[sites] -= 4.e4 / MS * field[2].flat[sites]
                torque = np.linalg.norm(np.cross(field, effective, axis=0), axis=0).max()
                values.update(initial_max_torque_T=torque, relaxed=bool(torque <= 1.e-5))
            if recorded[i] is None or not np.isfinite(recorded[i]):
                raise ValueError("Missing total energy")
            residual = sum(values[c] for c in COLUMNS) - recorded[i]
            if abs(residual) > 1e-28:
                raise ValueError(f"Energy mismatch at {t:g} ns")
            rows.append(dict(t_ns=t, field_sha256=digest, total_J=recorded[i],
                             residual_J=residual, **values))
    return rows


def plot(series, points, output):
    import matplotlib.pyplot as plt

    fig, (a, b) = plt.subplots(2, 1, figsize=(7.5, 6.8), sharex=True, layout="constrained")
    ink = "#18364a"
    for ax in (a, b):
        ax.spines[["top", "right", "left"]].set_visible(False)
        ax.spines["bottom"].set_color("#bac8d1")
        ax.axvspan(0, 5, color="#e4eef6")
        ax.grid(axis="y", color="#dde6ed")
        ax.tick_params(length=0, pad=5, colors=ink)
        ax.set_axisbelow(True)
        ax.set_xlim(0, 40.7)
    a.set_title("A   Displacement along the track", loc="left", color=ink, weight="bold")
    b.set_title("B   Change in defect energy since switch-on", loc="left", color=ink, weight="bold")
    # Keep the step-limited trace in the table for diagnosing preparation bias.
    for key, colour, marker in (("s8b", "#08786f", "o"), ("smaller", "#b74721", "s"),
                                ("extended", "#6a51a3", "^")):
        seed, shell = VARIANTS[key]
        rows = series[key]
        t, d, pin = np.array([[r[k] for k in ("t_ns", "dx_nm", "pin_J")] for r in rows], dtype=float).T
        style = dict(marker=marker, markersize=4, color=colour, lw=2, clip_on=False)
        label = f"{seed} · {7 if shell == 1 else 19} cells"
        a.plot(t, d, label=label, **style)
        b.plot(t, (pin - pin[0]) * 1e21, **style)
    a.scatter(*points.T, marker="D", s=32, facecolors="white", edgecolors=ink,
              label="Song, S8b", zorder=5, clip_on=False)
    a.set_ylabel("Displacement (nm)")
    b.set_ylabel("Energy change (zJ)")
    b.set_xlabel("Time since switch-on (ns)")
    a.legend(frameon=False, loc="upper left", fontsize=9, ncol=2)
    fig.savefig(output, dpi=170)
    plt.close(fig)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path, help="Reports directory containing two-nm/")
    parser.add_argument("--plot", type=Path, help="Write the two-panel figure")
    parser.add_argument("--zarr", type=Path, help="Check all nine 3D fields of one completed trial")
    args = parser.parse_args()
    traces, summary, reference = read_study(args.folder)
    print(json.dumps(summary, indent=2, allow_nan=False))
    if args.plot:
        plot(traces, reference, args.plot)
    if args.zarr:
        study = args.folder / "two-nm"
        checks = json.loads((study / "defects.json").read_bytes())["runs"]
        checks["s8b"] = json.loads((study / "runs.json").read_bytes())["runs"]["s8b"]
        key = next((k for k, v in checks.items() if v["name"] == args.zarr.stem), None)
        if key is None:
            parser.error("Choose the S8b run or one of its three 40 ns controls")
        fresh = check_zarr(args.zarr, key, checks[key]["script_sha256"])
        identical = sum(a["field_sha256"] == b["field_sha256"] for a, b in zip(fresh, traces[key]))
        print(f"{key}: {identical}/9 fields match the published bytes")
        print(json.dumps(fresh, indent=2, allow_nan=False))
