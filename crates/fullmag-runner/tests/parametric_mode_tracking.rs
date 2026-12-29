use fullmag_ir::{ModeTrackingMethodIR, ParametricModeTrackingIR};
use fullmag_runner::eigen::parametric_tracking::{
    check_switching_boundary, minimal_rotation_so3, solve_rectangular_hungarian_assignment,
    squared_mass_weighted_overlap, track_parametric_branches_1d, track_parametric_sheets_2d,
    transport_mode_vector, ParametricModeSample, ParametricStepSpectrum, ParametricTrackingError,
};
use num_complex::Complex64;
use std::collections::{BTreeMap, BTreeSet};

fn mat_mul_vec3(r: [[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [
        r[0][0] * v[0] + r[0][1] * v[1] + r[0][2] * v[2],
        r[1][0] * v[0] + r[1][1] * v[1] + r[1][2] * v[2],
        r[2][0] * v[0] + r[2][1] * v[1] + r[2][2] * v[2],
    ]
}

fn vec3_dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

fn det3(r: [[f64; 3]; 3]) -> f64 {
    r[0][0] * (r[1][1] * r[2][2] - r[1][2] * r[2][1])
        - r[0][1] * (r[1][0] * r[2][2] - r[1][2] * r[2][0])
        + r[0][2] * (r[1][0] * r[2][1] - r[1][1] * r[2][0])
}

/// Build an orthonormal tangent basis `(e1, e2)` for `m0 = (cos(theta), sin(theta), 0)`.
fn xy_canting_frame(theta_rad: f64) -> ([f64; 3], [f64; 3], [f64; 3]) {
    let m0 = [theta_rad.cos(), theta_rad.sin(), 0.0];
    let e1 = [-theta_rad.sin(), theta_rad.cos(), 0.0];
    let e2 = [0.0, 0.0, 1.0];
    (m0, e1, e2)
}

/// Build a spatially profiled tangent mode vector on `node_count` sites.
fn build_tangent_mode(
    profile: &[f64],
    e1: [f64; 3],
    e2: [f64; 3],
    c1: Complex64,
    c2: Complex64,
    global_factor: Complex64,
) -> Vec<Complex64> {
    let mut out = Vec::with_capacity(profile.len() * 3);
    for &amp in profile {
        let scale = global_factor * amp;
        for axis in 0..3 {
            let local = c1 * e1[axis] + c2 * e2[axis];
            out.push(scale * local);
        }
    }
    out
}

/// Linear combination of two spatial-polarization basis modes.
fn combine_modes(
    a: &[Complex64],
    coeff_a: Complex64,
    b: &[Complex64],
    coeff_b: Complex64,
) -> Vec<Complex64> {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b.iter())
        .map(|(&va, &vb)| coeff_a * va + coeff_b * vb)
        .collect()
}

#[test]
fn parallel_transport_tracks_crossing_modes_under_90_deg_canting() {
    // 8 active sites with realistic SI cell volumes (~1e-24 m^3) symmetric across halves
    // so symmetric (+1) and antisymmetric (+1 / -1) profiles are strictly mass-orthogonal.
    let weights = vec![
        1.2e-24, 2.5e-24, 1.8e-24, 3.1e-24, 3.1e-24, 1.8e-24, 2.5e-24, 1.2e-24,
    ];
    let sym_profile = vec![1.0; 8];
    let asym_profile = vec![1.0, 1.0, 1.0, 1.0, -1.0, -1.0, -1.0, -1.0];

    let step_deg = 15.0_f64; // 6 steps -> 90 deg; delta_m = 2*sin(7.5 deg) ~= 0.261 < 0.35
    let num_steps = 7usize;

    // Verify smooth identity limit and exact SO(3) algebra on minimal_rotation_so3.
    let r_id = minimal_rotation_so3([1.0, 0.0, 0.0], [1.0, 0.0, 0.0], 1e-6)
        .expect("identity rotation must succeed");
    for row in 0..3 {
        for col in 0..3 {
            let expected = if row == col { 1.0 } else { 0.0 };
            assert!((r_id[row][col] - expected).abs() < 1e-15);
        }
    }

    let mut steps = Vec::with_capacity(num_steps);
    // Track which raw_mode_index corresponds to physical Mode A vs Mode B at each step.
    let mut expected_mode_a_raw = Vec::with_capacity(num_steps);
    let mut expected_mode_b_raw = Vec::with_capacity(num_steps);

    let mut mode_a_at_0 = Vec::new();
    let mut mode_a_at_90 = Vec::new();

    for i in 0..num_steps {
        let theta = (i as f64 * step_deg).to_radians();
        let (m0, e1, e2) = xy_canting_frame(theta);

        if i > 0 {
            let prev_theta = ((i - 1) as f64 * step_deg).to_radians();
            let (m0_prev, _, _) = xy_canting_frame(prev_theta);
            let r = minimal_rotation_so3(m0_prev, m0, 1e-6)
                .expect("15 deg rotation must produce valid SO(3) matrix");
            assert!(vec3_dist(mat_mul_vec3(r, m0_prev), m0) < 1e-14);
            assert!((det3(r) - 1.0).abs() < 1e-14);
            for a in 0..3 {
                for b in 0..3 {
                    let entry = r[0][a] * r[0][b] + r[1][a] * r[1][b] + r[2][a] * r[2][b];
                    let expected = if a == b { 1.0 } else { 0.0 };
                    assert!((entry - expected).abs() < 1e-14);
                }
            }
        }

        // Arbitrary step-dependent global complex phase e^{i phi} and positive rescaling
        // to test strict gauge & scale invariance.
        let phase_a = Complex64::from_polar(1.0 + 0.4 * i as f64, 0.73 * i as f64 + 0.19);
        let phase_b = Complex64::from_polar(2.5_f64.powi(i as i32), -1.17 * i as f64 + 2.3);

        // Purely linear polarization in e1 for Mode A makes raw Cartesian overlap drop to 0 at 90 deg.
        let vec_a = build_tangent_mode(
            &sym_profile,
            e1,
            e2,
            Complex64::new(1.0, 0.0),
            Complex64::new(0.0, 0.0),
            phase_a,
        );
        let vec_b = build_tangent_mode(
            &asym_profile,
            e1,
            e2,
            Complex64::new(0.8, 0.0),
            Complex64::new(0.0, -1.0),
            phase_b,
        );

        if i == 0 {
            mode_a_at_0 = vec_a.clone();
        }
        if i == num_steps - 1 {
            mode_a_at_90 = vec_a.clone();
        }

        // Frequencies cross between step 2 and step 3:
        // Mode A: 5.0 -> 11.0 GHz; Mode B: 10.0 -> 5.2 GHz.
        let freq_a = (5.0 + 1.0 * i as f64) * 1.0e9;
        let freq_b = (10.0 - 0.8 * i as f64) * 1.0e9;

        // Store modes sorted by ascending frequency so raw mode_index swaps at the crossing!
        let mut raw_modes = vec![("A", freq_a, vec_a), ("B", freq_b, vec_b)];
        raw_modes.sort_by(|lhs, rhs| lhs.1.total_cmp(&rhs.1));

        let mut modes = Vec::with_capacity(2);
        for (slot, (label, freq_hz, eigenvector)) in raw_modes.into_iter().enumerate() {
            if label == "A" {
                expected_mode_a_raw.push(slot as u32);
            } else {
                expected_mode_b_raw.push(slot as u32);
            }
            modes.push(ParametricModeSample {
                mode_index: slot,
                freq_hz,
                eigenvector,
            });
        }

        steps.push(ParametricStepSpectrum {
            case_index: i,
            k_index: 0,
            m0_unit: vec![m0; weights.len()],
            mass_weights: weights.clone(),
            topology_fingerprint: Some("mesh-yig-waveguide-v1".to_string()),
            modes,
        });
    }

    // Confirm raw (untransported) Cartesian overlap collapses to 0 across the 90 deg canting,
    // while step-by-step parallel transport keeps overlap exact (~1.0) and phase-invariant.
    let raw_0_to_90 = squared_mass_weighted_overlap(&mode_a_at_0, &mode_a_at_90, &weights)
        .expect("overlap must succeed");
    assert!(
        raw_0_to_90 < 1e-12,
        "untransported 90 deg tangent overlap should vanish, got {raw_0_to_90}"
    );

    let rotated_phase: Vec<Complex64> = mode_a_at_0
        .iter()
        .map(|&v| v * Complex64::from_polar(17.3, 2.41))
        .collect();
    let phase_inv = squared_mass_weighted_overlap(&mode_a_at_0, &rotated_phase, &weights)
        .expect("phase-rotated overlap must succeed");
    assert!((phase_inv - 1.0).abs() < 1e-12);

    // Confirm raw mode index actually swapped across the frequency crossing.
    assert_eq!(expected_mode_a_raw[0], 0);
    assert_eq!(expected_mode_a_raw[num_steps - 1], 1);
    assert_eq!(expected_mode_b_raw[0], 1);
    assert_eq!(expected_mode_b_raw[num_steps - 1], 0);

    let config = ParametricModeTrackingIR {
        track_axes: vec!["B_ext_x".to_string()],
        ..ParametricModeTrackingIR::default()
    };

    let summary = track_parametric_branches_1d(&steps, &config).expect("1D tracking must succeed");
    assert_eq!(summary.axis_len, num_steps);
    assert_eq!(summary.mode_count, 2);
    assert!(summary.switching_boundaries.is_empty());
    assert_eq!(summary.matched_min_overlap_per_interval.len(), num_steps - 1);
    assert_eq!(summary.unmatched_count_per_interval.len(), num_steps - 1);
    assert_eq!(summary.max_delta_m_per_interval.len(), num_steps - 1);

    for interval in 0..(num_steps - 1) {
        let min_ov = summary.matched_min_overlap_per_interval[interval]
            .expect("each interval must have matched modes");
        assert!(
            min_ov > 0.99,
            "parallel-transported overlap on interval {interval} must exceed 0.99, got {min_ov}"
        );
        assert_eq!(summary.unmatched_count_per_interval[interval], 0);
        assert!(summary.max_delta_m_per_interval[interval] < config.switching_threshold);
    }

    let mut branch_by_step_raw: BTreeMap<(u32, u32), i32> = BTreeMap::new();
    for pt in &summary.points {
        branch_by_step_raw.insert((pt.case_index, pt.raw_mode_index), pt.branch_id);
        if pt.case_index > 0 {
            let ov = pt
                .overlap_prev_axis0
                .expect("every matched mode after step 0 must record overlap_prev_axis0");
            assert!(ov > 0.99);
        } else {
            assert!(pt.overlap_prev_axis0.is_none());
        }
        assert!(pt.overlap_prev_k.is_none());
    }

    let branch_a_0 = branch_by_step_raw[&(0, expected_mode_a_raw[0])];
    let branch_b_0 = branch_by_step_raw[&(0, expected_mode_b_raw[0])];
    assert_ne!(branch_a_0, branch_b_0);

    for i in 0..num_steps {
        assert_eq!(
            branch_by_step_raw[&(i as u32, expected_mode_a_raw[i])],
            branch_a_0,
            "Mode A must keep continuous branch_id across 90 deg canting and frequency crossing (step {i})"
        );
        assert_eq!(
            branch_by_step_raw[&(i as u32, expected_mode_b_raw[i])],
            branch_b_0,
            "Mode B must keep continuous branch_id across 90 deg canting and frequency crossing (step {i})"
        );
    }

    // Verify max_branch_gap = 1 bridges a 1-step dropout smoothly along parallel transport.
    let mut gapped_steps = steps.clone();
    gapped_steps[3]
        .modes
        .retain(|m| m.mode_index as u32 != expected_mode_b_raw[3]);
    let gapped_summary =
        track_parametric_branches_1d(&gapped_steps, &config).expect("gapped 1D tracking must succeed");
    let mut gapped_map = BTreeMap::new();
    for pt in &gapped_summary.points {
        gapped_map.insert((pt.case_index, pt.raw_mode_index), pt.branch_id);
    }
    let b_before_gap = gapped_map[&(2, expected_mode_b_raw[2])];
    let b_after_gap = gapped_map[&(4, expected_mode_b_raw[4])];
    assert_eq!(
        b_before_gap, b_after_gap,
        "max_branch_gap=1 must bridge a 1-step missing mode via parallel transport"
    );
}

#[test]
fn antiparallel_hysteresis_switching_emits_boundary_without_nan() {
    let weights = vec![1.0e-24, 1.0e-24, 1.0e-24, 1.0e-24];
    let sym_profile = vec![1.0, 1.0, 1.0, 1.0];
    let asym_profile = vec![1.0, 1.0, -1.0, -1.0];

    // Direct Rodrigues & transport guard check for exact 180-degree reversal (c = -1.0).
    assert!(
        minimal_rotation_so3([1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], 1e-6).is_none(),
        "antiparallel vectors must return None instead of dividing by zero"
    );
    let sample_vec = vec![Complex64::new(0.0, 0.0), Complex64::new(1.0, 0.0), Complex64::new(0.0, 1.0)];
    assert!(
        transport_mode_vector(
            &[[1.0, 0.0, 0.0]],
            &[[-1.0, 0.0, 0.0]],
            &sample_vec,
            1e-6
        )
        .is_none(),
        "transport_mode_vector must return None cleanly on antiparallel reversal"
    );

    // Even at the maximum legal switching_threshold = 2.0, antiparallel guard c <= -1 + eps MUST fire.
    let (dm_anti, c_anti, marker_anti) = check_switching_boundary(
        0,
        1,
        2,
        &[[1.0, 0.0, 0.0]; 4],
        &[[-1.0, 0.0, 0.0]; 4],
        &weights,
        2.0,
        1e-6,
    );
    assert!((dm_anti - 2.0).abs() < 1e-12);
    assert!((c_anti + 1.0).abs() < 1e-12);
    let marker_anti = marker_anti.expect("antiparallel guard must trigger SwitchingBoundary");
    assert!(marker_anti.antiparallel_triggered);

    // Build 5-step hysteresis sweep:
    // 0: 0 deg (+x)
    // 1: 0 deg (+x)  -> smooth (0->1)
    // 2: 180 deg (-x) -> exact antiparallel jump (1->2), antiparallel_triggered = true
    // 3: 185 deg      -> smooth (2->3)
    // 4: 215 deg      -> 30 deg jump (3->4), delta_m ~= 0.5176 > 0.35, antiparallel_triggered = false
    let angles_deg = [0.0_f64, 0.0, 180.0, 185.0, 215.0];
    let mut steps = Vec::with_capacity(angles_deg.len());
    for (i, &deg) in angles_deg.iter().enumerate() {
        let theta = deg.to_radians();
        let (m0, e1, e2) = xy_canting_frame(theta);
        let m0 = if (deg - 180.0).abs() < 1e-12 {
            [-1.0, 0.0, 0.0]
        } else {
            m0
        };
        let mode0 = build_tangent_mode(
            &sym_profile,
            e1,
            e2,
            Complex64::new(1.0, 0.0),
            Complex64::new(0.0, 0.5),
            Complex64::new(1.0, 0.0),
        );
        let mode1 = build_tangent_mode(
            &asym_profile,
            e1,
            e2,
            Complex64::new(0.0, 1.0),
            Complex64::new(1.0, 0.0),
            Complex64::new(1.0, 0.0),
        );
        steps.push(ParametricStepSpectrum {
            case_index: i,
            k_index: 0,
            m0_unit: vec![m0; weights.len()],
            mass_weights: weights.clone(),
            topology_fingerprint: Some("mesh-hysteresis-v1".to_string()),
            modes: vec![
                ParametricModeSample {
                    mode_index: 0,
                    freq_hz: 6.0e9,
                    eigenvector: mode0,
                },
                ParametricModeSample {
                    mode_index: 1,
                    freq_hz: 9.0e9,
                    eigenvector: mode1,
                },
            ],
        });
    }

    let config = ParametricModeTrackingIR {
        track_axes: vec!["B_ext_x".to_string()],
        max_branch_gap: 2, // Must NEVER bridge across a SwitchingBoundary!
        ..ParametricModeTrackingIR::default()
    };

    let summary = track_parametric_branches_1d(&steps, &config)
        .expect("hysteresis sweep with 180-deg reversal must succeed without NaN");

    assert_eq!(summary.switching_boundaries.len(), 2);
    let b0 = &summary.switching_boundaries[0];
    assert_eq!(b0.axis_index, 0);
    assert_eq!(b0.between_samples, (1, 2));
    assert!((b0.max_delta_m - 2.0).abs() < 1e-12);
    assert!(b0.antiparallel_triggered);

    let b1 = &summary.switching_boundaries[1];
    assert_eq!(b1.axis_index, 0);
    assert_eq!(b1.between_samples, (3, 4));
    assert!(b1.max_delta_m > config.switching_threshold);
    assert!(!b1.antiparallel_triggered);

    // Strictly verify ZERO NaN or Inf anywhere in the output.
    for &dm in &summary.max_delta_m_per_interval {
        assert!(dm.is_finite(), "max_delta_m must be finite, got {dm}");
    }
    for &ov in &summary.matched_min_overlap_per_interval {
        if let Some(v) = ov {
            assert!(v.is_finite(), "matched_min_overlap must be finite, got {v}");
        }
    }
    for pt in &summary.points {
        if let Some(v) = pt.overlap_prev_axis0 {
            assert!(v.is_finite(), "point overlap_prev_axis0 must be finite, got {v}");
        }
        if let Some(v) = pt.overlap_prev_k {
            assert!(v.is_finite(), "point overlap_prev_k must be finite, got {v}");
        }
    }

    // Switching intervals must have no matched overlaps and all modes unmatched.
    assert_eq!(summary.matched_min_overlap_per_interval[1], None);
    assert_eq!(summary.unmatched_count_per_interval[1], 2);
    assert_eq!(summary.matched_min_overlap_per_interval[3], None);
    assert_eq!(summary.unmatched_count_per_interval[3], 2);

    // Branch IDs must be continuous within smooth segments (0..=1, 2..=3) and strictly disjoint across jumps.
    let branches_at = |step_idx: u32| -> BTreeSet<i32> {
        summary
            .points
            .iter()
            .filter(|pt| pt.case_index == step_idx)
            .map(|pt| pt.branch_id)
            .collect()
    };
    let seg0_a = branches_at(0);
    let seg0_b = branches_at(1);
    let seg1_a = branches_at(2);
    let seg1_b = branches_at(3);
    let seg2 = branches_at(4);

    assert_eq!(seg0_a, seg0_b, "steps 0 and 1 must share continuous branch IDs");
    assert_eq!(seg1_a, seg1_b, "steps 2 and 3 must share continuous branch IDs");
    assert!(
        seg0_a.is_disjoint(&seg1_a),
        "post-reversal steps 2..=3 must start fresh branch IDs disjoint from steps 0..=1"
    );
    assert!(
        seg1_a.is_disjoint(&seg2),
        "post-jump step 4 must start fresh branch IDs disjoint from steps 2..=3"
    );
    assert!(
        seg0_a.is_disjoint(&seg2),
        "max_branch_gap must never bridge branches across a SwitchingBoundary"
    );

    // Also verify 2D (B, k) sheets across exact 180-deg reversal emit a single merged
    // SwitchingBoundaryMarkerIR, disjoint MCST components, plaquette_incomplete warnings,
    // and ZERO NaN/Inf.
    let grid_2d_switch: Vec<Vec<ParametricStepSpectrum>> = steps[0..4]
        .iter()
        .map(|s| {
            (0..2)
                .map(|k_idx| ParametricStepSpectrum {
                    k_index: k_idx,
                    ..s.clone()
                })
                .collect()
        })
        .collect();
    let sheets_switch = track_parametric_sheets_2d(&grid_2d_switch, &config)
        .expect("2D sheets across 180-deg reversal must succeed without NaN");
    assert_eq!(sheets_switch.switching_boundaries.len(), 1);
    assert_eq!(sheets_switch.switching_boundaries[0].axis_index, 0);
    assert_eq!(sheets_switch.switching_boundaries[0].between_samples, (1, 2));
    assert!(sheets_switch.switching_boundaries[0].antiparallel_triggered);
    assert!(
        sheets_switch
            .holonomy_warnings
            .iter()
            .any(|w| w.axis0_index == 1 && w.k_index == 0 && w.kind == "plaquette_incomplete"),
        "switching plaquette (1, 0) must emit plaquette_incomplete, got {:?}",
        sheets_switch.holonomy_warnings
    );
    let pre_2d: BTreeSet<i32> = sheets_switch
        .points
        .iter()
        .filter(|pt| pt.case_index <= 1)
        .map(|pt| pt.branch_id)
        .collect();
    let post_2d: BTreeSet<i32> = sheets_switch
        .points
        .iter()
        .filter(|pt| pt.case_index >= 2)
        .map(|pt| pt.branch_id)
        .collect();
    assert!(pre_2d.is_disjoint(&post_2d));
    for pt in &sheets_switch.points {
        if let Some(v) = pt.overlap_prev_axis0 {
            assert!(v.is_finite());
        }
        if let Some(v) = pt.overlap_prev_k {
            assert!(v.is_finite());
        }
        if pt.case_index == 2 {
            assert!(pt.overlap_prev_axis0.is_none());
        }
    }
}

#[test]
fn two_d_field_k_sheet_tracking_resolves_avoided_crossing_and_flags_holonomy() {
    let weights = vec![1.0e-24; 4];
    let sym_profile = vec![1.0, 1.0, 1.0, 1.0];
    let asym_profile = vec![1.0, 1.0, -1.0, -1.0];

    // -------------------------------------------------------------------------
    // Case A: 3x3 avoided crossing with 1 weak edge on (0,0)->(1,0) and h = 0.
    // Smooth single-valued mixing angle phi(i, j) in degrees:
    //   j=0: [  0, 38, 42 ]  -> edge (0,0)->(1,0) has delta_phi = 38 deg => s = cos^2(38 deg) ~= 0.621
    //   j=1: [ 12, 24, 34 ]  -> all edges have delta_phi <= 15 deg => s >= cos^2(15 deg) ~= 0.933
    //   j=2: [ 18, 22, 30 ]
    // -------------------------------------------------------------------------
    let phi_deg_grid: [[f64; 3]; 3] = [
        [0.0, 12.0, 18.0],  // i = 0 (B_0)
        [38.0, 24.0, 22.0], // i = 1 (B_1)
        [42.0, 34.0, 30.0], // i = 2 (B_2)
    ];

    let mut grid_a: Vec<Vec<ParametricStepSpectrum>> = Vec::new();
    let mut expected_sheet0_raw_a: [[u32; 3]; 3] = [[0; 3]; 3];
    for i in 0..3 {
        let mut row = Vec::new();
        let theta_b = (i as f64 * 10.0).to_radians(); // smooth 10 deg canting along B
        let (m0, e1, e2) = xy_canting_frame(theta_b);
        let basis_a = build_tangent_mode(
            &sym_profile,
            e1,
            e2,
            Complex64::new(1.0, 0.0),
            Complex64::new(0.0, 0.0),
            Complex64::new(1.0, 0.0),
        );
        let basis_b = build_tangent_mode(
            &asym_profile,
            e1,
            e2,
            Complex64::new(1.0, 0.0),
            Complex64::new(0.0, 0.0),
            Complex64::new(1.0, 0.0),
        );
        for j in 0..3 {
            let phi = phi_deg_grid[i][j].to_radians();
            let c = Complex64::new(phi.cos(), 0.0);
            let s = Complex64::new(phi.sin(), 0.0);
            let sheet0 = combine_modes(&basis_a, c, &basis_b, s);
            let sheet1 = combine_modes(&basis_a, -s, &basis_b, c);

            // Swap raw mode indices at (1, 0) and (2, 0) to prove tracking follows eigenvectors, not indices.
            let swap_raw = j == 0 && i >= 1;
            let modes = if swap_raw {
                expected_sheet0_raw_a[i][j] = 1;
                vec![
                    ParametricModeSample {
                        mode_index: 0,
                        freq_hz: 7.0e9,
                        eigenvector: sheet1,
                    },
                    ParametricModeSample {
                        mode_index: 1,
                        freq_hz: 7.5e9,
                        eigenvector: sheet0,
                    },
                ]
            } else {
                expected_sheet0_raw_a[i][j] = 0;
                vec![
                    ParametricModeSample {
                        mode_index: 0,
                        freq_hz: 7.0e9,
                        eigenvector: sheet0,
                    },
                    ParametricModeSample {
                        mode_index: 1,
                        freq_hz: 7.5e9,
                        eigenvector: sheet1,
                    },
                ]
            };

            row.push(ParametricStepSpectrum {
                case_index: i,
                k_index: j,
                m0_unit: vec![m0; weights.len()],
                mass_weights: weights.clone(),
                topology_fingerprint: Some("mesh-2d-sheet-v1".to_string()),
                modes,
            });
        }
        grid_a.push(row);
    }

    let config_a = ParametricModeTrackingIR {
        track_axes: vec!["B_ext_x".to_string(), "k".to_string()],
        overlap_floor: 0.55,
        plaquette_holonomy_check: true,
        ..ParametricModeTrackingIR::default()
    };
    let sheets_a = track_parametric_sheets_2d(&grid_a, &config_a)
        .expect("Case A 2D sheet tracking must succeed");

    assert_eq!(sheets_a.axis0_len, 3);
    assert_eq!(sheets_a.k_len, 3);
    assert_eq!(sheets_a.mode_count, 2);
    assert!(sheets_a.switching_boundaries.is_empty());
    assert!(
        sheets_a.holonomy_warnings.is_empty(),
        "smooth avoided crossing must have zero holonomy warnings (h=0), got {:?}",
        sheets_a.holonomy_warnings
    );

    let mut labels_a: BTreeMap<(u32, u32, u32), i32> = BTreeMap::new();
    for pt in &sheets_a.points {
        labels_a.insert((pt.case_index, pt.k_index, pt.raw_mode_index), pt.branch_id);
    }
    let sheet0_id = labels_a[&(0, 0, expected_sheet0_raw_a[0][0])];
    let sheet1_id = labels_a[&(0, 0, 1 - expected_sheet0_raw_a[0][0])];
    assert_ne!(sheet0_id, sheet1_id);
    for i in 0..3 {
        for j in 0..3 {
            let raw0 = expected_sheet0_raw_a[i][j];
            let raw1 = 1 - raw0;
            assert_eq!(
                labels_a[&(i as u32, j as u32, raw0)],
                sheet0_id,
                "MCST must assign consistent sheet 0 label at ({i}, {j})"
            );
            assert_eq!(
                labels_a[&(i as u32, j as u32, raw1)],
                sheet1_id,
                "MCST must assign consistent sheet 1 label at ({i}, {j})"
            );
        }
    }

    // Sub-case A2: raise overlap_floor to 0.70 so weak edge (0,0)->(1,0) (s ~= 0.621) drops out
    // (empty matching). MCST must still route around it via high-confidence edges and keep global
    // sheet labels consistent, while flagging plaquette (0,0) as "plaquette_incomplete"!
    let config_a2 = ParametricModeTrackingIR {
        overlap_floor: 0.70,
        ..config_a.clone()
    };
    let sheets_a2 = track_parametric_sheets_2d(&grid_a, &config_a2)
        .expect("Case A2 with 1 severed weak edge must still succeed via MCST detour");
    assert!(
        sheets_a2
            .holonomy_warnings
            .iter()
            .any(|w| w.axis0_index == 0 && w.k_index == 0 && w.kind == "plaquette_incomplete"),
        "severed edge (0,0)->(1,0) must emit plaquette_incomplete on plaquette (0,0), got {:?}",
        sheets_a2.holonomy_warnings
    );
    let mut labels_a2: BTreeMap<(u32, u32, u32), i32> = BTreeMap::new();
    for pt in &sheets_a2.points {
        labels_a2.insert((pt.case_index, pt.k_index, pt.raw_mode_index), pt.branch_id);
    }
    let s0_a2 = labels_a2[&(0, 0, expected_sheet0_raw_a[0][0])];
    let s1_a2 = labels_a2[&(0, 0, 1 - expected_sheet0_raw_a[0][0])];
    for i in 0..3 {
        for j in 0..3 {
            let raw0 = expected_sheet0_raw_a[i][j];
            assert_eq!(labels_a2[&(i as u32, j as u32, raw0)], s0_a2);
            assert_eq!(labels_a2[&(i as u32, j as u32, 1 - raw0)], s1_a2);
        }
    }

    // -------------------------------------------------------------------------
    // Case B: 3x3 grid enclosing a synthetic exceptional/diabolical branch point
    // at the center of plaquette (0, 0) -> (x_c, y_c) = (0.5, 0.5).
    // Around (0.5, 0.5), |v_±(theta)> = (|A> ± e^{i theta/2} |B>) / sqrt(2)
    // has exact edge overlap cos^2(pi/8) ~= 0.8536 >> 0.55 on all 4 boundary
    // edges of plaquette (0, 0), and swaps modes 0 <-> 1 after a full loop!
    // -------------------------------------------------------------------------
    let mut grid_b: Vec<Vec<ParametricStepSpectrum>> = Vec::new();
    let inv_sqrt2 = std::f64::consts::FRAC_1_SQRT_2;
    for i in 0..3 {
        let mut row = Vec::new();
        let theta_b = (i as f64 * 10.0).to_radians();
        let (m0, e1, e2) = xy_canting_frame(theta_b);
        let basis_a = build_tangent_mode(
            &sym_profile,
            e1,
            e2,
            Complex64::new(1.0, 0.0),
            Complex64::new(0.0, 0.0),
            Complex64::new(1.0, 0.0),
        );
        let basis_b = build_tangent_mode(
            &asym_profile,
            e1,
            e2,
            Complex64::new(1.0, 0.0),
            Complex64::new(0.0, 0.0),
            Complex64::new(1.0, 0.0),
        );
        for j in 0..3 {
            let dx = i as f64 - 0.5;
            let dy = j as f64 - 0.5;
            let angle = dy.atan2(dx); // in (-pi, pi]
            let half_phase = Complex64::from_polar(inv_sqrt2, 0.5 * angle);
            let v_plus = combine_modes(&basis_a, Complex64::new(inv_sqrt2, 0.0), &basis_b, half_phase);
            let v_minus = combine_modes(&basis_a, Complex64::new(inv_sqrt2, 0.0), &basis_b, -half_phase);

            row.push(ParametricStepSpectrum {
                case_index: i,
                k_index: j,
                m0_unit: vec![m0; weights.len()],
                mass_weights: weights.clone(),
                topology_fingerprint: Some("mesh-2d-holonomy-v1".to_string()),
                modes: vec![
                    ParametricModeSample {
                        mode_index: 0,
                        freq_hz: 8.0e9,
                        eigenvector: v_plus,
                    },
                    ParametricModeSample {
                        mode_index: 1,
                        freq_hz: 8.2e9,
                        eigenvector: v_minus,
                    },
                ],
            });
        }
        grid_b.push(row);
    }

    let sheets_b = track_parametric_sheets_2d(&grid_b, &config_a)
        .expect("Case B 2D sheet tracking must succeed and flag holonomy");
    assert!(
        sheets_b.holonomy_warnings.iter().any(|w| {
            w.axis0_index == 0 && w.k_index == 0 && w.kind == "plaquette_holonomy_nontrivial"
        }),
        "plaquette (0, 0) enclosing the branch point must emit plaquette_holonomy_nontrivial, got {:?}",
        sheets_b.holonomy_warnings
    );
    // Other plaquettes do not enclose (0.5, 0.5) and must remain holonomy-free.
    for other in [(1, 0), (0, 1), (1, 1)] {
        assert!(
            !sheets_b.holonomy_warnings.iter().any(|w| {
                w.axis0_index == other.0
                    && w.k_index == other.1
                    && w.kind == "plaquette_holonomy_nontrivial"
            }),
            "plaquette {:?} does not enclose the branch point and must not flag nontrivial holonomy",
            other
        );
    }

    // Disabling plaquette_holonomy_check suppresses holonomy diagnostics.
    let config_no_holonomy = ParametricModeTrackingIR {
        plaquette_holonomy_check: false,
        ..config_a.clone()
    };
    let sheets_b_disabled = track_parametric_sheets_2d(&grid_b, &config_no_holonomy)
        .expect("2D tracking with holonomy check disabled must succeed");
    assert!(sheets_b_disabled.holonomy_warnings.is_empty());

    // Dropping a mode at corner (0, 0) must still flag plaquette (0, 0) as incomplete
    // (rotational symmetry of plaquette completeness regardless of start corner).
    let mut grid_drop_corner = grid_a.clone();
    grid_drop_corner[0][0].modes.pop();
    let sheets_drop = track_parametric_sheets_2d(&grid_drop_corner, &config_a)
        .expect("2D tracking with a dropped corner mode must succeed");
    assert!(
        sheets_drop
            .holonomy_warnings
            .iter()
            .any(|w| w.axis0_index == 0 && w.k_index == 0 && w.kind == "plaquette_incomplete"),
        "dropping a mode at corner (0, 0) must emit plaquette_incomplete on plaquette (0, 0), got {:?}",
        sheets_drop.holonomy_warnings
    );
}

#[test]
fn hungarian_rectangular_fixed_cardinality_and_frequency_window() {
    let default_cfg = ParametricModeTrackingIR::default();
    assert!((default_cfg.overlap_floor - 0.55).abs() < 1e-12);

    // 1. Rectangular 3 x 5 (M_i < M_{i+1}): fixed cardinality r = 3 must not degenerate to empty.
    let ov_3x5 = vec![
        vec![0.10, 0.92, 0.20, 0.15, 0.05],
        vec![0.05, 0.10, 0.30, 0.88, 0.20],
        vec![0.12, 0.08, 0.10, 0.25, 0.79],
    ];
    let freqs_3 = vec![5.0e9, 7.0e9, 9.0e9];
    let freqs_5 = vec![3.0e9, 5.1e9, 6.0e9, 7.1e9, 9.2e9];
    let res_3x5 =
        solve_rectangular_hungarian_assignment(&ov_3x5, &freqs_3, &freqs_5, &default_cfg);
    assert_eq!(res_3x5.len(), 3);
    assert_eq!(res_3x5[0].0, 0);
    assert_eq!(res_3x5[0].1, 1);
    assert!((res_3x5[0].2 - 0.92).abs() < 1e-12);
    assert_eq!(res_3x5[1].0, 1);
    assert_eq!(res_3x5[1].1, 3);
    assert!((res_3x5[1].2 - 0.88).abs() < 1e-12);
    assert_eq!(res_3x5[2].0, 2);
    assert_eq!(res_3x5[2].1, 4);
    assert!((res_3x5[2].2 - 0.79).abs() < 1e-12);

    // 2. Rectangular 5 x 3 (M_i > M_{i+1}, transposed case): exact transpose symmetry.
    let mut ov_5x3 = vec![vec![0.0; 3]; 5];
    for m in 0..3 {
        for n in 0..5 {
            ov_5x3[n][m] = ov_3x5[m][n];
        }
    }
    let res_5x3 =
        solve_rectangular_hungarian_assignment(&ov_5x3, &freqs_5, &freqs_3, &default_cfg);
    assert_eq!(res_5x3.len(), 3);
    assert_eq!(
        res_5x3.iter().map(|&(m, n, _)| (m, n)).collect::<Vec<_>>(),
        vec![(1, 0), (3, 1), (4, 2)]
    );

    // 3. Overlap floor blocking (0.55 inclusive, 0.549 blocked) & all-blocked returns empty.
    let ov_floor_boundary = vec![
        vec![0.55, 0.10],
        vec![0.10, 0.549],
    ];
    let res_floor = solve_rectangular_hungarian_assignment(
        &ov_floor_boundary,
        &[5.0e9, 6.0e9],
        &[5.0e9, 6.0e9],
        &default_cfg,
    );
    assert_eq!(res_floor.len(), 1);
    assert_eq!((res_floor[0].0, res_floor[0].1), (0, 0));

    let ov_all_blocked = vec![vec![0.54, 0.20], vec![0.30, 0.50]];
    let res_empty = solve_rectangular_hungarian_assignment(
        &ov_all_blocked,
        &[5.0e9, 6.0e9],
        &[5.0e9, 6.0e9],
        &default_cfg,
    );
    assert!(res_empty.is_empty());

    // 4. Frequency window blocking: high overlap (0.98) outside window is rejected in favor of
    //    in-window pair (0.72), and out-of-window-only row is pruned.
    let cfg_win = ParametricModeTrackingIR {
        frequency_window_hz: Some(0.5e9),
        ..default_cfg.clone()
    };
    let ov_win = vec![
        vec![0.98, 0.72],
        vec![0.95, 0.10],
    ];
    let freqs_from_win = vec![5.0e9, 10.0e9];
    let freqs_to_win = vec![8.0e9, 5.2e9];
    // (0,0): |8.0 - 5.0| = 3.0 GHz > 0.5 GHz -> blocked
    // (0,1): |5.2 - 5.0| = 0.2 GHz <= 0.5 GHz, O = 0.72 >= 0.55 -> allowed
    // (1,0): |8.0 - 10.0| = 2.0 GHz > 0.5 GHz -> blocked
    // (1,1): O = 0.10 < 0.55 -> blocked
    let res_win =
        solve_rectangular_hungarian_assignment(&ov_win, &freqs_from_win, &freqs_to_win, &cfg_win);
    assert_eq!(res_win.len(), 1);
    assert_eq!((res_win[0].0, res_win[0].1), (0, 1));
    assert!((res_win[0].2 - 0.72).abs() < 1e-12);

    // 5. Global optimality of Hungarian vs greedy:
    //    Matrix [[0.90, 0.85], [0.85, 0.40]] with floor 0.55:
    //    - Hungarian picks {(0,1), (1,0)} (2 allowed matches, cost 0.30) over {(0,0), (1,1)} (cost 3.10).
    //    - Greedy commits to (0,0) first and leaves row 1 unmatched (1 match).
    let ov_trap = vec![vec![0.90, 0.85], vec![0.85, 0.40]];
    let f2 = vec![5.0e9, 6.0e9];
    let res_hungarian =
        solve_rectangular_hungarian_assignment(&ov_trap, &f2, &f2, &default_cfg);
    assert_eq!(
        res_hungarian
            .iter()
            .map(|&(m, n, _)| (m, n))
            .collect::<Vec<_>>(),
        vec![(0, 1), (1, 0)]
    );

    let greedy_cfg = ParametricModeTrackingIR {
        method: ModeTrackingMethodIR::OverlapGreedy,
        ..default_cfg
    };
    let res_greedy =
        solve_rectangular_hungarian_assignment(&ov_trap, &f2, &f2, &greedy_cfg);
    assert_eq!(
        res_greedy
            .iter()
            .map(|&(m, n, _)| (m, n))
            .collect::<Vec<_>>(),
        vec![(0, 0)]
    );
}

#[test]
fn topology_mismatch_is_rejected_fail_closed() {
    let weights = vec![1.0e-24, 1.0e-24];
    let m0 = vec![[1.0, 0.0, 0.0]; 2];
    let mode_vec = vec![
        Complex64::new(0.0, 0.0),
        Complex64::new(1.0, 0.0),
        Complex64::new(0.0, 0.0),
        Complex64::new(0.0, 0.0),
        Complex64::new(1.0, 0.0),
        Complex64::new(0.0, 0.0),
    ];

    let make_step = |case_index: usize, k_index: usize, fp: Option<&str>| ParametricStepSpectrum {
        case_index,
        k_index,
        m0_unit: m0.clone(),
        mass_weights: weights.clone(),
        topology_fingerprint: fp.map(str::to_string),
        modes: vec![ParametricModeSample {
            mode_index: 0,
            freq_hz: 6.0e9,
            eigenvector: mode_vec.clone(),
        }],
    };

    let cfg = ParametricModeTrackingIR::default();

    // 1D: differing topology fingerprints must fail closed with TopologyMismatch.
    let steps_diff = vec![
        make_step(0, 0, Some("sha256:mesh-geometry-A")),
        make_step(1, 0, Some("sha256:mesh-geometry-B")),
    ];
    let err_1d = track_parametric_branches_1d(&steps_diff, &cfg)
        .expect_err("differing topology_fingerprint across 1D steps must fail closed");
    assert!(
        matches!(err_1d, ParametricTrackingError::TopologyMismatch { .. }),
        "expected TopologyMismatch, got {err_1d:?}"
    );

    // 1D: Some vs None fingerprint must also fail closed with TopologyMismatch.
    let steps_some_none = vec![
        make_step(0, 0, Some("sha256:mesh-geometry-A")),
        make_step(1, 0, None),
    ];
    let err_some_none = track_parametric_branches_1d(&steps_some_none, &cfg)
        .expect_err("Some vs None topology_fingerprint must fail closed");
    assert!(
        matches!(err_some_none, ParametricTrackingError::TopologyMismatch { .. }),
        "expected TopologyMismatch, got {err_some_none:?}"
    );

    // 2D: mismatch at an interior grid cell must fail closed with TopologyMismatch.
    let grid_diff = vec![
        vec![
            make_step(0, 0, Some("sha256:mesh-A")),
            make_step(0, 1, Some("sha256:mesh-A")),
        ],
        vec![
            make_step(1, 0, Some("sha256:mesh-A")),
            make_step(1, 1, Some("sha256:mesh-B")),
        ],
    ];
    let err_2d = track_parametric_sheets_2d(&grid_diff, &cfg)
        .expect_err("differing topology_fingerprint in 2D grid must fail closed");
    assert!(
        matches!(err_2d, ParametricTrackingError::TopologyMismatch { .. }),
        "expected TopologyMismatch, got {err_2d:?}"
    );

    // Mass-weight mismatch and invalid configuration must also fail closed.
    let mut step_bad_weights = make_step(1, 0, Some("sha256:mesh-A"));
    step_bad_weights.mass_weights[0] *= 2.0;
    let err_weights = track_parametric_branches_1d(
        &[make_step(0, 0, Some("sha256:mesh-A")), step_bad_weights],
        &cfg,
    )
    .expect_err("mass weight mismatch across steps must fail closed");
    assert!(
        matches!(err_weights, ParametricTrackingError::MassWeightMismatch { .. }),
        "expected MassWeightMismatch, got {err_weights:?}"
    );

    let mut bad_cfg = cfg;
    bad_cfg.overlap_floor = 1.5;
    let err_cfg = track_parametric_branches_1d(&[make_step(0, 0, Some("sha256:mesh-A"))], &bad_cfg)
        .expect_err("invalid config must fail closed");
    assert!(
        matches!(err_cfg, ParametricTrackingError::InvalidConfig(_)),
        "expected InvalidConfig, got {err_cfg:?}"
    );
}

fn normalize3(v: [f64; 3]) -> [f64; 3] {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    [v[0] / n, v[1] / n, v[2] / n]
}

fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[test]
fn general_3d_so3_rotation_preserves_algebra_axis_and_tangency() {
    // Choose general out-of-plane 3D unit vectors whose rotation axis v = m_from x m_to
    // has all three Cartesian components strictly non-zero (vx, vy, vz != 0).
    let m_from = normalize3([1.0, 2.0, -3.0]);
    let m_to = normalize3([-3.0, 0.5, 4.0]);
    let axis_v = cross3(m_from, m_to);
    assert!(axis_v[0].abs() > 0.2);
    assert!(axis_v[1].abs() > 0.2);
    assert!(axis_v[2].abs() > 0.2);

    let r = minimal_rotation_so3(m_from, m_to, 1e-6)
        .expect("general 3D non-antiparallel rotation must succeed");

    // 1. Exact transport R m_from == m_to.
    assert!(vec3_dist(mat_mul_vec3(r, m_from), m_to) < 1e-14);

    // 2. Orthogonality R^T R == I and proper rotation det(R) == +1.
    for a in 0..3 {
        for b in 0..3 {
            let entry = r[0][a] * r[0][b] + r[1][a] * r[1][b] + r[2][a] * r[2][b];
            let expected = if a == b { 1.0 } else { 0.0 };
            assert!(
                (entry - expected).abs() < 1e-14,
                "R^T R [{a}][{b}] expected {expected}, got {entry}"
            );
        }
    }
    assert!((det3(r) - 1.0).abs() < 1e-14);

    // 3. Rotation axis invariance: R v == v.
    assert!(
        vec3_dist(mat_mul_vec3(r, axis_v), axis_v) < 1e-14,
        "minimal rotation must fix its own rotation axis v"
    );

    // 4. Complex tangent vector preservation: m_to . (R dm) == 0 and ||R dm|| == ||dm||.
    let project_tangent = |raw: [f64; 3]| -> [f64; 3] {
        let proj = dot3(raw, m_from);
        [
            raw[0] - proj * m_from[0],
            raw[1] - proj * m_from[1],
            raw[2] - proj * m_from[2],
        ]
    };
    let dm_re = project_tangent([3.0, -1.5, 2.2]);
    let dm_im = project_tangent([-0.7, 4.1, 1.3]);
    assert!(dot3(m_from, dm_re).abs() < 1e-14);
    assert!(dot3(m_from, dm_im).abs() < 1e-14);

    let dm_from = vec![
        Complex64::new(dm_re[0], dm_im[0]),
        Complex64::new(dm_re[1], dm_im[1]),
        Complex64::new(dm_re[2], dm_im[2]),
    ];
    let dm_transported = transport_mode_vector(&[m_from], &[m_to], &dm_from, 1e-6)
        .expect("transport_mode_vector must succeed for general 3D rotation");

    let tangency_residual = Complex64::new(m_to[0], 0.0) * dm_transported[0]
        + Complex64::new(m_to[1], 0.0) * dm_transported[1]
        + Complex64::new(m_to[2], 0.0) * dm_transported[2];
    assert!(
        tangency_residual.norm() < 1e-14,
        "transported complex mode must stay tangent to m_to, residual={tangency_residual}"
    );

    let norm_before: f64 = dm_from.iter().map(|c| c.norm_sqr()).sum::<f64>().sqrt();
    let norm_after: f64 = dm_transported
        .iter()
        .map(|c| c.norm_sqr())
        .sum::<f64>()
        .sqrt();
    assert!((norm_after - norm_before).abs() < 1e-14);

    // 5. High mass-weight contrast overlap stays finite and accurate (no exponent underflow).
    let weights_contrast = vec![1.0, 1.0e-200];
    let u_contrast = vec![
        Complex64::new(0.0, 0.0),
        Complex64::new(1.0, 0.0),
        Complex64::new(0.0, 0.0),
        Complex64::new(0.0, 0.0),
        Complex64::new(1.0, 0.0),
        Complex64::new(0.0, 0.0),
    ];
    let v_contrast = vec![
        Complex64::new(0.0, 0.0),
        Complex64::new(1.0e-180, 0.0),
        Complex64::new(0.0, 0.0),
        Complex64::new(0.0, 0.0),
        Complex64::new(1.0e-180, 0.0),
        Complex64::new(0.0, 0.0),
    ];
    let ov_contrast = squared_mass_weighted_overlap(&u_contrast, &v_contrast, &weights_contrast)
        .expect("high-contrast overlap must remain finite");
    assert!((ov_contrast - 1.0).abs() < 1e-12);
}

#[test]
fn inactive_padding_sites_ignored_in_1d_and_2d_tracking() {
    // Layout: 4 sites total:
    //   site 0: active (w = 1.5e-24)
    //   site 1: inactive padding (w = 0.0, m0 = [0, 0, 0])
    //   site 2: active (w = 2.0e-24)
    //   site 3: inactive padding (w = 0.0, m0 flips antiparallel +1x <-> -1x with huge mode noise!)
    let weights = vec![1.5e-24, 0.0, 2.0e-24, 0.0];

    let mut steps = Vec::new();
    for i in 0..4 {
        let theta = (i as f64 * 12.0).to_radians(); // smooth 12 deg/step on active sites
        let (m0, e1, e2) = xy_canting_frame(theta);
        let anti_pad = if i % 2 == 0 {
            [1.0, 0.0, 0.0]
        } else {
            [-1.0, 0.0, 0.0]
        };
        let m0_unit = vec![m0, [0.0, 0.0, 0.0], m0, anti_pad];

        let mut vec_mode = vec![Complex64::new(0.0, 0.0); weights.len() * 3];
        for &active_q in &[0usize, 2usize] {
            let base = active_q * 3;
            for axis in 0..3 {
                vec_mode[base + axis] =
                    Complex64::new(e1[axis], 0.5 * e2[axis]) * Complex64::from_polar(1.0, 0.4 * i as f64);
            }
        }
        // Inject huge finite garbage on inactive padding sites (must have zero effect).
        vec_mode[3] = Complex64::new(1.0e12, -1.0e12);
        vec_mode[9] = Complex64::new(-5.0e15, 3.0e15);

        steps.push(ParametricStepSpectrum {
            case_index: i,
            k_index: 0,
            m0_unit,
            mass_weights: weights.clone(),
            topology_fingerprint: Some("mesh-padded-v1".to_string()),
            modes: vec![ParametricModeSample {
                mode_index: 0,
                freq_hz: (6.0 + 0.2 * i as f64) * 1.0e9,
                eigenvector: vec_mode,
            }],
        });
    }

    // Direct check_switching_boundary must ignore inactive antiparallel & zero sites.
    let (dm, min_c, marker) = check_switching_boundary(
        0,
        0,
        1,
        &steps[0].m0_unit,
        &steps[1].m0_unit,
        &weights,
        0.35,
        1e-6,
    );
    assert!(marker.is_none(), "inactive antiparallel site must not trigger SwitchingBoundary");
    assert!(dm < 0.25 && min_c > 0.95);

    // Non-finite switching_threshold or antiparallel_eps must fail-safe (trigger rather than pass).
    let (_, _, nan_thresh_marker) = check_switching_boundary(
        0,
        0,
        1,
        &steps[0].m0_unit,
        &steps[1].m0_unit,
        &weights,
        f64::NAN,
        1e-6,
    );
    assert!(
        nan_thresh_marker.is_some(),
        "NaN switching_threshold must fail-safe by emitting a SwitchingBoundary"
    );
    let (_, _, nan_eps_marker) = check_switching_boundary(
        0,
        0,
        1,
        &steps[0].m0_unit,
        &steps[1].m0_unit,
        &weights,
        0.35,
        f64::NAN,
    );
    let nan_eps_marker =
        nan_eps_marker.expect("NaN antiparallel_eps must fail-safe by emitting a SwitchingBoundary");
    assert!(nan_eps_marker.antiparallel_triggered);

    // 1D tracking across padded meshes must succeed cleanly with zero false boundaries.
    let cfg = ParametricModeTrackingIR {
        track_axes: vec!["B_ext_x".to_string()],
        ..ParametricModeTrackingIR::default()
    };
    let summary_1d = track_parametric_branches_1d(&steps, &cfg)
        .expect("1D tracking with inactive padding sites must succeed");
    assert!(summary_1d.switching_boundaries.is_empty());
    for interval in 0..3 {
        let min_ov = summary_1d.matched_min_overlap_per_interval[interval]
            .expect("each interval must match cleanly");
        assert!(min_ov > 0.999999999999);
    }
    let b0 = summary_1d.points[0].branch_id;
    assert!(summary_1d.points.iter().all(|pt| pt.branch_id == b0));

    // 2D tracking across padded meshes must also succeed cleanly with zero false boundaries.
    let grid_2d: Vec<Vec<ParametricStepSpectrum>> = steps
        .iter()
        .map(|s| {
            (0..2)
                .map(|k_idx| ParametricStepSpectrum {
                    k_index: k_idx,
                    ..s.clone()
                })
                .collect()
        })
        .collect();
    let sheets_2d = track_parametric_sheets_2d(&grid_2d, &cfg)
        .expect("2D tracking with inactive padding sites must succeed");
    assert!(sheets_2d.switching_boundaries.is_empty());
    assert!(sheets_2d.holonomy_warnings.is_empty());
    let sheet_id = sheets_2d.points[0].branch_id;
    assert!(sheets_2d.points.iter().all(|pt| pt.branch_id == sheet_id));
}

#[test]
fn equilibrium_mismatch_along_k_is_rejected_fail_closed() {
    let weights = vec![1.0e-24, 1.0e-24];
    let make_cell = |case_index: usize, k_index: usize, theta_rad: f64| {
        let (m0, e1, e2) = xy_canting_frame(theta_rad);
        let eigenvector = build_tangent_mode(
            &[1.0, 1.0],
            e1,
            e2,
            Complex64::new(1.0, 0.0),
            Complex64::new(0.0, 0.5),
            Complex64::new(1.0, 0.0),
        );
        ParametricStepSpectrum {
            case_index,
            k_index,
            m0_unit: vec![m0; 2],
            mass_weights: weights.clone(),
            topology_fingerprint: Some("mesh-k-inv-v1".to_string()),
            modes: vec![ParametricModeSample {
                mode_index: 10,
                freq_hz: 7.0e9,
                eigenvector,
            }],
        }
    };

    let cfg = ParametricModeTrackingIR {
        track_axes: vec!["B_ext_x".to_string(), "k".to_string()],
        ..ParametricModeTrackingIR::default()
    };

    // Tilted m0 along k by 0.01 rad (> 1e-6) must fail closed with EquilibriumMismatchAlongK.
    let bad_grid = vec![
        vec![make_cell(0, 0, 0.0), make_cell(0, 1, 0.01)],
        vec![make_cell(1, 0, 0.1), make_cell(1, 1, 0.1)],
    ];
    let err = track_parametric_sheets_2d(&bad_grid, &cfg)
        .expect_err("varying m0 along k-axis must fail closed");
    match err {
        ParametricTrackingError::EquilibriumMismatchAlongK {
            axis0_index,
            k_index,
            site_index,
            max_delta,
        } => {
            assert_eq!(axis0_index, 0);
            assert_eq!(k_index, 1);
            assert_eq!(site_index, 0);
            assert!(max_delta > 1.0e-6);
        }
        other => panic!("expected EquilibriumMismatchAlongK, got {other:?}"),
    }

    // Tiny FP round-off jitter (< 1e-9) along k is accepted cleanly.
    let ok_grid = vec![
        vec![make_cell(0, 0, 0.0), make_cell(0, 1, 1.0e-9)],
        vec![make_cell(1, 0, 0.1), make_cell(1, 1, 0.1 + 1.0e-9)],
    ];
    let sheets_ok = track_parametric_sheets_2d(&ok_grid, &cfg)
        .expect("tiny FP jitter below 1e-6 along k must be accepted");
    assert!(sheets_ok.holonomy_warnings.is_empty());

    // Verify non-zero-based mode_index values (e.g. 10 and 20) appear in holonomy warning detail.
    let sym_profile = vec![1.0, 1.0];
    let asym_profile = vec![1.0, -1.0];
    let inv_sqrt2 = std::f64::consts::FRAC_1_SQRT_2;
    let mut holonomy_grid = Vec::new();
    for i in 0..2 {
        let mut row = Vec::new();
        let (m0, e1, e2) = xy_canting_frame(i as f64 * 0.15);
        let basis_a = build_tangent_mode(
            &sym_profile,
            e1,
            e2,
            Complex64::new(1.0, 0.0),
            Complex64::new(0.0, 0.0),
            Complex64::new(1.0, 0.0),
        );
        let basis_b = build_tangent_mode(
            &asym_profile,
            e1,
            e2,
            Complex64::new(1.0, 0.0),
            Complex64::new(0.0, 0.0),
            Complex64::new(1.0, 0.0),
        );
        for j in 0..2 {
            let angle = (j as f64 - 0.5).atan2(i as f64 - 0.5);
            let half_phase = Complex64::from_polar(inv_sqrt2, 0.5 * angle);
            let v_plus =
                combine_modes(&basis_a, Complex64::new(inv_sqrt2, 0.0), &basis_b, half_phase);
            let v_minus =
                combine_modes(&basis_a, Complex64::new(inv_sqrt2, 0.0), &basis_b, -half_phase);
            row.push(ParametricStepSpectrum {
                case_index: i,
                k_index: j,
                m0_unit: vec![m0; 2],
                mass_weights: weights.clone(),
                topology_fingerprint: Some("mesh-holonomy-ids".to_string()),
                modes: vec![
                    ParametricModeSample {
                        mode_index: 10,
                        freq_hz: 8.0e9,
                        eigenvector: v_plus,
                    },
                    ParametricModeSample {
                        mode_index: 20,
                        freq_hz: 8.2e9,
                        eigenvector: v_minus,
                    },
                ],
            });
        }
        holonomy_grid.push(row);
    }
    let holonomy_res =
        track_parametric_sheets_2d(&holonomy_grid, &cfg).expect("holonomy grid must succeed");
    let warning = holonomy_res
        .holonomy_warnings
        .iter()
        .find(|w| w.kind == "plaquette_holonomy_nontrivial")
        .expect("must emit plaquette_holonomy_nontrivial");
    assert!(
        warning.detail.contains("10->20") && warning.detail.contains("20->10"),
        "holonomy detail must report raw mode_index values (10->20, 20->10), got: {}",
        warning.detail
    );
}
