//! Adaptive parameter-sweep midpoint bisection planner (`AdaptiveBisectionPolicy`,
//! Parametric Study Loops Specification v1 §2.4 & §7, Physics Note 0835).
//!
//! Consumes strictly IR-level tracking summaries (`TrackedParametricSummary1DIR` /
//! `TrackedParametricSheets2DIR`) from `fullmag-ir` so `fullmag-application` remains
//! decoupled from `fullmag-runner` (Ruling 2b).

use fullmag_ir::{
    AdaptiveBisectionPolicyIR, SweepStatePolicy, SwitchingBoundaryMarkerIR,
    TrackedParametricSheets2DIR, TrackedParametricSummary1DIR,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Canonical `PlaquetteHolonomyWarningIR::kind` string emitted by 2D parametric
/// sheet tracking for elementary plaquettes with non-trivial permutation holonomy
/// $h(\square_{i,j}) = 1$.
pub const PLAQUETTE_HOLONOMY_NONTRIVIAL_KIND: &str = "plaquette_holonomy_nontrivial";

/// Physical/numerical criterion triggering adaptive midpoint bisection on an
/// adjacent parameter interval `(left_sample_index, right_sample_index)`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum BisectionTriggerReason {
    /// Hungarian-matched overlap $\min_{(m,n) \in \pi^*} O_{mn}$ dropped below threshold.
    LowMatchedOverlap { min_overlap: f64, threshold: f64 },
    /// One or more tracked modes were left unmatched in $\pi^*$ across the interval.
    UnmatchedTrackedMode { unmatched_count: usize },
    /// Equilibrium magnetization change $\Delta m_{\max}$ exceeded threshold.
    EquilibriumJump { max_delta_m: f64, threshold: f64 },
    /// Discontinuous magnetic switching boundary marker detected on the interval.
    SwitchingBoundary { max_delta_m: f64, antiparallel: bool },
    /// Soft mode frequency dropped below `soft_mode_frequency_hz` at an interval endpoint.
    SoftMode { min_freq_hz: f64, threshold_hz: f64 },
    /// Elementary 2D plaquette `(axis0_index, k_index)` exhibited non-trivial holonomy.
    PlaquetteHolonomy { k_index: usize },
}

/// Deterministic adaptive bisection insertion proposal for a single interval.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProposedBisectionPoint {
    /// Deterministic refinement identifier `case_ref_{depth}_{ordinal:04}` (spec §2.4).
    pub refinement_case_id: String,
    pub left_sample_index: usize,
    pub right_sample_index: usize,
    pub left_coord_si: f64,
    pub right_coord_si: f64,
    pub midpoint_si: f64,
    pub next_depth: u8,
    pub priority_score: f64,
    pub triggers: Vec<BisectionTriggerReason>,
    /// Left-endpoint causal seed index for `Continuation` / `PipelinedContinuation`
    /// sweeps (`Some(left_sample_index)`, never `right_sample_index`). `None` for
    /// `Independent` sweeps.
    pub seed_from_left_case_index: Option<usize>,
    /// `true` when `state_policy` is `Continuation` or `PipelinedContinuation` and
    /// the interval triggered on `SwitchingBoundary` or `EquilibriumJump`, signaling
    /// that the sub-chain $x_i \to x_{i+1/2} \to x_{i+1}$ must be re-verified if the
    /// switching boundary shifts (spec §7.2).
    pub requires_continuation_reverify: bool,
}

/// Complete output of one adaptive bisection planning round.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct AdaptiveBisectionReport {
    pub proposals: Vec<ProposedBisectionPoint>,
    /// Triggered intervals terminated cleanly because $|x_{i+1} - x_i| < 2\,\text{min\_step\_si}$.
    pub stopped_at_min_step_intervals: Vec<(usize, usize)>,
    /// `true` when triggered eligible intervals exceeded remaining `max_additional_cases` budget.
    pub capped_by_budget: bool,
    /// Triggered intervals skipped because `interval_depths[i] >= policy.max_depth`.
    pub skipped_max_depth_intervals: Vec<(usize, usize)>,
}

struct PendingCandidate {
    left_sample_index: usize,
    right_sample_index: usize,
    left_coord_si: f64,
    right_coord_si: f64,
    midpoint_si: f64,
    next_depth: u8,
    priority_score: f64,
    triggers: Vec<BisectionTriggerReason>,
    seed_from_left_case_index: Option<usize>,
    requires_continuation_reverify: bool,
}

