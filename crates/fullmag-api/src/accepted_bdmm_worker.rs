//! Bind Bloch operators to their respective immutable publication contracts.

use super::*;

/// Estimate peak storage of the magnetic-only pencil before allocating any
/// dense matrices. Using all mesh nodes bounds the count after seam merging.
/// A split matrix is (4N)^2 real scalars. Reserve sixteen such matrices per
/// worker for assembly, split copies, native conversion and factorization,
/// plus four Cartesian complex vectors per retained mode across the path.
fn dense_fem_bdmm_bytes(
    nodes: u64,
    modes: u64,
    samples: u64,
    workers: u64,
) -> Option<u64> {
    let split_dof = nodes.checked_mul(4)?;
    let scratch = split_dof.checked_mul(split_dof)?
        .checked_mul(16 * 8)?.checked_mul(workers)?;
    let retained = samples.checked_mul(modes)?.checked_mul(nodes)?.checked_mul(4 * 3 * 16)?;
    scratch.checked_add(retained)
}

pub(super) fn check_fem_bdmm_memory(
    eigen: &FemEigenPlanIR,
    problem: &fullmag_ir::ProblemIR,
    sample_count: usize,
    lease_bytes: u64,
) -> Result<()> {
    if eigen.enable_demag || !matches!(eigen.operator.kind, fullmag_ir::EigenOperatorIR::Bdmm(_)) {
        return Ok(());
    }
    let policy = fullmag_ir::ParallelExecutionPolicyIR::from_runtime_metadata(
        &problem.problem_meta.runtime_metadata,
    ).map_err(anyhow::Error::msg)?;
    let samples = u64::try_from(sample_count)?;
    let workers = match policy.mode {
        fullmag_ir::ParallelExecutionModeIR::Serial => 1,
        fullmag_ir::ParallelExecutionModeIR::Adaptive =>
            samples.min(policy.max_workers.map(u64::from).unwrap_or(samples)),
    };
    let nodes = u64::try_from(eigen.mesh.nodes.len())?;
    let estimate = dense_fem_bdmm_bytes(nodes, u64::from(eigen.count), samples, workers)
        .context("FEM BDMM dense storage size overflow")?;
    if estimate > lease_bytes {
        bail!("magnetic-only FEM BDMM estimates {estimate} bytes for {nodes} nodes and {workers} concurrent solves, exceeding the {lease_bytes}-byte RAM lease. Reduce mesh size or concurrency, or increase reserved memory");
    }
    Ok(())
}

/// Reconstruct the FEM projection header from the accepted physical seams.
/// The FDM basis parameters have a different meaning and never enter this path.
pub(crate) fn fem_bdmm_header(eigen: &FemEigenPlanIR) -> Result<Option<Value>> {
    if !matches!(eigen.operator.kind, fullmag_ir::EigenOperatorIR::Bdmm(_)) {
        return Ok(None);
    }
    let lattice = fullmag_plan::fem_bdmm::lattice(eigen).map_err(anyhow::Error::msg)?;
    Ok(Some(serde_json::json!({
        "schema_version": "fem_bdmm.v1",
        "projection": "consistent_p1_envelope",
        "translations_m": lattice.translations_m,
        "reciprocal_rad_per_m": lattice.reciprocal_rad_per_m,
    })))
}

