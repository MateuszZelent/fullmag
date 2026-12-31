use crate::{
    MagnetizationAsset, SceneCurrentModulesState, SceneDocument, SceneDocumentValidationError,
    SceneEditorState, SceneFdmDiscretizationState, SceneGeometry, SceneMaterialAsset,
    SceneMeshInterface, SceneMetadata, SceneObject, SceneOutputsState, SceneStudyState,
    ScriptBuilderFdmState, ScriptBuilderGeometryEntry, ScriptBuilderMagneticInteractionEntry,
    ScriptBuilderMagneticInteractionKind, ScriptBuilderMagnetizationState,
    ScriptBuilderMeshInterfaceState, ScriptBuilderPerGeometryMeshState, ScriptBuilderState,
    StudyPipelineNode, Transform3D, validate_scene_document,
};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub struct SceneProblemProjection {
    pub builder: ScriptBuilderState,
    pub rewrite_overrides: Value,
}

pub fn normalize_scene_document_magnetization_assets(scene: &mut SceneDocument) {
    for asset in &mut scene.magnetization_assets {
        *asset = canonicalize_magnetization_asset(asset);
    }
}

pub fn scene_document_from_script_builder(builder: &ScriptBuilderState) -> SceneDocument {
    let mut objects = builder
        .geometries
        .iter()
        .map(scene_object_from_geometry)
        .collect::<Vec<_>>();
    let materials = restore_material_assets(builder, &mut objects);
    let scene_fdm = scene_fdm_from_builder(builder.fdm.as_ref(), &objects);
    let magnetization_assets = builder
        .geometries
        .iter()
        .map(|geometry| magnetization_asset_from_geometry(&geometry.name, &geometry.magnetization))
        .collect::<Vec<_>>();

    let mut spin_torques = builder.spin_torques.clone();
    for (index, torque) in spin_torques.iter_mut().enumerate() {
        torque.ensure_authoring_id(format!("spin-torque:{index}"));
    }
    let mut oersted_fields = builder.oersted_terms.clone();
    for (index, field) in oersted_fields.iter_mut().enumerate() {
        field.ensure_authoring_id(format!("oersted-field:{index}"));
    }

    SceneDocument {
        version: "scene.v2".to_string(),
        revision: builder.revision,
        scene: SceneMetadata {
            id: "scene".to_string(),
            name: "Scene".to_string(),
            source_of_truth: "repo_head".to_string(),
            authoring_schema: "mesh-first-fem.v1".to_string(),
        },
        universe: builder.universe.clone(),
        objects,
        couplings: Vec::new(),
        materials,
        magnetization_assets,
        field_drives: crate::SceneFieldDrivesState {
            drives: builder.field_drives.clone(),
            mask_drives: builder.mask_field_drives.clone(),
        },
        monitors: crate::SceneMonitorState {
            planar: builder.planar_monitors.clone(),
            textures: builder.texture_monitors.clone(),
        },
        selections: Vec::new(),
        magnetization_constraints: Vec::new(),
        current_modules: SceneCurrentModulesState {
            modules: builder.current_modules.clone(),
            excitation_analysis: builder.excitation_analysis.clone(),
        },
        current_transports: builder.current_transports.clone(),
        spin_transports: builder.spin_transports.clone(),
        spin_torques,
        oersted_fields,
        antenna_port_modes: builder.antenna_port_modes.clone(),
        antenna_field_solve_stages: builder.antenna_field_solve_stages.clone(),
        antenna_target_projections: builder.antenna_target_projections.clone(),
        solved_antenna_drives: builder.solved_antenna_drives.clone(),
        antenna_spectrum_requests: builder.antenna_spectrum_requests.clone(),
        elasticity_modules: builder.elasticity_modules.clone(),
        magnetoelastic_modules: builder.magnetoelastic_modules.clone(),
        piezoelectric_modules: builder.piezoelectric_modules.clone(),
        electric_bcs: builder.electric_bcs.clone(),
        acoustic_drives: builder.acoustic_drives.clone(),
        mechanical_bcs: builder.mechanical_bcs.clone(),
        mechanical_interfaces: builder.mechanical_interfaces.clone(),
        mechanical_loads: builder.mechanical_loads.clone(),
        tunnel_barriers: builder.tunnel_barriers.clone(),
        exchange_bias_interfaces: builder.exchange_bias_interfaces.clone(),
        interfacial_anisotropies: builder.interfacial_anisotropies.clone(),
        external_circuits: builder.external_circuits.clone(),
        study: SceneStudyState {
            automatic_mesh: builder.automatic_mesh.clone(),
            shared_domain_mesh_source: builder.shared_domain_mesh_source.clone(),
            interactive_session_requested: builder.interactive_session_requested,
            wait_for_solve: builder.wait_for_solve,
            backend: builder.backend.clone(),
            requested_backend: builder
                .requested_backend
                .clone()
                .or_else(|| builder.backend.clone())
                .unwrap_or_else(|| "auto".to_string()),
            requested_device: builder.requested_device.clone()
                .unwrap_or_else(|| "auto".to_string()),
            requested_precision: builder.requested_precision.clone()
                .unwrap_or_else(|| "double".to_string()),
            requested_mode: builder
                .requested_mode
                .clone()
                .unwrap_or_else(|| "strict".to_string()),
            requested_cpu_threads: builder.cpu_threads,
            compute_resources: builder.compute_resources.clone(),
            parallel_execution: builder.parallel_execution.clone().unwrap_or_default(),
            pbc: Some(builder.pbc.clone()),
            fem_demag_solver_policy: builder.fem_demag_solver_policy.clone(),
            fem_bb_preconditioner: builder.fem_bb_preconditioner,
            fem_magnetization_order: builder.fem_magnetization_order,
            fem_geometry_order: builder.fem_geometry_order,
            fem_p2_formulation: builder.fem_p2_formulation,
            fem_demag_accuracy_contract: builder.fem_demag_accuracy_contract.clone(),
            exchange_enabled: builder.exchange_enabled,
            demag_enabled: builder.demag_enabled,
            demag_realization: builder.demag_realization.clone(),
            fdm: scene_fdm,
            external_field: builder.external_field,
            thermal_noise: Some(builder.thermal_noise.clone()),
            dynamics: builder.dynamics.as_ref().map(|value| Some(value.clone())),
            thermodynamics: builder.thermodynamics.as_ref().map(|value| Some(value.clone())),
            rotated_interfacial_dmi: builder.rotated_interfacial_dmi,
            rotated_interfacial_dmi_object_ids: builder.rotated_interfacial_dmi_object_ids.clone(),
            solver: builder.solver.clone(),
            universe_mesh: builder.universe.clone(),
            shared_domain_mesh: builder.mesh.clone(),
            fem_domain_mesh: builder.fem_domain_mesh.clone(),
            mesh_defaults: builder.mesh.clone(),
            mesh_interfaces: builder
                .mesh_interfaces
                .iter()
                .map(scene_mesh_interface_from_builder)
                .collect(),
            stages: builder
                .stages
                .iter()
                .map(crate::SceneStudyStageState::from_script_builder)
                .collect(),
            study_pipeline: builder.study_pipeline.clone(),
            table_autosave: builder.table_autosave.clone(),
            output_storage: builder.output_storage.clone(),
            execution_profile: builder.execution_profile.clone(),
            execution_layers: builder.execution_layers.clone(),
            initial_state: builder.initial_state.clone(),
            visualization_hint: None,
        },
        outputs: SceneOutputsState::default(),
        editor: SceneEditorState::default(),
        analysis: Default::default(),
    }
}

pub fn scene_document_to_script_builder(
    scene: &SceneDocument,
) -> Result<ScriptBuilderState, SceneDocumentValidationError> {
    let mut normalized_scene = scene.clone();
    normalize_scene_document_study_pipeline_labels(&mut normalized_scene);
    migrate_legacy_fdm_demag_realization(&mut normalized_scene);
    if let Some(storage) = normalized_scene.study.output_storage.as_ref() {
        storage
            .validate()
            .map_err(|errors| SceneDocumentValidationError::new(errors.join("; ")))?;
    }
    validate_scene_document(&normalized_scene)?;
    let materials = scene
        .materials
        .iter()
        .map(|material| (material.id.clone(), material.properties.clone()))
        .collect::<BTreeMap<_, _>>();
    let magnetization_assets = scene
        .magnetization_assets
        .iter()
        .map(|asset| (asset.id.clone(), asset.clone()))
        .collect::<BTreeMap<_, _>>();

    let geometries = crate::scene_solve_objects(scene)
        .map(|object| {
            let material = materials
                .get(&object.material_ref)
                .cloned()
                .ok_or_else(|| {
                    SceneDocumentValidationError::new(format!(
                        "missing material '{}' for object '{}'",
                        object.material_ref, object.id
                    ))
                })?;
            // Mirror the geometry/runtime resolution: an override for the
            // object's primary region replaces the object-level reference.
            let magnetization_ref = scene_object_primary_region_override(object)
                .or(object.magnetization_ref.as_ref())
                .filter(|reference| !reference.trim().is_empty())
                .ok_or_else(|| {
                    SceneDocumentValidationError::new(format!(
                        "missing magnetization reference for object '{}'",
                        object.id
                    ))
                })?;
            let magnetization = magnetization_assets
                .get(magnetization_ref)
                .map(script_builder_magnetization_from_asset)
                .ok_or_else(|| {
                    SceneDocumentValidationError::new(format!(
                        "missing magnetization '{}' for object '{}'",
                        magnetization_ref, object.id
                    ))
                })?;
            if !is_identity_quaternion(object.transform.rotation_quat)
                || !is_identity_scale(object.transform.scale)
            {
                return Err(SceneDocumentValidationError::new(format!(
                    "owner_transform_rotation_scale_unsupported: object '{}' uses rotation or scale that is not represented by the canonical FDM owner-frame lowering",
                    object.id
                )));
            }
            let material_dind = material.dind;
            let material_dbulk = material.dbulk;

            let mut geometry_params = object.geometry.geometry_params.clone();
            strip_translation_fields(&mut geometry_params);
            if !is_zero_vec3(object.transform.translation) {
                insert_translation(&mut geometry_params, object.transform.translation);
            }

            Ok(ScriptBuilderGeometryEntry {
                geometry_name: object.geometry.geometry_name.clone(),
                source_asset: object.geometry.source_asset.clone(),
                name: builder_geometry_name_for_object(object),
                object_id: Some(object.id.clone()),
                region_name: object.region_name.clone(),
                geometry_kind: object.geometry.geometry_kind.clone(),
                geometry_params,
                bounds_min: object.geometry.bounds_min,
                bounds_max: object.geometry.bounds_max,
                material,
                magnetization,
                physics_stack: ensure_object_physics_stack(
                    &object.physics_stack,
                    material_dind,
                    material_dbulk,
                ),
                mesh: object
                    .object_mesh
                    .clone()
                    .or_else(|| object.mesh_override.clone()),
                object_regions: object.regions.clone(),
                allocated_region_ids: object.allocated_region_ids.clone(),
                material_parameter_fields: object.material_parameter_fields.clone(),
                voronoi_fields: object.voronoi_fields.clone(),
                absorbing_boundary: object.absorbing_boundary.clone(),
                visualization_hint: object.visualization_hint.clone(),
            })
        })
        .collect::<Result<Vec<_>, SceneDocumentValidationError>>()?;

    Ok(ScriptBuilderState {
        automatic_mesh: normalized_scene.study.automatic_mesh.clone(),
        shared_domain_mesh_source: normalized_scene.study.shared_domain_mesh_source.clone(),
        interactive_session_requested: normalized_scene.study.interactive_session_requested,
        wait_for_solve: normalized_scene.study.wait_for_solve,
        material_assets: (!scene.materials.is_empty()).then(|| material_assets_metadata(scene)),
        revision: scene.revision,
        backend: normalized_scene.study.backend.clone(),
        requested_backend: Some(normalized_scene.study.requested_backend.clone()),
        requested_device: Some(normalized_scene.study.requested_device.clone()),
        requested_precision: Some(normalized_scene.study.requested_precision.clone()),
        requested_mode: Some(normalized_scene.study.requested_mode.clone()),
        cpu_threads: normalized_scene.study.requested_cpu_threads,
        compute_resources: normalized_scene.study.compute_resources.clone(),
        parallel_execution: Some(normalized_scene.study.parallel_execution.clone()),
        pbc: normalized_scene.study.pbc.clone().flatten(),
        fem_demag_solver_policy: normalized_scene.study.fem_demag_solver_policy.clone(),
        fem_bb_preconditioner: normalized_scene.study.fem_bb_preconditioner,
        fem_magnetization_order: normalized_scene.study.fem_magnetization_order,
        fem_geometry_order: normalized_scene.study.fem_geometry_order,
        fem_p2_formulation: normalized_scene.study.fem_p2_formulation,
        fem_demag_accuracy_contract: normalized_scene.study.fem_demag_accuracy_contract.clone(),
        exchange_enabled: normalized_scene.study.exchange_enabled,
        demag_enabled: normalized_scene.study.demag_enabled,
        demag_realization: normalized_scene.study.demag_realization.clone(),
        fdm: builder_fdm_from_scene(
            normalized_scene.study.fdm.as_ref(),
            &normalized_scene.objects,
        ),
        external_field: normalized_scene.study.external_field,
        thermal_noise: normalized_scene.study.thermal_noise.clone().flatten(),
        dynamics: normalized_scene.study.dynamics.clone().flatten(),
        thermodynamics: normalized_scene.study.thermodynamics.clone().flatten(),
        rotated_interfacial_dmi: normalized_scene.study.rotated_interfacial_dmi,
        rotated_interfacial_dmi_object_ids: normalized_scene.study.rotated_interfacial_dmi_object_ids.clone(),
        solver: normalized_scene.study.solver.clone(),
        mesh: normalized_scene.study.authored_shared_domain_mesh(),
        fem_domain_mesh: normalized_scene.study.fem_domain_mesh.clone(),
        universe: normalized_scene
            .study
            .universe_mesh
            .clone()
            .or_else(|| normalized_scene.universe.clone()),
        domain_frame: None,
        stages: normalized_scene
            .study
            .stages
            .iter()
            .map(crate::SceneStudyStageState::to_script_builder)
            .collect(),
        study_pipeline: normalized_scene.study.study_pipeline.clone(),
        table_autosave: normalized_scene.study.table_autosave.clone(),
        output_storage: normalized_scene.study.output_storage.clone(),
        execution_profile: normalized_scene.study.execution_profile.clone(),
        execution_layers: normalized_scene.study.execution_layers.clone(),
        initial_state: normalized_scene.study.initial_state.clone(),
        geometries,
        mesh_interfaces: normalized_scene
            .study
            .mesh_interfaces
            .iter()
            .map(builder_mesh_interface_from_scene)
            .collect(),
        field_drives: normalized_scene.field_drives.drives.clone(),
        mask_field_drives: normalized_scene.field_drives.mask_drives.clone(),
        planar_monitors: normalized_scene.monitors.planar.clone(),
        texture_monitors: normalized_scene.monitors.textures.clone(),
        current_modules: normalized_scene.current_modules.modules.clone(),
        current_transports: normalized_scene.current_transports.clone(),
        spin_transports: normalized_scene.spin_transports.clone(),
        spin_torques: normalized_scene.spin_torques.clone(),
        oersted_terms: normalized_scene.oersted_fields.clone(),
        antenna_port_modes: normalized_scene.antenna_port_modes.clone(),
        antenna_field_solve_stages: normalized_scene.antenna_field_solve_stages.clone(),
        antenna_target_projections: normalized_scene.antenna_target_projections.clone(),
        solved_antenna_drives: normalized_scene.solved_antenna_drives.clone(),
        antenna_spectrum_requests: normalized_scene.antenna_spectrum_requests.clone(),
        elasticity_modules: normalized_scene.elasticity_modules.clone(),
        magnetoelastic_modules: normalized_scene.magnetoelastic_modules.clone(),
        piezoelectric_modules: normalized_scene.piezoelectric_modules.clone(),
        electric_bcs: normalized_scene.electric_bcs.clone(),
        acoustic_drives: normalized_scene.acoustic_drives.clone(),
        mechanical_bcs: normalized_scene.mechanical_bcs.clone(),
        mechanical_interfaces: normalized_scene.mechanical_interfaces.clone(),
        mechanical_loads: normalized_scene.mechanical_loads.clone(),
        tunnel_barriers: normalized_scene.tunnel_barriers.clone(),
        exchange_bias_interfaces: normalized_scene.exchange_bias_interfaces.clone(),
        interfacial_anisotropies: normalized_scene.interfacial_anisotropies.clone(),
        external_circuits: normalized_scene.external_circuits.clone(),
        excitation_analysis: normalized_scene.current_modules.excitation_analysis.clone(),
    })
}

fn material_assets_metadata(scene: &SceneDocument) -> crate::SceneMaterialAssetsMetadata {
    use crate::MaterialDmiCoefficient::{Bulk, Interfacial};
    use ScriptBuilderMagneticInteractionKind::{BulkDmi, InterfacialDmi};

    let mut inactive_dmi: BTreeMap<String, Vec<_>> = BTreeMap::new();
    let mut active_dmi_without_coefficient: BTreeMap<String, Vec<_>> = BTreeMap::new();
    for object in &scene.objects {
        let Some(material) = scene.materials.iter().find(|entry| entry.id == object.material_ref) else {
            continue;
        };
        for (kind, flag, key, value) in [
            (InterfacialDmi, Interfacial, "dind", material.properties.dind),
            (BulkDmi, Bulk, "dbulk", material.properties.dbulk),
        ] {
            if let Some(entry) = object.physics_stack.iter().rev().find(|entry| entry.kind == kind) {
                if !entry.enabled {
                    inactive_dmi.entry(object.id.clone()).or_default().push(flag);
                } else if value.is_none()
                    && entry.params.as_ref().and_then(|params| params.get(key)).and_then(Value::as_f64) == Some(0.0)
                {
                    active_dmi_without_coefficient.entry(object.id.clone()).or_default().push(flag);
                }
            }
        }
    }
    crate::SceneMaterialAssetsMetadata {
        version: crate::SceneMaterialAssetsVersion::V1,
        materials: scene.materials.clone(),
        assignments: scene.objects.iter().filter(|object| scene.materials.iter().any(|material| material.id == object.material_ref))
            .map(|object| (object.id.clone(),object.material_ref.clone())).collect(),
        object_ids: scene.objects.iter().map(|object| (builder_geometry_name_for_object(object),object.id.clone())).collect(),
        inactive_dmi,
        active_dmi_without_coefficient,
    }
}

fn approx_eq(a: f64, b: f64) -> bool {
    let scale = a.abs().max(b.abs()).max(1.0);
    (a - b).abs() <= 1e-12 * scale
}

fn elasticity_module_matches_properties(
    properties: &crate::ScriptBuilderMaterialState,
    module: &fullmag_ir::ObjectElasticityModuleIR,
    object_id: &str,
) -> bool {
    crate::elasticity_module_ir_matches(&properties.to_source_properties(), module, object_id)
}

fn magnetoelastic_module_matches_properties(
    properties: &crate::ScriptBuilderMaterialState,
    module: &fullmag_ir::ObjectMagnetoelasticModuleIR,
    object_id: &str,
) -> bool {
    let Ok(derived) = properties.to_magnetoelastic_module_ir(object_id) else {
        return false;
    };
    if derived.include_lattice_rotation != module.include_lattice_rotation
        || derived.anisotropy_reference != module.anisotropy_reference
    {
        return false;
    }
    match (&derived.law, &module.law) {
        (
            fullmag_ir::MagnetostrictionLawIR::Isotropic { lambda_s: a, .. },
            fullmag_ir::MagnetostrictionLawIR::Isotropic { lambda_s: b, .. },
        ) => approx_eq(*a, *b),
        (
            fullmag_ir::MagnetostrictionLawIR::Cubic { b1: a1, b2: a2, .. },
            fullmag_ir::MagnetostrictionLawIR::Cubic { b1, b2, .. },
        ) => approx_eq(*a1, *b1) && approx_eq(*a2, *b2),
        (
            fullmag_ir::MagnetostrictionLawIR::Hexagonal {
                b1_pa: a1,
                b2_pa: a2,
                b3_pa: a3,
                b4_pa: a4,
                ..
            },
            fullmag_ir::MagnetostrictionLawIR::Hexagonal {
                b1_pa: b1,
                b2_pa: b2,
                b3_pa: b3,
                b4_pa: b4,
                ..
            },
        ) => approx_eq(*a1, *b1) && approx_eq(*a2, *b2) && approx_eq(*a3, *b3) && approx_eq(*a4, *b4),
        _ => false,
    }
}

fn infer_material_class_from_properties(
    properties: &crate::ScriptBuilderMaterialState,
) -> crate::MaterialClass {
    if properties.has_magnetoelastic_fields() {
        crate::MaterialClass::Magnetoelastic
    } else if !properties.has_magnetic_fields() && properties.has_mechanical_fields() {
        crate::MaterialClass::ElasticSolid
    } else {
        crate::MaterialClass::Ferromagnet
    }
}

fn restore_material_assets(builder: &ScriptBuilderState, objects: &mut [SceneObject]) -> Vec<SceneMaterialAsset> {
    let Some(metadata) = builder.material_assets.as_ref() else {
        return builder.geometries.iter().zip(objects.iter()).map(|(geometry, object)| {
            let mut properties = geometry.material.clone();
            if let Some(el_mod) = builder
                .elasticity_modules
                .iter()
                .find(|module| module.object_id == object.id)
            {
                properties.apply_elasticity_module_ir(el_mod);
            }
            if let Some(mel_mod) = builder
                .magnetoelastic_modules
                .iter()
                .find(|module| module.object_id == object.id)
            {
                properties.apply_magnetoelastic_module_ir(mel_mod);
            }
            let material_class = infer_material_class_from_properties(&properties);
            SceneMaterialAsset {
                id: material_id_for_geometry(&geometry.name),
                name: format!("{} material", geometry.name),
                material_class,
                properties,
                references: Vec::new(),
                source: None,
            }
        }).collect();
    };
    for (geometry,object) in builder.geometries.iter().zip(objects.iter_mut()) {
        if let Some(id) = metadata.object_ids.get(&geometry.name) { object.id = id.clone(); }
    }
    let effective = builder.geometries.iter().zip(objects.iter_mut()).map(|(geometry,object)| {
        let mut properties = geometry.material.clone();
        let original = metadata.assignments.get(&object.id)
            .and_then(|id| metadata.materials.iter().find(|material| &material.id == id));
        if let Some(original) = original {
            use crate::MaterialDmiCoefficient::{Bulk, Interfacial};
            use ScriptBuilderMagneticInteractionKind::{BulkDmi, InterfacialDmi, RotatedInterfacialDmi};

            let inactive = metadata.inactive_dmi.get(&object.id).map(Vec::as_slice).unwrap_or_default();
            let active_without_coefficient = metadata.active_dmi_without_coefficient
                .get(&object.id).map(Vec::as_slice).unwrap_or_default();
            let rotated = geometry.physics_stack.iter().any(|entry| entry.enabled && entry.kind == RotatedInterfacialDmi);
            for (flag, kind, key, effective, saved) in [
                (Interfacial, InterfacialDmi, "dind", &mut properties.dind, original.properties.dind),
                (Bulk, BulkDmi, "dbulk", &mut properties.dbulk, original.properties.dbulk),
            ] {
                let active = geometry.physics_stack.iter().any(|entry| entry.enabled && entry.kind == kind);
                // The generator uses executable zero to retain an enabled module
                // when its catalog copy has no corresponding coefficient.
                if active_without_coefficient.contains(&flag) && *effective == Some(0.0) && active {
                    *effective = None;
                    continue;
                }
                if effective.is_some() || (flag == Interfacial && rotated) || active {
                    continue;
                }
                if inactive.contains(&flag) {
                    *effective = saved;
                    if !object.physics_stack.iter().any(|entry| entry.kind == kind) {
                        object.physics_stack.push(ScriptBuilderMagneticInteractionEntry {
                            kind,
                            enabled: false,
                            params: Some(Value::Object([(key.to_owned(), Value::from(saved.unwrap_or(0.0)))].into_iter().collect())),
                        });
                    }
                } else if saved == Some(0.0) {
                    *effective = saved;
                }
            }
        }
        if let Some(el_mod) = builder
            .elasticity_modules
            .iter()
            .find(|module| module.object_id == object.id)
        {
            if let Some(original) = original.filter(|orig| {
                elasticity_module_matches_properties(&orig.properties, el_mod, &object.id)
            }) {
                properties.copy_mechanical_fields_from(&original.properties);
            } else {
                properties.apply_elasticity_module_ir(el_mod);
            }
        } else if let Some(original) = original {
            if properties.elastic_symmetry.is_none() && original.properties.has_mechanical_fields() {
                properties.copy_mechanical_fields_from(&original.properties);
            }
        }
        if let Some(mel_mod) = builder
            .magnetoelastic_modules
            .iter()
            .find(|module| module.object_id == object.id)
        {
            if let Some(original) = original.filter(|orig| {
                magnetoelastic_module_matches_properties(&orig.properties, mel_mod, &object.id)
            }) {
                properties.copy_magnetoelastic_fields_from(&original.properties);
            } else {
                properties.apply_magnetoelastic_module_ir(mel_mod);
            }
        } else if let Some(original) = original {
            if properties.magnetoelastic_kind.is_none()
                && original.properties.has_magnetoelastic_fields()
            {
                properties.copy_magnetoelastic_fields_from(&original.properties);
            }
        }
        properties
    }).collect::<Vec<_>>();
    let mut materials = metadata.materials.clone();
    // Effective DSL values win. Shared copies remain shared only while equal.
    for original in &metadata.materials {
        let mut assigned = objects.iter().enumerate()
            .filter(|(_,object)| metadata.assignments.get(&object.id) == Some(&original.id))
            .map(|(index,object)| (index,object.id.clone())).collect::<Vec<_>>();
        assigned.sort_by(|a,b| a.1.cmp(&b.1));
        if assigned.is_empty() {
            // Reconcile non-magnetic solid objects assigned to this material when
            // builder.elasticity_modules carries updated effective elasticity values.
            let assigned_solids = metadata
                .assignments
                .iter()
                .filter(|(obj_id, mat_id)| {
                    *mat_id == &original.id && !objects.iter().any(|object| &object.id == *obj_id)
                })
                .map(|(obj_id, _)| obj_id.as_str())
                .collect::<Vec<_>>();
            if let Some(solid_id) = assigned_solids.first() {
                if let Some(el_mod) = builder
                    .elasticity_modules
                    .iter()
                    .find(|module| module.object_id == *solid_id)
                {
                    if !elasticity_module_matches_properties(&original.properties, el_mod, solid_id) {
                        if let Some(material) =
                            materials.iter_mut().find(|material| material.id == original.id)
                        {
                            material.properties.apply_elasticity_module_ir(el_mod);
                        }
                    }
                }
            }
            continue;
        }
        let selected = assigned.iter().find(|(index,_)| effective[*index] == original.properties)
            .or(assigned.first());
        let Some((selected_index,_)) = selected else { continue; };
        let primary_properties = effective[*selected_index].clone();
        if let Some(material) = materials.iter_mut().find(|material| material.id == original.id) { material.properties = primary_properties.clone(); }
        let mut forks: Vec<(crate::ScriptBuilderMaterialState,String)> = Vec::new();
        for (index,object_id) in assigned {
            let properties = &effective[index];
            let id = if properties == &primary_properties { original.id.clone() }
            else if let Some((_,id)) = forks.iter().find(|(candidate,_)| candidate == properties) { id.clone() }
            else {
                use sha2::{Digest,Sha256};
                let digest = Sha256::digest(format!("{}\0{object_id}",original.id).as_bytes());
                let stem = format!("mat:script:{}",digest[..12].iter().map(|byte|format!("{byte:02x}")).collect::<String>());
                let mut id = stem.clone();
                let mut suffix = 1;
                while materials.iter().any(|material| material.id == id) { id = format!("{stem}:{suffix}"); suffix += 1; }
                let mut fork = original.clone(); fork.id = id.clone(); fork.properties = properties.clone();
                materials.push(fork); forks.push((properties.clone(),id.clone())); id
            };
            objects[index].material_ref = id;
        }
    }
    for (index, (geometry, object)) in builder.geometries.iter().zip(objects.iter_mut()).enumerate()
    {
        if metadata.assignments.contains_key(&object.id) { continue; }
        let stem = material_id_for_geometry(&geometry.name);
        let mut id = stem.clone(); let mut suffix = 1;
        while materials.iter().any(|material| material.id == id) { id = format!("{stem}:{suffix}"); suffix += 1; }
        object.material_ref = id.clone();
        let properties = effective[index].clone();
        let material_class = infer_material_class_from_properties(&properties);
        materials.push(SceneMaterialAsset {
            id,
            name: format!("{} material", geometry.name),
            material_class,
            properties,
            references: Vec::new(),
            source: None,
        });
    }
    materials
}

fn migrate_legacy_fdm_demag_realization(scene: &mut SceneDocument) {
    let requested_backend = scene.study.requested_backend.trim().to_ascii_lowercase();
    let backend = scene
        .study
        .backend
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if requested_backend != "fdm" && backend != "fdm" {
        return;
    }
    if scene.study.fdm.is_some() {
        return;
    }
    let Some(strategy) = scene.study.demag_realization.take() else {
        return;
    };
    if !matches!(
        strategy.as_str(),
        "auto" | "single_grid" | "multilayer_convolution"
    ) {
        scene.study.demag_realization = Some(strategy);
        return;
    }
    scene.study.fdm = Some(SceneFdmDiscretizationState {
        grid_shape: None,
        default_cell: None,
        per_object_grid: BTreeMap::new(),
        demag: Some(crate::ScriptBuilderFdmDemagState {
            strategy,
            ..crate::ScriptBuilderFdmDemagState::default()
        }),
        boundary_correction: None,
        boundary_phi_floor: None,
        boundary_delta_min: None,
    });
}

fn validate_stage_builder_numeric_values(
    scene: &SceneDocument,
) -> Result<(), SceneDocumentValidationError> {
    for (index, stage) in scene.study.stages.iter().enumerate() {
        for (field, value) in [
            ("fixed_timestep", &stage.fixed_timestep),
            ("until_seconds", &stage.until_seconds),
            ("torque_tolerance", &stage.torque_tolerance),
            ("energy_tolerance", &stage.energy_tolerance),
            ("eigen_target_frequency", &stage.eigen_target_frequency),
        ] {
            if !scene_stage_f64_is_exportable(value) {
                return Err(SceneDocumentValidationError::new(format!(
                    "study.stages[{index}].{field} must be a finite number"
                )));
            }
        }

        for (field, value) in [
            ("max_steps", &stage.max_steps),
            ("eigen_count", &stage.eigen_count),
        ] {
            if !scene_stage_u64_is_exportable(value) {
                return Err(SceneDocumentValidationError::new(format!(
                    "study.stages[{index}].{field} must be an unsigned integer"
                )));
            }
        }

        if !stage.eigen_k_vector.is_valid_or_empty() {
            return Err(SceneDocumentValidationError::new(format!(
                "study.stages[{index}].eigen_k_vector must be a numeric vector with three finite components"
            )));
        }

        if let Some(adaptive) = stage.adaptive_timestep.as_ref() {
            for (field, value) in [
                ("atol", &adaptive.atol),
                ("rtol", &adaptive.rtol),
                ("dt_initial", &adaptive.dt_initial),
                ("dt_min", &adaptive.dt_min),
                ("dt_max", &adaptive.dt_max),
                ("safety", &adaptive.safety),
                ("growth_limit", &adaptive.growth_limit),
                ("shrink_limit", &adaptive.shrink_limit),
                ("max_spin_rotation", &adaptive.max_spin_rotation),
                ("norm_tolerance", &adaptive.norm_tolerance),
            ] {
                if !scene_stage_f64_is_exportable(value) {
                    return Err(SceneDocumentValidationError::new(format!(
                        "study.stages[{index}].adaptive_timestep.{field} must be a finite number"
                    )));
                }
            }
        }
    }
    Ok(())
}

fn scene_stage_f64_is_exportable(value: &crate::SceneStageF64) -> bool {
    match value {
        crate::SceneStageF64::Number(value) => value.is_finite(),
        crate::SceneStageF64::LegacyText(text) if text.trim().is_empty() => true,
        crate::SceneStageF64::LegacyText(text) => text
            .trim()
            .parse::<f64>()
            .ok()
            .is_some_and(|value| value.is_finite()),
    }
}

fn scene_stage_u64_is_exportable(value: &crate::SceneStageU64) -> bool {
    match value {
        crate::SceneStageU64::Number(_) => true,
        crate::SceneStageU64::LegacyText(text) if text.trim().is_empty() => true,
        crate::SceneStageU64::LegacyText(text) => text.trim().parse::<u64>().is_ok(),
    }
}

fn scene_object_primary_region_id(object: &SceneObject) -> String {
    object
        .region_name
        .clone()
        .unwrap_or_else(|| format!("region:{}", object.id))
}

fn scene_object_primary_region_override(object: &SceneObject) -> Option<&String> {
    object
        .region_overrides
        .get(&scene_object_primary_region_id(object))
        .and_then(|entry| entry.magnetization_ref.as_ref())
}

/// Legacy per-region overrides other than the primary-region magnetization
/// have no canonical DSL representation. Fail closed instead of silently
/// exporting a script without them.
fn reject_unexportable_region_overrides(
    scene: &SceneDocument,
) -> Result<(), SceneDocumentValidationError> {
    for object in &scene.objects {
        let primary = scene_object_primary_region_id(object);
        for (region_id, entry) in &object.region_overrides {
            if region_id != &primary && entry.magnetization_ref.is_some() {
                return Err(SceneDocumentValidationError::new(format!(
                    "scene_document_legacy_region_overrides_not_supported: object '{}' region '{}' must be migrated to authored object regions before script export",
                    object.id, region_id
                )));
            }
        }
    }
    Ok(())
}

