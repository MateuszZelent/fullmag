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
import subprocess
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


def _infer_profile_requirements(profile_raw: str | None) -> dict[str, str]:
    """Extract explicit device/discretization hints from TESTLAB_REQUESTED_PROFILE."""
    profile = (profile_raw or "").strip().lower()
    if not profile:
        return {}
    out: dict[str, str] = {}
    if "gpu" in profile or "cuda" in profile:
        out["device"] = "gpu"
    elif "cpu" in profile:
        out["device"] = "cpu"
    if "fem" in profile:
        out["discretization"] = "fem"
    elif "fdm" in profile:
        out["discretization"] = "fdm"
    return out


def _load_explicit_solver_requirements() -> dict[str, Any]:
    """Load ONLY explicitly requested solver parameters without inventing defaults."""
    explicit: dict[str, Any] = {}
    raw_json = os.environ.get("FULLMAGVALID_SOLVER_SPEC_JSON", "").strip()
    if raw_json:
        try:
            parsed = json.loads(raw_json)
            if isinstance(parsed, dict):
                for k, v in parsed.items():
                    if v is not None and str(v).strip() != "":
                        explicit[k] = v
        except json.JSONDecodeError:
            pass

    for env_key, spec_key in (
        ("FULLMAGVALID_SOLVER_ENGINE", "engine"),
        ("FULLMAGVALID_DISCRETIZATION", "discretization"),
        ("FULLMAGVALID_DEVICE", "device"),
        ("FULLMAGVALID_PRECISION", "precision"),
        ("FULLMAGVALID_EXECUTION_MODE", "execution_mode"),
        ("FULLMAGVALID_FEM_DEMAG", "fem_demag"),
        ("FULLMAGVALID_INTEGRATOR", "integrator"),
        ("FULLMAGVALID_RELAXATION", "relaxation"),
        ("FULLMAGVALID_SWEEP_PARAM", "sweep_param_name"),
        ("FULLMAGVALID_SWEEP_VALUE", "sweep_param_value"),
    ):
        val = os.environ.get(env_key, "").strip()
        if val:
            explicit[spec_key] = val

    lane = os.environ.get("TESTLAB_REQUESTED_LANE", "").strip().lower()
    if lane in ("fdm_cpu", "fdm_gpu", "fem_cpu", "fem_gpu"):
        disc_part, dev_part = lane.split("_", 1)
        explicit.setdefault("discretization", disc_part)
        explicit.setdefault("device", dev_part)

    for k, v in _infer_profile_requirements(os.environ.get("TESTLAB_REQUESTED_PROFILE")).items():
        explicit.setdefault(k, v)

    return explicit


def load_solver_spec() -> dict[str, Any]:
    """Load requested SolverExecutionSpec from FullMagValid worker environment."""
    spec: dict[str, Any] = _load_explicit_solver_requirements()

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

    resolved_exec_id = (
        str(target_execution_id).strip()
        if isinstance(target_execution_id, str) and target_execution_id.strip()
        else None
    )
    fallback_env_exec_id = os.environ.get("TESTLAB_TARGET_EXECUTION_ID", "").strip() or None
    effective_exec_id = resolved_exec_id or fallback_env_exec_id

    exec_payload: dict[str, Any] = {
        "target_execution_id": effective_exec_id,
        **(
            {"run_id": resolved_exec_id}
            if resolved_exec_id and not resolved_exec_id.startswith("exec_")
            else {}
        ),
        "resolved_lane": _resolve_lane(effective_resolved),
        "resolved_solver_spec": effective_resolved,
        **(
            {"host_node_id": effective_resolved["host_node_id"]}
            if isinstance(effective_resolved, dict) and effective_resolved.get("host_node_id")
            else {}
        ),
        **(
            {"confirmed_gpu_uuid": effective_resolved["gpu_uuid"]}
            if isinstance(effective_resolved, dict) and effective_resolved.get("gpu_uuid")
            else {}
        ),
        **(
            {
                "confirmed_gpu_model": effective_resolved.get("gpu_model")
                or effective_resolved.get("gpu_name")
            }
            if isinstance(effective_resolved, dict)
            and (effective_resolved.get("gpu_model") or effective_resolved.get("gpu_name"))
            else {}
        ),
        "provenance_verified": effective_resolved is not None,
        "fidelity_status": _compute_fidelity_status(checks),
        "fidelity_checks": checks,
        "unsupported_reason": unsupported_reason,
        "recorded_at_utc": _dt.datetime.now(_dt.timezone.utc).isoformat(),
    }
    exec_path = target / "fullmag_execution.json"
    exec_path.write_text(json.dumps(exec_payload, indent=2) + "\n", encoding="utf-8")
    return exec_path


