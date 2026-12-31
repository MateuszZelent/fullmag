//! One-shot native FEM preparation for an immutable accepted study task.

use anyhow::{bail, Context, Result};
use fullmag_application::{AcceptedPreparationReceipt, ClosedLoopPreparationReceipt, RunId, RunSpecification};
use fullmag_ir::{BackendPlanIR, BackendTarget};

#[path = "accepted_retained_preparation_preparer.rs"]
mod retained_preparation;
use fullmag_plan::StudyStepLoweringStatus;
use fullmag_session::{
    FmsResourceLeaseState, FmsTaskLifecycle, FmsTaskPreparationReceipt, FmsTaskReadiness,
    PreparationReceiptCommitDisposition, SessionStore,
};

const FEM_RELAX_STAGE_HANDOFF_PORT_ID: &str = "relax_handoff";

#[derive(Debug)]
pub(crate) struct AcceptedFemPreparationResult {
    pub(crate) run_id: String,
    pub(crate) task_id: String,
    pub(crate) step_id: String,
    pub(crate) preparation_id: String,
    pub(crate) plan_fingerprint: String,
    pub(crate) replayed: bool,
}

/// Build native FEM mesh/space evidence for one accepted task and publish its
/// immutable preparation receipt. Existing receipts are validated against the
/// accepted snapshot and returned without repeating native work.
pub(crate) fn prepare_accepted_fem_task(
    store: &SessionStore,
    run_id: &str,
    task_id: &str,
    resource_id: &str,
    preparation_attempt_id: &str,
    lease_token: &str,
) -> Result<AcceptedFemPreparationResult> {
    fullmag_session::repository_path::validate_store_id(run_id)
        .context("accepted FEM preparer run id is invalid")?;
    fullmag_session::repository_path::validate_store_id(task_id)
        .context("accepted FEM preparer task id is invalid")?;
    fullmag_session::repository_path::validate_store_id(resource_id)
        .context("accepted FEM preparer resource id is invalid")?;
    fullmag_session::repository_path::validate_store_id(preparation_attempt_id)
        .context("accepted FEM preparer attempt id is invalid")?;
    fullmag_session::repository_path::validate_store_id(lease_token)
        .context("accepted FEM preparer lease token is invalid")?;
    let run_id =
        RunId::parse(run_id.to_owned()).map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let intent = store
        .read_run_intent(run_id.as_str())?
        .context("accepted FEM preparer run intent is missing")?;
    let specification: RunSpecification = serde_json::from_value(intent.specification.clone())
        .context("accepted FEM preparer RunSpec is invalid")?;
    if specification.run_id != run_id {
        bail!("accepted FEM preparer RunSpec belongs to another run");
    }
    let accepted_study_load_started = std::time::Instant::now();
    let accepted = fullmag_runtime_control::load_accepted_study_snapshot(
        store,
        &run_id,
        &specification.snapshot.project_id,
    )
    .context("load immutable accepted study for FEM preparation")?;
    eprintln!(
        "accepted-fem-preparer: phase=load_accepted_study_snapshot elapsed_ms={:.3}",
        accepted_study_load_started.elapsed().as_secs_f64() * 1_000.0
    );
    let catalog = store
        .read_run_catalog(run_id.as_str())?
        .context("accepted FEM preparation requires a durable run catalog")?;
    let task = catalog
        .tasks
        .iter()
        .find(|task| task.task_id == task_id)
        .context("accepted FEM preparation task is missing from the run catalog")?;
    let preparation_lease = store
        .read_preparation_resource_lease(run_id.as_str(), resource_id, lease_token)?
        .context("accepted FEM preparation resource lease is missing")?;
    if preparation_lease.task_id != task_id
        || preparation_lease.preparation_attempt_id != preparation_attempt_id
    {
        bail!("accepted FEM preparation lease belongs to another task attempt");
    }

    if let Some(binding) = &preparation_lease.host_launch_binding {
        let token = std::env::var("FULLMAG_HOST_PREPARATION_LAUNCH_TOKEN")
            .context("host-bound FEM preparer requires its supervisor launch permit")?;
        let expected_generation = if binding.policy.requires_runtime_readiness() {
            Some(binding.require_runtime_generation_sha256()?)
        } else {
            None
        };
        let started = std::time::Instant::now();
        retry_preparation_launch_within(
            preparation_launch_budget(std::env::var("FULLMAG_HOST_LEDGER_PROFILE").ok().as_deref()),
            || {
                fullmag_session::host_resource_ledger::HostResourceLedger::open_for_current_application(
                    &binding.ledger_root,
                    binding.policy.clone(),
                )
                .context("open host resource ledger for accepted FEM preparation")
            },
            |ledger| {
                if let Some(expected_generation) = expected_generation {
                    ledger.validate_runtime_generation(expected_generation)
                        .context("validate host runtime generation for accepted FEM preparation")?;
                }
                ledger.validate_preparation_launch(store, &preparation_lease, &token)
            },
            || started.elapsed(),
            std::thread::sleep,
        )
        .context("validate host preparation launch for accepted FEM preparation")?;
    }

    let step = accepted
        .lowered
        .steps
        .iter()
        .find(|step| {
            fullmag_session::task_id_for_study_step(run_id.as_str(), &step.step_id)
                .is_ok_and(|candidate| candidate == task_id)
        })
        .context("accepted FEM preparation task has no immutable study step")?;
    if !matches!(&step.status, StudyStepLoweringStatus::Planned) {
        bail!("accepted FEM preparation study step is not planned");
    }
    let execution_plan = step
        .execution_plan
        .as_ref()
        .context("accepted FEM preparation step has no execution plan")?;
    if execution_plan.common.resolved_backend != BackendTarget::Fem {
        bail!("accepted FEM preparer requires a task resolved to the FEM backend");
    }
    let entry = accepted.catalog.entries().iter().find(|entry| entry.step_id() == step.step_id)
        .context("native preparation has no captured ProblemIR")?;
    if matches!(&execution_plan.backend_plan, BackendPlanIR::FemEigen(_)) {
        fullmag_plan::accepted_fem_eigen_preparation_plan(
            entry.problem().backend_policy.requested_backend,
            execution_plan,
        )
        .context("validate accepted FEM eigen preparation scope")?;
        validate_fem_eigen_relax_handoff_dependency(step, &accepted.lowered.steps)?;
    }
    if matches!(&execution_plan.backend_plan, BackendPlanIR::AntennaRetainedCurrentFieldInspection(_)) {
        return prepare_retained_current_task(store, &accepted, task, &preparation_lease, step, entry.problem());
    }
    if matches!(&execution_plan.backend_plan, BackendPlanIR::AntennaRetainedDirectFieldInspection(_) | BackendPlanIR::AntennaRetainedPreparationFieldInspection(_)) {
        return retained_preparation::prepare(store, &accepted, task, &preparation_lease, step, entry.problem());
    }
    let (mesh, fe_order) = match (&step.kind, &execution_plan.backend_plan) {
        (fullmag_authoring::StudyStepKind::ClosedLoopInspection { stage_id, port_mode_id, output_id }, BackendPlanIR::AntennaFieldOnly(_)) => {
            let operation = fullmag_plan::validate_closed_loop_operation(entry.problem(), stage_id, port_mode_id, output_id)?;
            let fullmag_plan::AntennaFieldSolveExecutionPlan::ClosedLoopInspection { input, .. } = operation else { bail!("native preparation operation mismatch"); };
            (input.source_mesh, 1)
        }
        (_, plan) => {
            let (mesh, order) = accepted_preparation_mesh(plan)?;
            (mesh.clone(), order)
        }
    };

    let replay_validation_started = std::time::Instant::now();
    if let Some(existing) = store.read_task_preparation_receipt(run_id.as_str(), task_id)? {
        let receipt = accepted
            .read_task_preparation(store, task_id)
            .context("validate replayed accepted FEM preparation receipt")?;
        eprintln!(
            "accepted-fem-preparer: phase=replay_validation result=hit elapsed_ms={:.3}",
            replay_validation_started.elapsed().as_secs_f64() * 1_000.0
        );
        return Ok(AcceptedFemPreparationResult {
            run_id: run_id.as_str().to_owned(),
            task_id: task_id.to_owned(),
            step_id: existing.step_id,
            preparation_id: receipt.preparation_id().to_owned(),
            plan_fingerprint: receipt.plan_fingerprint().to_owned(),
            replayed: true,
        });
    }
    eprintln!(
        "accepted-fem-preparer: phase=replay_validation result=miss elapsed_ms={:.3}",
        replay_validation_started.elapsed().as_secs_f64() * 1_000.0
    );

    if task.lifecycle != FmsTaskLifecycle::Accepted
        || !matches!(
            &task.readiness,
            FmsTaskReadiness::Blocked { reason }
                if reason == fullmag_session::FMS_TASK_AWAITING_PREPARATION_REASON
        )
        || task.attempt_id.is_some()
        || task.resource_id.is_some()
    {
        bail!("new accepted FEM preparation requires an unclaimed accepted task");
    }
    if preparation_lease.state != FmsResourceLeaseState::Active {
        bail!("new accepted FEM preparation requires an active resource lease");
    }

    let native_preparation_started = std::time::Instant::now();
    let native = produce_native_fem_evidence(&mesh, fe_order)?;
    eprintln!(
        "accepted-fem-preparer: phase=native_prepare_fem_mesh_space elapsed_ms={:.3}",
        native_preparation_started.elapsed().as_secs_f64() * 1_000.0
    );
    let preparation_id = format!("prep-{task_id}");
    let receipt = if matches!(step.kind, fullmag_authoring::StudyStepKind::ClosedLoopInspection { .. }) {
        AcceptedPreparationReceipt::ClosedLoop(ClosedLoopPreparationReceipt::ready(
            &specification, task_id, step, entry.problem(), native)?)
    } else {
        let solver = match &execution_plan.backend_plan {
            BackendPlanIR::Fem(_) => accepted.materialize_fem_preparation_receipt(
                preparation_id, &step.step_id, &native),
            BackendPlanIR::FemFrequencyResponse(_) => accepted
                .materialize_fem_frequency_response_preparation_receipt(
                    preparation_id,
                    &step.step_id,
                    &native,
                ),
            BackendPlanIR::FemEigen(_) => accepted.materialize_fem_eigen_preparation_receipt(
                preparation_id,
                &step.step_id,
                &native,
            ),
            BackendPlanIR::AntennaExternalLeadInspection(_) => accepted
                .materialize_antenna_external_lead_inspection_preparation_receipt(
                    preparation_id, &step.step_id, &native),
            _ => bail!("accepted FEM preparer requires a FEM, FEM eigen, or typed inspection plan"),
        }.with_context(|| format!("materialize accepted preparation for `{}`", step.step_id))?;
        AcceptedPreparationReceipt::Solver(solver)
    };
    if matches!(receipt, AcceptedPreparationReceipt::Solver(_))
        && matches!(execution_plan.backend_plan, BackendPlanIR::Fem(_))
    {
        let target = PreparedObservationTarget {
            run_id: run_id.as_str(),
            step_id: &step.step_id,
            preparation_id: receipt.preparation_id(),
            plan_fingerprint: receipt.plan_fingerprint(),
            requested_device: &specification.requested_execution.device,
            resource_id,
            preparation_attempt_id,
            lease_token,
            memory_bytes: preparation_lease.budget.memory_bytes,
        };
        if let Err(error) =
            publish_prepared_observation(store, entry.problem(), execution_plan, &target)
        {
            // Observation never changes the preparation outcome; the fields
            // simply remain available only after a run.
            eprintln!("accepted FEM preparer: prepared-state observation not published: {error:#}");
        }
    }
    let payload = receipt.payload().context("serialize accepted native preparation receipt")?;
    let durable = FmsTaskPreparationReceipt::new(
        run_id.as_str(),
        step.step_id.clone(),
        task.input_fingerprint.clone(),
        receipt.preparation_id().to_owned(),
        receipt.plan_fingerprint().to_owned(),
        payload,
    )?;
    let receipt_commit_started = std::time::Instant::now();
    let replayed = matches!(
        retry_preparation_store_writer_busy(|| {
            store.commit_task_preparation_receipt_with_preparation_lease(
                &durable,
                resource_id,
                preparation_attempt_id,
                lease_token,
            )
        })
        .context("publish accepted FEM preparation receipt")?,
        PreparationReceiptCommitDisposition::Replayed
    );
    eprintln!(
        "accepted-fem-preparer: phase=receipt_commit elapsed_ms={:.3} replayed={replayed}",
        receipt_commit_started.elapsed().as_secs_f64() * 1_000.0
    );
    let verified = accepted
        .read_task_preparation(store, task_id)
        .context("verify published accepted FEM preparation receipt")?;
    Ok(AcceptedFemPreparationResult {
        run_id: run_id.as_str().to_owned(),
        task_id: task_id.to_owned(),
        step_id: step.step_id.clone(),
        preparation_id: verified.preparation_id().to_owned(),
        plan_fingerprint: verified.plan_fingerprint().to_owned(),
        replayed,
    })
}

