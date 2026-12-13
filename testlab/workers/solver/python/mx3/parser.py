"""Recursive-descent parser for MuMax3 (.mx3) Go-subset scripts."""

from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path
import stat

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
    Mx3SyntaxError,
    Program,
    SourceDirective,
    Stmt,
    StringLit,
    UnaryOp,
)
from .lexer import Token, tokenize

_ASSIGN_OPS = frozenset({"=", ":=", "+=", "-="})
_COMPARISON_OPS = frozenset({"==", "!=", "<", "<=", ">", ">="})
_ADD_OPS = frozenset({"+", "-"})
_MUL_OPS = frozenset({"*", "/"})

_FORBIDDEN_GO_KEYWORDS = frozenset({
    "break",
    "case",
    "chan",
    "const",
    "continue",
    "default",
    "defer",
    "fallthrough",
    "func",
    "go",
    "goto",
    "import",
    "interface",
    "map",
    "package",
    "range",
    "return",
    "select",
    "struct",
    "switch",
    "type",
    "var",
})


DEFAULT_MAX_SOURCE_BYTES = 4 * 1024 * 1024
DEFAULT_MAX_INCLUDES = 64
DEFAULT_MAX_INCLUDE_DEPTH = 16
DEFAULT_MAX_NESTING_DEPTH = 64


@dataclass
class _ParseBudget:
    max_source_bytes: int = DEFAULT_MAX_SOURCE_BYTES
    max_includes: int = DEFAULT_MAX_INCLUDES
    max_include_depth: int = DEFAULT_MAX_INCLUDE_DEPTH
    max_nesting_depth: int = DEFAULT_MAX_NESTING_DEPTH
    total_bytes: int = 0
    total_includes: int = 0

    def consume_bytes(self, nbytes: int, line: int = 1, col: int = 1) -> None:
        self.total_bytes += nbytes
        if self.total_bytes > self.max_source_bytes:
            raise Mx3SyntaxError(
                f"total source size exceeds max_source_bytes ({self.max_source_bytes})",
                line,
                col,
            )

    def enter_include(self, next_depth: int, line: int, col: int) -> None:
        self.total_includes += 1
        if self.total_includes > self.max_includes:
            raise Mx3SyntaxError(
                f"source() include count exceeds max_includes ({self.max_includes})",
                line,
                col,
            )
        if next_depth > self.max_include_depth:
            raise Mx3SyntaxError(
                f"source() nesting exceeds max_include_depth ({self.max_include_depth})",
                line,
                col,
            )