pub fn scene_document_to_script_builder_overrides(
    scene: &SceneDocument,
) -> Result<Value, SceneDocumentValidationError> {
    validate_stage_builder_numeric_values(scene)?;
    reject_unexportable_region_overrides(scene)?;
    let builder = scene_document_to_script_builder(scene)?;
    // The solver projection is magnetic-only; script export owns the complete
    // authored inventory, including conductors without magnetic assignments.
    let mut geometries = builder
        .geometries
        .iter()
        .zip(crate::scene_solve_objects(scene))
        .map(|(geometry, object)| {
            let mut value = geometry_override_value(geometry);
            value["object_id"] = Value::String(object.id.clone());
            value["role"] = Value::String(object.role.clone());
            value
        })
        .collect::<Vec<_>>();
    for object in scene.objects.iter().filter(|object| object.role != "magnet") {
        if !is_identity_quaternion(object.transform.rotation_quat)
            || !is_identity_scale(object.transform.scale)
        {
            return Err(SceneDocumentValidationError::new(format!(
                "owner_transform_rotation_scale_unsupported: object '{}' uses rotation or scale that is not represented by the canonical owner-frame lowering",
                object.id
            )));
        }
        let mut geometry_params = object.geometry.geometry_params.clone();
        strip_translation_fields(&mut geometry_params);
        if !is_zero_vec3(object.transform.translation) {
            insert_translation(&mut geometry_params, object.transform.translation);
        }
        let mut value = serde_json::json!({
            "name": builder_geometry_name_for_object(object),
            "object_id": object.id,
            "role": object.role,
            "visualization_hint": object.visualization_hint,
            "geometry_kind": object.geometry.geometry_kind,
            "source_asset": object.geometry.source_asset,
            "geometry_params": geometry_params,
            "bounds_min": object.geometry.bounds_min,
            "bounds_max": object.geometry.bounds_max,
            "mesh": object.object_mesh.as_ref().or(object.mesh_override.as_ref())
                .map(geometry_mesh_override_value),
        });
        if let Some(key) = &object.geometry.geometry_name {
            value["geometry_name"] = Value::String(key.clone());
        }
        geometries.push(value);
    }
    let mut overrides = serde_json::json!({
        "material_assets": builder.material_assets.as_ref(),
        "runtime_selection": {
            "backend": scene.study.requested_backend,
            "device": scene.study.requested_device,
            "precision": scene.study.requested_precision,
            "mode": scene.study.requested_mode,
            "cpu_threads": scene.study.requested_cpu_threads,
            "parallel_execution": scene.study.parallel_execution,
            "fem_demag_solver_policy": scene.study.fem_demag_solver_policy,
            "fem_bb_preconditioner": scene.study.fem_bb_preconditioner,
            "fem_magnetization_order": scene.study.fem_magnetization_order,
            "fem_geometry_order": scene.study.fem_geometry_order,
            "fem_demag_accuracy_contract": scene.study.fem_demag_accuracy_contract,
            "explicit_selection": scene.study.requested_backend != "auto"
                || scene.study.requested_device != "auto"
                || scene.study.requested_precision != "double"
                || scene.study.requested_mode != "strict"
                || scene.study.requested_cpu_threads.is_some()
                || scene.study.parallel_execution
                    != fullmag_ir::ParallelExecutionPolicyIR::default(),
        },
        "pbc": builder.pbc,
        "exchange_enabled": builder.exchange_enabled,
        "demag_enabled": builder.demag_enabled,
        "demag_realization": builder.demag_realization,
        "fdm": builder
            .fdm
            .as_ref()
            .map(|fdm| serde_json::to_value(fdm).unwrap_or(Value::Null))
            .unwrap_or(Value::Null),
        "external_field": builder.external_field
            .map(|value| serde_json::json!([value[0], value[1], value[2]]))
            .unwrap_or(Value::Null),
        "thermal_noise": builder.thermal_noise,
        "dynamics": builder.dynamics,
        "thermodynamics": builder.thermodynamics,
        "rotated_interfacial_dmi_object_ids": builder.rotated_interfacial_dmi_object_ids,
        "rotated_interfacial_dmi": builder.rotated_interfacial_dmi
            .map(Value::from)
            .unwrap_or(Value::Null),
        "solver": solver_override_value(&builder.solver),
        "fem_domain_mesh": builder.fem_domain_mesh,
        "mesh": {
            "algorithm_2d": builder.mesh.algorithm_2d,
            "algorithm_3d": builder.mesh.algorithm_3d,
            "size_mode": builder.mesh.size_mode.clone().map(Value::String).unwrap_or(Value::Null),
            "hmax": parse_optional_text_f64_or_auto(&builder.mesh.hmax),
            "hmin": parse_optional_text_f64(&builder.mesh.hmin),
            "maximum_element_size": builder.mesh.maximum_element_size.as_deref().map(parse_optional_text_f64_or_auto).unwrap_or(Value::Null),
            "minimum_element_size": builder.mesh.minimum_element_size.as_deref().map(parse_optional_text_f64).unwrap_or(Value::Null),
            // Null is "not authored": the Python rewriter keeps the loaded order.
            "order": builder.mesh.order.map(Value::from).unwrap_or(Value::Null),
            "calibrate_for": builder.mesh.calibrate_for.clone().map(Value::String).unwrap_or(Value::Null),
            "size_preset": builder.mesh.size_preset.clone().map(Value::String).unwrap_or(Value::Null),
            "size_factor": builder.mesh.size_factor,
            "size_from_curvature": builder.mesh.size_from_curvature,
            "curvature_factor": builder.mesh.curvature_factor.as_deref().map(parse_optional_text_f64).unwrap_or(Value::Null),
            "growth_rate": parse_optional_text_f64(&builder.mesh.growth_rate),
            "maximum_element_growth_rate": builder.mesh.maximum_element_growth_rate.as_deref().map(parse_optional_text_f64).unwrap_or(Value::Null),
            "narrow_regions": builder.mesh.narrow_regions,
            "narrow_region_resolution": builder.mesh.narrow_region_resolution.as_deref().map(parse_optional_text_f64).unwrap_or(Value::Null),
            "resolved_size_from_curvature": builder.mesh.resolved_size_from_curvature.map(Value::from).unwrap_or(Value::Null),
            "resolved_narrow_regions": builder.mesh.resolved_narrow_regions.map(Value::from).unwrap_or(Value::Null),
            "resolved_growth_rate": builder.mesh.resolved_growth_rate.as_deref().map(parse_optional_text_f64).unwrap_or(Value::Null),
            "smoothing_steps": builder.mesh.smoothing_steps,
            "optimize": string_or_null(&builder.mesh.optimize),
            "optimize_iterations": builder.mesh.optimize_iterations,
            "compute_quality": builder.mesh.compute_quality,
            "per_element_quality": builder.mesh.per_element_quality,
            "interface_hmax": builder.mesh.interface_hmax.as_deref().map(parse_optional_text_f64).unwrap_or(Value::Null),
            "interface_thickness": builder.mesh.interface_thickness.as_deref().map(parse_optional_text_f64).unwrap_or(Value::Null),
            "transition_distance": builder.mesh.transition_distance.as_deref().map(parse_transition_distance_value).unwrap_or(Value::Null),
            "transition_growth": builder.mesh.transition_growth.as_deref().map(parse_optional_text_f64).unwrap_or(Value::Null),
            "adaptive_mesh": if !builder.mesh.adaptive_enabled {
                Value::Null
            } else {
                serde_json::json!({
                    "enabled": builder.mesh.adaptive_enabled,
                    "policy": builder.mesh.adaptive_policy,
                    "indicator": builder.mesh.adaptive_indicator.as_ref(),
                    "target_quantity": builder.mesh.adaptive_target_quantity.as_ref(),
                    "convergence_metric": builder.mesh.adaptive_convergence_metric.as_ref(),
                    "theta": builder.mesh.adaptive_theta,
                    "h_min": parse_optional_text_f64(&builder.mesh.adaptive_h_min),
                    "h_max": parse_optional_text_f64(&builder.mesh.adaptive_h_max),
                    "max_passes": builder.mesh.adaptive_max_passes,
                    "error_tolerance": parse_optional_text_f64(&builder.mesh.adaptive_error_tolerance),
                })
            },
        },
        "mesh_interfaces": scene
            .study
            .mesh_interfaces
            .iter()
            .map(|interface| serde_json::json!({
                "interface_id": interface.interface_id,
                "owner_a": interface.owner_a,
                "owner_b": interface.owner_b,
                "config": geometry_mesh_override_value(&interface.config),
            }))
            .collect::<Vec<_>>(),
        "universe": builder.universe.as_ref().map(|universe| serde_json::json!({
            "mode": universe.mode,
            "size": universe.size,
            "center": universe.center,
            "padding": universe.padding,
            "airbox_hmax": universe.airbox_hmax,
            "airbox_hmin": universe.airbox_hmin,
            "airbox_growth_rate": universe.airbox_growth_rate,
            "airbox_grading": universe.airbox_grading,
            "airbox_curvature_factor": universe.airbox_curvature_factor,
            "airbox_narrow_region_resolution": universe.airbox_narrow_region_resolution,
        })).unwrap_or(Value::Null),
        "stages": builder.stages.iter().map(|stage| {
            let mut stage_override = serde_json::json!({
                "kind": stage.kind,
                "entrypoint_kind": stage.entrypoint_kind,
                "integrator": string_or_null(&stage.integrator),
                "fixed_timestep": parse_optional_text_f64(&stage.fixed_timestep),
                "adaptive_timestep": stage.adaptive_timestep.as_ref().map(adaptive_timestep_override_value).unwrap_or(Value::Null),
                "until_seconds": parse_optional_text_f64(&stage.until_seconds),
                "relax_algorithm": string_or_null(&stage.relax_algorithm),
                "torque_tolerance": parse_optional_text_f64(&stage.torque_tolerance),
                "energy_tolerance": parse_optional_text_f64(&stage.energy_tolerance),
                "max_steps": parse_optional_text_u64(&stage.max_steps),
                "eigen_count": parse_optional_text_u64(&stage.eigen_count),
                "eigen_target_frequency": parse_optional_text_f64(&stage.eigen_target_frequency),
                "eigen_k_vector": parse_optional_text_vec3(&stage.eigen_k_vector),
                "eigen_target": string_or_null(&stage.eigen_target),
                "eigen_include_demag": stage.eigen_include_demag,
                "eigen_equilibrium_source": if stage.eigen_equilibrium_source.is_empty() {
                    stage.extra.get("equilibrium_source").cloned().unwrap_or(Value::Null)
                } else {
                    string_or_null(&stage.eigen_equilibrium_source)
                },
                "eigen_equilibrium_artifact": stage.extra.get("eigen_equilibrium_artifact")
                    .filter(|value| value.as_str().is_some_and(|text| !text.is_empty()))
                    .or_else(|| stage.extra.get("equilibrium_artifact")),
                "frequency_equilibrium_source": stage.extra.get("frequency_equilibrium_source")
                    .filter(|value| value.as_str().is_some_and(|text| !text.is_empty()))
                    .or_else(|| stage.extra.get("equilibrium_source")),
                "frequency_equilibrium_artifact": stage.extra.get("frequency_equilibrium_artifact")
                    .filter(|value| value.as_str().is_some_and(|text| !text.is_empty()))
                    .or_else(|| stage.extra.get("equilibrium_artifact")),
                "eigen_normalization": string_or_null(&stage.eigen_normalization),
            });
            let stage_fields = stage_override
                .as_object_mut()
                .expect("script builder stage overrides are an object");
            for key in [
                "interactive_session_requested",
                "wait_for_solve",
                "eigen_solver_rtol",
                "eigen_solver_max_outer_iterations",
                "eigen_solver_max_linear_iterations",
                "mechanics",
                "elastic_rtol",
                "mechanical_solver",
                "mechanical_scheme",
                "mechanical_dt",
                "rho_inf",
                "mechanical_layout",
                "kinematics",
                "newton_max_iterations",
                "newton_rtol",
                "newton_atol",
                "load_steps",
                "eigen_include_mechanics",
                "eigen_equilibrium_mechanics",
                "eigen_mechanical_damping_policy",
                "frequency_include_mechanics",
                "frequency_equilibrium_mechanics",
                "frequency_mechanical_damping_policy",
                "frequency_damping_policy",
                "include_mechanics",
                "mechanical_damping_policy",
                "equilibrium_mechanics",
            ] {
                if let Some(value) = stage.extra.get(key) {
                    stage_fields.insert(key.to_string(), value.clone());
                }
            }
            // Keep parity with the Python SceneDocument adapter
            // (`builder_overrides_from_scene_document`): first-class eigen
            // fields are always emitted; fields carried in `extra` are emitted
            // only when present so the rewriter keeps loaded values otherwise.
            stage_fields.insert(
                "eigen_damping_policy".to_string(),
                string_or_null(&stage.eigen_damping_policy),
            );
            stage_fields.insert(
                "eigen_spin_wave_bc".to_string(),
                string_or_null(&stage.eigen_spin_wave_bc),
            );
            stage_fields.insert(
                "eigen_spin_wave_bc_config".to_string(),
                stage
                    .eigen_spin_wave_bc_config
                    .clone()
                    .filter(Value::is_object)
                    .unwrap_or(Value::Null),
            );
            // Stage autosave mirrors the Python adapter: always present, and
            // null explicitly clears a loaded stage policy.
            stage_fields.insert(
                "autosave".to_string(),
                stage.extra.get("autosave").cloned().unwrap_or(Value::Null),
            );
            for key in [
                "eigen_operator",
                "bdmm_harmonics",
                "bdmm_thickness_modes",
                "eigen_frequency_min",
                "eigen_frequency_max",
                "eigen_k_path",
                "eigen_magnetostatic_bc",
                "stage_id",
                "record_electrical",
                "per_layer_magnetization",
                "dc_bias_current",
                "circuit_id",
                "mode",
                "schedule",
                "settle_policy",
                "stop_on_breakdown_ratio",
                "record_per_layer_magnetization",
                "currents_a",
                "transient_discard_s",
                "window_duration_s",
                "record_psd",
                "record_vortex_core",
                "frequencies_hz",
                "rf_power_dbm",
                "field_vector_T",
                "field_schedule_t",
                "transient_cycles",
                "average_cycles",
                "lockin_demodulation",
                "record_spatial_fft_snapshots",
            ] {
                if let Some(value) = stage.extra.get(key) {
                    stage_fields.insert(key.to_string(), value.clone());
                }
            }
            stage_override
        }).collect::<Vec<_>>(),
        "study_pipeline": builder.study_pipeline.as_ref().map(|document| {
            serde_json::to_value(document).unwrap_or(Value::Null)
        }).unwrap_or(Value::Null),
        "table_autosave": builder.table_autosave.as_ref().map(|table| {
            serde_json::to_value(table).unwrap_or(Value::Null)
        }).unwrap_or(Value::Null),
        // Presence is authoritative in the Python rewriter: null clears the
        // loaded output storage, and the drive list replaces loaded drives.
        "output_storage": builder.output_storage.as_ref().map(|storage| {
            serde_json::to_value(storage).unwrap_or(Value::Null)
        }).unwrap_or(Value::Null),
        "field_drives": builder.field_drives.iter()
            .map(|drive| serde_json::to_value(drive).unwrap_or(Value::Null))
            .collect::<Vec<_>>(),
        // Replaces the loaded mask antennas, as for regional drives.
        "mask_field_drives": builder.mask_field_drives.iter()
            .map(|drive| serde_json::to_value(drive).unwrap_or(Value::Null))
            .collect::<Vec<_>>(),
        "initial_state": builder.initial_state.as_ref().map(|initial_state| serde_json::json!({
            "magnet_name": initial_state.magnet_name,
            "source_path": initial_state.source_path,
            "format": initial_state.format,
            "dataset": initial_state.dataset,
            "sample_index": initial_state.sample_index,
        })).unwrap_or(Value::Null),
        "geometries": geometries,
        "couplings": scene
            .couplings
            .iter()
            .map(|coupling| serde_json::to_value(coupling).unwrap_or(Value::Null))
            .collect::<Vec<_>>(),
        "planar_monitors": builder.planar_monitors,
        "texture_monitors": builder.texture_monitors,
        "selections": scene.selections,
        "magnetization_constraints": scene.magnetization_constraints,
        "current_modules": builder.current_modules.iter().map(|module| serde_json::json!({
            "kind": module.kind,
            "name": module.name,
            "solver": module.solver,
            "air_box_factor": module.air_box_factor,
            "antenna_kind": module.antenna_kind,
            "antenna_params": module.antenna_params,
            "drive": {
                "current_a": module.drive.current_a,
                "frequency_hz": module.drive.frequency_hz,
                "phase_rad": module.drive.phase_rad,
                "waveform": module.drive.waveform,
            },
        })).chain(builder.current_transports.iter()
            .map(|transport| serde_json::to_value(transport).expect("validated current transport is serializable")))
            .collect::<Vec<_>>(),
        "current_transports": builder.current_transports.iter()
            .map(|transport| serde_json::to_value(transport).unwrap_or(Value::Null))
            .collect::<Vec<_>>(),
        "spin_transports": builder.spin_transports.iter()
            .map(|transport| serde_json::to_value(transport).unwrap_or(Value::Null))
            .collect::<Vec<_>>(),
        "spin_torques": builder.spin_torques.iter()
            .map(spin_torque_override_value)
            .collect::<Vec<_>>(),
        "oersted_terms": builder.oersted_terms.iter()
            .map(oersted_override_value)
            .collect::<Vec<_>>(),
        "antenna_port_modes": builder.antenna_port_modes.iter()
            .map(|mode| serde_json::to_value(mode).unwrap_or(Value::Null))
            .collect::<Vec<_>>(),
        "antenna_field_solve_stages": builder.antenna_field_solve_stages.iter()
            .map(|stage| serde_json::to_value(stage).unwrap_or(Value::Null))
            .collect::<Vec<_>>(),
        "antenna_target_projections": builder.antenna_target_projections.iter()
            .map(|projection| serde_json::to_value(projection).unwrap_or(Value::Null))
            .collect::<Vec<_>>(),
        "solved_antenna_drives": builder.solved_antenna_drives.iter()
            .map(|drive| serde_json::to_value(drive).unwrap_or(Value::Null))
            .collect::<Vec<_>>(),
        "antenna_spectrum_requests": builder.antenna_spectrum_requests.iter()
            .map(|request| serde_json::to_value(request).unwrap_or(Value::Null))
            .collect::<Vec<_>>(),
        "elasticity_modules": scene.elasticity_modules.iter()
            .map(|module| serde_json::to_value(module).unwrap_or(Value::Null))
            .collect::<Vec<_>>(),
        "magnetoelastic_modules": scene.magnetoelastic_modules.iter()
            .map(|module| serde_json::to_value(module).unwrap_or(Value::Null))
            .collect::<Vec<_>>(),
        "piezoelectric_modules": scene.piezoelectric_modules,
        "electric_bcs": scene.electric_bcs,
        "acoustic_drives": scene.acoustic_drives.iter()
            .map(|drive| serde_json::to_value(drive).unwrap_or(Value::Null))
            .collect::<Vec<_>>(),
        "mechanical_bcs": scene.mechanical_bcs.iter()
            .map(|bc| serde_json::to_value(bc).unwrap_or(Value::Null))
            .collect::<Vec<_>>(),
        "mechanical_loads": scene.mechanical_loads,
        "mechanical_interfaces": scene.mechanical_interfaces.iter()
            .map(|iface| serde_json::to_value(iface).unwrap_or(Value::Null))
            .collect::<Vec<_>>(),
        "tunnel_barriers": scene.tunnel_barriers.iter()
            .map(|item| serde_json::to_value(item).unwrap_or(Value::Null))
            .collect::<Vec<_>>(),
        "exchange_bias_interfaces": scene.exchange_bias_interfaces.iter()
            .map(|item| serde_json::to_value(item).unwrap_or(Value::Null))
            .collect::<Vec<_>>(),
        "interfacial_anisotropies": scene.interfacial_anisotropies.iter()
            .map(|item| serde_json::to_value(item).unwrap_or(Value::Null))
            .collect::<Vec<_>>(),
        "external_circuits": scene.external_circuits.iter()
            .map(|item| serde_json::to_value(item).unwrap_or(Value::Null))
            .collect::<Vec<_>>(),
        "excitation_analysis": builder.excitation_analysis.as_ref().map(|analysis| serde_json::json!({
            "source": analysis.source,
            "method": analysis.method,
            "propagation_axis": analysis.propagation_axis,
            "k_max_rad_per_m": analysis.k_max_rad_per_m,
            "samples": analysis.samples,
        })).unwrap_or(Value::Null),
    });
    for (key, value) in [
        ("interactive_session_requested", builder.interactive_session_requested),
        ("wait_for_solve", builder.wait_for_solve),
    ] {
        if let Some(value) = value {
            overrides[key] = Value::Bool(value);
        }
    }
    if let Some(formulation) = scene.study.fem_p2_formulation {
        overrides["runtime_selection"]["fem_p2_formulation"] = serde_json::json!(formulation);
    }
    if scene.study.thermal_noise.is_none() {
        overrides.as_object_mut().expect("script builder overrides are an object")
            .remove("thermal_noise");
    }
    if scene.study.dynamics.is_none() {
        overrides
            .as_object_mut()
            .expect("script builder overrides are an object")
            .remove("dynamics");
    }
    if scene.study.thermodynamics.is_none() {
        overrides
            .as_object_mut()
            .expect("script builder overrides are an object")
            .remove("thermodynamics");
    }
    if scene.study.pbc.is_none() {
        overrides
            .as_object_mut()
            .expect("script builder overrides are an object")
            .remove("pbc");
    }
    if let Some(resources) = builder.compute_resources.as_ref() {
        overrides["compute_resources"] =
            serde_json::to_value(resources).expect("compute resources are serializable");
    }
    if let Some(profile) = builder.execution_profile.as_ref() {
        overrides["execution_profile"] =
            serde_json::to_value(profile).expect("execution profile is serializable");
    }
    if !builder.execution_layers.is_empty() {
        overrides["execution_layers"] = serde_json::to_value(&builder.execution_layers)
            .expect("execution layers are serializable");
    }
    if let Some(source) = scene.study.shared_domain_mesh_source.as_ref() {
        overrides["shared_domain_mesh_source"] = serde_json::to_value(source)
            .expect("shared domain source is serializable");
    }
    if !builder.mesh.periodic_pair_ids.is_empty() {
        overrides["mesh"]["periodic_pair_ids"] = serde_json::json!(builder.mesh.periodic_pair_ids);
    }
    for key in ["algorithm_2d", "algorithm_3d", "compute_quality", "per_element_quality"] {
        if overrides["mesh"][key].is_null() {
            overrides["mesh"].as_object_mut().expect("mesh override").remove(key);
        }
    }
    Ok(overrides)
}

fn spin_torque_override_value(torque: &crate::SceneSpinTorque) -> Value {
    let mut value = serde_json::to_value(torque).unwrap_or(Value::Null);
    let strip_id = matches!(
        torque,
        crate::SceneSpinTorque::Known(crate::KnownSceneSpinTorque::ZhangLi {
            formula_version: crate::ZhangLiFormulaVersion::LegacyFullmagV0,
            ..
        })
    ) || matches!(
        torque,
        crate::SceneSpinTorque::Known(crate::KnownSceneSpinTorque::Slonczewski {
            formula_version: crate::SlonczewskiFormulaVersion::LegacyFullmagV0,
            ..
        })
    );
    if strip_id {
        if let Value::Object(entry) = &mut value {
            entry.remove("id");
        }
    }
    value
}

fn oersted_override_value(field: &crate::SceneOerstedField) -> Value {
    serde_json::to_value(field).unwrap_or(Value::Null)
}

fn solver_override_value(solver: &crate::ScriptBuilderSolverState) -> Value {
    let mut value = Map::new();
    value.insert("integrator".to_string(), string_or_null(&solver.integrator));
    value.insert(
        "demag_interval_s".to_string(),
        parse_optional_text_f64(&solver.demag_interval_s),
    );
    if !solver.fixed_timestep.trim().is_empty() {
        value.insert(
            "fixed_timestep".to_string(),
            parse_optional_text_f64(&solver.fixed_timestep),
        );
    } else if let Some(adaptive) = solver.adaptive_timestep.as_ref() {
        value.insert(
            "adaptive_timestep".to_string(),
            adaptive_timestep_override_value(adaptive),
        );
    } else if [
        &solver.dt_initial,
        &solver.dt_min,
        &solver.dt_max,
        &solver.max_err,
    ]
    .iter()
    .any(|entry| !entry.trim().is_empty())
    {
        value.insert(
            "dt_initial".to_string(),
            parse_optional_text_f64(&solver.dt_initial),
        );
        value.insert(
            "dt_min".to_string(),
            parse_optional_text_f64(&solver.dt_min),
        );
        value.insert(
            "dt_max".to_string(),
            parse_optional_text_f64(&solver.dt_max),
        );
        value.insert(
            "max_err".to_string(),
            parse_optional_text_f64(&solver.max_err),
        );
    }
    value.insert(
        "relax".to_string(),
        serde_json::json!({
            "algorithm": string_or_null(&solver.relax_algorithm),
            "torque_tolerance": parse_optional_text_f64(&solver.torque_tolerance),
            "energy_tolerance": parse_optional_text_f64(&solver.energy_tolerance),
            "max_steps": parse_optional_text_u64(&solver.max_relax_steps),
        }),
    );
    Value::Object(value)
}

fn adaptive_timestep_override_value(adaptive: &crate::ScriptBuilderAdaptiveTimestepState) -> Value {
    serde_json::json!({
        "tolerance_mode": adaptive.tolerance_mode,
        "atol": parse_optional_text_f64(&adaptive.atol),
        "rtol": parse_optional_text_f64(&adaptive.rtol),
        "dt_initial": parse_optional_text_f64(&adaptive.dt_initial),
        "dt_min": parse_optional_text_f64(&adaptive.dt_min),
        "dt_max": parse_optional_text_f64(&adaptive.dt_max),
        "safety": parse_optional_text_f64(&adaptive.safety),
        "growth_limit": parse_optional_text_f64(&adaptive.growth_limit),
        "shrink_limit": parse_optional_text_f64(&adaptive.shrink_limit),
        "max_spin_rotation": parse_optional_text_f64(&adaptive.max_spin_rotation),
        "norm_tolerance": parse_optional_text_f64(&adaptive.norm_tolerance),
    })
}

fn scene_mesh_interface_from_builder(
    interface: &ScriptBuilderMeshInterfaceState,
) -> SceneMeshInterface {
    SceneMeshInterface {
        interface_id: interface.interface_id.clone(),
        owner_a: interface.owner_a.clone(),
        owner_b: interface.owner_b.clone(),
        config: interface.config.clone(),
    }
}

fn builder_mesh_interface_from_scene(
    interface: &SceneMeshInterface,
) -> ScriptBuilderMeshInterfaceState {
    ScriptBuilderMeshInterfaceState {
        interface_id: interface.interface_id.clone(),
        owner_a: interface.owner_a.clone(),
        owner_b: interface.owner_b.clone(),
        config: interface.config.clone(),
    }
}

pub fn normalize_scene_document_study_pipeline_labels(scene: &mut SceneDocument) {
    if let Some(document) = &mut scene.study.study_pipeline {
        normalize_study_pipeline_node_labels(&mut document.nodes);
    }
}

fn normalize_study_pipeline_node_labels(nodes: &mut [StudyPipelineNode]) {
    for node in nodes {
        match node {
            StudyPipelineNode::Primitive(node) => {
                if node.label.trim().is_empty() {
                    node.label = node.id.clone();
                }
            }
            StudyPipelineNode::Macro(node) => {
                if node.label.trim().is_empty() {
                    node.label = node.id.clone();
                }
            }
            StudyPipelineNode::Group(node) => {
                if node.label.trim().is_empty() {
                    node.label = node.id.clone();
                }
                normalize_study_pipeline_node_labels(&mut node.children);
            }
            StudyPipelineNode::Sweep(node) => {
                if node.label.trim().is_empty() {
                    node.label = node.id.clone();
                }
                normalize_study_pipeline_node_labels(&mut node.children);
            }
        }
    }
}

pub fn scene_document_problem_projection(
    scene: &SceneDocument,
) -> Result<SceneProblemProjection, SceneDocumentValidationError> {
    let builder = scene_document_to_script_builder(scene)?;
    let rewrite_overrides = scene_document_to_script_builder_overrides(scene)?;
    Ok(SceneProblemProjection {
        builder,
        rewrite_overrides,
    })
}

fn geometry_override_value(geo: &ScriptBuilderGeometryEntry) -> Value {
    let mut map = Map::new();
    map.insert("name".to_string(), Value::String(geo.name.clone()));
    if let Some(key) = &geo.geometry_name {
        map.insert("geometry_name".to_string(), Value::String(key.clone()));
    }
    map.insert(
        "region_name".to_string(),
        geo.region_name
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "geometry_kind".to_string(),
        Value::String(geo.geometry_kind.clone()),
    );
    map.insert("geometry_params".to_string(), geo.geometry_params.clone());
    if let Some(reference) = &geo.source_asset {
        map.insert("source_asset".to_string(), serde_json::to_value(reference).unwrap());
    }
    map.insert("visualization_hint".to_string(), serde_json::json!(geo.visualization_hint));
    map.insert(
        "bounds_min".to_string(),
        serde_json::to_value(geo.bounds_min).unwrap_or(Value::Null),
    );
    map.insert(
        "bounds_max".to_string(),
        serde_json::to_value(geo.bounds_max).unwrap_or(Value::Null),
    );
    let mut material_map = Map::new();
    material_map.insert(
        "Ms".to_string(),
        serde_json::to_value(geo.material.ms).unwrap_or(Value::Null),
    );
    material_map.insert(
        "Aex".to_string(),
        serde_json::to_value(geo.material.aex).unwrap_or(Value::Null),
    );
    material_map.insert(
        "alpha".to_string(),
        serde_json::to_value(geo.material.alpha).unwrap_or(Value::Null),
    );
    material_map.insert(
        "Dind".to_string(),
        serde_json::to_value(geo.material.dind).unwrap_or(Value::Null),
    );
    material_map.insert(
        "Dbulk".to_string(),
        serde_json::to_value(geo.material.dbulk).unwrap_or(Value::Null),
    );
    if let Some(ku1) = geo.material.ku1 {
        material_map.insert("Ku1".to_string(), Value::from(ku1));
    }
    if let Some(ku2) = geo.material.ku2 {
        material_map.insert("Ku2".to_string(), Value::from(ku2));
    }
    if let Some(kc1) = geo.material.kc1 {
        material_map.insert("Kc1".to_string(), Value::from(kc1));
    }
    if let Some(kc2) = geo.material.kc2 {
        material_map.insert("Kc2".to_string(), Value::from(kc2));
    }
    if let Some(kc3) = geo.material.kc3 {
        material_map.insert("Kc3".to_string(), Value::from(kc3));
    }
    for (key, value) in [
        ("density_kg_m3", geo.material.density_kg_m3),
        ("youngs_modulus_pa", geo.material.youngs_modulus_pa),
        ("poissons_ratio", geo.material.poissons_ratio),
        ("c11_pa", geo.material.c11_pa),
        ("c12_pa", geo.material.c12_pa),
        ("c44_pa", geo.material.c44_pa),
        ("c13_pa", geo.material.c13_pa),
        ("c33_pa", geo.material.c33_pa),
        ("c14_pa", geo.material.c14_pa),
        ("c22_pa", geo.material.c22_pa),
        ("c23_pa", geo.material.c23_pa),
        ("c55_pa", geo.material.c55_pa),
        ("c66_pa", geo.material.c66_pa),
        (
            "mechanical_damping_eta_m_per_s",
            geo.material.mechanical_damping_eta_m_per_s,
        ),
        ("b1_j_m3", geo.material.b1_j_m3),
        ("b2_j_m3", geo.material.b2_j_m3),
        ("b3_j_m3", geo.material.b3_j_m3),
        ("b4_j_m3", geo.material.b4_j_m3),
        ("lambda_s", geo.material.lambda_s),
        ("lambda_100", geo.material.lambda_100),
        ("lambda_111", geo.material.lambda_111),
    ] {
        if let Some(v) = value {
            material_map.insert(key.to_string(), Value::from(v));
        }
    }
    if let Some(sym) = geo.material.elastic_symmetry {
        material_map.insert(
            "elastic_symmetry".to_string(),
            serde_json::to_value(sym).unwrap_or(Value::Null),
        );
    }
    if let Some(voigt) = geo.material.voigt_21_pa {
        material_map.insert(
            "voigt_21_pa".to_string(),
            serde_json::to_value(voigt).unwrap_or(Value::Null),
        );
    }
    if let Some(rot) = geo.material.crystal_rotation_so3 {
        material_map.insert(
            "crystal_rotation_so3".to_string(),
            serde_json::to_value(rot).unwrap_or(Value::Null),
        );
    }
    if let Some(ref damping) = geo.material.mechanical_damping {
        material_map.insert(
            "mechanical_damping".to_string(),
            serde_json::to_value(damping).unwrap_or(Value::Null),
        );
    }
    if let Some(kind) = geo.material.magnetoelastic_kind {
        material_map.insert(
            "magnetoelastic_kind".to_string(),
            serde_json::to_value(kind).unwrap_or(Value::Null),
        );
    }
    if let Some(aniso_ref) = geo.material.anisotropy_reference {
        material_map.insert(
            "anisotropy_reference".to_string(),
            serde_json::to_value(aniso_ref).unwrap_or(Value::Null),
        );
    }
    if let Some(rot) = geo.material.include_lattice_rotation {
        material_map.insert("include_lattice_rotation".to_string(), Value::Bool(rot));
    }
    map.insert("material".to_string(), Value::Object(material_map));
    map.insert(
        "absorbing_boundary".to_string(),
        serde_json::to_value(&geo.absorbing_boundary).unwrap_or(Value::Null),
    );
    map.insert(
        "magnetization".to_string(),
        serde_json::json!({
            "kind": geo.magnetization.kind,
            "value": geo.magnetization.value,
            "seed": geo.magnetization.seed,
            "source_path": geo.magnetization.source_path,
            "source_format": geo.magnetization.source_format,
            "dataset": geo.magnetization.dataset,
            "sample_index": geo.magnetization.sample_index,
            "mapping": geo.magnetization.mapping,
            "texture_transform": geo.magnetization.texture_transform,
            "preset_kind": geo.magnetization.preset_kind,
            "preset_params": geo.magnetization.preset_params,
            "preset_version": geo.magnetization.preset_version,
            "ui_label": geo.magnetization.ui_label,
        }),
    );
    map.insert(
        "physics_stack".to_string(),
        Value::Array(
            geo.physics_stack
                .iter()
                .map(|interaction| {
                    serde_json::json!({
                        "kind": interaction.kind,
                        "enabled": interaction.enabled,
                        "params": interaction.params,
                    })
                })
                .collect(),
        ),
    );
    map.insert(
        "mesh".to_string(),
        geo.mesh
            .as_ref()
            .map(geometry_mesh_override_value)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "object_regions".to_string(),
        serde_json::to_value(&geo.object_regions).unwrap_or_else(|_| Value::Array(Vec::new())),
    );
    map.insert(
        "allocated_region_ids".to_string(),
        serde_json::to_value(&geo.allocated_region_ids)
            .unwrap_or_else(|_| Value::Array(Vec::new())),
    );
    map.insert(
        "material_parameter_fields".to_string(),
        serde_json::to_value(&geo.material_parameter_fields)
            .unwrap_or_else(|_| Value::Array(Vec::new())),
    );
    map.insert(
        "voronoi_fields".to_string(),
        serde_json::to_value(&geo.voronoi_fields).unwrap_or_else(|_| Value::Array(Vec::new())),
    );
    Value::Object(map)
}

