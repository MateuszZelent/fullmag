"""Field drive, SincPulse, PiecewiseLinear, MaskAntenna, ABC, and STT emitters."""

from __future__ import annotations

import keyword
import math
import re

from .interpreter import (
    AbsorbingBoundaryDef,
    FieldAddTerm,
    Mx3ModelState,
    UnsupportedItem,
)
from .values import (
    BinaryTimeExpr,
    CallTimeExpr,
    ConstExpr,
    Mx3Enum,
    Mx3Slice,
    Mx3Vector,
    TimeExpr,
    TimeVarExpr,
    UnaryTimeExpr,
    fmt_float,
    is_time_dependent,
)


def _eval_const_time_expr(expr: TimeExpr) -> float | None:
    """Evaluate a time-independent TimeExpr subtree to float when possible."""
    if isinstance(expr, ConstExpr):
        return float(expr.value)
    if expr.depends_on_t():
        return None
    try:
        val = expr.eval_at(0.0, lambda _: None)
        if isinstance(val, (int, float)) and not isinstance(val, bool):
            return float(val)
    except Exception:
        return None
    return None


def _shift_time_expr(expr: TimeExpr, shift_s: float) -> TimeExpr:
    """Substitute ``t -> (t + shift_s)`` in a symbolic TimeExpr subtree."""
    if shift_s == 0.0:
        return expr
    if isinstance(expr, TimeVarExpr):
        return BinaryTimeExpr("+", TimeVarExpr(), ConstExpr(float(shift_s)))
    if isinstance(expr, UnaryTimeExpr):
        return UnaryTimeExpr(expr.op, _shift_time_expr(expr.operand, shift_s))
    if isinstance(expr, BinaryTimeExpr):
        return BinaryTimeExpr(
            expr.op,
            _shift_time_expr(expr.left, shift_s),
            _shift_time_expr(expr.right, shift_s),
        )
    if isinstance(expr, CallTimeExpr):
        return CallTimeExpr(
            expr.func,
            tuple(_shift_time_expr(a, shift_s) for a in expr.args),
        )
    return expr


def _negate_time_expr_or_scalar(val: Any) -> Any:
    if isinstance(val, TimeExpr):
        if isinstance(val, ConstExpr):
            return -float(val.value)
        if isinstance(val, UnaryTimeExpr) and val.op == "-":
            return val.operand
        return UnaryTimeExpr("-", val)
    return -float(val)


def _negate_mx3_vector(vec: Mx3Vector) -> Mx3Vector:
    return Mx3Vector(
        _negate_time_expr_or_scalar(vec.x),
        _negate_time_expr_or_scalar(vec.y),
        _negate_time_expr_or_scalar(vec.z),
    )


def _match_sinc_pulse(expr: TimeExpr) -> tuple[float, float, float] | None:
    """Match ``amp * sinc(k * (t - t0))`` -> ``(amplitude, cutoff_hz, t0)``."""
    amp = 1.0
    cur: TimeExpr = expr
    while True:
        if isinstance(cur, UnaryTimeExpr) and cur.op == "-":
            amp = -amp
            cur = cur.operand
            continue
        if isinstance(cur, UnaryTimeExpr) and cur.op == "+":
            cur = cur.operand
            continue
        if isinstance(cur, BinaryTimeExpr) and cur.op == "*":
            lc = _eval_const_time_expr(cur.left)
            if lc is not None:
                amp *= lc
                cur = cur.right
                continue
            rc = _eval_const_time_expr(cur.right)
            if rc is not None:
                amp *= rc
                cur = cur.left
                continue
        if isinstance(cur, BinaryTimeExpr) and cur.op == "/":
            rc = _eval_const_time_expr(cur.right)
            if rc is not None and rc != 0.0:
                amp /= rc
                cur = cur.left
                continue
        break
    if not isinstance(cur, CallTimeExpr) or cur.func.lower() != "sinc" or len(cur.args) != 1:
        return None
    k_val, t0 = _extract_linear_t(cur.args[0])
    if k_val is None or k_val <= 0.0 or t0 is None or t0 < 0.0:
        return None
    cutoff_hz = k_val / (2.0 * math.pi)
    return (amp, cutoff_hz, t0)


