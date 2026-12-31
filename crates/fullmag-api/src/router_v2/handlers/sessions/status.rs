//! GET /v2/sessions/current/status — thin LiveStatus summary.

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use axum::extract::State;
use axum::Json;
use serde_json::Value;

use crate::error::ApiError;
use crate::router_v2::handlers::data::field_resolution::{
    is_fdm_backend_kind, is_fdm_snapshot, live_magnetization_available,
};
use crate::router_v2::handlers::visualization::display::build_display_selection_response;
use crate::schemas::relaxation::{canonical_torque_apm, torque_t_from_apm, RelaxationAlgorithm};
use crate::schemas::status::*;
use crate::session::command_ledger_revisions;
use crate::types::{
    AppState, CurrentDisplaySelection, CurrentWorkspaceLayout, CurrentWorkspaceRibbon,
    CurrentWorkspaceSelection, DisplayPresentationState, SessionStateResponse,
};

const RELAXATION_ALGORITHMS_AVAILABLE: [&str; 4] = [
    "llg_overdamped",
    "projected_gradient_bb",
    "nonlinear_cg",
    "tangent_plane_implicit",
];
const CONNECTIVITY_DEGRADED_AFTER_MS: u64 = 15_000;
const CONNECTIVITY_DISCONNECTED_AFTER_MS: u64 = 45_000;

fn relaxation_algorithms_available(consistent_p2: bool) -> Vec<String> {
    if consistent_p2 {
        return vec![RelaxationAlgorithm::TangentNewton.as_str().to_string()];
    }
    RELAXATION_ALGORITHMS_AVAILABLE
        .iter()
        .map(|algorithm| (*algorithm).to_string())
        .collect()
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/status",
    responses(
        (status = 200, description = "Current live status", body = LiveStatus),
        (status = 404, description = "No active workspace"),
    ),
    tag = "sessions"
)]
pub async fn get_status(State(state): State<Arc<AppState>>) -> Result<Json<LiveStatus>, ApiError> {
    let request_context = crate::capture_current_live_read_context(&state).await?;
    // Native probing may wait on its bounded socket timeout. Do not hold the
    // session transition while observing the separately owned service.
    let connectivity = refresh_current_live_connectivity(&state).await;
    // Read the last committed snapshot during long RunIntent commits too.
    // Session identity is checked under the snapshot read lock and again
    // before returning, without waiting behind the mutation transition.
    crate::validate_current_live_request_context(&state, &request_context).await?;
    let display_sel = state.current_display_selection.read().await.clone();
    let display_presentation = state.current_display_presentation.read().await.clone();
    let workspace_selection = state.current_workspace_selection.read().await.clone();
    let workspace_ribbon = state.current_workspace_ribbon.read().await.clone();
    let workspace_layout = state.current_workspace_layout.read().await.clone();
    let (commands_revision, command_completion_revision) = {
        let ledger = state.current_command_ledger.lock().await;
        let revisions = command_ledger_revisions(
            &ledger,
            state
                .current_command_journal_revision
                .load(std::sync::atomic::Ordering::Acquire),
        );
        (
            revisions.commands_revision,
            revisions.command_completion_revision,
        )
    };
    let guard = state.current_live_state.read().await;
    let snapshot = guard
        .as_ref()
        .ok_or_else(crate::missing_current_live_workspace_error)?;
    crate::ensure_current_live_request_context(
        snapshot,
        &request_context,
        state.current_live_session_epoch.load(Ordering::Acquire),
    )?;

    let mut response = build_live_status(
        state.current_workspace_root.as_path(),
        snapshot,
        &display_sel,
        &display_presentation,
        &workspace_selection,
        &workspace_ribbon,
        &workspace_layout,
        &request_context.request_scope_epoch,
        commands_revision,
        command_completion_revision,
        connectivity,
    );
    let scene_revision = snapshot.scene_document.as_ref().map(|doc| doc.revision);
    let authored_gpu = snapshot
        .scene_document
        .as_ref()
        .and_then(|doc| doc.study.compute_resources.as_ref())
        .and_then(|res| res.gpu.clone());
    drop(guard);

    // Registry I/O must never hold a session snapshot read lock. A concurrent
    // scene edit can invalidate the optional GPU summary without replacing the run.
    let summary = super::gpu_reservation::session_gpu_reservation_summary(
        &state,
        &request_context.session_id,
        &request_context.request_scope_epoch,
        scene_revision.is_some(),
        authored_gpu.as_ref(),
    )
    .await;
    let guard = state.current_live_state.read().await;
    let current = guard
        .as_ref()
        .ok_or_else(crate::missing_current_live_workspace_error)?;
    crate::ensure_current_live_request_context(
        current,
        &request_context,
        state.current_live_session_epoch.load(Ordering::Acquire),
    )?;
    if current.scene_document.as_ref().map(|doc| doc.revision) == scene_revision {
        response.gpu_reservation = summary;
    }
    Ok(Json(response))
}

/// Native accepted-run execution uses the verified service, including while
/// idle before Compute. Legacy runners retain their publication heartbeat.
pub(crate) async fn refresh_current_live_connectivity(state: &AppState) -> SessionConnectivity {
    if crate::live_accepted_execution::docker_api_only_runtime() {
        use crate::schemas::runtime_service::RuntimeServiceStatusState;
        let observed =
            crate::router_v2::handlers::platform::runtime_service::observe_runtime_service(state)
                .await;
        return match observed.map(|status| status.state) {
            Ok(RuntimeServiceStatusState::Ready) => SessionConnectivity::Connected,
            Ok(
                RuntimeServiceStatusState::Starting
                | RuntimeServiceStatusState::ObservationUnknown
                | RuntimeServiceStatusState::Unknown,
            )
            | Err(_) => SessionConnectivity::Degraded,
            Ok(_) => SessionConnectivity::Disconnected,
        };
    }
    refresh_current_live_connectivity_at(state, current_unix_ms()).await
}

pub(crate) async fn record_current_live_heartbeat(state: &AppState) {
    record_current_live_heartbeat_at(state, current_unix_ms()).await;
}

fn current_unix_ms() -> u64 {
    u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(u64::MAX)
}

async fn record_current_live_heartbeat_at(state: &AppState, now_unix_ms: u64) {
    state
        .current_live_last_seen_unix_ms
        .store(now_unix_ms, Ordering::Release);
    *state.current_live_connectivity.write().await = SessionConnectivity::Connected;
}

async fn refresh_current_live_connectivity_at(
    state: &AppState,
    now_unix_ms: u64,
) -> SessionConnectivity {
    let last_seen = state.current_live_last_seen_unix_ms.load(Ordering::Acquire);
    let current = *state.current_live_connectivity.read().await;
    let next = connectivity_from_liveness_at(current, last_seen, now_unix_ms);
    if next != current {
        *state.current_live_connectivity.write().await = next;
    }
    next
}

fn connectivity_from_liveness_at(
    current: SessionConnectivity,
    last_seen_unix_ms: u64,
    now_unix_ms: u64,
) -> SessionConnectivity {
    if last_seen_unix_ms == 0 {
        return current;
    }
    let age_ms = now_unix_ms.saturating_sub(last_seen_unix_ms);
    if age_ms >= CONNECTIVITY_DISCONNECTED_AFTER_MS {
        SessionConnectivity::Disconnected
    } else if age_ms >= CONNECTIVITY_DEGRADED_AFTER_MS && current == SessionConnectivity::Connected
    {
        SessionConnectivity::Degraded
    } else {
        current
    }
}

fn is_terminal_stage_record(record: &crate::types::StageExecutionRecord) -> bool {
    matches!(
        record.status,
        crate::types::StageLifecycleState::Skipped
            | crate::types::StageLifecycleState::Completed
            | crate::types::StageLifecycleState::Cancelled
            | crate::types::StageLifecycleState::Stopped
            | crate::types::StageLifecycleState::Failed
    )
}

fn solver_completion_record(
    execution: &crate::types::StageExecutionState,
) -> Option<&crate::types::StageExecutionRecord> {
    execution
        .active_stage_index
        .and_then(|index| execution.stages.get(index))
        .or_else(|| {
            execution.stages.iter().rev().find(|record| {
                is_terminal_stage_record(record)
                    && (record.converged
                        || record.reason.is_some()
                        || record.metric.is_some()
                        || record.metric_value.is_some())
            })
        })
        .or_else(|| {
            execution
                .stages
                .iter()
                .rev()
                .find(|record| is_terminal_stage_record(record))
        })
}

