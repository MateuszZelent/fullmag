"""Independent field, energy and LLG checks for the fixed FeGe validation inputs.

Run with a completed, dense, single-grid CUDA result on an x-periodic track.
Coordinates are in metres, B in tesla. Fullmag's recorded E includes the whole grid.
"""

from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path

import numpy as np
import zarr

from analyze_skyrmion_fege import _energies, _stages, analyze
from prepare_fege_validation import CASES, defect_indices, render

MS, A, D = 384e3, 3.25e-12, 0.583e-3
ALPHA, BETA = 0.0167, 0.1336


def bonds(m, h, field, pinning=0.0, pin_shift=0):
    """Sum each bond once and differentiate with respect to both spins."""
    exchange, dmi = 0.0, 0.0
    effective = np.zeros_like(m)
    effective[2] = field
    for i in range(3):
        j, k = (i + 1) % 3, (i + 2) % 3
        axis = 3 - i  # (component, z, y, x)
        other = np.roll(m, -1, axis=axis)
        if i:
            right = [slice(None)] * 4
            right[axis] = -1
            other[tuple(right)] = m[tuple(right)]
        dm = other - m
        exchange += A * h * np.sum(dm**2)
        dmi -= D * h**2 * np.sum(m[j] * other[k] - m[k] * other[j])
        effective += 2*A / (MS*h**2) * (dm - np.roll(dm, 1, axis=axis))
        for t, r, sign in ((j, k, 1), (k, j, -1)):
            plus = other[r].copy()
            minus = np.roll(m[r], 1, axis=axis - 1)
            if i:
                edge = [slice(None)] * 3
                edge[axis - 1] = -1
                plus[tuple(edge)] = 0
                edge[axis - 1] = 0
                minus[tuple(edge)] = 0
            effective[t] += sign * D / (MS*h) * (plus - minus)
    zeeman = -MS * field * h**3 * m[2].sum()
    anisotropy = 0.0
    if pinning:
        if m.shape not in ((3, 30, 20, 200), (3, 75, 50, 100)):
            raise ValueError("Wrong grid for pinning")
        indices = defect_indices(round(h * 1e9), pin_shift)
        mz = m[2].ravel()[indices]
        anisotropy = pinning * h**3 * (mz @ mz)
        effective[2].flat[indices] -= 2 * pinning / MS * mz
    return exchange + dmi + zeeman + anisotropy, effective


def gilbert(m, effective, h, current):
    """Solve the implicit Gilbert equation, with the Song Eq. 2 spin velocity."""
    # For electron drift -u along x the transport term is +u d_x m.
    drift = 0.7 * 9.2740091523e-24 / (1.60217646e-19 * MS) * current
    advect = drift * (np.roll(m, -1, 3) - np.roll(m, 1, 3)) / (2 * h)
    advect -= m * np.sum(m * advect, axis=0)
    rhs = -221100 / (4e-7 * np.pi) * np.cross(m, effective, axis=0)
    rhs += advect - BETA * np.cross(m, advect, axis=0)
    return (rhs + ALPHA * np.cross(m, rhs, axis=0)) / (1 + ALPHA**2)


def shape(m, h):
    """Volume-weighted core position and Thiele integrals, independent of solid angles."""
    nx = m.shape[-1]
    weight = np.maximum(0, -m[2])
    if not np.all(weight.sum((1, 2)) > 0):
        raise ValueError("Missing reversed core")
    u = np.exp(2j * np.pi * (np.arange(nx) + 0.5) / nx)
    centre = np.angle(weight.sum((0, 1)) @ u) / (2*np.pi) % 1
    dx = (np.roll(m, -1, 3) - np.roll(m, 1, 3)) / 2
    dy = np.gradient(m, axis=2)
    gyro = (m * np.cross(dx, dy, axis=0)).sum()
    dissipation = (dx**2).sum()
    return {
        "core_x_mod_nm": centre * nx * h * 1e9,
        "core_y_nm": weight.sum((0, 2)) @ (np.arange(m.shape[2]) + 0.5) / weight.sum() * h * 1e9,
        "G_over_alpha_Dxx": abs(gyro) / (ALPHA * dissipation),
    }


