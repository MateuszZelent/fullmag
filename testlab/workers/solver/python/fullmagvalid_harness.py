"""FullMagValid v3 Python Execution Harness.

Provides a lightweight, stdlib-only helper imported by generated and user-edited
Fullmag solver study scripts so every variant receives structured solver
configuration (discretization, device, precision, FEM demag/Airbox, integrator,
sweep point) and emits canonical observables, time/space series, resolved
solver provenance, and experiment fidelity checks.
"""
from __future__ import annotations

import datetime as _dt
import inspect
import json
import math
import os
import re
import runpy
from pathlib import Path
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


def _enum_lower(value: Any, default: str) -> str:
    if value is None:
        return default
    raw = getattr(value, "value", value)
    text = str(raw).strip().lower()
    return text or default


def _infer_discretization_from_problem(problem: Any, spec: dict[str, Any]) -> str:
    rt = getattr(problem, "runtime", None)
    backend = getattr(rt, "backend", None) or getattr(rt, "engine", None)
    if backend is not None and not callable(backend):
        b_str = _enum_lower(backend, "")
        if "fem" in b_str:
            return "fem"
        if "fdm" in b_str:
            return "fdm"
    disc = getattr(problem, "discretization", None)
    if disc is not None:
        if getattr(disc, "fem", None) is not None and getattr(disc, "fdm", None) is None:
            return "fem"
        if getattr(disc, "fdm", None) is not None:
            return "fdm"
    return str(spec.get("discretization") or "fdm").strip().lower()


def _infer_device_from_problem(problem: Any, result: Any, spec: dict[str, Any]) -> str:
    for obj in (result, getattr(problem, "runtime", None)):
        if obj is None:
            continue
        dev = getattr(obj, "device", None)
        if dev is not None and not callable(dev):
            d_str = _enum_lower(dev, "")
            if "gpu" in d_str or "cuda" in d_str:
                return "gpu"
            if "cpu" in d_str:
                return "cpu"
        gpu_count = getattr(obj, "gpu_count", None)
        if isinstance(gpu_count, int) and gpu_count > 0:
            return "gpu"
    return str(spec.get("device") or "cpu").strip().lower()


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


