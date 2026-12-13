"""Solver configuration and observable output emitters for MuMax3 translation."""

from __future__ import annotations

from dataclasses import dataclass, field
import math
from typing import Any

from .interpreter import Mx3ModelState, UnsupportedItem
from .values import fmt_float

_SOLVER_ID_MAP: dict[int, str] = {
    2: "heun",
    3: "rk23",
    4: "rk4",
    5: "rk45",
}

_FIELD_SAVE_MAP: dict[str, str] = {
    "m": "m",
    "b_eff": "H_eff",
    "b_demag": "H_demag",
    "b_exch": "H_ex",
    "b_ext": "H_ext",
    "b_anis": "H_ani",
    "b_dmi": "H_dmi",
    "b_mel": "H_mel",
    "b_oersted": "H_oe",
    "b_therm": "H_therm",
    "edens_total": "eden_total",
    "edens_exch": "eden_ex",
    "edens_demag": "eden_demag",
    "edens_zeeman": "eden_ext",
    "edens_anis": "eden_ani",
}

_TABLE_SCALAR_MAP: dict[str, str] = {
    "e_total": "e_total",
    "e_exch": "e_ex",
    "e_demag": "e_demag",
    "e_zeeman": "e_ext",
    "e_anis": "e_ani",
    "maxtorque": "max_torque_T",
    "dt": "dt",
    "step": "step",
    "t": "t",
}


def emit_solver_settings(
    lines: list[str],
    state: Mx3ModelState,
    first_snap: dict[str, Any],
    first_assigned: set[str],
    g: dict[str, Any],
    solver_stages: list[Any],
    unsupported: list[UnsupportedItem],
    warnings: list[str],
    blockers: list[str],
) -> None:
    """Emit study.solver(...) with validated solver mode, adaptive dt_max, and headroom."""
    sid = int(first_snap.get("solver_id", state.solver_id))
    integrator = _SOLVER_ID_MAP.get(sid)
    if integrator is None:
        msg = f"MuMax3 solver code {sid} has no direct Fullmag integrator equivalent"
        unsupported.append(
            UnsupportedItem(
                state.solver_history[-1][1] if state.solver_history else 0,
                f"SetSolver({sid})",
                "SetSolver",
                msg,
                "unsupported",
            )
        )
        blockers.append(msg)
        integrator = "rk45"

    doprecess = bool(first_snap.get("doprecess", True))
    has_time_stage = any(st.kind in {"run", "steps", "run_without_precession"} for st in solver_stages)
    if not doprecess and has_time_stage:
        msg = "DoPrecess=false during time evolution (Run/Steps) is not supported in Fullmag"
        unsupported.append(
            UnsupportedItem(0, "DoPrecess = false", "DoPrecess", msg, "unsupported")
        )
        blockers.append(msg)

    if "demagaccuracy" in first_assigned:
        unsupported.append(
            UnsupportedItem(
                0,
                f"DemagAccuracy = {first_snap.get('demagaccuracy')}",
                "DemagAccuracy",
                "DemagAccuracy is not configurable; Fullmag uses exact analytic Newell demag kernels",
                "partial",
            )
        )

    gamma_ll = float(first_snap.get("gammall", g.get("gammall", 1.7595e11)))
    fix_dt = float(first_snap.get("fixdt", g.get("fixdt", 0.0)))
    min_dt = float(first_snap.get("mindt", g.get("mindt", 0.0)))
    max_dt = float(first_snap.get("maxdt", g.get("maxdt", 0.0)))
    max_err = float(first_snap.get("maxerr", g.get("maxerr", 1e-5)))
    max_angle = float(first_snap.get("maxangle", g.get("maxangle", 0.0)))
    headroom = float(first_snap.get("headroom", g.get("headroom", 0.8)))

    if fix_dt <= 0.0 and integrator in {"heun", "rk4"}:
        mapped = "rk23" if integrator == "heun" else "rk45"
        unsupported.append(
            UnsupportedItem(
                state.solver_history[-1][1] if state.solver_history else 0,
                f"SetSolver({sid}) with FixDt=0",
                "SetSolver",
                f"Fullmag '{integrator}' is fixed-step only; using adaptive '{mapped}' when FixDt == 0",
                "partial",
            )
        )
        integrator = mapped

    solver_parts = [f'integrator="{integrator}"', f"gamma={fmt_float(gamma_ll)} * 4e-7 * math.pi"]
    if fix_dt > 0.0:
        solver_parts.append(f"fix_dt={fmt_float(fix_dt)}")
        if "headroom" in first_assigned:
            unsupported.append(
                UnsupportedItem(
                    0,
                    f"Headroom = {headroom}",
                    "Headroom",
                    "Headroom safety factor does not apply when FixDt > 0",
                    "partial",
                )
            )
    else:
        if max_dt > 0.0:
            dt_max_val = max_dt
        else:
            dt_max_val = 1e-11
            warnings.append("MaxDt omitted/0 in .mx3; defaulted adaptive dt_max=1e-11 required by Fullmag planner.")
        dt_min_val = min_dt if min_dt > 0.0 else 1e-15
        if dt_max_val < dt_min_val:
            dt_max_val = dt_min_val

        use_safety: float | None = None
        if "headroom" in first_assigned:
            if 0.0 < headroom <= 1.0:
                use_safety = headroom
            else:
                unsupported.append(
                    UnsupportedItem(
                        0,
                        f"Headroom = {headroom}",
                        "Headroom",
                        "Fullmag AdaptiveTimestep.safety requires 0 < safety <= 1",
                        "unsupported",
                    )
                )

        if max_angle > 0.0 or use_safety is not None:
            at_parts = [f"atol={fmt_float(max_err)}", "rtol=0.0", f"dt_min={fmt_float(dt_min_val)}", f"dt_max={fmt_float(dt_max_val)}"]
            if use_safety is not None:
                at_parts.append(f"safety={fmt_float(use_safety)}")
            if max_angle > 0.0:
                at_parts.append(f"max_spin_rotation={fmt_float(max_angle)}")
                unsupported.append(
                    UnsupportedItem(
                        0,
                        f"MaxAngle = {max_angle}",
                        "MaxAngle",
                        "max_spin_rotation (MaxAngle) is CUDA GPU-only in Fullmag planner and rejected on CPU FDM",
                        "partial",
                    )
                )
            solver_parts.append(f"adaptive_timestep=fm.AdaptiveTimestep({', '.join(at_parts)})")
        else:
            solver_parts.append(f"max_err={fmt_float(max_err)}")
            if min_dt > 0.0:
                solver_parts.append(f"dt_min={fmt_float(min_dt)}")
            solver_parts.append(f"dt_max={fmt_float(dt_max_val)}")
    lines.append(f"study.solver({', '.join(solver_parts)})")


