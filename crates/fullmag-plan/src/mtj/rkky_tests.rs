use super::*;

fn set_selectors(coupling: &mut fullmag_ir::CouplingIR, source: &str, target: &str) {
    let CouplingEndpointIR::Surface { selector, .. } = &mut coupling.source else {
        panic!("expected surface source");
    };
    *selector = source.to_string();
    let CouplingEndpointIR::Surface { selector, .. } = &mut coupling.target else {
        panic!("expected surface target");
    };
    *selector = target.to_string();
}

fn fdm_layers() -> Vec<FdmLayerPlanIR> {
    let execution = crate::plan(&super::tests::saf_two_layer_problem()).expect("baseline SAF plan");
    let fullmag_ir::BackendPlanIR::FdmMultilayer(plan) = execution.backend_plan else {
        panic!("expected multilayer FDM");
    };
    plan.layers
}

#[test]
fn a02_fdm_rejects_reversed_and_normalized_duplicate_iec() {
    let mut problem = super::tests::saf_two_layer_problem();
    let mut layers = fdm_layers();
    layers[0].magnet_name = "pl_alias".to_string();
    let mut duplicate = problem.couplings[0].clone();
    duplicate.coupling_id = "duplicate".to_string();
    std::mem::swap(&mut duplicate.source, &mut duplicate.target);
    let CouplingEndpointIR::Surface { object, .. } = &mut duplicate.target else {
        panic!("expected surface target");
    };
    *object = "pl_alias".to_string();
    set_selectors(&mut duplicate, "bottom", "top");
    problem.couplings.push(duplicate);
    let error = resolve_fdm_multilayer_mtj_interfaces(&problem, &layers)
        .expect_err("reversed explicit and automatic selectors identify the same interface");
    assert!(
        error.reasons.iter().any(|r| r.contains("duplicate")),
        "{:?}",
        error.reasons
    );
}

#[test]
fn a03_fdm_selectors_fail_closed() {
    let layers = fdm_layers();
    for (src, dst) in [
        ("left", "auto_facing"),
        ("auto_facing", "front"),
        ("marker:Gamma_Ru", "marker:Gamma_Ru"),
        ("unknown", "auto_facing"),
        ("bottom", "bottom"),
        ("top", "top"),
    ] {
        let mut problem = super::tests::saf_two_layer_problem();
        set_selectors(&mut problem.couplings[0], src, dst);
        assert!(
            resolve_fdm_multilayer_mtj_interfaces(&problem, &layers).is_err(),
            "selectors {src}/{dst} must not silently resolve to facing caps"
        );
    }
    let mut problem = super::tests::saf_two_layer_problem();
    set_selectors(&mut problem.couplings[0], "top", "bottom");
    assert!(resolve_fdm_multilayer_mtj_interfaces(&problem, &layers).is_ok());
    let mut empty = layers;
    let count = empty[1].native_grid.iter().map(|&n| n as usize).product();
    empty[1].native_active_mask = Some(vec![false; count]);
    assert!(resolve_fdm_multilayer_mtj_interfaces(&problem, &empty).is_err());
}

#[test]
fn a03_fem_checks_both_marker_selectors_and_pair_assignment() {
    let problem = super::tests::fem_m21_v3_spacer_problem();
    let cert = problem
        .geometry_assets
        .as_ref()
        .unwrap()
        .fem_domain_mesh_asset
        .as_ref()
        .unwrap()
        .build_report
        .as_ref()
        .unwrap()
        .mixed_layer_topology_certificate_v3
        .as_ref()
        .unwrap();
    let resolve = |cert: &MixedLayerTopologyCertificateV3IR, a: &str, b: &str| {
        resolve_v3_pair_interface(cert, "pl", "rl", a, b, "a03").map(|(m, _)| m.marker_name.clone())
    };
    assert_eq!(
        resolve(cert, "marker:Gamma_Ru", "marker:Gamma_Ru").unwrap(),
        "Gamma_Ru"
    );
    assert!(resolve(cert, "marker:Gamma_Ru", "marker:Gamma_IrMn").is_err());
    assert!(resolve(cert, "marker:Gamma_IrMn", "auto_facing").is_err());
    assert!(resolve(cert, "left", "auto_facing").is_err());
    assert_eq!(resolve(cert, "top", "bottom").unwrap(), "Gamma_Ru");
    assert!(resolve(cert, "bottom", "top").is_err());
    assert!(resolve(cert, "top", "top").is_err());
    assert!(resolve_v3_pair_interface(cert, "rl", "pl", "bottom", "top", "a03").is_ok());
    let mut missing_contact = cert.clone();
    missing_contact.body_separation_pairs.clear();
    assert!(resolve(&missing_contact, "top", "bottom").is_err());
    let mut wrong_pair = cert.clone();
    wrong_pair.body_separation_pairs[0].interface_marker_name = Some("Gamma_other".to_string());
    assert!(resolve(&wrong_pair, "marker:Gamma_Ru", "auto_facing").is_err());
    let mut conformal = cert.clone();
    conformal.body_separation_pairs[0].contact_state = "touching_conformal".to_string();
    assert!(resolve(&conformal, "auto_facing", "auto_facing").is_err());
    let mut ambiguous = cert.clone();
    let mut extra = ambiguous
        .interface_marker_by_name("Gamma_Ru")
        .unwrap()
        .clone();
    extra.marker_name = "Gamma_other".to_string();
    ambiguous.interface_markers.push(extra);
    assert!(resolve(&ambiguous, "auto_facing", "auto_facing").is_err());
    let mut empty = cert.clone();
    let marker = empty
        .interface_markers
        .iter_mut()
        .find(|m| m.marker_name == "Gamma_Ru")
        .unwrap();
    marker.facet_pairs.clear();
    assert!(resolve(&empty, "marker:Gamma_Ru", "auto_facing").is_err());
}

