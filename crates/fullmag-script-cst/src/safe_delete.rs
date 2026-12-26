//! 10-surface static cross-reference scanner for safe entity deletion.
//!
//! Before deleting an entity from a Python authoring script, scans the CST across
//! all 10 Fullmag reference surfaces (`Couplings`, `Drives`, `Monitors`, `FrozenSpins`,
//! `TransportAndSpin`, `AntennasAndLeads`, `PerMagnetMeshOrFdm`, `BoundariesAndMechanics`,
//! `RegionsAndHandleRefs`, and `LoopsAndHelpers`) to produce a [`DeleteImpactPreview`].

use std::collections::{BTreeSet, HashSet};

use serde::{Deserialize, Serialize};
use tree_sitter::Node;

use crate::analyze::{parse_python, LineIndex};
use crate::option_a::{compact_dotted_text, node_text, parse_python_string_node, ScopeContext};
use crate::{ByteRange, LineCol};

/// The 10 cross-reference surfaces scanned by [`scan_delete_references`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum DeleteReferenceSurface {
    Couplings,
    Drives,
    Monitors,
    FrozenSpins,
    TransportAndSpin,
    AntennasAndLeads,
    PerMagnetMeshOrFdm,
    BoundariesAndMechanics,
    RegionsAndHandleRefs,
    LoopsAndHelpers,
}

impl DeleteReferenceSurface {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Couplings => "Couplings (exchange/RKKY/interlayer/circuits)",
            Self::Drives => "Field / current / acoustic drives",
            Self::Monitors => "Planar / probe monitors & field targets",
            Self::FrozenSpins => "FrozenSpins / spin-freezing masks",
            Self::TransportAndSpin => "Charge / spin transport & spin torques",
            Self::AntennasAndLeads => "Antennas, port modes & external leads",
            Self::PerMagnetMeshOrFdm => "Per-magnet FDM / mesh / size fields",
            Self::BoundariesAndMechanics => "Absorbing boundaries, mechanics & stage refs",
            Self::RegionsAndHandleRefs => "Region selectors & handle variable references",
            Self::LoopsAndHelpers => "Loops, comprehensions & helper functions",
        }
    }
}

/// One cross-reference hit discovered on a delete surface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct DeleteReferenceHit {
    pub surface: DeleteReferenceSurface,
    pub span: ByteRange,
    pub start: LineCol,
    pub end: LineCol,
    pub callee_or_context: String,
    pub matched_token: String,
    pub snippet: String,
    pub blocks_auto_delete: bool,
    /// True when this cross-reference is a standalone top-level declarative DSL statement
    /// that can be removed cleanly as part of an explicit `confirmed_cascade: true` delete
    /// plan without leaving dangling variable references or deleting unrelated entities.
    #[serde(default)]
    pub auto_removable: bool,
    /// Full-line deletion span for an auto-removable cascade hit (outside `owned_statement_spans`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removal_span: Option<ByteRange>,
}

/// Complete impact preview returned before removing an entity from a script.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct DeleteImpactPreview {
    pub entity_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle_var: Option<String>,
    pub owned_statement_spans: Vec<ByteRange>,
    pub references: Vec<DeleteReferenceHit>,
    pub impacted_surfaces: Vec<DeleteReferenceSurface>,
    pub safe_to_delete_without_cascade: bool,
    /// True when every discovered cross-reference has an auto-removable delete plan so
    /// `confirmed_cascade: true` can execute cleanly without leaving dangling references.
    #[serde(default)]
    pub can_cascade_delete_cleanly: bool,
    pub warnings: Vec<String>,
}