def resolve_relax_step_bounds(
    params_snapshot: dict[str, Any],
    *,
    grid: tuple[int, int, int],
    cell: tuple[float, float, float],
    reg_overrides: Any = (),
) -> tuple[float, float, float]:
    """Return (max_err, dt_min, dt_max) for RK23 relax, capping dt_max below exchange stability."""
    raw_max_err = params_snapshot.get("maxerr", 1e-5)
    max_err = float(raw_max_err) if isinstance(raw_max_err, (int, float)) else 1e-5
    if not math.isfinite(max_err) or max_err <= 0.0:
        max_err = 1e-5
    raw_thresh = params_snapshot.get("relaxtorquethreshold", -1.0)
    relax_thresh = float(raw_thresh) if isinstance(raw_thresh, (int, float)) else -1.0
    if relax_thresh <= 0.0:
        max_err = min(max_err, 1e-7)

    raw_dt_min = params_snapshot.get("mindt", 0.0)
    dt_min = (
        float(raw_dt_min)
        if isinstance(raw_dt_min, (int, float))
        and math.isfinite(float(raw_dt_min))
        and float(raw_dt_min) > 0.0
        else 1e-15
    )
    raw_dt_max = params_snapshot.get("maxdt", 0.0)
    dt_max = (
        float(raw_dt_max)
        if isinstance(raw_dt_max, (int, float))
        and math.isfinite(float(raw_dt_max))
        and float(raw_dt_max) > 0.0
        else 1e-11
    )

    aex_vals = [float(params_snapshot["aex"])] if isinstance(params_snapshot.get("aex"), (int, float)) else []
    ms_vals = (
        [float(params_snapshot["msat"])]
        if isinstance(params_snapshot.get("msat"), (int, float)) and float(params_snapshot["msat"]) > 0.0
        else []
    )
    for rp in reg_overrides:
        if isinstance(rp, dict):
            if isinstance(rp.get("aex"), (int, float)):
                aex_vals.append(float(rp["aex"]))
            if isinstance(rp.get("msat"), (int, float)) and float(rp["msat"]) > 0.0:
                ms_vals.append(float(rp["msat"]))
    aex_max = max(aex_vals) if aex_vals else 0.0
    ms_min = min(ms_vals) if ms_vals else 0.0
    raw_gamma = params_snapshot.get("gammall", 1.7595e11)
    gamma_ll = (
        float(raw_gamma)
        if isinstance(raw_gamma, (int, float)) and float(raw_gamma) > 0.0
        else 1.7595e11
    )
    inv_d2_sum = sum(1.0 / (d * d) for n, d in zip(grid, cell) if n > 1 and d > 0.0)
    if aex_max > 0.0 and ms_min > 0.0 and inv_d2_sum > 0.0:
        omega_ex = gamma_ll * 0.5 * (2.0 * aex_max / ms_min) * 4.0 * inv_d2_sum
        dt_stab_rk23 = 2.512745 / omega_ex
        dt_max = min(dt_max, 0.5 * dt_stab_rk23)

    if dt_min > 0.1 * dt_max:
        dt_min = min(dt_min, 0.1 * dt_max)
    return max_err, dt_min, dt_max