pub(crate) fn build_live_status(
    workspace_root: &std::path::Path,
    snapshot: &SessionStateResponse,
    display_sel: &CurrentDisplaySelection,
    display_presentation: &DisplayPresentationState,
    workspace_selection: &CurrentWorkspaceSelection,
    workspace_ribbon: &CurrentWorkspaceRibbon,
    workspace_layout: &CurrentWorkspaceLayout,
    request_scope_epoch: &str,
    commands_revision: u64,
    command_completion_revision: u64,
    connectivity: SessionConnectivity,
) -> LiveStatus {
    let solver_lifecycle = session_lifecycle_solver_code(snapshot);
    let lifecycle = lifecycle_contract(
        &solver_lifecycle,
        snapshot.runtime_status.can_accept_commands && !snapshot.runtime_status.is_busy,
        connectivity,
    );
    let explicit_session_dir = crate::router_v2::handlers::fs::explicit_session_dir(snapshot);
    let session = SessionSummary {
        session_id: snapshot.session.session_id.clone(),
        session_epoch: current_live_session_epoch(snapshot),
        request_scope_epoch: request_scope_epoch.to_string(),
        name: snapshot.session.problem_name.clone(),
        created_at: snapshot.session.started_at_unix_ms.to_string(),
        workspace_root: workspace_root.display().to_string(),
        session_dir: (!snapshot.session.session_dir.trim().is_empty())
            .then(|| snapshot.session.session_dir.clone()),
        script: crate::script::session_script_summary_for_session(
            workspace_root,
            explicit_session_dir.as_deref(),
            &snapshot.session.session_id,
            &snapshot.session.script_path,
            false,
        ),
    };

    let current_accepted_scalar = accepted_live_scalar_row(snapshot, request_scope_epoch);
    let run = snapshot.run.as_ref().map(|r| {
        let stage_exec = snapshot.stage_execution.as_ref();
        let crossover = snapshot.session.fem_crossover_decision.as_ref();
        RunSummary {
            run_id: r.run_id.clone(),
            stage_index: stage_exec.and_then(|se| se.active_stage_index).unwrap_or(0) as u32,
            stage_label: stage_exec
                .and_then(|se| se.active_stage_kind.clone())
                .unwrap_or_default(),
            stage_count: stage_exec.map(|se| se.total_stages as u32).unwrap_or(0),
            started_at: snapshot.session.started_at_unix_ms.to_string(),
            solver_steps: if crate::live_accepted_execution::docker_api_only_runtime() {
                current_accepted_scalar
                    .map(|row| row.step)
                    .unwrap_or_else(|| accepted_solver_steps(snapshot, &r.run_id))
            } else {
                r.total_steps as u64
            },
            solver_time: current_accepted_scalar
                .map(|row| row.time)
                .or(r.final_time)
                .or_else(|| snapshot.live_state.as_ref().map(|ls| ls.latest_step.time))
                .unwrap_or(0.0),
            requested_device: snapshot.session.requested_device.clone(),
            resolved_device: snapshot
                .session
                .resolved_device
                .clone()
                .unwrap_or_else(|| snapshot.session.requested_device.clone()),
            selection_reason: crossover
                .map(|decision| decision.reason.clone())
                .or_else(|| {
                    snapshot
                        .session
                        .resolved_fallback
                        .as_ref()
                        .map(|fallback| fallback.reason.clone())
                })
                .unwrap_or_else(|| "explicit_device_request".to_string()),
            calibration_id: crossover.and_then(|decision| decision.calibration_id.clone()),
            selection_confidence: crossover.and_then(|decision| decision.confidence),
            resolved_gpu_uuid: extract_run_gpu_field(snapshot, "resolved_gpu_uuid"),
            resolved_gpu_name: extract_run_gpu_field(snapshot, "resolved_gpu_name"),
            resolved_gpu_ordinal: extract_run_gpu_ordinal(snapshot),
        }
    });

    let ls = snapshot.live_state.as_ref();
    let latest = ls
        .map(|l| &l.latest_step)
        .filter(|step| step.is_physical_observation());
    let max_torque_apm = latest.and_then(|step| canonical_torque_apm(step.max_torque_Apm));
    let completion = snapshot
        .stage_execution
        .as_ref()
        .and_then(solver_completion_record);

    let stage_solver_method = completion
        .filter(|stage| stage.status != crate::types::StageLifecycleState::Pending)
        .and_then(|stage| stage.current_settle_step_method.as_deref())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            snapshot.stage_execution.as_ref().and_then(|se| {
                se.stages
                    .iter()
                    .rev()
                    .filter(|stage| stage.status != crate::types::StageLifecycleState::Pending)
                    .find_map(|stage| {
                        stage
                            .current_settle_step_method
                            .as_deref()
                            .map(str::trim)
                            .filter(|value| !value.is_empty())
                    })
            })
        })
        .map(str::to_owned);
    let resolved_relaxation_algorithm =
        relaxation_algorithm_from_metadata(snapshot.metadata.as_deref())
            .or_else(|| {
                completion
                    .filter(|stage| stage.status != crate::types::StageLifecycleState::Pending)
                    .and_then(|stage| stage.current_settle_step_method.as_deref())
                    .and_then(RelaxationAlgorithm::parse)
            })
            .or_else(|| {
                snapshot.stage_execution.as_ref().and_then(|se| {
                    se.stages
                        .iter()
                        .rev()
                        .filter(|stage| stage.status != crate::types::StageLifecycleState::Pending)
                        .find_map(|stage| {
                            stage
                                .current_settle_step_method
                                .as_deref()
                                .and_then(RelaxationAlgorithm::parse)
                        })
                })
            });

    let solver = SolverSummary {
        state: solver_lifecycle.clone(),
        algorithm: stage_solver_method
            .or_else(|| resolved_relaxation_algorithm.map(|algo| algo.as_str().to_owned())),
        relaxation_algorithm: resolved_relaxation_algorithm,
        dt: latest.map(|s| s.dt),
        max_torque_t: max_torque_apm.and_then(torque_t_from_apm),
        max_torque_apm,
        max_rhs_norm_per_s: latest.map(|s| s.max_dm_dt),
        max_torque: max_torque_apm,
        converged: completion.map(|record| record.converged),
    };

    let display = build_display_selection_response(&display_sel, &display_presentation);

    let is_fem = is_fem_snapshot(snapshot);
    let fdm_grid_shape = (!is_fem).then(|| fdm_grid_shape(snapshot, latest.map(|step| step.grid)));
    let cell_count = if is_fem {
        snapshot
            .fem_mesh
            .as_ref()
            .map(|m| m.cell_count() as u64)
            .unwrap_or(0)
    } else {
        fdm_grid_shape
            .map(|shape| shape[0] as u64 * shape[1] as u64 * shape[2] as u64)
            .unwrap_or(0)
    };
    let domain_generation_id = domain_generation_id(snapshot);
    let domain_generation_revision = domain_generation_revision(snapshot);

    let domain = DomainSummary {
        generation_id: domain_generation_id.clone(),
        discretization: if is_fem { "fem" } else { "fdm" }.into(),
        cell_count,
        source_scene_revision: crate::router_v2::handlers::meshing::mesh::mesh_source_scene_revision(
            snapshot,
        ),
    };

    let field_catalog_revision = field_catalog_revision(snapshot);
    let field_revision = field_revision(snapshot);
    let artifact_revision = artifact_revision(snapshot);
    let resources = ResourceRevisionMap {
        topology_revision: topology_revision(snapshot, domain_generation_revision),
        field_catalog_revision,
        field_revision,
        slice_revision: slice_revision(field_revision, display_sel.revision),
        artifact_revision,
        command_completion_revision,
        fields_revision: field_revision,
        scalars_revision: snapshot.scalar_revision,
        domain_generation_id: domain.generation_id.clone(),
        artifacts_revision: snapshot.artifacts.len() as u64,
        engine_log_revision: snapshot.engine_log.len() as u64,
        solver_profile_revision: snapshot.solver_profile.revision,
        display_revision: display_sel.revision,
        visualization_state_revision: display_sel.revision,
        mode_composition_revision: display_presentation.mode_composition.revision,
        workspace_revision: workspace_selection
            .revision
            .max(workspace_ribbon.revision)
            .max(workspace_layout.revision),
        mesh_revision: snapshot.mesh_revision,
        mesh_build_revision: snapshot.mesh_build_revision,
        commands_revision,
        stages_revision: snapshot.stage_execution_revision,
        simulation_preparation_revision: snapshot
            .simulation_preparation
            .as_ref()
            .map(|preparation| preparation.revision)
            .unwrap_or(0),
        scene_revision: snapshot.scene_document.as_ref().map(|scene| scene.revision),
        script_revision: snapshot.script_revision,
        session_files_revision: snapshot.session_files_revision,
        region_topology_revision: snapshot.region_realization_revisions.topology,
        region_membership_revision: snapshot.region_realization_revisions.membership,
        region_coefficients_revision: snapshot.region_realization_revisions.coefficients,
        region_initial_state_revision: snapshot.region_realization_revisions.initial_state,
    };

    let capabilities = CapabilityMap {
        structured_grid: !is_fem,
        explicit_topology: is_fem,
        binary_fields: true,
        cell_fields: true,
        node_fields: is_fem,
        scalar_history: true,
        eigen_modes: false,
        gpu_telemetry: true,
        preview_2d: true,
        preview_3d: true,
        algorithms_available: relaxation_algorithms_available(snapshot.scene_document.as_ref()
            .is_some_and(|scene| scene.study.fem_p2_formulation == Some(fullmag_ir::FemP2FormulationIR::LagrangeConsistent))),
        field_state_import_formats: vec![
            "field_state_json".to_string(),
            "ovf".to_string(),
            "npz".to_string(),
            "npy".to_string(),
            "zarr".to_string(),
            "h5".to_string(),
        ],
        active_lane: active_lane_capability_snapshot(snapshot, is_fem),
        transport_authoring: Some(crate::router_v2::handlers::transport_authoring_policy::transport_authoring_capabilities()),
        mtj_authoring: Some(crate::router_v2::handlers::mtj_authoring_policy::mtj_authoring_capabilities()),
        script_authoring: Some(crate::router_v2::handlers::model::script_authoring::script_authoring_capabilities()),
    };

    // Before the first physical step the source-qualified current observation
    // (for example the prepared state before Compute) supplies the energies.
    let observation = latest
        .is_none()
        .then(|| crate::accepted_field_materialization::current_energy_observation(snapshot))
        .flatten();
    let energies = match observation {
        Some(observation) => EnergySummary {
            total: Some(observation.total),
            exchange: Some(observation.exchange),
            demag: Some(observation.demag),
            zeeman: Some(observation.zeeman),
            anisotropy: Some(observation.anisotropy),
            dmi: Some(observation.dmi),
        },
        None => EnergySummary {
            total: latest.map(|s| s.e_total),
            exchange: latest.map(|s| s.e_ex),
            demag: latest.map(|s| s.e_demag),
            zeeman: latest.map(|s| s.e_ext),
            anisotropy: latest.map(|s| s.e_ani),
            dmi: latest.map(|s| s.e_dmi),
        },
    };

    let uptime = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        .saturating_sub(snapshot.session.started_at_unix_ms as u64 / 1000);
    let total_steps = latest.map(|s| s.step).unwrap_or(0);

    let steps_per_second = compat_end_to_end_steps_per_second(&snapshot.solver_profile);
    let metrics = MetricsSummary {
        uptime_seconds: uptime,
        total_steps,
        steps_per_second,
    };
    let solver_energy_current_available = crate::router_v2::handlers::simulation::runtime::current_solver_energy_resource_for_snapshot(
        snapshot,
        request_scope_epoch,
    )
    .is_some();

    LiveStatus {
        api_contract_version: "1.0.0".into(),
        runtime_bundle_version: fullmag_build_info::version().to_string(),
        session,
        run,
        solver,
        lifecycle,
        display,
        domain,
        resources,
        capabilities,
        energies,
        solver_energy_current_available,
        metrics,
        gpu_reservation: None,
    }
}

fn extract_run_gpu_selection_meta(snapshot: &SessionStateResponse) -> Option<&serde_json::Map<String, Value>> {
    let meta = snapshot.metadata.as_deref()?;
    meta.get("execution")
        .and_then(|exec| exec.get("gpu_selection"))
        .or_else(|| meta.get("gpu_selection"))
        .and_then(Value::as_object)
}

