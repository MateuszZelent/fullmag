"""Typed StatementIR nodes and unified deterministic literal formatting for script_builder."""

from __future__ import annotations

from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field
import json
import math
import numbers
from typing import Any, Literal, Union


SurfaceKind = Literal["study", "flat", "build_fn"]
QuoteKind = Literal['"', "'"]
NewlineKind = Literal["\n", "\r\n"]
FloatMode = Literal["roundtrip", "compact"]

_VALID_SURFACES = frozenset({"study", "flat", "build_fn"})


class _UnsetType:
    """Sentinel distinguishing omitted expressions from explicit None literals."""

    def __repr__(self) -> str:
        return "<UNSET>"


UNSET = _UnsetType()


@dataclass(frozen=True)
class StyleHints:
    """Formatting preferences shared by canonical rendering and CST fragment insertion."""

    indent: str = "    "
    quote: QuoteKind = '"'
    newline: NewlineKind = "\n"
    trailing_comma: bool = True
    fm_alias: str = "fm"
    study_var: str | None = "study"

    def __post_init__(self) -> None:
        if self.quote not in {'"', "'"}:
            raise ValueError(
                f"StyleHints.quote must be '\"' or \"'\", got {self.quote!r}"
            )
        if self.newline not in {"\n", "\r\n"}:
            raise ValueError(
                f"StyleHints.newline must be '\\n' or '\\r\\n', got {self.newline!r}"
            )
        if not self.indent or any(ch not in {" ", "\t"} for ch in self.indent):
            raise ValueError(
                "StyleHints.indent must be a non-empty sequence of spaces or tabs"
            )
        if not isinstance(self.fm_alias, str) or not self.fm_alias.isidentifier():
            raise ValueError(
                f"StyleHints.fm_alias must be a valid identifier, got {self.fm_alias!r}"
            )
        if self.study_var is not None and (
            not isinstance(self.study_var, str) or not self.study_var.isidentifier()
        ):
            raise ValueError(
                f"StyleHints.study_var must be a valid identifier or None, got {self.study_var!r}"
            )

    @classmethod
    def from_mapping(cls, data: Mapping[str, object]) -> "StyleHints":
        """Parse either native ``StyleHints`` JSON or Rust ``DetectedStyle`` JSON."""
        if not isinstance(data, Mapping):
            raise ValueError("style hints must be a JSON object")
        allowed_keys = frozenset(
            {
                "indent",
                "quote",
                "newline",
                "trailing_comma",
                "fm_alias",
                "study_var",
                "line_ending",
                "quote_style",
                "indent_width",
                "uses_tabs",
                "has_bom",
            }
        )
        unknown = sorted(str(k) for k in data if k not in allowed_keys)
        if unknown:
            raise ValueError(f"unsupported style hint field(s): {', '.join(unknown)}")

        if "has_bom" in data and not isinstance(data["has_bom"], bool):
            raise ValueError("StyleHints.has_bom must be a boolean")

        # Indentation: native `indent` takes precedence; otherwise derive from Rust `uses_tabs` / `indent_width`.
        if "indent" in data:
            raw_indent = data["indent"]
            if not isinstance(raw_indent, str):
                raise ValueError("StyleHints.indent must be a string")
            indent = raw_indent
        else:
            uses_tabs = data.get("uses_tabs", False)
            if not isinstance(uses_tabs, bool):
                raise ValueError("StyleHints.uses_tabs must be a boolean")
            if uses_tabs:
                indent = "\t"
            elif "indent_width" in data:
                raw_width = data["indent_width"]
                if isinstance(raw_width, bool) or not isinstance(raw_width, int) or raw_width < 1:
                    raise ValueError("StyleHints.indent_width must be a positive integer")
                indent = " " * raw_width
            else:
                indent = cls.indent

        # Quotes: native `quote` or Rust `quote_style` ("double" | "single").
        if "quote" in data:
            raw_quote = data["quote"]
            if not isinstance(raw_quote, str):
                raise ValueError("StyleHints.quote must be a string")
            quote: QuoteKind = raw_quote  # type: ignore[assignment]
        elif "quote_style" in data:
            qs = data["quote_style"]
            if qs in ("double", '"'):
                quote = '"'
            elif qs in ("single", "'"):
                quote = "'"
            else:
                raise ValueError(
                    f"StyleHints.quote_style must be 'double' or 'single', got {qs!r}"
                )
        else:
            quote = cls.quote

        # Line endings: native `newline` or Rust `line_ending` ("lf" | "crlf").
        if "newline" in data:
            raw_nl = data["newline"]
            if not isinstance(raw_nl, str):
                raise ValueError("StyleHints.newline must be a string")
            newline: NewlineKind = raw_nl  # type: ignore[assignment]
        elif "line_ending" in data:
            le = data["line_ending"]
            if le in ("lf", "\n"):
                newline = "\n"
            elif le in ("crlf", "\r\n"):
                newline = "\r\n"
            else:
                raise ValueError(
                    f"StyleHints.line_ending must be 'lf' or 'crlf', got {le!r}"
                )
        else:
            newline = cls.newline

        raw_tc = data.get("trailing_comma", cls.trailing_comma)
        if not isinstance(raw_tc, bool):
            raise ValueError("StyleHints.trailing_comma must be a boolean")

        raw_fm = data.get("fm_alias", cls.fm_alias)
        if not isinstance(raw_fm, str):
            raise ValueError("StyleHints.fm_alias must be a string")

        raw_study_var = data["study_var"] if "study_var" in data else cls.study_var
        if raw_study_var is not None and not isinstance(raw_study_var, str):
            raise ValueError("StyleHints.study_var must be a string or None")

        return cls(
            indent=indent,
            quote=quote,
            newline=newline,
            trailing_comma=raw_tc,
            fm_alias=raw_fm,
            study_var=raw_study_var,
        )


