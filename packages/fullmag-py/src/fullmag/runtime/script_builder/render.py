"""Deterministic StatementIR -> Python renderer and domain fragment emitter bridge."""

from __future__ import annotations

import ast
from collections.abc import Callable, Mapping, Sequence
import dataclasses
from pathlib import Path
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from fullmag.runtime.loader import LoadedProblem
    from .authoring_doc import AuthoringDoc

from .statement_ir import (
    AssignStmt,
    CallStmt,
    CommentBanner,
    DEFAULT_STYLE,
    FuncDefStmt,
    ImportStmt,
    MetadataTrailer,
    MethodChainStmt,
    RawExpr,
    ScriptPlan,
    StatementMeta,
    StatementNode,
    StyleHints,
    SurfaceKind,
    UNSET,
    WithStmt,
    format_literal,
    format_string,
    resolve_symbol_prefix,
)

_VALID_SURFACES = frozenset({"study", "flat", "build_fn"})
_CANONICAL_DOMAINS = frozenset(
    {
        "runtime_solver",
        "geometry_materials",
        "couplings_boundaries",
        "mechanics",
        "transport_spin",
        "mtj",
        "antennas_fields",
        "mesh_workflow",
        "outputs_monitors",
        "stages",
    }
)

DomainEmitter = Callable[[Mapping[str, object], SurfaceKind], Sequence[StatementNode]]
DOMAIN_EMITTERS: dict[str, DomainEmitter] = {}


def register_domain_emitter(domain: str, emitter: DomainEmitter) -> None:
    """Register a domain emitter used by ``render_domain_fragment``."""
    if not isinstance(domain, str) or not domain.strip():
        raise ValueError("domain name must be a non-empty string")
    DOMAIN_EMITTERS[domain] = emitter


def _append_comment(lines: list[str], comment: str | None) -> list[str]:
    if not comment or not lines:
        return lines
    return [*lines[:-1], f"{lines[-1]}  # {comment}"]


def _render_call_expr(
    node: CallStmt,
    *,
    style: StyleHints,
    indent_level: int,
    resolve_callee: bool = True,
) -> list[str]:
    callee = (
        resolve_symbol_prefix(node.callee, style) if resolve_callee else node.callee
    )
    rendered_items: list[list[str]] = []
    any_multiline = node.multiline

    for arg in node.args:
        arg_lines = render_expression(
            arg,
            style=style,
            indent_level=indent_level + 1,
        )
        if len(arg_lines) > 1:
            any_multiline = True
        rendered_items.append(arg_lines)

    for key, val in node.kwargs:
        val_lines = render_expression(
            val,
            style=style,
            indent_level=indent_level + 1,
        )
        if len(val_lines) > 1:
            any_multiline = True
        val_lines = [f"{key}={val_lines[0]}", *val_lines[1:]]
        rendered_items.append(val_lines)

    if not rendered_items:
        return [f"{callee}()"]

    if not any_multiline:
        joined = ", ".join(item[0] for item in rendered_items)
        return [f"{callee}({joined})"]

    child_indent = style.indent * (indent_level + 1)
    closing_indent = style.indent * indent_level
    lines = [f"{callee}("]
    last_idx = len(rendered_items) - 1
    for idx, item_lines in enumerate(rendered_items):
        needs_comma = idx < last_idx or style.trailing_comma
        suffix = "," if needs_comma else ""
        if len(item_lines) == 1:
            lines.append(f"{child_indent}{item_lines[0]}{suffix}")
        else:
            lines.append(f"{child_indent}{item_lines[0]}")
            lines.extend(item_lines[1:-1])
            lines.append(f"{item_lines[-1]}{suffix}")
    lines.append(f"{closing_indent})")
    return lines


def _is_outer_parenthesized(source: str) -> bool:
    import io
    import tokenize

    text = source.strip()
    if len(text) < 2 or not (text.startswith("(") and text.endswith(")")):
        return False
    depth = 0
    seen_open = False
    try:
        tokens = [
            tok
            for tok in tokenize.generate_tokens(io.StringIO(text).readline)
            if tok.type not in (tokenize.NL, tokenize.NEWLINE, tokenize.ENDMARKER, tokenize.ENCODING)
        ]
    except (tokenize.TokenError, IndentationError):
        return False
    if not tokens or tokens[0].string != "(" or tokens[-1].string != ")":
        return False
    for idx, tok in enumerate(tokens):
        if tok.type == tokenize.OP and tok.string == "(":
            depth += 1
            seen_open = True
        elif tok.type == tokenize.OP and tok.string == ")":
            depth -= 1
            if depth == 0 and idx < len(tokens) - 1:
                return False
    return seen_open and depth == 0


def _needs_method_chain_parens(source: str) -> bool:
    text = source.strip()
    if not text or _is_outer_parenthesized(text):
        return False
    try:
        expr = ast.parse(text, mode="eval").body
    except SyntaxError:
        return False
    return isinstance(
        expr,
        (ast.BinOp, ast.UnaryOp, ast.BoolOp, ast.Compare, ast.IfExp, ast.Lambda),
    )


def _adapt_raw_expr(source: str, style: StyleHints) -> str:
    """Adapt canonical ``fm.`` / ``study.`` token prefixes inside ``RawExpr`` to ``StyleHints``."""
    replace_fm = style.fm_alias != "fm"
    study_target = style.study_var if style.study_var is not None else style.fm_alias
    replace_study = study_target != "study"
    if not replace_fm and not replace_study:
        return source
    import io
    import tokenize

    try:
        tokens = list(tokenize.generate_tokens(io.StringIO(source).readline))
    except (tokenize.TokenError, IndentationError):
        return source

    lines = source.splitlines(keepends=True)
    if not lines:
        return source
    line_offsets = [0]
    for line in lines[:-1]:
        line_offsets.append(line_offsets[-1] + len(line))

    sig_tokens = [
        tok
        for tok in tokens
        if tok.type
        not in (
            tokenize.NL,
            tokenize.NEWLINE,
            tokenize.ENDMARKER,
            tokenize.ENCODING,
            tokenize.COMMENT,
        )
    ]
    replacements: list[tuple[int, int, str]] = []
    for idx, tok in enumerate(sig_tokens):
        if tok.type != tokenize.NAME:
            continue
        if (
            idx > 0
            and sig_tokens[idx - 1].type == tokenize.OP
            and sig_tokens[idx - 1].string == "."
        ):
            continue
        if (
            idx + 1 >= len(sig_tokens)
            or sig_tokens[idx + 1].type != tokenize.OP
            or sig_tokens[idx + 1].string != "."
        ):
            continue
        if tok.string == "fm" and replace_fm:
            new_name = style.fm_alias
        elif tok.string == "study" and replace_study:
            new_name = study_target
        else:
            continue
        start_row, start_col = tok.start
        end_row, end_col = tok.end
        if start_row != end_row or start_row - 1 >= len(line_offsets):
            continue
        start_idx = line_offsets[start_row - 1] + start_col
        end_idx = line_offsets[end_row - 1] + end_col
        replacements.append((start_idx, end_idx, new_name))

    if not replacements:
        return source
    result = source
    for start_idx, end_idx, new_name in reversed(replacements):
        result = result[:start_idx] + new_name + result[end_idx:]
    return result


