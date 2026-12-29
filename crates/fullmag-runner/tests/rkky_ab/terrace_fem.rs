use fullmag_ir::*;
use std::collections::{BTreeMap, BTreeSet};

const U: f64 = 1e-9;
fn area(nodes: &[[f64; 3]], t: [u32; 3]) -> f64 {
    let a = nodes[t[0] as usize];
    let b = nodes[t[1] as usize];
    let c = nodes[t[2] as usize];
    let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    ((u[1] * v[2] - u[2] * v[1]).powi(2)
        + (u[2] * v[0] - u[0] * v[2]).powi(2)
        + (u[0] * v[1] - u[1] * v[0]).powi(2))
    .sqrt()
        / 2.
}
fn faces(t: FemCellTypeIR) -> &'static [&'static [usize]] {
    match t {
        FemCellTypeIR::Tet4 => &[&[0, 1, 2], &[0, 1, 3], &[0, 2, 3], &[1, 2, 3]],
        FemCellTypeIR::Pyramid5 => &[
            &[0, 3, 2, 1],
            &[0, 1, 4],
            &[1, 2, 4],
            &[2, 3, 4],
            &[3, 0, 4],
        ],
        FemCellTypeIR::Prism6 => &[
            &[0, 1, 2],
            &[3, 5, 4],
            &[0, 3, 4, 1],
            &[1, 4, 5, 2],
            &[2, 5, 3, 0],
        ],
        _ => unreachable!(),
    }
}
fn key(v: &[u32]) -> Vec<u32> {
    let mut k = v.to_vec();
    k.sort_unstable();
    k
}
fn add_cell(
    mesh: &mut MeshIR,
    ty: FemCellTypeIR,
    ids: &[u32],
    marker: u32,
    part: FemCellMeshPartIR,
) {
    let pts: Vec<_> = ids.iter().map(|&i| mesh.nodes[i as usize]).collect();
    assert!(cell_jacobian_determinants(ty, &pts).iter().all(|v| *v > 0.));
    mesh.cells.types.push(ty);
    mesh.cells.nodes.extend_from_slice(ids);
    mesh.cells.offsets.push(mesh.cells.nodes.len() as u32);
    mesh.cells
        .global_ordinals
        .push(mesh.element_markers.len() as u64);
    mesh.cells.mesh_parts.push(part);
    mesh.element_markers.push(marker);
}
fn orient(mesh: &MeshIR, ty: FemCellTypeIR, mut ids: Vec<u32>) -> Vec<u32> {
    let pts: Vec<_> = ids.iter().map(|&i| mesh.nodes[i as usize]).collect();
    if cell_jacobian_determinants(ty, &pts)[0] < 0. {
        if ty == FemCellTypeIR::Pyramid5 {
            ids.swap(1, 3);
        } else {
            ids.swap(1, 2);
        }
    }
    ids
}
fn facet(mesh: &mut MeshIR, ids: &[u32], role: FemFacetRoleIR, marker: u32) -> u64 {
    let ord = mesh.boundary_markers.len() as u64;
    mesh.facets.types.push(if ids.len() == 3 {
        FemFacetTypeIR::Tri3
    } else {
        FemFacetTypeIR::Quad4
    });
    mesh.facets.roles.push(role);
    mesh.facets.nodes.extend_from_slice(ids);
    mesh.facets.offsets.push(mesh.facets.nodes.len() as u32);
    mesh.facets.global_ordinals.push(ord);
    mesh.boundary_markers.push(marker);
    ord
}