/// Propose adaptive bisection midpoints for a 1D parametric sweep from its
/// `TrackedParametricSummary1DIR` and optional per-step minimum eigenfrequency array.
///
/// Enforces all four §7.1 criteria applicable in 1D (matched $\pi^*$ overlap /
/// unmatched modes, equilibrium jump / `SwitchingBoundary`, and optional `SoftMode`),
/// `max_depth`, `min_step_si`, global `max_additional_cases` budget, and exact
/// hysteresis causality for `Continuation` / `PipelinedContinuation` (§7.2).
pub fn propose_bisection_midpoints_1d(
    axis_values_si: &[f64],
    interval_depths: &[u8],
    min_mode_freq_hz_per_step: Option<&[Option<f64>]>,
    summary: &TrackedParametricSummary1DIR,
    state_policy: &SweepStatePolicy,
    policy: &AdaptiveBisectionPolicyIR,
    already_inserted_cases: u32,
) -> Result<AdaptiveBisectionReport, String> {
    policy.validate()?;

    if axis_values_si.len() != summary.axis_len {
        return Err(format!(
            "axis_values_si length ({}) does not match summary.axis_len ({})",
            axis_values_si.len(),
            summary.axis_len
        ));
    }
    validate_finite_coords(axis_values_si, "axis_values_si")?;

    let interval_count = axis_values_si.len().saturating_sub(1);
    if interval_depths.len() != interval_count {
        return Err(format!(
            "interval_depths length ({}) must equal axis_len.saturating_sub(1) ({interval_count})",
            interval_depths.len()
        ));
    }
    if summary.matched_min_overlap_per_interval.len() != interval_count {
        return Err(format!(
            "summary.matched_min_overlap_per_interval length ({}) must equal {interval_count}",
            summary.matched_min_overlap_per_interval.len()
        ));
    }
    if summary.unmatched_count_per_interval.len() != interval_count {
        return Err(format!(
            "summary.unmatched_count_per_interval length ({}) must equal {interval_count}",
            summary.unmatched_count_per_interval.len()
        ));
    }
    if summary.max_delta_m_per_interval.len() != interval_count {
        return Err(format!(
            "summary.max_delta_m_per_interval length ({}) must equal {interval_count}",
            summary.max_delta_m_per_interval.len()
        ));
    }

    for (i, ov_opt) in summary.matched_min_overlap_per_interval.iter().enumerate() {
        if let Some(ov) = ov_opt {
            if !ov.is_finite() || !(0.0..=1.0).contains(ov) {
                return Err(format!(
                    "summary.matched_min_overlap_per_interval[{i}] must be finite and in [0.0, 1.0], got {ov}"
                ));
            }
        }
    }
    for (i, &dm) in summary.max_delta_m_per_interval.iter().enumerate() {
        if !dm.is_finite() || dm < 0.0 {
            return Err(format!(
                "summary.max_delta_m_per_interval[{i}] must be finite and >= 0.0, got {dm}"
            ));
        }
    }
    if let Some(freqs) = min_mode_freq_hz_per_step {
        if freqs.len() != axis_values_si.len() {
            return Err(format!(
                "min_mode_freq_hz_per_step length ({}) must match axis_values_si length ({})",
                freqs.len(),
                axis_values_si.len()
            ));
        }
        for (idx, freq_opt) in freqs.iter().enumerate() {
            if let Some(freq) = freq_opt {
                if !freq.is_finite() {
                    return Err(format!(
                        "min_mode_freq_hz_per_step[{idx}] must be finite, got {freq}"
                    ));
                }
            }
        }
    }

    let sb_by_interval = index_axis0_switching_boundaries(
        &summary.switching_boundaries,
        summary.axis_len,
        None,
        "1D summary",
    )?;

    if !policy.enabled || interval_count == 0 {
        return Ok(AdaptiveBisectionReport::default());
    }

    let mut triggers_by_interval: Vec<Vec<BisectionTriggerReason>> =
        vec![Vec::new(); interval_count];

    for i in 0..interval_count {
        let triggers = &mut triggers_by_interval[i];

        // Criterion 1: Hungarian-matched pi* overlap & unmatched tracked modes.
        if let Some(min_overlap) = summary.matched_min_overlap_per_interval[i] {
            if min_overlap < policy.overlap_trigger_threshold {
                triggers.push(BisectionTriggerReason::LowMatchedOverlap {
                    min_overlap,
                    threshold: policy.overlap_trigger_threshold,
                });
            }
        }
        let unmatched_count = summary.unmatched_count_per_interval[i];
        if unmatched_count > 0 {
            triggers.push(BisectionTriggerReason::UnmatchedTrackedMode { unmatched_count });
        }

        // Criterion 2: SwitchingBoundary marker and/or equilibrium jump threshold.
        if let Some(&(max_delta_m, antiparallel)) = sb_by_interval.get(&i) {
            triggers.push(BisectionTriggerReason::SwitchingBoundary {
                max_delta_m,
                antiparallel,
            });
        }
        let max_delta_m = summary.max_delta_m_per_interval[i];
        if max_delta_m > policy.equilibrium_jump_trigger {
            triggers.push(BisectionTriggerReason::EquilibriumJump {
                max_delta_m,
                threshold: policy.equilibrium_jump_trigger,
            });
        }

        // Criterion 3: Soft mode bracketing (min eigenfrequency < soft_mode_frequency_hz).
        if let (Some(threshold_hz), Some(freqs)) =
            (policy.soft_mode_frequency_hz, min_mode_freq_hz_per_step)
        {
            let min_soft = [freqs[i], freqs[i + 1]]
                .into_iter()
                .flatten()
                .filter(|&f| f < threshold_hz)
                .reduce(f64::min);
            if let Some(min_freq_hz) = min_soft {
                triggers.push(BisectionTriggerReason::SoftMode {
                    min_freq_hz,
                    threshold_hz,
                });
            }
        }
    }

    finalize_proposals(
        axis_values_si,
        interval_depths,
        triggers_by_interval,
        state_policy,
        policy,
        already_inserted_cases,
    )
}

