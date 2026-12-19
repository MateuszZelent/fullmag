//! Command extraction, error-tolerant incomplete-call recovery, and 5-context
//! cursor resolution (`Command`, `Incomplete`, `Constant`, `Cell`, `Document`).

use tree_sitter::Node;

use crate::analyze::{clamp_to_char_boundary, extract_callee_info, CollectedCst, LineIndex};
use crate::option_a::{
    classify_and_eval_expression, compact_dotted_text, node_text,
    ScopeContext, SymbolTable,
};
use crate::provenance_join::{
    extract_call_string_kwarg, is_known_dsl_attribute, is_probable_dsl_call,
    is_stage_creation_call, local_rule_owner, local_rule_prefix, CstSite, CstSiteKind,
};
use crate::schema::DslSchema;
use crate::{
    ByteRange, CellSection, ConstDefinition, CursorContext, CursorContextKind, EditabilityClass,
    LineCol, ParsedCallArg, ParsedCommand, ScriptEntityBinding,
};

fn make_call_arg(
    name: Option<String>,
    positional_index: Option<usize>,
    span: ByteRange,
    val_node: Node<'_>,
    source: &str,
    symbols: &SymbolTable,
    scope: ScopeContext,
) -> ParsedCallArg {
    let (editability, evaluated_value) =
        classify_and_eval_expression(val_node, source, symbols, scope);
    ParsedCallArg {
        name,
        positional_index,
        span,
        value_span: ByteRange::new(val_node.start_byte(), val_node.end_byte()),
        value_text: node_text(val_node, source).to_string(),
        is_kwargs_splat: false,
        editability,
        evaluated_value,
    }
}

fn make_splat_arg(splat_node: Node<'_>, source: &str) -> ParsedCallArg {
    let span = ByteRange::new(splat_node.start_byte(), splat_node.end_byte());
    ParsedCallArg {
        name: None,
        positional_index: None,
        span,
        value_span: span,
        value_text: node_text(splat_node, source).to_string(),
        is_kwargs_splat: true,
        editability: EditabilityClass::UnpackedKwargs,
        evaluated_value: None,
    }
}

