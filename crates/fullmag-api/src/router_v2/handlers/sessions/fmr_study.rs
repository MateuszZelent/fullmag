//! Scoped transport for accepted FEM field-map study results.
use crate::{
    error::ApiError,
    types::{AppState, CommandCompletionState, CommandLifecycleState, CurrentLiveRequestContext},
};
use axum::{
    extract::{Path, State},
    Json,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use fullmag_application::{ProjectId, RunId};
use fullmag_session::{FmsArtifactStatus, FmsTaskLifecycle, SessionStore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;

// Pool carry files are limited to 128 MiB, including the JSON/base64 wrapper.
pub(crate) const MAX_HANDOFF_BYTES: usize =
    ((128 * 1024 * 1024 - b"{\"payload_base64\":\"\"}".len()) / 4) * 3;
const MAX_HANDOFF_BASE64_BYTES: usize = MAX_HANDOFF_BYTES.div_ceil(3) * 4;
pub(crate) const MAX_HANDOFF_REQUEST_BYTES: usize = MAX_HANDOFF_BASE64_BYTES + 1024;
const MAX_BUNDLE_BYTES: usize = fullmag_application::FREQUENCY_RESPONSE_BUNDLE_MAX_BYTES;
const STORE_READ_WAIT: std::time::Duration = std::time::Duration::from_secs(4);

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub(crate) struct FmrBand {
    pub schema_version: String,
    pub case_index: usize,
    pub run_id: String,
    pub command_id: String,
    pub stage_id: String,
    pub generation_id: String,
    pub source_content_sha256: String,
    pub equilibrium_sha256: String,
    pub handoff_sha256: String,
    pub resolved_execution: Value,
    pub points: Vec<FmrPoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub(crate) struct FmrPoint {
    pub frequency_index: usize,
    pub frequency_hz: f64,
    pub absorbed_power_density: f64,
    pub physical_power_density: bool,
    pub susceptibility_re: f64,
    pub susceptibility_im: f64,
    pub susceptibility_provenance: Value,
    pub absorption_provenance: Value,
    pub relative_residual_l2_norm: f64,
    pub solver_relative_tolerance: f64,
    pub converged: bool,
}

#[derive(Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct HandoffPayload {
    pub payload_base64: String,
}

#[derive(Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct HandoffPin {
    pub artifact_id: String,
    pub content_sha256: String,
}

struct CommandSource {
    store: SessionStore,
    run: RunId,
    project: ProjectId,
    session_id: String,
    selected_step: Option<String>,
    context: CurrentLiveRequestContext,
}

fn invalid(message: impl std::fmt::Display) -> ApiError {
    ApiError::conflict(format!("FMR accepted study transport: {message}"))
}

// Acquire on a blocking thread. Only native lock contention is retried by the
// runtime helper. Keep the fence alive through the accepted evidence read.
fn acquire_fmr_read(
    store: &SessionStore,
    wait: std::time::Duration,
) -> Result<fullmag_session::ReadTransaction, ApiError> {
    fullmag_runtime_control::acquire_store_read_transaction(store, wait).map_err(invalid)
}

fn open_store(state: &AppState) -> Result<SessionStore, ApiError> {
    let root = state
        .submit_store_root
        .as_ref()
        .ok_or_else(|| invalid("accepted study store is unavailable"))?;
    SessionStore::open_existing(root).map_err(invalid)
}

async fn command_source(
    state: &Arc<AppState>,
    command_id: &str,
) -> Result<CommandSource, ApiError> {
    let context = crate::capture_current_live_request_context(state).await?;
    let record = {
        let ledger = state.current_command_ledger.lock().await;
        ledger
            .iter()
            .find(|r| r.command.command_id == command_id)
            .cloned()
            .ok_or_else(|| ApiError::not_found("command not found"))?
    };
    if record.status != CommandLifecycleState::Completed
        || !matches!(
            record.completion_status,
            Some(CommandCompletionState::Succeeded | CommandCompletionState::Completed)
        )
        || !matches!(record.command.kind.as_str(), "solve" | "run" | "relax")
    {
        return Err(invalid("command has not completed successfully"));
    }
    let binding =
        crate::live_compute_request::retained_command_binding(state, &context, &record.command)
            .await?
            .ok_or_else(|| invalid("command has no durable accepted run binding"))?;
    if context.run_id.as_deref() != Some(binding.run_id.as_str()) {
        return Err(invalid("command belongs to a different live run"));
    }
    let run = RunId::parse(binding.run_id.clone()).map_err(invalid)?;
    let store = open_store(state)?;
    let intent = store
        .read_run_intent(run.as_str())
        .map_err(invalid)?
        .ok_or_else(|| invalid("accepted run intent is missing"))?;
    let live = intent
        .specification
        .pointer("/parameters/live_workspace")
        .ok_or_else(|| invalid("accepted run has no live session identity"))?;
    if live["session_id"].as_str() != Some(context.session_id.as_str())
        || live["session_epoch"].as_u64() != Some(context.session_epoch)
    {
        return Err(invalid("accepted run belongs to a different session epoch"));
    }
    let project = intent
        .specification
        .pointer("/snapshot/project_id")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("accepted run has no project identity"))?;
    let project = ProjectId::parse(project.to_owned()).map_err(invalid)?;
    crate::validate_current_live_request_context(state, &context).await?;
    Ok(CommandSource {
        store,
        run,
        project,
        session_id: context.session_id.clone(),
        selected_step: binding.step_id,
        context,
    })
}