/// Parent-bound H-only readiness uses no native source-mesh preparation or charge solve.
/// The caller has validated the immutable accepted step and its supervisor launch permit.
fn prepare_retained_current_task(
    store: &SessionStore,
    accepted: &fullmag_runtime_control::AcceptedStudySnapshot,
    task: &fullmag_session::FmsTaskCatalogEntry,
    lease: &fullmag_session::FmsPreparationResourceLease,
    step: &fullmag_plan::StudyStepExecutionPlan,
    problem: &fullmag_ir::ProblemIR,
) -> Result<AcceptedFemPreparationResult> {
    let specification = &accepted.run.specification;
    let run_id = specification.run_id.as_str();
    let task_id = task.task_id.as_str();
    let fullmag_authoring::StudyStepKind::RetainedCurrentFieldInspection {
        stage_id, port_mode_id, output_id,
    } = &step.kind else { bail!("retained-current preparation requires its exact accepted step"); };
    let operation = fullmag_plan::validate_retained_current_field_operation(
        problem, stage_id, port_mode_id, output_id)?;
    let source = operation.stage.retained_current_source.as_ref()
        .context("retained-current preparation has no authored source")?;
    if let Some(durable) = store.read_task_preparation_receipt(run_id, task_id)? {
        let receipt = accepted.bind_retained_current_preparation(&durable, task_id)?;
        let loaded = fullmag_runtime_control::load_saved_retained_current_with_pinned_evidence(
            store, &specification.snapshot.project_id, source, &receipt.plan.parent)?;
        loaded.verified_parent().validate_source_intent(problem, &operation.stage)?;
        receipt.validate_for(specification, task_id, step, problem, loaded.parent())?;
        return Ok(AcceptedFemPreparationResult {
            run_id: run_id.to_owned(), task_id: task_id.to_owned(), step_id: step.step_id.clone(),
            preparation_id: receipt.preparation_id, plan_fingerprint: receipt.plan_fingerprint, replayed: true,
        });
    }
    if task.lifecycle != FmsTaskLifecycle::Accepted
        || !matches!(&task.readiness, FmsTaskReadiness::Blocked { reason }
            if reason == fullmag_session::FMS_TASK_AWAITING_PREPARATION_REASON)
        || task.attempt_id.is_some() || task.resource_id.is_some()
        || lease.state != FmsResourceLeaseState::Active {
        bail!("new retained-current preparation requires an unclaimed accepted task and active preparation lease");
    }
    let loaded = fullmag_runtime_control::load_saved_retained_current_with_store_evidence(
        store, &specification.snapshot.project_id, source)?;
    loaded.verified_parent().validate_source_intent(problem, &operation.stage)?;
    let receipt = fullmag_application::RetainedCurrentPreparationReceipt::ready(
        specification, task_id, step, problem, loaded.parent().clone())?;
    // The reader has released SH. Persist only exact immutable metadata, never active parent state.
    for (expected, bytes) in loaded.metadata_objects() {
        let actual = retry_preparation_store_writer_busy(|| store.cas().put(bytes))?;
        if &actual != expected { bail!("retained-current parent metadata CAS identity differs"); }
    }
    let receipt = AcceptedPreparationReceipt::RetainedCurrent(receipt);
    let durable = FmsTaskPreparationReceipt::new(
        run_id, step.step_id.clone(), task.input_fingerprint.clone(),
        receipt.preparation_id().to_owned(), receipt.plan_fingerprint().to_owned(), receipt.payload()?,
    )?;
    let replayed = matches!(retry_preparation_store_writer_busy(|| {
        store.commit_task_preparation_receipt_with_preparation_lease(
            &durable, &lease.resource_id, &lease.preparation_attempt_id, &lease.lease_token)
    })?, PreparationReceiptCommitDisposition::Replayed);
    let stored = store.read_task_preparation_receipt(run_id, task_id)?
        .context("published retained-current preparation is missing")?;
    let verified = accepted.bind_retained_current_preparation(&stored, task_id)?;
    verified.validate_for(specification, task_id, step, problem, loaded.parent())?;
    Ok(AcceptedFemPreparationResult {
        run_id: run_id.to_owned(), task_id: task_id.to_owned(), step_id: step.step_id.clone(),
        preparation_id: verified.preparation_id, plan_fingerprint: verified.plan_fingerprint, replayed,
    })
}