fn geometry_mesh_override_value(mesh: &ScriptBuilderPerGeometryMeshState) -> Value {
    let mut map = Map::new();
    map.insert("mode".to_string(), Value::String(mesh.mode.clone()));
    map.insert(
        "size_mode".to_string(),
        mesh.size_mode
            .as_ref()
            .map(|value| Value::String(value.clone()))
            .unwrap_or(Value::Null),
    );
    map.insert(
        "hmax".to_string(),
        parse_optional_text_f64_or_auto(&mesh.hmax),
    );
    map.insert("hmin".to_string(), parse_optional_text_f64(&mesh.hmin));
    map.insert(
        "maximum_element_size".to_string(),
        mesh.maximum_element_size
            .as_deref()
            .map(parse_optional_text_f64_or_auto)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "minimum_element_size".to_string(),
        mesh.minimum_element_size
            .as_deref()
            .map(parse_optional_text_f64)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "calibrate_for".to_string(),
        mesh.calibrate_for
            .as_ref()
            .map(|value| Value::String(value.clone()))
            .unwrap_or(Value::Null),
    );
    map.insert(
        "size_preset".to_string(),
        mesh.size_preset
            .as_ref()
            .map(|value| Value::String(value.clone()))
            .unwrap_or(Value::Null),
    );
    map.insert(
        "mesh_strategy".to_string(),
        mesh.mesh_strategy
            .as_ref()
            .map(|value| Value::String(value.clone()))
            .unwrap_or(Value::Null),
    );
    map.insert(
        "order".to_string(),
        serde_json::to_value(mesh.order).unwrap_or(Value::Null),
    );
    map.insert(
        "through_thickness_elements".to_string(),
        serde_json::to_value(mesh.through_thickness_elements).unwrap_or(Value::Null),
    );
    map.insert(
        "through_thickness_distribution".to_string(),
        mesh.through_thickness_distribution
            .as_ref()
            .map(|value| Value::String(value.clone()))
            .unwrap_or(Value::Null),
    );
    map.insert(
        "through_thickness_element_ratio".to_string(),
        serde_json::to_value(mesh.through_thickness_element_ratio).unwrap_or(Value::Null),
    );
    map.insert(
        "through_thickness_symmetric".to_string(),
        serde_json::to_value(mesh.through_thickness_symmetric).unwrap_or(Value::Null),
    );
    map.insert(
        "sweep_face_meshing".to_string(),
        mesh.sweep_face_meshing
            .as_ref()
            .map(|value| Value::String(value.clone()))
            .unwrap_or(Value::Null),
    );
    map.insert(
        "topology".to_string(),
        mesh.topology
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "sweep_direction".to_string(),
        mesh.sweep_direction
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "element_family".to_string(),
        mesh.element_family
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "transition_policy".to_string(),
        mesh.transition_policy
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "exact_layer_count".to_string(),
        serde_json::to_value(mesh.exact_layer_count).unwrap_or(Value::Null),
    );
    map.insert(
        "source".to_string(),
        mesh.source
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "algorithm_2d".to_string(),
        serde_json::to_value(mesh.algorithm_2d).unwrap_or(Value::Null),
    );
    map.insert(
        "algorithm_3d".to_string(),
        serde_json::to_value(mesh.algorithm_3d).unwrap_or(Value::Null),
    );
    map.insert(
        "size_factor".to_string(),
        serde_json::to_value(mesh.size_factor).unwrap_or(Value::Null),
    );
    map.insert(
        "size_from_curvature".to_string(),
        serde_json::to_value(mesh.size_from_curvature).unwrap_or(Value::Null),
    );
    map.insert(
        "curvature_factor".to_string(),
        mesh.curvature_factor
            .as_deref()
            .map(parse_optional_text_f64)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "growth_rate".to_string(),
        parse_optional_text_f64(&mesh.growth_rate),
    );
    map.insert(
        "maximum_element_growth_rate".to_string(),
        mesh.maximum_element_growth_rate
            .as_deref()
            .map(parse_optional_text_f64)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "narrow_regions".to_string(),
        serde_json::to_value(mesh.narrow_regions).unwrap_or(Value::Null),
    );
    map.insert(
        "narrow_region_resolution".to_string(),
        mesh.narrow_region_resolution
            .as_deref()
            .map(parse_optional_text_f64)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "resolved_size_from_curvature".to_string(),
        mesh.resolved_size_from_curvature
            .map(Value::from)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "resolved_narrow_regions".to_string(),
        mesh.resolved_narrow_regions
            .map(Value::from)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "resolved_growth_rate".to_string(),
        mesh.resolved_growth_rate
            .as_deref()
            .map(parse_optional_text_f64)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "smoothing_steps".to_string(),
        serde_json::to_value(mesh.smoothing_steps).unwrap_or(Value::Null),
    );
    map.insert(
        "optimize".to_string(),
        mesh.optimize
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "optimize_iterations".to_string(),
        serde_json::to_value(mesh.optimize_iterations).unwrap_or(Value::Null),
    );
    map.insert(
        "compute_quality".to_string(),
        serde_json::to_value(mesh.compute_quality).unwrap_or(Value::Null),
    );
    map.insert(
        "per_element_quality".to_string(),
        serde_json::to_value(mesh.per_element_quality).unwrap_or(Value::Null),
    );
    map.insert(
        "bulk_hmax".to_string(),
        mesh.bulk_hmax
            .as_deref()
            .map(parse_optional_text_f64)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "bulk_hmin".to_string(),
        mesh.bulk_hmin
            .as_deref()
            .map(parse_optional_text_f64)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "interface_hmax".to_string(),
        mesh.interface_hmax
            .as_deref()
            .map(parse_optional_text_f64)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "interface_thickness".to_string(),
        mesh.interface_thickness
            .as_deref()
            .map(parse_optional_text_f64)
            .unwrap_or(Value::Null),
    );
    let edge_hmax = mesh
        .edge_hmax
        .as_deref()
        .map(parse_optional_text_f64)
        .unwrap_or(Value::Null);
    map.insert("edge_hmax".to_string(), edge_hmax.clone());
    map.insert("edge_maximum_element_size".to_string(), edge_hmax);
    map.insert(
        "edge_thickness".to_string(),
        mesh.edge_thickness
            .as_deref()
            .map(parse_optional_text_f64)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "edge_transition_distance".to_string(),
        mesh.edge_transition_distance
            .as_deref()
            .map(parse_transition_distance_value)
            .unwrap_or(Value::Null),
    );
    let corner_hmax = mesh
        .corner_hmax
        .as_deref()
        .map(parse_optional_text_f64)
        .unwrap_or(Value::Null);
    map.insert("corner_hmax".to_string(), corner_hmax.clone());
    map.insert("corner_maximum_element_size".to_string(), corner_hmax);
    map.insert(
        "corner_extent".to_string(),
        mesh.corner_extent
            .as_deref()
            .map(parse_optional_text_f64)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "corner_transition_distance".to_string(),
        mesh.corner_transition_distance
            .as_deref()
            .map(parse_transition_distance_value)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "transition_distance".to_string(),
        mesh.transition_distance
            .as_deref()
            .map(parse_transition_distance_value)
            .unwrap_or(Value::Null),
    );
    map.insert(
        "transition_growth".to_string(),
        serde_json::to_value(mesh.transition_growth).unwrap_or(Value::Null),
    );
    if let Some(thickness) = mesh.boundary_layer_thickness.as_deref() {
        map.insert(
            "boundary_layer_thickness".to_string(),
            parse_optional_text_f64(thickness),
        );
    }
    if let Some(count) = mesh.boundary_layer_count {
        map.insert("boundary_layer_count".to_string(), Value::from(count));
    }
    if let Some(stretching) = mesh.boundary_layer_stretching {
        map.insert(
            "boundary_layer_stretching".to_string(),
            serde_json::to_value(stretching).unwrap_or(Value::Null),
        );
    }
    if !mesh.boundary_layer_target_surface_selectors.is_empty() {
        map.insert(
            "boundary_layer_target_surface_selectors".to_string(),
            Value::Array(mesh.boundary_layer_target_surface_selectors.clone()),
        );
    }
    if !mesh.boundary_layer_target_surface_tags.is_empty() {
        map.insert(
            "boundary_layer_target_surface_tags".to_string(),
            serde_json::to_value(&mesh.boundary_layer_target_surface_tags).unwrap_or(Value::Null),
        );
    }
    if !mesh.boundary_layer_target_curve_selectors.is_empty() {
        map.insert(
            "boundary_layer_target_curve_selectors".to_string(),
            Value::Array(mesh.boundary_layer_target_curve_selectors.clone()),
        );
    }
    if !mesh.boundary_layer_target_curve_tags.is_empty() {
        map.insert(
            "boundary_layer_target_curve_tags".to_string(),
            serde_json::to_value(&mesh.boundary_layer_target_curve_tags).unwrap_or(Value::Null),
        );
    }
    map.insert(
        "size_fields".to_string(),
        Value::Array(
            mesh.size_fields
                .iter()
                .map(|field| {
                    serde_json::json!({
                        "kind": field.kind,
                        "params": field.params,
                    })
                })
                .collect(),
        ),
    );
    map.insert(
        "operations".to_string(),
        Value::Array(
            mesh.operations
                .iter()
                .map(|operation| {
                    serde_json::json!({
                        "kind": operation.kind,
                        "params": operation.params,
                    })
                })
                .collect(),
        ),
    );
    map.insert(
        "build_requested".to_string(),
        Value::Bool(mesh.build_requested),
    );
    Value::Object(map)
}

fn scene_object_from_geometry(geometry: &ScriptBuilderGeometryEntry) -> SceneObject {
    let (geometry_params, translation) = split_top_level_translation(&geometry.geometry_params);
    SceneObject {
        id: geometry.object_id.clone().unwrap_or_else(|| geometry.name.clone()),
        name: geometry.name.clone(),
        role: "magnet".to_string(),
        geometry: SceneGeometry {
            geometry_name: geometry.geometry_name.clone(),
            source_asset: geometry.source_asset.clone(),
            geometry_kind: geometry.geometry_kind.clone(),
            geometry_params,
            bounds_min: geometry.bounds_min,
            bounds_max: geometry.bounds_max,
        },
        transform: Transform3D {
            translation,
            ..Transform3D::default()
        },
        material_ref: material_id_for_geometry(&geometry.name),
        region_name: geometry.region_name.clone(),
        magnetization_ref: Some(magnetization_id_for_geometry(&geometry.name)),
        region_overrides: BTreeMap::new(),
        physics_stack: ensure_object_physics_stack(
            &geometry.physics_stack,
            geometry.material.dind,
            geometry.material.dbulk,
        ),
        object_mesh: geometry.mesh.clone(),
        mesh_override: geometry.mesh.clone(),
        regions: geometry.object_regions.clone(),
        allocated_region_ids: geometry.allocated_region_ids.clone(),
        material_parameter_fields: geometry.material_parameter_fields.clone(),
        voronoi_fields: geometry.voronoi_fields.clone(),
        absorbing_boundary: geometry.absorbing_boundary.clone(),
        visualization_hint: geometry.visualization_hint.clone(),
        notes: None,
        visible: true,
        locked: false,
        tags: Vec::new(),
    }
}

fn scene_fdm_from_builder(
    fdm: Option<&ScriptBuilderFdmState>,
    objects: &[SceneObject],
) -> Option<SceneFdmDiscretizationState> {
    let fdm = fdm?;
    let per_object_grid = fdm
        .per_magnet
        .iter()
        .map(|(magnet_name, grid)| {
            let object_id = objects
                .iter()
                .find(|object| object.name == *magnet_name)
                .map(|object| object.id.clone())
                .unwrap_or_else(|| magnet_name.clone());
            (object_id, grid.clone())
        })
        .collect();
    Some(SceneFdmDiscretizationState {
        grid_shape: None,
        default_cell: fdm.default_cell,
        per_object_grid,
        demag: fdm.demag.clone(),
        boundary_correction: fdm.boundary_correction.clone(),
        boundary_phi_floor: fdm.boundary_phi_floor,
        boundary_delta_min: fdm.boundary_delta_min,
    })
}

fn builder_fdm_from_scene(
    fdm: Option<&SceneFdmDiscretizationState>,
    objects: &[SceneObject],
) -> Option<ScriptBuilderFdmState> {
    let fdm = fdm?;
    let per_magnet = fdm
        .per_object_grid
        .iter()
        .map(|(object_id, grid)| {
            let magnet_name = objects
                .iter()
                .find(|object| object.id == *object_id)
                .map(builder_geometry_name_for_object)
                .unwrap_or_else(|| object_id.clone());
            (magnet_name, grid.clone())
        })
        .collect();
    Some(ScriptBuilderFdmState {
        default_cell: fdm.default_cell,
        per_magnet,
        demag: fdm.demag.clone(),
        boundary_correction: fdm.boundary_correction.clone(),
        boundary_phi_floor: fdm.boundary_phi_floor,
        boundary_delta_min: fdm.boundary_delta_min,
    })
}

const INTERACTION_ORDER: [ScriptBuilderMagneticInteractionKind; 9] = [
    ScriptBuilderMagneticInteractionKind::Exchange,
    ScriptBuilderMagneticInteractionKind::Demag,
    ScriptBuilderMagneticInteractionKind::InterfacialDmi,
    ScriptBuilderMagneticInteractionKind::RotatedInterfacialDmi,
    ScriptBuilderMagneticInteractionKind::BulkDmi,
    ScriptBuilderMagneticInteractionKind::UniaxialAnisotropy,
    ScriptBuilderMagneticInteractionKind::CubicAnisotropy,
    ScriptBuilderMagneticInteractionKind::Elasticity,
    ScriptBuilderMagneticInteractionKind::Magnetoelastic,
];

fn ensure_object_physics_stack(
    raw: &[ScriptBuilderMagneticInteractionEntry],
    material_dind: Option<f64>,
    material_dbulk: Option<f64>,
) -> Vec<ScriptBuilderMagneticInteractionEntry> {
    let mut normalized: Vec<ScriptBuilderMagneticInteractionEntry> = Vec::new();
    for entry in raw {
        upsert_interaction(
            &mut normalized,
            normalize_interaction_entry(entry, material_dind, material_dbulk),
        );
    }
    if !normalized
        .iter()
        .any(|entry| entry.kind == ScriptBuilderMagneticInteractionKind::Exchange)
    {
        upsert_interaction(
            &mut normalized,
            ScriptBuilderMagneticInteractionEntry {
                kind: ScriptBuilderMagneticInteractionKind::Exchange,
                enabled: true,
                params: None,
            },
        );
    }
    if !normalized
        .iter()
        .any(|entry| entry.kind == ScriptBuilderMagneticInteractionKind::Demag)
    {
        upsert_interaction(
            &mut normalized,
            ScriptBuilderMagneticInteractionEntry {
                kind: ScriptBuilderMagneticInteractionKind::Demag,
                enabled: true,
                params: None,
            },
        );
    }
    if material_dind.is_some_and(|value| value != 0.0)
        && !normalized
            .iter()
            .any(|entry| entry.kind == ScriptBuilderMagneticInteractionKind::InterfacialDmi)
    {
        upsert_interaction(
            &mut normalized,
            normalize_interaction_entry(
                &ScriptBuilderMagneticInteractionEntry {
                    kind: ScriptBuilderMagneticInteractionKind::InterfacialDmi,
                    enabled: true,
                    params: None,
                },
                material_dind,
                None,
            ),
        );
    }
    if material_dbulk.is_some_and(|value| value != 0.0)
        && !normalized
            .iter()
            .any(|entry| entry.kind == ScriptBuilderMagneticInteractionKind::BulkDmi)
    {
        upsert_interaction(
            &mut normalized,
            normalize_interaction_entry(
                &ScriptBuilderMagneticInteractionEntry {
                    kind: ScriptBuilderMagneticInteractionKind::BulkDmi,
                    enabled: true,
                    params: None,
                },
                None,
                material_dbulk,
            ),
        );
    }
    INTERACTION_ORDER
        .iter()
        .filter_map(|kind| normalized.iter().find(|entry| entry.kind == *kind).cloned())
        .collect()
}

fn normalize_interaction_entry(
    entry: &ScriptBuilderMagneticInteractionEntry,
    material_dind: Option<f64>,
    material_dbulk: Option<f64>,
) -> ScriptBuilderMagneticInteractionEntry {
    match entry.kind {
        ScriptBuilderMagneticInteractionKind::Exchange => ScriptBuilderMagneticInteractionEntry {
            kind: ScriptBuilderMagneticInteractionKind::Exchange,
            enabled: entry.enabled,
            params: None,
        },
        ScriptBuilderMagneticInteractionKind::Demag => ScriptBuilderMagneticInteractionEntry {
            kind: ScriptBuilderMagneticInteractionKind::Demag,
            enabled: entry.enabled,
            params: None,
        },
        ScriptBuilderMagneticInteractionKind::InterfacialDmi => {
            let mut params = params_map(entry.params.as_ref());
            let dind = params
                .get("dind")
                .and_then(Value::as_f64)
                .or(material_dind)
                .unwrap_or(1e-3);
            let interface_normal =
                normalize_unit_axis3(params.get("interface_normal"), [0.0, 0.0, 1.0]);
            params.insert("dind".to_string(), Value::from(dind));
            params.insert(
                "interface_normal".to_string(),
                Value::Array(interface_normal.into_iter().map(Value::from).collect()),
            );
            ScriptBuilderMagneticInteractionEntry {
                kind: ScriptBuilderMagneticInteractionKind::InterfacialDmi,
                enabled: entry.enabled,
                params: Some(Value::Object(params)),
            }
        }
        ScriptBuilderMagneticInteractionKind::RotatedInterfacialDmi => {
            let mut params = params_map(entry.params.as_ref());
            let d = params.get("d").and_then(Value::as_f64).unwrap_or(3.0e-3);
            params.insert("d".to_string(), Value::from(d));
            ScriptBuilderMagneticInteractionEntry {
                kind: ScriptBuilderMagneticInteractionKind::RotatedInterfacialDmi,
                enabled: entry.enabled,
                params: Some(Value::Object(params)),
            }
        }
        ScriptBuilderMagneticInteractionKind::BulkDmi => {
            let mut params = params_map(entry.params.as_ref());
            let dbulk = params
                .get("dbulk")
                .and_then(Value::as_f64)
                .or(material_dbulk)
                .unwrap_or(1e-3);
            params.insert("dbulk".to_string(), Value::from(dbulk));
            ScriptBuilderMagneticInteractionEntry {
                kind: ScriptBuilderMagneticInteractionKind::BulkDmi,
                enabled: entry.enabled,
                params: Some(Value::Object(params)),
            }
        }
        ScriptBuilderMagneticInteractionKind::UniaxialAnisotropy => {
            let mut params = params_map(entry.params.as_ref());
            let ku1 = params.get("ku1").and_then(Value::as_f64).unwrap_or(0.0);
            let ku2 = params.get("ku2").and_then(Value::as_f64).unwrap_or(0.0);
            let axis = normalize_axis3(params.get("axis"));
            params.insert("ku1".to_string(), Value::from(ku1));
            params.insert("ku2".to_string(), Value::from(ku2));
            params.insert(
                "axis".to_string(),
                Value::Array(axis.into_iter().map(Value::from).collect()),
            );
            ScriptBuilderMagneticInteractionEntry {
                kind: ScriptBuilderMagneticInteractionKind::UniaxialAnisotropy,
                enabled: entry.enabled,
                params: Some(Value::Object(params)),
            }
        }
        ScriptBuilderMagneticInteractionKind::CubicAnisotropy => {
            let mut params = params_map(entry.params.as_ref());
            let kc1 = params.get("kc1").and_then(Value::as_f64).unwrap_or(0.0);
            let kc2 = params.get("kc2").and_then(Value::as_f64).unwrap_or(0.0);
            let kc3 = params.get("kc3").and_then(Value::as_f64).unwrap_or(0.0);
            let (axis1, axis2) =
                normalize_cubic_axes3(params.get("axis1"), params.get("axis2"));
            params.insert("kc1".to_string(), Value::from(kc1));
            params.insert("kc2".to_string(), Value::from(kc2));
            params.insert("kc3".to_string(), Value::from(kc3));
            params.insert(
                "axis1".to_string(),
                Value::Array(axis1.into_iter().map(Value::from).collect()),
            );
            params.insert(
                "axis2".to_string(),
                Value::Array(axis2.into_iter().map(Value::from).collect()),
            );
            ScriptBuilderMagneticInteractionEntry {
                kind: ScriptBuilderMagneticInteractionKind::CubicAnisotropy,
                enabled: entry.enabled,
                params: Some(Value::Object(params)),
            }
        }
        ScriptBuilderMagneticInteractionKind::Elasticity => ScriptBuilderMagneticInteractionEntry {
            kind: ScriptBuilderMagneticInteractionKind::Elasticity,
            enabled: entry.enabled,
            params: Some(Value::Object(params_map(entry.params.as_ref()))),
        },
        ScriptBuilderMagneticInteractionKind::Magnetoelastic => {
            ScriptBuilderMagneticInteractionEntry {
                kind: ScriptBuilderMagneticInteractionKind::Magnetoelastic,
                enabled: entry.enabled,
                params: Some(Value::Object(params_map(entry.params.as_ref()))),
            }
        }
    }
}

fn params_map(value: Option<&Value>) -> Map<String, Value> {
    match value {
        Some(Value::Object(map)) => map.clone(),
        _ => Map::new(),
    }
}

fn normalize_axis3(value: Option<&Value>) -> [f64; 3] {
    match value {
        Some(Value::Array(values)) if values.len() == 3 => [
            values[0].as_f64().unwrap_or(0.0),
            values[1].as_f64().unwrap_or(0.0),
            values[2].as_f64().unwrap_or(1.0),
        ],
        _ => [0.0, 0.0, 1.0],
    }
}

fn normalize_unit_axis3(value: Option<&Value>, fallback: [f64; 3]) -> [f64; 3] {
    let raw = match value {
        Some(Value::Array(values)) if values.len() == 3 => [
            values[0].as_f64().unwrap_or(fallback[0]),
            values[1].as_f64().unwrap_or(fallback[1]),
            values[2].as_f64().unwrap_or(fallback[2]),
        ],
        _ => fallback,
    };
    if !raw.iter().all(|component| component.is_finite()) {
        return fallback;
    }
    let norm = (raw[0] * raw[0] + raw[1] * raw[1] + raw[2] * raw[2]).sqrt();
    if norm <= 1e-12 {
        fallback
    } else {
        [raw[0] / norm, raw[1] / norm, raw[2] / norm]
    }
}

fn normalize_cubic_axes3(
    raw_axis1: Option<&Value>,
    raw_axis2: Option<&Value>,
) -> ([f64; 3], [f64; 3]) {
    let c1 = normalize_unit_axis3(raw_axis1, [1.0, 0.0, 0.0]);
    let mut c2 = normalize_unit_axis3(raw_axis2, [0.0, 1.0, 0.0]);
    let dot = c1[0] * c2[0] + c1[1] * c2[1] + c1[2] * c2[2];
    if dot.abs() >= 1e-6 {
        let proj = [
            c2[0] - dot * c1[0],
            c2[1] - dot * c1[1],
            c2[2] - dot * c1[2],
        ];
        let norm = (proj[0] * proj[0] + proj[1] * proj[1] + proj[2] * proj[2]).sqrt();
        if norm > 1e-12 {
            c2 = [proj[0] / norm, proj[1] / norm, proj[2] / norm];
        } else {
            let candidate = if c1[0].abs() < 0.9 {
                [1.0, 0.0, 0.0]
            } else {
                [0.0, 1.0, 0.0]
            };
            let cross = [
                c1[1] * candidate[2] - c1[2] * candidate[1],
                c1[2] * candidate[0] - c1[0] * candidate[2],
                c1[0] * candidate[1] - c1[1] * candidate[0],
            ];
            let cross_norm =
                (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
            c2 = [
                cross[0] / cross_norm,
                cross[1] / cross_norm,
                cross[2] / cross_norm,
            ];
        }
    }
    (c1, c2)
}

fn upsert_interaction(
    entries: &mut Vec<ScriptBuilderMagneticInteractionEntry>,
    next: ScriptBuilderMagneticInteractionEntry,
) {
    if let Some(index) = entries.iter().position(|entry| entry.kind == next.kind) {
        entries[index] = next;
    } else {
        entries.push(next);
    }
}

pub(crate) fn builder_geometry_name_for_object(object: &SceneObject) -> String {
    if object.name.trim().is_empty() {
        object.id.clone()
    } else {
        object.name.trim().to_string()
    }
}

fn material_id_for_geometry(name: &str) -> String {
    format!("mat:{name}")
}

fn magnetization_id_for_geometry(name: &str) -> String {
    format!("mag:{name}")
}

fn magnetization_asset_from_geometry(
    name: &str,
    magnetization: &ScriptBuilderMagnetizationState,
) -> MagnetizationAsset {
    let normalized = canonicalize_script_builder_magnetization(magnetization);
    MagnetizationAsset {
        id: magnetization_id_for_geometry(name),
        name: format!("{} magnetization", name),
        kind: normalized.kind,
        value: normalized.value,
        seed: normalized.seed,
        source_path: normalized.source_path,
        source_format: normalized.source_format,
        dataset: normalized.dataset,
        sample_index: normalized.sample_index,
        mapping: normalized.mapping.unwrap_or_default(),
        texture_transform: normalized.texture_transform.unwrap_or_default(),
        preset_kind: normalized.preset_kind,
        preset_params: normalized.preset_params,
        preset_version: normalized.preset_version,
        ui_label: normalized.ui_label,
    }
}

fn script_builder_magnetization_from_asset(
    asset: &MagnetizationAsset,
) -> ScriptBuilderMagnetizationState {
    canonicalize_script_builder_magnetization(&ScriptBuilderMagnetizationState {
        kind: asset.kind.clone(),
        value: asset.value.clone(),
        seed: asset.seed,
        source_path: asset.source_path.clone(),
        source_format: asset.source_format.clone(),
        dataset: asset.dataset.clone(),
        sample_index: asset.sample_index,
        mapping: Some(asset.mapping.clone()),
        texture_transform: Some(asset.texture_transform.clone()),
        preset_kind: asset.preset_kind.clone(),
        preset_params: asset.preset_params.clone(),
        preset_version: asset.preset_version,
        ui_label: asset.ui_label.clone(),
    })
}

fn normalize_vec3(value: Option<&Vec<f64>>, fallback: [f64; 3]) -> Vec<f64> {
    let values = value.filter(|values| values.len() >= 3);
    vec![
        values
            .and_then(|values| values.first().copied())
            .unwrap_or(fallback[0]),
        values
            .and_then(|values| values.get(1).copied())
            .unwrap_or(fallback[1]),
        values
            .and_then(|values| values.get(2).copied())
            .unwrap_or(fallback[2]),
    ]
}

fn preset_params_object(value: Option<&Value>) -> Option<&Map<String, Value>> {
    value.and_then(Value::as_object)
}

fn preset_direction_params(
    preset_params: Option<&Value>,
    legacy_value: Option<&Vec<f64>>,
) -> Value {
    let direction = preset_params_object(preset_params)
        .and_then(|params| params.get("direction"))
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .take(3)
                .map(|value| value.as_f64().unwrap_or(0.0))
                .collect::<Vec<_>>()
        })
        .filter(|values| values.len() == 3);
    serde_json::json!({
        "direction": direction.unwrap_or_else(|| normalize_vec3(legacy_value, [1.0, 0.0, 0.0])),
    })
}

fn preset_random_seed_params(preset_params: Option<&Value>, legacy_seed: Option<u64>) -> Value {
    let seed = preset_params_object(preset_params)
        .and_then(|params| params.get("seed"))
        .and_then(Value::as_u64)
        .or(legacy_seed)
        .unwrap_or(1);
    serde_json::json!({ "seed": seed })
}

fn canonicalize_script_builder_magnetization(
    magnetization: &ScriptBuilderMagnetizationState,
) -> ScriptBuilderMagnetizationState {
    let normalized_kind = if magnetization.kind == "file"
        && (magnetization.dataset.is_some() || magnetization.sample_index.is_some())
    {
        "sampled"
    } else {
        magnetization.kind.as_str()
    };
    match normalized_kind {
        "uniform" => ScriptBuilderMagnetizationState {
            kind: "preset_texture".to_string(),
            value: None,
            seed: None,
            source_path: None,
            source_format: None,
            dataset: None,
            sample_index: None,
            mapping: Some(magnetization.mapping.clone().unwrap_or_default()),
            texture_transform: Some(magnetization.texture_transform.clone().unwrap_or_default()),
            preset_kind: Some("uniform".to_string()),
            preset_params: Some(preset_direction_params(
                magnetization.preset_params.as_ref(),
                magnetization.value.as_ref(),
            )),
            preset_version: Some(magnetization.preset_version.unwrap_or(1)),
            ui_label: Some(
                magnetization
                    .ui_label
                    .clone()
                    .unwrap_or_else(|| "Uniform".to_string()),
            ),
        },
        "random" | "random_seeded" => ScriptBuilderMagnetizationState {
            kind: "preset_texture".to_string(),
            value: None,
            seed: None,
            source_path: None,
            source_format: None,
            dataset: None,
            sample_index: None,
            mapping: Some(magnetization.mapping.clone().unwrap_or_default()),
            texture_transform: Some(magnetization.texture_transform.clone().unwrap_or_default()),
            preset_kind: Some("random".to_string()),
            preset_params: Some(preset_random_seed_params(
                magnetization.preset_params.as_ref(),
                magnetization.seed,
            )),
            preset_version: Some(magnetization.preset_version.unwrap_or(1)),
            ui_label: Some(
                magnetization
                    .ui_label
                    .clone()
                    .unwrap_or_else(|| "Random".to_string()),
            ),
        },
        "preset_texture" => {
            let preset_kind = magnetization
                .preset_kind
                .clone()
                .unwrap_or_else(|| "uniform".to_string());
            let preset_params = match preset_kind.as_str() {
                "uniform" => preset_direction_params(
                    magnetization.preset_params.as_ref(),
                    magnetization.value.as_ref(),
                ),
                "random" | "random_seeded" => preset_random_seed_params(
                    magnetization.preset_params.as_ref(),
                    magnetization.seed,
                ),
                _ => magnetization
                    .preset_params
                    .clone()
                    .unwrap_or_else(|| Value::Object(Map::new())),
            };
            ScriptBuilderMagnetizationState {
                kind: "preset_texture".to_string(),
                value: None,
                seed: None,
                source_path: None,
                source_format: None,
                dataset: None,
                sample_index: None,
                mapping: Some(magnetization.mapping.clone().unwrap_or_default()),
                texture_transform: Some(
                    magnetization.texture_transform.clone().unwrap_or_default(),
                ),
                preset_kind: Some(preset_kind.clone()),
                preset_params: Some(preset_params),
                preset_version: Some(magnetization.preset_version.unwrap_or(1)),
                ui_label: Some(magnetization.ui_label.clone().unwrap_or_else(|| {
                    if preset_kind == "uniform" {
                        "Uniform".to_string()
                    } else if preset_kind == "random" || preset_kind == "random_seeded" {
                        "Random".to_string()
                    } else {
                        preset_kind.clone()
                    }
                })),
            }
        }
        "file" | "sampled" => ScriptBuilderMagnetizationState {
            kind: "sampled".to_string(),
            value: None,
            seed: None,
            source_path: magnetization.source_path.clone(),
            source_format: magnetization.source_format.clone(),
            dataset: magnetization.dataset.clone(),
            sample_index: magnetization.sample_index,
            mapping: Some(magnetization.mapping.clone().unwrap_or_default()),
            texture_transform: Some(magnetization.texture_transform.clone().unwrap_or_default()),
            preset_kind: None,
            preset_params: None,
            preset_version: None,
            ui_label: magnetization.ui_label.clone(),
        },
        _ => magnetization.clone(),
    }
}

fn canonicalize_magnetization_asset(asset: &MagnetizationAsset) -> MagnetizationAsset {
    let normalized = canonicalize_script_builder_magnetization(&ScriptBuilderMagnetizationState {
        kind: asset.kind.clone(),
        value: asset.value.clone(),
        seed: asset.seed,
        source_path: asset.source_path.clone(),
        source_format: asset.source_format.clone(),
        dataset: asset.dataset.clone(),
        sample_index: asset.sample_index,
        mapping: Some(asset.mapping.clone()),
        texture_transform: Some(asset.texture_transform.clone()),
        preset_kind: asset.preset_kind.clone(),
        preset_params: asset.preset_params.clone(),
        preset_version: asset.preset_version,
        ui_label: asset.ui_label.clone(),
    });
    MagnetizationAsset {
        id: asset.id.clone(),
        name: asset.name.clone(),
        kind: normalized.kind,
        value: normalized.value,
        seed: normalized.seed,
        source_path: normalized.source_path,
        source_format: normalized.source_format,
        dataset: normalized.dataset,
        sample_index: normalized.sample_index,
        mapping: normalized.mapping.unwrap_or_default(),
        texture_transform: normalized.texture_transform.unwrap_or_default(),
        preset_kind: normalized.preset_kind,
        preset_params: normalized.preset_params,
        preset_version: normalized.preset_version,
        ui_label: normalized.ui_label,
    }
}

fn split_top_level_translation(value: &Value) -> (Value, [f64; 3]) {
    let mut translation = [0.0, 0.0, 0.0];
    let mut params = match value {
        Value::Object(map) => map.clone(),
        _ => return (value.clone(), translation),
    };
    for key in ["translation", "translate"] {
        if let Some(raw) = params.remove(key) {
            if let Some(vec3) = read_vec3(&raw) {
                translation = vec3;
                break;
            }
        }
    }
    (Value::Object(params), translation)
}

fn strip_translation_fields(value: &mut Value) {
    if let Value::Object(map) = value {
        map.remove("translation");
        map.remove("translate");
    }
}

fn insert_translation(value: &mut Value, translation: [f64; 3]) {
    match value {
        Value::Object(map) => {
            map.insert(
                "translation".to_string(),
                Value::Array(translation.into_iter().map(Value::from).collect()),
            );
        }
        _ => {
            let mut map = Map::new();
            map.insert(
                "translation".to_string(),
                Value::Array(translation.into_iter().map(Value::from).collect()),
            );
            *value = Value::Object(map);
        }
    }
}

fn read_vec3(value: &Value) -> Option<[f64; 3]> {
    match value {
        Value::Array(values) if values.len() == 3 => Some([
            values[0].as_f64()?,
            values[1].as_f64()?,
            values[2].as_f64()?,
        ]),
        _ => None,
    }
}

fn is_zero_vec3(value: [f64; 3]) -> bool {
    value
        .iter()
        .all(|component| component.abs() <= f64::EPSILON)
}

fn is_identity_quaternion(value: [f64; 4]) -> bool {
    value[0].abs() <= f64::EPSILON
        && value[1].abs() <= f64::EPSILON
        && value[2].abs() <= f64::EPSILON
        && (value[3].abs() - 1.0).abs() <= f64::EPSILON
}

fn is_identity_scale(value: [f64; 3]) -> bool {
    value
        .iter()
        .all(|component| (*component - 1.0).abs() <= f64::EPSILON)
}

fn string_or_null(value: &str) -> Value {
    if value.trim().is_empty() {
        Value::Null
    } else {
        Value::String(value.to_string())
    }
}

fn parse_optional_text_f64(raw: &str) -> Value {
    raw.trim()
        .parse::<f64>()
        .ok()
        .map_or(Value::Null, Value::from)
}

fn parse_transition_distance_value(raw: &str) -> Value {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("airbox_boundary") {
        return Value::String("airbox_boundary".to_string());
    }
    parse_optional_text_f64(trimmed)
}

fn parse_optional_text_f64_or_auto(raw: &str) -> Value {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("auto") {
        return Value::String("auto".to_string());
    }
    parse_optional_text_f64(trimmed)
}

fn parse_optional_text_u64(raw: &str) -> Value {
    raw.trim()
        .parse::<u64>()
        .ok()
        .map_or(Value::Null, Value::from)
}

fn parse_optional_text_vec3(raw: &str) -> Value {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Value::Null;
    }
    let components = trimmed
        .strip_prefix('(')
        .and_then(|value| value.strip_suffix(')'))
        .unwrap_or(trimmed)
        .split(',')
        .map(str::trim)
        .collect::<Vec<_>>();
    if components.len() != 3 {
        return Value::Null;
    }
    let Some(values) = components
        .iter()
        .map(|value| value.parse::<f64>().ok().filter(|value| value.is_finite()))
        .collect::<Option<Vec<_>>>()
    else {
        return Value::Null;
    };
    serde_json::json!(values)
}

impl From<crate::SceneRegionFrame> for fullmag_ir::RegionFrameIR {
    fn from(frame: crate::SceneRegionFrame) -> Self {
        match frame {
            crate::SceneRegionFrame::Object => fullmag_ir::RegionFrameIR::Object,
            crate::SceneRegionFrame::World => fullmag_ir::RegionFrameIR::World,
        }
    }
}

impl From<crate::SceneRegionRealizationPolicy> for fullmag_ir::RegionRealizationPolicyIR {
    fn from(policy: crate::SceneRegionRealizationPolicy) -> Self {
        match policy {
            crate::SceneRegionRealizationPolicy::Inherit => {
                fullmag_ir::RegionRealizationPolicyIR::Inherit
            }
            crate::SceneRegionRealizationPolicy::Conformal => {
                fullmag_ir::RegionRealizationPolicyIR::Conformal
            }
            crate::SceneRegionRealizationPolicy::Project => {
                fullmag_ir::RegionRealizationPolicyIR::Project
            }
        }
    }
}

impl From<crate::SceneRegionMeshPolicy> for fullmag_ir::RegionMeshPolicyIR {
    fn from(policy: crate::SceneRegionMeshPolicy) -> Self {
        fullmag_ir::RegionMeshPolicyIR {
            maximum_element_size: policy.maximum_element_size,
            minimum_element_size: policy.minimum_element_size,
            transition_distance: policy.transition_distance,
            order: policy.order,
        }
    }
}

impl From<crate::SceneMaterialTransitionScope> for fullmag_ir::MaterialTransitionScopeIR {
    fn from(scope: crate::SceneMaterialTransitionScope) -> Self {
        match scope {
            crate::SceneMaterialTransitionScope::Boundary => {
                fullmag_ir::MaterialTransitionScopeIR::Boundary
            }
            crate::SceneMaterialTransitionScope::Inside => {
                fullmag_ir::MaterialTransitionScopeIR::Inside
            }
            crate::SceneMaterialTransitionScope::Outside => {
                fullmag_ir::MaterialTransitionScopeIR::Outside
            }
        }
    }
}

impl From<crate::SceneMaterialTransition> for fullmag_ir::MaterialTransitionSpecIR {
    fn from(transition: crate::SceneMaterialTransition) -> Self {
        match transition {
            crate::SceneMaterialTransition::MeshRelative { cells, scope } => {
                fullmag_ir::MaterialTransitionSpecIR::MeshRelative {
                    cells,
                    scope: scope.into(),
                }
            }
            crate::SceneMaterialTransition::Metric { width, scope } => {
                fullmag_ir::MaterialTransitionSpecIR::Metric {
                    width,
                    scope: scope.into(),
                }
            }
            crate::SceneMaterialTransition::Sharp => fullmag_ir::MaterialTransitionSpecIR::Sharp,
        }
    }
}

