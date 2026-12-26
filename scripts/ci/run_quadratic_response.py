"""Exercise pinned inputs in the managed FEM CPU source contract only."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import time
import traceback

from quadratic_fixture import file_hash, prepare
from smoke_release_solver import check_worker_exit


def verify_run(script, provenance, report, root):
    run = json.loads((root / "fullmag-run.json").read_text(encoding="utf-8"))
    script_hash = provenance["script_sha256"]
    if (run["status"] != "completed" or type(run["exit_code"]) is not int or run["exit_code"] != 0
            or type(report["outcome"]["exit_code"]) is not int or report["outcome"]["exit_code"] != 0
            or run["source"]["sha256"] != script_hash or file_hash(script) != script_hash
            or not run["run_id"] or report["ids"]["run_id"] != run["run_id"]
            or report["results"]["next_to_script"] is not True):
        raise ValueError("Script, run and CLI receipt disagree")
    for resolved in (run["resolved"], report["resolved"]):
        if (resolved["backend"] != "fem" or resolved["device"] != "cpu"
                or resolved["precision"] != "double" or resolved["mode"] != "strict"
                or resolved["engine_id"] != "fem_frequency_response_production_cpu"
                or resolved["runtime_family"] != "fem-frequency-response-production-cpu"
                or resolved["fallback"] is not None):
            raise ValueError("Expected strict double-precision native FEM CPU without fallback")
    return run["run_id"]


def positive_count(data, key):
    value = data.get(key)
    if type(value) is not int or value <= 0:
        raise ValueError(f"Expected a positive integer in {key}")
    return value


def check_applied(data):
    if (data.get("krylov_preconditioner_applied") is not True
            or data.get("krylov_preconditioner_setup_status") != "ok"):
        raise ValueError("Missing proof of successful right preconditioning")
    return positive_count(data, "right_preconditioner_apply_count")


def check_auto(data):
    # The unmodified CPU adapter records the concrete kind, not the derived
    # Bernstein provenance keys. These three automatic choices are right-sided.
    kind = data.get("krylov_preconditioner_kind")
    if (kind not in ("mfem_tangent_graph_demag_coarse_right", "mfem_tangent_demag_coarse_right",
                     "mfem_tangent_block_jacobi_right")
            or data.get("requested_solver_preconditioner", "auto") != "auto"
            or data.get("resolved_solver_preconditioner", kind) != kind
            or data.get("preconditioning_side", "right") != "right"):
        raise ValueError("Missing or inconsistent automatic CPU preconditioner")
    return check_applied(data)


def check_two_level(data, *, coupled=False, ras=False, refined=False, fp32=False):
    # Independent counts from the tensor grid, including the free air vertices.
    vertices, edges, free, parts = (75, 330, 847, 2) if refined else (16, 47, 225, 1)
    if refined and not (coupled and (ras != fp32)):
        raise ValueError("The refined sector checks either RAS or the global FP32 correction")
    request = ("bernstein_poisson_fp32" if fp32 else "bernstein_poisson_ras" if ras
               else "bernstein_poisson" if coupled else "bernstein_two_level")
    budget = (1 if fp32 else 5) << 30
    if not fp32 and any(key.startswith("bernstein_fp32_") for key in data):
        raise ValueError("Unexpected FP32 factor diagnostics")
    if fp32:
        retained = positive_count(data, "bernstein_poisson_workspace_bytes")
        if (not coupled or ras or positive_count(data, "bernstein_fp32_factor_count") != 1
                or positive_count(data, "bernstein_fp32_dofs") != 2 * (vertices + edges) + free
                or positive_count(data, "bernstein_fp32_apply_count") != check_applied(data)
                or positive_count(data, "bernstein_fp32_factor_bytes") > retained
                or not retained <= positive_count(data, "bernstein_fp32_peak_estimate_bytes") <= budget):
            raise ValueError("Wrong single-precision factor, application count or workspace")
    applied = request + "_right" if coupled else "bernstein_p2_p1_gs_right"
    if not ras and any(key.startswith("bernstein_ras_") for key in data):
        raise ValueError("Unexpected restricted Schwarz diagnostics")
    if ras:
        size = positive_count(data, "bernstein_ras_max_dofs")
        # A 63-site patch covers the full system. Neither half of the 405-site
        # model may contain all mixed unknowns, even with its overlap.
        if not (405 < size < 1657 if refined else size == 351):
            raise ValueError("Wrong restricted Schwarz local system size")
    if ras and (not coupled or positive_count(data, "bernstein_ras_parts") != parts
                or positive_count(data, "bernstein_ras_cached_parts") != parts
                or type(data.get("bernstein_ras_refactor_count")) is not int
                or data["bernstein_ras_refactor_count"] != 0
                or not positive_count(data, "bernstein_poisson_workspace_bytes")
                <= positive_count(data, "bernstein_ras_peak_estimate_bytes") <= (5 << 30)):
        raise ValueError("Wrong restricted Schwarz subdomain or memory report for the shell")
    if coupled and (positive_count(data, "bernstein_poisson_free_dofs") != free
                    or positive_count(data, "bernstein_poisson_coarse_dofs") != vertices
                    or positive_count(data, "bernstein_poisson_workspace_bytes") > budget
                    or positive_count(data, "bernstein_poisson_budget_bytes") != budget):
        raise ValueError("Missing or stale mixed Poisson spaces or workspace")
    if (data["requested_solver_preconditioner"] != request
            or data["resolved_solver_preconditioner"] != applied
            or data.get("krylov_preconditioner_kind") != applied
            or data["preconditioning_side"] != "right"
            or positive_count(data, "bernstein_coarse_vertices") != vertices
            or positive_count(data, "bernstein_active_edges") != edges):
        raise ValueError("Missing or stale two-level execution evidence for the shell")
    return check_applied(data)


def measured_cli(argv, work):
    """Linux worker. Measure a single invocation including relaxation and RF."""
    out, err = work / "summary.json", work / "stderr.log"
    started = time.monotonic()
    timed_out = False
    with out.open("xb") as stdout, err.open("xb") as stderr:
        with subprocess.Popen(argv, cwd=work, stdout=stdout, stderr=stderr) as proc:
            while True:
                pid, status, usage = os.wait4(proc.pid, os.WNOHANG)
                if pid:
                    proc.returncode = os.waitstatus_to_exitcode(status)
                    break
                if time.monotonic() - started > 420:
                    timed_out = True
                    proc.kill()
                    _, status, usage = os.wait4(proc.pid, 0)
                    proc.returncode = os.waitstatus_to_exitcode(status)
                    break
                time.sleep(.01)
    elapsed = time.monotonic() - started
    result = subprocess.CompletedProcess(
        argv, proc.returncode, out.read_text(errors="replace"), err.read_text(errors="replace"))
    return result, {"cli_elapsed_s": elapsed, "cli_maxrss_kib": usage.ru_maxrss,
                    "cli_timed_out": timed_out}


def capture_diagnostics(answer, receipt, root):
    """Record evidence before checking the exit code. Never require a wave on refusal."""
    try:
        report = json.loads(receipt.read_text(encoding="utf-8"))
        status = report["outcome"]["status"]
        if not isinstance(status, str):
            raise ValueError("Invalid CLI status")
        answer["cli_status"] = status
        explanation = report["outcome"].get("error")
        if isinstance(explanation, str):
            answer["cli_error"] = explanation[:3000]
        run_id = report["ids"]["run_id"]
        if isinstance(run_id, str):
            answer["receipt_run_id"] = run_id
    except (OSError, ValueError, KeyError, TypeError) as error:
        answer["receipt_error"] = str(error)

    try:
        path = root / "artifacts/response/diagnostics/solver.v1.json"
        data = json.loads(path.read_text(encoding="utf-8"))
        if not isinstance(data, dict):
            raise ValueError("Expected a solver diagnostic object")
        # No field arrays, iteration histories or inferred zeroes. A failed
        # point may have a true residual but no frequency-point artifact.
        record = {key: value for key, value in data.items() if (
            key.startswith(("krylov_preconditioner_", "right_preconditioner_", "bernstein_",
                            "residual_consistency_", "stagnation_"))
            or key in (
                "schema_version", "status", "complete", "stop_reason", "krylov_solver",
                "requested_solver_preconditioner", "resolved_solver_preconditioner",
                "preconditioning_side", "total_iteration_count", "max_iterations_for_frequency",
                "gmres_restart_count", "operator_apply_count", "solver_relative_tolerance",
                "rhs_l2_norm", "residual_l2_norm", "relative_residual_l2_norm",
                "last_recomputed_relative_residual_l2_norm", "last_tracked_relative_residual_l2_norm",
                "resolved_solver_method", "validation_fallback_used", "moment_residual",
            )
        )}
        answer["solver"] = {}
        for key, value in record.items():
            try:
                json.dumps(value, allow_nan=False)
            except ValueError:
                answer["solver_error"] = f"Nonfinite solver diagnostic in {key}"
            else:
                answer["solver"][key] = value
    except (OSError, ValueError, TypeError) as error:
        answer["solver_error"] = str(error)


def run_case(cli, output, case, order, two_level, coupled, *, ras, answer, fp32=False):
    from validate_quadratic_response import validate_native

    script, source = prepare(output, case, order, two_level=two_level, coupled=coupled, ras=ras, fp32=fp32)
    answer.update(source=source, requested_preconditioner=(
        "bernstein_poisson_fp32" if fp32 else "bernstein_poisson_ras" if ras else "bernstein_poisson" if coupled else
        "bernstein_two_level" if two_level else "auto"))
    work = script.parent
    receipt = work / "receipt.json"
    root = script.with_suffix(".zarr")
    process, resources = measured_cli([
        cli, "--headless", "--backend", "fem", "--device", "cpu", "--json",
        "--workspace-root", Path(os.environ["FM_TEMP_DIR"]) / "history" / script.stem,
        "--receipt", receipt, "--expect-script-sha256", source["script_sha256"],
        "--existing-output", "error", script,
    ], work)
    answer.update(resources, cli_exit_code=process.returncode)
    capture_diagnostics(answer, receipt, root)
    if process.returncode:
        print(process.stderr[-3000:], file=sys.stderr, flush=True)
    if resources.get("cli_timed_out"):
        raise subprocess.TimeoutExpired(process.args, 420)
    report = check_worker_exit(process, receipt)
    answer["run_id"] = verify_run(script, source, report, root)
    if file_hash(work / f"{case}-q2.fullmag-mesh") != source["mesh_sha256"]:
        raise ValueError("The frozen mesh changed during Solve")
    if "solver_error" in answer:
        raise ValueError(answer["solver_error"])
    data = answer["solver"]
    answer["preconditioner_applications"] = (
        check_two_level(data, coupled=coupled, ras=ras, refined=case == "refined", fp32=fp32)
        if two_level or coupled else check_auto(data))
    if coupled:
        answer["mixed_workspace_bytes"] = data["bernstein_poisson_workspace_bytes"]
    checks = validate_native(root, case, order)
    if checks["requested_solver_preconditioner"] != answer["requested_preconditioner"]:
        raise ValueError("RF solver policy disagrees with the requested preconditioner")
    answer["checks"] = checks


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
    for case, order, suffix in (
        ("shell", 1, ""), ("shell", 2, ""), ("shell", 2, "_two_level"), ("shell", 2, "_poisson"),
        ("shell", 2, "_ras"),
        ("ball", 1, ""), ("ball", 2, ""), ("refined", 2, "_ras"), ("refined", 2, "_fp32"),
    ):
        name = f"{case}_p{order}" + suffix
        result = details[name] = {}
        try:
            run_case(args.cli, args.output, case, order, suffix == "_two_level",
                     suffix in ("_poisson", "_ras", "_fp32"), ras=suffix == "_ras",
                     fp32=suffix == "_fp32", answer=result)
            comparison = "refined_p2_ras" if case == "refined" else "shell_p2"
            if suffix and name != comparison and "checks" in details.get(comparison, {}):
                baseline = details[comparison]["checks"]
                for key in ("topology_fingerprint", "p2_map_sha256", "m_sha256"):
                    if baseline[key] != result["checks"][key]:
                        raise ValueError(f"Different {key} in the P2 comparison")
            print("PASS: curved FEM CPU", name, json.dumps(result, allow_nan=False), flush=True)
        except Exception as error:
            traceback.print_exc()
            failed.append(name)
            result.pop("checks", None)
            result["failure"] = str(error)
        (args.output / "comparison.json").write_text(
            json.dumps(details, indent=2, allow_nan=False) + "\n", encoding="utf-8",
        )
    if failed:
        raise RuntimeError("Missing quadratic FEM comparisons: " + ", ".join(failed))


if __name__ == "__main__":
    main()
