use super::*;
use axum::http::StatusCode;
use serde_json::json;

fn scene() -> SceneDocument {
    serde_json::from_value(json!({
        "version":"scene.v2","revision":4,
        "objects":[{"id":"body","name":"Body","role":"magnet","material_ref":"old",
            "geometry":{"geometry_kind":"box","geometry_params":{"size":[1e-7,1e-7,1e-8]}}}]
    }))
    .unwrap()
}

fn create(source: bool, target: Option<&str>) -> AuthoringTransactionRequest {
    let mut input = json!({"kind":"create_material","base_revision":4,"material_id":"mat:sample",
        "name":"Sample","properties":{"Ms":900000.0,"Aex":1.3e-11,"alpha":0.01},
        "references":[{"label":"Experiment","citation":"Sample A"}],"assign_to_object_id":target});
    if source {
        input["source"] = json!({"catalog_id":"custom:parent","catalog_revision":7,"name":"Parent","kind":"custom",
            "properties":{"Ms":800000.0,"Aex":1.3e-11,"alpha":0.01},
            "references":[{"label":"Paper","url":"https://example.org/paper"}]});
    }
    serde_json::from_value(input).unwrap()
}

#[test]
fn creates_and_assigns_one_independent_material_with_source_and_unchanged_physics() {
    let mut value = scene();
    let physics = value.objects[0].physics_stack.clone();
    apply_authoring_transaction(&mut value, create(true, Some("body"))).unwrap();
    assert_eq!(value.objects[0].material_ref, "mat:sample");
    assert_eq!(value.objects[0].physics_stack, physics);
    let asset = &value.materials[0];
    assert_eq!(asset.properties.ms, Some(900000.0));
    assert_eq!(asset.source.as_ref().unwrap().properties.ms, Some(800000.0));
    assert_eq!(asset.source.as_ref().unwrap().catalog_revision, 7);
    let single = serde_json::to_value(build_material_resource(asset, 4, 1)).unwrap();
    let full =
        serde_json::to_value(SceneResource::from_scene_document(value.clone()).unwrap()).unwrap();
    assert_eq!(single["source"], full["materials"][0]["source"]);
    assert_eq!(
        single["source"]["references"][0]["url"],
        "https://example.org/paper"
    );
}

#[test]
fn selecting_a_source_preserves_exact_reference_text() {
    let mut value = scene();
    let mut input = serde_json::to_value(create(true, Some("body"))).unwrap();
    let refs = json!([{"label":" Sample ","citation":" Report A ","url":"https://example.org"}]);
    input["references"] = refs.clone();
    input["source"]["references"] = refs;
    apply_authoring_transaction(&mut value, serde_json::from_value(input).unwrap()).unwrap();
    let asset = &value.materials[0];
    assert_eq!(asset.references, asset.source.as_ref().unwrap().references);
}

#[test]
fn create_assignment_rejects_missing_or_nonmagnetic_target_without_partial_mutation() {
    for target in ["missing", "body"] {
        let mut value = scene();
        if target == "body" {
            value.objects[0].role = "auxiliary".into();
        }
        let before = value.clone();
        let error =
            apply_authoring_transaction(&mut value, create(true, Some(target))).unwrap_err();
        assert_eq!(
            error.status,
            if target == "missing" {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_REQUEST
            }
        );
        assert_eq!(value, before);
    }
}

#[test]
fn legacy_create_without_source_or_assignment_remains_valid() {
    let mut value = scene();
    apply_authoring_transaction(&mut value, create(false, None)).unwrap();
    assert_eq!(value.objects[0].material_ref, "old");
    assert!(value.materials[0].source.is_none());
}

