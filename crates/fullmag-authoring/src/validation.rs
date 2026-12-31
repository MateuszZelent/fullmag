use crate::{
    CurrentTransportModel, KnownSceneCurrentTransport, KnownSceneOerstedField,
    KnownSceneSpinTorque, PrescribedSotFormulaVersion, SceneChargeBoundary,
    SceneChargePotentialGauge, SceneDocument, SceneExchangeBiasInterface, SceneExternalCircuit,
    SceneFdmDiscretizationState, SceneInterfacialAnisotropy, SceneOerstedField,
    SceneOerstedTimeDependence, ScenePrescribedSotDrive, SceneReactionLength, SceneRegionRef,
    SceneSpinBoundary, SceneSpinInterface, SceneSpinTorque, SceneSpinTransport,
    SceneSpinTransportMode, SceneStructuredCurrentClosure, SceneSurfaceRef, SceneSurfaceSelector,
    SceneTimeEnvelope, SceneTransportCoupling, SceneTunnelBarrier, SceneTunnelRefreshMode,
    ScriptBuilderMagneticInteractionKind, SlonczewskiFormulaVersion, StudyPipelineDocument,
    StudyPipelineNode,
};
use fullmag_ir::{
    CouplingEndpointIR, CouplingIR, CouplingKindIR, CouplingParametersIR, DriveActivationIR,
    ExchangeCouplingModeIR, ExecutionOriginKindIR, FieldSpatialProfileIR, FieldTargetIR,
    MaterialParameterAssignmentIR, MaterialParameterFieldIR, MaterialParameterNameIR,
    MaterialTransitionSpecIR, MeshIR, MonitorTargetIR, ObjectRegionIR, RegionFrameIR,
    RegionMeshPolicyIR, RegionShapeIR,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{Display, Formatter};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneDocumentValidationError {
    pub message: String,
}

impl SceneDocumentValidationError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl Display for SceneDocumentValidationError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SceneDocumentValidationError {}

fn validate_stage_execution_intent(
    values: &BTreeMap<String, Value>,
    path: &str,
) -> Result<(), SceneDocumentValidationError> {
    for key in ["interactive_session_requested", "wait_for_solve"] {
        if let Some(value) = values.get(key) {
            if !value.is_boolean() {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path}.{key} must be a boolean"
                )));
            }
        }
    }
    Ok(())
}

fn validate_execution_profile_intent(
    study: &crate::SceneStudyState,
) -> Result<(), SceneDocumentValidationError> {
    if study.execution_profile.is_none() && !study.execution_layers.is_empty() {
        return Err(SceneDocumentValidationError::new(
            "study.execution_layers require study.execution_profile",
        ));
    }

    if let Some(profile) = study.execution_profile.as_ref() {
        profile.validate().map_err(|error| {
            SceneDocumentValidationError::new(format!(
                "study.execution_profile is invalid: {error}"
            ))
        })?;
    }

    for (index, layer) in study.execution_layers.iter().enumerate() {
        layer.origin.validate().map_err(|error| {
            SceneDocumentValidationError::new(format!(
                "study.execution_layers[{index}].origin is invalid: {error}"
            ))
        })?;
        if matches!(
            layer.origin.kind,
            ExecutionOriginKindIR::ProductDefault | ExecutionOriginKindIR::Profile
        ) {
            return Err(SceneDocumentValidationError::new(format!(
                "study.execution_layers[{index}].origin.kind must identify an authored request layer"
            )));
        }
    }

    if study.execution_profile.is_some() {
        validate_profile_change_device_stages(study)?;
    }

    Ok(())
}

fn validate_profile_change_device_stages(
    study: &crate::SceneStudyState,
) -> Result<(), SceneDocumentValidationError> {
    for (index, stage) in study.stages.iter().enumerate() {
        if stage.kind.trim().eq_ignore_ascii_case("change_device")
            || stage
                .entrypoint_kind
                .trim()
                .eq_ignore_ascii_case("flat_change_device")
        {
            return Err(execution_profile_change_device_stage_error(&format!(
                "study.stages[{index}]"
            )));
        }
    }

    if let Some(pipeline) = study.study_pipeline.as_ref() {
        validate_profile_change_device_pipeline_nodes(
            &pipeline.nodes,
            "study.study_pipeline.nodes",
        )?;
    }

    Ok(())
}

fn validate_profile_change_device_pipeline_nodes(
    nodes: &[StudyPipelineNode],
    path: &str,
) -> Result<(), SceneDocumentValidationError> {
    for (index, node) in nodes.iter().enumerate() {
        let node_path = format!("{path}[{index}]");
        match node {
            StudyPipelineNode::Primitive(node)
                if node.stage_kind == crate::StudyPrimitiveStageKind::ChangeDevice
                    || node
                        .payload
                        .get("kind")
                        .and_then(Value::as_str)
                        .is_some_and(|kind| kind.eq_ignore_ascii_case("change_device")) =>
            {
                return Err(execution_profile_change_device_stage_error(&node_path));
            }
            // MacroStageNode is a leaf with a macro kind/config, not nested child nodes.
            StudyPipelineNode::Primitive(_) | StudyPipelineNode::Macro(_) => {}
            StudyPipelineNode::Group(group) => {
                validate_profile_change_device_pipeline_nodes(
                    &group.children,
                    &format!("{node_path}.children"),
                )?;
            }
            StudyPipelineNode::Sweep(sweep) => {
                validate_profile_change_device_pipeline_nodes(
                    &sweep.children,
                    &format!("{node_path}.children"),
                )?;
            }
        }
    }
    Ok(())
}

fn execution_profile_change_device_stage_error(path: &str) -> SceneDocumentValidationError {
    SceneDocumentValidationError::new(format!(
        "execution_profile_change_device_stage_conflict: {path} cannot change the device while study.execution_profile is bound; declare per-step execution through canonical StudyPlan layers/references instead of change_device stages"
    ))
}

pub fn validate_scene_document(scene: &SceneDocument) -> Result<(), SceneDocumentValidationError> {
    validate_scene_document_with_mode(scene, true)
}

/// Validates the structural authoring contract without requiring solve assets.
///
/// A scratch scene is allowed to persist a geometry draft before the user has
/// created and assigned its material and initial magnetization. The strict
/// validator above remains the execution/export gate for a complete model.
pub fn validate_scene_document_for_authoring(
    scene: &SceneDocument,
) -> Result<(), SceneDocumentValidationError> {
    validate_scene_document_with_mode(scene, false)
}

fn materialized_profile_request(
    study: &crate::SceneStudyState,
) -> Result<Option<fullmag_ir::ExecutionRequestIR>, SceneDocumentValidationError> {
    study.execution_profile.as_ref().map(|profile| {
        fullmag_ir::materialize_execution_request(
            Some(profile.clone()),
            study.execution_layers.clone(),
        )
        .map(|materialized| materialized.requested)
        .map_err(|error| {
            SceneDocumentValidationError::new(format!(
                "study.execution_profile materialization is invalid: {error}"
            ))
        })
    }).transpose()
}

fn validate_scene_document_with_mode(
    scene: &SceneDocument,
    require_solve_refs: bool,
) -> Result<(), SceneDocumentValidationError> {
    if scene.version != "scene.v1" && scene.version != "scene.v2" {
        return Err(SceneDocumentValidationError::new(format!(
            "unsupported SceneDocument version '{}'",
            scene.version
        )));
    }
    if scene.version == "scene.v1" {
        validate_scene_v1_has_no_region_owned_payloads(scene)?;
    }
    validate_execution_profile_intent(&scene.study)?;
    if scene.study.fem_p2_formulation.is_some() && scene.study.fem_magnetization_order != Some(2) {
        return Err(SceneDocumentValidationError::new(
            "study.fem_p2_formulation requires study.fem_magnetization_order=2",
        ));
    }
    if scene.study.fem_magnetization_order.is_some() || scene.study.fem_geometry_order.is_some() {
        if scene.study.fem_magnetization_order.is_some_and(|order| !matches!(order, 1 | 2)) {
            return Err(SceneDocumentValidationError::new(
                "study.fem_magnetization_order must be 1 (P1) or 2 (P2)",
            ));
        }
        let setting = if scene.study.fem_magnetization_order.is_some() {
            "study.fem_magnetization_order"
        } else {
            "study.fem_geometry_order"
        };
        let profile = materialized_profile_request(&scene.study)?;
        let explicit_fem = profile.as_ref().map_or_else(
            || scene.study.requested_backend.eq_ignore_ascii_case("fem"),
            |request| request.backend == fullmag_ir::BackendTarget::Fem,
        );
        if !explicit_fem {
            return Err(SceneDocumentValidationError::new(
                format!("{setting} requires an explicit FEM backend"),
            ));
        }
        if scene.study.shared_domain_mesh.order.is_some_and(|value| value != 1)
            || scene.study.mesh_defaults.order.is_some_and(|value| value != 1)
            || scene.objects.iter().any(|object| {
                object.object_mesh.iter().chain(&object.mesh_override)
                    .any(|mesh| mesh.order.is_some_and(|value| value != 1))
            })
        {
            return Err(SceneDocumentValidationError::new(
                format!("{setting} requires Tet4 connectivity (mesh order=1)"),
            ));
        }
        let cpu_double = profile.as_ref().map_or_else(
            || scene.study.requested_device.eq_ignore_ascii_case("cpu")
                && scene.study.requested_precision.eq_ignore_ascii_case("double"),
            |request| request.device == fullmag_ir::ExecutionDevice::Cpu
                && request.precision == fullmag_ir::ExecutionPrecision::Double,
        );
        if scene.study.fem_magnetization_order == Some(2) && !cpu_double {
            return Err(SceneDocumentValidationError::new(
                "study.fem_magnetization_order=2 requires explicit FEM CPU double precision",
            ));
        }
    }
    if let Some(automatic) = &scene.study.automatic_mesh {
        automatic.validate().map_err(|error| {
            SceneDocumentValidationError::new(format!("study.automatic_mesh: {error}"))
        })?;
        if scene.study.requested_backend.eq_ignore_ascii_case("fdm")
            || scene.study.requested_backend.eq_ignore_ascii_case("hybrid")
        {
            return Err(SceneDocumentValidationError::new(
                "study.automatic_mesh requires FEM execution",
            ));
        }
        for id in &automatic.body_object_ids {
            if !scene.objects.iter().any(|object| object.id == *id && object.role == "magnet") {
                return Err(SceneDocumentValidationError::new(format!(
                    "study.automatic_mesh references unknown magnetic object '{id}'"
                )));
            }
        }
        if require_solve_refs && automatic.airbox.is_some() && !scene.study.demag_enabled {
            return Err(SceneDocumentValidationError::new(
                "study.automatic_mesh.airbox requires enabled Poisson demagnetization",
            ));
        }
    }
    if scene.study.fem_bb_preconditioner.is_some() {
        if !scene.study.requested_backend.eq_ignore_ascii_case("fem")
            || !scene.study.requested_device.eq_ignore_ascii_case("gpu")
        {
            return Err(SceneDocumentValidationError::new(
                "study.fem_bb_preconditioner requires explicit FEM GPU execution",
            ));
        }
        if let Some(pipeline) = &scene.study.study_pipeline {
            let value = serde_json::to_value(pipeline).map_err(|error|
                SceneDocumentValidationError::new(error.to_string()))?;
            if !fullmag_ir::bb_pipeline::is_gpu_bb_only_pipeline(&value) {
                return Err(SceneDocumentValidationError::new(
                    "study.fem_bb_preconditioner requires a canonical BB-only pipeline",
                ));
            }
        }
        for stage in &scene.study.stages {
            if stage.extra.get("enabled") == Some(&Value::Bool(false)) {
                continue;
            }
            if !stage.kind.eq_ignore_ascii_case("relax")
                || stage.relax_algorithm != "projected_gradient_bb"
            {
                return Err(SceneDocumentValidationError::new(
                    "study.fem_bb_preconditioner requires projected_gradient_bb relaxation",
                ));
            }
        }
    }

    if let Some(resources) = &scene.study.compute_resources {
        resources.validate().map_err(|errors| {
            SceneDocumentValidationError::new(format!(
                "study.compute_resources is invalid: {}",
                errors.join("; ")
            ))
        })?;
    }
    if let Some(Some(thermal)) = &scene.study.thermal_noise {
        thermal.validate().map_err(SceneDocumentValidationError::new)?;
    }
    if let Some(Some(dynamics)) = &scene.study.dynamics {
        dynamics.validate().map_err(SceneDocumentValidationError::new)?;
    }
    if let Some(Some(thermodynamics)) = &scene.study.thermodynamics {
        thermodynamics
            .validate()
            .map_err(SceneDocumentValidationError::new)?;
    }
    if let Some(reference) = &scene.study.fem_domain_mesh {
        if scene.study.requested_backend.eq_ignore_ascii_case("fdm") {
            return Err(SceneDocumentValidationError::new(
                "study.fem_domain_mesh requires a FEM execution request",
            ));
        }
        if reference.source.trim() != reference.source
            || !reference.source.ends_with(".fullmag-mesh")
            || reference.source.contains(['\\', ':', '\0'])
            || reference
                .source
                .split('/')
                .any(|part| part.is_empty() || matches!(part, "." | ".."))
        {
            return Err(SceneDocumentValidationError::new(
                "study.fem_domain_mesh.source must be a relative .fullmag-mesh asset path",
            ));
        }
        if reference.sha256.len() != 64
            || !reference
                .sha256
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(SceneDocumentValidationError::new(
                "study.fem_domain_mesh.sha256 must be a lowercase SHA-256 digest",
            ));
        }
    }
    validate_dmi_scope_exclusivity(scene)?;
    if !matches!(
        scene.study.requested_mode.as_str(),
        "" | "strict" | "extended" | "hybrid"
    ) {
        return Err(SceneDocumentValidationError::new(format!(
            "study.requested_mode must be 'strict', 'extended', or 'hybrid'; got '{}'",
            scene.study.requested_mode
        )));
    }
    scene
        .study
        .parallel_execution
        .validate()
        .map_err(SceneDocumentValidationError::new)?;
    if scene.study.parallel_execution.mode == fullmag_ir::ParallelExecutionModeIR::Adaptive {
        let explicit_fem_cpu = if let Some(request) = materialized_profile_request(&scene.study)? {
            request.backend == fullmag_ir::BackendTarget::Fem
                && request.device == fullmag_ir::ExecutionDevice::Cpu
        } else {
            scene.study.requested_backend.eq_ignore_ascii_case("fem")
                && scene.study.requested_device.eq_ignore_ascii_case("cpu")
        };
        if !explicit_fem_cpu {
            return Err(SceneDocumentValidationError::new(concat!(
                "unsupported parallel_execution realization: adaptive mode requires ",
                "effective requested_backend='fem' and requested_device='cpu' for independent eigen k execution",
            )));
        }
    }
    if let Some(Some(pbc)) = &scene.study.pbc {
        if pbc.demag != fullmag_ir::FdmDemagPeriodicityIR::TruncatedImages
            && pbc.image_counts.is_some()
        {
            return Err(SceneDocumentValidationError::new(
                "study.pbc.image_counts require demag='truncated_images'",
            ));
        }
        if pbc.demag == fullmag_ir::FdmDemagPeriodicityIR::PeriodicAirboxK0
            && (!pbc.has_any_periodic() || !pbc.axes.contains(&fullmag_ir::AxisBoundary::Open))
        {
            return Err(SceneDocumentValidationError::new(
                "study.pbc.demag='periodic_airbox_k0' requires one or two periodic axes and at least one open axis",
            ));
        }
    }
    validate_solver_state(&scene.study.solver, false, "study.solver")?;
    validate_fdm_discretization(scene.study.fdm.as_ref())?;
    let fdm_lane = scene.study.requested_backend.eq_ignore_ascii_case("fdm")
        || scene
            .study
            .backend
            .as_deref()
            .is_some_and(|backend| backend.eq_ignore_ascii_case("fdm"));
    if fdm_lane && scene.study.demag_realization.is_some() {
        return Err(SceneDocumentValidationError::new(
            "FDM demag strategy must be stored under study.fdm.demag, not demag_realization",
        ));
    }
    for (index, stage) in scene.study.stages.iter().enumerate() {
        validate_stage_execution_intent(&stage.extra, &format!("study.stages[{index}]"))?;
        let builder_stage = stage.to_script_builder();
        validate_stage_solver_state(&builder_stage, index)?;
    }

    let mut object_ids = BTreeSet::new();
    let mut material_ids = BTreeSet::new();
    let mut magnetization_ids = BTreeSet::new();

    for material in &scene.materials {
        if let Some(source) = &material.source {
            crate::validate_material_source(source).map_err(SceneDocumentValidationError::new)?;
        }
        if material.id.trim().is_empty() {
            return Err(SceneDocumentValidationError::new(
                "scene material ids must not be empty",
            ));
        }
        if !material_ids.insert(material.id.clone()) {
            return Err(SceneDocumentValidationError::new(format!(
                "duplicate scene material id '{}'",
                material.id
            )));
        }
    }

    for asset in &scene.magnetization_assets {
        if asset.id.trim().is_empty() {
            return Err(SceneDocumentValidationError::new(
                "magnetization asset ids must not be empty",
            ));
        }
        if !matches!(
            asset.kind.as_str(),
            "uniform" | "random" | "random_seeded" | "file" | "sampled" | "preset_texture"
        ) {
            return Err(SceneDocumentValidationError::new(format!(
                "unsupported magnetization asset kind '{}'",
                asset.kind
            )));
        }
        if !magnetization_ids.insert(asset.id.clone()) {
            return Err(SceneDocumentValidationError::new(format!(
                "duplicate magnetization asset id '{}'",
                asset.id
            )));
        }
    }

    if let Some(source) = scene.study.shared_domain_mesh_source.as_ref() {
        if matches!(source, crate::ScriptBuilderSharedDomainMeshSource::Explicit { .. })
            && scene.study.requested_backend == "fdm" {
            return Err(SceneDocumentValidationError::new("explicit shared domain source requires FEM"));
        }
        crate::validate_shared_domain_mesh_source(source, &scene.objects)?;
    }
    let mut geometry_keys = std::collections::BTreeSet::new();
    for object in &scene.objects {
        if matches!(object.geometry.geometry_kind.as_str(), "Woodpile" | "woodpile") {
            let invalid = |message: String| {
                SceneDocumentValidationError::new(format!("object '{}': {message}", object.id))
            };
            let spec = fullmag_ir::WoodpileSpecIR::from_parameters(&object.geometry.geometry_params)
                .map_err(&invalid)?;
            if require_solve_refs {
                spec.validate_topology().map_err(&invalid)?;
                if scene.study.requested_backend.eq_ignore_ascii_case("fdm")
                    || scene.study.requested_backend.eq_ignore_ascii_case("hybrid")
                {
                    return Err(invalid("Woodpile requires FEM execution".into()));
                }
            }
        }
        let key = object.geometry.geometry_name.clone().unwrap_or_else(|| {
            if object.role == "magnet" {
                format!("{}_geom", crate::adapters::builder_geometry_name_for_object(object))
            } else {
                crate::adapters::builder_geometry_name_for_object(object)
            }
        });
        if key.is_empty() || key.trim() != key || !geometry_keys.insert(key.clone()) {
            return Err(SceneDocumentValidationError::new(format!(
                "empty, whitespace or duplicate geometry key '{key}'"
            )));
        }
        if let Some(layer) = &object.absorbing_boundary {
            let mut errors = Vec::new();
            fullmag_ir::validate_absorbing_boundary_config(
                &format!("object '{}'.absorbing_boundary", object.id),
                layer,
                &mut errors,
            );
            for id in layer.referenced_regions() {
                if !object.regions.iter().any(|region| region.region_id == id) {
                    errors.push(format!(
                        "object '{}'.absorbing_boundary refers to missing region '{id}'",
                        object.id
                    ));
                }
            }
            if !errors.is_empty() {
                return Err(SceneDocumentValidationError::new(errors.join("\n")));
            }
        }
        if let Some(reference) = &object.geometry.source_asset {
            if object.geometry.geometry_kind != "ImportedGeometry" {
                return Err(SceneDocumentValidationError::new(format!(
                    "object '{}' source_asset requires ImportedGeometry", object.id
                )));
            }
            reference.validate().map_err(|error| {
                SceneDocumentValidationError::new(format!("object '{}': {error}", object.id))
            })?;
        }
        if object.id.trim().is_empty() {
            return Err(SceneDocumentValidationError::new(
                "scene object ids must not be empty",
            ));
        }
        if !object_ids.insert(object.id.clone()) {
            return Err(SceneDocumentValidationError::new(format!(
                "duplicate scene object id '{}'",
                object.id
            )));
        }
        crate::local_mesh_rules::validate_object_rules(scene, object, require_solve_refs, fdm_lane)
            .map_err(|message| SceneDocumentValidationError::new(format!(
                "object '{}'.object_mesh: {message}", object.id
            )))?;
        if let Some(mesh) = object.object_mesh.as_ref() {
            validate_requested_layered_mesh(
                &format!("object '{}'.object_mesh", object.id),
                mesh,
                scene.study.requested_mode != "extended",
            )?;
        }
        if let Some(mesh) = object.mesh_override.as_ref() {
            validate_requested_layered_mesh(
                &format!("object '{}'.mesh_override", object.id),
                mesh,
                scene.study.requested_mode != "extended",
            )?;
        }
        let requires_magnetic_refs = require_solve_refs && object.role == "magnet";
        if (requires_magnetic_refs || !object.material_ref.trim().is_empty())
            && !material_ids.contains(&object.material_ref)
        {
            return Err(SceneDocumentValidationError::new(format!(
                "object '{}' references missing material '{}'",
                object.id, object.material_ref
            )));
        }
        if !object.material_ref.trim().is_empty() {
            if let Some(material) = scene
                .materials
                .iter()
                .find(|entry| entry.id == object.material_ref)
            {
                crate::validate_scene_object_role_material_class(
                    &object.role,
                    material.material_class,
                )
                .map_err(|reason| {
                    SceneDocumentValidationError::new(format!(
                        "object '{}' (role='{}') references incompatible material '{}' (material_class='{}'): {reason}",
                        object.id,
                        object.role,
                        material.id,
                        material.material_class.as_str()
                    ))
                })?;
            }
        }
        let magnetization_ref = object
            .magnetization_ref
            .as_ref()
            .filter(|reference| !reference.trim().is_empty());
        match magnetization_ref {
            Some(reference) if !magnetization_ids.contains(reference) => {
                return Err(SceneDocumentValidationError::new(format!(
                    "object '{}' references missing magnetization asset '{}'",
                    object.id, reference
                )));
            }
            None if requires_magnetic_refs => {
                return Err(SceneDocumentValidationError::new(format!(
                    "object '{}' must reference a magnetization asset",
                    object.id
                )));
            }
            _ => {}
        }
    }
    validate_region_owned_scene_payloads(scene, &object_ids)?;
    validate_spin_authoring(scene, &object_ids)?;
    validate_mtj_authoring(scene, &object_ids)?;
    validate_scene_mechanics(scene, &object_ids)?;

    if let Some(document) = &scene.study.study_pipeline {
        validate_study_pipeline_document(document)?;
    }
    validate_scene_field_drives(scene, &object_ids)?;
    validate_scene_planar_monitors(scene, &object_ids)?;
    validate_scene_texture_monitors(scene, &object_ids)?;
    validate_scene_postprocessing_definitions(scene)?;
    validate_scene_magnetization_constraints(scene, &object_ids)?;

    Ok(())
}

fn validate_scene_mechanics(
    scene: &SceneDocument,
    object_ids: &BTreeSet<String>,
) -> Result<(), SceneDocumentValidationError> {
    let known_object_ids: BTreeSet<&str> = object_ids.iter().map(String::as_str).collect();
    let ferromagnet_object_ids: BTreeSet<&str> = scene
        .objects
        .iter()
        .filter(|object| object.role == "magnet")
        .map(|object| object.id.as_str())
        .collect();
    let object_region_ids: BTreeSet<(&str, &str)> = scene
        .objects
        .iter()
        .flat_map(|object| {
            object
                .regions
                .iter()
                .map(move |region| (object.id.as_str(), region.region_id.as_str()))
        })
        .collect();
    let mut errors = Vec::new();
    fullmag_ir::validate_v2_mechanics_components(
        &scene.elasticity_modules,
        &scene.magnetoelastic_modules,
        &scene.acoustic_drives,
        &scene.mechanical_bcs,
        None,
        &known_object_ids,
        &ferromagnet_object_ids,
        &object_region_ids,
        &mut errors,
    );
    fullmag_ir::validate_v22_mechanics_extensions(
        &scene.elasticity_modules,
        &scene.mechanical_interfaces,
        &known_object_ids,
        &mut errors,
    );
    fullmag_ir::validate_v2_piezoelectric_components(
        &scene.elasticity_modules,
        &scene.piezoelectric_modules,
        &scene.electric_bcs,
        &known_object_ids,
        &mut errors,
    );
    if ferromagnet_object_ids.is_empty() && !scene.elasticity_modules.is_empty() {
        // Pure-phonon (elastic_only) fail-closed checks: forbid magnetic state, interactions,
        // antennas, transports, and non-solid elasticity targets.
        let has_magnetic_material = scene.materials.iter().any(|material| {
            material.material_class != crate::MaterialClass::ElasticSolid
                || material.properties.has_magnetic_fields()
        });
        if has_magnetic_material {
            errors.push("elastic_only scene forbids magnetic materials".to_string());
        }
        if !scene.magnetization_assets.is_empty() {
            errors.push("elastic_only scene forbids magnetization_assets".to_string());
        }
        if scene.study.exchange_enabled {
            errors.push("elastic_only scene forbids exchange_enabled=true".to_string());
        }
        if scene.study.demag_enabled {
            errors.push("elastic_only scene forbids demag_enabled=true".to_string());
        }
        if scene
            .study
            .external_field
            .is_some_and(|h| h.iter().any(|&v| v != 0.0))
        {
            errors.push("elastic_only scene forbids nonzero external_field".to_string());
        }
        if scene
            .study
            .rotated_interfacial_dmi
            .is_some_and(|d| d != 0.0)
        {
            errors.push("elastic_only scene forbids rotated_interfacial_dmi".to_string());
        }
        if !scene.field_drives.drives.is_empty() || !scene.field_drives.mask_drives.is_empty() {
            errors.push("elastic_only scene forbids magnetic field_drives".to_string());
        }
        if !scene.spin_torques.is_empty() || !scene.oersted_fields.is_empty() {
            errors.push("elastic_only scene forbids spin_torques and oersted_fields".to_string());
        }
        if !scene.antenna_port_modes.is_empty()
            || !scene.antenna_field_solve_stages.is_empty()
            || !scene.antenna_target_projections.is_empty()
            || !scene.solved_antenna_drives.is_empty()
            || !scene.antenna_spectrum_requests.is_empty()
        {
            errors.push("elastic_only scene forbids antenna definitions or stages".to_string());
        }
        if !scene.current_transports.is_empty() || !scene.spin_transports.is_empty() {
            errors.push("elastic_only scene forbids current_transports and spin_transports".to_string());
        }
        if !scene.tunnel_barriers.is_empty()
            || !scene.exchange_bias_interfaces.is_empty()
            || !scene.interfacial_anisotropies.is_empty()
            || !scene.external_circuits.is_empty()
            || scene.objects.iter().any(|object| !object.voronoi_fields.is_empty())
        {
            errors.push(
                "elastic_only scene forbids MTJ interfaces, external_circuits, and voronoi_fields"
                    .to_string(),
            );
        }
        for module in &scene.elasticity_modules {
            let target_is_solid = scene
                .objects
                .iter()
                .find(|object| object.id == module.object_id)
                .is_some_and(|object| object.role == "solid");
            if !target_is_solid {
                errors.push(format!(
                    "elastic_only scene requires elasticity module '{}' to target an object with role='solid' (object_id='{}')",
                    module.id, module.object_id
                ));
            }
        }
    }
    if !errors.is_empty() {
        return Err(SceneDocumentValidationError::new(errors.join("\n")));
    }
    Ok(())
}

fn validate_dmi_scope_exclusivity(
    scene: &SceneDocument,
) -> Result<(), SceneDocumentValidationError> {
    // SceneDocument currently has no periodicity field, so its magnetic
    // boundary is conservatively treated as open.  The FDM planner remains
    // the source of truth for the fully-periodic exception once PBC is in IR.
    if scene
        .study
        .rotated_interfacial_dmi
        .is_some_and(|d| d != 0.0)
        && !scene.study.exchange_enabled
    {
        return Err(SceneDocumentValidationError::new(
            "RotatedInterfacialDmi with open magnetic boundaries requires Exchange for the coupled natural boundary condition",
        ));
    }
    if let Some(ids) = &scene.study.rotated_interfacial_dmi_object_ids {
        let mut seen = BTreeSet::new();
        if scene.study.rotated_interfacial_dmi.is_none() || ids.is_empty() {
            return Err(SceneDocumentValidationError::new("rotated_interfacial_dmi_object_ids requires a D coefficient and nonempty scope"));
        }
        for id in ids {
            if id.trim().is_empty() || !seen.insert(id) || !crate::scene_solve_objects(scene).any(|object| object.id == *id) {
                return Err(SceneDocumentValidationError::new("rotated_interfacial_dmi_object_ids must reference unique existing objects"));
            }
        }
    }
    let mut conflicts = BTreeSet::new();
    for object in &scene.objects {
        let mut interfacial_present = false;
        let mut interfacial_enabled = false;
        let mut bulk_present = false;
        let mut bulk_enabled = false;
        for interaction in &object.physics_stack {
            match interaction.kind {
                ScriptBuilderMagneticInteractionKind::RotatedInterfacialDmi => {
                    return Err(SceneDocumentValidationError::new(
                        "rotated_interfacial_dmi is study-scoped and cannot appear in object physics_stack",
                    ));
                }
                ScriptBuilderMagneticInteractionKind::InterfacialDmi => {
                    interfacial_present = true;
                    interfacial_enabled = interaction.enabled;
                    if let Some(params) = interaction.params.as_ref() {
                        if let Some(normal) = params.get("interface_normal") {
                            validate_unit_axis_value(normal, "interfacial_dmi.interface_normal")?;
                        }
                        if let Some(normal_field_value) =
                            params.get("interface_normal_field").filter(|v| !v.is_null())
                        {
                            let scene_field: crate::SceneMaterialParameterField =
                                serde_json::from_value(normal_field_value.clone()).map_err(
                                    |err| {
                                        SceneDocumentValidationError::new(format!(
                                            "interfacial_dmi.interface_normal_field is invalid: {err}"
                                        ))
                                    },
                                )?;
                            let ir_field: MaterialParameterFieldIR = scene_field.into();
                            validate_material_parameter_field(
                                "interfacial_dmi.interface_normal_field",
                                MaterialParameterNameIR::DmiInterfaceNormal,
                                &ir_field,
                            )?;
                        }
                    }
                }
                ScriptBuilderMagneticInteractionKind::UniaxialAnisotropy => {
                    if let Some(axis_field_value) = interaction
                        .params
                        .as_ref()
                        .and_then(|params| params.get("axis_field"))
                        .filter(|v| !v.is_null())
                    {
                        let scene_field: crate::SceneMaterialParameterField =
                            serde_json::from_value(axis_field_value.clone()).map_err(|err| {
                                SceneDocumentValidationError::new(format!(
                                    "uniaxial_anisotropy.axis_field is invalid: {err}"
                                ))
                            })?;
                        let ir_field: MaterialParameterFieldIR = scene_field.into();
                        validate_material_parameter_field(
                            "uniaxial_anisotropy.axis_field",
                            MaterialParameterNameIR::AnisotropyAxis,
                            &ir_field,
                        )?;
                    }
                }
                ScriptBuilderMagneticInteractionKind::BulkDmi => {
                    bulk_present = true;
                    bulk_enabled = interaction.enabled;
                }
                ScriptBuilderMagneticInteractionKind::CubicAnisotropy => {
                    if let Some(params) = interaction.params.as_ref().and_then(|v| v.as_object()) {
                        let c1 = match params.get("axis1") {
                            Some(value) => validate_unit_axis_value(value, "cubic_anisotropy.axis1")?,
                            None => [1.0, 0.0, 0.0],
                        };
                        let c2 = match params.get("axis2") {
                            Some(value) => validate_unit_axis_value(value, "cubic_anisotropy.axis2")?,
                            None => [0.0, 1.0, 0.0],
                        };
                        let dot = c1[0] * c2[0] + c1[1] * c2[1] + c1[2] * c2[2];
                        if dot.abs() >= 1e-6 {
                            return Err(SceneDocumentValidationError::new(
                                "cubic_anisotropy axis1 and axis2 must be orthogonal (|c1·c2| / (||c1|| ||c2||) < 1e-6)",
                            ));
                        }
                    }
                }
                _ => {}
            }
        }

        if object.role != "magnet" {
            continue;
        }
        let material = scene
            .materials
            .iter()
            .find(|material| material.id == object.material_ref);
        if !interfacial_present {
            interfacial_enabled = material
                .and_then(|material| material.properties.dind)
                .is_some_and(|value| value != 0.0);
        }
        if !bulk_present {
            bulk_enabled = material
                .and_then(|material| material.properties.dbulk)
                .is_some_and(|value| value != 0.0);
        }
        if scene.study.rotated_interfacial_dmi.is_none() {
            continue;
        }
        if interfacial_enabled {
            conflicts.insert("interfacial_dmi");
        }
        if bulk_enabled {
            conflicts.insert("bulk_dmi");
        }
    }

    if conflicts.is_empty() {
        return Ok(());
    }

    Err(SceneDocumentValidationError::new(format!(
        "rotated_interfacial_dmi is study-scoped and cannot coexist with active object-scoped {}",
        conflicts.into_iter().collect::<Vec<_>>().join(", ")
    )))
}

fn validate_unit_axis_value(
    value: &serde_json::Value,
    field: &str,
) -> Result<[f64; 3], SceneDocumentValidationError> {
    let Some(arr) = value.as_array() else {
        return Err(SceneDocumentValidationError::new(format!(
            "{field} must be a 3-element numeric vector"
        )));
    };
    if arr.len() != 3 {
        return Err(SceneDocumentValidationError::new(format!(
            "{field} must contain exactly 3 components"
        )));
    }
    let mut out = [0.0; 3];
    for (idx, item) in arr.iter().enumerate() {
        let Some(v) = item.as_f64() else {
            return Err(SceneDocumentValidationError::new(format!(
                "{field}[{idx}] must be a finite number"
            )));
        };
        if !v.is_finite() {
            return Err(SceneDocumentValidationError::new(format!(
                "{field}[{idx}] must be finite"
            )));
        }
        out[idx] = v;
    }
    let norm = (out[0] * out[0] + out[1] * out[1] + out[2] * out[2]).sqrt();
    if norm <= 1e-12 {
        return Err(SceneDocumentValidationError::new(format!(
            "{field} must have nonzero norm"
        )));
    }
    Ok([out[0] / norm, out[1] / norm, out[2] / norm])
}

fn validate_scene_magnetization_constraints(
    scene: &SceneDocument,
    object_ids: &BTreeSet<String>,
) -> Result<(), SceneDocumentValidationError> {
    let region_ids = scene.objects.iter().flat_map(|object| {
        object
            .regions
            .iter()
            .map(move |region| (object.id.clone(), region.region_id.clone()))
    });
    let context =
        fullmag_ir::SelectionValidationContext::new(object_ids.iter().cloned(), region_ids);
    fullmag_ir::validate_selection_definitions_with_context(
        &scene.selections,
        fullmag_ir::SelectionLimits::default(),
        &context,
    )
    .map_err(|errors| SceneDocumentValidationError::new(errors.join("\n")))?;

    let mut known_stage_ids = BTreeSet::new();
    if let Some(pipeline) = &scene.study.study_pipeline {
        collect_stage_ids(&pipeline.nodes, &mut known_stage_ids);
    }

    let mut constraint_ids = BTreeSet::new();
    for (index, constraint) in scene.magnetization_constraints.iter().enumerate() {
        let frozen = constraint.frozen_spins();
        let path = format!("magnetization_constraints[{index}]");
        if frozen.schema_version != fullmag_ir::FROZEN_SPINS_SCHEMA_VERSION {
            return Err(SceneDocumentValidationError::new(format!(
                "{path}.schema_version must be '{}'",
                fullmag_ir::FROZEN_SPINS_SCHEMA_VERSION
            )));
        }
        if frozen.id.trim().is_empty() || !constraint_ids.insert(frozen.id.as_str()) {
            return Err(SceneDocumentValidationError::new(format!(
                "{path}.id must be non-empty and unique"
            )));
        }
        if frozen.name.trim().is_empty() {
            return Err(SceneDocumentValidationError::new(format!(
                "{path}.name must not be empty"
            )));
        }
        if let fullmag_ir::FrozenReferencePolicyIR::ExplicitFieldAsset { asset_id } =
            &frozen.reference
        {
            if asset_id.trim().is_empty() {
                return Err(SceneDocumentValidationError::new(format!(
                    "frozen_reference_asset_invalid: {path}.reference.asset_id must not be empty"
                )));
            }
        }
        if let fullmag_ir::ConstraintActivationIR::StageIds { stage_ids } = &frozen.activation {
            let unique = stage_ids.iter().collect::<BTreeSet<_>>();
            if stage_ids.is_empty()
                || stage_ids.iter().any(|stage_id| stage_id.trim().is_empty())
                || unique.len() != stage_ids.len()
            {
                return Err(SceneDocumentValidationError::new(format!(
                    "frozen_activation_stage_ids_invalid: {path}.activation.stage_ids must be non-empty and unique"
                )));
            }
            if let Some(stage_id) = stage_ids
                .iter()
                .find(|stage_id| !known_stage_ids.contains(stage_id.as_str()))
            {
                return Err(SceneDocumentValidationError::new(format!(
                    "frozen_activation_stage_unknown: {path} activation stage id '{stage_id}' does not exist"
                )));
            }
        }
        if matches!(
            frozen.membership,
            fullmag_ir::SelectionMembershipPolicyIR::Static {}
        ) && fullmag_ir::selection_is_state_dependent(&frozen.selector, &scene.selections)
        {
            return Err(SceneDocumentValidationError::new(format!(
                "frozen_membership_static_state_dependent: {path}.membership cannot be static for a state-dependent selector"
            )));
        }
        let mut synthetic_index = index;
        let synthetic_id = loop {
            let candidate = format!("__scene_constraint_{synthetic_index}");
            if scene
                .selections
                .iter()
                .all(|definition| definition.id != candidate)
            {
                break candidate;
            }
            synthetic_index = synthetic_index.saturating_add(1);
        };
        let mut definitions = scene.selections.clone();
        definitions.push(fullmag_ir::SelectionDefinitionIR::new(
            synthetic_id,
            frozen.selector.clone(),
        ));
        fullmag_ir::validate_selection_definitions_with_context(
            &definitions,
            fullmag_ir::SelectionLimits::default(),
            &context,
        )
        .map_err(|errors| SceneDocumentValidationError::new(errors.join("\n")))?;
    }
    Ok(())
}