def _render_method_chain_expr(
    node: MethodChainStmt,
    *,
    style: StyleHints,
    indent_level: int,
) -> list[str]:
    def _base_lines(level: int, *, has_calls: bool) -> list[str]:
        if isinstance(node.base, CallStmt):
            return _render_call_expr(node.base, style=style, indent_level=level)
        if isinstance(node.base, RawExpr):
            src = _adapt_raw_expr(node.base.source, style)
            if has_calls and _needs_method_chain_parens(src):
                src = f"({src.strip()})"
            return [src]
        return [resolve_symbol_prefix(str(node.base), style)]

    if not node.calls:
        return _base_lines(indent_level, has_calls=False)

    probe_calls = [
        _render_call_expr(
            call,
            style=style,
            indent_level=indent_level + (1 if node.multiline else 0),
            resolve_callee=False,
        )
        for call in node.calls
    ]
    any_call_multiline = any(len(lines) > 1 for lines in probe_calls)

    if node.multiline or any_call_multiline:
        inner_level = indent_level + 1
        inner_indent = style.indent * inner_level
        closing_indent = style.indent * indent_level
        base = _base_lines(inner_level, has_calls=True)
        lines = ["(", f"{inner_indent}{base[0]}", *base[1:]]
        for call in node.calls:
            call_lines = _render_call_expr(
                call,
                style=style,
                indent_level=inner_level,
                resolve_callee=False,
            )
            lines.append(f"{inner_indent}.{call_lines[0]}")
            lines.extend(call_lines[1:])
        lines.append(f"{closing_indent})")
        return lines

    base = _base_lines(indent_level, has_calls=True)
    chain_suffix = "".join(f".{call_lines[0]}" for call_lines in probe_calls)
    return [*base[:-1], f"{base[-1]}{chain_suffix}"]


def _render_sequence_expr(
    items: Sequence[object],
    *,
    opening: str,
    closing: str,
    is_tuple: bool,
    style: StyleHints,
    indent_level: int,
) -> list[str]:
    if not items:
        return [f"{opening}{closing}"]
    rendered_items = [
        render_expression(item, style=style, indent_level=indent_level + 1)
        for item in items
    ]
    if all(len(lines) == 1 for lines in rendered_items):
        suffix = "," if is_tuple and len(rendered_items) == 1 else ""
        return [
            opening
            + ", ".join(lines[0] for lines in rendered_items)
            + suffix
            + closing
        ]
    child_indent = style.indent * (indent_level + 1)
    closing_indent = style.indent * indent_level
    lines = [opening]
    last_idx = len(rendered_items) - 1
    for idx, item_lines in enumerate(rendered_items):
        needs_comma = (
            idx < last_idx
            or style.trailing_comma
            or (is_tuple and len(rendered_items) == 1)
        )
        suffix = "," if needs_comma else ""
        if len(item_lines) == 1:
            lines.append(f"{child_indent}{item_lines[0]}{suffix}")
        else:
            lines.append(f"{child_indent}{item_lines[0]}")
            lines.extend(item_lines[1:-1])
            lines.append(f"{item_lines[-1]}{suffix}")
    lines.append(f"{closing_indent}{closing}")
    return lines


def _render_mapping_expr(
    mapping: Mapping[object, object],
    *,
    style: StyleHints,
    indent_level: int,
) -> list[str]:
    if not mapping:
        return ["{}"]
    sorted_items = sorted(mapping.items(), key=lambda pair: str(pair[0]))
    rendered_entries: list[list[str]] = []
    for key, val in sorted_items:
        key_src = format_string(str(key), style=style)
        val_lines = render_expression(val, style=style, indent_level=indent_level + 1)
        rendered_entries.append([f"{key_src}: {val_lines[0]}", *val_lines[1:]])
    if all(len(lines) == 1 for lines in rendered_entries):
        return ["{" + ", ".join(lines[0] for lines in rendered_entries) + "}"]
    child_indent = style.indent * (indent_level + 1)
    closing_indent = style.indent * indent_level
    lines = ["{"]
    last_idx = len(rendered_entries) - 1
    for idx, entry_lines in enumerate(rendered_entries):
        suffix = "," if idx < last_idx or style.trailing_comma else ""
        if len(entry_lines) == 1:
            lines.append(f"{child_indent}{entry_lines[0]}{suffix}")
        else:
            lines.append(f"{child_indent}{entry_lines[0]}")
            lines.extend(entry_lines[1:-1])
            lines.append(f"{entry_lines[-1]}{suffix}")
    lines.append(f"{closing_indent}}}")
    return lines


def render_expression(
    value: object,
    *,
    style: StyleHints = DEFAULT_STYLE,
    indent_level: int = 0,
) -> list[str]:
    """Render an expression value where line 0 is unindented and continuations align to ``indent_level``."""
    if isinstance(value, CallStmt):
        return _render_call_expr(value, style=style, indent_level=indent_level)
    if isinstance(value, MethodChainStmt):
        return _render_method_chain_expr(value, style=style, indent_level=indent_level)
    if isinstance(value, tuple):
        return _render_sequence_expr(
            value,
            opening="(",
            closing=")",
            is_tuple=True,
            style=style,
            indent_level=indent_level,
        )
    if isinstance(value, list):
        return _render_sequence_expr(
            value,
            opening="[",
            closing="]",
            is_tuple=False,
            style=style,
            indent_level=indent_level,
        )
    if isinstance(value, RawExpr):
        return [_adapt_raw_expr(value.source, style)]
    if isinstance(value, Mapping):
        return _render_mapping_expr(value, style=style, indent_level=indent_level)
    return [format_literal(value, style=style)]


