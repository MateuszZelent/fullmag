#!/usr/bin/env python3
"""Stoner-Wohlfarth check of the hysteresis supervisor's stability certificate.

Run inside the managed Docker DEV backend container:

    python3 examples/validation/hysteresis_stability_certificate.py

A periodic uniaxial film with mu0 H_K = 100 mT is swept along its easy and hard
axis at T = 0 with supervisor="auto". Theory gives the smallest eigenvalue of the
energy Hessian of the uniform states: H_K - |H| for the anti-aligned easy-axis
state and |H| - H_K for the aligned hard-axis state. The film must therefore
switch at |H| = H_K for every seed, and no saddle may be certified as a minimum
(docs/physics/0935-hysteresis-supervisor-and-nucleation-control.md, Mode 1).

The exit status is nonzero when any check fails.
"""

from __future__ import annotations

import argparse
import itertools
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from typing import Any

_REPO_PY_SRC = Path(__file__).resolve().parents[2] / "packages/fullmag-py/src"
if _REPO_PY_SRC.is_dir():
    sys.path.insert(0, str(_REPO_PY_SRC))

import fullmag as fm  # noqa: E402

MU0 = 4.0e-7 * math.pi
SATURATION = 8.0e5
KU1 = 4.0e4
H_K_MT = 2.0e3 * KU1 / SATURATION
CELL = 4.0e-9
THICKNESS = 5.0e-9
SIDE = 40
STEP_MT = 10.0
LAMBDA_TOLERANCE_MT = 1.0e-3
FIELD_ROUNDOFF_MT = 1.0e-6


def find_cli_binary() -> str:
    for candidate in (
        os.environ.get("FULLMAG_BIN"),
        "/opt/fullmag/package/bin/fullmag-bin",
        shutil.which("fullmag-bin"),
    ):
        if candidate and Path(candidate).is_file():
            return str(candidate)
    raise RuntimeError("fullmag-bin not found; run inside the Docker DEV backend container")


def film_ir(device: str, axis: str, seed: int, side: int, step_mT: float,
            demag: bool = True, precision: str = "double") -> dict[str, Any]:
    fm.reset()
    study = fm.study(f"stability_{device}_{axis}_{seed}_{side}")
    study.engine("fdm")
    study.device(device, precision=precision)
    study.mode("strict")
    study.cell(CELL, CELL, THICKNESS)
    film = study.geometry(fm.Box(side * CELL, side * CELL, THICKNESS), name="film")
    film.Ms = SATURATION
    film.Aex = 13.0e-12
    film.Ku1 = KU1
    film.anisU = (1.0, 0.0, 0.0)
    film.alpha = 0.5
    film.m = fm.texture.uniform(*((1.0, 0.0, 0.0) if axis == "easy" else (0.0, 1.0, 0.0)))
    study.exchange()
    if demag:
        study.demag()
        study.pbc(x=True, y=True, demag="truncated_images", images=(8, 8, 0))
    else:
        study.disable_demag()
        # FP32 CUDA has no periodic exchange; without demag the open film is equivalent.
        if precision == "double":
            study.pbc(x=True, y=True)
    settle = fm.SettleTree(
        default=fm.MinimizeStep(
            method="projected_gradient_bb",
            torque_tolerance=50.0,
            energy_tolerance=1.0e-28,
            max_steps=1500,
            on_non_convergence="run_next_algorithm",
        ),
        branches=(
            fm.SettleBranch(
                when="non_converged",
                run=fm.RelaxStep(
                    method="llg_overdamped",
                    alpha=1.0,
                    torque_tolerance=50.0,
                    max_steps=1500,
                    timestep_s=2.0e-13,
                    on_non_convergence="continue_with_warning",
                ),
            ),
        ),
    )
    study.stages.add_hysteresis_sweep(
        field_min_mT=-160.0,
        field_max_mT=160.0,
        field_step_mT=step_mT,
        orientation=fm.FieldOrientation.preset("in_plane_x" if axis == "easy" else "in_plane_y"),
        measurement_axis=fm.MeasurementAxis.field_axis(),
        branch_mode="major_loop",
        initial_protocol="positive_saturation",
        settle_pipeline=settle,
        supervisor=fm.HysteresisSupervisor(
            mode="auto",
            perturbation_probe=fm.SaddleProbe(policy="auto", seed=seed),
        ),
    )
    return study.to_ir(stage_index=0, include_geometry_assets=False)


