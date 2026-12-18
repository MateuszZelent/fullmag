//! Single-pass `tree-sitter-python` CST analyzer:
//! - Error-tolerant parsing for live half-typed code,
//! - `# %%` Jupyter/VS Code cell section discovery,
//! - Top-level constant definitions with `def_span`, `value_span`, and usage counts,
//! - Syntax diagnostics from `ERROR` and `MISSING` CST nodes,
//! - File style (`DetectedStyle`) and authoring surface (`ScriptSurface`) detection.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use tree_sitter::{InputEdit, Node, Parser, Point, Tree};

use crate::cursor::{
    build_commands_and_static_bindings, collect_error_incomplete_commands, document_cursor_context,
    resolve_cursor_context, resolve_cursor_context_from_parts,
};
use crate::option_a::{
    classify_expression, compact_dotted_text, eval_numeric_or_unit_scaled, lookup_fullmag_unit,
    node_text, parse_python_string_node, ConstSymbolInfo, HandleEpoch, ScopeContext, SymbolTable,
};
use crate::provenance_join::{join_provenance_with_sites, CstSite, CstSiteKind};
use crate::schema::DslSchema;
use crate::{
    ByteRange, CellSection, ConstDefinition, CursorContext, DetectedStyle, DiagnosticSeverity,
    LineCol, LineEnding, ParsedCommand, QuoteStyle, RuntimeCallSite, ScriptAnalysis,
    ScriptDiagnostic, ScriptSurface,
};

thread_local! {
    static PYTHON_PARSER: RefCell<Parser> = RefCell::new({
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_python::LANGUAGE.into())
            .expect("tree-sitter-python grammar must load");
        parser
    });
}

/// Parses Python source with a thread-local reusable `tree-sitter` parser.
pub(crate) fn parse_python(source: &str) -> Option<Tree> {
    parse_python_with_old(source, None)
}

pub(crate) fn parse_python_with_old(source: &str, old_tree: Option<&Tree>) -> Option<Tree> {
    PYTHON_PARSER.with(|parser| parser.borrow_mut().parse(source, old_tree))
}

/// Primary public entry point: runs non-executing CST analysis on `source`,
/// resolves cursor context, classifies Option-A editability, and joins optional
/// runtime provenance (or builds static fallback bindings when `runtime_trace` is `None`).
pub fn analyze_script(
    source: &str,
    cursor_byte: Option<usize>,
    schema: &DslSchema,
    runtime_trace: Option<&[RuntimeCallSite]>,
) -> ScriptAnalysis {
    analyze_script_with_path(source, None, cursor_byte, schema, runtime_trace)
}

/// File-aware variant of [`analyze_script`] that filters `runtime_trace` entries
/// against `script_path` so call sites from other imported modules yield `Unmapped`.
pub fn analyze_script_with_path(
    source: &str,
    script_path: Option<&str>,
    cursor_byte: Option<usize>,
    schema: &DslSchema,
    runtime_trace: Option<&[RuntimeCallSite]>,
) -> ScriptAnalysis {
    let has_bom = source.starts_with('\u{feff}');
    let bom_offset = if has_bom { 3 } else { 0 };
    let parse_src = &source[bom_offset..];
    let adjusted_cursor = cursor_byte.map(|b| b.saturating_sub(bom_offset));
    let line_index = LineIndex::new(parse_src);
    let Some(tree) = parse_python(parse_src) else {
        let cursor_pos = cursor_byte
            .map(|b| clamp_to_char_boundary(source, b))
            .unwrap_or(0);
        return ScriptAnalysis {
            surface: ScriptSurface::FlatModule,
            style: DetectedStyle {
                has_bom,
                line_ending: line_index.detected_line_ending(),
                ..DetectedStyle::default()
            },
            cells: Vec::new(),
            constants: Vec::new(),
            commands: Vec::new(),
            diagnostics: Vec::new(),
            bindings: Vec::new(),
            cursor_context: document_cursor_context(source, cursor_pos, &LineIndex::new(source)),
            has_syntax_errors: false,
            line_count: line_index.line_count(),
        };
    };

    let mut collected = collect_cst_with_index(&tree, parse_src, &line_index);
    collected.style.has_bom = has_bom;
    let (mut commands, static_bindings) = build_commands_and_static_bindings(
        parse_src,
        &line_index,
        schema,
        &collected.symbols,
        &collected.sites,
        runtime_trace.is_none(),
    );

    if tree.root_node().has_error() {
        collect_error_incomplete_commands(
            tree.root_node(),
            parse_src,
            schema,
            &collected.symbols,
            ScopeContext::default(),
            &mut commands,
        );
        commands.sort_by_key(|c| (c.span.start, c.span.end));
    }

    finalize_cell_command_counts(&mut collected.cells, &commands);

    let bindings = match runtime_trace {
        Some(trace) => join_provenance_with_sites(
            parse_src,
            script_path,
            schema,
            &collected.symbols,
            &collected.sites,
            trace,
        ),
        None => static_bindings,
    };

    let cursor_context = resolve_cursor_context(
        tree.root_node(),
        parse_src,
        adjusted_cursor,
        &line_index,
        schema,
        &collected,
        &commands,
    );

    let has_syntax_errors =
        !collected.diagnostics.is_empty() || tree.root_node().has_error();

    let mut analysis = ScriptAnalysis {
        surface: collected.surface,
        style: collected.style,
        cells: collected.cells,
        constants: collected.constants,
        commands,
        diagnostics: collected.diagnostics,
        bindings,
        cursor_context,
        has_syntax_errors,
        line_count: line_index.line_count(),
    };
    if bom_offset > 0 {
        shift_analysis_spans(&mut analysis, bom_offset, source.len());
    }
    analysis
}

fn shift_range(range: &mut ByteRange, offset: usize) {
    if range.start != 0 || range.end != 0 {
        range.start += offset;
        range.end += offset;
    }
}

fn shift_editability(edit: &mut crate::EditabilityClass, offset: usize) {
    if let crate::EditabilityClass::SingleConstRef { def_span, .. } = edit {
        shift_range(def_span, offset);
    }
}

pub(crate) fn shift_bindings(bindings: &mut [crate::ScriptEntityBinding], offset: usize) {
    for b in bindings {
        if !matches!(b.editability, crate::EditabilityClass::Unmapped) {
            b.span.start += offset;
            b.span.end += offset;
            b.value_span.start += offset;
            b.value_span.end += offset;
        }
        shift_editability(&mut b.editability, offset);
    }
}

fn shift_analysis_spans(analysis: &mut ScriptAnalysis, offset: usize, full_len: usize) {
    for cell in &mut analysis.cells {
        cell.header_span.start += offset;
        cell.header_span.end += offset;
        cell.body_span.start += offset;
        cell.body_span.end += offset;
    }
    for c in &mut analysis.constants {
        c.def_span.start += offset;
        c.def_span.end += offset;
        c.name_span.start += offset;
        c.name_span.end += offset;
        c.value_span.start += offset;
        c.value_span.end += offset;
        shift_editability(&mut c.value_editability, offset);
        for u in &mut c.usage_spans {
            u.start += offset;
            u.end += offset;
        }
    }
    for cmd in &mut analysis.commands {
        cmd.span.start += offset;
        cmd.span.end += offset;
        shift_editability(&mut cmd.editability, offset);
        for arg in &mut cmd.args {
            arg.span.start += offset;
            arg.span.end += offset;
            arg.value_span.start += offset;
            arg.value_span.end += offset;
            shift_editability(&mut arg.editability, offset);
        }
    }
    for diag in &mut analysis.diagnostics {
        diag.span.start += offset;
        diag.span.end += offset;
    }
    shift_bindings(&mut analysis.bindings, offset);
    let ctx = &mut analysis.cursor_context;
    ctx.cursor_byte = (ctx.cursor_byte + offset).min(full_len);
    if ctx.kind == crate::CursorContextKind::Document {
        ctx.span = ByteRange::new(0, full_len);
    } else {
        ctx.span.start += offset;
        ctx.span.end += offset;
    }
    if let Some(edit) = &mut ctx.editability {
        shift_editability(edit, offset);
    }
    for arg in &mut ctx.parsed_args {
        arg.span.start += offset;
        arg.span.end += offset;
        arg.value_span.start += offset;
        arg.value_span.end += offset;
        shift_editability(&mut arg.editability, offset);
    }
}

/// Fast line-start byte index with inline CRLF/LF and indentation detection.
pub(crate) struct LineIndex {
    line_starts: Vec<usize>,
    len: usize,
    ends_with_newline: bool,
    crlf_count: usize,
    lf_only_count: usize,
    tab_indent_lines: usize,
    space_indent_counts: [usize; 9],
}