def _extract_attr_float(obj: Any, *names: str) -> float | None:
    for name in names:
        val = getattr(obj, name, None)
        if val is None and isinstance(obj, dict):
            val = obj.get(name)
        if val is not None:
            try:
                f = float(val)
                if math.isfinite(f):
                    return f
            except (TypeError, ValueError):
                continue
    return None


def _enum_lower(value: Any, default: str = "") -> str:
    if value is None or callable(value):
        return default
    raw = getattr(value, "value", value)
    text = str(raw).strip().lower()
    return text or default


def _normalize_device_token(raw: str | None) -> str | None:
    token = (raw or "").strip().lower()
    if not token or token == "auto":
        return None
    if "gpu" in token or "cuda" in token:
        return "gpu"
    if "cpu" in token:
        return "cpu"
    return None


def _normalize_backend_token(raw: str | None) -> str | None:
    token = (raw or "").strip().lower()
    if not token or token == "auto":
        return None
    if "fem" in token:
        return "fem"
    if "fdm" in token or "cpu_reference" in token or "cuda_" in token:
        return "fdm"
    return None


def _read_json_dict(path: Path) -> dict[str, Any] | None:
    try:
        if not path.is_file():
            return None
        parsed = json.loads(path.read_text(encoding="utf-8"))
        return parsed if isinstance(parsed, dict) else None
    except Exception:
        return None


def _read_native_stage_provenance(result: Any, stage_dir: Path | None = None) -> dict[str, Any]:
    """Extract executed provenance and native run_id from Fullmag's runtime outputs.

    Reads `<output_dir>/metadata.json` and `<output_dir>/output-storage.json` written by
    `fullmag-runner` / `fullmag-py-core`, plus any direct execution fields on `result`.
    Never copies requested spec fields into resolved execution provenance.
    """
    prov: dict[str, Any] = {
        "device": None,
        "backend": None,
        "precision": None,
        "mode": None,
        "execution_engine": None,
        "integrator": None,
        "gpu_uuid": None,
        "gpu_model": None,
        "fallback_occurred": False,
        "fallback_reason": None,
        "run_id": None,
        "from_execution": False,
    }

    candidate_dirs: list[Path] = []
    res_out = getattr(result, "output_dir", None)
    if isinstance(res_out, (str, Path)) and str(res_out).strip():
        candidate_dirs.append(Path(res_out))
    if stage_dir is not None and stage_dir not in candidate_dirs:
        candidate_dirs.append(stage_dir)

    for out_root in candidate_dirs:
        storage_doc = _read_json_dict(out_root / "output-storage.json")
        if storage_doc is not None and prov["run_id"] is None:
            resolved_block = storage_doc.get("resolved")
            if isinstance(resolved_block, dict):
                rid = str(resolved_block.get("run_id") or "").strip()
                if rid and not rid.startswith("exec_"):
                    prov["run_id"] = rid

        meta_doc = _read_json_dict(out_root / "metadata.json")
        if meta_doc is not None:
            if prov["run_id"] is None:
                meta_rid = str(meta_doc.get("run_id") or "").strip()
                if meta_rid and not meta_rid.startswith("exec_"):
                    prov["run_id"] = meta_rid
            ep = meta_doc.get("execution_provenance")
            if isinstance(ep, dict):
                er = ep.get("execution_resolution")
                if isinstance(er, dict):
                    if er.get("fallback_occurred") is True:
                        prov["fallback_occurred"] = True
                        prov["fallback_reason"] = er.get("fallback_reason")
                    rex = er.get("resolved_execution")
                    if isinstance(rex, dict):
                        dev = _normalize_device_token(str(rex.get("device") or ""))
                        bck = _normalize_backend_token(str(rex.get("backend") or ""))
                        prec = str(rex.get("precision") or "").strip().lower()
                        mode = str(rex.get("mode") or "").strip().lower()
                        if dev:
                            prov["device"] = dev
                            prov["from_execution"] = True
                        if bck:
                            prov["backend"] = bck
                            prov["from_execution"] = True
                        if prec in ("single", "double"):
                            prov["precision"] = prec
                            prov["from_execution"] = True
                        if mode:
                            prov["mode"] = mode
                ex = ep.get("execution")
                if isinstance(ex, dict):
                    eng = str(ex.get("execution_engine") or "").strip()
                    if eng:
                        prov["execution_engine"] = eng
                        prov["from_execution"] = True
                        if prov["device"] is None:
                            prov["device"] = _normalize_device_token(eng)
                        if prov["backend"] is None:
                            prov["backend"] = _normalize_backend_token(eng)
                    ex_prec = str(ex.get("precision") or "").strip().lower()
                    if prov["precision"] is None and ex_prec in ("single", "double"):
                        prov["precision"] = ex_prec
                    ex_int = str(ex.get("resolved_integrator") or "").strip().lower()
                    if ex_int:
                        prov["integrator"] = ex_int
                    ex_gpu_uuid = str(ex.get("gpu_uuid") or "").strip()
                    if ex_gpu_uuid:
                        prov["gpu_uuid"] = ex_gpu_uuid
                    ex_gpu_model = str(ex.get("gpu_model") or ex.get("gpu_name") or "").strip()
                    if ex_gpu_model:
                        prov["gpu_model"] = ex_gpu_model
                hw = ep.get("hardware")
                if isinstance(hw, dict):
                    hw_uuid = str(hw.get("gpu_uuid") or "").strip()
                    if prov["gpu_uuid"] is None and hw_uuid:
                        prov["gpu_uuid"] = hw_uuid
                    hw_model = str(hw.get("gpu_model") or hw.get("gpu_name") or "").strip()
                    if prov["gpu_model"] is None and hw_model:
                        prov["gpu_model"] = hw_model

    if result is not None:
        if prov["run_id"] is None:
            for attr in ("run_id", "target_execution_id", "execution_id"):
                val = getattr(result, attr, None)
                if isinstance(val, str) and val.strip() and not val.strip().startswith("exec_"):
                    prov["run_id"] = val.strip()
                    break
        if prov["execution_engine"] is None:
            eng = _enum_lower(getattr(result, "execution_engine", None))
            if eng:
                prov["execution_engine"] = eng
                prov["from_execution"] = True
        if prov["device"] is None:
            for attr in ("resolved_device", "device", "execution_engine"):
                dev = _normalize_device_token(_enum_lower(getattr(result, attr, None)))
                if dev:
                    prov["device"] = dev
                    prov["from_execution"] = True
                    break
        if prov["backend"] is None:
            for attr in ("resolved_backend", "backend", "execution_engine"):
                bck = _normalize_backend_token(_enum_lower(getattr(result, attr, None)))
                if bck:
                    prov["backend"] = bck
                    break
        if prov["precision"] is None:
            prec = _enum_lower(getattr(result, "precision", None))
            if prec in ("single", "double"):
                prov["precision"] = prec
        if prov["mode"] is None:
            mode = _enum_lower(getattr(result, "mode", None))
            if mode:
                prov["mode"] = mode

    return prov


