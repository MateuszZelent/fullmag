//! Durable modal CPU/GPU execution on the shared accepted worker lifecycle.

use super::*;
use crate::accepted_fem_modal_worker as adapter;
#[path = "modal_limits.rs"]
mod modal_limits;

pub(crate) const PROGRESS_FILE: &str = "modal_eigen_progress.v1.json";
const PROGRESS_SCHEMA: &str = "fullmag.accepted_modal_eigen_progress.v1";
const PROGRESS_MAX_BYTES: usize = 64 * 1024;
const PROGRESS_WRITE_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ModalProgressFrame {
    pub schema_version: String,
    pub run_id: String,
    pub task_id: String,
    pub step_id: String,
    pub attempt_id: String,
    pub ownership_epoch: u64,
    pub sequence: u64,
    pub started_at_unix_ms: u64,
    pub written_at_unix_ms: u64,
    pub resolved_device: String,
    pub sample_count: u64,
    pub requested_modes: u64,
    pub metrics: BTreeMap<String, f64>,
}

impl ModalProgressFrame {
    pub(crate) fn validate(&self) -> Result<()> {
        if self.schema_version != PROGRESS_SCHEMA
            || self.sequence == 0
            || self.ownership_epoch == 0
            || self.started_at_unix_ms == 0
            || self.written_at_unix_ms < self.started_at_unix_ms
            || !matches!(self.resolved_device.as_str(), "cpu" | "gpu")
            || self.sample_count == 0
            || self.sample_count > (1_u64 << 53)
            || self.requested_modes > (1_u64 << 53)
            || self.metrics.len() > 128
            || self
                .metrics
                .iter()
                .any(|(key, value)| key.is_empty() || key.len() > 128 || !value.is_finite())
        {
            bail!("invalid bounded modal progress frame");
        }
        for id in [&self.run_id, &self.task_id, &self.step_id, &self.attempt_id] {
            fullmag_session::repository_path::validate_store_id(id)?;
        }
        Ok(())
    }
}