/// Upper bound for the field values of one prepared-state observation.
const MAX_PREPARED_OBSERVATION_BYTES: u64 = 1 << 30;
const MAX_UNAVAILABLE_REASON_CHARS: usize = 1024;

struct PreparedObservationTarget<'a> {
    run_id: &'a str,
    step_id: &'a str,
    preparation_id: &'a str,
    plan_fingerprint: &'a str,
    requested_device: &'a str,
    resource_id: &'a str,
    preparation_attempt_id: &'a str,
    lease_token: &'a str,
    memory_bytes: u64,
}

/// Evaluate the prepared initial state's fields on the FEM CPU lane under this
/// preparation lease and publish an immutable observation record (ADR 0071
/// v1). An evaluator failure or exhausted budget is recorded as unavailable;
/// only a store failure returns an error.
fn publish_prepared_observation(
    store: &SessionStore,
    problem: &fullmag_ir::ProblemIR,
    execution_plan: &fullmag_ir::ExecutionPlanIR,
    target: &PreparedObservationTarget<'_>,
) -> Result<()> {
    let BackendPlanIR::Fem(fem) = &execution_plan.backend_plan else {
        return Ok(());
    };
    let Some(requested_lane) =
        crate::prepared_observation_bundle::fem_lane_label(target.requested_device)
    else {
        return Ok(());
    };
    let coefficients = crate::prepared_observation_bundle::prepared_fem_coefficients(fem)
        .map_err(anyhow::Error::msg)?;
    let values = coefficients.as_ref();
    let flattened = values.iter().flatten().copied().collect::<Vec<_>>();
    let identity = fullmag_runner::PreparedStateIdentity {
        run_id: target.run_id.to_owned(),
        task_id: fullmag_session::task_id_for_study_step(target.run_id, target.step_id)?,
        step_id: target.step_id.to_owned(),
        preparation_id: target.preparation_id.to_owned(),
        plan_fingerprint: target.plan_fingerprint.to_owned(),
        magnetization_values_sha256: fullmag_runner::live_preview_values_sha256(&flattened),
    };
    let byte_budget = (target.memory_bytes / 4).min(MAX_PREPARED_OBSERVATION_BYTES);
    let outcome = match evaluate_prepared_fem_fields(problem, execution_plan, &identity, values, byte_budget) {
        Ok(batch) => store_prepared_bundle(store, batch, requested_lane)?,
        Err(reason) => fullmag_session::FmsTaskPreparedObservationOutcome::Unavailable {
            reason: reason.chars().take(MAX_UNAVAILABLE_REASON_CHARS).collect(),
        },
    };
    let record = fullmag_session::FmsTaskPreparedObservation::new(
        target.run_id,
        target.step_id,
        target.preparation_id,
        target.plan_fingerprint,
        identity.magnetization_values_sha256.clone(),
        "fem_cpu",
        requested_lane,
        outcome,
    )?;
    retry_preparation_store_writer_busy(|| {
        store.commit_task_prepared_observation_with_preparation_lease(
            &record,
            target.resource_id,
            target.preparation_attempt_id,
            target.lease_token,
        )
    })
    .context("publish prepared-state observation record")?;
    Ok(())
}