/// Propose adaptive bisection midpoints along outer `axis0` for a 2D `(axis0, k)`
/// tracked sheet summary (`TrackedParametricSheets2DIR`).
///
/// Incorporates `PlaquetteHolonomyWarningIR` (`kind == "plaquette_holonomy_nontrivial"`
/// when `policy.holonomy_trigger == true`), axis-0 `switching_boundaries`, and any
/// per-edge matched overlaps / unmatched modes recorded in `sheets.points`,
/// deduplicating triggers cleanly per `(axis0_index, axis0_index + 1)` interval.
pub fn propose_bisection_midpoints_2d(
    axis0_values_si: &[f64],
    interval_depths: &[u8],
    sheets: &TrackedParametricSheets2DIR,
    state_policy: &SweepStatePolicy,
    policy: &AdaptiveBisectionPolicyIR,
    already_inserted_cases: u32,
) -> Result<AdaptiveBisectionReport, String> {
    policy.validate()?;

    if axis0_values_si.len() != sheets.axis0_len {
        return Err(format!(
            "axis0_values_si length ({}) does not match sheets.axis0_len ({})",
            axis0_values_si.len(),
            sheets.axis0_len
        ));
    }
    validate_finite_coords(axis0_values_si, "axis0_values_si")?;

    let interval_count = axis0_values_si.len().saturating_sub(1);
    if interval_depths.len() != interval_count {
        return Err(format!(
            "interval_depths length ({}) must equal axis0_len.saturating_sub(1) ({interval_count})",
            interval_depths.len()
        ));
    }

    let sb_by_interval = index_axis0_switching_boundaries(
        &sheets.switching_boundaries,
        sheets.axis0_len,
        Some(sheets.k_len),
        "2D sheets",
    )?;

    // Validate all holonomy warning bounds fail-closed and deduplicate nontrivial
    // plaquette k-indices per (axis0_index, axis0_index + 1) interval.
    let mut holonomy_k_by_interval: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for (idx, warning) in sheets.holonomy_warnings.iter().enumerate() {
        if warning.axis0_index >= interval_count {
            return Err(format!(
                "sheets.holonomy_warnings[{idx}].axis0_index ({}) is out of range for axis0_len={}",
                warning.axis0_index, sheets.axis0_len
            ));
        }
        if sheets.k_len < 2 || warning.k_index >= sheets.k_len - 1 {
            return Err(format!(
                "sheets.holonomy_warnings[{idx}].k_index ({}) is out of range for k_len={}",
                warning.k_index, sheets.k_len
            ));
        }
        if policy.holonomy_trigger && warning.kind == PLAQUETTE_HOLONOMY_NONTRIVIAL_KIND {
            holonomy_k_by_interval
                .entry(warning.axis0_index)
                .or_default()
                .insert(warning.k_index);
        }
    }

    // Validate bounds and finiteness of 2D tracked points, and aggregate per-interval
    // axis-0 matched overlap & unmatched-mode counts when points are present.
    let mut step_has_points = vec![false; sheets.axis0_len];
    let mut point_counts: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    let mut matched_counts: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    let mut min_overlap_by_interval: Vec<Option<f64>> = vec![None; interval_count];

    for (idx, pt) in sheets.points.iter().enumerate() {
        let step_idx = pt.case_index as usize;
        let k_idx = pt.k_index as usize;
        if step_idx >= sheets.axis0_len {
            return Err(format!(
                "sheets.points[{idx}].case_index ({step_idx}) is out of range for axis0_len={}",
                sheets.axis0_len
            ));
        }
        if k_idx >= sheets.k_len {
            return Err(format!(
                "sheets.points[{idx}].k_index ({k_idx}) is out of range for k_len={}",
                sheets.k_len
            ));
        }
        if let Some(ov) = pt.overlap_prev_axis0 {
            if !ov.is_finite() || !(0.0..=1.0).contains(&ov) {
                return Err(format!(
                    "sheets.points[{idx}].overlap_prev_axis0 must be finite and in [0.0, 1.0], got {ov}"
                ));
            }
        }
        if let Some(ov) = pt.overlap_prev_k {
            if !ov.is_finite() || !(0.0..=1.0).contains(&ov) {
                return Err(format!(
                    "sheets.points[{idx}].overlap_prev_k must be finite and in [0.0, 1.0], got {ov}"
                ));
            }
        }

        step_has_points[step_idx] = true;
        *point_counts.entry((step_idx, k_idx)).or_insert(0) += 1;

        if step_idx > 0 {
            let interval_idx = step_idx - 1;
            if let Some(ov) = pt.overlap_prev_axis0 {
                *matched_counts.entry((step_idx, k_idx)).or_insert(0) += 1;
                min_overlap_by_interval[interval_idx] = Some(
                    min_overlap_by_interval[interval_idx].map_or(ov, |cur| cur.min(ov)),
                );
            }
        }
    }

    if !policy.enabled || interval_count == 0 {
        return Ok(AdaptiveBisectionReport::default());
    }

    let mut triggers_by_interval: Vec<Vec<BisectionTriggerReason>> =
        vec![Vec::new(); interval_count];

    for i in 0..interval_count {
        let triggers = &mut triggers_by_interval[i];

        // Criterion 2 (2D): SwitchingBoundary on axis 0.
        if let Some(&(max_delta_m, antiparallel)) = sb_by_interval.get(&i) {
            triggers.push(BisectionTriggerReason::SwitchingBoundary {
                max_delta_m,
                antiparallel,
            });
        }

        // Criterion 4: Elementary plaquette holonomy h(plaquette_{i, j}) = 1.
        if let Some(k_indices) = holonomy_k_by_interval.get(&i) {
            for &k_index in k_indices {
                triggers.push(BisectionTriggerReason::PlaquetteHolonomy { k_index });
            }
        }

        // Criterion 1 (2D): Per-edge matched overlap / unmatched modes when step `i + 1`
        // has tracked points recorded in `sheets.points`.
        if let Some(min_overlap) = min_overlap_by_interval[i] {
            if min_overlap < policy.overlap_trigger_threshold {
                triggers.push(BisectionTriggerReason::LowMatchedOverlap {
                    min_overlap,
                    threshold: policy.overlap_trigger_threshold,
                });
            }
        }

        if step_has_points[i] || step_has_points[i + 1] {
            let mut k_set: BTreeSet<usize> = BTreeSet::new();
            for (&(_step, k_idx), _) in point_counts.range((i, 0)..=(i + 1, usize::MAX)) {
                k_set.insert(k_idx);
            }
            let mut unmatched_total = 0usize;
            for k_idx in k_set {
                let n_left = point_counts.get(&(i, k_idx)).copied().unwrap_or(0);
                let n_right = point_counts.get(&(i + 1, k_idx)).copied().unwrap_or(0);
                let n_matched = matched_counts.get(&(i + 1, k_idx)).copied().unwrap_or(0);
                unmatched_total += n_left.max(n_right).saturating_sub(n_matched);
            }
            if unmatched_total > 0 {
                triggers.push(BisectionTriggerReason::UnmatchedTrackedMode {
                    unmatched_count: unmatched_total,
                });
            }
        }
    }

    finalize_proposals(
        axis0_values_si,
        interval_depths,
        triggers_by_interval,
        state_policy,
        policy,
        already_inserted_cases,
    )
}