/// Scans `source` across all 10 cross-reference surfaces for references to `entity_id`,
/// optional `handle_var`, and `region_ids`.
pub fn scan_delete_references(
    source: &str,
    entity_id: &str,
    handle_var: Option<&str>,
    region_ids: &[String],
) -> DeleteImpactPreview {
    let bom_offset = if source.starts_with('\u{feff}') { 3 } else { 0 };
    let parse_src = &source[bom_offset..];
    let line_index = LineIndex::new(parse_src);

    let Some(tree) = parse_python(parse_src) else {
        return DeleteImpactPreview {
            entity_id: entity_id.to_string(),
            handle_var: handle_var.map(str::to_string),
            owned_statement_spans: Vec::new(),
            references: Vec::new(),
            impacted_surfaces: Vec::new(),
            safe_to_delete_without_cascade: true,
            can_cascade_delete_cleanly: true,
            warnings: Vec::new(),
        };
    };

    let root = tree.root_node();
    let mut owned_stmt_ids: HashSet<usize> = HashSet::new();
    let mut top_level_stmt_ids: HashSet<usize> = HashSet::new();
    let mut owned_spans: Vec<ByteRange> = Vec::new();
    let mut references: Vec<DeleteReferenceHit> = Vec::new();
    let mut seen_hits: HashSet<(DeleteReferenceSurface, usize, usize)> = HashSet::new();

    // Collect direct statements at module top level and inside `def build():` in document order.
    let mut candidate_stmts: Vec<Node<'_>> = Vec::new();
    let mut top_cursor = root.walk();
    for stmt in root.named_children(&mut top_cursor) {
        if stmt.kind() == "comment" {
            continue;
        }
        if stmt.kind() == "function_definition"
            && stmt
                .child_by_field_name("name")
                .is_some_and(|n| node_text(n, parse_src) == "build")
        {
            if let Some(body) = stmt.child_by_field_name("body") {
                let mut body_cursor = body.walk();
                for inner_stmt in body.named_children(&mut body_cursor) {
                    if inner_stmt.kind() != "comment" {
                        top_level_stmt_ids.insert(inner_stmt.id());
                        candidate_stmts.push(inner_stmt);
                    }
                }
            }
            continue;
        }
        top_level_stmt_ids.insert(stmt.id());
        candidate_stmts.push(stmt);
    }

    // Build exact per-declaration handle reassignment timeline so sequential reassignments
    // (`m = study.geometry(..., name="A"); ...; m = study.geometry(..., name="B")`) NEVER
    // attribute entity A's statements to entity B or vice versa.
    let timeline = build_handle_timeline(&candidate_stmts, parse_src, entity_id, handle_var);
    let resolved_handle = handle_var
        .map(str::to_string)
        .or_else(|| timeline.primary_var_for_entity(entity_id).map(str::to_string));

    // Pass 1: identify owned statements strictly within the target entity's handle epochs.
    for &stmt in &candidate_stmts {
        if is_owned_entity_statement(stmt, parse_src, entity_id, &timeline) {
            owned_stmt_ids.insert(stmt.id());
            let full_line_span = expand_to_full_statement_line(parse_src, stmt, &line_index);
            owned_spans.push(full_line_span);

            // Even on owned statements, check if `frozen_spins` / `freeze_spins` is set so FrozenSpins surface is surfaced.
            if statement_touches_frozen_spins(stmt, parse_src) {
                record_hit(
                    DeleteReferenceSurface::FrozenSpins,
                    stmt,
                    parse_src,
                    "frozen_spins",
                    resolved_handle.as_deref().unwrap_or(entity_id),
                    true,
                    None,
                    &mut references,
                    &mut seen_hits,
                );
            }
        }
    }

    // Pass 2: walk entire CST for cross-references across all 10 surfaces.
    let target = DeleteTarget {
        entity_id,
        region_ids,
        timeline: &timeline,
        owned_stmt_ids: &owned_stmt_ids,
        top_level_stmt_ids: &top_level_stmt_ids,
        line_index: &line_index,
    };

    walk_delete_scan(
        root,
        parse_src,
        &target,
        ScopeContext::default(),
        &mut Vec::new(),
        &mut references,
        &mut seen_hits,
    );

    // Merge overlapping or same-line `;`-shared owned statement spans before applying BOM offset.
    owned_spans = merge_and_normalize_owned_spans(parse_src, owned_spans, &line_index);

    // Adjust spans by UTF-8 BOM offset if present.
    if bom_offset > 0 {
        for span in &mut owned_spans {
            span.start += bom_offset;
            span.end += bom_offset;
        }
        for hit in &mut references {
            hit.span.start += bom_offset;
            hit.span.end += bom_offset;
            if let Some(rem) = &mut hit.removal_span {
                rem.start += bom_offset;
                rem.end += bom_offset;
            }
        }
    }

    references.sort_by_key(|h| (h.span.start, h.span.end, h.surface));

    let impacted_set: BTreeSet<DeleteReferenceSurface> =
        references.iter().map(|h| h.surface).collect();
    let impacted_surfaces: Vec<DeleteReferenceSurface> = impacted_set.into_iter().collect();
    let safe_to_delete_without_cascade = references.is_empty();
    let can_cascade_delete_cleanly = references.iter().all(|h| h.auto_removable);

    let warnings: Vec<String> = impacted_surfaces
        .iter()
        .map(|surface| {
            let count = references.iter().filter(|h| h.surface == *surface).count();
            format!(
                "{}: {} reference(s) to `{}`",
                surface.label(),
                count,
                entity_id
            )
        })
        .collect();

    DeleteImpactPreview {
        entity_id: entity_id.to_string(),
        handle_var: resolved_handle,
        owned_statement_spans: owned_spans,
        references,
        impacted_surfaces,
        safe_to_delete_without_cascade,
        can_cascade_delete_cleanly,
        warnings,
    }
}

struct HandleEpochEntry {
    var_name: String,
    entity_id: String,
    decl_stmt_id: usize,
    start_byte: usize,
    end_byte: usize,
    is_region_handle: bool,
}

struct HandleTimeline {
    epochs: Vec<HandleEpochEntry>,
}

impl HandleTimeline {
    fn primary_var_for_entity(&self, entity_id: &str) -> Option<&str> {
        self.epochs
            .iter()
            .find(|e| !e.is_region_handle && e.entity_id == entity_id)
            .map(|e| e.var_name.as_str())
    }

    fn is_entity_declaration(&self, stmt_id: usize, entity_id: &str) -> bool {
        self.epochs
            .iter()
            .any(|e| !e.is_region_handle && e.decl_stmt_id == stmt_id && e.entity_id == entity_id)
    }

    fn owns_entity_handle_at(&self, var_name: &str, byte_pos: usize, entity_id: &str) -> bool {
        self.epochs.iter().any(|e| {
            !e.is_region_handle
                && e.var_name == var_name
                && e.entity_id == entity_id
                && byte_pos >= e.start_byte
                && byte_pos < e.end_byte
        })
    }

    fn owns_region_handle_at(&self, var_name: &str, byte_pos: usize, entity_id: &str) -> bool {
        self.epochs.iter().any(|e| {
            e.is_region_handle
                && e.var_name == var_name
                && e.entity_id == entity_id
                && byte_pos >= e.start_byte
                && byte_pos < e.end_byte
        })
    }
}

fn first_named_child<'a>(node: Node<'a>) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    let first = node.named_children(&mut cursor).next();
    first
}

