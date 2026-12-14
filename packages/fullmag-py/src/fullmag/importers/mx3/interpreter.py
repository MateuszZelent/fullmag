"""AST interpreter for MuMax3 (.mx3) scripts into Mx3ModelState."""

from __future__ import annotations

import copy
import math
from pathlib import Path
import time
from typing import Any

from .ast_nodes import (
    AssignStmt,
    BinaryOp,
    BlockStmt,
    CallExpr,
    EmptyStmt,
    Expr,
    ExprStmt,
    FloatLit,
    ForStmt,
    Ident,
    IfStmt,
    IncDecStmt,
    IndexExpr,
    IntLit,
    MethodCallExpr,
    Mx3InterpretError,
    Program,
    SourceDirective,
    Stmt,
    StringLit,
    UnaryOp,
)
from .interpreter_assets import eval_csv_points
from .interpreter_ops import _InterpreterOpsMixin
from .interpreter_state import (
    _COMPAT_MESH_VARS,
    _DEFERRED_CAPABLE_LVALUES,
    _ENUM_READONLIES,
    _GLOBAL_SCALAR_OR_BOOL_VARS,
    _GLOBAL_VECTOR_VARS,
    _HARNESS_FUNCS,
    _READONLY_SCALAR_FIELDS,
    _READONLY_SCALAR_VALS,
    _READONLY_VECTOR_FIELDS,
    _READONLY_VECTOR_VALS,
    _SCALAR_EXCITATIONS,
    _SCALAR_PARAMS,
    _VECTOR_EXCITATIONS,
    _VECTOR_PARAMS,
    AbsorbingBoundaryDef,
    ExchangeCouplingDef,
    FieldAddTerm,
    Mx3ModelState,
    RegionDef,
    StageEvent,
    UnsupportedItem,
    _default_globals,
)
from .registry import API_REGISTRY, lookup_symbol
from .static_probes import StaticDemagProbes
from .stdlib import STDLIB_FUNCS, call_stdlib, safe_int
from .values import (
    CallTimeExpr,
    Mx3Callable,
    Mx3Config,
    Mx3Mesh,
    Mx3Vector,
    SymbolicRuntimeValue,
    TimeExpr,
    TimeVarExpr,
    VarRefExpr,
    as_time_expr,
    is_time_dependent,
    symbolic_binary,
    symbolic_unary,
)


