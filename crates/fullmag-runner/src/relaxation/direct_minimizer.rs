//! Shared policy for direct-minimization relaxation algorithms.
//!
//! Backend code still owns state transfer, observables, live updates, and
//! artifact recording. This module owns algorithm classification and scalar
//! parameters shared by FDM direct minimizers and the native FEM relaxation
//! ABI selection path.

#![allow(dead_code)]

use fullmag_ir::{ExecutionPrecision, RelaxationAlgorithmIR, RelaxationControlIR};

use crate::relaxation::vector_math::{
    add_vec3, global_dot_vec3, max_torque_from_field, normalized_vec3, project_tangent, scale_vec3,
    sub_vec3, tangent_gradient_from_field,
};
use crate::scalar_metrics::apply_average_m_to_step_stats_with_active_mask;
use crate::types::StepStats;
use crate::MU0;

pub(crate) const DEFAULT_STEP_SIZE: f64 = 1e-6;
pub(crate) const MIN_STEP_SIZE: f64 = 1e-15;
pub(crate) const MAX_STEP_SIZE: f64 = 1e-3;
pub(crate) const ARMIJO_COEFFICIENT: f64 = 1e-4;
pub(crate) const PROJECTED_GRADIENT_MAX_BACKTRACK: u32 = 20;
pub(crate) const NONLINEAR_CG_MAX_BACKTRACK: u32 = 30;
pub(crate) const NONLINEAR_CG_RESTART_INTERVAL: u64 = 50;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DirectMinimizerLineSearchFailure {
    pub(crate) previous_energy_j: f64,
    pub(crate) last_trial_energy_j: f64,
    pub(crate) initial_step_size_m_per_a: f64,
    pub(crate) last_trial_step_size_m_per_a: f64,
    pub(crate) direction_dot_gradient_j_per_step: f64,
    pub(crate) energy_tolerance_j: f64,
    pub(crate) evaluations: u32,
    pub(crate) gradient_max_apm: f64,
    pub(crate) active_gradient_max_apm: f64,
    pub(crate) active_cell_count: usize,
    pub(crate) cell_volume_m3: f64,
    pub(crate) ms_min_apm: f64,
    pub(crate) ms_max_apm: f64,
}

pub(crate) fn format_line_search_failure_message(
    algorithm: &str,
    max_backtracks: u32,
    failure: DirectMinimizerLineSearchFailure,
) -> String {
    format!(
        concat!(
            "FDM CUDA {} failed Armijo line search after {} backtracks; ",
            "previous_energy={:.15e} J; last_trial_energy={:.15e} J; ",
            "initial_step={:.15e} m/A; last_trial_step={:.15e} m/A; ",
            "direction_slope={:.15e} J/(m/A); energy_tolerance={:.15e} J; evaluations={}; ",
            "gradient_max={:.15e} A/m; active_gradient_max={:.15e} A/m; ",
            "active_cells={}; cell_volume={:.15e} m^3; Ms_range=[{:.15e}, {:.15e}] A/m"
        ),
        algorithm,
        max_backtracks,
        failure.previous_energy_j,
        failure.last_trial_energy_j,
        failure.initial_step_size_m_per_a,
        failure.last_trial_step_size_m_per_a,
        failure.direction_dot_gradient_j_per_step,
        failure.energy_tolerance_j,
        failure.evaluations,
        failure.gradient_max_apm,
        failure.active_gradient_max_apm,
        failure.active_cell_count,
        failure.cell_volume_m3,
        failure.ms_min_apm,
        failure.ms_max_apm,
    )
}

pub(crate) fn direct_minimizer_energy_tolerance_j(
    precision: ExecutionPrecision,
    energy_j: f64,
) -> f64 {
    if precision != ExecutionPrecision::Single || !energy_j.is_finite() {
        return 0.0;
    }
    8.0 * f32::EPSILON as f64 * energy_j.abs()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DirectMinimizerAlgorithm {
    ProjectedGradientBb,
    NonlinearCg,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct DirectMinimizerControl<'a> {
    pub(crate) control: &'a RelaxationControlIR,
    pub(crate) algorithm: DirectMinimizerAlgorithm,
}

#[derive(Debug, Clone)]
pub(crate) struct DirectMinimizerState {
    pub(crate) magnetization: Vec<[f64; 3]>,
    pub(crate) h_eff: Vec<[f64; 3]>,
    pub(crate) gradient: Vec<[f64; 3]>,
    pub(crate) energy_j: f64,
    pub(crate) search_direction: Vec<[f64; 3]>,
    pub(crate) step_size: f64,
    pub(crate) use_bb1: bool,
    pub(crate) reset_consecutive: u64,
    pub(crate) accepted_steps: u64,
}

impl DirectMinimizerState {
    pub(crate) fn new(magnetization: Vec<[f64; 3]>, h_eff: Vec<[f64; 3]>, energy_j: f64) -> Self {
        let gradient = tangent_gradient_from_field(&magnetization, &h_eff);
        let search_direction = initial_search_direction(&gradient);
        Self {
            magnetization,
            h_eff,
            gradient,
            energy_j,
            search_direction,
            step_size: DEFAULT_STEP_SIZE,
            use_bb1: true,
            reset_consecutive: 0,
            accepted_steps: 0,
        }
    }
}

pub(crate) fn direct_minimizer_control(
    relaxation: Option<&RelaxationControlIR>,
) -> Option<DirectMinimizerControl<'_>> {
    let control = relaxation?;
    let algorithm = match control.algorithm {
        RelaxationAlgorithmIR::ProjectedGradientBb => DirectMinimizerAlgorithm::ProjectedGradientBb,
        RelaxationAlgorithmIR::NonlinearCg => DirectMinimizerAlgorithm::NonlinearCg,
        RelaxationAlgorithmIR::TangentNewton | RelaxationAlgorithmIR::LlgOverdamped | RelaxationAlgorithmIR::TangentPlaneImplicit => {
            return None;
        }
    };
    Some(DirectMinimizerControl { control, algorithm })
}

pub(crate) fn initial_search_direction(gradient: &[[f64; 3]]) -> Vec<[f64; 3]> {
    gradient.iter().map(|g| scale_vec3(*g, -1.0)).collect()
}

pub(crate) fn direct_minimizer_gradient_norm_sq(gradient: &[[f64; 3]]) -> f64 {
    global_dot_vec3(gradient, gradient)
}

pub(crate) fn energy_metric_dot(
    a: &[[f64; 3]],
    b: &[[f64; 3]],
    ms_apm: &[f64],
    volumes_m3: &[f64],
) -> f64 {
    energy_metric_dot_free(a, b, ms_apm, volumes_m3, None)
}

pub(crate) fn energy_metric_dot_free(
    a: &[[f64; 3]],
    b: &[[f64; 3]],
    ms_apm: &[f64],
    volumes_m3: &[f64],
    frozen: Option<&fullmag_engine::FrozenSpinsState>,
) -> f64 {
    assert_eq!(a.len(), b.len());
    assert_eq!(a.len(), ms_apm.len());
    assert_eq!(a.len(), volumes_m3.len());
    let mut result = 0.0;
    for index in 0..a.len() {
        // Inactive cells are outside the metric. In particular, tangent
        // projection at their zero magnetization is undefined: multiplying
        // its NaN by a zero weight would still poison the global BB secant.
        if ms_apm[index] == 0.0 || volumes_m3[index] == 0.0
            || frozen.is_some_and(|state| state.is_frozen(index))
        {
            continue;
        }
        result += MU0 * ms_apm[index] * volumes_m3[index]
            * crate::relaxation::vector_math::dot_vec3(a[index], b[index]);
    }
    result
}

