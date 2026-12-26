//! Exercise the real MFEM basis and the same compact rows as the CPU driver.
use super::{frequency_response_input_descriptor, tests::minimal_frequency_response_plan};

fn one_tet() -> fullmag_ir::FemFrequencyResponsePlanIR {
    let mut p = minimal_frequency_response_plan();
    let h = 2.0e-8_f64;
    p.mesh.nodes = vec![[0.;3], [h,0.,0.], [0.,h,0.], [0.,0.,h]];
    p.mesh.set_tet4_cells(vec![[0,1,2,3]]);
    p.mesh.element_markers = vec![1];
    p.mesh.facets = fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![
        [0,2,1], [0,1,3], [0,3,2], [1,2,3],
    ]);
    p.mesh.boundary_markers = vec![1;4];
    p.fe_order = 2;
    p.equilibrium_magnetization = vec![[0.,0.,1.]; 10];
    p
}

#[test]
fn p2_accepted_response_requires_a_provided_state_even_with_all_coefficients() {
    let mut plan = one_tet();
    plan.equilibrium = fullmag_ir::EquilibriumSourceIR::Provided;
    assert!(plan.supports_accepted_equilibrium());
    plan.equilibrium = fullmag_ir::EquilibriumSourceIR::RelaxedInitialState;
    assert!(!plan.supports_accepted_equilibrium());
    let error = frequency_response_input_descriptor(&plan).unwrap_err();
    assert!(error.to_string().contains("P2 requires Provided"));
    plan.fe_order = 1;
    assert!(plan.supports_accepted_equilibrium());
}

#[test]
fn p2_rejects_vertex_only_equilibrium_gpu_and_nonuniform_exchange() {
    let mut p = one_tet();
    assert!(super::production_gpu_frequency_response_rejection_reason(&p).is_some());
    p.equilibrium_magnetization.truncate(4);
    assert!(frequency_response_input_descriptor(&p).is_err());
    assert!(super::production_cpu_frequency_response_rejection_reason(&p).is_some());
    let mut unsupported = one_tet();
    unsupported.material.a_field = Some(vec![1.0e-11; 4]);
    assert!(super::production_cpu_frequency_response_rejection_reason(&unsupported).is_some());
}

#[cfg(feature = "fem-gpu")]
fn mapped_two_tet() -> fullmag_ir::FemFrequencyResponsePlanIR {
    let mut plan = one_tet();
    let h = plan.mesh.nodes[1][0];
    plan.mesh.nodes.push([0., 0., -h]);
    plan.mesh.set_tet4_cells(vec![[0,1,2,3], [0,2,1,4]]);
    plan.mesh.element_markers = vec![1, 2];
    plan.mesh.facets = fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![
        [0,1,3], [0,3,2], [1,2,3], [0,2,4], [0,4,1], [2,1,4],
    ]);
    plan.mesh.boundary_markers = vec![1; 6];
    plan.mesh.quadratic_geometry = Some(fullmag_ir::QuadraticGeometryIR {
        edges: vec![[0,1],[0,2],[0,3],[0,4],[1,2],[1,3],[1,4],[2,3],[2,4]],
        points_m: vec![
            [0.5*h,0.,0.],[0.,0.5*h,0.],[0.,0.,0.5*h],[0.,0.,-0.5*h],
            [0.7*h,0.5*h,0.],[0.5*h,0.,0.5*h],[0.5*h,0.,-0.5*h],
            [0.,0.5*h,0.5*h],[0.,0.5*h,-0.5*h],
        ],
    });
    plan
}