fn validate_fdm_discretization(
    fdm: Option<&SceneFdmDiscretizationState>,
) -> Result<(), SceneDocumentValidationError> {
    let Some(fdm) = fdm else {
        return Ok(());
    };
    if fdm
        .grid_shape
        .is_some_and(|shape| shape.iter().any(|count| *count == 0))
    {
        return Err(SceneDocumentValidationError::new(
            "study.fdm.grid_shape values must be positive",
        ));
    }
    if let Some(cell) = fdm.default_cell {
        if cell.iter().any(|value| !value.is_finite() || *value <= 0.0) {
            return Err(SceneDocumentValidationError::new(
                "study.fdm.default_cell values must be finite and positive",
            ));
        }
    }
    for (object_id, grid) in &fdm.per_object_grid {
        if grid
            .cell
            .iter()
            .any(|value| !value.is_finite() || *value <= 0.0)
        {
            return Err(SceneDocumentValidationError::new(format!(
                "study.fdm.per_object_grid['{object_id}'].cell values must be finite and positive"
            )));
        }
    }
    if let Some(demag) = &fdm.demag {
        if !matches!(
            demag.strategy.as_str(),
            "auto" | "single_grid" | "multilayer_convolution"
        ) {
            return Err(SceneDocumentValidationError::new(format!(
                "study.fdm.demag.strategy '{}' is unsupported",
                demag.strategy
            )));
        }
        if !matches!(demag.mode.as_str(), "auto" | "two_d_stack" | "three_d") {
            return Err(SceneDocumentValidationError::new(format!(
                "study.fdm.demag.mode '{}' is unsupported",
                demag.mode
            )));
        }
        if demag.common_cells.is_some() && demag.common_cells_xy.is_some() {
            return Err(SceneDocumentValidationError::new(
                "study.fdm.demag.common_cells and common_cells_xy are mutually exclusive",
            ));
        }
        if demag
            .common_cells
            .is_some_and(|cells| cells.iter().any(|value| *value == 0))
        {
            return Err(SceneDocumentValidationError::new(
                "study.fdm.demag.common_cells values must be positive",
            ));
        }
        if demag
            .common_cells_xy
            .is_some_and(|cells| cells.iter().any(|value| *value == 0))
        {
            return Err(SceneDocumentValidationError::new(
                "study.fdm.demag.common_cells_xy values must be positive",
            ));
        }
        if demag.mode == "two_d_stack" && demag.common_cells.is_some() {
            return Err(SceneDocumentValidationError::new(
                "study.fdm.demag.common_cells is incompatible with two_d_stack",
            ));
        }
        if demag.mode == "three_d" && demag.common_cells_xy.is_some() {
            return Err(SceneDocumentValidationError::new(
                "study.fdm.demag.common_cells_xy is incompatible with three_d",
            ));
        }
    }
    if let Some(correction) = &fdm.boundary_correction {
        if !matches!(correction.as_str(), "none" | "volume" | "full") {
            return Err(SceneDocumentValidationError::new(format!(
                "study.fdm.boundary_correction '{}' is unsupported",
                correction
            )));
        }
    }
    if let Some(phi_floor) = fdm.boundary_phi_floor {
        if !phi_floor.is_finite() || !(0.0..1.0).contains(&phi_floor) {
            return Err(SceneDocumentValidationError::new(
                "study.fdm.boundary_phi_floor must be finite and in (0, 1)",
            ));
        }
    }
    if let Some(delta_min) = fdm.boundary_delta_min {
        if !delta_min.is_finite() || delta_min < 0.0 {
            return Err(SceneDocumentValidationError::new(
                "study.fdm.boundary_delta_min must be finite and nonnegative",
            ));
        }
    }
    Ok(())
}

fn validate_requested_layered_mesh(
    path: &str,
    mesh: &crate::ScriptBuilderPerGeometryMeshState,
    strict_mode: bool,
) -> Result<(), SceneDocumentValidationError> {
    if mesh
        .through_thickness_elements
        .is_some_and(|layers| layers < 1)
    {
        return Err(SceneDocumentValidationError::new(format!(
            "{path}.through_thickness_elements must be >= 1"
        )));
    }
    if let Some(topology) = mesh.topology.as_deref() {
        if !matches!(topology, "tetrahedral" | "prismatic" | "hexahedral") {
            return Err(SceneDocumentValidationError::new(format!(
                "{path}.topology must be 'tetrahedral', 'prismatic', or 'hexahedral'"
            )));
        }
    }
    if let Some(direction) = mesh.sweep_direction.as_deref() {
        if !matches!(direction, "auto" | "x" | "y" | "z") {
            return Err(SceneDocumentValidationError::new(format!(
                "{path}.sweep_direction must be 'auto', 'x', 'y', or 'z'"
            )));
        }
    }
    if let Some(family) = mesh.element_family.as_deref() {
        if !matches!(family, "prism" | "hex") {
            return Err(SceneDocumentValidationError::new(format!(
                "{path}.element_family must be 'prism' or 'hex'"
            )));
        }
    }
    if let Some(transition) = mesh.transition_policy.as_deref() {
        if !matches!(
            transition,
            "pyramid_to_tetrahedra" | "pure_prism" | "pure_hex" | "reject"
        ) {
            return Err(SceneDocumentValidationError::new(format!(
                "{path}.transition_policy must be 'pyramid_to_tetrahedra', 'pure_prism', 'pure_hex', or 'reject'"
            )));
        }
    }

    if let Some(strategy) = mesh.mesh_strategy.as_deref() {
        if !matches!(
            strategy,
            "auto" | "free_tetrahedral" | "thin_film_tetrahedral" | "swept_prism" | "swept_hex"
        ) {
            return Err(SceneDocumentValidationError::new(format!(
                "{path}.mesh_strategy is unsupported"
            )));
        }
    }
    if let Some(distribution) = mesh.through_thickness_distribution.as_deref() {
        if !matches!(distribution, "fixed" | "linear" | "exponential") {
            return Err(SceneDocumentValidationError::new(format!(
                "{path}.through_thickness_distribution is invalid"
            )));
        }
    }
    if let Some(face) = mesh.sweep_face_meshing.as_deref() {
        if !matches!(face, "triangular" | "quadrilateral") {
            return Err(SceneDocumentValidationError::new(format!(
                "{path}.sweep_face_meshing must be 'triangular' or 'quadrilateral'"
            )));
        }
    }

    if mesh.topology.as_deref() == Some("tetrahedral")
        && (mesh.sweep_direction.is_some()
            || mesh.element_family.is_some()
            || mesh.transition_policy.is_some()
            || mesh.exact_layer_count.is_some())
    {
        return Err(SceneDocumentValidationError::new(format!(
            "{path} tetrahedral topology contradicts swept element intent"
        )));
    }

    let prism_requested = mesh.topology.as_deref() == Some("prismatic")
        || mesh.element_family.as_deref() == Some("prism")
        || mesh.mesh_strategy.as_deref() == Some("swept_prism");
    if prism_requested {
        if mesh.order.is_some_and(|order| order != 1) {
            return Err(SceneDocumentValidationError::new(format!(
                "{path} prismatic mesh supports order=1 only"
            )));
        }
        if strict_mode && mesh.exact_layer_count == Some(false) {
            return Err(SceneDocumentValidationError::new(format!(
                "{path} strict prismatic mesh requires exact_layer_count=true"
            )));
        }
        if mesh
            .through_thickness_distribution
            .as_deref()
            .is_some_and(|distribution| distribution != "fixed")
        {
            return Err(SceneDocumentValidationError::new(format!(
                "{path} strict prismatic mesh requires fixed layer distribution"
            )));
        }
        if mesh
            .sweep_face_meshing
            .as_deref()
            .is_some_and(|face| face != "triangular")
        {
            return Err(SceneDocumentValidationError::new(format!(
                "{path} prismatic mesh requires triangular source faces"
            )));
        }
        if mesh
            .element_family
            .as_deref()
            .is_some_and(|family| family != "prism")
        {
            return Err(SceneDocumentValidationError::new(format!(
                "{path} prismatic topology contradicts non-prism element family"
            )));
        }
        if mesh.mesh_strategy.as_deref() != Some("swept_prism") {
            return Err(SceneDocumentValidationError::new(format!(
                "{path} prism element family requires mesh_strategy='swept_prism'"
            )));
        }
    }

    if mesh.topology.as_deref() == Some("prismatic")
        && !matches!(
            mesh.transition_policy.as_deref(),
            Some("pyramid_to_tetrahedra" | "pure_prism")
        )
    {
        return Err(SceneDocumentValidationError::new(format!(
            "{path} explicit prismatic topology requires pyramid_to_tetrahedra or pure_prism transition"
        )));
    }

    if mesh.element_family.as_deref() == Some("hex")
        || mesh.topology.as_deref() == Some("hexahedral")
    {
        if mesh.order.is_some_and(|order| order != 1) {
            return Err(SceneDocumentValidationError::new(format!(
                "{path} hexahedral mesh supports order=1 only"
            )));
        }
        if mesh.mesh_strategy.as_deref() != Some("swept_hex") {
            return Err(SceneDocumentValidationError::new(format!(
                "{path} hex element family requires mesh_strategy='swept_hex'"
            )));
        }
        if mesh.sweep_face_meshing.as_deref() != Some("quadrilateral") {
            return Err(SceneDocumentValidationError::new(format!(
                "{path} hex element family requires quadrilateral source faces"
            )));
        }
        if let Some(transition @ "pure_prism") = mesh.transition_policy.as_deref() {
            return Err(SceneDocumentValidationError::new(format!(
                "{path} hex element family contradicts {transition} transition"
            )));
        }
        if mesh.topology.as_deref() == Some("hexahedral")
            && !matches!(
                mesh.transition_policy.as_deref(),
                Some("pure_hex" | "pyramid_to_tetrahedra")
            )
        {
            return Err(SceneDocumentValidationError::new(format!(
                "{path} explicit hexahedral topology requires pure_hex or pyramid_to_tetrahedra transition"
            )));
        }
    }

    let layered_requested = matches!(
        mesh.mesh_strategy.as_deref(),
        Some("swept_prism" | "swept_hex")
    ) || mesh.topology.is_some()
        || mesh.sweep_direction.is_some()
        || mesh.element_family.is_some()
        || mesh.transition_policy.is_some()
        || mesh.exact_layer_count.is_some();
    if layered_requested {
        let missing = [
            (
                "through_thickness_elements",
                mesh.through_thickness_elements.is_none(),
            ),
            (
                "through_thickness_distribution",
                mesh.through_thickness_distribution.is_none(),
            ),
            ("sweep_face_meshing", mesh.sweep_face_meshing.is_none()),
            ("sweep_direction", mesh.sweep_direction.is_none()),
            ("element_family", mesh.element_family.is_none()),
            ("transition_policy", mesh.transition_policy.is_none()),
            ("exact_layer_count", mesh.exact_layer_count.is_none()),
        ]
        .into_iter()
        .filter_map(|(name, absent)| absent.then_some(name))
        .collect::<Vec<_>>();
        if !missing.is_empty() {
            return Err(SceneDocumentValidationError::new(format!(
                "{path} layered mesh intent is incomplete: {}",
                missing.join(", ")
            )));
        }
    }

    if mesh
        .boundary_layer_count
        .is_some_and(|count| count < 1)
    {
        return Err(SceneDocumentValidationError::new(format!(
            "{path}.boundary_layer_count must be >= 1"
        )));
    }
    if mesh
        .boundary_layer_stretching
        .is_some_and(|stretching| !stretching.is_finite() || stretching <= 0.0)
    {
        return Err(SceneDocumentValidationError::new(format!(
            "{path}.boundary_layer_stretching must be a positive finite number"
        )));
    }
    let thickness = mesh
        .boundary_layer_thickness
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let has_boundary_layer_spec = mesh.boundary_layer_count.is_some() || thickness.is_some();
    if has_boundary_layer_spec
        && (mesh.boundary_layer_count.is_none()
            || !thickness
                .and_then(|value| value.parse::<f64>().ok())
                .is_some_and(|value| value.is_finite() && value > 0.0))
    {
        return Err(SceneDocumentValidationError::new(format!(
            "{path}.boundary_layer requires both a count and a finite positive thickness"
        )));
    }
    let has_boundary_layer_targets = !mesh.boundary_layer_target_surface_selectors.is_empty()
        || !mesh.boundary_layer_target_surface_tags.is_empty()
        || !mesh.boundary_layer_target_curve_selectors.is_empty()
        || !mesh.boundary_layer_target_curve_tags.is_empty();
    if has_boundary_layer_spec && !has_boundary_layer_targets {
        return Err(SceneDocumentValidationError::new(format!(
            "{path}.boundary_layer requires at least one target surface/curve tag or selector"
        )));
    }
    Ok(())
}

fn validate_scene_planar_monitors(
    scene: &SceneDocument,
    object_ids: &BTreeSet<String>,
) -> Result<(), SceneDocumentValidationError> {
    let region_ids = scene
        .objects
        .iter()
        .flat_map(|object| {
            object
                .regions
                .iter()
                .map(move |region| (object.id.as_str(), region.region_id.as_str()))
        })
        .collect::<BTreeSet<_>>();
    let mut ids = BTreeSet::new();
    let mut names = BTreeSet::new();

    for (index, monitor) in scene.monitors.planar.iter().enumerate() {
        if monitor.id.trim().is_empty() || !ids.insert(monitor.id.as_str()) {
            return Err(SceneDocumentValidationError::new(format!(
                "monitors.planar[{index}] id must be non-empty and unique"
            )));
        }
        if monitor.name.trim().is_empty() || !names.insert(monitor.name.as_str()) {
            return Err(SceneDocumentValidationError::new(format!(
                "monitors.planar[{index}] name must be non-empty and unique"
            )));
        }
        match &monitor.target {
            MonitorTargetIR::MagneticDomain | MonitorTargetIR::Domain => {}
            MonitorTargetIR::Object { object_id } => {
                if !object_ids.contains(object_id) {
                    return Err(SceneDocumentValidationError::new(format!(
                        "monitors.planar[{index}] target object '{object_id}' does not exist"
                    )));
                }
            }
            MonitorTargetIR::Region {
                object_id,
                region_id,
            } => {
                if !region_ids.contains(&(object_id.as_str(), region_id.as_str())) {
                    return Err(SceneDocumentValidationError::new(format!(
                        "monitors.planar[{index}] target region '{object_id}/{region_id}' does not exist"
                    )));
                }
            }
        }
    }
    Ok(())
}

fn validate_scene_texture_monitors(
    scene: &SceneDocument,
    object_ids: &BTreeSet<String>,
) -> Result<(), SceneDocumentValidationError> {
    let mut ids = BTreeSet::new();
    let mut names = BTreeSet::new();
    for (index, monitor) in scene.monitors.textures.iter().enumerate() {
        let label = format!("monitors.textures[{index}]");
        let mut errors = Vec::new();
        monitor.validate_structural(&label, &mut errors);
        if !ids.insert(monitor.monitor_id.as_str()) || !names.insert(monitor.name.as_str()) {
            errors.push(format!("{label} id and name must be unique"));
        }
        if let Some(object_id) = &monitor.object_id {
            if !object_ids.contains(object_id) {
                errors.push(format!("{label} target object '{object_id}' does not exist"));
            }
            if let Some(region_id) = &monitor.support.region_id {
                let found = scene.objects.iter().any(|object| {
                    object.id == *object_id
                        && object.regions.iter().any(|region| region.region_id == *region_id)
                });
                if !found {
                    errors.push(format!("{label} target region '{object_id}/{region_id}' does not exist"));
                }
            }
        } else if monitor.support.region_id.is_some() {
            errors.push(format!("{label} support.region_id requires object_id"));
        }
        if !errors.is_empty() {
            return Err(SceneDocumentValidationError::new(errors.join("; ")));
        }
    }
    Ok(())
}

fn validate_optional_non_empty_id(
    value: Option<&str>,
    field_context: &str,
) -> Result<(), SceneDocumentValidationError> {
    if let Some(raw) = value {
        if raw.trim().is_empty() {
            return Err(SceneDocumentValidationError::new(format!(
                "{field_context} must be non-empty when present"
            )));
        }
    }
    Ok(())
}

fn non_empty_str_field<'a>(
    obj: &'a serde_json::Map<String, Value>,
    keys: &[&str],
) -> Option<&'a str> {
    for key in keys {
        if let Some(val) = obj.get(*key).and_then(Value::as_str) {
            if !val.trim().is_empty() {
                return Some(val);
            }
        }
    }
    None
}

fn has_valid_pin_provenance(obj: &serde_json::Map<String, Value>) -> bool {
    if non_empty_str_field(obj, &["model_id", "modelId"]).is_some()
        && non_empty_str_field(obj, &["model_version", "modelVersion"]).is_some()
    {
        return true;
    }
    if let Some(prov) = obj.get("provenance").and_then(Value::as_object) {
        return non_empty_str_field(prov, &["model_id", "modelId"]).is_some()
            && non_empty_str_field(prov, &["model_version", "modelVersion"]).is_some();
    }
    false
}

fn has_valid_pin_payload_or_artifact(obj: &serde_json::Map<String, Value>) -> bool {
    // 1. Embedded non-empty evaluated values object (e.g. `evaluated_data` / `evaluatedData`).
    for key in ["evaluated_data", "evaluatedData"] {
        if let Some(map) = obj.get(key).and_then(Value::as_object) {
            if !map.is_empty() {
                return true;
            }
        }
    }
    // 2. Embedded non-empty array payload (`branches`, `grids`, `values`, `points`).
    for key in ["branches", "grids", "values", "points"] {
        if let Some(arr) = obj.get(key).and_then(Value::as_array) {
            if !arr.is_empty() {
                return true;
            }
        }
    }
    // 3. Embedded finite scalar measurement (`f0_hz`, `f0Hz`, `value_si`, `valueSi`).
    for key in ["f0_hz", "f0Hz", "value_si", "valueSi"] {
        if let Some(num) = obj.get(key).and_then(Value::as_f64) {
            if num.is_finite() {
                return true;
            }
        }
    }
    // 4. Durable external artifact reference with integrity hash (`artifact_path` + `sha256`).
    let has_artifact_path =
        non_empty_str_field(obj, &["artifact_path", "artifactPath"]).is_some();
    let has_integrity_hash =
        non_empty_str_field(obj, &["sha256", "artifact_sha256", "artifactSha256"]).is_some();
    has_artifact_path && has_integrity_hash
}

/// Validates one analytical reference binding (`link`, `copy`, or `pin`) for
/// strict payload mutual exclusion, stable identity fields, and `pin` integrity.
pub fn validate_analytical_reference_binding(
    binding: &crate::SceneAnalyticalReferenceBinding,
    ref_ctx: &str,
) -> Result<(), SceneDocumentValidationError> {
    if binding.reference_id.trim().is_empty() {
        return Err(SceneDocumentValidationError::new(format!(
            "{ref_ctx}.reference_id must be non-empty"
        )));
    }
    for (field, val) in [
        ("role", binding.role.as_deref()),
        ("quantity_id", binding.quantity_id.as_deref()),
        ("branch_id", binding.branch_id.as_deref()),
        ("mode_id", binding.mode_id.as_deref()),
        ("sample_id", binding.sample_id.as_deref()),
        ("item_id", binding.item_id.as_deref()),
    ] {
        validate_optional_non_empty_id(val, &format!("{ref_ctx}.{field}"))?;
    }
    match binding.binding_mode.as_str() {
        "link" => {
            if !binding
                .target_model_instance_id
                .as_deref()
                .is_some_and(|v| !v.trim().is_empty())
            {
                return Err(SceneDocumentValidationError::new(format!(
                    "{ref_ctx}.target_model_instance_id is required for link bindings"
                )));
            }
            if !binding.copied_config.is_null() || !binding.pinned_snapshot.is_null() {
                return Err(SceneDocumentValidationError::new(format!(
                    "{ref_ctx} link binding must not include copied_config or pinned_snapshot"
                )));
            }
        }
        "copy" => {
            let Some(copied_obj) = binding.copied_config.as_object() else {
                return Err(SceneDocumentValidationError::new(format!(
                    "{ref_ctx}.copied_config must be an object for copy bindings"
                )));
            };
            if non_empty_str_field(copied_obj, &["model_id", "modelId"]).is_none() {
                return Err(SceneDocumentValidationError::new(format!(
                    "{ref_ctx}.copied_config must include a non-empty model_id"
                )));
            }
            if binding.target_model_instance_id.is_some() || !binding.pinned_snapshot.is_null() {
                return Err(SceneDocumentValidationError::new(format!(
                    "{ref_ctx} copy binding must not include target_model_instance_id or pinned_snapshot"
                )));
            }
        }
        "pin" => {
            let Some(pin_obj) = binding.pinned_snapshot.as_object() else {
                return Err(SceneDocumentValidationError::new(format!(
                    "{ref_ctx}.pinned_snapshot must be an object for pin bindings"
                )));
            };
            if binding.target_model_instance_id.is_some() || !binding.copied_config.is_null() {
                return Err(SceneDocumentValidationError::new(format!(
                    "{ref_ctx} pin binding must not include target_model_instance_id or copied_config"
                )));
            }
            if !has_valid_pin_provenance(pin_obj) {
                return Err(SceneDocumentValidationError::new(format!(
                    "{ref_ctx}.pinned_snapshot must declare model_id and model_version (top-level or under provenance)"
                )));
            }
            if !has_valid_pin_payload_or_artifact(pin_obj) {
                return Err(SceneDocumentValidationError::new(format!(
                    "{ref_ctx}.pinned_snapshot must carry evaluated values or an integrity-checked artifact reference"
                )));
            }
        }
        other => {
            return Err(SceneDocumentValidationError::new(format!(
                "{ref_ctx}.binding_mode '{other}' must be one of link, copy, pin"
            )));
        }
    }
    Ok(())
}

/// Validates v1 `data_ref` and v2 `input_refs` (and optional `record_role`) for
/// structural validity and rejects conflicting v1/v2 representations (spec 36 §8).
pub fn validate_postprocessing_data_ref_and_inputs(
    record_role: Option<&str>,
    data_ref: Option<&crate::ScenePostprocessingDataRef>,
    input_refs: &[crate::SceneAnalysisInputRef],
    context: &str,
) -> Result<(), SceneDocumentValidationError> {
    if let Some(role) = record_role {
        if !matches!(
            role,
            "analysis_instance" | "analytical_model_instance" | "analysis_folder"
        ) {
            return Err(SceneDocumentValidationError::new(format!(
                "{context}.record_role '{role}' must be one of analysis_instance, analytical_model_instance, analysis_folder"
            )));
        }
        if matches!(role, "analysis_folder" | "analytical_model_instance") {
            if data_ref.is_some() {
                return Err(SceneDocumentValidationError::new(format!(
                    "{context} conflicting v1/v2 fields: {role} must not carry data_ref"
                )));
            }
            if !input_refs.is_empty() {
                return Err(SceneDocumentValidationError::new(format!(
                    "{context} {role} must not declare input_refs"
                )));
            }
        }
    }

    if let Some(dr) = data_ref {
        for (field, value) in [
            ("data_ref.run_id", &dr.run_id),
            ("data_ref.dataset_id", &dr.dataset_id),
            ("data_ref.dataset_revision", &dr.dataset_revision),
        ] {
            if value.trim().is_empty() {
                return Err(SceneDocumentValidationError::new(format!(
                    "{context} {field} must be non-empty"
                )));
            }
        }
        for (field, value) in [
            ("data_ref.sample_id", dr.sample_id.as_deref()),
            ("data_ref.item_id", dr.item_id.as_deref()),
            ("data_ref.branch_id", dr.branch_id.as_deref()),
            ("data_ref.field_id", dr.field_id.as_deref()),
            ("data_ref.mode_id", dr.mode_id.as_deref()),
        ] {
            validate_optional_non_empty_id(value, &format!("{context}.{field}"))?;
        }
    } else if record_role.is_none() && input_refs.is_empty() {
        return Err(SceneDocumentValidationError::new(format!(
            "{context} data_ref is required when record_role and input_refs are absent"
        )));
    }

    for (input_idx, input_ref) in input_refs.iter().enumerate() {
        let input_ctx = format!("{context}.input_refs[{input_idx}]");
        match input_ref {
            crate::SceneAnalysisInputRef::SourceDataset {
                run_id,
                dataset_id,
                dataset_revision,
                role,
                stage_id,
                source_id,
                source_path,
                sample_id,
                item_id,
                branch_id,
                field_id,
                mode_id,
                ..
            } => {
                for (field, value) in [
                    ("run_id", run_id),
                    ("dataset_id", dataset_id),
                    ("dataset_revision", dataset_revision),
                ] {
                    if value.trim().is_empty() {
                        return Err(SceneDocumentValidationError::new(format!(
                            "{input_ctx}.{field} must be non-empty"
                        )));
                    }
                }
                for (field, value) in [
                    ("role", role.as_deref()),
                    ("stage_id", stage_id.as_deref()),
                    ("source_id", source_id.as_deref()),
                    ("source_path", source_path.as_deref()),
                    ("sample_id", sample_id.as_deref()),
                    ("item_id", item_id.as_deref()),
                    ("branch_id", branch_id.as_deref()),
                    ("field_id", field_id.as_deref()),
                    ("mode_id", mode_id.as_deref()),
                ] {
                    validate_optional_non_empty_id(value, &format!("{input_ctx}.{field}"))?;
                }
            }
            crate::SceneAnalysisInputRef::InstanceOutput {
                instance_id,
                output_id,
                output_revision,
                role,
                sample_id,
                item_id,
                branch_id,
                field_id,
                mode_id,
                ..
            } => {
                for (field, value) in [
                    ("instance_id", instance_id),
                    ("output_id", output_id),
                    ("output_revision", output_revision),
                ] {
                    if value.trim().is_empty() {
                        return Err(SceneDocumentValidationError::new(format!(
                            "{input_ctx}.{field} must be non-empty"
                        )));
                    }
                }
                for (field, value) in [
                    ("role", role.as_deref()),
                    ("sample_id", sample_id.as_deref()),
                    ("item_id", item_id.as_deref()),
                    ("branch_id", branch_id.as_deref()),
                    ("field_id", field_id.as_deref()),
                    ("mode_id", mode_id.as_deref()),
                ] {
                    validate_optional_non_empty_id(value, &format!("{input_ctx}.{field}"))?;
                }
            }
            crate::SceneAnalysisInputRef::AnalyticalModel {
                model_instance_id,
                model_revision,
                role,
                quantity_id,
                branch_id,
                mode_id,
                sample_id,
                item_id,
                ..
            } => {
                for (field, value) in [
                    ("model_instance_id", model_instance_id),
                    ("model_revision", model_revision),
                ] {
                    if value.trim().is_empty() {
                        return Err(SceneDocumentValidationError::new(format!(
                            "{input_ctx}.{field} must be non-empty"
                        )));
                    }
                }
                for (field, value) in [
                    ("role", role.as_deref()),
                    ("quantity_id", quantity_id.as_deref()),
                    ("branch_id", branch_id.as_deref()),
                    ("mode_id", mode_id.as_deref()),
                    ("sample_id", sample_id.as_deref()),
                    ("item_id", item_id.as_deref()),
                ] {
                    validate_optional_non_empty_id(value, &format!("{input_ctx}.{field}"))?;
                }
            }
            crate::SceneAnalysisInputRef::ImportedReference {
                reference_id,
                file_name,
                role,
                sample_id,
                item_id,
                branch_id,
                mode_id,
                ..
            } => {
                for (field, value) in [("reference_id", reference_id), ("file_name", file_name)] {
                    if value.trim().is_empty() {
                        return Err(SceneDocumentValidationError::new(format!(
                            "{input_ctx}.{field} must be non-empty"
                        )));
                    }
                }
                for (field, value) in [
                    ("role", role.as_deref()),
                    ("sample_id", sample_id.as_deref()),
                    ("item_id", item_id.as_deref()),
                    ("branch_id", branch_id.as_deref()),
                    ("mode_id", mode_id.as_deref()),
                ] {
                    validate_optional_non_empty_id(value, &format!("{input_ctx}.{field}"))?;
                }
            }
        }
    }

    // Spec 36 §8: if both v1 `data_ref` and v2 `input_refs` are present, they must agree.
    if let Some(dr) = data_ref {
        if !input_refs.is_empty() {
            let source_inputs: Vec<_> = input_refs
                .iter()
                .filter_map(|item| match item {
                    crate::SceneAnalysisInputRef::SourceDataset {
                        run_id,
                        dataset_id,
                        dataset_revision,
                        sample_id,
                        item_id,
                        branch_id,
                        field_id,
                        mode_id,
                        ..
                    } => Some((
                        run_id,
                        dataset_id,
                        dataset_revision,
                        sample_id,
                        item_id,
                        branch_id,
                        field_id,
                        mode_id,
                    )),
                    _ => None,
                })
                .collect();
            if source_inputs.len() != 1 || source_inputs.len() != input_refs.len() {
                return Err(SceneDocumentValidationError::new(format!(
                    "{context} conflicting v1/v2 fields: legacy data_ref cannot coexist with non-single-source input_refs"
                )));
            }
            let (run_id, dataset_id, dataset_revision, sample_id, item_id, branch_id, field_id, mode_id) =
                source_inputs[0];
            if *run_id != dr.run_id
                || *dataset_id != dr.dataset_id
                || *dataset_revision != dr.dataset_revision
            {
                return Err(SceneDocumentValidationError::new(format!(
                    "{context} conflicting v1/v2 fields: data_ref ({}/{}/{}) disagrees with input_refs[0] ({}/{}/{})",
                    dr.run_id, dr.dataset_id, dr.dataset_revision, run_id, dataset_id, dataset_revision
                )));
            }
            for (field, left, right) in [
                ("sample_id", dr.sample_id.as_deref(), sample_id.as_deref()),
                ("item_id", dr.item_id.as_deref(), item_id.as_deref()),
                ("branch_id", dr.branch_id.as_deref(), branch_id.as_deref()),
                ("field_id", dr.field_id.as_deref(), field_id.as_deref()),
                ("mode_id", dr.mode_id.as_deref(), mode_id.as_deref()),
            ] {
                if let (Some(a), Some(b)) = (left, right) {
                    if a != b {
                        return Err(SceneDocumentValidationError::new(format!(
                            "{context} conflicting v1/v2 fields: data_ref.{field} '{a}' disagrees with input_refs[0].{field} '{b}'"
                        )));
                    }
                }
            }
        }
    }

    Ok(())
}

/// User-created Results / Analyze nodes (ADR 0054, ADR 0096, spec 36 §8):
/// stable ids, module ownership, v1/v2 consistency, validated data/input/analytical
/// references, separate compute-DAG and folder-hierarchy acyclicity, and role checks.
fn validate_scene_postprocessing_definitions(
    scene: &SceneDocument,
) -> Result<(), SceneDocumentValidationError> {
    let definitions = &scene.analysis.postprocessing_definitions;
    let mut by_id = BTreeMap::new();
    for (index, definition) in definitions.iter().enumerate() {
        let context = format!("analysis.postprocessing_definitions[{index}]");
        if definition.definition_id.trim().is_empty()
            || by_id
                .insert(definition.definition_id.as_str(), definition)
                .is_some()
        {
            return Err(SceneDocumentValidationError::new(format!(
                "{context} definition_id must be non-empty and unique"
            )));
        }
        for (field, value) in [
            ("module_id", &definition.module_id),
            ("module_version", &definition.module_version),
            ("definition_schema", &definition.definition_schema),
            ("node_kind", &definition.node_kind),
            ("label", &definition.label),
        ] {
            if value.trim().is_empty() {
                return Err(SceneDocumentValidationError::new(format!(
                    "{context} {field} must be non-empty"
                )));
            }
        }
        validate_optional_non_empty_id(
            definition.folder_id.as_deref(),
            &format!("{context}.folder_id"),
        )?;
        validate_postprocessing_data_ref_and_inputs(
            definition.record_role.as_deref(),
            definition.data_ref.as_ref(),
            &definition.input_refs,
            &context,
        )?;
        if matches!(
            definition.record_role.as_deref(),
            Some("analysis_folder" | "analytical_model_instance")
        ) && !definition.analytical_refs.is_empty()
        {
            return Err(SceneDocumentValidationError::new(format!(
                "{context} {} must not declare analytical_refs",
                definition.record_role.as_deref().unwrap_or("")
            )));
        }
        let mut ref_ids = BTreeSet::new();
        for (ref_idx, binding) in definition.analytical_refs.iter().enumerate() {
            let ref_ctx = format!("{context}.analytical_refs[{ref_idx}]");
            if !ref_ids.insert(binding.reference_id.as_str()) {
                return Err(SceneDocumentValidationError::new(format!(
                    "{ref_ctx}.reference_id must be unique within the definition"
                )));
            }
            validate_analytical_reference_binding(binding, &ref_ctx)?;
        }
        if !definition.module_id.starts_with("analysis.")
            || !definition
                .node_kind
                .starts_with(&format!("{}.", definition.module_id))
        {
            return Err(SceneDocumentValidationError::new(format!(
                "{context} node_kind '{}' must belong to module '{}'",
                definition.node_kind, definition.module_id
            )));
        }
        if !definition.settings.is_null() && !definition.settings.is_object() {
            let settings_kind = match &definition.settings {
                Value::Array(_) => "array",
                Value::String(_) => "string",
                Value::Number(_) => "number",
                Value::Bool(_) => "boolean",
                Value::Null | Value::Object(_) => unreachable!("settings kind checked above"),
            };
            return Err(SceneDocumentValidationError::new(format!(
                "{context}.settings must be an object or null, got {settings_kind}"
            )));
        }
    }

    // 1. Legacy parent_definition_id existence and acyclicity.
    for (index, definition) in definitions.iter().enumerate() {
        let mut parent = definition.parent_definition_id.as_deref();
        let mut hops = 0usize;
        while let Some(parent_id) = parent {
            if parent_id == definition.definition_id || hops > definitions.len() {
                return Err(SceneDocumentValidationError::new(format!(
                    "analysis.postprocessing_definitions[{index}] parent chain is cyclic"
                )));
            }
            let Some(next) = by_id.get(parent_id) else {
                return Err(SceneDocumentValidationError::new(format!(
                    "analysis.postprocessing_definitions[{index}] parent '{parent_id}' does not exist"
                )));
            };
            parent = next.parent_definition_id.as_deref();
            hops += 1;
        }
    }

    // 2. Folder hierarchy existence, role, and acyclicity (separate from compute DAG).
    for (index, definition) in definitions.iter().enumerate() {
        let mut current_folder = definition.folder_id.as_deref();
        let mut visited = BTreeSet::new();
        visited.insert(definition.definition_id.as_str());
        while let Some(folder_id) = current_folder {
            if !visited.insert(folder_id) {
                return Err(SceneDocumentValidationError::new(format!(
                    "analysis.postprocessing_definitions[{index}] folder hierarchy is cyclic at '{folder_id}'"
                )));
            }
            let Some(folder_def) = by_id.get(folder_id) else {
                return Err(SceneDocumentValidationError::new(format!(
                    "analysis.postprocessing_definitions[{index}] folder_id '{folder_id}' does not exist"
                )));
            };
            if folder_def.record_role.as_deref() != Some("analysis_folder") {
                return Err(SceneDocumentValidationError::new(format!(
                    "analysis.postprocessing_definitions[{index}] folder_id '{folder_id}' must reference a definition with record_role 'analysis_folder'"
                )));
            }
            current_folder = folder_def.folder_id.as_deref();
        }
    }

    // 3. Cross-definition reference existence, role matching, and compute DAG acyclicity.
    let mut compute_edges: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (index, definition) in definitions.iter().enumerate() {
        let context = format!("analysis.postprocessing_definitions[{index}]");
        let edges = compute_edges
            .entry(definition.definition_id.as_str())
            .or_default();
        for (input_idx, input_ref) in definition.input_refs.iter().enumerate() {
            let input_ctx = format!("{context}.input_refs[{input_idx}]");
            match input_ref {
                crate::SceneAnalysisInputRef::InstanceOutput { instance_id, .. } => {
                    if instance_id == &definition.definition_id {
                        return Err(SceneDocumentValidationError::new(format!(
                            "{input_ctx} computational dependency cycle: definition '{}' cannot reference its own output",
                            definition.definition_id
                        )));
                    }
                    let Some(producer) = by_id.get(instance_id.as_str()) else {
                        return Err(SceneDocumentValidationError::new(format!(
                            "{input_ctx} dangling reference: instance_id '{instance_id}' does not exist"
                        )));
                    };
                    if matches!(
                        producer.record_role.as_deref(),
                        Some("analysis_folder" | "analytical_model_instance")
                    ) {
                        return Err(SceneDocumentValidationError::new(format!(
                            "{input_ctx} role mismatch: instance_id '{instance_id}' is not an analysis instance"
                        )));
                    }
                    edges.push(producer.definition_id.as_str());
                }
                crate::SceneAnalysisInputRef::AnalyticalModel {
                    model_instance_id, ..
                } => {
                    if model_instance_id == &definition.definition_id {
                        return Err(SceneDocumentValidationError::new(format!(
                            "{input_ctx} computational dependency cycle: definition '{}' cannot reference itself",
                            definition.definition_id
                        )));
                    }
                    let Some(model_def) = by_id.get(model_instance_id.as_str()) else {
                        return Err(SceneDocumentValidationError::new(format!(
                            "{input_ctx} dangling reference: model_instance_id '{model_instance_id}' does not exist"
                        )));
                    };
                    if model_def.record_role.as_deref() != Some("analytical_model_instance") {
                        return Err(SceneDocumentValidationError::new(format!(
                            "{input_ctx} role mismatch: model_instance_id '{model_instance_id}' must have record_role 'analytical_model_instance'"
                        )));
                    }
                    edges.push(model_def.definition_id.as_str());
                }
                crate::SceneAnalysisInputRef::SourceDataset { .. }
                | crate::SceneAnalysisInputRef::ImportedReference { .. } => {}
            }
        }
        for (ref_idx, binding) in definition.analytical_refs.iter().enumerate() {
            if binding.binding_mode == "link" {
                let target_id = binding
                    .target_model_instance_id
                    .as_deref()
                    .unwrap_or_default();
                let Some(model_def) = by_id.get(target_id) else {
                    return Err(SceneDocumentValidationError::new(format!(
                        "{context}.analytical_refs[{ref_idx}] dangling reference: target_model_instance_id '{target_id}' does not exist"
                    )));
                };
                if model_def.record_role.as_deref() != Some("analytical_model_instance") {
                    return Err(SceneDocumentValidationError::new(format!(
                        "{context}.analytical_refs[{ref_idx}] role mismatch: target_model_instance_id '{target_id}' must have record_role 'analytical_model_instance'"
                    )));
                }
            }
        }
    }

    // 3-color DFS over compute_edges (`0 = unvisited, 1 = visiting, 2 = done`).
    let mut color: BTreeMap<&str, u8> = BTreeMap::new();
    fn visit_compute_dag<'a>(
        node: &'a str,
        edges: &BTreeMap<&'a str, Vec<&'a str>>,
        color: &mut BTreeMap<&'a str, u8>,
    ) -> Result<(), SceneDocumentValidationError> {
        color.insert(node, 1);
        if let Some(deps) = edges.get(node) {
            for &dep in deps {
                match color.get(dep).copied().unwrap_or(0) {
                    1 => {
                        return Err(SceneDocumentValidationError::new(format!(
                            "analysis.postprocessing_definitions computational dependency cycle detected involving '{node}' -> '{dep}'"
                        )));
                    }
                    0 => visit_compute_dag(dep, edges, color)?,
                    _ => {}
                }
            }
        }
        color.insert(node, 2);
        Ok(())
    }
    for &node in compute_edges.keys() {
        if color.get(node).copied().unwrap_or(0) == 0 {
            visit_compute_dag(node, &compute_edges, &mut color)?;
        }
    }

    // 4. Validate preserved legacy v1 recovery definitions (if any) without coupling them to v2 graph.
    let mut recovery_ids = BTreeSet::new();
    for (index, definition) in scene
        .analysis
        .legacy_v1_recovery_definitions
        .iter()
        .enumerate()
    {
        let context = format!("analysis.legacy_v1_recovery_definitions[{index}]");
        if definition.definition_id.trim().is_empty()
            || !recovery_ids.insert(definition.definition_id.as_str())
        {
            return Err(SceneDocumentValidationError::new(format!(
                "{context} definition_id must be non-empty and unique"
            )));
        }
        validate_postprocessing_data_ref_and_inputs(
            definition.record_role.as_deref(),
            definition.data_ref.as_ref(),
            &definition.input_refs,
            &context,
        )?;
    }
    Ok(())
}

