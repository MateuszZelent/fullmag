use fullmag_application::{
    propose_bisection_midpoints_1d, propose_bisection_midpoints_2d, AdaptiveBisectionReport,
    BisectionTriggerReason, ProposedBisectionPoint,
};
use fullmag_ir::{
    AdaptiveBisectionPolicyIR, PlaquetteHolonomyWarningIR, SweepInitialStateSeed,
    SweepStatePolicy, SwitchingBoundaryMarkerIR, TrackedParametricPointIR,
    TrackedParametricSheets2DIR, TrackedParametricSummary1DIR,
};

const MU_0_SI: f64 = 4.0e-7 * std::f64::consts::PI;

fn mt_to_a_per_m(mt: f64) -> f64 {
    (mt * 1.0e-3) / MU_0_SI
}

fn enabled_policy(min_step_si: f64) -> AdaptiveBisectionPolicyIR {
    AdaptiveBisectionPolicyIR {
        enabled: true,
        max_depth: 3,
        max_additional_cases: 16,
        min_step_si: Some(min_step_si),
        overlap_trigger_threshold: 0.75,
        equilibrium_jump_trigger: 0.15,
        soft_mode_frequency_hz: None,
        holonomy_trigger: true,
    }
}

fn independent_policy() -> SweepStatePolicy {
    SweepStatePolicy::Independent {
        seed: SweepInitialStateSeed::AuthoredInitialState,
    }
}

fn continuation_policy() -> SweepStatePolicy {
    SweepStatePolicy::Continuation {
        carry_ports: Vec::new(),
        rollback_supervisor: None,
    }
}

fn pipelined_policy() -> SweepStatePolicy {
    SweepStatePolicy::PipelinedContinuation {
        carry_ports: Vec::new(),
        rollback_supervisor: None,
        sequential_prefix_until_stage_id: "relax".to_string(),
    }
}

#[test]
fn overlap_dip_and_unmatched_mode_propose_midpoints_sorted_by_priority_and_capped_by_budget() {
    // 5 baseline field samples: 0, 10, 20, 30, 40 mT -> 4 intervals.
    // Interval 0: smooth high matched overlap (0.94) -> MUST NOT trigger
    // Interval 1: moderate overlap dip (0.62 < 0.75) -> triggers LowMatchedOverlap
    // Interval 2: severe overlap dip (0.28 < 0.75) -> higher priority than Interval 1
    // Interval 3: unmatched tracked mode (unmatched_count = 2) -> highest priority of the three
    let axis_values_si: Vec<f64> = [0.0, 10.0, 20.0, 30.0, 40.0]
        .into_iter()
        .map(mt_to_a_per_m)
        .collect();
    let interval_depths = vec![0u8; 4];

    let summary = TrackedParametricSummary1DIR {
        axis_len: 5,
        mode_count: 4,
        matched_min_overlap_per_interval: vec![Some(0.94), Some(0.62), Some(0.28), Some(0.81)],
        unmatched_count_per_interval: vec![0, 0, 0, 2],
        max_delta_m_per_interval: vec![0.01, 0.02, 0.03, 0.02],
        switching_boundaries: Vec::new(),
        points: Vec::new(),
    };

    // Budget allows 4 total additional cases, 2 already inserted -> remaining budget = 2!
    let mut policy = enabled_policy(mt_to_a_per_m(0.5));
    policy.max_additional_cases = 4;

    let report: AdaptiveBisectionReport = propose_bisection_midpoints_1d(
        &axis_values_si,
        &interval_depths,
        None,
        &summary,
        &independent_policy(),
        &policy,
        2,
    )
    .expect("valid 1D summary must produce adaptive bisection report");

    assert!(
        report.capped_by_budget,
        "3 triggered intervals with remaining budget 2 must set capped_by_budget=true"
    );
    assert!(report.stopped_at_min_step_intervals.is_empty());
    assert!(report.skipped_max_depth_intervals.is_empty());
    assert_eq!(report.proposals.len(), 2);

    // Priority descending: Interval 3 (unmatched_count=2) > Interval 2 (overlap 0.28) > Interval 1 (overlap 0.62, truncated).
    let p0: &ProposedBisectionPoint = &report.proposals[0];
    let p1: &ProposedBisectionPoint = &report.proposals[1];
    assert_eq!((p0.left_sample_index, p0.right_sample_index), (3, 4));
    assert_eq!((p1.left_sample_index, p1.right_sample_index), (2, 3));
    assert!(
        p0.priority_score > p1.priority_score,
        "higher severity interval must sort first: {} vs {}",
        p0.priority_score,
        p1.priority_score
    );

    // Deterministic collision-free refinement IDs continuing from already_inserted_cases = 2!
    assert_eq!(p0.refinement_case_id, "case_ref_1_0002");
    assert_eq!(p1.refinement_case_id, "case_ref_1_0003");
    assert_eq!(p0.next_depth, 1);
    assert_eq!(p1.next_depth, 1);

    assert!((p0.midpoint_si - mt_to_a_per_m(35.0)).abs() < 1e-6);
    assert!((p1.midpoint_si - mt_to_a_per_m(25.0)).abs() < 1e-6);

    assert!(p0
        .triggers
        .contains(&BisectionTriggerReason::UnmatchedTrackedMode { unmatched_count: 2 }));
    assert!(p1.triggers.contains(&BisectionTriggerReason::LowMatchedOverlap {
        min_overlap: 0.28,
        threshold: 0.75,
    }));

    // Independent sweep MUST NOT carry a left seed or flag continuation reverify.
    assert_eq!(p0.seed_from_left_case_index, None);
    assert!(!p0.requires_continuation_reverify);
    assert_eq!(p1.seed_from_left_case_index, None);
    assert!(!p1.requires_continuation_reverify);

    // Verify deterministic tie-breaker by left_sample_index when two intervals have identical scores.
    let tie_summary = TrackedParametricSummary1DIR {
        axis_len: 5,
        mode_count: 2,
        matched_min_overlap_per_interval: vec![Some(0.95), Some(0.40), Some(0.95), Some(0.40)],
        unmatched_count_per_interval: vec![0, 0, 0, 0],
        max_delta_m_per_interval: vec![0.01, 0.01, 0.01, 0.01],
        switching_boundaries: Vec::new(),
        points: Vec::new(),
    };
    let tie_report = propose_bisection_midpoints_1d(
        &axis_values_si,
        &interval_depths,
        None,
        &tie_summary,
        &independent_policy(),
        &enabled_policy(mt_to_a_per_m(0.5)),
        0,
    )
    .unwrap();
    assert_eq!(tie_report.proposals.len(), 2);
    assert_eq!(tie_report.proposals[0].left_sample_index, 1);
    assert_eq!(tie_report.proposals[1].left_sample_index, 3);
    assert_eq!(tie_report.proposals[0].refinement_case_id, "case_ref_1_0000");
    assert_eq!(tie_report.proposals[1].refinement_case_id, "case_ref_1_0001");
}