#[cfg(feature = "fem-gpu")]
#[test]
fn mapped_rf_plan_feeds_exchange_poisson_observables_and_equilibrium_identity() {
    use fullmag_ir::{BackendPlanIR, FemFrequencyResponseDg0IR, FemRegionMaterialIR};
    let mut plan = mapped_two_tet();
    let h = plan.mesh.nodes[1][0];
    assert!(serde_json::to_value(&plan).unwrap().get("dg0_material").is_none());
    let mut regions = Vec::new();
    for (marker, ms, a) in [(1, 4e5, 7e-12), (2, 8e5, 22e-12)] {
        let mut material = plan.material.clone();
        material.name = format!("material-{marker}");
        material.saturation_magnetisation = ms;
        material.exchange_stiffness = a;
        regions.push(FemRegionMaterialIR {
            object_id: format!("body-{marker}"), element_marker: marker, material,
        });
    }
    plan.dg0_material = Some(FemFrequencyResponseDg0IR::bind(
        &plan.mesh, regions, plan.material.damping,
    ).unwrap());
    plan.enable_demag = true;
    plan.operator.include_demag = true;
    plan.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin);
    // This two-cell fixture exercises assembly. A complete airbox is tested
    // by the native contract, with a second marker inside the air domain.
    let mut plan: fullmag_ir::FemFrequencyResponsePlanIR =
        serde_json::from_slice(&serde_json::to_vec(&plan).unwrap()).unwrap();
    for (order, n) in [(1, 5), (2, 14)] {
        plan.fe_order = order;
        plan.equilibrium_magnetization = vec![[0., 0., 1.]; n];
        let op = super::build_native_production_cpu_payload(&plan).expect("mapped DG0 rows");
        let volumes = op.observable_node_volumes_m3.as_ref().unwrap();
        let moments = op.magnetic_moments_am2.as_ref().unwrap();
        let effective = op.observable_ms_field.as_ref().unwrap();
        let inv = op.exchange_inv_mu0_ms_volume.as_ref().unwrap();
        assert_eq!(moments.len(), n);
        assert!((op.field_norm_sq_a2_m.unwrap() / h.powi(3) - 0.4).abs() < 1e-13);
        assert!((moments.iter().sum::<f64>() / h.powi(3) - 2.4e5).abs() < 1e-7);
        let mut shared = 0;
        for i in 0..n {
            if (effective[i] - 6e5).abs() < 1e-7 { shared += 1; }
            assert!((effective[i] * volumes[i] / moments[i] - 1.).abs() < 1e-13);
            assert!((inv[i] * crate::MU0 * moments[i] - 1.).abs() < 1e-13);
        }
        assert_eq!(shared, if order == 1 { 3 } else { 6 });
        // The scalar-template path cannot be used for a DG0 solve.
        assert!(super::open_p2::assemble(&plan, &(0..n).collect::<Vec<_>>()).is_none());
        assert!(super::build_native_production_payload(&plan).is_none());
        let demag = super::frequency_response_demag_backend_plan_for_lane(&plan, false).unwrap();
        assert_eq!(demag.ms_element_field.as_deref().unwrap(), &[4e5, 8e5]);
        assert_eq!(demag.a_element_field.as_deref().unwrap(), &[7e-12, 22e-12]);
        assert_eq!(demag.mesh, plan.mesh);
        assert!(demag.material.ms_field.is_none() && demag.material.a_field.is_none());
        assert_eq!(demag.region_materials, plan.dg0_material.as_ref().unwrap().regions);
        let mut source = serde_json::json!({});
        let mut target = serde_json::json!({});
        crate::artifacts::bind_mapped_dg0_layout(
            &BackendPlanIR::Fem(demag.clone()), &mut source,
        ).unwrap();
        crate::artifacts::bind_mapped_dg0_layout(
            &BackendPlanIR::FemFrequencyResponse(plan.clone()), &mut target,
        ).unwrap();
        assert_eq!(source, target);
        assert!(target.get("mapped_dg0_equilibrium").is_some());
        assert_eq!(crate::dispatch::normalized_runtime_element_markers(&demag).unwrap(),
                   plan.mesh.element_markers);
        let mut stale = demag.clone();
        stale.mesh.element_markers.swap(0, 1);
        assert!(crate::dispatch::normalized_runtime_element_markers(&stale).is_err());
        let mut changed = demag.clone();
        changed.external_field = Some([0., 0., 123.]);
        let mut changed_layout = serde_json::json!({});
        crate::artifacts::bind_mapped_dg0_layout(
            &BackendPlanIR::Fem(changed), &mut changed_layout,
        ).unwrap();
        assert_ne!(changed_layout, target);
        let mut changed = demag.clone();
        changed.mesh.quadratic_geometry.as_mut().unwrap().points_m[0][0] += 1e-14;
        let mut changed_layout = serde_json::json!({});
        crate::artifacts::bind_mapped_dg0_layout(
            &BackendPlanIR::Fem(changed), &mut changed_layout,
        ).unwrap();
        assert_ne!(changed_layout, target);

        let mut stale = demag;
        stale.ms_element_field.as_mut().unwrap().swap(0, 1);
        assert!(crate::artifacts::bind_mapped_dg0_layout(
            &BackendPlanIR::Fem(stale), &mut source,
        ).is_err());
        assert!(super::validate_mapped_response_scope(&plan, Some(false)).unwrap_err()
            .message.contains("qualified two-material equilibrium"));
        let mut stale = plan.clone();
        stale.dg0_material.as_mut().unwrap().regions[1].material.exchange_stiffness *= 2.;
        assert!(super::build_native_production_cpu_payload(&stale).is_none());
        assert!(super::frequency_response_demag_backend_plan_for_lane(&stale, false).is_err());
        assert!(super::frequency_response_demag_backend_plan_for_lane(&plan, true).is_err());
    }
}

