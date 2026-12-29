//! Artificial oscillator used only by runner lifecycle tests.
//!
//! It exercises progress, cancellation, identity and artifact publication
//! without a native FEM build. Its matrices are scaled identities, so its
//! numbers have no physical meaning and must never be reachable from a study.

use super::{
    frequency_response_progress_percent, frequency_response_range_hz,
    insert_frequency_response_demag_progress_scalars,
};
use crate::eigen::{
    solve_and_write_field_driven_response_sweep_bundle_with_interrupt,
    solve_and_write_field_driven_response_sweep_bundle_with_interrupt_and_identity,
    FrequencyDomainArtifactIdentity,
};
use crate::types::{
    ExecutedRun, ExecutionProvenance, RunError, RunResult, RunStatus, StepAction, StepStats,
    StepUpdate,
};
use nalgebra::{DMatrix, DVector};
use num_complex::Complex64;
use std::cell::Cell;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(false) };
}

/// Routes `solver_method=dense_reference` on this thread to the oscillator
/// until the guard is dropped.
pub(crate) struct LifecycleTestOscillatorGuard {
    previous: bool,
}

impl LifecycleTestOscillatorGuard {
    pub(crate) fn enable() -> Self {
        Self {
            previous: ENABLED.with(|enabled| enabled.replace(true)),
        }
    }
}

impl Drop for LifecycleTestOscillatorGuard {
    fn drop(&mut self) {
        ENABLED.with(|enabled| enabled.set(self.previous));
    }
}

/// Carries the calling thread's opt-in to the worker thread that runs `work`.
pub(crate) fn inherit_on_worker<T>(
    work: impl FnOnce() -> T + Send,
) -> impl FnOnce() -> T + Send {
    let enabled = ENABLED.with(Cell::get);
    move || {
        let _guard = enabled.then(LifecycleTestOscillatorGuard::enable);
        work()
    }
}

pub(super) fn selected(plan: &fullmag_ir::FemFrequencyResponsePlanIR) -> bool {
    ENABLED.with(Cell::get)
        && plan.solver_policy.as_ref().and_then(|policy| policy.method)
            == Some(fullmag_ir::FrequencyResponseSolverMethodIR::DenseReference)
}

pub(super) fn execute(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    artifact_identity: Option<&FrequencyDomainArtifactIdentity>,
    output_dir: &Path,
    interrupt_requested: Option<&AtomicBool>,
    mut on_step: Option<&mut dyn FnMut(StepUpdate) -> StepAction>,
    fem_mesh_generation_id: Option<String>,
) -> Result<ExecutedRun, RunError> {
    let dimension = plan.equilibrium_magnetization.len().max(1);
    let stiffness_scale = validation_stiffness_scale(plan);
    let damping_scale = plan
        .material
        .damping
        .is_finite()
        .then_some(plan.material.damping.abs().max(1.0e-6))
        .unwrap_or(1.0e-3);
    let template = crate::eigen::BlockRealHarmonicTemplate {
        stiffness: DMatrix::identity(dimension, dimension) * stiffness_scale,
        mass: DMatrix::identity(dimension, dimension),
        damping: Some(DMatrix::identity(dimension, dimension) * damping_scale),
    };
    let drive_norm = plan
        .excitation
        .field_au_per_m
        .iter()
        .map(|component| component * component)
        .sum::<f64>()
        .sqrt();
    if !drive_norm.is_finite() || drive_norm <= 0.0 {
        return Err(RunError {
            message: "FEM frequency response excitation field must be finite and non-zero"
                .to_string(),
        });
    }
    let excitation_phase = Complex64::new(
        plan.excitation.phase_rad.cos(),
        plan.excitation.phase_rad.sin(),
    );
    let field_excitation = DVector::from_element(dimension, excitation_phase * drive_norm);
    let frequencies_rad_per_s = plan
        .frequencies_hz
        .values_hz
        .iter()
        .map(|frequency_hz| frequency_hz * 2.0 * std::f64::consts::PI)
        .collect::<Vec<_>>();

    let mut stop_requested = false;
    let should_interrupt = |completed_points: usize| {
        if completed_points > 0 {
            if let Some(on_step) = on_step.as_deref_mut() {
                let completed_frequency_count = completed_points as u64;
                let action = on_step(dense_frequency_response_progress_update(
                    fem_mesh_generation_id.clone(),
                    completed_frequency_count,
                    plan.frequencies_hz.values_hz.len() as u64,
                    plan.frequencies_hz.values_hz[completed_points - 1],
                    frequency_response_range_hz(&plan.frequencies_hz.values_hz),
                    drive_norm,
                    plan.enable_demag,
                ));
                if action != StepAction::Continue {
                    stop_requested = true;
                }
            }
        }
        interrupt_requested.is_some_and(|flag| flag.load(Ordering::Relaxed)) || stop_requested
    };
    let artifact = match artifact_identity {
        Some(identity) => {
            solve_and_write_field_driven_response_sweep_bundle_with_interrupt_and_identity(
                output_dir,
                identity,
                &template,
                &frequencies_rad_per_s,
                &field_excitation,
                should_interrupt,
                "runner.dense_block_real_validation",
                "dense_block_real_lu",
                "gilbert_linear_validation",
                "fem_frequency_response_validation",
            )
        }
        None => solve_and_write_field_driven_response_sweep_bundle_with_interrupt(
            output_dir,
            &template,
            &frequencies_rad_per_s,
            &field_excitation,
            should_interrupt,
            "runner.dense_block_real_validation",
            "dense_block_real_lu",
            "gilbert_linear_validation",
            "fem_frequency_response_validation",
        ),
    }
    .map_err(|message| RunError { message })?;
    let interrupted = artifact.points.len() < plan.frequencies_hz.values_hz.len();

    Ok(ExecutedRun {
        result: RunResult {
            status: if interrupted {
                RunStatus::Cancelled
            } else {
                RunStatus::Completed
            },
            steps: vec![StepStats {
                step: artifact.points.len() as u64,
                time: 0.0,
                dt: 0.0,
                max_h_eff: drive_norm,
                ..StepStats::default()
            }],
            final_magnetization: plan.equilibrium_magnetization.clone(),
            completion: Some(crate::relaxation::resolve_stage_completion(
                if interrupted {
                    RunStatus::Cancelled
                } else {
                    RunStatus::Completed
                },
                None,
                crate::relaxation::RelaxationCompletionMetrics::default(),
            )),
        },
        initial_magnetization: plan.equilibrium_magnetization.clone(),
        field_snapshots: Vec::new(),
        field_snapshot_count: 0,
        auxiliary_artifacts: Vec::new(),
        provenance: ExecutionProvenance {
            execution_engine: "runner.dense_block_real_validation".to_string(),
            precision: "double".to_string(),
            demag_operator_kind: plan
                .enable_demag
                .then(|| "frequency_domain_validation_demag_contract".to_string()),
            ..ExecutionProvenance::default()
        },
    })
}

