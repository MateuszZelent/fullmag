"""Stateless CLI and payload bridge for FullMagValid native MuMax3 (.mx3) AST translation.

Runs identically on stdlib-only hosts (without numpy) and full solver environments via:
- ``PYTHONPATH=packages/fullmag-py/src/fullmag/importers python3 -B -m mx3.valid_bridge``
- ``PYTHONPATH=packages/fullmag-py/src python3 -B -m fullmag.importers.mx3.valid_bridge``
- ``python3 -B packages/fullmag-py/src/fullmag/importers/mx3/valid_bridge.py``
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass
import json
import math
from pathlib import Path
import re
import sys
from typing import Any, Sequence

if __package__ in (None, ""):
    _IMPORTERS_ROOT = str(Path(__file__).resolve().parents[1])
    if _IMPORTERS_ROOT not in sys.path:
        sys.path.insert(0, _IMPORTERS_ROOT)
    from mx3.ast_nodes import (
        BinaryOp,
        CallExpr,
        Expr,
        FloatLit,
        Ident,
        IndexExpr,
        IntLit,
        MethodCallExpr,
        Mx3InterpretError,
        Mx3SyntaxError,
        StringLit,
        UnaryOp,
    )
    from mx3.emitter import _SOLVER_STAGE_KINDS, emit_fullmag_script
    from mx3.interpreter import _Interpreter
    from mx3.interpreter_state import Mx3ModelState
    from mx3.parser import parse_mx3
    from mx3.stdlib import safe_int
    from mx3.values import Mx3Vector, SymbolicRuntimeValue, TimeExpr
else:
    from .ast_nodes import (
        BinaryOp,
        CallExpr,
        Expr,
        FloatLit,
        Ident,
        IndexExpr,
        IntLit,
        MethodCallExpr,
        Mx3InterpretError,
        Mx3SyntaxError,
        StringLit,
        UnaryOp,
    )
    from .emitter import _SOLVER_STAGE_KINDS, emit_fullmag_script
    from .interpreter import _Interpreter
    from .interpreter_state import Mx3ModelState
    from .parser import parse_mx3
    from .stdlib import safe_int
    from .values import Mx3Vector, SymbolicRuntimeValue, TimeExpr

_MU0 = 4.0 * math.pi * 1.0e-7
_CODE_SLUG_RE = re.compile(r"[^A-Z0-9]+")


def _slug_code(raw: str, fallback: str = "CONSTRUCT") -> str:
    cleaned = _CODE_SLUG_RE.sub("_", raw.upper()).strip("_")
    return cleaned or fallback


def _format_ast_expr(expr: Expr) -> str:
    if isinstance(expr, Ident):
        return expr.name
    if isinstance(expr, IntLit):
        return expr.raw if expr.raw else str(expr.value)
    if isinstance(expr, FloatLit):
        return expr.raw if expr.raw else str(expr.value)
    if isinstance(expr, StringLit):
        return json.dumps(expr.value)
    if isinstance(expr, UnaryOp):
        inner = _format_ast_expr(expr.operand)
        if isinstance(expr.operand, BinaryOp):
            return f"{expr.op}({inner})"
        return f"{expr.op}{inner}"
    if isinstance(expr, BinaryOp):
        left = _format_ast_expr(expr.left)
        right = _format_ast_expr(expr.right)
        if isinstance(expr.left, BinaryOp):
            left = f"({left})"
        if isinstance(expr.right, BinaryOp):
            right = f"({right})"
        return f"{left} {expr.op} {right}"
    if isinstance(expr, CallExpr):
        args_str = ", ".join(_format_ast_expr(a) for a in expr.args)
        return f"{expr.callee}({args_str})"
    if isinstance(expr, MethodCallExpr):
        recv = _format_ast_expr(expr.receiver)
        args_str = ", ".join(_format_ast_expr(a) for a in expr.args)
        return f"{recv}.{expr.method}({args_str})"
    if isinstance(expr, IndexExpr):
        return f"{_format_ast_expr(expr.target)}[{_format_ast_expr(expr.index)}]"
    return str(expr)


def _as_finite_float(val: Any) -> float | None:
    if isinstance(val, bool) or val is None:
        return None
    if isinstance(val, (int, float)):
        fval = float(val)
        return fval if math.isfinite(fval) else None
    return None


def _resolve_scalar_state_value(raw: Any, state: Mx3ModelState, snap: dict[str, Any]) -> float:
    if isinstance(raw, bool) or raw is None:
        return 0.0
    if isinstance(raw, (int, float)):
        fval = float(raw)
        return fval if math.isfinite(fval) else 0.0
    if isinstance(raw, TimeExpr):
        try:
            evaluated = raw.eval_at(
                0.0,
                lambda k: state.final_env.get(k.lower(), snap.get(k.lower(), state.globals_map.get(k.lower()))),
            )
            fval = float(evaluated)
            return fval if math.isfinite(fval) else 0.0
        except Exception:
            return 0.0
    return 0.0


@dataclass(frozen=True)
class _SampleMetadata:
    stage_count: int
    m_dirty_since_stage: bool
    seq: int


@dataclass(frozen=True)
class _CapturedExpectRecord:
    line: int
    callee_key: str
    label: str
    actual_expr_text: str
    actual_val: Any
    expected_val: Any
    tol_val: Any
    sampled_solver_stage_count: int
    solver_stage_count_at_call: int
    m_dirty_since_stage: bool
    dmi_active: bool


class _BridgeInterpreter(_Interpreter):
    """AST interpreter extension capturing evaluated Expect / ExpectV assertions."""

    def __init__(self, *, include_fork_symbols: bool = True) -> None:
        super().__init__(
            source_path=None,
            include_fork_symbols=include_fork_symbols,
            max_loop_iterations=100_000,
            max_statements=5_000_000,
        )
        self.captured_expects: list[_CapturedExpectRecord] = []
        self._sampled_by_id: dict[int, _SampleMetadata] = {}
        self._binary_op_by_id: dict[int, str] = {}
        self._pinned_sampled_values: list[Any] = []
        self._next_sample_seq: int = 0

    def _solver_stage_count(self) -> int:
        return sum(1 for st in self.state.stages if st.kind in _SOLVER_STAGE_KINDS)

    def _record_sample(self, obj: Any, meta: _SampleMetadata) -> None:
        self._pinned_sampled_values.append(obj)
        self._sampled_by_id[id(obj)] = meta

    def _alloc_sample_meta(self) -> _SampleMetadata:
        self._next_sample_seq += 1
        return _SampleMetadata(
            stage_count=self._solver_stage_count(),
            m_dirty_since_stage=bool(self.state.m_dirty_since_stage),
            seq=self._next_sample_seq,
        )

    def _min_sampled_stage(self, val: Any, default_stage: int) -> int:
        stages: list[int] = []

        def _walk(node: Any) -> None:
            meta = self._sampled_by_id.get(id(node))
            if meta is not None:
                stages.append(meta.stage_count)
                return
            if isinstance(node, SymbolicRuntimeValue):
                for child in node.children:
                    _walk(child)
            elif isinstance(node, Mx3Vector):
                for comp in (node.x, node.y, node.z):
                    _walk(comp)

        _walk(val)
        return min(stages) if stages else default_stage

    def _is_dmi_active_now(self) -> bool:
        dind = _resolve_scalar_state_value(
            self.state.globals_map.get("dind", 0.0), self.state, self.state.globals_map
        )
        dbulk = _resolve_scalar_state_value(
            self.state.globals_map.get("dbulk", 0.0), self.state, self.state.globals_map
        )
        if dind != 0.0 or dbulk != 0.0:
            return True
        for reg in self.state.regions.values():
            if _resolve_scalar_state_value(reg.params.get("dind", 0.0), self.state, self.state.globals_map) != 0.0:
                return True
            if _resolve_scalar_state_value(reg.params.get("dbulk", 0.0), self.state, self.state.globals_map) != 0.0:
                return True
        return any(c.kind in {"scale_dind", "inter_dind"} and c.value != 0.0 for c in self.state.couplings)

    def _eval_binary(self, expr: BinaryOp, *, deferred: bool) -> Any:
        res = super()._eval_binary(expr, deferred=deferred)
        if isinstance(res, SymbolicRuntimeValue):
            self._pinned_sampled_values.append(res)
            self._binary_op_by_id[id(res)] = expr.op
        return res

    def _eval_method_call(self, expr: MethodCallExpr, *, deferred: bool) -> Any:
        res = super()._eval_method_call(expr, deferred=deferred)
        mkey = expr.method.lower()
        if mkey in {"average", "get"} and res is not None:
            if mkey == "get" and isinstance(res, SymbolicRuntimeValue):
                if id(res) in self._sampled_by_id:
                    return res
                base_name = res.name[:-6] if res.name.lower().endswith(".get()") else res.name
                res = SymbolicRuntimeValue(
                    name=f"{base_name}.Get()",
                    ncomp=res.ncomp,
                    unit=res.unit,
                    kind="scalar" if res.ncomp == 1 else "vector",
                    children=(res,),
                    region_id=res.region_id,
                    comp_idx=res.comp_idx,
                    mesh_provider=res.mesh_provider,
                )
            meta = self._alloc_sample_meta()
            if id(res) not in self._sampled_by_id:
                self._record_sample(res, meta)
            if isinstance(res, Mx3Vector):
                for comp in (res.x, res.y, res.z):
                    if isinstance(comp, SymbolicRuntimeValue) and id(comp) not in self._sampled_by_id:
                        self._record_sample(comp, meta)
        return res

    def eval_expr(self, expr: Expr, *, deferred: bool = False) -> Any:
        if type(expr) is IndexExpr:
            target = self.eval_expr(expr.target, deferred=deferred)
            idx_val = self.eval_expr(expr.index, deferred=False)
            if isinstance(target, (Mx3Vector, SymbolicRuntimeValue)):
                try:
                    res = target[safe_int(idx_val)]
                except (TypeError, ValueError, Mx3InterpretError) as exc:
                    raise Mx3InterpretError(str(exc), line=expr.line) from exc
                parent_meta = self._sampled_by_id.get(id(target))
                if parent_meta is not None and isinstance(res, SymbolicRuntimeValue) and id(res) not in self._sampled_by_id:
                    self._record_sample(res, parent_meta)
                return res
        return super().eval_expr(expr, deferred=deferred)

    def _dispatch_concrete_engine_call(self, key: str, raw_name: str, args: list[Any], line: int) -> Any:
        # Keep malformed mesh arguments in the structured CLI error response.
        if key not in {"setgridsize", "setcellsize", "setmesh"}:
            return super()._dispatch_concrete_engine_call(key, raw_name, args, line)
        try:
            result = super()._dispatch_concrete_engine_call(key, raw_name, args, line)
        except (TypeError, ValueError, OverflowError, IndexError) as exc:
            raise Mx3InterpretError(f"{raw_name}: {exc}", line=line) from exc
        if self.state.cell_size and not all(math.isfinite(v) for v in self.state.cell_size):
            raise Mx3InterpretError("Cell dimensions must be finite", line=line)
        return result

    def _capture_harness_call(self, expr: CallExpr, args: list[Any]) -> None:
        super()._capture_harness_call(expr, args)
        key = expr.callee.lower()
        if key in {"expect", "expectv"} and len(args) == 4:
            stage_now = self._solver_stage_count()
            actual_val = args[1]
            sampled_stage = self._min_sampled_stage(actual_val, stage_now)
            self.captured_expects.append(
                _CapturedExpectRecord(
                    line=expr.line,
                    callee_key=key,
                    label=str(args[0]),
                    actual_expr_text=_format_ast_expr(expr.args[1]),
                    actual_val=actual_val,
                    expected_val=args[2],
                    tol_val=args[3],
                    sampled_solver_stage_count=sampled_stage,
                    solver_stage_count_at_call=stage_now,
                    m_dirty_since_stage=bool(self.state.m_dirty_since_stage),
                    dmi_active=self._is_dmi_active_now(),
                )
            )


def _extract_binary_op(node: SymbolicRuntimeValue, binary_op_by_id: dict[int, str]) -> str | None:
    if node.kind != "expr" or len(node.children) != 2:
        return None
    recorded = binary_op_by_id.get(id(node))
    if recorded is not None:
        return recorded
    left = node.children[0]
    if isinstance(left, SymbolicRuntimeValue):
        for left_prefix in (f"({left.name} ", f"({left!r} "):
            if node.name.startswith(left_prefix):
                rest = node.name[len(left_prefix) :]
                op_tok = rest.split(" ", 1)[0]
                if op_tok in {"+", "-", "*", "/"}:
                    return op_tok
    return None


def _is_etotal_get_snapshot(
    node: Any,
    sampled_by_id: dict[int, _SampleMetadata],
) -> _SampleMetadata | None:
    if not isinstance(node, SymbolicRuntimeValue):
        return None
    if node.name.replace(" ", "").lower() != "e_total.get()":
        return None
    return sampled_by_id.get(id(node))


def _is_valid_two_stage_energy_ratio(
    val: Any,
    *,
    total_solver_stages: int,
    sampled_by_id: dict[int, _SampleMetadata],
    binary_op_by_id: dict[int, str],
) -> bool:
    if total_solver_stages != 2:
        return False
    if not isinstance(val, SymbolicRuntimeValue):
        return False
    if val.kind != "expr" or val.name.lower() not in {"abs(...)", "fabs(...)"} or len(val.children) != 1:
        return False
    quotient = val.children[0]
    if not isinstance(quotient, SymbolicRuntimeValue):
        return False
    if _extract_binary_op(quotient, binary_op_by_id) != "/":
        return False
    num, den = quotient.children
    if not isinstance(num, SymbolicRuntimeValue) or not isinstance(den, SymbolicRuntimeValue):
        return False
    if _extract_binary_op(num, binary_op_by_id) != "-" or _extract_binary_op(den, binary_op_by_id) != "-":
        return False
    e2_1, e2_0 = num.children
    e1_1, e1_0 = den.children
    m1_0 = _is_etotal_get_snapshot(e1_0, sampled_by_id)
    m1_1 = _is_etotal_get_snapshot(e1_1, sampled_by_id)
    m2_0 = _is_etotal_get_snapshot(e2_0, sampled_by_id)
    m2_1 = _is_etotal_get_snapshot(e2_1, sampled_by_id)
    if m1_0 is None or m1_1 is None or m2_0 is None or m2_1 is None:
        return False
    return (
        m1_0.stage_count == 0
        and m1_1.stage_count == 1
        and not m1_1.m_dirty_since_stage
        and m2_0.stage_count == 1
        and m2_0.m_dirty_since_stage
        and m2_0.seq > m1_1.seq
        and m2_1.stage_count == 2
        and not m2_1.m_dirty_since_stage
    )


def _infer_observable_mapping(
    raw_label: str,
    expr_text: str,
    actual_val: Any,
    component: str | None,
    *,
    heterogeneous_ms: bool,
    dmi_active: bool,
    is_valid_energy_ratio: bool = False,
) -> dict[str, Any]:
    sym_name = actual_val.name if isinstance(actual_val, SymbolicRuntimeValue) else ""
    candidates = [
        c.replace(" ", "").lower()
        for c in (sym_name, expr_text)
        if isinstance(c, str) and c.strip()
    ]

    clean_key = re.sub(r"[^a-zA-Z0-9_]+", "_", raw_label.strip()).strip("_") or "expect"
    manual_key = f"expect:{raw_label}" if clean_key.lower().endswith("_final") else clean_key

    def _mag_key(axis_char: str) -> str:
        return f"m{axis_char}_volume_weighted" if heterogeneous_ms else f"m{axis_char}_final"

    if component is not None:
        comp_idx = {"x": "0", "y": "1", "z": "2"}[component]
        for cand in candidates:
            if cand in {"m", "m.average()", f"m.average()[{comp_idx}]"}:
                return {"observable_key": _mag_key(component), "unit": "1"}
        if isinstance(actual_val, Mx3Vector):
            sub = getattr(actual_val, component, None)
            if isinstance(sub, SymbolicRuntimeValue):
                sub_cand = sub.name.replace(" ", "").lower()
                if sub_cand == f"m.average()[{comp_idx}]":
                    return {"observable_key": _mag_key(component), "unit": "1"}
    else:
        for cand in candidates:
            m_axis = re.match(r"^m\.average\(\)\[([012])\]$", cand) or re.match(
                r"^m\.comp\(([012])\)\.average\(\)$", cand
            )
            if m_axis:
                axis_char = "xyz"[int(m_axis.group(1))]
                return {"observable_key": _mag_key(axis_char), "unit": "1"}

            m_energy = re.match(r"^e_(total|anis|exch|demag|zeeman)(?:\.get\(\))?$", cand)
            if m_energy:
                ekind = m_energy.group(1)
                if ekind == "exch" and dmi_active:
                    return {
                        "observable_key": manual_key,
                        "unit": "J",
                        "comparison_issue": (
                            "MuMax3 E_exch obejmuje wymianę i DMI. Fullmag zapisuje te energie oddzielnie."
                        ),
                    }
                energy_map = {
                    "total": "e_total_final",
                    "anis": "e_ani_final",
                    "exch": "e_ex_final",
                    "demag": "e_demag_final",
                    "zeeman": "e_ext_final",
                }
                return {"observable_key": energy_map[ekind], "unit": "J"}

        if is_valid_energy_ratio:
            return {"observable_key": "energy_ratio_R", "unit": "1"}

    primary = candidates[0] if candidates else ""
    if re.match(r"^b_\w+(?:\.average\(\))?(?:\[[012]\])?$", primary):
        unit = "T"
    elif re.match(r"^h_\w+(?:\.average\(\))?(?:\[[012]\])?$", primary):
        unit = "A/m"
    else:
        unit = "1"
    return {
        "observable_key": manual_key if component is None else f"{manual_key}_{component}",
        "unit": unit,
        "comparison_issue": "Brak odpowiadającej obserwabli Fullmaga dla tego wyrażenia MuMax3.",
    }


def _collect_region_material_tuples(state: Mx3ModelState) -> list[tuple[float, float, float]]:
    """Return (Ms [A/m], Aex [J/m], Ku1 [J/m^3]) across base body and painted regions."""
    solver_stages = [st for st in state.stages if st.kind in _SOLVER_STAGE_KINDS]
    first_snap = solver_stages[0].params_snapshot if solver_stages else state.globals_map

    base_ms = _resolve_scalar_state_value(first_snap.get("msat", state.globals_map.get("msat", 0.0)), state, first_snap)
    base_aex = _resolve_scalar_state_value(first_snap.get("aex", state.globals_map.get("aex", 0.0)), state, first_snap)
    base_ku1 = _resolve_scalar_state_value(first_snap.get("ku1", state.globals_map.get("ku1", 0.0)), state, first_snap)

    merged_regions: dict[int, dict[str, Any]] = {}
    if solver_stages and solver_stages[0].region_overrides_snapshot is not None:
        for rid, rparams in solver_stages[0].region_overrides_snapshot.items():
            merged_regions[rid] = dict(rparams)
    for rid, reg in state.regions.items():
        if rid not in merged_regions:
            merged_regions[rid] = dict(reg.params)

    tuples: list[tuple[float, float, float]] = []
    if 0 in merged_regions:
        rp0 = merged_regions[0]
        tuples.append(
            (
                _resolve_scalar_state_value(rp0["msat"], state, first_snap) if "msat" in rp0 else base_ms,
                _resolve_scalar_state_value(rp0["aex"], state, first_snap) if "aex" in rp0 else base_aex,
                _resolve_scalar_state_value(rp0["ku1"], state, first_snap) if "ku1" in rp0 else base_ku1,
            )
        )
    else:
        tuples.append((base_ms, base_aex, base_ku1))

    for rid in sorted(merged_regions):
        if rid == 0:
            continue
        rdef = state.regions.get(rid)
        if rdef is None or (not rdef.has_geometry and not rdef.cells):
            continue
        rp = merged_regions[rid]
        ms_r = _resolve_scalar_state_value(rp["msat"], state, first_snap) if "msat" in rp else base_ms
        aex_r = _resolve_scalar_state_value(rp["aex"], state, first_snap) if "aex" in rp else base_aex
        ku1_r = _resolve_scalar_state_value(rp["ku1"], state, first_snap) if "ku1" in rp else base_ku1
        tuples.append((ms_r, aex_r, ku1_r))

    return tuples


def _build_extracted_expects(
    records: Sequence[_CapturedExpectRecord],
    *,
    total_solver_stages: int,
    heterogeneous_ms: bool,
    sampled_by_id: dict[int, _SampleMetadata],
    binary_op_by_id: dict[int, str],
) -> list[dict[str, Any]]:
    out: list[dict[str, Any]] = []

    def _stage_issue(rec: _CapturedExpectRecord, *, is_valid_energy_ratio: bool = False) -> str | None:
        if total_solver_stages == 0:
            return "Źródło nie wykonuje etapu odpowiadającego końcowemu wynikowi Fullmaga."
        if rec.solver_stage_count_at_call < total_solver_stages:
            return "Odczyt pochodzi sprzed ostatniego etapu i wymaga wyniku z tamtego etapu."
        if not is_valid_energy_ratio and rec.sampled_solver_stage_count < total_solver_stages:
            return "Odczyt pochodzi sprzed ostatniego etapu i wymaga wyniku z tamtego etapu."
        if rec.m_dirty_since_stage:
            return "Odczyt następuje po zmianie stanu, której nie obejmuje ostatni wynik Fullmaga."
        return None

    for rec in records:
        tol = _as_finite_float(rec.tol_val)

        if rec.callee_key == "expectv":
            timing_issue = _stage_issue(rec)
            vec_tuple: tuple[float | None, float | None, float | None] = (None, None, None)
            if isinstance(rec.expected_val, Mx3Vector):
                vec_tuple = (
                    _as_finite_float(rec.expected_val.x),
                    _as_finite_float(rec.expected_val.y),
                    _as_finite_float(rec.expected_val.z),
                )
            elif isinstance(rec.expected_val, (tuple, list)) and len(rec.expected_val) == 3:
                vec_tuple = (
                    _as_finite_float(rec.expected_val[0]),
                    _as_finite_float(rec.expected_val[1]),
                    _as_finite_float(rec.expected_val[2]),
                )
            for idx, comp in enumerate(("x", "y", "z")):
                mapped = _infer_observable_mapping(
                    rec.label,
                    rec.actual_expr_text,
                    rec.actual_val,
                    comp,
                    heterogeneous_ms=heterogeneous_ms,
                    dmi_active=rec.dmi_active,
                )
                item: dict[str, Any] = {
                    "line": rec.line,
                    "label": f"{rec.label or 'expectv'}[{idx}]",
                    "actual_expr": f"{rec.actual_expr_text}[{idx}]",
                    "expected_value": vec_tuple[idx],
                    "tolerance": tol,
                    "kind": "vector_component",
                    "component": comp,
                    "observable_key": mapped["observable_key"],
                    "unit": mapped["unit"],
                }
                issue = mapped.get("comparison_issue") or timing_issue
                if issue:
                    item["comparison_issue"] = issue
                out.append(item)
        else:
            is_valid_ratio = _is_valid_two_stage_energy_ratio(
                rec.actual_val,
                total_solver_stages=total_solver_stages,
                sampled_by_id=sampled_by_id,
                binary_op_by_id=binary_op_by_id,
            )
            timing_issue = _stage_issue(rec, is_valid_energy_ratio=is_valid_ratio)
            expected_scalar = _as_finite_float(rec.expected_val)
            mapped = _infer_observable_mapping(
                rec.label,
                rec.actual_expr_text,
                rec.actual_val,
                None,
                heterogeneous_ms=heterogeneous_ms,
                dmi_active=rec.dmi_active,
                is_valid_energy_ratio=is_valid_ratio,
            )
            item = {
                "line": rec.line,
                "label": rec.label or "expect",
                "actual_expr": rec.actual_expr_text,
                "expected_value": expected_scalar,
                "tolerance": tol,
                "kind": "scalar",
                "component": None,
                "observable_key": mapped["observable_key"],
                "unit": mapped["unit"],
            }
            issue = mapped.get("comparison_issue") or timing_issue
            if issue:
                item["comparison_issue"] = issue
            out.append(item)

    return out


def build_valid_bridge_payload(
    mx3_source: str,
    *,
    study_name: str = "mx3_import",
) -> dict[str, Any]:
    """Parse, interpret, and emit a canonical Fullmag study + v4 fidelity metadata."""
    clean_study_name = study_name.strip() or "mx3_import"
    try:
        program = parse_mx3(mx3_source)
        interp = _BridgeInterpreter(include_fork_symbols=True)
        state = interp.execute_program(program)
    except (Mx3SyntaxError, Mx3InterpretError) as exc:
        err_code = "MX3_SYNTAX_ERROR" if isinstance(exc, Mx3SyntaxError) else "MX3_INTERPRET_ERROR"
        err_line = getattr(exc, "line", 0)
        diag: dict[str, Any] = {
            "code": err_code,
            "construct": "parse_or_interpret",
            "message": str(exc),
            "severity": "unsupported",
        }
        if isinstance(err_line, int) and err_line > 0:
            diag["line"] = err_line
        msg = f"Translated .mx3 script is not runnable: {exc}"
        return {
            "canonical_python_script": (
                '"""Auto-translated from MuMax3 (.mx3) into canonical Fullmag Python DSL."""\n\n'
                f"raise SystemExit({msg!r})\n"
            ),
            "extracted_expects": [],
            "fidelity_diagnostics": [diag],
            "fidelity_status": "blocked_by_fidelity",
            "geometry_summary": {
                "grid_size": None,
                "cell_size_m": None,
                "pbc_repetitions": [0, 0, 0],
                "shape_kind": None,
                "region_count": 0,
                "stages_detected": 0,
                "ast_valid": True,
                "runnable": False,
            },
            "characteristic_lengths_nm": {
                "l_ex_nm": None,
                "delta_w_nm": None,
            },
            "heterogeneous_ms": False,
            "translator_source": "fullmag_importer",
        }

    result = emit_fullmag_script(state, study_name=clean_study_name)
    canonical_script = result.script.replace(
        "gamma=175950000000.0 * 4e-7 * math.pi",
        "gamma=1.7595e11 * 4e-7 * math.pi",
    )

    region_tuples = _collect_region_material_tuples(state)
    active_region_ms_values = [ms for (ms, _aex, _ku1) in region_tuples if ms > 0.0]
    heterogeneous_ms = len({round(ms, 6) for ms in active_region_ms_values if ms > 0.0}) > 1

    l_ex_candidates = [
        math.sqrt((2.0 * aex) / (_MU0 * ms * ms)) * 1.0e9
        for (ms, aex, _ku1) in region_tuples
        if ms > 0.0 and aex > 0.0
    ]
    delta_w_candidates = [
        math.sqrt(aex / abs(ku1)) * 1.0e9
        for (_ms, aex, ku1) in region_tuples
        if abs(ku1) > 0.0 and aex > 0.0
    ]
    l_ex_nm = min(l_ex_candidates) if l_ex_candidates else None
    delta_w_nm = min(delta_w_candidates) if delta_w_candidates else None

    fidelity_diagnostics: list[dict[str, Any]] = []
    seen_unsupported_messages: set[str] = set()
    seen_unsupported_symbols: set[str] = set()

    for item in result.unsupported:
        status = str(item.get("status", "unsupported"))
        severity = "partial" if status == "partial" else "unsupported"
        symbol = str(item.get("symbol", "")).strip()
        construct = str(item.get("text", "")).strip()
        message = str(item.get("reason", "")).strip()
        line_val = int(item.get("line", 0) or 0)
        prefix = "MX3_PARTIAL" if severity == "partial" else "MX3_UNSUPPORTED"
        diag_item: dict[str, Any] = {
            "code": f"{prefix}_{_slug_code(symbol or construct)}",
            "message": message,
            "severity": severity,
        }
        if line_val > 0:
            diag_item["line"] = line_val
        if construct:
            diag_item["construct"] = construct
        if symbol:
            diag_item["symbol"] = symbol
        fidelity_diagnostics.append(diag_item)
        if severity == "unsupported":
            if message:
                seen_unsupported_messages.add(message)
            if symbol:
                seen_unsupported_symbols.add(symbol.lower())

    for blocker in result.blockers:
        b_msg = str(blocker).strip()
        if not b_msg or b_msg in seen_unsupported_messages:
            continue
        seen_unsupported_messages.add(b_msg)
        fidelity_diagnostics.append(
            {
                "code": "MX3_TRANSLATION_BLOCKER",
                "construct": "blocker",
                "message": b_msg,
                "severity": "unsupported",
            }
        )

    for sym in result.unknown_symbols:
        s_clean = str(sym).strip()
        if not s_clean or s_clean.lower() in seen_unsupported_symbols:
            continue
        seen_unsupported_symbols.add(s_clean.lower())
        fidelity_diagnostics.append(
            {
                "code": f"MX3_UNKNOWN_SYMBOL_{_slug_code(s_clean, 'UNKNOWN')}",
                "construct": s_clean,
                "symbol": s_clean,
                "message": f"unknown symbol '{s_clean}'",
                "severity": "unsupported",
            }
        )

    for warn in result.warnings:
        w_msg = str(warn).strip()
        if not w_msg:
            continue
        fidelity_diagnostics.append(
            {
                "code": "MX3_APPROXIMATED_WARNING",
                "construct": "warning",
                "message": w_msg,
                "severity": "approximated",
            }
        )

    if any(d["severity"] in ("unsupported", "diverged") for d in fidelity_diagnostics):
        fidelity_status = "blocked_by_fidelity"
    elif fidelity_diagnostics:
        fidelity_status = "warning"
    else:
        fidelity_status = "verified"

    solver_stages_count = sum(1 for st in state.stages if st.kind in _SOLVER_STAGE_KINDS)
    bindings = []
    if state.static_expects and result.runnable:
        # Static stages are materialized at the end of interpretation. Use the
        # exact bindings used by the emitter, including aliases of prior samples.
        extracted_expects = []
        # The standalone Windows Hub can use Python 3.9, before zip(strict=...).
        if len(state.static_expects) != len(interp.captured_expects):
            raise ValueError("Static field bindings and captured expectations must correspond one-to-one")
        for item, rec in zip(state.static_expects, interp.captured_expects):
            extracted_expects.append({
                "line": item.line, "label": item.label, "actual_expr": rec.actual_expr_text,
                "kind": "scalar", "component": "xyz"[item.component],
                "expected_value": item.expected_value, "tolerance": item.tolerance,
                "observable_key": item.observable_key, "unit": "T",
            })
            bindings.append({
                "key": item.observable_key, "stage_id": item.stage_id,
                "axis": item.component, "m": list(item.direction),
            })
    else:
        extracted_expects = _build_extracted_expects(
            interp.captured_expects,
            total_solver_stages=solver_stages_count,
            heterogeneous_ms=heterogeneous_ms,
            sampled_by_id=interp._sampled_by_id,
            binary_op_by_id=interp._binary_op_by_id,
        )
        if interp._static_demag.first_line and not result.runnable:
            for entry in extracted_expects:
                entry.pop("observable_key", None)
                entry["comparison_issue"] = "Nie można potwierdzić statycznego pomiaru B_demag dla tego źródła."

    painted_region_count = sum(
        1 for rid, rdef in state.regions.items() if rid == 0 or rdef.has_geometry or bool(rdef.cells)
    )
    geometry_summary: dict[str, Any] = {
        "grid_size": list(state.grid_size) if state.grid_size is not None else None,
        "cell_size_m": list(state.cell_size) if state.cell_size is not None else None,
        "pbc_repetitions": list(state.pbc),
        "shape_kind": state.geom_shape.kind if state.geom_shape is not None else "Box",
        "region_count": painted_region_count,
        "stages_detected": int(result.coverage_summary.get("stages_count", solver_stages_count)),
        "ast_valid": result.ast_valid,
        "runnable": result.runnable,
    }

    if bindings:
        geometry_summary["static_probes_detected"] = solver_stages_count

    return {
        "canonical_python_script": canonical_script,
        **({"static_demag_bindings": bindings} if bindings else {}),
        "extracted_expects": extracted_expects,
        "fidelity_diagnostics": fidelity_diagnostics,
        "fidelity_status": fidelity_status,
        "geometry_summary": geometry_summary,
        "characteristic_lengths_nm": {
            "l_ex_nm": l_ex_nm,
            "delta_w_nm": delta_w_nm,
        },
        "heterogeneous_ms": heterogeneous_ms,
        "translator_source": "fullmag_importer",
    }


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="python3 -m fullmag.importers.mx3.valid_bridge",
        description="Translate MuMax3 (.mx3) source from stdin into FullMagValid JSON payload.",
    )
    parser.add_argument(
        "--study-name",
        default=None,
        help="Study slug emitted into fm.study(<study_name>).",
    )
    return parser


def main(argv: Sequence[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(list(argv) if argv is not None else None)
    # Node writes UTF-8 bytes to the pipe regardless of the Windows ANSI code page.
    if not sys.stdin.isatty() and hasattr(sys.stdin, "reconfigure"):
        sys.stdin.reconfigure(encoding="utf-8-sig")
    raw_input = sys.stdin.read()
    mx3_source = raw_input
    study_name = args.study_name or "mx3_import"

    # Also accept JSON envelope {"mx3_source": "...", "study_name"?: "..."} if piped by legacy RPC callers
    if raw_input.lstrip().startswith("{"):
        try:
            parsed = json.loads(raw_input)
            if isinstance(parsed, dict) and isinstance(parsed.get("mx3_source"), str):
                mx3_source = parsed["mx3_source"]
                if args.study_name is None:
                    opts = parsed.get("options")
                    opt_name = (
                        parsed.get("study_name")
                        or (opts.get("study_name") if isinstance(opts, dict) else None)
                    )
                    if isinstance(opt_name, str) and opt_name.strip():
                        study_name = opt_name.strip()
        except ValueError:
            pass

    payload = build_valid_bridge_payload(mx3_source, study_name=study_name)
    sys.stdout.write(json.dumps(payload))
    sys.stdout.write("\n")
    return 0


__all__ = ["build_parser", "build_valid_bridge_payload", "main"]


if __name__ == "__main__":
    raise SystemExit(main())
