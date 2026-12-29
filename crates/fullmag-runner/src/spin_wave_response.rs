//! Bounded, unit-aware time-domain spin-wave response analysis.

use std::collections::BTreeSet;

use fullmag_ir::{
    BackendPlanIR, ExecutionPlanIR, FieldSpatialProfileIR, FieldTargetIR, FieldTimeOriginIR,
    ProblemIR,
};
use num_complex::Complex64;
use rustfft::FftPlanner;
use serde::{Deserialize, Serialize};

use crate::types::{AuxiliaryArtifact, ExecutedRun, RunError, RunStatus, StepStats};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SpectrumPeak {
    pub index: usize,
    pub frequency_hz: f64,
    pub power: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SpinWaveResponseArtifact {
    pub schema_version: String,
    pub time_unit: String,
    pub frequency_unit: String,
    pub trace_unit: String,
    pub source_unit: String,
    pub susceptibility_unit: String,
    pub weighting: String,
    pub detrend: String,
    pub window: String,
    pub normalization: String,
    pub reference_m0: f64,
    pub reference_m0_secondary: f64,
    pub response_component: String,
    pub transverse_components: [String; 2],
    pub time_s: Vec<f64>,
    pub response_trace: Vec<f64>,
    pub secondary_response_trace: Vec<f64>,
    pub source_trace: Vec<f64>,
    pub frequency_hz: Vec<f64>,
    pub response_psd: Vec<f64>,
    pub primary_response_psd: Vec<f64>,
    pub secondary_response_psd: Vec<f64>,
    pub source_psd: Vec<f64>,
    pub response_spectrum_real: Vec<f64>,
    pub response_spectrum_imag: Vec<f64>,
    pub secondary_response_spectrum_real: Vec<f64>,
    pub secondary_response_spectrum_imag: Vec<f64>,
    pub source_spectrum_real: Vec<f64>,
    pub source_spectrum_imag: Vec<f64>,
    pub window_values: Vec<f64>,
    pub window_power_sum: f64,
    pub nyquist_hz: f64,
    pub susceptibility_abs: Vec<Option<f64>>,
    pub peaks: Vec<SpectrumPeak>,
}

pub fn moment_weighted_component(
    vectors: &[[f64; 3]],
    moment_weights: &[f64],
    component: usize,
) -> Result<f64, String> {
    if vectors.len() != moment_weights.len() || component >= 3 || vectors.is_empty() {
        return Err(
            "weighted component requires equal non-empty vectors/weights and component < 3".into(),
        );
    }
    let denominator: f64 = moment_weights.iter().sum();
    if !denominator.is_finite() || denominator <= 0.0 {
        return Err("moment weights must have a finite positive sum".into());
    }
    Ok(vectors
        .iter()
        .zip(moment_weights)
        .map(|(vector, weight)| vector[component] * weight)
        .sum::<f64>()
        / denominator)
}

pub fn build_gamma_response(
    time_s: &[f64],
    response_trace: &[f64],
    source_trace: &[f64],
    susceptibility_floor_fraction: f64,
) -> Result<SpinWaveResponseArtifact, String> {
    build_gamma_response_with_detrend(
        time_s,
        response_trace,
        source_trace,
        susceptibility_floor_fraction,
        "linear",
    )
}

pub fn build_gamma_response_with_detrend(
    time_s: &[f64],
    response_trace: &[f64],
    source_trace: &[f64],
    susceptibility_floor_fraction: f64,
    detrend: &str,
) -> Result<SpinWaveResponseArtifact, String> {
    validate_uniform_trace(time_s, response_trace, source_trace)?;
    let window_values = hann_window(time_s.len());
    let response_conditioned = apply_window(
        &condition_trace(time_s, response_trace, detrend)?,
        &window_values,
    );
    let source_conditioned = apply_window(
        &condition_trace(time_s, source_trace, detrend)?,
        &window_values,
    );
    let dt = time_s[1] - time_s[0];
    let response_fft = one_sided_fft(&response_conditioned);
    let source_fft = one_sided_fft(&source_conditioned);
    let frequency_hz = (0..response_fft.len())
        .map(|index| index as f64 / (time_s.len() as f64 * dt))
        .collect::<Vec<_>>();
    let window_power_sum = window_values.iter().map(|value| value * value).sum::<f64>();
    let normalization = time_s.len() as f64 * window_power_sum;
    let response_psd = response_fft
        .iter()
        .enumerate()
        .map(|(index, value)| {
            one_sided_factor(index, time_s.len()) * value.norm_sqr() / normalization
        })
        .collect::<Vec<_>>();
    let source_psd = source_fft
        .iter()
        .enumerate()
        .map(|(index, value)| {
            one_sided_factor(index, time_s.len()) * value.norm_sqr() / normalization
        })
        .collect::<Vec<_>>();
    let source_max = source_fft
        .iter()
        .map(|value| value.norm())
        .fold(0.0, f64::max);
    let floor = source_max * susceptibility_floor_fraction.max(0.0);
    let susceptibility_abs = response_fft
        .iter()
        .zip(&source_fft)
        .map(|(response, source)| {
            (source.norm() > floor && source.norm() > 0.0).then_some((*response / *source).norm())
        })
        .collect();
    let peaks = spectrum_peaks(&frequency_hz, &response_psd);

    Ok(SpinWaveResponseArtifact {
        schema_version: "spin_wave_response.gamma.v1".into(),
        time_unit: "s".into(),
        frequency_unit: "Hz".into(),
        trace_unit: "1".into(),
        source_unit: "A/m".into(),
        susceptibility_unit: "m/A".into(),
        weighting: "Ms_times_lumped_volume".into(),
        detrend: detrend.into(),
        window: "hann".into(),
        normalization: "one_sided_abs_fft_squared_over_N_sum_window_squared".into(),
        reference_m0: 0.0,
        reference_m0_secondary: 0.0,
        response_component: "configured".into(),
        transverse_components: ["configured".into(), "none".into()],
        time_s: time_s.to_vec(),
        response_trace: response_trace.to_vec(),
        secondary_response_trace: vec![0.0; time_s.len()],
        source_trace: source_trace.to_vec(),
        frequency_hz,
        primary_response_psd: response_psd.clone(),
        secondary_response_psd: vec![0.0; response_psd.len()],
        response_psd,
        source_psd,
        response_spectrum_real: response_fft.iter().map(|value| value.re).collect(),
        response_spectrum_imag: response_fft.iter().map(|value| -value.im).collect(),
        secondary_response_spectrum_real: vec![0.0; response_fft.len()],
        secondary_response_spectrum_imag: vec![0.0; response_fft.len()],
        source_spectrum_real: source_fft.iter().map(|value| value.re).collect(),
        source_spectrum_imag: source_fft.iter().map(|value| -value.im).collect(),
        window_values,
        window_power_sum,
        nyquist_hz: 0.5 / dt,
        susceptibility_abs,
        peaks,
    })
}

pub fn build_gamma_transverse_response_with_detrend(
    time_s: &[f64],
    primary_trace: &[f64],
    secondary_trace: &[f64],
    source_trace: &[f64],
    susceptibility_floor_fraction: f64,
    detrend: &str,
) -> Result<SpinWaveResponseArtifact, String> {
    validate_uniform_trace(time_s, secondary_trace, source_trace)?;
    let mut artifact = build_gamma_response_with_detrend(
        time_s,
        primary_trace,
        source_trace,
        susceptibility_floor_fraction,
        detrend,
    )?;
    let secondary_conditioned = apply_window(
        &condition_trace(time_s, secondary_trace, detrend)?,
        &artifact.window_values,
    );
    let secondary_fft = one_sided_fft(&secondary_conditioned);
    let normalization = time_s.len() as f64 * artifact.window_power_sum;
    let secondary_psd = secondary_fft
        .iter()
        .enumerate()
        .map(|(index, value)| {
            one_sided_factor(index, time_s.len()) * value.norm_sqr() / normalization
        })
        .collect::<Vec<_>>();
    artifact.secondary_response_trace = secondary_trace.to_vec();
    artifact.secondary_response_spectrum_real =
        secondary_fft.iter().map(|value| value.re).collect();
    artifact.secondary_response_spectrum_imag =
        secondary_fft.iter().map(|value| -value.im).collect();
    artifact.secondary_response_psd = secondary_psd.clone();
    artifact
        .response_psd
        .iter_mut()
        .zip(secondary_psd)
        .for_each(|(sum, secondary)| *sum += secondary);
    artifact.peaks = spectrum_peaks(&artifact.frequency_hz, &artifact.response_psd);
    Ok(artifact)
}

fn spectrum_peaks(frequency_hz: &[f64], response_psd: &[f64]) -> Vec<SpectrumPeak> {
    let mut peaks = response_psd
        .iter()
        .enumerate()
        .skip(1)
        .filter(|(index, power)| {
            *index + 1 < response_psd.len()
                && **power > response_psd[*index - 1]
                && **power >= response_psd[*index + 1]
        })
        .map(|(index, power)| SpectrumPeak {
            index,
            frequency_hz: frequency_hz[index],
            power: *power,
        })
        .collect::<Vec<_>>();
    peaks.sort_by(|left, right| right.power.total_cmp(&left.power));
    peaks.truncate(32);
    peaks
}

pub(crate) fn append_requested_spin_wave_artifacts(
    problem: &ProblemIR,
    plan: &ExecutionPlanIR,
    executed: &mut ExecutedRun,
    duration_s: f64,
) -> Result<(), RunError> {
    let Some(request) = problem
        .problem_meta
        .runtime_metadata
        .get("spin_wave_response")
    else {
        return Ok(());
    };
    if request.get("analysis").and_then(serde_json::Value::as_str) != Some("gamma")
        || executed.result.status != RunStatus::Completed
    {
        return Ok(());
    }
    let has_active_antenna = match &plan.backend_plan {
        BackendPlanIR::Fem(fem) => fem.solved_antenna_drive_bases.iter().any(|basis| {
            crate::time_events::resolved_solved_antenna_drive_is_active(basis, &fem.time_stage)
        }),
        BackendPlanIR::Fdm(fdm) => fdm.solved_antenna_drive_bases.iter().any(|basis| {
            crate::time_events::resolved_solved_antenna_drive_is_active(basis, &fdm.time_stage)
        }),
        _ => false,
    };
    if has_active_antenna {
        return Err(run_error(
            "Gamma analysis does not resolve the spatial source of a solved antenna; finite-k analysis requires a supported FEM plan and recorded m and H_drive snapshots",
        ));
    }
    let requested_component = request
        .get("response_component")
        .and_then(serde_json::Value::as_str);
    let (drives, time_stage, reference_state, weights) = match &plan.backend_plan {
        BackendPlanIR::Fem(fem) => (
            fem.field_drives.as_slice(),
            &fem.time_stage,
            &fem.initial_magnetization,
            fem_moment_weights(fem)?,
        ),
        BackendPlanIR::Fdm(fdm) => (
            fdm.field_drives.as_slice(),
            &fdm.time_stage,
            &fdm.initial_magnetization,
            fdm_moment_weights(fdm),
        ),
        _ => {
            return Err(run_error(
                "Γ time-domain analysis requires an FDM or FEM time-evolution plan",
            ))
        }
    };
    let mean_m0 = [
        moment_weighted_component(reference_state, &weights, 0).map_err(run_error)?,
        moment_weighted_component(reference_state, &weights, 1).map_err(run_error)?,
        moment_weighted_component(reference_state, &weights, 2).map_err(run_error)?,
    ];
    let (component, secondary_component) = match requested_component {
        Some("mx") => {
            let sec = if mean_m0[1].abs() <= mean_m0[2].abs() { 1 } else { 2 };
            (0usize, sec)
        }
        Some("my") => {
            // Preserve legacy (my, mz) for m0 || x while picking mx when m0 || z.
            let sec = if mean_m0[2].abs() > 0.8 && mean_m0[0].abs() < 0.5 { 0 } else { 2 };
            (1usize, sec)
        }
        Some("mz") => {
            let sec = if mean_m0[0].abs() < mean_m0[1].abs() && mean_m0[1].abs() > 0.8 { 0 } else { 1 };
            (2usize, sec)
        }
        None | Some("auto") => {
            // Default to the two axes most transverse to mean_m0; when m0 || x, this yields (my, mz).
            let mut axes = [0usize, 1, 2];
            axes.sort_by(|&a, &b| {
                mean_m0[a]
                    .abs()
                    .partial_cmp(&mean_m0[b].abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            // Keep historic ("my", "mz") order when x is the longitudinal axis.
            if axes[2] == 0 {
                (1, 2)
            } else {
                (axes[0], axes[1])
            }
        }
        Some(value) => {
            return Err(run_error(format!(
                "unsupported Γ response_component '{value}'; expected mx, my, mz, or auto so S_Gamma uses both transverse components"
            )))
        }
    };
    let active_drives = drives
        .iter()
        .filter(|drive| crate::time_events::resolved_field_drive_is_active(drive, time_stage))
        .collect::<Vec<_>>();
    if active_drives.is_empty() {
        return Ok(());
    }
    if active_drives.iter().any(|drive| {
        !matches!(drive.target, FieldTargetIR::Global {})
            || !matches!(drive.spatial_profile, FieldSpatialProfileIR::Uniform {})
    }) {
        return Err(run_error(
            "Γ analysis currently requires global targets with uniform spatial profiles; use finite-k analysis for localized sources",
        ));
    }
    let reference_m0 =
        moment_weighted_component(reference_state, &weights, component).map_err(run_error)?;
    let reference_m0_secondary =
        moment_weighted_component(reference_state, &weights, secondary_component).map_err(run_error)?;
    let steps = &executed.result.steps;
    let mut time_s = Vec::new();
    let mut response = Vec::new();
    let mut secondary_response = Vec::new();
    let mut observe = |time, mx, my, mz| {
        let moments = [mx, my, mz];
        time_s.push(time);
        response.push(moments[component] - reference_m0);
        secondary_response.push(moments[secondary_component] - reference_m0_secondary);
    };
    if let Some(period_s) = crate::physical_table_sample_period_s(problem) {
        let start_s = time_stage.start_time_s;
        let observed_rows = gamma_table_rows(steps, start_s, duration_s, period_s)?;
        let first = steps.iter().find(|row| row.is_physical_observation());
        if let Some(origin) = first.filter(|row| row.time == start_s) {
            observe(origin.time, origin.mx, origin.my, origin.mz);
        } else {
            // Native FEM keeps the initialized field separately from its first accepted RK step.
            let initial = &executed.initial_magnetization;
            let mx = moment_weighted_component(initial, &weights, 0).map_err(run_error)?;
            let my = moment_weighted_component(initial, &weights, 1).map_err(run_error)?;
            let mz = moment_weighted_component(initial, &weights, 2).map_err(run_error)?;
            observe(start_s, mx, my, mz);
        }
        for row in observed_rows {
            observe(row.time, row.mx, row.my, row.mz);
        }
    } else {
        for row in steps {
            observe(row.time, row.mx, row.my, row.mz);
        }
    }
    if time_s.len() < 4 {
        return Err(run_error(
            "Γ analysis requires at least four accepted time samples",
        ));
    }
    let source = build_gamma_projected_source_trace(
        &time_s,
        &active_drives,
        time_stage,
        component,
    )?;
    let source_max = source.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
    if !source_max.is_finite() || source_max <= 1.0e-30 {
        return Err(run_error(
            "Γ analysis projected source trace vanishes across all sampled times; cannot normalize susceptibility",
        ));
    }
    let floor = request
        .get("susceptibility_floor_fraction")
        .and_then(serde_json::Value::as_f64)
        .unwrap_or(1e-6);
    let detrend = request
        .get("detrend")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("none");
    let mut artifact = build_gamma_transverse_response_with_detrend(
        &time_s,
        &response,
        &secondary_response,
        &source,
        floor,
        detrend,
    )
    .map_err(|message| run_error(format!("Γ response analysis failed: {message}")))?;
    let axis_name = |idx: usize| match idx {
        0 => "mx",
        1 => "my",
        _ => "mz",
    };
    artifact.reference_m0 = reference_m0;
    artifact.reference_m0_secondary = reference_m0_secondary;
    artifact.response_component = axis_name(component).into();
    artifact.transverse_components = [
        axis_name(component).into(),
        axis_name(secondary_component).into(),
    ];
    let mut bytes = serde_json::to_vec_pretty(&artifact)
        .map_err(|error| run_error(format!("failed to serialize Γ response artifact: {error}")))?;
    bytes.push(b'\n');
    executed.auxiliary_artifacts.push(AuxiliaryArtifact {
        relative_path: "analysis/spin_wave_response.gamma.v1.json".into(),
        bytes,
    });
    Ok(())
}

fn build_gamma_projected_source_trace(
    time_s: &[f64],
    active_drives: &[&fullmag_ir::RegionalFieldDriveIR],
    time_stage: &fullmag_ir::TimeStageContextIR,
    response_component: usize,
) -> Result<Vec<f64>, RunError> {
    let mut unit_directions = Vec::with_capacity(active_drives.len());
    for drive in active_drives {
        let dir = drive.direction;
        let norm = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
        if !norm.is_finite() || norm <= 1.0e-30 {
            return Err(run_error(format!(
                "Γ analysis drive '{}' has zero or non-finite direction",
                drive.name
            )));
        }
        unit_directions.push([dir[0] / norm, dir[1] / norm, dir[2] / norm]);
    }
    let vector_field: Vec<[f64; 3]> = time_s
        .iter()
        .map(|time| {
            let mut h = [0.0_f64; 3];
            for (drive, unit) in active_drives.iter().zip(unit_directions.iter()) {
                let evaluation_time = match drive.time_origin {
                    FieldTimeOriginIR::StageLocal => *time - time_stage.waveform_origin_time_s(),
                    FieldTimeOriginIR::Absolute => *time,
                };
                let scalar = drive.amplitude_b_t / crate::MU0
                    * crate::time_dependence::evaluate_time_dependence(
                        &drive.waveform,
                        evaluation_time,
                    );
                h[0] += scalar * unit[0];
                h[1] += scalar * unit[1];
                h[2] += scalar * unit[2];
            }
            h
        })
        .collect();
    let aligned_max = vector_field
        .iter()
        .map(|h| h[response_component].abs())
        .fold(0.0_f64, f64::max);
    if aligned_max > 1.0e-30 {
        return Ok(vector_field
            .into_iter()
            .map(|h| h[response_component])
            .collect());
    }
    // Cross-susceptibility fallback: when every drive is orthogonal to the
    // observed magnetization axis, project the summed vector field onto the
    // primary active drive unit vector so opposing drives still cancel.
    let axis = unit_directions.first().copied().unwrap_or([0.0, 1.0, 0.0]);
    Ok(vector_field
        .into_iter()
        .map(|h| h[0] * axis[0] + h[1] * axis[1] + h[2] * axis[2])
        .collect())
}

/// Select recorded states for t_start + n * period inside the half-open Run.
/// The caller supplies the initialized state at n = 0 separately.
fn gamma_table_rows(
    steps: &[StepStats],
    start_s: f64,
    duration_s: f64,
    period_s: f64,
) -> Result<Vec<&StepStats>, RunError> {
    let end_s = start_s + duration_s;
    if !end_s.is_finite() || end_s <= start_s {
        return Err(run_error(
            "Γ response requires a finite positive sampling window",
        ));
    }
    let inside_window = |time| time < end_s && !crate::time_events::same_physical_time(time, end_s);
    if !inside_window(start_s + 3.0 * period_s) {
        return Err(run_error(
            "Γ analysis requires at least four observations on the table clock",
        ));
    }

    let physical = steps.iter().filter(|row| row.is_physical_observation());
    let mut last_time = None;
    for row in physical.clone() {
        if !row.time.is_finite() || row.time < start_s || last_time.is_some_and(|t| t >= row.time) {
            return Err(run_error(
                "Γ response observations must have finite, increasing physical times in this Run",
            ));
        }
        last_time = Some(row.time);
    }
    let mut rows = physical.take_while(|row| inside_window(row.time)).peekable();
    let mut before = None;
    let mut selected = Vec::new();
    let mut previous_time = start_s;
    let mut first_interval = None;
    // The FFT validator checks actual interval uniformity to one part in 1e9.
    let relative_tolerance = 1e-9;
    let tolerance = crate::schedules::OUTPUT_TIME_TOLERANCE.min(relative_tolerance * period_s);
    for index in 1_usize.. {
        let target = start_s + index as f64 * period_s;
        if !inside_window(target) {
            break;
        }
        while rows.peek().is_some_and(|row| row.time < target) {
            before = rows.next();
        }
        let distance = |row: &StepStats| (row.time - target).abs();
        let nearest = before
            .into_iter()
            .chain(rows.peek().copied())
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
            .filter(|row| row.time > previous_time && distance(row) <= tolerance)
            .ok_or_else(|| {
                run_error(format!(
                    "Γ response is missing table observation {index} at {target:e} s (period {period_s:e} s)"
                ))
            })?;
        let interval = nearest.time - previous_time;
        let dt = *first_interval.get_or_insert(interval);
        if (interval - dt).abs() > relative_tolerance * dt
            || (dt - period_s).abs() > relative_tolerance * period_s
        {
            return Err(run_error(format!(
                "Γ response table observation {index} is not uniformly sampled at period {period_s:e} s"
            )));
        }
        previous_time = nearest.time;
        selected.push(nearest);
    }
    Ok(selected)
}

fn fem_moment_weights(plan: &fullmag_ir::FemPlanIR) -> Result<Vec<f64>, RunError> {
    let element_ms = plan.ms_element_field.as_deref();
    let nonmagnetic = crate::dispatch::non_magnetic_solid_element_markers(plan);
    let mut weights = fem_lumped_weights(&plan.mesh, element_ms, &nonmagnetic)?;
    if element_ms.is_none() {
        if let Some(nodal_ms) = &plan.material.ms_field {
            if nodal_ms.len() != weights.len() {
                return Err(run_error("Γ response nodal Ms does not match the FEM mesh"));
            }
            for (weight, ms) in weights.iter_mut().zip(nodal_ms) {
                *weight *= ms;
            }
        } else {
            for weight in &mut weights {
                *weight *= plan.material.saturation_magnetisation;
            }
        }
    }
    Ok(weights)
}

fn fem_lumped_weights(
    mesh: &fullmag_ir::MeshIR,
    element_ms: Option<&[f64]>,
    nonmagnetic: &BTreeSet<u32>,
) -> Result<Vec<f64>, RunError> {
    let mut weights = vec![0.0; mesh.nodes.len()];
    let elements = mesh
        .require_tet4_elements()
        .map_err(|error| run_error(format!("Γ response requires P1 tetrahedra: {error}")))?;
    if element_ms.is_some_and(|ms| ms.len() != elements.len()) {
        return Err(run_error(
            "Γ response element Ms does not match the FEM mesh",
        ));
    }
    for (element_index, element) in elements.iter().enumerate() {
        let marker = mesh.element_markers[element_index];
        if marker == 0 || nonmagnetic.contains(&marker) {
            continue;
        }
        let [a, b, c, d] = element.map(|node| mesh.nodes[node as usize]);
        let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let ad = [d[0] - a[0], d[1] - a[1], d[2] - a[2]];
        let volume = (ab[0] * (ac[1] * ad[2] - ac[2] * ad[1])
            - ab[1] * (ac[0] * ad[2] - ac[2] * ad[0])
            + ab[2] * (ac[0] * ad[1] - ac[1] * ad[0]))
            .abs()
            / 6.0;
        // For DG0 Ms the moment is integrated on each element before nodal accumulation.
        let lumped = volume / 4.0 * element_ms.map_or(1.0, |ms| ms[element_index]);
        for node in element {
            weights[*node as usize] += lumped;
        }
    }
    Ok(weights)
}

fn fdm_moment_weights(plan: &fullmag_ir::FdmPlanIR) -> Vec<f64> {
    plan.initial_magnetization
        .iter()
        .enumerate()
        .map(|(index, _)| {
            if plan.active_mask.as_ref().is_some_and(|mask| !mask[index]) {
                0.0
            } else {
                plan.material
                    .ms_field
                    .as_ref()
                    .map_or(plan.material.saturation_magnetisation, |field| field[index])
            }
        })
        .collect()
}

fn run_error(message: impl Into<String>) -> RunError {
    RunError {
        message: message.into(),
    }
}

fn validate_uniform_trace(time_s: &[f64], response: &[f64], source: &[f64]) -> Result<(), String> {
    if time_s.len() < 4 || time_s.len() != response.len() || response.len() != source.len() {
        return Err("time, response, and source traces must have the same length >= 4".into());
    }
    if response
        .iter()
        .chain(source)
        .any(|value| !value.is_finite())
    {
        return Err("response and source samples must be finite".into());
    }
    let dt = time_s[1] - time_s[0];
    if !dt.is_finite() || dt <= 0.0 {
        return Err("time samples must be finite and strictly increasing".into());
    }
    let tolerance = dt.abs() * 1e-9 + f64::EPSILON;
    if time_s.windows(2).any(|pair| {
        !pair[0].is_finite() || !pair[1].is_finite() || ((pair[1] - pair[0]) - dt).abs() > tolerance
    }) {
        return Err("FFT input requires a uniformly sampled time axis".into());
    }
    Ok(())
}

fn detrend_linear(time_s: &[f64], values: &[f64]) -> Vec<f64> {
    let n = values.len() as f64;
    let mean_t = time_s.iter().sum::<f64>() / n;
    let mean_y = values.iter().sum::<f64>() / n;
    let variance_t = time_s
        .iter()
        .map(|time| (time - mean_t).powi(2))
        .sum::<f64>();
    let slope = if variance_t > 0.0 {
        time_s
            .iter()
            .zip(values)
            .map(|(time, value)| (time - mean_t) * (value - mean_y))
            .sum::<f64>()
            / variance_t
    } else {
        0.0
    };
    time_s
        .iter()
        .zip(values)
        .map(|(time, value)| value - (mean_y + slope * (time - mean_t)))
        .collect()
}

fn condition_trace(time_s: &[f64], values: &[f64], detrend: &str) -> Result<Vec<f64>, String> {
    match detrend {
        "none" => Ok(values.to_vec()),
        "mean" => {
            let mean = values.iter().sum::<f64>() / values.len() as f64;
            Ok(values.iter().map(|value| value - mean).collect())
        }
        "linear" => Ok(detrend_linear(time_s, values)),
        value => Err(format!(
            "unsupported detrend policy '{value}'; expected none, mean, or linear"
        )),
    }
}

fn hann_window(length: usize) -> Vec<f64> {
    let denominator = (length - 1) as f64;
    (0..length)
        .map(|index| 0.5 * (1.0 - (2.0 * std::f64::consts::PI * index as f64 / denominator).cos()))
        .collect()
}

fn apply_window(values: &[f64], window: &[f64]) -> Vec<f64> {
    values
        .iter()
        .zip(window)
        .map(|(value, window)| value * window)
        .collect()
}

fn one_sided_factor(index: usize, length: usize) -> f64 {
    if index == 0 || (length % 2 == 0 && index == length / 2) {
        1.0
    } else {
        2.0
    }
}

fn one_sided_fft(values: &[f64]) -> Vec<Complex64> {
    let mut buffer = values
        .iter()
        .map(|value| Complex64::new(*value, 0.0))
        .collect::<Vec<_>>();
    FftPlanner::<f64>::new()
        .plan_fft_forward(buffer.len())
        .process(&mut buffer);
    buffer.truncate(values.len() / 2 + 1);
    buffer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weighted_average_uses_magnetic_moment_weights() {
        let value =
            moment_weighted_component(&[[1.0, 0.0, 0.0], [3.0, 0.0, 0.0]], &[1.0, 3.0], 0).unwrap();
        assert_eq!(value, 2.5);
    }

    #[test]
    fn p1_lumped_volume_excludes_air_elements() {
        let mut mesh = fullmag_ir::MeshIR {
            quadratic_geometry: None,
            mesh_name: "two-tetra".into(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [0.0, 0.0, 2.0],
            ],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [0, 1, 2, 4]]),
            element_markers: vec![1, 0],
            facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![]),
            boundary_markers: vec![],
            periodic_boundary_pairs: vec![],
            periodic_node_pairs: vec![],
            per_domain_quality: std::collections::HashMap::new(),
        };
        let weights = fem_lumped_weights(&mesh, None, &BTreeSet::new()).unwrap();
        for weight in &weights[..4] {
            assert!((*weight - 1.0 / 24.0).abs() < 1e-15);
        }
        assert_eq!(weights[4], 0.0);
        mesh.element_markers[1] = 2;
        assert_eq!(
            fem_lumped_weights(&mesh, None, &BTreeSet::from([2])).unwrap(),
            weights
        );
        let weights = fem_lumped_weights(&mesh, Some(&[2.0, 4.0]), &BTreeSet::new()).unwrap();
        let expected = [5.0 / 12.0, 5.0 / 12.0, 5.0 / 12.0, 1.0 / 12.0, 1.0 / 3.0];
        for (weight, expected) in weights.iter().zip(expected) {
            assert!((*weight - expected).abs() < 1e-15);
        }
        mesh.cells.types[1] = fullmag_ir::FemCellTypeIR::Pyramid5;
        mesh.cells.nodes.truncate(4);
        mesh.cells.nodes.extend([0, 1, 3, 2, 4]);
        mesh.cells.offsets[2] = 9;
        let error = fem_lumped_weights(&mesh, None, &BTreeSet::new()).unwrap_err();
        assert!(error.message.contains("Γ response requires P1 tetrahedra"));
    }

    #[test]
    fn gamma_table_clock_coalesces_two_native_cadences_and_preserves_run_end() {
        use crate::time_events::{
            build_native_fem_stage_event_schedule, native_fem_physical_event_dt,
        };
        use fullmag_ir::{OutputIR, TimeStageContextIR};

        let period: f64 = 1e-13;
        let coarse: f64 = 3e-13;
        let end = (6.0 * period).next_up();
        assert_ne!(3.0 * period, coarse);
        let outputs = [period, coarse].map(|every_seconds| OutputIR::Scalar {
            name: "my".into(),
            every_seconds,
        });
        let times = build_native_fem_stage_event_schedule(
            &[], &[], &TimeStageContextIR::default(), end, &outputs, true,
        )
        .unwrap()
        .times_s;
        assert_eq!(times.len(), 7);
        assert_eq!(times[0], 0.0);
        assert_eq!(times[6], end);

        let mut current = 0.0;
        let mut steps = Vec::new();
        for &event in &times[1..] {
            let dt = native_fem_physical_event_dt(
                current, period, &times, Some((1e-16, 2.0 * period)),
            )
            .expect("each canonical event can be reached with an ordinary adaptive step");
            current += dt;
            assert_eq!(current, event);
            steps.push(StepStats {
                time: current,
                ..Default::default()
            });
        }
        let rows = gamma_table_rows(&steps, 0.0, end, period).unwrap();
        let observed_times: Vec<_> = rows.iter().map(|row| row.time).collect();
        assert_eq!(observed_times, times[1..6]);
        let dt = native_fem_physical_event_dt(times[5], period, &times, Some((1e-16, period)))
            .expect("roundoff at the Run end respects dt_max");
        assert!(dt <= period && crate::time_events::same_physical_time(times[5] + dt, end));
    }

    #[test]
    fn gamma_fft_finds_known_frequency_and_masks_zero_source_bins() {
        let n = 256;
        let dt = 1e-12;
        let bin = 13;
        let frequency = bin as f64 / (n as f64 * dt);
        let time = (0..n).map(|index| index as f64 * dt).collect::<Vec<_>>();
        let source = time
            .iter()
            .map(|time| (2.0 * std::f64::consts::PI * frequency * time).sin())
            .collect::<Vec<_>>();
        let response = source
            .iter()
            .map(|value| 2.0 * value + 0.01)
            .collect::<Vec<_>>();
        let artifact = build_gamma_response(&time, &response, &source, 1e-6).unwrap();
        assert!((artifact.peaks[0].frequency_hz - frequency).abs() < 1e-6 * frequency);
        assert!((artifact.susceptibility_abs[bin].unwrap() - 2.0).abs() < 1e-10);
        assert!(artifact.susceptibility_abs.iter().any(Option::is_none));
        let detrended = detrend_linear(&time, &response);
        let windowed = apply_window(&detrended, &artifact.window_values);
        let expected_power =
            windowed.iter().map(|value| value * value).sum::<f64>() / artifact.window_power_sum;
        assert!((artifact.response_psd.iter().sum::<f64>() - expected_power).abs() < 1e-12);
        assert_eq!(
            artifact.normalization,
            "one_sided_abs_fft_squared_over_N_sum_window_squared"
        );
    }

    #[test]
    fn gamma_structure_factor_sums_both_transverse_psds() {
        let n = 128;
        let time = (0..n).map(|index| index as f64 * 1e-12).collect::<Vec<_>>();
        let source = time
            .iter()
            .map(|time| (2.0 * std::f64::consts::PI * 8.0e9 * time).sin())
            .collect::<Vec<_>>();
        let primary = source.clone();
        let secondary = source.iter().map(|value| 2.0 * value).collect::<Vec<_>>();
        let artifact = build_gamma_transverse_response_with_detrend(
            &time, &primary, &secondary, &source, 1e-6, "none",
        )
        .unwrap();
        for index in 0..artifact.response_psd.len() {
            let expected =
                artifact.primary_response_psd[index] + artifact.secondary_response_psd[index];
            assert!(
                (artifact.response_psd[index] - expected).abs() <= expected.abs() * 1e-14 + 1e-30
            );
        }
    }

    #[test]
    fn detrend_policy_is_explicit_and_fail_closed() {
        let time = [0.0, 1.0, 2.0, 3.0];
        let values = [3.0, 4.0, 5.0, 6.0];
        assert_eq!(condition_trace(&time, &values, "none").unwrap(), values);
        assert!(
            condition_trace(&time, &values, "mean")
                .unwrap()
                .iter()
                .sum::<f64>()
                .abs()
                < 1e-15
        );
        assert!(condition_trace(&time, &values, "linear")
            .unwrap()
            .iter()
            .all(|value| value.abs() < 1e-15));
        assert!(condition_trace(&time, &values, "mystery").is_err());
    }

    #[test]
    fn gamma_source_trace_respects_vector_drive_directions_for_circular_and_opposing_drives() {
        use fullmag_ir::{
            DriveActivationIR, FieldDriveKindIR, FieldSpatialProfileIR, FieldTargetIR,
            FieldTimeOriginIR, RegionalFieldDriveIR, TimeDependenceIR, TimeStageContextIR,
        };
        let make_drive = |name: &str, direction: [f64; 3], phase_rad: f64| RegionalFieldDriveIR {
            id: name.to_string(),
            name: name.to_string(),
            kind: FieldDriveKindIR::Regional,
            enabled: true,
            target: FieldTargetIR::Global {},
            amplitude_b_t: crate::MU0,
            direction,
            spatial_profile: FieldSpatialProfileIR::Uniform {},
            waveform: TimeDependenceIR::Sinusoidal {
                frequency_hz: 1.0e9,
                phase_rad,
                offset: 0.0,
            },
            time_origin: FieldTimeOriginIR::Absolute,
            activation: DriveActivationIR::AllTimeEvolution {},
            migration: None,
        };
        let time = [0.0, 1.25e-10, 2.5e-10, 3.75e-10];
        let stage = TimeStageContextIR::default();
        // Orthogonal circular drive (y + z): observing my (component=1) must see only the y drive!
        let dy = make_drive("y", [0.0, 1.0, 0.0], 0.0);
        let dz = make_drive("z", [0.0, 0.0, 1.0], std::f64::consts::FRAC_PI_2);
        let trace_y = build_gamma_projected_source_trace(&time, &[&dy, &dz], &stage, 1).unwrap();
        let expected_y: Vec<f64> = time
            .iter()
            .map(|&t| (2.0 * std::f64::consts::PI * 1.0e9 * t).sin())
            .collect();
        for (got, exp) in trace_y.iter().zip(expected_y.iter()) {
            assert!((got - exp).abs() < 1e-12, "got={got}, exp={exp}");
        }
        // Opposing drives along +y and -y must cancel to zero (not double!).
        let d_neg_y = make_drive("neg_y", [0.0, -1.0, 0.0], 0.0);
        let cancelled =
            build_gamma_projected_source_trace(&time, &[&dy, &d_neg_y], &stage, 1).unwrap();
        assert!(cancelled.iter().all(|v| v.abs() < 1e-12));
    }
}
