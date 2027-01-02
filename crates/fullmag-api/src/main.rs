use axum::extract::ws::{Message, WebSocket};
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::header::{CONNECTION, CONTENT_LENGTH, CONTENT_TYPE, TRANSFER_ENCODING};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Version};
#[cfg(not(feature = "swagger-ui"))]
use axum::response::Html;
use axum::response::{IntoResponse, Response};
use axum::{
    routing::{get, post},
    Json, Router,
};
use base64::Engine;
use fullmag_authoring::{
    normalize_scene_document_magnetization_assets, normalize_scene_document_study_pipeline_labels,
    scene_document_has_unresolved_solve_prerequisites, validate_scene_document_for_authoring,
    MagnetizationAsset, SceneDocument,
};
use fullmag_ir::{
    RegionFrameIR, RegionShapeIR, TextureMappingIR, TextureProjectionMode, TextureTransform3DIR,
};
use fullmag_plan::{
    region_shape_bounds_in_object_space, sample_preset_texture_versioned_with_bounds,
    AffineTransform3, BoundaryMembership, GeometryPredicate, TextureSamplePoint,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::{broadcast, watch, Mutex, RwLock};
use tokio::time::{sleep_until, Duration, Instant};
use tower_http::services::{ServeDir, ServeFile};
use tracing::info;

use fullmag_quantities::{quantity_spec, QuantityShape as QuantityKind};
use fullmag_runner::LivePreviewField;

#[path = "accepted_fem_state.rs"]
mod accepted_fem_state;
#[path = "accepted_fem_gpu_state.rs"]
mod accepted_fem_gpu_state;
#[path = "accepted_fem_study_worker.rs"]
mod accepted_fem_study_worker;
mod accepted_fem_frequency_response_worker;
mod accepted_fem_modal_worker;
mod accepted_relax_equilibrium;
mod accepted_antenna_inspection_worker;
use accepted_study_worker::accepted_solver_profile;
mod accepted_study_worker;
mod accepted_live_demand;
mod accepted_texture_spool;
mod accepted_run_performance;
mod accepted_observation_spool;
mod live_field_demand;
mod accepted_field_binary;
mod accepted_project_storage;
pub(crate) mod agent_control;
mod study_execution_contract;
mod analysis;
mod artifacts;
mod assets;
mod build_info;
mod compiled_verification_lock;
mod coordinator_persistence;
pub(crate) mod compute_operator_env;
pub(crate) mod data_root;
mod development_accepted_restore;
mod isolated_snapshot_restore;
mod development_handoff_validation;
mod development_owner_control;
mod development_consumer_readiness;
mod error;
mod remote_runtime_store;
pub(crate) mod server_mode;
pub(crate) mod session_files;
mod material_library;
mod fdm_planar_grid_overlay;
mod feature_flags;
mod fem_cross_section;
mod fem_cross_section_image;
mod fem_slice;
mod fem_slice_overlay;
mod fem_spatial_index;
mod field_projection;
mod field_render_png;
mod field_slice;
mod field_store;
mod instance_discovery;
mod imported_observation_retirement;
mod live_command_journal;
mod live_compute_request;
mod live_execution_binding;
mod live_geometry_mesh_build;
mod live_mesh_refinement;
mod live_prepared_fields;
mod accepted_field_materialization;
mod accepted_field_materialization_worker;
mod live_accepted_continuation;
mod live_stage_initial_state;
mod live_accepted_execution;
mod scene_draft;
mod live_output_storage;
mod run_result_preview;
mod live_retirement;
mod live_accepted_projection;
mod modal_cas_source;
mod modal_artifact_source;
pub mod export_modal_zarr;
mod live_scene_preparation;
mod live_authored_initial_state;
mod live_authored_damping;
mod prepared_observation_adoption;
mod prepared_observation_bundle;
mod docker_startup;
mod openapi_v2;
mod orientation_color;
mod periodic_pairs_binary;
mod planar_sampling;
mod preview;
mod quantities;
mod quantity_data_plane;
mod realtime_policy;
mod resource_limits;
mod resource_limit_approval;
mod router_v2;
mod run_intent_persistence;
mod readonly_result_archive;
mod schemas;
mod script;
mod script_check;
mod session;
mod session_persistence;
mod shared_json;
mod shared_mesh;
mod types;

use artifacts::*;
use assets::*;
use error::ApiError;
use feature_flags::FeatureFlags;
use preview::*;
use quantities::*;
use realtime_policy::*;
use schemas::realtime::{
    HeartbeatPayload, HelloPayload, LiveRealtimeServerEvent, RealtimeCommunicationPolicy,
    RealtimeResourceChange, RealtimeResourceName, RealtimeResourceRevisionMap,
    ResourceBatchChangedPayload, ResyncRequiredPayload, ScalarSamplePayload,
};
use script::*;
use session::*;
use types::*;

const LOCAL_BRIDGE_BODY_LIMIT_BYTES: usize = resource_limits::JSON_REQUEST_MAX_BYTES as usize;

#[derive(Debug, Clone)]
pub(crate) struct CurrentLiveRealtimeState {
    pub session_id: String,
    pub run_id: Option<String>,
    pub revisions: RealtimeResourceRevisionMap,
    pub mesh_resource_fetches: Vec<String>,
    pub runtime_active: bool,
    pub diagnostics_revision: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct PendingRealtimeScalarSample {
    pub session_id: String,
    pub run_id: Option<String>,
    pub revision: u64,
    pub row: ScalarRow,
    pub terminal: bool,
}

impl PendingRealtimeScalarSample {
    fn identity(&self) -> (String, Option<String>) {
        (self.session_id.clone(), self.run_id.clone())
    }
}

#[derive(Debug, Default)]
pub(crate) struct CurrentLiveRealtimeScalarSampleQosState {
    pub identity: Option<(String, Option<String>)>,
    pub last_published_at: Option<tokio::time::Instant>,
    pub pending: Option<PendingRealtimeScalarSample>,
    pub flush_generation: u64,
}

#[derive(Debug)]
enum ScalarSampleQosAction {
    Publish(PendingRealtimeScalarSample),
    Schedule { generation: u64, delay: Duration },
    Pending,
}

impl CurrentLiveRealtimeScalarSampleQosState {
    fn admit(
        &mut self,
        sample: PendingRealtimeScalarSample,
        now: tokio::time::Instant,
        interval_ms: u32,
    ) -> ScalarSampleQosAction {
        let identity = sample.identity();
        if self.identity.as_ref() != Some(&identity) {
            self.identity = Some(identity);
            self.last_published_at = None;
            self.pending = None;
            self.flush_generation = self.flush_generation.wrapping_add(1);
        }

        let immediate = sample.row.step <= 1
            || sample.terminal
            || self.last_published_at.is_none()
            || self.last_published_at.is_some_and(|last| {
                now.saturating_duration_since(last) >= Duration::from_millis(u64::from(interval_ms))
            });
        if immediate {
            self.pending = None;
            self.last_published_at = Some(now);
            self.flush_generation = self.flush_generation.wrapping_add(1);
            return ScalarSampleQosAction::Publish(sample);
        }

        let already_scheduled = self.pending.is_some();
        self.pending = Some(sample);
        if already_scheduled {
            ScalarSampleQosAction::Pending
        } else {
            self.flush_generation = self.flush_generation.wrapping_add(1);
            let elapsed = self
                .last_published_at
                .map(|last| now.saturating_duration_since(last))
                .unwrap_or_default();
            ScalarSampleQosAction::Schedule {
                generation: self.flush_generation,
                delay: Duration::from_millis(u64::from(interval_ms)).saturating_sub(elapsed),
            }
        }
    }

    fn clear(&mut self) {
        self.identity = None;
        self.last_published_at = None;
        self.pending = None;
        self.flush_generation = self.flush_generation.wrapping_add(1);
    }
}

fn realtime_timestamp_now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn current_live_realtime_contract_version() -> &'static str {
    "1.0.0"
}

fn current_live_realtime_available_after_seq(
    replay: &VecDeque<CurrentLiveRealtimeEvent>,
    current_seq: u64,
) -> u64 {
    replay
        .front()
        .map(|event| event.seq.saturating_sub(1))
        .unwrap_or(current_seq)
}

pub(crate) async fn current_live_realtime_state_from_snapshot(
    state: &AppState,
    snapshot: &SessionStateResponse,
    display_revision: u64,
) -> CurrentLiveRealtimeState {
    let (commands_revision, command_completion_revision) = {
        let ledger = state.current_command_ledger.lock().await;
        let revisions = command_ledger_revisions(
            &ledger,
            state
                .current_command_journal_revision
                .load(Ordering::Acquire),
        );
        (
            revisions.commands_revision,
            revisions.command_completion_revision,
        )
    };
    let workspace_revision = current_live_workspace_revision(state).await;
    let domain_generation_id =
        router_v2::handlers::sessions::status::domain_generation_id(snapshot);
    let domain_generation_revision =
        router_v2::handlers::sessions::status::domain_generation_revision(snapshot);
    let field_catalog_revision =
        router_v2::handlers::sessions::status::field_catalog_revision(snapshot);
    let field_revision = router_v2::handlers::sessions::status::field_revision(snapshot);
    let slice_revision =
        router_v2::handlers::sessions::status::slice_revision(field_revision, display_revision);
    let artifact_revision = router_v2::handlers::sessions::status::artifact_revision(snapshot);
    CurrentLiveRealtimeState {
        session_id: snapshot.session.session_id.clone(),
        run_id: snapshot.run.as_ref().map(|run| run.run_id.clone()),
        mesh_resource_fetches: current_live_mesh_resource_fetches(snapshot),
        runtime_active: fullmag_runner::RuntimeStatus::from_status_code(
            &effective_runtime_status_code(snapshot),
        )
        .is_busy(),
        diagnostics_revision: snapshot.state_version,
        revisions: RealtimeResourceRevisionMap {
            topology_revision: router_v2::handlers::sessions::status::topology_revision(
                snapshot,
                domain_generation_revision,
            ),
            field_catalog_revision,
            field_revision,
            field_quantity_revisions: snapshot.field_quantity_revisions.clone(),
            slice_revision,
            artifact_revision,
            command_completion_revision,
            fields_revision: field_revision,
            scalars_revision: snapshot.scalar_revision,
            domain_generation_id,
            artifacts_revision: snapshot.artifacts.len() as u64,
            engine_log_revision: snapshot.engine_log.len() as u64,
            solver_profile_revision: snapshot.solver_profile.revision,
            display_revision,
            visualization_state_revision: display_revision,
            workspace_revision,
            mesh_revision: snapshot.mesh_revision,
            region_membership_revision: snapshot.region_realization_revisions.membership,
            mesh_build_revision: snapshot.mesh_build_revision,
            commands_revision,
            stages_revision: snapshot.stage_execution_revision,
            simulation_preparation_revision: snapshot.simulation_preparation_revision,
            scene_revision: snapshot.scene_document.as_ref().map(|scene| scene.revision),
            script_revision: snapshot.script_revision,
            session_files_revision: snapshot.session_files_revision,
            live_textures_revision: state.live_textures.current_revision(),
        },
    }
}

fn current_live_mesh_resource_fetches(snapshot: &SessionStateResponse) -> Vec<String> {
    let Some(mesh) = snapshot.fem_mesh.as_ref() else {
        return Vec::new();
    };

    let mut fetches = vec![
        "/v2/sessions/current/meshing/meshes/shared-domain/manifest".to_string(),
        "/v2/sessions/current/meshing/meshes/shared-domain/topology".to_string(),
        "/v2/sessions/current/meshing/meshes/shared-domain/quality".to_string(),
        "/v2/sessions/current/meshing/meshes/shared-domain/quality/data".to_string(),
        "/v2/sessions/current/meshing/meshes/shared-domain/quality-gates".to_string(),
        "/v2/sessions/current/meshing/meshes/shared-domain/report".to_string(),
        "/v2/sessions/current/meshing/semantics".to_string(),
        "/v2/sessions/current/meshing/meshes/shared-domain/realized-size-fields".to_string(),
        "/v2/sessions/current/meshing/mesh/periodic_pairs.v1".to_string(),
    ];
    fetches.extend(mesh.object_segments.iter().map(|segment| {
        format!(
            "/v2/sessions/current/meshing/meshes/objects/{}/topology",
            segment.object_id
        )
    }));
    fetches.extend(mesh.mesh_parts.iter().map(|part| {
        format!(
            "/v2/sessions/current/meshing/meshes/parts/{}/topology",
            part.id
        )
    }));
    fetches
}

async fn current_live_workspace_revision(state: &AppState) -> u64 {
    let selection_revision = state.current_workspace_selection.read().await.revision;
    let ribbon_revision = state.current_workspace_ribbon.read().await.revision;
    let layout_revision = state.current_workspace_layout.read().await.revision;
    selection_revision.max(ribbon_revision).max(layout_revision)
}

fn current_live_commands_effective_revision(revisions: &RealtimeResourceRevisionMap) -> u64 {
    command_queue_revision_from_parts(
        revisions.commands_revision,
        revisions.command_completion_revision,
    )
}

fn current_live_realtime_changes(
    realtime_state: &CurrentLiveRealtimeState,
) -> Vec<RealtimeResourceChange> {
    let mut changes = vec![
        crate::analysis::live_texture_realtime::texture_change(realtime_state.revisions.live_textures_revision),
        RealtimeResourceChange {
            resource: RealtimeResourceName::Display,
            revision: realtime_state.revisions.display_revision,
            resource_id: None,
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: None,
            recommended_fetch: Some("/v2/sessions/current/visualization/display".to_string()),
        },
        RealtimeResourceChange {
            resource: RealtimeResourceName::VisualizationState,
            revision: realtime_state.revisions.visualization_state_revision,
            resource_id: None,
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: None,
            recommended_fetch: Some("/v2/sessions/current/visualization/state".to_string()),
        },
        RealtimeResourceChange {
            resource: RealtimeResourceName::Workspace,
            revision: realtime_state.revisions.workspace_revision,
            resource_id: None,
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: None,
            recommended_fetch: Some("/v2/sessions/current/workspace/selection".to_string()),
        },
        RealtimeResourceChange {
            resource: RealtimeResourceName::Fields,
            revision: realtime_state.revisions.field_catalog_revision,
            resource_id: Some("catalog".to_string()),
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: Some(realtime_state.revisions.domain_generation_id.clone()),
            recommended_fetch: Some("/v2/sessions/current/data/fields".to_string()),
        },
        RealtimeResourceChange {
            resource: RealtimeResourceName::Fields,
            revision: realtime_state.revisions.field_revision,
            resource_id: Some("samples".to_string()),
            quantity_ids: realtime_state
                .revisions
                .field_quantity_revisions
                .keys()
                .cloned()
                .collect(),
            broad: true,
            domain_generation_id: Some(realtime_state.revisions.domain_generation_id.clone()),
            recommended_fetch: None,
        },
        RealtimeResourceChange {
            resource: RealtimeResourceName::Scalars,
            revision: realtime_state.revisions.scalars_revision,
            resource_id: Some("table:default:rows".to_string()),
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: None,
            recommended_fetch: Some("/v2/sessions/current/data/tables/default/rows".to_string()),
        },
        RealtimeResourceChange {
            resource: RealtimeResourceName::Simulation,
            revision: realtime_state.revisions.scalars_revision
                .saturating_add(realtime_state.revisions.field_revision),
            resource_id: Some("energies-current".to_string()),
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: None,
            recommended_fetch: Some("/v2/sessions/current/simulation/solver/energies/current".to_string()),
        },
        RealtimeResourceChange {
            resource: RealtimeResourceName::Domain,
            revision: realtime_state.revisions.topology_revision,
            resource_id: None,
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: Some(realtime_state.revisions.domain_generation_id.clone()),
            recommended_fetch: Some("/v2/sessions/current/data/domain/meta".to_string()),
        },
        RealtimeResourceChange {
            resource: RealtimeResourceName::Domain,
            revision: realtime_state.revisions.topology_revision,
            resource_id: Some("topology".to_string()),
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: Some(realtime_state.revisions.domain_generation_id.clone()),
            recommended_fetch: Some("/v2/sessions/current/data/domain/topology".to_string()),
        },
        RealtimeResourceChange {
            resource: RealtimeResourceName::Domain,
            revision: realtime_state.revisions.region_membership_revision,
            resource_id: Some("fdm-region-memberships".to_string()),
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: Some(realtime_state.revisions.domain_generation_id.clone()),
            recommended_fetch: Some("/v2/sessions/current/data/fdm-region-memberships".to_string()),
        },
        RealtimeResourceChange {
            resource: RealtimeResourceName::Artifacts,
            revision: realtime_state.revisions.artifacts_revision,
            resource_id: None,
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: None,
            recommended_fetch: Some("/v2/sessions/current/data/artifacts".to_string()),
        },
        RealtimeResourceChange {
            resource: RealtimeResourceName::Logs,
            revision: realtime_state.revisions.engine_log_revision,
            resource_id: None,
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: None,
            recommended_fetch: Some("/v2/sessions/current/diagnostics/engine-log".to_string()),
        },
    ];
    if realtime_state.revisions.solver_profile_revision > 0 {
        changes.push(RealtimeResourceChange {
            resource: RealtimeResourceName::Diagnostics,
            revision: realtime_state.revisions.solver_profile_revision,
            resource_id: Some("solver-profile".to_string()),
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: None,
            recommended_fetch: Some("/v2/sessions/current/diagnostics/solver-profile".to_string()),
        });
    }
    changes.extend(current_live_diagnostic_changes(
        realtime_state.runtime_active,
        realtime_state.diagnostics_revision,
    ));
    if realtime_state.revisions.mesh_revision > 0 {
        changes.push(RealtimeResourceChange {
            resource: RealtimeResourceName::Mesh,
            revision: realtime_state.revisions.mesh_revision,
            resource_id: None,
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: Some(realtime_state.revisions.domain_generation_id.clone()),
            recommended_fetch: Some("/v2/sessions/current/meshing/summary".to_string()),
        });
        for recommended_fetch in &realtime_state.mesh_resource_fetches {
            changes.push(RealtimeResourceChange {
                resource: RealtimeResourceName::Mesh,
                revision: realtime_state.revisions.mesh_revision,
                resource_id: None,
                quantity_ids: Vec::new(),
                broad: false,
                domain_generation_id: Some(realtime_state.revisions.domain_generation_id.clone()),
                recommended_fetch: Some(recommended_fetch.clone()),
            });
        }
    }
    if realtime_state.revisions.mesh_build_revision > 0 {
        changes.push(RealtimeResourceChange {
            resource: RealtimeResourceName::MeshBuilds,
            revision: realtime_state.revisions.mesh_build_revision,
            resource_id: None,
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: Some(realtime_state.revisions.domain_generation_id.clone()),
            recommended_fetch: Some("/v2/sessions/current/meshing/builds/current".to_string()),
        });
        changes.push(RealtimeResourceChange {
            resource: RealtimeResourceName::MeshBuilds,
            revision: realtime_state.revisions.mesh_build_revision,
            resource_id: None,
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: Some(realtime_state.revisions.domain_generation_id.clone()),
            recommended_fetch: Some(
                "/v2/sessions/current/meshing/builds/latest-successful".to_string(),
            ),
        });
    }
    let commands_revision = current_live_commands_effective_revision(&realtime_state.revisions);
    if commands_revision > 0 {
        changes.push(RealtimeResourceChange {
            resource: RealtimeResourceName::Commands,
            revision: commands_revision,
            resource_id: None,
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: None,
            recommended_fetch: Some("/v2/sessions/current/simulation/commands".to_string()),
        });
    }
    if realtime_state.revisions.stages_revision > 0 {
        changes.push(RealtimeResourceChange {
            resource: RealtimeResourceName::Stages,
            revision: realtime_state.revisions.stages_revision,
            resource_id: None,
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: None,
            recommended_fetch: Some("/v2/sessions/current/simulation/stages/execution".to_string()),
        });
    }
    if realtime_state.revisions.simulation_preparation_revision > 0 {
        changes.push(RealtimeResourceChange {
            resource: RealtimeResourceName::Simulation,
            revision: realtime_state.revisions.simulation_preparation_revision,
            resource_id: Some("preparation".to_string()),
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: None,
            recommended_fetch: Some("/v2/sessions/current/simulation/preparation".to_string()),
        });
    }
    if let Some(scene_revision) = realtime_state.revisions.scene_revision {
        changes.push(RealtimeResourceChange {
            resource: RealtimeResourceName::SceneDocument,
            revision: scene_revision,
            resource_id: None,
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: None,
            recommended_fetch: Some("/v2/sessions/current/model/scene".to_string()),
        });
        changes.push(RealtimeResourceChange {
            resource: RealtimeResourceName::PlanarMonitors,
            revision: scene_revision,
            resource_id: Some("collection".to_string()),
            quantity_ids: Vec::new(),
            broad: true,
            domain_generation_id: None,
            recommended_fetch: Some("/v2/sessions/current/model/planar-monitors".to_string()),
        });
        changes.push(RealtimeResourceChange {
            resource: RealtimeResourceName::PlanarFields,
            revision: scene_revision,
            resource_id: Some("monitor".to_string()),
            quantity_ids: Vec::new(),
            broad: true,
            domain_generation_id: Some(realtime_state.revisions.domain_generation_id.clone()),
            recommended_fetch: None,
        });
    }
    if realtime_state.revisions.script_revision > 0 {
        changes.push(RealtimeResourceChange {
            resource: RealtimeResourceName::Script,
            revision: realtime_state.revisions.script_revision,
            resource_id: None,
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: None,
            recommended_fetch: Some("/v2/sessions/current/model/script".to_string()),
        });
    }
    if realtime_state.revisions.session_files_revision > 0 {
        changes.push(RealtimeResourceChange {
            resource: RealtimeResourceName::SessionFiles,
            revision: realtime_state.revisions.session_files_revision,
            resource_id: None,
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: None,
            recommended_fetch: Some("/v2/sessions/current/files".to_string()),
        });
    }
    changes.push(RealtimeResourceChange {
        resource: RealtimeResourceName::PlanarFields,
        revision: realtime_state.revisions.field_revision,
        resource_id: Some("field".to_string()),
        quantity_ids: realtime_state
            .revisions
            .field_quantity_revisions
            .keys()
            .cloned()
            .collect(),
        broad: true,
        domain_generation_id: Some(realtime_state.revisions.domain_generation_id.clone()),
        recommended_fetch: None,
    });
    if realtime_state.revisions.mesh_revision > 0 {
        changes.push(RealtimeResourceChange {
            resource: RealtimeResourceName::PlanarFields,
            revision: realtime_state.revisions.mesh_revision,
            resource_id: Some("mesh".to_string()),
            quantity_ids: Vec::new(),
            broad: true,
            domain_generation_id: Some(realtime_state.revisions.domain_generation_id.clone()),
            recommended_fetch: None,
        });
    }
    changes
}

fn current_live_diagnostic_changes(
    runtime_active: bool,
    revision: u64,
) -> Vec<RealtimeResourceChange> {
    if !runtime_active {
        return Vec::new();
    }

    [
        ("cpu", "/v2/sessions/current/diagnostics/cpu"),
        ("gpu", "/v2/sessions/current/diagnostics/gpu"),
    ]
    .into_iter()
    .map(|(resource_id, recommended_fetch)| RealtimeResourceChange {
        resource: RealtimeResourceName::Diagnostics,
        revision,
        resource_id: Some(resource_id.to_string()),
        quantity_ids: Vec::new(),
        broad: false,
        domain_generation_id: None,
        recommended_fetch: Some(recommended_fetch.to_string()),
    })
    .collect()
}

pub(crate) fn current_live_realtime_changes_since(
    realtime_state: &CurrentLiveRealtimeState,
    previous_revisions: Option<&RealtimeResourceRevisionMap>,
) -> Vec<RealtimeResourceChange> {
    let mut changes = current_live_realtime_changes(realtime_state);
    let Some(previous_revisions) = previous_revisions else {
        return changes;
    };

    changes
        .iter_mut()
        .filter_map(|change| {
            if !current_live_realtime_change_revision_changed(previous_revisions, change) {
                return None;
            }
            let field_sample_change = (matches!(change.resource, RealtimeResourceName::Fields)
                && change.resource_id.as_deref() == Some("samples"))
                || (matches!(change.resource, RealtimeResourceName::PlanarFields)
                    && change.resource_id.as_deref() == Some("field"));
            if field_sample_change {
                let quantity_ids = changed_field_sample_quantity_ids(
                    &realtime_state.revisions.field_quantity_revisions,
                    &previous_revisions.field_quantity_revisions,
                );
                if quantity_ids.is_empty() {
                    change.quantity_ids.clear();
                    change.broad = true;
                } else {
                    change.quantity_ids = quantity_ids;
                    change.broad = false;
                }
            }
            Some(change.clone())
        })
        .collect()
}

fn changed_field_sample_quantity_ids(
    current: &BTreeMap<String, u64>,
    previous: &BTreeMap<String, u64>,
) -> Vec<String> {
    current
        .iter()
        .filter_map(|(quantity_id, revision)| {
            (previous.get(quantity_id) != Some(revision)).then(|| quantity_id.clone())
        })
        .collect()
}

fn current_live_realtime_change_revision_changed(
    previous: &RealtimeResourceRevisionMap,
    change: &RealtimeResourceChange,
) -> bool {
    let domain_generation_changed = change
        .domain_generation_id
        .as_deref()
        .is_some_and(|identity| identity != previous.domain_generation_id);
    match change.resource {
        RealtimeResourceName::Display => previous.display_revision != change.revision,
        RealtimeResourceName::VisualizationState => {
            previous.visualization_state_revision != change.revision
        }
        RealtimeResourceName::Workspace => previous.workspace_revision != change.revision,
        RealtimeResourceName::Fields => match change.resource_id.as_deref() {
            Some("catalog") => {
                previous.field_catalog_revision != change.revision || domain_generation_changed
            }
            Some("samples") => {
                previous.field_revision != change.revision || domain_generation_changed
            }
            _ => previous.fields_revision != change.revision || domain_generation_changed,
        },
        RealtimeResourceName::Scalars => previous.scalars_revision != change.revision,
        RealtimeResourceName::Domain => match change.resource_id.as_deref() {
            Some("fdm-region-memberships") => {
                previous.region_membership_revision != change.revision || domain_generation_changed
            }
            _ if change.recommended_fetch.as_deref()
                == Some("/v2/sessions/current/data/domain/meta") =>
            {
                previous.topology_revision != change.revision
            }
            _ => previous.topology_revision != change.revision || domain_generation_changed,
        },
        RealtimeResourceName::Artifacts => previous.artifacts_revision != change.revision,
        RealtimeResourceName::Logs => previous.engine_log_revision != change.revision,
        RealtimeResourceName::Diagnostics => match change.resource_id.as_deref() {
            Some("cpu" | "gpu" | "performance") => true,
            _ => previous.solver_profile_revision != change.revision,
        },
        RealtimeResourceName::Mesh => {
            previous.mesh_revision != change.revision || domain_generation_changed
        }
        RealtimeResourceName::MeshBuilds => previous.mesh_build_revision != change.revision,
        RealtimeResourceName::Commands => {
            current_live_commands_effective_revision(previous) != change.revision
        }
        RealtimeResourceName::Stages => previous.stages_revision != change.revision,
        RealtimeResourceName::Simulation => match change.resource_id.as_deref() {
            Some("preparation") => previous.simulation_preparation_revision != change.revision,
            Some("energies-current") => previous.scalars_revision
                .saturating_add(previous.field_revision) != change.revision,
            _ => true,
        },
        RealtimeResourceName::SceneDocument => previous.scene_revision != Some(change.revision),
        RealtimeResourceName::PlanarMonitors => previous.scene_revision != Some(change.revision),
        RealtimeResourceName::LiveTextures => previous.live_textures_revision != change.revision,
        // Job changes carry independent per-job revisions and are published directly.
        RealtimeResourceName::AnalysisTextureJobs => true,
        RealtimeResourceName::PlanarFields => match change.resource_id.as_deref() {
            Some("monitor") => previous.scene_revision != Some(change.revision),
            Some("mesh") => previous.mesh_revision != change.revision || domain_generation_changed,
            _ => previous.field_revision != change.revision || domain_generation_changed,
        },
        RealtimeResourceName::Events => true,
        RealtimeResourceName::Script => previous.script_revision != change.revision,
        RealtimeResourceName::SessionFiles => previous.session_files_revision != change.revision,
        RealtimeResourceName::VisualizationClientAcks => true,
    }
}

#[cfg(test)]
mod realtime_change_tests {
    use super::*;
    use std::collections::BTreeSet;

    fn revisions() -> RealtimeResourceRevisionMap {
        RealtimeResourceRevisionMap {
            topology_revision: 11,
            field_catalog_revision: 12,
            field_revision: 13,
            field_quantity_revisions: BTreeMap::from([
                ("H_eff".to_string(), 5),
                ("m".to_string(), 13),
            ]),
            slice_revision: 14,
            artifact_revision: 15,
            command_completion_revision: 16,
            fields_revision: 13, // must equal field_revision — they share the same source
            scalars_revision: 18,
            domain_generation_id: "19".to_string(),
            artifacts_revision: 20,
            engine_log_revision: 21,
            solver_profile_revision: 0,
            display_revision: 22,
            workspace_revision: 23,
            mesh_revision: 24,
            region_membership_revision: 31,
            mesh_build_revision: 25,
            commands_revision: 26,
            stages_revision: 27,
            simulation_preparation_revision: 30,
            scene_revision: Some(28),
            script_revision: 32,
            session_files_revision: 0,
            visualization_state_revision: 29,
            live_textures_revision: 1,
        }
    }

    #[test]
    fn realtime_texture_revision_is_reported_on_reconnect_only_when_changed() {
        let previous = revisions();
        let mut current = previous.clone();
        current.live_textures_revision += 1;
        let state = CurrentLiveRealtimeState {
            session_id: "session-1".to_string(),
            run_id: None,
            revisions: current,
            mesh_resource_fetches: Vec::new(),
            runtime_active: false,
            diagnostics_revision: 0,
        };
        let changes = current_live_realtime_changes_since(&state, Some(&previous));
        assert_eq!(changes.len(), 1);
        assert!(matches!(changes[0].resource, RealtimeResourceName::LiveTextures));
        assert_eq!(changes[0].revision, previous.live_textures_revision + 1);
        assert!(current_live_realtime_changes_since(&state, Some(&state.revisions)).is_empty());
    }

    #[test]
    fn realtime_changes_include_mesh_and_scene_resource_fetches() {
        let state = CurrentLiveRealtimeState {
            session_id: "session-1".to_string(),
            run_id: Some("run-1".to_string()),
            revisions: revisions(),
            mesh_resource_fetches: vec![
                "/v2/sessions/current/meshing/meshes/shared-domain/manifest".to_string(),
                "/v2/sessions/current/meshing/meshes/shared-domain/topology".to_string(),
                "/v2/sessions/current/meshing/meshes/shared-domain/quality".to_string(),
                "/v2/sessions/current/meshing/meshes/shared-domain/realized-size-fields"
                    .to_string(),
                "/v2/sessions/current/meshing/mesh/periodic_pairs.v1".to_string(),
            ],
            runtime_active: false,
            diagnostics_revision: 0,
        };

        let fetches = current_live_realtime_changes(&state)
            .into_iter()
            .filter_map(|change| change.recommended_fetch)
            .collect::<BTreeSet<_>>();

        assert!(fetches.contains("/v2/sessions/current/data/domain/topology"));
        assert!(fetches.contains("/v2/sessions/current/data/fdm-region-memberships"));
        assert!(fetches.contains("/v2/sessions/current/meshing/builds/current"));
        assert!(fetches.contains("/v2/sessions/current/meshing/builds/latest-successful"));
        assert!(fetches.contains("/v2/sessions/current/meshing/summary"));
        assert!(fetches.contains("/v2/sessions/current/meshing/meshes/shared-domain/manifest"));
        assert!(fetches.contains("/v2/sessions/current/meshing/meshes/shared-domain/topology"));
        assert!(fetches.contains("/v2/sessions/current/meshing/meshes/shared-domain/quality"));
        assert!(fetches
            .contains("/v2/sessions/current/meshing/meshes/shared-domain/realized-size-fields"));
        assert!(fetches.contains("/v2/sessions/current/meshing/mesh/periodic_pairs.v1"));
        assert!(fetches.contains("/v2/sessions/current/model/scene"));
        assert!(fetches.contains("/v2/sessions/current/model/planar-monitors"));
        assert!(fetches.contains("/v2/sessions/current/visualization/state"));
    }

    #[test]
    fn mo6b_mesh_resource_fetches_and_realtime_changes_include_quality_gates_report_semantics_and_quality_data() {
        let request = serde_json::from_value(serde_json::json!({"session_id": "mo6b-test"})).unwrap();
        let mut snapshot = crate::session::default_current_live_state(&request);
        let mut mesh = fullmag_ir::MeshIR::default();
        mesh.mesh_name = "study_domain".into();
        mesh.nodes = vec![
            [0.0, 0.0, 0.0],
            [1e-8, 0.0, 0.0],
            [0.0, 1e-8, 0.0],
            [0.0, 0.0, 1e-8],
        ];
        mesh.cells = fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]);
        mesh.element_markers = vec![1];
        snapshot.fem_mesh = Some(
            fullmag_runner::FemMeshPayload::from_geometry_only_domain_mesh(&mesh, &[], &[], None)
                .into(),
        );

        let mesh_fetches = current_live_mesh_resource_fetches(&snapshot);
        for required in [
            "/v2/sessions/current/meshing/meshes/shared-domain/quality-gates",
            "/v2/sessions/current/meshing/meshes/shared-domain/report",
            "/v2/sessions/current/meshing/semantics",
            "/v2/sessions/current/meshing/meshes/shared-domain/quality/data",
        ] {
            assert!(
                mesh_fetches.iter().any(|path| path == required),
                "current_live_mesh_resource_fetches missing {required}: {mesh_fetches:?}"
            );
        }

        let previous = revisions();
        let mut current = previous.clone();
        current.mesh_revision += 1;
        let state = CurrentLiveRealtimeState {
            session_id: "mo6b-test".to_string(),
            run_id: None,
            revisions: current,
            mesh_resource_fetches: mesh_fetches,
            runtime_active: false,
            diagnostics_revision: 0,
        };
        let emitted = current_live_realtime_changes_since(&state, Some(&previous))
            .into_iter()
            .filter_map(|change| change.recommended_fetch)
            .collect::<BTreeSet<_>>();
        for required in [
            "/v2/sessions/current/meshing/meshes/shared-domain/quality-gates",
            "/v2/sessions/current/meshing/meshes/shared-domain/report",
            "/v2/sessions/current/meshing/semantics",
            "/v2/sessions/current/meshing/meshes/shared-domain/quality/data",
        ] {
            assert!(
                emitted.contains(required),
                "mesh_revision bump realtime changes missing {required}: {emitted:?}"
            );
        }
    }

    #[test]
    fn realtime_changes_since_refreshes_only_fdm_membership_when_its_revision_changes() {
        let previous = revisions();
        let mut current = previous.clone();
        current.region_membership_revision += 1;
        let state = CurrentLiveRealtimeState {
            session_id: "session-1".to_string(),
            run_id: Some("run-1".to_string()),
            revisions: current,
            mesh_resource_fetches: Vec::new(),
            runtime_active: false,
            diagnostics_revision: 0,
        };

        let changes = current_live_realtime_changes_since(&state, Some(&previous));
        assert_eq!(changes.len(), 1);
        let change = &changes[0];
        assert!(matches!(change.resource, RealtimeResourceName::Domain));
        assert_eq!(
            change.resource_id.as_deref(),
            Some("fdm-region-memberships")
        );
        assert_eq!(
            change.recommended_fetch.as_deref(),
            Some("/v2/sessions/current/data/fdm-region-memberships")
        );
        assert_eq!(change.domain_generation_id.as_deref(), Some("19"));
    }

    #[test]
    fn realtime_planar_changes_are_invalidation_only_and_revision_scoped() {
        let changes = current_live_realtime_changes(&CurrentLiveRealtimeState {
            session_id: "session-1".to_string(),
            run_id: Some("run-1".to_string()),
            revisions: revisions(),
            mesh_resource_fetches: Vec::new(),
            runtime_active: false,
            diagnostics_revision: 0,
        });
        let monitor = changes
            .iter()
            .find(|change| matches!(change.resource, RealtimeResourceName::PlanarMonitors))
            .expect("planar monitor collection invalidation");
        assert_eq!(monitor.revision, 28);
        assert!(monitor.quantity_ids.is_empty());
        assert_eq!(
            monitor.recommended_fetch.as_deref(),
            Some("/v2/sessions/current/model/planar-monitors")
        );

        let planar_fields = changes
            .iter()
            .filter(|change| matches!(change.resource, RealtimeResourceName::PlanarFields))
            .collect::<Vec<_>>();
        assert_eq!(planar_fields.len(), 3);
        assert!(planar_fields
            .iter()
            .all(|change| change.recommended_fetch.is_none()));
        assert!(planar_fields
            .iter()
            .any(|change| change.resource_id.as_deref() == Some("monitor")));
        assert!(planar_fields
            .iter()
            .any(|change| change.resource_id.as_deref() == Some("field")));
        assert!(planar_fields
            .iter()
            .any(|change| change.resource_id.as_deref() == Some("mesh")));
        let wire = serde_json::to_string(&planar_fields).expect("realtime changes serialize");
        for forbidden in [
            "scalar_values",
            "vector_values",
            "occupancy",
            "mesh_overlay",
        ] {
            assert!(
                !wire.contains(forbidden),
                "realtime invalidation payload must not contain {forbidden}"
            );
        }
    }

    #[test]
    fn realtime_changes_publish_separate_field_catalog_and_field_sample_changes() {
        let changes = current_live_realtime_changes(&CurrentLiveRealtimeState {
            session_id: "session-1".to_string(),
            run_id: Some("run-1".to_string()),
            revisions: revisions(),
            mesh_resource_fetches: Vec::new(),
            runtime_active: false,
            diagnostics_revision: 0,
        });

        assert!(changes.iter().any(|change| {
            matches!(change.resource, RealtimeResourceName::Fields)
                && change.resource_id.as_deref() == Some("catalog")
                && change.recommended_fetch.as_deref() == Some("/v2/sessions/current/data/fields")
        }));
        assert!(changes.iter().any(|change| {
            matches!(change.resource, RealtimeResourceName::Fields)
                && change.resource_id.as_deref() == Some("samples")
                && change.recommended_fetch.is_none()
                && change.broad
                && change.quantity_ids == vec!["H_eff".to_string(), "m".to_string()]
        }));
        assert!(changes.iter().all(|change| {
            change
                .recommended_fetch
                .as_deref()
                .is_none_or(|fetch| !fetch.contains("/samples/vector"))
        }));
    }

    #[test]
    fn realtime_changes_since_omits_unchanged_static_resources() {
        let mut current_revisions = revisions();
        current_revisions.field_catalog_revision += 1;
        let state = CurrentLiveRealtimeState {
            session_id: "session-1".to_string(),
            run_id: Some("run-1".to_string()),
            revisions: current_revisions,
            mesh_resource_fetches: vec![
                "/v2/sessions/current/meshing/meshes/shared-domain/manifest".to_string(),
                "/v2/sessions/current/meshing/meshes/shared-domain/topology".to_string(),
                "/v2/sessions/current/meshing/meshes/shared-domain/quality".to_string(),
                "/v2/sessions/current/meshing/meshes/shared-domain/realized-size-fields"
                    .to_string(),
            ],
            runtime_active: false,
            diagnostics_revision: 0,
        };

        let fetches = current_live_realtime_changes_since(&state, Some(&revisions()))
            .into_iter()
            .filter_map(|change| change.recommended_fetch)
            .collect::<BTreeSet<_>>();

        assert_eq!(fetches.len(), 1);
        assert!(fetches.contains("/v2/sessions/current/data/fields"));
        assert!(!fetches.contains("/v2/sessions/current/meshing/meshes/shared-domain/topology"));
        assert!(!fetches.contains("/v2/sessions/current/workspace/selection"));
    }

    #[test]
    fn realtime_changes_since_refreshes_commands_when_command_completion_changes() {
        let mut previous = revisions();
        previous.commands_revision = 1;
        previous.command_completion_revision = 1000;

        let mut current = previous.clone();
        current.command_completion_revision = 2000;
        let expected_revision = current_live_commands_effective_revision(&current);
        let state = CurrentLiveRealtimeState {
            session_id: "session-1".to_string(),
            run_id: Some("run-1".to_string()),
            revisions: current,
            mesh_resource_fetches: Vec::new(),
            runtime_active: false,
            diagnostics_revision: 0,
        };

        let changes = current_live_realtime_changes_since(&state, Some(&previous));

        assert!(changes.iter().any(|change| {
            matches!(change.resource, RealtimeResourceName::Commands)
                && change.revision == expected_revision
                && change.recommended_fetch.as_deref()
                    == Some("/v2/sessions/current/simulation/commands")
        }));
    }

    #[test]
    fn realtime_changes_since_refreshes_commands_when_command_is_queued_after_completion() {
        let mut previous = revisions();
        previous.commands_revision = 3;
        previous.command_completion_revision = 1000;

        let mut current = previous.clone();
        current.commands_revision = 4;
        let state = CurrentLiveRealtimeState {
            session_id: "session-1".to_string(),
            run_id: Some("run-1".to_string()),
            revisions: current,
            mesh_resource_fetches: Vec::new(),
            runtime_active: false,
            diagnostics_revision: 0,
        };

        let changes = current_live_realtime_changes_since(&state, Some(&previous));

        assert!(changes.iter().any(|change| {
            matches!(change.resource, RealtimeResourceName::Commands)
                && change.recommended_fetch.as_deref()
                    == Some("/v2/sessions/current/simulation/commands")
        }));
    }

    #[test]
    fn realtime_changes_since_refreshes_field_samples_when_live_field_data_changes() {
        let previous = revisions();
        let mut current_revisions = previous.clone();
        current_revisions.field_revision += 1;
        current_revisions.fields_revision = current_revisions.field_revision;
        current_revisions
            .field_quantity_revisions
            .insert("m".to_string(), current_revisions.field_revision);
        let state = CurrentLiveRealtimeState {
            session_id: "session-1".to_string(),
            run_id: Some("run-1".to_string()),
            revisions: current_revisions,
            mesh_resource_fetches: Vec::new(),
            runtime_active: false,
            diagnostics_revision: 0,
        };

        let changes = current_live_realtime_changes_since(&state, Some(&previous));

        assert!(changes.iter().any(|change| {
            matches!(change.resource, RealtimeResourceName::Fields)
                && change.resource_id.as_deref() == Some("samples")
                && change.recommended_fetch.is_none()
                && !change.broad
                && change.quantity_ids == vec!["m".to_string()]
        }));
        assert!(changes.iter().any(|change| {
            matches!(change.resource, RealtimeResourceName::PlanarFields)
                && change.resource_id.as_deref() == Some("field")
                && !change.broad
                && change.quantity_ids == vec!["m".to_string()]
        }));
    }

    #[test]
    fn realtime_changes_since_refreshes_field_samples_when_only_domain_generation_changes() {
        let previous = revisions();
        let mut current_revisions = previous.clone();
        current_revisions.domain_generation_id = "20".to_string();
        let state = CurrentLiveRealtimeState {
            session_id: "session-1".to_string(),
            run_id: Some("run-1".to_string()),
            revisions: current_revisions,
            mesh_resource_fetches: Vec::new(),
            runtime_active: false,
            diagnostics_revision: 0,
        };

        let changes = current_live_realtime_changes_since(&state, Some(&previous));

        assert!(changes.iter().any(|change| {
            matches!(change.resource, RealtimeResourceName::Fields)
                && change.resource_id.as_deref() == Some("samples")
                && change.revision == previous.field_revision
                && change.domain_generation_id.as_deref() == Some("20")
        }));
    }

    #[test]
    fn realtime_changes_since_does_not_refresh_field_vectors_when_only_snapshot_counter_changes() {
        // Scenario: fields_revision stays the same but some other revision changed.
        // The field-samples change should NOT appear in the diff.
        let previous = revisions();
        let mut current = revisions();
        // Bump scalars (a different resource) without touching field_revision/fields_revision.
        current.scalars_revision += 1;

        let state = CurrentLiveRealtimeState {
            session_id: "session-1".to_string(),
            run_id: Some("run-1".to_string()),
            revisions: current,
            mesh_resource_fetches: Vec::new(),
            runtime_active: false,
            diagnostics_revision: 0,
        };

        let changes = current_live_realtime_changes_since(&state, Some(&previous));

        assert!(changes.iter().any(|change| {
            matches!(change.resource, RealtimeResourceName::Scalars)
                && change.resource_id.as_deref() == Some("table:default:rows")
                && change.recommended_fetch.as_deref()
                    == Some("/v2/sessions/current/data/tables/default/rows")
        }));
        // Field samples should NOT show up.
        assert!(changes
            .iter()
            .all(|c| !(matches!(c.resource, RealtimeResourceName::Fields)
                && c.resource_id.as_deref() == Some("samples"))));
    }

    #[test]
    fn realtime_batch_events_carry_coalescing_window_metadata() {
        let event = LiveRealtimeServerEvent::ResourceBatchChanged {
            seq: 1,
            ts: "2026-05-21T00:00:00.000Z".to_string(),
            session_id: "session-1".to_string(),
            run_id: None,
            contract_version: current_live_realtime_contract_version().to_string(),
            payload: ResourceBatchChangedPayload {
                changes: Vec::new(),
                coalesced: true,
                window_ms: 100,
            },
        };

        assert_eq!(
            current_live_realtime_event_coalesce_window_ms(&event),
            Some(100)
        );
    }

    #[test]
    fn realtime_command_and_stage_events_bypass_coalescing() {
        let event = LiveRealtimeServerEvent::ResourceBatchChanged {
            seq: 1,
            ts: "2026-05-21T00:00:00.000Z".to_string(),
            session_id: "session-1".to_string(),
            run_id: None,
            contract_version: current_live_realtime_contract_version().to_string(),
            payload: ResourceBatchChangedPayload {
                changes: vec![
                    RealtimeResourceChange {
                        resource: RealtimeResourceName::Stages,
                        revision: 2,
                        resource_id: None,
                        quantity_ids: Vec::new(),
                        broad: false,
                        domain_generation_id: None,
                        recommended_fetch: Some(
                            "/v2/sessions/current/simulation/stages/execution".to_string(),
                        ),
                    },
                    RealtimeResourceChange {
                        resource: RealtimeResourceName::Commands,
                        revision: 4,
                        resource_id: None,
                        quantity_ids: Vec::new(),
                        broad: false,
                        domain_generation_id: None,
                        recommended_fetch: Some(
                            "/v2/sessions/current/simulation/commands".to_string(),
                        ),
                    },
                ],
                coalesced: true,
                window_ms: 100,
            },
        };

        assert_eq!(current_live_realtime_event_coalesce_window_ms(&event), None);
    }

    #[test]
    fn realtime_qos_split_keeps_field_samples_coalesced_when_stages_are_immediate() {
        let policy = current_live_realtime_communication_policy_defaults();
        let batches = split_realtime_changes_for_qos(
            vec![
                RealtimeResourceChange {
                    resource: RealtimeResourceName::Stages,
                    revision: 2,
                    resource_id: None,
                    quantity_ids: Vec::new(),
                    broad: false,
                    domain_generation_id: None,
                    recommended_fetch: Some(
                        "/v2/sessions/current/simulation/stages/execution".to_string(),
                    ),
                },
                RealtimeResourceChange {
                    resource: RealtimeResourceName::Fields,
                    revision: 3,
                    resource_id: Some("samples".to_string()),
                    quantity_ids: vec!["m".to_string()],
                    broad: false,
                    domain_generation_id: Some("1".to_string()),
                    recommended_fetch: None,
                },
            ],
            true,
            250,
            &policy,
        );

        assert_eq!(batches.len(), 2);
        assert_eq!(batches[0].1, false);
        assert_eq!(batches[0].2, 0);
        assert!(batches[0]
            .0
            .iter()
            .all(|change| matches!(change.resource, RealtimeResourceName::Stages)));
        assert_eq!(batches[1].1, true);
        assert_eq!(batches[1].2, policy.field_sample_publish_ms);
        assert!(batches[1]
            .0
            .iter()
            .all(|change| matches!(change.resource, RealtimeResourceName::Fields)));
    }

    #[test]
    fn realtime_qos_split_uses_slow_windows_for_scalar_rows_and_field_samples() {
        let policy = current_live_realtime_communication_policy_defaults();
        let batches = split_realtime_changes_for_qos(
            vec![
                RealtimeResourceChange {
                    resource: RealtimeResourceName::Scalars,
                    revision: 5,
                    resource_id: Some("table:default:rows".to_string()),
                    quantity_ids: Vec::new(),
                    broad: false,
                    domain_generation_id: None,
                    recommended_fetch: Some(
                        "/v2/sessions/current/data/tables/default/rows".to_string(),
                    ),
                },
                RealtimeResourceChange {
                    resource: RealtimeResourceName::Fields,
                    revision: 6,
                    resource_id: Some("samples".to_string()),
                    quantity_ids: vec!["m".to_string()],
                    broad: false,
                    domain_generation_id: Some("1".to_string()),
                    recommended_fetch: None,
                },
            ],
            true,
            250,
            &policy,
        );

        assert_eq!(batches.len(), 2);
        assert_eq!(batches[0].1, true);
        assert_eq!(batches[0].2, policy.table_rows_min_refetch_ms);
        assert!(batches[0]
            .0
            .iter()
            .all(|change| matches!(change.resource, RealtimeResourceName::Scalars)));
        assert_eq!(batches[1].1, true);
        assert_eq!(batches[1].2, policy.field_sample_publish_ms);
        assert!(batches[1]
            .0
            .iter()
            .all(|change| matches!(change.resource, RealtimeResourceName::Fields)));
    }

    #[test]
    fn planar_field_changes_use_the_field_sample_qos_lane() {
        let policy = current_live_realtime_communication_policy_defaults();
        let batches = split_realtime_changes_for_qos(
            vec![RealtimeResourceChange {
                resource: RealtimeResourceName::PlanarFields,
                revision: 6,
                resource_id: Some("field".to_string()),
                quantity_ids: vec!["m".to_string()],
                broad: false,
                domain_generation_id: Some("1".to_string()),
                recommended_fetch: None,
            }],
            true,
            250,
            &policy,
        );

        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].1, true);
        assert_eq!(batches[0].2, policy.field_sample_publish_ms);
    }

    fn scalar_qos_sample(
        run_id: &str,
        revision: u64,
        step: u64,
        terminal: bool,
    ) -> PendingRealtimeScalarSample {
        PendingRealtimeScalarSample {
            session_id: "session-1".to_string(),
            run_id: Some(run_id.to_string()),
            revision,
            row: ScalarRow {
                kind: fullmag_quantities::StepDataKind::PhysicalObservation,
                solver_progress: None,
                observation_frame: None,
                step,
                time: step as f64,
                solver_dt: 1.0,
                error_estimate: None,
                max_error: None,
                dt_suggested: None,
                rejected_attempts: 0,
                pseudo_time_s: None,
                active_runtime_s: None,
                mx: 0.0,
                my: 0.0,
                mz: 1.0,
                e_ex: 0.0,
                e_demag: 0.0,
                e_ext: 0.0,
                e_ani: 0.0,
                e_dmi: 0.0,
                e_rotated_dmi: Some(0.0),
                e_total: 0.0,
                max_dm_dt: 0.0,
                max_h_eff: 0.0,
                max_h_demag: 0.0,
                max_torque_Apm: 0.0,
                max_torque_T: 0.0,
                per_object_scalars: HashMap::new(),
                direct_spin_torque: None,
                table_expressions: Vec::new(),
                unmeasured_scalars: Default::default(),
            },
            terminal,
        }
    }

    #[test]
    fn scalar_qos_publishes_first_sample_immediately() {
        let mut state = CurrentLiveRealtimeScalarSampleQosState::default();
        let now = tokio::time::Instant::now();

        let action = state.admit(scalar_qos_sample("run-1", 1, 1, false), now, 200);

        assert!(matches!(action, ScalarSampleQosAction::Publish(_)));
        assert!(state.pending.is_none());
    }

    #[test]
    fn scalar_qos_keeps_only_latest_sample_inside_window() {
        let mut state = CurrentLiveRealtimeScalarSampleQosState::default();
        let now = tokio::time::Instant::now();
        assert!(matches!(
            state.admit(scalar_qos_sample("run-1", 1, 1, false), now, 200),
            ScalarSampleQosAction::Publish(_)
        ));

        let first_pending = state.admit(
            scalar_qos_sample("run-1", 2, 2, false),
            now + Duration::from_millis(10),
            200,
        );
        let replacement = state.admit(
            scalar_qos_sample("run-1", 3, 3, false),
            now + Duration::from_millis(20),
            200,
        );

        assert!(matches!(
            first_pending,
            ScalarSampleQosAction::Schedule { .. }
        ));
        assert!(matches!(replacement, ScalarSampleQosAction::Pending));
        assert_eq!(
            state.pending.as_ref().map(|sample| sample.revision),
            Some(3)
        );
    }

    #[test]
    fn scalar_qos_terminal_bypasses_window_and_clears_pending() {
        let mut state = CurrentLiveRealtimeScalarSampleQosState::default();
        let now = tokio::time::Instant::now();
        let _ = state.admit(scalar_qos_sample("run-1", 1, 1, false), now, 200);
        let _ = state.admit(
            scalar_qos_sample("run-1", 2, 2, false),
            now + Duration::from_millis(10),
            200,
        );

        let action = state.admit(
            scalar_qos_sample("run-1", 3, 2, true),
            now + Duration::from_millis(20),
            200,
        );

        assert!(matches!(action, ScalarSampleQosAction::Publish(_)));
        assert!(state.pending.is_none());
    }

    #[test]
    fn scalar_qos_new_run_discards_previous_pending_sample() {
        let mut state = CurrentLiveRealtimeScalarSampleQosState::default();
        let now = tokio::time::Instant::now();
        let _ = state.admit(scalar_qos_sample("run-1", 1, 1, false), now, 200);
        let _ = state.admit(
            scalar_qos_sample("run-1", 2, 2, false),
            now + Duration::from_millis(10),
            200,
        );

        let action = state.admit(
            scalar_qos_sample("run-2", 3, 2, false),
            now + Duration::from_millis(20),
            200,
        );

        assert!(matches!(action, ScalarSampleQosAction::Publish(_)));
        assert!(state.pending.is_none());
        assert_eq!(
            state.identity,
            Some(("session-1".to_string(), Some("run-2".to_string())))
        );
    }

    #[tokio::test]
    async fn scalar_qos_reloads_patched_interval_before_flush() {
        let state = crate::router_v2::tests::test_app_state();
        let mut events = state.current_live_realtime_events.subscribe();
        state
            .current_live_realtime_policy
            .write()
            .await
            .effective
            .scalar_telemetry_publish_ms = 40;

        queue_current_live_realtime_scalar_sample(
            state.as_ref(),
            scalar_qos_sample("run-1", 1, 1, false),
        )
        .await
        .expect("first scalar sample");
        events.recv().await.expect("first scalar event");

        queue_current_live_realtime_scalar_sample(
            state.as_ref(),
            scalar_qos_sample("run-1", 2, 2, false),
        )
        .await
        .expect("pending scalar sample");
        state
            .current_live_realtime_policy
            .write()
            .await
            .effective
            .scalar_telemetry_publish_ms = 140;

        assert!(
            tokio::time::timeout(Duration::from_millis(80), events.recv())
                .await
                .is_err(),
            "the stale 40 ms deadline must not publish after the policy changes"
        );
        let event = tokio::time::timeout(Duration::from_millis(160), events.recv())
            .await
            .expect("patched scalar deadline")
            .expect("latest scalar event");
        let event: LiveRealtimeServerEvent =
            serde_json::from_str(&event.json).expect("scalar event JSON");
        let LiveRealtimeServerEvent::ScalarSample { payload, .. } = event else {
            panic!("expected scalar.sample event");
        };
        assert_eq!(payload.revision, 2);
    }

    #[test]
    fn diagnostics_summary_qos_keeps_cpu_gpu_separate_from_solver_profile() {
        let policy = current_live_realtime_communication_policy_defaults();
        let mut changes = current_live_diagnostic_changes(true, 42);
        changes.push(RealtimeResourceChange {
            resource: RealtimeResourceName::Diagnostics,
            revision: 7,
            resource_id: Some("solver-profile".to_string()),
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: None,
            recommended_fetch: Some("/v2/sessions/current/diagnostics/solver-profile".to_string()),
        });

        let batches = split_realtime_changes_for_qos(changes, true, 250, &policy);

        assert_eq!(batches.len(), 2);
        let solver = batches
            .iter()
            .find(|(changes, _, _)| {
                changes
                    .iter()
                    .any(|change| change.resource_id.as_deref() == Some("solver-profile"))
            })
            .expect("solver-profile lifecycle batch");
        assert_eq!(solver.2, 250);
        let hardware = batches
            .iter()
            .find(|(changes, _, _)| {
                changes
                    .iter()
                    .any(|change| change.resource_id.as_deref() == Some("cpu"))
            })
            .expect("CPU/GPU diagnostics summary batch");
        assert_eq!(hardware.2, policy.diagnostics_summary_ms);
        assert_eq!(
            hardware
                .0
                .iter()
                .filter_map(|change| change.recommended_fetch.as_deref())
                .collect::<Vec<_>>(),
            vec![
                "/v2/sessions/current/diagnostics/cpu",
                "/v2/sessions/current/diagnostics/gpu",
            ]
        );
    }

    #[test]
    fn diagnostics_summary_qos_emits_no_cpu_or_gpu_for_inactive_runtime() {
        assert!(current_live_diagnostic_changes(false, 42).is_empty());
    }
}

#[cfg(test)]
mod terminal_snapshot_route_tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    #[tokio::test]
    async fn terminal_snapshot_route_publishes_one_coherent_field_invalidation() {
        let state = crate::router_v2::tests::test_app_state();
        let mut events = state.current_live_realtime_events.subscribe();
        let app = Router::new()
            .route("/snapshot", post(sync_current_live_snapshot))
            .with_state(state.clone());
        let mut body = json!({
            "session_id": "terminal-session",
            "live_state": {
                "status": "completed",
                "updated_at_unix_ms": 1234,
                "latest_step": {
                    "step": 41,
                    "time": 2.5e-12,
                    "dt": 1.0e-15,
                    "e_ex": 0.0,
                    "e_demag": 0.0,
                    "e_ext": 0.0,
                    "e_ani": 0.0,
                    "e_dmi": 0.0,
                    "e_total": 0.0,
                    "max_dm_dt": 0.0,
                    "max_h_eff": 0.0,
                    "max_h_demag": 0.0,
                    "max_torque_Apm": 0.0,
                    "max_torque_T": 0.0,
                    "wall_time_ns": 0,
                    "grid": [1, 1, 1],
                    "magnetization": [0.0, 0.0, 1.0],
                    "finished": true
                }
            },
            "replace_latest_fields": true,
            "field_generation": { "run_id": "terminal-run", "sequence": 9 },
            "clear_preview_cache": true,
            "latest_fields": {
                "m": { "values": [[0.0, 0.0, 1.0]], "layout": { "grid_cells": [1, 1, 1] } },
                "H_eff": { "values": [[0.0, 1.0, 0.0]], "layout": { "grid_cells": [1, 1, 1] } }
            }
        });

        let bootstrap: CurrentLiveSnapshotRequest =
            serde_json::from_value(body.clone()).expect("bootstrap request");
        body["session"] = serde_json::to_value(default_current_live_state(&bootstrap).session)
            .expect("full canonical bootstrap session");

        let response = app
            .oneshot(
                Request::post("/snapshot")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(serde_json::to_vec(&body).expect("request JSON")))
                    .expect("request"),
            )
            .await
            .expect("snapshot response");
        assert_eq!(response.status(), StatusCode::OK);

        let snapshot = state
            .current_live_state
            .read()
            .await
            .clone()
            .expect("published session state");
        assert_eq!(
            snapshot
                .live_state
                .as_ref()
                .map(|live| live.status.as_str()),
            Some("completed")
        );
        assert!(snapshot
            .live_state
            .as_ref()
            .is_some_and(|live| live.latest_step.finished));
        assert!(snapshot.latest_fields.get("m").is_some());
        assert!(snapshot.latest_fields.get("H_eff").is_some());

        let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .expect("terminal invalidation timeout")
            .expect("terminal invalidation");
        let event: LiveRealtimeServerEvent =
            serde_json::from_str(&event.json).expect("realtime event JSON");
        let LiveRealtimeServerEvent::ResourceBatchChanged { payload, .. } = event else {
            panic!("expected resource batch invalidation");
        };
        assert!(payload.changes.iter().any(|change| {
            matches!(change.resource, RealtimeResourceName::Fields)
                && change.resource_id.as_deref() == Some("samples")
                && change.quantity_ids.iter().any(|id| id == "m")
                && change.quantity_ids.iter().any(|id| id == "H_eff")
        }));
        assert!(
            events.try_recv().is_err(),
            "terminal publication must emit one batch"
        );
    }
}

#[cfg(test)]
mod live_retirement_router_tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    const OPERATOR_TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn operator_state() -> Arc<AppState> {
        let mut state = crate::router_v2::tests::test_app_state();
        Arc::get_mut(&mut state)
            .expect("test state has one owner")
            .local_compute_operator_token = Some(Arc::<str>::from(OPERATOR_TOKEN));
        state
    }

    fn retirement_app(state: Arc<AppState>) -> Router {
        super::merge_live_retirement_routes(Router::new(), state.clone()).with_state(state)
    }

    fn operator_header() -> (&'static str, String) {
        ("authorization", format!("Bearer {OPERATOR_TOKEN}"))
    }

    fn valid_retirement_body(state: &AppState) -> serde_json::Value {
        serde_json::json!({
            "schema": "fullmag.live-workspace-retirement-request.v1",
            "operation_id": "retire-test",
            "session_id": "session-test",
            "run_id": "run-test",
            "request_scope_epoch": format!(
                "{}:{}",
                state.request_scope_instance_id,
                state
                    .current_live_session_epoch
                    .load(std::sync::atomic::Ordering::Acquire)
            )
        })
    }

    #[tokio::test]
    async fn authorized_empty_context_uses_the_production_retirement_composition() {
        let state = operator_state();
        let (header_name, header_value) = operator_header();
        let response = retirement_app(state)
            .oneshot(
                Request::get(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, header_value)
                    .body(Body::empty())
                    .expect("context request"),
            )
            .await
            .expect("context response");

        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn unauthenticated_empty_context_is_rejected_by_the_real_route() {
        let response = retirement_app(operator_state())
            .oneshot(
                Request::get(live_retirement::RETIREMENT_ENDPOINT)
                    .body(Body::empty())
                    .expect("context request"),
            )
            .await
            .expect("context response");

        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn unauthenticated_empty_post_is_rejected_before_freeze() {
        let state = operator_state();
        let body = valid_retirement_body(&state);
        let response = retirement_app(state.clone())
            .oneshot(
                Request::post(live_retirement::RETIREMENT_ENDPOINT)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&body).expect("request JSON"),
                    ))
                    .expect("retirement request"),
            )
            .await
            .expect("retirement response");

        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let permit = tokio::time::timeout(
            Duration::from_secs(1),
            state.development_admission.admit(),
        )
        .await
        .expect("unauthorized POST must not leave admission closed")
        .expect("admission must remain open");
        drop(permit);
    }

    #[tokio::test]
    async fn authorized_empty_post_returns_bounded_conflict_and_reopens_freeze() {
        let state = operator_state();
        let (header_name, header_value) = operator_header();
        let body = valid_retirement_body(&state);
        let response = tokio::time::timeout(
            Duration::from_secs(1),
            retirement_app(state.clone()).oneshot(
                Request::post(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, header_value)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&body).expect("request JSON"),
                    ))
                    .expect("retirement request"),
            ),
        )
        .await
        .expect("retirement request must not self-deadlock")
        .expect("retirement response");

        assert_eq!(response.status(), StatusCode::CONFLICT);
        let permit = tokio::time::timeout(
            Duration::from_secs(1),
            state.development_admission.admit(),
        )
        .await
        .expect("retirement failure must reopen admission")
        .expect("admission must reopen after retirement failure");
        drop(permit);
    }

    static RETIREMENT_ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[tokio::test]
    async fn live_retirement_get_and_post_operate_on_scratch_session_in_fresh_context() {
        let _env_lock = RETIREMENT_ENV_LOCK.lock().await;
        let dir = tempfile::tempdir().expect("tempdir for retirement store");
        let store_root = dir.path().join("accepted-store");
        let ledger_root = dir.path().join("host-ledger");
        let app_state_root = dir.path().join("app-state");
        std::fs::create_dir_all(&app_state_root).unwrap();
        let store = fullmag_session::SessionStore::open(&store_root).unwrap();
        let budget = fullmag_session::FmsResourceBudget {
            cpu_millis: 1000,
            memory_bytes: 1024,
            storage_bytes: 1024,
            gpu_memory_bytes: 0,
        };
        let policy = fullmag_session::host_resource_ledger::HostResourceLedgerPolicy {
            schema_version:
                fullmag_session::host_resource_ledger::HOST_RESOURCE_LEDGER_POLICY_SCHEMA_V1.into(),
            host_id: "host-scratch-retire-test".into(),
            topology_sha256: "b".repeat(64),
            revision: 1,
            owner_epoch: 1,
            total_budget: fullmag_session::FmsResourceBudget {
                cpu_millis: 4000,
                memory_bytes: 8192,
                storage_bytes: 8192,
                gpu_memory_bytes: 0,
            },
            allowed_cpu_ids: std::collections::BTreeSet::new(),
            gpu_vram_bytes_by_uuid: std::collections::BTreeMap::new(),
        };
        let _ledger = fullmag_session::host_resource_ledger::HostResourceLedger::initialize_for_application(
            &app_state_root,
            &ledger_root,
            policy.clone(),
        )
        .unwrap();
        let config_path = store.root().join("runtime-services/APPLICATION.json");
        std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        let config = fullmag_session::runtime_service::RuntimeServiceConfig {
            schema_version: "runtime_service_config.v2".into(),
            store_root: store.root().to_owned(),
            target_id: "desktop".into(),
            compute_pool_id: "compute.scratch-retire-test".into(),
            preparation_pool_id: "prep.scratch-retire-test".into(),
            compute_resources: vec![fullmag_session::FmsSchedulerResourceOffer {
                resource_id: "compute.scratch-retire-test".into(),
                kind: fullmag_session::FmsResourceKind::Cpu,
                budget: budget.clone(),
            }],
            preparation_resources: vec![fullmag_session::FmsPreparationResourceOffer {
                resource_id: "prep.scratch-retire-test".into(),
                budget,
            }],
            worker_timeout_seconds: 30,
            preparation_timeout_seconds: 30,
            heartbeat_interval_milliseconds: 1000,
            startup_timeout_seconds: 10,
            drain_timeout_seconds: 30,
            host_execution: Some(
                fullmag_session::runtime_service_host::RuntimeServiceHostExecution {
                    schema_version:
                        fullmag_session::runtime_service_host::RUNTIME_SERVICE_HOST_EXECUTION_SCHEMA_V1
                            .into(),
                    ledger_root,
                    policy,
                    runtime_generation_sha256: None,
                    compute_max_concurrency: 1,
                    preparation_max_concurrency: 1,
                    compute_placements: std::collections::BTreeMap::from([(
                        "compute.scratch-retire-test".into(),
                        fullmag_session::runtime_service_host::RuntimeServiceHostPlacement {
                            cpu_ids: std::collections::BTreeSet::new(),
                            gpu_uuid: None,
                        },
                    )]),
                    preparation_cpu_ids: std::collections::BTreeMap::from([(
                        "prep.scratch-retire-test".into(),
                        std::collections::BTreeSet::new(),
                    )]),
                },
            ),
        };
        std::fs::write(&config_path, serde_json::to_vec_pretty(&config).unwrap()).unwrap();

        struct EnvRestore {
            key: &'static str,
            prev: Option<std::ffi::OsString>,
        }
        impl Drop for EnvRestore {
            fn drop(&mut self) {
                match self.prev.as_ref() {
                    Some(val) => std::env::set_var(self.key, val),
                    None => std::env::remove_var(self.key),
                }
            }
        }
        let _state_root_guard = EnvRestore {
            key: "FULLMAG_STATE_ROOT",
            prev: std::env::var_os("FULLMAG_STATE_ROOT"),
        };
        std::env::set_var("FULLMAG_STATE_ROOT", &app_state_root);

        let mut state = operator_state();
        Arc::get_mut(&mut state)
            .expect("test state has one owner")
            .submit_store_root = Some(store_root.clone());

        // Create a scratch session (lives in a fresh LiveSessionContext, NOT bound_session).
        let (_, Json(created)) = crate::router_v2::handlers::sessions::create(
            State(state.clone()),
            Json(crate::schemas::sessions::CreateSessionRequest {
                name: "Scratch For Retirement".to_string(),
                backend: "fdm".to_string(),
                device: "cpu".to_string(),
                precision: "double".to_string(),
                replace_current: false,
                replace_session_id: None,
                replace_session_epoch: None,
                replace_session_scope: None,
                create_new_slot: false,
                output_storage: None,
                gpu_selection: None,
            }),
        )
        .await
        .expect("scratch session must be created");
        assert!(
            state.bound_session.current_live_state.read().await.is_none(),
            "scratch session must live in a fresh context, not startup bound_session"
        );
        let scratch_ctx = state
            .get_live_session(&created.session_id)
            .expect("scratch session must be registered in live_sessions");
        assert!(!Arc::ptr_eq(&scratch_ctx, &state.bound_session));

        // 1. GET /v1/internal/live/current/retire must see the scratch session's ID and run_id.
        let (header_name, header_value) = operator_header();
        let get_resp = retirement_app(state.clone())
            .oneshot(
                Request::get(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, header_value.clone())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_resp.status(), StatusCode::OK);
        let get_bytes = axum::body::to_bytes(get_resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let get_json: serde_json::Value = serde_json::from_slice(&get_bytes).unwrap();
        assert_eq!(
            get_json["session_id"].as_str(),
            Some(created.session_id.as_str()),
            "GET retirement context must see scratch session ID, got: {get_json:?}"
        );
        let scratch_run_id = get_json["run_id"]
            .as_str()
            .expect("GET retirement context must expose non-empty run_id")
            .to_string();
        let scratch_scope = get_json["request_scope_epoch"]
            .as_str()
            .expect("GET retirement context must expose request_scope_epoch")
            .to_string();

        // Mark the scratch session as an unadmitted terminal startup_failed workspace with
        // a valid authored scene so POST retirement exercises the full archive export
        // (including rendered main.py) + pointer clear + registry removal.
        {
            let mut scene = crate::router_v2::tests::sample_scene_document();
            scene.scene.id = created.session_id.clone();
            let mut guard = scratch_ctx.current_live_state.write().await;
            let snap = guard.as_mut().unwrap();
            snap.scene_document = Some(scene);
            snap.session.status = "startup_failed".to_string();
            snap.runtime_status = crate::session::build_runtime_status_view("startup_failed");
            snap.run = None;
            snap.stage_execution = None;
            snap.live_state = None;
        }

        // 2. POST /v1/internal/live/current/retire must archive and remove the scratch session.
        let post_body = serde_json::json!({
            "schema": "fullmag.live-workspace-retirement-request.v1",
            "operation_id": "0123456789abcdef0123456789abcdef",
            "session_id": created.session_id,
            "run_id": scratch_run_id,
            "request_scope_epoch": scratch_scope,
        });
        let post_resp = retirement_app(state.clone())
            .oneshot(
                Request::post(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, header_value.clone())
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(serde_json::to_vec(&post_body).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let post_status = post_resp.status();
        let post_bytes = axum::body::to_bytes(post_resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let post_json: serde_json::Value = serde_json::from_slice(&post_bytes).unwrap();
        assert_eq!(
            post_status,
            StatusCode::OK,
            "POST retirement on scratch session must succeed (not live_retirement_current_missing): {post_json:?}"
        );
        assert_eq!(post_json["state"], "retired");
        assert_eq!(post_json["session_id"], created.session_id);
        assert!(
            scratch_ctx.current_live_state.read().await.is_none(),
            "scratch context live state must be cleared after retirement"
        );
        assert!(
            state.get_live_session(&created.session_id).is_none(),
            "retired scratch session must be removed from live_sessions"
        );
        assert!(
            state.current_session_id().is_none(),
            "current_session_id must be cleared after retiring the only session"
        );
        let manifest_rel = post_json["archive_manifest_path"].as_str().unwrap();
        assert!(
            store_root.join(manifest_rel).is_file(),
            "retirement archive manifest must be written at {manifest_rel}"
        );

        // 3. Subsequent GET returns empty workspace (null session_id & run_id).
        let after_get = retirement_app(state.clone())
            .oneshot(
                Request::get(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, header_value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(after_get.status(), StatusCode::OK);
        let after_bytes = axum::body::to_bytes(after_get.into_body(), usize::MAX)
            .await
            .unwrap();
        let after_json: serde_json::Value = serde_json::from_slice(&after_bytes).unwrap();
        assert!(after_json["session_id"].is_null());
        assert!(after_json["run_id"].is_null());
    }

    #[tokio::test]
    async fn managed_retirement_releases_session_gpu_reservation_and_handles_release_failure() {
        use axum::body::Body;
        use axum::http::{header::CONTENT_TYPE, Request};
        use fullmag_runner::gpu_inventory::GpuInventoryDevice;
        use fullmag_runner::gpu_reservations::GpuReservationOwnerKind;
        use tower::ServiceExt;

        const GPU_A: &str = "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f";

        let fake_gpu = GpuInventoryDevice {
            uuid: GPU_A.to_string(),
            host_index: 0,
            cuda_ordinal: Some(0),
            name: "Synthetic Retire GPU A".to_string(),
            pci_bus_id: "0000:01:00.0".to_string(),
            compute_capability: "8.6".to_string(),
            compute_capability_major: 8,
            compute_capability_minor: 6,
            memory_total_bytes: 12 * 1024 * 1024 * 1024,
            memory_free_bytes: 11 * 1024 * 1024 * 1024,
            memory_used_bytes: 1024 * 1024 * 1024,
            utilization_gpu_percent: 2.0,
            utilization_memory_percent: 5.0,
            temperature_c: Some(42.0),
            arch_compatible: true,
            arch_compatibility_reason: None,
            policy_allowed: true,
            reservation: None,
        };

        let _env_lock = RETIREMENT_ENV_LOCK.lock().await;
        let tempdir = tempfile::tempdir().expect("tempdir");
        let store_root = tempdir.path().join("submit-store");
        let ledger_root = tempdir.path().join("host-ledger");
        let app_state_root = tempdir.path().join("app-state");
        std::fs::create_dir_all(&app_state_root).unwrap();
        let store = fullmag_session::SessionStore::open(&store_root).unwrap();
        let budget = fullmag_session::FmsResourceBudget {
            cpu_millis: 1000,
            memory_bytes: 1024,
            storage_bytes: 1024,
            gpu_memory_bytes: 0,
        };
        let policy = fullmag_session::host_resource_ledger::HostResourceLedgerPolicy {
            schema_version:
                fullmag_session::host_resource_ledger::HOST_RESOURCE_LEDGER_POLICY_SCHEMA_V1.into(),
            host_id: "host-retire-gpu-test".into(),
            topology_sha256: "c".repeat(64),
            revision: 1,
            owner_epoch: 1,
            total_budget: fullmag_session::FmsResourceBudget {
                cpu_millis: 4000,
                memory_bytes: 8192,
                storage_bytes: 8192,
                gpu_memory_bytes: 0,
            },
            allowed_cpu_ids: std::collections::BTreeSet::new(),
            gpu_vram_bytes_by_uuid: std::collections::BTreeMap::new(),
        };
        let _ledger =
            fullmag_session::host_resource_ledger::HostResourceLedger::initialize_for_application(
                &app_state_root,
                &ledger_root,
                policy.clone(),
            )
            .unwrap();
        let config_path = store.root().join("runtime-services/APPLICATION.json");
        std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        let config = fullmag_session::runtime_service::RuntimeServiceConfig {
            schema_version: "runtime_service_config.v2".into(),
            store_root: store.root().to_owned(),
            target_id: "desktop".into(),
            compute_pool_id: "compute.retire-gpu-test".into(),
            preparation_pool_id: "prep.retire-gpu-test".into(),
            compute_resources: vec![fullmag_session::FmsSchedulerResourceOffer {
                resource_id: "compute.retire-gpu-test".into(),
                kind: fullmag_session::FmsResourceKind::Cpu,
                budget: budget.clone(),
            }],
            preparation_resources: vec![fullmag_session::FmsPreparationResourceOffer {
                resource_id: "prep.retire-gpu-test".into(),
                budget,
            }],
            worker_timeout_seconds: 30,
            preparation_timeout_seconds: 30,
            heartbeat_interval_milliseconds: 1000,
            startup_timeout_seconds: 10,
            drain_timeout_seconds: 30,
            host_execution: Some(
                fullmag_session::runtime_service_host::RuntimeServiceHostExecution {
                    schema_version:
                        fullmag_session::runtime_service_host::RUNTIME_SERVICE_HOST_EXECUTION_SCHEMA_V1
                            .into(),
                    ledger_root,
                    policy,
                    runtime_generation_sha256: None,
                    compute_max_concurrency: 1,
                    preparation_max_concurrency: 1,
                    compute_placements: std::collections::BTreeMap::from([(
                        "compute.retire-gpu-test".into(),
                        fullmag_session::runtime_service_host::RuntimeServiceHostPlacement {
                            cpu_ids: std::collections::BTreeSet::new(),
                            gpu_uuid: None,
                        },
                    )]),
                    preparation_cpu_ids: std::collections::BTreeMap::from([(
                        "prep.retire-gpu-test".into(),
                        std::collections::BTreeSet::new(),
                    )]),
                },
            ),
        };
        std::fs::write(&config_path, serde_json::to_vec_pretty(&config).unwrap()).unwrap();
        struct EnvRestore {
            key: &'static str,
            prev: Option<std::ffi::OsString>,
        }
        impl Drop for EnvRestore {
            fn drop(&mut self) {
                match self.prev.as_ref() {
                    Some(val) => std::env::set_var(self.key, val),
                    None => std::env::remove_var(self.key),
                }
            }
        }
        let _state_root_guard = EnvRestore {
            key: "FULLMAG_STATE_ROOT",
            prev: std::env::var_os("FULLMAG_STATE_ROOT"),
        };
        std::env::set_var("FULLMAG_STATE_ROOT", &app_state_root);
        let ledger_path = tempdir.path().join("gpu-reservations.v1.json");

        let mut state = operator_state();
        {
            let state_mut = Arc::get_mut(&mut state).expect("unique test state");
            state_mut.repo_root = crate::script::repo_root();
            state_mut.submit_store_root = Some(store_root.clone());
            state_mut.current_workspace_root = tempdir.path().join("workspace");
            state_mut.gpu_reservations =
                fullmag_runner::gpu_reservations::GpuReservationRegistry::open(&ledger_path);
        }
        *state.test_gpu_inventory_override.lock().unwrap() = Some(vec![fake_gpu]);

        let v2_app = crate::router_v2::build_v2_app(state.clone());

        // Case 1: Normal managed retirement releases GPU_A immediately so Session 2 can claim it.
        let create_s1 = v2_app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/sessions")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "name": "Retire GPU Session 1",
                            "backend": "fem",
                            "device": "gpu",
                            "precision": "double",
                            "create_new_slot": true
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(create_s1.status(), StatusCode::CREATED);
        let s1_json: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(create_s1.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let s1 = s1_json["session_id"].as_str().unwrap().to_string();

        let reserve_s1 = v2_app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri(format!("/v2/sessions/{s1}/gpu-reservation"))
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "selector": "required",
                            "device_uuids": [GPU_A]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(reserve_s1.status(), StatusCode::OK);
        assert_eq!(
            state
                .gpu_reservations
                .list_active_for_owner(GpuReservationOwnerKind::Session, &s1)
                .unwrap()
                .len(),
            1
        );

        let (header_name, header_value) = operator_header();
        let ctx_s1 = state.get_live_session(&s1).unwrap();
        let get_retire = retirement_app(state.clone())
            .oneshot(
                Request::get(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, header_value.clone())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_retire.status(), StatusCode::OK);
        let get_retire_json: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(get_retire.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let s1_run_id = get_retire_json["run_id"].as_str().unwrap().to_string();
        let s1_scope = get_retire_json["request_scope_epoch"]
            .as_str()
            .unwrap()
            .to_string();

        {
            let mut scene = crate::router_v2::tests::sample_scene_document();
            scene.scene.id = s1.clone();
            let mut guard = ctx_s1.current_live_state.write().await;
            let snap = guard.as_mut().unwrap();
            snap.scene_document = Some(scene);
            snap.session.status = "startup_failed".to_string();
            snap.runtime_status = crate::session::build_runtime_status_view("startup_failed");
            snap.run = None;
            snap.stage_execution = None;
            snap.live_state = None;
        }

        let retire_resp = retirement_app(state.clone())
            .oneshot(
                Request::post(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, header_value.clone())
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "schema": "fullmag.live-workspace-retirement-request.v1",
                            "operation_id": "11111111111111111111111111111111",
                            "session_id": s1,
                            "run_id": s1_run_id,
                            "request_scope_epoch": s1_scope,
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(retire_resp.status(), StatusCode::OK);
        assert!(
            state
                .gpu_reservations
                .list_active_for_owner(GpuReservationOwnerKind::Session, &s1)
                .unwrap()
                .is_empty(),
            "managed retirement MUST immediately release the retired session's GPU reservation"
        );

        // Session 2 can immediately reserve GPU_A!
        let create_s2 = v2_app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/sessions")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "name": "Retire GPU Session 2",
                            "backend": "fem",
                            "device": "gpu",
                            "precision": "double",
                            "create_new_slot": true
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(create_s2.status(), StatusCode::CREATED);
        let s2_json: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(create_s2.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let s2 = s2_json["session_id"].as_str().unwrap().to_string();

        let reserve_s2 = v2_app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri(format!("/v2/sessions/{s2}/gpu-reservation"))
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "selector": "required",
                            "device_uuids": [GPU_A]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            reserve_s2.status(),
            StatusCode::OK,
            "Session 2 must immediately reserve GPU_A freed by managed retirement"
        );

        // Case 2: If release_by_owner fails during managed retirement, durable pending release
        // is persisted outside the retired context so Session 3 reconciles and acquires GPU_A!
        let ctx_s2 = state.get_live_session(&s2).unwrap();
        let get_retire_2 = retirement_app(state.clone())
            .oneshot(
                Request::get(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, header_value.clone())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_retire_2.status(), StatusCode::OK);
        let get_retire_2_json: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(get_retire_2.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let s2_run_id = get_retire_2_json["run_id"].as_str().unwrap().to_string();
        let s2_scope = get_retire_2_json["request_scope_epoch"]
            .as_str()
            .unwrap()
            .to_string();
        {
            let mut scene = crate::router_v2::tests::sample_scene_document();
            scene.scene.id = s2.clone();
            let mut guard = ctx_s2.current_live_state.write().await;
            let snap = guard.as_mut().unwrap();
            snap.scene_document = Some(scene);
            snap.session.status = "startup_failed".to_string();
            snap.runtime_status = crate::session::build_runtime_status_view("startup_failed");
            snap.run = None;
            snap.stage_execution = None;
            snap.live_state = None;
        }

        state.gpu_reservations.fail_next_release_for_test();
        let retire_2_resp = retirement_app(state.clone())
            .oneshot(
                Request::post(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, header_value)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "schema": "fullmag.live-workspace-retirement-request.v1",
                            "operation_id": "22222222222222222222222222222222",
                            "session_id": s2,
                            "run_id": s2_run_id,
                            "request_scope_epoch": s2_scope,
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(retire_2_resp.status(), StatusCode::OK);
        assert!(
            state
                .gpu_reservations
                .has_pending_owner_release(GpuReservationOwnerKind::Session, &s2),
            "failed GPU release during retirement must persist pending release outside retired context"
        );

        let create_s3 = v2_app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/sessions")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "name": "Retire GPU Session 3",
                            "backend": "fem",
                            "device": "gpu",
                            "precision": "double",
                            "create_new_slot": true
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(create_s3.status(), StatusCode::CREATED);
        let s3_json: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(create_s3.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let s3 = s3_json["session_id"].as_str().unwrap().to_string();

        let reserve_s3 = v2_app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri(format!("/v2/sessions/{s3}/gpu-reservation"))
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "selector": "required",
                            "device_uuids": [GPU_A]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            reserve_s3.status(),
            StatusCode::OK,
            "Session 3 must reconcile retired Session 2's pending release and acquire GPU_A immediately"
        );
        assert_eq!(
            state
                .gpu_reservations
                .find_for_owner(GpuReservationOwnerKind::Session, &s3)
                .unwrap()
                .unwrap()
                .gpu_uuid,
            GPU_A
        );
    }

    #[tokio::test]
    async fn live_retirement_double_gpu_failure_refuses_retired_preserves_session_and_post_restart_replay_releases_gpu(
    ) {
        use axum::body::Body;
        use axum::http::{header::CONTENT_TYPE, Request};
        use fullmag_runner::gpu_inventory::GpuInventoryDevice;
        use fullmag_runner::gpu_reservations::{GpuReservationOwnerKind, GpuReservationRegistry};
        use tower::ServiceExt;

        const GPU_A: &str = "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f";

        let fake_gpu = GpuInventoryDevice {
            uuid: GPU_A.to_string(),
            host_index: 0,
            cuda_ordinal: Some(0),
            name: "Synthetic Retire Double-Fail GPU A".to_string(),
            pci_bus_id: "0000:01:00.0".to_string(),
            compute_capability: "8.6".to_string(),
            compute_capability_major: 8,
            compute_capability_minor: 6,
            memory_total_bytes: 12 * 1024 * 1024 * 1024,
            memory_free_bytes: 11 * 1024 * 1024 * 1024,
            memory_used_bytes: 1024 * 1024 * 1024,
            utilization_gpu_percent: 2.0,
            utilization_memory_percent: 5.0,
            temperature_c: Some(42.0),
            arch_compatible: true,
            arch_compatibility_reason: None,
            policy_allowed: true,
            reservation: None,
        };

        let _env_lock = RETIREMENT_ENV_LOCK.lock().await;
        let tempdir = tempfile::tempdir().expect("tempdir");
        let store_root = tempdir.path().join("submit-store");
        let ledger_root = tempdir.path().join("host-ledger");
        let app_state_root = tempdir.path().join("app-state");
        std::fs::create_dir_all(&app_state_root).unwrap();
        let store = fullmag_session::SessionStore::open(&store_root).unwrap();
        let budget = fullmag_session::FmsResourceBudget {
            cpu_millis: 1000,
            memory_bytes: 1024,
            storage_bytes: 1024,
            gpu_memory_bytes: 0,
        };
        let policy = fullmag_session::host_resource_ledger::HostResourceLedgerPolicy {
            schema_version:
                fullmag_session::host_resource_ledger::HOST_RESOURCE_LEDGER_POLICY_SCHEMA_V1.into(),
            host_id: "host-retire-double-fail-test".into(),
            topology_sha256: "d".repeat(64),
            revision: 1,
            owner_epoch: 1,
            total_budget: fullmag_session::FmsResourceBudget {
                cpu_millis: 4000,
                memory_bytes: 8192,
                storage_bytes: 8192,
                gpu_memory_bytes: 0,
            },
            allowed_cpu_ids: std::collections::BTreeSet::new(),
            gpu_vram_bytes_by_uuid: std::collections::BTreeMap::new(),
        };
        let _ledger =
            fullmag_session::host_resource_ledger::HostResourceLedger::initialize_for_application(
                &app_state_root,
                &ledger_root,
                policy.clone(),
            )
            .unwrap();
        let config_path = store.root().join("runtime-services/APPLICATION.json");
        std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        let config = fullmag_session::runtime_service::RuntimeServiceConfig {
            schema_version: "runtime_service_config.v2".into(),
            store_root: store.root().to_owned(),
            target_id: "desktop".into(),
            compute_pool_id: "compute.retire-double-fail".into(),
            preparation_pool_id: "prep.retire-double-fail".into(),
            compute_resources: vec![fullmag_session::FmsSchedulerResourceOffer {
                resource_id: "compute.retire-double-fail".into(),
                kind: fullmag_session::FmsResourceKind::Cpu,
                budget: budget.clone(),
            }],
            preparation_resources: vec![fullmag_session::FmsPreparationResourceOffer {
                resource_id: "prep.retire-double-fail".into(),
                budget,
            }],
            worker_timeout_seconds: 30,
            preparation_timeout_seconds: 30,
            heartbeat_interval_milliseconds: 1000,
            startup_timeout_seconds: 10,
            drain_timeout_seconds: 30,
            host_execution: Some(
                fullmag_session::runtime_service_host::RuntimeServiceHostExecution {
                    schema_version:
                        fullmag_session::runtime_service_host::RUNTIME_SERVICE_HOST_EXECUTION_SCHEMA_V1
                            .into(),
                    ledger_root,
                    policy,
                    runtime_generation_sha256: None,
                    compute_max_concurrency: 1,
                    preparation_max_concurrency: 1,
                    compute_placements: std::collections::BTreeMap::from([(
                        "compute.retire-double-fail".into(),
                        fullmag_session::runtime_service_host::RuntimeServiceHostPlacement {
                            cpu_ids: std::collections::BTreeSet::new(),
                            gpu_uuid: None,
                        },
                    )]),
                    preparation_cpu_ids: std::collections::BTreeMap::from([(
                        "prep.retire-double-fail".into(),
                        std::collections::BTreeSet::new(),
                    )]),
                },
            ),
        };
        std::fs::write(&config_path, serde_json::to_vec_pretty(&config).unwrap()).unwrap();
        struct EnvRestore {
            key: &'static str,
            prev: Option<std::ffi::OsString>,
        }
        impl Drop for EnvRestore {
            fn drop(&mut self) {
                match self.prev.as_ref() {
                    Some(val) => std::env::set_var(self.key, val),
                    None => std::env::remove_var(self.key),
                }
            }
        }
        let _state_root_guard = EnvRestore {
            key: "FULLMAG_STATE_ROOT",
            prev: std::env::var_os("FULLMAG_STATE_ROOT"),
        };
        std::env::set_var("FULLMAG_STATE_ROOT", &app_state_root);
        let ledger_path = tempdir.path().join("gpu-reservations.v1.json");

        let mut state = operator_state();
        {
            let state_mut = Arc::get_mut(&mut state).expect("unique test state");
            state_mut.repo_root = crate::script::repo_root();
            state_mut.submit_store_root = Some(store_root.clone());
            state_mut.current_workspace_root = tempdir.path().join("workspace");
            state_mut.gpu_reservations = GpuReservationRegistry::open(&ledger_path);
        }
        *state.test_gpu_inventory_override.lock().unwrap() = Some(vec![fake_gpu.clone()]);

        let v2_app = crate::router_v2::build_v2_app(state.clone());
        let create_s1 = v2_app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/sessions")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "name": "Double-Fail GPU Session",
                            "backend": "fem",
                            "device": "gpu",
                            "precision": "double",
                            "gpu_selection": {
                                "selector": "required",
                                "device_uuids": [GPU_A],
                                "allocation_mode": "session_reserved"
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(create_s1.status(), StatusCode::CREATED);
        let s1_json: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(create_s1.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let s1 = s1_json["session_id"].as_str().unwrap().to_string();

        let (header_name, header_value) = operator_header();
        let ctx_s1 = state.get_live_session(&s1).unwrap();
        {
            let mut scene = crate::router_v2::tests::sample_scene_document();
            scene.scene.id = s1.clone();
            let mut guard = ctx_s1.current_live_state.write().await;
            let snap = guard.as_mut().unwrap();
            snap.scene_document = Some(scene);
            snap.session.status = "startup_failed".to_string();
            snap.runtime_status = crate::session::build_runtime_status_view("startup_failed");
            snap.run = None;
            snap.stage_execution = None;
            snap.live_state = None;
        }
        let get_ctx_resp = retirement_app(state.clone())
            .oneshot(
                Request::get(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_ctx_resp.status(), StatusCode::OK);
        let ctx_json: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(get_ctx_resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let s1_run_id = ctx_json["run_id"].as_str().unwrap().to_string();
        let s1_scope = ctx_json["request_scope_epoch"]
            .as_str()
            .unwrap()
            .to_string();

        let operation_id = "33333333333333333333333333333333";
        // Inject DOUBLE failure: BOTH immediate GPU release AND ledger pending-write fail!
        state.gpu_reservations.fail_next_release_for_test();
        state.gpu_reservations.fail_next_pending_write_for_test();
        let failed_retire = retirement_app(state.clone())
            .oneshot(
                Request::post(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "schema": "fullmag.live-workspace-retirement-request.v1",
                            "operation_id": operation_id,
                            "session_id": s1,
                            "run_id": s1_run_id,
                            "request_scope_epoch": s1_scope,
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            failed_retire.status(),
            StatusCode::INTERNAL_SERVER_ERROR,
            "double GPU release failure must NEVER return 200 retired/replayed"
        );
        // Live session pointer MUST remain intact (not cleared while GPU release is not durable).
        assert!(
            state.get_live_session(&s1).is_some(),
            "live session must remain preserved after FailedNotDurable retirement failure"
        );
        assert!(
            ctx_s1.current_live_state.read().await.is_some(),
            "current_live_state must remain intact after FailedNotDurable retirement failure"
        );
        let sidecar_path = store_root
            .join("retirements")
            .join(format!(".{operation_id}.pending-gpu-release.v1.json"));
        assert!(
            sidecar_path.is_file(),
            "durable retirement pending-gpu-release sidecar must exist at {}",
            sidecar_path.display()
        );
        // Independent reopened registry handle confirms GPU_A is STILL held on disk with NO pending marker in ledger!
        let disk_check = GpuReservationRegistry::open(&ledger_path);
        assert_eq!(
            disk_check
                .list_active_for_owner(GpuReservationOwnerKind::Session, &s1)
                .unwrap()
                .len(),
            1
        );
        assert!(
            !disk_check.has_pending_owner_release(GpuReservationOwnerKind::Session, &s1),
            "double failure prevented writing pending marker to shared ledger"
        );

        // Simulate FULL process restart: brand-new AppState (empty workspace, new
        // request_scope_instance_id, brand-new GpuReservationRegistry::open(&ledger_path)
        // with empty RAM pending queue!).
        let manifest_bytes = std::fs::read(
            store_root
                .join("retirements")
                .join(operation_id)
                .join("project/retirement-manifest.json"),
        )
        .expect("immutable retirement manifest must be published");
        let proof_sha256 = fullmag_session::hex_sha256(&manifest_bytes);

        let mut restarted_state = operator_state();
        {
            let state_mut = Arc::get_mut(&mut restarted_state).expect("unique restarted state");
            state_mut.repo_root = crate::script::repo_root();
            state_mut.submit_store_root = Some(store_root.clone());
            state_mut.current_workspace_root = tempdir.path().join("workspace");
            state_mut.request_scope_instance_id = "restarted-api-instance".to_string();
            state_mut.gpu_reservations = GpuReservationRegistry::open(&ledger_path);
        }
        *restarted_state.test_gpu_inventory_override.lock().unwrap() = Some(vec![fake_gpu]);
        let restarted_ctx_resp = retirement_app(restarted_state.clone())
            .oneshot(
                Request::get(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(restarted_ctx_resp.status(), StatusCode::OK);
        let restarted_ctx_json: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(restarted_ctx_resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let restarted_scope = restarted_ctx_json["request_scope_epoch"]
            .as_str()
            .unwrap()
            .to_string();

        // While double failure persists on restart, empty-workspace replay MUST STILL refuse 200!
        restarted_state.gpu_reservations.fail_next_release_for_test();
        restarted_state
            .gpu_reservations
            .fail_next_pending_write_for_test();
        let replay_still_failing = retirement_app(restarted_state.clone())
            .oneshot(
                Request::post(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "schema": "fullmag.live-workspace-retirement-request.v1",
                            "operation_id": operation_id,
                            "session_id": s1,
                            "run_id": s1_run_id,
                            "request_scope_epoch": restarted_scope,
                            "predecessor": {
                                "request_scope_epoch": s1_scope,
                                "proof_sha256": proof_sha256,
                            }
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            replay_still_failing.status(),
            StatusCode::INTERNAL_SERVER_ERROR,
            "replay must refuse `replayed` while GPU release still fails"
        );
        assert!(sidecar_path.is_file());

        // Now storage recovers -> retry retirement replay on restarted AppState!
        let replay_ok = retirement_app(restarted_state.clone())
            .oneshot(
                Request::post(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "schema": "fullmag.live-workspace-retirement-request.v1",
                            "operation_id": operation_id,
                            "session_id": s1,
                            "run_id": s1_run_id,
                            "request_scope_epoch": restarted_scope,
                            "predecessor": {
                                "request_scope_epoch": s1_scope,
                                "proof_sha256": proof_sha256,
                            }
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(replay_ok.status(), StatusCode::OK);
        let replay_json: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(replay_ok.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(replay_json["state"], "replayed");
        assert!(
            !sidecar_path.exists(),
            "pending-gpu-release sidecar must be removed after confirmed release"
        );
        assert!(
            restarted_state.gpu_reservations.list_active().unwrap().is_empty(),
            "post-restart retirement replay must release the exact retired GPU lease"
        );

        // Immediately reserve GPU_A for a new session on the restarted API instance!
        let restarted_v2 = crate::router_v2::build_v2_app(restarted_state.clone());
        let create_new = restarted_v2
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/sessions")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "name": "Post-Restart New GPU Session",
                            "backend": "fem",
                            "device": "gpu",
                            "precision": "double",
                            "gpu_selection": {
                                "selector": "required",
                                "device_uuids": [GPU_A],
                                "allocation_mode": "session_reserved"
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(create_new.status(), StatusCode::CREATED);
        let new_json: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(create_new.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let new_sid = new_json["session_id"].as_str().unwrap();
        assert_eq!(
            restarted_state
                .gpu_reservations
                .find_for_owner(GpuReservationOwnerKind::Session, new_sid)
                .unwrap()
                .unwrap()
                .gpu_uuid,
            GPU_A
        );
    }

    #[tokio::test]
    async fn live_retirement_missing_sidecar_post_archive_replay_releases_retired_scope_and_spares_new_instance_lease(
    ) {
        use axum::body::Body;
        use axum::http::{header::CONTENT_TYPE, Request};
        use fullmag_runner::gpu_inventory::GpuInventoryDevice;
        use fullmag_runner::gpu_reservations::{
            GpuReservationOwnerKind, GpuReservationRegistry, GpuReservationRequest,
        };
        use tower::ServiceExt;

        const GPU_A: &str = "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f";
        const GPU_B: &str = "GPU-29800bbf-865d-2464-c143-8caef386f74a";

        let fake_gpu = |uuid: &str, ordinal: u32, name: &str| GpuInventoryDevice {
            uuid: uuid.to_string(),
            host_index: ordinal,
            cuda_ordinal: Some(ordinal),
            name: name.to_string(),
            pci_bus_id: format!("0000:0{}:00.0", ordinal + 1),
            compute_capability: "8.6".to_string(),
            compute_capability_major: 8,
            compute_capability_minor: 6,
            memory_total_bytes: 12 * 1024 * 1024 * 1024,
            memory_free_bytes: 11 * 1024 * 1024 * 1024,
            memory_used_bytes: 1024 * 1024 * 1024,
            utilization_gpu_percent: 2.0,
            utilization_memory_percent: 5.0,
            temperature_c: Some(42.0),
            arch_compatible: true,
            arch_compatibility_reason: None,
            policy_allowed: true,
            reservation: None,
        };

        let _env_lock = RETIREMENT_ENV_LOCK.lock().await;
        let tempdir = tempfile::tempdir().expect("tempdir");
        let store_root = tempdir.path().join("submit-store");
        let ledger_root = tempdir.path().join("host-ledger");
        let app_state_root = tempdir.path().join("app-state");
        std::fs::create_dir_all(&app_state_root).unwrap();
        let store = fullmag_session::SessionStore::open(&store_root).unwrap();
        let budget = fullmag_session::FmsResourceBudget {
            cpu_millis: 1000,
            memory_bytes: 1024,
            storage_bytes: 1024,
            gpu_memory_bytes: 0,
        };
        let policy = fullmag_session::host_resource_ledger::HostResourceLedgerPolicy {
            schema_version:
                fullmag_session::host_resource_ledger::HOST_RESOURCE_LEDGER_POLICY_SCHEMA_V1.into(),
            host_id: "host-retire-missing-sidecar".into(),
            topology_sha256: "e".repeat(64),
            revision: 1,
            owner_epoch: 1,
            total_budget: fullmag_session::FmsResourceBudget {
                cpu_millis: 4000,
                memory_bytes: 8192,
                storage_bytes: 8192,
                gpu_memory_bytes: 0,
            },
            allowed_cpu_ids: std::collections::BTreeSet::new(),
            gpu_vram_bytes_by_uuid: std::collections::BTreeMap::new(),
        };
        let _ledger =
            fullmag_session::host_resource_ledger::HostResourceLedger::initialize_for_application(
                &app_state_root,
                &ledger_root,
                policy.clone(),
            )
            .unwrap();
        let config_path = store.root().join("runtime-services/APPLICATION.json");
        std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        let config = fullmag_session::runtime_service::RuntimeServiceConfig {
            schema_version: "runtime_service_config.v2".into(),
            store_root: store.root().to_owned(),
            target_id: "desktop".into(),
            compute_pool_id: "compute.retire-missing-sidecar".into(),
            preparation_pool_id: "prep.retire-missing-sidecar".into(),
            compute_resources: vec![fullmag_session::FmsSchedulerResourceOffer {
                resource_id: "compute.retire-missing-sidecar".into(),
                kind: fullmag_session::FmsResourceKind::Cpu,
                budget: budget.clone(),
            }],
            preparation_resources: vec![fullmag_session::FmsPreparationResourceOffer {
                resource_id: "prep.retire-missing-sidecar".into(),
                budget,
            }],
            worker_timeout_seconds: 30,
            preparation_timeout_seconds: 30,
            heartbeat_interval_milliseconds: 1000,
            startup_timeout_seconds: 10,
            drain_timeout_seconds: 30,
            host_execution: Some(
                fullmag_session::runtime_service_host::RuntimeServiceHostExecution {
                    schema_version:
                        fullmag_session::runtime_service_host::RUNTIME_SERVICE_HOST_EXECUTION_SCHEMA_V1
                            .into(),
                    ledger_root,
                    policy,
                    runtime_generation_sha256: None,
                    compute_max_concurrency: 1,
                    preparation_max_concurrency: 1,
                    compute_placements: std::collections::BTreeMap::from([(
                        "compute.retire-missing-sidecar".into(),
                        fullmag_session::runtime_service_host::RuntimeServiceHostPlacement {
                            cpu_ids: std::collections::BTreeSet::new(),
                            gpu_uuid: None,
                        },
                    )]),
                    preparation_cpu_ids: std::collections::BTreeMap::from([(
                        "prep.retire-missing-sidecar".into(),
                        std::collections::BTreeSet::new(),
                    )]),
                },
            ),
        };
        std::fs::write(&config_path, serde_json::to_vec_pretty(&config).unwrap()).unwrap();
        struct EnvRestore {
            key: &'static str,
            prev: Option<std::ffi::OsString>,
        }
        impl Drop for EnvRestore {
            fn drop(&mut self) {
                match self.prev.as_ref() {
                    Some(val) => std::env::set_var(self.key, val),
                    None => std::env::remove_var(self.key),
                }
            }
        }
        let _state_root_guard = EnvRestore {
            key: "FULLMAG_STATE_ROOT",
            prev: std::env::var_os("FULLMAG_STATE_ROOT"),
        };
        std::env::set_var("FULLMAG_STATE_ROOT", &app_state_root);
        let ledger_path = tempdir.path().join("gpu-reservations.v1.json");

        let mut state = operator_state();
        {
            let state_mut = Arc::get_mut(&mut state).expect("unique test state");
            state_mut.repo_root = crate::script::repo_root();
            state_mut.submit_store_root = Some(store_root.clone());
            state_mut.current_workspace_root = tempdir.path().join("workspace");
            state_mut.gpu_reservations = GpuReservationRegistry::open(&ledger_path);
        }
        *state.test_gpu_inventory_override.lock().unwrap() = Some(vec![
            fake_gpu(GPU_A, 0, "RTX A"),
            fake_gpu(GPU_B, 1, "RTX B"),
        ]);

        let v2_app = crate::router_v2::build_v2_app(state.clone());
        let create_s1 = v2_app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/sessions")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "name": "Missing-Sidecar GPU Session",
                            "backend": "fem",
                            "device": "gpu",
                            "precision": "double",
                            "gpu_selection": {
                                "selector": "required",
                                "device_uuids": [GPU_A],
                                "allocation_mode": "session_reserved"
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(create_s1.status(), StatusCode::CREATED);
        let s1_json: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(create_s1.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let s1 = s1_json["session_id"].as_str().unwrap().to_string();

        let (header_name, header_value) = operator_header();
        let ctx_s1 = state.get_live_session(&s1).unwrap();
        {
            let mut scene = crate::router_v2::tests::sample_scene_document();
            scene.scene.id = s1.clone();
            let mut guard = ctx_s1.current_live_state.write().await;
            let snap = guard.as_mut().unwrap();
            snap.scene_document = Some(scene);
            snap.session.status = "startup_failed".to_string();
            snap.runtime_status = crate::session::build_runtime_status_view("startup_failed");
            snap.run = None;
            snap.stage_execution = None;
            snap.live_state = None;
        }
        let get_ctx_resp = retirement_app(state.clone())
            .oneshot(
                Request::get(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_ctx_resp.status(), StatusCode::OK);
        let ctx_json: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(get_ctx_resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let s1_run_id = ctx_json["run_id"].as_str().unwrap().to_string();
        let s1_scope = ctx_json["request_scope_epoch"]
            .as_str()
            .unwrap()
            .to_string();

        let operation_id = "44444444444444444444444444444444";
        state.gpu_reservations.fail_next_release_for_test();
        state.gpu_reservations.fail_next_pending_write_for_test();
        let failed_retire = retirement_app(state.clone())
            .oneshot(
                Request::post(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "schema": "fullmag.live-workspace-retirement-request.v1",
                            "operation_id": operation_id,
                            "session_id": s1,
                            "run_id": s1_run_id,
                            "request_scope_epoch": s1_scope,
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(failed_retire.status(), StatusCode::INTERNAL_SERVER_ERROR);

        // Delete the sidecar file to simulate a hard crash strictly between
        // `publish_archive` and `write_pending_gpu_release` (or sidecar write failure)!
        let sidecar_path = store_root
            .join("retirements")
            .join(format!(".{operation_id}.pending-gpu-release.v1.json"));
        std::fs::remove_file(&sidecar_path).expect("remove sidecar to simulate post-archive crash");
        assert!(!sidecar_path.exists());

        let manifest_bytes = std::fs::read(
            store_root
                .join("retirements")
                .join(operation_id)
                .join("project/retirement-manifest.json"),
        )
        .expect("immutable retirement manifest must exist");
        let proof_sha256 = fullmag_session::hex_sha256(&manifest_bytes);

        // Restarted API instance acquires a NEW lease on GPU_B for the EXACT SAME `session_id` (`s1`)!
        let mut restarted_state = operator_state();
        {
            let state_mut = Arc::get_mut(&mut restarted_state).expect("unique restarted state");
            state_mut.repo_root = crate::script::repo_root();
            state_mut.submit_store_root = Some(store_root.clone());
            state_mut.current_workspace_root = tempdir.path().join("workspace");
            state_mut.request_scope_instance_id = "restarted-api-instance".to_string();
            state_mut.gpu_reservations = GpuReservationRegistry::open(&ledger_path);
        }
        *restarted_state.test_gpu_inventory_override.lock().unwrap() = Some(vec![
            fake_gpu(GPU_A, 0, "RTX A"),
            fake_gpu(GPU_B, 1, "RTX B"),
        ]);
        let new_instance_lease = restarted_state
            .gpu_reservations
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_B.to_string(),
                gpu_name: "RTX B".to_string(),
                gpu_ordinal_hint: Some(1),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: s1.clone(),
                owner_label: "New Instance Same Session ID".to_string(),
                api_instance_id: Some("restarted-api-instance".to_string()),
                owner_generation: Some("restarted-api-instance:9".to_string()),
                ttl_ms: Some(120_000),
                replace_owner_reservations: false,
            })
            .unwrap();
        assert_eq!(
            restarted_state
                .gpu_reservations
                .list_active_for_owner(GpuReservationOwnerKind::Session, &s1)
                .unwrap()
                .len(),
            2,
            "both retired GPU_A lease and new-instance GPU_B lease exist before replay"
        );

        let restarted_ctx_resp = retirement_app(restarted_state.clone())
            .oneshot(
                Request::get(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let restarted_ctx_json: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(restarted_ctx_resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let restarted_scope = restarted_ctx_json["request_scope_epoch"]
            .as_str()
            .unwrap()
            .to_string();

        // Missing-sidecar replay MUST release the retired `s1_scope` GPU_A lease
        // while STRICTLY SPARING the new-instance GPU_B lease for the same `session_id`!
        let replay_ok = retirement_app(restarted_state.clone())
            .oneshot(
                Request::post(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "schema": "fullmag.live-workspace-retirement-request.v1",
                            "operation_id": operation_id,
                            "session_id": s1,
                            "run_id": s1_run_id,
                            "request_scope_epoch": restarted_scope,
                            "predecessor": {
                                "request_scope_epoch": s1_scope,
                                "proof_sha256": proof_sha256,
                            }
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(replay_ok.status(), StatusCode::OK);
        let replay_json: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(replay_ok.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(replay_json["state"], "replayed");

        let remaining = restarted_state
            .gpu_reservations
            .list_active_for_owner(GpuReservationOwnerKind::Session, &s1)
            .unwrap();
        assert_eq!(
            remaining,
            vec![new_instance_lease],
            "missing-sidecar replay must release retired GPU_A lease under proof.request_scope_epoch while sparing new-instance GPU_B lease"
        );
    }

    #[tokio::test]
    async fn live_retirement_final_validation_failure_preserves_gpu_and_mutability_and_committed_gpu_failure_fences_until_same_op_retry(
    ) {
        use axum::http::header::CONTENT_TYPE;
        use fullmag_runner::gpu_inventory::GpuInventoryDevice;
        use fullmag_runner::gpu_reservations::{GpuReservationOwnerKind, GpuReservationRegistry};

        const GPU_A: &str = "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f";
        let fake_gpu = GpuInventoryDevice {
            uuid: GPU_A.to_string(),
            host_index: 0,
            cuda_ordinal: Some(0),
            name: "RTX A".to_string(),
            pci_bus_id: "0000:01:00.0".to_string(),
            compute_capability: "8.6".to_string(),
            compute_capability_major: 8,
            compute_capability_minor: 6,
            memory_total_bytes: 12 * 1024 * 1024 * 1024,
            memory_free_bytes: 11 * 1024 * 1024 * 1024,
            memory_used_bytes: 1024 * 1024 * 1024,
            utilization_gpu_percent: 1.0,
            utilization_memory_percent: 5.0,
            temperature_c: Some(40.0),
            arch_compatible: true,
            arch_compatibility_reason: None,
            policy_allowed: true,
            reservation: None,
        };

        let _env_lock = RETIREMENT_ENV_LOCK.lock().await;
        let tempdir = tempfile::tempdir().unwrap();
        let store_root = tempdir.path().join("store");
        let app_state_root = tempdir.path().join("app-state");
        std::fs::create_dir_all(&app_state_root).unwrap();
        let ledger_root = tempdir.path().join("host-ledger");
        let store = fullmag_session::SessionStore::open(&store_root).unwrap();
        let budget = fullmag_session::FmsResourceBudget {
            cpu_millis: 1000,
            memory_bytes: 1024,
            storage_bytes: 1024,
            gpu_memory_bytes: 0,
        };
        let policy = fullmag_session::host_resource_ledger::HostResourceLedgerPolicy {
            schema_version:
                fullmag_session::host_resource_ledger::HOST_RESOURCE_LEDGER_POLICY_SCHEMA_V1.into(),
            host_id: "host-retire-p1-7-test".into(),
            topology_sha256: "e".repeat(64),
            revision: 1,
            owner_epoch: 1,
            total_budget: fullmag_session::FmsResourceBudget {
                cpu_millis: 4000,
                memory_bytes: 8192,
                storage_bytes: 8192,
                gpu_memory_bytes: 0,
            },
            allowed_cpu_ids: std::collections::BTreeSet::new(),
            gpu_vram_bytes_by_uuid: std::collections::BTreeMap::new(),
        };
        let _ledger =
            fullmag_session::host_resource_ledger::HostResourceLedger::initialize_for_application(
                &app_state_root,
                &ledger_root,
                policy.clone(),
            )
            .unwrap();
        let config_path = store.root().join("runtime-services/APPLICATION.json");
        std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        let config = fullmag_session::runtime_service::RuntimeServiceConfig {
            schema_version: "runtime_service_config.v2".into(),
            store_root: store.root().to_owned(),
            target_id: "desktop".into(),
            compute_pool_id: "compute.retire-p1-7".into(),
            preparation_pool_id: "prep.retire-p1-7".into(),
            compute_resources: vec![fullmag_session::FmsSchedulerResourceOffer {
                resource_id: "compute.retire-p1-7".into(),
                kind: fullmag_session::FmsResourceKind::Cpu,
                budget: budget.clone(),
            }],
            preparation_resources: vec![fullmag_session::FmsPreparationResourceOffer {
                resource_id: "prep.retire-p1-7".into(),
                budget,
            }],
            worker_timeout_seconds: 30,
            preparation_timeout_seconds: 30,
            heartbeat_interval_milliseconds: 1000,
            startup_timeout_seconds: 10,
            drain_timeout_seconds: 30,
            host_execution: Some(
                fullmag_session::runtime_service_host::RuntimeServiceHostExecution {
                    schema_version:
                        fullmag_session::runtime_service_host::RUNTIME_SERVICE_HOST_EXECUTION_SCHEMA_V1
                            .into(),
                    ledger_root,
                    policy,
                    runtime_generation_sha256: None,
                    compute_max_concurrency: 1,
                    preparation_max_concurrency: 1,
                    compute_placements: std::collections::BTreeMap::from([(
                        "compute.retire-p1-7".into(),
                        fullmag_session::runtime_service_host::RuntimeServiceHostPlacement {
                            cpu_ids: std::collections::BTreeSet::new(),
                            gpu_uuid: None,
                        },
                    )]),
                    preparation_cpu_ids: std::collections::BTreeMap::from([(
                        "prep.retire-p1-7".into(),
                        std::collections::BTreeSet::new(),
                    )]),
                },
            ),
        };
        std::fs::write(&config_path, serde_json::to_vec_pretty(&config).unwrap()).unwrap();

        struct EnvRestore {
            key: &'static str,
            prev: Option<std::ffi::OsString>,
        }
        impl Drop for EnvRestore {
            fn drop(&mut self) {
                match self.prev.as_ref() {
                    Some(val) => std::env::set_var(self.key, val),
                    None => std::env::remove_var(self.key),
                }
            }
        }
        let _state_root_guard = EnvRestore {
            key: "FULLMAG_STATE_ROOT",
            prev: std::env::var_os("FULLMAG_STATE_ROOT"),
        };
        std::env::set_var("FULLMAG_STATE_ROOT", &app_state_root);

        let ledger_path = tempdir.path().join("gpu-reservations.v1.json");
        let mut state = operator_state();
        {
            let state_mut = Arc::get_mut(&mut state).expect("unique test state");
            state_mut.repo_root = crate::script::repo_root();
            state_mut.submit_store_root = Some(store_root.clone());
            state_mut.current_workspace_root = tempdir.path().join("workspace");
            state_mut.gpu_reservations = GpuReservationRegistry::open(&ledger_path);
        }
        *state.test_gpu_inventory_override.lock().unwrap() = Some(vec![fake_gpu]);

        // Mount v2 app BEHIND `mutation_admission_middleware` (just like production!)
        // so HTTP mutations actually exercise `DevelopmentAdmission::admit()`!
        let admitted_v2_app = crate::router_v2::build_v2_app(state.clone()).layer(
            axum::middleware::from_fn_with_state(
                state.clone(),
                crate::router_v2::middleware::development_admission::mutation_admission_middleware,
            ),
        );

        let create_s1 = admitted_v2_app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/sessions")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "name": "P1-7 Retirement Ordering Session",
                            "backend": "fem",
                            "device": "gpu",
                            "precision": "double",
                            "gpu_selection": {
                                "selector": "required",
                                "device_uuids": [GPU_A],
                                "allocation_mode": "session_reserved"
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(create_s1.status(), StatusCode::CREATED);
        let s1_json: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(create_s1.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let s1 = s1_json["session_id"].as_str().unwrap().to_string();

        let (header_name, header_value) = operator_header();
        let ctx_s1 = state.get_live_session(&s1).unwrap();
        let material_id = {
            let mut scene = crate::router_v2::tests::sample_scene_document();
            scene.scene.id = s1.clone();
            let mat_id = scene.materials[0].id.clone();
            let mut guard = ctx_s1.current_live_state.write().await;
            let snap = guard.as_mut().unwrap();
            snap.scene_document = Some(scene);
            snap.session.status = "startup_failed".to_string();
            snap.runtime_status = crate::session::build_runtime_status_view("startup_failed");
            snap.run = None;
            snap.stage_execution = None;
            snap.live_state = None;
            mat_id
        };
        let initial_gpu_lease = state
            .gpu_reservations
            .list_active_for_owner(GpuReservationOwnerKind::Session, &s1)
            .unwrap()[0]
            .clone();

        let get_ctx_resp = retirement_app(state.clone())
            .oneshot(
                Request::get(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_ctx_resp.status(), StatusCode::OK);
        let ctx_json: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(get_ctx_resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let s1_run_id = ctx_json["run_id"].as_str().unwrap().to_string();
        let s1_scope = ctx_json["request_scope_epoch"]
            .as_str()
            .unwrap()
            .to_string();

        // ── Phase A: Inject final validation failure AFTER archive publication! ──
        // MUST return 409, keep session active, STILL accept HTTP mutations, AND
        // keep the exact GPU lease untouched in the shared ledger!
        state
            .fail_next_retirement_final_validation_for_test
            .store(true, std::sync::atomic::Ordering::Release);
        let op_a = "55555555555555555555555555555555";
        let failed_validation = retirement_app(state.clone())
            .oneshot(
                Request::post(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "schema": "fullmag.live-workspace-retirement-request.v1",
                            "operation_id": op_a,
                            "session_id": s1,
                            "run_id": s1_run_id,
                            "request_scope_epoch": s1_scope,
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            failed_validation.status(),
            StatusCode::CONFLICT,
            "final validation failure after publication must return 409"
        );
        // 1. Session stays active!
        assert!(state.get_live_session(&s1).is_some());
        assert!(ctx_s1.current_live_state.read().await.is_some());
        // 2. GPU lease stays 100% intact (neither released nor marked pending)!
        let ledger_after_val_fail = GpuReservationRegistry::open(&ledger_path);
        assert_eq!(
            ledger_after_val_fail
                .list_active_for_owner(GpuReservationOwnerKind::Session, &s1)
                .unwrap(),
            vec![initial_gpu_lease.clone()],
            "final validation failure MUST NOT release or disturb the active GPU lease"
        );
        assert!(
            !ledger_after_val_fail
                .has_pending_owner_release(GpuReservationOwnerKind::Session, &s1),
            "final validation failure MUST NOT queue a pending GPU release"
        );
        // 3. Session STILL accepts normal HTTP mutations through `mutation_admission_middleware`!
        let mutate_after_val_fail = admitted_v2_app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri(format!("/v2/sessions/{s1}/model/materials/{material_id}"))
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({ "properties": { "Ms": 880000.0 } }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            mutate_after_val_fail.status(),
            StatusCode::OK,
            "session must remain fully mutable after a pre-commit 409 retirement validation failure"
        );

        // ── Phase B: After final validation passes & retirement decision commits,
        //    a GPU release failure MUST keep workspace mutations fenced (409) and
        //    block OTHER operation_ids while allowing retry of the SAME operation_id
        //    to finish GPU release + workspace clear and then reopen mutations! ──
        let op_b = "66666666666666666666666666666666";
        let op_other = "77777777777777777777777777777777";
        state.gpu_reservations.fail_next_release_for_test();
        state.gpu_reservations.fail_next_pending_write_for_test();
        let committed_but_gpu_failed = retirement_app(state.clone())
            .oneshot(
                Request::post(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "schema": "fullmag.live-workspace-retirement-request.v1",
                            "operation_id": op_b,
                            "session_id": s1,
                            "run_id": s1_run_id,
                            "request_scope_epoch": s1_scope,
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            committed_but_gpu_failed.status(),
            StatusCode::INTERNAL_SERVER_ERROR,
            "post-commit GPU double failure must return 500"
        );

        // Normal HTTP mutation MUST be fenced with 409 development_restart_in_progress!
        let fenced_mutation = admitted_v2_app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri(format!("/v2/sessions/{s1}/model/materials/{material_id}"))
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({ "properties": { "Ms": 890000.0 } }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            fenced_mutation.status(),
            StatusCode::CONFLICT,
            "workspace mutations MUST remain fenced after durable retirement commitment"
        );
        let fenced_json: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(fenced_mutation.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            fenced_json["code"].as_str(),
            Some("development_restart_in_progress")
        );

        // A DIFFERENT retirement operation_id MUST also be rejected while op_b is pending!
        let other_op_resp = retirement_app(state.clone())
            .oneshot(
                Request::post(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "schema": "fullmag.live-workspace-retirement-request.v1",
                            "operation_id": op_other,
                            "session_id": s1,
                            "run_id": s1_run_id,
                            "request_scope_epoch": s1_scope,
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            other_op_resp.status(),
            StatusCode::CONFLICT,
            "different retirement operation_id must be rejected while committed op_b is finishing"
        );

        // Now storage recovers -> retry EXACT SAME `op_b`!
        let retry_op_b = retirement_app(state.clone())
            .oneshot(
                Request::post(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "schema": "fullmag.live-workspace-retirement-request.v1",
                            "operation_id": op_b,
                            "session_id": s1,
                            "run_id": s1_run_id,
                            "request_scope_epoch": s1_scope,
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            retry_op_b.status(),
            StatusCode::OK,
            "retrying exact committed op_b must resume, release GPU, clear workspace, and succeed"
        );
        let retry_json: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(retry_op_b.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(retry_json["state"], "replayed");
        assert!(state.get_live_session(&s1).is_none());
        assert!(state.gpu_reservations.list_active().unwrap().is_empty());

        // Normal HTTP mutations MUST immediately reopen after confirmed completion!
        let create_after_retire = admitted_v2_app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/sessions")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "name": "Fresh Session After Confirmed Retirement",
                            "backend": "fem",
                            "device": "gpu",
                            "precision": "double",
                            "gpu_selection": {
                                "selector": "required",
                                "device_uuids": [GPU_A],
                                "allocation_mode": "session_reserved"
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            create_after_retire.status(),
            StatusCode::CREATED,
            "workspace mutations must reopen and GPU_A must be free after op_b completes"
        );
    }

    #[tokio::test]
    async fn pending_retirement_fence_survives_api_restart_and_reopens_after_committed_op_completes() {
        use fullmag_runner::gpu_inventory::GpuInventoryDevice;
        use fullmag_runner::gpu_reservations::GpuReservationRegistry;

        let _env_lock = RETIREMENT_ENV_LOCK.lock().await;
        const GPU_A: &str = "GPU-aaaaaaaa-1111-2222-3333-444444444444";
        let fake_gpu = GpuInventoryDevice {
            uuid: GPU_A.to_string(),
            host_index: 0,
            cuda_ordinal: Some(0),
            name: "NVIDIA RTX 3090".to_string(),
            pci_bus_id: "0000:01:00.0".to_string(),
            compute_capability: "8.6".to_string(),
            compute_capability_major: 8,
            compute_capability_minor: 6,
            memory_total_bytes: 24 * 1024 * 1024 * 1024,
            memory_free_bytes: 23 * 1024 * 1024 * 1024,
            memory_used_bytes: 1024 * 1024 * 1024,
            utilization_gpu_percent: 1.0,
            utilization_memory_percent: 5.0,
            temperature_c: Some(40.0),
            arch_compatible: true,
            arch_compatibility_reason: None,
            policy_allowed: true,
            reservation: None,
        };

        let tempdir = tempfile::tempdir().expect("tempdir for restart retirement fence test");
        let store_root = tempdir.path().join("accepted-store");
        let app_state_root = tempdir.path().join("app-state");
        std::fs::create_dir_all(&app_state_root).unwrap();
        let ledger_root = tempdir.path().join("host-ledger");
        let store = fullmag_session::SessionStore::open(&store_root).unwrap();
        let budget = fullmag_session::FmsResourceBudget {
            cpu_millis: 1000,
            memory_bytes: 1024,
            storage_bytes: 1024,
            gpu_memory_bytes: 0,
        };
        let policy = fullmag_session::host_resource_ledger::HostResourceLedgerPolicy {
            schema_version:
                fullmag_session::host_resource_ledger::HOST_RESOURCE_LEDGER_POLICY_SCHEMA_V1.into(),
            host_id: "host-retire-p1-5-restart-test".into(),
            topology_sha256: "f".repeat(64),
            revision: 1,
            owner_epoch: 1,
            total_budget: fullmag_session::FmsResourceBudget {
                cpu_millis: 4000,
                memory_bytes: 8192,
                storage_bytes: 8192,
                gpu_memory_bytes: 0,
            },
            allowed_cpu_ids: std::collections::BTreeSet::new(),
            gpu_vram_bytes_by_uuid: std::collections::BTreeMap::new(),
        };
        let _ledger =
            fullmag_session::host_resource_ledger::HostResourceLedger::initialize_for_application(
                &app_state_root,
                &ledger_root,
                policy.clone(),
            )
            .unwrap();
        let config_path = store.root().join("runtime-services/APPLICATION.json");
        std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        let config = fullmag_session::runtime_service::RuntimeServiceConfig {
            schema_version: "runtime_service_config.v2".into(),
            store_root: store.root().to_owned(),
            target_id: "desktop".into(),
            compute_pool_id: "compute.retire-p1-5".into(),
            preparation_pool_id: "prep.retire-p1-5".into(),
            compute_resources: vec![fullmag_session::FmsSchedulerResourceOffer {
                resource_id: "compute.retire-p1-5".into(),
                kind: fullmag_session::FmsResourceKind::Cpu,
                budget: budget.clone(),
            }],
            preparation_resources: vec![fullmag_session::FmsPreparationResourceOffer {
                resource_id: "prep.retire-p1-5".into(),
                budget,
            }],
            worker_timeout_seconds: 30,
            preparation_timeout_seconds: 30,
            heartbeat_interval_milliseconds: 1000,
            startup_timeout_seconds: 10,
            drain_timeout_seconds: 30,
            host_execution: Some(
                fullmag_session::runtime_service_host::RuntimeServiceHostExecution {
                    schema_version:
                        fullmag_session::runtime_service_host::RUNTIME_SERVICE_HOST_EXECUTION_SCHEMA_V1
                            .into(),
                    ledger_root,
                    policy,
                    runtime_generation_sha256: None,
                    compute_max_concurrency: 1,
                    preparation_max_concurrency: 1,
                    compute_placements: std::collections::BTreeMap::from([(
                        "compute.retire-p1-5".into(),
                        fullmag_session::runtime_service_host::RuntimeServiceHostPlacement {
                            cpu_ids: std::collections::BTreeSet::new(),
                            gpu_uuid: None,
                        },
                    )]),
                    preparation_cpu_ids: std::collections::BTreeMap::from([(
                        "prep.retire-p1-5".into(),
                        std::collections::BTreeSet::new(),
                    )]),
                },
            ),
        };
        std::fs::write(&config_path, serde_json::to_vec_pretty(&config).unwrap()).unwrap();

        struct EnvRestore {
            key: &'static str,
            prev: Option<std::ffi::OsString>,
        }
        impl Drop for EnvRestore {
            fn drop(&mut self) {
                match self.prev.as_ref() {
                    Some(val) => std::env::set_var(self.key, val),
                    None => std::env::remove_var(self.key),
                }
            }
        }
        let _state_root_guard = EnvRestore {
            key: "FULLMAG_STATE_ROOT",
            prev: std::env::var_os("FULLMAG_STATE_ROOT"),
        };
        std::env::set_var("FULLMAG_STATE_ROOT", &app_state_root);

        let ledger_path = tempdir.path().join("gpu-reservations.v1.json");
        let mut state_i1 = operator_state();
        {
            let state_mut = Arc::get_mut(&mut state_i1).expect("unique i1 state");
            state_mut.request_scope_instance_id = "inst-retire-before-restart".to_string();
            state_mut.repo_root = crate::script::repo_root();
            state_mut.submit_store_root = Some(store_root.clone());
            state_mut.current_workspace_root = tempdir.path().join("workspace");
            state_mut.gpu_reservations = GpuReservationRegistry::open(&ledger_path);
        }
        *state_i1.test_gpu_inventory_override.lock().unwrap() = Some(vec![fake_gpu.clone()]);

        let v2_i1 = crate::router_v2::build_v2_app(state_i1.clone());
        let create_s1 = v2_i1
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/sessions")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "name": "Restart Retirement Session",
                            "backend": "fem",
                            "device": "gpu",
                            "precision": "double",
                            "gpu_selection": {
                                "selector": "required",
                                "device_uuids": [GPU_A],
                                "allocation_mode": "session_reserved"
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(create_s1.status(), StatusCode::CREATED);
        let s1 = serde_json::from_slice::<serde_json::Value>(
            &axum::body::to_bytes(create_s1.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap()["session_id"]
            .as_str()
            .unwrap()
            .to_string();

        // Mark S1 as a terminal unadmitted startup failure (exact authority tested across
        // live_retirement_router_tests) so archive capture & evidence validation run cleanly.
        let s1_ctx = state_i1.get_live_session(&s1).unwrap();
        let s1_run_id = {
            let mut scene = crate::router_v2::tests::sample_scene_document();
            scene.scene.id = s1.clone();
            let mut guard = s1_ctx.current_live_state.write().await;
            let snap = guard.as_mut().unwrap();
            let run_id = snap.session.run_id.clone();
            snap.scene_document = Some(scene);
            snap.session.status = "startup_failed".to_string();
            snap.runtime_status = crate::session::build_runtime_status_view("startup_failed");
            snap.run = None;
            snap.stage_execution = None;
            snap.live_state = None;
            run_id
        };
        let s1_snapshot_before_restart = s1_ctx.current_live_state.read().await.clone().unwrap();

        let (header_name, header_value) = operator_header();
        let ctx_resp = retirement_app(state_i1.clone())
            .oneshot(
                Request::get(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ctx_resp.status(), StatusCode::OK);
        let i1_scope = serde_json::from_slice::<serde_json::Value>(
            &axum::body::to_bytes(ctx_resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap()["request_scope_epoch"]
            .as_str()
            .unwrap()
            .to_string();

        // Fail BOTH GPU release and durable pending write on Instance 1 so retirement commits
        // durable archive + durable `.op-restart-1.pending-gpu-release.v1.json`
        // (`retirement_committed: true`) BEFORE GPU release and BEFORE workspace pointer clear!
        let op_id = "op-restart-fence-1";
        state_i1.gpu_reservations.fail_next_release_for_test();
        state_i1.gpu_reservations.fail_next_pending_write_for_test();
        let fail_retire = retirement_app(state_i1.clone())
            .oneshot(
                Request::post(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "schema": "fullmag.live-workspace-retirement-request.v1",
                            "operation_id": op_id,
                            "session_id": s1,
                            "run_id": s1_run_id,
                            "request_scope_epoch": i1_scope,
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(fail_retire.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let sidecar_path = store_root
            .join("retirements")
            .join(format!(".{op_id}.pending-gpu-release.v1.json"));
        assert!(sidecar_path.is_file());
        let sidecar_json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&sidecar_path).unwrap()).unwrap();
        assert_eq!(sidecar_json["retirement_committed"], serde_json::json!(true));
        let manifest_bytes = std::fs::read(
            store_root
                .join("retirements")
                .join(op_id)
                .join("project")
                .join("retirement-manifest.json"),
        )
        .unwrap();
        let proof_sha256 = fullmag_session::hex_sha256(&manifest_bytes);

        // ── Simulate API restart: construct SECOND fresh AppState (`I2`) ──
        let mut state_i2 = operator_state();
        {
            let state_mut = Arc::get_mut(&mut state_i2).expect("unique i2 state");
            state_mut.request_scope_instance_id = "inst-retire-after-restart".to_string();
            state_mut.repo_root = crate::script::repo_root();
            state_mut.submit_store_root = Some(store_root.clone());
            state_mut.current_workspace_root = tempdir.path().join("workspace");
            state_mut.gpu_reservations = GpuReservationRegistry::open(&ledger_path);
        }
        *state_i2.test_gpu_inventory_override.lock().unwrap() = Some(vec![fake_gpu]);

        // Run production startup fence restoration BEFORE workspace restore / listener bind!
        let (diagnostic_only, reason) = initialize_startup_admission_fences(&state_i2);
        assert!(
            !diagnostic_only && reason.is_none(),
            "valid pending retirement sidecar must arm pending retirement fence, not cold diagnostic mode"
        );

        // Restore unretired workspace snapshot S1 into restarted AppState (same state before pointer clear).
        let restored_ctx = state_i2.new_live_session_context(
            64,
            u64::try_from(unix_time_millis_now()).unwrap_or(u64::MAX),
        );
        let restored_epoch = state_i2.allocate_live_session_epoch().unwrap();
        {
            *restored_ctx.current_live_state.write().await = Some(s1_snapshot_before_restart);
            restored_ctx
                .current_live_session_epoch
                .store(restored_epoch, std::sync::atomic::Ordering::Release);
        }
        state_i2.register_or_rekey_live_session(None, s1.clone(), restored_ctx, true);

        let admitted_v2_i2 = crate::router_v2::build_v2_app(state_i2.clone()).layer(
            axum::middleware::from_fn_with_state(
                state_i2.clone(),
                crate::router_v2::middleware::development_admission::mutation_admission_middleware,
            ),
        );

        // (a) Normal HTTP mutation on restarted API MUST return 409!
        let mut_resp = admitted_v2_i2
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/sessions")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "name": "Must Be Fenced After Restart",
                            "backend": "fdm",
                            "device": "cpu",
                            "precision": "double",
                            "create_new_slot": true
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            mut_resp.status(),
            StatusCode::CONFLICT,
            "normal HTTP mutation MUST be rejected with 409 after API restart while committed retirement is pending"
        );

        // Fetch restarted retirement context scope (`I2:1`).
        let ctx_i2 = retirement_app(state_i2.clone())
            .oneshot(
                Request::get(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ctx_i2.status(), StatusCode::OK);
        let i2_scope = serde_json::from_slice::<serde_json::Value>(
            &axum::body::to_bytes(ctx_i2.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap()["request_scope_epoch"]
            .as_str()
            .unwrap()
            .to_string();

        // (b) Retirement with a DIFFERENT operation_id MUST return 409!
        let wrong_op = retirement_app(state_i2.clone())
            .oneshot(
                Request::post(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "schema": "fullmag.live-workspace-retirement-request.v1",
                            "operation_id": "op-different-after-restart",
                            "session_id": s1,
                            "run_id": s1_run_id,
                            "request_scope_epoch": i2_scope,
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            wrong_op.status(),
            StatusCode::CONFLICT,
            "retirement with a different operation_id MUST return 409 after restart"
        );

        // (c) Retry with the EXACT committed operation_id (+ predecessor proof) succeeds,
        //     releases GPU_A, clears workspace pointer, deletes sidecar, and reopens mutations!
        let retry_ok = retirement_app(state_i2.clone())
            .oneshot(
                Request::post(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "schema": "fullmag.live-workspace-retirement-request.v1",
                            "operation_id": op_id,
                            "session_id": s1,
                            "run_id": s1_run_id,
                            "request_scope_epoch": i2_scope,
                            "predecessor": {
                                "request_scope_epoch": i1_scope,
                                "proof_sha256": proof_sha256,
                            }
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            retry_ok.status(),
            StatusCode::OK,
            "retrying exact committed operation_id after API restart must succeed"
        );
        let retry_json: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(retry_ok.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(retry_json["state"], "replayed");
        assert!(
            state_i2.get_live_session(&s1).is_none(),
            "workspace pointer must be cleared after committed retry completes"
        );
        assert!(
            !sidecar_path.exists(),
            "durable pending-gpu-release sidecar must be removed after completion"
        );
        assert!(
            GpuReservationRegistry::open(&ledger_path)
                .list_active()
                .unwrap()
                .is_empty(),
            "GPU_A must be released after post-restart retirement retry"
        );

        // Normal HTTP mutations MUST now succeed (reopened!) and GPU_A is immediately available.
        let reopened_create = admitted_v2_i2
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/sessions")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "name": "Fresh After Restarted Retirement",
                            "backend": "fem",
                            "device": "gpu",
                            "precision": "double",
                            "gpu_selection": {
                                "selector": "required",
                                "device_uuids": [GPU_A],
                                "allocation_mode": "session_reserved"
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            reopened_create.status(),
            StatusCode::CREATED,
            "mutations must reopen and GPU_A must be immediately reservable after committed op completes"
        );
    }

    #[tokio::test]
    async fn live_retirement_captures_pending_handoff_rollback_and_propagates_sidecar_sync_and_clear_errors() {
        use fullmag_runner::gpu_inventory::GpuInventoryDevice;
        use fullmag_runner::gpu_reservations::{
            now_unix_ms, GpuReservationOwnerKind, GpuReservationRegistry, GpuReservationRequest,
            OwnerReleaseScope, PendingHandoffRollback, PendingReservationTarget,
        };

        let _env_lock = RETIREMENT_ENV_LOCK.lock().await;
        const GPU_A: &str = "GPU-aaaaaaaa-1111-2222-3333-444444444444";
        const GPU_B: &str = "GPU-bbbbbbbb-1111-2222-3333-444444444444";
        let fake_gpus = vec![
            GpuInventoryDevice {
                uuid: GPU_A.to_string(),
                host_index: 0,
                cuda_ordinal: Some(0),
                name: "NVIDIA RTX A".to_string(),
                pci_bus_id: "0000:01:00.0".to_string(),
                compute_capability: "8.6".to_string(),
                compute_capability_major: 8,
                compute_capability_minor: 6,
                memory_total_bytes: 24 * 1024 * 1024 * 1024,
                memory_free_bytes: 23 * 1024 * 1024 * 1024,
                memory_used_bytes: 1024 * 1024 * 1024,
                utilization_gpu_percent: 1.0,
                utilization_memory_percent: 5.0,
                temperature_c: Some(40.0),
                arch_compatible: true,
                arch_compatibility_reason: None,
                policy_allowed: true,
                reservation: None,
            },
            GpuInventoryDevice {
                uuid: GPU_B.to_string(),
                host_index: 1,
                cuda_ordinal: Some(1),
                name: "NVIDIA RTX B".to_string(),
                pci_bus_id: "0000:02:00.0".to_string(),
                compute_capability: "8.6".to_string(),
                compute_capability_major: 8,
                compute_capability_minor: 6,
                memory_total_bytes: 24 * 1024 * 1024 * 1024,
                memory_free_bytes: 23 * 1024 * 1024 * 1024,
                memory_used_bytes: 1024 * 1024 * 1024,
                utilization_gpu_percent: 1.0,
                utilization_memory_percent: 5.0,
                temperature_c: Some(40.0),
                arch_compatible: true,
                arch_compatibility_reason: None,
                policy_allowed: true,
                reservation: None,
            },
        ];

        let tempdir = tempfile::tempdir().expect("tempdir for retirement p1-7/p1-8 test");
        let store_root = tempdir.path().join("accepted-store");
        let app_state_root = tempdir.path().join("app-state");
        std::fs::create_dir_all(&app_state_root).unwrap();
        let ledger_root = tempdir.path().join("host-ledger");
        let store = fullmag_session::SessionStore::open(&store_root).unwrap();
        let budget = fullmag_session::FmsResourceBudget {
            cpu_millis: 1000,
            memory_bytes: 1024,
            storage_bytes: 1024,
            gpu_memory_bytes: 0,
        };
        let policy = fullmag_session::host_resource_ledger::HostResourceLedgerPolicy {
            schema_version:
                fullmag_session::host_resource_ledger::HOST_RESOURCE_LEDGER_POLICY_SCHEMA_V1.into(),
            host_id: "host-retire-p1-7-p1-8".into(),
            topology_sha256: "d".repeat(64),
            revision: 1,
            owner_epoch: 1,
            total_budget: fullmag_session::FmsResourceBudget {
                cpu_millis: 4000,
                memory_bytes: 8192,
                storage_bytes: 8192,
                gpu_memory_bytes: 0,
            },
            allowed_cpu_ids: std::collections::BTreeSet::new(),
            gpu_vram_bytes_by_uuid: std::collections::BTreeMap::new(),
        };
        let _ledger =
            fullmag_session::host_resource_ledger::HostResourceLedger::initialize_for_application(
                &app_state_root,
                &ledger_root,
                policy.clone(),
            )
            .unwrap();
        let config_path = store.root().join("runtime-services/APPLICATION.json");
        std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        let config = fullmag_session::runtime_service::RuntimeServiceConfig {
            schema_version: "runtime_service_config.v2".into(),
            store_root: store.root().to_owned(),
            target_id: "desktop".into(),
            compute_pool_id: "compute.retire-p1-8".into(),
            preparation_pool_id: "prep.retire-p1-8".into(),
            compute_resources: vec![fullmag_session::FmsSchedulerResourceOffer {
                resource_id: "compute.retire-p1-8".into(),
                kind: fullmag_session::FmsResourceKind::Cpu,
                budget: budget.clone(),
            }],
            preparation_resources: vec![fullmag_session::FmsPreparationResourceOffer {
                resource_id: "prep.retire-p1-8".into(),
                budget,
            }],
            worker_timeout_seconds: 30,
            preparation_timeout_seconds: 30,
            heartbeat_interval_milliseconds: 1000,
            startup_timeout_seconds: 10,
            drain_timeout_seconds: 30,
            host_execution: Some(
                fullmag_session::runtime_service_host::RuntimeServiceHostExecution {
                    schema_version:
                        fullmag_session::runtime_service_host::RUNTIME_SERVICE_HOST_EXECUTION_SCHEMA_V1
                            .into(),
                    ledger_root,
                    policy,
                    runtime_generation_sha256: None,
                    compute_max_concurrency: 1,
                    preparation_max_concurrency: 1,
                    compute_placements: std::collections::BTreeMap::from([(
                        "compute.retire-p1-8".into(),
                        fullmag_session::runtime_service_host::RuntimeServiceHostPlacement {
                            cpu_ids: std::collections::BTreeSet::new(),
                            gpu_uuid: None,
                        },
                    )]),
                    preparation_cpu_ids: std::collections::BTreeMap::from([(
                        "prep.retire-p1-8".into(),
                        std::collections::BTreeSet::new(),
                    )]),
                },
            ),
        };
        std::fs::write(&config_path, serde_json::to_vec_pretty(&config).unwrap()).unwrap();

        struct EnvRestore {
            key: &'static str,
            prev: Option<std::ffi::OsString>,
        }
        impl Drop for EnvRestore {
            fn drop(&mut self) {
                match self.prev.as_ref() {
                    Some(val) => std::env::set_var(self.key, val),
                    None => std::env::remove_var(self.key),
                }
            }
        }
        let _state_root_guard = EnvRestore {
            key: "FULLMAG_STATE_ROOT",
            prev: std::env::var_os("FULLMAG_STATE_ROOT"),
        };
        std::env::set_var("FULLMAG_STATE_ROOT", &app_state_root);

        let ledger_path = tempdir.path().join("gpu-reservations.v1.json");
        let mut state = operator_state();
        {
            let state_mut = Arc::get_mut(&mut state).expect("unique test state");
            state_mut.request_scope_instance_id = "inst-retire-p1-8".to_string();
            state_mut.repo_root = crate::script::repo_root();
            state_mut.submit_store_root = Some(store_root.clone());
            state_mut.current_workspace_root = tempdir.path().join("workspace");
            state_mut.gpu_reservations = GpuReservationRegistry::open(&ledger_path);
        }
        *state.test_gpu_inventory_override.lock().unwrap() = Some(fake_gpus.clone());
        let admitted_v2 = crate::router_v2::build_v2_app(state.clone()).layer(
            axum::middleware::from_fn_with_state(
                state.clone(),
                crate::router_v2::middleware::development_admission::mutation_admission_middleware,
            ),
        );

        let create_s1 = admitted_v2
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/sessions")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "name": "Rollback & Sidecar Clear Session",
                            "backend": "fem",
                            "device": "gpu",
                            "precision": "double",
                            "gpu_selection": {
                                "selector": "required",
                                "device_uuids": [GPU_A],
                                "allocation_mode": "session_reserved"
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(create_s1.status(), StatusCode::CREATED);
        let s1 = serde_json::from_slice::<serde_json::Value>(
            &axum::body::to_bytes(create_s1.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap()["session_id"]
            .as_str()
            .unwrap()
            .to_string();

        // Mark S1 terminal (unadmitted startup_failed).
        let s1_ctx = state.get_live_session(&s1).unwrap();
        let s1_run_id = {
            let mut scene = crate::router_v2::tests::sample_scene_document();
            scene.scene.id = s1.clone();
            let mut guard = s1_ctx.current_live_state.write().await;
            let snap = guard.as_mut().unwrap();
            let run_id = snap.session.run_id.clone();
            snap.scene_document = Some(scene);
            snap.session.status = "startup_failed".to_string();
            snap.runtime_status = crate::session::build_runtime_status_view("startup_failed");
            snap.run = None;
            snap.stage_execution = None;
            snap.live_state = None;
            run_id
        };

        // P1 #7 setup: move S1's GPU_A lease OUT of active reservations and into a persisted
        // `PendingHandoffRollback.restore_records` (with aborted GPU_B held by `aborted-new`).
        let lease_s1 = state
            .gpu_reservations
            .list_active_for_owner(GpuReservationOwnerKind::Session, &s1)
            .unwrap()[0]
            .clone();
        let s1_gen = lease_s1.owner_generation.clone().unwrap();
        let aborted_b = state
            .gpu_reservations
            .reserve_with_scoped_owner_handoff_detailed(
                GpuReservationRequest {
                    gpu_uuid: GPU_B.into(),
                    gpu_name: "NVIDIA RTX B".into(),
                    gpu_ordinal_hint: Some(1),
                    owner_kind: GpuReservationOwnerKind::Session,
                    owner_id: "aborted-new".into(),
                    owner_label: "Aborted New".into(),
                    api_instance_id: Some("inst-retire-p1-8".into()),
                    owner_generation: Some("inst-retire-p1-8:99".into()),
                    ttl_ms: Some(120_000),
                    replace_owner_reservations: true,
                },
                Some((
                    GpuReservationOwnerKind::Session,
                    &s1,
                    OwnerReleaseScope::from_scope_epoch(&s1_gen),
                )),
                None,
            )
            .unwrap();
        assert!(state
            .gpu_reservations
            .record_handoff_rollback_recovery(PendingHandoffRollback {
                recovery_id: "rb-for-retire-p1-7".into(),
                owner_kind: GpuReservationOwnerKind::Session,
                new_owner_id: "aborted-new".into(),
                remove_target: PendingReservationTarget::from_record(&aborted_b.record),
                restore_records: vec![lease_s1.clone()],
                conflict_detail: Some("aborted handoff before retirement".into()),
                recorded_at_unix_ms: now_unix_ms(),
            })
            .unwrap());
        assert!(state
            .gpu_reservations
            .list_active_for_owner(GpuReservationOwnerKind::Session, &s1)
            .unwrap()
            .is_empty());

        let (header_name, header_value) = operator_header();
        let ctx_resp = retirement_app(state.clone())
            .oneshot(
                Request::get(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ctx_resp.status(), StatusCode::OK);
        let s1_scope = serde_json::from_slice::<serde_json::Value>(
            &axum::body::to_bytes(ctx_resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap()["request_scope_epoch"]
            .as_str()
            .unwrap()
            .to_string();

        // ── (a) P1 #8: injected `write_pending_gpu_release` dir fsync failure aborts BEFORE GPU release! ──
        let op_write_fail = "op-write-sync-fail";
        state
            .fail_next_retirement_sidecar_write_sync_for_test
            .store(true, std::sync::atomic::Ordering::Release);
        let write_fail_resp = retirement_app(state.clone())
            .oneshot(
                Request::post(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "schema": "fullmag.live-workspace-retirement-request.v1",
                            "operation_id": op_write_fail,
                            "session_id": s1,
                            "run_id": s1_run_id,
                            "request_scope_epoch": s1_scope,
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(write_fail_resp.status(), StatusCode::CONFLICT);
        // S1's restore record MUST STILL be untouched (aborted before GPU release!)
        assert_eq!(
            state.gpu_reservations.pending_handoff_rollbacks()[0]
                .restore_records
                .len(),
            1,
            "write_pending_gpu_release sync failure must abort BEFORE touching GPU leases/rollbacks"
        );
        // Verify that a failed fresh write_pending_gpu_release sync cleans up the unsynced
        // sidecar so RAM and disk do not diverge on restart!
        let write_fail_sidecar = store_root
            .join("retirements")
            .join(format!(".{op_write_fail}.pending-gpu-release.v1.json"));
        assert!(
            !write_fail_sidecar.exists(),
            "failed fresh write_pending_gpu_release dir fsync must not leave an un-fsynced sidecar"
        );
        let mut restart_after_write_fail = operator_state();
        Arc::get_mut(&mut restart_after_write_fail)
            .expect("unique restart_after_write_fail")
            .submit_store_root = Some(store_root.clone());
        let (diag_after_write_fail, _) =
            initialize_startup_admission_fences(&restart_after_write_fail);
        assert!(!diag_after_write_fail);
        assert!(
            restart_after_write_fail
                .development_admission
                .admit()
                .await
                .is_ok(),
            "restarted API must not be falsely fenced after aborted pre-commit write sync failure"
        );

        // ── (b) P1 #7 + P1 #8: retirement captures rollback target, prunes it, clears workspace,
        //        then injected `clear_pending_gpu_release` failure keeps fence ARMED! ──
        let op_clear = "op-clear-fail-and-retry";
        state
            .fail_next_retirement_sidecar_clear_for_test
            .store(true, std::sync::atomic::Ordering::Release);
        let clear_fail_resp = retirement_app(state.clone())
            .oneshot(
                Request::post(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "schema": "fullmag.live-workspace-retirement-request.v1",
                            "operation_id": op_clear,
                            "session_id": s1,
                            "run_id": s1_run_id,
                            "request_scope_epoch": s1_scope,
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            clear_fail_resp.status(),
            StatusCode::INTERNAL_SERVER_ERROR,
            "sidecar removal/sync failure must NOT return 200 or unlock mutations"
        );
        let sidecar_path = store_root
            .join("retirements")
            .join(format!(".{op_clear}.pending-gpu-release.v1.json"));
        assert!(sidecar_path.is_file());
        // Verify P1 #7: sidecar captured S1's rollback target (`targets` non-empty!)
        let sidecar_json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&sidecar_path).unwrap()).unwrap();
        assert_eq!(sidecar_json["targets_captured"], serde_json::json!(true));
        assert_eq!(
            sidecar_json["targets"][0]["reservation_id"].as_str(),
            Some(lease_s1.reservation_id.as_str()),
            "retirement MUST capture S1's PendingHandoffRollback restore record"
        );
        // Verify P1 #7: reconciling reopened ledger leaves 0 active leases (S1 NEVER resurrected, GPU_B freed)!
        let reopened_ledger = GpuReservationRegistry::open(&ledger_path);
        let _ = reopened_ledger.reconcile_pending_releases().unwrap();
        assert!(
            reopened_ledger.list_active().unwrap().is_empty(),
            "after retirement prunes PendingHandoffRollback, reconcile must leave 0 active leases"
        );

        // Mutations MUST stay fenced (409) while sidecar clear failed!
        let fenced_mut = admitted_v2
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/sessions")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "name": "Blocked Until Clear Retries",
                            "backend": "fdm",
                            "device": "cpu",
                            "precision": "double"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(fenced_mut.status(), StatusCode::CONFLICT);

        // Even a fresh restarted AppState against the store restores the fence because sidecar remains!
        let mut restarted_check = operator_state();
        Arc::get_mut(&mut restarted_check)
            .expect("unique restarted check")
            .submit_store_root = Some(store_root.clone());
        let (diag, _) = initialize_startup_admission_fences(&restarted_check);
        assert!(!diag);
        assert!(
            restarted_check.development_admission.admit().await.is_err(),
            "restarted API must restore fence while lingering sidecar exists"
        );

        // ── (c) Retry exact same `op_clear` on empty workspace clears lingering sidecar and reopens mutations! ──
        let empty_ctx = retirement_app(state.clone())
            .oneshot(
                Request::get(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(empty_ctx.status(), StatusCode::OK);
        let empty_scope = serde_json::from_slice::<serde_json::Value>(
            &axum::body::to_bytes(empty_ctx.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap()["request_scope_epoch"]
            .as_str()
            .unwrap()
            .to_string();
        let manifest_bytes = std::fs::read(
            store_root
                .join("retirements")
                .join(op_clear)
                .join("project")
                .join("retirement-manifest.json"),
        )
        .unwrap();
        let proof_sha256 = fullmag_session::hex_sha256(&manifest_bytes);

        let retry_empty = retirement_app(state.clone())
            .oneshot(
                Request::post(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "schema": "fullmag.live-workspace-retirement-request.v1",
                            "operation_id": op_clear,
                            "session_id": s1,
                            "run_id": s1_run_id,
                            "request_scope_epoch": empty_scope,
                            "predecessor": {
                                "request_scope_epoch": s1_scope,
                                "proof_sha256": proof_sha256,
                            }
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(retry_empty.status(), StatusCode::OK);
        assert!(
            !sidecar_path.exists(),
            "empty-workspace retry of committed op must remove lingering sidecar"
        );

        // Mutations MUST now be reopened!
        let reopened_mut = admitted_v2
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/sessions")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "name": "Reopened After Sidecar Clear",
                            "backend": "fdm",
                            "device": "cpu",
                            "precision": "double"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(reopened_mut.status(), StatusCode::CREATED);
    }

    #[tokio::test]
    async fn live_retirement_uncertain_write_sync_rollback_failure_keeps_fence_armed_until_same_op_retry() {
        use fullmag_runner::gpu_inventory::GpuInventoryDevice;
        use fullmag_runner::gpu_reservations::GpuReservationRegistry;

        let _env_lock = RETIREMENT_ENV_LOCK.lock().await;
        const GPU_A: &str = "GPU-aaaaaaaa-1111-2222-3333-444444444444";
        let fake_gpus = vec![GpuInventoryDevice {
            uuid: GPU_A.to_string(),
            host_index: 0,
            cuda_ordinal: Some(0),
            name: "NVIDIA RTX A".to_string(),
            pci_bus_id: "0000:01:00.0".to_string(),
            compute_capability: "8.6".to_string(),
            compute_capability_major: 8,
            compute_capability_minor: 6,
            memory_total_bytes: 24 * 1024 * 1024 * 1024,
            memory_free_bytes: 23 * 1024 * 1024 * 1024,
            memory_used_bytes: 1024 * 1024 * 1024,
            utilization_gpu_percent: 1.0,
            utilization_memory_percent: 5.0,
            temperature_c: Some(40.0),
            arch_compatible: true,
            arch_compatibility_reason: None,
            policy_allowed: true,
            reservation: None,
        }];

        let tempdir = tempfile::tempdir().expect("tempdir for retirement P1 #5 test");
        let store_root = tempdir.path().join("accepted-store");
        let app_state_root = tempdir.path().join("app-state");
        std::fs::create_dir_all(&app_state_root).unwrap();
        let ledger_root = tempdir.path().join("host-ledger");
        let store = fullmag_session::SessionStore::open(&store_root).unwrap();
        let budget = fullmag_session::FmsResourceBudget {
            cpu_millis: 1000,
            memory_bytes: 1024,
            storage_bytes: 1024,
            gpu_memory_bytes: 0,
        };
        let policy = fullmag_session::host_resource_ledger::HostResourceLedgerPolicy {
            schema_version:
                fullmag_session::host_resource_ledger::HOST_RESOURCE_LEDGER_POLICY_SCHEMA_V1.into(),
            host_id: "host-retire-p1-5-uncertain".into(),
            topology_sha256: "e".repeat(64),
            revision: 1,
            owner_epoch: 1,
            total_budget: fullmag_session::FmsResourceBudget {
                cpu_millis: 4000,
                memory_bytes: 8192,
                storage_bytes: 8192,
                gpu_memory_bytes: 0,
            },
            allowed_cpu_ids: std::collections::BTreeSet::new(),
            gpu_vram_bytes_by_uuid: std::collections::BTreeMap::new(),
        };
        let _ledger =
            fullmag_session::host_resource_ledger::HostResourceLedger::initialize_for_application(
                &app_state_root,
                &ledger_root,
                policy.clone(),
            )
            .unwrap();
        let config_path = store.root().join("runtime-services/APPLICATION.json");
        std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        let config = fullmag_session::runtime_service::RuntimeServiceConfig {
            schema_version: "runtime_service_config.v2".into(),
            store_root: store.root().to_owned(),
            target_id: "desktop".into(),
            compute_pool_id: "compute.retire-p1-5".into(),
            preparation_pool_id: "prep.retire-p1-5".into(),
            compute_resources: vec![fullmag_session::FmsSchedulerResourceOffer {
                resource_id: "compute.retire-p1-5".into(),
                kind: fullmag_session::FmsResourceKind::Cpu,
                budget: budget.clone(),
            }],
            preparation_resources: vec![fullmag_session::FmsPreparationResourceOffer {
                resource_id: "prep.retire-p1-5".into(),
                budget,
            }],
            worker_timeout_seconds: 30,
            preparation_timeout_seconds: 30,
            heartbeat_interval_milliseconds: 1000,
            startup_timeout_seconds: 10,
            drain_timeout_seconds: 30,
            host_execution: Some(
                fullmag_session::runtime_service_host::RuntimeServiceHostExecution {
                    schema_version:
                        fullmag_session::runtime_service_host::RUNTIME_SERVICE_HOST_EXECUTION_SCHEMA_V1
                            .into(),
                    ledger_root,
                    policy,
                    runtime_generation_sha256: None,
                    compute_max_concurrency: 1,
                    preparation_max_concurrency: 1,
                    compute_placements: std::collections::BTreeMap::from([(
                        "compute.retire-p1-5".into(),
                        fullmag_session::runtime_service_host::RuntimeServiceHostPlacement {
                            cpu_ids: std::collections::BTreeSet::new(),
                            gpu_uuid: None,
                        },
                    )]),
                    preparation_cpu_ids: std::collections::BTreeMap::from([(
                        "prep.retire-p1-5".into(),
                        std::collections::BTreeSet::new(),
                    )]),
                },
            ),
        };
        std::fs::write(&config_path, serde_json::to_vec_pretty(&config).unwrap()).unwrap();

        struct EnvRestore {
            key: &'static str,
            prev: Option<std::ffi::OsString>,
        }
        impl Drop for EnvRestore {
            fn drop(&mut self) {
                match self.prev.as_ref() {
                    Some(val) => std::env::set_var(self.key, val),
                    None => std::env::remove_var(self.key),
                }
            }
        }
        let _state_root_guard = EnvRestore {
            key: "FULLMAG_STATE_ROOT",
            prev: std::env::var_os("FULLMAG_STATE_ROOT"),
        };
        std::env::set_var("FULLMAG_STATE_ROOT", &app_state_root);

        let ledger_path = tempdir.path().join("gpu-reservations.v1.json");
        let mut state = operator_state();
        {
            let state_mut = Arc::get_mut(&mut state).expect("unique test state");
            state_mut.request_scope_instance_id = "inst-retire-p1-5".to_string();
            state_mut.repo_root = crate::script::repo_root();
            state_mut.submit_store_root = Some(store_root.clone());
            state_mut.current_workspace_root = tempdir.path().join("workspace");
            state_mut.gpu_reservations = GpuReservationRegistry::open(&ledger_path);
        }
        *state.test_gpu_inventory_override.lock().unwrap() = Some(fake_gpus);
        let admitted_v2 = crate::router_v2::build_v2_app(state.clone()).layer(
            axum::middleware::from_fn_with_state(
                state.clone(),
                crate::router_v2::middleware::development_admission::mutation_admission_middleware,
            ),
        );

        let create_resp = admitted_v2
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/sessions")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "name": "Uncertain Write-Sync Session",
                            "backend": "fem",
                            "device": "gpu",
                            "precision": "double",
                            "gpu_selection": {
                                "selector": "required",
                                "device_uuids": [GPU_A],
                                "allocation_mode": "session_reserved"
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(create_resp.status(), StatusCode::CREATED);
        let created_json: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(create_resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        let s1 = created_json["session_id"].as_str().unwrap().to_string();
        let s1_ctx = state.get_live_session(&s1).unwrap();
        let s1_run_id = {
            let mut scene = crate::router_v2::tests::sample_scene_document();
            scene.scene.id = s1.clone();
            let mut guard = s1_ctx.current_live_state.write().await;
            let snap = guard.as_mut().unwrap();
            let run_id = snap.session.run_id.clone();
            snap.scene_document = Some(scene);
            snap.session.status = "startup_failed".to_string();
            snap.runtime_status = crate::session::build_runtime_status_view("startup_failed");
            snap.run = None;
            snap.stage_execution = None;
            snap.live_state = None;
            run_id
        };

        let (header_name, header_value) = operator_header();
        let ctx_resp = retirement_app(state.clone())
            .oneshot(
                Request::get(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ctx_resp.status(), StatusCode::OK);
        let s1_scope = serde_json::from_slice::<serde_json::Value>(
            &axum::body::to_bytes(ctx_resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap()["request_scope_epoch"]
            .as_str()
            .unwrap()
            .to_string();

        // Inject BOTH post-rename dir-sync failure AND rollback remove/sync failure!
        let op_uncertain = "op-uncertain-write-sync-and-rollback-fail";
        state
            .fail_next_retirement_sidecar_write_sync_for_test
            .store(true, std::sync::atomic::Ordering::Release);
        state
            .fail_next_retirement_sidecar_rollback_for_test
            .store(true, std::sync::atomic::Ordering::Release);
        let fail_resp = retirement_app(state.clone())
            .oneshot(
                Request::post(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "schema": "fullmag.live-workspace-retirement-request.v1",
                            "operation_id": op_uncertain,
                            "session_id": s1,
                            "run_id": s1_run_id,
                            "request_scope_epoch": s1_scope,
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(fail_resp.status(), StatusCode::CONFLICT);
        let fail_json: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(fail_resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            fail_json["code"].as_str(),
            Some("live_retirement_commitment_failed")
        );
        let fail_msg = fail_json["message"].as_str().unwrap_or("");
        assert!(
            fail_msg.contains("write directory fsync failure")
                && fail_msg.contains("rollback remove/sync failure"),
            "combined error must preserve BOTH original sync failure and rollback failure, got: {fail_msg}"
        );
        assert_eq!(
            GpuReservationRegistry::open(&ledger_path)
                .list_active()
                .unwrap()
                .len(),
            1,
            "GPU lease must remain intact when commitment persistence failed"
        );

        // Mutations MUST stay fenced (409) because on-disk retirement decision state is uncertain!
        let blocked_mut = admitted_v2
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/sessions")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "name": "Blocked By Uncertain Fence",
                            "backend": "fdm",
                            "device": "cpu",
                            "precision": "double"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            blocked_mut.status(),
            StatusCode::CONFLICT,
            "uncertain write-sync rollback failure MUST keep mutations fenced"
        );

        // Foreign operation_id retirement MUST also be rejected with 409!
        let foreign_retire = retirement_app(state.clone())
            .oneshot(
                Request::post(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "schema": "fullmag.live-workspace-retirement-request.v1",
                            "operation_id": "op-foreign-different",
                            "session_id": s1,
                            "run_id": s1_run_id,
                            "request_scope_epoch": s1_scope,
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            foreign_retire.status(),
            StatusCode::CONFLICT,
            "foreign operation_id must be rejected while fence is armed for op_uncertain"
        );

        // Retrying the EXACT SAME `op_uncertain` finishes retirement, releases GPU, removes sidecar, and reopens mutations!
        let retry_same_op = retirement_app(state.clone())
            .oneshot(
                Request::post(live_retirement::RETIREMENT_ENDPOINT)
                    .header(header_name, &header_value)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "schema": "fullmag.live-workspace-retirement-request.v1",
                            "operation_id": op_uncertain,
                            "session_id": s1,
                            "run_id": s1_run_id,
                            "request_scope_epoch": s1_scope,
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(retry_same_op.status(), StatusCode::OK);
        assert!(
            GpuReservationRegistry::open(&ledger_path)
                .list_active()
                .unwrap()
                .is_empty(),
            "same-op retry must release GPU lease cleanly"
        );
        assert!(
            !store_root
                .join("retirements")
                .join(format!(".{op_uncertain}.pending-gpu-release.v1.json"))
                .exists(),
            "same-op retry must remove pending sidecar after completion"
        );

        let reopened_mut = admitted_v2
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/sessions")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "name": "Reopened After Uncertain Retry",
                            "backend": "fdm",
                            "device": "cpu",
                            "precision": "double"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(reopened_mut.status(), StatusCode::CREATED);
    }
}

#[cfg(test)]
mod scratch_session_lifecycle_tests {
    use super::*;

    #[tokio::test]
    async fn stale_runner_snapshot_cannot_reinstall_a_replaced_session() {
        use tower::ServiceExt;

        let state = crate::router_v2::tests::test_app_state();
        let (_, Json(first)) = crate::router_v2::handlers::sessions::create(
            State(state.clone()),
            Json(crate::schemas::sessions::CreateSessionRequest {
                name: "First".to_string(),
                backend: "fdm".to_string(),
                device: "cpu".to_string(),
                precision: "double".to_string(),
                replace_current: false,
                replace_session_id: None,
                replace_session_epoch: None,
                replace_session_scope: None,
                create_new_slot: false,
                output_storage: None,
                gpu_selection: None,
            }),
        )
        .await
        .expect("first session must be created");
        let first_snapshot = state
            .get_live_session(&first.session_id)
            .expect("first session registered")
            .current_live_state
            .read()
            .await
            .clone()
            .expect("first session snapshot");

        let (_, Json(replacement)) = crate::router_v2::handlers::sessions::create(
            State(state.clone()),
            Json(crate::schemas::sessions::CreateSessionRequest {
                name: "Replacement".to_string(),
                backend: "fem".to_string(),
                device: "cpu".to_string(),
                precision: "double".to_string(),
                replace_current: true,
                replace_session_id: None,
                replace_session_epoch: None,
                replace_session_scope: None,
                create_new_slot: false,
                output_storage: None,
                gpu_selection: None,
            }),
        )
        .await
        .expect("replacement session must be created");
        let replacement_ctx = state
            .get_live_session(&replacement.session_id)
            .expect("replacement session registered");
        replacement_ctx.current_display_selection.write().await.revision = 7;

        // Send a FULL delayed runner snapshot (with `session: Some(...)`, `run`, `metadata`)
        // for replaced session A against the root unpinned v1 snapshot path where
        // `bound_session` is empty. It MUST be rejected and must NOT reinstall A.
        let build_stale_request = || CurrentLiveSnapshotRequest {
            frozen_spins_runtime_status: None,
            session_id: first.session_id.clone(),
            session: Some(first_snapshot.session.clone()),
            session_status: Some("running".to_string()),
            metadata: Some(json!({ "source": "delayed-runner" })),
            mesh_workspace: None,
            stage_execution: None,
            simulation_preparation: None,
            run: Some(RunManifest {
                run_id: first_snapshot.session.run_id.clone(),
                session_id: first.session_id.clone(),
                status: "running".to_string(),
                total_steps: 10,
                final_time: None,
                final_e_ex: None,
                final_e_demag: None,
                final_e_ext: None,
                final_e_ani: None,
                final_e_dmi: None,
                final_e_rotated_dmi: None,
                final_e_total: None,
                artifact_dir: ".".to_string(),
            }),
            live_state: None,
            coupled_checkpoint: None,
            latest_scalar_row: None,
            latest_fields: None,
            replace_latest_fields: false,
            field_generation: None,
            preview_fields: None,
            clear_preview_cache: false,
            engine_log: None,
            solver_profile: None,
            fem_mesh: None,
        };

        let stale = sync_current_live_snapshot(
            State(state.clone()),
            Json(build_stale_request()),
        )
        .await;

        assert_eq!(
            stale.expect_err("full stale session snapshot must be rejected").status,
            StatusCode::CONFLICT
        );
        assert!(
            state.get_live_session(&first.session_id).is_none(),
            "replaced session A must remain absent from live_sessions"
        );
        assert!(
            state.bound_session.current_live_state.read().await.is_none(),
            "bound_session must not be populated with replaced session A"
        );
        assert_eq!(
            state
                .current_live_session()
                .current_live_state
                .read()
                .await
                .as_ref()
                .map(|snapshot| snapshot.session.session_id.as_str()),
            Some(replacement.session_id.as_str())
        );
        assert_eq!(
            replacement_ctx.current_display_selection.read().await.revision,
            7
        );

        let app = crate::router_v2::build_v2_app(state.clone());
        let list_resp = app
            .clone()
            .oneshot(
                axum::http::Request::get("/v2/sessions")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list_resp.status(), StatusCode::OK);
        let list_bytes = axum::body::to_bytes(list_resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let list_json: serde_json::Value = serde_json::from_slice(&list_bytes).unwrap();
        let listed_ids: Vec<&str> = list_json["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|s| s["session_id"].as_str())
            .collect();
        assert!(
            !listed_ids.contains(&first.session_id.as_str()),
            "GET /v2/sessions must not contain replaced session A: {listed_ids:?}"
        );
        assert!(
            listed_ids.contains(&replacement.session_id.as_str()),
            "GET /v2/sessions must contain replacement session B: {listed_ids:?}"
        );

        // Now delete the remaining replacement session so live_sessions is empty.
        let del_resp = app
            .clone()
            .oneshot(
                axum::http::Request::delete(format!("/v2/sessions/{}", replacement.session_id))
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(del_resp.status(), StatusCode::NO_CONTENT);
        assert!(state.all_live_sessions().is_empty());

        // Even with live_sessions empty, a delayed full snapshot for retired session A
        // MUST STILL be rejected with 409 because A is in retired_session_ids!
        let stale_after_empty = sync_current_live_snapshot(
            State(state.clone()),
            Json(build_stale_request()),
        )
        .await;
        assert_eq!(
            stale_after_empty
                .expect_err("delayed full snapshot for retired session A must still fail with 409 when registry is empty")
                .status,
            StatusCode::CONFLICT
        );

        // By contrast, a brand-new CLI runner publishing a fresh session ID B
        // succeeds (200) and registers cleanly on the empty running API!
        let fresh_runner_id = "fresh-cli-runner-session-b".to_string();
        let mut fresh_manifest = first_snapshot.session.clone();
        fresh_manifest.session_id = fresh_runner_id.clone();
        fresh_manifest.run_id = format!("run-{fresh_runner_id}");
        let fresh_runner_req = CurrentLiveSnapshotRequest {
            frozen_spins_runtime_status: None,
            session_id: fresh_runner_id.clone(),
            session: Some(fresh_manifest),
            session_status: Some("running".to_string()),
            metadata: Some(json!({ "source": "fresh-cli-runner" })),
            mesh_workspace: None,
            stage_execution: None,
            simulation_preparation: None,
            run: None,
            live_state: None,
            coupled_checkpoint: None,
            latest_scalar_row: None,
            latest_fields: None,
            replace_latest_fields: false,
            field_generation: None,
            preview_fields: None,
            clear_preview_cache: false,
            engine_log: None,
            solver_profile: None,
            fem_mesh: None,
        };
        let fresh_resp = sync_current_live_snapshot(
            State(state.clone()),
            Json(fresh_runner_req),
        )
        .await
        .expect("fresh runner with new session ID B must bootstrap cleanly after deleting all sessions");
        assert_eq!(fresh_resp.0["status"], "ok");
        assert!(
            state.get_live_session(&fresh_runner_id).is_some(),
            "fresh runner session B must be registered in live_sessions"
        );
        assert_eq!(
            state.current_session_id().as_deref(),
            Some(fresh_runner_id.as_str())
        );
    }

    #[tokio::test]
    async fn admitted_runner_publication_blocks_scratch_replacement_until_send() {
        let state = crate::router_v2::tests::test_app_state();
        let (_, Json(first)) = crate::router_v2::handlers::sessions::create(
            State(state.clone()),
            Json(crate::schemas::sessions::CreateSessionRequest {
                name: "First".to_string(),
                backend: "fdm".to_string(),
                device: "cpu".to_string(),
                precision: "double".to_string(),
                replace_current: false,
                replace_session_id: None,
                replace_session_epoch: None,
                replace_session_scope: None,
                create_new_slot: false,
                output_storage: None,
                gpu_selection: None,
            }),
        )
        .await
        .expect("first session must be created");
        let first_ctx = state
            .get_live_session(&first.session_id)
            .expect("first session registered");
        let first_state = state.with_live_session(first_ctx.clone());
        let hook = crate::types::CurrentLiveRealtimeBeforeSendHook {
            admitted: Arc::new(tokio::sync::Notify::new()),
            resume: Arc::new(tokio::sync::Notify::new()),
        };
        *state.current_live_realtime_before_send_hook.lock().await = Some(hook.clone());
        let mut first_events = first_ctx.current_live_realtime_events.subscribe();

        let scope_header = {
            let current = first_ctx.current_live_state.read().await;
            current_live_publisher_scope_header(
                &first_state,
                current.as_ref().expect("current session"),
            )
        };
        let runner_state = first_state.clone();
        let runner_session_id = first.session_id.clone();
        let runner = tokio::spawn(async move {
            use tower::ServiceExt;
            let app = Router::new()
                .route("/snapshot", post(sync_current_live_snapshot))
                .route_layer(axum::middleware::from_fn(
                    router_v2::middleware::session_scope::session_scope_middleware,
                ))
                .with_state(runner_state);
            let body = json!({
                "session_id": runner_session_id,
                "live_state": {
                    "status": "completed",
                    "updated_at_unix_ms": 1234,
                    "latest_step": {
                        "kind": "physical_observation",
                        "step": 1,
                        "time": 1.0e-12,
                        "dt": 1.0e-15,
                        "e_ex": 0.0,
                        "e_demag": 0.0,
                        "e_ext": 0.0,
                        "e_ani": 0.0,
                        "e_dmi": 0.0,
                        "e_total": 0.0,
                        "max_dm_dt": 0.0,
                        "max_h_eff": 0.0,
                        "max_h_demag": 0.0,
                        "max_torque_Apm": 0.0,
                        "max_torque_T": 0.0,
                        "wall_time_ns": 0,
                        "grid": [1, 1, 1],
                        "magnetization": [0.0, 0.0, 1.0],
                        "finished": true
                    }
                },
                "latest_fields": {
                    "H_eff": {
                        "values": [[0.0, 1.0, 0.0]],
                        "layout": { "grid_cells": [1, 1, 1] }
                    }
                },
                "replace_latest_fields": true,
                "field_generation": { "run_id": "runner-test", "sequence": 1 },
                "clear_preview_cache": true,
            });
            let response = app.oneshot(axum::http::Request::post("/snapshot")
                .header(CONTENT_TYPE, "application/json")
                .header(router_v2::middleware::session_scope::HEADER_NAME, scope_header)
                .body(axum::body::Body::from(serde_json::to_vec(&body).expect("request JSON")))
                .expect("scoped runner request"))
                .await;
            if let Ok(response) = response.as_ref() {
                assert_eq!(response.status(), StatusCode::OK);
            }
            response
        });
        tokio::time::timeout(std::time::Duration::from_secs(1), hook.admitted.notified())
            .await
            .expect("runner must pause after publication admission");

        let replacement_state = state.clone();
        let replacement = tokio::spawn(async move {
            crate::router_v2::handlers::sessions::create(
                State(replacement_state),
                Json(crate::schemas::sessions::CreateSessionRequest {
                    name: "Replacement".to_string(),
                    backend: "fem".to_string(),
                    device: "cpu".to_string(),
                    precision: "double".to_string(),
                    replace_current: true,
                    replace_session_id: None,
                    replace_session_epoch: None,
                    replace_session_scope: None,
                    create_new_slot: false,
                    output_storage: None,
                    gpu_selection: None,
                }),
            )
            .await
        });
        tokio::task::yield_now().await;
        assert!(
            !replacement.is_finished(),
            "scratch replacement must wait for the admitted runner publication"
        );

        hook.resume.notify_one();
        let _ = runner
            .await
            .expect("runner task must complete")
            .expect("runner publication must be accepted");
        let (_, Json(replacement)) = replacement
            .await
            .expect("replacement task must complete")
            .expect("replacement must be created");

        let runner_event =
            tokio::time::timeout(std::time::Duration::from_millis(100), first_events.recv())
                .await
                .expect("runner must publish before replacement")
                .expect("realtime channel must remain open");
        let runner_event: LiveRealtimeServerEvent =
            serde_json::from_str(&runner_event.json).expect("runner event must serialize");
        assert!(matches!(
            runner_event,
            LiveRealtimeServerEvent::ResourceBatchChanged { ref session_id, .. }
                if session_id == &first.session_id
        ));
        let replacement_ctx = state
            .get_live_session(&replacement.session_id)
            .expect("replacement session registered");
        let replay = replacement_ctx.current_live_realtime_replay.lock().await;
        assert!(
            !replay.is_empty(),
            "replacement must publish its initial realtime invalidation"
        );
        assert!(replay.iter().all(|record| {
            matches!(
                serde_json::from_str::<LiveRealtimeServerEvent>(&record.json),
                Ok(LiveRealtimeServerEvent::ResourceBatchChanged { ref session_id, .. })
                    if session_id == &replacement.session_id
            )
        }));
    }
}

#[cfg(test)]
fn current_live_realtime_event_coalesce_window_ms(event: &LiveRealtimeServerEvent) -> Option<u32> {
    if let LiveRealtimeServerEvent::ResourceBatchChanged { payload, .. } = event {
        if payload.changes.iter().any(|change| {
            matches!(
                change.resource,
                RealtimeResourceName::Commands
                    | RealtimeResourceName::Stages
                    | RealtimeResourceName::Simulation
            )
        }) {
            return None;
        }
        if payload.coalesced && payload.window_ms > 0 {
            return Some(payload.window_ms);
        }
    }
    None
}

async fn publish_current_live_realtime_event(
    state: &AppState,
    event: LiveRealtimeServerEvent,
) -> Result<(), ApiError> {
    #[cfg(test)]
    pause_current_live_realtime_before_send(state).await;
    publish_current_live_realtime_event_with_parts(
        &state.current_live_realtime_events,
        &state.current_live_realtime_replay,
        &state.current_live_realtime_policy,
        event,
    )
    .await
}

#[cfg(test)]
async fn pause_current_live_realtime_before_send(state: &AppState) {
    let hook = state
        .current_live_realtime_before_send_hook
        .lock()
        .await
        .take();
    if let Some(hook) = hook {
        hook.admitted.notify_one();
        hook.resume.notified().await;
    }
}

async fn publish_current_live_realtime_event_with_parts(
    events: &broadcast::Sender<CurrentLiveRealtimeEvent>,
    replay: &Arc<Mutex<VecDeque<CurrentLiveRealtimeEvent>>>,
    policy: &Arc<RwLock<CurrentLiveRealtimePolicyState>>,
    event: LiveRealtimeServerEvent,
) -> Result<(), ApiError> {
    let json = serde_json::to_string(&event).map_err(|error| {
        ApiError::internal(format!("failed to serialize realtime event: {error}"))
    })?;
    let record = CurrentLiveRealtimeEvent {
        seq: event.seq(),
        json,
    };
    {
        let replay_capacity = policy.read().await.effective.ws_replay_capacity as usize;
        let mut replay = replay.lock().await;
        replay.push_back(record.clone());
        while replay.len() > replay_capacity {
            replay.pop_front();
        }
    }
    let _ = events.send(record);
    Ok(())
}

pub(crate) async fn publish_current_live_script_invalidation(
    state: &AppState,
    session_id: String,
    run_id: Option<String>,
    script_revision: u64,
) -> Result<(), ApiError> {
    publish_current_live_realtime_resource_changes(
        state,
        session_id,
        run_id,
        vec![RealtimeResourceChange {
            resource: RealtimeResourceName::Script,
            revision: script_revision,
            resource_id: None,
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: None,
            recommended_fetch: Some("/v2/sessions/current/model/script".to_string()),
        }],
        false,
        0,
    )
    .await
}

pub(crate) async fn publish_current_live_realtime_batch_changed(
    state: &AppState,
    realtime_state: &CurrentLiveRealtimeState,
    coalesced: bool,
    window_ms: u32,
) -> Result<(), ApiError> {
    publish_current_live_realtime_resource_changes(
        state,
        realtime_state.session_id.clone(),
        realtime_state.run_id.clone(),
        current_live_realtime_changes(realtime_state),
        coalesced,
        window_ms,
    )
    .await
}

fn current_live_frame_changes(
    realtime_state: &CurrentLiveRealtimeState,
    previous_revisions: Option<&RealtimeResourceRevisionMap>,
    previous: Option<&SessionStateResponse>,
    next: &SessionStateResponse,
) -> Vec<RealtimeResourceChange> {
    let mut changes = current_live_realtime_changes_since(realtime_state, previous_revisions);
    // Texture revisions have their own session-scoped listener, independent of
    // solver frames. Avoid enqueuing a second notification in the lifecycle lane.
    changes.retain(|change| !matches!(change.resource, RealtimeResourceName::LiveTextures));
    // Materializing a script can enable Compute without changing the command
    // ledger or the stage list. Notify the same resource that the toolbar reads.
    if previous.is_some_and(|prior| {
        effective_runtime_status_code(prior) != effective_runtime_status_code(next)
    }) {
        changes.push(RealtimeResourceChange {
            resource: RealtimeResourceName::Simulation,
            resource_id: Some("solver-status".to_string()),
            revision: next.state_version,
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: None,
            recommended_fetch: Some("/v2/sessions/current/simulation/solver/status".to_string()),
        });
    }
    changes
}

pub(crate) async fn publish_current_live_realtime_resource_changes(
    state: &AppState,
    session_id: String,
    run_id: Option<String>,
    changes: Vec<RealtimeResourceChange>,
    coalesced: bool,
    window_ms: u32,
) -> Result<(), ApiError> {
    let policy = state
        .current_live_realtime_policy
        .read()
        .await
        .effective
        .clone();
    let changes = filter_realtime_changes_for_policy(changes, &policy);
    if changes.is_empty() {
        return Ok(());
    }
    for (batch_changes, batch_coalesced, batch_window_ms) in
        split_realtime_changes_for_qos(changes, coalesced, window_ms, &policy)
    {
        if batch_coalesced && batch_window_ms > 0 {
            queue_current_live_realtime_resource_batch(
                state,
                session_id.clone(),
                run_id.clone(),
                batch_changes,
                batch_window_ms,
            )
            .await?;
        } else {
            publish_current_live_realtime_resource_changes_unsplit(
                state,
                session_id.clone(),
                run_id.clone(),
                batch_changes,
                batch_coalesced,
                batch_window_ms,
            )
            .await?;
        }
    }

    Ok(())
}

async fn queue_current_live_realtime_resource_batch(
    state: &AppState,
    session_id: String,
    run_id: Option<String>,
    changes: Vec<RealtimeResourceChange>,
    window_ms: u32,
) -> Result<(), ApiError> {
    if changes.is_empty() {
        return Ok(());
    }

    let key = realtime_coalesced_batch_key(&changes);
    let should_spawn = {
        let mut pending_batches = state.current_live_realtime_pending_batches.lock().await;
        if let Some(pending) = pending_batches.get_mut(&key) {
            pending.session_id = session_id;
            pending.run_id = run_id;
            pending.window_ms = window_ms;
            merge_realtime_resource_changes(&mut pending.changes, changes);
            false
        } else {
            pending_batches.insert(
                key.clone(),
                CurrentLiveRealtimePendingBatch {
                    session_id,
                    run_id,
                    changes,
                    window_ms,
                },
            );
            true
        }
    };

    if should_spawn {
        let session_transition = state.current_live_session_transition.clone();
        let pending_batches = state.current_live_realtime_pending_batches.clone();
        let events = state.current_live_realtime_events.clone();
        let replay = state.current_live_realtime_replay.clone();
        let next_seq = state.current_live_realtime_next_seq.clone();
        let policy = state.current_live_realtime_policy.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(u64::from(window_ms))).await;
            let _session_transition = session_transition.lock().await;
            let Some(pending) = pending_batches.lock().await.remove(&key) else {
                return;
            };

            let effective_policy = policy.read().await.effective.clone();
            let changes = filter_realtime_changes_for_policy(pending.changes, &effective_policy);
            if changes.is_empty() {
                return;
            }

            let seq = next_seq.fetch_add(1, Ordering::Relaxed).saturating_add(1);
            let event = LiveRealtimeServerEvent::ResourceBatchChanged {
                seq,
                ts: realtime_timestamp_now(),
                session_id: pending.session_id,
                run_id: pending.run_id,
                contract_version: current_live_realtime_contract_version().to_string(),
                payload: ResourceBatchChangedPayload {
                    changes,
                    coalesced: true,
                    window_ms: pending.window_ms,
                },
            };
            let _ =
                publish_current_live_realtime_event_with_parts(&events, &replay, &policy, event)
                    .await;
        });
    }

    Ok(())
}

fn realtime_coalesced_batch_key(changes: &[RealtimeResourceChange]) -> String {
    let lane = changes
        .first()
        .map(realtime_qos_lane)
        .unwrap_or(RealtimeQosLane::Lifecycle);
    match lane {
        RealtimeQosLane::Immediate => "immediate",
        RealtimeQosLane::Lifecycle => "lifecycle",
        RealtimeQosLane::DiagnosticsSummary => "diagnostics_summary",
        RealtimeQosLane::ScalarRows => "scalar_rows",
        RealtimeQosLane::FieldSamples => "field_samples",
    }
    .to_string()
}

fn merge_realtime_resource_changes(
    target: &mut Vec<RealtimeResourceChange>,
    changes: Vec<RealtimeResourceChange>,
) {
    for change in changes {
        let key = realtime_resource_change_merge_key(&change);
        if let Some(existing) = target
            .iter_mut()
            .find(|candidate| realtime_resource_change_merge_key(candidate) == key)
        {
            if change.revision >= existing.revision {
                *existing = change;
            }
        } else {
            target.push(change);
        }
    }
}

fn realtime_resource_change_merge_key(change: &RealtimeResourceChange) -> String {
    format!(
        "{:?}|{}|{}|{}",
        change.resource,
        change.resource_id.as_deref().unwrap_or_default(),
        change.quantity_ids.join(","),
        change.recommended_fetch.as_deref().unwrap_or_default()
    )
}

async fn publish_current_live_realtime_resource_changes_unsplit(
    state: &AppState,
    session_id: String,
    run_id: Option<String>,
    changes: Vec<RealtimeResourceChange>,
    coalesced: bool,
    window_ms: u32,
) -> Result<(), ApiError> {
    if changes.is_empty() {
        return Ok(());
    }

    let seq = state
        .current_live_realtime_next_seq
        .fetch_add(1, Ordering::Relaxed)
        .saturating_add(1);
    publish_current_live_realtime_event(
        state,
        LiveRealtimeServerEvent::ResourceBatchChanged {
            seq,
            ts: realtime_timestamp_now(),
            session_id,
            run_id,
            contract_version: current_live_realtime_contract_version().to_string(),
            payload: ResourceBatchChangedPayload {
                changes,
                coalesced,
                window_ms,
            },
        },
    )
    .await
}

async fn publish_current_live_realtime_scalar_sample_now(
    state: &AppState,
    sample: PendingRealtimeScalarSample,
) -> Result<(), ApiError> {
    let row = serde_json::to_value(sample.row).map_err(|error| {
        ApiError::internal(format!("failed to serialize scalar sample row: {error}"))
    })?;
    let seq = state
        .current_live_realtime_next_seq
        .fetch_add(1, Ordering::Relaxed)
        .saturating_add(1);
    publish_current_live_realtime_event(
        state,
        LiveRealtimeServerEvent::ScalarSample {
            seq,
            ts: realtime_timestamp_now(),
            session_id: sample.session_id,
            run_id: sample.run_id,
            contract_version: current_live_realtime_contract_version().to_string(),
            payload: ScalarSamplePayload {
                revision: sample.revision,
                row,
            },
        },
    )
    .await
}

pub(crate) async fn queue_current_live_realtime_scalar_sample(
    state: &AppState,
    sample: PendingRealtimeScalarSample,
) -> Result<(), ApiError> {
    let policy = state
        .current_live_realtime_policy
        .read()
        .await
        .effective
        .clone();
    if !policy.scalar_sample_enabled {
        state
            .current_live_realtime_scalar_sample_qos
            .lock()
            .await
            .clear();
        return Ok(());
    }

    let action = state
        .current_live_realtime_scalar_sample_qos
        .lock()
        .await
        .admit(
            sample,
            tokio::time::Instant::now(),
            policy.scalar_telemetry_publish_ms,
        );
    match action {
        ScalarSampleQosAction::Publish(sample) => {
            publish_current_live_realtime_scalar_sample_now(state, sample).await
        }
        ScalarSampleQosAction::Schedule { generation, delay } => {
            spawn_current_live_realtime_scalar_sample_flush(state.clone(), generation, delay);
            Ok(())
        }
        ScalarSampleQosAction::Pending => Ok(()),
    }
}

fn spawn_current_live_realtime_scalar_sample_flush(
    state: AppState,
    generation: u64,
    initial_delay: Duration,
) {
    tokio::spawn(async move {
        let mut delay = initial_delay;
        loop {
            tokio::time::sleep(delay).await;
            let _session_transition = state.current_live_session_transition.lock().await;
            let policy = state
                .current_live_realtime_policy
                .read()
                .await
                .effective
                .clone();
            if !policy.scalar_sample_enabled {
                let mut qos = state.current_live_realtime_scalar_sample_qos.lock().await;
                if qos.flush_generation == generation {
                    qos.clear();
                }
                return;
            }

            let now = tokio::time::Instant::now();
            let interval = Duration::from_millis(u64::from(policy.scalar_telemetry_publish_ms));
            let (sample, next_delay) = {
                let mut qos = state.current_live_realtime_scalar_sample_qos.lock().await;
                if qos.flush_generation != generation {
                    return;
                }
                let Some(last_published_at) = qos.last_published_at else {
                    qos.clear();
                    return;
                };
                let deadline = last_published_at + interval;
                if now < deadline {
                    (None, Some(deadline.saturating_duration_since(now)))
                } else {
                    let sample = qos.pending.take();
                    if sample.is_some() {
                        qos.last_published_at = Some(now);
                    }
                    qos.flush_generation = qos.flush_generation.wrapping_add(1);
                    (sample, None)
                }
            };

            if let Some(next_delay) = next_delay {
                delay = next_delay;
                continue;
            }
            if let Some(sample) = sample {
                let _ = publish_current_live_realtime_scalar_sample_now(&state, sample).await;
            }
            return;
        }
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RealtimeQosLane {
    Immediate,
    Lifecycle,
    DiagnosticsSummary,
    ScalarRows,
    FieldSamples,
}

fn realtime_qos_lane(change: &RealtimeResourceChange) -> RealtimeQosLane {
    if matches!(
        change.resource,
        RealtimeResourceName::Commands
            | RealtimeResourceName::Stages
            | RealtimeResourceName::Simulation
    ) {
        return RealtimeQosLane::Immediate;
    }

    if (matches!(change.resource, RealtimeResourceName::Fields)
        && change.resource_id.as_deref() == Some("samples"))
        || (matches!(change.resource, RealtimeResourceName::PlanarFields)
            && change.resource_id.as_deref() == Some("field"))
    {
        return RealtimeQosLane::FieldSamples;
    }

    if matches!(change.resource, RealtimeResourceName::Scalars)
        && change.resource_id.as_deref() == Some("table:default:rows")
    {
        return RealtimeQosLane::ScalarRows;
    }

    if matches!(change.resource, RealtimeResourceName::Diagnostics)
        && matches!(change.resource_id.as_deref(), Some("cpu" | "gpu" | "performance"))
    {
        return RealtimeQosLane::DiagnosticsSummary;
    }

    RealtimeQosLane::Lifecycle
}

fn realtime_qos_window_ms(
    lane: RealtimeQosLane,
    lifecycle_window_ms: u32,
    policy: &RealtimeCommunicationPolicy,
) -> u32 {
    match lane {
        RealtimeQosLane::Immediate => 0,
        RealtimeQosLane::Lifecycle => lifecycle_window_ms,
        RealtimeQosLane::DiagnosticsSummary => policy.diagnostics_summary_ms,
        RealtimeQosLane::ScalarRows => policy.table_rows_min_refetch_ms,
        RealtimeQosLane::FieldSamples => policy.field_sample_publish_ms,
    }
}

fn filter_realtime_changes_for_policy(
    changes: Vec<RealtimeResourceChange>,
    policy: &RealtimeCommunicationPolicy,
) -> Vec<RealtimeResourceChange> {
    changes
        .into_iter()
        .filter(|change| realtime_change_allowed_by_policy(change, policy))
        .collect()
}

fn realtime_change_allowed_by_policy(
    change: &RealtimeResourceChange,
    policy: &RealtimeCommunicationPolicy,
) -> bool {
    if matches!(change.resource, RealtimeResourceName::Events) {
        return true;
    }
    if !policy.resource_batch_changed_enabled {
        return false;
    }
    if matches!(
        change.resource,
        RealtimeResourceName::VisualizationClientAcks
    ) {
        return policy.visualization_client_acks_enabled;
    }
    if matches!(
        change.resource,
        RealtimeResourceName::Diagnostics | RealtimeResourceName::Logs
    ) {
        return policy.diagnostics_enabled;
    }
    match realtime_qos_lane(change) {
        RealtimeQosLane::Immediate | RealtimeQosLane::Lifecycle => policy.lifecycle_events_enabled,
        RealtimeQosLane::DiagnosticsSummary => policy.diagnostics_enabled,
        RealtimeQosLane::ScalarRows => policy.scalar_table_rows_enabled,
        RealtimeQosLane::FieldSamples => policy.field_samples_enabled,
    }
}

fn split_realtime_changes_for_qos(
    changes: Vec<RealtimeResourceChange>,
    coalesced: bool,
    window_ms: u32,
    policy: &RealtimeCommunicationPolicy,
) -> Vec<(Vec<RealtimeResourceChange>, bool, u32)> {
    if changes.is_empty() {
        return Vec::new();
    }
    if !coalesced || window_ms == 0 {
        return vec![(changes, coalesced, window_ms)];
    }

    let mut immediate_changes = Vec::new();
    let mut lifecycle_changes = Vec::new();
    let mut diagnostics_summary_changes = Vec::new();
    let mut scalar_row_changes = Vec::new();
    let mut field_sample_changes = Vec::new();
    for change in changes {
        match realtime_qos_lane(&change) {
            RealtimeQosLane::Immediate => immediate_changes.push(change),
            RealtimeQosLane::Lifecycle => lifecycle_changes.push(change),
            RealtimeQosLane::DiagnosticsSummary => diagnostics_summary_changes.push(change),
            RealtimeQosLane::ScalarRows => scalar_row_changes.push(change),
            RealtimeQosLane::FieldSamples => field_sample_changes.push(change),
        }
    }

    let mut batches = Vec::with_capacity(5);
    if !immediate_changes.is_empty() {
        batches.push((immediate_changes, false, 0));
    }
    if !lifecycle_changes.is_empty() {
        batches.push((
            lifecycle_changes,
            true,
            realtime_qos_window_ms(RealtimeQosLane::Lifecycle, window_ms, policy),
        ));
    }
    if !diagnostics_summary_changes.is_empty() {
        batches.push((
            diagnostics_summary_changes,
            true,
            realtime_qos_window_ms(RealtimeQosLane::DiagnosticsSummary, window_ms, policy),
        ));
    }
    if !scalar_row_changes.is_empty() {
        batches.push((
            scalar_row_changes,
            true,
            realtime_qos_window_ms(RealtimeQosLane::ScalarRows, window_ms, policy),
        ));
    }
    if !field_sample_changes.is_empty() {
        batches.push((
            field_sample_changes,
            true,
            realtime_qos_window_ms(RealtimeQosLane::FieldSamples, window_ms, policy),
        ));
    }
    batches
}

fn parse_texture_projection_mode(value: &str) -> TextureProjectionMode {
    match value.trim().to_ascii_lowercase().as_str() {
        "object_local" => TextureProjectionMode::ObjectLocal,
        "planar_xy" => TextureProjectionMode::PlanarXy,
        "planar_xz" => TextureProjectionMode::PlanarXz,
        "planar_yz" => TextureProjectionMode::PlanarYz,
        other => {
            eprintln!(
                "[fullmag-api][mag-texture] unknown projection {:?}, falling back to object_local",
                other
            );
            TextureProjectionMode::ObjectLocal
        }
    }
}

fn build_api_runtime() -> std::io::Result<tokio::runtime::Runtime> {
    // The API's accepted execution paths compose large mesh, receipt, and
    // session projection futures. Reserve headroom on their Tokio workers
    // while continuing to honor a larger operator-supplied stack size.
    const MIN_API_WORKER_STACK_BYTES: usize = 8 * 1024 * 1024;
    let requested_stack_bytes = std::env::var("RUST_MIN_STACK")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or_default();
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(MIN_API_WORKER_STACK_BYTES.max(requested_stack_bytes))
        .build()
}

fn run_api_server() {
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new("recover-modal-publication"))
    {
        if let Err(error) = accepted_study_worker::recovered_modal_publication::run_cli_from_args(
            std::env::args_os().skip(2),
        ) {
            eprintln!("fullmag-api recover-modal-publication failed: {error:#}");
            std::process::exit(1);
        }
        return;
    }
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new("export-modal-zarr"))
    {
        if let Err(error) = export_modal_zarr::run_cli_from_args(std::env::args_os().skip(2)) {
            eprintln!("fullmag-api export-modal-zarr failed: {error:#}");
            std::process::exit(1);
        }
        return;
    }
    build_api_runtime()
        .expect("failed to build the Fullmag API runtime")
        .block_on(serve_api());
}

#[cfg(all(test, target_os = "linux"))]
mod api_runtime_tests {
    #[test]
    fn production_api_worker_has_stack_headroom_for_accepted_commands() {
        let runtime = super::build_api_runtime().expect("build the production API runtime");
        let stack_size = runtime.block_on(async {
            tokio::spawn(async {
                let mut attributes = std::mem::MaybeUninit::uninit();
                let mut stack_size = 0;
                // SAFETY: pthread_getattr_np initializes the provided attributes
                // on success. Both following calls use the live attributes.
                unsafe {
                    let result =
                        libc::pthread_getattr_np(libc::pthread_self(), attributes.as_mut_ptr());
                    assert_eq!(result, 0, "read the Tokio worker attributes");
                    let mut attributes = attributes.assume_init();
                    let read = libc::pthread_attr_getstacksize(&attributes, &mut stack_size);
                    let destroy = libc::pthread_attr_destroy(&mut attributes);
                    assert_eq!(read, 0, "read the Tokio worker stack size");
                    assert_eq!(destroy, 0, "destroy the worker attributes");
                }
                stack_size
            })
            .await
            .expect("measure stack on the worker")
        });
        assert!(
            stack_size >= 8 * 1024 * 1024,
            "API worker stack is {stack_size} bytes"
        );
    }
}

async fn serve_api() {
    fullmag_build_info::print_startup_stamp();
    if std::env::args().any(|arg| arg == "--print-openapi-v2") {
        println!(
            "{}",
            serde_json::to_string_pretty(&openapi_v2::openapi_json())
                .expect("OpenAPI v2 document should serialize to JSON")
        );
        return;
    }

    tracing_subscriber::fmt()
        .with_env_filter(log_filter(
            std::env::var("RUST_LOG").ok().as_deref(),
            feature_flags::env_flag("FULLMAG_VERBOSE_API_SYNC_LOGS"),
        ))
        .init();

    let bootstrap_started = std::time::Instant::now();
    let port: u16 = std::env::var("FULLMAG_API_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8081);
    let bind_ip = match std::env::var("FULLMAG_API_BIND_IP") {
        Ok(value) => value
            .parse::<IpAddr>()
            .expect("FULLMAG_API_BIND_IP must be a valid IP address"),
        Err(std::env::VarError::NotPresent) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        Err(error) => panic!("reading FULLMAG_API_BIND_IP failed: {error}"),
    };
    let api_auth_token = match router_v2::middleware::auth::api_auth_token_from_environment_or_file()
    {
        Ok(token) => token,
        Err(error) => {
            eprintln!("[fullmag-api] startup auth configuration error: {error}");
            std::process::exit(1);
        }
    };
    let server_config =
        match server_mode::ServerRuntimeConfig::from_env_and_bind(bind_ip, api_auth_token.is_some())
        {
            Ok(config) => config,
            Err(error) => {
                eprintln!("[fullmag-api] startup configuration error: {error}");
                std::process::exit(1);
            }
        };
    let mcp_runtime_config =
        match agent_control::config::McpRuntimeConfig::from_env_and_server(&server_config) {
            Ok(config) => config,
            Err(error) => {
                eprintln!("[fullmag-api] startup MCP configuration error: {error}");
                std::process::exit(1);
            }
        };
    if let Err(error) = data_root::DataRootPolicy::resolve_hpc_safe_state_dirs(&server_config) {
        eprintln!("[fullmag-api] startup state directory error: {error}");
        std::process::exit(1);
    }

    eprintln!("[fullmag-api] bootstrap phase=runtime_state state=start elapsed_ms=0");
    let repo_root = repo_root();
    let runtime_state_root = crate::script::state_root(&repo_root).unwrap_or_else(|error| {
        tracing::error!("Cannot initialize runtime state: {error}");
        std::process::exit(1);
    });
    eprintln!(
        "[fullmag-api] bootstrap phase=runtime_state state=complete elapsed_ms={}",
        bootstrap_started.elapsed().as_millis()
    );
    let current_workspace_root = runtime_state_root.join("local-live").join("current");
    let current_command_journal_store_root =
        runtime_state_root.join("local-live").join("session-store");
    let data_root_policy =
        match data_root::DataRootPolicy::from_env(&server_config, &current_workspace_root) {
            Ok(policy) => Arc::new(policy),
            Err(error) => {
                eprintln!("[fullmag-api] startup data root configuration error: {error}");
                std::process::exit(1);
            }
        };
    let submit_store_root = remote_runtime_store::resolve(
        &repo_root,
        &runtime_state_root,
        &data_root_policy,
        std::env::var_os("FULLMAG_RUNTIME_SERVICE_CONFIG").as_deref().map(std::path::Path::new),
    ).unwrap_or_else(|error| {
        eprintln!("[fullmag-api] startup runtime storage configuration error: {error:#}");
        std::process::exit(1);
    });
    session_files::cleanup_stale_upload_artifacts(&data_root_policy);
    router_v2::handlers::persistence::server_projects::cleanup_expired_server_project_staging(
        &data_root_policy,
    );
    let static_web_root = if server_config.static_ui_enabled {
        resolve_static_web_root(&repo_root)
    } else {
        None
    };

    let feature_flags = FeatureFlags::resolve();
    if feature_flags.any_active() {
        eprintln!(
            "[fullmag-api] FEATURE FLAGS active: {}",
            feature_flags.summary()
        );
    }

    eprintln!(
        "[fullmag-api] bootstrap phase=app_state state=start elapsed_ms={}",
        bootstrap_started.elapsed().as_millis()
    );
    #[cfg(test)]
    let shared_realtime_hook = Arc::new(tokio::sync::Mutex::new(None));
    #[cfg(test)]
    let bound_session = Arc::new(crate::types::LiveSessionContext::new_with_shared_hook(
        256,
        0,
        shared_realtime_hook.clone(),
    ));
    #[cfg(not(test))]
    let bound_session = Arc::new(crate::types::LiveSessionContext::new(256, 0));
    let script_authoring_pin = std::env::var(compute_operator_env::SCRIPT_AUTHORING_PIN_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(Arc::<str>::from);
    let docker_dev_browser_script_authoring = script_authoring_pin.is_none()
        && std::env::var("FULLMAG_DOCKER_ROLE").ok().as_deref() == Some("backend")
        && std::env::var("FULLMAG_BUILD_CONTROL_VOLUME")
            .ok()
            .is_some_and(|value| !value.trim().is_empty());
    let state = Arc::new(AppState {
        api_started_at: bootstrap_started,
        server_config,
        data_root_policy,
        development_admission: Default::default(),
        development_restored_authoring: Default::default(),
        development_backend: router_v2::handlers::platform::development_backend::DevelopmentBackendConfig::from_environment(),
        development_restart_transport: router_v2::handlers::platform::development_transport::DevelopmentRestartTransportConfig::from_environment(),
        development_consumer_readiness: Default::default(),
        local_compute_operator_token: router_v2::middleware::compute_operator_auth::local_compute_operator_token_from_environment().map(Arc::<str>::from),
        script_authoring_pin,
        docker_dev_browser_script_authoring,
        gpu_reservations: fullmag_runner::gpu_reservations::GpuReservationRegistry::open_default(),
        repo_root: repo_root.clone(),
        submit_store_root,
        readonly_result_archive: readonly_result_archive::ReadonlyResultArchive::from_environment()
            .expect("read-only result archive configuration must be valid"),
        submit_backlog_limit: run_intent_persistence::configured_submit_backlog_limit()
            .expect("accepted run backlog limit configuration must be valid"),
        current_workspace_root,
        script_save_locks: Arc::new(std::sync::Mutex::new(HashMap::new())),
        workspace_db_path_override: None,
        current_command_journal_store_root: Some(current_command_journal_store_root),
        session_previews: Default::default(),
        request_scope_instance_id: router_v2::middleware::version::instance_id().to_string(),
        feature_flags,
        quantity_data_plane: Arc::new(crate::quantity_data_plane::QuantityDataPlaneStore::new()),
        fdm_bloch_jobs: Default::default(),
        live_sessions: Arc::new(std::sync::RwLock::new(HashMap::new())),
        retired_session_ids: Arc::new(std::sync::RwLock::new(std::collections::HashSet::new())),
        session_registry_transition: Arc::new(tokio::sync::Mutex::new(())),
        next_session_epoch: Arc::new(AtomicU64::new(1)),
        current_session_id: Arc::new(std::sync::RwLock::new(None)),
        live_session_projectors: Arc::new(std::sync::Mutex::new(HashMap::new())),
        session_router_cache: Arc::new(std::sync::RwLock::new(HashMap::new())),
        #[cfg(test)]
        current_live_realtime_before_send_hook: shared_realtime_hook,
        #[cfg(test)]
        force_session_projector_for_test: false,
        #[cfg(test)]
        test_gpu_inventory_override: Arc::new(std::sync::Mutex::new(None)),
        #[cfg(test)]
        before_scene_commit_hook: Arc::new(tokio::sync::Mutex::new(None)),
        #[cfg(test)]
        fail_next_replace_after_handoff_for_test: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        #[cfg(test)]
        fail_next_retirement_final_validation_for_test: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        #[cfg(test)]
        fail_next_retirement_sidecar_write_sync_for_test: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        #[cfg(test)]
        fail_next_retirement_sidecar_rollback_for_test: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        #[cfg(test)]
        fail_next_retirement_sidecar_clear_for_test: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        #[cfg(test)]
        after_create_gpu_handoff_hook: Arc::new(tokio::sync::Mutex::new(None)),
        #[cfg(test)]
        after_delete_gpu_release_hook: Arc::new(tokio::sync::Mutex::new(None)),
        #[cfg(test)]
        before_generated_script_refresh_commit_hook: Arc::new(tokio::sync::Mutex::new(None)),
        bound_session,
    });

    // Observe both the supervisor-owned runtime failure fence AND any durable
    // committed live-retirement sidecar BEFORE any startup path can restore
    // workspace state or bind the HTTP listener.
    let (mut runtime_diagnostic_only, mut diagnostic_reason) =
        initialize_startup_admission_fences(&state);
    eprintln!(
        "[fullmag-api] bootstrap phase=app_state state=complete elapsed_ms={}",
        bootstrap_started.elapsed().as_millis()
    );
    if !runtime_diagnostic_only {
        if let Err(error) = isolated_snapshot_restore::restore_before_listen(&state).await {
            eprintln!("[fullmag-api] startup failure phase=isolated-snapshot-restore error={error:#}");
            state.development_admission.latch_runtime_failure(
                "Isolated snapshot initialization failed. API remains available; inspect the backend log for the cause. No task was replayed.",
            );
            runtime_diagnostic_only = true;
            diagnostic_reason = Some("isolated-snapshot-restore-failed");
        }
    }
    if !runtime_diagnostic_only {
        if let Err(error) = development_accepted_restore::restore_before_listen(&state).await {
            eprintln!("[fullmag-api] startup failure phase=accepted-run-restore error={error:#}");
            state.development_admission.latch_runtime_failure(
                "Accepted run initialization failed. API remains available; inspect the backend log for the cause. No task was replayed.",
            );
            runtime_diagnostic_only = true;
            diagnostic_reason = Some("accepted-run-restore-failed");
        }
    }
    if !runtime_diagnostic_only {
        if let Err(error) =
            router_v2::handlers::platform::development_restore_input::restore_before_listen(
                state.as_ref(),
            )
            .await
        {
            eprintln!(
                "[fullmag-api] startup failure phase=development-authoring-restore error={error:#}"
            );
            state.development_admission.latch_runtime_failure(
                "Workspace initialization failed. API remains available; inspect the backend log for the cause. No task was replayed.",
            );
            runtime_diagnostic_only = true;
            diagnostic_reason = Some("development-authoring-restore-failed");
        }
    }

    let (owner_shutdown_tx, owner_shutdown_rx) = tokio::sync::oneshot::channel();
    let owner_control = if runtime_diagnostic_only {
        drop(owner_shutdown_tx);
        None
    } else {
        match development_owner_control::prepare(state.clone(), owner_shutdown_tx) {
            Ok(control) => control,
            Err(error) => {
                eprintln!(
                    "[fullmag-api] startup failure phase=development-owner-prepare error={error:#}"
                );
                state.development_admission.latch_runtime_failure(
                    "Runtime control initialization failed. API remains available; inspect the backend log for the cause. No task was replayed.",
                );
                runtime_diagnostic_only = true;
                diagnostic_reason = Some("development-owner-prepare-failed");
                None
            }
        }
    };

    let addr = SocketAddr::new(bind_ip, port);
    info!(
        %addr,
        server_mode = state.server_config.server_mode.as_str(),
        data_root = %state.data_root_policy.primary_data_root().display(),
        data_root_locked = state.data_root_policy.is_locked(),
        static_ui_enabled = state.server_config.static_ui_enabled,
        "starting fullmag-api"
    );

    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("binding API listener should succeed");
    let owner_control_task = if runtime_diagnostic_only {
        None
    } else if let Some(control) = owner_control {
        match control.start(listener.local_addr().expect("API listener address").port()) {
            Ok(task) => Some(task),
            Err(error) => {
                eprintln!(
                    "[fullmag-api] startup failure phase=development-owner-publish error={error:#}"
                );
                state.development_admission.latch_runtime_failure(
                    "Runtime control publication failed. API remains available; inspect the backend log for the cause. No task was replayed.",
                );
                runtime_diagnostic_only = true;
                diagnostic_reason = Some("development-owner-publish-failed");
                None
            }
        }
    } else {
        None
    };
    if runtime_diagnostic_only {
        eprintln!(
            "[fullmag-api] startup mode=runtime-diagnostic-only reason={}",
            diagnostic_reason.unwrap_or("runtime-failure-fence")
        );
    } else {
        // Register any startup-restored session in the multi-session registry and
        // start its single cancellable projector only after restores, owner
        // preparation, and owner publication have succeeded.
        if let Some(restored_id) = {
            let mut guard = state.current_live_state.write().await;
            if let Some(snapshot) = guard.as_mut() {
                if snapshot.session.session_dir.trim().is_empty()
                    && !snapshot.session.session_id.trim().is_empty()
                {
                    let _ = session_files::ensure_snapshot_has_session_dir(
                        &state.data_root_policy,
                        snapshot,
                    );
                }
                Some(snapshot.session.session_id.clone())
            } else {
                None
            }
        } {
            state.register_or_rekey_live_session(
                None,
                restored_id.clone(),
                state.bound_session.clone(),
                true,
            );
            state.ensure_session_projector(restored_id, state.bound_session.clone());
        }
        state.data_root_policy.seed_workspace_roots_and_scan_async();
        router_v2::handlers::model::script_authoring::disk::spawn_active_script_disk_watcher(
            state.clone(),
        );
        scene_draft::spawn_watcher(state.clone());
    };

    let draft_state = (!runtime_diagnostic_only).then(|| state.clone());
    let (mcp_ingress, mcp_control_handle) = match mcp_runtime_config {
        agent_control::config::McpRuntimeConfig::Off => {
            (agent_control::ingress::McpIngress::Off, None)
        }
        agent_control::config::McpRuntimeConfig::ObserverV1(settings) => {
            let mcp_grants = Arc::new(agent_control::auth::GrantStore::new_observer(
                router_v2::middleware::version::instance_id(),
                settings.gateway_token_sha256,
            ));
            let mcp_audit = Arc::new(agent_control::audit::AuditRing::new());
            let runtime = agent_control::ingress::McpIngressRuntime::new_with_wire_profile(
                state.clone(),
                mcp_grants.clone(),
                mcp_audit.clone(),
                settings.public_port,
                runtime_diagnostic_only,
                settings.wire_profile,
            );
            let handle = if runtime_diagnostic_only {
                None
            } else {
                match agent_control::issuer::bind_and_spawn(
                    state.clone(),
                    mcp_grants,
                    mcp_audit,
                    agent_control::issuer::ControlServerConfig {
                        socket_path: settings.control_socket_path,
                        control_token_sha256: settings.control_token_sha256,
                        #[cfg(test)]
                        allow_self_pid_for_test: false,
                    },
                ) {
                    Ok(handle) => Some(handle),
                    Err(error) => {
                        eprintln!("[fullmag-api] startup MCP control socket error: {error}");
                        std::process::exit(1);
                    }
                }
            };
            (agent_control::ingress::McpIngress::ObserverV1(runtime), handle)
        }
    };
    let app = build_full_api_router_with_mcp(
        state,
        api_auth_token,
        static_web_root.as_deref(),
        runtime_diagnostic_only,
        mcp_ingress,
    );

    let result = axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            // An absent or failed private owner must not stop an ordinary API.
            if owner_shutdown_rx.await.is_err() {
                std::future::pending::<()>().await;
            }
        })
        .await;
    if let Some(mcp_handle) = mcp_control_handle {
        mcp_handle.shutdown().await;
    }
    if let Some(state) = draft_state {
        scene_draft::flush_all(&state).await;
    }
    if let Some(task) = owner_control_task {
        task.abort();
        let _ = task.await;
    }
    result.expect("serving API should succeed");
}

pub(crate) fn build_full_api_router(
    state: Arc<AppState>,
    api_auth_token: Option<Arc<str>>,
    static_web_root: Option<&Path>,
    runtime_diagnostic_only: bool,
) -> Router {
    let cors = router_v2::middleware::cors::cors_layer_for_mode(state.server_config.server_mode);
    build_full_api_router_with_cors(
        state,
        api_auth_token,
        static_web_root,
        runtime_diagnostic_only,
        cors,
    )
}

pub(crate) fn build_full_api_router_with_mcp(
    state: Arc<AppState>,
    api_auth_token: Option<Arc<str>>,
    static_web_root: Option<&Path>,
    runtime_diagnostic_only: bool,
    mcp_ingress: agent_control::ingress::McpIngress,
) -> Router {
    let cors = router_v2::middleware::cors::cors_layer_for_mode(state.server_config.server_mode);
    build_full_api_router_with_cors_and_mcp(
        state,
        api_auth_token,
        static_web_root,
        runtime_diagnostic_only,
        cors,
        mcp_ingress,
    )
}

pub(crate) fn build_full_api_router_with_cors(
    state: Arc<AppState>,
    api_auth_token: Option<Arc<str>>,
    static_web_root: Option<&Path>,
    runtime_diagnostic_only: bool,
    cors: tower_http::cors::CorsLayer,
) -> Router {
    build_full_api_router_with_cors_and_mcp(
        state,
        api_auth_token,
        static_web_root,
        runtime_diagnostic_only,
        cors,
        agent_control::ingress::McpIngress::Off,
    )
}

pub(crate) fn build_full_api_router_with_cors_and_mcp(
    state: Arc<AppState>,
    api_auth_token: Option<Arc<str>>,
    static_web_root: Option<&Path>,
    runtime_diagnostic_only: bool,
    cors: tower_http::cors::CorsLayer,
    mcp_ingress: agent_control::ingress::McpIngress,
) -> Router {
    let app = Router::new()
        .route("/healthz", get(healthz))
        .route("/v2/platform/vision", get(vision))
        // ── Internal runner bridge (not part of the public browser contract) ──
        .route(
            docker_startup::STARTUP_ENDPOINT,
            post(docker_startup::activate_current_live_startup),
        )
        .route(
            "/v1/internal/live/current/display-selection",
            get(read_current_live_display_selection),
        )
        .route(
            "/v1/internal/live/current/snapshot",
            post(sync_current_live_snapshot_with_owner),
        )
        .route(
            "/v2/sessions/current/internal/live/snapshot",
            post(sync_current_live_snapshot_with_owner),
        )
        .route(
            "/v2/sessions/current/internal/live/preparation-receipt",
            post(sync_current_live_preparation_receipt),
        )
        .route(
            "/v2/sessions/current/internal/live/materialize-preparation",
            post(materialize_current_live_preparation),
        )
        .route(
            "/v1/internal/live/current/session",
            post(sync_current_live_session_frame),
        )
        .route(
            "/v1/internal/live/current/runtime",
            post(sync_current_live_runtime_frame),
        )
        .route(
            "/v1/internal/live/current/scalars",
            post(sync_current_live_scalar_frame),
        )
        .route(
            "/v1/internal/live/current/fields",
            post(sync_current_live_field_frame),
        )
        .route(
            "/v1/internal/live/current/heartbeat",
            post(sync_current_live_heartbeat),
        )
        .route(
            "/v1/internal/live/current/control/wait",
            get(wait_current_live_control),
        )
        .route_layer(axum::middleware::from_fn(
            router_v2::middleware::session_scope::session_scope_middleware,
        ))
        // ── Diagnostics / feature flags ───────────────────────────────
        // ── Feature flags (diagnostics) ──────────────────────────────
        .route("/v2/platform/docs/physics", get(list_physics_docs))
        // ── Professional session-scoped API (v2) ───────────────────────
        .merge(router_v2::build_v2_router())
        // ── Non-browser MCP observer protocol (exact /v2/mcp, outside OpenAPI) ──
        .route_service(
            agent_control::ingress::MCP_EXACT_PATH,
            agent_control::ingress::McpRouteService::new(mcp_ingress.clone()),
        )
        .route(
            "/v2/mcp/",
            axum::routing::any(agent_control::ingress::mcp_subpath_not_found),
        )
        .route(
            "/v2/mcp/*rest",
            axum::routing::any(agent_control::ingress::mcp_subpath_not_found),
        );

    let app = merge_live_retirement_routes(maybe_merge_swagger_ui(app), state.clone())
        .layer(DefaultBodyLimit::max(LOCAL_BRIDGE_BODY_LIMIT_BYTES));

    let bearer_auth_state = router_v2::middleware::auth::BearerAuthState {
        expected_token: api_auth_token,
        server_mode: state.server_config.server_mode,
        static_ui_enabled: state.server_config.static_ui_enabled,
        mcp_auth: mcp_ingress.auth_state(),
    };
    let effective_static_web_root = if state.server_config.static_ui_enabled {
        static_web_root
    } else {
        None
    };

    if runtime_diagnostic_only {
        let app =
            attach_static_web_fallback(app.with_state(state.clone()), effective_static_web_root);
        app.layer(axum::middleware::from_fn(
            cold_runtime_diagnostic_only_middleware,
        ))
        .layer(axum::middleware::from_fn_with_state(
            bearer_auth_state,
            router_v2::middleware::auth::bearer_auth_middleware,
        ))
        // Keep the normal request/contract pin behavior for both allowed
        // diagnostic responses and cold-mode rejections. These outer layers
        // also cover /healthz and the fallback service.
        .layer(axum::middleware::from_fn(
            router_v2::middleware::version::contract_version_middleware,
        ))
        .layer(axum::middleware::from_fn(
            router_v2::middleware::request_id::request_id_middleware,
        ))
        .layer(cors)
        .layer(axum::middleware::from_fn_with_state(
            mcp_ingress,
            agent_control::ingress::mcp_outer_ingress_guard_middleware,
        ))
    } else {
        let app_template = attach_static_web_fallback(app, effective_static_web_root);
        router_v2::middleware::session_target::wrap_with_session_target(app_template, state)
            // Enforce x-fullmag-api-instance across ALL routes (including
            // /v1/internal/live/current/snapshot, /v1/internal/live/current/startup,
            // /v1/internal/live/current/retire, /healthz, and /v2/...) BEFORE any
            // handler can mutate state.
            .layer(axum::middleware::from_fn(
                router_v2::middleware::version::contract_version_middleware,
            ))
            .layer(axum::middleware::from_fn_with_state(
                bearer_auth_state,
                router_v2::middleware::auth::bearer_auth_middleware,
            ))
            .layer(axum::middleware::from_fn(
                router_v2::middleware::request_id::request_id_middleware,
            ))
            .layer(cors)
            .layer(axum::middleware::from_fn_with_state(
                mcp_ingress,
                agent_control::ingress::mcp_outer_ingress_guard_middleware,
            ))
    }
}

/// Observe both the supervisor-owned runtime failure fence AND any durable
/// committed live-retirement sidecar BEFORE startup workspace restore or HTTP
/// listener bind.
///
/// - A present/unreadable runtime failure fence selects cold diagnostic-only mode.
/// - A valid `retirement_committed: true` sidecar arms `development_admission`
///   for that exact `operation_id` so normal HTTP mutations and any different
///   `operation_id` return `409` while the host wrapper can still complete the
///   committed retirement retry.
/// - An unreadable/corrupt/ambiguous retirement sidecar latches runtime failure
///   and selects cold diagnostic-only mode (fail closed).
pub(crate) fn initialize_startup_admission_fences(
    state: &AppState,
) -> (bool, Option<&'static str>) {
    if state.development_admission.observe_runtime_failure_fence() {
        return (true, Some("runtime-failure-fence"));
    }
    match live_retirement::restore_pending_retirement_fence_on_startup(state) {
        Ok(Some(operation_id)) => {
            eprintln!(
                "[fullmag-api] startup phase=pending-retirement-fence-restore state=armed operation_id={operation_id}"
            );
            (false, None)
        }
        Ok(None) => (false, None),
        Err(error) => {
            eprintln!(
                "[fullmag-api] startup failure phase=pending-retirement-fence-restore error={error:#}"
            );
            state.development_admission.latch_runtime_failure(
                "Pending retirement recovery state could not be verified. API remains available; inspect the backend log for the cause. No task was replayed.",
            );
            (true, Some("pending-retirement-fence-restore-failed"))
        }
    }
}

/// Compose the production admission layer with the private retirement routes.
///
/// Retirement must be merged after the generic admission layer: the handler
/// acquires its own scoped workspace freeze, so an outer read permit would
/// self-deadlock the write-side acquisition. The route-level session scope and
/// handler-level operator authentication remain part of this shared helper.
fn merge_live_retirement_routes(
    app: Router<Arc<AppState>>,
    state: Arc<AppState>,
) -> Router<Arc<AppState>> {
    let retirement_routes = Router::new()
        .route(
            live_retirement::RETIREMENT_ENDPOINT,
            get(live_retirement::retirement_context)
                .post(live_retirement::retire_current_live),
        )
        .route_layer(axum::middleware::from_fn(
            router_v2::middleware::session_scope::session_scope_middleware,
        ));

    app.layer(axum::middleware::from_fn_with_state(
        state,
        router_v2::middleware::development_admission::mutation_admission_middleware,
    ))
    .merge(retirement_routes)
}

fn attach_static_web_fallback<S: Clone + Send + Sync + 'static>(
    app: Router<S>,
    static_root: Option<&Path>,
) -> Router<S> {
    let Some(static_root) = static_root else {
        return app;
    };
    info!(path = %static_root.display(), "serving built control room");
    app.fallback_service(
        ServeDir::new(static_root)
            .append_index_html_on_directories(true)
            .fallback(ServeFile::new(static_root.join("index.html"))),
    )
}

/// Restrict a cold API to the same health/runtime observations used by its
/// supervisor. All other methods and paths are rejected before route handlers,
/// including the private live-retirement routes merged outside admission.
pub(crate) async fn cold_runtime_diagnostic_only_middleware(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let diagnostic_read = matches!(*request.method(), Method::GET | Method::HEAD)
        && matches!(
            request.uri().path(),
            "/healthz"
                | "/v2/platform/health"
                | "/v2/platform/public-context"
                | "/v2/platform/runtime-context"
                | "/v2/platform/runtime-service"
                | "/v2/platform/openapi.json"
                | "/v2/platform/dsl-schema"
        );
    if diagnostic_read {
        return next.run(request).await;
    }

    let has_body = request
        .headers()
        .get(CONTENT_LENGTH)
        .is_some_and(|value| value.as_bytes() != b"0")
        || request.headers().contains_key(TRANSFER_ENCODING);
    let http1 = matches!(request.version(), Version::HTTP_10 | Version::HTTP_11);
    let mut response = ApiError::with_status_and_code(
        StatusCode::SERVICE_UNAVAILABLE,
        "runtime_unavailable",
        "Runtime startup failed; API diagnostics remain available and execution is disabled.",
    )
    .into_response();
    if has_body && http1 {
        response
            .headers_mut()
            .insert(CONNECTION, HeaderValue::from_static("close"));
    }
    response
}

#[cfg(feature = "swagger-ui")]
fn maybe_merge_swagger_ui(app: Router<Arc<AppState>>) -> Router<Arc<AppState>> {
    app.merge(
        utoipa_swagger_ui::SwaggerUi::new("/v2/platform/docs/swagger")
            .external_url_unchecked("/v2/platform/openapi.json", openapi_v2::openapi_json()),
    )
}

#[cfg(not(feature = "swagger-ui"))]
fn maybe_merge_swagger_ui(app: Router<Arc<AppState>>) -> Router<Arc<AppState>> {
    app.route("/v2/platform/docs/swagger", get(swagger_ui_fallback))
        .route("/v2/platform/docs/swagger/", get(swagger_ui_fallback))
}

#[cfg(not(feature = "swagger-ui"))]
async fn swagger_ui_fallback() -> Html<&'static str> {
    Html(
        r#"<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8">
    <title>Fullmag OpenAPI</title>
  </head>
  <body>
    <p>Swagger UI is not bundled in this build.</p>
    <p><a href="/v2/platform/openapi.json">OpenAPI JSON</a></p>
  </body>
</html>"#,
    )
}

fn resolve_static_web_root(repo_root: &Path) -> Option<PathBuf> {
    if std::env::var("FULLMAG_DISABLE_STATIC_CONTROL_ROOM")
        .map(|value| value == "1")
        .unwrap_or(false)
    {
        return None;
    }

    let candidates = [
        std::env::var_os("FULLMAG_WEB_STATIC_DIR").map(PathBuf::from),
        Some(repo_root.join(".fullmag").join("local").join("web")),
        Some(repo_root.join("apps").join("web").join("out")),
    ];

    candidates
        .into_iter()
        .flatten()
        .find(|path| path.join("index.html").is_file())
}

async fn healthz() -> Response {
    let mut response = Json(HealthResponse {
        status: "ok",
        service: "fullmag-api",
    })
    .into_response();
    router_v2::middleware::version::add_contract_headers(&mut response);
    response
}

async fn vision() -> Json<VisionResponse> {
    Json(VisionResponse {
        north_star:
            "Describe one physical problem and execute it through FDM, FEM, or hybrid plans.",
        modes: ["strict", "extended", "hybrid"],
        runtime_spine: "current-live",
    })
}

pub(crate) fn sample_gpu_telemetry() -> Result<GpuTelemetryResponse, ApiError> {
    let mut command = Command::new("nvidia-smi");
    compute_operator_env::remove_local_compute_operator_token(&mut command);
    let output = command
        .args([
            "--query-gpu=index,name,utilization.gpu,utilization.memory,memory.used,memory.total,temperature.gpu",
            "--format=csv,noheader,nounits",
        ])
        .output()
        .map_err(|error| ApiError::internal(format!("failed to launch nvidia-smi: {error}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let detail = if stderr.is_empty() {
            format!("nvidia-smi exited with status {}", output.status)
        } else {
            stderr
        };
        return Err(ApiError::internal(format!(
            "failed to sample GPU telemetry: {detail}"
        )));
    }

    let stdout = String::from_utf8(output.stdout).map_err(|error| {
        ApiError::internal(format!("nvidia-smi emitted invalid UTF-8: {error}"))
    })?;

    let mut devices = Vec::new();
    for line in stdout.lines().filter(|line| !line.trim().is_empty()) {
        let parts = line.split(',').map(|part| part.trim()).collect::<Vec<_>>();
        if parts.len() != 7 {
            return Err(ApiError::internal(format!(
                "unexpected nvidia-smi output shape: '{line}'"
            )));
        }
        devices.push(GpuTelemetryDevice {
            index: parts[0].parse().map_err(|error| {
                ApiError::internal(format!("failed to parse GPU index from '{line}': {error}"))
            })?,
            name: parts[1].to_string(),
            utilization_gpu_percent: parts[2].parse().map_err(|error| {
                ApiError::internal(format!(
                    "failed to parse GPU utilization from '{line}': {error}"
                ))
            })?,
            utilization_memory_percent: parts[3].parse().map_err(|error| {
                ApiError::internal(format!(
                    "failed to parse GPU memory utilization from '{line}': {error}"
                ))
            })?,
            memory_used_mb: parts[4].parse().map_err(|error| {
                ApiError::internal(format!(
                    "failed to parse GPU memory used from '{line}': {error}"
                ))
            })?,
            memory_total_mb: parts[5].parse().map_err(|error| {
                ApiError::internal(format!(
                    "failed to parse GPU memory total from '{line}': {error}"
                ))
            })?,
            temperature_c: parts[6].parse().ok(),
        });
    }

    Ok(GpuTelemetryResponse {
        status: "available".into(),
        reason: None,
        sample_time_unix_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or(0),
        devices,
    })
}

struct CpuSample {
    idle_ticks: u64,
    total_ticks: u64,
    process_ticks: u64,
}

pub(crate) fn sample_cpu_telemetry() -> Result<crate::types::CpuTelemetryResponse, ApiError> {
    let first = read_cpu_sample()?;
    std::thread::sleep(std::time::Duration::from_millis(100));
    let second = read_cpu_sample()?;
    let total_delta = second.total_ticks.saturating_sub(first.total_ticks);
    if total_delta == 0 {
        return Err(ApiError::internal(
            "CPU telemetry sample had zero elapsed ticks",
        ));
    }
    let idle_delta = second.idle_ticks.saturating_sub(first.idle_ticks);
    let busy_delta = total_delta.saturating_sub(idle_delta);
    let logical_cpus = std::thread::available_parallelism()
        .map(|value| value.get() as u32)
        .unwrap_or(1);
    let process_delta = second.process_ticks.saturating_sub(first.process_ticks);
    let utilization_cpu_percent =
        (busy_delta as f64 / total_delta as f64 * 100.0).clamp(0.0, 100.0);
    let process_cpu_percent =
        (process_delta as f64 / total_delta as f64 * logical_cpus as f64 * 100.0)
            .clamp(0.0, logical_cpus as f64 * 100.0);
    let (memory_total_mb, memory_used_mb) = read_memory_mb()?;
    let (process_rss_mb, process_threads) = read_process_status()?;
    let (load_average_1m, load_average_5m, load_average_15m) = read_load_average();

    Ok(crate::types::CpuTelemetryResponse {
        status: "available".into(),
        reason: None,
        sample_time_unix_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or(0),
        logical_cpus,
        utilization_cpu_percent,
        process_cpu_percent,
        memory_used_mb,
        memory_total_mb,
        process_rss_mb,
        process_threads,
        load_average_1m,
        load_average_5m,
        load_average_15m,
        model_name: read_cpu_model_name(),
    })
}

fn read_cpu_sample() -> Result<CpuSample, ApiError> {
    let stat = std::fs::read_to_string("/proc/stat")
        .map_err(|error| ApiError::internal(format!("failed to read /proc/stat: {error}")))?;
    let cpu_line = stat
        .lines()
        .find(|line| line.starts_with("cpu "))
        .ok_or_else(|| ApiError::internal("failed to find aggregate CPU line in /proc/stat"))?;
    let values = cpu_line
        .split_whitespace()
        .skip(1)
        .map(|part| {
            part.parse::<u64>().map_err(|error| {
                ApiError::internal(format!("failed to parse /proc/stat CPU ticks: {error}"))
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    if values.len() < 5 {
        return Err(ApiError::internal(
            "aggregate CPU line in /proc/stat is incomplete",
        ));
    }
    let idle_ticks = values[3].saturating_add(values[4]);
    let total_ticks = values.iter().copied().sum();

    Ok(CpuSample {
        idle_ticks,
        total_ticks,
        process_ticks: read_process_cpu_ticks()?,
    })
}

fn read_process_cpu_ticks() -> Result<u64, ApiError> {
    let stat = std::fs::read_to_string("/proc/self/stat")
        .map_err(|error| ApiError::internal(format!("failed to read /proc/self/stat: {error}")))?;
    let after_comm = stat
        .rsplit_once(") ")
        .map(|(_, rest)| rest)
        .ok_or_else(|| ApiError::internal("failed to parse /proc/self/stat command field"))?;
    let fields = after_comm.split_whitespace().collect::<Vec<_>>();
    let utime = fields
        .get(11)
        .ok_or_else(|| ApiError::internal("/proc/self/stat is missing utime"))?
        .parse::<u64>()
        .map_err(|error| ApiError::internal(format!("failed to parse process utime: {error}")))?;
    let stime = fields
        .get(12)
        .ok_or_else(|| ApiError::internal("/proc/self/stat is missing stime"))?
        .parse::<u64>()
        .map_err(|error| ApiError::internal(format!("failed to parse process stime: {error}")))?;
    Ok(utime.saturating_add(stime))
}

fn read_memory_mb() -> Result<(f64, f64), ApiError> {
    let meminfo = std::fs::read_to_string("/proc/meminfo")
        .map_err(|error| ApiError::internal(format!("failed to read /proc/meminfo: {error}")))?;
    let total_kb = read_meminfo_kb(&meminfo, "MemTotal")
        .ok_or_else(|| ApiError::internal("/proc/meminfo is missing MemTotal"))?;
    let available_kb = read_meminfo_kb(&meminfo, "MemAvailable")
        .ok_or_else(|| ApiError::internal("/proc/meminfo is missing MemAvailable"))?;
    let used_kb = total_kb.saturating_sub(available_kb);
    Ok((kb_to_mb(total_kb), kb_to_mb(used_kb)))
}

fn read_meminfo_kb(meminfo: &str, key: &str) -> Option<u64> {
    meminfo.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        (name == key).then(|| {
            value
                .split_whitespace()
                .next()
                .and_then(|token| token.parse::<u64>().ok())
        })?
    })
}

fn read_process_status() -> Result<(f64, u32), ApiError> {
    let status = std::fs::read_to_string("/proc/self/status").map_err(|error| {
        ApiError::internal(format!("failed to read /proc/self/status: {error}"))
    })?;
    let rss_kb = read_status_kb(&status, "VmRSS").unwrap_or(0);
    let process_threads = status
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            (name == "Threads").then(|| {
                value
                    .split_whitespace()
                    .next()
                    .and_then(|token| token.parse::<u32>().ok())
            })?
        })
        .unwrap_or(0);
    Ok((kb_to_mb(rss_kb), process_threads))
}

fn read_status_kb(status: &str, key: &str) -> Option<u64> {
    status.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        (name == key).then(|| {
            value
                .split_whitespace()
                .next()
                .and_then(|token| token.parse::<u64>().ok())
        })?
    })
}

fn read_load_average() -> (Option<f64>, Option<f64>, Option<f64>) {
    let Ok(loadavg) = std::fs::read_to_string("/proc/loadavg") else {
        return (None, None, None);
    };
    let mut parts = loadavg.split_whitespace();
    (
        parts.next().and_then(|value| value.parse::<f64>().ok()),
        parts.next().and_then(|value| value.parse::<f64>().ok()),
        parts.next().and_then(|value| value.parse::<f64>().ok()),
    )
}

fn read_cpu_model_name() -> Option<String> {
    let cpuinfo = std::fs::read_to_string("/proc/cpuinfo").ok()?;
    for key in ["model name", "Hardware", "Processor"] {
        if let Some(value) = cpuinfo.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            (name.trim() == key).then(|| value.trim().to_string())
        }) {
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    None
}

fn kb_to_mb(value: u64) -> f64 {
    value as f64 / 1024.0
}

async fn mark_commands_dispatched(
    state: &Arc<AppState>,
    commands: &[SessionCommand],
) -> Result<(), ApiError> {
    if commands.is_empty() {
        return Ok(());
    }
    let snapshot = state
        .current_live_state
        .read()
        .await
        .as_ref()
        .cloned()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    let dispatched_at_unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    live_command_journal::mutate(state, &snapshot, |ledger| {
        let mut changed = false;
        for command in commands {
            if let Some(record) = ledger
                .iter_mut()
                .find(|record| record.command.command_id == command.command_id)
            {
                record.status = crate::types::CommandLifecycleState::Dispatched;
                record.dispatched_at_unix_ms = Some(dispatched_at_unix_ms);
                record.completed_at_unix_ms = None;
                record.completion_status = None;
                record.error = None;
                changed = true;
            }
        }
        Ok(((), changed))
    })
    .await
}

async fn take_next_current_control_command_after(
    state: &Arc<AppState>,
    after_seq: u64,
    grid_refresh_command_id: Option<&str>,
) -> Result<Option<SessionCommand>, ApiError> {
    let mut stale = Vec::new();
    let selected = {
        let mut queue = state.current_control_queue.lock().await;
        take_next_control_command_from_queue(
            &mut queue,
            after_seq,
            grid_refresh_command_id,
            &mut stale,
        )
    };

    let mut dispatched = stale.clone();
    if let Some(command) = selected.as_ref() {
        dispatched.push(command.clone());
    }
    if let Err(error) = mark_commands_dispatched(state, &dispatched).await {
        let mut queue = state.current_control_queue.lock().await;
        for command in dispatched {
            if !queue
                .iter()
                .any(|queued| queued.command_id == command.command_id)
            {
                queue.push_back(command);
            }
        }
        queue.make_contiguous().sort_by_key(|command| command.seq);
        return Err(error);
    }
    Ok(selected)
}

fn take_next_control_command_from_queue(
    queue: &mut VecDeque<SessionCommand>,
    after_seq: u64,
    grid_refresh_command_id: Option<&str>,
    stale: &mut Vec<SessionCommand>,
) -> Option<SessionCommand> {
    if let Some(command_id) = grid_refresh_command_id {
        let index = queue.iter().position(|command| {
            command.seq > after_seq
                && command.command_id == command_id
                && command.kind == "fdm_grid_refresh"
        })?;
        return queue.remove(index);
    }

    let index = 0usize;
    while index < queue.len() {
        let Some(command) = queue.get(index) else {
            break;
        };
        if command.seq <= after_seq {
            if let Some(removed) = queue.remove(index) {
                stale.push(removed);
            }
            continue;
        }
        return queue.remove(index);
    }
    None
}

#[cfg(test)]
mod current_control_queue_selection_tests {
    use super::take_next_control_command_from_queue;
    use crate::types::SessionCommand;
    use std::collections::VecDeque;

    fn command(seq: u64, command_id: &str, kind: &str) -> SessionCommand {
        serde_json::from_value(serde_json::json!({
            "seq": seq,
            "command_id": command_id,
            "kind": kind,
            "created_at_unix_ms": seq
        }))
        .expect("minimal session command should deserialize")
    }

    #[test]
    fn pinned_grid_refresh_removes_only_the_exact_new_command() {
        let mut queue = VecDeque::from([
            command(1, "old-solve", "solve"),
            command(2, "other-grid", "fdm_grid_refresh"),
            command(3, "wanted-grid", "fdm_grid_refresh"),
            command(4, "later-solve", "solve"),
        ]);
        let mut stale = Vec::new();

        let selected = take_next_control_command_from_queue(
            &mut queue,
            1,
            Some("wanted-grid"),
            &mut stale,
        )
        .expect("exact pinned grid refresh should be selected");

        assert_eq!(selected.command_id, "wanted-grid");
        assert!(stale.is_empty(), "pinned selection must not drain stale commands");
        assert_eq!(
            queue
                .iter()
                .map(|command| command.command_id.as_str())
                .collect::<Vec<_>>(),
            vec!["old-solve", "other-grid", "later-solve"]
        );
    }

    #[test]
    fn pinned_grid_refresh_miss_preserves_every_queued_command() {
        let mut queue = VecDeque::from([
            command(0, "wanted-grid", "fdm_grid_refresh"),
            command(1, "same-id-wrong-kind", "solve"),
            command(2, "other-grid", "fdm_grid_refresh"),
        ]);
        let mut stale = Vec::new();

        assert!(take_next_control_command_from_queue(
            &mut queue,
            0,
            Some("wanted-grid"),
            &mut stale,
        )
        .is_none());
        assert!(stale.is_empty());
        assert_eq!(queue.len(), 3);
    }
}

#[cfg(test)]
async fn sync_current_live_snapshot(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CurrentLiveSnapshotRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    sync_current_live_snapshot_impl(state, req, None).await
}

/// Private runner precondition; it is not a browser resource or a new route.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct TerminalSnapshotOwner {
    session_id: String,
    run_id: String,
    #[serde(default)]
    require_empty: bool,
    session_epoch: Option<u64>,
    request_scope_epoch: Option<String>,
}

async fn sync_current_live_snapshot_with_owner(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CurrentLiveSnapshotRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let owner = headers
        .get("x-fullmag-terminal-owner")
        .map(|value| {
            let text = value.to_str().map_err(|_| {
                ApiError::bad_request("invalid terminal snapshot owner header")
            })?;
            serde_json::from_str::<TerminalSnapshotOwner>(text).map_err(|_| {
                ApiError::bad_request("invalid terminal snapshot owner header")
            })
        })
        .transpose()?;
    sync_current_live_snapshot_impl(state, req, owner).await
}

fn validate_terminal_snapshot_owner(
    state: &AppState,
    snapshot: &SessionStateResponse,
    req: &CurrentLiveSnapshotRequest,
    owner: &TerminalSnapshotOwner,
) -> Result<(), ApiError> {
    // Called by the frame apply closure under current_live_session_transition.
    // Checking GET status before/after POST cannot provide this guarantee.
    let epoch = state.current_live_session_epoch.load(Ordering::Acquire);
    let request_scope_epoch = format!("{}:{epoch}", state.request_scope_instance_id);
    let payload_matches = req.session_id == owner.session_id
        && req.session.as_ref().is_some_and(|session| {
            session.session_id == owner.session_id && session.run_id == owner.run_id
        })
        && req.run.as_ref().is_some_and(|run| {
            run.session_id == owner.session_id && run.run_id == owner.run_id
        });
    if owner.require_empty {
        // Only the initial full frame may create an empty workspace. Inspect
        // actual state, not the default clone synthesized for a first frame.
        let current = state
            .current_live_state
            .try_read()
            .map_err(|_| ApiError::conflict_with_code(
                "terminal_snapshot_owner_busy", "terminal_snapshot_owner_busy"
            ))?;
        if current.is_none()
            && !owner.session_id.is_empty()
            && !owner.run_id.is_empty()
            && payload_matches
            && owner.session_epoch.is_none()
            && owner.request_scope_epoch.is_none()
        {
            return Ok(());
        }
        return Err(ApiError::conflict_with_code(
            "terminal_snapshot_owner_stale", "terminal_snapshot_owner_stale"
        ));
    }
    if owner.session_id.is_empty()
        || owner.run_id.is_empty()
        || owner.session_epoch != Some(epoch)
        || owner.request_scope_epoch.as_deref() != Some(request_scope_epoch.as_str())
        || snapshot.session.session_id != owner.session_id
        || snapshot.session.run_id != owner.run_id
        || !snapshot.run.as_ref().is_some_and(|run| {
            run.session_id == owner.session_id && run.run_id == owner.run_id
        })
        || req.session_id != owner.session_id
        || req.session.as_ref().is_some_and(|session| {
            session.session_id != owner.session_id || session.run_id != owner.run_id
        })
        || req.run.as_ref().is_some_and(|run| {
            run.session_id != owner.session_id || run.run_id != owner.run_id
        })
    {
        return Err(ApiError::conflict_with_code(
            "terminal_snapshot_owner_stale", "terminal_snapshot_owner_stale"
        ));
    }
    Ok(())
}

async fn sync_current_live_snapshot_impl(
    state: Arc<AppState>,
    req: CurrentLiveSnapshotRequest,
    owner: Option<TerminalSnapshotOwner>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let kind = if is_authoring_grid_snapshot(&req) {
        CurrentLiveSyncKind::AuthoringGridSnapshot
    } else {
        CurrentLiveSyncKind::Snapshot
    };
    let has_live_state_update = req.live_state.is_some();
    let has_scalar_row_update = req.latest_scalar_row.is_some();
    let has_latest_fields_update = req.latest_fields.is_some();
    let allow_previous_preview_fallback = !req.clear_preview_cache;
    let preview_fields = req.preview_fields.clone();
    let clear_preview_cache = req.clear_preview_cache;
    let atomic_terminal_field_publish = req.replace_latest_fields;
    // Preserve only a genuinely finished terminal replacement payload so the
    // completed run remains inspectable. Initial replacement frames can still
    // carry bootstrap fields and must use the large-grid filter.
    let terminal_replacement = req.replace_latest_fields
        && req
            .live_state
            .as_ref()
            .is_some_and(|state| state.latest_step.finished);
    let drop_live_magnetization =
        state.feature_flags.disable_live_magnetization && !terminal_replacement;
    let session_id = req.session_id.clone();
    if router_v2::middleware::session_scope::current_expected_session_scope().is_none()
        && req.session.as_ref().map(|session| session.session_id.as_str()) != Some(session_id.as_str())
    { return Err(ApiError::conflict("current_live_bootstrap_requires_full_snapshot")); }
    let owner_state = state.clone();
    sync_current_live_frame_update(
        &state,
        kind,
        &session_id,
        allow_previous_preview_fallback,
        has_live_state_update,
        has_scalar_row_update,
        has_latest_fields_update,
        preview_fields,
        clear_preview_cache,
        atomic_terminal_field_publish,
        move |next| {
            if let Some(owner) = owner.as_ref() {
                validate_terminal_snapshot_owner(&owner_state, next, &req, owner)?;
            }
            apply_current_live_snapshot_with_options(next, req, drop_live_magnetization)
        },
    )
    .await
}

#[cfg(test)]
mod terminal_snapshot_owner_tests {
    use super::*;

    fn fixture() -> (CurrentLiveSnapshotRequest, SessionStateResponse) {
        let mut req: CurrentLiveSnapshotRequest = serde_json::from_value(json!({
            "session_id": "terminal-session",
            "run": {"session_id": "terminal-session", "run_id": "terminal-run",
                "status": "completed", "total_steps": 0, "artifact_dir": "results"}
        })).unwrap();
        let mut snapshot = default_current_live_state(&req);
        snapshot.run = req.run.clone();
        req.session = Some(snapshot.session.clone());
        (req, snapshot)
    }

    fn owner(state: &AppState) -> TerminalSnapshotOwner {
        TerminalSnapshotOwner {
            session_id: "terminal-session".into(),
            run_id: "terminal-run".into(),
            require_empty: false,
            session_epoch: Some(0),
            request_scope_epoch: Some(format!("{}:0", state.request_scope_instance_id)),
        }
    }

    #[test]
    fn current_owner_accepts_but_new_run_and_api_incarnation_reject() {
        let state = crate::router_v2::tests::test_app_state();
        let (req, mut snapshot) = fixture();
        let mut expected = owner(&state);
        assert!(validate_terminal_snapshot_owner(&state, &snapshot, &req, &expected).is_ok());
        snapshot.session.run_id = "new-run".into();
        snapshot.run.as_mut().unwrap().run_id = "new-run".into();
        assert!(validate_terminal_snapshot_owner(&state, &snapshot, &req, &expected).is_err());
        let (_, snapshot) = fixture();
        expected.request_scope_epoch = Some("other-api:0".into());
        assert!(validate_terminal_snapshot_owner(&state, &snapshot, &req, &expected).is_err());
        expected = owner(&state);
        state.current_live_session_epoch.store(1, Ordering::Release);
        assert!(validate_terminal_snapshot_owner(&state, &snapshot, &req, &expected).is_err());
    }

    #[tokio::test]
    async fn initial_admission_requires_empty_workspace_and_explicit_payload_owner() {
        let state = crate::router_v2::tests::test_app_state();
        let (mut req, snapshot) = fixture();
        let expected = TerminalSnapshotOwner {
            session_id: "terminal-session".into(), run_id: "terminal-run".into(),
            require_empty: true, session_epoch: None, request_scope_epoch: None,
        };
        *state.current_live_state.write().await = None;
        assert!(validate_terminal_snapshot_owner(&state, &snapshot, &req, &expected).is_ok());
        req.run.as_mut().unwrap().run_id = "wrong-run".into();
        assert!(validate_terminal_snapshot_owner(&state, &snapshot, &req, &expected).is_err());
        let (req, snapshot) = fixture();
        *state.current_live_state.write().await = Some(snapshot.clone());
        assert!(validate_terminal_snapshot_owner(&state, &snapshot, &req, &expected).is_err());
    }

    #[test]
    fn malformed_private_owner_header_is_not_an_unconditional_publication() {
        assert!(serde_json::from_str::<TerminalSnapshotOwner>(
            r#"{"session_id":"s","run_id":"r","unexpected":true}"#
        ).is_err());
    }

    #[tokio::test]
    async fn rejected_old_owner_preserves_new_owner_connectivity_and_snapshot() {
        let state = crate::router_v2::tests::test_app_state();
        let (req, mut snapshot) = fixture();
        let expected = owner(&state);
        snapshot.session.run_id = "new-run".into();
        snapshot.run.as_mut().unwrap().run_id = "new-run".into();
        let version = snapshot.state_version;
        *state.current_live_state.write().await = Some(snapshot);
        *state.current_live_connectivity.write().await =
            crate::schemas::status::SessionConnectivity::Connected;
        let error = sync_current_live_snapshot_impl(state.clone(), req, Some(expected))
            .await.unwrap_err();
        assert_eq!(error.code.as_deref(), Some("terminal_snapshot_owner_stale"));
        assert!(matches!(*state.current_live_connectivity.read().await,
            crate::schemas::status::SessionConnectivity::Connected));
        let current = state.current_live_state.read().await;
        let current = current.as_ref().unwrap();
        assert_eq!(current.session.run_id, "new-run");
        assert_eq!(current.state_version, version);
    }
}

async fn sync_current_live_heartbeat(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CurrentLiveHeartbeatRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let _transition = state.current_live_session_transition.lock().await;
    let current = state.current_live_state.read().await;
    let snapshot = current.as_ref().ok_or_else(|| {
        if router_v2::middleware::session_scope::current_expected_session_scope().is_some() {
            ApiError::conflict_with_code("request_context_stale", "request_context_stale")
        } else {
            ApiError::not_found("no active local live workspace")
        }
    })?;
    if snapshot.session.session_id != req.session_id {
        return Err(ApiError::conflict("current_live_heartbeat_session_mismatch"));
    }
    require_current_live_publisher_scope(&state, snapshot)?;
    let scope = current_live_publisher_scope(&state, snapshot);
    let revision = snapshot.state_version;
    crate::router_v2::handlers::sessions::status::record_current_live_heartbeat(&state).await;
    Ok(Json(json!({ "accepted": true, "session_scope": scope, "revision": revision })))
}

pub(crate) fn current_live_publisher_scope(state: &AppState, snapshot: &SessionStateResponse) -> serde_json::Value {
    json!({
        "session_id": snapshot.session.session_id,
        "session_epoch": router_v2::handlers::sessions::current_live_session_epoch(snapshot),
        "request_scope_epoch": format!("{}:{}", state.request_scope_instance_id,
            state.current_live_session_epoch.load(Ordering::Acquire)),
    })
}
pub(crate) fn current_live_publisher_scope_header(state: &AppState, snapshot: &SessionStateResponse) -> String {
    let encode = router_v2::middleware::session_scope::encode_uri_component;
    format!("session={}&epoch={}&request_scope_epoch={}",
        encode(&snapshot.session.session_id),
        encode(&router_v2::handlers::sessions::current_live_session_epoch(snapshot)),
        encode(&format!("{}:{}", state.request_scope_instance_id,
            state.current_live_session_epoch.load(Ordering::Acquire))))
}
fn require_current_live_publisher_scope(state: &AppState, snapshot: &SessionStateResponse) -> Result<(), ApiError> {
    if router_v2::middleware::session_scope::current_expected_session_scope().is_none() {
        return Err(ApiError::conflict("current_live_publisher_scope_required"));
    }
    ensure_current_live_request_scope(snapshot, &format!("{}:{}", state.request_scope_instance_id,
        state.current_live_session_epoch.load(Ordering::Acquire)))
}

async fn sync_current_live_session_frame(
    State(state): State<Arc<AppState>>,
    Json(frame): Json<CurrentLiveSessionFrameRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let session_id = frame.session_id.clone();
    sync_current_live_frame_update(
        &state,
        CurrentLiveSyncKind::Session,
        &session_id,
        true,
        false,
        false,
        false,
        None,
        false,
        false,
        move |next| apply_current_live_session_frame(next, frame).map(|()| true),
    )
    .await
}

async fn sync_current_live_runtime_frame(
    State(state): State<Arc<AppState>>,
    Json(frame): Json<CurrentLiveRuntimeFrameRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let session_id = frame.session_id.clone();
    let drop_live_magnetization = state.feature_flags.disable_live_magnetization;
    sync_current_live_frame_update(
        &state,
        CurrentLiveSyncKind::Runtime,
        &session_id,
        true,
        true,
        false,
        false,
        None,
        false,
        false,
        move |next| {
            apply_current_live_runtime_frame_with_options(next, frame, drop_live_magnetization).map(|()| true)
        },
    )
    .await
}

async fn sync_current_live_scalar_frame(
    State(state): State<Arc<AppState>>,
    Json(frame): Json<CurrentLiveScalarFrameRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let session_id = frame.session_id.clone();
    sync_current_live_frame_update(
        &state,
        CurrentLiveSyncKind::Scalars,
        &session_id,
        true,
        false,
        true,
        false,
        None,
        false,
        false,
        move |next| apply_current_live_scalar_frame(next, frame).map(|()| true),
    )
    .await
}

async fn sync_current_live_field_frame(
    State(state): State<Arc<AppState>>,
    Json(frame): Json<CurrentLiveFieldFrameRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let session_id = frame.session_id.clone();
    let preview_fields = frame.preview_fields.clone();
    let clear_preview_cache = frame.clear_preview_cache;
    let has_latest_fields_update = frame.latest_fields.is_some();
    sync_current_live_frame_update(
        &state,
        CurrentLiveSyncKind::Fields,
        &session_id,
        !clear_preview_cache,
        false,
        false,
        has_latest_fields_update,
        preview_fields,
        clear_preview_cache,
        false,
        move |next| apply_current_live_field_frame(next, frame).map(|()| true),
    )
    .await
}

#[derive(Debug, Clone, Copy)]
enum CurrentLiveSyncKind {
    Snapshot,
    AuthoringGridSnapshot,
    Session,
    Runtime,
    Scalars,
    Fields,
}

impl CurrentLiveSyncKind {
    fn label(self) -> &'static str {
        match self {
            Self::Snapshot | Self::AuthoringGridSnapshot => "snapshot",
            Self::Session => "session",
            Self::Runtime => "runtime",
            Self::Scalars => "scalars",
            Self::Fields => "fields",
        }
    }
}

// A one-shot Grid command publishes authoring mesh metadata and exits. It is
// not a resident solver publisher and must not start its heartbeat watchdog.
// Keep all runtime-bearing snapshots and all typed frames on the existing path.
fn is_authoring_grid_snapshot(req: &CurrentLiveSnapshotRequest) -> bool {
    let prepared_grid = req.metadata.as_ref().is_some_and(|metadata| {
        metadata["prepared_grid_scene_revision"].is_u64()
    });
    req.mesh_workspace.is_some()
        && req.session.is_none()
        && req.session_status.is_none()
        && (req.metadata.is_none() || prepared_grid)
        && req.stage_execution.is_none()
        && req.simulation_preparation.is_none()
        && req.run.is_none()
        && req.live_state.is_none()
        && req.frozen_spins_runtime_status.is_none()
        && req.coupled_checkpoint.is_none()
        && req.latest_scalar_row.is_none()
        && req.latest_fields.is_none()
        && !req.replace_latest_fields
        && req.field_generation.is_none()
        && req.preview_fields.is_none()
        && (!req.clear_preview_cache || prepared_grid)
        && req.solver_profile.is_none()
        && req.fem_mesh.is_none()
}

#[cfg(test)]
mod authoring_grid_heartbeat_tests {
    use super::*;

    fn grid() -> CurrentLiveSnapshotRequest {
        serde_json::from_value(json!({
            "session_id": "scratch-grid",
            "mesh_workspace": {"revision": 2},
            "engine_log": []
        }))
        .unwrap()
    }

    #[test]
    fn grid_metadata_does_not_claim_resident_runner_liveness() {
        let mut req = grid();
        assert!(is_authoring_grid_snapshot(&req));
        req.metadata = Some(json!({"prepared_grid_scene_revision": 7}));
        req.clear_preview_cache = true;
        assert!(is_authoring_grid_snapshot(&req));
        req.mesh_workspace = None;
        assert!(!is_authoring_grid_snapshot(&req));
    }

    #[test]
    fn stateful_or_field_mutating_snapshots_keep_heartbeat_semantics() {
        let mut req = grid();
        req.session_status = Some("running".into());
        assert!(!is_authoring_grid_snapshot(&req));
        let mut req = grid();
        req.metadata = Some(json!({"publisher": "runtime"}).into());
        assert!(!is_authoring_grid_snapshot(&req));
        let mut req = grid();
        req.coupled_checkpoint = Some(json!({}));
        assert!(!is_authoring_grid_snapshot(&req));
        let mut req = grid();
        req.clear_preview_cache = true;
        assert!(!is_authoring_grid_snapshot(&req));
        let mut req = grid();
        req.replace_latest_fields = true;
        assert!(!is_authoring_grid_snapshot(&req));
        let mut req = grid();
        req.preview_fields = Some(Vec::new());
        assert!(!is_authoring_grid_snapshot(&req));
    }
}

#[derive(Debug)]
pub(crate) enum SessionGpuReleaseOutcome {
    /// All GPU leases for this session were immediately released (or it held 0 leases).
    Released,
    /// Immediate release failed, but a durable pending-release marker targeting
    /// the exact captured `(reservation_id, owner_generation, api_instance_id)`
    /// tuples was written to the shared ledger.
    DurablyQueued { error: ApiError },
    /// Both immediate release AND durable pending-release persistence failed.
    /// Callers MUST preserve session state (and/or persist `captured_targets` in
    /// their own durable recovery state) so the operation can be retried once
    /// storage recovers.
    FailedNotDurable {
        error: ApiError,
        captured_targets: Vec<fullmag_runner::gpu_reservations::PendingReservationTarget>,
        targets_captured: bool,
    },
}

#[allow(dead_code)]
pub(crate) async fn release_or_persist_session_gpu_reservations(
    state: &AppState,
    session_id: &str,
) -> SessionGpuReleaseOutcome {
    release_or_persist_session_gpu_reservations_scoped(state, session_id, None).await
}

/// Release or durably queue session GPU reservations, optionally strictly scoped
/// to a retired `request_scope_epoch` (`<api_instance_id>:<session_epoch>`) so a
/// delayed/post-restart retirement replay NEVER touches a replacement lease
/// acquired for the same `session_id` on a newer API instance or session epoch.
#[allow(dead_code)]
pub(crate) async fn release_or_persist_session_gpu_reservations_scoped(
    state: &AppState,
    session_id: &str,
    scope_epoch: Option<&str>,
) -> SessionGpuReleaseOutcome {
    release_or_persist_session_gpu_reservations_scoped_with_adopted(
        state,
        session_id,
        scope_epoch,
        None,
    )
    .await
}

/// Release or durably queue session GPU reservations matching `scope_epoch` AND
/// any exact adopted legacy reservation recorded in `adopted_target` inside ONE
/// atomic ledger transaction, without widening scope to other generations or
/// other API instances.
pub(crate) async fn release_or_persist_session_gpu_reservations_scoped_with_adopted(
    state: &AppState,
    session_id: &str,
    scope_epoch: Option<&str>,
    adopted_target: Option<&fullmag_runner::gpu_reservations::PendingReservationTarget>,
) -> SessionGpuReleaseOutcome {
    let registry = crate::router_v2::handlers::platform::gpus::session_gpu_registry(state);
    let owner_id = session_id.to_string();
    let scope_epoch_owned = scope_epoch
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let extra_targets: Vec<fullmag_runner::gpu_reservations::PendingReservationTarget> =
        adopted_target.cloned().into_iter().collect();
    let release_result = tokio::task::spawn_blocking(move || {
        let scope = match scope_epoch_owned.as_deref() {
            Some(scope_str) => {
                let api_instance_id = scope_str
                    .rsplit_once(':')
                    .map(|(inst, _)| inst)
                    .filter(|inst| !inst.is_empty());
                fullmag_runner::gpu_reservations::OwnerReleaseScope {
                    owner_generation: Some(scope_str),
                    api_instance_id,
                }
            }
            None => fullmag_runner::gpu_reservations::OwnerReleaseScope::default(),
        };
        registry.release_by_owner_capturing_targets_with_extra(
            fullmag_runner::gpu_reservations::GpuReservationOwnerKind::Session,
            &owner_id,
            None,
            scope,
            &extra_targets,
        )
    })
    .await;
    let (release_error, captured_targets) = match release_result {
        Ok(Ok(_)) => return SessionGpuReleaseOutcome::Released,
        Ok(Err(attempt_err)) => {
            let api_err = ApiError::internal(format!(
                "failed to release GPU reservation for session '{session_id}': {}",
                attempt_err.error
            ));
            if !attempt_err.targets_captured {
                // Could not read/lock the ledger in the first transaction: never
                // re-scan or falsely claim `Released`.
                return SessionGpuReleaseOutcome::FailedNotDurable {
                    error: api_err,
                    captured_targets: Vec::new(),
                    targets_captured: false,
                };
            }
            if attempt_err.captured_targets.is_empty() {
                // Verified inside the first locked transaction that the owner
                // held 0 matching active leases.
                return SessionGpuReleaseOutcome::Released;
            }
            (api_err, attempt_err.captured_targets)
        }
        Err(join_err) => {
            return SessionGpuReleaseOutcome::FailedNotDurable {
                error: ApiError::internal(format!(
                    "GPU reservation release task failed for session '{session_id}': {join_err}"
                )),
                captured_targets: Vec::new(),
                targets_captured: false,
            };
        }
    };

    let registry_for_mark = crate::router_v2::handlers::platform::gpus::session_gpu_registry(state);
    let owner_for_mark = session_id.to_string();
    let targets_for_mark = captured_targets.clone();
    let mark_result = tokio::task::spawn_blocking(move || {
        registry_for_mark.mark_targets_release_pending(
            fullmag_runner::gpu_reservations::GpuReservationOwnerKind::Session,
            &owner_for_mark,
            targets_for_mark,
            None,
        )
    })
    .await;
    match mark_result {
        Ok(Ok(false)) => SessionGpuReleaseOutcome::Released,
        Ok(Ok(true)) => SessionGpuReleaseOutcome::DurablyQueued {
            error: release_error,
        },
        Ok(Err(persist_err)) => SessionGpuReleaseOutcome::FailedNotDurable {
            error: ApiError::internal(format!(
                "{}; additionally failed to persist durable pending release marker: {persist_err}",
                release_error.message
            )),
            captured_targets,
            targets_captured: true,
        },
        Err(join_err) => SessionGpuReleaseOutcome::FailedNotDurable {
            error: ApiError::internal(format!(
                "{}; additionally failed to execute pending release persistence task: {join_err}",
                release_error.message
            )),
            captured_targets,
            targets_captured: true,
        },
    }
}

/// Release or durably queue ONLY an explicit previously captured list of
/// `PendingReservationTarget`s for `session_id` (used on durable retirement
/// replay so a stale retry can never delete a replacement lease).
pub(crate) async fn release_or_persist_session_gpu_targets(
    state: &AppState,
    session_id: &str,
    targets: &[fullmag_runner::gpu_reservations::PendingReservationTarget],
) -> SessionGpuReleaseOutcome {
    if targets.is_empty() {
        return SessionGpuReleaseOutcome::Released;
    }
    let registry = crate::router_v2::handlers::platform::gpus::session_gpu_registry(state);
    let owner_id = session_id.to_string();
    let targets_vec = targets.to_vec();
    let release_result = tokio::task::spawn_blocking(move || {
        registry.release_targets(
            fullmag_runner::gpu_reservations::GpuReservationOwnerKind::Session,
            &owner_id,
            &targets_vec,
        )
    })
    .await;
    let release_error = match release_result {
        Ok(Ok(_)) => return SessionGpuReleaseOutcome::Released,
        Ok(Err(err)) => ApiError::internal(format!(
            "failed to release captured GPU reservation targets for session '{session_id}': {err}"
        )),
        Err(join_err) => ApiError::internal(format!(
            "GPU reservation target release task failed for session '{session_id}': {join_err}"
        )),
    };

    let registry_for_mark = crate::router_v2::handlers::platform::gpus::session_gpu_registry(state);
    let owner_for_mark = session_id.to_string();
    let targets_for_mark = targets.to_vec();
    let mark_result = tokio::task::spawn_blocking(move || {
        registry_for_mark.mark_targets_release_pending(
            fullmag_runner::gpu_reservations::GpuReservationOwnerKind::Session,
            &owner_for_mark,
            targets_for_mark,
            None,
        )
    })
    .await;
    match mark_result {
        Ok(Ok(false)) => SessionGpuReleaseOutcome::Released,
        Ok(Ok(true)) => SessionGpuReleaseOutcome::DurablyQueued {
            error: release_error,
        },
        Ok(Err(persist_err)) => SessionGpuReleaseOutcome::FailedNotDurable {
            error: ApiError::internal(format!(
                "{}; additionally failed to persist durable pending release marker: {persist_err}",
                release_error.message
            )),
            captured_targets: targets.to_vec(),
            targets_captured: true,
        },
        Err(join_err) => SessionGpuReleaseOutcome::FailedNotDurable {
            error: ApiError::internal(format!(
                "{}; additionally failed to execute pending release persistence task: {join_err}",
                release_error.message
            )),
            captured_targets: targets.to_vec(),
            targets_captured: true,
        },
    }
}

pub(crate) async fn clear_current_live_session_non_gpu_resources(state: &AppState) {
    // Every close, replacement and import passes here with the old scene.
    scene_draft::close(state).await;
    *state.pending_gpu_reservation_reconcile.write().await = None;
    *state.active_gpu_reservation_target.write().await = None;
    *state.current_display_selection.write().await = CurrentDisplaySelection::default();
    *state.current_display_presentation.write().await = DisplayPresentationState::default();
    state
        .current_visualization_client_acks
        .write()
        .await
        .clear();
    state
        .current_visualization_client_ack_revision
        .store(0, Ordering::Relaxed);
    state.current_session_clients.write().await.clear();
    *state.current_workspace_selection.write().await = CurrentWorkspaceSelection::default();
    *state.current_workspace_ribbon.write().await = CurrentWorkspaceRibbon::default();
    *state.current_workspace_layout.write().await = CurrentWorkspaceLayout::default();
    state.current_hysteresis_bookmarks.write().await.clear();
    state.current_control_queue.lock().await.clear();
    state.current_command_responses.lock().await.clear();
    state.current_live_compute_preparations.lock().await.clear();
    state.current_command_ledger.lock().await.clear();
    state
        .current_command_journal_revision
        .store(0, Ordering::Release);
    *state.current_control_next_seq.lock().await = 0;
    let _ = state.current_control_events.send(0);
    state.current_live_realtime_replay.lock().await.clear();
    state
        .current_live_realtime_pending_batches
        .lock()
        .await
        .clear();
    state
        .current_live_realtime_scalar_sample_qos
        .lock()
        .await
        .clear();
    state
        .current_live_realtime_next_seq
        .store(0, Ordering::Relaxed);
    *state.frozen_spins_previews.write().await = Default::default();
    *state.current_live_connectivity.write().await =
        crate::schemas::status::SessionConnectivity::Connected;
    state
        .current_live_last_seen_unix_ms
        .store(0, Ordering::Relaxed);
    *state.current_live_preparation_receipt.write().await = None;
    *state.last_synced_canonical_script.write().await = None;
    *state.session_thumbnail.write().await = None;
    *state.finished_run_preview.write().await = None;
}

#[allow(dead_code)]
pub(crate) async fn reset_current_live_session_resources_for_session(
    state: &AppState,
    explicit_session_id: Option<&str>,
) -> Result<(), ApiError> {
    let outgoing_session_id = match explicit_session_id {
        Some(id) if !id.trim().is_empty() => Some(id.to_string()),
        _ => state
            .current_live_state
            .read()
            .await
            .as_ref()
            .map(|snap| snap.session.session_id.clone()),
    };
    let actual_epoch = state.current_live_session_epoch.load(Ordering::Acquire);
    let scope_epoch = format!("{}:{actual_epoch}", state.request_scope_instance_id);
    let adopted_target = state.active_gpu_reservation_target.read().await.clone();
    let gpu_outcome = if let Some(session_id) = outgoing_session_id {
        release_or_persist_session_gpu_reservations_scoped_with_adopted(
            state,
            &session_id,
            Some(&scope_epoch),
            adopted_target.as_ref(),
        )
        .await
    } else {
        SessionGpuReleaseOutcome::Released
    };
    clear_current_live_session_non_gpu_resources(state).await;
    match gpu_outcome {
        SessionGpuReleaseOutcome::Released => Ok(()),
        SessionGpuReleaseOutcome::DurablyQueued { error }
        | SessionGpuReleaseOutcome::FailedNotDurable { error, .. } => Err(error),
    }
}

#[allow(dead_code)]
pub(crate) async fn reset_current_live_session_resources(state: &AppState) {
    let _ = reset_current_live_session_resources_for_session(state, None).await;
}

async fn sync_current_live_preparation_receipt(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CurrentLivePreparationReceiptRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let context = capture_current_live_request_context(&state).await?;
    if context.session_id != req.session_id {
        return Err(ApiError::conflict(
            "current_live_preparation_receipt_session_mismatch",
        ));
    }
    let disposition = crate::live_scene_preparation::commit_live_preparation_receipt_for_context(
        &state,
        &context,
        req.receipt,
        None,
        None,
        None,
    )
    .await?;
    let disposition = match disposition {
        fullmag_session::PreparationReceiptCommitDisposition::Accepted => "accepted",
        fullmag_session::PreparationReceiptCommitDisposition::Replayed => "replayed",
    };
    Ok(Json(serde_json::json!({
        "status": "ok",
        "disposition": disposition,
    })))
}

async fn materialize_current_live_preparation(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CurrentLivePreparationMaterializationRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let published =
        crate::live_scene_preparation::materialize_current_live_preparation(&state, req).await?;
    Ok(Json(serde_json::json!({
        "status": "ok",
        "disposition": published.disposition,
        "preparation_id": published.preparation_id,
        "plan_fingerprint": published.plan_fingerprint,
        "receipt_sha256": published.receipt_sha256,
    })))
}

#[cfg(test)]
mod preparation_materialization_route_tests {
    use super::*;
    use tower::ServiceExt;

    fn scene_document_with_region_marker(revision: u64) -> fullmag_authoring::SceneDocument {
        serde_json::from_value(json!({
            "version": "scene.v2",
            "revision": revision,
            "objects": [{
                "id": "strip",
                "name": "strip",
                "role": "magnet",
                "geometry": {
                    "geometry_kind": "Box",
                    "geometry_params": {"size": [200e-9, 20e-9, 6e-9]}
                },
                "material_ref": "permalloy",
                "magnetization_ref": "uniform",
                "regions": [{
                    "region_id": "strip:core",
                    "owner_object": "strip",
                    "name": "core",
                    "shape": {"kind": "box", "size": [200e-9, 20e-9, 6e-9], "center": [0.0, 0.0, 0.0]},
                    "frame": "object",
                    "enabled": true,
                    "priority": 1,
                    "realization_policy": "inherit"
                }]
            }],
            "materials": [{
                "id": "permalloy",
                "name": "Permalloy",
                "properties": {"Ms": 800e3, "Aex": 13e-12, "alpha": 0.02}
            }],
            "magnetization_assets": [{
                "id": "uniform",
                "name": "Uniform",
                "kind": "uniform",
                "value": [0.0, 0.0, 1.0]
            }],
            "study": {
                "backend": "fdm",
                "requested_backend": "fdm",
                "requested_device": "cpu",
                "requested_precision": "double",
                "requested_mode": "strict",
                "fdm": {"default_cell": [10e-9, 10e-9, 6e-9]}
            }
        }))
        .expect("scene document fixture should deserialize")
    }

    fn requested_execution() -> fullmag_application::RequestedExecution {
        fullmag_application::RequestedExecution {
            backend: "fdm".into(),
            device: "cpu".into(),
            precision: "double".into(),
            mode: "strict".into(),
            minimum_resources: Some(fullmag_application::RequestedResourceBudget {
                cpu_millis: 100,
                memory_bytes: 1,
                gpu_memory_bytes: 0,
                storage_bytes: 1,
            }),
        }
    }

    fn unvalidated_preparation_receipt() -> fullmag_application::PreparationReceipt {
        use fullmag_plan::{PreparationPlan, PreparationProducer, PreparationProducerKind};

        let fingerprint = |hex: char| format!("sha256:{}", hex.to_string().repeat(64));
        let producer = |kind: PreparationProducerKind, output: char| {
            PreparationProducer::new(
                kind,
                format!("fullmag.{}", kind.as_str()),
                format!("{}.producer.v1", kind.as_str()),
                "test",
                fingerprint('a'),
                fingerprint(output),
            )
            .unwrap()
        };
        let plan = PreparationPlan::new(
            fingerprint('b'),
            1,
            fullmag_ir::BackendTarget::Auto,
            fullmag_ir::BackendTarget::Fdm,
            producer(PreparationProducerKind::Geometry, '1'),
            producer(PreparationProducerKind::Display, '2'),
            producer(PreparationProducerKind::Grid, '3'),
            producer(PreparationProducerKind::Mesh, '4'),
            producer(PreparationProducerKind::Space, '5'),
        )
        .unwrap();
        fullmag_application::PreparationReceipt {
            schema_version: fullmag_application::PREPARATION_RECEIPT_SCHEMA.into(),
            preparation_id: "prep-run-fence".into(),
            plan_fingerprint: "not-validated-before-run-fence".into(),
            plan,
            certificates: Vec::new(),
            reuse: Vec::new(),
            accepted_run_source: None,
        }
    }

    fn preparation_snapshot(preparation_id: &str) -> crate::types::SimulationPreparationSnapshot {
        crate::types::SimulationPreparationSnapshot {
            preparation_id: preparation_id.into(),
            revision: 1,
            status: "running".into(),
            active_stage_id: Some("planning".into()),
            started_at_unix_ms: 1,
            completed_at_unix_ms: None,
            stages: Vec::new(),
            log_tail: Vec::new(),
            failure: None,
        }
    }

    async fn set_active_preparation(state: &Arc<AppState>, preparation_id: &str) {
        let mut current = state.current_live_state.write().await;
        current
            .as_mut()
            .expect("test session must be active")
            .simulation_preparation = Some(preparation_snapshot(preparation_id));
    }

    #[tokio::test]
    async fn materialization_receipt_rejects_a_run_change_before_store_access() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let context = capture_current_live_request_context(&state).await.unwrap();
        let stale_run_id = format!("stale-run-{}", uuid::Uuid::new_v4().simple());

        let error = crate::live_scene_preparation::commit_live_preparation_receipt_for_context(
            &state,
            &context,
            unvalidated_preparation_receipt(),
            None,
            None,
            Some(&stale_run_id),
        )
        .await
        .expect_err("a changed run must be fenced before receipt validation or storage");

        assert_eq!(error.status, StatusCode::CONFLICT);
        assert_eq!(
            error.message,
            "current_live_preparation_materialization_run_id_mismatch"
        );
    }

    #[tokio::test]
    async fn live_preparation_receipt_rejects_accepted_run_source_binding() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let context = capture_current_live_request_context(&state).await.unwrap();
        let mut receipt = unvalidated_preparation_receipt();
        receipt.accepted_run_source = Some(fullmag_application::AcceptedRunPreparationSource {
            schema_version: fullmag_application::ACCEPTED_RUN_PREPARATION_SOURCE_SCHEMA.into(),
            run_id: fullmag_application::RunId::parse("accepted-run-test").unwrap(),
            specification_fingerprint: format!("sha256:{}", "a".repeat(64)),
            step_id: "study-step-test".into(),
            problem_fingerprint: format!("sha256:{}", "b".repeat(64)),
        });

        let error = crate::live_scene_preparation::commit_live_preparation_receipt_for_context(
            &state, &context, receipt, None, None, None,
        )
        .await
        .expect_err("Live receipt must not claim accepted-run provenance");

        assert_eq!(error.status, StatusCode::BAD_REQUEST);
        assert_eq!(
            error.message,
            "live_preparation_receipt_cannot_carry_accepted_run_source"
        );
    }

    #[tokio::test]
    async fn materialization_route_binds_immutable_problem_to_current_run() {
        let temporary = std::env::temp_dir().join(format!(
            "fullmag-api-preparation-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&temporary).unwrap();
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        Arc::get_mut(&mut state).unwrap().repo_root = temporary.clone();
        set_active_preparation(&state, "prep-api-materialized").await;
        if let Some(snapshot) = state.current_live_state.write().await.as_mut() {
            snapshot.scene_document = Some(scene_document_with_region_marker(7));
        }

        let store = fullmag_session::SessionStore::open(
            temporary
                .join(".fullmag")
                .join("local-live")
                .join("session-store"),
        )
        .unwrap();
        store
            .commit_run_catalog(&fullmag_session::FmsRunCatalog {
                schema_version: fullmag_session::FMS_RUN_CATALOG_SCHEMA.into(),
                run_id: "test-run".into(),
                revision: 1,
                updated_at: chrono::Utc::now(),
                tasks: Vec::new(),
            })
            .unwrap();

        let response = materialize_current_live_preparation(
            State(state.clone()),
            Json(CurrentLivePreparationMaterializationRequest {
                session_id: "test-session".into(),
                preparation_id: "prep-api-materialized".into(),
                scene_revision: 7,
                requested_execution: requested_execution(),
                display_projection: json!({"selected_object_ids": ["strip"]}),
            }),
        )
        .await
        .unwrap();
        assert_eq!(response.0["status"], "ok");
        assert_eq!(response.0["disposition"], "accepted");
        assert_eq!(response.0["preparation_id"], "prep-api-materialized");
        assert!(response.0["receipt_sha256"]
            .as_str()
            .unwrap()
            .starts_with("sha256:"));

        let replay = materialize_current_live_preparation(
            State(state),
            Json(CurrentLivePreparationMaterializationRequest {
                session_id: "test-session".into(),
                preparation_id: "prep-api-materialized".into(),
                scene_revision: 7,
                requested_execution: requested_execution(),
                display_projection: json!({"selected_object_ids": ["strip"]}),
            }),
        )
        .await
        .unwrap();
        assert_eq!(replay.0["status"], "ok");
        assert_eq!(replay.0["disposition"], "replayed");

        let receipt = store
            .read_preparation_receipt("test-run")
            .unwrap()
            .expect("materialized receipt must be durable");
        assert_eq!(receipt.preparation_id, "prep-api-materialized");
        assert_eq!(receipt.payload["schema_version"], "preparation_receipt.v1");
        std::fs::remove_dir_all(&temporary).unwrap();
    }

    #[tokio::test]
    async fn materialization_route_rejects_stale_scene_revision_before_planning() {
        let temporary = std::env::temp_dir().join(format!(
            "fullmag-api-preparation-stale-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&temporary).unwrap();
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        Arc::get_mut(&mut state).unwrap().repo_root = temporary.clone();
        set_active_preparation(&state, "prep-stale").await;
        if let Some(snapshot) = state.current_live_state.write().await.as_mut() {
            snapshot.scene_document = Some(scene_document_with_region_marker(8));
        }

        let error = materialize_current_live_preparation(
            State(state),
            Json(CurrentLivePreparationMaterializationRequest {
                session_id: "test-session".into(),
                preparation_id: "prep-stale".into(),
                scene_revision: 7,
                requested_execution: requested_execution(),
                display_projection: json!({}),
            }),
        )
        .await
        .expect_err("stale scene must be fenced before planner invocation");
        assert_eq!(error.status, StatusCode::CONFLICT);
        assert_eq!(
            error.message,
            "current_live_preparation_materialization_scene_revision_mismatch"
        );
        std::fs::remove_dir_all(&temporary).unwrap();
    }

    #[tokio::test]
    async fn materialization_route_rejects_non_active_preparation_before_planning() {
        let temporary = std::env::temp_dir().join(format!(
            "fullmag-api-preparation-id-stale-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&temporary).unwrap();
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        Arc::get_mut(&mut state).unwrap().repo_root = temporary.clone();
        set_active_preparation(&state, "prep-current").await;
        if let Some(snapshot) = state.current_live_state.write().await.as_mut() {
            snapshot.scene_document = Some(scene_document_with_region_marker(7));
        }

        let error = materialize_current_live_preparation(
            State(state),
            Json(CurrentLivePreparationMaterializationRequest {
                session_id: "test-session".into(),
                preparation_id: "prep-stale".into(),
                scene_revision: 7,
                requested_execution: requested_execution(),
                display_projection: json!({}),
            }),
        )
        .await
        .expect_err("a non-active preparation must be rejected before planning");

        assert_eq!(error.status, StatusCode::CONFLICT);
        assert_eq!(
            error.message,
            "current_live_preparation_materialization_id_mismatch"
        );
        std::fs::remove_dir_all(&temporary).unwrap();
    }

    #[tokio::test]
    async fn public_materialization_route_is_typed_and_session_scoped() {
        let openapi = crate::openapi_v2::openapi_json();
        let operation = &openapi["paths"]
            ["/v2/sessions/current/simulation/preparation/materialization"]["post"];
        assert_eq!(
            operation["requestBody"]["content"]["application/json"]["schema"]["$ref"],
            "#/components/schemas/LivePreparationMaterializationRequest"
        );

        let request = axum::http::Request::builder()
            .method("POST")
            .uri("/v2/sessions/current/simulation/preparation/materialization")
            .header(CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(
                json!({
                    "preparation_id": "prep-contract-test",
                    "scene_revision": 7
                })
                .to_string(),
            ))
            .unwrap();
        let response = crate::router_v2::build_v2_router()
            .with_state(
                crate::router_v2::tests::test_app_state_with_simulation_preparation("ready").await,
            )
            .oneshot(request)
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);

        let request = axum::http::Request::builder()
            .method("POST")
            .uri("/v2/sessions/current/simulation/preparation/materialization")
            .header(CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(
                json!({
                    "preparation_id": "prep-contract-test",
                    "scene_revision": 7,
                    "requested_execution": {
                        "backend": "fdm",
                        "device": "cpu",
                        "precision": "double",
                        "mode": "strict"
                    }
                })
                .to_string(),
            ))
            .unwrap();
        let response = crate::router_v2::build_v2_router()
            .with_state(
                crate::router_v2::tests::test_app_state_with_simulation_preparation("ready").await,
            )
            .oneshot(request)
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);

        let directory = tempfile::tempdir().unwrap();
        let temporary = directory.path();
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        // The helper writes its scene to the workspace before updating the
        // session store. Both must be private even on a read-only checkout.
        let fixture = Arc::get_mut(&mut state).unwrap();
        fixture.repo_root = temporary.to_owned();
        fixture.current_workspace_root = temporary.to_owned();
        set_active_preparation(&state, "prep-contract-test").await;
        if let Some(snapshot) = state.current_live_state.write().await.as_mut() {
            snapshot.scene_document = Some(scene_document_with_region_marker(7));
        }
        let store = fullmag_session::SessionStore::open(
            temporary
                .join(".fullmag")
                .join("local-live")
                .join("session-store"),
        )
        .unwrap();
        store
            .commit_run_catalog(&fullmag_session::FmsRunCatalog {
                schema_version: fullmag_session::FMS_RUN_CATALOG_SCHEMA.into(),
                run_id: "test-run".into(),
                revision: 1,
                updated_at: chrono::Utc::now(),
                tasks: Vec::new(),
            })
            .unwrap();

        let request = axum::http::Request::builder()
            .method("POST")
            .uri("/v2/sessions/current/simulation/preparation/materialization")
            .header(CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(
                json!({
                    "preparation_id": "prep-contract-test",
                    "scene_revision": 7
                })
                .to_string(),
            ))
            .unwrap();
        let response = crate::router_v2::build_v2_router()
            .with_state(state)
            .oneshot(request)
            .await
            .unwrap();
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        let resource: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(resource["disposition"], "accepted");
        assert_eq!(resource["preparation_id"], "prep-contract-test");
        assert_eq!(resource["scene_revision"], 7);
        assert_eq!(resource["run_id"], "test-run");
        assert!(resource["receipt_sha256"].as_str().is_some());
    }
}

#[cfg(test)]
mod live_publisher_epoch_tests {
    use super::*;

    async fn publish(
        state: &Arc<AppState>,
        session_id: &str,
        reject: bool,
    ) -> Result<Json<serde_json::Value>, ApiError> {
        sync_current_live_frame_update(
            state,
            CurrentLiveSyncKind::Snapshot,
            session_id,
            false,
            false,
            false,
            false,
            None,
            false,
            false,
            |_| {
                if reject {
                    Err(ApiError::conflict("fixture_rejected_frame"))
                } else {
                    Ok(true)
                }
            },
        )
        .await
    }

    async fn publish_scoped(
        state: &Arc<AppState>,
        path: &str,
        frame: serde_json::Value,
    ) -> serde_json::Value {
        use crate::router_v2::middleware::session_scope;
        use tower::ServiceExt;

        let scope = {
            let current = state.current_live_state.read().await;
            current_live_publisher_scope_header(state, current.as_ref().unwrap())
        };
        let app = Router::new()
            .route("/snapshot", post(sync_current_live_snapshot))
            .route("/session", post(sync_current_live_session_frame))
            .route_layer(axum::middleware::from_fn(
                session_scope::session_scope_middleware,
            ))
            .with_state(state.clone());
        let response = app
            .oneshot(
                axum::http::Request::post(path)
                    .header(CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, scope)
                    .body(axum::body::Body::from(serde_json::to_vec(&frame).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 65536)
            .await
            .unwrap();
        assert_eq!(status, StatusCode::OK, "{bytes:?}");
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn desktop_compute_gate_invalidates_solver_only_on_lifecycle_change() {
        let state = crate::router_v2::tests::test_app_state();
        let id = "desktop-waiting";
        let _ = publish(&state, id, false).await.unwrap();
        let mut events = state.current_live_realtime_events.subscribe();
        for changed in [true, false] {
            let ack = publish_scoped(
                &state,
                "/session",
                json!({"session_id": id, "session_status": "waiting_for_compute"}),
            )
            .await;
            let mut observed = Vec::new();
            while let Ok(event) = events.try_recv() {
                let event: LiveRealtimeServerEvent = serde_json::from_str(&event.json).unwrap();
                if let LiveRealtimeServerEvent::ResourceBatchChanged { payload, .. } = event {
                    for change in payload.changes {
                        if change.resource_id.as_deref() == Some("solver-status") {
                            assert!(matches!(change.resource, RealtimeResourceName::Simulation));
                            assert!(!payload.coalesced);
                            assert_eq!(
                                change.recommended_fetch.as_deref(),
                                Some("/v2/sessions/current/simulation/solver/status")
                            );
                            observed.push(change.revision);
                        }
                    }
                }
            }
            if changed {
                assert_eq!(observed, [ack["revision"].as_u64().unwrap()]);
            } else {
                assert!(observed.is_empty());
            }
        }
    }

    #[tokio::test]
    async fn first_accepted_publisher_frame_allocates_epoch_once() {
        let state = crate::router_v2::tests::test_app_state();
        let Json(first) = publish(&state, "publisher-session", false).await.unwrap();
        assert_eq!(state.current_live_session_epoch.load(Ordering::Acquire), 1);
        let unscoped = publish(&state, "publisher-session", false)
            .await
            .unwrap_err();
        assert_eq!(unscoped.status, StatusCode::CONFLICT);
        assert_eq!(unscoped.message, "current_live_publisher_scope_required");
        let next = publish_scoped(
            &state,
            "/snapshot",
            json!({"session_id": "publisher-session"}),
        )
        .await;
        assert_eq!(next["session_scope"], first["session_scope"]);
        assert_eq!(state.current_live_session_epoch.load(Ordering::Acquire), 1);
        assert!(publish(&state, "foreign-session", false).await.is_err());
        assert_eq!(state.current_live_session_epoch.load(Ordering::Acquire), 1);
        assert_eq!(
            state
                .current_live_state
                .read()
                .await
                .as_ref()
                .unwrap()
                .session
                .session_id,
            "publisher-session"
        );
    }

    #[tokio::test]
    async fn rejected_first_frame_does_not_allocate_epoch_or_publish_session() {
        let state = crate::router_v2::tests::test_app_state();
        assert!(publish(&state, "publisher-session", true).await.is_err());
        assert_eq!(state.current_live_session_epoch.load(Ordering::Acquire), 0);
        assert!(state.current_live_state.read().await.is_none());
        assert!(publish(&state, "publisher-session", false).await.is_ok());
        assert_eq!(state.current_live_session_epoch.load(Ordering::Acquire), 1);
    }

    #[tokio::test]
    async fn exhausted_epoch_does_not_wrap_or_publish_session() {
        let state = crate::router_v2::tests::test_app_state();
        state
            .current_live_session_epoch
            .store(u64::MAX, Ordering::Release);
        assert!(publish(&state, "publisher-session", false).await.is_err());
        assert_eq!(
            state.current_live_session_epoch.load(Ordering::Acquire),
            u64::MAX
        );
        assert!(state.current_live_state.read().await.is_none());
    }
}

async fn sync_current_live_frame_update<F>(
    state: &Arc<AppState>,
    kind: CurrentLiveSyncKind,
    session_id: &str,
    allow_previous_preview_fallback: bool,
    has_live_state_update: bool,
    has_scalar_row_update: bool,
    has_latest_fields_update: bool,
    preview_fields: Option<Vec<LivePreviewField>>,
    clear_preview_cache: bool,
    atomic_terminal_field_publish: bool,
    apply: F,
) -> Result<Json<serde_json::Value>, ApiError>
where
    F: FnOnce(&mut SessionStateResponse) -> Result<bool, ApiError>,
{
    let _session_transition = state.current_live_session_transition.lock().await;
    let sync_start = std::time::Instant::now();
    let admission_epoch = state.current_live_session_epoch.load(Ordering::Relaxed);
    let display_selection = state.current_display_selection.read().await.clone();
    let selected_cached_display_fields_match_selection = preview_fields
        .as_ref()
        .is_some_and(|fields| cached_display_fields_match_selection(fields, &display_selection));
    let has_cached_display_fields =
        clear_preview_cache || selected_cached_display_fields_match_selection;
    let preview_config = display_selection.preview_request();
    // Work on a clone and keep the last accepted snapshot visible while this
    // update derives previews/realtime resources. Taking the value out of the
    // lock makes readers observe `None` for the whole duration of a slow frame
    // and causes the UI session collection to report that no local session
    // exists.
    let (mut next, previous_snapshot) = {
        let current = state.current_live_state.read().await;
        match current.as_ref() {
            Some(existing) if existing.session.session_id == session_id => {
                require_current_live_publisher_scope(state, existing)?;
                let previous_snapshot = existing.clone();
                (previous_snapshot.clone(), Some(previous_snapshot))
            }
            Some(_) => return Err(ApiError::conflict("current_live_session_mismatch")),
            _ => {
                if router_v2::middleware::session_scope::current_expected_session_scope().is_some() {
                    return Err(ApiError::conflict_with_code(
                        "request_context_stale",
                        "request_context_stale",
                    ));
                }
                let is_retired = state.is_session_id_retired(session_id);
                let registry_non_empty = !state.all_live_sessions().is_empty();
                if !matches!(kind, CurrentLiveSyncKind::Snapshot)
                    || is_retired
                    || registry_non_empty
                {
                    return Err(ApiError::conflict(
                        "current_live_publisher_bootstrap_scope_invalid",
                    ));
                }
                (
                default_current_live_state(&CurrentLiveSnapshotRequest {
                    frozen_spins_runtime_status: None,
                    session_id: session_id.to_string(),
                    session: None,
                    session_status: None,
                    metadata: None,
                    mesh_workspace: None,
                    stage_execution: None,
                    simulation_preparation: None,
                    run: None,
                    live_state: None,
                    coupled_checkpoint: None,
                    latest_scalar_row: None,
                    latest_fields: None,
                    replace_latest_fields: false,
                    field_generation: None,
                    preview_fields: None,
                    clear_preview_cache: false,
                    engine_log: None,
                    solver_profile: None,
                    fem_mesh: None,
                }),
                None,
                )
            },
        }
    };
    // A legacy publisher may create the first session without going through
    // the v2 Create command. Validate epoch headroom now, and allocate the
    // process-monotonic epoch only after the complete frame has been accepted
    // under the transition lock.
    let first_session_min_epoch = if previous_snapshot.is_none() {
        let min_epoch = admission_epoch.checked_add(1).ok_or_else(|| {
            ApiError::conflict("current_live_session_epoch_exhausted")
        })?;
        if state.next_session_epoch.load(Ordering::Acquire) == u64::MAX {
            return Err(ApiError::conflict("current_live_session_epoch_exhausted"));
        }
        Some(min_epoch)
    } else {
        None
    };
    let previous_preview = next.preview.clone();
    let previous_preview_domain = previous_preview.as_ref()
        .map(|_| crate::session::current_live_field_domain_identity(&next));
    let previous_revisions = match previous_snapshot.as_ref() {
        Some(snapshot) => Some(
            current_live_realtime_state_from_snapshot(&state, snapshot, display_selection.revision)
                .await
                .revisions,
        ),
        None => None,
    };
    let apply_start = std::time::Instant::now();
    let applied = apply(&mut next);
    if matches!(applied, Ok(false)) {
        let scope = current_live_publisher_scope(state, &next);
        return Ok(Json(json!({"status": "ok", "session_scope": scope, "revision": next.state_version})));
    }
    if let Err(error) = applied {
        // Rejected stale ownership is an admission failure, not a failure of
        // the current publisher. An old sender must not degrade a new owner.
        if !matches!(error.code.as_deref(),
            Some("terminal_snapshot_owner_stale" | "terminal_snapshot_owner_busy")) {
            *state.current_live_connectivity.write().await =
                crate::schemas::status::SessionConnectivity::Degraded;
        }
        return Err(error);
    }
    let apply_ms = apply_start.elapsed().as_micros();
    next.display_selection = display_selection.clone();
    next.preview_config = preview_config.clone();
    // Expose the live session before hydrating the authoring scene.  Scene
    // export is a managed Python operation and may wait for a runner job for
    // tens of seconds; making the first live snapshot wait here leaves the
    // session collection empty while the UI is bootstrapping.  The authoring
    // scene is loaded lazily by get_or_load_current_live_scene_document once
    // the session has become visible.
    let has_fresh_preview = live_state_has_fresh_preview(next.live_state.as_ref());
    let should_rebuild_preview = !state.feature_flags.disable_preview_3d
        && (has_fresh_preview
            || has_latest_fields_update
            || has_cached_display_fields
            || (matches!(
                next.display_selection.selection.kind,
                fullmag_runner::DisplayKind::GlobalScalar
            ) && (has_live_state_update || has_scalar_row_update)));
    let previous_preview = previous_preview.filter(|_| {
        previous_preview_domain.is_some_and(|domain| domain == crate::session::current_live_field_domain_identity(&next))
    });
    let preview_start = std::time::Instant::now();
    next.preview = if should_rebuild_preview {
        let rebuilt = build_preview_state(&next, &next.display_selection, &preview_config);
        if allow_previous_preview_fallback {
            rebuilt.or(previous_preview)
        } else {
            rebuilt
        }
    } else {
        previous_preview
    };
    let preview_ms = preview_start.elapsed().as_micros();
    next.state_version = next.state_version.wrapping_add(1);
    let current_state_version = next.state_version;
    let command_completed_at_unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    if previous_snapshot.is_none() {
        live_command_journal::recover(state, &next).await?;
    }
    live_command_journal::mutate(state, &next, |ledger| {
        let stage_changed = reconcile_command_ledger_from_stage_execution(
            ledger,
            &next,
            command_completed_at_unix_ms,
        );
        let dispatched_changed = reconcile_dispatched_command_ledger_from_snapshot(
            ledger,
            &next,
            command_completed_at_unix_ms,
        );
        Ok(((), stage_changed || dispatched_changed))
    })
    .await?;
    if previous_snapshot.is_none() {
        live_command_journal::fail_unacknowledged_after_restart(state, &next).await?;
    }
    // These averages read every vector, so build them only for a reader.
    if tracing::enabled!(target: LIVE_SYNC_LOG_TARGET, tracing::Level::DEBUG) {
        let (preview_source_step, preview_vector_len, preview_vector_avg) =
            preview_debug_metrics(next.preview.as_ref());
        let live_mag_len = next
            .live_state
            .as_ref()
            .and_then(|state| state.latest_step.magnetization.as_ref())
            .map(|values| values.len())
            .unwrap_or(0);
        let live_mag_avg = next
            .live_state
            .as_ref()
            .and_then(|state| state.latest_step.magnetization.as_ref())
            .and_then(|values| average_vector_components(values, 3));
        tracing::debug!(
            target: LIVE_SYNC_LOG_TARGET,
            "sync -> live {} version={} session={} run={} step={} scalar_rows={} live_mag_len={} live_mag_avg={} preview={} preview_step={} preview_vec_len={} preview_vec_avg={} fields={} realtime_subscribers={}",
            kind.label(),
            current_state_version,
            next.session.session_id,
            next.run
                .as_ref()
                .map(|run| run.run_id.as_str())
                .unwrap_or("-"),
            next.live_state
                .as_ref()
                .map(|state| state.latest_step.step)
                .unwrap_or(0),
            next.scalar_rows.len(),
            live_mag_len,
            format_debug_vector_average(live_mag_avg),
            next.preview.is_some(),
            preview_source_step,
            preview_vector_len,
            format_debug_vector_average(preview_vector_avg),
            next.latest_fields.len(),
            state.current_live_realtime_events.receiver_count(),
        );
    }
    let realtime_state =
        current_live_realtime_state_from_snapshot(&state, &next, display_selection.revision).await;
    let frame_changes = current_live_frame_changes(
        &realtime_state,
        previous_revisions.as_ref(),
        previous_snapshot.as_ref(),
        &next,
    );
    let scalar_sample =
        if has_scalar_row_update
            && !has_nonphysical_latest_step(&next)
            && next.scalar_revision
                > previous_snapshot
                    .as_ref()
                    .map_or(0, |snapshot| snapshot.scalar_revision)
        {
            next.scalar_rows
                .last()
                .cloned()
                .map(|row| PendingRealtimeScalarSample {
                    session_id: next.session.session_id.clone(),
                    run_id: next.run.as_ref().map(|run| run.run_id.clone()),
                    revision: next.scalar_revision,
                    row,
                    terminal: next.live_state.as_ref().is_some_and(|live| {
                        live.latest_step.finished || live.status == "completed"
                    }) || matches!(
                        next.session.status.as_str(),
                        "completed" | "failed" | "cancelled"
                    ),
                })
        } else {
            None
        };
    if state.current_live_session_epoch.load(Ordering::Relaxed) != admission_epoch {
        return Err(ApiError::conflict("current_live_session_transitioned"));
    }
    let accepted_revision = next.state_version;
    let accepted_scope;
    if has_nonphysical_latest_step(&next) {
        // The transition lock also serializes delayed scalar flushes. Cancel
        // a pending physical sample before admitting diagnostic-only state.
        state
            .current_live_realtime_scalar_sample_qos
            .lock()
            .await
            .clear();
    }
    if next.session.session_dir.trim().is_empty() && !next.session.session_id.trim().is_empty() {
        let _ = session_files::ensure_snapshot_has_session_dir(&state.data_root_policy, &mut next);
    }
    let registered_bootstrap_session_id = first_session_min_epoch
        .is_some()
        .then(|| next.session.session_id.clone());
    {
        let mut current = state.current_live_state.write().await;
        let allocated_epoch = if let Some(min_epoch) = first_session_min_epoch {
            Some(state.allocate_live_session_epoch_at_least(min_epoch)?)
        } else {
            None
        };
        if let Some(ref bootstrap_id) = registered_bootstrap_session_id {
            if !state.try_claim_initial_bootstrap_session(
                bootstrap_id.clone(),
                state.bound_session.clone(),
            ) {
                return Err(ApiError::conflict(
                    "current_live_publisher_bootstrap_scope_invalid",
                ));
            }
        }
        if let Some(epoch) = allocated_epoch {
            state.bound_session.closed_tx.send_replace(false);
            state
                .current_live_session_epoch
                .store(epoch, Ordering::Release);
        }
        accepted_scope = current_live_publisher_scope(state, &next);
        *current = Some(next);
    }
    if let Some(bootstrap_id) = registered_bootstrap_session_id {
        state.ensure_session_projector(bootstrap_id, state.bound_session.clone());
    }
    if !matches!(kind, CurrentLiveSyncKind::AuthoringGridSnapshot) {
        crate::router_v2::handlers::sessions::status::record_current_live_heartbeat(state).await;
    }

    if let Some(sample) = scalar_sample {
        queue_current_live_realtime_scalar_sample(state.as_ref(), sample).await?;
    }

    if atomic_terminal_field_publish {
        publish_current_live_realtime_resource_changes_unsplit(
            state.as_ref(),
            realtime_state.session_id.clone(),
            realtime_state.run_id.clone(),
            frame_changes,
            false,
            0,
        )
        .await?;
    } else {
        publish_current_live_realtime_resource_changes(
            state.as_ref(),
            realtime_state.session_id,
            realtime_state.run_id,
            frame_changes,
            true,
            CURRENT_LIVE_REALTIME_COALESCE_WINDOW_MS,
        )
        .await?;
    }
    let sync_elapsed_us = sync_start.elapsed().as_micros();
    if sync_elapsed_us > 50_000 {
        eprintln!(
            "[fullmag-api] PERF: internal live {} sync took {:.1}ms (apply={:.1}ms preview={:.1}ms)",
            kind.label(),
            sync_elapsed_us as f64 / 1000.0,
            apply_ms as f64 / 1000.0,
            preview_ms as f64 / 1000.0,
        );
    }

    Ok(Json(serde_json::json!({ "status": "ok", "session_scope": accepted_scope, "revision": accepted_revision })))
}

#[allow(dead_code)]
async fn dequeue_current_live_command(
    State(state): State<Arc<AppState>>,
) -> Result<Response, ApiError> {
    let _permit = state.development_admission.admit().await?;
    let _transition = state.current_live_session_transition.lock().await;
    let command = take_next_current_control_command_after(&state, 0, None).await?;
    match command {
        Some(command) => Ok(Json(command).into_response()),
        None => Ok(StatusCode::NO_CONTENT.into_response()),
    }
}

async fn ensure_current_live_control_scope(state: &AppState) -> Result<String, ApiError> {
    let current = state.current_live_state.read().await;
    let epoch = state.current_live_session_epoch.load(Ordering::Acquire);
    let request_scope_epoch = format!("{}:{epoch}", state.request_scope_instance_id);
    let snapshot = current.as_ref().ok_or_else(|| {
        if router_v2::middleware::session_scope::current_expected_session_scope().is_some() {
            ApiError::conflict_with_code("request_context_stale", "request_context_stale")
        } else {
            ApiError::not_found("no active local live workspace")
        }
    })?;
    ensure_current_live_request_scope(snapshot, &request_scope_epoch)?;
    Ok(snapshot.session.session_id.clone())
}

async fn read_current_live_display_selection(
    State(state): State<Arc<AppState>>,
) -> Result<Json<CurrentDisplaySelection>, ApiError> {
    let _transition = state.current_live_session_transition.lock().await;
    let _ = ensure_current_live_control_scope(&state).await?;
    Ok(Json(state.current_display_selection.read().await.clone()))
}

async fn wait_current_live_control(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ControlWaitQuery>,
) -> Result<Response, ApiError> {
    let _ = ensure_current_live_control_scope(&state).await?;
    let after_seq = query.after_seq;
    let requested_session_id = query.session_id.clone();
    let grid_refresh_command_id = query.grid_refresh_command_id.clone();
    if let Some(command) = take_current_control_command_for_session(
        &state,
        after_seq,
        requested_session_id.as_deref(),
        grid_refresh_command_id.as_deref(),
    )
    .await?
    {
        return Ok(Json(command).into_response());
    }

    let timeout_ms = query.timeout_ms.clamp(100, 20_000);
    let mut rx = state.current_control_events.subscribe();
    let state_for_wait = Arc::clone(&state);
    let grid_refresh_command_id_for_wait = grid_refresh_command_id.clone();
    let waited = tokio::time::timeout(std::time::Duration::from_millis(timeout_ms), async move {
        loop {
            rx.changed()
                .await
                .map_err(|_| ApiError::internal("control command stream closed"))?;
            if let Some(command) = take_current_control_command_for_session(
                &state_for_wait,
                after_seq,
                requested_session_id.as_deref(),
                grid_refresh_command_id_for_wait.as_deref(),
            )
            .await?
            {
                return Ok::<SessionCommand, ApiError>(command);
            }
        }
    })
    .await;

    match waited {
        Ok(Ok(command)) => Ok(Json(command).into_response()),
        Ok(Err(error)) => Err(error),
        Err(_) => Ok(StatusCode::NO_CONTENT.into_response()),
    }
}

async fn take_current_control_command_for_session(
    state: &Arc<AppState>,
    after_seq: u64,
    requested_session_id: Option<&str>,
    grid_refresh_command_id: Option<&str>,
) -> Result<Option<SessionCommand>, ApiError> {
    let _permit = state.development_admission.admit().await?;
    let _transition = state.current_live_session_transition.lock().await;
    let current_session_id = ensure_current_live_control_scope(state).await?;
    if let Some(requested_session_id) = requested_session_id {
        if current_session_id != requested_session_id {
            return Ok(None);
        }
    }
    take_next_current_control_command_after(state, after_seq, grid_refresh_command_id).await
}

#[allow(dead_code)]
async fn read_current_live_artifact(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ArtifactFileQuery>,
) -> Result<Response, ApiError> {
    let current = state.current_live_state.read().await;
    let snapshot = current
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    let artifact_dir = current_artifact_dir(snapshot)
        .ok_or_else(|| ApiError::not_found("no artifact directory for the active workspace"))?;
    drop(current);

    let relative = sanitize_artifact_relative_path(&query.path)?;
    let artifact_path = artifact_dir.join(&relative);
    if !artifact_path.exists() || !artifact_path.is_file() {
        return Err(ApiError::not_found(format!(
            "artifact '{}' was not found",
            query.path
        )));
    }

    let content_type = match artifact_path.extension().and_then(|ext| ext.to_str()) {
        Some("json") => "application/json; charset=utf-8",
        Some("csv") => "text/csv; charset=utf-8",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    };
    let bytes = std::fs::read(&artifact_path)
        .map_err(|error| ApiError::internal(format!("failed to read artifact: {}", error)))?;
    Ok(([(CONTENT_TYPE, content_type)], bytes).into_response())
}

async fn build_current_live_realtime_hello_event(
    state: &AppState,
    context: &CurrentLiveRequestContext,
) -> Result<LiveRealtimeServerEvent, ApiError> {
    let snapshot = state
        .current_live_state
        .read()
        .await
        .as_ref()
        .cloned()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    let display_revision = state.current_display_selection.read().await.revision;
    let realtime_state =
        current_live_realtime_state_from_snapshot(state, &snapshot, display_revision).await;
    let replay = state.current_live_realtime_replay.lock().await;
    let current_seq = state.current_live_realtime_next_seq.load(Ordering::Relaxed);
    let replay_available_after_seq =
        current_live_realtime_available_after_seq(&replay, current_seq);
    Ok(LiveRealtimeServerEvent::Hello {
        seq: current_seq,
        ts: realtime_timestamp_now(),
        session_id: realtime_state.session_id.clone(),
        run_id: realtime_state.run_id.clone(),
        contract_version: current_live_realtime_contract_version().to_string(),
        payload: HelloPayload {
            server_time: realtime_timestamp_now(),
            request_scope_epoch: context.request_scope_epoch.clone(),
            replay_available_after_seq,
            current_seq,
            resource_revisions: realtime_state.revisions,
            communication_policy: state
                .current_live_realtime_policy
                .read()
                .await
                .effective
                .clone(),
        },
    })
}

async fn build_current_live_realtime_resync_event(
    state: &AppState,
    session_id: String,
    run_id: Option<String>,
    expected_after: Option<u64>,
    reason: &str,
) -> LiveRealtimeServerEvent {
    let replay = state.current_live_realtime_replay.lock().await;
    let current_seq = state.current_live_realtime_next_seq.load(Ordering::Relaxed);
    let replay_available_after_seq =
        current_live_realtime_available_after_seq(&replay, current_seq);
    LiveRealtimeServerEvent::ResyncRequired {
        seq: current_seq,
        ts: realtime_timestamp_now(),
        session_id,
        run_id,
        contract_version: current_live_realtime_contract_version().to_string(),
        payload: ResyncRequiredPayload {
            reason: reason.to_string(),
            expected_after,
            replay_available_after_seq,
        },
    }
}

fn encode_current_live_realtime_event(event: &LiveRealtimeServerEvent) -> Result<String, ApiError> {
    serde_json::to_string(event).map_err(|error| {
        ApiError::internal(format!(
            "failed to serialize realtime websocket event: {error}"
        ))
    })
}

async fn send_current_live_realtime_record(
    socket: &mut WebSocket,
    event: CurrentLiveRealtimeEvent,
    last_sent_seq: &mut u64,
) -> bool {
    if event.seq <= *last_sent_seq {
        return true;
    }
    if socket.send(Message::Text(event.json.into())).await.is_err() {
        return false;
    }
    *last_sent_seq = event.seq;
    true
}

pub(crate) async fn handle_current_live_realtime_ws(
    mut socket: WebSocket,
    state: Arc<AppState>,
    context: CurrentLiveRequestContext,
    after_seq: u64,
) {
    let mut closed_rx = state.closed_tx.subscribe();
    if *closed_rx.borrow() || !current_live_realtime_ws_scope_active(&state, &context).await {
        return;
    }
    let mut rx = state.current_live_realtime_events.subscribe();
    let hello = match build_current_live_realtime_hello_event(&state, &context).await {
        Ok(event) => event,
        Err(error) => {
            tracing::warn!("failed to build realtime hello event: {:?}", error);
            return;
        }
    };
    let (session_id, run_id, replay_available_after_seq, current_seq) = match &hello {
        LiveRealtimeServerEvent::Hello {
            session_id,
            run_id,
            payload,
            ..
        } => (
            session_id.clone(),
            run_id.clone(),
            payload.replay_available_after_seq,
            payload.current_seq,
        ),
        _ => return,
    };
    let hello_json = match encode_current_live_realtime_event(&hello) {
        Ok(json) => json,
        Err(error) => {
            tracing::warn!("failed to encode realtime hello event: {:?}", error);
            return;
        }
    };
    if !current_live_realtime_ws_scope_active(&state, &context).await {
        return;
    }
    if socket.send(Message::Text(hello_json.into())).await.is_err() {
        return;
    }

    let mut last_sent_seq = after_seq.min(current_seq);
    if after_seq > current_seq || (after_seq > 0 && after_seq < replay_available_after_seq) {
        if !current_live_realtime_ws_scope_active(&state, &context).await {
            return;
        }
        let resync = build_current_live_realtime_resync_event(
            &state,
            session_id.clone(),
            run_id.clone(),
            Some(after_seq),
            "sequence_gap",
        )
        .await;
        match encode_current_live_realtime_event(&resync) {
            Ok(json) => {
                if socket.send(Message::Text(json.into())).await.is_err() {
                    return;
                }
            }
            Err(error) => {
                tracing::warn!("failed to encode realtime resync event: {:?}", error);
                return;
            }
        }
    } else if after_seq > 0 {
        let replay_events = {
            let replay = state.current_live_realtime_replay.lock().await;
            replay
                .iter()
                .filter(|event| event.seq > after_seq)
                .cloned()
                .collect::<Vec<_>>()
        };
        for event in replay_events {
            if !current_live_realtime_ws_scope_active(&state, &context).await {
                return;
            }
            if !send_current_live_realtime_record(&mut socket, event, &mut last_sent_seq).await {
                return;
            }
        }
    }

    let mut heartbeat_deadline =
        Instant::now() + current_live_realtime_heartbeat_duration(&state).await;

    if *closed_rx.borrow() || !current_live_realtime_ws_scope_active(&state, &context).await {
        let _ = tokio::time::timeout(
            Duration::from_millis(200),
            socket.send(Message::Close(None)),
        )
        .await;
        return;
    }

    loop {
        tokio::select! {
            changed = closed_rx.changed() => {
                if changed.is_err()
                    || *closed_rx.borrow()
                    || !current_live_realtime_ws_scope_active(&state, &context).await
                {
                    let _ = tokio::time::timeout(
                        Duration::from_millis(200),
                        socket.send(Message::Close(None)),
                    )
                    .await;
                    break;
                }
            }
            result = rx.recv() => {
                if !current_live_realtime_ws_scope_active(&state, &context).await {
                    break;
                }
                match result {
                    Ok(event) => {
                        if event.seq <= last_sent_seq {
                            continue;
                        }
                        if !send_current_live_realtime_record(
                            &mut socket,
                            event,
                            &mut last_sent_seq,
                        ).await {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let resync = build_current_live_realtime_resync_event(
                            &state,
                            session_id.clone(),
                            run_id.clone(),
                            Some(last_sent_seq),
                            "sequence_gap",
                        ).await;
                        match encode_current_live_realtime_event(&resync) {
                            Ok(json) => {
                                if socket.send(Message::Text(json.into())).await.is_err() {
                                    break;
                                }
                            }
                            Err(error) => {
                                tracing::warn!("failed to encode realtime lag resync event: {:?}", error);
                                break;
                            }
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            _ = sleep_until(heartbeat_deadline) => {
                if !current_live_realtime_ws_scope_active(&state, &context).await {
                    break;
                }
                let heartbeat_policy = state
                    .current_live_realtime_policy
                    .read()
                    .await
                    .effective
                    .clone();
                heartbeat_deadline = Instant::now()
                    + Duration::from_millis(u64::from(heartbeat_policy.ws_heartbeat_ms.max(250)));
                if !heartbeat_policy.heartbeat_enabled {
                    continue;
                }
                let heartbeat_event = LiveRealtimeServerEvent::Heartbeat {
                    seq: state.current_live_realtime_next_seq.load(Ordering::Relaxed),
                    ts: realtime_timestamp_now(),
                    session_id: session_id.clone(),
                    run_id: run_id.clone(),
                    contract_version: current_live_realtime_contract_version().to_string(),
                    payload: HeartbeatPayload {
                        current_seq: state.current_live_realtime_next_seq.load(Ordering::Relaxed),
                    },
                };
                match encode_current_live_realtime_event(&heartbeat_event) {
                    Ok(json) => {
                        if socket.send(Message::Text(json.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(error) => {
                        tracing::warn!("failed to encode realtime heartbeat event: {:?}", error);
                        break;
                    }
                }
            }
            msg = socket.recv() => {
                if !current_live_realtime_ws_scope_active(&state, &context).await {
                    break;
                }
                match msg {
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(Message::Ping(payload))) => {
                        if socket.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

async fn current_live_realtime_ws_scope_active(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
) -> bool {
    let _transition = state.current_live_session_transition.lock().await;
    validate_current_live_request_context(state, context)
        .await
        .is_ok()
}

async fn current_live_realtime_heartbeat_duration(state: &AppState) -> Duration {
    let heartbeat_ms = state
        .current_live_realtime_policy
        .read()
        .await
        .effective
        .ws_heartbeat_ms
        .max(250);
    Duration::from_millis(u64::from(heartbeat_ms))
}

#[derive(Debug)]
pub(crate) enum SessionAssetImportOutcome {
    Imported(SessionAssetImportResponse),
    LimitGate(crate::schemas::projects::ProjectFromScriptLimitGateResource),
}

pub(crate) async fn import_asset_for_current_workspace(
    state: &Arc<AppState>,
    request_context: &CurrentLiveRequestContext,
    req: ImportSessionAssetRequest,
) -> Result<SessionAssetImportOutcome, ApiError> {
    // Pin the workspace before writing files, and retain ownership through
    // artifact-index refresh and realtime publication.
    let _transition = state.current_live_session_transition.lock().await;
    validate_current_live_request_context(state, request_context).await?;
    let (session_id, imports_dir) = {
        let current = state.current_live_state.read().await;
        let snapshot = current
            .as_ref()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        ensure_current_live_request_context(
            snapshot,
            request_context,
            state.current_live_session_epoch.load(Ordering::Acquire),
        )?;
        let session_id = snapshot.session.session_id.clone();
        let artifact_dir = current_artifact_dir(snapshot)
            .unwrap_or_else(|| state.current_workspace_root.join("artifacts"));
        (session_id, artifact_dir.join("imports"))
    };

    let imported = import_asset_into_dir(
        state, &session_id, imports_dir.clone(), req, Some(request_context),
    )?;
    let response = match imported {
        SessionAssetImportOutcome::Imported(response) => response,
        SessionAssetImportOutcome::LimitGate(gate) => {
            return Ok(SessionAssetImportOutcome::LimitGate(gate));
        }
    };
    validate_current_live_request_context(state, request_context).await?;
    let artifacts = read_artifacts_from_dir(imports_dir.parent())?;
    validate_current_live_request_context(state, request_context).await?;
    let realtime_state = {
        let mut current = state.current_live_state.write().await;
        let snapshot = current
            .as_mut()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        ensure_current_live_request_context(
            snapshot,
            request_context,
            state.current_live_session_epoch.load(Ordering::Acquire),
        )?;
        snapshot.artifacts = artifacts;
        current_live_realtime_state_from_snapshot(
            state,
            snapshot,
            snapshot.display_selection.revision,
        )
        .await
    };
    let session_epoch = state.current_live_session_epoch.load(Ordering::Acquire);
    {
        let current = state.current_live_state.read().await;
        let snapshot = current
            .as_ref()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        ensure_current_live_request_context(snapshot, request_context, session_epoch)?;
    }
    publish_current_live_realtime_batch_changed(state, &realtime_state, false, 0).await?;
    Ok(SessionAssetImportOutcome::Imported(response))
}

fn import_asset_into_dir(
    state: &AppState,
    session_id: &str,
    imports_dir: PathBuf,
    req: ImportSessionAssetRequest,
    request_context: Option<&CurrentLiveRequestContext>,
) -> Result<SessionAssetImportOutcome, ApiError> {
    let safe_file_name = sanitize_file_name(&req.file_name);
    if safe_file_name.is_empty() {
        return Err(ApiError::bad_request("file_name must not be empty"));
    }

    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&req.content_base64)
        .map_err(|error| ApiError::bad_request(format!("invalid base64 payload: {}", error)))?;

    // Parse before publishing either the file or its manifest. A malformed
    // upload must not leave an orphaned, unvalidated source in the workspace.
    let summary = summarize_uploaded_asset(&safe_file_name, &bytes)?;
    let content_sha256 = fullmag_session::hex_sha256(&bytes);
    if safe_file_name.to_ascii_lowercase().ends_with(".stl") {
        if let Some(context) = request_context {
            use crate::resource_limits::{LimitId, LimitsPolicy};
            use crate::router_v2::handlers::persistence::script_project::limit_approval::check_import_limits;
            use crate::router_v2::handlers::workspace_limits::{map_policy_error, workspace_db_path};

            let path = workspace_db_path(state)?;
            let policy = LimitsPolicy::load(&path).map_err(map_policy_error)?;
            let warnings: Vec<_> = policy
                .maximum_warning(LimitId::StlImportBytes, bytes.len() as u64, None)
                .into_iter()
                .collect();
            let import_identity = fullmag_session::canonical_json_sha256(&serde_json::json!({
                "operation": "session_stl_asset_import",
                "session_id": context.session_id,
                "session_epoch": context.session_epoch,
                "request_scope_epoch": context.request_scope_epoch,
                "file_name": safe_file_name,
                "target_realization": req.target_realization,
                "content_sha256": content_sha256,
            }));
            if let Some(gate) = check_import_limits(
                &path, &import_identity, &warnings, &policy, req.limit_consent,
            )? {
                return Ok(SessionAssetImportOutcome::LimitGate(gate));
            }
        }
    } else if req.limit_consent.is_some() {
        return Err(ApiError::bad_request("import consent applies to STL assets"));
    }
    std::fs::create_dir_all(&imports_dir)?;

    let asset_id = format!("asset-{}", uuid_v4_hex());
    let stored_name = format!("{}-{}", asset_id, safe_file_name);
    let stored_path = imports_dir.join(&stored_name);
    let artifact_ref = format!("imports/{stored_name}");
    std::fs::write(&stored_path, &bytes)?;
    let response = SessionAssetImportResponse {
        content_sha256: Some(content_sha256),
        asset_id: asset_id.clone(),
        session_id: session_id.to_string(),
        artifact_ref,
        stored_path: make_repo_relative(&state.repo_root, &stored_path),
        target_realization: req.target_realization,
        summary,
    };

    let manifest_path = imports_dir.join(format!("{}.asset.json", asset_id));
    let manifest_text = serde_json::to_string_pretty(&response).map_err(|error| {
        ApiError::internal(format!("failed to serialize asset manifest: {}", error))
    })?;
    std::fs::write(manifest_path, manifest_text)?;

    Ok(SessionAssetImportOutcome::Imported(response))
}

#[allow(dead_code)]
async fn sync_current_live_script(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ScriptSyncRequest>,
) -> Result<Json<ScriptSyncResponse>, ApiError> {
    crate::script::sync_current_live_script_with_request(&state, req)
        .await
        .map(Json)
}

async fn load_scene_document_state_async(
    state: &AppState,
    script_path: &Path,
) -> Result<SceneDocument, ApiError> {
    let repo_root = state.repo_root.clone();
    let workspace_root = state.current_workspace_root.clone();
    let script_path = script_path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        load_scene_document_state(&repo_root, &workspace_root, &script_path)
    })
    .await
    .map_err(|error| ApiError::internal(format!("scene document helper task failed: {error}")))?
}

pub(crate) async fn capture_current_live_request_context(
    state: &Arc<AppState>,
) -> Result<CurrentLiveRequestContext, ApiError> {
    let _transition = state.current_live_session_transition.lock().await;
    capture_current_live_read_context(state).await
}

pub(crate) fn missing_current_live_workspace_error() -> ApiError {
    if let Some(
        crate::router_v2::middleware::session_target::RequestedSessionTarget::Explicit(
            requested_id,
        ),
    ) = crate::router_v2::middleware::session_target::current_requested_session_target()
    {
        return ApiError::not_found_with_code(
            "session_not_found",
            format!("live session '{requested_id}' was not found"),
        );
    }
    ApiError::not_found("no active local live workspace")
}

/// Capture a committed snapshot identity for read-only resources without
/// waiting behind long mutation commits. Consumers must validate this context
/// against the snapshot they actually read; mutation callers retain the
/// transition-fenced capture above.
pub(crate) async fn capture_current_live_read_context(
    state: &Arc<AppState>,
) -> Result<CurrentLiveRequestContext, ApiError> {
    let current = state.current_live_state.read().await;
    let session_epoch = state.current_live_session_epoch.load(Ordering::Acquire);
    let request_scope_epoch = format!("{}:{session_epoch}", state.request_scope_instance_id);
    let snapshot = current.as_ref().ok_or_else(|| {
        if crate::router_v2::middleware::session_scope::current_expected_session_scope().is_some() {
            ApiError::conflict_with_code("request_context_stale", "request_context_stale")
        } else {
            missing_current_live_workspace_error()
        }
    })?;
    ensure_current_live_request_scope(snapshot, &request_scope_epoch)?;
    Ok(CurrentLiveRequestContext {
        session_id: snapshot.session.session_id.clone(),
        run_id: non_empty_identity(&snapshot.session.run_id),
        session_epoch,
        request_scope_epoch,
    })
}

/// Like [`capture_current_live_request_context`], but an empty workspace
/// yields `None` instead of a 404. Used by operations that legitimately start
/// from no active workspace (for example importing a saved archive after a
/// restart); there is no live session identity to fence against in that case.
pub(crate) async fn capture_optional_current_live_request_context(
    state: &Arc<AppState>,
) -> Result<Option<CurrentLiveRequestContext>, ApiError> {
    if state.current_live_state.read().await.is_none() {
        if let Some(
            crate::router_v2::middleware::session_target::RequestedSessionTarget::Explicit(
                ref target_id,
            ),
        ) = crate::router_v2::middleware::session_target::current_requested_session_target()
        {
            return Err(ApiError::not_found_with_code(
                "session_not_found",
                format!("live session '{target_id}' was not found"),
            ));
        }
        if crate::router_v2::middleware::session_scope::current_expected_session_scope().is_some() {
            return Err(ApiError::conflict_with_code(
                "request_context_stale",
                "request_context_stale",
            ));
        }
        return Ok(None);
    }
    capture_current_live_request_context(state).await.map(Some)
}

fn non_empty_identity(value: &str) -> Option<String> {
    (!value.trim().is_empty()).then(|| value.to_string())
}

pub(crate) fn ensure_current_live_request_scope(
    snapshot: &SessionStateResponse,
    request_scope_epoch: &str,
) -> Result<(), ApiError> {
    if let Some(
        crate::router_v2::middleware::session_target::RequestedSessionTarget::Explicit(
            ref requested_id,
        ),
    ) = crate::router_v2::middleware::session_target::current_requested_session_target()
    {
        if snapshot.session.session_id != *requested_id {
            return Err(ApiError::not_found_with_code(
                "session_not_found",
                format!("live session '{requested_id}' was not found"),
            ));
        }
    }
    let Some(expected) =
        crate::router_v2::middleware::session_scope::current_expected_session_scope()
    else {
        return Ok(());
    };
    let actual_epoch = crate::router_v2::handlers::sessions::current_live_session_epoch(snapshot);
    if expected.session_id != snapshot.session.session_id
        || expected.session_epoch != actual_epoch
        || expected.request_scope_epoch != request_scope_epoch
    {
        return Err(ApiError::conflict_with_code(
            "request_context_stale",
            "request_context_stale",
        ));
    }
    Ok(())
}

pub(crate) fn ensure_current_live_request_context(
    snapshot: &SessionStateResponse,
    context: &CurrentLiveRequestContext,
    session_epoch: u64,
) -> Result<(), ApiError> {
    ensure_current_live_request_scope(snapshot, &context.request_scope_epoch)?;
    let current_run_id = non_empty_identity(&snapshot.session.run_id);
    if session_epoch != context.session_epoch
        || snapshot.session.session_id != context.session_id
        || current_run_id != context.run_id
    {
        return Err(ApiError::conflict_with_code(
            "request_context_stale",
            "request_context_stale",
        ));
    }
    Ok(())
}

pub(crate) async fn validate_current_live_request_context(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
) -> Result<(), ApiError> {
    let session_epoch = state.current_live_session_epoch.load(Ordering::Acquire);
    let current = state.current_live_state.read().await;
    let snapshot = current
        .as_ref()
        .ok_or_else(missing_current_live_workspace_error)?;
    ensure_current_live_request_context(snapshot, context, session_epoch)
}

pub(crate) async fn get_or_load_current_live_scene_document(
    state: &Arc<AppState>,
) -> Result<SceneDocument, ApiError> {
    Box::pin(get_or_load_current_live_scene_document_with_context(state, None)).await
}

pub(crate) async fn get_or_load_current_live_scene_document_for_context(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
) -> Result<SceneDocument, ApiError> {
    Box::pin(get_or_load_current_live_scene_document_with_context(state, Some(context))).await
}

async fn get_or_load_current_live_scene_document_with_context(
    state: &Arc<AppState>,
    context: Option<&CurrentLiveRequestContext>,
) -> Result<SceneDocument, ApiError> {
    if let Some(context) = context {
        validate_current_live_request_context(state, context).await?;
    }
    let script_path = {
        let current = state.current_live_state.read().await;
        let snapshot = current
            .as_ref()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        if let Some(context) = context {
            ensure_current_live_request_context(
                snapshot,
                context,
                state.current_live_session_epoch.load(Ordering::Acquire),
            )?;
        }
        if let Some(scene_document) = snapshot.scene_document.clone() {
            return Ok(scene_document);
        }
        let script_path = snapshot.session.script_path.trim();
        if script_path.is_empty() {
            return Err(ApiError::not_found(
                "no scene document available for current workspace",
            ));
        }
        script_path.to_string()
    };

    // Diagnostic reads may expose the retained model after a runtime
    // failure, but must never re-execute Python to reconstruct a scene.
    if state.development_admission.refresh_runtime_failure_fence().await != Some(false) {
        return Err(ApiError::with_status_and_code(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "retained_scene_unavailable",
            "No retained scene is available. Script loading is disabled after a runtime failure; inspect diagnostics before a managed restart.",
        ));
    }

    // Scene export invokes the Python helper and must not run while the
    // current-state write lock is held. Otherwise one slow helper request
    // blocks the session list and the browser reports no local session.
    let mut current_scene = load_scene_document_state_async(state, Path::new(&script_path)).await?;
    normalize_scene_document_magnetization_assets(&mut current_scene);
    let builder_adapter = scene_document_builder_projection(&current_scene).ok();
    let hydrated_synced_script = std::fs::read(&script_path)
        .ok()
        .and_then(|bytes| {
            crate::script::canonical_scene_document_sha256(&current_scene)
                .ok()
                .map(|scene_sha256| crate::types::SyncedCanonicalScript {
                    path: PathBuf::from(&script_path),
                    scene_revision: current_scene.revision,
                    scene_sha256,
                    script_sha256: fullmag_session::hex_sha256(&bytes),
                })
        });

    let can_publish = state.development_admission.refresh_runtime_failure_fence().await == Some(false);
    // Revalidate the pinned identity after the slow helper and serialize the
    // final publication with session transitions. A replaced `current`
    // workspace can therefore never receive the old request's scene.
    let _transition = state.current_live_session_transition.lock().await;
    let mut current = state.current_live_state.write().await;
    let snapshot = current
        .as_mut()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    if let Some(context) = context {
        ensure_current_live_request_context(
            snapshot,
            context,
            state.current_live_session_epoch.load(Ordering::Acquire),
        )?;
    }
    if snapshot.scene_document.is_none() {
        if !can_publish || state.development_admission.runtime_failure_reason().is_some() {
            return Err(ApiError::with_status_and_code(
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "retained_scene_unavailable",
                "Runtime failed while the scene was loading; the retained workspace was not changed. Inspect diagnostics before a managed restart.",
            ));
        }
        snapshot.builder_adapter = builder_adapter;
        snapshot.scene_document = Some(current_scene);
        if let Some(synced) = hydrated_synced_script {
            let mut last_synced = state.last_synced_canonical_script.write().await;
            if last_synced.is_none() {
                *last_synced = Some(synced);
            }
        }
    }
    snapshot
        .scene_document
        .clone()
        .ok_or_else(|| ApiError::not_found("no scene document available for current workspace"))
}

#[cfg(test)]
pub(crate) async fn commit_current_live_scene_document(
    state: &Arc<AppState>,
    scene_document: SceneDocument,
) -> Result<SceneDocument, ApiError> {
    Box::pin(commit_current_live_scene_document_with_context(
        state,
        None,
        scene_document,
        None,
        false,
        None,
    ))
    .await
    .map(|(scene, _)| scene)
}

pub(crate) async fn commit_current_live_scene_document_for_context(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    scene_document: SceneDocument,
) -> Result<SceneDocument, ApiError> {
    Box::pin(commit_current_live_scene_document_with_context(
        state,
        Some(context),
        scene_document,
        None,
        false,
        None,
    ))
    .await
    .map(|(scene, _)| scene)
}

pub(crate) async fn commit_current_live_replaced_scene_document_for_context(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    scene_document: SceneDocument,
) -> Result<SceneDocument, ApiError> {
    Box::pin(commit_current_live_scene_document_with_context(
        state,
        Some(context),
        scene_document,
        None,
        true,
        None,
    ))
    .await
    .map(|(scene, _)| scene)
}

pub(crate) async fn commit_current_live_scene_document_for_context_under_transition_lock(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    scene_document: SceneDocument,
    held_transition: &tokio::sync::MutexGuard<'_, ()>,
) -> Result<SceneDocument, ApiError> {
    Box::pin(commit_current_live_scene_document_with_context(
        state,
        Some(context),
        scene_document,
        None,
        false,
        Some(held_transition),
    ))
    .await
    .map(|(scene, _)| scene)
}

pub(crate) async fn commit_current_live_magnetization_apply(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    scene_document: SceneDocument,
    apply: &crate::live_authored_initial_state::MagnetizationApply,
) -> Result<(SceneDocument, crate::schemas::authoring::MagnetizationApplyReceiptResource), ApiError> {
    let (scene, receipt) = Box::pin(commit_current_live_scene_document_with_context(
        state,
        Some(context),
        scene_document,
        Some(apply),
        false,
        None,
    ))
    .await?;
    let receipt = receipt.ok_or_else(|| ApiError::internal("magnetization apply has no receipt"))?;
    Ok((scene, receipt))
}

/// Shared scene-mutation transaction for `POST /model/script/apply` and
/// `POST /model/script/restore` (ADR 0091): routes both script-driven scene updates
/// through the exact same damping preparation, run-lock enforcement, region realization,
/// live magnetization rebuild, preview rebuild, `mesh_revision`/`mesh_build_revision`
/// invalidation, and identity-fenced thin WS batch publication as ordinary scene edits.
pub(crate) async fn commit_current_live_scene_document_with_script_mutation<Pre, Commit, T>(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    scene_document: SceneDocument,
    pre_validate: Pre,
    commit_script_state: Commit,
) -> Result<(SceneDocument, T, String), ApiError>
where
    Pre: FnOnce(&mut SessionStateResponse, &mut SceneDocument) -> Result<(), ApiError>,
    Commit: FnOnce(&mut SessionStateResponse, &SceneDocument) -> T,
{
    Box::pin(commit_current_live_scene_document_with_sync_publish(
        state,
        context,
        scene_document,
        None,
        None,
        pre_validate,
        |_, _| Ok(()),
        commit_script_state,
    ))
    .await
}

/// Variant of [`commit_current_live_scene_document_with_script_mutation`] that
/// also supports an atomic pre-commit side effect (`before_commit`, executed
/// AFTER all validations/damping/run-lock checks pass and BEFORE mutating
/// `snapshot`), an atomic `last_synced_canonical_script` update while still
/// holding the session transition and state write locks, and optionally
/// reusing an already-held `current_live_session_transition` guard.
pub(crate) async fn commit_current_live_scene_document_with_sync_publish<
    Pre,
    BeforeCommit,
    Commit,
    T,
>(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    mut scene_document: SceneDocument,
    synced_script_target: Option<(PathBuf, String)>,
    existing_transition: Option<&tokio::sync::MutexGuard<'_, ()>>,
    pre_validate: Pre,
    before_commit: BeforeCommit,
    commit_script_state: Commit,
) -> Result<(SceneDocument, T, String), ApiError>
where
    Pre: FnOnce(&mut SessionStateResponse, &mut SceneDocument) -> Result<(), ApiError>,
    BeforeCommit: FnOnce(&SessionStateResponse, &SceneDocument) -> Result<(), ApiError>,
    Commit: FnOnce(&mut SessionStateResponse, &SceneDocument) -> T,
{
    validate_current_live_request_context(state, context).await?;
    normalize_scene_document_magnetization_assets(&mut scene_document);
    normalize_scene_document_study_pipeline_labels(&mut scene_document);
    let prepared_damping =
        crate::live_authored_damping::prepare(state, Some(context), &scene_document).await?;
    let (scene_document, script_outcome, realtime_snapshot, display_revision, scope_header) = {
        let _owned_transition = match existing_transition {
            Some(_) => None,
            None => Some(state.current_live_session_transition.lock().await),
        };
        let mut current = state.current_live_state.write().await;
        let snapshot = current
            .as_mut()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        ensure_current_live_request_context(
            snapshot,
            context,
            state.current_live_session_epoch.load(Ordering::Acquire),
        )?;
        pre_validate(snapshot, &mut scene_document)?;
        if let Some(ref storage) = scene_document.study.output_storage {
            let session_dir = router_v2::handlers::fs::snapshot_session_dir(snapshot);
            router_v2::handlers::platform::output_storage::validate_output_storage_paths_policy(
                storage.output_dir.as_deref(),
                storage.temp_dir.as_deref(),
                &state.data_root_policy,
                session_dir.as_deref(),
            )?;
        }
        if let Some(prev) = snapshot.scene_document.as_ref() {
            if scene_document.scene.id.trim().is_empty() && !prev.scene.id.trim().is_empty() {
                scene_document.scene.id = prev.scene.id.clone();
            }
        }
        scene_document.version = "scene.v2".to_string();

        if let Some(damping) = prepared_damping.as_ref() {
            damping.validate(state, snapshot)?;
        }
        let retired = crate::live_execution_binding::validate_active_scene_mutation(
            state,
            snapshot,
            &scene_document,
            false,
        )
        .await?;
        let previous_scene = snapshot.scene_document.clone();
        let metadata_only = previous_scene.as_ref().is_some_and(|before| {
            fullmag_authoring::scene_execution_input_identity(before)
                .ok()
                .zip(fullmag_authoring::scene_execution_input_identity(&scene_document).ok())
                .is_some_and(|(before, after)| before == after)
        });
        let run_locked = snapshot.runtime_status.is_busy
            || snapshot.runtime_status.code == "paused"
            || snapshot.run.as_ref().is_some_and(|run| {
                !matches!(
                    run.status.as_str(),
                    "completed"
                        | "succeeded"
                        | "failed"
                        | "cancelled"
                        | "stopped"
                        | "closed"
                        | "waiting_for_compute"
                        | "waiting_for_solve"
                )
            });
        if !metadata_only && run_locked {
            return Err(ApiError::conflict_with_code(
                "accepted_execution_input_locked",
                "finish or stop the active run before changing geometry, materials, initial state, stages, runtime, or outputs; your buffer remains intact",
            ));
        }

        let next_revision = previous_scene
            .as_ref()
            .map(|current_scene| current_scene.revision.saturating_add(1))
            .unwrap_or_else(|| scene_document.revision.saturating_add(1).max(1));
        scene_document.revision = next_revision;
        let synced_record = if let Some((path, script_sha256)) = synced_script_target {
            let scene_sha256 = crate::script::canonical_scene_document_sha256(&scene_document)?;
            Some(crate::types::SyncedCanonicalScript {
                path,
                scene_revision: scene_document.revision,
                scene_sha256,
                script_sha256,
            })
        } else {
            None
        };
        before_commit(snapshot, &scene_document)?;

        if retired {
            if let Some(run) = snapshot.run.as_mut() {
                snapshot.preclaim_cancelled_run_id = Some(run.run_id.clone());
                run.status = "cancelled".into();
            }
            snapshot.session.status = "awaiting_command".into();
            snapshot.session.finished_at_unix_ms = 0;
            snapshot.stage_execution = None;
            snapshot.simulation_preparation = None;
            if let Some(live) = snapshot.live_state.as_mut() {
                live.status = "awaiting_command".into();
            }
            crate::session::refresh_runtime_status(snapshot);
        }

        let region_impact = previous_scene
            .as_ref()
            .map(|before| {
                if metadata_only {
                    fullmag_authoring::RegionRealizationImpact::default()
                } else {
                    fullmag_authoring::classify_region_realization_impact(before, &scene_document)
                }
            })
            .unwrap_or(fullmag_authoring::RegionRealizationImpact {
                topology: true,
                membership: true,
                coefficients: true,
                initial_state: true,
            });
        let previous_mesh_signature = previous_scene.as_ref().map(scene_mesh_signature);

        snapshot.builder_adapter =
            fullmag_authoring::scene_document_to_script_builder(&scene_document).ok();
        let domain_changed =
            previous_mesh_signature.as_ref() != Some(&scene_mesh_signature(&scene_document));
        if snapshot.scene_history.is_empty() {
            if let Some(previous) = previous_scene.as_ref() {
                snapshot.record_scene_history(previous.clone());
            }
        }
        snapshot.record_scene_history(scene_document.clone());
        snapshot.scene_document = Some(scene_document.clone());
        crate::live_accepted_execution::clear_accepted_preparation_failure(snapshot);
        snapshot.region_realization_revisions =
            snapshot.region_realization_revisions.advance(region_impact);

        let allow_live_magnetization_rebuild = !metadata_only
            && region_impact.initial_state
            && snapshot
                .live_state
                .as_ref()
                .map(|live_state| {
                    !matches!(
                        live_state.status.as_str(),
                        "running" | "materializing_script"
                    )
                })
                .unwrap_or(true);
        if allow_live_magnetization_rebuild {
            let _ = rebuild_live_scene_magnetization(snapshot);
        }
        if let Some(damping) = prepared_damping {
            damping.publish(snapshot);
        } else if domain_changed && previous_scene.is_some() {
            crate::live_authored_damping::mark_prepared_domain_changed(snapshot, next_revision);
        }
        let previous_preview = snapshot.preview.clone();
        snapshot.preview = build_preview_state(
            snapshot,
            &snapshot.display_selection,
            &snapshot.preview_config,
        )
        .or(previous_preview);
        snapshot.state_version = snapshot.state_version.wrapping_add(1);
        if domain_changed {
            snapshot.mesh_revision = snapshot.mesh_revision.wrapping_add(1).max(1);
            snapshot.mesh_build_revision = snapshot.mesh_build_revision.wrapping_add(1).max(1);
        }

        if let Some(synced) = synced_record {
            *state.last_synced_canonical_script.write().await = Some(synced);
        }
        let script_outcome = commit_script_state(snapshot, &scene_document);
        let scope_header = current_live_publisher_scope_header(state, snapshot);
        let realtime_snapshot = snapshot.clone();
        let display_revision = snapshot.display_selection.revision;
        (
            scene_document,
            script_outcome,
            realtime_snapshot,
            display_revision,
            scope_header,
        )
    };
    {
        let _owned_transition = match existing_transition {
            Some(_) => None,
            None => Some(state.current_live_session_transition.lock().await),
        };
        let current = state.current_live_state.read().await;
        let snapshot = current
            .as_ref()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        ensure_current_live_request_context(
            snapshot,
            context,
            state.current_live_session_epoch.load(Ordering::Acquire),
        )?;
        let realtime_state =
            current_live_realtime_state_from_snapshot(state, &realtime_snapshot, display_revision)
                .await;
        let _ =
            publish_current_live_realtime_batch_changed(state, &realtime_state, false, 0).await;
    }
    Ok((scene_document, script_outcome, scope_header))
}

async fn commit_current_live_scene_document_with_context(
    state: &Arc<AppState>,
    context: Option<&CurrentLiveRequestContext>,
    mut scene_document: SceneDocument,
    magnetization_apply: Option<&crate::live_authored_initial_state::MagnetizationApply>,
    reset_empty_starter_script: bool,
    held_transition: Option<&tokio::sync::MutexGuard<'_, ()>>,
) -> Result<(SceneDocument, Option<crate::schemas::authoring::MagnetizationApplyReceiptResource>), ApiError> {
    #[cfg(test)]
    {
        let hook = state.before_scene_commit_hook.lock().await.clone();
        if let Some(hook) = hook {
            if context.map(|ctx| ctx.session_id.as_str()) == Some(hook.target_session_id.as_str()) {
                hook.entered.notify_one();
                hook.resume.notified().await;
                if let Some(message) = hook.fail_with_message {
                    return Err(ApiError::conflict_with_code(
                        "simulated_scene_commit_failure",
                        message,
                    ));
                }
            }
        }
    }
    if let Some(context) = context {
        validate_current_live_request_context(state, context).await?;
    }
    normalize_scene_document_magnetization_assets(&mut scene_document);
    normalize_scene_document_study_pipeline_labels(&mut scene_document);
    validate_scene_document_for_authoring(&scene_document)
        .map_err(|error| ApiError::bad_request(error.message))?;
    let prepared_apply = if let Some((apply, context)) = magnetization_apply.zip(context) {
        let snapshot = {
            let current = state.current_live_state.read().await;
            let snapshot = current.as_ref()
                .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
            ensure_current_live_request_context(
                snapshot, context, state.current_live_session_epoch.load(Ordering::Acquire),
            )?;
            if let Some((scene, receipt)) = snapshot.magnetization_applies.replay(
                apply, context, snapshot.scene_document.as_ref(),
            )? {
                return Ok((scene, Some(receipt)));
            }
            let current_scene = snapshot.scene_document.as_ref()
                .ok_or_else(|| ApiError::conflict("magnetization apply requires a committed scene"))?;
            if scene_document.revision != current_scene.revision {
                return Err(ApiError::conflict("scene_stale_revision"));
            }
            apply.validate_scopes(&scene_document)?;
            snapshot.clone()
        };
        Some(
            Box::pin(crate::live_authored_initial_state::apply_preparation::prepare(
                state,
                context.clone(),
                snapshot,
                scene_document.clone(),
                apply.clone(),
            ))
            .await?,
        )
    } else {
        None
    };
    let preset_texture_count = scene_document
        .magnetization_assets
        .iter()
        .filter(|asset| asset.kind == "preset_texture")
        .count();
    info!(
        target: "fullmag_api::scene_sync",
        direction = "rx",
        revision = scene_document.revision,
        version = %scene_document.version,
        objects = scene_document.objects.len(),
        magnetization_assets = scene_document.magnetization_assets.len(),
        preset_texture_assets = preset_texture_count,
        summary = %scene_magnetization_summary(&scene_document),
        "frontend scene update received"
    );
    let scene_path_to_load = {
        let current = state.current_live_state.read().await;
        let snapshot = current
            .as_ref()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        if snapshot.scene_document.is_none() && !snapshot.session.script_path.trim().is_empty() {
            Some(PathBuf::from(snapshot.session.script_path.trim()))
        } else {
            None
        }
    };
    if let Some(scene_path) = scene_path_to_load {
        // Exporting the current scene invokes Python. Resolve it before taking
        // the state write lock so a slow helper cannot block session reads.
        let mut current_scene =
            Box::pin(load_scene_document_state_async(state, &scene_path)).await?;
        normalize_scene_document_magnetization_assets(&mut current_scene);
        let builder_adapter = scene_document_builder_projection(&current_scene).ok();
        let hydrated_synced_script = std::fs::read(&scene_path)
            .ok()
            .and_then(|bytes| {
                crate::script::canonical_scene_document_sha256(&current_scene)
                    .ok()
                    .map(|scene_sha256| crate::types::SyncedCanonicalScript {
                        path: scene_path.clone(),
                        scene_revision: current_scene.revision,
                        scene_sha256,
                        script_sha256: fullmag_session::hex_sha256(&bytes),
                    })
            });
        if let Some(context) = context {
            validate_current_live_request_context(state, context).await?;
        }
        let _transition = if held_transition.is_none() {
            Some(state.current_live_session_transition.lock().await)
        } else {
            None
        };
        let mut current = state.current_live_state.write().await;
        if let Some(snapshot) = current.as_mut() {
            if let Some(context) = context {
                ensure_current_live_request_context(
                    snapshot,
                    context,
                    state.current_live_session_epoch.load(Ordering::Acquire),
                )?;
            }
            if snapshot.scene_document.is_none() {
                snapshot.builder_adapter = builder_adapter;
                snapshot.scene_document = Some(current_scene);
                if let Some(synced) = hydrated_synced_script {
                    let mut last_synced = state.last_synced_canonical_script.write().await;
                    if last_synced.is_none() {
                        *last_synced = Some(synced);
                    }
                }
            }
        }
    }
    let prepared_damping =
        Box::pin(crate::live_authored_damping::prepare(state, context, &scene_document)).await?;
    let (
        scene_document,
        realtime_snapshot,
        display_revision,
        preset_texture_change_logs,
        live_rebuild_stats,
        apply_receipt,
    ) = {
        let _transition = if held_transition.is_none() {
            Some(state.current_live_session_transition.lock().await)
        } else {
            None
        };
        let mut current = state.current_live_state.write().await;
        let snapshot = current
            .as_mut()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        if let Some(context) = context {
            ensure_current_live_request_context(
                snapshot,
                context,
                state.current_live_session_epoch.load(Ordering::Acquire),
            )?;
        }
        if let Some(ref storage) = scene_document.study.output_storage {
            let session_dir = router_v2::handlers::fs::snapshot_session_dir(snapshot);
            router_v2::handlers::platform::output_storage::validate_output_storage_paths_policy(
                storage.output_dir.as_deref(),
                storage.temp_dir.as_deref(),
                &state.data_root_policy,
                session_dir.as_deref(),
            )?;
        }
        if let Some((apply, context)) = magnetization_apply.zip(context) {
            if let Some((scene, receipt)) = snapshot.magnetization_applies.replay(
                apply, context, snapshot.scene_document.as_ref(),
            )? {
                return Ok((scene, Some(receipt)));
            }
            if !crate::live_accepted_execution::docker_api_only_runtime()
                && (snapshot.runtime_status.is_busy || snapshot.runtime_status.code == "paused")
            {
                return Err(ApiError::conflict_with_code(
                    "accepted_execution_input_locked",
                    "finish or stop the active run before applying magnetization",
                ));
            }
        }
        if let Some(current_scene) = snapshot.scene_document.as_ref() {
            if scene_document.revision != current_scene.revision {
                return Err(ApiError::conflict(format!(
                    "scene_stale_revision: expected scene revision {}, current {}",
                    scene_document.revision, current_scene.revision
                )));
            }
        }
        // Classify the actual version that will be committed. A v1 -> v2
        // migration is not silently treated as metadata-only for an active run.
        scene_document.version = "scene.v2".to_string();
        let previous_scene = snapshot.scene_document.clone();
        let metadata_only = magnetization_apply.is_none() && previous_scene.as_ref().is_some_and(|before| {
            fullmag_authoring::scene_execution_input_identity(before).ok()
                .zip(fullmag_authoring::scene_execution_input_identity(&scene_document).ok())
                .is_some_and(|(before, after)| before == after)
        });
        let mut region_impact = previous_scene
            .as_ref()
            .map(|before| {
                if metadata_only {
                    fullmag_authoring::RegionRealizationImpact::default()
                } else {
                    fullmag_authoring::classify_region_realization_impact(before, &scene_document)
                }
            })
            .unwrap_or(fullmag_authoring::RegionRealizationImpact {
                topology: true,
                membership: true,
                coefficients: true,
                initial_state: true,
            });
        region_impact.initial_state |= magnetization_apply.is_some();
        let previous_mesh_signature = previous_scene.as_ref().map(scene_mesh_signature);
        let next_revision = snapshot
            .scene_document
            .as_ref()
            .map(|current_scene| current_scene.revision.saturating_add(1))
            .unwrap_or_else(|| scene_document.revision.saturating_add(1));
        scene_document.revision = next_revision;
        let builder_state = match scene_document_builder_projection(&scene_document) {
            Ok(state) => Some(state),
            Err(err) if scene_document_has_unresolved_solve_prerequisites(&scene_document) => {
                info!(
                    target: "fullmag_api::scene_sync",
                    direction = "pending",
                    revision = scene_document.revision,
                    summary = %scene_magnetization_summary(&scene_document),
                    error = %err.message,
                    "frontend scene update stored before solve prerequisites are complete"
                );
                None
            }
            Err(err) => {
                info!(
                    target: "fullmag_api::scene_sync",
                    direction = "reject",
                    revision = scene_document.revision,
                    summary = %scene_magnetization_summary(&scene_document),
                    error = %err.message,
                    "frontend scene update rejected"
                );
                return Err(err);
            }
        };
        let next_region_revisions = snapshot.region_realization_revisions.advance(region_impact);
        // Validate the publication on a disposable snapshot before any
        // supersession of an existing accepted run or current-scene mutation.
        let (mut candidate, apply_receipt) = if let Some(((prepared, apply), context)) =
            prepared_apply.zip(magnetization_apply).zip(context)
        {
            prepared.validate(snapshot)?;
            let mut next = snapshot.clone();
            next.scene_document = Some(scene_document.clone());
            next.region_realization_revisions = next_region_revisions;
            let (status, reason) = prepared.publish(&mut next, apply, next_revision)?;
            let receipt = crate::schemas::authoring::MagnetizationApplyReceiptResource {
                operation_id: apply.request.operation_id.clone(),
                scene_revision: next_revision,
                scopes: apply.request.scopes.clone(),
                status,
                reason: reason.map(str::to_owned),
                prepared_initial_state: crate::live_authored_initial_state::describe_preview(&next),
            };
            let owner_run_id = next.session.run_id.clone();
            let retired_run_id = next.run.as_ref().map(|run| run.run_id.clone())
                .unwrap_or_else(|| owner_run_id.clone());
            next.magnetization_applies.record(
                apply, context, receipt.clone(), owner_run_id, retired_run_id,
            );
            (Some(next), Some(receipt))
        } else {
            (None, None)
        };
        if let Some(damping) = prepared_damping.as_ref() {
            damping.validate(state, snapshot)?;
        }
        let retired = crate::live_execution_binding::validate_active_scene_mutation(
            state, snapshot, &scene_document, magnetization_apply.is_some(),
        ).await?;
        let target = candidate.as_mut().unwrap_or(&mut *snapshot);
        if retired {
            if let Some(run) = target.run.as_mut() {
                target.preclaim_cancelled_run_id = Some(run.run_id.clone());
                run.status = "cancelled".into();
            }
            target.session.status = "awaiting_command".into();
            target.session.finished_at_unix_ms = 0;
            target.stage_execution = None;
            target.simulation_preparation = None;
            if let Some(live) = target.live_state.as_mut() {
                live.status = "awaiting_command".into();
            }
            crate::session::refresh_runtime_status(target);
        }
        target.builder_adapter = builder_state;
        let domain_changed = previous_mesh_signature.as_ref() != Some(&scene_mesh_signature(&scene_document));
        if target.scene_history.is_empty() {
            if let Some(previous) = previous_scene.as_ref() {
                target.record_scene_history(previous.clone());
            }
        }
        target.record_scene_history(scene_document.clone());
        target.scene_document = Some(scene_document.clone());
        target.region_realization_revisions = next_region_revisions;
        let allow_live_magnetization_rebuild = magnetization_apply.is_none()
            && !metadata_only && region_impact.initial_state && target
            .live_state
            .as_ref()
            .map(|live_state| {
                !matches!(
                    live_state.status.as_str(),
                    "running" | "materializing_script"
                )
            })
            .unwrap_or(true);
        let live_rebuild_stats = if allow_live_magnetization_rebuild {
            rebuild_live_scene_magnetization(target)
        } else {
            None
        };
        if let Some(damping) = prepared_damping {
            damping.publish(target);
        } else if domain_changed && previous_scene.is_some() {
            crate::live_authored_damping::mark_prepared_domain_changed(target, next_revision);
        }
        let previous_preview = target.preview.clone();
        target.preview = build_preview_state(
            target, &target.display_selection, &target.preview_config,
        ).or(previous_preview);
        // Polling clients gate updates on `state_version`.
        target.state_version = target.state_version.wrapping_add(1);
        if domain_changed {
            target.mesh_revision = target.mesh_revision.wrapping_add(1).max(1);
            target.mesh_build_revision = target.mesh_build_revision.wrapping_add(1).max(1);
        }
        if reset_empty_starter_script
            && previous_scene
                .as_ref()
                .is_none_or(crate::script::scene_is_genuinely_empty)
            && !crate::script::scene_is_genuinely_empty(&scene_document)
            && target.script_revision <= 1
            && target
                .applied_script
                .as_ref()
                .is_some_and(|applied| applied.scene_revision == 0)
        {
            let explicit_session_dir =
                crate::router_v2::handlers::fs::explicit_session_dir(target);
            let origin = crate::script::script_origin_for_session(
                &state.current_workspace_root,
                explicit_session_dir.as_deref(),
                target.session.script_path.trim(),
            );
            if matches!(
                origin,
                crate::script::SCRIPT_ORIGIN_GENERATED | crate::script::SCRIPT_ORIGIN_NONE
            ) {
                target.applied_script = None;
                target.session.script_path.clear();
                target.script_revision = target.script_revision.saturating_add(1).max(2);
            }
        }
        let preset_texture_change_logs =
            detect_preset_texture_changes(previous_scene.as_ref(), &scene_document);
        let realtime_snapshot = target.clone();
        let display_revision = target.display_selection.revision;
        if let Some(candidate) = candidate {
            *snapshot = candidate;
        }
        (
            scene_document,
            realtime_snapshot,
            display_revision,
            preset_texture_change_logs,
            live_rebuild_stats,
            apply_receipt,
        )
    };
    if let Some(context) = context {
        // Keep the identity fence through the realtime publication as well;
        // otherwise a session transition between the final write and this
        // await could route an old scene revision into the new workspace.
        let _transition = if held_transition.is_none() {
            Some(state.current_live_session_transition.lock().await)
        } else {
            None
        };
        let current = state.current_live_state.read().await;
        let snapshot = current
            .as_ref()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        ensure_current_live_request_context(
            snapshot,
            context,
            state.current_live_session_epoch.load(Ordering::Acquire),
        )?;
        let realtime_state =
            current_live_realtime_state_from_snapshot(state, &realtime_snapshot, display_revision)
                .await;
        publish_current_live_realtime_batch_changed(state, &realtime_state, false, 0).await?;
    } else {
        let realtime_state =
            current_live_realtime_state_from_snapshot(state, &realtime_snapshot, display_revision)
                .await;
        publish_current_live_realtime_batch_changed(state, &realtime_state, false, 0).await?;
    }
    for line in &preset_texture_change_logs {
        info!(target: "fullmag_api::mag_texture", "{line}");
    }
    if let Some(stats) = live_rebuild_stats {
        info!(
            target: "fullmag_api::mag_texture",
            "LIVE_REBUILD mesh_nodes={} magnetic_nodes={} rewritten_nodes={} rewritten_objects={} skipped_objects={} warnings={}",
            stats.mesh_nodes,
            stats.magnetic_nodes,
            stats.rewritten_nodes,
            stats.rewritten_objects,
            stats.skipped_objects,
            stats.warnings.len()
        );
        for warning in stats.warnings {
            tracing::warn!(target: "fullmag_api::mag_texture", "LIVE_REBUILD_WARN {warning}");
        }
    }
    info!(
        target: "fullmag_api::scene_sync",
        direction = "tx",
        revision = scene_document.revision,
        summary = %scene_magnetization_summary(&scene_document),
        "frontend scene update committed"
    );
    Ok((scene_document, apply_receipt))
}

#[derive(Debug, Clone, Default)]
struct LiveSceneMagnetizationRebuildStats {
    mesh_nodes: usize,
    magnetic_nodes: usize,
    rewritten_nodes: usize,
    rewritten_objects: usize,
    skipped_objects: usize,
    warnings: Vec<String>,
}

fn rebuild_live_scene_magnetization(
    snapshot: &mut SessionStateResponse,
) -> Option<LiveSceneMagnetizationRebuildStats> {
    let scene = snapshot.scene_document.as_ref()?;
    let mesh = snapshot.fem_mesh.as_ref()?;
    let node_count = mesh.nodes.len();
    if node_count == 0 {
        return Some(LiveSceneMagnetizationRebuildStats::default());
    }

    let mut stats = LiveSceneMagnetizationRebuildStats {
        mesh_nodes: node_count,
        ..LiveSceneMagnetizationRebuildStats::default()
    };

    let mut vectors = existing_live_magnetization_vectors(snapshot, node_count)
        .unwrap_or_else(|| vec![[0.0, 0.0, 0.0]; node_count]);
    if vectors.len() != node_count {
        vectors = vec![[0.0, 0.0, 0.0]; node_count];
    }

    let object_index = scene
        .objects
        .iter()
        .enumerate()
        .flat_map(|(index, object)| {
            let mut keys = vec![(object.id.clone(), index)];
            if !object.name.trim().is_empty() {
                keys.push((object.name.clone(), index));
            }
            keys
        })
        .collect::<HashMap<_, _>>();
    let get_owner_fallback = |id: &str| {
        object_index.get(id).copied().or_else(|| {
            if id.ends_with("_geom") {
                object_index.get(&id[..id.len() - 5]).copied()
            } else {
                object_index.get(&format!("{}_geom", id)).copied()
            }
        })
    };

    let mut node_owner: Vec<Option<usize>> = vec![None; node_count];

    for part in &mesh.mesh_parts {
        if part.role != "magnetic_object" {
            continue;
        }
        let Some(owner_id) = part
            .object_id
            .as_ref()
            .or(part.geometry_id.as_ref())
            .map(String::as_str)
        else {
            continue;
        };
        let Some(owner_index) = get_owner_fallback(owner_id) else {
            continue;
        };
        if !part.node_indices.is_empty() {
            for &node in &part.node_indices {
                let node = node as usize;
                if node < node_count && node_owner[node].is_none() {
                    node_owner[node] = Some(owner_index);
                }
            }
        } else {
            let start = part.node_start as usize;
            let end = start
                .saturating_add(part.node_count as usize)
                .min(node_count);
            for slot in node_owner.iter_mut().take(end).skip(start) {
                if slot.is_none() {
                    *slot = Some(owner_index);
                }
            }
        }
    }

    for segment in &mesh.object_segments {
        if segment.object_id == "__air__" {
            continue;
        }
        let seg_id = segment.object_id.as_str();
        let Some(owner_index) = get_owner_fallback(seg_id) else {
            continue;
        };
        let start = segment.node_start as usize;
        let end = start
            .saturating_add(segment.node_count as usize)
            .min(node_count);
        for slot in node_owner.iter_mut().take(end).skip(start) {
            if slot.is_none() {
                *slot = Some(owner_index);
            }
        }
        let element_start = segment.element_start as usize;
        let element_end = element_start
            .saturating_add(segment.element_count as usize)
            .min(mesh.cell_count());
        for element_index in element_start..element_end {
            let Some(element) = mesh.cells.item_nodes(element_index) else {
                continue;
            };
            for node in element {
                let node = *node as usize;
                if node < node_count && node_owner[node].is_none() {
                    node_owner[node] = Some(owner_index);
                }
            }
        }
    }

    let mut nodes_by_object = vec![Vec::<usize>::new(); scene.objects.len()];
    for (node_index, owner) in node_owner.iter().enumerate() {
        if let Some(owner) = owner {
            nodes_by_object[*owner].push(node_index);
        }
    }
    stats.magnetic_nodes = nodes_by_object.iter().map(Vec::len).sum();

    let magnetization_assets = scene
        .magnetization_assets
        .iter()
        .map(|asset| (asset.id.as_str(), asset))
        .collect::<HashMap<_, _>>();

    for (object_index, node_indices) in nodes_by_object.iter().enumerate() {
        if node_indices.is_empty() {
            continue;
        }
        let object = &scene.objects[object_index];
        let object_bounds_local = compute_object_bounds_local(object, node_indices, &mesh.nodes);
        let mut any_rewritten = false;
        if let Some(magnetization_ref) = object.magnetization_ref.as_deref() {
            if let Some(asset) = magnetization_assets.get(magnetization_ref).copied() {
                if apply_live_scene_magnetization_asset(
                    asset,
                    object,
                    node_indices,
                    &mesh.nodes,
                    object_bounds_local,
                    &mut vectors,
                    &mut stats,
                ) {
                    any_rewritten = true;
                }
            } else {
                stats.warnings.push(format!(
                    "object '{}' references missing magnetization '{}'",
                    object.id, magnetization_ref
                ));
            }
        }
        if apply_live_scene_region_overrides(
            object,
            node_indices,
            &mesh.nodes,
            object_bounds_local,
            &magnetization_assets,
            &mut vectors,
            &mut stats,
        ) {
            any_rewritten = true;
        }
        if any_rewritten {
            stats.rewritten_objects += 1;
        } else {
            stats.skipped_objects += 1;
        }
    }

    let flat = flatten_vectors(&vectors);
    if let Some(live_state) = snapshot.live_state.as_mut() {
        live_state.latest_step.magnetization = Some(flat);
    }

    let latest_m = json!({
        "layout": { "grid_cells": [node_count, 1, 1] },
        "values": vectors,
    });
    match serde_json::from_value::<LatestFields>(json!({ "m": latest_m })) {
        Ok(update) => {
            merge_latest_fields(&mut snapshot.latest_fields, update);
        }
        Err(error) => {
            stats.warnings.push(format!(
                "failed to serialize live magnetization field: {}",
                error
            ));
        }
    }

    let field_location = if snapshot.fem_mesh.is_some() {
        "node"
    } else {
        "cell"
    };
    snapshot.quantities = build_quantities(
        &snapshot.latest_fields,
        &snapshot.preview_cache,
        snapshot.live_state.as_ref(),
        snapshot.run.as_ref(),
        snapshot.metadata.as_ref(),
        &snapshot.scalar_rows,
        field_location,
    );

    Some(stats)
}

fn scene_region_shape_to_ir(shape: &fullmag_authoring::SceneRegionShape) -> RegionShapeIR {
    match shape {
        fullmag_authoring::SceneRegionShape::Box { size, center } => RegionShapeIR::Box {
            size: *size,
            center: *center,
        },
        fullmag_authoring::SceneRegionShape::Cylinder {
            radius,
            height,
            center,
            axis,
        } => RegionShapeIR::Cylinder {
            radius: *radius,
            height: *height,
            center: *center,
            axis: *axis,
        },
        fullmag_authoring::SceneRegionShape::Sphere { radius, center } => RegionShapeIR::Sphere {
            radius: *radius,
            center: *center,
        },
        fullmag_authoring::SceneRegionShape::Csg { expression } => RegionShapeIR::Csg {
            expression: expression.clone(),
        },
    }
}

fn scene_region_frame_to_ir(frame: fullmag_authoring::SceneRegionFrame) -> RegionFrameIR {
    match frame {
        fullmag_authoring::SceneRegionFrame::Object => RegionFrameIR::Object,
        fullmag_authoring::SceneRegionFrame::World => RegionFrameIR::World,
    }
}

fn scene_transform_to_affine(transform: &fullmag_authoring::Transform3D) -> AffineTransform3 {
    AffineTransform3 {
        translation_m: transform.translation,
        rotation_xyzw: transform.rotation_quat,
        scale: transform.scale,
        pivot_m: transform.pivot,
    }
}

fn compute_object_bounds_local(
    object: &fullmag_authoring::SceneObject,
    node_indices: &[usize],
    world_nodes: &[[f64; 3]],
) -> Option<([f64; 3], [f64; 3])> {
    if let (Some(min_b), Some(max_b)) = (object.geometry.bounds_min, object.geometry.bounds_max) {
        if min_b.iter().chain(max_b.iter()).all(|c| c.is_finite()) {
            return Some((min_b, max_b));
        }
    }
    compute_nodes_bounds_local(object, node_indices, world_nodes)
}

fn compute_nodes_bounds_local(
    object: &fullmag_authoring::SceneObject,
    node_indices: &[usize],
    world_nodes: &[[f64; 3]],
) -> Option<([f64; 3], [f64; 3])> {
    let mut min_pt = [f64::INFINITY; 3];
    let mut max_pt = [f64::NEG_INFINITY; 3];
    let mut any = false;
    for &node_index in node_indices {
        let local = apply_inverse_object_transform(world_nodes[node_index], &object.transform);
        if local.iter().all(|c| c.is_finite()) {
            any = true;
            for axis in 0..3 {
                min_pt[axis] = min_pt[axis].min(local[axis]);
                max_pt[axis] = max_pt[axis].max(local[axis]);
            }
        }
    }
    any.then_some((min_pt, max_pt))
}

#[allow(clippy::too_many_arguments)]
fn sample_live_preset_texture_for_nodes(
    preset_kind: &str,
    preset_version: u32,
    params: &BTreeMap<String, Value>,
    mapping: &TextureMappingIR,
    texture_transform: &TextureTransform3DIR,
    object: &fullmag_authoring::SceneObject,
    node_indices: &[usize],
    world_nodes: &[[f64; 3]],
    target_bounds_local: Option<([f64; 3], [f64; 3])>,
    vectors: &mut [[f64; 3]],
    stats: &mut LiveSceneMagnetizationRebuildStats,
) -> bool {
    let (region_center, target_bounds_extent) = match target_bounds_local {
        Some((min_b, max_b)) => (
            Some([
                0.5 * (min_b[0] + max_b[0]),
                0.5 * (min_b[1] + max_b[1]),
                0.5 * (min_b[2] + max_b[2]),
            ]),
            Some([
                (max_b[0] - min_b[0]).max(1.0e-12),
                (max_b[1] - min_b[1]).max(1.0e-12),
                (max_b[2] - min_b[2]).max(1.0e-12),
            ]),
        ),
        None => (None, None),
    };
    let sample_points = node_indices
        .iter()
        .map(|&node_index| {
            let world = world_nodes[node_index];
            let pos_obj = apply_inverse_object_transform(world, &object.transform);
            let pos_region = region_center.map(|center| {
                [
                    pos_obj[0] - center[0],
                    pos_obj[1] - center[1],
                    pos_obj[2] - center[2],
                ]
            });
            TextureSamplePoint {
                position_world: world,
                position_object: pos_obj,
                position_region: pos_region,
                active: true,
            }
        })
        .collect::<Vec<_>>();
    match sample_preset_texture_versioned_with_bounds(
        preset_kind,
        preset_version,
        params,
        mapping,
        texture_transform,
        &sample_points,
        target_bounds_extent,
    ) {
        Ok(sampled) => {
            for (slot, value) in node_indices.iter().zip(sampled.iter()) {
                vectors[*slot] = *value;
            }
            stats.rewritten_nodes += node_indices.len();
            true
        }
        Err(error) => {
            stats.warnings.push(format!(
                "preset_texture '{}' for object '{}' failed: {}",
                preset_kind, object.id, error
            ));
            false
        }
    }
}

fn apply_live_scene_region_overrides(
    object: &fullmag_authoring::SceneObject,
    node_indices: &[usize],
    world_nodes: &[[f64; 3]],
    object_bounds_local: Option<([f64; 3], [f64; 3])>,
    magnetization_assets: &HashMap<&str, &MagnetizationAsset>,
    vectors: &mut [[f64; 3]],
    stats: &mut LiveSceneMagnetizationRebuildStats,
) -> bool {
    let mut regions = object
        .regions
        .iter()
        .filter(|region| {
            region.enabled
                && (region.texture_override.is_some()
                    || object
                        .region_overrides
                        .get(&region.region_id)
                        .and_then(|ov| ov.magnetization_ref.as_deref())
                        .is_some())
        })
        .collect::<Vec<_>>();
    if regions.is_empty() {
        return false;
    }
    regions.sort_by_key(|region| (region.priority, region.region_id.as_str()));
    let obj_affine = scene_transform_to_affine(&object.transform);
    let mut any_rewritten = false;
    for region in regions {
        let shape_ir = scene_region_shape_to_ir(&region.shape);
        let frame_ir = scene_region_frame_to_ir(region.frame);
        let predicate_transform = match frame_ir {
            RegionFrameIR::Object => obj_affine,
            RegionFrameIR::World => AffineTransform3::identity(),
        };
        let predicate = match GeometryPredicate::from_region_shape(
            &shape_ir,
            predicate_transform,
            BoundaryMembership::inclusive(),
        ) {
            Ok(pred) => pred,
            Err(error) => {
                stats.warnings.push(format!(
                    "region '{}' on object '{}' has invalid geometry: {}",
                    region.region_id, object.id, error
                ));
                continue;
            }
        };
        let region_nodes = node_indices
            .iter()
            .copied()
            .filter(|&idx| predicate.contains(world_nodes[idx]).unwrap_or(false))
            .collect::<Vec<_>>();
        if region_nodes.is_empty() {
            continue;
        }
        let region_bounds_local = region_shape_bounds_in_object_space(
            &shape_ir,
            frame_ir,
            obj_affine,
            object_bounds_local,
        )
        .ok()
        .or_else(|| compute_nodes_bounds_local(object, &region_nodes, world_nodes));

        if let Some(texture_override) = region.texture_override.as_ref() {
            match &texture_override.initial_magnetization {
                fullmag_authoring::SceneInitialMagnetization::PresetTexture {
                    preset_kind,
                    preset_params,
                    preset_version,
                    mapping,
                    texture_transform,
                } => {
                    let mapping_ir = TextureMappingIR {
                        space: mapping.space.clone(),
                        projection: parse_texture_projection_mode(&mapping.projection),
                        clamp_mode: mapping.clamp_mode.clone(),
                        tile_period: mapping.tile_period,
                        background_vector: mapping.background_vector,
                        axis_extent_mode: mapping.axis_extent_mode.clone(),
                        axis_thickness_m: mapping.axis_thickness_m,
                    };
                    let transform_ir = TextureTransform3DIR {
                        translation: texture_transform.translation,
                        rotation_quat: texture_transform.rotation_quat,
                        scale: texture_transform.scale,
                        pivot: texture_transform.pivot,
                        rotate_vectors: texture_transform.rotate_vectors,
                    };
                    if sample_live_preset_texture_for_nodes(
                        preset_kind,
                        *preset_version,
                        preset_params,
                        &mapping_ir,
                        &transform_ir,
                        object,
                        &region_nodes,
                        world_nodes,
                        region_bounds_local,
                        vectors,
                        stats,
                    ) {
                        any_rewritten = true;
                    }
                }
                fullmag_authoring::SceneInitialMagnetization::Uniform { value } => {
                    let norm = (value[0] * value[0] + value[1] * value[1] + value[2] * value[2]).sqrt();
                    if norm.is_finite() && norm > 1.0e-14 {
                        let unit = [value[0] / norm, value[1] / norm, value[2] / norm];
                        for &slot in &region_nodes {
                            vectors[slot] = unit;
                        }
                        stats.rewritten_nodes += region_nodes.len();
                        any_rewritten = true;
                    }
                }
                _ => {}
            }
        } else if let Some(asset_ref) = object
            .region_overrides
            .get(&region.region_id)
            .and_then(|ov| ov.magnetization_ref.as_deref())
        {
            if let Some(asset) = magnetization_assets.get(asset_ref).copied() {
                if apply_live_scene_magnetization_asset(
                    asset,
                    object,
                    &region_nodes,
                    world_nodes,
                    region_bounds_local,
                    vectors,
                    stats,
                ) {
                    any_rewritten = true;
                }
            }
        }
    }
    any_rewritten
}

fn apply_live_scene_magnetization_asset(
    asset: &MagnetizationAsset,
    object: &fullmag_authoring::SceneObject,
    node_indices: &[usize],
    world_nodes: &[[f64; 3]],
    target_bounds_local: Option<([f64; 3], [f64; 3])>,
    vectors: &mut [[f64; 3]],
    stats: &mut LiveSceneMagnetizationRebuildStats,
) -> bool {
    match asset.kind.as_str() {
        "preset_texture" => {
            let preset_kind = asset.preset_kind.as_deref().unwrap_or("uniform");
            let params = asset
                .preset_params
                .as_ref()
                .and_then(Value::as_object)
                .map(|map| {
                    map.iter()
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect::<BTreeMap<_, _>>()
                })
                .unwrap_or_default();
            let mapping = TextureMappingIR {
                space: asset.mapping.space.clone(),
                projection: parse_texture_projection_mode(&asset.mapping.projection),
                clamp_mode: asset.mapping.clamp_mode.clone(),
                tile_period: asset.mapping.tile_period,
                background_vector: asset.mapping.background_vector,
                axis_extent_mode: asset.mapping.axis_extent_mode.clone(),
                axis_thickness_m: asset.mapping.axis_thickness_m,
            };
            let texture_transform = TextureTransform3DIR {
                translation: asset.texture_transform.translation,
                rotation_quat: asset.texture_transform.rotation_quat,
                scale: asset.texture_transform.scale,
                pivot: asset.texture_transform.pivot,
                rotate_vectors: asset.texture_transform.rotate_vectors,
            };
            sample_live_preset_texture_for_nodes(
                preset_kind,
                asset.preset_version.unwrap_or(1),
                &params,
                &mapping,
                &texture_transform,
                object,
                node_indices,
                world_nodes,
                target_bounds_local,
                vectors,
                stats,
            )
        }
        other => {
            stats.warnings.push(format!(
                "object '{}' magnetization kind '{}' is not remapped live",
                object.id, other
            ));
            false
        }
    }
}

fn existing_live_magnetization_vectors(
    snapshot: &SessionStateResponse,
    node_count: usize,
) -> Option<Vec<[f64; 3]>> {
    if let Some(flat) = snapshot
        .live_state
        .as_ref()
        .and_then(|state| state.latest_step.magnetization.as_ref())
    {
        if flat.len() == node_count * 3 {
            return Some(
                flat.chunks_exact(3)
                    .map(|chunk| [chunk[0], chunk[1], chunk[2]])
                    .collect(),
            );
        }
    }
    snapshot
        .latest_fields
        .get("m")
        .and_then(parse_field_value)
        .and_then(|(vectors, _)| (vectors.len() == node_count).then_some(vectors))
}

fn apply_inverse_object_transform(
    point_world: [f64; 3],
    transform: &fullmag_authoring::Transform3D,
) -> [f64; 3] {
    let mut p = [
        point_world[0] - transform.translation[0] - transform.pivot[0],
        point_world[1] - transform.translation[1] - transform.pivot[1],
        point_world[2] - transform.translation[2] - transform.pivot[2],
    ];
    let mut inv_quat = [
        -transform.rotation_quat[0],
        -transform.rotation_quat[1],
        -transform.rotation_quat[2],
        transform.rotation_quat[3],
    ];
    let qn = (inv_quat[0] * inv_quat[0]
        + inv_quat[1] * inv_quat[1]
        + inv_quat[2] * inv_quat[2]
        + inv_quat[3] * inv_quat[3])
        .sqrt();
    if qn > 1.0e-30 {
        inv_quat = [
            inv_quat[0] / qn,
            inv_quat[1] / qn,
            inv_quat[2] / qn,
            inv_quat[3] / qn,
        ];
    }
    p = rotate_point_by_quat(p, inv_quat);
    p = [
        p[0] + transform.pivot[0],
        p[1] + transform.pivot[1],
        p[2] + transform.pivot[2],
    ];
    [
        p[0] / safe_scale_component(transform.scale[0]),
        p[1] / safe_scale_component(transform.scale[1]),
        p[2] / safe_scale_component(transform.scale[2]),
    ]
}

fn rotate_point_by_quat(point: [f64; 3], quat: [f64; 4]) -> [f64; 3] {
    let qvec = [quat[0], quat[1], quat[2]];
    let t = [
        2.0 * (qvec[1] * point[2] - qvec[2] * point[1]),
        2.0 * (qvec[2] * point[0] - qvec[0] * point[2]),
        2.0 * (qvec[0] * point[1] - qvec[1] * point[0]),
    ];
    [
        point[0] + quat[3] * t[0] + (qvec[1] * t[2] - qvec[2] * t[1]),
        point[1] + quat[3] * t[1] + (qvec[2] * t[0] - qvec[0] * t[2]),
        point[2] + quat[3] * t[2] + (qvec[0] * t[1] - qvec[1] * t[0]),
    ]
}

fn safe_scale_component(value: f64) -> f64 {
    if value.abs() > 1.0e-30 {
        value
    } else {
        1.0
    }
}

fn scene_magnetization_summary(scene: &SceneDocument) -> String {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut interesting = Vec::new();
    for asset in &scene.magnetization_assets {
        *counts.entry(asset.kind.clone()).or_insert(0) += 1;
        if asset.kind == "preset_texture" {
            let preset_param_keys = asset
                .preset_params
                .as_ref()
                .and_then(|value| value.as_object())
                .map(|map| map.keys().cloned().collect::<Vec<_>>())
                .unwrap_or_default();
            interesting.push(format!(
                "{}:{}:{}:{:?}",
                asset.id,
                asset.kind,
                asset
                    .preset_kind
                    .as_ref()
                    .map(String::as_str)
                    .unwrap_or("-"),
                preset_param_keys
            ));
        }
    }
    format!("counts={counts:?}; assets={interesting:?}")
}

fn linked_objects_for_magnetization_asset(scene: &SceneDocument, asset_id: &str) -> Vec<String> {
    scene
        .objects
        .iter()
        .filter(|object| object.magnetization_ref.as_deref() == Some(asset_id))
        .map(|object| object.name.clone())
        .collect()
}

fn fmt_vec3_nm(vec: [f64; 3]) -> String {
    format!(
        "[{:+.3}, {:+.3}, {:+.3}]nm",
        vec[0] * 1.0e9,
        vec[1] * 1.0e9,
        vec[2] * 1.0e9
    )
}

fn fmt_quat4(quat: [f64; 4]) -> String {
    format!(
        "[{:+.6}, {:+.6}, {:+.6}, {:+.6}]",
        quat[0], quat[1], quat[2], quat[3]
    )
}

fn vec3_delta(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [b[0] - a[0], b[1] - a[1], b[2] - a[2]]
}

fn vec3_changed(a: [f64; 3], b: [f64; 3]) -> bool {
    const EPS: f64 = 1.0e-21;
    (a[0] - b[0]).abs() > EPS || (a[1] - b[1]).abs() > EPS || (a[2] - b[2]).abs() > EPS
}

fn quat_changed(a: [f64; 4], b: [f64; 4]) -> bool {
    const EPS: f64 = 1.0e-21;
    (a[0] - b[0]).abs() > EPS
        || (a[1] - b[1]).abs() > EPS
        || (a[2] - b[2]).abs() > EPS
        || (a[3] - b[3]).abs() > EPS
}
fn fmt_preset_params(params: Option<&Value>) -> String {
    let Some(params) = params else {
        return "<none>".to_string();
    };
    let Some(map) = params.as_object() else {
        return "<non-object>".to_string();
    };
    match serde_json::to_string(map) {
        Ok(raw) => {
            const MAX: usize = 220;
            if raw.len() <= MAX {
                raw
            } else {
                format!("{}…", &raw[..MAX])
            }
        }
        Err(_) => "<invalid-json>".to_string(),
    }
}

fn detect_preset_texture_changes(
    previous: Option<&SceneDocument>,
    next: &SceneDocument,
) -> Vec<String> {
    let mut out = Vec::new();
    let previous_assets: HashMap<&str, &MagnetizationAsset> = previous
        .map(|scene| {
            scene
                .magnetization_assets
                .iter()
                .map(|asset| (asset.id.as_str(), asset))
                .collect()
        })
        .unwrap_or_default();
    let next_assets: HashMap<&str, &MagnetizationAsset> = next
        .magnetization_assets
        .iter()
        .map(|asset| (asset.id.as_str(), asset))
        .collect();

    let mut asset_ids: Vec<&str> = previous_assets
        .keys()
        .copied()
        .chain(next_assets.keys().copied())
        .collect();
    asset_ids.sort_unstable();
    asset_ids.dedup();

    for asset_id in asset_ids {
        let prev_asset = previous_assets.get(asset_id).copied();
        let next_asset = next_assets.get(asset_id).copied();
        match (prev_asset, next_asset) {
            (None, Some(next_asset)) => {
                if next_asset.kind != "preset_texture" {
                    continue;
                }
                let objects = linked_objects_for_magnetization_asset(next, asset_id);
                out.push(format!(
                    "ASSIGN objects={:?} asset={} preset={} mapping=({}/{}/{}) T={} S={} R={}",
                    objects,
                    next_asset.id,
                    next_asset.preset_kind.as_deref().unwrap_or("<none>"),
                    next_asset.mapping.space,
                    next_asset.mapping.projection,
                    next_asset.mapping.clamp_mode,
                    fmt_vec3_nm(next_asset.texture_transform.translation),
                    fmt_vec3_nm(next_asset.texture_transform.scale),
                    fmt_quat4(next_asset.texture_transform.rotation_quat),
                ));
            }
            (Some(prev_asset), Some(next_asset)) => {
                if prev_asset.kind != "preset_texture" && next_asset.kind != "preset_texture" {
                    continue;
                }
                let objects = linked_objects_for_magnetization_asset(next, asset_id);
                if prev_asset.kind != "preset_texture" && next_asset.kind == "preset_texture" {
                    out.push(format!(
                        "KIND_SWITCH objects={:?} asset={} {} -> preset_texture({})",
                        objects,
                        next_asset.id,
                        prev_asset.kind,
                        next_asset.preset_kind.as_deref().unwrap_or("<none>"),
                    ));
                    continue;
                }
                if prev_asset.kind == "preset_texture" && next_asset.kind != "preset_texture" {
                    out.push(format!(
                        "KIND_SWITCH objects={:?} asset={} preset_texture -> {}",
                        objects, next_asset.id, next_asset.kind
                    ));
                    continue;
                }
                let mut changes = Vec::new();
                if prev_asset.preset_kind != next_asset.preset_kind {
                    changes.push(format!(
                        "preset={} -> {}",
                        prev_asset.preset_kind.as_deref().unwrap_or("<none>"),
                        next_asset.preset_kind.as_deref().unwrap_or("<none>")
                    ));
                }
                if prev_asset.preset_params != next_asset.preset_params {
                    changes.push(format!(
                        "preset_params {} -> {}",
                        fmt_preset_params(prev_asset.preset_params.as_ref()),
                        fmt_preset_params(next_asset.preset_params.as_ref()),
                    ));
                }
                if prev_asset.mapping != next_asset.mapping {
                    changes.push(format!(
                        "mapping=({}/{}/{}) -> ({}/{}/{})",
                        prev_asset.mapping.space,
                        prev_asset.mapping.projection,
                        prev_asset.mapping.clamp_mode,
                        next_asset.mapping.space,
                        next_asset.mapping.projection,
                        next_asset.mapping.clamp_mode
                    ));
                }
                if vec3_changed(
                    prev_asset.texture_transform.translation,
                    next_asset.texture_transform.translation,
                ) {
                    let delta = vec3_delta(
                        prev_asset.texture_transform.translation,
                        next_asset.texture_transform.translation,
                    );
                    changes.push(format!(
                        "translate Δ={} -> {}",
                        fmt_vec3_nm(delta),
                        fmt_vec3_nm(next_asset.texture_transform.translation),
                    ));
                }
                if vec3_changed(
                    prev_asset.texture_transform.scale,
                    next_asset.texture_transform.scale,
                ) {
                    changes.push(format!(
                        "scale {} -> {}",
                        fmt_vec3_nm(prev_asset.texture_transform.scale),
                        fmt_vec3_nm(next_asset.texture_transform.scale),
                    ));
                }
                if vec3_changed(
                    prev_asset.texture_transform.pivot,
                    next_asset.texture_transform.pivot,
                ) {
                    changes.push(format!(
                        "pivot {} -> {}",
                        fmt_vec3_nm(prev_asset.texture_transform.pivot),
                        fmt_vec3_nm(next_asset.texture_transform.pivot),
                    ));
                }
                if quat_changed(
                    prev_asset.texture_transform.rotation_quat,
                    next_asset.texture_transform.rotation_quat,
                ) {
                    changes.push(format!(
                        "rotation {} -> {}",
                        fmt_quat4(prev_asset.texture_transform.rotation_quat),
                        fmt_quat4(next_asset.texture_transform.rotation_quat),
                    ));
                }

                if !changes.is_empty() {
                    out.push(format!(
                        "UPDATE objects={:?} asset={} {}",
                        objects,
                        next_asset.id,
                        changes.join(" | "),
                    ));
                }
            }
            (Some(prev_asset), None) => {
                if prev_asset.kind != "preset_texture" {
                    continue;
                }
                if let Some(previous_scene) = previous {
                    let objects = linked_objects_for_magnetization_asset(previous_scene, asset_id);
                    out.push(format!(
                        "REMOVE objects={:?} asset={} preset={}",
                        objects,
                        prev_asset.id,
                        prev_asset.preset_kind.as_deref().unwrap_or("<none>")
                    ));
                } else {
                    out.push(format!(
                        "REMOVE objects=[] asset={} preset={}",
                        prev_asset.id,
                        prev_asset.preset_kind.as_deref().unwrap_or("<none>")
                    ));
                }
            }
            (None, None) => {}
        }
    }
    out
}

/// Authored inputs of topology and region markers, excluding material
/// coefficients and magnetization. Solver support has its own revision.
pub(crate) fn scene_mesh_signature(scene: &SceneDocument) -> Value {
    let mut signature = json!({
        "backend": scene.study.requested_backend,
        "fdm_grid": scene.study.fdm.as_ref().map(|fdm| json!({
            "default_cell": fdm.default_cell,
            "per_object_grid": fdm.per_object_grid,
        })),
        "fdm_periodicity": scene.study.pbc,
        "universe": scene.universe,
        "study_universe_mesh": scene.study.universe_mesh,
        "shared_domain_mesh": scene.study.shared_domain_mesh,
        "mesh_defaults": scene.study.mesh_defaults,
        "mesh_interfaces": scene.study.mesh_interfaces,
        "objects": scene.objects.iter().map(|object| json!({
            "id": object.id,
            "geometry": object.geometry,
            "transform": object.transform,
            "role": object.role,
            "region_name": object.region_name,
            // Only region inputs consumed by FEM mesh marker/membership
            // realization belong to mesh identity. Metadata and material
            // overrides get their own realization revisions.
            "regions": object
                .regions
                .iter()
                .map(|region| json!({
                    "region_id": region.region_id,
                    "owner_object": region.owner_object,
                    "shape": region.shape,
                    "frame": region.frame,
                    "enabled": region.enabled,
                    "priority": region.priority,
                    "mesh_policy": region.mesh_policy,
                    "realization_policy": region.realization_policy,
                }))
                .collect::<Vec<_>>(),
            "object_mesh": object.object_mesh,
            "mesh_override": object.mesh_override,
        })).collect::<Vec<_>>(),
    });
    if let Some(reference) = scene.study.fem_domain_mesh.as_ref() {
        signature["fem_domain_mesh"] = json!(reference);
    }
    if let Some(source) = live_geometry_mesh_build::explicit_domain_source(scene) {
        signature["shared_domain_mesh_source"] = json!(source);
    }
    if let Some(order) = scene.study.fem_geometry_order {
        signature["fem_geometry_order"] = json!(order);
    }
    if live_geometry_mesh_build::has_cad_selection(scene) {
        signature["geometry_material_ids"] = live_geometry_mesh_build::cad_material_ids(scene);
        // Only a CAD selection can depend on a material contrast at an internal CAD face.
        signature["cad_region_materials"] = Value::Array(
            fullmag_authoring::scene_solve_objects(scene)
                .flat_map(|object| object.regions.iter().filter(|region| {
                    live_geometry_mesh_build::cad_region_material(region)
                }).map(move |region| json!([object.id, region.region_id, region.material_overrides])))
                .collect(),
        );
    }
    if let Some(automatic) = scene.study.automatic_mesh.as_ref() {
        // With field-guided sizing, the material and initial state also affect topology.
        signature["automatic_mesh"] = json!({
            "intent": automatic,
            "demag_enabled": scene.study.demag_enabled,
            "demag_realization": scene.study.demag_realization,
            "materials": scene.materials,
            "textures": scene.magnetization_assets,
            "bindings": scene.objects.iter().filter(|object| object.role == "magnet").map(|object| {
                (&object.id, &object.material_ref, &object.magnetization_ref, &object.physics_stack)
            }).collect::<Vec<_>>(),
        });
    }
    signature
}

async fn list_physics_docs(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<String>>, ApiError> {
    let physics_dir = state.repo_root.join("docs/physics");
    let mut docs = Vec::new();
    for entry in std::fs::read_dir(&physics_dir)
        .map_err(|_| ApiError::not_found(format!("missing {}", physics_dir.display())))?
    {
        let entry = entry.map_err(ApiError::from)?;
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) == Some("md") {
            docs.push(
                path.strip_prefix(&state.repo_root)
                    .unwrap_or(&path)
                    .display()
                    .to_string(),
            );
        }
    }
    docs.sort();
    Ok(Json(docs))
}

/// Per-publication live sync trace; off unless a filter or the switch asks.
const LIVE_SYNC_LOG_TARGET: &str = "fullmag_api::live_sync";

/// `RUST_LOG` decides the level. A missing, blank or malformed value keeps
/// `info` so a typo cannot silence errors.
fn log_filter(rust_log: Option<&str>, verbose_live_sync: bool) -> tracing_subscriber::EnvFilter {
    let base = rust_log
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| tracing_subscriber::EnvFilter::try_new(value).ok())
        .unwrap_or_else(|| tracing_subscriber::EnvFilter::new("info"));
    if verbose_live_sync {
        base.add_directive(
            format!("{LIVE_SYNC_LOG_TARGET}=debug").parse().expect("static log directive is valid"),
        )
    } else {
        base
    }
}

#[cfg(test)]
mod log_filter_tests {
    use super::{log_filter, LIVE_SYNC_LOG_TARGET};

    #[test]
    fn rust_log_sets_the_level_and_unusable_values_keep_info() {
        assert_eq!(log_filter(Some("warn"), false).to_string(), "warn");
        for unusable in [None, Some(""), Some("  "), Some("fullmag_api=loudest")] {
            assert_eq!(log_filter(unusable, false).to_string(), "info", "{unusable:?}");
        }
    }

    #[test]
    fn verbose_switch_enables_only_the_live_sync_target() {
        let filter = log_filter(None, true).to_string();
        assert!(filter.contains(&format!("{LIVE_SYNC_LOG_TARGET}=debug")), "{filter}");
        assert!(filter.contains("info"), "{filter}");
    }
}

fn average_vector_components(values: &[f64], n_comp: usize) -> Option<[f64; 3]> {
    if values.is_empty() || n_comp == 0 || values.len() < n_comp {
        return None;
    }
    let vector_count = values.len() / n_comp;
    if vector_count == 0 {
        return None;
    }
    let mut sum_x = 0.0;
    let mut sum_y = 0.0;
    let mut sum_z = 0.0;
    for chunk in values.chunks_exact(n_comp) {
        sum_x += chunk[0];
        if n_comp > 1 {
            sum_y += chunk[1];
        }
        if n_comp > 2 {
            sum_z += chunk[2];
        }
    }
    Some([
        sum_x / vector_count as f64,
        sum_y / vector_count as f64,
        sum_z / vector_count as f64,
    ])
}

fn format_debug_vector_average(mean: Option<[f64; 3]>) -> String {
    match mean {
        Some([mx, my, mz]) => format!("[{mx:.6e}, {my:.6e}, {mz:.6e}]"),
        None => "-".to_string(),
    }
}

fn preview_debug_metrics(preview: Option<&PreviewState>) -> (u64, usize, Option<[f64; 3]>) {
    match preview {
        Some(PreviewState::Spatial(state)) => (
            state.source_step,
            state
                .vector_field_values
                .as_ref()
                .map(|values| values.len())
                .unwrap_or(0),
            state
                .vector_field_values
                .as_ref()
                .and_then(|values| average_vector_components(values, state.n_comp)),
        ),
        Some(PreviewState::GlobalScalar(state)) => (state.source_step, 0, None),
        None => (0, 0, None),
    }
}

fn live_state_has_fresh_preview(live_state: Option<&LiveState>) -> bool {
    live_state
        .and_then(|state| state.latest_step.preview_field.as_ref())
        .is_some()
}

fn build_preview_state(
    current: &SessionStateResponse,
    display_selection: &CurrentDisplaySelection,
    config: &CurrentPreviewConfig,
) -> Option<PreviewState> {
    match display_selection.selection.kind {
        fullmag_runner::DisplayKind::GlobalScalar => {
            build_global_scalar_preview_state(current, display_selection)
        }
        fullmag_runner::DisplayKind::VectorField
        | fullmag_runner::DisplayKind::TensorField
        | fullmag_runner::DisplayKind::SpatialScalar => {
            build_spatial_preview_state(current, display_selection, config)
        }
    }
}

fn build_spatial_preview_state(
    current: &SessionStateResponse,
    display_selection: &CurrentDisplaySelection,
    config: &CurrentPreviewConfig,
) -> Option<PreviewState> {
    let selection = &display_selection.selection;
    let quantity = resolve_preview_quantity(current, &selection.quantity)?;
    let component = normalize_preview_component(selection.preview_component());
    let (source_step, source_time) = current_preview_source(current);

    if let Some(field) = current
        .live_state
        .as_ref()
        .and_then(|state| state.latest_step.preview_field.as_ref())
        .filter(|field| field.config_revision == config.revision && field.quantity == quantity
            && crate::session::preview_field_source_is_qualified(current, field))
    {
        return build_preview_state_from_live_field(
            current,
            field,
            display_selection,
            config,
            component,
            source_step,
            source_time,
        );
    }

    if let Some(mut field) = current
        .live_state
        .as_ref()
        .and_then(|state| state.latest_step.preview_field.as_ref())
        .filter(|field| field.quantity == quantity
            && crate::session::preview_field_source_is_qualified(current, field))
        .cloned()
    {
        field.config_revision = config.revision;
        return build_preview_state_from_live_field(
            current,
            &field,
            display_selection,
            config,
            component,
            source_step,
            source_time,
        );
    }

    if let Some(mut field) = cached_preview_field_owned(current, &quantity)
        .filter(|field| crate::session::preview_field_source_is_qualified(current, field))
    {
        field.config_revision = config.revision;
        return build_preview_state_from_live_field(
            current,
            &field,
            display_selection,
            config,
            component,
            source_step,
            source_time,
        );
    }

    let unit = quantity_unit(&quantity).to_string();
    let display_kind = display_kind_for_quantity(&quantity).to_string();
    let quantity_domain = crate::preview::quantity_spatial_domain(&quantity).to_string();

    if let Some(mesh) = current.fem_mesh.as_ref() {
        let vectors = current_vector_field(current, &quantity)?.0;
        if vectors.len() != mesh.nodes.len() {
            return None;
        }
        let (min, max) = component_min_max(&vectors, component);
        let active_mask = crate::preview::mesh_preview_active_mask(mesh, &quantity);
        return Some(PreviewState::Spatial(SpatialPreviewState {
            display_kind,
            config_revision: config.revision,
            source_step,
            source_time,
            spatial_kind: "mesh".to_string(),
            quantity,
            unit,
            quantity_domain,
            component: component.to_string(),
            layer: 0,
            all_layers: true,
            view_type: if component == "3D" { "3D" } else { "2D" }.to_string(),
            vector_payload_id: None,
            vector_field_values: Some(flatten_vectors(&vectors)),
            scalar_field: Vec::new(),
            min,
            max,
            n_comp: 3,
            max_points: config.max_points as usize,
            data_points_count: vectors.len(),
            x_possible_sizes: Vec::new(),
            y_possible_sizes: Vec::new(),
            x_chosen_size: 0,
            y_chosen_size: 0,
            applied_x_chosen_size: 0,
            applied_y_chosen_size: 0,
            applied_layer_stride: 1,
            auto_scale_enabled: config.auto_scale_enabled,
            auto_downscaled: false,
            auto_downscale_message: None,
            preview_grid: [vectors.len(), 1, 1],
            fem_mesh: Some(fullmag_runner::FemMeshPayload::clone(mesh)),
            original_node_count: Some(mesh.nodes.len()),
            original_face_count: Some(mesh.facet_count()),
            active_mask,
        }));
    }

    let (vectors, grid) = current_vector_field(current, &quantity)?;
    if vectors.is_empty() {
        return None;
    }
    let [full_x, full_y, full_z] = grid;
    if full_x == 0 || full_y == 0 || full_z == 0 || vectors.len() != full_x * full_y * full_z {
        return None;
    }

    let x_possible_sizes = candidate_preview_sizes(full_x);
    let y_possible_sizes = candidate_preview_sizes(full_y);
    let requested_x = choose_preview_size(config.x_chosen_size as usize, &x_possible_sizes, full_x);
    let requested_y = choose_preview_size(config.y_chosen_size as usize, &y_possible_sizes, full_y);

    if component == "3D" {
        let (applied_x, applied_y, stride, auto_downscaled) = if config.auto_scale_enabled {
            fit_preview_grid_3d(requested_x, requested_y, full_z, config.max_points as usize)
        } else {
            (requested_x, requested_y, 1, false)
        };
        let preview_z = full_z.div_ceil(stride).max(1);

        let vectors = resample_grid_vectors_3d(
            &vectors,
            [full_x, full_y, full_z],
            [applied_x, applied_y, preview_z],
            stride,
        );
        let (min, max) = component_min_max(&vectors, component);
        let auto_downscale_message = auto_downscaled.then(|| {
            format!(
                "Preview auto-fit from {}x{}x{} to {}x{}x{} within {} points",
                full_x, full_y, full_z, applied_x, applied_y, preview_z, config.max_points
            )
        });
        return Some(PreviewState::Spatial(SpatialPreviewState {
            display_kind,
            config_revision: config.revision,
            source_step,
            source_time,
            spatial_kind: "grid".to_string(),
            quantity,
            unit,
            quantity_domain,
            component: component.to_string(),
            layer: (config.layer as usize).min(full_z.saturating_sub(1)),
            all_layers: config.all_layers,
            view_type: "3D".to_string(),
            vector_payload_id: None,
            vector_field_values: Some(flatten_vectors(&vectors)),
            scalar_field: Vec::new(),
            min,
            max,
            n_comp: 3,
            max_points: config.max_points as usize,
            data_points_count: vectors.len(),
            x_possible_sizes: x_possible_sizes.clone(),
            y_possible_sizes: y_possible_sizes.clone(),
            x_chosen_size: requested_x,
            y_chosen_size: requested_y,
            applied_x_chosen_size: applied_x,
            applied_y_chosen_size: applied_y,
            applied_layer_stride: stride,
            auto_scale_enabled: config.auto_scale_enabled,
            auto_downscaled,
            auto_downscale_message,
            preview_grid: [applied_x, applied_y, preview_z],
            fem_mesh: None,
            original_node_count: None,
            original_face_count: None,
            active_mask: None,
        }));
    }

    let layer = (config.layer as usize).min(full_z.saturating_sub(1));
    let effective_layers = if config.all_layers { full_z } else { 1 };
    let (applied_x, applied_y, auto_downscaled) = if config.auto_scale_enabled {
        fit_preview_grid_2d(
            requested_x,
            requested_y,
            effective_layers,
            config.max_points as usize,
        )
    } else {
        (requested_x, requested_y, false)
    };
    let scalar_field = resample_grid_scalar_2d(
        &vectors,
        [full_x, full_y, full_z],
        [applied_x, applied_y],
        component,
        layer,
        config.all_layers,
    );
    let (min, max) = scalar_min_max(&scalar_field);
    let auto_downscale_message = auto_downscaled.then(|| {
        format!(
            "Preview auto-fit from {}x{} to {}x{} within {} points",
            full_x, full_y, applied_x, applied_y, config.max_points
        )
    });
    Some(PreviewState::Spatial(SpatialPreviewState {
        display_kind,
        config_revision: config.revision,
        source_step,
        source_time,
        spatial_kind: "grid".to_string(),
        quantity,
        unit,
        quantity_domain,
        component: component.to_string(),
        layer,
        all_layers: config.all_layers,
        view_type: "2D".to_string(),
        vector_payload_id: None,
        vector_field_values: None,
        scalar_field,
        min,
        max,
        n_comp: 1,
        max_points: config.max_points as usize,
        data_points_count: applied_x * applied_y,
        x_possible_sizes,
        y_possible_sizes,
        x_chosen_size: requested_x,
        y_chosen_size: requested_y,
        applied_x_chosen_size: applied_x,
        applied_y_chosen_size: applied_y,
        applied_layer_stride: 1,
        auto_scale_enabled: config.auto_scale_enabled,
        auto_downscaled,
        auto_downscale_message,
        preview_grid: [applied_x, applied_y, 1],
        fem_mesh: None,
        original_node_count: None,
        original_face_count: None,
        active_mask: None,
    }))
}

fn build_global_scalar_preview_state(
    current: &SessionStateResponse,
    display_selection: &CurrentDisplaySelection,
) -> Option<PreviewState> {
    let quantity = resolve_global_scalar_quantity(current, &display_selection.selection.quantity)?;
    let value = current_global_scalar_value(current, &quantity)?;
    let (source_step, source_time) = current_preview_source(current);
    Some(PreviewState::GlobalScalar(GlobalScalarPreviewState {
        display_kind: display_kind_for_quantity(&quantity).to_string(),
        config_revision: display_selection.revision,
        source_step,
        source_time,
        quantity: quantity.clone(),
        unit: quantity_unit(&quantity).to_string(),
        value,
    }))
}

fn build_preview_state_from_live_field(
    current: &SessionStateResponse,
    field: &LivePreviewField,
    display_selection: &CurrentDisplaySelection,
    config: &CurrentPreviewConfig,
    component: &str,
    source_step: u64,
    source_time: f64,
) -> Option<PreviewState> {
    let preview_grid = [
        field.preview_grid[0] as usize,
        field.preview_grid[1] as usize,
        field.preview_grid[2] as usize,
    ];
    let original_grid = [
        field.original_grid[0] as usize,
        field.original_grid[1] as usize,
        field.original_grid[2] as usize,
    ];
    let n_comp = quantity_spec(&field.quantity)
        .map(|spec| spec.n_comp as usize)
        .unwrap_or(3);
    if n_comp == 1 && field.spatial_kind == "grid" {
        let scalar_field = sampled_flat_grid_scalar_2d(&field.vector_field_values, preview_grid);
        let (min, max) = scalar_min_max(&scalar_field);
        let x_possible_sizes = if original_grid[0] > 0 {
            candidate_preview_sizes(original_grid[0])
        } else {
            Vec::new()
        };
        let y_possible_sizes = if original_grid[1] > 0 {
            candidate_preview_sizes(original_grid[1])
        } else {
            Vec::new()
        };
        return Some(PreviewState::Spatial(SpatialPreviewState {
            display_kind: display_kind_for_quantity(&field.quantity).to_string(),
            config_revision: field.config_revision,
            source_step,
            source_time,
            spatial_kind: "grid".to_string(),
            quantity: field.quantity.clone(),
            unit: field.unit.clone(),
            quantity_domain: field.quantity_domain.clone(),
            component: if component == "3D" {
                "magnitude"
            } else {
                component
            }
            .to_string(),
            layer: display_selection
                .selection
                .layer
                .min(field.original_grid[2].saturating_sub(1)) as usize,
            all_layers: display_selection.selection.all_layers,
            view_type: "2D".to_string(),
            vector_payload_id: None,
            vector_field_values: None,
            scalar_field,
            min,
            max,
            n_comp: 1,
            max_points: config.max_points as usize,
            data_points_count: preview_grid.iter().product(),
            x_possible_sizes,
            y_possible_sizes,
            x_chosen_size: field.x_chosen_size as usize,
            y_chosen_size: field.y_chosen_size as usize,
            applied_x_chosen_size: field.applied_x_chosen_size as usize,
            applied_y_chosen_size: field.applied_y_chosen_size as usize,
            applied_layer_stride: field.applied_layer_stride as usize,
            auto_scale_enabled: config.auto_scale_enabled,
            auto_downscaled: field.auto_downscaled,
            auto_downscale_message: field.auto_downscale_message.clone(),
            preview_grid,
            fem_mesh: None,
            original_node_count: None,
            original_face_count: None,
            active_mask: field.active_mask.clone(),
        }));
    }
    let vectors = field
        .vector_field_values
        .chunks_exact(3)
        .map(|chunk| [chunk[0], chunk[1], chunk[2]])
        .collect::<Vec<_>>();
    let display_kind = display_kind_for_quantity(&field.quantity).to_string();

    if field.spatial_kind == "mesh" {
        let mesh = current.fem_mesh.as_ref()?.clone();
        let (min, max) = component_min_max(&vectors, component);
        let active_mask = field
            .active_mask
            .clone()
            .or_else(|| crate::preview::mesh_preview_active_mask(&mesh, &field.quantity));
        return Some(PreviewState::Spatial(SpatialPreviewState {
            display_kind,
            config_revision: field.config_revision,
            source_step,
            source_time,
            spatial_kind: "mesh".to_string(),
            quantity: field.quantity.clone(),
            unit: field.unit.clone(),
            quantity_domain: field.quantity_domain.clone(),
            component: component.to_string(),
            layer: 0,
            all_layers: true,
            view_type: if component == "3D" { "3D" } else { "2D" }.to_string(),
            vector_payload_id: None,
            vector_field_values: Some(field.vector_field_values.clone()),
            scalar_field: Vec::new(),
            min,
            max,
            n_comp: 3,
            max_points: config.max_points as usize,
            data_points_count: vectors.len(),
            x_possible_sizes: Vec::new(),
            y_possible_sizes: Vec::new(),
            x_chosen_size: field.x_chosen_size as usize,
            y_chosen_size: field.y_chosen_size as usize,
            applied_x_chosen_size: field.applied_x_chosen_size as usize,
            applied_y_chosen_size: field.applied_y_chosen_size as usize,
            applied_layer_stride: field.applied_layer_stride as usize,
            auto_scale_enabled: config.auto_scale_enabled,
            auto_downscaled: field.auto_downscaled,
            auto_downscale_message: field.auto_downscale_message.clone(),
            preview_grid,
            fem_mesh: Some(fullmag_runner::FemMeshPayload::clone(&mesh)),
            original_node_count: Some(mesh.nodes.len()),
            original_face_count: Some(mesh.facet_count()),
            active_mask,
        }));
    }

    let x_possible_sizes = if original_grid[0] > 0 {
        candidate_preview_sizes(original_grid[0])
    } else {
        Vec::new()
    };
    let y_possible_sizes = if original_grid[1] > 0 {
        candidate_preview_sizes(original_grid[1])
    } else {
        Vec::new()
    };

    if component == "3D" {
        let (min, max) = component_min_max(&vectors, component);
        return Some(PreviewState::Spatial(SpatialPreviewState {
            display_kind,
            config_revision: field.config_revision,
            source_step,
            source_time,
            spatial_kind: "grid".to_string(),
            quantity: field.quantity.clone(),
            unit: field.unit.clone(),
            quantity_domain: field.quantity_domain.clone(),
            component: component.to_string(),
            layer: display_selection
                .selection
                .layer
                .min(field.original_grid[2].saturating_sub(1)) as usize,
            all_layers: display_selection.selection.all_layers,
            view_type: "3D".to_string(),
            vector_payload_id: None,
            vector_field_values: Some(field.vector_field_values.clone()),
            scalar_field: Vec::new(),
            min,
            max,
            n_comp: 3,
            max_points: config.max_points as usize,
            data_points_count: vectors.len(),
            x_possible_sizes,
            y_possible_sizes,
            x_chosen_size: field.x_chosen_size as usize,
            y_chosen_size: field.y_chosen_size as usize,
            applied_x_chosen_size: field.applied_x_chosen_size as usize,
            applied_y_chosen_size: field.applied_y_chosen_size as usize,
            applied_layer_stride: field.applied_layer_stride as usize,
            auto_scale_enabled: config.auto_scale_enabled,
            auto_downscaled: field.auto_downscaled,
            auto_downscale_message: field.auto_downscale_message.clone(),
            preview_grid,
            fem_mesh: None,
            original_node_count: None,
            original_face_count: None,
            active_mask: field.active_mask.clone(),
        }));
    }

    let scalar_field = sampled_grid_scalar_2d(&vectors, preview_grid, component);
    let (min, max) = scalar_min_max(&scalar_field);
    Some(PreviewState::Spatial(SpatialPreviewState {
        display_kind,
        config_revision: field.config_revision,
        source_step,
        source_time,
        spatial_kind: "grid".to_string(),
        quantity: field.quantity.clone(),
        unit: field.unit.clone(),
        quantity_domain: field.quantity_domain.clone(),
        component: component.to_string(),
        layer: display_selection
            .selection
            .layer
            .min(field.original_grid[2].saturating_sub(1)) as usize,
        all_layers: display_selection.selection.all_layers,
        view_type: "2D".to_string(),
        vector_payload_id: None,
        vector_field_values: None,
        scalar_field,
        min,
        max,
        n_comp: 1,
        max_points: config.max_points as usize,
        data_points_count: preview_grid[0] * preview_grid[1],
        x_possible_sizes,
        y_possible_sizes,
        x_chosen_size: field.x_chosen_size as usize,
        y_chosen_size: field.y_chosen_size as usize,
        applied_x_chosen_size: field.applied_x_chosen_size as usize,
        applied_y_chosen_size: field.applied_y_chosen_size as usize,
        applied_layer_stride: field.applied_layer_stride as usize,
        auto_scale_enabled: config.auto_scale_enabled,
        auto_downscaled: field.auto_downscaled,
        auto_downscale_message: field.auto_downscale_message.clone(),
        preview_grid,
        fem_mesh: None,
        original_node_count: None,
        original_face_count: None,
        active_mask: field.active_mask.clone(),
    }))
}

fn resolve_preview_quantity(current: &SessionStateResponse, requested: &str) -> Option<String> {
    let is_preview_compatible = |quantity_id: &str| {
        quantity_spec(quantity_id).is_some_and(|spec| spec.shape != QuantityKind::GlobalScalar)
    };
    if current.quantities.iter().any(|quantity| {
        quantity.available && quantity.id == requested && is_preview_compatible(&quantity.id)
    }) {
        return Some(requested.to_string());
    }
    // PH-00: explicit fallback with diagnostic log instead of silent first-available.
    let fallback = current
        .quantities
        .iter()
        .find(|quantity| quantity.available && is_preview_compatible(&quantity.id))
        .map(|quantity| quantity.id.clone());
    if let Some(ref fb) = fallback {
        eprintln!(
            "[quantities] preview fallback: requested '{}' unavailable, using '{}'",
            requested, fb
        );
    }
    fallback
}

fn resolve_global_scalar_quantity(
    current: &SessionStateResponse,
    requested: &str,
) -> Option<String> {
    if accepted_field_materialization::current_global_energy(current, requested).is_some() {
        return Some(requested.to_owned());
    }
    let is_global_scalar = |quantity_id: &str| {
        quantity_spec(quantity_id).is_some_and(|spec| spec.shape == QuantityKind::GlobalScalar)
    };
    if current.quantities.iter().any(|quantity| {
        quantity.available && quantity.id == requested && is_global_scalar(&quantity.id)
    }) {
        return Some(requested.to_string());
    }
    // PH-00: explicit fallback with diagnostic log instead of silent first-available.
    let fallback = current
        .quantities
        .iter()
        .find(|quantity| quantity.available && is_global_scalar(&quantity.id))
        .map(|quantity| quantity.id.clone());
    if let Some(ref fb) = fallback {
        eprintln!(
            "[quantities] global scalar fallback: requested '{}' unavailable, using '{}'",
            requested, fb
        );
    }
    fallback
}

fn current_preview_source(current: &SessionStateResponse) -> (u64, f64) {
    if let Some(publication) = crate::live_authored_initial_state::current_publication(current) {
        return (publication.frame.source_step, publication.frame.source_time_seconds.unwrap_or(0.0));
    }
    if let Some(live_state) = current
        .live_state
        .as_ref()
        .filter(|state| state.latest_step.is_physical_observation())
    {
        return (live_state.latest_step.step, live_state.latest_step.time);
    }
    if let Some(row) = current
        .scalar_rows
        .iter()
        .rev()
        .find(|row| row.is_physical_observation())
    {
        return (row.step, row.time);
    }
    if let Some(run) = current.run.as_ref() {
        return (run.total_steps as u64, run.final_time.unwrap_or(0.0));
    }
    (0, 0.0)
}

fn current_global_scalar_value(current: &SessionStateResponse, quantity: &str) -> Option<f64> {
    if let Some(value) = accepted_field_materialization::current_global_energy(current, quantity) {
        return Some(value);
    }
    if has_nonphysical_latest_step(current) {
        return None;
    }
    let metric_key = quantity_spec(quantity)?.scalar_metric_key?;
    current
        .scalar_rows
        .iter()
        .rev()
        .find(|row| row.is_physical_observation())
        .and_then(|row| scalar_row_metric_value(row, metric_key))
        .or_else(|| {
            current
                .live_state
                .as_ref()
                .filter(|state| state.latest_step.is_physical_observation())
                .and_then(|state| live_step_metric_value(&state.latest_step, metric_key))
        })
        .or_else(|| {
            // Only the component fallback needs plan provenance. Do not clone
            // mesh/material arrays on live reads or unrelated scalar requests.
            let plan = (metric_key == "e_rotated_dmi")
                .then(|| current.metadata.as_ref()?.execution_plan())
                .flatten();
            run_manifest_scalar_value(current.run.as_ref(), metric_key, plan.as_deref())
        })
}

fn scalar_row_metric_value(row: &ScalarRow, metric_key: &str) -> Option<f64> {
    match metric_key {
        "e_ex" => Some(row.e_ex),
        "e_demag" => Some(row.e_demag),
        "e_ext" => Some(row.e_ext),
        "e_ani" => Some(row.e_ani),
        "e_dmi" => Some(row.e_dmi),
        "e_rotated_dmi" => row.e_rotated_dmi,
        "e_total" => Some(row.e_total),
        _ => None,
    }
}

mod imported_geometry_sources;

#[cfg(test)]
#[path = "material_library/tests.rs"]
mod material_library_tests;