class _Mx3Parser:
    """Recursive-descent parser operating on a token list from :func:`tokenize`."""

    def __init__(
        self,
        tokens: list[Token],
        *,
        source_path: Path | None,
        resolve_source_directives: bool,
        seen_files: frozenset[Path],
        budget: _ParseBudget,
        include_depth: int = 0,
    ) -> None:
        self._tokens = tokens
        self._pos = 0
        self._source_path = source_path
        self._resolve_source_directives = resolve_source_directives
        self._seen_files = seen_files
        self._budget = budget
        self._include_depth = include_depth
        self._nesting_depth = 0

    def _enter_nesting(self) -> None:
        self._nesting_depth += 1
        if self._nesting_depth > self._budget.max_nesting_depth:
            tok = self._peek()
            line, col = (tok.line, tok.col) if tok is not None else self._last_loc()
            raise Mx3SyntaxError(
                f"syntax nesting exceeds max_nesting_depth ({self._budget.max_nesting_depth})",
                line,
                col,
            )

    def _exit_nesting(self) -> None:
        self._nesting_depth -= 1

    def _peek(self, offset: int = 0) -> Token | None:
        idx = self._pos + offset
        if 0 <= idx < len(self._tokens):
            return self._tokens[idx]
        return None

    def _at_eof(self) -> bool:
        return self._pos >= len(self._tokens)

    def _last_loc(self) -> tuple[int, int]:
        if self._tokens:
            last = self._tokens[-1]
            return last.line, last.col
        return 1, 1

    def _advance(self) -> Token:
        tok = self._tokens[self._pos]
        self._pos += 1
        return tok

    def _error_here(self, message: str, tok: Token | None = None) -> Mx3SyntaxError:
        t = tok if tok is not None else self._peek()
        if t is not None:
            return Mx3SyntaxError(message, t.line, t.col)
        line, col = self._last_loc()
        return Mx3SyntaxError(message, line, col)

    def _expect_text(self, text: str) -> Token:
        tok = self._peek()
        if tok is None or tok.text != text:
            got = repr(tok.text) if tok is not None else "EOF"
            raise self._error_here(f"expected {text!r}, got {got}", tok)
        self._pos += 1
        return tok

    def parse_program(self) -> Program:
        stmts = self._parse_stmt_list(stop_at_rbrace=False)
        line = stmts[0].line if stmts else 1
        col = stmts[0].col if stmts else 1
        return Program(stmts=stmts, line=line, col=col)

    def _parse_stmt_list(self, *, stop_at_rbrace: bool) -> tuple[Stmt, ...]:
        out: list[Stmt] = []
        while not self._at_eof():
            tok = self._peek()
            assert tok is not None
            if stop_at_rbrace and tok.text == "}":
                break
            if tok.kind == "SEMI":
                semi = self._advance()
                out.append(EmptyStmt(line=semi.line, col=semi.col))
                continue

            stmt_or_stmts = self._parse_stmt()
            if isinstance(stmt_or_stmts, tuple):
                out.extend(stmt_or_stmts)
            else:
                out.append(stmt_or_stmts)

            nxt = self._peek()
            if nxt is None:
                break
            if stop_at_rbrace and nxt.text == "}":
                break
            if nxt.kind == "SEMI":
                self._advance()
                continue
            raise self._error_here(f"expected ';' or newline after statement, got {nxt.text!r}", nxt)
        return tuple(out)

    def _parse_stmt(self) -> Stmt | tuple[Stmt, ...]:
        tok = self._peek()
        if tok is None:
            raise self._error_here("unexpected end of input")

        if tok.kind == "KEYWORD":
            if tok.text == "if":
                return self._parse_if()
            if tok.text == "for":
                return self._parse_for()
            raise self._error_here(f"unexpected keyword {tok.text!r}", tok)

        if tok.kind == "IDENT" and tok.text in _FORBIDDEN_GO_KEYWORDS:
            raise self._error_here(f"Go keyword {tok.text!r} is not allowed in MuMax3", tok)

        if tok.text == "{":
            return self._parse_block()

        stmt = self._parse_simple_stmt(allow_define=True)
        if isinstance(stmt, ExprStmt) and isinstance(stmt.expr, CallExpr) and stmt.expr.callee == "source":
            return self._handle_source_directive(stmt.expr)
        return stmt

    def _handle_source_directive(self, call: CallExpr) -> Stmt | tuple[Stmt, ...]:
        if len(call.args) != 1:
            raise Mx3SyntaxError(
                f"source() needs 1 string literal argument, got {len(call.args)}",
                call.line,
                call.col,
            )
        arg = call.args[0]
        if not isinstance(arg, StringLit):
            raise Mx3SyntaxError("source() needs a string literal argument", arg.line, arg.col)

        rel_path = arg.value
        if not self._resolve_source_directives or self._source_path is None:
            return SourceDirective(path=rel_path, line=call.line, col=call.col)

        raw = Path(rel_path)
        if raw.is_absolute():
            raise Mx3SyntaxError(
                f"source() path {rel_path!r} must be relative and stay within parent directory",
                call.line,
                call.col,
            )

        base_dir = self._source_path.resolve(strict=False).parent
        candidate = self._source_path.parent / raw
        resolved = candidate.resolve(strict=False)
        if not resolved.is_relative_to(base_dir):
            raise Mx3SyntaxError(
                f"source() path {rel_path!r} escapes base directory",
                call.line,
                call.col,
            )

        current_resolved = self._source_path.resolve(strict=False)
        seen = self._seen_files | {current_resolved}
        if resolved in seen:
            raise Mx3SyntaxError(
                f"cyclic source() include detected for {rel_path!r}",
                call.line,
                call.col,
            )

        if not resolved.exists():
            return SourceDirective(path=rel_path, line=call.line, col=call.col)

        try:
            st = resolved.stat()
        except OSError:
            return SourceDirective(path=rel_path, line=call.line, col=call.col)
        if not stat.S_ISREG(st.st_mode):
            raise Mx3SyntaxError(
                f"source() target {rel_path!r} is not a regular file",
                call.line,
                call.col,
            )

        next_depth = self._include_depth + 1
        self._budget.enter_include(next_depth, call.line, call.col)
        self._budget.consume_bytes(st.st_size, call.line, call.col)
        included_src = resolved.read_text(encoding="utf-8", errors="replace")
        included_prog = _parse_mx3_internal(
            included_src,
            source_path=resolved,
            resolve_source_directives=True,
            seen_files=seen,
            budget=self._budget,
            include_depth=next_depth,
            consume_root_bytes=False,
        )
        return included_prog.stmts

    def _parse_block(self) -> BlockStmt:
        self._enter_nesting()
        try:
            lbrace = self._expect_text("{")
            stmts = self._parse_stmt_list(stop_at_rbrace=True)
            self._expect_text("}")
            return BlockStmt(stmts=stmts, line=lbrace.line, col=lbrace.col)
        finally:
            self._exit_nesting()

    def _parse_if(self) -> IfStmt:
        self._enter_nesting()
        try:
            kw = self._expect_text("if")
            cond = self._parse_expr()
            then_block = self._parse_block()
            else_branch: BlockStmt | IfStmt | None = None
            nxt = self._peek()
            if nxt is not None and nxt.kind == "KEYWORD" and nxt.text == "else":
                self._advance()
                after_else = self._peek()
                if after_else is None:
                    raise self._error_here("expected '{' or 'if' after 'else'")
                if after_else.kind == "KEYWORD" and after_else.text == "if":
                    else_branch = self._parse_if()
                elif after_else.text == "{":
                    else_branch = self._parse_block()
                else:
                    raise self._error_here(
                        f"expected '{{' or 'if' after 'else', got {after_else.text!r}",
                        after_else,
                    )
            return IfStmt(
                cond=cond,
                then_block=then_block,
                else_branch=else_branch,
                line=kw.line,
                col=kw.col,
            )
        finally:
            self._exit_nesting()

    def _parse_for(self) -> ForStmt:
        self._enter_nesting()
        try:
            kw = self._expect_text("for")
            nxt = self._peek()
            if nxt is None:
                raise self._error_here("unexpected EOF after 'for'", kw)

            # Infinite loop: for { ... }
            if nxt.text == "{":
                body = self._parse_block()
                return ForStmt(init=None, cond=None, post=None, body=body, line=kw.line, col=kw.col)

            init: Stmt | None = None
            cond: Expr | None = None
            post: Stmt | None = None

            if nxt.kind == "SEMI":
                # 3-clause for with omitted init: for ; [cond]; [post] { ... }
                self._advance()
            else:
                first = self._parse_simple_stmt(allow_define=True)
                after_first = self._peek()
                if after_first is not None and after_first.text == "{":
                    # While-style loop: for cond { ... }
                    if not isinstance(first, ExprStmt):
                        raise self._error_here(
                            "expected condition expression before '{' in for loop",
                            after_first,
                        )
                    body = self._parse_block()
                    return ForStmt(
                        init=None,
                        cond=first.expr,
                        post=None,
                        body=body,
                        line=kw.line,
                        col=kw.col,
                    )
                if after_first is None or after_first.kind != "SEMI":
                    raise self._error_here("expected ';' or '{' in for statement", after_first)
                self._advance()
                init = first

            # Parse optional condition before second ';'
            cond_tok = self._peek()
            if cond_tok is None:
                raise self._error_here("unexpected EOF in for header", kw)
            if cond_tok.kind != "SEMI":
                cond = self._parse_expr()
            self._expect_text(";")

            # Parse optional post statement before '{'
            post_tok = self._peek()
            if post_tok is None:
                raise self._error_here("unexpected EOF in for header", kw)
            if post_tok.text != "{":
                post = self._parse_simple_stmt(allow_define=False)

            body = self._parse_block()
            return ForStmt(init=init, cond=cond, post=post, body=body, line=kw.line, col=kw.col)
        finally:
            self._exit_nesting()

    def _parse_simple_stmt(self, *, allow_define: bool) -> Stmt:
        lhs = self._parse_expr(allow_top_source=True)
        nxt = self._peek()
        if nxt is not None and nxt.text in ("++", "--"):
            op_tok = self._advance()
            if not isinstance(lhs, Ident):
                raise self._error_here(
                    f"non-identifier target for {op_tok.text!r}",
                    op_tok,
                )
            return IncDecStmt(target=lhs.name, op=op_tok.text, line=lhs.line, col=lhs.col)

        if nxt is not None and nxt.text in _ASSIGN_OPS:
            op_tok = self._advance()
            if op_tok.text == ":=" and not allow_define:
                raise self._error_here("cannot declare variable with ':=' in for post clause", op_tok)
            if not isinstance(lhs, Ident):
                raise self._error_here(
                    f"left-hand side of {op_tok.text!r} must be an identifier",
                    op_tok,
                )
            rhs = self._parse_expr()
            after_rhs = self._peek()
            if after_rhs is not None and after_rhs.text == ",":
                raise self._error_here("multiple assignment is not allowed", after_rhs)
            return AssignStmt(target=lhs.name, op=op_tok.text, value=rhs, line=lhs.line, col=lhs.col)

        if nxt is not None and nxt.text == ",":
            raise self._error_here("multiple assignment is not allowed", nxt)

        if isinstance(lhs, CallExpr) and lhs.callee == "source":
            return ExprStmt(expr=lhs, line=lhs.line, col=lhs.col)
        return ExprStmt(expr=lhs, line=lhs.line, col=lhs.col)

    def _parse_expr(self, *, allow_top_source: bool = False) -> Expr:
        self._enter_nesting()
        try:
            return self._parse_or(allow_top_source=allow_top_source)
        finally:
            self._exit_nesting()

    def _parse_or(self, *, allow_top_source: bool = False) -> Expr:
        expr = self._parse_and(allow_top_source=allow_top_source)
        while (tok := self._peek()) is not None and tok.text == "||":
            self._advance()
            right = self._parse_and()
            expr = BinaryOp(op="||", left=expr, right=right, line=tok.line, col=tok.col)
        return expr

    def _parse_and(self, *, allow_top_source: bool = False) -> Expr:
        expr = self._parse_cmp(allow_top_source=allow_top_source)
        while (tok := self._peek()) is not None and tok.text == "&&":
            self._advance()
            right = self._parse_cmp()
            expr = BinaryOp(op="&&", left=expr, right=right, line=tok.line, col=tok.col)
        return expr

    def _parse_cmp(self, *, allow_top_source: bool = False) -> Expr:
        expr = self._parse_add(allow_top_source=allow_top_source)
        while (tok := self._peek()) is not None and tok.text in _COMPARISON_OPS:
            self._advance()
            right = self._parse_add()
            expr = BinaryOp(op=tok.text, left=expr, right=right, line=tok.line, col=tok.col)
        return expr

    def _parse_add(self, *, allow_top_source: bool = False) -> Expr:
        expr = self._parse_mul(allow_top_source=allow_top_source)
        while (tok := self._peek()) is not None and tok.text in _ADD_OPS:
            self._advance()
            right = self._parse_mul()
            expr = BinaryOp(op=tok.text, left=expr, right=right, line=tok.line, col=tok.col)
        return expr

    def _parse_mul(self, *, allow_top_source: bool = False) -> Expr:
        expr = self._parse_unary(allow_top_source=allow_top_source)
        while (tok := self._peek()) is not None and tok.text in _MUL_OPS:
            self._advance()
            right = self._parse_unary()
            expr = BinaryOp(op=tok.text, left=expr, right=right, line=tok.line, col=tok.col)
        return expr

    def _parse_unary(self, *, allow_top_source: bool = False) -> Expr:
        tok = self._peek()
        if tok is not None and tok.kind == "OP":
            if tok.text in ("-", "!"):
                self._enter_nesting()
                try:
                    self._advance()
                    operand = self._parse_unary()
                    return UnaryOp(op=tok.text, operand=operand, line=tok.line, col=tok.col)
                finally:
                    self._exit_nesting()
            if tok.text == "+":
                raise self._error_here("unary '+' is not allowed in MuMax3", tok)
        return self._parse_postfix(allow_top_source=allow_top_source)

    def _parse_postfix(self, *, allow_top_source: bool = False) -> Expr:
        expr = self._parse_primary(allow_top_source=allow_top_source)
        while (tok := self._peek()) is not None:
            if tok.text == "(":
                if not isinstance(expr, Ident):
                    raise self._error_here(
                        "only direct identifiers or obj.Method(...) selectors may be called",
                        tok,
                    )
                if expr.name == "source" and not allow_top_source:
                    raise self._error_here("source() cannot be used as an expression value", tok)
                args = self._parse_arg_list()
                expr = CallExpr(callee=expr.name, args=args, line=expr.line, col=expr.col)
                allow_top_source = False
                continue

            if tok.text == ".":
                self._advance()
                sel = self._peek()
                if sel is None or sel.kind != "IDENT":
                    raise self._error_here("expected method name after '.'", sel)
                self._advance()
                nxt = self._peek()
                if nxt is None or nxt.text != "(":
                    raise self._error_here(
                        f"standalone selector '.{sel.text}' without '()' is not allowed in MuMax3",
                        sel,
                    )
                args = self._parse_arg_list()
                expr = MethodCallExpr(
                    receiver=expr,
                    method=sel.text,
                    args=args,
                    line=sel.line,
                    col=sel.col,
                )
                allow_top_source = False
                continue

            if tok.text == "[":
                self._advance()
                index_expr = self._parse_expr()
                self._expect_text("]")
                expr = IndexExpr(target=expr, index=index_expr, line=tok.line, col=tok.col)
                allow_top_source = False
                continue

            break
        return expr

    def _parse_arg_list(self) -> tuple[Expr, ...]:
        self._expect_text("(")
        args: list[Expr] = []
        nxt = self._peek()
        if nxt is not None and nxt.text == ")":
            self._advance()
            return ()
        while True:
            args.append(self._parse_expr())
            sep = self._peek()
            if sep is None:
                raise self._error_here("expected ',' or ')' in argument list")
            if sep.text == ")":
                self._advance()
                break
            if sep.text == ",":
                self._advance()
                # Allow trailing comma before ')' (Go multiline call convention)
                after_comma = self._peek()
                if after_comma is not None and after_comma.text == ")":
                    self._advance()
                    break
                continue
            raise self._error_here(f"expected ',' or ')' in argument list, got {sep.text!r}", sep)
        return tuple(args)

    def _parse_primary(self, *, allow_top_source: bool = False) -> Expr:
        tok = self._peek()
        if tok is None:
            raise self._error_here("unexpected end of input in expression")

        if tok.kind == "IDENT":
            if tok.text in _FORBIDDEN_GO_KEYWORDS:
                raise self._error_here(f"Go keyword {tok.text!r} is not allowed in MuMax3", tok)
            self._advance()
            if tok.text == "source" and not allow_top_source:
                # Let postfix check if followed by '(' or bare identifier
                pass
            return Ident(name=tok.text, line=tok.line, col=tok.col)

        if tok.kind == "INT":
            self._advance()
            try:
                val = int(tok.text, 10)
            except ValueError as exc:
                raise Mx3SyntaxError(f"invalid integer literal {tok.text!r}", tok.line, tok.col) from exc
            return IntLit(value=val, raw=tok.text, line=tok.line, col=tok.col)

        if tok.kind == "FLOAT":
            self._advance()
            try:
                val_f = float(tok.text)
            except ValueError as exc:
                raise Mx3SyntaxError(f"invalid float literal {tok.text!r}", tok.line, tok.col) from exc
            return FloatLit(value=val_f, raw=tok.text, line=tok.line, col=tok.col)

        if tok.kind == "STRING":
            self._advance()
            return StringLit(value=tok.text[1:-1], raw=tok.text, line=tok.line, col=tok.col)

        if tok.text == "(":
            self._advance()
            inner = self._parse_expr()
            self._expect_text(")")
            return inner

        raise self._error_here(f"unexpected token {tok.text!r} in expression", tok)