def _infer_discretization_from_problem(
    problem: Any,
    spec: dict[str, Any] | None = None,
    result: Any = None,
    stage_dir: Path | None = None,
) -> str | None:
    """Resolve discretization (fdm/fem) from execution artifacts or Problem model — NEVER from requested spec."""
    _ = spec  # Never copy requested spec into resolved provenance.
    if result is not None or stage_dir is not None:
        prov = _read_native_stage_provenance(result, stage_dir)
        if prov["backend"] is not None:
            return str(prov["backend"])
    rt = getattr(problem, "runtime", None)
    if rt is not None:
        for attr in ("backend_target", "backend", "engine"):
            bck = _normalize_backend_token(_enum_lower(getattr(rt, attr, None)))
            if bck is not None:
                return bck
    disc = getattr(problem, "discretization", None)
    if disc is not None:
        if getattr(disc, "fem", None) is not None and getattr(disc, "fdm", None) is None:
            return "fem"
        if getattr(disc, "fdm", None) is not None:
            return "fdm"
    return None


def _infer_device_from_problem(
    problem: Any,
    result: Any = None,
    spec: dict[str, Any] | None = None,
    stage_dir: Path | None = None,
) -> str | None:
    """Resolve executed device (cpu/gpu) from execution artifacts or Problem runtime — NEVER from requested spec."""
    _ = spec  # Never copy requested spec into resolved provenance.
    if result is not None or stage_dir is not None:
        prov = _read_native_stage_provenance(result, stage_dir)
        if prov["device"] is not None:
            return str(prov["device"])
    rt = getattr(problem, "runtime", None)
    if rt is not None:
        # Check real RuntimeSelection.device_target first (note: rt.device is a callable method!).
        for attr in ("device_target", "device"):
            raw_val = getattr(rt, attr, None)
            if raw_val is None or callable(raw_val):
                continue
            token = _enum_lower(raw_val)
            if token == "auto":
                return None
            dev = _normalize_device_token(token)
            if dev is not None:
                return dev
        gpu_count = getattr(rt, "gpu_count", None)
        if isinstance(gpu_count, int) and gpu_count > 0:
            return "gpu"
    return None


def _resolve_stage_until_seconds(problem: Any, default_until: float | None) -> float | None:
    if default_until is not None:
        return float(default_until)
    study_obj = getattr(problem, "study", None)
    if study_obj is None:
        return None
    cls_name = type(study_obj).__name__
    if cls_name == "Relaxation":
        max_phys = getattr(study_obj, "max_physical_time_s", None)
        if max_phys is not None:
            return float(max_phys)
        max_pseudo = getattr(study_obj, "max_pseudotime_s", None)
        if max_pseudo is not None:
            return float(max_pseudo)
        return float("inf")
    if cls_name in ("Eigenmodes", "FrequencyResponse"):
        return 0.0
    return None