fn extract_run_gpu_field(snapshot: &SessionStateResponse, field: &str) -> Option<String> {
    extract_run_gpu_selection_meta(snapshot)
        .and_then(|obj| obj.get(field))
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn extract_run_gpu_ordinal(snapshot: &SessionStateResponse) -> Option<u32> {
    extract_run_gpu_selection_meta(snapshot)
        .and_then(|obj| obj.get("resolved_cuda_ordinal"))
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
}

pub(crate) fn lifecycle_contract(
    solver: &str,
    runtime_accepts_commands: bool,
    connectivity: SessionConnectivity,
) -> crate::schemas::status::SessionLifecycleSummary {
    let terminal = terminal_solver_lifecycle(solver);
    crate::schemas::status::SessionLifecycleSummary {
        solver: solver.to_string(),
        session_resource: if terminal {
            crate::schemas::status::SessionResourceLifecycle::Tombstoned
        } else {
            crate::schemas::status::SessionResourceLifecycle::Active
        },
        connectivity,
        commandability: if terminal {
            crate::schemas::status::SessionCommandability::ReadOnly
        } else if runtime_accepts_commands && connectivity == SessionConnectivity::Connected {
            crate::schemas::status::SessionCommandability::Allowed
        } else {
            crate::schemas::status::SessionCommandability::Forbidden
        },
    }
}

/// The accepted scalar pin is current only when it belongs to the exact active
/// run scope and the sole active accepted stage reports the same worker stats
/// clock. This prevents a prepared-state row or a previous stage's reused
/// (step, time) pair from overriding a live solver clock.
pub(crate) fn accepted_live_scalar_row<'a>(
    snapshot: &'a SessionStateResponse,
    request_scope_epoch: &str,
) -> Option<&'a crate::types::ScalarRow> {
    let run = snapshot.run.as_ref()?;
    select_current_accepted_scalar_row(
        &snapshot.session.session_id,
        &run.session_id,
        &run.run_id,
        snapshot.scalar_revision,
        &snapshot.scalar_rows,
        snapshot.latest_scalar_source.as_ref(),
        snapshot.stage_execution.as_ref(),
        request_scope_epoch,
        crate::session::effective_runtime_status_code(snapshot) == "running",
    )
}

fn select_current_accepted_scalar_row<'a>(
    session_id: &str,
    run_session_id: &str,
    run_id: &str,
    scalar_revision: u64,
    scalar_rows: &'a [crate::types::ScalarRow],
    source_state: Option<&crate::types::CurrentScalarSourceState>,
    stage_execution: Option<&crate::types::StageExecutionState>,
    request_scope_epoch: &str,
    runtime_is_running: bool,
) -> Option<&'a crate::types::ScalarRow> {
    if !runtime_is_running || run_session_id != session_id {
        return None;
    }
    let source_state = source_state?;
    let source = source_state.public_source.as_ref()?;
    let accepted_live_identity = source_state.accepted_live_identity.as_ref()?;
    let active_live_identity = source_state.active_live_identity.as_ref()?;
    if accepted_live_identity != active_live_identity
        || accepted_live_identity.run_id != run_id
        || source.session_id != session_id
        || source.run_id != run_id
        || source.request_scope_epoch != request_scope_epoch
        || source.scalar_revision != scalar_revision
    {
        return None;
    }
    let row = scalar_rows.last()?;
    if !row.is_physical_observation()
        || row.step != source.source_step
        || !row.time.is_finite()
        || row.time < 0.0
    {
        return None;
    }

    let execution = stage_execution?;
    if execution.runtime_state != crate::types::RuntimeLifecycleState::Running
        || execution
            .stages
            .iter()
            .filter(|stage| stage.status == crate::types::StageLifecycleState::Running)
            .count()
            != 1
    {
        return None;
    }
    let active_index = execution.active_stage_index?;
    let stage = execution.stages.get(active_index)?;
    if stage.status != crate::types::StageLifecycleState::Running
        || stage.stage_id.as_deref() != Some(accepted_live_identity.step_id.as_str())
        || stage.applied_step != Some(row.step)
        || stage.applied_time_seconds != Some(row.time)
    {
        return None;
    }
    Some(row)
}

pub(crate) fn accepted_solver_steps(snapshot: &SessionStateResponse, run_id: &str) -> u64 {
    let Some(magnetization) = snapshot.latest_fields.get("m") else {
        return 0;
    };
    let Some(accepted_state) = magnetization.get("accepted_state_ref") else {
        return 0;
    };
    let Some(accepted_id) = accepted_state.get("id") else {
        return 0;
    };
    if accepted_id.get("run_id").and_then(Value::as_str) != Some(run_id) {
        return 0;
    }

    let Some(source_step) = magnetization.get("source_step").and_then(Value::as_u64) else {
        return 0;
    };
    let Some(accepted_step) = accepted_id.get("accepted_step").and_then(Value::as_u64) else {
        return 0;
    };
    let Some(observation_frame) = magnetization.get("observation_frame").and_then(|value| {
        serde_json::from_value::<crate::schemas::common::AcceptedObservationFrameRef>(value.clone())
            .ok()
    }) else {
        return 0;
    };
    let expected_session_epoch = format!(
        "{}@{}",
        snapshot.session.session_id, snapshot.session.started_at_unix_ms
    );
    if source_step != accepted_step
        || observation_frame.source_step != source_step
        || observation_frame.session_epoch != expected_session_epoch
    {
        return 0;
    }

    source_step
}

fn terminal_solver_lifecycle(solver: &str) -> bool {
    solver == "closed"
}

fn session_lifecycle_solver_code(snapshot: &SessionStateResponse) -> String {
    if snapshot.session.status == "closed" {
        "closed".to_string()
    } else {
        crate::session::effective_runtime_status_code(snapshot)
    }
}

pub(crate) fn session_epoch(
    session_id: &str,
    started_at_unix_ms: u128,
    finished_at_unix_ms: u128,
    terminal_session_resource: bool,
) -> String {
    if terminal_session_resource {
        format!("{session_id}@{started_at_unix_ms}:tombstone:{finished_at_unix_ms}")
    } else {
        format!("{session_id}@{started_at_unix_ms}")
    }
}

/// Canonical browser-visible identity for a current session resource.
///
/// This is deliberately distinct from the internal monotonic
/// `current_live_session_epoch` used by request-context fences. The browser
/// receives this value in `LiveStatus.session.session_epoch` and echoes it in
/// `x-fullmag-session-scope`.
pub(crate) fn current_live_session_epoch(snapshot: &SessionStateResponse) -> String {
    let solver_lifecycle = session_lifecycle_solver_code(snapshot);
    let lifecycle = lifecycle_contract(
        &solver_lifecycle,
        snapshot.runtime_status.can_accept_commands && !snapshot.runtime_status.is_busy,
        SessionConnectivity::Connected,
    );
    let terminal_session_resource =
        lifecycle.session_resource == SessionResourceLifecycle::Tombstoned;
    session_epoch(
        &snapshot.session.session_id,
        snapshot.session.started_at_unix_ms,
        snapshot.session.finished_at_unix_ms,
        terminal_session_resource,
    )
}

pub(crate) const ACTIVE_LANE_OPERATION_IDS: [&str; 36] = [
    "grid_build",
    "shared_mesh_build",
    "field_quantity",
    "vectors",
    "surface_coloring",
    "air_void_overlay",
    "region_membership",
    "hover_select_cell",
    "initial_magnetization.uniform",
    "initial_magnetization.vortex",
    "initial_magnetization.preset_v2",
    "initial_magnetization.sampled_field",
    "interaction.exchange",
    "interaction.demag",
    "interaction.dmi",
    "interaction.zeeman",
    "interaction.current_transport",
    "interaction.spin_torque",
    "interaction.sot",
    "interaction.stt",
    "interaction.interfacial_dmi",
    "interaction.rotated_interfacial_dmi",
    "interaction.bulk_dmi",
    "interaction.uniaxial_anisotropy",
    "interaction.cubic_anisotropy",
    "interaction.oersted",
    "interaction.oersted_field",
    "interaction.magnetoelastic",
    "interaction.thermal",
    "interaction.frozen_spins",
    "constraint.frozen_spins",
    "study.relaxation",
    "study.time_integration",
    "study.eigenmodes",
    "study.frequency_response",
    "study.fft",
];

