use std::f64::consts::PI;

use fullmag_runner::texture_support::{
    extract_fdm_plaquette_support, extract_fem_tet4_p1_plane_cut_support,
    FemCarrierDiscretization, FemTet4SupportInput, FdmGridSupportInput, OrientedSupportPlane,
    TextureSupportError,
};

/// Analytic Néel skyrmion profile centered at `(cx, cy)` with radius `r0`:
/// `m = +e_z` at infinity, `m = -e_z` at core `(cx, cy)` -> topological charge `Q = -1` on `xy (+z)`.
fn neel_skyrmion_vector(x: f64, y: f64, cx: f64, cy: f64, r0: f64) -> [f64; 3] {
    let dx = x - cx;
    let dy = y - cy;
    let r = dx.hypot(dy);
    // Smooth stereographic profile: theta(0) = pi, theta(inf) -> 0
    let u = r / r0;
    let cos_theta = (u * u - 1.0) / (u * u + 1.0);
    let sin_theta = (2.0 * u) / (u * u + 1.0);
    let (ux, uy) = if r > 1.0e-18 {
        (dx / r, dy / r)
    } else {
        (1.0, 0.0)
    };
    [sin_theta * ux, sin_theta * uy, cos_theta]
}

#[test]
fn fdm_four_corner_plaquette_ownership_isolates_adjacent_disks_voids_and_holes() {
    // 64 x 32 x 1 grid (cell = 2 nm -> 128 nm x 64 nm):
    // - disk_a occupies x in [0, 64 nm) (ix in 0..32) with an interior 4x4 hole at (8..12, 8..12)
    //   and a skyrmion (Q ~= -1) at (36 nm, 32 nm) (away from the hole).
    // - disk_b touches disk_a directly at ix = 32 (x in [64 nm, 128 nm)) with an opposite skyrmion
    //   polarized up at core (m -> -m => Q ~= +1) at (96 nm, 32 nm).
    // - corners outside disks are vacuum (`None`).
    let nx = 64usize;
    let ny = 32usize;
    let h = 2.0e-9;
    let mut m = Vec::with_capacity(nx * ny);
    let mut owners: Vec<Option<&str>> = Vec::with_capacity(nx * ny);

    for iy in 0..ny {
        let y = (iy as f64 + 0.5) * h;
        for ix in 0..nx {
            let x = (ix as f64 + 0.5) * h;
            let in_hole = (4..7).contains(&ix) && (4..7).contains(&iy);
            if in_hole || iy == 0 || iy == ny - 1 {
                owners.push(None);
                m.push([0.0, 0.0, 0.0]); // zero norm in void/hole must NEVER contaminate owned plaquettes!
            } else if ix < 32 {
                owners.push(Some("disk_a"));
                m.push(neel_skyrmion_vector(x, y, 38.0e-9, 32.0e-9, 6.0e-9));
            } else {
                owners.push(Some("disk_b"));
                let v = neel_skyrmion_vector(x, y, 96.0e-9, 32.0e-9, 6.0e-9);
                m.push([-v[0], -v[1], -v[2]]);
            }
        }
    }

    let support_a = extract_fdm_plaquette_support(FdmGridSupportInput {
        grid: [nx, ny, 1],
        origin_m: [0.0, 0.0, 0.0],
        cell_size_m: [h, h, h],
        magnetization: &m,
        cell_object_ids: &owners,
        target_object_id: "disk_a",
        plane: OrientedSupportPlane::Xy,
        flip_normal: false,
        layer_index: Some(0),
        roi_uv_bounds_m: None,
        mesh_revision: 1,
    })
    .expect("disk_a support must extract without touching void zeros or disk_b");

    let support_b = extract_fdm_plaquette_support(FdmGridSupportInput {
        grid: [nx, ny, 1],
        origin_m: [0.0, 0.0, 0.0],
        cell_size_m: [h, h, h],
        magnetization: &m,
        cell_object_ids: &owners,
        target_object_id: "disk_b",
        plane: OrientedSupportPlane::Xy,
        flip_normal: false,
        layer_index: Some(0),
        roi_uv_bounds_m: None,
        mesh_revision: 1,
    })
    .expect("disk_b support must extract cleanly");

    // No vertex of disk_a may cross x = 64 nm (the interface with disk_b)
    assert!(support_a.points_world_m.iter().all(|p| p[0] < 64.0e-9));
    assert!(support_b.points_world_m.iter().all(|p| p[0] > 64.0e-9));
    // Interior hole produces 2 boundary loops on disk_a (outer perimeter + inner hole perimeter)
    assert_eq!(support_a.topology.connected_component_count, 1);
    assert_eq!(support_a.topology.boundary_loop_count, 2);
    assert_eq!(support_b.topology.boundary_loop_count, 1);

    // Charges are strictly separated (disk_a ~ -1, disk_b ~ +1) and signed moment centers match each core
    assert!(
        (support_a.charge - (-1.0)).abs() < 0.08,
        "expected Q_a ~= -1, got {}",
        support_a.charge
    );
    assert!(
        (support_b.charge - 1.0).abs() < 0.08,
        "expected Q_b ~= +1, got {}",
        support_b.charge
    );
    let center_a = support_a.signed_moment_center_uv_m.expect("center_a");
    let center_b = support_b.signed_moment_center_uv_m.expect("center_b");
    assert!((center_a[0] - 38.0e-9).abs() < 1.5 * h);
    assert!((center_b[0] - 96.0e-9).abs() < 1.5 * h);

    // Reversing viewing orientation (+n -> -n) flips the sign of Q without changing physical world coordinates
    let support_a_flipped = extract_fdm_plaquette_support(FdmGridSupportInput {
        grid: [nx, ny, 1],
        origin_m: [0.0, 0.0, 0.0],
        cell_size_m: [h, h, h],
        magnetization: &m,
        cell_object_ids: &owners,
        target_object_id: "disk_a",
        plane: OrientedSupportPlane::Xy,
        flip_normal: true,
        layer_index: Some(0),
        roi_uv_bounds_m: None,
        mesh_revision: 1,
    })
    .unwrap();
    assert!(
        (support_a_flipped.charge + support_a.charge).abs() < 1.0e-12,
        "reversing normal must negate topological charge exactly"
    );
}