fn build_handle_timeline(
    candidate_stmts: &[Node<'_>],
    source: &str,
    target_entity_id: &str,
    explicit_handle_var: Option<&str>,
) -> HandleTimeline {
    let mut epochs: Vec<HandleEpochEntry> = Vec::new();

    for &stmt in candidate_stmts {
        let Some(expr) = (if stmt.kind() == "expression_statement" {
            first_named_child(stmt)
        } else {
            None
        }) else {
            continue;
        };
        if expr.kind() != "assignment" {
            continue;
        }
        let Some(lhs) = expr.child_by_field_name("left") else {
            continue;
        };
        if lhs.kind() != "identifier" {
            continue;
        }
        let var_name = node_text(lhs, source).to_string();

        // Any assignment to `var_name` ends its previous handle ownership interval AFTER
        // the RHS has been evaluated (Python evaluates the RHS under the previous binding,
        // so `m = wrap(m)` still references the prior entity on its RHS).
        if let Some(prev) = epochs
            .iter_mut()
            .rev()
            .find(|e| e.var_name == var_name && e.end_byte == usize::MAX)
        {
            prev.end_byte = stmt.end_byte();
        }

        let Some(rhs) = expr.child_by_field_name("right") else {
            continue;
        };
        if rhs.kind() != "call" {
            continue;
        }
        let Some(func) = rhs.child_by_field_name("function") else {
            continue;
        };
        let callee = compact_dotted_text(func, source);
        let leaf = callee.rsplit('.').next().unwrap_or("");

        // Region handle creation: `edge = film.add_region("edge", ...)`
        if leaf == "add_region" {
            if let Some(obj) = func.child_by_field_name("object") {
                if let Some(parent_hv) = root_receiver_ident(obj, source) {
                    if let Some(parent_entity) = epochs
                        .iter()
                        .rev()
                        .find(|e| {
                            !e.is_region_handle
                                && e.var_name == parent_hv
                                && stmt.start_byte() >= e.start_byte
                                && stmt.start_byte() < e.end_byte
                        })
                        .map(|e| e.entity_id.clone())
                    {
                        epochs.push(HandleEpochEntry {
                            var_name,
                            entity_id: parent_entity,
                            decl_stmt_id: stmt.id(),
                            start_byte: stmt.end_byte(),
                            end_byte: usize::MAX,
                            is_region_handle: true,
                        });
                    }
                }
            }
            continue;
        }

        // Entity handle creation: `m = study.geometry(..., name="...")`, `fm.Box(...)`, `fm.Ferromagnet(...)`, etc.
        let is_entity_decl_call = matches!(
            leaf,
            "geometry"
                | "geometry_object"
                | "antenna_object"
                | "solid"
                | "add_magnet"
                | "magnet"
                | "Ferromagnet"
                | "Box"
                | "Cylinder"
                | "Sphere"
                | "Cone"
                | "Torus"
                | "ArchWaveguide"
                | "Woodpile"
                | "PolygonPrism"
        );
        if is_entity_decl_call {
            let declared_entity = extract_call_kwarg_string(rhs, source, &["object_id", "name"])
                .unwrap_or_else(|| var_name.clone());
            epochs.push(HandleEpochEntry {
                var_name,
                entity_id: declared_entity,
                decl_stmt_id: stmt.id(),
                start_byte: stmt.end_byte(),
                end_byte: usize::MAX,
                is_region_handle: false,
            });
        }
    }

    // If caller passed an explicit `handle_var` and no declaration epoch matched `target_entity_id`
    // AND `handle_var` was never declared for another entity, attach a fallback epoch for that var.
    if let Some(hv) = explicit_handle_var {
        let has_target_epoch = epochs
            .iter()
            .any(|e| !e.is_region_handle && e.entity_id == target_entity_id);
        let hv_claimed_by_other = epochs
            .iter()
            .any(|e| !e.is_region_handle && e.var_name == hv && e.entity_id != target_entity_id);
        if !has_target_epoch && !hv_claimed_by_other {
            epochs.push(HandleEpochEntry {
                var_name: hv.to_string(),
                entity_id: target_entity_id.to_string(),
                decl_stmt_id: usize::MAX,
                start_byte: 0,
                end_byte: usize::MAX,
                is_region_handle: false,
            });
        }
    }

    HandleTimeline { epochs }
}

fn extract_call_kwarg_string(call: Node<'_>, source: &str, keys: &[&str]) -> Option<String> {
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

struct DeleteTarget<'a> {
    entity_id: &'a str,
    region_ids: &'a [String],
    timeline: &'a HandleTimeline,
    owned_stmt_ids: &'a HashSet<usize>,
    top_level_stmt_ids: &'a HashSet<usize>,
    line_index: &'a LineIndex,
}

fn is_owned_entity_statement(
    stmt: Node<'_>,
    source: &str,
    entity_id: &str,
    timeline: &HandleTimeline,
) -> bool {
    let Some(expr) = (if stmt.kind() == "expression_statement" {
        first_named_child(stmt)
    } else {
        None
    }) else {
        return false;
    };

    match expr.kind() {
        "assignment" => {
            let Some(lhs) = expr.child_by_field_name("left") else {
                return false;
            };
            match lhs.kind() {
                "identifier" => {
                    // Only own the EXACT declaration statement(s) that declared `entity_id`!
                    timeline.is_entity_declaration(stmt.id(), entity_id)
                }
                "attribute" => {
                    // `layer.Ms = 1.6e6`, `layer.m = ...` — ONLY within an epoch owned by `entity_id`!
                    if let Some(root_obj) = root_receiver_ident(lhs, source) {
                        return timeline.owns_entity_handle_at(root_obj, stmt.start_byte(), entity_id);
                    }
                    false
                }
                _ => false,
            }
        }
        "call" => {
            let Some(func) = expr.child_by_field_name("function") else {
                return false;
            };
            let callee = compact_dotted_text(func, source);
            let leaf = callee.rsplit('.').next().unwrap_or("");
            // Direct handle method call: `layer.mesh(...)`, `layer.visualization(...)`, `layer.add_region(...)`
            // strictly while that handle variable belongs to `entity_id`!
            if matches!(leaf, "mesh" | "visualization" | "add_region") {
                if let Some(obj) = func.child_by_field_name("object") {
                    if let Some(root_obj) = root_receiver_ident(obj, source) {
                        if callee == format!("{root_obj}.{leaf}")
                            && timeline.owns_entity_handle_at(root_obj, stmt.start_byte(), entity_id)
                        {
                            return true;
                        }
                    }
                }
            }
            // Standalone geometry declaration without variable assignment: `study.geometry(..., name=entity_id)`
            if matches!(
                leaf,
                "geometry" | "geometry_object" | "antenna_object" | "add_magnet" | "solid"
            ) && call_has_literal_kwarg(expr, source, &["object_id", "name"], entity_id)
            {
                return true;
            }
            false
        }
        _ => false,
    }
}

fn statement_touches_frozen_spins(stmt: Node<'_>, source: &str) -> bool {
    let text = node_text(stmt, source);
    text.contains("frozen_spins")
        || text.contains("freeze_spins")
        || text.contains("FrozenSpins")
}

fn call_has_literal_kwarg(call: Node<'_>, source: &str, keys: &[&str], wanted_val: &str) -> bool {
    let Some(args) = call.child_by_field_name("arguments") else {
        return false;
    };
    let mut cursor = args.walk();
    for child in args.named_children(&mut cursor) {
        if child.kind() == "keyword_argument" {
            let name = child
                .child_by_field_name("name")
                .map(|n| node_text(n, source));
            if name.is_some_and(|n| keys.contains(&n)) {
                if let Some(val) = child.child_by_field_name("value") {
                    if parse_python_string_node(val, source).as_deref() == Some(wanted_val) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn walk_delete_scan(
    node: Node<'_>,
    source: &str,
    target: &DeleteTarget<'_>,
    scope: ScopeContext,
    shadowed: &mut Vec<HashSet<String>>,
    hits: &mut Vec<DeleteReferenceHit>,
    seen: &mut HashSet<(DeleteReferenceSurface, usize, usize)>,
) {
    // Skip owned top-level definition / direct property statements (already listed in owned_statement_spans).
    if target.owned_stmt_ids.contains(&node.id()) {
        return;
    }

    match node.kind() {
        "comment" => return,
        "for_statement" | "while_statement" => {
            let loop_scope = ScopeContext {
                in_loop: true,
                ..scope
            };
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                walk_delete_scan(child, source, target, loop_scope, shadowed, hits, seen);
            }
            return;
        }
        "list_comprehension"
        | "dictionary_comprehension"
        | "set_comprehension"
        | "generator_expression" => {
            let loop_scope = ScopeContext {
                in_loop: true,
                ..scope
            };
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                walk_delete_scan(child, source, target, loop_scope, shadowed, hits, seen);
            }
            return;
        }
        "if_statement" | "match_statement" => {
            let branch_scope = ScopeContext {
                in_branch: true,
                ..scope
            };
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                walk_delete_scan(child, source, target, branch_scope, shadowed, hits, seen);
            }
            return;
        }
        "function_definition" => {
            let is_build = node
                .child_by_field_name("name")
                .is_some_and(|n| node_text(n, source) == "build");
            let fn_scope = ScopeContext {
                in_helper: !is_build || scope.in_helper,
                ..scope
            };
            let mut local_params = HashSet::new();
            if let Some(params) = node.child_by_field_name("parameters") {
                collect_param_idents(params, source, &mut local_params);
            }
            shadowed.push(local_params);
            if let Some(body) = node.child_by_field_name("body") {
                walk_delete_scan(body, source, target, fn_scope, shadowed, hits, seen);
            }
            shadowed.pop();
            return;
        }
        "lambda" => {
            let fn_scope = ScopeContext {
                in_helper: true,
                ..scope
            };
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                walk_delete_scan(child, source, target, fn_scope, shadowed, hits, seen);
            }
            return;
        }
        "attribute" => {
            // Only walk `object`, never `.attribute` name.
            if let Some(obj) = node.child_by_field_name("object") {
                walk_delete_scan(obj, source, target, scope, shadowed, hits, seen);
            }
            return;
        }
        "keyword_argument" => {
            // Only walk `value`, never `name=`.
            if let Some(val) = node.child_by_field_name("value") {
                walk_delete_scan(val, source, target, scope, shadowed, hits, seen);
            }
            return;
        }
        "string" => {
            if let Some(s) = parse_python_string_node(node, source) {
                if let Some((matched, is_region_match)) = match_entity_or_region_string(&s, target)
                {
                    emit_reference_hits(
                        node,
                        source,
                        target,
                        matched,
                        is_region_match,
                        scope,
                        hits,
                        seen,
                    );
                }
            }
            // Descend into f-string `{...}` interpolations so handle references like `f"{film}_out"` are scanned.
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if child.kind() == "interpolation" {
                    walk_delete_scan(child, source, target, scope, shadowed, hits, seen);
                }
            }
            return;
        }
        "concatenated_string" => {
            if let Some(s) = parse_python_string_node(node, source) {
                if let Some((matched, is_region_match)) = match_entity_or_region_string(&s, target)
                {
                    emit_reference_hits(
                        node,
                        source,
                        target,
                        matched,
                        is_region_match,
                        scope,
                        hits,
                        seen,
                    );
                }
            }
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if child.kind() == "string" {
                    let mut inner = child.walk();
                    for part in child.named_children(&mut inner) {
                        if part.kind() == "interpolation" {
                            walk_delete_scan(part, source, target, scope, shadowed, hits, seen);
                        }
                    }
                }
            }
            return;
        }
        "identifier" => {
            let name = node_text(node, source);
            if !shadowed.iter().any(|s| s.contains(name)) {
                let pos = node.start_byte();
                if target
                    .timeline
                    .owns_entity_handle_at(name, pos, target.entity_id)
                {
                    let is_assign_lhs = node.parent().is_some_and(|p| {
                        p.kind() == "assignment"
                            && p.child_by_field_name("left")
                                .is_some_and(|l| l.id() == node.id())
                    });
                    if !is_assign_lhs {
                        emit_reference_hits(node, source, target, name, false, scope, hits, seen);
                    }
                } else if target
                    .timeline
                    .owns_region_handle_at(name, pos, target.entity_id)
                {
                    let is_assign_lhs = node.parent().is_some_and(|p| {
                        p.kind() == "assignment"
                            && p.child_by_field_name("left")
                                .is_some_and(|l| l.id() == node.id())
                    });
                    if !is_assign_lhs {
                        emit_reference_hits(node, source, target, name, true, scope, hits, seen);
                    }
                }
            }
            return;
        }
        _ => {}
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_delete_scan(child, source, target, scope, shadowed, hits, seen);
    }
}

