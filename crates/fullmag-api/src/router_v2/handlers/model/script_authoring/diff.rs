//! Structural `SceneDocument` diffing to surgical [`ScenePatchOp`]s,
//! [`SubprocessDomainFragmentProvider`] bridging into `helper.py render-domain-fragment`,
//! and local asset/import dependency fingerprinting for Task 7 `Compute` verification.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use fullmag_authoring::SceneDocument;
use fullmag_script_cst::{
    ConstEditStrategy, DetectedStyle, DomainFragmentProvider, EditabilityClass, RuntimeCallSite,
    ScenePatchOp, ScriptEntityBinding, ScriptSurface, UnpatchableItem,
};
use serde_json::{json, Value};

/// Real Rust -> Python bridge invoking `python -m fullmag.runtime.helper render-domain-fragment`
/// ONLY when a surgical patch includes [`ScenePatchOp::InsertEntity`].
/// Never invoked for scalar/kwarg/transform/delete in-place edits (R1).
pub(crate) struct SubprocessDomainFragmentProvider {
    repo_root: PathBuf,
    workspace_root: PathBuf,
}

impl SubprocessDomainFragmentProvider {
    pub(crate) fn new(repo_root: PathBuf, workspace_root: PathBuf) -> Self {
        Self {
            repo_root,
            workspace_root,
        }
    }
}

impl DomainFragmentProvider for SubprocessDomainFragmentProvider {
    fn render_fragment(
        &self,
        domain: &str,
        payload: &Value,
        surface: ScriptSurface,
        style: &DetectedStyle,
    ) -> Result<String, String> {
        let surface_str = match surface {
            ScriptSurface::StudyBuilder => "study",
            ScriptSurface::FlatModule => "flat",
            ScriptSurface::DefBuild => "build_fn",
        };
        let style_json = serde_json::to_value(style)
            .map_err(|error| format!("failed to serialize DetectedStyle: {error}"))?;
        crate::script::run_render_domain_fragment_helper(
            &self.repo_root,
            &self.workspace_root,
            domain,
            payload,
            surface_str,
            &style_json,
        )
    }
}

/// Result of structurally diffing two [`SceneDocument`] revisions (`base` -> `target`).
/// Any physical/authoring scene difference that cannot be lowered into an explicit
/// [`ScenePatchOp`] is recorded fail-closed in `unmapped_diffs` so `/patch` can NEVER
/// silently drop edits or report a false `rebase_safe: true`.
pub(crate) struct SceneDiffPlan {
    pub ops: Vec<ScenePatchOp>,
    pub unmapped_diffs: Vec<UnpatchableItem>,
}

fn unmapped_scene_diff(
    entity_id: Option<String>,
    field_path: impl Into<String>,
    reason: impl Into<String>,
) -> UnpatchableItem {
    UnpatchableItem {
        op_index: 0,
        scope: "base".to_string(),
        entity_id,
        field_path: field_path.into(),
        reason: reason.into(),
        editability: EditabilityClass::Unmapped,
        span: None,
        line: None,
    }
}

