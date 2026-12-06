"""Unit tests for scripts/benchmarks/verify_cudss_determinism.py."""

from __future__ import annotations

import json
from pathlib import Path

from scripts.benchmarks.verify_cudss_determinism import (
    _resolve_artifact_dir,
    compare_run_outputs,
)


def _write_run(
    root: Path,
    *,
    scalars: str,
    m_final: dict[str, object],
    perf_csv: str | None = None,
    solver_steps: str | None = None,
) -> None:
    root.mkdir(parents=True, exist_ok=True)
    (root / "scalars.csv").write_text(scalars, encoding="utf-8")
    (root / "m_final.json").write_text(json.dumps(m_final), encoding="utf-8")
    if perf_csv is not None:
        perf_dir = root / "performance"
        perf_dir.mkdir(parents=True, exist_ok=True)
        (perf_dir / "resources.csv").write_text(perf_csv, encoding="utf-8")
    if solver_steps is not None:
        (root / "solver_steps.csv").write_text(solver_steps, encoding="utf-8")


def test_bitwise_identical_ignores_transient_json_and_performance_telemetry(tmp_path: Path) -> None:
    run_a = tmp_path / "run_a"
    run_b = tmp_path / "run_b"
    scalars = "step,time,mx,my,mz,E_total\n0,0.0,1.0,0.0,0.0,-1.5e-18\n1,2e-14,0.999,0.01,0.0,-1.49e-18\n"
    _write_run(
        run_a,
        scalars=scalars,
        m_final={"values": [0.999, 0.01, 0.0], "session_id": "sess-a", "run_id": "run-a"},
        perf_csv="timestamp_utc,host_rss_mb\n2026-12-05T08:00:00Z,512.0\n",
        solver_steps="step,residual,wall_time_ms\n1,1.25e-14,1.23\n",
    )
    _write_run(
        run_b,
        scalars=scalars,
        m_final={"values": [0.999, 0.01, 0.0], "session_id": "sess-b", "run_id": "run-b"},
        perf_csv="timestamp_utc,host_rss_mb\n2026-12-05T08:00:05Z,538.4\n",
        solver_steps="step,residual,wall_time_ms\n1,1.25e-14,1.89\n",
    )
    stdout_a = {
        "status": "completed",
        "artifact_dir": str(run_a),
        "workspace_dir": "/tmp/ws_a",
        "session_id": "sess-a",
        "reservation_id": "res-a",
        "selection_reason": "auto-a",
        "wall_time_s": 1.11,
        "final_energy": -1.49e-18,
    }
    stdout_b = {
        "status": "completed",
        "artifact_dir": str(run_b),
        "workspace_dir": "/tmp/ws_b",
        "session_id": "sess-b",
        "reservation_id": "res-b",
        "selection_reason": "auto-b",
        "wall_time_s": 1.47,
        "final_energy": -1.49e-18,
    }

    comp = compare_run_outputs(run_a, run_b, stdout_json_a=stdout_a, stdout_json_b=stdout_b)
    assert comp.passed is True
    assert comp.bitwise_identical is True
    assert comp.max_abs_diff == 0.0
    assert comp.mismatches == []
    assert "scalars.csv" in comp.compared_files
    assert "m_final.json" in comp.compared_files
    assert "solver_steps.csv" in comp.compared_files
    assert "performance/resources.csv" not in comp.compared_files


def test_physics_scalar_drift_fails_closed(tmp_path: Path) -> None:
    run_a = tmp_path / "run_a"
    run_b = tmp_path / "run_b"
    _write_run(
        run_a,
        scalars="step,time,mx\n1,2e-14,0.9990000000000001\n",
        m_final={"values": [0.999, 0.01, 0.0]},
    )
    _write_run(
        run_b,
        scalars="step,time,mx\n1,2e-14,0.9990000000000002\n",
        m_final={"values": [0.999, 0.01, 0.0]},
    )

    comp = compare_run_outputs(run_a, run_b)
    assert comp.passed is False
    assert comp.bitwise_identical is False
    assert comp.max_abs_diff > 0.0
    assert any("scalars.csv" in item for item in comp.mismatches)


def test_resolve_artifact_dir_prefers_stdout_json(tmp_path: Path) -> None:
    fallback = tmp_path / "fallback"
    actual = tmp_path / "actual"
    assert _resolve_artifact_dir({"artifact_dir": str(actual)}, fallback) == actual
    assert _resolve_artifact_dir({"artifact_dir": ""}, fallback) == fallback
    assert _resolve_artifact_dir(None, fallback) == fallback