fn match_entity_or_region_string<'a>(
    value: &str,
    target: &DeleteTarget<'a>,
) -> Option<(&'a str, bool)> {
    if !target.entity_id.is_empty()
        && (value == target.entity_id
            || value
                .strip_prefix(target.entity_id)
                .is_some_and(|rest| rest.starts_with(':') || rest.starts_with('.')))
    {
        return Some((target.entity_id, false));
    }
    for reg in target.region_ids {
        if !reg.is_empty()
            && (value == reg.as_str()
                || value
                    .strip_prefix(reg.as_str())
                    .is_some_and(|rest| rest.starts_with(':') || rest.starts_with('.')))
        {
            return Some((reg.as_str(), true));
        }
    }
    None
}

fn emit_reference_hits(
    match_node: Node<'_>,
    source: &str,
    target: &DeleteTarget<'_>,
    matched_token: &str,
    is_region_match: bool,
    scope: ScopeContext,
    hits: &mut Vec<DeleteReferenceHit>,
    seen: &mut HashSet<(DeleteReferenceSurface, usize, usize)>,
) {
    let stmt_node = enclosing_statement(match_node);
    let context_chain = collect_enclosing_callees(match_node, source);
    let primary_context = context_chain
        .first()
        .cloned()
        .unwrap_or_else(|| stmt_node.kind().to_string());

    let mut surfaces: Vec<DeleteReferenceSurface> =
        classify_surfaces_from_context(&context_chain, stmt_node, source);

    if is_region_match && !surfaces.contains(&DeleteReferenceSurface::RegionsAndHandleRefs) {
        surfaces.push(DeleteReferenceSurface::RegionsAndHandleRefs);
    }
    if scope.in_loop || scope.in_helper {
        if !surfaces.contains(&DeleteReferenceSurface::LoopsAndHelpers) {
            surfaces.push(DeleteReferenceSurface::LoopsAndHelpers);
        }
    }
    if surfaces.is_empty() {
        surfaces.push(DeleteReferenceSurface::RegionsAndHandleRefs);
    }

    let auto_removable =
        is_statement_auto_removable_cascade(stmt_node, &surfaces, scope, target, source);
    let removal_span = if auto_removable && !target.owned_stmt_ids.contains(&stmt_node.id()) {
        Some(expand_to_full_statement_line(
            source,
            stmt_node,
            target.line_index,
        ))
    } else {
        None
    };

    for surface in surfaces {
        record_hit(
            surface,
            stmt_node,
            source,
            &primary_context,
            matched_token,
            auto_removable,
            removal_span,
            hits,
            seen,
        );
    }
}