#[test]
fn continuation_switching_boundary_seeds_strictly_from_left_endpoint_and_flags_reverify() {
    // 4 samples along hysteresis branch: +100, +20, -20, -100 mT.
    // Interval (0, 1): smooth overlap dip only (0.60 < 0.75, delta_m = 0.04 <= 0.15) -> seed left (0), reverify = false.
    // Interval (1, 2): SwitchingBoundary (delta_m = 1.85, antiparallel = true) -> seed left (1), NEVER right (2), reverify = true.
    // Interval (2, 3): EquilibriumJump (delta_m = 0.25 > 0.15, no switching marker) -> seed left (2), reverify = true.
    let axis_values_si: Vec<f64> = [100.0, 20.0, -20.0, -100.0]
        .into_iter()
        .map(mt_to_a_per_m)
        .collect();
    let interval_depths = vec![0u8, 1u8, 0u8];

    let summary = TrackedParametricSummary1DIR {
        axis_len: 4,
        mode_count: 3,
        matched_min_overlap_per_interval: vec![Some(0.60), None, Some(0.88)],
        unmatched_count_per_interval: vec![0, 3, 0],
        max_delta_m_per_interval: vec![0.04, 1.85, 0.25],
        switching_boundaries: vec![SwitchingBoundaryMarkerIR {
            axis_index: 0,
            between_samples: (1, 2),
            max_delta_m: 1.85,
            antiparallel_triggered: true,
        }],
        points: Vec::new(),
    };

    let policy = enabled_policy(mt_to_a_per_m(0.5));

    for state_policy in [continuation_policy(), pipelined_policy()] {
        let report = propose_bisection_midpoints_1d(
            &axis_values_si,
            &interval_depths,
            None,
            &summary,
            &state_policy,
            &policy,
            0,
        )
        .expect("continuation refinement planning must succeed");

        assert_eq!(report.proposals.len(), 3);
        assert!(!report.capped_by_budget);

        // Priority 0: SwitchingBoundary on (1, 2) at midpoint 0 mT, depth 1 -> 2.
        let p_switch = &report.proposals[0];
        assert_eq!((p_switch.left_sample_index, p_switch.right_sample_index), (1, 2));
        assert_eq!(p_switch.next_depth, 2);
        assert_eq!(p_switch.refinement_case_id, "case_ref_2_0000");
        assert!(p_switch.midpoint_si.abs() < 1e-6);
        assert_eq!(
            p_switch.seed_from_left_case_index,
            Some(1),
            "hysteresis causality MUST seed strictly from left endpoint 1, never right endpoint 2"
        );
        assert!(
            p_switch.requires_continuation_reverify,
            "SwitchingBoundary under Continuation/PipelinedContinuation must flag reverify"
        );
        assert!(p_switch
            .triggers
            .contains(&BisectionTriggerReason::SwitchingBoundary {
                max_delta_m: 1.85,
                antiparallel: true,
            }));

        // Priority 1: EquilibriumJump on (2, 3) at midpoint -60 mT.
        let p_jump = &report.proposals[1];
        assert_eq!((p_jump.left_sample_index, p_jump.right_sample_index), (2, 3));
        assert_eq!(p_jump.seed_from_left_case_index, Some(2));
        assert!(
            p_jump.requires_continuation_reverify,
            "EquilibriumJump under Continuation/PipelinedContinuation must flag reverify"
        );
        assert!(p_jump
            .triggers
            .contains(&BisectionTriggerReason::EquilibriumJump {
                max_delta_m: 0.25,
                threshold: 0.15,
            }));

        // Priority 2: Pure overlap dip on (0, 1) at midpoint +60 mT.
        let p_ov = &report.proposals[2];
        assert_eq!((p_ov.left_sample_index, p_ov.right_sample_index), (0, 1));
        assert_eq!(p_ov.seed_from_left_case_index, Some(0));
        assert!(
            !p_ov.requires_continuation_reverify,
            "smooth overlap dip without EquilibriumJump or SwitchingBoundary does not require continuation reverify"
        );
    }
}