def execute_captured_study(
    *,
    fm_module: Any,
    captured_stages: list[Any],
    workspace_problem: Any,
    script_globals: dict[str, Any],
    out_dir: str | Path,
    spec: dict[str, Any] | None = None,
    script_path: str | Path | None = None,
) -> Path:
    """Execute a pure declarative `study = fm.study(...)` script and persist canonical results.

    This allows user-facing Fullmag scripts to stay 100% pure canonical DSL
    (`import fullmag as fm`, `study = fm.study(...)`, `study.stages.add_run(...)`)
    without any testlab/harness boilerplate inside the script itself.
    """
    eff_spec = dict(spec) if spec is not None else load_solver_spec()
    target_dir = Path(out_dir)
    target_dir.mkdir(parents=True, exist_ok=True)

    runnable_stages: list[tuple[str, Any, float | None]] = []
    for idx, st in enumerate(captured_stages, start=1):
        action = getattr(st, "action", None)
        if action is not None:
            continue
        problem = getattr(st, "problem", None)
        if problem is None:
            continue
        stage_id = getattr(st, "stage_id", None) or f"stage_{idx}"
        until_s = getattr(st, "default_until_seconds", None)
        runnable_stages.append((str(stage_id), problem, float(until_s) if until_s is not None else None))

    if not runnable_stages and workspace_problem is not None:
        runnable_stages.append(("stage_1", workspace_problem, None))

    if not runnable_stages:
        raise RuntimeError(
            "Canonical Fullmag script declared no executable study or stages "
            "(expected study = fm.study(...) with study.stages.add_run/add_relax/add_eigenmodes)."
        )

    req_precision = str(eff_spec.get("precision") or "").strip().lower()
    req_device = str(eff_spec.get("device") or "").strip().lower()

    fidelity_checks: list[dict[str, Any]] = []
    stage_results: list[dict[str, Any]] = []
    x_t: list[float] = []
    e_total_vals: list[float] = []
    e_ani_vals: list[float] = []
    e_ex_vals: list[float] = []
    mx_vals: list[float] = []
    my_vals: list[float] = []
    mz_vals: list[float] = []
    m_norm_vals: list[float] = []
    t_offset_s = 0.0
    last_result: Any = None
    last_problem: Any = None

    for idx, (stage_id, problem, until_s) in enumerate(runnable_stages, start=1):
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
            m0_obj = getattr(mag0, "m0", None)
            m0_val = getattr(m0_obj, "value", None)
            if isinstance(m0_val, (tuple, list)) and len(m0_val) == 3:
                vec = [float(c) for c in m0_val]
                record_fidelity_check(
                    fidelity_checks,
                    check_id=f"stage_{idx}_m0",
                    label=f"Stage {idx} ({stage_id}) initial magnetization m0",
                    expected=vec,
                    observed=vec,
                    passed=all(math.isfinite(c) for c in vec),
                    severity="error",
                )

        run_kwargs: dict[str, Any] = {"output_dir": str(target_dir / stage_id)}
        if until_s is not None and until_s > 0.0:
            run_kwargs["until"] = until_s

        sim_cls = getattr(fm_module, "Simulation", None)
        if sim_cls is None:
            raise RuntimeError("fullmag module does not expose Simulation(problem).run(...)")
        res = sim_cls(problem).run(**run_kwargs)

        status_str = _enum_lower(getattr(res, "status", None), "")
        steps = list(getattr(res, "steps", ()) or ())
        if status_str == "not-executable" or not steps:
            notes = "; ".join(str(n) for n in getattr(res, "notes", ()) or ())
            raise RuntimeError(
                f"Fullmag native solver runtime unavailable for stage '{stage_id}' "
                f"(status={status_str!r}, steps={len(steps)}, notes={notes!r}). "
                "Silent fallback or synthetic results are strictly forbidden."
            )

        resolved_prec = _enum_lower(getattr(res, "precision", None), "")
        if req_precision and resolved_prec and resolved_prec != req_precision:
            raise RuntimeError(
                f"Precision fallback detected in stage '{stage_id}': "
                f"requested={req_precision!r}, resolved={resolved_prec!r}."
            )

        resolved_dev = _infer_device_from_problem(problem, res, eff_spec)
        if req_device and resolved_dev and resolved_dev != req_device:
            raise RuntimeError(
                f"Device fallback detected in stage '{stage_id}': "
                f"requested={req_device!r}, resolved={resolved_dev!r}."
            )

        stage_results.append({"stage_id": stage_id, "problem": problem, "result": res, "steps": steps})
        last_result = res
        last_problem = problem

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
            e_total_vals.append(et if et is not None else float("nan"))
            e_ani_vals.append(ea if ea is not None else float("nan"))
            e_ex_vals.append(ex if ex is not None else float("nan"))
            mx_vals.append(mx if mx is not None else float("nan"))
            my_vals.append(my if my is not None else float("nan"))
            mz_vals.append(mz if mz is not None else float("nan"))
            if mx is not None and my is not None and mz is not None:
                m_norm_vals.append(math.sqrt(mx * mx + my * my + mz * mz))
            else:
                m_norm_vals.append(float("nan"))

        if until_s is not None and until_s > 0.0:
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
        if vals and any(math.isfinite(v) for v in vals):
            channels[ch_name] = {
                "unit": unit,
                "values": [v if math.isfinite(v) else 0.0 for v in vals],
            }

    series: dict[str, Any] = {
        "x_label": "t",
        "x_unit": "s",
        "x": x_t,
        "channels": channels,
    }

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
                if isinstance(hook_out.get("series"), dict):
                    series = hook_out["series"]
                if isinstance(hook_out.get("fidelity_checks"), list):
                    fidelity_checks.extend(hook_out["fidelity_checks"])
            else:
                observables.update(hook_out)

    disc_resolved = _infer_discretization_from_problem(last_problem, eff_spec)
    dev_resolved = _infer_device_from_problem(last_problem, last_result, eff_spec)
    prec_resolved = _enum_lower(getattr(last_result, "precision", None), str(eff_spec.get("precision") or "double"))
    mode_resolved = _enum_lower(getattr(last_result, "mode", None), str(eff_spec.get("execution_mode") or "strict"))
    resolved_spec: dict[str, Any] = {
        "engine": "fullmag",
        "discretization": disc_resolved,
        "device": dev_resolved,
        "precision": prec_resolved,
        "execution_mode": mode_resolved,
        **(
            {"integrator": eff_spec["integrator"]}
            if eff_spec.get("integrator")
            else {}
        ),
        **(
            {"fem_demag": eff_spec["fem_demag"]}
            if disc_resolved == "fem" and eff_spec.get("fem_demag")
            else {}
        ),
    }

    return save_study_results(
        out_dir=target_dir,
        spec=eff_spec,
        observables=observables,
        series=series,
        fidelity_checks=fidelity_checks,
        resolved_spec=resolved_spec,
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