/// Derive a deterministic sequence of surgical [`ScenePatchOp`]s plus any residual
/// fail-closed [`UnpatchableItem`]s representing the full diff between `base` and `target`.
pub(crate) fn diff_scenes_to_patch_ops(
    base: &SceneDocument,
    target: &SceneDocument,
    known_bindings: &[ScriptEntityBinding],
    const_strategy: ConstEditStrategy,
    force_override: bool,
) -> SceneDiffPlan {
    let mut ops = Vec::new();
    let mut unmapped_diffs = Vec::new();

    // 1. Study-level execution/field settings.
    if base.study.requested_backend != target.study.requested_backend {
        let field_path = resolve_bound_field_path_candidates(
            known_bindings,
            "base",
            None,
            &["study.backend", "runtime_solver.backend", "engine"],
        );
        ops.push(ScenePatchOp::UpdateValue {
            scope: "base".to_string(),
            entity_id: None,
            field_path,
            value: Value::String(target.study.requested_backend.clone()),
            const_strategy,
            force_override,
        });
    }
    if base.study.requested_device != target.study.requested_device {
        let field_path = resolve_bound_field_path_candidates(
            known_bindings,
            "base",
            None,
            &["study.device", "runtime_solver.spec", "runtime_solver.device", "device"],
        );
        ops.push(ScenePatchOp::UpdateValue {
            scope: "base".to_string(),
            entity_id: None,
            field_path,
            value: Value::String(target.study.requested_device.clone()),
            const_strategy,
            force_override,
        });
    }
    if base.study.requested_precision != target.study.requested_precision {
        let field_path = resolve_bound_field_path_candidates(
            known_bindings,
            "base",
            None,
            &["study.device", "runtime_solver.precision", "runtime_solver.spec", "device"],
        );
        ops.push(ScenePatchOp::SetKwarg {
            scope: "base".to_string(),
            entity_id: None,
            field_path,
            param_name: "precision".to_string(),
            value: Value::String(target.study.requested_precision.clone()),
            switch_alias: false,
            const_strategy,
            force_override,
        });
    }
    let before = base.study.fem_magnetization_order;
    let after = target.study.fem_magnetization_order;
    if before != after {
        // Older static snapshots used the parameter name, unlike runtime provenance.
        let field_path = resolve_bound_field_path_candidates(
            known_bindings,
            "base",
            None,
            &[
                "fem_magnetization_order",
                "study.fem_magnetization_order",
                "runtime_solver.order",
            ],
        );
        let mut order_bindings = known_bindings
            .iter()
            .filter(|b| b.scope == "base" && b.entity_id.is_none() && b.field_path == field_path)
            .peekable();
        let bound = order_bindings.peek().is_some();
        // A pre-metadata keyword binding can cover the entire argument list. Never
        // let UpdateValue treat that as a missing kwarg and append a second setting.
        let scalar_spans = order_bindings.all(|b| b.value_span.end < b.span.end);
        match (before, after, bound) {
            (Some(_), Some(order @ (1 | 2)), true) if scalar_spans => {
                ops.push(ScenePatchOp::UpdateValue {
                    scope: "base".into(),
                    entity_id: None,
                    field_path,
                    value: json!(order),
                    const_strategy,
                    force_override,
                });
            }
            (None, Some(order @ (1 | 2)), false) => ops.push(ScenePatchOp::InsertEntity {
                domain: "runtime_solver".into(),
                payload: json!({"include_study_header": false, "fem_magnetization_order": order}),
            }),
            _ => unmapped_diffs.push(unmapped_scene_diff(
                None,
                "study.fem_magnetization_order",
                "Cannot safely match the FEM magnetization order to the applied script. Edit or reapply the script.",
            )),
        }
    }

    for (field, before, after) in [
        (
            "fem_geometry_order",
            base.study.fem_geometry_order.map(|v| json!(v)),
            target.study.fem_geometry_order.map(|v| json!(v)),
        ),
        (
            "fem_p2_formulation",
            base.study.fem_p2_formulation.map(|v| json!(v)),
            target.study.fem_p2_formulation.map(|v| json!(v)),
        ),
    ] {
        if before == after {
            continue;
        }
        // Never patch generic "order" or "formulation" bindings. They can
        // refer to another discretization or to a different physical model.
        let qualified = format!("study.{field}");
        let field_path = resolve_bound_field_path_candidates(
            known_bindings, "base", None, &[field, &qualified],
        );
        let mut bindings = known_bindings
            .iter()
            .filter(|b| b.scope == "base" && b.entity_id.is_none() && b.field_path == field_path)
            .peekable();
        let bound = bindings.peek().is_some();
        let scalar_spans = bindings.all(|b| b.value_span.end < b.span.end);
        match (before, after, bound) {
            (Some(_), Some(value), true) if scalar_spans => {
                ops.push(ScenePatchOp::UpdateValue {
                    scope: "base".into(),
                    entity_id: None,
                    field_path,
                    value,
                    const_strategy,
                    force_override,
                });
            }
            (None, Some(value), false) => ops.push(ScenePatchOp::InsertEntity {
                domain: "runtime_solver".into(),
                payload: json!({"include_study_header": false, (field): value}),
            }),
            _ => unmapped_diffs.push(unmapped_scene_diff(
                None,
                qualified,
                format!("Cannot safely match {field} to the applied script. Edit or reapply the script."),
            )),
        }
    }

    // Index materials by id for object material diffing and residual audit.
    let base_materials: BTreeMap<&str, Value> = base
        .materials
        .iter()
        .filter_map(|mat| {
            serde_json::to_value(&mat.properties)
                .ok()
                .map(|val| (mat.id.as_str(), val))
        })
        .collect();
    let target_materials: BTreeMap<&str, Value> = target
        .materials
        .iter()
        .filter_map(|mat| {
            serde_json::to_value(&mat.properties)
                .ok()
                .map(|val| (mat.id.as_str(), val))
        })
        .collect();

    let base_objects: BTreeMap<&str, &fullmag_authoring::SceneObject> =
        base.objects.iter().map(|obj| (obj.id.as_str(), obj)).collect();
    let target_objects: BTreeMap<&str, &fullmag_authoring::SceneObject> = target
        .objects
        .iter()
        .map(|obj| (obj.id.as_str(), obj))
        .collect();

    // Track materials fully accounted for by object ops so residual material diffing
    // flags orphaned or non-properties material edits without false positives.
    let mut handled_material_props: BTreeSet<String> = BTreeSet::new();
    let mut handled_material_lifecycle: BTreeSet<String> = BTreeSet::new();

    // 2. Deleted objects (run 10-surface cross-reference scan; never auto-cascade).
    for (id, base_obj) in &base_objects {
        if !target_objects.contains_key(id) {
            handled_material_lifecycle.insert(base_obj.material_ref.clone());
            let mut region_ids: Vec<String> = base_obj
                .regions
                .iter()
                .map(|r| r.region_id.clone())
                .collect();
            for rid in &base_obj.allocated_region_ids {
                if !region_ids.contains(rid) {
                    region_ids.push(rid.clone());
                }
            }
            ops.push(ScenePatchOp::DeleteEntity {
                entity_id: resolve_bound_entity_id(base_obj, known_bindings),
                handle_var: None,
                region_ids,
                confirmed_cascade: false,
            });
        }
    }

    // 3. Added or modified objects.
    for target_obj in &target.objects {
        let Some(base_obj) = base_objects.get(target_obj.id.as_str()) else {
            handled_material_lifecycle.insert(target_obj.material_ref.clone());
            let mut obj_unmapped: Vec<UnpatchableItem> = Vec::new();
            let mut mat_map = serde_json::Map::new();
            if let Some(Value::Object(props)) = target_materials.get(target_obj.material_ref.as_str())
            {
                for (raw_key, val) in props {
                    if val.is_null() {
                        continue;
                    }
                    if let Some(emit_key) = insert_emittable_material_attr(raw_key) {
                        mat_map.insert(emit_key.to_string(), val.clone());
                    } else {
                        obj_unmapped.push(unmapped_scene_diff(
                            Some(target_obj.id.clone()),
                            format!("material.{raw_key}"),
                            format!(
                                "Added object `{}` carries material property `{raw_key}` not covered by surgical object insert",
                                target_obj.id
                            ),
                        ));
                    }
                }
            }
            // Fail closed on any non-default physical/authoring field on the added
            // SceneObject not emitted by the `geometry_materials` insert fragment
            // (transform, regions, magnetization_ref, physics_stack, mesh overrides,
            // spatial material parameter fields, absorbing_boundary, imported geometry assets).
            collect_unemitted_added_object_fields(target_obj, &mut obj_unmapped);
            if !obj_unmapped.is_empty() {
                unmapped_diffs.extend(obj_unmapped);
                continue;
            }
            let payload = json!({
                "objects": [{
                    "id": target_obj.id,
                    "name": target_obj.name,
                    "role": target_obj.role,
                    "region_name": target_obj.region_name,
                    "geometry": {
                        "geometry_kind": target_obj.geometry.geometry_kind,
                        "geometry_params": target_obj.geometry.geometry_params,
                    },
                    "material": Value::Object(mat_map),
                }]
            });
            ops.push(ScenePatchOp::InsertEntity {
                domain: "geometry_materials".to_string(),
                payload,
            });
            continue;
        };

        let bound_entity_id = resolve_bound_entity_id(target_obj, known_bindings);

        // 3a. Material property changes on this object (including cleared-to-null properties).
        if base_obj.material_ref != target_obj.material_ref {
            unmapped_diffs.push(unmapped_scene_diff(
                Some(bound_entity_id.clone()),
                "material_ref",
                format!(
                    "Changing `material_ref` (`{}` -> `{}`) cannot be surgically patched automatically",
                    base_obj.material_ref, target_obj.material_ref
                ),
            ));
        } else if let (Some(Value::Object(base_props)), Some(Value::Object(target_props))) = (
            base_materials.get(base_obj.material_ref.as_str()),
            target_materials.get(target_obj.material_ref.as_str()),
        ) {
            handled_material_props.insert(target_obj.material_ref.clone());
            let all_keys: BTreeSet<&str> = base_props
                .keys()
                .chain(target_props.keys())
                .map(String::as_str)
                .collect();
            for raw_key in all_keys {
                let base_val = base_props.get(raw_key).filter(|v| !v.is_null());
                let target_val = target_props.get(raw_key).filter(|v| !v.is_null());
                if base_val == target_val {
                    continue;
                }
                let attr = canonical_dsl_material_attr(raw_key);
                let field_path = resolve_bound_field_path(
                    known_bindings,
                    "base",
                    Some(bound_entity_id.as_str()),
                    attr,
                );
                if let Some(next_val) = target_val {
                    ops.push(ScenePatchOp::UpdateValue {
                        scope: "base".to_string(),
                        entity_id: Some(bound_entity_id.clone()),
                        field_path,
                        value: next_val.clone(),
                        const_strategy,
                        force_override,
                    });
                } else {
                    unmapped_diffs.push(unmapped_scene_diff(
                        Some(bound_entity_id.clone()),
                        field_path,
                        format!(
                            "Clearing material property `{attr}` requires editing the script directly"
                        ),
                    ));
                }
            }
        }

        // 3b. Geometry kind & parameter changes (e.g., Box size / Cylinder radius / height).
        let mut geom_params_handled = false;
        if base_obj.geometry.geometry_kind != target_obj.geometry.geometry_kind {
            unmapped_diffs.push(unmapped_scene_diff(
                Some(bound_entity_id.clone()),
                "geometry.geometry_kind",
                format!(
                    "Changing geometry kind (`{}` -> `{}`) cannot be surgically patched in place",
                    base_obj.geometry.geometry_kind, target_obj.geometry.geometry_kind
                ),
            ));
        } else if base_obj.geometry.geometry_params != target_obj.geometry.geometry_params {
            if let (Some(base_map), Some(target_map)) = (
                base_obj.geometry.geometry_params.as_object(),
                target_obj.geometry.geometry_params.as_object(),
            ) {
                geom_params_handled = true;
                let all_keys: BTreeSet<&str> = base_map
                    .keys()
                    .chain(target_map.keys())
                    .map(String::as_str)
                    .collect();
                for key in all_keys {
                    let b_val = base_map.get(key).filter(|v| !v.is_null());
                    let t_val = target_map.get(key).filter(|v| !v.is_null());
                    if b_val == t_val {
                        continue;
                    }
                    if let Some(next_val) = t_val {
                        let geom_dot = format!("geometry.{key}");
                        let gm_dot = format!("geometry_materials.{key}");
                        let field_path = resolve_bound_field_path_candidates(
                            known_bindings,
                            "base",
                            Some(bound_entity_id.as_str()),
                            &[geom_dot.as_str(), gm_dot.as_str(), "geometry"],
                        );
                        ops.push(ScenePatchOp::UpdateValue {
                            scope: "base".to_string(),
                            entity_id: Some(bound_entity_id.clone()),
                            field_path,
                            value: next_val.clone(),
                            const_strategy,
                            force_override,
                        });
                    } else {
                        unmapped_diffs.push(unmapped_scene_diff(
                            Some(bound_entity_id.clone()),
                            format!("geometry.{key}"),
                            format!(
                                "Clearing geometry parameter `geometry.{key}` cannot be surgically patched automatically"
                            ),
                        ));
                    }
                }
            } else {
                unmapped_diffs.push(unmapped_scene_diff(
                    Some(bound_entity_id.clone()),
                    "geometry.geometry_params",
                    "Non-object geometry parameter change cannot be surgically patched automatically",
                ));
            }
        } else {
            geom_params_handled = true;
        }

        // 3c. Translation changes -> `.translate((dx, dy, dz))` chain patch.
        if !vec3_approx_eq(base_obj.transform.translation, target_obj.transform.translation) {
            ops.push(ScenePatchOp::SetTranslation {
                scope: "base".to_string(),
                entity_id: Some(bound_entity_id.clone()),
                field_path: "geometry".to_string(),
                translation_m: target_obj.transform.translation,
            });
        }

        // 3d. Fail-closed residual object diff (catches rotation, interactions, regions, mesh, etc.).
        collect_residual_object_diffs(
            base_obj,
            target_obj,
            &bound_entity_id,
            geom_params_handled,
            &mut unmapped_diffs,
        );
    }

    // 4. Fail-closed residual diff across all remaining physical/authoring SceneDocument sections
    //    (study subfields, materials metadata/orphans, field_drives, monitors, couplings,
    //    universe, transports, spin torques, antennas, mechanics, outputs, etc.).
    collect_residual_scene_diffs(
        base,
        target,
        &handled_material_props,
        &handled_material_lifecycle,
        &mut unmapped_diffs,
    );

    SceneDiffPlan {
        ops,
        unmapped_diffs,
    }
}