/// Returns true ONLY when a cross-reference statement can be safely deleted in full
/// as part of an explicit `confirmed_cascade: true` delete plan without leaving dangling
/// variables, broken control flow, or deleting unrelated entities' settings.
fn is_statement_auto_removable_cascade(
    stmt_node: Node<'_>,
    surfaces: &[DeleteReferenceSurface],
    scope: ScopeContext,
    target: &DeleteTarget<'_>,
    source: &str,
) -> bool {
    if target.owned_stmt_ids.contains(&stmt_node.id()) {
        return true;
    }
    if scope.in_loop || scope.in_helper || scope.in_branch {
        return false;
    }
    if surfaces.contains(&DeleteReferenceSurface::LoopsAndHelpers) {
        return false;
    }
    if !target.top_level_stmt_ids.contains(&stmt_node.id()) {
        return false;
    }
    if stmt_node.kind() != "expression_statement" {
        return false;
    }
    let Some(expr) = first_named_child(stmt_node) else {
        return false;
    };
    // Only standalone top-level declarative DSL calls (not assignments whose LHS variable
    // could be referenced downstream, and not arbitrary expressions/f-strings).
    if expr.kind() != "call" {
        return false;
    }
    let Some(func) = expr.child_by_field_name("function") else {
        return false;
    };
    let callee = compact_dotted_text(func, source);
    let leaf = callee.rsplit('.').next().unwrap_or("");
    // Never auto-delete an entire simulation stage (e.g. `study.stages.add_run(...)`,
    // `study.stages.add_relax(...)`, `fm.run(...)`) just because one argument references
    // the deleted entity.
    if is_stage_call(&callee, leaf) {
        return false;
    }
    // Guard against multi-entity containers inside the call:
    // - multi-entry dicts (`study.fdm(per_magnet={"film": ..., "other": ...})`)
    // - multi-entity lists/tuples/sets (`study.current_transport(domain=[fm.RegionRef("film"), fm.RegionRef("other")])`)
    // where deleting the full statement would silently delete unrelated entities' configuration.
    if call_contains_multi_entry_dict(expr, source)
        || call_contains_multi_entity_sequence(expr, target, source)
    {
        return false;
    }
    surfaces.iter().any(|s| {
        matches!(
            s,
            DeleteReferenceSurface::Couplings
                | DeleteReferenceSurface::Drives
                | DeleteReferenceSurface::Monitors
                | DeleteReferenceSurface::FrozenSpins
                | DeleteReferenceSurface::TransportAndSpin
                | DeleteReferenceSurface::AntennasAndLeads
                | DeleteReferenceSurface::PerMagnetMeshOrFdm
                | DeleteReferenceSurface::BoundariesAndMechanics
        )
    })
}