pub(crate) fn active_lane_capability_snapshot(
    snapshot: &SessionStateResponse,
    is_fem: bool,
) -> ActiveLaneCapabilitySnapshot {
    // Authoring identity belongs to the accepted scene, not the last run.
    // A missing runtime/capability resolution must not hide the model method.
    let scene_study = snapshot.scene_document.as_ref().map(|scene| &scene.study);
    let authored_intent_source = if scene_study.is_some() {
        "scene.study.requested_execution"
    } else {
        "problem_ir.runtime_selection"
    };
    let authored_backend = scene_study
        .map(|study| study.requested_backend.as_str())
        .unwrap_or(snapshot.session.requested_backend.as_str());
    let authored = ActiveLaneIdentity {
        backend: authored_backend.to_string(),
        discretization: normalize_lane_discretization(authored_backend, "unknown"),
        device: scene_study
            .map(|study| study.requested_device.clone())
            .unwrap_or_else(|| snapshot.session.authored_requested_device.clone()),
        precision: scene_study
            .map(|study| study.requested_precision.clone())
            .unwrap_or_else(|| snapshot.session.requested_precision.clone()),
        mode: scene_study
            .map(|study| study.requested_mode.clone())
            .unwrap_or_else(|| snapshot.session.requested_mode.clone()),
    };
    let requested = ActiveLaneIdentity {
        backend: snapshot.session.requested_backend.clone(),
        discretization: normalize_lane_discretization(
            &snapshot.session.requested_backend,
            if is_fem { "fem" } else { "fdm" },
        ),
        device: snapshot.session.requested_device.clone(),
        precision: snapshot.session.requested_precision.clone(),
        mode: snapshot.session.requested_mode.clone(),
    };
    let session_resolution = (
        snapshot.session.resolved_backend.as_ref(),
        snapshot.session.resolved_device.as_ref(),
        snapshot.session.resolved_precision.as_ref(),
        snapshot.session.resolved_mode.as_ref(),
    );
    let metadata_resolution = || {
        let execution = snapshot.metadata.as_ref()?.get("resolved_execution")?;
        Some((
            execution.get("backend")?.as_str()?,
            execution.get("device")?.as_str()?,
            execution.get("precision")?.as_str()?,
            execution.get("mode")?.as_str()?,
        ))
    };
    let resolved = match session_resolution {
        (Some(backend), Some(device), Some(precision), Some(mode)) => Some(ActiveLaneIdentity {
            discretization: normalize_lane_discretization(
                backend,
                if is_fem { "fem" } else { "fdm" },
            ),
            backend: backend.clone(),
            device: device.clone(),
            precision: precision.clone(),
            mode: mode.clone(),
        }),
        (None, None, None, None) => {
            metadata_resolution().map(|(backend, device, precision, mode)| ActiveLaneIdentity {
                discretization: normalize_lane_discretization(
                    backend,
                    if is_fem { "fem" } else { "fdm" },
                ),
                backend: backend.to_string(),
                device: device.to_string(),
                precision: precision.to_string(),
                mode: mode.to_string(),
            })
        }
        _ => None,
    };
    let resolved = resolved.filter(|session_or_fallback| {
        let Some((backend, device, precision, mode)) = metadata_resolution() else {
            return true;
        };
        session_or_fallback.backend == backend
            && session_or_fallback.device == device
            && session_or_fallback.precision == precision
            && session_or_fallback.mode == mode
    });
    let fallback = snapshot
        .session
        .resolved_fallback
        .as_ref()
        .map(|value| ActiveLaneFallback {
            occurred: value.occurred,
            original_engine: value.original_engine.clone(),
            fallback_engine: value.fallback_engine.clone(),
            reason: value.reason.clone(),
            message: value.message.clone(),
        });

    let Some(planner) = snapshot.capabilities.as_ref() else {
        return ActiveLaneCapabilitySnapshot {
            schema_version: "active-lane-capabilities.v2".into(),
            authored,
            requested,
            resolved: None,
            fallback,
            source: ActiveLaneCapabilitySource {
                kind: "unavailable".into(),
                capability_profile_version: None,
                engine_id: None,
                authored_intent: authored_intent_source.into(),
                effective_request: "session.runtime_resolution".into(),
            },
            qualification: ActiveLaneQualification {
                status: "not_asserted".into(),
                reason: "Planner capability snapshot is unavailable; scientific qualification is not asserted.".into(),
            },
            operations: stale_active_lane_operations(
                "Planner capability snapshot is unavailable; operation support is stale.",
                "planner_capability_snapshot",
            ),
        };
    };

    if resolved.is_none() {
        return ActiveLaneCapabilitySnapshot {
            schema_version: "active-lane-capabilities.v2".into(),
            authored,
            requested,
            resolved: None,
            fallback,
            source: ActiveLaneCapabilitySource {
                kind: "planner".into(),
                capability_profile_version: Some(planner.capability_profile_version.clone()),
                engine_id: Some(planner.engine_id.as_str().to_string()),
                authored_intent: authored_intent_source.into(),
                effective_request: "session.runtime_resolution".into(),
            },
            qualification: ActiveLaneQualification {
                status: "not_asserted".into(),
                reason: "Execution lane is unresolved; scientific qualification is not asserted."
                    .into(),
            },
            operations: stale_active_lane_operations(
                "Execution lane is unresolved; operation support cannot be selected from requested intent.",
                "resolved_lane_identity",
            ),
        };
    }

    let discretization = resolved
        .as_ref()
        .map(|lane| lane.discretization.as_str())
        .expect("resolved lane checked above");
    let operations = active_lane_operations(planner, discretization);
    ActiveLaneCapabilitySnapshot {
        schema_version: "active-lane-capabilities.v2".into(),
        authored,
        requested,
        resolved,
        fallback,
        source: ActiveLaneCapabilitySource {
            kind: "planner".into(),
            capability_profile_version: Some(planner.capability_profile_version.clone()),
            engine_id: Some(planner.engine_id.as_str().to_string()),
            authored_intent: authored_intent_source.into(),
            effective_request: "session.runtime_resolution".into(),
        },
        qualification: ActiveLaneQualification {
            status: "not_asserted".into(),
            reason: "Planner capability availability is separate from workload-scoped scientific qualification evidence.".into(),
        },
        operations,
    }
}

fn stale_active_lane_operations(
    reason: &str,
    requirement: &str,
) -> BTreeMap<String, ActiveLaneOperationCapability> {
    ACTIVE_LANE_OPERATION_IDS
        .into_iter()
        .map(|id| {
            (
                id.to_string(),
                operation(ActiveLaneCapabilityState::Stale, reason, [requirement]),
            )
        })
        .collect()
}

fn active_lane_operations(
    planner: &fullmag_runner::BackendCapabilities,
    discretization: &str,
) -> BTreeMap<String, ActiveLaneOperationCapability> {
    let is_fdm = discretization == "fdm";
    let is_fem = discretization == "fem";
    let has_fields =
        !planner.preview_quantities.is_empty() || !planner.snapshot_quantities.is_empty();
    let has_term = |terms: &[&str]| {
        planner
            .supported_terms
            .iter()
            .any(|term| terms.iter().any(|candidate| term == candidate))
    };
    let has_prefixed_term = |prefixes: &[&str]| {
        planner.supported_terms.iter().any(|term| {
            prefixes
                .iter()
                .any(|prefix| term == prefix || term.starts_with(&format!("{prefix}_")))
        })
    };
    let supported = |reason: &str, requires: &[&str]| {
        operation(
            ActiveLaneCapabilityState::Supported,
            reason,
            requires.iter().copied(),
        )
    };
    let unsupported = |reason: &str, requires: &[&str]| {
        operation(
            ActiveLaneCapabilityState::Unsupported,
            reason,
            requires.iter().copied(),
        )
    };
    let semantic_only = |reason: &str, requires: &[&str]| {
        operation(
            ActiveLaneCapabilityState::SemanticOnly,
            reason,
            requires.iter().copied(),
        )
    };
    let term_operation = |available: bool, term: &str| {
        if available {
            supported(
                "The resolved planner lane advertises this interaction as executable.",
                &[term],
            )
        } else {
            unsupported(
                "The resolved planner lane does not advertise this interaction.",
                &[term],
            )
        }
    };
    let eigen_engine = planner.engine_id.as_str().contains("eigen");
    let frequency_engine = planner.engine_id.as_str().contains("frequency_response");
    let time_domain_engine = !eigen_engine && !frequency_engine;
    let frozen_spins = planner.feature_capabilities.get("constraint.frozen_spins");
    let frozen_spins_executable = frozen_spins.is_some_and(|feature| {
        matches!(
            feature.status,
            fullmag_ir::FemMixedTopologyCapabilityStatusIR::ReferenceExecutable
                | fullmag_ir::FemMixedTopologyCapabilityStatusIR::DevelopmentExecutable
                | fullmag_ir::FemMixedTopologyCapabilityStatusIR::PartialProductionExecutable
                | fullmag_ir::FemMixedTopologyCapabilityStatusIR::Implemented
                | fullmag_ir::FemMixedTopologyCapabilityStatusIR::ProductionExecutable
                | fullmag_ir::FemMixedTopologyCapabilityStatusIR::Validated
        )
    });
    let frozen_spins_operation = || {
        if frozen_spins_executable {
            supported(
                frozen_spins
                    .map(|feature| feature.reason.as_str())
                    .unwrap_or("Frozen Spins execution is available for the resolved lane."),
                &["planner_feature:constraint.frozen_spins"],
            )
        } else {
            unsupported(
                frozen_spins
                    .map(|feature| feature.reason.as_str())
                    .unwrap_or(
                    "The resolved planner profile does not publish Frozen Spins execution support.",
                ),
                &["planner_feature:constraint.frozen_spins"],
            )
        }
    };

    BTreeMap::from([
        (
            "grid_build".into(),
            if is_fdm {
                supported(
                    "FDM grid and membership masks are rebuilt by an atomic execution-plan replan.",
                    &["discretization:fdm", "operation:fdm_grid_refresh"],
                )
            } else {
                unsupported(
                    "Structured-grid refresh is not applicable to the resolved lane.",
                    &["discretization:fdm"],
                )
            },
        ),
        (
            "shared_mesh_build".into(),
            if is_fem {
                supported(
                    "Shared-domain mesh build is owned by the resolved FEM lane.",
                    &["discretization:fem"],
                )
            } else {
                unsupported(
                    "Shared-domain mesh build is not applicable to the resolved lane.",
                    &["discretization:fem"],
                )
            },
        ),
        (
            "field_quantity".into(),
            if has_fields {
                supported(
                    "The planner advertises field quantities for the resolved lane.",
                    &["planner:field_quantities"],
                )
            } else {
                unsupported(
                    "The planner advertises no field quantities for the resolved lane.",
                    &["planner:field_quantities"],
                )
            },
        ),
        (
            "vectors".into(),
            if has_fields {
                supported(
                    "Vector rendering can consume planner-advertised field quantities.",
                    &["field_quantity"],
                )
            } else {
                unsupported(
                    "Vector rendering requires a planner-advertised field quantity.",
                    &["field_quantity"],
                )
            },
        ),
        (
            "surface_coloring".into(),
            if has_fields {
                supported(
                    "Surface coloring can consume planner-advertised field quantities.",
                    &["field_quantity"],
                )
            } else {
                unsupported(
                    "Surface coloring requires a planner-advertised field quantity.",
                    &["field_quantity"],
                )
            },
        ),
        (
            "air_void_overlay".into(),
            semantic_only(
                "Air/void presentation semantics exist, but the planner profile does not publish current domain-resource readiness.",
                &["domain_metadata:compatible"],
            ),
        ),
        (
            "region_membership".into(),
            semantic_only(
                "Region-membership semantics exist, but the planner profile does not publish current membership-resource readiness.",
                &[
                    "domain_metadata:compatible",
                    "region_membership_resource:compatible",
                ],
            ),
        ),
        (
            "hover_select_cell".into(),
            if is_fdm {
                supported(
                    "Cell hover and selection are supported for structured FDM domains.",
                    &["discretization:fdm", "region_membership"],
                )
            } else {
                unsupported(
                    "Cell hover and selection are specific to structured FDM domains.",
                    &["discretization:fdm"],
                )
            },
        ),
        (
            "initial_magnetization.uniform".into(),
            if is_fdm || is_fem {
                supported(
                    "Uniform initial magnetization is executable in the resolved FDM/FEM lane.",
                    &["initial_magnetization:uniform", "resolved_lane_identity"],
                )
            } else {
                unsupported(
                    "Uniform initial magnetization requires a resolved FDM or FEM lane.",
                    &["discretization:fdm_or_fem"],
                )
            },
        ),
        (
            "initial_magnetization.vortex".into(),
            if is_fdm || is_fem {
                supported(
                    "Vortex initial magnetization is executable in the resolved FDM/FEM lane.",
                    &["initial_magnetization:vortex", "resolved_lane_identity"],
                )
            } else {
                unsupported(
                    "Vortex initial magnetization requires a resolved FDM or FEM lane.",
                    &["discretization:fdm_or_fem"],
                )
            },
        ),
        (
            "initial_magnetization.preset_v2".into(),
            if is_fdm || is_fem {
                supported(
                    "Analytic v2 texture presets are executable in the resolved FDM/FEM lane.",
                    &["initial_magnetization:preset_v2", "resolved_lane_identity"],
                )
            } else {
                unsupported(
                    "Analytic v2 texture presets require a resolved FDM or FEM lane.",
                    &["discretization:fdm_or_fem"],
                )
            },
        ),
        (
            "initial_magnetization.sampled_field".into(),
            if is_fdm || is_fem {
                supported(
                    "Imported sampled-field initial magnetization is executable in the resolved FDM/FEM lane.",
                    &[
                        "initial_magnetization:sampled_field",
                        "resolved_lane_identity",
                    ],
                )
            } else {
                unsupported(
                    "Imported sampled-field initial magnetization requires a resolved FDM or FEM lane.",
                    &["discretization:fdm_or_fem"],
                )
            },
        ),
        (
            "interaction.exchange".into(),
            term_operation(has_term(&["exchange"]), "interaction:exchange"),
        ),
        (
            "interaction.demag".into(),
            term_operation(
                !planner.supported_demag_realizations.is_empty() || has_prefixed_term(&["demag"]),
                "interaction:demag",
            ),
        ),
        (
            "interaction.dmi".into(),
            term_operation(
                has_term(&["interfacial_dmi", "rotated_interfacial_dmi", "bulk_dmi"]),
                "interaction:dmi",
            ),
        ),
        (
            "interaction.zeeman".into(),
            term_operation(has_term(&["zeeman"]), "interaction:zeeman"),
        ),
        (
            "interaction.current_transport".into(),
            term_operation(
                has_term(&["current_transport", "stt", "sot", "oersted"]),
                "interaction:current_transport",
            ),
        ),
        (
            "interaction.spin_torque".into(),
            term_operation(has_term(&["stt", "sot"]), "interaction:spin_torque"),
        ),
        (
            "interaction.sot".into(),
            term_operation(has_term(&["sot"]), "interaction:sot"),
        ),
        (
            "interaction.stt".into(),
            term_operation(has_term(&["stt"]), "interaction:stt"),
        ),
        (
            "interaction.interfacial_dmi".into(),
            term_operation(
                has_term(&["interfacial_dmi"]),
                "interaction:interfacial_dmi",
            ),
        ),
        (
            "interaction.rotated_interfacial_dmi".into(),
            term_operation(
                has_term(&["rotated_interfacial_dmi"]),
                "interaction:rotated_interfacial_dmi",
            ),
        ),
        (
            "interaction.bulk_dmi".into(),
            term_operation(has_term(&["bulk_dmi"]), "interaction:bulk_dmi"),
        ),
        (
            "interaction.uniaxial_anisotropy".into(),
            term_operation(
                has_term(&["uniaxial_anisotropy"]),
                "interaction:uniaxial_anisotropy",
            ),
        ),
        (
            "interaction.cubic_anisotropy".into(),
            term_operation(
                has_term(&["cubic_anisotropy"]),
                "interaction:cubic_anisotropy",
            ),
        ),
        (
            "interaction.oersted".into(),
            term_operation(has_term(&["oersted"]), "interaction:oersted"),
        ),
        (
            "interaction.oersted_field".into(),
            term_operation(has_term(&["oersted"]), "interaction:oersted_field"),
        ),
        (
            "interaction.magnetoelastic".into(),
            term_operation(has_term(&["magnetoelastic"]), "interaction:magnetoelastic"),
        ),
        (
            "interaction.thermal".into(),
            term_operation(has_term(&["thermal"]), "interaction:thermal"),
        ),
        ("interaction.frozen_spins".into(), frozen_spins_operation()),
        ("constraint.frozen_spins".into(), frozen_spins_operation()),
        (
            "study.relaxation".into(),
            if time_domain_engine {
                supported(
                    "The resolved planner capability profile is a time-domain lane.",
                    &["planner:time_domain_lane"],
                )
            } else {
                unsupported(
                    "The resolved planner capability profile is not a time-domain lane.",
                    &["planner:time_domain_lane"],
                )
            },
        ),
        (
            "study.time_integration".into(),
            if time_domain_engine {
                supported(
                    "The resolved planner capability profile is a time-domain lane.",
                    &["planner:time_domain_lane"],
                )
            } else {
                unsupported(
                    "The resolved planner capability profile is not a time-domain lane.",
                    &["planner:time_domain_lane"],
                )
            },
        ),
        (
            "study.eigenmodes".into(),
            if eigen_engine
                || planner.supports_coupled_eigenmodes
                || matches!(
                    planner.engine_id,
                    fullmag_runner::RuntimeEngineId::FemCpuNative
                        | fullmag_runner::RuntimeEngineId::FemNativeGpu
                )
            {
                supported(
                    "The resolved planner lane advertises eigenmode execution.",
                    &["planner:eigenmodes"],
                )
            } else {
                semantic_only(
                    "Eigenmode authoring exists, but the resolved planner lane does not advertise executable support.",
                    &["planner:eigenmodes"],
                )
            },
        ),
        (
            "study.frequency_response".into(),
            if frequency_engine || planner.supports_frequency_response {
                supported(
                    "The resolved planner lane advertises frequency-response execution.",
                    &["planner:frequency_response"],
                )
            } else {
                semantic_only(
                    "Frequency-response authoring exists, but the resolved planner lane does not advertise executable support.",
                    &["planner:frequency_response"],
                )
            },
        ),
        (
            "study.fft".into(),
            if has_fields {
                supported(
                    "FFT post-processing can consume planner-advertised field quantities.",
                    &["field_quantity"],
                )
            } else {
                unsupported(
                    "FFT post-processing requires planner-advertised field quantities.",
                    &["field_quantity"],
                )
            },
        ),
    ])
}