def run(ir: dict[str, Any], directory: Path, device: str) -> dict[str, Any]:
    directory.mkdir(parents=True)
    problem = directory / "problem.json"
    output = directory / "out"
    problem.write_text(json.dumps(ir), encoding="utf-8")
    process = subprocess.run(
        [find_cli_binary(), "run-problem-json-direct", str(problem),
         "--until", "1.0e-9", "--output-dir", str(output)],
        capture_output=True, text=True, check=False,
    )
    if process.returncode != 0:
        raise RuntimeError(f"run failed ({process.returncode}):\n{process.stderr}\n{process.stdout}")

    def artifact(name: str) -> Any:
        return json.loads((output / name).read_text(encoding="utf-8"))

    provenance = artifact("hysteresis_execution_provenance.json")
    engine = str(provenance.get("execution_engine", ""))
    if ("cuda" in engine.lower()) != (device == "gpu"):
        raise RuntimeError(f"requested {device}, executed {engine!r}")
    return {
        "engine": engine,
        "device_name": provenance.get("device_name"),
        "points": artifact("hysteresis_points.json"),
        "events": artifact("hysteresis_supervisor_log.json")["events"],
        "summary": artifact("hysteresis_supervisor_summary.json"),
    }


def eigenvalue_errors(events: list[dict[str, Any]], axis: str) -> list[tuple[float, float, str]]:
    """(field, measured minus Stoner-Wohlfarth eigenvalue [mT], verdict) of every test."""
    rows = []
    for event in events:
        measured = event["metrics"].get("lambda_min_apm")
        if measured is None:
            continue
        field = abs(event["field_mT"])
        expected = H_K_MT - field if axis == "easy" else field - H_K_MT
        rows.append((event["field_mT"], 1.0e3 * MU0 * measured - expected,
                     event["metrics"]["stability_verdict"]))
    return rows


def certificate_checks(result: dict[str, Any], axis: str) -> dict[str, bool]:
    tests = eigenvalue_errors(result["events"], axis)
    certified = [abs(e["field_mT"]) for e in result["events"]
                 if e["outcome"] == "minimum_certified"]
    if axis == "easy":
        no_saddle_certified = all(field < H_K_MT for field in certified)
    else:
        no_saddle_certified = all(field > H_K_MT for field in certified)
    return {
        "stability test ran": bool(tests) and result["summary"]["stability_tests"] > 0,
        "eigenvalues match theory": all(abs(error) <= LAMBDA_TOLERANCE_MT
                                        for _, error, verdict in tests if verdict != "saddle"),
        "true minima are certified": bool(certified),
        "no saddle is certified": no_saddle_certified,
        "every saddle is escaped": not any(e["outcome"] == "saddle_not_escaped"
                                           for e in result["events"]),
    }


def switching_brackets(points: list[dict[str, Any]]) -> list[tuple[float, float]]:
    """Last field before and first field after each reversal of the parallel moment."""
    return [
        (a["field_value_mT"], b["field_value_mT"])
        for a, b in zip(points, points[1:])
        if a["m_parallel"] * b["m_parallel"] < 0.0
        and abs(a["m_parallel"]) > 0.5 and abs(b["m_parallel"]) > 0.5
    ]


def check_easy_axis(result: dict[str, Any]) -> tuple[dict[str, bool], dict[str, Any]]:
    brackets = switching_brackets(result["points"])
    checks = certificate_checks(result, "easy")
    checks["one reversal per branch"] = (
        len(brackets) == 2 and brackets[0][1] < 0.0 < brackets[1][1])
    checks["H_K lies in the last field step"] = bool(brackets) and all(
        abs(before) <= H_K_MT + FIELD_ROUNDOFF_MT
        and abs(after) >= H_K_MT - FIELD_ROUNDOFF_MT
        for before, after in brackets)
    checks["Hc+ equals |Hc-|"] = len(brackets) == 2 and math.isclose(
        abs(brackets[0][1]), abs(brackets[1][1]), abs_tol=FIELD_ROUNDOFF_MT)
    return checks, {"switching_brackets_mT": brackets}


