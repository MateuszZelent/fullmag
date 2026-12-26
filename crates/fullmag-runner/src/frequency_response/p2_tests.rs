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
#[test]
fn mapped_rf_excludes_conductor_cells_from_mass_and_drive() {
    use fullmag_ir::{FemMeshPartIR, FemMeshPartRole, FemMeshPartSelector as Selector};
    let mut plan = one_tet();
    let h = plan.mesh.nodes[1][0];
    plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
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
        let op = super::build_native_production_cpu_payload(&plan).expect("mapped magnetic subset");
        let volumes = op.observable_node_volumes_m3.as_ref().unwrap();
        assert_eq!(volumes.len(), if order == 1 { 4 } else { 10 });
        assert!((volumes.iter().sum::<f64>() / h.powi(3) - 0.2).abs() < 1e-13);
        assert!((op.field_norm_sq_a2_m.unwrap() / (h.powi(3)*op.drive_norm.powi(2)) - 0.2).abs() < 1e-13);
        let mut invalid = plan.clone();
        invalid.mesh_parts[0].element_selector = Selector::ElementRange { start: 1, count: 4 };
        assert!(super::build_native_production_cpu_payload(&invalid).is_none());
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