fn validate_finite_coords(coords: &[f64], label: &str) -> Result<(), String> {
    for (idx, &val) in coords.iter().enumerate() {
        if !val.is_finite() {
            return Err(format!("{label}[{idx}] must be finite, got {val}"));
        }
    }
    Ok(())
}

fn index_axis0_switching_boundaries(
    markers: &[SwitchingBoundaryMarkerIR],
    axis0_len: usize,
    k_len_opt: Option<usize>,
    context: &str,
) -> Result<BTreeMap<usize, (f64, bool)>, String> {
    let mut by_interval: BTreeMap<usize, (f64, bool)> = BTreeMap::new();
    for (idx, marker) in markers.iter().enumerate() {
        if !marker.max_delta_m.is_finite() || marker.max_delta_m < 0.0 {
            return Err(format!(
                "{context} switching_boundaries[{idx}].max_delta_m must be finite and >= 0.0, got {}",
                marker.max_delta_m
            ));
        }
        let (left, right) = marker.between_samples;
        match (marker.axis_index, k_len_opt) {
            (0, _) => {
                if left.checked_add(1) != Some(right) || right >= axis0_len {
                    return Err(format!(
                        "{context} switching_boundaries[{idx}].between_samples ({left}, {right}) is out of range for axis0_len={axis0_len}"
                    ));
                }
                by_interval
                    .entry(left)
                    .and_modify(|(dm, ap)| {
                        *dm = dm.max(marker.max_delta_m);
                        *ap |= marker.antiparallel_triggered;
                    })
                    .or_insert((marker.max_delta_m, marker.antiparallel_triggered));
            }
            (1, Some(k_len)) => {
                if left.checked_add(1) != Some(right) || right >= k_len {
                    return Err(format!(
                        "{context} switching_boundaries[{idx}].between_samples ({left}, {right}) is out of range for k_len={k_len}"
                    ));
                }
            }
            (other, _) => {
                return Err(format!(
                    "{context} switching_boundaries[{idx}].axis_index ({other}) is invalid"
                ));
            }
        }
    }
    Ok(by_interval)
}

