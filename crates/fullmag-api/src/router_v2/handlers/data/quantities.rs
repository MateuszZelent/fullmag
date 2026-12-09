//! Quantity catalog endpoint under the canonical resource-first v1 contract.

use axum::{extract::{Query, State}, Json};
use std::sync::Arc;

use crate::schemas::quantities::QuantityCatalogResponse;
use crate::session::{
    relevant_field_materialization_status, resolved_current_field_source,
    ResolvedCurrentFieldSource,
};
use crate::types::{AppState, SessionStateResponse};
use fullmag_quantities::{quantity_spec, QuantitySpec};
use fullmag_runner::{
    resolve_quantity_capability, FieldCarrierDescriptor, FieldPayloadState,
    QuantityMaterializationCapability, ResolvedQuantityCapabilityContext,
};

use super::resolved_spatial_field::{
    full_field_publication_carrier_identity, resolve_current_spatial_field_metadata,
    SpatialFieldCarrier, SpatialFieldSourceKind,
};

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/quantities",
    params(crate::schemas::fields::ArtifactFieldCatalogQuery),
    responses(
        (status = 200, description = "Quantity catalog", body = QuantityCatalogResponse),
    ),
    tag = "data"
)]
pub async fn get_quantities_catalog(
    State(state): State<Arc<AppState>>,
    Query(query): Query<crate::schemas::fields::ArtifactFieldCatalogQuery>,
) -> Result<Json<QuantityCatalogResponse>, crate::error::ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let artifact_fields = match query.stage_id.as_deref() {
        Some(stage) => super::inspection_field_provider::catalog_fields_for_stage(&state, stage).await?,
        None => Vec::new(),
    };
    let mut response = QuantityCatalogResponse::build();
    let guard = state.current_live_state.read().await;
    let snapshot = guard
        .as_ref()
        .ok_or_else(|| crate::error::ApiError::not_found("no active local live workspace"))?;
    crate::ensure_current_live_request_context(
        snapshot,
        &request_context,
        state
            .current_live_session_epoch
            .load(std::sync::atomic::Ordering::Acquire),
    )?;
    for field in &artifact_fields {super::inspection_field_provider::ensure_observation(snapshot,field)?;}
    annotate_runtime_quantity_state(&mut response, snapshot);
    if query.stage_id.is_some() {
        response.quantities.retain(|entry| artifact_fields.iter().any(|field| field.quantity_id == entry.id));
    }
    for field in &artifact_fields {
        let Some(entry)=response.quantities.iter_mut().find(|entry|entry.id==field.quantity_id) else {continue;};
        let capability=super::inspection_field_provider::capability(field)?;
        let renderable=capability.render==fullmag_runner::QuantityRenderCapability::Renderable;
        let next:crate::schemas::quantities::ResolvedQuantityCapability=capability.into();
        let already_artifact=entry.resolved_capability.as_ref().is_some_and(|old|old.lane=="artifact_inspection_read_only");
        if already_artifact {entry.resolved_capability.as_mut().expect("artifact capability").carriers.extend(next.carriers);}
        else {entry.resolved_capability=Some(next);}
        entry.capability_state="supported".into();entry.requestable=true;entry.renderable=renderable;
        entry.materializable=false;entry.materialization_state="stale_complete".into();
        entry.materialization_reason_code=Some("historical_inspection_read_only".into());
        // The solver capability remains the ordinary resolved-plan truth.
        entry.location=super::inspection_field_provider::locator(field)?.indexing.as_str().into();
    }
    Ok(Json(response))
}