/// Return the first-order energy increment represented by the stored trial chord.
///
/// The field (rather than only the tangent gradient) is intentional: a
/// normalized floating-point retraction can carry a representable normal
/// component, and the ambient field is the derivative of the physical energy
/// against that actual chord.
pub(crate) fn representable_chord_energy_linear_increment(
    previous_magnetization: &[[f64; 3]],
    trial_magnetization: &[[f64; 3]],
    h_eff: &[[f64; 3]],
    ms_apm: &[f64],
    volumes_m3: &[f64],
) -> f64 {
    assert_eq!(previous_magnetization.len(), trial_magnetization.len());
    assert_eq!(previous_magnetization.len(), h_eff.len());
    let chord: Vec<[f64; 3]> = previous_magnetization
        .iter()
        .zip(trial_magnetization)
        .map(|(previous, trial)| sub_vec3(*trial, *previous))
        .collect();
    -energy_metric_dot(h_eff, &chord, ms_apm, volumes_m3)
}

pub(crate) fn mask_vectors_to_active_domain(values: &mut [[f64; 3]], active_mask: Option<&[bool]>) {
    let Some(active_mask) = active_mask else {
        return;
    };
    for (index, value) in values.iter_mut().enumerate() {
        if active_mask.get(index).copied() != Some(true) {
            *value = [0.0; 3];
        }
    }
}

pub(crate) fn direct_minimizer_gradient_degenerate(gradient_norm_sq: f64) -> bool {
    gradient_norm_sq == 0.0
}

