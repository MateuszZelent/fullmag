"""Run the opt-in LLG native tests inside the managed backend build only."""

from __future__ import annotations

import base64
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

import hash_llg_rk45_runtime_sources as runtime_sources
from seal_llg_rk45_measurements import seal_measurements

FDM_TARGETS = (
    "adaptive_error_reduction_contract",
    "fdm_llg_time_policy_contract",
    "fdm_adaptive_endpoint_contract",
    "fdm_abm3_history_copy_benchmark",
    "fdm_thermal_brown_statistics",
    "fdm_fsal_retry_transaction_contract",
    "thermal_brown_contract",
    "fdm_p0_audit_regression_cuda_runtime",
)
FEM_TARGETS = (
    "fem_adaptive_dt_contract",
    "fem_zeeman_contract",
    "fem_thermal_brown_contract",
    "fem_thermal_brown_statistics",
    "fem_llg_thread_replay_contract",
    "fem_llg_profile_contract",
    "fem_mesh_contract",
    "fem_lagrange_p2_contract",
    "fem_pure_prism_p2_gpu_contract",
    "fem_mtj_interfaces_variational_fd_test",
    "fem_stt_contract",
    "fem_cuda_rk_heun_rk4_fsal_predictor_contract",
    "fem_llg_rhs_contract",
    "fem_rk_explicit_contract",
    "fem_tier2_spin_transport_contract",
    "fem_snapshot_contract",
    "fem_source_facade_cuda_kernels_contract",
    "fem_rk_transaction_fault_injection_contract",
)


# These legacy executables may exit 0 on a missing CUDA device. A strict
# qualification run needs evidence of execution, including the CG-AMG case.
REQUIRED_OUTPUT = {
    "fem_pure_prism_p2_gpu_contract": "PASS pure_prism_p2_gpu_cg_amg:",
    "fem_cuda_rk_heun_rk4_fsal_predictor_contract":
        "FEM CUDA RK Heun/RK4 FSAL + potential predictor contract PASS",
}


