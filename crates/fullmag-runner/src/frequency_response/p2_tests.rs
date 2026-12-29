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
        let mut demag = super::frequency_response_demag_backend_plan_for_lane(&plan, false).unwrap();
        assert!(crate::artifacts::bind_mapped_equilibrium_layout(
            &BackendPlanIR::Fem(demag.clone()), &mut serde_json::json!({}),
        ).is_err());
        demag.relaxation = Some(dg0_pg_bb_control());
        assert_eq!(demag.ms_element_field.as_deref().unwrap(), &[4e5, 8e5]);
        assert_eq!(demag.a_element_field.as_deref().unwrap(), &[7e-12, 22e-12]);
        assert_eq!(demag.mesh, plan.mesh);
        assert!(demag.material.ms_field.is_none() && demag.material.a_field.is_none());
        assert_eq!(demag.region_materials, plan.dg0_material.as_ref().unwrap().regions);
        let mut source = serde_json::json!({});
        let mut target = serde_json::json!({});
        crate::artifacts::bind_mapped_equilibrium_layout(
            &BackendPlanIR::Fem(demag.clone()), &mut source,
        ).unwrap();
        crate::artifacts::bind_mapped_equilibrium_layout(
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
        crate::artifacts::bind_mapped_equilibrium_layout(
            &BackendPlanIR::Fem(changed), &mut changed_layout,
        ).unwrap();
        assert_ne!(changed_layout, target);
        let mut changed = demag.clone();
        changed.mesh.quadratic_geometry.as_mut().unwrap().points_m[0][0] += 1e-14;
        let mut changed_layout = serde_json::json!({});
        crate::artifacts::bind_mapped_equilibrium_layout(
            &BackendPlanIR::Fem(changed), &mut changed_layout,
        ).unwrap();
        assert_ne!(changed_layout, target);

        let mut stale = demag;
        stale.ms_element_field.as_mut().unwrap().swap(0, 1);
        assert!(crate::artifacts::bind_mapped_equilibrium_layout(
            &BackendPlanIR::Fem(stale), &mut source,
        ).is_err());
        assert!(super::validate_mapped_response_scope(&plan, Some(false)).unwrap_err()
            .message.contains("shared airbox"));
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
        assert!(super::validate_mapped_response_scope(&open, Some(false)).is_err());
        open.mapped_uniform_handoff_sha256 = Some(super::mapped_uniform_handoff_sha256(&open).unwrap());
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
            preconditioner_workspace_bytes: None,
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

#[cfg(feature = "fem-native")]
fn dg0_pg_bb_control() -> fullmag_ir::RelaxationControlIR {
    fullmag_ir::RelaxationControlIR {
        algorithm: fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
        stop: fullmag_ir::RelaxStopIR {
            torque_tolerance_apm: Some(1.0e-3),
            energy_tolerance_j: None,
            max_steps: Some(512),
            max_relaxation_time_s: None,
        },
    }
}

#[cfg(feature = "fem-native")]
struct Dg0Reference {
    target: fullmag_ir::ExecutionPlanIR,
    source_layout: serde_json::Value,
    m0: Vec<[f64; 3]>,
    expected_by_full_index: Vec<[[f64; 2]; 3]>,
    chi: [f64; 2],
    power: f64,
}

// Same 13-cell geometry as curved_cpu_admission_contract. An independent
// dense assembly with 14-point Duffy rules solved tangent Newton followed
// by the 10x10 / 28x28 complex Gilbert system at 14.26 GHz, phase 0.37.
// Rows are physical vertices 3..7 then 34,35,37,45,46,47,56,57,67.
#[cfg(feature = "fem-native")]
fn dg0_reference(order: u32) -> Dg0Reference {
    use fullmag_ir::{BackendPlanIR, FemFacetRoleIR, FemFrequencyResponseDg0IR, FemRegionMaterialIR};
    let (reference, chi, power) = match order {
        1 => (
            vec![
                ([6.82323293047316870e-01, 7.25415507656904879e-01, -9.05939568400698919e-02], [[2.12222214515185390e-06, -1.62770555620413741e-06], [-1.51649469504754727e-06, 1.86007640508543857e-06], [3.84079518907969643e-06, 2.63490924539772426e-06]]),
                ([6.82418301189526399e-01, 7.25526042845675123e-01, -8.89787803596828464e-02], [[2.12597864337882975e-06, -1.64490202715028775e-06], [-1.52891284840752630e-06, 1.86948331573747261e-06], [3.83845051638321151e-06, 2.62812756363506339e-06]]),
                ([6.82564147228093110e-01, 7.25377108446859320e-01, -8.90743254819221508e-02], [[2.12627788958328385e-06, -1.64423760436284954e-06], [-1.52946860299494942e-06, 1.86986677122971061e-06], [3.83813786882972497e-06, 2.62770346187672909e-06]]),
                ([6.82535173027350006e-01, 7.25372611539989665e-01, -8.93325920825132763e-02], [[2.12616229006840709e-06, -1.64345077484954140e-06], [-1.52785390719529234e-06, 1.87016981910128354e-06], [3.83865686451256716e-06, 2.62901815850115399e-06]]),
                ([6.82419049991552673e-01, 7.25452636733872391e-01, -8.95695934148363071e-02], [[2.12591692684676405e-06, -1.64067183698384119e-06], [-1.52580277003139227e-06, 1.86806231450351730e-06], [3.83912166857789548e-06, 2.62996633473977134e-06]]),
            ],
            [1.98194269963513348e+00, -3.29750671541366933e-02],
            3.81020301802962513e+03,
        ),
        2 => (
            vec![
                ([6.86322300290183041e-01, 7.22168088332220237e-01, -8.62261695715319798e-02], [[2.06046076196434349e-06, -1.59086683657392376e-06], [-1.50125865380097529e-06, 1.82487885381514209e-06], [3.82690173228248007e-06, 2.62126785508299797e-06]]),
                ([6.82403565410931057e-01, 7.25561973456279707e-01, -8.87986294301786327e-02], [[2.12543214766914994e-06, -1.64599970301671183e-06], [-1.52920966672532958e-06, 1.86975493109875045e-06], [3.83864136392791717e-06, 2.62827267922182649e-06]]),
                ([6.82672580383928085e-01, 7.25282762372210010e-01, -8.90115868732022641e-02], [[2.12619325360649598e-06, -1.64470103763038940e-06], [-1.53026687238660583e-06, 1.87051525423952333e-06], [3.83790091226936246e-06, 2.62730030493751435e-06]]),
                ([6.82361197119627172e-01, 7.25526683299859920e-01, -8.94104495312174480e-02], [[2.12850904289930082e-06, -1.64558710170614942e-06], [-1.52877114313422647e-06, 1.87172815977918157e-06], [3.83901124968803856e-06, 2.62949062834795507e-06]]),
                ([6.82301422125024759e-01, 7.25541565287621815e-01, -8.97452305482384777e-02], [[2.12745514388342146e-06, -1.64107887624982567e-06], [-1.52574457193251473e-06, 1.86865644213088752e-06], [3.83947495733088404e-06, 2.63052941623405938e-06]]),
                ([6.81091874813203546e-01, 7.26506122120008757e-01, -9.11192218227456496e-02], [[2.13948259553395695e-06, -1.64301912326923535e-06], [-1.52382821437654128e-06, 1.87081125061082075e-06], [3.84236913260475282e-06, 2.63510648000754133e-06]]),
                ([6.81479938037751087e-01, 7.26157905588038832e-01, -9.09933525267416082e-02], [[2.13912372511288659e-06, -1.64150047001397550e-06], [-1.52593898819528392e-06, 1.87074052416504435e-06], [3.84310759205430932e-06, 2.63539451699859786e-06]]),
                ([6.82706086663920297e-01, 7.25167625174904740e-01, -8.96901033014494697e-02], [[2.11692764631013066e-06, -1.62690614286752086e-06], [-1.51823177770308785e-06, 1.85711156897857357e-06], [3.83840405784734229e-06, 2.63148832821827418e-06]]),
                ([6.82535804449162287e-01, 7.25414239386698356e-01, -8.89890832627957123e-02], [[2.12620555568100136e-06, -1.64547403926924162e-06], [-1.52965947992022593e-06, 1.87059373119917149e-06], [3.83838824606513968e-06, 2.62796708373667027e-06]]),
                ([6.82470285106893004e-01, 7.25429468161892577e-01, -8.93666418104083482e-02], [[2.12806650076877476e-06, -1.64421737496236770e-06], [-1.52909670386868597e-06, 1.87074024398211090e-06], [3.83913209560226274e-06, 2.62917566144185376e-06]]),
                ([6.82203395148259228e-01, 7.25660825372021034e-01, -8.95259413163889822e-02], [[2.12957130581192248e-06, -1.64489283871374742e-06], [-1.52835693935619411e-06, 1.87082941455566137e-06], [3.83946833626879464e-06, 2.62980913028433846e-06]]),
                ([6.82312935743452309e-01, 7.25577865791699139e-01, -8.93634063267201711e-02], [[2.12785830975257761e-06, -1.64476364241289229e-06], [-1.52816075329365751e-06, 1.87051345426281126e-06], [3.83899457634434242e-06, 2.62926023389039979e-06]]),
                ([6.82254051038175935e-01, 7.25611842531678097e-01, -8.95369410901524915e-02], [[2.12962389276837383e-06, -1.64478050268775826e-06], [-1.52859697613311324e-06, 1.87100139988073221e-06], [3.83949301263791735e-06, 2.62978173313286508e-06]]),
                ([6.82374583358164588e-01, 7.25497411288236749e-01, -8.95457101196833610e-02], [[2.12898708410858329e-06, -1.64598360279624211e-06], [-1.52857400119903780e-06, 1.87269644335049693e-06], [3.83927039275926423e-06, 2.62948438615665566e-06]]),
            ],
            [1.98198627975624930e+00, -3.29779925940474616e-02],
            3.81054104675675353e+03,
        ),
        _ => unreachable!(),
    };
    let mut plan = minimal_frequency_response_plan();
    let h = 12.0e-9;
    let mut vertices = vec![[0.;3], [1.,0.,0.], [0.,1.,0.], [0.,0.,1.]];
    let mut cells = Vec::new();
    let mut inner = [0_u32, 1, 2, 3];
    for k in 0..4 {
        let v = vertices.len() as u32;
        let centre = std::array::from_fn(|axis| {
            inner.iter().map(|&i| 0.25 * vertices[i as usize][axis]).sum::<f64>()
        });
        vertices.push(centre);
        for i in 0..4 {
            if i != k {
                let mut cell = inner;
                cell[i] = v;
                cells.push(cell);
            }
        }
        inner[k] = v;
    }
    cells.push(inner);
    let mut edges = std::collections::BTreeSet::new();
    for cell in &cells {
        for &a in cell {
            for &b in cell {
                if a < b { edges.insert([a,b]); }
            }
        }
    }
    let map = |[x,y,z]: [f64;3]| [h*x*(1.+0.2*y), h*y, h*z];
    let points_m = edges.iter().map(|&[a,b]| {
        map(std::array::from_fn(|j| 0.5*(vertices[a as usize][j]+vertices[b as usize][j])))
    }).collect();
    plan.mesh.nodes = vertices.into_iter().map(map).collect();
    plan.mesh.set_tet4_cells(cells);
    plan.mesh.element_markers = vec![0; 11];
    plan.mesh.element_markers.extend([5, 3]);
    plan.mesh.quadratic_geometry = Some(fullmag_ir::QuadraticGeometryIR {
        edges: edges.into_iter().collect(), points_m,
    });
    plan.mesh.facets = fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![
        [1,2,3], [0,3,2], [0,1,3], [0,2,1], [5,6,7], [4,7,6], [4,5,7], [4,6,5],
        [5,7,3], [4,3,7], [4,5,3],
    ]);
    plan.mesh.facets.roles[4..].fill(FemFacetRoleIR::MaterialInterface);
    plan.mesh.boundary_markers = vec![17,17,17,17,18,18,19,18,18,18,18];
    plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
    plan.hmax = h;
    plan.fe_order = order;
    plan.enable_demag = true;
    plan.operator.include_demag = true;
    plan.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin);
    plan.air_box_config = Some(fullmag_ir::AirBoxConfigIR {
        factor: 1., grading: 1.4, boundary_marker: 17, bc_kind: Some("robin".into()),
        robin_beta_mode: Some("dipole".into()), robin_beta_factor: None,
        shape: None, factor_source: None, boundary_marker_source: None,
    });
    plan.demag_solver_policy = Some(fullmag_ir::FemLinearSolverPolicy {
        solver: "CG".into(), preconditioner: "JACOBI".into(), rtol: 1.0e-14,
        max_iterations: 500, ..Default::default()
    });
    plan.material.saturation_magnetisation = 4e5;
    plan.material.exchange_stiffness = 7e-12;
    plan.material.damping = 0.008;
    let mut regions = Vec::new();
    for (marker, ms, a) in [(5, 4e5, 7e-12), (3, 8e5, 22e-12)] {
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
    let field = 0.7734693876390623 / (crate::MU0 * 2.0_f64.sqrt());
    plan.external_field = Some([field, field, 0.]);
    plan.excitation.field_au_per_m = [0.6, -0.05, 1.3];
    plan.excitation.phase_rad = 0.37;
    plan.frequencies_hz.values_hz = vec![14.26e9];
    plan.solver_policy = Some(fullmag_ir::FrequencyResponseSolverPolicyIR {
        method: None, preconditioner: None, rtol: Some(1.0e-11),
        preconditioner_workspace_bytes: None,
        max_iterations: Some(512), restart_iterations: Some(32),
    });

    let mut indices = vec![3usize,4,5,6,7];
    let n = if order == 2 {
        let space = crate::native_fem::p2_magnetization_space(&plan.mesh).unwrap();
        for edge in [[3,4],[3,5],[3,7],[4,5],[4,6],[4,7],[5,6],[5,7],[6,7]] {
            let at = space.edge_vertices.iter().position(|&e| e == edge).unwrap();
            indices.push(space.vertex_count + at);
        }
        space.active.len()
    } else {
        plan.mesh.nodes.len()
    };
    assert_eq!(indices.len(), reference.len());
    let mut m0 = vec![[0.; 3]; n];
    let mut expected_by_full_index = vec![[[0.; 2]; 3]; n];
    for (i, (m, q)) in indices.into_iter().zip(reference) {
        m0[i] = m;
        expected_by_full_index[i] = q;
    }
    plan.equilibrium_magnetization = m0.clone();
    let mut producer = super::frequency_response_demag_backend_plan_for_lane(&plan, false).unwrap();
    producer.relaxation = Some(dg0_pg_bb_control());
    let (mut target, _) = crate::tests::fem_frequency_response_plan_and_input_layout();
    target.backend_plan = BackendPlanIR::Fem(producer);
    let source_layout = crate::study_magnetization_layout_for_plan(&target).unwrap();
    // Authored initial directions are never the evidence of a PG-BB handoff.
    for v in &mut plan.equilibrium_magnetization {
        if *v != [0.;3] { *v = [1., 0., 0.]; }
    }
    target.backend_plan = BackendPlanIR::FemFrequencyResponse(plan);
    Dg0Reference { target, source_layout, m0, expected_by_full_index, chi, power }
}