def _extract_linear_t(expr: TimeExpr) -> tuple[float | None, float | None]:
    """Extract (k, t0) from ``k * (t - t0)`` or ``k * t``."""
    if isinstance(expr, TimeVarExpr):
        return (1.0, 0.0)
    if isinstance(expr, BinaryTimeExpr):
        if expr.op == "*":
            lc = _eval_const_time_expr(expr.left)
            if lc is not None:
                inner_k, inner_t0 = _extract_linear_t(expr.right)
                if inner_k is not None:
                    return (lc * inner_k, inner_t0)
            rc = _eval_const_time_expr(expr.right)
            if rc is not None:
                inner_k, inner_t0 = _extract_linear_t(expr.left)
                if inner_k is not None:
                    return (rc * inner_k, inner_t0)
        if expr.op == "/":
            rc = _eval_const_time_expr(expr.right)
            if rc is not None and rc != 0.0:
                inner_k, inner_t0 = _extract_linear_t(expr.left)
                if inner_k is not None:
                    return (inner_k / rc, inner_t0)
        if expr.op == "-":
            rc = _eval_const_time_expr(expr.right)
            if rc is not None:
                inner_k, inner_t0 = _extract_linear_t(expr.left)
                if inner_k is not None and inner_k != 0.0 and inner_t0 is not None:
                    return (inner_k, inner_t0 + rc / inner_k)
        if expr.op == "+":
            rc = _eval_const_time_expr(expr.right)
            if rc is not None:
                inner_k, inner_t0 = _extract_linear_t(expr.left)
                if inner_k is not None and inner_k != 0.0 and inner_t0 is not None:
                    return (inner_k, inner_t0 - rc / inner_k)
            lc = _eval_const_time_expr(expr.left)
            if lc is not None:
                inner_k, inner_t0 = _extract_linear_t(expr.right)
                if inner_k is not None and inner_k != 0.0 and inner_t0 is not None:
                    return (inner_k, inner_t0 - lc / inner_k)
    return (None, None)


def _emit_uniform_mask_antenna(
    lines: list[str],
    drive_id: str,
    vec: tuple[float, float, float],
    world_size: tuple[float, float, float],
    *,
    target_expr: str = '"global"',
    stage_activate: bool = True,
    time_origin: str = "stage_local",
) -> str:
    lx, ly, lz = world_size
    ant_var = f"_{drive_id}_ant"
    lines.append(
        f"def _{drive_id}_mask(x, y, z, bx={fmt_float(vec[0])}, by={fmt_float(vec[1])}, bz={fmt_float(vec[2])}):"
    )
    lines.append("    return (bx, by, bz)")
    lines.append(
        f"{ant_var} = study.add_simpleantenna.arbitrary_mask(\n"
        f"    {target_expr},\n"
        f"    shape=fm.Box(({fmt_float(lx)}, {fmt_float(ly)}, {fmt_float(lz)})),\n"
        f"    time_origin={time_origin!r},\n"
        f'    id="{drive_id}",\n'
        f'    name="{drive_id}",\n'
        f")"
    )
    lines.append(
        f"{ant_var}.add(fm.mask(_{drive_id}_mask, bx={fmt_float(vec[0])}, by={fmt_float(vec[1])}, bz={fmt_float(vec[2])}), name=\"uniform\")"
    )
    if stage_activate:
        lines.append(f"study.stages.add_field_drive({ant_var})")
    else:
        lines.append(f"study.field_drives.add({ant_var})")
    return ant_var