#[test]
fn incomplete_material_can_be_assigned_without_inventing_parameters() {
    let mut value = scene();
    let mut input = serde_json::to_value(create(false, Some("body"))).unwrap();
    input["properties"]["Ms"] = json!(null);
    input["properties"]["Aex"] = json!(null);
    apply_authoring_transaction(&mut value, serde_json::from_value(input).unwrap()).unwrap();
    assert_eq!(value.objects[0].material_ref, "mat:sample");
    assert!(value.materials[0].properties.ms.is_none());
    assert!(fullmag_authoring::scene_document_has_unresolved_solve_prerequisites(&value));
}

#[test]
fn material_database_assignment_and_edits_do_not_enable_implicit_dmi() {
    use ScriptBuilderMagneticInteractionKind::{BulkDmi, InterfacialDmi};

    let mut value = scene();
    let mut input = serde_json::to_value(create(true, Some("body"))).unwrap();
    input["properties"]["Dind"] = json!(-0.001);
    apply_authoring_transaction(&mut value, serde_json::from_value(input).unwrap()).unwrap();
    let interfacial = find_interaction(&value.objects[0], InterfacialDmi).unwrap();
    assert!(!interfacial.enabled);

    let patch = serde_json::from_value(json!({"properties":{"Dbulk":0.002}})).unwrap();
    apply_patch_material_transaction(&mut value, Some(4), "mat:sample", patch).unwrap();
    let bulk = find_interaction(&value.objects[0], BulkDmi).unwrap();
    assert!(!bulk.enabled);
    assert_eq!(value.materials[0].properties.dind, Some(-0.001));
    assert_eq!(value.materials[0].properties.dbulk, Some(0.002));
}

#[test]
fn selecting_a_database_copy_from_the_existing_material_dropdown_preserves_dmi() {
    use ScriptBuilderMagneticInteractionKind::InterfacialDmi;

    for explicitly_enabled in [false, true] {
        let mut value = scene();
        if explicitly_enabled {
            value.objects[0].physics_stack.push(ScriptBuilderMagneticInteractionEntry {
                kind: InterfacialDmi, enabled: true, params: Some(json!({"dind":0.004})),
            });
        }
        let mut input = serde_json::to_value(create(true, None)).unwrap();
        input["properties"]["Dind"] = json!(-0.001);
        input["references"] = json!([{"label":" Sample "}]);
        input["source"]["references"] = input["references"].clone();
        apply_authoring_transaction(&mut value, serde_json::from_value(input).unwrap()).unwrap();
        let asset = &value.materials[0];
        assert_eq!(asset.references, asset.source.as_ref().unwrap().references);
        let patch = serde_json::from_value(json!({"base_revision":4,"material_ref":"mat:sample"})).unwrap();
        apply_object_patch(&mut value, "body", patch).unwrap();
        let interaction = find_interaction(&value.objects[0], InterfacialDmi).unwrap();
        assert_eq!(interaction.enabled, explicitly_enabled);
        assert_eq!(interaction.params.as_ref().unwrap()["dind"], json!(-0.001));
    }
}

#[test]
fn material_database_assignment_preserves_legacy_active_dmi() {
    use ScriptBuilderMagneticInteractionKind::InterfacialDmi;

    let mut value = scene();
    let mut previous = serde_json::to_value(create(false, None)).unwrap();
    previous["material_id"] = json!("old");
    previous["properties"]["Dind"] = json!(-0.001);
    apply_authoring_transaction(&mut value, serde_json::from_value(previous).unwrap()).unwrap();

    apply_authoring_transaction(&mut value, create(true, Some("body"))).unwrap();
    assert!(find_interaction(&value.objects[0], InterfacialDmi).unwrap().enabled);
    assert!(value.materials[1].properties.dind.is_none());
}

#[test]
fn invalid_source_parameters_and_stale_revision_leave_scene_untouched() {
    for field in ["source", "properties", "base_revision"] {
        let mut value = scene();
        let before = value.clone();
        let mut input = serde_json::to_value(create(true, Some("body"))).unwrap();
        match field {
            "source" => input["source"]["catalog_revision"] = json!(0),
            "properties" => input["properties"]["alpha"] = json!(-0.1),
            _ => input["base_revision"] = json!(3),
        }
        let error = apply_authoring_transaction(&mut value, serde_json::from_value(input).unwrap())
            .unwrap_err();
        assert_eq!(
            error.status,
            if field == "base_revision" {
                StatusCode::CONFLICT
            } else {
                StatusCode::BAD_REQUEST
            }
        );
        assert_eq!(value, before);
    }
}