#[test]
fn min_step_si_and_max_depth_terminate_bisection_cleanly_on_true_discontinuity() {
    // Descending hysteresis scan from +300 mT to -300 mT with a true switching discontinuity:
    // Interval (0, 1): +300 mT -> +100 mT, depth == max_depth (3) -> skipped_max_depth_intervals
    // Interval (1, 2): +100 mT -> +98.5 mT (width = 1.5 mT < 2 * 1.0 mT) -> stopped_at_min_step_intervals
    // Interval (2, 3): +98.5 mT -> -300 mT (width = 398.5 mT >= 2 * 1.0 mT, depth = 1) -> bisected at -100.75 mT!
    let axis_values_si: Vec<f64> = [300.0, 100.0, 98.5, -300.0]
        .into_iter()
        .map(mt_to_a_per_m)
        .collect();
    let interval_depths = vec![3u8, 1u8, 1u8];

    let summary = TrackedParametricSummary1DIR {
        axis_len: 4,
        mode_count: 2,
        matched_min_overlap_per_interval: vec![None, None, None],
        unmatched_count_per_interval: vec![2, 2, 2],
        max_delta_m_per_interval: vec![1.9, 1.95, 1.8],
        switching_boundaries: vec![
            SwitchingBoundaryMarkerIR {
                axis_index: 0,
                between_samples: (0, 1),
                max_delta_m: 1.9,
                antiparallel_triggered: false,
            },
            SwitchingBoundaryMarkerIR {
                axis_index: 0,
                between_samples: (1, 2),
                max_delta_m: 1.95,
                antiparallel_triggered: true,
            },
            SwitchingBoundaryMarkerIR {
                axis_index: 0,
                between_samples: (2, 3),
                max_delta_m: 1.8,
                antiparallel_triggered: false,
            },
        ],
        points: Vec::new(),
    };

    let policy = enabled_policy(mt_to_a_per_m(1.0));
    let report = propose_bisection_midpoints_1d(
        &axis_values_si,
        &interval_depths,
        None,
        &summary,
        &continuation_policy(),
        &policy,
        0,
    )
    .expect("termination check must succeed cleanly");

    assert_eq!(report.skipped_max_depth_intervals, vec![(0, 1)]);
    assert_eq!(report.stopped_at_min_step_intervals, vec![(1, 2)]);
    assert_eq!(report.proposals.len(), 1);
    let p = &report.proposals[0];
    assert_eq!((p.left_sample_index, p.right_sample_index), (2, 3));
    assert_eq!(p.next_depth, 2);
    assert!((p.midpoint_si - mt_to_a_per_m(-100.75)).abs() < 1e-6);
    assert_eq!(p.seed_from_left_case_index, Some(2));
    assert!(p.requires_continuation_reverify);

    // Iterated bisection across a descending scan (+300 mT -> -300 mT) with a fixed step discontinuity
    // at 0 mT must converge in finite rounds and terminate cleanly via stopped_at_min_step_intervals.
    let mut coords = vec![mt_to_a_per_m(300.0), mt_to_a_per_m(-300.0)];
    let mut depths = vec![0u8];
    let mut inserted = 0u32;
    let mut iter_policy = enabled_policy(mt_to_a_per_m(100.0));
    iter_policy.max_depth = 8;

    let mut terminated_by_min_step = false;
    for _round in 0..16 {
        let n_int = coords.len() - 1;
        // Discontinuity lives in whichever descending interval brackets 0.0.
        let mut sbs = Vec::new();
        let mut max_dm = vec![0.01; n_int];
        let mut min_ov = vec![Some(0.99); n_int];
        let mut unmatched = vec![0usize; n_int];
        for i in 0..n_int {
            if coords[i] >= 0.0 && coords[i + 1] < 0.0 {
                max_dm[i] = 2.0;
                min_ov[i] = None;
                unmatched[i] = 2;
                sbs.push(SwitchingBoundaryMarkerIR {
                    axis_index: 0,
                    between_samples: (i, i + 1),
                    max_delta_m: 2.0,
                    antiparallel_triggered: true,
                });
            }
        }
        let s = TrackedParametricSummary1DIR {
            axis_len: coords.len(),
            mode_count: 2,
            matched_min_overlap_per_interval: min_ov,
            unmatched_count_per_interval: unmatched,
            max_delta_m_per_interval: max_dm,
            switching_boundaries: sbs,
            points: Vec::new(),
        };
        let r = propose_bisection_midpoints_1d(
            &coords,
            &depths,
            None,
            &s,
            &continuation_policy(),
            &iter_policy,
            inserted,
        )
        .unwrap();
        if r.proposals.is_empty() {
            terminated_by_min_step = !r.stopped_at_min_step_intervals.is_empty();
            break;
        }
        assert_eq!(r.proposals.len(), 1);
        let prop = &r.proposals[0];
        let idx = prop.left_sample_index;
        coords.insert(idx + 1, prop.midpoint_si);
        depths[idx] = prop.next_depth;
        depths.insert(idx + 1, prop.next_depth);
        inserted += 1;
    }
    assert!(
        terminated_by_min_step,
        "repeated bisection of descending +300 -> -300 mT discontinuity must stop cleanly at min_step_si"
    );
    // Width 600 mT -> 300 mT -> 150 mT (< 2 * 100 mT): exactly 2 insertions!
    assert_eq!(inserted, 2);
}