def render_statement(
    node: StatementNode,
    *,
    style: StyleHints = DEFAULT_STYLE,
    indent_level: int = 0,
) -> list[str]:
    """Render one StatementIR node into Python source lines (without trailing newlines)."""
    prefix = style.indent * indent_level

    if isinstance(node, ImportStmt):
        if node.names:
            entries = [
                f"{name} as {alias}" if alias else name
                for name, alias in node.names
            ]
            return [f"{prefix}from {node.module} import {', '.join(entries)}"]
        if node.use_fm_alias or (node.module == "fullmag" and node.alias is None):
            if style.fm_alias == node.module:
                return [f"{prefix}import {node.module}"]
            return [f"{prefix}import {node.module} as {style.fm_alias}"]
        if node.alias:
            return [f"{prefix}import {node.module} as {node.alias}"]
        return [f"{prefix}import {node.module}"]

    if isinstance(node, CommentBanner):
        lines: list[str] = []
        for raw_line in node.text.splitlines() or [""]:
            stripped = raw_line.rstrip()
            lines.append(f"{prefix}# {stripped}" if stripped else f"{prefix}#")
        return lines

    if isinstance(node, AssignStmt):
        target = resolve_symbol_prefix(node.target, style)
        lhs = target
        if node.type_annotation is not None:
            ann = resolve_symbol_prefix(node.type_annotation, style)
            lhs = f"{target}: {ann}"
        rhs_lines = render_expression(
            node.value,
            style=style,
            indent_level=indent_level,
        )
        lines = [f"{prefix}{lhs} = {rhs_lines[0]}", *rhs_lines[1:]]
        return _append_comment(lines, node.comment)

    if isinstance(node, CallStmt):
        expr_lines = _render_call_expr(node, style=style, indent_level=indent_level)
        lines = [f"{prefix}{expr_lines[0]}", *expr_lines[1:]]
        return _append_comment(lines, node.comment)

    if isinstance(node, MethodChainStmt):
        expr_lines = _render_method_chain_expr(
            node,
            style=style,
            indent_level=indent_level,
        )
        if node.assign_to is not None:
            target = resolve_symbol_prefix(node.assign_to, style)
            lines = [f"{prefix}{target} = {expr_lines[0]}", *expr_lines[1:]]
        else:
            lines = [f"{prefix}{expr_lines[0]}", *expr_lines[1:]]
        return _append_comment(lines, node.comment)

    if isinstance(node, FuncDefStmt):
        lines = []
        for dec in node.decorators:
            lines.append(f"{prefix}@{resolve_symbol_prefix(dec, style)}")
        params_src = ", ".join(node.params)
        if node.return_annotation is not None:
            ret_ann = resolve_symbol_prefix(node.return_annotation, style)
            lines.append(f"{prefix}def {node.name}({params_src}) -> {ret_ann}:")
        else:
            lines.append(f"{prefix}def {node.name}({params_src}):")

        body_level = indent_level + 1
        body_prefix = style.indent * body_level
        emitted_body = False
        for stmt in node.body:
            if emitted_body and isinstance(stmt, CommentBanner) and stmt.blank_before:
                lines.append("")
            lines.extend(
                render_statement(stmt, style=style, indent_level=body_level)
            )
            emitted_body = True

        if node.return_expr is not UNSET:
            ret_lines = render_expression(
                node.return_expr,
                style=style,
                indent_level=body_level,
            )
            lines.append(f"{body_prefix}return {ret_lines[0]}")
            lines.extend(ret_lines[1:])
            emitted_body = True

        if not emitted_body:
            lines.append(f"{body_prefix}pass")
        return lines

    if isinstance(node, WithStmt):
        ctx_lines = render_expression(
            node.context_expr,
            style=style,
            indent_level=indent_level,
        )
        as_suffix = f" as {node.as_name}:" if node.as_name is not None else ":"
        if len(ctx_lines) == 1:
            header = [f"{prefix}with {ctx_lines[0]}{as_suffix}"]
        else:
            header = [
                f"{prefix}with {ctx_lines[0]}",
                *ctx_lines[1:-1],
                f"{ctx_lines[-1]}{as_suffix}",
            ]
        header = _append_comment(header, node.comment)
        lines = list(header)
        body_level = indent_level + 1
        body_prefix = style.indent * body_level
        emitted_body = False
        for stmt in node.body:
            if emitted_body and isinstance(stmt, CommentBanner) and stmt.blank_before:
                lines.append("")
            lines.extend(render_statement(stmt, style=style, indent_level=body_level))
            emitted_body = True
        if not emitted_body:
            lines.append(f"{body_prefix}pass")
        return lines

    if isinstance(node, MetadataTrailer):
        key_src = format_string(node.key, style=style)
        val_src = format_literal(node.value, style=style)
        return [f"{prefix}{style.fm_alias}.runtime_metadata({key_src}, {val_src})"]

    raise TypeError(f"unsupported StatementNode type: {type(node).__name__}")


def render_script_plan(
    plan: ScriptPlan,
    *,
    style: StyleHints | None = None,
) -> str:
    """Render a full ``ScriptPlan`` into deterministic Python source text."""
    active_style = style or plan.style
    lines: list[str] = []

    for stmt in plan.statements:
        if lines:
            if isinstance(stmt, CommentBanner) and stmt.blank_before:
                if lines[-1] != "":
                    lines.append("")
            elif isinstance(stmt, FuncDefStmt):
                if lines[-1] != "":
                    lines.append("")
        lines.extend(render_statement(stmt, style=active_style, indent_level=0))

    if plan.trailers:
        if lines and lines[-1] != "":
            lines.append("")
        for trailer in plan.trailers:
            lines.extend(
                render_statement(trailer, style=active_style, indent_level=0)
            )

    if not lines:
        return ""
    while lines and lines[-1] == "":
        lines.pop()
    if not lines:
        return ""
    return active_style.newline.join(lines) + active_style.newline


def _ensure_domains_registered() -> None:
    """Lazily load all 9 domain modules so ``DOMAIN_EMITTERS`` is populated."""
    from . import domains as _domains  # noqa: F401


def _validate_build_fn_surface(
    payload: Mapping[str, object],
    *,
    style: StyleHints | None,
) -> None:
    """Reject raw ``def build() -> fm.Problem:`` targets that lack a StudyBuilder variable."""
    build_style = payload.get("build_style")
    if build_style is not None:
        if build_style in {"problem_ctor", "raw_problem"}:
            raise ValueError(
                "build_fn_raw_problem_unsupported: surgical fragment emission for raw "
                "'def build() -> fm.Problem:' scripts without a StudyBuilder variable is "
                "unsupported; use a study-backed build() or full script rewrite"
            )
        if build_style != "study":
            raise ValueError(f"unsupported build_fn build_style: {build_style!r}")
    if style is not None and style.study_var is None:
        raise ValueError(
            "build_fn_raw_problem_unsupported: build_fn fragment requires an active "
            "StudyBuilder variable (style.study_var is None); raw 'def build() -> "
            "fm.Problem:' scripts are unsupported for surgical fragment emission"
        )


def emit_domain_statements(
    domain: str,
    payload: Mapping[str, object],
    *,
    surface: SurfaceKind = "study",
    style: StyleHints | None = None,
) -> tuple[StatementNode, ...]:
    """Invoke the registered emitter for ``domain`` and return typed StatementIR nodes."""
    if surface not in _VALID_SURFACES:
        raise ValueError(f"unsupported script_builder surface: {surface!r}")
    if surface == "build_fn":
        _validate_build_fn_surface(payload, style=style)
    emitter = DOMAIN_EMITTERS.get(domain)
    if emitter is None and domain in _CANONICAL_DOMAINS:
        _ensure_domains_registered()
        emitter = DOMAIN_EMITTERS.get(domain)
    if emitter is None:
        raise ValueError(f"unsupported script_builder domain: {domain!r}")
    emitter_surface: SurfaceKind = "study" if surface == "build_fn" else surface
    emitted = tuple(emitter(payload, emitter_surface))
    if surface == "build_fn":
        return tuple(
            dataclasses.replace(stmt, meta=dataclasses.replace(stmt.meta, surface="build_fn"))
            if stmt.meta.surface != "build_fn"
            else stmt
            for stmt in emitted
        )
    return emitted