fn handoff_step(source: &CommandSource) -> Result<String, ApiError> {
    let authored = if source.selected_step.is_some() {
        Some(
            fullmag_runtime_control::load_accepted_study_snapshot(
                &source.store,
                &source.run,
                &source.project,
            )
            .map_err(invalid)?
            .authored_stage_ids,
        )
    } else {
        None
    };
    let _read = acquire_fmr_read(&source.store, STORE_READ_WAIT)?;
    let run = source
        .store
        .read_run_catalog(source.run.as_str())
        .map_err(invalid)?
        .ok_or_else(|| invalid("accepted run catalog missing"))?;
    let catalog = source
        .store
        .read_artifact_catalog(source.run.as_str())
        .map_err(invalid)?
        .ok_or_else(|| invalid("accepted artifact catalog missing"))?;
    let mut steps = catalog
        .entries
        .iter()
        .filter(|entry| {
            entry.status == FmsArtifactStatus::Published
                && entry.study_output.as_ref().is_some_and(|o| {
                    o.port_id == "relax_handoff"
                        && source.selected_step.as_ref().is_none_or(|s| {
                            authored
                                .as_ref()
                                .and_then(|ids| ids.get(&o.step_id))
                                .unwrap_or(&o.step_id)
                                == s
                        })
                })
                && run.tasks.iter().any(|t| {
                    t.lifecycle == FmsTaskLifecycle::Succeeded
                        && t.task_id == entry.task_id
                        && t.attempt_id.as_deref() == Some(entry.attempt_id.as_str())
                        && t.ownership_epoch == Some(entry.ownership_epoch)
                        && t.artifact_ids.contains(&entry.artifact_id)
                })
        })
        .filter_map(|e| e.study_output.as_ref().map(|o| o.step_id.clone()));
    let step = steps
        .next()
        .ok_or_else(|| invalid("accepted relax handoff missing"))?;
    if steps.next().is_some() {
        return Err(invalid("ambiguous accepted relax handoff"));
    }
    Ok(step)
}

#[utoipa::path(get, path = "/v2/sessions/current/simulation/commands/{command_id}/certified-relax-handoff",
    params(("command_id" = String, Path)), responses((status = 200, body = HandoffPayload), (status = 409)), tag = "sessions")]
pub(crate) async fn export_relax_handoff(
    State(state): State<Arc<AppState>>,
    Path(command_id): Path<String>,
) -> Result<Json<HandoffPayload>, ApiError> {
    let source = command_source(&state, &command_id).await?;
    let context = source.context.clone();
    let bytes = tokio::task::spawn_blocking(move || {
        let step = handoff_step(&source)?;
        crate::accepted_relax_equilibrium::export_certified_relax_handoff(
            &source.store,
            &source.run,
            &source.project,
            &step,
        )
        .map_err(invalid)
    })
    .await
    .map_err(invalid)??;
    crate::validate_current_live_request_context(&state, &context).await?;
    if bytes.len() > MAX_HANDOFF_BYTES {
        return Err(invalid(format!(
            "handoff exceeds the portable transport limit of {MAX_HANDOFF_BYTES} bytes"
        )));
    }
    Ok(Json(HandoffPayload {
        payload_base64: BASE64.encode(bytes),
    }))
}