fn collect_residual_object_diffs(
    base_obj: &fullmag_authoring::SceneObject,
    target_obj: &fullmag_authoring::SceneObject,
    bound_entity_id: &str,
    geom_params_handled: bool,
    out: &mut Vec<UnpatchableItem>,
) {
    let (Ok(mut base_val), Ok(mut target_val)) =
        (serde_json::to_value(base_obj), serde_json::to_value(target_obj))
    else {
        return;
    };

    // Mask strictly the fields already lowered (or explicitly reported above).
    for val in [&mut base_val, &mut target_val] {
        if let Some(obj) = val.as_object_mut() {
            obj.remove("material_ref");
            if let Some(transform) = obj.get_mut("transform").and_then(Value::as_object_mut) {
                transform.remove("translation");
            }
            if let Some(geometry) = obj.get_mut("geometry").and_then(Value::as_object_mut) {
                geometry.remove("geometry_kind");
                if geom_params_handled {
                    geometry.remove("geometry_params");
                }
            }
        }
    }

    let (Some(base_map), Some(target_map)) = (base_val.as_object(), target_val.as_object()) else {
        return;
    };
    let all_keys: BTreeSet<&str> = base_map
        .keys()
        .chain(target_map.keys())
        .map(String::as_str)
        .collect();
    for key in all_keys {
        let b = base_map.get(key);
        let t = target_map.get(key);
        if b == t {
            continue;
        }
        // Surface concrete subfields (e.g. `transform.rotation`) when both sides are objects.
        if let (Some(Value::Object(bm)), Some(Value::Object(tm))) = (b, t) {
            let sub_keys: BTreeSet<&str> = bm.keys().chain(tm.keys()).map(String::as_str).collect();
            for sub in sub_keys {
                if bm.get(sub) != tm.get(sub) {
                    out.push(unmapped_scene_diff(
                        Some(bound_entity_id.to_string()),
                        format!("{key}.{sub}"),
                        format!(
                            "Scene change in `{bound_entity_id}.{key}.{sub}` cannot be surgically patched automatically; edit or apply in script"
                        ),
                    ));
                }
            }
        } else {
            out.push(unmapped_scene_diff(
                Some(bound_entity_id.to_string()),
                key.to_string(),
                format!(
                    "Scene change in `{bound_entity_id}.{key}` cannot be surgically patched automatically; edit or apply in script"
                ),
            ));
        }
    }
}