#[test]
fn scene_material_edits_keep_the_original_source_snapshot() {
    let mut value = scene();
    apply_authoring_transaction(&mut value, create(true, None)).unwrap();
    let source = value.materials[0].source.clone();
    let patch: MaterialPatchRequest = serde_json::from_value(json!({
        "name":"Edited sample", "properties":{"Ms":1000000.0}
    }))
    .unwrap();
    apply_patch_material_transaction(&mut value, Some(4), "mat:sample", patch).unwrap();
    assert_eq!(value.materials[0].source, source);
    assert_eq!(value.materials[0].properties.ms, Some(1000000.0));
}

fn solid_scene() -> SceneDocument {
    serde_json::from_value(json!({
        "version": "scene.v2",
        "revision": 4,
        "objects": [
            {
                "id": "substrate",
                "name": "GGG Substrate",
                "role": "solid",
                "material_ref": "",
                "geometry": {"geometry_kind": "box", "geometry_params": {"size": [1e-6, 1e-6, 1e-7]}}
            },
            {
                "id": "film",
                "name": "YIG Film",
                "role": "magnet",
                "material_ref": "old",
                "geometry": {"geometry_kind": "box", "geometry_params": {"size": [1e-6, 1e-6, 1e-8]}}
            }
        ]
    }))
    .unwrap()
}

fn create_elastic_solid(target: Option<&str>) -> AuthoringTransactionRequest {
    serde_json::from_value(json!({
        "kind": "create_material",
        "base_revision": 4,
        "material_id": "mat:ggg",
        "name": "GGG (Gd3Ga5O12)",
        "material_class": "elastic_solid",
        "properties": {
            "density_kg_m3": 7080.0,
            "elastic_symmetry": "cubic",
            "c11_pa": 285.7e9,
            "c12_pa": 114.9e9,
            "c44_pa": 90.2e9
        },
        "references": [{"label": "Graham & Chang", "url": "https://doi.org/10.1063/1.1659195"}],
        "assign_to_object_id": target
    }))
    .unwrap()
}

fn create_magnetoelastic(target: Option<&str>) -> AuthoringTransactionRequest {
    serde_json::from_value(json!({
        "kind": "create_material",
        "base_revision": 4,
        "material_id": "mat:yig_mel",
        "name": "YIG",
        "material_class": "magnetoelastic",
        "properties": {
            "Ms": 140000.0,
            "Aex": 3.7e-12,
            "alpha": 0.0001,
            "density_kg_m3": 5170.0,
            "elastic_symmetry": "cubic",
            "c11_pa": 269.0e9,
            "c12_pa": 107.7e9,
            "c44_pa": 76.4e9,
            "magnetoelastic_kind": "cubic",
            "b1_j_m3": 0.348e6,
            "b2_j_m3": 0.696e6,
            "anisotropy_reference": "stress_free",
            "include_lattice_rotation": true
        },
        "assign_to_object_id": target
    }))
    .unwrap()
}

