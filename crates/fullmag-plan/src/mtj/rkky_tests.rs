use super::*;
use fullmag_ir::CouplingParametersIR;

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
                thickness_map: None,
                object_id: "physical_ru".into(),
                material: "Ru".into(),
                thickness_m: Some(0.825e-9),
            }),
        }),
    };
    p
}

#[test]
fn fdm_rejects_connected_physical_spacer_only_when_tunnel_is_active() {
    let mut p = super::tests::mtj_m12_three_layer_problem();
    let mut metal = physical_spacer();
    p.couplings[0] = metal.couplings.remove(0);
    p.physics_objects.push(metal.physics_objects.pop().unwrap());
    p.geometry
        .entries
        .push(metal.geometry.entries.pop().unwrap());
    let err = crate::plan(&p).expect_err("the charge mesh would discard a conducting Ru layer");
    assert!(
        err.reasons.iter().any(|r| r.contains("metallic_ohmic")),
        "{err:?}"
    );
    let baseline = physical_spacer();
    assert!(crate::plan(&baseline).is_ok());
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

fn tabulated_ru() -> ProblemIR {
    let mut p = physical_spacer();
    p.couplings[0].parameters = serde_json::from_value(serde_json::json!({
        "kind": "interlayer_exchange_table",
        "binding": {"version":"table_iec.v1", "requested_kind":"interlayer_exchange",
            "spacer":{"object_id":"physical_ru", "material":"Ru"}},
        "law": {"version":"iec_table.v1","material":"Ru","stack":"synthetic FM/Ru/FM",
            "series_id":"C01","source":"synthetic","conditions":"numerical","temperature_k":300.,
            "interpolation":"linear","thickness_unit":"m","energy_unit":"J/m2",
            "thickness_uncertainty_m":0.01e-9,
            "points":[
                {"d_m":0.6e-9,"j1":-5e-4,"j2":-1e-4,"j1_error":1e-6,"j2_error":2e-6},
                {"d_m":0.8e-9,"j1":-2.5e-4,"j2":-2e-4,"j1_error":1e-6,"j2_error":2e-6},
                {"d_m":1e-9,"j1":2.5e-4,"j2":0.,"j1_error":1e-6,"j2_error":2e-6},
                {"d_m":1.2e-9,"j1":5e-4,"j2":2e-4,"j1_error":1e-6,"j2_error":2e-6}
            ]}
    }))
    .unwrap();
    p
}

fn table_law(p: &mut ProblemIR) -> &mut fullmag_ir::IecTableIR {
    let CouplingParametersIR::InterlayerExchangeTable { law, .. } = &mut p.couplings[0].parameters
    else {
        panic!("table required")
    };
    law
}

fn resolved_table(p: &ProblemIR) -> fullmag_ir::ResolvedIecTableIR {
    let fullmag_ir::BackendPlanIR::FdmMultilayer(plan) = crate::plan(p).unwrap().backend_plan
    else {
        panic!("expected multilayer FDM")
    };
    let c = &plan.interlayer_couplings[0];
    let t = c.spacer.as_ref().unwrap().table.as_ref().unwrap();
    assert_eq!(
        (t.j1_j_per_m2, t.j2_j_per_m2),
        (c.j1_j_per_m2, c.j2_j_per_m2)
    );
    t.clone()
}

#[test]
fn c01_table_knots_uncertainty_and_domain() {
    let mut p = tabulated_ru();
    let t = table_law(&mut p);
    for knot in &t.points {
        let v = t.resolve(knot.d_m).unwrap();
        assert_eq!((v.j1_j_per_m2, v.j2_j_per_m2), (knot.j1, knot.j2));
        assert_eq!(v.weights, [1., 0.]);
    }
    let v = t.resolve(0.9e-9).unwrap();
    assert!(v.j1_j_per_m2.abs() < 1e-18);
    assert!((v.j2_j_per_m2 + 1e-4).abs() < 1e-18);
    assert_eq!(v.j1_sign, "indeterminate");
    assert_eq!(v.j2_sign, "negative");
    let [a, b] = v.j1_bounds_j_per_m2.unwrap();
    assert!((a + 51e-6).abs() < 1e-18 && (b - 51e-6).abs() < 1e-18);
    assert_eq!(t.resolve(0.6e-9).unwrap().j1_sign, "unknown");
    for d in [0.5e-9, 1.3e-9, 1.200001e-9, f64::NAN, f64::INFINITY] {
        assert!(t.resolve(d).is_err());
    }
    t.thickness_uncertainty_m = Some(0.16e-9);
    let bounds = t.resolve(0.9e-9).unwrap().j2_bounds_j_per_m2.unwrap();
    assert!(
        (bounds[0] + 202e-6).abs() < 1e-18,
        "must include the interior knot"
    );
    t.points[1].j2_error = None;
    assert_eq!(t.resolve(0.9e-9).unwrap().j2_sign, "unknown");
}

#[test]
fn c02_identity_survives_reload_and_invalidates_on_any_change() {
    let original = tabulated_ru();
    let t = resolved_table(&original);
    assert_eq!(t.law_sha256.len(), 64);
    assert_eq!(t.bracket_m, [0.8e-9, 1e-9]);
    assert!((t.weights[1] - 0.125).abs() < 1e-13);
    // Subtracting the two translated faces gives 0.8249999999999995 nm.
    // Account for that roundoff on the slope, independently of the interpolator.
    let gap_error = (t.thickness_m - 0.825e-9).abs();
    assert!(gap_error <= 8. * f64::EPSILON * 4.125e-9);
    let arithmetic = 8. * f64::EPSILON * 2.5e-4;
    assert!((t.j1_j_per_m2 + 1.875e-4).abs() <= 2.5e6 * gap_error + arithmetic);
    assert!((t.j2_j_per_m2 + 1.75e-4).abs() <= 1e6 * gap_error + arithmetic);
    let saved = serde_json::to_vec(&original).unwrap();
    let restored: ProblemIR = serde_json::from_slice(&saved).unwrap();
    assert_eq!(resolved_table(&restored), t);
    for i in 0..6 {
        let mut p = restored.clone();
        let l = table_law(&mut p);
        match i {
            0 => l.points[0].j1 *= 2.,
            1 => l.series_id = "other".into(),
            2 => l.temperature_k = Some(310.),
            3 => l.points[1].j2 *= 0.5,
            4 => l.points[2].j1_error = Some(1e-4),
            _ => l.stack = "other FM/Ru/FM".into(),
        }
        let changed = resolved_table(&p);
        assert_ne!(t.law_sha256, changed.law_sha256);
        assert_eq!(t.j2_j_per_m2 == changed.j2_j_per_m2, i != 3);
    }
    assert_eq!(resolved_table(&original), t);
}

#[test]
fn c02_reject_bad_table_or_ambiguous_source() {
    let mut p = tabulated_ru();
    for i in 0..11 {
        let mut invalid = p.clone();
        let l = table_law(&mut invalid);
        match i {
            0 => l.material = "Ta".into(),
            1 => l.interpolation = "cubic".into(),
            2 => l.thickness_unit = "nm".into(),
            3 => l.energy_unit = "mJ/m2".into(),
            4 => l.points[0].d_m = l.points[1].d_m,
            5 => l.points[2].j2 = f64::NAN,
            6 => l.version = "iec_table.v2".into(),
            7 => l.points.truncate(2),
            8 => l.points[1].j1_error = Some(-1.),
            9 => l.points[1].d_m = f64::INFINITY,
            _ => l.conditions = " ".into(),
        }
        assert!(crate::plan(&invalid).is_err(), "case {i}");
    }
    let mut mixed = serde_json::to_value(&p.couplings[0].parameters).unwrap();
    mixed["j1"] = 0.0.into();
    assert!(serde_json::from_value::<CouplingParametersIR>(mixed).is_err());
    p.temperature = Some(310.);
    let e = crate::iec_spacer::resolve(&p, &p.couplings[0], &[1e-16], None).unwrap_err();
    assert!(e.reasons[0].contains("temperature"));
}

fn c03_map(p: &mut ProblemIR) -> &mut fullmag_ir::IecThicknessMapIR {
    let CouplingParametersIR::InterlayerExchangeTable { binding, .. } =
        &mut p.couplings[0].parameters
    else {
        panic!("table required")
    };
    binding
        .spacer
        .as_mut()
        .unwrap()
        .thickness_map
        .get_or_insert_with(|| fullmag_ir::IecThicknessMapIR {
            version: "ru_thickness_map.v1".into(),
            interpolation: "piecewise_constant".into(),
            x_m: vec![-5e-9, 0., 5e-9],
            y_m: vec![-5e-9, 0., 5e-9],
            values_m: vec![vec![0.6e-9, 0.8e-9], vec![1e-9, 1.2e-9]],
        })
}

fn c03_resolve(p: &ProblemIR) -> fullmag_ir::ResolvedFdmInterlayerCouplingIR {
    let fullmag_ir::BackendPlanIR::FdmMultilayer(plan) = crate::plan(p).unwrap().backend_plan
    else {
        panic!("expected multilayer FDM")
    };
    plan.interlayer_couplings.into_iter().next().unwrap()
}

#[test]
fn c03_yx_bins_edge_ownership_reload_reversal_and_identity() {
    let mut p = tabulated_ru();
    let map = c03_map(&mut p);
    for (x, y, d) in [
        (-5., -5., 0.6e-9),
        (0., -5., 0.8e-9),
        (-5., 0., 1e-9),
        (0., 0., 1.2e-9),
        (5., 5., 1.2e-9),
    ] {
        assert_eq!(map.thickness_at([x * 1e-9, y * 1e-9]), Some(d));
    }
    let c = c03_resolve(&p);
    let s = c.spacer.as_ref().unwrap();
    let summary = s.spatial.as_ref().unwrap();
    assert!(s.table.is_none());
    assert_eq!(summary.sampling, "fdm_overlap_center");
    assert_eq!(summary.sample_count, 4);
    assert_eq!(summary.shape_yx, [2, 2]);
    assert_eq!(summary.j1_range_j_per_m2, [-5e-4, 5e-4]);
    assert_eq!(summary.j2_range_j_per_m2, [-2e-4, 2e-4]);
    for (&id, sample) in c.lower_cell_ids.iter().zip(&c.local_samples) {
        let i = (id % 4) as usize;
        assert_eq!(sample.j1_j_per_m2, [-5e-4, -2.5e-4, 2.5e-4, 5e-4][i]);
        assert_eq!(sample.j2_j_per_m2, [-1e-4, -2e-4, 0., 2e-4][i]);
    }
    let mut q: ProblemIR = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
    let pair = &mut q.couplings[0];
    std::mem::swap(&mut pair.source, &mut pair.target);
    assert_eq!(c03_resolve(&q), c);
    c03_map(&mut q).values_m[1][0] = 0.8e-9;
    let changed = c03_resolve(&q).spacer.unwrap().spatial.unwrap();
    assert_ne!(summary.map_sha256, changed.map_sha256);
    assert_ne!(summary.samples_sha256, changed.samples_sha256);
    assert_eq!(summary.law_sha256, changed.law_sha256);
    table_law(&mut p).points[0].j2 = 4e-4;
    let law = c03_resolve(&p).spacer.unwrap().spatial.unwrap();
    assert_eq!(summary.map_sha256, law.map_sha256);
    assert_ne!(summary.law_sha256, law.law_sha256);
    assert_ne!(summary.samples_sha256, law.samples_sha256);
    let validate =
        |v: &[fullmag_ir::IecSampleIR]| fullmag_ir::validate_iec_samples(v, Some(s), 4, 1);
    assert!(validate(&c.local_samples).is_ok());
    assert!(validate(&c.local_samples[1..]).is_err());
    let mut bad = c.local_samples.clone();
    bad[0].j2_j_per_m2 = f64::NAN;
    assert!(validate(&bad).is_err());
}

#[test]
fn c03_bilinear_interpolates_d_before_j_even_across_a_knot() {
    let mut p = tabulated_ru();
    let m = c03_map(&mut p);
    m.interpolation = "bilinear".into();
    m.x_m.remove(1);
    m.y_m.remove(1);
    m.values_m = vec![vec![0.6e-9, 1.2e-9], vec![0.6e-9, 1.2e-9]];
    let c = c03_resolve(&p);
    for (&id, sample) in c.lower_cell_ids.iter().zip(&c.local_samples) {
        // X at 1/4 and 3/4. Interpolating endpoint J1 directly would give ±2.5e-4.
        let (d, j1, j2) = if id % 2 == 0 {
            (0.75e-9, -3.125e-4, -1.75e-4)
        } else {
            (1.05e-9, 3.125e-4, 0.5e-4)
        };
        assert!((sample.thickness_m - d).abs() < 1e-23);
        assert!((sample.j1_j_per_m2 - j1).abs() < 1e-17);
        assert!((sample.j2_j_per_m2 - j2).abs() < 1e-17);
    }
}

#[test]
fn c03_reject_invalid_ambiguous_or_incomplete_maps() {
    for case in 0..11 {
        let mut p = tabulated_ru();
        let m = c03_map(&mut p);
        match case {
            0 => m.version = "ru_thickness_map.v0".into(),
            1 => m.interpolation = "nearest".into(),
            2 => m.values_m[0].clear(),
            3 => m.x_m[1] = m.x_m[0],
            4 => m.y_m[1] = f64::NAN,
            5 => m.values_m[0][0] = f64::INFINITY,
            6 => m.values_m[1][1] = 1.21e-9,
            7 => m.x_m[0] = -4.9e-9, // all centres inside, but incomplete overlap
            8 => m.y_m[2] = 4.9e-9,
            9 => {
                let map = m.clone();
                p = physical_spacer();
                let CouplingParametersIR::InterlayerExchange {
                    binding: Some(b), ..
                } = &mut p.couplings[0].parameters
                else {
                    unreachable!()
                };
                b.spacer.as_mut().unwrap().thickness_map = Some(map);
            }
            _ => {
                m.x_m.push(6e-9);
                for row in &mut m.values_m {
                    row.push(0.5e-9);
                } // unused outside calibration
            }
        }
        assert!(
            crate::plan(&p).is_err(),
            "accepted malformed C03 map {case}"
        );
    }
}

#[test]
fn c03_shifted_masked_grid_uses_overlap_centres() {
    use crate::iec_spatial::{resolve_spatial, Interface};
    let mut p = tabulated_ru();
    let m = c03_map(&mut p);
    m.interpolation = "bilinear".into();
    m.x_m = vec![2e-9, 10e-9];
    m.y_m = vec![0., 4e-9];
    m.values_m = vec![vec![0.6e-9, 1e-9]; 2];
    let map = m.clone();
    let mut layers = fdm_layers();
    for (i, l) in layers.iter_mut().enumerate() {
        l.native_grid = [2, 1, 1];
        l.native_origin = [i as f64 * 2e-9, 0., i as f64 * 2e-9];
        l.native_cell_size = [5e-9, 4e-9, 1e-9];
        l.native_active_mask = None;
    }
    layers[1].native_active_mask = Some(vec![true, false]);
    let (a, b, areas) = resolve_z_facing_pair_cells(
        &layers[0],
        &layers[1],
        BoxFaceSelectorIR::Top,
        BoxFaceSelectorIR::Bottom,
    )
    .unwrap();
    let (meta, v) = resolve_spatial(
        table_law(&mut p),
        &map,
        Interface::Fdm {
            layers: [&layers[0], &layers[1]],
            ids: [&a, &b],
        },
    )
    .unwrap();
    assert_eq!(meta.sample_count, 2);
    // Upper active cell [2,7] nm intersects the lower cells at [2,5] and [5,7].
    for ((&i, s), area) in a.iter().zip(v).zip(areas) {
        let expected = if i == 0 {
            (0.675e-9, 12e-18)
        } else {
            (0.8e-9, 8e-18)
        };
        assert!((s.thickness_m - expected.0).abs() < 1e-23);
        assert!((area - expected.1).abs() < 1e-30);
    }
}

#[test]
fn c03_fem_integrates_xy_in_dunavant_order_and_checks_both_traces() {
    use crate::iec_spatial::{resolve_spatial, Interface};
    let mut mesh = super::tests::fem_m21_v3_spacer_problem()
        .geometry_assets
        .unwrap()
        .fem_domain_mesh_asset
        .unwrap()
        .mesh
        .unwrap();
    mesh.nodes = [0., 1e-9]
        .into_iter()
        .flat_map(|z| [[0., 0., z], [1e-9, 0., z], [0., 1e-9, z]])
        .collect();
    let mut p = tabulated_ru();
    let m = c03_map(&mut p);
    m.interpolation = "bilinear".into();
    m.x_m = vec![0., 1e-9];
    m.y_m = vec![0., 1e-9];
    // d = 0.8 + 0.1*x + 0.1*x*y in nm. The entire triangle lies on one law segment.
    m.values_m = vec![vec![0.8e-9, 0.9e-9], vec![0.8e-9, 1e-9]];
    let map = m.clone();
    let law = table_law(&mut p);
    let resolve = |mesh: &fullmag_ir::MeshIR, map: &fullmag_ir::IecThicknessMapIR| {
        resolve_spatial(
            law,
            map,
            Interface::Fem {
                mesh,
                minus: &[[0, 1, 2]],
                plus: &[[3, 4, 5]],
            },
        )
    };
    let (meta, v) = resolve(&mesh, &map).unwrap();
    assert_eq!(meta.sample_count, 6);
    assert_eq!(meta.sampling, "fem_dunavant6");
    assert!(v[1].thickness_m > v[2].thickness_m && v[2].thickness_m > v[0].thickness_m);
    assert!(v[3].thickness_m > v[5].thickness_m && v[5].thickness_m > v[4].thickness_m);
    // On the unit right triangle mean(x)=1/3 and mean(xy)=1/12.
    let mean = |f: fn(&fullmag_ir::IecSampleIR) -> f64| {
        v.iter()
            .enumerate()
            .map(|(i, s)| {
                f(s) * if i < 3 {
                    0.109951743655322
                } else {
                    0.223381589678011
                }
            })
            .sum::<f64>()
    };
    let u = (1. / 3. + 1. / 12.) / 2.;
    assert!((mean(|s| s.j1_j_per_m2) - (-2.5e-4 + 5e-4 * u)).abs() < 1e-17);
    assert!((mean(|s| s.j2_j_per_m2) - (-2e-4 + 2e-4 * u)).abs() < 1e-17);
    let mut clipped = map.clone();
    clipped.y_m[1] = 0.95e-9;
    assert!(resolve(&mesh, &clipped).is_err());
    // Contract one face along X to 80%. The midpoint has a 90% X scale.
    mesh.nodes[4][0] = 0.8e-9;
    let (_, tapered) = resolve(&mesh, &map).unwrap();
    for (a, b) in v.iter().zip(&tapered) {
        let expected = 0.8e-9 + 0.9 * (a.thickness_m - 0.8e-9);
        assert!((b.thickness_m - expected).abs() < 1e-23);
    }
    for i in 0..3 {
        mesh.nodes.swap(i, i + 3);
    }
    assert_eq!(resolve(&mesh, &map).unwrap().1, tapered);
    clipped = map.clone();
    clipped.x_m[1] = 0.95e-9; // Contains the midpoint triangle but not both traces.
    assert!(resolve(&mesh, &clipped).is_err());
    mesh.nodes[4][0] = f64::NAN;
    assert!(resolve(&mesh, &map).is_err());
}

#[test]
fn translated_table_edges_do_not_extrapolate() {
    use fullmag_ir::GeometryEntryIR as G;
    for z in [41.3e-9, 100e-9, 1e-6] {
        for d in [0.43e-9, 2.79e-9, 0.429e-9, 2.7901e-9] {
            let mut p = tabulated_ru();
            let CouplingParametersIR::InterlayerExchangeTable { binding, .. } =
                &mut p.couplings[0].parameters
            else {
                unreachable!()
            };
            binding.spacer.as_mut().unwrap().thickness_m = None;
            let G::Translate { by: lower, .. } = &mut p.geometry.entries[0] else {
                unreachable!()
            };
            lower[2] = z - 1e-9;
            let G::Translate { by: upper, .. } = &mut p.geometry.entries[1] else {
                unreachable!()
            };
            upper[2] = z + d + 1.3e-9;
            let G::Translate {
                by: metal, base, ..
            } = &mut p.geometry.entries[2]
            else {
                unreachable!()
            };
            metal[2] = z + d * 0.5;
            let G::Box { size, .. } = base.as_mut() else {
                unreachable!()
            };
            size[2] = d;
            let law = table_law(&mut p);
            for (point, knot) in law
                .points
                .iter_mut()
                .zip([0.43e-9, 0.9e-9, 1.5e-9, 2.79e-9])
            {
                point.d_m = knot;
            }
            let result = crate::iec_spacer::resolve(&p, &p.couplings[0], &[1e-16], None);
            if d == 0.43e-9 || d == 2.79e-9 {
                let t = result.unwrap().unwrap().table.unwrap();
                assert_eq!(t.thickness_m, d);
                assert_eq!(t.weights, [1., 0.]);
            } else {
                assert!(result.is_err(), "out-of-domain thickness {d:e} at {z:e}");
            }
        }
    }
}

#[test]
fn independent_abscissa_bounds_expose_a_possible_sign_change() {
    let law: fullmag_ir::IecTableIR = serde_json::from_str(include_str!(
        "../../../../docs/validation/rkky/ru-py-2007.json"
    ))
    .unwrap();
    let t = law.resolve(0.445e-9).unwrap();
    let [lo, hi] = t.j1_bounds_j_per_m2.unwrap();
    assert!((lo + 30.5e-6).abs() < 1e-18);
    assert!((hi - (216. + 1. / 6.) * 1e-6).abs() < 1e-18);
    assert_eq!(t.j1_sign, "indeterminate");
}

#[test]
fn uncertainty_clips_without_claiming_a_sign_outside_the_domain() {
    let mut p = tabulated_ru();
    let law = table_law(&mut p);
    let at_edge = law.resolve(0.6e-9).unwrap();
    assert!(at_edge.clipped_at_domain_boundary);
    assert_eq!(at_edge.j1_sign, "unknown");
    let [lo, hi] = at_edge.j1_bounds_j_per_m2.unwrap();
    assert!((lo + 501e-6).abs() < 1e-18);
    assert!((hi + 474e-6).abs() < 1e-18);
    let at_high = law.resolve(1.2e-9).unwrap();
    assert!(at_high.clipped_at_domain_boundary);
    assert_eq!(at_high.j2_sign, "unknown");
    law.points[1].j1_error = None;
    let (j1, j2, clipped) = law.uncertainty_bounds([0.6e-9, 1.2e-9]);
    assert!(clipped);
    assert!(j1.is_none());
    assert!(j2.is_some());
    law.thickness_uncertainty_m = None;
    assert_eq!(
        law.uncertainty_bounds([0.6e-9, 1.2e-9]),
        (None, None, false)
    );
}

#[test]
fn fdm_piecewise_overlap_averages_coefficients_and_publishes_envelope() {
    use crate::iec_spatial::{resolve_spatial, Interface};
    let mut p = tabulated_ru();
    let map = fullmag_ir::IecThicknessMapIR {
        version: "ru_thickness_map.v1".into(),
        interpolation: "piecewise_constant".into(),
        x_m: vec![0., 1e-9, 3e-9],
        y_m: vec![0., 1e-9],
        values_m: vec![vec![0.6e-9, 1e-9]],
    };
    let mut layers = fdm_layers();
    for layer in &mut layers {
        layer.native_grid = [1, 1, 1];
        layer.native_origin = [0.5e-9, 0., 0.];
        layer.native_cell_size = [1.5e-9, 1e-9, 1e-9];
        layer.native_active_mask = None;
    }
    let law = table_law(&mut p);
    let (meta, samples) = resolve_spatial(
        law,
        &map,
        Interface::Fdm {
            layers: [&layers[0], &layers[1]],
            ids: [&[0], &[0]],
        },
    )
    .unwrap();
    assert_eq!(meta.sampling, "fdm_overlap_area_weighted");
    assert_eq!(samples.len(), 1);
    let s = samples[0];
    assert!((s.thickness_m - (0.6e-9 / 3. + 2. * 1e-9 / 3.)).abs() < 1e-23);
    assert!(s.j1_j_per_m2.abs() < 1e-18);
    assert!((s.j2_j_per_m2 + 100e-6 / 3.).abs() < 1e-18);
    assert!((s.j1_j_per_m2 - law.sample(s.thickness_m).unwrap().j1_j_per_m2).abs() > 1e-5);
    assert_eq!(meta.j1_range_j_per_m2, [-5e-4, 2.5e-4]);
    assert!(meta.clipped_at_domain_boundary);
    assert!(meta.j1_bounds_j_per_m2.is_some());
    assert!(meta.j2_bounds_j_per_m2.unwrap()[0] < -2e-4);
    law.points[1].j1_error = None;
    let (meta, _) = resolve_spatial(
        law,
        &map,
        Interface::Fdm {
            layers: [&layers[0], &layers[1]],
            ids: [&[0], &[0]],
        },
    )
    .unwrap();
    assert!(meta.j1_bounds_j_per_m2.is_none());
    assert!(meta.j2_bounds_j_per_m2.is_some());
}