fn collect_residual_scene_diffs(
    base: &SceneDocument,
    target: &SceneDocument,
    handled_material_props: &BTreeSet<String>,
    handled_material_lifecycle: &BTreeSet<String>,
    out: &mut Vec<UnpatchableItem>,
) {
    let (Ok(Value::Object(base_map)), Ok(Value::Object(target_map))) =
        (serde_json::to_value(base), serde_json::to_value(target))
    else {
        return;
    };

    // 4a. Residual `study` subfields, excluding only explicitly handled changes.
    if let (Some(Value::Object(bs)), Some(Value::Object(ts))) =
        (base_map.get("study"), target_map.get("study"))
    {
        let study_keys: BTreeSet<&str> = bs.keys().chain(ts.keys()).map(String::as_str).collect();
        for key in study_keys {
            if matches!(
                key,
                "requested_backend" | "requested_device" | "requested_precision"
                    | "fem_magnetization_order"
                    | "fem_geometry_order"
                    | "fem_p2_formulation"
            ) {
                continue;
            }
            if bs.get(key) != ts.get(key) {
                out.push(unmapped_scene_diff(
                    None,
                    format!("study.{key}"),
                    format!(
                        "Scene change in `study.{key}` cannot be surgically patched automatically; edit or apply in script"
                    ),
                ));
            }
        }
    }

    // 4b. Residual `materials` diffs (unreferenced materials or non-properties fields).
    let base_mats: BTreeMap<&str, Value> = base
        .materials
        .iter()
        .filter_map(|m| serde_json::to_value(m).ok().map(|v| (m.id.as_str(), v)))
        .collect();
    let target_mats: BTreeMap<&str, Value> = target
        .materials
        .iter()
        .filter_map(|m| serde_json::to_value(m).ok().map(|v| (m.id.as_str(), v)))
        .collect();
    let all_mat_ids: BTreeSet<&str> = base_mats
        .keys()
        .chain(target_mats.keys())
        .copied()
        .collect();
    for mat_id in all_mat_ids {
        match (base_mats.get(mat_id), target_mats.get(mat_id)) {
            (Some(bm), Some(tm)) => {
                if bm == tm {
                    continue;
                }
                if handled_material_props.contains(mat_id) {
                    let mut bm_rest = bm.clone();
                    let mut tm_rest = tm.clone();
                    if let Some(obj) = bm_rest.as_object_mut() {
                        obj.remove("properties");
                    }
                    if let Some(obj) = tm_rest.as_object_mut() {
                        obj.remove("properties");
                    }
                    if bm_rest != tm_rest {
                        out.push(unmapped_scene_diff(
                            None,
                            format!("materials.{mat_id}"),
                            format!(
                                "Material metadata change on `{mat_id}` cannot be surgically patched automatically"
                            ),
                        ));
                    }
                } else {
                    out.push(unmapped_scene_diff(
                        None,
                        format!("materials.{mat_id}"),
                        format!(
                            "Material `{mat_id}` changed without a matching object binding; edit or apply in script"
                        ),
                    ));
                }
            }
            (None, Some(_)) | (Some(_), None) => {
                if !handled_material_lifecycle.contains(mat_id) {
                    out.push(unmapped_scene_diff(
                        None,
                        format!("materials.{mat_id}"),
                        format!(
                            "Standalone material addition/removal `{mat_id}` cannot be surgically patched automatically"
                        ),
                    ));
                }
            }
            (None, None) => {}
        }
    }

    // 4c. Every remaining top-level physical/authoring section of SceneDocument
    //     (strictly ignoring non-physical metadata `version`, `revision`, `editor`, `analysis`).
    let top_keys: BTreeSet<&str> = base_map
        .keys()
        .chain(target_map.keys())
        .map(String::as_str)
        .collect();
    for key in top_keys {
        if matches!(
            key,
            "version" | "revision" | "editor" | "analysis" | "study" | "objects" | "materials"
        ) {
            continue;
        }
        if base_map.get(key) != target_map.get(key) {
            out.push(unmapped_scene_diff(
                None,
                key.to_string(),
                format!(
                    "Scene change in `{key}` cannot be surgically patched automatically; edit or apply in script"
                ),
            ));
        }
    }
}