#[test]
fn soft_mode_and_2d_plaquette_holonomy_trigger_bisection_midpoints() {
    // 1. 1D SoftMode trigger: min_mode_freq_hz drops below 1.0 GHz at sample 2 (0.4 GHz),
    //    bracketing BOTH interval (1, 2) and interval (2, 3)!
    let axis_values_si: Vec<f64> = [10.0, 20.0, 30.0, 40.0]
        .into_iter()
        .map(mt_to_a_per_m)
        .collect();
    let interval_depths = vec![0u8; 3];
    let summary = TrackedParametricSummary1DIR {
        axis_len: 4,
        mode_count: 2,
        matched_min_overlap_per_interval: vec![Some(0.95), Some(0.95), Some(0.95)],
        unmatched_count_per_interval: vec![0, 0, 0],
        max_delta_m_per_interval: vec![0.01, 0.01, 0.01],
        switching_boundaries: Vec::new(),
        points: Vec::new(),
    };
    let min_freqs = vec![Some(5.0e9), Some(3.0e9), Some(0.4e9), Some(2.5e9)];
    let mut policy = enabled_policy(mt_to_a_per_m(0.5));
    policy.soft_mode_frequency_hz = Some(1.0e9);

    let report_1d = propose_bisection_midpoints_1d(
        &axis_values_si,
        &interval_depths,
        Some(&min_freqs),
        &summary,
        &independent_policy(),
        &policy,
        0,
    )
    .expect("1D soft mode bisection must succeed");

    assert_eq!(report_1d.proposals.len(), 2);
    assert_eq!(report_1d.proposals[0].left_sample_index, 1);
    assert_eq!(report_1d.proposals[1].left_sample_index, 2);
    for p in &report_1d.proposals {
        assert!(p.triggers.contains(&BisectionTriggerReason::SoftMode {
            min_freq_hz: 0.4e9,
            threshold_hz: 1.0e9,
        }));
    }

    // 2. 2D PlaquetteHolonomy + SwitchingBoundary + deduplication across multiple k plaquettes.
    let sheets = TrackedParametricSheets2DIR {
        axis0_len: 4,
        k_len: 4,
        mode_count: 2,
        switching_boundaries: vec![SwitchingBoundaryMarkerIR {
            axis_index: 0,
            between_samples: (2, 3),
            max_delta_m: 1.4,
            antiparallel_triggered: false,
        }],
        holonomy_warnings: vec![
            PlaquetteHolonomyWarningIR {
                axis0_index: 0,
                k_index: 1,
                kind: "plaquette_holonomy_nontrivial".to_string(),
                detail: "plaquette (0, 1) swap 0->1, 1->0".to_string(),
            },
            PlaquetteHolonomyWarningIR {
                axis0_index: 0,
                k_index: 2,
                kind: "plaquette_holonomy_nontrivial".to_string(),
                detail: "plaquette (0, 2) swap 0->1, 1->0".to_string(),
            },
            // Duplicate k_index on same interval must deduplicate cleanly.
            PlaquetteHolonomyWarningIR {
                axis0_index: 0,
                k_index: 1,
                kind: "plaquette_holonomy_nontrivial".to_string(),
                detail: "duplicate marker".to_string(),
            },
            // Incomplete plaquette warning alone is NOT nontrivial holonomy.
            PlaquetteHolonomyWarningIR {
                axis0_index: 1,
                k_index: 0,
                kind: "plaquette_incomplete".to_string(),
                detail: "incomplete boundary".to_string(),
            },
        ],
        // Include high-overlap 2D points on interval (1, 2) so it stays untriggered,
        // and low-overlap point on (0, 1) k=0 to prove per-edge 2D overlap also merges cleanly!
        points: vec![
            TrackedParametricPointIR {
                case_index: 0,
                k_index: 0,
                raw_mode_index: 0,
                branch_id: 0,
                overlap_prev_axis0: None,
                overlap_prev_k: None,
            },
            TrackedParametricPointIR {
                case_index: 1,
                k_index: 0,
                raw_mode_index: 0,
                branch_id: 0,
                overlap_prev_axis0: Some(0.55),
                overlap_prev_k: None,
            },
            TrackedParametricPointIR {
                case_index: 2,
                k_index: 0,
                raw_mode_index: 0,
                branch_id: 0,
                overlap_prev_axis0: Some(0.96),
                overlap_prev_k: None,
            },
        ],
    };

    let report_2d = propose_bisection_midpoints_2d(
        &axis_values_si,
        &interval_depths,
        &sheets,
        &continuation_policy(),
        &policy,
        0,
    )
    .expect("2D bisection must succeed");

    // Expect exactly 2 unique intervals: (2, 3) from SwitchingBoundary (higher priority) and (0, 1) from Holonomy + LowMatchedOverlap.
    assert_eq!(report_2d.proposals.len(), 2);
    let p_sb = &report_2d.proposals[0];
    assert_eq!((p_sb.left_sample_index, p_sb.right_sample_index), (2, 3));
    assert_eq!(p_sb.seed_from_left_case_index, Some(2));
    assert!(p_sb.requires_continuation_reverify);
    assert!(p_sb
        .triggers
        .contains(&BisectionTriggerReason::SwitchingBoundary {
            max_delta_m: 1.4,
            antiparallel: false,
        }));

    let p_hol = &report_2d.proposals[1];
    assert_eq!((p_hol.left_sample_index, p_hol.right_sample_index), (0, 1));
    assert_eq!(p_hol.seed_from_left_case_index, Some(0));
    assert!(!p_hol.requires_continuation_reverify);
    assert!(p_hol
        .triggers
        .contains(&BisectionTriggerReason::PlaquetteHolonomy { k_index: 1 }));
    assert!(p_hol
        .triggers
        .contains(&BisectionTriggerReason::PlaquetteHolonomy { k_index: 2 }));
    assert_eq!(
        p_hol
            .triggers
            .iter()
            .filter(|t| matches!(t, BisectionTriggerReason::PlaquetteHolonomy { .. }))
            .count(),
        2,
        "duplicate plaquette (0, 1) warnings must be deduplicated"
    );
    assert!(p_hol
        .triggers
        .contains(&BisectionTriggerReason::LowMatchedOverlap {
            min_overlap: 0.55,
            threshold: 0.75,
        }));

    // When holonomy_trigger = false, plaquette_holonomy_nontrivial alone MUST NOT trigger.
    let mut no_hol_policy = policy.clone();
    no_hol_policy.holonomy_trigger = false;
    let sheets_hol_only = TrackedParametricSheets2DIR {
        axis0_len: 4,
        k_len: 4,
        mode_count: 2,
        switching_boundaries: Vec::new(),
        holonomy_warnings: vec![PlaquetteHolonomyWarningIR {
            axis0_index: 0,
            k_index: 1,
            kind: "plaquette_holonomy_nontrivial".to_string(),
            detail: "holonomy".to_string(),
        }],
        points: Vec::new(),
    };
    let report_no_hol = propose_bisection_midpoints_2d(
        &axis_values_si,
        &interval_depths,
        &sheets_hol_only,
        &independent_policy(),
        &no_hol_policy,
        0,
    )
    .unwrap();
    assert!(report_no_hol.proposals.is_empty());
}

