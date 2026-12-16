//! Bind the FDM Bloch operator to the same immutable output protocol as FEM modes.

use super::*;

pub(crate) fn bdmm_generation_budget(eigen: &fullmag_ir::FdmEigenPlanIR) -> Result<u64> {
    eigen.validate_bdmm().map_err(anyhow::Error::msg)?;
    let samples = eigen
        .k_sampling
        .as_ref()
        .map_or(1, KSamplingIR::sample_count_hint) as u64;
    let modes = samples * u64::from(eigen.count);
    let vectors = modes * eigen.fdm_base.initial_magnetization.len() as u64;
    if vectors > 1_048_576 {
        bail!("BDMM exceeds the path budget, reduce mode count or split the wavevector path");
    }
    // Both spectrum aliases, first-sample compatibility view, path and CSV
    // indexes, the Fourier projections and three complex numbers per cell.
    let bytes = (2 << 20) + modes * 4096 + vectors * 1024;
    Ok(bytes)
}

pub(crate) fn prepare_bdmm(
    store: &SessionStore,
    accepted: &AcceptedStudySnapshot,
    step: &AcceptedWorkerStep,
    study_step: &fullmag_authoring::StudyStep,
    case_id: &str,
    identity: FrequencyDomainArtifactIdentity,
) -> Result<PreparedModalExecution> {
    validate_declared_outputs(&study_step.outputs)?;
    identity.validate()?;
    let request = &step.resolved_input.requested_execution;
    let lease = &step.claim.lease;
    let plan = &step.execution_plan;
    let eigen = plan
        .backend_plan
        .bdmm_eigen()
        .context("missing accepted BDMM plan")?;
    let fullmag_ir::EigenOperatorIR::Bdmm(basis) = eigen.operator.kind else {
        bail!("missing accepted Bloch basis");
    };
    if !matches!(
        &study_step.kind,
        StudyStepKind::Primitive {
            stage_kind: StudyPrimitiveStageKind::Eigenmodes
        }
    ) || !study_step.inputs.is_empty()
        || step.until_seconds.is_some()
        || step.resolved_input.frozen_stage_context.is_some()
        || !accepted.run.specification.seeds.is_empty()
        || !step.problem.problem_meta.seeds.is_empty()
        || !matches!(&step.problem.study, StudyIR::Eigenmodes { operator, .. } if operator.kind == eigen.operator.kind)
        || request.backend != "fdm"
        || request.device != "cpu"
        || request.precision != "double"
        || request.mode != "strict"
        || plan.common.execution_mode != ExecutionMode::Strict
        || plan.common.requested_backend != BackendTarget::Fdm
        || plan.common.resolved_backend != BackendTarget::Fdm
        || step.problem.backend_policy.execution_precision != ExecutionPrecision::Double
        || !matches!(lease.kind, fullmag_application::ResourceKind::Cpu)
        || lease.budget.gpu_memory_bytes != 0
        || std::env::var("FULLMAG_FDM_EXECUTION").is_ok_and(|value| value != "cpu")
    {
        bail!("accepted BDMM requires a standalone strict CPU FP64 FDM eigenmode stage and a matching lease");
    }
    let preparation = accepted.read_task_preparation_receipt(store, step.claim.task_id.as_str())?;
    if PreparationBinding::from_receipt(&preparation)? != step.resolved_input.preparation {
        bail!("BDMM worker preparation differs from the accepted input binding");
    }
    let estimated_generation_bytes = bdmm_generation_budget(eigen)?;
    let samples: Vec<_> = expand_k_sampling(eigen.k_sampling.as_ref())
        .map_err(anyhow::Error::msg)?
        .into_iter()
        .map(|sample| sample.k_vector)
        .collect();
    let estimated_saved_mode_fields = u64::from(eigen.count) * samples.len() as u64;
    let mut problem = step.problem.clone();
    bind_modal_producer(&mut problem, &identity)?;
    let resolved = fullmag_runner::resolve_planned_runtime_engine(&problem, plan)
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    if resolved.backend_family != "fdm_eigen"
        || resolved.accelerator != "cpu"
        || resolved.engine_id != "fdm_cpu_reference"
    {
        bail!("BDMM execution no longer matches the admitted CPU engine");
    }
    Ok(PreparedModalExecution {
        problem,
        plan: plan.clone(),
        input: ModalInput::Bdmm(basis),
        identity,
        hydration_provenance: None,
        task_id: step.claim.task_id.as_str().into(),
        attempt_id: step.claim.attempt_id.as_str().into(),
        ownership_epoch: step.claim.ownership_epoch.value(),
        case_id: case_id.into(),
        samples,
        requested_device: request.device.clone(),
        resolved_device: resolved.accelerator,
        estimated_generation_bytes,
        storage_bytes: lease.budget.storage_bytes,
        estimated_saved_mode_fields,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bdmm_publication_requires_its_exact_cpu_basis_and_envelopes() {
        let identity = FrequencyDomainArtifactIdentity::try_new(
            "session-bdmm",
            "run-bdmm",
            "stage-bdmm",
            "runtime:modal:attempt-bdmm:epoch-1",
        )
        .unwrap();
        let basis = fullmag_ir::BlochBasisIR {
            harmonics: Some(0),
            thickness_modes: None,
        };
        let manifest = json!({
            "session_id": identity.session_id, "run_id": identity.run_id,
            "stage_id": identity.stage_id, "runtime_id": identity.runtime_id,
            "stage_kind": "eigenmodes", "study_product": "modal_eigen", "scope_id": "scope:modal-eigen",
            "requested_execution": {"backend": "fdm", "device": "cpu", "operator": fullmag_ir::EigenOperatorIR::Bdmm(basis),
                                    "precision": "double", "execution_mode": "strict"},
            "resolved_execution": {"device": "cpu", "used_gpu": false}, "solver_model": "fdm_bdmm"
        });
        let path = json!({"samples": [{"sample_index": 0, "k_vector": [0.0,0.0,0.0],
                              "modes": [{"residual_relative_l2": 1e-14}]}]});
        let validate = |expected, envelopes| {
            validate_modal_members_for_plan(
                &identity,
                &[[0.0; 3]],
                Some("cpu"),
                expected,
                |name| envelopes || name != "eigen/bdmm/envelopes.c128",
                |name| {
                    Ok(serde_json::to_vec(&match name {
                        "frequency_domain/manifest.v1.json" => manifest.clone(),
                        "eigen/path.json" => path.clone(),
                        "eigen/diagnostics/solver.v1.json" => json!({}),
                        _ => bail!("unexpected control member"),
                    })?)
                },
            )
        };
        validate(Some(basis), true).unwrap();
        assert!(validate(None, true).is_err());
        assert!(validate(Some(fullmag_ir::BlochBasisIR::default()), true).is_err());
        assert!(validate(Some(basis), false).is_err());
    }
}
