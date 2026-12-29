#!/usr/bin/env python3
"""Run the constant, table, mapped and held-out IEC gates in the selected checkout's managed DEV backend.

Use 'snapshot' during development or a clean full revision for review. Each
native runner test runs in a separate process (HYPRE device state is global).
This scoped suite does not produce an MTJ release qualification receipt.
"""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
import time

from run_mtj_qualification import (
    CONTAINER_BUILD_RECEIPT, CONTAINER_NATIVE_LIB_DIR, CONTAINER_REPO_ROOT,
    _docker_exec, _container_sha256, ANSI_ESCAPE_RE, CARGO_SUMMARY_RE, capture_source_identity,
)

INTEGRATION = {
    "mtj_m2_2d2_fem_demag_sweeps": (
        "fem_m22d2_split_interface_airbox_demag_continuity_and_conformal_parity",
        "fem_m22d2_physical_spacer_matched_facet_pair_oersted_gap_closure",
    ),
    "mtj_m2_2e_fem_gpu_parity": (
        "fem_gpu_time_evolution_linear_and_nonlinear_bdr_vcma_stt_split_demag_parity",
    ),
    "mtj_m3_1c_tier2_valet_fert_fem": (
        "tier2_nm_fm_mixing_sml_end_to_end_cpu_gpu_parity_and_rk45",
        "tier2_nm_fm_1d_z_fem_vs_fdm_reference_parity",
    ),
    "mtj_m3_1d_tier2_multilayer_fdm": (
        "tier2_unequal_dz_nm_fm_mixing_sml_cpu_gpu_parity_and_zero_warm_transfers",
        "tier2_fdm_vs_fem_cross_backend_parity_within_one_percent",
    ),
}
TARGETS = ("mtj_m1_1_saf_b1", "mtj_m2_1_b1_fem_saf")
NATIVE = ("rkky_ab_cpu_numerical_qualification", "rkky_ab_cuda_numerical_qualification",
          "rkky_c_cpu_table_qualification", "rkky_c_cuda_table_qualification",
          "rkky_c03_cpu_map_qualification", "rkky_c03_cuda_map_qualification",
          "rkky_c04_cpu_material_qualification", "rkky_c04_cuda_material_qualification",
          "rkky_c04_3d_cpu_qualification", "rkky_c04_3d_cuda_qualification")


def single_target_summary(output: str) -> tuple[int, int, int]:
    """One --lib target or one --exact test. A forked child is part of its parent."""
    clean = ANSI_ESCAPE_RE.sub("", output)
    summaries = CARGO_SUMMARY_RE.findall(clean)
    if not summaries or re.search(r"test result:\s+FAILED", clean):
        raise RuntimeError(f"missing or failed Rust harness summary: {clean[-800:]}")
    if any(int(failed) or int(ignored) for _, failed, ignored in summaries):
        raise RuntimeError("failed or ignored test in nested harness")
    return tuple(map(int, summaries[-1]))


