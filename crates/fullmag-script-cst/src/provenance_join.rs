//! Dual-provenance joiner matching Python runtime `CallSiteRecord` events onto
//! concrete `tree-sitter-python` CST nodes, plus static fallback binding extraction.
//!
//! Handles CPython 3.10's `f_lineno == call.func.end_lineno` reporting on multiline
//! method chains (e.g. `(fm.Cylinder(...) - fm.Cylinder(...)).translate(...)`),
//! CPython 3.11+ `call.lineno`, and semicolon-separated statements on a single line
//! via `line_ordinal`.

use std::collections::HashMap;

use tree_sitter::Node;

use crate::option_a::{
    classify_expression, evaluate_static_value, extract_numeric_literal, node_text,
    parse_python_string_node, unwrap_parens, ScopeContext, SymbolTable,
};
use crate::schema::{CommandSpec, DslSchema};
use crate::{
    ByteRange, EditabilityClass, RuntimeCallSite, RuntimeStackClass, ScriptEntityBinding,
};

/// Whether a collected CST site is a function/method call or an attribute assignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CstSiteKind {
    Call,
    AttrAssignment,
}

/// One candidate CST call or attribute-assignment site extracted during analysis.
#[derive(Debug, Clone)]
pub(crate) struct CstSite<'tree> {
    pub kind: CstSiteKind,
    pub node: Node<'tree>,
    pub span: ByteRange,
    /// 1-based start line of the entire call or assignment (`call.lineno`).
    pub start_line: usize,
    /// 1-based end line of the callee function expression (`call.func.end_lineno`),
    /// or the LHS attribute end line for attribute assignments.
    pub func_end_line: usize,
    /// Dotted callee text (e.g. `"study.stages.add_run"`, `"layer.Ms"`, or `".translate"`).
    pub callee: String,
    /// Leaf method/function/attribute identifier (e.g. `"add_run"`, `"translate"`, `"Ms"`).
    pub leaf_name: String,
    /// Receiver handle variable name if simple identifier (e.g. `"layer"`, `"study"`).
    pub handle_var: Option<String>,
    /// Attribute name when `kind == CstSiteKind::AttrAssignment`.
    pub attribute_name: Option<String>,
    /// Enclosing static control-flow context.
    pub scope: ScopeContext,
    /// True if a `Call` site contains a `**kwargs` (`dictionary_splat`) argument.
    pub has_kwargs_splat: bool,
    /// True if the node contains syntax errors or missing tokens.
    pub is_incomplete: bool,
}

/// Joins runtime `RuntimeCallSite` provenance records onto concrete CST nodes in `source`.
///
/// Matches both `func_end_line == site.f_lineno` (CPython 3.10 multiline method chains)
/// and `start_line == site.f_lineno`, disambiguating multiple commands on the same line
/// (`;`) using `line_ordinal` (supporting both per-callee and per-line numbering).
/// Any ambiguous or out-of-range ordinal yields `EditabilityClass::Unmapped`.
pub fn join_provenance(
    source: &str,
    schema: &DslSchema,
    runtime_trace: &[RuntimeCallSite],
) -> Vec<ScriptEntityBinding> {
    join_provenance_for_file(source, None, schema, runtime_trace)
}

/// File-aware variant of [`join_provenance`] that ignores runtime call sites originating
/// from other imported modules when `script_path` is provided (`Some(...)`).
pub fn join_provenance_for_file(
    source: &str,
    script_path: Option<&str>,
    schema: &DslSchema,
    runtime_trace: &[RuntimeCallSite],
) -> Vec<ScriptEntityBinding> {
    let bom_offset = if source.starts_with('\u{feff}') { 3 } else { 0 };
    let parse_src = &source[bom_offset..];
    let Some(tree) = crate::analyze::parse_python(parse_src) else {
        return runtime_trace
            .iter()
            .enumerate()
            .map(|(trace_idx, trace)| ScriptEntityBinding {
                scope: trace.scope.clone(),
                entity_id: trace.entity_id.clone(),
                field_path: trace.field_path.clone(),
                span: ByteRange::new(0, 0),
                value_span: ByteRange::new(0, 0),
                editability: EditabilityClass::Unmapped,
                evaluated_value: trace.evaluated_value.clone(),
                runtime_trace_index: Some(trace_idx),
            })
            .collect();
    };
    let collected = crate::analyze::collect_cst(&tree, parse_src);
    let mut bindings = join_provenance_with_sites(
        parse_src,
        script_path,
        schema,
        &collected.symbols,
        &collected.sites,
        runtime_trace,
    );
    if bom_offset > 0 {
        crate::analyze::shift_bindings(&mut bindings, bom_offset);
    }
    bindings
}

