//! Format-preserving surgical `TextEdit` engine, Option-A custom-code protection,
//! alias-pair & `**kwargs` guards, `.translate()` chain editing, and `rebase_check`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tree_sitter::Node;

use crate::analyze::{collect_cst_with_index, parse_python, LineIndex};
use crate::anchors::{format_fragment_at_anchor, try_resolve_insertion_anchor};
use crate::format::{
    format_clean_float, format_plain_value, format_scaled_factor, format_value_preserving_style,
};
use crate::option_a::{
    classify_expression, compact_dotted_text, extract_numeric_literal, node_text,
    resolve_unit_factor, unwrap_parens, ScopeContext, SymbolTable,
};
use crate::safe_delete::{
    merge_and_normalize_owned_spans, scan_delete_references, DeleteImpactPreview,
};
use crate::schema::DslSchema;
use crate::{ByteRange, DetectedStyle, EditabilityClass, ScriptEntityBinding, ScriptSurface};

/// Vacuum magnetic permeability `μ₀ = 4π × 10⁻⁷ H/m` matching `fullmag.world._MU_0`
/// for exact `tolT` [T] <-> `tolA` [A/m] tolerance alias conversions.
pub const MU0_SI: f64 = 4.0 * std::f64::consts::PI * 1e-7;

/// One byte-exact replacement in the script source (`[byte_start, byte_end)`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct TextEdit {
    pub byte_start: usize,
    pub byte_end: usize,
    pub replacement: String,
}

impl TextEdit {
    pub fn new(byte_start: usize, byte_end: usize, replacement: impl Into<String>) -> Self {
        Self {
            byte_start,
            byte_end,
            replacement: replacement.into(),
        }
    }

    pub const fn range(&self) -> ByteRange {
        ByteRange::new(self.byte_start, self.byte_end)
    }
}

/// Execution mode for [`compute_surgical_patch`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum PatchMode {
    #[default]
    Preview,
    RebaseCheck,
}

/// Strategy when an edit targets an Option-A `SingleConstRef` binding (`MS_PY = 800e3`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ConstEditStrategy {
    /// Leave protected (`UnpatchableItem`) until the user picks definition vs local override.
    #[default]
    Protect,
    /// Edit the constant definition's value expression (`MS_PY = 800e3` -> `MS_PY = 900e3`).
    EditDefinition,
    /// Replace only this local call/assignment site, leaving the constant definition intact.
    OverrideLocally,
}

/// One structured authoring mutation to translate into lossless [`TextEdit`]s.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ScenePatchOp {
    /// Surgically update a bound scalar, string, boolean, unit-scaled literal,
    /// or polymorphic vector value in place.
    UpdateValue {
        scope: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entity_id: Option<String>,
        field_path: String,
        value: serde_json::Value,
        #[serde(default)]
        const_strategy: ConstEditStrategy,
        #[serde(default)]
        force_override: bool,
    },
    /// Set, update, alias-switch, or insert a keyword argument on a bound call.
    SetKwarg {
        scope: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entity_id: Option<String>,
        field_path: String,
        param_name: String,
        value: serde_json::Value,
        /// When true and a counterpart alias exists (`dt` vs `fix_dt`, `tolA` vs `tolT`,
        /// `hmax` vs `maximum_element_size`), replace the counterpart alias with `param_name`.
        #[serde(default)]
        switch_alias: bool,
        #[serde(default)]
        const_strategy: ConstEditStrategy,
        #[serde(default)]
        force_override: bool,
    },
    /// Remove an optional keyword argument from a bound call.
    RemoveKwarg {
        scope: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entity_id: Option<String>,
        field_path: String,
        param_name: String,
    },
    /// Wrap, update, or unwrap `.translate((dx, dy, dz))` on a bound geometry expression.
    SetTranslation {
        scope: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entity_id: Option<String>,
        field_path: String,
        translation_m: [f64; 3],
    },
    /// Insert a new domain entity rendered by [`DomainFragmentProvider`] at a CST anchor.
    InsertEntity {
        domain: String,
        payload: serde_json::Value,
    },
    /// Delete an entity's owned statements after running the 10-surface cross-reference scan.
    DeleteEntity {
        entity_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handle_var: Option<String>,
        #[serde(default)]
        region_ids: Vec<String>,
        #[serde(default)]
        confirmed_cascade: bool,
    },
}

/// Details of an operation blocked by Option-A protection, `**kwargs`, or missing binding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct UnpatchableItem {
    pub op_index: usize,
    pub scope: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_id: Option<String>,
    pub field_path: String,
    pub reason: String,
    pub editability: EditabilityClass,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<ByteRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
}

/// Collision or post-patch syntax failure reported by `PatchMode::RebaseCheck`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct RebaseConflict {
    pub op_index: usize,
    pub edit_span: ByteRange,
    pub edited_span: ByteRange,
    pub reason: String,
}

/// Output of [`compute_surgical_patch`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct SurgicalPatchResult {
    pub edits: Vec<TextEdit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patched_source: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unpatchable: Vec<UnpatchableItem>,
    pub rebase_safe: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rebase_conflicts: Vec<RebaseConflict>,
    pub applied_ops: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_preview: Option<DeleteImpactPreview>,
}

/// Bridge into Plan B's `fullmag.runtime.script_builder.render.render_domain_fragment`
/// (`helper.py render-domain-fragment`) for inserting 100% of Fullmag domains.
pub trait DomainFragmentProvider {
    fn render_fragment(
        &self,
        domain: &str,
        payload: &Value,
        surface: ScriptSurface,
        style: &DetectedStyle,
    ) -> Result<String, String>;
}

/// Convenience provider used when only in-place edits are expected.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopFragmentProvider;

impl DomainFragmentProvider for NoopFragmentProvider {
    fn render_fragment(
        &self,
        domain: &str,
        _payload: &Value,
        _surface: ScriptSurface,
        _style: &DetectedStyle,
    ) -> Result<String, String> {
        Err(format!(
            "no DomainFragmentProvider configured for domain `{domain}`"
        ))
    }
}

/// Applies non-overlapping UTF-8-safe [`TextEdit`]s to `source` in descending byte order.
pub fn apply_text_edits(source: &str, edits: &[TextEdit]) -> Result<String, String> {
    if edits.is_empty() {
        return Ok(source.to_string());
    }

    for (idx, edit) in edits.iter().enumerate() {
        if edit.byte_start > edit.byte_end || edit.byte_end > source.len() {
            return Err(format!(
                "edit #{idx} range [{}..{}) out of bounds for source len {}",
                edit.byte_start,
                edit.byte_end,
                source.len()
            ));
        }
        if !source.is_char_boundary(edit.byte_start) || !source.is_char_boundary(edit.byte_end) {
            return Err(format!(
                "edit #{idx} range [{}..{}) does not lie on UTF-8 char boundaries",
                edit.byte_start, edit.byte_end
            ));
        }
    }

    // Sort ascending to verify strict non-overlap.
    let mut sorted: Vec<&TextEdit> = edits.iter().collect();
    sorted.sort_by_key(|e| (e.byte_start, e.byte_end));

    for pair in sorted.windows(2) {
        let prev = pair[0];
        let next = pair[1];
        if prev.byte_end > next.byte_start
            || (prev.byte_start == prev.byte_end
                && next.byte_start == next.byte_end
                && prev.byte_start == next.byte_start)
        {
            return Err(format!(
                "overlapping text edits: [{}..{}) and [{}..{})",
                prev.byte_start, prev.byte_end, next.byte_start, next.byte_end
            ));
        }
    }

    // Apply in strictly descending byte order so earlier byte offsets remain exact.
    let mut output = source.to_string();
    for edit in sorted.into_iter().rev() {
        output.replace_range(edit.byte_start..edit.byte_end, &edit.replacement);
    }
    Ok(output)
}

/// Computes format-preserving surgical [`TextEdit`]s for `ops` against `source` and `bindings`.
pub fn compute_surgical_patch(
    source: &str,
    ops: &[ScenePatchOp],
    bindings: &[ScriptEntityBinding],
    mode: PatchMode,
    edited_ranges: &[ByteRange],
    fragments: &dyn DomainFragmentProvider,
) -> SurgicalPatchResult {
    compute_surgical_patch_with_schema(
        source,
        ops,
        bindings,
        mode,
        edited_ranges,
        fragments,
        &DslSchema::default(),
    )
}

