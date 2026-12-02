//! Deterministic CST insertion anchors for splicing `StatementIR` fragments
//! rendered by `DomainFragmentProvider` (`script_builder/render.py`) into
//! existing `StudyBuilder`, `DefBuild`, and `FlatModule` scripts.

use serde::{Deserialize, Serialize};
use tree_sitter::Node;

use crate::analyze::{parse_python, LineIndex};
use crate::option_a::{compact_dotted_text, node_text};
use crate::{DetectedStyle, ScriptSurface};

/// Semantic anchor location chosen for inserting a new domain fragment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum AnchorKind {
    BeforeBuildDomainMesh,
    BeforeFirstStage,
    EndOfStageSection,
    BeforeDefBuildReturn,
    EndOfSetupBlock,
    EndOfDocument,
}

/// Concrete byte offset and formatting metadata for splicing a rendered fragment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct InsertionAnchor {
    pub byte_offset: usize,
    pub indent: String,
    pub line: usize,
    pub kind: AnchorKind,
    pub needs_leading_newline: bool,
    pub needs_trailing_newline: bool,
}

/// Resolves the deterministic CST anchor where a fragment for `domain` should be
/// inserted in `source`, preserving surface semantics (`StudyBuilder`, `DefBuild`,
/// `FlatModule`), `# %%` section boundaries, and file indentation.
pub fn resolve_insertion_anchor(
    source: &str,
    domain: &str,
    surface: ScriptSurface,
    style: &DetectedStyle,
) -> InsertionAnchor {
    match try_resolve_insertion_anchor(source, domain, surface, style) {
        Ok(anchor) => anchor,
        Err(_) => {
            let bom_offset = if source.starts_with('\u{feff}') { 3 } else { 0 };
            let parse_src = &source[bom_offset..];
            let line_index = LineIndex::new(parse_src);
            if let Some(tree) = parse_python(parse_src) {
                let mut anchor = resolve_def_build_anchor_raw(
                    tree.root_node(),
                    parse_src,
                    domain,
                    style,
                    &line_index,
                )
                .0;
                anchor.byte_offset += bom_offset;
                anchor
            } else {
                end_of_doc_anchor(parse_src, bom_offset, &line_index)
            }
        }
    }
}

/// Checked variant of [`resolve_insertion_anchor`] used by `ScenePatchOp::InsertEntity`.
///
/// Rejects inserting an entity into a `def build()` function that returns an explicit
/// `fm.Problem(...)` (or non-study value) without a `StudyBuilder`, because splicing a
/// statement before `return fm.Problem(magnets=[...])` would leave an unattached dead local.
pub fn try_resolve_insertion_anchor(
    source: &str,
    domain: &str,
    surface: ScriptSurface,
    style: &DetectedStyle,
) -> Result<InsertionAnchor, String> {
    let bom_offset = if source.starts_with('\u{feff}') { 3 } else { 0 };
    let parse_src = &source[bom_offset..];
    let line_index = LineIndex::new(parse_src);

    let Some(tree) = parse_python(parse_src) else {
        return Ok(end_of_doc_anchor(parse_src, bom_offset, &line_index));
    };

    let root = tree.root_node();
    let mut anchor = match surface {
        ScriptSurface::DefBuild => {
            let (anchor, safe_reason) =
                resolve_def_build_anchor_raw(root, parse_src, domain, style, &line_index);
            if let Some(err) = safe_reason {
                return Err(err);
            }
            anchor
        }
        ScriptSurface::StudyBuilder => {
            resolve_top_level_anchor(root, parse_src, domain, style, &line_index, true)
        }
        ScriptSurface::FlatModule => {
            resolve_top_level_anchor(root, parse_src, domain, style, &line_index, false)
        }
    };

    anchor.byte_offset += bom_offset;
    Ok(anchor)
}

