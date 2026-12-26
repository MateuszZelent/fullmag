use crate::field_drive_validation::{validate_drive_activation, validate_time_dependence};
use crate::{
    AntennaFieldSourceModelIR, AntennaSpatialProfileIR, CurrentModuleIR, CurrentTransportModelIR,
    DynamicsIR, EmptyPolicyIR, EnergyTermIR, FieldEnvelopeIR, FieldSpatialProfileIR, FieldTargetIR,
    MechanicalLoadIR, MechanicsIR, MonitorTargetIR, PlanarExtentIR, PlanarOperatorIR, ProblemIR,
    ProblemIRV04, SpinTorqueModuleIR, StudyIR, SurfaceBoundarySelectorIR, TimeDependenceIR,
    MAGNETIZATION_MODULE_SCHEMA_VERSION, OBJECT_MATERIAL_ASSIGNMENT_SCHEMA_VERSION,
    PHYSICS_INTERFACE_SCHEMA_VERSION, PHYSICS_OBJECT_SCHEMA_VERSION,
    PLANAR_FRAME_NORMALIZATION_VERSION,
};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn validate_selection_definitions_impl(
    definitions: &[crate::SelectionDefinitionIR],
    limits: crate::SelectionLimits,
    context: Option<&crate::SelectionValidationContext>,
) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    let mut by_id = BTreeMap::new();
    for (index, definition) in definitions.iter().enumerate() {
        let path = format!("selections[{index}]");
        if definition.schema_version != crate::SELECTION_EXPR_SCHEMA_VERSION {
            errors.push(format!(
                "{path}.schema_version must be '{}'",
                crate::SELECTION_EXPR_SCHEMA_VERSION
            ));
        }
        if definition.id.trim().is_empty() {
            errors.push(format!("{path}.id must not be empty"));
        } else if by_id.insert(definition.id.as_str(), definition).is_some() {
            errors.push(format!("{path}.id '{}' is duplicated", definition.id));
        }
        if definition
            .name
            .as_ref()
            .is_some_and(|name| name.trim().is_empty())
        {
            errors.push(format!("{path}.name must not be empty when present"));
        }

        let mut stats = SelectionStats::default();
        validate_selection_expression(
            &definition.expression,
            &path,
            1,
            limits,
            &mut stats,
            context,
            &mut errors,
        );
        if stats.nodes > limits.max_nodes {
            errors.push(format!(
                "selection_complexity_exceeded: {path}.expression has {} nodes; maximum is {}",
                stats.nodes, limits.max_nodes
            ));
        }
        if stats.references > limits.max_references {
            errors.push(format!(
                "selection_complexity_exceeded: {path}.expression has {} references; maximum is {}",
                stats.references, limits.max_references
            ));
        }
    }

    for (index, definition) in definitions.iter().enumerate() {
        visit_selection_references(
            &definition.expression,
            &format!("selections[{index}].expression"),
            &by_id,
            &mut errors,
        );
    }
    validate_selection_reference_cycles(&by_id, &mut errors);
    validate_expanded_selection_limits(&by_id, limits, &mut errors);

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

pub(crate) fn validate_problem_magnetization_constraints(
    problem: &ProblemIR,
    errors: &mut Vec<String>,
) {
    let mut object_ids = BTreeSet::new();
    for (index, magnet) in problem.magnets.iter().enumerate() {
        let Some(object_id) = &magnet.object_id else {
            continue;
        };
        if object_id.trim().is_empty() {
            errors.push(format!("magnets[{index}].object_id must not be empty"));
        } else if !object_ids.insert(object_id.clone()) {
            errors.push(format!(
                "magnets[{index}].object_id '{object_id}' is duplicated"
            ));
        }
    }
    let region_ids = problem
        .object_regions
        .iter()
        .map(|region| (region.owner_object.clone(), region.region_id.clone()));
    validate_magnetization_constraints(
        &problem.selections,
        &problem.magnetization_constraints,
        object_ids,
        region_ids,
        pipeline_stage_ids(&problem.problem_meta.runtime_metadata),
        errors,
    );
}

fn validate_v04_magnetization_constraints(problem: &ProblemIRV04, errors: &mut Vec<String>) {
    validate_magnetization_constraints(
        &problem.selections,
        &problem.magnetization_constraints,
        problem
            .objects
            .iter()
            .map(|object| object.object_id.clone()),
        problem
            .object_regions
            .iter()
            .map(|region| (region.owner_object.clone(), region.region_id.clone())),
        pipeline_stage_ids(&problem.problem_meta.runtime_metadata),
        errors,
    );
}

pub(crate) fn pipeline_stage_ids(
    metadata: &BTreeMap<String, serde_json::Value>,
) -> BTreeSet<String> {
    pipeline_stage_membership(metadata)
        .map(|(declared, _)| declared)
        .unwrap_or_default()
}

fn enabled_pipeline_stage_ids(
    metadata: &BTreeMap<String, serde_json::Value>,
) -> Option<BTreeSet<String>> {
    pipeline_stage_membership(metadata).map(|(_, enabled)| enabled)
}

fn pipeline_stage_membership(
    metadata: &BTreeMap<String, serde_json::Value>,
) -> Option<(BTreeSet<String>, BTreeSet<String>)> {
    let nodes = metadata
        .get("study_pipeline")
        .and_then(|value| value.get("nodes"))
        .and_then(serde_json::Value::as_array)?;
    let mut declared = BTreeSet::new();
    let mut enabled = BTreeSet::new();
    collect_pipeline_stage_membership(nodes, true, true, &mut declared, &mut enabled);
    Some((declared, enabled))
}

fn collect_pipeline_stage_membership(
    nodes: &[serde_json::Value],
    parent_enabled: bool,
    top_level: bool,
    declared: &mut BTreeSet<String>,
    enabled: &mut BTreeSet<String>,
) {
    for node in nodes {
        let id = node.get("id").and_then(serde_json::Value::as_str);
        let node_kind = node
            .get("node_kind")
            .and_then(serde_json::Value::as_str);
        let children = node
            .get("children")
            .and_then(serde_json::Value::as_array);
        let has_children = node.get("children").is_some();
        let local_enabled = node
            .get("enabled")
            .map_or(true, |value| value.as_bool().unwrap_or(false));
        let effectively_enabled = parent_enabled && local_enabled;

        if let Some(id) = id {
            declared.insert(id.to_owned());
            let is_stage_owner = matches!(node_kind, Some("primitive" | "macro"))
                || (top_level && node.get("node_kind").is_none() && !has_children);
            if effectively_enabled && is_stage_owner {
                enabled.insert(id.to_owned());
            }
        }

        if let Some(children) = children.filter(|_| {
            node_kind == Some("group") || node.get("node_kind").is_none()
        }) {
            collect_pipeline_stage_membership(
                children,
                effectively_enabled,
                false,
                declared,
                enabled,
            );
        }
    }
}

pub(crate) fn declared_pipeline_stage_ids(
    metadata: &BTreeMap<String, serde_json::Value>,
) -> Option<BTreeSet<String>> {
    pipeline_stage_membership(metadata).map(|(declared, _)| declared)
}

#[cfg(test)]
mod pipeline_stage_membership_tests {
    use super::*;

    fn metadata(nodes: serde_json::Value) -> BTreeMap<String, serde_json::Value> {
        BTreeMap::from([("study_pipeline".into(), serde_json::json!({"nodes": nodes}))])
    }

    fn active_stage_errors(nodes: serde_json::Value, active_stage_id: &str) -> Vec<String> {
        let mut problem = ProblemIR::bootstrap_example();
        problem.problem_meta.runtime_metadata = metadata(nodes);
        problem.problem_meta.runtime_metadata.insert(
            "active_stage_id".into(),
            serde_json::Value::String(active_stage_id.into()),
        );
        let mut errors = Vec::new();
        validate_field_drives(&problem, &mut errors);
        errors
    }

    fn nested_pipeline() -> serde_json::Value {
        serde_json::json!([
            {"id": "legacy-root"},
            {
                "node_kind": "group",
                "id": "enabled-group",
                "children": [
                    {"node_kind": "primitive", "id": "nested-stage"},
                    {"node_kind": "macro", "id": "nested-macro"},
                    {"node_kind": "primitive", "id": "disabled-child", "enabled": false}
                ]
            },
            {
                "node_kind": "group",
                "id": "disabled-ancestor",
                "enabled": false,
                "children": [
                    {"node_kind": "primitive", "id": "disabled-descendant"}
                ]
            }
        ])
    }

    #[test]
    fn declared_membership_recurses_and_keeps_disabled_scope_ids() {
        let metadata = metadata(nested_pipeline());
        let expected = BTreeSet::from([
            "legacy-root".to_string(),
            "enabled-group".to_string(),
            "nested-stage".to_string(),
            "nested-macro".to_string(),
            "disabled-child".to_string(),
            "disabled-ancestor".to_string(),
            "disabled-descendant".to_string(),
        ]);

        assert_eq!(pipeline_stage_ids(&metadata), expected);
        assert_eq!(declared_pipeline_stage_ids(&metadata), Some(expected));
    }

    #[test]
    fn active_stage_id_requires_an_effectively_enabled_stage_owner() {
        let nodes = nested_pipeline();
        for active in ["legacy-root", "nested-stage", "nested-macro"] {
            let errors = active_stage_errors(nodes.clone(), active);
            assert!(
                !errors.iter().any(|error| error.contains("runtime_metadata.active_stage_id")),
                "enabled stage owner '{active}' was rejected: {errors:?}"
            );
        }

        for active in [
            "enabled-group",
            "disabled-child",
            "disabled-ancestor",
            "disabled-descendant",
            "unknown-stage",
        ] {
            let errors = active_stage_errors(nodes.clone(), active);
            assert!(
                errors.iter().any(|error| error.contains("runtime_metadata.active_stage_id")),
                "invalid active stage '{active}' was accepted"
            );
        }
    }
}

fn validate_magnetization_constraints<ObjectIds, RegionIds>(
    selections: &[crate::SelectionDefinitionIR],
    constraints: &[crate::MagnetizationConstraintIR],
    object_ids: ObjectIds,
    region_ids: RegionIds,
    stage_ids: BTreeSet<String>,
    errors: &mut Vec<String>,
) where
    ObjectIds: IntoIterator<Item = String>,
    RegionIds: IntoIterator<Item = (String, String)>,
{
    let context = crate::SelectionValidationContext::new(object_ids, region_ids);
    if let Err(selection_errors) = crate::validate_selection_definitions_with_context(
        selections,
        crate::SelectionLimits::default(),
        &context,
    ) {
        errors.extend(selection_errors);
    }

    let mut ids = BTreeSet::new();
    for (index, constraint) in constraints.iter().enumerate() {
        let frozen = constraint.frozen_spins();
        let path = format!("magnetization_constraints[{index}]");
        if frozen.schema_version != crate::FROZEN_SPINS_SCHEMA_VERSION {
            errors.push(format!(
                "{path}.schema_version must be '{}'",
                crate::FROZEN_SPINS_SCHEMA_VERSION
            ));
        }
        if frozen.id.trim().is_empty() {
            errors.push(format!("{path}.id must not be empty"));
        } else if !ids.insert(frozen.id.as_str()) {
            errors.push(format!(
                "{path} duplicate magnetization constraint id '{}'",
                frozen.id
            ));
        }
        if frozen.name.trim().is_empty() {
            errors.push(format!("{path}.name must not be empty"));
        }
        if let crate::FrozenReferencePolicyIR::ExplicitFieldAsset { asset_id } = &frozen.reference {
            if asset_id.trim().is_empty() {
                errors.push(format!("{path}.reference.asset_id must not be empty"));
            }
        }
        if matches!(
            frozen.membership,
            crate::SelectionMembershipPolicyIR::Static {}
        ) && crate::selection_is_state_dependent(&frozen.selector, selections)
        {
            errors.push(format!(
                "frozen_membership_static_state_dependent: {path}.membership cannot be static for a state-dependent selector"
            ));
        }
        if let crate::ConstraintActivationIR::StageIds {
            stage_ids: active_ids,
        } = &frozen.activation
        {
            if active_ids.is_empty() {
                errors.push(format!("{path}.activation.stage_ids must not be empty"));
            }
            let mut local = BTreeSet::new();
            for stage_id in active_ids {
                if stage_id.trim().is_empty() || !local.insert(stage_id.as_str()) {
                    errors.push(format!(
                        "{path}.activation.stage_ids must be non-empty and unique"
                    ));
                } else if !stage_ids.contains(stage_id) {
                    errors.push(format!(
                        "{path} activation stage id '{stage_id}' does not exist"
                    ));
                }
            }
        }
        let mut definitions = selections.to_vec();
        let root_id = format!("__fullmag_constraint_root_{index}");
        definitions.push(crate::SelectionDefinitionIR::new(
            root_id.clone(),
            frozen.selector.clone(),
        ));
        if let Err(selection_errors) = crate::validate_selection_definitions_with_context(
            &definitions,
            crate::SelectionLimits::default(),
            &context,
        ) {
            errors.extend(selection_errors.into_iter().filter(|error| {
                error.contains(&root_id)
                    || error.contains("selection_unknown")
                    || error.contains("selection_reference")
                    || error.contains("selection_complexity")
            }));
        }
    }
}

#[derive(Default)]
struct SelectionStats {
    nodes: usize,
    references: usize,
}

fn validate_selection_expression(
    expression: &crate::SelectionExprIR,
    path: &str,
    depth: usize,
    limits: crate::SelectionLimits,
    stats: &mut SelectionStats,
    context: Option<&crate::SelectionValidationContext>,
    errors: &mut Vec<String>,
) {
    stats.nodes = stats.nodes.saturating_add(1);
    if depth > limits.max_depth {
        errors.push(format!(
            "selection_complexity_exceeded: {path} reaches depth {depth}; maximum is {}",
            limits.max_depth
        ));
        return;
    }

    match expression {
        crate::SelectionExprIR::AllMagnetic {} => {}
        crate::SelectionExprIR::InObject { object_id } => {
            require_selection_id(object_id, &format!("{path}.object_id"), errors);
            validate_selection_object_reference(object_id, path, context, errors);
        }
        crate::SelectionExprIR::InRegion {
            object_id,
            region_id,
        } => {
            require_selection_id(object_id, &format!("{path}.object_id"), errors);
            require_selection_id(region_id, &format!("{path}.region_id"), errors);
            validate_selection_region_reference(object_id, region_id, path, context, errors);
        }
        crate::SelectionExprIR::InsideGeometry {
            geometry,
            frame,
            boundary,
            ..
        } => {
            validate_selection_geometry(
                geometry,
                &format!("{path}.geometry"),
                depth + 1,
                limits,
                stats,
                errors,
            );
            validate_selection_frame(frame, &format!("{path}.frame"), context, errors);
            validate_selection_boundary(boundary, &format!("{path}.boundary"), errors);
        }
        crate::SelectionExprIR::Compare {
            lhs,
            rhs,
            tolerance,
            ..
        } => {
            validate_selection_scalar(
                lhs,
                &format!("{path}.lhs"),
                depth + 1,
                limits,
                stats,
                context,
                errors,
            );
            validate_selection_scalar(
                rhs,
                &format!("{path}.rhs"),
                depth + 1,
                limits,
                stats,
                context,
                errors,
            );
            validate_tolerances(
                tolerance.atol,
                tolerance.rtol,
                &format!("{path}.tolerance"),
                false,
                "selection_invalid_constant",
                errors,
            );
        }
        crate::SelectionExprIR::Approx {
            value,
            target,
            atol,
            rtol,
        } => {
            validate_selection_scalar(
                value,
                &format!("{path}.value"),
                depth + 1,
                limits,
                stats,
                context,
                errors,
            );
            validate_selection_scalar(
                target,
                &format!("{path}.target"),
                depth + 1,
                limits,
                stats,
                context,
                errors,
            );
            validate_tolerances(
                *atol,
                *rtol,
                path,
                true,
                "selection_invalid_constant",
                errors,
            );
        }
        crate::SelectionExprIR::Between {
            value,
            lower,
            upper,
            ..
        } => {
            validate_selection_scalar(
                value,
                &format!("{path}.value"),
                depth + 1,
                limits,
                stats,
                context,
                errors,
            );
            if !lower.is_finite() || !upper.is_finite() {
                errors.push(format!(
                    "selection_invalid_constant: {path}.lower and upper must be finite"
                ));
            } else if lower > upper {
                errors.push(format!(
                    "selection_invalid_constant: {path}.lower must be <= {path}.upper"
                ));
            }
        }
        crate::SelectionExprIR::And { expressions }
        | crate::SelectionExprIR::Or { expressions } => {
            if expressions.is_empty() {
                errors.push(format!("{path}.expressions must not be empty"));
            }
            for (index, child) in expressions.iter().enumerate() {
                validate_selection_expression(
                    child,
                    &format!("{path}.expressions[{index}]"),
                    depth + 1,
                    limits,
                    stats,
                    context,
                    errors,
                );
            }
        }
        crate::SelectionExprIR::Xor { expressions } => {
            if expressions.len() < 2 {
                errors.push(format!(
                    "{path}.expressions must contain at least two expressions"
                ));
            }
            for (index, child) in expressions.iter().enumerate() {
                validate_selection_expression(
                    child,
                    &format!("{path}.expressions[{index}]"),
                    depth + 1,
                    limits,
                    stats,
                    context,
                    errors,
                );
            }
        }
        crate::SelectionExprIR::Not { expression } => validate_selection_expression(
            expression,
            &format!("{path}.expression"),
            depth + 1,
            limits,
            stats,
            context,
            errors,
        ),
        crate::SelectionExprIR::Ref { selection_id } => {
            stats.references = stats.references.saturating_add(1);
            require_selection_id(selection_id, &format!("{path}.selection_id"), errors);
        }
    }
}

fn validate_selection_scalar(
    scalar: &crate::SelectionScalarExprIR,
    path: &str,
    depth: usize,
    limits: crate::SelectionLimits,
    stats: &mut SelectionStats,
    context: Option<&crate::SelectionValidationContext>,
    errors: &mut Vec<String>,
) {
    stats.nodes = stats.nodes.saturating_add(1);
    if depth > limits.max_depth {
        errors.push(format!(
            "selection_complexity_exceeded: {path} reaches depth {depth}; maximum is {}",
            limits.max_depth
        ));
        return;
    }
    match scalar {
        crate::SelectionScalarExprIR::Constant { value } => {
            if !value.is_finite() {
                errors.push(format!(
                    "selection_invalid_constant: {path}.value must be finite"
                ));
            }
        }
        crate::SelectionScalarExprIR::Coordinate { frame, .. } => {
            validate_selection_frame(frame, &format!("{path}.frame"), context, errors);
        }
        crate::SelectionScalarExprIR::MagnetizationComponent { .. }
        | crate::SelectionScalarExprIR::MagnetizationNorm {} => {}
        crate::SelectionScalarExprIR::MagnetizationDot { axis } => {
            let norm_sq = axis.iter().map(|value| value * value).sum::<f64>();
            if !norm_sq.is_finite() || (norm_sq - 1.0).abs() > 1.0e-12 {
                errors.push(format!(
                    "selection_invalid_axis: {path}.axis must be normalized and finite"
                ));
            }
        }
        crate::SelectionScalarExprIR::Abs { value } => validate_selection_scalar(
            value,
            &format!("{path}.value"),
            depth + 1,
            limits,
            stats,
            context,
            errors,
        ),
    }
}

fn validate_selection_geometry(
    geometry: &crate::GeometryPredicateIR,
    path: &str,
    depth: usize,
    limits: crate::SelectionLimits,
    stats: &mut SelectionStats,
    errors: &mut Vec<String>,
) {
    stats.nodes = stats.nodes.saturating_add(1);
    if depth > limits.max_depth {
        errors.push(format!(
            "selection_complexity_exceeded: {path} reaches depth {depth}; maximum is {}",
            limits.max_depth
        ));
        return;
    }
    match geometry {
        crate::GeometryPredicateIR::Box { center_m, size_m } => {
            if center_m.iter().any(|value| !value.is_finite())
                || size_m
                    .iter()
                    .any(|value| !value.is_finite() || *value <= 0.0)
            {
                errors.push(format!(
                    "selection_invalid_geometry: {path} box center must be finite and size must be finite and positive"
                ));
            }
        }
        crate::GeometryPredicateIR::Cylinder {
            center_m,
            axis,
            radius_m,
            height_m,
        } => {
            if center_m.iter().any(|value| !value.is_finite())
                || axis.iter().any(|value| !value.is_finite())
                || !radius_m.is_finite()
                || *radius_m <= 0.0
                || !height_m.is_finite()
                || *height_m <= 0.0
            {
                errors.push(format!(
                    "selection_invalid_geometry: {path} cylinder values must be finite with positive radius and height"
                ));
            }
            let norm_sq = axis.iter().map(|value| value * value).sum::<f64>();
            if !norm_sq.is_finite() || (norm_sq - 1.0).abs() > 1.0e-12 {
                errors.push(format!(
                    "selection_invalid_geometry: {path}.axis must be normalized"
                ));
            }
        }
        crate::GeometryPredicateIR::Sphere { center_m, radius_m } => {
            if center_m.iter().any(|value| !value.is_finite())
                || !radius_m.is_finite()
                || *radius_m <= 0.0
            {
                errors.push(format!(
                    "selection_invalid_geometry: {path} sphere center must be finite and radius must be finite and positive"
                ));
            }
        }
        crate::GeometryPredicateIR::Ellipsoid { center_m, radii_m } => {
            if center_m.iter().any(|value| !value.is_finite())
                || radii_m
                    .iter()
                    .any(|value| !value.is_finite() || *value <= 0.0)
            {
                errors.push(format!(
                    "selection_invalid_geometry: {path} ellipsoid center must be finite and radii must be finite and positive"
                ));
            }
        }
        crate::GeometryPredicateIR::Union { a, b }
        | crate::GeometryPredicateIR::Intersection { a, b }
        | crate::GeometryPredicateIR::Xor { a, b } => {
            validate_selection_geometry(a, &format!("{path}.a"), depth + 1, limits, stats, errors);
            validate_selection_geometry(b, &format!("{path}.b"), depth + 1, limits, stats, errors);
        }
        crate::GeometryPredicateIR::Difference { base, tool } => {
            validate_selection_geometry(
                base,
                &format!("{path}.base"),
                depth + 1,
                limits,
                stats,
                errors,
            );
            validate_selection_geometry(
                tool,
                &format!("{path}.tool"),
                depth + 1,
                limits,
                stats,
                errors,
            );
        }
        crate::GeometryPredicateIR::Complement { geometry, domain } => {
            validate_selection_geometry(
                geometry,
                &format!("{path}.geometry"),
                depth + 1,
                limits,
                stats,
                errors,
            );
            validate_selection_geometry(
                domain,
                &format!("{path}.domain"),
                depth + 1,
                limits,
                stats,
                errors,
            );
        }
        crate::GeometryPredicateIR::Affine {
            geometry,
            translation_m,
            rotation_xyzw,
            scale,
            pivot_m,
        } => {
            if translation_m
                .iter()
                .chain(rotation_xyzw)
                .chain(scale)
                .chain(pivot_m)
                .any(|value| !value.is_finite())
                || scale.iter().any(|value| *value == 0.0)
            {
                errors.push(format!(
                    "selection_invalid_geometry: {path} affine transform must be finite and invertible"
                ));
            }
            let quaternion_norm_sq = rotation_xyzw.iter().map(|value| value * value).sum::<f64>();
            if !quaternion_norm_sq.is_finite() || (quaternion_norm_sq - 1.0).abs() > 1.0e-12 {
                errors.push(format!(
                    "selection_invalid_geometry: {path}.rotation_xyzw must be normalized and finite"
                ));
            }
            validate_selection_geometry(
                geometry,
                &format!("{path}.geometry"),
                depth + 1,
                limits,
                stats,
                errors,
            );
        }
        crate::GeometryPredicateIR::ImportedSolid { asset_id } => {
            if asset_id.trim().is_empty() {
                errors.push(format!(
                    "selection_invalid_geometry: {path}.asset_id must not be empty"
                ));
            }
            errors.push(format!(
                "selection_imported_solid_unqualified: {path} requires a qualified occupancy engine"
            ));
        }
    }
}

fn validate_selection_frame(
    frame: &crate::SelectionFrameIR,
    path: &str,
    context: Option<&crate::SelectionValidationContext>,
    errors: &mut Vec<String>,
) {
    if let crate::SelectionFrameIR::Object { object_id } = frame {
        require_selection_id(object_id, &format!("{path}.object_id"), errors);
        validate_selection_object_reference(object_id, path, context, errors);
    }
}

fn validate_selection_object_reference(
    object_id: &str,
    path: &str,
    context: Option<&crate::SelectionValidationContext>,
    errors: &mut Vec<String>,
) {
    if let Some(context) = context {
        if !object_id.trim().is_empty() && !context.object_ids.contains(object_id) {
            errors.push(format!(
                "selection_unknown_object: {path} references object '{object_id}' which does not exist"
            ));
        }
    }
}

fn validate_selection_region_reference(
    object_id: &str,
    region_id: &str,
    path: &str,
    context: Option<&crate::SelectionValidationContext>,
    errors: &mut Vec<String>,
) {
    if let Some(context) = context {
        validate_selection_object_reference(object_id, path, Some(context), errors);
        if !object_id.trim().is_empty()
            && !region_id.trim().is_empty()
            && !context
                .region_ids
                .contains(&(object_id.to_string(), region_id.to_string()))
        {
            errors.push(format!(
                "selection_unknown_region: {path} references region '{object_id}/{region_id}' which does not exist"
            ));
        }
    }
}

fn validate_selection_boundary(
    boundary: &crate::BoundaryMembershipIR,
    path: &str,
    errors: &mut Vec<String>,
) {
    let (absolute, relative) = match boundary {
        crate::BoundaryMembershipIR::Inclusive {
            absolute_tolerance_m,
            relative_tolerance,
        }
        | crate::BoundaryMembershipIR::Exclusive {
            absolute_tolerance_m,
            relative_tolerance,
        } => (*absolute_tolerance_m, *relative_tolerance),
    };
    validate_tolerances(
        absolute,
        relative,
        path,
        false,
        "selection_invalid_boundary",
        errors,
    );
}

fn validate_tolerances(
    absolute: f64,
    relative: f64,
    path: &str,
    require_positive: bool,
    error_code: &str,
    errors: &mut Vec<String>,
) {
    if !absolute.is_finite() || absolute < 0.0 || !relative.is_finite() || relative < 0.0 {
        errors.push(format!(
            "{error_code}: {path} tolerances must be finite and non-negative"
        ));
    } else if require_positive && absolute == 0.0 && relative == 0.0 {
        errors.push(format!(
            "{error_code}: {path} requires at least one positive tolerance"
        ));
    }
}

fn require_selection_id(value: &str, path: &str, errors: &mut Vec<String>) {
    if value.trim().is_empty() {
        errors.push(format!("{path} must not be empty"));
    }
}

fn visit_selection_references(
    expression: &crate::SelectionExprIR,
    path: &str,
    by_id: &BTreeMap<&str, &crate::SelectionDefinitionIR>,
    errors: &mut Vec<String>,
) {
    match expression {
        crate::SelectionExprIR::And { expressions }
        | crate::SelectionExprIR::Or { expressions }
        | crate::SelectionExprIR::Xor { expressions } => {
            for (index, child) in expressions.iter().enumerate() {
                visit_selection_references(
                    child,
                    &format!("{path}.expressions[{index}]"),
                    by_id,
                    errors,
                );
            }
        }
        crate::SelectionExprIR::Not { expression } => {
            visit_selection_references(expression, &format!("{path}.expression"), by_id, errors)
        }
        crate::SelectionExprIR::Ref { selection_id }
            if !selection_id.trim().is_empty() && !by_id.contains_key(selection_id.as_str()) =>
        {
            errors.push(format!(
                "selection_unknown_reference: {path}.selection_id '{selection_id}' does not exist"
            ));
        }
        _ => {}
    }
}

fn validate_selection_reference_cycles(
    by_id: &BTreeMap<&str, &crate::SelectionDefinitionIR>,
    errors: &mut Vec<String>,
) {
    fn visit<'a>(
        id: &'a str,
        by_id: &BTreeMap<&'a str, &'a crate::SelectionDefinitionIR>,
        visiting: &mut BTreeSet<&'a str>,
        visited: &mut BTreeSet<&'a str>,
        errors: &mut Vec<String>,
    ) {
        if visited.contains(id) {
            return;
        }
        if !visiting.insert(id) {
            errors.push(format!(
                "selection_reference_cycle: selection '{id}' participates in a reference cycle"
            ));
            return;
        }
        if let Some(definition) = by_id.get(id) {
            let mut references = Vec::new();
            collect_selection_references(&definition.expression, &mut references);
            for reference in references {
                if by_id.contains_key(reference) {
                    visit(reference, by_id, visiting, visited, errors);
                }
            }
        }
        visiting.remove(id);
        visited.insert(id);
    }

    let mut visiting = BTreeSet::new();
    let mut visited = BTreeSet::new();
    for id in by_id.keys().copied() {
        visit(id, by_id, &mut visiting, &mut visited, errors);
    }
}

