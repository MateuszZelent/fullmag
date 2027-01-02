"""Measure the inner dynamic-demag tolerance of the FEM CPU driven response.

Measurement branch only. Every case is one CLI process, so a failed point
cannot hide another. Results are rewritten after each case.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess
import time

ROOT = Path(__file__).resolve().parents[3]
TOLERANCE_KEYS = (
    "FULLMAG_FMR_DEMAG_RTOL", "FULLMAG_FEM_FREQUENCY_RESPONSE_DEMAG_RTOL",
    "FULLMAG_FMR_DEMAG_MAX_ITERATIONS", "FULLMAG_FEM_FREQUENCY_RESPONSE_DEMAG_MAX_ITERATIONS",
    "FULLMAG_FMR_RESPONSE_RTOL", "FULLMAG_FEM_FREQUENCY_RESPONSE_RTOL",
)


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


SOURCE_LINE = "    equilibrium_source=FMR_EQUILIBRIUM_SOURCE,\n"


def script_text(case, equilibrium=None):
    path = ROOT / case["example"]
    text = path.read_text(encoding="utf-8")
    for old, new in [("body.alpha = 0.02", f"body.alpha = {case['alpha']!r}"), *case.get("replace", [])]:
        if text.count(old) != 1:
            raise ValueError(f"Expected one {old!r} in {path.name}")
        text = text.replace(old, new)
    if case.get("relax_only"):
        text = text.split("study.stages.add_frequency_response(")[0].replace(
            'study.save_response("susceptibility_tensor")\n', "")
        # A single-stage study without outputs stores no state, so add a second stage.
        text += 'study.stages.add_relax(algorithm="projected_gradient_bb", max_steps=50, tolA=RELAX_TOL)\n'
    if equilibrium is not None:
        if text.count(SOURCE_LINE) != 1:
            raise ValueError("Expected one equilibrium source line")
        text = text.replace(SOURCE_LINE, f"    equilibrium_source='artifact',\n    equilibrium_artifact={str(equilibrium)!r},\n")
    return text


def shared_equilibrium(output, source):
    """Final state of the first relaxation stage of an earlier case."""
    states = sorted((output / source / "study.zarr/stages").glob("*relax*/m_final.json"))
    if not states:
        raise ValueError(f"Case {source} left no relaxed state")
    return states[0]


def quantile(values, q):
    return sorted(values)[min(len(values) - 1, int(q * len(values)))] if values else None


def summarize_trace(path):
    groups = {}
    if path.is_file():
        for line in path.read_text().splitlines():
            row = json.loads(line)
            key = (row["tangent"], row["solver_kind"], row["relative_tolerance"], row["max_iterations"])
            groups.setdefault(key, []).append(row)
    answer = []
    for (tangent, kind, rtol, limit), rows in groups.items():
        accepted = [r for r in rows if r["accepted"]]
        iterations = [r["iterations"] for r in accepted]
        residuals = [r["relative_residual"] for r in accepted]
        refused = [i for i, r in enumerate(rows) if not r["accepted"]]
        answer.append({
            "rf_tangent": bool(tangent), "solver_kind": kind, "native_relative_tolerance": rtol,
            "native_max_iterations": limit, "accepted": len(accepted), "rejected": len(refused),
            # A periodic warm start that misses the certificate is retried from zero.
            "rejected_without_accepted_retry": sum(
                i + 1 >= len(rows) or not rows[i + 1]["accepted"] for i in refused),
            "rejected_iterations_max": max((rows[i]["iterations"] for i in refused), default=None),
            "rejected_residual_max": max((rows[i]["relative_residual"] for i in refused), default=None),
            # Accepted counts include the iterations of the rejected warm start before them.
            "iterations_total": sum(iterations), "iterations_median": quantile(iterations, .5),
            "iterations_p99": quantile(iterations, .99), "iterations_max": max(iterations, default=None),
            "residual_median": quantile(residuals, .5), "residual_max": max(residuals, default=None),
        })
    return answer


def compact(value, limit=16):
    """Keep scalars and short lists. Field arrays stay in the run directory."""
    if isinstance(value, dict):
        return {k: compact(v, limit) for k, v in value.items()}
    if isinstance(value, list):
        return [compact(v, limit) for v in value] if len(value) <= limit else f"<{len(value)} values>"
    return value


def run(cli, output, case, timeout):
    work = output / case["name"]
    work.mkdir()
    script = work / "study.py"
    equilibrium = shared_equilibrium(output, case["equilibrium_from"]) if case.get("equilibrium_from") else None
    script.write_text(script_text(case, equilibrium), encoding="utf-8")
    env = {k: v for k, v in os.environ.items() if k not in TOLERANCE_KEYS}
    env.update(case.get("env", {}))
    if equilibrium is not None:
        env["FULLMAG_FMR_EQUILIBRIUM_SOURCE"] = "provided"
    if case.get("inner") is not None:
        env["FULLMAG_FMR_DEMAG_RTOL"] = repr(case["inner"])
    if case.get("outer") is not None:
        env["FULLMAG_FMR_RESPONSE_RTOL"] = repr(case["outer"])
    trace = work / "demag-trace.jsonl"
    env["FULLMAG_MEASURE_DEMAG_TRACE"] = str(trace)
    argv = [str(cli), "--headless", "--backend", "fem", "--device", "cpu", "--json",
            "--workspace-root", str(work / "history"), "--receipt", str(work / "receipt.json"),
            "--existing-output", "error", str(script)]
    started = time.monotonic()
    with (work / "stdout.log").open("wb") as out, (work / "stderr.log").open("wb") as err:
        try:
            code = subprocess.run(argv, cwd=work, env=env, stdout=out, stderr=err, timeout=timeout).returncode
        except subprocess.TimeoutExpired:
            code = "timeout"
    answer = {"case": case, "exit_code": code, "cli_wall_s": time.monotonic() - started,
              "equilibrium_sha256": sha256(equilibrium) if equilibrium else None,
              "inner": summarize_trace(trace)}
    if code != 0:
        answer["stderr_tail"] = (work / "stderr.log").read_text(errors="replace")[-3000:]
    artifacts = script.with_suffix(".zarr") / "artifacts"
    answer["points"] = {}
    for path in sorted(artifacts.glob("response/frequency_points/*.json")):
        answer["points"][path.name] = compact(json.loads(path.read_text()))
    for name in ("response/diagnostics/solver.v1.json", "response/diagnostics.v1.json"):
        path = artifacts / name
        if path.is_file():
            answer[name] = compact(json.loads(path.read_text()))
    answer["files"] = sorted(
        f"{p.relative_to(work)} {p.stat().st_size}" for p in work.rglob("*")
        if p.is_file() and "/c/" not in str(p))[:400]
    answer["hashes"] = {str(p.relative_to(work)): sha256(p) for p in work.rglob("*")
                        if p.is_file() and p.stat().st_size < 2**28
                        and any(s in p.name.lower() for s in ("mesh", "equilibrium", "preflight", "m_final"))}
    return answer


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--report", type=Path, required=True)
    parser.add_argument("--cases", type=Path, required=True)
    args = parser.parse_args()
    plan = json.loads(args.cases.read_text())
    args.output.mkdir()
    cpu = next((l.split(":", 1)[1].strip() for l in Path("/proc/cpuinfo").read_text().splitlines()
                if l.startswith("model name")), platform.processor())
    report = {"cpu": cpu, "threads": os.environ.get("OMP_NUM_THREADS"), "cases": {}}
    deadline = time.monotonic() + plan["budget_s"]
    for case in plan["cases"]:
        left = deadline - time.monotonic()
        if left < 60:
            report["cases"][case["name"]] = {"case": case, "exit_code": "not_started_budget"}
        else:
            try:
                report["cases"][case["name"]] = run(args.cli, args.output, case, min(left, plan["case_timeout_s"]))
            except Exception as error:
                report["cases"][case["name"]] = {"case": case, "exit_code": "harness_error", "error": repr(error)}
        row = report["cases"][case["name"]]
        print("MEASURED", case["name"], row["exit_code"], round(row.get("cli_wall_s", 0), 1),
              json.dumps(row.get("inner")), flush=True)
        args.report.write_text(json.dumps(report, indent=1) + "\n")


if __name__ == "__main__":
    main()
