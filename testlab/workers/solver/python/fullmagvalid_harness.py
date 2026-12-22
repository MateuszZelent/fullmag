"""FullMagValid v3 Python Execution Harness.

Provides a lightweight, stdlib-only helper imported by generated and user-edited
Fullmag solver study scripts so every variant receives structured solver
configuration (discretization, device, precision, FEM demag/Airbox, integrator,
sweep point) and emits canonical observables, time/space series, resolved
solver provenance, and experiment fidelity checks.
"""
from __future__ import annotations

import csv
import datetime as _dt
import hashlib
import inspect
import json
import math
import os
import pickle
import re
import runpy
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib
from collections.abc import Mapping, Sequence
from pathlib import Path
from types import SimpleNamespace
from typing import Any, Callable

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
    elif "fdm_multilayer" in profile or "fdm-multilayer" in profile:
        out["discretization"] = "fdm_multilayer"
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

    for k, v in _infer_profile_requirements(os.environ.get("TESTLAB_REQUESTED_PROFILE")).items():
        explicit.setdefault(k, v)

    lane = os.environ.get("TESTLAB_REQUESTED_LANE", "").strip().lower()
    if lane in ("fdm_cpu", "fdm_gpu", "fem_cpu", "fem_gpu"):
        disc_part, dev_part = lane.split("_", 1)
        explicit.setdefault("discretization", disc_part)
        explicit.setdefault("device", dev_part)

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
    build_identity: dict[str, Any] | None = None,
    unsupported_reason: str | None = None,
    stages_provenance: list[dict[str, Any]] | None = None,
    fem_gpu_receipt: dict[str, Any] | None = None,
    fdm_gpu_receipt: dict[str, Any] | None = None,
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
        "build_identity": build_identity,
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
        "stages_provenance": list(stages_provenance) if stages_provenance is not None else [],
        "fem_gpu_receipt": fem_gpu_receipt,
        **(
            {"fdm_gpu_receipt": fdm_gpu_receipt}
            if fdm_gpu_receipt is not None
            else {}
        ),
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
    if "fdm_multilayer" in token or "fdm-multilayer" in token or "multilayer" in token:
        return "fdm_multilayer"
    if "fdm" in token or "cpu_reference" in token or "cuda_" in token:
        return "fdm"
    return None


_MU0_SI = 4.0 * math.pi * 1.0e-7


def _is_active_multilayer_payload(payload: Any) -> bool:
    if payload is None or payload is False:
        return False
    if payload is True:
        return True
    if isinstance(payload, Mapping):
        if len(payload) == 0:
            return False
        if payload.get("enabled") is False or payload.get("active") is False:
            return False
        layers = payload.get("layers")
        if isinstance(layers, (list, tuple)) and len(layers) == 0:
            return False
        return True
    if isinstance(payload, (list, tuple)):
        return len(payload) > 0
    return False


def _has_active_multilayer_layout(
    metadata: Mapping[str, Any] | None,
    backend_plan: Mapping[str, Any] | None,
) -> bool:
    if isinstance(backend_plan, Mapping):
        if _enum_lower(backend_plan.get("kind")) == "fdm_multilayer":
            return True
        if _is_active_multilayer_payload(backend_plan.get("multilayer_layout")):
            return True
        layers = backend_plan.get("layers")
        if isinstance(layers, (list, tuple)) and len(layers) > 0:
            return True
        planner_summary = backend_plan.get("planner_summary")
        if (
            isinstance(planner_summary, Mapping)
            and _enum_lower(planner_summary.get("selected_strategy")) == "multilayer_convolution"
        ):
            return True
    if isinstance(metadata, Mapping):
        if _is_active_multilayer_payload(metadata.get("multilayer_layout")):
            return True
        artifact_layout = metadata.get("artifact_layout")
        if isinstance(artifact_layout, Mapping):
            if _enum_lower(artifact_layout.get("backend")) == "fdm_multilayer":
                return True
            if _is_active_multilayer_payload(artifact_layout.get("multilayer_layout")):
                return True
    return False


def _positive_finite_float(val: Any) -> float | None:
    if isinstance(val, bool) or val is None:
        return None
    try:
        num = float(val)
    except (TypeError, ValueError):
        return None
    return num if math.isfinite(num) and num > 0.0 else None


def _finite_float(val: Any) -> float | None:
    if isinstance(val, bool) or val is None:
        return None
    try:
        num = float(val)
    except (TypeError, ValueError):
        return None
    return num if math.isfinite(num) else None


def _max_positive_triple(seq: Any) -> float | None:
    if not isinstance(seq, (list, tuple)) or len(seq) != 3:
        return None
    vals = [_positive_finite_float(x) for x in seq]
    if any(v is None for v in vals):
        return None
    return max(v for v in vals if v is not None)


def _is_energy_term_kind(term: Any, expected_kind: str) -> bool:
    if isinstance(term, str):
        return _enum_lower(term) == expected_kind
    if isinstance(term, Mapping):
        if term.get("enabled") is False:
            return False
        term_kind = _enum_lower(term.get("kind") or term.get("type") or term.get("name"))
        return term_kind == expected_kind
    if getattr(term, "enabled", None) is False:
        return False
    return (
        expected_kind in type(term).__name__.lower()
        or _enum_lower(getattr(term, "kind", None)) == expected_kind
    )


def _matches_energy_term_disabled(term: Any, expected_kind: str) -> bool:
    if isinstance(term, Mapping):
        term_kind = _enum_lower(term.get("kind") or term.get("type") or term.get("name"))
        return term_kind == expected_kind and term.get("enabled") is False
    if getattr(term, "enabled", None) is False:
        return (
            expected_kind in type(term).__name__.lower()
            or _enum_lower(getattr(term, "kind", None)) == expected_kind
        )
    return False


def _metadata_model_builder_energy_terms(container: Any) -> Sequence[Any] | None:
    if not isinstance(container, Mapping):
        return None
    pmeta = container.get("problem_meta")
    rt_meta = pmeta.get("runtime_metadata") if isinstance(pmeta, Mapping) else None
    mb = rt_meta.get("model_builder") if isinstance(rt_meta, Mapping) else None
    mb_prob = mb.get("problem") if isinstance(mb, Mapping) else None
    if isinstance(mb_prob, Mapping) and isinstance(mb_prob.get("energy_terms"), (list, tuple)):
        return mb_prob["energy_terms"]
    return None


def _is_interaction_enabled_on_problem(problem: Any, kind: str) -> bool:
    if problem is None:
        return True
    if (
        not isinstance(problem, Mapping)
        and not hasattr(problem, "energy")
        and callable(getattr(problem, "to_problem", None))
    ):
        try:
            problem = problem.to_problem()
        except Exception:
            pass

    def _get_field(name: str) -> Any:
        return problem.get(name) if isinstance(problem, Mapping) else getattr(problem, name, None)

    if (
        _get_field(f"enable_{kind}") is False
        or _get_field(f"{kind}_enabled") is False
        or _get_field(f"_{kind}_enabled") is False
        or _get_field(f"disable_{kind}") is True
    ):
        return False

    if kind == "demag":
        study_obj = _get_field("study")
        if isinstance(study_obj, Mapping) and study_obj.get("include_demag") is False:
            return False
        if (
            study_obj is not None
            and not isinstance(study_obj, Mapping)
            and getattr(study_obj, "include_demag", None) is False
        ):
            return False

    interactions = _get_field("interactions")
    if isinstance(interactions, Mapping):
        if kind in interactions:
            entry = interactions[kind]
            if entry is False:
                return False
            if isinstance(entry, Mapping) and entry.get("enabled") is False:
                return False
            if (
                entry is not None
                and not isinstance(entry, (Mapping, bool))
                and getattr(entry, "enabled", None) is False
            ):
                return False
        elif len(interactions) > 0:
            return False
    elif isinstance(interactions, (list, tuple)):
        if any(_matches_energy_term_disabled(item, kind) for item in interactions):
            return False
        if len(interactions) > 0 and not any(_is_energy_term_kind(item, kind) for item in interactions):
            return False

    energy_terms = _get_field("energy_terms")
    if energy_terms is None:
        energy_terms = _metadata_model_builder_energy_terms(problem)
    if isinstance(energy_terms, (list, tuple)):
        return any(_is_energy_term_kind(term, kind) for term in energy_terms)

    has_energy_attr = ("energy" in problem) if isinstance(problem, Mapping) else hasattr(problem, "energy")
    energy = _get_field("energy") if has_energy_attr else None
    if isinstance(energy, (list, tuple)):
        if any(_matches_energy_term_disabled(term, kind) for term in energy):
            return False
        is_full_problem = (
            not isinstance(problem, Mapping)
            and (
                callable(getattr(problem, "to_ir", None))
                or type(problem).__module__.startswith("fullmag")
            )
        )
        if len(energy) > 0 or is_full_problem:
            if not any(_is_energy_term_kind(term, kind) for term in energy):
                return False

    return True


def _is_exchange_enabled(
    backend_plan: Mapping[str, Any] | None,
    problem: Any = None,
    *,
    metadata: Mapping[str, Any] | None = None,
) -> bool:
    if isinstance(backend_plan, Mapping):
        if (
            backend_plan.get("enable_exchange") is False
            or backend_plan.get("exchange_enabled") is False
            or backend_plan.get("disable_exchange") is True
        ):
            return False
    if isinstance(metadata, Mapping):
        if (
            metadata.get("enable_exchange") is False
            or metadata.get("exchange_enabled") is False
            or metadata.get("disable_exchange") is True
        ):
            return False
        exec_plan = metadata.get("execution_plan")
        raw_bp = exec_plan.get("backend_plan") if isinstance(exec_plan, Mapping) else None
        if isinstance(raw_bp, Mapping) and (
            raw_bp.get("enable_exchange") is False
            or raw_bp.get("exchange_enabled") is False
            or raw_bp.get("disable_exchange") is True
        ):
            return False
        mb_terms = _metadata_model_builder_energy_terms(metadata)
        if isinstance(mb_terms, (list, tuple)) and not any(
            _is_energy_term_kind(term, "exchange") for term in mb_terms
        ):
            return False
    return _is_interaction_enabled_on_problem(problem, "exchange")


def _is_demag_enabled(
    problem: Any = None,
    backend_plan: Mapping[str, Any] | None = None,
    *,
    metadata: Mapping[str, Any] | None = None,
) -> bool:
    if isinstance(backend_plan, Mapping):
        if (
            backend_plan.get("enable_demag") is False
            or backend_plan.get("demag_enabled") is False
            or backend_plan.get("disable_demag") is True
        ):
            return False
    if isinstance(metadata, Mapping):
        if (
            metadata.get("enable_demag") is False
            or metadata.get("demag_enabled") is False
            or metadata.get("disable_demag") is True
        ):
            return False
        exec_plan = metadata.get("execution_plan")
        raw_bp = exec_plan.get("backend_plan") if isinstance(exec_plan, Mapping) else None
        if isinstance(raw_bp, Mapping) and (
            raw_bp.get("enable_demag") is False
            or raw_bp.get("demag_enabled") is False
            or raw_bp.get("disable_demag") is True
        ):
            return False
        mb_terms = _metadata_model_builder_energy_terms(metadata)
        if isinstance(mb_terms, (list, tuple)) and not any(
            _is_energy_term_kind(term, "demag") for term in mb_terms
        ):
            return False
    return _is_interaction_enabled_on_problem(problem, "demag")


def _extract_characteristic_lengths_nm(
    metadata: Mapping[str, Any] | None,
    backend_plan: Mapping[str, Any] | None,
    *,
    problem: Any = None,
    spec: Mapping[str, Any] | None = None,
) -> tuple[float | None, float | None]:
    if not _is_exchange_enabled(backend_plan, problem, metadata=metadata):
        return None, None

    for container in (spec, metadata):
        if isinstance(container, Mapping):
            char_map = container.get("characteristic_lengths_nm")
            if isinstance(char_map, Mapping):
                lex_ov = _positive_finite_float(char_map.get("l_ex_nm"))
                dw_ov = _positive_finite_float(char_map.get("delta_w_nm"))
                if lex_ov is not None or dw_ov is not None:
                    return lex_ov, dw_ov
            lex_top = _positive_finite_float(container.get("l_ex_nm"))
            dw_top = _positive_finite_float(container.get("delta_w_nm"))
            if lex_top is not None or dw_top is not None:
                return lex_top, dw_top

    material_tuples: list[tuple[float, float, float]] = []

    def _collect_from_mat_mapping(mat: Any) -> None:
        if not isinstance(mat, Mapping):
            return
        ms = _positive_finite_float(
            mat.get("saturation_magnetisation", mat.get("Ms", mat.get("msat")))
        )
        aex = _positive_finite_float(
            mat.get("exchange_stiffness", mat.get("A", mat.get("Aex", mat.get("aex"))))
        )
        ku1_raw = _finite_float(
            mat.get(
                "uniaxial_anisotropy_ku1",
                mat.get("uniaxial_anisotropy", mat.get("Ku1", mat.get("ku1"))),
            )
        )
        if ms is not None and aex is not None:
            material_tuples.append((ms, aex, ku1_raw if ku1_raw is not None else 0.0))

    if isinstance(backend_plan, Mapping):
        _collect_from_mat_mapping(backend_plan.get("material"))
        for layer_list_key in ("layers", "region_materials"):
            entries = backend_plan.get(layer_list_key)
            if isinstance(entries, (list, tuple)):
                for item in entries:
                    if isinstance(item, Mapping):
                        _collect_from_mat_mapping(item.get("material", item))
        ml = backend_plan.get("multilayer_layout")
        if isinstance(ml, Mapping) and isinstance(ml.get("layers"), (list, tuple)):
            for item in ml["layers"]:
                if isinstance(item, Mapping):
                    _collect_from_mat_mapping(item.get("material", item))

    if not material_tuples and problem is not None:
        if isinstance(problem, Mapping):
            mats_ir = problem.get("materials")
            if isinstance(mats_ir, (list, tuple)):
                for item in mats_ir:
                    _collect_from_mat_mapping(item)
            mags_ir = problem.get("magnets")
            if isinstance(mags_ir, (list, tuple)):
                for item in mags_ir:
                    if isinstance(item, Mapping):
                        _collect_from_mat_mapping(item.get("material", item))
        else:
            for mag in getattr(problem, "magnets", ()) or ():
                mat_obj = getattr(mag, "material", None)
                if mat_obj is None:
                    continue
                if isinstance(mat_obj, Mapping):
                    _collect_from_mat_mapping(mat_obj)
                    continue
                ms = _positive_finite_float(getattr(mat_obj, "Ms", None))
                aex = _positive_finite_float(
                    getattr(mat_obj, "A", None) or getattr(mat_obj, "Aex", None)
                )
                ku1_raw = _finite_float(getattr(mat_obj, "Ku1", None))
                if ms is not None and aex is not None:
                    material_tuples.append((ms, aex, ku1_raw if ku1_raw is not None else 0.0))

    if not material_tuples:
        return None, None

    demag_enabled = _is_demag_enabled(problem, backend_plan=backend_plan, metadata=metadata)
    lex_candidates = (
        [
            math.sqrt((2.0 * aex) / (_MU0_SI * ms * ms)) * 1.0e9
            for (ms, aex, _ku1) in material_tuples
            if ms > 0.0 and aex > 0.0
        ]
        if demag_enabled
        else []
    )
    dw_candidates = [
        math.sqrt(aex / abs(ku1)) * 1.0e9
        for (_ms, aex, ku1) in material_tuples
        if abs(ku1) > 0.0 and aex > 0.0
    ]
    # A sub-atomic length means that exchange is switched off in effect, as in uniform-state
    # studies. Cells are then independent and no mesh needs to resolve that length.
    lex_candidates = [length for length in lex_candidates if length >= 0.01]
    dw_candidates = [length for length in dw_candidates if length >= 0.01]
    l_ex_nm = min(lex_candidates) if lex_candidates else None
    delta_w_nm = min(dw_candidates) if dw_candidates else None
    return l_ex_nm, delta_w_nm


def _extract_fem_mesh_max_body_edge_m(mesh: Mapping[str, Any]) -> float | None:
    nodes = mesh.get("nodes")
    markers = mesh.get("element_markers")
    cells = mesh.get("cells")
    if not isinstance(nodes, list) or not nodes or not isinstance(markers, list) or not markers:
        return None
    elem_lists: list[Sequence[Any]] = []
    if isinstance(cells, list) and len(cells) == len(markers):
        for idx, elem in enumerate(cells):
            marker = markers[idx]
            if isinstance(marker, int) and not isinstance(marker, bool) and marker > 0 and isinstance(elem, (list, tuple)):
                elem_lists.append(elem)
    elif isinstance(cells, Mapping):
        offsets = cells.get("offsets")
        conn = cells.get("nodes")
        if isinstance(offsets, list) and isinstance(conn, list) and len(offsets) == len(markers) + 1:
            for idx, marker in enumerate(markers):
                if not (isinstance(marker, int) and not isinstance(marker, bool) and marker > 0):
                    continue
                start = offsets[idx]
                end = offsets[idx + 1]
                if isinstance(start, int) and isinstance(end, int) and 0 <= start < end <= len(conn):
                    elem_lists.append(conn[start:end])
    if not elem_lists:
        return None

    max_edge_sq = 0.0
    for elem in elem_lists:
        coords: list[tuple[float, float, float]] = []
        for v_idx in elem:
            if isinstance(v_idx, bool) or not isinstance(v_idx, int) or v_idx < 0 or v_idx >= len(nodes):
                return None
            vec = _finite_vector(nodes[v_idx])
            if vec is None:
                return None
            coords.append(vec)
        n_v = len(coords)
        for i in range(n_v):
            xi, yi, zi = coords[i]
            for j in range(i + 1, n_v):
                xj, yj, zj = coords[j]
                dx, dy, dz = xi - xj, yi - yj, zi - zj
                dist_sq = dx * dx + dy * dy + dz * dz
                if dist_sq > max_edge_sq:
                    max_edge_sq = dist_sq
    return math.sqrt(max_edge_sq) if max_edge_sq > 0.0 else None


def _extract_body_hmax_nm(
    metadata: Mapping[str, Any] | None,
    backend_plan: Mapping[str, Any] | None,
    *,
    problem: Any = None,
    discretization: str | None = None,
) -> float | None:
    for container in (backend_plan, metadata):
        if isinstance(container, Mapping):
            direct_nm = _positive_finite_float(container.get("h_max_body_nm"))
            if direct_nm is not None:
                return direct_nm
            direct_m = _positive_finite_float(container.get("h_max_body_m"))
            if direct_m is not None:
                return direct_m * 1.0e9

    disc = _enum_lower(discretization)
    if not disc and isinstance(backend_plan, Mapping):
        disc = _enum_lower(backend_plan.get("kind"))

    if disc in ("fdm", "fdm_multilayer", ""):
        layer_h_m: list[float] = []
        if isinstance(backend_plan, Mapping):
            for list_owner in (backend_plan, backend_plan.get("multilayer_layout")):
                if isinstance(list_owner, Mapping) and isinstance(list_owner.get("layers"), (list, tuple)):
                    for layer in list_owner["layers"]:
                        if isinstance(layer, Mapping):
                            c_max = _max_positive_triple(
                                layer.get("native_cell_size") or layer.get("cell_size")
                            )
                            if c_max is not None:
                                layer_h_m.append(c_max)
            if layer_h_m:
                return max(layer_h_m) * 1.0e9
            plan_cell = _max_positive_triple(
                backend_plan.get("cell_size") or backend_plan.get("requested_common_cell_size")
            )
            if plan_cell is not None:
                return plan_cell * 1.0e9
        if isinstance(metadata, Mapping):
            ml_top = metadata.get("multilayer_layout")
            if isinstance(ml_top, Mapping) and isinstance(ml_top.get("layers"), (list, tuple)):
                for layer in ml_top["layers"]:
                    if isinstance(layer, Mapping):
                        c_max = _max_positive_triple(
                            layer.get("native_cell_size") or layer.get("cell_size")
                        )
                        if c_max is not None:
                            layer_h_m.append(c_max)
                if layer_h_m:
                    return max(layer_h_m) * 1.0e9
            layout = metadata.get("artifact_layout")
            if isinstance(layout, Mapping):
                layout_cell = _max_positive_triple(layout.get("cell_size"))
                if layout_cell is not None:
                    return layout_cell * 1.0e9

    if disc in ("fem", ""):
        if isinstance(backend_plan, Mapping):
            mesh = backend_plan.get("mesh")
            if isinstance(mesh, Mapping):
                edge_m = _extract_fem_mesh_max_body_edge_m(mesh)
                if edge_m is not None:
                    return edge_m * 1.0e9
            build_rep = backend_plan.get("mesh_build_report")
            if isinstance(build_rep, Mapping):
                per_obj = (
                    build_rep.get("effective_per_object_targets")
                    or build_rep.get("per_object_mesh_configs")
                )
                if isinstance(per_obj, Mapping):
                    obj_sizes = [
                        _positive_finite_float(
                            cfg.get("maximum_element_size", cfg.get("hmax"))
                        )
                        for cfg in per_obj.values()
                        if isinstance(cfg, Mapping)
                    ]
                    valid_obj_sizes = [s for s in obj_sizes if s is not None]
                    if valid_obj_sizes:
                        return max(valid_obj_sizes) * 1.0e9
            body_hmax = _positive_finite_float(backend_plan.get("body_hmax"))
            if body_hmax is not None:
                return body_hmax * 1.0e9

    if problem is not None:
        if isinstance(problem, Mapping):
            bp = problem.get("backend_policy")
            disc_hints_map = (
                bp.get("discretization_hints")
                if isinstance(bp, Mapping) and isinstance(bp.get("discretization_hints"), Mapping)
                else (
                    problem.get("discretization")
                    if isinstance(problem.get("discretization"), Mapping)
                    else None
                )
            )
            if disc in ("fdm", "fdm_multilayer", "") and isinstance(disc_hints_map, Mapping):
                fdm_map = disc_hints_map.get("fdm")
                if isinstance(fdm_map, Mapping):
                    c_max = _max_positive_triple(fdm_map.get("default_cell") or fdm_map.get("cell"))
                    if c_max is not None:
                        return c_max * 1.0e9
            if disc in ("fem", "") and isinstance(disc_hints_map, Mapping):
                fem_map = disc_hints_map.get("fem")
                if isinstance(fem_map, Mapping):
                    f_hmax = _positive_finite_float(
                        fem_map.get("maximum_element_size") or fem_map.get("hmax")
                    )
                    if f_hmax is not None:
                        return f_hmax * 1.0e9
        else:
            disc_hints = getattr(problem, "discretization", None)
            if disc in ("fdm", "fdm_multilayer", "") and disc_hints is not None:
                fdm_hint = getattr(disc_hints, "fdm", None)
                if fdm_hint is not None:
                    c_max = _max_positive_triple(
                        getattr(fdm_hint, "default_cell", None) or getattr(fdm_hint, "cell", None)
                    )
                    if c_max is not None:
                        return c_max * 1.0e9
            if disc in ("fem", "") and disc_hints is not None:
                fem_hint = getattr(disc_hints, "fem", None)
                if fem_hint is not None:
                    f_hmax = _positive_finite_float(
                        getattr(fem_hint, "maximum_element_size", None)
                        or getattr(fem_hint, "hmax", None)
                    )
                    if f_hmax is not None:
                        return f_hmax * 1.0e9

    return None


def _maybe_record_exchange_length_warning(
    checks: list[dict[str, Any]],
    *,
    stage_id: str,
    h_max_body_nm: float | None,
    l_ex_nm: float | None,
    delta_w_nm: float | None,
) -> None:
    if h_max_body_nm is None or h_max_body_nm <= 0.0:
        return
    char_candidates = [v for v in (l_ex_nm, delta_w_nm) if v is not None and v > 0.0]
    if not char_candidates:
        return
    limit_nm = min(char_candidates)
    if h_max_body_nm > limit_nm * (1.0 + 1.0e-12):
        record_fidelity_check(
            checks,
            check_id="UNDER_RESOLVED_EXCHANGE_LENGTH",
            label=f"Stage {stage_id} magnetic body resolution vs min(l_ex, delta_w)",
            expected=f"h_max_body_nm <= {limit_nm:.6g}",
            observed={
                "stage_id": stage_id,
                "h_max_body_nm": h_max_body_nm,
                "l_ex_nm": l_ex_nm,
                "delta_w_nm": delta_w_nm,
                "min_characteristic_length_nm": limit_nm,
            },
            passed=False,
            severity="warning",
            detail=(
                f"Stage {stage_id} body resolution h_max_body={h_max_body_nm:.4g} nm exceeds "
                f"min(l_ex, delta_w)={limit_nm:.4g} nm."
            ),
        )


def _read_json_dict(path: Path) -> dict[str, Any] | None:
    try:
        if not path.is_file():
            return None
        parsed = json.loads(path.read_text(encoding="utf-8"))
        return parsed if isinstance(parsed, dict) else None
    except Exception:
        return None


def _verify_run_artifact_attestation(
    root: Path,
    metadata_path: Path,
    *,
    expected_run_id: str | None = None,
) -> str:
    """Verify fullmag.run_artifact_attestation.v1 and bind metadata.json by SHA-256."""
    attestation_path = root / ".fullmag-run-artifacts.v1.json"
    if attestation_path.is_symlink() or not attestation_path.is_file():
        raise RuntimeError(f"Invalid native run artifact attestation file in {root}")
    if metadata_path.is_symlink() or not metadata_path.is_file():
        raise RuntimeError(f"Missing or invalid native metadata file {metadata_path}")
    attestation = _read_json_dict(attestation_path) or {}
    if (
        attestation.get("schema") != "fullmag.run_artifact_attestation.v1"
        or attestation.get("status") != "completed"
        or attestation.get("exit_code") != 0
    ):
        raise RuntimeError(f"Invalid native run artifact attestation in {root}")
    run_id = attestation.get("run_id")
    if not isinstance(run_id, str) or not run_id.strip() or run_id.startswith("exec_"):
        raise RuntimeError(f"Invalid native attested run ID in {root}")
    if expected_run_id is not None and run_id != expected_run_id:
        raise RuntimeError(
            f"Native run artifact attestation run_id {run_id!r} disagrees with storage receipt {expected_run_id!r} in {root}"
        )
    meta_rel = attestation.get("metadata_relative_path")
    if not isinstance(meta_rel, str) or not meta_rel.strip():
        raise RuntimeError(f"Missing metadata_relative_path in native attestation in {root}")
    attested_meta_path = (root / meta_rel).resolve()
    if attested_meta_path != metadata_path.resolve() or root not in attested_meta_path.parents:
        raise RuntimeError(f"Native attestation metadata path mismatch in {root}")
    expected_sha = attestation.get("metadata_sha256")
    if not isinstance(expected_sha, str) or not re.fullmatch(r"[a-fA-F0-9]{64}", expected_sha):
        raise RuntimeError(f"Invalid metadata_sha256 in native attestation in {root}")
    actual_sha = hashlib.sha256(metadata_path.read_bytes()).hexdigest()
    if actual_sha != expected_sha.lower():
        raise RuntimeError(
            f"Native metadata SHA-256 mismatch in {root} (expected={expected_sha.lower()}, actual={actual_sha})"
        )
    return run_id


def _native_storage_identity(
    root: Path,
    metadata: dict[str, Any],
    *,
    metadata_path: Path | None = None,
) -> tuple[str | None, bool]:
    """Return the lease's run ID and whether its metadata belongs to the same output."""
    problem_meta = metadata.get("problem_meta", {})
    runtime = problem_meta.get("runtime_metadata", {}) if isinstance(problem_meta, dict) else None
    if not isinstance(runtime, dict):
        raise RuntimeError(f"Invalid native runtime metadata in {root}")
    embedded = runtime.get("resolved_output_storage")
    receipt_path = root / "output-storage.json"
    attestation_path = root / ".fullmag-run-artifacts.v1.json"
    effective_meta_path = metadata_path if metadata_path is not None else (root / "metadata.json")
    if not receipt_path.exists():
        if attestation_path.exists() or attestation_path.is_symlink():
            run_id = _verify_run_artifact_attestation(root, effective_meta_path)
            if embedded is not None:
                if (
                    not isinstance(embedded, dict)
                    or embedded.get("run_id") != run_id
                    or (
                        embedded.get("output_dir") is not None
                        and Path(str(embedded.get("output_dir"))).resolve() != root
                    )
                ):
                    raise RuntimeError(f"Native metadata disagrees with the run artifact attestation in {root}")
            return run_id, True
        # Older native outputs predate both storage pointers; their solver fields remain useful.
        return None, embedded is None
    receipt = _read_json_dict(receipt_path) or {}
    resolved = receipt.get("resolved")
    if (
        receipt.get("schema") != "fullmag.output_storage.resolved.v1"
        or receipt.get("state") != "succeeded"
        or not isinstance(resolved, dict)
    ):
        raise RuntimeError(f"Invalid native output storage receipt in {root}")
    run_id = resolved.get("run_id")
    if (not isinstance(run_id, str) or not run_id.strip() or run_id.startswith("exec_")
            or resolved.get("output_dir") != str(root)):
        raise RuntimeError(f"Native run ID or output directory mismatch in {root}")
    if attestation_path.exists() or attestation_path.is_symlink():
        _verify_run_artifact_attestation(root, effective_meta_path, expected_run_id=run_id)
    if embedded is None:
        return run_id, False
    if (not isinstance(embedded, dict) or embedded.get("run_id") != run_id
            or embedded.get("output_dir") != str(root)):
        raise RuntimeError(f"Native metadata disagrees with the output storage receipt in {root}")
    return run_id, True


# Old native metadata has the executed engine but no final execution_resolution.
_LEGACY_ENGINE_LANES = {
    ("fdm", "cpu"): {"cpu_reference", "fdm_cpu_reference", "fdm_cpu_native_hpc", "cpu_reference_multilayer"},
    ("fdm", "gpu"): {"cuda_fdm", "fdm_cuda", "cuda_fdm_charge_only", "fdm_gpu_native", "cuda_assisted_multilayer",
                     "cuda_native_multilayer_convolution", "cuda_native_multilayer_single_grid", "cuda_native_multilayer_demag_v2"},
    ("fem", "cpu"): {"fem_cpu_native", "native_fem_cpu", "fem_cpu_baseline_internal", "fem_eigen_cpu_baseline",
                     "native_fem.frequency_domain.production_cpu", "runner.frequency_response_test", "runner.dense_block_real_validation"},
    ("fem", "gpu"): {"fem_native_gpu", "fem_eigen_native_gpu", "native_fem.frequency_domain.production_gpu"},
}