fn operation(
    state: ActiveLaneCapabilityState,
    reason: &str,
    requires: impl IntoIterator<Item = impl Into<String>>,
) -> ActiveLaneOperationCapability {
    use crate::schemas::status::ActiveLaneCapabilityReasonCode;

    let reason_code = match state {
        ActiveLaneCapabilityState::Supported => ActiveLaneCapabilityReasonCode::CapabilitySupported,
        ActiveLaneCapabilityState::SemanticOnly => {
            ActiveLaneCapabilityReasonCode::CapabilitySemanticOnly
        }
        ActiveLaneCapabilityState::Deferred => ActiveLaneCapabilityReasonCode::CapabilityDeferred,
        ActiveLaneCapabilityState::Unsupported => {
            ActiveLaneCapabilityReasonCode::CapabilityUnsupported
        }
        ActiveLaneCapabilityState::Stale => ActiveLaneCapabilityReasonCode::CapabilityStale,
    };
    ActiveLaneOperationCapability {
        state,
        reason_code,
        reason: reason.into(),
        requires: requires.into_iter().map(Into::into).collect(),
    }
}

fn normalize_lane_discretization(value: &str, fallback: &str) -> String {
    let normalized = value.to_ascii_lowercase();
    if normalized == "auto" {
        "auto".into()
    } else if normalized.contains("hybrid") {
        "hybrid".into()
    } else if normalized.contains("fem") {
        "fem".into()
    } else if normalized.contains("fdm") {
        "fdm".into()
    } else {
        fallback.into()
    }
}

pub(crate) fn relaxation_algorithm_from_metadata(metadata: Option<&Value>) -> Option<RelaxationAlgorithm> {
    metadata
        .and_then(|value| value.get("relaxation_algorithm"))
        .and_then(Value::as_str)
        .or_else(|| {
            metadata
                .and_then(|value| value.get("execution_plan"))
                .and_then(|value| value.get("backend_plan"))
                .and_then(|value| value.get("relax_algorithm"))
                .and_then(Value::as_str)
        })
        .or_else(|| metadata?.pointer("/execution_plan/backend_plan/relaxation/algorithm")?.as_str())
        .and_then(RelaxationAlgorithm::parse)
}

/// Classify the domain resource representation using the existing
/// `is_fdm_snapshot` precedence for explicit FDM plans and artifact layouts.
/// This does not resolve or change the active runtime lane. If no mesh exists,
/// explicit FEM backend metadata can still classify the domain as FEM.
pub(crate) fn is_fem_snapshot(snapshot: &SessionStateResponse) -> bool {
    if is_fdm_snapshot(snapshot) {
        return false;
    }
    if snapshot.fem_mesh.is_some() {
        return true;
    }

    let metadata_backend = snapshot.metadata.as_ref().and_then(|metadata| {
        metadata
            .get("execution_plan")
            .and_then(|plan| plan.get("backend_plan"))
            .and_then(|plan| plan.get("kind"))
            .and_then(Value::as_str)
            .or_else(|| {
                metadata
                    .get("artifact_layout")
                    .and_then(|layout| layout.get("backend"))
                    .and_then(Value::as_str)
            })
    });
    metadata_backend
        .or(snapshot.session.resolved_backend.as_deref())
        // Before materialization there is no executable mesh yet. Preserve
        // an explicit authored FEM domain instead of advertising FDM grid 0;
        // this classifies representation and does not resolve an engine.
        .or_else(|| (snapshot.fem_mesh.is_none()
            && snapshot.session.requested_backend.eq_ignore_ascii_case("fem"))
            .then_some("fem"))
        .is_some_and(|backend| backend.to_ascii_lowercase().contains("fem"))
}

pub(crate) fn topology_revision(snapshot: &SessionStateResponse, domain_generation_id: u64) -> u64 {
    if is_fem_snapshot(snapshot) {
        if snapshot.fem_mesh.is_some() {
            snapshot.mesh_revision
        } else {
            0
        }
    } else {
        domain_generation_id
    }
}

/// Stable, non-numeric identity for a selected FEM lane without a mesh. The
/// resource loader only treats positive numeric revisions as materialized.
const FEM_UNMATERIALIZED_DOMAIN_GENERATION_ID: &str = "fem:unmaterialized";