def _record_unsupported(
    unsupported: list[UnsupportedItem],
    reported_keys: set[tuple[int, str, str]] | None,
    item: UnsupportedItem,
) -> None:
    key = (item.line, item.symbol, item.reason)
    if reported_keys is not None:
        if key in reported_keys:
            return
        reported_keys.add(key)
    unsupported.append(item)


@dataclass(frozen=True)
class ResolvedObservablePlan:
    """Resolved Fullmag table, field-save, and snapshot configuration for one stage."""

    table_period: float | None
    table_quantities: tuple[str, ...]
    table_add_exprs: tuple[str, ...]
    saves: tuple[tuple[str, float], ...]
    snapshots: tuple[tuple[str, float], ...]


@dataclass
class ObservableEmitTracker:
    """Tracks currently active Fullmag study-level observables and reported diagnostics."""

    table: tuple[float, tuple[str, ...], tuple[str, ...]] | None = None
    outputs: list[tuple[str, str, float]] = field(default_factory=list)
    reported_keys: set[tuple[int, str, str]] = field(default_factory=set)


@dataclass(frozen=True)
class ObservableContext:
    """Global physics flags shared across per-stage observable resolution."""

    has_exchange: bool
    dind_num: float
    dbulk_num: float
    temp_num: float


def _check_active_field(
    ql: str,
    mapped_f: str,
    qname: str,
    qline: int,
    kind: str,
    unsupported: list[UnsupportedItem],
    reported_keys: set[tuple[int, str, str]] | None = None,
    *,
    has_exchange: bool,
    has_demag: bool,
    has_static_zeeman: bool,
    has_any_drive: bool,
    dind_num: float,
    dbulk_num: float,
    temp_num: float,
) -> str | None:
    """Validate mapped field against active physics terms and emit B->H / DMI notes."""
    is_snap = kind == "AutoSnapshot"
    if mapped_f == "H_dmi" and dbulk_num != 0.0:
        mapped_f = "H_dmi_bulk"
    if mapped_f.startswith("eden_") and is_snap:
        _record_unsupported(
            unsupported,
            reported_keys,
            UnsupportedItem(
                qline,
                f"AutoSnapshot({qname!r}, ...)",
                "AutoSnapshot",
                "energy density fields (eden_*) are not supported in AutoSnapshot; use AutoSave",
                "unsupported",
            ),
        )
        return None
    if mapped_f in {"H_mel", "H_oe"}:
        _record_unsupported(
            unsupported,
            reported_keys,
            UnsupportedItem(
                qline,
                f"{kind}({qname!r}, ...)",
                kind,
                f"field {qname!r} -> {mapped_f} requires magnetoelastic/Oersted module not emitted by .mx3 importer",
                "unsupported",
            ),
        )
        return None
    if mapped_f in {"H_ex", "eden_ex"} and not has_exchange:
        _record_unsupported(
            unsupported,
            reported_keys,
            UnsupportedItem(
                qline,
                f"{kind}({qname!r}, ...)",
                qname,
                f"{qname} omitted because exchange is disabled in Fullmag",
                "partial",
            ),
        )
        return None
    if mapped_f in {"H_demag", "eden_demag"} and not has_demag:
        _record_unsupported(
            unsupported,
            reported_keys,
            UnsupportedItem(
                qline,
                f"{kind}({qname!r}, ...)",
                qname,
                f"{qname} omitted because demagnetization is disabled in Fullmag",
                "partial",
            ),
        )
        return None
    if mapped_f in {"H_ext", "eden_ext"} and not has_static_zeeman:
        if has_any_drive and not is_snap:
            mapped_f = "H_drive" if mapped_f == "H_ext" else "eden_drive"
            _record_unsupported(
                unsupported,
                reported_keys,
                UnsupportedItem(
                    qline,
                    f"{kind}({qname!r}, ...)",
                    qname,
                    f"regional/time-dependent B_ext maps to {mapped_f} [A/m or J/m^3] instead of H_ext",
                    "partial",
                ),
            )
        else:
            _record_unsupported(
                unsupported,
                reported_keys,
                UnsupportedItem(
                    qline,
                    f"{kind}({qname!r}, ...)",
                    qname,
                    f"{qname} omitted from {kind} because static global Zeeman study.b_ext(...) is not active",
                    "partial",
                ),
            )
            return None
    if mapped_f in {"H_dmi", "H_dmi_bulk"} and dind_num == 0.0 and dbulk_num == 0.0:
        _record_unsupported(
            unsupported,
            reported_keys,
            UnsupportedItem(
                qline,
                f"{kind}({qname!r}, ...)",
                qname,
                f"{qname} omitted because neither Dind nor Dbulk is active",
                "partial",
            ),
        )
        return None
    if mapped_f == "H_therm" and temp_num <= 0.0:
        _record_unsupported(
            unsupported,
            reported_keys,
            UnsupportedItem(
                qline,
                f"{kind}({qname!r}, ...)",
                qname,
                f"{qname} omitted because Temp == 0 (ThermalNoise disabled)",
                "partial",
            ),
        )
        return None

    if ql.startswith("b_") and mapped_f.startswith("H_"):
        _record_unsupported(
            unsupported,
            reported_keys,
            UnsupportedItem(
                qline,
                f"{kind}({qname!r}, ...)",
                qname,
                f"MuMax3 {qname} is output in [T]; Fullmag saves {mapped_f} = B/mu0 in [A/m]",
                "partial",
            ),
        )
    if ql in {"b_exch", "edens_exch"} and (dind_num != 0.0 or dbulk_num != 0.0):
        _record_unsupported(
            unsupported,
            reported_keys,
            UnsupportedItem(
                qline,
                f"{kind}({qname!r}, ...)",
                qname,
                f"MuMax3 {qname} includes DMI contribution; Fullmag separates exchange from H_dmi/eden_dmi",
                "partial",
            ),
        )
    return mapped_f


