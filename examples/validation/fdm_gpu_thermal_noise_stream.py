#!/usr/bin/env python3
"""Accumulated-impulse statistics of the single-grid FDM GPU Brown noise.

Run inside the managed Docker DEV backend container:

    python3 examples/validation/fdm_gpu_thermal_noise_stream.py

One-step variance and Boltzmann equipartition do not detect random streams that
overlap between accepted steps. This check integrates uncoupled macrospins for
many steps on the executed CUDA lane. The fluctuation-dissipation theorem
requires the accumulated transverse displacement to be isotropic, uncorrelated
and free of drift (docs/physics/0406-thermal-noise.md, section 2).

The exit status is nonzero when any statistic leaves its acceptance interval.
"""

from __future__ import annotations

import argparse
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from typing import Any

import numpy as np

_REPO_PY_SRC = Path(__file__).resolve().parents[2] / "packages/fullmag-py/src"
if _REPO_PY_SRC.is_dir():
    sys.path.insert(0, str(_REPO_PY_SRC))

import fullmag as fm  # noqa: E402

MU0 = 4.0e-7 * math.pi
BOLTZMANN = 1.380649e-23

SIDE = 64
CELL = 4.0e-9
THICKNESS = 5.0e-9
SATURATION = 8.0e5
DAMPING = 0.1
TEMPERATURE = 300.0
DT = 1.0e-14
STEPS = 200
STANDARD_ERRORS = 5.0
# Relative allowance for terms beyond lowest order in the diffusion angle.
FINITE_ANGLE_ALLOWANCE = 0.02


def find_cli_binary() -> str:
    for candidate in (
        os.environ.get("FULLMAG_BIN"),
        "/opt/fullmag/package/bin/fullmag-bin",
        shutil.which("fullmag-bin"),
    ):
        if candidate and Path(candidate).is_file():
            return str(candidate)
    raise RuntimeError("fullmag-bin not found; run inside the Docker DEV backend container")


def macrospin_ir(precision: str, axis: int, seed: int) -> dict[str, Any]:
    fm.reset()
    study = fm.study(f"thermal_stream_{precision}_{axis}")
    study.engine("fdm")
    study.device("gpu", precision=precision)
    study.mode("strict")
    study.cell(CELL, CELL, THICKNESS)
    film = study.geometry(fm.Box(SIDE * CELL, SIDE * CELL, THICKNESS), name="film")
    film.Ms = SATURATION
    film.Aex = 1.3e-11
    film.alpha = DAMPING
    film.m = fm.texture.uniform(*(1.0 if axis == k else 0.0 for k in range(3)))
    study.disable_demag()
    # The planner requires one deterministic term; a zero field couples nothing.
    study.b_ext(0.0, 0.0, 0.0)
    study.thermal_noise(temperature=TEMPERATURE, seed=seed)
    study.solver(integrator="heun", fix_dt=DT)
    study.stages.add_run(STEPS * DT)
    ir = study.to_ir(stage_index=0, include_geometry_assets=False)
    # The builder always adds exchange; the statistics need uncoupled cells.
    ir["energy_terms"] = [t for t in ir["energy_terms"] if t["kind"] != "exchange"]
    kinds = sorted(term["kind"] for term in ir["energy_terms"])
    if kinds != ["thermal_noise", "zeeman"]:
        raise RuntimeError(f"cells must be uncoupled, got energy terms {kinds}")
    return ir


def run(ir: dict[str, Any], directory: Path) -> tuple[np.ndarray, dict[str, Any]]:
    directory.mkdir(parents=True)
    problem = directory / "problem.json"
    output = directory / "out"
    problem.write_text(json.dumps(ir), encoding="utf-8")
    process = subprocess.run(
        [find_cli_binary(), "run-problem-json-direct", str(problem),
         "--until", f"{STEPS * DT:.12e}", "--output-dir", str(output)],
        capture_output=True, text=True, check=False,
    )
    if process.returncode != 0:
        raise RuntimeError(f"run failed ({process.returncode}):\n{process.stderr}\n{process.stdout}")
    metadata = json.loads((output / "metadata.json").read_text(encoding="utf-8"))
    final = json.loads((output / "m_final.json").read_text(encoding="utf-8"))
    return np.asarray(final["values"], dtype=float).reshape(-1, 3), metadata


