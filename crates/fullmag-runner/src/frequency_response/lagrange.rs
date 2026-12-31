//! Driven LLG sweep in the same tangent space as Newton.
#[cfg(feature = "fem-native")]
use crate::types::RunError;
use fullmag_ir::{FemFrequencyResponsePlanIR as Plan, FrequencyResponseSolverMethodIR};

pub(super) fn requested(plan: &Plan) -> bool {
    plan.solver_policy.as_ref().and_then(|p| p.method) == Some(FrequencyResponseSolverMethodIR::LagrangeDirectFp32)
}

pub(super) fn rejection(plan: &Plan) -> Option<&'static str> {
    if !plan.is_lagrange_consistent() || !plan.supports_accepted_equilibrium()
        || plan.requested_device != fullmag_ir::ExecutionDevice::Cpu || !cfg!(feature = "fem-native")
        || plan.dg0_material.is_some() || plan.equilibrium_provenance.is_some()
        || plan.domain_mesh_mode != fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir
    {
        return Some("Lagrange P2 RF requires native CPU FP64, uniform material, shared air and a tangent Newton predecessor");
    }
    if !plan.enable_demag || !plan.operator.include_demag || !plan.demag_realization.is_some_and(|d| d.is_poisson())
        || !plan.enable_exchange || plan.operator.kind != fullmag_ir::EigenOperatorIR::LinearizedLlg
        || !matches!(plan.damping_policy, fullmag_ir::EigenDampingPolicyIR::Include)
        || plan.external_field.is_none_or(|h| h.iter().any(|v| !v.is_finite()))
        || plan.mechanical_damping_policy.is_some() || plan.equilibrium_mechanics.is_some()
    {
        return Some("Lagrange P2 requires damped linearized LLG, exchange, static field and Poisson");
    }
    let h = plan.excitation.field_au_per_m;
    if plan.excitation.phase_rad != 0. || !h.iter().all(|v| v.is_finite()) || h == [0.;3]
        || plan.frequencies_hz.values_hz.is_empty()
        || plan.frequencies_hz.values_hz.iter().any(|f| !f.is_finite() || *f <= 0.)
    {
        return Some("Lagrange P2 requires positive finite frequencies and a nonzero uniform zero-phase RF drive");
    }
    if let Some(reason) = plan.solver_policy.as_ref().and_then(|p| p.validate_preconditioner_workspace().err()) {
        return Some(reason);
    }
    super::open_p2::rejection(plan)
}