fn validate_stage_solver_state(
    stage: &crate::ScriptBuilderStageState,
    index: usize,
) -> Result<(), SceneDocumentValidationError> {
    let context = format!("study.stages[{index}]");
    if !stage.fixed_timestep.trim().is_empty() && stage.adaptive_timestep.is_some() {
        return Err(SceneDocumentValidationError::new(format!(
            "{context} fixed and adaptive timestep policies are mutually exclusive"
        )));
    }
    let relax_algorithm = stage.relax_algorithm.trim();
    if stage.kind == "relax"
        && (relax_algorithm.is_empty() || relax_algorithm == "llg_overdamped")
        && stage.fixed_timestep.trim().is_empty()
        && stage.adaptive_timestep.is_none()
    {
        return Err(SceneDocumentValidationError::new(format!(
            "{context} LLG relaxation requires an explicit fixed or adaptive timestep policy"
        )));
    }
    validate_present_positive(&stage.fixed_timestep, &format!("{context}.fixed_timestep"))?;
    if let Some(adaptive) = stage.adaptive_timestep.as_ref() {
        let require_maximum = stage.kind.eq_ignore_ascii_case("relax");
        validate_adaptive_state(adaptive, require_maximum, &context, &stage.integrator)?;
    }
    Ok(())
}

fn validate_solver_state(
    solver: &crate::ScriptBuilderSolverState,
    executable: bool,
    context: &str,
) -> Result<(), SceneDocumentValidationError> {
    let convenience = [
        &solver.dt_initial,
        &solver.dt_min,
        &solver.dt_max,
        &solver.max_err,
    ]
    .iter()
    .any(|value| !value.trim().is_empty());
    let active = usize::from(!solver.fixed_timestep.trim().is_empty())
        + usize::from(convenience)
        + usize::from(solver.adaptive_timestep.is_some());
    if active > 1 {
        return Err(SceneDocumentValidationError::new(format!(
            "{context} fixed, convenience-adaptive, and advanced-adaptive policies are mutually exclusive"
        )));
    }
    validate_present_positive(&solver.fixed_timestep, &format!("{context}.fixed_timestep"))?;
    validate_present_positive(
        &solver.demag_interval_s,
        &format!("{context}.demag_interval_s"),
    )?;
    if convenience {
        validate_adaptive_values(
            &solver.dt_initial,
            &solver.dt_min,
            &solver.dt_max,
            executable,
            context,
            &solver.integrator,
        )?;
        validate_required_positive(&solver.max_err, &format!("{context}.max_err"))?;
    }
    if let Some(adaptive) = solver.adaptive_timestep.as_ref() {
        validate_adaptive_state(adaptive, executable, context, &solver.integrator)?;
    }
    Ok(())
}

fn validate_adaptive_state(
    adaptive: &crate::ScriptBuilderAdaptiveTimestepState,
    executable: bool,
    context: &str,
    integrator: &str,
) -> Result<(), SceneDocumentValidationError> {
    validate_adaptive_values(
        &adaptive.dt_initial,
        &adaptive.dt_min,
        &adaptive.dt_max,
        executable,
        context,
        integrator,
    )?;
    let atol = parse_required_nonnegative(&adaptive.atol, &format!("{context}.atol"))?;
    let rtol = parse_required_nonnegative(&adaptive.rtol, &format!("{context}.rtol"))?;
    if atol == 0.0 && rtol == 0.0 {
        return Err(SceneDocumentValidationError::new(format!(
            "{context} requires at least one positive adaptive tolerance"
        )));
    }
    match adaptive.tolerance_mode.as_str() {
        "max_error" if rtol == 0.0 && atol > 0.0 => {}
        "advanced" => {
            let safety = parse_required_positive(&adaptive.safety, &format!("{context}.safety"))?;
            let growth = parse_required_positive(
                &adaptive.growth_limit,
                &format!("{context}.growth_limit"),
            )?;
            let shrink = parse_required_positive(
                &adaptive.shrink_limit,
                &format!("{context}.shrink_limit"),
            )?;
            if safety > 1.0 || growth <= 1.0 || shrink >= 1.0 {
                return Err(SceneDocumentValidationError::new(format!(
                    "{context} controller requires safety<=1, growth_limit>1, and shrink_limit<1"
                )));
            }
        }
        "max_error" => {
            return Err(SceneDocumentValidationError::new(format!(
                "{context} max_error mode requires atol>0 and rtol=0"
            )));
        }
        other => {
            return Err(SceneDocumentValidationError::new(format!(
                "{context} has unsupported tolerance_mode '{other}'"
            )));
        }
    }
    validate_present_positive(
        &adaptive.max_spin_rotation,
        &format!("{context}.max_spin_rotation"),
    )?;
    validate_present_positive(
        &adaptive.norm_tolerance,
        &format!("{context}.norm_tolerance"),
    )?;
    Ok(())
}

fn validate_adaptive_values(
    initial: &str,
    minimum: &str,
    maximum: &str,
    require_maximum: bool,
    context: &str,
    integrator: &str,
) -> Result<(), SceneDocumentValidationError> {
    if !matches!(integrator.trim(), "rk23" | "rk45") {
        return Err(SceneDocumentValidationError::new(format!(
            "{context} adaptive policy requires RK23 or RK45"
        )));
    }
    let minimum = parse_required_positive(minimum, &format!("{context}.dt_min"))?;
    let maximum = if maximum.trim().is_empty() && !require_maximum {
        None
    } else {
        Some(parse_required_positive(
            maximum,
            &format!("{context}.dt_max"),
        )?)
    };
    if maximum.is_some_and(|value| value < minimum) {
        return Err(SceneDocumentValidationError::new(format!(
            "{context}.dt_max must be greater than or equal to dt_min"
        )));
    }
    if !initial.trim().is_empty() {
        let initial = parse_required_positive(initial, &format!("{context}.dt_initial"))?;
        if initial < minimum || maximum.is_some_and(|value| initial > value) {
            return Err(SceneDocumentValidationError::new(format!(
                "{context}.dt_initial must lie within adaptive bounds"
            )));
        }
    }
    Ok(())
}

fn parse_required_positive(value: &str, name: &str) -> Result<f64, SceneDocumentValidationError> {
    let parsed = value.parse::<f64>().map_err(|_| {
        SceneDocumentValidationError::new(format!("{name} must be a finite positive number"))
    })?;
    if !parsed.is_finite() || parsed <= 0.0 {
        return Err(SceneDocumentValidationError::new(format!(
            "{name} must be a finite positive number"
        )));
    }
    Ok(parsed)
}

fn parse_required_nonnegative(
    value: &str,
    name: &str,
) -> Result<f64, SceneDocumentValidationError> {
    let parsed = value.parse::<f64>().map_err(|_| {
        SceneDocumentValidationError::new(format!("{name} must be finite and nonnegative"))
    })?;
    if !parsed.is_finite() || parsed < 0.0 {
        return Err(SceneDocumentValidationError::new(format!(
            "{name} must be finite and nonnegative"
        )));
    }
    Ok(parsed)
}

fn validate_required_positive(value: &str, name: &str) -> Result<(), SceneDocumentValidationError> {
    parse_required_positive(value, name).map(|_| ())
}

fn validate_present_positive(value: &str, name: &str) -> Result<(), SceneDocumentValidationError> {
    if value.trim().is_empty() {
        return Ok(());
    }
    validate_required_positive(value, name)
}

fn collect_stage_ids(nodes: &[StudyPipelineNode], ids: &mut BTreeSet<String>) {
    for node in nodes {
        match node {
            StudyPipelineNode::Primitive(node) => {
                ids.insert(node.id.clone());
            }
            StudyPipelineNode::Macro(node) => {
                ids.insert(node.id.clone());
            }
            StudyPipelineNode::Group(node) => {
                ids.insert(node.id.clone());
                collect_stage_ids(&node.children, ids);
            }
            StudyPipelineNode::Sweep(node) => {
                ids.insert(node.id.clone());
                collect_stage_ids(&node.children, ids);
            }
        }
    }
}

fn validate_scene_field_drives(
    scene: &SceneDocument,
    object_ids: &BTreeSet<String>,
) -> Result<(), SceneDocumentValidationError> {
    let mut drive_ids = BTreeSet::new();
    let mut stage_ids = BTreeSet::new();
    if let Some(pipeline) = &scene.study.study_pipeline {
        collect_stage_ids(&pipeline.nodes, &mut stage_ids);
    }

    for drive in &scene.field_drives.drives {
        if drive.id.trim().is_empty() || !drive_ids.insert(drive.id.clone()) {
            return Err(SceneDocumentValidationError::new(format!(
                "regional field drive id '{}' must be non-empty and unique",
                drive.id
            )));
        }
        if !drive.amplitude_b_t.is_finite() || drive.amplitude_b_t < 0.0 {
            return Err(SceneDocumentValidationError::new(format!(
                "regional field drive '{}' amplitude_B_T must be finite and >= 0",
                drive.id
            )));
        }
        let norm_sq: f64 = drive.direction.iter().map(|value| value * value).sum();
        if drive.direction.iter().any(|value| !value.is_finite())
            || (norm_sq.sqrt() - 1.0).abs() > 1e-12
        {
            return Err(SceneDocumentValidationError::new(format!(
                "regional field drive '{}' direction must be a normalized finite vector",
                drive.id
            )));
        }

        let label = "regional field drive";
        validate_scene_field_target(scene, object_ids, label, &drive.id, &drive.target)?;
        if let FieldSpatialProfileIR::GeometryMask { object_id, .. } = &drive.spatial_profile {
            require_scene_object(object_ids, label, &drive.id, object_id)?;
        }
        validate_scene_drive_stages(&stage_ids, label, &drive.id, &drive.activation)?;
    }
    for (index, drive) in scene.field_drives.mask_drives.iter().enumerate() {
        let label = "mask antenna";
        if drive.id.trim().is_empty() || !drive_ids.insert(drive.id.clone()) {
            return Err(SceneDocumentValidationError::new(format!(
                "{label} id '{}' must be non-empty and unique among field drives",
                drive.id
            )));
        }
        validate_mask_drive_definition(
            drive,
            &format!("field_drives.mask_drives[{index}]"),
        )?;
        validate_scene_field_target(scene, object_ids, label, &drive.id, &drive.target)?;
        validate_scene_drive_stages(&stage_ids, label, &drive.id, &drive.activation)?;
    }
    if let Some(pipeline) = &scene.study.study_pipeline {
        validate_staged_mask_drive_definitions(&pipeline.nodes)?;
    }
    // Scenes without a pipeline carry their stages in `study.stages`.
    for (index, stage) in scene.study.stages.iter().enumerate() {
        if stage.kind == "add_mask_field_drive" {
            validate_staged_mask_drive(&format!("study.stages[{index}] drive"), stage.extra.get("drive"))?;
        }
    }
    Ok(())
}

/// The checks of the mask antenna CRUD (`validate_definition`: equations,
/// arrays, names, shape), so that a scene written as a whole cannot hold an
/// antenna the dedicated routes would refuse.
fn validate_mask_drive_definition(
    drive: &fullmag_ir::MaskFieldDriveIR,
    label: &str,
) -> Result<(), SceneDocumentValidationError> {
    let mut errors = Vec::new();
    drive.validate_definition(label, &mut errors);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(SceneDocumentValidationError::new(errors.join("\n")))
    }
}

/// The antenna of one `add_mask_field_drive` stage.
fn validate_staged_mask_drive(
    label: &str,
    payload: Option<&Value>,
) -> Result<(), SceneDocumentValidationError> {
    let Some(payload) = payload else {
        return Err(SceneDocumentValidationError::new(format!(
            "mask_field_drive_invalid: {label} is missing"
        )));
    };
    let drive: fullmag_ir::MaskFieldDriveIR = serde_json::from_value(payload.clone())
        .map_err(|error| {
            SceneDocumentValidationError::new(format!("mask_field_drive_invalid: {label}: {error}"))
        })?;
    validate_mask_drive_definition(&drive, label)
}

/// Antennas carried by `add_mask_field_drive` stages (`payload.drive`).
fn validate_staged_mask_drive_definitions(
    nodes: &[StudyPipelineNode],
) -> Result<(), SceneDocumentValidationError> {
    for node in nodes {
        match node {
            StudyPipelineNode::Primitive(node)
                if node.stage_kind == crate::StudyPrimitiveStageKind::AddMaskFieldDrive =>
            {
                validate_staged_mask_drive(&format!("stage '{}' drive", node.id), node.payload.get("drive"))?;
            }
            StudyPipelineNode::Group(node) => {
                validate_staged_mask_drive_definitions(&node.children)?;
            }
            StudyPipelineNode::Sweep(node) => {
                validate_staged_mask_drive_definitions(&node.children)?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn require_scene_object(
    object_ids: &BTreeSet<String>,
    label: &str,
    drive_id: &str,
    object_id: &str,
) -> Result<(), SceneDocumentValidationError> {
    if object_ids.contains(object_id) {
        Ok(())
    } else {
        Err(SceneDocumentValidationError::new(format!(
            "{label} '{drive_id}' references missing object '{object_id}'"
        )))
    }
}

/// The object or region a field drive targets exists in the scene.
fn validate_scene_field_target(
    scene: &SceneDocument,
    object_ids: &BTreeSet<String>,
    label: &str,
    drive_id: &str,
    target: &FieldTargetIR,
) -> Result<(), SceneDocumentValidationError> {
    match target {
        FieldTargetIR::Global {} => Ok(()),
        FieldTargetIR::Object { object_id } => {
            require_scene_object(object_ids, label, drive_id, object_id)
        }
        FieldTargetIR::Region {
            object_id,
            region_id,
        } => {
            require_scene_object(object_ids, label, drive_id, object_id)?;
            let object = scene
                .objects
                .iter()
                .find(|object| object.id == *object_id)
                .unwrap();
            let exists = object
                .regions
                .iter()
                .any(|region| region.region_id == *region_id);
            if exists {
                Ok(())
            } else {
                Err(SceneDocumentValidationError::new(format!(
                    "{label} '{drive_id}' references missing region '{region_id}' on object '{object_id}'"
                )))
            }
        }
    }
}

/// Stage-scoped activation names existing pipeline stages.
fn validate_scene_drive_stages(
    stage_ids: &BTreeSet<String>,
    label: &str,
    drive_id: &str,
    activation: &DriveActivationIR,
) -> Result<(), SceneDocumentValidationError> {
    if let DriveActivationIR::StageIds {
        stage_ids: requested,
    } = activation
    {
        for stage_id in requested {
            if !stage_ids.contains(stage_id) {
                return Err(SceneDocumentValidationError::new(format!(
                    "{label} '{drive_id}' references missing stage '{stage_id}'"
                )));
            }
        }
    }
    Ok(())
}

fn validate_spin_authoring(
    scene: &SceneDocument,
    object_ids: &BTreeSet<String>,
) -> Result<(), SceneDocumentValidationError> {
    let mut transport_ids = BTreeSet::new();
    let mut transport_contracts = BTreeMap::new();
    for (index, transport) in scene.current_transports.iter().enumerate() {
        let transport = transport.known().ok_or_else(|| {
            SceneDocumentValidationError::new(format!(
                "current_transports[{index}] uses an unsupported read-only variant"
            ))
        })?;
        validate_current_transport(index, transport, scene, object_ids)?;
        validate_scene_closed_loop_owner(index, transport, scene)?;
        if !transport_ids.insert(transport.name.clone()) {
            return Err(SceneDocumentValidationError::new(format!(
                "duplicate current transport id '{}'",
                transport.name
            )));
        }
        transport_contracts.insert(
            transport.name.clone(),
            (transport.model, transport.coupling),
        );
    }

    let mut spin_transport_ids = BTreeSet::new();
    for (index, module) in scene.spin_transports.iter().enumerate() {
        let module = match module {
            SceneSpinTransport::Known(module) => module,
            SceneSpinTransport::Unsupported(_) => {
                return Err(SceneDocumentValidationError::new(format!(
                    "spin_transports[{index}] uses an unsupported read-only variant"
                )));
            }
        };
        if module.id.trim().is_empty() || !spin_transport_ids.insert(module.id.clone()) {
            return Err(SceneDocumentValidationError::new(format!(
                "spin_transports[{index}] id must be non-empty and unique"
            )));
        }
        require_reference(
            &module.current_source_id,
            &transport_ids,
            &format!("spin_transports[{index}].current_source_id"),
        )?;
        let (source_model, source_coupling) = transport_contracts
            .get(&module.current_source_id)
            .copied()
            .expect("current source reference validated above");
        let reciprocal = source_model == CurrentTransportModel::MagnetoresistivePoisson
            || source_coupling == SceneTransportCoupling::Bidirectional;
        if reciprocal {
            if module.mode != SceneSpinTransportMode::Steady
                || module.constitutive_version != "transport_constitutive.reciprocal.fullmag.v1"
                || module.solver.operator_version != "fdm_coupled_charge_spin_fv_block_gmres.v1"
            {
                return Err(SceneDocumentValidationError::new(format!(
                    "spin_transports[{index}] reciprocal M2 requires steady mode, reciprocal constitutive_version, and fdm_coupled_charge_spin_fv_block_gmres.v1"
                )));
            }
            let nonlinear = module.solver.reciprocal_nonlinear.as_ref().ok_or_else(|| {
                SceneDocumentValidationError::new(format!(
                    "spin_transports[{index}] reciprocal M2 requires reciprocal_nonlinear solver policy"
                ))
            })?;
            if nonlinear.gmres_restart == 0
                || nonlinear.max_picard_iterations == 0
                || !nonlinear.relative_update_tolerance.is_finite()
                || nonlinear.relative_update_tolerance <= 0.0
                || !nonlinear.eta_transport.is_finite()
                || nonlinear.eta_transport <= 0.0
                || nonlinear.eta_transport > 1.0
            {
                return Err(SceneDocumentValidationError::new(format!(
                    "spin_transports[{index}].solver.reciprocal_nonlinear has invalid GMRES/Picard/tolerance parameters"
                )));
            }
        } else if module.solver.reciprocal_nonlinear.is_some()
            || module.constitutive_version == "transport_constitutive.reciprocal.fullmag.v1"
        {
            return Err(SceneDocumentValidationError::new(format!(
                "spin_transports[{index}] reciprocal_nonlinear/reciprocal constitutive_version requires bidirectional current transport"
            )));
        }
        if module.domain.is_empty() || module.materials.len() != module.domain.len() {
            return Err(SceneDocumentValidationError::new(format!(
                "spin_transports[{index}] requires exactly one material assignment per domain region"
            )));
        }
        let mut domain = BTreeSet::new();
        for (region_index, region) in module.domain.iter().enumerate() {
            validate_spin_region_ref(
                scene,
                region,
                object_ids,
                &format!("spin_transports[{index}].domain[{region_index}]"),
                false,
            )?;
            if !domain.insert((region.object_id.clone(), region.region_id.clone())) {
                return Err(SceneDocumentValidationError::new(format!(
                    "spin_transports[{index}] contains a duplicate domain region"
                )));
            }
        }
        let mut assigned = BTreeSet::new();
        for (material_index, assignment) in module.materials.iter().enumerate() {
            validate_spin_region_ref(
                scene,
                &assignment.region,
                object_ids,
                &format!("spin_transports[{index}].materials[{material_index}].region"),
                false,
            )?;
            let key = (
                assignment.region.object_id.clone(),
                assignment.region.region_id.clone(),
            );
            if !domain.contains(&key) || !assigned.insert(key) {
                return Err(SceneDocumentValidationError::new(format!(
                    "spin_transports[{index}].materials must map each domain region exactly once"
                )));
            }
            let material = &assignment.material;
            positive(
                material.sigma_s_spm,
                &format!("spin_transports[{index}].materials[{material_index}].sigma_s_Spm"),
            )?;
            if !material.polarization_p.is_finite()
                || !(-1.0..=1.0).contains(&material.polarization_p)
            {
                return Err(SceneDocumentValidationError::new(format!(
                    "spin_transports[{index}].materials[{material_index}].polarization_p must be in [-1,1]"
                )));
            }
            finite(
                material.theta_sh,
                &format!("spin_transports[{index}].materials[{material_index}].theta_sh"),
            )?;
            positive(
                material.lambda_sf_m,
                &format!("spin_transports[{index}].materials[{material_index}].lambda_sf_m"),
            )?;
            validate_scene_reaction_length(
                &material.lambda_j_m,
                &format!("spin_transports[{index}].materials[{material_index}].lambda_j_m"),
            )?;
            validate_scene_reaction_length(
                &material.lambda_phi_m,
                &format!("spin_transports[{index}].materials[{material_index}].lambda_phi_m"),
            )?;
            let density_of_states = material.density_of_states_per_spin_j_inv_m3;
            let has_physical_capacitance_source =
                material.spin_capacitance_as_per_v_m3.is_some() || density_of_states.is_some();
            match (
                has_physical_capacitance_source,
                material.capacitance_formula_version.as_deref(),
            ) {
                (true, Some(version)) => {
                    if let Some(capacitance) = material.spin_capacitance_as_per_v_m3 {
                        positive(
                            capacitance,
                            &format!(
                                "spin_transports[{index}].materials[{material_index}].spin_capacitance_As_per_V_m3"
                            ),
                        )?;
                    }
                    if let Some(density) = density_of_states {
                        positive(
                            density,
                            &format!(
                                "spin_transports[{index}].materials[{material_index}].density_of_states_per_spin_Jinv_m3"
                            ),
                        )?;
                        if let Some(capacitance) = material.spin_capacitance_as_per_v_m3 {
                            let expected =
                                fullmag_ir::spin_capacitance_from_density_of_states(density);
                            let tolerance =
                                1.0e-12 * capacitance.abs().max(expected.abs()).max(1.0e-300);
                            if (capacitance - expected).abs() > tolerance {
                                return Err(SceneDocumentValidationError::new(format!(
                                    "spin_transports[{index}].materials[{material_index}] spin capacitance must equal e^2 times density_of_states_per_spin_Jinv_m3"
                                )));
                            }
                        }
                    }
                    if version.trim().is_empty() {
                        return Err(SceneDocumentValidationError::new(format!(
                            "spin_transports[{index}].materials[{material_index}].capacitance_formula_version must be non-empty"
                        )));
                    }
                    if version != fullmag_ir::DOS_ISOTROPIC_NONMAGNETIC_CAPACITANCE_FORMULA {
                        return Err(SceneDocumentValidationError::new(format!(
                            "spin_transports[{index}].materials[{material_index}] unsupported capacitance_formula_version '{}' (expected '{}')",
                            version,
                            fullmag_ir::DOS_ISOTROPIC_NONMAGNETIC_CAPACITANCE_FORMULA
                        )));
                    }
                }
                (false, None) if module.mode == SceneSpinTransportMode::Steady => {}
                (false, None) => {
                    return Err(SceneDocumentValidationError::new(format!(
                        "spin_transports[{index}].materials[{material_index}] transient mode requires physical spin capacitance and formula version"
                    )));
                }
                (false, Some(_)) => {
                    return Err(SceneDocumentValidationError::new(format!(
                        "spin_transports[{index}].materials[{material_index}] capacitance_formula_version requires spin capacitance or density of states"
                    )));
                }
                (true, None) => {
                    return Err(SceneDocumentValidationError::new(format!(
                        "spin_transports[{index}].materials[{material_index}] spin capacitance or density of states requires capacitance_formula_version"
                    )));
                }
            }
        }
        for (interface_index, interface) in module.interfaces.iter().enumerate() {
            validate_scene_spin_interface(
                scene,
                interface,
                object_ids,
                &format!("spin_transports[{index}].interfaces[{interface_index}]"),
            )?;
        }
        for (boundary_index, boundary) in module.boundaries.iter().enumerate() {
            validate_scene_spin_boundary(
                boundary,
                object_ids,
                &format!("spin_transports[{index}].boundaries[{boundary_index}]"),
            )?;
        }
        positive(
            module.solver.linear.relative_tolerance,
            &format!("spin_transports[{index}].solver.linear.relative_tolerance"),
        )?;
        nonnegative(
            module.solver.linear.absolute_tolerance,
            &format!("spin_transports[{index}].solver.linear.absolute_tolerance"),
        )?;
        if module.solver.linear.max_iterations == 0
            || module.schema_version.trim().is_empty()
            || module.constitutive_version.trim().is_empty()
            || module.solver.engine.trim().is_empty()
            || module.solver.operator_version.trim().is_empty()
            || module.solver.physical_residual_version.trim().is_empty()
        {
            return Err(SceneDocumentValidationError::new(format!(
                "spin_transports[{index}] has an incomplete versioned solver contract"
            )));
        }
    }

    let mut torque_ids = BTreeSet::new();
    for (index, torque) in scene.spin_torques.iter().enumerate() {
        if torque.id().trim().is_empty() || !torque_ids.insert(torque.id().to_string()) {
            return Err(SceneDocumentValidationError::new(format!(
                "spin_torques[{index}] id must be non-empty and unique"
            )));
        }
        validate_spin_torque(
            index,
            torque,
            scene,
            object_ids,
            &transport_ids,
            &spin_transport_ids,
        )?;
    }

    let mut oersted_ids = BTreeSet::new();
    for (index, field) in scene.oersted_fields.iter().enumerate() {
        if field.id().trim().is_empty() || !oersted_ids.insert(field.id().to_string()) {
            return Err(SceneDocumentValidationError::new(format!(
                "oersted_fields[{index}] id must be non-empty and unique"
            )));
        }
        let field = match field {
            SceneOerstedField::Known(field) => field,
            SceneOerstedField::Unsupported(_) => {
                return Err(SceneDocumentValidationError::new(format!(
                    "oersted_fields[{index}] uses an unsupported read-only variant"
                )));
            }
        };
        match field {
            KnownSceneOerstedField::OerstedCylinder {
                current,
                radius,
                center,
                axis,
                time_dependence,
                ..
            } => {
                finite(*current, &format!("oersted_fields[{index}].current"))?;
                positive(*radius, &format!("oersted_fields[{index}].radius"))?;
                finite_vec3(*center, &format!("oersted_fields[{index}].center"), false)?;
                finite_vec3(*axis, &format!("oersted_fields[{index}].axis"), true)?;
                if let Some(envelope) = time_dependence {
                    validate_oersted_envelope(index, envelope)?;
                }
            }
            KnownSceneOerstedField::OerstedField { source, .. } => {
                require_reference(
                    source,
                    &transport_ids,
                    &format!("oersted_fields[{index}].source"),
                )?;
            }
        }
    }
    Ok(())
}

fn validate_mtj_surface_selector(
    selector: &SceneSurfaceSelector,
    object_ids: &BTreeSet<String>,
    path: &str,
) -> Result<(), SceneDocumentValidationError> {
    for oid in selector.referenced_object_ids() {
        require_reference(oid, object_ids, &format!("{path}.surface_selector"))?;
    }
    Ok(())
}

fn validate_mtj_authoring(
    scene: &SceneDocument,
    object_ids: &BTreeSet<String>,
) -> Result<(), SceneDocumentValidationError> {
    let mut errors = Vec::new();
    for (obj_idx, object) in scene.objects.iter().enumerate() {
        for (field_idx, field) in object.voronoi_fields.iter().enumerate() {
            let path = format!("objects[{obj_idx}].voronoi_fields[{field_idx}]");
            if field.object_id != object.id {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path}.object_id '{}' must match owning object '{}'",
                    field.object_id, object.id
                )));
            }
            field.to_ir().validate(&path, &mut errors);
            if !errors.is_empty() {
                return Err(SceneDocumentValidationError::new(errors.join("; ")));
            }
        }
    }

    let mut barrier_ids = BTreeSet::new();
    for (index, entry) in scene.tunnel_barriers.iter().enumerate() {
        let barrier = match entry {
            SceneTunnelBarrier::Known(barrier) => barrier,
            SceneTunnelBarrier::Unsupported(_) => {
                return Err(SceneDocumentValidationError::new(format!(
                    "tunnel_barriers[{index}] uses an unsupported read-only variant"
                )));
            }
        };
        if barrier.id.trim().is_empty() || !barrier_ids.insert(barrier.id.clone()) {
            return Err(SceneDocumentValidationError::new(format!(
                "tunnel_barriers[{index}] id must be non-empty and unique"
            )));
        }
        let path = format!("tunnel_barriers[{index}]");
        validate_mtj_surface_selector(&barrier.surface_selector, object_ids, &path)?;
        if barrier.refresh_mode == SceneTunnelRefreshMode::MagnetizationThreshold
            && !barrier
                .refresh_epsilon_m
                .is_some_and(|v| v.is_finite() && v > 0.0)
        {
            return Err(SceneDocumentValidationError::new(format!(
                "mtj_refresh_epsilon_missing: {path} ('{}') magnetization_threshold requires positive finite refresh_epsilon_m",
                barrier.id
            )));
        }
        barrier.to_ir().validate(&path, &mut errors);
        if !errors.is_empty() {
            return Err(SceneDocumentValidationError::new(errors.join("; ")));
        }
    }

    let mut eb_ids = BTreeSet::new();
    for (index, entry) in scene.exchange_bias_interfaces.iter().enumerate() {
        let eb = match entry {
            SceneExchangeBiasInterface::Known(eb) => eb,
            SceneExchangeBiasInterface::Unsupported(_) => {
                return Err(SceneDocumentValidationError::new(format!(
                    "exchange_bias_interfaces[{index}] uses an unsupported read-only variant"
                )));
            }
        };
        if eb.id.trim().is_empty() || !eb_ids.insert(eb.id.clone()) {
            return Err(SceneDocumentValidationError::new(format!(
                "exchange_bias_interfaces[{index}] id must be non-empty and unique"
            )));
        }
        let path = format!("exchange_bias_interfaces[{index}]");
        validate_mtj_surface_selector(&eb.surface_selector, object_ids, &path)?;
        eb.to_ir().validate(&path, &mut errors);
        if !errors.is_empty() {
            return Err(SceneDocumentValidationError::new(errors.join("; ")));
        }
    }

    let mut ipma_ids = BTreeSet::new();
    for (index, entry) in scene.interfacial_anisotropies.iter().enumerate() {
        let ipma = match entry {
            SceneInterfacialAnisotropy::Known(ipma) => ipma,
            SceneInterfacialAnisotropy::Unsupported(_) => {
                return Err(SceneDocumentValidationError::new(format!(
                    "interfacial_anisotropies[{index}] uses an unsupported read-only variant"
                )));
            }
        };
        if ipma.id.trim().is_empty() || !ipma_ids.insert(ipma.id.clone()) {
            return Err(SceneDocumentValidationError::new(format!(
                "interfacial_anisotropies[{index}] id must be non-empty and unique"
            )));
        }
        let path = format!("interfacial_anisotropies[{index}]");
        validate_mtj_surface_selector(&ipma.surface_selector, object_ids, &path)?;
        if let Some(tb_id) = ipma.tunnel_barrier_id.as_deref() {
            require_reference(tb_id, &barrier_ids, &format!("{path}.tunnel_barrier_id"))?;
        }
        ipma.to_ir().validate(&path, &mut errors);
        if !errors.is_empty() {
            return Err(SceneDocumentValidationError::new(errors.join("; ")));
        }
    }

    let mut circuit_ids = BTreeSet::new();
    for (index, entry) in scene.external_circuits.iter().enumerate() {
        let circuit = match entry {
            SceneExternalCircuit::Known(circuit) => circuit,
            SceneExternalCircuit::Unsupported(_) => {
                return Err(SceneDocumentValidationError::new(format!(
                    "external_circuits[{index}] uses an unsupported read-only variant"
                )));
            }
        };
        if circuit.id.trim().is_empty() || !circuit_ids.insert(circuit.id.clone()) {
            return Err(SceneDocumentValidationError::new(format!(
                "external_circuits[{index}] id must be non-empty and unique"
            )));
        }
        let path = format!("external_circuits[{index}]");
        if !circuit.tunnel_barrier_id.trim().is_empty()
            && !barrier_ids.contains(&circuit.tunnel_barrier_id)
        {
            return Err(SceneDocumentValidationError::new(format!(
                "mtj_circuit_topology_mismatch: {path}.tunnel_barrier_id references missing barrier '{}'",
                circuit.tunnel_barrier_id
            )));
        }
        circuit.to_ir().validate(&path, &mut errors);
        if !errors.is_empty() {
            return Err(SceneDocumentValidationError::new(errors.join("; ")));
        }
    }

    Ok(())
}

fn object_has_active_region(
    object: &crate::SceneObject,
    region_id: &str,
    allow_conductor_parts: bool,
) -> bool {
    if object
        .regions
        .iter()
        .any(|entry| entry.region_id == region_id)
        || object.region_name.as_deref() == Some(region_id)
    {
        return true;
    }
    if allow_conductor_parts {
        if let Some(conductors) = object
            .geometry
            .geometry_params
            .get("conductors")
            .and_then(Value::as_array)
        {
            if conductors
                .iter()
                .any(|part| part.get("id").and_then(Value::as_str) == Some(region_id))
            {
                return true;
            }
        }
        if let Some(loop_obj) = object.geometry.geometry_params.get("loop") {
            if loop_obj
                .get("inlet_connection_part_id")
                .and_then(Value::as_str)
                == Some(region_id)
                || loop_obj
                    .get("outlet_connection_part_id")
                    .and_then(Value::as_str)
                    == Some(region_id)
            {
                return true;
            }
        }
    }
    false
}

fn validate_spin_region_ref(
    scene: &SceneDocument,
    region: &SceneRegionRef,
    object_ids: &BTreeSet<String>,
    path: &str,
    allow_conductor_parts: bool,
) -> Result<(), SceneDocumentValidationError> {
    require_reference(&region.object_id, object_ids, &format!("{path}.object_id"))?;
    if let Some(region_id) = region.region_id.as_deref() {
        if region_id.trim().is_empty() {
            return Err(SceneDocumentValidationError::new(format!(
                "{path}.region_id must not be empty"
            )));
        }
        let exists = scene
            .objects
            .iter()
            .find(|object| object.id == region.object_id)
            .is_some_and(|object| {
                object_has_active_region(object, region_id, allow_conductor_parts)
            });
        if !exists {
            return Err(SceneDocumentValidationError::new(format!(
                "{path}.region_id references missing region '{region_id}' on object '{}'",
                region.object_id
            )));
        }
    }
    Ok(())
}

fn validate_scene_reaction_length(
    length: &SceneReactionLength,
    path: &str,
) -> Result<(), SceneDocumentValidationError> {
    if let SceneReactionLength::Enabled(value) = length {
        positive(*value, path)?;
    }
    Ok(())
}

fn validate_scene_surface_ref(
    surface: &SceneSurfaceRef,
    object_ids: &BTreeSet<String>,
    path: &str,
) -> Result<(), SceneDocumentValidationError> {
    require_reference(&surface.object_id, object_ids, &format!("{path}.object_id"))?;
    if surface.surface_id.trim().is_empty() {
        return Err(SceneDocumentValidationError::new(format!(
            "{path}.surface_id must not be empty"
        )));
    }
    finite_vec3(surface.orientation, &format!("{path}.orientation"), true)
}