/// Schema-aware variant of [`compute_surgical_patch`] enabling full `DslSchema` alias-pair lookup.
pub fn compute_surgical_patch_with_schema(
    source: &str,
    ops: &[ScenePatchOp],
    bindings: &[ScriptEntityBinding],
    mode: PatchMode,
    edited_ranges: &[ByteRange],
    fragments: &dyn DomainFragmentProvider,
    schema: &DslSchema,
) -> SurgicalPatchResult {
    let bom_offset = if source.starts_with('\u{feff}') { 3 } else { 0 };
    let parse_src = &source[bom_offset..];
    let line_index = LineIndex::new(parse_src);

    let Some(tree) = parse_python(parse_src) else {
        return SurgicalPatchResult {
            edits: Vec::new(),
            patched_source: None,
            unpatchable: vec![UnpatchableItem {
                op_index: 0,
                scope: "base".into(),
                entity_id: None,
                field_path: String::new(),
                reason: "Failed to parse Python CST".into(),
                editability: EditabilityClass::Unmapped,
                span: None,
                line: None,
            }],
            rebase_safe: false,
            rebase_conflicts: Vec::new(),
            applied_ops: 0,
            delete_preview: None,
        };
    };

    let mut collected = collect_cst_with_index(&tree, parse_src, &line_index);
    collected.style.has_bom = bom_offset > 0;
    let has_syntax_errors = !collected.diagnostics.is_empty() || tree.root_node().has_error();
    let style = &collected.style;
    let surface = collected.surface;
    let root = tree.root_node();

    let mut tagged_edits: Vec<(usize, TextEdit)> = Vec::new();
    let mut unpatchable: Vec<UnpatchableItem> = Vec::new();
    let mut rebase_conflicts: Vec<RebaseConflict> = Vec::new();
    let mut applied_ops = 0usize;
    let mut delete_preview: Option<DeleteImpactPreview> = None;

    let ctx = PatchCtx {
        source,
        parse_src,
        bom_offset,
        root,
        line_index: &line_index,
        style,
        schema,
        symbols: &collected.symbols,
    };

    for (op_index, op) in ops.iter().enumerate() {
        match op {
            ScenePatchOp::UpdateValue {
                scope,
                entity_id,
                field_path,
                value,
                const_strategy,
                force_override,
            } => {
                let binding = match resolve_binding_for_patch(
                    bindings,
                    scope,
                    entity_id.as_deref(),
                    field_path,
                ) {
                    Ok(b) => b,
                    Err(BindingLookupError::NotFound) => {
                        unpatchable.push(UnpatchableItem {
                            op_index,
                            scope: scope.clone(),
                            entity_id: entity_id.clone(),
                            field_path: field_path.clone(),
                            reason: format!(
                                "No binding found for `{field_path}` in scope `{scope}`"
                            ),
                            editability: EditabilityClass::Unmapped,
                            span: None,
                            line: None,
                        });
                        continue;
                    }
                    Err(BindingLookupError::Ambiguous { count, first_span }) => {
                        let line = first_span.map(|s| {
                            line_index
                                .line_col(s.start.saturating_sub(bom_offset))
                                .line
                        });
                        unpatchable.push(UnpatchableItem {
                            op_index,
                            scope: scope.clone(),
                            entity_id: entity_id.clone(),
                            field_path: field_path.clone(),
                            reason: format!(
                                "Ambiguous target: {count} assignments bind `{field_path}` without runtime_trace disambiguation; edit script directly or apply to confirm effective write"
                            ),
                            editability: EditabilityClass::Unmapped,
                            span: first_span,
                            line,
                        });
                        continue;
                    }
                };
                if let Err(drift_reason) =
                    verify_binding_identity_in_current_cst(&ctx, binding, BindingOpKind::UpdateValue)
                {
                    let line = Some(
                        line_index
                            .line_col(binding.span.start.saturating_sub(bom_offset))
                            .line,
                    );
                    rebase_conflicts.push(RebaseConflict {
                        op_index,
                        edit_span: binding.value_span,
                        edited_span: binding.span,
                        reason: drift_reason.clone(),
                    });
                    unpatchable.push(UnpatchableItem {
                        op_index,
                        scope: scope.clone(),
                        entity_id: entity_id.clone(),
                        field_path: field_path.clone(),
                        reason: drift_reason,
                        editability: EditabilityClass::Unmapped,
                        span: Some(binding.span),
                        line,
                    });
                    continue;
                }
                match patch_update_value(
                    &ctx,
                    binding,
                    value,
                    *const_strategy,
                    *force_override,
                ) {
                    Ok(edits) => {
                        for edit in edits {
                            tagged_edits.push((op_index, edit));
                        }
                        applied_ops += 1;
                    }
                    Err((reason, editability, span)) => {
                        let line = span.map(|s| {
                            line_index
                                .line_col(s.start.saturating_sub(bom_offset))
                                .line
                        });
                        unpatchable.push(UnpatchableItem {
                            op_index,
                            scope: scope.clone(),
                            entity_id: entity_id.clone(),
                            field_path: field_path.clone(),
                            reason,
                            editability,
                            span,
                            line,
                        });
                    }
                }
            }

            ScenePatchOp::SetKwarg {
                scope,
                entity_id,
                field_path,
                param_name,
                value,
                switch_alias,
                const_strategy,
                force_override,
            } => {
                let binding = match resolve_binding_for_patch(
                    bindings,
                    scope,
                    entity_id.as_deref(),
                    field_path,
                ) {
                    Ok(b) => b,
                    Err(BindingLookupError::NotFound) => {
                        unpatchable.push(UnpatchableItem {
                            op_index,
                            scope: scope.clone(),
                            entity_id: entity_id.clone(),
                            field_path: field_path.clone(),
                            reason: format!("No call binding found for `{field_path}`"),
                            editability: EditabilityClass::Unmapped,
                            span: None,
                            line: None,
                        });
                        continue;
                    }
                    Err(BindingLookupError::Ambiguous { count, first_span }) => {
                        let line = first_span.map(|s| {
                            line_index
                                .line_col(s.start.saturating_sub(bom_offset))
                                .line
                        });
                        unpatchable.push(UnpatchableItem {
                            op_index,
                            scope: scope.clone(),
                            entity_id: entity_id.clone(),
                            field_path: field_path.clone(),
                            reason: format!(
                                "Ambiguous call target: {count} bindings match `{field_path}` without runtime_trace disambiguation"
                            ),
                            editability: EditabilityClass::Unmapped,
                            span: first_span,
                            line,
                        });
                        continue;
                    }
                };
                if let Err(drift_reason) =
                    verify_binding_identity_in_current_cst(&ctx, binding, BindingOpKind::CallKwarg)
                {
                    let line = Some(
                        line_index
                            .line_col(binding.span.start.saturating_sub(bom_offset))
                            .line,
                    );
                    rebase_conflicts.push(RebaseConflict {
                        op_index,
                        edit_span: binding.span,
                        edited_span: binding.span,
                        reason: drift_reason.clone(),
                    });
                    unpatchable.push(UnpatchableItem {
                        op_index,
                        scope: scope.clone(),
                        entity_id: entity_id.clone(),
                        field_path: field_path.clone(),
                        reason: drift_reason,
                        editability: EditabilityClass::Unmapped,
                        span: Some(binding.span),
                        line,
                    });
                    continue;
                }
                match patch_set_kwarg(
                    &ctx,
                    binding,
                    param_name,
                    value,
                    *switch_alias,
                    *const_strategy,
                    *force_override,
                ) {
                    Ok(edits) => {
                        for edit in edits {
                            tagged_edits.push((op_index, edit));
                        }
                        applied_ops += 1;
                    }
                    Err((reason, editability, span)) => {
                        let line = span.map(|s| {
                            line_index
                                .line_col(s.start.saturating_sub(bom_offset))
                                .line
                        });
                        unpatchable.push(UnpatchableItem {
                            op_index,
                            scope: scope.clone(),
                            entity_id: entity_id.clone(),
                            field_path: field_path.clone(),
                            reason,
                            editability,
                            span,
                            line,
                        });
                    }
                }
            }

            ScenePatchOp::RemoveKwarg {
                scope,
                entity_id,
                field_path,
                param_name,
            } => {
                let binding = match resolve_binding_for_patch(
                    bindings,
                    scope,
                    entity_id.as_deref(),
                    field_path,
                ) {
                    Ok(b) => b,
                    Err(BindingLookupError::NotFound) => {
                        unpatchable.push(UnpatchableItem {
                            op_index,
                            scope: scope.clone(),
                            entity_id: entity_id.clone(),
                            field_path: field_path.clone(),
                            reason: format!("No call binding found for `{field_path}`"),
                            editability: EditabilityClass::Unmapped,
                            span: None,
                            line: None,
                        });
                        continue;
                    }
                    Err(BindingLookupError::Ambiguous { count, first_span }) => {
                        let line = first_span.map(|s| {
                            line_index
                                .line_col(s.start.saturating_sub(bom_offset))
                                .line
                        });
                        unpatchable.push(UnpatchableItem {
                            op_index,
                            scope: scope.clone(),
                            entity_id: entity_id.clone(),
                            field_path: field_path.clone(),
                            reason: format!(
                                "Ambiguous call target: {count} bindings match `{field_path}` without runtime_trace disambiguation"
                            ),
                            editability: EditabilityClass::Unmapped,
                            span: first_span,
                            line,
                        });
                        continue;
                    }
                };
                if let Err(drift_reason) =
                    verify_binding_identity_in_current_cst(&ctx, binding, BindingOpKind::CallKwarg)
                {
                    let line = Some(
                        line_index
                            .line_col(binding.span.start.saturating_sub(bom_offset))
                            .line,
                    );
                    rebase_conflicts.push(RebaseConflict {
                        op_index,
                        edit_span: binding.span,
                        edited_span: binding.span,
                        reason: drift_reason.clone(),
                    });
                    unpatchable.push(UnpatchableItem {
                        op_index,
                        scope: scope.clone(),
                        entity_id: entity_id.clone(),
                        field_path: field_path.clone(),
                        reason: drift_reason,
                        editability: EditabilityClass::Unmapped,
                        span: Some(binding.span),
                        line,
                    });
                    continue;
                }
                match patch_remove_kwarg(&ctx, binding, param_name) {
                    Ok(edits) => {
                        for edit in edits {
                            tagged_edits.push((op_index, edit));
                        }
                        applied_ops += 1;
                    }
                    Err((reason, editability, span)) => {
                        let line = span.map(|s| {
                            line_index
                                .line_col(s.start.saturating_sub(bom_offset))
                                .line
                        });
                        unpatchable.push(UnpatchableItem {
                            op_index,
                            scope: scope.clone(),
                            entity_id: entity_id.clone(),
                            field_path: field_path.clone(),
                            reason,
                            editability,
                            span,
                            line,
                        });
                    }
                }
            }

            ScenePatchOp::SetTranslation {
                scope,
                entity_id,
                field_path,
                translation_m,
            } => {
                if !translation_m.iter().all(|v| v.is_finite()) {
                    unpatchable.push(UnpatchableItem {
                        op_index,
                        scope: scope.clone(),
                        entity_id: entity_id.clone(),
                        field_path: field_path.clone(),
                        reason: "Non-finite translation component".into(),
                        editability: EditabilityClass::ComplexExpr,
                        span: None,
                        line: None,
                    });
                    continue;
                }
                let binding = match resolve_binding_for_patch(
                    bindings,
                    scope,
                    entity_id.as_deref(),
                    field_path,
                ) {
                    Ok(b) => b,
                    Err(BindingLookupError::NotFound) => {
                        unpatchable.push(UnpatchableItem {
                            op_index,
                            scope: scope.clone(),
                            entity_id: entity_id.clone(),
                            field_path: field_path.clone(),
                            reason: format!("No geometry binding found for `{field_path}`"),
                            editability: EditabilityClass::Unmapped,
                            span: None,
                            line: None,
                        });
                        continue;
                    }
                    Err(BindingLookupError::Ambiguous { count, first_span }) => {
                        let line = first_span.map(|s| {
                            line_index
                                .line_col(s.start.saturating_sub(bom_offset))
                                .line
                        });
                        unpatchable.push(UnpatchableItem {
                            op_index,
                            scope: scope.clone(),
                            entity_id: entity_id.clone(),
                            field_path: field_path.clone(),
                            reason: format!(
                                "Ambiguous geometry target: {count} bindings match `{field_path}` without runtime_trace disambiguation"
                            ),
                            editability: EditabilityClass::Unmapped,
                            span: first_span,
                            line,
                        });
                        continue;
                    }
                };
                if let Err(drift_reason) = verify_binding_identity_in_current_cst(
                    &ctx,
                    binding,
                    BindingOpKind::Translation,
                ) {
                    let line = Some(
                        line_index
                            .line_col(binding.span.start.saturating_sub(bom_offset))
                            .line,
                    );
                    rebase_conflicts.push(RebaseConflict {
                        op_index,
                        edit_span: binding.value_span,
                        edited_span: binding.span,
                        reason: drift_reason.clone(),
                    });
                    unpatchable.push(UnpatchableItem {
                        op_index,
                        scope: scope.clone(),
                        entity_id: entity_id.clone(),
                        field_path: field_path.clone(),
                        reason: drift_reason,
                        editability: EditabilityClass::Unmapped,
                        span: Some(binding.span),
                        line,
                    });
                    continue;
                }
                match patch_set_translation(&ctx, binding, *translation_m) {
                    Ok(edits) => {
                        for edit in edits {
                            tagged_edits.push((op_index, edit));
                        }
                        applied_ops += 1;
                    }
                    Err((reason, editability, span)) => {
                        let line = span.map(|s| {
                            line_index
                                .line_col(s.start.saturating_sub(bom_offset))
                                .line
                        });
                        unpatchable.push(UnpatchableItem {
                            op_index,
                            scope: scope.clone(),
                            entity_id: entity_id.clone(),
                            field_path: field_path.clone(),
                            reason,
                            editability,
                            span,
                            line,
                        });
                    }
                }
            }

            ScenePatchOp::InsertEntity { domain, payload } => {
                let anchor = match try_resolve_insertion_anchor(source, domain, surface, style) {
                    Ok(anchor) => anchor,
                    Err(reason) => {
                        unpatchable.push(UnpatchableItem {
                            op_index,
                            scope: "base".into(),
                            entity_id: None,
                            field_path: domain.clone(),
                            reason,
                            editability: EditabilityClass::ComplexExpr,
                            span: None,
                            line: None,
                        });
                        continue;
                    }
                };
                match fragments.render_fragment(domain, payload, surface, style) {
                    Ok(fragment) => {
                        let formatted = format_fragment_at_anchor(&fragment, &anchor, style);
                        if !formatted.is_empty() {
                            tagged_edits.push((
                                op_index,
                                TextEdit::new(anchor.byte_offset, anchor.byte_offset, formatted),
                            ));
                        }
                        applied_ops += 1;
                    }
                    Err(err) => {
                        unpatchable.push(UnpatchableItem {
                            op_index,
                            scope: "base".into(),
                            entity_id: None,
                            field_path: domain.clone(),
                            reason: format!("Fragment rendering failed for `{domain}`: {err}"),
                            editability: EditabilityClass::Unmapped,
                            span: None,
                            line: None,
                        });
                    }
                }
            }

            ScenePatchOp::DeleteEntity {
                entity_id,
                handle_var,
                region_ids,
                confirmed_cascade,
            } => {
                let preview =
                    scan_delete_references(source, entity_id, handle_var.as_deref(), region_ids);
                if preview.owned_statement_spans.is_empty() {
                    unpatchable.push(UnpatchableItem {
                        op_index,
                        scope: "base".into(),
                        entity_id: Some(entity_id.clone()),
                        field_path: "delete".into(),
                        reason: format!("No owned statements found for entity `{entity_id}`"),
                        editability: EditabilityClass::Unmapped,
                        span: None,
                        line: None,
                    });
                    delete_preview = Some(preview);
                    continue;
                }
                if !preview.safe_to_delete_without_cascade && !*confirmed_cascade {
                    unpatchable.push(UnpatchableItem {
                        op_index,
                        scope: "base".into(),
                        entity_id: Some(entity_id.clone()),
                        field_path: "delete".into(),
                        reason: format!(
                            "Entity `{entity_id}` has {} cross-reference(s) across {} surface(s); explicit confirmation required",
                            preview.references.len(),
                            preview.impacted_surfaces.len()
                        ),
                        editability: EditabilityClass::ComplexExpr,
                        span: preview.owned_statement_spans.first().copied(),
                        line: preview.owned_statement_spans.first().map(|s| {
                            line_index
                                .line_col(s.start.saturating_sub(bom_offset))
                                .line
                        }),
                    });
                    delete_preview = Some(preview);
                    continue;
                }
                if !preview.safe_to_delete_without_cascade && !preview.can_cascade_delete_cleanly {
                    let unresolved: Vec<&str> = preview
                        .references
                        .iter()
                        .filter(|h| !h.auto_removable)
                        .map(|h| h.snippet.as_str())
                        .collect();
                    let first_unresolved = preview.references.iter().find(|h| !h.auto_removable);
                    unpatchable.push(UnpatchableItem {
                        op_index,
                        scope: "base".into(),
                        entity_id: Some(entity_id.clone()),
                        field_path: "delete".into(),
                        reason: format!(
                            "Cannot safely cascade-delete `{entity_id}`: {} non-auto-removable reference(s) would be left dangling ({})",
                            unresolved.len(),
                            unresolved.join("; ")
                        ),
                        editability: EditabilityClass::ComplexExpr,
                        span: first_unresolved.map(|h| h.span),
                        line: first_unresolved.map(|h| h.start.line),
                    });
                    delete_preview = Some(preview);
                    continue;
                }

                // Execute the full accepted delete plan: owned statements + all auto-removable cascade hits.
                let mut raw_parse_spans: Vec<ByteRange> = preview
                    .owned_statement_spans
                    .iter()
                    .filter_map(|s| ctx.to_parse_range(*s))
                    .collect();
                for hit in &preview.references {
                    if let Some(rem) = hit.removal_span {
                        if let Some(local) = ctx.to_parse_range(rem) {
                            raw_parse_spans.push(local);
                        }
                    }
                }
                let merged_parse_spans =
                    merge_and_normalize_owned_spans(parse_src, raw_parse_spans, &line_index);
                for span in merged_parse_spans {
                    tagged_edits.push((
                        op_index,
                        ctx.to_full_edit(span.start, span.end, String::new()),
                    ));
                }
                delete_preview = Some(preview);
                applied_ops += 1;
            }
        }
    }

    // Deduplicate identical edits and coalesce same-offset pure insertions (e.g. two InsertEntity ops at same anchor).
    let (edits, edit_op_map) = normalize_and_coalesce_edits(tagged_edits);

    // Check rebase conflicts against `edited_ranges`.
    let mut rebase_safe = unpatchable.is_empty() && rebase_conflicts.is_empty();

    if mode == PatchMode::RebaseCheck && has_syntax_errors {
        rebase_safe = false;
        rebase_conflicts.push(RebaseConflict {
            op_index: 0,
            edit_span: ByteRange::new(0, 0),
            edited_span: ByteRange::new(0, source.len()),
            reason: "Script currently has syntax errors; disjoint-span rebase is unsafe".into(),
        });
    }

    for (edit_idx, edit) in edits.iter().enumerate() {
        let edit_span = edit.range();
        let op_idx = edit_op_map.get(edit_idx).copied().unwrap_or(0);
        for &edited in edited_ranges {
            if spans_collide(edit_span, edited) {
                rebase_safe = false;
                rebase_conflicts.push(RebaseConflict {
                    op_index: op_idx,
                    edit_span,
                    edited_span: edited,
                    reason: format!(
                        "Patch edit [{}..{}) collides with user-edited range [{}..{})",
                        edit_span.start, edit_span.end, edited.start, edited.end
                    ),
                });
            }
        }
    }

    let patched_source = match apply_text_edits(source, &edits) {
        Ok(patched) => {
            if mode == PatchMode::RebaseCheck && !edits.is_empty() {
                let p_bom = if patched.starts_with('\u{feff}') { 3 } else { 0 };
                let valid_syntax = parse_python(&patched[p_bom..])
                    .is_some_and(|t| !t.root_node().has_error());
                if !valid_syntax {
                    rebase_safe = false;
                    rebase_conflicts.push(RebaseConflict {
                        op_index: 0,
                        edit_span: ByteRange::new(0, 0),
                        edited_span: ByteRange::new(0, 0),
                        reason: "Applying surgical patch resulted in CST syntax errors".into(),
                    });
                }
            }
            Some(patched)
        }
        Err(err) => {
            rebase_safe = false;
            rebase_conflicts.push(RebaseConflict {
                op_index: 0,
                edit_span: ByteRange::new(0, 0),
                edited_span: ByteRange::new(0, 0),
                reason: err,
            });
            None
        }
    };

    SurgicalPatchResult {
        edits,
        patched_source,
        unpatchable,
        rebase_safe,
        rebase_conflicts,
        applied_ops,
        delete_preview,
    }
}