def _emit_b_ext_vector_drive(
    lines: list[str],
    drive_id: str,
    b_val: Mx3Vector,
    world_size: tuple[float, float, float],
    state: Mx3ModelState,
    unsupported: list[UnsupportedItem],
    *,
    stage_activate: bool = False,
    target_expr: str = '"global"',
    target_region_id: str | None = None,
    time_origin: str = "absolute",
    time_shift: float = 0.0,
    line_num: int = 0,
) -> list[str]:
    """Emit static study.b_ext, SincPulse RegionalFieldDrive, or MaskAntenna; return active drive IDs."""
    emitted_ids: list[str] = []
    if not is_time_dependent(b_val):
        tup = b_val.as_float_tuple()
        if tup is not None and (tup[0] != 0.0 or tup[1] != 0.0 or tup[2] != 0.0):
            if target_expr == '"global"' and not stage_activate:
                lines.append(
                    f"study.b_ext({fmt_float(tup[0])}, {fmt_float(tup[1])}, {fmt_float(tup[2])})"
                )
                return []
            _emit_uniform_mask_antenna(
                lines,
                drive_id,
                tup,
                world_size,
                target_expr=target_expr,
                stage_activate=stage_activate,
                time_origin=time_origin,
            )
            return [drive_id]
        return []

    comps = (b_val.x, b_val.y, b_val.z)
    static_dc = [0.0, 0.0, 0.0]
    sinc_comps: list[tuple[int, float, float, float]] = []
    datafile_comps: list[tuple[int, str, float]] = []
    analytic_comps: list[tuple[int, TimeExpr]] = []

    for idx, comp in enumerate(comps):
        if isinstance(comp, TimeExpr) and comp.depends_on_t():
            sinc_match = _match_sinc_pulse(comp)
            if sinc_match is not None and (sinc_match[2] - time_shift) >= 0.0:
                amp, cutoff_hz, t0 = sinc_match
                if amp != 0.0:
                    sinc_comps.append((idx, amp, cutoff_hz, t0 - time_shift))
            elif isinstance(comp, CallTimeExpr) and comp.func.startswith("__datafile_"):
                datafile_comps.append((idx, comp.func, 1.0))
            elif (
                isinstance(comp, UnaryTimeExpr)
                and comp.op == "-"
                and isinstance(comp.operand, CallTimeExpr)
                and comp.operand.func.startswith("__datafile_")
            ):
                datafile_comps.append((idx, comp.operand.func, -1.0))
            else:
                analytic_comps.append((idx, _shift_time_expr(comp, time_shift)))
        else:
            static_dc[idx] = float(comp.value if isinstance(comp, ConstExpr) else comp)

    if any(v != 0.0 for v in static_dc):
        if target_expr == '"global"' and not stage_activate:
            lines.append(
                f"study.b_ext({fmt_float(static_dc[0])}, {fmt_float(static_dc[1])}, {fmt_float(static_dc[2])})"
            )
        else:
            dc_id = f"{drive_id}_dc"
            _emit_uniform_mask_antenna(
                lines,
                dc_id,
                (static_dc[0], static_dc[1], static_dc[2]),
                world_size,
                target_expr=target_expr,
                stage_activate=stage_activate,
                time_origin=time_origin,
            )
            emitted_ids.append(dc_id)

    field_target_code = (
        "fm.FieldTarget.global_domain()"
        if target_region_id is None
        else f'fm.FieldTarget.region("body", {target_region_id!r})'
    )

    for idx, amp, cutoff_hz, t0 in sinc_comps:
        direction = [0.0, 0.0, 0.0]
        direction[idx] = 1.0 if amp >= 0 else -1.0
        sinc_id = f"{drive_id}_sinc_{idx}"
        drv_var = f"_{sinc_id}"
        lines.append(
            f"{drv_var} = fm.RegionalFieldDrive(\n"
            f'    id="{sinc_id}",\n'
            f'    name="{sinc_id}",\n'
            f"    target={field_target_code},\n"
            f"    amplitude_B_T={fmt_float(abs(amp))},\n"
            f"    direction=({direction[0]}, {direction[1]}, {direction[2]}),\n"
            f"    spatial_profile=fm.UniformFieldProfile(),\n"
            f"    waveform=fm.SincPulse(cutoff_hz={fmt_float(cutoff_hz)}, t0={fmt_float(t0)}),\n"
            f"    time_origin={time_origin!r},\n"
            f")"
        )
        if stage_activate:
            lines.append(f"study.stages.add_field_drive({drv_var})")
        else:
            lines.append(f"study.field_drives.add({drv_var})")
        emitted_ids.append(sinc_id)

    for idx, df_id, sign_dir in datafile_comps:
        meta = state.datafiles.get(df_id, {})
        method = str(meta.get("method", "linear")).lower()
        pts = [(float(px) - time_shift, float(py)) for px, py in meta.get("points", [])]
        if method == "linear" and len(pts) >= 2:
            direction = [0.0, 0.0, 0.0]
            direction[idx] = sign_dir
            pwl_id = f"{drive_id}_pwl_{idx}"
            drv_var = f"_{pwl_id}"
            pts_lit = "[" + ", ".join(f"({fmt_float(px)}, {fmt_float(py)})" for px, py in pts) + "]"
            lines.append(
                f"{drv_var} = fm.RegionalFieldDrive(\n"
                f'    id="{pwl_id}",\n'
                f'    name="{pwl_id}",\n'
                f"    target={field_target_code},\n"
                f"    amplitude_B_T=1.0,\n"
                f"    direction=({direction[0]}, {direction[1]}, {direction[2]}),\n"
                f"    spatial_profile=fm.UniformFieldProfile(),\n"
                f"    waveform=fm.PiecewiseLinear({pts_lit}),\n"
                f"    time_origin={time_origin!r},\n"
                f")"
            )
            if stage_activate:
                lines.append(f"study.stages.add_field_drive({drv_var})")
            else:
                lines.append(f"study.field_drives.add({drv_var})")
            emitted_ids.append(pwl_id)
        else:
            unsupported.append(
                UnsupportedItem(
                    line_num,
                    f"FunctionFromDatafile(..., {method!r})",
                    "FunctionFromDatafile",
                    f"interpolation method {method!r} (or missing CSV data) cannot be lowered directly to PiecewiseLinear",
                    "partial",
                )
            )

    if analytic_comps:
        lx, ly, lz = world_size
        ant_var = f"_{drive_id}_ant"
        compatible_terms: list[tuple[int, str]] = []
        for idx, tex in analytic_comps:
            err = tex.mask_compatibility_error()
            if err is not None:
                unsupported.append(
                    UnsupportedItem(
                        line_num,
                        f"B_ext[{idx}] = {tex.to_python_expr()}",
                        "B_ext",
                        f"time expression unsupported by fm.time transpiler: {err}",
                        "partial",
                    )
                )
            else:
                compatible_terms.append((idx, tex.to_python_expr("t", for_mask_transpiler=True)))
        if compatible_terms:
            lines.append(
                f"{ant_var} = study.add_simpleantenna.arbitrary_mask(\n"
                f"    {target_expr},\n"
                f"    shape=fm.Box(({fmt_float(lx)}, {fmt_float(ly)}, {fmt_float(lz)})),\n"
                f"    time_origin={time_origin!r},\n"
                f'    id="{drive_id}",\n'
                f'    name="{drive_id}",\n'
                f")"
            )
            for idx, expr_src in compatible_terms:
                vec_lit = ["0.0", "0.0", "0.0"]
                vec_lit[idx] = "1.0"
                lines.append(f"def _{drive_id}_mask_{idx}(x, y, z):")
                lines.append(f"    return ({vec_lit[0]}, {vec_lit[1]}, {vec_lit[2]})")
                lines.append(f"def _{drive_id}_time_{idx}(t):")
                lines.append(f"    return {expr_src}")
                lines.append(
                    f'{ant_var}.add(fm.mask(_{drive_id}_mask_{idx}), fm.time(_{drive_id}_time_{idx}), name="comp_{idx}")'
                )
            if stage_activate:
                lines.append(f"study.stages.add_field_drive({ant_var})")
            else:
                lines.append(f"study.field_drives.add({ant_var})")
            emitted_ids.append(drive_id)
    return emitted_ids