fn is_stage_call(callee: &str, leaf: &str) -> bool {
    callee.contains(".stages.")
        || matches!(
            leaf,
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
                | "relax"
                | "run"
                | "minimize"
                | "Relaxation"
                | "TimeEvolution"
                | "Minimization"
        )
}

fn call_contains_multi_entity_sequence(
    node: Node<'_>,
    target: &DeleteTarget<'_>,
    source: &str,
) -> bool {
    if matches!(node.kind(), "list" | "tuple" | "set") {
        let mut elem_count = 0usize;
        let mut has_target_elem = false;
        let mut has_non_target_elem = false;
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if child.kind() == "comment" {
                continue;
            }
            elem_count += 1;
            if subtree_references_target(child, target, source) {
                has_target_elem = true;
            } else {
                has_non_target_elem = true;
            }
        }
        if elem_count > 1 && has_target_elem && has_non_target_elem {
            return true;
        }
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if call_contains_multi_entity_sequence(child, target, source) {
            return true;
        }
    }
    false
}

fn subtree_references_target(node: Node<'_>, target: &DeleteTarget<'_>, source: &str) -> bool {
    match node.kind() {
        "attribute" => {
            return node
                .child_by_field_name("object")
                .is_some_and(|obj| subtree_references_target(obj, target, source));
        }
        "keyword_argument" => {
            return node
                .child_by_field_name("value")
                .is_some_and(|val| subtree_references_target(val, target, source));
        }
        "string" | "concatenated_string" => {
            if let Some(s) = parse_python_string_node(node, source) {
                if match_entity_or_region_string(&s, target).is_some() {
                    return true;
                }
            }
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if subtree_references_target(child, target, source) {
                    return true;
                }
            }
            return false;
        }
        "identifier" => {
            let name = node_text(node, source);
            let pos = node.start_byte();
            return target
                .timeline
                .owns_entity_handle_at(name, pos, target.entity_id)
                || target
                    .timeline
                    .owns_region_handle_at(name, pos, target.entity_id);
        }
        _ => {}
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if subtree_references_target(child, target, source) {
            return true;
        }
    }
    false
}

fn call_contains_multi_entry_dict(node: Node<'_>, source: &str) -> bool {
    if node.kind() == "dictionary" {
        let mut pair_count = 0usize;
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if child.kind() == "pair" || child.kind() == "dictionary_splat" {
                pair_count += 1;
                if pair_count > 1 {
                    return true;
                }
            }
        }
        return false;
    }
    let _ = source;
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if call_contains_multi_entry_dict(child, source) {
            return true;
        }
    }
    false
}