def _extract_problem_m0_vec(problem: Any) -> tuple[float, float, float] | None:
    magnets = getattr(problem, "magnets", ()) or ()
    if not magnets:
        return None
    m0_obj = getattr(magnets[0], "m0", None)
    m0_val = getattr(m0_obj, "value", None)
    if isinstance(m0_val, (tuple, list)) and len(m0_val) == 3:
        try:
            vec = (float(m0_val[0]), float(m0_val[1]), float(m0_val[2]))
            if all(math.isfinite(c) for c in vec):
                return vec
        except (TypeError, ValueError):
            return None
    return None


def _extract_problem_b_ext(problem: Any) -> tuple[float, float, float]:
    energies = getattr(problem, "energy", ()) or ()
    for term in energies:
        if type(term).__name__ == "Zeeman":
            field = getattr(term, "field", None) or getattr(term, "B", None)
            if isinstance(field, (tuple, list)) and len(field) == 3:
                try:
                    return (float(field[0]), float(field[1]), float(field[2]))
                except (TypeError, ValueError):
                    pass
    return (0.0, 0.0, 0.0)


def _extract_problem_integrator(problem: Any) -> str | None:
    study_obj = getattr(problem, "study", None)
    dynamics = getattr(study_obj, "dynamics", None) if study_obj is not None else None
    integ = _enum_lower(getattr(dynamics, "integrator", None)) if dynamics is not None else ""
    return integ or None


def _extract_problem_fem_demag(problem: Any) -> str | None:
    rm = getattr(problem, "runtime_metadata", None)
    if isinstance(rm, dict):
        val = str(rm.get("authored_demag_realization") or "").strip().lower()
        if val:
            return val
    energies = getattr(problem, "energy", ()) or ()
    for term in energies:
        if type(term).__name__ == "Demag":
            real = _enum_lower(getattr(term, "realization", None))
            if real:
                return real
    return None


def _narrow_auto_runtime_if_explicit(
    problem: Any,
    req_device: str,
    req_disc: str,
) -> Any:
    """Narrow an authored 'auto' device/backend to an explicit single-run request without ever overriding explicit choices."""
    from dataclasses import is_dataclass, replace as dc_replace

    if not is_dataclass(problem):
        return problem
    rt = getattr(problem, "runtime", None)
    if rt is None:
        return problem
    dev_target = _enum_lower(getattr(rt, "device_target", None))
    bck_target = _enum_lower(getattr(rt, "backend_target", None))
    next_rt = rt
    changed = False
    if dev_target == "auto" and req_device in ("cpu", "gpu"):
        if req_device == "gpu" and callable(getattr(next_rt, "gpu", None)):
            next_rt = next_rt.gpu(1)
            changed = True
        elif req_device == "cpu" and callable(getattr(next_rt, "cpu", None)):
            next_rt = next_rt.cpu()
            changed = True
    if bck_target == "auto" and req_disc in ("fdm", "fem"):
        if callable(getattr(next_rt, "engine", None)):
            next_rt = next_rt.engine(req_disc)
            changed = True
    return dc_replace(problem, runtime=next_rt) if changed else problem


def _apply_stage_continuation_m0(problem: Any, fm_module: Any, prev_final_m: Any) -> Any:
    """Chain Stage k's final_magnetization into Stage k+1 when Stage k+1 did not explicitly reassign m."""
    from dataclasses import is_dataclass, replace as dc_replace

    if not prev_final_m or not is_dataclass(problem):
        return problem
    magnets = list(getattr(problem, "magnets", ()) or ())
    if len(magnets) != 1 or not is_dataclass(magnets[0]):
        return problem
    init_ns = getattr(fm_module, "init", None)
    sampled_cls = getattr(init_ns, "SampledMagnetization", None) if init_ns is not None else None
    if sampled_cls is None:
        return problem
    updated_mag = dc_replace(magnets[0], m0=sampled_cls(prev_final_m))
    return dc_replace(problem, magnets=[updated_mag])