struct PatchCtx<'a, 'tree> {
    source: &'a str,
    parse_src: &'a str,
    bom_offset: usize,
    root: Node<'tree>,
    line_index: &'a LineIndex,
    style: &'a DetectedStyle,
    schema: &'a DslSchema,
    symbols: &'a SymbolTable,
}

impl<'a, 'tree> PatchCtx<'a, 'tree> {
    fn to_parse_range(&self, full: ByteRange) -> Option<ByteRange> {
        if full.start < self.bom_offset || full.end > self.source.len() || full.start > full.end {
            return None;
        }
        Some(ByteRange::new(
            full.start - self.bom_offset,
            full.end - self.bom_offset,
        ))
    }

    fn to_full_edit(&self, parse_start: usize, parse_end: usize, replacement: String) -> TextEdit {
        TextEdit::new(
            parse_start + self.bom_offset,
            parse_end + self.bom_offset,
            replacement,
        )
    }

    fn node_at_full_range(&self, full: ByteRange) -> Option<Node<'tree>> {
        let local = self.to_parse_range(full)?;
        if local.is_empty() {
            return None;
        }
        self.root.descendant_for_byte_range(local.start, local.end)
    }
}

type PatchErr = (String, EditabilityClass, Option<ByteRange>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BindingOpKind {
    UpdateValue,
    CallKwarg,
    Translation,
}

/// Re-verifies that `binding` STILL resolves to the exact same CST target
/// `(entity_id, field_path / attr / kw_name, exact span boundary, editability)`
/// in the current source before generating or applying any edit.
///
/// Prevents stale byte-offset rebasing from silently writing into a different field
/// (e.g., after a manual edit renames `film.Ku1 = 50e3` -> `film.Kc1 = 50e3`, where
/// the value span `[..)` is byte-disjoint from the renamed identifier).
fn verify_binding_identity_in_current_cst(
    ctx: &PatchCtx<'_, '_>,
    binding: &ScriptEntityBinding,
    op_kind: BindingOpKind,
) -> Result<(), String> {
    if matches!(binding.editability, EditabilityClass::Unmapped) {
        return Ok(());
    }

    let local_span = ctx.to_parse_range(binding.span).ok_or_else(|| {
        "Rebase target drift: binding span is out of bounds for current source".to_string()
    })?;
    let span_node = ctx.node_at_full_range(binding.span).ok_or_else(|| {
        "Rebase target drift: binding span no longer resolves to a CST node".to_string()
    })?;

    if span_node.start_byte() != local_span.start || span_node.end_byte() != local_span.end {
        return Err(format!(
            "Rebase target drift: binding span [{}..{}) no longer aligns with CST `{}` [{}..{})",
            local_span.start,
            local_span.end,
            span_node.kind(),
            span_node.start_byte(),
            span_node.end_byte()
        ));
    }

    let expected_leaf = binding
        .field_path
        .rsplit('.')
        .next()
        .unwrap_or(&binding.field_path);

    // Case 1: Attribute assignment (`film.Ku1 = 50e3`).
    if span_node.kind() == "assignment" {
        let lhs = span_node.child_by_field_name("left").ok_or_else(|| {
            "Rebase target drift: assignment missing left-hand side".to_string()
        })?;
        if lhs.kind() != "attribute" {
            return Err(format!(
                "Rebase target drift: expected attribute assignment for `{}`, found `{}`",
                binding.field_path,
                lhs.kind()
            ));
        }
        let attr_name = lhs
            .child_by_field_name("attribute")
            .map(|n| node_text(n, ctx.parse_src))
            .unwrap_or("");
        let attr_matches = attr_name == expected_leaf
            || ctx
                .schema
                .resolve_attribute(None, attr_name)
                .and_then(|a| a.scene_field.as_deref())
                == Some(binding.field_path.as_str());
        if !attr_matches {
            return Err(format!(
                "Rebase target drift: expected field `{}` but current CST has attribute `{attr_name}`",
                binding.field_path
            ));
        }
        if let Some(expected_eid) = binding.entity_id.as_deref() {
            if let Some(obj) = lhs.child_by_field_name("object") {
                if obj.kind() == "identifier" {
                    let hv = node_text(obj, ctx.parse_src);
                    verify_entity_handle_receiver(ctx, span_node, hv, expected_eid, false)?;
                }
            }
        }
        if op_kind == BindingOpKind::UpdateValue {
            let rhs = span_node.child_by_field_name("right").ok_or_else(|| {
                "Rebase target drift: attribute assignment missing RHS expression".to_string()
            })?;
            let local_val = ctx.to_parse_range(binding.value_span).ok_or_else(|| {
                "Rebase target drift: invalid value_span for attribute assignment".to_string()
            })?;
            if rhs.start_byte() != local_val.start || rhs.end_byte() != local_val.end {
                return Err(
                    "Rebase target drift: attribute RHS span changed in current source".to_string(),
                );
            }
            let cur_edit = classify_expression(
                rhs,
                ctx.parse_src,
                ctx.symbols,
                scope_for_node(span_node, ctx.parse_src),
                None,
            );
            if !editability_compatible(&binding.editability, &cur_edit) {
                return Err(format!(
                    "Rebase target drift: editability changed from {:?} to {:?}",
                    binding.editability, cur_edit
                ));
            }
        }
        return Ok(());
    }

    // Case 2: Call expression (`layer.mesh(...)`, `fm.Box(...)`, `study.stages.add_run(...)`).
    if span_node.kind() == "call" {
        if let Some(expected_eid) = binding.entity_id.as_deref() {
            if let Some(func) = span_node.child_by_field_name("function") {
                if let Some(root_hv) = call_root_receiver_ident(func, ctx.parse_src) {
                    verify_entity_handle_receiver(ctx, span_node, root_hv, expected_eid, true)?;
                }
            }
        }
        if op_kind != BindingOpKind::Translation {
            verify_call_callee_matches_binding(ctx, span_node, binding)?;
        }

        if op_kind == BindingOpKind::UpdateValue {
            let local_val = ctx.to_parse_range(binding.value_span).ok_or_else(|| {
                "Rebase target drift: invalid value_span for call binding".to_string()
            })?;

            // Check 3-positional polymorphic vector span (`fm.Box(300*NM, 100*NM, 20*NM)`).
            if let Some(arg_list) = span_node.child_by_field_name("arguments") {
                let mut positionals = Vec::new();
                let mut cursor = arg_list.walk();
                for child in arg_list.named_children(&mut cursor) {
                    if !matches!(child.kind(), "comment" | "keyword_argument" | "dictionary_splat")
                    {
                        positionals.push(child);
                    }
                }
                if positionals.len() == 3
                    && positionals[0].start_byte() == local_val.start
                    && positionals[2].end_byte() == local_val.end
                {
                    let call_scope = scope_for_node(span_node, ctx.parse_src);
                    let all_still_editable = positionals.iter().all(|&p| {
                        !classify_expression(p, ctx.parse_src, ctx.symbols, call_scope, None)
                            .is_protected()
                    });
                    if !binding.editability.is_protected() && !all_still_editable {
                        return Err(
                            "Rebase target drift: 3-positional vector argument is now Option-A protected"
                                .to_string(),
                        );
                    }
                    return Ok(());
                }
            }

            let val_node = ctx.node_at_full_range(binding.value_span).ok_or_else(|| {
                "Rebase target drift: call value_span no longer resolves to a CST node".to_string()
            })?;
            if val_node.kind() == "argument_list"
                && val_node.start_byte() == local_val.start
                && val_node.end_byte() == local_val.end
            {
                return Ok(());
            }
            if val_node.start_byte() != local_val.start || val_node.end_byte() != local_val.end {
                return Err(
                    "Rebase target drift: call value_span no longer matches exact expression boundaries"
                        .to_string(),
                );
            }
            if let Some(parent) = val_node.parent() {
                if parent.kind() == "keyword_argument" {
                    let kw_name = parent
                        .child_by_field_name("name")
                        .map(|n| node_text(n, ctx.parse_src))
                        .unwrap_or("");
                    let fm_alias = if ctx.symbols.fm_alias.is_empty() {
                        "fm"
                    } else {
                        ctx.symbols.fm_alias.as_str()
                    };
                    let callee = span_node
                        .child_by_field_name("function")
                        .map(|f| compact_dotted_text(f, ctx.parse_src))
                        .unwrap_or_default();
                    let cmd_spec = ctx.schema.resolve_command(
                        &callee,
                        fm_alias,
                        ctx.symbols.study_var.as_deref(),
                    );
                    let aliases = ctx.schema.param_aliases_for(cmd_spec, expected_leaf);
                    let kw_matches = kw_name == expected_leaf
                        || aliases.iter().any(|a| a == kw_name)
                        || cmd_spec.is_some_and(|cmd| {
                            cmd.params.iter().any(|p| {
                                p.name == kw_name
                                    && p.scene_field.as_deref() == Some(binding.field_path.as_str())
                            })
                        });
                    if !kw_matches {
                        return Err(format!(
                            "Rebase target drift: expected kwarg `{expected_leaf}` (for `{}`) but current CST has `{kw_name}`",
                            binding.field_path
                        ));
                    }
                }
            }
            let cur_edit = classify_expression(
                val_node,
                ctx.parse_src,
                ctx.symbols,
                scope_for_node(span_node, ctx.parse_src),
                None,
            );
            if !editability_compatible(&binding.editability, &cur_edit) {
                return Err(format!(
                    "Rebase target drift: call argument editability changed from {:?} to {:?}",
                    binding.editability, cur_edit
                ));
            }
        }
        return Ok(());
    }

    // Case 3: Geometry expression target for `SetTranslation` (e.g. `outer - inner`).
    if op_kind == BindingOpKind::Translation {
        return Ok(());
    }

    Err(format!(
        "Rebase target drift: expected call or attribute assignment at binding span, found `{}`",
        span_node.kind()
    ))
}

fn call_root_receiver_ident<'a>(func: Node<'_>, src: &'a str) -> Option<&'a str> {
    if func.kind() != "attribute" {
        return None;
    }
    let mut cur = func.child_by_field_name("object")?;
    while cur.kind() == "attribute" {
        cur = cur.child_by_field_name("object")?;
    }
    if cur.kind() == "identifier" {
        Some(node_text(cur, src))
    } else {
        None
    }
}

fn verify_entity_handle_receiver(
    ctx: &PatchCtx<'_, '_>,
    span_node: Node<'_>,
    hv: &str,
    expected_eid: &str,
    allow_module_or_study_receiver: bool,
) -> Result<(), String> {
    let fm_alias = if ctx.symbols.fm_alias.is_empty() {
        "fm"
    } else {
        ctx.symbols.fm_alias.as_str()
    };
    if allow_module_or_study_receiver
        && (hv == fm_alias
            || hv == "fm"
            || hv == "fullmag"
            || hv == "study"
            || ctx.symbols.study_var.as_deref() == Some(hv))
    {
        return Ok(());
    }

    match ctx.symbols.resolve_handle_entity(hv, span_node.start_byte()) {
        Some(cur_eid) if cur_eid != expected_eid => Err(format!(
            "Rebase target drift: expected entity `{expected_eid}` but handle `{hv}` now owns `{cur_eid}`"
        )),
        Some(_) => Ok(()),
        None => {
            let scope = scope_for_node(span_node, ctx.parse_src);
            if scope.in_loop || scope.in_helper {
                return Ok(());
            }
            let expected_has_epoch = ctx
                .symbols
                .handle_epochs
                .iter()
                .any(|e| e.entity_id == expected_eid);
            if expected_has_epoch {
                return Err(format!(
                    "Rebase target drift: expected entity `{expected_eid}` but receiver `{hv}` does not own `{expected_eid}`"
                ));
            }
            if !has_prior_opaque_handle_assignment(
                ctx.root,
                ctx.parse_src,
                hv,
                span_node.start_byte(),
            ) {
                return Err(format!(
                    "Rebase target drift: expected entity `{expected_eid}` but receiver `{hv}` is not a valid entity handle"
                ));
            }
            Ok(())
        }
    }
}

fn has_prior_opaque_handle_assignment(
    node: Node<'_>,
    src: &str,
    var_name: &str,
    before_byte: usize,
) -> bool {
    if node.start_byte() >= before_byte {
        return false;
    }
    if node.kind() == "assignment" {
        if let (Some(lhs), Some(rhs)) = (
            node.child_by_field_name("left"),
            node.child_by_field_name("right"),
        ) {
            if lhs.kind() == "identifier"
                && node_text(lhs, src) == var_name
                && matches!(rhs.kind(), "call" | "subscript" | "attribute" | "identifier")
            {
                return true;
            }
        }
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if child.start_byte() >= before_byte {
            break;
        }
        if has_prior_opaque_handle_assignment(child, src, var_name, before_byte) {
            return true;
        }
    }
    false
}

fn verify_call_callee_matches_binding(
    ctx: &PatchCtx<'_, '_>,
    call_node: Node<'_>,
    binding: &ScriptEntityBinding,
) -> Result<(), String> {
    if binding.field_path.is_empty() {
        return Ok(());
    }
    let Some(func) = call_node.child_by_field_name("function") else {
        return Err("Rebase target drift: call expression missing callee".to_string());
    };
    let callee = compact_dotted_text(func, ctx.parse_src);
    let leaf = callee.rsplit('.').next().unwrap_or("");
    let first_seg = binding.field_path.split('.').next().unwrap_or("");
    if let Some((expected_id, _)) = binding.field_path.strip_prefix("local_rule.")
        .and_then(|suffix| suffix.rsplit_once('.'))
    {
        let actual_id = crate::provenance_join::extract_call_string_kwarg(
            call_node, ctx.parse_src, &["id"],
        );
        if leaf != "local_rule" || actual_id.as_deref() != Some(expected_id) {
            return Err(format!("Rebase target drift: local mesh rule '{expected_id}' changed"));
        }
        if func.child_by_field_name("object").is_some_and(|node| node.kind() == "call") {
            let owner = crate::provenance_join::local_rule_owner(call_node, ctx.parse_src);
            if owner.is_none() || owner != binding.entity_id {
                return Err("Rebase target drift: local mesh rule owner changed".into());
            }
        }
    }
    let expected_leaf = binding
        .field_path
        .rsplit('.')
        .next()
        .unwrap_or(&binding.field_path);
    let fm_alias = if ctx.symbols.fm_alias.is_empty() {
        "fm"
    } else {
        ctx.symbols.fm_alias.as_str()
    };
    let cmd_spec = ctx
        .schema
        .resolve_command(&callee, fm_alias, ctx.symbols.study_var.as_deref());

    if let Some(cmd) = cmd_spec {
        let exact_cmd_match = cmd.name == first_seg
            || cmd
                .params
                .iter()
                .any(|p| p.scene_field.as_deref() == Some(binding.field_path.as_str()));
        if exact_cmd_match {
            return Ok(());
        }
        let domain_matches = cmd.domain == first_seg
            || (first_seg == "study"
                && (cmd.domain == "runtime_solver" || cmd.id.starts_with("study.")))
            || (first_seg == "stage" && cmd.domain == "stages")
            || (first_seg == "mesh" && cmd.domain == "mesh_workflow")
            || (matches!(first_seg, "geometry" | "material")
                && cmd.domain == "geometry_materials")
            || (first_seg == "output"
                && matches!(cmd.domain.as_str(), "outputs" | "outputs_monitors"))
            || (first_seg == "solver"
                && matches!(cmd.domain.as_str(), "solver" | "runtime_solver"))
            || (matches!(first_seg, "b_ext" | "field" | "fields" | "antenna")
                && cmd.domain == "antennas_fields");
        if domain_matches {
            // Guard against same-domain command swaps (e.g. `add_run(until=...)` -> `add_relax(until=...)`)
            // when the schema explicitly shows `expected_leaf` belongs to a different command in this domain.
            let check_param_owner = binding.field_path.contains('.')
                && expected_leaf != "**kwargs"
                && !expected_leaf.starts_with("arg");
            if check_param_owner {
                let aliases = ctx.schema.param_aliases_for(Some(cmd), expected_leaf);
                let cur_has_param = cmd
                    .params
                    .iter()
                    .any(|p| p.name == expected_leaf || aliases.iter().any(|a| a == &p.name));
                if !cur_has_param {
                    let other_cmd_in_domain_has_param = ctx.schema.commands.values().any(|other| {
                        other.id != cmd.id
                            && other.domain == cmd.domain
                            && other.params.iter().any(|p| p.name == expected_leaf)
                    });
                    if other_cmd_in_domain_has_param {
                        return Err(format!(
                            "Rebase target drift: call `{callee}` does not accept `{expected_leaf}` for binding `{}`",
                            binding.field_path
                        ));
                    }
                }
            }
            return Ok(());
        }
    }

    if leaf == first_seg {
        return Ok(());
    }

    let canonical_match = match first_seg {
        "study" | "solver" | "runtime_solver" => matches!(
            leaf,
            "engine"
                | "device"
                | "mode"
                | "threads"
                | "solver"
                | "fem_demag_solver"
                | "LLG"
                | "b_ext"
                | "demag"
                | "pbc"
                | "cell"
                | "add_run"
                | "add_relax"
                | "add_minimize"
        ),
        "geometry" | "geometry_materials" => matches!(
            leaf,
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
                | "antenna_object"
                | "solid"
                | "add_magnet"
                | "magnet"
                | "Ferromagnet"
                | "Material"
                | "translate"
                | "rotate"
                | "scale"
        ),
        "material" => matches!(
            leaf,
            "Material" | "Ferromagnet" | "add_magnet" | "geometry" | "geometry_object"
        ),
        "stage" | "stages" => matches!(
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
                | "Relaxation"
                | "TimeEvolution"
                | "Minimization"
                | "relax"
                | "run"
                | "minimize"
        ),
        "mesh" | "mesh_workflow" => matches!(
            leaf,
            "mesh"
                | "size_field"
                | "local_rule"
                | "object_core_relaxation"
                | "build_domain_mesh"
                | "FDM"
                | "FEM"
                | "fdm"
                | "fem"
        ),
        "m" | "m0" | "initial_state" => {
            callee.contains(".texture.")
                || matches!(
                    leaf,
                    "uniform"
                        | "vortex"
                        | "neel_skyrmion"
                        | "bloch_skyrmion"
                        | "random"
                        | "texture"
                )
        }
        "output" | "outputs" | "outputs_monitors" => matches!(
            leaf,
            "save"
                | "snapshot"
                | "tableautosave"
                | "tableadd"
                | "SaveField"
                | "SaveScalar"
                | "add_planar"
                | "add_planar_monitor"
                | "add_textures"
                | "add_texture_monitor"
        ),
        "coupling" | "couplings" | "couplings_boundaries" => matches!(
            leaf,
            "add_rkky_coupling" | "rkky" | "absorbing_boundary" | "pbc" | "boundary"
        ),
        "transport" | "transport_spin" => matches!(
            leaf,
            "current_transport"
                | "spin_torque"
                | "stt"
                | "sot"
                | "zhang_li"
                | "slonczewski"
        ),
        "antenna" | "antennas" | "antennas_fields" | "field" | "fields" => matches!(
            leaf,
            "b_ext"
                | "add_field_drive"
                | "add_antenna_port_mode"
                | "antenna_object"
                | "zeeman"
                | "oersted"
        ),
        "mechanics" => matches!(leaf, "magnetoelastic" | "elastic" | "strain" | "stress"),
        _ => false,
    };

    if canonical_match {
        Ok(())
    } else {
        Err(format!(
            "Rebase target drift: call callee `{callee}` does not match binding `{}`",
            binding.field_path
        ))
    }
}

fn editability_compatible(expected: &EditabilityClass, current: &EditabilityClass) -> bool {
    match (expected, current) {
        // Protected bindings stay handled by downstream Option-A error reporting so exact
        // Option-A classification is surfaced rather than masked as a rebase drift.
        (exp, _) if exp.is_protected() && !matches!(exp, EditabilityClass::SingleConstRef { .. }) => {
            true
        }
        (EditabilityClass::Literal, EditabilityClass::Literal) => true,
        (
            EditabilityClass::UnitScaledLiteral {
                factor_symbol: a,
                scale_si: sa,
            },
            EditabilityClass::UnitScaledLiteral {
                factor_symbol: b,
                scale_si: sb,
            },
        ) => a == b && (sa - sb).abs() <= 1e-12 * sa.abs().max(1e-30),
        (
            EditabilityClass::SingleConstRef { symbol: a, .. },
            EditabilityClass::SingleConstRef { symbol: b, .. },
        ) => a == b,
        _ => false,
    }
}

enum BindingLookupError {
    NotFound,
    Ambiguous {
        count: usize,
        first_span: Option<ByteRange>,
    },
}

/// Resolves the target binding for a surgical patch operation.
///
/// When multiple bindings target the same `(scope, entity_id, field_path)` (e.g.
/// two `film.Ms = ...` statements in the same script):
/// - If `runtime_trace` confirmed execution order (`runtime_trace_index.is_some()`),
///   selects the **last executed** (effective) write by highest `runtime_trace_index`
///   (and if that last write is `Unmapped` or Option-A protected, downstream checks
///   fail closed instead of silently patching an overwritten earlier line).
/// - If NOT confirmed by `runtime_trace` (static CST bindings only), fails closed
///   with [`BindingLookupError::Ambiguous`] instead of blindly editing the first match.
fn resolve_binding_for_patch<'a>(
    bindings: &'a [ScriptEntityBinding],
    scope: &str,
    entity_id: Option<&str>,
    field_path: &str,
) -> Result<&'a ScriptEntityBinding, BindingLookupError> {
    let mut matches: Vec<&'a ScriptEntityBinding> = bindings
        .iter()
        .filter(|b| {
            b.scope == scope
                && b.entity_id.as_deref() == entity_id
                && b.field_path == field_path
        })
        .collect();
    if matches.is_empty() && entity_id.is_none() {
        matches = bindings
            .iter()
            .filter(|b| b.scope == scope && b.field_path == field_path)
            .collect();
    }
    if matches.is_empty() {
        return Err(BindingLookupError::NotFound);
    }
    if matches.len() == 1 {
        return Ok(matches[0]);
    }
    // Disambiguate multiple bindings strictly via runtime_trace execution order.
    let mut best_traced: Option<(usize, &'a ScriptEntityBinding)> = None;
    let mut traced_tie = false;
    for binding in &matches {
        if let Some(idx) = binding.runtime_trace_index {
            match best_traced {
                None => {
                    best_traced = Some((idx, *binding));
                    traced_tie = false;
                }
                Some((best_idx, _)) if idx > best_idx => {
                    best_traced = Some((idx, *binding));
                    traced_tie = false;
                }
                Some((best_idx, _)) if idx == best_idx => {
                    traced_tie = true;
                }
                Some(_) => {}
            }
        }
    }
    if let Some((_, effective)) = best_traced {
        if !traced_tie {
            return Ok(effective);
        }
    }
    let first_span = matches.first().map(|b| b.span).filter(|s| s.end > s.start);
    Err(BindingLookupError::Ambiguous {
        count: matches.len(),
        first_span,
    })
}