DEFAULT_STYLE = StyleHints()


@dataclass(frozen=True)
class StatementMeta:
    """Provenance metadata attaching each StatementNode to its authoring domain and target."""

    domain: str
    entity_id: str | None = None
    stage_id: str | None = None
    field_path: str | None = None
    surface: SurfaceKind = "study"

    def __post_init__(self) -> None:
        if not isinstance(self.domain, str) or not self.domain.strip():
            raise ValueError("StatementMeta.domain must be a non-empty string")
        if self.surface not in _VALID_SURFACES:
            raise ValueError(f"unsupported StatementMeta.surface: {self.surface!r}")

    def to_dict(self) -> dict[str, str | None]:
        return {
            "domain": self.domain,
            "entity_id": self.entity_id,
            "stage_id": self.stage_id,
            "field_path": self.field_path,
            "surface": self.surface,
        }


@dataclass(frozen=True)
class RawExpr:
    """Verbatim Python expression emitted without string quoting."""

    source: str

    def __post_init__(self) -> None:
        if not isinstance(self.source, str) or not self.source.strip():
            raise ValueError("RawExpr.source must be a non-empty string")

    def __str__(self) -> str:
        return self.source

    def __repr__(self) -> str:
        return self.source


@dataclass(frozen=True)
class ImportStmt:
    """Python import or from-import statement."""

    module: str
    alias: str | None = None
    names: tuple[tuple[str, str | None], ...] = ()
    use_fm_alias: bool = False
    meta: StatementMeta = field(
        default_factory=lambda: StatementMeta(domain="imports")
    )

    def __post_init__(self) -> None:
        if not isinstance(self.module, str) or not self.module.strip():
            raise ValueError("ImportStmt.module must be a non-empty string")
        if not isinstance(self.names, tuple):
            object.__setattr__(self, "names", tuple(self.names))


@dataclass(frozen=True)
class AssignStmt:
    """Variable or attribute assignment statement."""

    target: str
    value: object
    type_annotation: str | None = None
    comment: str | None = None
    meta: StatementMeta = field(
        default_factory=lambda: StatementMeta(domain="runtime_solver")
    )

    def __post_init__(self) -> None:
        if not isinstance(self.target, str) or not self.target.strip():
            raise ValueError("AssignStmt.target must be a non-empty string")


@dataclass(frozen=True)
class CallStmt:
    """Function or method call statement (also composable as an expression)."""

    callee: str
    args: tuple[object, ...] = ()
    kwargs: tuple[tuple[str, object], ...] = ()
    multiline: bool = False
    comment: str | None = None
    meta: StatementMeta = field(
        default_factory=lambda: StatementMeta(domain="runtime_solver")
    )

    def __post_init__(self) -> None:
        if not isinstance(self.callee, str) or not self.callee.strip():
            raise ValueError("CallStmt.callee must be a non-empty string")
        if not isinstance(self.args, tuple):
            object.__setattr__(self, "args", tuple(self.args))
        if isinstance(self.kwargs, Mapping):
            object.__setattr__(self, "kwargs", tuple(self.kwargs.items()))
        elif not isinstance(self.kwargs, tuple):
            object.__setattr__(self, "kwargs", tuple(self.kwargs))


@dataclass(frozen=True)
class MethodChainStmt:
    """Fluent method chain optionally bound to a target variable."""

    base: Union[CallStmt, RawExpr, str]
    calls: tuple[CallStmt, ...] = ()
    assign_to: str | None = None
    multiline: bool = False
    comment: str | None = None
    meta: StatementMeta = field(
        default_factory=lambda: StatementMeta(domain="geometry_materials")
    )

    def __post_init__(self) -> None:
        if not isinstance(self.calls, tuple):
            object.__setattr__(self, "calls", tuple(self.calls))