def _emit_b_ext_add_terms(
    lines: list[str],
    terms: list[FieldAddTerm],
    world_size: tuple[float, float, float],
    cell_size: tuple[float, float, float],
    grid_size: tuple[int, int, int],
    state: Mx3ModelState,
    unsupported: list[UnsupportedItem],
) -> None:
    if not terms:
        return
    lx, ly, lz = world_size
    cx, cy, cz = cell_size
    ant_var = "_b_ext_add_ant"
    emitted_terms = 0
    pending_lines: list[str] = [
        f"{ant_var} = study.add_simpleantenna.arbitrary_mask(\n"
        f'    "global",\n'
        f"    shape=fm.Box(({fmt_float(lx)}, {fmt_float(ly)}, {fmt_float(lz)})),\n"
        f'    time_origin="absolute",\n'
        f'    name="b_ext_add_terms",\n'
        f")"
    ]

    for idx, term in enumerate(terms):
        if emitted_terms >= 8:
            unsupported.append(
                UnsupportedItem(
                    term.line,
                    "B_ext.Add(...)",
                    "B_ext.Add",
                    "Fullmag MaskAntenna supports at most 8 terms per antenna",
                    "partial",
                )
            )
            continue
        if not isinstance(term.mask, Mx3Slice):
            unsupported.append(
                UnsupportedItem(
                    term.line,
                    "B_ext.Add(<non-slice>, ...)",
                    "B_ext.Add",
                    "only DataSlice / VectorMask masks are supported in B_ext.Add translation",
                    "unsupported",
                )
            )
            continue
        if term.mask.load_path is not None:
            unsupported.append(
                UnsupportedItem(
                    term.line,
                    f"B_ext.Add(LoadFile({term.mask.load_path!r}), ...)",
                    "B_ext.Add",
                    "external OVF field mask must be loaded/converted to VectorMask externally",
                    "partial",
                )
            )
            continue
        if getattr(term.mask, "_sparse_overflow", False):
            unsupported.append(
                UnsupportedItem(
                    term.line,
                    "B_ext.Add(mask, ...)",
                    "B_ext.Add",
                    "mask exceeded sparse entry capacity and dropped values; cannot emit faithfully",
                    "unsupported",
                )
            )
            state.blockers.append("B_ext.Add mask exceeded sparse capacity")
            continue

        time_fn_expr = "None"
        mult = term.multiplier
        if isinstance(mult, TimeExpr):
            if mult.depends_on_t():
                live_vars: dict[str, float] = {}
                for vname in sorted(mult.referenced_vars()):
                    vval = state.final_env.get(vname, state.globals_map.get(vname))
                    if isinstance(vval, (int, float)) and not isinstance(vval, bool):
                        live_vars[vname] = float(vval)
                var_map: dict[str, str] = {}
                used_py_names: set[str] = {"t", "math"}
                for vname in sorted(live_vars):
                    cand = vname if (vname.isidentifier() and not keyword.iskeyword(vname) and vname not in used_py_names) else f"_mx3_{re.sub(r'[^0-9A-Za-z_]', '_', vname)}"
                    while cand in used_py_names or keyword.iskeyword(cand):
                        cand = f"{cand}_v"
                    var_map[vname] = cand
                    used_py_names.add(cand)
                err = mult.mask_compatibility_error(frozenset(live_vars), var_map=var_map)
                if err is not None:
                    unsupported.append(
                        UnsupportedItem(
                            term.line,
                            "B_ext.Add(mask, <time_expr>)",
                            "B_ext.Add",
                            f"multiplier unsupported by fm.time transpiler: {err}",
                            "partial",
                        )
                    )
                    continue
                py_body = mult.to_python_expr(
                    "t",
                    for_mask_transpiler=True,
                    allowed_vars=frozenset(live_vars),
                    var_map=var_map,
                )
                sig_params = ", ".join(["t"] + [f"{var_map[k]}={fmt_float(v)}" for k, v in live_vars.items()])
                call_kwargs = "".join(f", {var_map[k]}={fmt_float(v)}" for k, v in live_vars.items())
                pending_lines.append(f"def _b_add_time_{idx}({sig_params}):")
                pending_lines.append(f"    return {py_body}")
                time_fn_expr = f"fm.time(_b_add_time_{idx}{call_kwargs})"
            else:
                mult = mult.eval_at(
                    state.current_time_s,
                    lambda k: state.final_env.get(k.lower(), state.globals_map.get(k.lower())),
                )
        scale_val = 1.0
        if not isinstance(mult, TimeExpr):
            scale_val = float(mult)

        entries, truncated = term.mask.non_zero_vector_entries()
        if truncated:
            unsupported.append(
                UnsupportedItem(
                    term.line,
                    "B_ext.Add(mask, ...)",
                    "B_ext.Add",
                    "VectorMask exceeds 262,144 non-zero entries for inline script emission",
                    "partial",
                )
            )
            continue

        vm_var = f"_vm_b_ext_{idx}"
        mx, my, mz = term.mask.size
        gx, gy, gz = grid_size
        if mx <= 0 or my <= 0 or mz <= 0:
            unsupported.append(
                UnsupportedItem(
                    term.line,
                    "B_ext.Add(mask, ...)",
                    "B_ext.Add",
                    f"VectorMask has invalid zero/negative shape {(mx, my, mz)}",
                    "unsupported",
                )
            )
            continue
        if (mx, my, mz) != (gx, gy, gz):
            mcx, mcy, mcz = lx / mx, ly / my, lz / mz
            ox, oy, oz = -0.5 * lx, -0.5 * ly, -0.5 * lz
            pending_lines.append(
                f"{vm_var} = study.new_vector_mask("
                f"size=({mx}, {my}, {mz}), "
                f"cell=({fmt_float(mcx)}, {fmt_float(mcy)}, {fmt_float(mcz)}), "
                f"origin=({fmt_float(ox)}, {fmt_float(oy)}, {fmt_float(oz)}))"
            )
        else:
            pending_lines.append(
                f"{vm_var} = study.new_vector_mask(size=({mx}, {my}, {mz}), cell=({fmt_float(cx)}, {fmt_float(cy)}, {fmt_float(cz)}))"
            )
        if entries:
            chunk = [
                f"({ix}, {iy}, {iz}, ({fmt_float(vx * scale_val)}, {fmt_float(vy * scale_val)}, {fmt_float(vz * scale_val)}))"
                for ix, iy, iz, (vx, vy, vz) in entries
            ]
            pending_lines.append(f"_vm_entries_{idx} = [" + ", ".join(chunk) + "]")
            pending_lines.append(f"for _ix, _iy, _iz, _vec in _vm_entries_{idx}:")
            pending_lines.append(f"    {vm_var}.set_vector(_ix, _iy, _iz, _vec)")
        pending_lines.append(f'{ant_var}.add({vm_var}, {time_fn_expr}, name="term_{idx}")')
        emitted_terms += 1

    if emitted_terms > 0:
        lines.extend(pending_lines)
        lines.append(f"study.field_drives.add({ant_var})")


