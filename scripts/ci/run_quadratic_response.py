"""Exercise five pinned inputs in the managed FEM CPU source contract only."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import traceback

from quadratic_fixture import file_hash, prepare
from smoke_release_solver import check_worker_exit


def verify_run(script, provenance, report, root):
    run = json.loads((root / "fullmag-run.json").read_text(encoding="utf-8"))
    script_hash = provenance["script_sha256"]
    if (run["status"] != "completed" or run["exit_code"] != 0
            or run["source"]["sha256"] != script_hash or file_hash(script) != script_hash
            or not run["run_id"] or report["ids"]["run_id"] != run["run_id"]
            or not report["results"]["next_to_script"]):
        raise ValueError("Script, run and CLI receipt disagree")
    for resolved in (run["resolved"], report["resolved"]):
        if (resolved["backend"] != "fem" or resolved["device"] != "cpu"
                or resolved["precision"] != "double" or resolved["mode"] != "strict"
                or resolved["engine_id"] != "fem_cpu_native" or resolved["fallback"]):
            raise ValueError("Expected strict double-precision native FEM CPU without fallback")
    return run["run_id"]


def check_two_level(data):
    if (data["requested_solver_preconditioner"] != "bernstein_two_level"
            or data["resolved_solver_preconditioner"] != "bernstein_p2_p1_gs_right"
            or data["preconditioning_side"] != "right"
            or data["krylov_preconditioner_applied"] is not True
            or data["krylov_preconditioner_setup_status"] != "ok"
            or data["right_preconditioner_apply_count"] <= 0
            or data["bernstein_coarse_vertices"] != 16
            or data["bernstein_active_edges"] != 47):
        raise ValueError("Missing or stale two-level execution evidence for the 63-dof shell")
    return data["right_preconditioner_apply_count"]


def run_case(cli, output, case, order, two_level):
    from validate_quadratic_response import validate_native

    script, source = prepare(output, case, order, two_level=two_level)
    work = script.parent
    receipt = work / "receipt.json"
    root = script.with_suffix(".zarr")
    process = subprocess.run([
        cli, "--headless", "--backend", "fem", "--device", "cpu", "--json",
        "--workspace-root", Path(os.environ["FM_TEMP_DIR"]) / "history" / script.stem,
        "--receipt", receipt, "--expect-script-sha256", source["script_sha256"],
        "--existing-output", "error", script,
    ], cwd=work, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=420)
    (work / "summary.json").write_text(process.stdout, encoding="utf-8")
    (work / "stderr.log").write_text(process.stderr, encoding="utf-8")
    if process.returncode:
        print(process.stderr[-3000:], file=sys.stderr, flush=True)
    report = check_worker_exit(process, receipt)
    run_id = verify_run(script, source, report, root)
    if file_hash(work / f"{case}-q2.fullmag-mesh") != source["mesh_sha256"]:
        raise ValueError("The frozen mesh changed during Solve")
    answer = {"source": source, "run_id": run_id, "checks": validate_native(root, case, order)}
    if two_level:
        path = root / "artifacts/response/diagnostics/solver.v1.json"
        answer["preconditioner_applications"] = check_two_level(json.loads(path.read_text()))
    return answer


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    target = Path(os.environ["CARGO_TARGET_DIR"]) / "debug/fullmag"
    if (os.environ["FULLMAG_MANAGED_FEM_DEVICE"] != "cpu" or not args.cli.samefile(target)
            or not args.output.is_absolute()):
        raise RuntimeError("The CPU contract must own its CLI and output")
    args.output.mkdir()
    details = {}
    failed = []
    for case, order, two_level in (
        ("ball", 1, False), ("ball", 2, False),
        ("shell", 1, False), ("shell", 2, False), ("shell", 2, True),
    ):
        name = f"{case}_p{order}" + ("_two_level" if two_level else "")
        try:
            result = run_case(args.cli, args.output, case, order, two_level)
            print("PASS: curved FEM CPU", name, json.dumps(result, allow_nan=False), flush=True)
            details[name] = result
        except Exception as error:
            traceback.print_exc()
            failed.append(name)
            details[name] = {"failure": str(error)}
        (args.output / "comparison.json").write_text(
            json.dumps(details, indent=2, allow_nan=False) + "\n", encoding="utf-8",
        )
    if failed:
        raise RuntimeError("Missing quadratic FEM comparisons: " + ", ".join(failed))


if __name__ == "__main__":
    main()