#[cfg(feature = "fem-native")]
pub(super) fn execute(
    plan: &Plan,
    context: &crate::types::FemStageExecutionContext,
    identity: Option<&crate::eigen::FrequencyDomainArtifactIdentity>,
    dir: &std::path::Path,
    interrupt: Option<&std::sync::atomic::AtomicBool>,
    mut on_step: Option<&mut dyn FnMut(crate::types::StepUpdate) -> crate::types::StepAction>,
) -> Result<crate::types::ExecutedRun, RunError> {
    use crate::native_fem::lagrange_p2::{self, Problem};
    use crate::types::{ExecutedRun, ExecutionProvenance, RunResult, RunStatus, StepStats};
    let policy = plan.solver_policy.as_ref().ok_or_else(|| RunError { message: "Missing Lagrange P2 solver policy".into() })?;
    let frequencies = &plan.frequencies_hz.values_hz;
    let drive = plan.excitation.field_au_per_m;
    let norm = super::dot3(drive, drive).sqrt();
    let _reservation = super::preflight_frequency_response_artifact_resources(plan, Default::default())?;
    let input = super::frequency_response_input_preflight_diagnostics(plan)
        .ok_or_else(|| RunError { message: "Invalid Lagrange P2 magnetic support".into() })?;
    let mut sweep = super::lagrange_artifacts::Sweep::new(plan, identity, dir)?;
    super::write_frequency_response_input_preflight_artifact(dir, &input)
        .map_err(|e| RunError { message: format!("Lagrange RF preflight: {e}") })?;
    let range = super::frequency_response_range_hz(frequencies);
    let interrupted = || interrupt.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire));
    let mut current = frequencies[0];
    let mut completed = 0;
    let mut status = RunStatus::Completed;
    for (index, &hz) in frequencies.iter().enumerate() {
        current = hz;
        if interrupted() {
            status = RunStatus::Cancelled;
            break;
        }
        // Each solve rechecks the signed Newton endpoint. Do not retain factors
        // or use the driven solution as a seed for the next frequency.
        let point = (|| {
            let solution = lagrange_p2::solve(Problem {
                mesh: &plan.mesh, material: &plan.material, state: &plan.equilibrium_magnetization,
                bias: plan.external_field, gamma: plan.gyromagnetic_ratio,
                demag: plan.demag_realization, air: plan.air_box_config.as_ref(),
                poisson_rtol: plan.demag_solver_policy.as_ref().map(|p| p.rtol),
                drive, hz, tol: 0.003, max_steps: 0, rf_rtol: policy.rtol.unwrap_or(1e-9),
                refinements: policy.max_iterations.unwrap_or(10),
                budget: policy.preconditioner_workspace_bytes.unwrap_or(
                    fullmag_ir::FrequencyResponseSolverPolicyIR::DEFAULT_PRECONDITIONER_WORKSPACE_BYTES),
            }, interrupt, &mut |_| false)?;
            if solution.m != plan.equilibrium_magnetization {
                return Err(RunError { message: "RF changed the bound Lagrange equilibrium".into() });
            }
            sweep.write_point(plan, dir, index, &solution)?;
            Ok(solution.stats)
        })();
        let d = match point {
            Ok(stats) => stats,
            Err(_) if interrupted() => {
                status = RunStatus::Cancelled;
                break;
            }
            Err(err) => {
                let progress = record_incomplete(dir, frequencies, completed, hz, "failed");
                let detail = progress.err().map(|e| format!("; progress: {e}")).unwrap_or_default();
                return Err(RunError { message: format!(
                    "Lagrange P2 RF point {index} ({hz} Hz): {}{detail}", err.message,
                ) });
            }
        };
        completed += 1;
        if let Some(notify) = on_step.as_mut() {
            let action = notify(super::native_frequency_response_progress_update(
                context.generation_id(), super::NativeFrequencyDomainProgress {
                    frequency_index: index as u64, completed_frequency_count: completed,
                    total_frequency_count: frequencies.len() as u64,
                    frequency_hz: hz, iteration_count: d.refinements as u64,
                    residual_l2_norm: d.rf_residual*d.rf_rhs_norm, relative_residual_l2_norm: d.rf_residual,
                    converged: true,
                }, range, norm, true, false, false,
            ));
            if action != crate::types::StepAction::Continue {
                status = RunStatus::Cancelled;
                break;
            }
        }
    }
    if interrupted() || status == RunStatus::Cancelled {
        status = RunStatus::Cancelled;
        record_incomplete(dir, frequencies, completed, current, "interrupted")
            .map_err(|e| RunError { message: format!("Lagrange P2 RF interrupted progress: {e}") })?;
    } else if let Err(err) = sweep.finish(dir) {
        record_incomplete(dir, frequencies, completed, current, "failed")
            .map_err(|e| RunError { message: format!("{}; progress: {e}", err.message) })?;
        return Err(err);
    }
    Ok(ExecutedRun {
        result: RunResult {
            status,
            steps: vec![StepStats { step: completed, max_h_eff: norm, ..Default::default() }],
            final_magnetization: plan.equilibrium_magnetization.clone(),
            completion: Some(crate::relaxation::resolve_stage_completion(
                status, None, Default::default(),
            )),
        },
        initial_magnetization: plan.equilibrium_magnetization.clone(),
        field_snapshots: Vec::new(), field_snapshot_count: 0, auxiliary_artifacts: Vec::new(),
        provenance: ExecutionProvenance {
            execution_engine: "native_fem.frequency_domain.production_cpu".into(),
            precision: "double".into(), uses_cuda_kernels: Some(false),
            resolved_linear_solver: Some("lagrange_direct_fp32".into()), ..Default::default()
        },
    })
}

#[cfg(feature = "fem-native")]
fn record_incomplete(
    dir: &std::path::Path,
    frequencies: &[f64],
    completed: u64,
    current: f64,
    status: &str,
) -> std::io::Result<()> {
    super::write_frequency_response_progress_artifact(
        dir, status, status, frequencies.len(), completed, completed, Some(current),
        super::frequency_response_range_hz(frequencies), None, None,
        super::FrequencyResponseProgressMetadata {
            solver_method: Some("lagrange_direct_fp32"), solver_preconditioner: None,
        },
    )
}