fn validate_scene_spin_interface(
    scene: &SceneDocument,
    interface: &SceneSpinInterface,
    object_ids: &BTreeSet<String>,
    path: &str,
) -> Result<(), SceneDocumentValidationError> {
    match interface {
        SceneSpinInterface::Transparent {
            id,
            side_a,
            side_b,
            normal_a_to_b,
        } => {
            if id.trim().is_empty() || side_a == side_b {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path} requires a non-empty id and two distinct sides"
                )));
            }
            validate_spin_region_ref(scene, side_a, object_ids, &format!("{path}.side_a"), false)?;
            validate_spin_region_ref(scene, side_b, object_ids, &format!("{path}.side_b"), false)?;
            finite_vec3(*normal_a_to_b, &format!("{path}.normal_a_to_b"), true)
        }
        SceneSpinInterface::MixingConductance {
            id,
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
            absorption,
            formula_version,
        } => {
            if id.trim().is_empty()
                || absorption.trim().is_empty()
                || formula_version.trim().is_empty()
                || normal_side == ferromagnet_side
            {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path} has an incomplete oriented mixing contract"
                )));
            }
            validate_spin_region_ref(
                scene,
                normal_side,
                object_ids,
                &format!("{path}.normal_side"),
                false,
            )?;
            validate_spin_region_ref(
                scene,
                ferromagnet_side,
                object_ids,
                &format!("{path}.ferromagnet_side"),
                false,
            )?;
            finite_vec3(
                *normal_to_ferromagnet,
                &format!("{path}.normal_to_ferromagnet"),
                true,
            )?;
            match (normal_surface, ferromagnet_surface) {
                (Some(normal_surface), Some(ferromagnet_surface)) => {
                    for (surface, side, sign, name) in [
                        (normal_surface, normal_side, 1.0, "normal_surface"),
                        (
                            ferromagnet_surface,
                            ferromagnet_side,
                            -1.0,
                            "ferromagnet_surface",
                        ),
                    ] {
                        validate_scene_surface_ref(surface, object_ids, &format!("{path}.{name}"))?;
                        if surface.object_id != side.object_id {
                            return Err(SceneDocumentValidationError::new(format!(
                                "{path}.{name}.object_id must match its interface side"
                            )));
                        }
                        let tolerance = 1.0e-12;
                        if surface
                            .orientation
                            .iter()
                            .zip(normal_to_ferromagnet)
                            .any(|(actual, expected)| (actual - sign * expected).abs() > tolerance)
                        {
                            return Err(SceneDocumentValidationError::new(format!(
                                "{path}.{name}.orientation must match its oriented interface side"
                            )));
                        }
                        let oriented_surface_id =
                            surface
                                .orientation
                                .iter()
                                .enumerate()
                                .find_map(|(axis, component)| {
                                    ((component.abs() - 1.0).abs() <= tolerance
                                        && surface.orientation.iter().enumerate().all(
                                            |(other, value)| {
                                                other == axis || value.abs() <= tolerance
                                            },
                                        ))
                                    .then(|| {
                                        format!(
                                            "{}{}",
                                            ["x", "y", "z"][axis],
                                            if *component > 0.0 { "+" } else { "-" }
                                        )
                                    })
                                });
                        if let Some(expected) = oriented_surface_id {
                            if surface.surface_id != expected {
                                return Err(SceneDocumentValidationError::new(format!(
                                    "{path}.{name}.surface_id must be '{expected}' for its orientation"
                                )));
                            }
                        }
                    }
                }
                (None, None) => {}
                _ => {
                    return Err(SceneDocumentValidationError::new(format!(
                        "{path} requires normal_surface and ferromagnet_surface together"
                    )))
                }
            }
            for (name, value) in [
                ("g_up_Spm2", *g_up_spm2),
                ("g_down_Spm2", *g_down_spm2),
                ("g_r_Spm2", *g_r_spm2),
                ("g_sml_Spm2", *g_sml_spm2),
            ] {
                nonnegative(value, &format!("{path}.{name}"))?;
            }
            finite(*g_i_spm2, &format!("{path}.g_i_Spm2"))?;
            if formula_version != "magnetoelectronic.fullmag.v2" {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path}.formula_version must be magnetoelectronic.fullmag.v2; v1 is read-only"
                )));
            }
            if *g_sml_spm2 > 0.0 {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path}.g_sml_Spm2 uses rejected sml_surface_conductance.fullmag.v1; author spin_memory_loss with sml_reservoir.fullmag.v2"
                )));
            }
            if let Some(reservoir) = spin_memory_loss {
                if reservoir.formula_version != "sml_reservoir.fullmag.v2" {
                    return Err(SceneDocumentValidationError::new(format!(
                        "{path}.spin_memory_loss.formula_version must be sml_reservoir.fullmag.v2"
                    )));
                }
                nonnegative(
                    reservoir.g_n_spm2,
                    &format!("{path}.spin_memory_loss.g_n_Spm2"),
                )?;
                nonnegative(
                    reservoir.g_f_spm2,
                    &format!("{path}.spin_memory_loss.g_f_Spm2"),
                )?;
                positive(
                    reservoir.g_lattice_spm2,
                    &format!("{path}.spin_memory_loss.g_lattice_Spm2"),
                )?;
            }
            Ok(())
        }
    }
}

fn validate_scene_spin_boundary(
    boundary: &SceneSpinBoundary,
    object_ids: &BTreeSet<String>,
    path: &str,
) -> Result<(), SceneDocumentValidationError> {
    let (id, surfaces): (&str, Vec<&SceneSurfaceRef>) = match boundary {
        SceneSpinBoundary::SpinInsulating { id, surfaces }
        | SceneSpinBoundary::HomogeneousSpinPotentialGradient { id, surfaces }
        | SceneSpinBoundary::SpinSink { id, surfaces } => (id, surfaces.iter().collect()),
        SceneSpinBoundary::SpecifiedSpinPotential {
            id,
            surfaces,
            spin_potential_v,
        } => {
            finite_vec3(
                *spin_potential_v,
                &format!("{path}.spin_potential_V"),
                false,
            )?;
            (id, surfaces.iter().collect())
        }
        SceneSpinBoundary::SpecifiedSpinFlux {
            id,
            surfaces,
            normal_spin_flux_apm2,
        } => {
            finite_vec3(
                *normal_spin_flux_apm2,
                &format!("{path}.normal_spin_flux_Apm2"),
                false,
            )?;
            (id, surfaces.iter().collect())
        }
        SceneSpinBoundary::PeriodicSpin {
            id,
            minus_surface,
            plus_surface,
            translation_m,
        } => {
            finite_vec3(*translation_m, &format!("{path}.translation_m"), true)?;
            (id, vec![minus_surface, plus_surface])
        }
    };
    if id.trim().is_empty() || surfaces.is_empty() {
        return Err(SceneDocumentValidationError::new(format!(
            "{path} requires a non-empty id and surface selection"
        )));
    }
    for (index, surface) in surfaces.into_iter().enumerate() {
        validate_scene_surface_ref(surface, object_ids, &format!("{path}.surfaces[{index}]"))?;
    }
    Ok(())
}

fn validate_current_transport(
    index: usize,
    transport: &KnownSceneCurrentTransport,
    scene: &SceneDocument,
    object_ids: &BTreeSet<String>,
) -> Result<(), SceneDocumentValidationError> {
    if transport.name.trim().is_empty() {
        return Err(SceneDocumentValidationError::new(format!(
            "current_transports[{index}].name must not be empty"
        )));
    }
    if let Some(region) = &transport.solve_region {
        require_reference(
            region,
            object_ids,
            &format!("current_transports[{index}].solve_region"),
        )?;
    }
    if let Some(conductivity) = transport.conductivity_s_per_m {
        positive(
            conductivity,
            &format!("current_transports[{index}].conductivity_s_per_m"),
        )?;
    }
    if let Some(envelope) = transport.time_envelope.as_ref() {
        validate_time_envelope_path(
            &format!("current_transports[{index}].time_envelope"),
            envelope,
        )?;
    }
    match transport.model {
        CurrentTransportModel::PrescribedDensity => {
            if !transport.domain.is_empty()
                || !transport.materials.is_empty()
                || !transport.boundaries.is_empty()
                || transport.gauge.is_some()
                || transport.solver.is_some()
            {
                return Err(SceneDocumentValidationError::new(format!(
                    "current_transports[{index}] prescribed_density must not define an ohmic charge solve"
                )));
            }
            let density = transport.current_density.ok_or_else(|| {
                SceneDocumentValidationError::new(format!(
                    "current_transports[{index}] prescribed_density requires current_density"
                ))
            })?;
            finite_vec3(
                density,
                &format!("current_transports[{index}].current_density"),
                false,
            )?;
        }
        CurrentTransportModel::OhmicPoisson if transport.current_density.is_some() => {
            return Err(SceneDocumentValidationError::new(format!(
                "current_transports[{index}] ohmic_poisson must not define current_density"
            )));
        }
        CurrentTransportModel::OhmicPoisson => {
            if transport.solve_region.is_some() || transport.conductivity_s_per_m.is_some() {
                return Err(SceneDocumentValidationError::new(format!(
                    "current_transports[{index}] legacy ohmic_poisson solve_region/conductivity_s_per_m is ambiguous"
                )));
            }
            validate_scene_charge_contract(index, transport, scene, object_ids)?;
        }
        CurrentTransportModel::MagnetoresistivePoisson => {
            if transport.coupling != SceneTransportCoupling::Bidirectional {
                return Err(SceneDocumentValidationError::new(format!(
                    "current_transports[{index}] magnetoresistive_poisson requires coupling=bidirectional"
                )));
            }
            if transport.current_density.is_some()
                || transport.solve_region.is_some()
                || transport.conductivity_s_per_m.is_some()
            {
                return Err(SceneDocumentValidationError::new(format!(
                    "current_transports[{index}] magnetoresistive_poisson does not accept legacy current or solve fields"
                )));
            }
            validate_scene_charge_contract(index, transport, scene, object_ids)?;
        }
    }
    if let Some(value) = transport.external_lead_preparation.as_ref() {
        let prefix = format!("current_transports[{index}].external_lead_preparation");
        if transport.model != CurrentTransportModel::OhmicPoisson
            || transport.coupling != SceneTransportCoupling::OneWay
            || transport.conservative_current_source.is_some()
            || transport.conservative_current_view.is_some()
            || transport.structured_current_closure.is_some()
            || transport.time_envelope.is_some()
        {
            return Err(SceneDocumentValidationError::new(format!("{prefix} requires static one-way ohmic_poisson and no source/view/closure")));
        }
        let preparation: fullmag_ir::ExternalLeadPreparationIR = serde_json::from_value(
            serde_json::to_value(value).expect("JSON object is serializable"),
        ).map_err(|error| SceneDocumentValidationError::new(format!("{prefix}: {error}")))?;
        let errors = preparation.validation_errors(&prefix);
        if !errors.is_empty() {
            return Err(SceneDocumentValidationError::new(errors.join("; ")));
        }
        for extension in &preparation.extensions {
            if !object_ids.contains(&extension.object_id)
                || !transport.domain.iter().any(|region| region.object_id == extension.object_id)
            {
                return Err(SceneDocumentValidationError::new(format!("{prefix} observation '{}' must belong to an existing charge-domain object", extension.observation_id)));
            }
        }
    }
    if let Some(value) = transport.conservative_current_source.as_ref() {
        if transport.model != CurrentTransportModel::OhmicPoisson
            || transport.coupling != SceneTransportCoupling::OneWay
            || transport.conservative_current_view.is_some()
            || transport.structured_current_closure.is_some()
            || transport.time_envelope.is_some()
        {
            return Err(SceneDocumentValidationError::new(format!("current_transports[{index}].conservative_current_source requires one-way ohmic_poisson and no other source/view")));
        }
        let source: fullmag_ir::ConservativeCurrentSourceIR = serde_json::from_value(
            serde_json::to_value(value).expect("JSON object is serializable"),
        )
        .map_err(|error| {
            SceneDocumentValidationError::new(format!(
                "current_transports[{index}].conservative_current_source: {error}"
            ))
        })?;
        let errors = source.validation_errors(&format!(
            "current_transports[{index}].conservative_current_source"
        ));
        if !errors.is_empty() {
            return Err(SceneDocumentValidationError::new(errors.join("; ")));
        }
        for observation in source.terminal_observations() {
            if !object_ids.contains(&observation.object_id)
                || !transport
                    .domain
                    .iter()
                    .any(|region| region.object_id == observation.object_id)
            {
                return Err(SceneDocumentValidationError::new(format!("current_transports[{index}].conservative_current_source observation '{}' must belong to an existing charge-domain object", observation.id)));
            }
        }
    }
    if let Some(view) = transport.conservative_current_view.as_ref() {
        if transport.model != CurrentTransportModel::OhmicPoisson
            || transport.coupling != SceneTransportCoupling::OneWay
        {
            return Err(SceneDocumentValidationError::new(format!(
                "current_transports[{index}].conservative_current_view requires model=ohmic_poisson and coupling=one_way"
            )));
        }
        validate_scene_conservative_current_view(index, view)?;
    }
    if transport.conservative_current_view.is_some()
        && transport.structured_current_closure.is_some()
    {
        return Err(SceneDocumentValidationError::new(format!(
            "current_transports[{index}] conservative_current_view and structured_current_closure are mutually exclusive"
        )));
    }
    if let Some(closure) = transport.structured_current_closure.as_ref() {
        if transport.model != CurrentTransportModel::OhmicPoisson
            || transport.coupling != SceneTransportCoupling::OneWay
        {
            return Err(SceneDocumentValidationError::new(format!(
                "current_transports[{index}].structured_current_closure requires model=ohmic_poisson and coupling=one_way"
            )));
        }
        validate_scene_structured_current_closure(index, closure, scene, object_ids)?;
    }
    Ok(())
}

fn validate_scene_structured_current_closure(
    index: usize,
    closure: &SceneStructuredCurrentClosure,
    scene: &SceneDocument,
    object_ids: &BTreeSet<String>,
) -> Result<(), SceneDocumentValidationError> {
    let prefix = format!("current_transports[{index}].structured_current_closure");
    let typed: fullmag_ir::StructuredCurrentClosureIR = serde_json::from_value(
        serde_json::to_value(closure).expect("typed closure is serializable"),
    ).map_err(|error| SceneDocumentValidationError::new(format!("{prefix}: {error}")))?;
    let errors = typed.validation_errors(&format!("current_transports[{index}]"));
    if !errors.is_empty() {
        return Err(SceneDocumentValidationError::new(errors.join("; ")));
    }
    let SceneStructuredCurrentClosure::ClosedGeometry { source_cuts, .. } = closure;
    for (cut_index, cut) in source_cuts.iter().enumerate() {
        validate_spin_region_ref(
            scene,
            &cut.region,
            object_ids,
            &format!("{prefix}.source_cuts[{cut_index}].region"),
            true,
        )?;
    }
    Ok(())
}

fn is_authored_closed_loop(transport: &KnownSceneCurrentTransport) -> bool {
    matches!(&transport.structured_current_closure,
        Some(SceneStructuredCurrentClosure::ClosedGeometry { schema_version, .. })
            if schema_version == "structured_current_closure.v2")
}

fn is_prepared_closed_loop(transport: &KnownSceneCurrentTransport) -> bool {
    transport.conservative_current_source.as_ref().is_some_and(|source|
        source.get("kind").and_then(Value::as_str) == Some("closed_geometry_potential_jump")
            && source.get("schema_version").and_then(Value::as_str) == Some("conservative_current_source.v2"))
}

fn validate_scene_closed_loop_owner(
    index: usize,
    transport: &KnownSceneCurrentTransport,
    scene: &SceneDocument,
) -> Result<(), SceneDocumentValidationError> {
    if !is_authored_closed_loop(transport) && !is_prepared_closed_loop(transport) { return Ok(()); }
    let prefix = format!("current_transports[{index}]");
    let owner = &transport.domain[0].object_id; // The charge contract has validated one complete owner.
    let object = scene.objects.iter().find(|object| &object.id == owner)
        .ok_or_else(|| SceneDocumentValidationError::new(format!("{prefix} closed-loop owner is missing")))?;
    let params = &object.geometry.geometry_params;
    let cpw = object.geometry.geometry_kind == "CPWAntennaLayout";
    if (!cpw && object.geometry.geometry_kind != "MicrostripAntennaLayout") || params.pointer("/loop/enabled").and_then(Value::as_bool) != Some(true) {
        return Err(SceneDocumentValidationError::new(format!("{prefix} closed loop requires an explicitly enabled MicrostripAntennaLayout or CPWAntennaLayout loop")));
    }
    let geometry = crate::validate_geometry_scene(scene, crate::GeometryBackendTarget::Fem);
    if let Some(error) = geometry.diagnostics.iter().find(|diagnostic|
        diagnostic.object_id.as_deref() == Some(owner.as_str()) && diagnostic.severity == crate::GeometryDiagnosticSeverity::Error) {
        return Err(SceneDocumentValidationError::new(format!("{prefix} closed-loop geometry: {}", error.message)));
    }
    let loop_params = &params["loop"];
    let conductor_id = |kind: &str| params.get("conductors").and_then(Value::as_array)
        .and_then(|parts| parts.iter().find(|part| part.get("kind").and_then(Value::as_str) == Some(kind)))
        .and_then(|part| part.get("id")).and_then(Value::as_str).unwrap_or(kind).to_string();
    let mut parts = if cpw {
        vec![conductor_id("signal"), conductor_id("ground_left"), conductor_id("ground_right")]
    } else {
        vec![conductor_id("signal"), conductor_id("return")]
    };
    let inlet_index = parts.len();
    let mut conductivity = vec![params["conductivity_s_per_m"].as_f64(); parts.len()];
    for side in ["inlet", "outlet"] {
        parts.push(loop_params[format!("{side}_connection_part_id")].as_str().unwrap_or("").to_string());
        conductivity.push(loop_params[format!("{side}_connection_conductivity_s_per_m")].as_f64());
    }
    if parts.iter().any(|part| part.trim().is_empty()) || parts.iter().collect::<BTreeSet<_>>().len() != parts.len() {
        return Err(SceneDocumentValidationError::new(format!("{prefix} closed-loop geometry requires distinct part IDs for every conductor and connection")));
    }
    if cpw {
        // The CPW preview geometry parser does not validate the finite end connections.
        serde_json::from_value::<fullmag_ir::CpwClosedLoopIR>(loop_params.clone())
            .map_err(|error| SceneDocumentValidationError::new(format!("{prefix} CPW loop: {error}")))?;
        for side in ["inlet", "outlet"] {
            let length = loop_params[format!("{side}_connection_length_m")].as_f64().unwrap_or(f64::NAN);
            let crossbar = loop_params[format!("{side}_crossbar_length_m")].as_f64().unwrap_or(f64::NAN);
            let sigma = loop_params[format!("{side}_connection_conductivity_s_per_m")].as_f64().unwrap_or(f64::NAN);
            if !length.is_finite() || !crossbar.is_finite() || !sigma.is_finite()
                || !(length > crossbar && crossbar > 0.0 && sigma > 0.0) {
                return Err(SceneDocumentValidationError::new(format!("{prefix} CPW loop requires finite positive connections, positive-length necks and conductivity")));
            }
        }
    }
    if transport.materials.len() != parts.len()
        && !(transport.materials.len() == 1 && transport.materials[0].region.region_id.is_none()) {
        return Err(SceneDocumentValidationError::new(format!("{prefix} materials must cover exactly the authored closed-loop parts or the whole owner")));
    }
    for (part, sigma) in parts.iter().zip(conductivity) {
        let assignments: Vec<_> = transport.materials.iter().filter(|assignment|
            assignment.region.region_id.as_ref().map_or(true, |id| id == part)).collect();
        if assignments.len() != 1 || sigma != Some(assignments[0].material.sigma_spm) {
            return Err(SceneDocumentValidationError::new(format!("{prefix} material for part '{part}' must exactly match its authored geometry conductivity")));
        }
    }
    if let Some(SceneStructuredCurrentClosure::ClosedGeometry { source_cuts, .. }) = &transport.structured_current_closure {
        let cut = &source_cuts[0]; // Canonical v2 closure validation requires one cut.
        let (axis, lower, upper) = if cpw {
            (crate::SceneStructuredCutAxis::X,
             -loop_params["inlet_connection_length_m"].as_f64().unwrap_or(f64::NAN)
                 + loop_params["inlet_crossbar_length_m"].as_f64().unwrap_or(f64::NAN), 0.0)
        } else {
            let thickness = params["thickness_m"].as_f64().unwrap_or(f64::NAN);
            let gap = params["return_offset_m"].as_f64().unwrap_or(f64::NAN);
            (crate::SceneStructuredCutAxis::Z, -thickness / 2.0 - gap, -thickness / 2.0)
        };
        if cut.region.object_id != *owner || cut.region.region_id.as_ref() != Some(&parts[inlet_index])
            || cut.plane.axis != axis
            || !(cut.plane.offset_m > lower && cut.plane.offset_m < upper) {
            return Err(SceneDocumentValidationError::new(format!("{prefix} source cut must match the inlet axis and lie strictly in the inlet bridge clearance or central GSG neck of the complete owner")));
        }
    }
    if let Some(source) = &transport.conservative_current_source {
        if source.get("object_id").and_then(Value::as_str) != Some(owner.as_str()) {
            return Err(SceneDocumentValidationError::new(format!("{prefix} prepared source must belong to the complete owner")));
        }
    }
    Ok(())
}

fn validate_scene_conservative_current_view(
    index: usize,
    view: &BTreeMap<String, Value>,
) -> Result<(), SceneDocumentValidationError> {
    let prefix = format!("current_transports[{index}].conservative_current_view");
    let object = view;

    let stable_vertex_ids = object
        .get("stable_vertex_ids")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            SceneDocumentValidationError::new(format!(
                "{prefix}.stable_vertex_ids must be a non-empty array"
            ))
        })?;
    if stable_vertex_ids.is_empty() {
        return Err(SceneDocumentValidationError::new(format!(
            "{prefix}.stable_vertex_ids must be a non-empty array"
        )));
    }
    let mut stable_ids = BTreeSet::new();
    for (position, value) in stable_vertex_ids.iter().enumerate() {
        let id = value.as_u64().filter(|id| *id > 0).ok_or_else(|| {
            SceneDocumentValidationError::new(format!(
                "{prefix}.stable_vertex_ids[{position}] must be a positive integer"
            ))
        })?;
        if !stable_ids.insert(id) {
            return Err(SceneDocumentValidationError::new(format!(
                "{prefix}.stable_vertex_ids contains duplicate id {id}"
            )));
        }
    }

    let boundary_faces = object
        .get("boundary_faces")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            SceneDocumentValidationError::new(format!(
                "{prefix}.boundary_faces must be a non-empty array"
            ))
        })?;
    if boundary_faces.is_empty() {
        return Err(SceneDocumentValidationError::new(format!(
            "{prefix}.boundary_faces must be a non-empty array"
        )));
    }
    let mut boundary_ids = BTreeSet::new();
    let mut source_cut_faces = BTreeSet::new();
    let mut boundary_roles = BTreeMap::new();
    for (position, value) in boundary_faces.iter().enumerate() {
        let path = format!("{prefix}.boundary_faces[{position}]");
        let face = value.as_object().ok_or_else(|| {
            SceneDocumentValidationError::new(format!("{path} must be a JSON object"))
        })?;
        let ids = parse_scene_face_vertex_ids(
            face.get("face_vertex_ids"),
            &format!("{path}.face_vertex_ids"),
        )?;
        if !boundary_ids.insert(ids) {
            return Err(SceneDocumentValidationError::new(format!(
                "{path}.face_vertex_ids duplicates another boundary face"
            )));
        }
        let role = face.get("role").and_then(Value::as_str).ok_or_else(|| {
            SceneDocumentValidationError::new(format!("{path}.role must be a string"))
        })?;
        if !matches!(
            role,
            "insulating_outer" | "source_cut" | "closure_interface"
        ) {
            return Err(SceneDocumentValidationError::new(format!(
                "{path}.role is unsupported"
            )));
        }
        let circuit = face.get("circuit_id");
        if role == "insulating_outer" {
            if circuit.is_some() {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path}.circuit_id is forbidden for insulating_outer"
                )));
            }
        } else {
            let circuit = circuit
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty());
            if circuit.is_none() {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path}.circuit_id is required for driven boundary roles"
                )));
            }
        }
        if role == "source_cut" {
            source_cut_faces.insert(ids);
        }
        boundary_roles.insert(ids, role.to_string());
    }

    let identity = required_scene_object(object.get("identity"), &format!("{prefix}.identity"))?;
    let identity_fields = [
        "source_module_id",
        "source_state_revision",
        "source_field_digest",
        "conductivity_digest",
        "mesh_revision",
        "topology_revision",
        "geometry_digest",
        "envelope_revision",
        "envelope_digest",
    ];
    for field in identity_fields {
        require_scene_string(identity.get(field), &format!("{prefix}.identity.{field}"))?;
    }
    require_scene_finite_number(
        identity.get("evaluated_envelope_multiplier"),
        &format!("{prefix}.identity.evaluated_envelope_multiplier"),
    )?;
    require_scene_finite_number(
        identity.get("evaluation_time_s"),
        &format!("{prefix}.identity.evaluation_time_s"),
    )?;
    require_scene_positive_integer(
        identity.get("stage_identity"),
        &format!("{prefix}.identity.stage_identity"),
    )?;

    let pins = required_scene_object(object.get("pins"), &format!("{prefix}.pins"))?;
    let pin_fields = [
        "required_source_state_revision",
        "required_source_field_digest",
        "required_mesh_revision",
        "required_topology_revision",
    ];
    for field in pin_fields {
        require_scene_string(pins.get(field), &format!("{prefix}.pins.{field}"))?;
    }
    for (pin, identity_field) in [
        ("required_source_state_revision", "source_state_revision"),
        ("required_source_field_digest", "source_field_digest"),
        ("required_mesh_revision", "mesh_revision"),
        ("required_topology_revision", "topology_revision"),
    ] {
        if pins.get(pin).and_then(Value::as_str)
            != identity.get(identity_field).and_then(Value::as_str)
        {
            return Err(SceneDocumentValidationError::new(format!(
                "{prefix}.pins.{pin} must match identity.{identity_field}"
            )));
        }
    }

    let closure = required_scene_object(object.get("closure"), &format!("{prefix}.closure"))?;
    let closure_kind =
        require_scene_string(closure.get("kind"), &format!("{prefix}.closure.kind"))?;
    if closure_kind == "external_lead" {
        for field in [
            "operator_version",
            "revision",
            "digest",
            "drive_id",
            "lead_conductivity_digest",
        ] {
            require_scene_string(closure.get(field), &format!("{prefix}.closure.{field}"))?;
        }
        if closure.get("operator_version").and_then(Value::as_str)
            != Some("fem_closed_current_extension.v1")
        {
            return Err(SceneDocumentValidationError::new(format!(
                "{prefix}.closure.operator_version must be fem_closed_current_extension.v1"
            )));
        }
        let drive = require_scene_finite_number(
            closure.get("outer_electrode_potential_drop_v"),
            &format!("{prefix}.closure.outer_electrode_potential_drop_v"),
        )?;
        if drive == 0.0 {
            return Err(SceneDocumentValidationError::new(format!(
                "{prefix}.closure.outer_electrode_potential_drop_v must be non-zero"
            )));
        }
        let lead_mesh_value = closure.get("lead_mesh").ok_or_else(|| {
            SceneDocumentValidationError::new(format!(
                "{prefix}.closure.lead_mesh must be a complete MeshIR payload"
            ))
        })?;
        let lead_mesh: MeshIR =
            serde_json::from_value(lead_mesh_value.clone()).map_err(|error| {
                SceneDocumentValidationError::new(format!(
                    "{prefix}.closure.lead_mesh is not a valid MeshIR: {error}"
                ))
            })?;
        let lead_elements = lead_mesh.require_tet4_elements().map_err(|error| {
            SceneDocumentValidationError::new(format!(
                "{prefix}.closure.lead_mesh requires tet4 cells: {error}"
            ))
        })?;
        let lead_faces = lead_mesh.require_tri3_boundary_faces().map_err(|error| {
            SceneDocumentValidationError::new(format!(
                "{prefix}.closure.lead_mesh requires tri3 boundary faces: {error}"
            ))
        })?;
        let lead_ids = closure
            .get("lead_stable_vertex_ids")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                SceneDocumentValidationError::new(format!(
                    "{prefix}.closure.lead_stable_vertex_ids must be a non-empty array"
                ))
            })?;
        if lead_ids.len() != lead_mesh.nodes.len()
            || lead_ids.is_empty()
            || lead_ids
                .iter()
                .any(|value| value.as_u64().is_none_or(|id| id == 0))
        {
            return Err(SceneDocumentValidationError::new(format!(
                "{prefix}.closure.lead_stable_vertex_ids must identify every lead node"
            )));
        }
        let lead_ids = lead_ids
            .iter()
            .map(|value| value.as_u64().expect("checked above"))
            .collect::<Vec<_>>();
        if lead_ids.iter().collect::<BTreeSet<_>>().len() != lead_ids.len()
            || lead_ids
                .iter()
                .any(|id| stable_vertex_ids.iter().any(|device_id| device_id == id))
        {
            return Err(SceneDocumentValidationError::new(format!(
                "{prefix}.closure lead stable IDs must be unique and disjoint from device IDs"
            )));
        }
        let conductivity = closure
            .get("lead_conductivity_spm_per_element")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                SceneDocumentValidationError::new(format!(
                    "{prefix}.closure.lead_conductivity_spm_per_element must be an array"
                ))
            })?;
        if conductivity.len() != lead_elements.len()
            || conductivity.iter().any(|value| {
                value
                    .as_f64()
                    .is_none_or(|sigma| !sigma.is_finite() || sigma <= 0.0)
            })
        {
            return Err(SceneDocumentValidationError::new(format!(
                "{prefix}.closure.lead_conductivity_spm_per_element must contain one positive finite value per tet4"
            )));
        }
        let mut lead_boundary_keys = BTreeSet::new();
        for face in lead_faces {
            let mut key = [0_u64; 3];
            for (slot, local) in face.iter().enumerate() {
                key[slot] = lead_ids.get(*local as usize).copied().ok_or_else(|| {
                    SceneDocumentValidationError::new(format!(
                        "{prefix}.closure lead boundary face references an unknown node"
                    ))
                })?;
            }
            key.sort_unstable();
            lead_boundary_keys.insert(key);
        }
        let interface_pairs = closure
            .get("interface_pairs")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                SceneDocumentValidationError::new(format!(
                    "{prefix}.closure.interface_pairs must be a non-empty array"
                ))
            })?;
        if interface_pairs.is_empty() {
            return Err(SceneDocumentValidationError::new(format!(
                "{prefix}.closure.interface_pairs must be a non-empty array"
            )));
        }
        let mut used_device = BTreeSet::new();
        let mut used_lead = BTreeSet::new();
        for (position, value) in interface_pairs.iter().enumerate() {
            let path = format!("{prefix}.closure.interface_pairs[{position}]");
            let pair = value.as_array().ok_or_else(|| {
                SceneDocumentValidationError::new(format!("{path} must contain two face arrays"))
            })?;
            if pair.len() != 2 {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path} must contain two face arrays"
                )));
            }
            let device_face = parse_scene_face_vertex_ids(pair.first(), &format!("{path}[0]"))?;
            let lead_face = parse_scene_face_vertex_ids(pair.get(1), &format!("{path}[1]"))?;
            if !boundary_roles
                .get(&device_face)
                .is_some_and(|role| role == "closure_interface")
                || !lead_boundary_keys.contains(&lead_face)
                || !used_device.insert(device_face)
                || !used_lead.insert(lead_face)
            {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path} must map unique closure-interface and lead boundary faces"
                )));
            }
        }
        if boundary_roles
            .iter()
            .any(|(face, role)| role == "closure_interface" && !used_device.contains(face))
        {
            return Err(SceneDocumentValidationError::new(format!(
                "{prefix}.closure.interface_pairs must cover every closure_interface face"
            )));
        }
        let mut electrode_faces = BTreeSet::new();
        for field in [
            "minus_outer_electrode_face_vertex_ids",
            "plus_outer_electrode_face_vertex_ids",
        ] {
            let faces = closure
                .get(field)
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    SceneDocumentValidationError::new(format!(
                        "{prefix}.closure.{field} must be a non-empty array"
                    ))
                })?;
            if faces.is_empty() {
                return Err(SceneDocumentValidationError::new(format!(
                    "{prefix}.closure.{field} must be a non-empty array"
                )));
            }
            for (position, value) in faces.iter().enumerate() {
                let face = parse_scene_face_vertex_ids(
                    Some(value),
                    &format!("{prefix}.closure.{field}[{position}]"),
                )?;
                if !lead_boundary_keys.contains(&face)
                    || used_lead.contains(&face)
                    || !electrode_faces.insert(face)
                {
                    return Err(SceneDocumentValidationError::new(format!(
                        "{prefix}.closure.{field}[{position}] is invalid, duplicated, or paired at the interface"
                    )));
                }
            }
        }
        if closure.get("source_cuts").is_some() {
            return Err(SceneDocumentValidationError::new(format!(
                "{prefix}.closure.source_cuts is forbidden for external_lead"
            )));
        }
    } else if closure_kind != "closed_geometry" {
        return Err(SceneDocumentValidationError::new(format!(
            "{prefix}.closure.kind '{closure_kind}' is unsupported"
        )));
    }
    if closure_kind == "closed_geometry" {
        for field in ["operator_version", "revision", "digest"] {
            require_scene_string(closure.get(field), &format!("{prefix}.closure.{field}"))?;
        }
        let source_cuts = closure
            .get("source_cuts")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                SceneDocumentValidationError::new(format!(
                    "{prefix}.closure.source_cuts must be a non-empty array"
                ))
            })?;
        if source_cuts.is_empty() {
            return Err(SceneDocumentValidationError::new(format!(
                "{prefix}.closure.source_cuts must be a non-empty array"
            )));
        }
        let mut source_cut_ids = BTreeSet::new();
        for (position, value) in source_cuts.iter().enumerate() {
            let path = format!("{prefix}.closure.source_cuts[{position}]");
            let cut = required_scene_object(Some(value), &path)?;
            let id = require_scene_string(cut.get("id"), &format!("{path}.id"))?;
            if !source_cut_ids.insert(id) {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path}.id duplicates another source cut"
                )));
            }
            let translation = cut
                .get("translation_m")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    SceneDocumentValidationError::new(format!(
                        "{path}.translation_m must contain three finite values"
                    ))
                })?;
            if translation.len() != 3
                || translation.iter().any(|value| {
                    value
                        .as_f64()
                        .is_none_or(|component| !component.is_finite())
                })
                || translation
                    .iter()
                    .all(|value| value.as_f64().is_some_and(|component| component == 0.0))
            {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path}.translation_m must contain a finite nonzero vector"
                )));
            }
            require_scene_finite_number(
                cut.get("potential_drop_v"),
                &format!("{path}.potential_drop_v"),
            )?;
            let pairs = cut
                .get("face_pairs")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    SceneDocumentValidationError::new(format!(
                        "{path}.face_pairs must be a non-empty array"
                    ))
                })?;
            if pairs.is_empty() {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path}.face_pairs must be a non-empty array"
                )));
            }
            for (pair_position, pair_value) in pairs.iter().enumerate() {
                let pair_path = format!("{path}.face_pairs[{pair_position}]");
                let pair = required_scene_object(Some(pair_value), &pair_path)?;
                let mut pair_faces = Vec::with_capacity(2);
                for field in ["minus_face_vertex_ids", "plus_face_vertex_ids"] {
                    let ids = parse_scene_face_vertex_ids(
                        pair.get(field),
                        &format!("{pair_path}.{field}"),
                    )?;
                    pair_faces.push(ids);
                    if !source_cut_faces.contains(&ids) {
                        return Err(SceneDocumentValidationError::new(format!(
                            "{pair_path}.{field} must reference a boundary face with role source_cut"
                        )));
                    }
                }
                if pair_faces[0] == pair_faces[1] {
                    return Err(SceneDocumentValidationError::new(format!(
                        "{pair_path} must pair distinct minus and plus faces"
                    )));
                }
            }
        }
    }

    for field in [
        "algebraic_relative_tolerance",
        "physical_relative_gate",
        "physical_absolute_gate_a",
    ] {
        let value = require_scene_finite_number(object.get(field), &format!("{prefix}.{field}"))?;
        if value <= 0.0 {
            return Err(SceneDocumentValidationError::new(format!(
                "{prefix}.{field} must be > 0"
            )));
        }
    }
    if let Some(value) = object.get("reference_mpi_gather_broadcast") {
        if !value.is_boolean() {
            return Err(SceneDocumentValidationError::new(format!(
                "{prefix}.reference_mpi_gather_broadcast must be boolean"
            )));
        }
    }
    Ok(())
}

fn required_scene_object<'a>(
    value: Option<&'a Value>,
    path: &str,
) -> Result<&'a serde_json::Map<String, Value>, SceneDocumentValidationError> {
    value
        .and_then(Value::as_object)
        .ok_or_else(|| SceneDocumentValidationError::new(format!("{path} must be a JSON object")))
}

fn require_scene_string<'a>(
    value: Option<&'a Value>,
    path: &str,
) -> Result<&'a str, SceneDocumentValidationError> {
    value
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            SceneDocumentValidationError::new(format!("{path} must be a non-empty string"))
        })
}

fn require_scene_finite_number(
    value: Option<&Value>,
    path: &str,
) -> Result<f64, SceneDocumentValidationError> {
    let value = value.and_then(Value::as_f64).ok_or_else(|| {
        SceneDocumentValidationError::new(format!("{path} must be a finite number"))
    })?;
    if !value.is_finite() {
        return Err(SceneDocumentValidationError::new(format!(
            "{path} must be a finite number"
        )));
    }
    Ok(value)
}

fn require_scene_positive_integer(
    value: Option<&Value>,
    path: &str,
) -> Result<u64, SceneDocumentValidationError> {
    let value = value
        .and_then(Value::as_u64)
        .filter(|value| *value > 0)
        .ok_or_else(|| {
            SceneDocumentValidationError::new(format!("{path} must be a positive integer"))
        })?;
    Ok(value)
}

fn parse_scene_face_vertex_ids(
    value: Option<&Value>,
    path: &str,
) -> Result<[u64; 3], SceneDocumentValidationError> {
    let values = value.and_then(Value::as_array).ok_or_else(|| {
        SceneDocumentValidationError::new(format!("{path} must contain three positive integers"))
    })?;
    if values.len() != 3 {
        return Err(SceneDocumentValidationError::new(format!(
            "{path} must contain three positive integers"
        )));
    }
    let parsed = values
        .iter()
        .map(|value| value.as_u64().filter(|value| *value > 0))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| {
            SceneDocumentValidationError::new(format!(
                "{path} must contain three positive integers"
            ))
        })?;
    let ids = [parsed[0], parsed[1], parsed[2]];
    if ids[0] >= ids[1] || ids[1] >= ids[2] {
        return Err(SceneDocumentValidationError::new(format!(
            "{path} must be strictly ascending"
        )));
    }
    Ok(ids)
}