def _resolve_periodic_field_list(
    entries: list[tuple[str, float, int]] | tuple[tuple[str, float, int], ...],
    kind: str,
    unsupported: list[UnsupportedItem],
    reported_keys: set[tuple[int, str, str]] | None,
    *,
    has_exchange: bool,
    has_demag: bool,
    has_static_zeeman: bool,
    has_any_drive: bool,
    dind_num: float,
    dbulk_num: float,
    temp_num: float,
) -> tuple[tuple[str, float], ...]:
    seen: set[str] = set()
    resolved: list[tuple[str, float]] = []
    invalid_reason = (
        f"snapshot quantity {{qname!r}} is not supported"
        if kind == "AutoSnapshot"
        else f"field quantity {{qname!r}} is not in Fullmag _KNOWN_FIELDS"
    )
    for qname, period, qline in entries:
        ql = qname.lower()
        raw_mapped = _FIELD_SAVE_MAP.get(ql)
        if raw_mapped is None or period <= 0.0:
            _record_unsupported(
                unsupported,
                reported_keys,
                UnsupportedItem(
                    qline,
                    f"{kind}({qname!r}, {period})",
                    kind,
                    invalid_reason.format(qname=qname),
                    "unsupported",
                ),
            )
            continue
        mapped_f = _check_active_field(
            ql,
            raw_mapped,
            qname,
            qline,
            kind,
            unsupported,
            reported_keys,
            has_exchange=has_exchange,
            has_demag=has_demag,
            has_static_zeeman=has_static_zeeman,
            has_any_drive=has_any_drive,
            dind_num=dind_num,
            dbulk_num=dbulk_num,
            temp_num=temp_num,
        )
        if mapped_f is None or mapped_f in seen:
            continue
        seen.add(mapped_f)
        resolved.append((mapped_f, float(period)))
    return tuple(resolved)


