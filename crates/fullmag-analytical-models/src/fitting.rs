//! Execution modes `Fit` (bounded Levenberg-Marquardt) and `Validate` (quantitative residual check),
//! preserving stable branch, mode, and sample identities across comparisons and residuals.

use std::collections::BTreeMap;

use nalgebra::{DMatrix, DVector};
use serde::{Deserialize, Serialize};

use crate::compatibility::{SimulationApplicabilityReport, SimulationContextMetadata};
use crate::manifest::{AnalyticalModelError, ScientificModelProvenance};
use crate::quantities::{
    build_sample_ids, AnalyticalQuantityKind, AxisSamplingSpec, EvaluateRequest,
    EvaluatedQuantityPayload, SamplingSpec,
};
use crate::registry::AnalyticalModel;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum FitParameterSpec {
    Fixed {
        value_si: f64,
    },
    Fit {
        initial_si: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lower_bound_si: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        upper_bound_si: Option<f64>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FitRequest {
    pub formulation_id: String,
    #[serde(default)]
    pub enabled_effects: Vec<String>,
    pub quantity: AnalyticalQuantityKind,
    pub parameters: BTreeMap<String, FitParameterSpec>,
    /// Observed independent axis values in SI units (e.g. B_ext [T] or k [rad/m]).
    pub x_si: Vec<f64>,
    /// Observed dependent target values in SI units (e.g. f [Hz]).
    pub y_si: Vec<f64>,
    /// Optional explicit branch selector for multi-branch models (defaults to primary branch).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_id: Option<String>,
    /// Optional explicit mode selector for multi-mode models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_id: Option<String>,
    /// Optional stable sample identifiers aligned 1:1 with `x_si`/`y_si`.
    #[serde(default)]
    pub sample_ids: Vec<String>,
    #[serde(default)]
    pub sampling_hints: SamplingSpec,
    #[serde(default = "default_max_iterations")]
    pub max_iterations: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub simulation_context: Option<SimulationContextMetadata>,
}

fn default_max_iterations() -> usize {
    80
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FitResult {
    pub quantity: AnalyticalQuantityKind,
    pub branch_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_id: Option<String>,
    #[serde(default)]
    pub sample_ids: Vec<String>,
    pub fitted_parameters_si: BTreeMap<String, f64>,
    /// 1-sigma asymptotic standard errors for fitted parameters (`0.0` for fixed parameters).
    pub parameter_uncertainties_si: BTreeMap<String, f64>,
    pub rmse_si: f64,
    pub max_abs_error_si: f64,
    pub r_squared: f64,
    pub iterations: usize,
    pub converged: bool,
    pub x_si: Vec<f64>,
    pub fitted_y_si: Vec<f64>,
    pub residuals_si: Vec<f64>,
    pub provenance: ScientificModelProvenance,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ValidateRequest {
    pub formulation_id: String,
    #[serde(default)]
    pub enabled_effects: Vec<String>,
    #[serde(default)]
    pub parameters_si: BTreeMap<String, f64>,
    pub quantity: AnalyticalQuantityKind,
    /// Simulation independent axis values in SI units.
    pub x_si: Vec<f64>,
    /// Simulation dependent values in SI units.
    pub y_si: Vec<f64>,
    /// Optional explicit branch selector for multi-branch models (defaults to primary branch).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_id: Option<String>,
    /// Optional explicit mode selector for multi-mode models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_id: Option<String>,
    /// Optional stable sample identifiers aligned 1:1 with `x_si`/`y_si`.
    #[serde(default)]
    pub sample_ids: Vec<String>,
    #[serde(default)]
    pub sampling_hints: SamplingSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_min_si: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_max_si: Option<f64>,
    #[serde(default = "default_validate_rel_tol")]
    pub tolerance_rel: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub simulation_context: Option<SimulationContextMetadata>,
}

fn default_validate_rel_tol() -> f64 {
    0.05
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ValidateResult {
    pub quantity: AnalyticalQuantityKind,
    pub branch_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_id: Option<String>,
    #[serde(default)]
    pub sample_ids: Vec<String>,
    pub sample_count: usize,
    pub rmse_si: f64,
    pub max_abs_error_si: f64,
    pub mean_relative_error: f64,
    pub max_relative_error: f64,
    pub tolerance_rel: f64,
    pub within_tolerance: bool,
    pub x_si: Vec<f64>,
    pub simulation_y_si: Vec<f64>,
    pub model_y_si: Vec<f64>,
    pub residuals_si: Vec<f64>,
    pub applicability: SimulationApplicabilityReport,
    pub provenance: ScientificModelProvenance,
}

struct Selected1DBranch {
    branch_id: String,
    mode_id: Option<String>,
    y_si: Vec<f64>,
}

fn extract_selected_1d_branch(
    payload: &EvaluatedQuantityPayload,
    expected_len: usize,
    requested_branch_id: Option<&str>,
    requested_mode_id: Option<&str>,
) -> Result<Selected1DBranch, AnalyticalModelError> {
    match payload {
        EvaluatedQuantityPayload::Curve1D { branches, .. } => {
            if branches.is_empty() {
                return Err(AnalyticalModelError::NumericalFailure(
                    "model produced no 1D branches".into(),
                ));
            }
            let selected = if requested_branch_id.is_some() || requested_mode_id.is_some() {
                branches
                    .iter()
                    .find(|b| {
                        let branch_ok = requested_branch_id
                            .map(|id| b.branch_id == id)
                            .unwrap_or(true);
                        let mode_ok = requested_mode_id
                            .map(|id| b.mode_id.as_deref() == Some(id))
                            .unwrap_or(true);
                        branch_ok && mode_ok
                    })
                    .ok_or_else(|| {
                        AnalyticalModelError::InvalidParameter(format!(
                            "no evaluated branch matched branch_id={requested_branch_id:?}, mode_id={requested_mode_id:?}"
                        ))
                    })?
            } else {
                &branches[0]
            };
            if selected.y_si.len() != expected_len {
                return Err(AnalyticalModelError::NumericalFailure(format!(
                    "expected {expected_len} evaluated points, got {}",
                    selected.y_si.len()
                )));
            }
            Ok(Selected1DBranch {
                branch_id: selected.branch_id.clone(),
                mode_id: selected.mode_id.clone(),
                y_si: selected.y_si.clone(),
            })
        }
        EvaluatedQuantityPayload::Scalar {
            branch_id,
            mode_id,
            value_si,
            ..
        } => {
            if let Some(req_b) = requested_branch_id {
                if branch_id != req_b {
                    return Err(AnalyticalModelError::InvalidParameter(format!(
                        "scalar branch_id '{branch_id}' does not match requested '{req_b}'"
                    )));
                }
            }
            if let Some(req_m) = requested_mode_id {
                if mode_id.as_deref() != Some(req_m) {
                    return Err(AnalyticalModelError::InvalidParameter(format!(
                        "scalar mode_id '{mode_id:?}' does not match requested '{req_m}'"
                    )));
                }
            }
            Ok(Selected1DBranch {
                branch_id: branch_id.clone(),
                mode_id: mode_id.clone(),
                y_si: vec![*value_si; expected_len],
            })
        }
        EvaluatedQuantityPayload::Surface2D { .. } => {
            Err(AnalyticalModelError::UnsupportedQuantity(
                "1D fit/validate requires a 1D curve or scalar quantity".into(),
            ))
        }
    }
}

/// Runs bounded Levenberg-Marquardt parameter fitting on any model supporting 1D evaluation.
pub fn run_model_fit(
    model: &dyn AnalyticalModel,
    request: &FitRequest,
) -> Result<FitResult, AnalyticalModelError> {
    let manifest = model.manifest();
    if !manifest.capabilities.fit {
        return Err(AnalyticalModelError::UnsupportedQuantity(format!(
            "model '{}' does not support parameter fitting",
            manifest.model_id
        )));
    }
    if request.x_si.is_empty() || request.x_si.len() != request.y_si.len() {
        return Err(AnalyticalModelError::InvalidParameter(
            "fit requires non-empty x_si and y_si arrays of equal length".into(),
        ));
    }
    if !request.sample_ids.is_empty() && request.sample_ids.len() != request.x_si.len() {
        return Err(AnalyticalModelError::InvalidParameter(format!(
            "sample_ids length ({}) must match x_si length ({})",
            request.sample_ids.len(),
            request.x_si.len()
        )));
    }
    if request.x_si.iter().any(|v| !v.is_finite()) || request.y_si.iter().any(|v| !v.is_finite()) {
        return Err(AnalyticalModelError::InvalidParameter(
            "fit data points must all be finite".into(),
        ));
    }
    let normalized_effects =
        manifest.validate_composition(&request.formulation_id, &request.enabled_effects)?;

    let mut base_params = manifest.default_parameters_si();
    let mut free_ids: Vec<String> = Vec::new();
    let mut free_bounds: Vec<(f64, f64)> = Vec::new();
    let mut free_vals: Vec<f64> = Vec::new();

    for (param_id, spec) in &request.parameters {
        let desc = manifest
            .parameters
            .iter()
            .find(|p| p.id == *param_id)
            .ok_or_else(|| {
                AnalyticalModelError::InvalidParameter(format!(
                    "unknown fit parameter '{param_id}' for model '{}'",
                    manifest.model_id
                ))
            })?;
        match spec {
            FitParameterSpec::Fixed { value_si } => {
                if !value_si.is_finite() {
                    return Err(AnalyticalModelError::InvalidParameter(format!(
                        "fixed parameter '{param_id}' must be finite"
                    )));
                }
                base_params.insert(param_id.clone(), *value_si);
            }
            FitParameterSpec::Fit {
                initial_si,
                lower_bound_si,
                upper_bound_si,
            } => {
                if !desc.fittable {
                    return Err(AnalyticalModelError::InvalidParameter(format!(
                        "parameter '{param_id}' is not fittable for model '{}'",
                        manifest.model_id
                    )));
                }
                if !initial_si.is_finite() {
                    return Err(AnalyticalModelError::InvalidParameter(format!(
                        "initial value for '{param_id}' must be finite"
                    )));
                }
                let lo = lower_bound_si
                    .or(desc.min_si)
                    .unwrap_or(f64::NEG_INFINITY);
                let hi = upper_bound_si.or(desc.max_si).unwrap_or(f64::INFINITY);
                if lo > hi {
                    return Err(AnalyticalModelError::InvalidParameter(format!(
                        "invalid bounds for '{param_id}': lower {lo} > upper {hi}"
                    )));
                }
                let clamped = initial_si.clamp(lo, hi);
                free_ids.push(param_id.clone());
                free_bounds.push((lo, hi));
                free_vals.push(clamped);
                base_params.insert(param_id.clone(), clamped);
            }
        }
    }

    let n = request.x_si.len();
    let p = free_ids.len();
    let mut sampling = request.sampling_hints.clone();
    sampling.axis_x = Some(AxisSamplingSpec {
        min: request.x_si.iter().copied().fold(f64::INFINITY, f64::min),
        max: request
            .x_si
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max),
        samples: n,
        explicit_values: Some(request.x_si.clone()),
    });

    let eval_branch =
        |params: &BTreeMap<String, f64>| -> Result<Selected1DBranch, AnalyticalModelError> {
            let res = model.evaluate(&EvaluateRequest {
                formulation_id: request.formulation_id.clone(),
                enabled_effects: normalized_effects.clone(),
                parameters_si: params.clone(),
                quantity: request.quantity,
                sampling: sampling.clone(),
                simulation_context: request.simulation_context.clone(),
            })?;
            extract_selected_1d_branch(
                &res.payload,
                n,
                request.branch_id.as_deref(),
                request.mode_id.as_deref(),
            )
        };

    let y_scale = request
        .y_si
        .iter()
        .map(|v| v.abs())
        .fold(0.0_f64, f64::max)
        .max(1.0);

    let mut current_params = base_params;
    let initial_selected = eval_branch(&current_params)?;
    let selected_branch_id = initial_selected.branch_id;
    let selected_mode_id = initial_selected.mode_id;
    let mut current_y = initial_selected.y_si;
    let mut residuals: Vec<f64> = current_y
        .iter()
        .zip(&request.y_si)
        .map(|(m, o)| m - o)
        .collect();
    let mut cost = residuals.iter().map(|r| (r / y_scale).powi(2)).sum::<f64>();

    let mut lambda = 1e-3_f64;
    let mut iterations = 0usize;
    let mut converged = p == 0;
    let max_iter = request.max_iterations.clamp(1, 300);

    // Parameter scaling so parameters spanning 1e-12..1e6 (e.g. Aex vs Ms) and
    // zero-initialized parameters (e.g. Ku_perp, D_ind) stay well-conditioned.
    let param_scales: Vec<f64> = free_vals
        .iter()
        .enumerate()
        .map(|(j, &v)| {
            let desc = manifest.parameters.iter().find(|d| d.id == free_ids[j]);
            let desc_default = desc.map(|d| d.default_value_si.abs()).unwrap_or(0.0);
            let unit_scale = desc
                .filter(|d| d.display_scale.is_finite() && d.display_scale > 0.0)
                .map(|d| 1.0 / d.display_scale)
                .unwrap_or(1.0);
            v.abs().max(desc_default).max(unit_scale).max(1e-12)
        })
        .collect();

    if p > 0 {
        for iter in 0..max_iter {
            iterations = iter + 1;
            let mut jac = DMatrix::<f64>::zeros(n, p);
            for j in 0..p {
                let scale = param_scales[j];
                let h = 1e-6 * scale;
                let orig = free_vals[j];
                let (lo, hi) = free_bounds[j];
                let plus = (orig + h).min(hi);
                let minus = (orig - h).max(lo);
                let denom = plus - minus;
                if denom.abs() < 1e-30 {
                    continue;
                }

                let mut p_plus = current_params.clone();
                p_plus.insert(free_ids[j].clone(), plus);
                let y_plus = eval_branch(&p_plus)?.y_si;

                let mut p_minus = current_params.clone();
                p_minus.insert(free_ids[j].clone(), minus);
                let y_minus = eval_branch(&p_minus)?.y_si;

                for i in 0..n {
                    jac[(i, j)] = ((y_plus[i] - y_minus[i]) / denom) * (scale / y_scale);
                }
            }

            let r_vec = DVector::from_iterator(n, residuals.iter().map(|r| r / y_scale));
            let jt = jac.transpose();
            let jtj = &jt * &jac;
            let grad = &jt * &r_vec;

            if grad.norm() < 1e-11 {
                converged = true;
                break;
            }

            let mut accepted = false;
            for _ in 0..14 {
                let mut lhs = jtj.clone();
                for j in 0..p {
                    let diag = lhs[(j, j)].abs().max(1e-12);
                    lhs[(j, j)] += lambda * diag;
                }
                let Some(delta_scaled) = lhs.lu().solve(&(-&grad)) else {
                    lambda *= 10.0;
                    continue;
                };

                let mut trial_free = free_vals.clone();
                let mut trial_params = current_params.clone();
                let mut max_rel_step = 0.0_f64;
                for j in 0..p {
                    let (lo, hi) = free_bounds[j];
                    let next_val =
                        (free_vals[j] + delta_scaled[j] * param_scales[j]).clamp(lo, hi);
                    max_rel_step =
                        max_rel_step.max(((next_val - free_vals[j]) / param_scales[j]).abs());
                    trial_free[j] = next_val;
                    trial_params.insert(free_ids[j].clone(), next_val);
                }

                if let Ok(trial_branch) = eval_branch(&trial_params) {
                    let trial_y = trial_branch.y_si;
                    let trial_res: Vec<f64> = trial_y
                        .iter()
                        .zip(&request.y_si)
                        .map(|(m, o)| m - o)
                        .collect();
                    let trial_cost = trial_res.iter().map(|r| (r / y_scale).powi(2)).sum::<f64>();
                    if trial_cost < cost {
                        let rel_improvement = (cost - trial_cost) / cost.max(1e-30);
                        free_vals = trial_free;
                        current_params = trial_params;
                        current_y = trial_y;
                        residuals = trial_res;
                        cost = trial_cost;
                        lambda = (lambda * 0.3).max(1e-12);
                        accepted = true;
                        if max_rel_step < 1e-10 || rel_improvement < 1e-12 {
                            converged = true;
                        }
                        break;
                    }
                }
                lambda *= 5.0;
                if lambda > 1e14 {
                    break;
                }
            }

            if converged || !accepted {
                if !accepted && cost < 1e-18 {
                    converged = true;
                }
                break;
            }
        }
    }

    // Compute asymptotic 1-sigma parameter uncertainties from (J^T J)^(-1) * s^2.
    let mut uncertainties: BTreeMap<String, f64> = current_params
        .keys()
        .map(|k| (k.clone(), 0.0_f64))
        .collect();
    let sse = residuals.iter().map(|r| r * r).sum::<f64>();
    let rmse_si = (sse / (n as f64)).sqrt();
    let max_abs_error_si = residuals.iter().map(|r| r.abs()).fold(0.0_f64, f64::max);
    let y_mean = request.y_si.iter().sum::<f64>() / (n as f64);
    let sst = request
        .y_si
        .iter()
        .map(|y| (y - y_mean).powi(2))
        .sum::<f64>();
    let r_squared = if sst > 0.0 {
        1.0 - (sse / sst)
    } else if sse == 0.0 {
        1.0
    } else {
        0.0
    };

    if p > 0 && n > p {
        let mut jac = DMatrix::<f64>::zeros(n, p);
        for j in 0..p {
            let scale = param_scales[j];
            let h = 1e-6 * scale;
            let orig = free_vals[j];
            let (lo, hi) = free_bounds[j];
            let plus = (orig + h).min(hi);
            let minus = (orig - h).max(lo);
            let denom = plus - minus;
            if denom.abs() < 1e-30 {
                continue;
            }
            let mut p_plus = current_params.clone();
            p_plus.insert(free_ids[j].clone(), plus);
            let mut p_minus = current_params.clone();
            p_minus.insert(free_ids[j].clone(), minus);
            if let (Ok(b_plus), Ok(b_minus)) = (eval_branch(&p_plus), eval_branch(&p_minus)) {
                for i in 0..n {
                    jac[(i, j)] = ((b_plus.y_si[i] - b_minus.y_si[i]) / denom) * scale;
                }
            }
        }
        let jtj = jac.transpose() * &jac;
        if let Some(inv) = jtj.try_inverse() {
            let sigma2 = sse / ((n - p) as f64);
            for j in 0..p {
                let var = (inv[(j, j)] * sigma2).max(0.0);
                uncertainties.insert(free_ids[j].clone(), var.sqrt() * param_scales[j]);
            }
        }
    }

    let final_eval = model.evaluate(&EvaluateRequest {
        formulation_id: request.formulation_id.clone(),
        enabled_effects: normalized_effects,
        parameters_si: current_params.clone(),
        quantity: request.quantity,
        sampling,
        simulation_context: request.simulation_context.clone(),
    })?;

    let resolved_sample_ids = if request.sample_ids.is_empty() {
        build_sample_ids(&selected_branch_id, n)
    } else {
        request.sample_ids.clone()
    };

    Ok(FitResult {
        quantity: request.quantity,
        branch_id: selected_branch_id,
        mode_id: selected_mode_id,
        sample_ids: resolved_sample_ids,
        fitted_parameters_si: current_params,
        parameter_uncertainties_si: uncertainties,
        rmse_si,
        max_abs_error_si,
        r_squared,
        iterations,
        converged,
        x_si: request.x_si.clone(),
        fitted_y_si: current_y,
        residuals_si: residuals,
        provenance: final_eval.provenance,
    })
}

/// Quantitative validation of an analytical model against simulation data in SI units.
pub fn run_model_validate(
    model: &dyn AnalyticalModel,
    request: &ValidateRequest,
) -> Result<ValidateResult, AnalyticalModelError> {
    let manifest = model.manifest();
    if request.x_si.is_empty() || request.x_si.len() != request.y_si.len() {
        return Err(AnalyticalModelError::InvalidParameter(
            "validate requires non-empty x_si and y_si arrays of equal length".into(),
        ));
    }
    if !request.sample_ids.is_empty() && request.sample_ids.len() != request.x_si.len() {
        return Err(AnalyticalModelError::InvalidParameter(format!(
            "sample_ids length ({}) must match x_si length ({})",
            request.sample_ids.len(),
            request.x_si.len()
        )));
    }
    if !request.tolerance_rel.is_finite() || request.tolerance_rel <= 0.0 {
        return Err(AnalyticalModelError::InvalidParameter(
            "tolerance_rel must be finite and > 0".into(),
        ));
    }
    let normalized_effects =
        manifest.validate_composition(&request.formulation_id, &request.enabled_effects)?;
    let resolved_params = manifest.resolve_parameters(&request.parameters_si)?;

    let mut filtered_x = Vec::new();
    let mut filtered_y = Vec::new();
    let mut filtered_sample_ids = Vec::new();
    let has_explicit_sample_ids = !request.sample_ids.is_empty();

    for (idx, (&x, &y)) in request.x_si.iter().zip(&request.y_si).enumerate() {
        if !x.is_finite() || !y.is_finite() {
            return Err(AnalyticalModelError::InvalidParameter(
                "validate arrays must contain finite values".into(),
            ));
        }
        if let Some(min_x) = request.domain_min_si {
            if x < min_x {
                continue;
            }
        }
        if let Some(max_x) = request.domain_max_si {
            if x > max_x {
                continue;
            }
        }
        filtered_x.push(x);
        filtered_y.push(y);
        if has_explicit_sample_ids {
            filtered_sample_ids.push(request.sample_ids[idx].clone());
        }
    }

    if filtered_x.is_empty() {
        return Err(AnalyticalModelError::InvalidParameter(
            "no simulation data points fall within the requested validation domain".into(),
        ));
    }

    let mut sampling = request.sampling_hints.clone();
    sampling.axis_x = Some(AxisSamplingSpec {
        min: filtered_x.iter().copied().fold(f64::INFINITY, f64::min),
        max: filtered_x
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max),
        samples: filtered_x.len(),
        explicit_values: Some(filtered_x.clone()),
    });

    let eval_res = model.evaluate(&EvaluateRequest {
        formulation_id: request.formulation_id.clone(),
        enabled_effects: normalized_effects.clone(),
        parameters_si: resolved_params.clone(),
        quantity: request.quantity,
        sampling,
        simulation_context: request.simulation_context.clone(),
    })?;

    let selected = extract_selected_1d_branch(
        &eval_res.payload,
        filtered_x.len(),
        request.branch_id.as_deref(),
        request.mode_id.as_deref(),
    )?;
    let model_y_si = selected.y_si;
    let residuals_si: Vec<f64> = filtered_y
        .iter()
        .zip(&model_y_si)
        .map(|(sim, ana)| sim - ana)
        .collect();

    let n = filtered_x.len();
    let rmse_si = (residuals_si.iter().map(|r| r * r).sum::<f64>() / (n as f64)).sqrt();
    let max_abs_error_si = residuals_si.iter().map(|r| r.abs()).fold(0.0_f64, f64::max);
    let mut sum_rel = 0.0_f64;
    let mut max_rel = 0.0_f64;
    for (i, &res) in residuals_si.iter().enumerate() {
        let denom = filtered_y[i].abs().max(model_y_si[i].abs()).max(1e-30);
        let rel = res.abs() / denom;
        sum_rel += rel;
        max_rel = max_rel.max(rel);
    }
    let mean_relative_error = sum_rel / (n as f64);
    let applicability = model.assess_applicability(
        &request.formulation_id,
        &normalized_effects,
        &resolved_params,
        request.simulation_context.as_ref(),
    );

    let resolved_sample_ids = if has_explicit_sample_ids {
        filtered_sample_ids
    } else {
        build_sample_ids(&selected.branch_id, n)
    };

    Ok(ValidateResult {
        quantity: request.quantity,
        branch_id: selected.branch_id,
        mode_id: selected.mode_id,
        sample_ids: resolved_sample_ids,
        sample_count: n,
        rmse_si,
        max_abs_error_si,
        mean_relative_error,
        max_relative_error: max_rel,
        tolerance_rel: request.tolerance_rel,
        within_tolerance: max_rel <= request.tolerance_rel,
        x_si: filtered_x,
        simulation_y_si: filtered_y,
        model_y_si,
        residuals_si,
        applicability,
        provenance: eval_res.provenance,
    })
}
