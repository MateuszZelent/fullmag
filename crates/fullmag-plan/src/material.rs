use fullmag_expr::CompiledFunction;
use fullmag_ir::{
    GeometryEntryIR, MaterialFieldLocationIR, MaterialFieldPlan, MaterialFieldSourceKind,
    MaterialParameterFieldIR, MaterialParameterNameIR, ProblemIR, RegionFrameIR, RegionShapeIR,
};
use std::collections::BTreeSet;

use crate::region_conflict::{resolve_region_conflict, RegionConflictCandidate};

fn geometry_translation(entry: &GeometryEntryIR) -> [f64; 3] {
    match entry {
        GeometryEntryIR::Translate { base, by, .. } => {
            let nested = geometry_translation(base);
            [nested[0] + by[0], nested[1] + by[1], nested[2] + by[2]]
        }
        _ => [0.0, 0.0, 0.0],
    }
}

pub(crate) fn owner_geometry_entry<'a>(
    problem: &'a ProblemIR,
    owner_names: &[&str],
) -> Option<&'a GeometryEntryIR> {
    let magnet = problem.magnets.iter().find(|magnet| {
        owner_names.contains(&magnet.name.as_str())
            || magnet
                .object_id
                .as_deref()
                .is_some_and(|oid| owner_names.contains(&oid))
    })?;
    let region = problem
        .regions
        .iter()
        .find(|region| region.name == magnet.region)?;
    problem
        .geometry
        .entries
        .iter()
        .find(|entry| entry.name() == region.geometry)
}

pub(crate) fn object_translation(problem: &ProblemIR, magnet_name: &str) -> [f64; 3] {
    let Some(magnet) = problem
        .magnets
        .iter()
        .find(|magnet| magnet.name == magnet_name)
    else {
        return [0.0, 0.0, 0.0];
    };
    let Some(region) = problem
        .regions
        .iter()
        .find(|region| region.name == magnet.region)
    else {
        return [0.0, 0.0, 0.0];
    };
    problem
        .geometry
        .entries
        .iter()
        .find(|entry| entry.name() == region.geometry)
        .map(geometry_translation)
        .unwrap_or([0.0, 0.0, 0.0])
}

fn signed_distance_to_region_shape(point: [f64; 3], shape: &RegionShapeIR) -> Result<f64, String> {
    match shape {
        RegionShapeIR::Box { size, center } => {
            let q = [
                (point[0] - center[0]).abs() - size[0] * 0.5,
                (point[1] - center[1]).abs() - size[1] * 0.5,
                (point[2] - center[2]).abs() - size[2] * 0.5,
            ];
            let outside = [q[0].max(0.0), q[1].max(0.0), q[2].max(0.0)];
            let outside_dist =
                (outside[0] * outside[0] + outside[1] * outside[1] + outside[2] * outside[2])
                    .sqrt();
            let inside_dist = q[0].max(q[1]).max(q[2]).min(0.0);
            Ok(outside_dist + inside_dist)
        }
        RegionShapeIR::Sphere { radius, center } => {
            let dx = point[0] - center[0];
            let dy = point[1] - center[1];
            let dz = point[2] - center[2];
            Ok((dx * dx + dy * dy + dz * dz).sqrt() - radius)
        }
        RegionShapeIR::Cylinder {
            radius,
            height,
            center,
            axis,
        } => {
            let axis_norm = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
            if axis_norm <= 0.0 {
                return Err("cylinder region axis must be non-zero".to_string());
            }
            let unit = [
                axis[0] / axis_norm,
                axis[1] / axis_norm,
                axis[2] / axis_norm,
            ];
            let rel = [
                point[0] - center[0],
                point[1] - center[1],
                point[2] - center[2],
            ];
            let axial = rel[0] * unit[0] + rel[1] * unit[1] + rel[2] * unit[2];
            let radial = [
                rel[0] - axial * unit[0],
                rel[1] - axial * unit[1],
                rel[2] - axial * unit[2],
            ];
            let radial_distance =
                (radial[0] * radial[0] + radial[1] * radial[1] + radial[2] * radial[2]).sqrt();
            let q = [radial_distance - radius, axial.abs() - height * 0.5];
            let outside = [q[0].max(0.0), q[1].max(0.0)];
            let outside_dist = (outside[0] * outside[0] + outside[1] * outside[1]).sqrt();
            let inside_dist = q[0].max(q[1]).min(0.0);
            Ok(outside_dist + inside_dist)
        }
        RegionShapeIR::Csg { .. } => Err(
            "FDM/FEM object region materialization does not yet support CSG region shapes"
                .to_string(),
        ),
    }
}

/// Sampling support and spacing in metres supplied by the discretization.
#[derive(Clone, Copy)]
pub(crate) enum MaterialSampling<'a> {
    Cells { spacing: f64, active_mask: Option<&'a [bool]> },
    Nodes { spacings: &'a [f64] },
}

impl<'a> MaterialSampling<'a> {
    fn spacing_at(self, index: usize) -> f64 {
        match self {
            Self::Cells { spacing, .. } => spacing,
            Self::Nodes { spacings } => spacings[index],
        }
    }

    fn active_mask(self) -> Option<&'a [bool]> {
        match self {
            Self::Cells { active_mask, .. } => active_mask,
            Self::Nodes { .. } => None,
        }
    }
}

/// Local nodal sampling length, independent of coordinate axes and other bodies.
pub(crate) fn fem_node_spacings(mesh: &fullmag_ir::MeshIR) -> Vec<f64> {
    let mut spacings = vec![f64::INFINITY; mesh.nodes.len()];
    for ordinal in 0..mesh.cell_count() {
        let Some(nodes) = mesh.cells.item_nodes(ordinal) else {
            continue;
        };
        for (offset, &a) in nodes.iter().enumerate() {
            for &b in &nodes[offset + 1..] {
                let (Some(pa), Some(pb)) = (mesh.nodes.get(a as usize), mesh.nodes.get(b as usize))
                else {
                    continue;
                };
                let distance = (pa[0] - pb[0]).hypot(pa[1] - pb[1]).hypot(pa[2] - pb[2]);
                if distance.is_finite() && distance > 0.0 {
                    spacings[a as usize] = spacings[a as usize].min(distance);
                    spacings[b as usize] = spacings[b as usize].min(distance);
                }
            }
        }
    }
    spacings
}