@dataclass(frozen=True)
class FuncDefStmt:
    """Python function definition containing nested StatementIR nodes."""

    name: str
    params: tuple[str, ...] = ()
    return_annotation: str | None = None
    body: tuple[StatementNode, ...] = ()
    return_expr: object = UNSET
    decorators: tuple[str, ...] = ()
    meta: StatementMeta = field(
        default_factory=lambda: StatementMeta(domain="runtime_solver")
    )

    def __post_init__(self) -> None:
        if not isinstance(self.name, str) or not self.name.isidentifier():
            raise ValueError(
                f"FuncDefStmt.name must be a valid identifier, got {self.name!r}"
            )
        if not isinstance(self.params, tuple):
            object.__setattr__(self, "params", tuple(self.params))
        if not isinstance(self.body, tuple):
            object.__setattr__(self, "body", tuple(self.body))
        if not isinstance(self.decorators, tuple):
            object.__setattr__(self, "decorators", tuple(self.decorators))


@dataclass(frozen=True)
class WithStmt:
    """Python ``with <context_expr> [as <as_name>]:`` block containing nested StatementIR nodes."""

    context_expr: object
    as_name: str | None = None
    body: tuple[StatementNode, ...] = ()
    comment: str | None = None
    meta: StatementMeta = field(
        default_factory=lambda: StatementMeta(domain="stages")
    )

    def __post_init__(self) -> None:
        if self.as_name is not None and (
            not isinstance(self.as_name, str) or not self.as_name.isidentifier()
        ):
            raise ValueError(
                f"WithStmt.as_name must be a valid identifier or None, got {self.as_name!r}"
            )
        if not isinstance(self.body, tuple):
            object.__setattr__(self, "body", tuple(self.body))


@dataclass(frozen=True)
class CommentBanner:
    """Section banner or explanatory comment line(s)."""

    text: str
    blank_before: bool = True
    meta: StatementMeta = field(
        default_factory=lambda: StatementMeta(domain="comments")
    )


@dataclass(frozen=True)
class MetadataTrailer:
    """Canonical ``fm.runtime_metadata(key, value)`` trailer call."""

    key: str
    value: object
    meta: StatementMeta = field(
        default_factory=lambda: StatementMeta(domain="metadata")
    )

    def __post_init__(self) -> None:
        if not isinstance(self.key, str) or not self.key.strip():
            raise ValueError("MetadataTrailer.key must be a non-empty string")


StatementNode = Union[
    ImportStmt,
    AssignStmt,
    CallStmt,
    MethodChainStmt,
    FuncDefStmt,
    WithStmt,
    CommentBanner,
    MetadataTrailer,
]


@dataclass(frozen=True)
class ScriptPlan:
    """Ordered, typed statement plan ready for deterministic Python emission."""

    statements: tuple[StatementNode, ...] = ()
    surface: SurfaceKind = "study"
    style: StyleHints = field(default_factory=lambda: DEFAULT_STYLE)
    trailers: tuple[MetadataTrailer, ...] = ()
    metadata: dict[str, Any] = field(default_factory=dict)

    def __post_init__(self) -> None:
        if not isinstance(self.statements, tuple):
            object.__setattr__(self, "statements", tuple(self.statements))
        if not isinstance(self.trailers, tuple):
            object.__setattr__(self, "trailers", tuple(self.trailers))
        if self.surface not in _VALID_SURFACES:
            raise ValueError(f"unsupported ScriptPlan.surface: {self.surface!r}")


def resolve_symbol_prefix(name: str, style: StyleHints) -> str:
    """Adapt canonical ``fm`` / ``study`` root symbols to the requested StyleHints."""
    if name == "fm":
        return style.fm_alias
    if name.startswith("fm."):
        return f"{style.fm_alias}.{name[3:]}"
    if name == "study":
        return style.study_var if style.study_var is not None else style.fm_alias
    if name.startswith("study."):
        root = style.study_var if style.study_var is not None else style.fm_alias
        return f"{root}.{name[6:]}"
    return name


def _escape_single_quoted(value: str) -> str:
    out = ["'"]
    for ch in value:
        if ch == "\\":
            out.append("\\\\")
        elif ch == "'":
            out.append("\\'")
        elif ch == "\n":
            out.append("\\n")
        elif ch == "\r":
            out.append("\\r")
        elif ch == "\t":
            out.append("\\t")
        elif ch == "\b":
            out.append("\\b")
        elif ch == "\f":
            out.append("\\f")
        elif ord(ch) < 0x20 or ord(ch) == 0x7F:
            out.append(f"\\x{ord(ch):02x}")
        else:
            out.append(ch)
    out.append("'")
    return "".join(out)