def checked(*args: str) -> str:
    return subprocess.check_output(args, text=True).strip()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", required=True, help="snapshot or clean full SHA")
    parser.add_argument("--suite", choices=["all", "plan", "operators", "regression", "integration"], default="all")
    parser.add_argument("--case", help="one native test name substring, for diagnosis only")
    args = parser.parse_args()
    if args.case and args.suite != "operators":
        parser.error("--case requires --suite operators")
    root = Path(__file__).resolve().parents[1]
    config = json.loads(checked(sys.executable, "-B", str(root / "scripts/fullmag_storage.py"),
                                "resolve", "--repo-root", str(root)))
    project = "fullmag-worktree-" + config["worktree_id"]
    if str(root) != config["repo_root"] or root.parent.name != "worktrees":
        raise RuntimeError("run inside an isolated registered Fullmag worktree")
    service = project + "-backend-1"
    inspect = json.loads(checked("docker", "inspect", service))[0]
    labels = inspect["Config"]["Labels"]
    if (labels["com.docker.compose.project"] != project
            or labels["com.docker.compose.service"] != "backend"
            or inspect["State"].get("Health", {}).get("Status") != "healthy"):
        raise RuntimeError("managed backend is not ready")
    src, = [m for m in inspect["Mounts"] if m["Destination"] == CONTAINER_REPO_ROOT]
    # Docker Desktop replaces the WSL bind path by the digest of its canonical path.
    digest = hashlib.sha256(str(root).encode()).hexdigest()
    if (src["RW"] or labels.get("org.fullmag.source.worktree-id") != config["worktree_id"]
            or labels.get("com.docker.compose.project.working_dir") != str(root)
            or (src["Source"] != str(root) and Path(src["Source"]).name != digest)):
        raise RuntimeError(f"mismatched source mount {src['Source']}")
    identity = capture_source_identity(root)
    source = identity["source"]
    if args.source != "snapshot" and (source["git_dirty"] or args.source != source["git_sha"]):
        raise RuntimeError("expected a clean checkout at the requested revision")
    print("RKKY source", identity["source_snapshot_id"], source["git_sha"], flush=True)
    env = {
        "FULLMAG_SOURCE_GIT_COMMIT": source["git_sha"],
        "FULLMAG_SOURCE_WORKTREE_STATE": "dirty" if source["git_dirty"] else "clean",
        "FULLMAG_SOURCE_SNAPSHOT_SHA256": identity["canonical_source_snapshot_sha256"],
        "CARGO_TARGET_DIR": "/workspace/.fullmag-build/cargo-targets/rkky",
        "FULLMAG_CARGO_TARGET_DIR": "/workspace/.fullmag-build/cargo-targets/rkky",
        "FULLMAG_FEM_LIB_DIR": CONTAINER_NATIVE_LIB_DIR,
        "FULLMAG_FDM_LIB_DIR": CONTAINER_NATIVE_LIB_DIR,
        "FULLMAG_POSTPROCESS_LIB_DIR": CONTAINER_NATIVE_LIB_DIR,
        "FULLMAG_REQUIRE_CUDA_TESTS": "1", "CUDA_VISIBLE_DEVICES": "0",
        "CARGO_BUILD_JOBS": "12", "RUST_BACKTRACE": "0",
        # Tiny cells dominate the SAF fixtures. Avoid nested per-step parallelism.
        "OMP_NUM_THREADS": "1", "FULLMAG_CPU_THREADS": "1",
        "RAYON_NUM_THREADS": "1", "OPENBLAS_NUM_THREADS": "1",
    }
    for value in inspect["Config"]["Env"]:
        if value == "FULLMAG_SHARED_CARGO_HOME=/opt/fullmag/shared-cargo":
            env["CARGO_HOME"] = "/opt/fullmag/shared-cargo"
    package = json.loads(checked("docker", "exec", service, "cat", CONTAINER_BUILD_RECEIPT))
    package_source = package["native_source_identity"]
    package_sha = package_source["head_commit_full"]
    if args.source != "snapshot":
        if package_source["git_status_porcelain_v1"]:
            raise RuntimeError("a clean qualification requires a clean native package")
        if package_sha != source["git_sha"]:
            raise RuntimeError("rebuild the native package at the clean qualification revision")
    c04 = root / "docs/validation/rkky/c04"
    finite = c04.parent / "c04_3d"
    receipt = {
        "c04_3d_protocol_sha256": hashlib.sha256((finite / "protocol.json").read_bytes()).hexdigest(),
        "c04_inputs_sha256": {name: hashlib.sha256((c04 / name).read_bytes()).hexdigest()
                              for name in ("protocol.json", "../ru-py-2007.json", "co_bloemen.csv",
                                           "co_ru_fig3.csv", "fig1a_easy_axis.csv", "fig2b_vna_fmr.csv")},
        "c04_training_sha256": hashlib.sha256((c04 / "training.json").read_bytes()).hexdigest(),
        "schema": "fullmag.rkky.development.v1", "suite": args.suite,
        "source": identity, "project": project, "backend_image": inspect["Image"], "case": args.case,
        "package_sha256": _container_sha256(service, CONTAINER_BUILD_RECEIPT),
        "gpu": checked("docker", "exec", service, "nvidia-smi", "--id=0",
                       "--query-gpu=name,driver_version", "--format=csv,noheader"),
        "package_source_commit": package_sha,
        "package_source_identity_sha256": package["native_source_identity_sha256"],
        "cpu": checked("docker", "exec", service, "grep", "-m1", "model name", "/proc/cpuinfo").split(":", 1)[-1].strip(),
        "thread_limits": {k: v for k, v in env.items() if "THREADS" in k},
        "tests": [], "passed": False,
        "libraries": {name: _container_sha256(service, f"{CONTAINER_NATIVE_LIB_DIR}/libfullmag_{name}.so")
                      for name in ("fdm", "fem")},
    }
    print(receipt["gpu"], project, flush=True)

    def invoke(cmd: list[str], *, test: bool = False) -> str:
        proc = _docker_exec(service, cmd, workdir=CONTAINER_REPO_ROOT, env=env)
        if proc.returncode:
            errors = proc.stderr
            if "panicked at " in errors:
                errors = errors[errors.index("panicked at "):]
            if "error[" in errors:
                errors = errors[errors.index("error["):]
            raise RuntimeError(f"{' '.join(cmd)} failed ({proc.returncode})\n"
                               f"{proc.stdout[-2500:]}\n{errors[:3800]}\n{errors[-1500:]}")
        if test and re.search(r"(?im)^\s*(skipp(?:ed|ing)\b|skip:)", proc.stderr):
            raise RuntimeError(f"skipped required test {cmd}: {proc.stderr[-900:]}")
        return proc.stdout

    def execute(label: str, cmd: list[str]) -> None:
        started = time.monotonic()
        print(f"RUN {label}", flush=True)
        output = invoke(cmd, test=True)
        passed, failed, ignored = single_target_summary(output)
        if "--exact" in cmd and passed != 1:
            raise RuntimeError(f"{label} expected exactly one outer test, got {passed}")
        if passed == 0 or failed or ignored or re.search(r"\bskipping\b", output, re.I):
            raise RuntimeError(f"{label} failed, skipped or did not run\n{output[-1400:]}")
        elapsed = round(time.monotonic() - started, 3)
        print(f"PASS {label}: {passed} tests in {elapsed}s", flush=True)
        # The Rust harness can print its test name before the first captured line.
        observations = [m.group(1) for line in output.splitlines()
                        if (m := re.search(r"(?:^|\.\.\. )([ABC][0-9]{2} .*)", line))]
        for line in observations:
            print(line, flush=True)
        receipt["tests"].append({"name": label, "passed": passed, "elapsed_s": elapsed,
                                 "observations": observations})

    def cli_matrix(script: str, prefix: str, expected: int) -> None:
        started = time.monotonic()
        label = "cli/" + script
        print(f"RUN {label}", flush=True)
        output = invoke(["python3", "-B", f"docs/validation/rkky/{script}.py"], test=True)
        records, = [json.loads(s.removeprefix(prefix)) for s in output.splitlines()
                    if s.startswith(prefix)]
        if len(records) != expected:
            raise RuntimeError(f"incomplete public CLI IEC matrix in {script}")
        receipt["tests"].append({
            "name": label, "passed": 1, "observations": records,
            "elapsed_s": round(time.monotonic() - started, 3),
            "binary_sha256": _container_sha256(service, "/opt/fullmag/package/bin/fullmag-bin"),
        })
        print(f"PASS {label}: {len(records)} measurements", flush=True)

    def native_newell_test() -> None:
        test = "newell_anisotropic_contract"
        started = time.monotonic()
        print(f"RUN native/{test}", flush=True)
        binary = env["CARGO_TARGET_DIR"] + "/" + test
        capability = checked("docker", "exec", service, "nvidia-smi", "--id=0",
                             "--query-gpu=compute_cap", "--format=csv,noheader")
        if not re.fullmatch(r"[1-9][0-9]*\.[0-9]", capability):
            raise RuntimeError(f"unknown CUDA compute capability {capability}")
        arch = "sm_" + capability.replace(".", "")
        invoke(["nvcc", "-std=c++17", "-arch=" + arch, f"backends/fdm/tests/{test}.cu", "-o", binary])
        line = invoke([binary], test=True).strip()
        if line != "Newell CUDA FP64+FP32: 24 components passed":
            raise RuntimeError(f"unverified {test}: {line[-800:]}")
        receipt["tests"].append({
            "name": "native/" + test, "passed": 1, "arch": arch,
            "elapsed_s": round(time.monotonic() - started, 3),
            "binary_sha256": _container_sha256(service, binary),
            "observations": [line],
        })
        print("PASS native/" + test, flush=True)

    def native_fem_tests() -> None:
        # Compile just the upstream tests against the managed package under
        # test. No second FEM, CUDA, or MPI build is linked into the process.
        tests = {
            "fem_mtj_interfaces_variational_fd_test": "PASS: fem_mtj_interfaces_variational_fd_test",
            "fem_mtj_gpu_zero_warm_transfer_test": "PASS: fem_mtj_gpu_zero_warm_transfer_test",
            "fem_eigen_mtj_analytical_test": "ALL MTJ FEM EIGEN ANALYTICAL TESTS PASSED",
        }
        flags = ["mpicxx","-std=c++20","-O2","-DFULLMAG_HAS_CUDA_RUNTIME=1","-DFULLMAG_HAS_MFEM_STACK=1","-DFULLMAG_HAS_CUSOLVER=1","-Ibackends/fem","-Ibackends/fem/include","-Inative/include","-I/opt/fullmag-deps/include","-I/usr/local/cuda/include"]
        libs = ["-L/opt/fullmag/package/lib","-L/opt/fullmag-deps/lib","-L/usr/local/cuda/lib64","-L/usr/local/cuda/lib64/stubs","-lfullmag_fem","-lmfem","-lHYPRE","-lceed","-lcudart","-lcuda"]
        deps = invoke(["ldd", f"{CONTAINER_NATIVE_LIB_DIR}/libfullmag_fem.so"])
        if any(lib not in deps for lib in ("libslepc", "libcudss")) or "not found" in deps:
            raise RuntimeError("expected a complete FEM GPU package with SLEPc and cuDSS")
        for test, marker in tests.items():
            started = time.monotonic()
            print(f"RUN native/{test}", flush=True)
            binary = env["CARGO_TARGET_DIR"] + "/" + test
            options = ["-DFULLMAG_FEM_CUDSS_SHIFT_ENABLED=1","-DFULLMAG_FEM_WITH_SLEPC=1"] if "eigen" in test else []
            invoke(flags + options + [f"backends/fem/tests/{test}.cpp"] + libs + ["-o", binary])
            output = invoke([binary], test=True)
            if marker not in output or "SKIP:" in output:
                raise RuntimeError(f"unverified {test}: {output[-800:]}")
            receipt["tests"].append({
                "name": "native/" + test, "passed": 1,
                "elapsed_s": round(time.monotonic() - started, 3),
                "binary_sha256": _container_sha256(service, binary),
                "observations": [line for line in output.splitlines() if "RKKY" in line or "SAF" in line],
            })
            print("PASS native/" + test, flush=True)

    cargo = ["cargo", "test", "--locked", "--profile", "backend-dev"]
    output_dir = root / "artifacts/qualification/rkky"
    output_dir.mkdir(parents=True, exist_ok=True)
    report = output_dir / f"{args.suite}-{time.time_ns()}.json"
    try:
        if args.suite in ("all", "plan"):
            execute("Newell cubature", cargo + ["-p", "fullmag-fdm-demag",
                                               "--test", "shifted_newell_oracle"])
            execute("mtj planner", cargo + ["-p", "fullmag-plan", "--lib", "mtj::"])
            execute("legacy rkky", cargo + ["-p", "fullmag-plan", "--lib", "rkky_unsupported"])
            execute("NM/FM transport marker", cargo + [
                "-p", "fullmag-plan", "--lib",
                "spin_transport::tests::tier2_broken_h1_resolves_cpu_gpu_auto_and_fail_closed_gates",
            ])
            execute("IEC scene", cargo + ["-p", "fullmag-authoring", "--lib", "rkky_iec_"])
            execute("energy gradient", cargo + ["-p", "fullmag-engine", "--lib", "mtj_multilayer_energy_gradient"])
            execute("IEC field scale", cargo + ["-p", "fullmag-plan", "--lib",
                    "constant_interlayer_field_scale_matches_table_with_biquadratic_exchange"])
            runner = cargo + ["-p", "fullmag-runner", "--lib", "--features", "cuda,fem-gpu"]
            execute("IEC density", runner + ["iec_density"])
            execute("IEC native guard", runner + ["native_mechanical_multilayer_rejects_unwired_interfaces"])
        if args.suite != "plan":
            print("Preparing native FDM and FEM tests with required CUDA", flush=True)
            targets = () if args.suite == "integration" else TARGETS
            if args.suite in ("integration", "all"):
                targets += tuple(INTEGRATION)
            out = invoke(cargo + ["-p", "fullmag-runner", "--features", "cuda,fem-gpu",
                                  "--no-run", "--message-format=json-render-diagnostics"]
                         + [arg for target in targets for arg in ("--test", target)])
            artifacts = [json.loads(line) for line in out.splitlines() if line.startswith("{")]
            for target in targets:
                binary, = [r["executable"] for r in artifacts if r.get("executable")
                           and r["target"]["name"] == target]
                receipt[target] = _container_sha256(service, binary)
                tests = [s.removesuffix(": test") for s in invoke([binary, "--list"]).splitlines()
                         if s.endswith(": test")]
                if target in INTEGRATION:
                    for name in INTEGRATION[target]:
                        if name not in tests:
                            raise RuntimeError(f"missing integration test {target}/{name}")
                        execute(target + "/" + name, [binary, name, "--exact", "--nocapture"])
                    continue
                if not set(NATIVE) <= set(tests) or not any("cuda" in t and t not in NATIVE for t in tests):
                    raise RuntimeError(f"missing CPU or GPU tests for {target}: {tests}")
                for name in sorted(tests, key=lambda x: ("cuda" in x, x)):
                    if args.case and args.case not in target + "/" + name:
                        continue
                    if args.suite == "operators" and not name.startswith(("rkky_ab_", "rkky_c_", "rkky_c03_", "rkky_c04_")):
                        continue
                    if args.suite == "regression" and name.startswith(("rkky_ab_", "rkky_c_", "rkky_c03_", "rkky_c04_")):
                        continue
                    execute(target + "/" + name, [binary, name, "--exact", "--nocapture"])
        if not args.case and args.suite in ("all", "regression"):
            native_newell_test()
            native_fem_tests()
            cli_matrix("check_cli_c03", "PARITY_C03 ", 22)
            cli_matrix("check_cli_box", "PARITY_BOX ", 8)
        if not receipt["tests"]:
            raise RuntimeError("no tests selected")
        if capture_source_identity(root)["source_snapshot_id"] != identity["source_snapshot_id"]:
            raise RuntimeError("the checkout changed during this run")
        receipt["passed"] = True
        return 0
    finally:
        report.write_text(json.dumps(receipt, indent=2, sort_keys=True) + "\n")
        print("Evidence:", report, flush=True)
        if receipt["passed"] and args.suite == "all" and args.source != "snapshot":
            subprocess.run([sys.executable, "-B", str(c04 / "assess.py"), str(report),
                            "--out", str(report.with_suffix(".c04"))], check=True)
            subprocess.run([sys.executable, "-B", str(finite / "assess_3d.py"), str(report),
                            "--out", str(report.with_suffix(".c04_3d")),
                            "--require-quantitative"], check=True)


if __name__ == "__main__":
    raise SystemExit(main())