#[utoipa::path(get, path = "/v2/sessions/current/simulation/commands/{command_id}/certified-relax-reference",
    params(("command_id" = String, Path)), responses((status = 200, body = HandoffPin), (status = 409)), tag = "sessions")]
pub(crate) async fn export_relax_reference(
    State(state): State<Arc<AppState>>,
    Path(command_id): Path<String>,
) -> Result<Json<HandoffPin>, ApiError> {
    let source = command_source(&state, &command_id).await?;
    let context = source.context.clone();
    let artifact = tokio::task::spawn_blocking(move || {
        let step = handoff_step(&source)?;
        crate::accepted_relax_equilibrium::published_relax_handoff_reference(
            &source.store,
            &source.run,
            &source.project,
            &step,
        )
        .map_err(invalid)
    })
    .await
    .map_err(invalid)??;
    crate::validate_current_live_request_context(&state, &context).await?;
    Ok(Json(HandoffPin {
        artifact_id: artifact.artifact_id,
        content_sha256: artifact.object_ref,
    }))
}

#[utoipa::path(post, path = "/v2/sessions/current/simulation/certified-relax-handoffs/import",
    request_body = HandoffPayload, responses((status = 200, body = HandoffPin), (status = 409)), tag = "sessions")]
pub(crate) async fn import_relax_handoff(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<HandoffPayload>,
) -> Result<Json<HandoffPin>, ApiError> {
    let context = crate::capture_current_live_request_context(&state).await?;
    if payload.payload_base64.len() > MAX_HANDOFF_BASE64_BYTES {
        return Err(ApiError::bad_request(format!(
            "handoff exceeds the portable transport limit of {MAX_HANDOFF_BYTES} bytes"
        )));
    }
    let bytes = BASE64
        .decode(payload.payload_base64)
        .map_err(|_| ApiError::bad_request("invalid handoff base64"))?;
    let store = open_store(&state)?;
    let artifact = tokio::task::spawn_blocking(move || {
        crate::accepted_relax_equilibrium::import_certified_relax_handoff(&store, &bytes)
            .map_err(invalid)
    })
    .await
    .map_err(invalid)??;
    crate::validate_current_live_request_context(&state, &context).await?;
    Ok(Json(HandoffPin {
        artifact_id: artifact.artifact_id,
        content_sha256: artifact.object_ref,
    }))
}

#[utoipa::path(get, path = "/v2/sessions/current/simulation/commands/{command_id}/fmr-band",
    params(("command_id" = String, Path)), responses((status = 200, body = FmrBand), (status = 409)), tag = "sessions")]
pub(crate) async fn export_fmr_band(
    State(state): State<Arc<AppState>>,
    Path(command_id): Path<String>,
) -> Result<Json<FmrBand>, ApiError> {
    let source = command_source(&state, &command_id).await?;
    let context = source.context.clone();
    let band = tokio::task::spawn_blocking(move || read_fmr_band(source, command_id))
        .await
        .map_err(invalid)??;
    crate::validate_current_live_request_context(&state, &context).await?;
    Ok(Json(band))
}

fn fmr_stage_id(schema: &str, step: &str, authored: Option<&str>) -> Result<String, ApiError> {
    // Direct plans use the accepted step ID. Only compiled v4 plans have
    // a separate mapping from execution IDs to authored stage IDs.
    let id = match schema {
        fullmag_authoring::STUDY_PLAN_SCHEMA_VERSION_V4 => authored,
        fullmag_authoring::STUDY_PLAN_SCHEMA_VERSION_V1
        | fullmag_authoring::STUDY_PLAN_SCHEMA_VERSION_V2
        | fullmag_authoring::STUDY_PLAN_SCHEMA_VERSION => Some(step),
        _ => None,
    };
    id.filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| invalid("RF authored stage identity missing"))
}