fn compute_priority_score(triggers: &[BisectionTriggerReason]) -> f64 {
    let mut score = 0.0_f64;
    let mut holonomy_count = 0usize;

    for trigger in triggers {
        match *trigger {
            BisectionTriggerReason::SwitchingBoundary {
                max_delta_m,
                antiparallel,
            } => {
                score += 10.0
                    + max_delta_m.clamp(0.0, 2.0)
                    + if antiparallel { 2.0 } else { 0.0 };
            }
            BisectionTriggerReason::EquilibriumJump {
                max_delta_m,
                threshold,
            } => {
                let span = (2.0 - threshold).max(1.0e-12);
                let normalized_excess = ((max_delta_m - threshold).max(0.0) / span).clamp(0.0, 2.0);
                score += 4.0 + max_delta_m.clamp(0.0, 2.0) + normalized_excess;
            }
            BisectionTriggerReason::PlaquetteHolonomy { .. } => {
                if holonomy_count == 0 {
                    score += 3.5;
                } else {
                    score += 0.1;
                }
                holonomy_count += 1;
            }
            BisectionTriggerReason::UnmatchedTrackedMode { unmatched_count } => {
                score += 2.0 + (unmatched_count.min(64) as f64) * 0.25;
            }
            BisectionTriggerReason::LowMatchedOverlap { min_overlap, .. } => {
                score += 1.0 + (1.0 - min_overlap.clamp(0.0, 1.0));
            }
            BisectionTriggerReason::SoftMode {
                min_freq_hz,
                threshold_hz,
            } => {
                let deficit =
                    ((threshold_hz - min_freq_hz) / threshold_hz.max(1.0e-12)).clamp(0.0, 2.0);
                score += 1.0 + deficit;
            }
        }
    }
    score
}