#[cfg(feature = "fem-native")]
fn uniform_handoff(order: u32) -> (fullmag_ir::ExecutionPlanIR, fullmag_ir::ExecutionPlanIR) {
    use fullmag_ir::{BackendPlanIR, FemFacetConnectivityIR, FemFacetRoleIR, ResolvedFemDemagIR};
    let mut target = dg0_reference(order).target;
    let BackendPlanIR::FemFrequencyResponse(plan) = &mut target.backend_plan else { unreachable!() };
    plan.dg0_material = None;
    plan.mesh.element_markers[11] = 0;
    plan.mesh.element_markers[12] = 1;
    plan.mesh.facets = FemFacetConnectivityIR::from_tri3(vec![
        [1,2,3], [0,3,2], [0,1,3], [0,2,1], [5,6,7], [4,7,6], [4,5,7], [4,6,5],
    ]);
    plan.mesh.facets.roles[4..].fill(FemFacetRoleIR::MaterialInterface);
    plan.mesh.boundary_markers = vec![17,17,17,17,18,18,18,18];
    plan.material.exchange_stiffness = 8e-12;
    plan.demag_realization = Some(ResolvedFemDemagIR::PoissonDirichlet);
    let air = plan.air_box_config.as_mut().unwrap();
    air.bc_kind = Some("dirichlet".into());
    air.robin_beta_mode = None;
    let a = std::f64::consts::FRAC_1_SQRT_2;
    let m = [a, a, 0.];
    plan.equilibrium_magnetization.fill([0.; 3]);
    plan.equilibrium_magnetization[4..8].fill(m);
    if order == 2 {
        let space = crate::native_fem::p2_magnetization_space(&plan.mesh).unwrap();
        for dof in space.edge_dofs[12] {
            plan.equilibrium_magnetization[dof as usize] = m;
        }
    }
    let mut fem = super::frequency_response_demag_backend_plan_for_lane(plan, false).unwrap();
    fem.relaxation = Some(dg0_pg_bb_control());
    let mut source = target.clone();
    source.backend_plan = BackendPlanIR::Fem(fem);
    (source, target)
}