#[cfg(test)]
#[test]
fn fmr_map_stage_identity_distinguishes_direct_and_compiled_execution() {
    let v4 = fullmag_authoring::STUDY_PLAN_SCHEMA_VERSION_V4;
    assert_eq!(fmr_stage_id("study_plan.v2", "rf", None).unwrap(), "rf");
    assert_eq!(fmr_stage_id("study_plan.v3", "rf", None).unwrap(), "rf");
    assert!(fmr_stage_id("unknown", "rf", None).is_err());
    assert_eq!(fmr_stage_id(v4, "execution", Some("rf")).unwrap(), "rf");
    assert!(fmr_stage_id(v4, "execution", None).is_err());
    assert!(fmr_stage_id(fullmag_authoring::STUDY_PLAN_SCHEMA_VERSION, "", None).is_err());
}

fn read_fmr_band(source: CommandSource, command_id: String) -> Result<FmrBand, ApiError> {
    let accepted = fullmag_runtime_control::load_accepted_study_snapshot(
        &source.store,
        &source.run,
        &source.project,
    )
    .map_err(invalid)?;
    let _read = acquire_fmr_read(&source.store, STORE_READ_WAIT)?;
    let run = source
        .store
        .read_run_catalog(source.run.as_str())
        .map_err(invalid)?
        .ok_or_else(|| invalid("accepted run catalog missing"))?;
    let catalog = source
        .store
        .read_artifact_catalog(source.run.as_str())
        .map_err(invalid)?
        .ok_or_else(|| invalid("accepted artifact catalog missing"))?;
    let mut entries = catalog.entries.iter().filter(|entry| {
        entry.status == FmsArtifactStatus::Published
            && entry.study_output.as_ref().is_some_and(|o| {
                o.port_id == "response"
                    && source.selected_step.as_ref().is_none_or(|s| {
                        accepted
                            .authored_stage_ids
                            .get(&o.step_id)
                            .unwrap_or(&o.step_id)
                            == s
                    })
            })
            && run.tasks.iter().any(|t| {
                t.lifecycle == FmsTaskLifecycle::Succeeded
                    && t.task_id == entry.task_id
                    && t.attempt_id.as_deref() == Some(entry.attempt_id.as_str())
                    && t.ownership_epoch == Some(entry.ownership_epoch)
                    && t.artifact_ids.contains(&entry.artifact_id)
            })
    });
    let entry = entries
        .next()
        .ok_or_else(|| invalid("accepted RF index missing"))?;
    if entries.next().is_some() {
        return Err(invalid("ambiguous accepted RF index"));
    }
    let hash = entry
        .object_ref
        .as_deref()
        .filter(|h| *h == entry.content_sha256)
        .ok_or_else(|| invalid("RF index is not pinned to CAS"))?;
    let bytes = source
        .store
        .cas()
        .get_bounded(hash, MAX_BUNDLE_BYTES as u64)
        .map_err(invalid)?
        .ok_or_else(|| invalid("accepted RF index missing from CAS"))?;
    let index =
        fullmag_application::decode_frequency_response_index_bundle(&bytes, MAX_BUNDLE_BYTES)
            .map_err(invalid)?;
    let manifest = index.manifest();
    let output = entry
        .study_output
        .as_ref()
        .ok_or_else(|| invalid("RF index has no output identity"))?;
    let owner = &manifest.identity;
    if owner.session_id != source.session_id
        || owner.run_id != source.run.as_str()
        || owner.task_id != entry.task_id
        || owner.attempt_id != entry.attempt_id
        || owner.ownership_epoch != entry.ownership_epoch
        || owner.stage_id != output.step_id
        || owner.case_id != output.case_id
        || !owner.equilibrium_verified
        || manifest.native_metadata["equilibrium_verified"] != true
        || manifest.frequency_count != manifest.points.len() as u64
        || manifest.points.is_empty()
    {
        return Err(invalid(
            "RF index does not identify a verified completed equilibrium and attempt",
        ));
    }
    let step = accepted
        .lowered
        .steps
        .iter()
        .find(|step| step.step_id == owner.stage_id)
        .ok_or_else(|| invalid("accepted RF step missing"))?;
    let mut pins = step
        .inputs
        .iter()
        .filter(|input| input.port_id == "relax_handoff")
        .filter_map(|input| match &input.source {
            fullmag_authoring::StudyInputSource::PinnedArtifact { content_sha256, .. } => {
                Some(content_sha256)
            }
            _ => None,
        });
    let handoff_sha256 = pins
        .next()
        .ok_or_else(|| invalid("accepted RF handoff pin missing"))?
        .clone();
    if pins.next().is_some() {
        return Err(invalid("ambiguous accepted RF handoff pin"));
    }
    let generation_id = manifest
        .native_metadata
        .pointer("/generation/generation_id")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("RF generation identity missing"))?
        .to_owned();
    let mut points = Vec::with_capacity(manifest.points.len());
    for (ordinal, reference) in manifest.points.iter().enumerate() {
        points.push(read_fmr_point(
            &source,
            &run,
            &catalog,
            entry,
            owner,
            reference,
            ordinal,
            manifest.frequency_count,
        )?);
    }
    let authored_stage_id = fmr_stage_id(
        &accepted.study.schema_version,
        &owner.stage_id,
        accepted.authored_stage_ids.get(&owner.stage_id).map(String::as_str),
    )?;
    Ok(FmrBand {
        schema_version: "fullmag.fmr.band.v1".into(),
        case_index: 0,
        run_id: source.run.as_str().into(),
        command_id,
        stage_id: authored_stage_id,
        generation_id,
        source_content_sha256: hash.into(),
        equilibrium_sha256: owner.equilibrium_sha256.clone(),
        handoff_sha256,
        resolved_execution: json!({
            "requested_device": manifest.native_metadata["requested_device"],
            "response_parameters": {
                "bias_a_per_m": manifest.native_metadata["bias_a_per_m"],
                "alpha": manifest.native_metadata["alpha"],
                "gamma0_m_per_a_s": manifest.native_metadata["gamma0_m_per_a_s"],
                "excitation": manifest.native_metadata["excitation"],
            },
            "resolved_device": manifest.native_metadata["resolved_device"],
            "resolved_execution_lane": manifest.native_metadata["resolved_execution_lane"],
            "executed_realization": manifest.native_metadata["executed_realization"],
            "lease_gpu_uuid": manifest.native_metadata["lease_gpu_uuid"],
            "native_execution_uuid_verified": manifest.native_metadata["native_execution_uuid_verified"],
        }),
        points,
    })
}