pub(crate) fn domain_generation_id(snapshot: &SessionStateResponse) -> String {
    if is_fem_snapshot(snapshot) && snapshot.fem_mesh.is_none() {
        return FEM_UNMATERIALIZED_DOMAIN_GENERATION_ID.to_string();
    }
    if !is_fdm_snapshot(snapshot) {
        if let Some(generation_id) = snapshot
            .fem_mesh
            .as_ref()
            .and_then(|m| m.generation_id.as_deref())
        {
            return generation_id.to_string();
        }
    }

    fdm_grid_fingerprint(snapshot)
        .map(str::to_string)
        .unwrap_or_else(|| fdm_domain_generation_id(snapshot).to_string())
}

pub(crate) fn domain_generation_revision(snapshot: &SessionStateResponse) -> u64 {
    if is_fem_snapshot(snapshot) && snapshot.fem_mesh.is_none() {
        return 0;
    }
    if !is_fdm_snapshot(snapshot) {
        if let Some(generation_id) = snapshot
            .fem_mesh
            .as_ref()
            .and_then(|mesh| mesh.generation_id.as_deref())
        {
            return fnv1a_hash_bytes(1469598103934665603_u64, generation_id.as_bytes()).max(1);
        }
    }
    fdm_domain_generation_id(snapshot)
}

pub(crate) fn fdm_grid_fingerprint(snapshot: &SessionStateResponse) -> Option<&str> {
    snapshot
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get("execution_plan"))
        .and_then(|plan| plan.get("backend_plan"))
        .and_then(|backend_plan| backend_plan.get("grid_certificate"))
        .and_then(|certificate| certificate.get("grid_fingerprint"))
        .and_then(Value::as_str)
}

pub(crate) fn fdm_grid_shape(
    snapshot: &SessionStateResponse,
    latest_grid_shape: Option<[u32; 3]>,
) -> [u32; 3] {
    if let Some(shape) = latest_grid_shape.filter(|shape| shape.iter().all(|value| *value > 0)) {
        return shape;
    }

    snapshot
        .metadata
        .as_ref()
        .and_then(|metadata| {
            metadata
                .get("artifact_layout")
                .filter(|layout| {
                    layout
                        .get("backend")
                        .and_then(Value::as_str)
                        .is_some_and(is_fdm_backend_kind)
                })
                .and_then(|layout| {
                    layout
                        .get("grid_cells")
                        .or_else(|| layout.get("grid_shape"))
                        .or_else(|| layout.get("shape"))
                        .or_else(|| layout.get("common_cells"))
                })
                .or_else(|| {
                    metadata
                        .get("execution_plan")
                        .and_then(|plan| plan.get("backend_plan"))
                        .and_then(|backend_plan| backend_plan.get("grid"))
                        .and_then(|grid| grid.get("cells"))
                        .or_else(|| {
                            metadata
                                .get("execution_plan")
                                .and_then(|plan| plan.get("backend_plan"))
                                .and_then(|backend_plan| backend_plan.get("common_cells"))
                        })
                })
        })
        .and_then(value_array3_u32_positive)
        .unwrap_or([0, 0, 0])
}

fn fdm_domain_generation_id(snapshot: &SessionStateResponse) -> u64 {
    let latest_grid_shape = snapshot
        .live_state
        .as_ref()
        .map(|state| state.latest_step.grid);
    let grid_shape = fdm_grid_shape(snapshot, latest_grid_shape);
    if grid_shape.iter().all(|value| *value == 0) {
        return 0;
    }

    let mut revision = fnv1a_hash_bytes(0xcbf29ce484222325, b"fdm-domain-v1");
    for value in grid_shape {
        revision = fnv1a_hash_u64(revision, value as u64);
    }

    if let Some((origin, spacing)) = fdm_grid_geometry(snapshot) {
        revision = fnv1a_hash_bytes(revision, b"layout");
        revision = fnv1a_hash_f64_array(revision, origin);
        revision = fnv1a_hash_f64_array(revision, spacing);
    }

    revision.max(1)
}

fn fdm_artifact_layout(snapshot: &SessionStateResponse) -> Option<&Value> {
    snapshot
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get("artifact_layout"))
        .filter(|layout| {
            layout
                .get("backend")
                .and_then(Value::as_str)
                .is_some_and(is_fdm_backend_kind)
        })
}

/// Resolve the physical geometry of an FDM domain from the published artifact
/// layout or, for multilayer plans, from the planner-owned grid certificate.
/// The latter is intentionally the fallback because `field_layout` stores
/// multilayer native layers rather than duplicating common-grid coordinates at
/// the top level.
pub(crate) fn fdm_grid_geometry(snapshot: &SessionStateResponse) -> Option<([f64; 3], [f64; 3])> {
    let metadata = snapshot.metadata.as_ref()?;
    if let Some(layout) = fdm_artifact_layout(snapshot) {
        if let Some(geometry) = fdm_geometry_from_value(layout) {
            return Some(geometry);
        }
    }

    let backend_plan = metadata
        .get("execution_plan")
        .and_then(|plan| plan.get("backend_plan"))?;
    fdm_geometry_from_value(backend_plan).or_else(|| {
        backend_plan
            .get("grid_certificate")
            .and_then(fdm_geometry_from_value)
    })
}

fn fdm_geometry_from_value(value: &Value) -> Option<([f64; 3], [f64; 3])> {
    let origin_value = value
        .get("origin_m")
        .or_else(|| value.get("origin"))
        .or_else(|| value.get("grid_origin"))
        .or_else(|| value.get("native_origin"));
    let origin = match origin_value {
        Some(origin) => value_array3_f64_any_finite(origin)?,
        None => [0.0, 0.0, 0.0],
    };
    let spacing = value
        .get("cell_size")
        .or_else(|| value.get("cell_m"))
        .and_then(value_array3_f64_allow_planar)?;
    Some((origin, spacing))
}

fn value_array3_u32_positive(value: &Value) -> Option<[u32; 3]> {
    let array = value.as_array()?;
    let values = [
        u32::try_from(array.first()?.as_u64()?).ok()?,
        u32::try_from(array.get(1)?.as_u64()?).ok()?,
        u32::try_from(array.get(2)?.as_u64()?).ok()?,
    ];
    values.iter().all(|value| *value > 0).then_some(values)
}

fn value_array3_f64_any_finite(value: &Value) -> Option<[f64; 3]> {
    let array = value.as_array()?;
    let values = [
        array.first()?.as_f64()?,
        array.get(1)?.as_f64()?,
        array.get(2)?.as_f64()?,
    ];
    values
        .iter()
        .all(|value| value.is_finite())
        .then_some(values)
}

fn value_array3_f64_allow_planar(value: &Value) -> Option<[f64; 3]> {
    let values = value_array3_f64_any_finite(value)?;
    values.iter().all(|value| *value >= 0.0).then_some(values)
}

fn fnv1a_hash_bytes(mut hash: u64, bytes: &[u8]) -> u64 {
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(1099511628211);
    }
    hash
}

fn fnv1a_hash_u64(hash: u64, value: u64) -> u64 {
    fnv1a_hash_bytes(hash, &value.to_le_bytes())
}

fn fnv1a_hash_f64_array(mut hash: u64, values: [f64; 3]) -> u64 {
    for value in values {
        hash = fnv1a_hash_u64(hash, value.to_bits());
    }
    hash
}

pub(crate) fn field_catalog_revision(snapshot: &SessionStateResponse) -> u64 {
    if snapshot.field_catalog_revision > 0 {
        return snapshot.field_catalog_revision;
    }
    let mut revision = snapshot.latest_fields.len() as u64;
    for (quantity, value) in snapshot.latest_fields.entries() {
        revision = revision
            .wrapping_mul(16777619)
            .wrapping_add(quantity.len() as u64)
            .wrapping_add(
                value
                    .get("components")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0),
            )
            .wrapping_add(
                value
                    .get("domain_generation_id")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0),
            );
    }
    for (quantity, field) in snapshot.preview_cache.iter() {
        if snapshot.latest_fields.get(quantity).is_some() {
            continue;
        }
        revision = revision
            .wrapping_mul(16777619)
            .wrapping_add(quantity.len() as u64)
            .wrapping_add(field.vector_field_values.len() as u64)
            .wrapping_add(field.preview_grid.iter().map(|v| *v as u64).sum::<u64>());
    }
    if snapshot.latest_fields.get("m").is_none()
        && snapshot.preview_cache.get("m").is_none()
        && snapshot
            .live_state
            .as_ref()
            .and_then(|state| state.latest_step.magnetization.as_deref())
            .is_some_and(|values| {
                !values.is_empty()
                    && values.len() % 3 == 0
                    && values.iter().all(|value| value.is_finite())
            })
    {
        revision = revision.wrapping_mul(16777619).wrapping_add(1);
    }
    revision
}

pub(crate) fn field_revision(snapshot: &SessionStateResponse) -> u64 {
    if snapshot.field_samples_revision > 0 {
        return snapshot.field_samples_revision;
    }
    snapshot
        .latest_fields
        .entries()
        .filter_map(|(_, value)| {
            value
                .get("field_revision")
                .and_then(serde_json::Value::as_u64)
                .or_else(|| value.get("revision").and_then(serde_json::Value::as_u64))
        })
        .max()
        .or_else(|| (!snapshot.preview_cache.is_empty()).then_some(1))
        .or_else(|| {
            (snapshot.latest_fields.get("m").is_none()
                && snapshot.preview_cache.get("m").is_none()
                && live_magnetization_available(snapshot))
            .then_some(1)
        })
        .unwrap_or(0)
}

pub(crate) fn field_quantity_revision(snapshot: &SessionStateResponse, quantity_id: &str) -> u64 {
    snapshot
        .field_quantity_revisions
        .get(quantity_id)
        .copied()
        .or_else(|| {
            (quantity_id == "m")
                .then(|| live_magnetization_revision(snapshot))
                .flatten()
        })
        .or_else(|| {
            snapshot.latest_fields.get(quantity_id).and_then(|value| {
                value
                    .get("field_revision")
                    .and_then(serde_json::Value::as_u64)
                    .or_else(|| value.get("revision").and_then(serde_json::Value::as_u64))
            })
        })
        .or_else(|| {
            (snapshot.preview_cache.get(quantity_id).is_some()
                || (quantity_id == "m"
                    && snapshot.latest_fields.get("m").is_none()
                    && snapshot.preview_cache.get("m").is_none()
                    && live_magnetization_available(snapshot)))
            .then(|| field_revision(snapshot).max(1))
        })
        .unwrap_or(0)
}

fn live_magnetization_revision(snapshot: &SessionStateResponse) -> Option<u64> {
    if !live_magnetization_available(snapshot) {
        return None;
    }
    snapshot
        .live_state
        .as_ref()
        .map(|state| state.latest_step.step.max(1))
}

