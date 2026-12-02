"""Symbolic time-dependent expressions for MuMax3 (.mx3) scripts."""

from __future__ import annotations

from dataclasses import dataclass
import keyword
import math
from typing import Any, Callable, Mapping

from .ast_nodes import Mx3InterpretError


_MASK_FUNCS_1 = frozenset(
    {
        "sin",
        "cos",
        "tan",
        "asin",
        "acos",
        "atan",
        "sinh",
        "cosh",
        "tanh",
        "exp",
        "log",
        "sqrt",
        "abs",
    }
)
_MASK_FUNCS_2 = frozenset({"atan2", "min", "max"})

_MATH_PREFIX_FUNCS = frozenset(
    {
        "sin",
        "cos",
        "tan",
        "asin",
        "acos",
        "atan",
        "atan2",
        "sinh",
        "cosh",
        "tanh",
        "asinh",
        "acosh",
        "atanh",
        "exp",
        "exp2",
        "expm1",
        "log",
        "log10",
        "log1p",
        "log2",
        "sqrt",
        "cbrt",
        "erf",
        "erfc",
        "gamma",
        "lgamma",
        "ceil",
        "floor",
        "trunc",
        "hypot",
    }
)


def fmt_float(value: float) -> str:
    """Format a Python float cleanly for emitted Fullmag DSL source."""
    if math.isnan(value):
        return "float('nan')"
    if math.isinf(value):
        return "math.inf" if value > 0 else "-math.inf"
    if value == 0.0:
        return "0.0"
    if math.isclose(value, math.pi, rel_tol=1e-15, abs_tol=0.0):
        return "math.pi"
    if math.isclose(value, -math.pi, rel_tol=1e-15, abs_tol=0.0):
        return "-math.pi"
    if math.isclose(value, 4e-7 * math.pi, rel_tol=1e-15, abs_tol=0.0):
        return "(4e-7 * math.pi)"
    text = f"{value:.15g}"
    if "." not in text and "e" not in text and "E" not in text:
        text += ".0"
    return text


def _is_symbolic(value: Any) -> bool:
    return bool(getattr(value, "is_symbolic", False))


def _is_runtime_symbolic(value: Any) -> bool:
    return bool(getattr(value, "_is_symbolic_runtime", False))


class TimeExpr:
    """Base class for symbolic expressions that may depend on simulation time ``t``."""

    @property
    def is_symbolic(self) -> bool:
        return True

    def depends_on_t(self) -> bool:
        raise NotImplementedError

    def referenced_vars(self) -> set[str]:
        return set()

    def fix(self, resolve_var: Callable[[str], Any]) -> TimeExpr:
        raise NotImplementedError

    def eval_at(
        self,
        t_val: float,
        resolve_var: Callable[[str], Any] | None = None,
        call_func: Callable[[str, tuple[Any, ...]], Any] | None = None,
    ) -> Any:
        raise NotImplementedError

    def to_python_expr(
        self,
        t_name: str = "t",
        *,
        for_mask_transpiler: bool = False,
        allowed_vars: frozenset[str] = frozenset(),
        var_map: Mapping[str, str] | None = None,
    ) -> str:
        raise NotImplementedError

    def mask_compatibility_error(
        self,
        allowed_vars: frozenset[str] = frozenset(),
        *,
        var_map: Mapping[str, str] | None = None,
    ) -> str | None:
        """Return None if valid inside fm.mask / fm.time, else an explanation."""
        try:
            self.to_python_expr(
                for_mask_transpiler=True, allowed_vars=allowed_vars, var_map=var_map
            )
        except ValueError as exc:
            return str(exc)
        return None


@dataclass(frozen=True)
class ConstExpr(TimeExpr):
    value: float

    def depends_on_t(self) -> bool:
        return False

    def fix(self, resolve_var: Callable[[str], Any]) -> TimeExpr:
        return self

    def eval_at(
        self,
        t_val: float,
        resolve_var: Callable[[str], Any] | None = None,
        call_func: Callable[[str, tuple[Any, ...]], Any] | None = None,
    ) -> float:
        return float(self.value)

    def to_python_expr(
        self,
        t_name: str = "t",
        *,
        for_mask_transpiler: bool = False,
        allowed_vars: frozenset[str] = frozenset(),
        var_map: Mapping[str, str] | None = None,
    ) -> str:
        if for_mask_transpiler and not math.isfinite(self.value):
            raise ValueError("non-finite constant is not allowed in fm.time / fm.mask")
        return fmt_float(self.value)