def format_string(value: str, *, style: StyleHints | None = None) -> str:
    """Format a Python string literal respecting ``StyleHints.quote``."""
    if not isinstance(value, str):
        raise ValueError(
            f"string literal expected str, got {type(value).__name__}"
        )
    active_style = style or DEFAULT_STYLE
    if active_style.quote == "'":
        return _escape_single_quoted(value)
    return json.dumps(value)


def format_float_roundtrip(
    value: float,
    *,
    context: str = "float literal",
) -> str:
    """Render a finite float as a bit-exact IEEE-754 Python literal."""
    if isinstance(value, bool) or not isinstance(value, numbers.Real):
        raise ValueError(
            f"{context} must be a finite number, got {type(value).__name__}"
        )
    numeric = float(value)
    if not math.isfinite(numeric):
        raise ValueError(f"{context} must be a finite number, got {value!r}")
    return repr(numeric)


def format_number(
    value: int | float,
    *,
    exact: bool = True,
    context: str = "numeric literal",
) -> str:
    """Format a finite numeric literal using either exact repr or compact ``.12g``."""
    if isinstance(value, bool) or not isinstance(value, numbers.Real):
        raise ValueError(
            f"{context} must be a finite number, got {type(value).__name__}"
        )
    if isinstance(value, numbers.Integral) and exact:
        return str(int(value))
    numeric = float(value)
    if not math.isfinite(numeric):
        raise ValueError(f"{context} must be a finite number, got {value!r}")
    return repr(numeric) if exact else format(numeric, ".12g")


def format_compact_roundtrip(value: float) -> str:
    """Keep compact literals such as 0 without rounding lattice data."""
    compact = format_number(value, exact=False)
    return compact if float(compact) == value else format_float_roundtrip(value)


def format_literal(
    value: object,
    *,
    style: StyleHints | None = None,
    float_mode: FloatMode = "roundtrip",
    allow_none: bool = True,
    context: str = "literal",
) -> str:
    """Format any supported Python literal value deterministically and fail-closed on NaN/Inf."""
    active_style = style or DEFAULT_STYLE
    if isinstance(value, RawExpr):
        return value.source
    if value is None:
        if allow_none:
            return "None"
        raise ValueError(f"{context} contains unsupported value NoneType")
    if isinstance(value, bool):
        return "True" if value else "False"
    if isinstance(value, numbers.Integral):
        if float_mode == "compact":
            return format_number(float(value), exact=False, context=context)
        return str(int(value))
    if isinstance(value, numbers.Real):
        if float_mode == "compact":
            return format_number(float(value), exact=False, context=context)
        return format_float_roundtrip(float(value), context=context)
    if isinstance(value, str):
        return format_string(value, style=active_style)
    if isinstance(value, tuple):
        if not value:
            return "()"
        items = [
            format_literal(
                item,
                style=active_style,
                float_mode=float_mode,
                allow_none=allow_none,
                context=context,
            )
            for item in value
        ]
        suffix = "," if len(items) == 1 else ""
        return "(" + ", ".join(items) + suffix + ")"
    if isinstance(value, list):
        items = [
            format_literal(
                item,
                style=active_style,
                float_mode=float_mode,
                allow_none=allow_none,
                context=context,
            )
            for item in value
        ]
        return "[" + ", ".join(items) + "]"
    if isinstance(value, Mapping):
        items = [
            f"{format_string(str(key), style=active_style)}: "
            f"{format_literal(item, style=active_style, float_mode=float_mode, allow_none=allow_none, context=context)}"
            for key, item in sorted(value.items(), key=lambda pair: str(pair[0]))
        ]
        return "{" + ", ".join(items) + "}"
    raise ValueError(f"{context} contains unsupported value {type(value).__name__}")


__all__ = [
    "AssignStmt",
    "CallStmt",
    "CommentBanner",
    "DEFAULT_STYLE",
    "FloatMode",
    "FuncDefStmt",
    "ImportStmt",
    "MetadataTrailer",
    "MethodChainStmt",
    "NewlineKind",
    "QuoteKind",
    "RawExpr",
    "ScriptPlan",
    "StatementMeta",
    "StatementNode",
    "StyleHints",
    "SurfaceKind",
    "UNSET",
    "WithStmt",
    "format_compact_roundtrip",
    "format_float_roundtrip",
    "format_literal",
    "format_number",
    "format_string",
    "resolve_symbol_prefix",
]