fn smoothstep01(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn transition_weight(
    distance: f64,
    transition: crate::material_transition::ResolvedMaterialTransition,
    point_spacing: f64,
) -> Result<f64, String> {
    use crate::material_transition::ResolvedMaterialTransition;

    let width = match transition {
        ResolvedMaterialTransition::None | ResolvedMaterialTransition::Sharp => {
            return Ok((distance <= 0.0) as u8 as f64);
        }
        ResolvedMaterialTransition::Metric { width, .. } => width,
        ResolvedMaterialTransition::MeshRelative { cells, .. } => {
            if !point_spacing.is_finite() || point_spacing <= 0.0 {
                return Err("mesh_relative material transition requires a finite positive local mesh spacing".to_string());
            }
            point_spacing * f64::from(cells)
        }
    };
    if !width.is_finite() || width <= 0.0 {
        return Err("material transition requires a finite positive width".to_string());
    }

    let scope = match transition {
        ResolvedMaterialTransition::MeshRelative { scope, .. }
        | ResolvedMaterialTransition::Metric { scope, .. } => scope,
        ResolvedMaterialTransition::Sharp | ResolvedMaterialTransition::None => unreachable!(),
    };
    Ok(match scope {
        fullmag_ir::MaterialTransitionScopeIR::Boundary => {
            1.0 - smoothstep01((distance + 0.5 * width) / width)
        }
        fullmag_ir::MaterialTransitionScopeIR::Inside => {
            if distance >= 0.0 {
                0.0
            } else {
                1.0 - smoothstep01((distance + width) / width)
            }
        }
        fullmag_ir::MaterialTransitionScopeIR::Outside => {
            if distance <= 0.0 {
                1.0
            } else {
                1.0 - smoothstep01(distance / width)
            }
        }
    })
}

fn frame_coordinates(
    frame: RegionFrameIR,
    world_point: [f64; 3],
    object_translation: [f64; 3],
) -> [f64; 3] {
    match frame {
        RegionFrameIR::World => world_point,
        RegionFrameIR::Object => [
            world_point[0] - object_translation[0],
            world_point[1] - object_translation[1],
            world_point[2] - object_translation[2],
        ],
    }
}

/// Value of an authored field at one sample point. `compiled` is the equation
/// of a `function` field, compiled once per resolution by
/// `MaterialParameterFieldIR::compile_function`; `sampled_values` supplies
/// indexed scalars when resolving `MaterialParameterFieldIR::Sampled`.
pub(crate) fn evaluate_parameter_field_with_sampled(
    field: &MaterialParameterFieldIR,
    compiled: Option<&CompiledFunction>,
    sampled_values: Option<&[f64]>,
    point_index: usize,
    world_point: [f64; 3],
    object_translation: [f64; 3],
) -> Result<f64, String> {
    match field {
        MaterialParameterFieldIR::Sampled { asset_id, .. } => {
            let values = sampled_values.ok_or_else(|| {
                format!(
                    "sampled_material_field_asset_missing: sampled asset '{asset_id}' was not pre-resolved"
                )
            })?;
            values.get(point_index).copied().ok_or_else(|| {
                format!(
                    "sampled_material_field_length_mismatch: point index {point_index} out of bounds for asset '{asset_id}' ({})",
                    values.len()
                )
            })
        }
        _ => evaluate_parameter_field(field, compiled, world_point, object_translation),
    }
}

pub(crate) fn lookup_sampled_asset<'a>(
    problem: &'a ProblemIR,
    owner_names: &[&str],
    parameter: MaterialParameterNameIR,
    asset_id: &str,
    expected_components: u32,
    point_count: usize,
) -> Result<&'a fullmag_ir::MaterialFieldAssetIR, String> {
    let Some(asset) = problem
        .material_field_assets
        .iter()
        .find(|a| a.asset_id == asset_id)
    else {
        if asset_id.starts_with("voronoi:") {
            return Err(format!(
                "mtj_voronoi_sampled_field_unsupported: sampled voronoi asset '{asset_id}' is missing from problem.material_field_assets"
            ));
        }
        return Err(format!(
            "sampled_material_field_asset_missing: sampled asset '{asset_id}' for parameter {parameter:?} is missing from problem.material_field_assets"
        ));
    };
    if !owner_names.contains(&asset.owner_object_id.as_str()) {
        return Err(format!(
            "sampled_material_field_owner_mismatch: sampled asset '{asset_id}' belongs to '{}', not {:?}",
            asset.owner_object_id, owner_names
        ));
    }
    if asset.parameter != parameter {
        return Err(format!(
            "sampled_material_field_parameter_mismatch: sampled asset '{asset_id}' has parameter {:?}, expected {:?}",
            asset.parameter, parameter
        ));
    }
    if asset.component_count != expected_components {
        return Err(format!(
            "sampled_material_field_component_mismatch: sampled asset '{asset_id}' has component_count={}, expected {expected_components}",
            asset.component_count
        ));
    }
    let expected_len = point_count * expected_components as usize;
    if asset.values.len() != expected_len {
        return Err(format!(
            "sampled_material_field_length_mismatch: sampled asset '{asset_id}' has {} values, expected {expected_len}",
            asset.values.len()
        ));
    }
    Ok(asset)
}

pub(crate) fn evaluate_parameter_field(
    field: &MaterialParameterFieldIR,
    compiled: Option<&CompiledFunction>,
    world_point: [f64; 3],
    object_translation: [f64; 3],
) -> Result<f64, String> {
    match field {
        MaterialParameterFieldIR::Constant { value, .. } => {
            if let Some(f) = value.as_f64() {
                Ok(f)
            } else if let Some(i) = value.as_i64() {
                Ok(i as f64)
            } else {
                Err(format!(
                    "invalid constant parameter field value: {:?}",
                    value
                ))
            }
        }
        MaterialParameterFieldIR::Linear {
            base,
            gradient,
            frame,
            ..
        } => {
            let coords = frame_coordinates(*frame, world_point, object_translation);
            Ok(*base + gradient[0] * coords[0] + gradient[1] * coords[1] + gradient[2] * coords[2])
        }
        MaterialParameterFieldIR::Radial {
            center,
            radius,
            inside,
            outside,
            frame,
            ..
        } => {
            let coords = frame_coordinates(*frame, world_point, object_translation);
            let dx = coords[0] - center[0];
            let dy = coords[1] - center[1];
            let dz = coords[2] - center[2];
            let dist = (dx * dx + dy * dy + dz * dz).sqrt();
            if dist <= *radius {
                Ok(*inside)
            } else {
                Ok(*outside)
            }
        }
        MaterialParameterFieldIR::Sampled { .. } => Err(
            "sampled parameter field kind is not yet supported for pointwise resolution"
                .to_string(),
        ),
        MaterialParameterFieldIR::Function { frame, .. } => {
            let compiled = compiled.ok_or_else(|| {
                "function parameter field was not compiled before sampling".to_string()
            })?;
            Ok(compiled.eval_field(frame_coordinates(*frame, world_point, object_translation)))
        }
        MaterialParameterFieldIR::SurfaceNormal { .. }
        | MaterialParameterFieldIR::VectorFunction { .. } => Err(
            "surface_normal and vector_function are 3-component vector fields and cannot be evaluated as scalar parameters"
                .to_string(),
        ),
    }
}

pub(crate) fn resolve_spatial_parameter(
    problem: &ProblemIR,
    owner_object_id: &str,
    parameter: MaterialParameterNameIR,
    base_value: f64,
    points: &[[f64; 3]],
    sampling: MaterialSampling<'_>,
    object_translation: [f64; 3],
) -> Result<Vec<f64>, String> {
    resolve_spatial_parameter_excluding_regions(
        problem,
        owner_object_id,
        parameter,
        base_value,
        points,
        sampling,
        object_translation,
        &BTreeSet::new(),
    )
}

pub(crate) fn resolve_spatial_parameter_excluding_regions(
    problem: &ProblemIR,
    owner_object_id: &str,
    parameter: MaterialParameterNameIR,
    base_value: f64,
    points: &[[f64; 3]],
    sampling: MaterialSampling<'_>,
    object_translation: [f64; 3],
    excluded_region_ids: &BTreeSet<String>,
) -> Result<Vec<f64>, String> {
    let owner = problem
        .magnets
        .iter()
        .find(|magnet| magnet.name == owner_object_id || magnet.object_id.as_deref() == Some(owner_object_id))
        .and_then(|magnet| magnet.object_id.as_deref())
        .unwrap_or(owner_object_id);
    let owners = if owner == owner_object_id {
        vec![owner_object_id]
    } else {
        vec![owner_object_id, owner]
    };
    resolve_spatial_parameter_for_owners_excluding_regions(
        problem,
        owner_object_id,
        &owners,
        parameter,
        base_value,
        points,
        sampling,
        object_translation,
        excluded_region_ids,
    )
}

pub(crate) fn resolve_spatial_parameter_for_owners(
    problem: &ProblemIR,
    magnet_name: &str,
    owner_names: &[&str],
    parameter: MaterialParameterNameIR,
    base_value: f64,
    points: &[[f64; 3]],
    sampling: MaterialSampling<'_>,
    object_translation: [f64; 3],
) -> Result<Vec<f64>, String> {
    resolve_spatial_parameter_for_owners_excluding_regions(
        problem,
        magnet_name,
        owner_names,
        parameter,
        base_value,
        points,
        sampling,
        object_translation,
        &BTreeSet::new(),
    )
}