def render_domain_fragment(
    domain: str,
    payload: Mapping[str, object],
    *,
    surface: SurfaceKind = "study",
    style: StyleHints | None = None,
) -> str:
    """Render a standalone domain fragment for surgical CST splicing."""
    active_style = style or DEFAULT_STYLE
    statements = emit_domain_statements(
        domain, payload, surface=surface, style=active_style
    )
    plan = ScriptPlan(
        statements=statements,
        surface=surface,
        style=active_style,
    )
    return render_script_plan(plan, style=active_style)


def render_domain_fragment_payload(
    domain: str,
    payload: Mapping[str, object],
    *,
    surface: SurfaceKind = "study",
    style: StyleHints | None = None,
) -> dict[str, object]:
    """Render a domain fragment plus per-statement metadata JSON payload for CLI/CST bridges."""
    active_style = style or DEFAULT_STYLE
    statements = emit_domain_statements(
        domain, payload, surface=surface, style=active_style
    )
    code = render_script_plan(
        ScriptPlan(
            statements=statements,
            surface=surface,
            style=active_style,
        ),
        style=active_style,
    )
    statement_records = [
        {
            "kind": type(stmt).__name__,
            "code": render_script_plan(
                ScriptPlan(
                    statements=(stmt,),
                    surface=surface,
                    style=active_style,
                ),
                style=active_style,
            ),
            "meta": stmt.meta.to_dict(),
        }
        for stmt in statements
    ]
    return {
        "domain": domain,
        "surface": surface,
        "code": code,
        "statements": statement_records,
    }


def build_script_plan(
    doc: AuthoringDoc,
    *,
    surface: SurfaceKind | None = None,
    style: StyleHints | None = None,
) -> ScriptPlan:
    """Assemble a full deterministic ``ScriptPlan`` across all 9 Fullmag domains."""
    from . import domains

    resolved_surface: SurfaceKind = surface if surface is not None else doc.surface  # type: ignore[assignment]
    if resolved_surface not in _VALID_SURFACES:
        raise ValueError(f"unsupported script_builder surface: {resolved_surface!r}")
    active_style = style or DEFAULT_STYLE
    inner_surface: SurfaceKind = "study" if resolved_surface == "build_fn" else resolved_surface

    import_stmts: list[StatementNode] = [
        ImportStmt(
            module="fullmag",
            use_fm_alias=True,
            meta=StatementMeta(domain="imports", surface=resolved_surface),
        )
    ]
    seen_imports: set[tuple[str, str | None, tuple[tuple[str, str | None], ...], bool]] = {
        ("fullmag", None, (), True)
    }

    mask_payloads = list(doc.antennas.get("mask_field_drives") or [])
    if mask_payloads:
        for line in domains.antennas_fields._mask_library_imports(mask_payloads):
            if line.startswith("from ") and " import " in line:
                mod_part, _, names_part = line[len("from ") :].partition(" import ")
                names = tuple((n.strip(), None) for n in names_part.split(",") if n.strip())
                key = (mod_part.strip(), None, names, False)
                if key not in seen_imports:
                    seen_imports.add(key)
                    import_stmts.append(
                        ImportStmt(
                            module=mod_part.strip(),
                            names=names,
                            meta=StatementMeta(domain="imports", surface=resolved_surface),
                        )
                    )
        math_names = domains.antennas_fields._mask_math_names(mask_payloads)
        if math_names:
            names_tuple = tuple((name, None) for name in math_names)
            key = ("math", None, names_tuple, False)
            if key not in seen_imports:
                seen_imports.add(key)
                import_stmts.append(
                    ImportStmt(
                        module="math",
                        names=names_tuple,
                        meta=StatementMeta(domain="imports", surface=resolved_surface),
                    )
                )

    enabled_stages = domains.stages._enabled_scene_stages(doc.stages)
    defer_external_field = any(
        isinstance(st, Mapping) and "external_field" in st and st["external_field"] is None
        for st in enabled_stages
    )

    raw_body: list[StatementNode] = []
    raw_body.extend(
        domains.runtime_solver.emit_runtime_solver(
            doc,
            inner_surface,
            defer_external_field=defer_external_field,
        )
    )
    raw_body.extend(domains.geometry_materials.emit_geometry_materials(doc, inner_surface))
    raw_body.extend(domains.mechanics.emit_mechanics(doc, inner_surface))
    raw_body.extend(domains.transport_spin.emit_transport_spin(doc, inner_surface))
    raw_body.extend(domains.mtj.emit_mtj(doc, inner_surface))
    raw_body.extend(domains.antennas_fields.emit_antennas_fields(doc, inner_surface))
    raw_body.extend(
        domains.couplings_boundaries.emit_couplings_boundaries(
            doc,
            inner_surface,
            include_object_absorbing_boundaries=False,
        )
    )
    raw_body.extend(domains.mesh_workflow.emit_mesh_workflow(doc, inner_surface))
    raw_body.extend(domains.outputs_monitors.emit_outputs_monitors(doc, inner_surface))
    raw_body.extend(domains.stages.emit_stages(doc, inner_surface))

    body_stmts: list[StatementNode] = []
    for node in raw_body:
        if isinstance(node, ImportStmt):
            key = (node.module, node.alias, node.names, node.use_fm_alias)
            if key not in seen_imports:
                seen_imports.add(key)
                import_stmts.append(node)
        else:
            body_stmts.append(node)

    trailers: list[MetadataTrailer] = []
    meta_map = doc.metadata if isinstance(doc.metadata, Mapping) else {}
    if meta_map.get("study_pipeline") is not None and not domains.stages._study_pipeline_contains_sweep(
        meta_map["study_pipeline"]
    ):
        trailers.append(
            MetadataTrailer(
                key="study_pipeline",
                value=meta_map["study_pipeline"],
                meta=StatementMeta(domain="metadata", field_path="study_pipeline", surface=resolved_surface),
            )
        )
    if meta_map.get("material_assets") is not None:
        trailers.append(
            MetadataTrailer(
                key="material_assets",
                value=meta_map["material_assets"],
                meta=StatementMeta(domain="metadata", field_path="material_assets", surface=resolved_surface),
            )
        )
    viz_hint = meta_map.get("visualization_hint")
    if isinstance(viz_hint, Mapping) and viz_hint.get("material_constitutive") is not None:
        from .authoring_doc import canonical_material_constitutive_hint

        canonical_mc = canonical_material_constitutive_hint(
            viz_hint["material_constitutive"],
            context="SceneDocument.study.visualization_hint.material_constitutive",
        )
        if canonical_mc:
            trailers.append(
                MetadataTrailer(
                    key="material_constitutive",
                    value=canonical_mc,
                    meta=StatementMeta(domain="metadata", field_path="material_constitutive", surface=resolved_surface),
                )
            )
    hidden_ids = meta_map.get("hidden_scene_object_ids")
    if hidden_ids:
        trailers.append(
            MetadataTrailer(
                key="hidden_scene_object_ids",
                value=list(hidden_ids) if isinstance(hidden_ids, Sequence) and not isinstance(hidden_ids, (str, bytes)) else hidden_ids,
                meta=StatementMeta(domain="metadata", field_path="hidden_scene_object_ids", surface=resolved_surface),
            )
        )
    object_notes = meta_map.get("scene_object_notes")
    if isinstance(object_notes, Mapping) and object_notes:
        normalized_notes = {
            str(obj_id): str(note)
            for obj_id, note in sorted(object_notes.items())
            if isinstance(note, str) and note != ""
        }
        if normalized_notes:
            trailers.append(
                MetadataTrailer(
                    key="scene_object_notes",
                    value=normalized_notes,
                    meta=StatementMeta(domain="metadata", field_path="scene_object_notes", surface=resolved_surface),
                )
            )

    if resolved_surface == "build_fn":
        trailer_calls = [
            CallStmt(
                callee="fm.runtime_metadata",
                args=(trailer.key, trailer.value),
                meta=trailer.meta,
            )
            for trailer in trailers
        ]
        fn_node = FuncDefStmt(
            name="build",
            return_annotation="fm.Problem",
            body=(*body_stmts, *trailer_calls),
            return_expr=CallStmt(
                callee="study.to_problem",
                meta=StatementMeta(domain="runtime_solver", surface="build_fn"),
            ),
            meta=StatementMeta(domain="runtime_solver", surface="build_fn"),
        )
        final_statements: tuple[StatementNode, ...] = (*import_stmts, fn_node)
        plan_trailers: tuple[MetadataTrailer, ...] = ()
    else:
        final_statements = (*import_stmts, *body_stmts)
        plan_trailers = tuple(trailers)

    return ScriptPlan(
        statements=final_statements,
        trailers=plan_trailers,
        surface=resolved_surface,
        style=active_style,
    )