fn annotate_runtime_quantity_state(
    response: &mut QuantityCatalogResponse,
    snapshot: &SessionStateResponse,
) {
    let standalone_inspection = snapshot
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get("execution_plan"))
        .and_then(|plan| plan.get("backend_plan"))
        .and_then(|plan| plan.get("kind"))
        .and_then(serde_json::Value::as_str)
        == Some("antenna_external_lead_inspection");
    // An unresolved workspace remains unknown. A resolved nonmagnetic
    // inspection, however, has no magnetic provider: use the canonical
    // unavailable capability path even without a magnetic runtime profile.
    let field_only = snapshot.metadata.as_ref()
        .and_then(|metadata| metadata.get("magnetic_state_present"))
        .and_then(serde_json::Value::as_bool) == Some(false);
    let prepared_m_without_runtime_capabilities = snapshot.capabilities.is_none()
        && !standalone_inspection
        && quantity_spec("m").is_some_and(|spec| {
            prepared_initial_state_m_carriers(snapshot, spec, spec.domain.as_str()).is_some()
        });
    let prepared_only = snapshot.capabilities.is_none() && !standalone_inspection && !field_only;
    let prepared_damping = prepared_only && quantity_spec("mat_alpha").is_some_and(|spec|
        prepared_damping_carriers(snapshot, spec, spec.domain.as_str()).is_some());
    for entry in &mut response.quantities {
        let Some(spec) = quantity_spec(&entry.id) else {
            continue;
        };
        let live_spec = gpu_m1_live_preview_spec(snapshot, spec);
        let spec = live_spec.as_ref().unwrap_or(spec);
        if prepared_only
            && !(entry.id == "m" && prepared_m_without_runtime_capabilities
                || entry.id == "mat_alpha" && prepared_damping
                || prepared_evaluation_binding(snapshot, spec).is_some()
                || super::fields::has_saved_transport_field(snapshot, &entry.id))
        {
            continue;
        }
        let preliminary = resolved_quantity_capability_for_snapshot(
            snapshot,
            spec,
            QuantityMaterializationCapability::Unmaterialized,
            Vec::new(),
            spec.domain.as_str(),
        );
        let supported = preliminary.provider == fullmag_runner::QuantityProviderCapability::Available
            && !matches!(
                preliminary.reason_code.as_deref(),
                Some(PREPARED_DAMPING_READ_ONLY | PREPARED_FIELD_READ_ONLY | SAVED_TRANSPORT_READ_ONLY)
            );

        let status = relevant_field_materialization_status(snapshot, &entry.id);
        let resolved_field = super::fields::resolve_transport_spatial_field(snapshot, &entry.id)
            .and_then(|saved| match saved {
                Some(field) => Ok(Some(field)),
                None => resolve_current_spatial_field_metadata(snapshot, &entry.id, usize::from(spec.n_comp)),
            })
            .ok()
            .flatten();
        // Metadata resolution validates the descriptor's value_count and
        // current domain without reading a binary field payload.
        let has_payload = resolved_field.is_some()
            || crate::accepted_field_materialization::current_global_energy(snapshot, &entry.id).is_some();
        let unavailable_payload_state = || {
            if supported {
                ("unmaterialized", Some("field_unmaterialized"))
            } else {
                ("unsupported", Some("quantity_unsupported"))
            }
        };
        let (materialization_state, reason_code) = match status.map(|status| status.state) {
            Some(fullmag_runner::LiveFieldMaterializationState::Pending) => {
                if has_payload {
                    ("stale_complete", Some("field_stale_complete"))
                } else {
                    ("pending", Some("field_materialization_pending"))
                }
            }
            Some(fullmag_runner::LiveFieldMaterializationState::Superseded) => {
                if has_payload {
                    ("stale_complete", Some("field_stale_complete"))
                } else {
                    unavailable_payload_state()
                }
            }
            Some(fullmag_runner::LiveFieldMaterializationState::Error) => {
                ("error", Some("field_materialization_error"))
            }
            Some(fullmag_runner::LiveFieldMaterializationState::Complete) if has_payload => {
                ("complete", None)
            }
            Some(fullmag_runner::LiveFieldMaterializationState::Complete) => {
                unavailable_payload_state()
            }
            None if has_payload => ("complete", None),
            None => unavailable_payload_state(),
        };
        entry.materialization_state = materialization_state.to_string();
        entry.materialization_reason_code = reason_code.map(str::to_string);

        let materialization = match materialization_state {
            "complete" | "stale_complete" => QuantityMaterializationCapability::Materialized,
            "pending" => QuantityMaterializationCapability::Pending,
            "unmaterialized" => QuantityMaterializationCapability::Unmaterialized,
            _ => QuantityMaterializationCapability::Unavailable,
        };
        let carriers = if matches!(materialization_state, "complete" | "stale_complete") {
            resolved_field
                .as_ref()
                .and_then(full_field_publication_carrier_identity)
                .map(|identity| {
                    current_field_carriers(
                        spec,
                        &identity.scope_kind,
                        identity.scope_id.as_deref(),
                        &identity.carrier_id,
                        Some(&identity.carrier_fingerprint),
                        None,
                    )
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let resolved = resolved_quantity_capability_for_snapshot(
            snapshot,
            spec,
            materialization,
            carriers,
            spec.domain.as_str(),
        );
        entry.capability_state = if resolved.provider == fullmag_runner::QuantityProviderCapability::Available {
            "supported"
        } else {
            "unsupported"
        }
        .to_string();
        entry.solver_capability = if supported { "supported" } else { "unsupported" }.to_string();
        entry.requestable = matches!(
            resolved.request,
            fullmag_runner::QuantityRequestCapability::FieldVector
                | fullmag_runner::QuantityRequestCapability::ScalarResource
        );
        entry.materializable = supported && matches!(
            resolved.request,
            fullmag_runner::QuantityRequestCapability::FieldVector
        ) && resolved.reason_code.as_deref() != Some("prepared_initial_state");
        // The Docker runtime has no evaluator for a prepared state (ADR 0071):
        // before a run starts such a field is supported but not computable.
        // A running or finished run captures demanded fields live and
        // publishes the full catalog at the end, so it stays requestable.
        if entry.materializable
            && materialization_state == "unmaterialized"
            && accepted_fields_require_terminal_run(snapshot)
        {
            entry.materializable = false;
            entry.materialization_reason_code = Some("accepted_state_required".to_string());
        }
        if super::field_resolution::current_fem_damping_uses_nodes(snapshot, &entry.id) {
            entry.location = "node".to_owned();
        }
        entry.renderable = resolved.render == fullmag_runner::QuantityRenderCapability::Renderable;
        if live_spec.is_some() {
            entry.location = spec.location.as_str().to_owned();
            entry.interactive_preview = spec.interactive_preview;
            entry.supports_preview_2d = spec.supports_preview_2d;
            entry.supports_preview_3d = spec.supports_preview_3d;
            entry.publication_state = match resolved.publication {
                fullmag_runner::QuantityPublicationCapability::Interactive => "interactive",
                fullmag_runner::QuantityPublicationCapability::ExportOnly => "export_only",
                fullmag_runner::QuantityPublicationCapability::Hidden => "hidden",
            }
            .to_owned();
        }
        entry.resolved_capability = Some(resolved.into());
    }
}

/// Whether field materialization must wait for an accepted run to start.
///
/// Only a prepared state (no run, or a run awaiting its first Compute before
/// any stage has completed) lacks an evaluator in the Docker runtime. While
/// the run computes, the UI demand reaches the worker and the next heavy
/// payload captures the field; once a stage has completed or the run ends,
/// accepted fields remain requestable even across inter-stage handoffs.
pub(crate) fn accepted_fields_require_terminal_run(snapshot: &SessionStateResponse) -> bool {
    let has_completed_stage = snapshot.stage_execution.as_ref().is_some_and(|exec| {
        !exec.completed_stage_indexes.is_empty()
            || exec
                .stage_statuses
                .iter()
                .any(|status| *status == crate::types::StageLifecycleState::Completed)
    });
    accepted_fields_await_run_with_stages(
        crate::live_accepted_execution::docker_api_only_runtime(),
        snapshot.run.as_ref().map(|run| run.status.as_str()),
        has_completed_stage,
    )
}

fn accepted_fields_await_run_with_stages(
    docker_runtime: bool,
    run_status: Option<&str>,
    has_completed_stage: bool,
) -> bool {
    if has_completed_stage {
        return false;
    }
    accepted_fields_await_run(docker_runtime, run_status)
}

/// Pure decision behind `accepted_fields_require_terminal_run`.
fn accepted_fields_await_run(docker_runtime: bool, run_status: Option<&str>) -> bool {
    docker_runtime
        && !run_status.is_some_and(|status| {
            matches!(status, "running" | "stopping" | "completed" | "failed" | "cancelled")
        })
}

pub(super) fn gpu_m1_live_preview_spec(
    snapshot: &SessionStateResponse,
    spec: &QuantitySpec,
) -> Option<QuantitySpec> {
    snapshot.capabilities.as_ref()?.gpu_m1_live_preview_spec(spec)
}

pub(crate) fn current_field_carriers(
    spec: &QuantitySpec,
    scope_kind: &str,
    scope_id: Option<&str>,
    carrier_id: &str,
    carrier_fingerprint: Option<&str>,
    payload_version: Option<&str>,
) -> Vec<FieldCarrierDescriptor> {
    if !matches!(
        spec.shape,
        fullmag_quantities::QuantityShape::VectorField
            | fullmag_quantities::QuantityShape::TensorField
            | fullmag_quantities::QuantityShape::SpatialScalar
    ) || carrier_id.trim().is_empty()
        || carrier_fingerprint.is_none_or(|fingerprint| fingerprint.trim().is_empty())
        || carrier_id.starts_with("declared:")
    {
        return Vec::new();
    }
    vec![FieldCarrierDescriptor {
        carrier_id: carrier_id.to_string(),
        carrier_fingerprint: carrier_fingerprint.unwrap().to_string(),
        scope: scope_kind.to_string(),
        scope_kind: scope_kind.to_string(),
        scope_id: scope_id.map(str::to_string),
        components: spec.n_comp,
        indexing: spec.location.as_str().to_string(),
        view: spec.default_component.as_str().to_string(),
        payload_version: payload_version.map(str::to_string),
        payload_state: FieldPayloadState::Current,
    }]
}

const PREPARED_DAMPING_READ_ONLY: &str = "prepared_damping_read_only";
const SAVED_TRANSPORT_READ_ONLY: &str = "saved_transport_read_only";
const PREPARED_FIELD_READ_ONLY: &str = "prepared_field_read_only";

/// Read permission follows the published step-zero carrier, independently of
/// whether a solver has resolved an execution lane for the Study.
fn prepared_evaluation_binding<'a>(
    snapshot: &'a SessionStateResponse,
    spec: &QuantitySpec,
) -> Option<&'a crate::schemas::common::FieldPublicationBinding> {
    if !spec.ui_exposed
        || !spec.interactive_preview
        || !spec.supports_preview_3d
        || !matches!(
            spec.shape,
            fullmag_quantities::QuantityShape::VectorField
                | fullmag_quantities::QuantityShape::SpatialScalar
        )
    {
        return None;
    }
    let quantity = spec.id.as_str();
    let bundle = snapshot.field_publication_bundles.get(quantity)?;
    let raw = snapshot.latest_fields.get(quantity)?;
    let source = raw.pointer("/provenance/source")?.as_str()?;
    if source != crate::prepared_observation_adoption::PROVENANCE_SOURCE
        || bundle.observation_frame.source_step != 0
        || !crate::live_authored_initial_state::qualifies_frame(snapshot, &bundle.observation_frame)
    {
        return None;
    }
    let ResolvedCurrentFieldSource::Latest(selected) =
        resolved_current_field_source(snapshot, quantity, usize::from(spec.n_comp))?
    else {
        return None;
    };
    std::ptr::eq(selected, raw).then_some(&bundle.field)
}