#[test]
fn a02_fdm_reversing_one_coupling_preserves_the_resolved_interface() {
    let mut problem = super::tests::saf_two_layer_problem();
    let layers = fdm_layers();
    let original = resolve_fdm_multilayer_mtj_interfaces(&problem, &layers)
        .unwrap()
        .interlayer_couplings
        .remove(0);
    let coupling = &mut problem.couplings[0];
    std::mem::swap(&mut coupling.source, &mut coupling.target);
    set_selectors(coupling, "bottom", "top");
    let reversed = resolve_fdm_multilayer_mtj_interfaces(&problem, &layers)
        .unwrap()
        .interlayer_couplings
        .remove(0);
    assert_eq!(original, reversed);
}

#[test]
fn a02_fem_rejects_reversed_duplicate_marker() {
    let mut problem = super::tests::fem_m21_v3_spacer_problem();
    let mut duplicate = problem.couplings[0].clone();
    duplicate.coupling_id = "duplicate".to_string();
    std::mem::swap(&mut duplicate.source, &mut duplicate.target);
    set_selectors(&mut duplicate, "marker:Gamma_Ru", "marker:Gamma_Ru");
    problem.couplings.push(duplicate);
    let asset = problem
        .geometry_assets
        .as_ref()
        .unwrap()
        .fem_domain_mesh_asset
        .as_ref()
        .unwrap();
    let result = resolve_fem_mtj_interfaces(
        &problem,
        asset.mesh.as_ref().unwrap(),
        asset.build_report.as_ref(),
        &[],
        &BTreeMap::new(),
    );
    let err = result.expect_err("same FEM interface must not be coupled twice");
    assert!(
        err.reasons.iter().any(|r| r.contains("duplicate")),
        "{:?}",
        err.reasons
    );
}

#[test]
fn a07_shifted_square_overlap_and_mask_weights() {
    let mut layers = fdm_layers();
    for layer in &mut layers {
        layer.native_grid = [4, 5, 1];
        layer.native_cell_size = [5e-9, 4e-9, 1e-9];
        layer.native_origin = [0.0, 0.0, 0.0];
        layer.native_active_mask = None;
    }
    layers[1].native_origin = [5e-9, 0.0, 2e-9];
    layers[1].native_grid = [4, 10, 1];
    layers[1].native_cell_size[1] = 2e-9;
    let (_, _, areas) = resolve_z_facing_pair_cells(
        &layers[0],
        &layers[1],
        BoxFaceSelectorIR::Top,
        BoxFaceSelectorIR::Bottom,
    )
    .unwrap();
    assert!((areas.iter().sum::<f64>() - 300e-18).abs() < 1e-30);
    let mut mask = vec![true; 40];
    mask[0] = false;
    mask[1] = false;
    layers[1].native_active_mask = Some(mask);
    let (_, _, areas) = resolve_z_facing_pair_cells(
        &layers[0],
        &layers[1],
        BoxFaceSelectorIR::Top,
        BoxFaceSelectorIR::Bottom,
    )
    .unwrap();
    assert!((areas.iter().sum::<f64>() - 280e-18).abs() < 1e-30);
    layers[1].native_origin[0] = 100e-9;
    assert!(resolve_z_facing_pair_cells(
        &layers[0],
        &layers[1],
        BoxFaceSelectorIR::Top,
        BoxFaceSelectorIR::Bottom
    )
    .is_err());
}