fn resolve_spatial_parameter_for_owners_excluding_regions(
    problem: &ProblemIR,
    magnet_name: &str,
    owner_names: &[&str],
    parameter: MaterialParameterNameIR,
    base_value: f64,
    points: &[[f64; 3]],
    sampling: MaterialSampling<'_>,
    object_translation: [f64; 3],
    excluded_region_ids: &BTreeSet<String>,
) -> Result<Vec<f64>, String> {
    if let MaterialSampling::Nodes { spacings } = sampling {
        if spacings.len() != points.len() {
            return Err("material sampling spacing count must match sample points".to_string());
        }
    }
    // Gather active object regions for this owner
    let enabled_regions = problem
        .object_regions
        .iter()
        .filter(|r| r.enabled && owner_names.contains(&r.owner_object.as_str()))
        .collect::<Vec<_>>();

    let mut overrides = Vec::new();
    for region in &enabled_regions {
        if excluded_region_ids.contains(&region.region_id) {
            continue;
        }
        for material_override in &region.material_overrides {
            if material_override.parameter == parameter {
                overrides.push((
                    Some(region.region_id.as_str()),
                    material_override.priority,
                    &material_override.value,
                    Some(*region),
                    region.frame,
                    material_override.conflict_policy,
                    format!("region:{}", region.region_id),
                ));
            }
        }
    }

    // Material parameter fields matching owner and parameter
    for field in &problem.material_parameter_fields {
        if owner_names.contains(&field.owner_object.as_str()) && field.parameter == parameter {
            if field
                .region_id
                .as_ref()
                .is_some_and(|region_id| excluded_region_ids.contains(region_id))
            {
                continue;
            }
            let active = if let Some(region_id) = field.region_id.as_deref() {
                enabled_regions.iter().any(|r| r.region_id == region_id)
            } else {
                true
            };
            if active {
                let region = field
                    .region_id
                    .as_ref()
                    .and_then(|rid| enabled_regions.iter().find(|r| &r.region_id == rid));
                overrides.push((
                    field.region_id.as_deref(),
                    field.priority,
                    &field.value,
                    region.copied(),
                    region.map(|r| r.frame).unwrap_or(RegionFrameIR::Object),
                    field.conflict_policy,
                    format!("assignment:{}", field.assignment_id),
                ));
            }
        }
    }

    // Sort overrides/assignments by priority desc, then by region_id to keep sort stable
    overrides.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    // Equations of `function` fields, compiled once and evaluated at every point.
    let compiled_functions = overrides
        .iter()
        .map(|(_, _, value, _, _, _, source_id)| {
            value
                .compile_function(parameter)
                .transpose()
                .map_err(|error| format!("{source_id}: {error}"))
        })
        .collect::<Result<Vec<_>, String>>()?;

    let sampled_assets = overrides
        .iter()
        .map(|(_, _, value, _, _, _, _)| match value {
            MaterialParameterFieldIR::Sampled {
                asset_id,
                component_count,
                ..
            } => {
                if *component_count != 1 {
                    return Err(format!(
                        "sampled scalar parameter {parameter:?} requires component_count=1, got {component_count}"
                    ));
                }
                lookup_sampled_asset(
                    problem,
                    owner_names,
                    parameter,
                    asset_id,
                    1,
                    points.len(),
                )
                .map(|asset| Some(asset.values.as_slice()))
            }
            _ => Ok(None),
        })
        .collect::<Result<Vec<_>, String>>()?;

    // A sharp transition, or none, needs only membership, which CSG regions
    // provide without a signed distance. Compile those predicates once.
    let membership_predicates = overrides
        .iter()
        .map(|&(_, _, _, region_opt, ..)| {
            let Some(region) = region_opt else {
                return Ok(None);
            };
            let RegionShapeIR::Csg { expression } = &region.shape else {
                return Ok(None);
            };
            match crate::material_transition::resolved_region_transition(region, parameter) {
                crate::material_transition::ResolvedMaterialTransition::None
                | crate::material_transition::ResolvedMaterialTransition::Sharp => {
                    crate::selection::geometry::GeometryPredicate::from_geometry_entry(
                        expression,
                        crate::selection::geometry::AffineTransform3::identity(),
                        crate::selection::geometry::BoundaryMembership::inclusive(),
                    )
                    .map(Some)
                    .map_err(|err| err.to_string())
                }
                _ => Ok(None),
            }
        })
        .collect::<Result<Vec<_>, String>>()?;

    let mut resolved_values = if overrides.is_empty() {
        vec![base_value; points.len()]
    } else {
        let mut resolved_values = Vec::with_capacity(points.len());
        for (point_index, &point) in points.iter().enumerate() {
            let mut active_at_point = Vec::new();
            for (
                override_index,
                &(region_id, priority, value, region_opt, frame, policy, ref source_id),
            ) in overrides.iter().enumerate()
            {
                let weight = if let Some(region) = region_opt {
                    let coords = match frame {
                        RegionFrameIR::World => point,
                        RegionFrameIR::Object => [
                            point[0] - object_translation[0],
                            point[1] - object_translation[1],
                            point[2] - object_translation[2],
                        ],
                    };
                    let transition =
                        crate::material_transition::resolved_region_transition(region, parameter);
                    let distance = match &membership_predicates[override_index] {
                        Some(predicate) => {
                            if predicate.contains(coords).map_err(|err| err.to_string())? {
                                -1.0
                            } else {
                                1.0
                            }
                        }
                        None => signed_distance_to_region_shape(coords, &region.shape)?,
                    };
                    transition_weight(distance, transition, sampling.spacing_at(point_index))?
                } else {
                    1.0
                };
                if weight > 0.0 {
                    active_at_point.push((
                        region_id,
                        priority,
                        value,
                        weight,
                        policy,
                        source_id.to_string(),
                        override_index,
                    ));
                }
            }

            if active_at_point.is_empty() {
                resolved_values.push(base_value);
            } else {
                let candidates = active_at_point
                    .iter()
                    .map(|entry| RegionConflictCandidate {
                        region_id: entry.5.clone(),
                        priority: entry.1,
                        policy: entry.4,
                    })
                    .collect::<Vec<_>>();
                let resolution = resolve_region_conflict(&candidates).map_err(|reason| {
                    format!(
                        "region-owned material parameter conflict: overlapping regions assign different values for {:?}; {reason}",
                        parameter,
                    )
                })?;
                if resolution.policy == fullmag_ir::RegionConflictPolicyIR::MinMeshSizeWins {
                    return Err(format!(
                        "region-owned material parameter conflict: overlapping regions assign different values for {:?}; min_mesh_size_wins is only valid for mesh-size ownership",
                        parameter
                    ));
                }
                let selected = active_at_point
                    .iter()
                    .find(|entry| entry.5.as_str() == resolution.winner_region_id.as_str())
                    .expect("resolver winner must be one of the active candidates");
                let value = evaluate_parameter_field_with_sampled(
                    selected.2,
                    compiled_functions[selected.6].as_ref(),
                    sampled_assets[selected.6],
                    point_index,
                    point,
                    object_translation,
                )?;
                validate_resolved_parameter_value(parameter, value, problem.allows_zero_ms())
                    .map_err(|error| {
                    if matches!(selected.2, MaterialParameterFieldIR::Function { .. }) {
                        // The equation decides where a value leaves the range.
                        format!(
                            "{error} (function field {} at world point {point:?} m)",
                            selected.5
                        )
                    } else {
                        error
                    }
                })?;
                let weight = selected.3;
                let resolved = if weight == 1.0 {
                    value
                } else {
                    base_value + weight * (value - base_value)
                };
                resolved_values.push(resolved);
            }
        }
        resolved_values
    };
    if parameter == MaterialParameterNameIR::Alpha {
        let owner = problem.magnets.iter().find(|magnet| magnet.name == magnet_name)
            .and_then(|magnet| magnet.object_id.as_deref()).unwrap_or(magnet_name);
        apply_absorbing_boundary_layer(
            problem,
            owner,
            &mut resolved_values,
            points,
            sampling.active_mask(),
            object_translation,
        )?;
    }
    Ok(resolved_values)
}

fn normalize_unit_vec3(v: [f64; 3], context: &str) -> Result<[f64; 3], String> {
    if v.iter().any(|c| !c.is_finite()) {
        return Err(format!("{context} must contain finite components"));
    }
    let norm_sq = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    if !norm_sq.is_finite() || norm_sq <= 1e-24 {
        return Err(format!("{context} must have norm > 1e-12"));
    }
    let inv = norm_sq.sqrt().recip();
    Ok([v[0] * inv, v[1] * inv, v[2] * inv])
}

