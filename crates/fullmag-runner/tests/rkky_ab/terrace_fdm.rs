use fullmag_ir::*;

// The stepped surfaces are represented by native voxel masks. The spacer is
// the gap between the facing cells; the rough case has no planar Ru object.
pub(super) fn build(
    p: &mut ProblemIR,
    n: usize,
    rough: bool,
    demag: bool,
    wide: bool,
) -> (ExecutionPlanIR, Vec<[f64; 2]>) {
    assert!(!wide, "the exterior air domain applies only to FEM");
    assert!(matches!(n, 4 | 12));
    const NM: f64 = 1e-9;
    const GAP: f64 = 1.48e-9;
    let dx = 20.0 * NM / n as f64;
    let height = if n == 12 { 2_usize } else { 1 };
    let depth = 30 * height;
    let nz = depth + if rough { height } else { 0 };
    let dz = NM / height as f64;
    let near = |a: f64, b: f64, tol: f64| {
        assert!((a - b).abs() <= tol, "{a:e} differs from {b:e}");
    };
    let set_box = |entry: &mut GeometryEntryIR, thickness: f64, center_z: f64| {
        let GeometryEntryIR::Translate { base, by, .. } = entry else {
            panic!("expected translated box");
        };
        let GeometryEntryIR::Box { size, .. } = base.as_mut() else {
            panic!("expected box");
        };
        size[0] = 20.0 * NM;
        size[1] = 20.0 * NM;
        size[2] = thickness;
        by[0] = 0.0;
        by[1] = 0.0;
        by[2] = center_z;
    };
    assert_eq!(p.geometry.entries.len(), 3);
    for entry in &mut p.geometry.entries {
        match entry.name() {
            "pl" => set_box(entry, 30.0 * NM, 15.0 * NM),
            "rl" => set_box(entry, 30.0 * NM, 30.0 * NM + GAP + 15.0 * NM),
            "ru_spacer" => set_box(entry, GAP, 30.0 * NM + 0.5 * GAP),
            other => panic!("unexpected geometry {other}"),
        }
    }
    p.energy_terms
        .retain(|term| !matches!(term, EnergyTermIR::Demag { .. }));
    if demag {
        p.energy_terms.push(EnergyTermIR::Demag {
            realization: Default::default(),
        });
    }
    let hints = p
        .backend_policy
        .discretization_hints
        .as_mut()
        .unwrap()
        .fdm
        .as_mut()
        .unwrap();
    hints.cell = [dx, dx, dz];
    hints.default_cell = Some(hints.cell);
    hints.per_magnet = None;
    hints.demag = Some(FdmDemagHintsIR {
        strategy: "multilayer_convolution".into(),
        mode: "three_d".into(),
        fft_backend: "auto".into(),
        common_cells: None,
        common_cells_xy: None,
        common_cell_size: None,
    });

    let shifted = |x: usize, y: usize| -> usize {
        let cx = -10.0 * NM + (x as f64 + 0.5) * dx;
        let cy = -10.0 * NM + (y as f64 + 0.5) * dx;
        height * usize::from(rough && cx.abs() < 5.0 * NM && cy.abs() < 5.0 * NM)
    };

    let mut plan = if rough {
        // The current public spacer resolver only supports planar caps.
        // Plan the actual voxel geometry without an IEC binding, then attach
        // the independently resolved surface pairs below for this test.
        p.geometry
            .entries
            .retain(|entry| entry.name() != "ru_spacer");
        p.physics_objects
            .retain(|object| object.object_id != "ru_spacer");
        for entry in &mut p.geometry.entries {
            match entry.name() {
                "pl" => set_box(entry, 31.0 * NM, 15.5 * NM),
                "rl" => set_box(entry, 31.0 * NM, 30.0 * NM + GAP + 15.5 * NM),
                other => panic!("unexpected magnetic geometry {other}"),
            }
        }
        let assets = ["pl", "rl"]
            .into_iter()
            .map(|name| {
                let origin_z = if name == "pl" { 0.0 } else { 30.0 * NM + GAP };
                let mut active_mask = vec![false; n * n * nz];
                for y in 0..n {
                    for x in 0..n {
                        let start = shifted(x, y);
                        for z in start..start + depth {
                            active_mask[x + n * (y + n * z)] = true;
                        }
                    }
                }
                FdmGridAssetIR {
                    geometry_name: name.into(),
                    cells: [n as u32, n as u32, nz as u32],
                    cell_size: [dx, dx, dz],
                    origin: [-10.0 * NM, -10.0 * NM, origin_z],
                    active_mask,
                }
            })
            .collect();
        assert!(p.geometry_assets.is_none());
        p.geometry_assets = Some(GeometryAssetsIR {
            fdm_grid_assets: assets,
            ..Default::default()
        });
        let CouplingParametersIR::InterlayerExchange {
            j1,
            j2: Some(j2),
            binding: None,
        } = p.couplings[0].parameters
        else {
            panic!("expected local-gap IEC coefficients")
        };
        let coupling_id = p.couplings[0].coupling_id.clone();
        let mut geometry_only = p.clone();
        geometry_only.couplings.clear();
        let mut plan = fullmag_plan::plan(&geometry_only).expect("plan stepped voxel geometry");
        let BackendPlanIR::FdmMultilayer(fdm) = &mut plan.backend_plan else {
            panic!("expected stepped multilayer FDM plan");
        };
        let lower = fdm.layers.iter().position(|l| l.object_id == "pl").unwrap();
        let upper = fdm.layers.iter().position(|l| l.object_id == "rl").unwrap();
        assert!(fdm.interlayer_couplings.is_empty());
        let mut lower_ids = Vec::with_capacity(n * n);
        let mut upper_ids = Vec::with_capacity(n * n);
        for y in 0..n {
            for x in 0..n {
                let s = shifted(x, y);
                lower_ids.push((x + n * (y + n * (depth - 1 + s))) as u32);
                upper_ids.push((x + n * (y + n * s)) as u32);
            }
        }
        fdm.interlayer_couplings
            .push(ResolvedFdmInterlayerCouplingIR {
                local_samples: Vec::new(),
                spacer: None,
                coupling_id,
                lower_layer_index: lower as u32,
                upper_layer_index: upper as u32,
                lower_cell_ids: lower_ids,
                upper_cell_ids: upper_ids,
                face_areas_m2: vec![dx * dx; n * n],
                j1_j_per_m2: j1,
                j2_j_per_m2: j2,
            });
        plan.provenance.notes.push("Test-only stepped IEC pairs resolved from native voxel faces; no planar spacer binding".into());
        plan
    } else {
        fullmag_plan::plan(p).expect("plan flat calibrated fixture")
    };

    let BackendPlanIR::FdmMultilayer(fdm) = &mut plan.backend_plan else {
        panic!("expected multilayer FDM plan");
    };
    assert_eq!(fdm.mode, "three_d");
    assert_eq!(fdm.enable_demag, demag);
    assert_eq!(fdm.layers.len(), 2);
    let mut weights = Vec::new();
    for layer in &fdm.layers {
        let is_pl = layer.object_id == "pl";
        assert!(is_pl || layer.object_id == "rl");
        assert_eq!(layer.native_grid, [n as u32, n as u32, nz as u32]);
        for (a, b) in layer.native_cell_size.into_iter().zip([dx, dx, dz]) {
            near(a, b, 1e-22);
        }
        let z0 = if is_pl { 0.0 } else { 30.0 * NM + GAP };
        for (a, b) in layer
            .native_origin
            .into_iter()
            .zip([-10.0 * NM, -10.0 * NM, z0])
        {
            near(a, b, 1e-22);
        }
        let mask = layer.native_active_mask.as_deref();
        let volume = dx * dx * dz;
        let mut layer_weight = Vec::with_capacity(layer.initial_magnetization.len());
        for z in 0..layer.native_grid[2] as usize {
            for y in 0..n {
                for x in 0..n {
                    let i = x + n * (y + n * z);
                    let active = mask.is_none_or(|m| m[i]);
                    let start = shifted(x, y);
                    assert_eq!(active, z >= start && z < start + depth);
                    layer_weight.push(if active { volume } else { 0.0 });
                }
            }
        }
        assert_eq!(layer_weight.len(), layer.initial_magnetization.len());
        near(
            layer_weight.iter().sum(),
            20.0 * NM * 20.0 * NM * 30.0 * NM,
            1e-33,
        );
        weights.push(layer_weight);
    }
    let iec = &fdm.interlayer_couplings[0];
    assert_eq!(iec.lower_cell_ids.len(), n * n);
    assert_eq!(iec.upper_cell_ids.len(), n * n);
    assert_eq!(iec.face_areas_m2.len(), n * n);
    let lower = &fdm.layers[iec.lower_layer_index as usize];
    let upper = &fdm.layers[iec.upper_layer_index as usize];
    assert_eq!(lower.object_id, "pl");
    assert_eq!(upper.object_id, "rl");
    let mut seen = vec![false; n * n];
    for ((&lo, &hi), &area) in iec
        .lower_cell_ids
        .iter()
        .zip(&iec.upper_cell_ids)
        .zip(&iec.face_areas_m2)
    {
        let lo = lo as usize;
        let hi = hi as usize;
        let col = lo % (n * n);
        assert_eq!(hi % (n * n), col);
        assert!(!seen[col]);
        seen[col] = true;
        let s = shifted(col % n, col / n);
        assert_eq!(lo / (n * n), depth - 1 + s);
        assert_eq!(hi / (n * n), s);
        let lower_top = lower.native_origin[2] + ((lo / (n * n)) as f64 + 1.0) * dz;
        let upper_bottom = upper.native_origin[2] + (hi / (n * n)) as f64 * dz;
        near(upper_bottom - lower_top, GAP, 1e-22);
        near(area, dx * dx, 1e-28);
        for (layer, index) in [(lower, lo), (upper, hi)] {
            assert!(layer.native_active_mask.as_deref().is_none_or(|m| m[index]));
        }
    }
    assert!(seen.into_iter().all(|v| v));
    near(iec.face_areas_m2.iter().sum(), 20.0 * NM * 20.0 * NM, 1e-27);
    fdm.validate().expect("validate stepped fixture plan");
    // Match the native layer-major order of final_magnetization.
    let volumes = fdm
        .layers
        .iter()
        .zip(weights.iter())
        .flat_map(|(layer, values)| {
            values.iter().map(move |&volume| {
                if layer.object_id == "pl" {
                    [volume, 0.0]
                } else {
                    [0.0, volume]
                }
            })
        })
        .collect();
    (plan, volumes)
}