/// Normalizes a rendered domain fragment to the file's line ending (`\r\n` vs `\n`),
/// applies the anchor's leading indentation to every non-empty line, and adds clean
/// surrounding newline boundaries.
pub fn format_fragment_at_anchor(
    fragment: &str,
    anchor: &InsertionAnchor,
    style: &DetectedStyle,
) -> String {
    let nl = style.line_ending.as_str();
    let trimmed = fragment.trim_matches(|c| c == '\r' || c == '\n');
    if trimmed.is_empty() {
        return String::new();
    }

    let mut out = String::with_capacity(trimmed.len() + 32);
    if anchor.needs_leading_newline {
        out.push_str(nl);
    }

    let mut first = true;
    for raw_line in trimmed.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if !first {
            out.push_str(nl);
        }
        first = false;
        if !line.trim().is_empty() {
            out.push_str(&anchor.indent);
            out.push_str(line);
        }
    }

    if anchor.needs_trailing_newline {
        out.push_str(nl);
    }
    out
}

fn resolve_def_build_anchor_raw(
    root: Node<'_>,
    source: &str,
    domain: &str,
    style: &DetectedStyle,
    line_index: &LineIndex,
) -> (InsertionAnchor, Option<String>) {
    let fm_alias = if style.fm_alias.is_empty() {
        "fm"
    } else {
        style.fm_alias.as_str()
    };

    let mut cursor = root.walk();
    for child in root.named_children(&mut cursor) {
        if child.kind() != "function_definition" {
            continue;
        }
        let is_build = child
            .child_by_field_name("name")
            .is_some_and(|n| node_text(n, source) == "build");
        if !is_build {
            continue;
        }
        let Some(body) = child.child_by_field_name("body") else {
            break;
        };

        let mut body_indent = style.indent_unit();
        let mut return_stmt: Option<Node<'_>> = None;
        let mut last_stmt_end: Option<usize> = None;
        let mut local_study_var: Option<String> = None;
        let mut first_build_mesh_line_start: Option<usize> = None;
        let mut first_stage_line_start: Option<usize> = None;
        let mut last_stage_end: Option<usize> = None;

        let mut body_cursor = body.walk();
        for stmt in body.named_children(&mut body_cursor) {
            if stmt.kind() == "comment" {
                continue;
            }
            let stmt_line = stmt.start_position().row + 1;
            let stmt_line_start = line_index.line_content_range(stmt_line, source).start;
            if last_stmt_end.is_none() {
                body_indent = leading_indent_at_line(source, stmt_line, line_index);
            }
            last_stmt_end = Some(stmt.end_byte());

            if let Some(sv) = detect_local_study_var(stmt, source, fm_alias) {
                if local_study_var.is_none() {
                    local_study_var = Some(sv);
                }
            }

            if stmt.kind() == "return_statement" {
                return_stmt = Some(stmt);
                body_indent = leading_indent_at_line(source, stmt_line, line_index);
                break;
            }

            let active_sv = local_study_var
                .as_deref()
                .or(style.study_var.as_deref())
                .unwrap_or("study");
            if let Some(callee) = top_level_statement_callee(stmt, source) {
                if is_build_domain_mesh_call(&callee, active_sv, fm_alias)
                    && first_build_mesh_line_start.is_none()
                {
                    first_build_mesh_line_start = Some(stmt_line_start);
                }
                if is_stage_call(&callee, active_sv, fm_alias, true) {
                    if first_stage_line_start.is_none() {
                        first_stage_line_start = Some(stmt_line_start);
                    }
                    last_stage_end = Some(stmt.end_byte());
                }
            }
        }

        // Determine whether `def build()` returns a StudyBuilder-backed problem
        // (`return study.to_problem(...)` / `return study`) vs an explicit `return fm.Problem(...)`
        // where splicing a local statement before `return` would leave an unattached dead variable.
        let unpatchable_reason = check_def_build_attachable(
            return_stmt,
            local_study_var.as_deref(),
            domain,
            source,
        );

        let is_stage_domain = matches!(domain, "stages" | "stage");
        let is_post_mesh_domain = matches!(
            domain,
            "outputs_monitors" | "outputs" | "monitors" | "solver"
        );

        if local_study_var.is_some() {
            if is_stage_domain {
                if let Some(end_byte) = last_stage_end {
                    let line_end = line_end_after_newline(source, end_byte);
                    let needs_leading = !source[..line_end].ends_with('\n');
                    return (
                        InsertionAnchor {
                            byte_offset: line_end,
                            indent: body_indent,
                            line: line_index.line_col(line_end).line,
                            kind: AnchorKind::EndOfStageSection,
                            needs_leading_newline: needs_leading,
                            needs_trailing_newline: true,
                        },
                        unpatchable_reason,
                    );
                }
            } else {
                if !is_post_mesh_domain {
                    if let Some(mesh_offset) = first_build_mesh_line_start {
                        return (
                            InsertionAnchor {
                                byte_offset: mesh_offset,
                                indent: body_indent,
                                line: line_index.line_col(mesh_offset).line,
                                kind: AnchorKind::BeforeBuildDomainMesh,
                                needs_leading_newline: false,
                                needs_trailing_newline: true,
                            },
                            unpatchable_reason,
                        );
                    }
                }
                if let Some(stage_offset) = first_stage_line_start {
                    return (
                        InsertionAnchor {
                            byte_offset: stage_offset,
                            indent: body_indent,
                            line: line_index.line_col(stage_offset).line,
                            kind: AnchorKind::BeforeFirstStage,
                            needs_leading_newline: false,
                            needs_trailing_newline: true,
                        },
                        unpatchable_reason,
                    );
                }
            }
        }

        if let Some(ret) = return_stmt {
            let ret_line = ret.start_position().row + 1;
            let line_start = line_index.line_content_range(ret_line, source).start;
            return (
                InsertionAnchor {
                    byte_offset: line_start,
                    indent: body_indent,
                    line: ret_line,
                    kind: AnchorKind::BeforeDefBuildReturn,
                    needs_leading_newline: false,
                    needs_trailing_newline: true,
                },
                unpatchable_reason,
            );
        }

        if let Some(end_byte) = last_stmt_end {
            let end_line = line_index.line_col(end_byte).line;
            let line_end = line_end_after_newline(source, end_byte);
            let needs_leading = line_end == end_byte && !source[..line_end].ends_with('\n');
            return (
                InsertionAnchor {
                    byte_offset: line_end,
                    indent: body_indent,
                    line: end_line + 1,
                    kind: AnchorKind::EndOfSetupBlock,
                    needs_leading_newline: needs_leading,
                    needs_trailing_newline: true,
                },
                unpatchable_reason,
            );
        }
    }

    (
        end_of_doc_anchor(source, 0, line_index),
        Some(format!(
            "def build() body not found for attaching `{domain}` entity"
        )),
    )
}