/// Evaluate a single 3-vector `MaterialParameterFieldIR` (`Constant`, `Sampled`,
/// `SurfaceNormal`, or `VectorFunction`) over `points` for `owner_names`.
pub(crate) fn resolve_single_vector_field_for_owners(
    problem: &ProblemIR,
    owner_names: &[&str],
    parameter: MaterialParameterNameIR,
    field: &MaterialParameterFieldIR,
    points: &[[f64; 3]],
    object_translation: [f64; 3],
    normal_context: crate::surface_normal::SurfaceNormalContext<'_>,
) -> Result<Vec<[f64; 3]>, String> {
    let active_mask = match normal_context {
        crate::surface_normal::SurfaceNormalContext::FdmGrid { active_mask, .. } => active_mask,
        _ => None,
    };
    match field {
        MaterialParameterFieldIR::Constant { value, .. } => {
            let Some(arr) = value.as_array() else {
                return Err(format!("{parameter:?} constant must be a 3-vector"));
            };
            if arr.len() != 3 {
                return Err(format!("{parameter:?} constant must have 3 elements"));
            }
            let raw = [
                arr[0]
                    .as_f64()
                    .ok_or_else(|| format!("{parameter:?}: non-numeric vector[0]"))?,
                arr[1]
                    .as_f64()
                    .ok_or_else(|| format!("{parameter:?}: non-numeric vector[1]"))?,
                arr[2]
                    .as_f64()
                    .ok_or_else(|| format!("{parameter:?}: non-numeric vector[2]"))?,
            ];
            let unit = crate::surface_normal::normalize_nondegenerate_normal(
                raw,
                1.0,
                &format!("{parameter:?} constant"),
            )?;
            Ok(vec![unit; points.len()])
        }
        MaterialParameterFieldIR::Sampled {
            asset_id,
            component_count,
            ..
        } => {
            if *component_count != 3 {
                return Err(format!(
                    "{parameter:?} sampled field requires component_count=3, got {component_count}"
                ));
            }
            let asset = lookup_sampled_asset(
                problem,
                owner_names,
                parameter,
                asset_id,
                3,
                points.len(),
            )?;
            let mut out = Vec::with_capacity(points.len());
            for (idx, chunk) in asset.values.chunks_exact(3).enumerate() {
                if active_mask.is_some_and(|m| !m.get(idx).copied().unwrap_or(false)) {
                    out.push([0.0, 0.0, 1.0]);
                    continue;
                }
                out.push(crate::surface_normal::normalize_nondegenerate_normal(
                    [chunk[0], chunk[1], chunk[2]],
                    1.0,
                    &format!("{parameter:?} sampled[{idx}]"),
                )?);
            }
            Ok(out)
        }
        MaterialParameterFieldIR::SurfaceNormal {
            polarity, source, ..
        } => {
            let geom = owner_geometry_entry(problem, owner_names);
            crate::surface_normal::resolve_surface_normal_points(
                geom,
                points,
                *polarity,
                *source,
                normal_context,
            )
        }
        MaterialParameterFieldIR::VectorFunction { frame, .. } => {
            let compiled = field
                .compile_function(parameter)
                .ok_or_else(|| format!("{parameter:?} vector_function missing"))??;
            let mut out = Vec::with_capacity(points.len());
            for (idx, &p) in points.iter().enumerate() {
                if active_mask.is_some_and(|m| !m.get(idx).copied().unwrap_or(false)) {
                    out.push([0.0, 0.0, 1.0]);
                    continue;
                }
                let coords = frame_coordinates(*frame, p, object_translation);
                let raw = compiled.eval_vector_field(coords);
                out.push(crate::surface_normal::normalize_nondegenerate_normal(
                    raw,
                    1.0,
                    &format!("{parameter:?} vector_function[{idx}]"),
                )?);
            }
            Ok(out)
        }
        _ => Err(format!(
            "{parameter:?} only supports Constant, Sampled, SurfaceNormal, and VectorFunction vector fields"
        )),
    }
}

/// Resolve spatial `AnisotropyAxis` (`Constant`, `Sampled`, `SurfaceNormal`, or
/// `VectorFunction`) across an object's regions and object-level assignments.
#[allow(dead_code)]
pub(crate) fn resolve_spatial_vector_parameter_for_owners(
    problem: &ProblemIR,
    owner_names: &[&str],
    base_axis: [f64; 3],
    points: &[[f64; 3]],
    sampling: MaterialSampling<'_>,
    object_translation: [f64; 3],
    excluded_region_ids: &BTreeSet<String>,
) -> Result<Vec<[f64; 3]>, String> {
    resolve_spatial_vector_parameter_for_owners_with_context(
        problem,
        owner_names,
        MaterialParameterNameIR::AnisotropyAxis,
        base_axis,
        points,
        sampling,
        object_translation,
        excluded_region_ids,
        crate::surface_normal::SurfaceNormalContext::None,
    )
}

pub(crate) fn resolve_spatial_vector_parameter_for_owners_with_context(
    problem: &ProblemIR,
    owner_names: &[&str],
    parameter: MaterialParameterNameIR,
    base_axis: [f64; 3],
    points: &[[f64; 3]],
    sampling: MaterialSampling<'_>,
    object_translation: [f64; 3],
    excluded_region_ids: &BTreeSet<String>,
    normal_context: crate::surface_normal::SurfaceNormalContext<'_>,
) -> Result<Vec<[f64; 3]>, String> {
    let base_unit = normalize_unit_vec3(base_axis, &format!("base {parameter:?}"))?;
    if let MaterialSampling::Nodes { spacings } = sampling {
        if spacings.len() != points.len() {
            return Err("material sampling spacing count must match sample points".to_string());
        }
    }
    let enabled_regions = problem
        .object_regions
        .iter()
        .filter(|r| r.enabled && owner_names.contains(&r.owner_object.as_str()))
        .collect::<Vec<_>>();

    let mut overrides = Vec::new();
    for region in &enabled_regions {
        if excluded_region_ids.contains(&region.region_id) {
            continue;
        }
        for material_override in &region.material_overrides {
            if material_override.parameter == parameter {
                overrides.push((
                    Some(region.region_id.as_str()),
                    material_override.priority,
                    &material_override.value,
                    Some(*region),
                    region.frame,
                    material_override.conflict_policy,
                    format!("region:{}", region.region_id),
                ));
            }
        }
    }
    for field in &problem.material_parameter_fields {
        if owner_names.contains(&field.owner_object.as_str()) && field.parameter == parameter {
            if field
                .region_id
                .as_ref()
                .is_some_and(|region_id| excluded_region_ids.contains(region_id))
            {
                continue;
            }
            let active = field.region_id.as_deref().is_none_or(|region_id| {
                enabled_regions.iter().any(|r| r.region_id == region_id)
            });
            if active {
                let region = field
                    .region_id
                    .as_ref()
                    .and_then(|rid| enabled_regions.iter().find(|r| &r.region_id == rid));
                overrides.push((
                    field.region_id.as_deref(),
                    field.priority,
                    &field.value,
                    region.copied(),
                    region.map(|r| r.frame).unwrap_or(RegionFrameIR::Object),
                    field.conflict_policy,
                    format!("assignment:{}", field.assignment_id),
                ));
            }
        }
    }
    if overrides.is_empty() {
        return Ok(vec![base_unit; points.len()]);
    }
    overrides.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    #[derive(Clone)]
    enum PreparedAxisSource<'a> {
        Constant([f64; 3]),
        Sampled(&'a [f64]),
        Resolved(Vec<[f64; 3]>),
    }

    let prepared = overrides
        .iter()
        .map(|(_, _, value, _, _, _, source_id)| match value {
            MaterialParameterFieldIR::Constant { value, .. } => {
                let Some(arr) = value.as_array() else {
                    return Err(format!("{source_id}: {parameter:?} constant must be a 3-vector"));
                };
                if arr.len() != 3 {
                    return Err(format!("{source_id}: {parameter:?} constant must have 3 elements"));
                }
                let raw = [
                    arr[0].as_f64().ok_or_else(|| format!("{source_id}: non-numeric axis[0]"))?,
                    arr[1].as_f64().ok_or_else(|| format!("{source_id}: non-numeric axis[1]"))?,
                    arr[2].as_f64().ok_or_else(|| format!("{source_id}: non-numeric axis[2]"))?,
                ];
                Ok(PreparedAxisSource::Constant(normalize_unit_vec3(
                    raw,
                    &format!("{parameter:?}"),
                )?))
            }
            MaterialParameterFieldIR::Sampled {
                asset_id,
                component_count,
                ..
            } => {
                if *component_count != 3 {
                    return Err(format!(
                        "{source_id}: {parameter:?} sampled field requires component_count=3, got {component_count}"
                    ));
                }
                let asset = lookup_sampled_asset(
                    problem,
                    owner_names,
                    parameter,
                    asset_id,
                    3,
                    points.len(),
                )?;
                Ok(PreparedAxisSource::Sampled(asset.values.as_slice()))
            }
            MaterialParameterFieldIR::SurfaceNormal { .. }
            | MaterialParameterFieldIR::VectorFunction { .. } => {
                let resolved = resolve_single_vector_field_for_owners(
                    problem,
                    owner_names,
                    parameter,
                    value,
                    points,
                    object_translation,
                    normal_context,
                )
                .map_err(|err| format!("{source_id}: {err}"))?;
                Ok(PreparedAxisSource::Resolved(resolved))
            }
            _ => Err(format!(
                "{source_id}: {parameter:?} only supports Constant, Sampled, SurfaceNormal, and VectorFunction vector fields"
            )),
        })
        .collect::<Result<Vec<_>, String>>()?;

    let membership_predicates = overrides
        .iter()
        .map(|&(_, _, _, region_opt, ..)| {
            let Some(region) = region_opt else {
                return Ok(None);
            };
            let RegionShapeIR::Csg { expression } = &region.shape else {
                return Ok(None);
            };
            match crate::material_transition::resolved_region_transition(region, parameter) {
                crate::material_transition::ResolvedMaterialTransition::None
                | crate::material_transition::ResolvedMaterialTransition::Sharp => {
                    crate::selection::geometry::GeometryPredicate::from_geometry_entry(
                        expression,
                        crate::selection::geometry::AffineTransform3::identity(),
                        crate::selection::geometry::BoundaryMembership::inclusive(),
                    )
                    .map(Some)
                    .map_err(|err| err.to_string())
                }
                _ => Ok(None),
            }
        })
        .collect::<Result<Vec<_>, String>>()?;

    let mut resolved_axes = Vec::with_capacity(points.len());
    for (point_index, &point) in points.iter().enumerate() {
        let mut active_at_point = Vec::new();
        for (override_index, &(_, priority, _, region_opt, frame, policy, ref source_id)) in
            overrides.iter().enumerate()
        {
            let weight = if let Some(region) = region_opt {
                let coords = match frame {
                    RegionFrameIR::World => point,
                    RegionFrameIR::Object => [
                        point[0] - object_translation[0],
                        point[1] - object_translation[1],
                        point[2] - object_translation[2],
                    ],
                };
                let transition =
                    crate::material_transition::resolved_region_transition(region, parameter);
                let distance = match &membership_predicates[override_index] {
                    Some(predicate) => {
                        if predicate.contains(coords).map_err(|err| err.to_string())? {
                            -1.0
                        } else {
                            1.0
                        }
                    }
                    None => signed_distance_to_region_shape(coords, &region.shape)?,
                };
                transition_weight(distance, transition, sampling.spacing_at(point_index))?
            } else {
                1.0
            };
            if weight > 0.0 {
                active_at_point.push((priority, weight, policy, source_id.clone(), override_index));
            }
        }
        if active_at_point.is_empty() {
            resolved_axes.push(base_unit);
        } else {
            let candidates = active_at_point
                .iter()
                .map(|entry| RegionConflictCandidate {
                    region_id: entry.3.clone(),
                    priority: entry.0,
                    policy: entry.2,
                })
                .collect::<Vec<_>>();
            let resolution = resolve_region_conflict(&candidates).map_err(|reason| {
                format!(
                    "region-owned material parameter conflict: overlapping regions assign different values for {parameter:?}; {reason}"
                )
            })?;
            if resolution.policy == fullmag_ir::RegionConflictPolicyIR::MinMeshSizeWins {
                return Err(
                    "region-owned material parameter conflict: min_mesh_size_wins is only valid for mesh-size ownership".to_string()
                );
            }
            let selected = active_at_point
                .iter()
                .find(|entry| entry.3.as_str() == resolution.winner_region_id.as_str())
                .expect("resolver winner must be one of the active candidates");
            let target = match &prepared[selected.4] {
                PreparedAxisSource::Constant(u) => *u,
                PreparedAxisSource::Sampled(vals) => {
                    let base = point_index * 3;
                    normalize_unit_vec3(
                        [vals[base], vals[base + 1], vals[base + 2]],
                        &format!("{parameter:?} sampled vector"),
                    )?
                }
                PreparedAxisSource::Resolved(vals) => vals[point_index],
            };
            let w = selected.1;
            let final_axis = if w >= 1.0 {
                target
            } else {
                normalize_unit_vec3(
                    [
                        (1.0 - w) * base_unit[0] + w * target[0],
                        (1.0 - w) * base_unit[1] + w * target[1],
                        (1.0 - w) * base_unit[2] + w * target[2],
                    ],
                    &format!("blended {parameter:?}"),
                )?
            };
            resolved_axes.push(final_axis);
        }
    }
    Ok(resolved_axes)
}