fn validate_scene_charge_contract(
    index: usize,
    transport: &KnownSceneCurrentTransport,
    scene: &SceneDocument,
    object_ids: &BTreeSet<String>,
) -> Result<(), SceneDocumentValidationError> {
    let prefix = format!("current_transports[{index}]");
    let closed_loop = is_authored_closed_loop(transport) || is_prepared_closed_loop(transport);
    if closed_loop && (transport.domain.len() != 1 || transport.domain[0].region_id.is_some()
        || transport.model != CurrentTransportModel::OhmicPoisson || transport.coupling != SceneTransportCoupling::OneWay
        || !transport.boundaries.is_empty() || transport.gauge != Some(SceneChargePotentialGauge::ZeroMean)
        || transport.time_envelope.is_some()) {
        return Err(SceneDocumentValidationError::new(format!("{prefix} closed loop requires one complete owner, static one-way Ohmic transport, empty boundaries and gauge=zero_mean")));
    }
    if transport.domain.is_empty()
        || transport.materials.is_empty()
        || (transport.boundaries.is_empty() && transport.conservative_current_source.is_none()
            && transport.external_lead_preparation.is_none() && !is_authored_closed_loop(transport))
        || transport.gauge.is_none()
        || transport.solver.is_none()
    {
        return Err(SceneDocumentValidationError::new(format!(
            "{prefix} ohmic_poisson requires non-empty domain, materials, boundaries, gauge, and solver"
        )));
    }
    if transport.conservative_current_source.is_some()
        && (!transport.boundaries.is_empty()
            || transport.gauge != Some(if is_prepared_closed_loop(transport) { SceneChargePotentialGauge::ZeroMean } else { SceneChargePotentialGauge::TerminalReference }))
    {
        return Err(SceneDocumentValidationError::new(format!("{prefix}.conservative_current_source requires empty boundaries and its source-specific gauge (v1 terminal_reference; v2 zero_mean)")));
    }
    if transport.external_lead_preparation.is_some()
        && (!transport.boundaries.is_empty()
            || transport.gauge != Some(SceneChargePotentialGauge::TerminalReference))
    {
        return Err(SceneDocumentValidationError::new(format!("{prefix}.external_lead_preparation requires empty boundaries and gauge=terminal_reference")));
    }
    let mut domain = BTreeSet::new();
    for (region_index, region) in transport.domain.iter().enumerate() {
        validate_spin_region_ref(
            scene,
            region,
            object_ids,
            &format!("{prefix}.domain[{region_index}]"),
            true,
        )?;
        if !domain.insert((region.object_id.clone(), region.region_id.clone())) {
            return Err(SceneDocumentValidationError::new(format!(
                "{prefix}.domain contains duplicate regions"
            )));
        }
    }
    let mut assigned = BTreeSet::new();
    for (material_index, assignment) in transport.materials.iter().enumerate() {
        validate_spin_region_ref(
            scene,
            &assignment.region,
            object_ids,
            &format!("{prefix}.materials[{material_index}].region"),
            true,
        )?;
        let key = (
            assignment.region.object_id.clone(),
            assignment.region.region_id.clone(),
        );
        let selected = domain.contains(&key) || closed_loop && key.0 == transport.domain[0].object_id && key.1.is_some();
        if !selected || !assigned.insert(key) {
            return Err(SceneDocumentValidationError::new(format!(
                "{prefix}.materials must map every domain region exactly once"
            )));
        }
        positive(
            assignment.material.sigma_spm,
            &format!("{prefix}.materials[{material_index}].material.sigma_Spm"),
        )?;
        let anisotropic = [
            assignment.material.sigma_parallel_spm,
            assignment.material.sigma_perpendicular_spm,
            assignment.material.sigma_ahe_spm,
        ];
        let reciprocal = transport.coupling == SceneTransportCoupling::Bidirectional
            || transport.model == CurrentTransportModel::MagnetoresistivePoisson;
        if reciprocal {
            match anisotropic {
                [Some(parallel), Some(perpendicular), Some(ahe)] => {
                    positive(
                        parallel,
                        &format!(
                            "{prefix}.materials[{material_index}].material.sigma_parallel_Spm"
                        ),
                    )?;
                    positive(
                        perpendicular,
                        &format!(
                            "{prefix}.materials[{material_index}].material.sigma_perpendicular_Spm"
                        ),
                    )?;
                    finite(
                        ahe,
                        &format!("{prefix}.materials[{material_index}].material.sigma_AHE_Spm"),
                    )?;
                }
                _ => {
                    return Err(SceneDocumentValidationError::new(format!(
                        "{prefix}.materials[{material_index}] magnetoresistive_poisson requires sigma_parallel_Spm, sigma_perpendicular_Spm, and sigma_AHE_Spm"
                    )));
                }
            }
        } else if anisotropic.iter().any(Option::is_some) {
            return Err(SceneDocumentValidationError::new(format!(
                "{prefix}.materials[{material_index}] anisotropic conductivity is valid only for magnetoresistive_poisson"
            )));
        }
    }
    let complete_loop_materials = closed_loop && (assigned == domain || matches!(assigned.len(), 4 | 5) && assigned.iter().all(|(_, part)| part.is_some()));
    if closed_loop && !complete_loop_materials || !closed_loop && assigned != domain {
        return Err(SceneDocumentValidationError::new(format!(
            "{prefix}.materials must map every domain region exactly once (closed loop: one whole-owner or four microstrip/five GSG distinct parts)"
        )));
    }

    let mut boundary_ids = BTreeSet::new();
    let mut surfaces = BTreeSet::new();
    let mut voltage_count = 0usize;
    let mut terminal_count = 0usize;
    let mut current_density_count = 0usize;
    for (boundary_index, boundary) in transport.boundaries.iter().enumerate() {
        let (id, selected_surfaces) = match boundary {
            SceneChargeBoundary::EquipotentialCurrentTerminal { id, surfaces } => {
                terminal_count += 1;
                (id, surfaces)
            }
            SceneChargeBoundary::VoltageElectrode {
                id,
                surfaces,
                potential_v,
            } => {
                voltage_count += 1;
                finite(
                    *potential_v,
                    &format!("{prefix}.boundaries[{boundary_index}].potential_V"),
                )?;
                (id, surfaces)
            }
            SceneChargeBoundary::NormalCurrentElectrode {
                id,
                surfaces,
                outward_current_density_apm2,
            } => {
                current_density_count += 1;
                finite(
                    *outward_current_density_apm2,
                    &format!("{prefix}.boundaries[{boundary_index}].outward_current_density_Apm2"),
                )?;
                (id, surfaces)
            }
            SceneChargeBoundary::Insulating { id, surfaces } => (id, surfaces),
        };
        if id.trim().is_empty() || !boundary_ids.insert(id.as_str()) || selected_surfaces.is_empty()
        {
            return Err(SceneDocumentValidationError::new(format!(
                "{prefix}.boundaries[{boundary_index}] requires a unique non-empty id and surfaces"
            )));
        }
        for (surface_index, surface) in selected_surfaces.iter().enumerate() {
            validate_scene_surface_ref(
                surface,
                object_ids,
                &format!("{prefix}.boundaries[{boundary_index}].surfaces[{surface_index}]"),
            )?;
            if !surfaces.insert((surface.object_id.as_str(), surface.surface_id.as_str())) {
                return Err(SceneDocumentValidationError::new(format!(
                    "{prefix} has conflicting charge boundary assignments for '{}:{}'",
                    surface.object_id, surface.surface_id
                )));
            }
        }
    }
    match transport.gauge {
        Some(SceneChargePotentialGauge::DirichletReference) if voltage_count == 0 => {
            return Err(SceneDocumentValidationError::new(format!(
                "{prefix}.gauge=dirichlet_reference requires a voltage electrode"
            )));
        }
        Some(SceneChargePotentialGauge::ZeroMean) if voltage_count != 0 => {
            return Err(SceneDocumentValidationError::new(format!(
                "{prefix}.gauge=zero_mean conflicts with voltage electrodes"
            )));
        }
        Some(SceneChargePotentialGauge::TerminalReference)
            if transport.conservative_current_source.is_none()
                && transport.external_lead_preparation.is_none()
                && (terminal_count == 0 || voltage_count != 0 || current_density_count != 0) =>
        {
            return Err(SceneDocumentValidationError::new(format!(
                "{prefix}.gauge=terminal_reference requires current terminals and no voltage or current-density electrodes"
            )));
        }
        _ if terminal_count != 0
            && transport.gauge != Some(SceneChargePotentialGauge::TerminalReference) =>
        {
            return Err(SceneDocumentValidationError::new(format!(
                "{prefix} equipotential current terminals require gauge=terminal_reference"
            )));
        }
        _ => {}
    }
    let solver = transport.solver.as_ref().expect("checked above");
    let reciprocal = transport.coupling == SceneTransportCoupling::Bidirectional
        || transport.model == CurrentTransportModel::MagnetoresistivePoisson;
    if terminal_count != 0 && reciprocal {
        return Err(SceneDocumentValidationError::new(format!(
            "{prefix} equipotential current terminals require one-way Ohmic transport"
        )));
    }
    let expected_engine = if reciprocal { "block_gmres" } else { "cg" };
    const FEM_CHARGE_OPERATOR: &str = "fem_charge_conforming_h1_p1.transparent.v1";
    let view_uses_fem = transport.conservative_current_view.is_some()
        && (scene.study.requested_backend.eq_ignore_ascii_case("fem")
            || (scene.study.requested_backend.eq_ignore_ascii_case("auto")
                && solver.operator_version == FEM_CHARGE_OPERATOR));
    let expected_operator = if reciprocal {
        "fdm_coupled_charge_spin_fv_block_gmres.v1"
    } else if terminal_count != 0 || transport.conservative_current_source.is_some()
        || transport.external_lead_preparation.is_some() || closed_loop || view_uses_fem {
        FEM_CHARGE_OPERATOR
    } else if transport.structured_current_closure.is_some() {
        "fv_charge_harmonic_source_cut_v1"
    } else {
        "fv_charge_harmonic_v1"
    };
    let expected_residual = if reciprocal {
        "transport_balance_integrated_l2.v1"
    } else {
        "charge_balance_integrated_l2.v1"
    };
    if solver.engine != expected_engine
        || solver.operator_version != expected_operator
        || solver.physical_residual_version != expected_residual
    {
        return Err(SceneDocumentValidationError::new(format!(
            "{prefix}.solver carries an unsupported charge engine/version"
        )));
    }
    positive(
        solver.linear.relative_tolerance,
        &format!("{prefix}.solver.linear.relative_tolerance"),
    )?;
    nonnegative(
        solver.linear.absolute_tolerance,
        &format!("{prefix}.solver.linear.absolute_tolerance"),
    )?;
    if solver.linear.max_iterations == 0 {
        return Err(SceneDocumentValidationError::new(format!(
            "{prefix}.solver.linear.max_iterations must be positive"
        )));
    }
    Ok(())
}

fn validate_spin_torque(
    index: usize,
    torque: &SceneSpinTorque,
    scene: &SceneDocument,
    object_ids: &BTreeSet<String>,
    transport_ids: &BTreeSet<String>,
    spin_transport_ids: &BTreeSet<String>,
) -> Result<(), SceneDocumentValidationError> {
    let torque = match torque {
        SceneSpinTorque::Known(torque) => torque,
        SceneSpinTorque::Unsupported(_) => {
            return Err(SceneDocumentValidationError::new(format!(
                "spin_torques[{index}] uses an unsupported read-only variant"
            )));
        }
    };
    match torque {
        KnownSceneSpinTorque::ZhangLi {
            schema_version,
            formula_version,
            operator_version,
            target,
            current_density,
            current_source,
            degree,
            beta,
            lande_g,
            ..
        } => {
            validate_current_binding(
                index,
                *current_density,
                current_source.as_deref(),
                transport_ids,
            )?;
            unit_interval_open(*degree, &format!("spin_torques[{index}].degree"))?;
            nonnegative(*beta, &format!("spin_torques[{index}].beta"))?;
            match formula_version {
                crate::ZhangLiFormulaVersion::FullmagV1
                | crate::ZhangLiFormulaVersion::FullmagV2 => {
                    if schema_version.as_deref() != Some("zhang_li_torque.v1")
                        || !matches!(
                            operator_version,
                            Some(crate::ZhangLiOperatorVersion::CentralReferenceV1)
                        )
                    {
                        return Err(SceneDocumentValidationError::new(format!(
                            "spin_torques[{index}] canonical Zhang-Li fullmag contract is incomplete"
                        )));
                    }
                    validate_region_ref(index, target.as_ref(), scene, object_ids)?;
                    positive(
                        lande_g.ok_or_else(|| {
                            SceneDocumentValidationError::new(format!(
                                "spin_torques[{index}].lande_g is required"
                            ))
                        })?,
                        &format!("spin_torques[{index}].lande_g"),
                    )?;
                }
                crate::ZhangLiFormulaVersion::Mumax3V1 => {
                    if schema_version.as_deref() != Some("zhang_li_torque.v1")
                        || !matches!(
                            operator_version,
                            Some(crate::ZhangLiOperatorVersion::Mumax3CentralV1)
                        )
                        || *lande_g != Some(2.0)
                    {
                        return Err(SceneDocumentValidationError::new(format!(
                            "spin_torques[{index}] canonical MuMax3-compatible Zhang-Li requires zl_mumax3_central_v1 and lande_g=2"
                        )));
                    }
                    validate_region_ref(index, target.as_ref(), scene, object_ids)?;
                }
                crate::ZhangLiFormulaVersion::LegacyFullmagV0 => {
                    if schema_version.is_some()
                        || operator_version.is_some()
                        || target.is_some()
                        || lande_g.is_some()
                    {
                        return Err(SceneDocumentValidationError::new(format!(
                            "spin_torques[{index}] legacy Zhang-Li must not define canonical identity or operator fields"
                        )));
                    }
                }
            }
        }
        KnownSceneSpinTorque::Slonczewski {
            formula_version,
            schema_version,
            current_density,
            current_source,
            spin_polarization,
            degree,
            lambda_asymmetry,
            epsilon_prime,
            free_layer_thickness_m,
            fixed_layer_position,
            target,
            stack_normal,
            realization,
            time_expression,
            ..
        } => {
            validate_current_binding(
                index,
                *current_density,
                current_source.as_deref(),
                transport_ids,
            )?;
            if let Some(expression) = time_expression {
                if !matches!(formula_version, SlonczewskiFormulaVersion::FullmagV2)
                    || current_density.is_none()
                    || realization.is_none()
                {
                    return Err(SceneDocumentValidationError::new(format!(
                        "spin_torques[{index}].time_expression requires canonical thin-layer prescribed current density"
                    )));
                }
                expression.compile().map_err(|error| SceneDocumentValidationError::new(format!(
                    "spin_torques[{index}].time_expression: {error}"
                )))?;
            }
            finite_vec3(
                *spin_polarization,
                &format!("spin_torques[{index}].spin_polarization"),
                matches!(
                    formula_version,
                    SlonczewskiFormulaVersion::FullmagV2 | SlonczewskiFormulaVersion::FullmagV1
                ),
            )?;
            unit_interval_open(*degree, &format!("spin_torques[{index}].degree"))?;
            if !lambda_asymmetry.is_finite() || *lambda_asymmetry < 1.0 {
                return Err(SceneDocumentValidationError::new(format!(
                    "spin_torques[{index}].lambda_asymmetry must be finite and >= 1"
                )));
            }
            finite(
                *epsilon_prime,
                &format!("spin_torques[{index}].epsilon_prime"),
            )?;
            if let Some(thickness) = free_layer_thickness_m {
                positive(
                    *thickness,
                    &format!("spin_torques[{index}].free_layer_thickness_m"),
                )?;
            }
            match formula_version {
                SlonczewskiFormulaVersion::FullmagV2 => {
                    if schema_version.as_deref() != Some("slonczewski_torque.v1")
                        || free_layer_thickness_m.is_none()
                        || fixed_layer_position.is_some()
                        || realization.is_none()
                    {
                        return Err(SceneDocumentValidationError::new(format!(
                            "spin_torques[{index}] canonical Slonczewski contract is incomplete"
                        )));
                    }
                    validate_region_ref(index, target.as_ref(), scene, object_ids)?;
                    finite_vec3(
                        stack_normal.ok_or_else(|| {
                            SceneDocumentValidationError::new(format!(
                                "spin_torques[{index}].stack_normal is required"
                            ))
                        })?,
                        &format!("spin_torques[{index}].stack_normal"),
                        true,
                    )?;
                }
                SlonczewskiFormulaVersion::FullmagV1 => {
                    return Err(SceneDocumentValidationError::new(format!(
                        "spin_torques[{index}] slonczewski.fullmag.v1 is read-only provenance; use slonczewski.fullmag.v2"
                    )));
                }
                SlonczewskiFormulaVersion::LegacyFullmagV0 => {
                    if target.is_some() || stack_normal.is_some() || realization.is_some() {
                        return Err(SceneDocumentValidationError::new(format!(
                            "spin_torques[{index}] legacy Slonczewski must not define canonical geometry"
                        )));
                    }
                    if !matches!(fixed_layer_position.as_deref(), Some("top" | "bottom")) {
                        return Err(SceneDocumentValidationError::new(format!(
                            "spin_torques[{index}].fixed_layer_position must be top or bottom"
                        )));
                    }
                }
            }
        }
        KnownSceneSpinTorque::PrescribedSot {
            formula_version,
            target,
            drive,
            raw_spin_polarization,
            xi_dl,
            xi_fl,
            free_layer_thickness_m,
            compatibility_origin,
            ..
        } => {
            finite(*xi_dl, &format!("spin_torques[{index}].xi_dl"))?;
            finite(*xi_fl, &format!("spin_torques[{index}].xi_fl"))?;
            positive(
                *free_layer_thickness_m,
                &format!("spin_torques[{index}].free_layer_thickness_m"),
            )?;
            match formula_version {
                PrescribedSotFormulaVersion::FullmagV1 => {
                    validate_region_ref(index, target.as_ref(), scene, object_ids)?;
                    if raw_spin_polarization.is_some() || compatibility_origin.is_some() {
                        return Err(SceneDocumentValidationError::new(format!(
                            "spin_torques[{index}] canonical prescribed SOT contains legacy fields"
                        )));
                    }
                    validate_prescribed_drive(index, drive, transport_ids, false)?;
                }
                PrescribedSotFormulaVersion::LegacyFullmagV0 => {
                    if target.is_some() || raw_spin_polarization.is_none() {
                        return Err(SceneDocumentValidationError::new(format!(
                            "spin_torques[{index}] legacy prescribed SOT contract is incomplete"
                        )));
                    }
                    finite_vec3(
                        raw_spin_polarization.unwrap(),
                        &format!("spin_torques[{index}].raw_spin_polarization"),
                        false,
                    )?;
                    let origin = compatibility_origin.as_ref().ok_or_else(|| {
                        SceneDocumentValidationError::new(format!(
                            "spin_torques[{index}].compatibility_origin is required"
                        ))
                    })?;
                    if origin.source_ir_version != "0.2.0"
                        || origin.authored_kind != "spin_orbit_torque"
                        || !origin.additional.is_empty()
                    {
                        return Err(SceneDocumentValidationError::new(format!(
                            "spin_torques[{index}].compatibility_origin is unsupported"
                        )));
                    }
                    validate_prescribed_drive(index, drive, transport_ids, true)?;
                }
            }
        }
        KnownSceneSpinTorque::DriftDiffusionSpinTorque {
            schema_version,
            solve_id,
            target,
            formula_version,
            ..
        } => {
            if schema_version != "drift_diffusion_spin_torque.v1"
                || formula_version.trim().is_empty()
            {
                return Err(SceneDocumentValidationError::new(format!(
                    "spin_torques[{index}] has an incomplete drift-diffusion torque contract"
                )));
            }
            if !spin_transport_ids.contains(solve_id) {
                return Err(SceneDocumentValidationError::new(format!(
                    "spin_torques[{index}].solve_id references missing spin transport '{solve_id}'"
                )));
            }
            validate_region_ref(index, Some(target), scene, object_ids)?;
        }
    }
    Ok(())
}

fn validate_current_binding(
    index: usize,
    density: Option<[f64; 3]>,
    source: Option<&str>,
    transports: &BTreeSet<String>,
) -> Result<(), SceneDocumentValidationError> {
    if density.is_some() == source.is_some() {
        return Err(SceneDocumentValidationError::new(format!(
            "spin_torques[{index}] requires exactly one current binding"
        )));
    }
    if let Some(value) = density {
        finite_vec3(
            value,
            &format!("spin_torques[{index}].current_density"),
            false,
        )?;
    }
    if let Some(value) = source {
        require_reference(
            value,
            transports,
            &format!("spin_torques[{index}].current_source"),
        )?;
    }
    Ok(())
}

fn validate_region_ref(
    index: usize,
    target: Option<&crate::SceneRegionRef>,
    scene: &SceneDocument,
    object_ids: &BTreeSet<String>,
) -> Result<(), SceneDocumentValidationError> {
    let target = target.ok_or_else(|| {
        SceneDocumentValidationError::new(format!("spin_torques[{index}].target is required"))
    })?;
    validate_spin_region_ref(
        scene,
        target,
        object_ids,
        &format!("spin_torques[{index}].target"),
        false,
    )
}

fn validate_prescribed_drive(
    index: usize,
    drive: &ScenePrescribedSotDrive,
    transports: &BTreeSet<String>,
    legacy: bool,
) -> Result<(), SceneDocumentValidationError> {
    match (legacy, drive) {
        (
            false,
            ScenePrescribedSotDrive::SignedScalar {
                current_density_apm2,
                sigma_hat,
                envelope,
            },
        ) => {
            finite(
                *current_density_apm2,
                &format!("spin_torques[{index}].drive.current_density_Apm2"),
            )?;
            finite_vec3(
                *sigma_hat,
                &format!("spin_torques[{index}].drive.sigma_hat"),
                true,
            )?;
            if let Some(value) = envelope {
                validate_time_envelope(index, value)?;
            }
        }
        (
            false,
            ScenePrescribedSotDrive::VectorCurrentSource {
                current_source_id,
                drive_direction,
                interface_normal,
            },
        ) => {
            require_reference(
                current_source_id,
                transports,
                &format!("spin_torques[{index}].drive.current_source_id"),
            )?;
            finite_vec3(
                *drive_direction,
                &format!("spin_torques[{index}].drive.drive_direction"),
                true,
            )?;
            finite_vec3(
                *interface_normal,
                &format!("spin_torques[{index}].drive.interface_normal"),
                true,
            )?;
            let cross = [
                interface_normal[1] * drive_direction[2] - interface_normal[2] * drive_direction[1],
                interface_normal[2] * drive_direction[0] - interface_normal[0] * drive_direction[2],
                interface_normal[0] * drive_direction[1] - interface_normal[1] * drive_direction[0],
            ];
            finite_vec3(cross, &format!("spin_torques[{index}].drive.axes"), true)?;
        }
        (
            true,
            ScenePrescribedSotDrive::LegacyScalarMagnitude {
                raw_charge_current_density_apm2,
            },
        ) => finite(
            *raw_charge_current_density_apm2,
            &format!("spin_torques[{index}].drive.raw_charge_current_density_Apm2"),
        )?,
        (true, ScenePrescribedSotDrive::LegacyCurrentSourceNorm { current_source_id }) => {
            require_reference(
                current_source_id,
                transports,
                &format!("spin_torques[{index}].drive.current_source_id"),
            )?
        }
        _ => {
            return Err(SceneDocumentValidationError::new(format!(
                "spin_torques[{index}].drive is incompatible with formula_version"
            )));
        }
    }
    Ok(())
}

fn validate_time_envelope(
    index: usize,
    envelope: &SceneTimeEnvelope,
) -> Result<(), SceneDocumentValidationError> {
    validate_time_envelope_path(&format!("spin_torques[{index}].drive.envelope"), envelope)
}

fn validate_time_envelope_path(
    path: &str,
    envelope: &SceneTimeEnvelope,
) -> Result<(), SceneDocumentValidationError> {
    match envelope {
        SceneTimeEnvelope::Constant { value } => finite(*value, &format!("{path}.value"))?,
        SceneTimeEnvelope::Sinusoidal {
            amplitude,
            frequency_hz,
            phase_rad,
            offset,
        } => {
            finite(*amplitude, &format!("{path}.amplitude"))?;
            nonnegative(*frequency_hz, &format!("{path}.frequency_hz"))?;
            finite(*phase_rad, &format!("{path}.phase_rad"))?;
            finite(*offset, &format!("{path}.offset"))?;
        }
        SceneTimeEnvelope::Pulse {
            amplitude,
            t_on_s,
            t_off_s,
        } => {
            finite(*amplitude, &format!("{path}.amplitude"))?;
            finite(*t_on_s, &format!("{path}.t_on_s"))?;
            finite(*t_off_s, &format!("{path}.t_off_s"))?;
            if t_off_s <= t_on_s {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path}.t_off_s must be greater than t_on_s"
                )));
            }
        }
        SceneTimeEnvelope::PiecewiseLinear { points } => {
            let mut previous = None;
            for (point_index, point) in points.iter().enumerate() {
                finite(
                    point.time_s,
                    &format!("{path}.points[{point_index}].time_s"),
                )?;
                finite(point.value, &format!("{path}.points[{point_index}].value"))?;
                if previous.is_some_and(|value| point.time_s <= value) {
                    return Err(SceneDocumentValidationError::new(format!(
                        "{path}.points times must be strictly increasing"
                    )));
                }
                previous = Some(point.time_s);
            }
        }
        SceneTimeEnvelope::Sinc {
            amplitude,
            center_s,
            bandwidth_hz,
            offset,
        } => {
            finite(*amplitude, &format!("{path}.amplitude"))?;
            finite(*center_s, &format!("{path}.center_s"))?;
            positive(*bandwidth_hz, &format!("{path}.bandwidth_hz"))?;
            finite(*offset, &format!("{path}.offset"))?;
        }
        SceneTimeEnvelope::Tabulated {
            artifact_ref,
            bandwidth_hz,
            ..
        } => {
            if artifact_ref.trim().is_empty() {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path}.artifact_ref must not be empty"
                )));
            }
            if let Some(value) = bandwidth_hz {
                positive(*value, &format!("{path}.bandwidth_hz"))?;
            }
        }
    }
    Ok(())
}

fn validate_oersted_envelope(
    index: usize,
    envelope: &SceneOerstedTimeDependence,
) -> Result<(), SceneDocumentValidationError> {
    let path = format!("oersted_fields[{index}].time_dependence");
    match envelope {
        SceneOerstedTimeDependence::Constant => {}
        SceneOerstedTimeDependence::Sinusoidal {
            frequency_hz,
            phase_rad,
            offset,
        } => {
            positive(*frequency_hz, &format!("{path}.frequency_hz"))?;
            finite(*phase_rad, &format!("{path}.phase_rad"))?;
            finite(*offset, &format!("{path}.offset"))?;
        }
        SceneOerstedTimeDependence::Pulse { t_on, t_off } => {
            finite(*t_on, &format!("{path}.t_on"))?;
            finite(*t_off, &format!("{path}.t_off"))?;
            if t_off <= t_on {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path}.t_off must be greater than t_on"
                )));
            }
        }
        SceneOerstedTimeDependence::PiecewiseLinear { points } => {
            if points.len() < 2 {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path}.points requires at least two values"
                )));
            }
            let mut previous = None;
            for point in points {
                finite(point[0], &format!("{path}.points.time"))?;
                finite(point[1], &format!("{path}.points.value"))?;
                if previous.is_some_and(|value| point[0] <= value) {
                    return Err(SceneDocumentValidationError::new(format!(
                        "{path}.points times must be strictly increasing"
                    )));
                }
                previous = Some(point[0]);
            }
        }
        SceneOerstedTimeDependence::SincPulse {
            cutoff_hz,
            t0,
            amplitude,
        } => {
            positive(*cutoff_hz, &format!("{path}.cutoff_hz"))?;
            finite(*t0, &format!("{path}.t0"))?;
            finite(*amplitude, &format!("{path}.amplitude"))?;
        }
    }
    Ok(())
}

fn require_reference(
    value: &str,
    available: &BTreeSet<String>,
    path: &str,
) -> Result<(), SceneDocumentValidationError> {
    if value.trim().is_empty() || !available.contains(value) {
        return Err(SceneDocumentValidationError::new(format!(
            "{path} references missing id '{value}'"
        )));
    }
    Ok(())
}
fn finite(value: f64, path: &str) -> Result<(), SceneDocumentValidationError> {
    if !value.is_finite() {
        return Err(SceneDocumentValidationError::new(format!(
            "{path} must be finite"
        )));
    }
    Ok(())
}
fn positive(value: f64, path: &str) -> Result<(), SceneDocumentValidationError> {
    if !value.is_finite() || value <= 0.0 {
        return Err(SceneDocumentValidationError::new(format!(
            "{path} must be finite and > 0"
        )));
    }
    Ok(())
}
fn nonnegative(value: f64, path: &str) -> Result<(), SceneDocumentValidationError> {
    if !value.is_finite() || value < 0.0 {
        return Err(SceneDocumentValidationError::new(format!(
            "{path} must be finite and >= 0"
        )));
    }
    Ok(())
}
fn unit_interval_open(value: f64, path: &str) -> Result<(), SceneDocumentValidationError> {
    if !value.is_finite() || value <= 0.0 || value > 1.0 {
        return Err(SceneDocumentValidationError::new(format!(
            "{path} must be in (0, 1]"
        )));
    }
    Ok(())
}
fn finite_vec3(
    value: [f64; 3],
    path: &str,
    nonzero: bool,
) -> Result<(), SceneDocumentValidationError> {
    if value.iter().any(|component| !component.is_finite()) {
        return Err(SceneDocumentValidationError::new(format!(
            "{path} must contain finite components"
        )));
    }
    if nonzero
        && value
            .iter()
            .map(|component| component * component)
            .sum::<f64>()
            .sqrt()
            <= 1e-12
    {
        return Err(SceneDocumentValidationError::new(format!(
            "{path} must be nonzero"
        )));
    }
    Ok(())
}

fn validate_scene_v1_has_no_region_owned_payloads(
    scene: &SceneDocument,
) -> Result<(), SceneDocumentValidationError> {
    if !scene.couplings.is_empty() {
        return Err(SceneDocumentValidationError::new(
            "scene.v1 cannot contain region-owned couplings; save as scene.v2",
        ));
    }
    for object in &scene.objects {
        if !object.regions.is_empty() {
            return Err(SceneDocumentValidationError::new(format!(
                "scene.v1 object '{}' cannot contain authored object regions; save as scene.v2",
                object.id
            )));
        }
        if !object.allocated_region_ids.is_empty() {
            return Err(SceneDocumentValidationError::new(format!(
                "scene.v1 object '{}' cannot contain allocated_region_ids; save as scene.v2",
                object.id
            )));
        }
        if !object.material_parameter_fields.is_empty() {
            return Err(SceneDocumentValidationError::new(format!(
                "scene.v1 object '{}' cannot contain material_parameter_fields; save as scene.v2",
                object.id
            )));
        }
    }
    Ok(())
}

fn validate_study_pipeline_document(
    document: &StudyPipelineDocument,
) -> Result<(), SceneDocumentValidationError> {
    if !matches!(
        document.version.as_str(),
        "study_pipeline.v1" | "study_pipeline.v2" | crate::STUDY_PIPELINE_VERSION_V3
    ) {
        return Err(SceneDocumentValidationError::new(format!(
            "unsupported study pipeline version '{}'",
            document.version
        )));
    }
    validate_study_pipeline_nodes(&document.nodes, &mut BTreeSet::new(), &document.version)?;
    Ok(())
}