/// Check the lattice, signed orders and normalized Cartesian overlaps against
/// the accepted plan. The plane waves need not be mutually orthogonal on a
/// shaped magnetic submesh, so the bound applies to each harmonic separately.
pub(crate) fn validate_fem_bdmm_spectrum(
    payload: &Value,
    header: &Value,
    samples: &[[f64; 3]],
    spectrum: bool,
) -> Result<()> {
    let invalid = || anyhow::anyhow!("FEM BDMM spectrum differs from the accepted lattice or modal contract");
    let published_header = payload.get("bdmm").ok_or_else(invalid)?;
    if published_header["schema_version"] != "fem_bdmm.v1"
        || published_header["projection"] != "consistent_p1_envelope"
        || published_header.as_object().is_none_or(|object| object.len() != 4)
        || (spectrum && (payload["schema_version"] != "eigen_spectrum.v2"
            || payload["solver_id"] != "slepc_multi_shift_invert_production_cpu_dense"))
        || (!spectrum && (payload["schema_version"] != "2"
            || payload["solver_model"] != "slepc_multi_shift_invert_production_cpu_dense"))
    {
        return Err(invalid());
    }
    let vectors = |value: &Value| -> Result<Vec<[f64; 3]>> {
        serde_json::from_value(value.clone()).map_err(Into::into)
    };
    let close = |a: f64, b: f64| a.is_finite() && b.is_finite()
        && (a - b).abs() <= 1e-12 * a.abs().max(b.abs()).max(1e-30);
    for key in ["translations_m", "reciprocal_rad_per_m"] {
        let actual = vectors(&published_header[key])?;
        let expected = vectors(&header[key])?;
        if actual.len() != expected.len()
            || !actual.iter().flatten().zip(expected.iter().flatten()).all(|(&a, &b)| close(a, b))
        {
            return Err(invalid());
        }
    }
    let reciprocal = vectors(&header["reciprocal_rad_per_m"])?;
    if reciprocal.is_empty() || reciprocal.len() > 3 {
        return Err(invalid());
    }
    let mut orders = vec![([0_i32; 3], [0.0; 3])];
    for (axis, g) in reciprocal.iter().enumerate() {
        for sign in [-1, 1] {
            let mut n = [0; 3];
            n[axis] = sign;
            orders.push((n, g.map(|v| v * f64::from(sign))));
        }
    }
    let required_order_len = orders.len();
    let rank = reciprocal.len();
    let range = |axis: usize| -> std::ops::RangeInclusive<i32> {
        if axis < rank {
            -2..=2
        } else {
            0..=0
        }
    };
    for n0 in range(0) {
        for n1 in range(1) {
            for n2 in range(2) {
                let n = [n0, n1, n2];
                let l1 = n0.abs() + n1.abs() + n2.abs();
                if l1 <= 1 || l1 > 2 {
                    continue;
                }
                let mut g_vec = [0.0; 3];
                for (axis, &order) in n.iter().enumerate().take(rank) {
                    if order != 0 {
                        let basis = reciprocal[axis];
                        for comp in 0..3 {
                            g_vec[comp] += f64::from(order) * basis[comp];
                        }
                    }
                }
                orders.push((n, g_vec));
            }
        }
    }
    let full_order_len = orders.len();
    let published = payload["samples"].as_array().ok_or_else(invalid)?;
    if published.len() != samples.len() || published.is_empty() {
        return Err(invalid());
    }
    for (index, (sample, q)) in published.iter().zip(samples).enumerate() {
        let k: [f64; 3] = serde_json::from_value(sample["k_vector"].clone())?;
        if sample["sample_index"].as_u64() != u64::try_from(index).ok()
            || !k.iter().zip(q).all(|(&a, &b)| close(a, b))
        {
            return Err(invalid());
        }
        let modes = sample["modes"].as_array().ok_or_else(invalid)?;
        if modes.is_empty() {
            return Err(invalid());
        }
        let mut mode_ids = std::collections::BTreeSet::new();
        for mode in modes {
            if !mode["raw_mode_index"].as_u64().is_some_and(|id| mode_ids.insert(id)) {
                return Err(invalid());
            }
            let harmonics = mode["bloch_harmonics"].as_array().ok_or_else(invalid)?;
            if harmonics.len() != required_order_len && harmonics.len() != full_order_len {
                return Err(invalid());
            }
            for (harmonic, (n, g)) in harmonics.iter().zip(&orders[..harmonics.len()]) {
                let actual_n: [i32; 3] = serde_json::from_value(harmonic["orders"].clone())?;
                let actual_k: [f64; 3] = serde_json::from_value(harmonic["k_rad_per_m"].clone())?;
                let weights: [f64; 3] = serde_json::from_value(harmonic["weights_xyz"].clone())?;
                if actual_n != *n
                    || !(0..3).all(|a| {
                        // q and G may cancel to zero at a Brillouin-zone point.
                        (actual_k[a] - (q[a] + g[a])).abs()
                            <= 1e-12 * q[a].abs().max(g[a].abs()).max(1.0)
                    })
                    || !weights.iter().all(|v| v.is_finite() && *v >= 0.0)
                    || weights.iter().sum::<f64>() > 1.0 + 1e-8
                {
                    return Err(invalid());
                }
            }
        }
    }
    Ok(())
}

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
        fem_bdmm_header: None,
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
    fn fem_bdmm_dense_budget_accounts_for_worker_copies_retained_paths_and_overflow() {
        let serial = dense_fem_bdmm_bytes(2_000, 3, 5, 1).unwrap();
        assert_eq!(serial, 8_192_000_000 + 5_760_000);
        assert_eq!(dense_fem_bdmm_bytes(2_000, 3, 5, 2), Some(serial + 8_192_000_000));
        assert!(dense_fem_bdmm_bytes(1 << 32, 1, 1, 1).is_none());
        assert!(dense_fem_bdmm_bytes(4, 3, u64::MAX, 1).is_none());
    }

    #[test]
    fn fem_bdmm_validates_signed_orders_weights_and_exact_lattice() {
        let header = json!({
            "schema_version": "fem_bdmm.v1", "projection": "consistent_p1_envelope",
            "translations_m": [[2e-7, 0.0, 0.0]],
            "reciprocal_rad_per_m": [[std::f64::consts::TAU / 2e-7, 0.0, 0.0]]
        });
        let g = std::f64::consts::TAU / 2e-7;
        let q = [1e6, 0.0, 0.0];
        let sample = json!({"sample_index": 0, "k_vector": q, "modes": [{
            "raw_mode_index": 2, "bloch_harmonics": [
                {"orders": [0,0,0], "k_rad_per_m": q, "weights_xyz": [0.0,0.2,0.3]},
                {"orders": [-1,0,0], "k_rad_per_m": [q[0]-g,0.0,0.0], "weights_xyz": [0.0,0.1,0.0]},
                {"orders": [1,0,0], "k_rad_per_m": [q[0]+g,0.0,0.0], "weights_xyz": [0.0,0.1,0.0]}
            ]
        }]});
        let spectrum = json!({"schema_version": "eigen_spectrum.v2",
            "solver_id": "slepc_multi_shift_invert_production_cpu_dense",
            "bdmm": header, "samples": [sample]});
        validate_fem_bdmm_spectrum(&spectrum, &header, &[q], true).unwrap();
        let mut expanded = spectrum.clone();
        let expanded_harmonics = expanded["samples"][0]["modes"][0]["bloch_harmonics"]
            .as_array_mut()
            .unwrap();
        expanded_harmonics.push(json!({"orders": [-2,0,0], "k_rad_per_m": [q[0]-2.0*g,0.0,0.0], "weights_xyz": [0.0,0.05,0.0]}));
        expanded_harmonics.push(json!({"orders": [2,0,0], "k_rad_per_m": [q[0]+2.0*g,0.0,0.0], "weights_xyz": [0.0,0.05,0.0]}));
        validate_fem_bdmm_spectrum(&expanded, &header, &[q], true).unwrap();
        let mut wrong = spectrum.clone();
        wrong["bdmm"]["translations_m"][0][0] = json!(3e-7);
        assert!(validate_fem_bdmm_spectrum(&wrong, &header, &[q], true).is_err());
        let mut wrong = spectrum.clone();
        wrong["samples"][0]["modes"][0]["bloch_harmonics"][1]["orders"] = json!([1,0,0]);
        assert!(validate_fem_bdmm_spectrum(&wrong, &header, &[q], true).is_err());
        let mut wrong = spectrum.clone();
        wrong["samples"][0]["modes"][0]["bloch_harmonics"][0]["weights_xyz"] = json!([0.6,0.6,0.0]);
        assert!(validate_fem_bdmm_spectrum(&wrong, &header, &[q], true).is_err());
        assert!(validate_fem_bdmm_spectrum(&spectrum, &header, &[[0.0; 3]], true).is_err());
    }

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
                None,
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