impl From<crate::SceneMaterialParameterName> for fullmag_ir::MaterialParameterNameIR {
    fn from(name: crate::SceneMaterialParameterName) -> Self {
        match name {
            crate::SceneMaterialParameterName::Ms => fullmag_ir::MaterialParameterNameIR::Ms,
            crate::SceneMaterialParameterName::Aex => fullmag_ir::MaterialParameterNameIR::Aex,
            crate::SceneMaterialParameterName::AexPerp => {
                fullmag_ir::MaterialParameterNameIR::AexPerp
            }
            crate::SceneMaterialParameterName::Tc => fullmag_ir::MaterialParameterNameIR::Tc,
            crate::SceneMaterialParameterName::Alpha => fullmag_ir::MaterialParameterNameIR::Alpha,
            crate::SceneMaterialParameterName::Ku1 => fullmag_ir::MaterialParameterNameIR::Ku1,
            crate::SceneMaterialParameterName::Ku2 => fullmag_ir::MaterialParameterNameIR::Ku2,
            crate::SceneMaterialParameterName::AnisotropyAxis => {
                fullmag_ir::MaterialParameterNameIR::AnisotropyAxis
            }
            crate::SceneMaterialParameterName::Kc1 => fullmag_ir::MaterialParameterNameIR::Kc1,
            crate::SceneMaterialParameterName::Kc2 => fullmag_ir::MaterialParameterNameIR::Kc2,
            crate::SceneMaterialParameterName::Kc3 => fullmag_ir::MaterialParameterNameIR::Kc3,
            crate::SceneMaterialParameterName::Dind => fullmag_ir::MaterialParameterNameIR::Dind,
            crate::SceneMaterialParameterName::Dbulk => fullmag_ir::MaterialParameterNameIR::Dbulk,
            crate::SceneMaterialParameterName::DmiInterfaceNormal => {
                fullmag_ir::MaterialParameterNameIR::DmiInterfaceNormal
            }
        }
    }
}

impl From<crate::SceneSurfaceNormalPolarity> for fullmag_ir::SurfaceNormalPolarityIR {
    fn from(polarity: crate::SceneSurfaceNormalPolarity) -> Self {
        match polarity {
            crate::SceneSurfaceNormalPolarity::Outward => {
                fullmag_ir::SurfaceNormalPolarityIR::Outward
            }
            crate::SceneSurfaceNormalPolarity::Inward => {
                fullmag_ir::SurfaceNormalPolarityIR::Inward
            }
        }
    }
}

impl From<crate::SceneSurfaceNormalSource> for fullmag_ir::SurfaceNormalSourceIR {
    fn from(source: crate::SceneSurfaceNormalSource) -> Self {
        match source {
            crate::SceneSurfaceNormalSource::Auto => fullmag_ir::SurfaceNormalSourceIR::Auto,
            crate::SceneSurfaceNormalSource::AnalyticSdf => {
                fullmag_ir::SurfaceNormalSourceIR::AnalyticSdf
            }
            crate::SceneSurfaceNormalSource::CadBrep => fullmag_ir::SurfaceNormalSourceIR::CadBrep,
            crate::SceneSurfaceNormalSource::MeshHarmonic => {
                fullmag_ir::SurfaceNormalSourceIR::MeshHarmonic
            }
        }
    }
}

impl From<crate::SceneMaterialFieldLocation> for fullmag_ir::MaterialFieldLocationIR {
    fn from(loc: crate::SceneMaterialFieldLocation) -> Self {
        match loc {
            crate::SceneMaterialFieldLocation::Cell => fullmag_ir::MaterialFieldLocationIR::Cell,
            crate::SceneMaterialFieldLocation::Node => fullmag_ir::MaterialFieldLocationIR::Node,
            crate::SceneMaterialFieldLocation::Element => {
                fullmag_ir::MaterialFieldLocationIR::Element
            }
            crate::SceneMaterialFieldLocation::Quadrature => {
                fullmag_ir::MaterialFieldLocationIR::Quadrature
            }
        }
    }
}

impl From<crate::SceneMaterialParameterField> for fullmag_ir::MaterialParameterFieldIR {
    fn from(field: crate::SceneMaterialParameterField) -> Self {
        match field {
            crate::SceneMaterialParameterField::Constant { value, unit } => {
                fullmag_ir::MaterialParameterFieldIR::Constant {
                    value: serde_json::to_value(value).unwrap(),
                    unit,
                }
            }
            crate::SceneMaterialParameterField::Linear {
                base,
                gradient,
                frame,
                unit,
            } => fullmag_ir::MaterialParameterFieldIR::Linear {
                base,
                gradient,
                frame: frame.into(),
                unit,
            },
            crate::SceneMaterialParameterField::Radial {
                center,
                radius,
                inside,
                outside,
                frame,
                unit,
            } => fullmag_ir::MaterialParameterFieldIR::Radial {
                center,
                radius,
                inside,
                outside,
                frame: frame.into(),
                unit,
            },
            crate::SceneMaterialParameterField::Sampled {
                asset_id,
                component_count,
                location,
                unit,
            } => fullmag_ir::MaterialParameterFieldIR::Sampled {
                asset_id,
                component_count,
                location: location.into(),
                unit,
            },
            crate::SceneMaterialParameterField::Function {
                function,
                frame,
                unit,
            } => fullmag_ir::MaterialParameterFieldIR::Function {
                function,
                frame: frame.into(),
                unit,
            },
            crate::SceneMaterialParameterField::SurfaceNormal {
                polarity,
                source,
                unit,
            } => fullmag_ir::MaterialParameterFieldIR::SurfaceNormal {
                polarity: polarity.into(),
                source: source.into(),
                unit,
            },
            crate::SceneMaterialParameterField::VectorFunction {
                function,
                frame,
                unit,
            } => fullmag_ir::MaterialParameterFieldIR::VectorFunction {
                function,
                frame: frame.into(),
                unit,
            },
        }
    }
}

impl From<crate::SceneRegionConflictPolicy> for fullmag_ir::RegionConflictPolicyIR {
    fn from(policy: crate::SceneRegionConflictPolicy) -> Self {
        match policy {
            crate::SceneRegionConflictPolicy::Error => fullmag_ir::RegionConflictPolicyIR::Error,
            crate::SceneRegionConflictPolicy::HigherPriorityWins => {
                fullmag_ir::RegionConflictPolicyIR::HigherPriorityWins
            }
            crate::SceneRegionConflictPolicy::MinMeshSizeWins => {
                fullmag_ir::RegionConflictPolicyIR::MinMeshSizeWins
            }
        }
    }
}

impl From<crate::SceneRegionMaterialOverride> for fullmag_ir::RegionMaterialOverrideIR {
    fn from(o: crate::SceneRegionMaterialOverride) -> Self {
        fullmag_ir::RegionMaterialOverrideIR {
            parameter: o.parameter.into(),
            value: o.value.into(),
            priority: o.priority,
            conflict_policy: o.conflict_policy.into(),
        }
    }
}

impl From<crate::SceneTextureMapping> for fullmag_ir::TextureMappingIR {
    fn from(m: crate::SceneTextureMapping) -> Self {
        let projection = match m.projection.trim().to_ascii_lowercase().as_str() {
            "planar_xy" | "planarxy" => fullmag_ir::TextureProjectionMode::PlanarXy,
            "planar_xz" | "planarxz" => fullmag_ir::TextureProjectionMode::PlanarXz,
            "planar_yz" | "planaryz" => fullmag_ir::TextureProjectionMode::PlanarYz,
            _ => fullmag_ir::TextureProjectionMode::ObjectLocal,
        };
        fullmag_ir::TextureMappingIR {
            space: m.space,
            projection,
            clamp_mode: m.clamp_mode,
            tile_period: m.tile_period,
            background_vector: m.background_vector,
            axis_extent_mode: m.axis_extent_mode,
            axis_thickness_m: m.axis_thickness_m,
        }
    }
}

impl From<crate::SceneTextureTransform3D> for fullmag_ir::TextureTransform3DIR {
    fn from(t: crate::SceneTextureTransform3D) -> Self {
        fullmag_ir::TextureTransform3DIR {
            translation: t.translation,
            rotation_quat: t.rotation_quat,
            scale: t.scale,
            pivot: t.pivot,
            rotate_vectors: t.rotate_vectors,
        }
    }
}

impl From<crate::SceneInitialMagnetization> for fullmag_ir::InitialMagnetizationIR {
    fn from(mag: crate::SceneInitialMagnetization) -> Self {
        match mag {
            crate::SceneInitialMagnetization::Uniform { value } => {
                fullmag_ir::InitialMagnetizationIR::Uniform { value }
            }
            crate::SceneInitialMagnetization::RandomSeeded { seed } => {
                fullmag_ir::InitialMagnetizationIR::RandomSeeded { seed }
            }
            crate::SceneInitialMagnetization::SampledField { values } => {
                fullmag_ir::InitialMagnetizationIR::SampledField { values }
            }
            crate::SceneInitialMagnetization::PresetTexture {
                preset_kind,
                preset_params,
                mapping,
                texture_transform,
                preset_version,
            } => fullmag_ir::InitialMagnetizationIR::PresetTexture {
                preset_kind,
                preset_version,
                preset_params,
                mapping: mapping.into(),
                texture_transform: texture_transform.into(),
            },
        }
    }
}

impl From<crate::SceneTextureOverride> for fullmag_ir::RegionTextureOverrideIR {
    fn from(o: crate::SceneTextureOverride) -> Self {
        fullmag_ir::RegionTextureOverrideIR {
            initial_magnetization: o.initial_magnetization.into(),
        }
    }
}

impl From<crate::SceneRegionShape> for fullmag_ir::RegionShapeIR {
    fn from(shape: crate::SceneRegionShape) -> Self {
        match shape {
            crate::SceneRegionShape::Box { size, center } => {
                fullmag_ir::RegionShapeIR::Box { size, center }
            }
            crate::SceneRegionShape::Cylinder {
                radius,
                height,
                center,
                axis,
            } => fullmag_ir::RegionShapeIR::Cylinder {
                radius,
                height,
                center,
                axis,
            },
            crate::SceneRegionShape::Sphere { radius, center } => {
                fullmag_ir::RegionShapeIR::Sphere { radius, center }
            }
            crate::SceneRegionShape::Csg { expression } => {
                fullmag_ir::RegionShapeIR::Csg { expression }
            }
        }
    }
}

impl From<crate::SceneObjectRegion> for fullmag_ir::ObjectRegionIR {
    fn from(r: crate::SceneObjectRegion) -> Self {
        fullmag_ir::ObjectRegionIR {
            region_id: r.region_id,
            owner_object: r.owner_object,
            name: r.name,
            shape: r.shape.into(),
            frame: r.frame.into(),
            enabled: r.enabled,
            priority: r.priority,
            mesh_policy: r.mesh_policy.map(Into::into),
            material_overrides: r.material_overrides.into_iter().map(Into::into).collect(),
            texture_override: r.texture_override.map(Into::into),
            material_transition: r.material_transition.map(Into::into),
            realization_policy: r.realization_policy.into(),
        }
    }
}

impl From<crate::SceneMaterialParameterAssignment> for fullmag_ir::MaterialParameterAssignmentIR {
    fn from(a: crate::SceneMaterialParameterAssignment) -> Self {
        fullmag_ir::MaterialParameterAssignmentIR {
            assignment_id: a.assignment_id,
            owner_object: a.owner_object,
            region_id: a.region_id,
            parameter: a.parameter.into(),
            value: a.value.into(),
            priority: a.priority,
            conflict_policy: a.conflict_policy.into(),
        }
    }
}

impl From<crate::SceneCouplingKind> for fullmag_ir::CouplingKindIR {
    fn from(k: crate::SceneCouplingKind) -> Self {
        match k {
            crate::SceneCouplingKind::Exchange => fullmag_ir::CouplingKindIR::Exchange,
            crate::SceneCouplingKind::Rkky => fullmag_ir::CouplingKindIR::Rkky,
            crate::SceneCouplingKind::InterlayerExchange => {
                fullmag_ir::CouplingKindIR::InterlayerExchange
            }
        }
    }
}

impl From<crate::SceneCouplingEndpoint> for fullmag_ir::CouplingEndpointIR {
    fn from(ep: crate::SceneCouplingEndpoint) -> Self {
        match ep {
            crate::SceneCouplingEndpoint::Object { object } => {
                fullmag_ir::CouplingEndpointIR::Object { object }
            }
            crate::SceneCouplingEndpoint::Region { object, region_id } => {
                fullmag_ir::CouplingEndpointIR::Region { object, region_id }
            }
            crate::SceneCouplingEndpoint::Surface { object, selector } => {
                fullmag_ir::CouplingEndpointIR::Surface { object, selector }
            }
        }
    }
}

impl From<crate::SceneExchangeCouplingMode> for fullmag_ir::ExchangeCouplingModeIR {
    fn from(mode: crate::SceneExchangeCouplingMode) -> Self {
        match mode {
            crate::SceneExchangeCouplingMode::HarmonicMean => {
                fullmag_ir::ExchangeCouplingModeIR::HarmonicMean
            }
            crate::SceneExchangeCouplingMode::Explicit => {
                fullmag_ir::ExchangeCouplingModeIR::Explicit
            }
            crate::SceneExchangeCouplingMode::Disabled => {
                fullmag_ir::ExchangeCouplingModeIR::Disabled
            }
        }
    }
}

impl From<crate::SceneCouplingParameters> for fullmag_ir::CouplingParametersIR {
    fn from(params: crate::SceneCouplingParameters) -> Self {
        match params {
            crate::SceneCouplingParameters::Exchange {
                mode,
                scale,
                inter_exchange,
            } => fullmag_ir::CouplingParametersIR::Exchange {
                mode: mode.into(),
                scale,
                inter_exchange,
            },
            crate::SceneCouplingParameters::Rkky { j1 } => {
                fullmag_ir::CouplingParametersIR::Rkky { j1 }
            }
            crate::SceneCouplingParameters::InterlayerExchangeTable { binding, law } => {
                fullmag_ir::CouplingParametersIR::InterlayerExchangeTable { binding, law }
            }
            crate::SceneCouplingParameters::InterlayerExchange { j1, j2, binding } => {
                fullmag_ir::CouplingParametersIR::InterlayerExchange { j1, j2, binding }
            }
        }
    }
}

impl From<crate::SceneCouplingCapabilityPolicy> for fullmag_ir::CouplingCapabilityPolicyIR {
    fn from(policy: crate::SceneCouplingCapabilityPolicy) -> Self {
        match policy {
            crate::SceneCouplingCapabilityPolicy::RequireRuntime => {
                fullmag_ir::CouplingCapabilityPolicyIR::RequireRuntime
            }
            crate::SceneCouplingCapabilityPolicy::AuthoredOnly => {
                fullmag_ir::CouplingCapabilityPolicyIR::AuthoredOnly
            }
        }
    }
}