#[cfg(feature = "fem-native")]
pub(super) fn lagrange_handoff() -> (fullmag_ir::ExecutionPlanIR, fullmag_ir::ExecutionPlanIR, serde_json::Value) {
    use fullmag_ir::{BackendPlanIR, EquilibriumSourceIR, FrequencyResponseSolverMethodIR};
    let (mut source, mut target) = uniform_handoff(2);
    let old = crate::study_magnetization_layout_for_plan(&source).unwrap();
    let BackendPlanIR::Fem(plan) = &mut source.backend_plan else { unreachable!() };
    plan.relaxation.as_mut().unwrap().algorithm = fullmag_ir::RelaxationAlgorithmIR::TangentNewton;
    plan.use_consistent_mass = Some(true);
    let BackendPlanIR::FemFrequencyResponse(rf) = &mut target.backend_plan else { unreachable!() };
    rf.excitation.phase_rad = 0.;
    let policy = rf.solver_policy.as_mut().unwrap();
    policy.method = Some(FrequencyResponseSolverMethodIR::LagrangeDirectFp32);
    policy.max_iterations = Some(10);
    policy.restart_iterations = None;
    rf.equilibrium = EquilibriumSourceIR::RelaxedInitialState;
    (source, target, old)
}

#[cfg(feature = "fem-gpu")]
#[test]
fn lagrange_handoff_rejects_bernstein_and_different_static_problem() {
    use fullmag_ir::BackendPlanIR;
    let (source, target, old) = lagrange_handoff();
    let BackendPlanIR::FemFrequencyResponse(rf) = &target.backend_plan else { unreachable!() };
    let values = rf.equilibrium_magnetization.clone();
    let layout = crate::study_magnetization_layout_for_plan(&source).unwrap();
    assert_eq!(layout["p2_magnetization"]["basis"], "lagrange");
    assert!(crate::materialize_study_magnetization_input(&target, &old, &values).is_err());
    let bound = crate::materialize_study_magnetization_input(&target, &layout, &values).unwrap();
    let BackendPlanIR::FemFrequencyResponse(mut plan) = bound.backend_plan else { unreachable!() };
    assert!(super::materialize_frequency_response_equilibrium_plan(&plan).is_ok());
    plan.material.exchange_stiffness *= 1.01;
    assert!(super::materialize_frequency_response_equilibrium_plan(&plan).is_err());
}

#[cfg(feature = "fem-gpu")]
#[test]
fn lagrange_cpu_newton_publishes_one_verified_driven_point() {
    use crate::types::{FemStageExecutionContext, RunStatus, StageFemMeshAsset};
    use fullmag_ir::BackendPlanIR;
    let (mut source, target, _) = lagrange_handoff();
    let BackendPlanIR::Fem(producer) = &mut source.backend_plan else { unreachable!() };
    let budget = 32_u64 << 30;
    producer.demag_solver_policy.get_or_insert_with(Default::default).newton_workspace_bytes = Some(budget);
    let BackendPlanIR::FemFrequencyResponse(response) = &target.backend_plan else { unreachable!() };
    let identity = super::FrequencyDomainArtifactIdentity::try_new(
        "session:lagrange", "run:lagrange", "stage:lagrange", "runtime:lagrange",
    ).unwrap();
    let mesh = StageFemMeshAsset::build_from_fem_frequency_response_plan(response);
    let context = FemStageExecutionContext::from_mesh_identity(mesh.identity);
    let relaxed = crate::fem::relax::lagrange::execute(producer, &context, None, None).unwrap();
    assert_eq!(relaxed.result.status, RunStatus::Completed);
    assert!(relaxed.result.steps.len() >= 2);
    let endpoint = relaxed.result.steps.last().unwrap();
    assert!(endpoint.max_torque_Apm <= 0.001);
    let diagnostics = relaxed.auxiliary_artifacts.iter().find(|artifact|
        artifact.relative_path == "diagnostics/lagrange_p2.v1.json").unwrap();
    let newton: serde_json::Value = serde_json::from_slice(&diagnostics.bytes).unwrap();
    assert_eq!(newton["workspace_budget_bytes"], budget);
    // The scripted producer must pass the same nonmodal check as a saved study.
    let mut markers = relaxed.auxiliary_artifacts.iter().filter(|artifact| {
        artifact.relative_path == "equilibrium/certification_unavailable.v1.json"
    });
    let marker: serde_json::Value = serde_json::from_slice(&markers.next().unwrap().bytes).unwrap();
    assert!(markers.next().is_none());
    let reason = crate::validate_fem_relaxation_producer_source_scope(producer).unwrap_err();
    assert_eq!(marker, serde_json::json!({
        "schema_version": "fullmag.fem_equilibrium_certification_unavailable.v1",
        "reason": reason.message,
        "accepted_step": endpoint.step,
        "time_seconds": endpoint.time,
        "state_role": "time_domain_observation_only",
    }));

    let layout = crate::study_magnetization_layout_for_plan(&source).unwrap();
    let input = &relaxed.result.final_magnetization;
    let bound = crate::materialize_study_magnetization_input(&target, &layout, input).unwrap();
    let BackendPlanIR::FemFrequencyResponse(plan) = bound.backend_plan else { unreachable!() };
    let dir = tempfile::tempdir().unwrap();
    let solved = super::execute_fem_frequency_response_validation_with_artifact_context(
        &plan, &[], &context, Some(&identity), Some(false), dir.path(), None, None,
    ).unwrap();
    assert_eq!(&solved.result.final_magnetization, input);
    let published = super::collect_publish_accepted_frequency_response_artifacts(
        &plan, &identity, dir.path(), &dir.path().join("published"), Default::default(),
    ).unwrap();
    assert!(published.equilibrium_verified);
    assert_eq!(published.points.len(), 1);
    assert!(published.points[0].converged);
    let preflight: serde_json::Value = serde_json::from_slice(
        &std::fs::read(dir.path().join("response/diagnostics/input_preflight.v1.json")).unwrap(),
    ).unwrap();
    assert_eq!(preflight["magnetization_basis"], "lagrange");
    assert_eq!(preflight["p2_formulation"], "lagrange_consistent");
}