fn resolve_bound_entity_id(
    obj: &fullmag_authoring::SceneObject,
    known_bindings: &[ScriptEntityBinding],
) -> String {
    if known_bindings
        .iter()
        .any(|b| b.entity_id.as_deref() == Some(obj.id.as_str()))
    {
        return obj.id.clone();
    }
    if !obj.name.trim().is_empty()
        && known_bindings
            .iter()
            .any(|b| b.entity_id.as_deref() == Some(obj.name.as_str()))
    {
        return obj.name.clone();
    }
    obj.id.clone()
}

pub(crate) fn resolve_bound_field_path_candidates(
    known_bindings: &[ScriptEntityBinding],
    scope: &str,
    entity_id: Option<&str>,
    candidates: &[&str],
) -> String {
    for &candidate in candidates {
        if known_bindings.iter().any(|b| {
            b.scope == scope
                && b.entity_id.as_deref() == entity_id
                && b.field_path == candidate
        }) {
            return candidate.to_string();
        }
    }
    candidates.first().copied().unwrap_or_default().to_string()
}

/// Resolve a caller/diff field path against the active `ScriptEntityBinding` table so both
/// `dsl_schema.v1` qualified paths (`material.Ms`) and bare runtime provenance attributes (`Ms`)
/// match cleanly regardless of whether bindings originated from static CST or runtime execution.
pub(crate) fn resolve_bound_field_path(
    known_bindings: &[ScriptEntityBinding],
    scope: &str,
    entity_id: Option<&str>,
    requested: &str,
) -> String {
    let matches_exact = |candidate: &str| {
        known_bindings.iter().any(|b| {
            b.scope == scope
                && b.entity_id.as_deref() == entity_id
                && b.field_path == candidate
        })
    };
    if matches_exact(requested) {
        return requested.to_string();
    }
    if let Some(bare) = requested.strip_prefix("material.") {
        if matches_exact(bare) {
            return bare.to_string();
        }
    } else {
        let qualified = format!("material.{requested}");
        if matches_exact(&qualified) {
            return qualified;
        }
    }
    requested.to_string()
}