@dataclass(frozen=True)
class TimeVarExpr(TimeExpr):
    def depends_on_t(self) -> bool:
        return True

    def fix(self, resolve_var: Callable[[str], Any]) -> TimeExpr:
        return self

    def eval_at(
        self,
        t_val: float,
        resolve_var: Callable[[str], Any] | None = None,
        call_func: Callable[[str, tuple[Any, ...]], Any] | None = None,
    ) -> float:
        return float(t_val)

    def to_python_expr(
        self,
        t_name: str = "t",
        *,
        for_mask_transpiler: bool = False,
        allowed_vars: frozenset[str] = frozenset(),
        var_map: Mapping[str, str] | None = None,
    ) -> str:
        return t_name


@dataclass(frozen=True)
class VarRefExpr(TimeExpr):
    name: str

    def depends_on_t(self) -> bool:
        return False

    def referenced_vars(self) -> set[str]:
        return {self.name}

    def fix(self, resolve_var: Callable[[str], Any]) -> TimeExpr:
        resolved = resolve_var(self.name)
        if isinstance(resolved, TimeExpr):
            return resolved.fix(resolve_var)
        if isinstance(resolved, (int, float)) and not isinstance(resolved, bool):
            return ConstExpr(float(resolved))
        return self

    def eval_at(
        self,
        t_val: float,
        resolve_var: Callable[[str], Any] | None = None,
        call_func: Callable[[str, tuple[Any, ...]], Any] | None = None,
    ) -> Any:
        if resolve_var is None:
            raise Mx3InterpretError(f"Unresolved variable '{self.name}' in symbolic expression")
        resolved = resolve_var(self.name)
        if isinstance(resolved, TimeExpr):
            return resolved.eval_at(t_val, resolve_var, call_func)
        return resolved

    def to_python_expr(
        self,
        t_name: str = "t",
        *,
        for_mask_transpiler: bool = False,
        allowed_vars: frozenset[str] = frozenset(),
        var_map: Mapping[str, str] | None = None,
    ) -> str:
        if for_mask_transpiler and self.name not in allowed_vars:
            raise ValueError(f"unresolved variable '{self.name}' in mask/time expression")
        mapped = var_map.get(self.name, self.name) if var_map else self.name
        if not mapped.isidentifier() or keyword.iskeyword(mapped):
            raise ValueError(f"invalid Python identifier {mapped!r} in time expression")
        return mapped


@dataclass(frozen=True)
class UnaryTimeExpr(TimeExpr):
    op: str
    operand: TimeExpr

    def depends_on_t(self) -> bool:
        return self.operand.depends_on_t()

    def referenced_vars(self) -> set[str]:
        return self.operand.referenced_vars()

    def fix(self, resolve_var: Callable[[str], Any]) -> TimeExpr:
        return UnaryTimeExpr(self.op, self.operand.fix(resolve_var))

    def eval_at(
        self,
        t_val: float,
        resolve_var: Callable[[str], Any] | None = None,
        call_func: Callable[[str, tuple[Any, ...]], Any] | None = None,
    ) -> Any:
        val = self.operand.eval_at(t_val, resolve_var, call_func)
        if _is_runtime_symbolic(val):
            return type(val)(
                name=f"({self.op}{val.name})",
                ncomp=val.ncomp,
                kind="expr",
                children=(val,),
            )
        if self.op == "-":
            return -float(val)
        if self.op == "!":
            return not bool(val)
        raise Mx3InterpretError(f"Unsupported unary operator '{self.op}'")

    def to_python_expr(
        self,
        t_name: str = "t",
        *,
        for_mask_transpiler: bool = False,
        allowed_vars: frozenset[str] = frozenset(),
        var_map: Mapping[str, str] | None = None,
    ) -> str:
        inner = self.operand.to_python_expr(
            t_name,
            for_mask_transpiler=for_mask_transpiler,
            allowed_vars=allowed_vars,
            var_map=var_map,
        )
        if self.op == "!":
            if for_mask_transpiler:
                raise ValueError("boolean '!' operator is not allowed in fm.time / fm.mask")
            return f"(not {inner})"
        return f"({self.op}{inner})"