fn validate_resolved_parameter_value(
    parameter: MaterialParameterNameIR,
    value: f64,
    allow_zero_ms: bool,
) -> Result<(), String> {
    if !value.is_finite() {
        return Err(format!(
            "resolved region-owned material parameter {:?} must be finite",
            parameter
        ));
    }
    let valid = match parameter {
        MaterialParameterNameIR::Ms => {
            if allow_zero_ms {
                value >= 0.0
            } else {
                value > 0.0
            }
        }
        MaterialParameterNameIR::Aex
        | MaterialParameterNameIR::AexPerp
        | MaterialParameterNameIR::Alpha => value >= 0.0,
        MaterialParameterNameIR::Tc => value > 0.0,
        _ => true,
    };
    if valid {
        Ok(())
    } else {
        Err(format!(
            "resolved region-owned material parameter {:?} has invalid value {}",
            parameter, value
        ))
    }
}

fn universe_bounds(problem: &ProblemIR) -> Option<[f64; 6]> {
    let universe = problem
        .problem_meta
        .runtime_metadata
        .get("study_universe")?
        .as_object()?;
    let size = universe.get("size")?.as_array()?;
    let center = universe.get("center")?.as_array()?;
    let size = [
        size.first()?.as_f64()?,
        size.get(1)?.as_f64()?,
        size.get(2)?.as_f64()?,
    ];
    let center = [
        center.first()?.as_f64()?,
        center.get(1)?.as_f64()?,
        center.get(2)?.as_f64()?,
    ];
    if !size.iter().all(|value| value.is_finite() && *value > 0.0)
        || !center.iter().all(|value| value.is_finite())
    {
        return None;
    }
    Some([
        center[0] - 0.5 * size[0],
        center[1] - 0.5 * size[1],
        center[2] - 0.5 * size[2],
        center[0] + 0.5 * size[0],
        center[1] + 0.5 * size[1],
        center[2] + 0.5 * size[2],
    ])
}

pub(crate) const BOHR_MAGNETON_J_PER_T: f64 = 9.274_010_078_3e-24;

/// Kuz'min analytical spontaneous magnetization m_e(T / Tc) for T < Tc, 0.0 for T >= Tc.
pub(crate) fn evaluate_kuzmin_me(tau: f64, kuzmin_s: f64, kuzmin_beta: f64) -> f64 {
    if !tau.is_finite() || tau >= 1.0 {
        return 0.0;
    }
    if tau <= 0.0 {
        return 1.0;
    }
    let inner = (1.0 - kuzmin_s * tau.powf(1.5) - (1.0 - kuzmin_s) * tau.powf(2.5)).max(0.0);
    if inner <= 0.0 {
        0.0
    } else {
        inner.powf(kuzmin_beta)
    }
}

/// Resolve the bath temperature for Callen-Callen / Kuz'min scaling.
pub(crate) fn resolve_thermodynamic_temperature_k(
    problem: &ProblemIR,
    law: &fullmag_ir::StrainThermodynamicLawIR,
) -> Result<f64, String> {
    let temp = law.temperature_k.or(problem.temperature).unwrap_or(0.0);
    if !temp.is_finite() || temp < 0.0 {
        return Err(format!(
            "thermodynamics.scaling temperature must be finite and >= 0 K, got {temp}"
        ));
    }
    Ok(temp)
}