#[cfg(feature = "fem-gpu")]
#[test]
fn mapped_rf_v3_binds_dg0_to_cell_order_and_separates_volume_from_moment() {
    use super::open_p2::{assemble, native::assemble_dg0};
    let mut plan = mapped_two_tet();
    let topology = plan.mesh.mixed_topology_fingerprint_v3().unwrap();
    let h = plan.mesh.nodes[1][0];
    let a = [7e-12, 22e-12];
    let ms = [4e5, 8e5];
    let p2 = crate::native_fem::p2_magnetization_space(&plan.mesh).unwrap();
    for order in [1, 2] {
        plan.fe_order = order;
        let n = if order == 1 { 5 } else { 14 };
        let ids: Vec<_> = (0..n).collect();
        plan.equilibrium_magnetization = vec![[0., 0., 1.]; n];
        let dg = assemble_dg0(&plan, &ids, &topology, &a, &ms).unwrap();
        assert_eq!(dg.volumes_m3.len(), n);
        assert_eq!(dg.moments_am2.len(), n);
        assert!((dg.volumes_m3.iter().sum::<f64>() / h.powi(3) - 0.4).abs() < 1e-13);
        assert!((dg.moments_am2.iter().sum::<f64>() / h.powi(3) / 2.4e5 - 1.).abs() < 1e-13);

        let mut u: Vec<f64> = plan.mesh.nodes.iter().map(|p| p[2] / h).collect();
        if order == 2 {
            u.resize(n, 0.);
            let cells = plan.mesh.require_tet4_elements().unwrap();
            for (tet, dofs) in cells.iter().zip(&p2.edge_dofs) {
                for ((i, j), &id) in fullmag_ir::MeshIR::TET4_EDGE_VERTICES.into_iter().zip(dofs) {
                    u[id as usize] = 0.5 * (u[tet[i] as usize] + u[tet[j] as usize]);
                }
            }
        }
        let energy: f64 = dg.edges.iter().map(|edge| {
            -edge.stiffness * (u[edge.node_i as usize] - u[edge.node_j as usize]).powi(2)
        }).sum();
        assert!((energy / (h * (a[0] + a[1])) - 0.2).abs() < 1e-11);
        assert_eq!(u.iter().filter(|&&value| value == 0.).count(), if order == 1 { 3 } else { 6 });
        for (i, &height) in u.iter().enumerate() {
            let expected = if height > 0. { ms[0] } else if height < 0. { ms[1] } else { 6e5 };
            assert!((dg.moments_am2[i] / (expected * dg.volumes_m3[i]) - 1.).abs() < 2e-13);
            let scale = 2. / (4e-7 * std::f64::consts::PI * dg.moments_am2[i]);
            assert!((dg.rows.exchange_row_scale[i] / scale - 1.).abs() < 1e-14);
        }

        // V and S are independent of Ms. Compare against the actual legacy path
        // in the uniform limit rather than reconstructing v2 in the test.
        let changed = assemble_dg0(&plan, &ids, &topology, &a, &[ms[0]; 2]).unwrap();
        assert_eq!(changed.volumes_m3, dg.volumes_m3);
        assert_ne!(changed.moments_am2, dg.moments_am2);
        assert_eq!(changed.edges.len(), dg.edges.len());
        for (left, right) in changed.edges.iter().zip(&dg.edges) {
            assert_eq!(left.stiffness, right.stiffness);
        }
        let a0 = plan.material.exchange_stiffness;
        let ms0 = plan.material.saturation_magnetisation;
        let uniform = assemble_dg0(&plan, &ids, &topology, &[a0; 2], &[ms0; 2]).unwrap();
        let (edges, rows, volumes) = assemble(&plan, &ids).unwrap();
        assert_eq!(volumes, uniform.volumes_m3);
        for (v2, v3) in rows.exchange_row_scale.iter().zip(&uniform.rows.exchange_row_scale) {
            assert!((v2 / v3 - 1.).abs() < 1e-13);
        }
        let mut delta = vec![0.; n*n];
        for (entries, sign) in [(&edges, 1.), (&uniform.edges, -1.)] {
            for edge in entries {
                delta[n * edge.node_i as usize + edge.node_j as usize] += sign * edge.stiffness;
            }
        }
        assert!(delta.iter().all(|d| (d / (a0*h)).abs() < 1e-11));
    }
}