def _native_build_identity(metadata: dict[str, Any]) -> dict[str, str | None] | None:
    raw = metadata.get("build_identity")
    if not isinstance(raw, dict):
        return None
    commit = raw.get("git_commit")
    built = raw.get("built_at_utc")
    if not isinstance(commit, str) or not re.fullmatch(r"[a-f0-9]{7,40}", commit):
        return None
    if not isinstance(built, str) or not re.fullmatch(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z", built):
        return None
    snapshot = raw.get("source_snapshot_sha256")
    worktree = raw.get("worktree_state")
    return {"git_commit": commit, "built_at_utc": built,
            "source_snapshot_sha256": snapshot if isinstance(snapshot, str) and re.fullmatch(r"[a-f0-9]{64}", snapshot) else None,
            "worktree_state": worktree if worktree in ("clean", "dirty", "unknown") else None}


def _energy_mesh(metadata: dict[str, Any], plan: dict[str, Any]) -> dict[str, Any] | None:
    """Keep the executed grid or the physical extent and identity of the FEM film."""
    layout = metadata.get("artifact_layout")
    if not isinstance(layout, dict) or layout.get("backend") != plan.get("kind"):
        return None
    if plan.get("kind") == "fdm":
        grid = plan.get("grid")
        if (isinstance(grid, dict) and grid.get("cells") == layout.get("grid_cells")
                and plan.get("cell_size") == layout.get("cell_size")):
            return {"cells": grid.get("cells"), "cell_m": plan.get("cell_size"),
                    "active_cells": layout.get("active_cell_count")}
    elif plan.get("kind") == "fem":
        mesh = metadata.get("mesh")
        key = layout.get("topology_fingerprint")
        geometry = plan.get("mesh")
        if (not isinstance(key, str) or not key.strip() or not isinstance(mesh, dict)
                or mesh.get("topology_fingerprint") != key or not isinstance(geometry, dict)):
            return None
        nodes, markers = geometry.get("nodes"), geometry.get("element_markers")
        if (not isinstance(nodes, list) or not nodes or not isinstance(markers, list) or not markers
                or not len(nodes) == mesh.get("node_count") == layout.get("n_nodes")
                or not len(markers) == mesh.get("element_count") == layout.get("n_elements")
                or any(_finite_vector(node) is None for node in nodes)):
            return None
        size = [max(p[i] for p in nodes) - min(p[i] for p in nodes) for i in range(3)]
        if not all(map(math.isfinite, size)):
            return None
        # Element marker zero denotes air in the native FEM mesh.
        return {"topology_fingerprint": key, "size_m": size,
                "magnetic_only": all(type(marker) is int and marker > 0 for marker in markers)}
    return None


_FEM_GPU_EXECUTION_CLASSES = frozenset(
    ("device_resident", "gpu_operator_host_solver", "hybrid_cpu_poisson", "cpu")
)


def _strict_nonneg_int(value: Any) -> int | None:
    if isinstance(value, bool) or not isinstance(value, int) or value < 0:
        return None
    return int(value)


def _normalize_fdm_precision_contract(raw: Any) -> str | None:
    if not isinstance(raw, str):
        return None
    cleaned = raw.strip()
    if not cleaned:
        return None
    lowered = cleaned.lower()
    if lowered in ("full_double.v1", "fullmag.fdm.cuda.precision.full_double.v1"):
        return "full_double.v1"
    if lowered in (
        "single_storage_fp64_reduction.v1",
        "fullmag.fdm.cuda.precision.single_storage_fp64_reduction.v1",
    ):
        return "single_storage_fp64_reduction.v1"
    return cleaned


def _parse_single_fem_gpu_receipt_dict(
    source: Mapping[str, Any], *, minimizer_alg: str | None = None
) -> dict[str, Any]:
    exec_class = _enum_lower(source.get("execution_class"))
    exec_host_mask = _strict_nonneg_int(source.get("executed_host_operator_mask"))
    raw_res_host = source.get("resolved_host_operator_mask")
    res_host_mask = (
        0
        if raw_res_host is None and exec_host_mask is not None
        else _strict_nonneg_int(raw_res_host)
    )
    fallback_cnt = _strict_nonneg_int(source.get("fallback_count"))
    h2d_bytes = _strict_nonneg_int(source.get("hot_loop_compute_h2d_bytes"))
    d2h_bytes = _strict_nonneg_int(source.get("hot_loop_compute_d2h_bytes"))
    raw_acc_valid = source.get("accounting_valid")
    fields_valid = (
        exec_class in _FEM_GPU_EXECUTION_CLASSES
        and exec_host_mask is not None
        and res_host_mask is not None
        and fallback_cnt is not None
        and h2d_bytes is not None
        and d2h_bytes is not None
    )
    accounting_valid = bool(raw_acc_valid is True and fields_valid)

    receipt: dict[str, Any] = {
        "execution_class": exec_class or "unknown",
        "resolved_host_operator_mask": res_host_mask if res_host_mask is not None else -1,
        "executed_host_operator_mask": exec_host_mask if exec_host_mask is not None else -1,
        "fallback_count": fallback_cnt if fallback_cnt is not None else -1,
        "hot_loop_compute_h2d_bytes": h2d_bytes if h2d_bytes is not None else -1,
        "hot_loop_compute_d2h_bytes": d2h_bytes if d2h_bytes is not None else -1,
        "accounting_valid": accounting_valid,
    }
    for str_key in ("requested", "resolved", "executed", "precision", "integrator"):
        val = source.get(str_key)
        if isinstance(val, str) and val.strip():
            receipt[str_key] = val.strip()
    dev_ord = source.get("device_ordinal")
    if not isinstance(dev_ord, bool) and isinstance(dev_ord, int):
        receipt["device_ordinal"] = int(dev_ord)
    for int_key in (
        "required_operator_mask",
        "resolved_device_operator_mask",
        "resolved_unknown_operator_mask",
        "executed_device_operator_mask",
        "executed_unknown_operator_mask",
        "accepted_step_count",
        "rejected_attempt_count",
        "failed_attempt_count",
        "hot_loop_compute_host_sync_count",
    ):
        parsed_int = _strict_nonneg_int(source.get(int_key))
        if parsed_int is not None:
            receipt[int_key] = parsed_int
        elif source.get(int_key) is not None:
            receipt["accounting_valid"] = False
    wait_mode = source.get("cuda_wait_mode")
    if isinstance(wait_mode, Mapping):
        receipt["cuda_wait_mode"] = dict(wait_mode)
    if minimizer_alg:
        receipt["minimizer_algorithm"] = minimizer_alg
    return receipt


def _parse_fem_gpu_receipt(
    native: Mapping[str, Any], *, allow_hybrid_cpu_poisson: bool = False
) -> dict[str, Any] | None:
    raw_fem = native.get("fem_gpu_execution_receipt")
    raw_min = native.get("fem_gpu_minimizer_execution_receipt")
    candidates: list[dict[str, Any]] = []
    if isinstance(raw_fem, Mapping):
        candidates.append(
            _parse_single_fem_gpu_receipt_dict(
                raw_fem, minimizer_alg=_enum_lower(raw_fem.get("minimizer_algorithm")) or None
            )
        )
    if isinstance(raw_min, Mapping):
        min_alg = (
            _enum_lower(raw_min.get("algorithm"))
            or _enum_lower(raw_min.get("minimizer_algorithm"))
            or None
        )
        acc = raw_min.get("accounting")
        min_source = acc if isinstance(acc, Mapping) else raw_min
        candidates.append(_parse_single_fem_gpu_receipt_dict(min_source, minimizer_alg=min_alg))
    if not candidates:
        return None
    for cand in candidates:
        if not _is_strict_fem_gpu_receipt(cand, allow_hybrid_cpu_poisson=allow_hybrid_cpu_poisson):
            return cand
    return candidates[0]


def _parse_fdm_gpu_receipt(
    native: Mapping[str, Any], metadata: Mapping[str, Any]
) -> dict[str, Any] | None:
    raw_fdm = native.get("fdm_gpu_execution_receipt")
    if isinstance(raw_fdm, Mapping):
        contract = _normalize_fdm_precision_contract(raw_fdm.get("precision_contract"))
        realization_id: str | None = (
            str(raw_fdm["realization_id"]).strip()
            if isinstance(raw_fdm.get("realization_id"), str) and raw_fdm["realization_id"].strip()
            else None
        )
        pp = raw_fdm.get("precision_policy")
        pp_accounting_ok = True
        if isinstance(pp, Mapping):
            if "accounting_valid" in pp and pp.get("accounting_valid") is not True:
                pp_accounting_ok = False
            comp = (
                pp.get("executed")
                if isinstance(pp.get("executed"), Mapping)
                else (pp.get("resolved") if isinstance(pp.get("resolved"), Mapping) else None)
            )
            if isinstance(comp, Mapping):
                comp_realization = comp.get("realization_id")
                if isinstance(comp_realization, str) and comp_realization.strip():
                    realization_id = comp_realization.strip()
                    if contract is None:
                        contract = _normalize_fdm_precision_contract(realization_id)
                if contract is None:
                    storage = _enum_lower(comp.get("storage"))
                    compute = _enum_lower(comp.get("compute"))
                    fft = _enum_lower(comp.get("fft"))
                    reduction = _enum_lower(comp.get("reduction"))
                    if storage == "single" and reduction == "double":
                        contract = "single_storage_fp64_reduction.v1"
                    elif (
                        storage == "double"
                        and compute == "double"
                        and fft == "double"
                        and reduction == "double"
                    ):
                        contract = "full_double.v1"
        if contract is None and realization_id is not None:
            contract = _normalize_fdm_precision_contract(realization_id)
        if contract is None:
            pol_fallback = native.get("fdm_precision_policy") or metadata.get("fdm_precision_policy")
            contract = _normalize_fdm_precision_contract(pol_fallback)
        if contract is None and "precision_contract" not in raw_fdm and "precision_policy" not in raw_fdm:
            rec_prec = _enum_lower(raw_fdm.get("precision"))
            if rec_prec == "double":
                contract = "full_double.v1"
            elif rec_prec == "single":
                contract = "single_storage_fp64_reduction.v1"

        transfers = raw_fdm.get("transfer_counts")
        raw_d2h = raw_fdm.get("hot_loop_full_vector_d2h_bytes")
        if raw_d2h is None and isinstance(transfers, Mapping):
            raw_d2h = transfers.get("hot_loop_full_vector_d2h_bytes")
        d2h_bytes = _strict_nonneg_int(raw_d2h) if raw_d2h is not None else 0
        raw_fb = raw_fdm.get("fallback_count")
        fb_cnt = _strict_nonneg_int(raw_fb) if raw_fb is not None else 0
        raw_exec_host = raw_fdm.get("executed_host_operator_mask")
        exec_host = _strict_nonneg_int(raw_exec_host) if raw_exec_host is not None else 0
        raw_res_host = raw_fdm.get("resolved_host_operator_mask")
        res_host = _strict_nonneg_int(raw_res_host) if raw_res_host is not None else 0
        raw_acc = raw_fdm.get("accounting_valid", True)
        acc_valid = (
            raw_acc is True
            and pp_accounting_ok
            and contract in ("full_double.v1", "single_storage_fp64_reduction.v1")
            and d2h_bytes is not None
            and fb_cnt is not None
            and exec_host == 0
            and res_host == 0
        )

        fdm_rec: dict[str, Any] = {
            "precision_contract": contract or "unknown",
            "fallback_count": fb_cnt if fb_cnt is not None else -1,
            "hot_loop_full_vector_d2h_bytes": d2h_bytes if d2h_bytes is not None else -1,
            "accounting_valid": acc_valid,
        }
        for str_key in ("requested", "resolved", "executed"):
            val = raw_fdm.get(str_key)
            if isinstance(val, str) and val.strip():
                fdm_rec[str_key] = val.strip()
        if realization_id is not None:
            fdm_rec["realization_id"] = realization_id
        return fdm_rec

    pol_only = native.get("fdm_precision_policy") or metadata.get("fdm_precision_policy")
    if isinstance(pol_only, str) and pol_only.strip():
        contract = _normalize_fdm_precision_contract(pol_only)
        return {
            "precision_contract": contract or pol_only.strip(),
            "realization_id": pol_only.strip(),
            "accounting_valid": contract in ("full_double.v1", "single_storage_fp64_reduction.v1"),
        }
    return None


def _is_strict_fem_gpu_receipt(
    receipt: Mapping[str, Any] | None, *, allow_hybrid_cpu_poisson: bool = False
) -> bool:
    if not isinstance(receipt, Mapping) or receipt.get("accounting_valid") is not True:
        return False
    res_unknown = receipt.get("resolved_unknown_operator_mask", 0)
    exec_unknown = receipt.get("executed_unknown_operator_mask", 0)
    if res_unknown != 0 or exec_unknown != 0:
        return False
    exec_cls = _enum_lower(receipt.get("execution_class"))
    if allow_hybrid_cpu_poisson:
        return exec_cls in ("device_resident", "hybrid_cpu_poisson")
    return (
        exec_cls == "device_resident"
        and receipt.get("resolved_host_operator_mask", 0) == 0
        and receipt.get("executed_host_operator_mask", 0) == 0
        and receipt.get("fallback_count", 0) == 0
        and receipt.get("hot_loop_compute_h2d_bytes", 0) == 0
        and receipt.get("hot_loop_compute_d2h_bytes", 0) == 0
    )


def _is_hybrid_mode_requested(mode: Any) -> bool:
    return _enum_lower(mode) in ("hybrid", "hybrid_cpu_poisson")


def _validate_stage_gpu_receipts(
    metadata: Mapping[str, Any],
    *,
    backend: str,
    device: str,
    precision: str,
    requested_mode: str | None = None,
) -> tuple[dict[str, Any] | None, dict[str, Any] | None, list[dict[str, Any]]]:
    """Extract and validate FemGpuExecutionReceipt.v1 and FdmGpuExecutionReceipt.v2 for one stage."""
    native_raw = metadata.get("execution_provenance") if isinstance(metadata, Mapping) else None
    native: Mapping[str, Any] = (
        native_raw
        if isinstance(native_raw, Mapping)
        else (metadata if isinstance(metadata, Mapping) else {})
    )
    bck = _enum_lower(backend)
    dev = _enum_lower(device)
    prec = _enum_lower(precision)
    req_mode = _enum_lower(requested_mode) or None
    allow_hybrid = _is_hybrid_mode_requested(req_mode)

    fem_receipt = _parse_fem_gpu_receipt(native, allow_hybrid_cpu_poisson=allow_hybrid)
    fdm_receipt = _parse_fdm_gpu_receipt(native, metadata if isinstance(metadata, Mapping) else {})
    checks: list[dict[str, Any]] = []

    if dev == "gpu" and bck == "fem":
        if not _is_strict_fem_gpu_receipt(fem_receipt, allow_hybrid_cpu_poisson=allow_hybrid):
            expected_cls = (
                "device_resident | hybrid_cpu_poisson (accounting_valid=True)"
                if allow_hybrid
                else "device_resident (host_mask=0, fallback_count=0, hot_loop_h2d=0, hot_loop_d2h=0, accounting_valid=True)"
            )
            record_fidelity_check(
                checks,
                check_id="FEM_GPU_HYBRID_FALLBACK_FORBIDDEN",
                label="FEM GPU device-resident execution receipt (FemGpuExecutionReceipt.v1)",
                expected=expected_cls,
                observed=fem_receipt,
                passed=False,
                severity="error",
                detail=(
                    "Missing FemGpuExecutionReceipt.v1 on fem_gpu stage."
                    if fem_receipt is None
                    else f"Non-compliant FEM GPU execution receipt (execution_class={fem_receipt.get('execution_class')!r})."
                ),
            )

    if dev == "gpu" and bck in ("fdm", "fdm_multilayer") and fdm_receipt is not None:
        expected_contract = (
            "single_storage_fp64_reduction.v1" if prec == "single" else "full_double.v1"
        )
        observed_contract = fdm_receipt.get("precision_contract")
        if observed_contract != expected_contract:
            record_fidelity_check(
                checks,
                check_id="FDM_GPU_PRECISION_CONTRACT_MISMATCH",
                label="FDM GPU precision contract (FdmGpuExecutionReceipt.v2)",
                expected=expected_contract,
                observed=observed_contract,
                passed=False,
                severity="error",
                detail=(
                    f"FDM GPU precision contract {observed_contract!r} disagrees with precision={prec!r} "
                    f"(expected {expected_contract!r})."
                ),
            )
        if (
            fdm_receipt.get("accounting_valid") is False
            or (fdm_receipt.get("fallback_count") or 0) != 0
            or (fdm_receipt.get("hot_loop_full_vector_d2h_bytes") or 0) != 0
        ):
            record_fidelity_check(
                checks,
                check_id="FDM_GPU_EXECUTION_RECEIPT_INVALID",
                label="FDM GPU execution residency receipt (FdmGpuExecutionReceipt.v2)",
                expected={"accounting_valid": True, "fallback_count": 0, "hot_loop_full_vector_d2h_bytes": 0},
                observed=fdm_receipt,
                passed=False,
                severity="error",
            )

    return fem_receipt, fdm_receipt, checks


def _extract_native_relaxation_and_study_kind(
    metadata: Mapping[str, Any],
    native: Mapping[str, Any],
    backend_plan: Mapping[str, Any] | None,
) -> tuple[str | None, str]:
    relaxation = _enum_lower(native.get("resolved_energy_minimizer")) or None
    if relaxation is None:
        min_rec = native.get("fem_gpu_minimizer_execution_receipt")
        if isinstance(min_rec, Mapping):
            relaxation = _enum_lower(min_rec.get("algorithm")) or None
    if relaxation is None:
        for qual_key in ("fem_gpu_relaxation_qualification", "fem_cpu_relaxation_qualification"):
            qual = metadata.get(qual_key)
            if isinstance(qual, Mapping):
                cand = _enum_lower(qual.get("relaxation_algorithm"))
                if cand:
                    relaxation = cand
                    break
    if relaxation is None and isinstance(backend_plan, Mapping):
        raw_rel = backend_plan.get("relaxation")
        if isinstance(raw_rel, str) and raw_rel.strip():
            relaxation = _enum_lower(raw_rel)
        elif isinstance(raw_rel, Mapping):
            relaxation = (
                _enum_lower(raw_rel.get("algorithm"))
                or _enum_lower(raw_rel.get("minimizer"))
                or None
            )
    if relaxation is None and _enum_lower(native.get("llg_mode")) == "pure_damping":
        relaxation = "llg_overdamped"

    explicit_kind = metadata.get("study_kind")
    if not (isinstance(explicit_kind, str) and explicit_kind.strip()):
        pmeta = metadata.get("problem_meta")
        if isinstance(pmeta, Mapping):
            explicit_kind = pmeta.get("study_kind")
    if isinstance(explicit_kind, str) and explicit_kind.strip():
        study_kind = explicit_kind.strip()
    elif (
        relaxation is not None
        or isinstance(native.get("fem_gpu_minimizer_execution_receipt"), Mapping)
        or (isinstance(backend_plan, Mapping) and backend_plan.get("relaxation") is not None)
        or _enum_lower(native.get("llg_mode")) == "pure_damping"
    ):
        study_kind = "Relaxation"
    else:
        study_kind = "TimeEvolution"
    return relaxation, study_kind


def _resolve_problem_study_kind(problem: Any, native_prov: Mapping[str, Any]) -> str:
    study_obj = getattr(problem, "study", None)
    if study_obj is not None:
        if isinstance(study_obj, Mapping):
            raw_kind = study_obj.get("kind") or study_obj.get("study_kind")
            if isinstance(raw_kind, str) and raw_kind.strip():
                return raw_kind.strip()
        cls_name = type(study_obj).__name__
        if cls_name == "SimpleNamespace":
            ns_kind = getattr(study_obj, "kind", None) or getattr(study_obj, "study_kind", None)
            if isinstance(ns_kind, str) and ns_kind.strip():
                return ns_kind.strip()
            if getattr(study_obj, "algorithm", None) is not None:
                return "Relaxation"
            if getattr(study_obj, "dynamics", None) is not None:
                return "TimeEvolution"
        elif cls_name and cls_name != "object":
            return cls_name
    prov_kind = native_prov.get("study_kind")
    if isinstance(prov_kind, str) and prov_kind.strip():
        return prov_kind.strip()
    return "TimeEvolution"


def _study_kind_token(study_kind: Any) -> str:
    return re.sub(r"[^a-z0-9]", "", _enum_lower(study_kind))


def _canonical_mode_token(mode: Any) -> str | None:
    token = _enum_lower(mode)
    if not token:
        return None
    if token in ("strict", "strict_device", "device_resident"):
        return "strict"
    return token


def _execution_modes_compatible(requested_mode: str, observed_mode: str | None) -> bool:
    if not observed_mode:
        return True
    req = _canonical_mode_token(requested_mode)
    obs = _canonical_mode_token(observed_mode)
    if req is None or obs is None:
        return True
    if req == obs:
        return True
    if req in ("hybrid", "hybrid_cpu_poisson") and obs in (
        "hybrid_cpu_poisson",
        "hybrid",
        "strict",
    ):
        return True
    return False


def _coerce_stage_provenance_record(
    entry: Mapping[str, Any],
    *,
    stage_index: int,
    requested_mode: str | None,
) -> tuple[dict[str, Any], list[dict[str, Any]]]:
    """Normalize either a StageProvenanceRecord or a raw native metadata.json dict."""
    if "discretization" in entry and "study_kind" in entry and "execution_provenance" not in entry:
        disc = _enum_lower(entry.get("discretization"))
        dev = _enum_lower(entry.get("device"))
        prec = _enum_lower(entry.get("precision"))
        fem_rec = entry.get("fem_gpu_receipt") if isinstance(entry.get("fem_gpu_receipt"), Mapping) else None
        fdm_rec = entry.get("fdm_gpu_receipt") if isinstance(entry.get("fdm_gpu_receipt"), Mapping) else None
        synth_prov: dict[str, Any] = {}
        if fem_rec is not None:
            synth_prov["fem_gpu_execution_receipt"] = dict(fem_rec)
        if fdm_rec is not None:
            synth_prov["fdm_gpu_execution_receipt"] = dict(fdm_rec)
        parsed_fem, parsed_fdm, gpu_checks = _validate_stage_gpu_receipts(
            {"execution_provenance": synth_prov},
            backend=disc,
            device=dev,
            precision=prec,
            requested_mode=requested_mode,
        )
        rec = {
            "stage_index": int(entry.get("stage_index", stage_index)),
            "stage_id": str(entry.get("stage_id") or f"stage_{stage_index}"),
            "study_kind": str(entry.get("study_kind") or "TimeEvolution"),
            "discretization": disc,
            "device": dev,
            "precision": prec,
            "execution_mode": _enum_lower(entry.get("execution_mode")) or None,
            "fem_demag": _enum_lower(entry.get("fem_demag")) or None,
            "integrator": _enum_lower(entry.get("integrator")) or None,
            "relaxation": _enum_lower(entry.get("relaxation")) or None,
            "fallback_occurred": bool(entry.get("fallback_occurred", False)),
            "gpu_uuid": entry.get("gpu_uuid"),
            "fem_gpu_receipt": parsed_fem,
            "fdm_gpu_receipt": parsed_fdm,
        }
        return rec, gpu_checks

    native = entry.get("execution_provenance") if isinstance(entry.get("execution_provenance"), Mapping) else entry
    engine = _enum_lower(native.get("execution_engine"))
    precision = _enum_lower(native.get("precision"))
    resolution = native.get("execution_resolution")
    engine_lane = next((lane for lane, engines in _LEGACY_ENGINE_LANES.items() if engine in engines), None)
    backend = ""
    device = ""
    mode: str | None = None
    fallback_occurred = False
    if isinstance(resolution, Mapping) and isinstance(resolution.get("resolved_execution"), Mapping):
        actual = resolution["resolved_execution"]
        backend = _enum_lower(actual.get("backend"))
        device = _enum_lower(actual.get("device"))
        if not precision:
            precision = _enum_lower(actual.get("precision"))
        mode = _enum_lower(actual.get("mode")) or None
        fallback_occurred = resolution.get("fallback_occurred") is True
    elif engine_lane is not None:
        backend, device = engine_lane
        fb = native.get("resolved_fallback")
        if isinstance(fb, Mapping):
            fallback_occurred = fb.get("occurred") is True

    demag = entry.get("demag_runtime") if isinstance(entry.get("demag_runtime"), Mapping) else {}
    fem_demag: str | None = None
    if backend == "fem" and isinstance(demag, Mapping):
        if demag.get("model") == "fredkin_koehler":
            fem_demag = "fredkin_koehler"
        elif demag.get("model") == "airbox" and demag.get("boundary_variant") in ("robin", "dirichlet"):
            fem_demag = f"poisson_{demag['boundary_variant']}"

    plan = entry.get("execution_plan") if isinstance(entry.get("execution_plan"), Mapping) else None
    backend_plan = plan.get("backend_plan") if isinstance(plan, Mapping) and isinstance(plan.get("backend_plan"), Mapping) else None
    if backend == "fdm" and _has_active_multilayer_layout(entry, backend_plan):
        backend = "fdm_multilayer"
    relaxation, study_kind = _extract_native_relaxation_and_study_kind(entry, native, backend_plan)
    raw_integrator = _enum_lower(native.get("resolved_integrator"))
    integrator = None if raw_integrator in ("", "not_used", "none") else raw_integrator

    selection = native.get("gpu_selection") if isinstance(native.get("gpu_selection"), Mapping) else {}
    gpu_uuid = selection.get("resolved_gpu_uuid") if device == "gpu" else None

    fem_rec, fdm_rec, gpu_checks = _validate_stage_gpu_receipts(
        entry,
        backend=backend,
        device=device,
        precision=precision,
        requested_mode=requested_mode,
    )
    rec = {
        "stage_index": stage_index,
        "stage_id": str(entry.get("stage_id") or f"stage_{stage_index}"),
        "study_kind": study_kind,
        "discretization": backend,
        "device": device,
        "precision": precision,
        "execution_mode": mode,
        "fem_demag": fem_demag,
        "integrator": integrator,
        "relaxation": relaxation,
        "fallback_occurred": fallback_occurred,
        "gpu_uuid": gpu_uuid,
        "fem_gpu_receipt": fem_rec,
        "fdm_gpu_receipt": fdm_rec,
    }
    return rec, gpu_checks


def verify_multistage_provenance(
    stage_entries: Sequence[Mapping[str, Any]],
    *,
    requested_spec: Mapping[str, Any] | None = None,
    stage_requested_modes: Sequence[str | None] | None = None,
) -> list[dict[str, Any]]:
    """Verify GPU execution receipts and solver spec fidelity across all stages 1..N."""
    checks: list[dict[str, Any]] = []
    if not stage_entries:
        record_fidelity_check(
            checks,
            check_id="EMPTY_STAGES_PROVENANCE",
            label="Non-empty multi-stage provenance list",
            expected=">= 1 stage",
            observed=0,
            passed=False,
            severity="error",
        )
        return checks

    req = dict(requested_spec or {})
    req_disc = _enum_lower(req.get("discretization")) or None
    if req_disc == "auto":
        req_disc = None
    req_dev = _normalize_device_token(_enum_lower(req.get("device")))
    req_prec = _enum_lower(req.get("precision")) or None
    req_mode = _enum_lower(req.get("execution_mode")) or None
    req_fem_demag = _enum_lower(req.get("fem_demag")) or None
    if req_fem_demag == "auto":
        req_fem_demag = None
    req_integrator = _enum_lower(req.get("integrator")) or None
    req_relaxation = _enum_lower(req.get("relaxation")) or None

    for idx, entry in enumerate(stage_entries, start=1):
        fallback_stage_mode = (
            _enum_lower(stage_requested_modes[idx - 1]) or None
            if stage_requested_modes is not None and idx - 1 < len(stage_requested_modes)
            else None
        )
        eff_req_mode = req_mode or fallback_stage_mode
        rec, gpu_checks = _coerce_stage_provenance_record(
            entry, stage_index=idx, requested_mode=eff_req_mode
        )
        stage_label = rec["stage_id"]
        for gcheck in gpu_checks:
            enriched = dict(gcheck)
            if not enriched.get("detail"):
                enriched["detail"] = f"Stage {stage_label} failed {enriched['check_id']}."
            checks.append(enriched)

        if rec["fallback_occurred"]:
            record_fidelity_check(
                checks,
                check_id="STAGE_FALLBACK_OCCURRED",
                label=f"Stage {stage_label} zero silent fallback",
                expected=False,
                observed=True,
                passed=False,
                severity="error",
            )
        if req_disc and rec["discretization"] != req_disc:
            record_fidelity_check(
                checks,
                check_id="DISCRETIZATION_MISMATCH",
                label=f"Stage {stage_label} discretization",
                expected=req_disc,
                observed=rec["discretization"],
                passed=False,
                severity="error",
            )
        if req_dev and rec["device"] != req_dev:
            record_fidelity_check(
                checks,
                check_id="DEVICE_MISMATCH",
                label=f"Stage {stage_label} device",
                expected=req_dev,
                observed=rec["device"],
                passed=False,
                severity="error",
            )
        if req_prec and rec["precision"] != req_prec:
            record_fidelity_check(
                checks,
                check_id="PRECISION_MISMATCH",
                label=f"Stage {stage_label} precision",
                expected=req_prec,
                observed=rec["precision"],
                passed=False,
                severity="error",
            )
        if req_fem_demag and rec["discretization"] == "fem" and rec["fem_demag"] != req_fem_demag:
            record_fidelity_check(
                checks,
                check_id="FEM_DEMAG_MISMATCH",
                label=f"Stage {stage_label} FEM demag formulation",
                expected=req_fem_demag,
                observed=rec["fem_demag"],
                passed=False,
                severity="error",
            )

        kind_tok = _study_kind_token(rec["study_kind"])
        if req_integrator and kind_tok == "timeevolution" and rec["integrator"] != req_integrator:
            record_fidelity_check(
                checks,
                check_id="INTEGRATOR_MISMATCH",
                label=f"Stage {stage_label} LLG integrator",
                expected=req_integrator,
                observed=rec["integrator"],
                passed=False,
                severity="error",
            )
        if req_relaxation and kind_tok == "relaxation" and rec["relaxation"] != req_relaxation:
            record_fidelity_check(
                checks,
                check_id="RELAXATION_MISMATCH",
                label=f"Stage {stage_label} relaxation algorithm",
                expected=req_relaxation,
                observed=rec["relaxation"],
                passed=False,
                severity="error",
            )
        if eff_req_mode and not _execution_modes_compatible(eff_req_mode, rec["execution_mode"]):
            record_fidelity_check(
                checks,
                check_id="EXECUTION_MODE_MISMATCH",
                label=f"Stage {stage_label} execution mode",
                expected=eff_req_mode,
                observed=rec["execution_mode"],
                passed=False,
                severity="error",
            )

        if "execution_plan" in entry or "characteristic_lengths_nm" in entry or "h_max_body_nm" in entry:
            raw_plan = entry.get("execution_plan")
            raw_bplan = (
                raw_plan.get("backend_plan")
                if isinstance(raw_plan, Mapping) and isinstance(raw_plan.get("backend_plan"), Mapping)
                else None
            )
            lex_nm, dw_nm = _extract_characteristic_lengths_nm(
                entry, raw_bplan, problem=entry.get("problem"), spec=req
            )
            h_body_nm = _extract_body_hmax_nm(
                entry, raw_bplan, problem=entry.get("problem"), discretization=rec["discretization"]
            )
            _maybe_record_exchange_length_warning(
                checks,
                stage_id=stage_label,
                h_max_body_nm=h_body_nm,
                l_ex_nm=lex_nm,
                delta_w_nm=dw_nm,
            )

    return checks


def _read_native_stage_provenance(
    result: Any,
    stage_dir: Path | None = None,
    *,
    energy_steps: list[Any] | None = None,
    requested_mode: str | None = None,
    problem: Any = None,
    spec: Mapping[str, Any] | None = None,
    probe_request: dict[str, str] | None = None,
    probe_origin_s: float = 0.0,
) -> dict[str, Any]:
    """Use the final native metadata from the one directory selected by Simulation.run."""
    observed = dict.fromkeys(("backend", "device", "precision", "mode", "execution_engine", "integrator",
                              "relaxation", "study_kind", "fem_demag", "gpu_uuid", "gpu_model", "run_id",
                              "fallback_reason", "fem_gpu_receipt", "fdm_gpu_receipt",
                              "h_max_body_nm", "l_ex_nm", "delta_w_nm", "exchange_enabled", "demag_enabled"))
    observed["build_identity"] = None
    observed["fallback_occurred"] = False
    selected = getattr(result, "output_dir", None) if result is not None else stage_dir
    if not isinstance(selected, (str, Path)) or not str(selected).strip():
        return observed
    root = Path(selected).resolve()
    # Direct native runs use a flat result. Managed Zarr sessions and fullmag-bin put final metadata under artifacts.
    metadata_path = root / "metadata.json"
    if not metadata_path.exists() and (
        (root / "fullmag-run.json").is_file() or (root / ".fullmag-run-artifacts.v1.json").is_file()
    ):
        metadata_path = root / "artifacts" / "metadata.json"
    metadata = _read_json_dict(metadata_path) or {}
    run_id, metadata_bound = _native_storage_identity(root, metadata, metadata_path=metadata_path)
    observed["run_id"] = run_id
    probe_evidence = {}
    if probe_request is not None:
        # Keep the sample from the exact metadata selected by the receipt or attestation.
        # A second directory search could otherwise pick up a different execution.
        runtime = metadata.get("problem_meta", {}).get("runtime_metadata", {})
        accepted = metadata.get("accepted_solver_steps")
        origin = runtime.get("stage_start_time_s", 0.0)
        rows = metadata.get("scalar_rows", 1)
        if (not metadata_bound or not run_id or metadata.get("status") != "completed"
                or runtime.get("static_field_probe") != probe_request
                or type(origin) not in (int, float) or origin != probe_origin_s
                or type(accepted) is not int or accepted != 0
                or type(rows) is not int or rows != 1
                or not isinstance(metadata.get("static_field_probe"), dict)):
            raise RuntimeError(f"Missing or inconsistent bound native static field probe in {root}")
        probe_evidence = {
            "static_field_probe": metadata["static_field_probe"],
            "accepted_solver_steps": accepted,
        }
    if metadata.get("status") not in (None, "completed"):
        raise RuntimeError(f"Native execution did not complete in {root}")
    native = metadata.get("execution_provenance")
    if metadata.get("status") is None or not metadata_bound or not isinstance(native, dict):
        return observed
    engine = _enum_lower(native.get("execution_engine"))
    precision = _enum_lower(native.get("precision"))
    if not engine or not precision:
        return observed
    resolution = native.get("execution_resolution")
    engine_lane = next((lane for lane, engines in _LEGACY_ENGINE_LANES.items() if engine in engines), None)
    if resolution is None:
        if engine_lane is None:
            raise RuntimeError(f"Unknown native execution engine {engine!r} in {root}")
        backend, device = engine_lane
        mode = None
        fallback = native.get("resolved_fallback") or {}
        if not isinstance(fallback, dict):
            raise RuntimeError(f"Invalid native fallback record in {root}")
        fallback_occurred = fallback.get("occurred") is True
        fallback_reason = fallback.get("reason")
    else:
        actual = resolution.get("resolved_execution") if isinstance(resolution, dict) else None
        if not isinstance(actual, dict) or not isinstance(resolution.get("fallback_occurred"), bool):
            return observed
        backend, device = actual.get("backend"), actual.get("device")
        if not backend or not device or not actual.get("precision"):
            return observed
        lane_backend = "fem" if backend == "fem" else ("fdm" if backend in {"fdm", "fdm_multilayer"} else "")
        if (not engine or backend not in {"fdm", "fdm_multilayer", "fem"} or device not in {"cpu", "gpu"}
                or (engine_lane and engine_lane != (lane_backend, device)) or actual.get("precision") != precision):
            raise RuntimeError(f"Native execution resolution disagrees with engine or precision in {root}")
        mode = actual.get("mode")
        fallback_occurred = resolution["fallback_occurred"]
        fallback_reason = resolution.get("fallback_reason")
    if precision not in {"single", "double"}:
        raise RuntimeError(f"Invalid native execution precision in {root}")

    selection = native.get("gpu_selection") or {}
    if not isinstance(selection, dict):
        raise RuntimeError(f"Invalid native GPU selection in {root}")
    gpu_uuid = selection.get("resolved_gpu_uuid") if device == "gpu" else None
    gpu_model = (selection.get("resolved_gpu_name") or native.get("device_name")) if device == "gpu" else None
    if gpu_uuid is not None and (
        not isinstance(gpu_uuid, str) or not gpu_uuid.strip() or gpu_uuid.startswith(("node:", "-"))
    ):
        raise RuntimeError(f"Invalid resolved GPU UUID in {root}")
    if gpu_model is not None and (not isinstance(gpu_model, str) or not gpu_model.strip()):
        raise RuntimeError(f"Invalid resolved GPU model in {root}")
    demag = metadata.get("demag_runtime") or {}
    fem_demag = None
    if backend == "fem" and isinstance(demag, dict):
        if demag.get("model") == "fredkin_koehler":
            fem_demag = "fredkin_koehler"
        elif demag.get("model") == "airbox" and demag.get("boundary_variant") in ("robin", "dirichlet"):
            fem_demag = "poisson_" + demag["boundary_variant"]
    plan = metadata.get("execution_plan")
    backend_plan = plan.get("backend_plan") if isinstance(plan, dict) else None
    raw_backend = "fem" if backend == "fem" else "fdm"
    resolved_discretization = (
        "fdm_multilayer"
        if raw_backend == "fdm"
        and (
            backend == "fdm_multilayer"
            or _has_active_multilayer_layout(metadata, backend_plan)
        )
        else raw_backend
    )
    material = backend_plan.get("material") if isinstance(backend_plan, dict) else None
    damping = material.get("damping") if isinstance(material, dict) else None
    initial_sample = None
    if (raw_backend == "fem" and run_id and energy_steps
            and (_extract_attr_float(energy_steps[0], "time", "t") or 0.) > 0):
        initial_sample = _read_fem_initial_sample(metadata_path.parent, metadata, energy_steps)
    relaxation, study_kind = _extract_native_relaxation_and_study_kind(
        metadata, native, backend_plan if isinstance(backend_plan, Mapping) else None
    )
    raw_integrator = _enum_lower(native.get("resolved_integrator"))
    resolved_integrator = None if raw_integrator in ("", "not_used", "none") else raw_integrator
    fem_gpu_receipt, fdm_gpu_receipt, _ = _validate_stage_gpu_receipts(
        metadata,
        backend=resolved_discretization,
        device=device,
        precision=precision,
        requested_mode=requested_mode,
    )
    obs_lex_nm, obs_dw_nm = _extract_characteristic_lengths_nm(
        metadata,
        backend_plan if isinstance(backend_plan, Mapping) else None,
        problem=problem,
        spec=spec,
    )
    obs_h_body_nm = _extract_body_hmax_nm(
        metadata,
        backend_plan if isinstance(backend_plan, Mapping) else None,
        problem=problem,
        discretization=resolved_discretization,
    )
    obs_exchange_enabled = _is_exchange_enabled(
        backend_plan if isinstance(backend_plan, Mapping) else None,
        problem,
        metadata=metadata,
    )
    obs_demag_enabled = _is_demag_enabled(
        problem,
        backend_plan if isinstance(backend_plan, Mapping) else None,
        metadata=metadata,
    )
    return {
        **probe_evidence,
        "initial_sample": initial_sample,
        "energy_mesh": _energy_mesh(metadata, backend_plan)
        if energy_steps is not None and isinstance(backend_plan, dict) else None,
        "planned_integrator": backend_plan.get("integrator") if isinstance(backend_plan, dict) else None,
        "fixed_timestep": backend_plan.get("fixed_timestep") if isinstance(backend_plan, dict) else None,
        "gamma": _extract_attr_float(backend_plan, "gyromagnetic_ratio"),
        # Reference FDM and CUDA may omit llg_mode. Neither may select a relaxation plan.
        "precessional": isinstance(backend_plan, dict) and backend_plan.get("relaxation") is None
        and native.get("llg_mode") in (None, "precessional"),
        "model": _native_energy_model(backend_plan) if isinstance(backend_plan, dict)
        and backend_plan.get("kind") == raw_backend else None,
        "damping": damping if type(damping) in (float, int) and math.isfinite(damping) else None,
        "backend": resolved_discretization, "device": device, "precision": precision, "mode": mode, "execution_engine": engine,
        "integrator": resolved_integrator, "relaxation": relaxation, "study_kind": study_kind,
        "fem_demag": fem_demag, "gpu_uuid": gpu_uuid,
        "gpu_model": gpu_model, "run_id": run_id, "fallback_occurred": fallback_occurred, "fallback_reason": fallback_reason,
        "build_identity": _native_build_identity(metadata),
        "fem_gpu_receipt": fem_gpu_receipt,
        "fdm_gpu_receipt": fdm_gpu_receipt,
        "h_max_body_nm": obs_h_body_nm,
        "l_ex_nm": obs_lex_nm,
        "delta_w_nm": obs_dw_nm,
        "exchange_enabled": obs_exchange_enabled,
        "demag_enabled": obs_demag_enabled,
        "backend_plan": backend_plan if isinstance(backend_plan, dict) else None,
        "artifact_dir": str(metadata_path.parent),
        "raw_metadata": metadata,
    }


_CANONICAL_STUDY_KIND_MAP: dict[str, str] = {
    "timeevolution": "time_evolution",
    "relaxation": "relaxation",
    "hysteresis": "hysteresis",
    "fieldonly": "field_only",
    "antennafieldsolve": "antenna_field_solve",
    "eigenmodes": "eigenmodes",
    "frequencyresponse": "frequency_response",
    "nonlineardispersion": "nonlinear_dispersion",
    "nonlinearfrequencyresponse": "nonlinear_dispersion",
    "floquetstability": "floquet_stability",
    "dispersivenep": "dispersive_nep",
    "ivsweep": "iv_sweep",
    "biascurrentsweep": "bias_current_sweep",
    "rffrequencysweep": "rf_frequency_sweep",
}

_NON_TIME_STUDY_KINDS: frozenset[str] = frozenset(
    k for k in _CANONICAL_STUDY_KIND_MAP.values() if k not in ("time_evolution", "relaxation")
)


def _extract_canonical_study_kind(problem: Any, native_prov: Mapping[str, Any] | None = None) -> str:
    study_obj = problem.get("study") if isinstance(problem, Mapping) else getattr(problem, "study", None)
    if study_obj is None and isinstance(problem, Mapping):
        direct_kind = problem.get("study_kind") or problem.get("kind")
        if isinstance(direct_kind, str) and direct_kind.strip():
            tok = _study_kind_token(direct_kind)
            if tok in _CANONICAL_STUDY_KIND_MAP:
                return _CANONICAL_STUDY_KIND_MAP[tok]
    if study_obj is not None:
        if isinstance(study_obj, Mapping):
            raw_kind = study_obj.get("kind") or study_obj.get("study_kind")
            if isinstance(raw_kind, str) and raw_kind.strip():
                tok = _study_kind_token(raw_kind)
                return _CANONICAL_STUDY_KIND_MAP.get(tok, tok)
        else:
            cls_name = type(study_obj).__name__
            if cls_name == "SimpleNamespace":
                ns_kind = getattr(study_obj, "kind", None) or getattr(study_obj, "study_kind", None)
                if isinstance(ns_kind, str) and ns_kind.strip():
                    tok = _study_kind_token(ns_kind)
                    return _CANONICAL_STUDY_KIND_MAP.get(tok, tok)
                if getattr(study_obj, "algorithm", None) is not None:
                    return "relaxation"
                if getattr(study_obj, "dynamics", None) is not None:
                    return "time_evolution"
            else:
                attr_kind = getattr(study_obj, "kind", None)
                if isinstance(attr_kind, str) and attr_kind.strip():
                    tok = _study_kind_token(attr_kind)
                    if tok in _CANONICAL_STUDY_KIND_MAP:
                        return _CANONICAL_STUDY_KIND_MAP[tok]
                cls_tok = _study_kind_token(cls_name)
                if cls_tok in _CANONICAL_STUDY_KIND_MAP:
                    return _CANONICAL_STUDY_KIND_MAP[cls_tok]
    if isinstance(native_prov, Mapping):
        prov_kind = native_prov.get("study_kind")
        if isinstance(prov_kind, str) and prov_kind.strip():
            tok = _study_kind_token(prov_kind)
            if tok in _CANONICAL_STUDY_KIND_MAP:
                return _CANONICAL_STUDY_KIND_MAP[tok]
    return "time_evolution"


def _resolve_stage_until_seconds(problem: Any, default_until: float | None = None) -> float:
    """Resolve the stop time. Only an explicit static probe can use zero for TimeEvolution."""
    study_kind = _extract_canonical_study_kind(problem)
    if _static_probe_request(problem) is not None:
        if study_kind != "time_evolution" or type(default_until) not in (int, float) or default_until != 0.0:
            raise RuntimeError("Static field probes require TimeEvolution with an explicit zero horizon")
        return 0.0
    if study_kind == "relaxation":
        if default_until is not None:
            if isinstance(default_until, bool):
                raise ValueError(f"Invalid non-finite or negative stage stop time: {default_until!r}")
            try:
                raw_default = float(default_until)
            except (TypeError, ValueError) as exc:
                raise ValueError(f"Invalid non-finite or negative stage stop time: {default_until!r}") from exc
            if math.isnan(raw_default) or raw_default < 0.0:
                raise ValueError(f"Invalid non-finite or negative stage stop time: {default_until!r}")
            if raw_default > 0.0:
                return float(raw_default)
        study_obj = problem.get("study") if isinstance(problem, Mapping) else getattr(problem, "study", None)
        stop_obj = (
            (study_obj.get("stop") if isinstance(study_obj, Mapping) else getattr(study_obj, "stop", None))
            if study_obj is not None
            else None
        )
        for key in ("max_physical_time_s", "max_pseudotime_s", "max_relaxation_time_s"):
            for container in (study_obj, stop_obj):
                if container is None:
                    continue
                raw_bound = container.get(key) if isinstance(container, Mapping) else getattr(container, key, None)
                pos_bound = _positive_finite_float(raw_bound)
                if pos_bound is not None:
                    return float(pos_bound)
        return float("inf")

    if default_until is not None:
        parsed = _finite_float(default_until)
        if parsed is None or parsed < 0.0:
            raise ValueError(f"Invalid non-finite or negative stage stop time: {default_until!r}")
        if study_kind == "time_evolution" and parsed <= 0.0:
            raise ValueError(
                f"TimeEvolution study stage requires a positive stop time (until > 0.0 s), got {parsed!r}"
            )
        return float(parsed)

    if study_kind in _NON_TIME_STUDY_KINDS:
        return 0.0

    if study_kind != "time_evolution":
        raise ValueError(f"Unsupported StudyIR kind {study_kind!r}")

    study_obj = problem.get("study") if isinstance(problem, Mapping) else getattr(problem, "study", None)
    for owner in (study_obj, problem):
        if owner is None:
            continue
        for key in (
            "until",
            "until_s",
            "until_seconds",
            "default_until_seconds",
            "duration",
            "duration_s",
            "stop_time_s",
        ):
            raw = owner.get(key) if isinstance(owner, Mapping) else getattr(owner, key, None)
            pos = _positive_finite_float(raw)
            if pos is not None:
                return float(pos)

    raise ValueError(
        "TimeEvolution study stage requires a positive stop time (until > 0.0 s); None is forbidden."
    )


def _summarize_magnetization_vectors(vectors: Any) -> dict[str, Any] | None:
    """Compute active-point magnetization averages from an iterable of 3-vectors."""
    if vectors is None:
        return None
    point_count = 0
    active_count = 0
    sum_x = 0.0
    sum_y = 0.0
    sum_z = 0.0
    norm_err_max = 0.0
    try:
        for vec in vectors:
            if not isinstance(vec, (list, tuple)) and not hasattr(vec, "__len__"):
                return None
            if len(vec) != 3:
                return None
            vx, vy, vz = float(vec[0]), float(vec[1]), float(vec[2])
            if not (math.isfinite(vx) and math.isfinite(vy) and math.isfinite(vz)):
                return None
            point_count += 1
            norm = math.sqrt(vx * vx + vy * vy + vz * vz)
            if norm > 1.0e-12:
                active_count += 1
                sum_x += vx
                sum_y += vy
                sum_z += vz
                err = abs(norm - 1.0)
                if err > norm_err_max:
                    norm_err_max = err
    except (TypeError, ValueError):
        return None
    if point_count == 0:
        return None
    denom = active_count if active_count > 0 else 1
    mx = sum_x / denom if active_count > 0 else 0.0
    my = sum_y / denom if active_count > 0 else 0.0
    mz = sum_z / denom if active_count > 0 else 0.0
    return {
        "point_count": point_count,
        "active_point_count": active_count,
        "active_point_mean": [mx, my, mz] if active_count else None,
        "active_point_mean_norm": math.hypot(mx, my, mz) if active_count else None,
        "norm_error_max": norm_err_max if active_count > 0 else 0.0,
    }


def _read_zarr_chunk(path: Path, meta: dict[str, Any], count: int) -> memoryview | None:
    """Read the exact contiguous float chunk written by a v2 field writer."""
    dtype = meta.get("dtype")
    if (dtype not in ("<f4", ">f4", "<f8", ">f8") or meta.get("zarr_format") != 2 or meta.get("order") != "C"
            or meta.get("filters") or meta.get("dimension_separator", ".") != "."):
        return None
    codec = meta.get("compressor")
    try:
        raw = path.read_bytes()
        if codec is not None:
            if not isinstance(codec, dict) or codec.get("id") not in ("gzip", "zlib"):
                return None
            raw = zlib.decompress(raw, 16 + zlib.MAX_WBITS if codec["id"] == "gzip" else zlib.MAX_WBITS)
    except (OSError, zlib.error):
        return None
    return memoryview(raw) if len(raw) == count * int(dtype[-1]) else None


def _read_fem_initial_sample(root: Path, metadata: dict[str, Any], steps: list[Any]) -> dict[str, float] | None:
    """Bind the FEM initialization row to the direct run and its accepted trajectory."""
    problem = metadata["problem_meta"]
    runtime = problem["runtime_metadata"]
    stage_id = runtime.get("active_stage_id", problem.get("entrypoint_kind"))
    if (runtime["resolved_output_storage"].get("data_format") != "zarr"
            or not isinstance(stage_id, str) or not re.fullmatch(r"[\w.-]+", stage_id)):
        return None

    # Simulation.run owns a fresh directory per stage, not a shared multistage store.
    stage = root / "results.zarr" / "stages" / f"stage_0000_{stage_id}"
    table = stage / "table"
    aggregate_path = root / "results.autosave.json"
    files = (aggregate_path, stage / "manifest.json", table / ".zattrs", table / ".zarray", table / "0.0")
    try:
        if any(path.resolve() != path for path in files):
            return None
    except (OSError, RuntimeError):
        return None
    aggregate, manifest, attrs, array = (_read_json_dict(path) or {} for path in files[:-1])
    policy = {"target": "results", "layout": "separate", "format": "zarr"}
    identity = {"target": "results", "stage_id": stage_id, "stage_index": 0}
    if (aggregate.get("schema_version") != "fullmag.stage_autosave.artifact.v1"
            or manifest.get("schema_version") != "stage_autosave.v1"
            or manifest.get("complete") is not True or aggregate.get("stages") != [manifest]
            or any(record.get(k) != v for record in (aggregate, manifest) for k, v in policy.items())
            or any(manifest.get(k) != v for k, v in identity.items())
            or attrs.get("completion_stage_identity") != identity):
        return None

    native = metadata["execution_provenance"]
    producer = {key: metadata.get(key) for key in ("problem_name", "ir_version", "source_hash", "build_identity")}
    producer.update({key: native.get(key) for key in ("execution_engine", "precision", "execution_resolution", "gpu_selection")})
    if not producer["problem_name"] or not producer["ir_version"] or not producer["build_identity"]:
        return None
    for record in (manifest, attrs):
        observed = record.get("provenance")
        if (not isinstance(observed, dict) or any(observed.get(k) != v for k, v in producer.items())
                or record.get("completion") != metadata.get("completion")):
            return None

    columns = manifest.get("table_quantities")
    count = manifest.get("table_sample_count")
    if (type(count) is not int or not 2 <= count <= len(steps) + 1
            or not isinstance(columns, list) or not all(isinstance(c, str) for c in columns)
            or len(columns) != len(set(columns)) or not {"step", "t", "mx", "my", "mz", "e_total"} <= set(columns)
            or attrs.get("dimension_order") != ["sample", "quantity"] or attrs.get("quantities") != columns
            or array.get("shape") != [count, len(columns)] or array.get("chunks") != array["shape"]
            or array.get("dtype") != "<f8" or array.get("compressor") is not None):
        return None
    data = _read_zarr_chunk(table / "0.0", array, count * len(columns))
    if data is None:
        return None

    # StageAutosave carries no run ID of its own. Every later row must therefore
    # agree with a measured step of this run, even if the last step was off cadence.
    rows = struct.iter_unpack(f"<{len(columns)}d", data)
    initial = dict(zip(columns, next(rows)))
    if initial["step"] != 0 or initial["t"] != 0 or not all(map(math.isfinite, initial.values())):
        return None
    accepted = iter(steps)
    for values in rows:
        row = dict(zip(columns, values))
        sample = next((s for s in accepted if _extract_attr_float(s, "step") == row["step"]), None)
        if sample is None:
            return None
        for key in ("t", "mx", "my", "mz", "e_total"):
            value = _extract_attr_float(sample, "time" if key == "t" else key)
            if value is None or not math.isclose(value, row[key], rel_tol=1e-14):
                return None
    initial["time"] = initial.pop("t")
    return initial


def _decode_native_field_vectors(
    field: Path,
    final_step: Any,
    *,
    allow_terminal_without_step: bool = False,
) -> tuple[list[tuple[float, float, float]], dict[str, Any]] | None:
    """Decode the runner's [sample,component,cell] terminal chunk into 3-vectors."""
    attrs = _read_json_dict(field / ".zattrs") or {}
    meta = _read_json_dict(field / ".zarray") or {}
    shape = meta.get("shape")
    dtype = meta.get("dtype")
    if (attrs.get("observable") != "m" or attrs.get("unit") != "1"
            or attrs.get("axes") != ["sample", "component", "cell"]
            or attrs.get("component_order") != ["x", "y", "z"]
            or attrs.get("storage_layout") != "soa_component_major"
            or attrs.get("sample_index_file") != "samples.csv"
            or not isinstance(shape, list) or len(shape) != 3 or shape[1] != 3
            or any(type(n) is not int or n <= 0 for n in shape)
            or meta.get("chunks") != [1, 3, shape[2]] or dtype not in ("<f4", "<f8")):
        return None
    last_sample, count = shape[0] - 1, shape[2]
    key = f"{last_sample}.0.0"
    try:
        with (field / "samples.csv").open(encoding="utf-8", newline="") as records:
            row = None
            for row in csv.DictReader(records):
                pass
        if (row is None or int(row["sample"]) != last_sample or row["chunk_key"] != key
                or row["dtype"] != dtype or int(row["scalar_bytes"]) != int(dtype[-1])
                or int(row["cell_count"]) != count):
            return None
        stamp = float(row["time"])
        step = int(row["step"])
        final_time = _extract_attr_float(final_step, "time", "t")
        final_index = _extract_attr_float(final_step, "step")
        missing_step_binding = final_time is None and final_index is None
        if (not math.isfinite(stamp) or step < 0
                or (missing_step_binding and not (allow_terminal_without_step and final_step is None))
                or (final_index is not None and step != final_index)
                or (final_time is not None and not math.isclose(stamp, final_time, rel_tol=1e-13))):
            return None
    except (OSError, csv.Error, KeyError, TypeError, ValueError):
        return None
    data = _read_zarr_chunk(field / key, meta, 3 * count)
    if data is None:
        return None
    stride = count * int(dtype[-1])
    scalar = "<f" if dtype == "<f4" else "<d"
    components = [struct.iter_unpack(scalar, data[c * stride:(c + 1) * stride]) for c in range(3)]
    vectors = [(float(x[0]), float(y[0]), float(z[0])) for x, y, z in zip(*components)]
    if any(not (math.isfinite(vx) and math.isfinite(vy) and math.isfinite(vz)) for vx, vy, vz in vectors):
        return None
    return vectors, {"sample": last_sample, "step": step, "time_s": stamp}


def _read_native_field_mean(
    field: Path,
    final_step: Any,
    *,
    allow_terminal_without_step: bool = False,
) -> dict[str, Any] | None:
    """Decode the runner's [sample,component,cell] series and its accepted-step index."""
    decoded = _decode_native_field_vectors(
        field,
        final_step,
        allow_terminal_without_step=allow_terminal_without_step,
    )
    if decoded is None:
        return None
    vectors, index_info = decoded
    stats = _summarize_magnetization_vectors(vectors)
    if stats is not None:
        stats.update(index_info)
    return stats


def _decode_row_field_vectors(dataset: Path) -> list[tuple[float, float, float]] | None:
    """Decode terminal 3-vectors from point-row or [z,y,x,c] Zarr v2 magnetization datasets."""
    meta = _read_json_dict(dataset / ".zarray") or {}
    shape = meta.get("shape")
    if (not isinstance(shape, list) or len(shape) not in (2, 3, 4, 5) or shape[-1] != 3
            or any(type(n) is not int or n <= 0 for n in shape)):
        return None
    attrs = _read_json_dict(dataset / ".zattrs") or {}
    if (attrs.get("observable", "m") != "m" or attrs.get("quantity_id", "m") != "m"
            or attrs.get("unit", "1") not in ("1", "") or attrs.get("units", "1") not in ("1", "")
            or attrs.get("component_order", ["x", "y", "z"]) != ["x", "y", "z"]
            or attrs.get("storage_layout") == "soa_component_major"
            or attrs.get("dimension_order") in (["sample", "value"], ["sample", "quantity"])):
        return None
    has_time = len(shape) in (3, 5)  # [t,n,c], [t,z,y,x,c]; one [z,y,x,c] is a volume.
    chunks = meta.get("chunks")
    if chunks == shape or (has_time and chunks == [1, *shape[1:]]):
        per_frame = has_time and chunks[0] == 1
        keys = [shape[0] - 1 if per_frame else 0] + [0] * (len(shape) - 1)
        raw = _read_zarr_chunk(dataset / ".".join(map(str, keys)), meta, math.prod(chunks))
        if raw is not None:
            dtype = meta["dtype"]
            frame = raw[-math.prod(shape[1:]) * int(dtype[-1]):] if has_time else raw
            code = dtype[0] + ("fff" if dtype[-1] == "4" else "ddd")
            vectors = [(float(vx), float(vy), float(vz)) for vx, vy, vz in struct.iter_unpack(code, frame)]
            if any(not (math.isfinite(vx) and math.isfinite(vy) and math.isfinite(vz)) for vx, vy, vz in vectors):
                return None
            return vectors
    return None


def _read_row_field_mean(dataset: Path) -> dict[str, Any] | None:
    """Point-row and [z,y,x,c] diagnostics for a uniquely identified m dataset."""
    vectors = _decode_row_field_vectors(dataset)
    return _summarize_magnetization_vectors(vectors) if vectors is not None else None


def _read_zarr_final_magnetization_vectors(
    stage_dir: Path, final_step: Any = None
) -> list[tuple[float, float, float]] | None:
    """Read raw terminal magnetization 3-vectors from native or row-major Zarr stores."""
    if not stage_dir.is_dir():
        return None
    native = [p for p in (stage_dir / "artifacts/fields/m.zarr", stage_dir / "fields/m.zarr") if p.is_dir()]
    if native:
        if len(native) != 1:
            return None
        decoded = _decode_native_field_vectors(
            native[0],
            final_step,
            allow_terminal_without_step=(final_step is None),
        )
        return decoded[0] if decoded is not None else None

    roots = [stage_dir] if stage_dir.name.endswith(".zarr") else [
        p for p in stage_dir.glob("*.zarr") if p.is_dir() and not p.is_symlink()
    ]
    datasets = [
        root / name
        for root in roots
        for name in ("m", "magnetization", "fields/m", "fields/magnetization")
        if (root / name).is_dir() and not (root / name).is_symlink()
    ]
    if len(datasets) == 1:
        return _decode_row_field_vectors(datasets[0])
    return None


def _read_zarr_final_magnetization(
    stage_dir: Path,
    final_step: Any = None,
    *,
    allow_terminal_without_step: bool = False,
) -> tuple[dict[str, Any], str] | None:
    """Select this stage's known magnetization store; ambiguous choices have no provenance."""
    if not stage_dir.is_dir():
        return None
    native = [p for p in (stage_dir / "artifacts/fields/m.zarr", stage_dir / "fields/m.zarr") if p.is_dir()]
    if native:
        if len(native) != 1:
            return None
        stats = _read_native_field_mean(
            native[0],
            final_step,
            allow_terminal_without_step=allow_terminal_without_step,
        )
        return (stats, native[0].relative_to(stage_dir).as_posix()) if stats is not None else None

    roots = [stage_dir] if stage_dir.name.endswith(".zarr") else [p for p in stage_dir.glob("*.zarr") if p.is_dir() and not p.is_symlink()]
    datasets = [root / name for root in roots for name in ("m", "magnetization", "fields/m", "fields/magnetization")
                if (root / name).is_dir() and not (root / name).is_symlink()]
    if len(datasets) != 1:
        return None
    dataset = datasets[0]
    stats = _read_row_field_mean(dataset)
    if stats is None:
        # The public reader handles compressed/chunked and v3 structured grids.
        try:
            from fullmag.init import load_field_state
            field = load_field_state(dataset, format="zarr", sample=-1)
            if field.quantity_id not in ("m", "magnetization") or field.units not in (None, "", "1"):
                return None
            stats = _summarize_magnetization_vectors(field.values)
        except (ImportError, OSError, ValueError, TypeError, RuntimeError, KeyError, IndexError):
            return None
    return (stats, dataset.relative_to(stage_dir).as_posix()) if stats is not None else None


def _finite_vector(value: Any) -> tuple[float, float, float] | None:
    if (isinstance(value, (tuple, list)) and len(value) == 3
            and all(type(v) in (float, int) and math.isfinite(v) for v in value)):
        return tuple(float(v) for v in value)
    return None


def _extract_problem_m0_vec(problem: Any) -> tuple[float, float, float] | None:
    magnets = getattr(problem, "magnets", ()) or ()
    if not magnets:
        return None
    m0 = getattr(magnets[0], "m0", None)
    if getattr(m0, "preset_kind", None) == "uniform":
        params = getattr(m0, "params", None)
        return _finite_vector(params.get("direction")) if isinstance(params, Mapping) else None
    return _finite_vector(getattr(m0, "value", None))


def _optional_coefficient(value: Any) -> float | None:
    """An omitted optional coefficient is zero. Invalid values cannot certify a model."""
    if value is None:
        return 0.
    return float(value) if type(value) in (float, int) and math.isfinite(value) else None


def _native_energy_model(plan: dict[str, Any]) -> dict[str, Any] | None:
    """Retain the scalar model parameters without copying mesh or field arrays."""
    material = plan.get("material")
    if not isinstance(material, dict):
        return None
    field = (0., 0., 0.) if plan.get("external_field") is None else _finite_vector(plan["external_field"])
    if any(plan.get(k) for k in (
        "field_drives", "regional_field_drive_bases", "antenna_zeeman_masks", "mask_field_term_bases",
        "solved_antenna_drive_bases", "static_external_field_xyz", "has_oersted_cylinder", "oersted_field_xyz",
    )):
        field = None

    def dmi(key: str) -> float | None:
        # FDM and FEM can store a scalar on the material or on the plan. Check both.
        values = [_optional_coefficient(source[key]) for source in (material, plan) if source.get(key) is not None]
        if len(values) == 2 and values[0] != values[1]:
            return None
        return values[0] if values else 0.

    current = plan.get("current_density")
    spin_driven = (
        (current is not None and _finite_vector(current) != (0., 0., 0.))
        or any(_optional_coefficient(plan.get(k)) != 0. for k in ("sot_current_density", "oersted_current"))
        or any(plan.get(k) is not None for k in ("sot_drive", "spin_torque_contract", "stt_degree", "stt_spin_polarization"))
        or any(plan.get(k) for k in ("current_modules", "spin_transport_plans", "charge_transport_plans",
                                     "fdm_gpu_charge_transports"))
    )
    return {
        "Ms": material.get("saturation_magnetisation"),
        "A": material.get("exchange_stiffness"),
        "Ku1": material.get("uniaxial_anisotropy_ku1", material.get("uniaxial_anisotropy")),
        "Ku2": _optional_coefficient(material.get("uniaxial_anisotropy_ku2", material.get("uniaxial_anisotropy_k2"))),
        "Kc1": _optional_coefficient(material.get("cubic_anisotropy_kc1")),
        "Kc2": _optional_coefficient(material.get("cubic_anisotropy_kc2")),
        "Kc3": _optional_coefficient(material.get("cubic_anisotropy_kc3")),
        "Dind": dmi("interfacial_dmi"),
        "Dbulk": dmi("bulk_dmi"),
        "rotated_interfacial_dmi": dmi("rotated_interfacial_dmi"),
        "temperature_K": _optional_coefficient(plan.get("temperature")) if plan.get("thermal_seed_config") is None else None,
        "spin_driven": spin_driven,
        "frozen_spins": plan.get("frozen_spins") is not None,
        "axis": _finite_vector(material.get("anisotropy_axis")),
        "exchange": plan.get("enable_exchange"),
        "demag": plan.get("enable_demag"),
        "uniform": not any(v is not None for k, v in material.items() if k.endswith("_field"))
        and not any(plan.get(k) for k in ("ms_element_field", "a_element_field", "anisotropy_axis_field", "region_materials"))
        and plan.get("dind_field") is None and plan.get("dbulk_field") is None,
        "field": field,
    }


def _authored_energy_model(magnet: Any, problem: Any) -> dict[str, Any]:
    material = getattr(magnet, "material", None)
    terms = getattr(problem, "energy", ()) or ()
    fields = [term for term in terms if type(term).__name__ == "Zeeman"]
    field = (0., 0., 0.) if not fields else _finite_vector(getattr(fields[0], "B", None))
    if len(fields) > 1 or any(
        getattr(drive, "enabled", True)
        for name in ("field_drives", "mask_field_drives", "solved_antenna_drives")
        for drive in getattr(problem, name, ()) or ()
    ):
        field = None
    return {
        "Ms": _extract_attr_float(material, "Ms"),
        "A": _extract_attr_float(material, "A"),
        "Ku1": _extract_attr_float(material, "Ku1"),
        "Ku2": _optional_coefficient(getattr(material, "Ku2", None)),
        "Kc1": _optional_coefficient(getattr(material, "Kc1", None)),
        "Kc2": _optional_coefficient(getattr(material, "Kc2", None)),
        "Kc3": _optional_coefficient(getattr(material, "Kc3", None)),
        "Dind": _optional_coefficient(getattr(material, "Dind", None)),
        "Dbulk": _optional_coefficient(getattr(material, "Dbulk", None)),
        "rotated_interfacial_dmi": _optional_coefficient(next(
            (getattr(term, "D", None) for term in terms if type(term).__name__ == "RotatedInterfacialDMI"), None)),
        "temperature_K": _optional_coefficient(getattr(problem, "temperature", None)),
        "spin_driven": getattr(problem, "spin_torque", None) is not None or any(
            getattr(problem, k, None) for k in ("current_modules", "spin_torques", "spin_transports")),
        "frozen_spins": bool(getattr(problem, "magnetization_constraints", None)),
        "axis": _finite_vector(getattr(material, "anisU", None)),
        "exchange": [type(t).__name__ for t in terms if type(t).__name__ != "Zeeman"] == ["Exchange"],
        "demag": any(type(t).__name__ == "Demag" for t in terms),
        "uniform": not any(getattr(material, k, None) is not None
                           for k in ("Ms_field", "A_field", "alpha_field", "Ku_field", "Ku2_field",
                                     "Kc1_field", "Kc2_field", "Kc3_field", "Dind_field", "Dbulk_field")),
        "field": field,
    }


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
    if bck_target == "auto" and req_disc in ("fdm", "fdm_multilayer", "fem"):
        engine_target = "fem" if req_disc == "fem" else "fdm"
        if callable(getattr(next_rt, "engine", None)):
            next_rt = next_rt.engine(engine_target)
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


def _load_companion_observables_hook(script_file: Path | None) -> Callable[..., Any] | None:
    """Discover an optional companion ``observables.py`` defining ``compute_observables``.

    Searches the executed script's directory first and then ``TESTLAB_PACKAGE_DIR`` (so
    generated variant scripts under ``variants/<variant_id>.py`` inherit the package-root
    ``observables.py``). Refuses symlinks or paths escaping their root directory.
    """
    candidate_dirs: list[Path] = []
    if script_file is not None:
        candidate_dirs.append(script_file.parent)
    pkg_dir_env = os.environ.get("TESTLAB_PACKAGE_DIR", "").strip()
    if pkg_dir_env:
        try:
            candidate_dirs.append(Path(pkg_dir_env).resolve())
        except OSError:
            pass

    seen_dirs: set[Path] = set()
    for root_dir in candidate_dirs:
        try:
            resolved_root = root_dir.resolve()
        except OSError:
            continue
        if resolved_root in seen_dirs:
            continue
        seen_dirs.add(resolved_root)

        obs_path = resolved_root / "observables.py"
        if not obs_path.exists() or obs_path.is_symlink() or not obs_path.is_file():
            continue
        try:
            resolved_obs = obs_path.resolve()
        except OSError:
            continue
        if resolved_obs.parent != resolved_root:
            continue

        obs_globals = runpy.run_path(str(resolved_obs), run_name="fullmagvalid_observables")
        hook = obs_globals.get("compute_observables")
        if callable(hook):
            return hook
    return None


def _invoke_observables_hook(
    hook: Callable[..., Any],
    stage_results: list[dict[str, Any]],
    script_globals: dict[str, Any],
) -> Any:
    """Invoke ``compute_observables`` with backward-compatible 1-arg or 2-arg signature."""
    try:
        sig = inspect.signature(hook)
    except (TypeError, ValueError):
        return hook(stage_results)

    params = list(sig.parameters.values())
    positional = [
        p
        for p in params
        if p.kind in (inspect.Parameter.POSITIONAL_ONLY, inspect.Parameter.POSITIONAL_OR_KEYWORD)
    ]
    has_varargs = any(p.kind == inspect.Parameter.VAR_POSITIONAL for p in params)
    if len(positional) >= 2 or has_varargs:
        return hook(stage_results, script_globals)
    kw_only_names = {p.name for p in params if p.kind == inspect.Parameter.KEYWORD_ONLY}
    if "script_globals" in kw_only_names:
        return hook(stage_results, script_globals=script_globals)
    if "context" in kw_only_names:
        return hook(stage_results, context=script_globals)
    return hook(stage_results)


def _static_probe_request(problem: Any) -> dict[str, str] | None:
    metadata = getattr(problem, "runtime_metadata", None)
    if not isinstance(metadata, Mapping) or "static_field_probe" not in metadata:
        return None
    request = metadata["static_field_probe"]
    if (not isinstance(request, dict) or set(request) != {"quantity"}
            or not isinstance(request["quantity"], str)):
        raise RuntimeError("Invalid static field probe request")
    return request


def _static_probe_averages(
    stage_id: str, problem: Any, request: dict[str, str], origin_s: float, steps: list[Any],
    provenance: dict[str, Any], prior: list[dict[str, Any]], checks: list[dict[str, Any]],
) -> dict[str, tuple[float, float, float]]:
    """Expose measured fields only after checking the native zero-step observation."""
    from fullmag.runtime.static_field_probe import parse_static_field_averages

    sample = provenance.get("static_field_probe")
    run_id = provenance.get("run_id")
    if (not sample or not run_id or len(steps) != 1
            or any(s["stage_id"] == stage_id or s["provenance"]["run_id"] == run_id for s in prior)):
        raise RuntimeError(f"Missing or reused static field probe evidence in stage '{stage_id}'")
    try:
        averages = parse_static_field_averages(sample, request["quantity"], expected_time_s=origin_s)
    except ValueError as exc:
        raise RuntimeError(f"Invalid static field probe for stage '{stage_id}': {exc}") from exc

    row = steps[0]
    def scalar(name: str) -> Any:
        return row.get(name) if isinstance(row, Mapping) else getattr(row, name, None)

    measured = _finite_vector([scalar(key) for key in ("mx", "my", "mz")])
    authored = _extract_problem_m0_vec(problem) if len(problem.magnets) == 1 else None
    expected_m = None
    if authored is not None:
        norm = math.hypot(*authored)
        if not math.isfinite(norm) or norm <= 0:
            raise RuntimeError(f"Invalid initial magnetization in stage '{stage_id}'")
        expected_m = [component / norm for component in authored]
    passed = (
        type(scalar("step")) is int and scalar("step") == 0
        and type(scalar("time")) in (float, int) and scalar("time") == origin_s
        and type(scalar("dt")) in (float, int) and scalar("dt") == 0
        and measured is not None and (expected_m is None or math.dist(measured, expected_m) <= 1e-6)
    )
    record_fidelity_check(
        checks, check_id=f"static_field_probe_{stage_id}", label="Native initial-state field measurement",
        expected={"accepted_solver_steps": 0, "time_s": origin_s, "step": 0, "dt_s": 0,
                  **({"m": expected_m} if expected_m is not None else {})},
        observed={"run_id": run_id, "accepted_solver_steps": provenance["accepted_solver_steps"],
                  "time_s": scalar("time"), "step": scalar("step"), "dt_s": scalar("dt"), "m": measured},
        passed=passed,
    )
    if not passed:
        raise RuntimeError(f"Static field probe '{stage_id}' does not match the initial state")
    return averages


def _stage_boundary(stage: dict[str, Any]) -> dict[str, Any]:
    """Keep both measurements at a reset, even though their global time is identical."""
    def sample(step: Any) -> dict[str, float | None]:
        if step is None:
            return {"time": None, "e_total": None, "mx": None, "my": None, "mz": None}
        return {
            "time": _extract_attr_float(step, "time", "t"),
            "e_total": _extract_attr_float(step, "e_total", "E_total"),
            **{axis: _extract_attr_float(step, axis) for axis in ("mx", "my", "mz")},
        }

    prov = stage.get("provenance") if isinstance(stage.get("provenance"), Mapping) else {}
    st_model, st_ms_max, st_v_mag = _extract_stage_conservative_model_and_scales(stage)
    model_desc: dict[str, Any] = {
        "alpha": st_model["alpha"],
        "temperature_K": st_model["temperature_K"],
        "time_dependent_drive": st_model["time_dependent_drive"],
        "spin_driven": st_model["spin_driven"],
        "precessional": st_model["precessional"],
        "ms_max_a_per_m": st_ms_max,
        "v_mag_m3": st_v_mag,
    }
    steps = stage["steps"]
    base_meta: dict[str, Any] = {
        "discretization": prov.get("backend"),
        "device": prov.get("device"),
        "precision": prov.get("precision"),
        "sample_count": len(steps),
        "model": model_desc,
    }
    if not steps:
        return {
            "stage_id": stage["stage_id"],
            "run_id": prov.get("run_id"),
            "start_source": "none",
            "start": sample(None),
            "end": sample(None),
            **base_meta,
        }
    raw_totals = [_extract_attr_float(step, "e_total", "E_total") for step in steps]
    e_total_samples = (
        [float(v) for v in raw_totals if v is not None]
        if len(steps) >= 2 and all(v is not None and math.isfinite(v) for v in raw_totals)
        else None
    )
    probe = prov.get("static_field_probe")
    return {
        **({"static_field_probe": {**probe, "average": list(probe["average"])}} if probe else {}),
        "stage_id": stage["stage_id"],
        "run_id": prov.get("run_id"),
        "start_source": "stage_autosave" if prov.get("initial_sample") else "steps",
        "start": sample(steps[0]),
        "end": sample(steps[-1]),
        **base_meta,
        **({"e_total_samples": e_total_samples} if e_total_samples is not None else {}),
    }


def _energy_integration(stage: dict[str, Any]) -> dict[str, Any]:
    study = getattr(stage["problem"], "study", None)
    dynamics = getattr(study, "dynamics", None)
    native = stage["provenance"]
    return {
        "authored_llg": type(study).__name__ == "TimeEvolution" and type(dynamics).__name__ == "LLG",
        "precessional": native.get("precessional"),
        "authored_gamma": _extract_attr_float(dynamics, "gamma"),
        "gamma": native.get("gamma"),
        "authored": _enum_lower(getattr(dynamics, "integrator", None)),
        "planned": native.get("planned_integrator"),
        "resolved": native.get("integrator"),
        "authored_dt_s": getattr(dynamics, "fixed_timestep", None),
        "dt_s": native.get("fixed_timestep"),
    }


def _matches_energy_integration(method: dict[str, Any], request: dict[str, Any]) -> bool:
    if (method["authored_llg"] is not True or method["precessional"] is not True
            or not all(g is not None and math.isclose(g, 1.7595e11 * 4e-7 * math.pi, rel_tol=1e-14)
                       for g in (method["gamma"], method["authored_gamma"]))):
        return False
    name = method["resolved"]
    if (name not in ("heun", "rk4", "rk23", "rk45", "abm3")
            or method["authored"] != name or method["planned"] != name
            or request.get("integrator") not in (None, name)):
        return False
    dt = method["dt_s"]
    if dt != method["authored_dt_s"] or (dt is not None and
            (type(dt) not in (float, int) or not math.isfinite(dt) or dt <= 0)):
        return False
    if _enum_lower(request.get("sweep_param_name")) not in ("dt", "fixdt", "fix_dt"):
        return True
    unit = _enum_lower(request.get("sweep_param_unit"))
    value = request.get("sweep_param_numeric")
    if unit and unit not in ("s", "ms", "us", "μs", "µs", "ns", "ps", "fs"):
        return False
    if type(value) in (float, int) and unit:
        expected = value * _SI_UNIT_MULTIPLIERS[unit]
    else:
        expected = _parse_optional_float(request.get("sweep_param_value")) if not unit else None
        if expected is None and not unit:
            expected = value
    return (dt is not None and type(expected) in (float, int)
            and math.isclose(dt, expected, rel_tol=1e-12))


def _anisenergy_evidence(
    stages: list[dict[str, Any]], boundaries: list[dict[str, Any]], checks: list[dict[str, Any]], declared: int,
    request: dict[str, Any],
) -> dict[str, float]:
    """Check the two independent runs required by the anisenergy benchmark before division."""
    def check(key: str, label: str, expected: Any, observed: Any, passed: bool) -> None:
        record_fidelity_check(checks, check_id=key, label=label, expected=expected, observed=observed, passed=passed)

    check("energy_ratio_stages", "Two stages", 2, declared, declared == len(stages) == 2)
    if len(stages) != 2:
        return {}
    ids = [boundary["run_id"] for boundary in boundaries]
    check("energy_ratio_runs", "Distinct completed native executions", "two distinct run IDs", ids,
          all(ids) and len(set(ids)) == 2 and stages[0]["stage_id"] != stages[1]["stage_id"])
    check("stage_2_reset", "Explicit stage 2 magnetization reset", True, stages[1]["explicit_m_reset"],
          stages[1]["explicit_m_reset"])

    lanes = [(s["provenance"]["backend"], s["provenance"]["device"], s["provenance"]["precision"])
             for s in stages]
    check("energy_ratio_lane", "Same native lane and precision", "same lane", lanes,
          lanes[0] == lanes[1] and None not in lanes[0])
    meshes = [stage["provenance"].get("energy_mesh") for stage in stages]
    expected_size = (32e-9, 20e-9, 6e-9)
    grid = {"cells": [32, 10, 2], "cell_m": [1e-9, 2e-9, 3e-9], "active_cells": 640}
    fdm = lanes[0][0] == "fdm"
    mesh = meshes[0] or {}
    reference_mesh = mesh == grid if fdm else (
        mesh.get("magnetic_only") is True and math.dist(mesh["size_m"], expected_size) <= 1e-20
    )
    check("energy_ratio_mesh", "Reference FDM grid or common magnetic FEM film",
          grid if fdm else {"size_m": expected_size, "magnetic_only": True, "topology_fingerprint": "same"},
          meshes, meshes[0] == meshes[1] and reference_mesh)
    methods = [_energy_integration(stage) for stage in stages]
    check("energy_ratio_integration", "Precessional LLG, gamma (m/(A s)), method and time step (s)",
          "same declared and executed method at the requested sweep point", methods,
          methods[0] == methods[1] and _matches_energy_integration(methods[0], request))
    direction = (1.0, 0.0, 0.1)
    expected_m = [value / math.hypot(*direction) for value in direction]
    energies: dict[str, float] = {}
    max_rise = 0.0
    for i, (stage, boundary) in enumerate(zip(stages, boundaries), 1):
        problem = stage["problem"]
        magnets = getattr(problem, "magnets", ())
        material = getattr(magnets[0], "material", None) if len(magnets) == 1 else None
        authored = _extract_attr_float(material, "alpha")
        damping = stage["provenance"].get("damping")
        expected_alpha = 1.0 if i == 1 else 0.0
        check(f"stage_{i}_alpha", f"Stage {i} Gilbert damping", expected_alpha,
              {"authored": authored, "native": damping}, authored == damping == expected_alpha)
        m0 = _extract_problem_m0_vec(problem)
        start, end = boundary["start"], boundary["end"]
        measured = [start[axis] for axis in ("mx", "my", "mz")]
        check(f"stage_{i}_m0", f"Stage {i} initial magnetization", expected_m,
              {"authored": m0, "native": measured},
              m0 is not None and math.hypot(*m0) > 0.0
              and math.dist([v / math.hypot(*m0) for v in m0], expected_m) <= 1e-12
              and None not in measured and math.dist(measured, expected_m) <= 1e-6)
        magnet = magnets[0] if len(magnets) == 1 else None
        size = _finite_vector(getattr(getattr(magnet, "geometry", None), "size", None))
        expected_model = {"Ms": 1e6, "A": 1e-20, "Ku1": 1e6, "Ku2": 0., "Kc1": 0., "Kc2": 0., "Kc3": 0.,
                          "Dind": 0., "Dbulk": 0., "rotated_interfacial_dmi": 0.,
                          "temperature_K": 0., "spin_driven": False, "frozen_spins": False,
                          "axis": (0., 0., 1.),
                          "exchange": True, "demag": False, "uniform": True}
        authored_model = _authored_energy_model(magnet, problem)
        native_model = dict(stage["provenance"].get("model") or {})
        fields = [authored_model.pop("field"), native_model.pop("field", None)]
        check(f"stage_{i}_field", f"Stage {i} external field (T)", [0., 0., 0.], fields,
              fields == [(0., 0., 0.)] * 2)
        check(f"stage_{i}_model", f"Stage {i} geometry and magnetic parameters (SI)",
              {"size": expected_size, **expected_model},
              {"size": size, "authored": authored_model, "native": native_model},
              size is not None and math.dist(size, expected_size) < 1e-20
              and authored_model == native_model == expected_model)

        steps = stage["steps"]
        times = [_extract_attr_float(step, "time", "t") for step in steps]
        totals = [_extract_attr_float(step, "e_total", "E_total") for step in steps]
        complete = (len(times) >= 2 and None not in times and times[0] == 0.
                    and math.isclose(times[-1], 1e-9, rel_tol=1e-9)
                    and all(a < b for a, b in zip(times, times[1:]))
                    and None not in totals)
        check(f"stage_{i}_samples", f"Stage {i} ordered total energy samples (J)",
              {"start_s": 0., "end_s": 1e-9, "minimum_count": 2},
              {"start": start, "end": end, "count": len(steps)}, complete)
        if complete:
            energies[f"E{i}_0"] = start["e_total"]
            energies[f"E{i}_1"] = end["e_total"]
            if i == 1:
                # Bound cumulative drift as well as a single anomalous step.
                minimum = totals[0]
                for energy in totals:
                    max_rise = max(max_rise, energy - minimum)
                    minimum = min(minimum, energy)

    if len(energies) != 4:
        return energies
    e1, e2 = energies["E1_0"], energies["E2_0"]
    d1, d0 = energies["E1_1"] - e1, energies["E2_1"] - e2
    # Compare against a roundoff scale in joules. Ku1 * V is the anisotropy energy scale.
    eps = 2.0 ** (-23 if stages[0]["provenance"]["precision"] == "single" else -52)
    scale = max(abs(e1), abs(energies["E1_1"]), 1e6 * 32e-9 * 20e-9 * 6e-9)
    floor = 64.0 * eps * scale
    check("stage2_initial_energy_reset", "Identical initial total energy (J)", e1, e2,
          math.isclose(e1, e2, rel_tol=1e-6, abs_tol=floor))
    check("energy_ratio_dissipation", "Damped energy decrease above roundoff (J)", {"below": -floor},
          d1 if math.isfinite(d1) else None, math.isfinite(d1) and d1 < -floor)
    check("energy_ratio_monotonic", "Maximum damped energy rise from the running minimum (J)", {"max": floor},
          max_rise if math.isfinite(max_rise) else None, math.isfinite(max_rise) and max_rise <= floor)
    if math.isfinite(d1) and math.isfinite(d0):
        energies.update(dE1=d1, dE0=d0)
    if _compute_fidelity_status(checks) == "verified":
        ratio = abs(d0 / d1)
        check("energy_ratio_finite", "Finite undamped-to-damped energy ratio", "finite",
              ratio if math.isfinite(ratio) else None, math.isfinite(ratio))
        if math.isfinite(ratio):
            energies["energy_ratio_R"] = ratio
    return energies


_SCALARS_CSV_ALIASES: dict[str, str] = {
    "solver_dt": "dt",
    "E_ex": "e_ex",
    "E_demag": "e_demag",
    "E_ext": "e_ext",
    "E_drive": "e_drive",
    "E_ani": "e_ani",
    "E_rotated_dmi": "e_rotated_dmi",
    "E_dmi": "e_dmi",
    "E_total": "e_total",
    "max_torque_t": "max_torque_T",
    "max_torque_apm": "max_torque_Apm",
    "max_dmdt": "max_dm_dt",
}

PARAMETRIC_ENERGY_CONSERVATION_CERTIFICATE = "portal_parametric_energy_conservation_v1"
_AMBIGUOUS_MUMAX3_MAGNETIZATION_FIELDS = frozenset(("mx_final", "my_final", "mz_final"))


def compute_magnetization_averages(
    region_volumes: Sequence[float],
    region_ms: Sequence[float],
    region_mean_m: Sequence[Sequence[float]],
    requested_fields: Sequence[str] | None = None,
    *,
    oracle_mumax3: bool = True,
) -> tuple[dict[str, float], list[dict[str, Any]]]:
    """Compute both volume-weighted (MuMax3 m.Average()) and moment-weighted (Fullmag StepStats)
    averages over magnetic regions/elements (Ms > 0, V > 0), and emit a failing
    `HETEROGENEOUS_MS_AVERAGING_AMBIGUITY` FidelityCheckRecord when an ambiguous `mx_final`/
    `my_final`/`mz_final` alias is requested for MuMax3 parity under heterogeneous Ms.
    """
    if not (len(region_volumes) == len(region_ms) == len(region_mean_m)):
        raise ValueError(
            "region_volumes, region_ms, and region_mean_m must have identical lengths"
        )
    active_vols: list[float] = []
    active_ms: list[float] = []
    active_vecs: list[tuple[float, float, float]] = []
    for vol_raw, ms_raw, vec_raw in zip(region_volumes, region_ms, region_mean_m):
        vol = _finite_float(vol_raw)
        ms = _finite_float(ms_raw)
        vec = _finite_vector(list(vec_raw) if isinstance(vec_raw, Sequence) else vec_raw)
        if vol is None or ms is None or vec is None:
            raise ValueError("Non-finite volume, Ms, or magnetization vector in compute_magnetization_averages")
        if vol > 0.0 and ms > 0.0:
            active_vols.append(vol)
            active_ms.append(ms)
            active_vecs.append(vec)

    checks: list[dict[str, Any]] = []
    if not active_vols:
        return {}, checks

    total_vol = sum(active_vols)
    moments = [ms * vol for ms, vol in zip(active_ms, active_vols)]
    total_moment = sum(moments)
    if total_vol <= 0.0 or total_moment <= 0.0:
        return {}, checks

    mx_vol = sum(v * m[0] for v, m in zip(active_vols, active_vecs)) / total_vol
    my_vol = sum(v * m[1] for v, m in zip(active_vols, active_vecs)) / total_vol
    mz_vol = sum(v * m[2] for v, m in zip(active_vols, active_vecs)) / total_vol

    mx_mom = sum(w * m[0] for w, m in zip(moments, active_vecs)) / total_moment
    my_mom = sum(w * m[1] for w, m in zip(moments, active_vecs)) / total_moment
    mz_mom = sum(w * m[2] for w, m in zip(moments, active_vecs)) / total_moment

    obs: dict[str, float] = {
        "mx_volume_weighted": mx_vol,
        "my_volume_weighted": my_vol,
        "mz_volume_weighted": mz_vol,
        "mx_moment_weighted": mx_mom,
        "my_moment_weighted": my_mom,
        "mz_moment_weighted": mz_mom,
    }

    ms_max = max(active_ms)
    ms_min = min(active_ms)
    is_heterogeneous = (ms_max - ms_min) > 1.0e-9 * ms_max

    if is_heterogeneous and oracle_mumax3 and requested_fields:
        ambiguous = sorted(
            {
                str(f).strip()
                for f in requested_fields
                if isinstance(f, str) and str(f).strip() in _AMBIGUOUS_MUMAX3_MAGNETIZATION_FIELDS
            }
        )
        if ambiguous:
            record_fidelity_check(
                checks,
                check_id="HETEROGENEOUS_MS_AVERAGING_AMBIGUITY",
                label="Unambiguous magnetization weighting for heterogeneous Ms vs MuMax3",
                expected=(
                    "mx_volume_weighted/my_volume_weighted/mz_volume_weighted (MuMax3 m.Average()) "
                    "or mx_moment_weighted/my_moment_weighted/mz_moment_weighted (Fullmag Ms dV)"
                ),
                observed={
                    "ambiguous_fields": ambiguous,
                    "ms_min_a_per_m": ms_min,
                    "ms_max_a_per_m": ms_max,
                },
                passed=False,
                severity="error",
                detail=(
                    f"Ambiguous magnetization observable(s) {ambiguous} requested for MuMax3 parity "
                    f"on heterogeneous Ms model (Ms in [{ms_min:.6g}, {ms_max:.6g}] A/m)."
                ),
            )

    return obs, checks


def _tet4_volume(
    a: tuple[float, float, float],
    b: tuple[float, float, float],
    c: tuple[float, float, float],
    d: tuple[float, float, float],
) -> float:
    abx, aby, abz = b[0] - a[0], b[1] - a[1], b[2] - a[2]
    acx, acy, acz = c[0] - a[0], c[1] - a[1], c[2] - a[2]
    adx, ady, adz = d[0] - a[0], d[1] - a[1], d[2] - a[2]
    det = (
        abx * (acy * adz - acz * ady)
        - aby * (acx * adz - acz * adx)
        + abz * (acx * ady - acy * adx)
    )
    return abs(det) / 6.0


def _fem_element_volume_and_corners(
    coords: list[tuple[float, float, float]],
    cell_type: str | None = None,
) -> tuple[float, list[int], list[float]] | None:
    ct = _enum_lower(cell_type)
    n = len(coords)
    if ct in ("tet4", "tet10") or (not ct and n in (4, 10)):
        if n < 4:
            return None
        return _tet4_volume(coords[0], coords[1], coords[2], coords[3]), [0, 1, 2, 3], [0.25] * 4
    if ct in ("pyramid5", "pyr5") or (not ct and n == 5):
        if n < 5:
            return None
        vol = _tet4_volume(coords[0], coords[1], coords[2], coords[4]) + _tet4_volume(
            coords[0], coords[2], coords[3], coords[4]
        )
        # Exact rational-pyramid quadrature weights: 3/16 on each base vertex, 1/4 at apex.
        return vol, [0, 1, 2, 3, 4], [0.1875, 0.1875, 0.1875, 0.1875, 0.25]
    if ct in ("prism6", "wedge6", "prism15", "prism18") or (not ct and n in (6, 15, 18)):
        if n < 6:
            return None
        vol = (
            _tet4_volume(coords[0], coords[1], coords[2], coords[3])
            + _tet4_volume(coords[1], coords[2], coords[3], coords[4])
            + _tet4_volume(coords[2], coords[3], coords[4], coords[5])
        )
        return vol, [0, 1, 2, 3, 4, 5], [1.0 / 6.0] * 6
    if ct in ("hex8", "hex20", "hex27") or (not ct and n in (8, 20, 27)):
        if n < 8:
            return None
        vol = (
            _tet4_volume(coords[0], coords[1], coords[3], coords[4])
            + _tet4_volume(coords[1], coords[2], coords[3], coords[6])
            + _tet4_volume(coords[1], coords[3], coords[4], coords[6])
            + _tet4_volume(coords[1], coords[4], coords[5], coords[6])
            + _tet4_volume(coords[3], coords[4], coords[6], coords[7])
        )
        return vol, [0, 1, 2, 3, 4, 5, 6, 7], [0.125] * 8
    return None


_FEM_CELL_VERTEX_COUNTS: dict[str, int] = {
    "tet4": 4,
    "pyramid5": 5,
    "prism6": 6,
    "hex8": 8,
}


def _count_and_validate_fem_mesh_cells(cells: Any, *, n_nodes: int | None = None) -> int:
    if isinstance(cells, Mapping):
        if "offsets" in cells or "types" in cells:
            raw_offsets = cells.get("offsets")
            raw_types = cells.get("types")
            raw_conn = cells.get("nodes")
            n_from_offsets: int | None = None
            n_from_types: int | None = None
            if raw_offsets is not None:
                if not isinstance(raw_offsets, list) or len(raw_offsets) < 1:
                    raise ValueError("FEM MeshIR cells.offsets must be a non-empty list of integers")
                offsets: list[int] = []
                for item in raw_offsets:
                    if isinstance(item, bool) or not isinstance(item, int) or item < 0:
                        raise ValueError("FEM MeshIR cells.offsets contains invalid offset")
                    offsets.append(item)
                if offsets[0] != 0 or any(offsets[i + 1] < offsets[i] for i in range(len(offsets) - 1)):
                    raise ValueError("FEM MeshIR cells.offsets must start at 0 and be non-decreasing")
                if isinstance(raw_conn, list):
                    if offsets[-1] != len(raw_conn):
                        raise ValueError(
                            f"FEM MeshIR cells.offsets[-1]={offsets[-1]} != len(cells.nodes)={len(raw_conn)}"
                        )
                    if n_nodes is not None:
                        for v in raw_conn:
                            if isinstance(v, bool) or not isinstance(v, int) or v < 0 or v >= n_nodes:
                                raise ValueError(f"FEM MeshIR cell vertex index {v!r} out of bounds [0, {n_nodes})")
                n_from_offsets = len(offsets) - 1
            if raw_types is not None:
                if not isinstance(raw_types, list):
                    raise ValueError("FEM MeshIR cells.types must be a list")
                norm_types: list[str] = []
                for ct in raw_types:
                    ct_key = str(ct).strip().lower() if isinstance(ct, str) else ""
                    if ct_key not in _FEM_CELL_VERTEX_COUNTS:
                        raise ValueError(f"Unsupported FEM cell topology {ct!r}")
                    norm_types.append(ct_key)
                n_from_types = len(norm_types)
                if n_from_offsets is not None:
                    if n_from_offsets != n_from_types:
                        raise ValueError(
                            f"FEM MeshIR CSR cell count mismatch: offsets={n_from_offsets}, types={n_from_types}"
                        )
                    for idx_c, ct_key in enumerate(norm_types):
                        arity = offsets[idx_c + 1] - offsets[idx_c]
                        if arity != _FEM_CELL_VERTEX_COUNTS[ct_key]:
                            raise ValueError(
                                f"FEM MeshIR cell {idx_c} ({ct_key}) has {arity} vertices, expected {_FEM_CELL_VERTEX_COUNTS[ct_key]}"
                            )
            if n_from_offsets is not None:
                return n_from_offsets
            if n_from_types is not None:
                return n_from_types
            raise ValueError("FEM MeshIR CSR cells missing both offsets and types")

        if any(k in cells for k in _FEM_CELL_VERTEX_COUNTS):
            total = 0
            for fam, expected_arity in _FEM_CELL_VERTEX_COUNTS.items():
                fam_cells = cells.get(fam)
                if fam_cells is None:
                    continue
                if not isinstance(fam_cells, list):
                    raise ValueError(f"FEM MeshIR cells.{fam} must be a list")
                for elem in fam_cells:
                    if not isinstance(elem, (list, tuple)) or len(elem) != expected_arity:
                        raise ValueError(f"FEM MeshIR {fam} cell must have {expected_arity} vertices")
                    if n_nodes is not None:
                        for v in elem:
                            if isinstance(v, bool) or not isinstance(v, int) or v < 0 or v >= n_nodes:
                                raise ValueError(f"FEM MeshIR cell vertex index {v!r} out of bounds [0, {n_nodes})")
                total += len(fam_cells)
            return total

    if isinstance(cells, list):
        for elem in cells:
            if not isinstance(elem, (list, tuple)) or len(elem) not in (4, 5, 6, 8):
                raise ValueError("FEM MeshIR flat cell list contains invalid element connectivity")
            if n_nodes is not None:
                for v in elem:
                    if isinstance(v, bool) or not isinstance(v, int) or v < 0 or v >= n_nodes:
                        raise ValueError(f"FEM MeshIR cell vertex index {v!r} out of bounds [0, {n_nodes})")
        return len(cells)

    raise ValueError("Invalid FEM MeshIR cells connectivity representation")


def _compute_fem_mesh_topology_fingerprints(mesh_ir: Mapping[str, Any]) -> set[str]:
    raw_explicit = mesh_ir.get("topology_fingerprint")
    explicit_fp = (
        raw_explicit.strip()
        if isinstance(raw_explicit, str) and raw_explicit.strip()
        else None
    )

    raw_nodes = mesh_ir.get("nodes")
    cells = mesh_ir.get("cells")
    if raw_nodes is None and cells is None:
        return {explicit_fp} if explicit_fp is not None else set()
    if not isinstance(raw_nodes, list) or not isinstance(cells, Mapping):
        if explicit_fp is not None:
            raise RuntimeError(
                "FEM MeshIR specifies topology_fingerprint alongside malformed nodes/cells geometry"
            )
        return set()

    nodes_f: list[list[float]] = []
    for nd in raw_nodes:
        nv = _finite_vector(nd)
        if nv is None:
            if explicit_fp is not None:
                raise RuntimeError(
                    "FEM MeshIR specifies topology_fingerprint alongside non-finite node coordinates"
                )
            return set()
        nodes_f.append([float(nv[0]), float(nv[1]), float(nv[2])])

    facets = mesh_ir.get("facets") if isinstance(mesh_ir.get("facets"), Mapping) else {}
    payload = {
        "nodes": nodes_f,
        "cells": {
            "types": [str(t) for t in (cells.get("types") or [])],
            "offsets": [int(x) for x in (cells.get("offsets") or [0])],
            "nodes": [int(x) for x in (cells.get("nodes") or [])],
            "global_ordinals": [int(x) for x in (cells.get("global_ordinals") or [])],
            "mesh_parts": [str(p) for p in (cells.get("mesh_parts") or [])],
        },
        "element_markers": [int(m) for m in (mesh_ir.get("element_markers") or [])],
        "facets": {
            "types": [str(t) for t in (facets.get("types") or [])],
            "roles": [str(r) for r in (facets.get("roles") or [])],
            "offsets": [int(x) for x in (facets.get("offsets") or [0])],
            "nodes": [int(x) for x in (facets.get("nodes") or [])],
            "global_ordinals": [int(x) for x in (facets.get("global_ordinals") or [])],
        },
        "boundary_markers": [int(b) for b in (mesh_ir.get("boundary_markers") or [])],
        "periodic_boundary_pairs": list(mesh_ir.get("periodic_boundary_pairs") or []),
        "periodic_node_pairs": list(mesh_ir.get("periodic_node_pairs") or []),
    }

    candidates: set[str] = set()
    try:
        enc_py = json.dumps(payload, separators=(",", ":"), ensure_ascii=False, allow_nan=False)
        fp_py = "sha256:" + hashlib.sha256(
            b"fullmag:fem-mesh-topology-fingerprint:v2" + enc_py.encode("utf-8")
        ).hexdigest()
        candidates.add(fp_py)

        enc_ryu = re.sub(
            r"([0-9])e\+0*([0-9]+)",
            r"\1e\2",
            re.sub(r"([0-9])e-0*([0-9]+)", r"\1e-\2", enc_py),
        )
        fp_ryu = "sha256:" + hashlib.sha256(
            b"fullmag:fem-mesh-topology-fingerprint:v2" + enc_ryu.encode("utf-8")
        ).hexdigest()
        candidates.add(fp_ryu)
    except (TypeError, ValueError):
        pass

    try:
        buf = bytearray(b"fullmag:fem-mesh-topology-fingerprint:v3")
        buf.extend(struct.pack("<Q", len(nodes_f)))
        for pt in nodes_f:
            buf.extend(struct.pack("<3d", pt[0], pt[1], pt[2]))

        cell_type_map = {"tet4": 1, "prism6": 2, "pyramid5": 3, "hex8": 4}
        c_types = payload["cells"]["types"]
        buf.extend(struct.pack("<Q", len(c_types)))
        for ct in c_types:
            buf.extend(struct.pack("<B", cell_type_map[ct]))

        for u32_seq in (payload["cells"]["offsets"], payload["cells"]["nodes"]):
            buf.extend(struct.pack("<Q", len(u32_seq)))
            for v in u32_seq:
                buf.extend(struct.pack("<I", v))

        c_ords = payload["cells"]["global_ordinals"]
        buf.extend(struct.pack("<Q", len(c_ords)))
        for v in c_ords:
            buf.extend(struct.pack("<Q", v))

        part_map = {"magnetic": 1, "transition_air": 2, "far_air": 3}
        c_parts = payload["cells"]["mesh_parts"]
        buf.extend(struct.pack("<Q", len(c_parts)))
        for p in c_parts:
            buf.extend(struct.pack("<B", part_map[p]))

        e_markers = payload["element_markers"]
        buf.extend(struct.pack("<Q", len(e_markers)))
        for v in e_markers:
            buf.extend(struct.pack("<I", v))

        facet_type_map = {"tri3": 1, "quad4": 2}
        f_types = payload["facets"]["types"]
        buf.extend(struct.pack("<Q", len(f_types)))
        for ft in f_types:
            buf.extend(struct.pack("<B", facet_type_map[ft]))

        role_map = {"exterior": 1, "material_interface": 2, "periodic_seam": 3}
        f_roles = payload["facets"]["roles"]
        buf.extend(struct.pack("<Q", len(f_roles)))
        for fr in f_roles:
            buf.extend(struct.pack("<B", role_map[fr]))

        for u32_seq in (payload["facets"]["offsets"], payload["facets"]["nodes"]):
            buf.extend(struct.pack("<Q", len(u32_seq)))
            for v in u32_seq:
                buf.extend(struct.pack("<I", v))

        f_ords = payload["facets"]["global_ordinals"]
        buf.extend(struct.pack("<Q", len(f_ords)))
        for v in f_ords:
            buf.extend(struct.pack("<Q", v))

        b_markers = payload["boundary_markers"]
        buf.extend(struct.pack("<Q", len(b_markers)))
        for v in b_markers:
            buf.extend(struct.pack("<I", v))

        def _pack_v3_str(s: str) -> None:
            raw_b = s.encode("utf-8")
            buf.extend(struct.pack("<Q", len(raw_b)))
            buf.extend(raw_b)

        pb_pairs = payload["periodic_boundary_pairs"]
        buf.extend(struct.pack("<Q", len(pb_pairs)))
        for pair in pb_pairs:
            if not isinstance(pair, Mapping):
                raise TypeError("periodic_boundary_pair must be a mapping")
            _pack_v3_str(str(pair["pair_id"]))
            for opt_s_key in ("source_marker", "destination_marker"):
                sv = pair.get(opt_s_key)
                if sv is None:
                    buf.extend(b"\x00")
                else:
                    buf.extend(b"\x01")
                    _pack_v3_str(str(sv))
            buf.extend(struct.pack("<II", int(pair.get("marker_a", 0)), int(pair.get("marker_b", 0))))
            tr = pair.get("translation")
            if tr is None:
                buf.extend(b"\x00")
            else:
                tv = _finite_vector(tr)
                if tv is None:
                    raise ValueError("non-finite periodic translation")
                buf.extend(b"\x01")
                buf.extend(struct.pack("<3d", tv[0], tv[1], tv[2]))
            tol = pair.get("tolerance", pair.get("tolerance_m"))
            if tol is None:
                buf.extend(b"\x00")
            else:
                tf = _finite_float(tol)
                if tf is None:
                    raise ValueError("non-finite periodic tolerance")
                buf.extend(b"\x01")
                buf.extend(struct.pack("<d", tf))
            for opt_s_key in ("axis_hint", "orientation", "pairing_policy"):
                sv = pair.get(opt_s_key)
                if sv is None:
                    buf.extend(b"\x00")
                else:
                    buf.extend(b"\x01")
                    _pack_v3_str(str(sv))

        pn_pairs = payload["periodic_node_pairs"]
        buf.extend(struct.pack("<Q", len(pn_pairs)))
        for pair in pn_pairs:
            if not isinstance(pair, Mapping):
                raise TypeError("periodic_node_pair must be a mapping")
            _pack_v3_str(str(pair["pair_id"]))
            buf.extend(struct.pack("<II", int(pair["node_a"]), int(pair["node_b"])))

        candidates.add(f"sha256:{hashlib.sha256(buf).hexdigest()}")
    except (KeyError, struct.error, TypeError, ValueError):
        pass

    if explicit_fp is not None:
        norm_explicit = (
            explicit_fp if explicit_fp.startswith("sha256:") else f"sha256:{explicit_fp}"
        )
        norm_candidates = {
            fp if fp.startswith("sha256:") else f"sha256:{fp}"
            for fp in candidates
        }
        if not norm_candidates or norm_explicit not in norm_candidates:
            raise RuntimeError(
                f"FEM MeshIR self-inconsistent topology_fingerprint: "
                f"explicit={explicit_fp!r}, recomputed={sorted(candidates)!r}"
            )

    return candidates


def _resolve_pyo3_fem_mesh_ir_extractor(
    fm_module: Any = None,
    explicit_hook: Callable[[str], Any] | None = None,
) -> Callable[[str], Any] | None:
    if callable(explicit_hook):
        return explicit_hook
    candidate_modules = [
        sys.modules.get("fullmag._fullmag_core"),
        sys.modules.get("_fullmag_core"),
        getattr(fm_module, "_fullmag_core", None) if fm_module is not None else None,
        getattr(sys.modules.get("fullmag._core"), "_native_core", None)
        if "fullmag._core" in sys.modules
        else None,
    ]
    for mod in candidate_modules:
        fn = getattr(mod, "extract_fem_mesh_ir_json", None) if mod is not None else None
        if callable(fn):
            return fn
    if "fullmag" in sys.modules or fm_module is not None:
        import importlib

        for mod_name in ("fullmag._fullmag_core", "_fullmag_core"):
            try:
                mod = importlib.import_module(mod_name)
            except Exception:
                continue
            fn = getattr(mod, "extract_fem_mesh_ir_json", None)
            if callable(fn):
                return fn
    return None


def _extract_problem_ir_dict_for_stage(problem: Any, fm_module: Any = None) -> dict[str, Any] | None:
    if isinstance(problem, Mapping):
        return dict(problem)
    to_ir = getattr(problem, "to_ir", None)
    if callable(to_ir):
        try:
            ir = to_ir()
            if isinstance(ir, Mapping):
                return dict(ir)
        except TypeError:
            sim_cls = getattr(fm_module, "Simulation", None) if fm_module is not None else None
            if callable(sim_cls):
                try:
                    sim_obj = sim_cls(problem)
                    sim_to_ir = getattr(sim_obj, "to_ir", None)
                    if callable(sim_to_ir):
                        ir = sim_to_ir()
                        if isinstance(ir, Mapping):
                            return dict(ir)
                except Exception:
                    pass
        except Exception:
            pass
    return None


def _enrich_fem_mesh_ir_regional_ms(
    mesh_doc: dict[str, Any],
    *,
    ir_dict: Mapping[str, Any] | None,
    problem: Any,
    bplan: Mapping[str, Any] | None,
    n_elements: int,
) -> None:
    marker_ms: dict[int, float] = {}
    if isinstance(bplan, Mapping):
        if isinstance(bplan.get("ms_element_field"), list) and len(bplan["ms_element_field"]) == n_elements:
            mesh_doc.setdefault("ms_element_field", list(bplan["ms_element_field"]))
        if isinstance(bplan.get("region_materials"), list):
            for rm in bplan["region_materials"]:
                if not isinstance(rm, Mapping):
                    continue
                mk = rm.get("element_marker", rm.get("marker", rm.get("domain_marker")))
                rm_mat = rm.get("material", rm)
                rm_ms = (
                    _finite_float(rm_mat.get("saturation_magnetisation", rm_mat.get("Ms")))
                    if isinstance(rm_mat, Mapping)
                    else None
                )
                if isinstance(mk, int) and not isinstance(mk, bool) and mk > 0 and rm_ms is not None:
                    marker_ms[mk] = rm_ms

    mat_by_name: dict[str, float] = {}
    ordered_mat_ms: list[float] = []
    if isinstance(ir_dict, Mapping) and isinstance(ir_dict.get("materials"), list):
        for mat in ir_dict["materials"]:
            if not isinstance(mat, Mapping):
                continue
            ms_val = _finite_float(mat.get("saturation_magnetisation", mat.get("Ms")))
            if ms_val is None:
                continue
            ordered_mat_ms.append(ms_val)
            for key_field in ("name", "material_id", "id"):
                m_name = mat.get(key_field)
                if isinstance(m_name, str) and m_name.strip():
                    mat_by_name[m_name.strip()] = ms_val

    if not marker_ms and isinstance(ir_dict, Mapping):
        for seq_key in ("regions", "objects", "magnets"):
            raw_seq = ir_dict.get(seq_key)
            if not isinstance(raw_seq, list) or not raw_seq:
                continue
            seq_ms: list[float] = []
            for entry in raw_seq:
                if not isinstance(entry, Mapping):
                    continue
                if entry.get("is_magnetic") is False or _enum_lower(entry.get("role")) == "airbox":
                    continue
                e_ms = _finite_float(entry.get("saturation_magnetisation", entry.get("Ms")))
                if e_ms is None:
                    mat_ref = entry.get("material") or entry.get("material_id") or entry.get("material_name")
                    if isinstance(mat_ref, Mapping):
                        e_ms = _finite_float(mat_ref.get("saturation_magnetisation", mat_ref.get("Ms")))
                    elif isinstance(mat_ref, str) and mat_ref.strip() in mat_by_name:
                        e_ms = mat_by_name[mat_ref.strip()]
                if e_ms is not None:
                    seq_ms.append(e_ms)
            if seq_ms:
                for idx_r, val_ms in enumerate(seq_ms, start=1):
                    marker_ms[idx_r] = val_ms
                break

    if not marker_ms:
        magnets = getattr(problem, "magnets", ()) or ()
        mag_ms: list[float] = []
        for mag in magnets:
            mat_obj = getattr(mag, "material", None)
            val_ms = _finite_float(
                getattr(mat_obj, "Ms", getattr(mat_obj, "saturation_magnetisation", None))
            )
            if val_ms is not None:
                mag_ms.append(val_ms)
        for idx_m, val_ms in enumerate(mag_ms, start=1):
            marker_ms[idx_m] = val_ms

    if not marker_ms and len(ordered_mat_ms) == 1:
        marker_ms[1] = ordered_mat_ms[0]
    elif not marker_ms and isinstance(bplan, Mapping) and isinstance(bplan.get("material"), Mapping):
        base_ms = _finite_float(
            bplan["material"].get("saturation_magnetisation", bplan["material"].get("Ms"))
        )
        if base_ms is not None:
            marker_ms[1] = base_ms

    if marker_ms:
        mesh_doc.setdefault(
            "region_ms_by_marker",
            {"0": 0.0, **{str(mk): float(ms) for mk, ms in sorted(marker_ms.items())}},
        )
        mesh_doc.setdefault(
            "region_materials",
            [
                {
                    "element_marker": int(mk),
                    "material": {"saturation_magnetisation": float(ms)},
                }
                for mk, ms in sorted(marker_ms.items())
            ],
        )


def _export_and_verify_stage_fem_mesh_ir(
    *,
    stage_id: str,
    problem: Any,
    fm_module: Any,
    stage_out_dir: Path,
    effective_stage_out: Path,
    native_prov: Mapping[str, Any],
    fem_mesh_ir_extractor: Callable[[str], Any] | None = None,
) -> Path | None:
    extractor = _resolve_pyo3_fem_mesh_ir_extractor(fm_module, fem_mesh_ir_extractor)
    ir_dict = _extract_problem_ir_dict_for_stage(problem, fm_module)
    bplan = native_prov.get("backend_plan") if isinstance(native_prov.get("backend_plan"), Mapping) else None

    extracted_from_pyo3 = False
    mesh_doc: dict[str, Any] | None = None
    if extractor is not None and ir_dict is not None:
        ir_json = json.dumps(ir_dict)
        raw_extracted = extractor(ir_json)
        if raw_extracted is not None:
            if isinstance(raw_extracted, str):
                parsed_ext = json.loads(raw_extracted)
            elif isinstance(raw_extracted, Mapping):
                parsed_ext = dict(raw_extracted)
            else:
                raise RuntimeError(
                    f"extract_fem_mesh_ir_json returned unsupported payload type {type(raw_extracted).__name__}"
                )
            if not isinstance(parsed_ext, dict):
                raise RuntimeError("extract_fem_mesh_ir_json did not return a JSON object")
            mesh_doc = dict(parsed_ext)
            extracted_from_pyo3 = True

    if mesh_doc is None:
        art_dir_str = native_prov.get("artifact_dir")
        disk_candidates = [
            effective_stage_out / "fem_mesh_ir.json",
            stage_out_dir / "fem_mesh_ir.json",
            effective_stage_out / "artifacts" / "fem_mesh_ir.json",
        ]
        if isinstance(art_dir_str, str) and art_dir_str.strip():
            disk_candidates.append(Path(art_dir_str) / "fem_mesh_ir.json")
        for cand in disk_candidates:
            if cand.is_file() and not cand.is_symlink():
                loaded = _read_json_dict(cand)
                if isinstance(loaded, dict):
                    mesh_doc = dict(loaded)
                    break

    if mesh_doc is None:
        return None

    def _purge_unverified_stage_mesh_files() -> None:
        for stale in (effective_stage_out / "fem_mesh_ir.json", stage_out_dir / "fem_mesh_ir.json"):
            try:
                if stale.is_file() and not stale.is_symlink():
                    stale.unlink()
            except OSError:
                pass

    try:
        raw_nodes = mesh_doc.get("nodes")
        if not isinstance(raw_nodes, list) or not raw_nodes or any(_finite_vector(n) is None for n in raw_nodes):
            raise ValueError(f"FEM MeshIR for stage '{stage_id}' has missing or non-finite nodes")
        n_nodes = len(raw_nodes)
        n_elements = _count_and_validate_fem_mesh_cells(mesh_doc.get("cells"), n_nodes=n_nodes)
        if n_elements <= 0:
            raise ValueError(f"FEM MeshIR for stage '{stage_id}' has zero elements")

        raw_markers = mesh_doc.get("element_markers")
        if raw_markers is not None:
            if not isinstance(raw_markers, list) or len(raw_markers) != n_elements:
                raise ValueError(
                    f"FEM MeshIR element_markers length mismatch in stage '{stage_id}': "
                    f"got {len(raw_markers) if isinstance(raw_markers, list) else type(raw_markers).__name__}, "
                    f"expected {n_elements}"
                )

        raw_meta = native_prov.get("raw_metadata") if isinstance(native_prov.get("raw_metadata"), Mapping) else None
        if not raw_meta:
            for meta_cand in (
                effective_stage_out / "metadata.json",
                effective_stage_out / "artifacts" / "metadata.json",
                stage_out_dir / "metadata.json",
                stage_out_dir / "artifacts" / "metadata.json",
            ):
                loaded_meta = _read_json_dict(meta_cand)
                if isinstance(loaded_meta, dict) and loaded_meta:
                    raw_meta = loaded_meta
                    break
        metadata = raw_meta if isinstance(raw_meta, Mapping) else {}
        meta_mesh = metadata.get("mesh") if isinstance(metadata.get("mesh"), Mapping) else {}
        art_layout = metadata.get("artifact_layout") if isinstance(metadata.get("artifact_layout"), Mapping) else {}

        expected_node_counts: list[int] = []
        for src_map, key_n in (
            (meta_mesh, "node_count"),
            (meta_mesh, "n_nodes"),
            (art_layout, "n_nodes"),
        ):
            val_n = _strict_nonneg_int(src_map.get(key_n)) if isinstance(src_map, Mapping) else None
            if val_n is not None:
                expected_node_counts.append(val_n)
        for exp_n in expected_node_counts:
            if n_nodes != exp_n:
                raise RuntimeError(
                    f"FEM MeshIR node count mismatch in stage '{stage_id}': "
                    f"len(nodes)={n_nodes}, metadata={exp_n}"
                )

        expected_elem_counts: list[int] = []
        for src_map, key_e in (
            (meta_mesh, "element_count"),
            (meta_mesh, "n_elements"),
            (art_layout, "n_elements"),
        ):
            val_e = _strict_nonneg_int(src_map.get(key_e)) if isinstance(src_map, Mapping) else None
            if val_e is not None:
                expected_elem_counts.append(val_e)
        for exp_e in expected_elem_counts:
            if n_elements != exp_e:
                raise RuntimeError(
                    f"FEM MeshIR element count mismatch in stage '{stage_id}': "
                    f"cells={n_elements}, metadata={exp_e}"
                )

        expected_fps: list[str] = []
        for src_map in (meta_mesh, art_layout):
            fp_val = src_map.get("topology_fingerprint") if isinstance(src_map, Mapping) else None
            if isinstance(fp_val, str) and fp_val.strip():
                expected_fps.append(fp_val.strip())

        if len(set(expected_fps)) > 1:
            raise RuntimeError(
                f"Conflicting topology_fingerprint inside metadata.json for stage '{stage_id}': {expected_fps!r}"
            )

        computed_fps = _compute_fem_mesh_topology_fingerprints(mesh_doc)
        verified_fp: str | None = None
        if expected_fps:
            target_fp = expected_fps[0]
            norm_target = target_fp if target_fp.startswith("sha256:") else f"sha256:{target_fp}"
            norm_computed = {
                fp if fp.startswith("sha256:") else f"sha256:{fp}"
                for fp in computed_fps
            }
            if norm_target not in norm_computed:
                raise RuntimeError(
                    f"FEM MeshIR topology_fingerprint mismatch in stage '{stage_id}': "
                    f"metadata={target_fp!r}, extracted={sorted(computed_fps)!r}"
                )
            verified_fp = target_fp
        elif extracted_from_pyo3 and computed_fps:
            verified_fp = sorted(computed_fps)[0]
    except Exception:
        _purge_unverified_stage_mesh_files()
        raise

    if verified_fp is not None:
        mesh_doc["topology_fingerprint"] = verified_fp
    _enrich_fem_mesh_ir_regional_ms(
        mesh_doc,
        ir_dict=ir_dict,
        problem=problem,
        bplan=bplan,
        n_elements=n_elements,
    )

    serialized = json.dumps(mesh_doc, indent=2) + "\n"
    effective_stage_out.mkdir(parents=True, exist_ok=True)
    primary_dest = effective_stage_out / "fem_mesh_ir.json"
    primary_dest.write_text(serialized, encoding="utf-8")
    if stage_out_dir.resolve() != effective_stage_out.resolve():
        stage_out_dir.mkdir(parents=True, exist_ok=True)
        (stage_out_dir / "fem_mesh_ir.json").write_text(serialized, encoding="utf-8")
    return primary_dest


def _load_stage_fem_mesh_ir(stage_rec: Mapping[str, Any]) -> dict[str, Any] | None:
    prov = stage_rec.get("provenance") if isinstance(stage_rec.get("provenance"), Mapping) else {}
    out_dir = Path(stage_rec["output_dir"])
    candidates = [out_dir / "fem_mesh_ir.json"]
    raw_stage_out = stage_rec.get("stage_out_dir")
    if isinstance(raw_stage_out, (str, Path)):
        stage_cand = Path(raw_stage_out) / "fem_mesh_ir.json"
        if stage_cand not in candidates:
            candidates.append(stage_cand)
    candidates.append(out_dir / "artifacts" / "fem_mesh_ir.json")
    art_dir = prov.get("artifact_dir") if isinstance(prov, Mapping) else None
    if isinstance(art_dir, str) and art_dir.strip():
        candidates.append(Path(art_dir) / "fem_mesh_ir.json")
    for cand in candidates:
        if cand.is_file() and not cand.is_symlink():
            parsed = _read_json_dict(cand)
            if isinstance(parsed, dict) and isinstance(parsed.get("nodes"), list):
                return parsed
    bplan = prov.get("backend_plan") if isinstance(prov, Mapping) else None
    if isinstance(bplan, Mapping) and isinstance(bplan.get("mesh"), Mapping):
        return dict(bplan["mesh"])
    return None


def _reconstruct_heterogeneous_ms_regions(
    stage_rec: Mapping[str, Any],
    final_step: Any,
) -> tuple[list[float], list[float], list[tuple[float, float, float]]] | None:
    """Reconstruct (volumes, ms_values, mean_m_vectors) ONLY when the stage has >= 2 distinct Ms > 0 values."""
    prov = stage_rec.get("provenance") if isinstance(stage_rec.get("provenance"), Mapping) else {}
    bplan = prov.get("backend_plan") if isinstance(prov, Mapping) else None
    disc = _enum_lower(prov.get("backend") if isinstance(prov, Mapping) else None)

    raw_vecs = getattr(stage_rec.get("result"), "final_magnetization", None)
    vectors: list[tuple[float, float, float]] | None = None
    if isinstance(raw_vecs, (list, tuple)) and raw_vecs:
        parsed_vecs: list[tuple[float, float, float]] = []
        ok = True
        for item in raw_vecs:
            v = _finite_vector(item)
            if v is None:
                ok = False
                break
            parsed_vecs.append(v)
        if ok:
            vectors = parsed_vecs
    if vectors is None:
        vectors = _read_zarr_final_magnetization_vectors(Path(stage_rec["output_dir"]), final_step=final_step)
    if not vectors:
        return None

    # 1. FEM path (fem_mesh_ir.json / backend_plan.mesh + ms_element_field / region_materials / nodal ms_field)
    if disc == "fem" or (isinstance(bplan, Mapping) and _enum_lower(bplan.get("kind")) == "fem"):
        mesh = _load_stage_fem_mesh_ir(stage_rec)
        if not isinstance(mesh, Mapping):
            return None
        raw_nodes = mesh.get("nodes")
        raw_markers = mesh.get("element_markers")
        cells = mesh.get("cells")
        if not isinstance(raw_nodes, list) or not raw_nodes:
            return None
        nodes: list[tuple[float, float, float]] = []
        for nd in raw_nodes:
            nv = _finite_vector(nd)
            if nv is None:
                return None
            nodes.append(nv)

        elem_conn: list[tuple[list[int], str | None]] = []
        if isinstance(cells, Mapping):
            offsets = cells.get("offsets")
            conn = cells.get("nodes")
            types = cells.get("types")
            if isinstance(offsets, list) and isinstance(conn, list) and len(offsets) >= 2:
                n_elems = len(offsets) - 1
                for e_idx in range(n_elems):
                    s_idx = offsets[e_idx]
                    e_end = offsets[e_idx + 1]
                    if not (isinstance(s_idx, int) and isinstance(e_end, int) and 0 <= s_idx < e_end <= len(conn)):
                        return None
                    v_ids = [int(v) for v in conn[s_idx:e_end]]
                    ct = str(types[e_idx]) if isinstance(types, list) and e_idx < len(types) else None
                    elem_conn.append((v_ids, ct))
        elif isinstance(cells, list):
            for entry in cells:
                if not isinstance(entry, (list, tuple)):
                    return None
                elem_conn.append(([int(v) for v in entry], None))
        if not elem_conn:
            return None

        n_elems = len(elem_conn)
        markers = (
            [int(m) if isinstance(m, int) and not isinstance(m, bool) else 1 for m in raw_markers]
            if isinstance(raw_markers, list) and len(raw_markers) == n_elems
            else [1] * n_elems
        )

        mat_dict = bplan.get("material") if isinstance(bplan, Mapping) and isinstance(bplan.get("material"), Mapping) else {}
        base_ms = _finite_float(mat_dict.get("saturation_magnetisation", mat_dict.get("Ms"))) or 0.0
        ms_elem_field = (
            bplan.get("ms_element_field")
            if isinstance(bplan, Mapping) and isinstance(bplan.get("ms_element_field"), list)
            else mesh.get("ms_element_field")
        )
        nodal_ms_field = mat_dict.get("ms_field") if isinstance(mat_dict, Mapping) else None
        marker_ms_map: dict[int, float] = {}
        for rm_owner in (bplan, mesh):
            if isinstance(rm_owner, Mapping) and isinstance(rm_owner.get("region_materials"), list):
                for rm in rm_owner["region_materials"]:
                    if not isinstance(rm, Mapping):
                        continue
                    mk = rm.get("element_marker", rm.get("marker", rm.get("domain_marker")))
                    rm_mat = rm.get("material", rm)
                    rm_ms = (
                        _finite_float(rm_mat.get("saturation_magnetisation", rm_mat.get("Ms")))
                        if isinstance(rm_mat, Mapping)
                        else None
                    )
                    if isinstance(mk, int) and not isinstance(mk, bool) and mk not in marker_ms_map and rm_ms is not None:
                        marker_ms_map[mk] = rm_ms
        if isinstance(mesh.get("region_ms_by_marker"), Mapping):
            for raw_mk, raw_val in mesh["region_ms_by_marker"].items():
                try:
                    mk_int = int(raw_mk)
                except (TypeError, ValueError):
                    continue
                ms_v = _finite_float(raw_val)
                if mk_int > 0 and mk_int not in marker_ms_map and ms_v is not None:
                    marker_ms_map[mk_int] = ms_v

        vols: list[float] = []
        ms_list: list[float] = []
        mean_m_list: list[tuple[float, float, float]] = []
        nodal_m_mode = len(vectors) == len(nodes)
        elem_m_mode = len(vectors) == n_elems
        if not (nodal_m_mode or elem_m_mode):
            return None

        for e_idx, (v_ids, ct) in enumerate(elem_conn):
            mk = markers[e_idx]
            if mk <= 0:
                continue
            if any(v < 0 or v >= len(nodes) for v in v_ids):
                return None
            coords = [nodes[v] for v in v_ids]
            vc = _fem_element_volume_and_corners(coords, ct)
            if vc is None:
                return None
            vol, corner_local, corner_weights = vc
            if vol <= 0.0:
                continue

            if isinstance(ms_elem_field, list) and len(ms_elem_field) == n_elems:
                e_ms = _finite_float(ms_elem_field[e_idx]) or 0.0
            elif mk in marker_ms_map:
                e_ms = marker_ms_map[mk]
            elif isinstance(nodal_ms_field, list) and len(nodal_ms_field) == len(nodes):
                e_ms = sum(
                    w * (_finite_float(nodal_ms_field[v_ids[c]]) or 0.0)
                    for c, w in zip(corner_local, corner_weights)
                )
            else:
                e_ms = base_ms

            if e_ms <= 0.0:
                continue

            if nodal_m_mode:
                cx = sum(w * vectors[v_ids[c]][0] for c, w in zip(corner_local, corner_weights))
                cy = sum(w * vectors[v_ids[c]][1] for c, w in zip(corner_local, corner_weights))
                cz = sum(w * vectors[v_ids[c]][2] for c, w in zip(corner_local, corner_weights))
                e_m = (cx, cy, cz)
            else:
                e_m = vectors[e_idx]

            vols.append(vol)
            ms_list.append(e_ms)
            mean_m_list.append(e_m)

        if not ms_list or (max(ms_list) - min(ms_list)) <= 1.0e-9 * max(ms_list):
            return None
        return vols, ms_list, mean_m_list

    # 2. FDM Multilayer path
    if isinstance(bplan, Mapping):
        ml_owner = (
            bplan
            if isinstance(bplan.get("layers"), list)
            else (
                bplan.get("multilayer_layout")
                if isinstance(bplan.get("multilayer_layout"), Mapping)
                else None
            )
        )
        if isinstance(ml_owner, Mapping) and isinstance(ml_owner.get("layers"), list) and ml_owner["layers"]:
            vols = []
            ms_list = []
            mean_m_list = []
            offset = 0
            for layer in ml_owner["layers"]:
                if not isinstance(layer, Mapping):
                    continue
                c_size = layer.get("native_cell_size") or layer.get("cell_size") or [1.0, 1.0, 1.0]
                if not (isinstance(c_size, (list, tuple)) and len(c_size) == 3):
                    return None
                c_vol = float(c_size[0]) * float(c_size[1]) * float(c_size[2])
                grid_obj = layer.get("native_grid") if layer.get("native_grid") is not None else layer.get("grid")
                cells_triple = (
                    grid_obj
                    if isinstance(grid_obj, (list, tuple)) and len(grid_obj) == 3
                    else (grid_obj.get("cells") if isinstance(grid_obj, Mapping) else layer.get("cells"))
                )
                layer_count = layer.get("cell_count")
                if not isinstance(layer_count, int) and isinstance(cells_triple, (list, tuple)) and len(cells_triple) == 3:
                    layer_count = int(cells_triple[0]) * int(cells_triple[1]) * int(cells_triple[2])
                if not isinstance(layer_count, int) or layer_count <= 0 or offset + layer_count > len(vectors):
                    return None
                layer_mask = (
                    layer.get("native_active_mask")
                    if isinstance(layer.get("native_active_mask"), list)
                    else (layer.get("active_mask") if isinstance(layer.get("active_mask"), list) else None)
                )
                l_mat = layer.get("material") if isinstance(layer.get("material"), Mapping) else layer
                l_base_ms = _finite_float(l_mat.get("saturation_magnetisation", l_mat.get("Ms"))) or 0.0
                l_ms_field = l_mat.get("ms_field") if isinstance(l_mat, Mapping) else None
                for local_i in range(layer_count):
                    if isinstance(layer_mask, list) and local_i < len(layer_mask) and not bool(layer_mask[local_i]):
                        continue
                    c_ms = (
                        (_finite_float(l_ms_field[local_i]) or 0.0)
                        if isinstance(l_ms_field, list) and len(l_ms_field) == layer_count
                        else l_base_ms
                    )
                    if c_ms > 0.0 and c_vol > 0.0:
                        vols.append(c_vol)
                        ms_list.append(c_ms)
                        mean_m_list.append(vectors[offset + local_i])
                offset += layer_count
            if ms_list and (max(ms_list) - min(ms_list)) > 1.0e-9 * max(ms_list):
                return vols, ms_list, mean_m_list

    # 3. Single-grid FDM path
    if isinstance(bplan, Mapping):
        mat = bplan.get("material") if isinstance(bplan.get("material"), Mapping) else {}
        ms_field = mat.get("ms_field") if isinstance(mat, Mapping) else None
        if isinstance(ms_field, list) and len(ms_field) == len(vectors):
            c_size = bplan.get("cell_size")
            c_vol = (
                float(c_size[0]) * float(c_size[1]) * float(c_size[2])
                if isinstance(c_size, (list, tuple)) and len(c_size) == 3
                else 1.0
            )
            active_mask = bplan.get("active_mask")
            vols = []
            ms_list = []
            mean_m_list = []
            for idx_cell, (raw_ms, vec) in enumerate(zip(ms_field, vectors)):
                if isinstance(active_mask, list) and idx_cell < len(active_mask) and not active_mask[idx_cell]:
                    continue
                c_ms = _finite_float(raw_ms) or 0.0
                if c_ms > 0.0 and c_vol > 0.0:
                    vols.append(c_vol)
                    ms_list.append(c_ms)
                    mean_m_list.append(vec)
            if ms_list and (max(ms_list) - min(ms_list)) > 1.0e-9 * max(ms_list):
                return vols, ms_list, mean_m_list

    return None


def _strip_yaml_comment(line: str) -> str:
    in_single = False
    in_double = False
    for idx, ch in enumerate(line):
        if ch == "'" and not in_double:
            in_single = not in_single
        elif ch == '"' and not in_single:
            in_double = not in_double
        elif ch == "#" and not in_single and not in_double:
            return line[:idx]
    return line


def _extract_yaml_mumax3_actual_fields(text: str) -> list[str]:
    """Parse `actual.field` from `assertions:` items where `kind == parity.close` and `baseline.source == oracle_mumax3`."""
    cleaned_lines = [_strip_yaml_comment(raw).rstrip() for raw in text.splitlines()]
    assertions_indent: int | None = None
    start_idx = 0
    for idx, line in enumerate(cleaned_lines):
        m_hdr = re.match(r"^(\s*)assertions\s*:\s*$", line)
        if m_hdr:
            assertions_indent = len(m_hdr.group(1))
            start_idx = idx + 1
            break
    if assertions_indent is None:
        return []

    item_indent: int | None = None
    items: list[list[tuple[int, str]]] = []
    current_item: list[tuple[int, str]] | None = None

    for line in cleaned_lines[start_idx:]:
        if not line.strip():
            continue
        indent = len(line) - len(line.lstrip(" "))
        if indent <= assertions_indent and not line.lstrip(" ").startswith("-"):
            break
        m_item = re.match(r"^(\s*)-\s*(.*)$", line)
        if m_item:
            dash_indent = len(m_item.group(1))
            if dash_indent < assertions_indent:
                break
            if item_indent is None:
                item_indent = dash_indent
            if dash_indent == item_indent:
                if current_item is not None:
                    items.append(current_item)
                rest = m_item.group(2).strip()
                current_item = [(dash_indent + 2, rest)] if rest else []
                continue
        if current_item is not None:
            current_item.append((indent, line.strip()))

    if current_item is not None:
        items.append(current_item)

    fields_out: list[str] = []
    for item_lines in items:
        is_parity_close = False
        is_mumax3_baseline = False
        actual_field: str | None = None

        i = 0
        while i < len(item_lines):
            ind, content = item_lines[i]
            if re.match(r"^kind\s*:\s*['\"]?parity\.close['\"]?\s*$", content):
                is_parity_close = True
                i += 1
                continue

            m_base_inline = re.match(r"^baseline\s*:\s*\{([^}]*)\}\s*$", content)
            if m_base_inline:
                if re.search(r"\bsource\s*:\s*['\"]?oracle_mumax3['\"]?\b", m_base_inline.group(1)):
                    is_mumax3_baseline = True
                i += 1
                continue
            if re.match(r"^baseline\s*:\s*$", content):
                j = i + 1
                while j < len(item_lines) and item_lines[j][0] > ind:
                    if re.match(r"^source\s*:\s*['\"]?oracle_mumax3['\"]?\s*$", item_lines[j][1]):
                        is_mumax3_baseline = True
                    j += 1
                i = j
                continue

            m_act_inline = re.match(r"^actual\s*:\s*\{([^}]*)\}\s*$", content)
            if m_act_inline:
                m_fld = re.search(r"\bfield\s*:\s*['\"]?([A-Za-z0-9_]+)['\"]?", m_act_inline.group(1))
                if m_fld:
                    actual_field = m_fld.group(1)
                i += 1
                continue
            if re.match(r"^actual\s*:\s*$", content):
                j = i + 1
                while j < len(item_lines) and item_lines[j][0] > ind:
                    m_fld_blk = re.match(r"^field\s*:\s*['\"]?([A-Za-z0-9_]+)['\"]?\s*$", item_lines[j][1])
                    if m_fld_blk:
                        actual_field = m_fld_blk.group(1)
                    j += 1
                i = j
                continue

            i += 1

        if is_parity_close and is_mumax3_baseline and actual_field:
            fields_out.append(actual_field)

    return fields_out


def _extract_mumax3_parity_requested_fields(
    spec: Mapping[str, Any] | None,
    script_path: str | Path | None,
) -> list[str]:
    """Extract observable fields referenced by MuMax3 `parity.close` assertions in spec or scenario.yaml."""
    requested: list[str] = []
    if isinstance(spec, Mapping):
        for direct_key in ("requested_fields", "mumax3_parity_fields", "oracle_parity_fields"):
            raw_list = spec.get(direct_key)
            if isinstance(raw_list, (list, tuple)):
                for item in raw_list:
                    if isinstance(item, str) and item.strip():
                        requested.append(item.strip())
        raw_assertions = spec.get("assertions")
        if isinstance(raw_assertions, (list, tuple)):
            for a in raw_assertions:
                if not isinstance(a, Mapping) or a.get("kind") != "parity.close":
                    continue
                baseline = a.get("baseline")
                if isinstance(baseline, Mapping) and baseline.get("source") == "oracle_mumax3":
                    actual = a.get("actual")
                    fld = actual.get("field") if isinstance(actual, Mapping) else None
                    if isinstance(fld, str) and fld.strip():
                        requested.append(fld.strip())

    candidate_dirs: list[Path] = []
    pkg_env = os.environ.get("TESTLAB_PACKAGE_DIR", "").strip()
    if pkg_env:
        candidate_dirs.append(Path(pkg_env))
    if script_path is not None:
        candidate_dirs.append(Path(script_path).resolve().parent)

    seen: set[Path] = set()
    for d in candidate_dirs:
        try:
            rd = d.resolve()
        except OSError:
            continue
        if rd in seen or not rd.is_dir():
            continue
        seen.add(rd)
        for yaml_name in ("scenario.yaml", "scenario.yml", "manifest.yaml"):
            yp = rd / yaml_name
            if not yp.is_file() or yp.is_symlink():
                continue
            try:
                text = yp.read_text(encoding="utf-8")
            except OSError:
                continue
            requested.extend(_extract_yaml_mumax3_actual_fields(text))
    return requested


def extract_parametric_energy_conservation(
    *,
    stage_model: Mapping[str, Any],
    e_start: float,
    e_end: float,
    ms_max: float = 0.0,
    v_mag: float = 0.0,
    precision: str = "double",
    damped_delta_e: float | None = None,
    max_relative_drift: float | None = None,
    max_abs_drift_j: float | None = None,
    max_energy_ratio_R: float | None = None,
    require_damped_reference_stage: bool = False,
) -> dict[str, Any]:
    """Compute parametric energy conservation drift across arbitrary geometry and conservative terms."""
    es = _finite_float(e_start)
    ee = _finite_float(e_end)
    ms_val = _finite_float(ms_max) or 0.0
    v_val = _finite_float(v_mag) or 0.0
    if es is None or ee is None or ms_val < 0.0 or v_val < 0.0:
        raise ValueError("e_start, e_end, ms_max, and v_mag must be finite (with ms_max >= 0, v_mag >= 0)")

    alpha_val = _finite_float(stage_model.get("alpha", 0.0))
    temp_val = _finite_float(stage_model.get("temperature_K", 0.0))
    td_drive = bool(stage_model.get("time_dependent_drive", False))
    spin_drv = bool(stage_model.get("spin_driven", False))
    precessional = stage_model.get("precessional", True) is not False

    applicable = (
        alpha_val == 0.0
        and temp_val == 0.0
        and not td_drive
        and not spin_drv
        and precessional
    )
    mag_scale = 0.5 * _MU0_SI * (ms_val ** 2) * v_val if (ms_val > 0.0 and v_val > 0.0) else 0.0
    e_scale = max(abs(es), abs(ee), mag_scale)
    delta_e = ee - es
    drift_abs = abs(delta_e)
    drift_rel = (drift_abs / e_scale) if e_scale > 0.0 else (0.0 if drift_abs == 0.0 else math.inf)
    eps = 2.0 ** (-23 if _enum_lower(precision) == "single" else -52)
    floor_j = 64.0 * eps * e_scale

    ratio_r: float | None = None
    if damped_delta_e is not None and math.isfinite(damped_delta_e) and damped_delta_e < -floor_j:
        ratio_r = abs(delta_e / damped_delta_e)

    passed = applicable and math.isfinite(drift_rel)
    if passed and max_abs_drift_j is not None:
        passed = drift_abs <= float(max_abs_drift_j)
    if passed and max_relative_drift is not None:
        passed = drift_rel <= float(max_relative_drift)
    if passed and (require_damped_reference_stage or max_energy_ratio_R is not None):
        passed = (
            ratio_r is not None
            and math.isfinite(ratio_r)
            and (max_energy_ratio_R is None or ratio_r <= float(max_energy_ratio_R))
        )

    out: dict[str, Any] = {
        "applicable": applicable,
        "passed": passed,
        "e_start": es,
        "e_end": ee,
        "delta_e": delta_e,
        "energy_scale_j": e_scale,
        "energy_drift_abs": drift_abs,
        "energy_drift_rel": drift_rel,
        "ms_max": ms_val,
        "v_mag": v_val,
        "roundoff_floor_j": floor_j,
    }
    if ratio_r is not None and math.isfinite(ratio_r):
        out["energy_ratio_R"] = ratio_r
    return out


def _extract_stage_conservative_model_and_scales(
    stage_rec: Mapping[str, Any],
) -> tuple[dict[str, Any], float, float]:
    """Extract (stage_model, ms_max, v_mag) for any 4-lane stage (FDM, FDM multilayer, FEM)."""
    problem = stage_rec.get("problem")
    prov = stage_rec.get("provenance") if isinstance(stage_rec.get("provenance"), Mapping) else {}
    bplan = prov.get("backend_plan") if isinstance(prov, Mapping) else None

    alpha_candidates: list[float] = []
    damping_native = prov.get("damping") if isinstance(prov, Mapping) else None
    if isinstance(damping_native, (int, float)) and not isinstance(damping_native, bool) and math.isfinite(damping_native):
        alpha_candidates.append(float(damping_native))
    if isinstance(bplan, Mapping) and isinstance(bplan.get("material"), Mapping):
        mat_bp = bplan["material"]
        d_bp = _finite_float(mat_bp.get("damping", mat_bp.get("alpha")))
        if d_bp is not None:
            alpha_candidates.append(d_bp)
        alpha_fld = mat_bp.get("alpha_field")
        if isinstance(alpha_fld, list):
            for af in alpha_fld:
                af_v = _finite_float(af)
                if af_v is not None:
                    alpha_candidates.append(af_v)
    if isinstance(bplan, Mapping):
        ml_src = (
            bplan
            if isinstance(bplan.get("layers"), list)
            else (
                bplan.get("multilayer_layout")
                if isinstance(bplan.get("multilayer_layout"), Mapping)
                else None
            )
        )
        if isinstance(ml_src, Mapping) and isinstance(ml_src.get("layers"), list):
            for layer in ml_src["layers"]:
                if isinstance(layer, Mapping):
                    lm = layer.get("material", layer)
                    if isinstance(lm, Mapping):
                        ld = _finite_float(lm.get("damping", lm.get("alpha")))
                        if ld is not None:
                            alpha_candidates.append(ld)
                        if isinstance(lm.get("alpha_field"), list):
                            for af in lm["alpha_field"]:
                                af_v = _finite_float(af)
                                if af_v is not None:
                                    alpha_candidates.append(af_v)
    magnets = getattr(problem, "magnets", ()) or ()
    for mag in magnets:
        mat_obj = getattr(mag, "material", None)
        if mat_obj is not None:
            a_auth = _finite_float(getattr(mat_obj, "alpha", None))
            if a_auth is not None:
                alpha_candidates.append(a_auth)
            af_auth = getattr(mat_obj, "alpha_field", None)
            if isinstance(af_auth, (list, tuple)):
                for af in af_auth:
                    af_v = _finite_float(af)
                    if af_v is not None:
                        alpha_candidates.append(af_v)
    alpha_eff = max((abs(a) for a in alpha_candidates), default=1.0)

    temp_candidates: list[float] = []
    if isinstance(bplan, Mapping):
        t_bp = _finite_float(bplan.get("temperature"))
        if t_bp is not None:
            temp_candidates.append(t_bp)
        if bplan.get("thermal_seed_config") is not None and (t_bp is None or t_bp > 0.0):
            temp_candidates.append(max(t_bp or 1.0, 1.0))
    t_prob = _finite_float(getattr(problem, "temperature", None))
    if t_prob is not None:
        temp_candidates.append(t_prob)
    for term in getattr(problem, "energy", ()) or ():
        if "thermal" in type(term).__name__.lower():
            tt = _finite_float(getattr(term, "temperature", None))
            temp_candidates.append(tt if tt is not None else 1.0)
    temp_eff = max((abs(t) for t in temp_candidates), default=0.0)

    td_drive = False
    if isinstance(bplan, Mapping):
        if any(
            bplan.get(k)
            for k in (
                "field_drives",
                "regional_field_drive_bases",
                "antenna_zeeman_masks",
                "mask_field_term_bases",
                "solved_antenna_drive_bases",
            )
        ):
            td_drive = True
    if any(
        getattr(drv, "enabled", True)
        for attr_name in ("field_drives", "mask_field_drives", "solved_antenna_drives")
        for drv in (getattr(problem, attr_name, ()) or ())
    ):
        td_drive = True

    spin_driven = False
    if isinstance(bplan, Mapping):
        cur = bplan.get("current_density")
        if (
            (cur is not None and _finite_vector(cur) not in (None, (0.0, 0.0, 0.0)))
            or any((_finite_float(bplan.get(k)) or 0.0) != 0.0 for k in ("sot_current_density", "oersted_current"))
            or any(bplan.get(k) is not None for k in ("sot_drive", "spin_torque_contract", "stt_degree", "stt_spin_polarization"))
            or any(bplan.get(k) for k in ("current_modules", "spin_transport_plans", "charge_transport_plans", "fdm_gpu_charge_transports"))
        ):
            spin_driven = True
    if getattr(problem, "spin_torque", None) is not None or any(
        getattr(problem, k, None) for k in ("current_modules", "spin_torques", "spin_transports")
    ):
        spin_driven = True

    precessional = bool(prov.get("precessional", True)) if isinstance(prov, Mapping) else True
    study_kind = _extract_canonical_study_kind(problem, prov if isinstance(prov, Mapping) else None)
    if study_kind != "time_evolution":
        precessional = False

    ms_candidates: list[float] = []
    if isinstance(bplan, Mapping):
        mat_bp = bplan.get("material")
        if isinstance(mat_bp, Mapping):
            ms_s = _positive_finite_float(mat_bp.get("saturation_magnetisation", mat_bp.get("Ms")))
            if ms_s is not None:
                ms_candidates.append(ms_s)
            if isinstance(mat_bp.get("ms_field"), list):
                for v in mat_bp["ms_field"]:
                    pv = _positive_finite_float(v)
                    if pv is not None:
                        ms_candidates.append(pv)
        if isinstance(bplan.get("ms_element_field"), list):
            for v in bplan["ms_element_field"]:
                pv = _positive_finite_float(v)
                if pv is not None:
                    ms_candidates.append(pv)
        for list_owner in (
            bplan,
            bplan.get("multilayer_layout") if isinstance(bplan.get("multilayer_layout"), Mapping) else None,
        ):
            if not isinstance(list_owner, Mapping):
                continue
            for list_key in ("region_materials", "layers"):
                if isinstance(list_owner.get(list_key), list):
                    for item in list_owner[list_key]:
                        if isinstance(item, Mapping):
                            im = item.get("material", item)
                            if isinstance(im, Mapping):
                                pv = _positive_finite_float(im.get("saturation_magnetisation", im.get("Ms")))
                                if pv is not None:
                                    ms_candidates.append(pv)
                                if isinstance(im.get("ms_field"), list):
                                    l_mask = item.get("native_active_mask") if isinstance(item.get("native_active_mask"), list) else None
                                    for idx_m, v in enumerate(im["ms_field"]):
                                        if l_mask is not None and idx_m < len(l_mask) and not bool(l_mask[idx_m]):
                                            continue
                                        pvm = _positive_finite_float(v)
                                        if pvm is not None:
                                            ms_candidates.append(pvm)
    for mag in magnets:
        mat_obj = getattr(mag, "material", None)
        pv = _positive_finite_float(getattr(mat_obj, "Ms", None))
        if pv is not None:
            ms_candidates.append(pv)
    ms_max = max(ms_candidates, default=0.0)

    v_mag = 0.0
    if isinstance(bplan, Mapping):
        ml_vol_owner = (
            bplan
            if isinstance(bplan.get("layers"), list)
            else (
                bplan.get("multilayer_layout")
                if isinstance(bplan.get("multilayer_layout"), Mapping) and isinstance(bplan["multilayer_layout"].get("layers"), list)
                else None
            )
        )
        if isinstance(ml_vol_owner, Mapping) and isinstance(ml_vol_owner.get("layers"), list) and ml_vol_owner["layers"]:
            vol_sum_ml = 0.0
            for layer in ml_vol_owner["layers"]:
                if not isinstance(layer, Mapping):
                    continue
                c_size_l = layer.get("native_cell_size") or layer.get("cell_size")
                grid_l = layer.get("native_grid") if layer.get("native_grid") is not None else layer.get("grid")
                cells_l = (
                    grid_l
                    if isinstance(grid_l, (list, tuple)) and len(grid_l) == 3
                    else (grid_l.get("cells") if isinstance(grid_l, Mapping) else layer.get("cells"))
                )
                if not (isinstance(c_size_l, (list, tuple)) and len(c_size_l) == 3 and isinstance(cells_l, (list, tuple)) and len(cells_l) == 3):
                    continue
                c_vol_l = float(c_size_l[0]) * float(c_size_l[1]) * float(c_size_l[2])
                n_box = int(cells_l[0]) * int(cells_l[1]) * int(cells_l[2])
                l_mask = (
                    layer.get("native_active_mask")
                    if isinstance(layer.get("native_active_mask"), list)
                    else (layer.get("active_mask") if isinstance(layer.get("active_mask"), list) else None)
                )
                n_act_l = sum(1 for a in l_mask if bool(a)) if isinstance(l_mask, list) else n_box
                vol_sum_ml += c_vol_l * max(n_act_l, 0)
            v_mag = vol_sum_ml
        elif _enum_lower(bplan.get("kind")) == "fdm":
            c_size = bplan.get("cell_size")
            grid = bplan.get("grid")
            cells = grid.get("cells") if isinstance(grid, Mapping) else None
            if (
                isinstance(c_size, (list, tuple))
                and len(c_size) == 3
                and isinstance(cells, (list, tuple))
                and len(cells) == 3
            ):
                c_vol = float(c_size[0]) * float(c_size[1]) * float(c_size[2])
                active_mask = bplan.get("active_mask")
                n_act = (
                    sum(1 for a in active_mask if a)
                    if isinstance(active_mask, list)
                    else int(cells[0]) * int(cells[1]) * int(cells[2])
                )
                v_mag = c_vol * max(n_act, 0)
    if v_mag <= 0.0 and (
        _enum_lower(prov.get("backend")) == "fem"
        or (isinstance(bplan, Mapping) and _enum_lower(bplan.get("kind")) == "fem")
    ):
        mesh = _load_stage_fem_mesh_ir(stage_rec)
        if isinstance(mesh, Mapping):
            if ms_max <= 0.0 and isinstance(mesh.get("region_ms_by_marker"), Mapping):
                for raw_ms_v in mesh["region_ms_by_marker"].values():
                    pv_ms = _positive_finite_float(raw_ms_v)
                    if pv_ms is not None and pv_ms > ms_max:
                        ms_max = pv_ms
            raw_nodes = mesh.get("nodes")
            raw_markers = mesh.get("element_markers")
            cells_ir = mesh.get("cells")
            if isinstance(raw_nodes, list) and raw_nodes:
                pts = [_finite_vector(nd) for nd in raw_nodes]
                if all(p is not None for p in pts):
                    clean_pts = [p for p in pts if p is not None]
                    if isinstance(cells_ir, Mapping) and isinstance(cells_ir.get("offsets"), list) and isinstance(cells_ir.get("nodes"), list):
                        offs = cells_ir["offsets"]
                        conn = cells_ir["nodes"]
                        types = cells_ir.get("types")
                        vol_sum = 0.0
                        for e_i in range(len(offs) - 1):
                            if isinstance(raw_markers, list) and e_i < len(raw_markers) and raw_markers[e_i] == 0:
                                continue
                            s_i, e_end = offs[e_i], offs[e_i + 1]
                            if isinstance(s_i, int) and isinstance(e_end, int) and 0 <= s_i < e_end <= len(conn):
                                c_pts = [clean_pts[int(v)] for v in conn[s_i:e_end] if 0 <= int(v) < len(clean_pts)]
                                ct = str(types[e_i]) if isinstance(types, list) and e_i < len(types) else None
                                vc = _fem_element_volume_and_corners(c_pts, ct)
                                if vc is not None:
                                    vol_sum += vc[0]
                        v_mag = vol_sum
    if v_mag <= 0.0:
        for mag in magnets:
            geom = getattr(mag, "geometry", None)
            sz = _finite_vector(getattr(geom, "size", None))
            if sz is not None and all(s > 0.0 for s in sz):
                v_mag += sz[0] * sz[1] * sz[2]

    stage_model = {
        "alpha": alpha_eff,
        "temperature_K": temp_eff,
        "time_dependent_drive": td_drive,
        "spin_driven": spin_driven,
        "precessional": precessional,
    }
    return stage_model, ms_max, v_mag


def _resolve_energy_conservation_spec(explicit_req: Mapping[str, Any]) -> dict[str, Any] | None:
    raw = explicit_req.get("energy_conservation_spec")
    if isinstance(raw, Mapping):
        return dict(raw)
    env_json = os.environ.get("FULLMAGVALID_ENERGY_CONSERVATION_SPEC_JSON", "").strip()
    if env_json:
        try:
            parsed = json.loads(env_json)
            if isinstance(parsed, Mapping):
                return dict(parsed)
        except json.JSONDecodeError:
            pass
    return None


def _resolve_stage_artifact_roots(stage_out_dir: Path, res: Any) -> list[Path]:
    roots: list[Path] = []
    res_out = getattr(res, "output_dir", None) if res is not None else None
    for cand in (
        Path(res_out) if isinstance(res_out, (str, Path)) and str(res_out).strip() else None,
        stage_out_dir,
    ):
        if cand is None:
            continue
        for sub in (cand / "artifacts", cand):
            if sub.is_dir() and not sub.is_symlink() and sub not in roots:
                roots.append(sub)
    return roots


def _read_json_any(path: Path) -> Any:
    try:
        if not path.is_file() or path.is_symlink():
            return None
        return json.loads(path.read_text(encoding="utf-8"))
    except Exception:
        return None


def _write_canonical_family_artifact(
    filename: str,
    payload: Mapping[str, Any],
    stage_out_dir: Path,
    target_dir: Path | None,
) -> None:
    serialized = json.dumps(payload, indent=2, sort_keys=True) + "\n"
    stage_out_dir.mkdir(parents=True, exist_ok=True)
    stage_dest = stage_out_dir / filename
    stage_dest.write_text(serialized, encoding="utf-8")
    if target_dir is not None:
        target_path = Path(target_dir)
        target_path.mkdir(parents=True, exist_ok=True)
        top_dest = target_path / filename
        if top_dest.resolve() != stage_dest.resolve():
            top_dest.write_text(serialized, encoding="utf-8")


def _extract_study_family_artifacts(
    study_kind: str,
    stage_out_dir: str | Path,
    res: Any = None,
    *,
    target_dir: str | Path | None = None,
) -> dict[str, Any]:
    """Extract canonical per-family JSON artifacts (`hysteresis.json`, `spectrum.json`,
    `field_solve.json`, `transport_sweep.json`) and return summary scalars for `observables.json`.
    """
    tok = _study_kind_token(study_kind)
    canonical_kind = _CANONICAL_STUDY_KIND_MAP.get(tok, tok)
    stage_path = Path(stage_out_dir)
    top_path = Path(target_dir) if target_dir is not None else None
    roots = _resolve_stage_artifact_roots(stage_path, res)
    summary_obs: dict[str, Any] = {}

    if canonical_kind in ("time_evolution", "relaxation"):
        return summary_obs

    # 1. Hysteresis -> hysteresis.json
    if canonical_kind == "hysteresis":
        points: list[Any] = []
        metrics: dict[str, Any] = {}
        existing_hyst: dict[str, Any] = {}
        for r in roots:
            if not points:
                raw_pts = _read_json_any(r / "hysteresis_points.json")
                if isinstance(raw_pts, list):
                    points = raw_pts
                elif isinstance(raw_pts, Mapping) and isinstance(raw_pts.get("points"), list):
                    points = list(raw_pts["points"])
            if not metrics:
                raw_met = _read_json_dict(r / "hysteresis_metrics.json")
                if raw_met is not None:
                    metrics = raw_met
            if not existing_hyst:
                raw_existing = _read_json_dict(r / "hysteresis.json")
                if raw_existing is not None:
                    existing_hyst = raw_existing

        if not points and isinstance(existing_hyst.get("points"), list):
            points = list(existing_hyst["points"])
        if not metrics and isinstance(existing_hyst.get("metrics"), Mapping):
            metrics = dict(existing_hyst["metrics"])

        hc_t = _finite_float(existing_hyst.get("hc_t", metrics.get("hc_t")))
        if hc_t is None:
            hc_mt = _finite_float(metrics.get("H_c", metrics.get("hc_mT")))
            if hc_mt is not None:
                hc_t = abs(hc_mt) * 1.0e-3
        heb_t = _finite_float(existing_hyst.get("heb_t", metrics.get("heb_t")))
        if heb_t is None:
            heb_mt = _finite_float(metrics.get("H_eb", metrics.get("heb_mT")))
            if heb_mt is not None:
                heb_t = heb_mt * 1.0e-3

        mr_plus = _finite_float(metrics.get("M_r_plus", existing_hyst.get("mr_plus")))
        mr_minus = _finite_float(metrics.get("M_r_minus", existing_hyst.get("mr_minus")))
        mr = _finite_float(existing_hyst.get("mr", metrics.get("mr")))
        if mr is None:
            if mr_plus is not None and mr_minus is not None:
                mr = 0.5 * (abs(mr_plus) + abs(mr_minus))
            elif mr_plus is not None:
                mr = abs(mr_plus)
            elif mr_minus is not None:
                mr = abs(mr_minus)

        ms_sat = _finite_float(existing_hyst.get("ms_sat", metrics.get("ms_sat")))
        if ms_sat is None and points:
            m_par_vals = [
                abs(_finite_float(pt.get("m_parallel")) or 0.0)
                for pt in points
                if isinstance(pt, Mapping) and _finite_float(pt.get("m_parallel")) is not None
            ]
            if m_par_vals:
                ms_sat = max(m_par_vals)

        loop_area_mt = _finite_float(metrics.get("loop_area"))
        loop_area_t = _finite_float(existing_hyst.get("loop_area_t"))
        if loop_area_t is None and loop_area_mt is not None:
            loop_area_t = abs(loop_area_mt) * 1.0e-3

        payload: dict[str, Any] = {
            "schema_version": "fullmagvalid.hysteresis.v1",
            "study_kind": "hysteresis",
            "point_count": len(points),
            "points": points,
            "metrics": metrics,
        }
        for k, v in (
            ("hc_t", hc_t),
            ("heb_t", heb_t),
            ("mr", mr),
            ("mr_plus", mr_plus),
            ("mr_minus", mr_minus),
            ("ms_sat", ms_sat),
            ("loop_area_t", loop_area_t),
        ):
            if v is not None:
                payload[k] = v
                summary_obs[k] = v
        summary_obs["hysteresis_point_count"] = len(points)
        _write_canonical_family_artifact("hysteresis.json", payload, stage_path, top_path)
        return summary_obs

    # 2. Spectral / orbit families -> spectrum.json
    if canonical_kind in (
        "eigenmodes",
        "frequency_response",
        "nonlinear_dispersion",
        "floquet_stability",
        "dispersive_nep",
    ):
        modes: list[dict[str, Any]] = []
        freqs_hz: list[float] = []
        extra_meta: dict[str, Any] = {}

        for r in roots:
            # Eigenmodes & DispersiveNep spectrum files
            for rel_spec in (
                "eigen/spectrum.v3.json",
                "eigen/spectrum.v2.json",
                "eigen/spectrum.json",
                "dispersive_nep/spectrum.json",
                "spectrum.json",
            ):
                sp_doc = _read_json_dict(r / rel_spec)
                if sp_doc is None or sp_doc.get("schema_version") == "fullmagvalid.spectrum.v1":
                    continue
                raw_modes = sp_doc.get("modes")
                if isinstance(raw_modes, list) and not modes:
                    for m_entry in raw_modes:
                        if not isinstance(m_entry, Mapping):
                            continue
                        f_hz = _finite_float(m_entry.get("frequency_hz"))
                        f_ghz = _finite_float(m_entry.get("frequency_ghz"))
                        if f_hz is None and f_ghz is not None:
                            f_hz = f_ghz * 1.0e9
                        if f_ghz is None and f_hz is not None:
                            f_ghz = f_hz * 1.0e-9
                        norm_m = dict(m_entry)
                        if f_hz is not None:
                            norm_m["frequency_hz"] = f_hz
                            norm_m["frequency_ghz"] = f_ghz
                            freqs_hz.append(f_hz)
                        modes.append(norm_m)
                k_samples = sp_doc.get("k_samples") or sp_doc.get("samples")
                if isinstance(k_samples, list) and not modes:
                    for ks in k_samples:
                        if isinstance(ks, Mapping) and isinstance(ks.get("modes"), list):
                            for m_entry in ks["modes"]:
                                if isinstance(m_entry, Mapping):
                                    f_hz = _finite_float(m_entry.get("frequency_hz"))
                                    if f_hz is not None:
                                        freqs_hz.append(f_hz)
                                        modes.append(
                                            {**dict(m_entry), "frequency_hz": f_hz, "frequency_ghz": f_hz * 1.0e-9}
                                        )

            # FrequencyResponse magnetic_response_sweep.v2.json / v1.json
            if canonical_kind == "frequency_response" and not modes:
                for rel_resp in (
                    "response/magnetic_response_sweep.v2.json",
                    "response/magnetic_response_sweep.v1.json",
                ):
                    swp = _read_json_dict(r / rel_resp)
                    if swp is not None and isinstance(swp.get("points"), list):
                        pts = [p for p in swp["points"] if isinstance(p, Mapping)]
                        extra_meta["response_points"] = pts

                        def _pt_freq_hz(pt_obj: Mapping[str, Any]) -> float | None:
                            f_direct = _finite_float(pt_obj.get("frequency_hz"))
                            if f_direct is not None:
                                return f_direct
                            for w_key in ("angular_frequency_rad_per_s", "angular_frequency_rad_s"):
                                w_val = _finite_float(pt_obj.get(w_key))
                                if w_val is not None:
                                    return abs(w_val) / (2.0 * math.pi)
                            return None

                        def _pt_power(pt_obj: Mapping[str, Any]) -> float | None:
                            for p_key in ("absorbed_power_density", "absorbed_power", "power_absorption"):
                                pv = _finite_float(pt_obj.get(p_key))
                                if pv is not None:
                                    return pv
                            return None

                        def _pt_amp(pt_obj: Mapping[str, Any]) -> float | None:
                            for a_key in ("max_response_amplitude", "max_amplitude", "amplitude"):
                                av = _finite_float(pt_obj.get(a_key))
                                if av is not None:
                                    return av
                            ra = pt_obj.get("response_amplitude")
                            ra_s = _finite_float(ra)
                            if ra_s is not None:
                                return ra_s
                            if isinstance(ra, (list, tuple)) and ra:
                                ra_vals = [abs(v) for x in ra for v in (_finite_float(x),) if v is not None]
                                if ra_vals:
                                    return max(ra_vals)
                            mc = pt_obj.get("m_complex")
                            if isinstance(mc, (list, tuple)) and mc:
                                mc_norms = [
                                    math.hypot(float(pair[0]), float(pair[1]))
                                    for pair in mc
                                    if isinstance(pair, (list, tuple))
                                    and len(pair) == 2
                                    and _finite_float(pair[0]) is not None
                                    and _finite_float(pair[1]) is not None
                                ]
                                if mc_norms:
                                    return max(mc_norms)
                            return None

                        scored_pts: list[tuple[float, float | None, float | None, Mapping[str, Any]]] = []
                        for pt in pts:
                            fh = _pt_freq_hz(pt)
                            if fh is not None:
                                freqs_hz.append(fh)
                                scored_pts.append((fh, _pt_power(pt), _pt_amp(pt), pt))

                        has_power = any(pw is not None for _, pw, _, _ in scored_pts)
                        best_entry: tuple[float, float | None, float | None, Mapping[str, Any]] | None = None
                        best_score = -math.inf
                        for entry in scored_pts:
                            _, pw, am, _ = entry
                            score = (
                                pw
                                if (has_power and pw is not None)
                                else (am if am is not None else 0.0)
                            )
                            if score > best_score:
                                best_score = score
                                best_entry = entry

                        if best_entry is not None:
                            pk_hz, pk_pw, pk_am, _ = best_entry
                            mode_doc: dict[str, Any] = {
                                "mode_index": 0,
                                "frequency_hz": pk_hz,
                                "frequency_ghz": pk_hz * 1.0e-9,
                                "peak_amplitude": pk_am if pk_am is not None else (pk_pw if pk_pw is not None else 0.0),
                            }
                            if pk_pw is not None:
                                mode_doc["peak_absorbed_power_density"] = pk_pw
                            modes.append(mode_doc)
                        break

            # NonlinearDispersion orbit manifest & driven FRC branch
            if canonical_kind == "nonlinear_dispersion" and not freqs_hz:
                for cand_manifest in (
                    r / "nonlinear_orbit.zarr" / "stages" / "stage_0000_orbit" / "manifest.json",
                    *sorted(r.glob("nonlinear_orbit.zarr/stages/*/manifest.json")),
                    r / "nonlinear_orbit.zarr" / "stages" / "stage_0000_orbit" / ".zattrs",
                    r / "results.zarr" / "stages" / "stage_0000_orbit" / "manifest.json",
                    *sorted(r.glob("results.zarr/stages/*/manifest.json")),
                ):
                    orb_man = _read_json_dict(cand_manifest)
                    prov_orb = orb_man.get("provenance") if isinstance(orb_man, Mapping) else None
                    if isinstance(prov_orb, Mapping):
                        omega = _finite_float(prov_orb.get("angular_frequency_rad_s"))
                        act = _finite_float(prov_orb.get("action_j_s"))
                        act_per_m = _finite_float(prov_orb.get("action_j_s_per_m"))
                        if omega is not None:
                            f_hz = abs(omega) / (2.0 * math.pi)
                            freqs_hz.append(f_hz)
                            modes.append(
                                {
                                    "mode_index": 0,
                                    "frequency_hz": f_hz,
                                    "frequency_ghz": f_hz * 1.0e-9,
                                    "angular_frequency_rad_s": omega,
                                    **({"action_j_s": act} if act is not None else {}),
                                    **({"action_j_s_per_m": act_per_m} if act_per_m is not None else {}),
                                }
                            )
                            extra_meta["angular_frequency_rad_s"] = omega
                            if act is not None:
                                extra_meta["action_j_s"] = act
                                summary_obs["orbit_action_j_s"] = act
                            if act_per_m is not None:
                                extra_meta["action_j_s_per_m"] = act_per_m
                                summary_obs["orbit_action_j_s_per_m"] = act_per_m
                            break

                if not freqs_hz:
                    frc_store = r / "nonlinear_frc.zarr"
                    frc_points_path = frc_store / "points.jsonl"
                    if frc_points_path.is_file() and not frc_points_path.is_symlink():
                        frc_attrs = _read_json_dict(frc_store / ".zattrs")
                        frc_rows: list[dict[str, Any]] = []
                        best_frc_hz: float | None = None
                        best_frc_rms = -math.inf
                        for raw_line in frc_points_path.read_text(encoding="utf-8").splitlines():
                            line = raw_line.strip()
                            if not line:
                                continue
                            try:
                                pt_row = json.loads(line)
                            except json.JSONDecodeError:
                                continue
                            if not isinstance(pt_row, dict):
                                continue
                            frc_rows.append(pt_row)
                            f_hz = _finite_float(pt_row.get("frequency_hz"))
                            if f_hz is None:
                                w_rad = _finite_float(pt_row.get("angular_frequency_rad_s"))
                                if w_rad is not None:
                                    f_hz = abs(w_rad) / (2.0 * math.pi)
                            if f_hz is not None:
                                freqs_hz.append(f_hz)
                                rms = _finite_float(pt_row.get("fundamental_rms"))
                                score = rms if rms is not None else 0.0
                                if score > best_frc_rms:
                                    best_frc_rms = score
                                    best_frc_hz = f_hz
                        if frc_attrs is not None:
                            extra_meta["frc_provenance"] = frc_attrs.get("provenance", frc_attrs)
                        extra_meta["frc_points"] = frc_rows
                        summary_obs["frc_point_count"] = len(frc_rows)
                        if best_frc_hz is not None:
                            modes.append(
                                {
                                    "mode_index": 0,
                                    "frequency_hz": best_frc_hz,
                                    "frequency_ghz": best_frc_hz * 1.0e-9,
                                    **(
                                        {"fundamental_rms": best_frc_rms}
                                        if math.isfinite(best_frc_rms)
                                        else {}
                                    ),
                                }
                            )

            # FloquetStability manifest.json + spectra.jsonl
            if canonical_kind == "floquet_stability" and "floquet_samples" not in extra_meta:
                for sub_dir in (r, r / "floquet_stability"):
                    fl_man = _read_json_dict(sub_dir / "manifest.json")
                    jsonl_path = sub_dir / "spectra.jsonl"
                    if jsonl_path.is_file() and not jsonl_path.is_symlink():
                        fl_rows: list[dict[str, Any]] = []
                        max_mod = 0.0
                        max_growth: float | None = None
                        for raw_line in jsonl_path.read_text(encoding="utf-8").splitlines():
                            line = raw_line.strip()
                            if not line:
                                continue
                            try:
                                parsed_row = json.loads(line)
                            except json.JSONDecodeError:
                                continue
                            if isinstance(parsed_row, dict):
                                fl_rows.append(parsed_row)
                                analysis = (
                                    parsed_row.get("analysis")
                                    if isinstance(parsed_row.get("analysis"), Mapping)
                                    else None
                                )
                                mod_v = _finite_float(parsed_row.get("max_multiplier_modulus"))
                                if mod_v is None and isinstance(analysis, Mapping):
                                    mults = analysis.get("multipliers")
                                    if isinstance(mults, list) and mults:
                                        mod_cands = [
                                            math.hypot(re_v, im_v)
                                            for pair in mults
                                            if isinstance(pair, (list, tuple)) and len(pair) == 2
                                            for re_v in (_finite_float(pair[0]),)
                                            for im_v in (_finite_float(pair[1]),)
                                            if re_v is not None and im_v is not None
                                        ]
                                        if mod_cands:
                                            mod_v = max(mod_cands)
                                if mod_v is not None and mod_v > max_mod:
                                    max_mod = mod_v

                                growth_v = _finite_float(parsed_row.get("max_growth_per_s"))
                                if growth_v is None and isinstance(analysis, Mapping):
                                    growth_v = _finite_float(analysis.get("max_growth_per_s"))
                                if growth_v is not None and (max_growth is None or growth_v > max_growth):
                                    max_growth = growth_v

                                fh = _finite_float(parsed_row.get("frequency_hz"))
                                if fh is None:
                                    pump_w = _finite_float(parsed_row.get("pump_angular_frequency_rad_s"))
                                    if pump_w is not None:
                                        fh = abs(pump_w) / (2.0 * math.pi)
                                if fh is not None:
                                    freqs_hz.append(fh)
                                    modes.append(
                                        {
                                            "mode_index": len(modes),
                                            "frequency_hz": fh,
                                            "frequency_ghz": fh * 1.0e-9,
                                            **(
                                                {"max_multiplier_modulus": mod_v}
                                                if mod_v is not None
                                                else {}
                                            ),
                                            **(
                                                {"max_growth_per_s": growth_v}
                                                if growth_v is not None
                                                else {}
                                            ),
                                        }
                                    )
                        extra_meta["floquet_manifest"] = fl_man
                        extra_meta["floquet_samples"] = fl_rows
                        if fl_rows:
                            extra_meta["floquet_max_multiplier_modulus"] = max_mod
                            summary_obs["floquet_max_multiplier_modulus"] = max_mod
                            if max_growth is not None:
                                extra_meta["floquet_max_growth_per_s"] = max_growth
                                summary_obs["floquet_max_growth_per_s"] = max_growth
                        break

        freqs_ghz = [f * 1.0e-9 for f in freqs_hz]
        spec_payload: dict[str, Any] = {
            "schema_version": "fullmagvalid.spectrum.v1",
            "study_kind": canonical_kind,
            "mode_count": len(modes),
            "modes": modes,
            "frequencies_hz": freqs_hz,
            "frequencies_ghz": freqs_ghz,
            **extra_meta,
        }
        summary_obs["spectrum_mode_count"] = len(modes)
        if modes and _finite_float(modes[0].get("frequency_hz")) is not None:
            f0_hz = float(modes[0]["frequency_hz"])
            summary_obs["fundamental_frequency_hz"] = f0_hz
            summary_obs["fundamental_frequency_ghz"] = f0_hz * 1.0e-9
        elif freqs_hz:
            summary_obs["fundamental_frequency_hz"] = freqs_hz[0]
            summary_obs["fundamental_frequency_ghz"] = freqs_hz[0] * 1.0e-9
        _write_canonical_family_artifact("spectrum.json", spec_payload, stage_path, top_path)
        return summary_obs

    # 3. FieldOnly & AntennaFieldSolve -> field_solve.json
    if canonical_kind in ("field_only", "antenna_field_solve"):
        manifests: list[dict[str, Any]] = []
        artifact_layout: dict[str, Any] | None = None
        for r in roots:
            meta_doc = _read_json_dict(r / "metadata.json")
            if isinstance(meta_doc, Mapping) and isinstance(meta_doc.get("artifact_layout"), Mapping) and artifact_layout is None:
                artifact_layout = dict(meta_doc["artifact_layout"])
            ant_root = r / "antenna" / "field_solutions"
            if ant_root.is_dir() and not ant_root.is_symlink():
                for mf_path in sorted(ant_root.glob("*/manifest.v*.json")):
                    if mf_path.is_file() and not mf_path.is_symlink():
                        mf_doc = _read_json_dict(mf_path)
                        if mf_doc is not None:
                            manifests.append(mf_doc)
            existing_fs = _read_json_dict(r / "field_solve.json")
            if existing_fs is not None and existing_fs.get("schema_version") != "fullmagvalid.field_solve.v1":
                manifests.append(existing_fs)

        max_h_vals = [
            v
            for m in manifests
            for v in (_finite_float(m.get("max_h_a_per_m")), _finite_float(m.get("max_field_a_per_m")))
            if v is not None
        ]
        fs_payload: dict[str, Any] = {
            "schema_version": "fullmagvalid.field_solve.v1",
            "study_kind": canonical_kind,
            "solution_count": len(manifests),
            "solutions": manifests,
            **({"artifact_layout": artifact_layout} if artifact_layout is not None else {}),
        }
        if max_h_vals:
            fs_payload["max_h_a_per_m"] = max(max_h_vals)
            summary_obs["max_h_a_per_m"] = max(max_h_vals)
        summary_obs["field_solution_count"] = len(manifests)
        _write_canonical_family_artifact("field_solve.json", fs_payload, stage_path, top_path)
        return summary_obs

    # 4. IvSweep, BiasCurrentSweep, RfFrequencySweep -> transport_sweep.json
    if canonical_kind in ("iv_sweep", "bias_current_sweep", "rf_frequency_sweep"):
        sweep_manifest: dict[str, Any] | None = None
        points_list: list[dict[str, Any]] = []
        pts_candidates = (
            "iv_sweep_points.json",
            "bias_current_sweep_points.json",
            "spin_diode_sweep_points.json",
            "rf_frequency_sweep_points.json",
        )
        for r in roots:
            if sweep_manifest is None:
                sweep_manifest = _read_json_dict(r / "mtj_sweep_manifest.v1.json")
            if not points_list:
                if isinstance(sweep_manifest, Mapping) and isinstance(sweep_manifest.get("points_json"), str):
                    raw_p = _read_json_any(r / sweep_manifest["points_json"])
                    if isinstance(raw_p, list):
                        points_list = [p for p in raw_p if isinstance(p, Mapping)]
                if not points_list:
                    for cand_name in pts_candidates:
                        raw_p = _read_json_any(r / cand_name)
                        if isinstance(raw_p, list):
                            points_list = [p for p in raw_p if isinstance(p, Mapping)]
                            break

        resistances = [
            v for p in points_list for v in (_finite_float(p.get("mtj_resistance_ohm")),) if v is not None
        ]
        tmrs = [v for p in points_list for v in (_finite_float(p.get("mtj_tmr")),) if v is not None]
        breakdowns = [
            v for p in points_list for v in (_finite_float(p.get("mtj_breakdown_ratio")),) if v is not None
        ]
        if isinstance(sweep_manifest, Mapping):
            mb = _finite_float(sweep_manifest.get("max_breakdown_ratio"))
            if mb is not None:
                breakdowns.append(mb)

        ts_payload: dict[str, Any] = {
            "schema_version": "fullmagvalid.transport_sweep.v1",
            "study_kind": canonical_kind,
            "point_count": len(points_list),
            "points": points_list,
            **({"manifest": sweep_manifest} if sweep_manifest is not None else {}),
        }
        summary_obs["sweep_point_count"] = len(points_list)
        if resistances:
            ts_payload["r_min_ohm"] = min(resistances)
            ts_payload["r_max_ohm"] = max(resistances)
            summary_obs["r_min_ohm"] = min(resistances)
            summary_obs["r_max_ohm"] = max(resistances)
        if tmrs:
            ts_payload["tmr_max"] = max(tmrs)
            summary_obs["tmr_max"] = max(tmrs)
        if breakdowns:
            ts_payload["max_breakdown_ratio"] = max(breakdowns)
            summary_obs["max_breakdown_ratio"] = max(breakdowns)
        if canonical_kind == "bias_current_sweep":
            prf = [v for p in points_list for v in (_finite_float(p.get("p_rf_w")),) if v is not None]
            fpk = [v for p in points_list for v in (_finite_float(p.get("f_peak_hz")),) if v is not None and v > 0.0]
            if prf:
                ts_payload["max_p_rf_w"] = max(prf)
                summary_obs["max_p_rf_w"] = max(prf)
            if fpk:
                ts_payload["peak_frequency_hz"] = fpk[0]
                summary_obs["peak_frequency_hz"] = fpk[0]
        if canonical_kind == "rf_frequency_sweep":
            vrect = [
                (abs(v), v, _finite_float(p.get("frequency_hz")))
                for p in points_list
                for v in (_finite_float(p.get("spin_diode_rectified_voltage_v")),)
                if v is not None
            ]
            if vrect:
                best = max(vrect, key=lambda t: t[0])
                ts_payload["peak_rectified_voltage_v"] = best[1]
                summary_obs["peak_rectified_voltage_v"] = best[1]
                if best[2] is not None:
                    ts_payload["resonance_frequency_hz"] = best[2]
                    summary_obs["resonance_frequency_hz"] = best[2]

        _write_canonical_family_artifact("transport_sweep.json", ts_payload, stage_path, top_path)
        return summary_obs

    return summary_obs


def _resolve_fullmag_bin() -> str | None:
    """Resolve the native 4-lane fullmag-bin CLI (FDM/FEM CPU/GPU) when available."""
    if "FULLMAG_BIN" in os.environ:
        raw = os.environ["FULLMAG_BIN"].strip()
        if not raw:
            return None
        direct = Path(raw)
        if direct.is_file() and os.access(direct, os.X_OK):
            return str(direct.resolve())
        found = shutil.which(raw)
        if found:
            return found
        raise RuntimeError(f"FULLMAG_BIN={raw!r} does not point to an executable binary.")
    found = shutil.which("fullmag-bin")
    if found:
        return found
    packaged = Path("/opt/fullmag/package/bin/fullmag-bin")
    if packaged.is_file() and os.access(packaged, os.X_OK):
        return str(packaged)
    return None


def _load_steps_from_scalars_csv(
    scalars_path: Path, *, probe_origin_s: float | None = None,
) -> list[SimpleNamespace]:
    """Read fullmag-bin artifacts/scalars.csv rows into Simulation.run-compatible step objects."""
    if not scalars_path.is_file():
        return []
    steps: list[SimpleNamespace] = []
    with scalars_path.open("r", encoding="utf-8", newline="") as handle:
        for row in csv.DictReader(handle):
            if not row:
                continue
            attrs: dict[str, Any] = {}
            for key, raw_val in row.items():
                if not key or raw_val is None:
                    continue
                col = key.strip()
                text = raw_val.strip()
                if not col or not text:
                    continue
                try:
                    num = float(text)
                except ValueError:
                    continue
                if not math.isfinite(num):
                    continue
                if col == "step":
                    attrs["step"] = int(round(num))
                else:
                    attrs[col] = num
                    alias = _SCALARS_CSV_ALIASES.get(col)
                    if alias:
                        attrs[alias] = num
            if probe_origin_s is not None:
                # The native writer prints time with 15 places after the decimal.
                # Match that exact projection before restoring the bound stage clock.
                printed_time = float(f"{probe_origin_s:.15e}")
                if row.get("step") != "0" or attrs.get("time") not in (probe_origin_s, printed_time):
                    raise RuntimeError("Static field probe CSV has an invalid initial step or time")
                attrs["time"] = probe_origin_s
            if "time" in attrs or "step" in attrs:
                steps.append(SimpleNamespace(**attrs))
    return steps


def _merge_solver_steps_csv(steps: list[SimpleNamespace], solver_steps_path: Path) -> None:
    """Enrich scalars.csv steps with `poisson_iterations` and `poisson_final_residual` from solver_steps.csv."""
    if not steps or not solver_steps_path.is_file() or solver_steps_path.is_symlink():
        return
    by_step: dict[int, tuple[int | None, float | None]] = {}
    by_time: list[tuple[float, int | None, float | None]] = []
    try:
        with solver_steps_path.open("r", encoding="utf-8", newline="") as handle:
            for row in csv.DictReader(handle):
                if not row:
                    continue
                step_num = _finite_float((row.get("step") or "").strip())
                step_idx = int(round(step_num)) if step_num is not None else None
                acc_raw = str(row.get("accepted") or "").strip().lower()
                # write_solver_diagnostics_artifacts emits accepted=false on initial step=0
                # (step.step > 0) and on duplicate terminal step<=previous observations.
                if acc_raw == "false" and (step_idx != 0 or 0 in by_step):
                    continue
                raw_it = (row.get("demag_iterations") or row.get("poisson_iterations") or "").strip()
                raw_res = (row.get("demag_residual") or row.get("poisson_final_residual") or "").strip()
                it_val = _finite_float(raw_it) if raw_it else None
                res_val = _finite_float(raw_res) if raw_res else None
                if it_val is None and res_val is None:
                    continue
                it_int = int(round(it_val)) if it_val is not None else None
                t_num = _finite_float((row.get("t_s") or row.get("time") or "").strip())
                if step_idx is not None:
                    by_step[step_idx] = (it_int, res_val)
                if t_num is not None:
                    by_time.append((t_num, it_int, res_val))
    except (OSError, csv.Error):
        return

    if not by_step and not by_time:
        return

    for idx_s, st in enumerate(steps):
        matched: tuple[int | None, float | None] | None = None
        st_idx = getattr(st, "step", None)
        if isinstance(st_idx, int) and st_idx in by_step:
            matched = by_step[st_idx]
        else:
            st_t = _extract_attr_float(st, "time", "t")
            if st_t is not None:
                for cand_t, c_it, c_res in by_time:
                    if math.isclose(st_t, cand_t, rel_tol=1.0e-13, abs_tol=1.0e-21):
                        matched = (c_it, c_res)
                        break
        if matched is not None:
            it_m, res_m = matched
            if it_m is not None and getattr(st, "poisson_iterations", None) is None:
                setattr(st, "poisson_iterations", it_m)
            if res_m is not None and getattr(st, "poisson_final_residual", None) is None:
                setattr(st, "poisson_final_residual", res_m)
        elif st_idx == 0 or (idx_s == 0 and st_idx is None and (_extract_attr_float(st, "time", "t") or 0.0) == 0.0):
            # When solver_steps.csv starts at step=1 while scalars.csv includes initial step=0,
            # match PyO3 StepStats defaults (poisson_iterations=0, poisson_final_residual=0.0).
            if getattr(st, "poisson_iterations", None) is None:
                setattr(st, "poisson_iterations", 0)
            if getattr(st, "poisson_final_residual", None) is None:
                setattr(st, "poisson_final_residual", 0.0)


def _load_final_magnetization_from_json(m_final_path: Path) -> list[tuple[float, float, float]] | None:
    """Read fullmag-bin artifacts/m_final.json vector values for stage chaining and summaries."""
    parsed = _read_json_dict(m_final_path)
    if not isinstance(parsed, dict):
        return None
    raw_values = parsed.get("values")
    if not isinstance(raw_values, list) or not raw_values:
        return None
    vectors: list[tuple[float, float, float]] = []
    for entry in raw_values:
        vec = _finite_vector(entry)
        if vec is None:
            return None
        vectors.append(vec)
    return vectors


def _parse_fullmag_bin_json_stdout(stdout: str) -> dict[str, Any] | None:
    """Extract the trailing JSON summary emitted by `fullmag-bin --headless --json`."""
    text = stdout.strip()
    if not text:
        return None
    try:
        parsed = json.loads(text)
        if isinstance(parsed, dict):
            return parsed
    except json.JSONDecodeError:
        pass
    decoder = json.JSONDecoder()
    idx = text.rfind("{")
    while idx >= 0:
        try:
            parsed, end = decoder.raw_decode(text, idx)
            if isinstance(parsed, dict) and not text[end:].strip():
                return parsed
        except json.JSONDecodeError:
            pass
        idx = text.rfind("{", 0, idx)
    return None


class _ProblemPickler(pickle.Pickler):
    """Leave out the authoring callbacks of regions; the solver process only reads the problem."""

    def reducer_override(self, obj: Any) -> Any:
        if not hasattr(type(obj), "_simpleantenna_factory"):
            return NotImplemented
        reduced = list(obj.__reduce_ex__(pickle.HIGHEST_PROTOCOL))
        attributes, slots = reduced[2]
        reduced[2] = (attributes, {
            name: None if name.startswith("_") and callable(value) else value for name, value in slots.items()
        })
        return tuple(reduced)


def _run_stage_via_fullmag_bin(
    *,
    fullmag_bin: str,
    problem: Any,
    stage_out_dir: Path,
    until_s: float | None,
    stage_id: str,
) -> SimpleNamespace:
    """Execute one captured Problem stage via native 4-lane fullmag-bin (FDM/FEM CPU/GPU)."""
    stage_out_dir.parent.mkdir(parents=True, exist_ok=True)
    target_out = stage_out_dir.resolve()
    with tempfile.TemporaryDirectory(prefix="fmv_fullmag_bin_") as tmp_dir:
        tmp_path = Path(tmp_dir)
        problem_pkl = tmp_path / "problem.pkl"
        with problem_pkl.open("wb") as fh:
            _ProblemPickler(fh, protocol=pickle.HIGHEST_PROTOCOL).dump(problem)
        runner_lines = [
            "import pickle",
            "from pathlib import Path",
            f"with Path({str(problem_pkl)!r}).open('rb') as _fh:",
            "    problem = pickle.load(_fh)",
        ]
        probe_origin_s = None
        if _static_probe_request(problem) is not None:
            probe_origin_s = problem.runtime_metadata.get("stage_start_time_s", 0.0)
            runner_lines.append("DEFAULT_UNTIL = 0.0")
        elif until_s is not None and math.isfinite(until_s) and until_s > 0.0:
            runner_lines.append(f"DEFAULT_UNTIL = {float(until_s)!r}")
        runner_py = tmp_path / "run_stage.py"
        runner_py.write_text("\n".join(runner_lines) + "\n", encoding="utf-8")

        env = dict(os.environ)
        env.setdefault("FULLMAG_PYTHON", sys.executable)
        env["FULLMAG_API_PORT"] = "0"
        env["FULLMAG_DISABLE_PREVIEW_3D"] = "1"
        env["FULLMAG_DISABLE_PREVIEW_2D"] = "1"
        env["FULLMAG_DISABLE_LIVE_MAGNETIZATION"] = "1"
        env["FULLMAG_ARTIFACT_FIELD_STORAGE"] = "zarr"
        env["PYTHONUNBUFFERED"] = "1"

        cmd = [
            fullmag_bin,
            str(runner_py),
            "--headless",
            "--json",
            "--output-dir",
            str(target_out),
        ]
        proc = subprocess.run(cmd, env=env, capture_output=True, text=True, check=False)
        if proc.returncode != 0:
            stderr_tail = (proc.stderr or "").strip()[-2000:]
            stdout_tail = (proc.stdout or "").strip()[-1000:]
            detail = stderr_tail or stdout_tail or "no output"
            raise RuntimeError(
                f"fullmag-bin failed for stage '{stage_id}' (exit_code={proc.returncode}): {detail}"
            )

    summary = _parse_fullmag_bin_json_stdout(proc.stdout or "")
    workspace_dir = target_out
    if isinstance(summary, dict) and isinstance(summary.get("workspace_dir"), str) and summary["workspace_dir"].strip():
        workspace_dir = Path(summary["workspace_dir"]).resolve()
    artifact_dir = workspace_dir / "artifacts" if (workspace_dir / "artifacts").is_dir() else workspace_dir
    if isinstance(summary, dict) and isinstance(summary.get("artifact_dir"), str) and summary["artifact_dir"].strip():
        artifact_dir = Path(summary["artifact_dir"]).resolve()
    status_str = (
        str(summary.get("status") or "completed").strip().lower()
        if isinstance(summary, dict)
        else "completed"
    )
    steps = _load_steps_from_scalars_csv(artifact_dir / "scalars.csv", probe_origin_s=probe_origin_s)
    _merge_solver_steps_csv(steps, artifact_dir / "solver_steps.csv")
    final_m = _load_final_magnetization_from_json(artifact_dir / "m_final.json")
    return SimpleNamespace(
        status=status_str,
        output_dir=str(workspace_dir),
        steps=steps,
        final_magnetization=final_m,
        notes=(),
    )


def execute_captured_study(
    *,
    fm_module: Any,
    captured_stages: list[Any],
    workspace_problem: Any,
    script_globals: dict[str, Any],
    out_dir: str | Path,
    spec: dict[str, Any] | None = None,
    script_path: str | Path | None = None,
    fem_mesh_ir_extractor: Callable[[str], Any] | None = None,
) -> Path:
    """Execute a pure declarative `study = fm.study(...)` script and persist canonical results.

    This allows user-facing Fullmag scripts to stay 100% pure canonical DSL
    (`import fullmag as fm`, `study = fm.study(...)`, `study.stages.add_run(...)`)
    without any testlab/harness boilerplate inside the script itself.
    """
    target_dir = Path(out_dir)
    target_dir.mkdir(parents=True, exist_ok=True)
    raw_scratch_env = os.environ.get("TESTLAB_SCRATCH_DIR", "").strip()
    owned_scratch_dir: Path | None = None
    if raw_scratch_env:
        scratch_root = Path(raw_scratch_env)
        scratch_root.mkdir(parents=True, exist_ok=True)
    else:
        owned_scratch_dir = Path(tempfile.mkdtemp(prefix="fullmagvalid_scratch_"))
        scratch_root = owned_scratch_dir

    try:
        return _execute_captured_study_with_scratch(
            fm_module=fm_module,
            captured_stages=captured_stages,
            workspace_problem=workspace_problem,
            script_globals=script_globals,
            target_dir=target_dir,
            scratch_root=scratch_root,
            spec=spec,
            script_path=script_path,
            fem_mesh_ir_extractor=fem_mesh_ir_extractor,
        )
    finally:
        if owned_scratch_dir is not None:
            shutil.rmtree(owned_scratch_dir, ignore_errors=True)


def _execute_captured_study_with_scratch(
    *,
    fm_module: Any,
    captured_stages: list[Any],
    workspace_problem: Any,
    script_globals: dict[str, Any],
    target_dir: Path,
    scratch_root: Path,
    spec: dict[str, Any] | None = None,
    script_path: str | Path | None = None,
    fem_mesh_ir_extractor: Callable[[str], Any] | None = None,
) -> Path:
    explicit_req = dict(spec) if spec is not None else _load_explicit_solver_requirements()
    eff_spec = dict(spec) if spec is not None else load_solver_spec()

    energy_cons_spec = _resolve_energy_conservation_spec(explicit_req)
    require_ratio = os.environ.get("FULLMAGVALID_ENERGY_RATIO") == "1" and energy_cons_spec is None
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
        if _static_probe_request(problem) is not None:
            if type(until_s) not in (float, int) or until_s != 0.0:
                raise RuntimeError(f"Static field probe '{stage_id}' requires an explicit zero horizon")
            if runnable_stages and has_explicit_m_reset:
                # A captured model can replace the prior state only after a whole-object reset of every magnet.
                reset_ids = {a.object_id for a in mag_assigns if a.region_id is None}
                if not problem.magnets or not all(
                    (getattr(m, "object_id", None) or m.name) in reset_ids for m in problem.magnets
                ):
                    raise RuntimeError(f"Stage '{stage_id}' cannot apply a partial probe magnetization reset")
        if require_ratio and has_explicit_m_reset:
            magnets = getattr(problem, "magnets", ()) or ()
            magnet = magnets[0] if len(magnets) == 1 else None
            object_id = getattr(magnet, "object_id", None) or getattr(magnet, "name", None)
            has_explicit_m_reset = bool(
                object_id and len(mag_assigns) == 1 and getattr(mag_assigns[0], "object_id", None) == object_id
                and getattr(mag_assigns[0], "region_id", None) is None
                and getattr(mag_assigns[0], "initializer", None) == getattr(magnet, "m0", None)
            )
        runnable_stages.append(
            (
                str(stage_id),
                problem,
                float(until_s) if until_s is not None else None,
                has_explicit_m_reset,
            )
        )

    if not runnable_stages and workspace_problem is not None:
        fallback_until = script_globals.get("DEFAULT_UNTIL")
        if _static_probe_request(workspace_problem) is None:
            fallback_until = _positive_finite_float(fallback_until)
        runnable_stages.append(("stage_1", workspace_problem, fallback_until, False))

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
    family_observables: dict[str, Any] = {}
    x_t: list[float] = []
    e_total_vals: list[float | None] = []
    e_ani_vals: list[float | None] = []
    e_ex_vals: list[float | None] = []
    e_demag_vals: list[float | None] = []
    e_ext_vals: list[float | None] = []
    e_dmi_vals: list[float | None] = []
    e_rotated_dmi_vals: list[float | None] = []
    mx_vals: list[float | None] = []
    my_vals: list[float | None] = []
    mz_vals: list[float | None] = []
    m_norm_vals: list[float | None] = []
    max_dm_dt_vals: list[float | None] = []
    max_torque_t_vals: list[float | None] = []
    max_torque_apm_vals: list[float | None] = []
    max_h_eff_vals: list[float | None] = []
    max_h_demag_vals: list[float | None] = []
    poisson_iters_vals: list[float | None] = []
    poisson_res_vals: list[float | None] = []
    t_offset_s = 0.0
    prev_final_m: Any = None
    last_native_prov: dict[str, Any] = {}
    allocated_gpu = os.environ.get("TESTLAB_ALLOCATED_GPU_UUID", "").strip()
    physical_gpu_required = bool(allocated_gpu) and not allocated_gpu.startswith(("node:", "-"))

    for idx, (stage_id, raw_problem, raw_until_s, has_explicit_m_reset) in enumerate(runnable_stages, start=1):
        problem = _narrow_auto_runtime_if_explicit(raw_problem, req_device, req_disc)
        probe_request = _static_probe_request(problem)
        if probe_request is not None:
            from dataclasses import replace

            metadata = problem.runtime_metadata
            if metadata.get("stage_start_time_s", t_offset_s) != t_offset_s:
                raise RuntimeError(f"Static field probe '{stage_id}' has a conflicting start time")
            if t_offset_s and "stage_start_time_s" not in metadata:
                problem = replace(problem, runtime_metadata={**metadata, "stage_start_time_s": t_offset_s})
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
        authored_fdm_strategy = ""
        if authored_disc == "fdm":
            disc_hints = getattr(problem, "discretization", None)
            fdm_hint = getattr(disc_hints, "fdm", None) if disc_hints is not None else None
            fdm_demag_hint = getattr(fdm_hint, "demag", None) if fdm_hint is not None else None
            authored_fdm_strategy = _enum_lower(getattr(fdm_demag_hint, "strategy", None))
            if authored_fdm_strategy == "multilayer_convolution":
                authored_disc = "fdm_multilayer"
        authored_prec = _enum_lower(getattr(authored_rt, "execution_precision", None))
        authored_mode = _enum_lower(getattr(authored_rt, "execution_mode", None)) or None
        req_mode_for_stage = _enum_lower(explicit_req.get("execution_mode")) or authored_mode

        stage_zero_idx = idx - 1
        stage_out_dir = scratch_root / f"stage_{stage_zero_idx:04d}"
        stage_canonical_kind = _extract_canonical_study_kind(problem)
        until_s = _resolve_stage_until_seconds(problem, raw_until_s)
        fullmag_bin = _resolve_fullmag_bin()
        problem_cls = getattr(fm_module, "Problem", None)
        use_fullmag_bin = (
            fullmag_bin is not None
            and isinstance(problem_cls, type)
            and isinstance(problem, problem_cls)
        )
        if use_fullmag_bin:
            if stage_out_dir.exists():
                stage_out_dir = scratch_root / f"stage_{stage_zero_idx:04d}_{stage_id}"
            res = _run_stage_via_fullmag_bin(
                fullmag_bin=fullmag_bin,
                problem=problem,
                stage_out_dir=stage_out_dir,
                until_s=until_s,
                stage_id=stage_id,
            )
        else:
            run_kwargs: dict[str, Any] = {"output_dir": str(stage_out_dir), "until": until_s}

            sim_cls = getattr(fm_module, "Simulation", None)
            if sim_cls is None:
                raise RuntimeError("fullmag module does not expose Simulation(problem).run(...)")
            res = sim_cls(problem).run(**run_kwargs)

        status_str = _enum_lower(getattr(res, "status", None))
        steps = list(getattr(res, "steps", ()) or ())
        if status_str != "completed" or (stage_canonical_kind == "time_evolution" and not steps):
            notes = "; ".join(str(n) for n in getattr(res, "notes", ()) or ())
            raise RuntimeError(
                f"Fullmag native solver runtime unavailable for stage '{stage_id}' "
                f"(status={status_str!r}, steps={len(steps)}, notes={notes!r}). "
                "Silent fallback or synthetic results are strictly forbidden."
            )

        native_prov = _read_native_stage_provenance(
            res,
            stage_out_dir,
            energy_steps=steps if (require_ratio or energy_cons_spec is not None) else None,
            requested_mode=req_mode_for_stage,
            problem=problem,
            spec=explicit_req,
            probe_request=probe_request,
            probe_origin_s=t_offset_s,
        )
        if native_prov.get("initial_sample") is not None:
            steps.insert(0, SimpleNamespace(**native_prov["initial_sample"]))
        if native_prov["fallback_occurred"]:
            raise RuntimeError(
                f"Silent fallback reported by native solver in stage '{stage_id}': "
                f"{native_prov.get('fallback_reason') or 'fallback_occurred=True'}."
            )

        resolved_disc = native_prov["backend"]
        resolved_dev = native_prov["device"]
        resolved_prec = native_prov["precision"]

        # A contradiction is fatal; missing evidence preserves outputs but cannot attest execution.
        expected_prec = req_precision or (authored_prec if authored_prec in ("single", "double") else "")
        if expected_prec and resolved_prec is not None and resolved_prec != expected_prec:
            raise RuntimeError(
                f"Precision fallback/mismatch detected in stage '{stage_id}': "
                f"requested={expected_prec!r}, resolved={resolved_prec!r}."
            )

        expected_dev = req_device or (authored_dev or "")
        if expected_dev and resolved_dev is not None and resolved_dev != expected_dev:
            raise RuntimeError(
                f"Device fallback/mismatch detected in stage '{stage_id}': "
                f"requested={expected_dev!r}, resolved={resolved_dev!r}."
            )

        expected_disc = req_disc or (authored_disc or "")
        disc_compatible = (
            resolved_disc == expected_disc
            or (
                not req_disc
                and expected_disc == "fdm"
                and authored_fdm_strategy != "single_grid"
                and resolved_disc == "fdm_multilayer"
            )
        )
        if expected_disc and resolved_disc is not None and not disc_compatible:
            raise RuntimeError(
                f"Backend discretization mismatch detected in stage '{stage_id}': "
                f"requested={expected_disc!r}, resolved={resolved_disc!r}."
            )

        if physical_gpu_required and resolved_dev == "gpu" and native_prov["gpu_uuid"] is not None:
            if native_prov["gpu_uuid"].casefold() != allocated_gpu.casefold():
                raise RuntimeError(
                    f"Runtime GPU UUID mismatch in stage '{stage_id}': "
                    f"allocated={allocated_gpu!r}, confirmed={native_prov['gpu_uuid']!r}."
                )

        effective_stage_out = Path(getattr(res, "output_dir", None) or stage_out_dir)
        if resolved_disc == "fem" or (resolved_disc is None and expected_disc == "fem"):
            _export_and_verify_stage_fem_mesh_ir(
                stage_id=stage_id,
                problem=problem,
                fm_module=fm_module,
                stage_out_dir=stage_out_dir,
                effective_stage_out=effective_stage_out,
                native_prov=native_prov,
                fem_mesh_ir_extractor=fem_mesh_ir_extractor,
            )
        resolved_stage_kind = _extract_canonical_study_kind(problem, native_prov)
        if resolved_stage_kind in _NON_TIME_STUDY_KINDS and resolved_stage_kind != "relaxation":
            extracted_obs = _extract_study_family_artifacts(
                resolved_stage_kind,
                effective_stage_out,
                res,
                target_dir=target_dir,
            )
            family_observables.update(extracted_obs)

        field_averages = (
            _static_probe_averages(
                stage_id, problem, probe_request, t_offset_s, steps, native_prov, stage_results, fidelity_checks,
            )
            if probe_request is not None else {}
        )
        stage_results.append(
            {
                "field_averages": field_averages,
                "stage_id": stage_id,
                "problem": problem,
                "result": res,
                "steps": steps,
                "provenance": native_prov,
                "requested_mode": req_mode_for_stage,
                "expected_disc": expected_disc,
                "expected_dev": expected_dev,
                "explicit_m_reset": has_explicit_m_reset,
                "output_dir": effective_stage_out,
                "stage_out_dir": stage_out_dir,
            }
        )
        prev_final_m = getattr(res, "final_magnetization", None)
        last_native_prov = native_prov

        for step_index, st in enumerate(steps):
            # The right limit at the reset is kept separately in stage_boundaries.
            if require_ratio and idx == 2 and step_index == 0:
                continue
            t_local = _extract_attr_float(st, "time", "t")
            if t_local is None:
                continue
            t_val = t_local if probe_request is not None else t_offset_s + t_local
            if x_t and t_val <= x_t[-1]:
                continue
            x_t.append(t_val)
            et = _extract_attr_float(st, "e_total", "E_total")
            ea = _extract_attr_float(st, "e_ani", "E_ani", "e_anis")
            ex = _extract_attr_float(st, "e_ex", "E_ex", "e_exch")
            ed = _extract_attr_float(st, "e_demag", "E_demag")
            ez = _extract_attr_float(st, "e_ext", "E_ext", "e_zeeman", "E_zeeman")
            edmi = _extract_attr_float(st, "e_dmi", "E_dmi")
            erot_dmi = _extract_attr_float(st, "e_rotated_dmi", "E_rotated_dmi")
            mx = _extract_attr_float(st, "mx")
            my = _extract_attr_float(st, "my")
            mz = _extract_attr_float(st, "mz")
            dmdt = _extract_attr_float(st, "max_dm_dt")
            torq_t = _extract_attr_float(st, "max_torque_T", "max_torque_t")
            torq_apm = _extract_attr_float(st, "max_torque_Apm", "max_torque_apm")
            heff_max = _extract_attr_float(st, "max_h_eff")
            hdem_max = _extract_attr_float(st, "max_h_demag")
            p_iters = _extract_attr_float(st, "poisson_iterations")
            p_res = _extract_attr_float(st, "poisson_final_residual")
            e_total_vals.append(et)
            e_ani_vals.append(ea)
            e_ex_vals.append(ex)
            e_demag_vals.append(ed)
            e_ext_vals.append(ez)
            e_dmi_vals.append(edmi)
            e_rotated_dmi_vals.append(erot_dmi)
            mx_vals.append(mx)
            my_vals.append(my)
            mz_vals.append(mz)
            if mx is not None and my is not None and mz is not None:
                m_norm_vals.append(math.sqrt(mx * mx + my * my + mz * mz))
            else:
                m_norm_vals.append(None)
            max_dm_dt_vals.append(dmdt)
            max_torque_t_vals.append(torq_t)
            max_torque_apm_vals.append(torq_apm)
            max_h_eff_vals.append(heff_max)
            max_h_demag_vals.append(hdem_max)
            poisson_iters_vals.append(p_iters)
            poisson_res_vals.append(p_res)

        if until_s is not None and math.isfinite(until_s) and until_s > 0.0:
            t_offset_s += until_s
        elif steps and probe_request is None:
            t_end = _extract_attr_float(steps[-1], "time", "t")
            if t_end is not None:
                t_offset_s += t_end

    final_steps = stage_results[-1]["steps"]
    final_step = final_steps[-1] if final_steps else None
    observables: dict[str, Any] = {
        "stages_executed": len(stage_results),
        **family_observables,
    }
    if final_step is not None:
        for key, attr_names in (
            ("mx_final", ("mx",)),
            ("my_final", ("my",)),
            ("mz_final", ("mz",)),
            ("e_total_final", ("e_total", "E_total")),
            ("e_ani_final", ("e_ani", "E_ani", "e_anis")),
            ("e_ex_final", ("e_ex", "E_ex", "e_exch")),
            ("e_demag_final", ("e_demag", "E_demag")),
            ("e_ext_final", ("e_ext", "E_ext", "e_zeeman", "E_zeeman")),
            ("e_dmi_final", ("e_dmi", "E_dmi")),
            ("e_rotated_dmi_final", ("e_rotated_dmi", "E_rotated_dmi")),
            ("max_dm_dt_final", ("max_dm_dt",)),
            ("max_torque_T_final", ("max_torque_T", "max_torque_t")),
            ("max_torque_Apm_final", ("max_torque_Apm", "max_torque_apm")),
            ("max_h_eff_final", ("max_h_eff",)),
            ("max_h_demag_final", ("max_h_demag",)),
            ("poisson_final_residual_final", ("poisson_final_residual",)),
            ("poisson_final_residual", ("poisson_final_residual",)),
        ):
            val = _extract_attr_float(final_step, *attr_names)
            if val is not None:
                observables[key] = val
        p_it_val = _extract_attr_float(final_step, "poisson_iterations")
        if p_it_val is not None:
            observables["poisson_iterations_final"] = int(round(p_it_val))
            observables["poisson_iterations"] = int(round(p_it_val))

    # Native step components use the moment measure Ms dV (note 0910). The
    # reduced field alone cannot reconstruct material weights or FEM nodal volumes.
    final_stage_rec = stage_results[-1]
    has_step_m = all(key in observables for key in ("mx_final", "my_final", "mz_final"))
    stats = _summarize_magnetization_vectors(getattr(final_stage_rec["result"], "final_magnetization", None))
    source = "final_magnetization" if stats is not None else None
    zarr_path = None
    if stats is None and not has_step_m:
        found = _read_zarr_final_magnetization(
            Path(final_stage_rec["output_dir"]),
            final_step=final_step,
            allow_terminal_without_step=(not final_steps),
        )
        if found is not None:
            stats, zarr_path = found
            source = "zarr"
    summary: dict[str, Any] = {
        "source": "steps" if has_step_m else source,
        "canonical_status": "available" if has_step_m else ("missing_moment_weights" if stats else "unavailable"),
    }
    if has_step_m:
        components = [observables[key] for key in ("mx_final", "my_final", "mz_final")]
        observables["m_norm_final"] = math.hypot(*components)
        summary.update(mx_final=components[0], my_final=components[1], mz_final=components[2],
                       m_norm_final=observables["m_norm_final"])
    if stats is not None:
        summary.update(stats, field_source=source)
        if source == "zarr":
            summary["field_frame"] = "matched_terminal_step" if "step" in stats else "last_stored_frame"
        if zarr_path is not None:
            summary["zarr_path"] = zarr_path

    # Heterogeneous Ms dual averaging (volume-weighted vs moment-weighted) & MuMax3 ambiguity guard
    mumax_req_fields = _extract_mumax3_parity_requested_fields(explicit_req, script_path)
    hetero_regions = _reconstruct_heterogeneous_ms_regions(final_stage_rec, final_step)
    if hetero_regions is not None:
        reg_vols, reg_ms, reg_m = hetero_regions
        dual_obs, dual_checks = compute_magnetization_averages(
            region_volumes=reg_vols,
            region_ms=reg_ms,
            region_mean_m=reg_m,
            requested_fields=mumax_req_fields,
            oracle_mumax3=True,
        )
        observables.update(dual_obs)
        summary.update(dual_obs, heterogeneous_ms=True)
        fidelity_checks.extend(dual_checks)
    elif mumax_req_fields:
        # Fail closed on ambiguous mx_final/my_final/mz_final MuMax3 parity even when no spatial field was saved
        prov_fin = final_stage_rec.get("provenance") if isinstance(final_stage_rec.get("provenance"), Mapping) else {}
        bplan_fin = prov_fin.get("backend_plan") if isinstance(prov_fin, Mapping) else None
        detected_ms: list[float] = []
        if isinstance(bplan_fin, Mapping):
            mat_f = bplan_fin.get("material")
            if isinstance(mat_f, Mapping):
                if isinstance(mat_f.get("ms_field"), list):
                    detected_ms.extend(v for x in mat_f["ms_field"] for v in (_positive_finite_float(x),) if v is not None)
                else:
                    s_ms = _positive_finite_float(mat_f.get("saturation_magnetisation", mat_f.get("Ms")))
                    if s_ms is not None:
                        detected_ms.append(s_ms)
            if isinstance(bplan_fin.get("ms_element_field"), list):
                detected_ms.extend(v for x in bplan_fin["ms_element_field"] for v in (_positive_finite_float(x),) if v is not None)
            for l_owner in (
                bplan_fin,
                bplan_fin.get("multilayer_layout") if isinstance(bplan_fin.get("multilayer_layout"), Mapping) else None,
            ):
                if not isinstance(l_owner, Mapping):
                    continue
                for lkey in ("region_materials", "layers"):
                    if isinstance(l_owner.get(lkey), list):
                        for item in l_owner[lkey]:
                            if isinstance(item, Mapping):
                                im = item.get("material", item)
                                if isinstance(im, Mapping):
                                    if isinstance(im.get("ms_field"), list):
                                        l_mask = item.get("native_active_mask") if isinstance(item.get("native_active_mask"), list) else None
                                        for i_m, x in enumerate(im["ms_field"]):
                                            if l_mask is not None and i_m < len(l_mask) and not bool(l_mask[i_m]):
                                                continue
                                            pv_m = _positive_finite_float(x)
                                            if pv_m is not None:
                                                detected_ms.append(pv_m)
                                    else:
                                        pv = _positive_finite_float(im.get("saturation_magnetisation", im.get("Ms")))
                                        if pv is not None:
                                            detected_ms.append(pv)
        for mag in getattr(final_stage_rec.get("problem"), "magnets", ()) or ():
            mat_o = getattr(mag, "material", None)
            pv = _positive_finite_float(getattr(mat_o, "Ms", None))
            if pv is not None:
                detected_ms.append(pv)
            ms_fld_o = getattr(mat_o, "Ms_field", None)
            if isinstance(ms_fld_o, (list, tuple)):
                detected_ms.extend(v for x in ms_fld_o for v in (_positive_finite_float(x),) if v is not None)
        if detected_ms and (max(detected_ms) - min(detected_ms)) > 1.0e-9 * max(detected_ms):
            ambig = sorted(
                {str(f).strip() for f in mumax_req_fields if str(f).strip() in _AMBIGUOUS_MUMAX3_MAGNETIZATION_FIELDS}
            )
            if ambig:
                record_fidelity_check(
                    fidelity_checks,
                    check_id="HETEROGENEOUS_MS_AVERAGING_AMBIGUITY",
                    label="Unambiguous magnetization weighting for heterogeneous Ms vs MuMax3",
                    expected=(
                        "mx_volume_weighted/my_volume_weighted/mz_volume_weighted (MuMax3 m.Average()) "
                        "or mx_moment_weighted/my_moment_weighted/mz_moment_weighted (Fullmag Ms dV)"
                    ),
                    observed={
                        "ambiguous_fields": ambig,
                        "ms_min_a_per_m": min(detected_ms),
                        "ms_max_a_per_m": max(detected_ms),
                    },
                    passed=False,
                    severity="error",
                )

    (target_dir / "final_m_summary.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")

    channels: dict[str, dict[str, Any]] = {}
    for ch_name, unit, vals in (
        ("e_total", "J", e_total_vals),
        ("e_ani", "J", e_ani_vals),
        ("e_ex", "J", e_ex_vals),
        ("e_demag", "J", e_demag_vals),
        ("e_ext", "J", e_ext_vals),
        ("e_dmi", "J", e_dmi_vals),
        ("e_rotated_dmi", "J", e_rotated_dmi_vals),
        ("mx", "1", mx_vals),
        ("my", "1", my_vals),
        ("mz", "1", mz_vals),
        ("m_norm", "1", m_norm_vals),
        ("max_dm_dt", "1/s", max_dm_dt_vals),
        ("max_torque_T", "T", max_torque_t_vals),
        ("max_torque_Apm", "A/m", max_torque_apm_vals),
        ("max_h_eff", "A/m", max_h_eff_vals),
        ("max_h_demag", "A/m", max_h_demag_vals),
        ("poisson_iterations", "1", poisson_iters_vals),
        ("poisson_final_residual", "1", poisson_res_vals),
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

    # An explicit manifest assertion selects the benchmark. Other multistage studies
    # have different initial conditions and cannot certify this protocol.
    boundaries = [_stage_boundary(stage) for stage in stage_results]
    energy_evidence = None
    if require_ratio:
        energy_evidence = _anisenergy_evidence(
            stage_results, boundaries, fidelity_checks, len(captured_stages), explicit_req,
        )

    # Parametric autonomous conservative LLG energy conservation across all 4 lanes (including FEM)
    damped_ref_delta_e: float | None = None
    for st_rec, bnd in zip(stage_results, boundaries):
        e0 = _finite_float(bnd["start"]["e_total"]) if isinstance(bnd.get("start"), Mapping) else None
        e1 = _finite_float(bnd["end"]["e_total"]) if isinstance(bnd.get("end"), Mapping) else None
        if e0 is None or e1 is None or len(st_rec["steps"]) < 2:
            continue
        st_model, st_ms_max, st_v_mag = _extract_stage_conservative_model_and_scales(st_rec)
        if energy_cons_spec is not None:
            st_ms_max = _positive_finite_float(energy_cons_spec.get("ms_max_a_per_m")) or st_ms_max
            st_v_mag = _positive_finite_float(energy_cons_spec.get("v_mag_m3")) or st_v_mag
        if (
            st_model["alpha"] > 0.0
            and st_model["temperature_K"] == 0.0
            and not st_model["time_dependent_drive"]
            and not st_model["spin_driven"]
            and (e1 - e0) < 0.0
        ):
            damped_ref_delta_e = e1 - e0
            continue
        ev_cons = extract_parametric_energy_conservation(
            stage_model=st_model,
            e_start=e0,
            e_end=e1,
            ms_max=st_ms_max,
            v_mag=st_v_mag,
            precision=str(st_rec["provenance"].get("precision") or "double"),
            damped_delta_e=damped_ref_delta_e if energy_cons_spec is not None else None,
            max_relative_drift=(
                _finite_float(energy_cons_spec.get("max_relative_drift"))
                if energy_cons_spec is not None
                else None
            ),
            max_abs_drift_j=(
                _finite_float(energy_cons_spec.get("max_abs_drift_j"))
                if energy_cons_spec is not None
                else None
            ),
            max_energy_ratio_R=(
                _finite_float(energy_cons_spec.get("max_energy_ratio_R"))
                if energy_cons_spec is not None
                else None
            ),
            require_damped_reference_stage=bool(
                energy_cons_spec.get("require_damped_reference_stage", False)
            )
            if energy_cons_spec is not None
            else False,
        )
        if ev_cons["applicable"]:
            observables["energy_drift_abs"] = ev_cons["energy_drift_abs"]
            observables["energy_drift_rel"] = ev_cons["energy_drift_rel"]
            observables["energy_scale_j"] = ev_cons["energy_scale_j"]
            if energy_cons_spec is not None and "energy_ratio_R" in ev_cons and ev_cons["passed"]:
                observables["energy_ratio_R"] = ev_cons["energy_ratio_R"]
        if energy_cons_spec is not None:
            record_fidelity_check(
                fidelity_checks,
                check_id=PARAMETRIC_ENERGY_CONSERVATION_CERTIFICATE,
                label=f"Stage {st_rec['stage_id']} parametric autonomous energy conservation",
                expected={
                    "applicable": True,
                    **(
                        {"max_relative_drift": energy_cons_spec.get("max_relative_drift")}
                        if energy_cons_spec.get("max_relative_drift") is not None
                        else {}
                    ),
                    **(
                        {"max_abs_drift_j": energy_cons_spec.get("max_abs_drift_j")}
                        if energy_cons_spec.get("max_abs_drift_j") is not None
                        else {}
                    ),
                    **(
                        {"max_energy_ratio_R": energy_cons_spec.get("max_energy_ratio_R")}
                        if energy_cons_spec.get("max_energy_ratio_R") is not None
                        else {}
                    ),
                    **(
                        {"require_damped_reference_stage": True}
                        if energy_cons_spec.get("require_damped_reference_stage") is True
                        else {}
                    ),
                },
                observed=ev_cons,
                passed=bool(ev_cons["passed"]),
                severity="error",
            )
    if energy_cons_spec is not None and not any(
        c.get("check_id") == PARAMETRIC_ENERGY_CONSERVATION_CERTIFICATE for c in fidelity_checks
    ):
        record_fidelity_check(
            fidelity_checks,
            check_id=PARAMETRIC_ENERGY_CONSERVATION_CERTIFICATE,
            label="Parametric autonomous energy conservation stage presence",
            expected=">= 1 autonomous conservative TimeEvolution stage (alpha=0, T=0, >= 2 samples)",
            observed=0,
            passed=False,
            severity="error",
        )

    # Optional clean post-processing hook in scenario.py or companion observables.py:
    # def compute_observables(results[, script_globals]): -> dict of observables (or {"observables": ..., "series": ..., "fidelity_checks": ...})
    hook = script_globals.get("compute_observables")
    if not callable(hook):
        resolved_script = Path(script_path).resolve() if script_path is not None else None
        hook = _load_companion_observables_hook(resolved_script)
    if callable(hook):
        hook_out = _invoke_observables_hook(hook, stage_results, script_globals)
        if isinstance(hook_out, dict):
            if "observables" in hook_out and isinstance(hook_out["observables"], dict):
                observables.update(hook_out["observables"])
                if not require_ratio and isinstance(hook_out.get("series"), dict):
                    series = hook_out["series"]
                if isinstance(hook_out.get("fidelity_checks"), list):
                    fidelity_checks.extend(hook_out["fidelity_checks"])
            else:
                observables.update(hook_out)

    series["stage_boundaries"] = boundaries
    if energy_evidence is not None:
        # Postprocessing may add observables but cannot supply or replace native evidence.
        for key in ("E1_0", "E1_1", "E2_0", "E2_1", "dE1", "dE0", "energy_ratio_R", "e_total_final"):
            observables.pop(key, None)
        if boundaries[-1]["end"]["e_total"] is not None:
            observables["e_total_final"] = boundaries[-1]["end"]["e_total"]
        observables.update(energy_evidence)

    # Build all-stage provenance records (stages_provenance[1..N]) and enforce receipts across every stage.
    stage_builds = [stage["provenance"]["build_identity"] for stage in stage_results]
    observed_builds = [build for build in stage_builds if build is not None]
    if observed_builds and any(build != observed_builds[0] for build in observed_builds):
        raise RuntimeError("The study stages used different native builds")
    build_identity = observed_builds[0] if observed_builds and len(observed_builds) == len(stage_builds) else None
    execution_fields = ("backend", "device", "precision")
    provenance_complete = all(
        all(record.get(field) is not None for field in execution_fields)
        and (not physical_gpu_required or record["device"] != "gpu" or record["gpu_uuid"] is not None)
        for record in (stage["provenance"] for stage in stage_results)
    )

    stages_provenance: list[dict[str, Any]] = []
    observed_stage_req_modes: list[str | None] = []
    any_observed_fem = any(s["provenance"].get("backend") == "fem" for s in stage_results)
    any_observed_gpu = any(s["provenance"].get("device") == "gpu" for s in stage_results)
    for stage_idx, stage_rec in enumerate(stage_results, start=1):
        prov = stage_rec["provenance"]
        if any(prov.get(field) is None for field in execution_fields):
            is_fem_stage = stage_rec.get("expected_disc") == "fem" or (
                not stage_rec.get("expected_disc") and any_observed_fem
            )
            is_gpu_stage = stage_rec.get("expected_dev") == "gpu" or (
                not stage_rec.get("expected_dev") and any_observed_gpu
            )
            if is_fem_stage and is_gpu_stage:
                record_fidelity_check(
                    fidelity_checks,
                    check_id="FEM_GPU_HYBRID_FALLBACK_FORBIDDEN",
                    label="FEM GPU device-resident execution receipt (FemGpuExecutionReceipt.v1)",
                    expected="verified native metadata + device_resident FemGpuExecutionReceipt.v1",
                    observed=None,
                    passed=False,
                    severity="error",
                    detail=(
                        f"Stage {stage_rec['stage_id']} missing verified native metadata / "
                        "FemGpuExecutionReceipt.v1 on fem_gpu run."
                    ),
                )
            continue
        stage_kind = _resolve_problem_study_kind(stage_rec["problem"], prov)
        stage_kind_tok = _study_kind_token(stage_kind)
        stage_integrator = prov.get("integrator")
        stage_relaxation = prov.get("relaxation")
        if stage_kind_tok == "relaxation" and stage_relaxation is not None:
            stage_integrator = None
        observed_stage_req_modes.append(stage_rec.get("requested_mode"))
        stages_provenance.append(
            {
                "stage_index": stage_idx,
                "stage_id": stage_rec["stage_id"],
                "study_kind": stage_kind,
                "discretization": prov["backend"],
                "device": prov["device"],
                "precision": prov["precision"],
                "execution_mode": prov.get("mode"),
                "fem_demag": prov.get("fem_demag"),
                "integrator": stage_integrator,
                "relaxation": stage_relaxation,
                "fallback_occurred": bool(prov.get("fallback_occurred", False)),
                "gpu_uuid": prov.get("gpu_uuid"),
                "fem_gpu_receipt": prov.get("fem_gpu_receipt"),
                "fdm_gpu_receipt": prov.get("fdm_gpu_receipt"),
            }
        )

    if stages_provenance:
        multistage_checks = verify_multistage_provenance(
            stages_provenance,
            requested_spec=explicit_req,
            stage_requested_modes=observed_stage_req_modes,
        )
        fidelity_checks.extend(multistage_checks)

    for stage_rec in stage_results:
        prov = stage_rec["provenance"]
        stage_bplan = prov.get("backend_plan") if isinstance(prov.get("backend_plan"), Mapping) else None
        stage_meta = prov.get("raw_metadata") if isinstance(prov.get("raw_metadata"), Mapping) else None
        if prov.get("exchange_enabled") is False or not _is_exchange_enabled(
            stage_bplan, stage_rec["problem"], metadata=stage_meta
        ):
            continue
        stage_lex_nm, stage_dw_nm = _extract_characteristic_lengths_nm(
            stage_meta,
            stage_bplan,
            problem=stage_rec["problem"],
            spec=explicit_req,
        )
        stage_h_body_nm = prov.get("h_max_body_nm")
        if stage_h_body_nm is None:
            stage_h_body_nm = _extract_body_hmax_nm(
                stage_meta,
                stage_bplan,
                problem=stage_rec["problem"],
                discretization=prov.get("backend"),
            )
        _maybe_record_exchange_length_warning(
            fidelity_checks,
            stage_id=stage_rec["stage_id"],
            h_max_body_nm=stage_h_body_nm,
            l_ex_nm=stage_lex_nm,
            delta_w_nm=stage_dw_nm,
        )

    all_discs = {stage["provenance"]["backend"] for stage in stage_results}
    all_devs = {stage["provenance"]["device"] for stage in stage_results}
    all_precs = {stage["provenance"]["precision"] for stage in stage_results}
    if provenance_complete and (len(all_discs) > 1 or len(all_devs) > 1 or len(all_precs) > 1):
        record_fidelity_check(
            fidelity_checks,
            check_id="STAGE_LANE_INCONSISTENCY",
            label="Consistent solver lane across all stages 1..N",
            expected="identical (discretization, device, precision) across all stages",
            observed=[
                (s["provenance"]["backend"], s["provenance"]["device"], s["provenance"]["precision"])
                for s in stage_results
            ],
            passed=False,
            severity="error",
        )

    disc_resolved = next(iter(all_discs)) if len(all_discs) == 1 else None
    dev_resolved = next(iter(all_devs)) if len(all_devs) == 1 else None
    prec_resolved = next(iter(all_precs)) if len(all_precs) == 1 else None
    all_modes = {s["provenance"].get("mode") for s in stage_results if s["provenance"].get("mode")}
    mode_resolved = next(iter(all_modes)) if len(all_modes) == 1 else None
    all_integrators = {
        s["integrator"] for s in stages_provenance if s.get("integrator")
    }
    integrator_resolved = next(iter(all_integrators)) if len(all_integrators) == 1 else None
    all_relaxations = {
        s["relaxation"] for s in stages_provenance if s.get("relaxation")
    }
    relaxation_resolved = next(iter(all_relaxations)) if len(all_relaxations) == 1 else None
    all_fem_demags = {
        s["provenance"].get("fem_demag")
        for s in stage_results
        if s["provenance"].get("fem_demag")
    }
    fem_demag_resolved = next(iter(all_fem_demags)) if len(all_fem_demags) == 1 else None
    host_node_id = (
        os.environ.get("TESTLAB_ALLOCATED_NODE_ID", "").strip()
        or os.environ.get("FULLMAGVALID_NODE_ID", "").strip()
        or None
    )

    gpu_uuids = {stage["provenance"]["gpu_uuid"] for stage in stage_results}
    gpu_models = {stage["provenance"]["gpu_model"] for stage in stage_results}
    confirmed_gpu_uuid = gpu_uuids.pop() if len(gpu_uuids) == 1 else None
    confirmed_gpu_model = gpu_models.pop() if len(gpu_models) == 1 else None

    all_stages_attested = provenance_complete and len(stages_provenance) == len(stage_results)
    fem_gpu_stages = [
        (s, req_m)
        for s, req_m in zip(stages_provenance, observed_stage_req_modes)
        if s["discretization"] == "fem" and s["device"] == "gpu"
    ]
    summary_fem_gpu_receipt: dict[str, Any] | None = None
    if fem_gpu_stages and all(s.get("fem_gpu_receipt") is not None for s, _ in fem_gpu_stages):
        non_strict_fem = next(
            (
                s["fem_gpu_receipt"]
                for s, req_m in fem_gpu_stages
                if not _is_strict_fem_gpu_receipt(
                    s["fem_gpu_receipt"],
                    allow_hybrid_cpu_poisson=_is_hybrid_mode_requested(
                        _enum_lower(explicit_req.get("execution_mode")) or req_m
                    ),
                )
            ),
            None,
        )
        if non_strict_fem is not None:
            summary_fem_gpu_receipt = non_strict_fem
        elif all_stages_attested:
            summary_fem_gpu_receipt = fem_gpu_stages[-1][0]["fem_gpu_receipt"]

    fdm_gpu_receipts = [
        s["fdm_gpu_receipt"]
        for s in stages_provenance
        if isinstance(s.get("fdm_gpu_receipt"), Mapping)
    ]
    summary_fdm_gpu_receipt: dict[str, Any] | None = None
    observed_fdm_policy: str | None = None
    if fdm_gpu_receipts:
        mismatched_fdm = next(
            (
                r
                for r in fdm_gpu_receipts
                if r.get("precision_contract")
                != (
                    "single_storage_fp64_reduction.v1"
                    if (req_precision or prec_resolved) == "single"
                    else "full_double.v1"
                )
                or r.get("accounting_valid") is False
            ),
            None,
        )
        if mismatched_fdm is not None:
            summary_fdm_gpu_receipt = mismatched_fdm
        elif all_stages_attested:
            summary_fdm_gpu_receipt = fdm_gpu_receipts[-1]
        if summary_fdm_gpu_receipt is not None:
            raw_pol = summary_fdm_gpu_receipt.get("realization_id") or summary_fdm_gpu_receipt.get("precision_contract")
            if isinstance(raw_pol, str) and raw_pol.strip():
                observed_fdm_policy = raw_pol.strip()

    resolved_spec: dict[str, Any] | None = None
    if provenance_complete and disc_resolved and dev_resolved and prec_resolved:
        resolved_spec = {
            "engine": "fullmag",
            "discretization": disc_resolved,
            "device": dev_resolved,
            "precision": prec_resolved,
            **({"fdm_precision_policy": observed_fdm_policy} if observed_fdm_policy else {}),
            **({"execution_mode": mode_resolved} if mode_resolved else {}),
            **({"integrator": integrator_resolved} if integrator_resolved else {}),
            **({"relaxation": relaxation_resolved} if relaxation_resolved else {}),
            **({"fem_demag": fem_demag_resolved} if fem_demag_resolved else {}),
            **({"host_node_id": host_node_id} if host_node_id else {}),
            **({"gpu_uuid": confirmed_gpu_uuid} if confirmed_gpu_uuid else {}),
            **(
                {"gpu_model": confirmed_gpu_model, "gpu_name": confirmed_gpu_model}
                if confirmed_gpu_model
                else {}
            ),
        }

    # Each native CLI invocation sees one stage and may omit the study's
    # original ID. Bind the solver directories to the actual execution order
    # in scratch, including when that tree is bundled for a remote comparator.
    stage_map = {
        "schema": "fullmagvalid.stages.v1",
        "stages": [
            {"stage_id": stage["stage_id"], "directory": stage["stage_out_dir"].name}
            for stage in stage_results
        ],
    }
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=scratch_root, delete=False) as index:
        json.dump(stage_map, index)
    os.replace(index.name, scratch_root / "fullmagvalid_stages.json")

    return save_study_results(
        out_dir=target_dir,
        spec=eff_spec,
        observables=observables,
        series=series,
        fidelity_checks=fidelity_checks,
        resolved_spec=resolved_spec,
        target_execution_id=last_native_prov["run_id"],
        build_identity=build_identity,
        stages_provenance=stages_provenance,
        fem_gpu_receipt=summary_fem_gpu_receipt,
        fdm_gpu_receipt=summary_fdm_gpu_receipt,
    )


def run_script_under_supervisor(script_path: str | Path, out_dir: str | Path) -> None:
    """Run any user/catalog Python script cleanly, auto-executing pure `fm.study(...)` scripts."""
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
                    script_path=script_file,
                )
    finally:
        if capture_started and world_module is not None and hasattr(world_module, "finish_script_capture"):
            try:
                world_module.finish_script_capture()
            except Exception:
                pass