def _parse_mx3_internal(
    source: str,
    *,
    source_path: Path | None = None,
    resolve_source_directives: bool = True,
    seen_files: frozenset[Path] = frozenset(),
    budget: _ParseBudget | None = None,
    include_depth: int = 0,
    consume_root_bytes: bool = True,
) -> Program:
    active_budget = budget if budget is not None else _ParseBudget()
    if consume_root_bytes:
        active_budget.consume_bytes(len(source.encode("utf-8", errors="replace")), 1, 1)
    tokens = tokenize(source)
    parser = _Mx3Parser(
        tokens,
        source_path=source_path,
        resolve_source_directives=resolve_source_directives,
        seen_files=seen_files,
        budget=active_budget,
        include_depth=include_depth,
    )
    return parser.parse_program()


def parse_mx3(
    source: str,
    *,
    source_path: Path | None = None,
    resolve_source_directives: bool = True,
    _seen_files: frozenset[Path] = frozenset(),
    max_source_bytes: int = DEFAULT_MAX_SOURCE_BYTES,
    max_includes: int = DEFAULT_MAX_INCLUDES,
    max_include_depth: int = DEFAULT_MAX_INCLUDE_DEPTH,
    max_nesting_depth: int = DEFAULT_MAX_NESTING_DEPTH,
) -> Program:
    """Parse a MuMax3 `.mx3` script into an immutable :class:`Program` AST."""
    budget = _ParseBudget(
        max_source_bytes=max_source_bytes,
        max_includes=max_includes,
        max_include_depth=max_include_depth,
        max_nesting_depth=max_nesting_depth,
    )
    return _parse_mx3_internal(
        source,
        source_path=source_path,
        resolve_source_directives=resolve_source_directives,
        seen_files=_seen_files,
        budget=budget,
        include_depth=0,
        consume_root_bytes=True,
    )


__all__ = [
    "DEFAULT_MAX_INCLUDES",
    "DEFAULT_MAX_INCLUDE_DEPTH",
    "DEFAULT_MAX_NESTING_DEPTH",
    "DEFAULT_MAX_SOURCE_BYTES",
    "parse_mx3",
]