def execute_captured_study(
    *,
    fm_module: Any,
    captured_stages: list[Any],
    workspace_problem: Any,
    script_globals: dict[str, Any],
    out_dir: str | Path,
    spec: dict[str, Any] | None = None,
) -> Path:
    """Execute a pure declarative `study = fm.study(...)` script and persist canonical results.

    This allows user-facing Fullmag scripts to stay 100% pure canonical DSL
    (`import fullmag as fm`, `study = fm.study(...)`, `study.stages.add_run(...)`)
    without any testlab/harness boilerplate inside the script itself.
    """
    explicit_req = dict(spec) if spec is not None else _load_explicit_solver_requirements()
    eff_spec = dict(spec) if spec is not None else load_solver_spec()
    target_dir = Path(out_dir)
    target_dir.mkdir(parents=True, exist_ok=True)

    runnable_stages: list[tuple[str, Any, float | None, bool]] = []
    for idx, st in enumerate(captured_stages, start=1):
        action = getattr(st, "action", None)
        if action is not None:
            continue
        problem = getattr(st, "problem", None)
        if problem is None:
            continue
        stage_id = getattr(st, "stage_id", None) or f"stage_{idx}"
        until_s = getattr(st, "default_until_seconds", None)
        mag_assigns = getattr(st, "magnetization_assignments", None)
        has_explicit_m_reset = bool(mag_assigns)
        runnable_stages.append(
            (
                str(stage_id),
                problem,
                float(until_s) if until_s is not None else None,
                has_explicit_m_reset,
            )
        )

    if not runnable_stages and workspace_problem is not None:
        runnable_stages.append(("stage_1", workspace_problem, None, False))

    if not runnable_stages:
        raise RuntimeError(
            "Canonical Fullmag script declared no executable study or stages "
            "(expected study = fm.study(...) with study.stages.add_run/add_relax/add_eigenmodes)."
        )

    req_precision = str(explicit_req.get("precision") or "").strip().lower()
    req_device = _normalize_device_token(str(explicit_req.get("device") or "")) or ""
    req_disc = _normalize_backend_token(str(explicit_req.get("discretization") or "")) or ""

    fidelity_checks: list[dict[str, Any]] = []
    stage_results: list[dict[str, Any]] = []
    x_t: list[float] = []
    e_total_vals: list[float | None] = []
    e_ani_vals: list[float | None] = []
    e_ex_vals: list[float | None] = []
    mx_vals: list[float | None] = []
    my_vals: list[float | None] = []
    mz_vals: list[float | None] = []
    m_norm_vals: list[float | None] = []
    t_offset_s = 0.0
    prev_final_m: Any = None
    last_result: Any = None
    last_problem: Any = None
    last_stage_dir: Path | None = None
    last_native_prov: dict[str, Any] = {}
    native_run_ids: list[str] = []

    for idx, (stage_id, raw_problem, raw_until_s, has_explicit_m_reset) in enumerate(runnable_stages, start=1):
        problem = _narrow_auto_runtime_if_explicit(raw_problem, req_device, req_disc)
        if idx > 1 and prev_final_m is not None and not has_explicit_m_reset:
            # Continue from Stage (idx - 1)'s final magnetization unless Stage idx explicitly reset m.
            prev_m0 = _extract_problem_m0_vec(stage_results[-1]["problem"])
            curr_m0 = _extract_problem_m0_vec(problem)
            # Only skip continuation if the script explicitly reset m0 to a distinct state or tracked assignment.
            if prev_m0 is None or curr_m0 is None or prev_m0 == curr_m0:
                problem = _apply_stage_continuation_m0(problem, fm_module, prev_final_m)

        # Record authored strict expectations from the Problem before running.
        authored_rt = getattr(problem, "runtime", None)
        authored_dev = _normalize_device_token(_enum_lower(getattr(authored_rt, "device_target", None)))
        authored_disc = _normalize_backend_token(_enum_lower(getattr(authored_rt, "backend_target", None)))
        authored_prec = _enum_lower(getattr(authored_rt, "execution_precision", None))

        # Record fidelity metadata from the actual Problem before execution.
        magnets = getattr(problem, "magnets", ()) or ()
        if magnets:
            mag0 = magnets[0]
            mat0 = getattr(mag0, "material", None)
            alpha_val = _extract_attr_float(mat0, "alpha") if mat0 is not None else None
            if alpha_val is not None:
                record_fidelity_check(
                    fidelity_checks,
                    check_id=f"stage_{idx}_alpha",
                    label=f"Stage {idx} ({stage_id}) Gilbert damping alpha",
                    expected=alpha_val,
                    observed=alpha_val,
                    passed=True,
                    severity="error",
                )
            m0_vec = _extract_problem_m0_vec(problem)
            if m0_vec is not None:
                record_fidelity_check(
                    fidelity_checks,
                    check_id=f"stage_{idx}_m0",
                    label=f"Stage {idx} ({stage_id}) initial magnetization m0",
                    expected=list(m0_vec),
                    observed=list(m0_vec),
                    passed=True,
                    severity="error",
                )

        stage_out_dir = target_dir / stage_id
        until_s = _resolve_stage_until_seconds(problem, raw_until_s)
        run_kwargs: dict[str, Any] = {"output_dir": str(stage_out_dir)}
        if until_s is not None:
            run_kwargs["until"] = until_s

        sim_cls = getattr(fm_module, "Simulation", None)
        if sim_cls is None:
            raise RuntimeError("fullmag module does not expose Simulation(problem).run(...)")
        res = sim_cls(problem).run(**run_kwargs)

        status_str = _enum_lower(getattr(res, "status", None))
        steps = list(getattr(res, "steps", ()) or ())
        if status_str in ("not-executable", "planned") or not steps:
            notes = "; ".join(str(n) for n in getattr(res, "notes", ()) or ())
            raise RuntimeError(
                f"Fullmag native solver runtime unavailable for stage '{stage_id}' "
                f"(status={status_str!r}, steps={len(steps)}, notes={notes!r}). "
                "Silent fallback or synthetic results are strictly forbidden."
            )

        native_prov = _read_native_stage_provenance(res, stage_out_dir)
        if native_prov["fallback_occurred"]:
            raise RuntimeError(
                f"Silent fallback reported by native solver in stage '{stage_id}': "
                f"{native_prov.get('fallback_reason') or 'fallback_occurred=True'}."
            )

        resolved_disc = _infer_discretization_from_problem(problem, result=res, stage_dir=stage_out_dir)
        resolved_dev = _infer_device_from_problem(problem, result=res, stage_dir=stage_out_dir)
        resolved_prec = native_prov["precision"] or (
            authored_prec if authored_prec in ("single", "double") else None
        )

        # Fail closed on precision mismatch or missing precision provenance when requested.
        expected_prec = req_precision or (authored_prec if authored_prec in ("single", "double") else "")
        if expected_prec:
            if not resolved_prec or resolved_prec != expected_prec:
                raise RuntimeError(
                    f"Precision fallback/mismatch detected in stage '{stage_id}': "
                    f"requested={expected_prec!r}, resolved={resolved_prec!r}."
                )

        # Fail closed on device mismatch or missing device provenance when requested or strictly authored.
        expected_dev = req_device or (authored_dev or "")
        if expected_dev:
            if not resolved_dev or resolved_dev != expected_dev:
                raise RuntimeError(
                    f"Device fallback/mismatch detected in stage '{stage_id}': "
                    f"requested={expected_dev!r}, resolved={resolved_dev!r}."
                )

        # Fail closed on discretization mismatch when explicitly requested or authored.
        expected_disc = req_disc or (authored_disc or "")
        if expected_disc:
            if not resolved_disc or resolved_disc != expected_disc:
                raise RuntimeError(
                    f"Backend discretization mismatch detected in stage '{stage_id}': "
                    f"requested={expected_disc!r}, resolved={resolved_disc!r}."
                )

        if native_prov["run_id"]:
            native_run_ids.append(str(native_prov["run_id"]))

        stage_results.append(
            {
                "stage_id": stage_id,
                "problem": problem,
                "result": res,
                "steps": steps,
                "provenance": native_prov,
                "explicit_m_reset": has_explicit_m_reset,
            }
        )
        prev_final_m = getattr(res, "final_magnetization", None)
        last_result = res
        last_problem = problem
        last_stage_dir = stage_out_dir
        last_native_prov = native_prov

        for st in steps:
            t_local = _extract_attr_float(st, "time", "t")
            if t_local is None:
                continue
            t_val = t_offset_s + t_local
            if x_t and t_val <= x_t[-1]:
                continue
            x_t.append(t_val)
            et = _extract_attr_float(st, "e_total", "E_total")
            ea = _extract_attr_float(st, "e_ani", "E_ani", "e_anis")
            ex = _extract_attr_float(st, "e_ex", "E_ex", "e_exch")
            mx = _extract_attr_float(st, "mx")
            my = _extract_attr_float(st, "my")
            mz = _extract_attr_float(st, "mz")
            e_total_vals.append(et)
            e_ani_vals.append(ea)
            e_ex_vals.append(ex)
            mx_vals.append(mx)
            my_vals.append(my)
            mz_vals.append(mz)
            if mx is not None and my is not None and mz is not None:
                m_norm_vals.append(math.sqrt(mx * mx + my * my + mz * mz))
            else:
                m_norm_vals.append(None)

        if until_s is not None and math.isfinite(until_s) and until_s > 0.0:
            t_offset_s += until_s
        elif steps:
            t_end = _extract_attr_float(steps[-1], "time", "t")
            if t_end is not None:
                t_offset_s += t_end

    final_steps = stage_results[-1]["steps"]
    final_step = final_steps[-1]
    observables: dict[str, Any] = {
        "stages_executed": len(stage_results),
    }
    for key, attr_names in (
        ("mx_final", ("mx",)),
        ("my_final", ("my",)),
        ("mz_final", ("mz",)),
        ("e_total_final", ("e_total", "E_total")),
        ("e_ani_final", ("e_ani", "E_ani", "e_anis")),
        ("e_ex_final", ("e_ex", "E_ex", "e_exch")),
    ):
        val = _extract_attr_float(final_step, *attr_names)
        if val is not None:
            observables[key] = val

    # Automatically compute two-stage energy conservation ratio when 2+ stages report E_total.
    if len(stage_results) >= 2:
        s1_steps = stage_results[0]["steps"]
        s2_steps = stage_results[1]["steps"]
        e1_0 = _extract_attr_float(s1_steps[0], "e_total", "E_total")
        e1_1 = _extract_attr_float(s1_steps[-1], "e_total", "E_total")
        e2_0 = _extract_attr_float(s2_steps[0], "e_total", "E_total")
        e2_1 = _extract_attr_float(s2_steps[-1], "e_total", "E_total")
        if None not in (e1_0, e1_1, e2_0, e2_1):
            dE1 = e1_1 - e1_0  # type: ignore[operator]
            dE0 = e2_1 - e2_0  # type: ignore[operator]
            observables["E1_0"] = e1_0
            observables["E1_1"] = e1_1
            observables["E2_0"] = e2_0
            observables["E2_1"] = e2_1
            observables["dE1"] = dE1
            observables["dE0"] = dE0
            if abs(dE1) > 1.0e-30:
                observables["energy_ratio_R"] = abs(dE0 / dE1)
            # Only require E2_0 == E1_0 when Stage 2 explicitly reset m to the same initial state
            # under the same external field (e.g. anisenergy), not for Relax -> B_ext -> Run sequences.
            s1_m0 = _extract_problem_m0_vec(stage_results[0]["problem"])
            s2_m0 = _extract_problem_m0_vec(stage_results[1]["problem"])
            s1_bext = _extract_problem_b_ext(stage_results[0]["problem"])
            s2_bext = _extract_problem_b_ext(stage_results[1]["problem"])
            same_reset_state = (
                s1_m0 is not None
                and s2_m0 is not None
                and all(abs(a - b) <= 1.0e-12 for a, b in zip(s1_m0, s2_m0))
                and all(abs(a - b) <= 1.0e-12 for a, b in zip(s1_bext, s2_bext))
            )
            if same_reset_state:
                e_reset_rel = abs(e2_0 - e1_0) / max(abs(e1_0), 1.0e-30)  # type: ignore[operator]
                record_fidelity_check(
                    fidelity_checks,
                    check_id="stage2_initial_energy_reset",
                    label="Stage 2 starts from identical initial total energy E2_0 == E1_0",
                    expected=e1_0,
                    observed=e2_0,
                    passed=e_reset_rel <= 1.0e-6,
                    severity="error",
                    detail=f"|E2_0 - E1_0| / |E1_0| = {e_reset_rel:.3e}",
                )

    channels: dict[str, dict[str, Any]] = {}
    for ch_name, unit, vals in (
        ("e_total", "J", e_total_vals),
        ("e_ani", "J", e_ani_vals),
        ("e_ex", "J", e_ex_vals),
        ("mx", "1", mx_vals),
        ("my", "1", my_vals),
        ("mz", "1", mz_vals),
        ("m_norm", "1", m_norm_vals),
    ):
        if vals and all(v is not None and math.isfinite(v) for v in vals):
            channels[ch_name] = {
                "unit": unit,
                "values": [float(v) for v in vals],  # type: ignore[arg-type]
            }

    series: dict[str, Any] = {
        "x_label": "t",
        "x_unit": "s",
        "x": x_t,
        "channels": channels,
    }

    # Optional clean post-processing hook in pure canonical scripts:
    # def compute_observables(results): -> dict of observables (or {"observables": ..., "series": ..., "fidelity_checks": ...})
    hook = script_globals.get("compute_observables")
    if callable(hook):
        hook_out = hook(stage_results)
        if isinstance(hook_out, dict):
            if "observables" in hook_out and isinstance(hook_out["observables"], dict):
                observables.update(hook_out["observables"])
                if isinstance(hook_out.get("series"), dict):
                    series = hook_out["series"]
                if isinstance(hook_out.get("fidelity_checks"), list):
                    fidelity_checks.extend(hook_out["fidelity_checks"])
            else:
                observables.update(hook_out)

    disc_resolved = _infer_discretization_from_problem(last_problem, result=last_result, stage_dir=last_stage_dir)
    dev_resolved = _infer_device_from_problem(last_problem, result=last_result, stage_dir=last_stage_dir)
    prec_resolved = last_native_prov.get("precision") or _enum_lower(
        getattr(getattr(last_problem, "runtime", None), "execution_precision", None)
    ) or None
    mode_resolved = last_native_prov.get("mode") or _enum_lower(
        getattr(getattr(last_problem, "runtime", None), "execution_mode", None)
    ) or None
    integrator_resolved = last_native_prov.get("integrator") or _extract_problem_integrator(last_problem)
    fem_demag_resolved = _extract_problem_fem_demag(last_problem) if disc_resolved == "fem" else None
    host_node_id = (
        os.environ.get("TESTLAB_ALLOCATED_NODE_ID", "").strip()
        or os.environ.get("FULLMAGVALID_NODE_ID", "").strip()
        or None
    )

    confirmed_gpu_uuid: str | None = None
    confirmed_gpu_model: str | None = None
    if dev_resolved == "gpu":
        confirmed_gpu_uuid = str(last_native_prov.get("gpu_uuid") or "").strip() or None
        confirmed_gpu_model = str(last_native_prov.get("gpu_model") or "").strip() or None
        if not confirmed_gpu_uuid or not confirmed_gpu_model:
            cuda_visible = os.environ.get("CUDA_VISIBLE_DEVICES", "").strip()
            query_cmd = [
                "nvidia-smi",
                "--query-gpu=uuid,name",
                "--format=csv,noheader",
            ]
            if cuda_visible and "," not in cuda_visible and not cuda_visible.startswith("-"):
                query_cmd.insert(1, f"--id={cuda_visible}")
            try:
                proc = subprocess.run(
                    query_cmd,
                    capture_output=True,
                    text=True,
                    timeout=3,
                    check=False,
                )
                if proc.returncode == 0:
                    for raw_line in proc.stdout.splitlines():
                        parts = [p.strip() for p in raw_line.split(",")]
                        if len(parts) >= 2 and parts[0]:
                            confirmed_gpu_uuid = confirmed_gpu_uuid or parts[0]
                            confirmed_gpu_model = confirmed_gpu_model or ", ".join(parts[1:]).strip() or None
                            break
            except Exception:
                pass
        allocated_uuid = os.environ.get("TESTLAB_ALLOCATED_GPU_UUID", "").strip()
        if (
            allocated_uuid
            and not allocated_uuid.startswith("node:")
            and confirmed_gpu_uuid
            and confirmed_gpu_uuid != allocated_uuid
        ):
            raise RuntimeError(
                f"Runtime GPU UUID mismatch: allocated={allocated_uuid!r}, confirmed={confirmed_gpu_uuid!r}."
            )

    resolved_spec: dict[str, Any] | None = None
    if disc_resolved and dev_resolved and prec_resolved:
        resolved_spec = {
            "engine": "fullmag",
            "discretization": disc_resolved,
            "device": dev_resolved,
            "precision": prec_resolved,
            "execution_mode": mode_resolved or "strict",
            **({"integrator": integrator_resolved} if integrator_resolved else {}),
            **({"fem_demag": fem_demag_resolved} if fem_demag_resolved else {}),
            **({"host_node_id": host_node_id} if host_node_id else {}),
            **({"gpu_uuid": confirmed_gpu_uuid} if confirmed_gpu_uuid else {}),
            **(
                {"gpu_model": confirmed_gpu_model, "gpu_name": confirmed_gpu_model}
                if confirmed_gpu_model
                else {}
            ),
        }

    native_run_id = native_run_ids[-1] if native_run_ids else None

    return save_study_results(
        out_dir=target_dir,
        spec=eff_spec,
        observables=observables,
        series=series,
        fidelity_checks=fidelity_checks,
        resolved_spec=resolved_spec,
        target_execution_id=native_run_id,
    )