def resolve_observable_plan(
    table_autosave_period: float | None,
    table_add: list[tuple[str, int]] | tuple[tuple[str, int], ...],
    auto_saves: list[tuple[str, float, int]] | tuple[tuple[str, float, int], ...],
    auto_snapshots: list[tuple[str, float, int]] | tuple[tuple[str, float, int], ...],
    unsupported: list[UnsupportedItem],
    reported_keys: set[tuple[int, str, str]] | None = None,
    *,
    has_exchange: bool,
    has_demag: bool,
    has_static_zeeman: bool,
    has_any_drive: bool,
    dind_num: float,
    dbulk_num: float,
    temp_num: float,
) -> ResolvedObservablePlan:
    """Resolve active-term-checked Fullmag observables from MuMax3 observable state."""
    table_quantities = ["step", "t", "mx", "my", "mz", "e_total", "max_torque"]
    table_add_exprs: list[str] = []
    for qname, qline in table_add:
        ql = qname.lower()
        if ql == "m":
            if "body.m" not in table_add_exprs:
                table_add_exprs.append("body.m")
        elif ql.startswith("m.comp("):
            comp_idx = ql[7:-1].strip()
            axis = {"0": "x", "1": "y", "2": "z"}.get(comp_idx)
            if axis and f"body.m.{axis}" not in table_add_exprs:
                table_add_exprs.append(f"body.m.{axis}")
        elif ql in _TABLE_SCALAR_MAP:
            mapped = _TABLE_SCALAR_MAP[ql]
            if mapped == "e_ex":
                if not has_exchange:
                    _record_unsupported(
                        unsupported,
                        reported_keys,
                        UnsupportedItem(qline, f"TableAdd({qname!r})", qname, "E_exch skipped because exchange is disabled", "partial"),
                    )
                    continue
                if "e_ex" not in table_quantities:
                    table_quantities.append("e_ex")
                if (dind_num != 0.0 or dbulk_num != 0.0) and "e_dmi" not in table_quantities:
                    table_quantities.append("e_dmi")
                    _record_unsupported(
                        unsupported,
                        reported_keys,
                        UnsupportedItem(
                            qline,
                            "TableAdd(E_exch) with active DMI",
                            qname,
                            "MuMax3 E_exch includes DMI energy; Fullmag separates e_ex and e_dmi (both included)",
                            "partial",
                        ),
                    )
            elif mapped == "e_demag":
                if not has_demag:
                    _record_unsupported(
                        unsupported,
                        reported_keys,
                        UnsupportedItem(qline, f"TableAdd({qname!r})", qname, "E_demag skipped because demag is disabled", "partial"),
                    )
                    continue
                if "e_demag" not in table_quantities:
                    table_quantities.append("e_demag")
            elif mapped == "e_ext":
                if has_static_zeeman:
                    if "e_ext" not in table_quantities:
                        table_quantities.append("e_ext")
                elif has_any_drive:
                    if "e_drive" not in table_quantities:
                        table_quantities.append("e_drive")
                    _record_unsupported(
                        unsupported,
                        reported_keys,
                        UnsupportedItem(
                            qline,
                            "TableAdd(E_Zeeman)",
                            qname,
                            "regional/time-dependent B_ext maps Zeeman energy to 'e_drive' in Fullmag",
                            "partial",
                        ),
                    )
                else:
                    _record_unsupported(
                        unsupported,
                        reported_keys,
                        UnsupportedItem(qline, f"TableAdd({qname!r})", qname, "E_Zeeman skipped because no B_ext field is active", "partial"),
                    )
            elif mapped == "max_torque_T":
                if "max_torque" in table_quantities:
                    idx = table_quantities.index("max_torque")
                    table_quantities[idx] = "max_torque_T"
                elif "max_torque_T" not in table_quantities:
                    table_quantities.append("max_torque_T")
            elif mapped not in table_quantities:
                table_quantities.append(mapped)
        else:
            _record_unsupported(
                unsupported,
                reported_keys,
                UnsupportedItem(
                    qline,
                    f"TableAdd({qname!r})",
                    "TableAdd",
                    f"Fullmag tableadd() only supports body.m[.x/.y/.z] and known global scalar quantities, not {qname!r}",
                    "unsupported",
                ),
            )

    if table_autosave_period is not None and float(table_autosave_period) > 0.0:
        resolved_period: float | None = float(table_autosave_period)
        resolved_quantities = tuple(table_quantities)
    elif table_add_exprs:
        resolved_period = 1e-12
        resolved_quantities = ("step", "t", "mx", "my", "mz", "e_total", "max_torque")
    else:
        resolved_period = None
        resolved_quantities = ()

    saves = _resolve_periodic_field_list(
        auto_saves,
        "AutoSave",
        unsupported,
        reported_keys,
        has_exchange=has_exchange,
        has_demag=has_demag,
        has_static_zeeman=has_static_zeeman,
        has_any_drive=has_any_drive,
        dind_num=dind_num,
        dbulk_num=dbulk_num,
        temp_num=temp_num,
    )
    snapshots = _resolve_periodic_field_list(
        auto_snapshots,
        "AutoSnapshot",
        unsupported,
        reported_keys,
        has_exchange=has_exchange,
        has_demag=has_demag,
        has_static_zeeman=has_static_zeeman,
        has_any_drive=has_any_drive,
        dind_num=dind_num,
        dbulk_num=dbulk_num,
        temp_num=temp_num,
    )
    return ResolvedObservablePlan(
        table_period=resolved_period,
        table_quantities=resolved_quantities,
        table_add_exprs=tuple(table_add_exprs),
        saves=saves,
        snapshots=snapshots,
    )