/// Compute 18-neighbor conservative FDM vdW exchange monotonicity diagnostic
/// (`min_axial_margin = min_{i,a} (A_aa(i) - sum_{b!=a} |A_ab(i)| * dx_a / dx_b)`).
pub(crate) fn compute_fdm_vdw_monotonicity(
    a_par: &[f64],
    a_perp: &[f64],
    normals: &[[f64; 3]],
    cell_size: [f64; 3],
    active_mask: Option<&[bool]>,
) -> fullmag_ir::FdmVdwExchangeMonotonicityIR {
    let mut min_axial_margin = f64::INFINITY;
    let mut violating_cell_count = 0usize;
    let n = a_par.len().min(a_perp.len()).min(normals.len());
    for idx in 0..n {
        if active_mask.is_some_and(|m| !m[idx]) {
            continue;
        }
        let n_raw = normals[idx];
        let norm = (n_raw[0] * n_raw[0] + n_raw[1] * n_raw[1] + n_raw[2] * n_raw[2]).sqrt();
        let u = if norm > 1.0e-12 {
            [n_raw[0] / norm, n_raw[1] / norm, n_raw[2] / norm]
        } else {
            [0.0, 0.0, 1.0]
        };
        let ap = a_par[idx];
        let az = a_perp[idx];
        let mut a_ten = [[0.0_f64; 3]; 3];
        for a in 0..3 {
            for b in 0..3 {
                let delta_ab = if a == b { 1.0 } else { 0.0 };
                a_ten[a][b] = ap * (delta_ab - u[a] * u[b]) + az * (u[a] * u[b]);
            }
        }
        let mut cell_min = f64::INFINITY;
        for a in 0..3 {
            let mut margin = a_ten[a][a];
            for b in 0..3 {
                if b != a {
                    margin -= a_ten[a][b].abs() * (cell_size[a] / cell_size[b]);
                }
            }
            cell_min = cell_min.min(margin);
        }
        if cell_min < -1.0e-18 {
            violating_cell_count += 1;
        }
        min_axial_margin = min_axial_margin.min(cell_min);
    }
    if !min_axial_margin.is_finite() {
        min_axial_margin = 0.0;
    }
    fullmag_ir::FdmVdwExchangeMonotonicityIR {
        min_axial_margin,
        monotonic_all_nonnegative: violating_cell_count == 0 && min_axial_margin >= -1.0e-18,
        violating_cell_count,
    }
}

/// Evaluate analytical monopole + dipole tip field H_tip(r; r_tip) [A/m] (eq-vdw-mfm-kernel-and-tip)
/// lowered into static `ResolvedMaskFieldTermBasisIR` entries for both FEM and FDM lanes.
/// When periodic axes are supplied (`Some(period_m)`), applies minimum-image wrapping plus symmetric
/// periodic image summation (`n in [-4, 4]`) so periodic seam nodes/faces match identically.
#[inline]
fn periodic_image_taper(abs_r: f64, r_cut: f64) -> f64 {
    let s = abs_r / r_cut;
    if s <= 0.5 {
        1.0
    } else if s >= 1.0 {
        0.0
    } else {
        let t = 2.0 * s - 1.0;
        1.0 - t * t * t * (10.0 + t * (-15.0 + 6.0 * t))
    }
}

fn canonicalize_field_over_periodic_node_pairs(
    field_xyz: &mut [[f64; 3]],
    periodic_node_pairs: &[fullmag_ir::MeshPeriodicNodePairIR],
) {
    let n = field_xyz.len();
    if n == 0 || periodic_node_pairs.is_empty() {
        return;
    }
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    let mut has_any_pair = false;
    for pair in periodic_node_pairs {
        let a = pair.node_a as usize;
        let b = pair.node_b as usize;
        if a < n && b < n && a != b {
            let ra = find(&mut parent, a);
            let rb = find(&mut parent, b);
            if ra != rb {
                if ra < rb {
                    parent[rb] = ra;
                } else {
                    parent[ra] = rb;
                }
            }
            has_any_pair = true;
        }
    }
    if !has_any_pair {
        return;
    }
    let mut sums: Vec<[f64; 3]> = vec![[0.0; 3]; n];
    let mut counts: Vec<usize> = vec![0; n];
    for idx in 0..n {
        let root = find(&mut parent, idx);
        sums[root][0] += field_xyz[idx][0];
        sums[root][1] += field_xyz[idx][1];
        sums[root][2] += field_xyz[idx][2];
        counts[root] += 1;
    }
    for idx in 0..n {
        let root = find(&mut parent, idx);
        let count = counts[root];
        if count > 1 {
            let inv = 1.0 / (count as f64);
            field_xyz[idx] = [
                sums[root][0] * inv,
                sums[root][1] * inv,
                sums[root][2] * inv,
            ];
        }
    }
}

pub(crate) fn resolve_dipolar_tip_field_bases(
    problem: &ProblemIR,
    points_m: &[[f64; 3]],
    active_mask: Option<&[bool]>,
    periodic_periods_m: [Option<f64>; 3],
    periodic_node_pairs: &[fullmag_ir::MeshPeriodicNodePairIR],
) -> Result<Vec<fullmag_ir::ResolvedMaskFieldTermBasisIR>, String> {
    use sha2::{Digest, Sha256};

    const INV_4PI: f64 = 1.0 / (4.0 * std::f64::consts::PI);
    const STATIC_TIME_PROGRAM: [f64; 3] = [1.0, 1.0, 0.0];
    const PBC_IMAGES: i32 = 8;

    let mut bases = Vec::new();
    for (term_idx, term) in problem.energy_terms.iter().enumerate() {
        let fullmag_ir::EnergyTermIR::DipolarTipField {
            id,
            position_m,
            moment_am2,
            monopole_am,
        } = term
        else {
            continue;
        };
        let drive_id = id
            .clone()
            .unwrap_or_else(|| format!("dipolar_tip_field_{term_idx}"));
        let periods: [Option<f64>; 3] =
            std::array::from_fn(|ax| periodic_periods_m[ax].filter(|&p| p > 0.0));
        let r_cuts: [Option<f64>; 3] = periods.map(|p_opt| p_opt.map(|p| (PBC_IMAGES as f64) * p));
        // For any wrapped u in [0, L], k in -(PBC_IMAGES + 1)..=PBC_IMAGES covers the
        // entire open taper support (-PBC_IMAGES * L, +PBC_IMAGES * L) with zero branch cut.
        let nx_range = if periods[0].is_some() {
            -(PBC_IMAGES + 1)..=PBC_IMAGES
        } else {
            0..=0
        };
        let ny_range = if periods[1].is_some() {
            -(PBC_IMAGES + 1)..=PBC_IMAGES
        } else {
            0..=0
        };
        let nz_range = if periods[2].is_some() {
            -(PBC_IMAGES + 1)..=PBC_IMAGES
        } else {
            0..=0
        };

        let mut field_xyz = vec![[0.0_f64; 3]; points_m.len()];

        for (i, &p) in points_m.iter().enumerate() {
            if active_mask.is_some_and(|mask| !mask[i]) {
                continue;
            }
            // Euclidean-wrap onto [0, L) on periodic axes and sum with a smooth C^2 taper
            // so periodic boundaries have zero half-period branch cut and exact periodicity.
            let mut base_r = [
                p[0] - position_m[0],
                p[1] - position_m[1],
                p[2] - position_m[2],
            ];
            for ax in 0..3 {
                if let Some(period) = periods[ax] {
                    base_r[ax] = base_r[ax].rem_euclid(period);
                }
            }
            let mut hx = 0.0_f64;
            let mut hy = 0.0_f64;
            let mut hz = 0.0_f64;
            for ix in nx_range.clone() {
                let rx = base_r[0] + (ix as f64) * periods[0].unwrap_or(0.0);
                let wx = r_cuts[0].map_or(1.0, |rc| periodic_image_taper(rx.abs(), rc));
                if wx == 0.0 {
                    continue;
                }
                for iy in ny_range.clone() {
                    let ry = base_r[1] + (iy as f64) * periods[1].unwrap_or(0.0);
                    let wy = r_cuts[1].map_or(1.0, |rc| periodic_image_taper(ry.abs(), rc));
                    if wy == 0.0 {
                        continue;
                    }
                    let wxy = wx * wy;
                    for iz in nz_range.clone() {
                        let rz = base_r[2] + (iz as f64) * periods[2].unwrap_or(0.0);
                        let wz = r_cuts[2].map_or(1.0, |rc| periodic_image_taper(rz.abs(), rc));
                        let w = wxy * wz;
                        if w == 0.0 {
                            continue;
                        }
                        let r2 = rx * rx + ry * ry + rz * rz;
                        if r2 <= 1.0e-24 {
                            return Err(format!(
                                "dipolar_tip_field '{drive_id}' position {position_m:?} coincides with magnetic sample point {p:?} (r <= 1e-12 m)"
                            ));
                        }
                        let r = r2.sqrt();
                        let inv_r3 = 1.0 / (r2 * r);
                        let inv_r5 = inv_r3 / r2;
                        let m_dot_r = moment_am2[0] * rx + moment_am2[1] * ry + moment_am2[2] * rz;
                        let coeff = w * INV_4PI;
                        hx += coeff * (monopole_am * rx * inv_r3 + 3.0 * m_dot_r * rx * inv_r5 - moment_am2[0] * inv_r3);
                        hy += coeff * (monopole_am * ry * inv_r3 + 3.0 * m_dot_r * ry * inv_r5 - moment_am2[1] * inv_r3);
                        hz += coeff * (monopole_am * rz * inv_r3 + 3.0 * m_dot_r * rz * inv_r5 - moment_am2[2] * inv_r3);
                    }
                }
            }
            if !hx.is_finite() || !hy.is_finite() || !hz.is_finite() {
                return Err(format!(
                    "dipolar_tip_field '{drive_id}' produced non-finite field at {p:?}"
                ));
            }
            field_xyz[i] = [hx, hy, hz];
        }

        canonicalize_field_over_periodic_node_pairs(&mut field_xyz, periodic_node_pairs);

        let mut hasher = Sha256::new();
        hasher.update(drive_id.as_bytes());
        for c in position_m {
            hasher.update(c.to_le_bytes());
        }
        for c in moment_am2 {
            hasher.update(c.to_le_bytes());
        }
        hasher.update(monopole_am.to_le_bytes());
        for h in &field_xyz {
            hasher.update(h[0].to_le_bytes());
            hasher.update(h[1].to_le_bytes());
            hasher.update(h[2].to_le_bytes());
        }

        let signature = format!("{:x}", hasher.finalize());
        bases.push(fullmag_ir::ResolvedMaskFieldTermBasisIR {
            drive_id,
            term_index: 0,
            time_origin: fullmag_ir::FieldTimeOriginIR::StageLocal,
            time_expression: "1.0".to_string(),
            time_program: STATIC_TIME_PROGRAM.to_vec(),
            time_dependent: false,
            field_xyz,
            projection_signature: signature,
        });
    }
    Ok(bases)
}