pub(crate) fn direct_minimizer_gradient_invalid(gradient_norm_sq: f64) -> bool {
    !gradient_norm_sq.is_finite() || gradient_norm_sq < 0.0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DirectMinimizerEvaluationCounts {
    pub(crate) energy: u32,
    pub(crate) field: u32,
    pub(crate) rhs: u32,
}

pub(crate) fn snapshot_trial_evaluation_counts(
    snapshot_trials: u32,
) -> DirectMinimizerEvaluationCounts {
    DirectMinimizerEvaluationCounts {
        energy: snapshot_trials,
        field: snapshot_trials,
        rhs: snapshot_trials,
    }
}

pub(crate) fn direct_minimizer_step_budget(control: &RelaxationControlIR) -> u64 {
    control.stop.max_steps.unwrap_or(u64::MAX)
}

pub(crate) fn direct_minimizer_within_runtime_budget(
    state: &DirectMinimizerState,
    control: &RelaxationControlIR,
) -> bool {
    state.accepted_steps < direct_minimizer_step_budget(control)
}

pub(crate) fn fallback_reset_step_size(reset_consecutive: u64) -> f64 {
    let divisor = reset_consecutive.saturating_add(1).max(1) as f64;
    (DEFAULT_STEP_SIZE / divisor).clamp(MIN_STEP_SIZE, MAX_STEP_SIZE)
}

pub(crate) fn projected_gradient_trial_magnetization(
    magnetization: &[[f64; 3]],
    gradient: &[[f64; 3]],
    step_size: f64,
    active_mask: Option<&[bool]>,
) -> Option<Vec<[f64; 3]>> {
    magnetization
        .iter()
        .zip(gradient.iter())
        .enumerate()
        .map(|(index, (m, g))| {
            if active_mask.is_some_and(|mask| !mask.get(index).copied().unwrap_or(false)) {
                Some([0.0, 0.0, 0.0])
            } else {
                normalized_vec3(sub_vec3(*m, scale_vec3(*g, step_size)))
            }
        })
        .collect()
}

pub(crate) fn projected_gradient_trial_magnetization_with_frozen(
    magnetization: &[[f64; 3]],
    gradient: &[[f64; 3]],
    step_size: f64,
    active_mask: Option<&[bool]>,
    frozen: Option<&fullmag_engine::FrozenSpinsState>,
) -> Option<Vec<[f64; 3]>> {
    let mut trial =
        projected_gradient_trial_magnetization(magnetization, gradient, step_size, active_mask)?;
    if let Some(frozen) = frozen {
        frozen.restore_reference(&mut trial);
    }
    Some(trial)
}

pub(crate) fn nonlinear_cg_trial_magnetization(
    magnetization: &[[f64; 3]],
    direction: &[[f64; 3]],
    step_size: f64,
    active_mask: Option<&[bool]>,
) -> Option<Vec<[f64; 3]>> {
    magnetization
        .iter()
        .zip(direction.iter())
        .enumerate()
        .map(|(index, (m, p))| {
            if active_mask.is_some_and(|mask| !mask.get(index).copied().unwrap_or(false)) {
                Some([0.0, 0.0, 0.0])
            } else {
                normalized_vec3(add_vec3(*m, scale_vec3(*p, step_size)))
            }
        })
        .collect()
}

pub(crate) fn nonlinear_cg_trial_magnetization_with_frozen(
    magnetization: &[[f64; 3]],
    direction: &[[f64; 3]],
    step_size: f64,
    active_mask: Option<&[bool]>,
    frozen: Option<&fullmag_engine::FrozenSpinsState>,
) -> Option<Vec<[f64; 3]>> {
    let mut trial =
        nonlinear_cg_trial_magnetization(magnetization, direction, step_size, active_mask)?;
    if let Some(frozen) = frozen {
        frozen.restore_reference(&mut trial);
    }
    Some(trial)
}

pub(crate) fn projected_gradient_armijo_accepts(
    previous_energy_j: f64,
    trial_energy_j: f64,
    representable_chord_energy_increment_j: f64,
) -> bool {
    projected_gradient_armijo_accepts_with_tolerance(
        previous_energy_j,
        trial_energy_j,
        representable_chord_energy_increment_j,
        0.0,
    )
}

pub(crate) fn projected_gradient_armijo_accepts_with_tolerance(
    previous_energy_j: f64,
    trial_energy_j: f64,
    representable_chord_energy_increment_j: f64,
    energy_tolerance_j: f64,
) -> bool {
    let tolerance = energy_tolerance_j.max(0.0);
    previous_energy_j.is_finite()
        && trial_energy_j.is_finite()
        && representable_chord_energy_increment_j.is_finite()
        && representable_chord_energy_increment_j < 0.0
        && (tolerance > 0.0 || trial_energy_j < previous_energy_j)
        && trial_energy_j
            <= previous_energy_j
                + ARMIJO_COEFFICIENT * representable_chord_energy_increment_j
                + tolerance
}

pub(crate) fn nonlinear_cg_armijo_accepts(
    previous_energy_j: f64,
    trial_energy_j: f64,
    representable_chord_energy_increment_j: f64,
) -> bool {
    nonlinear_cg_armijo_accepts_with_tolerance(
        previous_energy_j,
        trial_energy_j,
        representable_chord_energy_increment_j,
        0.0,
    )
}

pub(crate) fn nonlinear_cg_armijo_accepts_with_tolerance(
    previous_energy_j: f64,
    trial_energy_j: f64,
    representable_chord_energy_increment_j: f64,
    energy_tolerance_j: f64,
) -> bool {
    let tolerance = energy_tolerance_j.max(0.0);
    previous_energy_j.is_finite()
        && trial_energy_j.is_finite()
        && representable_chord_energy_increment_j.is_finite()
        && representable_chord_energy_increment_j < 0.0
        && (tolerance > 0.0 || trial_energy_j < previous_energy_j)
        && trial_energy_j
            <= previous_energy_j
                + ARMIJO_COEFFICIENT * representable_chord_energy_increment_j
                + tolerance
}

pub(crate) fn backtracked_step_size(step_size: f64) -> f64 {
    step_size * 0.5
}

pub(crate) fn direct_minimizer_backtrack_exhausted(
    algorithm: DirectMinimizerAlgorithm,
    backtracks: u32,
) -> bool {
    backtracks
        >= match algorithm {
            DirectMinimizerAlgorithm::ProjectedGradientBb => PROJECTED_GRADIENT_MAX_BACKTRACK,
            DirectMinimizerAlgorithm::NonlinearCg => NONLINEAR_CG_MAX_BACKTRACK,
        }
}

#[derive(Debug, Clone)]
pub(crate) struct DirectMinimizerTrialEvaluation<T> {
    pub(crate) stats: T,
    pub(crate) energy_j: f64,
}

#[derive(Debug, Clone)]
pub(crate) struct DirectMinimizerAcceptedTrial<T> {
    pub(crate) stats: T,
    pub(crate) magnetization: Vec<[f64; 3]>,
    pub(crate) step_size: f64,
    pub(crate) backtracks: u32,
    pub(crate) energy_evaluations: u32,
}

pub(crate) fn projected_gradient_line_search<T, E, F>(
    previous_energy_j: f64,
    direction_dot_gradient_j_per_step: f64,
    magnetization: &[[f64; 3]],
    gradient: &[[f64; 3]],
    h_eff: &[[f64; 3]],
    initial_step_size: f64,
    ms_apm: &[f64],
    volumes_m3: &[f64],
    active_mask: Option<&[bool]>,
    evaluate_trial: F,
) -> Result<Option<DirectMinimizerAcceptedTrial<T>>, E>
where
    F: FnMut(&[[f64; 3]]) -> Result<DirectMinimizerTrialEvaluation<T>, E>,
{
    projected_gradient_line_search_with_tolerance(
        previous_energy_j,
        direction_dot_gradient_j_per_step,
        magnetization,
        gradient,
        h_eff,
        initial_step_size,
        0.0,
        ms_apm,
        volumes_m3,
        active_mask,
        evaluate_trial,
    )
}

pub(crate) fn projected_gradient_line_search_with_tolerance<T, E, F>(
    previous_energy_j: f64,
    direction_dot_gradient_j_per_step: f64,
    magnetization: &[[f64; 3]],
    gradient: &[[f64; 3]],
    h_eff: &[[f64; 3]],
    initial_step_size: f64,
    energy_tolerance_j: f64,
    ms_apm: &[f64],
    volumes_m3: &[f64],
    active_mask: Option<&[bool]>,
    mut evaluate_trial: F,
) -> Result<Option<DirectMinimizerAcceptedTrial<T>>, E>
where
    F: FnMut(&[[f64; 3]]) -> Result<DirectMinimizerTrialEvaluation<T>, E>,
{
    let mut trial_step_size = initial_step_size;
    let mut backtracks = 0u32;
    loop {
        let Some(trial) = projected_gradient_trial_magnetization(
            magnetization,
            gradient,
            trial_step_size,
            active_mask,
        ) else {
            if direct_minimizer_backtrack_exhausted(
                DirectMinimizerAlgorithm::ProjectedGradientBb,
                backtracks,
            ) {
                return Ok(None);
            }
            trial_step_size = backtracked_step_size(trial_step_size);
            backtracks += 1;
            continue;
        };
        let evaluation = evaluate_trial(&trial)?;
        let chord_increment_j = representable_chord_energy_linear_increment(
            magnetization,
            &trial,
            h_eff,
            ms_apm,
            volumes_m3,
        );
        if direction_dot_gradient_j_per_step.is_finite()
            && direction_dot_gradient_j_per_step < 0.0
            && projected_gradient_armijo_accepts_with_tolerance(
                previous_energy_j,
                evaluation.energy_j,
                chord_increment_j,
                energy_tolerance_j,
            )
        {
            return Ok(Some(DirectMinimizerAcceptedTrial {
                stats: evaluation.stats,
                magnetization: trial,
                step_size: trial_step_size,
                backtracks,
                energy_evaluations: backtracks + 1,
            }));
        }
        if direct_minimizer_backtrack_exhausted(
            DirectMinimizerAlgorithm::ProjectedGradientBb,
            backtracks,
        ) {
            return Ok(None);
        }
        trial_step_size = backtracked_step_size(trial_step_size);
        backtracks += 1;
    }
}

pub(crate) fn nonlinear_cg_line_search<T, E, F>(
    previous_energy_j: f64,
    direction_dot_gradient: f64,
    magnetization: &[[f64; 3]],
    h_eff: &[[f64; 3]],
    direction: &[[f64; 3]],
    initial_step_size: f64,
    ms_apm: &[f64],
    volumes_m3: &[f64],
    active_mask: Option<&[bool]>,
    evaluate_trial: F,
) -> Result<Option<DirectMinimizerAcceptedTrial<T>>, E>
where
    F: FnMut(&[[f64; 3]]) -> Result<DirectMinimizerTrialEvaluation<T>, E>,
{
    nonlinear_cg_line_search_with_tolerance(
        previous_energy_j,
        direction_dot_gradient,
        magnetization,
        h_eff,
        direction,
        initial_step_size,
        0.0,
        ms_apm,
        volumes_m3,
        active_mask,
        evaluate_trial,
    )
}

pub(crate) fn nonlinear_cg_line_search_with_tolerance<T, E, F>(
    previous_energy_j: f64,
    direction_dot_gradient: f64,
    magnetization: &[[f64; 3]],
    h_eff: &[[f64; 3]],
    direction: &[[f64; 3]],
    initial_step_size: f64,
    energy_tolerance_j: f64,
    ms_apm: &[f64],
    volumes_m3: &[f64],
    active_mask: Option<&[bool]>,
    mut evaluate_trial: F,
) -> Result<Option<DirectMinimizerAcceptedTrial<T>>, E>
where
    F: FnMut(&[[f64; 3]]) -> Result<DirectMinimizerTrialEvaluation<T>, E>,
{
    let mut trial_step_size = initial_step_size;
    let mut backtracks = 0u32;
    loop {
        let Some(trial) = nonlinear_cg_trial_magnetization(
            magnetization,
            direction,
            trial_step_size,
            active_mask,
        ) else {
            if direct_minimizer_backtrack_exhausted(
                DirectMinimizerAlgorithm::NonlinearCg,
                backtracks,
            ) {
                return Ok(None);
            }
            trial_step_size = backtracked_step_size(trial_step_size);
            backtracks += 1;
            continue;
        };
        let evaluation = evaluate_trial(&trial)?;
        let chord_increment_j = representable_chord_energy_linear_increment(
            magnetization,
            &trial,
            h_eff,
            ms_apm,
            volumes_m3,
        );
        if direction_dot_gradient.is_finite()
            && direction_dot_gradient < 0.0
            && nonlinear_cg_armijo_accepts_with_tolerance(
                previous_energy_j,
                evaluation.energy_j,
                chord_increment_j,
                energy_tolerance_j,
            )
        {
            return Ok(Some(DirectMinimizerAcceptedTrial {
                stats: evaluation.stats,
                magnetization: trial,
                step_size: trial_step_size,
                backtracks,
                energy_evaluations: backtracks + 1,
            }));
        }
        if direct_minimizer_backtrack_exhausted(DirectMinimizerAlgorithm::NonlinearCg, backtracks) {
            return Ok(None);
        }
        trial_step_size = backtracked_step_size(trial_step_size);
        backtracks += 1;
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ProjectedGradientStepSizeUpdate {
    pub(crate) step_size: f64,
    pub(crate) use_bb1: bool,
    pub(crate) reset_consecutive: u64,
}

pub(crate) fn projected_gradient_step_size_update(
    previous_m: &[[f64; 3]],
    trial_m: &[[f64; 3]],
    previous_gradient: &[[f64; 3]],
    trial_gradient: &[[f64; 3]],
    ms_apm: &[f64],
    volumes_m3: &[f64],
    use_bb1: bool,
    reset_consecutive: u64,
) -> ProjectedGradientStepSizeUpdate {
    let ambient_s: Vec<[f64; 3]> = previous_m
        .iter()
        .zip(trial_m.iter())
        .map(|(previous, trial)| sub_vec3(*trial, *previous))
        .collect();
    let s = project_tangent(trial_m, &ambient_s);
    let previous_gradient_transported = project_tangent(trial_m, previous_gradient);
    let y: Vec<[f64; 3]> = previous_gradient_transported
        .iter()
        .zip(trial_gradient.iter())
        .map(|(transported, trial)| sub_vec3(*trial, *transported))
        .collect();
    let s_dot_s = energy_metric_dot(&s, &s, ms_apm, volumes_m3);
    let s_dot_y = energy_metric_dot(&s, &y, ms_apm, volumes_m3);
    let y_dot_y = energy_metric_dot(&y, &y, ms_apm, volumes_m3);

    projected_gradient_step_size_from_products(s_dot_s, s_dot_y, y_dot_y, use_bb1, reset_consecutive)
}

/// Shared scalar policy for CPU vectors and native device reductions.
pub(crate) fn projected_gradient_step_size_from_products(
    s_dot_s: f64, s_dot_y: f64, y_dot_y: f64,
    use_bb1: bool, reset_consecutive: u64,
) -> ProjectedGradientStepSizeUpdate {
    let (step_size, bb_ok) = if use_bb1 {
        if s_dot_y.is_finite() && s_dot_y > 0.0 {
            (
                (s_dot_s / s_dot_y).clamp(MIN_STEP_SIZE, MAX_STEP_SIZE),
                true,
            )
        } else {
            (fallback_reset_step_size(reset_consecutive + 1), false)
        }
    } else if s_dot_y.is_finite() && s_dot_y > 0.0 && y_dot_y.is_finite() && y_dot_y > 0.0 {
        (
            (s_dot_y / y_dot_y).clamp(MIN_STEP_SIZE, MAX_STEP_SIZE),
            true,
        )
    } else if s_dot_y.is_finite() && s_dot_y > 0.0 {
        (
            (s_dot_s / s_dot_y).clamp(MIN_STEP_SIZE, MAX_STEP_SIZE),
            true,
        )
    } else {
        (fallback_reset_step_size(reset_consecutive + 1), false)
    };

    ProjectedGradientStepSizeUpdate {
        step_size,
        use_bb1: !use_bb1,
        reset_consecutive: if bb_ok { 0 } else { reset_consecutive + 1 },
    }
}

pub(crate) fn nonlinear_cg_initial_step_size(direction: &[[f64; 3]]) -> f64 {
    let direction_norm = global_dot_vec3(direction, direction).sqrt();
    if direction_norm > 0.0 {
        DEFAULT_STEP_SIZE.min(1.0 / direction_norm)
    } else {
        DEFAULT_STEP_SIZE
    }
}

pub(crate) fn nonlinear_cg_descent_direction_dot(
    direction: &mut Vec<[f64; 3]>,
    gradient: &[[f64; 3]],
    ms_apm: &[f64],
    volumes_m3: &[f64],
) -> f64 {
    let mut direction_dot_gradient = energy_metric_dot(direction, gradient, ms_apm, volumes_m3);
    if direction_dot_gradient >= 0.0 {
        *direction = initial_search_direction(gradient);
        direction_dot_gradient = energy_metric_dot(direction, gradient, ms_apm, volumes_m3);
    }
    direction_dot_gradient
}

pub(crate) fn nonlinear_cg_next_direction(
    trial_m: &[[f64; 3]],
    previous_gradient: &[[f64; 3]],
    trial_gradient: &[[f64; 3]],
    previous_direction: &[[f64; 3]],
    ms_apm: &[f64],
    volumes_m3: &[f64],
    accepted_step: u64,
) -> Vec<[f64; 3]> {
    let previous_gradient_transported = project_tangent(trial_m, previous_gradient);
    let y_pr: Vec<[f64; 3]> = trial_gradient
        .iter()
        .zip(previous_gradient_transported.iter())
        .map(|(trial, transported)| sub_vec3(*trial, *transported))
        .collect();
    let previous_gradient_norm_sq =
        energy_metric_dot(previous_gradient, previous_gradient, ms_apm, volumes_m3);
    let mut beta = if previous_gradient_norm_sq.is_finite() && previous_gradient_norm_sq > 0.0 {
        (energy_metric_dot(trial_gradient, &y_pr, ms_apm, volumes_m3) / previous_gradient_norm_sq)
            .max(0.0)
    } else {
        0.0
    };
    if accepted_step % NONLINEAR_CG_RESTART_INTERVAL == 0 {
        beta = 0.0;
    }
    let direction_transported = project_tangent(trial_m, previous_direction);
    let mut next_direction: Vec<[f64; 3]> = trial_gradient
        .iter()
        .zip(direction_transported.iter())
        .map(|(gradient, transported)| {
            add_vec3(scale_vec3(*gradient, -1.0), scale_vec3(*transported, beta))
        })
        .collect();
    if energy_metric_dot(&next_direction, trial_gradient, ms_apm, volumes_m3) >= 0.0 {
        next_direction = initial_search_direction(trial_gradient);
    }
    next_direction
}

pub(crate) fn apply_direct_minimizer_step_metrics(
    stats: &mut StepStats,
    accepted_step: u64,
    accepted_step_size: f64,
    magnetization: &[[f64; 3]],
    h_eff: &[[f64; 3]],
    active_mask: Option<&[bool]>,
    ms_field: Option<&[f64]>,
) -> f64 {
    apply_average_m_to_step_stats_with_active_mask(stats, magnetization, active_mask, ms_field);
    if let Some(values) = stats.per_object_scalars.get_mut("free") {
        values.insert("mx".to_string(), stats.mx);
        values.insert("my".to_string(), stats.my);
        values.insert("mz".to_string(), stats.mz);
    }
    let torque_apm = max_torque_from_field(magnetization, h_eff);
    stats.step = accepted_step;
    stats.time = 0.0;
    stats.dt = 0.0;
    stats.pseudo_time_s = None;
    stats.max_dm_dt = 0.0;
    stats.mark_unmeasured_scalars(&["solver_dt", "max_dm_dt"]);
    stats.max_torque_Apm = torque_apm;
    stats.max_torque_T = torque_apm * MU0;
    stats.max_h_eff = h_eff
        .iter()
        .map(|h| (h[0] * h[0] + h[1] * h[1] + h[2] * h[2]).sqrt())
        .fold(0.0, f64::max);
    stats
        .per_object_scalars
        .entry("free".to_string())
        .or_default()
        .insert("accepted_step_m_per_A".to_string(), accepted_step_size);
    torque_apm
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bb_update_ignores_zero_magnetization_cells_with_zero_metric_weight() {
        let previous_m = vec![[3.0_f64.sqrt() / 2.0, 0.5, 0.0]];
        let previous_h = vec![[1e6 * previous_m[0][0], 0.0, 0.0]];
        let previous_g = tangent_gradient_from_field(&previous_m, &previous_h);
        let trial_m = projected_gradient_trial_magnetization(&previous_m, &previous_g, 1e-7, None).unwrap();
        let trial_h = vec![[1e6 * trial_m[0][0], 0.0, 0.0]];
        let trial_g = tangent_gradient_from_field(&trial_m, &trial_h);
        for use_bb1 in [true, false] {
            let active = projected_gradient_step_size_update(&previous_m, &trial_m, &previous_g, &trial_g,
                &[580000.0], &[1e-27], use_bb1, 0);
            assert_eq!(active.reset_consecutive, 0);
            let mut padded_previous = previous_m.clone(); padded_previous.push([0.0; 3]);
            let mut padded_trial = trial_m.clone(); padded_trial.push([0.0; 3]);
            let mut padded_g = previous_g.clone(); padded_g.push([0.0; 3]);
            let mut padded_new_g = trial_g.clone(); padded_new_g.push([0.0; 3]);
            let padded = projected_gradient_step_size_update(&padded_previous, &padded_trial, &padded_g, &padded_new_g,
                &[580000.0, 1000000.0], &[1e-27, 0.0], use_bb1, 0);
            assert_eq!(padded.reset_consecutive, 0);
            assert_eq!(padded.step_size, active.step_size);
            assert_eq!(padded.use_bb1, active.use_bb1);
        }
    }

    use fullmag_ir::{
        RelaxStopIR, RelaxationControlIR, ResolvedFrozenSpinsPlanIR,
        SelectionAuthoredFingerprintIR, SelectionCertificateIR,
        RESOLVED_FROZEN_SPINS_PLAN_SCHEMA_VERSION, SELECTION_CERTIFICATE_SCHEMA_VERSION,
    };

    fn frozen_spins_state(
        mask: Vec<bool>,
        reference: &[[f64; 3]],
    ) -> fullmag_engine::FrozenSpinsState {
        let frozen_dof_count = mask.iter().filter(|frozen| **frozen).count() as u64;
        let active_dof_count = mask.len() as u64;
        let free_dof_count = active_dof_count - frozen_dof_count;
        let plan = ResolvedFrozenSpinsPlanIR {
            schema_version: RESOLVED_FROZEN_SPINS_PLAN_SCHEMA_VERSION.to_string(),
            constraint_ids: vec!["test".to_string()],
            frozen_mask: mask,
            active_dof_count,
            frozen_dof_count,
            free_dof_count,
            mask_sha256: "a".repeat(64),
            grid_or_mesh_fingerprint: "test-grid".to_string(),
            source_state_revision: Some(1),
            all_active_dofs_frozen: active_dof_count > 0 && free_dof_count == 0,
            certificate: SelectionCertificateIR {
                schema_version: SELECTION_CERTIFICATE_SCHEMA_VERSION.to_string(),
                evaluator_id: "selection.fdm_cell_center.v1".to_string(),
                constraint_ids: vec!["test".to_string()],
                authored_fingerprints: vec![SelectionAuthoredFingerprintIR {
                    constraint_id: "test".to_string(),
                    selector_sha256: "b".repeat(64),
                }],
                raw_candidate_dof_count: frozen_dof_count,
                inactive_candidate_dof_count: 0,
                active_dof_count,
                frozen_dof_count,
                free_dof_count,
                bounds_m: None,
                grid_or_mesh_fingerprint: "test-grid".to_string(),
                source_state_revision: Some(1),
                mask_sha256: "a".repeat(64),
                resolved_reference_sha256: "c".repeat(64),
                warnings: Vec::new(),
            },
        };
        fullmag_engine::FrozenSpinsState::capture_at_activation(&plan, None, reference)
            .expect("valid frozen-spin fixture")
    }

    fn control(algorithm: RelaxationAlgorithmIR) -> RelaxationControlIR {
        RelaxationControlIR {
            algorithm,
            stop: RelaxStopIR {
                torque_tolerance_apm: None,
                energy_tolerance_j: None,
                max_steps: None,
                max_relaxation_time_s: None,
            },
        }
    }

    #[test]
    fn frozen_spins_direct_minimizer_reductions_exclude_frozen_entries() {
        let reference = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let frozen = frozen_spins_state(vec![true, false], &reference);
        let ms = [1.0, 1.0];
        let volumes = [1.0, 1.0];
        let g = [[100.0, 0.0, 0.0], [2.0, 0.0, 0.0]];
        let s = [[90.0, 0.0, 0.0], [3.0, 0.0, 0.0]];
        let y = [[80.0, 0.0, 0.0], [5.0, 0.0, 0.0]];
        let p = [[70.0, 0.0, 0.0], [-7.0, 0.0, 0.0]];

        let g_dot_g = energy_metric_dot_free(&g, &g, &ms, &volumes, Some(&frozen));
        let s_dot_s = energy_metric_dot_free(&s, &s, &ms, &volumes, Some(&frozen));
        let s_dot_y = energy_metric_dot_free(&s, &y, &ms, &volumes, Some(&frozen));
        let p_dot_g = energy_metric_dot_free(&p, &g, &ms, &volumes, Some(&frozen));

        assert_eq!(g_dot_g, MU0 * 4.0);
        assert_eq!(s_dot_s, MU0 * 9.0);
        assert_eq!(s_dot_y, MU0 * 15.0);
        assert_eq!(p_dot_g, MU0 * -14.0);
    }

    #[test]
    fn frozen_spins_direct_minimizer_trials_restore_reference_before_evaluation() {
        let reference = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let frozen = frozen_spins_state(vec![true, false], &reference);
        let gradient = [[0.0, 1.0, 0.0], [1.0, 0.0, 0.0]];
        let direction = [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0]];

        let projected = projected_gradient_trial_magnetization_with_frozen(
            &reference,
            &gradient,
            0.25,
            None,
            Some(&frozen),
        )
        .expect("valid projected-gradient trial");
        let ncg = nonlinear_cg_trial_magnetization_with_frozen(
            &reference,
            &direction,
            0.25,
            None,
            Some(&frozen),
        )
        .expect("valid NCG trial");

        assert_eq!(
            projected[0].map(f64::to_bits),
            reference[0].map(f64::to_bits)
        );
        assert_eq!(ncg[0].map(f64::to_bits), reference[0].map(f64::to_bits));
        assert_ne!(
            projected[1].map(f64::to_bits),
            reference[1].map(f64::to_bits)
        );
        assert_ne!(ncg[1].map(f64::to_bits), reference[1].map(f64::to_bits));
    }

    #[test]
    fn accepted_step_metrics_publish_average_magnetization_components() {
        let mut stats = StepStats {
            per_object_scalars: std::collections::HashMap::from([(
                "free".to_string(),
                std::collections::HashMap::from([
                    ("mx".to_string(), 9.0),
                    ("my".to_string(), 9.0),
                    ("mz".to_string(), 9.0),
                ]),
            )]),
            ..StepStats::default()
        };
        let magnetization = [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
        let h_eff = [[0.0, 0.0, 0.0], [0.0, 0.0, 0.0]];

        apply_direct_minimizer_step_metrics(&mut stats, 1, 0.25, &magnetization, &h_eff, None, None);

        assert_eq!([stats.mx, stats.my, stats.mz], [0.5, 0.0, 0.5]);
        assert_eq!(
            [
                stats.per_object_scalars["free"]["mx"],
                stats.per_object_scalars["free"]["my"],
                stats.per_object_scalars["free"]["mz"],
            ],
            [0.5, 0.0, 0.5]
        );
    }

    #[test]
    fn accepted_step_metrics_average_only_active_magnetic_cells() {
        let mut stats = StepStats::default();
        let magnetization = [[1.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let h_eff = [[0.0, 0.0, 0.0]; 3];
        let active_mask = [true, false, true];

        apply_direct_minimizer_step_metrics(
            &mut stats,
            1,
            0.25,
            &magnetization,
            &h_eff,
            Some(&active_mask),
            None,
        );

        assert_eq!([stats.mx, stats.my, stats.mz], [0.5, 0.5, 0.0]);
    }

    #[test]
    fn classifies_only_direct_minimizers() {
        assert_eq!(
            direct_minimizer_control(Some(&control(RelaxationAlgorithmIR::ProjectedGradientBb)))
                .map(|selection| selection.algorithm),
            Some(DirectMinimizerAlgorithm::ProjectedGradientBb)
        );
        assert_eq!(
            direct_minimizer_control(Some(&control(RelaxationAlgorithmIR::NonlinearCg)))
                .map(|selection| selection.algorithm),
            Some(DirectMinimizerAlgorithm::NonlinearCg)
        );
        assert!(
            direct_minimizer_control(Some(&control(RelaxationAlgorithmIR::LlgOverdamped)))
                .is_none()
        );
        assert!(direct_minimizer_control(None).is_none());
    }

    #[test]
    fn initial_search_direction_is_negative_gradient() {
        assert_eq!(
            initial_search_direction(&[[1.0, -2.0, 3.0]]),
            vec![[-1.0, 2.0, -3.0]]
        );
    }

    #[test]
    fn direct_minimizer_gradient_norm_sq_sums_components() {
        assert_eq!(
            direct_minimizer_gradient_norm_sq(&[[1.0, 2.0, 3.0], [4.0, 0.0, -5.0]]),
            55.0
        );
    }

    #[test]
    fn direct_minimizer_metric_degeneracy_does_not_depend_on_mesh_sum_scale() {
        assert!(direct_minimizer_gradient_degenerate(0.0));
        assert!(!direct_minimizer_gradient_degenerate(-1.0));
        assert!(!direct_minimizer_gradient_degenerate(f64::NAN));
        assert!(!direct_minimizer_gradient_degenerate(f64::INFINITY));
        assert!(direct_minimizer_gradient_invalid(-1.0));
        assert!(direct_minimizer_gradient_invalid(f64::NAN));
        assert!(direct_minimizer_gradient_invalid(f64::INFINITY));
        assert!(!direct_minimizer_gradient_invalid(0.0));
        assert!(!direct_minimizer_gradient_degenerate(f64::MIN_POSITIVE));
        assert!(!direct_minimizer_gradient_degenerate(1.0e-40));
    }

    #[test]
    fn snapshot_trial_counts_one_field_energy_and_rhs_evaluation() {
        let counts = snapshot_trial_evaluation_counts(3);

        assert_eq!(counts.energy, 3);
        assert_eq!(counts.field, 3);
        assert_eq!(counts.rhs, 3);
    }

    #[test]
    fn direct_minimizer_step_budget_uses_max_steps_or_unbounded() {
        let mut bounded = control(RelaxationAlgorithmIR::ProjectedGradientBb);
        bounded.stop.max_steps = Some(17);

        assert_eq!(direct_minimizer_step_budget(&bounded), 17);
        assert_eq!(
            direct_minimizer_step_budget(&control(RelaxationAlgorithmIR::NonlinearCg)),
            u64::MAX
        );
    }

    #[test]
    fn direct_minimizer_runtime_budget_ignores_seconds_and_uses_max_steps() {
        let mut bounded = control(RelaxationAlgorithmIR::ProjectedGradientBb);
        bounded.stop.max_steps = Some(4);
        bounded.stop.max_relaxation_time_s = Some(2.0e-6);
        let mut state =
            DirectMinimizerState::new(vec![[1.0, 0.0, 0.0]], vec![[0.0, 1.0, 0.0]], 0.0);

        assert!(direct_minimizer_within_runtime_budget(&state, &bounded));

        state.accepted_steps = 4;
        assert!(!direct_minimizer_within_runtime_budget(&state, &bounded));
    }

    #[test]
    fn fallback_reset_step_size_stays_near_default_scale() {
        assert_eq!(fallback_reset_step_size(0), DEFAULT_STEP_SIZE);
        assert_eq!(fallback_reset_step_size(1), DEFAULT_STEP_SIZE / 2.0);
        assert_eq!(fallback_reset_step_size(3), DEFAULT_STEP_SIZE / 4.0);
    }

    #[test]
    fn direct_minimizer_state_initializes_backend_neutral_iteration_state() {
        let state = DirectMinimizerState::new(vec![[1.0, 0.0, 0.0]], vec![[2.0, 3.0, 0.0]], 42.0);

        assert_eq!(state.magnetization, vec![[1.0, 0.0, 0.0]]);
        assert_eq!(state.h_eff, vec![[2.0, 3.0, 0.0]]);
        assert_eq!(state.gradient, vec![[-0.0, -3.0, -0.0]]);
        assert_eq!(state.search_direction, vec![[0.0, 3.0, 0.0]]);
        assert_eq!(state.energy_j, 42.0);
        assert_eq!(state.step_size, DEFAULT_STEP_SIZE);
        assert!(state.use_bb1);
        assert_eq!(state.reset_consecutive, 0);
        assert_eq!(state.accepted_steps, 0);
    }

    #[test]
    fn active_mask_projection_keeps_void_magnetization_zero() {
        let mut values = vec![[1.0, 2.0, 3.0], [4.0, 5.0, 6.0], [7.0, 8.0, 9.0]];
        mask_vectors_to_active_domain(&mut values, Some(&[true, false, true]));

        assert_eq!(
            values,
            vec![[1.0, 2.0, 3.0], [0.0, 0.0, 0.0], [7.0, 8.0, 9.0]]
        );
    }

    #[test]
    fn projected_gradient_step_size_update_uses_bb1_then_toggles() {
        let update = projected_gradient_step_size_update(
            &[[1.0, 0.0, 0.0]],
            &[[0.0, 1.0, 0.0]],
            &[[0.0, 0.0, 0.0]],
            &[[-2.0, 0.0, 0.0]],
            &[1.0],
            &[1.0],
            true,
            3,
        );

        assert_eq!(update.step_size, MAX_STEP_SIZE);
        assert!(!update.use_bb1);
        assert_eq!(update.reset_consecutive, 0);
    }

    #[test]
    fn projected_gradient_bb_secant_is_transported_to_the_accepted_tangent_space() {
        let update = projected_gradient_step_size_update(
            &[[1.0, 0.0, 0.0]],
            &[[0.0, 1.0, 0.0]],
            &[[0.0, 1.0, 0.0]],
            &[[-2_000.0, 0.0, 0.0]],
            &[1.0],
            &[1.0],
            true,
            0,
        );

        assert!((update.step_size - 5.0e-4).abs() < 1.0e-15);
    }

    #[test]
    fn projected_gradient_step_size_update_falls_back_on_bad_curvature() {
        let update = projected_gradient_step_size_update(
            &[[1.0, 0.0, 0.0]],
            &[[1.0, 0.0, 0.0]],
            &[[2.0, 0.0, 0.0]],
            &[[2.0, 0.0, 0.0]],
            &[1.0],
            &[1.0],
            true,
            2,
        );

        assert_eq!(update.step_size, DEFAULT_STEP_SIZE / 4.0);
        assert!(!update.use_bb1);
        assert_eq!(update.reset_consecutive, 3);
    }

    #[test]
    fn projected_gradient_trial_magnetization_steps_against_gradient_and_normalizes() {
        let trial = projected_gradient_trial_magnetization(
            &[[1.0, 0.0, 0.0]],
            &[[0.0, -2.0, 0.0]],
            0.5,
            None,
        )
        .expect("finite non-degenerate trial");

        let inv_sqrt_2 = 1.0 / 2.0_f64.sqrt();
        assert_eq!(trial, vec![[inv_sqrt_2, inv_sqrt_2, 0.0]]);
    }

    #[test]
    fn projected_gradient_trial_preserves_only_masked_inactive_zero_spins() {
        let trial = projected_gradient_trial_magnetization(
            &[[1.0, 0.0, 0.0], [0.0, 0.0, 0.0]],
            &[[0.0, -1.0, 0.0], [0.0, 0.0, 0.0]],
            0.5,
            Some(&[true, false]),
        )
        .expect("masked inactive zero is representable");

        assert_eq!(trial[1], [0.0, 0.0, 0.0]);
        assert!(
            (crate::relaxation::vector_math::dot_vec3(trial[0], trial[0]) - 1.0).abs() < 1.0e-15
        );
        assert!(projected_gradient_trial_magnetization(
            &[[0.0, 0.0, 0.0]],
            &[[0.0, 0.0, 0.0]],
            0.5,
            Some(&[true]),
        )
        .is_none());
    }

    #[test]
    fn nonlinear_cg_trial_magnetization_steps_along_direction_and_normalizes() {
        let trial =
            nonlinear_cg_trial_magnetization(&[[1.0, 0.0, 0.0]], &[[0.0, 2.0, 0.0]], 0.5, None)
                .expect("finite non-degenerate trial");

        let inv_sqrt_2 = 1.0 / 2.0_f64.sqrt();
        assert_eq!(trial, vec![[inv_sqrt_2, inv_sqrt_2, 0.0]]);
    }

    #[test]
    fn projected_gradient_armijo_accepts_sufficient_energy_decrease() {
        assert!(projected_gradient_armijo_accepts(10.0, 9.999, -1.0));
        assert!(!projected_gradient_armijo_accepts(10.0, 10.0, -1.0));
    }

    #[test]
    fn armijo_uses_representable_retraction_chord() {
        let previous_m = [[1.0, 0.0, 0.0]];
        let trial_m = [[0.6, 0.8, 0.0]];
        let h_eff = [[0.0, 1.0, 0.0]];
        let chord_increment_j = representable_chord_energy_linear_increment(
            &previous_m,
            &trial_m,
            &h_eff,
            &[1.0],
            &[1.0],
        );
        let previous_energy_j = 1.0;
        let trial_energy_j = previous_energy_j - 9.0e-5 * MU0;

        assert!((chord_increment_j + 0.8 * MU0).abs() < 1.0e-15);
        assert!(projected_gradient_armijo_accepts_with_tolerance(
            previous_energy_j,
            trial_energy_j,
            chord_increment_j,
            0.0,
        ));
        assert!(!projected_gradient_armijo_accepts(
            previous_energy_j,
            trial_energy_j,
            -MU0,
        ));
    }

    #[test]
    fn armijo_tangent_slope_is_derivative_of_normalization_retraction() {
        let magnetization = [[1.0, 0.0, 0.0]];
        let field_strength = 3.0;
        let gradient = [[0.0, -field_strength, 0.0]];
        let direction = initial_search_direction(&gradient);
        let tangent_slope = crate::relaxation::vector_math::dot_vec3(gradient[0], direction[0]);
        let energy = |m: [f64; 3]| -field_strength * m[1];
        let initial_energy = energy(magnetization[0]);

        for epsilon in [1.0e-3, 1.0e-4, 1.0e-5, 1.0e-6] {
            let trial = nonlinear_cg_trial_magnetization(&magnetization, &direction, epsilon, None)
                .expect("normalization retraction must remain representable");
            let finite_difference = (energy(trial[0]) - initial_energy) / epsilon;
            let relative_error = (finite_difference - tangent_slope).abs() / tangent_slope.abs();

            assert!(
                relative_error <= 5.0 * epsilon * epsilon,
                "epsilon={epsilon:e} finite_difference={finite_difference:e} tangent_slope={tangent_slope:e} relative_error={relative_error:e}"
            );
        }
    }

    #[test]
    fn single_precision_armijo_uses_bounded_energy_roundoff_budget() {
        let previous_energy_j = 6.3195e-19;
        let energy_tolerance_j =
            direct_minimizer_energy_tolerance_j(ExecutionPrecision::Single, previous_energy_j);
        let trial_energy_j = previous_energy_j + 0.5 * energy_tolerance_j;

        assert!(energy_tolerance_j > 0.0);
        assert_eq!(
            direct_minimizer_energy_tolerance_j(ExecutionPrecision::Double, previous_energy_j),
            0.0
        );
        assert!(!projected_gradient_armijo_accepts(
            previous_energy_j,
            trial_energy_j,
            -1.0e-20,
        ));
        assert!(projected_gradient_armijo_accepts_with_tolerance(
            previous_energy_j,
            trial_energy_j,
            -1.0e-26,
            energy_tolerance_j,
        ));
    }

    #[test]
    fn line_search_failure_diagnostic_reports_energy_and_step_scale() {
        let message = format_line_search_failure_message(
            "projected-gradient BB",
            20,
            DirectMinimizerLineSearchFailure {
                previous_energy_j: 6.319466566342548e-19,
                last_trial_energy_j: 6.319466566342549e-19,
                initial_step_size_m_per_a: 1.0e-6,
                last_trial_step_size_m_per_a: 9.5367431640625e-22,
                direction_dot_gradient_j_per_step: -2.7e-16,
                energy_tolerance_j: 0.0,
                evaluations: 21,
                gradient_max_apm: 4.0e3,
                active_gradient_max_apm: 3.0e3,
                active_cell_count: 1600,
                cell_volume_m3: 1.171875e-25,
                ms_min_apm: 8.0e5,
                ms_max_apm: 8.0e5,
            },
        );

        assert!(message.contains("previous_energy=6.319466566342548e-19 J"));
        assert!(message.contains("last_trial_energy=6.319466566342549e-19 J"));
        assert!(message.contains("last_trial_step=9.536743164062501e-22 m/A"));
        assert!(message.contains("direction_slope=-2.700000000000000e-16 J/(m/A)"));
        assert!(message.contains("evaluations=21"));
        assert!(message.contains("active_cells=1600"));
        assert!(message.contains("Ms_range=[8.000000000000000e5, 8.000000000000000e5] A/m"));
    }

    #[test]
    fn cuda_direct_minimizer_armijo_uses_joule_slope() {
        let ms_apm = [8.0e5, 2.0e5];
        let volumes_m3 = [1.0e-24, 4.0e-24];
        let direction_apm = [[-1.0e6, 0.0, 0.0], [-2.0e6, 0.0, 0.0]];
        let gradient_apm = [[1.0e6, 0.0, 0.0], [1.0e6, 0.0, 0.0]];
        let slope_j_per_step =
            energy_metric_dot(&direction_apm, &gradient_apm, &ms_apm, &volumes_m3);
        let previous_energy_j = 1.0e-18;
        let step_size_m_per_a = 1.0e-6;
        let required_decrease_j = -ARMIJO_COEFFICIENT * step_size_m_per_a * slope_j_per_step;
        let insufficient_trial_energy_j = previous_energy_j - 0.5 * required_decrease_j;

        assert!(slope_j_per_step < 0.0);
        assert!(!projected_gradient_armijo_accepts(
            previous_energy_j,
            insufficient_trial_energy_j,
            step_size_m_per_a * slope_j_per_step,
        ));
    }

    #[test]
    fn energy_metric_is_invariant_under_equivalent_volume_redistribution() {
        let coarse = energy_metric_dot(
            &[[-2.0, 1.0, 0.0], [1.0, -3.0, 0.0]],
            &[[4.0, 2.0, 0.0], [-2.0, 5.0, 0.0]],
            &[8.0e5, 3.0e5],
            &[6.0e-24, 2.0e-24],
        );
        let redistributed = energy_metric_dot(
            &[[-2.0, 1.0, 0.0], [-2.0, 1.0, 0.0], [1.0, -3.0, 0.0]],
            &[[4.0, 2.0, 0.0], [4.0, 2.0, 0.0], [-2.0, 5.0, 0.0]],
            &[8.0e5, 8.0e5, 3.0e5],
            &[2.0e-24, 4.0e-24, 2.0e-24],
        );

        assert!((coarse - redistributed).abs() <= coarse.abs() * 1.0e-15);
    }

    #[test]
    fn nonlinear_cg_armijo_accepts_descent_direction_decrease() {
        assert!(nonlinear_cg_armijo_accepts(10.0, 9.999, -1.0));
        assert!(!nonlinear_cg_armijo_accepts(10.0, 10.0, -1.0));
    }

    #[test]
    fn backtracked_step_size_halves_trial_step() {
        assert_eq!(backtracked_step_size(8.0), 4.0);
    }

    #[test]
    fn direct_minimizer_backtrack_exhausted_uses_algorithm_specific_caps() {
        assert!(!direct_minimizer_backtrack_exhausted(
            DirectMinimizerAlgorithm::ProjectedGradientBb,
            PROJECTED_GRADIENT_MAX_BACKTRACK - 1,
        ));
        assert!(direct_minimizer_backtrack_exhausted(
            DirectMinimizerAlgorithm::ProjectedGradientBb,
            PROJECTED_GRADIENT_MAX_BACKTRACK,
        ));
        assert!(!direct_minimizer_backtrack_exhausted(
            DirectMinimizerAlgorithm::NonlinearCg,
            NONLINEAR_CG_MAX_BACKTRACK - 1,
        ));
        assert!(direct_minimizer_backtrack_exhausted(
            DirectMinimizerAlgorithm::NonlinearCg,
            NONLINEAR_CG_MAX_BACKTRACK,
        ));
    }

    #[test]
    fn projected_gradient_line_search_backtracks_until_armijo_accepts() {
        let mut trial_count = 0usize;

        let accepted = projected_gradient_line_search(
            10.0,
            -1.0,
            &[[1.0, 0.0, 0.0]],
            &[[0.0, -2.0, 0.0]],
            &[[0.0, 2.0, 0.0]],
            0.5,
            &[1.0],
            &[1.0],
            None,
            |trial| {
                trial_count += 1;
                let expected_y = if trial_count == 1 {
                    1.0 / 2.0_f64.sqrt()
                } else {
                    1.0 / 5.0_f64.sqrt()
                };
                assert!((trial[0][1] - expected_y).abs() < 1e-12);
                Ok::<_, ()>(DirectMinimizerTrialEvaluation {
                    stats: trial_count,
                    energy_j: if trial_count == 1 { 10.0 } else { 9.0 },
                })
            },
        )
        .unwrap()
        .expect("Armijo should accept after backtracking");

        assert_eq!(trial_count, 2);
        assert_eq!(accepted.stats, 2);
        assert_eq!(accepted.step_size, 0.25);
        assert_eq!(accepted.magnetization.len(), 1);
    }

    #[test]
    fn projected_gradient_line_search_never_evaluates_invalid_active_spin() {
        let mut evaluations = 0u32;
        let accepted = projected_gradient_line_search(
            1.0,
            -1.0,
            &[[0.0, 0.0, 0.0]],
            &[[0.0, 0.0, 0.0]],
            &[[0.0, 0.0, 0.0]],
            1.0,
            &[1.0],
            &[1.0],
            None,
            |_| {
                evaluations += 1;
                Ok::<_, ()>(DirectMinimizerTrialEvaluation {
                    stats: (),
                    energy_j: 0.0,
                })
            },
        )
        .expect("invalid trials are a controlled line-search result");

        assert!(accepted.is_none());
        assert_eq!(evaluations, 0);
    }

    #[test]
    fn projected_gradient_line_search_rejects_exhausted_armijo() {
        let mut trial_count = 0usize;

        let accepted = projected_gradient_line_search(
            10.0,
            -1.0,
            &[[1.0, 0.0, 0.0]],
            &[[0.0, -2.0, 0.0]],
            &[[0.0, 2.0, 0.0]],
            0.5,
            &[1.0],
            &[1.0],
            None,
            |_| {
                trial_count += 1;
                Ok::<_, ()>(DirectMinimizerTrialEvaluation {
                    stats: trial_count,
                    energy_j: 10.0,
                })
            },
        )
        .unwrap();

        assert!(accepted.is_none());
        assert_eq!(trial_count, (PROJECTED_GRADIENT_MAX_BACKTRACK + 1) as usize);
    }

    #[test]
    fn nonlinear_cg_line_search_backtracks_until_armijo_accepts() {
        let mut trial_count = 0usize;

        let accepted = nonlinear_cg_line_search(
            10.0,
            -1.0,
            &[[1.0, 0.0, 0.0]],
            &[[0.0, 1.0, 0.0]],
            &[[0.0, 2.0, 0.0]],
            0.5,
            &[1.0],
            &[1.0],
            None,
            |trial| {
                trial_count += 1;
                let expected_y = if trial_count == 1 {
                    1.0 / 2.0_f64.sqrt()
                } else {
                    1.0 / 5.0_f64.sqrt()
                };
                assert!((trial[0][1] - expected_y).abs() < 1e-12);
                Ok::<_, ()>(DirectMinimizerTrialEvaluation {
                    stats: trial_count,
                    energy_j: if trial_count == 1 { 10.0 } else { 9.0 },
                })
            },
        )
        .unwrap()
        .expect("Armijo should accept after backtracking");

        assert_eq!(trial_count, 2);
        assert_eq!(accepted.stats, 2);
        assert_eq!(accepted.step_size, 0.25);
        assert_eq!(accepted.magnetization.len(), 1);
    }

    #[test]
    fn nonlinear_cg_line_search_rejects_exhausted_armijo() {
        let mut trial_count = 0usize;

        let accepted = nonlinear_cg_line_search(
            10.0,
            -1.0,
            &[[1.0, 0.0, 0.0]],
            &[[0.0, 1.0, 0.0]],
            &[[0.0, 2.0, 0.0]],
            0.5,
            &[1.0],
            &[1.0],
            None,
            |_| {
                trial_count += 1;
                Ok::<_, ()>(DirectMinimizerTrialEvaluation {
                    stats: trial_count,
                    energy_j: 10.0,
                })
            },
        )
        .unwrap();

        assert!(accepted.is_none());
        assert_eq!(trial_count, (NONLINEAR_CG_MAX_BACKTRACK + 1) as usize);
    }

    #[test]
    fn nonlinear_cg_initial_step_size_is_capped_by_direction_norm() {
        assert_eq!(
            nonlinear_cg_initial_step_size(&[[0.0, 0.0, 0.0]]),
            DEFAULT_STEP_SIZE
        );
        assert_eq!(nonlinear_cg_initial_step_size(&[[1e9, 0.0, 0.0]]), 1e-9);
    }

    #[test]
    fn nonlinear_cg_descent_direction_dot_keeps_valid_descent_direction() {
        let mut direction = vec![[-1.0, 0.0, 0.0]];

        let direction_dot_gradient =
            nonlinear_cg_descent_direction_dot(&mut direction, &[[2.0, 0.0, 0.0]], &[1.0], &[1.0]);

        assert_eq!(direction_dot_gradient, -2.0 * MU0);
        assert_eq!(direction, vec![[-1.0, 0.0, 0.0]]);
    }

    #[test]
    fn nonlinear_cg_descent_direction_dot_resets_non_descent_direction() {
        let mut direction = vec![[1.0, 0.0, 0.0]];

        let direction_dot_gradient =
            nonlinear_cg_descent_direction_dot(&mut direction, &[[2.0, 0.0, 0.0]], &[1.0], &[1.0]);

        assert_eq!(direction_dot_gradient, -4.0 * MU0);
        assert_eq!(direction, vec![[-2.0, -0.0, -0.0]]);
    }

    #[test]
    fn nonlinear_cg_next_direction_restarts_on_restart_interval() {
        let direction = nonlinear_cg_next_direction(
            &[[1.0, 0.0, 0.0]],
            &[[0.0, 0.0, 0.0]],
            &[[0.0, 2.0, 0.0]],
            &[[0.0, 5.0, 0.0]],
            &[1.0],
            &[1.0],
            NONLINEAR_CG_RESTART_INTERVAL,
        );

        assert_eq!(direction, vec![[-0.0, -2.0, -0.0]]);
    }

    #[test]
    fn projected_gradient_bb_products_use_energy_metric_weights() {
        let update = projected_gradient_step_size_update(
            &[[1.0, 0.0, 0.0], [1.0, 0.0, 0.0]],
            &[[0.0, 1.0, 0.0], [0.0, 1.0, 0.0]],
            &[[0.0, 0.0, 0.0], [0.0, 0.0, 0.0]],
            &[[-2_000.0, 0.0, 0.0], [-4_000.0, 0.0, 0.0]],
            &[1.0, 10.0],
            &[1.0, 1.0],
            true,
            0,
        );

        assert!((update.step_size - 11.0 / 42_000.0).abs() < 1.0e-15);
    }

    #[test]
    fn nonlinear_cg_pr_plus_uses_energy_metric_weights() {
        let direction = nonlinear_cg_next_direction(
            &[[0.0, 0.0, 1.0], [0.0, 0.0, 1.0]],
            &[[1.0, 0.0, 0.0], [1.0, 0.0, 0.0]],
            &[[2.0, 0.0, 0.0], [3.0, 0.0, 0.0]],
            &[[0.0, 1.0, 0.0], [0.0, 1.0, 0.0]],
            &[1.0, 10.0],
            &[1.0, 1.0],
            1,
        );
        let expected_beta = 62.0 / 11.0;

        assert!((direction[0][1] - expected_beta).abs() < 1.0e-12);
        assert!((direction[1][1] - expected_beta).abs() < 1.0e-12);
    }

    #[test]
    fn direct_minimizer_step_metrics_stamp_backend_neutral_stats() {
        let mut stats = StepStats {
            max_dm_dt: 7.0,
            ..StepStats::default()
        };

        let torque = apply_direct_minimizer_step_metrics(
            &mut stats,
            42,
            3e-6,
            &[[1.0, 0.0, 0.0]],
            &[[0.0, 4.0, 3.0]],
            None,
            None,
        );

        assert_eq!(torque, 5.0);
        assert_eq!(stats.step, 42);
        assert_eq!(stats.time, 0.0);
        assert_eq!(stats.dt, 0.0);
        assert_eq!(stats.pseudo_time_s, None);
        assert_eq!(stats.max_dm_dt, 0.0);
        assert_eq!(stats.max_torque_Apm, 5.0);
        assert_eq!(stats.max_torque_T, 5.0 * MU0);
        assert_eq!(stats.max_h_eff, 5.0);
        assert_eq!(
            stats.per_object_scalars["free"]["accepted_step_m_per_A"],
            3e-6
        );
    }
}