fn validate_study_pipeline_nodes(
    nodes: &[StudyPipelineNode],
    node_ids: &mut BTreeSet<String>,
    version: &str,
) -> Result<(), SceneDocumentValidationError> {
    for node in nodes {
        match node {
            StudyPipelineNode::Primitive(node) => {
                validate_stage_execution_intent(
                    &node.payload,
                    &format!("study pipeline primitive '{}'.payload", node.id),
                )?;
                if node.id.trim().is_empty() {
                    return Err(SceneDocumentValidationError::new(
                        "study pipeline primitive node ids must not be empty",
                    ));
                }
                if node.label.trim().is_empty() {
                    return Err(SceneDocumentValidationError::new(format!(
                        "study pipeline primitive node '{}' must have a label",
                        node.id
                    )));
                }
                if !node_ids.insert(node.id.clone()) {
                    return Err(SceneDocumentValidationError::new(format!(
                        "duplicate study pipeline node id '{}'",
                        node.id
                    )));
                }
            }
            StudyPipelineNode::Macro(node) => {
                if node.id.trim().is_empty() {
                    return Err(SceneDocumentValidationError::new(
                        "study pipeline macro node ids must not be empty",
                    ));
                }
                if node.label.trim().is_empty() {
                    return Err(SceneDocumentValidationError::new(format!(
                        "study pipeline macro node '{}' must have a label",
                        node.id
                    )));
                }
                if !node_ids.insert(node.id.clone()) {
                    return Err(SceneDocumentValidationError::new(format!(
                        "duplicate study pipeline node id '{}'",
                        node.id
                    )));
                }
            }
            StudyPipelineNode::Group(node) => {
                if node.id.trim().is_empty() {
                    return Err(SceneDocumentValidationError::new(
                        "study pipeline group node ids must not be empty",
                    ));
                }
                if node.label.trim().is_empty() {
                    return Err(SceneDocumentValidationError::new(format!(
                        "study pipeline group node '{}' must have a label",
                        node.id
                    )));
                }
                if !node_ids.insert(node.id.clone()) {
                    return Err(SceneDocumentValidationError::new(format!(
                        "duplicate study pipeline node id '{}'",
                        node.id
                    )));
                }
                validate_study_pipeline_nodes(&node.children, node_ids, version)?;
            }
            StudyPipelineNode::Sweep(node) => {
                if version != crate::STUDY_PIPELINE_VERSION_V3 {
                    return Err(SceneDocumentValidationError::new(format!(
                        "study pipeline sweep node '{}' requires version '{}', got '{version}'",
                        node.id,
                        crate::STUDY_PIPELINE_VERSION_V3
                    )));
                }
                if node.id.trim().is_empty() {
                    return Err(SceneDocumentValidationError::new(
                        "study pipeline sweep node ids must not be empty",
                    ));
                }
                if node.label.trim().is_empty() {
                    return Err(SceneDocumentValidationError::new(format!(
                        "study pipeline sweep node '{}' must have a label",
                        node.id
                    )));
                }
                if !node_ids.insert(node.id.clone()) {
                    return Err(SceneDocumentValidationError::new(format!(
                        "duplicate study pipeline node id '{}'",
                        node.id
                    )));
                }
                node.validate().map_err(SceneDocumentValidationError::new)?;
                validate_study_pipeline_nodes(&node.children, node_ids, version)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finite_cross_section_periodic_airbox_scene_accepts_each_rank_one_or_two_axis_set() {
        use fullmag_ir::AxisBoundary::{Open, Periodic};
        let mut scene = SceneDocument::default();
        scene.study.requested_backend = "fem".into();
        for mask in 0u8..8 {
            let axes = std::array::from_fn(|i| if mask & (1 << i) == 0 { Open } else { Periodic });
            scene.study.pbc = Some(Some(fullmag_ir::FdmPeriodicityIR {
                axes,
                demag: fullmag_ir::FdmDemagPeriodicityIR::PeriodicAirboxK0,
                image_counts: None,
            }));
            let result = validate_scene_document_for_authoring(&scene);
            if mask == 0 || mask == 7 {
                let error = result.expect_err("an airbox requires both periodic and open axes");
                assert!(error.message.contains("one or two periodic axes"));
            } else {
                result.unwrap_or_else(|error| panic!("periodic mask {mask}: {error}"));
            }
        }
    }

    #[test]
    fn fdm_grid_shape_counts_must_be_positive() {
        let valid = SceneFdmDiscretizationState {
            grid_shape: Some([300, 160, 6]),
            ..Default::default()
        };
        validate_fdm_discretization(Some(&valid)).expect("positive cell counts are valid");

        let invalid = SceneFdmDiscretizationState {
            grid_shape: Some([300, 0, 6]),
            ..Default::default()
        };
        let error = validate_fdm_discretization(Some(&invalid)).unwrap_err();
        assert!(error.message.contains("study.fdm.grid_shape"));
    }

    #[test]
    fn elastic_only_scene_accepts_elastic_solid_material_and_rejects_magnetic_materials() {
        let base_json = serde_json::json!({
            "version": "scene.v2",
            "objects": [{
                "id": "substrate",
                "name": "GGG Substrate",
                "role": "solid",
                "material_ref": "mat:ggg",
                "geometry": {"geometry_kind": "box", "geometry_params": {"size": [1e-6, 1e-6, 1e-7]}}
            }],
            "materials": [{
                "id": "mat:ggg",
                "name": "GGG",
                "material_class": "elastic_solid",
                "properties": {
                    "density_kg_m3": 7080.0,
                    "elastic_symmetry": "cubic",
                    "c11_pa": 285.7e9,
                    "c12_pa": 114.9e9,
                    "c44_pa": 90.2e9
                }
            }],
            "elasticity_modules": [{
                "id": "substrate_elasticity",
                "object_id": "substrate",
                "density_kg_m3": 7080.0,
                "stiffness": {"symmetry": "cubic", "c11_pa": 285.7e9, "c12_pa": 114.9e9, "c44_pa": 90.2e9},
                "damping": {"kind": "none"},
                "thermal_bath_enabled": false
            }],
            "study": {
                "exchange_enabled": false,
                "demag_enabled": false
            }
        });
        let valid_scene: SceneDocument = serde_json::from_value(base_json.clone()).unwrap();
        validate_scene_document(&valid_scene).expect("elastic_only with ElasticSolid material should pass");

        // Ferromagnet material in elastic_only scene must fail closed (both unassigned and assigned).
        let mut unassigned_ferro_json = base_json.clone();
        unassigned_ferro_json["materials"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "id": "mat:stray_ferro",
                "name": "Stray Py",
                "material_class": "ferromagnet",
                "properties": { "Ms": 800000.0, "Aex": 1.3e-11, "alpha": 0.01 }
            }));
        let unassigned_ferro_scene: SceneDocument =
            serde_json::from_value(unassigned_ferro_json).unwrap();
        let err = validate_scene_document(&unassigned_ferro_scene).unwrap_err();
        assert!(
            err.message.contains("elastic_only scene forbids magnetic materials"),
            "{}",
            err.message
        );

        let mut ferro_json = base_json.clone();
        ferro_json["materials"][0]["material_class"] = serde_json::json!("ferromagnet");
        let ferro_scene: SceneDocument = serde_json::from_value(ferro_json).unwrap();
        let err = validate_scene_document(&ferro_scene).unwrap_err();
        assert!(
            err.message.contains("incompatible material"),
            "{}",
            err.message
        );

        // ElasticSolid material contaminated with magnetic field Ms must also fail closed.
        let mut contaminated_json = base_json;
        contaminated_json["materials"][0]["properties"]["Ms"] = serde_json::json!(140000.0);
        let contaminated_scene: SceneDocument = serde_json::from_value(contaminated_json).unwrap();
        let err = validate_scene_document(&contaminated_scene).unwrap_err();
        assert!(err.message.contains("elastic_only scene forbids magnetic materials"), "{}", err.message);
    }

    #[test]
    fn hybrid_scene_enforces_object_role_vs_material_class_and_allows_legacy_conductor_ferromagnet() {
        let base_json = serde_json::json!({
            "version": "scene.v2",
            "objects": [
                {
                    "id": "film",
                    "name": "YIG Film",
                    "role": "magnet",
                    "material_ref": "mat:yig",
                    "magnetization_ref": "mag:uniform",
                    "geometry": {"geometry_kind": "box", "geometry_params": {"size": [1e-6, 1e-6, 1e-8]}}
                },
                {
                    "id": "substrate",
                    "name": "GGG Substrate",
                    "role": "solid",
                    "material_ref": "mat:ggg",
                    "geometry": {"geometry_kind": "box", "geometry_params": {"size": [1e-6, 1e-6, 1e-7]}}
                },
                {
                    "id": "lead",
                    "name": "Copper Lead",
                    "role": "conductor",
                    "material_ref": "mat:cu_legacy",
                    "geometry": {"geometry_kind": "box", "geometry_params": {"size": [1e-6, 1e-6, 2e-8]}}
                }
            ],
            "materials": [
                {
                    "id": "mat:yig",
                    "name": "YIG",
                    "material_class": "magnetoelastic",
                    "properties": {
                        "Ms": 140000.0, "Aex": 3.7e-12, "alpha": 0.0001,
                        "density_kg_m3": 5170.0, "elastic_symmetry": "cubic",
                        "c11_pa": 269.0e9, "c12_pa": 107.7e9, "c44_pa": 76.4e9,
                        "magnetoelastic_kind": "cubic", "b1_j_m3": 0.348e6, "b2_j_m3": 0.696e6
                    }
                },
                {
                    "id": "mat:ggg",
                    "name": "GGG",
                    "material_class": "elastic_solid",
                    "properties": {
                        "density_kg_m3": 7080.0, "elastic_symmetry": "cubic",
                        "c11_pa": 285.7e9, "c12_pa": 114.9e9, "c44_pa": 90.2e9
                    }
                },
                {
                    "id": "mat:cu_legacy",
                    "name": "Cu Legacy",
                    "properties": { "alpha": 0.01 }
                }
            ],
            "magnetization_assets": [{
                "id": "mag:uniform",
                "name": "Uniform",
                "kind": "uniform",
                "value": [1.0, 0.0, 0.0]
            }]
        });
        let valid: SceneDocument = serde_json::from_value(base_json.clone()).unwrap();
        validate_scene_document(&valid).expect("valid hybrid magnet+solid+conductor scene should pass");

        // Magnet referencing elastic_solid must fail closed.
        let mut bad_magnet = base_json.clone();
        bad_magnet["objects"][0]["material_ref"] = serde_json::json!("mat:ggg");
        let err = validate_scene_document(&serde_json::from_value(bad_magnet).unwrap()).unwrap_err();
        assert!(err.message.contains("elastic_solid material assignment requires a solid object"), "{}", err.message);

        // Solid referencing magnetoelastic or ferromagnet must fail closed.
        for mat_ref in ["mat:yig", "mat:cu_legacy"] {
            let mut bad_solid = base_json.clone();
            bad_solid["objects"][1]["material_ref"] = serde_json::json!(mat_ref);
            let err = validate_scene_document(&serde_json::from_value(bad_solid).unwrap()).unwrap_err();
            assert!(err.message.contains("incompatible material"), "{mat_ref}: {}", err.message);
        }

        // Conductor referencing elastic_solid or magnetoelastic must fail closed.
        for mat_ref in ["mat:ggg", "mat:yig"] {
            let mut bad_conductor = base_json.clone();
            bad_conductor["objects"][2]["material_ref"] = serde_json::json!(mat_ref);
            let err = validate_scene_document(&serde_json::from_value(bad_conductor).unwrap()).unwrap_err();
            assert!(err.message.contains("incompatible material"), "{mat_ref}: {}", err.message);
        }
    }

    #[test]
    fn stage_execution_intent_validates_flat_and_nested_payloads() {
        for require_solve_refs in [false, true] {
            for key in ["interactive_session_requested", "wait_for_solve"] {
                for invalid in [Value::Null, serde_json::json!("false"), serde_json::json!(0),
                                serde_json::json!([]), serde_json::json!({})] {
                    let mut flat = serde_json::json!({"kind": "run", "entrypoint_kind": "study", "until_seconds": 1e-9, "enabled": false});
                    flat[key] = invalid.clone();
                    let scene: SceneDocument = serde_json::from_value(serde_json::json!({
                        "version": "scene.v2", "study": {"stages": [flat]}
                    })).unwrap();
                    let error = validate_scene_document_with_mode(&scene, require_solve_refs).unwrap_err();
                    assert!(error.message.contains(key), "{}", error.message);
                    assert!(error.message.contains("study.stages[0]"), "{}", error.message);
                    for enabled in [false, true] {
                        let mut payload = serde_json::json!({"kind": "run", "until_seconds": 1e-9});
                        payload[key] = invalid.clone();
                        let scene: SceneDocument = serde_json::from_value(serde_json::json!({
                            "version": "scene.v2", "study": {"study_pipeline": {"nodes": [{
                                "node_kind": "group", "id": "outer", "label": "Outer", "enabled": enabled,
                                "children": [{"node_kind": "group", "id": "inner", "label": "Inner", "children": [{
                                    "node_kind": "primitive", "id": "run", "label": "Run", "enabled": enabled,
                                    "stage_kind": "run", "payload": payload
                                }]}]
                            }]}}
                        })).unwrap();
                        let error = validate_scene_document_with_mode(&scene, require_solve_refs).unwrap_err();
                        assert!(error.message.contains(key), "{}", error.message);
                        assert!(error.message.contains("primitive 'run'"), "{}", error.message);
                    }
                }
            }
        }
    }

    #[test]
    fn stage_execution_intent_accepts_missing_and_boolean_values() {
        for values in [serde_json::json!({}),
                       serde_json::json!({"interactive_session_requested": false, "wait_for_solve": true}),
                       serde_json::json!({"interactive_session_requested": true, "wait_for_solve": false})] {
            let mut flat = values.clone();
            flat["kind"] = serde_json::json!("run");
            flat["entrypoint_kind"] = serde_json::json!("study");
            flat["until_seconds"] = serde_json::json!(1e-9);
            let scene: SceneDocument = serde_json::from_value(serde_json::json!({
                "version": "scene.v2", "study": {"stages": [flat], "study_pipeline": {"nodes": [{
                    "node_kind": "group", "id": "outer", "label": "Outer", "enabled": false,
                    "children": [{"node_kind": "primitive", "id": "run", "label": "Run", "enabled": false,
                                  "stage_kind": "run", "payload": values}]
                }]}}
            })).unwrap();
            for require_solve_refs in [false, true] {
                validate_scene_document_with_mode(&scene, require_solve_refs).unwrap();
            }
        }
    }

    fn pipeline_with_nodes(nodes: Value) -> StudyPipelineDocument {
        serde_json::from_value(serde_json::json!({
            "version": "study_pipeline.v1",
            "nodes": nodes,
        }))
        .expect("pipeline fixture must deserialize")
    }

    #[test]
    fn study_pipeline_rejects_duplicate_ids_in_different_groups() {
        let document = pipeline_with_nodes(serde_json::json!([
            {"node_kind": "group", "id": "first", "label": "First", "children": [
                {"node_kind": "primitive", "id": "shared", "label": "Solve", "stage_kind": "antenna_field_solve"}
            ]},
            {"node_kind": "group", "id": "second", "label": "Second", "children": [
                {"node_kind": "macro", "id": "shared", "label": "Relax and run", "macro_kind": "relax_run"}
            ]}
        ]));
        let error = validate_study_pipeline_document(&document)
            .expect_err("IDs must be unique across groups and node kinds");
        assert_eq!(error.message, "duplicate study pipeline node id 'shared'");
    }

    #[test]
    fn study_pipeline_rejects_group_child_id_collision() {
        let document = pipeline_with_nodes(serde_json::json!([
            {"node_kind": "group", "id": "shared", "label": "Group", "children": [
                {"node_kind": "primitive", "id": "shared", "label": "Run", "stage_kind": "run"}
            ]}
        ]));
        let error = validate_study_pipeline_document(&document)
            .expect_err("a group and its child cannot share an ID");
        assert_eq!(error.message, "duplicate study pipeline node id 'shared'");
    }

    #[test]
    fn study_pipeline_rejects_id_collision_inside_disabled_group() {
        let document = pipeline_with_nodes(serde_json::json!([
            {"node_kind": "group", "id": "disabled", "label": "Disabled", "enabled": false, "children": [
                {"node_kind": "primitive", "id": "shared", "label": "Solve", "stage_kind": "antenna_field_solve", "enabled": false}
            ]},
            {"node_kind": "primitive", "id": "shared", "label": "Run", "stage_kind": "run"}
        ]));
        let error = validate_study_pipeline_document(&document)
            .expect_err("disabled authored nodes still reserve their IDs");
        assert_eq!(error.message, "duplicate study pipeline node id 'shared'");
    }

    #[test]
    fn study_pipeline_accepts_globally_distinct_nested_ids() {
        let document = pipeline_with_nodes(serde_json::json!([
            {"node_kind": "group", "id": "outer", "label": "Outer", "children": [
                {"node_kind": "group", "id": "inner", "label": "Inner", "enabled": false, "children": [
                    {"node_kind": "primitive", "id": "solve", "label": "Solve", "stage_kind": "antenna_field_solve"}
                ]},
                {"node_kind": "macro", "id": "relax-run", "label": "Relax and run", "macro_kind": "relax_run"}
            ]},
            {"node_kind": "primitive", "id": "run", "label": "Run", "stage_kind": "run"}
        ]));
        validate_study_pipeline_document(&document)
            .expect("distinct IDs remain valid across nested and disabled groups");
    }

    fn valid_generic_swept_prism() -> crate::ScriptBuilderPerGeometryMeshState {
        crate::ScriptBuilderPerGeometryMeshState {
            mesh_strategy: Some("swept_prism".to_string()),
            order: Some(1),
            through_thickness_elements: Some(1),
            through_thickness_distribution: Some("fixed".to_string()),
            sweep_face_meshing: Some("triangular".to_string()),
            sweep_direction: Some("auto".to_string()),
            element_family: Some("prism".to_string()),
            transition_policy: Some("reject".to_string()),
            exact_layer_count: Some(true),
            ..crate::ScriptBuilderPerGeometryMeshState::default()
        }
    }

    #[test]
    fn layered_mesh_validation_rejects_contradictory_or_incomplete_intent() {
        let mut tetrahedral_prism = valid_generic_swept_prism();
        tetrahedral_prism.topology = Some("tetrahedral".to_string());
        tetrahedral_prism.transition_policy = Some("pyramid_to_tetrahedra".to_string());
        let error = validate_requested_layered_mesh("mesh", &tetrahedral_prism, true)
            .expect_err("tetrahedral topology with prism family must fail closed");
        assert!(error.message.contains("tetrahedral"), "{}", error.message);

        let mut inexact = valid_generic_swept_prism();
        inexact.exact_layer_count = Some(false);
        let error = validate_requested_layered_mesh("mesh", &inexact, true)
            .expect_err("strict swept prism with exact=false must fail closed");
        assert!(
            error.message.contains("exact_layer_count"),
            "{}",
            error.message
        );

        let incomplete = crate::ScriptBuilderPerGeometryMeshState {
            mesh_strategy: Some("swept_prism".to_string()),
            ..crate::ScriptBuilderPerGeometryMeshState::default()
        };
        validate_requested_layered_mesh("mesh", &incomplete, true)
            .expect_err("incomplete swept intent must fail before lowering");
    }

    #[test]
    fn generic_swept_prism_allows_reject_transition_policy() {
        validate_requested_layered_mesh("mesh", &valid_generic_swept_prism(), true)
            .expect("generic swept prism must preserve transition='reject'");
    }

    #[test]
    fn prismatic_topology_allows_pure_prism_and_hex_rejects_it() {
        let mut pure_prism = valid_generic_swept_prism();
        pure_prism.topology = Some("prismatic".to_string());
        pure_prism.transition_policy = Some("pure_prism".to_string());
        pure_prism.through_thickness_elements = Some(4);
        validate_requested_layered_mesh("mesh", &pure_prism, true)
            .expect("prismatic topology must accept transition_policy='pure_prism'");

        let mut hex_pure_prism = valid_generic_swept_prism();
        hex_pure_prism.mesh_strategy = Some("swept_hex".to_string());
        hex_pure_prism.element_family = Some("hex".to_string());
        hex_pure_prism.sweep_face_meshing = Some("quadrilateral".to_string());
        hex_pure_prism.transition_policy = Some("pure_prism".to_string());
        let error = validate_requested_layered_mesh("mesh", &hex_pure_prism, true)
            .expect_err("hex element family must reject transition_policy='pure_prism'");
        assert!(
            error.message.contains("contradicts pure_prism transition"),
            "{}",
            error.message
        );
    }

    #[test]
    fn authoring_validation_accepts_geometry_before_material_and_texture() {
        let scene: SceneDocument = serde_json::from_value(serde_json::json!({
            "version": "scene.v2",
            "objects": [{
                "id": "magnet-x",
                "name": "Magnet X",
                "geometry": {
                    "geometry_kind": "Box",
                    "geometry_params": {"size": [1.0e-7, 1.0e-7, 1.0e-8]}
                },
                "material_ref": ""
            }]
        }))
        .expect("geometry-only authoring scene should deserialize");

        validate_scene_document_for_authoring(&scene)
            .expect("geometry may be authored before material and texture assignment");
        validate_scene_document(&scene)
            .expect_err("execution validation must still require material and texture");
    }

    #[test]
    fn postprocessing_settings_accept_objects_and_null_defaults() {
        let definition = serde_json::json!({
            "definition_id": "pin-1",
            "module_id": "analysis.dispersion",
            "module_version": "0.1.0",
            "definition_schema": "analysis.dispersion.mode_visualization.v1",
            "node_kind": "analysis.dispersion.mode_visualization",
            "label": "Mode 1",
            "data_ref": {
                "run_id": "run-1",
                "dataset_id": "dataset-1",
                "dataset_revision": "revision-1"
            }
        });
        let definition_with_settings = |settings: Value| {
            let mut value = definition.clone();
            value["settings"] = settings;
            value
        };

        for settings in [
            serde_json::json!({}),
            serde_json::json!({ "placement": "beside", "metadata": { "visible": true } }),
            Value::Null,
        ] {
            let mut scene_value = serde_json::json!({
                "version": "scene.v2",
                "analysis": { "postprocessing_definitions": [] }
            });
            scene_value["analysis"]["postprocessing_definitions"] =
                serde_json::json!([definition_with_settings(settings.clone())]);
            let scene: SceneDocument = serde_json::from_value(scene_value)
                .expect("object and null settings should deserialize");

            validate_scene_document_for_authoring(&scene)
                .expect("object and null settings should satisfy the authoring contract");
            assert_eq!(scene.analysis.postprocessing_definitions[0].settings, settings);

            let serialized = serde_json::to_value(&scene).expect("scene should serialize");
            if settings.is_null() {
                assert!(serialized["analysis"]["postprocessing_definitions"][0]
                    .get("settings")
                    .is_none());
            } else {
                assert_eq!(
                    serialized["analysis"]["postprocessing_definitions"][0]["settings"],
                    settings
                );
            }
            let restored: SceneDocument = serde_json::from_value(serialized)
                .expect("serialized settings should round-trip");
            assert_eq!(restored.analysis.postprocessing_definitions[0].settings, settings);
        }

        let mut missing_settings = definition.clone();
        missing_settings["definition_id"] = serde_json::json!("pin-default");
        let scene: SceneDocument = serde_json::from_value(serde_json::json!({
            "version": "scene.v2",
            "analysis": { "postprocessing_definitions": [missing_settings] }
        }))
        .expect("omitted settings should use the null default");
        assert!(scene.analysis.postprocessing_definitions[0].settings.is_null());
        validate_scene_document_for_authoring(&scene)
            .expect("the omitted settings default should remain valid");
        let serialized = serde_json::to_value(&scene).expect("default scene should serialize");
        assert!(serialized["analysis"]["postprocessing_definitions"][0]
            .get("settings")
            .is_none());
        let restored: SceneDocument = serde_json::from_value(serialized)
            .expect("omitted default settings should round-trip");
        assert!(restored.analysis.postprocessing_definitions[0]
            .settings
            .is_null());
    }

    #[test]
    fn postprocessing_settings_reject_non_objects_without_mutating_input() {
        let base_definition = serde_json::json!({
            "definition_id": "pin-invalid",
            "module_id": "analysis.dispersion",
            "module_version": "0.1.0",
            "definition_schema": "analysis.dispersion.mode_visualization.v1",
            "node_kind": "analysis.dispersion.mode_visualization",
            "label": "Mode 1",
            "data_ref": {
                "run_id": "run-1",
                "dataset_id": "dataset-1",
                "dataset_revision": "revision-1"
            }
        });

        for (settings, expected_kind) in [
            (serde_json::json!(["placement", "beside"]), "array"),
            (serde_json::json!("beside"), "string"),
            (serde_json::json!(3), "number"),
            (serde_json::json!(true), "boolean"),
        ] {
            let mut definition = base_definition.clone();
            definition["settings"] = settings.clone();
            let input = serde_json::json!({
                "version": "scene.v2",
                "analysis": { "postprocessing_definitions": [definition] }
            });
            let scene: SceneDocument = serde_json::from_value(input.clone())
                .expect("opaque settings values should remain available for validation");
            let before = scene.clone();

            let error = validate_scene_document_for_authoring(&scene)
                .expect_err("non-object settings must be rejected");

            assert!(
                error.message.contains(
                    "analysis.postprocessing_definitions[0].settings"
                ),
                "{error}"
            );
            assert!(error.message.contains(expected_kind), "{error}");
            assert_eq!(scene, before, "validation must not mutate the scene");
            assert_eq!(
                serde_json::to_value(&scene).expect("scene should remain serializable")
                    ["analysis"]["postprocessing_definitions"][0]["settings"],
                settings,
                "invalid settings should not be silently normalized"
            );
        }
    }

    #[test]
    fn authoring_and_execution_reject_explicit_dangling_object_assignments() {
        for role in ["magnet", "antenna", "conductor", "geometry"] {
            let mut scene = region_owned_scene();
            scene.objects[0].role = role.to_string();
            validate_scene_document(&scene).expect("existing assignments remain valid");
            validate_scene_document_for_authoring(&scene)
                .expect("existing assignments remain authorable");
            scene.objects[0].material_ref = "mat:missing".to_string();
            for validate in [validate_scene_document, validate_scene_document_for_authoring] {
                let error = validate(&scene).expect_err("explicit dangling material must fail");
                assert!(error.message.contains("mat:missing"));
            }
            scene.objects[0].material_ref = "mat:body".to_string();
            scene.objects[0].magnetization_ref = Some("mag:missing".to_string());
            for validate in [validate_scene_document, validate_scene_document_for_authoring] {
                let error = validate(&scene).expect_err("explicit dangling texture must fail");
                assert!(error.message.contains("mag:missing"));
            }
        }
    }

    #[test]
    fn magnetic_order_checks_the_effective_profile_without_changing_selectors() {
        use fullmag_ir::{
            BackendTarget, ExecutionDevice, ExecutionPrecision, ExecutionProfileIR,
            ExecutionRequestPatchIR, FieldPatch,
        };
        let mut scene = SceneDocument::default();
        scene.study.fem_magnetization_order = Some(2);
        scene.study.execution_profile = Some(ExecutionProfileIR {
            defaults: ExecutionRequestPatchIR {
                backend: FieldPatch::Value(BackendTarget::Fem),
                device: FieldPatch::Value(ExecutionDevice::Cpu),
                precision: FieldPatch::Value(ExecutionPrecision::Double),
                ..Default::default()
            },
            ..Default::default()
        });
        let original = scene.clone();
        validate_scene_document_for_authoring(&scene).unwrap();
        assert_eq!(scene, original);
        for (device, precision) in [
            (ExecutionDevice::Gpu, ExecutionPrecision::Double),
            (ExecutionDevice::Cpu, ExecutionPrecision::Single),
        ] {
            let defaults = &mut scene.study.execution_profile.as_mut().unwrap().defaults;
            defaults.device = FieldPatch::Value(device);
            defaults.precision = FieldPatch::Value(precision);
            let error = validate_scene_document_for_authoring(&scene).unwrap_err();
            assert!(error.message.contains("fem_magnetization_order"), "{error}");
        }
    }

    #[test]
    fn adaptive_parallel_execution_requires_explicit_fem_cpu_lane() {
        let mut scene = SceneDocument::default();
        scene.study.parallel_execution.mode = fullmag_ir::ParallelExecutionModeIR::Adaptive;

        for (backend, device) in [("fdm", "cpu"), ("fem", "gpu"), ("auto", "cpu")] {
            scene.study.requested_backend = backend.to_string();
            scene.study.requested_device = device.to_string();
            let error = validate_scene_document_for_authoring(&scene)
                .expect_err("unsupported adaptive lane must fail closed");
            assert!(
                error
                    .message
                    .contains("unsupported parallel_execution realization"),
                "{}",
                error.message
            );
        }

        scene.study.requested_backend = "fem".to_string();
        scene.study.requested_device = "cpu".to_string();
        validate_scene_document_for_authoring(&scene)
            .expect("explicit FEM CPU adaptive authoring should remain valid");
    }

    #[test]
    fn adaptive_parallel_execution_uses_materialized_profile_instead_of_stale_legacy_lane() {
        use fullmag_ir::{
            BackendTarget, ExecutionDevice, ExecutionProfileIR, ExecutionRequestPatchIR,
            FieldPatch, ParallelExecutionModeIR,
        };
        let mut scene = SceneDocument::default();
        scene.study.parallel_execution.mode = ParallelExecutionModeIR::Adaptive;
        scene.study.requested_backend = "fdm".into();
        scene.study.requested_device = "gpu".into();
        scene.study.execution_profile = Some(ExecutionProfileIR {
            defaults: ExecutionRequestPatchIR {
                backend: FieldPatch::Value(BackendTarget::Fem),
                device: FieldPatch::Value(ExecutionDevice::Cpu),
                ..Default::default()
            },
            ..Default::default()
        });
        let before = scene.clone();
        validate_scene_document_for_authoring(&scene)
            .expect("profile FEM CPU must override stale legacy scene fields");
        assert_eq!(scene, before, "admission must not rewrite authored intent");
        scene.study.requested_backend = "fem".into();
        scene.study.requested_device = "cpu".into();
        for (backend, device) in [
            (BackendTarget::Fdm, ExecutionDevice::Cpu),
            (BackendTarget::Fem, ExecutionDevice::Gpu),
            (BackendTarget::Auto, ExecutionDevice::Cpu),
        ] {
            let profile = scene.study.execution_profile.as_mut().unwrap();
            profile.defaults.backend = FieldPatch::Value(backend);
            profile.defaults.device = FieldPatch::Value(device);
            let error = validate_scene_document_for_authoring(&scene).expect_err(
                "stale FEM CPU fields cannot legalize a different effective profile lane",
            );
            assert!(
                error
                    .message
                    .contains("unsupported parallel_execution realization"),
                "{error}"
            );
        }
    }

    #[test]
    fn auxiliary_authoring_does_not_require_magnetic_assignments() {
        for role in ["antenna", "conductor", "geometry"] {
            let mut scene = region_owned_scene();
            scene.objects[0].role = role.to_string();
            scene.objects[0].material_ref.clear();
            scene.objects[0].magnetization_ref = None;
            scene.objects[0].regions.clear();
            scene.objects[0].material_parameter_fields.clear();
            validate_scene_document_for_authoring(&scene)
                .expect("auxiliary geometry does not imply magnetic physics");
            validate_scene_document(&scene)
                .expect("auxiliary geometry does not require magnetic solve assets");
        }
    }

    #[test]
    fn adaptive_parallel_execution_replays_layers_and_preserves_weakening_guard() {
        use fullmag_ir::{
            BackendTarget, ExecutionDevice, ExecutionFieldOriginIR, ExecutionOriginKindIR,
            ExecutionProfileIR, ExecutionRequestLayerIR, ExecutionRequestPatchIR, FieldPatch,
            ParallelExecutionModeIR,
        };
        let mut scene = SceneDocument::default();
        scene.study.parallel_execution.mode = ParallelExecutionModeIR::Adaptive;
        scene.study.execution_profile = Some(ExecutionProfileIR {
            defaults: ExecutionRequestPatchIR {
                backend: FieldPatch::Value(BackendTarget::Auto),
                device: FieldPatch::Value(ExecutionDevice::Auto),
                ..Default::default()
            },
            ..Default::default()
        });
        scene.study.execution_layers = vec![ExecutionRequestLayerIR {
            origin: ExecutionFieldOriginIR {
                kind: ExecutionOriginKindIR::Study,
                location: "study.adaptive".into(),
            },
            request: ExecutionRequestPatchIR {
                backend: FieldPatch::Value(BackendTarget::Fem),
                device: FieldPatch::Value(ExecutionDevice::Cpu),
                ..Default::default()
            },
        }];
        let before = scene.clone();
        validate_scene_document_for_authoring(&scene)
            .expect("explicit FEM CPU layer can narrow authored Auto defaults");
        assert_eq!(scene, before);
        let profile = scene.study.execution_profile.as_mut().unwrap();
        profile.defaults.backend = FieldPatch::Value(BackendTarget::Fem);
        profile.defaults.device = FieldPatch::Value(ExecutionDevice::Cpu);
        scene.study.execution_layers[0].request.device = FieldPatch::Value(ExecutionDevice::Auto);
        let error = validate_scene_document_for_authoring(&scene)
            .expect_err("a Study layer requesting Auto is not explicit FEM CPU adaptive intent");
        assert!(error.message.contains("unsupported parallel_execution realization"), "{error}");
        scene.study.execution_layers[0].origin.kind = ExecutionOriginKindIR::Submit;
        scene.study.execution_layers[0].origin.location = "submit.adaptive".into();
        let error = validate_scene_document_for_authoring(&scene)
            .expect_err("Submit must not weaken a pinned explicit CPU profile to Auto");
        assert!(error.message.contains("materialization is invalid"), "{error}");
    }

    #[test]
    fn llg_stage_requires_explicit_timestep_policy() {
        let mut stage: crate::ScriptBuilderStageState = serde_json::from_value(serde_json::json!({
            "kind": "relax",
            "entrypoint_kind": "flat_relax",
            "relax_algorithm": "llg_overdamped"
        }))
        .expect("stage fixture should deserialize");

        let error = validate_stage_solver_state(&stage, 0)
            .expect_err("LLG stage without a timestep policy must fail closed");
        assert!(
            error
                .message
                .contains("explicit fixed or adaptive timestep policy"),
            "{}",
            error.message
        );

        stage.relax_algorithm = "projected_gradient_bb".to_string();
        validate_stage_solver_state(&stage, 0)
            .expect("direct minimization does not require an LLG timestep policy");

        let mut global_solver = crate::ScriptBuilderSolverState::default();
        global_solver.fixed_timestep.clear();
        validate_solver_state(&global_solver, false, "study.solver")
            .expect("non-executable global solver state may omit a timestep policy");

        let run_stage: crate::ScriptBuilderStageState = serde_json::from_value(serde_json::json!({
            "kind": "run",
            "entrypoint_kind": "workspace",
            "integrator": "rk45",
            "adaptive_timestep": {
                "dt_initial": "",
                "dt_min": "1e-15",
                "dt_max": "",
                "atol": "1e-6",
                "rtol": "1e-4",
                "tolerance_mode": "advanced",
                "safety": "0.9",
                "growth_limit": "2",
                "shrink_limit": "0.5"
            }
        }))
        .expect("run stage adaptive fixture should deserialize");
        validate_stage_solver_state(&run_stage, 0)
            .expect("run stage inheriting global adaptive solver may omit dt_max");

        let relax_stage_no_max: crate::ScriptBuilderStageState =
            serde_json::from_value(serde_json::json!({
                "kind": "relax",
                "entrypoint_kind": "workspace",
                "relax_algorithm": "llg_overdamped",
                "integrator": "rk45",
                "adaptive_timestep": {
                    "dt_initial": "",
                    "dt_min": "1e-15",
                    "dt_max": "",
                    "atol": "1e-6",
                    "rtol": "1e-4",
                    "tolerance_mode": "advanced",
                    "safety": "0.9",
                    "growth_limit": "2",
                    "shrink_limit": "0.5"
                }
            }))
            .expect("relax stage adaptive fixture should deserialize");
        let err = validate_stage_solver_state(&relax_stage_no_max, 0)
            .expect_err("adaptive relax stage without dt_max must still fail closed");
        assert!(err.message.contains("dt_max"), "{}", err.message);
    }

    #[test]
    fn public_scene_stage_algorithm_vocabulary_enforces_llg_timestep_policy() {
        let explicit_llg: SceneDocument = serde_json::from_value(serde_json::json!({
            "version": "scene.v2",
            "study": { "stages": [{
                "kind": "relax",
                "entrypoint_kind": "flat_relax",
                "algorithm": "llg_overdamped",
                "fixed_timestep": "",
                "adaptive_timestep": null
            }]}
        }))
        .expect("public scene algorithm fixture should deserialize");
        assert_eq!(
            explicit_llg.study.stages[0].relax_algorithm,
            "llg_overdamped"
        );
        assert!(!explicit_llg.study.stages[0].extra.contains_key("algorithm"));
        let serialized = serde_json::to_value(&explicit_llg)
            .expect("the public scene should serialize with the canonical algorithm spelling");
        assert_eq!(
            serialized["study"]["stages"][0]["algorithm"],
            "llg_overdamped"
        );
        assert!(
            serialized["study"]["stages"][0]
                .get("relax_algorithm")
                .is_none(),
            "legacy relax_algorithm must not be emitted"
        );
        let error = validate_scene_document(&explicit_llg)
            .expect_err("public LLG stage without a timestep policy must fail closed");
        assert!(
            error
                .message
                .contains("explicit fixed or adaptive timestep policy"),
            "{}",
            error.message
        );
        crate::scene_document_to_script_builder_overrides(&explicit_llg)
            .expect_err("public adaptation must enforce the same LLG policy requirement");

        let omitted_algorithm: SceneDocument = serde_json::from_value(serde_json::json!({
            "version": "scene.v2",
            "study": { "stages": [{
                "kind": "relax",
                "entrypoint_kind": "flat_relax",
                "fixed_timestep": "",
                "adaptive_timestep": null
            }]}
        }))
        .expect("omitted algorithm fixture should deserialize");
        let error = validate_scene_document(&omitted_algorithm)
            .expect_err("the public default LLG stage must also require a timestep policy");
        assert!(
            error
                .message
                .contains("explicit fixed or adaptive timestep policy"),
            "{}",
            error.message
        );
        crate::scene_document_to_script_builder_overrides(&omitted_algorithm)
            .expect_err("public adaptation must resolve an omitted algorithm as LLG");

        let direct_minimizer: SceneDocument = serde_json::from_value(serde_json::json!({
            "version": "scene.v2",
            "study": { "stages": [{
                "kind": "relax",
                "entrypoint_kind": "flat_relax",
                "algorithm": "projected_gradient_bb",
                "fixed_timestep": "",
                "adaptive_timestep": null
            }]}
        }))
        .expect("direct-minimizer fixture should deserialize");
        validate_scene_document(&direct_minimizer)
            .expect("a direct minimizer does not require an LLG timestep policy");
        let overrides = crate::scene_document_to_script_builder_overrides(&direct_minimizer)
            .expect("a valid direct minimizer should adapt");
        assert_eq!(
            overrides["stages"][0]["relax_algorithm"],
            "projected_gradient_bb"
        );

        let conflicting_spellings = serde_json::from_value::<SceneDocument>(serde_json::json!({
            "version": "scene.v2",
            "study": { "stages": [{
                "kind": "relax",
                "entrypoint_kind": "flat_relax",
                "algorithm": "projected_gradient_bb",
                "relax_algorithm": "llg_overdamped"
            }]}
        }));
        assert!(
            conflicting_spellings.is_err(),
            "conflicting public and legacy algorithm spellings must fail closed"
        );
    }

    #[test]
    fn regional_field_drive_rejects_missing_scene_target() {
        let scene: SceneDocument = serde_json::from_value(serde_json::json!({
            "version": "scene.v2",
            "field_drives": { "drives": [{
                "id": "pulse", "name": "Pulse", "kind": "regional",
                "target": { "kind": "object", "object_id": "missing" },
                "amplitude_B_T": 0.001, "direction": [0.0, 1.0, 0.0],
                "spatial_profile": { "kind": "uniform" },
                "waveform": { "kind": "constant", "value": 1.0 },
                "time_origin": "stage_local",
                "activation": { "kind": "all_time_evolution" }
            }]}
        }))
        .expect("scene fixture should deserialize");

        let error = validate_scene_document(&scene).expect_err("missing target must fail closed");
        assert!(
            error.message.contains("missing object 'missing'"),
            "{}",
            error.message
        );
    }

    #[test]
    fn regional_field_drive_rejects_missing_activation_stage() {
        let scene: SceneDocument = serde_json::from_value(serde_json::json!({
            "version": "scene.v2",
            "field_drives": { "drives": [{
                "id": "pulse", "name": "Pulse", "kind": "regional",
                "target": { "kind": "global" },
                "amplitude_B_T": 0.001, "direction": [0.0, 1.0, 0.0],
                "spatial_profile": { "kind": "uniform" },
                "waveform": { "kind": "constant", "value": 1.0 },
                "time_origin": "stage_local",
                "activation": { "kind": "stage_ids", "stage_ids": ["missing-stage"] }
            }]}
        }))
        .expect("scene fixture should deserialize");

        let error = validate_scene_document(&scene).expect_err("missing stage must fail closed");
        assert!(
            error.message.contains("missing stage 'missing-stage'"),
            "{}",
            error.message
        );
    }

    fn mask_antenna_json(output_z: &str) -> serde_json::Value {
        serde_json::json!({
            "schema_version": "mask_field_drive.v1",
            "id": "antenna", "name": "Antenna", "enabled": true,
            "target": { "kind": "global" },
            "shape": { "kind": "box", "size": [1e-6, 1e-6, 1e-8], "center": [0.0, 0.0, 0.0] },
            "position_m": [0.0, 0.0, 0.0],
            "frame": "world",
            "terms": [{ "mask": { "kind": "function", "function": {
                "expression_version": "field_expr.v1", "outputs": ["0", "0", output_z]
            }}}],
            "time_origin": "stage_local",
            "activation": { "kind": "all_time_evolution" }
        })
    }

    /// A scene written as a whole (PUT/PATCH) gets the checks of the mask
    /// antenna routes: a broken equation is refused when the scene is saved,
    /// not later at export or preparation.
    #[test]
    fn mask_antenna_definition_is_validated_in_whole_scene_writes() {
        let scene = |drive: serde_json::Value| -> SceneDocument {
            serde_json::from_value(serde_json::json!({
                "version": "scene.v2",
                "field_drives": { "mask_drives": [drive] }
            }))
            .expect("scene fixture should deserialize")
        };
        validate_scene_document(&scene(mask_antenna_json("1e-4")))
            .expect("a valid mask antenna passes");
        let error = validate_scene_document(&scene(mask_antenna_json("1e-4 *")))
            .expect_err("a broken equation must fail closed");
        assert!(
            error.message.contains("field_drives.mask_drives[0]"),
            "{}",
            error.message
        );

        let staged = |drive: serde_json::Value| -> SceneDocument {
            serde_json::from_value(serde_json::json!({
                "version": "scene.v2",
                "study": { "study_pipeline": { "version": "study_pipeline.v1", "nodes": [{
                    "node_kind": "primitive", "id": "on", "label": "Add antenna",
                    "stage_kind": "add_mask_field_drive", "payload": { "drive": drive }
                }]}}
            }))
            .expect("scene fixture should deserialize")
        };
        validate_scene_document(&staged(mask_antenna_json("1e-4")))
            .expect("a valid staged mask antenna passes");
        let error = validate_scene_document(&staged(mask_antenna_json("1e-4 *")))
            .expect_err("a broken staged equation must fail closed");
        assert!(error.message.contains("stage 'on' drive"), "{}", error.message);

        let flat = |drive: serde_json::Value| -> SceneDocument {
            serde_json::from_value(serde_json::json!({
                "version": "scene.v2",
                "study": { "stages": [{
                    "kind": "add_mask_field_drive", "entrypoint_kind": "flat_add_mask_field_drive",
                    "drive": drive
                }]}
            }))
            .expect("scene fixture should deserialize")
        };
        validate_scene_document(&flat(mask_antenna_json("1e-4")))
            .expect("a valid flat-stage mask antenna passes");
        let error = validate_scene_document(&flat(mask_antenna_json("1e-4 *")))
            .expect_err("a broken flat-stage equation must fail closed");
        assert!(error.message.contains("study.stages[0] drive"), "{}", error.message);
    }

    #[test]
    fn material_field_units_reject_non_si_in_scene_assignments_and_overrides() {
        for regional in [false, true] {
            for field in [
                serde_json::json!({"kind": "constant", "value": 13.0, "unit": "pJ/m"}),
                serde_json::json!({"kind": "linear", "base": 13.0, "gradient": [0.0, 0.0, 0.0], "unit": "pJ/m"}),
                serde_json::json!({"kind": "radial", "center": [0.0, 0.0, 0.0], "radius": 1e-8, "inside": 13.0, "outside": 14.0, "unit": "pJ/m"}),
                serde_json::json!({"kind": "sampled", "asset_id": "aex:samples", "component_count": 1, "location": "node", "unit": "pJ/m"}),
            ] {
                let mut scene = region_owned_scene();
                if regional {
                    scene.objects[0].material_parameter_fields.clear();
                    let value = &mut scene.objects[0].regions[0].material_overrides[0];
                    value.parameter = crate::SceneMaterialParameterName::Aex;
                    value.value = serde_json::from_value(field.clone()).unwrap();
                } else {
                    scene.objects[0].regions[0].material_overrides.clear();
                    scene.objects[0].material_parameter_fields[0].value =
                        serde_json::from_value(field.clone()).unwrap();
                }
                let error = validate_scene_document(&scene)
                    .expect_err("unit labels must not silently reinterpret values in SI");
                assert!(error.message.contains("unit") && error.message.contains("J/m"), "{}", error.message);

                let mut si = field;
                si["unit"] = serde_json::json!("J/m");
                if regional {
                    scene.objects[0].regions[0].material_overrides[0].value =
                        serde_json::from_value(si).unwrap();
                } else {
                    scene.objects[0].material_parameter_fields[0].value =
                        serde_json::from_value(si).unwrap();
                }
                validate_scene_document(&scene).expect("canonical SI field must remain valid");
            }
        }
    }

    fn region_owned_scene() -> SceneDocument {
        serde_json::from_value(serde_json::json!({
            "version": "scene.v2",
            "materials": [{
                "id": "mat:body",
                "name": "body material",
                "properties": { "Ms": 800000.0, "Aex": 1.0e-11, "alpha": 0.02 }
            }],
            "magnetization_assets": [{
                "id": "mag:body",
                "name": "body texture",
                "kind": "uniform",
                "value": [0.0, 0.0, 1.0]
            }],
            "objects": [{
                "id": "body",
                "name": "body",
                "geometry": { "geometry_kind": "box", "geometry_params": { "size": [1.0e-6, 1.0e-6, 1.0e-8] } },
                "material_ref": "mat:body",
                "magnetization_ref": "mag:body",
                "allocated_region_ids": ["body:r1"],
                "regions": [{
                    "region_id": "body:r1",
                    "owner_object": "body",
                    "name": "core",
                    "shape": {
                        "kind": "cylinder",
                        "radius": 8.0e-8,
                        "height": 1.0e-8,
                        "center": [0.0, 0.0, 0.0],
                        "axis": [0.0, 0.0, 1.0]
                    },
                    "frame": "object",
                    "enabled": true,
                    "priority": 10,
                    "mesh_policy": { "maximum_element_size": 1.0e-9, "minimum_element_size": 5.0e-10 },
                    "material_overrides": [{
                        "parameter": "Ms",
                        "value": { "kind": "constant", "value": 760000.0, "unit": "A/m" },
                        "priority": 10,
                        "conflict_policy": "error"
                    }],
                    "realization_policy": "conformal"
                }],
                "material_parameter_fields": [{
                    "assignment_id": "body_r1_aex",
                    "owner_object": "body",
                    "region_id": "body:r1",
                    "parameter": "Aex",
                    "value": { "kind": "constant", "value": 8.0e-12, "unit": "J/m" },
                    "priority": 11,
                    "conflict_policy": "error"
                }]
            }]
        }))
        .expect("test scene should deserialize")
    }

    #[test]
    fn rkky_iec_preserves_face_selectors_and_requires_a_real_conductor() {
        let mut scene = region_owned_scene();
        for (id, role) in [("upper", "magnet"), ("nm", "conductor")] {
            scene.objects.push(serde_json::from_value(serde_json::json!({
                "id": id, "name": id, "role": role, "material_ref": "mat:body",
                "geometry": { "geometry_kind": "box", "geometry_params": {
                    "size": [1.0e-6, 1.0e-6, 1.0e-8] } }
            })).unwrap());
        }
        let ids = scene.objects.iter().map(|o| o.id.clone()).collect();
        for (spacer, j2, face, valid) in [
            ("nm", 0.0, "marker:FM2_Base", true),
            ("nm", 0.0, "marker:", false),
            ("body", 0.0, "bottom", false),
            ("missing", 0.0, "bottom", false),
            ("nm", 1.0e-4, "bottom", false),
        ] {
            scene.couplings = serde_json::from_value(serde_json::json!([{
                "coupling_id": "iec", "kind": "interlayer_exchange",
                "source": { "kind": "surface", "object": "body", "selector": "auto_facing" },
                "target": { "kind": "surface", "object": "upper", "selector": face },
                "parameters": {
                    "kind": "interlayer_exchange", "j1": -0.0005, "j2": j2,
                    "binding": { "version": "constant_iec.v1", "requested_kind": "rkky",
                        "spacer": { "object_id": spacer, "material": "Ru" } }
                }
            }])).unwrap();
            let result = validate_region_owned_scene_payloads(&scene, &ids);
            assert_eq!(result.is_ok(), valid, "{spacer} / {face} / {j2}: {result:?}");
        }
    }

    #[test]
    fn rkky_iec_table_scene_preserves_law_and_rejects_competing_sources() {
        let mut scene = region_owned_scene();
        for (id, role) in [("upper", "magnet"), ("nm", "conductor")] {
            scene.objects.push(serde_json::from_value(serde_json::json!({
                "id": id, "name": id, "role": role, "material_ref": "mat:body",
                "geometry": { "geometry_kind": "box", "geometry_params": {
                    "size": [1.0e-6, 1.0e-6, 1.0e-8] } }
            })).unwrap());
        }
        let ids = scene.objects.iter().map(|o| o.id.clone()).collect();
        let mut payload = serde_json::json!([{
            "coupling_id": "table", "kind": "interlayer_exchange",
            "source": {"kind":"surface", "object":"body", "selector":"top"},
            "target": {"kind":"surface", "object":"upper", "selector":"bottom"},
            "parameters": {
                "kind":"interlayer_exchange_table",
                "binding":{"version":"table_iec.v1", "requested_kind":"interlayer_exchange",
                           "spacer":{"object_id":"nm", "material":"Ru"}},
                "law":{"version":"iec_table.v1","series_id":"test","material":"Ru",
                       "stack":"FM/Ru/FM","source":"test","conditions":"synthetic",
                       "thickness_unit":"m","energy_unit":"J/m2","interpolation":"linear",
                       "points":[{"d_m":0.6e-9,"j1":-5e-4,"j2":0.0},
                                 {"d_m":1.0e-9,"j1":5e-4,"j2":1e-4}]}
            }
        }]);
        scene.couplings = serde_json::from_value(payload.clone()).unwrap();
        validate_region_owned_scene_payloads(&scene, &ids).unwrap();
        assert_eq!(serde_json::to_value(&scene.couplings).unwrap()[0]["parameters"],
                   payload[0]["parameters"]);
        payload[0]["parameters"]["binding"]["spacer"]["material"] = "Ta".into();
        scene.couplings = serde_json::from_value(payload.clone()).unwrap();
        assert!(validate_region_owned_scene_payloads(&scene, &ids).is_err());
        payload[0]["parameters"]["j2"] = 0.0.into();
        assert!(serde_json::from_value::<crate::SceneCouplingParameters>(
            payload[0]["parameters"].clone()).is_err());
    }

    #[test]
    fn rotated_interfacial_dmi_rejects_active_object_scoped_dmi() {
        for kind in [
            crate::ScriptBuilderMagneticInteractionKind::InterfacialDmi,
            crate::ScriptBuilderMagneticInteractionKind::BulkDmi,
        ] {
            let mut scene = region_owned_scene();
            scene.study.rotated_interfacial_dmi = Some(-3.0e-3);
            scene.study.exchange_enabled = true;
            scene.objects[0]
                .physics_stack
                .push(crate::ScriptBuilderMagneticInteractionEntry {
                    kind,
                    enabled: true,
                    params: None,
                });

            let error = validate_scene_document(&scene)
                .expect_err("active object-scoped DMI must conflict with study rDMI");
            assert!(
                error.message.contains("study-scoped") && error.message.contains("cannot coexist"),
                "{}",
                error.message
            );
        }
    }

    #[test]
    fn rotated_interfacial_dmi_rejects_material_derived_object_dmi() {
        for (kind, dind, dbulk) in [
            (
                crate::ScriptBuilderMagneticInteractionKind::InterfacialDmi,
                Some(3.0e-3),
                None,
            ),
            (
                crate::ScriptBuilderMagneticInteractionKind::BulkDmi,
                None,
                Some(3.0e-3),
            ),
        ] {
            let mut scene = region_owned_scene();
            scene.materials[0].properties.dind = dind;
            scene.materials[0].properties.dbulk = dbulk;
            scene.study.rotated_interfacial_dmi = Some(-3.0e-3);
            scene.study.exchange_enabled = true;

            let error = validate_scene_document(&scene)
                .expect_err("material-derived object DMI must conflict with study rDMI");
            assert!(
                error.message.contains("study-scoped") && error.message.contains("cannot coexist"),
                "{}",
                error.message
            );

            scene.objects[0]
                .physics_stack
                .push(crate::ScriptBuilderMagneticInteractionEntry {
                    kind,
                    enabled: false,
                    params: None,
                });
            validate_scene_document(&scene)
                .expect("explicitly disabled object DMI must suppress material injection");
        }
    }

    #[test]
    fn object_scoped_rotated_interfacial_dmi_is_rejected_without_study_term() {
        for enabled in [false, true] {
            let mut scene = region_owned_scene();
            scene.objects[0]
                .physics_stack
                .push(crate::ScriptBuilderMagneticInteractionEntry {
                    kind: crate::ScriptBuilderMagneticInteractionKind::RotatedInterfacialDmi,
                    enabled,
                    params: None,
                });

            let error = validate_scene_document(&scene)
                .expect_err("object-scoped rotated DMI must be rejected unconditionally");
            assert!(
                error
                    .message
                    .contains("cannot appear in object physics_stack")
            );
        }
    }

    #[test]
    fn rotated_interfacial_dmi_conflict_can_be_recovered_by_disabling_or_removing_object_dmi() {
        for kind in [
            crate::ScriptBuilderMagneticInteractionKind::InterfacialDmi,
            crate::ScriptBuilderMagneticInteractionKind::BulkDmi,
        ] {
            let mut scene = region_owned_scene();
            scene.study.rotated_interfacial_dmi = Some(-3.0e-3);
            scene.study.exchange_enabled = true;
            scene.objects[0]
                .physics_stack
                .push(crate::ScriptBuilderMagneticInteractionEntry {
                    kind,
                    enabled: true,
                    params: None,
                });

            scene.objects[0].physics_stack[0].enabled = false;
            validate_scene_document(&scene)
                .expect("disabling object-scoped DMI must allow study rDMI");

            scene.objects[0].physics_stack.clear();
            validate_scene_document(&scene)
                .expect("removing object-scoped DMI must allow study rDMI");
        }
    }

    #[test]
    fn nonzero_rotated_interfacial_dmi_requires_study_exchange_even_with_object_exchange() {
        let mut scene = region_owned_scene();
        scene.study.rotated_interfacial_dmi = Some(-3.0e-3);
        scene.study.exchange_enabled = false;
        scene.objects[0]
            .physics_stack
            .push(crate::ScriptBuilderMagneticInteractionEntry {
                kind: crate::ScriptBuilderMagneticInteractionKind::Exchange,
                enabled: true,
                params: None,
            });

        let error = validate_scene_document_for_authoring(&scene)
            .expect_err("object-scoped Exchange must not satisfy the global boundary coupling");
        assert_eq!(
            error.message,
            "RotatedInterfacialDmi with open magnetic boundaries requires Exchange for the coupled natural boundary condition"
        );

        scene.study.exchange_enabled = true;
        validate_scene_document_for_authoring(&scene)
            .expect("global Exchange must make nonzero open-boundary rDMI authorable");

        scene.study.exchange_enabled = false;
        scene.study.rotated_interfacial_dmi = Some(0.0);
        validate_scene_document_for_authoring(&scene)
            .expect("zero rotated DMI is a no-op and must not require Exchange");
    }

    fn valid_closed_current_view_value() -> Value {
        serde_json::json!({
            "stable_vertex_ids": [1, 2, 3, 4],
            "boundary_faces": [
                {"face_vertex_ids": [1, 2, 3], "role": "source_cut", "circuit_id": "drive"},
                {"face_vertex_ids": [1, 2, 4], "role": "source_cut", "circuit_id": "drive"},
                {"face_vertex_ids": [1, 3, 4], "role": "insulating_outer"}
            ],
            "identity": {
                "source_module_id": "charge",
                "source_state_revision": "state-1",
                "source_field_digest": "field-digest",
                "conductivity_digest": "sigma-digest",
                "mesh_revision": "mesh-1",
                "topology_revision": "topology-1",
                "geometry_digest": "geometry-digest",
                "envelope_revision": "envelope-1",
                "envelope_digest": "envelope-digest",
                "evaluated_envelope_multiplier": 1.0,
                "evaluation_time_s": 0.0,
                "stage_identity": 1
            },
            "pins": {
                "required_source_state_revision": "state-1",
                "required_source_field_digest": "field-digest",
                "required_mesh_revision": "mesh-1",
                "required_topology_revision": "topology-1"
            },
            "closure": {
                "kind": "closed_geometry",
                "operator_version": "fem_closed_current_geometry.v1",
                "revision": "closure-1",
                "digest": "closure-digest",
                "source_cuts": [{
                    "id": "cut-x",
                    "translation_m": [1.0e-6, 0.0, 0.0],
                    "potential_drop_v": 0.1,
                    "face_pairs": [{
                        "minus_face_vertex_ids": [1, 2, 3],
                        "plus_face_vertex_ids": [1, 2, 4]
                    }]
                }]
            },
            "algebraic_relative_tolerance": 1.0e-10,
            "physical_relative_gate": 1.0e-8,
            "physical_absolute_gate_a": 1.0e-12,
            "reference_mpi_gather_broadcast": false
        })
    }

    #[test]
    fn scene_document_validation_accepts_region_owned_payloads() {
        validate_scene_document(&region_owned_scene()).expect("region-owned scene should validate");
    }

    #[test]
    fn scene_validation_rejects_invalid_absorbing_boundary_before_save_and_export() {
        let mut scene = region_owned_scene();
        let valid = serde_json::json!({
            "total_width_m": 4.0e-9,
            "ramp_width_m": 2.0e-9,
            "max_damping": 0.5,
            "faces": ["x+"],
            "profile": "custom",
            "expression": "u**3",
            "frame": "object"
        });
        for (field, value) in [
            ("expression", serde_json::Value::Null),
            ("expression", serde_json::json!("u+1")),
            ("total_width_m", serde_json::json!(0)),
            ("ramp_width_m", serde_json::json!(5.0e-9)),
            ("max_damping", serde_json::json!(-1)),
            ("faces", serde_json::json!([])),
            ("faces", serde_json::json!(["x+", "x+"])),
        ] {
            let mut invalid = valid.clone();
            invalid[field] = value;
            scene.objects[0].absorbing_boundary = Some(serde_json::from_value(invalid).unwrap());
            for validate in [validate_scene_document_for_authoring, validate_scene_document] {
                let error = validate(&scene).expect_err("invalid absorbing boundary should fail");
                assert!(error.message.contains(field), "{}", error.message);
            }
        }
        scene.objects[0].absorbing_boundary = Some(serde_json::from_value(valid).unwrap());
        validate_scene_document_for_authoring(&scene).expect("valid profile should save");
        validate_scene_document(&scene).expect("valid profile should export");
    }

    #[test]
    fn spatial_absorbers_reference_owned_regions_by_stable_id() {
        let mut scene = region_owned_scene();
        let region_id = scene.objects[0].regions[0].region_id.clone();
        let config = |mask: &str, boundary: &str| serde_json::from_value(serde_json::json!({
            "layers": [{
                "layer_id": "rim", "name": "Rim", "enabled": true, "region_id": mask,
                "geometry": {"kind": "region_boundary", "region_id": boundary},
                "frame": "object", "profile": "linear", "total_width_m": 4e-9,
                "ramp_width_m": 3e-9, "max_damping": 0.5
            }]
        })).unwrap();
        scene.objects[0].regions[0].name = "Renamed region".into();
        scene.objects[0].absorbing_boundary = Some(config(&region_id, &region_id));
        validate_scene_document_for_authoring(&scene).unwrap();
        for (mask, boundary) in [("foreign", region_id.as_str()), (region_id.as_str(), "foreign")] {
            scene.objects[0].absorbing_boundary = Some(config(mask, boundary));
            let error = validate_scene_document_for_authoring(&scene).unwrap_err();
            assert!(error.message.contains("missing region 'foreign'"), "{}", error.message);
        }
    }

    #[test]
    fn scene_solver_rejects_malformed_present_demag_interval() {
        for value in ["not-a-number", "NaN", "inf", "0", "-1e-12"] {
            let mut scene = region_owned_scene();
            scene.study.solver.demag_interval_s = value.to_string();
            let error = validate_scene_document(&scene)
                .expect_err("present malformed demag_interval_s must fail closed");
            assert!(
                error.message.contains("demag_interval_s"),
                "unexpected validation error for {value}: {}",
                error.message
            );
        }
    }

    #[test]
    fn scene_document_validation_requires_scene_v2_for_region_owned_payloads() {
        let mut scene = region_owned_scene();
        scene.version = "scene.v1".to_string();

        let error =
            validate_scene_document(&scene).expect_err("scene.v1 must reject object regions");
        assert!(
            error.message.contains("authored object regions") && error.message.contains("scene.v2"),
            "{}",
            error.message
        );

        let mut scene = region_owned_scene();
        scene.version = "scene.v1".to_string();
        scene.objects[0].regions.clear();
        let error =
            validate_scene_document(&scene).expect_err("scene.v1 must reject allocated region ids");
        assert!(
            error.message.contains("allocated_region_ids") && error.message.contains("scene.v2"),
            "{}",
            error.message
        );

        let mut scene = region_owned_scene();
        scene.version = "scene.v1".to_string();
        scene.objects[0].regions.clear();
        scene.objects[0].allocated_region_ids.clear();
        let error = validate_scene_document(&scene)
            .expect_err("scene.v1 must reject material parameter fields");
        assert!(
            error.message.contains("material_parameter_fields")
                && error.message.contains("scene.v2"),
            "{}",
            error.message
        );

        let mut scene = region_owned_scene();
        scene.version = "scene.v1".to_string();
        scene.objects[0].regions.clear();
        scene.objects[0].allocated_region_ids.clear();
        scene.objects[0].material_parameter_fields.clear();
        scene.couplings.push(
            serde_json::from_value(serde_json::json!({
                "coupling_id": "draft_exchange",
                "kind": "exchange",
                "source": { "kind": "object", "object": "body" },
                "target": { "kind": "object", "object": "body" },
                "parameters": { "kind": "exchange", "mode": "disabled" }
            }))
            .unwrap(),
        );
        let error = validate_scene_document(&scene)
            .expect_err("scene.v1 must reject region-owned couplings");
        assert!(
            error.message.contains("couplings") && error.message.contains("scene.v2"),
            "{}",
            error.message
        );
    }

    #[test]
    fn scene_document_validation_rejects_region_ms_zero() {
        let mut scene = region_owned_scene();
        scene.objects[0].regions[0].material_overrides[0].value =
            crate::SceneMaterialParameterField::Constant {
                value: crate::SceneMaterialParameterValue::Scalar(0.0),
                unit: Some("A/m".to_string()),
            };

        let error = validate_scene_document(&scene).expect_err("Ms=0 must be rejected");
        assert!(
            error.message.contains("Ms must be > 0"),
            "{}",
            error.message
        );
    }

    #[test]
    fn scene_document_validation_rejects_unsupported_surface_selector() {
        let mut scene = region_owned_scene();
        scene.couplings.push(
            serde_json::from_value(serde_json::json!({
                "coupling_id": "body_surface_exchange",
                "kind": "exchange",
                "source": { "kind": "surface", "object": "body", "selector": "named_face" },
                "target": { "kind": "surface", "object": "body", "selector": "bottom" },
                "parameters": { "kind": "exchange", "mode": "disabled" }
            }))
            .expect("surface coupling should deserialize"),
        );

        let error = validate_scene_document(&scene)
            .expect_err("v1 must reject unsupported named surface selectors");
        assert!(error.message.contains("named_face"), "{}", error.message);
        assert!(
            error.message.contains("top/bottom/left/right/front/back"),
            "{}",
            error.message
        );
    }

    #[test]
    fn scene_document_validation_rejects_region_owner_mismatch() {
        let mut scene = region_owned_scene();
        scene.objects[0].regions[0].owner_object = "other".to_string();

        let error =
            validate_scene_document(&scene).expect_err("region owner mismatch must be rejected");
        assert!(
            error.message.contains("must match parent object id"),
            "{}",
            error.message
        );
    }

    #[test]
    fn scene_document_validation_rejects_object_frame_region_outside_owner_bounds() {
        let mut scene = region_owned_scene();
        if let crate::SceneRegionShape::Cylinder { radius, .. } =
            &mut scene.objects[0].regions[0].shape
        {
            *radius = 2.0e-6;
        }

        let error = validate_scene_document(&scene).expect_err("oversized region must be rejected");
        assert!(
            error.message.contains("REGION_OUTSIDE_OWNER_BOUNDS"),
            "{}",
            error.message
        );

        if let crate::SceneRegionShape::Cylinder { radius, center, .. } =
            &mut scene.objects[0].regions[0].shape
        {
            *radius = 8.0e-8;
            *center = [1.0e-6, 0.0, 0.0];
        }
        let error = validate_scene_document(&scene)
            .expect_err("region center outside owner bounds must be rejected");
        assert!(
            error.message.contains("REGION_OUTSIDE_OWNER_BOUNDS"),
            "{}",
            error.message
        );
    }

    #[test]
    fn scene_document_validation_uses_full_oblique_cylinder_extent() {
        let mut scene = region_owned_scene();
        scene.objects[0].geometry.bounds_min = Some([-1.0, -1.0, -1.0]);
        scene.objects[0].geometry.bounds_max = Some([1.0, 1.0, 1.0]);
        scene.objects[0].regions[0].shape = crate::SceneRegionShape::Cylinder {
            radius: 1.0,
            height: 2.0,
            center: [0.0, 0.0, 0.0],
            axis: [1.0, 1.0, 0.0],
        };

        let error = validate_scene_document(&scene)
            .expect_err("oblique cylinder AABB exceeds parent bounds");
        assert!(
            error.message.contains("REGION_OUTSIDE_OWNER_BOUNDS"),
            "{}",
            error.message
        );
    }

    #[test]
    fn scene_document_validation_rejects_invalid_region_coupling_endpoint() {
        let mut scene = region_owned_scene();
        scene.couplings.push(
            serde_json::from_value(serde_json::json!({
                "coupling_id": "bad_rkky",
                "kind": "rkky",
                "source": { "kind": "object", "object": "body" },
                "target": { "kind": "region", "object": "body", "region_id": "body:r1" },
                "parameters": { "kind": "rkky", "j1": -3.0e-4 },
                "capability_policy": "require_runtime"
            }))
            .unwrap(),
        );

        let error = validate_scene_document(&scene).expect_err("RKKY requires surface endpoints");
        assert!(
            error
                .message
                .contains("rkky/interlayer_exchange endpoints must be surfaces"),
            "{}",
            error.message
        );
    }

    #[test]
    fn scene_document_validation_rejects_duplicate_allocated_region_ids() {
        let mut scene = region_owned_scene();
        scene.objects[0]
            .allocated_region_ids
            .push("body:r1".to_string());

        let error =
            validate_scene_document(&scene).expect_err("duplicate allocated ids must be rejected");
        assert!(
            error
                .message
                .contains("allocated_region_ids contains duplicate id"),
            "{}",
            error.message
        );
    }

    #[test]
    fn scene_document_validation_rejects_equal_priority_material_conflicts() {
        let mut scene = region_owned_scene();
        scene.objects[0].material_parameter_fields[0].parameter =
            crate::SceneMaterialParameterName::Ms;
        scene.objects[0].material_parameter_fields[0].priority = 10;
        scene.objects[0].material_parameter_fields[0].value =
            crate::SceneMaterialParameterField::Constant {
                value: crate::SceneMaterialParameterValue::Scalar(700000.0),
                unit: Some("A/m".to_string()),
            };

        let error =
            validate_scene_document(&scene).expect_err("equal-priority conflict must be rejected");
        assert!(
            error
                .message
                .contains("region-owned material parameter conflict"),
            "{}",
            error.message
        );
    }

    #[test]
    fn scene_current_source_policy_rejects_legacy_bcs_and_untyped_payloads() {
        // Empty payload isolates charge policy; full transport validation must reject it.
        let mut transport:KnownSceneCurrentTransport=serde_json::from_value(serde_json::json!({
            "kind":"current_transport","name":"source","model":"ohmic_poisson","coupling":"one_way",
            "domain":[{"object_id":"body"}],"materials":[{"region":{"object_id":"body"},"material":{"sigma_Spm":4.}}],
            "boundaries":[],"gauge":"terminal_reference","solver":{"engine":"cg","linear":{"relative_tolerance":1e-10,"absolute_tolerance":0.,"max_iterations":100},"operator_version":"fem_charge_conforming_h1_p1.transparent.v1","physical_residual_version":"charge_balance_integrated_l2.v1"},
            "conservative_current_source":{}
        })).unwrap();
        let scene = region_owned_scene();
        let objects = BTreeSet::from(["body".to_string()]);
        validate_scene_charge_contract(0, &transport, &scene, &objects).unwrap();
        assert!(validate_current_transport(0, &transport, &scene, &objects)
            .unwrap_err()
            .message
            .contains("conservative_current_source"));
        transport.gauge = Some(SceneChargePotentialGauge::ZeroMean);
        assert!(validate_scene_charge_contract(0, &transport, &scene, &objects)
            .unwrap_err()
            .message
            .contains("terminal_reference"));
        transport.gauge = Some(SceneChargePotentialGauge::TerminalReference);
        transport.boundaries.push(SceneChargeBoundary::Insulating {
            id: "legacy".into(),
            surfaces: vec![],
        });
        assert!(validate_scene_charge_contract(0, &transport, &scene, &objects)
            .unwrap_err()
            .message
            .contains("empty boundaries"));
        transport.boundaries.clear();
        transport.conservative_current_source = None;
        assert!(validate_scene_charge_contract(0, &transport, &scene, &objects)
            .unwrap_err()
            .message
            .contains("non-empty"));
    }

    #[test]
    fn scene_lead_preparation_is_authored_only_and_strictly_validated() {
        let intent = serde_json::json!({"schema_version":"antenna_external_lead_preparation.v1", "kind":"isolated_branch_straight_stubs", "revision":"intent-r1",
            "extensions":[
                {"id":"minus","observation_id":"observe-minus","object_id":"body","boundary_markers":[11],"length_m":1e-6,"outward_direction_xyz":[-1.,0.,0.],"conductivity_spm":4e7},
                {"id":"plus","observation_id":"observe-plus","object_id":"body","boundary_markers":[12],"length_m":1e-6,"outward_direction_xyz":[1.,0.,0.],"conductivity_spm":4e7}],
            "drives":[{"id":"drive","port_mode_ref":"port","outer_terminal_currents_a":{"minus":-0.002,"plus":0.002}}]});
        let mut transport: KnownSceneCurrentTransport = serde_json::from_value(serde_json::json!({
            "kind":"current_transport","name":"source","model":"ohmic_poisson","coupling":"one_way",
            "domain":[{"object_id":"body"}],"materials":[{"region":{"object_id":"body"},"material":{"sigma_Spm":4e7}}],
            "boundaries":[],"gauge":"terminal_reference","solver":{"engine":"cg","linear":{"relative_tolerance":1e-10,"absolute_tolerance":0.,"max_iterations":100},"operator_version":"fem_charge_conforming_h1_p1.transparent.v1","physical_residual_version":"charge_balance_integrated_l2.v1"},
            "external_lead_preparation":intent
        })).unwrap();
        let scene = region_owned_scene();
        let objects = BTreeSet::from(["body".to_string()]);
        validate_current_transport(0, &transport, &scene, &objects).unwrap();
        assert!(transport.conservative_current_source.is_none());
        assert_eq!(serde_json::to_value(&transport).unwrap()["external_lead_preparation"], intent);
        transport.external_lead_preparation.as_mut().unwrap().insert("certificate".into(), serde_json::json!("fake"));
        assert!(validate_current_transport(0, &transport, &scene, &objects).unwrap_err().message.contains("external_lead_preparation"));
        transport.external_lead_preparation = serde_json::from_value(intent.clone()).unwrap();
        transport.conservative_current_source = Some(BTreeMap::new());
        assert!(validate_current_transport(0, &transport, &scene, &objects).unwrap_err().message.contains("no source/view/closure"));
        transport.conservative_current_source = None;
        transport.gauge = Some(SceneChargePotentialGauge::ZeroMean);
        assert!(validate_current_transport(0, &transport, &scene, &objects).unwrap_err().message.contains("terminal_reference"));
    }

    #[test]
    fn scene_document_validation_accepts_complete_spin_authoring_graph() {
        let mut scene = region_owned_scene();
        scene.current_transports = serde_json::from_value(serde_json::json!([{
            "kind": "current_transport",
            "name": "transport",
            "model": "prescribed_density",
            "current_density": [1.0e11, 0.0, 0.0],
            "solve_region": "body"
        }]))
        .unwrap();
        scene.spin_torques = serde_json::from_value(serde_json::json!([{
            "id": "zl",
            "kind": "zhang_li",
            "current_source": "transport",
            "degree": 0.4,
            "beta": 0.02
        }]))
        .unwrap();
        scene.oersted_fields = serde_json::from_value(serde_json::json!([{
            "id": "oe",
            "kind": "oersted_field",
            "source": "transport",
            "model": "from_current_solution"
        }]))
        .unwrap();

        validate_scene_document(&scene).expect("complete graph must validate");
    }

    #[test]
    fn scene_document_validation_preserves_canonical_zhang_li_contract() {
        let mut scene = region_owned_scene();
        let object_id = scene.objects[0].id.clone();
        scene.spin_torques = serde_json::from_value(serde_json::json!([{
            "id": "zl-canonical",
            "kind": "zhang_li",
            "schema_version": "zhang_li_torque.v1",
            "formula_version": "zhang_li.fullmag.v1",
            "operator_version": "zl_central_reference_v1",
            "target": {"object_id": object_id},
            "current_density": [1.0e11, 0.0, 0.0],
            "degree": 0.4,
            "beta": 0.02,
            "lande_g": 2.1
        }]))
        .expect("canonical Zhang-Li scene payload");

        validate_scene_document(&scene).expect("canonical Zhang-Li must validate");
        let encoded = serde_json::to_value(&scene.spin_torques[0]).unwrap();
        assert_eq!(encoded["schema_version"], "zhang_li_torque.v1");
        assert_eq!(encoded["formula_version"], "zhang_li.fullmag.v1");
        assert_eq!(encoded["operator_version"], "zl_central_reference_v1");
        assert_eq!(encoded["lande_g"], 2.1);
        assert_eq!(encoded["target"]["object_id"], scene.objects[0].id);
    }

    #[test]
    fn scene_document_validation_accepts_current_transport_time_envelope() {
        let mut scene = region_owned_scene();
        scene.current_transports = serde_json::from_value(serde_json::json!([{
            "kind": "current_transport",
            "name": "transport",
            "model": "prescribed_density",
            "current_density": [1.0e11, 0.0, 0.0],
            "time_envelope": {
                "kind": "sinusoidal",
                "amplitude": 0.25,
                "frequency_hz": 2.0e9,
                "phase_rad": 0.1,
                "offset": 1.0
            },
            "solve_region": "body"
        }]))
        .unwrap();

        validate_scene_document(&scene).expect("finite current source envelope must validate");
    }

    #[test]
    fn scene_document_validation_accepts_reciprocal_m2_transport_graph() {
        let mut scene = region_owned_scene();
        scene.current_transports = serde_json::from_value(serde_json::json!([{
            "kind": "current_transport",
            "name": "charge",
            "model": "magnetoresistive_poisson",
            "coupling": "bidirectional",
            "domain": [{"object_id": "body"}],
            "materials": [{
                "region": {"object_id": "body"},
                "material": {
                    "sigma_Spm": 5.0e6,
                    "sigma_parallel_Spm": 5.1e6,
                    "sigma_perpendicular_Spm": 4.9e6,
                    "sigma_AHE_Spm": 1.0e5
                }
            }],
            "boundaries": [{
                "kind": "voltage_electrode",
                "id": "left",
                "surfaces": [{"object_id": "body", "surface_id": "left", "orientation": [-1.0, 0.0, 0.0]}],
                "potential_V": 0.1
            }],
            "gauge": "dirichlet_reference",
            "solver": {
                "engine": "block_gmres",
                "linear": {"relative_tolerance": 1.0e-10, "absolute_tolerance": 0.0, "max_iterations": 10000},
                "physical_residual_version": "transport_balance_integrated_l2.v1",
                "operator_version": "fdm_coupled_charge_spin_fv_block_gmres.v1"
            }
        }]))
        .unwrap();
        scene.spin_transports = serde_json::from_value(serde_json::json!([{
            "schema_version": "spin_transport.v1",
            "id": "spin",
            "current_source_id": "charge",
            "mode": "steady",
            "domain": [{"object_id": "body"}],
            "materials": [{
                "region": {"object_id": "body"},
                "material": {
                    "sigma_s_Spm": 5.0e6,
                    "polarization_p": 0.4,
                    "theta_sh": 0.1,
                    "lambda_sf_m": 5.0e-9,
                    "lambda_j_m": "disabled",
                    "lambda_phi_m": "disabled"
                }
            }],
            "solver": {
                "engine": "gmres",
                "linear": {"relative_tolerance": 1.0e-8, "absolute_tolerance": 0.0, "max_iterations": 500},
                "physical_residual_version": "transport_balance_integrated_l2.v1",
                "operator_version": "fdm_coupled_charge_spin_fv_block_gmres.v1",
                "default_external_boundary": "spin_insulating",
                "reciprocal_nonlinear": {
                    "gmres_restart": 40,
                    "max_picard_iterations": 4,
                    "relative_update_tolerance": 1.0e-9,
                    "eta_transport": 0.25
                }
            },
            "requested_execution": {"discretization": "fdm", "device": "cpu", "precision": "double", "execution_mode": "strict"},
            "constitutive_version": "transport_constitutive.reciprocal.fullmag.v1"
        }])).unwrap();

        validate_scene_document(&scene).expect("complete M2 graph must validate");
        if let SceneSpinTransport::Known(module) = &mut scene.spin_transports[0] {
            module.solver.reciprocal_nonlinear = None;
        }
        let error =
            validate_scene_document(&scene).expect_err("M2 without nonlinear policy must fail");
        assert!(error.message.contains("reciprocal_nonlinear"), "{error}");
    }

    #[test]
    fn scene_document_validation_requires_physical_capacitance_for_transient_spin() {
        let mut scene = region_owned_scene();
        scene.current_transports = serde_json::from_value(serde_json::json!([{
            "kind": "current_transport",
            "name": "transport",
            "model": "prescribed_density",
            "coupling": "one_way",
            "current_density": [1.0e11, 0.0, 0.0]
        }]))
        .unwrap();
        let transient = serde_json::json!({
            "schema_version": "spin_transport.v1",
            "id": "spin",
            "current_source_id": "transport",
            "mode": "transient",
            "domain": [{"object_id": "body"}],
            "materials": [{
                "region": {"object_id": "body"},
                "material": {
                    "sigma_s_Spm": 5.0e6,
                    "polarization_p": 0.4,
                    "theta_sh": 0.1,
                    "lambda_sf_m": 5.0e-9,
                    "lambda_j_m": "disabled",
                    "lambda_phi_m": "disabled",
                    "spin_capacitance_As_per_V_m3": 2.0,
                    "capacitance_formula_version": "dos_isotropic_nonmagnetic.fullmag.v1"
                }
            }],
            "solver": {
                "engine": "gmres",
                "linear": {"relative_tolerance": 1.0e-8, "absolute_tolerance": 0.0, "max_iterations": 500},
                "physical_residual_version": "transport_balance_integrated_l2.v1",
                "operator_version": "fv_spin_upwind_v1",
                "default_external_boundary": "spin_insulating"
            },
            "requested_execution": {"discretization": "fdm", "device": "cpu", "precision": "double", "execution_mode": "strict"},
            "constitutive_version": "transport_constitutive.one_way.fullmag.v1"
        });
        scene.spin_transports =
            serde_json::from_value(serde_json::json!([transient.clone()])).unwrap();
        validate_scene_document(&scene).expect("physical transient contract must validate");

        let mut dos_only = transient.clone();
        dos_only["materials"][0]["material"]
            .as_object_mut()
            .unwrap()
            .remove("spin_capacitance_As_per_V_m3");
        dos_only["materials"][0]["material"]["density_of_states_per_spin_Jinv_m3"] =
            serde_json::json!(2.0);
        scene.spin_transports = serde_json::from_value(serde_json::json!([dos_only])).unwrap();
        validate_scene_document(&scene).expect("DOS adapter must qualify transient material");

        let mut inconsistent = transient.clone();
        inconsistent["materials"][0]["material"]["density_of_states_per_spin_Jinv_m3"] =
            serde_json::json!(2.0);
        scene.spin_transports = serde_json::from_value(serde_json::json!([inconsistent])).unwrap();
        let error = validate_scene_document(&scene)
            .expect_err("inconsistent explicit capacitance and DOS must fail");
        assert!(
            error
                .message
                .contains("must equal e^2 times density_of_states"),
            "{error}"
        );

        let mut unsupported = transient.clone();
        unsupported["materials"][0]["material"]["capacitance_formula_version"] =
            serde_json::json!("dos_constant.fullmag.v1");
        scene.spin_transports = serde_json::from_value(serde_json::json!([unsupported])).unwrap();
        let error = validate_scene_document(&scene)
            .expect_err("unversioned DOS convention must fail closed");
        assert!(
            error
                .message
                .contains("unsupported capacitance_formula_version"),
            "{error}"
        );

        let mut missing = transient;
        missing["materials"][0]["material"]
            .as_object_mut()
            .unwrap()
            .remove("spin_capacitance_As_per_V_m3");
        missing["materials"][0]["material"]["capacitance_formula_version"] =
            serde_json::json!("dos_isotropic_nonmagnetic.fullmag.v1");
        scene.spin_transports = serde_json::from_value(serde_json::json!([missing])).unwrap();
        let error = validate_scene_document(&scene).expect_err("partial capacitance must fail");
        assert!(
            error
                .message
                .contains("requires spin capacitance or density of states"),
            "{error}"
        );
    }

    #[test]
    fn scene_document_validation_accepts_complete_ohmic_charge_contract() {
        let mut scene = region_owned_scene();
        scene.current_transports = serde_json::from_value(serde_json::json!([{
            "kind": "current_transport",
            "name": "charge",
            "model": "ohmic_poisson",
            "coupling": "one_way",
            "domain": [{"object_id": "body"}],
            "materials": [{
                "region": {"object_id": "body"},
                "material": {"sigma_Spm": 5.0e6}
            }],
            "boundaries": [{
                "kind": "voltage_electrode",
                "id": "left",
                "surfaces": [{"object_id": "body", "surface_id": "left", "orientation": [-1.0, 0.0, 0.0]}],
                "potential_V": 0.1
            }],
            "gauge": "dirichlet_reference",
            "solver": {
                "engine": "cg",
                "linear": {"relative_tolerance": 1.0e-10, "absolute_tolerance": 0.0, "max_iterations": 10000},
                "physical_residual_version": "charge_balance_integrated_l2.v1",
                "operator_version": "fv_charge_harmonic_v1"
            }
        }]))
        .unwrap();

        validate_scene_document(&scene).expect("complete ohmic charge contract must validate");
    }

    #[test]
    fn scene_document_validation_accepts_and_round_trips_closed_current_view() {
        let descriptor = valid_closed_current_view_value();
        let mut scene = region_owned_scene();
        scene.current_transports = serde_json::from_value(serde_json::json!([{
            "kind": "current_transport",
            "name": "charge",
            "model": "ohmic_poisson",
            "coupling": "one_way",
            "domain": [{"object_id": "body"}],
            "materials": [{
                "region": {"object_id": "body"},
                "material": {"sigma_Spm": 5.0e6}
            }],
            "boundaries": [{
                "kind": "voltage_electrode",
                "id": "left",
                "surfaces": [{"object_id": "body", "surface_id": "left", "orientation": [-1.0, 0.0, 0.0]}],
                "potential_V": 0.1
            }],
            "gauge": "dirichlet_reference",
            "solver": {
                "engine": "cg",
                "linear": {"relative_tolerance": 1.0e-10, "absolute_tolerance": 0.0, "max_iterations": 10000},
                "physical_residual_version": "charge_balance_integrated_l2.v1",
                "operator_version": "fv_charge_harmonic_v1"
            },
            "conservative_current_view": descriptor
        }]))
        .unwrap();

        validate_scene_document(&scene).expect("closed current view must validate");
        let serialized = serde_json::to_value(&scene.current_transports).unwrap();
        assert_eq!(serialized[0]["conservative_current_view"], descriptor);
        let decoded: Vec<crate::SceneCurrentTransport> =
            serde_json::from_value(serialized).expect("descriptor must survive scene round-trip");
        assert_eq!(decoded, scene.current_transports);
    }

    #[test]
    fn scene_document_validation_accepts_external_lead_current_view_shape() {
        let mut scene = region_owned_scene();
        scene.current_transports = serde_json::from_value(serde_json::json!([{
            "kind": "current_transport",
            "name": "charge",
            "model": "prescribed_density",
            "current_density": [1.0e11, 0.0, 0.0],
            "conservative_current_view": valid_closed_current_view_value()
        }]))
        .unwrap();
        let error = validate_scene_document(&scene)
            .expect_err("a solved-current descriptor on prescribed density must fail closed");
        assert!(
            error
                .message
                .contains("requires model=ohmic_poisson and coupling=one_way"),
            "{}",
            error.message
        );

        let mut descriptor = valid_closed_current_view_value();
        let descriptor_object = descriptor.as_object_mut().expect("descriptor object");
        let boundary_faces = descriptor_object
            .get_mut("boundary_faces")
            .and_then(Value::as_array_mut)
            .expect("boundary faces");
        for face in boundary_faces.iter_mut().take(2) {
            let face = face.as_object_mut().expect("boundary face object");
            face.insert(
                "role".to_string(),
                Value::String("closure_interface".to_string()),
            );
            face.insert(
                "circuit_id".to_string(),
                Value::String("lead-iface".to_string()),
            );
        }
        let closure = descriptor_object
            .get_mut("closure")
            .and_then(Value::as_object_mut)
            .expect("closure object");
        closure.insert(
            "kind".to_string(),
            Value::String("external_lead".to_string()),
        );
        closure.insert(
            "operator_version".to_string(),
            Value::String("fem_closed_current_extension.v1".to_string()),
        );
        closure.insert("drive_id".to_string(), Value::String("charge".to_string()));
        closure.insert(
            "outer_electrode_potential_drop_v".to_string(),
            serde_json::json!(0.1),
        );
        closure.insert(
            "lead_conductivity_digest".to_string(),
            Value::String("lead-sigma".to_string()),
        );
        closure.insert(
            "lead_mesh".to_string(),
            serde_json::json!({
                "mesh_name": "external-lead",
                "nodes": [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                "cells": {"types": ["tet4"], "offsets": [0, 4], "nodes": [0, 1, 2, 3]},
                "element_markers": [1],
                "facets": {
                    "types": ["tri3", "tri3", "tri3", "tri3"],
                    "roles": ["exterior", "exterior", "exterior", "exterior"],
                    "offsets": [0, 3, 6, 9, 12],
                    "nodes": [0, 1, 2, 0, 1, 3, 0, 2, 3, 1, 2, 3]
                },
                "boundary_markers": [1, 1, 1, 1]
            }),
        );
        closure.insert(
            "lead_conductivity_spm_per_element".to_string(),
            serde_json::json!([5.8e7]),
        );
        closure.insert(
            "lead_stable_vertex_ids".to_string(),
            serde_json::json!([101, 102, 103, 104]),
        );
        closure.insert(
            "interface_pairs".to_string(),
            serde_json::json!([[[1, 2, 3], [101, 102, 103]], [[1, 2, 4], [101, 102, 104]]]),
        );
        closure.insert(
            "minus_outer_electrode_face_vertex_ids".to_string(),
            serde_json::json!([[101, 103, 104]]),
        );
        closure.insert(
            "plus_outer_electrode_face_vertex_ids".to_string(),
            serde_json::json!([[102, 103, 104]]),
        );
        closure.remove("source_cuts");
        let mut scene = region_owned_scene();
        scene.current_transports = serde_json::from_value(serde_json::json!([{
            "kind": "current_transport",
            "name": "charge",
            "model": "ohmic_poisson",
            "coupling": "one_way",
            "domain": [{"object_id": "body"}],
            "materials": [{
                "region": {"object_id": "body"},
                "material": {"sigma_Spm": 5.0e6}
            }],
            "boundaries": [{
                "kind": "voltage_electrode",
                "id": "left",
                "surfaces": [{"object_id": "body", "surface_id": "left", "orientation": [-1.0, 0.0, 0.0]}],
                "potential_V": 0.1
            }],
            "gauge": "dirichlet_reference",
            "solver": {
                "engine": "cg",
                "linear": {"relative_tolerance": 1.0e-10, "absolute_tolerance": 0.0, "max_iterations": 10000},
                "physical_residual_version": "charge_balance_integrated_l2.v1",
                "operator_version": "fv_charge_harmonic_v1"
            },
            "conservative_current_view": descriptor
        }]))
        .unwrap();
        validate_scene_document(&scene).expect("complete external-lead shape must validate");

        let crate::SceneCurrentTransport::Known(transport) = &mut scene.current_transports[0] else {
            panic!("expected a recognized charge transport");
        };
        transport.solver.as_mut().unwrap().operator_version =
            "fem_charge_conforming_h1_p1.transparent.v1".into();
        scene.study.requested_backend = "fem".into();
        validate_scene_document(&scene).expect("explicit FEM uses its H1 operator with external RT0");
        scene.study.requested_backend = "auto".into();
        validate_scene_document(&scene).expect("auto retains the declared FEM operator");
        scene.study.requested_backend = "fdm".into();
        let error = validate_scene_document(&scene)
            .expect_err("explicit FDM cannot use the FEM operator");
        assert!(error.message.contains("unsupported charge engine/version"));
    }

    #[test]
    fn scene_document_validation_rejects_conflicting_charge_gauge() {
        let mut scene = region_owned_scene();
        scene.current_transports = serde_json::from_value(serde_json::json!([{
            "kind": "current_transport",
            "name": "charge",
            "model": "ohmic_poisson",
            "domain": [{"object_id": "body"}],
            "materials": [{
                "region": {"object_id": "body"},
                "material": {"sigma_Spm": 5.0e6}
            }],
            "boundaries": [{
                "kind": "voltage_electrode",
                "id": "left",
                "surfaces": [{"object_id": "body", "surface_id": "left", "orientation": [-1.0, 0.0, 0.0]}],
                "potential_V": 0.1
            }],
            "gauge": "zero_mean",
            "solver": {
                "engine": "cg",
                "linear": {"relative_tolerance": 1.0e-10, "absolute_tolerance": 0.0, "max_iterations": 10000},
                "physical_residual_version": "charge_balance_integrated_l2.v1",
                "operator_version": "fv_charge_harmonic_v1"
            }
        }]))
        .unwrap();

        let error = validate_scene_document(&scene).expect_err("gauge conflict must fail");
        assert!(error.message.contains("zero_mean conflicts"), "{error}");
    }

    #[test]
    fn scene_document_validation_rejects_spin_authoring_without_partial_commit() {
        let mut scene = region_owned_scene();
        scene.current_transports = serde_json::from_value(serde_json::json!([{
            "kind": "current_transport",
            "name": "transport",
            "model": "prescribed_density",
            "current_density": [1.0e11, 0.0, 0.0],
            "solve_region": "body"
        }]))
        .unwrap();
        scene.oersted_fields = serde_json::from_value(serde_json::json!([{
            "id": "oe",
            "kind": "oersted_cylinder",
            "current": 0.001,
            "radius": 1.0e-8,
            "center": [0.0, 0.0, 0.0],
            "axis": [0.0, 0.0, 0.0]
        }]))
        .unwrap();

        let error = validate_scene_document(&scene).expect_err("zero axis must be rejected");
        assert!(error.message.contains("axis") && error.message.contains("nonzero"));
    }

    #[test]
    fn scene_document_round_trips_typed_structured_current_closure() {
        let descriptor = serde_json::json!({
            "schema_version": "structured_current_closure.v1",
            "closure_id": "loop-1",
            "kind": "closed_geometry",
            "source_cuts": [{
                "source_cut_id": "cut-1",
                "circuit_id": "circuit-1",
                "region": {"object_id": "body"},
                "plane": {"axis": "x", "offset_m": 0.0, "normal": "positive_axis"},
                "drive": {
                    "schema_version": "impressed_potential_jump.v1",
                    "kind": "impressed_potential_jump",
                    "drive_id": "drive-1",
                    "potential_jump_V": 0.05
                }
            }]
        });
        let mut scene = region_owned_scene();
        scene.current_transports = serde_json::from_value(serde_json::json!([{
            "kind": "current_transport",
            "name": "charge",
            "model": "ohmic_poisson",
            "coupling": "one_way",
            "domain": [{"object_id": "body"}],
            "materials": [{
                "region": {"object_id": "body"},
                "material": {"sigma_Spm": 5.0e6}
            }],
            "boundaries": [{
                "kind": "insulating",
                "id": "outer",
                "surfaces": [{"object_id": "body", "surface_id": "left", "orientation": [-1.0, 0.0, 0.0]}]
            }],
            "gauge": "zero_mean",
            "solver": {
                "engine": "cg",
                "linear": {"relative_tolerance": 1.0e-10, "absolute_tolerance": 0.0, "max_iterations": 10000},
                "physical_residual_version": "charge_balance_integrated_l2.v1",
                "operator_version": "fv_charge_harmonic_source_cut_v1"
            },
            "structured_current_closure": descriptor
        }]))
        .unwrap();

        validate_scene_document(&scene).expect("typed structured closure must validate");
        let serialized = serde_json::to_value(&scene.current_transports).unwrap();
        assert_eq!(serialized[0]["structured_current_closure"], descriptor);
    }
}

fn validate_region_owned_scene_payloads(
    scene: &SceneDocument,
    object_ids: &BTreeSet<String>,
) -> Result<(), SceneDocumentValidationError> {
    let mut region_ids = BTreeSet::new();
    let mut region_names = BTreeSet::new();
    let mut region_owner_by_id = BTreeMap::new();
    let mut material_supports = Vec::new();

    for object in &scene.objects {
        let owner_bounds = object_region_owner_bounds(&object.geometry);
        let mut allocated_region_ids = BTreeSet::new();
        for allocated_id in &object.allocated_region_ids {
            if allocated_id.trim().is_empty() {
                return Err(SceneDocumentValidationError::new(format!(
                    "object '{}' allocated_region_ids must not contain empty ids",
                    object.id
                )));
            }
            if !allocated_region_ids.insert(allocated_id.as_str()) {
                return Err(SceneDocumentValidationError::new(format!(
                    "object '{}' allocated_region_ids contains duplicate id '{}'",
                    object.id, allocated_id
                )));
            }
        }

        for (index, value) in object.regions.iter().enumerate() {
            let region: ObjectRegionIR = value.clone().into();
            if region.region_id.trim().is_empty() {
                return Err(SceneDocumentValidationError::new(format!(
                    "objects['{}'].regions[{index}] region_id must not be empty",
                    object.id
                )));
            }
            if !region_ids.insert(region.region_id.clone()) {
                return Err(SceneDocumentValidationError::new(format!(
                    "duplicate object region id '{}'",
                    region.region_id
                )));
            }
            if region.owner_object != object.id {
                return Err(SceneDocumentValidationError::new(format!(
                    "objects['{}'].regions[{index}] owner_object '{}' must match parent object id",
                    object.id, region.owner_object
                )));
            }
            if region.name.trim().is_empty() {
                return Err(SceneDocumentValidationError::new(format!(
                    "objects['{}'].regions[{index}] name must not be empty",
                    object.id
                )));
            }
            if !region_names.insert((region.owner_object.clone(), region.name.clone())) {
                return Err(SceneDocumentValidationError::new(format!(
                    "duplicate object region name '{}' for owner '{}'",
                    region.name, region.owner_object
                )));
            }
            validate_object_region_shape(
                &format!("objects['{}'].regions[{index}]", object.id),
                &region.shape,
            )?;
            validate_object_region_inside_owner_bounds(
                &format!("objects['{}'].regions[{index}]", object.id),
                &region,
                owner_bounds,
            )?;
            if let Some(mesh_policy) = &region.mesh_policy {
                validate_region_mesh_policy(
                    &format!("objects['{}'].regions[{index}]", object.id),
                    mesh_policy,
                )?;
            }
            if let Some(material_transition) = &region.material_transition {
                validate_material_transition(
                    &format!("objects['{}'].regions[{index}]", object.id),
                    material_transition,
                )?;
            }
            for (override_index, material_override) in region.material_overrides.iter().enumerate()
            {
                material_supports.push(SceneMaterialSupport {
                    source: format!(
                        "objects['{}'].regions[{index}].material_overrides[{override_index}]",
                        object.id
                    ),
                    owner_object: region.owner_object.clone(),
                    region_id: Some(region.region_id.clone()),
                    parameter: material_override.parameter,
                    priority: material_override.priority,
                });
                validate_material_parameter_field(
                    &format!(
                        "objects['{}'].regions[{index}].material_overrides[{override_index}]",
                        object.id
                    ),
                    material_override.parameter,
                    &material_override.value,
                )?;
            }
            region_owner_by_id.insert(region.region_id, region.owner_object);
        }
    }

    let mut assignment_ids = BTreeSet::new();
    for object in &scene.objects {
        for (index, value) in object.material_parameter_fields.iter().enumerate() {
            let assignment: MaterialParameterAssignmentIR = value.clone().into();
            if assignment.assignment_id.trim().is_empty() {
                return Err(SceneDocumentValidationError::new(format!(
                    "objects['{}'].material_parameter_fields[{index}] assignment_id must not be empty",
                    object.id
                )));
            }
            if !assignment_ids.insert(assignment.assignment_id.clone()) {
                return Err(SceneDocumentValidationError::new(format!(
                    "duplicate material parameter assignment id '{}'",
                    assignment.assignment_id
                )));
            }
            validate_scene_object_ref(
                &format!(
                    "objects['{}'].material_parameter_fields[{index}].owner_object",
                    object.id
                ),
                &assignment.owner_object,
                object_ids,
            )?;
            if assignment.owner_object != object.id {
                return Err(SceneDocumentValidationError::new(format!(
                    "objects['{}'].material_parameter_fields[{index}] owner_object '{}' must match parent object id",
                    object.id, assignment.owner_object
                )));
            }
            if let Some(region_id) = assignment.region_id.as_deref() {
                match region_owner_by_id.get(region_id) {
                    Some(owner) if owner == &assignment.owner_object => {}
                    Some(owner) => {
                        return Err(SceneDocumentValidationError::new(format!(
                            "objects['{}'].material_parameter_fields[{index}] region_id '{}' belongs to owner '{}', not '{}'",
                            object.id, region_id, owner, assignment.owner_object
                        )));
                    }
                    None => {
                        return Err(SceneDocumentValidationError::new(format!(
                            "objects['{}'].material_parameter_fields[{index}] region_id '{}' does not reference an authored object region",
                            object.id, region_id
                        )));
                    }
                }
            }
            validate_material_parameter_field(
                &format!(
                    "objects['{}'].material_parameter_fields[{index}]",
                    object.id
                ),
                assignment.parameter,
                &assignment.value,
            )?;
            material_supports.push(SceneMaterialSupport {
                source: format!(
                    "objects['{}'].material_parameter_fields[{index}]",
                    object.id
                ),
                owner_object: assignment.owner_object,
                region_id: assignment.region_id,
                parameter: assignment.parameter,
                priority: assignment.priority,
            });
        }
    }
    validate_scene_material_conflicts(&material_supports)?;

    let mut coupling_ids = BTreeSet::new();
    for (index, value) in scene.couplings.iter().enumerate() {
        let coupling: CouplingIR = value.clone().into();
        if coupling.coupling_id.trim().is_empty() {
            return Err(SceneDocumentValidationError::new(format!(
                "couplings[{index}] coupling_id must not be empty"
            )));
        }
        if !coupling_ids.insert(coupling.coupling_id.clone()) {
            return Err(SceneDocumentValidationError::new(format!(
                "duplicate coupling id '{}'",
                coupling.coupling_id
            )));
        }
        let iec = matches!(coupling.kind, CouplingKindIR::InterlayerExchange);
        validate_coupling_endpoint(
            &format!("couplings[{index}].source"),
            &coupling.source,
            object_ids,
            &region_owner_by_id,
            iec,
        )?;
        validate_coupling_endpoint(
            &format!("couplings[{index}].target"),
            &coupling.target,
            object_ids,
            &region_owner_by_id,
            iec,
        )?;
        let is_conductor = |id: &str| {
            let mut candidates = scene.objects.iter().filter(|o| o.id == id);
            matches!(candidates.next(), Some(obj) if obj.role == "conductor")
                && candidates.next().is_none()
        };
        if let CouplingParametersIR::InterlayerExchangeTable { binding, law } = &coupling.parameters {
            law.validate_binding(binding, is_conductor)
                .map_err(|why| SceneDocumentValidationError::new(format!(
                    "couplings[{index}].law: {why}"
                )))?;
        }
        if let CouplingParametersIR::InterlayerExchange { j2, binding, .. } = &coupling.parameters {
            if j2.is_some_and(|j| !j.is_finite()) {
                return Err(SceneDocumentValidationError::new(format!(
                    "couplings[{index}] J2 must be finite"
                )));
            }
            if let Some(binding) = binding {
                binding
                    .validate_conductor(*j2, is_conductor)
                    .map_err(|why| SceneDocumentValidationError::new(format!(
                        "couplings[{index}].binding: {why}"
                    )))?;
            }
        }
        validate_coupling_parameters(index, &coupling)?;
    }

    Ok(())
}

struct SceneMaterialSupport {
    source: String,
    owner_object: String,
    region_id: Option<String>,
    parameter: MaterialParameterNameIR,
    priority: i32,
}

fn validate_scene_material_conflicts(
    supports: &[SceneMaterialSupport],
) -> Result<(), SceneDocumentValidationError> {
    for left_index in 0..supports.len() {
        for right_index in (left_index + 1)..supports.len() {
            let left = &supports[left_index];
            let right = &supports[right_index];
            if scene_material_supports_overlap(left, right) {
                return Err(SceneDocumentValidationError::new(format!(
                    "region-owned material parameter conflict: {} and {} both assign {:?} on overlapping support at priority {}; use distinct priorities",
                    left.source, right.source, left.parameter, left.priority
                )));
            }
        }
    }
    Ok(())
}

fn scene_material_supports_overlap(
    left: &SceneMaterialSupport,
    right: &SceneMaterialSupport,
) -> bool {
    left.owner_object == right.owner_object
        && left.parameter == right.parameter
        && left.priority == right.priority
        && (left.region_id.is_none()
            || right.region_id.is_none()
            || left.region_id == right.region_id)
}

fn validate_scene_object_ref(
    path: &str,
    object: &str,
    object_ids: &BTreeSet<String>,
) -> Result<(), SceneDocumentValidationError> {
    if object.trim().is_empty() {
        return Err(SceneDocumentValidationError::new(format!(
            "{path} must not be empty"
        )));
    }
    if object == "airbox" || object == "__air__" {
        return Err(SceneDocumentValidationError::new(format!(
            "{path} must reference a magnetic object, not airbox"
        )));
    }
    if !object_ids.contains(object) {
        return Err(SceneDocumentValidationError::new(format!(
            "{path} references missing object '{object}'"
        )));
    }
    Ok(())
}

fn validate_object_region_shape(
    path: &str,
    shape: &RegionShapeIR,
) -> Result<(), SceneDocumentValidationError> {
    match shape {
        RegionShapeIR::Box { size, center } => {
            if size.iter().any(|value| !value.is_finite() || *value <= 0.0) {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path}.shape box size components must be finite and > 0"
                )));
            }
            validate_finite_vec3(&format!("{path}.shape.center"), center)?;
        }
        RegionShapeIR::Cylinder {
            radius,
            height,
            center,
            axis,
        } => {
            if !radius.is_finite() || *radius <= 0.0 {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path}.shape cylinder radius must be finite and > 0"
                )));
            }
            if !height.is_finite() || *height <= 0.0 {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path}.shape cylinder height must be finite and > 0"
                )));
            }
            validate_finite_vec3(&format!("{path}.shape.center"), center)?;
            validate_finite_vec3(&format!("{path}.shape.axis"), axis)?;
            let norm_sq = axis.iter().map(|value| value * value).sum::<f64>();
            if norm_sq <= 1e-30 {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path}.shape cylinder axis must be non-zero"
                )));
            }
        }
        RegionShapeIR::Sphere { radius, center } => {
            if !radius.is_finite() || *radius <= 0.0 {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path}.shape sphere radius must be finite and > 0"
                )));
            }
            validate_finite_vec3(&format!("{path}.shape.center"), center)?;
        }
        RegionShapeIR::Csg { expression } => {
            if expression.name().trim().is_empty() {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path}.shape csg expression name must not be empty"
                )));
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct ObjectRegionOwnerBounds {
    center: [f64; 3],
    size: [f64; 3],
}