def _py_literal(value: object) -> str:
    return format_literal(
        value,
        style=DEFAULT_STYLE,
        float_mode="compact",
        allow_none=True,
        context="canonical rewrite",
    )


def rewrite_loaded_problem_script(
    loaded: LoadedProblem,
    *,
    overrides: dict[str, object] | None = None,
    write: bool = False,
    output_path: Path | None = None,
) -> dict[str, object]:
    """Render the canonical script and optionally persist it.

    ``write`` replaces the loaded source file in place and is only meant for
    scripts Fullmag itself manages.  ``output_path`` writes the canonical copy
    to a different file and never touches the loaded source, which is how a
    user-owned script is exported.  The two options are mutually exclusive.
    """
    from .domains.stages import _builder_source_kind

    if write and output_path is not None:
        raise ValueError("write and output_path are mutually exclusive")
    rendered = render_loaded_problem_as_script(loaded, overrides=overrides)
    script_path = loaded.source_path
    target_path = script_path if write else output_path

    if target_path is not None:
        target_path.parent.mkdir(parents=True, exist_ok=True)
        temp_path = target_path.with_name(f"{target_path.name}.fullmag.tmp")
        temp_path.write_text(rendered, encoding="utf-8")
        temp_path.replace(target_path)

    persisted = target_path is not None
    return {
        "script_path": str(target_path if target_path is not None else script_path),
        "source_kind": _builder_source_kind(loaded.entrypoint_kind),
        "entrypoint_kind": loaded.entrypoint_kind,
        "written": persisted,
        "bytes_written": len(rendered.encode("utf-8")) if persisted else 0,
        **({"rendered_source": rendered} if not persisted else {}),
    }