def check_hard_axis(result: dict[str, Any]) -> tuple[dict[str, bool], dict[str, Any]]:
    # A settle that ran out of steps is reported as such by the runner and says
    # nothing about the certificate, so it is counted instead of compared.
    settled = [p for p in result["points"] if p["settle_status"] != "non_converged"]
    deviation = max(
        abs(p["m_parallel"] - max(-1.0, min(1.0, p["field_value_mT"] / H_K_MT)))
        for p in settled)
    checks = certificate_checks(result, "hard")
    checks["m_y = H / H_K"] = deviation <= 0.01
    return checks, {"largest_m_y_deviation": deviation,
                    "non_converged_points": len(result["points"]) - len(settled)}


def check_lane_without_test(result: dict[str, Any]) -> tuple[dict[str, bool], dict[str, Any]]:
    """An FP32 lane may search for escapes but must not certify or kick."""
    summary = result["summary"]
    outcomes = sorted({e["outcome"] for e in result["events"] if e["detector"] == "saddle_lock_in"})
    return {
        "lane reports why it has no stability test":
            not summary["stability_test_qualified"]
            and bool(summary.get("stability_test_unavailable_reason")),
        "probes ran": summary["saddle_probes"] > 0,
        "nothing is certified": summary["minima_certified"] == 0
            and "minimum_certified" not in outcomes,
        "no thermal kick": summary["thermal_kicks"] == 0,
    }, {"outcomes": outcomes}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--device", choices=("gpu", "cpu", "both"), default="gpu")
    parser.add_argument("--seeds", type=int, nargs="+", default=[1337, 1, 2])
    parser.add_argument("--sides", type=int, nargs="+", default=[SIDE],
                        help="cells along x and y; the switching field must not depend on them")
    parser.add_argument("--steps-mT", type=float, nargs="+", default=[STEP_MT],
                        help="initial field steps; 10 mT visits H_K exactly, 7 mT does not")
    parser.add_argument("--no-demag", action="store_true",
                        help="drop the demagnetizing field, which does not change H_K; "
                             "makes the complete CPU loops affordable")
    parser.add_argument("--json", type=Path, help="write the measured values here")
    parser.add_argument("--keep", type=Path, help="keep the run directories here")
    arguments = parser.parse_args()
    devices = ("gpu", "cpu") if arguments.device == "both" else (arguments.device,)
    report: dict[str, Any] = {"H_K_mT": H_K_MT, "demag": not arguments.no_demag, "cases": {}}
    with tempfile.TemporaryDirectory(prefix="fullmag_stability_") as temporary:
        root = arguments.keep or Path(temporary)
        cases = itertools.product(devices, arguments.sides, arguments.steps_mT,
                                  (("easy", check_easy_axis), ("hard", check_hard_axis)),
                                  arguments.seeds)
        for device, side, step, (axis, check), seed in cases:
            name = f"{device}_{axis}_{side * CELL * 1e9:.0f}nm_step{step:g}_seed{seed}"
            ir = film_ir(device, axis, seed, side, step, not arguments.no_demag)
            result = run(ir, root / name, device)
            checks, measured = check(result)
            summary = result["summary"]
            report["cases"][name] = {
                "engine": result["engine"],
                "device_name": result["device_name"],
                "checks": checks,
                **measured,
                "stability_tests": [
                    {"field_mT": field, "lambda_error_mT": error, "verdict": verdict}
                    for field, error, verdict in eigenvalue_errors(result["events"], axis)],
                "summary": summary,
            }
            failed = [label for label, passed in checks.items() if not passed]
            print(f"{'FAIL' if failed else 'PASS'} {name}: {measured} "
                  f"tests={summary['stability_tests']} certified={summary['minima_certified']} "
                  f"escapes={summary['saddle_escapes']} kicks={summary['thermal_kicks']}"
                  + (f" failed: {failed}" if failed else ""), flush=True)
        if "gpu" in devices:
            name = "gpu_single_precision"
            result = run(film_ir("gpu", "easy", arguments.seeds[0], SIDE, STEP_MT,
                                 demag=False, precision="single"), root / name, "gpu")
            checks, measured = check_lane_without_test(result)
            report["cases"][name] = {"engine": result["engine"], "checks": checks, **measured,
                                     "summary": result["summary"]}
            print(f"{'PASS' if all(checks.values()) else 'FAIL'} {name}: {measured} {checks}",
                  flush=True)
    report["pass"] = all(all(case["checks"].values()) for case in report["cases"].values())
    print("PASS" if report["pass"] else "FAIL")
    if arguments.json:
        arguments.json.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    return 0 if report["pass"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