fn validate_object_region_inside_owner_bounds(
    path: &str,
    region: &ObjectRegionIR,
    owner_bounds: Option<ObjectRegionOwnerBounds>,
) -> Result<(), SceneDocumentValidationError> {
    if region.frame != RegionFrameIR::Object {
        return Ok(());
    }
    let Some(owner_bounds) = owner_bounds else {
        return Ok(());
    };
    let Some((center, half_extents)) = region_shape_local_aabb(&region.shape) else {
        return Ok(());
    };
    const TOLERANCE: f64 = 1e-18;
    for axis in 0..3 {
        let region_min = center[axis] - half_extents[axis];
        let region_max = center[axis] + half_extents[axis];
        let owner_min = owner_bounds.center[axis] - owner_bounds.size[axis] * 0.5;
        let owner_max = owner_bounds.center[axis] + owner_bounds.size[axis] * 0.5;
        if region_min < owner_min - TOLERANCE || region_max > owner_max + TOLERANCE {
            return Err(SceneDocumentValidationError::new(format!(
                "{path} REGION_OUTSIDE_OWNER_BOUNDS: object-frame region '{}' exceeds parent object bounds on axis {axis}; resize or move the region inside its owner",
                region.region_id
            )));
        }
    }
    Ok(())
}

fn object_region_owner_bounds(geometry: &crate::SceneGeometry) -> Option<ObjectRegionOwnerBounds> {
    if let (Some(min), Some(max)) = (geometry.bounds_min, geometry.bounds_max) {
        return owner_bounds_from_min_max(min, max);
    }

    let params = geometry.geometry_params.as_object()?;
    let kind = geometry.geometry_kind.trim().to_ascii_lowercase();
    let center = vec3_param(params, "center").unwrap_or([0.0, 0.0, 0.0]);
    let size = match kind.as_str() {
        "woodpile" => {
            let (min, max) = crate::derive_scene_geometry_bounds(geometry)?;
            return owner_bounds_from_min_max(min, max);
        }
        "box" => vec3_param(params, "size").or_else(|| vec3_param(params, "dimensions")),
        "cylinder" => {
            let radius = number_param(params, "radius")?;
            let height = number_param(params, "height")?;
            Some([radius * 2.0, radius * 2.0, height])
        }
        "archwaveguide" | "arch_waveguide" => {
            let length = number_param(params, "length")?;
            let width = number_param(params, "width")?;
            let height = number_param(params, "height")?;
            Some([length, width, height])
        }
        "ellipsoid" => {
            let rx = number_param(params, "rx")?;
            let ry = number_param(params, "ry")?;
            let rz = number_param(params, "rz")?;
            Some([rx * 2.0, ry * 2.0, rz * 2.0])
        }
        _ => None,
    }?;
    owner_bounds_from_center_size(center, size)
}