@dataclass(frozen=True)
class BinaryTimeExpr(TimeExpr):
    op: str
    left: TimeExpr
    right: TimeExpr

    def depends_on_t(self) -> bool:
        return self.left.depends_on_t() or self.right.depends_on_t()

    def referenced_vars(self) -> set[str]:
        return self.left.referenced_vars() | self.right.referenced_vars()

    def fix(self, resolve_var: Callable[[str], Any]) -> TimeExpr:
        return BinaryTimeExpr(
            self.op,
            self.left.fix(resolve_var),
            self.right.fix(resolve_var),
        )

    def eval_at(
        self,
        t_val: float,
        resolve_var: Callable[[str], Any] | None = None,
        call_func: Callable[[str, tuple[Any, ...]], Any] | None = None,
    ) -> Any:
        lv = self.left.eval_at(t_val, resolve_var, call_func)
        if self.op == "&&" and not _is_runtime_symbolic(lv):
            if not bool(lv):
                return False
            rv = self.right.eval_at(t_val, resolve_var, call_func)
            return rv if _is_runtime_symbolic(rv) else bool(rv)
        if self.op == "||" and not _is_runtime_symbolic(lv):
            if bool(lv):
                return True
            rv = self.right.eval_at(t_val, resolve_var, call_func)
            return rv if _is_runtime_symbolic(rv) else bool(rv)
        rv = self.right.eval_at(t_val, resolve_var, call_func)
        if _is_runtime_symbolic(lv) or _is_runtime_symbolic(rv):
            sym_cls = type(lv) if _is_runtime_symbolic(lv) else type(rv)
            return sym_cls(
                name=f"({lv} {self.op} {rv})",
                ncomp=1,
                kind="expr",
                children=(lv, rv),
            )
        lf = float(lv)
        rf = float(rv)
        if self.op == "+":
            return lf + rf
        if self.op == "-":
            return lf - rf
        if self.op == "*":
            return lf * rf
        if self.op == "/":
            if rf == 0.0:
                return math.copysign(math.inf, lf) if lf != 0.0 else math.nan
            return lf / rf
        if self.op == "<":
            return lf < rf
        if self.op == "<=":
            return lf <= rf
        if self.op == ">":
            return lf > rf
        if self.op == ">=":
            return lf >= rf
        if self.op == "==":
            return lf == rf
        if self.op == "!=":
            return lf != rf
        if self.op == "&&":
            return bool(lv) and bool(rv)
        if self.op == "||":
            return bool(lv) or bool(rv)
        raise Mx3InterpretError(f"Unsupported binary operator '{self.op}'")

    def to_python_expr(
        self,
        t_name: str = "t",
        *,
        for_mask_transpiler: bool = False,
        allowed_vars: frozenset[str] = frozenset(),
        var_map: Mapping[str, str] | None = None,
    ) -> str:
        l_src = self.left.to_python_expr(
            t_name,
            for_mask_transpiler=for_mask_transpiler,
            allowed_vars=allowed_vars,
            var_map=var_map,
        )
        r_src = self.right.to_python_expr(
            t_name,
            for_mask_transpiler=for_mask_transpiler,
            allowed_vars=allowed_vars,
            var_map=var_map,
        )
        if self.op in {"<", "<=", ">", ">=", "==", "!=", "&&", "||"}:
            if for_mask_transpiler:
                raise ValueError(f"operator '{self.op}' is not allowed in fm.time / fm.mask")
            py_op = {"&&": "and", "||": "or"}.get(self.op, self.op)
            return f"({l_src} {py_op} {r_src})"
        return f"({l_src} {self.op} {r_src})"


