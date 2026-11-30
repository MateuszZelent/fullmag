"""AST node definitions and exceptions for the MuMax3 (.mx3) frontend."""

from __future__ import annotations

from dataclasses import dataclass
from typing import Union


class Mx3SyntaxError(Exception):
    """Raised when lexing or parsing a MuMax3 script fails."""

    def __init__(self, message: str, line: int = 0, col: int = 0) -> None:
        self.message = message
        self.line = line
        self.col = col
        loc = f"line {line}, col {col}: " if line > 0 else ""
        super().__init__(f"{loc}{message}")


class Mx3InterpretError(Exception):
    """Raised when interpreting a MuMax3 AST fails."""

    def __init__(self, message: str, line: int = 0) -> None:
        self.message = message
        self.line = line
        loc = f"line {line}: " if line > 0 else ""
        super().__init__(f"{loc}{message}")


@dataclass(frozen=True)
class Ident:
    """Identifier expression."""

    name: str
    line: int = 0
    col: int = 0


@dataclass(frozen=True)
class IntLit:
    """Integer literal expression."""

    value: int
    raw: str = ""
    line: int = 0
    col: int = 0


@dataclass(frozen=True)
class FloatLit:
    """Floating-point literal expression."""

    value: float
    raw: str = ""
    line: int = 0
    col: int = 0


@dataclass(frozen=True)
class StringLit:
    """String literal expression (raw interior without Go quote unescaping)."""

    value: str
    raw: str = ""
    line: int = 0
    col: int = 0


@dataclass(frozen=True)
class UnaryOp:
    """Unary operator expression (`-` or `!`)."""

    op: str
    operand: Expr
    line: int = 0
    col: int = 0


@dataclass(frozen=True)
class BinaryOp:
    """Binary operator expression."""

    op: str
    left: Expr
    right: Expr
    line: int = 0
    col: int = 0


@dataclass(frozen=True)
class CallExpr:
    """Direct function call expression."""

    callee: str
    args: tuple[Expr, ...]
    line: int = 0
    col: int = 0


@dataclass(frozen=True)
class MethodCallExpr:
    """Method call expression (`receiver.method(args...)`)."""

    receiver: Expr
    method: str
    args: tuple[Expr, ...]
    line: int = 0
    col: int = 0


@dataclass(frozen=True)
class IndexExpr:
    """Index expression (`target[index]`)."""

    target: Expr
    index: Expr
    line: int = 0
    col: int = 0


Expr = Union[
    Ident,
    IntLit,
    FloatLit,
    StringLit,
    UnaryOp,
    BinaryOp,
    CallExpr,
    MethodCallExpr,
    IndexExpr,
]


@dataclass(frozen=True)
class EmptyStmt:
    """Empty statement (`;`)."""

    line: int = 0
    col: int = 0


@dataclass(frozen=True)
class AssignStmt:
    """Assignment statement (`=`, `:=`, `+=`, `-=`)."""

    target: str
    op: str
    value: Expr
    line: int = 0
    col: int = 0


@dataclass(frozen=True)
class IncDecStmt:
    """Increment/decrement statement (`++`, `--`)."""

    target: str
    op: str
    line: int = 0
    col: int = 0


@dataclass(frozen=True)
class ExprStmt:
    """Expression statement."""

    expr: Expr
    line: int = 0
    col: int = 0


@dataclass(frozen=True)
class SourceDirective:
    """Unresolved or deferred `source("...")` compiler directive."""

    path: str
    line: int = 0
    col: int = 0


@dataclass(frozen=True)
class BlockStmt:
    """Lexically scoped `{ ... }` block statement."""

    stmts: tuple[Stmt, ...]
    line: int = 0
    col: int = 0


@dataclass(frozen=True)
class IfStmt:
    """Conditional `if ... { ... } [else ...]` statement."""

    cond: Expr
    then_block: BlockStmt
    else_branch: BlockStmt | IfStmt | None = None
    line: int = 0
    col: int = 0


@dataclass(frozen=True)
class ForStmt:
    """Loop statement (`for init; cond; post { ... }`, `for cond { ... }`, `for { ... }`)."""

    init: Stmt | None
    cond: Expr | None
    post: Stmt | None
    body: BlockStmt
    line: int = 0
    col: int = 0


@dataclass(frozen=True)
class Program:
    """Top-level parsed MuMax3 program."""

    stmts: tuple[Stmt, ...]
    line: int = 0
    col: int = 0


Stmt = Union[
    BlockStmt,
    EmptyStmt,
    AssignStmt,
    IncDecStmt,
    ExprStmt,
    IfStmt,
    ForStmt,
    SourceDirective,
]


__all__ = [
    "AssignStmt",
    "BinaryOp",
    "BlockStmt",
    "CallExpr",
    "EmptyStmt",
    "Expr",
    "ExprStmt",
    "FloatLit",
    "ForStmt",
    "Ident",
    "IfStmt",
    "IncDecStmt",
    "IndexExpr",
    "IntLit",
    "MethodCallExpr",
    "Mx3InterpretError",
    "Mx3SyntaxError",
    "Program",
    "SourceDirective",
    "Stmt",
    "StringLit",
    "UnaryOp",
]