#[cfg(feature = "fem-gpu")]
#[test]
fn mapped_rf_v3_rejects_stale_geometry_missing_cells_and_nonpositive_moments() {
    use super::open_p2::native::assemble_dg0;
    let mut plan = mapped_two_tet();
    let topology = plan.mesh.mixed_topology_fingerprint_v3().unwrap();
    let a = [7e-12, 22e-12];
    let ms = [4e5, 8e5];
    plan.fe_order = 1;
    plan.equilibrium_magnetization = vec![[0., 0., 1.]; 5];
    let ids = [0, 1, 2, 3, 4];
    assert!(assemble_dg0(&plan, &ids, &topology, &a[..1], &ms).is_err());
    assert!(assemble_dg0(&plan, &ids, &topology, &a, &ms[..1]).is_err());
    assert!(assemble_dg0(&plan, &ids, &topology, &a, &[ms[0], 0.]).is_err());
    assert!(assemble_dg0(&plan, &ids, &topology, &[a[0], f64::NAN], &ms).is_err());
    assert!(assemble_dg0(&plan, &ids, &topology, &a, &[ms[0], f64::MIN_POSITIVE]).is_err());
    assert!(assemble_dg0(&plan, &ids[..4], &topology, &a, &ms).is_err());
    plan.mesh.element_markers.swap(0, 1);
    assert!(assemble_dg0(&plan, &ids, &topology, &a, &ms).is_err());
    plan.mesh.element_markers.swap(0, 1);
    plan.mesh.quadratic_geometry.as_mut().unwrap().points_m[4][0] *= 0.99;
    assert!(assemble_dg0(&plan, &ids, &topology, &a, &ms).is_err());
}