fn detect_local_study_var(stmt: Node<'_>, source: &str, fm_alias: &str) -> Option<String> {
    let expr = if stmt.kind() == "expression_statement" {
        let mut cursor = stmt.walk();
        let first = stmt.named_children(&mut cursor).next();
        first?
    } else {
        stmt
    };
    if expr.kind() != "assignment" {
        return None;
    }
    let lhs = expr.child_by_field_name("left")?;
    if lhs.kind() != "identifier" {
        return None;
    }
    let rhs = expr.child_by_field_name("right")?;
    if rhs.kind() != "call" {
        return None;
    }
    let func = rhs.child_by_field_name("function")?;
    let callee = compact_dotted_text(func, source);
    if callee == format!("{fm_alias}.study") || callee == "fm.study" || callee == "fullmag.study" {
        Some(node_text(lhs, source).to_string())
    } else {
        None
    }
}

fn check_def_build_attachable(
    return_stmt: Option<Node<'_>>,
    local_study_var: Option<&str>,
    domain: &str,
    source: &str,
) -> Option<String> {
    let Some(ret) = return_stmt else {
        return if local_study_var.is_some() {
            None
        } else {
            Some(format!(
                "def build() has no StudyBuilder (`fm.study(...)`) to attach inserted `{domain}` entity"
            ))
        };
    };

    let mut cursor = ret.walk();
    let ret_expr = ret.named_children(&mut cursor).next();
    let Some(expr) = ret_expr else {
        return Some(format!(
            "def build() returns empty value; cannot attach inserted `{domain}` entity"
        ));
    };

    if let Some(sv) = local_study_var {
        // Safe when returning `study`, `study.to_problem(...)`, `study.build(...)`, or `study.problem()`.
        match expr.kind() {
            "identifier" if node_text(expr, source) == sv => return None,
            "call" => {
                if let Some(func) = expr.child_by_field_name("function") {
                    let callee = compact_dotted_text(func, source);
                    if callee.starts_with(&format!("{sv}.")) {
                        return None;
                    }
                }
            }
            _ => {}
        }
    }

    let ret_preview = compact_dotted_text(expr, source);
    Some(format!(
        "def build() returns `{ret_preview}` without a StudyBuilder return (e.g. `return study.to_problem()`); cannot safely attach inserted `{domain}` entity without rewriting return arguments"
    ))
}