pub(crate) fn slice_revision(field_revision: u64, display_revision: u64) -> u64 {
    field_revision
        .wrapping_mul(31)
        .wrapping_add(display_revision)
        .max(display_revision)
}

pub(crate) fn artifact_revision(snapshot: &SessionStateResponse) -> u64 {
    snapshot
        .artifacts
        .iter()
        .fold(snapshot.artifacts.len() as u64, |revision, artifact| {
            revision
                .wrapping_mul(16777619)
                .wrapping_add(artifact.path.len() as u64)
                .wrapping_add(artifact.kind.len() as u64)
        })
}

/// Compute instantaneous steps/s from the solver profiler's recent per-step
/// wall time samples.  Returns `None` when the profiler is inactive or has
/// no samples, allowing the caller to fall back to the lifetime average.
fn compat_end_to_end_steps_per_second(
    profile: &crate::schemas::diagnostics::SolverProfileResource,
) -> Option<f64> {
    profile
        .rates
        .end_to_end_steps_per_second
        .as_ref()
        .map(|metric| metric.value)
}

#[cfg(test)]
mod tests {
    use super::{
        build_live_status, compat_end_to_end_steps_per_second, connectivity_from_liveness_at,
        lifecycle_contract, relaxation_algorithms_available, select_current_accepted_scalar_row,
        session_epoch, solver_completion_record, CONNECTIVITY_DEGRADED_AFTER_MS,
        CONNECTIVITY_DISCONNECTED_AFTER_MS,
    };
    use crate::schemas::status::{
        SessionCommandability, SessionConnectivity, SessionResourceLifecycle,
    };
    use crate::types::{
        CurrentDisplaySelection, CurrentWorkspaceLayout, CurrentWorkspaceRibbon,
        CurrentWorkspaceSelection, DisplayPresentationState, SessionStateResponse,
    };

    fn scalar_row(step: u64, time: f64) -> crate::types::ScalarRow {
        serde_json::from_value(serde_json::json!({
            "kind": "physical_observation",
            "step": step,
            "time": time,
            "solver_dt": 1.0e-15,
            "mx": 0.1,
            "my": 0.0,
            "mz": 0.9,
            "e_ex": 11.0,
            "e_demag": 22.0,
            "e_ext": 33.0,
            "e_total": 66.0,
            "max_dm_dt": 7.0,
            "max_h_eff": 8.0,
            "max_h_demag": 9.0
        }))
        .expect("physical scalar row fixture")
    }

    fn stage_execution(
        records: Vec<crate::types::StageExecutionRecord>,
        active_stage_index: Option<usize>,
        runtime_state: crate::types::RuntimeLifecycleState,
    ) -> crate::types::StageExecutionState {
        crate::types::StageExecutionState {
            total_stages: records.len(),
            completed_stage_indexes: Vec::new(),
            stage_statuses: records.iter().map(|record| record.status).collect(),
            stages: records,
            active_stage_index,
            active_stage_kind: Some("relax".into()),
            runtime_state,
        }
    }

    fn stage_record(
        stage_id: Option<&str>,
        status: &str,
        step: Option<u64>,
        time: Option<f64>,
    ) -> crate::types::StageExecutionRecord {
        serde_json::from_value(serde_json::json!({
            "stage_id": stage_id,
            "status": status,
            "applied_step": step,
            "applied_time_seconds": time
        }))
        .expect("stage record fixture")
    }

    fn scalar_source(
        step: u64,
        task_id: &str,
        attempt_id: &str,
    ) -> crate::types::CurrentScalarSourceState {
        let identity = crate::types::AcceptedLiveScalarIdentity {
            run_id: "run".into(),
            task_id: task_id.into(),
            step_id: "relax-stage".into(),
            case_id: "default".into(),
            attempt_id: attempt_id.into(),
            ownership_epoch: 5,
        };
        crate::types::CurrentScalarSourceState {
            series: None,
            public_source: Some(crate::schemas::scalars::ScalarObservationSource {
                session_id: "session".into(),
                run_id: "run".into(),
                request_scope_epoch: "instance:7".into(),
                source_step: step,
                scalar_revision: 23,
            }),
            accepted_live_identity: Some(identity.clone()),
            active_live_identity: Some(identity),
        }
    }