fn owner_bounds_from_min_max(min: [f64; 3], max: [f64; 3]) -> Option<ObjectRegionOwnerBounds> {
    owner_bounds_from_center_size(
        [
            0.5 * (min[0] + max[0]),
            0.5 * (min[1] + max[1]),
            0.5 * (min[2] + max[2]),
        ],
        [max[0] - min[0], max[1] - min[1], max[2] - min[2]],
    )
}

fn owner_bounds_from_center_size(
    center: [f64; 3],
    size: [f64; 3],
) -> Option<ObjectRegionOwnerBounds> {
    if center.iter().any(|value| !value.is_finite())
        || size.iter().any(|value| !value.is_finite() || *value <= 0.0)
    {
        return None;
    }
    Some(ObjectRegionOwnerBounds { center, size })
}

fn region_shape_local_aabb(shape: &RegionShapeIR) -> Option<([f64; 3], [f64; 3])> {
    match shape {
        RegionShapeIR::Box { center, size } => {
            Some((*center, [size[0] * 0.5, size[1] * 0.5, size[2] * 0.5]))
        }
        RegionShapeIR::Sphere { center, radius } => Some((*center, [*radius; 3])),
        RegionShapeIR::Cylinder {
            center,
            radius,
            height,
            axis,
        } => {
            let norm = axis.iter().map(|value| value * value).sum::<f64>().sqrt();
            if norm <= 1e-15 {
                return None;
            }
            let unit = axis.map(|value| value / norm);
            let half_height = *height * 0.5;
            let half_extents = [0, 1, 2].map(|index| {
                unit[index].abs() * half_height
                    + *radius * (1.0 - unit[index] * unit[index]).max(0.0).sqrt()
            });
            Some((*center, half_extents))
        }
        RegionShapeIR::Csg { .. } => None,
    }
}

fn vec3_param(params: &serde_json::Map<String, Value>, key: &str) -> Option<[f64; 3]> {
    let values = params.get(key)?.as_array()?;
    if values.len() != 3 {
        return None;
    }
    Some([
        values[0].as_f64()?,
        values[1].as_f64()?,
        values[2].as_f64()?,
    ])
}

fn number_param(params: &serde_json::Map<String, Value>, key: &str) -> Option<f64> {
    params.get(key)?.as_f64()
}

fn validate_region_mesh_policy(
    path: &str,
    policy: &RegionMeshPolicyIR,
) -> Result<(), SceneDocumentValidationError> {
    if policy
        .maximum_element_size
        .is_some_and(|value| !value.is_finite() || value <= 0.0)
    {
        return Err(SceneDocumentValidationError::new(format!(
            "{path}.mesh_policy.maximum_element_size must be finite and > 0"
        )));
    }
    if policy
        .minimum_element_size
        .is_some_and(|value| !value.is_finite() || value <= 0.0)
    {
        return Err(SceneDocumentValidationError::new(format!(
            "{path}.mesh_policy.minimum_element_size must be finite and > 0"
        )));
    }
    if policy
        .transition_distance
        .is_some_and(|value| !value.is_finite() || value < 0.0)
    {
        return Err(SceneDocumentValidationError::new(format!(
            "{path}.mesh_policy.transition_distance must be finite and >= 0"
        )));
    }
    if policy.order.is_some_and(|order| order == 0) {
        return Err(SceneDocumentValidationError::new(format!(
            "{path}.mesh_policy.order must be >= 1"
        )));
    }
    Ok(())
}

fn validate_material_transition(
    path: &str,
    transition: &MaterialTransitionSpecIR,
) -> Result<(), SceneDocumentValidationError> {
    match transition {
        MaterialTransitionSpecIR::MeshRelative { cells, .. } if *cells == 0 => {
            Err(SceneDocumentValidationError::new(format!(
                "{path}.material_transition.cells must be >= 1"
            )))
        }
        MaterialTransitionSpecIR::Metric { width, .. } if !width.is_finite() || *width <= 0.0 => {
            Err(SceneDocumentValidationError::new(format!(
                "{path}.material_transition.width must be finite and > 0"
            )))
        }
        _ => Ok(()),
    }
}

fn validate_material_parameter_field(
    path: &str,
    parameter: MaterialParameterNameIR,
    field: &MaterialParameterFieldIR,
) -> Result<(), SceneDocumentValidationError> {
    field
        .validate_unit(parameter)
        .map_err(|error| SceneDocumentValidationError::new(format!("{path}: {error}")))?;
    match field {
        MaterialParameterFieldIR::Constant { value, .. } => {
            if let Some(number) = value.as_f64() {
                if parameter.is_vector_parameter() {
                    return Err(SceneDocumentValidationError::new(format!(
                        "{path} constant value for {parameter:?} must be a 3-vector"
                    )));
                }
                validate_material_parameter_number(path, parameter, number)?;
            } else if parameter.is_vector_parameter() {
                let Some(arr) = value.as_array().filter(|a| a.len() == 3) else {
                    return Err(SceneDocumentValidationError::new(format!(
                        "{path} constant value for {parameter:?} must be a finite non-zero 3-vector"
                    )));
                };
                let mut vec = [0.0; 3];
                for (i, v) in arr.iter().enumerate() {
                    let Some(num) = v.as_f64().filter(|x| x.is_finite()) else {
                        return Err(SceneDocumentValidationError::new(format!(
                            "{path} constant value[{i}] for {parameter:?} must be finite numeric"
                        )));
                    };
                    vec[i] = num;
                }
                let norm_sq = vec[0] * vec[0] + vec[1] * vec[1] + vec[2] * vec[2];
                if norm_sq <= 1e-24 {
                    return Err(SceneDocumentValidationError::new(format!(
                        "{path} constant vector for {parameter:?} must have norm > 1e-12"
                    )));
                }
            } else {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path} constant value must be numeric"
                )));
            }
        }
        MaterialParameterFieldIR::Linear { base, gradient, .. } => {
            if parameter.is_vector_parameter() {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path} linear field is scalar and cannot be used for {parameter:?}"
                )));
            }
            validate_material_parameter_number(path, parameter, *base)?;
            validate_finite_vec3(&format!("{path}.gradient"), gradient)?;
        }
        MaterialParameterFieldIR::Radial {
            center,
            radius,
            inside,
            outside,
            ..
        } => {
            if parameter.is_vector_parameter() {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path} radial field is scalar and cannot be used for {parameter:?}"
                )));
            }
            validate_finite_vec3(&format!("{path}.center"), center)?;
            if !radius.is_finite() || *radius <= 0.0 {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path}.radius must be finite and > 0"
                )));
            }
            validate_material_parameter_number(path, parameter, *inside)?;
            validate_material_parameter_number(path, parameter, *outside)?;
        }
        MaterialParameterFieldIR::Sampled {
            asset_id,
            component_count,
            unit,
            ..
        } => {
            if asset_id.trim().is_empty() {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path}.asset_id must not be empty"
                )));
            }
            let expected_components = if parameter.is_vector_parameter() { 3 } else { 1 };
            if *component_count != expected_components {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path}.component_count must be {expected_components} for {parameter:?}, got {component_count}"
                )));
            }
            if unit.trim().is_empty() {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path}.unit must not be empty"
                )));
            }
        }
        MaterialParameterFieldIR::Function { .. } => {
            // The planner checks the sampled values against the parameter's range.
            if let Some(Err(error)) = field.compile_function(parameter) {
                return Err(SceneDocumentValidationError::new(format!("{path}: {error}")));
            }
        }
        MaterialParameterFieldIR::SurfaceNormal { .. } => {
            if !parameter.is_vector_parameter() {
                return Err(SceneDocumentValidationError::new(format!(
                    "{path}: surface_normal is a 3-vector field and can only be assigned to a vector parameter (AnisotropyAxis or DmiInterfaceNormal), got {parameter:?}"
                )));
            }
        }
        MaterialParameterFieldIR::VectorFunction { .. } => {
            if let Some(Err(error)) = field.compile_function(parameter) {
                return Err(SceneDocumentValidationError::new(format!("{path}: {error}")));
            }
        }
    }
    Ok(())
}

fn validate_material_parameter_number(
    path: &str,
    parameter: MaterialParameterNameIR,
    value: f64,
) -> Result<(), SceneDocumentValidationError> {
    if !value.is_finite() {
        return Err(SceneDocumentValidationError::new(format!(
            "{path} value must be finite"
        )));
    }
    match parameter {
        MaterialParameterNameIR::Ms if value <= 0.0 => Err(SceneDocumentValidationError::new(
            format!("{path} Ms must be > 0"),
        )),
        MaterialParameterNameIR::Aex
        | MaterialParameterNameIR::AexPerp
        | MaterialParameterNameIR::Alpha
            if value < 0.0 =>
        {
            Err(SceneDocumentValidationError::new(format!(
                "{path} {:?} must be >= 0",
                parameter
            )))
        }
        MaterialParameterNameIR::Tc if value <= 0.0 => Err(SceneDocumentValidationError::new(
            format!("{path} Tc must be > 0 K"),
        )),
        _ => Ok(()),
    }
}

fn validate_finite_vec3(path: &str, vector: &[f64; 3]) -> Result<(), SceneDocumentValidationError> {
    if vector.iter().any(|value| !value.is_finite()) {
        return Err(SceneDocumentValidationError::new(format!(
            "{path} must contain finite values"
        )));
    }
    Ok(())
}

fn validate_coupling_endpoint(
    path: &str,
    endpoint: &CouplingEndpointIR,
    object_ids: &BTreeSet<String>,
    region_owner_by_id: &BTreeMap<String, String>,
    iec: bool,
) -> Result<(), SceneDocumentValidationError> {
    match endpoint {
        CouplingEndpointIR::Object { object } | CouplingEndpointIR::Surface { object, .. } => {
            validate_scene_object_ref(path, object, object_ids)?;
        }
        CouplingEndpointIR::Region { object, region_id } => {
            validate_scene_object_ref(path, object, object_ids)?;
            match region_owner_by_id.get(region_id) {
                Some(owner) if owner == object => {}
                Some(owner) => {
                    return Err(SceneDocumentValidationError::new(format!(
                        "{path} region_id '{}' belongs to owner '{}', not '{}'",
                        region_id, owner, object
                    )));
                }
                None => {
                    return Err(SceneDocumentValidationError::new(format!(
                        "{path} region_id '{}' does not reference an authored object region",
                        region_id
                    )));
                }
            }
        }
    }
    if let CouplingEndpointIR::Surface { selector, .. } = endpoint {
        let normalized = selector.trim().to_ascii_lowercase();
        if normalized.is_empty() {
            return Err(SceneDocumentValidationError::new(format!(
                "{path}.selector must not be empty"
            )));
        }
        let iec_face = iec && (normalized == "auto_facing"
            || normalized.strip_prefix("marker:").is_some_and(|s| !s.trim().is_empty()));
        if !iec_face && !matches!(
            normalized.as_str(),
            "top" | "bottom" | "left" | "right" | "front" | "back"
        ) {
            return Err(SceneDocumentValidationError::new(format!(
                "{path}.selector '{}' is unsupported in v1; use top/bottom/left/right/front/back",
                selector
            )));
        }
    }
    Ok(())
}

fn validate_coupling_parameters(
    index: usize,
    coupling: &CouplingIR,
) -> Result<(), SceneDocumentValidationError> {
    match (&coupling.kind, &coupling.parameters) {
        (
            CouplingKindIR::Exchange,
            CouplingParametersIR::Exchange {
                mode,
                scale,
                inter_exchange,
            },
        ) => {
            if scale.is_some_and(|value| !value.is_finite() || value < 0.0) {
                return Err(SceneDocumentValidationError::new(format!(
                    "couplings[{index}] exchange scale must be finite and >= 0"
                )));
            }
            match mode {
                ExchangeCouplingModeIR::HarmonicMean if inter_exchange.is_some() => {
                    return Err(SceneDocumentValidationError::new(format!(
                        "couplings[{index}] harmonic_mean exchange must not define inter_exchange"
                    )));
                }
                ExchangeCouplingModeIR::Explicit if !inter_exchange.is_some_and(f64::is_finite) => {
                    return Err(SceneDocumentValidationError::new(format!(
                        "couplings[{index}] explicit exchange requires finite inter_exchange"
                    )));
                }
                _ => {}
            }
        }
        (CouplingKindIR::InterlayerExchange, CouplingParametersIR::InterlayerExchangeTable { .. }) => {
            if !matches!(coupling.source, CouplingEndpointIR::Surface { .. })
                || !matches!(coupling.target, CouplingEndpointIR::Surface { .. })
            {
                return Err(SceneDocumentValidationError::new(format!(
                    "couplings[{index}] tabulated IEC endpoints must be surfaces"
                )));
            }
        }
        (CouplingKindIR::Rkky, CouplingParametersIR::Rkky { j1 })
        | (
            CouplingKindIR::InterlayerExchange,
            CouplingParametersIR::InterlayerExchange { j1, .. },
        ) => {
            if !j1.is_finite() {
                return Err(SceneDocumentValidationError::new(format!(
                    "couplings[{index}] J1 must be finite"
                )));
            }
            if !matches!(coupling.source, CouplingEndpointIR::Surface { .. })
                || !matches!(coupling.target, CouplingEndpointIR::Surface { .. })
            {
                return Err(SceneDocumentValidationError::new(format!(
                    "couplings[{index}] rkky/interlayer_exchange endpoints must be surfaces"
                )));
            }
        }
        _ => {
            return Err(SceneDocumentValidationError::new(format!(
                "couplings[{index}] kind and parameters kind must match"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "closed_loop_authoring_tests.rs"]
mod closed_loop_authoring_tests;
