"""Host unit tests for Issue #584 benchmark & determinism verification scripts."""
from __future__ import annotations

import importlib.util
import json
import math
import sys
from pathlib import Path

import pytest


REPO_ROOT = Path(__file__).resolve().parents[3]


def _load_script_module(name: str, rel_path: str):
    path = REPO_ROOT / rel_path
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


def test_analyze_rig_probe_reports_separate_nvml_tx_and_rx(tmp_path: Path) -> None:
    mod = _load_script_module("analyze_rig_probe", "scripts/benchmarks/analyze_rig_probe.py")

    def _run_record(label: str, wall_s: float, cpu_user: float, tx_bytes: float, rx_bytes: float) -> dict:
        return {
            "kind": "run",
            "label": label,
            "returncode": 0,
            "wall_s": wall_s,
            "pcie_window_s": wall_s,
            "pcie_tx_bytes": tx_bytes,
            "pcie_rx_bytes": rx_bytes,
            "process_tree_peak_rss_bytes": 512 * 2**20,
            "process_tree_peak_threads": 2,
            "rusage": {
                "user_s": cpu_user,
                "system_s": 0.1,
                "max_rss_largest_process_bytes": 400 * 2**20,
                "minflt": 100,
                "voluntary_switches": 10,
                "involuntary_switches": 2,
            },
            "receipt_counters": {},
        }

    # Idle background: TX = 100 KB/s, RX = 200 KB/s.
    idle = {
        "kind": "idle_baseline",
        "label": "idle_0",
        "span_s": 10.0,
        "pcie_tx_bytes": 1.0e6,
        "pcie_rx_bytes": 2.0e6,
    }
    # Short (10 steps, 10 s): setup + 10 steps (TX = 0.05 MB/step, RX = 0.50 MB/step + 10 MB setup)
    short = _run_record(
        "e2_cg_amg_A_s10",
        wall_s=10.0,
        cpu_user=2.0,
        tx_bytes=1.0e6 + 5.0e6 + 10 * 50e3,   # idle 1 MB + 5 MB setup + 0.5 MB steps
        rx_bytes=2.0e6 + 10.0e6 + 10 * 500e3, # idle 2 MB + 10 MB setup + 5 MB steps
    )
    # Long (110 steps, 20 s): +100 steps
    long = _run_record(
        "e2_cg_amg_A_s110",
        wall_s=20.0,
        cpu_user=3.0,
        tx_bytes=2.0e6 + 5.0e6 + 110 * 50e3,
        rx_bytes=4.0e6 + 10.0e6 + 110 * 500e3,
    )

    (tmp_path / "results.jsonl").write_text(
        "\n".join(json.dumps(r) for r in (idle, short, long)) + "\n",
        encoding="utf-8",
    )

    runs, rates = mod.load(tmp_path)
    assert rates["pcie_tx_bytes"] == pytest.approx(1.0e5)
    assert rates["pcie_rx_bytes"] == pytest.approx(2.0e5)

    desc_short = mod.describe(runs["e2_cg_amg_A_s10"], rates)
    assert desc_short["pcie_tx_mb"] == pytest.approx(5.5, abs=1e-2)
    assert desc_short["pcie_rx_mb"] == pytest.approx(15.0, abs=1e-2)
    assert desc_short["pcie_mb"] == pytest.approx(20.5, abs=0.1)

    diff = mod.differenced(runs["e2_cg_amg_A_s10"], runs["e2_cg_amg_A_s110"], rates, 10, 110)
    assert diff["step_pcie_tx_kb"] == pytest.approx(50.0, abs=0.1)
    assert diff["step_pcie_rx_kb"] == pytest.approx(500.0, abs=0.1)
    assert diff["step_pcie_kb"] == pytest.approx(550.0, abs=0.1)
    assert diff["setup_pcie_mb"] == pytest.approx(15.0, abs=0.1)


def test_verify_cudss_determinism_env_and_bitwise_comparison(tmp_path: Path) -> None:
    mod = _load_script_module("verify_cudss_determinism", "scripts/benchmarks/verify_cudss_determinism.py")

    env = mod.build_case_env(
        hmax="4e-9",
        steps=110,
        dt="2e-14",
        gpu_strategy="cudss",
        deterministic=True,
        base_env={},
    )
    assert env == {
        "FEM_CASE_DEVICE": "gpu",
        "FEM_CASE_HMAX": "4e-9",
        "FEM_CASE_STEPS": "110",
        "FEM_CASE_DT": "2e-14",
        "FEM_CASE_GPU_STRATEGY": "cudss",
        "FULLMAG_FEM_DEMAG_CUDSS_DETERMINISTIC": "1",
    }

    dir_a = tmp_path / "run_a"
    dir_b = tmp_path / "run_b"
    dir_a.mkdir()
    dir_b.mkdir()

    # Empty directories with no stdout JSON must fail closed.
    empty_res = mod.compare_run_outputs(dir_a, dir_b)
    assert not empty_res.passed

    # Identical physics tables + JSON differing only in transient wall-clock timings must pass.
    table = "step,t,mx,my,mz\n0,0.0,0.1234567890123456,0.0,0.9923500000000000\n110,2.2e-12,0.125,0.001,0.992\n"
    (dir_a / "scalars.csv").write_text(table, encoding="utf-8")
    (dir_b / "scalars.csv").write_text(table, encoding="utf-8")

    json_a = {"steps": 110, "mx": 0.125, "wall_time_s": 12.34, "analysis_ms": 140.2}
    json_b = {"steps": 110, "mx": 0.125, "wall_time_s": 12.89, "analysis_ms": 142.7}
    ok_res = mod.compare_run_outputs(dir_a, dir_b, stdout_json_a=json_a, stdout_json_b=json_b)
    assert ok_res.passed
    assert ok_res.bitwise_identical
    assert ok_res.max_abs_diff == 0.0
    assert "scalars.csv" in ok_res.compared_files

    # A 1e-12 floating-point drift in scalars.csv must fail with exact max_abs_diff reported.
    drifted = table.replace("0.125", "0.125000000001")
    (dir_b / "scalars.csv").write_text(drifted, encoding="utf-8")
    drift_res = mod.compare_run_outputs(dir_a, dir_b, stdout_json_a=json_a, stdout_json_b=json_b)
    assert not drift_res.passed
    assert not drift_res.bitwise_identical
    assert drift_res.max_abs_diff == pytest.approx(1e-12, rel=1e-6)
    assert any("scalars.csv" in m for m in drift_res.mismatches)

    # Missing output file in one run must fail closed with inf diff.
    (dir_b / "scalars.csv").unlink()
    missing_res = mod.compare_run_outputs(dir_a, dir_b)
    assert not missing_res.passed
    assert math.isinf(missing_res.max_abs_diff)