pub(super) fn saved_transport_capability(
    snapshot: &SessionStateResponse,
    spec: &QuantitySpec,
    carriers: Vec<FieldCarrierDescriptor>,
    scope: &str,
) -> fullmag_runner::ResolvedQuantityCapability {
    read_only_spatial_capability(snapshot, spec, carriers, scope, SAVED_TRANSPORT_READ_ONLY)
}

fn read_only_spatial_capability(
    snapshot: &SessionStateResponse,
    spec: &QuantitySpec,
    carriers: Vec<FieldCarrierDescriptor>,
    scope: &str,
    source: &str,
) -> fullmag_runner::ResolvedQuantityCapability {
    use fullmag_runner::{
        QuantityProviderCapability, QuantityPublicationCapability, QuantityRenderCapability,
        QuantityRequestCapability, ResolvedQuantityCapability,
    };

    let provider = QuantityProviderCapability::Available;
    let request = QuantityRequestCapability::FieldVector;
    let materialization = if carriers.is_empty() {
        QuantityMaterializationCapability::Unmaterialized
    } else {
        QuantityMaterializationCapability::Materialized
    };
    let projections = fullmag_runner::resolve_quantity_projection_capabilities(
        spec, provider, request, materialization, &carriers,
    );
    let render = if spec.shape == fullmag_quantities::QuantityShape::TensorField {
        QuantityRenderCapability::UnsupportedShape
    } else {
        QuantityRenderCapability::Renderable
    };
    ResolvedQuantityCapability {
        quantity_id: spec.id.as_str().to_string(), provider, request, materialization, render,
        publication: QuantityPublicationCapability::Interactive, scope: scope.to_string(),
        reason_code: Some(source.to_owned()), lane: source.to_owned(),
        precision: snapshot.session.resolved_precision.as_deref()
            .unwrap_or(snapshot.session.precision.as_str()).to_string(),
        carriers, projections,
    }
}

/// A scene coefficient can be inspected before a solver has selected a provider.
/// Require the exact current authored or plan-owned data and its physical carrier.
fn prepared_damping_carriers(
    snapshot: &SessionStateResponse,
    spec: &QuantitySpec,
    scope: &str,
) -> Option<Vec<FieldCarrierDescriptor>> {
    if spec.id.as_str() != "mat_alpha" || matches!(scope.trim(), "" | "airbox") {
        return None;
    }
    let raw = snapshot.latest_fields.get("mat_alpha")?;
    let verified = if crate::live_authored_damping::publication_revision(snapshot).is_some() {
        crate::live_authored_damping::matches_publication(snapshot, raw)
    } else {
        crate::session::authored_material_field_matches_memoized(snapshot, "mat_alpha", raw)
    };
    if !verified {
        return None;
    }
    let field = resolve_current_spatial_field_metadata(snapshot, "mat_alpha", 1).ok()??;
    if field.source_kind != SpatialFieldSourceKind::Materialized {
        return None;
    }
    let identity = full_field_publication_carrier_identity(&field)
        .or_else(|| super::resolved_spatial_field::authored_multilayer_publication_carrier_identity(&field))?;
    let mut carriers = current_field_carriers(spec, &identity.scope_kind, identity.scope_id.as_deref(),
        &identity.carrier_id, Some(&identity.carrier_fingerprint), None);
    if matches!(field.carrier, SpatialFieldCarrier::FemNodes { .. }) {
        for carrier in &mut carriers { carrier.indexing = "node".to_owned(); }
    }
    (!carriers.is_empty()).then_some(carriers)
}