impl LineIndex {
    pub(crate) fn new(source: &str) -> Self {
        let bytes = source.as_bytes();
        let mut line_starts = Vec::with_capacity((bytes.len() / 32).max(8));
        line_starts.push(0);

        let mut crlf_count = 0usize;
        let mut lf_only_count = 0usize;
        for (idx, &b) in bytes.iter().enumerate() {
            if b == b'\n' {
                if idx > 0 && bytes[idx - 1] == b'\r' {
                    crlf_count += 1;
                } else {
                    lf_only_count += 1;
                }
                line_starts.push(idx + 1);
            }
        }

        let mut tab_indent_lines = 0usize;
        let mut space_indent_counts = [0usize; 9];
        let mut prev_space_indent = 0usize;
        for (line_idx, &start) in line_starts.iter().enumerate() {
            let end = line_starts
                .get(line_idx + 1)
                .copied()
                .unwrap_or(bytes.len());
            if start >= end {
                continue;
            }
            let slice = &bytes[start..end];
            let first_non_ws = slice
                .iter()
                .position(|&c| c != b' ' && c != b'\t' && c != b'\r' && c != b'\n');
            let Some(pos) = first_non_ws else {
                continue;
            };
            if pos == 0 {
                prev_space_indent = 0;
                continue;
            }
            if slice[0] == b'\t' {
                tab_indent_lines += 1;
                prev_space_indent = 0;
            } else if slice[..pos].iter().all(|&c| c == b' ') {
                let delta = pos.abs_diff(prev_space_indent);
                if (1..=8).contains(&delta) {
                    space_indent_counts[delta] += 1;
                } else if (1..=8).contains(&pos) {
                    space_indent_counts[pos] += 1;
                }
                prev_space_indent = pos;
            }
        }

        Self {
            line_starts,
            len: bytes.len(),
            ends_with_newline: bytes.ends_with(b"\n"),
            crlf_count,
            lf_only_count,
            tab_indent_lines,
            space_indent_counts,
        }
    }

    pub(crate) fn line_count(&self) -> usize {
        if self.len == 0 {
            0
        } else if self.ends_with_newline {
            self.line_starts.len().saturating_sub(1)
        } else {
            self.line_starts.len()
        }
    }

    pub(crate) fn detected_line_ending(&self) -> LineEnding {
        if self.crlf_count > 0 && self.crlf_count >= self.lf_only_count {
            LineEnding::Crlf
        } else {
            LineEnding::Lf
        }
    }

    pub(crate) fn detected_indent(&self) -> (usize, bool) {
        let total_space_samples: usize = self.space_indent_counts.iter().sum();
        if self.tab_indent_lines > 0 && self.tab_indent_lines >= total_space_samples {
            return (4, true);
        }
        let best_width = [4usize, 2, 8, 3, 6]
            .into_iter()
            .filter(|&w| self.space_indent_counts[w] > 0)
            .max_by_key(|&w| (self.space_indent_counts[w], usize::from(w == 4)))
            .unwrap_or(4);
        (best_width, false)
    }

    pub(crate) fn line_col(&self, byte: usize) -> LineCol {
        let clamped = byte.min(self.len);
        let row = self
            .line_starts
            .partition_point(|&start| start <= clamped)
            .saturating_sub(1);
        LineCol {
            line: row + 1,
            column: clamped.saturating_sub(self.line_starts[row]) + 1,
        }
    }

    pub(crate) fn point_at(&self, byte: usize) -> Point {
        let clamped = byte.min(self.len);
        let row = self
            .line_starts
            .partition_point(|&start| start <= clamped)
            .saturating_sub(1);
        Point {
            row,
            column: clamped.saturating_sub(self.line_starts[row]),
        }
    }

    pub(crate) fn apply_single_line_edit(
        &mut self,
        row: usize,
        byte_delta: isize,
        ends_with_newline: bool,
    ) {
        self.len = (self.len as isize + byte_delta).max(0) as usize;
        self.ends_with_newline = ends_with_newline;
        if byte_delta == 0 {
            return;
        }
        if let Some(rest) = self.line_starts.get_mut(row + 1..) {
            for start in rest {
                *start = (*start as isize + byte_delta).max(0) as usize;
            }
        }
    }

    pub(crate) fn line_content_range(&self, one_based_line: usize, source: &str) -> ByteRange {
        if one_based_line == 0 || self.line_starts.is_empty() {
            return ByteRange::new(0, 0);
        }
        let idx = (one_based_line - 1).min(self.line_starts.len() - 1);
        let start = self.line_starts[idx];
        let mut end = self
            .line_starts
            .get(idx + 1)
            .copied()
            .unwrap_or(source.len());
        let bytes = source.as_bytes();
        while end > start && matches!(bytes[end - 1], b'\n' | b'\r') {
            end -= 1;
        }
        ByteRange::new(start, end)
    }
}

struct RawConst<'tree> {
    name: String,
    def_span: ByteRange,
    name_span: ByteRange,
    value_span: ByteRange,
    line: usize,
    rhs_node: Node<'tree>,
}

struct RawCell {
    title: String,
    header_span: ByteRange,
    start_line: usize,
}

pub(crate) struct CollectedCst<'tree> {
    pub surface: ScriptSurface,
    pub style: DetectedStyle,
    pub cells: Vec<CellSection>,
    pub constants: Vec<ConstDefinition>,
    pub diagnostics: Vec<ScriptDiagnostic>,
    pub symbols: SymbolTable,
    pub sites: Vec<CstSite<'tree>>,
}

struct WalkState<'tree, 'src> {
    quote_single: usize,
    quote_double: usize,
    trailing_comma_yes: usize,
    trailing_comma_no: usize,
    fm_alias: Option<String>,
    study_var: Option<String>,
    def_build_study_var: Option<String>,
    has_def_build: bool,
    has_top_level_study: bool,
    has_study_call: bool,
    stage_counter: usize,
    raw_cells: Vec<RawCell>,
    raw_constants: Vec<RawConst<'tree>>,
    const_def_counts: HashMap<&'src str, usize>,
    usages: HashMap<&'src str, Vec<ByteRange>>,
    diagnostics: Vec<ScriptDiagnostic>,
    symbols: SymbolTable,
    sites: Vec<CstSite<'tree>>,
    shadowed_scopes: Vec<HashSet<String>>,
}

impl<'tree, 'src> WalkState<'tree, 'src> {
    fn new() -> Self {
        Self {
            quote_single: 0,
            quote_double: 0,
            trailing_comma_yes: 0,
            trailing_comma_no: 0,
            fm_alias: None,
            study_var: None,
            def_build_study_var: None,
            has_def_build: false,
            has_top_level_study: false,
            has_study_call: false,
            stage_counter: 0,
            raw_cells: Vec::new(),
            raw_constants: Vec::new(),
            const_def_counts: HashMap::new(),
            usages: HashMap::new(),
            diagnostics: Vec::new(),
            symbols: SymbolTable::default(),
            sites: Vec::new(),
            shadowed_scopes: Vec::new(),
        }
    }

    fn is_shadowed(&self, name: &str) -> bool {
        self.shadowed_scopes.iter().any(|s| s.contains(name))
    }

    fn close_open_handle_epoch(&mut self, var_name: &str, end_byte: usize) {
        self.symbols.close_open_handle_epoch(var_name, end_byte);
    }
}

pub(crate) fn collect_cst<'tree>(tree: &'tree Tree, source: &str) -> CollectedCst<'tree> {
    let line_index = LineIndex::new(source);
    collect_cst_with_index(tree, source, &line_index)
}