#[cfg(feature = "fem-native")]
#[test]
fn lagrange_cpu_sweep_matches_separate_fields_and_honors_stop() {
    use crate::types::{FemStageExecutionContext, RunStatus, StageFemMeshAsset, StepAction};
    use fullmag_ir::BackendPlanIR;
    let (source, target, _) = lagrange_handoff();
    let BackendPlanIR::Fem(producer) = &source.backend_plan else { unreachable!() };
    let BackendPlanIR::FemFrequencyResponse(response) = &target.backend_plan else { unreachable!() };
    let identity = super::FrequencyDomainArtifactIdentity::try_new(
        "session:series", "run:series", "stage:series", "runtime:series",
    ).unwrap();
    let mesh = StageFemMeshAsset::build_from_fem_frequency_response_plan(response);
    let context = FemStageExecutionContext::from_mesh_identity(mesh.identity);
    let relaxed = crate::fem::relax::lagrange::execute(producer, &context, None, None).unwrap();
    let layout = crate::study_magnetization_layout_for_plan(&source).unwrap();
    let input = &relaxed.result.final_magnetization;
    let bound = crate::materialize_study_magnetization_input(&target, &layout, input).unwrap();
    let BackendPlanIR::FemFrequencyResponse(mut plan) = bound.backend_plan else { unreachable!() };
    let run = super::execute_fem_frequency_response_validation_with_artifact_context;
    let read = |dir: &std::path::Path, i: usize| {
        let path = format!("response/field_payloads.zarr/frequency_{i:04}/vector_xyz_complex/0.0.0");
        let bytes = std::fs::read(dir.join(path)).unwrap();
        assert!(!bytes.is_empty() && bytes.len() % 48 == 0);
        bytes.chunks_exact(8).map(|v| f64::from_le_bytes(v.try_into().unwrap())).collect::<Vec<_>>()
    };
    let grid = [14.363e9, 14.163e9, 14.363e9];
    plan.frequencies_hz.values_hz = grid.to_vec();
    let dir = tempfile::tempdir().unwrap();
    let solved = run(&plan, &[], &context, Some(&identity), Some(false), dir.path(), None, None).unwrap();
    assert_eq!(solved.result.status, RunStatus::Completed);
    assert_eq!(&solved.result.final_magnetization, input);
    assert_eq!(solved.result.steps.last().unwrap().step, 3);
    let published = super::collect_publish_accepted_frequency_response_artifacts(
        &plan, &identity, dir.path(), &dir.path().join("published"), Default::default(),
    ).unwrap();
    assert_eq!(published.points.len(), grid.len());
    for (index, hz) in grid.into_iter().enumerate() {
        let point = &published.points[index];
        assert_eq!(point.frequency_index, index as u64);
        assert_eq!(point.frequency_hz, hz);
        assert!(point.converged);
        let mut single = plan.clone();
        single.frequencies_hz.values_hz = vec![hz];
        let reference = tempfile::tempdir().unwrap();
        run(&single, &[], &context, Some(&identity), Some(false), reference.path(), None, None).unwrap();
        let a = read(dir.path(), index);
        let b = read(reference.path(), 0);
        assert_eq!(a.len(), b.len());
        let delta2 = a.iter().zip(&b).map(|(x, y)| (x - y).powi(2)).sum::<f64>();
        let norm2 = b.iter().map(|x| x*x).sum::<f64>();
        assert!(norm2 > 0. && delta2 <= 1e-16 * norm2);
    }
    assert_ne!(read(dir.path(), 0), read(dir.path(), 1));

    let stopped = tempfile::tempdir().unwrap();
    let cancelled = run(&plan, &[], &context, Some(&identity), Some(false), stopped.path(), None,
                        Some(&mut |_| StepAction::Stop)).unwrap();
    assert_eq!(cancelled.result.status, RunStatus::Cancelled);
    let progress: serde_json::Value = serde_json::from_slice(
        &std::fs::read(stopped.path().join("response/progress.v1.json")).unwrap(),
    ).unwrap();
    assert_eq!(progress["status"], "interrupted");
    assert_eq!(progress["completed_frequency_points"], 1);
    assert_eq!(progress["total_frequency_points"], 3);
    assert!(!stopped.path().join("frequency_domain/manifest.v1.json").exists());
    assert!(!stopped.path().join("response/frequency_points/frequency_0001.json").exists());
}

#[cfg(feature = "fem-gpu")]
#[test]
fn pending_m0_bounds_mapped_p1_p2_and_counts_each_materialized_plan_once() {
    use fullmag_ir::BackendPlanIR;
    for order in [1, 2] {
        let (source, target) = uniform_handoff(order);
        let dg0 = dg0_reference(order);
        for (mut target, layout) in [
            (target, crate::study_magnetization_layout_for_plan(&source).unwrap()),
            (dg0.target, dg0.source_layout),
        ] {
            let BackendPlanIR::FemFrequencyResponse(plan) = &mut target.backend_plan else { unreachable!() };
            for m in &mut plan.equilibrium_magnetization {
                if *m != [0.; 3] {
                    *m = [1., 0., 0.];
                }
            }
            let initial_len = serde_json::to_vec(&*plan).unwrap().len();
            let exact = super::preflight_frequency_response_artifact_resources;
            let initial = exact(plan, Default::default()).unwrap();
            let reserve = super::AcceptedFrequencyResponseResourceEstimate::for_pending_state_input(
                plan, Default::default(),
            ).unwrap();
            let mut values = plan.equilibrium_magnetization.clone();
            for (i, m) in values.iter_mut().enumerate() {
                if *m == [0.; 3] {
                    *m = [-0.; 3];
                } else {
                    let a = (i as f64 + 0.1) / 10.;
                    *m = [a.cos(), a.sin(), -f64::MIN_POSITIVE];
                }
            }
            let bound = crate::materialize_study_magnetization_input(&target, &layout, &values).unwrap();
            let BackendPlanIR::FemFrequencyResponse(final_plan) = bound.backend_plan else { unreachable!() };
            let actual = exact(&final_plan, Default::default()).unwrap();
            let growth = serde_json::to_vec(&final_plan).unwrap().len() - initial_len;
            assert!(growth > 0);
            assert_eq!(actual.publisher_output_bytes_upper_bound,
                initial.publisher_output_bytes_upper_bound + growth as u64);
            assert!(actual.publisher_output_bytes_upper_bound <= reserve.publisher_output_bytes_upper_bound);
            assert!(actual.peak_working_bytes_upper_bound <= reserve.peak_working_bytes_upper_bound);
            assert_eq!(actual.bernstein_solver_reserved_bytes, reserve.bernstein_solver_reserved_bytes);
            let rebound = super::AcceptedFrequencyResponseResourceEstimate::for_pending_state_input(
                &final_plan, Default::default(),
            ).unwrap();
            assert_eq!(rebound, reserve, "handoff must not be reserved twice");
        }
    }
}

#[cfg(feature = "fem-gpu")]
#[test]
fn mapped_uniform_requires_matching_pg_bb_for_both_orders() {
    use fullmag_ir::{BackendPlanIR, ResolvedFemDemagIR};
    for order in [1, 2] {
        let (source, target) = uniform_handoff(order);
        let BackendPlanIR::FemFrequencyResponse(rf) = &target.backend_plan else { unreachable!() };
        let m = &rf.equilibrium_magnetization;
        let layout = crate::study_magnetization_layout_for_plan(&source).unwrap();
        assert_eq!(layout, crate::study_magnetization_layout_for_plan(&target).unwrap());
        assert!(super::validate_mapped_response_scope(rf, Some(false)).unwrap_err()
            .message.contains("PG-BB"));
        for case in 0..5 {
            let mut other = source.clone();
            let BackendPlanIR::Fem(fem) = &mut other.backend_plan else { unreachable!() };
            match case {
                0 | 1 => {
                    let angle = if case == 0 { 0. } else { 40.0_f64.to_radians() };
                    let h = 0.7734693876390623 / crate::MU0;
                    fem.external_field = Some([h * angle.cos(), h * angle.sin(), 0.]);
                }
                2 => fem.material.saturation_magnetisation = 480e3,
                3 => fem.material.exchange_stiffness = 13e-12,
                _ => fem.demag_realization = Some(ResolvedFemDemagIR::PoissonRobin),
            }
            let previous = crate::study_magnetization_layout_for_plan(&other).unwrap();
            assert!(crate::materialize_study_magnetization_input(&target, &previous, m)
                .is_err(), "P{order} accepted stale model {case}");
            // An earlier field is still a valid starting guess for a new relaxation.
            crate::materialize_study_magnetization_input(&source, &previous, m).unwrap();
        }
        let bound = crate::materialize_study_magnetization_input(&target, &layout, m).unwrap();
        let BackendPlanIR::FemFrequencyResponse(mut plan) = bound.backend_plan else { unreachable!() };
        plan.frequencies_hz.values_hz[0] *= 1.01;
        plan.excitation.phase_rad += 0.5;
        super::validate_mapped_response_scope(&plan, Some(false)).unwrap();
        let mut stale = plan.clone();
        stale.external_field.as_mut().unwrap()[2] = 1.;
        assert!(super::validate_mapped_response_scope(&stale, Some(false)).is_err());
        let mut stale = plan.clone();
        stale.material.exchange_stiffness *= 2.;
        assert!(super::validate_mapped_response_scope(&stale, Some(false)).is_err());
        plan.equilibrium_magnetization[5] = [1., 0., 0.];
        assert!(super::validate_mapped_response_scope(&plan, Some(false)).is_err());
    }
}