fn dense_frequency_response_progress_update(
    fem_mesh_generation_id: Option<String>,
    completed_frequency_count: u64,
    total_frequency_count: u64,
    frequency_hz: f64,
    frequency_range_hz: Option<(f64, f64)>,
    drive_norm: f64,
    demag_enabled: bool,
) -> StepUpdate {
    let mut progress_scalars = std::collections::HashMap::new();
    progress_scalars.insert(
        "completed_frequency_count".to_string(),
        completed_frequency_count as f64,
    );
    progress_scalars.insert(
        "total_frequency_count".to_string(),
        total_frequency_count as f64,
    );
    progress_scalars.insert("frequency_hz".to_string(), frequency_hz);
    if let Some((min_hz, max_hz)) = frequency_range_hz {
        progress_scalars.insert("frequency_min_hz".to_string(), min_hz);
        progress_scalars.insert("frequency_max_hz".to_string(), max_hz);
    }
    progress_scalars.insert(
        "percent".to_string(),
        frequency_response_progress_percent(completed_frequency_count, total_frequency_count),
    );
    progress_scalars.insert("phase_solving_frequency_point".to_string(), 1.0);
    insert_frequency_response_demag_progress_scalars(
        &mut progress_scalars,
        demag_enabled,
        false,
        false,
    );
    let mut per_object_scalars = std::collections::HashMap::new();
    per_object_scalars.insert(
        "fem_frequency_response_progress".to_string(),
        progress_scalars,
    );

    StepUpdate {
        coupled_checkpoint: None,
        stats: StepStats {
            step: completed_frequency_count,
            time: 0.0,
            dt: 0.0,
            max_h_eff: drive_norm,
            per_object_scalars,
            ..StepStats::default()
        },
        grid: [0, 0, 0],
        fem_mesh_generation_id,
        magnetization: None,
        preview_field: None,
        cached_preview_fields: None,
        hysteresis_field_m_t: None,
        hysteresis_point_index: None,
        hysteresis_settle_step_index: None,
        hysteresis_settle_step_kind: None,
        hysteresis_settle_step_method: None,
        scalar_row_due: true,
        terminal_field_snapshot: false,
        finished: false,
        magnetization_carrier: None,
    }
}

fn validation_stiffness_scale(plan: &fullmag_ir::FemFrequencyResponsePlanIR) -> f64 {
    let mut scale = 1.0;
    if plan.enable_exchange {
        scale += 1.0;
    }
    if plan.enable_demag {
        scale += 0.5;
    }
    if plan.external_field.is_some() {
        scale += 0.25;
    }
    if plan.interfacial_dmi.is_some() || plan.bulk_dmi.is_some() {
        scale += 0.25;
    }
    scale
}