pub(crate) fn build_commands_and_static_bindings(
    source: &str,
    line_index: &LineIndex,
    schema: &DslSchema,
    symbols: &SymbolTable,
    sites: &[CstSite<'_>],
    collect_static_bindings: bool,
) -> (Vec<ParsedCommand>, Vec<ScriptEntityBinding>) {
    let fm_alias = active_fm_alias(symbols);
    let mut commands = Vec::with_capacity(sites.len());
    let mut bindings = if collect_static_bindings {
        Vec::with_capacity(sites.len() * 2)
    } else {
        Vec::new()
    };
    let mut stage_ordinal = 0usize;

    for site in sites {
        let mut scope_str_opt: Option<String> = None;
        if collect_static_bindings && !site.is_incomplete {
            let mut scope_str = site
                .handle_var
                .as_deref()
                .and_then(|v| symbols.stage_handles.get(v))
                .cloned()
                .unwrap_or_else(|| "base".to_string());
            if site.kind == CstSiteKind::Call && is_stage_creation_call(site) {
                let explicit_id =
                    extract_call_string_kwarg(site.node, source, &["stage_id", "id", "name"]);
                scope_str = match explicit_id {
                    Some(id) => format!("stage:{id}"),
                    None => format!("stage:{stage_ordinal}"),
                };
                stage_ordinal += 1;
            }
            scope_str_opt = Some(scope_str);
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
                let is_study_handle = site.handle_var.as_deref() == symbols.study_var.as_deref();
                let attr_spec = schema.resolve_attribute(None, attr_name);
                let include_cmd = entity_id.is_some()
                    || attr_spec.is_some()
                    || is_known_dsl_attribute(attr_name);
                let include_binding = collect_static_bindings
                    && !site.is_incomplete
                    && (include_cmd || is_study_handle);
                if !include_cmd && !include_binding {
                    continue;
                }
                let rhs = site.node.child_by_field_name("right");
                let (editability, evaluated_value) = match rhs {
                    Some(r) if !r.is_missing() && !r.is_error() => {
                        classify_and_eval_expression(r, source, symbols, site.scope)
                    }
                    _ => (EditabilityClass::Unmapped, None),
                };

                if include_binding {
                    if let (Some(rhs_node), Some(scope_str)) = (rhs, scope_str_opt) {
                        let field_path = attr_spec
                            .and_then(|a| a.scene_field.clone())
                            .unwrap_or_else(|| attr_name.to_string());
                        let value_span = ByteRange::new(rhs_node.start_byte(), rhs_node.end_byte());
                        bindings.push(ScriptEntityBinding {
                            scope: scope_str,
                            entity_id: entity_id.clone(),
                            field_path,
                            span: site.span,
                            value_span,
                            editability: editability.clone(),
                            evaluated_value: evaluated_value.clone(),
                            runtime_trace_index: None,
                        });
                    }
                }

                if include_cmd {
                    let domain = attr_spec
                        .map(|a| a.domain.clone())
                        .filter(|d| !d.is_empty())
                        .or_else(|| Some(infer_attribute_domain(attr_name).to_string()));
                    let start = line_index.line_col(site.span.start);
                    let end = line_index.line_col(site.span.end);
                    let rhs_arg = rhs
                        .filter(|r| !r.is_missing() && !r.is_error())
                        .map(|r| {
                            let value_span = ByteRange::new(r.start_byte(), r.end_byte());
                            ParsedCallArg {
                                name: Some(attr_name.to_string()),
                                positional_index: None,
                                span: value_span,
                                value_span,
                                value_text: node_text(r, source).to_string(),
                                is_kwargs_splat: false,
                                editability: editability.clone(),
                                evaluated_value: evaluated_value.clone(),
                            }
                        });
                    commands.push(ParsedCommand {
                        callee: site.callee.clone(),
                        command_id: attr_spec.map(|a| a.id.clone()),
                        domain,
                        entity_id,
                        handle_var: site.handle_var.clone(),
                        attribute_name: Some(attr_name.to_string()),
                        span: site.span,
                        start,
                        end,
                        func_end_line: site.func_end_line,
                        is_incomplete: site.is_incomplete,
                        has_kwargs_splat: false,
                        args: rhs_arg.into_iter().collect(),
                        editability,
                    });
                }
            }
            CstSiteKind::Call => {
                let cmd_spec =
                    schema.resolve_command(&site.callee, fm_alias, symbols.study_var.as_deref());
                let is_dsl = cmd_spec.is_some()
                    || is_probable_dsl_call(site, fm_alias, symbols.study_var.as_deref(), symbols);
                if !is_dsl {
                    continue;
                }
                let args = parse_call_args_from_call(site.node, source, symbols, site.scope);
                let editability =
                    summarize_call_editability(&args, site.scope, site.has_kwargs_splat);

                if let Some(scope_str) = scope_str_opt {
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

                    for arg in &args {
                        if arg.is_kwargs_splat {
                            bindings.push(ScriptEntityBinding {
                                scope: scope_str.clone(),
                                entity_id: entity_id.clone(),
                                field_path: format!("{prefix}.**kwargs"),
                                span: site.span,
                                value_span: arg.value_span,
                                editability: EditabilityClass::UnpackedKwargs,
                                evaluated_value: None,
                                runtime_trace_index: None,
                            });
                        } else if let Some(kw) = arg.name.as_deref() {
                            let field_path = if let Some(rule) = &rule_prefix {
                                format!("{rule}.{kw}")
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
                            bindings.push(ScriptEntityBinding {
                                scope: scope_str.clone(),
                                entity_id: entity_id.clone(),
                                field_path,
                                span: site.span,
                                value_span: arg.value_span,
                                editability: arg.editability.clone(),
                                evaluated_value: arg.evaluated_value.clone(),
                                runtime_trace_index: None,
                            });
                        } else if let Some(pos_idx) = arg.positional_index {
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
                            bindings.push(ScriptEntityBinding {
                                scope: scope_str.clone(),
                                entity_id: entity_id.clone(),
                                field_path: param_name,
                                span: site.span,
                                value_span: arg.value_span,
                                editability: arg.editability.clone(),
                                evaluated_value: arg.evaluated_value.clone(),
                                runtime_trace_index: None,
                            });
                        }
                    }
                }

                let domain = cmd_spec
                    .map(|c| c.domain.clone())
                    .filter(|d| !d.is_empty())
                    .or_else(|| Some(infer_call_domain(&site.callee, &site.leaf_name).to_string()));
                let start = line_index.line_col(site.span.start);
                let end = line_index.line_col(site.span.end);
                commands.push(ParsedCommand {
                    callee: site.callee.clone(),
                    command_id: cmd_spec.map(|c| c.id.clone()),
                    domain,
                    entity_id,
                    handle_var: site.handle_var.clone(),
                    attribute_name: None,
                    span: site.span,
                    start,
                    end,
                    func_end_line: site.func_end_line,
                    is_incomplete: site.is_incomplete,
                    has_kwargs_splat: site.has_kwargs_splat,
                    args,
                    editability,
                });
            }
        }
    }

    (commands, bindings)
}

pub(crate) fn parse_call_args_from_call(
    call_node: Node<'_>,
    source: &str,
    symbols: &SymbolTable,
    scope: ScopeContext,
) -> Vec<ParsedCallArg> {
    let Some(arg_list) = call_node.child_by_field_name("arguments") else {
        return Vec::new();
    };
    let mut args = Vec::new();
    let mut pos_idx = 0usize;
    let mut cursor = arg_list.walk();
    for child in arg_list.named_children(&mut cursor) {
        match child.kind() {
            "comment" => continue,
            "keyword_argument" => {
                let name = child
                    .child_by_field_name("name")
                    .map(|n| node_text(n, source).to_string());
                if let Some(val) = child.child_by_field_name("value") {
                    let span = ByteRange::new(child.start_byte(), child.end_byte());
                    args.push(make_call_arg(name, None, span, val, source, symbols, scope));
                }
            }
            "dictionary_splat" => args.push(make_splat_arg(child, source)),
            "ERROR" => recover_args_from_error_children(
                child,
                source,
                symbols,
                scope,
                &mut pos_idx,
                &mut args,
            ),
            _ if child.is_missing() => continue,
            _ => {
                let idx = pos_idx;
                pos_idx += 1;
                let span = ByteRange::new(child.start_byte(), child.end_byte());
                args.push(make_call_arg(
                    None,
                    Some(idx),
                    span,
                    child,
                    source,
                    symbols,
                    scope,
                ));
            }
        }
    }
    args
}

fn recover_args_from_error_children(
    err_node: Node<'_>,
    source: &str,
    symbols: &SymbolTable,
    scope: ScopeContext,
    pos_idx: &mut usize,
    out: &mut Vec<ParsedCallArg>,
) {
    let mut children: Vec<Node<'_>> = Vec::new();
    let mut cursor = err_node.walk();
    for child in err_node.children(&mut cursor) {
        children.push(child);
    }
    parse_error_arg_slice(&children, source, symbols, scope, pos_idx, out);
}

fn parse_error_arg_slice(
    children: &[Node<'_>],
    source: &str,
    symbols: &SymbolTable,
    scope: ScopeContext,
    pos_idx: &mut usize,
    out: &mut Vec<ParsedCallArg>,
) -> bool {
    let mut has_kwargs_splat = false;
    let mut i = 0usize;
    while i < children.len() {
        let child = children[i];
        match child.kind() {
            ")" => break,
            "," | "(" | "comment" | "=" => {
                i += 1;
            }
            "keyword_argument" => {
                let name = child
                    .child_by_field_name("name")
                    .map(|n| node_text(n, source).to_string());
                if let Some(val) = child.child_by_field_name("value") {
                    let span = ByteRange::new(child.start_byte(), child.end_byte());
                    out.push(make_call_arg(name, None, span, val, source, symbols, scope));
                }
                i += 1;
            }
            "assignment" => {
                if let (Some(lhs), Some(rhs)) = (
                    child.child_by_field_name("left"),
                    child.child_by_field_name("right"),
                ) {
                    if lhs.kind() == "identifier" {
                        let span = ByteRange::new(child.start_byte(), child.end_byte());
                        out.push(make_call_arg(
                            Some(node_text(lhs, source).to_string()),
                            None,
                            span,
                            rhs,
                            source,
                            symbols,
                            scope,
                        ));
                    }
                }
                i += 1;
            }
            "identifier"
                if children
                    .get(i + 1)
                    .is_some_and(|next| next.kind() == "=") =>
            {
                let kw_name = node_text(child, source).to_string();
                if let Some(&val) = children.get(i + 2) {
                    if val.is_named()
                        && !val.is_missing()
                        && val.kind() != ","
                        && val.kind() != ")"
                    {
                        let span = ByteRange::new(child.start_byte(), val.end_byte());
                        out.push(make_call_arg(
                            Some(kw_name),
                            None,
                            span,
                            val,
                            source,
                            symbols,
                            scope,
                        ));
                        i += 3;
                        continue;
                    }
                }
                let eq_end = children[i + 1].end_byte();
                out.push(ParsedCallArg {
                    name: Some(kw_name),
                    positional_index: None,
                    span: ByteRange::new(child.start_byte(), eq_end),
                    value_span: ByteRange::new(eq_end, eq_end),
                    value_text: String::new(),
                    is_kwargs_splat: false,
                    editability: EditabilityClass::Unmapped,
                    evaluated_value: None,
                });
                i += 2;
            }
            "dictionary_splat" => {
                has_kwargs_splat = true;
                out.push(make_splat_arg(child, source));
                i += 1;
            }
            "ERROR" => {
                recover_args_from_error_children(child, source, symbols, scope, pos_idx, out);
                i += 1;
            }
            _ if child.is_named() && !child.is_missing() => {
                let idx = *pos_idx;
                *pos_idx += 1;
                let span = ByteRange::new(child.start_byte(), child.end_byte());
                out.push(make_call_arg(
                    None,
                    Some(idx),
                    span,
                    child,
                    source,
                    symbols,
                    scope,
                ));
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
    has_kwargs_splat
}

pub(crate) fn collect_error_incomplete_commands(
    node: Node<'_>,
    source: &str,
    schema: &DslSchema,
    symbols: &SymbolTable,
    scope: ScopeContext,
    commands: &mut Vec<ParsedCommand>,
) {
    if node.is_error() {
        if let Some(recovered) = recover_incomplete_call_from_error(
            node,
            node.end_byte(),
            source,
            schema,
            symbols,
            scope,
        ) {
            let already_present = commands
                .iter()
                .any(|c| c.span == recovered.span && c.callee == recovered.callee);
            if !already_present {
                commands.push(recovered);
            }
        }
        return;
    }

    let next_scope = match node.kind() {
        "for_statement" | "while_statement" => ScopeContext {
            in_loop: true,
            ..scope
        },
        "if_statement" | "match_statement" => ScopeContext {
            in_branch: true,
            ..scope
        },
        "function_definition" => {
            let is_build = node
                .child_by_field_name("name")
                .is_some_and(|n| node_text(n, source) == "build");
            ScopeContext {
                in_helper: !is_build,
                ..scope
            }
        }
        _ => scope,
    };

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.has_error() || child.is_error() {
            collect_error_incomplete_commands(child, source, schema, symbols, next_scope, commands);
        }
    }
}

/// Recovers a half-typed call inside an `ERROR` node, e.g. `study.stages.add_run(duration=2e-9, `
/// or `study.stages.` where `tree-sitter` could not build a complete `call` node.
fn recover_incomplete_call_from_error(
    err_node: Node<'_>,
    cursor_byte: usize,
    source: &str,
    schema: &DslSchema,
    symbols: &SymbolTable,
    scope: ScopeContext,
) -> Option<ParsedCommand> {
    let mut children: Vec<Node<'_>> = Vec::new();
    let mut cursor = err_node.walk();
    for child in err_node.children(&mut cursor) {
        children.push(child);
    }

    let mut open_stack: Vec<usize> = Vec::new();
    for (idx, child) in children.iter().enumerate() {
        if child.kind() == "(" && child.start_byte() <= cursor_byte {
            open_stack.push(idx);
        } else if child.kind() == ")" && child.end_byte() <= cursor_byte {
            open_stack.pop();
        }
    }
    let open_paren_idx = open_stack.last().copied();

    let fm_alias = active_fm_alias(symbols);

    if let Some(paren_idx) = open_paren_idx {
        if paren_idx > 0 {
            let callee_node = children[paren_idx - 1];
            if matches!(callee_node.kind(), "attribute" | "identifier" | "call") {
                let (callee, leaf_name, handle_var) = extract_callee_info(callee_node, source);
                let mut args = Vec::new();
                let mut pos_idx = 0usize;
                let has_kwargs_splat = parse_error_arg_slice(
                    &children[(paren_idx + 1)..],
                    source,
                    symbols,
                    scope,
                    &mut pos_idx,
                    &mut args,
                );
                let cmd_spec =
                    schema.resolve_command(&callee, fm_alias, symbols.study_var.as_deref());
                let entity_id = handle_var
                    .as_deref()
                    .and_then(|v| symbols.handle_entities.get(v))
                    .cloned();
                let domain = cmd_spec
                    .map(|c| c.domain.clone())
                    .filter(|d| !d.is_empty())
                    .or_else(|| Some(infer_call_domain(&callee, &leaf_name).to_string()));
                let editability = summarize_call_editability(&args, scope, has_kwargs_splat);

                return Some(ParsedCommand {
                    callee,
                    command_id: cmd_spec.map(|c| c.id.clone()),
                    domain,
                    entity_id,
                    handle_var,
                    attribute_name: None,
                    span: ByteRange::new(callee_node.start_byte(), err_node.end_byte()),
                    start: LineCol::from_point(callee_node.start_position()),
                    end: LineCol::from_point(err_node.end_position()),
                    func_end_line: callee_node.end_position().row + 1,
                    is_incomplete: true,
                    has_kwargs_splat,
                    args,
                    editability,
                });
            }
        }
    }

    // Fallback: incomplete trailing dot (`study.stages.`) inside ERROR.
    if children.len() >= 2 && children.last().is_some_and(|n| n.kind() == ".") {
        let base = children[children.len() - 2];
        if matches!(base.kind(), "attribute" | "identifier") {
            let base_text = compact_dotted_text(base, source);
            let callee = format!("{base_text}.");
            let handle_var = base_text.split('.').next().map(str::to_string);
            return Some(ParsedCommand {
                callee,
                command_id: None,
                domain: Some(infer_call_domain(&base_text, "").to_string()),
                entity_id: handle_var
                    .as_deref()
                    .and_then(|v| symbols.handle_entities.get(v))
                    .cloned(),
                handle_var,
                attribute_name: None,
                span: ByteRange::new(base.start_byte(), err_node.end_byte()),
                start: LineCol::from_point(base.start_position()),
                end: LineCol::from_point(err_node.end_position()),
                func_end_line: err_node.end_position().row + 1,
                is_incomplete: true,
                has_kwargs_splat: false,
                args: Vec::new(),
                editability: EditabilityClass::Unmapped,
            });
        }
    }

    None
}

pub(crate) fn resolve_cursor_context(
    root: Node<'_>,
    source: &str,
    cursor_byte: Option<usize>,
    line_index: &LineIndex,
    schema: &DslSchema,
    collected: &CollectedCst<'_>,
    commands: &[ParsedCommand],
) -> CursorContext {
    resolve_cursor_context_from_parts(
        root,
        source,
        cursor_byte,
        line_index,
        schema,
        &collected.cells,
        &collected.constants,
        &collected.symbols,
        commands,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_cursor_context_from_parts(
    root: Node<'_>,
    source: &str,
    cursor_byte: Option<usize>,
    line_index: &LineIndex,
    schema: &DslSchema,
    cells: &[CellSection],
    constants: &[ConstDefinition],
    symbols: &SymbolTable,
    commands: &[ParsedCommand],
) -> CursorContext {
    let Some(raw_cursor) = cursor_byte else {
        return document_cursor_context(source, 0, line_index);
    };

    let safe_cursor = clamp_to_char_boundary(source, raw_cursor);
    let position = line_index.line_col(safe_cursor);
    let line_range = line_index.line_content_range(position.line, source);

    // 1. Cell header line -> `CursorContextKind::Cell`.
    if let Some(cell) = cells.iter().find(|c| c.start_line == position.line) {
        return CursorContext {
            kind: CursorContextKind::Cell,
            cursor_byte: safe_cursor,
            position,
            span: cell.header_span,
            callee: None,
            command_id: None,
            domain: None,
            entity_id: None,
            handle_var: None,
            attribute_name: None,
            active_param: None,
            parsed_args: Vec::new(),
            const_name: None,
            cell_index: Some(cell.index),
            cell_title: Some(cell.title.clone()),
            editability: None,
        };
    }

    let Some(probe) = compute_probe_byte(source, safe_cursor, line_range) else {
        return document_cursor_context(source, safe_cursor, line_index);
    };

    let fm_alias = active_fm_alias(symbols);

    // 2. Walk up CST ancestors from the node at `probe`.
    if let Some(mut node) = root.descendant_for_byte_range(probe, probe) {
        let mut enclosing_error = false;

        loop {
            match node.kind() {
                "call" => {
                    let (callee, leaf_name, handle_var) = node
                        .child_by_field_name("function")
                        .map(|f| extract_callee_info(f, source))
                        .unwrap_or_default();
                    let cmd_spec =
                        schema.resolve_command(&callee, fm_alias, symbols.study_var.as_deref());
                    let site_incomplete = node.has_error() || enclosing_error;
                    let is_dsl = cmd_spec.is_some()
                        || is_probable_dsl_callee(
                            &callee,
                            &leaf_name,
                            handle_var.as_deref(),
                            fm_alias,
                            symbols.study_var.as_deref(),
                            symbols,
                        );
                    if is_dsl || site_incomplete {
                        let scope = compute_scope_for_node(node, source);
                        let parsed_args =
                            parse_call_args_from_call(node, source, symbols, scope);
                        let active_param = find_active_param(&parsed_args, safe_cursor, probe);
                        let has_splat = parsed_args.iter().any(|a| a.is_kwargs_splat);
                        let editability =
                            summarize_call_editability(&parsed_args, scope, has_splat);
                        let entity_id = handle_var
                            .as_deref()
                            .and_then(|v| symbols.resolve_handle_entity(v, node.start_byte()))
                            .map(str::to_string);
                        let domain = cmd_spec
                            .map(|c| c.domain.clone())
                            .filter(|d| !d.is_empty())
                            .or_else(|| Some(infer_call_domain(&callee, &leaf_name).to_string()));
                        return CursorContext {
                            kind: if site_incomplete {
                                CursorContextKind::Incomplete
                            } else {
                                CursorContextKind::Command
                            },
                            cursor_byte: safe_cursor,
                            position,
                            span: ByteRange::new(node.start_byte(), node.end_byte()),
                            callee: Some(callee),
                            command_id: cmd_spec.map(|c| c.id.clone()),
                            domain,
                            entity_id,
                            handle_var,
                            attribute_name: None,
                            active_param,
                            parsed_args,
                            const_name: None,
                            cell_index: None,
                            cell_title: None,
                            editability: Some(editability),
                        };
                    }
                }
                "ERROR" => {
                    enclosing_error = true;
                    let scope = compute_scope_for_node(node, source);
                    if let Some(recovered) = recover_incomplete_call_from_error(
                        node,
                        safe_cursor,
                        source,
                        schema,
                        symbols,
                        scope,
                    ) {
                        let active_param = find_active_param(&recovered.args, safe_cursor, probe);
                        return cursor_context_from_command(
                            recovered,
                            CursorContextKind::Incomplete,
                            safe_cursor,
                            position,
                            active_param,
                        );
                    }
                }
                "assignment" => {
                    if let Some(ctx) = resolve_assignment_cursor_context(
                        node,
                        safe_cursor,
                        position,
                        source,
                        schema,
                        symbols,
                        constants,
                    ) {
                        return ctx;
                    }
                }
                _ => {}
            }

            match node.parent() {
                Some(parent) => node = parent,
                None => break,
            }
        }
    }

    // 3. Fallback: recovered commands intersecting `probe` (e.g. EOF syntax error).
    if let Some(cmd) = commands
        .iter()
        .rev()
        .find(|c| c.span.contains_inclusive(probe))
    {
        let kind = if cmd.is_incomplete {
            CursorContextKind::Incomplete
        } else {
            CursorContextKind::Command
        };
        let active_param = find_active_param(&cmd.args, safe_cursor, probe);
        return cursor_context_from_command(cmd.clone(), kind, safe_cursor, position, active_param);
    }

    // 4. Fallback: constant definition containing `probe`.
    if let Some(const_def) = constants
        .iter()
        .find(|c| c.def_span.contains_inclusive(probe))
    {
        return constant_cursor_context(const_def, safe_cursor, position);
    }

    document_cursor_context(source, safe_cursor, line_index)
}

fn resolve_assignment_cursor_context(
    node: Node<'_>,
    safe_cursor: usize,
    position: LineCol,
    source: &str,
    schema: &DslSchema,
    symbols: &SymbolTable,
    constants: &[ConstDefinition],
) -> Option<CursorContext> {
    let lhs = node.child_by_field_name("left")?;
    if lhs.kind() == "attribute" {
        let attr_node = lhs.child_by_field_name("attribute")?;
        let attr_name = node_text(attr_node, source).to_string();
        let handle_var = lhs
            .child_by_field_name("object")
            .filter(|o| o.kind() == "identifier")
            .map(|o| node_text(o, source).to_string());
        let entity_id = handle_var
            .as_deref()
            .and_then(|v| symbols.resolve_handle_entity(v, node.start_byte()))
            .map(str::to_string);
        let attr_spec = schema.resolve_attribute(None, &attr_name);
        if entity_id.is_some() || attr_spec.is_some() || is_known_dsl_attribute(&attr_name) {
            let scope = compute_scope_for_node(node, source);
            let rhs = node.child_by_field_name("right");
            let incomplete =
                node.has_error() || rhs.map_or(true, |r| r.is_missing() || r.is_error());
            let (editability, evaluated_value) = rhs
                .filter(|r| !r.is_missing() && !r.is_error())
                .map(|r| classify_and_eval_expression(r, source, symbols, scope))
                .unwrap_or((EditabilityClass::Unmapped, None));
            let rhs_arg = rhs
                .filter(|r| !r.is_missing() && !r.is_error())
                .map(|r| {
                    let value_span = ByteRange::new(r.start_byte(), r.end_byte());
                    ParsedCallArg {
                        name: Some(attr_name.clone()),
                        positional_index: None,
                        span: value_span,
                        value_span,
                        value_text: node_text(r, source).to_string(),
                        is_kwargs_splat: false,
                        editability: editability.clone(),
                        evaluated_value,
                    }
                });
            let domain = attr_spec
                .map(|a| a.domain.clone())
                .filter(|d| !d.is_empty())
                .or_else(|| Some(infer_attribute_domain(&attr_name).to_string()));
            return Some(CursorContext {
                kind: if incomplete {
                    CursorContextKind::Incomplete
                } else {
                    CursorContextKind::Command
                },
                cursor_byte: safe_cursor,
                position,
                span: ByteRange::new(node.start_byte(), node.end_byte()),
                callee: Some(compact_dotted_text(lhs, source)),
                command_id: attr_spec.map(|a| a.id.clone()),
                domain,
                entity_id,
                handle_var,
                attribute_name: Some(attr_name.clone()),
                active_param: Some(attr_name),
                parsed_args: rhs_arg.into_iter().collect(),
                const_name: None,
                cell_index: None,
                cell_title: None,
                editability: Some(editability),
            });
        }
    } else if lhs.kind() == "identifier" {
        let name = node_text(lhs, source);
        let stmt_span = ByteRange::new(node.start_byte(), node.end_byte());
        if let Some(const_def) = constants
            .iter()
            .find(|c| c.name == name && c.def_span == stmt_span)
        {
            return Some(constant_cursor_context(const_def, safe_cursor, position));
        }
    }
    None
}

fn cursor_context_from_command(
    cmd: ParsedCommand,
    kind: CursorContextKind,
    cursor_byte: usize,
    position: LineCol,
    active_param: Option<String>,
) -> CursorContext {
    CursorContext {
        kind,
        cursor_byte,
        position,
        span: cmd.span,
        callee: Some(cmd.callee),
        command_id: cmd.command_id,
        domain: cmd.domain,
        entity_id: cmd.entity_id,
        handle_var: cmd.handle_var,
        attribute_name: cmd.attribute_name,
        active_param,
        parsed_args: cmd.args,
        const_name: None,
        cell_index: None,
        cell_title: None,
        editability: Some(cmd.editability),
    }
}

fn constant_cursor_context(
    const_def: &crate::ConstDefinition,
    cursor_byte: usize,
    position: LineCol,
) -> CursorContext {
    CursorContext {
        kind: CursorContextKind::Constant,
        cursor_byte,
        position,
        span: const_def.def_span,
        callee: None,
        command_id: None,
        domain: None,
        entity_id: None,
        handle_var: None,
        attribute_name: None,
        active_param: None,
        parsed_args: Vec::new(),
        const_name: Some(const_def.name.clone()),
        cell_index: None,
        cell_title: None,
        editability: Some(const_def.value_editability.clone()),
    }
}

pub(crate) fn document_cursor_context(
    source: &str,
    cursor_byte: usize,
    line_index: &LineIndex,
) -> CursorContext {
    CursorContext {
        kind: CursorContextKind::Document,
        cursor_byte,
        position: line_index.line_col(cursor_byte),
        span: ByteRange::new(0, source.len()),
        callee: None,
        command_id: None,
        domain: None,
        entity_id: None,
        handle_var: None,
        attribute_name: None,
        active_param: None,
        parsed_args: Vec::new(),
        const_name: None,
        cell_index: None,
        cell_title: None,
        editability: None,
    }
}

fn summarize_call_editability(
    args: &[ParsedCallArg],
    scope: ScopeContext,
    has_kwargs_splat: bool,
) -> EditabilityClass {
    if scope.in_loop {
        return EditabilityClass::LoopGenerated;
    }
    if scope.in_helper {
        return EditabilityClass::HelperIndirected;
    }
    if scope.in_branch {
        return EditabilityClass::BranchBound;
    }
    if has_kwargs_splat {
        return EditabilityClass::UnpackedKwargs;
    }
    if let Some(protected) = args.iter().find(|a| a.editability.is_protected()) {
        return protected.editability.clone();
    }
    if let Some(unit_scaled) = args
        .iter()
        .find(|a| matches!(a.editability, EditabilityClass::UnitScaledLiteral { .. }))
    {
        return unit_scaled.editability.clone();
    }
    EditabilityClass::Literal
}

fn find_active_param(
    args: &[ParsedCallArg],
    cursor_byte: usize,
    probe_byte: usize,
) -> Option<String> {
    args.iter()
        .find(|a| a.span.contains_inclusive(cursor_byte) || a.span.contains_inclusive(probe_byte))
        .and_then(|a| {
            a.name
                .clone()
                .or_else(|| a.positional_index.map(|i| format!("arg{i}")))
        })
}

fn compute_scope_for_node(mut node: Node<'_>, source: &str) -> ScopeContext {
    let mut scope = ScopeContext::default();
    while let Some(parent) = node.parent() {
        match parent.kind() {
            "for_statement"
            | "while_statement"
            | "list_comprehension"
            | "dictionary_comprehension"
            | "set_comprehension"
            | "generator_expression" => scope.in_loop = true,
            "if_statement" | "elif_clause" | "else_clause" | "match_statement" | "case_clause" => {
                scope.in_branch = true
            }
            "function_definition" => {
                let is_build = parent
                    .child_by_field_name("name")
                    .is_some_and(|n| node_text(n, source) == "build");
                if !is_build {
                    scope.in_helper = true;
                }
            }
            "lambda" => scope.in_helper = true,
            _ => {}
        }
        node = parent;
    }
    scope
}

fn compute_probe_byte(source: &str, cursor_byte: usize, line_range: ByteRange) -> Option<usize> {
    if source.is_empty() || line_range.is_empty() {
        return None;
    }
    let bytes = source.as_bytes();
    let clamped = cursor_byte.clamp(line_range.start, line_range.end);

    if clamped < line_range.end && !matches!(bytes[clamped], b' ' | b'\t' | b'\r' | b'\n') {
        return Some(clamped);
    }

    let mut back = clamped;
    while back > line_range.start && matches!(bytes[back - 1], b' ' | b'\t') {
        back -= 1;
    }
    if back > line_range.start {
        return Some(clamp_to_char_boundary(source, back - 1));
    }

    let mut fwd = clamped;
    while fwd < line_range.end && matches!(bytes[fwd], b' ' | b'\t') {
        fwd += 1;
    }
    if fwd < line_range.end {
        Some(fwd)
    } else {
        None
    }
}

fn active_fm_alias(symbols: &SymbolTable) -> &str {
    if symbols.fm_alias.is_empty() {
        "fm"
    } else {
        symbols.fm_alias.as_str()
    }
}

fn is_probable_dsl_callee(
    callee: &str,
    leaf_name: &str,
    handle_var: Option<&str>,
    fm_alias: &str,
    study_var: Option<&str>,
    symbols: &SymbolTable,
) -> bool {
    if callee.starts_with(&format!("{fm_alias}."))
        || callee.starts_with("fm.")
        || callee.starts_with("fullmag.")
        || callee.starts_with("study.")
    {
        return true;
    }
    if let Some(study) = study_var {
        if callee.starts_with(&format!("{study}.")) {
            return true;
        }
    }
    if let Some(hv) = handle_var {
        if symbols.handle_entities.contains_key(hv) || symbols.stage_handles.contains_key(hv) {
            return true;
        }
    }
    matches!(
        leaf_name,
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
            | "add_eigenmodes"
            | "add_antenna_field_solve"
            | "visualization"
    )
}

fn infer_call_domain(callee: &str, leaf_name: &str) -> &'static str {
    if callee.contains(".stages.") || leaf_name.starts_with("add_") {
        "stages"
    } else if callee.contains(".mesh") || matches!(leaf_name, "build_domain_mesh" | "local_rule") {
        "mesh"
    } else if callee.contains(".texture.") {
        "initial_state"
    } else if matches!(
        leaf_name,
        "Box"
            | "Cylinder"
            | "Sphere"
            | "Cone"
            | "Torus"
            | "ArchWaveguide"
            | "Woodpile"
            | "PolygonPrism"
            | "geometry"
            | "geometry_object"
            | "translate"
            | "rotate"
            | "scale"
            | "universe"
    ) {
        "geometry"
    } else if matches!(
        leaf_name,
        "engine" | "device" | "mode" | "interactive" | "wait_for_solve"
    ) {
        "runtime"
    } else if matches!(leaf_name, "solver" | "fem_demag_solver") {
        "solver"
    } else if matches!(leaf_name, "demag" | "b_ext" | "Exchange" | "Demag") {
        "interactions"
    } else if matches!(
        leaf_name,
        "save" | "tableautosave" | "tableadd" | "SaveField" | "SaveScalar"
    ) {
        "outputs"
    } else if callee.contains("antenna") || leaf_name.contains("Antenna") || leaf_name.contains("CPW")
    {
        "antennas"
    } else if leaf_name.contains("transport") || leaf_name.contains("Transport") {
        "transport"
    } else {
        "study"
    }
}

fn infer_attribute_domain(attr_name: &str) -> &'static str {
    match attr_name {
        "m" | "m0" => "initial_state",
        "frozen_spins" => "constraints",
        _ => "material",
    }
}