#[cfg(feature = "fem-gpu")]
#[test]
fn mapped_uniform_rejects_nonstationary_field_aligned_input() {
    use fullmag_ir::BackendPlanIR;
    for order in [1, 2] {
        let (source, target) = uniform_handoff(order);
        let BackendPlanIR::FemFrequencyResponse(rf) = &target.backend_plan else { unreachable!() };
        let layout = crate::study_magnetization_layout_for_plan(&source).unwrap();
        let bound = crate::materialize_study_magnetization_input(
            &target, &layout, &rf.equilibrium_magnetization,
        ).unwrap();
        let BackendPlanIR::FemFrequencyResponse(plan) = bound.backend_plan else { unreachable!() };
        let payload = super::build_native_production_cpu_payload(&plan).unwrap();
        let error = super::NativeBackendDemagTangentProvider::create(&plan, &payload, false)
            .err().expect("metadata alone must not qualify a nonstationary state");
        assert!(error.message.contains("max |m x H|"), "P{order} {}", error.message);
    }
}

#[cfg(feature = "fem-gpu")]
#[test]
fn mapped_dg0_rejects_stale_map_unbound_state_and_unsupported_rf() {
    use fullmag_ir::BackendPlanIR;
    for order in [1,2] {
        let fixture = dg0_reference(order);
        let mut stale_layout = fixture.source_layout.clone();
        stale_layout["mapped_dg0_equilibrium"]["producer"] = serde_json::json!("unverified");
        assert!(crate::materialize_study_magnetization_input(
            &fixture.target, &stale_layout, &fixture.m0,
        ).is_err());
        let mut stale_layout = fixture.source_layout.clone();
        if order == 2 {
            stale_layout["p2_magnetization"]["map_sha256"] = serde_json::json!("wrong-map");
        } else {
            stale_layout["field_semantics"]["active_node_mask"][3] = serde_json::json!(false);
        }
        assert!(crate::materialize_study_magnetization_input(
            &fixture.target, &stale_layout, &fixture.m0,
        ).is_err());
        let BackendPlanIR::FemFrequencyResponse(raw) = &fixture.target.backend_plan else {
            unreachable!()
        };
        let mut unbound = raw.clone();
        unbound.equilibrium_magnetization = fixture.m0.clone();
        assert!(super::validate_dg0_response_input(&unbound, Some(false)).is_err());

        let execution = crate::materialize_study_magnetization_input(
            &fixture.target, &fixture.source_layout, &fixture.m0,
        ).unwrap();
        let BackendPlanIR::FemFrequencyResponse(p) = execution.backend_plan else { unreachable!() };
        super::validate_dg0_response_input(&p, Some(false)).unwrap();
        // The qualification below uses the internal CPU path. It must not
        // implicitly admit a public run without a managed native receipt.
        assert!(super::validate_mapped_response_scope(&p, Some(false)).unwrap_err()
            .message.contains("qualified two-material equilibrium"));
        let payload = super::build_native_production_cpu_payload(&p).unwrap();
        assert!(payload.mapped_exchange_discrepancy(Vec::new()).is_err());
        let mut missing = vec![[0.;3]; p.equilibrium_magnetization.len()];
        assert!(payload.mapped_exchange_discrepancy(missing.clone()).unwrap() > 0.003);
        missing[3][0] = f64::NAN;
        assert!(payload.mapped_exchange_discrepancy(missing).is_err());
        assert!(super::validate_dg0_response_input(&p, Some(true)).is_err());
        let mut stale = p.clone();
        stale.demag_realization = None;
        assert!(super::validate_dg0_response_input(&stale, None).is_err());
        let mut stale = p.clone();
        stale.mesh.quadratic_geometry.as_mut().unwrap().points_m[0][0] += 1e-14;
        assert!(super::validate_dg0_response_input(&stale, None).is_err());
        let mut stale = p.clone();
        stale.dg0_material.as_mut().unwrap().regions[1].material.cubic_anisotropy_kc1 = Some(42.);
        assert!(super::validate_dg0_response_input(&stale, None).is_err());
        let mut stale = p.clone();
        stale.equilibrium_magnetization.swap(3, 4);
        assert!(super::validate_dg0_response_input(&stale, None).is_err());
        let mut stale = p.clone();
        stale.external_field.as_mut().unwrap()[2] = 100.;
        assert!(super::validate_dg0_response_input(&stale, None).is_err());
        let mut stale = p.clone();
        stale.mesh.element_markers.swap(11, 12);
        assert!(super::validate_dg0_response_input(&stale, None).is_err());
        let mut stale = p.clone();
        stale.air_box_config.as_mut().unwrap().robin_beta_mode = Some("legacy".into());
        assert!(super::validate_dg0_response_input(&stale, None).is_err());
        let mut stale = p.clone();
        stale.dg0_material.as_mut().unwrap().regions[1].material.exchange_stiffness *= 2.;
        assert!(super::validate_dg0_response_input(&stale, None).is_err());
        let mut stale = p.clone();
        stale.excitation.spatial_profile = Some(fullmag_ir::SpatialRfProfileIR::GaussianSpot {
            center_m: [0.;3], sigma_m: 2e-9, k_src_rad_per_m: [1e8,0.,0.], region_id: None,
        });
        assert!(super::validate_dg0_response_input(&stale, None).is_err());
        let mut stale = p.clone();
        stale.equilibrium = fullmag_ir::EquilibriumSourceIR::RelaxedInitialState;
        assert!(super::validate_dg0_response_input(&stale, None).is_err());
    }
}

#[cfg(feature = "fem-gpu")]
#[test]
fn mapped_dg0_pg_bb_transfers_accepted_nonuniform_state_to_native_response() {
    use fullmag_ir::{BackendPlanIR, RelaxationAlgorithmIR};
    for order in [1, 2] {
        let fixture = dg0_reference(order);
        let BackendPlanIR::FemFrequencyResponse(raw) = &fixture.target.backend_plan else {
            unreachable!()
        };
        let mut producer = super::frequency_response_demag_backend_plan_for_lane(raw, false).unwrap();
        let control = dg0_pg_bb_control();
        let max_steps = control.stop.max_steps.unwrap();
        let stop = control.stop.torque_tolerance_apm.unwrap();
        producer.relaxation = Some(control);
        // Keep the solution in the same basin, but perturb the direction
        // sufficiently to require real, certified PG-BB descent steps.
        producer.initial_magnetization.clone_from(&fixture.m0);
        let (s, c) = 1.0e-4_f64.sin_cos();
        for m in &mut producer.initial_magnetization {
            let [x, y, z] = *m;
            *m = [c*x - s*y, s*x + c*y, z];
        }
        let n = fixture.m0.len();
        let mut backend = super::NativeFemBackend::create(&producer).unwrap();
        let initial = backend.snapshot_step_stats(n).unwrap();
        assert!(initial.max_torque_Apm > 1., "P{order} did not start away from equilibrium");
        let mut accepted = 0;
        for _ in 0..max_steps {
            let Some(stats) = backend.relax_step(RelaxationAlgorithmIR::ProjectedGradientBb, n)
                .unwrap() else { break };
            assert!(stats.accepted_energy_proof_available);
            let upper = stats.accepted_energy_delta_upper_j.unwrap();
            let rhs = stats.armijo_increment_rhs_j.unwrap();
            assert!(upper.is_finite() && upper <= rhs && rhs < 0.);
            accepted += 1;
            if stats.max_torque_Apm <= stop { break; }
        }
        assert!(accepted > 0, "P{order} must advance PG-BB");
        let relaxed = backend.copy_m(n).unwrap();
        drop(backend);
        let mut source = fixture.target.clone();
        source.backend_plan = BackendPlanIR::Fem(producer);
        let layout = crate::study_magnetization_layout_for_plan(&source).unwrap();
        let execution = crate::materialize_study_magnetization_input(
            &fixture.target, &layout, &relaxed,
        ).unwrap();
        let BackendPlanIR::FemFrequencyResponse(p) = execution.backend_plan else {
            unreachable!()
        };
        assert_eq!(p.equilibrium_magnetization, relaxed);
        // A completed relaxation is not the independent fresh stationarity
        // check. The real response provider must perform that check itself.
        let identity = super::FrequencyDomainArtifactIdentity::try_new(
            "session:dg0", "run:dg0", "stage:dg0", "runtime:dg0",
        ).unwrap();
        super::validate_frequency_response_artifact_identity(&p, Some(&identity)).unwrap();
        let limits = super::AcceptedFrequencyResponseArtifactLimits::default();
        super::preflight_frequency_response_artifact_resources(&p, limits).unwrap();
        let root = tempfile::tempdir().unwrap();
        let run = super::try_execute_fem_frequency_response_native_production_cpu(
            &p, Some(&identity), Some(false), root.path(), None, &mut None, &None,
        ).expect("PG-BB to native response");
        assert_eq!(run.result.status, crate::types::RunStatus::Completed);
        let result: serde_json::Value = serde_json::from_slice(
            &std::fs::read(root.path().join("response/frequency_points/frequency_0000.json")).unwrap(),
        ).unwrap();
        let power = result["absorbed_power_density"].as_f64().unwrap();
        assert!((power/fixture.power - 1.).abs() <= 5e-6);
        let published = super::collect_publish_accepted_frequency_response_artifacts(
            &p, &identity, root.path(), &root.path().join("published"), limits,
        ).unwrap();
        assert_eq!(published.points.len(), 1);
        assert!(published.points[0].converged);
        assert_eq!(published.points[0].frequency_hz, 14.26e9);
        let point = published.points[0].files.iter()
            .find(|f| f.relative_path == "response/frequency_points/frequency_0000.json").unwrap();
        let compact: serde_json::Value = serde_json::from_slice(&point.bytes).unwrap();
        assert_eq!(compact["moment_residual"], result["moment_residual"]);
        assert_eq!(compact["moment_residual"]["weight_source"], "control_moments_am2");
        // This was an independently checked provided state. No periodic
        // RelaxedInitialState provenance certificate has been issued.
        assert!(!published.equilibrium_verified);
    }
}