#[cfg(feature = "fem-gpu")]
#[test]
fn mapped_rf_excludes_conductor_cells_from_mass_and_drive() {
    use fullmag_ir::{FemMeshPartIR, FemMeshPartRole, FemMeshPartSelector as Selector};
    let mut plan = mapped_two_tet();
    let h = plan.mesh.nodes[1][0];
    plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
    let part = |name: &str, role, marker| FemMeshPartIR {
        id: name.into(),
        label: name.into(),
        role,
        object_id: Some(name.into()),
        geometry_id: None,
        material_id: None,
        element_selector: Selector::ElementMarkerSet { markers: vec![marker] },
        boundary_face_selector: Selector::BoundaryFaceRange { start: 0, count: 0 },
        node_selector: Selector::NodeRange { start: 0, count: 0 },
        boundary_face_indices: vec![],
        node_indices: vec![],
        facet_global_ordinals: vec![],
        bounds_min: None,
        bounds_max: None,
        parent_id: None,
    };
    plan.mesh_parts = vec![
        part("magnet", FemMeshPartRole::MagneticObject, 1),
        part("spacer", FemMeshPartRole::Conductor, 2),
    ];
    let p2 = crate::native_fem::p2_magnetization_space(&plan.mesh).unwrap();
    for order in [1,2] {
        plan.fe_order = order;
        let n = if order == 1 { 5 } else { 14 };
        let mut state = vec![[0.;3]; n];
        state[..4].fill([0.,0.,1.]);
        if order == 2 {
            for id in p2.edge_dofs[0] {
                state[id as usize] = [0.,0.,1.];
            }
        }
        plan.equilibrium_magnetization = state;

        // A form can be assembled on a subset without admitting that model
        // for an actual driven solve. Check the narrower execution contract.
        let mut open = plan.clone();
        open.mesh.element_markers[1] = 0;
        open.mesh_parts.clear();
        open.enable_demag = true;
        open.operator.include_demag = true;
        open.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin);
        super::validate_mapped_response_scope(&open, Some(false)).unwrap();
        assert!(super::validate_mapped_response_scope(&open, Some(true)).is_err());
        let demag = super::frequency_response_demag_backend_plan_for_lane(&open, false).unwrap();
        assert_eq!(demag.fe_order, order);
        assert!(demag.gpu_device_index.is_none());
        assert_eq!(demag.use_consistent_mass, Some(false));
        assert_eq!(demag.mesh.quadratic_geometry, plan.mesh.quadratic_geometry);
        assert!(super::frequency_response_demag_backend_plan_for_lane(&open, true).is_err());
        open.requested_device = fullmag_ir::ExecutionDevice::Auto;
        assert!(super::validate_mapped_response_scope(&open, Some(false)).is_err());
        open.requested_device = fullmag_ir::ExecutionDevice::Cpu;
        open.equilibrium_magnetization.pop();
        assert!(super::validate_mapped_response_scope(&open, None).is_err());
        assert!(super::validate_mapped_response_scope(&plan, None).is_err());

        let op = super::build_native_production_cpu_payload(&plan).expect("mapped magnetic subset");
        let volumes = op.observable_node_volumes_m3.as_ref().unwrap();
        assert_eq!(volumes.len(), if order == 1 { 4 } else { 10 });
        let topology = plan.mesh.mixed_topology_fingerprint_v3().unwrap();
        let magnetic: Vec<_> = plan.magnetic_response_nodes().collect();
        let partial = super::open_p2::native::assemble_dg0(
            &plan, &magnetic, &topology, &[7e-12, 0.], &[4e5, 0.],
        ).unwrap();
        assert_eq!(&partial.volumes_m3, volumes);
        assert!(super::open_p2::native::assemble_dg0(
            &plan, &magnetic, &topology, &[7e-12, 22e-12], &[4e5, 8e5],
        ).is_err());
        assert!((volumes.iter().sum::<f64>() / h.powi(3) - 0.2).abs() < 1e-13);
        assert!((op.field_norm_sq_a2_m.unwrap() / (h.powi(3)*op.drive_norm.powi(2)) - 0.2).abs() < 1e-13);
        let check = super::frequency_response_input_preflight_diagnostics(&plan)
            .expect("preflight and assembly must agree about the conductor");
        assert_eq!(check["magnetic_node_count"], volumes.len());
        let demag = super::frequency_response_demag_backend_plan_for_lane(&plan, false).unwrap();
        assert_eq!(demag.mesh.element_markers, [1, 0]);
        assert_eq!(demag.mesh.quadratic_geometry, plan.mesh.quadratic_geometry);
        assert_eq!(plan.mesh.element_markers, [1, 2]);
        let mut invalid = plan.clone();
        invalid.mesh_parts[0].element_selector = Selector::ElementRange { start: 1, count: 4 };
        assert!(super::build_native_production_cpu_payload(&invalid).is_none());
        assert!(super::frequency_response_demag_backend_plan_for_lane(&invalid, false).is_err());
    }
}

