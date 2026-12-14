"""Canonical Fullmag Python DSL emitter from interpreted Mx3ModelState."""

from __future__ import annotations

import ast
from dataclasses import dataclass
import json
import math
import re
from typing import Any

from .emitter_drives import (
    _emit_absorbing_boundary,
    _emit_b_ext_add_terms,
    _emit_b_ext_vector_drive,
    _emit_spin_torque,
    _emit_uniform_mask_antenna,
)
from .emitter_observables import (
    ObservableContext,
    ObservableEmitTracker,
    emit_observables,
    emit_solver_settings,
    report_unconsumed_observables,
    resolve_relax_step_bounds,
    sync_stage_observables,
)
from .emitter_shapes import (
    _EMPTY_SHAPE,
    _emit_regions_and_couplings,
    _emit_shape_expr,
    _emit_stage_magnetization_reset,
    _emit_texture_expr,
)
from .interpreter import Mx3ModelState, UnsupportedItem
from .static_probes import emit_static_observables
from .values import Mx3Config, Mx3Vector, TimeExpr, fmt_float, is_time_dependent

_SOLVER_STAGE_KINDS = frozenset(
    {"relax", "minimize", "run", "steps", "run_while", "run_without_precession", "static_probe"}
)

_STAGE_DIFF_KEYS: tuple[str, ...] = (
    "msat",
    "aex",
    "ku1",
    "ku2",
    "kc1",
    "kc2",
    "kc3",
    "anisu",
    "anisc1",
    "anisc2",
    "dind",
    "dbulk",
    "enabledemag",
    "doprecess",
    "openbc",
    "nodemagspins",
    "frozenspins",
    "gammall",
    "temp",
    "j",
    "pol",
    "xi",
    "lambda",
    "epsilonprime",
    "fixedlayer",
    "fixedlayerposition",
    "freelayerthickness",
    "disablezhanglitorque",
    "disableslonczewskitorque",
    "solver_id",
    "fixdt",
    "mindt",
    "maxdt",
    "maxerr",
    "maxangle",
    "headroom",
    "b_ext_extra_count",
    "pbc",
    "therm_seed",
)

_COMMENT_CTRL_RE = re.compile(r"[\r\n\x00\x85\u2028\u2029]+")


def _sanitize_comment_text(value: Any) -> str:
    """Collapse newlines/control chars so emitted comments stay single-line comments."""
    return _COMMENT_CTRL_RE.sub(" ", str(value)).strip()


def _resolve_scalar_param(
    snap: dict[str, Any],
    key: str,
    label: str,
    unsupported: list[UnsupportedItem],
    fallback_env: dict[str, Any],
    *,
    eval_time_zero: bool = False,
) -> float:
    val = snap.get(key, 0.0)
    if isinstance(val, TimeExpr):
        unsupported.append(
            UnsupportedItem(
                0,
                f"{label} = <time_expr>",
                label,
                f"time-dependent {label}(t) is not supported in Fullmag",
                "partial",
            )
        )
        if eval_time_zero:
            return float(val.eval_at(0.0, lambda k: fallback_env.get(k.lower(), snap.get(k.lower()))))
        return 0.0
    return float(val)


def _resolve_static_vec(
    snap: dict[str, Any],
    key: str,
    label: str,
    unsupported: list[UnsupportedItem],
) -> tuple[float, float, float] | None:
    v = snap.get(key)
    if not isinstance(v, Mx3Vector):
        return None
    if v.depends_on_t():
        unsupported.append(
            UnsupportedItem(
                0,
                f"{label} = <time_expr>",
                label,
                f"time-dependent {label}(t) is not supported",
                "partial",
            )
        )
        return None
    return v.as_float_tuple()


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


