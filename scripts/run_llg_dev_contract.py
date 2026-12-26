"""Run the opt-in LLG native tests inside the managed backend build only."""

from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

FDM_TARGETS = (
    "adaptive_error_reduction_contract",
    "fdm_llg_time_policy_contract",
    "fdm_fsal_retry_transaction_contract",
    "thermal_brown_contract",
    "fdm_p0_audit_regression_cuda_runtime",
)
FEM_TARGETS = (
    "fem_adaptive_dt_contract",
    "fem_zeeman_contract",
    "fem_thermal_brown_contract",
    "fem_llg_rhs_contract",
    "fem_rk_explicit_contract",
    "fem_tier2_spin_transport_contract",
    "fem_snapshot_contract",
    "fem_source_facade_cuda_kernels_contract",
    "fem_rk_transaction_fault_injection_contract",
)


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
                       FULLMAG_LLG_BENCHMARK="1")

    failures = []

    def run(*args: str | Path, exact_replay: bool = False) -> bool:
        print("[llg-cpu-cuda]", *args, flush=True)
        # Fix the order of reductions only for the bit-exact replay suite.
        child_env = environment
        if exact_replay:
            child_env = dict(environment, FULLMAG_CPU_THREADS="1", OMP_NUM_THREADS="1",
                             OMP_DYNAMIC="FALSE", OPENBLAS_NUM_THREADS="1", MKL_NUM_THREADS="1")
        result = subprocess.run(args, check=False, env=child_env)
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
    if not run(cmake, "--build", fem, "--target", "fem_llg_time_domain_qualification"):
        raise SystemExit(f"LLG contracts failed: {failures}")
    scripts = Path(__file__).resolve().parent
    # Preparation itself admits exactly one attested attempt.
    evidence = Path(env["FULLMAG_INTERNAL_NATIVE_CONTRACT_PREPARATION_ROOT"]).parent
    evidence.mkdir(parents=True, exist_ok=True)
    results = Path(tempfile.mkdtemp(prefix="llg-", dir=evidence))
    print(f"[llg-cpu-cuda] snapshot={snapshot} evidence={results}", flush=True)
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
    if failures:
        raise SystemExit(f"LLG contracts failed: {failures}")


if __name__ == "__main__":
    main()