#[cfg(feature = "fem-gpu")]
#[test]
fn curved_rf_p1_and_p2_preserve_native_weights() {
    for order in [1, 2] {
        let mut p = one_tet();
        let h = p.mesh.nodes[1][0];
        let h3 = h.powi(3);
        // F(x,y,z) = h (x(1+0.8y), y, z). The only displaced point is on edge 12.
        p.mesh.quadratic_geometry = Some(fullmag_ir::QuadraticGeometryIR {
            edges: vec![[0, 1], [0, 2], [0, 3], [1, 2], [1, 3], [2, 3]],
            points_m: vec![
                [0.5*h, 0., 0.], [0., 0.5*h, 0.], [0., 0., 0.5*h],
                [0.7*h, 0.5*h, 0.], [0.5*h, 0., 0.5*h], [0., 0.5*h, 0.5*h],
            ],
        });
        p.fe_order = order;
        let n = if order == 2 { 10 } else { 4 };
        p.equilibrium_magnetization.truncate(n);
        let op = super::build_native_production_cpu_payload(&p).expect("curved CPU rows");
        let volumes = op.observable_node_volumes_m3.as_ref().unwrap();
        let scales = &op.p1_cpu_rows.as_ref().unwrap().exchange_row_scale;
        assert_eq!((volumes.len(), scales.len()), (n, n));
        assert!((volumes.iter().sum::<f64>() / h3 - 0.2).abs() < 1e-13);
        let mut linear = vec![0.; n];
        linear[1] = 1.;
        let mut exponent_y = vec![0; n];
        exponent_y[2] = order;
        if order == 2 {
            let space = crate::native_fem::p2_magnetization_space(&p.mesh).unwrap();
            for (edge, vertices) in space.edge_vertices.iter().enumerate() {
                if vertices.contains(&1) {
                    linear[4 + edge] = 0.5;
                }
                if vertices.contains(&2) {
                    exponent_y[4 + edge] = 1;
                }
            }
        }
        let ms = p.material.saturation_magnetisation;
        for i in 0..n {
            let reference = (1. + 0.8 * f64::from(1 + exponent_y[i]) / f64::from(order + 4))
                / (6. * n as f64);
            assert!((volumes[i] / h3 - reference).abs() < 1e-13, "P{order} DOF {i}");
            let scale = 2. / (4.0e-7 * std::f64::consts::PI * ms * volumes[i]);
            assert_eq!(scales[i], scale);
        }
        let energy: f64 = op.exchange_edges.iter().map(|edge| {
            let d: f64 = linear[edge.node_i as usize] - linear[edge.node_j as usize];
            -edge.stiffness * d * d
        }).sum();
        let normalized = energy / (p.material.exchange_stiffness * h);
        assert!((normalized - 0.150_540_699_735_299_16).abs() < 1e-9);
        assert!(super::production_gpu_frequency_response_rejection_reason(&p).is_some());
        assert!(super::build_native_production_payload(&p).is_none());
        let mut invalid = p.clone();
        invalid.equilibrium_magnetization.pop();
        assert!(super::production_cpu_frequency_response_rejection_reason(&invalid).is_some());
        invalid = p.clone();
        invalid.material.a_field = Some(vec![1e-11; n]);
        assert!(super::build_native_production_cpu_payload(&invalid).is_none());
        invalid = p.clone();
        invalid.mesh.quadratic_geometry.as_mut().unwrap().points_m.pop();
        assert!(super::build_native_production_cpu_payload(&invalid).is_none());
    }
}

#[cfg(feature = "fem-gpu")]
#[test]
fn p2_rf_exchange_integrates_quadratic_mode_and_preserves_uniform_response() {
    let p = one_tet();
    let h = p.mesh.nodes[1][0];
    let desc = frequency_response_input_descriptor(&p).expect("ten active coefficients");
    assert_eq!((desc.full_node_count, desc.native_node_count), (10, 10));
    assert_eq!(desc.magnetic_node_indices, (0..10).collect::<Vec<_>>());
    let op = super::build_native_production_cpu_payload(&p).expect("P2 CPU rows");
    let rows = op.p1_cpu_rows.as_ref().unwrap();
    let ms = p.material.saturation_magnetisation;
    let a = p.material.exchange_stiffness;
    let volume = h.powi(3)/6.;
    for &s in &rows.exchange_row_scale {
        let w = 2. / (s * ms * 4.0e-7 * std::f64::consts::PI);
        assert!((w/(volume/10.)-1.).abs() < 1.0e-11);
    }
    let energy = |c: &[f64;10]| op.exchange_edges.iter().map(|edge| {
        assert!(edge.node_i < edge.node_j);
        -edge.stiffness * (c[edge.node_i as usize]-c[edge.node_j as usize]).powi(2)
    }).sum::<f64>();
    assert_eq!(energy(&[1.;10]), 0.);
    // The vertex at x=h alone represents (x/h)^2, whose gradient norm
    // squared integrates to 4 V / (10 h^2). An edge-only field must also
    // have nonzero exchange energy, including all six edge coefficients.
    let mut c = [0.;10];
    c[1] = 1.;
    let expected = 0.4 * a * volume / h.powi(2);
    assert!((energy(&c)/expected-1.).abs() < 1.0e-11);
    for edge in 4..10 {
        let mut v = [0.;10];
        v[edge] = 1.;
        assert!(energy(&v) > 0.);
    }
    assert_eq!(op.internal_longitudinal_field(None).unwrap(), vec![0.;10]);
    assert_eq!(op.drive_tangent_real.len(), 20);
    assert!(op.drive_tangent_real.chunks_exact(2).all(|x| x == &op.drive_tangent_real[..2]));
    let mut invalid = p.clone();
    invalid.equilibrium_magnetization[5] = [0.;3];
    assert!(frequency_response_input_descriptor(&invalid).is_err());
    assert!(super::build_native_production_cpu_payload(&invalid).is_none());
}