pub(crate) fn resolved_quantity_capability_for_snapshot(
    snapshot: &SessionStateResponse,
    spec: &QuantitySpec,
    materialization: QuantityMaterializationCapability,
    carriers: Vec<FieldCarrierDescriptor>,
    scope: &str,
) -> fullmag_runner::ResolvedQuantityCapability {
    if super::fields::has_saved_transport_field(snapshot, spec.id.as_str()) {
        return saved_transport_capability(snapshot, spec, carriers, scope);
    }
    let precision = snapshot
        .session
        .resolved_precision
        .as_deref()
        .unwrap_or(snapshot.session.precision.as_str());
    let domain_allowed_in_field_only = match spec.domain {
        fullmag_quantities::QuantityDomain::MagneticOnly => false,
        fullmag_quantities::QuantityDomain::MechanicalDomain
        | fullmag_quantities::QuantityDomain::FullDomain => true,
    };
    let field_only = snapshot.metadata.as_ref()
        .and_then(|metadata| metadata.get("magnetic_state_present"))
        .and_then(serde_json::Value::as_bool) == Some(false);
    let capabilities = snapshot.capabilities.as_ref().filter(|_| {
        !field_only || domain_allowed_in_field_only
    });
    let mut carriers = carriers;
    if capabilities.is_none() && !field_only {
        if let Some(binding) = prepared_evaluation_binding(snapshot, spec) {
            if carriers.is_empty() {
                carriers = current_field_carriers(
                    spec,
                    &binding.scope_kind,
                    binding.scope_id.as_deref(),
                    &binding.carrier_id,
                    Some(&binding.carrier_fingerprint),
                    None,
                );
            }
            if !carriers.is_empty() {
                return read_only_spatial_capability(
                    snapshot, spec, carriers, scope, PREPARED_FIELD_READ_ONLY,
                );
            }
        }
    }
    if super::field_resolution::current_fem_damping_uses_nodes(snapshot, spec.id.as_str()) {
        for carrier in &mut carriers { carrier.indexing = "node".to_owned(); }
    }
    let requested_damping_carriers = (spec.id.as_str() == "mat_alpha" && !carriers.is_empty())
        .then(|| carriers.clone());
    let mut resolved = match capabilities {
        Some(capabilities) => resolve_quantity_capability(
            capabilities,
            spec,
            ResolvedQuantityCapabilityContext {
                scope,
                precision,
                materialization,
                carriers,
            },
        ),
        None if materialization == QuantityMaterializationCapability::Materialized
            && !carriers.is_empty()
            && domain_allowed_in_field_only
            && field_only =>
        {
            // A validated stored field is a read provider, not a solver provider.
            // No BackendCapabilities or ComputeFields availability is fabricated.
            fullmag_runner::ResolvedQuantityCapability {
                quantity_id: spec.id.as_str().to_string(),
                provider: fullmag_runner::QuantityProviderCapability::Available,
                request: fullmag_runner::QuantityRequestCapability::FieldVector,
                materialization,
                render: match spec.shape {
                    fullmag_quantities::QuantityShape::VectorField
                    | fullmag_quantities::QuantityShape::SpatialScalar
                        if spec.ui_exposed && spec.interactive_preview && spec.supports_preview_3d =>
                    { fullmag_runner::QuantityRenderCapability::Renderable },
                    fullmag_quantities::QuantityShape::TensorField => {
                        fullmag_runner::QuantityRenderCapability::UnsupportedShape
                    },
                    _ => fullmag_runner::QuantityRenderCapability::Unavailable,
                },
                publication: if spec.ui_exposed && spec.interactive_preview {
                    fullmag_runner::QuantityPublicationCapability::Interactive
                } else if spec.supports_export {
                    fullmag_runner::QuantityPublicationCapability::ExportOnly
                } else { fullmag_runner::QuantityPublicationCapability::Hidden },
                scope: scope.to_string(), reason_code: Some("saved_field_read_only".into()),
                lane: "stored_field_read_only".into(), precision: precision.to_string(),
                projections: fullmag_runner::resolve_quantity_projection_capabilities(spec,
                    fullmag_runner::QuantityProviderCapability::Available,
                    fullmag_runner::QuantityRequestCapability::FieldVector, materialization, &carriers),
                carriers,
            }
        },
        None => {
            let mut unavailable = fullmag_runner::ResolvedQuantityCapability {
                quantity_id: spec.id.as_str().to_string(),
                provider: fullmag_runner::QuantityProviderCapability::Unavailable,
                request: fullmag_runner::QuantityRequestCapability::Unavailable,
                materialization: QuantityMaterializationCapability::Unavailable,
                render: fullmag_runner::QuantityRenderCapability::Unavailable,
                publication: if spec.ui_exposed && spec.interactive_preview {
                    fullmag_runner::QuantityPublicationCapability::Interactive
                } else if spec.supports_export {
                    fullmag_runner::QuantityPublicationCapability::ExportOnly
                } else {
                    fullmag_runner::QuantityPublicationCapability::Hidden
                },
                scope: scope.to_string(),
                reason_code: Some("runtime_capabilities_unavailable".to_string()),
                lane: "unresolved".to_string(),
                precision: precision.to_string(),
                carriers: Vec::new(),
                projections: Vec::new(),
            };
            if let Some(prepared_carriers) =
                (!field_only).then(|| prepared_initial_state_m_carriers(snapshot, spec, scope)).flatten()
            {
                unavailable.request = fullmag_runner::QuantityRequestCapability::FieldVector;
                unavailable.materialization = QuantityMaterializationCapability::Materialized;
                unavailable.render = fullmag_runner::QuantityRenderCapability::Renderable;
                unavailable.reason_code = Some("prepared_initial_state".to_string());
                unavailable.carriers = prepared_carriers;
            }
            unavailable
        }
    };
    if !field_only && resolved.provider == fullmag_runner::QuantityProviderCapability::Unavailable {
        if let Some(verified) = prepared_damping_carriers(snapshot, spec, scope) {
            resolved.provider = fullmag_runner::QuantityProviderCapability::Available;
            resolved.request = fullmag_runner::QuantityRequestCapability::FieldVector;
            resolved.materialization = QuantityMaterializationCapability::Materialized;
            resolved.render = fullmag_runner::QuantityRenderCapability::Renderable;
            resolved.reason_code = Some(PREPARED_DAMPING_READ_ONLY.to_owned());
            resolved.lane = PREPARED_DAMPING_READ_ONLY.to_owned();
            resolved.carriers = requested_damping_carriers.unwrap_or(verified);
            resolved.projections = fullmag_runner::resolve_quantity_projection_capabilities(spec,
                resolved.provider, resolved.request, resolved.materialization, &resolved.carriers);
        }
    }
    // When a runtime provider is present (capabilities.is_some()) but the
    // resolved provider is still unavailable, the prepared initial-state field
    // may already be materialized and readable. Expose the prepared carrier
    // while preserving the true resolved lane from capabilities (e.g., fdm/fem)
    // instead of falsifying provenance with "unresolved".
    if !field_only
        && resolved.provider == fullmag_runner::QuantityProviderCapability::Unavailable
        && resolved.reason_code.as_deref() != Some("prepared_initial_state")
    {
        if let Some(prepared_carriers) =
            prepared_initial_state_m_carriers(snapshot, spec, scope)
        {
            resolved.request = fullmag_runner::QuantityRequestCapability::FieldVector;
            resolved.materialization = QuantityMaterializationCapability::Materialized;
            resolved.render = fullmag_runner::QuantityRenderCapability::Renderable;
            resolved.reason_code = Some("prepared_initial_state".to_string());
            resolved.carriers = prepared_carriers;
        }
    }
    resolved
}

