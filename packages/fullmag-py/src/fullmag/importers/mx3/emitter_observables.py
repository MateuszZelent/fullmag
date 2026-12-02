"""Solver configuration and observable output emitters for MuMax3 translation."""

from __future__ import annotations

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


def _check_active_field(
    ql: str,
    mapped_f: str,
    qname: str,
    qline: int,
    kind: str,
    unsupported: list[UnsupportedItem],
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
        unsupported.append(
            UnsupportedItem(
                qline,
                f"AutoSnapshot({qname!r}, ...)",
                "AutoSnapshot",
                "energy density fields (eden_*) are not supported in AutoSnapshot; use AutoSave",
                "unsupported",
            )
        )
        return None
    if mapped_f in {"H_mel", "H_oe"}:
        unsupported.append(
            UnsupportedItem(
                qline,
                f"{kind}({qname!r}, ...)",
                kind,
                f"field {qname!r} -> {mapped_f} requires magnetoelastic/Oersted module not emitted by .mx3 importer",
                "unsupported",
            )
        )
        return None
    if mapped_f in {"H_ex", "eden_ex"} and not has_exchange:
        unsupported.append(
            UnsupportedItem(
                qline,
                f"{kind}({qname!r}, ...)",
                qname,
                f"{qname} omitted because exchange is disabled in Fullmag",
                "partial",
            )
        )
        return None
    if mapped_f in {"H_demag", "eden_demag"} and not has_demag:
        unsupported.append(
            UnsupportedItem(
                qline,
                f"{kind}({qname!r}, ...)",
                qname,
                f"{qname} omitted because demagnetization is disabled in Fullmag",
                "partial",
            )
        )
        return None
    if mapped_f in {"H_ext", "eden_ext"} and not has_static_zeeman:
        if has_any_drive and not is_snap:
            mapped_f = "H_drive" if mapped_f == "H_ext" else "eden_drive"
            unsupported.append(
                UnsupportedItem(
                    qline,
                    f"{kind}({qname!r}, ...)",
                    qname,
                    f"regional/time-dependent B_ext maps to {mapped_f} [A/m or J/m^3] instead of H_ext",
                    "partial",
                )
            )
        else:
            unsupported.append(
                UnsupportedItem(
                    qline,
                    f"{kind}({qname!r}, ...)",
                    qname,
                    f"{qname} omitted from {kind} because static global Zeeman study.b_ext(...) is not active",
                    "partial",
                )
            )
            return None
    if mapped_f in {"H_dmi", "H_dmi_bulk"} and dind_num == 0.0 and dbulk_num == 0.0:
        unsupported.append(
            UnsupportedItem(
                qline,
                f"{kind}({qname!r}, ...)",
                qname,
                f"{qname} omitted because neither Dind nor Dbulk is active",
                "partial",
            )
        )
        return None
    if mapped_f == "H_therm" and temp_num <= 0.0:
        unsupported.append(
            UnsupportedItem(
                qline,
                f"{kind}({qname!r}, ...)",
                qname,
                f"{qname} omitted because Temp == 0 (ThermalNoise disabled)",
                "partial",
            )
        )
        return None

    if ql.startswith("b_") and mapped_f.startswith("H_"):
        unsupported.append(
            UnsupportedItem(
                qline,
                f"{kind}({qname!r}, ...)",
                qname,
                f"MuMax3 {qname} is output in [T]; Fullmag saves {mapped_f} = B/mu0 in [A/m]",
                "partial",
            )
        )
    if ql in {"b_exch", "edens_exch"} and (dind_num != 0.0 or dbulk_num != 0.0):
        unsupported.append(
            UnsupportedItem(
                qline,
                f"{kind}({qname!r}, ...)",
                qname,
                f"MuMax3 {qname} includes DMI contribution; Fullmag separates exchange from H_dmi/eden_dmi",
                "partial",
            )
        )
    return mapped_f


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
    table_quantities = ["step", "t", "mx", "my", "mz", "e_total", "max_torque"]
    table_add_exprs: list[str] = []
    for qname, qline in state.table_add:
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
                    unsupported.append(
                        UnsupportedItem(qline, f"TableAdd({qname!r})", qname, "E_exch skipped because exchange is disabled", "partial")
                    )
                    continue
                if "e_ex" not in table_quantities:
                    table_quantities.append("e_ex")
                if (dind_num != 0.0 or dbulk_num != 0.0) and "e_dmi" not in table_quantities:
                    table_quantities.append("e_dmi")
                    unsupported.append(
                        UnsupportedItem(
                            qline,
                            "TableAdd(E_exch) with active DMI",
                            qname,
                            "MuMax3 E_exch includes DMI energy; Fullmag separates e_ex and e_dmi (both included)",
                            "partial",
                        )
                    )
            elif mapped == "e_demag":
                if not has_demag:
                    unsupported.append(
                        UnsupportedItem(qline, f"TableAdd({qname!r})", qname, "E_demag skipped because demag is disabled", "partial")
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
                    unsupported.append(
                        UnsupportedItem(
                            qline,
                            "TableAdd(E_Zeeman)",
                            qname,
                            "regional/time-dependent B_ext maps Zeeman energy to 'e_drive' in Fullmag",
                            "partial",
                        )
                    )
                else:
                    unsupported.append(
                        UnsupportedItem(qline, f"TableAdd({qname!r})", qname, "E_Zeeman skipped because no B_ext field is active", "partial")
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
            unsupported.append(
                UnsupportedItem(
                    qline,
                    f"TableAdd({qname!r})",
                    "TableAdd",
                    f"Fullmag tableadd() only supports body.m[.x/.y/.z] and known global scalar quantities, not {qname!r}",
                    "unsupported",
                )
            )

    if state.table_autosave_period is not None and state.table_autosave_period > 0.0:
        q_lit = "[" + ", ".join(f'"{q}"' for q in table_quantities) + "]"
        lines.append(f"study.tableautosave({fmt_float(state.table_autosave_period)}, quantities={q_lit})")
        for expr_str in table_add_exprs:
            lines.append(f"study.tableadd({expr_str})")
    elif table_add_exprs:
        lines.append('study.tableautosave(1e-12, quantities=["step", "t", "mx", "my", "mz", "e_total", "max_torque"])')
        for expr_str in table_add_exprs:
            lines.append(f"study.tableadd({expr_str})")

    seen_saves: set[str] = set()
    for qname, period, qline in state.auto_saves:
        ql = qname.lower()
        raw_mapped = _FIELD_SAVE_MAP.get(ql)
        if raw_mapped is None or period <= 0.0:
            unsupported.append(
                UnsupportedItem(qline, f"AutoSave({qname!r}, {period})", "AutoSave", f"field quantity {qname!r} is not in Fullmag _KNOWN_FIELDS", "unsupported")
            )
            continue
        mapped_f = _check_active_field(
            ql,
            raw_mapped,
            qname,
            qline,
            "AutoSave",
            unsupported,
            has_exchange=has_exchange,
            has_demag=has_demag,
            has_static_zeeman=has_static_zeeman,
            has_any_drive=has_any_drive,
            dind_num=dind_num,
            dbulk_num=dbulk_num,
            temp_num=temp_num,
        )
        if mapped_f is None or mapped_f in seen_saves:
            continue
        seen_saves.add(mapped_f)
        lines.append(f'study.save("{mapped_f}", every={fmt_float(period)})')

    seen_snaps: set[str] = set()
    for qname, period, qline in state.auto_snapshots:
        ql = qname.lower()
        raw_mapped = _FIELD_SAVE_MAP.get(ql)
        if raw_mapped is None or period <= 0.0:
            unsupported.append(
                UnsupportedItem(qline, f"AutoSnapshot({qname!r}, {period})", "AutoSnapshot", f"snapshot quantity {qname!r} is not supported", "unsupported")
            )
            continue
        mapped_f = _check_active_field(
            ql,
            raw_mapped,
            qname,
            qline,
            "AutoSnapshot",
            unsupported,
            has_exchange=has_exchange,
            has_demag=has_demag,
            has_static_zeeman=has_static_zeeman,
            has_any_drive=has_any_drive,
            dind_num=dind_num,
            dbulk_num=dbulk_num,
            temp_num=temp_num,
        )
        if mapped_f is None or mapped_f in seen_snaps:
            continue
        seen_snaps.add(mapped_f)
        lines.append(f'study.snapshot("{mapped_f}", every={fmt_float(period)})')


__all__ = ["emit_observables", "emit_solver_settings"]