#[cfg(feature = "fem-gpu")]
#[test]
fn p2_rf_exchange_native_p1_and_p2_follow_the_complex_uniform_mode() {
    use num_complex::Complex64 as C;
    // With free exchange and no demag the uniform vector is an eigenfunction
    // of both discretizations. Include nonzero exchange to exercise all rows.
    for order in [1, 2] {
        let mut p = one_tet();
        p.fe_order = order;
        let n = if order == 2 { 10 } else { 4 };
        p.equilibrium_magnetization.truncate(n);
        let h0 = 8.0e4;
        let hx = 10.0;
        p.external_field = Some([0., 0., h0]);
        p.excitation.field_au_per_m = [hx, 0., 0.];
        let omega0 = p.gyromagnetic_ratio * h0;
        let resonance = omega0 / std::f64::consts::TAU;
        p.frequencies_hz.values_hz = vec![resonance * 0.5, resonance, resonance * 1.3];
        p.solver_policy = Some(fullmag_ir::FrequencyResponseSolverPolicyIR {
            method: None, preconditioner: None, rtol: Some(1.0e-9),
            max_iterations: Some(128), restart_iterations: Some(16),
        });
        let root = tempfile::tempdir().unwrap();
        let run = super::try_execute_fem_frequency_response_native_production_cpu(
            &p, None, Some(false), root.path(), None, &mut None, &None,
        ).expect("native production solve must succeed");
        assert_eq!(run.result.status, crate::types::RunStatus::Completed);
        assert_eq!(
            run.provenance.execution_engine,
            "native_fem.frequency_domain.production_cpu",
        );
        for (index, frequency) in p.frequencies_hz.values_hz.iter().enumerate() {
            let path = root.path().join(format!(
                "response/frequency_points/frequency_{index:04}.json"
            ));
            let point: serde_json::Value =
                serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            let residual = point["relative_residual_l2_norm"].as_f64().unwrap();
            assert!((0.0..=1.0e-9).contains(&residual), "P{order} residual {residual}");
            let omega = frequency * std::f64::consts::TAU;
            let a = C::new(omega0, p.material.damping * omega);
            let factor = (p.gyromagnetic_ratio * hx) / (a * a - omega * omega);
            let expected = [a * factor, C::new(0., -omega) * factor, C::new(0., 0.)];
            if index == 1 {
                assert!(expected[0].im < 0.);
            }
            let chi = &point["susceptibility_tensor"][0];
            let chi = C::new(chi[0].as_f64().unwrap(), chi[1].as_f64().unwrap());
            let target = expected[0] * p.material.saturation_magnetisation / hx;
            assert!((chi - target).norm() <= 2.0e-7 * target.norm());
            assert_eq!(point["susceptibility_tensor_provenance"]["volume_weighted"], true);
            assert_eq!(point["absorbed_power_density_provenance"]["units"], "W/m^3");
            let power = point["absorbed_power_density"].as_f64().unwrap();
            let expected_power = -0.5 * (4.0e-7 * std::f64::consts::PI) * omega * hx * hx * target.im;
            assert!(power > 0.0 && (power / expected_power - 1.).abs() < 5.0e-6);
            let raw = std::fs::read(root.path().join(format!(
                "response/field_payloads.zarr/frequency_{index:04}/vector_xyz_complex/0.0.0"
            ))).unwrap();
            assert_eq!(raw.len(), n * 3 * 16);
            for (j, bytes) in raw.chunks_exact(16).enumerate() {
                let read = |b: &[u8]| f64::from_le_bytes(b.try_into().unwrap());
                let actual = C::new(read(&bytes[..8]), read(&bytes[8..]));
                let target = expected[j % 3];
                assert!((actual - target).norm() <= 2.0e-7 * expected[0].norm(),
                    "P{order}, frequency {index}, component {j}: {actual:?} vs {target:?}");
            }
        }
    }
}