#[test]
fn elastic_solid_assignment_to_solid_upserts_elasticity_module_and_preserves_class() {
    let mut value = solid_scene();
    apply_authoring_transaction(&mut value, create_elastic_solid(Some("substrate"))).unwrap();

    assert_eq!(value.objects[0].material_ref, "mat:ggg");
    assert_eq!(
        value.materials[0].material_class,
        fullmag_authoring::MaterialClass::ElasticSolid
    );
    assert_eq!(value.elasticity_modules.len(), 1);
    assert_eq!(value.elasticity_modules[0].object_id, "substrate");
    assert_eq!(value.elasticity_modules[0].density_kg_m3, 7080.0);
    let el_interaction =
        find_interaction(&value.objects[0], ScriptBuilderMagneticInteractionKind::Elasticity)
            .unwrap();
    assert!(el_interaction.enabled);

    let single = serde_json::to_value(build_material_resource(&value.materials[0], 4, 1)).unwrap();
    let full =
        serde_json::to_value(SceneResource::from_scene_document(value.clone()).unwrap()).unwrap();
    assert_eq!(single["material_class"], "elastic_solid");
    assert_eq!(full["materials"][0]["material_class"], "elastic_solid");
    assert!(single["properties"].get("alpha").is_none());

    // Patching elastic_solid properties updates scene.elasticity_modules atomically.
    let patch: MaterialPatchRequest = serde_json::from_value(json!({
        "properties": { "c11_pa": 290.0e9 }
    }))
    .unwrap();
    apply_patch_material_transaction(&mut value, Some(4), "mat:ggg", patch).unwrap();
    assert_eq!(value.materials[0].properties.c11_pa, Some(290.0e9));
    match &value.elasticity_modules[0].stiffness {
        fullmag_ir::StiffnessTensorIR::Cubic { c11_pa, .. } => assert_eq!(*c11_pa, 290.0e9),
        other => panic!("expected cubic stiffness, got {other:?}"),
    }

    // Born-unstable patch fails closed without partial mutation.
    let before = value.clone();
    let bad_patch: MaterialPatchRequest = serde_json::from_value(json!({
        "properties": { "c44_pa": -1.0 }
    }))
    .unwrap();
    let err = apply_patch_material_transaction(&mut value, Some(4), "mat:ggg", bad_patch)
        .unwrap_err();
    assert_eq!(err.status, StatusCode::BAD_REQUEST);
    assert_eq!(value, before);
}

#[test]
fn object_patch_enforces_role_class_compatibility_and_upserts_solid_elasticity() {
    let mut value = solid_scene();
    apply_authoring_transaction(&mut value, create_elastic_solid(None)).unwrap();
    apply_authoring_transaction(&mut value, create_magnetoelastic(None)).unwrap();

    // Assign elastic_solid to solid via apply_object_patch -> succeeds & upserts elasticity.
    let solid_patch =
        serde_json::from_value(json!({"base_revision": 4, "material_ref": "mat:ggg"})).unwrap();
    apply_object_patch(&mut value, "substrate", solid_patch).unwrap();
    assert_eq!(value.objects[0].material_ref, "mat:ggg");
    assert_eq!(value.elasticity_modules.len(), 1);

    // Assigning elastic_solid to magnet via apply_object_patch -> 400 without mutation.
    let before = value.clone();
    let bad_magnet_patch =
        serde_json::from_value(json!({"base_revision": 4, "material_ref": "mat:ggg"})).unwrap();
    let err = apply_object_patch(&mut value, "film", bad_magnet_patch).unwrap_err();
    assert_eq!(err.status, StatusCode::BAD_REQUEST);
    assert_eq!(value, before);

    // Assigning magnetoelastic to solid via apply_object_patch -> 400 without mutation.
    let bad_solid_patch =
        serde_json::from_value(json!({"base_revision": 4, "material_ref": "mat:yig_mel"}))
            .unwrap();
    let err = apply_object_patch(&mut value, "substrate", bad_solid_patch).unwrap_err();
    assert_eq!(err.status, StatusCode::BAD_REQUEST);
    assert_eq!(value, before);
}