def render_loaded_problem_as_script(
    loaded: LoadedProblem,
    *,
    overrides: dict[str, object] | None = None,
    source_preparation_assets=None,
) -> str:
    """Canonical Renderer #2 orchestrated entirely through the 9 modular domain packages."""
    from fullmag.runtime.loader import LoadedStage
    from .authoring_doc import canonical_material_constitutive_hint
    from .domains import (
        antennas_fields,
        couplings_boundaries,
        geometry_materials,
        mechanics,
        mesh_workflow,
        mtj,
        outputs_monitors,
        runtime_solver,
        stages as stages_domain,
        transport_spin,
    )
    from .extractors import (
        _builder_base_problem,
        _normalize_mapping,
        _object_damping,
        _problem_external_field,
        _script_api_surface,
        _staged_mask_payloads,
        _study_outputs,
        _study_table_autosave,
    )

    source_preparation_assets = (
        source_preparation_assets
        if source_preparation_assets is not None
        else antennas_fields._source_preparation_capture_records(loaded)
    )
    overrides = _normalize_mapping(overrides)
    actual_stages = loaded.stages
    stages = actual_stages or (
        ()
        if loaded.entrypoint_kind == "flat_workspace"
        else (
            LoadedStage(
                problem=loaded.problem,
                entrypoint_kind=loaded.entrypoint_kind,
                default_until_seconds=loaded.default_until_seconds,
            ),
        )
    )

    base_problem = _builder_base_problem(loaded)
    base_field = _problem_external_field(base_problem)
    rendered_field, explicit_field_override = stages_domain._rendered_external_field(
        base_field, overrides
    )
    stages_domain._validate_stage_compatibility(
        actual_stages,
        base_field=base_field,
        explicit_field_override=explicit_field_override,
    )
    surface = _script_api_surface(base_problem, overrides=overrides)
    if any(
        getattr(loaded.antenna_inventory, name)
        for name in antennas_fields._ANTENNA_SCENE_COLLECTIONS[1:]
    ):
        surface = "study"
    mask_payloads = antennas_fields._mask_field_drive_payloads(base_problem, overrides)
    staged_mask_payloads = _staged_mask_payloads([stage.action for stage in stages])
    if mask_payloads or staged_mask_payloads:
        surface = "study"
    raw_override_stages = overrides.get("stages")
    if isinstance(raw_override_stages, list) and any(
        isinstance(st, Mapping) and st.get("enabled") is not False
        for st in raw_override_stages[len(stages):]
    ):
        surface = "study"
    active_sweep_pipeline = overrides.get(
        "study_pipeline",
        base_problem.runtime_metadata.get("study_pipeline")
        if base_problem.runtime_metadata.get("study_pipeline") is not None
        else loaded.study_pipeline,
    )
    has_sweep_pipeline = stages_domain._study_pipeline_contains_sweep(active_sweep_pipeline)
    if has_sweep_pipeline:
        surface = "study"
    magnet_vars = geometry_materials._magnet_variable_names(base_problem, overrides=overrides)
    lines: list[str] = []
    source_root = loaded.source_path.parent

    lines.extend(runtime_solver._render_header(loaded.source_path, loaded.entrypoint_kind))
    lines.append("")
    lines.append("import fullmag as fm")
    lines.extend(antennas_fields._mask_library_imports([*mask_payloads, *staged_mask_payloads]))
    math_names = sorted(
        set(antennas_fields._mask_math_names([*mask_payloads, *staged_mask_payloads]))
        | geometry_materials._field_function_math_names(
            geometry_materials._material_field_function_payloads(
                base_problem, overrides.get("geometries")
            )
        )
    )
    if math_names:
        lines.append(f"from math import {', '.join(math_names)}")
    lines.append("")
    if surface == "study":
        lines.extend(runtime_solver._render_study_binding(base_problem))
        lines.append("")

    parameter_lines = runtime_solver._render_parameters(base_problem, surface=surface)
    if parameter_lines:
        lines.extend(parameter_lines)
        lines.append("")

    lines.extend(runtime_solver._render_runtime(base_problem, overrides=overrides, surface=surface))
    lines.append("")
    stages_domain._validate_energy_terms(base_problem, overrides=overrides)
    lines.extend(
        geometry_materials._render_geometry_and_materials(
            base_problem,
            magnet_vars,
            source_root=source_root,
            overrides=overrides,
            surface=surface,
        )
    )
    rotated_dmi_lines = runtime_solver._render_rotated_interfacial_dmi(
        base_problem,
        overrides=overrides,
        surface=surface,
    )
    if rotated_dmi_lines:
        lines.append("")
        lines.extend(rotated_dmi_lines)
    field_function_names: set[str] = set()
    region_owned_lines, region_vars = geometry_materials._render_region_owned_authoring(
        base_problem,
        magnet_vars,
        source_root=source_root,
        overrides=overrides,
        function_names=field_function_names,
    )
    if region_owned_lines:
        lines.append("")
        lines.extend(region_owned_lines)
    mechanics_lines = mechanics._render_mechanics_modules_and_drives(
        base_problem,
        magnet_vars,
        overrides=overrides,
        surface=surface,
    )
    if mechanics_lines:
        lines.append("")
        lines.extend(mechanics_lines)
    mtj_lines = mtj._render_mtj_interfaces_and_circuits(
        base_problem,
        overrides=overrides,
        surface=surface,
    )
    if mtj_lines:
        lines.append("")
        lines.extend(mtj_lines)
    geom_viz_lines = geometry_materials._render_geometry_visualization_hints(
        base_problem, magnet_vars, base_problem.runtime_metadata
    )
    if geom_viz_lines:
        lines.extend(geom_viz_lines)

    stage_fields = stages_domain._external_field_stage_overrides(
        stages,
        base_field,
        overrides.get("study_pipeline"),
        explicit_field_override,
    )
    initial_field = None if None in stage_fields.values() else rendered_field
    if initial_field is not None:
        lines.extend(
            [
                "",
                "# External field",
                stages_domain._render_external_field_call(initial_field, surface),
            ]
        )

    current_module_lines = transport_spin._render_current_modules(
        base_problem,
        overrides=overrides,
        surface=surface,
    )
    if current_module_lines:
        lines.append("")
        lines.extend(current_module_lines)

    antenna_port_lines = antennas_fields._render_antenna_port_modes(
        base_problem, surface=surface, overrides=overrides
    )
    if antenna_port_lines:
        lines.append("")
        lines.extend(antenna_port_lines)

    spin_transport_lines = transport_spin._render_spin_transports(
        base_problem, surface=surface, overrides=overrides
    )
    if spin_transport_lines:
        lines.append("")
        lines.extend(spin_transport_lines)

    field_drive_lines = antennas_fields._render_field_drives(
        base_problem,
        surface=surface,
        overrides=overrides,
    )
    if field_drive_lines:
        lines.append("")
        lines.extend(field_drive_lines)

    mask_renderer = antennas_fields._MaskAntennaRenderer(
        reserved_names={
            "study",
            "fm",
            *magnet_vars.values(),
            *region_vars.values(),
            *field_function_names,
        },
        source_root=source_root,
    )
    mask_lines = antennas_fields._render_mask_field_drives(mask_payloads, mask_renderer)
    if mask_lines:
        lines.append("")
        lines.extend(mask_lines)

    oersted_lines = transport_spin._render_oersted_terms(
        base_problem, overrides=overrides, surface=surface
    )
    if oersted_lines:
        lines.append("")
        lines.extend(oersted_lines)

    spin_torque_lines = transport_spin._render_spin_torques(
        base_problem, surface=surface, overrides=overrides
    )
    if spin_torque_lines:
        lines.append("")
        lines.extend(spin_torque_lines)

    exchange_lines = runtime_solver._render_exchange(
        base_problem, overrides=overrides, surface=surface
    )
    if exchange_lines:
        lines.append("")
        lines.extend(exchange_lines)

    coupling_lines = couplings_boundaries._render_couplings(
        base_problem,
        magnet_vars,
        region_vars=region_vars,
        overrides=overrides,
        surface=surface,
    )
    if coupling_lines:
        lines.append("")
        lines.extend(coupling_lines)

    monitor_lines = outputs_monitors._render_planar_monitors(
        base_problem,
        overrides=overrides,
        surface=surface,
    )
    if monitor_lines:
        lines.append("")
        lines.extend(monitor_lines)

    demag_lines = runtime_solver._render_demag(
        base_problem, overrides=overrides, surface=surface
    )
    if demag_lines:
        lines.append("")
        lines.extend(demag_lines)

    thermal_lines = runtime_solver._render_thermal_noise(
        base_problem, surface=surface, overrides=overrides
    )
    if thermal_lines:
        lines.append("")
        lines.extend(thermal_lines)

    mesh_lines = mesh_workflow._render_mesh_workflow(
        base_problem,
        magnet_vars,
        source_root=source_root,
        overrides=overrides,
        surface=surface,
    )
    if mesh_lines:
        lines.append("")
        lines.extend(mesh_lines)

    lines.append("")
    solver_lines = runtime_solver._render_solver(
        base_problem, overrides=overrides, surface=surface
    )
    lines.extend(solver_lines)
    base_global_solver_call = (
        solver_lines[1]
        if len(solver_lines) >= 2 and solver_lines[0] == "# Solver"
        else None
    )
    base_dynamics = (
        getattr(base_problem.study, "dynamics", None)
        if base_problem.study is not None
        else None
    )

    output_lines = outputs_monitors._render_outputs(base_problem, magnet_vars, surface=surface)
    if output_lines:
        lines.append("")
        lines.extend(output_lines)

    table_autosave_lines = outputs_monitors._render_table_autosave(
        base_problem,
        overrides=overrides,
        surface=surface,
    )
    if table_autosave_lines:
        lines.append("")
        lines.extend(table_autosave_lines)

    excitation_lines = antennas_fields._render_excitation_analysis(
        base_problem,
        overrides=overrides,
        surface=surface,
    )
    if excitation_lines:
        lines.append("")
        lines.extend(excitation_lines)

    authored_problem = loaded.workspace_problem or loaded.problem

    raw_selections_override = overrides.get("selections")
    if isinstance(raw_selections_override, list):
        selections_ir = [dict(item) for item in raw_selections_override if isinstance(item, Mapping)]
    else:
        selections_ir = [sel.to_ir() for sel in authored_problem.selections]
    selections_by_id: dict[str, dict[str, object]] = {
        str(sel["id"]): dict(sel["expression"])  # type: ignore[arg-type]
        for sel in selections_ir
        if isinstance(sel.get("id"), str) and isinstance(sel.get("expression"), Mapping)
    }

    raw_constraints_override = overrides.get("magnetization_constraints")
    if isinstance(raw_constraints_override, list):
        constraints_ir = [dict(item) for item in raw_constraints_override if isinstance(item, Mapping)]
    else:
        constraints_ir = [
            constraint.to_ir(selections=authored_problem.selections)
            for constraint in authored_problem._collect_magnetization_constraints()
        ]
    from fullmag.model import Relaxation, TimeEvolution

    raw_stage_overrides = overrides.get("stages")
    stage_override_list = raw_stage_overrides if isinstance(raw_stage_overrides, list) else []
    emitted_constraint_stage_ids = {
        st.stage_id
        for idx, st in enumerate(stages)
        if st.action is None
        and isinstance(st.problem.study, (Relaxation, TimeEvolution))
        and isinstance(st.stage_id, str)
        and st.stage_id.strip()
        and not (
            idx < len(stage_override_list)
            and isinstance(stage_override_list[idx], Mapping)
            and stage_override_list[idx].get("enabled") is False
        )
    }
    if has_sweep_pipeline:
        emitted_constraint_stage_ids |= outputs_monitors._pipeline_constraint_capable_stage_ids(
            active_sweep_pipeline
        )
    region_constraints: list[dict[str, object]] = []
    study_constraints: list[dict[str, object]] = []
    stage_level_constraints: list[dict[str, object]] = []
    for entry in constraints_ir:
        if str(entry.get("kind") or "frozen_spins").strip().lower() != "frozen_spins":
            continue
        sel = entry.get("selector")
        is_region_bound = (
            isinstance(sel, Mapping)
            and sel.get("kind") == "in_region"
            and (str(sel.get("object_id") or ""), str(sel.get("region_id") or "")) in region_vars
        ) or (
            bool(entry.get("object_id"))
            and bool(entry.get("region_id"))
            and (str(entry["object_id"]), str(entry["region_id"])) in region_vars
        )
        if is_region_bound:
            region_constraints.append(entry)
        else:
            act_stage_ids = outputs_monitors._unwrap_frozen_spins_stage_ids(entry)
            if act_stage_ids is None:
                # Default all_stages activation must stay all_stages via study.add(...).
                study_constraints.append(entry)
            elif act_stage_ids and all(sid in emitted_constraint_stage_ids for sid in act_stage_ids):
                stage_level_constraints.append(entry)
            else:
                study_constraints.append(entry)

    if region_constraints or study_constraints:
        region_constraint_lines = outputs_monitors._render_region_freeze_spins_lines(
            region_constraints,
            region_vars=region_vars,
            surface="study" if surface == "study" else "flat",
            study_constraints=study_constraints,
            selections_by_id=selections_by_id,
        )
        if region_constraint_lines:
            lines.append("")
            lines.extend(region_constraint_lines)

    magnet_names = {m.object_id or m.name: m.name for m in base_problem.magnets}
    if isinstance(overrides.get("geometries"), list):
        magnet_names = {
            obj.get("object_id") or obj["name"]: obj["name"]
            for obj in overrides["geometries"]
            if isinstance(obj, dict)
            and obj.get("name")
            and (obj.get("role") or "magnet") == "magnet"
        }
    if has_sweep_pipeline and isinstance(active_sweep_pipeline, Mapping):
        from fullmag.model.dynamics import DEFAULT_GAMMA

        base_solver_dict: dict[str, object] = {}
        if base_dynamics is not None:
            base_solver_dict["integrator"] = base_dynamics.integrator
            if base_dynamics.fixed_timestep is not None:
                base_solver_dict["fixed_timestep"] = base_dynamics.fixed_timestep
            elif base_dynamics.adaptive_timestep is not None:
                base_solver_dict["adaptive_timestep"] = base_dynamics.adaptive_timestep.to_ir()
            if (
                base_dynamics.field_refresh is not None
                and base_dynamics.field_refresh.demag_interval_s is not None
            ):
                base_solver_dict["demag_interval_s"] = (
                    base_dynamics.field_refresh.demag_interval_s
                )
            if (
                base_dynamics.gamma is not None
                and abs(base_dynamics.gamma - DEFAULT_GAMMA) > 1e-12
            ):
                base_solver_dict["gamma"] = base_dynamics.gamma
        if isinstance(overrides.get("solver"), Mapping):
            base_solver_dict.update(
                {
                    k: v
                    for k, v in overrides["solver"].items()
                    if v is not None
                }
            )
        magnet_vars_by_id = {
            object_id: magnet_vars[name]
            for object_id, name in magnet_names.items()
            if name in magnet_vars
        }
        pipeline_stmts = stages_domain._emit_study_pipeline_tree(
            active_sweep_pipeline,
            surface="study",
            base_solver=base_solver_dict,
            base_field=rendered_field,
            magnet_vars=magnet_vars,
            magnet_vars_by_id=magnet_vars_by_id,
            region_vars=region_vars,
            base_alpha_by_id=_object_damping(base_problem),
            source_root=source_root,
            source_preparation_assets=source_preparation_assets,
            stage_level_constraints=stage_level_constraints,
            selections_by_id=selections_by_id,
        )
        stage_lines = []
        for stmt in pipeline_stmts:
            stage_lines.extend(render_statement(stmt, style=DEFAULT_STYLE, indent_level=0))
    else:
        stage_lines = stages_domain._render_stages(
            stages,
            overrides=overrides,
            surface=surface,
            magnet_vars=magnet_vars,
            initial_outputs=_study_outputs(base_problem.study),
            initial_table=_study_table_autosave(base_problem.study),
            base_damping=_object_damping(base_problem),
            stage_fields=stage_fields,
            base_field=rendered_field,
            initial_field=initial_field,
            magnet_names=magnet_names,
            region_vars=region_vars,
            source_root=source_root,
            mask_renderer=mask_renderer,
            source_preparation_assets=source_preparation_assets,
            stage_level_constraints=stage_level_constraints,
            selections_by_id=selections_by_id,
            base_dynamics=base_dynamics,
            base_global_solver_call=base_global_solver_call,
        )
    if stage_lines:
        lines.append("")
        lines.extend(stage_lines)

    declaration_lines = antennas_fields._render_antenna_inventory_declarations(
        {
            collection: [
                (
                    item.to_ir(source_root=source_root)
                    if collection == "antenna_field_solve_stages"
                    else item.to_ir()
                )
                for item in getattr(authored_problem, collection)
            ]
            for collection in antennas_fields._ANTENNA_SCENE_COLLECTIONS[1:]
        },
        [stage.action for stage in stages if isinstance(stage.action, dict)],
        source_preparation_assets=source_preparation_assets,
    )
    if declaration_lines:
        lines.append("")
        lines.extend(declaration_lines)

    authored_pipeline = overrides.get(
        "study_pipeline", base_problem.runtime_metadata.get("study_pipeline")
    )
    if authored_pipeline is not None and not has_sweep_pipeline:
        lines.append(f"fm.runtime_metadata('study_pipeline', {_py_literal(authored_pipeline)})")

    lines.extend(
        runtime_solver._render_execution_intent(
            authored_problem.runtime_metadata, overrides=overrides, surface=surface
        )
    )
    material_metadata = overrides.get(
        "material_assets", base_problem.runtime_metadata.get("material_assets")
    )
    if material_metadata is not None:
        from fullmag.runtime.material_assets import canonical_material_assets

        material_assets_literal = format_literal(
            canonical_material_assets(material_metadata),
            style=DEFAULT_STYLE,
            float_mode="roundtrip",
            allow_none=True,
            context="canonical rewrite",
        )
        lines.append(f"fm.runtime_metadata('material_assets', {material_assets_literal})")

    base_runtime_meta = _normalize_mapping(base_problem.runtime_metadata)
    base_viz_hint = _normalize_mapping(base_runtime_meta.get("visualization_hint"))
    scene_viz_override = overrides.get("visualization_hint")
    if scene_viz_override is not None:
        if not isinstance(scene_viz_override, Mapping):
            raise ValueError("SceneDocument.study.visualization_hint must be an object")
        material_constitutive_meta = scene_viz_override.get("material_constitutive")
    else:
        material_constitutive_meta = base_runtime_meta.get(
            "material_constitutive",
            base_viz_hint.get("material_constitutive"),
        )
    if material_constitutive_meta is not None:
        canonical_mc = canonical_material_constitutive_hint(
            material_constitutive_meta,
            context="SceneDocument.study.visualization_hint.material_constitutive",
        )
        if canonical_mc:
            lines.append(
                f"fm.runtime_metadata('material_constitutive', {_py_literal(canonical_mc)})"
            )

    hidden_object_ids = overrides.get(
        "hidden_scene_object_ids",
        authored_problem.runtime_metadata.get("hidden_scene_object_ids"),
    )
    if hidden_object_ids:
        lines.append(
            f"fm.runtime_metadata('hidden_scene_object_ids', {_py_literal(hidden_object_ids)})"
        )

    object_notes = overrides.get(
        "scene_object_notes",
        authored_problem.runtime_metadata.get("scene_object_notes"),
    )
    if isinstance(object_notes, Mapping) and object_notes:
        normalized_notes = {
            str(obj_id): str(note)
            for obj_id, note in sorted(object_notes.items())
            if isinstance(note, str) and note != ""
        }
        if normalized_notes:
            lines.append(
                f"fm.runtime_metadata('scene_object_notes', {_py_literal(normalized_notes)})"
            )

    return "\n".join(lines).rstrip() + "\n"