impl From<crate::SceneCoupling> for fullmag_ir::CouplingIR {
    fn from(c: crate::SceneCoupling) -> Self {
        fullmag_ir::CouplingIR {
            coupling_id: c.coupling_id,
            kind: c.kind.into(),
            source: c.source.into(),
            target: c.target.into(),
            enabled: c.enabled,
            parameters: c.parameters.into(),
            capability_policy: c.capability_policy.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texture_monitors_survive_scene_and_builder_overrides() {
        let mut builder = sample_builder();
        let monitor: fullmag_ir::TextureMonitorIR = serde_json::from_value(serde_json::json!({
            "monitor_id": "tracks-1", "name": "vortex", "stage_id": "drive",
            "every_s": 5e-12, "storage_policy": "replayable", "texture_family": "vortex",
            "analysis_device": "auto", "support": {
                "plane": "xy", "slice_mode": "midplane",
                "roi_bounds_m": [-4e-8, 4e-8, -3e-8, 3e-8]
            },
            "config": {"texture_family": "vortex", "min_abs_mz": 0.4}
        })).unwrap();
        builder.texture_monitors.push(monitor.clone());
        let scene = scene_document_from_script_builder(&builder);
        let scene: SceneDocument = serde_json::from_value(serde_json::to_value(scene).unwrap()).unwrap();
        let restored = scene_document_to_script_builder(&scene).unwrap();
        let overrides = scene_document_to_script_builder_overrides(&scene).unwrap();
        assert_eq!(scene.monitors.textures, vec![monitor.clone()]);
        assert_eq!(restored.texture_monitors, vec![monitor]);
        assert_eq!(overrides["texture_monitors"][0]["monitor_id"], "tracks-1");
    }

    #[test]
    fn bdmm_basis_survives_scene_and_builder_overrides() {
        let mut builder = sample_builder();
        builder.stages[0].kind = "eigenmodes".to_string();
        for (key, value) in [
            ("eigen_operator", serde_json::json!("bdmm")),
            ("bdmm_harmonics", serde_json::json!(0)),
            ("bdmm_thickness_modes", serde_json::json!(3)),
        ] {
            builder.stages[0].extra.insert(key.to_string(), value);
        }
        let scene = scene_document_from_script_builder(&builder);
        let scene: SceneDocument = serde_json::from_value(serde_json::to_value(scene).unwrap()).unwrap();
        let restored = scene_document_to_script_builder(&scene).unwrap();
        let overrides = scene_document_to_script_builder_overrides(&scene).unwrap();
        for key in ["eigen_operator", "bdmm_harmonics", "bdmm_thickness_modes"] {
            assert_eq!(restored.stages[0].extra.get(key), builder.stages[0].extra.get(key));
            assert_eq!(overrides["stages"][0].get(key), builder.stages[0].extra.get(key));
        }
    }

    #[test]
    fn execution_intent_serde_preserves_absent_false_true() {
        for interactive in [None, Some(false), Some(true)] {
            for wait in [None, Some(false), Some(true)] {
                let mut input = serde_json::to_value(sample_builder()).unwrap();
                for (key, value) in [
                    ("interactive_session_requested", interactive),
                    ("wait_for_solve", wait),
                ] {
                    input.as_object_mut().unwrap().remove(key);
                    if let Some(value) = value {
                        input[key] = serde_json::json!(value);
                    }
                }
                let mut builder: ScriptBuilderState = serde_json::from_value(input).unwrap();
                // Stage times normalize through numeric SceneStudyStageState.
                builder.stages[0].until_seconds = "0.000000001".into();
                builder.stages[0].extra.insert("interactive_session_requested".into(), Value::Bool(false));
                builder.stages[0].extra.insert("wait_for_solve".into(), Value::Bool(true));
                builder.stages[0].extra.insert("unrelated_stage_setting".into(), serde_json::json!({"kept": 7}));
                if let StudyPipelineNode::Primitive(node) = &mut builder.study_pipeline.as_mut().unwrap().nodes[0] {
                    node.payload.insert("interactive_session_requested".into(), Value::Bool(true));
                    node.payload.insert("wait_for_solve".into(), Value::Bool(false));
                } else {
                    panic!("fixture must start with a primitive stage");
                }
                let scene = scene_document_from_script_builder(&builder);
                let scene: SceneDocument = serde_json::from_value(serde_json::to_value(scene).unwrap()).unwrap();
                let restored = scene_document_to_script_builder(&scene).unwrap();
                let overrides = scene_document_to_script_builder_overrides(&scene).unwrap();
                assert_eq!(overrides["stages"][0]["interactive_session_requested"], Value::Bool(false));
                assert_eq!(overrides["stages"][0]["wait_for_solve"], Value::Bool(true));
                assert_eq!(overrides["study_pipeline"], serde_json::to_value(&builder.study_pipeline).unwrap());
                let encoded_builder = serde_json::to_value(&restored).unwrap();
                let encoded_scene = serde_json::to_value(&scene.study).unwrap();
                for (key, value) in [
                    ("interactive_session_requested", interactive),
                    ("wait_for_solve", wait),
                ] {
                    let expected = value.map(Value::Bool);
                    assert_eq!(encoded_builder.get(key), expected.as_ref(), "builder {key}");
                    assert_eq!(encoded_scene.get(key), expected.as_ref(), "scene {key}");
                    assert_eq!(overrides.get(key), expected.as_ref(), "override {key}");
                }
                assert_eq!(restored.stages, builder.stages);
                assert_eq!(restored.study_pipeline, builder.study_pipeline);
            }
        }
    }

    #[test]
    fn execution_intent_serde_rejects_present_non_boolean() {
        for key in ["interactive_session_requested", "wait_for_solve"] {
            for invalid in [Value::Null, serde_json::json!("false"), serde_json::json!(0),
                            serde_json::json!([]), serde_json::json!({})] {
                let mut builder = serde_json::to_value(sample_builder()).unwrap();
                builder[key] = invalid.clone();
                assert!(serde_json::from_value::<ScriptBuilderState>(builder).is_err(), "builder {key}={invalid}");
                let mut study = serde_json::json!({});
                study[key] = invalid.clone();
                assert!(serde_json::from_value::<SceneStudyState>(study).is_err(), "scene {key}={invalid}");
            }
        }
        let builder: ScriptBuilderState = serde_json::from_value(serde_json::json!({
            "revision": 0, "solver": {}, "mesh": {}
        })).unwrap();
        let study: SceneStudyState = serde_json::from_value(serde_json::json!({})).unwrap();
        for encoded in [serde_json::to_value(builder).unwrap(), serde_json::to_value(study).unwrap()] {
            assert!(encoded.get("interactive_session_requested").is_none());
            assert!(encoded.get("wait_for_solve").is_none());
        }
    }

    #[test]
    fn rotated_dmi_authoring_normalization_preserves_signed_d() {
        let entry = ScriptBuilderMagneticInteractionEntry {
            kind: ScriptBuilderMagneticInteractionKind::RotatedInterfacialDmi,
            enabled: true,
            params: Some(serde_json::json!({"d": -0.003})),
        };

        assert_eq!(
            normalize_interaction_entry(&entry, Some(9.0), Some(8.0)),
            entry
        );
    }

    #[test]
    fn scene_document_mesh_quality_defaults_match_python_mesh_options() {
        let scene: SceneDocument = serde_json::from_value(serde_json::json!({
            "version": "scene.v2"
        }))
        .expect("minimal scene should receive typed defaults");
        let builder_mesh = ScriptBuilderMeshState::default();

        assert_eq!(scene.study.mesh_defaults.compute_quality, None);
        assert_eq!(scene.study.mesh_defaults.per_element_quality, None);
        assert_eq!(builder_mesh.compute_quality, None);
        assert_eq!(builder_mesh.per_element_quality, None);
    }

    use crate::{
        MacroStageNode, PrimitiveStageNode, ScriptBuilderAdaptiveTimestepState,
        ScriptBuilderCurrentModuleState, ScriptBuilderDriveState, ScriptBuilderInitialState,
        ScriptBuilderMagneticInteractionEntry, ScriptBuilderMagneticInteractionKind,
        ScriptBuilderMaterialState, ScriptBuilderMeshOperationState,
        ScriptBuilderMeshSizeFieldState, ScriptBuilderMeshState, ScriptBuilderPerGeometryMeshState,
        ScriptBuilderSolverState, ScriptBuilderStageState, ScriptBuilderUniverseState,
        StudyMacroStageKind, StudyPipelineDocument, StudyPipelineNode, StudyPipelineNodeSource,
        StudyPrimitiveStageKind,
    };

    #[test]
    fn per_geometry_transition_distance_sentinels_survive_override_projection() {
        let mesh = ScriptBuilderPerGeometryMeshState {
            transition_distance: Some("airbox_boundary".to_string()),
            edge_transition_distance: Some("airbox_boundary".to_string()),
            corner_transition_distance: Some("airbox_boundary".to_string()),
            ..ScriptBuilderPerGeometryMeshState::default()
        };

        let projected = geometry_mesh_override_value(&mesh);
        assert_eq!(projected["transition_distance"], "airbox_boundary");
        assert_eq!(projected["edge_transition_distance"], "airbox_boundary");
        assert_eq!(projected["corner_transition_distance"], "airbox_boundary");
    }

    #[test]
    fn scene_document_round_trips_typed_regional_field_drives() {
        let value = serde_json::json!({
            "version": "scene.v2",
            "field_drives": {
                "drives": [{
                    "kind": "regional",
                    "id": "pulse",
                    "name": "Pulse",
                    "target": { "kind": "global" },
                    "spatial_profile": { "kind": "uniform" },
                    "amplitude_B_T": 0.001,
                    "direction": [0.0, 1.0, 0.0],
                    "waveform": { "kind": "constant", "value": 1.0 },
                    "time_origin": "stage_local",
                    "activation": { "kind": "stage_ids", "stage_ids": ["run-1"] }
                }]
            }
        });

        let scene: SceneDocument = serde_json::from_value(value).expect("typed scene should parse");
        assert_eq!(scene.field_drives.drives[0].id, "pulse");
        let encoded = serde_json::to_value(scene).expect("typed scene should serialize");
        assert_eq!(
            encoded["field_drives"]["drives"][0]["target"]["kind"],
            "global"
        );
    }

    #[test]
    fn adaptive_scene_builder_roundtrip_preserves_requested_runtime() {
        let mut scene = scene_document_from_script_builder(&sample_builder());
        scene.study.backend = None;
        scene.study.requested_backend = "fem".into();
        scene.study.requested_device = "cpu".into();
        scene.study.requested_precision = "single".into();
        scene.study.parallel_execution.mode = fullmag_ir::ParallelExecutionModeIR::Adaptive;
        let builder = scene_document_to_script_builder(&scene).expect("valid adaptive scene");
        let restored = scene_document_from_script_builder(&builder);
        assert_eq!(restored.study.backend, None);
        assert_eq!(restored.study.requested_backend, scene.study.requested_backend);
        assert_eq!(restored.study.requested_device, scene.study.requested_device);
        assert_eq!(restored.study.requested_precision, scene.study.requested_precision);
        assert_eq!(restored.study.parallel_execution, scene.study.parallel_execution);
        crate::validate_scene_document_for_authoring(&restored)
            .expect("round-trip must preserve the legal lane");
    }

    #[test]
    fn legacy_builder_keeps_runtime_defaults_without_policy_inference() {
        let scene = scene_document_from_script_builder(&sample_builder());
        assert_eq!(scene.study.requested_backend, "fem");
        assert_eq!(scene.study.requested_device, "auto");
        assert_eq!(scene.study.requested_precision, "double");
    }

    #[test]
    fn scene_pbc_roundtrip_preserves_axes_demag_images_and_null_override() {
        let mut builder = sample_builder();
        builder.pbc = Some(fullmag_ir::FdmPeriodicityIR {
            axes: [fullmag_ir::AxisBoundary::Periodic, fullmag_ir::AxisBoundary::Open,
                   fullmag_ir::AxisBoundary::Periodic],
            demag: fullmag_ir::FdmDemagPeriodicityIR::TruncatedImages,
            image_counts: Some([4, 0, 7]),
        });
        let scene = scene_document_from_script_builder(&builder);
        assert_eq!(scene.study.pbc, Some(builder.pbc.clone()));
        let restored = scene_document_to_script_builder(&scene).expect("valid PBC scene");
        assert_eq!(restored.pbc, builder.pbc);
        let overrides = scene_document_to_script_builder_overrides(&scene).unwrap();
        assert_eq!(overrides["pbc"], serde_json::to_value(&builder.pbc).unwrap());
        let encoded = serde_json::to_value(&scene).unwrap();
        let decoded: SceneDocument = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.study.pbc, Some(builder.pbc.clone()));

        let mut cleared = decoded;
        cleared.study.pbc = Some(None);
        assert!(scene_document_to_script_builder(&cleared).unwrap().pbc.is_none());
        assert!(scene_document_to_script_builder_overrides(&cleared).unwrap()["pbc"].is_null());
        let mut legacy = serde_json::to_value(&cleared).unwrap();
        // Keep an explicit reset through serde; absence is not a clear override.
        assert_eq!(legacy["study"].get("pbc"), Some(&serde_json::Value::Null));
        legacy["study"].as_object_mut().unwrap().remove("pbc");
        let legacy: SceneDocument = serde_json::from_value(legacy).unwrap();
        assert!(legacy.study.pbc.is_none());
        let legacy_overrides = scene_document_to_script_builder_overrides(&legacy).unwrap();
        assert!(legacy_overrides.get("pbc").is_none());
        assert!(serde_json::to_value(&legacy).unwrap()["study"].get("pbc").is_none());

        let explicit_clear: SceneDocument =
            serde_json::from_value(serde_json::to_value(&cleared).unwrap()).unwrap();
        assert_eq!(explicit_clear.study.pbc, Some(None));
        assert_eq!(
            scene_document_to_script_builder_overrides(&explicit_clear).unwrap().get("pbc"),
            Some(&serde_json::Value::Null),
        );
    }

    #[test]
    fn local_rule_periodic_defaults_survive_shared_domain_builder_overrides() {
        let mut scene = scene_document_from_script_builder(&sample_builder());
        scene.study.mesh_defaults.periodic_pair_ids = vec!["z_faces".into()];
        let overrides = scene_document_to_script_builder_overrides(&scene).unwrap();
        assert_eq!(overrides["mesh"]["periodic_pair_ids"], serde_json::json!(["z_faces"]));
        scene.study.shared_domain_mesh.periodic_pair_ids = vec!["x_faces".into()];
        let restored = scene_document_to_script_builder(&scene).unwrap();
        assert_eq!(restored.mesh.periodic_pair_ids, vec!["x_faces"]);
    }

    #[test]
    fn scene_pbc_accepts_rank_one_airbox_and_rejects_inconsistent_demag_policy() {
        let mut scene = scene_document_from_script_builder(&sample_builder());
        scene.study.pbc = Some(Some(fullmag_ir::FdmPeriodicityIR {
            axes: [fullmag_ir::AxisBoundary::Periodic, fullmag_ir::AxisBoundary::Open,
                   fullmag_ir::AxisBoundary::Open],
            demag: fullmag_ir::FdmDemagPeriodicityIR::PeriodicAirboxK0,
            image_counts: None,
        }));
        let builder = scene_document_to_script_builder(&scene).expect("one periodic axis leaves a finite open cross section");
        assert_eq!(builder.pbc.as_ref(), scene.study.pbc.as_ref().and_then(Option::as_ref));
        let pbc = scene.study.pbc.as_mut().unwrap().as_mut().unwrap();
        pbc.demag = fullmag_ir::FdmDemagPeriodicityIR::Open;
        pbc.image_counts = Some([1, 0, 0]);
        assert!(scene_document_to_script_builder(&scene).is_err());
    }

    #[test]
    fn imported_source_asset_survives_scene_builder_and_overrides() {
        let original = scene_document_from_script_builder(&sample_builder());
        let mut encoded = serde_json::to_value(&original).unwrap();
        let reference = serde_json::json!({
            "asset_id": "asset-stl-source",
            "content_sha256": "a".repeat(64),
            "archive_path": "project/assets/geometry/source.stl"
        });
        encoded["objects"][0]["geometry"]["source_asset"] = reference.clone();
        let scene: SceneDocument = serde_json::from_value(encoded).unwrap();
        let builder = scene_document_to_script_builder(&scene).unwrap();
        let builder_value = serde_json::to_value(&builder).unwrap();
        assert_eq!(builder_value["geometries"][0]["source_asset"], reference);
        let overrides = scene_document_to_script_builder_overrides(&scene).unwrap();
        assert_eq!(overrides["geometries"][0]["source_asset"], reference);
        let restored = scene_document_from_script_builder(&builder);
        let restored_value = serde_json::to_value(restored).unwrap();
        assert_eq!(restored_value["objects"][0]["geometry"]["source_asset"], reference);
    }

    #[test]
    fn material_library_roundtrip_restores_dormant_dmi_and_legacy_references() {
        use ScriptBuilderMagneticInteractionKind::InterfacialDmi;

        let mut scene = scene_document_from_script_builder(&sample_builder());
        scene.materials[0].references = (0..65).map(|index| crate::SceneMaterialReference {
            label: Some(format!("Reference {index}")), url: None, citation: None,
        }).collect();
        scene.materials[0].properties.dind = Some(-0.001);
        let interaction = scene.objects[0].physics_stack.iter_mut()
            .find(|entry| entry.kind == InterfacialDmi).unwrap();
        interaction.enabled = false;
        interaction.params = Some(serde_json::json!({"dind":-0.001}));
        let mut builder = scene_document_to_script_builder(&scene).unwrap();
        // Canonical Python only emits executable DMI. Its editor metadata
        // provides the dormant value and explicit disabled state on import.
        builder.geometries[0].physics_stack.retain(|entry| entry.kind != InterfacialDmi);
        builder.geometries[0].material.dind = None;
        let builder: ScriptBuilderState = serde_json::from_value(serde_json::to_value(builder).unwrap()).unwrap();
        let restored = scene_document_from_script_builder(&builder);
        assert_eq!(restored.materials[0].properties.dind, Some(-0.001));
        assert_eq!(restored.materials[0].references, scene.materials[0].references);
        assert!(restored.objects[0].physics_stack.iter()
            .any(|entry| entry.kind == InterfacialDmi && !entry.enabled));
    }

    #[test]
    fn material_library_roundtrip_preserves_source_identity_and_manual_edits() {
        let mut builder = sample_builder();
        builder.geometries[0].object_regions.clear();
        builder.geometries[0].allocated_region_ids.clear();
        let mut second = builder.geometries[0].clone();
        second.name = "Second sample".into();
        builder.geometries.push(second);
        let mut scene = scene_document_from_script_builder(&builder);
        let original_id = scene.materials[0].id.clone();
        scene.objects[0].id = "object:first".into();
        scene.objects[1].id = "object:second".into();
        scene.objects[1].material_ref = original_id.clone();
        scene.materials[0].source = Some(serde_json::from_value(serde_json::json!({
            "catalog_id":"builtin:permalloy","catalog_revision":1,"name":"Permalloy",
            "kind":"builtin","properties":{"Ms":800000.0,"Aex":1.3e-11,"alpha":0.01,"Dind":null,"Dbulk":null},
            "references":[{"citation":"Reference A"},{"citation":"Reference B"}]
        })).unwrap());
        scene.materials[0].references = scene.materials[0].source.as_ref().unwrap().references.clone();
        let source = scene.materials[0].source.clone();
        let mut exported = scene_document_to_script_builder(&scene).unwrap();
        exported.geometries[0].material.ms = Some(900000.0);
        let restored = scene_document_from_script_builder(&exported);
        assert_eq!(restored.objects[0].id,"object:first");
        assert_eq!(restored.objects[1].id,"object:second");
        assert_ne!(restored.objects[0].material_ref,restored.objects[1].material_ref);
        assert_eq!(restored.objects[1].material_ref,original_id);
        let changed = restored.materials.iter().find(|material| material.id == restored.objects[0].material_ref).unwrap();
        assert_eq!(changed.properties.ms,Some(900000.0));
        assert_eq!(changed.source,source);
        assert_eq!(changed.references.len(),2);
        assert_eq!(restored.materials.len(),scene.materials.len()+1);
    }

    fn sample_builder() -> ScriptBuilderState {
        ScriptBuilderState {
            automatic_mesh: None,
            shared_domain_mesh_source: None,
            interactive_session_requested: None,
            wait_for_solve: None,
            material_assets: None,
            revision: 7,
            backend: Some("fem".to_string()),
            requested_backend: None,
            requested_device: None,
            requested_precision: None,
            requested_mode: Some("strict".to_string()),
            cpu_threads: Some(8),
            parallel_execution: None,
            pbc: None,
            fem_demag_solver_policy: Some(fullmag_ir::FemLinearSolverPolicy::default()),
            fem_bb_preconditioner: None,
            fem_magnetization_order: None,
            fem_geometry_order: None,
            fem_p2_formulation: None,
            fem_demag_accuracy_contract: None,
            fem_domain_mesh: None,
            exchange_enabled: true,
            demag_enabled: true,
            demag_realization: Some("airbox_robin".to_string()),
            fdm: None,
            external_field: Some([0.0, 0.0, 0.015]),
            thermal_noise: None,
            dynamics: None,
            thermodynamics: None,
            rotated_interfacial_dmi: None,
            rotated_interfacial_dmi_object_ids: None,
            solver: ScriptBuilderSolverState {
                integrator: "rk45".to_string(),
                fixed_timestep: "1e-15".to_string(),
                relax_algorithm: "llg_overdamped".to_string(),
                torque_tolerance: "1e-6".to_string(),
                energy_tolerance: String::new(),
                max_relax_steps: "1000".to_string(),
                ..ScriptBuilderSolverState::default()
            },
            mesh: ScriptBuilderMeshState {
                algorithm_2d: Some(6),
                algorithm_3d: Some(1),
                size_mode: Some("predefined".to_string()),
                hmax: "20e-9".to_string(),
                hmin: String::new(),
                maximum_element_size: Some("20e-9".to_string()),
                minimum_element_size: Some(String::new()),
                calibrate_for: Some("general_physics".to_string()),
                size_preset: Some("normal".to_string()),
                size_factor: 1.0,
                size_from_curvature: 0,
                curvature_factor: Some(String::new()),
                growth_rate: String::new(),
                maximum_element_growth_rate: Some(String::new()),
                narrow_regions: 0,
                narrow_region_resolution: Some(String::new()),
                resolved_size_from_curvature: None,
                resolved_narrow_regions: None,
                resolved_growth_rate: None,
                smoothing_steps: 1,
                optimize: "Netgen".to_string(),
                optimize_iterations: 2,
                compute_quality: Some(true),
                per_element_quality: Some(false),
                interface_hmax: None,
                interface_thickness: None,
                transition_distance: None,
                transition_growth: None,
                adaptive_enabled: false,
                adaptive_policy: "auto".to_string(),
                adaptive_indicator: Some("geometric_only".to_string()),
                adaptive_target_quantity: Some("auto".to_string()),
                adaptive_convergence_metric: Some("energy_delta".to_string()),
                adaptive_theta: 0.3,
                adaptive_h_min: String::new(),
                adaptive_h_max: String::new(),
                adaptive_max_passes: 2,
                adaptive_error_tolerance: "1e-3".to_string(),
                order: None,
                periodic_pair_ids: Vec::new(),
                build_requested: None,
                source: None,
                domain_mesh_mode: None,
                domain_mesh_source: None,
                domain_region_markers: None,
                domain_object_region_markers: None,
            },
            universe: Some(ScriptBuilderUniverseState {
                mode: "auto".to_string(),
                size: None,
                center: Some([0.0, 0.0, 0.0]),
                padding: Some([100e-9, 120e-9, 140e-9]),
                airbox_hmax: Some(60e-9),
                airbox_hmin: Some(12e-9),
                airbox_growth_rate: Some(1.35),
                airbox_grading: Some("linear".to_string()),
                airbox_curvature_factor: None,
                airbox_narrow_region_resolution: None,
            }),
            domain_frame: None,
            stages: vec![ScriptBuilderStageState {
                kind: "run".to_string(),
                entrypoint_kind: "study".to_string(),
                integrator: "rk45".to_string(),
                fixed_timestep: String::new(),
                adaptive_timestep: None,
                until_seconds: "1e-9".to_string(),
                relax_algorithm: String::new(),
                torque_tolerance: String::new(),
                energy_tolerance: String::new(),
                max_steps: String::new(),
                eigen_count: String::new(),
                eigen_target: String::new(),
                eigen_include_demag: false,
                eigen_equilibrium_source: String::new(),
                eigen_normalization: String::new(),
                eigen_target_frequency: String::new(),
                eigen_damping_policy: String::new(),
                eigen_k_vector: String::new(),
                eigen_spin_wave_bc: String::new(),
                eigen_spin_wave_bc_config: None,
                extra: BTreeMap::new(),
            }],
            study_pipeline: Some(StudyPipelineDocument {
                version: "study_pipeline.v1".to_string(),
                nodes: vec![
                    StudyPipelineNode::Primitive(PrimitiveStageNode {
                        id: "stage_1_relax".to_string(),
                        label: "Relax".to_string(),
                        enabled: true,
                        notes: None,
                        source: Some(StudyPipelineNodeSource::UiAuthored),
                        stage_kind: StudyPrimitiveStageKind::Relax,
                        payload: BTreeMap::from([
                            ("kind".to_string(), serde_json::json!("relax")),
                            (
                                "relax_algorithm".to_string(),
                                serde_json::json!("llg_overdamped"),
                            ),
                        ]),
                    }),
                    StudyPipelineNode::Macro(MacroStageNode {
                        id: "stage_2_relax_run".to_string(),
                        label: "Relax -> Run".to_string(),
                        enabled: true,
                        notes: Some("Warmup sweep".to_string()),
                        source: Some(StudyPipelineNodeSource::UiAuthored),
                        macro_kind: StudyMacroStageKind::RelaxRun,
                        config: BTreeMap::from([(
                            "run_until_seconds".to_string(),
                            serde_json::json!("1e-9"),
                        )]),
                    }),
                ],
            }),
            table_autosave: None,
            output_storage: None,
            compute_resources: None,
            execution_profile: None,
            execution_layers: Vec::new(),
            initial_state: Some(ScriptBuilderInitialState {
                magnet_name: Some("flower".to_string()),
                source_path: "/tmp/m0.ovf".to_string(),
                format: "ovf".to_string(),
                dataset: Some("values".to_string()),
                sample_index: Some(0),
            }),
            geometries: vec![ScriptBuilderGeometryEntry {
                geometry_name: None,
                source_asset: None,
                name: "flower".to_string(),
                object_id: Some("flower".to_string()),
                region_name: Some("core".to_string()),
                geometry_kind: "ImportedGeometry".to_string(),
                geometry_params: serde_json::json!({
                    "source": "flower.stl",
                    "units": "nm",
                    "translation": [1.0, 2.0, 3.0],
                }),
                bounds_min: Some([-1.0, -2.0, -3.0]),
                bounds_max: Some([1.0, 2.0, 3.0]),
                material: ScriptBuilderMaterialState {
                    ms: Some(752e3),
                    aex: Some(15.5e-12),
                    alpha: Some(0.1),
                    ..Default::default()
                },
                magnetization: ScriptBuilderMagnetizationState {
                    kind: "sampled".to_string(),
                    value: None,
                    seed: None,
                    source_path: Some("m0.ovf".to_string()),
                    source_format: Some("ovf".to_string()),
                    dataset: Some("values".to_string()),
                    sample_index: Some(3),
                    mapping: None,
                    texture_transform: None,
                    preset_kind: None,
                    preset_params: None,
                    preset_version: None,
                    ui_label: None,
                },
                physics_stack: vec![
                    ScriptBuilderMagneticInteractionEntry {
                        kind: ScriptBuilderMagneticInteractionKind::Exchange,
                        enabled: true,
                        params: None,
                    },
                    ScriptBuilderMagneticInteractionEntry {
                        kind: ScriptBuilderMagneticInteractionKind::Demag,
                        enabled: true,
                        params: None,
                    },
                    ScriptBuilderMagneticInteractionEntry {
                        kind: ScriptBuilderMagneticInteractionKind::InterfacialDmi,
                        enabled: true,
                        params: Some(serde_json::json!({
                            "dind": 2.5e-3,
                            "interface_normal": [0.0, 0.0, 1.0],
                        })),
                    },
                    ScriptBuilderMagneticInteractionEntry {
                        kind: ScriptBuilderMagneticInteractionKind::UniaxialAnisotropy,
                        enabled: true,
                        params: Some(serde_json::json!({
                            "ku1": 4.2e4,
                            "ku2": 0.0,
                            "axis": [0.0, 0.0, 1.0],
                        })),
                    },
                ],
                mesh: Some(ScriptBuilderPerGeometryMeshState {
                    mode: "custom".to_string(),
                    size_mode: Some("custom".to_string()),
                    hmax: "10e-9".to_string(),
                    hmin: String::new(),
                    maximum_element_size: Some("10e-9".to_string()),
                    minimum_element_size: Some(String::new()),
                    calibrate_for: Some("general_physics".to_string()),
                    size_preset: Some("normal".to_string()),
                    mesh_strategy: Some("swept_prism".to_string()),
                    order: Some(1),
                    through_thickness_elements: Some(1),
                    through_thickness_distribution: Some("fixed".to_string()),
                    through_thickness_element_ratio: None,
                    through_thickness_symmetric: None,
                    sweep_face_meshing: Some("triangular".to_string()),
                    topology: None,
                    sweep_direction: Some("auto".to_string()),
                    element_family: Some("prism".to_string()),
                    transition_policy: Some("reject".to_string()),
                    exact_layer_count: Some(true),
                    source: None,
                    algorithm_2d: Some(6),
                    algorithm_3d: Some(10),
                    size_factor: Some(0.8),
                    size_from_curvature: Some(16),
                    curvature_factor: Some(String::new()),
                    growth_rate: "1.6".to_string(),
                    maximum_element_growth_rate: Some("1.6".to_string()),
                    narrow_regions: Some(2),
                    narrow_region_resolution: Some(String::new()),
                    resolved_size_from_curvature: None,
                    resolved_narrow_regions: None,
                    resolved_growth_rate: None,
                    smoothing_steps: Some(3),
                    optimize: Some("Netgen".to_string()),
                    optimize_iterations: Some(4),
                    compute_quality: Some(true),
                    per_element_quality: Some(false),
                    bulk_hmax: None,
                    bulk_hmin: None,
                    interface_hmax: None,
                    interface_thickness: None,
                    edge_hmax: Some("8e-9".to_string()),
                    edge_thickness: Some("20e-9".to_string()),
                    edge_transition_distance: Some("30e-9".to_string()),
                    corner_hmax: Some("5e-9".to_string()),
                    corner_extent: Some("12e-9".to_string()),
                    corner_transition_distance: Some("24e-9".to_string()),
                    transition_distance: None,
                    transition_growth: None,
                    size_fields: vec![ScriptBuilderMeshSizeFieldState {
                        kind: "Ball".to_string(),
                        params: serde_json::json!({ "VIn": 1e-9 }),
                    }],
                    operations: vec![ScriptBuilderMeshOperationState {
                        kind: "smooth".to_string(),
                        params: serde_json::json!({ "iterations": 2 }),
                    }],
                    build_requested: true,
                    ..Default::default()
                }),
                object_regions: vec![crate::SceneObjectRegion {
                    region_id: "flower:r1".to_string(),
                    owner_object: "flower".to_string(),
                    name: "hole_refinement".to_string(),
                    shape: crate::SceneRegionShape::Cylinder {
                        radius: 40e-9,
                        height: 30e-9,
                        center: [0.0, 0.0, 0.0],
                        axis: [0.0, 0.0, 1.0],
                    },
                    frame: crate::SceneRegionFrame::Object,
                    enabled: true,
                    priority: 10,
                    mesh_policy: Some(crate::SceneRegionMeshPolicy {
                        maximum_element_size: Some(5e-9),
                        minimum_element_size: Some(2e-9),
                        transition_distance: Some(30e-9),
                        order: Some(1),
                    }),
                    material_overrides: Vec::new(),
                    texture_override: None,
                    material_transition: None,
                    realization_policy: crate::SceneRegionRealizationPolicy::Inherit,
                }],
                allocated_region_ids: vec!["flower:r1".to_string()],
                material_parameter_fields: Vec::new(),
                voronoi_fields: Vec::new(),
                absorbing_boundary: None,
                visualization_hint: Default::default(),
            }],
            mesh_interfaces: vec![ScriptBuilderMeshInterfaceState {
                interface_id: "object:flower|air".to_string(),
                owner_a: "object:flower".to_string(),
                owner_b: "air".to_string(),
                config: ScriptBuilderPerGeometryMeshState {
                    mode: "custom".to_string(),
                    size_mode: Some("custom".to_string()),
                    hmax: String::new(),
                    hmin: String::new(),
                    maximum_element_size: None,
                    minimum_element_size: None,
                    calibrate_for: None,
                    size_preset: None,
                    mesh_strategy: None,
                    order: None,
                    through_thickness_elements: None,
                    through_thickness_distribution: None,
                    through_thickness_element_ratio: None,
                    through_thickness_symmetric: None,
                    sweep_face_meshing: None,
                    topology: None,
                    sweep_direction: None,
                    element_family: None,
                    transition_policy: None,
                    exact_layer_count: None,
                    source: None,
                    algorithm_2d: None,
                    algorithm_3d: None,
                    size_factor: None,
                    size_from_curvature: None,
                    curvature_factor: None,
                    growth_rate: String::new(),
                    maximum_element_growth_rate: None,
                    narrow_regions: None,
                    narrow_region_resolution: None,
                    resolved_size_from_curvature: None,
                    resolved_narrow_regions: None,
                    resolved_growth_rate: None,
                    smoothing_steps: None,
                    optimize: None,
                    optimize_iterations: None,
                    compute_quality: None,
                    per_element_quality: None,
                    bulk_hmax: None,
                    bulk_hmin: None,
                    interface_hmax: Some("4e-9".to_string()),
                    interface_thickness: Some("8e-9".to_string()),
                    edge_hmax: None,
                    edge_thickness: None,
                    edge_transition_distance: None,
                    corner_hmax: None,
                    corner_extent: None,
                    corner_transition_distance: None,
                    transition_distance: Some("24e-9".to_string()),
                    transition_growth: Some(1.2),
                    size_fields: Vec::new(),
                    operations: Vec::new(),
                    build_requested: false,
                    ..Default::default()
                },
            }],
            field_drives: Vec::new(),
            mask_field_drives: Vec::new(),
            planar_monitors: Vec::new(),
            texture_monitors: Vec::new(),
            current_modules: vec![ScriptBuilderCurrentModuleState {
                kind: "antenna_field_source".to_string(),
                name: "cpw_1".to_string(),
                solver: "mqs_2p5d_az".to_string(),
                air_box_factor: 12.0,
                antenna_kind: "CPWAntenna".to_string(),
                antenna_params: serde_json::json!({ "gap": 1e-6 }),
                drive: ScriptBuilderDriveState {
                    current_a: 0.01,
                    frequency_hz: Some(10e9),
                    phase_rad: 0.0,
                    waveform: None,
                },
            }],
            current_transports: Vec::new(),
            spin_transports: Vec::new(),
            spin_torques: Vec::new(),
            oersted_terms: Vec::new(),
            antenna_port_modes: Vec::new(),
            antenna_field_solve_stages: Vec::new(),
            antenna_target_projections: Vec::new(),
            solved_antenna_drives: Vec::new(),
            antenna_spectrum_requests: Vec::new(),
            elasticity_modules: Vec::new(),
            magnetoelastic_modules: Vec::new(),
            piezoelectric_modules: Vec::new(),
            electric_bcs: Vec::new(),
            acoustic_drives: Vec::new(),
            mechanical_bcs: Vec::new(),
            mechanical_interfaces: Vec::new(),
            mechanical_loads: Vec::new(),
            tunnel_barriers: Vec::new(),
            exchange_bias_interfaces: Vec::new(),
            interfacial_anisotropies: Vec::new(),
            external_circuits: Vec::new(),
            excitation_analysis: Some(crate::ScriptBuilderExcitationAnalysisState {
                source: "cpw_1".to_string(),
                method: "dispersion".to_string(),
                propagation_axis: [1.0, 0.0, 0.0],
                k_max_rad_per_m: Some(1e7),
                samples: 256,
            }),
        }
    }

    #[test]
    fn builder_preserves_mechanical_constraints_drives_and_interfaces() {
        let mut raw = serde_json::to_value(sample_builder()).unwrap();
        raw["acoustic_drives"] = serde_json::json!([{
            "kind": "harmonic_surface_traction", "drive_id": "pump",
            "object_id": "flower", "surface": "z+",
            "traction_phasor_pa": [[1.0, 2.0], [0.0, 0.0], [0.0, 0.0]]
        }]);
        raw["mechanical_bcs"] = serde_json::json!([{"kind": "clamped", "surface": "flower:z-"}]);
        raw["mechanical_loads"] = serde_json::json!([
            {"kind": "prescribed_strain", "strain": [0.0, 0.0001, 0.0, -0.003, 0.0, 0.0]},
            {"kind": "prescribed_stress", "stress": [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]},
            {"kind": "body_force", "f": [-10.0, 0.0, 99.0]}
        ]);
        raw["mechanical_interfaces"] = serde_json::json!([{
            "kind": "schoenberg_linear_slip", "id": "contact",
            "object_a": "flower", "object_b": "substrate",
            "k_n_pa_per_m": 1e15, "k_t1_pa_per_m": 2e15, "k_t2_pa_per_m": 3e15,
            "d_n_pa_s_per_m": 4.0, "d_t1_pa_s_per_m": 0.0, "d_t2_pa_s_per_m": 0.0
        }]);
        // The builder also holds drafts before all referenced objects exist.
        let builder: ScriptBuilderState = serde_json::from_value(raw.clone()).unwrap();
        let scene = serde_json::to_value(scene_document_from_script_builder(&builder)).unwrap();
        for key in ["acoustic_drives", "mechanical_bcs", "mechanical_interfaces", "mechanical_loads"] {
            assert_eq!(scene[key], raw[key], "{key}");
        }
    }

    #[test]
    fn scene_mechanics_survive_builder_and_script_overrides() {
        let mut scene = scene_document_from_script_builder(&sample_builder());
        scene.elasticity_modules = serde_json::from_value(serde_json::json!([{
            "id": "elastic", "object_id": "flower", "density_kg_m3": 7900.0,
            "stiffness": {"symmetry": "cubic", "c11_pa": 2e11, "c12_pa": 1e11, "c44_pa": 8e10}
        }])).unwrap();
        scene.mechanical_bcs = serde_json::from_value(serde_json::json!([
            {"kind": "clamped", "surface": "flower:z-"}
        ])).unwrap();
        scene.mechanical_loads = vec![fullmag_ir::MechanicalLoadIR::BodyForce {
            f: [1.0e8, -2.0e8, 3.0e8],
        }];
        let mut raw = serde_json::to_value(&scene).unwrap();
        let params = serde_json::json!({
            "mechanics": "elastodynamics", "mechanical_scheme": "verlet",
            "rho_inf": 0.0, "mechanical_layout": "lebedev_4grid",
            "mechanical_dt": 1e-14, "kinematics": "small_strain",
            "eigen_include_mechanics": false, "frequency_include_mechanics": true,
            "frequency_mechanical_damping_policy": "include",
            "frequency_equilibrium_mechanics": {"u0_tensor_id": "stage_handoff:previous_relax"}
        });
        raw["study"]["stages"][0].as_object_mut().unwrap()
            .extend(params.as_object().unwrap().clone());
        let scene: SceneDocument = serde_json::from_value(raw).unwrap();
        let builder = scene_document_to_script_builder(&scene).unwrap();
        let restored = scene_document_from_script_builder(&builder);
        assert_eq!(restored.mechanical_bcs, scene.mechanical_bcs);
        assert_eq!(restored.mechanical_loads, scene.mechanical_loads);
        assert_eq!(restored.mechanical_loads.len(), 1);
        let overrides = scene_document_to_script_builder_overrides(&restored).unwrap();
        assert_eq!(overrides["mechanical_loads"], serde_json::to_value(&scene.mechanical_loads).unwrap());
        let mut cleared = restored.clone();
        cleared.mechanical_loads.clear();
        assert_eq!(scene_document_to_script_builder_overrides(&cleared).unwrap()["mechanical_loads"], serde_json::json!([]));
        assert_eq!(overrides["piezoelectric_modules"], serde_json::json!([]));
        assert_eq!(overrides["electric_bcs"], serde_json::json!([]));
        for (key, value) in params.as_object().unwrap() {
            assert_eq!(&overrides["stages"][0][key], value, "{key}");
        }
    }

    #[test]
    fn scene_stage_numeric_scalars_round_trip_through_builder_text() {
        let mut scene_value =
            serde_json::to_value(scene_document_from_script_builder(&sample_builder()))
                .expect("sample scene should serialize");
        let stage = &mut scene_value["study"]["stages"][0];
        stage["until_seconds"] = serde_json::json!(2e-12);
        stage["fixed_timestep"] = serde_json::json!(1e-13);
        stage["torque_tolerance"] = serde_json::json!(1e-5);
        stage["energy_tolerance"] = serde_json::json!(1e-9);
        stage["max_steps"] = serde_json::json!(25);
        stage["eigen_count"] = serde_json::json!(12);
        stage["eigen_target_frequency"] = serde_json::json!(4e9);
        stage["eigen_k_vector"] = serde_json::json!([1.0, 0.0, 0.0]);
        stage["future_stage_field"] = serde_json::json!({ "retained": true });

        let scene: SceneDocument =
            serde_json::from_value(scene_value).expect("numeric scene stage should deserialize");
        let canonical = serde_json::to_value(&scene).expect("canonical scene should serialize");
        assert_eq!(canonical["study"]["stages"][0]["until_seconds"], 2e-12);
        assert_eq!(canonical["study"]["stages"][0]["fixed_timestep"], 1e-13);
        assert_eq!(canonical["study"]["stages"][0]["torque_tolerance"], 1e-5);
        assert_eq!(canonical["study"]["stages"][0]["energy_tolerance"], 1e-9);
        assert_eq!(canonical["study"]["stages"][0]["max_steps"], 25);
        assert_eq!(canonical["study"]["stages"][0]["eigen_count"], 12);
        assert_eq!(
            canonical["study"]["stages"][0]["eigen_target_frequency"],
            4e9
        );
        assert_eq!(
            canonical["study"]["stages"][0]["eigen_k_vector"],
            serde_json::json!([1.0, 0.0, 0.0])
        );
        assert_eq!(
            canonical["study"]["stages"][0]["future_stage_field"]["retained"],
            true
        );

        let builder = scene_document_to_script_builder(&scene)
            .expect("numeric stage should adapt to the text-oriented builder");
        let builder_stage = &builder.stages[0];
        assert_eq!(builder_stage.until_seconds.parse::<f64>().unwrap(), 2e-12);
        assert_eq!(builder_stage.fixed_timestep.parse::<f64>().unwrap(), 1e-13);
        assert_eq!(builder_stage.torque_tolerance.parse::<f64>().unwrap(), 1e-5);
        assert_eq!(builder_stage.energy_tolerance.parse::<f64>().unwrap(), 1e-9);
        assert_eq!(builder_stage.max_steps.parse::<u64>().unwrap(), 25);
        assert_eq!(builder_stage.eigen_count.parse::<u64>().unwrap(), 12);
        assert_eq!(
            builder_stage.eigen_target_frequency.parse::<f64>().unwrap(),
            4e9
        );
        assert_eq!(builder_stage.eigen_k_vector, "1,0,0");
        assert_eq!(
            builder_stage.extra["future_stage_field"]["retained"],
            true
        );
        let overrides = scene_document_to_script_builder_overrides(&scene)
            .expect("numeric stage scalars should remain numeric in overrides");
        assert_eq!(overrides["stages"][0]["until_seconds"], 2e-12);
        assert_eq!(overrides["stages"][0]["fixed_timestep"], 1e-13);
        assert_eq!(overrides["stages"][0]["torque_tolerance"], 1e-5);
        assert_eq!(overrides["stages"][0]["energy_tolerance"], 1e-9);
        assert_eq!(overrides["stages"][0]["max_steps"], 25);
        assert_eq!(overrides["stages"][0]["eigen_count"], 12);
        assert_eq!(overrides["stages"][0]["eigen_target_frequency"], 4e9);
        assert_eq!(
            overrides["stages"][0]["eigen_k_vector"],
            serde_json::json!([1.0, 0.0, 0.0])
        );
    }

    #[test]
    fn scene_stage_adaptive_numeric_values_round_trip_through_builder_text() {
        let mut scene_value =
            serde_json::to_value(scene_document_from_script_builder(&sample_builder()))
                .expect("sample scene should serialize");
        let stage = &mut scene_value["study"]["stages"][0];
        stage["kind"] = serde_json::json!("relax");
        stage["entrypoint_kind"] = serde_json::json!("flat_relax");
        stage["algorithm"] = serde_json::json!("llg_overdamped");
        stage["fixed_timestep"] = serde_json::json!("");
        stage["adaptive_timestep"] = serde_json::json!({
            "tolerance_mode": "advanced",
            "atol": 1e-8,
            "rtol": 1e-5,
            "dt_initial": 1e-13,
            "dt_min": 1e-16,
            "dt_max": 1e-12,
            "safety": 0.9,
            "growth_limit": 2.0,
            "shrink_limit": 0.2
        });

        let scene: SceneDocument =
            serde_json::from_value(scene_value).expect("numeric adaptive stage should deserialize");
        let canonical = serde_json::to_value(&scene).expect("scene should serialize");
        assert_eq!(
            canonical["study"]["stages"][0]["adaptive_timestep"]["atol"],
            1e-8
        );
        assert_eq!(
            canonical["study"]["stages"][0]["adaptive_timestep"]["dt_max"],
            1e-12
        );

        let builder = scene_document_to_script_builder(&scene)
            .expect("adaptive scene should adapt to the text-oriented builder");
        let adaptive = builder.stages[0]
            .adaptive_timestep
            .as_ref()
            .expect("builder should retain adaptive policy");
        assert_eq!(adaptive.atol.parse::<f64>().unwrap(), 1e-8);
        assert_eq!(adaptive.rtol.parse::<f64>().unwrap(), 1e-5);
        assert_eq!(adaptive.dt_initial.parse::<f64>().unwrap(), 1e-13);
        assert_eq!(adaptive.dt_min.parse::<f64>().unwrap(), 1e-16);
        assert_eq!(adaptive.dt_max.parse::<f64>().unwrap(), 1e-12);
        assert_eq!(adaptive.safety.parse::<f64>().unwrap(), 0.9);
        assert_eq!(adaptive.growth_limit.parse::<f64>().unwrap(), 2.0);
        assert_eq!(adaptive.shrink_limit.parse::<f64>().unwrap(), 0.2);

        let overrides = scene_document_to_script_builder_overrides(&scene)
            .expect("adaptive numeric values should remain numeric in overrides");
        assert_eq!(
            overrides["stages"][0]["adaptive_timestep"]["atol"],
            1e-8
        );
        assert_eq!(
            overrides["stages"][0]["adaptive_timestep"]["dt_max"],
            1e-12
        );
    }

    #[test]
    fn scene_stage_reader_normalizes_valid_legacy_numbers_and_preserves_invalid_drafts() {
        let mut scene_value =
            serde_json::to_value(scene_document_from_script_builder(&sample_builder()))
                .expect("sample scene should serialize");
        let stage = &mut scene_value["study"]["stages"][0];
        stage["until_seconds"] = serde_json::json!("2e-12");
        stage["fixed_timestep"] = serde_json::json!("1e-13");
        stage["torque_tolerance"] = serde_json::json!("1e-5");
        stage["energy_tolerance"] = serde_json::json!("1e-9");
        stage["max_steps"] = serde_json::json!("25");
        stage["eigen_count"] = serde_json::json!("12");
        stage["eigen_target_frequency"] = serde_json::json!("4e9");
        stage["eigen_k_vector"] = serde_json::json!("1, 2, 3");
        stage["adaptive_timestep"] = serde_json::json!({
            "tolerance_mode": "advanced",
            "atol": "1e-8",
            "rtol": "1e-5",
            "dt_initial": "1e-13",
            "dt_min": "1e-16",
            "dt_max": "1e-12",
            "safety": "0.9",
            "growth_limit": "2.0",
            "shrink_limit": "0.2"
        });
        let legacy_scene: SceneDocument =
            serde_json::from_value(scene_value.clone()).expect("legacy numeric text is readable");
        let canonical = serde_json::to_value(&legacy_scene).expect("scene should serialize");
        assert_eq!(canonical["study"]["stages"][0]["until_seconds"], 2e-12);
        assert_eq!(canonical["study"]["stages"][0]["fixed_timestep"], 1e-13);
        assert_eq!(canonical["study"]["stages"][0]["torque_tolerance"], 1e-5);
        assert_eq!(canonical["study"]["stages"][0]["energy_tolerance"], 1e-9);
        assert_eq!(canonical["study"]["stages"][0]["max_steps"], 25);
        assert_eq!(canonical["study"]["stages"][0]["eigen_count"], 12);
        assert_eq!(
            canonical["study"]["stages"][0]["eigen_target_frequency"],
            4e9
        );
        assert_eq!(
            canonical["study"]["stages"][0]["eigen_k_vector"],
            serde_json::json!([1.0, 2.0, 3.0])
        );
        assert_eq!(
            canonical["study"]["stages"][0]["adaptive_timestep"]["atol"],
            1e-8
        );

        let stage = &mut scene_value["study"]["stages"][0];
        stage["until_seconds"] = serde_json::json!("unfinished duration");
        stage["fixed_timestep"] = serde_json::json!("");
        stage["torque_tolerance"] = serde_json::json!("unfinished torque");
        stage["max_steps"] = serde_json::json!("unfinished count");
        stage["eigen_k_vector"] = serde_json::json!("unfinished vector");
        stage["future_stage_field"] = serde_json::json!({ "retained": true });
        let draft_scene: SceneDocument =
            serde_json::from_value(scene_value).expect("legacy text draft should be retained");
        let preserved = serde_json::to_value(&draft_scene).expect("draft should serialize");
        assert_eq!(
            preserved["study"]["stages"][0]["until_seconds"],
            "unfinished duration"
        );
        assert!(preserved["study"]["stages"][0]
            .get("fixed_timestep")
            .is_none());
        assert_eq!(
            preserved["study"]["stages"][0]["torque_tolerance"],
            "unfinished torque"
        );
        assert_eq!(
            preserved["study"]["stages"][0]["max_steps"],
            "unfinished count"
        );
        assert_eq!(
            preserved["study"]["stages"][0]["eigen_k_vector"],
            "unfinished vector"
        );
        assert_eq!(
            preserved["study"]["stages"][0]["future_stage_field"]["retained"],
            true
        );

        let builder = scene_document_to_script_builder(&draft_scene)
            .expect("invalid non-solver draft text should remain in builder state");
        assert_eq!(builder.stages[0].until_seconds, "unfinished duration");
        assert_eq!(builder.stages[0].fixed_timestep, "");
        assert_eq!(builder.stages[0].torque_tolerance, "unfinished torque");
        assert_eq!(builder.stages[0].max_steps, "unfinished count");
        assert_eq!(builder.stages[0].eigen_k_vector, "unfinished vector");
        let adaptive = builder.stages[0]
            .adaptive_timestep
            .as_ref()
            .expect("legacy adaptive values should reach the builder reader");
        assert_eq!(adaptive.atol.parse::<f64>().unwrap(), 1e-8);
        assert_eq!(adaptive.dt_max.parse::<f64>().unwrap(), 1e-12);
        assert_eq!(
            builder.stages[0].extra["future_stage_field"]["retained"],
            true
        );
        let error = scene_document_to_script_builder_overrides(&draft_scene)
            .expect_err("script export must not turn invalid drafts into null values");
        assert!(error.message.contains("until_seconds"), "{}", error.message);
    }

    #[test]
    fn scene_stage_numeric_reader_rejects_non_scalar_and_non_u64_json_values() {
        for invalid in [
            serde_json::json!(null),
            serde_json::json!(true),
            serde_json::json!({ "value": 1 }),
            serde_json::json!([1]),
        ] {
            for field in [
                "until_seconds",
                "fixed_timestep",
                "torque_tolerance",
                "energy_tolerance",
                "max_steps",
                "eigen_count",
                "eigen_target_frequency",
                "eigen_k_vector",
            ] {
                let mut scene_value = serde_json::json!({
                    "version": "scene.v2",
                    "study": { "stages": [{
                        "kind": "run",
                        "entrypoint_kind": "flat_run"
                    }]}
                });
                scene_value["study"]["stages"][0][field] = invalid.clone();
                assert!(
                    serde_json::from_value::<SceneDocument>(scene_value).is_err(),
                    "{field} must reject {invalid}"
                );
            }
        }

        for invalid in [serde_json::json!(-1), serde_json::json!(1.5)] {
            let mut scene_value = serde_json::json!({
                "version": "scene.v2",
                "study": { "stages": [{
                    "kind": "relax",
                    "entrypoint_kind": "flat_relax",
                    "max_steps": 1
                }]}
            });
            scene_value["study"]["stages"][0]["max_steps"] = invalid.clone();
            assert!(
                serde_json::from_value::<SceneDocument>(scene_value).is_err(),
                "max_steps must reject {invalid}"
            );
        }

        let mut scene_value = serde_json::json!({
            "version": "scene.v2",
            "study": { "stages": [{
                "kind": "relax",
                "entrypoint_kind": "flat_relax",
                "adaptive_timestep": { "tolerance_mode": "advanced" }
            }]}
        });
        scene_value["study"]["stages"][0]["adaptive_timestep"]["atol"] =
            serde_json::json!(true);
        assert!(
            serde_json::from_value::<SceneDocument>(scene_value).is_err(),
            "adaptive scalar fields must reject nonnumeric JSON values"
        );
    }

    #[test]
    fn compute_resources_survive_scene_builder_overrides_and_model() {
        // Shared Python/Rust wire fixture includes native/BLAS threads, target,
        // memory, GPU placement, and distributed intent: preserve every field.
        let expected: Value = serde_json::from_str(include_str!(
            "../../../packages/fullmag-py/tests/fixtures/compute_resources.v1.json"
        ))
        .unwrap();
        let mut authored =
            serde_json::to_value(scene_document_from_script_builder(&sample_builder())).unwrap();
        authored["study"]["compute_resources"] = expected.clone();
        let scene: SceneDocument =
            serde_json::from_value(authored).expect("Python-authored typed resources decode");
        let resources: fullmag_ir::ComputeResourcesIR =
            serde_json::from_value(expected.clone()).unwrap();
        resources.validate().unwrap();
        assert_eq!(scene.study.compute_resources.as_ref(), Some(&resources));
        let builder = scene_document_to_script_builder(&scene).expect("typed scene validates");
        assert_eq!(builder.compute_resources.as_ref(), Some(&resources));
        let round_trip = scene_document_from_script_builder(&builder);
        assert_eq!(round_trip.study.compute_resources, Some(resources));
        assert_eq!(
            scene_document_to_script_builder_overrides(&scene).unwrap()["compute_resources"],
            expected
        );
        let model = crate::scene_document_model_definition(&scene).unwrap();
        assert_eq!(model.discretization.unwrap()["compute_resources"], expected);
    }

    #[test]
    fn absent_compute_resources_preserves_legacy_authoring() {
        let builder = sample_builder();
        let scene = scene_document_from_script_builder(&builder);
        assert!(
            serde_json::to_value(&builder)
                .unwrap()
                .get("compute_resources")
                .is_none()
        );
        assert!(
            serde_json::to_value(&scene).unwrap()["study"]
                .get("compute_resources")
                .is_none()
        );
        assert!(
            scene_document_to_script_builder_overrides(&scene)
                .unwrap()
                .get("compute_resources")
                .is_none()
        );
        let model = crate::scene_document_model_definition(&scene).unwrap();
        assert!(
            model
                .discretization
                .unwrap()
                .get("compute_resources")
                .is_none()
        );
        assert_eq!(
            scene_document_to_script_builder(&scene)
                .unwrap()
                .cpu_threads,
            builder.cpu_threads
        );
    }

    #[test]
    fn malformed_compute_resources_are_not_silently_dropped() {
        let scene = scene_document_from_script_builder(&sample_builder());
        for invalid in [
            serde_json::json!({"schema_version":"compute_resources.v0"}),
            serde_json::json!({"schema_version":"compute_resources.v1", "cpu":{"threads":30,"native_threads":31}}),
        ] {
            let mut authored = serde_json::to_value(&scene).unwrap();
            authored["study"]["compute_resources"] = invalid;
            let decoded: SceneDocument = serde_json::from_value(authored).unwrap();
            let error = scene_document_to_script_builder(&decoded)
                .expect_err("invalid typed resource intent must fail");
            assert!(error.message.contains("compute_resources"));
        }
        let mut authored = serde_json::to_value(&scene).unwrap();
        authored["study"]["compute_resources"] = serde_json::json!({"schema_version":"compute_resources.v1", "unknown_resource_field":1});
        assert!(serde_json::from_value::<SceneDocument>(authored).is_err());
    }

    fn sample_execution_profile() -> fullmag_ir::ExecutionProfileIR {
        fullmag_ir::ExecutionProfileIR {
            schema_version: fullmag_ir::EXECUTION_PROFILE_SCHEMA.to_string(),
            profile_id: "exec:authoring-roundtrip".to_string(),
            version: "2".to_string(),
            description: "Authored execution profile".to_string(),
            defaults: fullmag_ir::ExecutionRequestPatchIR {
                backend: fullmag_ir::FieldPatch::Value(fullmag_ir::BackendTarget::Fem),
                ..Default::default()
            },
        }
    }

    fn sample_execution_layer() -> fullmag_ir::ExecutionRequestLayerIR {
        fullmag_ir::ExecutionRequestLayerIR {
            origin: fullmag_ir::ExecutionFieldOriginIR {
                kind: fullmag_ir::ExecutionOriginKindIR::Script,
                location: "study.script".to_string(),
            },
            request: fullmag_ir::ExecutionRequestPatchIR {
                device: fullmag_ir::FieldPatch::Value(fullmag_ir::ExecutionDevice::Cpu),
                ..Default::default()
            },
        }
    }

    #[test]
    fn execution_profile_and_layers_round_trip_through_scene_overrides_and_model() {
        let mut builder = sample_builder();
        let profile = sample_execution_profile();
        let layers = vec![sample_execution_layer()];
        builder.execution_profile = Some(profile.clone());
        builder.execution_layers = layers.clone();

        let scene = scene_document_from_script_builder(&builder);
        assert_eq!(scene.study.execution_profile, Some(profile.clone()));
        assert_eq!(scene.study.execution_layers, layers);

        let round_trip = scene_document_to_script_builder(&scene).expect("scene should validate");
        assert_eq!(round_trip.execution_profile, Some(profile.clone()));
        assert_eq!(round_trip.execution_layers, layers);

        let overrides = scene_document_to_script_builder_overrides(&scene)
            .expect("scene overrides should serialize");
        assert_eq!(
            overrides["execution_profile"],
            serde_json::to_value(&profile).unwrap()
        );
        assert_eq!(
            overrides["execution_layers"],
            serde_json::to_value(&layers).unwrap()
        );

        let model = crate::scene_document_model_definition(&scene).expect("model projection");
        let discretization = model.discretization.expect("discretization projection");
        assert_eq!(
            discretization["execution_profile"],
            serde_json::to_value(&profile).unwrap()
        );
        assert_eq!(
            discretization["execution_layers"],
            serde_json::to_value(&layers).unwrap()
        );
    }

    #[test]
    fn absent_execution_profile_keeps_legacy_serialization_omitted() {
        let builder = sample_builder();
        let scene = scene_document_from_script_builder(&builder);

        let builder_json = serde_json::to_value(&builder).unwrap();
        let scene_json = serde_json::to_value(&scene).unwrap();
        let overrides = scene_document_to_script_builder_overrides(&scene)
            .expect("legacy scene overrides should serialize");
        let model = crate::scene_document_model_definition(&scene).expect("model projection");
        let discretization = model.discretization.expect("discretization projection");

        assert!(builder_json.get("execution_profile").is_none());
        assert!(builder_json.get("execution_layers").is_none());
        assert!(scene_json["study"].get("execution_profile").is_none());
        assert!(scene_json["study"].get("execution_layers").is_none());
        assert!(overrides.get("execution_profile").is_none());
        assert!(overrides.get("execution_layers").is_none());
        assert!(discretization.get("execution_profile").is_none());
        assert!(discretization.get("execution_layers").is_none());
    }

    #[test]
    fn malformed_execution_profile_intent_is_rejected() {
        let mut scene = scene_document_from_script_builder(&sample_builder());
        scene.study.execution_layers = vec![sample_execution_layer()];
        let error = scene_document_to_script_builder(&scene).expect_err("layers need a profile");
        assert!(error.message.contains("execution_layers require"));

        scene.study.execution_profile = Some(sample_execution_profile());
        scene
            .study
            .execution_profile
            .as_mut()
            .unwrap()
            .schema_version = "execution_profile.v0".into();
        let error = scene_document_to_script_builder(&scene).expect_err("schema must be supported");
        assert!(
            error
                .message
                .contains("unsupported execution profile schema")
        );

        scene.study.execution_profile = Some(sample_execution_profile());
        scene
            .study
            .execution_profile
            .as_mut()
            .unwrap()
            .profile_id
            .clear();
        let error = scene_document_to_script_builder(&scene).expect_err("profile id must validate");
        assert!(error.message.contains("execution profile profile_id"));

        scene.study.execution_profile = Some(sample_execution_profile());
        scene.study.execution_layers[0].origin.kind =
            fullmag_ir::ExecutionOriginKindIR::ProductDefault;
        let error =
            scene_document_to_script_builder(&scene).expect_err("layer origin must be authored");
        assert!(
            error
                .message
                .contains("must identify an authored request layer")
        );

        scene.study.execution_layers[0].origin.kind = fullmag_ir::ExecutionOriginKindIR::Script;
        scene.study.execution_layers[0].origin.location.clear();
        let error = scene_document_to_script_builder(&scene).expect_err("origin must validate");
        assert!(
            error
                .message
                .contains("execution_layers[0].origin is invalid")
        );

        let mut scene_json =
            serde_json::to_value(scene_document_from_script_builder(&sample_builder())).unwrap();
        scene_json["study"]["execution_profile"] =
            serde_json::to_value(sample_execution_profile()).unwrap();
        scene_json["study"]["execution_layers"] = serde_json::json!([{
            "origin": {"kind": "script", "location": "study.script"},
            "request": {},
            "unknown": true
        }]);
        assert!(serde_json::from_value::<SceneDocument>(scene_json).is_err());
    }

    #[test]
    fn execution_profile_rejects_legacy_change_device_stages() {
        let mut builder = sample_builder();
        builder.stages.push(
            serde_json::from_value(serde_json::json!({
                "kind": "change_device",
                "entrypoint_kind": "flat_change_device"
            }))
            .expect("legacy change_device stage should deserialize"),
        );
        builder.study_pipeline = Some(StudyPipelineDocument {
            version: "study_pipeline.v1".to_string(),
            nodes: vec![StudyPipelineNode::Group(crate::StageGroupNode {
                id: "group_1".to_string(),
                label: "Legacy device action".to_string(),
                enabled: true,
                notes: None,
                source: Some(StudyPipelineNodeSource::ScriptImported),
                collapsed: false,
                children: vec![
                    StudyPipelineNode::Primitive(PrimitiveStageNode {
                        id: "stage_change_device".to_string(),
                        label: "Change device".to_string(),
                        enabled: true,
                        notes: None,
                        source: Some(StudyPipelineNodeSource::ScriptImported),
                        stage_kind: StudyPrimitiveStageKind::ChangeDevice,
                        payload: BTreeMap::from([(
                            "kind".to_string(),
                            serde_json::json!("change_device"),
                        )]),
                    }),
                    StudyPipelineNode::Macro(MacroStageNode {
                        id: "macro_relax_run".to_string(),
                        label: "Relax then run".to_string(),
                        enabled: true,
                        notes: None,
                        source: Some(StudyPipelineNodeSource::ScriptImported),
                        macro_kind: StudyMacroStageKind::RelaxRun,
                        config: BTreeMap::new(),
                    }),
                ],
            })],
        });

        let mut scene = scene_document_from_script_builder(&builder);
        scene_document_to_script_builder(&scene)
            .expect("legacy change_device stages remain valid without a profile");

        scene.study.execution_profile = Some(sample_execution_profile());
        let error = scene_document_to_script_builder(&scene)
            .expect_err("flat change_device stages conflict with a profile");
        assert!(
            error
                .message
                .starts_with("execution_profile_change_device_stage_conflict")
        );
        assert!(
            error
                .message
                .contains("canonical StudyPlan layers/references")
        );

        scene.study.stages.clear();
        let error = scene_document_to_script_builder(&scene)
            .expect_err("nested pipeline change_device stages conflict with a profile");
        assert!(
            error
                .message
                .contains("study.study_pipeline.nodes[0].children[0]")
        );
    }

    #[test]
    fn geometry_order_survives_scene_draft_and_overrides() {
        use fullmag_ir::FemGeometryOrderIR::{Auto, Linear, Quadratic};

        let mut builder = sample_builder();
        builder.requested_backend = Some("fem".into());
        builder.mesh.order = Some(1);
        for order in [None, Some(Auto), Some(Linear), Some(Quadratic)] {
            builder.fem_geometry_order = order;
            let scene = scene_document_from_script_builder(&builder);
            let wire = serde_json::to_value(&scene).unwrap();
            assert_eq!(wire["study"].get("fem_geometry_order").is_some(), order.is_some());
            let restored: SceneDocument = serde_json::from_value(wire).unwrap();
            let draft = scene_document_to_script_builder(&restored).unwrap();
            assert_eq!(draft.fem_geometry_order, order);
            assert_eq!(draft.mesh.order, Some(1));
            let overrides = scene_document_to_script_builder_overrides(&restored).unwrap();
            assert_eq!(overrides["runtime_selection"]["fem_geometry_order"], serde_json::json!(order));
        }
    }

    #[test]
    fn p2_formulation_is_optional_and_round_trips_as_explicit_intent_only() {
        use fullmag_ir::FemP2FormulationIR::{BernsteinLumped, LagrangeConsistent};

        let mut builder = sample_builder();
        builder.requested_backend = Some("fem".into());
        builder.requested_device = Some("cpu".into());
        builder.requested_precision = Some("double".into());
        builder.mesh.order = Some(1);
        builder.fem_magnetization_order = Some(2);
        builder.fem_geometry_order = Some(fullmag_ir::FemGeometryOrderIR::Quadratic);
        for formulation in [None, Some(BernsteinLumped), Some(LagrangeConsistent)] {
            builder.fem_p2_formulation = formulation;
            let scene = scene_document_from_script_builder(&builder);
            let wire = serde_json::to_value(&scene).unwrap();
            assert_eq!(wire["study"].get("fem_p2_formulation").is_some(), formulation.is_some());
            let restored: SceneDocument = serde_json::from_value(wire).unwrap();
            let draft = scene_document_to_script_builder(&restored).unwrap();
            assert_eq!(draft.fem_p2_formulation, formulation);
            let overrides = scene_document_to_script_builder_overrides(&restored).unwrap();
            assert_eq!(overrides["runtime_selection"].get("fem_p2_formulation").is_some(), formulation.is_some());
            assert_eq!(overrides["runtime_selection"]["fem_p2_formulation"], serde_json::json!(formulation));
        }
        let mut invalid = scene_document_from_script_builder(&builder);
        invalid.study.fem_geometry_order = Some(fullmag_ir::FemGeometryOrderIR::Linear);
        assert_eq!(
            scene_document_to_script_builder(&invalid).unwrap().fem_p2_formulation,
            Some(LagrangeConsistent),
        );
        for order in [None, Some(1)] {
            invalid.study.fem_magnetization_order = order;
            assert!(scene_document_to_script_builder(&invalid).unwrap_err().message.contains("fem_p2_formulation"));
        }
    }

    #[test]
    fn magnetic_order_round_trips_independently_of_tet4_and_potential() {
        let mut builder = sample_builder();
        builder.requested_backend = Some("fem".into());
        builder.requested_device = Some("cpu".into());
        builder.requested_precision = Some("double".into());
        builder.mesh.order = Some(1);
        for order in [None, Some(1), Some(2)] {
            builder.fem_magnetization_order = order;
            let scene = scene_document_from_script_builder(&builder);
            let serialized = serde_json::to_value(&scene).unwrap();
            assert_eq!(serialized["study"].get("fem_magnetization_order").is_some(), order.is_some());
            let restored: SceneDocument = serde_json::from_value(serialized).unwrap();
            assert_eq!(restored.study.fem_magnetization_order, order);
            let draft = scene_document_to_script_builder(&restored).unwrap();
            assert_eq!(draft.fem_magnetization_order, order);
            assert_eq!(draft.mesh.order, Some(1));
            let overrides = scene_document_to_script_builder_overrides(&restored).unwrap();
            assert_eq!(overrides["runtime_selection"]["fem_magnetization_order"], serde_json::json!(order));
            assert_eq!(overrides["mesh"]["order"], 1);
        }
        let mut invalid = scene_document_from_script_builder(&builder);
        invalid.study.fem_magnetization_order = Some(3);
        assert!(scene_document_to_script_builder(&invalid).unwrap_err().message.contains("fem_magnetization_order"));
        invalid.study.fem_magnetization_order = Some(2);
        invalid.study.requested_backend = "fdm".into();
        assert!(scene_document_to_script_builder(&invalid).unwrap_err().message.contains("fem_magnetization_order"));
    }

    #[test]
    fn fem_accuracy_contract_survives_builder_scene_and_overrides() {
        let raw = serde_json::json!({
            "schema_version": "fullmag.fem.demag_accuracy.v1",
            "profile": "mumax3_sp4_v1",
            "required_potential_order": 2,
            "required_topology": "all_tet",
        });
        let mut builder = sample_builder();
        builder.fem_demag_accuracy_contract = Some(serde_json::from_value(raw.clone()).unwrap());
        let scene = scene_document_from_script_builder(&builder);
        let restored = scene_document_to_script_builder(&scene).unwrap();
        assert_eq!(restored.fem_demag_accuracy_contract, builder.fem_demag_accuracy_contract);
        let overrides = scene_document_to_script_builder_overrides(&scene).unwrap();
        assert_eq!(overrides["runtime_selection"]["fem_demag_accuracy_contract"], raw);
    }

    #[test]
    fn scene_document_round_trips_script_builder_state() {
        let mut builder = sample_builder();
        builder.antenna_port_modes = vec![serde_json::from_value(serde_json::json!({
            "schema_version": "antenna_port_mode.v2",
            "id": "port_1",
            "source_object_id": "antenna_1",
            "current_transport_id": "transport_1",
            "branches": [{
                "id": "signal",
                "inlet_terminal_ref": "signal_in",
                "outlet_terminal_ref": "signal_out",
                "signed_weight": 1.0
            }, {
                "id": "return",
                "inlet_terminal_ref": "return_in",
                "outlet_terminal_ref": "return_out",
                "signed_weight": -1.0
            }]
        }))
        .expect("port fixture")];
        builder.antenna_field_solve_stages = vec![serde_json::from_value(serde_json::json!({
            "id": "solve_1",
            "source_object_id": "antenna_1",
            "current_transport_id": "transport_1",
            "port_mode_ids": ["port_1"],
            "conservative_current_view_ref": "transport_1:rt0",
            "model": "quasistatic_conduction_biot_savart3d",
            "oersted_realization": "direct_tetra_quadrature",
            "conductor_mesh_policy": "authored_shared_domain",
            "field_sampling_domain": {"kind": "global"},
            "target_refs": [{"kind": "global"}],
            "solver_policy": "production_default",
            "outputs": [{"id": "basis", "quantity": "H_ant_basis"}]
        }))
        .expect("field solve fixture")];
        builder.antenna_target_projections = vec![serde_json::from_value(serde_json::json!({
            "id": "projection_1",
            "solution": {
                "stage_id": "solve_1",
                "output_id": "basis",
                "asset_id": "asset_1",
                "content_digest": "sha256:asset"
            },
            "target": {"kind": "global"},
            "output_id": "projected"
        }))
        .expect("projection fixture")];
        builder.solved_antenna_drives = vec![serde_json::from_value(serde_json::json!({
            "id": "drive_1",
            "name": "Drive 1",
            "projection_ref": "projection_1",
            "port_mode_id": "port_1",
            "peak_current_a": 0.01,
            "waveform": {"kind": "constant"},
            "time_origin": "stage_local",
            "activation": {"kind": "all_time_evolution"}
        }))
        .expect("drive fixture")];
        builder.antenna_spectrum_requests = vec![serde_json::from_value(serde_json::json!({
            "id": "spectrum_1",
            "solution_ref": {
                "stage_id": "solve_1",
                "output_id": "basis",
                "asset_id": "asset_1",
                "content_digest": "sha256:asset"
            },
            "target": {"kind": "global"},
            "transform": "spatial_fft",
            "sampling_plane": {
                "origin_m": [0.0, 0.0, 0.0],
                "axis_u": [1.0, 0.0, 0.0],
                "axis_v": [0.0, 1.0, 0.0],
                "extent_u_m": 1.0,
                "extent_v_m": 1.0,
                "sample_count_u": 2,
                "sample_count_v": 2,
                "interpolation": "fem_element",
                "outside_policy": "error"
            },
            "window": "rectangular",
            "normalization": "integral_si",
            "component": "x",
            "output_id": "spectrum_out"
        }))
        .expect("spectrum fixture")];
        let scene = scene_document_from_script_builder(&builder);
        let round_trip = scene_document_to_script_builder(&scene).expect("scene should validate");

        assert_eq!(scene.version, "scene.v2");
        assert_eq!(round_trip.revision, builder.revision);
        assert_eq!(round_trip.backend, builder.backend);
        assert_eq!(round_trip.external_field, builder.external_field);
        assert_eq!(round_trip.solver, builder.solver);
        assert_eq!(round_trip.mesh, builder.mesh);
        assert_eq!(round_trip.universe, builder.universe);
        assert_eq!(round_trip.study_pipeline, builder.study_pipeline);
        assert_eq!(round_trip.table_autosave, builder.table_autosave);
        assert_eq!(round_trip.mesh_interfaces, builder.mesh_interfaces);
        assert_eq!(round_trip.initial_state, builder.initial_state);
        assert_eq!(round_trip.current_modules, builder.current_modules);
        assert_eq!(round_trip.excitation_analysis, builder.excitation_analysis);
        assert_eq!(round_trip.antenna_port_modes, builder.antenna_port_modes);
        assert_eq!(
            round_trip.antenna_field_solve_stages,
            builder.antenna_field_solve_stages
        );
        assert_eq!(
            round_trip.antenna_target_projections,
            builder.antenna_target_projections
        );
        assert_eq!(round_trip.solved_antenna_drives, builder.solved_antenna_drives);
        assert_eq!(
            round_trip.antenna_spectrum_requests,
            builder.antenna_spectrum_requests
        );
        let overrides = scene_document_to_script_builder_overrides(&scene)
            .expect("antenna collections should survive rewrite overrides");
        assert_eq!(overrides["antenna_port_modes"][0]["id"], "port_1");
        assert_eq!(
            overrides["antenna_field_solve_stages"][0]["id"],
            "solve_1"
        );
        assert_eq!(
            overrides["antenna_target_projections"][0]["id"],
            "projection_1"
        );
        assert_eq!(overrides["solved_antenna_drives"][0]["id"], "drive_1");
        assert_eq!(
            overrides["antenna_spectrum_requests"][0]["id"],
            "spectrum_1"
        );
        // The scene adapter emits canonical physics defaults even when the
        // script omitted optional coefficients and axes.
        let mut canonical_stack = builder.geometries[0].physics_stack.clone();
        canonical_stack[2].params.as_mut().unwrap()["interface_normal"] =
            serde_json::json!([0.0, 0.0, 1.0]);
        canonical_stack[3].params.as_mut().unwrap()["ku2"] = serde_json::json!(0.0);
        assert_eq!(round_trip.geometries[0].physics_stack, canonical_stack);
        assert_eq!(
            scene.objects[0].regions[0].name,
            builder.geometries[0].object_regions[0].name
        );
        assert_eq!(
            round_trip.geometries[0].object_regions,
            builder.geometries[0].object_regions
        );
        assert_eq!(
            round_trip.geometries[0].allocated_region_ids,
            builder.geometries[0].allocated_region_ids
        );
        assert_eq!(
            round_trip.geometries[0]
                .mesh
                .as_ref()
                .and_then(|mesh| mesh.mesh_strategy.as_deref()),
            Some("swept_prism")
        );
        assert_eq!(
            round_trip.geometries[0]
                .mesh
                .as_ref()
                .and_then(|mesh| mesh.through_thickness_elements),
            Some(1)
        );
        assert_eq!(
            round_trip.geometries[0]
                .mesh
                .as_ref()
                .and_then(|mesh| mesh.sweep_face_meshing.as_deref()),
            Some("triangular")
        );
        assert_eq!(
            round_trip.geometries[0].geometry_params.get("translation"),
            Some(&serde_json::json!([1.0, 2.0, 3.0]))
        );
        assert_eq!(round_trip.geometries[0].magnetization.kind, "sampled");
        assert_eq!(
            scene
                .study
                .study_pipeline
                .as_ref()
                .map(|document| document.version.as_str()),
            Some("study_pipeline.v1")
        );
    }

    #[test]
    fn scene_document_preserves_table_autosave_through_builder_and_overrides() {
        let expected: fullmag_ir::TableAutosaveIR = serde_json::from_value(serde_json::json!({
            "kind": "table_autosave",
            "table_id": "scene-table",
            "every_steps": 3,
            "quantities": ["step", "mx"],
            "expressions": ["custom_quantity"]
        }))
        .expect("valid table autosave");
        let mut scene = scene_document_from_script_builder(&sample_builder());
        scene.study.table_autosave = Some(expected.clone());

        let builder = scene_document_to_script_builder(&scene).expect("scene should validate");
        let overrides = scene_document_to_script_builder_overrides(&scene)
            .expect("scene overrides should serialize");
        let round_trip = scene_document_from_script_builder(&builder);

        assert_eq!(builder.table_autosave, Some(expected.clone()));
        assert_eq!(
            overrides["table_autosave"],
            serde_json::to_value(&expected).unwrap()
        );
        assert_eq!(round_trip.study.table_autosave, Some(expected));
    }

    #[test]
    fn scene_thermal_noise_retains_seed_presence_and_model_identity() {
        let mut builder = sample_builder();
        let expected = crate::ScriptBuilderThermalNoiseState {
            temperature: 300.1234567890123,
            seed: Some(u64::MAX.to_string()),
        };
        builder.thermal_noise = Some(expected.clone());
        let scene = scene_document_from_script_builder(&builder);
        assert_eq!(scene.study.thermal_noise, Some(Some(expected.clone())));
        let wire = serde_json::to_value(&scene).unwrap();
        assert_eq!(wire["study"]["thermal_noise"]["seed"], u64::MAX.to_string());
        let mut scene: SceneDocument = serde_json::from_value(wire).unwrap();
        let restored = scene_document_to_script_builder(&scene).unwrap();
        assert_eq!(restored.thermal_noise, Some(expected.clone()));
        let overrides = scene_document_to_script_builder_overrides(&scene).unwrap();
        assert_eq!(overrides["thermal_noise"]["seed"], u64::MAX.to_string());
        let digest = |scene: &SceneDocument| crate::model_definition_from_scene_document(scene)
            .unwrap().canonical_sha256().unwrap();
        let original = digest(&scene);
        scene.study.thermal_noise.as_mut().unwrap().as_mut().unwrap().temperature = 301.0;
        assert_ne!(digest(&scene), original);
        scene.study.thermal_noise = Some(Some(crate::ScriptBuilderThermalNoiseState {
            seed: Some("17".into()), ..expected.clone()
        }));
        assert_ne!(digest(&scene), original);
        scene.study.thermal_noise = None;
        assert!(scene_document_to_script_builder_overrides(&scene).unwrap().get("thermal_noise").is_none());
        scene.study.thermal_noise = Some(None);
        assert!(scene_document_to_script_builder_overrides(&scene).unwrap()["thermal_noise"].is_null());
        for seed in ["0", "017", "-1", "+1", " 1", "18446744073709551616", ""] {
            scene.study.thermal_noise = Some(Some(crate::ScriptBuilderThermalNoiseState {
                seed: Some(seed.into()), ..expected.clone()
            }));
            assert!(crate::validate_scene_document_for_authoring(&scene).is_err(), "{seed}");
            assert!(validate_scene_document(&scene).is_err(), "{seed}");
        }
        for temperature in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            scene.study.thermal_noise = Some(Some(crate::ScriptBuilderThermalNoiseState {
                temperature, ..expected.clone()
            }));
            assert!(crate::validate_scene_document_for_authoring(&scene).is_err());
            assert!(validate_scene_document(&scene).is_err());
        }
        assert!(serde_json::from_value::<crate::SceneStudyState>(serde_json::json!({
            "thermal_noise": {"temperature": 300, "seed": 17}
        })).is_err());
    }