pub(crate) fn read_progress(
    store_root: &Path,
    run_id: &str,
    task_id: &str,
    step_id: &str,
    attempt_id: &str,
    epoch: u64,
) -> Result<Option<ModalProgressFrame>> {
    let path = match existing_private_attempt_output_dir_for_identity(
        &SessionStore::open_existing(store_root)?,
        run_id,
        task_id,
        attempt_id,
        epoch,
    ) {
        Ok(path) => path,
        Err(error) if is_not_found_error(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    let bytes = match fullmag_session::repository_path::read_bounded_regular_file(
        &path,
        PROGRESS_FILE,
        PROGRESS_MAX_BYTES,
    ) {
        Ok(bytes) => bytes,
        Err(error) if is_not_found_error(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    let frame: ModalProgressFrame = serde_json::from_slice(&bytes)?;
    frame.validate()?;
    if frame.run_id != run_id
        || frame.task_id != task_id
        || frame.step_id != step_id
        || frame.attempt_id != attempt_id
        || frame.ownership_epoch != epoch
    {
        bail!("modal eigen progress belongs to another worker attempt");
    }
    Ok(Some(frame))
}

fn modal_unix_now_ms() -> u64 {
    u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(u64::MAX)
    .max(1)
}

fn progress_metric_counter(metrics: &BTreeMap<String, f64>, key: &str) -> Option<u64> {
    let value = *metrics.get(key)?;
    (value.is_finite() && value >= 0.0 && value.fract() == 0.0 && value < (1_u64 << 53) as f64)
        .then_some(value as u64)
}

fn progress_phase_signature(metrics: &BTreeMap<String, f64>) -> Option<String> {
    if metrics.get("window_phase_refinement") == Some(&1.0) {
        return Some("window_phase_refinement".to_owned());
    }
    if metrics.get("window_phase_base") == Some(&1.0) {
        return Some("window_phase_base".to_owned());
    }
    if let Some((key, _)) = metrics
        .iter()
        .find(|(key, value)| key.starts_with("phase_kind:") && **value == 1.0)
    {
        return Some(key.clone());
    }
    [
        "phase_materializing_equilibrium",
        "phase_assembling_operator",
        "phase_solving_sparse_lobpcg",
        "phase_solving_dense",
        "phase_writing_artifacts",
        "phase_completed",
    ]
    .into_iter()
    .find(|key| metrics.get(*key).is_some_and(|v| *v > 0.0))
    .map(str::to_owned)
}

struct ModalProgressWriter<'a> {
    root: &'a Path,
    claim: &'a fullmag_application::TaskClaim,
    step_id: &'a str,
    resolved_device: String,
    sample_count: u64,
    requested_modes: u64,
    started_at_unix_ms: u64,
    sequence: u64,
    last_write: Option<Instant>,
    last_phase: Option<String>,
    last_sample: Option<u64>,
    last_subwindow: Option<u64>,
    last_metrics: BTreeMap<String, f64>,
}

impl<'a> ModalProgressWriter<'a> {
    fn new(
        root: &'a Path,
        claim: &'a fullmag_application::TaskClaim,
        step_id: &'a str,
        resolved_device: &str,
        sample_count: usize,
        requested_modes: u64,
    ) -> Self {
        Self {
            root,
            claim,
            step_id,
            resolved_device: resolved_device.to_owned(),
            sample_count: (sample_count.max(1)) as u64,
            requested_modes,
            started_at_unix_ms: modal_unix_now_ms(),
            sequence: 0,
            last_write: None,
            last_phase: None,
            last_sample: None,
            last_subwindow: None,
            last_metrics: BTreeMap::new(),
        }
    }

    fn write_initial(&mut self) {
        let mut metrics = BTreeMap::new();
        metrics.insert("phase_kind:starting_modal_solver".to_owned(), 1.0);
        metrics.insert("requested_modes".to_owned(), self.requested_modes as f64);
        metrics.insert("total_samples".to_owned(), self.sample_count as f64);
        if self.sample_count > 1 {
            metrics.insert("current_sample".to_owned(), 1.0);
        }
        self.write_frame(metrics);
    }

    fn write_publishing(&mut self) {
        let mut metrics = self.last_metrics.clone();
        let measured_modes = progress_metric_counter(&metrics, "computed_modes")
            .filter(|count| *count > 0);
        metrics.retain(|key, _| {
            !key.starts_with("phase_kind:")
                && !key.starts_with("phase_")
                && !key.starts_with("window_phase_")
                && !key.starts_with("residual_source:")
                && !key.starts_with("linear_")
                && key != "max_linear_iterations"
                && key != "current_subwindow"
                && key != "total_subwindows"
                && key != "subwindow_elapsed_seconds"
                && key != "computed_modes"
                && key != "candidate_modes"
                && key != "residual"
        });
        if let Some(count) = measured_modes {
            metrics.insert("computed_modes".to_owned(), count as f64);
        }
        metrics.insert("phase_kind:publishing_artifacts".to_owned(), 1.0);
        metrics.insert("percent".to_owned(), 95.0);
        metrics
            .entry("requested_modes".to_owned())
            .or_insert(self.requested_modes as f64);
        metrics
            .entry("total_samples".to_owned())
            .or_insert(self.sample_count as f64);
        self.write_frame(metrics);
    }

    fn observe(&mut self, update: fullmag_runner::StepUpdate) -> StepAction {
        let raw_metrics = match update.stats.solver_progress.as_ref() {
            Some(fullmag_quantities::SolverProgress::FemEigen { metrics }) => Some(metrics),
            None => update.stats.per_object_scalars.get("fem_eigen_progress"),
        };
        let Some(raw_metrics) = raw_metrics else {
            return StepAction::Continue;
        };
        let mut metrics: BTreeMap<String, f64> = raw_metrics
            .iter()
            .filter(|(k, v)| !k.is_empty() && k.len() <= 128 && v.is_finite())
            .take(128)
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        if metrics.is_empty() {
            return StepAction::Continue;
        }
        // Reserve 95% for publication and 100% strictly for durable completion.
        if let Some(percent) = metrics.get_mut("percent") {
            *percent = percent.clamp(0.0, 100.0) * 0.94;
        }
        if !metrics.contains_key("total_samples") && metrics.len() < 128 {
            metrics.insert("total_samples".to_owned(), self.sample_count as f64);
        }
        let phase = progress_phase_signature(&metrics);
        let sample = progress_metric_counter(&metrics, "current_sample");
        let subwindow = progress_metric_counter(&metrics, "current_subwindow");
        let is_transition = phase != self.last_phase
            || sample != self.last_sample
            || subwindow != self.last_subwindow
            || metrics.get("phase_completed") == Some(&1.0);
        if !is_transition
            && self
                .last_write
                .is_some_and(|time| time.elapsed() < PROGRESS_WRITE_INTERVAL)
        {
            return StepAction::Continue;
        }
        self.write_frame(metrics);
        StepAction::Continue
    }

    fn write_frame(&mut self, metrics: BTreeMap<String, f64>) {
        let result = (|| -> Result<()> {
            let next_sequence = self
                .sequence
                .checked_add(1)
                .context("modal progress sequence overflow")?;
            let written_at_unix_ms = modal_unix_now_ms().max(self.started_at_unix_ms);
            let frame = ModalProgressFrame {
                schema_version: PROGRESS_SCHEMA.into(),
                run_id: self.claim.run_id.as_str().into(),
                task_id: self.claim.task_id.as_str().into(),
                step_id: self.step_id.into(),
                attempt_id: self.claim.attempt_id.as_str().into(),
                ownership_epoch: self.claim.ownership_epoch.value(),
                sequence: next_sequence,
                started_at_unix_ms: self.started_at_unix_ms,
                written_at_unix_ms,
                resolved_device: self.resolved_device.clone(),
                sample_count: self.sample_count,
                requested_modes: self.requested_modes,
                metrics: metrics.clone(),
            };
            frame.validate()?;
            let bytes = serde_json::to_vec(&frame)?;
            if bytes.len() > PROGRESS_MAX_BYTES {
                bail!("modal eigen progress exceeds its read bound");
            }
            write_live_file_atomically(self.root, PROGRESS_FILE, &bytes)?;
            self.sequence = next_sequence;
            self.last_write = Some(Instant::now());
            self.last_phase = progress_phase_signature(&metrics);
            self.last_sample = progress_metric_counter(&metrics, "current_sample");
            self.last_subwindow = progress_metric_counter(&metrics, "current_subwindow");
            self.last_metrics = metrics;
            Ok(())
        })();
        if let Err(error) = result {
            tracing::warn!(%error, "modal eigen progress publication failed");
        }
    }
}

pub(crate) fn execute(
    store: &SessionStore,
    accepted: &fullmag_runtime_control::AcceptedStudySnapshot,
    start: &fullmag_application::WorkerCommandEnvelope,
    step: &AcceptedWorkerStep,
    study_step: &fullmag_authoring::StudyStep,
    case_id: &str,
    interrupt: Option<&AtomicBool>,
) -> Result<AcceptedRunnerExecution> {
    let identity = worker_execution_receipt_identity(start, step, case_id)?;
    let session_id = accepted
        .run
        .specification
        .parameters
        .pointer("/live_workspace/session_id")
        .and_then(serde_json::Value::as_str)
        .context("accepted FEM modal result needs its immutable Live session binding")?;
    let artifact_identity = fullmag_runner::eigen::FrequencyDomainArtifactIdentity::try_new(
        session_id,
        step.claim.run_id.as_str(),
        &step.step_id,
        format!(
            "runtime:modal:{}:epoch-{}",
            step.claim.attempt_id.as_str(),
            step.claim.ownership_epoch.value(),
        ),
    )?;
    let prepared = if step.execution_plan.backend_plan.bdmm_eigen().is_some() {
        adapter::prepare_bdmm(store, accepted, step, study_step, case_id, artifact_identity)?
    } else {
        let runtime = resolve_accepted_fem_runtime(store, step)?;
        adapter::prepare(store, accepted, step, study_step, case_id, &runtime, artifact_identity)?
    };
    let recover = |attempt: PathBuf| -> Result<AcceptedRunnerExecution> {
        let current = retry_worker_claim_store_busy(
            store,
            step.claim.run_id.as_str(),
            step.claim.task_id.as_str(),
            || {
                fullmag_runtime_control::load_current_task_claim(
                    store,
                    &step.claim.run_id,
                    step.claim.task_id.as_str(),
                )
            },
        )?;
        if !step.claim.is_same_or_renewed_by(&current) {
            bail!("FEM modal recovery belongs to a stale claim");
        }
        refuse_known_prelaunch_failure(&attempt, &identity)?;
        let result = recover_completed_worker_execution(
            store,
            &attempt,
            &identity,
            &study_step.outputs,
            prepared.storage_bytes,
            None,
            None,
        )?;
        if result.accepted_state_ref.is_some()
            || result.observation_source.is_some()
            || result.terminal_stats.is_some()
            || result.completion.is_some()
            || result.completed_step_count != prepared.sample_count()
            || result.outputs.len() != 1
        {
            bail!("modal completion cannot carry a magnetic state or an incomplete k path");
        }
        if result.outputs[0].codec_id == fullmag_application::MODAL_EIGEN_MANIFEST_CODEC_ID {
            adapter::validate_manifest_v2_output(
                store,
                &result.outputs[0],
                &prepared.publish_context(),
            )?;
            if let Err(error) = modal_limits::record_publication(
                store,
                &step.claim,
                session_id,
                &result.outputs[0],
                None,
            ) {
                tracing::warn!(%error, "could not recover modal publication limit notice");
            }
        } else {
            adapter::restore_published_closure(
                &result.outputs[0],
                &prepared,
                &attempt.join("analysis"),
            )?;
        }
        Ok(result)
    };
    match existing_private_attempt_output_dir(store, &step.claim) {
        Ok(attempt) => return recover(attempt),
        Err(error) if is_not_found_error(&error) => {}
        Err(error) => return Err(error).context("inspect accepted FEM modal attempt"),
    }
    crate::accepted_project_storage::AcceptedProjectStorage::preflight(
        &prepared.problem,
        store,
        &step.claim,
        &step.step_id,
    )?;
    let storage_demands = if prepared.problem.problem_meta.runtime_metadata.contains_key("output_storage") {
        crate::accepted_project_storage::AcceptedProjectStorage::modal_storage_demands(
            &prepared.problem,
            store,
            &step.step_id,
            prepared.estimated_generation_bytes,
            prepared.estimated_generation_bytes,
        )?
    } else {
        adapter::aggregate_storage_demands_per_fs(
            &[(store.root(), prepared.estimated_generation_bytes.saturating_mul(2))],
            0,
        )?
    };
    if !modal_limits::preflight(
        store,
        &step.claim,
        session_id,
        &prepared,
        &storage_demands,
        super::captured_source_bytes_for_first_task(accepted, &step.step_id),
        interrupt,
    )? {
        return Ok(AcceptedRunnerExecution {
            status: RunStatus::Cancelled,
            completed_step_count: 0,
            outputs: Vec::new(),
            attempt_output_dir: store.root().to_path_buf(),
            recovered_from_receipt: false,
            accepted_state_ref: None,
            observation_source: None,
            terminal_publication: None,
            terminal_stats: None,
            completion: None,
        });
    }
    let attempt =
        match retry_store_writer_busy(|| create_private_attempt_output_dir(store, &step.claim)) {
            Ok(path) => path,
            Err(error) => match existing_private_attempt_output_dir(store, &step.claim) {
                Ok(path) => return recover(path),
                Err(_) => return Err(error).context("reserve FEM modal attempt"),
            },
        };
    write_immutable_attempt_receipt(
        &attempt,
        WORKER_EXECUTION_STARTED_RECEIPT,
        &WorkerExecutionStartedReceipt {
            identity: identity.clone(),
        },
    )?;
    let mut storage = prepare_accepted_project_storage(
        &prepared.problem,
        store,
        accepted,
        step,
        &identity,
        &attempt,
    )?;
    let execution: Result<AcceptedRunnerExecution> = (|| {
        let native_root = storage
            .as_ref()
            .map(|storage| storage.data_root())
            .unwrap_or(&attempt);
        let mut progress = ModalProgressWriter::new(
            &attempt,
            &step.claim,
            &step.step_id,
            prepared.resolved_device(),
            prepared.sample_count(),
            prepared.requested_modes(),
        );
        progress.write_initial();
        let started_at = Instant::now();
        let output = adapter::execute(
            store,
            &prepared,
            native_root,
            interrupt,
            |event| match event {
                adapter::ModalExecutionProgressEvent::Step(update) => progress.observe(update),
                adapter::ModalExecutionProgressEvent::Publishing => {
                    progress.write_publishing();
                    StepAction::Continue
                }
            },
        )?;
        let (status, completed_step_count, outputs) = match output {
            Some(output) => (RunStatus::Completed, prepared.sample_count(), vec![output]),
            None => (RunStatus::Cancelled, 0, Vec::new()),
        };
        if status == RunStatus::Completed {
            let post_cas_result: Result<()> = (|| {
                if let Some(storage) = &mut storage {
                    storage.finish(true, &attempt)?;
                }
                persist_completed_worker_execution(
                    store,
                    &attempt,
                    &identity,
                    &study_step.outputs,
                    status,
                    completed_step_count,
                    &outputs,
                    None,
                    None,
                    None,
                    None,
                )?;
                if outputs[0].codec_id == fullmag_application::MODAL_EIGEN_MANIFEST_CODEC_ID {
                    // Recording a policy notice is separate from the durable
                    // completion barrier. A failed notice must preserve the solved output.
                    if let Err(error) = modal_limits::record_publication(
                        store,
                        &step.claim,
                        session_id,
                        &outputs[0],
                        Some(started_at.elapsed()),
                    ) {
                        tracing::warn!(%error, "could not record modal publication limit notice");
                    }
                } else {
                    adapter::restore_published_closure(
                        &outputs[0],
                        &prepared,
                        &attempt.join("analysis"),
                    )?;
                }
                Ok(())
            })();
            if let Err(err) = post_cas_result {
                let _ = retry_store_writer_busy(|| {
                    adapter::release_unpublished_modal_publication_pins_for_outputs(store, &outputs)
                });
                return Err(err);
            }
        }
        Ok(AcceptedRunnerExecution {
            status,
            completed_step_count,
            outputs,
            attempt_output_dir: attempt.clone(),
            recovered_from_receipt: false,
            accepted_state_ref: None,
            observation_source: None,
            terminal_publication: None,
            terminal_stats: None,
            completion: None,
        })
    })();
    if let Some(storage) = &mut storage {
        match &execution {
            Ok(result) if result.status == RunStatus::Cancelled => {
                storage.note_outcome("cancelled", None)
            }
            Err(error) => storage.note_outcome("failed", Some(format!("{error:#}"))),
            _ => {}
        }
        storage.finish(
            execution
                .as_ref()
                .is_ok_and(|r| r.status == RunStatus::Completed),
            &attempt,
        )?;
    }
    execution
}

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_application::{
        decode_modal_eigen_manifest_v2, DurableWorkerCoordinator, ProjectId, ProjectSnapshot,
        RequestedExecution, ResourceBudget, ResourceKind, ResourceLease, RunSpecification,
        ScientificAssessment, StudyId, StudyReference, TaskId, TaskRecord, WorkerCommand,
        WorkerCoordinator, WorkerEvent, WorkerEventEnvelope, MODAL_EIGEN_MANIFEST_CODEC_ID,
        MODAL_EIGEN_MANIFEST_CODEC_VERSION, MODAL_EIGEN_OUTPUT_PORT, WORKER_PROTOCOL_SCHEMA,
    };
    use fullmag_authoring::{StudyPlan, STUDY_PLAN_SCHEMA_VERSION};
    use fullmag_ir::{BackendTarget, ProblemIR};
    use fullmag_plan::{StudyProblemCatalog, StudyProblemCatalogEntry};
    use fullmag_runner::artifact_generation::{self, PublicationOwner};
    use fullmag_runner::eigen::FrequencyDomainArtifactIdentity;
    use fullmag_session::{
        FmsCoordinatorWatermark, FmsResourceBudget, FmsResourceKind, FmsResourceLease,
        FmsResourceLeaseState, FmsRunCatalog, FmsRunIntent, FmsTaskCatalogEntry, FmsTaskReadiness,
        FMS_RESOURCE_LEASE_SCHEMA, FMS_RUN_CATALOG_SCHEMA,
    };
    use serde_json::json;

    fn eigen_problem_ir() -> ProblemIR {
        let mut ir = ProblemIR::bootstrap_example();
        ir.backend_policy.requested_backend = BackendTarget::Fem;
        ir.backend_policy.execution_precision = fullmag_ir::ExecutionPrecision::Double;
        ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Strict;
        ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
            fdm: Some(fullmag_ir::FdmHintsIR {
                cell: [2e-9, 2e-9, 5e-9],
                default_cell: None,
                per_magnet: None,
                demag: None,
                boundary_correction: None,
                boundary_phi_floor: None,
                boundary_delta_min: None,
                projection_policy: None,
            }),
            fem: Some(fullmag_ir::FemHintsIR {
                geometry_order: None,
                p2_formulation: None,
                gpu_bb_preconditioner: None,
                order: 1,
                hmax: 2e-9,
                mesh: Some("meshes/unit_tet.msh".to_string()),
                demag_solver_policy: None,
            }),
            hybrid: None,
        });
        ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
            fdm_grid_assets: vec![],
            fem_mesh_assets: vec![fullmag_ir::FemMeshAssetIR {
                geometry_name: "strip".to_string(),
                mesh_source: Some("meshes/unit_tet.msh".to_string()),
                mesh: Some(fullmag_ir::MeshIR {
                    quadratic_geometry: None,
                    mesh_name: "strip".to_string(),
                    nodes: vec![
                        [0.0, 0.0, 0.0],
                        [1.0, 0.0, 0.0],
                        [0.0, 1.0, 0.0],
                        [0.0, 0.0, 1.0],
                    ],
                    cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
                    element_markers: vec![1],
                    facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
                    boundary_markers: vec![1],
                    periodic_boundary_pairs: Vec::new(),
                    periodic_node_pairs: Vec::new(),
                    per_domain_quality: std::collections::HashMap::new(),
                }),
            }],
            fem_domain_mesh_asset: None,
        });
        ir.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
        ir.study = fullmag_ir::StudyIR::Eigenmodes {
            dynamics: ir.study.dynamics().clone(),
            operator: fullmag_ir::EigenOperatorConfigIR {
                kind: fullmag_ir::EigenOperatorIR::LinearizedLlg,
                include_demag: false,
            },
            count: 2,
            target: fullmag_ir::EigenTargetIR::Lowest,
            equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
            k_sampling: Some(fullmag_ir::KSamplingIR::Single {
                k_vector: [0.0, 0.0, 0.0],
            }),
            bias_field_sweep: None,
            normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
            damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
            spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
            magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
            mode_tracking: None,
            include_mechanics: false,
            equilibrium_mechanics: None,
            mechanical_damping_policy: None,
            sampling: fullmag_ir::SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: vec![
                    fullmag_ir::OutputIR::EigenSpectrum {
                        quantity: "eigenfrequency".to_string(),
                        scope: None,
                        fourier_projection: None,
                    },
                    fullmag_ir::OutputIR::EigenMode {
                        field: "mode".to_string(),
                        all_modes: true,
                        indices: vec![],
                        branches: vec![],
                        sample_selector: None,
                        profile: fullmag_ir::ModalStorageProfileIR::Scientific,
                        legacy_export: false,
                    },
                ],
            },
        };
        ir
    }

    fn pin_file_hashes(store: &SessionStore) -> BTreeSet<String> {
        let pins_dir = store.root().join("objects/pins");
        if !pins_dir.exists() {
            return BTreeSet::new();
        }
        std::fs::read_dir(pins_dir)
            .unwrap()
            .map(|entry| {
                let name = entry.unwrap().file_name().into_string().unwrap();
                let stem = name.strip_suffix(".json").unwrap();
                stem.split('.').next().unwrap().to_owned()
            })
            .collect()
    }

    #[test]
    fn streaming_modal_publication_v2_ingests_files_via_put_file_dedups_and_skips_analysis_unpack() {
        exercise_streaming_modal_publication(false);
    }

    #[test]
    #[ignore = "streams and verifies more than 2 GiB of logical modal members"]
    fn approves_streamed_modal_result_over_two_gib_without_losing_cas_members() {
        exercise_streaming_modal_publication(true);
    }

    const SPARSE_MEMBER_BYTES: u64 = 128 * 1024 * 1024;
    const SPARSE_MEMBER_COUNT: usize = 17;

    fn add_sparse_members(
        root: &Path,
        original: fullmag_session::frequency_domain_artifact_generation::GenerationCommit,
    ) -> fullmag_session::frequency_domain_artifact_generation::GenerationCommit {
        use fullmag_session::frequency_domain_artifact_generation as generation;
        let payload = root.join("large-modal-test-member");
        std::fs::File::create(&payload).unwrap().set_len(SPARSE_MEMBER_BYTES).unwrap();
        let member = generation::hash_file_with_budget(&payload, SPARSE_MEMBER_BYTES).unwrap();

        let mut content = original.content.clone();
        let new_paths: Vec<_> = (0..SPARSE_MEMBER_COUNT)
            .map(|index| format!("eigen/large-budget-test/chunk-{index:02}.bin"))
            .collect();
        for path in &new_paths {
            content.members.insert(path.clone(), member.clone());
        }
        let commit = generation::GenerationCommit {
            generation_id: generation::generation_id(&content).unwrap(),
            content,
        };
        let parent = root.join(generation::GENERATION_DIRECTORY);
        let source = parent.join(original.generation_id.strip_prefix("sha256:").unwrap());
        let target = parent.join(commit.generation_id.strip_prefix("sha256:").unwrap());
        for path in original.content.members.keys() {
            let path_in_target = target.join(path);
            std::fs::create_dir_all(path_in_target.parent().unwrap()).unwrap();
            std::fs::hard_link(source.join(path), path_in_target).unwrap();
        }
        for path in &new_paths {
            let path_in_target = target.join(path);
            std::fs::create_dir_all(path_in_target.parent().unwrap()).unwrap();
            std::fs::hard_link(&payload, path_in_target).unwrap();
        }
        std::fs::write(root.join(generation::IMMUTABLE_COMMIT_PATH),
            serde_json::to_vec_pretty(&commit).unwrap()).unwrap();
        commit
    }

    fn exercise_streaming_modal_publication(large: bool) {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path().join("store")).unwrap();
        let step_id = "eigen";
        let study: StudyPlan = serde_json::from_value(json!({
            "schema_version": STUDY_PLAN_SCHEMA_VERSION,
            "study_id": "modal-streaming-study",
            "revision": 1,
            "steps": [{
                "step_id": step_id,
                "label": step_id,
                "kind": {"kind": "primitive", "stage_kind": "eigenmodes"},
                "model": {"model_id": "m", "version": "v1"},
                "solver_config": {"preset_id": "s", "version": "v1"},
                "discretization": {"recipe_id": "d", "version": "v1"},
                "execution_profile": {"profile_id": "e", "version": "v1"},
                "inputs": [],
                "outputs": [{"port_id": MODAL_EIGEN_OUTPUT_PORT, "data_kind": "artifact"}],
                "acceptance": {"kind": "any"},
                "acquisition": "exclusive",
                "completion_dependencies": []
            }]
        }))
        .unwrap();
        let catalog = StudyProblemCatalog::from_entries(
            &study,
            vec![StudyProblemCatalogEntry::from_step(&study.steps[0], eigen_problem_ir())],
        )
        .unwrap();
        let definition_ref = store.cas().put(b"{}").unwrap();
        let study_ref = store
            .cas()
            .put(&study.canonical_json_bytes().unwrap())
            .unwrap();
        let catalog_ref = store
            .cas()
            .put(&fullmag_session::canonical_json_bytes(
                &serde_json::to_value(&catalog).unwrap(),
            ))
            .unwrap();
        let specification = RunSpecification::new(
            ProjectSnapshot {
                project_id: ProjectId::new(),
                definition_revision: 1,
                definition_sha256: definition_ref.clone(),
            },
            StudyReference {
                study_id: StudyId::parse("modal-streaming-study").unwrap(),
                plan_version: STUDY_PLAN_SCHEMA_VERSION.into(),
                plan_sha256: study_ref.clone(),
            },
            catalog_ref.clone(),
            json!({}),
            RequestedExecution {
                backend: "fem".into(),
                device: "cpu".into(),
                precision: "double".into(),
                mode: "strict".into(),
                minimum_resources: Some(fullmag_application::RequestedResourceBudget {
                    cpu_millis: 100,
                    memory_bytes: 64 * 1024 * 1024,
                    gpu_memory_bytes: 0,
                    storage_bytes: 64 * 1024 * 1024,
                }),
            },
        );
        let run_id = specification.run_id.as_str().to_owned();
        let mut intent = FmsRunIntent::new(
            &run_id,
            "modal-streaming-fixture",
            serde_json::to_value(&specification).unwrap(),
        );
        intent.definition_object_ref = Some(definition_ref);
        intent.study_object_ref = Some(study_ref);
        intent.study_catalog_object_ref = Some(catalog_ref);
        store.commit_run_intent(&intent).unwrap();
        let accepted = fullmag_runtime_control::load_accepted_study_snapshot(
            &store,
            &specification.run_id,
            &specification.snapshot.project_id,
        )
        .unwrap();

        let mut task = TaskRecord::new(
            specification.run_id.clone(),
            fullmag_application::study_task_input_fingerprint(
                &specification,
                &accepted.lowered.steps[0],
            )
            .unwrap(),
        )
        .unwrap();
        task.task_id =
            TaskId::parse(fullmag_session::task_id_for_study_step(&run_id, step_id).unwrap())
                .unwrap();
        task.queue().unwrap();
        let claim = task
            .claim(
                ResourceLease::new(
                    "cpu-modal-stream",
                    ResourceKind::Cpu,
                    ResourceBudget {
                        cpu_millis: 100,
                        memory_bytes: 64 * 1024 * 1024,
                        gpu_memory_bytes: 0,
                        storage_bytes: 64 * 1024 * 1024,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        let now = chrono::Utc::now();
        store
            .commit_run_catalog(&FmsRunCatalog {
                schema_version: FMS_RUN_CATALOG_SCHEMA.into(),
                run_id: run_id.clone(),
                revision: 1,
                updated_at: now,
                tasks: vec![FmsTaskCatalogEntry {
                    task_id: task.task_id.as_str().into(),
                    input_fingerprint: task.input_fingerprint.clone(),
                    lifecycle: fullmag_session::FmsTaskLifecycle::Preparing,
                    readiness: FmsTaskReadiness::Ready,
                    observation: None,
                    attempt_id: Some(claim.attempt_id.as_str().into()),
                    ownership_epoch: Some(claim.ownership_epoch.value()),
                    resolved_input_fingerprint: None,
                    artifact_ids: vec![],
                    resource_id: Some(claim.lease.resource_id.clone()),
                    coordinator_watermark: Some(FmsCoordinatorWatermark::default()),
                    coordinator_genesis: None,
                }],
            })
            .unwrap();
        let lease = FmsResourceLease {
            schema_version: FMS_RESOURCE_LEASE_SCHEMA.into(),
            resource_id: claim.lease.resource_id.clone(),
            kind: FmsResourceKind::Cpu,
            budget: FmsResourceBudget {
                cpu_millis: 100,
                memory_bytes: 64 * 1024 * 1024,
                gpu_memory_bytes: 0,
                storage_bytes: 64 * 1024 * 1024,
            },
            run_id: run_id.clone(),
            task_id: claim.task_id.as_str().into(),
            attempt_id: claim.attempt_id.as_str().into(),
            ownership_epoch: claim.ownership_epoch.value(),
            lease_token: claim.lease.lease_token.as_str().into(),
            state: FmsResourceLeaseState::Active,
            acquired_at: now,
            heartbeat_at: now,
            heartbeat_sequence: 0,
            released_at: None,
            host_launch_binding: None,
        };
        store.commit_resource_lease(&lease).unwrap();
        let mut coordinator =
            DurableWorkerCoordinator::new(WorkerCoordinator::new(task, claim.clone()).unwrap());
        fullmag_runtime_control::commit_coordinator_genesis(&store, &coordinator.checkpoint())
            .unwrap();
        coordinator
            .commit_command(WorkerCommand::Start, None, |transition| {
                fullmag_runtime_control::commit_transition(&store, transition)
                    .map(|_| ())
                    .map_err(|error| {
                        fullmag_application::CoordinatorError::Invalid(format!("{error:#}"))
                    })
            })
            .unwrap();
        let send_event = |coordinator: &mut DurableWorkerCoordinator, sequence: u64, ev| {
            let envelope = WorkerEventEnvelope {
                schema_version: WORKER_PROTOCOL_SCHEMA.into(),
                message_id: format!("modal-v2-ev-{sequence}"),
                sequence,
                claim: coordinator.checkpoint().claim.identity(),
                event: ev,
            };
            coordinator
                .commit_event(envelope, |transition| {
                    fullmag_runtime_control::commit_transition(&store, transition)
                        .map(|_| ())
                        .map_err(|error| {
                            fullmag_application::CoordinatorError::Invalid(format!("{error:#}"))
                        })
                })
                .unwrap();
        };
        send_event(&mut coordinator, 1, WorkerEvent::Started);

        let session_id = "simulation-modal-v2-test";
        {
            let transaction = store.read_transaction().unwrap();
            let claim = coordinator.checkpoint().claim.identity();
            crate::resource_limit_approval::validate_preflight_claim_readonly(
                &store, &transaction, &claim,
            ).expect("preflight claim validation must reuse the held read transaction");
        }
        let runtime_id = format!(
            "runtime:modal:{}:epoch-{}",
            claim.attempt_id.as_str(),
            claim.ownership_epoch.value()
        );
        let artifact_identity = FrequencyDomainArtifactIdentity::try_new(
            session_id,
            &run_id,
            step_id,
            &runtime_id,
        )
        .unwrap();
        let context = adapter::ModalManifestPublishContext {
            bdmm_basis: None,
            fem_bdmm_header: None,
            identity: artifact_identity,
            task_id: claim.task_id.as_str().to_owned(),
            attempt_id: claim.attempt_id.as_str().to_owned(),
            ownership_epoch: claim.ownership_epoch.value(),
            case_id: "default".to_owned(),
            samples: vec![[0.0, 0.0, 0.0]],
            resolved_device: Some("cpu".to_owned()),
        };

        let attempt = create_private_attempt_output_dir(&store, &claim).unwrap();
        let receipt_identity = WorkerExecutionReceiptIdentity {
            schema_version: WORKER_EXECUTION_RECEIPT_SCHEMA.into(),
            claim: claim.clone(),
            start_message_id: "start-modal-v2".into(),
            start_sequence: 1,
            case_id: "default".into(),
            plan_fingerprint: "c".repeat(64),
        };
        write_immutable_attempt_receipt(
            &attempt,
            WORKER_EXECUTION_STARTED_RECEIPT,
            &WorkerExecutionStartedReceipt {
                identity: receipt_identity.clone(),
            },
        )
        .unwrap();

        // Construct an immutable generation on disk with duplicate vector.bin + zarr 0.0.0.
        let shared_field_bytes = vec![0x5a_u8; 8192];
        let potential_bytes = vec![0x3c_u8; 4096];
        let manifest_json = serde_json::to_vec(&json!({
            "schema_version": "frequency_domain_manifest.v1",
            "study_product": "modal_eigen",
            "scope_id": "scope:modal-eigen",
            "session_id": session_id,
            "run_id": run_id,
            "stage_id": step_id,
            "stage_kind": "eigenmodes",
            "runtime_id": runtime_id,
            "requested_execution": {
                "backend": "fem",
                "device": "cpu",
                "precision": "double",
                "operator": "full_2x2",
                "execution_mode": "strict",
            },
            "resolved_execution": {
                "device": "cpu",
            },
        }))
        .unwrap();
        let solver_diag_json = serde_json::to_vec(&json!({
            "schema_version": "eigen_solver_diagnostics.v1",
            "converged": true,
            "accepted_mode_count": 1,
        }))
        .unwrap();
        let spectrum_json = serde_json::to_vec(&json!({
            "schema_version": "eigen_spectrum.v2",
            "samples": [{
                "sample_index": 0,
                "k_vector": [0.0, 0.0, 0.0],
                "modes": [{"mode_index": 0, "frequency_hz": 1.25e9, "residual_relative_l2": 1.0e-11}]
            }]
        }))
        .unwrap();
        let owner = PublicationOwner {
            run_id: run_id.clone(),
            stage_id: step_id.into(),
            stage_kind: "eigenmodes".into(),
        };
        let commit = artifact_generation::publish_immutable(
            &attempt,
            Some(owner),
            vec![
                ("frequency_domain/manifest.v1.json".into(), manifest_json),
                ("eigen/diagnostics/solver.v1.json".into(), solver_diag_json),
                ("eigen/spectrum.v2.json".into(), spectrum_json),
                (
                    "eigen/mode_fields/sample_0000/mode_0000/vector.bin".into(),
                    shared_field_bytes.clone(),
                ),
                (
                    "eigen/mode_fields/sample_0000/mode_0000.zarr/0.0.0".into(),
                    shared_field_bytes.clone(),
                ),
                (
                    "eigen/mode_fields/sample_0000/mode_0000/potential.bin".into(),
                    potential_bytes,
                ),
                ("metadata.json".into(), br#"{"material_field_assets":[]}"#.to_vec()),
            ],
        )
        .unwrap();

        let commit = if large { add_sparse_members(&attempt, commit) } else { commit };
        let pins_before_modal = pin_file_hashes(&store);
        let output = adapter::publish_streaming_manifest_v2(&store, &context, &attempt, None)
            .unwrap();
        assert_eq!(output.port_id, MODAL_EIGEN_OUTPUT_PORT);
        assert_eq!(output.codec_id, MODAL_EIGEN_MANIFEST_CODEC_ID);
        assert_eq!(output.codec_version, MODAL_EIGEN_MANIFEST_CODEC_VERSION);
        assert!(
            output.bytes.len() < 64 * 1024,
            "manifest v2 payload must stay lightweight (< 64 KiB), got {}",
            output.bytes.len()
        );

        let manifest = decode_modal_eigen_manifest_v2(&output.bytes).unwrap();
        assert_eq!(manifest.generation_id, commit.generation_id);
        assert_eq!(manifest.member_count as usize, 7 + if large { SPARSE_MEMBER_COUNT } else { 0 });
        assert!(
            manifest.unique_cas_bytes < manifest.logical_bytes,
            "duplicate vector.bin + zarr 0.0.0 must deduplicate CAS bytes: unique={} logical={}",
            manifest.unique_cas_bytes,
            manifest.logical_bytes
        );
        assert_eq!(
            manifest.logical_bytes - manifest.unique_cas_bytes,
            shared_field_bytes.len() as u64
                + if large { SPARSE_MEMBER_BYTES * (SPARSE_MEMBER_COUNT as u64 - 1) } else { 0 }
        );
        for member in manifest.members.values() {
            assert_eq!(
                store.cas().verified_length(&member.object_ref).unwrap(),
                Some(member.byte_length)
            );
        }

        let validated = adapter::validate_manifest_v2_output(&store, &output, &context).unwrap();
        assert_eq!(validated, manifest);

        // Persist and recover completed execution without creating attempt/analysis/.
        let declared_outputs = &accepted.study.steps[0].outputs;
        persist_completed_worker_execution(
            &store,
            &attempt,
            &receipt_identity,
            declared_outputs,
            RunStatus::Completed,
            1,
            std::slice::from_ref(&output),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let recovered = recover_completed_worker_execution(
            &store,
            &attempt,
            &receipt_identity,
            declared_outputs,
            claim.lease.budget.storage_bytes,
            None,
            None,
        )
        .unwrap();
        assert_eq!(recovered.outputs, vec![output.clone()]);
        assert!(
            !attempt.join("analysis").exists(),
            "v2 modal publication must not unpack attempt/analysis/"
        );

        // Before catalog/SolutionSet publication, ingested members hold temporary CAS pins.
        let pins_before_commit = pin_file_hashes(&store);
        for member in manifest.members.values() {
            assert!(pins_before_commit.contains(&member.object_ref));
        }

        // Durable catalog + SolutionSet commit + pin retirement.
        send_event(&mut coordinator, 2, WorkerEvent::Completing);
        let active_claim = coordinator.checkpoint().claim.clone();
        let published = fullmag_runtime_control::publish_study_outputs(
            &store,
            &accepted,
            &active_claim,
            step_id,
            &recovered.outputs,
            None,
            None,
        )
        .unwrap();
        adapter::release_modal_publication_pins_for_outputs(
            &store,
            active_claim.run_id.as_str(),
            &published,
            active_claim.task_id.as_str(),
            active_claim.attempt_id.as_str(),
            active_claim.ownership_epoch.value(),
            &recovered.outputs,
        )
        .unwrap();

        assert!(
            store.gc_preview().unwrap().candidates.is_empty(),
            "no live member or manifest CAS object may be a GC candidate"
        );
        let pins_after_commit = pin_file_hashes(&store);
        let manifest_object_ref = fullmag_application::study_artifact_content_sha256(&output.bytes);
        assert!(
            !pins_after_commit.contains(&manifest_object_ref),
            "modal manifest CAS pin must be retired after catalog commit"
        );
        for member in manifest.members.values() {
            assert!(
                !pins_after_commit.contains(&member.object_ref),
                "modal member CAS pin {} must be retired after catalog commit",
                member.object_ref
            );
        }
        assert_eq!(
            pins_after_commit, pins_before_modal,
            "all temporary member/manifest/study-output-manifest CAS pins must be retired after catalog commit"
        );

        if large {
            use crate::resource_limit_approval::{
                decide_limit_approval, find_limit_approval_binding, list_limit_approvals,
                workspace_limit_database, LimitApprovalStatus, LimitDecisionAction,
            };
            assert!(manifest.logical_bytes > fullmag_application::MODAL_EIGEN_BUNDLE_MAX_BYTES as u64);
            assert!(manifest.unique_cas_bytes < 256 * 1024 * 1024);
            modal_limits::record_publication(
                &store,
                &active_claim,
                &context.identity.session_id,
                &output,
                Some(Duration::ZERO),
            )
            .unwrap();
            let db = workspace_limit_database(&store).unwrap();
            let records = list_limit_approvals(&db, &context.identity.session_id, &active_claim.run_id).unwrap();
            let notice = records.first().unwrap();
            assert_eq!(notice.status, LimitApprovalStatus::AwaitingLimitConfirmation);
            assert_eq!(notice.warnings[0].required_value, manifest.logical_bytes);
            let binding = find_limit_approval_binding(
                &db, &context.identity.session_id, &active_claim.run_id, &notice.id,
            ).unwrap();
            assert_eq!(binding.generation_id.as_deref(), Some(manifest.generation_id.as_str()));
            let approved = decide_limit_approval(
                &db, &binding, &notice.id, notice.revision, LimitDecisionAction::ContinueOnce,
            ).unwrap();
            assert_eq!(approved.resource.status, LimitApprovalStatus::Approved);
            assert!(store.gc_preview().unwrap().candidates.is_empty());
            assert_eq!(store.cas().get(&manifest_object_ref).unwrap(), Some(output.bytes.clone()));
        }

        // Complete task & release lease, delete run, and verify full CAS reclamation.
        send_event(
            &mut coordinator,
            3,
            WorkerEvent::Completed {
                assessment: ScientificAssessment::Unassessed,
            },
        );
        store.release_resource_lease(&lease).unwrap();
        store.delete_terminal_run(&run_id, false).unwrap();

        let gc_after_delete = store.gc_preview().unwrap();
        assert!(gc_after_delete.candidates.contains(&manifest_object_ref));
        for member in manifest.members.values() {
            assert!(
                gc_after_delete.candidates.contains(&member.object_ref),
                "deleted run member {} should become GC candidate",
                member.object_ref
            );
        }
        assert!(store.gc_apply(store.root(), &gc_after_delete).unwrap() >= 7);
    }

    #[test]
    fn legacy_v1_modal_bundle_receipt_still_recovers_and_restores_analysis_closure() {
        use fullmag_application::{
            encode_modal_eigen_bundle, MODAL_EIGEN_BUNDLE_CODEC_ID,
            MODAL_EIGEN_BUNDLE_CODEC_VERSION, MODAL_EIGEN_BUNDLE_MAX_BYTES,
        };
        use fullmag_authoring::{StudyOutputPort, StudyPortDataKind};

        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path().join("store")).unwrap();
        let run_id = "run-modal-v1-legacy";
        let step_id = "eigen";
        let mut task = TaskRecord::new(
            fullmag_application::RunId::parse(run_id).unwrap(),
            "a".repeat(64),
        )
        .unwrap();
        task.queue().unwrap();
        let claim = task
            .claim(
                ResourceLease::new(
                    "cpu-modal-v1",
                    ResourceKind::Cpu,
                    ResourceBudget {
                        cpu_millis: 100,
                        memory_bytes: 64 * 1024 * 1024,
                        gpu_memory_bytes: 0,
                        storage_bytes: 64 * 1024 * 1024,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        let identity = WorkerExecutionReceiptIdentity {
            schema_version: WORKER_EXECUTION_RECEIPT_SCHEMA.into(),
            claim: claim.clone(),
            start_message_id: "start-v1".into(),
            start_sequence: 1,
            case_id: "default".into(),
            plan_fingerprint: "c".repeat(64),
        };
        let session_id = "simulation-modal-v1";
        let runtime_id = format!(
            "runtime:modal:{}:epoch-{}",
            claim.attempt_id.as_str(),
            claim.ownership_epoch.value()
        );
        let payloads = std::collections::BTreeMap::from([
            (
                "frequency_domain/manifest.v1.json".to_owned(),
                serde_json::to_vec(&json!({
                    "schema_version": "frequency_domain_manifest.v1",
                    "study_product": "modal_eigen",
                    "scope_id": "scope:modal-eigen",
                    "session_id": session_id,
                    "run_id": run_id,
                    "stage_id": step_id,
                    "stage_kind": "eigenmodes",
                    "runtime_id": runtime_id,
                    "requested_execution": {
                        "backend": "fem",
                        "device": "cpu",
                        "precision": "double",
                        "operator": "full_2x2",
                        "execution_mode": "strict",
                    },
                    "resolved_execution": {
                        "device": "cpu",
                    },
                }))
                .unwrap(),
            ),
            (
                "eigen/diagnostics/solver.v1.json".to_owned(),
                br#"{"schema_version":"eigen_solver_diagnostics.v1","converged":true}"#.to_vec(),
            ),
            (
                "eigen/spectrum.v2.json".to_owned(),
                serde_json::to_vec(&json!({
                    "schema_version": "eigen_spectrum.v2",
                    "samples": [{
                        "sample_index": 0,
                        "k_vector": [0.0, 0.0, 0.0],
                        "modes": [{"mode_index": 0, "frequency_hz": 1.0e9, "residual_relative_l2": 1.0e-11}]
                    }]
                }))
                .unwrap(),
            ),
        ]);
        let temp_gen = directory.path().join("gen-src");
        let commit = artifact_generation::publish_immutable(
            &temp_gen,
            Some(PublicationOwner {
                run_id: run_id.into(),
                stage_id: step_id.into(),
                stage_kind: "eigenmodes".into(),
            }),
            payloads.clone(),
        )
        .unwrap();
        let commit_bytes = serde_json::to_vec_pretty(&commit).unwrap();
        let bundle_bytes =
            encode_modal_eigen_bundle(&commit_bytes, &payloads, MODAL_EIGEN_BUNDLE_MAX_BYTES)
                .unwrap();
        let object_ref = store.cas().put(&bundle_bytes).unwrap();
        let byte_count = u64::try_from(bundle_bytes.len()).unwrap();

        let attempt = directory.path().join("attempt-v1");
        std::fs::create_dir(&attempt).unwrap();
        write_immutable_attempt_receipt(
            &attempt,
            WORKER_EXECUTION_STARTED_RECEIPT,
            &WorkerExecutionStartedReceipt {
                identity: identity.clone(),
            },
        )
        .unwrap();
        let receipt = WorkerExecutionCompletedReceiptV4 {
            schema_version: "fullmag.accepted_worker_execution.v4".into(),
            identity: identity.clone(),
            status: RunStatus::Completed,
            completed_step_count: 1,
            outputs: vec![WorkerExecutionOutputReference {
                port_id: MODAL_EIGEN_OUTPUT_PORT.into(),
                case_id: "default".into(),
                data_kind: "artifact".into(),
                codec_id: MODAL_EIGEN_BUNDLE_CODEC_ID.into(),
                codec_version: MODAL_EIGEN_BUNDLE_CODEC_VERSION.into(),
                object_ref,
                byte_count,
            }],
            accepted_state_ref: None,
            observation_source: None,
            terminal_publication: None,
            terminal_stats: None,
            completion: None,
        };
        write_immutable_attempt_receipt(&attempt, WORKER_EXECUTION_COMPLETED_RECEIPT, &receipt)
            .unwrap();

        let ports = vec![StudyOutputPort {
            port_id: MODAL_EIGEN_OUTPUT_PORT.into(),
            data_kind: StudyPortDataKind::Artifact,
        }];
        let recovered = recover_completed_worker_execution(
            &store,
            &attempt,
            &identity,
            &ports,
            claim.lease.budget.storage_bytes,
            None,
            None,
        )
        .unwrap();
        assert_eq!(recovered.outputs.len(), 1);
        assert_eq!(recovered.outputs[0].codec_id, MODAL_EIGEN_BUNDLE_CODEC_ID);
        assert_eq!(
            recovered.outputs[0].codec_version,
            MODAL_EIGEN_BUNDLE_CODEC_VERSION
        );
        assert_eq!(recovered.outputs[0].bytes, bundle_bytes);
    }

    #[test]
    fn unpublished_stopped_modal_attempt_releases_only_its_own_scoped_cas_pins() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::open(dir.path().join("store")).unwrap();
        let member_bytes = b"shared-unpublished-modal-blob";
        let scope_stopped = adapter::modal_publish_pin_scope_id(
            "sess-1",
            "run-stopped",
            "eigenmodes",
            "rt-stopped",
        );
        let scope_survivor = adapter::modal_publish_pin_scope_id(
            "sess-1",
            "run-survivor",
            "eigenmodes",
            "rt-survivor",
        );

        let mut stopped_pins = store.cas().pin_scope_with_id(scope_stopped.clone()).unwrap();
        let obj_ref = stopped_pins.put(member_bytes).unwrap();
        stopped_pins.disarm();

        let mut survivor_pins = store.cas().pin_scope_with_id(scope_survivor.clone()).unwrap();
        assert_eq!(survivor_pins.put(member_bytes).unwrap(), obj_ref);
        survivor_pins.disarm();

        // Build a valid minimal modal_eigen_manifest@v2 payload for the stopped run.
        let fd_manifest = serde_json::to_vec(&serde_json::json!({
            "schema_version": "frequency_domain_manifest.v1",
            "study_product": "modal_eigen",
            "scope_id": "scope:modal-eigen",
            "session_id": "sess-1",
            "run_id": "run-stopped",
            "stage_id": "eigenmodes",
            "stage_kind": "eigenmodes",
            "runtime_id": "rt-stopped",
        }))
        .unwrap();
        let diag_bytes = br#"{"schema_version":"eigen_solver_diagnostics.v1"}"#.to_vec();
        let spec_bytes = br#"{"schema_version":"eigen_spectrum.v2","samples":[]}"#.to_vec();
        let mut s_scope = store.cas().pin_scope_with_id(scope_stopped).unwrap();
        let fd_ref = s_scope.put(&fd_manifest).unwrap();
        let diag_ref = s_scope.put(&diag_bytes).unwrap();
        let spec_ref = s_scope.put(&spec_bytes).unwrap();
        s_scope.disarm();

        #[derive(serde::Serialize)]
        struct Body<'a> {
            schema_version: &'a str,
            producer: serde_json::Value,
            members: BTreeMap<String, serde_json::Value>,
        }
        let mut commit_members = BTreeMap::new();
        let mut manifest_members = BTreeMap::new();
        let mut logical_bytes = 0u64;
        for (rel, r, len) in [
            ("frequency_domain/manifest.v1.json", fd_ref.clone(), fd_manifest.len() as u64),
            ("eigen/diagnostics/solver.v1.json", diag_ref.clone(), diag_bytes.len() as u64),
            ("eigen/spectrum.v2.json", spec_ref.clone(), spec_bytes.len() as u64),
            ("eigen/blob.bin", obj_ref.clone(), member_bytes.len() as u64),
        ] {
            logical_bytes += len;
            commit_members.insert(
                rel.to_string(),
                serde_json::json!({ "byte_length": len, "sha256": format!("sha256:{r}") }),
            );
            manifest_members.insert(
                rel.to_string(),
                fullmag_application::ModalEigenManifestMember {
                    object_ref: r,
                    byte_length: len,
                },
            );
        }
        let body = Body {
            schema_version: "frequency_domain_artifact_generation.v2",
            producer: serde_json::json!({
                "run_id": "run-stopped",
                "stage_id": "eigenmodes",
                "stage_kind": "eigenmodes",
            }),
            members: commit_members,
        };
        let gen_id = format!(
            "sha256:{}",
            fullmag_session::hex_sha256(&serde_json::to_vec(&body).unwrap())
        );
        let manifest = fullmag_application::ModalEigenManifestV2 {
            schema_version: fullmag_application::MODAL_EIGEN_MANIFEST_SCHEMA_V2.into(),
            generation_id: gen_id.clone(),
            commit: serde_json::json!({ "generation_id": gen_id, "content": body }),
            owner: fullmag_application::ModalEigenManifestOwner {
                session_id: "sess-1".into(),
                run_id: "run-stopped".into(),
                step_id: "eigenmodes".into(),
                stage_kind: "eigenmodes".into(),
                task_id: "task-stopped".into(),
                attempt_id: "att-stopped".into(),
                ownership_epoch: 1,
                runtime_id: "rt-stopped".into(),
            },
            logical_bytes,
            unique_cas_bytes: logical_bytes,
            member_count: manifest_members.len(),
            members: manifest_members,
            recovery: None,
        };
        let payload = StudyOutputPayload {
            port_id: MODAL_EIGEN_OUTPUT_PORT.into(),
            case_id: "default".into(),
            codec_id: fullmag_application::MODAL_EIGEN_MANIFEST_CODEC_ID.into(),
            codec_version: fullmag_application::MODAL_EIGEN_MANIFEST_CODEC_VERSION.into(),
            bytes: fullmag_application::encode_modal_eigen_manifest_v2(&manifest).unwrap(),
        };

        // Releasing unpublished pins for the stopped attempt removes its 4 pins...
        let removed =
            adapter::release_unpublished_modal_publication_pins_for_outputs(&store, &[payload])
                .unwrap();
        assert_eq!(removed, 4);

        // ...so its unshared blobs become GC candidates while the surviving run's shared blob stays protected!
        let gc_candidates: BTreeSet<String> = store
            .gc_preview()
            .unwrap()
            .candidates
            .into_iter()
            .collect();
        assert!(gc_candidates.contains(&fd_ref));
        assert!(gc_candidates.contains(&diag_ref));
        assert!(gc_candidates.contains(&spec_ref));
        assert!(
            !gc_candidates.contains(&obj_ref),
            "surviving concurrent attempt's scoped pin must remain GC-protected"
        );

        // Run-prefix cleanup (as run by delete_terminal_run) retires the survivor's pins too.
        assert_eq!(
            store
                .cas()
                .release_pin_scope_prefix(&fullmag_session::cas::run_pin_scope_prefix("run-survivor"))
                .unwrap(),
            1
        );
        assert!(store.gc_preview().unwrap().candidates.contains(&obj_ref));
    }

    #[test]
    fn modal_progress_writer_publishes_initial_solver_and_publishing_frames_with_identity_fence() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::open(dir.path()).unwrap();
        let run_id = fullmag_application::RunId::parse("run-modal-progress").unwrap();
        let mut task = TaskRecord::new(run_id.clone(), "a".repeat(64)).unwrap();
        task.task_id = TaskId::parse("task-eigen").unwrap();
        task.queue().unwrap();
        let claim = task
            .claim(
                ResourceLease::new(
                    "gpu-modal-0",
                    ResourceKind::Gpu,
                    ResourceBudget {
                        cpu_millis: 100,
                        memory_bytes: 64 * 1024 * 1024,
                        gpu_memory_bytes: 1024 * 1024 * 1024,
                        storage_bytes: 64 * 1024 * 1024,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        let attempt_id = claim.attempt_id.as_str().to_owned();
        let epoch = claim.ownership_epoch.value();
        let attempt_dir = store
            .root()
            .join("runs")
            .join(claim.run_id.as_str())
            .join("worker-attempts")
            .join(claim.task_id.as_str())
            .join(&attempt_id)
            .join(format!("epoch-{epoch}"));
        std::fs::create_dir_all(&attempt_dir).unwrap();

        let mut writer = ModalProgressWriter::new(&attempt_dir, &claim, "eigenmodes", "gpu", 5, 12);
        writer.write_initial();

        let initial = read_progress(
            dir.path(),
            "run-modal-progress",
            "task-eigen",
            "eigenmodes",
            &attempt_id,
            epoch,
        )
        .unwrap()
        .expect("initial modal progress frame");
        assert_eq!(initial.sequence, 1);
        assert_eq!(initial.resolved_device, "gpu");
        assert_eq!(initial.sample_count, 5);
        assert_eq!(initial.requested_modes, 12);
        assert_eq!(
            initial.metrics.get("phase_kind:starting_modal_solver"),
            Some(&1.0)
        );

        // Transition immediately flushes even within the 250ms throttle window.
        let mut solver_metrics = std::collections::HashMap::new();
        solver_metrics.insert("phase_kind:solving_native_shift_invert".into(), 1.0);
        solver_metrics.insert("solver_kind:slepc_gpu_shift_invert".into(), 1.0);
        solver_metrics.insert("percent".into(), 48.0);
        solver_metrics.insert("current_sample".into(), 2.0);
        solver_metrics.insert("total_samples".into(), 5.0);
        solver_metrics.insert("current_subwindow".into(), 3.0);
        solver_metrics.insert("total_subwindows".into(), 8.0);
        solver_metrics.insert("requested_modes".into(), 12.0);
        solver_metrics.insert("computed_modes".into(), 4.0);
        solver_metrics.insert("residual".into(), 1.25e-8);
        let update = fullmag_runner::StepUpdate {
            coupled_checkpoint: None,
            stats: fullmag_runner::StepStats {
                kind: fullmag_quantities::StepDataKind::SolverProgress,
                solver_progress: Some(fullmag_quantities::SolverProgress::FemEigen {
                    metrics: solver_metrics,
                }),
                ..fullmag_runner::StepStats::default()
            },
            grid: [0, 0, 0],
            fem_mesh_generation_id: None,
            magnetization: None,
            magnetization_carrier: None,
            preview_field: None,
            cached_preview_fields: None,
            hysteresis_field_m_t: None,
            hysteresis_point_index: None,
            hysteresis_settle_step_index: None,
            hysteresis_settle_step_kind: None,
            hysteresis_settle_step_method: None,
            scalar_row_due: false,
            terminal_field_snapshot: false,
            finished: false,
        };
        assert_eq!(writer.observe(update), StepAction::Continue);

        let solving = read_progress(
            dir.path(),
            "run-modal-progress",
            "task-eigen",
            "eigenmodes",
            &attempt_id,
            epoch,
        )
        .unwrap()
        .expect("solving modal progress frame");
        assert_eq!(solving.sequence, 2);
        // Raw solver percent 48.0 is scaled into [0, 94] so 95% belongs to
        // publication and 100% is strictly reserved for durable completion.
        assert!((solving.metrics["percent"] - 48.0 * 0.94).abs() < 1e-9);
        assert_eq!(solving.metrics.get("computed_modes"), Some(&4.0));
        assert_eq!(solving.metrics.get("residual"), Some(&1.25e-8));

        // Even raw solver 100% stays capped at 94% before publication.
        let mut completed_solver_metrics = std::collections::HashMap::new();
        completed_solver_metrics.insert("phase_kind:completed".into(), 1.0);
        completed_solver_metrics.insert("phase_completed".into(), 1.0);
        completed_solver_metrics.insert("percent".into(), 100.0);
        completed_solver_metrics.insert("computed_modes".into(), 4.0);
        let done_update = fullmag_runner::StepUpdate {
            coupled_checkpoint: None,
            stats: fullmag_runner::StepStats {
                kind: fullmag_quantities::StepDataKind::SolverProgress,
                solver_progress: Some(fullmag_quantities::SolverProgress::FemEigen {
                    metrics: completed_solver_metrics,
                }),
                ..fullmag_runner::StepStats::default()
            },
            grid: [0, 0, 0],
            fem_mesh_generation_id: None,
            magnetization: None,
            magnetization_carrier: None,
            preview_field: None,
            cached_preview_fields: None,
            hysteresis_field_m_t: None,
            hysteresis_point_index: None,
            hysteresis_settle_step_index: None,
            hysteresis_settle_step_kind: None,
            hysteresis_settle_step_method: None,
            scalar_row_due: false,
            terminal_field_snapshot: false,
            finished: false,
        };
        assert_eq!(writer.observe(done_update), StepAction::Continue);
        let solver_done = read_progress(
            dir.path(),
            "run-modal-progress",
            "task-eigen",
            "eigenmodes",
            &attempt_id,
            epoch,
        )
        .unwrap()
        .expect("solver done frame");
        assert_eq!(solver_done.sequence, 3);
        assert_eq!(solver_done.metrics.get("percent"), Some(&94.0));

        // Publishing transition moves monotonically up to 95% while keeping measured mode count.
        writer.write_publishing();
        let publishing = read_progress(
            dir.path(),
            "run-modal-progress",
            "task-eigen",
            "eigenmodes",
            &attempt_id,
            epoch,
        )
        .unwrap()
        .expect("publishing modal progress frame");
        assert_eq!(publishing.sequence, 4);
        assert_eq!(
            publishing.metrics.get("phase_kind:publishing_artifacts"),
            Some(&1.0)
        );
        assert_eq!(publishing.metrics.get("percent"), Some(&95.0));
        assert_eq!(publishing.metrics.get("computed_modes"), Some(&4.0));
        assert!(!publishing.metrics.contains_key("current_subwindow"));
        assert!(!publishing.metrics.contains_key("residual"));

        // Adaptive CPU pool publishing without solver-measured modes must not carry 0 modes.
        let mut pool_writer =
            ModalProgressWriter::new(&attempt_dir, &claim, "eigenmodes", "cpu", 5, 12);
        let mut pool_metrics = std::collections::HashMap::new();
        pool_metrics.insert("phase_kind:admitting_eigen_k_workers".into(), 1.0);
        pool_metrics.insert("requested_modes".into(), 12.0);
        pool_metrics.insert("computed_modes".into(), 0.0);
        pool_writer.observe(fullmag_runner::StepUpdate {
            coupled_checkpoint: None,
            stats: fullmag_runner::StepStats {
                kind: fullmag_quantities::StepDataKind::SolverProgress,
                solver_progress: Some(fullmag_quantities::SolverProgress::FemEigen {
                    metrics: pool_metrics,
                }),
                ..fullmag_runner::StepStats::default()
            },
            grid: [0, 0, 0],
            fem_mesh_generation_id: None,
            magnetization: None,
            magnetization_carrier: None,
            preview_field: None,
            cached_preview_fields: None,
            hysteresis_field_m_t: None,
            hysteresis_point_index: None,
            hysteresis_settle_step_index: None,
            hysteresis_settle_step_kind: None,
            hysteresis_settle_step_method: None,
            scalar_row_due: false,
            terminal_field_snapshot: false,
            finished: false,
        });
        pool_writer.write_publishing();
        let pool_publishing = read_progress(
            dir.path(),
            "run-modal-progress",
            "task-eigen",
            "eigenmodes",
            &attempt_id,
            epoch,
        )
        .unwrap()
        .expect("adaptive pool publishing frame");
        assert!(!pool_publishing.metrics.contains_key("computed_modes"));
        assert_eq!(pool_publishing.metrics.get("requested_modes"), Some(&12.0));

        // Foreign attempt / step identity must be rejected by the fence.
        assert!(read_progress(
            dir.path(),
            "run-modal-progress",
            "task-eigen",
            "other-step",
            &attempt_id,
            epoch,
        )
        .is_err());
    }
}