/// Subdivide a hexahedral cell `(x0..x1, y0..y1, z0..z1)` into 6 conforming Kuhn tetrahedra.
fn push_kuhn_hex_tets(v: [u32; 8], out: &mut Vec<[u32; 4]>) {
    // v = [000, 100, 010, 110, 001, 101, 011, 111]
    let [v000, v100, v010, v110, v001, v101, v011, v111] = v;
    out.extend_from_slice(&[
        [v000, v100, v110, v111],
        [v000, v110, v010, v111],
        [v000, v010, v011, v111],
        [v000, v011, v001, v111],
        [v000, v001, v101, v111],
        [v000, v101, v100, v111],
    ]);
}

#[test]
fn fem_tet4_p1_plane_cut_handles_nonuniform_mesh_adjacent_objects_local_numbering_and_rejects_prism6_or_stale_revision(
) {
    // Nonuniform 3D coordinate grid (finer near the skyrmion core at x=40 nm, y=40 nm)
    let build_axis = |n: usize, span: f64, center: f64| -> Vec<f64> {
        (0..=n)
            .map(|i| {
                let s = (i as f64) / (n as f64) * 2.0 - 1.0; // [-1, 1]
                // Smooth nonuniform clustering around center
                let warped = 0.7 * s + 0.3 * s.powi(3);
                center + 0.5 * span * warped
            })
            .collect()
    };
    let xs_a = build_axis(22, 80.0e-9, 40.0e-9); // [0, 80 nm]
    let xs_b: Vec<f64> = (1..=8)
        .map(|i| 80.0e-9 + (i as f64) * 5.0e-9)
        .collect(); // adjacent disk_b [80, 120 nm] sharing x = 80 nm boundary nodes!
    let mut xs = xs_a.clone();
    xs.extend_from_slice(&xs_b);
    let ys = build_axis(22, 80.0e-9, 40.0e-9);
    let zs = [0.0, 4.0e-9, 10.0e-9]; // nonuniform z layers; cut at z = 5 nm intersects upper layer

    let nx_nodes = xs.len();
    let ny_nodes = ys.len();
    let nz_nodes = zs.len();

    let node_id = |ix: usize, iy: usize, iz: usize| -> u32 {
        ((iz * ny_nodes + iy) * nx_nodes + ix) as u32
    };

    let mut nodes = Vec::with_capacity(nx_nodes * ny_nodes * nz_nodes);
    let mut mag = Vec::with_capacity(nx_nodes * ny_nodes * nz_nodes);
    for &z in &zs {
        for &y in &ys {
            for &x in &xs {
                nodes.push([x, y, z]);
                if x <= 80.0e-9 + 1.0e-15 {
                    mag.push(neel_skyrmion_vector(x, y, 40.0e-9, 40.0e-9, 8.0e-9));
                } else {
                    // Uniform -z in disk_b; must not leak into disk_a!
                    mag.push([0.0, 0.0, -1.0]);
                }
            }
        }
    }

    let mut elements = Vec::new();
    let mut owners: Vec<Option<&str>> = Vec::new();
    for iz in 0..(nz_nodes - 1) {
        for iy in 0..(ny_nodes - 1) {
            for ix in 0..(nx_nodes - 1) {
                // Carve an interior hole in disk_a at (ix in 2..4, iy in 2..4)
                if (2..4).contains(&ix) && (2..4).contains(&iy) {
                    continue;
                }
                let owner = if ix < xs_a.len() - 1 {
                    Some("disk_a")
                } else {
                    Some("disk_b")
                };
                let hex = [
                    node_id(ix, iy, iz),
                    node_id(ix + 1, iy, iz),
                    node_id(ix, iy + 1, iz),
                    node_id(ix + 1, iy + 1, iz),
                    node_id(ix, iy, iz + 1),
                    node_id(ix + 1, iy, iz + 1),
                    node_id(ix, iy + 1, iz + 1),
                    node_id(ix + 1, iy + 1, iz + 1),
                ];
                let before = elements.len();
                push_kuhn_hex_tets(hex, &mut elements);
                owners.extend(std::iter::repeat_n(owner, elements.len() - before));
            }
        }
    }

    // 1. Cut at z = 5.5 nm (general interior barycentric plane cut) and at z = 4.0 nm (exact mesh node plane!)
    for cut_z in [5.5e-9, 4.0e-9] {
        let support = extract_fem_tet4_p1_plane_cut_support(FemTet4SupportInput {
            discretization: FemCarrierDiscretization::Tet4P1,
            mesh_revision: 42,
            expected_mesh_revision: Some(42),
            nodes_world_m: &nodes,
            magnetization: &mag,
            elements: &elements,
            element_object_ids: &owners,
            local_to_global_node_ids: None,
            target_object_id: "disk_a",
            plane: OrientedSupportPlane::Xy,
            flip_normal: false,
            slice_coordinate_m: Some(cut_z),
            roi_uv_bounds_m: None,
        })
        .unwrap_or_else(|e| panic!("FEM cut at z={cut_z} failed: {e}"));

        // Manifold check: zero cracks, zero non-manifold edges, 2 boundary loops (outer + hole), exact area = 80x80 nm^2 - hole area
        assert_eq!(support.topology.nonmanifold_edge_count, 0);
        assert_eq!(support.topology.orientation_mismatch_count, 0);
        assert_eq!(support.topology.connected_component_count, 1);
        assert_eq!(support.topology.boundary_loop_count, 2);
        let hole_area = (xs[4] - xs[2]) * (ys[4] - ys[2]);
        let expected_area = 80.0e-9 * 80.0e-9 - hole_area;
        assert!(
            (support.total_area_m2 - expected_area).abs() <= 1.0e-12 * expected_area,
            "cut area {} != expected {}",
            support.total_area_m2,
            expected_area
        );
        assert!(
            (support.charge - (-1.0)).abs() < 0.08,
            "FEM Tet4 P1 skyrmion charge at z={cut_z} should be ~ -1, got {}",
            support.charge
        );

        // Compare against comparable FDM grid on the same 80x80 nm physical domain -> agreement within discretization convergence!
        let fdm_n = 32usize;
        let fdm_h = 80.0e-9 / (fdm_n as f64);
        let mut fdm_m = Vec::with_capacity(fdm_n * fdm_n);
        let fdm_owners = vec![Some("disk_a"); fdm_n * fdm_n];
        for iy in 0..fdm_n {
            for ix in 0..fdm_n {
                fdm_m.push(neel_skyrmion_vector(
                    (ix as f64 + 0.5) * fdm_h,
                    (iy as f64 + 0.5) * fdm_h,
                    40.0e-9,
                    40.0e-9,
                    8.0e-9,
                ));
            }
        }
        let fdm_support = extract_fdm_plaquette_support(FdmGridSupportInput {
            grid: [fdm_n, fdm_n, 1],
            origin_m: [0.0, 0.0, 0.0],
            cell_size_m: [fdm_h, fdm_h, fdm_h],
            magnetization: &fdm_m,
            cell_object_ids: &fdm_owners,
            target_object_id: "disk_a",
            plane: OrientedSupportPlane::Xy,
            flip_normal: false,
            layer_index: Some(0),
            roi_uv_bounds_m: None,
            mesh_revision: 1,
        })
        .unwrap();
        assert!(
            (support.charge - fdm_support.charge).abs() < 0.05,
            "FEM Q ({}) and FDM Q ({}) must agree on analytic skyrmion",
            support.charge,
            fdm_support.charge
        );
    }

    // 2. Compact local node numbering (reversed node table + permuted local tet vertex order) must yield bit-identical Q!
    let total_nodes = nodes.len();
    let local_to_global: Vec<u32> = (0..total_nodes)
        .rev()
        .map(|g| g as u32)
        .collect();
    let local_nodes: Vec<[f64; 3]> = local_to_global
        .iter()
        .map(|&g| nodes[g as usize])
        .collect();
    let local_mag: Vec<[f64; 3]> = local_to_global
        .iter()
        .map(|&g| mag[g as usize])
        .collect();
    let global_to_local = |g: u32| -> u32 { (total_nodes - 1 - g as usize) as u32 };
    let permuted_local_elements: Vec<[u32; 4]> = elements
        .iter()
        .map(|tet| {
            [
                global_to_local(tet[2]),
                global_to_local(tet[0]),
                global_to_local(tet[3]),
                global_to_local(tet[1]),
            ]
        })
        .collect();

    let ref_cut = extract_fem_tet4_p1_plane_cut_support(FemTet4SupportInput {
        discretization: FemCarrierDiscretization::Tet4P1,
        mesh_revision: 42,
        expected_mesh_revision: Some(42),
        nodes_world_m: &nodes,
        magnetization: &mag,
        elements: &elements,
        element_object_ids: &owners,
        local_to_global_node_ids: None,
        target_object_id: "disk_a",
        plane: OrientedSupportPlane::Xy,
        flip_normal: false,
        slice_coordinate_m: Some(5.5e-9),
        roi_uv_bounds_m: None,
    })
    .unwrap();

    let local_cut = extract_fem_tet4_p1_plane_cut_support(FemTet4SupportInput {
        discretization: FemCarrierDiscretization::Tet4P1,
        mesh_revision: 42,
        expected_mesh_revision: Some(42),
        nodes_world_m: &local_nodes,
        magnetization: &local_mag,
        elements: &permuted_local_elements,
        element_object_ids: &owners,
        local_to_global_node_ids: Some(&local_to_global),
        target_object_id: "disk_a",
        plane: OrientedSupportPlane::Xy,
        flip_normal: false,
        slice_coordinate_m: Some(5.5e-9),
        roi_uv_bounds_m: None,
    })
    .unwrap();

    assert!(
        (ref_cut.charge - local_cut.charge).abs() <= 1.0e-12,
        "local node numbering must preserve Q within FP64 tolerance ({} vs {})",
        ref_cut.charge,
        local_cut.charge
    );

    // 3. Reversed plane orientation (+n -> -n) flips Q sign deterministically
    let flipped_cut = extract_fem_tet4_p1_plane_cut_support(FemTet4SupportInput {
        discretization: FemCarrierDiscretization::Tet4P1,
        mesh_revision: 42,
        expected_mesh_revision: Some(42),
        nodes_world_m: &nodes,
        magnetization: &mag,
        elements: &elements,
        element_object_ids: &owners,
        local_to_global_node_ids: None,
        target_object_id: "disk_a",
        plane: OrientedSupportPlane::Xy,
        flip_normal: true,
        slice_coordinate_m: Some(5.5e-9),
        roi_uv_bounds_m: None,
    })
    .unwrap();
    assert!((flipped_cut.charge + ref_cut.charge).abs() <= 1.0e-12);
    // Also verify canonical xz frame normal is -y so (u x v) . n = +1
    let (_, _, xz_n) = OrientedSupportPlane::Xz.canonical_frame(false);
    assert_eq!(xz_n, [0.0, -1.0, 0.0]);
    let _ = PI;

    // 4. Mesh revision change must fail closed
    assert!(matches!(
        extract_fem_tet4_p1_plane_cut_support(FemTet4SupportInput {
            discretization: FemCarrierDiscretization::Tet4P1,
            mesh_revision: 43,
            expected_mesh_revision: Some(42),
            nodes_world_m: &nodes,
            magnetization: &mag,
            elements: &elements,
            element_object_ids: &owners,
            local_to_global_node_ids: None,
            target_object_id: "disk_a",
            plane: OrientedSupportPlane::Xy,
            flip_normal: false,
            slice_coordinate_m: Some(5.5e-9),
            roi_uv_bounds_m: None,
        }),
        Err(TextureSupportError::MeshRevisionMismatch {
            expected: 42,
            actual: 43
        })
    ));

    // 5. Prism6 and higher-order elements must fail closed rather than falling back to rasterization
    for unsupported in [
        FemCarrierDiscretization::Prism6P1,
        FemCarrierDiscretization::Tet10P2,
        FemCarrierDiscretization::HigherOrder { fe_order: 2 },
    ] {
        assert!(matches!(
            extract_fem_tet4_p1_plane_cut_support(FemTet4SupportInput {
                discretization: unsupported,
                mesh_revision: 42,
                expected_mesh_revision: Some(42),
                nodes_world_m: &nodes,
                magnetization: &mag,
                elements: &elements,
                element_object_ids: &owners,
                local_to_global_node_ids: None,
                target_object_id: "disk_a",
                plane: OrientedSupportPlane::Xy,
                flip_normal: false,
                slice_coordinate_m: Some(5.5e-9),
                roi_uv_bounds_m: None,
            }),
            Err(TextureSupportError::UnsupportedDiscretization { .. })
        ));
    }
}