pub(crate) fn collect_cst_with_index<'tree>(
    tree: &'tree Tree,
    source: &str,
    line_index: &LineIndex,
) -> CollectedCst<'tree> {
    let mut state = WalkState::new();
    walk_node(
        tree.root_node(),
        source,
        ScopeContext::default(),
        true,
        false,
        false,
        false,
        &mut state,
    );

    let (indent_width, uses_tabs) = line_index.detected_indent();
    let fm_alias = state.fm_alias.unwrap_or_else(|| "fm".to_string());

    // Prefer `StudyBuilder` only when `fm.study(...)` lives at module top level.
    // A `def build()` function that creates a local `study = fm.study(...)` and returns
    // `study.to_problem()` MUST resolve to `ScriptSurface::DefBuild` so insertions stay
    // inside `def build()` rather than leaking to module level.
    let surface = if state.has_top_level_study {
        ScriptSurface::StudyBuilder
    } else if state.has_def_build {
        ScriptSurface::DefBuild
    } else if state.has_study_call {
        ScriptSurface::StudyBuilder
    } else {
        ScriptSurface::FlatModule
    };

    let study_var = state.study_var.or_else(|| {
        if surface == ScriptSurface::DefBuild {
            state.def_build_study_var
        } else {
            None
        }
    });

    let style = DetectedStyle {
        line_ending: line_index.detected_line_ending(),
        quote_style: if state.quote_single > state.quote_double {
            QuoteStyle::Single
        } else {
            QuoteStyle::Double
        },
        indent_width,
        uses_tabs,
        trailing_comma: if state.trailing_comma_yes == 0 && state.trailing_comma_no == 0 {
            true
        } else {
            state.trailing_comma_yes >= state.trailing_comma_no
        },
        fm_alias: fm_alias.clone(),
        study_var: study_var.clone(),
        has_bom: source.starts_with('\u{feff}'),
    };

    state.symbols.fm_alias = fm_alias;
    state.symbols.study_var = study_var;

    let mut constants = Vec::with_capacity(state.raw_constants.len());
    for raw in state.raw_constants {
        if state.symbols.reassigned_symbols.contains(&raw.name)
            || state.symbols.branch_bound_symbols.contains(&raw.name)
            || state.symbols.loop_bound_symbols.contains(&raw.name)
        {
            continue;
        }
        let mut usage_spans = state.usages.remove(raw.name.as_str()).unwrap_or_default();
        usage_spans.sort_by_key(|r| (r.start, r.end));
        let usage_count = usage_spans.len();

        let value_editability = classify_expression(
            raw.rhs_node,
            source,
            &state.symbols,
            ScopeContext::default(),
            None,
        );
        let numeric_value_si = eval_numeric_or_unit_scaled(raw.rhs_node, source, &state.symbols);
        let value_text = node_text(raw.rhs_node, source).to_string();

        state.symbols.constants.insert(
            raw.name.clone(),
            ConstSymbolInfo {
                name: raw.name.clone(),
                def_span: raw.def_span,
                value_span: raw.value_span,
                usage_count,
                numeric_value_si,
                value_editability: value_editability.clone(),
            },
        );

        constants.push(ConstDefinition {
            name: raw.name,
            def_span: raw.def_span,
            name_span: raw.name_span,
            value_span: raw.value_span,
            line: raw.line,
            value_text,
            numeric_value_si,
            value_editability,
            usage_spans,
            usage_count,
        });
    }

    let mut cells = Vec::with_capacity(state.raw_cells.len());
    for (idx, raw) in state.raw_cells.iter().enumerate() {
        let body_end = state
            .raw_cells
            .get(idx + 1)
            .map(|next| next.header_span.start)
            .unwrap_or(source.len());
        let end_line = if body_end == 0 {
            raw.start_line
        } else {
            let mut trimmed_end = body_end;
            let bytes = source.as_bytes();
            while trimmed_end > raw.header_span.start
                && matches!(bytes[trimmed_end - 1], b'\n' | b'\r')
            {
                trimmed_end -= 1;
            }
            line_index
                .line_col(trimmed_end.saturating_sub(1).max(raw.header_span.start))
                .line
        };
        cells.push(CellSection {
            index: idx,
            title: raw.title.clone(),
            header_span: raw.header_span,
            body_span: ByteRange::new(raw.header_span.start, body_end),
            start_line: raw.start_line,
            end_line,
            command_count: 0,
        });
    }

    CollectedCst {
        surface,
        style,
        cells,
        constants,
        diagnostics: state.diagnostics,
        symbols: state.symbols,
        sites: state.sites,
    }
}

#[allow(clippy::too_many_arguments)]
fn walk_node<'tree, 'src>(
    node: Node<'tree>,
    source: &'src str,
    scope: ScopeContext,
    is_top_level: bool,
    in_def_build: bool,
    in_error: bool,
    is_docstring_pos: bool,
    state: &mut WalkState<'tree, 'src>,
) {
    if node.is_missing() {
        state.diagnostics.push(ScriptDiagnostic {
            severity: DiagnosticSeverity::Error,
            code: "missing_token".to_string(),
            message: format!("Missing expected `{}`", node.kind()),
            span: ByteRange::new(node.start_byte(), node.end_byte()),
            start: LineCol::from_point(node.start_position()),
            end: LineCol::from_point(node.end_position()),
        });
        return;
    }

    let mut now_in_error = in_error;
    if node.is_error() {
        if !in_error {
            let snippet = truncate_snippet(node_text(node, source), 48);
            let message = if snippet.is_empty() {
                "Syntax error".to_string()
            } else {
                format!("Syntax error near `{snippet}`")
            };
            state.diagnostics.push(ScriptDiagnostic {
                severity: DiagnosticSeverity::Error,
                code: "syntax_error".to_string(),
                message,
                span: ByteRange::new(node.start_byte(), node.end_byte()),
                start: LineCol::from_point(node.start_position()),
                end: LineCol::from_point(node.end_position()),
            });
        }
        now_in_error = true;
    }

    match node.kind() {
        "module" => {
            walk_block(node, source, scope, true, false, now_in_error, state);
            return;
        }
        "comment" => {
            let at_line_start = node.start_position().column == 0
                || (node.start_position().row == 0
                    && node.start_byte() == 3
                    && source.starts_with('\u{feff}'));
            if is_top_level && at_line_start {
                if let Some(title) = parse_cell_header(node_text(node, source)) {
                    let mut end = node.end_byte();
                    let bytes = source.as_bytes();
                    while end > node.start_byte() && matches!(bytes[end - 1], b'\n' | b'\r') {
                        end -= 1;
                    }
                    state.raw_cells.push(RawCell {
                        title,
                        header_span: ByteRange::new(node.start_byte(), end),
                        start_line: node.start_position().row + 1,
                    });
                }
            }
            return;
        }
        "import_statement" => {
            inspect_import_statement(node, source, state);
            return;
        }
        "import_from_statement" => {
            inspect_import_from_statement(node, source, state);
            return;
        }
        "expression_statement" => {
            if is_docstring_pos && is_bare_string_statement(node) {
                return;
            }
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                walk_node(
                    child,
                    source,
                    scope,
                    is_top_level,
                    in_def_build,
                    now_in_error,
                    false,
                    state,
                );
            }
            return;
        }
        "string" => {
            if !is_docstring_pos {
                count_string_quote_style(node_text(node, source), state);
            }
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                if child.kind() == "interpolation" || child.is_error() || child.is_missing() {
                    walk_node(child, source, scope, false, in_def_build, now_in_error, false, state);
                }
            }
            return;
        }
        "argument_list" | "tuple" | "list" | "dictionary" => {
            if node_text(node, source).as_bytes().contains(&b'\n') {
                count_multiline_trailing_comma(node, state);
            }
        }
        "function_definition" => {
            let func_name = node
                .child_by_field_name("name")
                .map(|n| node_text(n, source))
                .unwrap_or("");
            let is_top_build = is_top_level && func_name == "build" && !scope.in_helper;
            if is_top_build {
                state.has_def_build = true;
            }
            let mut local_shadows = HashSet::new();
            if let Some(params) = node.child_by_field_name("parameters") {
                collect_parameter_names(params, source, &mut local_shadows);
                walk_parameter_defaults(params, source, scope, in_def_build, now_in_error, state);
            }
            if let Some(body) = node.child_by_field_name("body") {
                collect_local_assigned_names(body, source, &mut local_shadows);
                state.shadowed_scopes.push(local_shadows);
                let body_scope = ScopeContext {
                    in_helper: !is_top_build,
                    ..scope
                };
                walk_block(body, source, body_scope, false, is_top_build, now_in_error, state);
                state.shadowed_scopes.pop();
            }
            return;
        }
        "lambda" => {
            let mut local_shadows = HashSet::new();
            if let Some(params) = node.child_by_field_name("parameters") {
                collect_parameter_names(params, source, &mut local_shadows);
            }
            state.shadowed_scopes.push(local_shadows);
            let lambda_scope = ScopeContext {
                in_helper: true,
                ..scope
            };
            if let Some(body) = node.child_by_field_name("body") {
                walk_node(body, source, lambda_scope, false, false, now_in_error, false, state);
            }
            state.shadowed_scopes.pop();
            return;
        }
        "for_statement" => {
            if let Some(left) = node.child_by_field_name("left") {
                if !scope.in_helper && !in_def_build {
                    let mut target_names = HashSet::new();
                    collect_target_identifiers(left, source, &mut target_names);
                    for name in target_names {
                        state.symbols.loop_bound_symbols.insert(name);
                    }
                }
            }
            if let Some(right) = node.child_by_field_name("right") {
                walk_node(right, source, scope, false, in_def_build, now_in_error, false, state);
            }
            let loop_scope = ScopeContext { in_loop: true, ..scope };
            for field in ["body", "alternative"] {
                if let Some(part) = node.child_by_field_name(field) {
                    walk_node(part, source, loop_scope, false, in_def_build, now_in_error, false, state);
                }
            }
            return;
        }
        "while_statement" => {
            if let Some(cond) = node.child_by_field_name("condition") {
                walk_node(cond, source, scope, false, in_def_build, now_in_error, false, state);
            }
            let loop_scope = ScopeContext { in_loop: true, ..scope };
            for field in ["body", "alternative"] {
                if let Some(part) = node.child_by_field_name(field) {
                    walk_node(part, source, loop_scope, false, in_def_build, now_in_error, false, state);
                }
            }
            return;
        }
        "list_comprehension"
        | "dictionary_comprehension"
        | "set_comprehension"
        | "generator_expression" => {
            let mut comp_shadows = HashSet::new();
            let mut scan = node.walk();
            for child in node.named_children(&mut scan) {
                if child.kind() == "for_in_clause" {
                    if let Some(left) = child.child_by_field_name("left") {
                        collect_target_identifiers(left, source, &mut comp_shadows);
                    }
                }
            }
            let loop_scope = ScopeContext { in_loop: true, ..scope };
            state.shadowed_scopes.push(comp_shadows);
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                walk_node(child, source, loop_scope, false, in_def_build, now_in_error, false, state);
            }
            state.shadowed_scopes.pop();
            return;
        }
        "if_statement" | "match_statement" => {
            let branch_scope = ScopeContext { in_branch: true, ..scope };
            let cond_id = node
                .child_by_field_name("condition")
                .or_else(|| node.child_by_field_name("subject"))
                .map(|c| c.id());
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                let child_scope = if Some(child.id()) == cond_id {
                    scope
                } else {
                    branch_scope
                };
                walk_node(child, source, child_scope, false, in_def_build, now_in_error, false, state);
            }
            return;
        }
        "assignment" => {
            handle_assignment(node, source, scope, is_top_level, in_def_build, now_in_error, state);
            return;
        }
        "augmented_assignment" => {
            if let Some(lhs) = node.child_by_field_name("left") {
                if !scope.in_helper && !in_def_build {
                    let mut targets = HashSet::new();
                    collect_target_identifiers(lhs, source, &mut targets);
                    for name in targets {
                        state.symbols.reassigned_symbols.insert(name);
                    }
                }
                walk_node(lhs, source, scope, false, in_def_build, now_in_error, false, state);
            }
            if let Some(rhs) = node.child_by_field_name("right") {
                walk_node(rhs, source, scope, false, in_def_build, now_in_error, false, state);
            }
            return;
        }
        "call" => {
            record_call_site(node, source, scope, is_top_level, in_def_build, state);
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                walk_node(child, source, scope, false, in_def_build, now_in_error, false, state);
            }
            return;
        }
        "attribute" => {
            if let Some(obj) = node.child_by_field_name("object") {
                walk_node(obj, source, scope, false, in_def_build, now_in_error, false, state);
            }
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                if child.is_error() || child.is_missing() {
                    walk_node(child, source, scope, false, in_def_build, now_in_error, false, state);
                }
            }
            return;
        }
        "keyword_argument" => {
            if let Some(val) = node.child_by_field_name("value") {
                walk_node(val, source, scope, false, in_def_build, now_in_error, false, state);
            }
            return;
        }
        "identifier" => {
            let name = node_text(node, source);
            if !name.is_empty() && !state.is_shadowed(name) {
                state
                    .usages
                    .entry(name)
                    .or_default()
                    .push(ByteRange::new(node.start_byte(), node.end_byte()));
            }
            return;
        }
        _ => {}
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_node(child, source, scope, false, in_def_build, now_in_error, false, state);
    }
}

