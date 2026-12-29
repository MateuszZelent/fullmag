"""Exercise the managed LLG test driver without compiling or executing native code."""

import json
from pathlib import Path
import subprocess

import pytest

import run_llg_dev_contract as driver


@pytest.mark.parametrize("failure", [
    None, "fdm_llg_time_policy_contract", "fdm_p0_audit_regression_cuda_runtime",
    "fem_tier2_spin_transport_contract", "cpu", "gpu", "parity", "rk45-fixed-gpu",
    "missing-fdm", "wrong-policy", "fem_thermal_brown_statistics_gpu", "rk45-parity", "profile_gpu",
    "managed-seal", "skipped-gpu", "rust-failed",
])
def test_managed_llg_requires_all_suites_and_both_lanes(monkeypatch, tmp_path, failure):
    snapshot = "b" * 64
    monkeypatch.setenv("OMP_NUM_THREADS", "4")
    monkeypatch.setenv("FULLMAG_CPU_THREADS", "auto")
    for family in ("fdm", "fem"):
        root = tmp_path / family
        root.mkdir()
        (root / "CMakeCache.txt").touch()
        monkeypatch.setenv(f"FULLMAG_{family.upper()}_NATIVE_BUILD_ROOT", str(root))
    for name, value in {
        "FULLMAG_DIRECT_COMPOSE": "1",
        "FULLMAG_BACKEND_CARGO_PROFILE": "backend-dev",
        "FULLMAG_INTERNAL_NATIVE_CONTRACTS": "llg-cpu-cuda",
        "FULLMAG_SOURCE_SNAPSHOT_SHA256": snapshot,
        "FULLMAG_SOURCE_WORKTREE_STATE": "clean",
        "FULLMAG_LLG_RK45_CONFIGURATION_SHA256": "c" * 64,
        "FULLMAG_LLG_RUST_TEST_STATUS": "101" if failure == "rust-failed" else "0",
        "FULLMAG_CMAKE": "cmake",
        "FULLMAG_INTERNAL_NATIVE_CONTRACT_PREPARATION_ROOT": str(tmp_path / "preparation"),
    }.items():
        monkeypatch.setenv(name, value)
    checked = []

    def invoke(args, *, check, env, **capture):
        test = Path(args[0]).name
        if test != "fem_llg_time_domain_qualification":
            assert env["OMP_NUM_THREADS"] == "4"
            assert env["FULLMAG_CPU_THREADS"] == "auto"
        else:
            assert env["FULLMAG_CPU_THREADS"] == env["OMP_NUM_THREADS"] == "1"
            assert env["OMP_DYNAMIC"] == "FALSE"
            assert env["OPENBLAS_NUM_THREADS"] == env["MKL_NUM_THREADS"] == "1"
            assert env["FULLMAG_FEM_QUALIFICATION_SOURCE_SNAPSHOT_SHA256"] == snapshot
            if str(args[-2]).startswith("rk45-"):
                test = args[-2]
                _, policy, lane = test.split("-")
                Path(args[-1]).write_text(json.dumps({"backend": "fem", "device": lane,
                    "precision": "fp64", "timestep_policy": policy}))
            else:
                test = args[-1]
                Path(args[-2]).write_text(json.dumps({"source_identity": {"source_snapshot_sha256": snapshot}}))
        if test == "cargo":
            for device, precision in (("cuda", "fp64"), ("cpu", "fp64"), ("cuda", "fp32")):
                for policy in ("fixed", "adaptive"):
                    if failure == "missing-fdm" and (device, precision, policy) == ("cuda", "fp32", "fixed"):
                        continue
                    out = Path(env["FULLMAG_LLG_RK45_EVIDENCE_DIR"]) / f"fdm-{device}-{precision}-{policy}.json"
                    out.write_text(json.dumps({"backend": "fdm", "device": device,
                        "precision": precision, "timestep_policy": "fixed" if failure == "wrong-policy" else policy}))
        if test == "fem_thermal_brown_statistics" and "--gpu" in args:
            test += "_gpu"
        if test == "fem_llg_profile_contract" and "--gpu" in args:
            test = "profile_gpu"
        if "--output" in args:
            test = "rk45-parity" if "--evidence-dir" in args else "parity"
            Path(args[-1]).write_text("{}")
        checked.append(test)
        code = 1 if test == failure else 0
        if check and code:
            raise subprocess.CalledProcessError(code, args)
        value = driver.REQUIRED_OUTPUT.get(test) if capture else None
        if value and failure == "skipped-gpu":
            value = "SKIP: no visible CUDA device"
        return subprocess.CompletedProcess(args, code, stdout=value)

    def seal(directory, source, before, after, configuration):
        assert configuration == "c" * 64
        assert source == snapshot and before == after
        assert (directory / "rk45-parity.json").is_file()
        checked.append("managed-seal")
        if failure == "managed-seal":
            raise ValueError("bad identity")

    monkeypatch.setattr(driver, "seal_measurements", seal)
    monkeypatch.setattr(driver.subprocess, "run", invoke)
    if failure:
        with pytest.raises(SystemExit, match="failed"):
            driver.main()
    else:
        driver.main()
    assert {*driver.FDM_TARGETS, *driver.FEM_TARGETS, "cpu", "gpu"} <= set(checked)
    assert ("parity" in checked) == (failure not in {"cpu", "gpu"})
    assert ("managed-seal" in checked) == (failure in {None, "managed-seal"})
    assert {"cargo", "profile_gpu", "rk45-parity", "rk45-fixed-cpu", "rk45-adaptive-cpu", "rk45-fixed-gpu",
            "rk45-adaptive-gpu", "fem_thermal_brown_statistics_gpu"} <= set(checked)


def test_managed_llg_refuses_non_managed_execution(monkeypatch):
    monkeypatch.delenv("FULLMAG_DIRECT_COMPOSE", raising=False)
    with pytest.raises(SystemExit, match="managed"):
        driver.main()