def _emit_absorbing_boundary(
    lines: list[str], abc: AbsorbingBoundaryDef, unsupported: list[UnsupportedItem]
) -> None:
    dir_map = {
        "x": '("x-", "x+")',
        "y": '("y-", "y+")',
        "z": '("z-", "z+")',
        "xy": '("x-", "x+", "y-", "y+")',
        "xz": '("x-", "x+", "z-", "z+")',
        "yz": '("y-", "y+", "z-", "z+")',
        "x-": '("x-",)',
        "x+": '("x+",)',
        "y-": '("y-",)',
        "y+": '("y+",)',
        "z-": '("z-",)',
        "z+": '("z+",)',
    }
    faces_expr = dir_map.get(abc.direction.lower())
    prof = abc.profile.lower()
    if prof == "power" and abc.param == 2.0:
        prof = "quadratic"
    if faces_expr is None or prof not in {"linear", "quadratic", "smootherstep", "logarithmic", "tanh"}:
        unsupported.append(
            UnsupportedItem(
                abc.line,
                f"{abc.kind}(..., direction={abc.direction!r}, profile={abc.profile!r})",
                abc.kind,
                "absorbing boundary direction/profile has no direct Fullmag preset",
                "partial",
            )
        )
        return
    ramp_arg = f", ramp_width={fmt_float(abc.ramp_width_m)}" if abc.ramp_width_m is not None else ""
    lines.append(
        f"body.alpha.absorbing_boundary("
        f"total_width={fmt_float(abc.width_m)}{ramp_arg}, "
        f"max_damping={fmt_float(abc.max_alpha)}, "
        f"faces={faces_expr}, "
        f'profile="{prof}")'
    )