fn insert_emittable_material_attr(scene_key: &str) -> Option<&'static str> {
    match scene_key {
        "ms" | "Ms" => Some("Ms"),
        "aex" | "Aex" => Some("Aex"),
        "alpha" => Some("alpha"),
        "ku" | "Ku" | "ku1" | "Ku1" => Some("Ku1"),
        "ku2" | "Ku2" => Some("Ku2"),
        "kc1" | "Kc1" => Some("Kc1"),
        "kc2" | "Kc2" => Some("Kc2"),
        "kc3" | "Kc3" => Some("Kc3"),
        "anis_u" | "anisU" | "ku_axis" | "Ku_axis" => Some("anisU"),
        "anis_c1" | "anisC1" => Some("anisC1"),
        "anis_c2" | "anisC2" => Some("anisC2"),
        "dind" | "Dind" => Some("Dind"),
        "dbulk" | "Dbulk" => Some("Dbulk"),
        "dmi_interface_normal" => Some("dmi_interface_normal"),
        _ => None,
    }
}

fn collect_unemitted_added_object_fields(
    obj: &fullmag_authoring::SceneObject,
    out: &mut Vec<UnpatchableItem>,
) {
    let default_tr = fullmag_authoring::Transform3D::default();
    if obj.transform != default_tr {
        out.push(unmapped_scene_diff(
            Some(obj.id.clone()),
            "transform",
            format!(
                "Added object `{}` carries non-default `transform` not emitted by surgical object insert",
                obj.id
            ),
        ));
    }
    if obj.region_name.as_deref().is_some_and(str::is_empty) {
        out.push(unmapped_scene_diff(
            Some(obj.id.clone()),
            "region_name",
            format!(
                "Added object `{}` carries an empty `region_name` that cannot be emitted",
                obj.id
            ),
        ));
    }
    if obj.magnetization_ref.is_some() {
        out.push(unmapped_scene_diff(
            Some(obj.id.clone()),
            "magnetization_ref",
            format!(
                "Added object `{}` carries initial `magnetization_ref` not emitted by surgical object insert",
                obj.id
            ),
        ));
    }
    if !obj.region_overrides.is_empty() {
        out.push(unmapped_scene_diff(
            Some(obj.id.clone()),
            "region_overrides",
            format!(
                "Added object `{}` carries `region_overrides` not emitted by surgical object insert",
                obj.id
            ),
        ));
    }
    if !obj.physics_stack.is_empty() {
        out.push(unmapped_scene_diff(
            Some(obj.id.clone()),
            "physics_stack",
            format!(
                "Added object `{}` carries `physics_stack` interactions not emitted by surgical object insert",
                obj.id
            ),
        ));
    }
    if obj.object_mesh.is_some() {
        out.push(unmapped_scene_diff(
            Some(obj.id.clone()),
            "object_mesh",
            format!(
                "Added object `{}` carries `object_mesh` configuration not emitted by surgical object insert",
                obj.id
            ),
        ));
    }
    if obj.mesh_override.is_some() {
        out.push(unmapped_scene_diff(
            Some(obj.id.clone()),
            "mesh_override",
            format!(
                "Added object `{}` carries `mesh_override` configuration not emitted by surgical object insert",
                obj.id
            ),
        ));
    }
    if !obj.regions.is_empty() || !obj.allocated_region_ids.is_empty() {
        out.push(unmapped_scene_diff(
            Some(obj.id.clone()),
            "regions",
            format!(
                "Added object `{}` carries `regions` not emitted by surgical object insert",
                obj.id
            ),
        ));
    }
    if !obj.material_parameter_fields.is_empty() {
        out.push(unmapped_scene_diff(
            Some(obj.id.clone()),
            "material_parameter_fields",
            format!(
                "Added object `{}` carries spatial `material_parameter_fields` not emitted by surgical object insert",
                obj.id
            ),
        ));
    }
    if obj.absorbing_boundary.is_some() {
        out.push(unmapped_scene_diff(
            Some(obj.id.clone()),
            "absorbing_boundary",
            format!(
                "Added object `{}` carries `absorbing_boundary` not emitted by surgical object insert",
                obj.id
            ),
        ));
    }
    if let Ok(Value::Object(mut geom_map)) = serde_json::to_value(&obj.geometry) {
        geom_map.remove("geometry_kind");
        geom_map.remove("geometry_params");
        geom_map.retain(|_, v| !v.is_null());
        for (extra_key, _) in geom_map {
            out.push(unmapped_scene_diff(
                Some(obj.id.clone()),
                format!("geometry.{extra_key}"),
                format!(
                    "Added object `{}` carries extra geometry field `geometry.{extra_key}` not emitted by surgical object insert",
                    obj.id
                ),
            ));
        }
    }
}