#[allow(clippy::too_many_arguments)]
fn read_fmr_point(
    source: &CommandSource,
    run: &fullmag_session::FmsRunCatalog,
    catalog: &fullmag_session::FmsArtifactCatalog,
    index: &fullmag_session::FmsArtifactCatalogEntry,
    owner: &fullmag_application::FrequencyResponseBundleIdentity,
    reference: &fullmag_application::FrequencyResponsePointReference,
    ordinal: usize,
    count: u64,
) -> Result<FmrPoint, ApiError> {
    if reference.index != ordinal as u64
        || !reference.frequency_hz.is_finite()
        || reference.frequency_hz <= 0.
    {
        return Err(invalid("RF frequency index or value is invalid"));
    }
    let mut matches = catalog.entries.iter().filter(|e| {
        e.status == FmsArtifactStatus::Published
            && e.task_id == index.task_id
            && e.attempt_id == index.attempt_id
            && e.ownership_epoch == index.ownership_epoch
            && run
                .tasks
                .iter()
                .any(|t| t.task_id == e.task_id && t.artifact_ids.contains(&e.artifact_id))
            && e.study_output.as_ref().is_some_and(|o| {
                o.step_id == owner.stage_id
                    && o.case_id == owner.case_id
                    && o.port_id == reference.port_id
            })
    });
    let entry = matches
        .next()
        .ok_or_else(|| invalid("accepted RF point missing"))?;
    if matches.next().is_some()
        || entry.object_ref.as_deref() != Some(reference.bundle_sha256.as_str())
        || entry.content_sha256 != reference.bundle_sha256
    {
        return Err(invalid("RF point CAS pin differs from the accepted index"));
    }
    let bytes = source
        .store
        .cas()
        .get_bounded(&reference.bundle_sha256, MAX_BUNDLE_BYTES as u64)
        .map_err(invalid)?
        .ok_or_else(|| invalid("accepted RF point missing from CAS"))?;
    let point =
        fullmag_application::decode_frequency_response_point_bundle(&bytes, MAX_BUNDLE_BYTES)
            .map_err(invalid)?;
    let meta = point
        .manifest()
        .point
        .as_ref()
        .ok_or_else(|| invalid("RF point metadata missing"))?;
    if &point.manifest().identity != owner
        || point.manifest().frequency_count != count
        || meta.index != reference.index
        || meta.port_id != reference.port_id
        || meta.frequency_hz.to_bits() != reference.frequency_hz.to_bits()
        || !meta.converged
        || !meta.relative_residual_l2.is_finite()
        || meta.relative_residual_l2 < 0.
        || !meta.solver_relative_tolerance.is_finite()
        || meta.solver_relative_tolerance <= 0.
        || meta.relative_residual_l2 > meta.solver_relative_tolerance
    {
        return Err(invalid(
            "RF point identity or convergence differs from the accepted index",
        ));
    }
    let path = format!("response/frequency_points/frequency_{ordinal:04}.json");
    let raw = point
        .payloads()
        .get(&path)
        .ok_or_else(|| invalid("RF point scalar metadata missing"))?;
    let data: Value = serde_json::from_slice(raw).map_err(invalid)?;
    if data["schema_version"] != "fullmag.fem.driven_response_point.v1"
        || data["frequency_index"].as_u64() != Some(reference.index)
        || data["frequency_hz"].as_f64().map(f64::to_bits) != Some(reference.frequency_hz.to_bits())
        || data["equilibrium_sha256"].as_str() != Some(owner.equilibrium_sha256.as_str())
    {
        return Err(invalid(
            "RF scalar metadata differs from the accepted identity",
        ));
    }
    let chi = &data["susceptibility_tensor"][0];
    let re = chi[0]
        .as_f64()
        .filter(|v| v.is_finite())
        .ok_or_else(|| invalid("missing susceptibility real part"))?;
    let im = chi[1]
        .as_f64()
        .filter(|v| v.is_finite())
        .ok_or_else(|| invalid("missing susceptibility imaginary part"))?;
    let absorption = data["absorbed_power_density"]
        .as_f64()
        .filter(|v| v.is_finite())
        .ok_or_else(|| invalid("missing absorbed power density"))?;
    let susceptibility_provenance = data["susceptibility_tensor_provenance"].clone();
    let absorption_provenance = data["absorbed_power_density_provenance"].clone();
    if susceptibility_provenance["dimensionless_si_susceptibility"] != true
        || susceptibility_provenance["component_pair_count"] != 1
        || absorption_provenance["physical_power_density"] != true
        || absorption_provenance["units"] != "W/m^3"
    {
        return Err(invalid(
            "RF observables are not qualified SI susceptibility and physical power",
        ));
    }
    Ok(FmrPoint {
        frequency_index: ordinal,
        frequency_hz: reference.frequency_hz,
        absorbed_power_density: absorption,
        physical_power_density: true,
        susceptibility_re: re,
        susceptibility_im: im,
        susceptibility_provenance,
        absorption_provenance,
        relative_residual_l2_norm: meta.relative_residual_l2,
        solver_relative_tolerance: meta.solver_relative_tolerance,
        converged: true,
    })
}