#[test]
fn magnetoelastic_assignment_to_magnet_preserves_adr_0086_and_rejects_cross_class_create() {
    let mut value = solid_scene();
    // Assigning magnetoelastic to magnet must NOT implicitly activate elasticity or magnetoelastic modules (ADR 0086).
    apply_authoring_transaction(&mut value, create_magnetoelastic(Some("film"))).unwrap();
    assert_eq!(value.objects[1].material_ref, "mat:yig_mel");
    assert!(value.elasticity_modules.is_empty());
    assert!(value.magnetoelastic_modules.is_empty());
    assert!(value.objects[1].physics_stack.is_empty());

    // Cross-class CreateMaterial assignments fail closed with 400 and zero mutation.
    let before = value.clone();
    let err = apply_authoring_transaction(&mut value, create_elastic_solid(Some("film")))
        .unwrap_err();
    assert_eq!(err.status, StatusCode::BAD_REQUEST);
    assert_eq!(value, before);

    let err = apply_authoring_transaction(&mut value, create(false, Some("substrate")))
        .unwrap_err();
    assert_eq!(err.status, StatusCode::BAD_REQUEST);
    assert_eq!(value, before);
}

#[test]
fn patch_material_rejects_null_alpha_and_forbidden_mechanical_fields_on_ferromagnet() {
    let mut value = scene();
    apply_authoring_transaction(&mut value, create(false, Some("body"))).unwrap();
    let before = value.clone();

    // Nulling alpha on a ferromagnet must fail closed with HTTP 400 and leave scene untouched.
    let null_alpha_patch: MaterialPatchRequest = serde_json::from_value(json!({
        "properties": { "alpha": null }
    }))
    .unwrap();
    let err = apply_patch_material_transaction(&mut value, Some(4), "mat:sample", null_alpha_patch)
        .unwrap_err();
    assert_eq!(err.status, StatusCode::BAD_REQUEST);
    assert_eq!(value, before);

    // Adding mechanical fields onto a ferromagnet must also fail closed with HTTP 400.
    let mech_patch: MaterialPatchRequest = serde_json::from_value(json!({
        "properties": { "density_kg_m3": 8700.0 }
    }))
    .unwrap();
    let err = apply_patch_material_transaction(&mut value, Some(4), "mat:sample", mech_patch)
        .unwrap_err();
    assert_eq!(err.status, StatusCode::BAD_REQUEST);
    assert_eq!(value, before);
}

#[test]
fn object_patch_allows_legacy_ferromagnet_on_conductor_and_rejects_elastic_or_magnetoelastic() {
    let mut value: SceneDocument = serde_json::from_value(json!({
        "version": "scene.v2",
        "revision": 4,
        "objects": [{
            "id": "lead",
            "name": "Copper Lead",
            "role": "conductor",
            "material_ref": "",
            "geometry": {"geometry_kind": "box", "geometry_params": {"size": [1e-6, 1e-6, 2e-8]}}
        }]
    }))
    .unwrap();

    // Create default-class (Ferromagnet, Ms: null) + ElasticSolid + Magnetoelastic materials.
    let mut cu_create = serde_json::to_value(create(false, None)).unwrap();
    cu_create["material_id"] = json!("mat:cu");
    cu_create["name"] = json!("Copper");
    cu_create["properties"]["Ms"] = json!(null);
    cu_create["properties"]["Aex"] = json!(null);
    apply_authoring_transaction(&mut value, serde_json::from_value(cu_create).unwrap()).unwrap();
    apply_authoring_transaction(&mut value, create_elastic_solid(None)).unwrap();
    apply_authoring_transaction(&mut value, create_magnetoelastic(None)).unwrap();

    // 1. Legacy conductor assigning default-class Ferromagnet via apply_object_patch succeeds.
    let cu_patch =
        serde_json::from_value(json!({"base_revision": 4, "material_ref": "mat:cu"})).unwrap();
    apply_object_patch(&mut value, "lead", cu_patch).unwrap();
    assert_eq!(value.objects[0].material_ref, "mat:cu");

    // 2. Assigning ElasticSolid or Magnetoelastic to conductor fails with HTTP 400 without mutation.
    let before = value.clone();
    for mat_ref in ["mat:ggg", "mat:yig_mel"] {
        let bad_patch =
            serde_json::from_value(json!({"base_revision": 4, "material_ref": mat_ref})).unwrap();
        let err = apply_object_patch(&mut value, "lead", bad_patch).unwrap_err();
        assert_eq!(err.status, StatusCode::BAD_REQUEST, "{mat_ref}");
        assert_eq!(value, before, "{mat_ref}");
    }

    // 3. CreateMaterial with assign_to_object_id remains strict for conductor (rejects with 400).
    let mut direct_assign = serde_json::to_value(create(false, Some("lead"))).unwrap();
    direct_assign["material_id"] = json!("mat:cu_direct");
    let err = apply_authoring_transaction(&mut value, serde_json::from_value(direct_assign).unwrap())
        .unwrap_err();
    assert_eq!(err.status, StatusCode::BAD_REQUEST);
    assert_eq!(value, before);
}