    #[test]
    fn scene_document_round_trips_rotated_dmi_object_scope() {
        let mut builder = sample_builder();
        builder.geometries[0].physics_stack.retain(|interaction| !matches!(
            interaction.kind, ScriptBuilderMagneticInteractionKind::InterfacialDmi | ScriptBuilderMagneticInteractionKind::BulkDmi));
        builder.rotated_interfacial_dmi = Some(0.004);
        let mut scene = scene_document_from_script_builder(&builder);
        let ids = vec![scene.objects[0].id.clone()];
        scene.study.rotated_interfacial_dmi_object_ids = Some(ids.clone());
        let roundtrip = scene_document_to_script_builder(&scene).expect("valid scope");
        assert_eq!(roundtrip.rotated_interfacial_dmi_object_ids, Some(ids.clone()));
        let restored = scene_document_from_script_builder(&roundtrip);
        assert_eq!(restored.study.rotated_interfacial_dmi_object_ids, Some(ids.clone()));
        let overrides = scene_document_to_script_builder_overrides(&scene).unwrap();
        assert_eq!(overrides["rotated_interfacial_dmi_object_ids"], serde_json::json!(ids));
        scene.objects[0].role = "antenna".into();
        assert!(scene_document_to_script_builder(&scene).is_err());
        scene.objects[0].role = "magnet".into();
        scene.study.rotated_interfacial_dmi_object_ids = Some(vec!["missing".into()]);
        assert!(scene_document_to_script_builder(&scene).is_err());
        scene.study.rotated_interfacial_dmi_object_ids = Some(vec![]);
        assert!(scene_document_to_script_builder(&scene).is_err());
    }

    #[test]
    fn scene_document_round_trips_signed_rotated_interfacial_dmi() {
        let mut builder = sample_builder();
        builder.geometries[0].physics_stack.retain(|interaction| {
            !matches!(
                interaction.kind,
                ScriptBuilderMagneticInteractionKind::InterfacialDmi
                    | ScriptBuilderMagneticInteractionKind::BulkDmi
            )
        });
        builder.rotated_interfacial_dmi = Some(-3.0e-3);

        let scene = scene_document_from_script_builder(&builder);
        let round_trip = scene_document_to_script_builder(&scene).expect("scene should validate");

        assert_eq!(scene.study.rotated_interfacial_dmi, Some(-3.0e-3));
        assert!(scene.objects[0].physics_stack.iter().all(|interaction| {
            !matches!(
                interaction.kind,
                ScriptBuilderMagneticInteractionKind::InterfacialDmi
                    | ScriptBuilderMagneticInteractionKind::BulkDmi
            )
        }));
        assert_eq!(round_trip.rotated_interfacial_dmi, Some(-3.0e-3));
        let overrides = scene_document_to_script_builder_overrides(&scene).expect("overrides");
        assert_eq!(overrides["rotated_interfacial_dmi"], -3.0e-3);
    }

    #[test]
    fn scene_document_to_script_builder_rejects_material_derived_dmi_conflicts() {
        for (kind, dind, dbulk) in [
            (
                ScriptBuilderMagneticInteractionKind::InterfacialDmi,
                Some(2.5e-3),
                None,
            ),
            (
                ScriptBuilderMagneticInteractionKind::BulkDmi,
                None,
                Some(2.5e-3),
            ),
        ] {
            let mut scene = scene_document_from_script_builder(&sample_builder());
            scene.study.rotated_interfacial_dmi = Some(-3.0e-3);
            scene.objects[0].physics_stack.retain(|interaction| {
                !matches!(
                    interaction.kind,
                    ScriptBuilderMagneticInteractionKind::InterfacialDmi
                        | ScriptBuilderMagneticInteractionKind::BulkDmi
                )
            });
            scene.materials[0].properties.dind = dind;
            scene.materials[0].properties.dbulk = dbulk;

            let error = scene_document_to_script_builder(&scene)
                .expect_err("material-derived object DMI must conflict with study rDMI");
            assert!(
                error.message.contains("study-scoped") && error.message.contains("cannot coexist"),
                "{}",
                error.message
            );

            scene.objects[0]
                .physics_stack
                .push(ScriptBuilderMagneticInteractionEntry {
                    kind,
                    enabled: false,
                    params: None,
                });
            let recovered = scene_document_to_script_builder(&scene)
                .expect("explicitly disabled object DMI must suppress material injection");
            assert!(
                recovered.geometries[0]
                    .physics_stack
                    .iter()
                    .any(|interaction| interaction.kind == kind && !interaction.enabled)
            );
        }
    }

    #[test]
    fn scene_document_to_script_builder_zero_material_dmi_defaults_do_not_conflict_or_inject() {
        for (dind, dbulk) in [(Some(0.0), None), (None, Some(0.0)), (Some(0.0), Some(0.0))] {
            let mut scene = scene_document_from_script_builder(&sample_builder());
            scene.study.rotated_interfacial_dmi = Some(-3.0e-3);
            scene.objects[0].physics_stack.retain(|interaction| {
                !matches!(
                    interaction.kind,
                    ScriptBuilderMagneticInteractionKind::InterfacialDmi
                        | ScriptBuilderMagneticInteractionKind::BulkDmi
                )
            });
            scene.materials[0].properties.dind = dind;
            scene.materials[0].properties.dbulk = dbulk;

            let round_trip = scene_document_to_script_builder(&scene)
                .expect("zero material DMI defaults must allow study rDMI");
            assert!(
                round_trip.geometries[0]
                    .physics_stack
                    .iter()
                    .all(|interaction| {
                        !matches!(
                            interaction.kind,
                            ScriptBuilderMagneticInteractionKind::InterfacialDmi
                                | ScriptBuilderMagneticInteractionKind::BulkDmi
                        )
                    })
            );
        }
    }

    #[test]
    fn scene_document_projection_requires_global_exchange_for_nonzero_rotated_dmi() {
        let mut builder = sample_builder();
        builder.geometries[0].physics_stack.retain(|interaction| {
            !matches!(
                interaction.kind,
                ScriptBuilderMagneticInteractionKind::InterfacialDmi
                    | ScriptBuilderMagneticInteractionKind::BulkDmi
            )
        });
        builder.exchange_enabled = false;
        builder.rotated_interfacial_dmi = Some(-3.0e-3);

        let scene = scene_document_from_script_builder(&builder);
        assert!(scene.objects[0].physics_stack.iter().any(|interaction| {
            interaction.kind == ScriptBuilderMagneticInteractionKind::Exchange
                && interaction.enabled
        }));
        let error = scene_document_problem_projection(&scene)
            .expect_err("object-scoped Exchange must not satisfy global rDMI boundary coupling");
        assert_eq!(
            error.message,
            "RotatedInterfacialDmi with open magnetic boundaries requires Exchange for the coupled natural boundary condition"
        );

        builder.exchange_enabled = true;
        let exchange_enabled_scene = scene_document_from_script_builder(&builder);
        let projection = scene_document_problem_projection(&exchange_enabled_scene)
            .expect("global Exchange must lower with nonzero open-boundary rDMI");
        assert!(projection.builder.exchange_enabled);

        builder.exchange_enabled = false;
        builder.rotated_interfacial_dmi = Some(0.0);
        let zero_scene = scene_document_from_script_builder(&builder);
        let projection = scene_document_problem_projection(&zero_scene)
            .expect("zero rotated DMI must remain a no-op without Exchange");
        assert!(!projection.builder.exchange_enabled);
        assert_eq!(projection.builder.rotated_interfacial_dmi, Some(0.0));
    }

    #[test]
    fn scene_document_to_script_builder_rejects_object_scoped_rotated_dmi_without_study() {
        let mut scene = scene_document_from_script_builder(&sample_builder());
        scene.objects[0]
            .physics_stack
            .push(ScriptBuilderMagneticInteractionEntry {
                kind: ScriptBuilderMagneticInteractionKind::RotatedInterfacialDmi,
                enabled: false,
                params: None,
            });

        let error = scene_document_to_script_builder(&scene)
            .expect_err("object-scoped rotated DMI must be rejected unconditionally");
        assert!(
            error
                .message
                .contains("cannot appear in object physics_stack")
        );
    }

    #[test]
    fn scene_document_override_emits_null_when_rotated_dmi_is_removed() {
        let scene = scene_document_from_script_builder(&sample_builder());
        let overrides = scene_document_to_script_builder_overrides(&scene).expect("overrides");
        assert_eq!(overrides["rotated_interfacial_dmi"], Value::Null);
    }

    #[test]
    fn solve_object_projection_includes_hidden_magnets_and_excludes_non_magnets() {
        let mut scene = scene_document_from_script_builder(&sample_builder());
        scene.objects[0].visible = false;
        let hidden_magnet_name = scene.objects[0].name.clone();
        let mut carrier = scene.objects[0].clone();
        carrier.id = "carrier".to_string();
        carrier.name = "Carrier".to_string();
        carrier.role = "carrier".to_string();
        carrier.regions.clear();
        carrier.allocated_region_ids.clear();
        scene.objects.push(carrier);

        let projection =
            scene_document_problem_projection(&scene).expect("scene projection should build");
        let projected_names = projection
            .builder
            .geometries
            .iter()
            .map(|geometry| geometry.name.as_str())
            .collect::<Vec<_>>();

        assert_eq!(projected_names, vec![hidden_magnet_name.as_str()]);
        let exported = projection.rewrite_overrides["geometries"].as_array().unwrap();
        assert_eq!(exported.len(), 2);
        assert_eq!(exported[0]["object_id"], scene.objects[0].id);
        assert_eq!(exported[1]["object_id"], "carrier");
        assert_eq!(exported[1]["role"], "carrier");
        assert!(exported[1].get("material").is_none());
        assert!(exported[1].get("magnetization").is_none());
        assert!(exported[1].get("physics_stack").is_none());
    }

    #[test]
    fn antenna_export_preserves_owner_identity_and_translation_without_magnetism() {
        let mut scene = scene_document_from_script_builder(&sample_builder());
        let mut antenna = scene.objects[0].clone();
        antenna.id = "immutable-conductor-owner".to_string();
        antenna.name = "Renamed antenna".to_string();
        antenna.role = "antenna".to_string();
        antenna.material_ref.clear();
        antenna.magnetization_ref = None;
        antenna.physics_stack.clear();
        antenna.regions.clear();
        antenna.allocated_region_ids.clear();
        antenna.material_parameter_fields.clear();
        antenna.absorbing_boundary = None;
        antenna.visualization_hint = BTreeMap::from([
            ("display".into(), serde_json::json!("shaded_frame")),
            ("role".into(), serde_json::json!("antenna")),
        ]);
        antenna.transform.translation = [0.0, 0.0, 50e-9];
        scene.objects.insert(0, antenna);

        let overrides = scene_document_to_script_builder_overrides(&scene).expect("export");
        let exported = &overrides["geometries"][1];
        assert_eq!(exported["object_id"], "immutable-conductor-owner");
        assert_eq!(exported["name"], "Renamed antenna");
        assert_eq!(exported["role"], "antenna");
        assert_eq!(exported["visualization_hint"], serde_json::json!({
            "display":"shaded_frame","role":"antenna"
        }));
        assert!(exported.get("physics_stack").is_none());
        assert_eq!(exported["geometry_params"]["translation"], serde_json::json!([0.0, 0.0, 50e-9]));
        assert!(exported.get("material").is_none());
        assert!(exported.get("magnetization").is_none());

        scene.objects[0].transform.scale = [2.0, 1.0, 1.0];
        let error = scene_document_to_script_builder_overrides(&scene).expect_err("unsupported scale");
        assert!(error.message.contains("owner_transform_rotation_scale_unsupported"));
    }

    #[test]
    fn presentation_hints_survive_builder_adapters_without_changing_physics() {
        let mut builder = sample_builder();
        let before = scene_document_to_script_builder(&scene_document_from_script_builder(&builder))
            .expect("baseline adapter round-trip should validate")
            .geometries[0]
            .clone();
        builder.geometries[0].visualization_hint = BTreeMap::from([
            ("display".into(), serde_json::json!("shaded_frame")),
            // A presentation label must never reclassify this authored magnet.
            ("role".into(), serde_json::json!("antenna")),
        ]);
        let scene = scene_document_from_script_builder(&builder);
        assert_eq!(scene.objects[0].role, "magnet");
        assert_eq!(scene.objects[0].visualization_hint, builder.geometries[0].visualization_hint);
        let restored = scene_document_to_script_builder(&scene).unwrap();
        assert_eq!(restored.geometries[0].visualization_hint, builder.geometries[0].visualization_hint);
        assert_eq!(restored.geometries[0].material, before.material);
        assert_eq!(restored.geometries[0].magnetization, before.magnetization);
        assert_eq!(restored.geometries[0].physics_stack, before.physics_stack);
        let overrides = scene_document_to_script_builder_overrides(&scene).unwrap();
        assert_eq!(overrides["geometries"][0]["visualization_hint"],
            serde_json::json!(builder.geometries[0].visualization_hint));
    }

    #[test]
    fn scene_document_round_trips_requested_prismatic_layered_mesh_fields() {
        let mut builder = sample_builder();
        let mesh = builder.geometries[0].mesh.as_mut().unwrap();
        mesh.topology = Some("prismatic".to_string());
        mesh.sweep_direction = Some("auto".to_string());
        mesh.element_family = Some("prism".to_string());
        mesh.transition_policy = Some("pyramid_to_tetrahedra".to_string());
        mesh.exact_layer_count = Some(true);
        mesh.order = Some(1);
        mesh.through_thickness_distribution = Some("fixed".to_string());
        mesh.through_thickness_element_ratio = Some(1.0);
        mesh.through_thickness_symmetric = Some(false);
        mesh.sweep_face_meshing = Some("triangular".to_string());

        let scene = scene_document_from_script_builder(&builder);
        let projection = scene_document_problem_projection(&scene)
            .expect("requested layered mesh should project");
        let mesh = projection.builder.geometries[0].mesh.as_ref().unwrap();

        assert_eq!(mesh.topology.as_deref(), Some("prismatic"));
        assert_eq!(mesh.sweep_direction.as_deref(), Some("auto"));
        assert_eq!(mesh.element_family.as_deref(), Some("prism"));
        assert_eq!(
            mesh.transition_policy.as_deref(),
            Some("pyramid_to_tetrahedra")
        );
        assert_eq!(mesh.exact_layer_count, Some(true));
        assert_eq!(mesh.order, Some(1));
        assert_eq!(mesh.through_thickness_elements, Some(1));
        assert_eq!(
            mesh.through_thickness_distribution.as_deref(),
            Some("fixed")
        );
        assert_eq!(mesh.through_thickness_element_ratio, Some(1.0));
        assert_eq!(mesh.through_thickness_symmetric, Some(false));
        assert_eq!(mesh.sweep_face_meshing.as_deref(), Some("triangular"));
        assert_eq!(
            projection.rewrite_overrides["geometries"][0]["mesh"]["exact_layer_count"],
            serde_json::json!(true)
        );
    }