#[cfg(test)]
mod read_fence_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn read_fence_waits_for_writer_and_preserves_conflict_on_timeout() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path()).unwrap();
        let writer = store.write_transaction().unwrap();
        let error = acquire_fmr_read(&store, Duration::ZERO).err().unwrap();
        assert_eq!(error.status, axum::http::StatusCode::CONFLICT);

        std::thread::scope(|scope| {
            let (started_tx, started_rx) = std::sync::mpsc::channel();
            let (done_tx, done_rx) = std::sync::mpsc::channel();
            let root = directory.path().to_owned();
            scope.spawn(move || {
                let reader = SessionStore::open_existing(root).unwrap();
                started_tx.send(()).unwrap();
                let result = acquire_fmr_read(&reader, Duration::from_secs(3)).map(|_| ());
                done_tx.send(result).unwrap();
            });
            started_rx.recv().unwrap();
            assert!(matches!(
                done_rx.recv_timeout(Duration::from_millis(30)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ));
            drop(writer);
            done_rx.recv_timeout(Duration::from_secs(3)).unwrap().unwrap();
        });
    }

    #[test]
    fn corrupt_descriptor_is_not_retried() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path()).unwrap();
        std::fs::write(directory.path().join("WRITER.lock"), b"invalid").unwrap();
        let start = Instant::now();
        let error = acquire_fmr_read(&store, Duration::from_secs(5)).err().unwrap();
        assert_eq!(error.status, axum::http::StatusCode::CONFLICT);
        assert!(error.message.contains("corrupt"));
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