#[cfg(feature = "fem-gpu")]
fn check_dg0_moment_residual(
    p: &fullmag_ir::FemFrequencyResponsePlanIR,
    root: &std::path::Path,
    accepted: bool,
) {
    let read = |file: &str| -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(root.join(file)).unwrap()).unwrap()
    };
    let solver = read("response/diagnostics/solver.v1.json");
    let file = "response/frequency_points/frequency_0000.json";
    let record = if accepted {
        read(file)
    } else {
        assert!(!root.join(file).exists(), "no field for an unconverged point");
        assert!(!root.join("response/field_payloads.zarr/frequency_0000").exists());
        solver.clone()
    };
    let metric = &record["moment_residual"];
    assert_eq!(metric["schema_version"], "fullmag.fem.frequency_response_moment_residual.v1");
    assert_eq!(metric["weight_source"], "control_moments_am2");
    assert_eq!(metric["frequency_index"], 0);
    assert_eq!(metric["frequency_hz"], p.frequencies_hz.values_hz[0]);
    assert_eq!(metric["accepted"], accepted);
    let count = metric["dynamic_poisson_apply_count"].as_u64().unwrap();
    // This single open point uses the fused real-split pencil, no pilot.
    assert!(count > 0);
    assert_eq!(metric["dynamic_demag_apply_count"], count);
    assert_eq!(count, 2 * solver["operator_apply_count"].as_u64().unwrap());
    let payload = super::build_native_production_cpu_payload(p).unwrap();
    let w = payload.magnetic_moments_am2.as_ref().unwrap();
    let expected = payload.drive_tangent_real.iter().zip(&payload.drive_tangent_imag)
        .enumerate().map(|(i, (&a, &b))| w[i / 2] * (a*a + b*b)).sum::<f64>().sqrt();
    let rhs = metric["rhs_w_norm"].as_f64().unwrap();
    let r = metric["residual_w_norm"].as_f64().unwrap();
    let ratio = metric["relative_residual_w_norm"].as_f64().unwrap();
    assert!((rhs / expected - 1.).abs() < 1e-13);
    assert!(ratio >= 0. && (r / rhs - ratio).abs() <= 2e-15 * ratio);
    let euclidean = record["relative_residual_l2_norm"].as_f64().unwrap();
    let condition = (w.iter().copied().fold(0., f64::max)
        / w.iter().copied().fold(f64::INFINITY, f64::min)).sqrt();
    assert!(ratio <= euclidean * condition * (1. + 1e-12));
    assert!(euclidean <= ratio * condition * (1. + 1e-12));
}

#[cfg(feature = "fem-gpu")]
#[test]
fn mapped_dg0_response_matches_dense_gilbert_fields_and_absorption() {
    use fullmag_ir::BackendPlanIR;
    use num_complex::Complex64 as C;
    for order in [1,2] {
        let fixture = dg0_reference(order);
        let mut nonstationary = fixture.m0.clone();
        for v in &mut nonstationary {
            if *v != [0.; 3] { *v = [1., 0., 0.]; }
        }
        let error = super::verify_mapped_dg0_equilibrium_handoff(
            &fixture.target, &fixture.source_layout, &nonstationary,
        ).unwrap_err();
        assert!(error.message.contains("max |m x H|"), "{}", error.message);
        let execution = crate::materialize_study_magnetization_input(
            &fixture.target, &fixture.source_layout, &fixture.m0,
        ).unwrap();
        let BackendPlanIR::FemFrequencyResponse(mut p) = execution.backend_plan else {
            unreachable!()
        };
        let descriptor = frequency_response_input_descriptor(&p).unwrap();
        let n = descriptor.native_node_count as usize;
        assert_eq!(n, if order == 1 { 5 } else { 14 });

        // Exercise the real CPU solver before enabling its public scope.
        // Zero extra phase and a quadrature shift must differ by exactly i.
        for shift in [0., std::f64::consts::FRAC_PI_2] {
            p.excitation.phase_rad = 0.37 + shift;
            let root = tempfile::tempdir().unwrap();
            let run = super::try_execute_fem_frequency_response_native_production_cpu(
                &p, None, Some(false), root.path(), None, &mut None, &None,
            ).expect("mapped two-material native RF");
            assert_eq!(run.result.status, crate::types::RunStatus::Completed);
            assert_eq!(run.provenance.execution_engine, "native_fem.frequency_domain.production_cpu");
            check_dg0_moment_residual(&p, root.path(), true);
            let point: serde_json::Value = serde_json::from_slice(
                &std::fs::read(root.path().join("response/frequency_points/frequency_0000.json")).unwrap(),
            ).unwrap();
            let residual = point["relative_residual_l2_norm"].as_f64().unwrap();
            assert!((0.0..=1.0e-11).contains(&residual), "P{order} residual {residual}");
            let measured = &point["susceptibility_tensor"][0];
            assert_eq!(point["susceptibility_tensor_provenance"]["ms_source"], "per_node_field");
            assert_eq!(point["absorbed_power_density_provenance"]["volume_weighted"], true);
            let chi = C::new(measured[0].as_f64().unwrap(), measured[1].as_f64().unwrap());
            let expected = C::new(fixture.chi[0], fixture.chi[1]);
            assert!((chi-expected).norm() <= 2e-7*expected.norm(), "P{order} {chi} vs {expected}");
            let power = point["absorbed_power_density"].as_f64().unwrap();
            assert!(power > 0. && (power/fixture.power - 1.).abs() <= 5e-6);
            let raw = std::fs::read(root.path().join(
                "response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0",
            )).unwrap();
            assert_eq!(raw.len(), n*3*16);
            let mut norm = 0.;
            let mut error = 0.;
            for (j, bytes) in raw.chunks_exact(16).enumerate() {
                let read = |b: &[u8]| f64::from_le_bytes(b.try_into().unwrap());
                let measured = C::new(read(&bytes[..8]), read(&bytes[8..]));
                let i = descriptor.magnetic_node_indices[j/3] as usize;
                let [re, im] = fixture.expected_by_full_index[i][j%3];
                let expected = C::new(re, im) * C::from_polar(1., shift);
                error += (measured-expected).norm_sqr();
                norm += expected.norm_sqr();
            }
            assert!((error/norm).sqrt() < 2e-7, "P{order} error {}", (error/norm).sqrt());
        }

        // Exhaust the budget after one step. The solver must report the
        // true residual of the rejected point without publishing a wave.
        let policy = p.solver_policy.as_mut().unwrap();
        policy.max_iterations = Some(1);
        policy.restart_iterations = Some(1);
        let root = tempfile::tempdir().unwrap();
        assert!(super::try_execute_fem_frequency_response_native_production_cpu(
            &p, None, Some(false), root.path(), None, &mut None, &None,
        ).is_err());
        check_dg0_moment_residual(&p, root.path(), false);
    }
}