    #[test]
    fn boundary_layer_sizing_round_trips_numeric_inputs_and_rejects_partial_requests() {
        let mut builder = sample_builder();
        let geometry = &mut builder.geometries[0];
        let mut payload = serde_json::to_value(geometry.mesh.as_ref().unwrap()).unwrap();
        payload["boundary_layer_target_surface_tags"] = serde_json::json!([2, 4]);
        payload["boundary_layer_count"] = serde_json::json!(3);
        payload["boundary_layer_thickness"] = serde_json::json!(2e-9);
        geometry.mesh = Some(serde_json::from_value(payload.clone()).unwrap());
        let scene = scene_document_from_script_builder(&builder);
        let projection = scene_document_problem_projection(&scene).unwrap();
        let mesh = &projection.rewrite_overrides["geometries"][0]["mesh"];
        assert_eq!(mesh["boundary_layer_target_surface_tags"], serde_json::json!([2, 4]));
        assert_eq!(mesh["boundary_layer_count"], 3);
        assert_eq!(mesh["boundary_layer_thickness"], 2e-9);
        for (field, invalid) in [
            ("boundary_layer_count", Value::Null),
            ("boundary_layer_thickness", Value::Null),
            ("boundary_layer_thickness", serde_json::json!("NaN")),
            ("boundary_layer_thickness", serde_json::json!("-1e-9")),
            ("boundary_layer_target_surface_tags", serde_json::json!([])),
        ] {
            let mut bad = payload.clone();
            bad[field] = invalid;
            builder.geometries[0].mesh = Some(serde_json::from_value(bad).unwrap());
            let err = scene_document_problem_projection(&scene_document_from_script_builder(&builder))
                .expect_err("incomplete or invalid boundary layers must fail before meshing");
            assert!(err.message.contains("boundary_layer"), "{}", err.message);
        }
    }

    #[test]
    fn scene_document_round_trips_free_tetra_without_layered_intent() {
        let mut builder = sample_builder();
        let mesh = builder.geometries[0].mesh.as_mut().unwrap();
        mesh.mesh_strategy = Some("free_tetrahedral".to_string());
        mesh.topology = None;
        mesh.through_thickness_elements = None;
        mesh.through_thickness_distribution = None;
        mesh.through_thickness_element_ratio = None;
        mesh.through_thickness_symmetric = None;
        mesh.sweep_face_meshing = None;
        mesh.sweep_direction = None;
        mesh.element_family = None;
        mesh.transition_policy = None;
        mesh.exact_layer_count = None;

        let scene = scene_document_from_script_builder(&builder);
        let projection = scene_document_problem_projection(&scene)
            .expect("free tetrahedral scene should project");
        let mesh = projection.builder.geometries[0].mesh.as_ref().unwrap();

        assert_eq!(mesh.mesh_strategy.as_deref(), Some("free_tetrahedral"));
        assert_eq!(mesh.topology, None);
        assert_eq!(mesh.through_thickness_elements, None);
        assert_eq!(mesh.through_thickness_distribution, None);
        assert_eq!(mesh.sweep_face_meshing, None);
        assert_eq!(mesh.sweep_direction, None);
        assert_eq!(mesh.element_family, None);
        assert_eq!(mesh.transition_policy, None);
        assert_eq!(mesh.exact_layer_count, None);
        assert!(projection.rewrite_overrides["geometries"][0]["mesh"]["topology"].is_null());
    }

    #[test]
    fn scene_document_rejects_invalid_requested_layered_mesh_before_projection() {
        let mut cases = Vec::new();

        let mut zero_layers = sample_builder();
        zero_layers.geometries[0]
            .mesh
            .as_mut()
            .unwrap()
            .through_thickness_elements = Some(0);
        cases.push(zero_layers);

        let mut high_order = sample_builder();
        let mesh = high_order.geometries[0].mesh.as_mut().unwrap();
        mesh.topology = Some("prismatic".to_string());
        mesh.element_family = Some("prism".to_string());
        mesh.transition_policy = Some("pyramid_to_tetrahedra".to_string());
        mesh.exact_layer_count = Some(true);
        mesh.order = Some(2);
        cases.push(high_order);

        let mut contradictory_hex = sample_builder();
        let mesh = contradictory_hex.geometries[0].mesh.as_mut().unwrap();
        mesh.element_family = Some("hex".to_string());
        mesh.sweep_face_meshing = Some("quadrilateral".to_string());
        mesh.transition_policy = Some("pyramid_to_tetrahedra".to_string());
        mesh.exact_layer_count = Some(true);
        cases.push(contradictory_hex);

        let mut unknown_transition = sample_builder();
        unknown_transition.geometries[0]
            .mesh
            .as_mut()
            .unwrap()
            .transition_policy = Some("unknown".to_string());
        cases.push(unknown_transition);

        for builder in cases {
            let scene = scene_document_from_script_builder(&builder);
            let error = scene_document_problem_projection(&scene)
                .expect_err("invalid requested layered mesh must fail before projection");
            assert!(error.message.contains("mesh"), "{}", error.message);
        }
    }

    #[test]
    fn scene_document_only_rejects_inexact_prismatic_intent_in_explicit_strict_mode() {
        let mut builder = sample_builder();
        let mesh = builder.geometries[0].mesh.as_mut().unwrap();
        mesh.topology = Some("prismatic".to_string());
        mesh.element_family = Some("prism".to_string());
        mesh.transition_policy = Some("pyramid_to_tetrahedra".to_string());
        mesh.exact_layer_count = Some(false);

        let mut scene = scene_document_from_script_builder(&builder);
        scene.study.requested_mode = "extended".to_string();
        scene_document_problem_projection(&scene)
            .expect("extended mode should preserve inexact requested prism intent");

        scene.study.requested_mode = "strict".to_string();
        let error = scene_document_problem_projection(&scene)
            .expect_err("explicit strict mode should reject inexact requested prism intent");
        assert!(
            error.message.contains("exact_layer_count=true"),
            "{}",
            error.message
        );

        scene.study.requested_mode = "hybrid".to_string();
        let error = scene_document_problem_projection(&scene)
            .expect_err("hybrid mode should reject inexact requested prism intent");
        assert!(
            error.message.contains("exact_layer_count=true"),
            "{}",
            error.message
        );

        scene.study.requested_mode = "unknown".to_string();
        let error = scene_document_problem_projection(&scene)
            .expect_err("unknown requested mode must fail closed");
        assert!(
            error.message.contains("requested_mode"),
            "{}",
            error.message
        );
    }

    #[test]
    fn scene_projection_preserves_canonical_fixed_and_adaptive_solver_policies() {
        let mut fixed = sample_builder();
        fixed.solver.fixed_timestep = "2e-15".to_string();
        fixed.solver.dt_initial.clear();
        fixed.solver.dt_min.clear();
        fixed.solver.dt_max.clear();
        fixed.solver.max_err.clear();
        fixed.solver.adaptive_timestep = None;

        let fixed_scene = scene_document_from_script_builder(&fixed);
        let fixed_projection = scene_document_problem_projection(&fixed_scene)
            .expect("fixed solver policy should project");
        assert_eq!(
            fixed_projection.rewrite_overrides["solver"]["fixed_timestep"],
            serde_json::json!(2e-15)
        );
        assert_eq!(
            scene_document_to_script_builder(&fixed_scene)
                .expect("fixed scene should round-trip")
                .solver,
            fixed.solver
        );

        let mut adaptive = sample_builder();
        adaptive.solver.integrator = "rk45".to_string();
        adaptive.solver.fixed_timestep.clear();
        adaptive.solver.dt_initial.clear();
        adaptive.solver.dt_min = "1e-16".to_string();
        adaptive.solver.dt_max.clear();
        adaptive.solver.max_err = "1e-6".to_string();
        adaptive.solver.adaptive_timestep = None;

        let adaptive_scene = scene_document_from_script_builder(&adaptive);
        let adaptive_projection = scene_document_problem_projection(&adaptive_scene)
            .expect("adaptive solver policy should project");
        assert_eq!(
            adaptive_projection.rewrite_overrides["solver"]["dt_initial"],
            serde_json::Value::Null
        );
        assert_eq!(
            adaptive_projection.rewrite_overrides["solver"]["dt_max"],
            serde_json::Value::Null
        );
        assert_eq!(
            adaptive_projection.rewrite_overrides["solver"]["max_err"],
            serde_json::json!(1e-6)
        );
        assert_eq!(
            scene_document_to_script_builder(&adaptive_scene)
                .expect("adaptive scene should round-trip")
                .solver,
            adaptive.solver
        );

        let mut advanced = sample_builder();
        advanced.solver.integrator = "rk45".to_string();
        advanced.solver.fixed_timestep.clear();
        advanced.solver.adaptive_timestep = Some(ScriptBuilderAdaptiveTimestepState {
            tolerance_mode: "advanced".to_string(),
            atol: "1e-8".to_string(),
            rtol: "1e-5".to_string(),
            dt_initial: String::new(),
            dt_min: "1e-16".to_string(),
            dt_max: "1e-13".to_string(),
            safety: "0.9".to_string(),
            growth_limit: "2".to_string(),
            shrink_limit: "0.2".to_string(),
            max_spin_rotation: String::new(),
            norm_tolerance: String::new(),
        });
        let advanced_scene = scene_document_from_script_builder(&advanced);
        let advanced_projection = scene_document_problem_projection(&advanced_scene)
            .expect("advanced solver policy should project");
        assert_eq!(
            advanced_projection.rewrite_overrides["solver"]["adaptive_timestep"]["dt_initial"],
            serde_json::Value::Null
        );
        assert_eq!(
            advanced_projection.rewrite_overrides["solver"]["adaptive_timestep"]["atol"],
            serde_json::json!(1e-8)
        );
        assert_eq!(
            advanced_projection.rewrite_overrides["solver"]["adaptive_timestep"]["rtol"],
            serde_json::json!(1e-5)
        );
    }

    #[test]
    fn scene_projection_rejects_conflicting_and_malformed_solver_policy() {
        let mut conflict = sample_builder();
        conflict.solver.fixed_timestep = "1e-15".to_string();
        conflict.solver.dt_min = "1e-16".to_string();
        conflict.solver.dt_max = "1e-14".to_string();
        conflict.solver.max_err = "1e-6".to_string();
        let error =
            scene_document_problem_projection(&scene_document_from_script_builder(&conflict))
                .expect_err("fixed and adaptive scene state must fail closed");
        assert!(error.message.contains("mutually exclusive"));

        let mut malformed = sample_builder();
        malformed.solver.fixed_timestep = "not-a-number".to_string();
        let error =
            scene_document_problem_projection(&scene_document_from_script_builder(&malformed))
                .expect_err("malformed present numerics must not normalize to null");
        assert!(error.message.contains("fixed_timestep"));
    }

    #[test]
    fn scene_override_preserves_modal_equilibrium_artifact_paths() {
        for (kind, prefix) in [("eigenmodes", "eigen"), ("frequency_response", "frequency")] {
            for artifact_key in [
                format!("{prefix}_equilibrium_artifact"),
                "equilibrium_artifact".into(),
            ] {
                let mut encoded = serde_json::to_value(sample_builder()).unwrap();
                encoded["stages"][0]["kind"] = serde_json::json!(kind);
                encoded["stages"][0][format!("{prefix}_equilibrium_source")] =
                    serde_json::json!("artifact");
                encoded["stages"][0][&artifact_key] = serde_json::json!("storage/preserved.json");
                let builder: ScriptBuilderState = serde_json::from_value(encoded).unwrap();
                let scene = scene_document_from_script_builder(&builder);
                let overrides = scene_document_to_script_builder_overrides(&scene).unwrap();
                assert_eq!(
                    overrides["stages"][0][format!("{prefix}_equilibrium_artifact")],
                    serde_json::json!("storage/preserved.json")
                );
            }
        }
    }

    #[test]
    fn scene_override_preserves_generic_equilibrium_with_empty_prefixed_aliases() {
        for (kind, prefix) in [("eigenmodes", "eigen"), ("frequency_response", "frequency")] {
            let mut encoded = serde_json::to_value(sample_builder()).unwrap();
            encoded["stages"][0]["kind"] = serde_json::json!(kind);
            encoded["stages"][0][format!("{prefix}_equilibrium_source")] = serde_json::json!("");
            encoded["stages"][0][format!("{prefix}_equilibrium_artifact")] = Value::Null;
            encoded["stages"][0]["equilibrium_source"] = serde_json::json!("artifact");
            encoded["stages"][0]["equilibrium_artifact"] =
                serde_json::json!("storage/preserved.json");
            let builder: ScriptBuilderState = serde_json::from_value(encoded).unwrap();
            let scene = scene_document_from_script_builder(&builder);
            let overrides = scene_document_to_script_builder_overrides(&scene).unwrap();
            assert_eq!(
                overrides["stages"][0][format!("{prefix}_equilibrium_source")],
                "artifact"
            );
            assert_eq!(
                overrides["stages"][0][format!("{prefix}_equilibrium_artifact")],
                "storage/preserved.json"
            );
        }
    }

    #[test]
    fn scene_override_preserves_explicit_eigen_solver_policy() {
        let mut encoded = serde_json::to_value(sample_builder()).unwrap();
        encoded["stages"][0]["kind"] = serde_json::json!("eigenmodes");
        encoded["stages"][0]["eigen_solver_rtol"] = serde_json::json!(2.5e-8);
        encoded["stages"][0]["eigen_solver_max_outer_iterations"] = serde_json::json!(145);
        encoded["stages"][0]["eigen_solver_max_linear_iterations"] = serde_json::json!(245);
        let builder: ScriptBuilderState = serde_json::from_value(encoded).unwrap();
        let scene = scene_document_from_script_builder(&builder);
        let overrides = scene_document_to_script_builder_overrides(&scene).unwrap();

        assert_eq!(
            overrides["stages"][0]["eigen_solver_rtol"],
            serde_json::json!(2.5e-8)
        );
        assert_eq!(
            overrides["stages"][0]["eigen_solver_max_outer_iterations"],
            serde_json::json!(145)
        );
        assert_eq!(
            overrides["stages"][0]["eigen_solver_max_linear_iterations"],
            serde_json::json!(245)
        );
    }

    #[test]
    fn scene_override_omits_unset_eigen_solver_policy_for_legacy_stage() {
        let mut encoded = serde_json::to_value(sample_builder()).unwrap();
        encoded["stages"][0]["kind"] = serde_json::json!("eigenmodes");
        let builder: ScriptBuilderState = serde_json::from_value(encoded).unwrap();
        let scene = scene_document_from_script_builder(&builder);
        let overrides = scene_document_to_script_builder_overrides(&scene).unwrap();
        let stage_overrides = overrides["stages"][0]
            .as_object()
            .expect("stage override should be an object");

        for key in [
            "eigen_solver_rtol",
            "eigen_solver_max_outer_iterations",
            "eigen_solver_max_linear_iterations",
        ] {
            assert!(
                !stage_overrides.contains_key(key),
                "legacy stage must not emit absent solver key {key}"
            );
        }
    }

    #[test]
    fn scene_override_preserves_explicit_eigen_solver_policy_clears_and_mixed_values() {
        let mut encoded = serde_json::to_value(sample_builder()).unwrap();
        encoded["stages"][0]["kind"] = serde_json::json!("eigenmodes");
        encoded["stages"][0]["eigen_solver_rtol"] = Value::Null;
        encoded["stages"][0]["eigen_solver_max_outer_iterations"] = serde_json::json!("");
        encoded["stages"][0]["eigen_solver_max_linear_iterations"] = serde_json::json!(57);
        let builder: ScriptBuilderState = serde_json::from_value(encoded).unwrap();
        let scene = scene_document_from_script_builder(&builder);
        let overrides = scene_document_to_script_builder_overrides(&scene).unwrap();

        assert_eq!(overrides["stages"][0]["eigen_solver_rtol"], Value::Null);
        assert_eq!(
            overrides["stages"][0]["eigen_solver_max_outer_iterations"],
            serde_json::json!("")
        );
        assert_eq!(
            overrides["stages"][0]["eigen_solver_max_linear_iterations"],
            serde_json::json!(57)
        );
    }

    #[test]
    fn scene_projection_exports_edited_stage_adaptive_policy() {
        let builder = sample_builder();
        let mut encoded = serde_json::to_value(builder).unwrap();
        encoded["stages"][0]["integrator"] = serde_json::json!("rk45");
        encoded["stages"][0]["fixed_timestep"] = serde_json::json!("");
        encoded["stages"][0]["adaptive_timestep"] = serde_json::json!({
            "atol": "1e-8",
            "rtol": "1e-5",
            "dt_initial": "",
            "dt_min": "1e-16",
            "dt_max": "1e-13",
            "safety": "0.9",
            "growth_limit": "2.0",
            "shrink_limit": "0.2"
        });
        let builder: ScriptBuilderState = serde_json::from_value(encoded).unwrap();
        let projection =
            scene_document_problem_projection(&scene_document_from_script_builder(&builder))
                .expect("valid stage adaptive policy should project");
        assert_eq!(
            projection.rewrite_overrides["stages"][0]["adaptive_timestep"]["dt_max"],
            serde_json::json!(1e-13)
        );
        assert_eq!(
            projection.rewrite_overrides["stages"][0]["adaptive_timestep"]["rtol"],
            serde_json::json!(1e-5)
        );
    }

    #[test]
    fn scene_document_validation_rejects_missing_refs() {
        let mut scene = scene_document_from_script_builder(&sample_builder());
        scene.objects[0].material_ref = "missing".to_string();
        let error =
            scene_document_to_script_builder(&scene).expect_err("missing material must fail");
        assert!(error.message.contains("missing material"));

        let mut scene = scene_document_from_script_builder(&sample_builder());
        scene.objects[0].magnetization_ref = None;
        let error = scene_document_to_script_builder(&scene)
            .expect_err("missing magnetization ref must fail");
        assert!(
            error
                .message
                .contains("must reference a magnetization asset")
        );
    }

    #[test]
    fn scene_document_validation_rejects_owner_rotation_and_scale_until_fdm_support_exists() {
        let mut scene = scene_document_from_script_builder(&sample_builder());
        scene.objects[0].transform.rotation_quat =
            [0.0, 0.0, 0.7071067811865476, 0.7071067811865476];
        scene.objects[0].transform.scale = [2.0, 1.0, 1.0];
        let error = scene_document_to_script_builder(&scene)
            .expect_err("owner rotation/scale must not be silently dropped");
        assert!(
            error
                .message
                .contains("owner_transform_rotation_scale_unsupported")
        );
    }

    #[test]
    fn scene_document_validation_accepts_preset_texture_asset_kind() {
        let mut scene = scene_document_from_script_builder(&sample_builder());
        scene.magnetization_assets[0].kind = "preset_texture".to_string();
        scene.magnetization_assets[0].mapping.clamp_mode = "none".to_string();
        scene.magnetization_assets[0].preset_kind = Some("vortex".to_string());
        scene.magnetization_assets[0].preset_params = Some(serde_json::json!({
            "circulation": 1,
            "core_polarity": 1,
            "core_radius": 10e-9,
            "plane": "xy"
        }));
        scene.magnetization_assets[0].preset_version = Some(1);
        scene.magnetization_assets[0].ui_label = Some("Vortex".to_string());
        let builder = scene_document_to_script_builder(&scene)
            .expect("preset_texture magnetization kind should validate");
        assert_eq!(builder.geometries[0].magnetization.kind, "preset_texture");
    }

    #[test]
    fn scene_document_validation_rejects_unsupported_asset_kind() {
        let mut scene = scene_document_from_script_builder(&sample_builder());
        scene.magnetization_assets[0].kind = "procedural".to_string();
        let error = scene_document_to_script_builder(&scene)
            .expect_err("unsupported magnetization kind must fail");
        assert!(
            error
                .message
                .contains("unsupported magnetization asset kind")
        );
    }

    #[test]
    fn scene_problem_projection_uses_scene_revision() {
        let scene = scene_document_from_script_builder(&sample_builder());
        let projection =
            scene_document_problem_projection(&scene).expect("problem projection should build");
        assert_eq!(projection.builder.revision, scene.revision);
        assert_eq!(
            projection
                .rewrite_overrides
                .get("study_pipeline")
                .and_then(Value::as_object)
                .and_then(|value| value.get("version"))
                .and_then(Value::as_str),
            Some("study_pipeline.v1")
        );
        assert_eq!(
            projection
                .rewrite_overrides
                .get("external_field")
                .and_then(Value::as_array)
                .and_then(|values| values.get(2))
                .and_then(Value::as_f64),
            Some(0.015)
        );
        assert_eq!(
            projection
                .rewrite_overrides
                .get("universe")
                .and_then(Value::as_object)
                .and_then(|value| value.get("airbox_hmax"))
                .and_then(Value::as_f64),
            Some(60e-9)
        );
        assert_eq!(
            projection
                .rewrite_overrides
                .get("universe")
                .and_then(Value::as_object)
                .and_then(|value| value.get("airbox_grading"))
                .and_then(Value::as_str),
            Some("linear")
        );
        assert_eq!(
            projection
                .rewrite_overrides
                .get("geometries")
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(1)
        );
        assert_eq!(
            projection
                .rewrite_overrides
                .get("geometries")
                .and_then(Value::as_array)
                .and_then(|items| items.first())
                .and_then(Value::as_object)
                .and_then(|geo| geo.get("magnetization"))
                .and_then(Value::as_object)
                .and_then(|mag| mag.get("mapping"))
                .and_then(Value::as_object)
                .and_then(|mapping| mapping.get("space"))
                .and_then(Value::as_str),
            Some("object")
        );
        assert_eq!(
            projection
                .rewrite_overrides
                .get("geometries")
                .and_then(Value::as_array)
                .and_then(|items| items.first())
                .and_then(Value::as_object)
                .and_then(|geo| geo.get("magnetization"))
                .and_then(Value::as_object)
                .and_then(|mag| mag.get("texture_transform"))
                .and_then(Value::as_object)
                .and_then(|transform| transform.get("translation"))
                .and_then(Value::as_array)
                .and_then(|values| values.first())
                .and_then(Value::as_f64),
            Some(0.0)
        );
        assert_eq!(
            projection
                .rewrite_overrides
                .get("geometries")
                .and_then(Value::as_array)
                .and_then(|items| items.first())
                .and_then(Value::as_object)
                .and_then(|geo| geo.get("mesh"))
                .and_then(Value::as_object)
                .and_then(|mesh| mesh.get("mesh_strategy"))
                .and_then(Value::as_str),
            Some("swept_prism")
        );
        assert_eq!(
            projection
                .rewrite_overrides
                .get("geometries")
                .and_then(Value::as_array)
                .and_then(|items| items.first())
                .and_then(Value::as_object)
                .and_then(|geo| geo.get("mesh"))
                .and_then(Value::as_object)
                .and_then(|mesh| mesh.get("through_thickness_elements"))
                .and_then(Value::as_i64),
            Some(1)
        );
        assert_eq!(
            projection
                .rewrite_overrides
                .get("geometries")
                .and_then(Value::as_array)
                .and_then(|items| items.first())
                .and_then(Value::as_object)
                .and_then(|geo| geo.get("mesh"))
                .and_then(Value::as_object)
                .and_then(|mesh| mesh.get("edge_maximum_element_size"))
                .and_then(Value::as_f64),
            Some(8e-9)
        );
        assert_eq!(
            projection
                .rewrite_overrides
                .get("geometries")
                .and_then(Value::as_array)
                .and_then(|items| items.first())
                .and_then(Value::as_object)
                .and_then(|geo| geo.get("mesh"))
                .and_then(Value::as_object)
                .and_then(|mesh| mesh.get("corner_maximum_element_size"))
                .and_then(Value::as_f64),
            Some(5e-9)
        );
        assert_eq!(
            projection
                .rewrite_overrides
                .get("geometries")
                .and_then(Value::as_array)
                .and_then(|items| items.first())
                .and_then(Value::as_object)
                .and_then(|geo| geo.get("object_regions"))
                .and_then(Value::as_array)
                .and_then(|regions| regions.first())
                .and_then(Value::as_object)
                .and_then(|region| region.get("region_id"))
                .and_then(Value::as_str),
            Some("flower:r1")
        );
        assert_eq!(
            projection
                .rewrite_overrides
                .get("geometries")
                .and_then(Value::as_array)
                .and_then(|items| items.first())
                .and_then(Value::as_object)
                .and_then(|geo| geo.get("allocated_region_ids"))
                .and_then(Value::as_array)
                .and_then(|region_ids| region_ids.first())
                .and_then(Value::as_str),
            Some("flower:r1")
        );
    }

    #[test]
    fn scene_problem_projection_preserves_scene_couplings_for_script_rewrite() {
        let mut scene = scene_document_from_script_builder(&sample_builder());
        scene.couplings.push(crate::SceneCoupling {
            coupling_id: "exchange:flower-core".to_string(),
            kind: crate::SceneCouplingKind::Exchange,
            source: crate::SceneCouplingEndpoint::Region {
                object: "flower".to_string(),
                region_id: "flower:r1".to_string(),
            },
            target: crate::SceneCouplingEndpoint::Object {
                object: "flower".to_string(),
            },
            enabled: true,
            parameters: crate::SceneCouplingParameters::Exchange {
                mode: crate::SceneExchangeCouplingMode::HarmonicMean,
                scale: Some(0.75),
                inter_exchange: None,
            },
            capability_policy: crate::SceneCouplingCapabilityPolicy::AuthoredOnly,
        });

        let projection =
            scene_document_problem_projection(&scene).expect("problem projection should build");
        let couplings = projection
            .rewrite_overrides
            .get("couplings")
            .and_then(Value::as_array)
            .expect("rewrite overrides should include scene couplings");

        assert_eq!(couplings.len(), 1);
        assert_eq!(couplings[0]["coupling_id"], "exchange:flower-core");
        assert_eq!(couplings[0]["source"]["region_id"], "flower:r1");
        assert_eq!(couplings[0]["parameters"]["scale"], 0.75);
        assert_eq!(couplings[0]["capability_policy"], "authored_only");
    }

    #[test]
    fn scene_document_round_trips_disabled_effective_field_terms() {
        let mut builder = sample_builder();
        builder.exchange_enabled = false;
        builder.demag_enabled = false;
        builder.geometries[0].physics_stack[0].enabled = false;
        builder.geometries[0].physics_stack[1].enabled = false;

        let scene = scene_document_from_script_builder(&builder);
        assert_eq!(scene.study.exchange_enabled, false);
        assert_eq!(scene.study.demag_enabled, false);
        assert_eq!(scene.objects[0].physics_stack[0].enabled, false);
        assert_eq!(scene.objects[0].physics_stack[1].enabled, false);

        let projection =
            scene_document_problem_projection(&scene).expect("problem projection should build");
        assert_eq!(projection.builder.exchange_enabled, false);
        assert_eq!(projection.builder.demag_enabled, false);
        assert_eq!(
            projection
                .rewrite_overrides
                .get("exchange_enabled")
                .and_then(Value::as_bool),
            Some(false)
        );
        assert_eq!(
            projection
                .rewrite_overrides
                .get("demag_enabled")
                .and_then(Value::as_bool),
            Some(false)
        );
    }

    #[test]
    fn scene_document_bootstraps_mesh_editor_defaults() {
        let scene = scene_document_from_script_builder(&sample_builder());

        assert_eq!(scene.editor.object_view_mode.as_deref(), Some("context"));
        assert_eq!(scene.editor.air_mesh_visible, Some(true));
        assert_eq!(scene.editor.air_mesh_opacity, Some(28.0));
        assert_eq!(scene.editor.selected_entity_id, None);
        assert_eq!(scene.editor.focused_entity_id, None);
        assert!(scene.editor.mesh_entity_view_state.is_empty());
    }

    #[test]
    fn scene_document_validation_rejects_unsupported_study_pipeline_version() {
        let mut scene = scene_document_from_script_builder(&sample_builder());
        scene
            .study
            .study_pipeline
            .as_mut()
            .expect("sample builder should contain study pipeline")
            .version = "study_pipeline.v0".to_string();
        let error = scene_document_to_script_builder(&scene)
            .expect_err("unsupported study pipeline version must fail");
        assert!(error.message.contains("unsupported study pipeline version"));
    }

    #[test]
    fn scene_document_validation_accepts_legacy_scene_v1() {
        let mut scene = scene_document_from_script_builder(&sample_builder());
        scene.version = "scene.v1".to_string();
        scene.couplings.clear();
        for object in &mut scene.objects {
            object.regions.clear();
            object.allocated_region_ids.clear();
            object.material_parameter_fields.clear();
        }

        scene_document_to_script_builder(&scene).expect("legacy scene.v1 should validate");
    }

    #[test]
    fn scene_problem_projection_fills_missing_study_pipeline_labels_from_ids() {
        let mut scene = scene_document_from_script_builder(&sample_builder());
        let pipeline = scene
            .study
            .study_pipeline
            .as_mut()
            .expect("sample builder should contain study pipeline");
        let StudyPipelineNode::Primitive(first_node) = pipeline
            .nodes
            .first_mut()
            .expect("sample builder should have at least one study node")
        else {
            panic!("first study node should be primitive");
        };
        first_node.label = "  ".to_string();
        let expected_id = first_node.id.clone();

        let projection =
            scene_document_problem_projection(&scene).expect("problem projection should build");
        let projected_pipeline = projection
            .builder
            .study_pipeline
            .expect("projection should include study pipeline");
        let StudyPipelineNode::Primitive(projected_first_node) = projected_pipeline
            .nodes
            .first()
            .expect("projected pipeline should keep first node")
        else {
            panic!("first projected study node should be primitive");
        };
        assert_eq!(projected_first_node.label, expected_id);
    }

    #[test]
    fn scene_builder_adapters_preserve_typed_spin_authoring_collections() {
        let mut scene = scene_document_from_script_builder(&sample_builder());
        scene.current_transports = serde_json::from_value(serde_json::json!([{
            "kind": "current_transport", "name": "transport", "model": "prescribed_density",
            "current_density": [1.0e11, 0.0, 0.0], "solve_region": "body"
        }]))
        .unwrap();
        scene.spin_torques = serde_json::from_value(serde_json::json!([{
            "id": "zl", "kind": "zhang_li", "current_source": "transport",
            "degree": 0.4, "beta": 0.02
        }]))
        .unwrap();
        let object_id = scene.objects[0].id.clone();
        scene.spin_transports = serde_json::from_value(serde_json::json!([{
            "schema_version": "spin_transport.v1",
            "id": "spin",
            "current_source_id": "transport",
            "mode": "steady",
            "domain": [{"object_id": object_id}],
            "materials": [{
                "region": {"object_id": object_id},
                "material": {
                    "sigma_s_Spm": 5.0e6,
                    "polarization_p": 0.4,
                    "theta_sh": 0.12,
                    "lambda_sf_m": 2.0e-9,
                    "lambda_j_m": "disabled",
                    "lambda_phi_m": "disabled"
                }
            }],
            "solver": {
                "engine": "gmres",
                "linear": {"relative_tolerance": 1.0e-10, "absolute_tolerance": 0.0, "max_iterations": 500},
                "physical_residual_version": "spin_balance.fullmag.v1",
                "operator_version": "fv_spin_upwind_v1",
                "default_external_boundary": "spin_insulating"
            },
            "requested_execution": {"discretization": "fdm", "device": "cpu", "precision": "double", "execution_mode": "strict"},
            "constitutive_version": "transport_constitutive.one_way.fullmag.v1"
        }]))
        .unwrap();
        scene.oersted_fields = serde_json::from_value(serde_json::json!([{
            "id": "oe", "kind": "oersted_field", "source": "transport",
            "model": "from_current_solution"
        }]))
        .unwrap();
        scene.current_transports[0]
            .known_mut()
            .unwrap()
            .solve_region = Some(scene.objects[0].id.clone());

        let builder = scene_document_to_script_builder(&scene).expect("typed projection");
        assert_eq!(builder.current_transports, scene.current_transports);
        assert_eq!(builder.spin_transports, scene.spin_transports);
        assert_eq!(builder.spin_torques, scene.spin_torques);
        assert_eq!(builder.oersted_terms, scene.oersted_fields);

        let rebuilt = scene_document_from_script_builder(&builder);
        assert_eq!(rebuilt.current_transports, scene.current_transports);
        assert_eq!(rebuilt.spin_transports, scene.spin_transports);
        assert_eq!(rebuilt.spin_torques, scene.spin_torques);
        assert_eq!(rebuilt.oersted_fields, scene.oersted_fields);

        let overrides = scene_document_to_script_builder_overrides(&scene).expect("overrides");
        assert_eq!(overrides["current_transports"][0]["name"], "transport");
        assert_eq!(overrides["current_modules"].as_array().unwrap().last(),
                   Some(&serde_json::to_value(&scene.current_transports[0]).unwrap()));
        assert_eq!(overrides["spin_transports"][0]["id"], "spin");
        assert_eq!(overrides["spin_torques"][0]["kind"], "zhang_li");
        assert!(overrides["spin_torques"][0].get("id").is_none());
        assert_eq!(overrides["oersted_terms"][0]["kind"], "oersted_field");
        assert_eq!(overrides["oersted_terms"][0]["id"], "oe");
    }

    #[test]
    fn builder_projection_assigns_deterministic_authoring_ids() {
        let mut builder = sample_builder();
        builder.spin_torques = serde_json::from_value(serde_json::json!([{
            "kind": "zhang_li", "current_density": [1.0e11, 0.0, 0.0],
            "degree": 0.4, "beta": 0.02
        }]))
        .expect("builder torque without authoring id");
        builder.oersted_terms = serde_json::from_value(serde_json::json!([{
            "kind": "oersted_cylinder", "current": 0.001, "radius": 1.0e-8,
            "center": [0.0, 0.0, 0.0], "axis": [0.0, 0.0, 1.0]
        }]))
        .expect("builder field without authoring id");

        let scene = scene_document_from_script_builder(&builder);
        assert_eq!(scene.spin_torques[0].id(), "spin-torque:0");
        assert_eq!(scene.oersted_fields[0].id(), "oersted-field:0");
    }

    #[test]
    fn canonical_zhang_li_script_override_keeps_physical_identity() {
        let mut scene = scene_document_from_script_builder(&sample_builder());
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
        .unwrap();

        let overrides = scene_document_to_script_builder_overrides(&scene).unwrap();
        let torque = &overrides["spin_torques"][0];
        assert_eq!(torque["id"], "zl-canonical");
        assert_eq!(torque["target"]["object_id"], scene.objects[0].id);
        assert_eq!(torque["operator_version"], "zl_central_reference_v1");
        assert_eq!(torque["lande_g"], 2.1);
    }

    #[test]
    fn fdm_authoring_policy_round_trips_through_scene_and_overrides() {
        let mut builder = sample_builder();
        builder.backend = Some("fdm".to_string());
        builder.fem_demag_solver_policy = None;
        builder.demag_realization = None;
        builder.fdm = Some(crate::ScriptBuilderFdmState {
            default_cell: Some([2e-9, 2e-9, 1e-9]),
            per_magnet: BTreeMap::from([(
                "flower".to_string(),
                crate::ScriptBuilderFdmGridState {
                    cell: [1e-9, 1e-9, 1e-9],
                },
            )]),
            demag: Some(crate::ScriptBuilderFdmDemagState {
                strategy: "multilayer_convolution".to_string(),
                mode: "two_d_stack".to_string(),
                fft_backend: None,
                common_cells: None,
                common_cells_xy: Some([64, 32]),
                common_cell_size: None,
                explain: false,
            }),
            boundary_correction: Some("full".to_string()),
            boundary_phi_floor: Some(0.1),
            boundary_delta_min: Some(0.2e-9),
        });

        let scene = scene_document_from_script_builder(&builder);
        assert_eq!(scene.study.demag_realization, None);
        let fdm = scene.study.fdm.as_ref().expect("FDM scene policy");
        assert_eq!(fdm.per_object_grid["flower"].cell, [1e-9, 1e-9, 1e-9]);
        assert_eq!(fdm.demag.as_ref().unwrap().common_cells_xy, Some([64, 32]));

        let rebuilt = scene_document_to_script_builder(&scene).expect("builder round-trip");
        assert_eq!(rebuilt.fdm, builder.fdm);
        let overrides = scene_document_to_script_builder_overrides(&scene).expect("overrides");
        assert_eq!(overrides["demag_realization"], Value::Null);
        assert_eq!(
            overrides["fdm"]["demag"]["strategy"],
            "multilayer_convolution"
        );
        assert_eq!(
            overrides["fdm"]["demag"]["common_cells_xy"],
            serde_json::json!([64, 32])
        );
        assert_eq!(overrides["fdm"]["demag"]["explain"], false);
    }