fn resolve_top_level_anchor(
    root: Node<'_>,
    source: &str,
    domain: &str,
    style: &DetectedStyle,
    line_index: &LineIndex,
    is_study_surface: bool,
) -> InsertionAnchor {
    let study_var = style.study_var.as_deref().unwrap_or("study");
    let fm_alias = if style.fm_alias.is_empty() {
        "fm"
    } else {
        style.fm_alias.as_str()
    };

    let mut first_build_mesh: Option<usize> = None;
    let mut first_stage: Option<usize> = None;
    let mut last_stage_end: Option<usize> = None;
    let mut main_guard: Option<usize> = None;

    // Track top-level `# %%` header lines so we don't splice setup code under a later section header.
    let mut prev_cell_header_line_start: Option<(usize, usize)> = None; // (cell_line, line_start_byte)

    let mut cursor = root.walk();
    for stmt in root.children(&mut cursor) {
        if !stmt.is_named() {
            continue;
        }
        let stmt_line = stmt.start_position().row + 1;
        let stmt_line_start = line_index.line_content_range(stmt_line, source).start;

        if stmt.kind() == "comment" {
            let text = node_text(stmt, source).trim_start();
            if text
                .strip_prefix('#')
                .map(|s| s.trim_start().starts_with("%%"))
                .unwrap_or(false)
            {
                prev_cell_header_line_start = Some((stmt_line, stmt_line_start));
            }
            continue;
        }

        if stmt.kind() == "if_statement" {
            if let Some(cond) = stmt.child_by_field_name("condition") {
                let cond_text = compact_dotted_text(cond, source);
                if cond_text.contains("__name__") && cond_text.contains("__main__") {
                    if main_guard.is_none() {
                        main_guard = Some(stmt_line_start);
                    }
                    continue;
                }
            }
        }

        let effective_before_offset = |line_start: usize| -> usize {
            if let Some((cell_line, cell_start)) = prev_cell_header_line_start {
                if stmt_line.saturating_sub(cell_line) <= 2 {
                    return cell_start;
                }
            }
            line_start
        };

        if let Some(callee) = top_level_statement_callee(stmt, source) {
            let is_mesh_build = is_build_domain_mesh_call(&callee, study_var, fm_alias);
            let is_stage = is_stage_call(&callee, study_var, fm_alias, is_study_surface);

            if is_mesh_build && first_build_mesh.is_none() {
                first_build_mesh = Some(effective_before_offset(stmt_line_start));
            }
            if is_stage {
                if first_stage.is_none() {
                    first_stage = Some(effective_before_offset(stmt_line_start));
                }
                last_stage_end = Some(stmt.end_byte());
            }
        }

        // Clear adjacent cell-header association once we pass a code statement.
        prev_cell_header_line_start = None;
    }

    let is_stage_domain = matches!(domain, "stages" | "stage");
    let is_post_mesh_domain = matches!(
        domain,
        "outputs_monitors" | "outputs" | "monitors" | "solver"
    );

    if is_stage_domain {
        if let Some(end_byte) = last_stage_end {
            let line_end = line_end_after_newline(source, end_byte);
            let needs_leading = !source[..line_end].ends_with('\n');
            return InsertionAnchor {
                byte_offset: line_end,
                indent: String::new(),
                line: line_index.line_col(line_end).line,
                kind: AnchorKind::EndOfStageSection,
                needs_leading_newline: needs_leading,
                needs_trailing_newline: true,
            };
        }
        if let Some(guard_offset) = main_guard {
            return InsertionAnchor {
                byte_offset: guard_offset,
                indent: String::new(),
                line: line_index.line_col(guard_offset).line,
                kind: AnchorKind::EndOfSetupBlock,
                needs_leading_newline: false,
                needs_trailing_newline: true,
            };
        }
        return end_of_doc_anchor(source, 0, line_index);
    }

    if !is_post_mesh_domain {
        if let Some(mesh_offset) = first_build_mesh {
            return InsertionAnchor {
                byte_offset: mesh_offset,
                indent: String::new(),
                line: line_index.line_col(mesh_offset).line,
                kind: AnchorKind::BeforeBuildDomainMesh,
                needs_leading_newline: false,
                needs_trailing_newline: true,
            };
        }
    }

    if let Some(stage_offset) = first_stage {
        return InsertionAnchor {
            byte_offset: stage_offset,
            indent: String::new(),
            line: line_index.line_col(stage_offset).line,
            kind: AnchorKind::BeforeFirstStage,
            needs_leading_newline: false,
            needs_trailing_newline: true,
        };
    }

    if let Some(guard_offset) = main_guard {
        return InsertionAnchor {
            byte_offset: guard_offset,
            indent: String::new(),
            line: line_index.line_col(guard_offset).line,
            kind: AnchorKind::EndOfSetupBlock,
            needs_leading_newline: false,
            needs_trailing_newline: true,
        };
    }

    end_of_doc_anchor(source, 0, line_index)
}

