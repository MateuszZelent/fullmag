"""FDM Bloch analysis of a converged, masked, XY-periodic Fullmag film."""

from __future__ import annotations

import json
import os
from pathlib import Path
import sys
import time

import numpy as np
from scipy import fft
from scipy.optimize import linear_sum_assignment
from threadpoolctl import threadpool_limits

from .equilibrium import read_equilibrium
from .kernel import BlochTensor
from .operator import BlochOperator, solve_modes

__all__ = ["solve"]


def _path(shape, step, route, intervals):
    _, ny, nx = shape
    x, y = np.pi/(nx*step), np.pi/(ny*step)
    vertices = {"G": (0., 0.), "X": (x, 0.), "M": (x, y), "Y": (0., y)}
    yield "Γ", vertices["G"]
    for a, b in zip(route, route[1:]):
        for j in range(1, intervals+1):
            if j == intervals:
                yield "Γ" if b == "G" else b, vertices[b]
            else:
                yield "", tuple(((intervals-j)*v + j*w)/intervals for v, w in zip(vertices[a], vertices[b]))


def track_branches(previous, current, ids, index):
    """Maximum-weight one-to-one assignment of periodic, normalized envelopes."""
    old = previous.reshape(len(previous), -1)
    new = current.reshape(len(current), -1)
    scores = np.clip(abs(old.conj() @ new.T)**2, 0., 1.)
    rows, cols = linear_sum_assignment(scores, maximize=True)
    branches = [f"b{index}-{j}" for j in range(len(new))]
    overlaps = np.zeros(len(new))
    for a, c in zip(rows, cols):
        overlaps[c] = scores[a, c]
        if overlaps[c] >= 0.25:
            branches[c] = ids[a]
    return branches, overlaps


def _progress(label):
    print("[fullmag-progress] json:" + json.dumps(dict(progress_label=label, message=label)),
          file=sys.stderr, flush=True)


def _manifest(path, data):
    with path.open("x", encoding="utf-8") as stream:
        json.dump(data, stream, ensure_ascii=False, indent=2, allow_nan=False)
        stream.write("\n")


def solve(path: str | Path, destination: str | Path, *, route: str = "GXMYG",
          intervals: int = 2, count: int = 4) -> dict:
    """Compute conservative Bloch modes on CPU in FP64. Return the band manifest.

    The output directory must be new or empty. The physical vector at sample
    i and mode j is stored in mode-i-j.bin as little-endian complex128 with
    array shape (nz, ny, nx, 3). The time convention is exp(+i omega t).
    """
    runs_root = os.environ.get("FULLMAG_RUNS_ROOT")
    store = Path(runs_root) / "session-store" / "runs" if runs_root else None
    return _solve(path, destination, route, intervals, count, store)


def _solve(path, destination, route, intervals, count, store_runs):
    if route not in ("G", "GX", "GY", "GXMG", "GXMYG"):
        raise ValueError("Unknown Bloch path")
    if (type(intervals) is not int or not 1 <= intervals <= 16 or type(count) is not int
            or not 1 <= count <= 32 or ((len(route)-1)*intervals+1)*count > 256):
        raise ValueError("Expected 1–16 intervals, 1–32 bands and at most 256 saved vectors")
    started = time.monotonic()
    dest = Path(destination)
    if dest.exists() and (not dest.is_dir() or any(dest.iterdir())):
        raise FileExistsError("Choose a new or empty Bloch output directory")
    _progress("Checking the FDM relaxation")
    m0, mask, step, bias, ms, aex, gamma, images, provenance = read_equilibrium(path, store_runs)
    samples = list(_path(mask.shape, step, route, intervals))
    waves = list(dict.fromkeys(k for _, k in samples))
    tensor = BlochTensor(mask.shape, step, images, waves)
    result = dict(grid=list(reversed(mask.shape)), cell_m=[step]*3, source_hash=provenance["source_hash"],
                  max_residual=0., samples=[])
    with threadpool_limits(limits=1), fft.set_workers(1):
        _progress("Building the Bloch demagnetizing tensors")
        op = BlochOperator(m0, mask, step, bias, ms, aex, tensor)
        mean = op.m.mean(axis=1)
        if np.linalg.norm(mean) < 1e-10:
            raise ValueError("Spatial mode projection requires a nonzero mean magnetization")
        result["m0_dir"] = (mean / np.linalg.norm(mean)).tolist()
        previous, branches = None, []
        _, y, x = np.nonzero(mask)
        dest.mkdir(parents=True, exist_ok=True)
        for i, (label, k) in enumerate(samples):
            _progress(f"Bloch point {i+1}/{len(samples)} {label} · {count} modes · CPU FP64")
            if i == 0:
                first = solve_modes(op, gamma, count)
                frequencies, modes, residuals = first
            elif k == (0., 0.):
                frequencies, modes, residuals = first
            else:
                op.at(waves.index(k))
                frequencies, modes, residuals = solve_modes(op, gamma, count)
            if previous is None:
                branches = [str(j) for j in range(count)]
                scores = np.ones(count)
            else:
                branches, scores = track_branches(previous, modes, branches, i)
            previous = modes
            # Reference the physical phase to the center of the unit cell.
            phase = np.exp(-1j*step*(k[0]*(x+.5-mask.shape[2]/2) + k[1]*(y+.5-mask.shape[1]/2)))
            points = []
            grid = np.zeros((*mask.shape, 3), dtype="<c16")
            for j, freq in enumerate(frequencies):
                grid[mask] = modes[j] * phase[:, None]
                with (dest / f"mode-{i}-{j}.bin").open("xb") as stream:
                    grid.tofile(stream)
                points.append(dict(mode_index=j, branch_id=branches[j], frequency_hz=float(freq),
                                   residual=float(residuals[j]), overlap=float(scores[j]),
                                   quantity_id=f"bloch-{i}-{j}"))
            result["samples"].append(dict(sample_index=i, sample_id=f"k{i}", label=label,
                                           k_vector_rad_per_m=[float(k[0]), float(k[1]), 0.], modes=points))
            result["max_residual"] = max(result["max_residual"], float(np.max(residuals)))
    provenance.update(
        method="masked-bloch-ll-v1", analysis_requested="cpu", analysis_executed="cpu",
        analysis_precision="double", time_convention="exp(+i omega t - i k.r)",
        route=route, intervals=intervals, count=count, overlap_threshold=0.25,
        max_torque_t=op.torque, runtime_s=time.monotonic()-started,
    )
    _manifest(dest / "provenance.json", provenance)
    _manifest(dest / "manifest.json", result)
    return result