def _emit_table_config(
    lines: list[str],
    table_cfg: tuple[float, tuple[str, ...], tuple[str, ...]],
) -> None:
    period, quantities, add_exprs = table_cfg
    q_lit = "[" + ", ".join(f'"{q}"' for q in quantities) + "]"
    lines.append(f"study.tableautosave({fmt_float(period)}, quantities={q_lit})")
    for expr_str in add_exprs:
        lines.append(f"study.tableadd({expr_str})")


def _emit_output_call(lines: list[str], kind: str, field_name: str, period: float) -> None:
    lines.append(f'study.{kind}("{field_name}", every={fmt_float(period)})')


def emit_observables(
    lines: list[str],
    state: Mx3ModelState,
    unsupported: list[UnsupportedItem],
    *,
    has_exchange: bool,
    has_demag: bool,
    has_static_zeeman: bool,
    has_any_drive: bool,
    dind_num: float,
    dbulk_num: float,
    temp_num: float,
) -> None:
    """Emit deduplicated, active-term-checked tableautosave, tableadd, save, and snapshot calls."""
    plan = resolve_observable_plan(
        state.table_autosave_period,
        state.table_add,
        state.auto_saves,
        state.auto_snapshots,
        unsupported,
        has_exchange=has_exchange,
        has_demag=has_demag,
        has_static_zeeman=has_static_zeeman,
        has_any_drive=has_any_drive,
        dind_num=dind_num,
        dbulk_num=dbulk_num,
        temp_num=temp_num,
    )
    if plan.table_period is not None:
        _emit_table_config(lines, (plan.table_period, plan.table_quantities, plan.table_add_exprs))
    for field_name, period in plan.saves:
        _emit_output_call(lines, "save", field_name, period)
    for field_name, period in plan.snapshots:
        _emit_output_call(lines, "snapshot", field_name, period)