fn finalize_proposals(
    axis_values_si: &[f64],
    interval_depths: &[u8],
    triggers_by_interval: Vec<Vec<BisectionTriggerReason>>,
    state_policy: &SweepStatePolicy,
    policy: &AdaptiveBisectionPolicyIR,
    already_inserted_cases: u32,
) -> Result<AdaptiveBisectionReport, String> {
    let min_step_si = policy.min_step_si.ok_or_else(|| {
        "adaptive_bisection.min_step_si is required when adaptive_bisection.enabled=true"
            .to_string()
    })?;
    let is_stateful_continuation = matches!(
        state_policy,
        SweepStatePolicy::Continuation { .. } | SweepStatePolicy::PipelinedContinuation { .. }
    );

    let mut report = AdaptiveBisectionReport::default();
    let mut candidates: Vec<PendingCandidate> = Vec::new();

    for (i, triggers) in triggers_by_interval.into_iter().enumerate() {
        if triggers.is_empty() {
            continue;
        }
        let right = i + 1;
        if interval_depths[i] >= policy.max_depth {
            report.skipped_max_depth_intervals.push((i, right));
            continue;
        }

        let left_coord_si = axis_values_si[i];
        let right_coord_si = axis_values_si[right];
        let half_left = 0.5 * left_coord_si;
        let half_right = 0.5 * right_coord_si;
        let half_diff = half_right - half_left;
        let midpoint_si = half_left + half_right;

        if !half_diff.is_finite()
            || !midpoint_si.is_finite()
            || half_diff.abs() < min_step_si
            || midpoint_si == left_coord_si
            || midpoint_si == right_coord_si
        {
            report.stopped_at_min_step_intervals.push((i, right));
            continue;
        }

        let priority_score = compute_priority_score(&triggers);
        let has_discontinuity_or_jump = triggers.iter().any(|t| {
            matches!(
                t,
                BisectionTriggerReason::SwitchingBoundary { .. }
                    | BisectionTriggerReason::EquilibriumJump { .. }
            )
        });
        let (seed_from_left_case_index, requires_continuation_reverify) =
            if is_stateful_continuation {
                (Some(i), has_discontinuity_or_jump)
            } else {
                (None, false)
            };

        candidates.push(PendingCandidate {
            left_sample_index: i,
            right_sample_index: right,
            left_coord_si,
            right_coord_si,
            midpoint_si,
            next_depth: interval_depths[i] + 1,
            priority_score,
            triggers,
            seed_from_left_case_index,
            requires_continuation_reverify,
        });
    }

    candidates.sort_by(|a, b| {
        b.priority_score
            .total_cmp(&a.priority_score)
            .then_with(|| a.left_sample_index.cmp(&b.left_sample_index))
    });

    let remaining_budget = policy
        .max_additional_cases
        .saturating_sub(already_inserted_cases) as usize;
    if candidates.len() > remaining_budget {
        report.capped_by_budget = true;
        candidates.truncate(remaining_budget);
    }

    report.proposals = candidates
        .into_iter()
        .enumerate()
        .map(|(rank, cand)| {
            let ordinal = already_inserted_cases
                .checked_add(rank as u32)
                .ok_or_else(|| "refinement ordinal overflow".to_string())?;
            Ok(ProposedBisectionPoint {
                refinement_case_id: format!("case_ref_{}_{ordinal:04}", cand.next_depth),
                left_sample_index: cand.left_sample_index,
                right_sample_index: cand.right_sample_index,
                left_coord_si: cand.left_coord_si,
                right_coord_si: cand.right_coord_si,
                midpoint_si: cand.midpoint_si,
                next_depth: cand.next_depth,
                priority_score: cand.priority_score,
                triggers: cand.triggers,
                seed_from_left_case_index: cand.seed_from_left_case_index,
                requires_continuation_reverify: cand.requires_continuation_reverify,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;

    Ok(report)
}