    #[test]
    fn legacy_fdm_demag_realization_migrates_into_nested_policy() {
        let mut scene = scene_document_from_script_builder(&sample_builder());
        scene.study.backend = Some("fdm".to_string());
        scene.study.requested_backend = "fdm".to_string();
        scene.study.fem_demag_solver_policy = None;
        scene.study.fdm = None;
        scene.study.demag_realization = Some("multilayer_convolution".to_string());

        let builder = scene_document_to_script_builder(&scene).expect("legacy migration");
        assert_eq!(builder.demag_realization, None);
        assert_eq!(
            builder
                .fdm
                .as_ref()
                .unwrap()
                .demag
                .as_ref()
                .unwrap()
                .strategy,
            "multilayer_convolution"
        );
    }

    fn magnetic_identity_fixture() -> ScriptBuilderState {
        let mut builder = sample_builder();
        builder.fdm = None;
        builder.initial_state = None;
        builder.mesh_interfaces.clear();
        builder.geometries[0].object_regions.clear();
        builder.geometries[0].allocated_region_ids.clear();
        builder.geometries[0].material_parameter_fields.clear();
        builder
    }

    #[test]
    fn magnetic_object_id_survives_builder_json_and_both_adapters() {
        let mut wire = serde_json::to_value(magnetic_identity_fixture()).unwrap();
        wire["geometries"][0]["object_id"] = serde_json::json!("immutable-A");
        let builder: ScriptBuilderState = serde_json::from_value(wire).unwrap();
        let scene = scene_document_from_script_builder(&builder);
        assert_eq!(scene.objects[0].id, "immutable-A");
        assert_eq!(scene.objects[0].name, "flower");
        let round_trip = scene_document_to_script_builder(&scene).unwrap();
        assert_eq!(serde_json::to_value(&round_trip).unwrap()["geometries"][0]["object_id"], "immutable-A");
        let overrides = scene_document_to_script_builder_overrides(&scene).unwrap();
        assert_eq!(overrides["geometries"][0]["object_id"], "immutable-A");
    }

    #[test]
    fn local_rule_survives_rename_and_rejects_lost_owners_only_at_realization() {
        let mut scene = scene_document_from_script_builder(&magnetic_identity_fixture());
        scene.study.requested_backend = "fem".into();
        scene.study.backend = Some("fem".into());
        let mut peer = scene.objects[0].clone();
        peer.id = "stable-peer".into();
        peer.name = "Second film".into();
        peer.geometry.geometry_name = Some("peer-geometry".into());
        scene.objects.push(peer);
        let rule = serde_json::json!({
            "kind":"LocalRule", "params":{
                "id":"join", "name":"Contact", "enabled":true, "frame":"world",
                "hmax":2e-9, "transition":4e-9,
                "target":{"kind":"pair","other_id":"stable-peer","thickness":5e-9}
            }
        });
        scene.objects[0].object_mesh = Some(serde_json::from_value(serde_json::json!({
            "mode":"inherit", "size_fields":[rule]
        })).unwrap());
        scene.objects[0].mesh_override = None;
        scene.objects[0].name = "Renamed film".into();
        scene.objects[1].name = "Renamed peer".into();
        crate::validate_local_mesh_rules(&scene).unwrap();
        let restored = scene_document_from_script_builder(&scene_document_to_script_builder(&scene).unwrap());
        let field = &restored.objects[0].object_mesh.as_ref().unwrap().size_fields[0];
        assert_eq!(serde_json::to_value(field).unwrap(), rule);
        scene.objects.pop();
        crate::validate_scene_document_for_authoring(&scene).unwrap();
        assert!(crate::validate_local_mesh_rules(&scene).unwrap_err().message.contains("stable-peer"));
        scene.objects[0].object_mesh.as_mut().unwrap().size_fields[0].params["enabled"] = Value::Bool(false);
        crate::validate_local_mesh_rules(&scene).unwrap();
        scene.study.requested_backend = "fdm".into();
        assert!(crate::validate_local_mesh_rules(&scene).unwrap_err().message.contains("FEM"));
    }

    #[test]
    fn magnetic_object_id_survives_scene_rename() {
        let mut scene = scene_document_from_script_builder(&magnetic_identity_fixture());
        scene.objects[0].id = "immutable-A".to_string();
        scene.objects[0].name = "Renamed sample".to_string();
        let builder = scene_document_to_script_builder(&scene).unwrap();
        let round_trip = scene_document_from_script_builder(&builder);
        assert_eq!(round_trip.objects[0].id, "immutable-A");
        assert_eq!(round_trip.objects[0].name, "Renamed sample");
        let overrides = scene_document_to_script_builder_overrides(&scene).unwrap();
        assert_eq!(overrides["geometries"][0]["object_id"], "immutable-A");
        assert_eq!(overrides["geometries"][0]["name"], "Renamed sample");
    }

    #[test]
    fn magnetic_object_id_legacy_absence_and_null_keep_name_fallback() {
        for explicit_null in [false, true] {
            let mut wire = serde_json::to_value(magnetic_identity_fixture()).unwrap();
            if explicit_null {
                wire["geometries"][0]["object_id"] = Value::Null;
            } else {
                wire["geometries"][0].as_object_mut().unwrap().remove("object_id");
            }
            let builder: ScriptBuilderState = serde_json::from_value(wire).unwrap();
            let scene = scene_document_from_script_builder(&builder);
            assert_eq!(scene.objects[0].id, "flower");
            assert!(scene_document_to_script_builder(&scene).is_ok());
        }
    }

    #[test]
    fn magnetic_object_id_does_not_fallback_for_explicit_empty_id() {
        let mut wire = serde_json::to_value(magnetic_identity_fixture()).unwrap();
        wire["geometries"][0]["object_id"] = serde_json::json!("");
        let builder: ScriptBuilderState = serde_json::from_value(wire).unwrap();
        let scene = scene_document_from_script_builder(&builder);
        let error = scene_document_to_script_builder(&scene).unwrap_err();
        assert!(error.message.contains("scene object ids must not be empty"));
    }

    #[test]
    fn magnetic_object_id_duplicate_is_rejected_despite_different_names() {
        let mut wire = serde_json::to_value(magnetic_identity_fixture()).unwrap();
        wire["geometries"][0]["object_id"] = serde_json::json!("immutable-A");
        let mut second = wire["geometries"][0].clone();
        second["name"] = serde_json::json!("second");
        wire["geometries"].as_array_mut().unwrap().push(second);
        let builder: ScriptBuilderState = serde_json::from_value(wire).unwrap();
        let scene = scene_document_from_script_builder(&builder);
        let error = scene_document_to_script_builder(&scene).unwrap_err();
        assert!(error.message.contains("duplicate scene object id"));
    }

    #[test]
    fn magnetic_object_id_preserves_existing_owned_region_identity() {
        let mut builder = sample_builder();
        builder.fdm = None;
        builder.initial_state = None;
        builder.mesh_interfaces.clear();
        builder.geometries[0].material_parameter_fields.clear();
        let region = &mut builder.geometries[0].object_regions[0];
        region.owner_object = "immutable-A".to_string();
        region.region_id = "immutable-A:r1".to_string();
        builder.geometries[0].allocated_region_ids = vec!["immutable-A:r1".to_string()];
        let mut wire = serde_json::to_value(builder).unwrap();
        wire["geometries"][0]["object_id"] = serde_json::json!("immutable-A");
        let builder: ScriptBuilderState = serde_json::from_value(wire).unwrap();
        let scene = scene_document_from_script_builder(&builder);
        let round_trip = scene_document_to_script_builder(&scene).unwrap();
        assert_eq!(round_trip.geometries[0].object_regions, builder.geometries[0].object_regions);
        assert_eq!(scene.objects[0].id, "immutable-A");
        assert_eq!(scene.objects[0].regions[0].owner_object, "immutable-A");
    }

    #[test]
    fn magnetic_object_id_preserves_fdm_grid_through_rename() {
        let mut wire = serde_json::to_value(magnetic_identity_fixture()).unwrap();
        wire["geometries"][0]["object_id"] = serde_json::json!("immutable-A");
        wire["fdm"] = serde_json::json!({
            "per_magnet": {"flower": {"cell": [1e-9, 2e-9, 3e-9]}}
        });
        let builder: ScriptBuilderState = serde_json::from_value(wire).unwrap();
        let mut scene = scene_document_from_script_builder(&builder);
        assert_eq!(scene.study.fdm.as_ref().unwrap().per_object_grid["immutable-A"].cell, [1e-9, 2e-9, 3e-9]);
        assert!(!scene.study.fdm.as_ref().unwrap().per_object_grid.contains_key("flower"));
        scene.objects[0].name = "Renamed sample".to_string();
        let fdm = builder_fdm_from_scene(scene.study.fdm.as_ref(), &scene.objects).unwrap();
        assert_eq!(fdm.per_magnet["Renamed sample"].cell, [1e-9, 2e-9, 3e-9]);
        assert!(!fdm.per_magnet.contains_key("flower"));
        assert!(!fdm.per_magnet.contains_key("immutable-A"));
        let restored = scene_fdm_from_builder(Some(&fdm), &scene.objects).unwrap();
        assert_eq!(restored.per_object_grid["immutable-A"].cell, [1e-9, 2e-9, 3e-9]);
    }
    #[test]
    fn geometry_asset_identity_key_survives_scene_rename_and_overrides() {
        let mut builder = sample_builder();
        builder.geometries[0].geometry_name = Some("persisted_geom".to_string());
        let mut scene = scene_document_from_script_builder(&builder);
        scene.objects[0].name = "Renamed display".to_string();
        let restored = scene_document_to_script_builder(&scene).unwrap();
        assert_eq!(restored.geometries[0].geometry_name.as_deref(), Some("persisted_geom"));
        assert_eq!(restored.geometries[0].object_id, builder.geometries[0].object_id);
        let overrides = scene_document_to_script_builder_overrides(&scene).unwrap();
        assert_eq!(overrides["geometries"][0]["geometry_name"], "persisted_geom");
    }

    #[test]
    fn geometry_asset_identity_json_preserves_legacy_and_explicit_keys() {
        let builder = sample_builder();
        let value = serde_json::to_value(&builder).unwrap();
        assert!(value["geometries"][0].get("geometry_name").is_none());
        let mut explicit = value;
        explicit["geometries"][0]["geometry_name"] = serde_json::json!("stable");
        let restored: ScriptBuilderState = serde_json::from_value(explicit).unwrap();
        let scene = scene_document_from_script_builder(&restored);
        assert_eq!(scene.objects[0].geometry.geometry_name.as_deref(), Some("stable"));
        assert_eq!(scene_document_to_script_builder(&scene).unwrap().geometries[0].geometry_name,
                   Some("stable".to_string()));
    }

    #[test]
    fn geometry_asset_identity_rejects_empty_whitespace_and_duplicate_keys() {
        for key in ["", " key", "key "] {
            let mut builder = sample_builder();
            builder.geometries[0].geometry_name = Some(key.to_string());
            let scene = scene_document_from_script_builder(&builder);
            assert!(scene_document_to_script_builder(&scene).is_err(), "{key:?}");
        }
        for roles in [["magnet", "magnet"], ["antenna", "geometry"], ["magnet", "antenna"]] {
            let mut scene = scene_document_from_script_builder(&sample_builder());
            let mut other = scene.objects[0].clone();
            other.id = "different-id".to_string();
            other.name = "Other display".to_string();
            scene.objects[0].role = roles[0].to_string();
            other.role = roles[1].to_string();
            scene.objects[0].geometry.geometry_name = Some("shared".to_string());
            other.geometry.geometry_name = Some("shared".to_string());
            scene.objects.push(other);
            assert!(scene_document_to_script_builder(&scene).is_err(), "{roles:?}");
        }
    }

    #[test]
    fn geometry_asset_identity_preserves_named_nested_translate() {
        let mut builder = sample_builder();
        builder.geometries[0].geometry_kind = "Translate".to_string();
        let params = serde_json::json!({
            "name": "outer", "translation": [4.0, 5.0, 6.0],
            "base": {"geometry_kind": "Translate", "geometry_params": {
                "name": "middle", "translation": [1.0, 2.0, 3.0],
                "base": {"geometry_kind": "Box", "geometry_params": {
                    "name": "inner", "size": [10.0, 20.0, 30.0]
                }}
            }}
        });
        builder.geometries[0].geometry_params = params.clone();
        let scene = scene_document_from_script_builder(&builder);
        let restored = scene_document_to_script_builder(&scene).unwrap();
        assert_eq!(restored.geometries[0].geometry_params, params);
    }

    #[test]
    fn shared_domain_source_survives_both_adapters_and_overrides() {
        let mut builder = sample_builder();
        builder.requested_backend = Some("fem".to_string());
        builder.shared_domain_mesh_source = Some(serde_json::from_value(serde_json::json!({
            "kind": "explicit", "source": "retained.fullmag-mesh",
            "region_markers": [{"geometry_name": "flower_geom", "marker": 1}],
            "marker_owners": [{"table": "region_markers", "geometry_name": "flower_geom",
                              "marker": 1, "target": {"object_id": "flower"}}]
        })).unwrap());
        let scene = scene_document_from_script_builder(&builder);
        let restored = scene_document_to_script_builder(&scene).unwrap();
        assert_eq!(restored.shared_domain_mesh_source, builder.shared_domain_mesh_source);
        let overrides = scene_document_to_script_builder_overrides(&scene).unwrap();
        assert_eq!(overrides["shared_domain_mesh_source"],
                   serde_json::to_value(&builder.shared_domain_mesh_source).unwrap());
    }

    #[test]
    fn shared_domain_source_missing_generated_and_null_are_distinct() {
        let mut scene = scene_document_from_script_builder(&sample_builder());
        let overrides = scene_document_to_script_builder_overrides(&scene).unwrap();
        assert!(overrides.get("shared_domain_mesh_source").is_none());
        scene.study.shared_domain_mesh_source = Some(crate::ScriptBuilderSharedDomainMeshSource::Generated {});
        let value = serde_json::to_value(&scene).unwrap();
        let restored: SceneDocument = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(restored.study.shared_domain_mesh_source, scene.study.shared_domain_mesh_source);
        let mut absent = value.clone();
        absent["study"].as_object_mut().unwrap().remove("shared_domain_mesh_source");
        let restored: SceneDocument = serde_json::from_value(absent).unwrap();
        assert!(restored.study.shared_domain_mesh_source.is_none());
        let mut null = value;
        null["study"]["shared_domain_mesh_source"] = Value::Null;
        assert!(serde_json::from_value::<SceneDocument>(null).is_err());
    }

    #[test]
    fn shared_domain_source_mesh_request_presence_is_not_a_resolved_default() {
        let absent: ScriptBuilderMeshState = serde_json::from_value(serde_json::json!({})).unwrap();
        let wire = serde_json::to_value(absent).unwrap();
        for key in ["algorithm_2d", "algorithm_3d", "compute_quality", "per_element_quality"] {
            assert!(wire.get(key).is_none(), "{key} must stay absent");
            let mut null = serde_json::json!({});
            null[key] = Value::Null;
            assert!(serde_json::from_value::<ScriptBuilderMeshState>(null).is_err());
        }
        let explicit = serde_json::json!({
            "algorithm_2d": 6, "algorithm_3d": 1,
            "compute_quality": false, "per_element_quality": true
        });
        let mesh: ScriptBuilderMeshState = serde_json::from_value(explicit.clone()).unwrap();
        let wire = serde_json::to_value(mesh).unwrap();
        for key in ["algorithm_2d", "algorithm_3d", "compute_quality", "per_element_quality"] {
            assert_eq!(wire[key], explicit[key]);
        }
    }

    #[test]
    fn magnetoelastic_and_elastic_solid_material_assets_roundtrip_and_respect_active_modules() {
        let mut builder = sample_builder();
        builder.geometries[0].object_regions.clear();
        builder.geometries[0].allocated_region_ids.clear();
        let mut scene = scene_document_from_script_builder(&builder);
        scene.objects[0].id = "yig_film".into();
        scene.materials[0].material_class = crate::MaterialClass::Magnetoelastic;
        scene.materials[0].properties.density_kg_m3 = Some(5170.0);
        scene.materials[0].properties.elastic_symmetry =
            Some(crate::MaterialElasticSymmetry::Cubic);
        scene.materials[0].properties.c11_pa = Some(269.0e9);
        scene.materials[0].properties.c12_pa = Some(107.7e9);
        scene.materials[0].properties.c44_pa = Some(76.4e9);
        scene.materials[0].properties.magnetoelastic_kind =
            Some(crate::MaterialMagnetoelasticKind::Cubic);
        scene.materials[0].properties.b1_j_m3 = Some(0.348e6);
        scene.materials[0].properties.b2_j_m3 = Some(0.696e6);
        scene.materials[0].properties.anisotropy_reference =
            Some(crate::MaterialAnisotropyReference::StressFree);
        scene.materials[0].properties.include_lattice_rotation = Some(true);

        // Also attach an ElasticSolid material to a solid substrate object.
        let mut solid = scene.objects[0].clone();
        solid.id = "ggg_substrate".into();
        solid.name = "GGG Substrate".into();
        solid.role = "solid".into();
        solid.material_ref = "mat:ggg".into();
        solid.magnetization_ref = None;
        solid.physics_stack.clear();
        scene.objects.push(solid);
        scene.materials.push(SceneMaterialAsset {
            id: "mat:ggg".into(),
            name: "GGG".into(),
            material_class: crate::MaterialClass::ElasticSolid,
            properties: ScriptBuilderMaterialState {
                density_kg_m3: Some(7080.0),
                elastic_symmetry: Some(crate::MaterialElasticSymmetry::Cubic),
                c11_pa: Some(285.7e9),
                c12_pa: Some(114.9e9),
                c44_pa: Some(90.2e9),
                ..Default::default()
            },
            source: None,
            references: Vec::new(),
        });

        // 1. Round-trip with inactive mechanics on the magnet preserves saved magnetoelastic
        //    properties AND solid material assignment provenance.
        let mut exported = scene_document_to_script_builder(&scene).unwrap();
        // Simulate Python DSL stripping inactive mechanics fields from magnetic body material.
        exported.geometries[0].material.density_kg_m3 = None;
        exported.geometries[0].material.elastic_symmetry = None;
        exported.geometries[0].material.c11_pa = None;
        exported.geometries[0].material.c12_pa = None;
        exported.geometries[0].material.c44_pa = None;
        exported.geometries[0].material.magnetoelastic_kind = None;
        exported.geometries[0].material.b1_j_m3 = None;
        exported.geometries[0].material.b2_j_m3 = None;
        let restored = scene_document_from_script_builder(&exported);
        let restored_yig = restored
            .materials
            .iter()
            .find(|m| m.id == restored.objects[0].material_ref)
            .unwrap();
        assert_eq!(restored_yig.material_class, crate::MaterialClass::Magnetoelastic);
        assert_eq!(restored_yig.properties.density_kg_m3, Some(5170.0));
        assert_eq!(restored_yig.properties.b1_j_m3, Some(0.348e6));
        let restored_ggg = restored
            .materials
            .iter()
            .find(|m| m.id == "mat:ggg")
            .unwrap();
        assert_eq!(restored_ggg.material_class, crate::MaterialClass::ElasticSolid);
        assert_eq!(restored_ggg.properties.c11_pa, Some(285.7e9));

        // 2. When active elasticity/magnetoelastic modules exist in builder, effective DSL values win.
        exported.elasticity_modules.push(fullmag_ir::ObjectElasticityModuleIR {
            id: "yig_film_elasticity".into(),
            object_id: "yig_film".into(),
            density_kg_m3: 5200.0,
            stiffness: fullmag_ir::StiffnessTensorIR::Cubic {
                c11_pa: 270.0e9,
                c12_pa: 108.0e9,
                c44_pa: 77.0e9,
            },
            crystal_rotation_so3: None,
            damping: fullmag_ir::MechanicalDampingIR::None,
            absorbing_boundary: None,
            thermal_bath_enabled: false,
            kinematics: fullmag_ir::ElasticKinematicsIR::SmallStrain,
            constitutive_model: fullmag_ir::FiniteStrainConstitutiveModelIR::SaintVenantKirchhoff,
        });
        exported.magnetoelastic_modules.push(fullmag_ir::ObjectMagnetoelasticModuleIR {
            id: "yig_film_mel".into(),
            object_id: "yig_film".into(),
            law: fullmag_ir::MagnetostrictionLawIR::Cubic {
                name: "yig_film_mel".into(),
                b1: 0.4e6,
                b2: 0.7e6,
            },
            include_lattice_rotation: false,
            include_shape_rotation: false,
            include_barnett_gyromagnetic: false,
            anisotropy_reference: fullmag_ir::AnisotropyReferenceIR::Clamped,
            shape_normal: [0.0, 0.0, 1.0],
        });
        let restored_active = scene_document_from_script_builder(&exported);
        let active_yig = restored_active
            .materials
            .iter()
            .find(|m| m.id == restored_active.objects[0].material_ref)
            .unwrap();
        assert_eq!(active_yig.properties.density_kg_m3, Some(5200.0));
        assert_eq!(active_yig.properties.c11_pa, Some(270.0e9));
        assert_eq!(active_yig.properties.b1_j_m3, Some(0.4e6));
        assert_eq!(
            active_yig.properties.anisotropy_reference,
            Some(crate::MaterialAnisotropyReference::Clamped)
        );
        assert_eq!(active_yig.properties.include_lattice_rotation, Some(false));
    }

    #[test]
    fn unassigned_geometries_preserve_active_mechanics_when_material_assets_metadata_is_present() {
        let mut builder = sample_builder();
        builder.geometries[0].object_regions.clear();
        builder.geometries[0].allocated_region_ids.clear();
        let scene = scene_document_from_script_builder(&builder);
        let mut exported = scene_document_to_script_builder(&scene).unwrap();
        assert!(exported.material_assets.is_some());

        // Add a newly authored magnetoelastic geometry absent from metadata.assignments.
        let mut unassigned_mel = exported.geometries[0].clone();
        unassigned_mel.name = "unassigned_yig".into();
        unassigned_mel.object_id = Some("unassigned_yig".into());
        unassigned_mel.material = ScriptBuilderMaterialState {
            ms: Some(140_000.0),
            aex: Some(3.7e-12),
            alpha: Some(1e-4),
            ..Default::default()
        };
        exported.geometries.push(unassigned_mel);
        exported.elasticity_modules.push(fullmag_ir::ObjectElasticityModuleIR {
            id: "unassigned_yig_elasticity".into(),
            object_id: "unassigned_yig".into(),
            density_kg_m3: 5170.0,
            stiffness: fullmag_ir::StiffnessTensorIR::Cubic {
                c11_pa: 269.0e9,
                c12_pa: 107.7e9,
                c44_pa: 76.4e9,
            },
            crystal_rotation_so3: None,
            damping: fullmag_ir::MechanicalDampingIR::None,
            absorbing_boundary: None,
            thermal_bath_enabled: false,
            kinematics: fullmag_ir::ElasticKinematicsIR::SmallStrain,
            constitutive_model: fullmag_ir::FiniteStrainConstitutiveModelIR::SaintVenantKirchhoff,
        });
        exported.magnetoelastic_modules.push(fullmag_ir::ObjectMagnetoelasticModuleIR {
            id: "unassigned_yig_mel".into(),
            object_id: "unassigned_yig".into(),
            law: fullmag_ir::MagnetostrictionLawIR::Cubic {
                name: "unassigned_yig_mel".into(),
                b1: 0.348e6,
                b2: 0.696e6,
            },
            include_lattice_rotation: true,
            include_shape_rotation: false,
            include_barnett_gyromagnetic: false,
            anisotropy_reference: fullmag_ir::AnisotropyReferenceIR::StressFree,
            shape_normal: [0.0, 0.0, 1.0],
        });

        // Also add an unassigned pure-elastic geometry (no magnetic fields) with active elasticity.
        let mut unassigned_solid = exported.geometries[0].clone();
        unassigned_solid.name = "unassigned_ggg".into();
        unassigned_solid.object_id = Some("unassigned_ggg".into());
        unassigned_solid.material = ScriptBuilderMaterialState::default();
        exported.geometries.push(unassigned_solid);
        exported.elasticity_modules.push(fullmag_ir::ObjectElasticityModuleIR {
            id: "unassigned_ggg_elasticity".into(),
            object_id: "unassigned_ggg".into(),
            density_kg_m3: 7080.0,
            stiffness: fullmag_ir::StiffnessTensorIR::Cubic {
                c11_pa: 285.7e9,
                c12_pa: 114.9e9,
                c44_pa: 90.2e9,
            },
            crystal_rotation_so3: None,
            damping: fullmag_ir::MechanicalDampingIR::None,
            absorbing_boundary: None,
            thermal_bath_enabled: false,
            kinematics: fullmag_ir::ElasticKinematicsIR::SmallStrain,
            constitutive_model: fullmag_ir::FiniteStrainConstitutiveModelIR::SaintVenantKirchhoff,
        });

        let restored = scene_document_from_script_builder(&exported);

        let mel_obj = restored.objects.iter().find(|o| o.id == "unassigned_yig").unwrap();
        let mel_mat = restored.materials.iter().find(|m| m.id == mel_obj.material_ref).unwrap();
        assert_eq!(mel_mat.material_class, crate::MaterialClass::Magnetoelastic);
        assert_eq!(mel_mat.properties.density_kg_m3, Some(5170.0));
        assert_eq!(mel_mat.properties.c11_pa, Some(269.0e9));
        assert_eq!(mel_mat.properties.b1_j_m3, Some(0.348e6));
        assert_eq!(mel_mat.properties.b2_j_m3, Some(0.696e6));

        let solid_obj = restored.objects.iter().find(|o| o.id == "unassigned_ggg").unwrap();
        let solid_mat = restored.materials.iter().find(|m| m.id == solid_obj.material_ref).unwrap();
        assert_eq!(solid_mat.material_class, crate::MaterialClass::ElasticSolid);
        assert_eq!(solid_mat.properties.density_kg_m3, Some(7080.0));
        assert_eq!(solid_mat.properties.c11_pa, Some(285.7e9));
        assert!(solid_mat.properties.ms.is_none());
    }

    #[test]
    fn restore_material_assets_preserves_fq_damping_and_full_elastic_symmetries() {
        let mut builder = sample_builder();
        builder.geometries[0].object_regions.clear();
        builder.geometries[0].allocated_region_ids.clear();
        let mut scene = scene_document_from_script_builder(&builder);
        let rot = [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
        scene.objects[0].id = "ortho_film".into();
        scene.materials[0].material_class = crate::MaterialClass::Magnetoelastic;
        scene.materials[0].properties.density_kg_m3 = Some(3200.0);
        scene.materials[0].properties.elastic_symmetry =
            Some(crate::MaterialElasticSymmetry::Orthorhombic);
        scene.materials[0].properties.c11_pa = Some(220.0e9);
        scene.materials[0].properties.c12_pa = Some(60.0e9);
        scene.materials[0].properties.c13_pa = Some(50.0e9);
        scene.materials[0].properties.c22_pa = Some(200.0e9);
        scene.materials[0].properties.c23_pa = Some(55.0e9);
        scene.materials[0].properties.c33_pa = Some(240.0e9);
        scene.materials[0].properties.c44_pa = Some(70.0e9);
        scene.materials[0].properties.c55_pa = Some(65.0e9);
        scene.materials[0].properties.c66_pa = Some(80.0e9);
        scene.materials[0].properties.crystal_rotation_so3 = Some(rot);
        scene.materials[0].properties.mechanical_damping =
            Some(crate::MaterialMechanicalDamping::KelvinVoigt {
                viscosity_voigt_pa_s: None,
                fq_longitudinal_hz: Some(1.0e13),
                fq_transverse_hz: Some(5.0e12),
            });
        scene.materials[0].properties.magnetoelastic_kind =
            Some(crate::MaterialMagnetoelasticKind::Cubic);
        scene.materials[0].properties.b1_j_m3 = Some(0.35e6);
        scene.materials[0].properties.b2_j_m3 = Some(0.70e6);

        let mut exported = scene_document_to_script_builder(&scene).unwrap();
        let derived_el = scene.materials[0]
            .properties
            .to_elasticity_module_ir("ortho_film")
            .unwrap();
        exported.elasticity_modules.push(derived_el);

        // Exported geometry overrides include the new elastic properties.
        let overrides = scene_document_to_script_builder_overrides(&scene).unwrap();
        let mat_json = &overrides["geometries"][0]["material"];
        assert_eq!(mat_json["c22_pa"], serde_json::json!(200.0e9));
        assert_eq!(mat_json["c66_pa"], serde_json::json!(80.0e9));
        assert_eq!(mat_json["crystal_rotation_so3"], serde_json::json!(rot));
        assert_eq!(
            mat_json["mechanical_damping"]["kind"],
            serde_json::json!("kelvin_voigt")
        );

        // Restoring with matching materialized Kelvin-Voigt module preserves original from_fQ representation!
        let restored = scene_document_from_script_builder(&exported);
        let restored_mat = restored
            .materials
            .iter()
            .find(|m| m.id == restored.objects[0].material_ref)
            .unwrap();
        assert_eq!(
            restored_mat.properties.elastic_symmetry,
            Some(crate::MaterialElasticSymmetry::Orthorhombic)
        );
        assert_eq!(restored_mat.properties.crystal_rotation_so3, Some(rot));
        assert_eq!(
            restored_mat.properties.mechanical_damping,
            Some(crate::MaterialMechanicalDamping::KelvinVoigt {
                viscosity_voigt_pa_s: None,
                fq_longitudinal_hz: Some(1.0e13),
                fq_transverse_hz: Some(5.0e12),
            })
        );
    }

    #[test]
    fn mtj_collections_and_voronoi_round_trip_through_scene_builder_and_overrides() {
        let mut builder = sample_builder();
        let mut free_layer = builder.geometries[0].clone();
        builder.geometries[0].name = "ref_layer".to_string();
        builder.geometries[0].object_id = Some("ref_layer".to_string());
        builder.geometries[0].object_regions.clear();
        builder.geometries[0].allocated_region_ids.clear();

        free_layer.name = "free_layer".to_string();
        free_layer.object_id = Some("free_layer".to_string());
        free_layer.object_regions.clear();
        free_layer.allocated_region_ids.clear();
        free_layer.voronoi_fields = vec![serde_json::from_value(serde_json::json!({
            "object_id": "free_layer",
            "grain_size": 12.0e-9,
            "seed": 42,
            "ms_std": 0.02,
            "ku1_mean": 1500.0,
            "ku1_std": 120.0,
            "axis_distribution": "uniform_in_plane",
            "gb_exchange_scale": 0.65
        }))
        .expect("voronoi fixture")];
        builder.geometries.push(free_layer);
        builder.initial_state = None;
        builder.mesh_interfaces.clear();
        builder.study_pipeline = None;

        builder.tunnel_barriers = vec![serde_json::from_value(serde_json::json!({
            "id": "tb_mgo",
            "surface_selector": {
                "kind": "multilayer_face_pair",
                "lower_object_id": "ref_layer",
                "upper_object_id": "free_layer",
                "axis": "z"
            },
            "ra_p": 12.0e-12,
            "tmr_0": 1.2,
            "v_half": 0.45,
            "v_breakdown": 1.4,
            "refresh_mode": "per_rk_stage",
            "barrier_formulation": "broken_h1_robin",
            "reaction_on_reference": true,
            "enabled": true
        }))
        .expect("tunnel barrier fixture")];
        builder.exchange_bias_interfaces = vec![serde_json::from_value(serde_json::json!({
            "id": "eb_afm",
            "surface_selector": {
                "kind": "box_face",
                "object_id": "ref_layer",
                "face": "bottom"
            },
            "J_eb": 8.5e-4,
            "K_rot": 1.5e-4,
            "direction": [1.0, 0.0, 0.0],
            "af_model": "static_unidirectional",
            "enabled": true
        }))
        .expect("exchange bias fixture")];
        builder.interfacial_anisotropies = vec![serde_json::from_value(serde_json::json!({
            "id": "ipma_fl",
            "surface_selector": {
                "kind": "box_face",
                "object_id": "free_layer",
                "face": "bottom"
            },
            "K_s": 1.1e-3,
            "vcma_xi": 4.5e-14,
            "barrier_thickness": 1.2e-9,
            "tunnel_barrier_id": "tb_mgo",
            "normal": [0.0, 0.0, 1.0],
            "enabled": true
        }))
        .expect("ipma fixture")];
        builder.external_circuits = vec![serde_json::from_value(serde_json::json!({
            "id": "circ_4t",
            "topology": "four_terminal",
            "tunnel_barrier_id": "tb_mgo",
            "z0": 50.0,
            "r_series": 10.0,
            "dc_bias_current": 1.0e-4,
            "rf_power_dbm": -18.0,
            "rf_frequency_hz": 450.0e6,
            "enabled": true
        }))
        .expect("external circuit fixture")];
        let base_stage = builder.stages[0].clone();
        let mut iv_stage = base_stage.clone();
        iv_stage.kind = "iv_sweep".to_string();
        iv_stage.extra.insert("stage_id".to_string(), serde_json::json!("iv_1"));
        iv_stage.extra.insert("mode".to_string(), serde_json::json!("voltage"));
        iv_stage.extra.insert("schedule".to_string(), serde_json::json!([-0.2, 0.0, 0.2]));
        iv_stage.extra.insert("circuit_id".to_string(), serde_json::json!("circ_4t"));

        let mut bc_stage = base_stage.clone();
        bc_stage.kind = "bias_current_sweep".to_string();
        bc_stage.extra.insert("stage_id".to_string(), serde_json::json!("bc_1"));
        bc_stage.extra.insert("currents_a".to_string(), serde_json::json!([-2.0e-4, 2.0e-4]));
        bc_stage.extra.insert("circuit_id".to_string(), serde_json::json!("circ_4t"));

        let mut rf_stage = base_stage;
        rf_stage.kind = "rf_frequency_sweep".to_string();
        rf_stage.extra.insert("stage_id".to_string(), serde_json::json!("rf_1"));
        rf_stage.extra.insert("frequencies_hz".to_string(), serde_json::json!([350.0e6, 450.0e6]));
        rf_stage.extra.insert("rf_power_dbm".to_string(), serde_json::json!(-20.0));
        rf_stage.extra.insert("circuit_id".to_string(), serde_json::json!("circ_4t"));
        rf_stage.extra.insert("record_spatial_fft_snapshots".to_string(), serde_json::json!(true));

        builder.stages = vec![iv_stage, bc_stage, rf_stage];

        let scene = scene_document_from_script_builder(&builder);
        let round_trip = scene_document_to_script_builder(&scene)
            .expect("MTJ scene should round-trip cleanly");
        assert_eq!(round_trip.tunnel_barriers, builder.tunnel_barriers);
        assert_eq!(
            round_trip.exchange_bias_interfaces,
            builder.exchange_bias_interfaces
        );
        assert_eq!(
            round_trip.interfacial_anisotropies,
            builder.interfacial_anisotropies
        );
        assert_eq!(round_trip.external_circuits, builder.external_circuits);
        assert_eq!(
            round_trip.geometries[1].voronoi_fields,
            builder.geometries[1].voronoi_fields
        );
        assert_eq!(round_trip.stages.len(), 3);

        let overrides = scene_document_to_script_builder_overrides(&scene)
            .expect("MTJ overrides should serialize cleanly");
        assert_eq!(overrides["tunnel_barriers"].as_array().unwrap().len(), 1);
        assert_eq!(
            overrides["exchange_bias_interfaces"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            overrides["interfacial_anisotropies"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(overrides["external_circuits"].as_array().unwrap().len(), 1);
        assert_eq!(
            overrides["geometries"][1]["voronoi_fields"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(overrides["stages"][0]["stage_id"], "iv_1");
        assert_eq!(overrides["stages"][1]["currents_a"], serde_json::json!([-2.0e-4, 2.0e-4]));
        assert_eq!(
            overrides["stages"][2]["record_spatial_fft_snapshots"],
            serde_json::json!(true)
        );
    }

}