def _emit_spin_torque(
    lines: list[str],
    state: Mx3ModelState,
    world_size: tuple[float, float, float] | None,
    grid_size: tuple[int, int, int] | None,
    unsupported: list[UnsupportedItem],
    *,
    params_map: dict[str, Any] | None = None,
    blockers: list[str] | None = None,
) -> None:
    g = params_map if params_map is not None else state.globals_map
    j_val = g.get("j", Mx3Vector(0.0, 0.0, 0.0))
    if isinstance(j_val, Mx3Vector) and j_val.depends_on_t():
        unsupported.append(
            UnsupportedItem(
                0,
                "J = vector(<time_expr>)",
                "J",
                "time-dependent J(t) expression requires explicit TimeExpression / CurrentTransport",
                "partial",
            )
        )
        return
    j_tup = j_val.as_float_tuple() if isinstance(j_val, Mx3Vector) else (0.0, 0.0, 0.0)
    if j_tup is None or (j_tup[0] == 0.0 and j_tup[1] == 0.0 and j_tup[2] == 0.0):
        return

    pol = float(g.get("pol", 1.0)) if not isinstance(g.get("pol"), TimeExpr) else 1.0
    if pol == 0.0:
        unsupported.append(
            UnsupportedItem(
                0,
                "Pol = 0",
                "Pol",
                "Pol = 0 disables spin-transfer torque in MuMax3; Fullmag ZhangLiSTT/SlonczewskiSTT require 0 < degree <= 1",
                "partial",
            )
        )
        return
    if pol < 0.0 or pol > 1.0:
        unsupported.append(
            UnsupportedItem(
                0,
                f"Pol = {pol}",
                "Pol",
                "Fullmag ZhangLiSTT and SlonczewskiSTT require 0 < degree <= 1",
                "unsupported",
            )
        )
        return

    fl_val = g.get("fixedlayer", Mx3Vector(0.0, 0.0, 0.0))
    fl_tup = fl_val.as_float_tuple() if isinstance(fl_val, Mx3Vector) else (0.0, 0.0, 0.0)
    has_fixed_layer = fl_tup is not None and (fl_tup[0] != 0.0 or fl_tup[1] != 0.0 or fl_tup[2] != 0.0)
    slonczewski_active = (
        has_fixed_layer
        and (not bool(g.get("disableslonczewskitorque", False)))
        and (j_tup[2] != 0.0)
    )
    nx, ny, nz = grid_size or (1, 1, 1)
    zhangli_nonzero = (not bool(g.get("disablezhanglitorque", False))) and (
        (j_tup[0] != 0.0 and nx > 1)
        or (j_tup[1] != 0.0 and ny > 1)
        or (j_tup[2] != 0.0 and nz > 1)
    )
    xi = float(g.get("xi", 0.0)) if not isinstance(g.get("xi"), TimeExpr) else 0.0

    if slonczewski_active and zhangli_nonzero:
        msg = "simultaneous non-zero Zhang-Li and Slonczewski STT exceeds Fullmag's single spin_torque_modules limit"
        unsupported.append(
            UnsupportedItem(
                0,
                "J + FixedLayer (Zhang-Li + Slonczewski)",
                "J",
                msg,
                "unsupported",
            )
        )
        if blockers is not None:
            blockers.append(msg)
        else:
            state.blockers.append(msg)
        return

    if zhangli_nonzero:
        gammall = float(g.get("gammall", 1.7595e11)) if not isinstance(g.get("gammall"), TimeExpr) else 1.7595e11
        if abs(gammall - 1.7595e11) / 1.7595e11 > 1e-6:
            unsupported.append(
                UnsupportedItem(
                    0,
                    f"GammaLL = {gammall} with ZhangLiSTT",
                    "GammaLL",
                    "MuMax3 Zhang-Li scales by GammaLL/1.7595e11 whereas Fullmag Zhang-Li is independent of GammaLL",
                    "partial",
                )
            )
        lines.append(
            "study.spin_torque(\n"
            "    fm.ZhangLiSTT(\n"
            f"        current_density=({fmt_float(j_tup[0])}, {fmt_float(j_tup[1])}, {fmt_float(j_tup[2])}),\n"
            f"        degree={fmt_float(pol)},\n"
            f"        xi={fmt_float(xi)},\n"
            '        id="stt_zhang_li",\n'
            '        target=fm.RegionRef("body"),\n'
            "        lande_g=2.0,\n"
            '        operator_version="zl_mumax3_central_v1",\n'
            "    )\n"
            ")"
        )

    if slonczewski_active:
        lam = float(g.get("lambda", 1.0)) if not isinstance(g.get("lambda"), TimeExpr) else 1.0
        eps_p = float(g.get("epsilonprime", 0.0)) if not isinstance(g.get("epsilonprime"), TimeExpr) else 0.0
        flt = float(g.get("freelayerthickness", 0.0)) if not isinstance(g.get("freelayerthickness"), TimeExpr) else 0.0
        pos_enum = g.get("fixedlayerposition")
        pos_val = pos_enum.value if isinstance(pos_enum, Mx3Enum) else int(pos_enum or 1)
        pos_str = "bottom" if pos_val == 2 else "top"
        if lam < 1.0:
            unsupported.append(
                UnsupportedItem(0, f"Lambda = {lam}", "Lambda", "Fullmag SlonczewskiSTT requires lambda_asymmetry >= 1.0", "unsupported")
            )
            return
        resolved_flt = flt if flt > 0.0 else (world_size[2] if world_size and world_size[2] > 0.0 else 0.0)
        if resolved_flt <= 0.0:
            unsupported.append(
                UnsupportedItem(
                    0,
                    "FreeLayerThickness = 0",
                    "FreeLayerThickness",
                    "canonical Fullmag SlonczewskiSTT requires positive free_layer_thickness_m or mesh thickness",
                    "unsupported",
                )
            )
            return
        # MuMax3 FIXEDLAYER_TOP (+1) gives dmz/dt > 0 for m=+x, p=+z, Jz>0;
        # Fullmag signed_normal_current = dot(J, stack_normal) requires stack_z = -1 for top, +1 for bottom.
        stack_z = 1.0 if pos_str == "bottom" else -1.0
        lines.append(
            "study.spin_torque(\n"
            "    fm.SlonczewskiSTT(\n"
            f"        current_density=({fmt_float(j_tup[0])}, {fmt_float(j_tup[1])}, {fmt_float(j_tup[2])}),\n"
            f"        spin_polarization=({fmt_float(fl_tup[0])}, {fmt_float(fl_tup[1])}, {fmt_float(fl_tup[2])}),\n"
            f"        degree={fmt_float(pol)},\n"
            f"        lambda_asymmetry={fmt_float(lam)},\n"
            f"        epsilon_prime={fmt_float(eps_p)},\n"
            f"        free_layer_thickness_m={fmt_float(resolved_flt)},\n"
            '        id="stt_slonczewski",\n'
            '        target=fm.RegionRef("body"),\n'
            f"        stack_normal=(0.0, 0.0, {fmt_float(stack_z)}),\n"
            "    )\n"
            ")"
        )