fn collect_selection_references<'a>(
    expression: &'a crate::SelectionExprIR,
    references: &mut Vec<&'a str>,
) {
    match expression {
        crate::SelectionExprIR::And { expressions }
        | crate::SelectionExprIR::Or { expressions }
        | crate::SelectionExprIR::Xor { expressions } => {
            for child in expressions {
                collect_selection_references(child, references);
            }
        }
        crate::SelectionExprIR::Not { expression } => {
            collect_selection_references(expression, references)
        }
        crate::SelectionExprIR::Ref { selection_id } => references.push(selection_id),
        _ => {}
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct ExpandedSelectionMetrics {
    nodes: usize,
    references: usize,
    depth: usize,
}

impl ExpandedSelectionMetrics {
    fn leaf() -> Self {
        Self {
            nodes: 1,
            references: 0,
            depth: 1,
        }
    }

    fn parent(children: impl IntoIterator<Item = Self>) -> Self {
        let mut metrics = Self::leaf();
        let mut child_depth = 0;
        for child in children {
            metrics.nodes = metrics.nodes.saturating_add(child.nodes);
            metrics.references = metrics.references.saturating_add(child.references);
            child_depth = child_depth.max(child.depth);
        }
        metrics.depth = 1usize.saturating_add(child_depth);
        metrics
    }
}

fn validate_expanded_selection_limits(
    by_id: &BTreeMap<&str, &crate::SelectionDefinitionIR>,
    limits: crate::SelectionLimits,
    errors: &mut Vec<String>,
) {
    let mut memo = BTreeMap::new();
    for selection_id in by_id.keys().copied() {
        let metrics =
            expanded_definition_metrics(selection_id, by_id, &mut memo, &mut BTreeSet::new());
        if metrics.depth > limits.max_depth {
            errors.push(format!(
                "selection_complexity_exceeded: selection '{selection_id}' has expanded depth {}; maximum is {}",
                metrics.depth, limits.max_depth
            ));
        }
        if metrics.nodes > limits.max_nodes {
            errors.push(format!(
                "selection_complexity_exceeded: selection '{selection_id}' has {} expanded nodes; maximum is {}",
                metrics.nodes, limits.max_nodes
            ));
        }
        if metrics.references > limits.max_references {
            errors.push(format!(
                "selection_complexity_exceeded: selection '{selection_id}' has {} expanded references; maximum is {}",
                metrics.references, limits.max_references
            ));
        }
    }
}

fn expanded_definition_metrics(
    selection_id: &str,
    by_id: &BTreeMap<&str, &crate::SelectionDefinitionIR>,
    memo: &mut BTreeMap<String, ExpandedSelectionMetrics>,
    visiting: &mut BTreeSet<String>,
) -> ExpandedSelectionMetrics {
    if let Some(metrics) = memo.get(selection_id) {
        return *metrics;
    }
    if !visiting.insert(selection_id.to_string()) {
        return ExpandedSelectionMetrics::default();
    }
    let metrics = by_id
        .get(selection_id)
        .map_or_else(ExpandedSelectionMetrics::default, |definition| {
            expanded_expression_metrics(&definition.expression, by_id, memo, visiting)
        });
    visiting.remove(selection_id);
    memo.insert(selection_id.to_string(), metrics);
    metrics
}

fn expanded_expression_metrics(
    expression: &crate::SelectionExprIR,
    by_id: &BTreeMap<&str, &crate::SelectionDefinitionIR>,
    memo: &mut BTreeMap<String, ExpandedSelectionMetrics>,
    visiting: &mut BTreeSet<String>,
) -> ExpandedSelectionMetrics {
    match expression {
        crate::SelectionExprIR::AllMagnetic {}
        | crate::SelectionExprIR::InObject { .. }
        | crate::SelectionExprIR::InRegion { .. } => ExpandedSelectionMetrics::leaf(),
        crate::SelectionExprIR::InsideGeometry { geometry, .. } => {
            ExpandedSelectionMetrics::parent([expanded_geometry_metrics(geometry)])
        }
        crate::SelectionExprIR::Compare { lhs, rhs, .. } => ExpandedSelectionMetrics::parent([
            expanded_scalar_metrics(lhs),
            expanded_scalar_metrics(rhs),
        ]),
        crate::SelectionExprIR::Approx { value, target, .. } => ExpandedSelectionMetrics::parent([
            expanded_scalar_metrics(value),
            expanded_scalar_metrics(target),
        ]),
        crate::SelectionExprIR::Between { value, .. } => {
            ExpandedSelectionMetrics::parent([expanded_scalar_metrics(value)])
        }
        crate::SelectionExprIR::And { expressions }
        | crate::SelectionExprIR::Or { expressions }
        | crate::SelectionExprIR::Xor { expressions } => ExpandedSelectionMetrics::parent(
            expressions
                .iter()
                .map(|child| expanded_expression_metrics(child, by_id, memo, visiting)),
        ),
        crate::SelectionExprIR::Not { expression } => {
            ExpandedSelectionMetrics::parent([expanded_expression_metrics(
                expression, by_id, memo, visiting,
            )])
        }
        crate::SelectionExprIR::Ref { selection_id } => {
            let target = expanded_definition_metrics(selection_id, by_id, memo, visiting);
            let mut metrics = ExpandedSelectionMetrics::parent([target]);
            metrics.references = metrics.references.saturating_add(1);
            metrics
        }
    }
}

fn expanded_scalar_metrics(scalar: &crate::SelectionScalarExprIR) -> ExpandedSelectionMetrics {
    match scalar {
        crate::SelectionScalarExprIR::Abs { value } => {
            ExpandedSelectionMetrics::parent([expanded_scalar_metrics(value)])
        }
        _ => ExpandedSelectionMetrics::leaf(),
    }
}

fn expanded_geometry_metrics(geometry: &crate::GeometryPredicateIR) -> ExpandedSelectionMetrics {
    match geometry {
        crate::GeometryPredicateIR::Union { a, b }
        | crate::GeometryPredicateIR::Intersection { a, b }
        | crate::GeometryPredicateIR::Xor { a, b } => ExpandedSelectionMetrics::parent([
            expanded_geometry_metrics(a),
            expanded_geometry_metrics(b),
        ]),
        crate::GeometryPredicateIR::Difference { base, tool } => {
            ExpandedSelectionMetrics::parent([
                expanded_geometry_metrics(base),
                expanded_geometry_metrics(tool),
            ])
        }
        crate::GeometryPredicateIR::Complement { geometry, domain } => {
            ExpandedSelectionMetrics::parent([
                expanded_geometry_metrics(geometry),
                expanded_geometry_metrics(domain),
            ])
        }
        crate::GeometryPredicateIR::Affine { geometry, .. } => {
            ExpandedSelectionMetrics::parent([expanded_geometry_metrics(geometry)])
        }
        _ => ExpandedSelectionMetrics::leaf(),
    }
}

pub(crate) fn vector3_is_finite(vector: &[f64; 3]) -> bool {
    vector.iter().all(|value| value.is_finite())
}

fn vector3_norm_sq(vector: &[f64; 3]) -> f64 {
    vector[0] * vector[0] + vector[1] * vector[1] + vector[2] * vector[2]
}

fn dot(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(crate) fn validate_physics_object_problem(problem: &ProblemIRV04) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    for geometry in &problem.geometry.entries {
        if geometry.contains_woodpile() {
            crate::validate_geometry_for_backend(geometry, problem.backend_policy.requested_backend, &mut errors);
        }
    }
    validate_v04_magnetization_constraints(problem, &mut errors);
    crate::validate_antenna_composition(problem, &mut errors);
    if let Some(mesh_semantics) = &problem.mesh_semantics {
        if let Err(mesh_errors) = mesh_semantics.validate() {
            errors.extend(mesh_errors);
        }
    }
    if let Some(automatic) = problem
        .fem_mesh_policy()
        .and_then(|policy| policy.automatic.as_ref())
    {
        if matches!(
            problem.backend_policy.requested_backend,
            crate::BackendTarget::Fdm | crate::BackendTarget::Hybrid
        ) {
            errors.push("mesh_semantics.requested_policy.automatic requires FEM execution".to_string());
        }
        for id in &automatic.body_object_ids {
            if !problem.objects.iter().any(|object| object.object_id == *id) {
                errors.push(format!(
                    "mesh_semantics.requested_policy.automatic references unknown object '{id}'"
                ));
            }
        }
    }
    if problem.ir_version != crate::PROBLEM_IR_V04_VERSION {
        errors.push(format!(
            "ir_version must be '{}' for ProblemIRV04",
            crate::PROBLEM_IR_V04_VERSION
        ));
    }
    for (field, version) in [
        (
            "script_api_version",
            problem.problem_meta.script_api_version.as_str(),
        ),
        (
            "serializer_version",
            problem.problem_meta.serializer_version.as_str(),
        ),
    ] {
        if version != crate::PROBLEM_IR_V04_VERSION {
            errors.push(format!(
                "problem_meta.{field} must be '{}' for ProblemIRV04 (found '{version}')",
                crate::PROBLEM_IR_V04_VERSION
            ));
        }
    }
    errors.extend(problem.study.validation_errors());
    let geometry_ids: BTreeSet<&str> = problem
        .geometry
        .entries
        .iter()
        .map(crate::GeometryEntryIR::name)
        .collect();
    let mut object_ids = BTreeSet::new();
    let mut object_names = BTreeSet::new();
    for (index, object) in problem.objects.iter().enumerate() {
        if object.schema_version != PHYSICS_OBJECT_SCHEMA_VERSION {
            errors.push(format!(
                "objects[{index}].schema_version must be '{PHYSICS_OBJECT_SCHEMA_VERSION}'"
            ));
        }
        if object.object_id.trim().is_empty() {
            errors.push(format!("objects[{index}].object_id must not be empty"));
        } else if !object_ids.insert(object.object_id.as_str()) {
            errors.push(format!(
                "objects[{index}] duplicate object_id '{}'",
                object.object_id
            ));
        }
        if object.name.trim().is_empty() {
            errors.push(format!("objects[{index}].name must not be empty"));
        } else if !object_names.insert(object.name.as_str()) {
            errors.push(format!("objects[{index}] duplicate name '{}'", object.name));
        }
        if !geometry_ids.contains(object.geometry_id.as_str()) {
            errors.push(format!(
                "objects[{index}] geometry_id '{}' does not exist",
                object.geometry_id
            ));
        }
    }

    let object_ids: BTreeSet<&str> = problem
        .objects
        .iter()
        .map(|object| object.object_id.as_str())
        .collect();
    let mut material_ids = BTreeSet::new();
    for (index, material) in problem.materials.iter().enumerate() {
        if material.name.trim().is_empty() {
            errors.push(format!("materials[{index}].name must not be empty"));
        } else if !material_ids.insert(material.name.as_str()) {
            errors.push(format!(
                "materials[{index}] duplicate name '{}'",
                material.name
            ));
        }
    }

    let mut region_ids = BTreeSet::new();
    for (index, region) in problem.object_regions.iter().enumerate() {
        if region.region_id.trim().is_empty() {
            errors.push(format!(
                "object_regions[{index}].region_id must not be empty"
            ));
        } else if !region_ids.insert(region.region_id.as_str()) {
            errors.push(format!(
                "object_regions[{index}] duplicate region_id '{}'",
                region.region_id
            ));
        }
        if region.owner_object.trim().is_empty() {
            errors.push(format!(
                "object_regions[{index}].owner_object must not be empty"
            ));
        } else if !object_ids.contains(region.owner_object.as_str()) {
            errors.push(format!(
                "object_regions[{index}].owner_object '{}' does not reference an existing object_id",
                region.owner_object
            ));
        }
    }

    let object_region_ids: BTreeSet<(&str, &str)> = problem
        .object_regions
        .iter()
        .map(|region| (region.owner_object.as_str(), region.region_id.as_str()))
        .collect();
    for (index, region) in problem.object_regions.iter().enumerate() {
        for (override_index, value) in region.material_overrides.iter().enumerate() {
            if let Err(error) = value.value.validate_unit(value.parameter) {
                errors.push(format!(
                    "object_regions[{index}].material_overrides[{override_index}]: {error}"
                ));
            }
        }
    }
    for (index, assignment) in problem.material_parameter_fields.iter().enumerate() {
        if let Err(error) = assignment.value.validate_unit(assignment.parameter) {
            errors.push(format!("material_parameter_fields[{index}]: {error}"));
        }
    }
    let mut assignment_ids = BTreeSet::new();
    for (index, assignment) in problem.material_assignments.iter().enumerate() {
        if assignment.schema_version != OBJECT_MATERIAL_ASSIGNMENT_SCHEMA_VERSION {
            errors.push(format!(
                "material_assignments[{index}].schema_version must be '{OBJECT_MATERIAL_ASSIGNMENT_SCHEMA_VERSION}'"
            ));
        }
        if assignment.assignment_id.trim().is_empty() {
            errors.push(format!(
                "material_assignments[{index}].assignment_id must not be empty"
            ));
        } else if !assignment_ids.insert(assignment.assignment_id.as_str()) {
            errors.push(format!(
                "material_assignments[{index}] duplicate assignment_id '{}'",
                assignment.assignment_id
            ));
        }
        validate_object_region_reference(
            &format!("material_assignments[{index}]"),
            &assignment.target,
            &object_ids,
            &object_region_ids,
            &mut errors,
        );
        if !material_ids.contains(assignment.material_id.as_str()) {
            errors.push(format!(
                "material_assignments[{index}] missing material '{}'",
                assignment.material_id
            ));
        }
    }

    for (object_index, object) in problem.objects.iter().enumerate() {
        let mut seen_assignment_ids = BTreeSet::new();
        for assignment_id in &object.material_assignment_ids {
            if !seen_assignment_ids.insert(assignment_id.as_str()) {
                errors.push(format!(
                    "objects[{object_index}] duplicate material_assignment_id '{assignment_id}'"
                ));
            }
            match problem
                .material_assignments
                .iter()
                .find(|assignment| assignment.assignment_id == *assignment_id)
            {
                None => errors.push(format!(
                    "objects[{object_index}] material_assignment_id '{assignment_id}' does not exist"
                )),
                Some(assignment) if assignment.target.object_id != object.object_id => errors.push(
                    format!(
                        "objects[{object_index}] material_assignment_id '{assignment_id}' targets a different object"
                    ),
                ),
                Some(_) => {}
            }
        }
    }

    let mut module_ids = BTreeSet::new();
    for (index, module) in problem.magnetization_modules.iter().enumerate() {
        if module.schema_version != MAGNETIZATION_MODULE_SCHEMA_VERSION {
            errors.push(format!(
                "magnetization_modules[{index}].schema_version must be '{MAGNETIZATION_MODULE_SCHEMA_VERSION}'"
            ));
        }
        if module.module_id.trim().is_empty() || !module_ids.insert(module.module_id.as_str()) {
            errors.push(format!(
                "magnetization_modules[{index}].module_id must be non-empty and unique"
            ));
        }
        validate_object_region_reference(
            &format!("magnetization_modules[{index}]"),
            &module.target,
            &object_ids,
            &object_region_ids,
            &mut errors,
        );
        if let Some(config) = &module.absorbing_boundary {
            let path = format!("magnetization_modules[{index}].absorbing_boundary");
            crate::validate_absorbing_boundary_config(&path, config, &mut errors);
            let owner = module.target.object_id.as_str();
            for region_id in config.referenced_regions() {
                if !object_region_ids.contains(&(owner, region_id)) {
                    errors.push(format!("{path} references missing region '{region_id}' on '{owner}'"));
                }
            }
        }
        if !material_ids.contains(module.material_id.as_str()) {
            errors.push(format!(
                "magnetization_modules[{index}] missing material '{}'",
                module.material_id
            ));
        }
        if !problem.material_assignments.iter().any(|assignment| {
            assignment.target == module.target && assignment.material_id == module.material_id
        }) {
            errors.push(format!(
                "magnetization_modules[{index}] material '{}' is not assigned to its target",
                module.material_id
            ));
        }
    }

    let mut interface_ids = BTreeSet::new();
    for (index, interface) in problem.interfaces.iter().enumerate() {
        if interface.schema_version != PHYSICS_INTERFACE_SCHEMA_VERSION {
            errors.push(format!(
                "interfaces[{index}].schema_version must be '{PHYSICS_INTERFACE_SCHEMA_VERSION}'"
            ));
        }
        if interface.interface_id.trim().is_empty()
            || !interface_ids.insert(interface.interface_id.as_str())
        {
            errors.push(format!(
                "interfaces[{index}].interface_id must be non-empty and unique"
            ));
        }
        if interface.name.trim().is_empty() {
            errors.push(format!("interfaces[{index}].name must not be empty"));
        }
        validate_surface_reference(
            &format!("interfaces[{index}].side_a"),
            &interface.side_a,
            &object_ids,
            &mut errors,
        );
        validate_surface_reference(
            &format!("interfaces[{index}].side_b"),
            &interface.side_b,
            &object_ids,
            &mut errors,
        );
        if interface.side_a.object_id == interface.side_b.object_id {
            errors.push(format!(
                "interfaces[{index}] must reference two different object owners"
            ));
        }
        if !vector3_is_finite(&interface.side_a_to_side_b)
            || vector3_norm_sq(&interface.side_a_to_side_b) <= 1e-30
        {
            errors.push(format!(
                "interfaces[{index}].side_a_to_side_b must be finite and non-zero"
            ));
        }
    }

    let ferromagnet_object_ids: BTreeSet<&str> = problem
        .objects
        .iter()
        .filter(|object| object.object_type == crate::PhysicsObjectTypeIR::Ferromagnet)
        .map(|object| object.object_id.as_str())
        .collect();
    validate_v2_mechanics_components(
        &problem.elasticity_modules,
        &problem.magnetoelastic_modules,
        &problem.acoustic_drives,
        &problem.mechanical_bcs,
        problem.equilibrium_mechanical_state.as_ref(),
        &object_ids,
        &ferromagnet_object_ids,
        &object_region_ids,
        &mut errors,
    );
    validate_v22_mechanics_extensions(
        &problem.elasticity_modules,
        &problem.mechanical_interfaces,
        &object_ids,
        &mut errors,
    );
    validate_v2_piezoelectric_components(
        &problem.elasticity_modules,
        &problem.piezoelectric_modules,
        &problem.electric_bcs,
        &object_ids,
        &mut errors,
    );
    let has_v04_mechanics_model = problem
        .energy_terms
        .iter()
        .any(|term| matches!(term, EnergyTermIR::Magnetoelastic { .. }))
        || !problem.elasticity_modules.is_empty()
        || !problem.magnetoelastic_modules.is_empty();
    let study_validation_view = problem.study.legacy_validation_view();
    validate_study_mechanics_contract(
        &study_validation_view,
        has_v04_mechanics_model,
        false,
        &mut errors,
    );

    if errors.is_empty() {
        if let crate::SpatialRepresentationIR::Waveguide2p5d {
            frame,
            cross_section_mesh,
            region_targets,
            magnetostatic_bc,
        } = problem.study.spatial_representation()
        {
            match crate::validate_waveguide_frame(*frame) {
                Err(error) => errors.push(format!("study.spatial_representation.frame: {error}")),
                Ok(validated_frame) => {
                    let k_errors = crate::study_v04::validate_waveguide_k_sampling(
                        &problem.study,
                        &validated_frame,
                    );
                    if !k_errors.is_empty() {
                        errors.extend(k_errors);
                    } else {
                        match crate::waveguide_mesh_bindings::validate_waveguide_registry_bindings_for_validated_problem(
                            problem,
                            cross_section_mesh,
                            region_targets,
                        ) {
                            Err(error) => errors.push(format!(
                                "study.spatial_representation: {error}"
                            )),
                            Ok(registry) => {
                                match crate::waveguide_mesh_dirichlet::validate_finite_air_dirichlet_bindings(
                                    &registry,
                                    magnetostatic_bc.boundary_component_ids(),
                                ) {
                                    Err(error) => errors.push(format!(
                                        "study.spatial_representation.magnetostatic_bc: {error}"
                                    )),
                                    Ok(dirichlet) => {
                                        if let Err(error) =
                                            crate::waveguide_mesh_world::validate_waveguide_world_mapping(
                                                &dirichlet,
                                                &validated_frame,
                                            )
                                        {
                                            errors.push(format!(
                                                "study.spatial_representation.frame: {error}"
                                            ));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn validate_object_region_reference(
    label: &str,
    target: &crate::RegionRefIR,
    object_ids: &BTreeSet<&str>,
    object_region_ids: &BTreeSet<(&str, &str)>,
    errors: &mut Vec<String>,
) {
    if !object_ids.contains(target.object_id.as_str()) {
        errors.push(format!(
            "{label} missing target object '{}'",
            target.object_id
        ));
        return;
    }
    if let Some(region_id) = target.region_id.as_deref() {
        if !object_region_ids.contains(&(target.object_id.as_str(), region_id)) {
            errors.push(format!(
                "{label} missing target region '{}/{}'",
                target.object_id, region_id
            ));
        }
    }
}

fn validate_surface_reference(
    label: &str,
    surface: &crate::SurfaceRefIR,
    object_ids: &BTreeSet<&str>,
    errors: &mut Vec<String>,
) {
    if !object_ids.contains(surface.object_id.as_str()) {
        errors.push(format!(
            "{label} references missing surface owner '{}'",
            surface.object_id
        ));
    }
    if surface.surface_id.trim().is_empty() {
        errors.push(format!("{label}.surface_id must not be empty"));
    }
    if !vector3_is_finite(&surface.orientation) || vector3_norm_sq(&surface.orientation) <= 1e-30 {
        errors.push(format!("{label}.orientation must be finite and non-zero"));
    }
}

pub(crate) fn validate_planar_monitors(problem: &ProblemIR, errors: &mut Vec<String>) {
    let magnet_names: BTreeSet<&str> = problem
        .magnets
        .iter()
        .map(|magnet| magnet.name.as_str())
        .collect();
    let region_ids: BTreeSet<(&str, &str)> = problem
        .object_regions
        .iter()
        .map(|region| (region.owner_object.as_str(), region.region_id.as_str()))
        .collect();
    let mut ids = BTreeSet::new();
    let mut names = BTreeSet::new();

    for (index, monitor) in problem.planar_monitors.iter().enumerate() {
        let label = format!("planar_monitors[{index}]");
        if monitor.id.trim().is_empty() || !ids.insert(monitor.id.as_str()) {
            errors.push(format!("{label} id must be non-empty and unique"));
        }
        if monitor.name.trim().is_empty() || !names.insert(monitor.name.as_str()) {
            errors.push(format!("{label} name must be non-empty and unique"));
        }

        match &monitor.target {
            MonitorTargetIR::MagneticDomain | MonitorTargetIR::Domain => {}
            MonitorTargetIR::Object { object_id } => {
                if !magnet_names.contains(object_id.as_str()) {
                    errors.push(format!(
                        "{label} target object '{object_id}' does not exist"
                    ));
                }
            }
            MonitorTargetIR::Region {
                object_id,
                region_id,
            } => {
                if !region_ids.contains(&(object_id.as_str(), region_id.as_str())) {
                    errors.push(format!(
                        "{label} target region '{object_id}/{region_id}' does not exist"
                    ));
                }
            }
        }

        let frame = &monitor.frame;
        if !vector3_is_finite(&frame.origin_m) {
            errors.push(format!("{label} frame origin_m must be finite"));
        }
        for (name, vector) in [
            ("u_axis", &frame.u_axis),
            ("v_axis", &frame.v_axis),
            ("normal", &frame.normal),
        ] {
            if !vector3_is_finite(vector) {
                errors.push(format!("{label} frame {name} must be finite"));
            } else if (vector3_norm_sq(vector).sqrt() - 1.0).abs() > 1e-12 {
                errors.push(format!("{label} frame {name} must be normalized"));
            }
        }
        if vector3_is_finite(&frame.u_axis)
            && vector3_is_finite(&frame.v_axis)
            && vector3_is_finite(&frame.normal)
        {
            for (a_name, a, b_name, b) in [
                ("u_axis", &frame.u_axis, "v_axis", &frame.v_axis),
                ("u_axis", &frame.u_axis, "normal", &frame.normal),
                ("v_axis", &frame.v_axis, "normal", &frame.normal),
            ] {
                if dot(a, b).abs() > 1e-12 {
                    errors.push(format!(
                        "{label} frame {a_name} and {b_name} must be orthogonal"
                    ));
                }
            }
            let cross_uv = [
                frame.u_axis[1] * frame.v_axis[2] - frame.u_axis[2] * frame.v_axis[1],
                frame.u_axis[2] * frame.v_axis[0] - frame.u_axis[0] * frame.v_axis[2],
                frame.u_axis[0] * frame.v_axis[1] - frame.u_axis[1] * frame.v_axis[0],
            ];
            if dot(&cross_uv, &frame.normal) < 1.0 - 1e-12 {
                errors.push(format!("{label} frame must be right-handed"));
            }
        }
        if frame.normalization_version != PLANAR_FRAME_NORMALIZATION_VERSION {
            errors.push(format!(
                "{label} frame normalization_version must be '{PLANAR_FRAME_NORMALIZATION_VERSION}'"
            ));
        }
        match &frame.extent {
            PlanarExtentIR::Explicit {
                u_min_m,
                u_max_m,
                v_min_m,
                v_max_m,
            } => {
                if !u_min_m.is_finite()
                    || !u_max_m.is_finite()
                    || !v_min_m.is_finite()
                    || !v_max_m.is_finite()
                    || u_min_m >= u_max_m
                {
                    errors.push(format!(
                        "{label} frame extent requires finite u_min_m < u_max_m"
                    ));
                }
                if v_min_m >= v_max_m {
                    errors.push(format!(
                        "{label} frame extent requires finite v_min_m < v_max_m"
                    ));
                }
            }
            PlanarExtentIR::TargetBounds { padding_m }
            | PlanarExtentIR::MagneticDomain { padding_m }
            | PlanarExtentIR::Universe { padding_m } => {
                if !padding_m.is_finite() || *padding_m < 0.0 {
                    errors.push(format!(
                        "{label} frame extent padding_m must be finite and >= 0"
                    ));
                }
            }
        }

        match &monitor.operator {
            PlanarOperatorIR::PlaneSample => {}
            PlanarOperatorIR::SlabAverage { thickness_m } => {
                if !thickness_m.is_finite() || *thickness_m <= 0.0 {
                    errors.push(format!(
                        "{label} slab_average thickness_m must be finite and > 0"
                    ));
                }
            }
            PlanarOperatorIR::DepthProjection {
                reduction,
                empty_policy,
            } => {
                if matches!(empty_policy, EmptyPolicyIR::IncludeAirAsZero)
                    && !matches!(reduction, crate::PlanarReductionIR::MeanOccupied)
                {
                    errors.push(format!(
                        "{label} include_air_as_zero is valid only for mean_occupied"
                    ));
                }
            }
            PlanarOperatorIR::SurfaceProjection { boundary, .. } => match boundary {
                SurfaceBoundarySelectorIR::ObjectBoundary => {}
                SurfaceBoundarySelectorIR::RegionBoundary { region_id } => {
                    if region_id.trim().is_empty() {
                        errors.push(format!("{label} surface region_id must not be empty"));
                    }
                }
                SurfaceBoundarySelectorIR::NamedSurface { surface_id } => {
                    if surface_id.trim().is_empty() {
                        errors.push(format!("{label} surface_id must not be empty"));
                    }
                }
            },
        }
    }
}

pub(crate) fn validate_texture_monitors(problem: &ProblemIR, errors: &mut Vec<String>) {
    let monitors: Vec<(usize, &crate::TextureMonitorIR)> = problem
        .study
        .sampling()
        .outputs
        .iter()
        .enumerate()
        .filter_map(|(idx, output)| match output {
            crate::OutputIR::TextureMonitor(monitor) => Some((idx, monitor)),
            _ => None,
        })
        .collect();
    if monitors.is_empty() {
        return;
    }

    if !matches!(problem.study, crate::StudyIR::TimeEvolution { .. }) {
        for (_, monitor) in &monitors {
            errors.push(format!(
                "texture_monitor '{}' requires a time-evolution Run stage (StudyIR::TimeEvolution); study kind '{:?}' is incompatible with physical-time texture monitoring",
                monitor.monitor_id,
                problem.study.kind()
            ));
        }
    }

    let active_stage_id = problem
        .problem_meta
        .runtime_metadata
        .get("active_stage_id")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());

    let magnet_names: BTreeSet<&str> = problem
        .magnets
        .iter()
        .map(|magnet| magnet.name.as_str())
        .collect();
    let magnet_regions: BTreeSet<&str> = problem
        .magnets
        .iter()
        .map(|magnet| magnet.region.as_str())
        .collect();
    let magnet_geometries: BTreeSet<&str> = problem
        .regions
        .iter()
        .filter(|region| magnet_regions.contains(region.name.as_str()))
        .map(|region| region.geometry.as_str())
        .collect();
    let mut valid_magnetic_objects: BTreeSet<&str> = magnet_names.clone();
    for obj in &problem.physics_objects {
        let is_magnetic = magnet_names.contains(obj.name.as_str())
            || magnet_names.contains(obj.object_id.as_str())
            || magnet_geometries.contains(obj.geometry_id.as_str());
        if is_magnetic {
            valid_magnetic_objects.insert(obj.object_id.as_str());
            valid_magnetic_objects.insert(obj.name.as_str());
        }
    }

    let object_region_pairs: BTreeSet<(&str, &str)> = problem
        .object_regions
        .iter()
        .map(|region| (region.owner_object.as_str(), region.region_id.as_str()))
        .collect();
    let all_region_ids: BTreeSet<&str> = problem
        .object_regions
        .iter()
        .map(|region| region.region_id.as_str())
        .chain(problem.regions.iter().map(|region| region.name.as_str()))
        .collect();

    let mut valid_mask_ids: BTreeSet<&str> = BTreeSet::new();
    for sel in &problem.selections {
        valid_mask_ids.insert(sel.id.as_str());
        if let Some(name) = sel.name.as_deref() {
            valid_mask_ids.insert(name);
        }
    }
    for asset in &problem.material_field_assets {
        valid_mask_ids.insert(asset.asset_id.as_str());
    }
    for drive in &problem.mask_field_drives {
        valid_mask_ids.insert(drive.id.as_str());
    }

    let mut seen_ids = BTreeSet::new();
    let mut seen_names = BTreeSet::new();
    for (idx, monitor) in monitors {
        let label = format!("sampling.outputs[{idx}].texture_monitor");
        if !monitor.monitor_id.trim().is_empty() && !seen_ids.insert(monitor.monitor_id.as_str()) {
            errors.push(format!(
                "{label} duplicate texture_monitor monitor_id '{}'",
                monitor.monitor_id
            ));
        }
        if !monitor.name.trim().is_empty() && !seen_names.insert(monitor.name.as_str()) {
            errors.push(format!(
                "{label} duplicate texture_monitor name '{}'",
                monitor.name
            ));
        }
        if let (Some(target_stage), Some(active_stage)) =
            (monitor.stage_id.as_deref(), active_stage_id)
        {
            if target_stage.trim() != active_stage {
                errors.push(format!(
                    "{label} ('{}') targets stage_id '{}', which is incompatible with active stage '{}'",
                    monitor.monitor_id, target_stage, active_stage
                ));
            }
        }
        if valid_magnetic_objects.is_empty() {
            errors.push(format!(
                "{label} ('{}') requires at least one magnetic object in the scene",
                monitor.monitor_id
            ));
        } else if let Some(object_id) = monitor.object_id.as_deref() {
            let trimmed = object_id.trim();
            if !trimmed.is_empty() && !valid_magnetic_objects.contains(trimmed) {
                errors.push(format!(
                    "{label} ('{}') target object_id '{}' does not exist or is not a magnetic object",
                    monitor.monitor_id, trimmed
                ));
            }
        }
        if let Some(region_id) = monitor.support.region_id.as_deref() {
            let trimmed_reg = region_id.trim();
            if !trimmed_reg.is_empty() {
                let valid_region = match monitor.object_id.as_deref().map(str::trim) {
                    Some(obj) if !obj.is_empty() && !problem.object_regions.is_empty() => {
                        object_region_pairs.contains(&(obj, trimmed_reg))
                    }
                    _ => all_region_ids.contains(trimmed_reg),
                };
                if !valid_region {
                    errors.push(format!(
                        "{label} ('{}') support.region_id '{}' does not exist on target object",
                        monitor.monitor_id, trimmed_reg
                    ));
                }
            }
        }
        if let Some(mask_id) = monitor.support.mask_id.as_deref() {
            let trimmed_mask = mask_id.trim();
            if !trimmed_mask.is_empty() && !valid_mask_ids.contains(trimmed_mask) {
                errors.push(format!(
                    "{label} ('{}') support.mask_id '{}' does not reference an existing selection or mask asset",
                    monitor.monitor_id, trimmed_mask
                ));
            }
        }
    }
}

fn validate_field_sinc(
    label: &str,
    axis: &[f64; 3],
    period_m: f64,
    center_m: f64,
    width_m: Option<f64>,
    window: &str,
    errors: &mut Vec<String>,
) {
    if !vector3_is_finite(axis) || vector3_norm_sq(axis) <= 1e-30 {
        errors.push(format!("{label} axis must be finite and non-zero"));
    }
    if !period_m.is_finite() || period_m <= 0.0 {
        errors.push(format!("{label} period_m must be finite and > 0"));
    }
    if !center_m.is_finite() {
        errors.push(format!("{label} center_m must be finite"));
    }
    if width_m.is_some_and(|value| !value.is_finite() || value <= 0.0) {
        errors.push(format!("{label} width_m must be finite and > 0"));
    }
    if !matches!(window, "none" | "hann") {
        errors.push(format!("{label} window must be 'none' or 'hann'"));
    }
}

fn validate_field_spatial_profile(
    index: usize,
    profile: &FieldSpatialProfileIR,
    geometry_names: &BTreeSet<&str>,
    errors: &mut Vec<String>,
) {
    let label = format!("field_drives[{index}] spatial_profile");
    match profile {
        FieldSpatialProfileIR::Uniform {} => {}
        FieldSpatialProfileIR::Sinc {
            axis,
            period_m,
            center_m,
            width_m,
            window,
        } => {
            validate_field_sinc(&label, axis, *period_m, *center_m, *width_m, window, errors);
        }
        FieldSpatialProfileIR::GeometryMask {
            object_id,
            envelope,
        } => {
            if !geometry_names.contains(object_id.as_str()) {
                errors.push(format!(
                    "{label} geometry mask object '{object_id}' does not exist"
                ));
            }
            if let FieldEnvelopeIR::Sinc {
                axis,
                period_m,
                center_m,
                width_m,
                window,
            } = envelope
            {
                validate_field_sinc(
                    format!("{label} envelope").as_str(),
                    axis,
                    *period_m,
                    *center_m,
                    *width_m,
                    window,
                    errors,
                );
            }
        }
        FieldSpatialProfileIR::GaussianPlaneWave {
            center_x_m,
            center_y_m,
            carrier_origin_x_m,
            sigma_x_m,
            sigma_y_m,
            wavelength_m,
            carrier_phase_rad,
        } => {
            for (name, value) in [
                ("center_x_m", *center_x_m),
                ("center_y_m", *center_y_m),
                ("carrier_origin_x_m", *carrier_origin_x_m),
                ("carrier_phase_rad", *carrier_phase_rad),
            ] {
                if !value.is_finite() {
                    errors.push(format!("{label} {name} must be finite"));
                }
            }
            for (name, value) in [
                ("sigma_x_m", *sigma_x_m),
                ("sigma_y_m", *sigma_y_m),
                ("wavelength_m", *wavelength_m),
            ] {
                if !value.is_finite() || value <= 0.0 {
                    errors.push(format!("{label} {name} must be finite and > 0"));
                }
            }
        }
    }
}

pub(crate) fn validate_field_drives(problem: &ProblemIR, errors: &mut Vec<String>) {
    let magnet_names: BTreeSet<&str> = problem
        .magnets
        .iter()
        .map(|magnet| magnet.name.as_str())
        .collect();
    let geometry_names: BTreeSet<&str> = problem
        .geometry
        .entries
        .iter()
        .map(|geometry| geometry.name())
        .collect();
    let region_ids: BTreeSet<(&str, &str)> = problem
        .object_regions
        .iter()
        .map(|region| (region.owner_object.as_str(), region.region_id.as_str()))
        .collect();
    let declared_stage_ids = declared_pipeline_stage_ids(&problem.problem_meta.runtime_metadata);
    let enabled_stage_ids = enabled_pipeline_stage_ids(&problem.problem_meta.runtime_metadata);
    let active_stage_id = problem
        .problem_meta
        .runtime_metadata
        .get("active_stage_id")
        .and_then(|value| value.as_str());
    if let Some(value) = problem
        .problem_meta
        .runtime_metadata
        .get("stage_start_time_s")
    {
        if value
            .as_f64()
            .is_none_or(|time| !time.is_finite() || time < 0.0)
        {
            errors.push(
                "runtime_metadata.stage_start_time_s must be finite and non-negative".to_string(),
            );
        }
    }
    if let Some(value) = problem
        .problem_meta
        .runtime_metadata
        .get("stage_waveform_origin_time_s")
    {
        let start = problem
            .problem_meta
            .runtime_metadata
            .get("stage_start_time_s")
            .and_then(|value| value.as_f64());
        if value.as_f64().is_none_or(|origin| {
            !origin.is_finite() || origin < 0.0 || start.is_none_or(|start| origin > start)
        }) {
            errors.push("runtime_metadata.stage_waveform_origin_time_s must be finite, non-negative, and no later than stage_start_time_s".to_string());
        }
    }
    if let Some(stage_id) = active_stage_id {
        if stage_id.trim().is_empty()
            || enabled_stage_ids
                .as_ref()
                .is_some_and(|ids| !ids.contains(stage_id))
        {
            errors.push(format!(
                "runtime_metadata.active_stage_id '{stage_id}' does not identify an enabled study pipeline stage"
            ));
        }
    }
    let mut ids = BTreeSet::new();
    let mut names = BTreeSet::new();

    for (index, drive) in problem.field_drives.iter().enumerate() {
        if drive.id.trim().is_empty() || !ids.insert(drive.id.as_str()) {
            errors.push(format!(
                "field_drives[{index}] id must be non-empty and unique"
            ));
        }
        if drive.name.trim().is_empty() || !names.insert(drive.name.as_str()) {
            errors.push(format!(
                "field_drives[{index}] name must be non-empty and unique"
            ));
        }
        if !drive.amplitude_b_t.is_finite() || drive.amplitude_b_t < 0.0 {
            errors.push(format!(
                "field_drives[{index}] amplitude_B_T must be finite and >= 0"
            ));
        }
        if !vector3_is_finite(&drive.direction) || vector3_norm_sq(&drive.direction) <= 1e-30 {
            errors.push(format!(
                "field_drives[{index}] direction must be finite and non-zero"
            ));
        } else if (vector3_norm_sq(&drive.direction).sqrt() - 1.0).abs() > 1e-12 {
            errors.push(format!(
                "field_drives[{index}] direction must be normalized"
            ));
        }
        match &drive.target {
            FieldTargetIR::Global {} => {}
            FieldTargetIR::Object { object_id } => {
                if !magnet_names.contains(object_id.as_str()) {
                    errors.push(format!(
                        "field_drives[{index}] target object '{object_id}' does not exist"
                    ));
                }
            }
            FieldTargetIR::Region {
                object_id,
                region_id,
            } => {
                if !region_ids.contains(&(object_id.as_str(), region_id.as_str())) {
                    errors.push(format!("field_drives[{index}] target region '{object_id}/{region_id}' does not exist"));
                }
            }
        }
        validate_field_spatial_profile(index, &drive.spatial_profile, &geometry_names, errors);
        validate_time_dependence(
            format!("field_drives[{index}] waveform").as_str(),
            &drive.waveform,
            errors,
        );
        let active_in_current_stage = drive
            .activation
            .is_active_for(problem.study.kind(), active_stage_id);
        if active_in_current_stage
            && matches!(problem.study, StudyIR::Relaxation { .. })
            && !matches!(drive.waveform, TimeDependenceIR::Constant)
        {
            errors.push(format!(
                "field_drives[{index}] dynamic waveform is invalid in a minimizer/relaxation stage"
            ));
        }
        validate_drive_activation(
            &format!("field_drives[{index}]"),
            &drive.activation,
            declared_stage_ids.as_ref(),
            errors,
        );
        if drive
            .migration
            .as_ref()
            .is_some_and(|migration| migration.migrated_from != "prescribed_zeeman_mask")
        {
            errors.push(format!(
                "field_drives[{index}] migration.migrated_from is unsupported"
            ));
        }
    }

    let legacy_names: BTreeSet<&str> = problem
        .current_modules
        .iter()
        .filter_map(|module| match module {
            CurrentModuleIR::AntennaFieldSource {
                name,
                model: AntennaFieldSourceModelIR::PrescribedZeemanMask,
                ..
            } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    for name in ids.intersection(&legacy_names) {
        errors.push(format!(
            "field drive '{name}' collides with legacy prescribed_zeeman_mask"
        ));
    }
}

#[cfg(test)]
#[test]
fn finite_k_request_rejects_invalid_count_types_and_ranges() {
    let mut problem = ProblemIR::bootstrap_example();
    for count in [
        serde_json::json!(true), serde_json::json!("128"),
        serde_json::json!(4.5), serde_json::json!(-1),
        serde_json::json!(3), serde_json::json!(2049),
    ] {
        problem.problem_meta.runtime_metadata.insert("spin_wave_response".into(), serde_json::json!({
            "schema_version": "spin_wave_response.request.v1", "analysis": "finite_k", "probe_count": count,
        }));
        let mut errors = Vec::new();
        validate_spin_wave_response_request(&problem, &mut errors);
        assert!(errors.iter().any(|error| error.contains("probe_count")), "{errors:?}");
    }
    for count in [4, 15, 16, 2048] {
        problem.problem_meta.runtime_metadata.insert("spin_wave_response".into(), serde_json::json!({
            "schema_version": "spin_wave_response.request.v1", "analysis": "finite_k", "probe_count": count,
        }));
        let mut errors = Vec::new();
        validate_spin_wave_response_request(&problem, &mut errors);
        assert!(!errors.iter().any(|error| error.contains("probe_count")), "{errors:?}");
    }
}

#[cfg(test)]
#[test]
fn finite_k_request_rejects_ignored_gamma_options_and_nonstring_components() {
    let mut problem = ProblemIR::bootstrap_example();
    for key in ["detrend", "window", "weighting", "susceptibility_floor_fraction"] {
        let mut request = serde_json::json!({ "schema_version": "spin_wave_response.request.v1", "analysis": "finite_k" });
        request[key] = serde_json::Value::Null;
        problem.problem_meta.runtime_metadata.insert("spin_wave_response".into(), request);
        let mut errors = Vec::new();
        validate_spin_wave_response_request(&problem, &mut errors);
        assert!(errors.iter().any(|error| error.contains(&format!("Gamma option '{key}'"))), "{errors:?}");
    }
    for component in [serde_json::json!(["mx"]), serde_json::json!({"value": "mx"}), serde_json::json!(true), serde_json::Value::Null] {
        problem.problem_meta.runtime_metadata.insert("spin_wave_response".into(), serde_json::json!({
            "schema_version": "spin_wave_response.request.v1", "analysis": "finite_k", "response_component": component,
        }));
        let mut errors = Vec::new();
        validate_spin_wave_response_request(&problem, &mut errors);
        assert!(errors.iter().any(|error| error.contains("response_component must be a string")), "{errors:?}");
    }
}

pub(crate) fn validate_spin_wave_response_request(problem: &ProblemIR, errors: &mut Vec<String>) {
    let Some(request) = problem
        .problem_meta
        .runtime_metadata
        .get("spin_wave_response")
    else {
        return;
    };
    let Some(request) = request.as_object() else {
        errors.push("runtime_metadata.spin_wave_response must be an object".into());
        return;
    };
    if request
        .get("schema_version")
        .and_then(|value| value.as_str())
        != Some("spin_wave_response.request.v1")
    {
        errors.push("runtime_metadata.spin_wave_response.schema_version must be 'spin_wave_response.request.v1'".into());
    }
    let analysis = request.get("analysis").and_then(|value| value.as_str());
    let thermal_sampling = request.contains_key("thermal_sample_period_s");
    if thermal_sampling || request.contains_key("thermal_warmup_s") {
        if analysis != Some("finite_k")
            || request.get("thermal_sample_period_s").and_then(|value| value.as_f64())
                .is_none_or(|period| !period.is_finite() || period <= 0.0)
            || request.get("thermal_warmup_s").is_some_and(|value| {
                value.as_f64().is_none_or(|warmup| !warmup.is_finite() || warmup < 0.0)
            })
        {
            errors.push("thermal finite-k requires a positive thermal_sample_period_s and a nonnegative thermal_warmup_s in seconds".into());
        }
        if !matches!(problem.study, StudyIR::TimeEvolution { .. }) {
            errors.push("thermal finite-k requires a time-evolution stage".into());
        }
        if !problem.temperature.is_some_and(|t| t.is_finite() && t > 0.0)
            && !problem.energy_terms.iter().any(|term| matches!(
                term, crate::EnergyTermIR::ThermalNoise { temperature, .. }
                    if temperature.is_finite() && *temperature > 0.0
            ))
        {
            errors.push("thermal finite-k requires a positive Brown temperature".into());
        }
    }
    if !matches!(analysis, Some("gamma" | "finite_k")) {
        errors.push(
            "runtime_metadata.spin_wave_response.analysis must be 'gamma' or 'finite_k'".into(),
        );
    }
    let response_component = request
        .get("response_component")
        .and_then(|value| value.as_str())
        .unwrap_or("my");
    if request.get("response_component").is_some_and(|value| !value.is_string()) {
        errors.push("runtime_metadata.spin_wave_response.response_component must be a string".into());
    }
    if analysis == Some("gamma") && !matches!(response_component, "my" | "mz") {
        errors.push("runtime_metadata.spin_wave_response.response_component must be my or mz for transverse S_Gamma".into());
    } else if analysis == Some("finite_k") && !matches!(response_component, "mx" | "my" | "mz") {
        errors.push(
            "runtime_metadata.spin_wave_response.response_component must be mx, my, or mz".into(),
        );
    }
    if !matches!(
        request
            .get("detrend")
            .and_then(|value| value.as_str())
            .unwrap_or("none"),
        "none" | "mean" | "linear"
    ) {
        errors.push(
            "runtime_metadata.spin_wave_response.detrend must be none, mean, or linear".into(),
        );
    }
    if request
        .get("susceptibility_floor_fraction")
        .and_then(|value| value.as_f64())
        .is_some_and(|value| !value.is_finite() || !(0.0..1.0).contains(&value))
    {
        errors.push("runtime_metadata.spin_wave_response.susceptibility_floor_fraction must be finite in [0,1)".into());
    }
    if analysis == Some("gamma")
        && !problem.field_drives.iter().any(|drive| {
            drive.enabled
                && matches!(drive.target, FieldTargetIR::Global {})
                && matches!(drive.spatial_profile, FieldSpatialProfileIR::Uniform {})
        })
    {
        errors
            .push("gamma spin-wave analysis requires an enabled global uniform field drive".into());
    }
    if analysis == Some("finite_k") {
        for key in ["detrend", "window", "weighting", "susceptibility_floor_fraction"] {
            if request.contains_key(key) {
                errors.push(format!("finite_k does not support Gamma option '{key}'; preprocessing is fixed to first-snapshot subtraction and Hann windows"));
            }
        }
        if request.get("probe_count").is_some_and(|value| {
            value.as_u64().is_none_or(|count| !(4..=2048).contains(&count))
        }) {
            errors.push("finite_k spin-wave analysis probe_count must be in 4..=2048".into());
        }
        for key in ["analysis_x_min_m", "analysis_x_max_m"] {
            if request.get(key).is_some_and(|value| {
                value.as_f64().is_none_or(|bound| !bound.is_finite())
            }) {
                errors.push(format!("finite_k {key} must be a finite number in metres"));
            }
        }
        if let (Some(lower), Some(upper)) = (
            request.get("analysis_x_min_m").and_then(|value| value.as_f64()),
            request.get("analysis_x_max_m").and_then(|value| value.as_f64()),
        ) {
            if upper <= lower {
                errors.push("finite_k analysis_x_max_m must exceed analysis_x_min_m".into());
            }
        }
        if !thermal_sampling && !problem.field_drives.iter().any(|drive| {
            drive.enabled
                && (!matches!(drive.target, FieldTargetIR::Global {})
                    || matches!(
                        drive.spatial_profile,
                        FieldSpatialProfileIR::GeometryMask { .. }
                    ))
        }) && !problem.solved_antenna_drives.iter().any(|drive| {
            drive.peak_current_a.is_finite() && drive.peak_current_a != 0.0
        }) {
            errors.push("finite_k spin-wave analysis requires a localized field drive or a nonzero solved antenna drive".into());
        }
    }
}

fn validate_time_envelope(label: &str, value: &crate::TimeEnvelopeIR, errors: &mut Vec<String>) {
    match value {
        crate::TimeEnvelopeIR::Constant { value } => {
            if !value.is_finite() {
                errors.push(format!("{label} value must be finite"));
            }
        }
        crate::TimeEnvelopeIR::Sinusoidal {
            amplitude,
            frequency_hz,
            phase_rad,
            offset,
        } => {
            if !amplitude.is_finite() || !phase_rad.is_finite() || !offset.is_finite() {
                errors.push(format!(
                    "{label} amplitude, phase_rad, and offset must be finite"
                ));
            }
            if !frequency_hz.is_finite() || *frequency_hz < 0.0 {
                errors.push(format!("{label} frequency_hz must be finite and >= 0"));
            }
        }
        crate::TimeEnvelopeIR::Pulse {
            amplitude,
            t_on_s,
            t_off_s,
        } => {
            if !amplitude.is_finite() {
                errors.push(format!("{label} amplitude must be finite"));
            }
            if !t_on_s.is_finite() || !t_off_s.is_finite() || t_off_s <= t_on_s {
                errors.push(format!(
                    "{label} requires finite t_on_s and t_off_s with t_off_s > t_on_s"
                ));
            }
        }
        crate::TimeEnvelopeIR::PiecewiseLinear { points } => {
            for point in points {
                if !point.time_s.is_finite() || !point.value.is_finite() {
                    errors.push(format!(
                        "{label} piecewise_linear time_s and value must be finite"
                    ));
                }
            }
            for window in points.windows(2) {
                if window[1].time_s <= window[0].time_s {
                    errors.push(format!(
                        "{label} piecewise_linear time_s values must be strictly increasing"
                    ));
                }
            }
        }
        crate::TimeEnvelopeIR::Sinc {
            amplitude,
            center_s,
            bandwidth_hz,
            offset,
        } => {
            if !amplitude.is_finite() || !center_s.is_finite() || !offset.is_finite() {
                errors.push(format!(
                    "{label} amplitude, center_s, and offset must be finite"
                ));
            }
            if !bandwidth_hz.is_finite() || *bandwidth_hz <= 0.0 {
                errors.push(format!("{label} bandwidth_hz must be finite and > 0"));
            }
        }
        crate::TimeEnvelopeIR::Tabulated {
            artifact_ref,
            bandwidth_hz,
            ..
        } => {
            if artifact_ref.trim().is_empty() {
                errors.push(format!("{label} artifact_ref must not be empty"));
            }
            if bandwidth_hz.is_some_and(|value| !value.is_finite() || value <= 0.0) {
                errors.push(format!(
                    "{label} bandwidth_hz must be finite and > 0 when provided"
                ));
            }
        }
    }
}

fn validate_antenna_spatial_profile(
    index: usize,
    profile: &AntennaSpatialProfileIR,
    errors: &mut Vec<String>,
) {
    match profile {
        AntennaSpatialProfileIR::Uniform => {}
        AntennaSpatialProfileIR::Sinc {
            axis,
            period_m,
            width_m,
            center_m,
            ..
        } => {
            if !vector3_is_finite(axis) || vector3_norm_sq(axis) <= 1e-30 {
                errors.push(format!(
                    "current_modules[{index}] antenna_field_source sinc spatial_profile axis must be finite and non-zero"
                ));
            }
            if *period_m <= 0.0 {
                errors.push(format!(
                    "current_modules[{index}] antenna_field_source sinc spatial_profile period_m must be > 0"
                ));
            }
            if let Some(width_m) = width_m {
                if *width_m <= 0.0 {
                    errors.push(format!(
                        "current_modules[{index}] antenna_field_source sinc spatial_profile width_m must be > 0"
                    ));
                }
            }
            if center_m.is_some_and(|value| !value.is_finite()) {
                errors.push(format!(
                    "current_modules[{index}] antenna_field_source sinc spatial_profile center_m must be finite"
                ));
            }
        }
    }
}

pub(crate) fn current_module_name(module: &CurrentModuleIR) -> &str {
    match module {
        CurrentModuleIR::AntennaFieldSource { name, .. }
        | CurrentModuleIR::CurrentTransport { name, .. } => name.as_str(),
    }
}

pub(crate) fn current_transport_exists(problem: &ProblemIR, name: &str) -> bool {
    problem.current_modules.iter().any(|module| {
        matches!(
            module,
            CurrentModuleIR::CurrentTransport { name: module_name, .. } if module_name == name
        )
    })
}

pub(crate) fn validate_oersted_energy_terms(problem: &ProblemIR, errors: &mut Vec<String>) {
    let mut oersted_term_count = 0usize;

    for (index, term) in problem.energy_terms.iter().enumerate() {
        match term {
            EnergyTermIR::OerstedCylinder {
                id,
                current,
                radius,
                center,
                axis,
                ..
            } => {
                oersted_term_count += 1;
                if id.as_ref().is_some_and(|value| value.trim().is_empty()) {
                    errors.push(format!(
                        "energy_terms[{index}] oersted_cylinder id must not be empty when present"
                    ));
                }
                if !current.is_finite() {
                    errors.push(format!(
                        "energy_terms[{index}] oersted_cylinder current must be finite"
                    ));
                }
                if *radius <= 0.0 {
                    errors.push(format!(
                        "energy_terms[{index}] oersted_cylinder radius must be > 0"
                    ));
                }
                if !vector3_is_finite(center) {
                    errors.push(format!(
                        "energy_terms[{index}] oersted_cylinder center must contain finite values"
                    ));
                }
                if !vector3_is_finite(axis) {
                    errors.push(format!(
                        "energy_terms[{index}] oersted_cylinder axis must contain finite values"
                    ));
                } else {
                    let norm_sq = axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2];
                    if norm_sq <= 1e-30 {
                        errors.push(format!(
                            "energy_terms[{index}] oersted_cylinder axis must be non-zero"
                        ));
                    }
                }
            }
            EnergyTermIR::OerstedField { id, source, .. } => {
                oersted_term_count += 1;
                if id.as_ref().is_some_and(|value| value.trim().is_empty()) {
                    errors.push(format!(
                        "energy_terms[{index}] oersted_field id must not be empty when present"
                    ));
                }
                if source.trim().is_empty() {
                    errors.push(format!(
                        "energy_terms[{index}] oersted_field source must not be empty"
                    ));
                } else if !current_transport_exists(problem, source) {
                    errors.push(format!(
                        "energy_terms[{index}] oersted_field source '{}' must reference a current_transport module",
                        source
                    ));
                }
            }
            _ => {}
        }
    }

    if oersted_term_count > 1 {
        errors.push(
            "at most one executable Oersted energy term is currently supported; use a single OerstedCylinder or OerstedField"
                .to_string(),
        );
    }
}

pub(crate) fn validate_dmi_energy_terms(problem: &ProblemIR, errors: &mut Vec<String>) {
    let mut rotated_interfacial_dmi_count = 0usize;
    let mut conventional_dmi_count = 0usize;
    for (index, term) in problem.energy_terms.iter().enumerate() {
        match term {
            EnergyTermIR::InterfacialDmi {
                d,
                interface_normal,
                interface_normal_field,
            } => {
                conventional_dmi_count += 1;
                if !d.is_finite() {
                    errors.push(format!(
                        "energy_terms[{index}] interfacial_dmi D must be finite"
                    ));
                }
                if interface_normal.is_some() && interface_normal_field.is_some() {
                    errors.push(format!(
                        "energy_terms[{index}] interfacial_dmi cannot specify both interface_normal and interface_normal_field"
                    ));
                }
                if let Some(normal) = interface_normal {
                    if !vector3_is_finite(normal) {
                        errors.push(format!(
                            "energy_terms[{index}] interfacial_dmi interface_normal must contain finite values"
                        ));
                    } else {
                        let norm_sq =
                            normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2];
                        if norm_sq <= 1e-30 {
                            errors.push(format!(
                                "energy_terms[{index}] interfacial_dmi interface_normal must be non-zero"
                            ));
                        }
                    }
                }
                if let Some(field) = interface_normal_field {
                    crate::validate_material_parameter_field(
                        &format!("energy_terms[{index}].interface_normal_field"),
                        crate::MaterialParameterNameIR::DmiInterfaceNormal,
                        field,
                        errors,
                    );
                }
            }
            EnergyTermIR::RotatedInterfacialDmi { d, object_ids } => {
                rotated_interfacial_dmi_count += 1;
                if let Some(ids) = object_ids {
                    if ids.is_empty() {
                        errors.push(format!("energy_terms[{index}] rotated_interfacial_dmi object_ids must not be empty"));
                    }
                    let mut seen = BTreeSet::new();
                    for id in ids {
                        if id.trim().is_empty() || !seen.insert(id) {
                            errors.push(format!("energy_terms[{index}] rotated_interfacial_dmi object_ids must be nonempty and unique"));
                        }
                        if !problem.magnets.iter().any(|magnet| magnet.object_id.as_deref().unwrap_or(magnet.name.as_str()) == id) {
                            errors.push(format!("energy_terms[{index}] rotated_interfacial_dmi references unknown magnet object_id '{id}'"));
                        }
                    }
                }

                if !d.is_finite() {
                    errors.push(format!(
                        "energy_terms[{index}] rotated_interfacial_dmi D must be finite"
                    ));
                }
            }
            EnergyTermIR::BulkDmi { d } => {
                conventional_dmi_count += 1;
                if !d.is_finite() {
                    errors.push(format!("energy_terms[{index}] bulk_dmi D must be finite"));
                }
            }
            _ => {}
        }
    }
    // Material-derived DMI is part of the same executable Hamiltonian as
    // explicit energy terms. Count only materials referenced by a magnet:
    // dormant material records must not change the semantics of the active
    // Hamiltonian or make an otherwise valid rotated-DMI plan fail closed.
    let referenced_materials = problem
        .magnets
        .iter()
        .map(|magnet| magnet.material.as_str())
        .collect::<BTreeSet<_>>();
    for material in &problem.materials {
        if !referenced_materials.contains(material.name.as_str()) {
            continue;
        }
        if material.interfacial_dmi.is_some()
            || material.bulk_dmi.is_some()
            || material
                .dind_field
                .as_ref()
                .is_some_and(|values| !values.is_empty())
            || material
                .dbulk_field
                .as_ref()
                .is_some_and(|values| !values.is_empty())
        {
            conventional_dmi_count += 1;
        }
    }
    if rotated_interfacial_dmi_count > 1 {
        errors.push("at most one rotated_interfacial_dmi energy term is supported".to_string());
    }
    if rotated_interfacial_dmi_count > 0 && conventional_dmi_count > 0 {
        errors.push(
            "rotated_interfacial_dmi cannot be combined with interfacial_dmi or bulk_dmi until independent field and energy observables are materialized"
                .to_string(),
        );
    }
}

pub(crate) fn validate_static_field_map_energy_terms(
    problem: &ProblemIR,
    errors: &mut Vec<String>,
) {
    let mut map_count = 0usize;
    for (index, term) in problem.energy_terms.iter().enumerate() {
        let EnergyTermIR::StaticFieldMap { id, field_b_t } = term else {
            continue;
        };
        map_count += 1;
        if id.trim().is_empty() {
            errors.push(format!(
                "energy_terms[{index}] static_field_map id must not be empty"
            ));
        }
        if field_b_t.is_empty() {
            errors.push(format!(
                "energy_terms[{index}] static_field_map field_B_T must not be empty"
            ));
        }
        if field_b_t.iter().any(|value| !vector3_is_finite(value)) {
            errors.push(format!(
                "energy_terms[{index}] static_field_map field_B_T must contain only finite values"
            ));
        }
    }
    if map_count > 1 {
        errors.push(
            "at most one executable static_field_map energy term is currently supported"
                .to_string(),
        );
    }
}

pub(crate) fn validate_dipolar_tip_field_energy_terms(
    problem: &ProblemIR,
    errors: &mut Vec<String>,
) {
    for (index, term) in problem.energy_terms.iter().enumerate() {
        let EnergyTermIR::DipolarTipField {
            id,
            position_m,
            moment_am2,
            monopole_am,
        } = term
        else {
            continue;
        };
        if let Some(id) = id {
            if id.trim().is_empty() {
                errors.push(format!(
                    "energy_terms[{index}] dipolar_tip_field id must not be empty when provided"
                ));
            }
        }
        if !vector3_is_finite(position_m) {
            errors.push(format!(
                "energy_terms[{index}] dipolar_tip_field position_m must contain finite values"
            ));
        }
        if !vector3_is_finite(moment_am2) {
            errors.push(format!(
                "energy_terms[{index}] dipolar_tip_field moment_Am2 must contain finite values"
            ));
        }
        if !monopole_am.is_finite() {
            errors.push(format!(
                "energy_terms[{index}] dipolar_tip_field monopole_Am must be finite"
            ));
        }
    }
}

pub(crate) fn validate_thermodynamics(problem: &ProblemIR, errors: &mut Vec<String>) {
    let Some(thermo) = problem.thermodynamics.as_ref() else {
        return;
    };
    if let Some(scaling) = thermo.scaling.as_ref() {
        if !scaling.tc0_k.is_finite() || scaling.tc0_k <= 0.0 {
            errors.push("thermodynamics.scaling.tc0_k must be finite and > 0 K".to_string());
        }
        if !scaling.nu_a.is_finite() || scaling.nu_a <= 1.0 {
            errors.push("thermodynamics.scaling.nu_a must be finite and > 1".to_string());
        }
        if !scaling.nu_k.is_finite() || scaling.nu_k <= 1.0 {
            errors.push("thermodynamics.scaling.nu_k must be finite and > 1".to_string());
        }
        if !scaling.nu_d.is_finite() || scaling.nu_d <= 1.0 {
            errors.push("thermodynamics.scaling.nu_d must be finite and > 1".to_string());
        }
        if !scaling.kuzmin_s.is_finite() || scaling.kuzmin_s <= 0.0 {
            errors.push("thermodynamics.scaling.kuzmin_s must be finite and > 0".to_string());
        }
        if !scaling.kuzmin_beta.is_finite() || scaling.kuzmin_beta <= 0.0 {
            errors.push("thermodynamics.scaling.kuzmin_beta must be finite and > 0".to_string());
        }
        if let Some(temp) = scaling.temperature_k {
            if !temp.is_finite() || temp < 0.0 {
                errors.push(
                    "thermodynamics.scaling.temperature_k must be finite and >= 0 K".to_string(),
                );
            }
        }
        if !scaling.chi_pm_curie_constant_k.is_finite() || scaling.chi_pm_curie_constant_k < 0.0 {
            errors.push(
                "thermodynamics.scaling.chi_pm_curie_constant_k must be finite and >= 0"
                    .to_string(),
            );
        }
    }
}

pub(crate) fn validate_material_dmi_values(problem: &ProblemIR, errors: &mut Vec<String>) {
    for material in &problem.materials {
        if material
            .interfacial_dmi
            .is_some_and(|value| !value.is_finite())
        {
            errors.push(format!(
                "material '{}' interfacial_dmi must be finite",
                material.name
            ));
        }
        if material.bulk_dmi.is_some_and(|value| !value.is_finite()) {
            errors.push(format!(
                "material '{}' bulk_dmi must be finite",
                material.name
            ));
        }
        if material
            .dind_field
            .as_ref()
            .is_some_and(|values| values.iter().any(|value| !value.is_finite()))
        {
            errors.push(format!(
                "material '{}' dind_field must contain finite values",
                material.name
            ));
        }
        if material
            .dbulk_field
            .as_ref()
            .is_some_and(|values| values.iter().any(|value| !value.is_finite()))
        {
            errors.push(format!(
                "material '{}' dbulk_field must contain finite values",
                material.name
            ));
        }
    }
}

pub(crate) fn validate_current_modules(problem: &ProblemIR, errors: &mut Vec<String>) {
    for (index, module) in problem.current_modules.iter().enumerate() {
        match module {
            CurrentModuleIR::AntennaFieldSource {
                model,
                solver,
                antenna,
                drive,
                air_box_factor,
                object,
                field,
                spatial_profile,
                waveform,
                ..
            } => match model {
                AntennaFieldSourceModelIR::Mqs2p5dAz => {
                    if solver.as_ref().is_some_and(|value| value.trim().is_empty()) {
                        errors.push(format!(
                            "current_modules[{index}] antenna_field_source solver must not be empty"
                        ));
                    }
                    if antenna.is_none() {
                        errors.push(format!(
                            "current_modules[{index}] antenna_field_source mqs_2p5d_az requires antenna"
                        ));
                    }
                    if drive.is_none() {
                        errors.push(format!(
                            "current_modules[{index}] antenna_field_source mqs_2p5d_az requires drive"
                        ));
                    }
                    if let Some(air_box_factor) = air_box_factor {
                        if *air_box_factor <= 0.0 {
                            errors.push(format!(
                                "current_modules[{index}] antenna_field_source air_box_factor must be > 0"
                            ));
                        }
                    }
                }
                AntennaFieldSourceModelIR::PrescribedZeemanMask => {
                    if object
                        .as_ref()
                        .map_or(true, |value| value.trim().is_empty())
                    {
                        errors.push(format!(
                            "current_modules[{index}] antenna_field_source prescribed_zeeman_mask requires object"
                        ));
                    }
                    match field {
                        Some(field) => {
                            if !field.amplitude_b_t.is_finite() {
                                errors.push(format!(
                                    "current_modules[{index}] antenna_field_source prescribed_zeeman_mask amplitude_B_T must be finite"
                                ));
                            }
                            if !vector3_is_finite(&field.direction) {
                                errors.push(format!(
                                    "current_modules[{index}] antenna_field_source prescribed_zeeman_mask direction must contain finite values"
                                ));
                            } else if vector3_norm_sq(&field.direction) <= 1e-30 {
                                errors.push(format!(
                                    "current_modules[{index}] antenna_field_source prescribed_zeeman_mask direction must be non-zero"
                                ));
                            }
                        }
                        None => errors.push(format!(
                            "current_modules[{index}] antenna_field_source prescribed_zeeman_mask requires field"
                        )),
                    }
                    if antenna.is_some()
                        || drive.is_some()
                        || solver.is_some()
                        || air_box_factor.is_some()
                    {
                        errors.push(format!(
                            "current_modules[{index}] antenna_field_source prescribed_zeeman_mask must not define solver, antenna, drive, or air_box_factor"
                        ));
                    }
                    if let Some(profile) = spatial_profile {
                        validate_antenna_spatial_profile(index, profile, errors);
                    }
                    if let Some(waveform) = waveform {
                        validate_time_dependence(
                            format!(
                                "current_modules[{index}] antenna_field_source prescribed_zeeman_mask waveform"
                            )
                            .as_str(),
                            waveform,
                            errors,
                        );
                    }
                }
            },
            CurrentModuleIR::CurrentTransport {
                model,
                current_density,
                solve_region,
                conductivity_s_per_m,
                time_envelope,
                definition,
                coupling,
                ..
            } => {
                if definition
                    .as_ref()
                    .is_some_and(|definition| definition.conservative_current_source.is_some() || matches!(&definition.structured_current_closure, Some(crate::StructuredCurrentClosureIR::ClosedGeometry {schema_version,..}) if schema_version=="structured_current_closure.v2"))
                    && (*model != CurrentTransportModelIR::OhmicPoisson
                        || *coupling != crate::TransportCouplingIR::OneWay
                        || time_envelope.is_some())
                {
                    errors.push(format!("current_modules[{index}].conservative_current_source requires static one-way ohmic_poisson transport"));
                }
                if definition.as_ref().is_some_and(|definition| definition.external_lead_preparation.is_some())
                    && (*model != CurrentTransportModelIR::OhmicPoisson
                        || *coupling != crate::TransportCouplingIR::OneWay
                        || time_envelope.is_some())
                {
                    errors.push(format!("current_modules[{index}].external_lead_preparation requires static one-way ohmic_poisson transport"));
                }
                if let Some(envelope) = time_envelope {
                    validate_time_envelope(
                        format!("current_modules[{index}] current_transport time_envelope")
                            .as_str(),
                        envelope,
                        errors,
                    );
                }
                if let Some(region) = solve_region {
                    if region.trim().is_empty() {
                        errors.push(format!(
                            "current_modules[{index}] current_transport solve_region must not be empty"
                        ));
                    }
                }
                if let Some(conductivity) = conductivity_s_per_m {
                    if *conductivity <= 0.0 {
                        errors.push(format!(
                            "current_modules[{index}] current_transport conductivity_s_per_m must be > 0"
                        ));
                    }
                }
                match model {
                    CurrentTransportModelIR::PrescribedDensity => {
                        if definition.is_some() {
                            errors.push(format!(
                                "current_modules[{index}] current_transport prescribed_density must not define an ohmic charge solve"
                            ));
                        }
                        match current_density {
                        Some(current_density) => {
                            if !vector3_is_finite(current_density) {
                                errors.push(format!(
                                    "current_modules[{index}] current_transport current_density must contain finite values"
                                ));
                            }
                        }
                        None => errors.push(format!(
                            "current_modules[{index}] current_transport prescribed_density requires current_density"
                        )),
                        }
                    }
                    CurrentTransportModelIR::OhmicPoisson
                    | CurrentTransportModelIR::MagnetoresistivePoisson => {
                        if current_density.is_some() {
                            errors.push(format!(
                                "current_modules[{index}] current_transport ohmic_poisson must not define current_density"
                            ));
                        }
                        if solve_region.is_some() || conductivity_s_per_m.is_some() {
                            errors.push(format!(
                                "current_modules[{index}] legacy ohmic_poisson solve_region/conductivity_s_per_m is ambiguous; author the complete charge contract"
                            ));
                        }
                        match definition {
                            Some(definition) => validate_charge_transport_definition(
                                index,
                                definition,
                                matches!(model, CurrentTransportModelIR::MagnetoresistivePoisson),
                                problem.backend_policy.requested_backend,
                                errors,
                            ),
                            None => errors.push(format!(
                                "current_modules[{index}] current_transport ohmic_poisson requires a complete charge contract"
                            )),
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[test]
fn current_source_definition_keeps_source_specific_boundary_and_gauge_contract() {
    let mut definition:crate::ChargeTransportDefinitionIR=serde_json::from_value(serde_json::json!({
        "domain":[{"object_id":"body"}],"materials":[{"region":{"object_id":"body"},"material":{"sigma_Spm":4.}}],
        "boundaries":[],"gauge":"terminal_reference","solver":{"engine":"cg","linear":{"relative_tolerance":1e-10,"absolute_tolerance":0.,"max_iterations":100},"operator_version":"fem_charge_conforming_h1_p1.transparent.v1","physical_residual_version":"charge_balance_integrated_l2.v1"},
        "conservative_current_source":crate::spin_transport::current_source_tests::fixture()
    })).unwrap();
    let mut errors = Vec::new();
    validate_charge_transport_definition(
        0,
        &definition,
        false,
        crate::BackendTarget::Fem,
        &mut errors,
    );
    assert!(errors.is_empty(), "{errors:?}");
    definition.gauge = crate::ChargePotentialGaugeIR::ZeroMean;
    validate_charge_transport_definition(
        0,
        &definition,
        false,
        crate::BackendTarget::Fem,
        &mut errors,
    );
    assert!(errors
        .iter()
        .any(|error| error.contains("terminal_reference")));
    definition.gauge = crate::ChargePotentialGaugeIR::TerminalReference;
    definition
        .boundaries
        .push(crate::ChargeBoundaryIR::Insulating {
            id: "legacy".into(),
            surfaces: vec![],
        });
    errors.clear();
    validate_charge_transport_definition(
        0,
        &definition,
        false,
        crate::BackendTarget::Fem,
        &mut errors,
    );
    assert!(errors
        .iter()
        .any(|error| error.contains("empty boundaries")));
    definition.boundaries.clear();
    errors.clear();
    validate_charge_transport_definition(
        0,
        &definition,
        true,
        crate::BackendTarget::Fem,
        &mut errors,
    );
    assert!(errors.iter().any(|error| error.contains("one-way")));
    errors.clear();
    validate_charge_transport_definition(
        0,
        &definition,
        false,
        crate::BackendTarget::Fdm,
        &mut errors,
    );
    assert!(errors.iter().any(|error| error.contains("FEM H1")));
}

#[test]
fn lead_preparation_definition_retains_authored_intent_without_legacy_boundary_fallback() {
    let mut definition: crate::ChargeTransportDefinitionIR = serde_json::from_value(serde_json::json!({
        "domain":[{"object_id":"device"}],"materials":[{"region":{"object_id":"device"},"material":{"sigma_Spm":4e7}}],
        "boundaries":[],"gauge":"terminal_reference","solver":{"engine":"cg","linear":{"relative_tolerance":1e-10,"absolute_tolerance":0.,"max_iterations":100},"operator_version":"fem_charge_conforming_h1_p1.transparent.v1","physical_residual_version":"charge_balance_integrated_l2.v1"},
        "external_lead_preparation":crate::antenna_lead_preparation::tests::fixture()
    })).unwrap();
    let mut errors = Vec::new();
    validate_charge_transport_definition(0, &definition, false, crate::BackendTarget::Fem, &mut errors);
    assert!(errors.is_empty(), "{errors:?}");
    assert!(definition.conservative_current_source.is_none());
    definition.external_lead_preparation.as_mut().unwrap().extensions[0].object_id = "unknown".into();
    validate_charge_transport_definition(0, &definition, false, crate::BackendTarget::Fem, &mut errors);
    assert!(errors.iter().any(|error| error.contains("charge domain")));
    definition.external_lead_preparation.as_mut().unwrap().extensions[0].object_id = "device".into();
    errors.clear();
    definition.conservative_current_source = Some(crate::spin_transport::current_source_tests::fixture());
    validate_charge_transport_definition(0, &definition, false, crate::BackendTarget::Fem, &mut errors);
    assert!(errors.iter().any(|error| error.contains("no source/view/closure")));
    definition.conservative_current_source = None;
    errors.clear();
    validate_charge_transport_definition(0, &definition, false, crate::BackendTarget::Fdm, &mut errors);
    assert!(errors.iter().any(|error| error.contains("external_lead_preparation requires the FEM H1")));
}

fn validate_charge_transport_definition(
    index: usize,
    definition: &crate::ChargeTransportDefinitionIR,
    reciprocal: bool,
    requested_backend: crate::BackendTarget,
    errors: &mut Vec<String>,
) {
    let prefix = format!("current_modules[{index}] current_transport");
    let prepared_loop = matches!(&definition.conservative_current_source, Some(crate::ConservativeCurrentSourceIR::ClosedGeometryPotentialJump(_) | crate::ConservativeCurrentSourceIR::RetainedPreparationAsset(_)));
    let authored_loop = matches!(&definition.structured_current_closure, Some(crate::StructuredCurrentClosureIR::ClosedGeometry {schema_version, ..}) if schema_version=="structured_current_closure.v2");
    let closed_loop = prepared_loop || authored_loop;
    if closed_loop {
        let whole=definition.materials.len()==1 && definition.materials[0].region.region_id.is_none();
        let parts=matches!(definition.materials.len(), 4 | 5) && definition.materials.iter().all(|assignment|assignment.region.region_id.is_some())
            && definition.materials.iter().map(|assignment|assignment.region.region_id.as_ref()).collect::<BTreeSet<_>>().len()==definition.materials.len();
        if definition.domain.len()!=1 || definition.domain[0].region_id.is_some() || !(whole||parts)
            || definition.materials.iter().any(|assignment|assignment.region.object_id!=definition.domain[0].object_id) {
            errors.push(format!("{prefix} closed loop requires one complete owner and either one whole-object material or four microstrip/five GSG distinct parts"));
        }
    }
    if let Some(preparation) = &definition.external_lead_preparation {
        errors.extend(preparation.validation_errors(&format!("{prefix}.external_lead_preparation")));
        if reciprocal || !definition.boundaries.is_empty()
            || definition.gauge != crate::ChargePotentialGaugeIR::TerminalReference
            || definition.conservative_current_source.is_some()
            || definition.conservative_current_view.is_some()
            || definition.structured_current_closure.is_some()
        {
            errors.push(format!("{prefix}.external_lead_preparation requires one-way transport, empty boundaries, terminal_reference gauge and no source/view/closure"));
        }
        if !matches!(requested_backend, crate::BackendTarget::Fem | crate::BackendTarget::Auto)
            || definition.solver.operator_version != "fem_charge_conforming_h1_p1.transparent.v1"
            || definition.solver.engine != "cg"
        {
            errors.push(format!("{prefix}.external_lead_preparation requires the FEM H1 cg policy"));
        }
        for extension in &preparation.extensions {
            if !definition.domain.iter().any(|region| region.object_id == extension.object_id) {
                errors.push(format!("{prefix}.external_lead_preparation observation '{}' object_id must belong to the charge domain", extension.observation_id));
            }
        }
    }
    if let Some(source) = &definition.conservative_current_source {
        errors.extend(source.validation_errors(&format!("{prefix}.conservative_current_source")));
        if reciprocal
            || !definition.boundaries.is_empty()
            || definition.gauge != if prepared_loop { crate::ChargePotentialGaugeIR::ZeroMean } else { crate::ChargePotentialGaugeIR::TerminalReference }
            || definition.conservative_current_view.is_some()
            || definition.structured_current_closure.is_some()
            || definition.external_lead_preparation.is_some()
        {
            errors.push(format!("{prefix}.conservative_current_source requires one-way transport, empty boundaries, source-specific gauge (v1 terminal_reference; v2 zero_mean) and no other source/view"));
        }
        if !matches!(
            requested_backend,
            crate::BackendTarget::Fem | crate::BackendTarget::Auto
        ) || definition.solver.operator_version != "fem_charge_conforming_h1_p1.transparent.v1"
            || definition.solver.engine != "cg"
        {
            errors.push(format!(
                "{prefix}.conservative_current_source requires the FEM H1 cg policy"
            ));
        }
        for observation in source.terminal_observations() {
            if !definition
                .domain
                .iter()
                .any(|region| region.object_id == observation.object_id)
            {
                errors.push(format!("{prefix}.conservative_current_source observation '{}' object_id must belong to the charge domain", observation.id));
            }
        }
    }
    if definition.conservative_current_view.is_some()
        && definition.structured_current_closure.is_some()
    {
        errors.push(format!(
            "{prefix} conservative_current_view and structured_current_closure are mutually exclusive"
        ));
    }
    if let Some(closure) = &definition.structured_current_closure {
        errors.extend(closure.validation_errors(&prefix));
        if reciprocal {
            errors.push(format!(
                "{prefix}.structured_current_closure supports one-way ohmic transport only"
            ));
        }
        if !authored_loop && requested_backend == crate::BackendTarget::Fem {
            errors.push(format!(
                "{prefix}.structured_current_closure requires FDM discretization"
            ));
        }
        if authored_loop {
            if !matches!(requested_backend, crate::BackendTarget::Fem | crate::BackendTarget::Auto) || definition.gauge!=crate::ChargePotentialGaugeIR::ZeroMean || !definition.boundaries.is_empty()
                || definition.solver.engine!="cg" || definition.solver.operator_version!="fem_charge_conforming_h1_p1.transparent.v1" {
                errors.push(format!("{prefix}.structured closure v2 requires pending FEM H1 cg zero_mean with empty boundaries"));
            }
        } else if definition.solver.operator_version != "fv_charge_harmonic_source_cut_v1" {
            errors.push(format!(
                "{prefix}.structured_current_closure requires solver.operator_version='fv_charge_harmonic_source_cut_v1'"
            ));
        }
    } else if definition.solver.operator_version == "fv_charge_harmonic_source_cut_v1" {
        errors.push(format!(
            "{prefix}.solver.operator_version='fv_charge_harmonic_source_cut_v1' requires structured_current_closure"
        ));
    }
    if definition.domain.is_empty() || definition.materials.is_empty() {
        errors.push(format!(
            "{prefix} complete charge contract requires non-empty domain and materials"
        ));
    }
    for (material_index, assignment) in definition.materials.iter().enumerate() {
        if !assignment.material.sigma_spm.is_finite() || assignment.material.sigma_spm <= 0.0 {
            errors.push(format!(
                "{prefix}.materials[{material_index}].material.sigma_Spm must be finite and > 0"
            ));
        }
        let tensor = [
            assignment.material.sigma_parallel_spm,
            assignment.material.sigma_perpendicular_spm,
            assignment.material.sigma_ahe_spm,
        ];
        if reciprocal {
            match tensor {
                [Some(parallel), Some(perpendicular), Some(ahe)]
                    if parallel.is_finite()
                        && parallel > 0.0
                        && perpendicular.is_finite()
                        && perpendicular > 0.0
                        && ahe.is_finite() => {}
                _ => errors.push(format!(
                    "{prefix}.materials[{material_index}] magnetoresistive_poisson requires finite sigma_parallel_Spm > 0, sigma_perpendicular_Spm > 0, and sigma_AHE_Spm"
                )),
            }
        } else if tensor.iter().any(Option::is_some) {
            errors.push(format!(
                "{prefix}.materials[{material_index}] anisotropic conductivity is valid only for magnetoresistive_poisson"
            ));
        }
        if !definition.domain.contains(&assignment.region) && !(closed_loop && definition.domain.iter().any(|region| region.object_id==assignment.region.object_id && region.region_id.is_none())) {
            errors.push(format!(
                "{prefix}.materials[{material_index}].region must belong to the authored charge domain"
            ));
        }
    }
    for region in &definition.domain {
        let assignments = definition
            .materials
            .iter()
            .filter(|assignment| &assignment.region == region)
            .count();
        if assignments != 1 && !(closed_loop && region.region_id.is_none() && definition.materials.iter().all(|assignment| assignment.region.object_id==region.object_id && assignment.region.region_id.is_some())) {
            errors.push(format!(
                "{prefix} each charge domain region requires exactly one material assignment"
            ));
        }
    }

    let mut boundary_ids = BTreeSet::new();
    let mut assigned_surfaces = BTreeSet::new();
    let mut voltage_count = 0usize;
    let mut terminal_count = 0usize;
    let mut current_density_count = 0usize;
    for (boundary_index, boundary) in definition.boundaries.iter().enumerate() {
        if boundary.id().trim().is_empty() || !boundary_ids.insert(boundary.id()) {
            errors.push(format!(
                "{prefix}.boundaries[{boundary_index}].id must be non-empty and unique"
            ));
        }
        if boundary.surfaces().is_empty() {
            errors.push(format!(
                "{prefix}.boundaries[{boundary_index}].surfaces must not be empty"
            ));
        }
        for surface in boundary.surfaces() {
            if !vector3_is_finite(&surface.orientation)
                || surface
                    .orientation
                    .iter()
                    .map(|value| value * value)
                    .sum::<f64>()
                    <= 0.0
            {
                errors.push(format!(
                    "{prefix}.boundaries[{boundary_index}] surface orientation must be finite and nonzero"
                ));
            }
            if !assigned_surfaces.insert((surface.object_id.as_str(), surface.surface_id.as_str()))
            {
                errors.push(format!(
                    "{prefix} surface '{}:{}' has conflicting charge boundary assignments",
                    surface.object_id, surface.surface_id
                ));
            }
        }
        match boundary {
            crate::ChargeBoundaryIR::EquipotentialCurrentTerminal { .. } => {
                terminal_count += 1;
            }
            crate::ChargeBoundaryIR::VoltageElectrode { potential_v, .. } => {
                voltage_count += 1;
                if !potential_v.is_finite() {
                    errors.push(format!(
                        "{prefix}.boundaries[{boundary_index}].potential_V must be finite"
                    ));
                }
            }
            crate::ChargeBoundaryIR::NormalCurrentElectrode {
                outward_current_density_apm2,
                ..
            } => {
                current_density_count += 1;
                if !outward_current_density_apm2.is_finite() {
                    errors.push(format!(
                        "{prefix}.boundaries[{boundary_index}].outward_current_density_Apm2 must be finite"
                    ));
                }
            }
            _ => {}
        }
    }
    match definition.gauge {
        crate::ChargePotentialGaugeIR::DirichletReference if voltage_count == 0 => errors.push(
            format!("{prefix}.gauge=dirichlet_reference requires a voltage electrode"),
        ),
        crate::ChargePotentialGaugeIR::ZeroMean if voltage_count != 0 => errors.push(format!(
            "{prefix}.gauge=zero_mean conflicts with voltage electrodes"
        )),
        crate::ChargePotentialGaugeIR::TerminalReference
            if definition.conservative_current_source.is_none()
                && definition.external_lead_preparation.is_none()
                && (terminal_count == 0 || voltage_count != 0 || current_density_count != 0) =>
        {
            errors.push(format!(
                "{prefix}.gauge=terminal_reference requires current terminals and no voltage or current-density electrodes"
            ));
        }
        _ if terminal_count != 0
            && definition.gauge != crate::ChargePotentialGaugeIR::TerminalReference =>
        {
            errors.push(format!(
                "{prefix} equipotential current terminals require gauge=terminal_reference"
            ));
        }
        _ => {}
    }
    let solver = &definition.solver;
    let supported_solver = if reciprocal {
        let supported_operator = match requested_backend {
            crate::BackendTarget::Fem => matches!(
                solver.operator_version.as_str(),
                "fem_charge_spin_conforming_h1_p1.reciprocal_m2.v1"
                    | "fem_charge_spin_broken_h1_mortar.v1"
            ),
            crate::BackendTarget::Fdm => matches!(
                solver.operator_version.as_str(),
                "fdm_coupled_charge_spin_fv_block_gmres.v1"
                    | "fdm_charge_spin_multilayer_fv.v1"
            ),
            crate::BackendTarget::Auto => matches!(
                solver.operator_version.as_str(),
                "fdm_coupled_charge_spin_fv_block_gmres.v1"
                    | "fdm_charge_spin_multilayer_fv.v1"
                    | "fem_charge_spin_conforming_h1_p1.reciprocal_m2.v1"
                    | "fem_charge_spin_broken_h1_mortar.v1"
            ),
            _ => solver.operator_version == "fdm_coupled_charge_spin_fv_block_gmres.v1",
        };
        let supported_engine = if matches!(
            solver.operator_version.as_str(),
            "fem_charge_spin_broken_h1_mortar.v1" | "fdm_charge_spin_multilayer_fv.v1"
        ) {
            matches!(
                solver.engine.as_str(),
                "auto" | "sparse" | "cudss" | "block_gmres"
            )
        } else {
            solver.engine == "block_gmres"
        };
        supported_engine
            && supported_operator
            && solver.physical_residual_version == "transport_balance_integrated_l2.v1"
    } else {
        let supported_operator = match requested_backend {
            crate::BackendTarget::Fdm => matches!(
                solver.operator_version.as_str(),
                "fv_charge_harmonic_v1" | "fv_charge_harmonic_source_cut_v1"
            ),
            crate::BackendTarget::Fem => {
                solver.operator_version == "fem_charge_conforming_h1_p1.transparent.v1"
            }
            crate::BackendTarget::Auto => matches!(
                solver.operator_version.as_str(),
                "fv_charge_harmonic_v1"
                    | "fv_charge_harmonic_source_cut_v1"
                    | "fem_charge_conforming_h1_p1.transparent.v1"
            ),
            crate::BackendTarget::Hybrid => false,
        };
        matches!(solver.engine.as_str(), "auto" | "cg")
            && supported_operator
            && solver.physical_residual_version == "charge_balance_integrated_l2.v1"
    };
    if !supported_solver {
        errors.push(format!(
            "{prefix}.solver carries an unsupported charge engine/version for its transport model"
        ));
    }
    if !solver.linear.relative_tolerance.is_finite()
        || solver.linear.relative_tolerance <= 0.0
        || !solver.linear.absolute_tolerance.is_finite()
        || solver.linear.absolute_tolerance < 0.0
        || solver.linear.max_iterations == 0
    {
        errors.push(format!(
            "{prefix}.solver linear tolerances/iterations are invalid"
        ));
    }
}

pub(crate) fn validate_legacy_spin_torque_fields(problem: &ProblemIR, errors: &mut Vec<String>) {
    let has_legacy = problem.current_density.is_some()
        || problem.stt_degree.is_some()
        || problem.stt_beta.is_some()
        || problem.stt_spin_polarization.is_some()
        || problem.stt_lambda.is_some()
        || problem.stt_epsilon_prime.is_some();
    if !has_legacy {
        return;
    }

    if problem.current_density.is_none() {
        errors.push("legacy STT fields require current_density".to_string());
    }
    if let Some(current_density) = problem.current_density {
        if !vector3_is_finite(&current_density) {
            errors.push("legacy STT current_density must contain finite values".to_string());
        }
    }
    if let Some(degree) = problem.stt_degree {
        if !(0.0 < degree && degree <= 1.0) {
            errors.push("legacy STT stt_degree must be in (0, 1]".to_string());
        }
    }
    if let Some(beta) = problem.stt_beta {
        if beta < 0.0 {
            errors.push("legacy STT stt_beta must be >= 0".to_string());
        }
    }
    if let Some(spin_polarization) = problem.stt_spin_polarization {
        if !vector3_is_finite(&spin_polarization) {
            errors.push("legacy STT stt_spin_polarization must contain finite values".to_string());
        }
    }
    if let Some(lambda_asymmetry) = problem.stt_lambda {
        if lambda_asymmetry < 1.0 {
            errors.push("legacy STT stt_lambda must be >= 1".to_string());
        }
    }
    if problem.stt_thickness.is_some_and(|value| value <= 0.0) {
        errors.push("legacy STT stt_thickness must be > 0".to_string());
    }
    if let Some(position) = problem.stt_fixed_layer_position.as_deref() {
        if !matches!(position, "top" | "bottom") {
            errors
                .push("legacy STT stt_fixed_layer_position must be 'top' or 'bottom'".to_string());
        }
    }
    if problem.stt_spin_polarization.is_some()
        && (problem.stt_beta.is_some() || problem.stt_lambda.is_none())
    {
        errors.push(
            "legacy STT fields mix Zhang-Li and Slonczewski parameters; use spin_torque_modules for explicit families".to_string(),
        );
    }
}

pub(crate) fn validate_spin_torque_modules(problem: &ProblemIR, errors: &mut Vec<String>) {
    let axis_is_valid = |vector: &[f64; 3]| {
        vector3_is_finite(vector)
            && vector3_norm_sq(vector)
                > crate::PRESCRIBED_SOT_V1_EPSILON_AXIS * crate::PRESCRIBED_SOT_V1_EPSILON_AXIS
    };
    let validate_vector_binding = |index: usize,
                                   label: &str,
                                   current_density: &Option<[f64; 3]>,
                                   current_source: &Option<String>,
                                   errors: &mut Vec<String>| {
        match (current_density, current_source.as_deref()) {
                (Some(current_density), None) => {
                    if !vector3_is_finite(current_density) {
                        errors.push(format!(
                            "spin_torque_modules[{index}] {label} current_density must contain finite values"
                        ));
                    }
                }
                (None, Some(source)) => {
                    if source.trim().is_empty() {
                        errors.push(format!(
                            "spin_torque_modules[{index}] {label} current_source must not be empty"
                        ));
                    } else if !current_transport_exists(problem, source) {
                        errors.push(format!(
                            "spin_torque_modules[{index}] {label} current_source '{}' must reference a current_transport module",
                            source
                        ));
                    }
                }
                (Some(_), Some(_)) => errors.push(format!(
                    "spin_torque_modules[{index}] {label} must use either current_density or current_source, not both"
                )),
                (None, None) => errors.push(format!(
                    "spin_torque_modules[{index}] {label} requires one of current_density or current_source"
                )),
            }
    };

    let mut canonical_torque_ids = BTreeSet::new();
    for (index, module) in problem.spin_torque_modules.iter().enumerate() {
        let canonical_id = match module {
            SpinTorqueModuleIR::Slonczewski { id, .. } | SpinTorqueModuleIR::ZhangLi { id, .. } => {
                id.as_deref()
            }
            SpinTorqueModuleIR::DriftDiffusionSpinTorque { id, .. }
            | SpinTorqueModuleIR::PrescribedSot { id, .. } => Some(id.as_str()),
            _ => None,
        };
        if let Some(id) = canonical_id.filter(|id| !id.trim().is_empty()) {
            if !canonical_torque_ids.insert(id) {
                errors.push(format!(
                    "spin_torque_modules[{index}] canonical torque id '{id}' is a duplicate"
                ));
            }
        }
        match module {
            SpinTorqueModuleIR::Slonczewski {
                schema_version,
                id,
                target,
                formula_version,
                current_density,
                current_source,
                degree,
                spin_polarization,
                stack_normal,
                lambda_asymmetry,
                epsilon_prime,
                free_layer_thickness_m,
                fixed_layer_position,
                realization,
                time_expression,
                ..
            } => {
                validate_vector_binding(
                    index,
                    "slonczewski",
                    current_density,
                    current_source,
                    errors,
                );
                if let Some(expression) = time_expression {
                    if formula_version != "slonczewski.fullmag.v2" || current_density.is_none()
                        || !matches!(realization, Some(crate::SlonczewskiRealizationIR::ThinLayerHomogenized { .. }))
                    {
                        errors.push(format!("spin_torque_modules[{index}].time_expression requires canonical thin-layer prescribed current density"));
                    }
                    if let Err(error) = expression.compile() {
                        errors.push(format!("spin_torque_modules[{index}].time_expression: {error}"));
                    }
                }
                if !vector3_is_finite(spin_polarization) {
                    errors.push(format!(
                        "spin_torque_modules[{index}] slonczewski spin_polarization must contain finite values"
                    ));
                }
                if !degree.is_finite() || !(0.0 < *degree && *degree <= 1.0) {
                    errors.push(format!(
                        "spin_torque_modules[{index}] slonczewski degree must be in (0, 1]"
                    ));
                }
                if !lambda_asymmetry.is_finite() || *lambda_asymmetry < 1.0 {
                    errors.push(format!(
                        "spin_torque_modules[{index}] slonczewski lambda_asymmetry must be finite and >= 1"
                    ));
                }
                if !epsilon_prime.is_finite() {
                    errors.push(format!(
                        "spin_torque_modules[{index}] slonczewski epsilon_prime must be finite"
                    ));
                }
                if free_layer_thickness_m.is_some_and(|value| !value.is_finite() || value <= 0.0) {
                    errors.push(format!(
                        "spin_torque_modules[{index}] slonczewski free_layer_thickness_m must be > 0 and finite"
                    ));
                }
                if let Some(position) = fixed_layer_position.as_deref() {
                    if !matches!(position, "top" | "bottom") {
                        errors.push(format!(
                            "spin_torque_modules[{index}] slonczewski fixed_layer_position must be 'top' or 'bottom'"
                        ));
                    }
                }
                match formula_version.as_str() {
                    "slonczewski.fullmag.v2" => {
                        if schema_version.as_deref() != Some("slonczewski_torque.v1") {
                            errors.push(format!("spin_torque_modules[{index}] canonical slonczewski schema_version must be slonczewski_torque.v1"));
                        }
                        if id.as_deref().is_none_or(|value| value.trim().is_empty()) {
                            errors.push(format!("spin_torque_modules[{index}] canonical slonczewski id must not be empty"));
                        }
                        let Some(target) = target else {
                            errors.push(format!("spin_torque_modules[{index}] canonical slonczewski requires target"));
                            continue;
                        };
                        if target.object_id.trim().is_empty() || target.region_id.as_deref().is_some_and(|value| value.trim().is_empty()) {
                            errors.push(format!("spin_torque_modules[{index}] canonical slonczewski target references must not be empty"));
                        }
                        if stack_normal.as_ref().is_none_or(|axis| !axis_is_valid(axis)) {
                            errors.push(format!("spin_torque_modules[{index}] canonical slonczewski stack_normal must be finite with norm > epsilon_axis"));
                        }
                        if !axis_is_valid(spin_polarization) {
                            errors.push(format!("spin_torque_modules[{index}] canonical slonczewski spin_polarization must be a finite nonzero axis"));
                        }
                        if fixed_layer_position.is_some() {
                            errors.push(format!("spin_torque_modules[{index}] canonical slonczewski must not contain legacy fixed_layer_position"));
                        }
                        match realization {
                            Some(crate::SlonczewskiRealizationIR::ThinLayerHomogenized { realization_version })
                                if realization_version == "slonczewski_thin_layer_homogenized.v1" => {
                                    if free_layer_thickness_m.is_none() {
                                        errors.push(format!("spin_torque_modules[{index}] canonical thin-layer slonczewski requires free_layer_thickness_m"));
                                    }
                                }
                            Some(crate::SlonczewskiRealizationIR::InterfaceFlux { interface_id, realization_version }) => {
                                if interface_id.trim().is_empty() || realization_version != "slonczewski_interface_flux.v1" {
                                    errors.push(format!("spin_torque_modules[{index}] canonical interface-flux slonczewski has invalid identity"));
                                }
                                if free_layer_thickness_m.is_some() {
                                    errors.push(format!("spin_torque_modules[{index}] canonical interface-flux slonczewski must not contain bulk free_layer_thickness_m"));
                                }
                            }
                            _ => errors.push(format!("spin_torque_modules[{index}] canonical slonczewski requires a registered realization identity")),
                        }
                    }
                    "slonczewski.fullmag.v1" => {
                        errors.push(format!(
                            "spin_torque_modules[{index}] slonczewski.fullmag.v1 is read-only provenance; use slonczewski.fullmag.v2"
                        ));
                    }
                    "slonczewski.legacy_fullmag.v0" => {
                        if schema_version.is_some() || id.is_some() || target.is_some() || stack_normal.is_some() || realization.is_some() {
                            errors.push(format!("spin_torque_modules[{index}] legacy slonczewski must not contain canonical identity, target, stack_normal, or realization"));
                        }
                    }
                    other => errors.push(format!("spin_torque_modules[{index}] unsupported slonczewski formula_version '{other}'")),
                }
            }
            SpinTorqueModuleIR::ZhangLi {
                schema_version,
                id,
                target,
                formula_version,
                operator_version,
                current_density,
                current_source,
                degree,
                beta,
                lande_g,
            } => {
                validate_vector_binding(index, "zhang_li", current_density, current_source, errors);
                if !degree.is_finite() || !(0.0 < *degree && *degree <= 1.0) {
                    errors.push(format!(
                        "spin_torque_modules[{index}] zhang_li degree must be in (0, 1]"
                    ));
                }
                if !beta.is_finite() || *beta < 0.0 {
                    errors.push(format!(
                        "spin_torque_modules[{index}] zhang_li beta must be >= 0"
                    ));
                }
                match formula_version.as_str() {
                    "zhang_li.fullmag.v1" | "zhang_li.fullmag.v2" | "zhang_li.mumax3.v1" => {
                        if schema_version.as_deref() != Some("zhang_li_torque.v1") {
                            errors.push(format!("spin_torque_modules[{index}] canonical zhang_li schema_version must be zhang_li_torque.v1"));
                        }
                        if id.as_deref().is_none_or(|value| value.trim().is_empty()) {
                            errors.push(format!("spin_torque_modules[{index}] canonical zhang_li id must not be empty"));
                        }
                        if target.as_ref().is_none_or(|target| target.object_id.trim().is_empty() || target.region_id.as_deref().is_some_and(|value| value.trim().is_empty())) {
                            errors.push(format!("spin_torque_modules[{index}] canonical zhang_li requires a non-empty target"));
                        }
                        let required_operator = if formula_version == "zhang_li.mumax3.v1" {
                            "zl_mumax3_central_v1"
                        } else {
                            "zl_central_reference_v1"
                        };
                        if operator_version.as_deref() != Some(required_operator) {
                            errors.push(format!("spin_torque_modules[{index}] canonical zhang_li requires operator_version {required_operator}"));
                        }
                        if lande_g.is_none_or(|value| !value.is_finite() || value <= 0.0) {
                            errors.push(format!("spin_torque_modules[{index}] canonical zhang_li lande_g must be finite and > 0"));
                        } else if formula_version == "zhang_li.mumax3.v1"
                            && *lande_g != Some(2.0)
                        {
                            errors.push(format!(
                                "spin_torque_modules[{index}] zhang_li.mumax3.v1 is source-compatible with MuMax3's fixed lande_g=2.0"
                            ));
                        }
                    }
                    "zhang_li.legacy_fullmag.v0" => {
                        if schema_version.is_some() || id.is_some() || target.is_some() || operator_version.is_some() || lande_g.is_some() {
                            errors.push(format!("spin_torque_modules[{index}] legacy zhang_li must not contain canonical identity, target, operator_version, or lande_g"));
                        }
                    }
                    other => errors.push(format!("spin_torque_modules[{index}] unsupported zhang_li formula_version '{other}'")),
                }
            }
            SpinTorqueModuleIR::InterfaceCpp {
                current_density,
                current_source,
                degree,
                spin_polarization,
                interface_normal,
                lambda_asymmetry,
                ..
            } => {
                validate_vector_binding(
                    index,
                    "interface_cpp",
                    current_density,
                    current_source,
                    errors,
                );
                if !vector3_is_finite(spin_polarization) || !vector3_is_finite(interface_normal) {
                    errors.push(format!(
                        "spin_torque_modules[{index}] interface_cpp vectors must contain finite values"
                    ));
                }
                if !(0.0 < *degree && *degree <= 1.0) {
                    errors.push(format!(
                        "spin_torque_modules[{index}] interface_cpp degree must be in (0, 1]"
                    ));
                }
                if *lambda_asymmetry < 1.0 {
                    errors.push(format!(
                        "spin_torque_modules[{index}] interface_cpp lambda_asymmetry must be >= 1"
                    ));
                }
            }
            SpinTorqueModuleIR::DriftDiffusion {
                current_density,
                current_source,
                degree,
                spin_polarization,
                beta,
                spin_diffusion_length_m,
            } => {
                validate_vector_binding(
                    index,
                    "drift_diffusion",
                    current_density,
                    current_source,
                    errors,
                );
                if !vector3_is_finite(spin_polarization) {
                    errors.push(format!(
                        "spin_torque_modules[{index}] drift_diffusion vectors must contain finite values"
                    ));
                }
                if !(0.0 < *degree && *degree <= 1.0) {
                    errors.push(format!(
                        "spin_torque_modules[{index}] drift_diffusion degree must be in (0, 1]"
                    ));
                }
                if *beta < 0.0 {
                    errors.push(format!(
                        "spin_torque_modules[{index}] drift_diffusion beta must be >= 0"
                    ));
                }
                if *spin_diffusion_length_m <= 0.0 {
                    errors.push(format!(
                        "spin_torque_modules[{index}] drift_diffusion spin_diffusion_length_m must be > 0"
                    ));
                }
            }
            SpinTorqueModuleIR::DriftDiffusionSpinTorque {
                schema_version,
                id,
                solve_id,
                target,
                formula_version,
            } => {
                if schema_version != "drift_diffusion_spin_torque.v1" {
                    errors.push(format!("spin_torque_modules[{index}] drift-diffusion schema_version must be drift_diffusion_spin_torque.v1"));
                }
                if id.trim().is_empty()
                    || solve_id.trim().is_empty()
                    || target.object_id.trim().is_empty()
                {
                    errors.push(format!("spin_torque_modules[{index}] drift-diffusion id, solve_id, and target.object_id must not be empty"));
                }
                if formula_version != "transport_torque_angular_momentum.fullmag.v1" {
                    errors.push(format!("spin_torque_modules[{index}] drift-diffusion formula_version is unsupported"));
                }
                if !problem
                    .spin_transport_modules
                    .iter()
                    .any(|solve| solve.id == *solve_id)
                {
                    errors.push(format!("spin_torque_modules[{index}] solve_id '{solve_id}' must reference a spin_transport module"));
                }
            }
            SpinTorqueModuleIR::SpinOrbitTorque {
                charge_current_density_a_per_m2,
                current_source,
                spin_polarization,
                ferromagnet_thickness_m,
                ..
            } => {
                errors.push(format!(
                    "spin_torque_modules[{index}] kind spin_orbit_torque is legal only in a 0.2.0 payload and must migrate to prescribed_sot"
                ));
                match (charge_current_density_a_per_m2, current_source.as_deref()) {
                    (Some(current_density), None) => {
                        if *current_density <= 0.0 {
                            errors.push(format!(
                                "spin_torque_modules[{index}] spin_orbit_torque charge_current_density_a_per_m2 must be > 0"
                            ));
                        }
                    }
                    (None, Some(source)) => {
                        if source.trim().is_empty() {
                            errors.push(format!(
                                "spin_torque_modules[{index}] spin_orbit_torque current_source must not be empty"
                            ));
                        } else if !current_transport_exists(problem, source) {
                            errors.push(format!(
                                "spin_torque_modules[{index}] spin_orbit_torque current_source '{}' must reference a current_transport module",
                                source
                            ));
                        }
                    }
                    (Some(_), Some(_)) => errors.push(format!(
                        "spin_torque_modules[{index}] spin_orbit_torque must use either charge_current_density_a_per_m2 or current_source, not both"
                    )),
                    (None, None) => errors.push(format!(
                        "spin_torque_modules[{index}] spin_orbit_torque requires one of charge_current_density_a_per_m2 or current_source"
                    )),
                }
                if !vector3_is_finite(spin_polarization) {
                    errors.push(format!(
                        "spin_torque_modules[{index}] spin_orbit_torque spin_polarization must contain finite values"
                    ));
                }
                if *ferromagnet_thickness_m <= 0.0 {
                    errors.push(format!(
                        "spin_torque_modules[{index}] spin_orbit_torque ferromagnet_thickness_m must be > 0"
                    ));
                }
            }
            SpinTorqueModuleIR::PrescribedSot {
                schema_version,
                id,
                target,
                formula,
            } => {
                if schema_version != "prescribed_sot.v1" {
                    errors.push(format!(
                        "spin_torque_modules[{index}] prescribed_sot schema_version must be prescribed_sot.v1"
                    ));
                }
                if id.trim().is_empty() {
                    errors.push(format!(
                        "spin_torque_modules[{index}] prescribed_sot id must not be empty"
                    ));
                }
                let validate_target = |target: &crate::RegionRefIR, errors: &mut Vec<String>| {
                    if target.object_id.trim().is_empty()
                        || target
                            .region_id
                            .as_deref()
                            .is_some_and(|region| region.trim().is_empty())
                    {
                        errors.push(format!(
                            "spin_torque_modules[{index}] prescribed_sot target references must not be empty"
                        ));
                    }
                };

                match formula {
                    crate::PrescribedSotFormulaIR::FullmagV1 {
                        drive,
                        xi_dl,
                        xi_fl,
                        free_layer_thickness_m,
                    } => {
                        let Some(target) = target else {
                            errors.push(format!(
                                "spin_torque_modules[{index}] prescribed_sot.fullmag.v1 requires an explicit target"
                            ));
                            continue;
                        };
                        validate_target(target, errors);
                        if !xi_dl.is_finite() || !xi_fl.is_finite() {
                            errors.push(format!(
                                "spin_torque_modules[{index}] prescribed_sot.fullmag.v1 xi_dl and xi_fl must be finite"
                            ));
                        }
                        if !free_layer_thickness_m.is_finite() || *free_layer_thickness_m <= 0.0 {
                            errors.push(format!(
                                "spin_torque_modules[{index}] prescribed_sot.fullmag.v1 free_layer_thickness_m must be finite and > 0"
                            ));
                        }
                        match drive {
                            crate::PrescribedSotV1DriveIR::SignedScalar {
                                current_density_apm2,
                                sigma_hat,
                                envelope,
                            } => {
                                if !current_density_apm2.is_finite() {
                                    errors.push(format!(
                                        "spin_torque_modules[{index}] prescribed_sot signed current_density_Apm2 must be finite"
                                    ));
                                }
                                if !axis_is_valid(sigma_hat) {
                                    errors.push(format!(
                                        "spin_torque_modules[{index}] prescribed_sot sigma_hat must be finite with norm > epsilon_axis"
                                    ));
                                }
                                if let Some(envelope) = envelope {
                                    validate_time_envelope(
                                        &format!(
                                            "spin_torque_modules[{index}] prescribed_sot signed_scalar envelope"
                                        ),
                                        envelope,
                                        errors,
                                    );
                                }
                            }
                            crate::PrescribedSotV1DriveIR::VectorCurrentSource {
                                current_source_id,
                                drive_direction,
                                interface_normal,
                            } => {
                                if current_source_id.trim().is_empty()
                                    || !current_transport_exists(problem, current_source_id)
                                {
                                    errors.push(format!(
                                        "spin_torque_modules[{index}] prescribed_sot current_source_id '{current_source_id}' must reference a current_transport module"
                                    ));
                                }
                                let drive_valid = axis_is_valid(drive_direction);
                                let normal_valid = axis_is_valid(interface_normal);
                                if !drive_valid {
                                    errors.push(format!(
                                        "spin_torque_modules[{index}] prescribed_sot drive_direction must be finite with norm > epsilon_axis"
                                    ));
                                }
                                if !normal_valid {
                                    errors.push(format!(
                                        "spin_torque_modules[{index}] prescribed_sot interface_normal must be finite with norm > epsilon_axis"
                                    ));
                                }
                                if drive_valid && normal_valid {
                                    let cross = [
                                        interface_normal[1] * drive_direction[2]
                                            - interface_normal[2] * drive_direction[1],
                                        interface_normal[2] * drive_direction[0]
                                            - interface_normal[0] * drive_direction[2],
                                        interface_normal[0] * drive_direction[1]
                                            - interface_normal[1] * drive_direction[0],
                                    ];
                                    let normalized_cross_norm_sq = vector3_norm_sq(&cross)
                                        / (vector3_norm_sq(drive_direction)
                                            * vector3_norm_sq(interface_normal));
                                    if normalized_cross_norm_sq
                                        <= crate::PRESCRIBED_SOT_V1_EPSILON_AXIS
                                            * crate::PRESCRIBED_SOT_V1_EPSILON_AXIS
                                    {
                                        errors.push(format!(
                                            "spin_torque_modules[{index}] prescribed_sot interface_normal and drive_direction are parallel within epsilon_axis"
                                        ));
                                    }
                                }
                            }
                        }
                    }
                    crate::PrescribedSotFormulaIR::LegacyFullmagV0 {
                        drive,
                        raw_spin_polarization,
                        xi_dl,
                        xi_fl,
                        free_layer_thickness_m,
                        compatibility_origin,
                    } => {
                        if let Some(target) = target {
                            validate_target(target, errors);
                        }
                        if compatibility_origin.source_ir_version != "0.2.0"
                            || compatibility_origin.authored_kind != "spin_orbit_torque"
                        {
                            errors.push(format!(
                                "spin_torque_modules[{index}] prescribed_sot legacy-v0 compatibility_origin must be exactly source_ir_version=0.2.0 and authored_kind=spin_orbit_torque"
                            ));
                        }
                        if !vector3_is_finite(raw_spin_polarization) {
                            errors.push(format!(
                                "spin_torque_modules[{index}] prescribed_sot legacy-v0 raw_spin_polarization must be finite"
                            ));
                        }
                        if !xi_dl.is_finite() || !xi_fl.is_finite() {
                            errors.push(format!(
                                "spin_torque_modules[{index}] prescribed_sot legacy-v0 xi_dl and xi_fl must be finite"
                            ));
                        }
                        if !free_layer_thickness_m.is_finite() || *free_layer_thickness_m <= 0.0 {
                            errors.push(format!(
                                "spin_torque_modules[{index}] prescribed_sot legacy-v0 free_layer_thickness_m must be finite and > 0"
                            ));
                        }
                        match drive {
                            crate::PrescribedSotLegacyDriveIR::LegacyScalarMagnitude {
                                raw_charge_current_density_apm2,
                            } if !raw_charge_current_density_apm2.is_finite() => errors.push(
                                format!(
                                    "spin_torque_modules[{index}] prescribed_sot legacy-v0 raw current must be finite"
                                ),
                            ),
                            crate::PrescribedSotLegacyDriveIR::LegacyCurrentSourceNorm {
                                current_source_id,
                            } if current_source_id.trim().is_empty()
                                || !current_transport_exists(problem, current_source_id) =>
                            {
                                errors.push(format!(
                                    "spin_torque_modules[{index}] prescribed_sot legacy-v0 current_source_id '{current_source_id}' must reference a current_transport module"
                                ))
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    if problem.spin_torque_modules.len() > 1 {
        let has_legacy = problem.current_density.is_some()
            || problem.stt_degree.is_some()
            || problem.stt_beta.is_some()
            || problem.stt_spin_polarization.is_some()
            || problem.stt_lambda.is_some()
            || problem.stt_epsilon_prime.is_some();
        if has_legacy {
            errors.push(
                "legacy STT fields cannot represent more than one spin_torque_modules entry"
                    .to_string(),
            );
        }
    }
}

pub(crate) fn validate_spin_transport_modules(problem: &ProblemIR, errors: &mut Vec<String>) {
    let llg_integrator = problem
        .study
        .optional_dynamics()
        .map(DynamicsIR::integrator);
    let has_transient = problem
        .spin_transport_modules
        .iter()
        .any(|module| module.mode == crate::SpinTransportModeIR::Transient);
    let has_steady = problem
        .spin_transport_modules
        .iter()
        .any(|module| module.mode == crate::SpinTransportModeIR::Steady);
    if has_transient && llg_integrator != Some("coupled_imex_ark2") {
        errors.push(
            "transient spin requires llg.integrator='coupled_imex_ark2'; explicit_dp45/rk45 and auto fail closed"
                .to_string(),
        );
    }
    if has_steady && llg_integrator == Some("coupled_imex_ark2") {
        errors.push(
            "steady spin rejects llg.integrator='coupled_imex_ark2'; select a steady-compatible LLG integrator"
                .to_string(),
        );
    }
    if !has_transient && llg_integrator == Some("coupled_imex_ark2") {
        errors.push(
            "llg.integrator='coupled_imex_ark2' requires a transient spin transport module"
                .to_string(),
        );
    }
    let mut ids = BTreeSet::new();
    for (index, module) in problem.spin_transport_modules.iter().enumerate() {
        let prefix = format!("spin_transport_modules[{index}]");
        if module.schema_version != "spin_transport.v1" {
            errors.push(format!("{prefix}.schema_version must be spin_transport.v1"));
        }
        if !ids.insert(module.id.as_str()) || module.id.trim().is_empty() {
            errors.push(format!("{prefix}.id must be non-empty and unique"));
        }
        if module.domain.is_empty() || module.materials.is_empty() {
            errors.push(format!("{prefix} requires non-empty domain and materials"));
        }
        let source = problem
            .current_modules
            .iter()
            .find_map(|current| match current {
                CurrentModuleIR::CurrentTransport {
                    name,
                    model,
                    coupling,
                    definition,
                    ..
                } if name == &module.current_source_id => {
                    Some((definition.as_ref(), *model, *coupling))
                }
                _ => None,
            });
        let Some((charge_definition, source_model, coupling)) = source else {
            errors.push(format!(
                "{prefix}.current_source_id '{}' must reference a current_transport module",
                module.current_source_id
            ));
            continue;
        };
        let reciprocal = coupling == crate::TransportCouplingIR::Bidirectional;
        let expected_model = if reciprocal {
            crate::CurrentTransportModelIR::MagnetoresistivePoisson
        } else {
            crate::CurrentTransportModelIR::OhmicPoisson
        };
        let expected_constitutive = if reciprocal {
            "transport_constitutive.reciprocal.fullmag.v1"
        } else {
            "transport_constitutive.one_way.fullmag.v1"
        };
        if source_model != expected_model {
            errors.push(format!(
                "{prefix} current source model is inconsistent with its coupling"
            ));
        }
        if module.constitutive_version != expected_constitutive {
            errors.push(format!(
                "{prefix}.constitutive_version is inconsistent with its coupling"
            ));
        }
        if module.requested_execution.precision != crate::ExecutionPrecision::Double {
            errors.push(format!(
                "{prefix} steady M1/M2 lane supports precision=double only"
            ));
        }
        for (material_index, assignment) in module.materials.iter().enumerate() {
            let material = &assignment.material;
            if !material.sigma_s_spm.is_finite() || material.sigma_s_spm <= 0.0 {
                errors.push(format!(
                    "{prefix}.materials[{material_index}].sigma_s_Spm must be finite and > 0"
                ));
            }
            if !material.polarization_p.is_finite()
                || !(-1.0..=1.0).contains(&material.polarization_p)
            {
                errors.push(format!("{prefix}.materials[{material_index}].polarization_p must be finite and in [-1,1]"));
            }
            if !material.theta_sh.is_finite()
                || !material.lambda_sf_m.is_finite()
                || material.lambda_sf_m <= 0.0
            {
                errors.push(format!("{prefix}.materials[{material_index}] theta_sh must be finite and lambda_sf_m > 0"));
            }
            for (name, length) in [
                ("lambda_j_m", &material.lambda_j_m),
                ("lambda_phi_m", &material.lambda_phi_m),
            ] {
                // An infinite length is the explicit `disabled` reaction, never
                // a zero or non-finite coefficient in sigma_s / (2 lambda^2).
                if let crate::ReactionLengthIR::Enabled(value) = length {
                    if !value.is_finite() || *value <= 0.0 {
                        errors.push(format!(
                            "{prefix}.materials[{material_index}].{name} must be finite and > 0 or 'disabled'"
                        ));
                    }
                }
            }
            let density_of_states = material.density_of_states_per_spin_j_inv_m3;
            let has_physical_capacitance_source =
                material.spin_capacitance_as_per_v_m3.is_some() || density_of_states.is_some();
            match (
                has_physical_capacitance_source,
                material.capacitance_formula_version.as_deref(),
            ) {
                (true, Some(version)) => {
                    if let Some(capacitance) = material.spin_capacitance_as_per_v_m3 {
                    if !capacitance.is_finite() || capacitance <= 0.0 {
                        errors.push(format!(
                            "{prefix}.materials[{material_index}].spin_capacitance_As_per_V_m3 must be finite and > 0"
                        ));
                    }
                    }
                    if let Some(density) = density_of_states {
                        if !density.is_finite() || density <= 0.0 {
                            errors.push(format!(
                                "{prefix}.materials[{material_index}].density_of_states_per_spin_Jinv_m3 must be finite and > 0"
                            ));
                        }
                        if let Some(capacitance) = material.spin_capacitance_as_per_v_m3 {
                            let expected =
                                crate::spin_capacitance_from_density_of_states(density);
                            let tolerance = 1.0e-12
                                * capacitance.abs().max(expected.abs()).max(1.0e-300);
                            if (capacitance - expected).abs() > tolerance {
                                errors.push(format!(
                                    "{prefix}.materials[{material_index}] spin capacitance must equal e^2 times density_of_states_per_spin_Jinv_m3"
                                ));
                            }
                        }
                    }
                    if version.trim().is_empty() {
                        errors.push(format!(
                            "{prefix}.materials[{material_index}].capacitance_formula_version must be non-empty"
                        ));
                    } else if version
                        != crate::DOS_ISOTROPIC_NONMAGNETIC_CAPACITANCE_FORMULA
                    {
                        errors.push(format!(
                            "{prefix}.materials[{material_index}] unsupported capacitance_formula_version '{version}' (expected '{}')",
                            crate::DOS_ISOTROPIC_NONMAGNETIC_CAPACITANCE_FORMULA
                        ));
                    }
                }
                (false, None) if module.mode == crate::SpinTransportModeIR::Steady => {}
                (false, None) => errors.push(format!(
                    "{prefix}.materials[{material_index}] transient mode requires physical spin capacitance and formula version"
                )),
                (false, Some(_)) => errors.push(format!(
                    "{prefix}.materials[{material_index}] capacitance_formula_version requires spin capacitance or density of states"
                )),
                (true, None) => errors.push(format!(
                    "{prefix}.materials[{material_index}] spin capacitance or density of states requires capacitance_formula_version"
                )),
            }
            let sigma_ref = charge_definition.and_then(|definition| {
                definition
                    .materials
                    .iter()
                    .find(|charge| charge.region == assignment.region)
                    .map(|charge| charge.material.sigma_spm)
            });
            if let Some(sigma) = sigma_ref {
                let reciprocal_lambda_min = if reciprocal {
                    charge_definition
                        .and_then(|definition| {
                            definition
                                .materials
                                .iter()
                                .find(|charge| charge.region == assignment.region)
                        })
                        .and_then(|charge| {
                            Some(
                                charge
                                    .material
                                    .sigma_parallel_spm?
                                    .min(charge.material.sigma_perpendicular_spm?),
                            )
                        })
                } else {
                    Some(sigma)
                };
                if reciprocal_lambda_min.is_none() {
                    errors.push(format!("{prefix}.materials[{material_index}] M2 requires sigma_parallel_Spm and sigma_perpendicular_Spm"));
                } else if reciprocal_lambda_min.unwrap() * material.sigma_s_spm
                    - material.polarization_p.powi(2) * sigma.powi(2)
                    <= 0.0
                {
                    errors.push(format!("{prefix}.materials[{material_index}] requires sigma_s_Spm - polarization_p^2*sigma_ref > 0"));
                }
            } else {
                errors.push(format!(
                    "{prefix}.materials[{material_index}] requires a matching charge material assignment"
                ));
            }
        }
        for (interface_index, interface) in module.interfaces.iter().enumerate() {
            if let crate::SpinInterfaceIR::MixingConductance {
                normal_to_ferromagnet,
                normal_side,
                ferromagnet_side,
                normal_surface,
                ferromagnet_surface,
                g_up_spm2,
                g_down_spm2,
                g_r_spm2,
                g_i_spm2,
                g_sml_spm2,
                spin_memory_loss,
                formula_version,
                ..
            } = interface
            {
                let interface_prefix = format!("{prefix}.interfaces[{interface_index}]");
                match (normal_surface, ferromagnet_surface) {
                    (Some(normal_surface), Some(ferromagnet_surface)) => {
                        if normal_surface.object_id != normal_side.object_id {
                            errors.push(format!(
                                "{interface_prefix}.normal_surface.object_id must match normal_side.object_id"
                            ));
                        }
                        if ferromagnet_surface.object_id != ferromagnet_side.object_id {
                            errors.push(format!(
                                "{interface_prefix}.ferromagnet_surface.object_id must match ferromagnet_side.object_id"
                            ));
                        }
                        let tolerance = 1.0e-12;
                        if normal_surface
                            .orientation
                            .iter()
                            .zip(normal_to_ferromagnet)
                            .any(|(actual, expected)| (actual - expected).abs() > tolerance)
                        {
                            errors.push(format!(
                                "{interface_prefix}.normal_surface.orientation must equal normal_to_ferromagnet"
                            ));
                        }
                        if ferromagnet_surface
                            .orientation
                            .iter()
                            .zip(normal_to_ferromagnet)
                            .any(|(actual, expected)| (actual + expected).abs() > tolerance)
                        {
                            errors.push(format!(
                                "{interface_prefix}.ferromagnet_surface.orientation must equal -normal_to_ferromagnet"
                            ));
                        }
                        let oriented_surface_id = |orientation: [f64; 3]| {
                            orientation.iter().enumerate().find_map(|(axis, component)| {
                                ((component.abs() - 1.0).abs() <= tolerance
                                    && orientation
                                        .iter()
                                        .enumerate()
                                        .all(|(other, value)| other == axis || value.abs() <= tolerance))
                                .then(|| {
                                    format!(
                                        "{}{}",
                                        ["x", "y", "z"][axis],
                                        if *component > 0.0 { "+" } else { "-" }
                                    )
                                })
                            })
                        };
                        if let Some(expected) = oriented_surface_id(normal_surface.orientation) {
                            if normal_surface.surface_id != expected {
                                errors.push(format!(
                                    "{interface_prefix}.normal_surface.surface_id must be '{expected}' for its orientation"
                                ));
                            }
                        }
                        if let Some(expected) = oriented_surface_id(ferromagnet_surface.orientation) {
                            if ferromagnet_surface.surface_id != expected {
                                errors.push(format!(
                                    "{interface_prefix}.ferromagnet_surface.surface_id must be '{expected}' for its orientation"
                                ));
                            }
                        }
                    }
                    (None, None) if module.solver.engine != "native_m1_v1" => {}
                    _ => errors.push(format!(
                        "{interface_prefix} native_m1_v1 requires normal_surface and ferromagnet_surface together"
                    )),
                }
                if formula_version != "magnetoelectronic.fullmag.v2" {
                    errors.push(format!(
                        "{interface_prefix}.formula_version must be magnetoelectronic.fullmag.v2; v1 is read-only"
                    ));
                }
                for (name, value) in [
                    ("g_up_Spm2", *g_up_spm2),
                    ("g_down_Spm2", *g_down_spm2),
                    ("g_r_Spm2", *g_r_spm2),
                    ("g_sml_Spm2", *g_sml_spm2),
                ] {
                    if !value.is_finite() || value < 0.0 {
                        errors.push(format!("{interface_prefix}.{name} must be finite and >= 0"));
                    }
                }
                if !g_i_spm2.is_finite() {
                    errors.push(format!("{interface_prefix}.g_i_Spm2 must be finite"));
                }
                if *g_sml_spm2 > 0.0 {
                    errors.push(format!(
                        "{interface_prefix}.g_sml_Spm2 uses rejected sml_surface_conductance.fullmag.v1; author spin_memory_loss with sml_reservoir.fullmag.v2"
                    ));
                }
                if let Some(reservoir) = spin_memory_loss {
                    if reservoir.formula_version != "sml_reservoir.fullmag.v2" {
                        errors.push(format!(
                            "{interface_prefix}.spin_memory_loss.formula_version must be sml_reservoir.fullmag.v2"
                        ));
                    }
                    for (name, value) in [
                        ("g_n_Spm2", reservoir.g_n_spm2),
                        ("g_f_Spm2", reservoir.g_f_spm2),
                    ] {
                        if !value.is_finite() || value < 0.0 {
                            errors.push(format!(
                                "{interface_prefix}.spin_memory_loss.{name} must be finite and >= 0"
                            ));
                        }
                    }
                    if !reservoir.g_lattice_spm2.is_finite() || reservoir.g_lattice_spm2 <= 0.0 {
                        errors.push(format!(
                            "{interface_prefix}.spin_memory_loss.g_lattice_Spm2 must be finite and > 0"
                        ));
                    }
                }
            }
        }
        let supported_operator = if reciprocal {
            match module.requested_execution.discretization {
                crate::BackendTarget::Fem => matches!(
                    module.solver.operator_version.as_str(),
                    "fem_charge_spin_conforming_h1_p1.reciprocal_m2.v1"
                        | "fem_charge_spin_broken_h1_mortar.v1"
                ),
                crate::BackendTarget::Fdm => matches!(
                    module.solver.operator_version.as_str(),
                    "fdm_coupled_charge_spin_fv_block_gmres.v1"
                        | "fdm_charge_spin_multilayer_fv.v1"
                ),
                crate::BackendTarget::Auto => matches!(
                    module.solver.operator_version.as_str(),
                    "fdm_coupled_charge_spin_fv_block_gmres.v1"
                        | "fdm_charge_spin_multilayer_fv.v1"
                        | "fem_charge_spin_conforming_h1_p1.reciprocal_m2.v1"
                        | "fem_charge_spin_broken_h1_mortar.v1"
                ),
                _ => module.solver.operator_version == "fdm_coupled_charge_spin_fv_block_gmres.v1",
            }
        } else {
            match module.requested_execution.discretization {
                crate::BackendTarget::Fdm => module.solver.operator_version == "fv_spin_upwind_v1",
                crate::BackendTarget::Fem => {
                    module.solver.operator_version
                        == "fem_charge_spin_conforming_h1_p1.transparent.v1"
                        || module.solver.operator_version
                            == "fem_charge_spin_conforming_h1_p1.reciprocal_m2.v1"
                }
                crate::BackendTarget::Auto => matches!(
                    module.solver.operator_version.as_str(),
                    "fv_spin_upwind_v1"
                        | "fem_charge_spin_conforming_h1_p1.transparent.v1"
                        | "fem_charge_spin_conforming_h1_p1.reciprocal_m2.v1"
                ),
                crate::BackendTarget::Hybrid => false,
            }
        };
        if !supported_operator
            || module.solver.physical_residual_version != "transport_balance_integrated_l2.v1"
        {
            errors.push(format!(
                "{prefix}.solver carries unsupported operator/residual version"
            ));
        }
        if !matches!(
            module.solver.default_external_boundary.as_str(),
            "spin_insulating" | "reject_unassigned"
        ) {
            errors.push(format!(
                "{prefix}.solver.default_external_boundary must be 'spin_insulating' or 'reject_unassigned'"
            ));
        }
        if reciprocal {
            let bounded_fem_m2 = matches!(
                module.solver.operator_version.as_str(),
                "fem_charge_spin_conforming_h1_p1.reciprocal_m2.v1"
                    | "fem_charge_spin_broken_h1_mortar.v1"
            ) && matches!(
                module.requested_execution.discretization,
                crate::BackendTarget::Fem | crate::BackendTarget::Auto
            );
            let bounded_fdm_multilayer_tier2 =
                module.solver.operator_version == "fdm_charge_spin_multilayer_fv.v1"
                    && matches!(
                        module.requested_execution.discretization,
                        crate::BackendTarget::Fdm | crate::BackendTarget::Auto
                    );
            match &module.solver.reciprocal_nonlinear {
                None if bounded_fem_m2 || bounded_fdm_multilayer_tier2 => {}
                Some(policy)
                    if policy.gmres_restart > 0
                        && policy.max_picard_iterations > 0
                        && policy.relative_update_tolerance.is_finite()
                        && policy.relative_update_tolerance > 0.0
                        && policy.eta_transport.is_finite()
                        && policy.eta_transport > 0.0
                        && policy.eta_transport <= 1.0 => {}
                _ => errors.push(format!(
                    "{prefix}.solver requires a valid reciprocal_nonlinear policy for M2"
                )),
            }
        } else if module.solver.reciprocal_nonlinear.is_some() {
            errors.push(format!(
                "{prefix}.solver.reciprocal_nonlinear is valid only for M2"
            ));
        }
        if module.solver.linear.relative_tolerance <= 0.0
            || module.solver.linear.absolute_tolerance < 0.0
            || module.solver.linear.max_iterations == 0
        {
            errors.push(format!(
                "{prefix}.solver linear tolerances/iterations are invalid"
            ));
        }
    }
}

pub(crate) fn validate_magnetoelastic(problem: &ProblemIR, errors: &mut Vec<String>) {
    validate_unique_names(
        problem
            .elastic_materials
            .iter()
            .map(|material| material.name.as_str()),
        "elastic_materials",
        errors,
    );
    validate_unique_names(
        problem.elastic_bodies.iter().map(|body| body.name.as_str()),
        "elastic_bodies",
        errors,
    );
    validate_unique_names(
        problem.magnetostriction_laws.iter().map(|law| law.name()),
        "magnetostriction_laws",
        errors,
    );

    for (index, material) in problem.elastic_materials.iter().enumerate() {
        if material.name.trim().is_empty() {
            errors.push(format!("elastic_materials[{index}].name must not be empty"));
        }
        if !(material.c11.is_finite() && material.c11 > 0.0) {
            errors.push(format!(
                "elastic_materials[{index}].c11 must be finite and > 0"
            ));
        }
        if !material.c12.is_finite() {
            errors.push(format!("elastic_materials[{index}].c12 must be finite"));
        }
        if !(material.c44.is_finite() && material.c44 > 0.0) {
            errors.push(format!(
                "elastic_materials[{index}].c44 must be finite and > 0"
            ));
        }
        if !(material.density.is_finite() && material.density > 0.0) {
            errors.push(format!(
                "elastic_materials[{index}].density must be finite and > 0"
            ));
        }
        if material
            .mechanical_damping
            .is_some_and(|value| !value.is_finite() || value < 0.0)
        {
            errors.push(format!(
                "elastic_materials[{index}].mechanical_damping must be finite and >= 0 when provided"
            ));
        }
    }

    let geometry_names: BTreeSet<&str> = problem
        .geometry
        .entries
        .iter()
        .map(|entry| entry.name())
        .collect();
    let elastic_material_names: BTreeSet<&str> = problem
        .elastic_materials
        .iter()
        .map(|material| material.name.as_str())
        .collect();
    for (index, body) in problem.elastic_bodies.iter().enumerate() {
        if body.name.trim().is_empty() {
            errors.push(format!("elastic_bodies[{index}].name must not be empty"));
        }
        if !geometry_names.contains(body.geometry.as_str()) {
            errors.push(format!(
                "elastic_bodies[{index}] references unknown geometry '{}'",
                body.geometry
            ));
        }
        if !elastic_material_names.contains(body.elastic_material.as_str()) {
            errors.push(format!(
                "elastic_bodies[{index}] references unknown elastic material '{}'",
                body.elastic_material
            ));
        }
    }

    for (index, law) in problem.magnetostriction_laws.iter().enumerate() {
        if law.name().trim().is_empty() {
            errors.push(format!(
                "magnetostriction_laws[{index}].name must not be empty"
            ));
        }
        match law {
            crate::MagnetostrictionLawIR::Cubic { b1, b2, .. } => {
                if !b1.is_finite() {
                    errors.push(format!("magnetostriction_laws[{index}].b1 must be finite"));
                }
                if !b2.is_finite() {
                    errors.push(format!("magnetostriction_laws[{index}].b2 must be finite"));
                }
            }
            crate::MagnetostrictionLawIR::Isotropic { lambda_s, .. } => {
                if !lambda_s.is_finite() {
                    errors.push(format!(
                        "magnetostriction_laws[{index}].lambda_s must be finite"
                    ));
                }
            }
            crate::MagnetostrictionLawIR::Hexagonal {
                b1_pa,
                b2_pa,
                b3_pa,
                b4_pa,
                ..
            } => {
                for (field, value) in [
                    ("b1_pa", *b1_pa),
                    ("b2_pa", *b2_pa),
                    ("b3_pa", *b3_pa),
                    ("b4_pa", *b4_pa),
                ] {
                    if !value.is_finite() {
                        errors.push(format!(
                            "magnetostriction_laws[{index}].{field} must be finite"
                        ));
                    }
                }
            }
        }
    }

    for (index, load) in problem.mechanical_loads.iter().enumerate() {
        match load {
            MechanicalLoadIR::BodyForce { f } => {
                if !vector3_is_finite(f) {
                    errors.push(format!(
                        "mechanical_loads[{index}].f must contain finite values"
                    ));
                }
            }
            MechanicalLoadIR::PrescribedStrain { strain } => {
                if strain.iter().any(|value| !value.is_finite()) {
                    errors.push(format!(
                        "mechanical_loads[{index}].strain must contain finite values"
                    ));
                }
            }
            MechanicalLoadIR::PrescribedStress { stress } => {
                if stress.iter().any(|value| !value.is_finite()) {
                    errors.push(format!(
                        "mechanical_loads[{index}].stress must contain finite values"
                    ));
                }
            }
        }
    }

    let magnet_names: BTreeSet<&str> = problem
        .magnets
        .iter()
        .map(|magnet| magnet.name.as_str())
        .collect();
    let body_names: BTreeSet<&str> = problem
        .elastic_bodies
        .iter()
        .map(|body| body.name.as_str())
        .collect();
    let law_names: BTreeSet<&str> = problem
        .magnetostriction_laws
        .iter()
        .map(|law| law.name())
        .collect();
    let has_magnetoelastic = problem
        .energy_terms
        .iter()
        .any(|term| matches!(term, EnergyTermIR::Magnetoelastic { .. }));

    for (index, term) in problem.energy_terms.iter().enumerate() {
        if let EnergyTermIR::Magnetoelastic { magnet, body, law } = term {
            if !magnet_names.contains(magnet.as_str()) {
                errors.push(format!(
                    "energy_terms[{index}] magnetoelastic references unknown magnet '{}'",
                    magnet
                ));
            }
            if !body_names.contains(body.as_str()) {
                errors.push(format!(
                    "energy_terms[{index}] magnetoelastic references unknown elastic body '{}'",
                    body
                ));
            }
            if !law_names.contains(law.as_str()) {
                errors.push(format!(
                    "energy_terms[{index}] magnetoelastic references unknown magnetostriction law '{}'",
                    law
                ));
            }
        }
    }

    let alias_table = crate::physics_object::build_v03_owner_alias_table(problem, errors);
    let known_v03_owners: BTreeSet<&str> = alias_table
        .canonical_object_ids
        .iter()
        .map(String::as_str)
        .collect();
    let ferromagnet_v03_owners: BTreeSet<&str> = alias_table
        .ferromagnet_object_ids
        .iter()
        .map(String::as_str)
        .collect();

    let canonical_elasticity: Vec<crate::ObjectElasticityModuleIR> = problem
        .elasticity_modules
        .iter()
        .enumerate()
        .map(|(index, module)| {
            let mut cloned = module.clone();
            match alias_table.resolve(&module.object_id, &format!("elasticity_modules[{index}].object_id")) {
                Ok(canonical) => cloned.object_id = canonical.to_string(),
                Err(err) if err.contains("ambiguous legacy object alias") => {
                    errors.push(err);
                    cloned.object_id = String::new();
                }
                Err(_) => {}
            }
            cloned
        })
        .collect();
    let canonical_magnetoelastic: Vec<crate::ObjectMagnetoelasticModuleIR> = problem
        .magnetoelastic_modules
        .iter()
        .enumerate()
        .map(|(index, module)| {
            let mut cloned = module.clone();
            match alias_table.resolve(&module.object_id, &format!("magnetoelastic_modules[{index}].object_id")) {
                Ok(canonical) => cloned.object_id = canonical.to_string(),
                Err(err) if err.contains("ambiguous legacy object alias") => {
                    errors.push(err);
                    cloned.object_id = String::new();
                }
                Err(_) => {}
            }
            cloned
        })
        .collect();
    let canonical_drives: Vec<crate::AcousticDriveIR> = problem
        .acoustic_drives
        .iter()
        .enumerate()
        .map(|(index, drive)| {
            let mut cloned = drive.clone();
            let raw_owner = drive.object_id().to_string();
            match alias_table.resolve(&raw_owner, &format!("acoustic_drives[{index}].object_id")) {
                Ok(canonical) => match &mut cloned {
                    crate::AcousticDriveIR::IdtSurfaceTraction { object_id, .. }
                    | crate::AcousticDriveIR::PicosecondLaserStrain { object_id, .. }
                    | crate::AcousticDriveIR::HarmonicSurfaceTraction { object_id, .. } => {
                        *object_id = canonical.to_string();
                    }
                },
                Err(err) if err.contains("ambiguous legacy object alias") => {
                    errors.push(err);
                    match &mut cloned {
                        crate::AcousticDriveIR::IdtSurfaceTraction { object_id, .. }
                        | crate::AcousticDriveIR::PicosecondLaserStrain { object_id, .. }
                        | crate::AcousticDriveIR::HarmonicSurfaceTraction { object_id, .. } => {
                            object_id.clear();
                        }
                    }
                }
                Err(_) => {}
            }
            cloned
        })
        .collect();
    let canonical_bcs: Vec<crate::MechanicalBoundaryConditionIR> = problem
        .mechanical_bcs
        .iter()
        .enumerate()
        .map(|(index, bc)| {
            let mut cloned = bc.clone();
            let mut resolve_surface = |surface: &mut String, pointer: String| {
                if let Some((owner_prefix, face_suffix)) = surface.split_once(':') {
                    let owner_t = owner_prefix.trim();
                    let face_t = face_suffix.trim();
                    if !owner_t.is_empty() && !face_t.is_empty() {
                        match alias_table.resolve(owner_t, &pointer) {
                            Ok(canonical) => {
                                *surface = format!("{canonical}:{face_t}");
                            }
                            Err(err) if err.contains("ambiguous legacy object alias") => {
                                errors.push(err);
                            }
                            Err(_) => {}
                        }
                    }
                }
            };
            match &mut cloned {
                crate::MechanicalBoundaryConditionIR::TractionFree { surface }
                | crate::MechanicalBoundaryConditionIR::Clamped { surface }
                | crate::MechanicalBoundaryConditionIR::PrescribedDisplacement {
                    surface, ..
                }
                | crate::MechanicalBoundaryConditionIR::PrescribedTraction { surface, .. }
                | crate::MechanicalBoundaryConditionIR::RollerSymmetry { surface }
                | crate::MechanicalBoundaryConditionIR::LysmerKuhlemeyer { surface } => {
                    resolve_surface(surface, format!("mechanical_bcs[{index}].surface"));
                }
                crate::MechanicalBoundaryConditionIR::AdeCfsPml { faces, .. } => {
                    for (fidx, face) in faces.iter_mut().enumerate() {
                        resolve_surface(face, format!("mechanical_bcs[{index}].faces[{fidx}]"));
                    }
                }
                crate::MechanicalBoundaryConditionIR::Periodic { .. } => {}
            }
            cloned
        })
        .collect();

    let v03_object_region_owned: Vec<(String, &str)> = problem
        .object_regions
        .iter()
        .map(|region| {
            let canonical = alias_table
                .resolve(&region.owner_object, "object_regions.owner_object")
                .map(str::to_string)
                .unwrap_or_else(|_| region.owner_object.clone());
            (canonical, region.region_id.as_str())
        })
        .collect();
    let v03_object_region_ids: BTreeSet<(&str, &str)> = v03_object_region_owned
        .iter()
        .map(|(owner, region_id)| (owner.as_str(), *region_id))
        .collect();
    let canonical_interfaces: Vec<crate::MechanicalInterfaceIR> = problem
        .mechanical_interfaces
        .iter()
        .enumerate()
        .map(|(index, iface)| {
            let mut cloned = iface.clone();
            match &mut cloned {
                crate::MechanicalInterfaceIR::SchoenbergLinearSlip {
                    object_a, object_b, ..
                } => {
                    for (field, target) in [
                        ("object_a", object_a),
                        ("object_b", object_b),
                    ] {
                        match alias_table.resolve(
                            target,
                            &format!("mechanical_interfaces[{index}].{field}"),
                        ) {
                            Ok(canonical) => *target = canonical.to_string(),
                            Err(err) if err.contains("ambiguous legacy object alias") => {
                                errors.push(err);
                            }
                            Err(_) => {}
                        }
                    }
                }
            }
            cloned
        })
        .collect();
    validate_v2_mechanics_components(
        &canonical_elasticity,
        &canonical_magnetoelastic,
        &canonical_drives,
        &canonical_bcs,
        problem.equilibrium_mechanical_state.as_ref(),
        &known_v03_owners,
        &ferromagnet_v03_owners,
        &v03_object_region_ids,
        errors,
    );
    validate_v22_mechanics_extensions(
        &canonical_elasticity,
        &canonical_interfaces,
        &known_v03_owners,
        errors,
    );
    let has_v22_green_lagrange = canonical_elasticity
        .iter()
        .any(|m| m.kinematics == crate::ElasticKinematicsIR::GreenLagrange);
    if (!canonical_interfaces.is_empty() || has_v22_green_lagrange)
        && problem.backend_policy.execution_precision != crate::ExecutionPrecision::Double
    {
        errors.push(
            "v22_mechanics_requires_fp64: Track B2 v2.2 mechanics features (Schoenberg interfaces and finite-strain Green-Lagrange kinematics) require FP64 (execution_precision='double') across all 4 lanes"
                .to_string(),
        );
    }
    let canonical_piezo: Vec<crate::ObjectPiezoelectricModuleIR> = problem
        .piezoelectric_modules
        .iter()
        .enumerate()
        .map(|(index, module)| {
            let mut cloned = module.clone();
            match alias_table.resolve(
                &module.object_id,
                &format!("piezoelectric_modules[{index}].object_id"),
            ) {
                Ok(canonical) => cloned.object_id = canonical.to_string(),
                Err(err) if err.contains("ambiguous legacy object alias") => {
                    errors.push(err);
                    cloned.object_id = String::new();
                }
                Err(_) => {}
            }
            cloned
        })
        .collect();
    let canonical_electric_bcs: Vec<crate::ElectricBoundaryConditionIR> = problem
        .electric_bcs
        .iter()
        .enumerate()
        .map(|(index, bc)| {
            let mut cloned = bc.clone();
            let resolve_surface = |surface: &mut String, pointer: String, errors: &mut Vec<String>| {
                if let Some((owner_prefix, face_suffix)) = surface.split_once(':') {
                    let owner_t = owner_prefix.trim();
                    let face_t = face_suffix.trim();
                    if !owner_t.is_empty() && !face_t.is_empty() {
                        match alias_table.resolve(owner_t, &pointer) {
                            Ok(canonical) => {
                                *surface = format!("{canonical}:{face_t}");
                            }
                            Err(err) if err.contains("ambiguous legacy object alias") => {
                                errors.push(err);
                            }
                            Err(_) => {}
                        }
                    }
                }
            };
            match &mut cloned {
                crate::ElectricBoundaryConditionIR::DirichletPotential { surface, .. }
                | crate::ElectricBoundaryConditionIR::Grounded { surface }
                | crate::ElectricBoundaryConditionIR::OpenCircuit { surface }
                | crate::ElectricBoundaryConditionIR::FloatingElectrode { surface, .. } => {
                    resolve_surface(surface, format!("electric_bcs[{index}].surface"), errors);
                }
                crate::ElectricBoundaryConditionIR::IdtVoltageDrive {
                    object_id,
                    surface,
                    ..
                } => {
                    match alias_table.resolve(
                        object_id,
                        &format!("electric_bcs[{index}].object_id"),
                    ) {
                        Ok(canonical) => *object_id = canonical.to_string(),
                        Err(err) if err.contains("ambiguous legacy object alias") => {
                            errors.push(err);
                            object_id.clear();
                        }
                        Err(_) => {}
                    }
                    resolve_surface(surface, format!("electric_bcs[{index}].surface"), errors);
                }
            }
            cloned
        })
        .collect();
    validate_v2_piezoelectric_components(
        &canonical_elasticity,
        &canonical_piezo,
        &canonical_electric_bcs,
        &known_v03_owners,
        errors,
    );
    if !canonical_piezo.is_empty()
        && problem.backend_policy.execution_precision != crate::ExecutionPrecision::Double
    {
        errors.push(
            "piezoelectric_requires_fp64_double: coupled piezoelectricity requires execution_precision='double' (FP64) across all FDM/FEM CPU/GPU lanes; single-precision (FP32) is rejected fail-closed"
                .to_string(),
        );
    }

    let has_mechanics_model = has_magnetoelastic
        || !problem.elasticity_modules.is_empty()
        || !problem.magnetoelastic_modules.is_empty();
    validate_study_mechanics_contract(&problem.study, has_mechanics_model, true, errors);
}

const VOIGT21_DIAGONAL_INDICES: [usize; 6] = [0, 6, 11, 15, 18, 20];
const SO3_TOLERANCE: f64 = 1e-12;

fn validate_stiffness_tensor(
    label: &str,
    stiffness: &crate::StiffnessTensorIR,
    errors: &mut Vec<String>,
) {
    match stiffness {
        crate::StiffnessTensorIR::Isotropic { lambda_pa, mu_pa } => {
            if !lambda_pa.is_finite() || !mu_pa.is_finite() {
                errors.push(format!("{label} must contain finite elastic moduli"));
                return;
            }
            if *mu_pa <= 0.0 || 3.0 * lambda_pa + 2.0 * mu_pa <= 0.0 {
                errors.push(format!(
                    "{label} isotropic moduli must satisfy mu_pa > 0 and 3*lambda_pa + 2*mu_pa > 0"
                ));
            }
        }
        crate::StiffnessTensorIR::Cubic {
            c11_pa,
            c12_pa,
            c44_pa,
        } => {
            if ![*c11_pa, *c12_pa, *c44_pa].iter().all(|v| v.is_finite()) {
                errors.push(format!("{label} must contain finite elastic moduli"));
                return;
            }
            if *c11_pa <= 0.0
                || *c44_pa <= 0.0
                || *c11_pa <= c12_pa.abs()
                || c11_pa + 2.0 * c12_pa <= 0.0
            {
                errors.push(format!(
                    "{label} cubic moduli must satisfy Born stability (c11 > |c12|, c11 + 2*c12 > 0, c44 > 0)"
                ));
            }
        }
        crate::StiffnessTensorIR::Hexagonal {
            c11_pa,
            c12_pa,
            c13_pa,
            c33_pa,
            c44_pa,
        } => {
            if ![*c11_pa, *c12_pa, *c13_pa, *c33_pa, *c44_pa]
                .iter()
                .all(|v| v.is_finite())
            {
                errors.push(format!("{label} must contain finite elastic moduli"));
                return;
            }
            if *c11_pa <= 0.0
                || *c33_pa <= 0.0
                || *c44_pa <= 0.0
                || *c11_pa <= c12_pa.abs()
                || (c11_pa + c12_pa) * c33_pa <= 2.0 * c13_pa * c13_pa
            {
                errors.push(format!(
                    "{label} hexagonal moduli must satisfy positive diagonal and Born stability inequalities"
                ));
            }
        }
        crate::StiffnessTensorIR::Trigonal3m {
            c11_pa,
            c12_pa,
            c13_pa,
            c14_pa,
            c33_pa,
            c44_pa,
        } => {
            if ![*c11_pa, *c12_pa, *c13_pa, *c14_pa, *c33_pa, *c44_pa]
                .iter()
                .all(|v| v.is_finite())
            {
                errors.push(format!("{label} must contain finite elastic moduli"));
                return;
            }
            if *c11_pa <= 0.0
                || *c33_pa <= 0.0
                || *c44_pa <= 0.0
                || *c11_pa <= c12_pa.abs()
                || (c11_pa + c12_pa) * c33_pa <= 2.0 * c13_pa * c13_pa
                || (c11_pa - c12_pa) * c44_pa <= 2.0 * c14_pa * c14_pa
            {
                errors.push(format!(
                    "{label} trigonal_3m moduli must satisfy positive diagonal and Born stability inequalities"
                ));
            }
        }
        crate::StiffnessTensorIR::Tetragonal4mmm {
            c11_pa,
            c12_pa,
            c13_pa,
            c33_pa,
            c44_pa,
            c66_pa,
        } => {
            if ![*c11_pa, *c12_pa, *c13_pa, *c33_pa, *c44_pa, *c66_pa]
                .iter()
                .all(|v| v.is_finite())
            {
                errors.push(format!("{label} must contain finite elastic moduli"));
                return;
            }
            if *c11_pa <= 0.0
                || *c33_pa <= 0.0
                || *c44_pa <= 0.0
                || *c66_pa <= 0.0
                || *c11_pa <= c12_pa.abs()
                || (c11_pa + c12_pa) * c33_pa <= 2.0 * c13_pa * c13_pa
            {
                errors.push(format!(
                    "{label} tetragonal_4mmm moduli must satisfy positive diagonal and Born stability inequalities"
                ));
            }
        }
        crate::StiffnessTensorIR::Orthorhombic {
            c11_pa,
            c12_pa,
            c13_pa,
            c22_pa,
            c23_pa,
            c33_pa,
            c44_pa,
            c55_pa,
            c66_pa,
        } => {
            if ![
                *c11_pa, *c12_pa, *c13_pa, *c22_pa, *c23_pa, *c33_pa, *c44_pa, *c55_pa, *c66_pa,
            ]
            .iter()
            .all(|v| v.is_finite())
            {
                errors.push(format!("{label} must contain finite elastic moduli"));
                return;
            }
            let minor2 = c11_pa * c22_pa - c12_pa * c12_pa;
            let det3 = c11_pa * (c22_pa * c33_pa - c23_pa * c23_pa)
                - c12_pa * (c12_pa * c33_pa - c23_pa * c13_pa)
                + c13_pa * (c12_pa * c23_pa - c22_pa * c13_pa);
            if *c11_pa <= 0.0
                || *c22_pa <= 0.0
                || *c33_pa <= 0.0
                || *c44_pa <= 0.0
                || *c55_pa <= 0.0
                || *c66_pa <= 0.0
                || minor2 <= 0.0
                || det3 <= 0.0
            {
                errors.push(format!(
                    "{label} orthorhombic moduli must be strictly positive definite"
                ));
            }
        }
        crate::StiffnessTensorIR::AnisotropicVoigt21 { upper_triangle_pa } => {
            if upper_triangle_pa.iter().any(|v| !v.is_finite()) {
                errors.push(format!("{label} must contain finite elastic moduli"));
                return;
            }
            if VOIGT21_DIAGONAL_INDICES
                .iter()
                .any(|&idx| upper_triangle_pa[idx] <= 0.0)
            {
                errors.push(format!(
                    "{label} anisotropic_voigt21 diagonal entries must be strictly positive"
                ));
                return;
            }
            let mut mat = [[0.0_f64; 6]; 6];
            let mut idx = 0usize;
            for r in 0..6 {
                for c in r..6 {
                    let v = upper_triangle_pa[idx];
                    mat[r][c] = v;
                    mat[c][r] = v;
                    idx += 1;
                }
            }
            let mut lower = [[0.0_f64; 6]; 6];
            let mut spd = true;
            for i in 0..6 {
                for j in 0..=i {
                    let mut sum = mat[i][j];
                    for k in 0..j {
                        sum -= lower[i][k] * lower[j][k];
                    }
                    if i == j {
                        if !sum.is_finite() || sum <= 0.0 {
                            spd = false;
                            break;
                        }
                        lower[i][j] = sum.sqrt();
                    } else {
                        lower[i][j] = sum / lower[j][j];
                    }
                }
                if !spd {
                    break;
                }
            }
            if !spd {
                errors.push(format!(
                    "{label} anisotropic_voigt21 stiffness matrix must be strictly positive definite"
                ));
            }
        }
    }
}

fn validate_crystal_rotation_so3(
    label: &str,
    rot: [[f64; 3]; 3],
    errors: &mut Vec<String>,
) {
    if rot.iter().flatten().any(|v| !v.is_finite()) {
        errors.push(format!("{label} must contain finite entries"));
        return;
    }
    for i in 0..3 {
        for j in 0..3 {
            let entry = rot[0][i] * rot[0][j] + rot[1][i] * rot[1][j] + rot[2][i] * rot[2][j];
            let expected = if i == j { 1.0 } else { 0.0 };
            if (entry - expected).abs() > SO3_TOLERANCE {
                errors.push(format!(
                    "{label} must be orthonormal within tolerance {SO3_TOLERANCE:e}"
                ));
                return;
            }
        }
    }
    let det = rot[0][0] * (rot[1][1] * rot[2][2] - rot[1][2] * rot[2][1])
        - rot[0][1] * (rot[1][0] * rot[2][2] - rot[1][2] * rot[2][0])
        + rot[0][2] * (rot[1][0] * rot[2][1] - rot[1][1] * rot[2][0]);
    if (det - 1.0).abs() > SO3_TOLERANCE {
        errors.push(format!(
            "{label} must have det(R) == +1 within tolerance {SO3_TOLERANCE:e}"
        ));
    }
}

fn sym_min_eigenvalue_6x6(mut a: [[f64; 6]; 6]) -> (f64, f64) {
    let mut frob_sq = 0.0_f64;
    for row in &a {
        for &v in row {
            frob_sq += v * v;
        }
    }
    let frob = frob_sq.sqrt();
    if frob == 0.0 {
        return (0.0, 0.0);
    }
    let eps = 1e-15 * frob;
    for _ in 0..100 {
        let mut max_off = 0.0_f64;
        for p in 0..6 {
            for q in (p + 1)..6 {
                let apq = a[p][q];
                let abs_apq = apq.abs();
                if abs_apq > max_off {
                    max_off = abs_apq;
                }
                if abs_apq <= eps {
                    continue;
                }
                let tau = (a[q][q] - a[p][p]) / (2.0 * apq);
                let t = if tau >= 0.0 {
                    1.0 / (tau + (1.0 + tau * tau).sqrt())
                } else {
                    -1.0 / (-tau + (1.0 + tau * tau).sqrt())
                };
                let c = 1.0 / (1.0 + t * t).sqrt();
                let s = t * c;
                a[p][p] -= t * apq;
                a[q][q] += t * apq;
                a[p][q] = 0.0;
                a[q][p] = 0.0;
                for k in 0..6 {
                    if k == p || k == q {
                        continue;
                    }
                    let akp = a[k][p];
                    let akq = a[k][q];
                    let vkp = c * akp - s * akq;
                    let vkq = s * akp + c * akq;
                    a[k][p] = vkp;
                    a[p][k] = vkp;
                    a[k][q] = vkq;
                    a[q][k] = vkq;
                }
            }
        }
        if max_off <= eps {
            break;
        }
    }
    let mut min_eig = a[0][0];
    for i in 1..6 {
        if a[i][i] < min_eig {
            min_eig = a[i][i];
        }
    }
    (min_eig, frob)
}

fn validate_voigt21_psd(label: &str, viscosity_voigt_pa_s: &[f64; 21], errors: &mut Vec<String>) {
    if viscosity_voigt_pa_s.iter().any(|v| !v.is_finite()) {
        errors.push(format!("{label}.viscosity_voigt_pa_s must be finite"));
        return;
    }
    if VOIGT21_DIAGONAL_INDICES
        .iter()
        .any(|&idx| viscosity_voigt_pa_s[idx] < 0.0)
    {
        errors.push(format!(
            "{label}.viscosity_voigt_pa_s diagonal entries must be >= 0"
        ));
        return;
    }
    let scale = viscosity_voigt_pa_s.iter().fold(0.0_f64, |max, v| max.max(v.abs()));
    if scale == 0.0 {
        return;
    }
    let mut mat = [[0.0_f64; 6]; 6];
    let mut idx = 0usize;
    for r in 0..6 {
        for c in r..6 {
            let v = viscosity_voigt_pa_s[idx] / scale;
            mat[r][c] = v;
            mat[c][r] = v;
            idx += 1;
        }
    }
    let (min_eig, frob) = sym_min_eigenvalue_6x6(mat);
    let relative_min = min_eig / frob;
    if relative_min < -1e-12 {
        errors.push(format!(
            "{label}.viscosity_voigt_pa_s 6x6 Voigt viscosity tensor must be positive semi-definite (lambda_min / Frobenius norm = {relative_min:.6e})"
        ));
    }
}

#[cfg(test)]
mod viscosity_passivity_tests {
    use super::validate_voigt21_psd;

    #[test]
    fn semidefinite_and_indefinite_tensors_at_each_scale() {
        for scale in [1.0e-300, 1.0e-14, 1.0, 1.0e300] {
            let mut eta = [0.0; 21];
            eta[0] = scale;
            eta[6] = scale;
            eta[1] = scale;
            let mut errors = Vec::new();
            validate_voigt21_psd("eta", &eta, &mut errors);
            assert!(errors.is_empty(), "singular PSD at {scale}: {errors:?}");
            eta[1] = 2.0 * scale;
            validate_voigt21_psd("eta", &eta, &mut errors);
            assert_eq!(errors.len(), 1, "negative eigenvalue at {scale}");
        }
    }
}

fn validate_mechanical_damping(
    label: &str,
    damping: &crate::MechanicalDampingIR,
    errors: &mut Vec<String>,
) {
    match damping {
        crate::MechanicalDampingIR::None => {}
        crate::MechanicalDampingIR::MassProportional { eta_m_per_s } => {
            if !eta_m_per_s.is_finite() || *eta_m_per_s < 0.0 {
                errors.push(format!("{label}.eta_m_per_s must be finite and >= 0"));
            }
        }
        crate::MechanicalDampingIR::KelvinVoigt {
            viscosity_voigt_pa_s,
        } => {
            validate_voigt21_psd(label, viscosity_voigt_pa_s, errors);
        }
        crate::MechanicalDampingIR::Rayleigh {
            alpha_r_per_s,
            beta_r_s,
        } => {
            if !alpha_r_per_s.is_finite()
                || *alpha_r_per_s < 0.0
                || !beta_r_s.is_finite()
                || *beta_r_s < 0.0
            {
                errors.push(format!(
                    "{label} rayleigh coefficients must be finite and >= 0"
                ));
            }
        }
        crate::MechanicalDampingIR::Combined {
            eta_m_per_s,
            viscosity_voigt_pa_s,
        } => {
            if !eta_m_per_s.is_finite() || *eta_m_per_s < 0.0 {
                errors.push(format!("{label}.eta_m_per_s must be finite and >= 0"));
            }
            validate_voigt21_psd(label, viscosity_voigt_pa_s, errors);
        }
    }
}

fn validate_mechanical_boundary_condition(
    label: &str,
    bc: &crate::MechanicalBoundaryConditionIR,
    errors: &mut Vec<String>,
) {
    match bc {
        crate::MechanicalBoundaryConditionIR::TractionFree { surface }
        | crate::MechanicalBoundaryConditionIR::Clamped { surface }
        | crate::MechanicalBoundaryConditionIR::RollerSymmetry { surface }
        | crate::MechanicalBoundaryConditionIR::LysmerKuhlemeyer { surface } => {
            if surface.trim().is_empty() {
                errors.push(format!("{label}.surface must not be empty"));
            }
        }
        crate::MechanicalBoundaryConditionIR::PrescribedDisplacement { surface, u } => {
            if surface.trim().is_empty() {
                errors.push(format!("{label}.surface must not be empty"));
            }
            if !vector3_is_finite(u) {
                errors.push(format!("{label}.u must contain finite values"));
            }
        }
        crate::MechanicalBoundaryConditionIR::PrescribedTraction { surface, t } => {
            if surface.trim().is_empty() {
                errors.push(format!("{label}.surface must not be empty"));
            }
            if !vector3_is_finite(t) {
                errors.push(format!("{label}.t must contain finite values"));
            }
        }
        crate::MechanicalBoundaryConditionIR::Periodic { pair_id } => {
            if pair_id.trim().is_empty() {
                errors.push(format!("{label}.pair_id must not be empty"));
            }
        }
        crate::MechanicalBoundaryConditionIR::AdeCfsPml {
            faces,
            width_m,
            target_reflection,
            f0_hz,
        } => {
            if faces.is_empty() || faces.iter().any(|face| face.trim().is_empty()) {
                errors.push(format!(
                    "{label}.faces must be non-empty and contain non-empty face names"
                ));
            }
            if !width_m.is_finite() || *width_m <= 0.0 {
                errors.push(format!("{label}.width_m must be finite and > 0"));
            }
            if !target_reflection.is_finite()
                || *target_reflection <= 0.0
                || *target_reflection >= 1.0
            {
                errors.push(format!(
                    "{label}.target_reflection must be finite and in (0, 1)"
                ));
            }
            if !f0_hz.is_finite() || *f0_hz <= 0.0 {
                errors.push(format!("{label}.f0_hz must be finite and > 0"));
            }
        }
    }
}

fn validate_acoustic_drive(
    label: &str,
    drive: &crate::AcousticDriveIR,
    errors: &mut Vec<String>,
) {
    match drive {
        crate::AcousticDriveIR::IdtSurfaceTraction {
            surface,
            center_m,
            direction,
            pitch_m,
            finger_pairs,
            metallization_ratio,
            aperture_m,
            traction_amplitude_pa,
            frequency_hz,
            phase_rad,
            envelope,
            ..
        } => {
            if surface.trim().is_empty() {
                errors.push(format!("{label}.surface must not be empty"));
            }
            if !vector3_is_finite(center_m) {
                errors.push(format!("{label}.center_m must contain finite values"));
            }
            if !vector3_is_finite(direction) || vector3_norm_sq(direction) <= 0.0 {
                errors.push(format!("{label}.direction must be finite and non-zero"));
            }
            if !pitch_m.is_finite() || *pitch_m <= 0.0 {
                errors.push(format!("{label}.pitch_m must be finite and > 0"));
            }
            if *finger_pairs < 1 {
                errors.push(format!("{label}.finger_pairs must be >= 1"));
            }
            if !metallization_ratio.is_finite()
                || *metallization_ratio <= 0.0
                || *metallization_ratio >= 1.0
            {
                errors.push(format!(
                    "{label}.metallization_ratio must be finite and in (0, 1)"
                ));
            }
            if !aperture_m.is_finite() || *aperture_m <= 0.0 {
                errors.push(format!("{label}.aperture_m must be finite and > 0"));
            }
            if !vector3_is_finite(traction_amplitude_pa) {
                errors.push(format!(
                    "{label}.traction_amplitude_pa must contain finite values"
                ));
            }
            if !frequency_hz.is_finite() || *frequency_hz < 0.0 {
                errors.push(format!("{label}.frequency_hz must be finite and >= 0"));
            }
            if !phase_rad.is_finite() {
                errors.push(format!("{label}.phase_rad must be finite"));
            }
            if let Some(envelope) = envelope {
                validate_time_envelope(&format!("{label}.envelope"), envelope, errors);
            }
        }
        crate::AcousticDriveIR::PicosecondLaserStrain {
            surface,
            sigma_peak_pa,
            absorption_depth_m,
            spot_radius_m,
            t0_s,
            tau_rise_s,
            tau_cool_s,
            ..
        } => {
            if surface.trim().is_empty() {
                errors.push(format!("{label}.surface must not be empty"));
            }
            if !sigma_peak_pa.is_finite() {
                errors.push(format!("{label}.sigma_peak_pa must be finite"));
            }
            if !absorption_depth_m.is_finite() || *absorption_depth_m <= 0.0 {
                errors.push(format!("{label}.absorption_depth_m must be finite and > 0"));
            }
            if let Some(radius) = spot_radius_m {
                if !radius.is_finite() || *radius <= 0.0 {
                    errors.push(format!(
                        "{label}.spot_radius_m must be finite and > 0 when provided"
                    ));
                }
            }
            if !t0_s.is_finite() {
                errors.push(format!("{label}.t0_s must be finite"));
            }
            if !tau_rise_s.is_finite() || *tau_rise_s <= 0.0 {
                errors.push(format!("{label}.tau_rise_s must be finite and > 0"));
            }
            if !tau_cool_s.is_finite() || *tau_cool_s <= 0.0 {
                errors.push(format!("{label}.tau_cool_s must be finite and > 0"));
            }
        }
        crate::AcousticDriveIR::HarmonicSurfaceTraction {
            surface,
            traction_phasor_pa,
            ..
        } => {
            if surface.trim().is_empty() {
                errors.push(format!("{label}.surface must not be empty"));
            }
            if traction_phasor_pa
                .iter()
                .flatten()
                .any(|value| !value.is_finite())
            {
                errors.push(format!(
                    "{label}.traction_phasor_pa must contain finite values"
                ));
            }
        }
    }
}

fn validate_equilibrium_mechanical_state(
    label: &str,
    state: &crate::EquilibriumMechanicalStateIR,
    errors: &mut Vec<String>,
) {
    if state.u0_tensor_id.trim().is_empty() {
        errors.push(format!("{label}.u0_tensor_id must not be empty"));
    }
    if state
        .eps0_tensor_id
        .as_deref()
        .is_some_and(|id| id.trim().is_empty())
    {
        errors.push(format!(
            "{label}.eps0_tensor_id must not be empty when provided"
        ));
    }
    if state.u0_sha256.as_ref().is_some_and(|pin| {
        pin.len() != 64 || !pin.bytes().all(|byte| byte.is_ascii_hexdigit())
    }) {
        errors.push(format!("{label}.u0_sha256 must contain 64 hexadecimal digits"));
    }
    if !state.elastic_residual_norm.is_finite() || state.elastic_residual_norm < 0.0 {
        errors.push(format!(
            "{label}.elastic_residual_norm must be finite and >= 0"
        ));
    }
}

pub fn validate_v2_mechanics_components<'a>(
    elasticity_modules: &[crate::ObjectElasticityModuleIR],
    magnetoelastic_modules: &[crate::ObjectMagnetoelasticModuleIR],
    acoustic_drives: &[crate::AcousticDriveIR],
    mechanical_bcs: &[crate::MechanicalBoundaryConditionIR],
    equilibrium_mechanical_state: Option<&crate::EquilibriumMechanicalStateIR>,
    known_object_ids: &BTreeSet<&'a str>,
    ferromagnet_object_ids: &BTreeSet<&'a str>,
    object_region_ids: &BTreeSet<(&'a str, &'a str)>,
    errors: &mut Vec<String>,
) {
    let mut elasticity_ids = BTreeSet::new();
    let mut elasticity_objects = BTreeSet::new();
    for (index, module) in elasticity_modules.iter().enumerate() {
        let label = format!("elasticity_modules[{index}]");
        if module.id.trim().is_empty() || !elasticity_ids.insert(module.id.as_str()) {
            errors.push(format!("{label}.id must be non-empty and unique"));
        }
        if module.object_id.trim().is_empty()
            || !known_object_ids.contains(module.object_id.as_str())
        {
            errors.push(format!(
                "{label} references missing object '{}'",
                module.object_id
            ));
        } else if !elasticity_objects.insert(module.object_id.as_str()) {
            errors.push(format!(
                "{label} duplicate elasticity module for object '{}'",
                module.object_id
            ));
        }
        if !module.density_kg_m3.is_finite() || module.density_kg_m3 <= 0.0 {
            errors.push(format!("{label}.density_kg_m3 must be finite and > 0"));
        }
        validate_stiffness_tensor(&format!("{label}.stiffness"), &module.stiffness, errors);
        if let Some(rot) = module.crystal_rotation_so3 {
            validate_crystal_rotation_so3(
                &format!("{label}.crystal_rotation_so3"),
                rot,
                errors,
            );
        }
        validate_mechanical_damping(&format!("{label}.damping"), &module.damping, errors);
        if let Some(layer) = &module.absorbing_boundary {
            let path = format!("{label}.absorbing_boundary");
            crate::validate_elastic_absorbing_boundary_layer(&path, layer, errors);
            let config = crate::AbsorbingBoundaryIR::Layers(crate::AbsorbingBoundaryLayersIR {
                layers: vec![layer.clone()],
            });
            let owner = module.object_id.as_str();
            for region_id in config.referenced_regions() {
                if !object_region_ids.contains(&(owner, region_id)) {
                    errors.push(format!(
                        "{path} references missing region '{region_id}' on '{owner}'"
                    ));
                }
            }
        }
    }

    let mut mel_ids = BTreeSet::new();
    let mut mel_objects = BTreeSet::new();
    for (index, module) in magnetoelastic_modules.iter().enumerate() {
        let label = format!("magnetoelastic_modules[{index}]");
        if module.id.trim().is_empty() || !mel_ids.insert(module.id.as_str()) {
            errors.push(format!("{label}.id must be non-empty and unique"));
        }
        if module.object_id.trim().is_empty()
            || !known_object_ids.contains(module.object_id.as_str())
        {
            errors.push(format!(
                "{label} references missing object '{}'",
                module.object_id
            ));
        } else {
            if !ferromagnet_object_ids.contains(module.object_id.as_str()) {
                errors.push(format!(
                    "{label} targets non-magnetic object '{}'; magnetoelastic coupling requires a ferromagnet",
                    module.object_id
                ));
            }
            if !mel_objects.insert(module.object_id.as_str()) {
                errors.push(format!(
                    "{label} duplicate magnetoelastic module for object '{}'",
                    module.object_id
                ));
            }
        }
        match &module.law {
            crate::MagnetostrictionLawIR::Cubic { b1, b2, .. } => {
                if !b1.is_finite() || !b2.is_finite() {
                    errors.push(format!("{label}.law cubic constants must be finite"));
                }
            }
            crate::MagnetostrictionLawIR::Isotropic { lambda_s, .. } => {
                if !lambda_s.is_finite() {
                    errors.push(format!("{label}.law.lambda_s must be finite"));
                }
            }
            crate::MagnetostrictionLawIR::Hexagonal {
                b1_pa,
                b2_pa,
                b3_pa,
                b4_pa,
                ..
            } => {
                if ![*b1_pa, *b2_pa, *b3_pa, *b4_pa]
                    .iter()
                    .all(|v| v.is_finite())
                {
                    errors.push(format!("{label}.law hexagonal constants must be finite"));
                }
            }
        }
    }

    let mut drive_ids = BTreeSet::new();
    for (index, drive) in acoustic_drives.iter().enumerate() {
        let label = format!("acoustic_drives[{index}]");
        let drive_id = drive.drive_id();
        let object_id = drive.object_id();
        if drive_id.trim().is_empty() || !drive_ids.insert(drive_id) {
            errors.push(format!("{label}.drive_id must be non-empty and unique"));
        }
        if object_id.trim().is_empty() || !known_object_ids.contains(object_id) {
            errors.push(format!("{label} references missing object '{object_id}'"));
        }
        validate_acoustic_drive(&label, drive, errors);
    }

    let has_v2_elasticity = !elasticity_modules.is_empty();
    let validate_surface_ref = |pointer: &str,
                                raw_surface: &str,
                                errors: &mut Vec<String>|
     -> Option<(Option<String>, crate::MechanicalFaceSelector)> {
        if raw_surface.trim().is_empty() {
            return None;
        }
        match crate::parse_mechanical_surface_spec(raw_surface) {
            Err(err) => {
                errors.push(format!("{pointer}: {err}"));
                None
            }
            Ok((owner_opt, selector)) => {
                if let Some(owner) = owner_opt {
                    if !known_object_ids.contains(owner) {
                        errors.push(format!(
                            "unassigned_mechanical_bc_owner: {pointer} references unknown object '{owner}'"
                        ));
                        return None;
                    }
                    if has_v2_elasticity && !elasticity_objects.contains(owner) {
                        errors.push(format!(
                            "unassigned_mechanical_bc_owner: {pointer} references object '{owner}' which has no elasticity module"
                        ));
                        return None;
                    }
                }
                Some((owner_opt.map(str::to_string), selector))
            }
        }
    };

    const DIRICHLET_COMP_NAMES: [&str; 3] = ["x", "y", "z"];
    const FACE_NAMES: [&str; 6] = ["x-", "x+", "y-", "y+", "z-", "z+"];
    let mut seen_periodic_pairs: BTreeSet<String> = BTreeSet::new();
    let mut scoped_dirichlet: BTreeMap<(Option<String>, usize), [Option<(f64, usize)>; 3]> =
        BTreeMap::new();
    let mut reported_dirichlet_conflicts: BTreeSet<(usize, usize, usize)> = BTreeSet::new();

    for (index, bc) in mechanical_bcs.iter().enumerate() {
        let label = format!("mechanical_bcs[{index}]");
        validate_mechanical_boundary_condition(&label, bc, errors);

        match bc {
            crate::MechanicalBoundaryConditionIR::TractionFree { surface }
            | crate::MechanicalBoundaryConditionIR::PrescribedTraction { surface, .. }
            | crate::MechanicalBoundaryConditionIR::LysmerKuhlemeyer { surface } => {
                let _ = validate_surface_ref(&format!("{label}.surface"), surface, errors);
            }
            crate::MechanicalBoundaryConditionIR::Clamped { surface } => {
                if let Some((owner_opt, selector)) =
                    validate_surface_ref(&format!("{label}.surface"), surface, errors)
                {
                    for f in 0..6 {
                        if !selector.faces[f] {
                            continue;
                        }
                        let slot = scoped_dirichlet
                            .entry((owner_opt.clone(), f))
                            .or_insert([None; 3]);
                        for comp in 0..3 {
                            if let Some((prev_val, prev_idx)) = slot[comp] {
                                let tol = 1e-12 * prev_val.abs() + 1e-24;
                                if prev_val.abs() > tol
                                    && reported_dirichlet_conflicts.insert((prev_idx, index, comp))
                                {
                                    let scope = owner_opt
                                        .as_deref()
                                        .map_or_else(
                                            || FACE_NAMES[f].to_string(),
                                            |o| format!("{o}:{}", FACE_NAMES[f]),
                                        );
                                    errors.push(format!(
                                        "conflicting_mechanical_dirichlet_bc: mechanical_bcs[{prev_idx}] and mechanical_bcs[{index}] assign conflicting displacement component u_{} ({prev_val:.6e} m vs 0.000000e0 m) on surface '{scope}'",
                                        DIRICHLET_COMP_NAMES[comp]
                                    ));
                                }
                            } else {
                                slot[comp] = Some((0.0, index));
                            }
                        }
                    }
                }
            }
            crate::MechanicalBoundaryConditionIR::PrescribedDisplacement { surface, u } => {
                if let Some((owner_opt, selector)) =
                    validate_surface_ref(&format!("{label}.surface"), surface, errors)
                {
                    if vector3_is_finite(u) {
                        for f in 0..6 {
                            if !selector.faces[f] {
                                continue;
                            }
                            let slot = scoped_dirichlet
                                .entry((owner_opt.clone(), f))
                                .or_insert([None; 3]);
                            for comp in 0..3 {
                                let val = u[comp];
                                if let Some((prev_val, prev_idx)) = slot[comp] {
                                    let tol = 1e-12 * val.abs().max(prev_val.abs()) + 1e-24;
                                    if (val - prev_val).abs() > tol
                                        && reported_dirichlet_conflicts
                                            .insert((prev_idx, index, comp))
                                    {
                                        let scope = owner_opt.as_deref().map_or_else(
                                            || FACE_NAMES[f].to_string(),
                                            |o| format!("{o}:{}", FACE_NAMES[f]),
                                        );
                                        errors.push(format!(
                                            "conflicting_mechanical_dirichlet_bc: mechanical_bcs[{prev_idx}] and mechanical_bcs[{index}] assign conflicting displacement component u_{} ({prev_val:.6e} m vs {val:.6e} m) on surface '{scope}'",
                                            DIRICHLET_COMP_NAMES[comp]
                                        ));
                                    }
                                } else {
                                    slot[comp] = Some((val, index));
                                }
                            }
                        }
                    }
                }
            }
            crate::MechanicalBoundaryConditionIR::RollerSymmetry { surface } => {
                if let Some((owner_opt, selector)) =
                    validate_surface_ref(&format!("{label}.surface"), surface, errors)
                {
                    for f in 0..6 {
                        if !selector.faces[f] {
                            continue;
                        }
                        let comp = f / 2;
                        let slot = scoped_dirichlet
                            .entry((owner_opt.clone(), f))
                            .or_insert([None; 3]);
                        if let Some((prev_val, prev_idx)) = slot[comp] {
                            let tol = 1e-12 * prev_val.abs() + 1e-24;
                            if prev_val.abs() > tol
                                && reported_dirichlet_conflicts.insert((prev_idx, index, comp))
                            {
                                let scope = owner_opt.as_deref().map_or_else(
                                    || FACE_NAMES[f].to_string(),
                                    |o| format!("{o}:{}", FACE_NAMES[f]),
                                );
                                errors.push(format!(
                                    "conflicting_mechanical_dirichlet_bc: mechanical_bcs[{prev_idx}] and mechanical_bcs[{index}] assign conflicting displacement component u_{} ({prev_val:.6e} m vs 0.000000e0 m) on surface '{scope}'",
                                    DIRICHLET_COMP_NAMES[comp]
                                ));
                            }
                        } else {
                            slot[comp] = Some((0.0, index));
                        }
                    }
                }
            }
            crate::MechanicalBoundaryConditionIR::Periodic { pair_id } => {
                let trimmed = pair_id.trim();
                if !trimmed.is_empty() && !seen_periodic_pairs.insert(trimmed.to_string()) {
                    errors.push(format!(
                        "duplicate_mechanical_periodic_pair: {label}.pair_id '{trimmed}' is specified more than once"
                    ));
                }
            }
            crate::MechanicalBoundaryConditionIR::AdeCfsPml { faces, .. } => {
                for (fidx, face) in faces.iter().enumerate() {
                    let _ = validate_surface_ref(
                        &format!("{label}.faces[{fidx}]"),
                        face,
                        errors,
                    );
                }
            }
        }
    }

    if let Some(state) = equilibrium_mechanical_state {
        validate_equilibrium_mechanical_state("equilibrium_mechanical_state", state, errors);
    }
}

/// Shared v2.2 mechanics validation across ProblemIR v0.3, ProblemIRV04, and SceneDocument:
/// - Finite-strain Green-Lagrange constitutive compatibility (`neo_hookean` requires `green_lagrange`
///   and `isotropic` stiffness),
/// - Compliant Schoenberg linear-slip interfaces (`K_n, K_t1, K_t2 > 0`, `D_n, D_t1, D_t2 >= 0`,
///   distinct known elastic objects, unique IDs and object pairs, valid optional normal/tangent triad).
pub fn validate_v22_mechanics_extensions<'a>(
    elasticity_modules: &[crate::ObjectElasticityModuleIR],
    mechanical_interfaces: &[crate::MechanicalInterfaceIR],
    known_object_ids: &BTreeSet<&'a str>,
    errors: &mut Vec<String>,
) {
    let elasticity_objects: BTreeSet<&str> = elasticity_modules
        .iter()
        .map(|m| m.object_id.as_str())
        .collect();
    let has_v2_elasticity = !elasticity_modules.is_empty();

    for (index, module) in elasticity_modules.iter().enumerate() {
        let label = format!("elasticity_modules[{index}]");
        if module.constitutive_model == crate::FiniteStrainConstitutiveModelIR::NeoHookean {
            if module.kinematics != crate::ElasticKinematicsIR::GreenLagrange {
                errors.push(format!(
                    "neo_hookean_requires_green_lagrange_kinematics: {label}.constitutive_model='neo_hookean' requires kinematics='green_lagrange'"
                ));
            }
            if !matches!(module.stiffness, crate::StiffnessTensorIR::Isotropic { .. }) {
                errors.push(format!(
                    "neo_hookean_requires_isotropic_stiffness: {label}.constitutive_model='neo_hookean' requires isotropic stiffness tensor"
                ));
            }
        }
    }

    let mut seen_interface_ids: BTreeSet<&str> = BTreeSet::new();
    let mut seen_object_pairs: BTreeSet<(&str, &str)> = BTreeSet::new();
    for (index, iface) in mechanical_interfaces.iter().enumerate() {
        let label = format!("mechanical_interfaces[{index}]");
        match iface {
            crate::MechanicalInterfaceIR::SchoenbergLinearSlip {
                id,
                object_a,
                object_b,
                k_n_pa_per_m,
                k_t1_pa_per_m,
                k_t2_pa_per_m,
                d_n_pa_s_per_m,
                d_t1_pa_s_per_m,
                d_t2_pa_s_per_m,
                normal,
                tangent_axis,
            } => {
                if id.trim().is_empty() || !seen_interface_ids.insert(id.as_str()) {
                    errors.push(format!("{label}.id must be non-empty and unique"));
                }
                for (field, owner) in [("object_a", object_a.as_str()), ("object_b", object_b.as_str())] {
                    if owner.trim().is_empty() || !known_object_ids.contains(owner) {
                        errors.push(format!(
                            "unassigned_mechanical_interface_owner: {label}.{field} references unknown object '{owner}'"
                        ));
                    } else if has_v2_elasticity && !elasticity_objects.contains(owner) {
                        errors.push(format!(
                            "unassigned_mechanical_interface_owner: {label}.{field} references object '{owner}' which has no elasticity module"
                        ));
                    }
                }
                if !object_a.trim().is_empty() && object_a == object_b {
                    errors.push(format!(
                        "invalid_schoenberg_interface_self_pair: {label} requires distinct object_a and object_b (got '{object_a}')"
                    ));
                } else if !object_a.trim().is_empty() && !object_b.trim().is_empty() {
                    let pair = if object_a <= object_b {
                        (object_a.as_str(), object_b.as_str())
                    } else {
                        (object_b.as_str(), object_a.as_str())
                    };
                    if !seen_object_pairs.insert(pair) {
                        errors.push(format!(
                            "duplicate_schoenberg_interface_pair: {label} duplicates compliant interface between '{}' and '{}'",
                            pair.0, pair.1
                        ));
                    }
                }
                for (field, val) in [
                    ("k_n_pa_per_m", *k_n_pa_per_m),
                    ("k_t1_pa_per_m", *k_t1_pa_per_m),
                    ("k_t2_pa_per_m", *k_t2_pa_per_m),
                ] {
                    if !val.is_finite() || val <= 0.0 {
                        errors.push(format!(
                            "invalid_schoenberg_interface_stiffness: {label}.{field} must be finite and strictly > 0 [N/m^3] (got {val:e})"
                        ));
                    }
                }
                for (field, val) in [
                    ("d_n_pa_s_per_m", *d_n_pa_s_per_m),
                    ("d_t1_pa_s_per_m", *d_t1_pa_s_per_m),
                    ("d_t2_pa_s_per_m", *d_t2_pa_s_per_m),
                ] {
                    if !val.is_finite() || val < 0.0 {
                        errors.push(format!(
                            "invalid_schoenberg_interface_damping: {label}.{field} must be finite and >= 0 [Pa*s/m] (got {val:e})"
                        ));
                    }
                }
                let mut norm_n: Option<[f64; 3]> = None;
                if let Some(n) = normal {
                    let n_norm = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                    if !vector3_is_finite(n) || !n_norm.is_finite() || n_norm <= 1.0e-12 {
                        errors.push(format!(
                            "invalid_schoenberg_interface_normal: {label}.normal must be a finite non-zero 3D vector"
                        ));
                    } else {
                        norm_n = Some([n[0] / n_norm, n[1] / n_norm, n[2] / n_norm]);
                    }
                }
                if let Some(t) = tangent_axis {
                    let t_norm = (t[0] * t[0] + t[1] * t[1] + t[2] * t[2]).sqrt();
                    if !vector3_is_finite(t) || !t_norm.is_finite() || t_norm <= 1.0e-12 {
                        errors.push(format!(
                            "invalid_schoenberg_interface_tangent: {label}.tangent_axis must be a finite non-zero 3D vector"
                        ));
                    } else if let Some(n) = norm_n {
                        let th = [t[0] / t_norm, t[1] / t_norm, t[2] / t_norm];
                        let cross = [
                            n[1] * th[2] - n[2] * th[1],
                            n[2] * th[0] - n[0] * th[2],
                            n[0] * th[1] - n[1] * th[0],
                        ];
                        let c_norm =
                            (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
                        if c_norm <= 1.0e-9 {
                            errors.push(format!(
                                "invalid_schoenberg_interface_tangent: {label}.tangent_axis must not be collinear with normal"
                            ));
                        }
                    }
                }
            }
        }
    }
}

fn validate_permittivity_3x3_spd(label: &str, eps_upper: &[f64; 6], errors: &mut Vec<String>) {
    if !eps_upper.iter().all(|v| v.is_finite()) {
        errors.push(format!("{label} must contain 6 finite permittivity entries"));
        return;
    }
    let e11 = eps_upper[0];
    let e12 = eps_upper[1];
    let e13 = eps_upper[2];
    let e22 = eps_upper[3];
    let e23 = eps_upper[4];
    let e33 = eps_upper[5];
    let m1 = e11;
    let m2 = e11 * e22 - e12 * e12;
    let m3 = e11 * (e22 * e33 - e23 * e23) - e12 * (e12 * e33 - e23 * e13)
        + e13 * (e12 * e23 - e22 * e13);
    if !(m1 > 0.0 && m2 > 0.0 && m3 > 0.0) {
        errors.push(format!(
            "invalid_piezoelectric_permittivity_not_spd: {label} clamped permittivity tensor epsilon^S must be symmetric strictly positive definite (Sylvester minors m1={m1:.3e}, m2={m2:.3e}, m3={m3:.3e})"
        ));
    }
}

pub fn validate_v2_piezoelectric_components<'a>(
    elasticity_modules: &[crate::ObjectElasticityModuleIR],
    piezoelectric_modules: &[crate::ObjectPiezoelectricModuleIR],
    electric_bcs: &[crate::ElectricBoundaryConditionIR],
    known_object_ids: &BTreeSet<&'a str>,
    errors: &mut Vec<String>,
) {
    let elasticity_by_object: BTreeMap<&str, &crate::ObjectElasticityModuleIR> = elasticity_modules
        .iter()
        .map(|m| (m.object_id.as_str(), m))
        .collect();

    let mut piezo_ids = BTreeSet::new();
    let mut piezo_objects = BTreeSet::new();
    for (index, module) in piezoelectric_modules.iter().enumerate() {
        let label = format!("piezoelectric_modules[{index}]");
        if module.id.trim().is_empty() || !piezo_ids.insert(module.id.as_str()) {
            errors.push(format!("{label}.id must be non-empty and unique"));
        }
        if module.object_id.trim().is_empty()
            || !known_object_ids.contains(module.object_id.as_str())
        {
            errors.push(format!(
                "{label} references missing object '{}'",
                module.object_id
            ));
        } else {
            if !elasticity_by_object.contains_key(module.object_id.as_str()) {
                errors.push(format!(
                    "piezoelectric_requires_object_elasticity: {label} targets object '{}' which has no elasticity module",
                    module.object_id
                ));
            }
            if !piezo_objects.insert(module.object_id.as_str()) {
                errors.push(format!(
                    "{label} duplicate piezoelectric module for object '{}'",
                    module.object_id
                ));
            }
        }
        if !module
            .e_voigt_c_per_m2
            .iter()
            .flatten()
            .all(|v| v.is_finite())
        {
            errors.push(format!(
                "{label}.e_voigt_c_per_m2 must contain 3x6 finite values [C/m^2]"
            ));
        }
        validate_permittivity_3x3_spd(
            &format!("{label}.epsilon_s_upper_f_per_m"),
            &module.epsilon_s_upper_f_per_m,
            errors,
        );
        if !module.free_charge_density_c_per_m3.is_finite() {
            errors.push(format!(
                "{label}.free_charge_density_c_per_m3 must be finite"
            ));
        }
        if let Some(rot) = module.crystal_rotation_so3 {
            validate_crystal_rotation_so3(
                &format!("{label}.crystal_rotation_so3"),
                rot,
                errors,
            );
            if let Some(el_rot) = elasticity_by_object
                .get(module.object_id.as_str())
                .and_then(|el| el.crystal_rotation_so3)
            {
                let max_diff = (0..3)
                    .flat_map(|r| (0..3).map(move |c| (rot[r][c] - el_rot[r][c]).abs()))
                    .fold(0.0_f64, f64::max);
                if max_diff > SO3_TOLERANCE {
                    errors.push(format!(
                        "conflicting_piezoelectric_crystal_rotation: {label}.crystal_rotation_so3 differs from object '{}' elasticity crystal_rotation_so3 (max diff {max_diff:.3e})",
                        module.object_id
                    ));
                }
            }
        }
    }

    if !electric_bcs.is_empty() && piezoelectric_modules.is_empty() {
        errors.push(
            "electric_bc_requires_piezoelectric_module: electric_bcs require at least one ObjectPiezoelectricModuleIR"
                .to_string(),
        );
        return;
    }

    const FACE_NAMES: [&str; 6] = ["x-", "x+", "y-", "y+", "z-", "z+"];
    let mut electrode_ids: BTreeSet<&str> = BTreeSet::new();
    let mut idt_drive_ids: BTreeSet<&str> = BTreeSet::new();
    let mut scoped_dirichlet: BTreeMap<(Option<String>, usize), (f64, usize)> = BTreeMap::new();

    let validate_elec_surface = |pointer: &str,
                                 raw_surface: &str,
                                 errors: &mut Vec<String>|
     -> Option<(Option<String>, crate::MechanicalFaceSelector)> {
        if raw_surface.trim().is_empty() {
            errors.push(format!("{pointer} must not be empty"));
            return None;
        }
        match crate::parse_mechanical_surface_spec(raw_surface) {
            Err(err) => {
                errors.push(format!("{pointer}: {err}"));
                None
            }
            Ok((owner_opt, selector)) => {
                if let Some(owner) = owner_opt {
                    if !known_object_ids.contains(owner) {
                        errors.push(format!(
                            "unassigned_electric_bc_owner: {pointer} references unknown object '{owner}'"
                        ));
                        return None;
                    }
                    if !piezo_objects.contains(owner) {
                        errors.push(format!(
                            "unassigned_electric_bc_owner: {pointer} references object '{owner}' which has no piezoelectric module"
                        ));
                        return None;
                    }
                }
                Some((owner_opt.map(str::to_string), selector))
            }
        }
    };

    for (index, bc) in electric_bcs.iter().enumerate() {
        let label = format!("electric_bcs[{index}]");
        match bc {
            crate::ElectricBoundaryConditionIR::DirichletPotential {
                surface,
                voltage_v,
                voltage_phasor_v,
                envelope,
            } => {
                if !voltage_v.is_finite() {
                    errors.push(format!("{label}.voltage_v must be finite"));
                }
                if let Some(phasor) = voltage_phasor_v {
                    if !phasor[0].is_finite() || !phasor[1].is_finite() {
                        errors.push(format!(
                            "{label}.voltage_phasor_v must contain finite [re, im]"
                        ));
                    }
                }
                if let Some(env) = envelope {
                    validate_time_envelope(&format!("{label}.envelope"), env, errors);
                }
                if let Some((owner_opt, selector)) =
                    validate_elec_surface(&format!("{label}.surface"), surface, errors)
                {
                    if voltage_v.is_finite() && envelope.is_none() && voltage_phasor_v.is_none() {
                        for f in 0..6 {
                            if !selector.faces[f] {
                                continue;
                            }
                            if let Some(&(prev_v, prev_idx)) =
                                scoped_dirichlet.get(&(owner_opt.clone(), f))
                            {
                                let tol = 1e-12 * voltage_v.abs().max(prev_v.abs()) + 1e-24;
                                if (voltage_v - prev_v).abs() > tol {
                                    let scope = owner_opt.as_deref().map_or_else(
                                        || FACE_NAMES[f].to_string(),
                                        |o| format!("{o}:{}", FACE_NAMES[f]),
                                    );
                                    errors.push(format!(
                                        "conflicting_electric_dirichlet_bc: electric_bcs[{prev_idx}] and electric_bcs[{index}] assign conflicting potentials ({prev_v:.6e} V vs {voltage_v:.6e} V) on surface '{scope}'"
                                    ));
                                }
                            } else {
                                scoped_dirichlet.insert((owner_opt.clone(), f), (*voltage_v, index));
                            }
                        }
                    }
                }
            }
            crate::ElectricBoundaryConditionIR::Grounded { surface } => {
                if let Some((owner_opt, selector)) =
                    validate_elec_surface(&format!("{label}.surface"), surface, errors)
                {
                    for f in 0..6 {
                        if !selector.faces[f] {
                            continue;
                        }
                        if let Some(&(prev_v, prev_idx)) =
                            scoped_dirichlet.get(&(owner_opt.clone(), f))
                        {
                            let tol = 1e-12 * prev_v.abs() + 1e-24;
                            if prev_v.abs() > tol {
                                let scope = owner_opt.as_deref().map_or_else(
                                    || FACE_NAMES[f].to_string(),
                                    |o| format!("{o}:{}", FACE_NAMES[f]),
                                );
                                errors.push(format!(
                                    "conflicting_electric_dirichlet_bc: electric_bcs[{prev_idx}] and electric_bcs[{index}] assign conflicting potentials ({prev_v:.6e} V vs 0.000000e0 V) on surface '{scope}'"
                                ));
                            }
                        } else {
                            scoped_dirichlet.insert((owner_opt.clone(), f), (0.0, index));
                        }
                    }
                }
            }
            crate::ElectricBoundaryConditionIR::OpenCircuit { surface } => {
                let _ = validate_elec_surface(&format!("{label}.surface"), surface, errors);
            }
            crate::ElectricBoundaryConditionIR::FloatingElectrode {
                electrode_id,
                surface,
                total_charge_c,
            } => {
                if electrode_id.trim().is_empty() || !electrode_ids.insert(electrode_id.as_str()) {
                    errors.push(format!(
                        "{label}.electrode_id must be non-empty and unique"
                    ));
                }
                if !total_charge_c.is_finite() {
                    errors.push(format!("{label}.total_charge_c must be finite"));
                }
                let _ = validate_elec_surface(&format!("{label}.surface"), surface, errors);
            }
            crate::ElectricBoundaryConditionIR::IdtVoltageDrive {
                drive_id,
                object_id,
                surface,
                center_m,
                direction,
                pitch_m,
                finger_pairs,
                metallization_ratio,
                aperture_m,
                voltage_amplitude_v,
                voltage_phasor_v,
                frequency_hz,
                phase_rad,
                envelope,
                ..
            } => {
                if drive_id.trim().is_empty() || !idt_drive_ids.insert(drive_id.as_str()) {
                    errors.push(format!("{label}.drive_id must be non-empty and unique"));
                }
                if object_id.trim().is_empty() || !known_object_ids.contains(object_id.as_str()) {
                    errors.push(format!(
                        "{label} references missing object '{object_id}'"
                    ));
                } else if !piezo_objects.contains(object_id.as_str()) {
                    errors.push(format!(
                        "idt_voltage_drive_requires_piezoelectric_object: {label} targets object '{object_id}' which has no piezoelectric module"
                    ));
                }
                let _ = validate_elec_surface(&format!("{label}.surface"), surface, errors);
                if !vector3_is_finite(center_m) {
                    errors.push(format!("{label}.center_m must contain finite values"));
                }
                if !vector3_is_finite(direction) || vector3_norm_sq(direction) <= 0.0 {
                    errors.push(format!("{label}.direction must be finite and non-zero"));
                }
                if !pitch_m.is_finite() || *pitch_m <= 0.0 {
                    errors.push(format!("{label}.pitch_m must be finite and > 0"));
                }
                if *finger_pairs < 1 {
                    errors.push(format!("{label}.finger_pairs must be >= 1"));
                }
                if !metallization_ratio.is_finite()
                    || *metallization_ratio <= 0.0
                    || *metallization_ratio >= 1.0
                {
                    errors.push(format!(
                        "{label}.metallization_ratio must be finite and in (0, 1)"
                    ));
                }
                if !aperture_m.is_finite() || *aperture_m <= 0.0 {
                    errors.push(format!("{label}.aperture_m must be finite and > 0"));
                }
                if !voltage_amplitude_v.is_finite() {
                    errors.push(format!("{label}.voltage_amplitude_v must be finite"));
                }
                if let Some(phasor) = voltage_phasor_v {
                    if !phasor[0].is_finite() || !phasor[1].is_finite() {
                        errors.push(format!(
                            "{label}.voltage_phasor_v must contain finite [re, im]"
                        ));
                    }
                }
                if !frequency_hz.is_finite() || *frequency_hz < 0.0 {
                    errors.push(format!("{label}.frequency_hz must be finite and >= 0"));
                }
                if !phase_rad.is_finite() {
                    errors.push(format!("{label}.phase_rad must be finite"));
                }
                if let Some(env) = envelope {
                    validate_time_envelope(&format!("{label}.envelope"), env, errors);
                }
            }
        }
    }
}

pub(crate) fn validate_study_mechanics_contract(
    study: &StudyIR,
    has_mechanics_model: bool,
    check_study_conflict: bool,
    errors: &mut Vec<String>,
) {
    if check_study_conflict && study.has_conflicting_mechanics() {
        errors.push(
            "study.mechanics conflicts with study.dynamics.mechanics; specify identical mechanics or omit one"
                .to_string(),
        );
    }
    let mechanics = study.mechanics();
    if matches!(mechanics, Some(MechanicsIR::Disabled)) && matches!(study,
        StudyIR::Eigenmodes { include_mechanics: true, .. } | StudyIR::FrequencyResponse { include_mechanics: true, .. }) {
        errors.push("include_mechanics=true conflicts with explicitly disabled dynamics.mechanics".into());
    }
    if !matches!(mechanics, None | Some(MechanicsIR::Disabled)) && !has_mechanics_model {
        errors.push(
            "llg.mechanics requires a Magnetoelastic energy term or elasticity_modules / magnetoelastic_modules"
                .to_string(),
        );
    }
    match mechanics {
        Some(MechanicsIR::QuasistaticElasticity {
            max_picard_iterations,
            picard_tolerance,
        }) => {
            if *max_picard_iterations == 0 {
                errors.push(
                    "llg.mechanics.max_picard_iterations must be > 0 for quasistatic_elasticity"
                        .to_string(),
                );
            }
            if !picard_tolerance.is_finite() || *picard_tolerance <= 0.0 {
                errors.push(
                    "llg.mechanics.picard_tolerance must be finite and > 0 for quasistatic_elasticity"
                        .to_string(),
                );
            }
        }
        Some(MechanicsIR::Elastodynamics { mechanical_dt }) => {
            if mechanical_dt.is_some_and(|value| !value.is_finite() || value <= 0.0) {
                errors.push(
                    "llg.mechanics.mechanical_dt must be finite and > 0 when provided".to_string(),
                );
            }
        }
        Some(MechanicsIR::PrescribedStrain | MechanicsIR::Disabled) | None => {}
    }
    if let StudyIR::FrequencyResponse { excitation, .. } = study {
        if let Some(profile) = &excitation.spatial_profile {
            errors.extend(profile.validation_errors("study.excitation.spatial_profile"));
        }
    }
    if let StudyIR::Eigenmodes {
        equilibrium_mechanics: Some(state),
        ..
    }
    | StudyIR::FrequencyResponse {
        equilibrium_mechanics: Some(state),
        ..
    } = study
    {
        validate_equilibrium_mechanical_state("study.equilibrium_mechanics", state, errors);
    }
}

pub(crate) fn validate_unique_names<'a>(
    names: impl Iterator<Item = &'a str>,
    label: &str,
    errors: &mut Vec<String>,
) {
    let mut seen = BTreeSet::new();
    let mut duplicates = BTreeSet::new();
    for name in names {
        if !seen.insert(name) {
            duplicates.insert(name.to_string());
        }
    }
    if !duplicates.is_empty() {
        errors.push(format!(
            "{} must have unique names: {}",
            label,
            duplicates.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }
}

pub(crate) fn is_supported_llg_integrator(integrator: &str) -> bool {
    matches!(
        integrator,
        "heun" | "rk4" | "rk23" | "rk45" | "abm3" | "coupled_imex_ark2" | "auto"
    )
}

pub(crate) fn validate_runtime_selection(
    problem: &crate::ProblemIR,
    require_qualified_execution: bool,
    errors: &mut Vec<String>,
) {
    let mut managed_override_device: Option<&str> = None;
    if let Some(value) = problem
        .problem_meta
        .runtime_metadata
        .get("runtime_device_override")
    {
        let Some(override_value) = value.as_object() else {
            errors.push("runtime_metadata.runtime_device_override must be an object".to_string());
            return;
        };
        let override_device = override_value.get("device").and_then(|value| value.as_str());
        if !override_device.is_some_and(|device| matches!(device, "cpu" | "gpu")) {
            errors.push(
                "runtime_metadata.runtime_device_override.device must be 'cpu' or 'gpu'"
                    .to_string(),
            );
        }
        let override_source = override_value.get("source").and_then(|value| value.as_str());
        if override_source != Some("managed_launcher") {
            errors.push(
                "runtime_metadata.runtime_device_override.source must be 'managed_launcher'"
                    .to_string(),
            );
        }
        if override_source == Some("managed_launcher")
            && override_device.is_some_and(|device| matches!(device, "cpu" | "gpu"))
        {
            managed_override_device = override_device;
        }
        if let Some(fallback_reason) = override_value.get("fallback_reason") {
            if !fallback_reason
                .as_str()
                .is_some_and(|reason| !reason.trim().is_empty())
            {
                errors.push(
                    "runtime_metadata.runtime_device_override.fallback_reason must be a non-empty string when provided"
                        .to_string(),
                );
            }
            if override_value
                .get("device")
                .and_then(|value| value.as_str())
                != Some("cpu")
            {
                errors.push(
                    "runtime_metadata.runtime_device_override.fallback_reason is valid only for device='cpu'"
                        .to_string(),
                );
            }
        }
        let unexpected = override_value
            .keys()
            .filter(|key| !matches!(key.as_str(), "device" | "source" | "fallback_reason"))
            .cloned()
            .collect::<Vec<_>>();
        if !unexpected.is_empty() {
            errors.push(format!(
                "runtime_metadata.runtime_device_override contains unsupported keys: {}",
                unexpected.join(",")
            ));
        }
    }
    let Some(value) = problem
        .problem_meta
        .runtime_metadata
        .get("runtime_selection")
    else {
        return;
    };
    let Some(selection) = value.as_object() else {
        errors.push("runtime_metadata.runtime_selection must be an object".to_string());
        return;
    };
    let device = match selection.get("device") {
        None => None,
        Some(value) => match value.as_str() {
            Some(value) if matches!(value, "auto" | "cpu" | "gpu" | "cuda") => Some(value),
            Some(value) => {
                errors.push(format!(
                    "runtime_metadata.runtime_selection.device '{value}' is unsupported"
                ));
                None
            }
            None => {
                errors
                    .push("runtime_metadata.runtime_selection.device must be a string".to_string());
                None
            }
        },
    };
    let precision_value = selection
        .get("execution_precision")
        .or_else(|| selection.get("precision"));
    let precision = match precision_value {
        None => None,
        Some(value) => match value.as_str() {
            Some(value) if matches!(value, "single" | "double") => Some(value),
            Some(value) => {
                errors.push(format!(
                    "runtime_metadata.runtime_selection.execution_precision '{value}' is unsupported"
                ));
                None
            }
            None => {
                errors.push(
                    "runtime_metadata.runtime_selection.execution_precision must be a string"
                        .to_string(),
                );
                None
            }
        },
    };
    if let (Some(left), Some(right)) = (
        selection
            .get("execution_precision")
            .and_then(|value| value.as_str()),
        selection.get("precision").and_then(|value| value.as_str()),
    ) {
        if left != right {
            errors.push(
                "runtime_metadata.runtime_selection precision and execution_precision must agree"
                    .to_string(),
            );
        }
    }
    for (key, allow_zero) in [
        ("cpu_threads", false),
        ("gpu_count", true),
        ("device_index", true),
    ] {
        if selection
            .get(key)
            .filter(|value| !value.is_null())
            .is_some_and(|value| {
                !value
                    .as_u64()
                    .is_some_and(|number| allow_zero || number > 0)
            })
        {
            let requirement = if allow_zero {
                "a non-negative"
            } else {
                "a positive"
            };
            errors.push(format!(
                "runtime_metadata.runtime_selection.{key} must be {requirement} integer"
            ));
        }
    }
    if let Some(count) = selection
        .get("gpu_count")
        .and_then(|value| value.as_u64())
        .filter(|count| *count > 1)
    {
        errors.push(format!(
            "runtime_metadata.runtime_selection.gpu_count={count} requests multi-GPU execution, but multi-GPU execution is not implemented"
        ));
    }
    if selection
        .get("explicit_selection")
        .is_some_and(|value| !value.is_boolean())
    {
        errors.push(
            "runtime_metadata.runtime_selection.explicit_selection must be a boolean".to_string(),
        );
    }
    let typed = match problem.backend_policy.execution_precision {
        crate::ExecutionPrecision::Single => "single",
        crate::ExecutionPrecision::Double => "double",
    };
    if require_qualified_execution
        && device == Some("auto")
        && typed == "single"
        && managed_override_device != Some("gpu")
    {
        errors.push("runtime_metadata.runtime_selection device='auto' with execution_precision='single' is not qualified; select device='gpu' explicitly".to_string());
    }
    if precision.is_some_and(|value| value != typed) {
        errors.push(format!(
            "runtime_metadata.runtime_selection.execution_precision '{}' conflicts with backend_policy.execution_precision '{typed}'",
            precision.expect("checked as present")
        ));
    }
}

pub(crate) fn validate_study_dynamics(dynamics: &DynamicsIR, errors: &mut Vec<String>) {
    validate_study_dynamics_with_integrator_policy(dynamics, true, errors);
}

pub(crate) fn validate_frequency_response_dynamics(
    dynamics: &DynamicsIR,
    errors: &mut Vec<String>,
) {
    validate_study_dynamics_with_integrator_policy(dynamics, false, errors);
}

fn validate_study_dynamics_with_integrator_policy(
    dynamics: &DynamicsIR,
    validate_integrator: bool,
    errors: &mut Vec<String>,
) {
    match dynamics {
        DynamicsIR::Llg {
            gyromagnetic_ratio,
            integrator,
            fixed_timestep,
            adaptive_timestep,
            field_refresh,
            ..
        } => {
            if !gyromagnetic_ratio.is_finite() || *gyromagnetic_ratio <= 0.0 {
                errors.push("llg.gyromagnetic_ratio must be finite and positive".to_string());
            }
            if validate_integrator && integrator.trim().is_empty() {
                errors.push("llg.integrator must not be empty".to_string());
            } else if validate_integrator && !is_supported_llg_integrator(integrator.as_str()) {
                errors.push(
                    "llg.integrator must be one of: heun, rk4, rk23, rk45, abm3, coupled_imex_ark2, auto".to_string(),
                );
            }
            if fixed_timestep.is_some_and(|value| !value.is_finite() || value <= 0.0) {
                errors.push(
                    "llg.fixed_timestep must be finite and positive when provided".to_string(),
                );
            }
            if validate_integrator && fixed_timestep.is_some() && adaptive_timestep.is_some() {
                errors.push(
                    "llg.fixed_timestep and llg.adaptive_timestep are mutually exclusive"
                        .to_string(),
                );
            }
            if validate_integrator {
                if let Some(adaptive) = adaptive_timestep {
                    validate_adaptive_timestep(integrator, adaptive, errors);
                }
            }
            if field_refresh
                .as_ref()
                .and_then(|policy| policy.demag_interval_s)
                .is_some_and(|value| !value.is_finite() || value <= 0.0)
            {
                errors.push(
                    "llg.field_refresh.demag_interval_s must be finite and positive when provided"
                        .to_string(),
                );
            }
        }
        DynamicsIR::Llb {
            gyromagnetic_ratio,
            integrator,
            fixed_timestep,
            adaptive_timestep,
            field_refresh,
            temperature_k,
            spin_s,
            lambda_damp,
            mu_at,
            m_reg,
            ..
        } => {
            if !gyromagnetic_ratio.is_finite() || *gyromagnetic_ratio <= 0.0 {
                errors.push("llb.gyromagnetic_ratio must be finite and positive".to_string());
            }
            if validate_integrator && integrator.trim().is_empty() {
                errors.push("llb.integrator must not be empty".to_string());
            } else if validate_integrator && !matches!(integrator.as_str(), "heun" | "rk23" | "auto")
            {
                errors.push("llb.integrator must be one of: heun, rk23, auto".to_string());
            }
            if fixed_timestep.is_some_and(|value| !value.is_finite() || value <= 0.0) {
                errors.push(
                    "llb.fixed_timestep must be finite and positive when provided".to_string(),
                );
            }
            if validate_integrator && fixed_timestep.is_some() && adaptive_timestep.is_some() {
                errors.push(
                    "llb.fixed_timestep and llb.adaptive_timestep are mutually exclusive"
                        .to_string(),
                );
            }
            if validate_integrator {
                if let Some(adaptive) = adaptive_timestep {
                    validate_adaptive_timestep(integrator, adaptive, errors);
                }
            }
            if !temperature_k.is_finite() || *temperature_k < 0.0 {
                errors.push("llb.temperature_k must be finite and >= 0 K".to_string());
            }
            if !spin_s.is_finite() || *spin_s <= 0.0 {
                errors.push("llb.spin_s must be finite and positive".to_string());
            }
            if !lambda_damp.is_finite() || *lambda_damp <= 0.0 {
                errors.push("llb.lambda_damp must be finite and positive".to_string());
            }
            if mu_at.is_some_and(|value| !value.is_finite() || value <= 0.0) {
                errors.push("llb.mu_at must be finite and positive when provided".to_string());
            }
            if !m_reg.is_finite() || *m_reg <= 0.0 {
                errors.push("llb.m_reg must be finite and positive".to_string());
            }
            if field_refresh
                .as_ref()
                .and_then(|policy| policy.demag_interval_s)
                .is_some_and(|value| !value.is_finite() || value <= 0.0)
            {
                errors.push(
                    "llb.field_refresh.demag_interval_s must be finite and positive when provided"
                        .to_string(),
                );
            }
        }
    }
}

fn validate_adaptive_timestep(
    integrator: &str,
    adaptive: &crate::AdaptiveTimeStepIR,
    errors: &mut Vec<String>,
) {
    if !matches!(integrator, "rk23" | "rk45" | "auto") {
        errors.push(
            "llg.adaptive_timestep requires an embedded-error integrator: rk23, rk45, or auto"
                .to_string(),
        );
    }
    if !adaptive.atol.is_finite() || adaptive.atol < 0.0 {
        errors.push("llg.adaptive_timestep.atol must be finite and nonnegative".to_string());
    }
    if !adaptive.rtol.is_finite() || adaptive.rtol < 0.0 {
        errors.push("llg.adaptive_timestep.rtol must be finite and nonnegative".to_string());
    }
    if adaptive.atol == 0.0 && adaptive.rtol == 0.0 {
        errors.push("llg.adaptive_timestep requires at least one positive tolerance".to_string());
    }
    if adaptive.tolerance_mode == crate::AdaptiveToleranceModeIR::MaxError {
        if !adaptive.atol.is_finite() || adaptive.atol <= 0.0 {
            errors.push(
                "llg.adaptive_timestep max_error mode requires finite positive atol".to_string(),
            );
        }
        if adaptive.rtol != 0.0 {
            errors.push("llg.adaptive_timestep max_error mode requires rtol=0".to_string());
        }
    }
    if !adaptive.dt_min.is_finite() || adaptive.dt_min <= 0.0 {
        errors.push("llg.adaptive_timestep.dt_min must be finite and positive".to_string());
    }
    match adaptive.dt_max {
        Some(value) if !value.is_finite() || value <= 0.0 => {
            errors.push("llg.adaptive_timestep.dt_max must be finite and positive".to_string());
        }
        Some(value) if adaptive.dt_min.is_finite() && value < adaptive.dt_min => {
            errors.push("llg.adaptive_timestep.dt_max must be >= dt_min".to_string());
        }
        Some(_) => {}
        None => errors.push(
            "llg.adaptive_timestep.dt_max is required for executable adaptive dynamics".to_string(),
        ),
    }
    if let Some(value) = adaptive.dt_initial {
        if !value.is_finite() || value <= 0.0 {
            errors.push(
                "llg.adaptive_timestep.dt_initial must be finite and positive when provided"
                    .to_string(),
            );
        } else {
            if adaptive.dt_min.is_finite() && value < adaptive.dt_min {
                errors.push("llg.adaptive_timestep.dt_initial must be >= dt_min".to_string());
            }
            if adaptive
                .dt_max
                .is_some_and(|maximum| maximum.is_finite() && value > maximum)
            {
                errors.push("llg.adaptive_timestep.dt_initial must be <= dt_max".to_string());
            }
        }
    }
    if !adaptive.safety.is_finite() || !(0.0 < adaptive.safety && adaptive.safety <= 1.0) {
        errors.push("llg.adaptive_timestep.safety must be finite and in (0, 1]".to_string());
    }
    if !adaptive.growth_limit.is_finite() || adaptive.growth_limit <= 1.0 {
        errors.push("llg.adaptive_timestep.growth_limit must be finite and > 1".to_string());
    }
    if !adaptive.shrink_limit.is_finite()
        || adaptive.shrink_limit <= 0.0
        || adaptive.shrink_limit >= 1.0
    {
        errors.push("llg.adaptive_timestep.shrink_limit must be finite and in (0, 1)".to_string());
    }
    if adaptive
        .max_spin_rotation
        .is_some_and(|value| !value.is_finite() || value <= 0.0)
    {
        errors.push(
            "llg.adaptive_timestep.max_spin_rotation must be finite and positive when provided"
                .to_string(),
        );
    }
    if adaptive
        .norm_tolerance
        .is_some_and(|value| !value.is_finite() || value <= 0.0)
    {
        errors.push(
            "llg.adaptive_timestep.norm_tolerance must be finite and positive when provided"
                .to_string(),
        );
    }
}