class _Interpreter(_InterpreterOpsMixin):
    """Tree-walking interpreter for parsed MuMax3 AST."""

    def __init__(
        self,
        *,
        source_path: Path | None,
        include_fork_symbols: bool,
        max_loop_iterations: int,
        max_statements: int,
    ) -> None:
        self.state = Mx3ModelState(
            source_path=source_path,
            globals_map=_default_globals(),
        )
        self.include_fork = include_fork_symbols
        self.max_loop_iterations = max_loop_iterations
        self.max_statements = max_statements
        self.stmt_count = 0
        self._has_solver_stage = False
        self._static_demag = StaticDemagProbes()
        self.scopes: list[dict[str, Any]] = [{}]
        self.rng_state: dict[str, Any] = {}
        self.start_wall = time.monotonic()
        self._known_symbols_cache: set[str] = set()
        self._unknown_symbols_cache: set[str] = set()
        self._proxy_cache: dict[str, Any] = {}

    def _record_symbol(self, name: str, line: int, text: str) -> bool:
        key = name.lower()
        if key in self._known_symbols_cache:
            return True
        if key in self._unknown_symbols_cache:
            return False
        spec = lookup_symbol(name, include_fork=self.include_fork)
        if spec is None:
            self._unknown_symbols_cache.add(key)
            self.state.unknown_symbols.add(name)
            self.state.unsupported.append(
                UnsupportedItem(
                    line=line,
                    text=text,
                    symbol=name,
                    reason=(
                        f"unknown symbol '{name}'"
                        if self.include_fork
                        else f"symbol '{name}' unavailable in strict upstream mode"
                    ),
                    status="unsupported",
                )
            )
            return False
        self._known_symbols_cache.add(key)
        self.state.symbols_used.add(spec.name)
        return True

    def _lookup_user_scope(self, key: str) -> tuple[bool, Any]:
        for scope in reversed(self.scopes):
            if key in scope:
                return True, scope[key]
        return False, None

    def _resolve_var_for_fix(self, name: str) -> Any:
        key = name.lower()
        found, val = self._lookup_user_scope(key)
        if found:
            return val
        if key in self.state.globals_map:
            return self.state.globals_map[key]
        return None

    def _current_mesh(self) -> Mx3Mesh:
        return Mx3Mesh(
            size=self.state.grid_size or (1, 1, 1),
            cell_size=self.state.cell_size or (1.0, 1.0, 1.0),
            pbc=self.state.pbc,
        )

    def _index2coord(self, ix: int, iy: int, iz: int) -> Mx3Vector:
        nx, ny, nz = self.state.grid_size or (1, 1, 1)
        cx, cy, cz = self.state.cell_size or (1.0, 1.0, 1.0)
        shift_x = float(self.state.globals_map.get("totalshift", 0.0))
        x = cx * (float(ix) - 0.5 * (nx - 1)) - shift_x
        y = cy * (float(iy) - 0.5 * (ny - 1))
        z = cz * (float(iz) - 0.5 * (nz - 1))
        return Mx3Vector(x, y, z)

    def _eval_quantity_val(self, val: Any) -> Any:
        if isinstance(val, TimeExpr):
            return val.eval_at(
                self.state.current_time_s,
                self._resolve_var_for_fix,
                self._call_stdlib_concrete,
            )
        if isinstance(val, Mx3Vector):
            return val.eval_at(
                self.state.current_time_s,
                self._resolve_var_for_fix,
                self._call_stdlib_concrete,
            )
        return val

    def _call_stdlib_concrete(self, name: str, args: tuple[Any, ...]) -> Any:
        if name in self.state.datafiles:
            meta = self.state.datafiles[name]
            return eval_csv_points(
                meta.get("points", []),
                str(meta.get("method", "linear")),
                float(args[0]),
            )
        found, local_val = self._lookup_user_scope(name.lower())
        if found and isinstance(local_val, Mx3Callable):
            return local_val(*args)
        return call_stdlib(
            name,
            args,
            rng_state=self.rng_state,
            symbolic_lift=lambda fn, a: CallTimeExpr(fn, tuple(as_time_expr(x) for x in a)),
        )

    def _symbolic_lift(self, fn: str, args: tuple[Any, ...]) -> Any:
        if any(isinstance(a, SymbolicRuntimeValue) for a in args):
            return SymbolicRuntimeValue(
                name=f"{fn}(...)",
                ncomp=1,
                kind="expr",
                children=tuple(args),
            )
        return CallTimeExpr(fn, tuple(as_time_expr(a) for a in args))

    def _make_engine_value(self, key: str, line: int) -> Any:
        if key == "t":
            return self.state.current_time_s
        if key == "pi":
            return math.pi
        if key == "inf":
            return math.inf
        if key == "mu0":
            return 4.0 * math.pi * 1e-7
        if key == "true":
            return True
        if key == "false":
            return False
        if key == "nregion":
            return 256
        if key in _ENUM_READONLIES:
            return _ENUM_READONLIES[key]
        if key in _COMPAT_MESH_VARS:
            return self._get_compat_mesh(key)
        if key in self._proxy_cache:
            return self._proxy_cache[key]
        if key == "m":
            proxy = self._make_m_proxy()
            self._proxy_cache[key] = proxy
            return proxy
        if key == "geom":
            proxy = self._make_geom_proxy()
            self._proxy_cache[key] = proxy
            return proxy
        if key == "regions":
            proxy = self._make_regions_proxy()
            self._proxy_cache[key] = proxy
            return proxy
        if key in _SCALAR_PARAMS or key in _SCALAR_EXCITATIONS:
            proxy = self._make_scalar_param_proxy(key)
            self._proxy_cache[key] = proxy
            return proxy
        if key in _VECTOR_PARAMS or key in _VECTOR_EXCITATIONS:
            proxy = self._make_vector_param_proxy(key)
            self._proxy_cache[key] = proxy
            return proxy
        if key in self.state.globals_map:
            return self._eval_quantity_val(self.state.globals_map[key])
        if key in _READONLY_SCALAR_VALS:
            proxy = SymbolicRuntimeValue(key, 1, "", "scalar_value", mesh_provider=self._current_mesh)
            self._proxy_cache[key] = proxy
            return proxy
        if key in _READONLY_VECTOR_VALS:
            proxy = SymbolicRuntimeValue(key, 3, "m", "vector_value", mesh_provider=self._current_mesh)
            self._proxy_cache[key] = proxy
            return proxy
        if key in _READONLY_SCALAR_FIELDS:
            proxy = SymbolicRuntimeValue(key, 1, "", "scalar_field", mesh_provider=self._current_mesh)
            self._proxy_cache[key] = proxy
            return proxy
        if key in _READONLY_VECTOR_FIELDS:
            proxy = SymbolicRuntimeValue(key, 3, "", "vector_field", mesh_provider=self._current_mesh)
            self._proxy_cache[key] = proxy
            return proxy
        return SymbolicRuntimeValue(key, 1, "", "unknown", mesh_provider=self._current_mesh)

    def _make_scalar_param_proxy(self, key: str) -> SymbolicRuntimeValue:
        def _avg() -> Any:
            return self._eval_quantity_val(self.state.globals_map.get(key, 0.0))

        def _reg(rid: int) -> SymbolicRuntimeValue:
            def _r_avg() -> Any:
                reg = self.state.regions.get(rid)
                if reg and key in reg.params:
                    return self._eval_quantity_val(reg.params[key])
                return _avg()

            return SymbolicRuntimeValue(
                f"{key}.Region({rid})",
                1,
                "",
                "scalar_field",
                region_id=rid,
                avg_provider=_r_avg,
                mesh_provider=self._current_mesh,
            )

        return SymbolicRuntimeValue(
            key,
            1,
            "",
            "scalar_param",
            eval_fn=_avg,
            avg_provider=_avg,
            region_provider=_reg,
            mesh_provider=self._current_mesh,
        )

    def _make_vector_param_proxy(self, key: str) -> SymbolicRuntimeValue:
        def _avg() -> Any:
            return self._eval_quantity_val(self.state.globals_map.get(key, Mx3Vector(0.0, 0.0, 0.0)))

        def _reg(rid: int) -> SymbolicRuntimeValue:
            def _r_avg() -> Any:
                reg = self.state.regions.get(rid)
                if reg and key in reg.params:
                    return self._eval_quantity_val(reg.params[key])
                return _avg()

            return SymbolicRuntimeValue(
                f"{key}.Region({rid})",
                3,
                "",
                "vector_field",
                region_id=rid,
                avg_provider=_r_avg,
                mesh_provider=self._current_mesh,
            )

        return SymbolicRuntimeValue(
            key,
            3,
            "",
            "vector_param",
            eval_fn=_avg,
            avg_provider=_avg,
            region_provider=_reg,
            mesh_provider=self._current_mesh,
        )

    def _make_m_proxy(self) -> SymbolicRuntimeValue:
        def _avg() -> Any:
            if not self.state.m_evolved:
                init = self.state.m_initial
                if isinstance(init, Mx3Config) and init.kind == "Uniform" and not init.overlays:
                    mx, my, mz = (float(v) for v in init.args)
                    norm = math.sqrt(mx * mx + my * my + mz * mz)
                    if norm > 0:
                        return Mx3Vector(mx / norm, my / norm, mz / norm)
            return Mx3Vector(
                SymbolicRuntimeValue("m.Average()[0]", 1, "", "scalar"),
                SymbolicRuntimeValue("m.Average()[1]", 1, "", "scalar"),
                SymbolicRuntimeValue("m.Average()[2]", 1, "", "scalar"),
            )

        def _cell(ix: int, iy: int, iz: int) -> Any:
            if not self.state.m_evolved:
                init = self.state.m_initial
                if isinstance(init, Mx3Config) and init.kind == "Uniform" and not init.overlays:
                    if self.state.geom_shape is not None:
                        coord = self._index2coord(ix, iy, iz)
                        if not self.state.geom_shape.contains(float(coord.x), float(coord.y), float(coord.z)):
                            return Mx3Vector(0.0, 0.0, 0.0)
                    mx, my, mz = (float(v) for v in init.args)
                    norm = math.sqrt(mx * mx + my * my + mz * mz)
                    if norm > 0:
                        return Mx3Vector(mx / norm, my / norm, mz / norm)
            return Mx3Vector(
                SymbolicRuntimeValue(f"m.GetCell({ix},{iy},{iz})[0]", 1, "", "scalar"),
                SymbolicRuntimeValue(f"m.GetCell({ix},{iy},{iz})[1]", 1, "", "scalar"),
                SymbolicRuntimeValue(f"m.GetCell({ix},{iy},{iz})[2]", 1, "", "scalar"),
            )

        return SymbolicRuntimeValue(
            "m",
            3,
            "",
            "magnetization",
            avg_provider=_avg,
            cell_provider=_cell,
            mesh_provider=self._current_mesh,
        )

    def _make_geom_proxy(self) -> SymbolicRuntimeValue:
        def _cell(ix: int, iy: int, iz: int) -> float:
            if self.state.geom_shape is None:
                return 1.0
            coord = self._index2coord(ix, iy, iz)
            return 1.0 if self.state.geom_shape.contains(float(coord.x), float(coord.y), float(coord.z)) else 0.0

        def _avg() -> float:
            if self.state.geom_shape is None:
                return 1.0
            nx, ny, nz = self.state.grid_size or (1, 1, 1)
            total = nx * ny * nz
            if total > 32_768:
                return 1.0
            hits = 0
            for iz in range(nz):
                for iy in range(ny):
                    for ix in range(nx):
                        coord = self._index2coord(ix, iy, iz)
                        if self.state.geom_shape.contains(float(coord.x), float(coord.y), float(coord.z)):
                            hits += 1
            return hits / total if total else 1.0

        return SymbolicRuntimeValue(
            "geom",
            1,
            "",
            "geom",
            avg_provider=_avg,
            cell_provider=_cell,
            mesh_provider=self._current_mesh,
        )

    def _region_at(self, ix: int, iy: int, iz: int) -> int:
        coord = self._index2coord(ix, iy, iz)
        x, y, z = float(coord.x), float(coord.y), float(coord.z)
        matched = 0
        if self.state.region_paint_ops:
            for rid, shape, _line in self.state.region_paint_ops:
                if shape.kind == "Cell" and len(shape.args) >= 3:
                    if (ix, iy, iz) == (int(shape.args[0]), int(shape.args[1]), int(shape.args[2])):
                        matched = rid
                elif shape.contains(x, y, z):
                    matched = rid
            return matched
        for rid, rdef in self.state.regions.items():
            if (ix, iy, iz) in rdef.cells or (rdef.has_geometry and rdef.shape.contains(x, y, z)):
                matched = rid
        return matched

    def _make_regions_proxy(self) -> SymbolicRuntimeValue:
        return SymbolicRuntimeValue(
            "regions",
            1,
            "",
            "regions",
            cell_provider=self._region_at,
            mesh_provider=self._current_mesh,
        )

    def _snapshot_stage(
        self,
        kind: str,
        line: int,
        *,
        duration_s: float | None = None,
        steps_count: int | None = None,
        run_while_cond: Any = None,
        save_target: str | None = None,
        save_filename: str | None = None,
        start_time_s: float | None = None,
    ) -> None:
        snap = copy.deepcopy(self.state.globals_map)
        snap["solver_id"] = self.state.solver_id
        snap["pbc"] = self.state.pbc
        snap["b_ext_extra_count"] = len(self.state.b_ext_extra_terms)
        snap["m_reassigned"] = self.state.m_dirty_since_stage
        snap["m_initial"] = copy.deepcopy(self.state.m_initial)
        snap["table_autosave_period"] = self.state.table_autosave_period
        snap["table_add"] = list(self.state.table_add)
        snap["table_add_vars"] = list(self.state.table_add_vars)
        snap["auto_saves"] = list(self.state.auto_saves)
        snap["auto_snapshots"] = list(self.state.auto_snapshots)
        snap["therm_seed"] = self.state.therm_seed
        snap["alpha_explicit"] = self.state.alpha_explicit
        snap["assigned_vars"] = set(self.state.assigned_vars)
        reg_snap = {
            rid: copy.deepcopy(rdef.params)
            for rid, rdef in self.state.regions.items()
            if rdef.params
        }
        self.state.stages.append(
            StageEvent(
                kind=kind,
                line=line,
                duration_s=duration_s,
                steps_count=steps_count,
                run_while_cond=run_while_cond,
                save_target=save_target,
                save_filename=save_filename,
                params_snapshot=snap,
                region_overrides_snapshot=reg_snap,
                start_time_s=self.state.current_time_s if start_time_s is None else float(start_time_s),
            )
        )
        if kind in {"relax", "minimize", "run", "steps", "run_while", "run_without_precession"}:
            # A save or table event does not consume a pending solver-stage reset.
            self._has_solver_stage = True
            self.state.m_dirty_since_stage = False
            self.state.m_evolved = True

    def execute_program(self, program: Program) -> Mx3ModelState:
        for stmt in program.stmts:
            self.exec_stmt(stmt)
        self.state.final_env = dict(self.scopes[0])
        self._static_demag.finish(self.state)
        return self.state

    def _tick_stmt(self, line: int) -> None:
        self.stmt_count += 1
        if self.stmt_count > self.max_statements:
            raise Mx3InterpretError(
                f"Exceeded maximum executed statement limit ({self.max_statements})",
                line=line,
            )

    def exec_stmt(self, stmt: Stmt) -> None:
        self._tick_stmt(stmt.line)
        if isinstance(stmt, EmptyStmt):
            return
        if isinstance(stmt, SourceDirective):
            self.state.symbols_used.add("source")
            self.state.unsupported.append(
                UnsupportedItem(
                    line=stmt.line,
                    text=f"source({stmt.path!r})",
                    symbol="source",
                    reason=f"included script {stmt.path!r} was not resolved",
                    status="unsupported",
                )
            )
            return
        if isinstance(stmt, BlockStmt):
            self.scopes.append({})
            try:
                for inner in stmt.stmts:
                    self.exec_stmt(inner)
            finally:
                self.scopes.pop()
            return
        if isinstance(stmt, AssignStmt):
            self.exec_assign(stmt)
            return
        if isinstance(stmt, IncDecStmt):
            self.exec_incdec(stmt)
            return
        if isinstance(stmt, ExprStmt):
            self.eval_expr(stmt.expr)
            return
        if isinstance(stmt, IfStmt):
            self.exec_if(stmt)
            return
        if isinstance(stmt, ForStmt):
            self.exec_for(stmt)
            return
        raise Mx3InterpretError(f"Unsupported AST statement: {type(stmt).__name__}", line=stmt.line)

    def exec_if(self, stmt: IfStmt) -> None:
        self.scopes.append({})
        try:
            cond_val = self.eval_expr(stmt.cond)
            if isinstance(cond_val, SymbolicRuntimeValue):
                self.state.unsupported.append(
                    UnsupportedItem(
                        line=stmt.line,
                        text="if <runtime_condition>",
                        symbol="if",
                        reason="conditional branch depends on simulation runtime value",
                        status="partial",
                    )
                )
                take_then = False
            else:
                take_then = bool(cond_val)
            if take_then:
                for inner in stmt.then_block.stmts:
                    self.exec_stmt(inner)
            elif stmt.else_branch is not None:
                self.exec_stmt(stmt.else_branch)
        finally:
            self.scopes.pop()

    def exec_for(self, stmt: ForStmt) -> None:
        self.scopes.append({})
        try:
            if stmt.init is not None:
                self.exec_stmt(stmt.init)
            iterations = 0
            body_scope: dict[str, Any] = {}
            body_stmts = stmt.body.stmts
            while True:
                if stmt.cond is not None:
                    cond_val = self.eval_expr(stmt.cond)
                    if isinstance(cond_val, SymbolicRuntimeValue):
                        self.state.unsupported.append(
                            UnsupportedItem(
                                line=stmt.line,
                                text="for <runtime_condition>",
                                symbol="for",
                                reason="loop condition depends on simulation runtime value",
                                status="partial",
                            )
                        )
                        break
                    if not bool(cond_val):
                        break
                iterations += 1
                if iterations > self.max_loop_iterations:
                    raise Mx3InterpretError(
                        f"Loop exceeded max_loop_iterations ({self.max_loop_iterations})",
                        line=stmt.line,
                    )
                if body_scope:
                    body_scope.clear()
                self.scopes.append(body_scope)
                try:
                    for inner in body_stmts:
                        self.exec_stmt(inner)
                finally:
                    self.scopes.pop()
                if stmt.post is not None:
                    self.exec_stmt(stmt.post)
        finally:
            self.scopes.pop()

    def exec_incdec(self, stmt: IncDecStmt) -> None:
        key = stmt.target.lower()
        delta = 1 if stmt.op == "++" else -1
        for scope in reversed(self.scopes):
            if key in scope:
                cur = scope[key]
                scope[key] = (cur + delta) if (isinstance(cur, int) and not isinstance(cur, bool)) else (float(cur) + delta)
                return
        if key in _COMPAT_MESH_VARS:
            cur = self._get_compat_mesh(key)
            self._set_compat_mesh(key, cur + delta, stmt.line)
            return
        if key in self.state.globals_map:
            cur = self.state.globals_map[key]
            self.state.globals_map[key] = (cur + delta) if (isinstance(cur, int) and not isinstance(cur, bool)) else (float(cur) + delta)
            return
        raise Mx3InterpretError(f"Undefined variable '{stmt.target}' in '{stmt.op}'", line=stmt.line)

    def exec_assign(self, stmt: AssignStmt) -> None:
        key = stmt.target.lower()
        if stmt.op == ":=":
            val = self.eval_expr(stmt.value)
            self.scopes[-1][key] = val
            return

        if stmt.op in {"+=", "-="}:
            rhs = self.eval_expr(stmt.value)
            sign = 1.0 if stmt.op == "+=" else -1.0
            for scope in reversed(self.scopes):
                if key in scope:
                    lhs = scope[key]
                    if isinstance(lhs, int) and isinstance(rhs, int) and not isinstance(lhs, bool) and not isinstance(rhs, bool):
                        scope[key] = lhs + (rhs if sign > 0 else -rhs)
                    elif isinstance(lhs, SymbolicRuntimeValue) or isinstance(rhs, SymbolicRuntimeValue):
                        scope[key] = lhs + rhs if sign > 0 else lhs - rhs
                    else:
                        scope[key] = float(lhs) + sign * float(rhs)
                    return
            self._record_symbol(stmt.target, stmt.line, f"{stmt.target} {stmt.op} ...")
            cur = self._make_engine_value(key, stmt.line)
            new_val = (
                cur + rhs if (isinstance(cur, SymbolicRuntimeValue) or isinstance(rhs, SymbolicRuntimeValue)) else float(cur) + sign * float(rhs)
            )
            self._assign_engine_lvalue(key, stmt.target, new_val, stmt.line)
            return

        for scope in reversed(self.scopes):
            if key in scope:
                scope[key] = self.eval_expr(stmt.value)
                return

        self._record_symbol(stmt.target, stmt.line, f"{stmt.target} = ...")
        val = self.eval_deferred_and_fix(stmt.value) if key in _DEFERRED_CAPABLE_LVALUES else self.eval_expr(stmt.value)
        self._assign_engine_lvalue(key, stmt.target, val, stmt.line)

    def _set_magnetization(self, val: Any, line: int, statement: str) -> None:
        self._static_demag.reset(self.state)
        self.state.m_explicit = True
        self.state.m_initial = val
        self.state.m_dirty_since_stage = True
        self.state.m_evolved = not (isinstance(val, Mx3Config) and val.kind == "Uniform" and not val.overlays)
        self.state.supported_statements.append(f"L{line}: {statement}")

    def _assign_engine_lvalue(self, key: str, raw_name: str, val: Any, line: int) -> None:
        self.state.assigned_vars.add(key)
        if key == "m":
            self._set_magnetization(val, line, "m = ...")
            return
        if key == "t":
            self.state.current_time_s = float(val)
            self.state.globals_map["t"] = self.state.current_time_s
            self.state.supported_statements.append(f"L{line}: t = {self.state.current_time_s}")
            return
        if key == "alpha":
            self.state.alpha_explicit = True
            self.state.globals_map[key] = val
            self.state.supported_statements.append(f"L{line}: {raw_name} = ...")
            return
        if key in _COMPAT_MESH_VARS:
            self._set_compat_mesh(key, val, line)
            self.state.supported_statements.append(f"L{line}: {raw_name} = {val}")
            return
        if key == "enabledemag":
            self.state.globals_map[key] = bool(val)
            self.state.supported_statements.append(f"L{line}: {raw_name} = {bool(val)}")
            return
        if key == "openbc":
            self.state.globals_map[key] = bool(val)
            if not bool(val):
                self.state.supported_statements.append(f"L{line}: {raw_name} = False")
            return
        if key in {"edgecarryshift", "shiftgeom", "shiftm", "shiftregions", "enableoersted"}:
            self.state.globals_map[key] = bool(val)
        elif key in {"doprecess", "disablezhanglitorque", "disableslonczewskitorque"}:
            self.state.globals_map[key] = bool(val)
            self.state.supported_statements.append(f"L{line}: {raw_name} = {bool(val)}")
            return
        elif key in {"nodemagspins", "demagaccuracy"}:
            self.state.globals_map[key] = val
            if key == "nodemagspins" and float(val) == 0.0:
                self.state.supported_statements.append(f"L{line}: {raw_name} = 0")
            return

        reg_entry = API_REGISTRY.get(key)
        self.state.globals_map[key] = val
        if reg_entry is not None and reg_entry.mapping_status == "unsupported":
            self.state.unsupported.append(
                UnsupportedItem(
                    line=line,
                    text=f"{raw_name} = ...",
                    symbol=reg_entry.name,
                    reason=reg_entry.notes or f"{reg_entry.name} is not supported in Fullmag",
                    status="unsupported",
                )
            )
            return
        self.state.supported_statements.append(f"L{line}: {raw_name} = ...")

    def eval_deferred_and_fix(self, expr: Expr) -> Any:
        val = self.eval_expr(expr, deferred=True)
        if isinstance(val, TimeExpr):
            if val.depends_on_t():
                return val.fix(self._resolve_var_for_fix)
            return val.eval_at(self.state.current_time_s, self._resolve_var_for_fix, self._call_stdlib_concrete)
        if isinstance(val, Mx3Vector):
            if val.depends_on_t():
                return val.fix(self._resolve_var_for_fix)
            return val.eval_at(self.state.current_time_s, self._resolve_var_for_fix, self._call_stdlib_concrete)
        return val

    def eval_expr(self, expr: Expr, *, deferred: bool = False) -> Any:
        etype = type(expr)
        if etype is Ident:
            return self._eval_ident(expr, deferred=deferred)
        if etype is IntLit or etype is FloatLit or etype is StringLit:
            return expr.value
        if etype is BinaryOp:
            return self._eval_binary(expr, deferred=deferred)
        if etype is CallExpr:
            return self._eval_call(expr, deferred=deferred)
        if etype is MethodCallExpr:
            return self._eval_method_call(expr, deferred=deferred)
        if etype is UnaryOp:
            return self._eval_unary(expr, deferred=deferred)
        if etype is IndexExpr:
            target = self.eval_expr(expr.target, deferred=deferred)
            idx_val = self.eval_expr(expr.index, deferred=False)
            idx = safe_int(idx_val)
            if isinstance(target, (Mx3Vector, SymbolicRuntimeValue)):
                return target[idx]
            if isinstance(target, (tuple, list)):
                if not 0 <= idx < len(target):
                    raise Mx3InterpretError(f"Index {idx} out of range", line=expr.line)
                return target[idx]
            raise Mx3InterpretError(f"Cannot index {type(target).__name__}", line=expr.line)
        raise Mx3InterpretError(f"Unsupported expression AST: {etype.__name__}", line=expr.line)

    def _eval_ident(self, expr: Ident, *, deferred: bool) -> Any:
        key = expr.name.lower()
        found, val = self._lookup_user_scope(key)
        if found:
            if deferred and isinstance(val, (int, float)) and not isinstance(val, bool):
                return VarRefExpr(key)
            return val
        if key == "t" and deferred:
            return TimeVarExpr()
        self._record_symbol(expr.name, expr.line, expr.name)
        return self._make_engine_value(key, expr.line)

    def _eval_unary(self, expr: UnaryOp, *, deferred: bool) -> Any:
        if expr.op == "+":
            raise Mx3InterpretError("Unary '+' is not allowed in MuMax3", line=expr.line)
        val = self.eval_expr(expr.operand, deferred=deferred)
        if isinstance(val, TimeExpr):
            return symbolic_unary(expr.op, val)
        if isinstance(val, SymbolicRuntimeValue):
            return -val if expr.op == "-" else SymbolicRuntimeValue(f"(!{val.name})", 1, "", "expr", (val,))
        if expr.op == "-":
            if isinstance(val, int) and not isinstance(val, bool):
                return -val
            return -float(val)
        if expr.op == "!":
            return not bool(val)
        raise Mx3InterpretError(f"Unsupported unary operator '{expr.op}'", line=expr.line)

    def _eval_binary(self, expr: BinaryOp, *, deferred: bool) -> Any:
        op = expr.op
        if op == "&&":
            lv = self.eval_expr(expr.left, deferred=deferred)
            if isinstance(lv, SymbolicRuntimeValue):
                rv = self.eval_expr(expr.right, deferred=deferred)
                return lv + rv
            if isinstance(lv, TimeExpr):
                return symbolic_binary("&&", lv, self.eval_expr(expr.right, deferred=deferred))
            if not bool(lv):
                return False
            rv = self.eval_expr(expr.right, deferred=deferred)
            if isinstance(rv, TimeExpr):
                return symbolic_binary("&&", lv, rv)
            return rv if isinstance(rv, SymbolicRuntimeValue) else bool(rv)
        if op == "||":
            lv = self.eval_expr(expr.left, deferred=deferred)
            if isinstance(lv, SymbolicRuntimeValue):
                rv = self.eval_expr(expr.right, deferred=deferred)
                return lv + rv
            if isinstance(lv, TimeExpr):
                return symbolic_binary("||", lv, self.eval_expr(expr.right, deferred=deferred))
            if bool(lv):
                return True
            rv = self.eval_expr(expr.right, deferred=deferred)
            if isinstance(rv, TimeExpr):
                return symbolic_binary("||", lv, rv)
            return rv if isinstance(rv, SymbolicRuntimeValue) else bool(rv)

        lv = self.eval_expr(expr.left, deferred=deferred)
        rv = self.eval_expr(expr.right, deferred=deferred)

        if isinstance(lv, str) or isinstance(rv, str):
            if op == "+":
                return f"{lv}{rv}"
            if op == "==":
                return lv == rv
            if op == "!=":
                return lv != rv
        if isinstance(lv, SymbolicRuntimeValue) or isinstance(rv, SymbolicRuntimeValue):
            return SymbolicRuntimeValue(f"({lv} {op} {rv})", 1, "", "expr", (lv, rv))
        if isinstance(lv, TimeExpr) or isinstance(rv, TimeExpr):
            return symbolic_binary(op, lv, rv)

        if isinstance(lv, bool) and isinstance(rv, bool):
            if op == "==":
                return lv == rv
            if op == "!=":
                return lv != rv

        if isinstance(lv, int) and isinstance(rv, int) and not isinstance(lv, bool) and not isinstance(rv, bool):
            if op == "+":
                return lv + rv
            if op == "-":
                return lv - rv
            if op == "*":
                return lv * rv
            if op == "/":
                return (math.copysign(math.inf, lv) if lv != 0 else math.nan) if rv == 0 else lv / rv

        lf, rf = float(lv), float(rv)
        if op == "+":
            return lf + rf
        if op == "-":
            return lf - rf
        if op == "*":
            return lf * rf
        if op == "/":
            return (math.copysign(math.inf, lf) if lf != 0.0 else math.nan) if rf == 0.0 else lf / rf
        if op == "<":
            return lf < rf
        if op == "<=":
            return lf <= rf
        if op == ">":
            return lf > rf
        if op == ">=":
            return lf >= rf
        if op == "==":
            return lf == rf
        if op == "!=":
            return lf != rf
        raise Mx3InterpretError(f"Unsupported binary operator '{op}'", line=expr.line)

    def _eval_call(self, expr: CallExpr, *, deferred: bool) -> Any:
        key = expr.callee.lower()
        found, local_val = self._lookup_user_scope(key)
        if found and isinstance(local_val, Mx3Callable):
            args = [self.eval_expr(a, deferred=deferred) for a in expr.args]
            if deferred and any(is_time_dependent(a) for a in args):
                if local_val.kind == "datafile":
                    df_id = f"__datafile_{len(self.state.datafiles)}"
                    self.state.datafiles[df_id] = dict(local_val.metadata)
                    return CallTimeExpr(df_id, tuple(as_time_expr(a) for a in args))
                return CallTimeExpr(expr.callee, tuple(as_time_expr(a) for a in args))
            return local_val(*args)

        if not self._record_symbol(expr.callee, expr.line, f"{expr.callee}(...)"):
            _ = [self.eval_expr(a, deferred=deferred) for a in expr.args]
            return SymbolicRuntimeValue(f"{expr.callee}(...)", 1, "", "unknown")

        if key in STDLIB_FUNCS:
            args = [self.eval_expr(a, deferred=deferred) for a in expr.args]
            if key in {"now", "since", "sprint", "sprintf"}:
                self.state.harness.append(f"L{expr.line}: {expr.callee}(...)")
            return call_stdlib(
                key,
                args,
                rng_state=self.rng_state,
                symbolic_lift=lambda fn, a: self._symbolic_lift(fn, tuple(a)),
            )

        if key in _HARNESS_FUNCS:
            self._capture_harness_call(expr, [self.eval_expr(a, deferred=False) for a in expr.args])
            return None

        return self._dispatch_engine_call(key, expr.callee, expr.args, expr.line, deferred=deferred)

    def _capture_harness_call(self, expr: CallExpr, args: list[Any]) -> None:
        key = expr.callee.lower()
        if key in {"expect", "expectv", "expectb"}:
            self._static_demag.expect(key, args, expr.line)
        self.state.harness.append(f"L{expr.line}: {expr.callee}(...)")


def interpret_mx3(
    program: Program,
    *,
    source_path: Path | None = None,
    include_fork_symbols: bool = True,
    max_loop_iterations: int = 100_000,
    max_statements: int = 5_000_000,
) -> Mx3ModelState:
    """Interpret a parsed MuMax3 AST into a rich Mx3ModelState."""
    interp = _Interpreter(
        source_path=source_path,
        include_fork_symbols=include_fork_symbols,
        max_loop_iterations=max_loop_iterations,
        max_statements=max_statements,
    )
    return interp.execute_program(program)


__all__ = [
    "AbsorbingBoundaryDef",
    "ExchangeCouplingDef",
    "FieldAddTerm",
    "Mx3ModelState",
    "RegionDef",
    "StageEvent",
    "UnsupportedItem",
    "interpret_mx3",
]