pub(crate) fn resolve_llb_plan(
    problem: &ProblemIR,
    scalar_tc_fallback: Option<f64>,
    tc_field: Option<Vec<f64>>,
    precision: fullmag_ir::ExecutionPrecision,
) -> Result<Option<fullmag_ir::ResolvedLlbPlanIR>, String> {
    let Some(fullmag_ir::DynamicsIR::Llb {
        temperature_k,
        spin_s,
        lambda_damp,
        mu_at,
        stochastic,
        thermal_seed,
        m_reg,
        ..
    }) = problem.study.optional_dynamics()
    else {
        return Ok(None);
    };
    if precision != fullmag_ir::ExecutionPrecision::Double {
        return Err(
            "llb_requires_fp64: LLB dynamics requires execution_precision='double'; FP32 is rejected fail-closed"
                .to_string(),
        );
    }
    let resolved_tc = scalar_tc_fallback
        .or_else(|| {
            problem
                .thermodynamics
                .as_ref()
                .and_then(|t| t.scaling.as_ref().map(|s| s.tc0_k))
        })
        .or_else(|| tc_field.as_ref().and_then(|v| v.first().copied()))
        .ok_or_else(|| {
            "llb_missing_curie_temperature: LLB dynamics requires material.curie_temperature (Tc), Material.Tc_field, or thermodynamics.scaling.tc0_k"
                .to_string()
        })?;
    if !resolved_tc.is_finite() || resolved_tc <= 0.0 {
        return Err(format!(
            "llb_invalid_curie_temperature: Curie temperature Tc must be finite and > 0 K, got {resolved_tc}"
        ));
    }
    let resolved_mu_at = mu_at.unwrap_or(2.0 * BOHR_MAGNETON_J_PER_T * (*spin_s));
    Ok(Some(fullmag_ir::ResolvedLlbPlanIR {
        temperature_k: *temperature_k,
        spin_s: *spin_s,
        lambda_damp: *lambda_damp,
        mu_at: resolved_mu_at,
        stochastic: *stochastic,
        thermal_seed: *thermal_seed,
        m_reg: *m_reg,
        curie_temperature_k: resolved_tc,
        curie_temperature_field: tc_field,
    }))
}

#[path = "spatial_absorber.rs"]
mod spatial_absorber;
use spatial_absorber::apply_absorbing_boundary_layer;
pub use spatial_absorber::validate_absorbing_region_boundary;

pub(crate) fn build_material_field_plans(
    problem: &ProblemIR,
    owner_id: &str,
    location: MaterialFieldLocationIR,
) -> Vec<MaterialFieldPlan> {
    build_material_field_plans_for_owners(problem, owner_id, &[owner_id], location)
}

