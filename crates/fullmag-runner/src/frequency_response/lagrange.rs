//! Single-frequency linearized LLG in the same tangent space as Newton.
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
        || !matches!(plan.frequencies_hz.values_hz.as_slice(), [f] if f.is_finite() && *f > 0.)
    {
        return Some("Lagrange P2 requires one positive frequency and a nonzero uniform zero-phase RF drive");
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
    on_step: Option<&mut dyn FnMut(crate::types::StepUpdate) -> crate::types::StepAction>,
) -> Result<crate::types::ExecutedRun, RunError> {
    use crate::native_fem::lagrange_p2::{self, Problem};
    use crate::types::{ExecutedRun, ExecutionProvenance, RunResult, RunStatus, StepStats};
    let policy = plan.solver_policy.as_ref().ok_or_else(|| RunError { message: "Missing Lagrange P2 solver policy".into() })?;
    let hz = plan.frequencies_hz.values_hz[0];
    let drive = plan.excitation.field_au_per_m;
    let norm = super::dot3(drive, drive).sqrt();
    let _reservation = super::preflight_frequency_response_artifact_resources(plan, Default::default())?;
    #[cfg(feature = "fem-native")]
    {
        let input = super::frequency_response_input_preflight_diagnostics(plan)
            .ok_or_else(|| RunError { message: "Invalid Lagrange P2 magnetic support".into() })?;
        super::write_frequency_response_input_preflight_artifact(dir, &input)
            .map_err(|e| RunError { message: format!("Lagrange RF preflight: {e}") })?;
    }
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
    super::lagrange_artifacts::write(plan, identity, dir, &solution)?;
    #[cfg(feature = "fem-native")]
    if let Some(notify) = on_step {
        let d = &solution.stats;
        notify(super::native_frequency_response_progress_update(context.generation_id(),
            super::NativeFrequencyDomainProgress {
                frequency_index: 0, completed_frequency_count: 1, total_frequency_count: 1,
                frequency_hz: hz, iteration_count: d.refinements as u64,
                residual_l2_norm: d.rf_residual*d.rf_rhs_norm, relative_residual_l2_norm: d.rf_residual,
                converged: true,
            }, Some((hz,hz)), norm, true, false, false));
    }
    #[cfg(not(feature = "fem-native"))]
    let _ = (context, on_step);
    Ok(ExecutedRun {
        result: RunResult {
            status: RunStatus::Completed,
            steps: vec![StepStats { step: 1, max_h_eff: norm, ..Default::default() }],
            final_magnetization: solution.m,
            completion: Some(crate::relaxation::resolve_stage_completion(
                RunStatus::Completed, None, Default::default(),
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
