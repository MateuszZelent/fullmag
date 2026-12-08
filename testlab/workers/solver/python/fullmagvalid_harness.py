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
import math
import os
import re
from pathlib import Path
from typing import Any

FDM_CUDA_FP32_PRECISION_POLICY_ID = (
    "fullmag.fdm.cuda.precision.single_storage_fp64_reduction.v1"
)

_SI_UNIT_MULTIPLIERS: dict[str, float] = {
    "fs": 1e-15,
    "ps": 1e-12,
    "ns": 1e-9,
    "us": 1e-6,
    "\u00b5s": 1e-6,
    "\u03bcs": 1e-6,
    "ms": 1e-3,
    "s": 1.0,
    "nm": 1e-9,
    "um": 1e-6,
    "\u00b5m": 1e-6,
    "\u03bcm": 1e-6,
    "mm": 1e-3,
    "m": 1.0,
    "GHz": 1e9,
    "MHz": 1e6,
    "kHz": 1e3,
    "Hz": 1.0,
    "mT": 1e-3,
    "uT": 1e-6,
    "\u00b5T": 1e-6,
    "\u03bcT": 1e-6,
    "T": 1.0,
}

_SI_UNIT_MULTIPLIERS_LOWER: dict[str, float] = {
    k.lower(): v for k, v in _SI_UNIT_MULTIPLIERS.items()
}

_SCALAR_WITH_UNIT_RE = re.compile(
    r"^([+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?)\s*([A-Za-z\u00b5\u03bc]*)$"
)


def _lookup_si_multiplier(unit: str | None) -> float | None:
    if unit is None:
        return None
    cleaned = unit.strip()
    if not cleaned:
        return None
    if cleaned in _SI_UNIT_MULTIPLIERS:
        return _SI_UNIT_MULTIPLIERS[cleaned]
    return _SI_UNIT_MULTIPLIERS_LOWER.get(cleaned.lower())


def _parse_optional_float(raw: str | None) -> float | None:
    """Parse a scalar string with optional SI unit suffix into SI base float."""
    if raw is None:
        return None
    text = raw.strip()
    if not text:
        return None
    match = _SCALAR_WITH_UNIT_RE.match(text)
    if not match:
        return None
    num_str, unit_str = match.group(1), match.group(2)
    try:
        val = float(num_str)
    except ValueError:
        return None
    if not math.isfinite(val):
        return None
    if not unit_str:
        return val
    mult = _lookup_si_multiplier(unit_str)
    if mult is None:
        return None
    scaled = val * mult
    return scaled if math.isfinite(scaled) else None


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
        parsed_si = _parse_optional_float(str(spec["sweep_param_value"]))
        spec["sweep_param_numeric"] = parsed_si
        if parsed_si is not None:
            spec["sweep_param_si"] = parsed_si
    elif spec.get("sweep_param_si") is None and spec.get("sweep_param_numeric") is not None:
        try:
            raw_num = float(spec["sweep_param_numeric"])
            if math.isfinite(raw_num):
                unit_mult = _lookup_si_multiplier(
                    str(spec["sweep_param_unit"]) if spec.get("sweep_param_unit") is not None else None
                )
                if unit_mult is not None:
                    spec["sweep_param_si"] = raw_num * unit_mult
                elif spec.get("sweep_param_value") is not None:
                    parsed_val = _parse_optional_float(str(spec["sweep_param_value"]))
                    spec["sweep_param_si"] = parsed_val if parsed_val is not None else raw_num
                else:
                    spec["sweep_param_si"] = raw_num
        except (TypeError, ValueError):
            pass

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
    if any((not c.get("passed", False)) and c.get("severity", "error") != "warning" for c in checks):
        return "diverged"
    if any((not c.get("passed", False)) and c.get("severity") == "warning" for c in checks):
        return "warning"
    return "verified"


def _resolve_lane(resolved: dict[str, Any] | None) -> str | None:
    if not resolved:
        return None
    disc = str(resolved.get("discretization") or "").strip().lower()
    dev = str(resolved.get("device") or "").strip().lower()
    if disc not in ("fdm", "fdm_multilayer", "fem") or dev not in ("cpu", "gpu"):
        return None
    disc_prefix = "fem" if disc == "fem" else "fdm"
    return f"{disc_prefix}_{dev}"


def _precision_policy_id(resolved: dict[str, Any] | None) -> str | None:
    if not resolved:
        return None
    disc = str(resolved.get("discretization") or "").strip().lower()
    dev = str(resolved.get("device") or "").strip().lower()
    prec = str(resolved.get("precision") or "").strip().lower()
    if not disc or not dev or not prec:
        return None
    if disc != "fem" and dev == "gpu" and prec == "single":
        return FDM_CUDA_FP32_PRECISION_POLICY_ID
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
    """Persist observables.json, optional series.json, and fullmag_execution.json.

    Never fabricates ``resolved_solver_spec`` from requested ``spec``: callers must
    pass exact runtime provenance via ``resolved_spec``, otherwise
    ``resolved_solver_spec`` is recorded as ``None`` (unverified provenance).
    """
    _ = spec  # Requested spec is intentionally never copied into resolved provenance.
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
    effective_resolved: dict[str, Any] | None = None
    if isinstance(resolved_spec, dict) and len(resolved_spec) > 0:
        effective_resolved = dict(resolved_spec)
        derived_policy = _precision_policy_id(effective_resolved)
        if derived_policy is not None:
            effective_resolved.setdefault("fdm_precision_policy", derived_policy)

    exec_payload: dict[str, Any] = {
        "target_execution_id": target_execution_id or os.environ.get("TESTLAB_TARGET_EXECUTION_ID"),
        "resolved_lane": _resolve_lane(effective_resolved),
        "resolved_solver_spec": effective_resolved,
        "provenance_verified": effective_resolved is not None,
        "fidelity_status": _compute_fidelity_status(checks),
        "fidelity_checks": checks,
        "unsupported_reason": unsupported_reason,
        "recorded_at_utc": _dt.datetime.now(_dt.timezone.utc).isoformat(),
    }
    exec_path = target / "fullmag_execution.json"
    exec_path.write_text(json.dumps(exec_payload, indent=2) + "\n", encoding="utf-8")
    return exec_path