/// Observation-only evaluation on the CPU lane. A GPU task is evaluated on
/// the CPU here and the record names both lanes; the solver lane is unchanged.
fn evaluate_prepared_fem_fields(
    problem: &fullmag_ir::ProblemIR,
    execution_plan: &fullmag_ir::ExecutionPlanIR,
    identity: &fullmag_runner::PreparedStateIdentity,
    values: &[[f64; 3]],
    byte_budget: u64,
) -> std::result::Result<fullmag_runner::PreparedMaterializationBatch, String> {
    let lane = fullmag_runner::AcceptedMaterializationLane::FemCpu;
    let active = fullmag_runner::accepted_observation_quantity_ids(execution_plan, lane)?;
    let components = active
        .iter()
        .filter(|id| **id != "m")
        .filter_map(|id| fullmag_quantities::quantity_spec(id))
        .map(|spec| u64::from(spec.n_comp))
        .sum::<u64>();
    let estimated = components
        .saturating_mul(values.len() as u64)
        .saturating_mul(std::mem::size_of::<f64>() as u64);
    if estimated > byte_budget {
        return Err(format!(
            "prepared observation needs {estimated} bytes, above the preparation budget of {byte_budget} bytes"
        ));
    }
    let mut cpu_plan = execution_plan.clone();
    if let BackendPlanIR::Fem(plan) = &mut cpu_plan.backend_plan {
        plan.mfem_device_string = Some("cpu".into());
    }
    // The evaluator installs m into its own plan copy and requires the exact
    // canonical state-space layout of that plan.
    let layout = fullmag_runner::study_magnetization_layout_for_plan(&cpu_plan)
        .map_err(|error| error.to_string())?;
    let request = fullmag_runner::PreparedMaterializationRequest {
        plan: &cpu_plan,
        problem,
        identity,
        lane,
        values,
        layout: &layout,
        requested_quantity_ids: &[],
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        fullmag_runner::materialize_prepared_observables(&request)
    }))
    .map_err(|_| "prepared-state evaluator panicked".to_string())?
}