def device_name(metadata: dict[str, Any]) -> str:
    provenance = metadata.get("execution_provenance") or {}
    if "cuda" not in str(provenance.get("execution_engine", "")).lower():
        raise RuntimeError(f"the CUDA lane did not execute: {provenance.get('execution_engine')}")
    return str(provenance.get("device_name", "unknown"))


def evaluate(magnetization: np.ndarray, axis: int, gamma: float) -> dict[str, Any]:
    cells = magnetization.shape[0]
    transverse = np.delete(magnetization, axis, axis=1)
    moment = SATURATION * CELL * CELL * THICKNESS
    expected = (2.0 * DAMPING * gamma * BOLTZMANN * TEMPERATURE * STEPS * DT
                / ((1.0 + DAMPING**2) * MU0 * moment))
    ratios = transverse.var(axis=0, ddof=1) / expected
    correlation = float(np.corrcoef(transverse.T)[0, 1])
    drift = transverse.mean(axis=0) / math.sqrt(expected / cells)
    variance_limit = STANDARD_ERRORS * math.sqrt(2.0 / cells) + FINITE_ANGLE_ALLOWANCE
    correlation_limit = STANDARD_ERRORS / math.sqrt(cells)
    return {
        "cells": cells,
        "variance_over_fdt": ratios.tolist(),
        "correlation": correlation,
        "drift_standard_errors": drift.tolist(),
        "limits": {"variance": variance_limit, "correlation": correlation_limit,
                   "drift": STANDARD_ERRORS},
        "pass": bool(np.all(np.abs(ratios - 1.0) <= variance_limit)
                     and abs(correlation) <= correlation_limit
                     and np.all(np.abs(drift) <= STANDARD_ERRORS)),
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--json", type=Path, help="write the measured statistics here")
    arguments = parser.parse_args()
    report: dict[str, Any] = {"steps": STEPS, "dt_s": DT, "temperature_k": TEMPERATURE, "cases": {}}
    with tempfile.TemporaryDirectory(prefix="fullmag_thermal_stream_") as temporary:
        root = Path(temporary)
        for precision in ("double", "single"):
            for axis, name in enumerate("xyz"):
                ir = macrospin_ir(precision, axis, seed=271828 + axis)
                gamma = float(ir["study"]["dynamics"]["gyromagnetic_ratio"])
                m, metadata = run(ir, root / f"{precision}_{name}")
                report["device"] = device_name(metadata)
                result = evaluate(m, axis, gamma)
                report["cases"][f"{precision}_m_along_{name}"] = result
                ratios = result["variance_over_fdt"]
                drift = result["drift_standard_errors"]
                print(f"{'PASS' if result['pass'] else 'FAIL'} {precision:6s} m||{name}: "
                      f"var/FDT=({ratios[0]:.3f}, {ratios[1]:.3f}) "
                      f"corr={result['correlation']:+.3f} "
                      f"drift/SE=({drift[0]:+.1f}, {drift[1]:+.1f})", flush=True)
        replay = macrospin_ir("double", 2, seed=97)
        first, _ = run(replay, root / "replay_a")
        second, _ = run(replay, root / "replay_b")
        other, _ = run(macrospin_ir("double", 2, seed=98), root / "replay_c")
        report["replay_exact"] = bool(np.array_equal(first, second))
        report["seed_sensitive"] = not np.array_equal(first, other)
        print(f"{'PASS' if report['replay_exact'] else 'FAIL'} fixed-seed replay is bit-exact")
        print(f"{'PASS' if report['seed_sensitive'] else 'FAIL'} another seed changes the trajectory")
    report["pass"] = (report["replay_exact"] and report["seed_sensitive"]
                      and all(case["pass"] for case in report["cases"].values()))
    print(f"device: {report['device']}")
    print("PASS" if report["pass"] else "FAIL")
    if arguments.json:
        arguments.json.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    return 0 if report["pass"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