def sync_stage_observables(
    lines: list[str],
    stage_kind: str,
    params_snapshot: dict[str, Any],
    tracker: ObservableEmitTracker,
    unsupported: list[UnsupportedItem],
    ctx: ObservableContext,
    *,
    has_static_zeeman: bool = False,
    has_any_drive: bool = False,
) -> None:
    """Emit only stage-scoped table/field/snapshot transitions required before one stage."""
    if stage_kind in {"relax", "minimize"}:
        if tracker.table is not None:
            lines.append("study.tableautosave(enabled=False)")
            tracker.table = None
        if tracker.outputs:
            lines.append("study.clear_outputs()")
            tracker.outputs.clear()
        return

    plan = resolve_observable_plan(
        params_snapshot.get("table_autosave_period"),
        params_snapshot.get("table_add", ()),
        params_snapshot.get("auto_saves", ()),
        params_snapshot.get("auto_snapshots", ()),
        unsupported,
        tracker.reported_keys,
        has_exchange=ctx.has_exchange,
        has_demag=bool(params_snapshot.get("enabledemag", True)),
        has_static_zeeman=has_static_zeeman,
        has_any_drive=has_any_drive,
        dind_num=ctx.dind_num,
        dbulk_num=ctx.dbulk_num,
        temp_num=ctx.temp_num,
    )
    desired_table = (
        (plan.table_period, plan.table_quantities, plan.table_add_exprs)
        if plan.table_period is not None
        else None
    )
    if desired_table != tracker.table:
        if desired_table is None:
            lines.append("study.tableautosave(enabled=False)")
        else:
            _emit_table_config(lines, desired_table)
        tracker.table = desired_table

    desired_outputs = [
        *[("save", fname, period) for fname, period in plan.saves],
        *[("snapshot", fname, period) for fname, period in plan.snapshots],
    ]
    if desired_outputs != tracker.outputs:
        is_prefix = len(tracker.outputs) <= len(desired_outputs) and (
            tracker.outputs == desired_outputs[: len(tracker.outputs)]
        )
        if is_prefix:
            for kind, fname, period in desired_outputs[len(tracker.outputs) :]:
                _emit_output_call(lines, kind, fname, period)
        else:
            if tracker.outputs:
                lines.append("study.clear_outputs()")
            for kind, fname, period in desired_outputs:
                _emit_output_call(lines, kind, fname, period)
        tracker.outputs = list(desired_outputs)


def report_unconsumed_observables(
    state: Mx3ModelState,
    tracker: ObservableEmitTracker,
    unsupported: list[UnsupportedItem],
    ctx: ObservableContext,
    *,
    has_demag: bool,
    has_static_zeeman: bool,
    has_any_drive: bool,
) -> None:
    """Validate and document time-based outputs when only Relax/Minimize stages were emitted."""
    plan = resolve_observable_plan(
        state.table_autosave_period,
        state.table_add,
        state.auto_saves,
        state.auto_snapshots,
        unsupported,
        tracker.reported_keys,
        has_exchange=ctx.has_exchange,
        has_demag=has_demag,
        has_static_zeeman=has_static_zeeman,
        has_any_drive=has_any_drive,
        dind_num=ctx.dind_num,
        dbulk_num=ctx.dbulk_num,
        temp_num=ctx.temp_num,
    )
    if plan.table_period is not None or plan.saves or plan.snapshots:
        _record_unsupported(
            unsupported,
            tracker.reported_keys,
            UnsupportedItem(
                0,
                "TableAutoSave/AutoSave/AutoSnapshot",
                "TableAutoSave",
                "time-based TableAutoSave/AutoSave/AutoSnapshot do not apply to Relax()/Minimize() stages without Run()/Steps() (Fullmag relaxation requires every_steps)",
                "partial",
            ),
        )


__all__ = [
    "ObservableContext",
    "ObservableEmitTracker",
    "ResolvedObservablePlan",
    "emit_observables",
    "emit_solver_settings",
    "report_unconsumed_observables",
    "resolve_observable_plan",
    "resolve_relax_step_bounds",
    "sync_stage_observables",
]