@dataclass(frozen=True)
class CallTimeExpr(TimeExpr):
    func: str
    args: tuple[TimeExpr, ...]

    def depends_on_t(self) -> bool:
        return any(arg.depends_on_t() for arg in self.args)

    def referenced_vars(self) -> set[str]:
        refs: set[str] = set()
        for arg in self.args:
            refs |= arg.referenced_vars()
        return refs

    def fix(self, resolve_var: Callable[[str], Any]) -> TimeExpr:
        return CallTimeExpr(self.func, tuple(arg.fix(resolve_var) for arg in self.args))

    def eval_at(
        self,
        t_val: float,
        resolve_var: Callable[[str], Any] | None = None,
        call_func: Callable[[str, tuple[Any, ...]], Any] | None = None,
    ) -> Any:
        eval_args = tuple(arg.eval_at(t_val, resolve_var, call_func) for arg in self.args)
        for a in eval_args:
            if _is_runtime_symbolic(a):
                return type(a)(
                    name=f"{self.func}(...)",
                    ncomp=1,
                    kind="expr",
                    children=eval_args,
                )
        if call_func is None:
            from .stdlib import call_stdlib

            return call_stdlib(
                self.func,
                eval_args,
                rng_state={},
                symbolic_lift=lambda fn, a: CallTimeExpr(fn, tuple(as_time_expr(x) for x in a)),
            )
        return call_func(self.func, eval_args)

    def to_python_expr(
        self,
        t_name: str = "t",
        *,
        for_mask_transpiler: bool = False,
        allowed_vars: frozenset[str] = frozenset(),
        var_map: Mapping[str, str] | None = None,
    ) -> str:
        key = self.func.lower()
        rendered_args = [
            arg.to_python_expr(
                t_name,
                for_mask_transpiler=for_mask_transpiler,
                allowed_vars=allowed_vars,
                var_map=var_map,
            )
            for arg in self.args
        ]
        if key == "pow" and len(rendered_args) == 2:
            return f"({rendered_args[0]} ** {rendered_args[1]})"
        if key == "mod" and len(rendered_args) == 2:
            if for_mask_transpiler:
                raise ValueError("mod() is not allowed in fm.time / fm.mask")
            return f"math.fmod({rendered_args[0]}, {rendered_args[1]})"
        if key == "sinc" and len(rendered_args) == 1:
            if for_mask_transpiler:
                raise ValueError("sinc() is not allowed in fm.time / fm.mask (use SincPulse)")
            x = rendered_args[0]
            return f"(1.0 if ({x}) == 0 else math.sin({x}) / ({x}))"
        if key == "heaviside" and len(rendered_args) == 1:
            if for_mask_transpiler:
                raise ValueError("heaviside() is not allowed in fm.time / fm.mask")
            x = rendered_args[0]
            return f"(1.0 if ({x}) > 0 else (0.0 if ({x}) < 0 else 0.5))"
        if key == "sign" and len(rendered_args) == 1:
            if for_mask_transpiler:
                raise ValueError("sign() is not allowed in fm.time / fm.mask")
            x = rendered_args[0]
            return f"(1.0 if ({x}) > 0 else (-1.0 if ({x}) < 0 else 0.0))"
        if for_mask_transpiler:
            if key in _MASK_FUNCS_1 and len(rendered_args) == 1:
                fn = "abs" if key == "abs" else f"math.{key}"
                return f"{fn}({rendered_args[0]})"
            if key in _MASK_FUNCS_2 and len(rendered_args) == 2:
                fn = key if key in {"min", "max"} else f"math.{key}"
                return f"{fn}({rendered_args[0]}, {rendered_args[1]})"
            raise ValueError(f"function '{self.func}' is not allowed in fm.time / fm.mask")
        if key in {"abs", "min", "max", "round"}:
            return f"{key}({', '.join(rendered_args)})"
        if key in _MATH_PREFIX_FUNCS:
            return f"math.{key}({', '.join(rendered_args)})"
        if key.startswith("__datafile_") and key[11:].isdigit():
            return f"{self.func}({', '.join(rendered_args)})"
        raise ValueError(f"function {self.func!r} is not allowed in emitted Python time expression")


def as_time_expr(value: Any) -> TimeExpr:
    """Convert a scalar numeric value or TimeExpr into a TimeExpr."""
    if isinstance(value, TimeExpr):
        return value
    if isinstance(value, bool):
        return ConstExpr(1.0 if value else 0.0)
    if isinstance(value, (int, float)):
        return ConstExpr(float(value))
    if _is_runtime_symbolic(value):
        return VarRefExpr(value.name)
    raise Mx3InterpretError(f"Cannot convert {type(value).__name__} to TimeExpr")


def symbolic_unary(op: str, operand: Any) -> TimeExpr:
    return UnaryTimeExpr(op, as_time_expr(operand))


def symbolic_binary(op: str, left: Any, right: Any) -> TimeExpr:
    return BinaryTimeExpr(op, as_time_expr(left), as_time_expr(right))


def is_time_dependent(value: Any) -> bool:
    """Return True when value is a TimeExpr or Mx3Vector depending on ``t``."""
    if isinstance(value, TimeExpr):
        return value.depends_on_t()
    if hasattr(value, "depends_on_t"):
        return bool(value.depends_on_t())
    return False


__all__ = [
    "BinaryTimeExpr",
    "CallTimeExpr",
    "ConstExpr",
    "TimeExpr",
    "TimeVarExpr",
    "UnaryTimeExpr",
    "VarRefExpr",
    "_is_symbolic",
    "as_time_expr",
    "fmt_float",
    "is_time_dependent",
    "symbolic_binary",
    "symbolic_unary",
]