/// Keep a prepared initial magnetization readable before a solver provider is
/// selected, while requiring the field to remain the exact current publication
/// bound to the prepared mesh workspace and current observation domain.
fn legacy_prepared_m_binding(
    snapshot: &SessionStateResponse,
    raw: &serde_json::Value,
) -> Option<()> {
    let workspace = snapshot.mesh_workspace.as_ref()?;
    if workspace.get("status").and_then(serde_json::Value::as_str) != Some("completed") {
        return None;
    }
    let preparation_id = workspace
        .get("preparation_id")
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.trim().is_empty())?;
    let plan_fingerprint = workspace
        .get("plan_fingerprint")
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.trim().is_empty())?;
    let source_scene_revision = workspace
        .get("source_scene_revision")
        .and_then(serde_json::Value::as_u64)?;
    if snapshot.scene_document.as_ref()?.revision != source_scene_revision {
        return None;
    }

    let provenance = raw.get("provenance")?;
    if provenance.get("source_kind").and_then(serde_json::Value::as_str)
        != Some("prepared_initial_state")
        || provenance
            .get("preparation_id")
            .and_then(serde_json::Value::as_str)
            != Some(preparation_id)
        || provenance
            .get("plan_fingerprint")
            .and_then(serde_json::Value::as_str)
            != Some(plan_fingerprint)
        || raw
            .get("source_revision")
            .and_then(serde_json::Value::as_u64)
            != Some(source_scene_revision)
        || raw.get("source_step").and_then(serde_json::Value::as_u64) != Some(0)
    {
        return None;
    }

    Some(())
}