    fn select<'a>(
        rows: &'a [crate::types::ScalarRow],
        source: Option<&crate::types::CurrentScalarSourceState>,
        execution: Option<&crate::types::StageExecutionState>,
        request_scope_epoch: &str,
        scalar_revision: u64,
        running: bool,
    ) -> Option<&'a crate::types::ScalarRow> {
        select_current_accepted_scalar_row(
            "session",
            "session",
            "run",
            scalar_revision,
            rows,
            source,
            execution,
            request_scope_epoch,
            running,
        )
    }

    #[test]
    fn current_accepted_stage_pin_uses_step_even_when_physical_time_is_zero() {
        let rows = vec![scalar_row(0, 0.0), scalar_row(1_567, 0.0)];
        let source = scalar_source(1_567, "task-a", "attempt-a");
        let execution = stage_execution(
            vec![stage_record(Some("relax-stage"), "running", Some(1_567), Some(0.0))],
            Some(0),
            crate::types::RuntimeLifecycleState::Running,
        );

        let selected = select(&rows, Some(&source), Some(&execution), "instance:7", 23, true)
            .expect("pinned accepted step N is current at t=0");
        assert_eq!(selected.step, 1_567);
        assert_eq!(selected.time, 0.0);
    }

    #[test]
    fn current_accepted_stage_pin_rejects_stale_scope_run_revision_step_and_stage() {
        let rows = vec![scalar_row(1_567, 0.0)];
        let source = scalar_source(1_567, "task-a", "attempt-a");
        let execution = stage_execution(
            vec![stage_record(Some("relax-stage"), "running", Some(1_567), Some(0.0))],
            Some(0),
            crate::types::RuntimeLifecycleState::Running,
        );
        assert!(select(&rows, Some(&source), Some(&execution), "instance:8", 23, true).is_none());
        assert!(select(&rows, Some(&source), Some(&execution), "instance:7", 22, true).is_none());
        assert!(select(&rows, Some(&source), Some(&execution), "instance:7", 23, false).is_none());

        let mut stale_run = source.clone();
        stale_run.public_source.as_mut().unwrap().run_id = "older-run".into();
        assert!(select(&rows, Some(&stale_run), Some(&execution), "instance:7", 23, true).is_none());

        let mut stale_attempt = source.clone();
        stale_attempt.active_live_identity.as_mut().unwrap().attempt_id = "attempt-b".into();
        assert!(select(&rows, Some(&stale_attempt), Some(&execution), "instance:7", 23, true).is_none());

        let wrong_row = vec![scalar_row(0, 0.0)];
        assert!(select(&wrong_row, Some(&source), Some(&execution), "instance:7", 23, true).is_none());

        let stale_stage = stage_execution(
            vec![stage_record(Some("relax-stage"), "running", Some(1_566), Some(0.0))],
            Some(0),
            crate::types::RuntimeLifecycleState::Running,
        );
        assert!(select(&rows, Some(&source), Some(&stale_stage), "instance:7", 23, true).is_none());

        let mismatched_stage_time = stage_execution(
            vec![stage_record(Some("relax-stage"), "running", Some(1_567), Some(1.0e-15))],
            Some(0),
            crate::types::RuntimeLifecycleState::Running,
        );
        assert!(select(&rows, Some(&source), Some(&mismatched_stage_time), "instance:7", 23, true).is_none());
    }

    #[test]
    fn current_accepted_stage_pin_rejects_ambiguous_or_terminal_stage_state() {
        let rows = vec![scalar_row(1_567, 0.0)];
        let source = scalar_source(1_567, "task-a", "attempt-a");
        let ambiguous = stage_execution(
            vec![
                stage_record(Some("relax-a"), "running", Some(1_567), Some(0.0)),
                stage_record(Some("relax-b"), "running", Some(1_567), Some(0.0)),
            ],
            Some(0),
            crate::types::RuntimeLifecycleState::Running,
        );
        assert!(select(&rows, Some(&source), Some(&ambiguous), "instance:7", 23, true).is_none());

        let terminal = stage_execution(
            vec![stage_record(Some("relax-stage"), "completed", Some(1_567), Some(0.0))],
            None,
            crate::types::RuntimeLifecycleState::Completed,
        );
        assert!(select(&rows, Some(&source), Some(&terminal), "instance:7", 23, false).is_none());

        let unidentified_stage = stage_execution(
            vec![stage_record(None, "running", Some(1_567), Some(0.0))],
            Some(0),
            crate::types::RuntimeLifecycleState::Running,
        );
        assert!(select(&rows, Some(&source), Some(&unidentified_stage), "instance:7", 23, true).is_none());
    }

    #[test]
    fn awaiting_command_is_an_active_commandable_session_resource() {
        let lifecycle =
            lifecycle_contract("awaiting_command", true, SessionConnectivity::Connected);
        assert_eq!(lifecycle.solver, "awaiting_command");
        assert_eq!(lifecycle.session_resource, SessionResourceLifecycle::Active);
        assert_eq!(lifecycle.connectivity, SessionConnectivity::Connected);
        assert_eq!(lifecycle.commandability, SessionCommandability::Allowed);
    }

    #[test]
    fn solver_terminal_outcomes_keep_the_session_until_explicit_close() {
        for solver in ["completed", "failed", "cancelled"] {
            let lifecycle = lifecycle_contract(solver, false, SessionConnectivity::Connected);
            assert_eq!(lifecycle.solver, solver);
            assert_eq!(lifecycle.session_resource, SessionResourceLifecycle::Active);
            assert_eq!(lifecycle.commandability, SessionCommandability::Forbidden);
        }

        let closed = lifecycle_contract("closed", true, SessionConnectivity::Connected);
        assert_eq!(
            closed.session_resource,
            SessionResourceLifecycle::Tombstoned
        );
        assert_eq!(closed.commandability, SessionCommandability::ReadOnly);
        assert_eq!(session_epoch("session-1", 1000, 0, false), "session-1@1000");
        assert_eq!(
            session_epoch("session-1", 1000, 2000, true),
            "session-1@1000:tombstone:2000"
        );
    }

    #[test]
    fn degraded_transport_preserves_solver_lifecycle_but_forbids_commands() {
        let lifecycle = lifecycle_contract("running", true, SessionConnectivity::Degraded);
        assert_eq!(lifecycle.solver, "running");
        assert_eq!(lifecycle.session_resource, SessionResourceLifecycle::Active);
        assert_eq!(lifecycle.connectivity, SessionConnectivity::Degraded);
        assert_eq!(lifecycle.commandability, SessionCommandability::Forbidden);
    }

    #[test]
    fn periodic_idle_ticks_keep_long_awaiting_session_connected_until_ticks_stop() {
        let mut last_seen = 1_000_u64;
        let mut connectivity = SessionConnectivity::Connected;
        for now in (11_000_u64..=61_000_u64).step_by(10_000) {
            last_seen = now;
            connectivity = connectivity_from_liveness_at(connectivity, last_seen, now);
            assert_eq!(connectivity, SessionConnectivity::Connected);
            assert_eq!(
                lifecycle_contract("awaiting_command", true, connectivity).commandability,
                SessionCommandability::Allowed
            );
        }

        connectivity = connectivity_from_liveness_at(
            connectivity,
            last_seen,
            last_seen + CONNECTIVITY_DEGRADED_AFTER_MS,
        );
        assert_eq!(connectivity, SessionConnectivity::Degraded);
        connectivity = connectivity_from_liveness_at(
            connectivity,
            last_seen,
            last_seen + CONNECTIVITY_DISCONNECTED_AFTER_MS,
        );
        assert_eq!(connectivity, SessionConnectivity::Disconnected);
    }

    #[test]
    fn status_uses_last_solver_completion_before_terminal_save_stage() {
        let execution: crate::types::StageExecutionState =
            serde_json::from_value(serde_json::json!({
                "total_stages": 2,
                "completed_stage_indexes": [0, 1],
                "stage_statuses": ["completed", "completed"],
                "active_stage_index": null,
                "active_stage_kind": "flat_save_state",
                "runtime_state": "completed",
                "stages": [
                    {"status": "completed", "converged": true, "reason": "torque"},
                    {"status": "completed"}
                ]
            }))
            .expect("two completed scripted stages should deserialize");

        let completion = solver_completion_record(&execution).expect("solver completion");
        assert!(completion.converged);
        assert_eq!(completion.reason, Some(fullmag_ir::StageStopReason::Torque));
    }

    #[test]
    fn session_status_advertises_production_relaxation_algorithms() {
        assert_eq!(relaxation_algorithms_available(true), vec!["tangent_newton".to_string()]);
        assert_eq!(
            relaxation_algorithms_available(false),
            vec![
                "llg_overdamped".to_string(),
                "projected_gradient_bb".to_string(),
                "nonlinear_cg".to_string(),
                "tangent_plane_implicit".to_string(),
            ]
        );
    }

    #[test]
    fn compatibility_rate_alias_is_only_the_closed_end_to_end_rate() {
        let mut profile = crate::schemas::diagnostics::SolverProfileResource::default();
        profile.rates.end_to_end_steps_per_second =
            Some(crate::schemas::diagnostics::RateMetricResource {
                value: 2.0,
                window_step_count: 10,
                window_wall_time_ns: 5_000_000_000,
                source_revision: 7,
            });
        assert_eq!(compat_end_to_end_steps_per_second(&profile), Some(2.0));
        profile.rates.end_to_end_steps_per_second = None;
        assert_eq!(compat_end_to_end_steps_per_second(&profile), None);
    }

    #[test]
    fn status_domain_exposes_source_scene_revision_for_fdm_and_fem_builds() {
        let request = serde_json::from_value(serde_json::json!({
            "session_id": "domain-provenance-session"
        }))
        .expect("default request should deserialize");
        let build_status_json = |snapshot: &SessionStateResponse| {
            let status = build_live_status(
                std::path::Path::new("/tmp/workspace"),
                snapshot,
                &CurrentDisplaySelection::default(),
                &DisplayPresentationState::default(),
                &CurrentWorkspaceSelection::default(),
                &CurrentWorkspaceRibbon::default(),
                &CurrentWorkspaceLayout::default(),
                "api:1",
                0,
                0,
                SessionConnectivity::Connected,
            );
            serde_json::to_value(status).expect("status should serialize")
        };

        // 1. Before any mesh/grid build, source_scene_revision is absent from JSON.
        let empty_snapshot = crate::session::default_current_live_state(&request);
        let empty_json = build_status_json(&empty_snapshot);
        assert!(
            empty_json["domain"].get("source_scene_revision").is_none(),
            "empty session should omit source_scene_revision: {empty_json}"
        );

        // 2. FDM grid refresh carrying top-level mesh_workspace.source_scene_revision (without last_build_summary).
        let mut fdm_top_level = crate::session::default_current_live_state(&request);
        fdm_top_level.session.requested_backend = "fdm".into();
        fdm_top_level.session.resolved_backend = Some("fdm".into());
        fdm_top_level.mesh_workspace = Some(
            serde_json::json!({
                "status": "completed",
                "source_scene_revision": 11,
                "mesh_pipeline_status": [{"id": "fdm_grid_refresh", "status": "completed"}]
            })
            .into(),
        );
        let fdm_top_json = build_status_json(&fdm_top_level);
        assert_eq!(fdm_top_json["domain"]["discretization"], "fdm");
        assert_eq!(fdm_top_json["domain"]["source_scene_revision"], 11);

        // 3. FDM grid refresh with last_build_summary.source_scene_revision.
        let mut fdm_with_summary = fdm_top_level.clone();
        fdm_with_summary.mesh_workspace = Some(
            serde_json::json!({
                "status": "completed",
                "source_scene_revision": 12,
                "last_build_summary": {
                    "kind": "mesh_build_summary",
                    "mesh_reason": "fdm_grid_refresh",
                    "source_scene_revision": 12
                },
                "mesh_pipeline_status": [{"id": "fdm_grid_refresh", "status": "completed"}]
            })
            .into(),
        );
        let fdm_summary_json = build_status_json(&fdm_with_summary);
        assert_eq!(fdm_summary_json["domain"]["discretization"], "fdm");
        assert_eq!(fdm_summary_json["domain"]["source_scene_revision"], 12);

        // 4. FEM shared-domain mesh build with last_build_summary.source_scene_revision.
        let mut fem_snapshot = crate::session::default_current_live_state(&request);
        fem_snapshot.session.requested_backend = "fem".into();
        fem_snapshot.session.resolved_backend = Some("fem".into());
        let mut mesh = fullmag_ir::MeshIR::default();
        mesh.mesh_name = "study_domain".into();
        mesh.nodes = vec![
            [0.0, 0.0, 0.0],
            [1e-9, 0.0, 0.0],
            [0.0, 1e-9, 0.0],
            [0.0, 0.0, 1e-9],
        ];
        mesh.cells = fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]);
        mesh.element_markers = vec![1];
        fem_snapshot.fem_mesh = Some(
            fullmag_runner::FemMeshPayload::from_geometry_only_domain_mesh(&mesh, &[], &[], None)
                .into(),
        );
        fem_snapshot.mesh_workspace = Some(
            serde_json::json!({
                "status": "completed",
                "source_scene_revision": 19,
                "last_build_summary": {
                    "kind": "mesh_build_summary",
                    "source_scene_revision": 19
                }
            })
            .into(),
        );
        let fem_json = build_status_json(&fem_snapshot);
        assert_eq!(fem_json["domain"]["discretization"], "fem");
        assert_eq!(fem_json["domain"]["source_scene_revision"], 19);
    }

    #[test]
    fn status_preserves_completed_relax_algorithm_when_returning_to_awaiting_command() {
        let request: crate::types::CurrentLiveSnapshotRequest =
            serde_json::from_value(serde_json::json!({
                "session_id": "h6-relax-algo-test",
            }))
            .unwrap();
        let mut snapshot = crate::session::default_current_live_state(&request);
        let mut stage = crate::session::accepted_stage_record(
            "relax_1",
            Some("relax".into()),
            crate::types::StageLifecycleState::Completed,
        );
        stage.current_settle_step_method = Some("projected_gradient_bb".into());
        snapshot.stage_execution = Some(crate::session::accepted_stage_execution_state(
            vec![stage],
            crate::types::RuntimeLifecycleState::AwaitingCommand,
        ));
        let status = build_live_status(
            std::path::Path::new("/tmp/workspace"),
            &snapshot,
            &CurrentDisplaySelection::default(),
            &DisplayPresentationState::default(),
            &CurrentWorkspaceSelection::default(),
            &CurrentWorkspaceRibbon::default(),
            &CurrentWorkspaceLayout::default(),
            "api:1",
            0,
            0,
            SessionConnectivity::Connected,
        );
        let status_json = serde_json::to_value(status).expect("status should serialize");
        assert_eq!(
            status_json["solver"]["algorithm"],
            serde_json::json!("projected_gradient_bb")
        );
        assert_eq!(
            status_json["solver"]["relaxation_algorithm"],
            serde_json::json!("projected_gradient_bb")
        );

        // Multi-stage regression: a trailing Pending stage ("rk45") must never
        // shadow an earlier Completed relax stage ("projected_gradient_bb").
        let mut completed_relax = crate::session::accepted_stage_record(
            "relax_1",
            Some("relax".into()),
            crate::types::StageLifecycleState::Completed,
        );
        completed_relax.converged = true;
        completed_relax.current_settle_step_method = Some("projected_gradient_bb".into());
        let mut pending_run = crate::session::accepted_stage_record(
            "run_2",
            Some("run".into()),
            crate::types::StageLifecycleState::Pending,
        );
        pending_run.current_settle_step_method = Some("rk45".into());
        snapshot.stage_execution = Some(crate::session::accepted_stage_execution_state(
            vec![completed_relax, pending_run],
            crate::types::RuntimeLifecycleState::AwaitingCommand,
        ));
        let multi_status = build_live_status(
            std::path::Path::new("/tmp/workspace"),
            &snapshot,
            &CurrentDisplaySelection::default(),
            &DisplayPresentationState::default(),
            &CurrentWorkspaceSelection::default(),
            &CurrentWorkspaceRibbon::default(),
            &CurrentWorkspaceLayout::default(),
            "api:1",
            0,
            0,
            SessionConnectivity::Connected,
        );
        let multi_json = serde_json::to_value(multi_status).expect("status should serialize");
        assert_eq!(
            multi_json["solver"]["algorithm"],
            serde_json::json!("projected_gradient_bb")
        );
        assert_eq!(
            multi_json["solver"]["relaxation_algorithm"],
            serde_json::json!("projected_gradient_bb")
        );
    }
}