/// Extracts static fallback [`ScriptEntityBinding`] entries directly from the CST
/// when no runtime provenance trace is available (e.g., before `Apply` or during typing).
pub fn extract_static_bindings(source: &str, schema: &DslSchema) -> Vec<ScriptEntityBinding> {
    let bom_offset = if source.starts_with('\u{feff}') { 3 } else { 0 };
    let parse_src = &source[bom_offset..];
    let Some(tree) = crate::analyze::parse_python(parse_src) else {
        return Vec::new();
    };
    let collected = crate::analyze::collect_cst(&tree, parse_src);
    let mut bindings =
        extract_static_bindings_from_sites(parse_src, schema, &collected.symbols, &collected.sites);
    if bom_offset > 0 {
        crate::analyze::shift_bindings(&mut bindings, bom_offset);
    }
    bindings
}

#[derive(Debug, Clone, Copy)]
struct IndexedCandidate {
    site_idx: usize,
    overall_ordinal: usize,
    per_leaf_ordinal: usize,
}

enum SiteMatch<'a, 'tree> {
    Matched(&'a CstSite<'tree>),
    NoSiteOnLine,
    Ambiguous,
}

pub(crate) fn join_provenance_with_sites(
    source: &str,
    script_path: Option<&str>,
    schema: &DslSchema,
    symbols: &SymbolTable,
    sites: &[CstSite<'_>],
    runtime_trace: &[RuntimeCallSite],
) -> Vec<ScriptEntityBinding> {
    // Index CST sites by both `func_end_line` (priority 1: Python 3.10) and `start_line` (priority 2).
    let by_func_end = build_line_index(sites, |s| s.func_end_line);
    let by_start = build_line_index(sites, |s| s.start_line);

    let mut bindings = Vec::with_capacity(runtime_trace.len());

    for (trace_idx, trace) in runtime_trace.iter().enumerate() {
        // Ignore call sites recorded in other imported modules when target script_path is known.
        if let Some(target_path) = script_path {
            if !file_matches_script(&trace.file, target_path) {
                bindings.push(unmapped_binding(trace, trace_idx));
                continue;
            }
        }

        let matched = match find_matching_site(sites, &by_func_end, trace) {
            SiteMatch::Matched(site) => Some(site),
            SiteMatch::Ambiguous => None,
            SiteMatch::NoSiteOnLine => match find_matching_site(sites, &by_start, trace) {
                SiteMatch::Matched(site) => Some(site),
                SiteMatch::Ambiguous | SiteMatch::NoSiteOnLine => None,
            },
        };

        let Some(site) = matched else {
            bindings.push(unmapped_binding(trace, trace_idx));
            continue;
        };

        let (value_span, editability) = resolve_site_value_and_editability(
            site,
            source,
            schema,
            symbols,
            &trace.field_path,
            Some(trace.stack_class),
        );

        bindings.push(ScriptEntityBinding {
            scope: trace.scope.clone(),
            entity_id: trace.entity_id.clone(),
            field_path: trace.field_path.clone(),
            span: site.span,
            value_span,
            editability,
            evaluated_value: trace.evaluated_value.clone(),
            runtime_trace_index: Some(trace_idx),
        });
    }

    bindings
}

fn unmapped_binding(trace: &RuntimeCallSite, trace_idx: usize) -> ScriptEntityBinding {
    ScriptEntityBinding {
        scope: trace.scope.clone(),
        entity_id: trace.entity_id.clone(),
        field_path: trace.field_path.clone(),
        span: ByteRange::new(0, 0),
        value_span: ByteRange::new(0, 0),
        editability: EditabilityClass::Unmapped,
        evaluated_value: trace.evaluated_value.clone(),
        runtime_trace_index: Some(trace_idx),
    }
}

fn normalize_path_for_compare(raw: &str) -> String {
    let replaced = raw.trim().replace('\\', "/");
    replaced
        .strip_prefix("./")
        .unwrap_or(&replaced)
        .to_string()
}

fn file_matches_script(trace_file: &str, target_path: &str) -> bool {
    let tf = normalize_path_for_compare(trace_file);
    let tp = normalize_path_for_compare(target_path);
    if tf.is_empty() || tp.is_empty() {
        return true;
    }
    if tf == tp {
        return true;
    }
    let tf_has_dir = tf.contains('/');
    let tp_has_dir = tp.contains('/');
    if !tf_has_dir || !tp_has_dir {
        let tf_base = tf.rsplit('/').next().unwrap_or(&tf);
        let tp_base = tp.rsplit('/').next().unwrap_or(&tp);
        return tf_base == tp_base;
    }
    // Both carry directory segments: allow relative suffix match (e.g. `examples/a.py` vs `/repo/examples/a.py`),
    // while rejecting differing directories with the same basename (`helpers/a.py` vs `studies/a.py`).
    tf.ends_with(&format!("/{tp}")) || tp.ends_with(&format!("/{tf}"))
}

fn build_line_index(
    sites: &[CstSite<'_>],
    line_of: impl Fn(&CstSite<'_>) -> usize,
) -> HashMap<usize, Vec<IndexedCandidate>> {
    let mut grouped: HashMap<usize, Vec<usize>> = HashMap::new();
    for (idx, site) in sites.iter().enumerate() {
        grouped.entry(line_of(site)).or_default().push(idx);
    }

    let mut indexed: HashMap<usize, Vec<IndexedCandidate>> = HashMap::with_capacity(grouped.len());
    for (line, mut indices) in grouped {
        indices.sort_by_key(|&i| (sites[i].span.start, sites[i].span.end));
        let mut leaf_counts: HashMap<&str, usize> = HashMap::new();
        let mut entries = Vec::with_capacity(indices.len());
        for (overall_ordinal, site_idx) in indices.into_iter().enumerate() {
            let leaf = sites[site_idx].leaf_name.as_str();
            let entry_count = leaf_counts.entry(leaf).or_insert(0);
            let per_leaf_ordinal = *entry_count;
            *entry_count += 1;
            entries.push(IndexedCandidate {
                site_idx,
                overall_ordinal,
                per_leaf_ordinal,
            });
        }
        indexed.insert(line, entries);
    }
    indexed
}

fn find_matching_site<'a, 'tree>(
    sites: &'a [CstSite<'tree>],
    line_map: &HashMap<usize, Vec<IndexedCandidate>>,
    trace: &RuntimeCallSite,
) -> SiteMatch<'a, 'tree> {
    let Some(candidates) = line_map.get(&trace.f_lineno) else {
        return SiteMatch::NoSiteOnLine;
    };
    if candidates.is_empty() {
        return SiteMatch::NoSiteOnLine;
    }

    let wanted_leaf = normalize_callee_leaf(&trace.callee_name, &trace.field_path);

    // Filter by exact callee or leaf name when available.
    let matching: Vec<IndexedCandidate> = if !wanted_leaf.is_empty() {
        candidates
            .iter()
            .copied()
            .filter(|c| site_matches_callee(&sites[c.site_idx], &trace.callee_name, wanted_leaf))
            .collect()
    } else {
        candidates.clone()
    };

    if matching.is_empty() {
        return SiteMatch::NoSiteOnLine;
    }

    // If a single candidate on this line matches the callee, still validate that `line_ordinal`
    // matches either its per-callee ordinal or its global line ordinal (never accept bogus ordinals).
    if matching.len() == 1 {
        let only = matching[0];
        if trace.line_ordinal == only.per_leaf_ordinal || trace.line_ordinal == only.overall_ordinal
        {
            return SiteMatch::Matched(&sites[only.site_idx]);
        }
        return SiteMatch::Ambiguous;
    }

    // Multiple identical-callee sites on the same line (e.g. `study.save(...); study.save(...)`).
    // Require an unambiguous match by `per_leaf_ordinal` or `overall_ordinal`; NEVER fall back to index 0!
    let per_leaf_hits: Vec<IndexedCandidate> = matching
        .iter()
        .copied()
        .filter(|c| c.per_leaf_ordinal == trace.line_ordinal)
        .collect();
    if per_leaf_hits.len() == 1 {
        return SiteMatch::Matched(&sites[per_leaf_hits[0].site_idx]);
    }
    if per_leaf_hits.len() > 1 {
        return SiteMatch::Ambiguous;
    }

    let overall_hits: Vec<IndexedCandidate> = matching
        .iter()
        .copied()
        .filter(|c| c.overall_ordinal == trace.line_ordinal)
        .collect();
    if overall_hits.len() == 1 {
        return SiteMatch::Matched(&sites[overall_hits[0].site_idx]);
    }

    SiteMatch::Ambiguous
}

fn normalize_callee_leaf<'a>(callee_name: &'a str, field_path: &'a str) -> &'a str {
    let trimmed = callee_name.trim();
    if trimmed.is_empty() || trimmed == "__setattr__" {
        return field_path.rsplit('.').next().unwrap_or("");
    }
    // Supports `"__setattr__:Aex"`, `"MagnetHandle.Aex"`, `"study.stages.add_run"`, `"translate"`.
    let after_colon = trimmed.rsplit(':').next().unwrap_or(trimmed);
    after_colon.rsplit('.').next().unwrap_or(after_colon)
}

fn site_matches_callee(site: &CstSite<'_>, raw_callee: &str, wanted_leaf: &str) -> bool {
    if !raw_callee.is_empty() && site.callee == raw_callee {
        return true;
    }
    if site.leaf_name == wanted_leaf {
        return true;
    }
    if let Some(attr) = site.attribute_name.as_deref() {
        if attr == wanted_leaf {
            return true;
        }
    }
    false
}

fn resolve_site_value_and_editability(
    site: &CstSite<'_>,
    source: &str,
    schema: &DslSchema,
    symbols: &SymbolTable,
    field_path: &str,
    runtime_stack: Option<RuntimeStackClass>,
) -> (ByteRange, EditabilityClass) {
    match site.kind {
        CstSiteKind::AttrAssignment => {
            let Some(rhs) = site.node.child_by_field_name("right") else {
                return (site.span, EditabilityClass::Unmapped);
            };
            let span = ByteRange::new(rhs.start_byte(), rhs.end_byte());
            let class = classify_expression(rhs, source, symbols, site.scope, runtime_stack);
            (span, class)
        }
        CstSiteKind::Call => resolve_call_field_value(
            site,
            source,
            schema,
            symbols,
            field_path,
            runtime_stack,
        ),
    }
}

fn resolve_call_field_value(
    site: &CstSite<'_>,
    source: &str,
    schema: &DslSchema,
    symbols: &SymbolTable,
    field_path: &str,
    runtime_stack: Option<RuntimeStackClass>,
) -> (ByteRange, EditabilityClass) {
    let Some(arg_list) = site.node.child_by_field_name("arguments") else {
        return (site.span, EditabilityClass::Unmapped);
    };

    let fm_alias = if symbols.fm_alias.is_empty() {
        "fm"
    } else {
        symbols.fm_alias.as_str()
    };
    let cmd_spec = schema.resolve_command(&site.callee, fm_alias, symbols.study_var.as_deref());

    let target_leaf = field_path.rsplit('.').next().unwrap_or(field_path);
    let mut candidate_names: Vec<String> = Vec::with_capacity(4);
    if !target_leaf.is_empty() {
        candidate_names.push(target_leaf.to_string());
    }
    if let Some(cmd) = cmd_spec {
        for param in &cmd.params {
            if param.scene_field.as_deref() == Some(field_path)
                && !candidate_names.iter().any(|n| n == &param.name)
            {
                candidate_names.push(param.name.clone());
            }
        }
    }
    // Expand known parameter aliases (e.g. `hmax` <-> `maximum_element_size`, `dt` <-> `fix_dt`, `tolA` <-> `tolT`).
    let base_names = candidate_names.clone();
    for name in &base_names {
        for alias in schema.param_aliases_for(cmd_spec, name) {
            if !candidate_names.iter().any(|n| n == &alias) {
                candidate_names.push(alias);
            }
        }
    }

    let mut positionals: Vec<Node<'_>> = Vec::new();
    let mut kwargs: Vec<(String, Node<'_>)> = Vec::new();
    let mut splat_node: Option<Node<'_>> = None;

    let mut cursor = arg_list.walk();
    for child in arg_list.named_children(&mut cursor) {
        match child.kind() {
            "comment" => continue,
            "keyword_argument" => {
                if let (Some(name_node), Some(val_node)) = (
                    child.child_by_field_name("name"),
                    child.child_by_field_name("value"),
                ) {
                    kwargs.push((node_text(name_node, source).to_string(), val_node));
                }
            }
            "dictionary_splat" => {
                if splat_node.is_none() {
                    splat_node = Some(child);
                }
            }
            _ => positionals.push(child),
        }
    }

    // 1. Explicit matching keyword argument.
    for (kw_name, val_node) in &kwargs {
        if candidate_names.iter().any(|c| c == kw_name) {
            let span = ByteRange::new(val_node.start_byte(), val_node.end_byte());
            let class = classify_expression(*val_node, source, symbols, site.scope, runtime_stack);
            return (span, class);
        }
    }

    // 2. Vector component addressing (`*.x`/`*.y`/`*.z` or `bx`/`by`/`bz`) into a 3-tuple or 3 positionals.
    if let Some(axis_idx) = axis_component_index(target_leaf) {
        if positionals.len() == 3 {
            let node = positionals[axis_idx];
            let span = ByteRange::new(node.start_byte(), node.end_byte());
            let class = classify_expression(node, source, symbols, site.scope, runtime_stack);
            return (span, class);
        }
        // Check a single tuple positional or `size=` / `value=` / `center=` kwarg.
        let tuple_candidate = kwargs
            .iter()
            .find(|(k, _)| matches!(k.as_str(), "size" | "center" | "value" | "padding" | "axis"))
            .map(|(_, v)| *v)
            .or_else(|| {
                if positionals.len() == 1 {
                    positionals.first().copied()
                } else {
                    None
                }
            });
        if let Some(container) = tuple_candidate {
            if let Some(elem) = nth_sequence_element(container, axis_idx) {
                let span = ByteRange::new(elem.start_byte(), elem.end_byte());
                let class = classify_expression(elem, source, symbols, site.scope, runtime_stack);
                return (span, class);
            }
        }
    }

    // 3. Schema-guided positional parameter index match.
    if let Some(cmd) = cmd_spec {
        if let Some(pos_idx) = positional_param_index(cmd, &candidate_names) {
            if let Some(&pos_node) = positionals.get(pos_idx) {
                let span = ByteRange::new(pos_node.start_byte(), pos_node.end_byte());
                let class =
                    classify_expression(pos_node, source, symbols, site.scope, runtime_stack);
                return (span, class);
            }
        }
    }

    // 4. If the call unpacks `**kwargs` and the target param wasn't explicitly written above,
    //    Option A protects it as `UnpackedKwargs`.
    if let Some(splat) = splat_node {
        // Still allow matching positional 0 when `field_path` explicitly names `"kind"` or `"name"`
        // and there is a leading positional arg (e.g. `size_field(core_relaxation["kind"], **params)`).
        if matches!(target_leaf, "kind" | "name") && !positionals.is_empty() {
            let node = positionals[0];
            let span = ByteRange::new(node.start_byte(), node.end_byte());
            let class = classify_expression(node, source, symbols, site.scope, runtime_stack);
            return (span, class);
        }
        let span = ByteRange::new(splat.start_byte(), splat.end_byte());
        return (span, EditabilityClass::UnpackedKwargs);
    }

    let is_vector_target = matches!(
        target_leaf,
        "size" | "b_ext" | "center" | "translation" | "vector" | "direction" | "origin" | "normal"
    );
    let is_absent_known_scalar_param = !is_vector_target
        && cmd_spec.is_some_and(|cmd| {
            cmd.params
                .iter()
                .any(|p| candidate_names.iter().any(|c| c == &p.name))
        });

    // 5. Single positional argument call (e.g. `.translate((0, 0, 100*NM))`, `study.engine("fem")`,
    //    or `fm.Box((300*NM, 100*NM, 20*NM), name="film")`).
    if positionals.len() == 1
        && !is_absent_known_scalar_param
        && (kwargs.is_empty() || is_vector_target || matches!(target_leaf, "value" | "shape"))
    {
        let node = positionals[0];
        let span = ByteRange::new(node.start_byte(), node.end_byte());
        let class = classify_expression(node, source, symbols, site.scope, runtime_stack);
        return (span, class);
    }

    // 6. 3-positional vector call (e.g. `study.b_ext(0.0, 0.0, B_EXT_T)` or
    //    `fm.Box(300*NM, 100*NM, 20*NM, name="film")`).
    if positionals.len() == 3
        && !is_absent_known_scalar_param
        && (kwargs.is_empty() || is_vector_target)
    {
        let combined_span = ByteRange::new(positionals[0].start_byte(), positionals[2].end_byte());
        let classes: Vec<EditabilityClass> = positionals
            .iter()
            .map(|&n| classify_expression(n, source, symbols, site.scope, runtime_stack))
            .collect();
        let combined_class = combine_vector_editability(&positionals, &classes, source);
        return (combined_span, combined_class);
    }

    // 7. Optional parameter not currently present in the call (insertion target = argument list).
    let arg_span = ByteRange::new(arg_list.start_byte(), arg_list.end_byte());
    let context_class = context_only_editability(site.scope, runtime_stack);
    (arg_span, context_class)
}

fn positional_param_index(cmd: &CommandSpec, candidate_names: &[String]) -> Option<usize> {
    let mut pos_idx = 0usize;
    for param in &cmd.params {
        if matches!(
            param.kind.as_str(),
            "positional_only" | "positional_or_keyword"
        ) {
            if candidate_names.iter().any(|c| c == &param.name) {
                return Some(pos_idx);
            }
            pos_idx += 1;
        }
    }
    None
}

fn axis_component_index(name: &str) -> Option<usize> {
    match name {
        "x" | "bx" | "lx" | "dx" | "nx" | "0" => Some(0),
        "y" | "by" | "ly" | "dy" | "ny" | "1" => Some(1),
        "z" | "bz" | "lz" | "dz" | "nz" | "2" => Some(2),
        _ => None,
    }
}

fn nth_sequence_element<'a>(node: Node<'a>, index: usize) -> Option<Node<'a>> {
    let expr = unwrap_parens(node);
    if !matches!(expr.kind(), "tuple" | "list") {
        return None;
    }
    let mut cursor = expr.walk();
    let elem = expr
        .named_children(&mut cursor)
        .filter(|c| c.kind() != "comment")
        .nth(index);
    elem
}

fn combine_vector_editability(
    nodes: &[Node<'_>],
    classes: &[EditabilityClass],
    source: &str,
) -> EditabilityClass {
    if classes.is_empty() {
        return EditabilityClass::Literal;
    }
    if classes.iter().all(|c| matches!(c, EditabilityClass::Literal)) {
        return EditabilityClass::Literal;
    }
    // Check if all non-zero elements share the exact same UnitScaledLiteral
    // (mirroring `option_a::extract_unit_scaled_literal`, which permits ONLY exact `0.0`
    // alongside a uniform unit factor so `b_ext(0.1, 0.0, 10 * mT)` stays `ComplexExpr`).
    let mut shared_unit: Option<(&str, f64)> = None;
    let mut all_unit_or_zero_literal = true;
    for (&node, class) in nodes.iter().zip(classes.iter()) {
        match class {
            EditabilityClass::Literal => {
                if extract_numeric_literal(node, source) != Some(0.0) {
                    all_unit_or_zero_literal = false;
                    break;
                }
            }
            EditabilityClass::UnitScaledLiteral {
                factor_symbol,
                scale_si,
            } => match shared_unit {
                None => shared_unit = Some((factor_symbol.as_str(), *scale_si)),
                Some((prev_sym, prev_scale)) => {
                    if prev_sym != factor_symbol.as_str() || (prev_scale - *scale_si).abs() > 0.0 {
                        all_unit_or_zero_literal = false;
                        break;
                    }
                }
            },
            _ => {
                all_unit_or_zero_literal = false;
                break;
            }
        }
    }
    if all_unit_or_zero_literal {
        if let Some((sym, scale)) = shared_unit {
            return EditabilityClass::UnitScaledLiteral {
                factor_symbol: sym.to_string(),
                scale_si: scale,
            };
        }
    }
    // Return the first protected classification.
    classes
        .iter()
        .find(|c| c.is_protected())
        .cloned()
        .unwrap_or(EditabilityClass::ComplexExpr)
}

fn context_only_editability(
    scope: ScopeContext,
    runtime_stack: Option<RuntimeStackClass>,
) -> EditabilityClass {
    if scope.in_loop || matches!(runtime_stack, Some(RuntimeStackClass::LoopOrComprehension)) {
        EditabilityClass::LoopGenerated
    } else if scope.in_helper || matches!(runtime_stack, Some(RuntimeStackClass::HelperIndirected))
    {
        EditabilityClass::HelperIndirected
    } else if scope.in_branch {
        EditabilityClass::BranchBound
    } else {
        EditabilityClass::Literal
    }
}

/// Static fallback binding extraction when `runtime_trace` is `None`.
#[allow(dead_code)]
pub(crate) fn extract_static_bindings_from_sites(
    source: &str,
    schema: &DslSchema,
    symbols: &SymbolTable,
    sites: &[CstSite<'_>],
) -> Vec<ScriptEntityBinding> {
    let mut bindings = Vec::new();
    let fm_alias = if symbols.fm_alias.is_empty() {
        "fm"
    } else {
        symbols.fm_alias.as_str()
    };
    let mut stage_ordinal = 0usize;

    for site in sites {
        if site.is_incomplete {
            continue;
        }
        let mut scope_str = site
            .handle_var
            .as_deref()
            .and_then(|v| symbols.stage_handles.get(v))
            .cloned()
            .unwrap_or_else(|| "base".to_string());

        // Assign each stage creation call its own stage scope (`stage:<stage_id|id|name>` or
        // `stage:<0-based ordinal>`) so multiple stages (e.g. two `add_run(until=...)` calls)
        // never collide into `scope="base"`.
        if site.kind == CstSiteKind::Call && is_stage_creation_call(site) {
            let explicit_id = extract_call_string_kwarg(site.node, source, &["stage_id", "id", "name"]);
            scope_str = match explicit_id {
                Some(id) => format!("stage:{id}"),
                None => format!("stage:{stage_ordinal}"),
            };
            stage_ordinal += 1;
        }

        let entity_id = site
            .handle_var
            .as_deref()
            .and_then(|v| symbols.resolve_handle_entity(v, site.span.start))
            .map(str::to_string)
            .or_else(|| local_rule_owner(site.node, source));

        match site.kind {
            CstSiteKind::AttrAssignment => {
                let Some(attr_name) = site.attribute_name.as_deref() else {
                    continue;
                };
                let is_known_handle = entity_id.is_some()
                    || site.handle_var.as_deref() == symbols.study_var.as_deref();
                let attr_spec = schema.resolve_attribute(None, attr_name);
                if !is_known_handle && attr_spec.is_none() && !is_known_dsl_attribute(attr_name) {
                    continue;
                }
                let Some(rhs) = site.node.child_by_field_name("right") else {
                    continue;
                };
                let field_path = attr_spec
                    .and_then(|a| a.scene_field.clone())
                    .unwrap_or_else(|| attr_name.to_string());
                let value_span = ByteRange::new(rhs.start_byte(), rhs.end_byte());
                let editability = classify_expression(rhs, source, symbols, site.scope, None);
                let evaluated_value = evaluate_static_value(rhs, source, symbols);
                bindings.push(ScriptEntityBinding {
                    scope: scope_str,
                    entity_id,
                    field_path,
                    span: site.span,
                    value_span,
                    editability,
                    evaluated_value,
                    runtime_trace_index: None,
                });
            }
            CstSiteKind::Call => {
                let cmd_spec =
                    schema.resolve_command(&site.callee, fm_alias, symbols.study_var.as_deref());
                let is_dsl = cmd_spec.is_some()
                    || is_probable_dsl_call(site, fm_alias, symbols.study_var.as_deref(), symbols);
                if !is_dsl {
                    continue;
                }
                let Some(arg_list) = site.node.child_by_field_name("arguments") else {
                    continue;
                };
                // Multiple named rules on the same body must remain independently editable.
                let rule_prefix = local_rule_prefix(site, source);
                let prefix = cmd_spec
                    .map(|c| {
                        if !c.domain.is_empty() {
                            c.domain.as_str()
                        } else {
                            c.name.as_str()
                        }
                    })
                    .unwrap_or(site.leaf_name.as_str());

                let mut pos_idx = 0usize;
                let mut cursor = arg_list.walk();
                for child in arg_list.named_children(&mut cursor) {
                    match child.kind() {
                        "comment" => continue,
                        "keyword_argument" => {
                            let (Some(name_node), Some(val_node)) = (
                                child.child_by_field_name("name"),
                                child.child_by_field_name("value"),
                            ) else {
                                continue;
                            };
                            let kw = node_text(name_node, source);
                            let field_path = if let Some(prefix) = &rule_prefix {
                                format!("{prefix}.{kw}")
                            } else {
                                cmd_spec
                                    .and_then(|c| {
                                        c.params
                                            .iter()
                                            .find(|p| p.name == kw)
                                            .and_then(|p| p.scene_field.clone())
                                    })
                                    .unwrap_or_else(|| format!("{prefix}.{kw}"))
                            };
                            let value_span =
                                ByteRange::new(val_node.start_byte(), val_node.end_byte());
                            let editability =
                                classify_expression(val_node, source, symbols, site.scope, None);
                            let evaluated_value = evaluate_static_value(val_node, source, symbols);
                            bindings.push(ScriptEntityBinding {
                                scope: scope_str.clone(),
                                entity_id: entity_id.clone(),
                                field_path,
                                span: site.span,
                                value_span,
                                editability,
                                evaluated_value,
                                runtime_trace_index: None,
                            });
                        }
                        "dictionary_splat" => {
                            let value_span = ByteRange::new(child.start_byte(), child.end_byte());
                            bindings.push(ScriptEntityBinding {
                                scope: scope_str.clone(),
                                entity_id: entity_id.clone(),
                                field_path: format!("{prefix}.**kwargs"),
                                span: site.span,
                                value_span,
                                editability: EditabilityClass::UnpackedKwargs,
                                evaluated_value: None,
                                runtime_trace_index: None,
                            });
                        }
                        _ => {
                            let param_name = cmd_spec
                                .and_then(|c| {
                                    c.params
                                        .iter()
                                        .filter(|p| {
                                            matches!(
                                                p.kind.as_str(),
                                                "positional_only" | "positional_or_keyword"
                                            )
                                        })
                                        .nth(pos_idx)
                                })
                                .map(|p| {
                                    p.scene_field
                                        .clone()
                                        .unwrap_or_else(|| format!("{prefix}.{}", p.name))
                                })
                                .unwrap_or_else(|| format!("{prefix}.arg{pos_idx}"));
                            pos_idx += 1;
                            let value_span = ByteRange::new(child.start_byte(), child.end_byte());
                            let editability =
                                classify_expression(child, source, symbols, site.scope, None);
                            let evaluated_value = evaluate_static_value(child, source, symbols);
                            bindings.push(ScriptEntityBinding {
                                scope: scope_str.clone(),
                                entity_id: entity_id.clone(),
                                field_path: param_name,
                                span: site.span,
                                value_span,
                                editability,
                                evaluated_value,
                                runtime_trace_index: None,
                            });
                        }
                    }
                }
            }
        }
    }

    bindings
}

pub(crate) fn is_known_dsl_attribute(attr: &str) -> bool {
    matches!(
        attr,
        "Ms" | "Aex"
            | "alpha"
            | "Ku1"
            | "Ku2"
            | "Kc1"
            | "Kc2"
            | "Kc3"
            | "anisU"
            | "anisC1"
            | "anisC2"
            | "Dind"
            | "Dbulk"
            | "dind"
            | "dbulk"
            | "dmi_interface_normal"
            | "m"
            | "m0"
            | "material"
            | "elasticity"
            | "magnetoelastic"
            | "texture"
            | "gamma"
            | "temperature"
            | "frozen_spins"
    )
}

pub(crate) fn is_probable_dsl_call(
    site: &CstSite<'_>,
    fm_alias: &str,
    study_var: Option<&str>,
    symbols: &SymbolTable,
) -> bool {
    if site
        .callee
        .strip_prefix(fm_alias)
        .is_some_and(|r| r.starts_with('.'))
        || site.callee.starts_with("fm.")
        || site.callee.starts_with("fullmag.")
    {
        return true;
    }
    if let Some(study) = study_var {
        if site
            .callee
            .strip_prefix(study)
            .is_some_and(|r| r.starts_with('.'))
        {
            return true;
        }
    }
    if let Some(hv) = site.handle_var.as_deref() {
        if symbols.handle_entities.contains_key(hv) || symbols.stage_handles.contains_key(hv) {
            return true;
        }
    }
    matches!(
        site.leaf_name.as_str(),
        "translate"
            | "rotate"
            | "scale"
            | "mesh"
            | "size_field"
            | "local_rule"
            | "add_relax"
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
            | "add_planar"
            | "add_textures"
            | "add_texture_monitor"
            | "absorbing_boundary"
            | "arbitrary_mask"
            | "clamped"
            | "traction_free"
            | "prescribed_displacement"
            | "prescribed_traction"
            | "roller_symmetry"
            | "lysmer_kuhlemeyer"
            | "periodic"
            | "ade_cfs_pml"
            | "tableautosave"
            | "autosave"
            | "visualization"
    )
}

pub(crate) fn is_stage_creation_call(site: &CstSite<'_>) -> bool {
    site.callee.contains(".stages.add_")
        || matches!(
            site.leaf_name.as_str(),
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
}

/// Use the same rule key for direct cursor edits and runtime provenance joins.
pub(crate) fn local_rule_prefix(site: &CstSite<'_>, source: &str) -> Option<String> {
    if site.leaf_name != "local_rule" {
        return None;
    }
    extract_call_string_kwarg(site.node, source, &["id"]).map(|id| format!("local_rule.{id}"))
}

/// Canonical exports use `study.objects.mesh.by_id("…").local_rule(…)`.
pub(crate) fn local_rule_owner(call: Node<'_>, source: &str) -> Option<String> {
    let method = call.child_by_field_name("function")?;
    if node_text(method.child_by_field_name("attribute")?, source) != "local_rule" {
        return None;
    }
    let receiver = method.child_by_field_name("object")?;
    let callee = receiver.child_by_field_name("function")?;
    if !crate::option_a::compact_dotted_text(callee, source).ends_with(".objects.mesh.by_id") {
        return None;
    }
    let args = receiver.child_by_field_name("arguments")?;
    let mut cursor = args.walk();
    let mut values = args.named_children(&mut cursor).filter(|child| child.kind() != "comment");
    let literal = values.next()?;
    if values.next().is_some() {
        return None;
    }
    parse_python_string_node(literal, source)
}

pub(crate) fn extract_call_string_kwarg(
    call: Node<'_>,
    source: &str,
    keys: &[&str],
) -> Option<String> {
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
