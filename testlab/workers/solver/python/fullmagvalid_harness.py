"""FullMagValid v3 Python Execution Harness.

Provides a lightweight, stdlib-only helper imported by generated and user-edited
Fullmag solver study scripts so every variant receives structured solver
configuration (discretization, device, precision, FEM demag/Airbox, integrator,
sweep point) and emits canonical observables, time/space series, resolved
solver provenance, and experiment fidelity checks.
"""
from __future__ import annotations

import datetime as _dt
import json
import os
from pathlib import Path
from typing import Any


def _parse_optional_float(raw: str | None) -> float | None:
    if raw is None:
        return None
    text = raw.strip()
    if not text:
        return None
    # Strip trailing SI unit suffixes (fs, ps, ns, nm) when parsing numeric sweep value.
    cleaned = text
    for suffix in ("fs", "ps", "ns", "us", "ms", "nm", "um", "mm", "m"):
        if cleaned.lower().endswith(suffix) and len(cleaned) > len(suffix):
            candidate = cleaned[: -len(suffix)].strip()
            try:
                return float(candidate)
            except ValueError:
                pass
    try:
        return float(cleaned)
    except ValueError:
        return None


def load_solver_spec() -> dict[str, Any]:
    """Load requested SolverExecutionSpec from FullMagValid worker environment."""
    spec: dict[str, Any] = {}
    raw_json = os.environ.get("FULLMAGVALID_SOLVER_SPEC_JSON", "").strip()
    if raw_json:
        try:
            parsed = json.loads(raw_json)
            if isinstance(parsed, dict):
                spec.update(parsed)
        except json.JSONDecodeError:
            pass

    def _override(env_key: str, spec_key: str) -> None:
        val = os.environ.get(env_key, "").strip()
        if val:
            spec[spec_key] = val

    _override("FULLMAGVALID_SOLVER_ENGINE", "engine")
    _override("FULLMAGVALID_DISCRETIZATION", "discretization")
    _override("FULLMAGVALID_DEVICE", "device")
    _override("FULLMAGVALID_PRECISION", "precision")
    _override("FULLMAGVALID_EXECUTION_MODE", "execution_mode")
    _override("FULLMAGVALID_FEM_DEMAG", "fem_demag")
    _override("FULLMAGVALID_INTEGRATOR", "integrator")
    _override("FULLMAGVALID_RELAXATION", "relaxation")
    _override("FULLMAGVALID_SWEEP_PARAM", "sweep_param_name")
    _override("FULLMAGVALID_SWEEP_VALUE", "sweep_param_value")

    lane = os.environ.get("TESTLAB_REQUESTED_LANE", "").strip().lower()
    if lane in ("fdm_cpu", "fdm_gpu", "fem_cpu", "fem_gpu"):
        disc_part, dev_part = lane.split("_", 1)
        spec.setdefault("discretization", disc_part)
        spec.setdefault("device", dev_part)

    spec.setdefault("engine", "fullmag")
    spec.setdefault("discretization", "fdm")
    spec.setdefault("device", "cpu")
    spec.setdefault("precision", "double")
    spec.setdefault("execution_mode", "strict")

    if spec.get("sweep_param_numeric") is None and spec.get("sweep_param_value") is not None:
        spec["sweep_param_numeric"] = _parse_optional_float(str(spec["sweep_param_value"]))

    return spec


def record_fidelity_check(
    checks: list[dict[str, Any]],
    *,
    check_id: str,
    label: str,
    expected: Any,
    observed: Any,
    passed: bool,
    severity: str = "error",
    source_line: int | None = None,
    detail: str | None = None,
) -> dict[str, Any]:
    """Append a structured experiment fidelity check record."""
    item: dict[str, Any] = {
        "check_id": check_id,
        "label": label,
        "expected": expected,
        "observed": observed,
        "passed": bool(passed),
        "severity": "warning" if severity == "warning" else "error",
    }
    if source_line is not None:
        item["source_line"] = int(source_line)
    if detail is not None:
        item["detail"] = str(detail)
    checks.append(item)
    return item


def _compute_fidelity_status(checks: list[dict[str, Any]]) -> str:
    if not checks:
        return "not_applicable"
    if any((not c.get("passed", False)) and c.get("severity", "error") == "error" for c in checks):
        return "diverged"
    if any((not c.get("passed", False)) and c.get("severity") == "warning" for c in checks):
        return "warning"
    return "verified"


def _resolve_lane(spec: dict[str, Any]) -> str:
    disc = str(spec.get("discretization") or "fdm").lower()
    dev = str(spec.get("device") or "cpu").lower()
    disc_prefix = "fem" if disc == "fem" else "fdm"
    dev_suffix = "gpu" if dev == "gpu" else "cpu"
    return f"{disc_prefix}_{dev_suffix}"


def _precision_policy_id(spec: dict[str, Any]) -> str:
    disc = str(spec.get("discretization") or "fdm").lower()
    dev = str(spec.get("device") or "cpu").lower()
    prec = str(spec.get("precision") or "double").lower()
    if disc != "fem" and dev == "gpu" and prec == "single":
        return "single_storage_fp64_reduction.v1"
    return "full_double.v1"


def save_study_results(
    *,
    out_dir: str | Path,
    spec: dict[str, Any],
    observables: dict[str, Any],
    series: dict[str, Any] | None = None,
    fidelity_checks: list[dict[str, Any]] | None = None,
    resolved_spec: dict[str, Any] | None = None,
    target_execution_id: str | None = None,
    unsupported_reason: str | None = None,
) -> Path:
    """Persist observables.json, optional series.json, and fullmag_execution.json."""
    target = Path(out_dir)
    target.mkdir(parents=True, exist_ok=True)

    (target / "observables.json").write_text(
        json.dumps(observables, indent=2, sort_keys=True) + "\n",
        encoding="utf-8",
    )

    if series is not None:
        (target / "series.json").write_text(
            json.dumps(series, indent=2) + "\n",
            encoding="utf-8",
        )

    checks = list(fidelity_checks or [])
    effective_resolved = dict(resolved_spec or {})
    effective_resolved.setdefault("engine", spec.get("engine", "fullmag"))
    effective_resolved.setdefault("discretization", spec.get("discretization", "fdm"))
    effective_resolved.setdefault("device", spec.get("device", "cpu"))
    effective_resolved.setdefault("precision", spec.get("precision", "double"))
    effective_resolved.setdefault("fdm_precision_policy", _precision_policy_id(effective_resolved))
    if spec.get("execution_mode") is not None:
        effective_resolved.setdefault("execution_mode", spec["execution_mode"])
    if spec.get("fem_demag") is not None:
        effective_resolved.setdefault("fem_demag", spec["fem_demag"])
    if spec.get("integrator") is not None:
        effective_resolved.setdefault("integrator", spec["integrator"])
    if spec.get("relaxation") is not None:
        effective_resolved.setdefault("relaxation", spec["relaxation"])

    exec_payload: dict[str, Any] = {
        "target_execution_id": target_execution_id or os.environ.get("TESTLAB_TARGET_EXECUTION_ID"),
        "resolved_lane": _resolve_lane(effective_resolved),
        "resolved_solver_spec": effective_resolved,
        "fidelity_status": _compute_fidelity_status(checks),
        "fidelity_checks": checks,
        "unsupported_reason": unsupported_reason,
        "recorded_at_utc": _dt.datetime.now(_dt.timezone.utc).isoformat(),
    }
    exec_path = target / "fullmag_execution.json"
    exec_path.write_text(json.dumps(exec_payload, indent=2) + "\n", encoding="utf-8")
    return exec_path
