"""Canonical Fullmag Python DSL emitter from interpreted Mx3ModelState."""

from __future__ import annotations

import ast
from dataclasses import dataclass
import json
import re
from typing import Any

from .emitter_drives import (
    _emit_absorbing_boundary,
    _emit_b_ext_add_terms,
    _emit_b_ext_vector_drive,
    _emit_spin_torque,
    _emit_uniform_mask_antenna,
)
from .emitter_shapes import (
    _EMPTY_SHAPE,
    _emit_regions_and_couplings,
    _emit_shape_expr,
    _emit_texture_expr,
)
from .interpreter import Mx3ModelState, UnsupportedItem
from .values import Mx3Config, Mx3Vector, TimeExpr, fmt_float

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

_SOLVER_ID_MAP: dict[int, str] = {
    0: "auto",
    2: "heun",
    3: "rk23",
    4: "rk4",
    5: "rk45",
}

_SOLVER_STAGE_KINDS = frozenset(
    {"relax", "minimize", "run", "steps", "run_while", "run_without_precession"}
)

_COMMENT_CTRL_RE = re.compile(r"[\r\n\x00\x85\u2028\u2029]+")


def _sanitize_comment_text(value: Any) -> str:
    """Collapse newlines/control chars so emitted comments stay single-line comments."""
    return _COMMENT_CTRL_RE.sub(" ", str(value)).strip()


@dataclass
class Mx3TranslationResult:
    """Structured translation output combining Fullmag script and diagnostics."""

    script: str
    ast_valid: bool
    runnable: bool
    blockers: list[str]
    supported: list[str]
    unsupported: list[dict[str, Any]]
    harness: list[str]
    symbols_used: list[str]
    unknown_symbols: list[str]
    warnings: list[str]
    coverage_summary: dict[str, Any]

    def to_dict(self) -> dict[str, Any]:
        return {
            "script": self.script,
            "ast_valid": self.ast_valid,
            "runnable": self.runnable,
            "blockers": list(self.blockers),
            "supported": list(self.supported),
            "unsupported": list(self.unsupported),
            "harness": list(self.harness),
            "symbols_used": list(self.symbols_used),
            "unknown_symbols": list(self.unknown_symbols),
            "warnings": list(self.warnings),
            "coverage_summary": dict(self.coverage_summary),
        }

    def to_json(self, indent: int = 2) -> str:
        return json.dumps(self.to_dict(), indent=indent)


def _b_val_key(bv: Any) -> tuple[Any, ...]:
    if isinstance(bv, Mx3Vector):
        return tuple(
            ("expr", c.to_python_expr())
            if isinstance(c, TimeExpr)
            else ("num", float(c))
            for c in (bv.x, bv.y, bv.z)
        )
    if isinstance(bv, (tuple, list)) and len(bv) == 3:
        return tuple(("num", float(c)) for c in bv)
    return (("raw", repr(bv)),)