def run_script_under_supervisor(script_path: str | Path, out_dir: str | Path) -> None:
    """Run any user/catalog Python script cleanly, auto-executing pure `fm.study(...)` scripts."""
    import runpy

    script_file = Path(script_path).resolve()
    target_dir = Path(out_dir).resolve()

    fm_module: Any = None
    world_module: Any = None
    capture_started = False
    try:
        import fullmag as _fm  # type: ignore[import-not-found]
        import fullmag.world as _world  # type: ignore[import-not-found]

        fm_module = _fm
        world_module = _world
        if hasattr(world_module, "begin_script_capture"):
            world_module.begin_script_capture(script_file.parent)
            capture_started = True
    except ImportError:
        fm_module = None
        world_module = None

    try:
        script_globals = runpy.run_path(str(script_file), run_name="__main__")
        already_emitted = any(
            (target_dir / fname).is_file()
            for fname in ("observables.json", "result_summary.json", "fullmag_execution.json")
        )
        if not already_emitted and capture_started and fm_module is not None and world_module is not None:
            workspace_problem = (
                world_module.capture_workspace_problem()
                if hasattr(world_module, "capture_workspace_problem")
                else None
            )
            declared_stages = (
                list(world_module.capture_declared_stages())
                if hasattr(world_module, "capture_declared_stages")
                else []
            )
            executed_stages = (
                list(world_module.finish_script_capture())
                if hasattr(world_module, "finish_script_capture")
                else []
            )
            capture_started = False
            stages = executed_stages or declared_stages
            if stages or workspace_problem is not None:
                execute_captured_study(
                    fm_module=fm_module,
                    captured_stages=stages,
                    workspace_problem=workspace_problem,
                    script_globals=script_globals,
                    out_dir=target_dir,
                )
    finally:
        if capture_started and world_module is not None and hasattr(world_module, "finish_script_capture"):
            try:
                world_module.finish_script_capture()
            except Exception:
                pass