/// Write every field as immutable F64LE CAS chunks plus one bundle object.
fn store_prepared_bundle(
    store: &SessionStore,
    batch: fullmag_runner::PreparedMaterializationBatch,
    requested_lane: &str,
) -> Result<fullmag_session::FmsTaskPreparedObservationOutcome> {
    use crate::prepared_observation_bundle::{
        PreparedObservationBundle, PreparedObservationField, PREPARED_FIELD_BINARY_SCHEMA,
        PREPARED_FIELD_CHUNK_VALUES, PREPARED_OBSERVATION_BUNDLE_SCHEMA,
    };
    let mut object_refs = Vec::new();
    let mut fields = Vec::new();
    for mut field in batch.fields {
        // The prepared magnetization is already published by the API.
        if field.quantity_id == "m" || field.role == "airbox" {
            continue;
        }
        // This bundle feeds the linear viewport. Its identity still binds
        // all coefficients and the evaluator used the complete state.
        if let Some(space) = field.layout.get("p2_magnetization") {
            let count = field.layout["n_nodes"].as_u64().and_then(|n| usize::try_from(n).ok())
                .context("missing P2 field size")?;
            let vertices = space["vertex_count"].as_u64().and_then(|n| usize::try_from(n).ok())
                .context("missing P2 vertex count")?;
            if field.n_comp == 0 || count.checked_mul(field.n_comp) != Some(field.values.len())
                || vertices == 0 || vertices >= count || space["ordering"] != "vertices_then_mfem_edges"
            {
                bail!("prepared P2 field does not cover the coefficient domain");
            }
            field.values.truncate(vertices * field.n_comp);
            field.layout = serde_json::json!({
                "backend": "fem", "location": "node", "node_count": vertices,
                "sampling": "tet4_vertex_trace", "source_fe_order": 2,
                "source_coefficient_count": count, "source_map_sha256": space["map_sha256"],
            });
        }
        let max_read_bytes = (field.values.len() as u64).saturating_mul(8);
        let mut chunks = Vec::new();
        for (ordinal, values) in field.values.chunks(PREPARED_FIELD_CHUNK_VALUES).enumerate() {
            let mut bytes = Vec::with_capacity(values.len() * 8);
            for value in values {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
            let object_ref = retry_preparation_store_writer_busy(|| store.cas().put(&bytes))
                .context("store prepared field chunk")?;
            if !object_refs.contains(&object_ref) {
                object_refs.push(object_ref.clone());
            }
            chunks.push(serde_json::json!({
                "object_ref": object_ref,
                "value_offset": ordinal * PREPARED_FIELD_CHUNK_VALUES,
                "value_count": values.len(),
            }));
        }
        fields.push(PreparedObservationField {
            binary: serde_json::json!({
                "schema_version": PREPARED_FIELD_BINARY_SCHEMA,
                "value_count": field.values.len(),
                "values_sha256": fullmag_runner::live_preview_values_sha256(&field.values),
                "max_read_bytes": max_read_bytes,
                "chunks": chunks,
            }),
            quantity_id: field.quantity_id,
            carrier_id: field.carrier_id,
            role: field.role,
            n_comp: field.n_comp,
            layout: field.layout,
            spatial_kind: field.spatial_kind,
        });
    }
    if fields.is_empty() {
        return Ok(fullmag_session::FmsTaskPreparedObservationOutcome::Unavailable {
            reason: "prepared-state evaluator produced no derived fields".into(),
        });
    }
    let bundle = PreparedObservationBundle {
        schema_version: PREPARED_OBSERVATION_BUNDLE_SCHEMA.into(),
        identity: batch.identity,
        clock: batch.clock,
        evaluation_lane: "fem_cpu".into(),
        requested_lane: requested_lane.into(),
        evaluator_build_identity: batch.evaluator_build_identity,
        fields,
        unavailable_scopes: batch.unavailable_scopes,
        energies: batch.energies,
    };
    let bundle_bytes = serde_json::to_vec(&bundle)?;
    let bundle_object_ref = retry_preparation_store_writer_busy(|| store.cas().put(&bundle_bytes))
        .context("store prepared observation bundle")?;
    if !object_refs.contains(&bundle_object_ref) {
        object_refs.push(bundle_object_ref.clone());
    }
    Ok(fullmag_session::FmsTaskPreparedObservationOutcome::Published {
        bundle_object_ref,
        object_refs,
    })
}

/// Select only the mesh consumed by the pinned workflow. Inspection uses the
/// conductor plus leads, never the original device or a magnetic target mesh.
fn accepted_preparation_mesh(plan: &BackendPlanIR) -> Result<(&fullmag_ir::MeshIR, u32)> {
    match plan {
        BackendPlanIR::Fem(fem) => Ok((&fem.mesh, fem.fe_order)),
        BackendPlanIR::FemEigen(eigen) => Ok((&eigen.mesh, eigen.fe_order)),
        BackendPlanIR::FemFrequencyResponse(response) => {
            Ok((&response.mesh, response.fe_order))
        }
        BackendPlanIR::AntennaExternalLeadInspection(antenna) => {
            Ok((&antenna.input.combined_mesh, 1))
        }
        _ => bail!("accepted FEM preparer requires a FEM, FEM eigen, frequency-response, or antenna inspection plan"),
    }
}

/// Require the declared equilibrium input to be the immutable output of one
/// earlier accepted FEM Relax step, with a matching completion dependency.
/// The handoff bytes and their convergence/signature evidence remain the
/// downstream eigen worker's responsibility.
fn validate_fem_eigen_relax_handoff_dependency(
    eigen_step: &fullmag_plan::StudyStepExecutionPlan,
    accepted_steps: &[fullmag_plan::StudyStepExecutionPlan],
) -> Result<()> {
    let handoff_inputs = eigen_step
        .inputs
        .iter()
        .filter(|input| input.port_id == FEM_RELAX_STAGE_HANDOFF_PORT_ID)
        .collect::<Vec<_>>();
    if handoff_inputs.len() != 1 {
        bail!("accepted FEM eigen preparation requires exactly one declared `{FEM_RELAX_STAGE_HANDOFF_PORT_ID}` input");
    }
    let handoff = handoff_inputs[0];
    if !handoff.required || handoff.data_kind != fullmag_authoring::StudyPortDataKind::Artifact {
        bail!("accepted FEM eigen `{FEM_RELAX_STAGE_HANDOFF_PORT_ID}` input must be a required Artifact port");
    }
    let fullmag_authoring::StudyInputSource::StepOutput {
        step_id: predecessor_id,
        port,
        case_id,
    } = &handoff.source
    else {
        bail!("accepted FEM eigen `{FEM_RELAX_STAGE_HANDOFF_PORT_ID}` input must reference a recorded Relax step output");
    };
    if port != FEM_RELAX_STAGE_HANDOFF_PORT_ID || case_id != "default" {
        bail!("accepted FEM eigen handoff must reference the default `{FEM_RELAX_STAGE_HANDOFF_PORT_ID}` output");
    }
    if !eigen_step
        .completion_dependencies
        .iter()
        .any(|dependency| dependency == predecessor_id)
    {
        bail!("accepted FEM eigen handoff requires a completion dependency on its Relax predecessor");
    }
    let predecessor = accepted_steps
        .iter()
        .find(|candidate| candidate.step_id == *predecessor_id)
        .context("accepted FEM eigen handoff predecessor is absent from the immutable study")?;
    if !predecessor.enabled
        || !matches!(
            &predecessor.status,
            StudyStepLoweringStatus::Planned
        )
        || !matches!(
            &predecessor.kind,
            fullmag_authoring::StudyStepKind::Primitive {
                stage_kind: fullmag_authoring::StudyPrimitiveStageKind::Relax
            }
        )
    {
        bail!("accepted FEM eigen handoff predecessor must be an enabled, planned Relax step");
    }
    if predecessor
        .outputs
        .iter()
        .filter(|output| output.port_id == FEM_RELAX_STAGE_HANDOFF_PORT_ID)
        .count()
        != 1
        || !predecessor.outputs.iter().any(|output| {
            output.port_id == FEM_RELAX_STAGE_HANDOFF_PORT_ID
                && output.data_kind == fullmag_authoring::StudyPortDataKind::Artifact
        })
    {
        bail!("accepted FEM Relax predecessor does not declare one typed `{FEM_RELAX_STAGE_HANDOFF_PORT_ID}` Artifact output");
    }
    let predecessor_plan = predecessor
        .execution_plan
        .as_ref()
        .context("accepted FEM Relax predecessor has no pinned execution plan")?;
    if predecessor_plan.common.resolved_backend != fullmag_ir::BackendTarget::Fem
        || !matches!(&predecessor_plan.backend_plan, BackendPlanIR::Fem(_))
    {
        bail!("accepted FEM eigen handoff predecessor must be a FEM Relax execution plan");
    }
    Ok(())
}

/// Retry only one idempotent store/host-writer operation. Native FEM evidence
/// must never be repeated merely because a shared writer is temporarily busy.
fn retry_preparation_store_writer_busy<T>(operation: impl FnMut() -> Result<T>) -> Result<T> {
    // This process owns a one-shot preparation, not a scheduler poll. Give
    // publication the worker budget without retrying missing files or
    // uncertain commits. Each commit rechecks ownership under the writer.
    fullmag_runtime_control::retry_store_writer_busy_within(
        fullmag_runtime_control::WORKER_STORE_WRITER_WAIT,
        operation,
    )
}

/// A private Docker DEV ledger may experience prolonged filesystem contention.
/// Keep the runtime generation, permit and compute sample freshness checks intact.
fn preparation_launch_budget(profile: Option<&str>) -> std::time::Duration {
    let seconds = match profile {
        Some("group-ledger-v1") => 180,
        _ => 35,
    };
    std::time::Duration::from_secs(seconds)
}

/// Opening the ledger and validating the consumed permit share one deadline.
/// Drop the ledger before waiting. Native preparation starts after this gate.
fn retry_preparation_launch_within<L, T>(
    budget: std::time::Duration,
    mut open_ledger: impl FnMut() -> Result<L>,
    mut validate: impl FnMut(L) -> Result<T>,
    mut elapsed: impl FnMut() -> std::time::Duration,
    mut wait: impl FnMut(std::time::Duration),
) -> Result<T> {
    const DEADLINE_ELAPSED: &str = "preparation launch validation deadline elapsed";
    let mut previous_error: Option<anyhow::Error> = None;
    loop {
        if elapsed() >= budget {
            return Err(previous_error.map_or_else(
                || anyhow::anyhow!(DEADLINE_ELAPSED),
                |error| error.context(DEADLINE_ELAPSED),
            ));
        }
        let result = open_ledger().and_then(|ledger| {
            if elapsed() >= budget {
                bail!(DEADLINE_ELAPSED);
            }
            validate(ledger)
        });
        match result {
            Ok(value) if elapsed() < budget => return Ok(value),
            Ok(_) => bail!(DEADLINE_ELAPSED),
            Err(error) => {
                let retryable = error.chain().any(|cause| {
                    cause.is::<fullmag_session::host_resource_ledger::ComputeNodeSampleNotCurrent>()
                        || cause.is::<fullmag_session::StoreWriterBusy>()
                }) || fullmag_runtime_control::is_transient_store_io(&error);
                if !retryable || error.is::<fullmag_session::PublicationUncertain>() {
                    return Err(error);
                }
                let remaining = budget.saturating_sub(elapsed());
                if remaining.is_zero() {
                    return Err(error.context(DEADLINE_ELAPSED));
                }
                previous_error = Some(error);
                wait(remaining.min(std::time::Duration::from_millis(250)));
            }
        }
    }
}

#[cfg(feature = "fem-native")]
fn produce_native_fem_evidence(
    mesh: &fullmag_ir::MeshIR,
    fe_order: u32,
) -> Result<fullmag_plan::NativeFemMeshSpaceEvidence> {
    fullmag_runner::prepare_fem_mesh_space(mesh, fe_order)
        .map_err(anyhow::Error::msg)
        .context("build native FEM mesh and finite-element space evidence")
}

#[cfg(not(feature = "fem-native"))]
fn produce_native_fem_evidence(
    _mesh: &fullmag_ir::MeshIR,
    _fe_order: u32,
) -> Result<fullmag_plan::NativeFemMeshSpaceEvidence> {
    bail!("accepted FEM preparation requires the fem-native feature")
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Error;

    #[test]
    fn preparation_launch_extended_wait_is_limited_to_the_dev_group_ledger() {
        use std::time::Duration;
        for profile in [None, Some("host-ledger-v1"), Some("unknown")] {
            assert_eq!(preparation_launch_budget(profile), Duration::from_secs(35));
        }
        let budget = preparation_launch_budget(Some("group-ledger-v1"));
        assert_eq!(budget, Duration::from_secs(180));
        let elapsed = std::cell::Cell::new(Duration::ZERO);
        retry_preparation_launch_within(
            budget,
            || Ok(()),
            |()| {
                elapsed.set(Duration::from_secs(40));
                Ok(())
            },
            || elapsed.get(),
            |_| panic!("a successful validation must not replay"),
        )
        .unwrap();
    }

    #[test]
    fn preparation_launch_wait_covers_ledger_open_before_validating_the_permit() {
        use std::cell::Cell;
        use std::time::Duration;

        let elapsed = Cell::new(Duration::ZERO);
        let mut validations = 0;
        let result = retry_preparation_launch_within(
            Duration::from_secs(35),
            || {
                if elapsed.get() < Duration::from_secs(6) {
                    return Err(Error::new(fullmag_session::StoreWriterBusy)
                        .context("open host resource ledger for accepted FEM preparation"));
                }
                Ok("pinned ledger")
            },
            |ledger| {
                validations += 1;
                assert_eq!(ledger, "pinned ledger");
                Ok("validated")
            },
            || elapsed.get(),
            |delay| elapsed.set(elapsed.get() + delay),
        )
        .unwrap();
        assert_eq!(result, "validated");
        assert_eq!(elapsed.get(), Duration::from_secs(6));
        assert_eq!(validations, 1);
    }

    #[test]
    fn preparation_launch_wait_rejects_success_after_the_shared_deadline() {
        use std::cell::Cell;
        use std::time::Duration;

        let budget = Duration::from_secs(35);
        for slow_open in [true, false] {
            let elapsed = Cell::new(Duration::ZERO);
            let mut validations = 0;
            let error = retry_preparation_launch_within(
                budget,
                || {
                    if slow_open {
                        elapsed.set(budget + Duration::from_secs(1));
                    }
                    Ok("pinned ledger")
                },
                |ledger| {
                    assert_eq!(ledger, "pinned ledger");
                    validations += 1;
                    elapsed.set(budget);
                    Ok(())
                },
                || elapsed.get(),
                |_| panic!("a slow successful operation must not retry"),
            )
            .unwrap_err();
            assert!(error.to_string().contains("preparation launch validation deadline elapsed"));
            assert_eq!(validations, if slow_open { 0 } else { 1 });
        }
    }

    #[test]
    fn preparation_launch_wait_revalidates_until_the_same_permit_is_current() {
        use std::cell::Cell;
        use std::time::Duration;
        let elapsed = Cell::new(Duration::ZERO);
        let mut checks = Vec::new();
        let mut attempts = 0;
        let value = retry_preparation_launch_within(
            Duration::from_secs(1),
            || Ok(()),
            |()| {
                attempts += 1;
                checks.push("generation");
                checks.push("same-launch-permit");
                match attempts {
                    1 => Err(Error::new(fullmag_session::host_resource_ledger::ComputeNodeSampleNotCurrent)
                        .context("sample expired")),
                    2 => Err(Error::new(fullmag_session::StoreWriterBusy)),
                    _ => Ok("validated"),
                }
            },
            || elapsed.get(),
            |delay| elapsed.set(elapsed.get() + delay),
        ).unwrap();
        assert_eq!(value, "validated");
        assert_eq!(attempts, 3);
        assert_eq!(checks, ["generation", "same-launch-permit"].repeat(3));
    }

    #[test]
    fn preparation_launch_wait_times_out_closed_and_preserves_the_typed_cause() {
        use std::cell::Cell;
        use std::time::Duration;
        let elapsed = Cell::new(Duration::ZERO);
        let mut attempts = 0;
        let error = retry_preparation_launch_within(
            Duration::from_millis(300),
            || Ok(()),
            |()| {
                attempts += 1;
                if attempts < 3 {
                    Err(Error::new(fullmag_session::host_resource_ledger::ComputeNodeSampleNotCurrent))
                } else {
                    Ok(())
                }
            },
            || elapsed.get(),
            |delay| elapsed.set(elapsed.get() + delay),
        ).unwrap_err();
        assert_eq!(elapsed.get(), Duration::from_millis(300));
        assert_eq!(attempts, 2);
        assert!(error.to_string().contains("deadline"));
        assert!(error.chain().any(|cause| cause.is::<fullmag_session::host_resource_ledger::ComputeNodeSampleNotCurrent>()));
    }

    #[test]
    fn preparation_launch_wait_never_retries_hard_fences() {
        use std::time::Duration;
        for message in ["different compute-node inventory owner", "runtime generation differs", "invalid launch token"] {
            let mut attempts = 0;
            let error = retry_preparation_launch_within(
                Duration::from_secs(35),
                || Ok(()),
                |()| { attempts += 1; Err::<(), _>(anyhow::anyhow!(message.to_owned())) },
                || Duration::ZERO,
                |_| panic!("a hard fence must not wait"),
            ).unwrap_err();
            assert_eq!(attempts, 1);
            assert_eq!(error.to_string(), message);
        }
    }

    #[test]
    fn preparation_launch_wait_stops_at_a_generation_fence_after_a_transient() {
        use std::cell::Cell;
        use std::time::Duration;
        let elapsed = Cell::new(Duration::ZERO);
        let mut checks = Vec::new();
        let error = retry_preparation_launch_within(
            Duration::from_secs(35),
            || Ok(()),
            |()| {
                checks.push("generation");
                if checks.len() > 1 {
                    return Err::<(), _>(anyhow::anyhow!("runtime generation differs"));
                }
                checks.push("launch");
                Err(Error::new(fullmag_session::host_resource_ledger::ComputeNodeSampleNotCurrent))
            },
            || elapsed.get(),
            |delay| elapsed.set(elapsed.get() + delay),
        ).unwrap_err();
        assert_eq!(checks, ["generation", "launch", "generation"]);
        assert_eq!(error.to_string(), "runtime generation differs");
    }

    #[test]
    fn mesh_selection_preserves_magnetic_mesh_order_and_rejects_fdm() {
        let mut fem = fullmag_ir::FemPlanIR::default();
        fem.fe_order = 2;
        let plan = BackendPlanIR::Fem(fem);
        let (mesh, order) = accepted_preparation_mesh(&plan).unwrap();
        let BackendPlanIR::Fem(fem) = &plan else {
            panic!("test fixture must be FEM");
        };
        assert!(std::ptr::eq(mesh, &fem.mesh));
        // Selection must not silently coerce magnetic order; native H1
        // validation remains responsible for rejecting unsupported orders.
        assert_eq!(order, 2);
        let error = accepted_preparation_mesh(
            &BackendPlanIR::Fdm(fullmag_ir::FdmPlanIR::default()),
        )
        .unwrap_err();
        assert!(error.to_string().contains("frequency-response"));

        let eigen_backend = fem_eigen_backend_plan_for_mesh(fullmag_ir::MeshIR::default(), 1);
        let BackendPlanIR::FemEigen(eigen) = &eigen_backend else {
            panic!("test fixture must be FEM eigen");
        };
        let (selected_mesh, selected_order) = accepted_preparation_mesh(&eigen_backend).unwrap();
        assert!(std::ptr::eq(selected_mesh, &eigen.mesh));
        assert_eq!(selected_order, 1);
    }

    fn fem_eigen_backend_plan_for_mesh(mesh: fullmag_ir::MeshIR, fe_order: u32) -> BackendPlanIR {
        let mut fem = fullmag_ir::FemPlanIR::default();
        fem.mesh_name = mesh.mesh_name.clone();
        fem.mesh = mesh;
        fem.fe_order = fe_order;
        let mut value = serde_json::to_value(fem).expect("FEM fixture should serialize");
        let fields = value
            .as_object_mut()
            .expect("serialized FEM fixture should be an object");
        fields.insert("equilibrium_magnetization".into(), serde_json::json!([]));
        fields.insert(
            "operator".into(),
            serde_json::to_value(fullmag_ir::EigenOperatorConfigIR {
                kind: fullmag_ir::EigenOperatorIR::Full2x2,
                include_demag: true,
            })
            .unwrap(),
        );
        fields.insert("count".into(), serde_json::json!(1));
        fields.insert(
            "target".into(),
            serde_json::to_value(fullmag_ir::EigenTargetIR::Lowest).unwrap(),
        );
        fields.insert(
            "equilibrium".into(),
            serde_json::to_value(fullmag_ir::EquilibriumSourceIR::RelaxedInitialState).unwrap(),
        );
        fields.insert(
            "normalization".into(),
            serde_json::to_value(fullmag_ir::EigenNormalizationIR::UnitL2).unwrap(),
        );
        fields.insert(
            "damping_policy".into(),
            serde_json::to_value(fullmag_ir::EigenDampingPolicyIR::Ignore).unwrap(),
        );
        fields.insert("enable_exchange".into(), serde_json::json!(true));
        fields.insert("enable_demag".into(), serde_json::json!(true));
        for field in [
            "mesh_source",
            "interfacial_dmi",
            "dmi_interface_normal",
            "bulk_dmi",
            "external_field",
        ] {
            fields.insert(field.into(), serde_json::Value::Null);
        }
        assert_fem_eigen_required_fields(fields);
        BackendPlanIR::FemEigen(
            serde_json::from_value::<fullmag_ir::FemEigenPlanIR>(value)
                .expect("FEM fields plus eigen scope should deserialize"),
        )
    }

    fn assert_fem_eigen_required_fields(fields: &serde_json::Map<String, serde_json::Value>) {
        const REQUIRED_FIELDS: &[&str] = &[
            "mesh_name",
            "mesh_source",
            "mesh",
            "fe_order",
            "hmax",
            "equilibrium_magnetization",
            "material",
            "operator",
            "count",
            "target",
            "equilibrium",
            "normalization",
            "damping_policy",
            "enable_exchange",
            "enable_demag",
            "interfacial_dmi",
            "dmi_interface_normal",
            "bulk_dmi",
            "external_field",
            "gyromagnetic_ratio",
            "precision",
            "exchange_bc",
        ];
        for field in REQUIRED_FIELDS {
            assert!(
                fields.contains_key(*field),
                "FEM eigen fixture must include required field `{field}`"
            );
        }
    }

    #[test]
    fn fem_eigen_preparation_requires_declared_typed_relax_handoff_dependency() {
        use fullmag_authoring::{
            StudyAcquisitionPolicy, StudyInputPort, StudyInputSource, StudyOutputPort,
            StudyPortDataKind, StudyPrimitiveStageKind, StudyStepKind,
        };

        let fem_execution_plan = || fullmag_ir::ExecutionPlanIR {
            common: fullmag_ir::CommonPlanMeta {
                ir_version: fullmag_ir::IR_VERSION.into(),
                requested_backend: fullmag_ir::BackendTarget::Fem,
                resolved_backend: fullmag_ir::BackendTarget::Fem,
                execution_mode: fullmag_ir::ExecutionMode::Strict,
                material_field_plans: Vec::new(),
            },
            backend_plan: BackendPlanIR::Fem(fullmag_ir::FemPlanIR::default()),
            output_plan: fullmag_ir::OutputPlanIR {
                outputs: Vec::new(),
            },
            provenance: fullmag_ir::ProvenancePlanIR::default(),
        };
        let study_step = |step_id: &str,
                          kind: StudyStepKind,
                          inputs: Vec<fullmag_authoring::StudyInputPort>,
                          completion_dependencies: Vec<String>,
                          outputs: Vec<StudyOutputPort>,
                          execution_plan: Option<fullmag_ir::ExecutionPlanIR>| {
            fullmag_plan::StudyStepExecutionPlan {
                step_id: step_id.into(),
                label: step_id.into(),
                enabled: true,
                status: StudyStepLoweringStatus::Planned,
                kind,
                model: fullmag_authoring::StudyModelReference {
                    model_id: "model:test".into(),
                    version: "v1".into(),
                },
                solver_config: fullmag_authoring::StudySolverConfigReference {
                    preset_id: "solver:test".into(),
                    version: "v1".into(),
                },
                discretization: fullmag_authoring::StudyDiscretizationReference {
                    recipe_id: "mesh:test".into(),
                    version: "v1".into(),
                },
                execution_profile: fullmag_authoring::StudyExecutionProfileReference {
                    profile_id: "exec:test".into(),
                    version: "v1".into(),
                },
                until_seconds: Some(1.0e-9),
                inputs,
                completion_dependencies,
                outputs,
                acceptance: fullmag_authoring::StudyAcceptancePolicy::Converged,
                acquisition: StudyAcquisitionPolicy::Exclusive,
                execution_plan,
            }
        };
        let relax_id = "step:relax";
        let relax = study_step(
            relax_id,
            StudyStepKind::Primitive {
                stage_kind: StudyPrimitiveStageKind::Relax,
            },
            Vec::new(),
            Vec::new(),
            vec![StudyOutputPort {
                port_id: FEM_RELAX_STAGE_HANDOFF_PORT_ID.into(),
                data_kind: StudyPortDataKind::Artifact,
            }],
            Some(fem_execution_plan()),
        );
        let eigen = study_step(
            "step:eigen",
            StudyStepKind::Primitive {
                stage_kind: StudyPrimitiveStageKind::Eigenmodes,
            },
            vec![StudyInputPort {
                port_id: FEM_RELAX_STAGE_HANDOFF_PORT_ID.into(),
                data_kind: StudyPortDataKind::Artifact,
                required: true,
                source: StudyInputSource::StepOutput {
                    step_id: relax_id.into(),
                    port: FEM_RELAX_STAGE_HANDOFF_PORT_ID.into(),
                    case_id: "default".into(),
                },
            }],
            vec![relax_id.into()],
            Vec::new(),
            None,
        );
        assert!(validate_fem_eigen_relax_handoff_dependency(&eigen, &[relax.clone(), eigen.clone()]).is_ok());

        let mut missing_completion = eigen.clone();
        missing_completion.completion_dependencies.clear();
        assert!(validate_fem_eigen_relax_handoff_dependency(
            &missing_completion,
            &[relax.clone(), missing_completion.clone()]
        )
        .unwrap_err()
        .to_string()
        .contains("completion dependency"));

        let mut wrong_predecessor = relax;
        wrong_predecessor.kind = StudyStepKind::Primitive {
            stage_kind: StudyPrimitiveStageKind::Run,
        };
        assert!(validate_fem_eigen_relax_handoff_dependency(
            &eigen,
            &[wrong_predecessor, eigen.clone()]
        )
        .unwrap_err()
        .to_string()
        .contains("Relax step"));
    }

    #[test]
    fn preparation_writer_retry_retries_typed_busy_but_not_other_errors() {
        let mut typed_attempts = 0;
        let value = retry_preparation_store_writer_busy(|| {
            typed_attempts += 1;
            if typed_attempts == 1 {
                // A concurrent scheduler admission on a large FEM mesh can
                // outlast the scheduler's five-second polling window.
                std::thread::sleep(std::time::Duration::from_millis(5100));
                Err(Error::new(fullmag_session::StoreWriterBusy))
            } else {
                Ok("validated")
            }
        })
        .unwrap();
        assert_eq!(value, "validated");
        assert_eq!(typed_attempts, 2);

        let mut ordinary_attempts = 0;
        let error = retry_preparation_store_writer_busy(|| {
            ordinary_attempts += 1;
            Err::<(), _>(anyhow::anyhow!("invalid launch token"))
        })
        .unwrap_err();
        assert_eq!(ordinary_attempts, 1);
        assert!(error.to_string().contains("invalid launch token"));
    }
}