fn enclosing_kwarg_name<'a>(node: Node<'_>, src: &'a str) -> Option<&'a str> {
    let mut cur = node;
    while let Some(parent) = cur.parent() {
        if parent.kind() == "parenthesized_expression" {
            cur = parent;
            continue;
        }
        if parent.kind() == "keyword_argument"
            && parent
                .child_by_field_name("value")
                .is_some_and(|v| v.id() == cur.id())
        {
            return parent
                .child_by_field_name("name")
                .map(|n| node_text(n, src));
        }
        break;
    }
    None
}

fn patch_update_value(
    ctx: &PatchCtx<'_, '_>,
    binding: &ScriptEntityBinding,
    value: &Value,
    const_strategy: ConstEditStrategy,
    force_override: bool,
) -> Result<Vec<TextEdit>, PatchErr> {
    match &binding.editability {
        EditabilityClass::Unmapped => {
            return Err((
                "Binding is unmapped to any CST span in this script".into(),
                EditabilityClass::Unmapped,
                None,
            ));
        }
        EditabilityClass::SingleConstRef {
            symbol,
            usage_count,
            ..
        } if const_strategy == ConstEditStrategy::Protect && !force_override => {
            return Err((
                format!(
                    "Value references top-level constant `{symbol}` ({usage_count} usage(s)); choose EditDefinition or OverrideLocally"
                ),
                binding.editability.clone(),
                Some(binding.value_span),
            ));
        }
        EditabilityClass::UnpackedKwargs => {
            return Err((
                "Call unpacks **kwargs; injecting a keyword argument risks Python TypeError"
                    .into(),
                EditabilityClass::UnpackedKwargs,
                Some(binding.value_span),
            ));
        }
        protected
            if protected.is_protected()
                && !matches!(protected, EditabilityClass::SingleConstRef { .. })
                && !force_override =>
        {
            return Err((
                format!("Protected by Option A ({protected:?}); explicit override required"),
                protected.clone(),
                Some(binding.value_span),
            ));
        }
        _ => {}
    }

    // When updating a tolerance alias in place (e.g. canonical `field_path: "stage.tolA"`
    // bound to `tolT=1e-4` or `tolT=0.1 * mT`, or `"stage.tolT"` bound to `tolA=1e-4`),
    // convert the numeric value into the actual keyword argument's unit via `MU0_SI`
    // (`tolA [A/m] = tolT [T] / MU0_SI`; `tolT [T] = tolA [A/m] * MU0_SI`).
    let converted_value_owned: Option<Value> =
        if let Some(val_node) = ctx.node_at_full_range(binding.value_span) {
            if let Some(actual_kw) = enclosing_kwarg_name(val_node, ctx.parse_src) {
                let requested_leaf = binding
                    .field_path
                    .rsplit('.')
                    .next()
                    .unwrap_or(&binding.field_path);
                if is_tolerance_dimension_switch(requested_leaf, actual_kw) {
                    let converted =
                        convert_alias_value_for_final_param(requested_leaf, actual_kw, value)
                            .map_err(|e| {
                                (e, binding.editability.clone(), Some(binding.value_span))
                            })?;
                    Some(converted)
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
    let value = converted_value_owned.as_ref().unwrap_or(value);

    if let EditabilityClass::SingleConstRef {
        symbol, def_span, ..
    } = &binding.editability
    {
        return match const_strategy {
            ConstEditStrategy::EditDefinition => {
                patch_const_definition(ctx, symbol, *def_span, value)
            }
            ConstEditStrategy::OverrideLocally | ConstEditStrategy::Protect => {
                // Inherit numeric/quote formatting from the constant definition's RHS
                // literal when available, never from the identifier name itself.
                let style_hint = ctx
                    .node_at_full_range(*def_span)
                    .and_then(|n| find_ancestor_of_kind(n, "assignment"))
                    .and_then(|a| a.child_by_field_name("right"))
                    .map(|rhs| node_text(rhs, ctx.parse_src))
                    .unwrap_or("");
                let formatted = format_value_preserving_style(style_hint, value, ctx.style)
                    .map_err(|e| (e, binding.editability.clone(), Some(binding.value_span)))?;
                Ok(vec![TextEdit::new(
                    binding.value_span.start,
                    binding.value_span.end,
                    formatted,
                )])
            }
        };
    }

    let Some(local_val_range) = ctx.to_parse_range(binding.value_span) else {
        return Err((
            "Invalid value_span byte range".into(),
            EditabilityClass::Unmapped,
            Some(binding.value_span),
        ));
    };

    // Case A: Polymorphic 3-positional vector span (`fm.Box(300*NM, 100*NM, 20*NM)` or `study.b_ext(0, 1, 0)`).
    // Must run BEFORE `argument_list` delegation because `descendant_for_byte_range` over
    // 3 sibling positional arguments resolves to their common parent `argument_list`.
    if let Value::Array(arr) = value {
        if arr.len() == 3 {
            if let Some(edits) = try_patch_polymorphic_vector(ctx, binding, local_val_range, arr)? {
                return Ok(edits);
            }
        }
    }

    // If `value_span` literally equals a call's entire `argument_list` (an absent optional kwarg),
    // delegate cleanly to `patch_set_kwarg` so alias pairs & `**kwargs` guards apply.
    if let Some(node) = ctx.node_at_full_range(binding.value_span) {
        if node.kind() == "argument_list"
            && node.start_byte() == local_val_range.start
            && node.end_byte() == local_val_range.end
        {
            let param_name = binding
                .field_path
                .rsplit('.')
                .next()
                .unwrap_or(&binding.field_path);
            if !param_name.is_empty() {
                return patch_set_kwarg(
                    ctx,
                    binding,
                    param_name,
                    value,
                    false,
                    const_strategy,
                    force_override,
                );
            }
        }
    }

    // Case B: UnitScaledLiteral (`20 * NM` -> `25 * NM`, `NM * 20` -> `NM * 25`, `(2000*NM, 600*NM, 1.6*NM)`).
    if let EditabilityClass::UnitScaledLiteral {
        factor_symbol,
        scale_si,
    } = &binding.editability
    {
        if let Some(node) = ctx.node_at_full_range(binding.value_span) {
            if let Some(edits) = patch_unit_scaled_node(
                ctx,
                node,
                value,
                factor_symbol,
                *scale_si,
                binding.value_span,
            )? {
                return Ok(edits);
            }
        }
    }

    // Case C: Tuple/list of plain literals updated element-by-element to preserve inline formatting/comments.
    if let Value::Array(arr) = value {
        if let Some(node) = ctx.node_at_full_range(binding.value_span) {
            let expr = unwrap_parens(node);
            if matches!(expr.kind(), "tuple" | "list") {
                if let Some(edits) = patch_sequence_elements_in_place(ctx, expr, arr)? {
                    return Ok(edits);
                }
            }
        }
    }

    // Case D: Direct scalar/string/bool/None replacement preserving quote & numeric style.
    let old_text = binding.value_span.slice(ctx.source).unwrap_or("");
    let formatted = format_value_preserving_style(old_text, value, ctx.style)
        .map_err(|e| (e, binding.editability.clone(), Some(binding.value_span)))?;
    Ok(vec![TextEdit::new(
        binding.value_span.start,
        binding.value_span.end,
        formatted,
    )])
}

fn patch_const_definition(
    ctx: &PatchCtx<'_, '_>,
    symbol: &str,
    def_span: ByteRange,
    value: &Value,
) -> Result<Vec<TextEdit>, PatchErr> {
    let assign = ctx.node_at_full_range(def_span).ok_or_else(|| {
        (
            format!("Cannot locate CST definition node for constant `{symbol}`"),
            EditabilityClass::Unmapped,
            Some(def_span),
        )
    })?;
    let assign_node = find_ancestor_of_kind(assign, "assignment").ok_or_else(|| {
        (
            format!("Constant `{symbol}` span is not an assignment"),
            EditabilityClass::ComplexExpr,
            Some(def_span),
        )
    })?;
    let rhs = assign_node.child_by_field_name("right").ok_or_else(|| {
        (
            format!("Constant `{symbol}` has no value expression"),
            EditabilityClass::Unmapped,
            Some(def_span),
        )
    })?;
    let rhs_full_span = ByteRange::new(
        rhs.start_byte() + ctx.bom_offset,
        rhs.end_byte() + ctx.bom_offset,
    );
    let rhs_class = classify_expression(rhs, ctx.parse_src, ctx.symbols, ScopeContext::default(), None);

    match rhs_class {
        EditabilityClass::Literal => {
            let old_text = node_text(rhs, ctx.parse_src);
            let formatted = format_value_preserving_style(old_text, value, ctx.style)
                .map_err(|e| (e, EditabilityClass::Literal, Some(rhs_full_span)))?;
            Ok(vec![ctx.to_full_edit(rhs.start_byte(), rhs.end_byte(), formatted)])
        }
        EditabilityClass::UnitScaledLiteral {
            factor_symbol,
            scale_si,
        } => {
            if let Some(edits) =
                patch_unit_scaled_node(ctx, rhs, value, &factor_symbol, scale_si, rhs_full_span)?
            {
                return Ok(edits);
            }
            let old_text = node_text(rhs, ctx.parse_src);
            let formatted = format_value_preserving_style(old_text, value, ctx.style).map_err(|e| {
                (
                    e,
                    EditabilityClass::UnitScaledLiteral {
                        factor_symbol,
                        scale_si,
                    },
                    Some(rhs_full_span),
                )
            })?;
            Ok(vec![ctx.to_full_edit(rhs.start_byte(), rhs.end_byte(), formatted)])
        }
        other => Err((
            format!("Constant `{symbol}` definition is not a directly editable literal ({other:?})"),
            other,
            Some(rhs_full_span),
        )),
    }
}

fn try_patch_polymorphic_vector(
    ctx: &PatchCtx<'_, '_>,
    binding: &ScriptEntityBinding,
    local_val_range: ByteRange,
    new_elems: &[Value],
) -> Result<Option<Vec<TextEdit>>, PatchErr> {
    let Some(call_node) = ctx
        .node_at_full_range(binding.span)
        .and_then(|n| find_ancestor_of_kind(n, "call"))
    else {
        return Ok(None);
    };
    let Some(arg_list) = call_node.child_by_field_name("arguments") else {
        return Ok(None);
    };

    // Check if `local_val_range` spans 3 positional arguments directly (e.g. `fm.Box(300*NM, 100*NM, 20*NM)`).
    let mut positionals = Vec::new();
    let mut cursor = arg_list.walk();
    for child in arg_list.named_children(&mut cursor) {
        if !matches!(child.kind(), "comment" | "keyword_argument" | "dictionary_splat") {
            positionals.push(child);
        }
    }
    if positionals.len() == 3
        && positionals[0].start_byte() == local_val_range.start
        && positionals[2].end_byte() == local_val_range.end
    {
        let mut edits = Vec::new();
        for (pos_node, new_val) in positionals.iter().zip(new_elems.iter()) {
            let elem_edits = patch_single_expr_node(ctx, *pos_node, new_val)?;
            edits.extend(elem_edits);
        }
        return Ok(Some(edits));
    }
    Ok(None)
}

fn patch_sequence_elements_in_place(
    ctx: &PatchCtx<'_, '_>,
    seq_node: Node<'_>,
    new_elems: &[Value],
) -> Result<Option<Vec<TextEdit>>, PatchErr> {
    let mut elems = Vec::new();
    let mut cursor = seq_node.walk();
    for child in seq_node.named_children(&mut cursor) {
        if child.kind() != "comment" {
            elems.push(child);
        }
    }
    if elems.len() != new_elems.len() {
        return Ok(None);
    }
    let mut edits = Vec::new();
    for (elem_node, new_val) in elems.iter().zip(new_elems.iter()) {
        edits.extend(patch_single_expr_node(ctx, *elem_node, new_val)?);
    }
    Ok(Some(edits))
}

fn patch_single_expr_node(
    ctx: &PatchCtx<'_, '_>,
    node: Node<'_>,
    new_val: &Value,
) -> Result<Vec<TextEdit>, PatchErr> {
    let full_span = ByteRange::new(
        node.start_byte() + ctx.bom_offset,
        node.end_byte() + ctx.bom_offset,
    );
    let class = classify_expression(node, ctx.parse_src, ctx.symbols, ScopeContext::default(), None);
    match class {
        EditabilityClass::UnitScaledLiteral {
            factor_symbol,
            scale_si,
        } => {
            if let Some(edits) =
                patch_unit_scaled_node(ctx, node, new_val, &factor_symbol, scale_si, full_span)?
            {
                return Ok(edits);
            }
            let old_text = node_text(node, ctx.parse_src);
            let formatted = format_value_preserving_style(old_text, new_val, ctx.style).map_err(|e| {
                (
                    e,
                    EditabilityClass::UnitScaledLiteral {
                        factor_symbol,
                        scale_si,
                    },
                    Some(full_span),
                )
            })?;
            Ok(vec![ctx.to_full_edit(node.start_byte(), node.end_byte(), formatted)])
        }
        EditabilityClass::Literal => {
            if let Value::Array(arr) = new_val {
                let expr = unwrap_parens(node);
                if matches!(expr.kind(), "tuple" | "list") {
                    if let Some(edits) = patch_sequence_elements_in_place(ctx, expr, arr)? {
                        return Ok(edits);
                    }
                }
            }
            let old_text = node_text(node, ctx.parse_src);
            let formatted = format_value_preserving_style(old_text, new_val, ctx.style)
                .map_err(|e| (e, EditabilityClass::Literal, Some(full_span)))?;
            if formatted == old_text {
                Ok(Vec::new())
            } else {
                Ok(vec![ctx.to_full_edit(node.start_byte(), node.end_byte(), formatted)])
            }
        }
        protected => Err((
            format!("Sub-expression is protected by Option A ({protected:?})"),
            protected,
            Some(full_span),
        )),
    }
}

fn patch_unit_scaled_node(
    ctx: &PatchCtx<'_, '_>,
    node: Node<'_>,
    value: &Value,
    factor_symbol: &str,
    scale_si: f64,
    full_span: ByteRange,
) -> Result<Option<Vec<TextEdit>>, PatchErr> {
    let expr = unwrap_parens(node);

    // Tuple/list of unit-scaled elements: `(2000 * NM, 600 * NM, 1.6 * NM)` or `(0.0, 0.0, 100 * NM)`.
    if matches!(expr.kind(), "tuple" | "list") {
        let Some(arr) = value.as_array() else {
            return Ok(None);
        };
        let mut elems = Vec::new();
        let mut cursor = expr.walk();
        for child in expr.named_children(&mut cursor) {
            if child.kind() != "comment" {
                elems.push(child);
            }
        }
        if elems.len() != arr.len() {
            return Ok(None);
        }
        let mut edits = Vec::new();
        for (elem, new_val) in elems.iter().zip(arr.iter()) {
            let Some(new_si) = new_val.as_f64() else {
                return Err((
                    "Expected finite numeric component for unit-scaled vector".into(),
                    EditabilityClass::UnitScaledLiteral {
                        factor_symbol: factor_symbol.to_string(),
                        scale_si,
                    },
                    Some(full_span),
                ));
            };
            if let Some(mut sub_edits) = patch_scalar_unit_scaled(ctx, *elem, new_si, scale_si)? {
                edits.append(&mut sub_edits);
            } else if extract_numeric_literal(*elem, ctx.parse_src) == Some(0.0) {
                if new_si != 0.0 {
                    let num_str = format_scaled_factor("", new_si, scale_si).map_err(|e| {
                        (
                            e,
                            EditabilityClass::UnitScaledLiteral {
                                factor_symbol: factor_symbol.to_string(),
                                scale_si,
                            },
                            Some(full_span),
                        )
                    })?;
                    edits.push(ctx.to_full_edit(
                        elem.start_byte(),
                        elem.end_byte(),
                        format!("{num_str} * {factor_symbol}"),
                    ));
                }
            } else {
                return Ok(None);
            }
        }
        return Ok(Some(edits));
    }

    // Scalar unit-scaled expression (`20 * NM`, `NM * 20`, `-20 * NM`, `10 * fm.units.nm`).
    let Some(new_si) = value.as_f64() else {
        return Ok(None);
    };
    patch_scalar_unit_scaled(ctx, expr, new_si, scale_si)
}

fn patch_scalar_unit_scaled(
    ctx: &PatchCtx<'_, '_>,
    node: Node<'_>,
    new_si: f64,
    scale_si: f64,
) -> Result<Option<Vec<TextEdit>>, PatchErr> {
    let expr = unwrap_parens(node);
    let full_span = ByteRange::new(
        expr.start_byte() + ctx.bom_offset,
        expr.end_byte() + ctx.bom_offset,
    );

    // Handle unary `-` or `+` wrapping `20 * NM`: `-(20 * NM)` or `+(20 * NM)`.
    if expr.kind() == "unary_operator" {
        let op = expr
            .child_by_field_name("operator")
            .map(|n| node_text(n, ctx.parse_src));
        let Some(arg) = expr.child_by_field_name("argument") else {
            return Ok(None);
        };
        if op == Some("-") {
            if new_si < 0.0 {
                // Keep leading `-`, update inner positive factor!
                return patch_scalar_unit_scaled(ctx, arg, -new_si, scale_si);
            }
            // Sign flipped from negative to non-negative: remove leading `-` and update inner factor.
            let Some(mut inner_edits) = patch_scalar_unit_scaled(ctx, arg, new_si, scale_si)? else {
                return Ok(None);
            };
            if let Some(op_node) = expr.child_by_field_name("operator") {
                inner_edits.push(ctx.to_full_edit(
                    op_node.start_byte(),
                    arg.start_byte(),
                    String::new(),
                ));
            }
            return Ok(Some(inner_edits));
        }
        if op == Some("+") {
            if new_si >= 0.0 {
                // Keep leading `+`, update inner non-negative factor!
                return patch_scalar_unit_scaled(ctx, arg, new_si, scale_si);
            }
            // Sign flipped from positive to negative: replace leading `+` with `-` and update inner positive factor.
            let Some(mut inner_edits) = patch_scalar_unit_scaled(ctx, arg, -new_si, scale_si)?
            else {
                return Ok(None);
            };
            if let Some(op_node) = expr.child_by_field_name("operator") {
                inner_edits.push(ctx.to_full_edit(
                    op_node.start_byte(),
                    op_node.end_byte(),
                    "-".to_string(),
                ));
            }
            return Ok(Some(inner_edits));
        }
    }

    if expr.kind() != "binary_operator" {
        return Ok(None);
    }
    let op = expr
        .child_by_field_name("operator")
        .map(|n| node_text(n, ctx.parse_src));
    if op != Some("*") {
        return Ok(None);
    }
    let (Some(left), Some(right)) = (
        expr.child_by_field_name("left"),
        expr.child_by_field_name("right"),
    ) else {
        return Ok(None);
    };

    let factor_node = if extract_numeric_literal(left, ctx.parse_src).is_some()
        && resolve_unit_factor(right, ctx.parse_src, ctx.symbols).is_some()
    {
        left
    } else if extract_numeric_literal(right, ctx.parse_src).is_some()
        && resolve_unit_factor(left, ctx.parse_src, ctx.symbols).is_some()
    {
        right
    } else {
        return Ok(None);
    };

    let old_factor = node_text(factor_node, ctx.parse_src);
    let new_factor = format_scaled_factor(old_factor, new_si, scale_si)
        .map_err(|e| (e, EditabilityClass::ComplexExpr, Some(full_span)))?;
    if new_factor == old_factor {
        Ok(Some(Vec::new()))
    } else {
        Ok(Some(vec![ctx.to_full_edit(
            factor_node.start_byte(),
            factor_node.end_byte(),
            new_factor,
        )]))
    }
}

fn patch_set_kwarg(
    ctx: &PatchCtx<'_, '_>,
    binding: &ScriptEntityBinding,
    param_name: &str,
    value: &Value,
    switch_alias: bool,
    const_strategy: ConstEditStrategy,
    force_override: bool,
) -> Result<Vec<TextEdit>, PatchErr> {
    let call_node = ctx
        .node_at_full_range(binding.span)
        .and_then(|n| find_ancestor_of_kind(n, "call"))
        .ok_or_else(|| {
            (
                "Binding span does not resolve to a Python call node".into(),
                EditabilityClass::Unmapped,
                Some(binding.span),
            )
        })?;
    let arg_list = call_node.child_by_field_name("arguments").ok_or_else(|| {
        (
            "Call node has no argument_list".into(),
            EditabilityClass::Unmapped,
            Some(binding.span),
        )
    })?;

    // Guard enclosing loop/helper/branch context unless explicitly overridden.
    let call_scope = scope_for_node(call_node, ctx.parse_src);
    if !force_override {
        if call_scope.in_loop {
            return Err((
                "Call is inside a loop/comprehension (Option-A LoopGenerated)".into(),
                EditabilityClass::LoopGenerated,
                Some(binding.span),
            ));
        }
        if call_scope.in_helper {
            return Err((
                "Call is inside a helper function (Option-A HelperIndirected)".into(),
                EditabilityClass::HelperIndirected,
                Some(binding.span),
            ));
        }
        if call_scope.in_branch {
            return Err((
                "Call is inside a conditional branch (Option-A BranchBound)".into(),
                EditabilityClass::BranchBound,
                Some(binding.span),
            ));
        }
    }

    let fm_alias = if ctx.symbols.fm_alias.is_empty() {
        "fm"
    } else {
        ctx.symbols.fm_alias.as_str()
    };
    let callee = call_node
        .child_by_field_name("function")
        .map(|f| compact_dotted_text(f, ctx.parse_src))
        .unwrap_or_default();
    let cmd_spec = ctx
        .schema
        .resolve_command(&callee, fm_alias, ctx.symbols.study_var.as_deref());
    let aliases = ctx.schema.param_aliases_for(cmd_spec, param_name);

    let mut exact_kw: Option<Node<'_>> = None;
    let mut alias_kws: Vec<Node<'_>> = Vec::new();
    let mut splat_node: Option<Node<'_>> = None;

    let mut cursor = arg_list.walk();
    for child in arg_list.named_children(&mut cursor) {
        match child.kind() {
            "keyword_argument" => {
                if let Some(name_node) = child.child_by_field_name("name") {
                    let kw = node_text(name_node, ctx.parse_src);
                    if kw == param_name {
                        exact_kw = Some(child);
                    } else if aliases.iter().any(|a| a == kw) {
                        alias_kws.push(child);
                    }
                }
            }
            "dictionary_splat" => {
                if splat_node.is_none() {
                    splat_node = Some(child);
                }
            }
            _ => {}
        }
    }

    // Case 1: Target `param_name` already exists as an explicit kwarg.
    if let Some(kw_node) = exact_kw {
        let mut edits = edit_existing_kwarg_value(
            ctx,
            kw_node,
            value,
            const_strategy,
            force_override,
            None,
            false,
        )?;
        // Remove any contradictory alias from the same call (Review Focus #2).
        for conflict_alias in alias_kws {
            edits.extend(build_remove_arg_edits(ctx, arg_list, conflict_alias));
        }
        return Ok(edits);
    }

    // Case 2: One or more counterpart aliases exist (`dt` when setting `fix_dt`, `hmax` vs `maximum_element_size`, `tolA` vs `tolT`).
    if let Some(&first_alias) = alias_kws.first() {
        // Guard `**kwargs` unpacking BEFORE renaming an alias key (`switch_alias: true`),
        // because renaming e.g. `dt` -> `fix_dt` while `**opts` is unpacked can collide with
        // `"fix_dt"` inside `opts` and raise Python `TypeError: got multiple values`!
        if switch_alias {
            if let Some(splat) = splat_node {
                let splat_span = ByteRange::new(
                    splat.start_byte() + ctx.bom_offset,
                    splat.end_byte() + ctx.bom_offset,
                );
                return Err((
                    format!(
                        "Call unpacks **kwargs (`{}`); renaming alias to `{param_name}=...` would risk Python TypeError: got multiple values",
                        node_text(splat, ctx.parse_src)
                    ),
                    EditabilityClass::UnpackedKwargs,
                    Some(splat_span),
                ));
            }
        }

        let existing_alias_name = first_alias
            .child_by_field_name("name")
            .map(|n| node_text(n, ctx.parse_src))
            .unwrap_or("");
        let final_param_name = if switch_alias {
            param_name
        } else {
            existing_alias_name
        };

        // Tie tolerance unit conversion strictly to the FINAL emitted argument name
        // (`tolA` [A/m] = `tolT` [T] / MU0_SI; `tolT` [T] = `tolA` [A/m] * MU0_SI).
        let effective_value =
            convert_alias_value_for_final_param(param_name, final_param_name, value).map_err(
                |e| {
                    let span = ByteRange::new(
                        first_alias.start_byte() + ctx.bom_offset,
                        first_alias.end_byte() + ctx.bom_offset,
                    );
                    (e, EditabilityClass::ComplexExpr, Some(span))
                },
            )?;
        let dimension_changed = is_tolerance_dimension_switch(existing_alias_name, final_param_name);

        let rename_to = switch_alias.then_some(param_name);
        let mut edits = edit_existing_kwarg_value(
            ctx,
            first_alias,
            &effective_value,
            const_strategy,
            force_override,
            rename_to,
            dimension_changed,
        )?;
        // Remove any duplicate conflicting aliases beyond the first.
        for extra_alias in alias_kws.into_iter().skip(1) {
            edits.extend(build_remove_arg_edits(ctx, arg_list, extra_alias));
        }
        return Ok(edits);
    }

    // Case 3: Neither `param_name` nor an alias exists. Guard `**kwargs` unpacking (Review Focus #2)!
    if let Some(splat) = splat_node {
        let splat_span = ByteRange::new(
            splat.start_byte() + ctx.bom_offset,
            splat.end_byte() + ctx.bom_offset,
        );
        return Err((
            format!(
                "Call unpacks **kwargs (`{}`); injecting `{param_name}=...` would risk Python TypeError: got multiple values",
                node_text(splat, ctx.parse_src)
            ),
            EditabilityClass::UnpackedKwargs,
            Some(splat_span),
        ));
    }

    // Case 4: Insert new optional keyword argument into `arg_list` (1-line or multiline).
    let val_str = format_plain_value(value, ctx.style)
        .map_err(|e| (e, EditabilityClass::ComplexExpr, Some(binding.span)))?;
    let kw_text = format!("{param_name}={val_str}");
    Ok(build_insert_kwarg_edits(ctx, call_node, arg_list, &kw_text))
}

fn is_tolerance_dimension_switch(old_name: &str, new_name: &str) -> bool {
    matches!((old_name, new_name), ("tolA", "tolT") | ("tolT", "tolA"))
}

fn convert_alias_value_for_final_param(
    requested_param: &str,
    final_param: &str,
    value: &Value,
) -> Result<Value, String> {
    if requested_param == final_param {
        return Ok(value.clone());
    }
    match (requested_param, final_param) {
        ("tolT", "tolA") => {
            let tol_t = value
                .as_f64()
                .ok_or_else(|| "tolT value must be a finite number for tolT -> tolA conversion".to_string())?;
            if !tol_t.is_finite() {
                return Err("tolT value must be finite".to_string());
            }
            let tol_a = tol_t / MU0_SI;
            serde_json::Number::from_f64(tol_a)
                .map(Value::Number)
                .ok_or_else(|| "converted tolA value is non-finite".to_string())
        }
        ("tolA", "tolT") => {
            let tol_a = value
                .as_f64()
                .ok_or_else(|| "tolA value must be a finite number for tolA -> tolT conversion".to_string())?;
            if !tol_a.is_finite() {
                return Err("tolA value must be finite".to_string());
            }
            let tol_t = tol_a * MU0_SI;
            serde_json::Number::from_f64(tol_t)
                .map(Value::Number)
                .ok_or_else(|| "converted tolT value is non-finite".to_string())
        }
        _ => Ok(value.clone()),
    }
}

#[allow(clippy::too_many_arguments)]
fn edit_existing_kwarg_value(
    ctx: &PatchCtx<'_, '_>,
    kw_node: Node<'_>,
    value: &Value,
    const_strategy: ConstEditStrategy,
    force_override: bool,
    rename_key_to: Option<&str>,
    dimension_changed: bool,
) -> Result<Vec<TextEdit>, PatchErr> {
    let val_node = kw_node.child_by_field_name("value").ok_or_else(|| {
        (
            "Keyword argument has no value node".into(),
            EditabilityClass::Unmapped,
            None,
        )
    })?;
    let val_full_span = ByteRange::new(
        val_node.start_byte() + ctx.bom_offset,
        val_node.end_byte() + ctx.bom_offset,
    );
    let kw_full_span = ByteRange::new(
        kw_node.start_byte() + ctx.bom_offset,
        kw_node.end_byte() + ctx.bom_offset,
    );
    let editability = classify_expression(
        val_node,
        ctx.parse_src,
        ctx.symbols,
        ScopeContext::default(),
        None,
    );

    let mut edits = if dimension_changed
        && matches!(editability, EditabilityClass::UnitScaledLiteral { .. })
    {
        // Dimension changed (e.g. `tolT=0.1 * mT` switched to `tolA=...`): never keep `* mT` on `tolA`.
        let formatted = format_plain_value(value, ctx.style)
            .map_err(|e| (e, editability.clone(), Some(val_full_span)))?;
        vec![TextEdit::new(val_full_span.start, val_full_span.end, formatted)]
    } else {
        let synthetic_binding = ScriptEntityBinding {
            scope: "base".into(),
            entity_id: None,
            field_path: String::new(),
            span: kw_full_span,
            value_span: val_full_span,
            editability,
            evaluated_value: None,
            runtime_trace_index: None,
        };
        patch_update_value(ctx, &synthetic_binding, value, const_strategy, force_override)?
    };

    if let Some(new_name) = rename_key_to {
        if let Some(name_node) = kw_node.child_by_field_name("name") {
            let old_name = node_text(name_node, ctx.parse_src);
            if old_name != new_name {
                edits.push(ctx.to_full_edit(
                    name_node.start_byte(),
                    name_node.end_byte(),
                    new_name.to_string(),
                ));
            }
        }
    }
    Ok(edits)
}

fn patch_remove_kwarg(
    ctx: &PatchCtx<'_, '_>,
    binding: &ScriptEntityBinding,
    param_name: &str,
) -> Result<Vec<TextEdit>, PatchErr> {
    if matches!(
        binding.editability,
        EditabilityClass::Unmapped
            | EditabilityClass::LoopGenerated
            | EditabilityClass::HelperIndirected
            | EditabilityClass::BranchBound
    ) {
        return Err((
            format!(
                "Cannot remove keyword argument `{param_name}`: binding is protected by Option A ({:?})",
                binding.editability
            ),
            binding.editability.clone(),
            Some(binding.span),
        ));
    }

    let call_node = ctx
        .node_at_full_range(binding.span)
        .and_then(|n| find_ancestor_of_kind(n, "call"))
        .ok_or_else(|| {
            (
                "Binding span does not resolve to a Python call node".into(),
                EditabilityClass::Unmapped,
                Some(binding.span),
            )
        })?;
    let arg_list = call_node.child_by_field_name("arguments").ok_or_else(|| {
        (
            "Call node has no argument_list".into(),
            EditabilityClass::Unmapped,
            Some(binding.span),
        )
    })?;

    // Guard enclosing loop/helper/branch context (Option A).
    let call_scope = scope_for_node(call_node, ctx.parse_src);
    if call_scope.in_loop {
        return Err((
            "Call is inside a loop/comprehension (Option-A LoopGenerated)".into(),
            EditabilityClass::LoopGenerated,
            Some(binding.span),
        ));
    }
    if call_scope.in_helper {
        return Err((
            "Call is inside a helper function (Option-A HelperIndirected)".into(),
            EditabilityClass::HelperIndirected,
            Some(binding.span),
        ));
    }
    if call_scope.in_branch {
        return Err((
            "Call is inside a conditional branch (Option-A BranchBound)".into(),
            EditabilityClass::BranchBound,
            Some(binding.span),
        ));
    }

    let mut cursor = arg_list.walk();
    let target_kw = arg_list.named_children(&mut cursor).find(|child| {
        child.kind() == "keyword_argument"
            && child
                .child_by_field_name("name")
                .is_some_and(|n| node_text(n, ctx.parse_src) == param_name)
    });

    let Some(kw_node) = target_kw else {
        return Ok(Vec::new()); // Already absent -> idempotent no-op.
    };

    // Guard the target kwarg's value expression under Option A (e.g. EnvRead, DictLookup,
    // SingleConstRef, ComplexExpr) so custom user Python code is never silently deleted.
    if let Some(val_node) = kw_node.child_by_field_name("value") {
        let editability =
            classify_expression(val_node, ctx.parse_src, ctx.symbols, call_scope, None);
        if editability.is_protected() {
            let val_full_span = ByteRange::new(
                val_node.start_byte() + ctx.bom_offset,
                val_node.end_byte() + ctx.bom_offset,
            );
            return Err((
                format!(
                    "Keyword argument `{param_name}` value is protected by Option A ({editability:?})"
                ),
                editability,
                Some(val_full_span),
            ));
        }
    }

    Ok(build_remove_arg_edits(ctx, arg_list, kw_node))
}

fn build_insert_kwarg_edits(
    ctx: &PatchCtx<'_, '_>,
    call_node: Node<'_>,
    arg_list: Node<'_>,
    kw_text: &str,
) -> Vec<TextEdit> {
    let mut named_args: Vec<Node<'_>> = Vec::new();
    let mut open_paren: Option<Node<'_>> = None;
    let mut close_paren: Option<Node<'_>> = None;
    let mut last_comma_after_last_arg: Option<Node<'_>> = None;

    let mut cursor = arg_list.walk();
    for child in arg_list.children(&mut cursor) {
        match child.kind() {
            "(" => open_paren = Some(child),
            ")" => close_paren = Some(child),
            "," => {
                if !named_args.is_empty() {
                    last_comma_after_last_arg = Some(child);
                }
            }
            "comment" => {}
            _ if child.is_named() => {
                named_args.push(child);
                last_comma_after_last_arg = None;
            }
            _ => {}
        }
    }

    let (Some(open), Some(close)) = (open_paren, close_paren) else {
        return Vec::new();
    };

    // Case 1: Empty argument list `f()` or comment-only `f(\n    # keep\n)`.
    if named_args.is_empty() {
        let interior = &ctx.parse_src[open.end_byte()..close.start_byte()];
        if interior.trim().is_empty() {
            return vec![ctx.to_full_edit(open.end_byte(), close.start_byte(), kw_text.to_string())];
        }
        // Preserve comments inside the paren interior using a zero-length insertion!
        let nl = ctx.style.line_ending.as_str();
        let call_line = call_node.start_position().row + 1;
        let call_rng = ctx.line_index.line_content_range(call_line, ctx.parse_src);
        let call_indent: String = ctx.parse_src[call_rng.start..call_rng.end]
            .chars()
            .take_while(|&c| c == ' ' || c == '\t')
            .collect();
        let arg_indent = format!("{call_indent}{}", ctx.style.indent_unit());
        let trailing = if ctx.style.trailing_comma { "," } else { "" };
        let close_line = close.start_position().row + 1;
        let close_line_start = ctx
            .line_index
            .line_content_range(close_line, ctx.parse_src)
            .start;
        if close_line_start >= open.end_byte() && close_line_start <= close.start_byte() {
            return vec![ctx.to_full_edit(
                close_line_start,
                close_line_start,
                format!("{arg_indent}{kw_text}{trailing}{nl}"),
            )];
        }
        return vec![ctx.to_full_edit(
            close.start_byte(),
            close.start_byte(),
            format!("{nl}{arg_indent}{kw_text}{trailing}{nl}{call_indent}"),
        )];
    }

    let last_arg = *named_args.last().unwrap();
    let is_multiline = arg_list.start_position().row < arg_list.end_position().row;

    // Case 2: Single-line call `f(a=1)` or `f(a=1, )`.
    if !is_multiline {
        if let Some(comma) = last_comma_after_last_arg {
            return vec![ctx.to_full_edit(
                comma.end_byte(),
                comma.end_byte(),
                format!(" {kw_text},"),
            )];
        }
        return vec![ctx.to_full_edit(
            last_arg.end_byte(),
            last_arg.end_byte(),
            format!(", {kw_text}"),
        )];
    }

    // Case 3: Multiline call — preserve indentation, neighbor inline comments, trailing comma, and CRLF/LF!
    let nl = ctx.style.line_ending.as_str();
    let last_arg_end_line = last_arg.end_position().row + 1;
    let last_arg_start_line = last_arg.start_position().row + 1;
    let arg_indent = {
        let line_rng = ctx
            .line_index
            .line_content_range(last_arg_start_line, ctx.parse_src);
        let indent: String = ctx.parse_src[line_rng.start..line_rng.end]
            .chars()
            .take_while(|&c| c == ' ' || c == '\t')
            .collect();
        if indent.is_empty() {
            let call_line = call_node.start_position().row + 1;
            let call_rng = ctx.line_index.line_content_range(call_line, ctx.parse_src);
            let call_indent: String = ctx.parse_src[call_rng.start..call_rng.end]
                .chars()
                .take_while(|&c| c == ' ' || c == '\t')
                .collect();
            format!("{call_indent}{}", ctx.style.indent_unit())
        } else {
            indent
        }
    };

    let last_line_end = ctx
        .line_index
        .line_content_range(last_arg_end_line, ctx.parse_src)
        .end;
    let close_on_last_arg_line = last_arg.end_position().row == close.start_position().row;

    if close_on_last_arg_line {
        // Closing `)` shares the last argument's line (`f(\n    a=1)`): insert BEFORE `)`!
        if let Some(comma) = last_comma_after_last_arg {
            return vec![ctx.to_full_edit(
                comma.end_byte(),
                comma.end_byte(),
                format!("{nl}{arg_indent}{kw_text}"),
            )];
        }
        return vec![ctx.to_full_edit(
            last_arg.end_byte(),
            last_arg.end_byte(),
            format!(",{nl}{arg_indent}{kw_text}"),
        )];
    }

    if last_comma_after_last_arg.is_some() {
        // This call already uses a trailing comma on its last argument; preserve that trailing comma
        // on the newly inserted argument, placing the new line after any inline comment!
        vec![ctx.to_full_edit(
            last_line_end,
            last_line_end,
            format!("{nl}{arg_indent}{kw_text},"),
        )]
    } else {
        // Previous arg had NO trailing comma (call style uses no trailing comma).
        let after_arg_on_line = &ctx.parse_src[last_arg.end_byte()..last_line_end];
        if after_arg_on_line.trim().is_empty() {
            vec![ctx.to_full_edit(
                last_arg.end_byte(),
                last_arg.end_byte(),
                format!(",{nl}{arg_indent}{kw_text}"),
            )]
        } else {
            // Inline comment sits between `last_arg.end_byte()` and `last_line_end`:
            // insert `,` before the comment and the new argument on the next line after the comment!
            vec![
                ctx.to_full_edit(last_arg.end_byte(), last_arg.end_byte(), ",".to_string()),
                ctx.to_full_edit(
                    last_line_end,
                    last_line_end,
                    format!("{nl}{arg_indent}{kw_text}"),
                ),
            ]
        }
    }
}

fn build_remove_arg_edits(
    ctx: &PatchCtx<'_, '_>,
    arg_list: Node<'_>,
    target: Node<'_>,
) -> Vec<TextEdit> {
    let mut items: Vec<Node<'_>> = Vec::new();
    let mut cursor = arg_list.walk();
    for child in arg_list.named_children(&mut cursor) {
        if child.kind() != "comment" {
            items.push(child);
        }
    }
    let Some(idx) = items.iter().position(|n| n.id() == target.id()) else {
        return Vec::new();
    };

    let is_multiline = arg_list.start_position().row < arg_list.end_position().row;
    let shares_line_with_prev =
        idx > 0 && items[idx - 1].end_position().row == target.start_position().row;
    let shares_line_with_next =
        idx + 1 < items.len() && items[idx + 1].start_position().row == target.end_position().row;
    let open_paren_on_same_line = arg_list.start_position().row == target.start_position().row;
    let close_paren_on_same_line = arg_list.end_position().row == target.end_position().row;

    // Multiline call where target owns its own line(s) (neither `(` nor `)` sits on target's line):
    // delete the full line(s) cleanly!
    if is_multiline
        && !shares_line_with_prev
        && !shares_line_with_next
        && !open_paren_on_same_line
        && !close_paren_on_same_line
    {
        let start_line = target.start_position().row + 1;
        let line_start = ctx
            .line_index
            .line_content_range(start_line, ctx.parse_src)
            .start;
        let bytes = ctx.parse_src.as_bytes();
        let mut end = target.end_byte();
        while end < bytes.len() && bytes[end] != b'\n' {
            end += 1;
        }
        if end < bytes.len() && bytes[end] == b'\n' {
            end += 1;
        }
        return vec![ctx.to_full_edit(line_start, end, String::new())];
    }

    // Multiline last item sharing its line with closing `)` (`f(\n    a=1, # keep\n    b=2)`):
    // delete only `target` (and optional trailing comma) from its line start so `)` and prev comments survive!
    if is_multiline
        && close_paren_on_same_line
        && !open_paren_on_same_line
        && !shares_line_with_prev
        && !shares_line_with_next
    {
        let start_line = target.start_position().row + 1;
        let line_start = ctx
            .line_index
            .line_content_range(start_line, ctx.parse_src)
            .start;
        let bytes = ctx.parse_src.as_bytes();
        let mut end = target.end_byte();
        while end < bytes.len() && matches!(bytes[end], b' ' | b'\t' | b',') {
            end += 1;
        }
        return vec![ctx.to_full_edit(line_start, end, String::new())];
    }

    // Single-line (or shared-line) removal.
    let bytes = ctx.parse_src.as_bytes();
    if items.len() == 1 {
        let mut end = target.end_byte();
        while end < bytes.len() && matches!(bytes[end], b' ' | b'\t' | b',') {
            end += 1;
        }
        return vec![ctx.to_full_edit(target.start_byte(), end, String::new())];
    }

    if idx + 1 < items.len() {
        // Delete `target, ` up to start of next item.
        let next = items[idx + 1];
        return vec![ctx.to_full_edit(target.start_byte(), next.start_byte(), String::new())];
    }

    // Last item on single line: delete from end of previous item (including `, `) through target (and optional trailing `,`).
    let prev = items[idx - 1];
    let mut end = target.end_byte();
    let mut scan = end;
    while scan < bytes.len() && matches!(bytes[scan], b' ' | b'\t') {
        scan += 1;
    }
    if scan < bytes.len() && bytes[scan] == b',' {
        end = scan + 1;
    }
    vec![ctx.to_full_edit(prev.end_byte(), end, String::new())]
}

fn patch_set_translation(
    ctx: &PatchCtx<'_, '_>,
    binding: &ScriptEntityBinding,
    translation_m: [f64; 3],
) -> Result<Vec<TextEdit>, PatchErr> {
    if matches!(
        binding.editability,
        EditabilityClass::Unmapped
            | EditabilityClass::LoopGenerated
            | EditabilityClass::HelperIndirected
            | EditabilityClass::BranchBound
            | EditabilityClass::EnvRead
            | EditabilityClass::DictLookup
            | EditabilityClass::UnpackedKwargs
    ) {
        return Err((
            format!(
                "Translation target is protected by Option A ({:?})",
                binding.editability
            ),
            binding.editability.clone(),
            Some(binding.value_span),
        ));
    }

    let target_range = if !binding.value_span.is_empty() {
        binding.value_span
    } else {
        binding.span
    };
    let raw_node = ctx.node_at_full_range(target_range).ok_or_else(|| {
        (
            "Cannot locate geometry CST node for translation".into(),
            EditabilityClass::Unmapped,
            Some(target_range),
        )
    })?;

    let scope = scope_for_node(raw_node, ctx.parse_src);
    if scope.in_loop {
        return Err((
            "Geometry expression is inside a loop (Option-A LoopGenerated)".into(),
            EditabilityClass::LoopGenerated,
            Some(target_range),
        ));
    }
    if scope.in_helper {
        return Err((
            "Geometry expression is inside a helper function (Option-A HelperIndirected)".into(),
            EditabilityClass::HelperIndirected,
            Some(target_range),
        ));
    }
    if scope.in_branch {
        return Err((
            "Geometry expression is inside a conditional branch (Option-A BranchBound)".into(),
            EditabilityClass::BranchBound,
            Some(target_range),
        ));
    }

    // If `raw_node` is a wrapper call like `study.geometry(shape, name=...)`, unwrap
    // to its inner shape expression so we never produce invalid `study.geometry(...).translate(...)`.
    let node = unwrap_geometry_wrapper_arg(raw_node, ctx.parse_src).unwrap_or(raw_node);

    let is_zero = translation_m[0] == 0.0 && translation_m[1] == 0.0 && translation_m[2] == 0.0;

    // Check if `node` IS a `.translate(...)` call, is the receiver `inner` of `inner.translate(...)`,
    // or is the tuple argument of `.translate((dx, dy, dz))`.
    let translate_call = find_enclosing_translate_call(node, ctx.parse_src);

    if let Some(call) = translate_call {
        let Some(func) = call.child_by_field_name("function") else {
            return Err((
                "Malformed .translate() call missing function node".into(),
                EditabilityClass::ComplexExpr,
                Some(target_range),
            ));
        };
        let Some(inner) = func.child_by_field_name("object") else {
            return Err((
                "Malformed .translate() call missing receiver expression".into(),
                EditabilityClass::ComplexExpr,
                Some(target_range),
            ));
        };

        if is_zero {
            // Option-A guard: classify EVERY argument inside `.translate(...)` BEFORE deleting
            // so custom user expressions like `.translate(offset_from_config())` or
            // `.translate((0.0, 0.0, RING_CENTER_Z))` are NEVER silently deleted!
            if let Some(arg_list) = call.child_by_field_name("arguments") {
                let mut cursor = arg_list.walk();
                for child in arg_list.named_children(&mut cursor) {
                    match child.kind() {
                        "comment" => continue,
                        "dictionary_splat" => {
                            let span = ByteRange::new(
                                child.start_byte() + ctx.bom_offset,
                                child.end_byte() + ctx.bom_offset,
                            );
                            return Err((
                                "Cannot unwrap .translate(**kwargs): Option-A UnpackedKwargs".into(),
                                EditabilityClass::UnpackedKwargs,
                                Some(span),
                            ));
                        }
                        "keyword_argument" => {
                            if let Some(val) = child.child_by_field_name("value") {
                                let class = classify_expression(
                                    val,
                                    ctx.parse_src,
                                    ctx.symbols,
                                    scope,
                                    None,
                                );
                                if class.is_protected() {
                                    let span = ByteRange::new(
                                        val.start_byte() + ctx.bom_offset,
                                        val.end_byte() + ctx.bom_offset,
                                    );
                                    return Err((
                                        format!(
                                            "Cannot unwrap .translate(): argument is protected by Option A ({class:?})"
                                        ),
                                        class,
                                        Some(span),
                                    ));
                                }
                            }
                        }
                        _ => {
                            let class = classify_expression(
                                child,
                                ctx.parse_src,
                                ctx.symbols,
                                scope,
                                None,
                            );
                            if class.is_protected() {
                                let span = ByteRange::new(
                                    child.start_byte() + ctx.bom_offset,
                                    child.end_byte() + ctx.bom_offset,
                                );
                                return Err((
                                    format!(
                                        "Cannot unwrap .translate(): argument is protected by Option A ({class:?})"
                                    ),
                                    class,
                                    Some(span),
                                ));
                            }
                        }
                    }
                }
            }

            // Unwrap `.translate(...)`!
            // If inner is `(a - b)` and the call's parent doesn't require parens, unwrap cleanly to `a - b`.
            // Keep outer parens for multiline binary expressions in assignments/returns/statements
            // where Python requires explicit parens for line continuation.
            let inner_expr = unwrap_parens(inner);
            let is_single_line =
                inner_expr.start_position().row == inner_expr.end_position().row;
            let parent_allows_unwrap = call.parent().is_some_and(|p| match p.kind() {
                "argument_list" | "keyword_argument" => true,
                "assignment" | "return_statement" | "expression_statement" => is_single_line,
                _ => false,
            });
            let strip_outer_parens = inner.kind() == "parenthesized_expression"
                && inner_expr.kind() == "binary_operator"
                && parent_allows_unwrap;
            if strip_outer_parens {
                // Remove leading `(` and trailing `).translate(...)`.
                return Ok(vec![
                    ctx.to_full_edit(inner.start_byte(), inner_expr.start_byte(), String::new()),
                    ctx.to_full_edit(inner_expr.end_byte(), call.end_byte(), String::new()),
                ]);
            }
            return Ok(vec![ctx.to_full_edit(
                inner.end_byte(),
                call.end_byte(),
                String::new(),
            )]);
        }

        // Non-zero update to existing `.translate(...)`: patch its argument in place!
        if let Some(arg_list) = call.child_by_field_name("arguments") {
            let mut pos_args = Vec::new();
            let mut cursor = arg_list.walk();
            for child in arg_list.named_children(&mut cursor) {
                if child.kind() != "comment" {
                    pos_args.push(child);
                }
            }
            let arr_val = Value::Array(
                translation_m
                    .iter()
                    .map(|&v| {
                        serde_json::Number::from_f64(if v == 0.0 { 0.0 } else { v })
                            .map(Value::Number)
                            .unwrap_or(Value::Null)
                    })
                    .collect(),
            );
            if pos_args.len() == 1 {
                return patch_single_expr_node(ctx, pos_args[0], &arr_val);
            } else if pos_args.len() == 3 {
                let mut edits = Vec::new();
                for (arg_n, val) in pos_args
                    .iter()
                    .zip(arr_val.as_array().unwrap().iter())
                {
                    edits.extend(patch_single_expr_node(ctx, *arg_n, val)?);
                }
                return Ok(edits);
            }
        }
        return Err((
            "Existing .translate() call has unsupported argument shape".into(),
            EditabilityClass::ComplexExpr,
            Some(target_range),
        ));
    }

    // Geometry expression does not have `.translate(...)` yet.
    if is_zero {
        return Ok(Vec::new());
    }

    let dx = format_clean_float(translation_m[0], true)
        .map_err(|e| (e, EditabilityClass::ComplexExpr, Some(target_range)))?;
    let dy = format_clean_float(translation_m[1], true)
        .map_err(|e| (e, EditabilityClass::ComplexExpr, Some(target_range)))?;
    let dz = format_clean_float(translation_m[2], true)
        .map_err(|e| (e, EditabilityClass::ComplexExpr, Some(target_range)))?;
    let suffix = format!(".translate(({dx}, {dy}, {dz}))");

    if matches!(node.kind(), "binary_operator" | "unary_operator") {
        // Wrap binary CSG expression safely: `a - b` -> `(a - b).translate((dx, dy, dz))`.
        Ok(vec![
            ctx.to_full_edit(node.start_byte(), node.start_byte(), "(".to_string()),
            ctx.to_full_edit(node.end_byte(), node.end_byte(), format!("){suffix}")),
        ])
    } else {
        Ok(vec![ctx.to_full_edit(
            node.end_byte(),
            node.end_byte(),
            suffix,
        )])
    }
}

fn unwrap_geometry_wrapper_arg<'tree>(node: Node<'tree>, source: &str) -> Option<Node<'tree>> {
    if node.kind() != "call" {
        return None;
    }
    let func = node.child_by_field_name("function")?;
    let callee = compact_dotted_text(func, source);
    let leaf = callee.rsplit('.').next().unwrap_or("");
    if !matches!(
        leaf,
        "geometry" | "geometry_object" | "antenna_object" | "add_magnet" | "solid"
    ) {
        return None;
    }
    let arg_list = node.child_by_field_name("arguments")?;
    let mut first_pos: Option<Node<'tree>> = None;
    let mut cursor = arg_list.walk();
    for child in arg_list.named_children(&mut cursor) {
        match child.kind() {
            "comment" | "dictionary_splat" => {}
            "keyword_argument" => {
                if let Some(name) = child.child_by_field_name("name") {
                    if matches!(node_text(name, source), "shape" | "geometry") {
                        return child.child_by_field_name("value");
                    }
                }
            }
            _ => {
                if first_pos.is_none() {
                    first_pos = Some(child);
                }
            }
        }
    }
    first_pos
}

fn find_enclosing_translate_call<'tree>(node: Node<'tree>, source: &str) -> Option<Node<'tree>> {
    if is_translate_call(node, source) {
        return Some(node);
    }
    let parent = node.parent()?;
    // Case 1: `node` is the receiver object in `node.translate(...)` (or `(node).translate(...)`).
    if parent.kind() == "attribute" {
        if let Some(grand) = parent.parent() {
            if is_translate_call(grand, source) {
                return Some(grand);
            }
        }
    } else if parent.kind() == "parenthesized_expression" {
        if let Some(attr) = parent.parent().filter(|n| n.kind() == "attribute") {
            if let Some(grand) = attr.parent() {
                if is_translate_call(grand, source) {
                    return Some(grand);
                }
            }
        }
    }
    // Case 2: `node` is an argument inside `.translate(...)`.
    if parent.kind() == "argument_list" {
        if let Some(grand) = parent.parent() {
            if is_translate_call(grand, source) {
                return Some(grand);
            }
        }
    }
    None
}