fn walk_block<'tree, 'src>(
    block: Node<'tree>,
    source: &'src str,
    scope: ScopeContext,
    is_top_level: bool,
    in_def_build: bool,
    in_error: bool,
    state: &mut WalkState<'tree, 'src>,
) {
    let mut cursor = block.walk();
    let mut seen_code = false;
    for child in block.children(&mut cursor) {
        let is_doc = !seen_code && is_bare_string_statement(child);
        if child.is_named() && child.kind() != "comment" {
            seen_code = true;
        }
        walk_node(child, source, scope, is_top_level, in_def_build, in_error, is_doc, state);
    }
}

fn handle_assignment<'tree, 'src>(
    node: Node<'tree>,
    source: &'src str,
    scope: ScopeContext,
    is_top_level: bool,
    in_def_build: bool,
    in_error: bool,
    state: &mut WalkState<'tree, 'src>,
) {
    let left = node.child_by_field_name("left");
    let right = node.child_by_field_name("right");

    if let Some(lhs) = left {
        match lhs.kind() {
            "identifier" => {
                let var_str = node_text(lhs, source);
                let var_name = var_str.to_string();
                if scope.in_branch && !scope.in_helper {
                    state.symbols.branch_bound_symbols.insert(var_name.clone());
                } else if scope.in_loop && !scope.in_helper {
                    state.symbols.loop_bound_symbols.insert(var_name.clone());
                }

                if let Some(rhs) = right {
                    if (is_top_level || in_def_build) && !scope.in_helper {
                        // Python evaluates the RHS under the prior binding before rebinding `var_name`,
                        // so close the previous epoch at `node.end_byte()` and start any new epoch there.
                        state.close_open_handle_epoch(var_str, node.end_byte());
                    }
                    let active_study_var = if in_def_build {
                        state
                            .def_build_study_var
                            .as_deref()
                            .or(state.study_var.as_deref())
                    } else {
                        state.study_var.as_deref()
                    };
                    match classify_handle_assignment(
                        var_str,
                        rhs,
                        source,
                        state.fm_alias.as_deref().unwrap_or("fm"),
                        active_study_var,
                        state.stage_counter,
                    ) {
                        HandleBindingKind::Study => {
                            if is_top_level && !in_def_build && !scope.in_helper {
                                if state.study_var.is_none() {
                                    state.study_var = Some(var_name);
                                }
                                state.has_top_level_study = true;
                            } else if in_def_build && !scope.in_helper {
                                if state.def_build_study_var.is_none() {
                                    state.def_build_study_var = Some(var_name);
                                }
                            } else if state.study_var.is_none() && state.def_build_study_var.is_none() {
                                // Track study receiver alias even inside helper builders (e.g. `st = fm.study(...)`)
                                // so downstream `st.*` calls resolve to their DSL schema specs (still Option-A protected).
                                state.study_var = Some(var_name);
                            }
                            state.has_study_call = true;
                        }
                        HandleBindingKind::Entity(entity_id) => {
                            if (is_top_level || in_def_build) && !scope.in_helper {
                                state.symbols.push_handle_epoch(HandleEpoch {
                                    var_name: var_name.clone(),
                                    entity_id: entity_id.clone(),
                                    decl_span: ByteRange::new(node.start_byte(), node.end_byte()),
                                    start_byte: node.end_byte(),
                                    end_byte: usize::MAX,
                                });
                                state.symbols.handle_entities.insert(var_name, entity_id);
                            }
                        }
                        HandleBindingKind::Stage(stage_scope) => {
                            if (is_top_level || in_def_build) && !scope.in_helper {
                                state.symbols.stage_handles.insert(var_name, stage_scope);
                            }
                        }
                        HandleBindingKind::OtherDslObject => {}
                        HandleBindingKind::None => {
                            if is_top_level && !scope.in_loop && !scope.in_branch && !scope.in_helper
                            {
                                let count = state.const_def_counts.entry(var_str).or_insert(0);
                                *count += 1;
                                if *count == 1 {
                                    state.raw_constants.push(RawConst {
                                        name: var_name,
                                        def_span: ByteRange::new(node.start_byte(), node.end_byte()),
                                        name_span: ByteRange::new(lhs.start_byte(), lhs.end_byte()),
                                        value_span: ByteRange::new(rhs.start_byte(), rhs.end_byte()),
                                        line: node.start_position().row + 1,
                                        rhs_node: rhs,
                                    });
                                } else {
                                    state.symbols.reassigned_symbols.insert(var_name);
                                }
                            }
                        }
                    }
                }
            }
            "attribute" => {
                if let Some(attr_node) = lhs.child_by_field_name("attribute") {
                    let attr_name = node_text(attr_node, source).to_string();
                    let callee = compact_dotted_text(lhs, source);
                    let handle_var = lhs
                        .child_by_field_name("object")
                        .filter(|o| o.kind() == "identifier")
                        .map(|o| node_text(o, source).to_string());
                    let is_incomplete = node.has_error()
                        || right.map_or(true, |r| r.is_missing() || r.is_error());
                    let start_line = node.start_position().row + 1;
                    let func_end_line = if node_text(lhs, source).as_bytes().contains(&b'\n') {
                        lhs.end_position().row + 1
                    } else {
                        start_line
                    };
                    state.sites.push(CstSite {
                        kind: CstSiteKind::AttrAssignment,
                        node,
                        span: ByteRange::new(node.start_byte(), node.end_byte()),
                        start_line,
                        func_end_line,
                        callee,
                        leaf_name: attr_name.clone(),
                        handle_var,
                        attribute_name: Some(attr_name),
                        scope,
                        has_kwargs_splat: false,
                        is_incomplete,
                    });
                }
                if let Some(obj) = lhs.child_by_field_name("object") {
                    walk_node(obj, source, scope, false, in_def_build, in_error, false, state);
                }
            }
            "subscript" => {
                walk_node(lhs, source, scope, false, in_def_build, in_error, false, state);
            }
            "pattern_list" | "tuple_pattern" | "list_pattern" => {
                if !scope.in_helper && !in_def_build {
                    let mut targets = HashSet::new();
                    collect_target_identifiers(lhs, source, &mut targets);
                    for name in targets {
                        if scope.in_branch {
                            state.symbols.branch_bound_symbols.insert(name);
                        } else if scope.in_loop {
                            state.symbols.loop_bound_symbols.insert(name);
                        } else {
                            state.symbols.reassigned_symbols.insert(name);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    if let Some(rhs) = right {
        walk_node(rhs, source, scope, false, in_def_build, in_error, false, state);
    }
}

enum HandleBindingKind {
    Study,
    Entity(String),
    Stage(String),
    OtherDslObject,
    None,
}

fn classify_handle_assignment(
    var_name: &str,
    rhs: Node<'_>,
    source: &str,
    fm_alias: &str,
    study_var: Option<&str>,
    stage_ordinal: usize,
) -> HandleBindingKind {
    if rhs.kind() != "call" {
        return HandleBindingKind::None;
    }
    let Some(func) = rhs.child_by_field_name("function") else {
        return HandleBindingKind::None;
    };
    let callee = compact_dotted_text(func, source);
    let leaf = callee.rsplit('.').next().unwrap_or("");

    let is_fm_prefix = callee
        .strip_prefix(fm_alias)
        .is_some_and(|r| r.starts_with('.'))
        || callee.starts_with("fm.")
        || callee.starts_with("fullmag.");
    let is_study_prefix = study_var.is_some_and(|s| {
        callee
            .strip_prefix(s)
            .is_some_and(|r| r.starts_with('.'))
    }) || callee.starts_with("study.");

    if is_fm_prefix && leaf == "study" {
        return HandleBindingKind::Study;
    }
    let is_bare = !callee.contains('.');
    if (is_study_prefix
        && matches!(
            leaf,
            "geometry"
                | "geometry_object"
                | "antenna_object"
                | "solid"
                | "conductor"
                | "add_magnet"
                | "magnet"
        ))
        || leaf == "add_region"
        || ((is_fm_prefix || is_bare)
            && matches!(
                leaf,
                "geometry"
                    | "geometry_object"
                    | "antenna_object"
                    | "solid"
                    | "conductor"
                    | "Ferromagnet"
                    | "NonMagneticSolid"
                    | "add_magnet"
                    | "Box"
                    | "Cylinder"
                    | "Sphere"
                    | "Cone"
                    | "Torus"
                    | "Ellipse"
                    | "Ellipsoid"
                    | "PolygonPrism"
                    | "SinWaveguide"
                    | "ArchWaveguide"
                    | "Woodpile"
                    | "ImportedGeometry"
            ))
    {
        let entity_id = extract_string_kwarg(rhs, source, &["object_id", "name"])
            .unwrap_or_else(|| var_name.to_string());
        return HandleBindingKind::Entity(entity_id);
    }
    if is_study_prefix && callee.contains(".stages.add_") {
        let stage_id = extract_string_kwarg(rhs, source, &["stage_id", "id", "name"])
            .unwrap_or_else(|| stage_ordinal.to_string());
        return HandleBindingKind::Stage(format!("stage:{stage_id}"));
    }
    if ((is_fm_prefix || is_bare)
        && matches!(
            leaf,
            "Material"
                | "ElasticMaterial"
                | "MagnetoelasticMaterial"
                | "ChargeTransportMaterial"
                | "SpinTransportMaterial"
                | "Problem"
                | "Simulation"
                | "object_core_relaxation"
        ))
        || callee == "build"
    {
        return HandleBindingKind::OtherDslObject;
    }
    HandleBindingKind::None
}

fn extract_string_kwarg(call: Node<'_>, source: &str, keys: &[&str]) -> Option<String> {
    let args = call.child_by_field_name("arguments")?;
    for &wanted in keys {
        let mut cursor = args.walk();
        for child in args.named_children(&mut cursor) {
            if child.kind() == "keyword_argument" {
                let name = child
                    .child_by_field_name("name")
                    .map(|n| node_text(n, source));
                if name == Some(wanted) {
                    if let Some(val) = child.child_by_field_name("value") {
                        if let Some(s) = parse_python_string_node(val, source) {
                            return Some(s);
                        }
                    }
                }
            }
        }
    }
    None
}

fn record_call_site<'tree, 'src>(
    node: Node<'tree>,
    source: &'src str,
    scope: ScopeContext,
    is_top_level: bool,
    in_def_build: bool,
    state: &mut WalkState<'tree, 'src>,
) {
    let Some(func) = node.child_by_field_name("function") else {
        return;
    };
    let (callee, leaf_name, handle_var) = extract_callee_info(func, source);
    let fm_alias = state.fm_alias.as_deref().unwrap_or("fm");
    if callee
        .strip_prefix(fm_alias)
        .is_some_and(|r| r == ".study")
        || callee == "fm.study"
        || callee == "fullmag.study"
    {
        if is_top_level && !in_def_build && !scope.in_helper {
            state.has_top_level_study = true;
        }
        state.has_study_call = true;
    }
    if callee.contains(".stages.add_")
        || matches!(
            leaf_name.as_str(),
            "add_relax"
                | "add_run"
                | "add_minimize"
                | "add_hysteresis"
                | "add_hysteresis_sweep"
                | "add_eigenmodes"
                | "add_frequency_response"
                | "add_antenna_field_solve"
                | "add_antenna_spectrum_request"
                | "add_stage"
                | "add_load_state"
        )
    {
        state.stage_counter += 1;
    }

    let mut has_kwargs_splat = false;
    let mut is_incomplete = node.has_error();
    if let Some(arg_list) = node.child_by_field_name("arguments") {
        if is_incomplete || node_text(arg_list, source).contains("**") {
            let mut cursor = arg_list.walk();
            for child in arg_list.children(&mut cursor) {
                if child.kind() == "dictionary_splat" {
                    has_kwargs_splat = true;
                }
                if child.is_missing() || child.is_error() {
                    is_incomplete = true;
                }
            }
        }
    } else {
        is_incomplete = true;
    }

    let start_line = node.start_position().row + 1;
    let func_end_line = if node_text(func, source).as_bytes().contains(&b'\n') {
        func.end_position().row + 1
    } else {
        start_line
    };
    state.sites.push(CstSite {
        kind: CstSiteKind::Call,
        node,
        span: ByteRange::new(node.start_byte(), node.end_byte()),
        start_line,
        func_end_line,
        callee,
        leaf_name,
        handle_var,
        attribute_name: None,
        scope,
        has_kwargs_splat,
        is_incomplete,
    });
}

pub(crate) fn extract_callee_info(
    func: Node<'_>,
    source: &str,
) -> (String, String, Option<String>) {
    if is_clean_dotted_chain(func) {
        let callee = compact_dotted_text(func, source);
        let leaf = callee.rsplit('.').next().unwrap_or("").to_string();
        let handle_var = callee
            .contains('.')
            .then(|| callee.split('.').next().map(str::to_string))
            .flatten();
        return (callee, leaf, handle_var);
    }
    if func.kind() == "attribute" {
        if let Some(attr) = func.child_by_field_name("attribute") {
            let leaf = node_text(attr, source).to_string();
            return (format!(".{leaf}"), leaf, None);
        }
    }
    let raw = node_text(func, source).trim();
    let leaf = raw.rsplit('.').next().unwrap_or(raw).to_string();
    (truncate_snippet(raw, 64), leaf, None)
}

fn is_clean_dotted_chain(node: Node<'_>) -> bool {
    match node.kind() {
        "identifier" => true,
        "attribute" => node
            .child_by_field_name("object")
            .is_some_and(is_clean_dotted_chain),
        _ => false,
    }
}

fn inspect_import_statement(node: Node<'_>, source: &str, state: &mut WalkState<'_, '_>) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        match child.kind() {
            "aliased_import" => {
                let name = child
                    .child_by_field_name("name")
                    .map(|n| compact_dotted_text(n, source))
                    .unwrap_or_default();
                let alias = child
                    .child_by_field_name("alias")
                    .map(|n| node_text(n, source).to_string());
                if name == "fullmag" {
                    if let Some(a) = alias {
                        state.symbols.imported_fullmag_aliases.insert(a.clone());
                        state.fm_alias = Some(a);
                    }
                } else if name == "fullmag.units" || name == "fullmag.constants" {
                    if let Some(a) = alias {
                        state.symbols.imported_units_aliases.insert(a);
                    }
                }
            }
            "dotted_name" => {
                let name = compact_dotted_text(child, source);
                if name == "fullmag" {
                    state
                        .symbols
                        .imported_fullmag_aliases
                        .insert("fullmag".to_string());
                    if state.fm_alias.is_none() {
                        state.fm_alias = Some("fullmag".to_string());
                    }
                } else if name == "fullmag.units" || name == "fullmag.constants" {
                    state
                        .symbols
                        .imported_fullmag_aliases
                        .insert("fullmag".to_string());
                }
            }
            _ => {}
        }
    }
}

fn inspect_import_from_statement(node: Node<'_>, source: &str, state: &mut WalkState<'_, '_>) {
    let module_name = node
        .child_by_field_name("module_name")
        .map(|n| compact_dotted_text(n, source))
        .unwrap_or_default();
    if module_name != "fullmag"
        && module_name != "fullmag.units"
        && module_name != "fullmag.constants"
    {
        return;
    }

    let mod_id = node.child_by_field_name("module_name").map(|m| m.id());
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if Some(child.id()) == mod_id {
            continue;
        }
        match child.kind() {
            "aliased_import" => {
                let orig = child
                    .child_by_field_name("name")
                    .map(|n| compact_dotted_text(n, source))
                    .unwrap_or_default();
                let alias = child
                    .child_by_field_name("alias")
                    .map(|n| node_text(n, source).to_string())
                    .unwrap_or_else(|| orig.clone());
                if module_name == "fullmag" && (orig == "units" || orig == "constants") {
                    state.symbols.imported_units_aliases.insert(alias);
                } else if let Some(scale) = lookup_fullmag_unit(&orig) {
                    state.symbols.imported_units.insert(alias, scale);
                }
            }
            "dotted_name" | "identifier" => {
                let name = compact_dotted_text(child, source);
                if module_name == "fullmag" && (name == "units" || name == "constants") {
                    state.symbols.imported_units_aliases.insert(name);
                } else if let Some(scale) = lookup_fullmag_unit(&name) {
                    state.symbols.imported_units.insert(name, scale);
                }
            }
            _ => {}
        }
    }
}

fn finalize_cell_command_counts(cells: &mut [CellSection], commands: &[ParsedCommand]) {
    if cells.is_empty() || commands.is_empty() {
        return;
    }
    let mut cell_idx = 0usize;
    for cmd in commands {
        while cell_idx < cells.len() && cmd.span.start >= cells[cell_idx].body_span.end {
            cell_idx += 1;
        }
        if cell_idx < cells.len()
            && cmd.span.start >= cells[cell_idx].body_span.start
            && cmd.span.start < cells[cell_idx].body_span.end
        {
            cells[cell_idx].command_count += 1;
        }
    }
}

pub(crate) fn clamp_to_char_boundary(source: &str, byte: usize) -> usize {
    let mut idx = byte.min(source.len());
    while idx > 0 && !source.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn parse_cell_header(comment_text: &str) -> Option<String> {
    let trimmed = comment_text.trim_start_matches('\u{feff}');
    let after_hash = trimmed.strip_prefix('#')?;
    let after_ws = after_hash.trim_start_matches([' ', '\t']);
    let after_marker = after_ws.strip_prefix("%%")?;
    Some(
        after_marker
            .trim_end_matches(['\r', '\n'])
            .trim()
            .to_string(),
    )
}

fn is_bare_string_statement(node: Node<'_>) -> bool {
    if node.kind() != "expression_statement" {
        return false;
    }
    let mut cursor = node.walk();
    let mut named = node.named_children(&mut cursor);
    let Some(first) = named.next() else {
        return false;
    };
    let is_sole_string =
        named.next().is_none() && matches!(first.kind(), "string" | "concatenated_string");
    is_sole_string
}

fn count_string_quote_style(raw: &str, state: &mut WalkState<'_, '_>) {
    let body = raw.trim_start_matches(|c: char| c.is_ascii_alphabetic());
    if body.starts_with("\"\"\"") || body.starts_with("'''") {
        return;
    }
    if body.starts_with('\'') {
        state.quote_single += 1;
    } else if body.starts_with('"') {
        state.quote_double += 1;
    }
}

fn count_multiline_trailing_comma(node: Node<'_>, state: &mut WalkState<'_, '_>) {
    let mut cursor = node.walk();
    let mut last_meaningful_kind: Option<&'static str> = None;
    let mut has_any_item = false;

    for child in node.children(&mut cursor) {
        let kind = child.kind();
        if matches!(kind, "(" | "[" | "{" | "comment") {
            continue;
        }
        if matches!(kind, ")" | "]" | "}") {
            break;
        }
        if kind != "," {
            has_any_item = true;
        }
        last_meaningful_kind = Some(kind);
    }

    if has_any_item {
        if last_meaningful_kind == Some(",") {
            state.trailing_comma_yes += 1;
        } else {
            state.trailing_comma_no += 1;
        }
    }
}

fn collect_parameter_names(params: Node<'_>, source: &str, out: &mut HashSet<String>) {
    let mut cursor = params.walk();
    for child in params.named_children(&mut cursor) {
        match child.kind() {
            "identifier" => {
                out.insert(node_text(child, source).to_string());
            }
            "default_parameter" | "typed_parameter" | "typed_default_parameter" => {
                if let Some(name) = child.child_by_field_name("name") {
                    out.insert(node_text(name, source).to_string());
                } else {
                    let mut inner = child.walk();
                    let found = child
                        .named_children(&mut inner)
                        .find(|n| n.kind() == "identifier");
                    if let Some(first_ident) = found {
                        out.insert(node_text(first_ident, source).to_string());
                    }
                }
            }
            "list_splat_pattern" | "dictionary_splat_pattern" => {
                let mut inner = child.walk();
                let found = child
                    .named_children(&mut inner)
                    .find(|n| n.kind() == "identifier");
                if let Some(first_ident) = found {
                    out.insert(node_text(first_ident, source).to_string());
                }
            }
            _ => {}
        }
    }
}

fn walk_parameter_defaults<'tree, 'src>(
    params: Node<'tree>,
    source: &'src str,
    scope: ScopeContext,
    in_def_build: bool,
    in_error: bool,
    state: &mut WalkState<'tree, 'src>,
) {
    let mut cursor = params.walk();
    for child in params.named_children(&mut cursor) {
        if matches!(child.kind(), "default_parameter" | "typed_default_parameter") {
            if let Some(val) = child.child_by_field_name("value") {
                walk_node(val, source, scope, false, in_def_build, in_error, false, state);
            }
        }
    }
}

fn collect_local_assigned_names(node: Node<'_>, source: &str, out: &mut HashSet<String>) {
    match node.kind() {
        "function_definition" | "class_definition" => {
            if let Some(name) = node.child_by_field_name("name") {
                out.insert(node_text(name, source).to_string());
            }
            return;
        }
        "assignment" | "for_statement" => {
            if let Some(left) = node.child_by_field_name("left") {
                collect_target_identifiers(left, source, out);
            }
        }
        _ => {}
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_local_assigned_names(child, source, out);
    }
}

fn collect_target_identifiers(node: Node<'_>, source: &str, out: &mut HashSet<String>) {
    match node.kind() {
        "identifier" => {
            out.insert(node_text(node, source).to_string());
        }
        "pattern_list" | "tuple_pattern" | "list_pattern" | "parenthesized_expression" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                collect_target_identifiers(child, source, out);
            }
        }
        _ => {}
    }
}

fn truncate_snippet(text: &str, max_chars: usize) -> String {
    let single_line: String = text
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    let trimmed = single_line.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let prefix: String = trimmed.chars().take(max_chars).collect();
        format!("{prefix}...")
    }
}

/// Stateful incremental `tree-sitter-python` CST session for live editor keystrokes
/// and cursor navigation on large (~1,000+ line) Fullmag scripts.
///
/// Reuses unchanged CST subtrees via [`Tree::edit`] + incremental re-parsing so
/// single-edit keystroke cursor resolution runs well under 2 ms on 1,000-line files,
/// while cursor-only moves resolve in microseconds with zero re-parsing.
pub struct IncrementalCstSession {
    source: String,
    bom_offset: usize,
    tree: Option<Tree>,
    line_index: LineIndex,
    symbols: SymbolTable,
    cells: Vec<CellSection>,
    constants: Vec<ConstDefinition>,
    commands: Vec<ParsedCommand>,
}

impl IncrementalCstSession {
    /// Builds an incremental session from initial script `source`, performing the
    /// initial cold CST parse and symbol/cell/constant collection.
    pub fn new(source: impl Into<String>, schema: &DslSchema) -> Self {
        let source = source.into();
        let bom_offset = if source.starts_with('\u{feff}') { 3 } else { 0 };
        let parse_src = &source[bom_offset..];
        let line_index = LineIndex::new(parse_src);
        let tree = parse_python(parse_src);
        let (symbols, cells, constants, commands) = if let Some(ref t) = tree {
            let collected = collect_cst_with_index(t, parse_src, &line_index);
            let (mut commands, _) = build_commands_and_static_bindings(
                parse_src,
                &line_index,
                schema,
                &collected.symbols,
                &collected.sites,
                false,
            );
            if t.root_node().has_error() {
                collect_error_incomplete_commands(
                    t.root_node(),
                    parse_src,
                    schema,
                    &collected.symbols,
                    ScopeContext::default(),
                    &mut commands,
                );
                commands.sort_by_key(|c| (c.span.start, c.span.end));
            }
            (
                collected.symbols,
                collected.cells,
                collected.constants,
                commands,
            )
        } else {
            (SymbolTable::default(), Vec::new(), Vec::new(), Vec::new())
        };

        Self {
            source,
            bom_offset,
            tree,
            line_index,
            symbols,
            cells,
            constants,
            commands,
        }
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn line_count(&self) -> usize {
        self.line_index.line_count()
    }

    pub fn cached_cells(&self) -> &[CellSection] {
        &self.cells
    }

    pub fn has_syntax_errors(&self) -> bool {
        self.tree
            .as_ref()
            .is_some_and(|t| t.root_node().has_error())
    }

    /// Resolves the 5-context [`CursorContext`] at `cursor_byte` with zero re-parsing.
    pub fn resolve_cursor(
        &self,
        cursor_byte: Option<usize>,
        schema: &DslSchema,
    ) -> CursorContext {
        let parse_src = &self.source[self.bom_offset..];
        let adjusted_cursor = cursor_byte.map(|b| b.saturating_sub(self.bom_offset));
        let mut ctx = match self.tree.as_ref() {
            Some(tree) => resolve_cursor_context_from_parts(
                tree.root_node(),
                parse_src,
                adjusted_cursor,
                &self.line_index,
                schema,
                &self.cells,
                &self.constants,
                &self.symbols,
                &self.commands,
            ),
            None => document_cursor_context(
                parse_src,
                adjusted_cursor.unwrap_or(0),
                &self.line_index,
            ),
        };
        if self.bom_offset > 0 {
            shift_cursor_context(&mut ctx, self.bom_offset, self.source.len());
        }
        ctx
    }

    /// Applies one byte-exact edit `[byte_start..byte_end) -> replacement`, incrementally
    /// re-parses only the affected CST region via `tree-sitter`, and returns the live
    /// [`CursorContext`] at `cursor_byte`. Returns `None` if offsets are out of bounds
    /// or not on UTF-8 character boundaries.
    pub fn apply_incremental_edit(
        &mut self,
        byte_start: usize,
        byte_end: usize,
        replacement: &str,
        cursor_byte: Option<usize>,
        schema: &DslSchema,
    ) -> Option<CursorContext> {
        if byte_start < self.bom_offset
            || byte_end < byte_start
            || byte_end > self.source.len()
            || !self.source.is_char_boundary(byte_start)
            || !self.source.is_char_boundary(byte_end)
        {
            return None;
        }

        let p_start = byte_start - self.bom_offset;
        let p_old_end = byte_end - self.bom_offset;
        let p_new_end = p_start + replacement.len();
        let start_position = self.line_index.point_at(p_start);
        let old_end_position = self.line_index.point_at(p_old_end);
        let new_end_position = advance_point(start_position, replacement);
        let single_line_edit = !self.source[byte_start..byte_end]
            .bytes()
            .any(|b| b == b'\n' || b == b'\r')
            && !replacement.bytes().any(|b| b == b'\n' || b == b'\r');

        self.source.replace_range(byte_start..byte_end, replacement);

        let parse_src = &self.source[self.bom_offset..];
        if let Some(old_tree) = self.tree.as_mut() {
            old_tree.edit(&InputEdit {
                start_byte: p_start,
                old_end_byte: p_old_end,
                new_end_byte: p_new_end,
                start_position,
                old_end_position,
                new_end_position,
            });
            self.tree = parse_python_with_old(parse_src, Some(old_tree));
        } else {
            self.tree = parse_python(parse_src);
        }

        let byte_delta = p_new_end as isize - p_old_end as isize;
        let line_delta = new_end_position.row as isize - old_end_position.row as isize;
        if single_line_edit {
            self.line_index.apply_single_line_edit(
                start_position.row,
                byte_delta,
                parse_src.ends_with('\n'),
            );
        } else {
            self.line_index = LineIndex::new(parse_src);
        }

        shift_cached_metadata(
            &mut self.symbols,
            &mut self.cells,
            &mut self.constants,
            &mut self.commands,
            &self.line_index,
            p_start,
            p_old_end,
            byte_delta,
            line_delta,
        );

        Some(self.resolve_cursor(cursor_byte, schema))
    }

    /// Runs a full [`ScriptAnalysis`] pass reusing the already-incrementally-parsed CST
    /// without re-running a cold `tree-sitter` parse, and refreshes cached session metadata.
    pub fn reanalyze_full(
        &mut self,
        script_path: Option<&str>,
        cursor_byte: Option<usize>,
        schema: &DslSchema,
        runtime_trace: Option<&[RuntimeCallSite]>,
    ) -> ScriptAnalysis {
        let has_bom = self.bom_offset > 0;
        let parse_src = &self.source[self.bom_offset..];
        let adjusted_cursor = cursor_byte.map(|b| b.saturating_sub(self.bom_offset));
        let Some(tree) = self.tree.as_ref() else {
            return analyze_script_with_path(
                &self.source,
                script_path,
                cursor_byte,
                schema,
                runtime_trace,
            );
        };

        let mut collected = collect_cst_with_index(tree, parse_src, &self.line_index);
        collected.style.has_bom = has_bom;
        let (mut commands, static_bindings) = build_commands_and_static_bindings(
            parse_src,
            &self.line_index,
            schema,
            &collected.symbols,
            &collected.sites,
            runtime_trace.is_none(),
        );
        if tree.root_node().has_error() {
            collect_error_incomplete_commands(
                tree.root_node(),
                parse_src,
                schema,
                &collected.symbols,
                ScopeContext::default(),
                &mut commands,
            );
            commands.sort_by_key(|c| (c.span.start, c.span.end));
        }
        finalize_cell_command_counts(&mut collected.cells, &commands);

        let bindings = match runtime_trace {
            Some(trace) => join_provenance_with_sites(
                parse_src,
                script_path,
                schema,
                &collected.symbols,
                &collected.sites,
                trace,
            ),
            None => static_bindings,
        };
        let cursor_context = resolve_cursor_context(
            tree.root_node(),
            parse_src,
            adjusted_cursor,
            &self.line_index,
            schema,
            &collected,
            &commands,
        );
        let has_syntax_errors =
            !collected.diagnostics.is_empty() || tree.root_node().has_error();

        self.symbols = collected.symbols;
        self.cells = collected.cells.clone();
        self.constants = collected.constants.clone();
        self.commands = commands.clone();

        let mut analysis = ScriptAnalysis {
            surface: collected.surface,
            style: collected.style,
            cells: collected.cells,
            constants: collected.constants,
            commands,
            diagnostics: collected.diagnostics,
            bindings,
            cursor_context,
            has_syntax_errors,
            line_count: self.line_index.line_count(),
        };
        if self.bom_offset > 0 {
            shift_analysis_spans(&mut analysis, self.bom_offset, self.source.len());
        }
        analysis
    }
}

fn advance_point(start: Point, text: &str) -> Point {
    let mut row = start.row;
    let mut column = start.column;
    for &b in text.as_bytes() {
        if b == b'\n' {
            row += 1;
            column = 0;
        } else {
            column += 1;
        }
    }
    Point { row, column }
}

fn shift_cursor_context(ctx: &mut CursorContext, offset: usize, full_len: usize) {
    ctx.cursor_byte = (ctx.cursor_byte + offset).min(full_len);
    if ctx.kind == crate::CursorContextKind::Document {
        ctx.span = ByteRange::new(0, full_len);
    } else {
        ctx.span.start += offset;
        ctx.span.end += offset;
    }
    if let Some(edit) = &mut ctx.editability {
        shift_editability(edit, offset);
    }
    for arg in &mut ctx.parsed_args {
        arg.span.start += offset;
        arg.span.end += offset;
        arg.value_span.start += offset;
        arg.value_span.end += offset;
        shift_editability(&mut arg.editability, offset);
    }
}

fn shift_byte_pos(pos: usize, edit_start: usize, edit_end: usize, delta: isize) -> usize {
    if pos >= edit_end {
        (pos as isize + delta).max(0) as usize
    } else if pos > edit_start {
        (edit_end as isize + delta).max(edit_start as isize).max(0) as usize
    } else {
        pos
    }
}

fn span_touched_by_edit(span: ByteRange, edit_start: usize, edit_end: usize) -> bool {
    if edit_start == edit_end {
        span.start <= edit_start && edit_start <= span.end
    } else {
        span.end > edit_start && span.start < edit_end
    }
}

fn shift_editability_pos(
    edit: &mut crate::EditabilityClass,
    edit_start: usize,
    edit_end: usize,
    byte_delta: isize,
) {
    if let crate::EditabilityClass::SingleConstRef { def_span, .. } = edit {
        def_span.start = shift_byte_pos(def_span.start, edit_start, edit_end, byte_delta);
        def_span.end = shift_byte_pos(def_span.end, edit_start, edit_end, byte_delta);
    }
}

#[allow(clippy::too_many_arguments)]
fn shift_cached_metadata(
    symbols: &mut SymbolTable,
    cells: &mut Vec<CellSection>,
    constants: &mut Vec<ConstDefinition>,
    commands: &mut Vec<ParsedCommand>,
    line_index: &LineIndex,
    edit_start: usize,
    edit_end: usize,
    byte_delta: isize,
    line_delta: isize,
) {
    if byte_delta != 0 || line_delta != 0 {
        for cell in cells.iter_mut() {
            let orig_header_start = cell.header_span.start;
            let orig_body_end = cell.body_span.end;
            if orig_header_start >= edit_end {
                cell.header_span.start =
                    shift_byte_pos(cell.header_span.start, edit_start, edit_end, byte_delta);
                cell.header_span.end =
                    shift_byte_pos(cell.header_span.end, edit_start, edit_end, byte_delta);
                cell.start_line = (cell.start_line as isize + line_delta).max(1) as usize;
            } else {
                cell.header_span.end =
                    shift_byte_pos(cell.header_span.end, edit_start, edit_end, byte_delta);
            }
            cell.body_span.start =
                shift_byte_pos(cell.body_span.start, edit_start, edit_end, byte_delta);
            cell.body_span.end =
                shift_byte_pos(cell.body_span.end, edit_start, edit_end, byte_delta);
            if orig_body_end >= edit_end {
                cell.end_line = (cell.end_line as isize + line_delta).max(1) as usize;
            } else if orig_body_end > edit_start {
                cell.end_line = line_index.line_col(cell.body_span.end).line;
            }
        }
    }

    let mut evicted_handle_vars = std::collections::BTreeSet::new();
    symbols.handle_epochs.retain_mut(|epoch| {
        if span_touched_by_edit(epoch.decl_span, edit_start, edit_end) {
            evicted_handle_vars.insert(epoch.var_name.clone());
            return false;
        }
        if byte_delta != 0 {
            epoch.decl_span.start =
                shift_byte_pos(epoch.decl_span.start, edit_start, edit_end, byte_delta);
            epoch.decl_span.end =
                shift_byte_pos(epoch.decl_span.end, edit_start, edit_end, byte_delta);
            epoch.start_byte = shift_byte_pos(epoch.start_byte, edit_start, edit_end, byte_delta);
            if epoch.end_byte != usize::MAX {
                epoch.end_byte = shift_byte_pos(epoch.end_byte, edit_start, edit_end, byte_delta);
            }
        }
        true
    });
    if !evicted_handle_vars.is_empty() {
        symbols.handle_epochs_by_var.clear();
        for (idx, epoch) in symbols.handle_epochs.iter().enumerate() {
            symbols
                .handle_epochs_by_var
                .entry(epoch.var_name.clone())
                .or_default()
                .push(idx);
        }
        for var in &evicted_handle_vars {
            if let Some(indices) = symbols.handle_epochs_by_var.get(var) {
                if let Some(&last_idx) = indices.last() {
                    symbols
                        .handle_entities
                        .insert(var.clone(), symbols.handle_epochs[last_idx].entity_id.clone());
                }
            } else {
                symbols.handle_entities.remove(var);
            }
        }
    }

    symbols.constants.retain(|_, info| {
        if span_touched_by_edit(info.def_span, edit_start, edit_end) {
            return false;
        }
        if byte_delta != 0 {
            info.def_span.start =
                shift_byte_pos(info.def_span.start, edit_start, edit_end, byte_delta);
            info.def_span.end = shift_byte_pos(info.def_span.end, edit_start, edit_end, byte_delta);
            info.value_span.start =
                shift_byte_pos(info.value_span.start, edit_start, edit_end, byte_delta);
            info.value_span.end =
                shift_byte_pos(info.value_span.end, edit_start, edit_end, byte_delta);
            shift_editability_pos(&mut info.value_editability, edit_start, edit_end, byte_delta);
        }
        true
    });

    constants.retain_mut(|c| {
        if span_touched_by_edit(c.def_span, edit_start, edit_end) {
            return false;
        }
        let orig_def_start = c.def_span.start;
        if byte_delta != 0 {
            c.def_span.start = shift_byte_pos(c.def_span.start, edit_start, edit_end, byte_delta);
            c.def_span.end = shift_byte_pos(c.def_span.end, edit_start, edit_end, byte_delta);
            c.name_span.start = shift_byte_pos(c.name_span.start, edit_start, edit_end, byte_delta);
            c.name_span.end = shift_byte_pos(c.name_span.end, edit_start, edit_end, byte_delta);
            c.value_span.start =
                shift_byte_pos(c.value_span.start, edit_start, edit_end, byte_delta);
            c.value_span.end = shift_byte_pos(c.value_span.end, edit_start, edit_end, byte_delta);
            shift_editability_pos(&mut c.value_editability, edit_start, edit_end, byte_delta);
        }
        if line_delta != 0 && orig_def_start >= edit_end {
            c.line = (c.line as isize + line_delta).max(1) as usize;
        }
        c.usage_spans.retain_mut(|u| {
            if span_touched_by_edit(*u, edit_start, edit_end) {
                return false;
            }
            if byte_delta != 0 {
                u.start = shift_byte_pos(u.start, edit_start, edit_end, byte_delta);
                u.end = shift_byte_pos(u.end, edit_start, edit_end, byte_delta);
            }
            true
        });
        c.usage_count = c.usage_spans.len();
        if let Some(info) = symbols.constants.get_mut(&c.name) {
            info.usage_count = c.usage_count;
        }
        true
    });

    commands.retain_mut(|cmd| {
        if span_touched_by_edit(cmd.span, edit_start, edit_end) {
            return false;
        }
        let orig_cmd_start = cmd.span.start;
        if byte_delta != 0 {
            cmd.span.start = shift_byte_pos(cmd.span.start, edit_start, edit_end, byte_delta);
            cmd.span.end = shift_byte_pos(cmd.span.end, edit_start, edit_end, byte_delta);
            shift_editability_pos(&mut cmd.editability, edit_start, edit_end, byte_delta);
            for arg in &mut cmd.args {
                arg.span.start = shift_byte_pos(arg.span.start, edit_start, edit_end, byte_delta);
                arg.span.end = shift_byte_pos(arg.span.end, edit_start, edit_end, byte_delta);
                arg.value_span.start =
                    shift_byte_pos(arg.value_span.start, edit_start, edit_end, byte_delta);
                arg.value_span.end =
                    shift_byte_pos(arg.value_span.end, edit_start, edit_end, byte_delta);
                shift_editability_pos(&mut arg.editability, edit_start, edit_end, byte_delta);
            }
        }
        if line_delta != 0 && orig_cmd_start >= edit_end {
            cmd.start.line = (cmd.start.line as isize + line_delta).max(1) as usize;
            cmd.end.line = (cmd.end.line as isize + line_delta).max(1) as usize;
            cmd.func_end_line = (cmd.func_end_line as isize + line_delta).max(1) as usize;
        }
        true
    });
}