fn prepared_initial_state_m_carriers(
    snapshot: &SessionStateResponse,
    spec: &QuantitySpec,
    scope: &str,
) -> Option<Vec<FieldCarrierDescriptor>> {
    if spec.id.as_str() != "m" || scope.trim().is_empty() || scope.trim() == "airbox" {
        return None;
    }

    let raw = snapshot.latest_fields.get("m")?;
    let source_time_seconds = raw.get("source_time_seconds").and_then(serde_json::Value::as_f64)
        .filter(|time| time.is_finite() && *time >= 0.0)?;
    let frame: crate::schemas::common::AcceptedObservationFrameRef =
        serde_json::from_value(raw.get("observation_frame")?.clone()).ok()?;
    if frame.source_step != 0 || frame.source_time_seconds != Some(source_time_seconds)
        || raw.get("source_step").and_then(serde_json::Value::as_u64) != Some(0)
    {
        return None;
    }
    if frame.authored_initial_state.is_some() {
        if !crate::live_authored_initial_state::qualifies_frame(snapshot, &frame) {
            return None;
        }
    } else {
        legacy_prepared_m_binding(snapshot, raw)?;
        if frame != crate::session::accepted_observation_frame_ref(snapshot, 0, Some(source_time_seconds)) {
            return None;
        }
    }

    // A same-identity preview or legacy live field must not stand in for the
    // prepared materialization. Pointer identity ties this check to `latest_fields.m`.
    let Some(ResolvedCurrentFieldSource::Latest(selected)) =
        resolved_current_field_source(snapshot, "m", usize::from(spec.n_comp))
    else {
        return None;
    };
    if !std::ptr::eq(selected, raw) {
        return None;
    }

    let field = resolve_current_spatial_field_metadata(snapshot, "m", usize::from(spec.n_comp))
        .ok()??;
    if field.source_kind != SpatialFieldSourceKind::Materialized {
        return None;
    }
    let value_count = super::field_resolution::json_field_value_count(raw);
    if value_count == 0 || value_count % usize::from(spec.n_comp) != 0 {
        return None;
    }
    let point_count = value_count / usize::from(spec.n_comp);
    field.validate_metadata_contract(point_count).ok()?;

    // The preparation publisher already rejects non-finite vectors. This
    // metadata-only resolution checks the current spatial layout without
    // decoding a large field a second time during catalog/capability reads;
    // the field resource decoder validates values before returning them.
    let layout = raw.get("layout")?;
    let layout_matches = match &field.carrier {
        SpatialFieldCarrier::FdmCells {
            cells,
            multilayer_scope,
            ..
        } => {
            if let Some(multilayer_scope) = multilayer_scope {
                layout == multilayer_scope.artifact_layout
                    && layout
                        .get("backend")
                        .and_then(serde_json::Value::as_str)
                        == Some("fdm_multilayer")
            } else {
                layout
                    .get("backend")
                    .and_then(serde_json::Value::as_str)
                    == Some("fdm")
                    && super::field_resolution::json_field_grid(raw) == Some(*cells)
            }
        }
        SpatialFieldCarrier::FemNodes { topology, .. } => {
            layout
                .get("backend")
                .and_then(serde_json::Value::as_str)
                == Some("fem")
                && layout
                    .get("location")
                    .and_then(serde_json::Value::as_str)
                    == Some("node")
                && layout.get("node_count").and_then(serde_json::Value::as_u64)
                    == u64::try_from(topology.nodes.len()).ok()
                && point_count == topology.nodes.len()
        }
        _ => false,
    };
    if !layout_matches {
        return None;
    }

    Some(
        full_field_publication_carrier_identity(&field)
            .map(|identity| {
                current_field_carriers(
                    spec,
                    &identity.scope_kind,
                    identity.scope_id.as_deref(),
                    &identity.carrier_id,
                    Some(&identity.carrier_fingerprint),
                    None,
                )
            })
            .unwrap_or_default(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::default_current_live_state;
    use crate::types::CurrentLiveSnapshotRequest;
    use fullmag_runner::{BackendCapabilities, ResolvedQuantityProviderRegistry, RuntimeEngineId};

    fn snapshot_with_field_provider(quantity_id: &str) -> SessionStateResponse {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(serde_json::json!({
            "session_id": "quantity-carrier-contract"
        }))
        .expect("minimal live snapshot request should deserialize");
        let mut snapshot = default_current_live_state(&request);
        snapshot.capabilities = Some(BackendCapabilities {
            engine_id: RuntimeEngineId::FdmCpuReference,
            capability_profile_version: "test".to_string(),
            supported_terms: Vec::new(),
            term_scopes: std::collections::BTreeMap::new(),
            feature_capabilities: std::collections::BTreeMap::new(),
            supported_demag_realizations: Vec::new(),
            preview_quantities: vec![quantity_id.to_string()],
            snapshot_quantities: Vec::new(),
            scalar_outputs: Vec::new(),
            resolved_quantity_registry: Some(ResolvedQuantityProviderRegistry::from_resolved_plan(
                "fdm_cpu_reference",
                "double",
                [quantity_id],
                std::iter::empty::<&str>(),
            )),
            approximate_operators: Vec::new(),
            supports_frequency_response: false,
            supports_coupled_magnetoelastic_quasistatic: false,
            supports_coupled_magnetoelastic_elastodynamic: false,
            supports_frequency_domain_elastodynamics: false,
            supports_coupled_eigenmodes: false,
            supports_lossy_fallback_override: false,
        });
        snapshot
    }

    #[test]
    fn gpu_m1_catalog_admits_the_bound_cell_vector_preview() {
        let id = "spin_potential";
        let mut snapshot = snapshot_with_field_provider(id);
        let mut catalog = QuantityCatalogResponse::build();
        annotate_runtime_quantity_state(&mut catalog, &snapshot);
        let descriptor = |catalog: &QuantityCatalogResponse| {
            catalog.quantities.iter().find(|field| field.id == id).unwrap().clone()
        };
        assert!(!descriptor(&catalog).interactive_preview);

        let caps = snapshot.capabilities.as_mut().unwrap();
        caps.engine_id = RuntimeEngineId::FdmCuda;
        caps.resolved_quantity_registry = Some(ResolvedQuantityProviderRegistry::from_resolved_plan(
            caps.engine_id.as_str(), "double", [id], std::iter::empty::<&str>(),
        ));
        annotate_runtime_quantity_state(&mut catalog, &snapshot);
        let live = descriptor(&catalog);
        assert!(live.requestable && live.interactive_preview && live.renderable);
        assert_eq!(live.location, "cell");
        assert_eq!(live.publication_state, "interactive");
        let tensor = catalog.quantities.iter().find(|field| field.id == "spin_current_tensor").unwrap();
        assert!(!tensor.interactive_preview);
    }

    fn entry(id: &str) -> crate::schemas::quantities::QuantityCatalogEntry {
        QuantityCatalogResponse::build()
            .quantities
            .into_iter()
            .find(|entry| entry.id == id)
            .expect("catalog quantity")
    }

    fn snapshot_with_prepared_initial_m() -> SessionStateResponse {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(serde_json::json!({
            "session_id": "prepared-initial-m-contract"
        }))
        .expect("minimal live snapshot request should deserialize");
        let mut snapshot = default_current_live_state(&request);
        snapshot.metadata = Some(serde_json::json!({
            "execution_plan": {
                "backend_plan": {
                    "kind": "fdm",
                    "grid": { "cells": [1, 1, 1] }
                }
            }
        }).into());
        snapshot.mesh_workspace = Some(serde_json::json!({
            "preparation_id": "prep-current",
            "plan_fingerprint": "plan-current",
            "source_scene_revision": 7,
            "status": "completed"
        }).into());
        let mut scene = fullmag_authoring::SceneDocument::default();
        scene.revision = 7;
        snapshot.scene_document = Some(scene);

        let observation_frame = crate::session::accepted_observation_frame_ref(
            &snapshot,
            0,
            Some(0.0),
        );
        let mut latest_fields = crate::types::LatestFields::default();
        latest_fields.insert(
            "m".into(),
            serde_json::json!({
                "values": [[0.0, 0.0, 1.0]],
                "layout": { "backend": "fdm", "grid_cells": [1, 1, 1] },
                "source_step": 0,
                "source_time_seconds": 0.0,
                "source_revision": 7,
                "provenance": {
                    "source_kind": "prepared_initial_state",
                    "preparation_id": "prep-current",
                    "plan_fingerprint": "plan-current"
                },
                "observation_frame": observation_frame.clone()
            }),
        );
        let session_id = snapshot.session.session_id.clone();
        crate::session::apply_current_live_accepted_field_frame(
            &mut snapshot,
            crate::types::CurrentLiveFieldFrameRequest {
                session_id,
                latest_fields: Some(latest_fields),
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: None,
                clear_preview_cache: false,
            },
            observation_frame,
        )
        .expect("prepared initial magnetization should bind to the current frame");
        snapshot
    }

    fn resolve_without_runtime_capabilities(
        snapshot: &SessionStateResponse,
        quantity_id: &str,
        scope: &str,
    ) -> fullmag_runner::ResolvedQuantityCapability {
        let spec = quantity_spec(quantity_id).expect("canonical quantity");
        resolved_quantity_capability_for_snapshot(
            snapshot,
            spec,
            QuantityMaterializationCapability::Unmaterialized,
            Vec::new(),
            scope,
        )
    }

    #[test]
    fn field_only_stored_carrier_is_readable_without_solver_capabilities() {
        let mut snapshot = snapshot_with_field_provider("V_electric");
        snapshot.capabilities = None;
        snapshot.metadata = Some(serde_json::json!({"magnetic_state_present":false}).into());
        for id in ["V_electric", "J_charge"] {
            let spec = quantity_spec(id).unwrap();
            let carriers = current_field_carriers(spec, "object", Some("antenna"), "source-mesh",
                Some("source-fingerprint"), None);
            let resolved = resolved_quantity_capability_for_snapshot(&snapshot, spec,
                QuantityMaterializationCapability::Materialized, carriers, "object");
            assert_eq!(resolved.provider, fullmag_runner::QuantityProviderCapability::Available);
            assert_eq!(resolved.render, fullmag_runner::QuantityRenderCapability::Renderable);
            assert_eq!(resolved.publication, fullmag_runner::QuantityPublicationCapability::Interactive);
            assert_eq!(resolved.reason_code.as_deref(), Some("saved_field_read_only"));
            assert!(snapshot.capabilities.is_none());
            assert!(!spec.cached_preview);
            let unmaterialized = resolved_quantity_capability_for_snapshot(&snapshot, spec,
                QuantityMaterializationCapability::Unmaterialized, vec![], "object");
            assert_eq!(unmaterialized.request, fullmag_runner::QuantityRequestCapability::Unavailable);
        }
        for id in ["m", "H_ex", "mat_ms"] {
            let magnetic = quantity_spec(id).unwrap();
            assert_eq!(magnetic.domain, fullmag_quantities::QuantityDomain::MagneticOnly);
            let carriers = current_field_carriers(magnetic, "object", Some("antenna"), "source-mesh",
                Some("source-fingerprint"), None);
            let resolved = resolved_quantity_capability_for_snapshot(&snapshot, magnetic,
                QuantityMaterializationCapability::Materialized, carriers, "object");
            assert_eq!(resolved.provider, fullmag_runner::QuantityProviderCapability::Unavailable);
            assert_eq!(resolved.request, fullmag_runner::QuantityRequestCapability::Unavailable);
            assert_eq!(resolved.render, fullmag_runner::QuantityRenderCapability::Unavailable);
        }
        let tensor = quantity_spec("spin_current_tensor").unwrap();
        let carriers = current_field_carriers(tensor, "object", Some("antenna"), "source-mesh",
            Some("source-fingerprint"), None);
        let resolved = resolved_quantity_capability_for_snapshot(&snapshot, tensor,
            QuantityMaterializationCapability::Materialized, carriers, "object");
        assert_eq!(resolved.request, fullmag_runner::QuantityRequestCapability::FieldVector);
        assert_eq!(resolved.render, fullmag_runner::QuantityRenderCapability::UnsupportedShape);
        assert_eq!(resolved.publication, fullmag_runner::QuantityPublicationCapability::ExportOnly);
        snapshot.capabilities = snapshot_with_field_provider("H_ex").capabilities;
        let magnetic = quantity_spec("H_ex").unwrap();
        let resolved = resolved_quantity_capability_for_snapshot(&snapshot, magnetic,
            QuantityMaterializationCapability::Materialized, vec![], "object");
        assert_eq!(resolved.provider, fullmag_runner::QuantityProviderCapability::Unavailable);
    }

    #[test]
    fn global_scalar_capability_comes_from_scalar_outputs_only() {
        let total_energy = entry("E_total");
        assert_eq!(total_energy.shape, "global_scalar");
        assert_eq!(total_energy.location, "global");
    }

    #[test]
    fn spatial_capability_never_leaks_from_scalar_outputs() {
        let demag = entry("H_demag");
        assert_eq!(demag.shape, "vector_field");
        assert_ne!(demag.location, "global");
    }

    #[test]
    fn exact_prepared_initial_m_remains_readable_without_solver_capabilities() {
        let snapshot = snapshot_with_prepared_initial_m();
        let spec = quantity_spec("m").expect("magnetization quantity");
        let resolved = resolve_without_runtime_capabilities(&snapshot, "m", spec.domain.as_str());

        assert_eq!(
            resolved.provider,
            fullmag_runner::QuantityProviderCapability::Unavailable
        );
        assert_eq!(
            resolved.request,
            fullmag_runner::QuantityRequestCapability::FieldVector
        );
        assert_eq!(
            resolved.materialization,
            QuantityMaterializationCapability::Materialized
        );
        assert_eq!(
            resolved.render,
            fullmag_runner::QuantityRenderCapability::Renderable
        );
        assert_eq!(resolved.lane, "unresolved");
        assert_eq!(resolved.reason_code.as_deref(), Some("prepared_initial_state"));
    }

    #[test]
    fn running_and_finished_accepted_runs_keep_fields_requestable() {
        // Regression: H_demag/H_eff stayed "(after Run)" during a running
        // Docker run, so the UI never demanded them and only m was captured.
        for status in ["running", "stopping", "completed", "failed", "cancelled"] {
            assert!(!super::accepted_fields_await_run(true, Some(status)), "{status}");
        }
        for status in [None, Some("awaiting_command"), Some("waiting_for_compute")] {
            assert!(super::accepted_fields_await_run(true, status), "{status:?}");
        }
        assert!(!super::accepted_fields_await_run(false, None));
    }

    #[test]
    fn multistage_handoff_after_completed_stage_does_not_revert_fields_to_after_run() {
        // Before Stage 1 completes, waiting_for_compute still awaits a live run.
        assert!(super::accepted_fields_await_run_with_stages(
            true,
            Some("waiting_for_compute"),
            false,
        ));
        // Once Stage 1 (e.g. Relax) has completed, inter-stage waiting_for_compute
        // must keep accepted fields requestable rather than flipping back to (after Run).
        assert!(!super::accepted_fields_await_run_with_stages(
            true,
            Some("waiting_for_compute"),
            true,
        ));
        let mut snapshot = snapshot_with_field_provider("H_demag");
        snapshot.stage_execution = Some(crate::types::StageExecutionState {
            total_stages: 2,
            completed_stage_indexes: vec![0],
            stages: Vec::new(),
            stage_statuses: vec![
                crate::types::StageLifecycleState::Completed,
                crate::types::StageLifecycleState::Pending,
            ],
            active_stage_index: None,
            active_stage_kind: None,
            runtime_state: crate::types::RuntimeLifecycleState::WaitingForCompute,
        });
        assert!(!super::accepted_fields_require_terminal_run(&snapshot));
    }

    #[test]
    fn prepared_initial_m_catalog_is_readable_but_not_materializable() {
        let snapshot = snapshot_with_prepared_initial_m();
        let mut response = QuantityCatalogResponse::build();
        annotate_runtime_quantity_state(&mut response, &snapshot);

        let magnetization = response
            .quantities
            .iter()
            .find(|entry| entry.id == "m")
            .expect("magnetization catalog entry");
        assert_eq!(magnetization.capability_state, "unsupported");
        assert_eq!(magnetization.solver_capability, "unsupported");
        assert!(magnetization.requestable);
        assert!(magnetization.renderable);
        assert!(!magnetization.materializable);
        let resolved = magnetization
            .resolved_capability
            .as_ref()
            .expect("prepared initial magnetization capability");
        assert_eq!(
            resolved.provider,
            crate::schemas::quantities::QuantityProviderCapability::Unavailable
        );
        assert_eq!(resolved.lane, "unresolved");
        assert_eq!(resolved.reason_code.as_deref(), Some("prepared_initial_state"));

        let demag = response
            .quantities
            .iter()
            .find(|entry| entry.id == "H_demag")
            .expect("demagnetizing field catalog entry");
        assert_eq!(demag.capability_state, "unknown");
        assert!(demag.resolved_capability.is_none());
    }

    #[test]
    fn prepared_initial_m_rejects_stale_identity_frame_airbox_and_other_quantities() {
        let mut stale_identity = snapshot_with_prepared_initial_m();
        stale_identity
            .mesh_workspace
            .as_mut()
            .expect("current mesh workspace")["plan_fingerprint"] =
            serde_json::json!("different-plan");
        let spec = quantity_spec("m").expect("magnetization quantity");
        assert_eq!(
            resolve_without_runtime_capabilities(
                &stale_identity,
                "m",
                spec.domain.as_str()
            )
            .request,
            fullmag_runner::QuantityRequestCapability::Unavailable
        );

        let mut missing_identity = snapshot_with_prepared_initial_m();
        missing_identity
            .mesh_workspace
            .as_mut()
            .expect("current mesh workspace")
            .as_object_mut()
            .expect("mesh workspace object")
            .remove("preparation_id");
        assert_eq!(
            resolve_without_runtime_capabilities(
                &missing_identity,
                "m",
                spec.domain.as_str()
            )
            .request,
            fullmag_runner::QuantityRequestCapability::Unavailable
        );

        let mut stale_frame = snapshot_with_prepared_initial_m();
        stale_frame.mesh_revision = stale_frame.mesh_revision.saturating_add(1);
        assert_eq!(
            resolve_without_runtime_capabilities(&stale_frame, "m", spec.domain.as_str())
                .request,
            fullmag_runner::QuantityRequestCapability::Unavailable
        );
        let current = snapshot_with_prepared_initial_m();
        assert_eq!(
            resolve_without_runtime_capabilities(&current, "m", "airbox").request,
            fullmag_runner::QuantityRequestCapability::Unavailable
        );
        let demag = quantity_spec("H_demag").expect("demagnetizing field quantity");
        assert_eq!(
            resolve_without_runtime_capabilities(&current, "H_demag", demag.domain.as_str())
                .request,
            fullmag_runner::QuantityRequestCapability::Unavailable
        );
    }

    #[test]
    fn standalone_without_magnetic_capabilities_resolves_catalog_unavailable() {
        let mut snapshot = snapshot_with_field_provider("m");
        snapshot.capabilities = None;
        snapshot.metadata = Some(serde_json::json!({
            "execution_plan": { "backend_plan": { "kind": "antenna_external_lead_inspection" } }
        }).into());
        let mut response = QuantityCatalogResponse::build();
        annotate_runtime_quantity_state(&mut response, &snapshot);

        for entry in &response.quantities {
            assert_eq!(entry.capability_state, "unsupported", "{}", entry.id);
            assert_eq!(entry.solver_capability, "unsupported", "{}", entry.id);
            assert_eq!(entry.materialization_state, "unsupported", "{}", entry.id);
            assert!(!entry.requestable && !entry.materializable, "{}", entry.id);
            assert!(!entry.renderable, "{}", entry.id);
            let resolved = entry.resolved_capability.as_ref().expect("resolved absence");
            assert_eq!(
                resolved.provider,
                crate::schemas::quantities::QuantityProviderCapability::Unavailable
            );
            assert_eq!(
                resolved.request,
                crate::schemas::quantities::QuantityRequestCapability::Unavailable
            );
            assert!(resolved.carriers.is_empty());
        }
    }

    #[test]
    fn completed_transport_catalog_exposes_saved_tensor_projections_without_solver_capabilities() {
        let directory = tempfile::tempdir().unwrap();
        let quantity = directory.path().join("fields/spin_current_tensor");
        std::fs::create_dir_all(&quantity).unwrap();
        std::fs::write(
            quantity.join("step_000000.json"),
            serde_json::to_vec(&serde_json::json!({
                "observable": "spin_current_tensor",
                "component_count": 9,
                "revision": 1,
                "values": [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0],
            })).unwrap(),
        ).unwrap();
        let mut snapshot = snapshot_with_field_provider("m");
        snapshot.capabilities = None;
        snapshot.metadata = None;
        snapshot.session.artifact_dir = directory.path().display().to_string();

        let mut response = QuantityCatalogResponse::build();
        annotate_runtime_quantity_state(&mut response, &snapshot);

        let tensor = response.quantities.iter().find(|entry| entry.id == "spin_current_tensor").unwrap();
        assert!(tensor.requestable);
        assert!(!tensor.materializable);
        assert_eq!(tensor.materialization_state, "complete");
        let capability = tensor.resolved_capability.as_ref().unwrap();
        assert_eq!(capability.reason_code.as_deref(), Some("saved_transport_read_only"));
        assert!(capability.projections.iter().any(|projection| projection.token == "frobenius"));
        let demag = response.quantities.iter().find(|entry| entry.id == "H_demag").unwrap();
        assert_eq!(demag.capability_state, "unknown");
    }

    #[test]
    fn unresolved_workspace_catalog_stays_unknown_without_capabilities() {
        let mut snapshot = snapshot_with_field_provider("m");
        snapshot.capabilities = None;
        snapshot.metadata = None;
        let mut response = QuantityCatalogResponse::build();
        annotate_runtime_quantity_state(&mut response, &snapshot);
        assert!(response.quantities.iter().all(|entry| entry.capability_state == "unknown"));
    }

    #[test]
    fn legal_unmaterialized_quantity_catalog_entry_has_no_carrier() {
        let snapshot = snapshot_with_field_provider("H_demag");
        let mut response = QuantityCatalogResponse::build();

        annotate_runtime_quantity_state(&mut response, &snapshot);

        let demag = response
            .quantities
            .iter()
            .find(|entry| entry.id == "H_demag")
            .expect("canonical quantity");
        let resolved = demag
            .resolved_capability
            .as_ref()
            .expect("resolved capability");
        assert_eq!(demag.materialization_state, "unmaterialized");
        assert!(resolved.carriers.is_empty());
        assert!(response.quantities.iter().all(|entry| {
            entry.resolved_capability.as_ref().is_none_or(|resolved| {
                resolved
                    .carriers
                    .iter()
                    .all(|carrier| !carrier.carrier_id.starts_with("declared:"))
            })
        }));
    }

    #[test]
    fn completed_vector_status_without_payload_remains_unmaterialized() {
        let mut snapshot = snapshot_with_field_provider("H_demag");
        snapshot.live_state = Some(
            serde_json::from_value(serde_json::json!({
                "status": "running",
                "updated_at_unix_ms": 1,
                "latest_step": {
                    "step": 1,
                    "time": 0.0,
                    "dt": 0.0,
                    "e_ex": 0.0,
                    "e_demag": 0.0,
                    "e_ext": 0.0,
                    "e_total": 0.0,
                    "max_dm_dt": 0.0,
                    "max_h_eff": 0.0,
                    "wall_time_ns": 0,
                    "grid": [1, 1, 1],
                    "field_materialization_states": [{
                        "quantity": "H_demag",
                        "source_step": 1,
                        "request_revision": 4,
                        "state": "complete",
                        "error": null
                    }],
                    "finished": false
                }
            }))
            .expect("complete live state should deserialize"),
        );
        let mut response = QuantityCatalogResponse::build();

        annotate_runtime_quantity_state(&mut response, &snapshot);

        let demag = response
            .quantities
            .iter()
            .find(|entry| entry.id == "H_demag")
            .expect("canonical quantity");
        assert_eq!(demag.materialization_state, "unmaterialized");
        assert_eq!(
            demag.materialization_reason_code.as_deref(),
            Some("field_unmaterialized")
        );
        assert!(demag
            .resolved_capability
            .as_ref()
            .expect("resolved capability")
            .carriers
            .is_empty());
    }
}