#[test]
fn solid_material_patch_exclusivity_for_damping_and_crystal_rotation_precedence() {
    let mut value = solid_scene();
    // 1. Create GGG with legacy scalar mechanical_damping_eta_m_per_s and assign to solid.
    let create_ggg: AuthoringTransactionRequest = serde_json::from_value(json!({
        "kind": "create_material",
        "base_revision": 4,
        "material_id": "mat:ggg_damped",
        "name": "GGG Damped",
        "material_class": "elastic_solid",
        "properties": {
            "density_kg_m3": 7080.0,
            "elastic_symmetry": "cubic",
            "c11_pa": 285.7e9,
            "c12_pa": 114.9e9,
            "c44_pa": 90.2e9,
            "mechanical_damping_eta_m_per_s": 2500.0
        },
        "assign_to_object_id": "substrate"
    }))
    .unwrap();
    apply_authoring_transaction(&mut value, create_ggg).unwrap();
    assert_eq!(
        value.elasticity_modules[0].damping,
        fullmag_ir::MechanicalDampingIR::MassProportional {
            eta_m_per_s: 2500.0
        }
    );

    // 2. Single-PATCH switch from legacy scalar eta_m to Rayleigh automatically clears eta_m
    //    and updates ObjectElasticityModuleIR.
    let to_rayleigh: MaterialPatchRequest = serde_json::from_value(json!({
        "properties": {
            "mechanical_damping": {
                "kind": "rayleigh",
                "alpha_r_per_s": 120.0,
                "beta_r_s": 2.5e-12
            }
        }
    }))
    .unwrap();
    apply_patch_material_transaction(&mut value, Some(4), "mat:ggg_damped", to_rayleigh).unwrap();
    assert!(value.materials[0]
        .properties
        .mechanical_damping_eta_m_per_s
        .is_none());
    assert_eq!(
        value.elasticity_modules[0].damping,
        fullmag_ir::MechanicalDampingIR::Rayleigh {
            alpha_r_per_s: 120.0,
            beta_r_s: 2.5e-12,
        }
    );

    // 3. Single-PATCH switch to Kelvin-Voigt from_fQ materializes viscosity into ObjectElasticityModuleIR.
    let to_kv_fq: MaterialPatchRequest = serde_json::from_value(json!({
        "properties": {
            "mechanical_damping": {
                "kind": "kelvin_voigt",
                "fq_longitudinal_hz": 1.0e13,
                "fq_transverse_hz": 5.0e12
            }
        }
    }))
    .unwrap();
    apply_patch_material_transaction(&mut value, Some(4), "mat:ggg_damped", to_kv_fq).unwrap();
    assert!(matches!(
        value.elasticity_modules[0].damping,
        fullmag_ir::MechanicalDampingIR::KelvinVoigt { .. }
    ));

    // 4. Single-PATCH switch back to scalar mechanical_damping_eta_m_per_s automatically clears mechanical_damping.
    let back_to_eta: MaterialPatchRequest = serde_json::from_value(json!({
        "properties": { "mechanical_damping_eta_m_per_s": 900.0 }
    }))
    .unwrap();
    apply_patch_material_transaction(&mut value, Some(4), "mat:ggg_damped", back_to_eta).unwrap();
    assert!(value.materials[0].properties.mechanical_damping.is_none());
    assert_eq!(
        value.materials[0].properties.mechanical_damping_eta_m_per_s,
        Some(900.0)
    );
    assert_eq!(
        value.elasticity_modules[0].damping,
        fullmag_ir::MechanicalDampingIR::MassProportional { eta_m_per_s: 900.0 }
    );

    // 5. Explicitly sending BOTH conflicting damping fields in the same PATCH fails closed (400) without mutation.
    let before_conflict = value.clone();
    let conflicting_patch: MaterialPatchRequest = serde_json::from_value(json!({
        "properties": {
            "mechanical_damping_eta_m_per_s": 900.0,
            "mechanical_damping": {
                "kind": "rayleigh",
                "alpha_r_per_s": 50.0,
                "beta_r_s": 1.0e-12
            }
        }
    }))
    .unwrap();
    let err = apply_patch_material_transaction(
        &mut value,
        Some(4),
        "mat:ggg_damped",
        conflicting_patch,
    )
    .unwrap_err();
    assert_eq!(err.status, StatusCode::BAD_REQUEST);
    assert_eq!(value, before_conflict);

    // 6. Crystal rotation SO(3) precedence:
    //    (a) Patching crystal_rotation_so3 flows into ObjectElasticityModuleIR instead of being clobbered.
    let rot_a = [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
    let set_rot_a: MaterialPatchRequest = serde_json::from_value(json!({
        "properties": { "crystal_rotation_so3": rot_a }
    }))
    .unwrap();
    apply_patch_material_transaction(&mut value, Some(4), "mat:ggg_damped", set_rot_a).unwrap();
    assert_eq!(value.materials[0].properties.crystal_rotation_so3, Some(rot_a));
    assert_eq!(value.elasticity_modules[0].crystal_rotation_so3, Some(rot_a));

    //    (b) Patching crystal_rotation_so3 to a different SO(3) updates ObjectElasticityModuleIR.
    let rot_b = [[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let set_rot_b: MaterialPatchRequest = serde_json::from_value(json!({
        "properties": { "crystal_rotation_so3": rot_b }
    }))
    .unwrap();
    apply_patch_material_transaction(&mut value, Some(4), "mat:ggg_damped", set_rot_b).unwrap();
    assert_eq!(value.elasticity_modules[0].crystal_rotation_so3, Some(rot_b));

    //    (c) Explicitly clearing crystal_rotation_so3 via null clears ObjectElasticityModuleIR too.
    let clear_rot: MaterialPatchRequest = serde_json::from_value(json!({
        "properties": { "crystal_rotation_so3": null }
    }))
    .unwrap();
    apply_patch_material_transaction(&mut value, Some(4), "mat:ggg_damped", clear_rot).unwrap();
    assert!(value.materials[0].properties.crystal_rotation_so3.is_none());
    assert!(value.elasticity_modules[0].crystal_rotation_so3.is_none());

    //    (d) When material has no crystal_rotation_so3 but the object's module has an existing orientation,
    //        patching an unrelated constant preserves the existing module orientation.
    value.elasticity_modules[0].crystal_rotation_so3 = Some(rot_a);
    let patch_c11: MaterialPatchRequest = serde_json::from_value(json!({
        "properties": { "c11_pa": 290.0e9 }
    }))
    .unwrap();
    apply_patch_material_transaction(&mut value, Some(4), "mat:ggg_damped", patch_c11).unwrap();
    assert_eq!(value.elasticity_modules[0].crystal_rotation_so3, Some(rot_a));
}

#[test]
fn solid_material_create_and_patch_supports_tetragonal_orthorhombic_and_anisotropic_ir() {
    let mut value = solid_scene();
    let rot = [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
    let mut visc = [0.0_f64; 21];
    for idx in fullmag_authoring::VOIGT21_DIAGONAL_INDICES {
        visc[idx] = 1.5e-3;
    }

    // Create Tetragonal 4/mmm + SO(3) + Combined damping directly assigned to solid.
    let create_tet: AuthoringTransactionRequest = serde_json::from_value(json!({
        "kind": "create_material",
        "base_revision": 4,
        "material_id": "mat:rutile",
        "name": "Rutile",
        "material_class": "elastic_solid",
        "properties": {
            "density_kg_m3": 4250.0,
            "elastic_symmetry": "tetragonal_4mmm",
            "c11_pa": 268.0e9,
            "c12_pa": 175.0e9,
            "c13_pa": 147.0e9,
            "c33_pa": 484.0e9,
            "c44_pa": 124.0e9,
            "c66_pa": 190.0e9,
            "crystal_rotation_so3": rot,
            "mechanical_damping": {
                "kind": "combined",
                "eta_m_per_s": 300.0,
                "viscosity_voigt_pa_s": visc
            }
        },
        "assign_to_object_id": "substrate"
    }))
    .unwrap();
    apply_authoring_transaction(&mut value, create_tet).unwrap();
    assert!(matches!(
        value.elasticity_modules[0].stiffness,
        fullmag_ir::StiffnessTensorIR::Tetragonal4mmm { c66_pa, .. } if c66_pa == 190.0e9
    ));
    assert_eq!(value.elasticity_modules[0].crystal_rotation_so3, Some(rot));
    assert_eq!(
        value.elasticity_modules[0].damping,
        fullmag_ir::MechanicalDampingIR::Combined {
            eta_m_per_s: 300.0,
            viscosity_voigt_pa_s: visc,
        }
    );

    // Switch symmetry to Orthorhombic via PATCH.
    let to_ortho: MaterialPatchRequest = serde_json::from_value(json!({
        "properties": {
            "elastic_symmetry": "orthorhombic",
            "c11_pa": 220.0e9,
            "c12_pa": 60.0e9,
            "c13_pa": 50.0e9,
            "c22_pa": 200.0e9,
            "c23_pa": 55.0e9,
            "c33_pa": 240.0e9,
            "c44_pa": 70.0e9,
            "c55_pa": 65.0e9,
            "c66_pa": 80.0e9
        }
    }))
    .unwrap();
    apply_patch_material_transaction(&mut value, Some(4), "mat:rutile", to_ortho).unwrap();
    assert!(matches!(
        value.elasticity_modules[0].stiffness,
        fullmag_ir::StiffnessTensorIR::Orthorhombic { c22_pa, c55_pa, .. }
            if c22_pa == 200.0e9 && c55_pa == 65.0e9
    ));

    // Switch symmetry to Anisotropic Voigt-21 (clearing scalar stiffness fields) via PATCH.
    let voigt_21 = [
        203.0e9, 53.0e9, 75.0e9, 9.0e9, 0.0, 0.0,
        203.0e9, 75.0e9, -9.0e9, 0.0, 0.0,
        245.0e9, 0.0, 0.0, 0.0,
        60.0e9, 0.0, 0.0,
        60.0e9, 9.0e9,
        75.0e9,
    ];
    let to_aniso: MaterialPatchRequest = serde_json::from_value(json!({
        "properties": {
            "elastic_symmetry": "anisotropic",
            "c11_pa": null,
            "c12_pa": null,
            "c13_pa": null,
            "c22_pa": null,
            "c23_pa": null,
            "c33_pa": null,
            "c44_pa": null,
            "c55_pa": null,
            "c66_pa": null,
            "voigt_21_pa": voigt_21
        }
    }))
    .unwrap();
    apply_patch_material_transaction(&mut value, Some(4), "mat:rutile", to_aniso).unwrap();
    assert!(matches!(
        value.elasticity_modules[0].stiffness,
        fullmag_ir::StiffnessTensorIR::AnisotropicVoigt21 { upper_triangle_pa }
            if upper_triangle_pa == voigt_21
    ));
}
