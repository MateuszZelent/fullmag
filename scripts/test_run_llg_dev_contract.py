"""Exercise the managed LLG test driver without compiling or executing native code."""

import json
from pathlib import Path
import subprocess

import pytest

import run_llg_dev_contract as driver


@pytest.mark.parametrize("failure", [
    None, "fdm_llg_time_policy_contract", "fdm_p0_audit_regression_cuda_runtime",
    "fem_tier2_spin_transport_contract", "cpu", "gpu", "parity",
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
        "FULLMAG_CMAKE": "cmake",
        "FULLMAG_INTERNAL_NATIVE_CONTRACT_PREPARATION_ROOT": str(tmp_path / "preparation"),
    }.items():
        monkeypatch.setenv(name, value)
    checked = []

    def invoke(args, *, check, env):
        test = Path(args[0]).name
        if test != "fem_llg_time_domain_qualification":
            assert env["OMP_NUM_THREADS"] == "4"
            assert env["FULLMAG_CPU_THREADS"] == "auto"
        else:
            assert env["FULLMAG_CPU_THREADS"] == env["OMP_NUM_THREADS"] == "1"
            assert env["OMP_DYNAMIC"] == "FALSE"
            assert env["OPENBLAS_NUM_THREADS"] == env["MKL_NUM_THREADS"] == "1"
            assert env["FULLMAG_FEM_QUALIFICATION_SOURCE_SNAPSHOT_SHA256"] == snapshot
            test = args[-1]
            Path(args[-2]).write_text(json.dumps({"source_identity": {"source_snapshot_sha256": snapshot}}))
        if "--output" in args:
            test = "parity"
            Path(args[-1]).write_text("{}")
        checked.append(test)
        code = 1 if test == failure else 0
        if check and code:
            raise subprocess.CalledProcessError(code, args)
        return subprocess.CompletedProcess(args, code)

    monkeypatch.setattr(driver.subprocess, "run", invoke)
    if failure:
        with pytest.raises(SystemExit, match="failed"):
            driver.main()
    else:
        driver.main()
    assert {*driver.FDM_TARGETS, *driver.FEM_TARGETS, "cpu", "gpu"} <= set(checked)
    assert ("parity" in checked) == (failure not in {"cpu", "gpu"})


def test_managed_llg_refuses_non_managed_execution(monkeypatch):
    monkeypatch.delenv("FULLMAG_DIRECT_COMPOSE", raising=False)
    with pytest.raises(SystemExit, match="managed"):
        driver.main()