fn physical_spacer() -> ProblemIR {
    use fullmag_ir::{GeometryEntryIR as G, IecBindingIR, IecSpacerIR};
    let mut p = super::tests::saf_two_layer_problem();
    p.physics_objects.push(
        serde_json::from_value(serde_json::json!({
            "schema_version": "physics_object.v1", "object_id": "physical_ru",
            "name": "Ru spacer", "type": "conductor", "geometry_id": "metal",
        }))
        .unwrap(),
    );
    p.geometry.entries.push(G::Translate {
        name: "metal".into(),
        by: [0., 0., 2.4125e-9],
        base: Box::new(G::Box {
            name: "layer".into(),
            size: [10e-9, 10e-9, 0.825e-9],
        }),
    });
    p.couplings[0].parameters = CouplingParametersIR::InterlayerExchange {
        j1: -0.5e-3,
        j2: Some(0.0),
        binding: Some(IecBindingIR {
            version: "constant_iec.v1".into(),
            requested_kind: "rkky".into(),
            spacer: Some(IecSpacerIR {
                object_id: "physical_ru".into(),
                material: "Ru".into(),
                thickness_m: Some(0.825e-9),
            }),
        }),
    };
    p
}

#[test]
fn b02_b03_resolved_volume_has_no_magnetic_layer_and_survives_reversal_and_translation() {
    let mut p = physical_spacer();
    for shift in [0., 41.3e-9] {
        let fullmag_ir::BackendPlanIR::FdmMultilayer(plan) = crate::plan(&p).unwrap().backend_plan
        else {
            panic!("expected multilayer FDM")
        };
        assert_eq!(plan.layers.len(), 2);
        let c = &plan.interlayer_couplings[0];
        let nm = c.spacer.as_ref().unwrap();
        assert_eq!(nm.object_id, "physical_ru");
        assert_eq!(nm.geometry_id, "metal");
        assert_eq!(nm.lower_object_id, "pl");
        assert_eq!(nm.upper_object_id, "rl");
        assert_eq!(nm.pair_count, c.face_areas_m2.len());
        assert_eq!(nm.prism_count, 0);
        assert!((nm.active_area_m2 - 1e-16).abs() < 1e-28);
        assert!((nm.thickness_m - 0.825e-9).abs() < 1e-22);
        assert!((nm.z_bounds_m[0] - shift - 2e-9).abs() < 1e-22);
        let c = &mut p.couplings[0];
        std::mem::swap(&mut c.source, &mut c.target);
        for entry in &mut p.geometry.entries {
            if let fullmag_ir::GeometryEntryIR::Translate { by, .. } = entry {
                by[2] += 41.3e-9;
            }
        }
    }
}

#[test]
fn b02_reject_bad_material_role_thickness_extent_and_intervening_fm() {
    use fullmag_ir::GeometryEntryIR as G;
    for case in 0..10 {
        let mut p = physical_spacer();
        let CouplingParametersIR::InterlayerExchange {
            binding: Some(binding),
            j2,
            ..
        } = &mut p.couplings[0].parameters
        else {
            unreachable!()
        };
        let nm = binding.spacer.as_mut().unwrap();
        let G::Translate { by, base, .. } = &mut p.geometry.entries[2] else {
            unreachable!()
        };
        let G::Box { size, .. } = base.as_mut() else {
            unreachable!()
        };
        match case {
            0 => nm.thickness_m = Some(0.8e-9),
            1 => nm.thickness_m = Some(0.),
            2 => nm.material = p.materials[0].name.clone(),
            3 => p.physics_objects[0].object_type = fullmag_ir::PhysicsObjectTypeIR::Geometry,
            4 => by[2] += 1e-10,
            5 => size[1] *= 0.5,
            6 => *j2 = Some(1e-6),
            7 => binding.version = "unknown".into(),
            8 => p.physics_objects.clear(),
            _ => {
                p.geometry.entries.push(G::Translate {
                    name: "blocking".into(),
                    by: [0., 0., 2.4e-9],
                    base: Box::new(G::Box {
                        name: "block".into(),
                        size: [5e-9, 5e-9, 0.2e-9],
                    }),
                });
                p.regions.push(fullmag_ir::RegionIR {
                    name: "blocking".into(),
                    geometry: "blocking".into(),
                });
                let mut m = p.magnets[0].clone();
                m.name = "blocker".into();
                m.object_id = Some("blocker".into());
                m.region = "blocking".into();
                p.magnets.push(m);
            }
        }
        let error = crate::iec_spacer::resolve(&p, &p.couplings[0], &[1e-16], None)
            .expect_err("invalid spacer");
        assert!(
            error.reasons[0].contains(&p.couplings[0].coupling_id),
            "case {case}: {error:?}"
        );
    }
}