def render_scene_document_as_script(
    scene_document: Mapping[str, object],
    *,
    include_authored_stages: bool = True,
    include_legacy_relax_stages: bool = True,
    _source_root: str | Path | None = None,
    source_preparation_assets=None,
) -> str:
    """Render a canonical Python script directly from a SceneDocument (0 exec, 0 temp files)."""
    import copy

    from fullmag.runtime.scene_document import (
        build_builder_from_scene_document,
        builder_overrides_from_scene_document,
    )
    from .direct_problem import (
        _flat_pipeline_for_stage_magnetization,
        _inherit_scene_stage_timestep,
        _scene_pipeline_contains_macro,
        materialize_loaded_problem,
        resolve_pinned_fem_mesh_source,
    )
    from .domains.mesh_workflow import _omit_scene_mesh_editor_defaults
    from .domains.stages import _enabled_scene_stages, _scene_antenna_stage_sequence

    scene = dict(scene_document)
    if include_authored_stages:
        study = scene.get("study")
        if isinstance(study, Mapping) and any(
            isinstance(stage, Mapping) and stage.get("kind") in (
                "mesh", "compute_fields", "compute_energies", "parameter_sweep"
            )
            for stage in study.get("stages") or ()
        ):
            from fullmag.live.shared_study import prepare_shared_study

            points = prepare_shared_study(scene)
            scene = next(points).scene
            if next(points, None) is not None:
                raise ValueError(
                    "parameter_sweep requires separate scripts. Render each scene "
                    "from fullmag.live.prepare_shared_study independently."
                )
            study = scene["study"]
        if isinstance(study, Mapping) and study.get("study_pipeline") is None:
            pipeline = _flat_pipeline_for_stage_magnetization(study)
            if pipeline is not None:
                scene["study"] = {**study, "study_pipeline": pipeline}
    builder = build_builder_from_scene_document(scene, source_root=_source_root)
    if include_authored_stages and _scene_pipeline_contains_macro(
        builder.get("study_pipeline")
    ):
        raise ValueError(
            "scene_document_macro_requires_shared_study_pipeline_materializer: "
            "render the SceneDocument through the shared execution pipeline"
        )

    loaded = materialize_loaded_problem(
        scene,
        source_root=_source_root,
        lightweight_assets=True,
        include_authored_stages=include_authored_stages,
        include_legacy_relax_stages=include_legacy_relax_stages,
        source_preparation_assets=source_preparation_assets,
        load_pinned_mesh=False,
    )

    scene_for_render = copy.deepcopy(scene)
    if include_authored_stages:
        study_for_render = scene_for_render.get("study")
        if isinstance(study_for_render, dict):
            study_for_render["stages"] = _enabled_scene_stages(
                _scene_antenna_stage_sequence(builder)
            )
    _inherit_scene_stage_timestep(scene_for_render, builder)
    overrides = builder_overrides_from_scene_document(
        scene_for_render, source_root=_source_root
    )
    persisted_mesh = overrides.get("fem_domain_mesh")
    if _source_root is not None and isinstance(persisted_mesh, Mapping):
        resolved_mesh = resolve_pinned_fem_mesh_source(
            persisted_mesh, source_root=_source_root
        )
        overrides["fem_domain_mesh"] = {
            **dict(persisted_mesh),
            "source": resolved_mesh.as_posix(),
        }
    _omit_scene_mesh_editor_defaults(overrides)
    return render_loaded_problem_as_script(
        loaded,
        overrides=overrides,
        source_preparation_assets=source_preparation_assets,
    )


def render_loaded_problem_as_flat_script(
    loaded: LoadedProblem,
    *,
    overrides: dict[str, object] | None = None,
) -> str:
    return render_loaded_problem_as_script(loaded, overrides=overrides)


__all__ = [
    "DOMAIN_EMITTERS",
    "DomainEmitter",
    "build_script_plan",
    "emit_domain_statements",
    "register_domain_emitter",
    "render_domain_fragment",
    "render_domain_fragment_payload",
    "render_expression",
    "render_loaded_problem_as_flat_script",
    "render_loaded_problem_as_script",
    "render_scene_document_as_script",
    "render_script_plan",
    "render_statement",
    "rewrite_loaded_problem_script",
]