def emit_fullmag_script(
    state: Mx3ModelState,
    *,
    study_name: str = "mx3_import",
) -> Mx3TranslationResult:
    """Emit a canonical Fullmag Python DSL script from interpreted MuMax3 state."""
    clean_study_name = study_name.strip() or "mx3_import"
    unsupported: list[UnsupportedItem] = list(state.unsupported)
    warnings: list[str] = list(state.warnings)
    supported: list[str] = list(state.supported_statements)
    blockers: list[str] = list(state.blockers)

    g = state.globals_map
    grid = state.grid_size
    cell = state.cell_size

    if grid is None or cell is None or any(n <= 0 for n in grid) or any(c <= 0.0 for c in cell):
        blockers.append("missing grid/cell size (SetGridSize/SetCellSize or SetMesh)")

    if state.remesh_detected:
        warnings.append(
            f"Script remeshed {len(state.mesh_history)} times; emitted study uses final mesh {grid} / {cell}."
        )
        unsupported.append(
            UnsupportedItem(
                state.mesh_history[-1]["line"],
                "SetGridSize/SetCellSize/SetMesh (remesh)",
                "SetGridSize",
                f"script changes mesh {len(state.mesh_history)} times; Fullmag uses single study mesh",
                "partial",
            )
        )

    msat_val = g.get("msat", 0.0)
    msat_is_pos = (
        isinstance(msat_val, (int, float)) and float(msat_val) > 0.0
    ) or any(
        isinstance(r.params.get("msat"), (int, float)) and float(r.params["msat"]) > 0.0
        for r in state.regions.values()
    )
    if isinstance(msat_val, TimeExpr):
        unsupported.append(
            UnsupportedItem(
                0,
                f"Msat = {msat_val.to_python_expr()}",
                "Msat",
                "time-dependent Msat(t) is not supported in Fullmag",
                "partial",
            )
        )
        msat_eval = msat_val.eval_at(0.0, lambda k: state.final_env.get(k.lower(), g.get(k.lower())))
        msat_is_pos = float(msat_eval) > 0.0
    if not msat_is_pos:
        blockers.append("missing positive saturation magnetization Msat")

    solver_stages = [s for s in state.stages if s.kind in _SOLVER_STAGE_KINDS]
    if not solver_stages:
        blockers.append("no Relax(), Minimize(), Run(), or Steps() solver stage")

    dind_val = g.get("dind", 0.0)
    dbulk_val = g.get("dbulk", 0.0)
    dind_num = float(dind_val) if isinstance(dind_val, (int, float)) else 0.0
    dbulk_num = float(dbulk_val) if isinstance(dbulk_val, (int, float)) else 0.0
    if dind_num != 0.0 and dbulk_num != 0.0:
        blockers.append("Dind and Dbulk cannot both be nonzero simultaneously")

    lines: list[str] = [
        '"""Auto-translated from MuMax3 (.mx3) into canonical Fullmag Python DSL."""',
        "",
        "from __future__ import annotations",
        "",
        "import math",
        "import fullmag as fm",
        "",
    ]

    emitted_solver_stages = 0
    if grid is not None and cell is not None and not any(n <= 0 for n in grid) and not any(c <= 0.0 for c in cell):
        nx, ny, nz = grid
        cx, cy, cz = cell
        world_size = (nx * cx, ny * cy, nz * cz)
        lx, ly, lz = world_size

        lines.append(f"study = fm.study({clean_study_name!r})")
        lines.append('study.engine("fdm")')
        lines.append(
            f'study.universe(mode="manual", size=({fmt_float(lx)}, {fmt_float(ly)}, {fmt_float(lz)}))'
        )
        lines.append(f"study.cell({fmt_float(cx)}, {fmt_float(cy)}, {fmt_float(cz)})")

        px, py, pz = state.pbc
        if px > 0 or py > 0 or pz > 0:
            lines.append(
                f"study.pbc(x={px > 0}, y={py > 0}, z={pz > 0}, "
                f'demag="truncated_images", images=({px}, {py}, {pz}))'
            )

        edge_smooth = int(g.get("edgesmooth", 0))
        if edge_smooth > 0:
            bc_mode = "full" if edge_smooth >= 4 else "volume"
            lines.append(f'study.boundary_correction("{bc_mode}")')

        # Solid geometry
        shape_expr: str | None = None
        if state.geom_shape is not None:
            shape_expr = _emit_shape_expr(
                state.geom_shape, world_size, cell, grid, line=0, unsupported=unsupported
            )
            if shape_expr == _EMPTY_SHAPE:
                unsupported.append(
                    UnsupportedItem(
                        0,
                        f"SetGeom({state.geom_shape.kind}(...))",
                        state.geom_shape.kind,
                        "degenerate zero-dimension shape cannot be emitted as positive-extent Fullmag geometry",
                        "partial",
                    )
                )
                shape_expr = None
        if shape_expr is None:
            shape_expr = f"fm.Box(({fmt_float(lx)}, {fmt_float(ly)}, {fmt_float(lz)}))"
        lines.append(f'body = study.geometry({shape_expr}, name="body", object_id="body")')

        # Material scalars
        if isinstance(msat_val, (int, float)) and float(msat_val) > 0.0:
            lines.append(f"body.Ms = {fmt_float(float(msat_val))}")
        elif isinstance(msat_val, TimeExpr):
            msat_eval = msat_val.eval_at(0.0, lambda k: state.final_env.get(k.lower(), g.get(k.lower())))
            if float(msat_eval) > 0.0:
                lines.append(f"body.Ms = {fmt_float(float(msat_eval))}")

        aex_val = g.get("aex", 0.0)
        if isinstance(aex_val, TimeExpr):
            unsupported.append(
                UnsupportedItem(0, "Aex = <time_expr>", "Aex", "time-dependent Aex(t) is not supported", "partial")
            )
            aex_num = float(aex_val.eval_at(0.0, lambda k: state.final_env.get(k.lower(), g.get(k.lower()))))
        else:
            aex_num = float(aex_val)
        if "aex" in state.assigned_vars and aex_num == 0.0:
            lines.append("study.disable_exchange()")
        elif aex_num > 0.0:
            lines.append(f"body.Aex = {fmt_float(aex_num)}")

        # Trap 6: MuMax3 defaults alpha=0.0 whereas Fullmag defaults alpha=0.01
        alpha_val = g.get("alpha", 0.0)
        if isinstance(alpha_val, TimeExpr):
            unsupported.append(
                UnsupportedItem(0, "alpha = <time_expr>", "alpha", "time-dependent alpha(t) is not supported", "partial")
            )
            alpha_num = float(alpha_val.eval_at(0.0, lambda k: state.final_env.get(k.lower(), g.get(k.lower()))))
        else:
            alpha_num = float(alpha_val)
        if state.alpha_explicit:
            lines.append(f"body.alpha = {fmt_float(alpha_num)}")
        else:
            lines.append("body.alpha = 0.0  # MuMax3 defaults alpha to 0.0 (Fullmag defaults to 0.01)")

        for mkey, fattr in (("ku1", "Ku1"), ("ku2", "Ku2"), ("kc1", "Kc1"), ("kc2", "Kc2"), ("kc3", "Kc3"), ("dind", "Dind"), ("dbulk", "Dbulk")):
            val = g.get(mkey, 0.0)
            if isinstance(val, TimeExpr):
                unsupported.append(
                    UnsupportedItem(0, f"{fattr} = <time_expr>", fattr, f"time-dependent {fattr}(t) is not supported in Fullmag", "partial")
                )
            elif float(val) != 0.0:
                lines.append(f"body.{fattr} = {fmt_float(float(val))}")

        for vkey, fattr, default_vec in (
            ("anisu", "anisU", (1.0, 0.0, 0.0)),
            ("anisc1", "anisC1", (1.0, 0.0, 0.0)),
            ("anisc2", "anisC2", (0.0, 1.0, 0.0)),
        ):
            v = g.get(vkey)
            if isinstance(v, Mx3Vector):
                if v.depends_on_t():
                    unsupported.append(
                        UnsupportedItem(0, f"{fattr} = <time_expr>", fattr, f"time-dependent {fattr}(t) is not supported", "partial")
                    )
                else:
                    tup = v.as_float_tuple()
                    if tup is not None and tup != default_vec and (vkey in state.assigned_vars):
                        lines.append(
                            f"body.{fattr} = ({fmt_float(tup[0])}, {fmt_float(tup[1])}, {fmt_float(tup[2])})"
                        )

        if not bool(g.get("enabledemag", True)):
            lines.append("study.disable_demag()")

        # Initial magnetization
        m_init = state.m_initial
        if m_init is None:
            lines.append("body.m = fm.texture.random(seed=0)  # MuMax3 initializes m to RandomMag() on mesh alloc")
            warnings.append("m omitted in .mx3; defaulted to fm.texture.random(seed=0) matching MuMax3.")
        elif isinstance(m_init, Mx3Config):
            if m_init.kind in {"BlochSkyrmion", "NeelSkyrmion"}:
                lines.append(
                    "# Note: MuMax3 BlochSkyrmion/NeelSkyrmion takes no explicit radius/wall_width; synthesized from grid geometry."
                )
            tex_expr = _emit_texture_expr(m_init, world_size, cell, line=0, unsupported=unsupported)
            lines.append(f"body.m = {tex_expr or 'fm.texture.random(seed=0)'}")
        elif isinstance(m_init, tuple) and m_init[0] == "loadfile":
            lines.append(f"body.m.loadfile({m_init[1]!r})")
        else:
            lines.append("body.m = fm.texture.random(seed=0)")

        _emit_regions_and_couplings(lines, state, world_size, cell, grid, unsupported)

        # Global frozen spins, ABC, thermal noise, spin torque
        fs_global = g.get("frozenspins", 0.0)
        frozen_constraint_var: str | None = None
        if isinstance(fs_global, (int, float)) and float(fs_global) != 0.0:
            frozen_constraint_var = "_frozen_all"
            lines.append('_frozen_all = fm.FrozenSpins(id="frozen_all", selector=fm.select.all_magnetic())')

        if state.absorbing_boundary is not None:
            _emit_absorbing_boundary(lines, state.absorbing_boundary, unsupported)

        temp_val = g.get("temp", 0.0)
        if isinstance(temp_val, TimeExpr):
            unsupported.append(UnsupportedItem(0, "Temp = <time_expr>", "Temp", "time-dependent Temp(t) is not supported", "partial"))
        elif float(temp_val) > 0.0:
            seed_arg = f", seed={state.therm_seed}" if (state.therm_seed is not None and state.therm_seed > 0) else ", seed=None"
            lines.append(f"study.thermal_noise({fmt_float(float(temp_val))}{seed_arg})")

        _emit_spin_torque(lines, state, world_size, unsupported)

        # Solver settings (Rule 1)
        first_snap = solver_stages[0].params_snapshot if solver_stages else g
        sid = int(first_snap.get("solver_id", state.solver_id))
        integrator = _SOLVER_ID_MAP.get(sid)
        if integrator is None:
            unsupported.append(
                UnsupportedItem(
                    state.solver_history[-1][1] if state.solver_history else 0,
                    f"SetSolver({sid})",
                    "SetSolver",
                    f"MuMax3 solver code {sid} has no direct Fullmag integrator equivalent; using 'auto'",
                    "partial",
                )
            )
            integrator = "auto"

        gamma_ll = float(first_snap.get("gammall", g.get("gammall", 1.7595e11)))
        solver_parts = [f'integrator="{integrator}"', f"gamma={fmt_float(gamma_ll)} * 4e-7 * math.pi"]
        fix_dt = float(first_snap.get("fixdt", g.get("fixdt", 0.0)))
        min_dt = float(first_snap.get("mindt", g.get("mindt", 0.0)))
        max_dt = float(first_snap.get("maxdt", g.get("maxdt", 0.0)))
        max_err = float(first_snap.get("maxerr", g.get("maxerr", 1e-5)))
        max_angle = float(first_snap.get("maxangle", g.get("maxangle", 0.0)))
        if fix_dt > 0.0:
            solver_parts.append(f"fix_dt={fmt_float(fix_dt)}")
        elif max_angle > 0.0:
            at_parts = [f"rtol={fmt_float(max_err)}", f"max_spin_rotation={fmt_float(max_angle)}"]
            if min_dt > 0.0:
                at_parts.append(f"dt_min={fmt_float(min_dt)}")
            if max_dt > 0.0:
                at_parts.append(f"dt_max={fmt_float(max_dt)}")
            solver_parts.append(f"adaptive_timestep=fm.AdaptiveTimestep({', '.join(at_parts)})")
        else:
            solver_parts.append(f"max_err={fmt_float(max_err)}")
            if min_dt > 0.0:
                solver_parts.append(f"dt_min={fmt_float(min_dt)}")
            if max_dt > 0.0:
                solver_parts.append(f"dt_max={fmt_float(max_dt)}")
        lines.append(f"study.solver({', '.join(solver_parts)})")

        _emit_b_ext_add_terms(lines, state.b_ext_extra_terms, world_size, cell, grid, state, unsupported)

        # Outputs: TableAutoSave BEFORE TableAdd (Rule 13 & 14)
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
                if mapped not in table_quantities:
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

        for qname, period, qline in state.auto_saves:
            mapped_f = _FIELD_SAVE_MAP.get(qname.lower())
            if mapped_f is not None and period > 0.0:
                lines.append(f'study.save("{mapped_f}", every={fmt_float(period)})')
            else:
                unsupported.append(
                    UnsupportedItem(qline, f"AutoSave({qname!r}, {period})", "AutoSave", f"field quantity {qname!r} is not in Fullmag _KNOWN_FIELDS", "unsupported")
                )

        for qname, period, qline in state.auto_snapshots:
            mapped_f = _FIELD_SAVE_MAP.get(qname.lower())
            if mapped_f is not None and period > 0.0:
                lines.append(f'study.snapshot("{mapped_f}", every={fmt_float(period)})')
            else:
                unsupported.append(
                    UnsupportedItem(qline, f"AutoSnapshot({qname!r}, {period})", "AutoSnapshot", f"snapshot quantity {qname!r} is not supported", "unsupported")
                )

        # Stages & multi-stage B_ext updates (Rule 9 & 12)
        if solver_stages:
            stage_b_vals = [st.params_snapshot.get("b_ext", Mx3Vector(0.0, 0.0, 0.0)) for st in solver_stages]
            first_b = stage_b_vals[0]
            all_uniform_static = all(
                isinstance(bv, Mx3Vector) and not bv.depends_on_t() for bv in stage_b_vals
            )
            distinct_b = {_b_val_key(bv) for bv in stage_b_vals}

            active_mask_ant: str | None = None
            active_stage_drive_ids: list[str] = []
            prev_b: Any = None
            prev_b_key: tuple[Any, ...] = _b_val_key(Mx3Vector(0.0, 0.0, 0.0))
            if len(distinct_b) == 1:
                if isinstance(first_b, Mx3Vector):
                    _emit_b_ext_vector_drive(lines, "b_ext", first_b, world_size, state, unsupported, stage_activate=False)
                prev_b = first_b
                prev_b_key = _b_val_key(first_b)
            elif all_uniform_static:
                first_tup = first_b.as_float_tuple() or (0.0, 0.0, 0.0)
                if first_tup != (0.0, 0.0, 0.0):
                    active_mask_ant = _emit_uniform_mask_antenna(
                        lines, "b_ext", first_tup, world_size, stage_activate=True
                    )
                prev_b = first_tup

            tol_t = float(g.get("relaxtorquethreshold", -1.0))
            if tol_t <= 0.0:
                tol_t = 1e-6
            min_stop = float(g.get("minimizerstop", 1e-6))
            min_steps = min(max(1, int(g.get("minimizersamples", 10)) * 5000), 500_000)
            if int(g.get("minimizemaxsteps", 50_000)) > 0:
                min_steps = min(int(g.get("minimizemaxsteps", 50_000)), 500_000)

            save_counter = 0
            constraints_arg = f", constraints=[{frozen_constraint_var}]" if frozen_constraint_var else ""
            seen_first_solver = False
            for st_idx, st in enumerate(state.stages):
                if st.kind in {"save", "save_as"}:
                    if st.save_target and st.save_target.lower() == "m":
                        art = st.save_filename or f"state_{save_counter}"
                        save_counter += 1
                        lines.append(f'study.stages.add_save_state(artifact_name={art!r})')
                    elif st.save_target:
                        unsupported.append(
                            UnsupportedItem(
                                st.line,
                                f"Save({st.save_target!r})",
                                "Save",
                                f"one-shot Save({st.save_target!r}) has no Fullmag stage equivalent (use study.save(..., every=...))",
                                "partial",
                            )
                        )
                    continue
                if st.kind == "table_save":
                    continue
                if st.kind not in _SOLVER_STAGE_KINDS:
                    continue

                if seen_first_solver:
                    if st.params_snapshot.get("m_reassigned"):
                        unsupported.append(
                            UnsupportedItem(
                                st.line,
                                "m = ... (between stages)",
                                "m",
                                "mid-pipeline magnetization reassignment between solver stages has no Fullmag stage equivalent (use add_load_state)",
                                "partial",
                            )
                        )
                    changed_scalars = [
                        pk for pk in ("msat", "aex", "alpha", "ku1", "ku2", "kc1", "dind", "dbulk", "gammall", "temp", "j", "solver_id", "fixdt")
                        if st.params_snapshot.get(pk) != first_snap.get(pk)
                    ]
                    if changed_scalars:
                        unsupported.append(
                            UnsupportedItem(
                                st.line,
                                f"mid-stage update ({', '.join(changed_scalars)})",
                                changed_scalars[0],
                                f"mid-pipeline mutation of {', '.join(changed_scalars)} between solver stages is not supported by Fullmag stages",
                                "partial",
                            )
                        )
                seen_first_solver = True

                will_emit_stage = (
                    st.kind in {"relax", "minimize"}
                    or (st.kind in {"run", "run_without_precession"} and float(st.duration_s or 0.0) > 0.0)
                    or (st.kind == "steps" and float(st.params_snapshot.get("fixdt", 0.0)) > 0.0 and int(st.steps_count or 0) > 0)
                )

                cur_b = st.params_snapshot.get("b_ext", Mx3Vector(0.0, 0.0, 0.0))
                if will_emit_stage and len(distinct_b) > 1:
                    if all_uniform_static and isinstance(cur_b, Mx3Vector):
                        cur_tup = cur_b.as_float_tuple() or (0.0, 0.0, 0.0)
                        if cur_tup != prev_b:
                            if active_mask_ant is None:
                                active_mask_ant = _emit_uniform_mask_antenna(
                                    lines, "b_ext", cur_tup, world_size, stage_activate=True
                                )
                            else:
                                lines.append(
                                    f"study.stages.update_field_drive({active_mask_ant}, "
                                    f'mask_parameters={{"bx": {fmt_float(cur_tup[0])}, "by": {fmt_float(cur_tup[1])}, "bz": {fmt_float(cur_tup[2])}}})'
                                )
                            prev_b = cur_tup
                    else:
                        cur_b_key = _b_val_key(cur_b)
                        if cur_b_key != prev_b_key:
                            for prev_did in active_stage_drive_ids:
                                lines.append(f"study.stages.remove_field_drive({prev_did!r})")
                            active_stage_drive_ids.clear()
                            if isinstance(cur_b, Mx3Vector):
                                active_stage_drive_ids.extend(
                                    _emit_b_ext_vector_drive(
                                        lines, f"b_ext_s{st_idx}", cur_b, world_size, state, unsupported, stage_activate=True, line_num=st.line
                                    )
                                )
                            prev_b_key = cur_b_key

                if st.kind == "relax":
                    lines.append(
                        f"study.stages.add_relax(tolT={fmt_float(tol_t)}, max_steps=100000, "
                        f"relax_alpha=1.0, max_err=1e-5, dt_min=1e-15, dt_max=1e-11{constraints_arg})"
                    )
                    emitted_solver_stages += 1
                elif st.kind == "minimize":
                    lines.append(
                        f"study.stages.add_minimize(tolT={fmt_float(min_stop)}, max_steps={min_steps}{constraints_arg})"
                    )
                    emitted_solver_stages += 1
                elif st.kind in {"run", "run_without_precession"}:
                    dur = float(st.duration_s or 0.0)
                    if dur > 0.0:
                        lines.append(f"study.stages.add_run({fmt_float(dur)}{constraints_arg})")
                        emitted_solver_stages += 1
                    else:
                        unsupported.append(
                            UnsupportedItem(st.line, f"Run({dur})", "Run", "non-positive Run duration skipped", "partial")
                        )
                elif st.kind == "steps":
                    fdt = float(st.params_snapshot.get("fixdt", 0.0))
                    nsteps = int(st.steps_count or 0)
                    if fdt > 0.0 and nsteps > 0:
                        lines.append(f"study.stages.add_run({fmt_float(nsteps * fdt)}{constraints_arg})")
                        emitted_solver_stages += 1
                    else:
                        unsupported.append(
                            UnsupportedItem(
                                st.line,
                                f"Steps({nsteps})",
                                "Steps",
                                "Steps(N) requires fixed FixDt > 0 to convert to study.stages.add_run(until=N*FixDt)",
                                "partial",
                            )
                        )
                elif st.kind == "run_while":
                    lines.append("# RunWhile(...) skipped: no dynamic stage predicate in script-capture mode")
        else:
            lines.append("# No solver stages present in source .mx3 script")

        if emitted_solver_stages == 0 and solver_stages:
            blockers.append("no runnable Relax(), Minimize(), Run(), or Steps(FixDt>0) solver stage emitted")

    runnable = len(blockers) == 0
    if not runnable:
        blocker_msg = "; ".join(blockers)
        full_msg = f"Translated .mx3 script is not runnable: {blocker_msg}"
        lines.append("")
        lines.append(f"raise SystemExit({full_msg!r})")

    header_notes: list[str] = []
    if unsupported:
        header_notes.append(f"# Unsupported/partial constructs ({len(unsupported)}):")
        for item in unsupported[:30]:
            safe_text = _sanitize_comment_text(item.text)
            safe_reason = _sanitize_comment_text(item.reason)
            header_notes.append(f"#   L{item.line}: {safe_text} -> {safe_reason}")
        if len(unsupported) > 30:
            header_notes.append(f"#   ... and {len(unsupported) - 30} more (see JSON report)")
        header_notes.append("")

    if header_notes:
        insert_at = 7
        lines = lines[:insert_at] + header_notes + lines[insert_at:]

    script = "\n".join(lines) + "\n"
    try:
        ast.parse(script)
        ast_valid = True
    except SyntaxError as exc:
        ast_valid = False
        blockers.append(f"emitted Python syntax error: {exc}")
        runnable = False

    unsupported_dicts = [item.to_dict() for item in unsupported]
    coverage_summary = {
        "symbols_used_count": len(state.symbols_used),
        "unknown_symbols_count": len(state.unknown_symbols),
        "supported_count": len(supported),
        "unsupported_count": len(unsupported_dicts),
        "harness_count": len(state.harness),
        "stages_count": emitted_solver_stages,
        "remesh_detected": state.remesh_detected,
    }

    return Mx3TranslationResult(
        script=script,
        ast_valid=ast_valid,
        runnable=runnable,
        blockers=blockers,
        supported=supported,
        unsupported=unsupported_dicts,
        harness=list(state.harness),
        symbols_used=sorted(state.symbols_used),
        unknown_symbols=sorted(state.unknown_symbols),
        warnings=warnings,
        coverage_summary=coverage_summary,
    )


__all__ = ["Mx3TranslationResult", "emit_fullmag_script"]