pub(crate) fn build_material_field_plans_for_owners(
    problem: &ProblemIR,
    owner_id: &str,
    owner_names: &[&str],
    location: MaterialFieldLocationIR,
) -> Vec<MaterialFieldPlan> {
    let mut plans = Vec::new();
    let parameters = [
        MaterialParameterNameIR::Ms,
        MaterialParameterNameIR::Aex,
        MaterialParameterNameIR::AexPerp,
        MaterialParameterNameIR::Alpha,
        MaterialParameterNameIR::Ku1,
        MaterialParameterNameIR::Ku2,
        MaterialParameterNameIR::AnisotropyAxis,
        MaterialParameterNameIR::Dind,
        MaterialParameterNameIR::Tc,
    ];

    let enabled_regions = problem
        .object_regions
        .iter()
        .filter(|r| r.enabled && owner_names.contains(&r.owner_object.as_str()))
        .collect::<Vec<_>>();

    for param in parameters {
        let has_overrides = enabled_regions
            .iter()
            .any(|r| r.material_overrides.iter().any(|o| o.parameter == param));
        let has_assignments = problem
            .material_parameter_fields
            .iter()
            .any(|f| owner_names.contains(&f.owner_object.as_str()) && f.parameter == param);

        if has_overrides || has_assignments {
            let mut source_kind = MaterialFieldSourceKind::Override;
            let mut requires_sampling = false;
            let mut requires_mesh_revision = false;

            for r in &enabled_regions {
                for o in &r.material_overrides {
                    if o.parameter == param {
                        if !matches!(o.value, MaterialParameterFieldIR::Constant { .. }) {
                            source_kind = MaterialFieldSourceKind::Gradient;
                            requires_sampling = true;
                        }
                        match crate::material_transition::resolved_region_transition(r, param) {
                            crate::material_transition::ResolvedMaterialTransition::MeshRelative {
                                ..
                            } => {
                                requires_sampling = true;
                                requires_mesh_revision = true;
                            }
                            crate::material_transition::ResolvedMaterialTransition::Metric {
                                ..
                            } => {
                                requires_sampling = true;
                            }
                            crate::material_transition::ResolvedMaterialTransition::Sharp
                            | crate::material_transition::ResolvedMaterialTransition::None => {}
                        }
                    }
                }
            }
            for f in &problem.material_parameter_fields {
                if owner_names.contains(&f.owner_object.as_str()) && f.parameter == param {
                    if !matches!(f.value, MaterialParameterFieldIR::Constant { .. }) {
                        source_kind = MaterialFieldSourceKind::Gradient;
                        requires_sampling = true;
                    }
                    if let Some(region_id) = f.region_id.as_deref() {
                        if let Some(region) = enabled_regions
                            .iter()
                            .find(|region| region.region_id == region_id)
                        {
                            match crate::material_transition::resolved_region_transition(
                                region, param,
                            ) {
                                crate::material_transition::ResolvedMaterialTransition::MeshRelative {
                                    ..
                                } => {
                                    requires_sampling = true;
                                    requires_mesh_revision = true;
                                }
                                crate::material_transition::ResolvedMaterialTransition::Metric {
                                    ..
                                } => {
                                    requires_sampling = true;
                                }
                                crate::material_transition::ResolvedMaterialTransition::Sharp
                                | crate::material_transition::ResolvedMaterialTransition::None => {}
                            }
                        }
                    }
                }
            }

            plans.push(MaterialFieldPlan {
                object_id: owner_id.to_string(),
                parameter: param,
                source_kind,
                realization_location: location,
                requires_sampling,
                requires_mesh_revision,
                warnings: Vec::new(),
                realization_method: None,
                statistics: None,
            });
        }
    }
    plans
}

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_ir::{AbsorbingBoundaryFaceIR, AbsorbingBoundaryFrameIR, AbsorbingBoundaryLayerIR, AbsorbingBoundaryProfileIR};

    fn layer(profile: AbsorbingBoundaryProfileIR) -> AbsorbingBoundaryLayerIR {
        AbsorbingBoundaryLayerIR {
            total_width_m: 4.0,
            ramp_width_m: 2.0,
            max_damping: 0.5,
            faces: vec![AbsorbingBoundaryFaceIR::XPlus],
            profile,
            frame: AbsorbingBoundaryFrameIR::Object,
            expression: None,
        }
    }

    #[test]
    fn absorbing_boundary_uses_smootherstep_and_adds_to_base_alpha() {
        let mut problem = ProblemIR::bootstrap_example();
        problem.magnets[0].absorbing_boundary =
            Some(layer(AbsorbingBoundaryProfileIR::Smootherstep).into());
        let points = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [3.0, 0.0, 0.0],
            [4.0, 0.0, 0.0],
        ];
        let values = resolve_spatial_parameter(
            &problem,
            "strip",
            MaterialParameterNameIR::Alpha,
            0.1,
            &points,
            MaterialSampling::Cells { spacing: 1.0, active_mask: None },
            [0.0, 0.0, 0.0],
        )
        .expect("alpha profile should resolve");
        assert_eq!(values[0], 0.1);
        assert!((values[1] - 0.35).abs() < 1e-12);
        assert!((values[2] - 0.6).abs() < 1e-12);
        assert!((values[3] - 0.6).abs() < 1e-12);
    }

    #[test]
    fn absorbing_boundary_profiles_materialize_ramp_and_plateau() {
        use AbsorbingBoundaryProfileIR::{Custom, Logarithmic, Tanh};

        let points = [
            [0.0, 0.0, 0.0],
            [6.0, 0.0, 0.0],
            [7.0, 0.0, 0.0],
            [9.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
        ];
        let mut problem = ProblemIR::bootstrap_example();
        for (profile, expression, midpoint) in [
            (Logarithmic, None, 5.5_f64.ln() / 10.0_f64.ln()),
            (Tanh, None, 0.5),
            (Custom, Some("u**3"), 0.125),
        ] {
            let mut config = layer(profile);
            config.expression = expression.map(str::to_string);
            problem.magnets[0].absorbing_boundary = Some(config.into());
            let mut values = [0.1; 5];
            apply_absorbing_boundary_layer(&problem, "strip", &mut values, &points, None, [0.0; 3])
                .expect("profile should materialize");
            assert_eq!(values[0], 0.1);
            assert_eq!(values[1], 0.1);
            assert!((values[2] - (0.1 + 0.5 * midpoint)).abs() < 1e-12);
            assert_eq!(values[3..], [0.6, 0.6]);
        }
    }

    #[test]
    fn absorbing_boundary_checks_unprobed_sample_during_materialization() {
        let mut problem = ProblemIR::bootstrap_example();
        let mut config = layer(AbsorbingBoundaryProfileIR::Custom);
        // A dyadic pole lies exactly between the validation samples.
        config.expression = Some("u*(u-0.009765625)/(u-0.009765625)".into());
        config.compile_profile().expect("probe should pass");
        config.total_width_m = 1.0;
        config.ramp_width_m = 1.0;
        config.faces = vec![AbsorbingBoundaryFaceIR::XMinus];
        problem.magnets[0].absorbing_boundary = Some(config.into());
        let mut values = [0.1; 2];
        let points = [[0.0, 0.0, 0.0], [507.0 / 512.0, 0.0, 0.0]];
        let error = apply_absorbing_boundary_layer(&problem, "strip", &mut values, &points, None, [0.0; 3])
            .unwrap_err();
        assert!(error.contains("expression is undefined"));
    }

    fn alpha_function_assignment(
        frame: &str,
        outputs: &str,
    ) -> fullmag_ir::MaterialParameterAssignmentIR {
        serde_json::from_value(serde_json::json!({
            "assignment_id": "strip:object:alpha", "owner_object": "strip", "parameter": "alpha",
            "value": {"kind": "function", "frame": frame, "function": {
                "expression_version": "field_expr.v1",
                "parameters": [{"name": "a0", "value": 0.02}, {"name": "g", "value": 0.01}],
                "outputs": [outputs]}}
        }))
        .unwrap()
    }

    #[test]
    fn function_field_is_sampled_in_its_frame_at_cells_and_nodes() {
        let points: [[f64; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 2.0, 0.0], [3.0, 0.0, 1.0]];
        let translation: [f64; 3] = [1.0, -1.0, 0.0];
        for (frame, origin) in [("object", translation), ("world", [0.0; 3])] {
            let mut problem = ProblemIR::bootstrap_example();
            problem
                .material_parameter_fields
                .push(alpha_function_assignment(frame, "a0 + g*x + g*y**2"));
            let expected: Vec<f64> = points
                .iter()
                .map(|p| {
                    let (x, y) = (p[0] - origin[0], p[1] - origin[1]);
                    0.02 + 0.01 * x + 0.01 * y.powf(2.0)
                })
                .collect();
            for sampling in [
                MaterialSampling::Cells { spacing: 1.0, active_mask: None },
                MaterialSampling::Nodes { spacings: &[1.0; 3] },
            ] {
                let values = resolve_spatial_parameter(
                    &problem,
                    "strip",
                    MaterialParameterNameIR::Alpha,
                    0.5,
                    &points,
                    sampling,
                    translation,
                )
                .expect("function alpha should resolve");
                // The field replaces the base value through `base + w (value - base)`.
                for (value, expected) in values.iter().zip(&expected) {
                    assert!((value - expected).abs() < 1e-15, "frame {frame}: {value} {expected}");
                }
            }
        }
    }

    #[test]
    fn absorbing_boundary_adds_on_top_of_a_function_field() {
        let mut problem = ProblemIR::bootstrap_example();
        problem
            .material_parameter_fields
            .push(alpha_function_assignment("object", "a0 + g*x"));
        problem.magnets[0].absorbing_boundary =
            Some(layer(AbsorbingBoundaryProfileIR::Smootherstep).into());
        let points = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [3.0, 0.0, 0.0], [4.0, 0.0, 0.0]];
        let values = resolve_spatial_parameter(
            &problem,
            "strip",
            MaterialParameterNameIR::Alpha,
            0.1,
            &points,
            MaterialSampling::Cells { spacing: 1.0, active_mask: None },
            [0.0; 3],
        )
        .unwrap();
        // Increments of the smootherstep layer from the test above: 0, 0.25, 0.5, 0.5.
        for (index, added) in [0.0, 0.25, 0.5, 0.5].into_iter().enumerate() {
            let field = 0.02 + 0.01 * points[index][0];
            assert!((values[index] - (field + added)).abs() < 1e-12, "{index}: {}", values[index]);
        }
    }

    #[test]
    fn function_field_values_are_checked_against_the_parameter_range() {
        let mut problem = ProblemIR::bootstrap_example();
        problem
            .material_parameter_fields
            .push(alpha_function_assignment("object", "a0 - g*x"));
        let error = resolve_spatial_parameter(
            &problem,
            "strip",
            MaterialParameterNameIR::Alpha,
            0.1,
            &[[1.0, 0.0, 0.0], [3.0, 0.0, 0.0]],
            MaterialSampling::Cells { spacing: 1.0, active_mask: None },
            [0.0; 3],
        )
        .unwrap_err();
        assert!(
            error.contains("Alpha has invalid value")
                && error.contains("function field assignment:strip:object:alpha")
                && error.contains("[3.0, 0.0, 0.0]"),
            "{error}"
        );

        let mut problem = ProblemIR::bootstrap_example();
        problem
            .material_parameter_fields
            .push(alpha_function_assignment("object", "a0 + 1/(x - 1)"));
        let error = resolve_spatial_parameter(
            &problem,
            "strip",
            MaterialParameterNameIR::Alpha,
            0.1,
            &[[1.0, 0.0, 0.0]],
            MaterialSampling::Cells { spacing: 1.0, active_mask: None },
            [0.0; 3],
        )
        .unwrap_err();
        assert!(error.contains("must be finite"), "{error}");
    }

    #[test]
    fn absorbing_boundary_combines_faces_by_maximum() {
        let mut problem = ProblemIR::bootstrap_example();
        let mut config = layer(AbsorbingBoundaryProfileIR::Linear);
        config.faces = vec![
            AbsorbingBoundaryFaceIR::XPlus,
            AbsorbingBoundaryFaceIR::YPlus,
        ];
        problem.magnets[0].absorbing_boundary = Some(config.into());
        let points = vec![[4.0, 4.0, 0.0]];
        let values = resolve_spatial_parameter(
            &problem,
            "strip",
            MaterialParameterNameIR::Alpha,
            0.1,
            &points,
            MaterialSampling::Cells { spacing: 1.0, active_mask: None },
            [0.0, 0.0, 0.0],
        )
        .expect("corner profile should resolve");
        assert!((values[0] - 0.6).abs() < 1e-12);
    }
}

#[cfg(test)]
#[path = "material_audit_tests.rs"]
mod material_audit_tests;