#[test]
fn rejects_invalid_policy_non_finite_values_length_mismatches_and_out_of_bounds_markers() {
    let coords = vec![0.0, 100.0, 200.0];
    let depths = vec![0u8, 0u8];
    let base_summary = TrackedParametricSummary1DIR {
        axis_len: 3,
        mode_count: 2,
        matched_min_overlap_per_interval: vec![Some(0.9), Some(0.9)],
        unmatched_count_per_interval: vec![0, 0],
        max_delta_m_per_interval: vec![0.01, 0.01],
        switching_boundaries: Vec::new(),
        points: Vec::new(),
    };

    // 1. Disabled policy returns empty report cleanly.
    let disabled = AdaptiveBisectionPolicyIR::default();
    let empty = propose_bisection_midpoints_1d(
        &coords,
        &depths,
        None,
        &base_summary,
        &independent_policy(),
        &disabled,
        0,
    )
    .expect("disabled valid policy must return empty report");
    assert!(empty.proposals.is_empty());

    // 2. Invalid policy (enabled without min_step_si) fails closed.
    let bad_policy = AdaptiveBisectionPolicyIR {
        enabled: true,
        min_step_si: None,
        ..AdaptiveBisectionPolicyIR::default()
    };
    assert!(propose_bisection_midpoints_1d(
        &coords,
        &depths,
        None,
        &base_summary,
        &independent_policy(),
        &bad_policy,
        0,
    )
    .is_err());

    let valid_policy = enabled_policy(1.0);

    // 3. Non-finite axis_values_si (NaN / Inf) fails closed.
    for bad_coords in [vec![0.0, f64::NAN, 200.0], vec![0.0, f64::INFINITY, 200.0]] {
        assert!(propose_bisection_midpoints_1d(
            &bad_coords,
            &depths,
            None,
            &base_summary,
            &independent_policy(),
            &valid_policy,
            0,
        )
        .is_err());
    }

    // 4. NaN in max_delta_m / matched_min_overlap / min_mode_freq_hz fails closed (never silently swallowed).
    let mut nan_dm = base_summary.clone();
    nan_dm.max_delta_m_per_interval[0] = f64::NAN;
    assert!(propose_bisection_midpoints_1d(
        &coords,
        &depths,
        None,
        &nan_dm,
        &independent_policy(),
        &valid_policy,
        0,
    )
    .is_err());

    let mut nan_ov = base_summary.clone();
    nan_ov.matched_min_overlap_per_interval[1] = Some(f64::NAN);
    assert!(propose_bisection_midpoints_1d(
        &coords,
        &depths,
        None,
        &nan_ov,
        &independent_policy(),
        &valid_policy,
        0,
    )
    .is_err());

    let mut soft_policy = valid_policy.clone();
    soft_policy.soft_mode_frequency_hz = Some(1.0e9);
    let nan_freqs = vec![Some(2.0e9), Some(f64::NAN), Some(2.0e9)];
    assert!(propose_bisection_midpoints_1d(
        &coords,
        &depths,
        Some(&nan_freqs),
        &base_summary,
        &independent_policy(),
        &soft_policy,
        0,
    )
    .is_err());

    // 5. Out-of-bounds switching boundary or 2D holonomy axis0_index fails closed (no panic!).
    let mut bad_sb = base_summary.clone();
    bad_sb.switching_boundaries.push(SwitchingBoundaryMarkerIR {
        axis_index: 0,
        between_samples: (2, 3),
        max_delta_m: 1.0,
        antiparallel_triggered: false,
    });
    assert!(propose_bisection_midpoints_1d(
        &coords,
        &depths,
        None,
        &bad_sb,
        &independent_policy(),
        &valid_policy,
        0,
    )
    .is_err());

    let bad_sheets = TrackedParametricSheets2DIR {
        axis0_len: 3,
        k_len: 2,
        mode_count: 1,
        switching_boundaries: Vec::new(),
        holonomy_warnings: vec![PlaquetteHolonomyWarningIR {
            axis0_index: 99,
            k_index: 0,
            kind: "plaquette_holonomy_nontrivial".to_string(),
            detail: "out of range".to_string(),
        }],
        points: Vec::new(),
    };
    assert!(propose_bisection_midpoints_2d(
        &coords,
        &depths,
        &bad_sheets,
        &independent_policy(),
        &valid_policy,
        0,
    )
    .is_err());

    // 6. Blocker #5 regression: warning.k_index == usize::MAX must return clean Err without overflow panic!
    let overflow_k_sheets = TrackedParametricSheets2DIR {
        axis0_len: 3,
        k_len: 3,
        mode_count: 1,
        switching_boundaries: Vec::new(),
        holonomy_warnings: vec![PlaquetteHolonomyWarningIR {
            axis0_index: 0,
            k_index: usize::MAX,
            kind: "plaquette_holonomy_nontrivial".to_string(),
            detail: "usize::MAX k_index".to_string(),
        }],
        points: Vec::new(),
    };
    assert!(propose_bisection_midpoints_2d(
        &coords,
        &depths,
        &overflow_k_sheets,
        &independent_policy(),
        &valid_policy,
        0,
    )
    .is_err());

    // 7. Blocker #6a regression: k_len == 0 with non-empty points must fail closed!
    let zero_k_sheets = TrackedParametricSheets2DIR {
        axis0_len: 3,
        k_len: 0,
        mode_count: 1,
        switching_boundaries: Vec::new(),
        holonomy_warnings: Vec::new(),
        points: vec![TrackedParametricPointIR {
            case_index: 0,
            k_index: 0,
            raw_mode_index: 0,
            branch_id: 0,
            overlap_prev_axis0: None,
            overlap_prev_k: None,
        }],
    };
    assert!(propose_bisection_midpoints_2d(
        &coords,
        &depths,
        &zero_k_sheets,
        &independent_policy(),
        &valid_policy,
        0,
    )
    .is_err());

    // 8. Reversed SwitchingBoundaryMarkerIR::between_samples, negative max_delta_m, out-of-domain overlap -> Err!
    let mut rev_sb = base_summary.clone();
    rev_sb.switching_boundaries.push(SwitchingBoundaryMarkerIR {
        axis_index: 0,
        between_samples: (2, 1),
        max_delta_m: 1.0,
        antiparallel_triggered: false,
    });
    assert!(propose_bisection_midpoints_1d(
        &coords,
        &depths,
        None,
        &rev_sb,
        &independent_policy(),
        &valid_policy,
        0,
    )
    .is_err());

    let mut neg_dm = base_summary.clone();
    neg_dm.max_delta_m_per_interval[0] = -0.1;
    assert!(propose_bisection_midpoints_1d(
        &coords,
        &depths,
        None,
        &neg_dm,
        &independent_policy(),
        &valid_policy,
        0,
    )
    .is_err());

    for bad_ov in [-0.01, 1.01] {
        let mut oob_ov = base_summary.clone();
        oob_ov.matched_min_overlap_per_interval[0] = Some(bad_ov);
        assert!(propose_bisection_midpoints_1d(
            &coords,
            &depths,
            None,
            &oob_ov,
            &independent_policy(),
            &valid_policy,
            0,
        )
        .is_err());
    }
}