pub(super) fn build(
    p: &mut ProblemIR,
    n: usize,
    rough: bool,
    demag: bool,
    wide: bool,
) -> (ExecutionPlanIR, Vec<[f64; 2]>) {
    assert!(matches!(n, 4 | 12));
    for entry in &mut p.geometry.entries {
        if let GeometryEntryIR::Translate { base, .. } = entry {
            if let GeometryEntryIR::Box { size, .. } = base.as_mut() {
                size[0] = 20. * U;
                size[1] = 20. * U;
            }
        }
    }
    if demag {
        let gpu = p.problem_meta.runtime_metadata["runtime_selection"]["device"] != "cpu";
        let mut policy = serde_json::json!({"rtol":1e-12});
        if gpu {
            policy["gpu_strategy"] = serde_json::json!("cudss");
        }
        let hints = p.backend_policy.discretization_hints.as_mut().unwrap();
        hints.fem = Some(
            serde_json::from_value(serde_json::json!({
                "order":1, "hmax": 20.0*U/n as f64, "demag_solver_policy":policy
            }))
            .unwrap(),
        );
        p.energy_terms.push(EnergyTermIR::Demag {
            realization: RequestedFemDemagIR::PoissonRobin,
        });
    }
    let mut mesh = MeshIR {
        quadratic_geometry: None,
        mesh_name: "terrace_structured_operator_fixture".into(),
        nodes: vec![],
        cells: FemConnectivityIR {
            types: vec![],
            offsets: vec![0],
            nodes: vec![],
            global_ordinals: vec![],
            mesh_parts: vec![],
        },
        element_markers: vec![],
        facets: FemFacetConnectivityIR {
            types: vec![],
            roles: vec![],
            offsets: vec![0],
            nodes: vec![],
            global_ordinals: vec![],
        },
        boundary_markers: vec![],
        periodic_boundary_pairs: vec![],
        periodic_node_pairs: vec![],
        per_domain_quality: Default::default(),
    };
    let mut xy = Vec::new();
    let margins: &[f64] = if wide && n == 12 {
        &[40., 32., 24., 12., 6., 3., 1.3]
    } else if wide {
        &[40., 24., 12., 4.]
    } else if n == 12 {
        &[24., 12., 6., 3., 1.3]
    } else {
        &[24., 12., 4.]
    };
    for &d in margins {
        xy.push((-10. - d) * U);
    }
    for i in 0..=n {
        let x = -10. + 20. * i as f64 / n as f64;
        let x = if n == 12 {
            let k = i.abs_diff(n / 2);
            x.signum() * [0., 2.4, 4.2, 5., 5.8, 8.5, 10.][k]
        } else {
            x
        };
        xy.push(x * U);
    }
    for &d in margins.iter().rev() {
        xy.push((10. + d) * U);
    }
    let mut zs = Vec::new();
    for &d in margins {
        zs.push(-d * U);
    }
    for z in [
        0., 1., 3., 6., 9., 12., 15., 18., 21., 24., 27., 30., 31., 31.48, 32.48, 34.48, 37.48,
        40.48, 43.48, 46.48, 49.48, 52.48, 55.48, 58.48, 61.48, 62.48,
    ] {
        zs.push(z * U);
    }
    if n == 12 {
        for z in [2., 28., 29., 29.5, 30.5, 31.98, 32.98, 33.48, 59.48, 60.48] {
            zs.push(z * U);
        }
    }
    for &d in margins.iter().rev() {
        zs.push((62.48 + d) * U);
    }
    zs.sort_by(f64::total_cmp);
    zs.dedup_by(|a, b| (*a - *b).abs() < 1e-20);
    let s = xy.len();
    let idx = |i: usize, j: usize, k: usize| ((k * s + j) * s + i) as u32;
    // Do not continue the sub-nm interface slices through the entire
    // exterior. Grade to regular spacing in the first lateral air ring.
    let first = margins.len();
    let last = zs.len() - 1 - first;
    for (k, &z) in zs.iter().enumerate() {
        for &y in &xy {
            for &x in &xy {
                let height = if x.abs().max(y.abs()) > 10.1 * U && (first..=last).contains(&k) {
                    (k - first) as f64 * zs[last] / (last - first) as f64
                } else {
                    z
                };
                mesh.nodes.push([x, y, height]);
            }
        }
    }
    let mut cap_tags = BTreeMap::<Vec<u32>, u32>::new();
    let mut spacer_count = 0u64;
    let mut spacer_volume = 0.;
    let mut body_vol = [0.; 2];
    for k in 0..zs.len() - 1 {
        for j in 0..s - 1 {
            for i in 0..s - 1 {
                let x = (xy[i] + xy[i + 1]) / 2.;
                let y = (xy[j] + xy[j + 1]) / 2.;
                let inside = x.abs() < 10. * U && y.abs() < 10. * U;
                let shift = if rough && x.abs() < 5. * U && y.abs() < 5. * U {
                    U
                } else {
                    0.
                };
                let z = (zs[k] + zs[k + 1]) / 2.;
                let marker = if !inside {
                    0
                } else if z >= shift && z < (30. * U + shift) {
                    1
                } else if z >= (31.48 * U + shift) && z < (61.48 * U + shift) {
                    2
                } else {
                    0
                };
                let spacer = inside && z >= (30. * U + shift) && z < (31.48 * U + shift);
                let a = idx(i, j, k);
                let b = idx(i + 1, j, k);
                let c = idx(i + 1, j + 1, k);
                let d = idx(i, j + 1, k);
                let dz = zs[k + 1] - zs[k];
                let vol = (xy[i + 1] - xy[i]) * (xy[j + 1] - xy[j]) * dz / 2.;
                for tri in [[a, b, c], [a, c, d]] {
                    let up = tri.map(|v| v + (s * s) as u32);
                    let prism = [tri[0], tri[1], tri[2], up[0], up[1], up[2]];
                    if marker > 0 || spacer {
                        let part = if marker > 0 {
                            FemCellMeshPartIR::Magnetic
                        } else {
                            FemCellMeshPartIR::TransitionAir
                        };
                        add_cell(&mut mesh, FemCellTypeIR::Prism6, &prism, marker, part);
                        if marker > 0 {
                            body_vol[(marker - 1) as usize] += vol;
                        } else {
                            spacer_count += 1;
                            spacer_volume += vol;
                        }
                    } else if demag {
                        let far =
                            zs[k + 1] <= -12. * U + 1e-20 || zs[k] >= (62.48 + 12.) * U - 1e-20;
                        if far {
                            // A three-tet split with consistent diagonals. The sorted
                            // column ids select the same edge on every shared quad.
                            let mut columns = tri;
                            columns.sort_unstable();
                            let [a, b, c] = columns;
                            let h = (s * s) as u32;
                            for tet in [
                                [b, a, c, c + h],
                                [b, b + h, a, c + h],
                                [b + h, a, a + h, c + h],
                            ] {
                                let ids = orient(&mesh, FemCellTypeIR::Tet4, tet.to_vec());
                                add_cell(
                                    &mut mesh,
                                    FemCellTypeIR::Tet4,
                                    &ids,
                                    0,
                                    FemCellMeshPartIR::FarAir,
                                );
                            }
                            continue;
                        }
                        // Partition the transition brick once. The horizontal
                        // triangles match the adjacent prisms, vertical faces
                        // remain quadrilaterals, and there is no internal slit.
                        if tri[1] != b {
                            continue;
                        }
                        let h = (s * s) as u32;
                        // The z grid grades laterally. Anchor the center on
                        // the common diagonal of both triangulated sections.
                        let center = std::array::from_fn(|q| {
                            [a, c, a + h, c + h]
                                .iter()
                                .map(|&v| mesh.nodes[v as usize][q])
                                .sum::<f64>()
                                / 4.
                        });
                        let mid = mesh.nodes.len() as u32;
                        mesh.nodes.push(center);
                        let part = FemCellMeshPartIR::TransitionAir;
                        for z in [0, h] {
                            for tet in [[b + z, c + z, a + z, mid], [d + z, a + z, c + z, mid]] {
                                let ids = orient(&mesh, FemCellTypeIR::Tet4, tet.to_vec());
                                add_cell(&mut mesh, FemCellTypeIR::Tet4, &ids, 0, part);
                            }
                        }
                        for [u, v] in [[a, b], [b, c], [c, d], [d, a]] {
                            let ids = orient(
                                &mesh,
                                FemCellTypeIR::Pyramid5,
                                vec![u, v, v + h, u + h, mid],
                            );
                            add_cell(&mut mesh, FemCellTypeIR::Pyramid5, &ids, 0, part);
                        }
                    }
                }
            }
        }
    }
    // Index faces by their actual node identities to derive all boundary evidence.
    let mut adj = BTreeMap::<Vec<u32>, Vec<(Vec<u32>, u32, FemCellMeshPartIR)>>::new();
    for (ci, &ty) in mesh.cells.types.iter().enumerate() {
        let ids = mesh.cells.item_nodes(ci).unwrap();
        for f in faces(ty) {
            let ordered: Vec<_> = f.iter().map(|&v| ids[v]).collect();
            adj.entry(key(&ordered)).or_default().push((
                ordered,
                mesh.element_markers[ci],
                mesh.cells.mesh_parts[ci],
            ));
        }
    }
    // Find paired horizontal FM/Ru faces directly from their physical coordinates.
    let mut lower = BTreeMap::<Vec<u32>, [u32; 3]>::new();
    let mut upper = BTreeMap::<Vec<u32>, [u32; 3]>::new();
    for (k, &z) in zs.iter().enumerate() {
        for j in 0..s - 1 {
            for i in 0..s - 1 {
                let x = (xy[i] + xy[i + 1]) / 2.;
                let y = (xy[j] + xy[j + 1]) / 2.;
                if x.abs() >= 10. * U || y.abs() >= 10. * U {
                    continue;
                }
                let shift = if rough && x.abs() < 5. * U && y.abs() < 5. * U {
                    U
                } else {
                    0.
                };
                let is_lo = (z - (30. * U + shift)).abs() < 1e-20;
                let is_hi = (z - (31.48 * U + shift)).abs() < 1e-20;
                if !is_lo && !is_hi {
                    continue;
                }
                let a = idx(i, j, k);
                let b = idx(i + 1, j, k);
                let c = idx(i + 1, j + 1, k);
                let d = idx(i, j + 1, k);
                for t in [[a, b, c], [a, c, d]] {
                    cap_tags.insert(key(&t), if is_lo { 102 } else { 103 });
                    let xykey = key(&t.map(|v| v % (s * s) as u32));
                    if is_lo {
                        lower.insert(xykey, t);
                    } else {
                        upper.insert(xykey, t);
                    }
                }
            }
        }
    }
    let mut ords = BTreeMap::<Vec<u32>, u64>::new();
    let mut shell = 0u64;
    for (k, owners) in &adj {
        assert!(owners.len() <= 2);
        if owners.len() == 2
            && owners[0].2 != owners[1].2
            && ((owners[0].2 == FemCellMeshPartIR::FarAir
                && owners[1].2 == FemCellMeshPartIR::TransitionAir)
                || (owners[1].2 == FemCellMeshPartIR::FarAir
                    && owners[0].2 == FemCellMeshPartIR::TransitionAir))
        {
            assert_eq!(k.len(), 3);
            shell += 1;
            continue;
        }
        let role = if owners.len() == 1 {
            assert!(
                !demag
                    || (0..3).any(|axis| {
                        let coord = if axis == 2 { &zs } else { &xy };
                        [coord[0], *coord.last().unwrap()].iter().any(|bound| {
                            k.iter()
                                .all(|&id| (mesh.nodes[id as usize][axis] - bound).abs() < 1e-20)
                        })
                    }),
                "orphan interior face {k:?}"
            );
            Some((FemFacetRoleIR::Exterior, 2))
        } else if owners[0].1 != owners[1].1 {
            Some((
                FemFacetRoleIR::MaterialInterface,
                *cap_tags.get(k).unwrap_or(&10),
            ))
        } else {
            None
        };
        if let Some((r, m)) = role {
            let o = facet(&mut mesh, &owners[0].0, r, m);
            ords.insert(k.clone(), o);
        }
    }
    let mut paired = Vec::new();
    let mut interface_area = 0.;
    for (k, lo) in lower {
        let hi = upper[&k];
        let a = area(&mesh.nodes, lo);
        interface_area += a;
        paired.push(InterfaceFacetPairV3IR {
            minus_facet_global_ordinal: ords[&key(&lo)],
            plus_facet_global_ordinal: ords[&key(&hi)],
            minus_nodes: lo,
            plus_nodes: hi,
            area_m2: a,
        });
    }
    assert_eq!(paired.len(), 2 * n * n);
    assert!((interface_area / (400. * U * U) - 1.).abs() < 1e-10);
    for v in &paired {
        for q in 0..3 {
            let lo = mesh.nodes[v.minus_nodes[q] as usize];
            let hi = mesh.nodes[v.plus_nodes[q] as usize];
            assert!((hi[0] - lo[0]).abs() < 1e-20 && (hi[1] - lo[1]).abs() < 1e-20);
            assert!((hi[2] - lo[2] - 1.48 * U).abs() < 1e-20);
        }
    }
    if !demag {
        // A body-only control uses exactly the same magnetic prisms, spacer
        // and face pairs. Compact away unused exterior nodes before hashing.
        let keep: BTreeSet<_> = mesh.cells.nodes.iter().copied().collect();
        let indices: BTreeMap<_, _> = keep
            .iter()
            .enumerate()
            .map(|(i, &v)| (v, i as u32))
            .collect();
        mesh.nodes = keep.iter().map(|&v| mesh.nodes[v as usize]).collect();
        for v in mesh.cells.nodes.iter_mut().chain(&mut mesh.facets.nodes) {
            *v = indices[v];
        }
        for pair in &mut paired {
            for v in pair.minus_nodes.iter_mut().chain(&mut pair.plus_nodes) {
                *v = indices[v];
            }
        }
    }
    let mut iface = InterfaceMarkerV3IR {
        marker_name: "Gamma_Ru".into(),
        minus_facet_marker: 102,
        plus_facet_marker: Some(103),
        minus_object_id: "pl".into(),
        plus_object_id: Some("rl".into()),
        unit_normal: [0., 0., 1.],
        pairing_kind: "matched_facet_pair".into(),
        facet_count: paired.len() as u64,
        area_m2: interface_area,
        max_in_plane_offset_m: 0.,
        facet_pairs: paired,
        single_sided_facets: vec![],
        interface_topology_digest: String::new(),
    };
    iface.interface_topology_digest = mixed_v3_interface_marker_digest(&iface).unwrap();
    let topo = mesh.mixed_topology_fingerprint_v3().unwrap();
    let mut by_marker = BTreeMap::<String, BTreeMap<String, u64>>::new();
    let mut by_part = BTreeMap::<String, BTreeMap<String, u64>>::new();
    let mut jac = BTreeMap::<String, Vec<f64>>::new();
    let mut scaled = BTreeMap::<String, Vec<f64>>::new();
    let mut body_nodes = [BTreeSet::new(), BTreeSet::new()];
    let mut body_elems = [Vec::new(), Vec::new()];
    let mut shared_volume = 0.;
    for (ci, &ty) in mesh.cells.types.iter().enumerate() {
        let fam = match ty {
            FemCellTypeIR::Prism6 => "prism6",
            FemCellTypeIR::Pyramid5 => "pyramid5",
            FemCellTypeIR::Tet4 => "tet4",
            _ => unreachable!(),
        };
        let part = match mesh.cells.mesh_parts[ci] {
            FemCellMeshPartIR::Magnetic => "magnetic",
            FemCellMeshPartIR::TransitionAir => "transition_air",
            FemCellMeshPartIR::FarAir => "far_air",
        };
        let mark = mesh.element_markers[ci];
        let ids = mesh.cells.item_nodes(ci).unwrap();
        *by_marker
            .entry(mark.to_string())
            .or_default()
            .entry(fam.into())
            .or_default() += 1;
        *by_part
            .entry(part.into())
            .or_default()
            .entry(fam.into())
            .or_default() += 1;
        let pts: Vec<_> = ids.iter().map(|&v| mesh.nodes[v as usize]).collect();
        jac.entry(fam.into())
            .or_default()
            .extend(cell_jacobian_determinants(ty, &pts));
        scaled
            .entry(fam.into())
            .or_default()
            .extend(cell_scaled_jacobians(ty, &pts));
        shared_volume += cell_volume(ty, &pts).unwrap();
        if mark > 0 {
            body_nodes[(mark - 1) as usize].extend(ids.iter().copied());
            body_elems[(mark - 1) as usize].push(ci as u64);
        }
    }
    let mut fc = BTreeMap::<String, BTreeMap<String, u64>>::new();
    for (i, &ty) in mesh.facets.types.iter().enumerate() {
        let role = if mesh.facets.roles[i] == FemFacetRoleIR::Exterior {
            "exterior"
        } else {
            "material_interface"
        };
        let fam = if ty == FemFacetTypeIR::Tri3 {
            "tri3"
        } else {
            "quad4"
        };
        *fc.entry(format!("{role}:{}", mesh.boundary_markers[i]))
            .or_default()
            .entry(fam.into())
            .or_default() += 1;
    }
    let mut jmin = BTreeMap::new();
    let mut sjmin = BTreeMap::new();
    let mut sjp05 = BTreeMap::new();
    for (fam, v) in jac {
        jmin.insert(fam, v.into_iter().fold(f64::INFINITY, f64::min));
    }
    for (fam, mut v) in scaled {
        v.sort_by(f64::total_cmp);
        let pos = (v.len() - 1) as f64 * 0.05;
        let lo = pos.floor() as usize;
        let hi = pos.ceil() as usize;
        sjmin.insert(fam.clone(), v[0]);
        sjp05.insert(fam, v[lo] * (1. - pos.fract()) + v[hi] * pos.fract());
    }
    assert!(
        sjp05
            .values()
            .all(|v| *v >= MIXED_V3_SCALED_JACOBIAN_P05_MIN),
        "scaled Jacobians: {sjp05:?}"
    );
    let mut regions = Vec::new();
    let mut fields = Vec::new();
    for (i, oid) in ["pl", "rl"].into_iter().enumerate() {
        let marker = (i + 1) as u32;
        let nd = mixed_v3_node_order_digest(&body_nodes[i]);
        let ed = mixed_v3_element_order_digest(&body_elems[i]);
        let start = if i == 0 { 0. } else { 31.48 * U };
        let end = start + (if rough { 31. } else { 30. }) * U;
        let planes: Vec<_> = zs
            .iter()
            .copied()
            .filter(|z| *z >= start - 1e-20 && *z <= end + 1e-20)
            .collect();
        let layers = (planes.len() - 1) as u32;
        regions.push(MagneticRegionV3IR {
            object_id: oid.into(),
            body_marker: marker,
            material_marker: marker,
            geometry_kind: "box".into(),
            frustum_radii_m: None,
            material_basis: "body_owned_p1".into(),
            cell_family_counts: by_marker[&marker.to_string()].clone(),
            node_count: body_nodes[i].len() as u64,
            element_count: body_elems[i].len() as u64,
            volume_m3: body_vol[i],
            node_order_digest: nd.clone(),
            element_order_digest: ed.clone(),
            exact_sweep: Some(ExactSweepEvidenceV3IR {
                sweep_direction_requested: "z".into(),
                sweep_direction_resolved: "z".into(),
                requested_layer_count: layers,
                realized_layer_count: layers,
                magnetic_plane_coordinates_m: planes,
                plane_tolerance_m: 1e-13,
                topology_fingerprint_version: "v3".into(),
                topology_fingerprint: topo.clone(),
                node_order_digest: nd.clone(),
            }),
        });
        let m = &p.materials[i];
        let mut f = BodyMaterialFieldV3IR {
            object_id: oid.into(),
            field_basis: "body_owned_p1".into(),
            coefficient_domains: vec![
                "Ms".into(),
                "Aex".into(),
                "alpha".into(),
                "Ku1".into(),
                "anisotropy_axis".into(),
            ],
            air_interpolation_policy: "forbidden".into(),
            cross_body_interpolation_policy: "forbidden".into(),
            node_order_digest: nd,
            element_order_digest: ed,
            field_digest: String::new(),
            values: BTreeMap::from([
                ("Ms".into(), serde_json::json!(m.saturation_magnetisation)),
                ("Aex".into(), serde_json::json!(m.exchange_stiffness)),
                ("alpha".into(), serde_json::json!(m.damping)),
                (
                    "Ku1".into(),
                    serde_json::json!(m.uniaxial_anisotropy.unwrap_or(0.)),
                ),
                (
                    "anisotropy_axis".into(),
                    serde_json::json!(m.anisotropy_axis.unwrap_or([0., 0., 1.])),
                ),
            ]),
        };
        f.field_digest =
            mixed_v3_body_material_field_digest(&f, "v3", &topo, marker, marker).unwrap();
        fields.push(f);
    }
    let margin = if demag { margins[0] } else { 0.0 };
    let bounds_min = [-10. * U - margin * U, -10. * U - margin * U, -margin * U];
    let bounds_max = [
        10. * U + margin * U,
        10. * U + margin * U,
        62.48 * U + margin * U,
    ];
    // The same analytic identifier covers the rectangular (a,b,c)/(a,c,d)
    // split in _build_box_footprint_triangulation(use_gmsh=False).
    let version = fullmag_ir::mixed_certificate_v3::MIXED_V3_ANALYTIC_VERSION;
    let strategy = if demag {
        MIXED_V3_STRATEGY_SHARED_AIRBOX
    } else {
        MIXED_V3_STRATEGY_BODY_ONLY
    };
    let expected_volume: f64 = if demag {
        (0..3).map(|i| bounds_max[i] - bounds_min[i]).product()
    } else {
        400. * 61.48 * U.powi(3)
    };
    let expected_magnetic = 800. * 30. * U.powi(3);
    assert!((spacer_volume / (400. * 1.48 * U.powi(3)) - 1.).abs() < 1e-10);
    assert_eq!(
        shell,
        if demag {
            4 * ((s - 1) * (s - 1)) as u64
        } else {
            0
        }
    );
    let mut cert = MixedLayerTopologyCertificateV3IR {
        schema_version: MIXED_CERTIFICATE_V3_SCHEMA_VERSION.into(),
        certificate_status: "accepted".into(),
        magnetic_regions: regions,
        spacer_regions: vec![SpacerRegionV3IR {
            spacer_id: "ru_spacer".into(),
            spacer_kind: "metallic_ohmic".into(),
            lower_object_id: "pl".into(),
            upper_object_id: "rl".into(),
            thickness_m: 1.48 * U,
            z_bounds_m: [30. * U, if rough { 32.48 * U } else { 31.48 * U }],
            prism_element_count: spacer_count,
            volume_m3: spacer_volume,
            interface_marker_name: "Gamma_Ru".into(),
        }],
        body_separation_pairs: vec![BodyPairContactV3IR {
            body_a: "pl".into(),
            body_b: "rl".into(),
            contact_state: "spacer_coupled".into(),
            min_gap_m: if rough { 0.48 * U } else { 1.48 * U },
            shared_node_count: 0,
            spacer_id: Some("ru_spacer".into()),
            interface_marker_name: Some("Gamma_Ru".into()),
        }],
        interface_markers: vec![iface],
        body_material_fields: fields,
        scalar_potential_tie_pairs: vec![],
        scalar_potential_tie_pairs_digest: None,
        requested_algorithm_3d: 1,
        transition_algorithm_3d: 1,
        tetrahedral_algorithm_3d: 1,
        optimizer: None,
        optimizer_iterations: 0,
        requested_sweep_direction: "z".into(),
        resolved_sweep_direction: "z".into(),
        transition_shell_thickness_m: if demag { 12. * U } else { 0.0 },
        transition_shell_interface_tri3_count: shell,
        interface_marker: 10,
        outer_boundary_marker: 2,
        magnetic_bounds_min_m: [-10. * U, -10. * U, 0.],
        magnetic_bounds_max_m: [10. * U, 10. * U, if rough { 62.48 * U } else { 61.48 * U }],
        airbox_bounds_min_m: bounds_min,
        airbox_bounds_max_m: bounds_max,
        magnetic_bounds_relative_error: 0.,
        airbox_bounds_relative_error: 0.,
        jacobian_minima_m3_by_family: jmin,
        quality_metric: MIXED_V3_QUALITY_METRIC.into(),
        scaled_jacobian_minima_by_family: sjmin,
        scaled_jacobian_p05_by_family: sjp05,
        magnetic_volume_m3: body_vol.iter().sum(),
        expected_magnetic_volume_m3: expected_magnetic,
        magnetic_relative_volume_error: (body_vol.iter().sum::<f64>() / expected_magnetic - 1.)
            .abs(),
        air_volume_m3: shared_volume - body_vol.iter().sum::<f64>(),
        shared_domain_volume_m3: shared_volume,
        expected_shared_domain_volume_m3: expected_volume,
        shared_domain_relative_volume_error: (shared_volume / expected_volume - 1.).abs(),
        marker_coverage_complete: true,
        nonconforming_face_count: 0,
        orphan_face_count: 0,
        nonmanifold_face_count: 0,
        coincident_interface_face_count: 0,
        deterministic_inputs:
            fullmag_ir::mixed_certificate_v3::mixed_v3_deterministic_inputs_with_generator(
                strategy, 1, 1, 1, None, 0, version,
            ),
        fallbacks_triggered: vec![],
        topology_fingerprint_version: "v3".into(),
        topology_fingerprint: topo,
        certificate_digest: String::new(),
        gmsh_version: version.into(),
        strategy: strategy.into(),
        effective_gmsh_thread_count: 1,
        cell_family_counts_by_marker: by_marker,
        cell_family_counts_by_part: by_part,
        facet_family_counts_by_role_marker: fc,
    };
    cert.certificate_digest = mixed_v3_certificate_digest(&cert).unwrap();
    validate_mixed_layer_topology_certificate_v3_against_mesh(&mesh, &cert)
        .expect("terrace fixture certificate");
    let markers = vec![
        FemDomainRegionMarkerIR {
            geometry_name: "pl".into(),
            marker: 1,
        },
        FemDomainRegionMarkerIR {
            geometry_name: "rl".into(),
            marker: 2,
        },
    ];
    p.geometry_assets = Some(GeometryAssetsIR {
        fem_mesh_assets: vec![],
        fdm_grid_assets: vec![],
        fem_domain_mesh_asset: Some(FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(mesh),
            region_markers: markers.clone(),
            object_region_markers: vec![],
            build_report: Some(FemSharedDomainBuildReportIR {
                build_mode: "shared_domain".into(),
                fallbacks_triggered: Some(vec![]),
                effective_airbox_target: None,
                effective_airbox_hmax: None,
                effective_per_object_targets: Default::default(),
                region_markers: markers,
                object_region_markers: vec![],
                used_size_field_kinds: vec![],
                size_fields_realized: vec![],
                operation_statuses: vec![],
                thin_film_diagnostics: vec![],
                magnetic_submesh_signatures: vec![],
                selector_resolution: vec![],
                orphan_entities: vec![],
                rejected_element_types: vec![],
                degraded: false,
                authored_regions_count: Some(2),
                realized_regions_count: Some(2),
                mixed_layer_topology_certificate: None,
                mixed_layer_topology_certificate_v2: None,
                mixed_layer_topology_certificate_v3: Some(cert),
                pure_prism_topology_certificate: None,
                mixed_topology_provenance: None,
                mesh_statistics: None,
            }),
        }),
    });
    let plan = fullmag_plan::plan(p).expect("terrace fixture planning");
    let BackendPlanIR::Fem(fe) = &plan.backend_plan else {
        panic!("FEM plan")
    };
    // Compaction puts magnetic nodes first. Integrate the *planned* nodal
    // order, with exactly zero weight assigned to all air-only degrees of freedom.
    let mut resolved = vec![[0.; 2]; fe.mesh.nodes.len()];
    for (j, &mark) in fe.mesh.element_markers.iter().enumerate() {
        if mark == 0 {
            continue;
        }
        let ids = fe.mesh.cells.item_nodes(j).unwrap();
        let pts: Vec<_> = ids.iter().map(|&v| fe.mesh.nodes[v as usize]).collect();
        assert_eq!(fe.mesh.cells.types[j], FemCellTypeIR::Prism6);
        let volume = cell_volume(FemCellTypeIR::Prism6, &pts).unwrap();
        for v in ids {
            resolved[*v as usize][(mark - 1) as usize] += volume / 6.;
        }
    }
    for i in 0..2 {
        assert!((resolved.iter().map(|w| w[i]).sum::<f64>() / body_vol[i] - 1.).abs() < 1e-10);
    }
    for (m, w) in fe.initial_magnetization.iter().zip(&resolved) {
        assert_eq!(m.iter().any(|v| v.abs() > 0.), w[0] + w[1] > 0.);
    }
    (plan, resolved)
}