#[test]
fn bernstein_two_level_requires_a_single_open_mapped_cpu_p2_point() {
    use fullmag_ir::{FrequencyResponsePreconditionerIR as Pc, FrequencyResponseSolverMethodIR as Method};
    let mut p = one_tet();
    p.solver_policy = Some(fullmag_ir::FrequencyResponseSolverPolicyIR {
        method: Some(Method::Auto),
        preconditioner: Some(Pc::BernsteinTwoLevel),
        preconditioner_workspace_bytes: None,
        rtol: Some(1.0e-10),
        max_iterations: Some(56),
        restart_iterations: Some(16),
    });
    let flags = super::native_driven_response_solver_abi_options(p.solver_policy.as_ref(), None);
    assert_eq!(flags.preconditioner_variant, Some(6));
    assert_eq!(flags.solver_max_iterations, Some(56));
    assert_eq!(flags.solver_restart_iterations, Some(16));
    let reason = super::frequency_response_solver_method_rejection_reason(&p).unwrap();
    assert!(reason.contains("bernstein_two_level") && reason.contains("fallback=none"));
    p.solver_policy.as_mut().unwrap().preconditioner = Some(Pc::Auto);
    assert!(super::frequency_response_solver_method_rejection_reason(&p).is_none());
}

#[cfg(feature = "fem-gpu")]
#[test]
fn bernstein_two_level_carries_mfem_edges_and_real_gmres_proof() {
    use fullmag_ir::{BackendPlanIR, FrequencyResponsePreconditionerIR as Pc};
    use num_complex::Complex64 as C;
    let fixture = dg0_reference(2);
    let execution = crate::materialize_study_magnetization_input(
        &fixture.target, &fixture.source_layout, &fixture.m0,
    ).unwrap();
    let BackendPlanIR::FemFrequencyResponse(mut plan) = execution.backend_plan else {
        unreachable!()
    };
    let default = super::build_native_production_cpu_payload(&plan).unwrap();
    assert!(default.bernstein_transfer.is_none());
    let size = |p: &fullmag_ir::FemFrequencyResponsePlanIR| {
        super::accepted_artifacts::preflight_frequency_response_artifact_resources(p, Default::default())
            .unwrap().bernstein_gmres_min_bytes
    };
    assert_eq!(size(&plan), 0);
    plan.solver_policy.as_mut().unwrap().preconditioner = Some(Pc::BernsteinTwoLevel);
    let mut sized = plan.clone();
    let policy = sized.solver_policy.as_mut().unwrap();
    policy.max_iterations = Some(56);
    policy.restart_iterations = Some(16);
    assert_eq!(default.magnetic_node_indices.len(), 14);
    let minimum = 32 * 14 * 43 + 8 * (16 * 17 + 64 + 65);
    assert_eq!(size(&sized), minimum);
    for correction in [Pc::BernsteinPoisson, Pc::BernsteinPoissonRas, Pc::BernsteinPoissonFp32] {
        let BackendPlanIR::FemFrequencyResponse(mut coupled) = uniform_handoff(2).1.backend_plan else {
            unreachable!()
        };
        coupled.solver_policy = sized.solver_policy.clone();
        coupled.solver_policy.as_mut().unwrap().preconditioner = Some(correction);
        let estimate = super::accepted_artifacts::preflight_frequency_response_artifact_resources(
            &coupled, Default::default(),
        ).unwrap();
        let mixed_minimum = 32 * 10 * 43 + 8 * (16 * 17 + 64 + 65);
        assert_eq!(estimate.bernstein_gmres_min_bytes, mixed_minimum);
        assert_eq!(estimate.bernstein_solver_reserved_bytes, mixed_minimum + (5_u64 << 30));
        let budget = 28_u64 << 30;
        coupled.solver_policy.as_mut().unwrap().preconditioner_workspace_bytes = Some(budget);
        let estimate = super::accepted_artifacts::preflight_frequency_response_artifact_resources(
            &coupled, Default::default(),
        ).unwrap();
        assert_eq!(estimate.bernstein_solver_reserved_bytes, mixed_minimum + budget);
        let abi = super::native_driven_response_solver_abi_options(coupled.solver_policy.as_ref(), None);
        assert_eq!(abi.preconditioner_workspace_bytes, Some(budget));
        coupled.solver_policy.as_mut().unwrap().preconditioner_workspace_bytes = Some(0);
        assert!(super::accepted_artifacts::preflight_frequency_response_artifact_resources(
            &coupled, Default::default(),
        ).is_err());
    }
    assert!(super::frequency_response_solver_method_rejection_reason(&plan).is_none());
    let payload = super::build_native_production_cpu_payload(&plan).unwrap();
    let map = payload.bernstein_transfer.as_ref().unwrap();
    let edges = &map.edges;
    assert_eq!(edges.len(), 9);
    assert_eq!(payload.magnetic_node_indices, default.magnetic_node_indices);
    let space = crate::native_fem::p2_magnetization_space(&plan.mesh).unwrap();
    assert_eq!(map.map_sha256, space.map_sha256);
    for (&[a,b], &global) in edges.iter().zip(&payload.magnetic_node_indices[5..]) {
        let expected = space.edge_vertices[global - space.vertex_count];
        assert_eq!([payload.magnetic_node_indices[a as usize] as u32,
                    payload.magnetic_node_indices[b as usize] as u32], expected);
    }
    let mut unsupported = plan.clone();
    unsupported.solver_policy.as_mut().unwrap().preconditioner = Some(Pc::BernsteinPoissonRas);
    assert_eq!(super::frequency_response_preconditioner_abi_code(Pc::BernsteinPoissonRas), 8);
    assert_eq!(super::frequency_response_preconditioner_abi_code(Pc::BernsteinPoissonFp32), 9);
    assert!(super::frequency_response_solver_method_rejection_reason(&unsupported)
        .unwrap().contains("bernstein_poisson_ras"));
    unsupported.solver_policy.as_mut().unwrap().preconditioner = Some(Pc::BernsteinPoisson);
    assert!(super::frequency_response_solver_method_rejection_reason(&unsupported)
        .unwrap().contains("one uniform magnetic material"));
    unsupported = plan.clone();
    unsupported.fe_order = 1;
    assert!(super::frequency_response_solver_method_rejection_reason(&unsupported).is_some());
    unsupported = plan.clone();
    unsupported.requested_device = fullmag_ir::ExecutionDevice::Gpu;
    assert!(super::frequency_response_solver_method_rejection_reason(&unsupported).is_some());
    unsupported = plan.clone();
    unsupported.frequencies_hz.values_hz.push(15e9);
    assert!(super::frequency_response_solver_method_rejection_reason(&unsupported).is_some());

    // Exercise the same independently validated 13-cell reference before
    // changing any public DG0 admission policy.
    let root = tempfile::tempdir().unwrap();
    let run = super::try_execute_fem_frequency_response_native_production_cpu(
        &plan, None, Some(false), root.path(), None, &mut None, &None,
    ).expect("explicit Bernstein two-level native solve");
    assert_eq!(run.result.status, crate::types::RunStatus::Completed);
    let read = |file: &str| -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(root.path().join(file)).unwrap()).unwrap()
    };
    let diagnostics = read("response/diagnostics/solver.v1.json");
    assert_eq!(diagnostics["requested_solver_preconditioner"], "bernstein_two_level");
    assert_eq!(diagnostics["resolved_solver_preconditioner"], "bernstein_p2_p1_gs_right");
    assert_eq!(diagnostics["preconditioning_side"], "right");
    assert_eq!(diagnostics["bernstein_coarse_vertices"], 5);
    assert_eq!(diagnostics["bernstein_active_edges"], 9);
    assert!(diagnostics["right_preconditioner_apply_count"].as_u64().unwrap() > 0);
    let point = read("response/frequency_points/frequency_0000.json");
    assert!(point["relative_residual_l2_norm"].as_f64().unwrap() <= 1e-11);
    let chi = &point["susceptibility_tensor"][0];
    let actual = C::new(chi[0].as_f64().unwrap(), chi[1].as_f64().unwrap());
    let expected = C::new(fixture.chi[0], fixture.chi[1]);
    assert!((actual-expected).norm() <= 2e-7*expected.norm());
    let power = point["absorbed_power_density"].as_f64().unwrap();
    assert!((power/fixture.power - 1.).abs() <= 5e-6);
}