fn is_translate_call(node: Node<'_>, source: &str) -> bool {
    if node.kind() != "call" {
        return false;
    }
    node.child_by_field_name("function")
        .filter(|f| f.kind() == "attribute")
        .and_then(|f| f.child_by_field_name("attribute"))
        .is_some_and(|a| node_text(a, source) == "translate")
}

fn find_ancestor_of_kind<'tree>(mut node: Node<'tree>, kind: &str) -> Option<Node<'tree>> {
    loop {
        if node.kind() == kind {
            return Some(node);
        }
        node = node.parent()?;
    }
}

fn scope_for_node(mut node: Node<'_>, source: &str) -> ScopeContext {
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

fn spans_collide(edit_span: ByteRange, edited: ByteRange) -> bool {
    edit_span.overlaps(&edited)
        || (edit_span.is_empty() && edited.contains_inclusive(edit_span.start))
        || (edited.is_empty() && edit_span.contains_inclusive(edited.start))
}

fn normalize_and_coalesce_edits(tagged: Vec<(usize, TextEdit)>) -> (Vec<TextEdit>, Vec<usize>) {
    let mut out: Vec<(usize, TextEdit)> = Vec::with_capacity(tagged.len());
    for (op_idx, edit) in tagged {
        // Deduplicate exact identical edits (e.g. two ops editing the same constant definition to the same value).
        if out.iter().any(|(_, existing)| existing == &edit) {
            continue;
        }
        // Coalesce pure insertions at the exact same byte offset (e.g. multiple InsertEntity ops at one anchor).
        if edit.byte_start == edit.byte_end {
            if let Some((_, existing)) = out
                .iter_mut()
                .find(|(_, e)| e.byte_start == e.byte_end && e.byte_start == edit.byte_start)
            {
                existing.replacement.push_str(&edit.replacement);
                continue;
            }
        }
        out.push((op_idx, edit));
    }

    out.sort_by_key(|(_, e)| (e.byte_start, e.byte_end));
    let mut edits = Vec::with_capacity(out.len());
    let mut op_indices = Vec::with_capacity(out.len());
    for (op_idx, edit) in out {
        op_indices.push(op_idx);
        edits.push(edit);
    }
    (edits, op_indices)
}
