"""Pure-stdlib MuMax3 (.mx3) importer and canonical Fullmag DSL translator."""

from __future__ import annotations

from pathlib import Path

from .ast_nodes import Mx3InterpretError, Mx3SyntaxError
from .emitter import Mx3TranslationResult, emit_fullmag_script
from .interpreter import interpret_mx3
from .parser import (
    DEFAULT_MAX_INCLUDES,
    DEFAULT_MAX_INCLUDE_DEPTH,
    DEFAULT_MAX_NESTING_DEPTH,
    DEFAULT_MAX_SOURCE_BYTES,
    parse_mx3,
)
from .registry import API_REGISTRY, METHOD_REGISTRY


def translate_mx3(
    source: str,
    *,
    source_path: Path | None = None,
    study_name: str = "mx3_import",
    include_fork_symbols: bool = True,
    max_loop_iterations: int = 100_000,
    max_statements: int = 5_000_000,
    max_source_bytes: int = DEFAULT_MAX_SOURCE_BYTES,
    max_includes: int = DEFAULT_MAX_INCLUDES,
    max_include_depth: int = DEFAULT_MAX_INCLUDE_DEPTH,
    max_nesting_depth: int = DEFAULT_MAX_NESTING_DEPTH,
) -> Mx3TranslationResult:
    """Parse, interpret, and translate a MuMax3 script string into Fullmag Python."""
    program = parse_mx3(
        source,
        source_path=source_path,
        max_source_bytes=max_source_bytes,
        max_includes=max_includes,
        max_include_depth=max_include_depth,
        max_nesting_depth=max_nesting_depth,
    )
    state = interpret_mx3(
        program,
        source_path=source_path,
        include_fork_symbols=include_fork_symbols,
        max_loop_iterations=max_loop_iterations,
        max_statements=max_statements,
    )
    return emit_fullmag_script(state, study_name=study_name)


def translate_mx3_file(
    path: str | Path,
    *,
    study_name: str | None = None,
    include_fork_symbols: bool = True,
    max_loop_iterations: int = 100_000,
    max_statements: int = 5_000_000,
    max_source_bytes: int = DEFAULT_MAX_SOURCE_BYTES,
    max_includes: int = DEFAULT_MAX_INCLUDES,
    max_include_depth: int = DEFAULT_MAX_INCLUDE_DEPTH,
    max_nesting_depth: int = DEFAULT_MAX_NESTING_DEPTH,
) -> Mx3TranslationResult:
    """Read and translate a MuMax3 (.mx3) file on disk into Fullmag Python."""
    mx3_path = Path(path)
    if mx3_path.stat().st_size > max_source_bytes:
        raise Mx3SyntaxError(f"source file exceeds max_source_bytes ({max_source_bytes})", 1, 1)
    source = mx3_path.read_text(encoding="utf-8", errors="replace")
    resolved_study_name = study_name if study_name is not None else (mx3_path.stem or "mx3_import")
    return translate_mx3(
        source,
        source_path=mx3_path,
        study_name=resolved_study_name,
        include_fork_symbols=include_fork_symbols,
        max_loop_iterations=max_loop_iterations,
        max_statements=max_statements,
        max_source_bytes=max_source_bytes,
        max_includes=max_includes,
        max_include_depth=max_include_depth,
        max_nesting_depth=max_nesting_depth,
    )


__all__ = [
    "API_REGISTRY",
    "METHOD_REGISTRY",
    "Mx3InterpretError",
    "Mx3SyntaxError",
    "Mx3TranslationResult",
    "emit_fullmag_script",
    "interpret_mx3",
    "parse_mx3",
    "translate_mx3",
    "translate_mx3_file",
]