#[test]
fn bernstein_two_level_rejects_missing_or_inconsistent_execution_proof() {
    use fullmag_ir::FrequencyResponsePreconditionerIR as Pc;
    let mut d = serde_json::json!({
        "requested_execution_lane": "production_cpu",
        "krylov_solver": "gmres",
        "requested_solver_preconditioner": "bernstein_two_level",
        "krylov_preconditioner_kind": "bernstein_p2_p1_gs_right",
        "krylov_preconditioner_setup_status": "ok",
        "krylov_preconditioner_applied": true,
        "right_preconditioner_apply_count": 8,
        "preconditioning_side": "right",
        "bernstein_coarse_vertices": 4,
        "bernstein_active_edges": 6,
        "validation_fallback_used": false,
    });
    let check = |value: &serde_json::Value| {
        let json = value.to_string();
        let mut runtime = super::resolve_native_frequency_response_solver_provenance(
            &json, "production_cpu_host_gmres",
        );
        super::verify_bernstein_two_level_provenance(&mut runtime, &json, 10, 6, Pc::BernsteinTwoLevel, None)
    };
    let coupled = |value: &serde_json::Value| {
        let json = value.to_string();
        let mut runtime = super::resolve_native_frequency_response_solver_provenance(
            &json, "production_cpu_host_gmres",
        );
        super::verify_bernstein_two_level_provenance(&mut runtime, &json, 10, 6, Pc::BernsteinPoisson, None)
    };
    assert!(check(&d).is_ok());
    assert!(coupled(&d).is_err());
    let mut v5 = d.clone();
    v5["requested_solver_preconditioner"] = "bernstein_poisson".into();
    v5["krylov_preconditioner_kind"] = "bernstein_poisson_right".into();
    assert!(coupled(&v5).is_err());
    v5["bernstein_poisson_free_dofs"] = 20.into();
    v5["bernstein_poisson_coarse_dofs"] = 7.into();
    v5["bernstein_poisson_workspace_bytes"] = 16384.into();
    v5["bernstein_poisson_budget_bytes"] = (5u64 << 30).into();
    assert!(coupled(&v5).is_ok());
    assert!(check(&v5).is_err());
    let ras = |value: &serde_json::Value| {
        let json = value.to_string();
        let mut runtime = super::resolve_native_frequency_response_solver_provenance(
            &json, "production_cpu_host_gmres",
        );
        super::verify_bernstein_two_level_provenance(&mut runtime, &json, 10, 6, Pc::BernsteinPoissonRas, None)
    };
    assert!(ras(&v5).is_err());
    let global = |value: &serde_json::Value, budget| {
        let json = value.to_string();
        let mut runtime = super::resolve_native_frequency_response_solver_provenance(
            &json, "production_cpu_host_gmres",
        );
        super::verify_bernstein_two_level_provenance(
            &mut runtime, &json, 10, 6, Pc::BernsteinPoissonFp32, budget,
        )
    };
    let mut direct = v5.clone();
    direct["requested_solver_preconditioner"] = "bernstein_poisson_fp32".into();
    direct["krylov_preconditioner_kind"] = "bernstein_poisson_fp32_right".into();
    assert!(global(&direct, None).is_err());
    let limit = 28u64 << 30;
    direct["bernstein_poisson_budget_bytes"] = limit.into();
    direct["bernstein_fp32_factor_count"] = 1.into();
    direct["bernstein_fp32_apply_count"] = 8.into();
    direct["bernstein_fp32_dofs"] = 40.into();
    direct["bernstein_fp32_factor_bytes"] = 4096.into();
    direct["bernstein_fp32_peak_estimate_bytes"] = (6u64 << 30).into();
    assert!(global(&direct, Some(limit)).is_ok());
    assert!(global(&direct, None).is_err());
    for (key, wrong) in [
        ("bernstein_fp32_factor_count", 2),
        ("bernstein_fp32_apply_count", 7),
        ("bernstein_fp32_dofs", 39),
        ("bernstein_fp32_factor_bytes", 16385),
        ("bernstein_fp32_peak_estimate_bytes", 16383),
        ("bernstein_fp32_peak_estimate_bytes", limit + 1),
        ("bernstein_poisson_budget_bytes", limit - 1),
        ("bernstein_ras_parts", 1),
    ] {
        let mut tampered = direct.clone();
        tampered[key] = wrong.into();
        assert!(global(&tampered, Some(limit)).is_err(), "{key}");
    }
    let mut stale = v5.clone();
    stale["bernstein_fp32_factor_count"] = 1.into();
    assert!(coupled(&stale).is_err());
    let mut patch = v5.clone();
    patch["requested_solver_preconditioner"] = "bernstein_poisson_ras".into();
    patch["krylov_preconditioner_kind"] = "bernstein_poisson_ras_right".into();
    assert!(ras(&patch).is_err());
    patch["bernstein_ras_parts"] = 1.into();
    patch["bernstein_ras_max_dofs"] = 40.into();
    assert!(ras(&patch).is_err());
    patch["bernstein_ras_cached_parts"] = 1.into();
    patch["bernstein_ras_refactor_count"] = 0.into();
    patch["bernstein_ras_peak_estimate_bytes"] = 32768.into();
    assert!(ras(&patch).is_ok());
    for (key, wrong) in [
        ("bernstein_ras_cached_parts", 2u64),
        ("bernstein_ras_refactor_count", 1),
        ("bernstein_ras_peak_estimate_bytes", 16383),
        ("bernstein_ras_peak_estimate_bytes", (5 << 30) + 1),
    ] {
        let mut bad = patch.clone();
        bad[key] = wrong.into();
        assert!(ras(&bad).is_err(), "{key}");
        let mut leaked = v5.clone();
        leaked[key] = patch[key].clone();
        assert!(coupled(&leaked).is_err(), "{key}");
        let mut stale = d.clone();
        stale[key] = patch[key].clone();
        assert!(check(&stale).is_err(), "{key}");
    }
    let mut streamed = patch.clone();
    streamed["bernstein_ras_cached_parts"] = 0.into();
    assert!(ras(&streamed).is_err());
    streamed["bernstein_ras_refactor_count"] = 8.into();
    assert!(ras(&streamed).is_ok());
    streamed["bernstein_ras_refactor_count"] = 7.into();
    assert!(ras(&streamed).is_err());
    assert!(coupled(&patch).is_err());
    patch["bernstein_ras_max_dofs"] = 41.into();
    assert!(ras(&patch).is_err());
    v5["bernstein_poisson_coarse_dofs"] = 21.into();
    assert!(coupled(&v5).is_err());
    assert!(check(&serde_json::json!({})).is_err());
    d["bernstein_active_edges"] = 5.into();
    assert!(check(&d).is_err());
    d["bernstein_active_edges"] = 6.into();
    d["krylov_preconditioner_applied"] = false.into();
    assert!(check(&d).is_err());
    d["krylov_preconditioner_applied"] = true.into();
    d["right_preconditioner_apply_count"] = 0.into();
    assert!(check(&d).is_err());
    d["right_preconditioner_apply_count"] = 8.into();
    d["validation_fallback_used"] = true.into();
    assert!(check(&d).is_err());
}

#[test]
fn bernstein_two_level_compacts_air_holes_without_reordering_mfem_edges() {
    // Air-only index 1 and edge (0,1) are both absent from the active rows.
    let mut space = crate::native_fem::P2MagnetizationSpace {
        vertex_count: 5,
        edge_vertices: vec![[2,4], [0,1], [0,3], [0,4], [3,4], [0,2], [2,3]],
        edge_dofs: Vec::new(),
        coordinates: Vec::new(),
        active: Vec::new(),
        map_sha256: String::new(),
    };
    let ids = [0,2,3,4,5,7,8,9,10,11];
    let compact = super::compact_node_index_map(12, &ids).unwrap();
    let pairs = super::open_p2::compact_bernstein_edges(&space, &ids, &compact).unwrap();
    assert_eq!(pairs, [[1,3], [0,2], [0,3], [2,3], [0,1], [1,2]]);
    space.edge_vertices[0][0] = 1;
    assert!(super::open_p2::compact_bernstein_edges(&space, &ids, &compact).is_none());
}