fn canonical_dsl_material_attr(scene_key: &str) -> &str {
    match scene_key {
        "ms" | "Ms" => "Ms",
        "aex" | "Aex" => "Aex",
        "alpha" => "alpha",
        "ku1" | "Ku1" => "Ku1",
        "ku" | "Ku" => "Ku1",
        "ku2" | "Ku2" => "Ku2",
        "kc1" | "Kc1" => "Kc1",
        "kc2" | "Kc2" => "Kc2",
        "kc3" | "Kc3" => "Kc3",
        "anis_u" | "anisU" | "ku_axis" | "Ku_axis" => "anisU",
        "anis_c1" | "anisC1" => "anisC1",
        "anis_c2" | "anisC2" => "anisC2",
        "dind" | "Dind" => "Dind",
        "dbulk" | "Dbulk" => "Dbulk",
        "gamma" => "gamma",
        "temp" | "temperature" => "temperature",
        other => other,
    }
}

fn vec3_approx_eq(a: [f64; 3], b: [f64; 3]) -> bool {
    (a[0] - b[0]).abs() <= 1e-18 && (a[1] - b[1]).abs() <= 1e-18 && (a[2] - b[2]).abs() <= 1e-18
}

/// Collect streaming SHA-256 fingerprints (NO file-size limit) of:
/// 1. Actual runtime-read files and imported local modules recorded in `runtime_dependencies`
///    during `export-scene-document --source-snapshot --with-provenance`,
/// 2. Local Python module frames recorded in `runtime_trace`, and
/// 3. Asset/STL/mesh/source paths referenced inside the lowered `SceneDocument`,
/// strictly contained under `asset_root = logical_script_path.parent()`.
/// Used by Task 7 `Compute` to detect stale external asset/import drift (Integration Risk #1).
pub(crate) fn collect_dependency_fingerprints(
    scene: &SceneDocument,
    runtime_trace: &[RuntimeCallSite],
    runtime_dependencies: &[String],
    logical_script_path: &Path,
) -> BTreeMap<String, String> {
    let mut fingerprints = BTreeMap::new();
    let Some(raw_parent) = logical_script_path.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return fingerprints;
    };
    let asset_root = if raw_parent
        .file_name()
        .and_then(|name| name.to_str())
        == Some(crate::session_files::INTERNAL_SESSION_META_DIR)
    {
        raw_parent
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(raw_parent)
    } else {
        raw_parent
    };
    let canonical_root = crate::script::comparable_path(asset_root);
    let canonical_script = crate::script::comparable_path(logical_script_path);
    let mut candidates: BTreeSet<PathBuf> = BTreeSet::new();

    // 1. Actual runtime-read files & local modules observed during Python execution
    //    (covers `open("params.json")`, transitive imports `a -> b -> c`, >64 MiB assets,
    //    and never false-positives on unexecuted `if False: import ...` branches).
    for raw_dep in runtime_dependencies {
        let trimmed = raw_dep.trim();
        if trimmed.is_empty() || trimmed.starts_with('<') {
            continue;
        }
        let path = Path::new(trimmed);
        let resolved = if path.is_absolute() {
            crate::script::comparable_path(path)
        } else {
            crate::script::comparable_path(&canonical_root.join(path))
        };
        if resolved != canonical_script && resolved.starts_with(&canonical_root) {
            candidates.insert(resolved);
        }
    }

    // 2. Local imported Python modules recorded in runtime provenance frames.
    for site in runtime_trace {
        for raw_file in std::iter::once(site.file.as_str())
            .chain(site.user_stack.iter().map(|frame| frame.file.as_str()))
        {
            let trimmed = raw_file.trim();
            if trimmed.is_empty() || trimmed.starts_with('<') {
                continue;
            }
            let path = Path::new(trimmed);
            let resolved = if path.is_absolute() {
                crate::script::comparable_path(path)
            } else {
                crate::script::comparable_path(&canonical_root.join(path))
            };
            if resolved != canonical_script && resolved.starts_with(&canonical_root) {
                candidates.insert(resolved);
            }
        }
    }

    // 3. Asset/STL/mesh/source file references inside the lowered SceneDocument.
    if let Ok(scene_val) = serde_json::to_value(scene) {
        collect_asset_paths_from_json(&scene_val, &canonical_root, &mut candidates);
    }

    for candidate in candidates {
        let Ok(meta) = fs::symlink_metadata(&candidate) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        // Stream-hash with BufReader (NO 64 MiB cap!).
        if let Ok(sha) = crate::script::stream_sha256_regular_file(&candidate) {
            let key = candidate
                .strip_prefix(&canonical_root)
                .map(|rel| rel.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| candidate.to_string_lossy().into_owned());
            fingerprints.insert(key, sha);
        }
    }

    fingerprints
}

fn collect_asset_paths_from_json(
    value: &Value,
    canonical_root: &Path,
    out: &mut BTreeSet<PathBuf>,
) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                if matches!(
                    key.as_str(),
                    "stl_path"
                        | "mesh_path"
                        | "source_path"
                        | "file_path"
                        | "imported_mesh_path"
                        | "geometry_path"
                        | "source"
                ) {
                    if let Some(raw) = child.as_str() {
                        let trimmed = raw.trim();
                        if !trimmed.is_empty() {
                            let path = Path::new(trimmed);
                            let resolved = if path.is_absolute() {
                                crate::script::comparable_path(path)
                            } else {
                                crate::script::comparable_path(&canonical_root.join(path))
                            };
                            if resolved.starts_with(canonical_root) && resolved.is_file() {
                                out.insert(resolved);
                            }
                        }
                    }
                } else {
                    collect_asset_paths_from_json(child, canonical_root, out);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_asset_paths_from_json(item, canonical_root, out);
            }
        }
        _ => {}
    }
}