def audit(root: Path, field: float, *, pinning=0.0, probe=False, pin_shift=0):
    stages = _stages(root)
    results = []
    for name in ("pulse", "free"):
        stage = stages[name]
        owner = stage.parents[2]
        manifest = json.loads((owner / "fullmag-run.json").read_text())
        resolved = manifest["resolved"]
        if manifest["status"] != "completed" or any(
            resolved.get(k) != v for k, v in
            dict(backend="fdm", device="gpu", precision="double", mode="strict").items()
        ):
            raise ValueError("Expected complete, strict FDM GPU FP64 execution")
        layout = json.loads((owner / "solver/m_final.json").read_text())["layout"]
        nx, ny, nz = layout["grid_cells"]
        h, hy, hz = layout["cell_size"]
        array = zarr.open_array(str(stage / "fields/m"), mode="r")
        if (h != hy or h != hz or layout["active_cell_count"] != nx*ny*nz or
                array.attrs["storage_layout"] != "soa_component_major"):
            raise ValueError("Expected a dense cubic-cell grid in SoA layout")
        times = np.asarray(array.attrs["time_s"])
        energies = _energies(stage, times)
        for i in ([0, -1] if name == "pulse" or probe else [-1]):
            m = array[i].reshape(3, nz, ny, nx)
            energy, effective = bonds(m, h, field, pinning, pin_shift)
            torque = np.linalg.norm(np.cross(m, effective, axis=0), axis=0)
            row = dict(stage=name, sample=i, energy_error_J=energy - energies[i],
                       max_torque_T=torque.max(), **shape(m, h))
            if probe and i == 0:
                dt = times[-1] - times[0]
                if not np.isclose(dt, 1e-14, rtol=1e-6, atol=1e-22):
                    raise ValueError("Expected the two-step 10 fs probe")
                end = array[-1].reshape(m.shape)
                midpoint = (m + end) / 2
                midpoint /= np.linalg.norm(midpoint, axis=0)
                _, b_mid = bonds(midpoint, h, field)
                expected = gilbert(midpoint, b_mid, h, 8.69e10 if name == "pulse" else 0)
                actual = (end - m) / dt
                row["rhs_relative_L2"] = np.linalg.norm(actual - expected) / np.linalg.norm(expected)
            results.append(row)
    return results


def drift_check(root, spec):
    """Check the pre-pulse trajectory on exactly the state used for the drive."""
    pulse = _stages(root)["pulse"]
    drift, = pulse.parents[3].glob("*/main.zarr/stages/*_drift")
    if json.loads((drift / "manifest.json").read_text())["complete"] is not True:
        raise ValueError("Incomplete zero-current control")
    a = zarr.open_array(str(drift / "fields/m"), mode="r")
    first = zarr.open_array(str(pulse / "fields/m"), mode="r")[0]
    if not np.allclose(a[-1], first, atol=1e-6, rtol=0):
        raise ValueError("Discontinuous handoff from drift to pulse")
    position = []
    for i in range(len(a)):
        m = a[i].reshape(3, 75, 50, 100)
        if i == 0:
            _, b = bonds(m, 2e-9, spec["field"], spec["pinning"], spec["pin_shift"])
            torque = np.linalg.norm(np.cross(m, b, axis=0), axis=0).max()
        centre = shape(m, 2e-9)
        position.append([centre["core_x_mod_nm"], centre["core_y_nm"]])
    return {"initial_torque_T": torque, "time_s": list(a.attrs["time_s"]),
            "core_xy_nm": position,
            "max_drift_nm": np.linalg.norm(np.asarray(position) - position[0], axis=1).max()}


def export_run(root, folder, results):
    """Rebuild the per-run evidence and Analysis JSON in a new comparison folder."""
    key = root.stem
    spec = CASES[key]
    script = root.with_suffix(".py")
    source = script.read_bytes()
    if source != render(key, **spec).encode():
        raise ValueError(f"{script} differs from the frozen input")
    owner = _stages(root)["pulse"].parents[2]
    data = json.loads((owner / "fullmag-run.json").read_text())
    entry = dict(run_id=owner.parent.name, script_sha256=hashlib.sha256(source).hexdigest(),
                 requested=data["requested"], resolved=data["resolved"], inputs=spec, fields=results,
                 relaxation_pass=bool(results[0]["max_torque_T"] <= 1e-5))
    if spec.get("pin_shift"):
        entry["drift"] = drift_check(root, spec)
        entry["relaxation_pass"] = bool(entry["drift"]["initial_torque_T"] <= 1e-5)
    folder.mkdir(parents=True, exist_ok=True)
    index = folder / "validation.json"
    runs = json.loads(index.read_text()) if index.exists() else {}
    if key in runs:
        raise FileExistsError(f"Already recorded {key} in {index}")
    if not spec.get("probe"):
        report = analyze(root, unwrap_x=spec["length_nm"] == 200)
        encoded = (json.dumps(report, indent=2, allow_nan=False) + "\n").encode()
        entry["report_sha256"] = hashlib.sha256(encoded).hexdigest()
    runs[key] = entry
    payload = json.dumps(runs, indent=2, sort_keys=True, allow_nan=False) + "\n"
    if not spec.get("probe"):
        report_path = folder / f"{key}.skyrmion.json"
        if not report_path.exists():
            with report_path.open("xb") as stream:
                stream.write(encoded)
        elif report_path.read_bytes() != encoded:
            raise FileExistsError(f"Different report already exists at {report_path}")
    index.write_text(payload, encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("result", type=Path)
    parser.add_argument("--export", type=Path, help="record a generated case in a comparison folder")
    args = parser.parse_args()
    key = args.result.stem
    specs = {**CASES, "exp2": {"field": 0.234}, "recovery5": {"field": 0.150}}
    spec = specs[key]
    rows = audit(args.result, spec["field"], pinning=spec.get("pinning", 0.0),
                 probe=spec.get("probe", False), pin_shift=spec.get("pin_shift", 0))
    if args.export:
        if key not in CASES:
            parser.error("--export requires an input from prepare_fege_validation.py")
        export_run(args.result, args.export, rows)
    print(json.dumps(rows, indent=2, allow_nan=False))