fn classify_surfaces_from_context(
    callees: &[String],
    stmt_node: Node<'_>,
    source: &str,
) -> Vec<DeleteReferenceSurface> {
    let mut out = Vec::new();
    let stmt_lower = node_text(stmt_node, source).to_ascii_lowercase();
    let mut joined = callees
        .iter()
        .map(|c| c.to_ascii_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    joined.push(' ');
    joined.push_str(&stmt_lower);

    let mut add = |s: DeleteReferenceSurface| {
        if !out.contains(&s) {
            out.push(s);
        }
    };

    // 1. Couplings
    if joined.contains("coupl")
        || joined.contains("rkky")
        || joined.contains("interlayer")
        || joined.contains("exchange_bias")
        || joined.contains("exchangebias")
        || joined.contains("tunnel_barrier")
        || joined.contains("tunnelbarrier")
        || joined.contains("interfacial_anisotropy")
        || joined.contains("interfacialanisotropy")
        || joined.contains("external_circuit")
        || joined.contains("externalcircuit")
    {
        add(DeleteReferenceSurface::Couplings);
    }

    // 2. Drives
    if joined.contains("field_drive")
        || joined.contains("current_drive")
        || joined.contains("acoustic_drive")
        || joined.contains("currentsourcedrive")
        || joined.contains("driveactivation")
        || joined.contains("add_drive")
        || callees.iter().any(|c| c.to_ascii_lowercase().contains("drive"))
    {
        add(DeleteReferenceSurface::Drives);
    }

    // 3. Monitors
    if joined.contains("monitor")
        || joined.contains("fieldtarget")
        || joined.contains("field_sampling_domain")
        || joined.contains("probe")
        || joined.contains("tableadd")
        || joined.contains("planar_")
    {
        add(DeleteReferenceSurface::Monitors);
    }

    // 4. FrozenSpins
    if joined.contains("frozen_spins")
        || joined.contains("freeze_spins")
        || joined.contains("frozenspins")
    {
        add(DeleteReferenceSurface::FrozenSpins);
    }

    // 5. Charge / spin transport & spin torques
    if joined.contains("current_transport")
        || joined.contains("spin_transport")
        || joined.contains("spin_torque")
        || joined.contains("spin_interface")
        || joined.contains("chargetransport")
        || joined.contains("spindriftdiffusion")
        || joined.contains("driftdiffusionspintorque")
        || joined.contains("mixingconductance")
        || joined.contains("oersted")
        || joined.contains("voltageelectrode")
        || joined.contains("normalcurrentelectrode")
        || joined.contains("spinmemoryloss")
    {
        add(DeleteReferenceSurface::TransportAndSpin);
    }

    // 6. Antennas, port modes & external leads
    if joined.contains("antenna")
        || joined.contains("port_mode")
        || joined.contains("portmode")
        || joined.contains("terminalleadextension")
        || joined.contains("externallead")
        || joined.contains("cpw")
    {
        add(DeleteReferenceSurface::AntennasAndLeads);
    }

    // 7. Per-magnet FDM / mesh / size fields
    if joined.contains("per_magnet")
        || joined.contains("object_core_relaxation")
        || joined.contains("size_field")
        || joined.contains("local_rule")
        || callees.iter().any(|c| {
            let lower = c.to_ascii_lowercase();
            lower.ends_with(".fdm") || lower.ends_with(".mesh") || lower == "fdm"
        })
    {
        add(DeleteReferenceSurface::PerMagnetMeshOrFdm);
    }

    // 8. Absorbing boundaries, mechanics, magnetoelasticity, & inter-stage references
    if joined.contains("absorbing")
        || joined.contains("elastic")
        || joined.contains("magnetoelastic")
        || joined.contains("mechanical")
        || joined.contains(".stages.")
        || callees.iter().any(|c| c.contains("add_relax") || c.contains("add_run") || c.contains("add_minimize"))
    {
        add(DeleteReferenceSurface::BoundariesAndMechanics);
    }

    // 9. Explicit RegionRef / SurfaceRef / SurfaceSelector
    if joined.contains("regionref")
        || joined.contains("surfaceref")
        || joined.contains("surfaceselector")
    {
        add(DeleteReferenceSurface::RegionsAndHandleRefs);
    }

    out
}

#[allow(clippy::too_many_arguments)]
fn record_hit(
    surface: DeleteReferenceSurface,
    stmt_node: Node<'_>,
    source: &str,
    callee_or_context: &str,
    matched_token: &str,
    auto_removable: bool,
    removal_span: Option<ByteRange>,
    hits: &mut Vec<DeleteReferenceHit>,
    seen: &mut HashSet<(DeleteReferenceSurface, usize, usize)>,
) {
    let span = ByteRange::new(stmt_node.start_byte(), stmt_node.end_byte());
    if !seen.insert((surface, span.start, span.end)) {
        return;
    }
    let raw = node_text(stmt_node, source);
    let snippet = single_line_snippet(raw, 96);
    hits.push(DeleteReferenceHit {
        surface,
        span,
        start: LineCol::from_point(stmt_node.start_position()),
        end: LineCol::from_point(stmt_node.end_position()),
        callee_or_context: callee_or_context.to_string(),
        matched_token: matched_token.to_string(),
        snippet,
        blocks_auto_delete: true,
        auto_removable,
        removal_span,
    });
}

fn enclosing_statement(mut node: Node<'_>) -> Node<'_> {
    let mut best = node;
    while let Some(parent) = node.parent() {
        match parent.kind() {
            "expression_statement"
            | "return_statement"
            | "for_statement"
            | "while_statement"
            | "if_statement"
            | "with_statement" => {
                best = parent;
                if parent.kind() == "expression_statement" || parent.kind() == "return_statement" {
                    return best;
                }
            }
            "module" => break,
            _ => {}
        }
        node = parent;
    }
    best
}

fn collect_enclosing_callees(mut node: Node<'_>, source: &str) -> Vec<String> {
    let mut out = Vec::new();
    while let Some(parent) = node.parent() {
        if parent.kind() == "call" {
            if let Some(func) = parent.child_by_field_name("function") {
                out.push(compact_dotted_text(func, source));
            }
        } else if parent.kind() == "assignment" {
            if let Some(lhs) = parent.child_by_field_name("left") {
                if lhs.kind() == "attribute" {
                    out.push(compact_dotted_text(lhs, source));
                }
            }
        }
        node = parent;
    }
    out
}

fn root_receiver_ident<'a>(mut node: Node<'_>, source: &'a str) -> Option<&'a str> {
    while node.kind() == "attribute" {
        node = node.child_by_field_name("object")?;
    }
    (node.kind() == "identifier").then(|| node_text(node, source))
}

fn expand_to_full_statement_line(
    source: &str,
    stmt: Node<'_>,
    line_index: &LineIndex,
) -> ByteRange {
    let start_line = stmt.start_position().row + 1;
    let line_start = line_index.line_content_range(start_line, source).start;
    let bytes = source.as_bytes();
    let mut end = stmt.end_byte();

    // Check if another statement precedes this one on the same line (`other ; stmt`).
    let prefix = &source[line_start..stmt.start_byte()];
    if !prefix.trim().is_empty() {
        let mut start = stmt.start_byte();
        while start > line_start && matches!(bytes[start - 1], b' ' | b'\t') {
            start -= 1;
        }
        if start > line_start && bytes[start - 1] == b';' {
            start -= 1;
            while start > line_start && matches!(bytes[start - 1], b' ' | b'\t') {
                start -= 1;
            }
        }
        return ByteRange::new(start, end);
    }

    // Only consume trailing newline if no other statement follows on the same line (`stmt ; other`).
    let mut scan = end;
    while scan < bytes.len() && matches!(bytes[scan], b' ' | b'\t') {
        scan += 1;
    }
    if scan < bytes.len() && bytes[scan] == b';' {
        scan += 1;
        while scan < bytes.len() && matches!(bytes[scan], b' ' | b'\t') {
            scan += 1;
        }
        return ByteRange::new(stmt.start_byte(), scan);
    }

    // Consume optional trailing inline comment and line ending.
    while end < bytes.len() && bytes[end] != b'\n' {
        end += 1;
    }
    if end < bytes.len() && bytes[end] == b'\n' {
        end += 1;
    }
    ByteRange::new(line_start, end)
}

pub(crate) fn merge_and_normalize_owned_spans(
    source: &str,
    mut spans: Vec<ByteRange>,
    line_index: &LineIndex,
) -> Vec<ByteRange> {
    if spans.is_empty() {
        return spans;
    }
    spans.sort_by_key(|r| (r.start, r.end));

    // Step 1: Merge strictly overlapping spans or touching spans on the exact same line
    // (such as multiple owned statements sharing a `;`-separated line). Separate full-line
    // statements remain distinct so callers can inspect individual statement spans.
    let mut merged: Vec<ByteRange> = Vec::with_capacity(spans.len());
    for span in spans {
        if let Some(last) = merged.last_mut() {
            let overlaps = span.start < last.end;
            let same_line_touching = span.start == last.end
                && !source[last.start..last.end].ends_with('\n')
                && line_index.line_col(last.start).line == line_index.line_col(span.start).line;
            if overlaps || same_line_touching {
                last.end = last.end.max(span.end);
                continue;
            }
        }
        merged.push(span);
    }

    // Step 2: Normalize partial-line merged spans on `;`-separated lines.
    let bytes = source.as_bytes();
    for span in &mut merged {
        if span.is_empty() || source[span.start..span.end].ends_with('\n') {
            continue;
        }
        let start_line = line_index.line_col(span.start).line;
        let end_line = line_index.line_col(span.end.saturating_sub(1)).line;
        let line_start = line_index.line_content_range(start_line, source).start;
        let line_content_end = line_index.line_content_range(end_line, source).end;

        let prefix = &source[line_start..span.start];
        if !prefix.trim().is_empty() {
            continue;
        }

        let suffix = &source[span.end..line_content_end];
        let suffix_trimmed = suffix.trim_start_matches([' ', '\t']);
        if suffix_trimmed.is_empty() || suffix_trimmed.starts_with('#') {
            let mut full_end = line_content_end;
            while full_end < bytes.len() && bytes[full_end] != b'\n' {
                full_end += 1;
            }
            if full_end < bytes.len() && bytes[full_end] == b'\n' {
                full_end += 1;
            }
            span.start = line_start;
            span.end = full_end;
        } else if let Some(after_semi) = suffix_trimmed.strip_prefix(';') {
            let after_semi_trimmed = after_semi.trim_start_matches([' ', '\t']);
            if after_semi_trimmed.is_empty() || after_semi_trimmed.starts_with('#') {
                let mut full_end = line_content_end;
                while full_end < bytes.len() && bytes[full_end] != b'\n' {
                    full_end += 1;
                }
                if full_end < bytes.len() && bytes[full_end] == b'\n' {
                    full_end += 1;
                }
                span.start = line_start;
                span.end = full_end;
            } else {
                // Another unowned statement follows on the same line: consume `;` + spaces,
                // keeping leading indentation at `span.start`.
                let mut scan = span.end;
                while scan < line_content_end && matches!(bytes[scan], b' ' | b'\t') {
                    scan += 1;
                }
                if scan < line_content_end && bytes[scan] == b';' {
                    scan += 1;
                    while scan < line_content_end && matches!(bytes[scan], b' ' | b'\t') {
                        scan += 1;
                    }
                    span.end = scan;
                }
            }
        }
    }

    // Step 3: Final safety merge if Step 2 expansion caused any spans to overlap.
    let mut final_spans: Vec<ByteRange> = Vec::with_capacity(merged.len());
    for span in merged {
        if let Some(last) = final_spans.last_mut() {
            if span.start < last.end {
                last.end = last.end.max(span.end);
                continue;
            }
        }
        final_spans.push(span);
    }
    final_spans
}

fn collect_param_idents(params: Node<'_>, source: &str, out: &mut HashSet<String>) {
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
                    if let Some(id) = found {
                        out.insert(node_text(id, source).to_string());
                    }
                }
            }
            _ => {}
        }
    }
}

fn single_line_snippet(raw: &str, max_chars: usize) -> String {
    let compact: String = raw
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    let trimmed = compact.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let prefix: String = trimmed.chars().take(max_chars).collect();
        format!("{prefix}...")
    }
}