fn end_of_doc_anchor(
    parse_src: &str,
    bom_offset: usize,
    line_index: &LineIndex,
) -> InsertionAnchor {
    let needs_leading = !parse_src.is_empty() && !parse_src.ends_with('\n');
    let end_line = line_index.line_count().saturating_add(1);
    InsertionAnchor {
        byte_offset: parse_src.len() + bom_offset,
        indent: String::new(),
        line: end_line,
        kind: AnchorKind::EndOfDocument,
        needs_leading_newline: needs_leading,
        needs_trailing_newline: true,
    }
}

fn top_level_statement_callee(stmt: Node<'_>, source: &str) -> Option<String> {
    let expr = if stmt.kind() == "expression_statement" {
        let mut cursor = stmt.walk();
        let first = stmt.named_children(&mut cursor).next();
        first?
    } else {
        stmt
    };

    let call = match expr.kind() {
        "call" => expr,
        "assignment" => {
            let rhs = expr.child_by_field_name("right")?;
            if rhs.kind() == "call" {
                rhs
            } else {
                return None;
            }
        }
        _ => return None,
    };

    let func = call.child_by_field_name("function")?;
    Some(compact_dotted_text(func, source))
}

fn is_build_domain_mesh_call(callee: &str, study_var: &str, fm_alias: &str) -> bool {
    callee == format!("{study_var}.build_domain_mesh")
        || callee == "study.build_domain_mesh"
        || callee == format!("{fm_alias}.build_domain_mesh")
        || callee == "fm.build_domain_mesh"
        || callee.ends_with(".build_domain_mesh")
}

fn is_stage_call(callee: &str, study_var: &str, fm_alias: &str, is_study: bool) -> bool {
    let leaf = callee.rsplit('.').next().unwrap_or("");
    if callee.contains(".stages.add_") || leaf.starts_with("add_relax") || leaf.starts_with("add_run")
        || leaf.starts_with("add_minimize")
        || leaf.starts_with("add_hysteresis")
        || leaf.starts_with("add_eigenmodes")
        || leaf.starts_with("add_antenna_field_solve")
    {
        return true;
    }
    let matches_root = if is_study {
        callee.starts_with(&format!("{study_var}.")) || callee.starts_with("study.")
    } else {
        callee.starts_with(&format!("{fm_alias}."))
            || callee.starts_with("fm.")
            || callee.starts_with("fullmag.")
    };
    matches_root && matches!(leaf, "relax" | "run" | "minimize" | "hysteresis" | "eigenmodes")
}

fn leading_indent_at_line(source: &str, one_based_line: usize, line_index: &LineIndex) -> String {
    let range = line_index.line_content_range(one_based_line, source);
    let line = &source[range.start..range.end];
    line.chars()
        .take_while(|&c| c == ' ' || c == '\t')
        .collect()
}

fn line_end_after_newline(source: &str, byte: usize) -> usize {
    let bytes = source.as_bytes();
    let mut pos = byte.min(bytes.len());
    while pos < bytes.len() && bytes[pos] != b'\n' {
        pos += 1;
    }
    if pos < bytes.len() && bytes[pos] == b'\n' {
        pos += 1;
    }
    pos
}