def _has_static_b_comp(bv: Any) -> bool:
    if not isinstance(bv, Mx3Vector):
        return False
    if not is_time_dependent(bv):
        tup = bv.as_float_tuple()
        return tup is not None and (tup[0] != 0.0 or tup[1] != 0.0 or tup[2] != 0.0)
    for c in (bv.x, bv.y, bv.z):
        if isinstance(c, TimeExpr) and c.depends_on_t():
            continue
        val = float(c.value) if hasattr(c, "value") else float(c)
        if val != 0.0:
            return True
    return False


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

    solver_stages = [s for s in state.stages if s.kind in _SOLVER_STAGE_KINDS]
    first_snap = solver_stages[0].params_snapshot if solver_stages else g
    first_assigned = first_snap.get("assigned_vars", state.assigned_vars)
    first_alpha_explicit = bool(first_snap.get("alpha_explicit", state.alpha_explicit))
    first_pbc = first_snap.get("pbc", state.pbc)
    first_therm_seed = first_snap.get("therm_seed", state.therm_seed)
    first_reg_overrides = solver_stages[0].region_overrides_snapshot if solver_stages else None

    msat_val = first_snap.get("msat", 0.0)
    reg_override_source = list(
        first_reg_overrides.values()
        if first_reg_overrides is not None
        else (r.params for r in state.regions.values())
    )
    has_reg_msat_pos = any(
        isinstance(rp.get("msat"), (int, float)) and float(rp["msat"]) > 0.0
        for rp in reg_override_source
    )
    msat_global_pos = isinstance(msat_val, (int, float)) and float(msat_val) > 0.0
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
        msat_eval = msat_val.eval_at(0.0, lambda k: state.final_env.get(k.lower(), first_snap.get(k.lower())))
        msat_global_pos = float(msat_eval) > 0.0
    if not msat_global_pos:
        if has_reg_msat_pos:
            msg = "global Msat is 0/unset while regional Msat > 0; Fullmag requires strictly positive base body.Ms"
            unsupported.append(
                UnsupportedItem(0, "Msat = 0 with regional Msat > 0", "Msat", msg, "unsupported")
            )
            blockers.append(msg)
        else:
            blockers.append("missing positive saturation magnetization Msat")

    if not solver_stages:
        blockers.append("no Relax(), Minimize(), Run(), or Steps() solver stage")

    dind_val = first_snap.get("dind", 0.0)
    dbulk_val = first_snap.get("dbulk", 0.0)
    dind_num = float(dind_val) if isinstance(dind_val, (int, float)) else 0.0
    dbulk_num = float(dbulk_val) if isinstance(dbulk_val, (int, float)) else 0.0
    if dind_num != 0.0 and dbulk_num != 0.0:
        blockers.append("Dind and Dbulk cannot both be nonzero simultaneously")

    if bool(first_snap.get("openbc", False)):
        msg = "OpenBC=true is not supported; Fullmag uses Neumann exchange/DMI boundary conditions"
        unsupported.append(UnsupportedItem(0, "OpenBC = true", "OpenBC", msg, "unsupported"))
        blockers.append(msg)

    nodemag_raw = first_snap.get("nodemagspins", 0.0)
    if not isinstance(nodemag_raw, TimeExpr) and float(nodemag_raw) != 0.0:
        msg = "NoDemagSpins != 0 is not supported in Fullmag"
        unsupported.append(
            UnsupportedItem(0, f"NoDemagSpins = {nodemag_raw}", "NoDemagSpins", msg, "unsupported")
        )
        blockers.append(msg)

    px, py, pz = first_pbc
    if dbulk_num != 0.0 and not (px > 0 and py > 0 and pz > 0):
        msg = "Fullmag BulkDMI requires 3D periodic boundaries (SetPBC(px>0, py>0, pz>0))"
        unsupported.append(
            UnsupportedItem(0, f"Dbulk = {dbulk_num} without 3D PBC", "Dbulk", msg, "unsupported")
        )
        blockers.append(msg)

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

        if px < 0 or py < 0 or pz < 0:
            msg = f"negative SetPBC counts {(px, py, pz)} are invalid"
            unsupported.append(UnsupportedItem(0, f"SetPBC({px}, {py}, {pz})", "SetPBC", msg, "unsupported"))
            blockers.append(msg)
        elif px > 0 or py > 0 or pz > 0:
            if (2 * px + 1) * (2 * py + 1) * (2 * pz + 1) > 1_000_000:
                msg = f"PBC image count {(px, py, pz)} exceeds Fullmag MAX_PERIODIC_IMAGE_TERMS (1,000,000)"
                unsupported.append(UnsupportedItem(0, f"SetPBC({px}, {py}, {pz})", "SetPBC", msg, "unsupported"))
                blockers.append(msg)
            else:
                if any(p == 1 for p in (px, py, pz)):
                    unsupported.append(
                        UnsupportedItem(
                            0,
                            f"SetPBC({px}, {py}, {pz})",
                            "SetPBC",
                            "MuMax3 SetPBC with count=1 wraps +-(N-1) at zero shift whereas Fullmag images=1 sums {-1, 0, +1} periods",
                            "partial",
                        )
                    )
                lines.append(
                    f"study.pbc(x={px > 0}, y={py > 0}, z={pz > 0}, "
                    f'demag="truncated_images", images=({px}, {py}, {pz}))'
                )

        edge_smooth = int(first_snap.get("edgesmooth", 0))
        if edge_smooth > 0:
            if px > 0 or py > 0 or pz > 0:
                msg = "Fullmag FDM capability-gates boundary_correction='volume' with periodic boundaries (SetPBC)"
                unsupported.append(
                    UnsupportedItem(0, f"EdgeSmooth = {edge_smooth} with SetPBC", "EdgeSmooth", msg, "unsupported")
                )
                blockers.append(msg)
            lines.append('study.boundary_correction("volume")')
            if edge_smooth != 4:
                unsupported.append(
                    UnsupportedItem(
                        0,
                        f"EdgeSmooth = {edge_smooth}",
                        "EdgeSmooth",
                        f"MuMax3 EdgeSmooth={edge_smooth} ({edge_smooth}^3 sub-cells) mapped to Fullmag boundary_correction='volume' (fixed 4^3 sub-cells)",
                        "partial",
                    )
                )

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

        # Material scalars (captured from first solver stage when present)
        if isinstance(msat_val, (int, float)) and float(msat_val) > 0.0:
            lines.append(f"body.Ms = {fmt_float(float(msat_val))}")
        elif isinstance(msat_val, TimeExpr):
            msat_eval = msat_val.eval_at(0.0, lambda k: state.final_env.get(k.lower(), first_snap.get(k.lower())))
            if float(msat_eval) > 0.0:
                lines.append(f"body.Ms = {fmt_float(float(msat_eval))}")

        aex_num = _resolve_scalar_param(
            first_snap, "aex", "Aex", unsupported, state.final_env, eval_time_zero=True
        )
        reg_aex_pos = any(
            isinstance(rp.get("aex"), (int, float)) and float(rp["aex"]) > 0.0
            for rp in reg_override_source
        )
        if aex_num == 0.0:
            if reg_aex_pos:
                msg = "global Aex is 0/unset with positive regional Aex; Fullmag requires positive base body.Aex"
                unsupported.append(UnsupportedItem(0, "Aex = 0 with regional Aex > 0", "Aex", msg, "unsupported"))
                blockers.append(msg)
                has_exchange = False
            else:
                lines.append("study.disable_exchange()")
                lines.append("body.Aex = 1e-12  # placeholder required by Material; exchange disabled")
                has_exchange = False
        else:
            lines.append(f"body.Aex = {fmt_float(aex_num)}")
            has_exchange = True

        # Trap 6: MuMax3 defaults alpha=0.0 whereas Fullmag defaults alpha=0.01
        alpha_num = _resolve_scalar_param(
            first_snap, "alpha", "alpha", unsupported, state.final_env, eval_time_zero=True
        )
        if first_alpha_explicit:
            lines.append(f"body.alpha = {fmt_float(alpha_num)}")
        else:
            lines.append("body.alpha = 0.0  # MuMax3 defaults alpha to 0.0 (Fullmag defaults to 0.01)")

        ku1_val = _resolve_scalar_param(first_snap, "ku1", "Ku1", unsupported, state.final_env)
        ku2_val = _resolve_scalar_param(first_snap, "ku2", "Ku2", unsupported, state.final_env)
        anisu_tup = _resolve_static_vec(first_snap, "anisu", "anisU", unsupported)
        if ku1_val != 0.0 or ku2_val != 0.0:
            if (
                anisu_tup is None
                or (anisu_tup[0] == 0.0 and anisu_tup[1] == 0.0 and anisu_tup[2] == 0.0)
                or "anisu" not in first_assigned
            ):
                warnings.append(
                    "Ku1/Ku2 set with zero or unassigned anisU; MuMax3 yields zero uniaxial anisotropy (omitted)."
                )
            else:
                lines.append(f"body.Ku1 = {fmt_float(ku1_val)}")
                if ku2_val != 0.0:
                    lines.append(f"body.Ku2 = {fmt_float(ku2_val)}")
                lines.append(
                    f"body.anisU = ({fmt_float(anisu_tup[0])}, {fmt_float(anisu_tup[1])}, {fmt_float(anisu_tup[2])})"
                )

        kc1_val = _resolve_scalar_param(first_snap, "kc1", "Kc1", unsupported, state.final_env)
        kc2_val = _resolve_scalar_param(first_snap, "kc2", "Kc2", unsupported, state.final_env)
        kc3_val = _resolve_scalar_param(first_snap, "kc3", "Kc3", unsupported, state.final_env)
        ac1_tup = _resolve_static_vec(first_snap, "anisc1", "anisC1", unsupported)
        ac2_tup = _resolve_static_vec(first_snap, "anisc2", "anisC2", unsupported)
        if kc1_val != 0.0 or kc2_val != 0.0 or kc3_val != 0.0:
            if (
                ac1_tup is None
                or ac2_tup is None
                or (ac1_tup[0] == 0.0 and ac1_tup[1] == 0.0 and ac1_tup[2] == 0.0)
                or (ac2_tup[0] == 0.0 and ac2_tup[1] == 0.0 and ac2_tup[2] == 0.0)
                or "anisc1" not in first_assigned
                or "anisc2" not in first_assigned
            ):
                warnings.append(
                    "Kc1/Kc2/Kc3 set with zero or unassigned anisC1/anisC2; MuMax3 yields zero cubic anisotropy (omitted)."
                )
            else:
                kc2_emit = kc2_val - 2.0 * kc3_val
                if kc1_val != 0.0:
                    lines.append(f"body.Kc1 = {fmt_float(kc1_val)}")
                if kc2_emit != 0.0:
                    note = "  # exact unit-sphere conversion Kc2_F = Kc2_M - 2*Kc3_M" if kc3_val != 0.0 else ""
                    lines.append(f"body.Kc2 = {fmt_float(kc2_emit)}{note}")
                if kc3_val != 0.0:
                    lines.append(f"body.Kc3 = {fmt_float(kc3_val)}")
                lines.append(
                    f"body.anisC1 = ({fmt_float(ac1_tup[0])}, {fmt_float(ac1_tup[1])}, {fmt_float(ac1_tup[2])})"
                )
                lines.append(
                    f"body.anisC2 = ({fmt_float(ac2_tup[0])}, {fmt_float(ac2_tup[1])}, {fmt_float(ac2_tup[2])})"
                )

        dind_emit = _resolve_scalar_param(first_snap, "dind", "Dind", unsupported, state.final_env)
        if dind_emit != 0.0:
            lines.append(f"body.Dind = {fmt_float(dind_emit)}")
        dbulk_emit = _resolve_scalar_param(first_snap, "dbulk", "Dbulk", unsupported, state.final_env)
        if dbulk_emit != 0.0:
            lines.append(f"body.Dbulk = {fmt_float(dbulk_emit)}")

        if not bool(first_snap.get("enabledemag", True)):
            lines.append("study.disable_demag()")

        # Initial magnetization (use pre-stage magnetization if solver stages exist)
        m_init = first_snap.get("m_initial", state.m_initial) if solver_stages else state.m_initial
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

        stage_b_vals = [st.params_snapshot.get("b_ext", Mx3Vector(0.0, 0.0, 0.0)) for st in solver_stages]
        distinct_b = {_b_val_key(bv) for bv in stage_b_vals}
        fs_global = first_snap.get("frozenspins", 0.0)
        global_frozen = isinstance(fs_global, (int, float)) and float(fs_global) != 0.0

        _emitted_regions, unfrozen_vars = _emit_regions_and_couplings(
            lines,
            state,
            world_size,
            cell,
            grid,
            unsupported,
            region_overrides=first_reg_overrides,
            global_b_ext=first_snap.get("b_ext", Mx3Vector(0.0, 0.0, 0.0)),
            global_b_ext_varies=(len(distinct_b) > 1),
            global_frozen=global_frozen,
            blockers=blockers,
        )

        # Global frozen spins (excluding explicitly unfrozen regions), ABC, thermal noise, spin torque
        frozen_constraint_var: str | None = None
        if global_frozen:
            frozen_constraint_var = "_frozen_all"
            if unfrozen_vars:
                sel_terms = " & ".join(f"~fm.select.in_region(body, {rv})" for rv in unfrozen_vars)
                lines.append(
                    f'_frozen_all = fm.FrozenSpins(id="frozen_all", selector=fm.select.all_magnetic() & {sel_terms})'
                )
            else:
                lines.append('_frozen_all = fm.FrozenSpins(id="frozen_all", selector=fm.select.all_magnetic())')

        if state.absorbing_boundary is not None:
            _emit_absorbing_boundary(lines, state.absorbing_boundary, unsupported)

        temp_val = first_snap.get("temp", 0.0)
        temp_num = 0.0
        if isinstance(temp_val, TimeExpr):
            unsupported.append(UnsupportedItem(0, "Temp = <time_expr>", "Temp", "time-dependent Temp(t) is not supported", "partial"))
        elif float(temp_val) > 0.0:
            temp_num = float(temp_val)
            if first_therm_seed is None or first_therm_seed <= 0:
                unsupported.append(
                    UnsupportedItem(
                        0,
                        f"ThermSeed({first_therm_seed})",
                        "ThermSeed",
                        "MuMax3 default/non-positive ThermSeed is deterministic, whereas Fullmag requires seed >= 1 (seed=None uses system entropy)",
                        "partial",
                    )
                )
            seed_arg = f", seed={first_therm_seed}" if (first_therm_seed is not None and first_therm_seed > 0) else ", seed=None"
            lines.append(f"study.thermal_noise({fmt_float(temp_num)}{seed_arg})")

        _emit_spin_torque(
            lines,
            state,
            world_size,
            grid,
            unsupported,
            params_map=first_snap,
            blockers=blockers,
        )
        has_emitted_stt = any("study.spin_torque(" in ln for ln in lines)

        if state.static_expects:
            lines.append("study.demag()")
        else:
            emit_solver_settings(
                lines, state, first_snap, first_assigned, g, solver_stages, unsupported, warnings, blockers,
            )

        _emit_b_ext_add_terms(lines, state.b_ext_extra_terms, world_size, cell, grid, state, unsupported)

        # Stages & multi-stage B_ext updates (Rule 9 & 12)
        stage_specs_by_idx: dict[int, tuple[tuple[Any, ...], str, float, float]] = {}
        needs_stage_drives = False
        if solver_stages:
            first_b = stage_b_vals[0]
            all_uniform_static = all(
                isinstance(bv, Mx3Vector) and not bv.depends_on_t() for bv in stage_b_vals
            )
            fm_cum_t = 0.0
            reported_b_add_reset = False
            b_add_has_time = any(
                isinstance(term.multiplier, TimeExpr) and term.multiplier.depends_on_t()
                for term in state.b_ext_extra_terms
            )
            for idx_st, st in enumerate(state.stages):
                if st.kind not in _SOLVER_STAGE_KINDS:
                    continue
                cur_b = st.params_snapshot.get("b_ext", Mx3Vector(0.0, 0.0, 0.0))
                cur_b_key = _b_val_key(cur_b)
                has_time_b = isinstance(cur_b, Mx3Vector) and cur_b.depends_on_t()
                will_run = (
                    st.kind in {"relax", "minimize"}
                    or (st.kind in {"run", "run_without_precession"} and float(st.duration_s or 0.0) > 0.0)
                    or (st.kind == "steps" and float(st.params_snapshot.get("fixdt", 0.0)) > 0.0 and int(st.steps_count or 0) > 0)
                )
                clock_offset = float(st.start_time_s) - fm_cum_t
                if b_add_has_time and abs(clock_offset) > 1e-18 and not reported_b_add_reset:
                    unsupported.append(
                        UnsupportedItem(
                            st.line,
                            "t = ... with B_ext.Add",
                            "t",
                            "mid-run t reset with time-dependent B_ext.Add(...) mask is not supported in Fullmag",
                            "unsupported",
                        )
                    )
                    reported_b_add_reset = True
                if has_time_b and abs(clock_offset) > 1e-18:
                    stage_specs_by_idx[idx_st] = (
                        cur_b_key,
                        "stage_local",
                        round(clock_offset, 24),
                        float(st.start_time_s),
                    )
                else:
                    stage_specs_by_idx[idx_st] = (cur_b_key, "absolute", 0.0, 0.0)
                if will_run:
                    if st.kind in {"run", "run_without_precession"}:
                        fm_cum_t += float(st.duration_s or 0.0)
                    elif st.kind == "steps":
                        fm_cum_t += int(st.steps_count or 0) * float(st.params_snapshot.get("fixdt", 0.0))

            needs_stage_drives = (
                len(distinct_b) > 1
                or any(to != "absolute" for (_bk, to, _ob, _st) in stage_specs_by_idx.values())
            )
            has_static_zeeman = (not needs_stage_drives) and _has_static_b_comp(first_b)
            has_any_drive = (
                bool(state.b_ext_extra_terms)
                or any("b_ext" in rp for rp in reg_override_source)
                or any(_b_val_key(bv) != _b_val_key(Mx3Vector(0.0, 0.0, 0.0)) for bv in stage_b_vals)
            )
        else:
            b_fallback = first_snap.get("b_ext", Mx3Vector(0.0, 0.0, 0.0))
            has_static_zeeman = _has_static_b_comp(b_fallback)
            has_any_drive = has_static_zeeman or bool(state.b_ext_extra_terms) or any("b_ext" in rp for rp in reg_override_source)

        if solver_stages:

            active_mask_ant: str | None = None
            active_stage_drive_ids: list[str] = []
            prev_b: Any = None
            prev_drive_spec: tuple[tuple[Any, ...], str, float] = (
                _b_val_key(Mx3Vector(0.0, 0.0, 0.0)),
                "absolute",
                0.0,
            )
            if not needs_stage_drives:
                if isinstance(first_b, Mx3Vector):
                    _emit_b_ext_vector_drive(lines, "b_ext", first_b, world_size, state, unsupported, stage_activate=False)
                prev_b = first_b
            elif all_uniform_static:
                first_tup = first_b.as_float_tuple() or (0.0, 0.0, 0.0)
                if first_tup != (0.0, 0.0, 0.0):
                    active_mask_ant = _emit_uniform_mask_antenna(
                        lines, "b_ext", first_tup, world_size, stage_activate=True
                    )
                prev_b = first_tup

            tol_t = float(first_snap.get("relaxtorquethreshold", -1.0))
            if tol_t <= 0.0:
                tol_t = 1e-6
            min_stop = float(first_snap.get("minimizerstop", 1e-6))
            min_steps = min(max(1, int(first_snap.get("minimizemaxsteps", 1_000_000))), 500_000)

            obs_ctx = ObservableContext(has_exchange, dind_emit, dbulk_emit, temp_num)
            obs_tracker = ObservableEmitTracker()
            emitted_dynamic_stages = 0
            save_counter = 0
            constraints_arg = f", constraints=[{frozen_constraint_var}]" if frozen_constraint_var else ""
            seen_first_solver = False
            reported_temp_relax = False
            reported_relax_thresh = False
            reported_minimize_stop = False
            for st_idx, st in enumerate(state.stages):
                if st.kind in {"save", "save_as"}:
                    if st.save_target and st.save_target.lower() == "m":
                        if seen_first_solver and st.params_snapshot.get("m_reassigned"):
                            symbol = "SaveAs" if st.kind == "save_as" else "Save"
                            unsupported.append(
                                UnsupportedItem(
                                    st.line, f"{symbol}(m)", symbol,
                                    "cannot save a pending magnetization reset before the next physical stage",
                                    "unsupported",
                                )
                            )
                            continue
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
                        _emit_stage_magnetization_reset(
                            lines, st.params_snapshot.get("m_initial"), state, world_size, cell, st.line, unsupported
                        )
                    changed_keys = [
                        pk for pk in _STAGE_DIFF_KEYS
                        if st.params_snapshot.get(pk) != first_snap.get(pk)
                    ]
                    # Compare with the last emitted value so A -> B -> A restores A.
                    stage_alpha = st.params_snapshot.get("alpha", 0.0)
                    if not isinstance(stage_alpha, (int, float)) or not math.isfinite(stage_alpha) or stage_alpha < 0:
                        changed_keys.append("alpha")
                    elif stage_alpha != alpha_num:
                        if state.absorbing_boundary is not None or any("alpha" in rp for rp in reg_override_source):
                            changed_keys.append("alpha")
                        else:
                            alpha_num = float(stage_alpha)
                            lines.append(f"body.alpha = {fmt_float(alpha_num)}")
                    if first_reg_overrides is not None and st.region_overrides_snapshot != first_reg_overrides:
                        changed_keys.append("region_overrides")
                    if changed_keys:
                        unsupported.append(
                            UnsupportedItem(
                                st.line,
                                f"mid-stage update ({', '.join(changed_keys)})",
                                changed_keys[0],
                                f"mid-pipeline mutation of {', '.join(changed_keys)} between solver stages is not supported by Fullmag stages",
                                "unsupported",
                            )
                        )
                seen_first_solver = True

                will_emit_stage = (
                    st.kind in {"relax", "minimize"}
                    or (st.kind in {"run", "run_without_precession"} and float(st.duration_s or 0.0) > 0.0)
                    or (st.kind == "steps" and float(st.params_snapshot.get("fixdt", 0.0)) > 0.0 and int(st.steps_count or 0) > 0)
                )

                cur_b = st.params_snapshot.get("b_ext", Mx3Vector(0.0, 0.0, 0.0))
                if will_emit_stage and needs_stage_drives:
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
                        cur_b_key, cur_origin, cur_offset_bucket, cur_shift = stage_specs_by_idx[st_idx]
                        cur_drive_spec = (cur_b_key, cur_origin, cur_offset_bucket)
                        if cur_drive_spec != prev_drive_spec:
                            for prev_did in active_stage_drive_ids:
                                lines.append(f"study.stages.remove_field_drive({prev_did!r})")
                            active_stage_drive_ids.clear()
                            if isinstance(cur_b, Mx3Vector):
                                active_stage_drive_ids.extend(
                                    _emit_b_ext_vector_drive(
                                        lines,
                                        f"b_ext_s{st_idx}",
                                        cur_b,
                                        world_size,
                                        state,
                                        unsupported,
                                        stage_activate=True,
                                        time_origin=cur_origin,
                                        time_shift=cur_shift if cur_origin == "stage_local" else 0.0,
                                        line_num=st.line,
                                    )
                                )
                            prev_drive_spec = cur_drive_spec

                st_reg_ov = (
                    st.region_overrides_snapshot.values()
                    if st.region_overrides_snapshot
                    else reg_override_source
                )
                if st.kind in {"relax", "minimize"}:
                    stage_lbl = "Relax" if st.kind == "relax" else "Minimize"
                    sync_stage_observables(
                        lines, st.kind, st.params_snapshot, obs_tracker, unsupported, obs_ctx
                    )
                    if temp_num > 0.0 and not reported_temp_relax:
                        msg = f"Fullmag rejects {stage_lbl} when Temp > 0 (MuMax3 temporarily disables thermal noise during {stage_lbl})"
                        unsupported.append(UnsupportedItem(st.line, f"{stage_lbl}() with Temp={temp_num}", stage_lbl, msg, "unsupported"))
                        blockers.append(msg)
                        reported_temp_relax = True
                    if has_emitted_stt:
                        msg = f"Fullmag rejects {stage_lbl} when Slonczewski/Zhang-Li spin torque is active"
                        unsupported.append(UnsupportedItem(st.line, f"{stage_lbl}() with spin torque", stage_lbl, msg, "unsupported"))
                        blockers.append(msg)

                if st.kind == "static_probe":
                    emitted_solver_stages += 1
                    lines.append(f'study.stages.add_static_probe(stage_id="probe_{emitted_solver_stages}", quantity="B_demag")')
                elif st.kind == "relax":
                    if float(first_snap.get("relaxtorquethreshold", -1.0)) <= 0.0 and not reported_relax_thresh:
                        unsupported.append(
                            UnsupportedItem(
                                st.line,
                                "Relax()",
                                "Relax",
                                "MuMax3 RelaxTorqueThreshold <= 0 uses adaptive energy+torque tightening; Fullmag uses fixed tolT=1e-6",
                                "partial",
                            )
                        )
                        reported_relax_thresh = True
                    relax_max_err, relax_dt_min, relax_dt_max = resolve_relax_step_bounds(
                        st.params_snapshot, grid=grid, cell=cell, reg_overrides=st_reg_ov
                    )
                    lines.append(
                        f"study.stages.add_relax(tolT={fmt_float(tol_t)}, max_steps=100000, "
                        f"relax_alpha=1.0, max_err={fmt_float(relax_max_err)}, "
                        f"dt_min={fmt_float(relax_dt_min)}, dt_max={fmt_float(relax_dt_max)}{constraints_arg})"
                    )
                    emitted_solver_stages += 1
                elif st.kind == "minimize":
                    if not reported_minimize_stop:
                        unsupported.append(
                            UnsupportedItem(
                                st.line,
                                "Minimize()",
                                "Minimize",
                                "MuMax3 MinimizerStop compares dimensionless max|dm| whereas Fullmag add_minimize uses tolT [T]",
                                "partial",
                            )
                        )
                        reported_minimize_stop = True
                    lines.append(
                        f"study.stages.add_minimize(tolT={fmt_float(min_stop)}, max_steps={min_steps}{constraints_arg})"
                    )
                    emitted_solver_stages += 1
                elif st.kind in {"run", "run_without_precession", "steps"}:
                    run_until_emit: float | None = None
                    if st.kind in {"run", "run_without_precession"}:
                        dur = float(st.duration_s or 0.0)
                        if dur > 0.0:
                            run_until_emit = dur
                        else:
                            unsupported.append(
                                UnsupportedItem(st.line, f"Run({dur})", "Run", "non-positive Run duration skipped", "partial")
                            )
                    else:
                        fdt = float(st.params_snapshot.get("fixdt", 0.0))
                        nsteps = int(st.steps_count or 0)
                        if fdt > 0.0 and nsteps > 0:
                            run_until_emit = nsteps * fdt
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
                    if run_until_emit is not None:
                        st_has_static_zeeman = (not needs_stage_drives) and _has_static_b_comp(cur_b)
                        st_has_any_drive = (
                            bool(state.b_ext_extra_terms)
                            or any("b_ext" in rp for rp in st_reg_ov)
                            or (_b_val_key(cur_b) != _b_val_key(Mx3Vector(0.0, 0.0, 0.0)))
                        )
                        sync_stage_observables(
                            lines,
                            st.kind,
                            st.params_snapshot,
                            obs_tracker,
                            unsupported,
                            obs_ctx,
                            has_static_zeeman=st_has_static_zeeman,
                            has_any_drive=st_has_any_drive,
                        )
                        lines.append(f"study.stages.add_run({fmt_float(run_until_emit)}{constraints_arg})")
                        emitted_solver_stages += 1
                        emitted_dynamic_stages += 1
                elif st.kind == "run_while":
                    lines.append("# RunWhile(...) skipped: no dynamic stage predicate in script-capture mode")
            if state.static_expects:
                emit_static_observables(lines, state.static_expects)
            elif emitted_dynamic_stages == 0:
                report_unconsumed_observables(
                    state,
                    obs_tracker,
                    unsupported,
                    obs_ctx,
                    has_demag=bool(first_snap.get("enabledemag", True)),
                    has_static_zeeman=has_static_zeeman,
                    has_any_drive=has_any_drive,
                )
        else:
            emit_observables(
                lines,
                state,
                unsupported,
                has_exchange=has_exchange,
                has_demag=bool(first_snap.get("enabledemag", True)),
                has_static_zeeman=has_static_zeeman,
                has_any_drive=has_any_drive,
                dind_num=dind_emit,
                dbulk_num=dbulk_emit,
                temp_num=temp_num,
            )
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