#[test]
fn handles_2d_vanishing_step_modes_zero_remaining_budget_negative_soft_mode_and_extreme_coords() {
    // 1. Blocker #6b regression: step i has 2 tracked modes while step i+1 has 0 points -> UnmatchedTrackedMode!
    let coords = vec![0.0, 100.0, 200.0];
    let depths = vec![0u8, 0u8];
    let vanishing_sheets = TrackedParametricSheets2DIR {
        axis0_len: 3,
        k_len: 2,
        mode_count: 2,
        switching_boundaries: Vec::new(),
        holonomy_warnings: Vec::new(),
        points: vec![
            TrackedParametricPointIR {
                case_index: 0,
                k_index: 0,
                raw_mode_index: 0,
                branch_id: 0,
                overlap_prev_axis0: None,
                overlap_prev_k: None,
            },
            TrackedParametricPointIR {
                case_index: 0,
                k_index: 1,
                raw_mode_index: 1,
                branch_id: 1,
                overlap_prev_axis0: None,
                overlap_prev_k: None,
            },
        ],
    };
    let policy = enabled_policy(1.0);
    let vanish_report = propose_bisection_midpoints_2d(
        &coords,
        &depths,
        &vanishing_sheets,
        &independent_policy(),
        &policy,
        0,
    )
    .expect("2D vanishing modes at step i+1 must report UnmatchedTrackedMode cleanly");
    assert_eq!(vanish_report.proposals.len(), 1);
    assert_eq!(
        (
            vanish_report.proposals[0].left_sample_index,
            vanish_report.proposals[0].right_sample_index
        ),
        (0, 1)
    );
    assert!(vanish_report.proposals[0]
        .triggers
        .contains(&BisectionTriggerReason::UnmatchedTrackedMode { unmatched_count: 2 }));

    // 2. remaining_budget == 0 (already_inserted_cases >= max_additional_cases) -> empty proposals + capped_by_budget=true.
    let mut exhausted_policy = policy.clone();
    exhausted_policy.max_additional_cases = 4;
    let summary_triggered = TrackedParametricSummary1DIR {
        axis_len: 3,
        mode_count: 2,
        matched_min_overlap_per_interval: vec![Some(0.40), Some(0.95)],
        unmatched_count_per_interval: vec![0, 0],
        max_delta_m_per_interval: vec![0.02, 0.01],
        switching_boundaries: Vec::new(),
        points: Vec::new(),
    };
    let budget_zero = propose_bisection_midpoints_1d(
        &coords,
        &depths,
        None,
        &summary_triggered,
        &independent_policy(),
        &exhausted_policy,
        4,
    )
    .unwrap();
    assert!(budget_zero.proposals.is_empty());
    assert!(budget_zero.capped_by_budget);

    // 3. Negative finite soft-mode frequency (unstable mode) triggers SoftMode cleanly.
    let mut soft_policy = policy.clone();
    soft_policy.soft_mode_frequency_hz = Some(1.0e9);
    let smooth_summary = TrackedParametricSummary1DIR {
        axis_len: 3,
        mode_count: 2,
        matched_min_overlap_per_interval: vec![Some(0.95), Some(0.95)],
        unmatched_count_per_interval: vec![0, 0],
        max_delta_m_per_interval: vec![0.01, 0.01],
        switching_boundaries: Vec::new(),
        points: Vec::new(),
    };
    let neg_freqs = vec![Some(5.0e9), Some(-2.5e8), Some(5.0e9)];
    let soft_report = propose_bisection_midpoints_1d(
        &coords,
        &depths,
        Some(&neg_freqs),
        &smooth_summary,
        &independent_policy(),
        &soft_policy,
        0,
    )
    .unwrap();
    assert_eq!(soft_report.proposals.len(), 2);
    for prop in &soft_report.proposals {
        assert!(prop.triggers.contains(&BisectionTriggerReason::SoftMode {
            min_freq_hz: -2.5e8,
            threshold_hz: 1.0e9,
        }));
    }

    // 4. Extreme finite coordinates [-f64::MAX, +f64::MAX] must NOT overflow right - left to +Inf!
    let extreme_coords = vec![-f64::MAX, f64::MAX];
    let extreme_depths = vec![0u8];
    let extreme_summary = TrackedParametricSummary1DIR {
        axis_len: 2,
        mode_count: 1,
        matched_min_overlap_per_interval: vec![Some(0.3)],
        unmatched_count_per_interval: vec![0],
        max_delta_m_per_interval: vec![0.01],
        switching_boundaries: Vec::new(),
        points: Vec::new(),
    };
    let extreme_report = propose_bisection_midpoints_1d(
        &extreme_coords,
        &extreme_depths,
        None,
        &extreme_summary,
        &independent_policy(),
        &policy,
        0,
    )
    .unwrap();
    assert_eq!(extreme_report.proposals.len(), 1);
    assert_eq!(extreme_report.proposals[0].midpoint_si, 0.0);
}