def main() -> None:
    env = os.environ
    if (env.get("FULLMAG_DIRECT_COMPOSE") != "1"
            or env.get("FULLMAG_BACKEND_CARGO_PROFILE") != "backend-dev"
            or env.get("FULLMAG_INTERNAL_NATIVE_CONTRACTS") != "llg-cpu-cuda"):
        raise SystemExit("Select llg-cpu-cuda through the managed Docker DEV launcher")
    fem = Path(env["FULLMAG_FEM_NATIVE_BUILD_ROOT"])
    fdm = Path(env["FULLMAG_FDM_NATIVE_BUILD_ROOT"])
    for directory in (fem, fdm):
        if not directory.is_absolute() or not (directory / "CMakeCache.txt").is_file():
            raise SystemExit(f"Missing native build directory {directory}")
    snapshot = env["FULLMAG_SOURCE_SNAPSHOT_SHA256"]
    environment = dict(env, FULLMAG_FEM_QUALIFICATION_SOURCE_SNAPSHOT_SHA256=snapshot,
                       FULLMAG_FEM_DIRECT_MINIMIZER_DIRECTION_POLICY="raw_tangent_gradient",
                       FULLMAG_REQUIRE_CUDA_TESTS="1", FULLMAG_LLG_REQUIRE_CUDA="1",
                       FULLMAG_LLG_BENCHMARK="1")

    failures = []
    if env.get("FULLMAG_LLG_RUST_TEST_STATUS") != "0":
        failures.append("Rust LLG tests did not pass")

    def run(*args: str | Path, exact_replay: bool = False) -> bool:
        print("[llg-cpu-cuda]", *args, flush=True)
        # Fix the order of reductions only for the bit-exact replay suite.
        child_env = environment
        if exact_replay:
            child_env = dict(environment, FULLMAG_CPU_THREADS="1", OMP_NUM_THREADS="1",
                             OMP_DYNAMIC="FALSE", OPENBLAS_NUM_THREADS="1", MKL_NUM_THREADS="1")
        required = REQUIRED_OUTPUT.get(Path(args[0]).name)
        capture = dict(stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True) if required else {}
        result = subprocess.run(args, check=False, env=child_env, **capture)
        if required:
            print(result.stdout, end="", flush=True)
            if required not in result.stdout:
                failures.append(f"Missing execution marker {required}")
                return False
        if result.returncode:
            failures.append(" ".join(map(str, args)))
            return False
        return True

    # Collect independent diagnostics, but never execute a stale target after a
    # failed compile, compare missing artifacts or publish a partial success.
    cmake = env["FULLMAG_CMAKE"]
    if run(cmake, "--build", fdm, "--target", *FDM_TARGETS):
        for target in FDM_TARGETS:
            run(fdm / "backends/fdm" / target)
    binaries = fem / "backends/fem"
    if run(cmake, "--build", fem, "--target", *FEM_TARGETS):
        for target in FEM_TARGETS:
            run(binaries / target)
        run(binaries / "fem_thermal_brown_statistics", "--gpu")
        run(binaries / "fem_llg_profile_contract", "--gpu")
    if not run(cmake, "--build", fem, "--target", "fem_llg_time_domain_qualification"):
        raise SystemExit(f"LLG contracts failed: {failures}")
    scripts = Path(__file__).resolve().parent
    # Preparation itself admits exactly one attested attempt.
    evidence = Path(env["FULLMAG_INTERNAL_NATIVE_CONTRACT_PREPARATION_ROOT"]).parent
    evidence.mkdir(parents=True, exist_ok=True)
    results = Path(tempfile.mkdtemp(prefix="llg-", dir=evidence))
    print(f"[llg-cpu-cuda] snapshot={snapshot} evidence={results}", flush=True)
    # The RO checkout has no .git. Bind measured bytes here, then verify the
    # identical clean source manifest in the host-side promotion command.
    inputs, _ = runtime_sources.snapshot(scripts.parent)
    print(f"[llg-cpu-cuda] runtime_source_inputs_sha256={inputs}", flush=True)
    environment["FULLMAG_LLG_RK45_EVIDENCE_DIR"] = str(results)
    environment["FULLMAG_LLG_RK45_INPUTS_SHA256"] = inputs
    run("cargo", "+nightly", "test", "--locked", "--profile", "backend-dev",
        "--no-default-features", "-p", "fullmag-engine", "-p", "fullmag-ir",
        "-p", "fullmag-runner", "-p", "fullmag-cli", "--lib", "--bin", "fullmag",
        "--features", "fullmag-runner/cuda fullmag-runner/fem-gpu fullmag-cli/cuda fullmag-cli/fem-gpu",
        "--", "--ignored", "--test-threads=1",
        "--nocapture", "llg_rk45_qualification")
    for family, device, precision in (
        ("fdm", "cpu", "fp64"), ("fdm", "cuda", "fp64"), ("fdm", "cuda", "fp32"),
        ("fem", "cpu", "fp64"), ("fem", "gpu", "fp64"),
    ):
        for policy in ("fixed", "adaptive"):
            artifact = results / f"{family}-{device}-{precision}-{policy}.json"
            if family == "fem" and not run(
                binaries / "fem_llg_time_domain_qualification", f"rk45-{policy}-{device}",
                artifact, exact_replay=True,
            ):
                continue
            if not artifact.is_file():
                failures.append(f"Missing RK45 measurement {artifact.name}")
                continue
            measurement = json.loads(artifact.read_bytes())
            key = tuple(measurement.get(field) for field in
                        ("backend", "device", "precision", "timestep_policy"))
            if key != (family, device, precision, policy):
                failures.append(f"Wrong RK45 measurement for {artifact.name}")
                continue
            print(f"[llg-cpu-cuda] rk45 {artifact.name} {json.dumps(measurement, separators=(',', ':'))}",
                  flush=True)
            run(sys.executable, "-B", scripts / "validate_llg_rk45_lane_evidence.py", artifact)
    if run(sys.executable, "-B", scripts / "compare_llg_rk45_measurements.py",
           "--evidence-dir", results, "--output", results / "rk45-parity.json"):
        comparison = json.loads((results / "rk45-parity.json").read_bytes())
        print(f"[llg-cpu-cuda] rk45-parity {json.dumps(comparison, separators=(',', ':'))}", flush=True)
    validated = []
    for lane in ("cpu", "gpu"):
        artifact = results / f"{lane}.json"
        if not run(binaries / "fem_llg_time_domain_qualification", artifact, lane, exact_replay=True):
            continue
        if not run(sys.executable, "-B", scripts / "validate_fem_llg_time_domain_qualification.py",
                   artifact, "--device", lane):
            continue
        report = json.loads(artifact.read_bytes())
        if report["source_identity"]["source_snapshot_sha256"] != snapshot:
            failures.append(f"Wrong source identity for {lane}")
            continue
        validated.append(lane)
        print(f"[llg-cpu-cuda] {lane}: {json.dumps(report, separators=(',', ':'))}", flush=True)
    if validated == ["cpu", "gpu"] and run(
        sys.executable, "-B", scripts / "compare_fem_llg_time_domain_qualification.py",
        "--cpu", results / "cpu.json", "--gpu", results / "gpu.json", "--output", results / "parity.json",
    ):
        print("[llg-cpu-cuda] parity", (results / "parity.json").read_text(), flush=True)
    if not failures and env.get("FULLMAG_SOURCE_WORKTREE_STATE") != "clean":
        print("[llg-cpu-cuda] diagnostic run only, clean build required for promotion", flush=True)
    elif not failures:
        after, _ = runtime_sources.snapshot(scripts.parent)
        try:
            seal_measurements(results, snapshot, inputs, after, env["FULLMAG_LLG_RK45_CONFIGURATION_SHA256"])
        except (OSError, ValueError, RuntimeError, TypeError, KeyError) as error:
            failures.append(f"RK45 measurement consistency check failed: {error}")
        else:
            # Preserve the exact bytes covered by the measurement receipt.
            for path in sorted(results.glob("*.json")):
                if path.name.startswith(("fdm-", "fem-", "rk45-")):
                    payload = base64.b64encode(path.read_bytes()).decode("ascii")
                    print(f"[llg-cpu-cuda] bytes {path.name} {payload}", flush=True)
    if failures:
        raise SystemExit(f"LLG contracts failed: {failures}")


if __name__ == "__main__":
    main()
