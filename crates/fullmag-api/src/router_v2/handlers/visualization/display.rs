//! Display mutation endpoints.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::State;
use axum::Json;

use crate::error::ApiError;
use crate::schemas::display::DisplayPatch;
use crate::schemas::realtime::{RealtimeResourceChange, RealtimeResourceName};
use crate::schemas::status::{DisplaySelection, DisplayViewMode, FieldComponent};
use crate::schemas::visualization_state::{
    default_planar_visualization_state, AirboxLayerPatch, AirboxLayerState, BasicLayerPatch,
    BasicLayerState, ClipAxis, ClipVisualizationState, DefaultPlanarOperatorState,
    DomainVisualizationState, FdmVisualizationState, FemTopologyMode, FemVisualizationState,
    FerromagnetVisibilityMode, PlanarColorRangeMode, PlanarSourceSelectionState,
    PlanarTargetPresentationOverrideState, PlanarVisualizationPatch, PlanarVisualizationState,
    SamplingProfile, SamplingVisualizationState, SliceAirboxRenderMode, SliceRenderMode,
    SliceVisualizationMode, SliceVisualizationState, SurfaceColorSource,
    SurfaceFieldProjectionMode, TrimAxisVisualizationAxes, TrimAxisVisualizationAxesPatch,
    TrimAxisVisualizationPatch, TrimAxisVisualizationState, TrimVisualizationState,
    VectorColorMode, VectorLayerDomain, VectorLayerPatch, VectorLayerState,
    VectorStyleVisualizationState, VisualizationCameraPatch, VisualizationCameraProjection,
    VisualizationCameraState, VisualizationClientAckEntry, VisualizationClientAckRequest,
    VisualizationClientAckResource, VisualizationDiagnostics, VisualizationLayerPatch,
    VisualizationLayerState, VisualizationOverrideState, VisualizationResolvedTargetSettings,
    VisualizationScopeKind, VisualizationStatePatch, VisualizationStateResource,
    VisualizationTargetDisplayOverride, VisualizationTargetGeometryScope,
    VisualizationTargetRegistryEntry, VisualizationTargetRegistryState,
    VisualizationTargetRenderMode, VisualizationTargetSource, DEFAULT_AIRBOX_VECTOR_BUDGET,
};
use crate::types::{
    AppState, CurrentDisplaySelection, DisplayPresentationState, SessionStateResponse,
};
use fullmag_runner::{DisplayFieldComponent, DisplayViewMode as RunnerDisplayViewMode};

#[utoipa::path(
    get,
    path = "/v2/sessions/current/visualization/display",
    responses(
        (status = 200, description = "Current display selection", body = DisplaySelection),
        (status = 404, description = "No active workspace"),
    ),
    tag = "visualization"
)]
pub async fn get_display(
    State(state): State<Arc<AppState>>,
) -> Result<Json<DisplaySelection>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let _transition = state.current_live_session_transition.lock().await;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    let selection = state.current_display_selection.read().await;
    let presentation = state.current_display_presentation.read().await;
    let response = build_display_selection_response(&selection, &presentation);
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(response))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/visualization/state",
    responses(
        (status = 200, description = "Current visualization state", body = VisualizationStateResource),
        (status = 404, description = "No active workspace"),
    ),
    tag = "visualization"
)]
pub async fn get_visualization_state(
    State(state): State<Arc<AppState>>,
) -> Result<Json<VisualizationStateResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let _transition = state.current_live_session_transition.lock().await;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    let selection = state.current_display_selection.read().await;
    let presentation = state.current_display_presentation.read().await;
    let live_snapshot = state.current_live_state.read().await;
    let response =
        build_visualization_state_response(&selection, &presentation, live_snapshot.as_ref());
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(response))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/visualization/client-acks",
    responses(
        (status = 200, description = "Latest visualization client acknowledgements", body = VisualizationClientAckResource),
    ),
    tag = "visualization"
)]
pub async fn get_visualization_client_acks(
    State(state): State<Arc<AppState>>,
) -> Result<Json<VisualizationClientAckResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let _transition = state.current_live_session_transition.lock().await;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    let entries = state.current_visualization_client_acks.read().await;
    let response = VisualizationClientAckResource {
        revision: state
            .current_visualization_client_ack_revision
            .load(Ordering::Relaxed),
        entries: entries.values().cloned().collect(),
    };
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(response))
}

#[utoipa::path(
    post,
    path = "/v2/sessions/current/visualization/client-acks",
    request_body = VisualizationClientAckRequest,
    responses(
        (status = 200, description = "Visualization client acknowledgement recorded", body = VisualizationClientAckEntry),
        (status = 400, description = "Invalid client acknowledgement"),
    ),
    tag = "visualization"
)]
pub async fn post_visualization_client_ack(
    State(state): State<Arc<AppState>>,
    Json(request): Json<VisualizationClientAckRequest>,
) -> Result<Json<VisualizationClientAckEntry>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let _transition = state.current_live_session_transition.lock().await;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    let entry = build_visualization_client_ack_entry(&request)?;
    {
        let mut entries = state.current_visualization_client_acks.write().await;
        entries.insert(visualization_client_ack_key(&entry), entry.clone());
        while entries.len() > 128 {
            let Some(oldest_key) = entries.keys().next().cloned() else {
                break;
            };
            entries.remove(&oldest_key);
        }
    }
    let ack_revision = state
        .current_visualization_client_ack_revision
        .fetch_add(1, Ordering::Relaxed)
        .saturating_add(1);
    emit_visualization_client_ack_realtime_change(&state, ack_revision).await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(entry))
}

#[utoipa::path(
    put,
    path = "/v2/sessions/current/visualization/display",
    request_body = DisplaySelection,
    responses(
        (status = 200, description = "Display replaced", body = DisplaySelection),
        (status = 404, description = "No active workspace"),
    ),
    tag = "visualization"
)]
pub async fn replace_display(
    State(state): State<Arc<AppState>>,
    Json(replacement): Json<DisplaySelection>,
) -> Result<Json<DisplaySelection>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let _transition = state.current_live_session_transition.lock().await;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    apply_display_replace(&state, replacement).await?;
    let display_revision = synchronize_observation_quantities(&state).await?;
    emit_display_realtime_change(&state, display_revision).await?;
    let selection = state.current_display_selection.read().await;
    let presentation = state.current_display_presentation.read().await;
    let response = build_display_selection_response(&selection, &presentation);
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(response))
}

#[utoipa::path(
    put,
    path = "/v2/sessions/current/visualization/state",
    request_body = VisualizationStateResource,
    responses(
        (status = 200, description = "Visualization state replaced", body = VisualizationStateResource),
        (status = 404, description = "No active workspace"),
    ),
    tag = "visualization"
)]
pub async fn replace_visualization_state(
    State(state): State<Arc<AppState>>,
    Json(replacement): Json<VisualizationStateResource>,
) -> Result<Json<VisualizationStateResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let _transition = state.current_live_session_transition.lock().await;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    validate_camera_state(&replacement.camera)?;
    validate_planar_visualization_state(&replacement.planar)?;
    validate_planar_target_override_identities(&state, &replacement.planar.target_overrides)
        .await?;
    validate_planar_source_selection(&state, &replacement.planar.source).await?;
    validate_planar_object_scope_identities(&state, Some(&replacement.planar.view_scope), Some(&replacement.planar.field_overlays)).await?;
    {
        let live_snapshot = state.current_live_state.read().await;
        let targets = build_visualization_target_registry(
            &replacement.quantity.active_quantity_id,
            &replacement.quantity.colormap,
            &replacement.layers,
            &replacement.vector_style,
            &replacement.overrides,
            live_snapshot.as_ref(),
        );
        for entry in &replacement.overrides {
            if let Some(projection) = entry
                .style
                .as_ref()
                .and_then(|style| style.tensor_projection.as_ref())
                .and_then(|projection| projection.as_ref())
            {
                if !valid_tensor_projection(projection) {
                    return Err(ApiError::bad_request("unsupported tensor_projection"));
                }
                let target = std::iter::once(&targets.airbox)
                    .chain(targets.objects.iter())
                    .chain(targets.parts.iter())
                    .find(|target| target.scope == entry.scope && target.scope_id == entry.scope_id)
                    .ok_or_else(|| {
                        ApiError::bad_request("tensor_projection requires a resolved target")
                    })?;
                validate_tensor_projection_quantity(&target.settings.active_quantity_id)?;
            }
        }
    }
    let display_replacement = visualization_state_to_display_selection(&replacement);
    apply_display_replace(&state, display_replacement).await?;
    {
        let mut presentation = state.current_display_presentation.write().await;
        presentation.visualization_layers = Some(replacement.layers);
        presentation.visualization_domains = Some(replacement.domains);
        presentation.visualization_sampling = Some(replacement.sampling);
        presentation.visualization_fem = Some(replacement.fem);
        presentation.visualization_slice = Some(replacement.slice);
        presentation.visualization_planar = Some(replacement.planar);
        presentation.visualization_trim = Some(replacement.trim.clone());
        presentation.visualization_camera = Some(replacement.camera);
        presentation.visualization_clip = Some(replacement.clip);
        presentation.visualization_vector_style = Some(replacement.vector_style);
        let canonicalized =
            canonicalize_visualization_overrides_with_diagnostics(&replacement.overrides);
        presentation.visualization_overrides = Some(canonicalized.overrides);
        append_visualization_restore_warnings(
            &mut presentation.visualization_restore_warnings,
            &canonicalized.warnings,
        );
    }
    let display_revision = synchronize_observation_quantities(&state).await?;
    emit_display_realtime_change(&state, display_revision).await?;
    let selection = state.current_display_selection.read().await;
    let presentation = state.current_display_presentation.read().await;
    let live_snapshot = state.current_live_state.read().await;
    let response =
        build_visualization_state_response(&selection, &presentation, live_snapshot.as_ref());
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(response))
}

#[utoipa::path(
    patch,
    path = "/v2/sessions/current/visualization/display",
    request_body = DisplayPatch,
    responses(
        (status = 200, description = "Display patched", body = DisplaySelection),
        (status = 404, description = "No active workspace"),
    ),
    tag = "visualization"
)]
pub async fn patch_display(
    State(state): State<Arc<AppState>>,
    Json(update): Json<DisplayPatch>,
) -> Result<Json<DisplaySelection>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let _transition = state.current_live_session_transition.lock().await;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    let response = apply_display_patch(state.clone(), update).await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(response))
}

#[utoipa::path(
    patch,
    path = "/v2/sessions/current/visualization/state",
    request_body = VisualizationStatePatch,
    responses(
        (status = 200, description = "Visualization state patched", body = VisualizationStateResource),
        (status = 404, description = "No active workspace"),
    ),
    tag = "visualization"
)]
pub async fn patch_visualization_state(
    State(state): State<Arc<AppState>>,
    Json(update): Json<VisualizationStatePatch>,
) -> Result<Json<VisualizationStateResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let _transition = state.current_live_session_transition.lock().await;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    validate_visualization_state_patch(&update)?;
    if let Some(planar) = &update.planar {
        validate_planar_object_scope_identities(&state, planar.view_scope.as_ref(), planar.field_overlays.as_deref()).await?;
        if let Some(target_overrides) = &planar.target_overrides {
            validate_planar_target_override_identities(&state, target_overrides).await?;
        }
        if let Some(source) = &planar.source {
            validate_planar_source_selection(&state, source).await?;
        }
    }
    let display_patch = visualization_patch_to_display_patch(&update);
    {
        let mut selection = state.current_display_selection.write().await;
        let mut presentation = state.current_display_presentation.write().await;
        let mut next_selection = selection.clone();
        let mut next_presentation = presentation.clone();
        apply_display_patch_to_state(&mut next_selection, &mut next_presentation, display_patch);
        apply_visualization_presentation_patch(&mut next_presentation, &update)?;
        let live_snapshot = state.current_live_state.read().await;
        let resolved = build_visualization_state_response(
            &next_selection,
            &next_presentation,
            live_snapshot.as_ref(),
        );
        validate_planar_tensor_projection(&resolved.planar)?;
        if let Some(overrides) = &update.overrides {
            for entry in overrides.iter().filter(|entry| {
                entry
                    .style
                    .as_ref()
                    .is_some_and(|style| matches!(style.tensor_projection, Some(Some(_))))
            }) {
                let target = std::iter::once(&resolved.targets.airbox)
                    .chain(resolved.targets.objects.iter())
                    .chain(resolved.targets.parts.iter())
                    .find(|target| target.scope == entry.scope && target.scope_id == entry.scope_id)
                    .ok_or_else(|| {
                        ApiError::bad_request("tensor_projection requires a resolved target")
                    })?;
                validate_tensor_projection_quantity(&target.settings.active_quantity_id)?;
            }
        }
        *selection = next_selection;
        *presentation = next_presentation;
    }
    let display_revision = synchronize_observation_quantities(&state).await?;
    emit_display_realtime_change(&state, display_revision).await?;
    let selection = state.current_display_selection.read().await;
    let presentation = state.current_display_presentation.read().await;
    let live_snapshot = state.current_live_state.read().await;
    let response =
        build_visualization_state_response(&selection, &presentation, live_snapshot.as_ref());
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(response))
}

async fn apply_display_replace(
    state: &Arc<AppState>,
    replacement: DisplaySelection,
) -> Result<(), ApiError> {
    let mut selection = state.current_display_selection.write().await;
    let mut presentation = state.current_display_presentation.write().await;

    selection.selection.quantity = replacement.active_quantity_id;
    selection.selection.view_mode = match replacement.view_mode {
        DisplayViewMode::TwoD => RunnerDisplayViewMode::TwoD,
        DisplayViewMode::ThreeD => RunnerDisplayViewMode::ThreeD,
    };
    selection.selection.field_component = match replacement.field_component {
        FieldComponent::X => DisplayFieldComponent::X,
        FieldComponent::Y => DisplayFieldComponent::Y,
        FieldComponent::Z => DisplayFieldComponent::Z,
        FieldComponent::Magnitude => DisplayFieldComponent::Magnitude,
    };
    selection.selection.auto_scale_enabled = replacement.auto_contrast;
    selection.selection.every_n = replacement.vector_density;
    selection.selection.layer = replacement.slice_layer.max(0) as u32;
    selection.selection.all_layers = replacement.slice_mode == "all";
    selection.selection.max_points = replacement.max_points;
    selection.selection.x_chosen_size = replacement.x_chosen_size;
    selection.selection.y_chosen_size = replacement.y_chosen_size;
    selection.selection.canonicalize();

    presentation.colormap = replacement.colormap;
    presentation.contrast_min = replacement.contrast_min;
    presentation.contrast_max = replacement.contrast_max;
    presentation.vector_glyphs = replacement.vector_glyphs;

    selection.revision = selection.revision.wrapping_add(1);
    Ok(())
}

async fn apply_display_patch(
    state: Arc<AppState>,
    update: DisplayPatch,
) -> Result<DisplaySelection, ApiError> {
    {
        let mut sel = state.current_display_selection.write().await;
        let mut presentation = state.current_display_presentation.write().await;
        apply_display_patch_to_state(&mut sel, &mut presentation, update);
    }
    let display_revision = synchronize_observation_quantities(&state).await?;
    emit_display_realtime_change(&state, display_revision).await?;

    let selection = state.current_display_selection.read().await;
    let presentation = state.current_display_presentation.read().await;
    Ok(build_display_selection_response(&selection, &presentation))
}

fn apply_display_patch_to_state(
    sel: &mut CurrentDisplaySelection,
    presentation: &mut DisplayPresentationState,
    update: DisplayPatch,
) {
    if let Some(q) = update.active_quantity_id {
        sel.selection.quantity = q;
    }
    if let Some(view_mode) = update.view_mode {
        sel.selection.view_mode = match view_mode {
            DisplayViewMode::TwoD => RunnerDisplayViewMode::TwoD,
            DisplayViewMode::ThreeD => RunnerDisplayViewMode::ThreeD,
        };
    }
    if let Some(field_component) = update.field_component {
        sel.selection.field_component = match field_component {
            FieldComponent::X => DisplayFieldComponent::X,
            FieldComponent::Y => DisplayFieldComponent::Y,
            FieldComponent::Z => DisplayFieldComponent::Z,
            FieldComponent::Magnitude => DisplayFieldComponent::Magnitude,
        };
    }
    if let Some(ac) = update.auto_contrast {
        sel.selection.auto_scale_enabled = ac;
    }
    if let Some(vd) = update.vector_density {
        sel.selection.every_n = vd;
    }
    if let Some(sl) = update.slice_layer {
        sel.selection.layer = sl.max(0) as u32;
    }
    if let Some(sm) = update.slice_mode {
        sel.selection.all_layers = sm == "all";
    }
    if let Some(max_points) = update.max_points {
        sel.selection.max_points = max_points;
    }
    if let Some(x_chosen_size) = update.x_chosen_size {
        sel.selection.x_chosen_size = x_chosen_size;
    }
    if let Some(y_chosen_size) = update.y_chosen_size {
        sel.selection.y_chosen_size = y_chosen_size;
    }
    if let Some(colormap) = update.colormap {
        presentation.colormap = colormap;
    }
    if let Some(contrast_min) = update.contrast_min {
        presentation.contrast_min = Some(contrast_min);
    }
    if let Some(contrast_max) = update.contrast_max {
        presentation.contrast_max = Some(contrast_max);
    }
    if let Some(vector_glyphs) = update.vector_glyphs {
        presentation.vector_glyphs = vector_glyphs;
    }
    sel.selection.canonicalize();

    sel.revision = sel.revision.wrapping_add(1);
}

fn validate_visualization_state_patch(update: &VisualizationStatePatch) -> Result<(), ApiError> {
    if matches!(update.vector_density, Some(0)) {
        return Err(ApiError::bad_request(
            "vector_density must be greater than zero",
        ));
    }
    if matches!(update.max_points, Some(0)) {
        return Err(ApiError::bad_request(
            "max_points must be greater than zero",
        ));
    }
    if let Some(sampling) = &update.sampling {
        if matches!(sampling.max_points, Some(0)) {
            return Err(ApiError::bad_request(
                "sampling.max_points must be greater than zero",
            ));
        }
        if matches!(sampling.max_glyphs, Some(0)) {
            return Err(ApiError::bad_request(
                "sampling.max_glyphs must be greater than zero",
            ));
        }
        if matches!(sampling.max_bytes, Some(0)) {
            return Err(ApiError::bad_request(
                "sampling.max_bytes must be greater than zero",
            ));
        }
    }
    if let Some(slice) = &update.slice {
        if matches!(slice.position_percent, Some(value) if !(0.0..=100.0).contains(&value)) {
            return Err(ApiError::bad_request(
                "slice.position_percent must be between 0 and 100",
            ));
        }
        if matches!(slice.thickness_percent, Some(value) if !(0.0..=100.0).contains(&value)) {
            return Err(ApiError::bad_request(
                "slice.thickness_percent must be between 0 and 100",
            ));
        }
    }
    if let Some(planar) = &update.planar {
        validate_planar_visualization_patch(planar)?;
    }
    if let Some(camera) = &update.camera {
        validate_camera_patch(camera)?;
    }
    if let Some(layers) = &update.layers {
        if let Some(airbox_vectors) = layers
            .airbox
            .as_ref()
            .and_then(|airbox| airbox.vectors.as_ref())
        {
            if let Some(domain) = airbox_vectors.domain {
                if domain != VectorLayerDomain::AirboxOnly {
                    return Err(ApiError::bad_request(
                        "layers.airbox.vectors.domain must be airbox_only",
                    ));
                }
            }
        }
    }
    if let Some(style) = &update.vector_style {
        if matches!(style.alpha, Some(value) if !(0.0..=1.0).contains(&value)) {
            return Err(ApiError::bad_request(
                "vector_style.alpha must be between 0 and 1",
            ));
        }
        if matches!(style.length_scale, Some(value) if !(0.1..=5.0).contains(&value)) {
            return Err(ApiError::bad_request(
                "vector_style.length_scale must be between 0.1 and 5",
            ));
        }
        if matches!(style.thickness, Some(value) if value <= 0.0) {
            return Err(ApiError::bad_request(
                "vector_style.thickness must be greater than zero",
            ));
        }
    }
    if let Some(overrides) = &update.overrides {
        for (index, target_override) in overrides.iter().enumerate() {
            if target_override.scope_id.trim().is_empty() {
                return Err(ApiError::bad_request(format!(
                    "overrides[{index}].scope_id must not be empty"
                )));
            }
            if let Some(display) = &target_override.display {
                if matches!(display.opacity, Some(value) if !(0.0..=1.0).contains(&value)) {
                    return Err(ApiError::bad_request(format!(
                        "overrides[{index}].display.opacity must be between 0 and 1"
                    )));
                }
                for (label, layer) in [
                    ("surface", display.surface.as_ref()),
                    ("wireframe", display.wireframe.as_ref()),
                    ("points", display.points.as_ref()),
                ] {
                    if matches!(
                        layer.and_then(|layer| layer.opacity),
                        Some(value) if !(0.0..=1.0).contains(&value)
                    ) {
                        return Err(ApiError::bad_request(format!(
                            "overrides[{index}].display.{label}.opacity must be between 0 and 1"
                        )));
                    }
                }
            }
            if let Some(style) = &target_override.style {
                if let Some(Some(projection)) = &style.tensor_projection {
                    if !valid_tensor_projection(projection) {
                        return Err(ApiError::bad_request("unsupported tensor_projection"));
                    }
                    if let Some(quantity) = &target_override.quantity {
                        validate_tensor_projection_quantity(&quantity.active_quantity_id)?;
                    }
                }
                if matches!(style.vector_alpha, Some(value) if !(0.0..=1.0).contains(&value)) {
                    return Err(ApiError::bad_request(format!(
                        "overrides[{index}].style.vector_alpha must be between 0 and 1"
                    )));
                }
                if matches!(
                    style.vector_length_scale,
                    Some(value) if !(0.1..=5.0).contains(&value)
                ) {
                    return Err(ApiError::bad_request(format!(
                        "overrides[{index}].style.vector_length_scale must be between 0.1 and 5"
                    )));
                }
                if matches!(style.vector_thickness, Some(value) if value <= 0.0) {
                    return Err(ApiError::bad_request(format!(
                        "overrides[{index}].style.vector_thickness must be greater than zero"
                    )));
                }
            }
            if matches!(
                target_override.quantity.as_ref(),
                Some(quantity) if quantity.active_quantity_id.trim().is_empty()
            ) {
                return Err(ApiError::bad_request(format!(
                    "overrides[{index}].quantity.active_quantity_id must not be empty"
                )));
            }
        }
    }
    Ok(())
}

fn valid_tensor_projection(value: &str) -> bool {
    matches!(
        value,
        "c0" | "c1"
            | "c2"
            | "c3"
            | "c4"
            | "c5"
            | "c6"
            | "c7"
            | "c8"
            | "frobenius"
            | "spin_flow_x"
            | "spin_flow_y"
            | "spin_flow_z"
            | "xx"
            | "yy"
            | "zz"
            | "yz"
            | "xz"
            | "xy"
            | "trace"
            | "von_mises"
    )
}

fn validate_tensor_projection_quantity(quantity_id: &str) -> Result<(), ApiError> {
    if fullmag_quantities::quantity_spec(quantity_id)
        .and_then(|spec| spec.tensor_descriptor())
        .is_none_or(|descriptor| {
            !descriptor.supports_flow_major_projections()
                && !descriptor.supports_symmetric_voigt_6_projections()
        })
    {
        return Err(ApiError::bad_request(
            "tensor_projection requires canonical flow-major or SymmetricVoigt6 tensor metadata",
        ));
    }
    Ok(())
}

fn validate_planar_visualization_patch(patch: &PlanarVisualizationPatch) -> Result<(), ApiError> {
    if let Some(default_slice) = &patch.default_slice {
        if !default_slice.position_fraction.is_finite()
            || !(0.0..=1.0).contains(&default_slice.position_fraction)
        {
            return Err(ApiError::bad_request(
                "planar.default_slice.position_fraction must be finite and between 0 and 1",
            ));
        }
        if let DefaultPlanarOperatorState::SlabAverage { thickness_m } = &default_slice.operator {
            if !thickness_m.is_finite() || *thickness_m <= 0.0 {
                return Err(ApiError::bad_request(
                    "planar.default_slice.operator.thickness_m must be finite and greater than zero",
                ));
            }
        }
    }
    if let Some(
        crate::schemas::visualization_state::PlanarViewScopeState::Object { scope_id }
        | crate::schemas::visualization_state::PlanarViewScopeState::MeshPart { scope_id }
        | crate::schemas::visualization_state::PlanarViewScopeState::Layer { scope_id },
    ) = &patch.view_scope
    {
        if scope_id.trim().is_empty() {
            return Err(ApiError::bad_request(
                "planar.view_scope.scope_id must not be empty",
            ));
        }
    }
    if let Some(crate::schemas::visualization_state::PlanarViewScopeState::Region {
        scope_id,
        region_id,
    }) = &patch.view_scope
    {
        if scope_id.trim().is_empty() || region_id.trim().is_empty() {
            return Err(ApiError::bad_request(
                "planar.view_scope region requires non-empty scope_id and region_id",
            ));
        }
    }
    if let Some(source) = &patch.source {
        if let crate::schemas::visualization_state::PlanarSourceSelectionState::Monitor {
            monitor_id,
        } = source
        {
            if monitor_id.trim().is_empty() {
                return Err(ApiError::bad_request(
                    "planar.source.monitor_id must not be empty",
                ));
            }
        }
    }
    if let Some(resolution) = &patch.resolution {
        if !(16..=2048).contains(&resolution.width) || !(16..=2048).contains(&resolution.height) {
            return Err(ApiError::bad_request(
                "planar.resolution width and height must be between 16 and 2048",
            ));
        }
        if resolution.vector_budget > 10_000 {
            return Err(ApiError::bad_request(
                "planar.resolution.vector_budget must not exceed 10000",
            ));
        }
    }
    if let Some(range) = &patch.range {
        match range.mode {
            PlanarColorRangeMode::Manual if !matches!((range.min, range.max), (Some(min), Some(max)) if min.is_finite() && max.is_finite() && min < max) =>
            {
                return Err(ApiError::bad_request(
                    "planar.range manual mode requires finite min < max",
                ));
            }
            PlanarColorRangeMode::Auto | PlanarColorRangeMode::Symmetric
                if range.min.is_some() || range.max.is_some() =>
            {
                return Err(ApiError::bad_request(
                    "planar.range auto and symmetric modes require null limits",
                ));
            }
            _ => {}
        }
    }
    if matches!(patch.raster_opacity, Some(value) if !value.is_finite() || !(0.0..=1.0).contains(&value))
    {
        return Err(ApiError::bad_request(
            "planar.raster_opacity must be finite and between 0 and 1",
        ));
    }
    if matches!(
        patch.wireframe_style.as_ref(),
        Some(style)
            if style.color.trim().is_empty()
                || !style.opacity.is_finite()
                || !(0.0..=1.0).contains(&style.opacity)
    ) {
        return Err(ApiError::bad_request(
            "planar.wireframe_style requires a color and finite opacity between 0 and 1",
        ));
    }
    if let Some(target_overrides) = &patch.target_overrides {
        validate_planar_target_overrides(target_overrides)?;
    }
    if matches!(
        patch.point_style.as_ref(),
        Some(style)
            if style.color.trim().is_empty()
                || !style.opacity.is_finite()
                || !(0.0..=1.0).contains(&style.opacity)
                || !style.size.is_finite()
                || style.size <= 0.0
                || style.size > 64.0
    ) {
        return Err(ApiError::bad_request(
            "planar.point_style requires a color, opacity between 0 and 1, and size in (0, 64]",
        ));
    }
    if matches!(
        patch.vector_style.as_ref(),
        Some(style)
            if style.length_mode.trim().is_empty()
                || style.color_mode.trim().is_empty()
                || style.monochrome_color.trim().is_empty()
                || !style.scale.is_finite()
                || style.scale <= 0.0
                || !style.opacity.is_finite()
                || !(0.0..=1.0).contains(&style.opacity)
                || !style.thickness.is_finite()
                || style.thickness <= 0.0
                || style.thickness > 16.0
    ) {
        return Err(ApiError::bad_request(
            "planar.vector_style requires finite positive scale/thickness, opacity between 0 and 1, and non-empty modes/color",
        ));
    }
    if matches!(
        patch.interaction.as_ref(),
        Some(interaction)
            if !interaction.zoom.is_finite()
                || interaction.zoom <= 0.0
                || !interaction.pan_u_m.is_finite()
                || !interaction.pan_v_m.is_finite()
    ) {
        return Err(ApiError::bad_request(
            "planar interaction must contain finite values and positive zoom",
        ));
    }
    if let Some(overlays) = patch.field_overlays.as_ref() {
        if overlays.len() > crate::schemas::visualization_state::PLANAR_FIELD_LAYERS_MAX {
            return Err(ApiError::bad_request(format!(
                "planar.field_overlays must contain at most {} entries",
                crate::schemas::visualization_state::PLANAR_FIELD_LAYERS_MAX
            )));
        }
        let mut ids = std::collections::HashSet::new();
        for overlay in overlays {
            if overlay.id.trim().is_empty() || !ids.insert(overlay.id.trim()) {
                return Err(ApiError::bad_request("planar.field_overlays requires unique non-empty ids"));
            }
            if overlay.quantity_id.trim().is_empty()
                || fullmag_quantities::quantity_spec(&overlay.quantity_id).is_none()
                || overlay.colormap.trim().is_empty()
            {
                return Err(ApiError::bad_request("planar.field_overlays requires a known quantity and non-empty colormap"));
            }
            let mut overlay_state = default_planar_visualization_state();
            overlay_state.quantity_id = overlay.quantity_id.clone();
            overlay_state.component = overlay.component;
            validate_planar_tensor_projection(&overlay_state)?;
            validate_planar_visualization_patch(&PlanarVisualizationPatch {
                view_scope: Some(overlay.view_scope.clone()),
                range: Some(overlay.range.clone()),
                raster_opacity: Some(overlay.raster_opacity),
                vector_style: Some(overlay.vector_style.clone()),
                ..PlanarVisualizationPatch::default()
            })?;
        }
    }
    if let Some(Some(crop)) = patch.crop.as_ref() {
        validate_planar_crop(crop)?;
    }
    if let Some(multislice) = patch.multislice.as_ref() {
        let count = multislice.position_fractions.len();
        if !(crate::schemas::visualization_state::PLANAR_MULTISLICE_MIN_PANELS
            ..=crate::schemas::visualization_state::PLANAR_MULTISLICE_MAX_PANELS)
            .contains(&count)
            || multislice
                .position_fractions
                .iter()
                .any(|fraction| !fraction.is_finite() || !(0.0..=1.0).contains(fraction))
        {
            return Err(ApiError::bad_request(
                "planar.multislice requires 2 to 4 finite position fractions between 0 and 1",
            ));
        }
    }
    Ok(())
}

fn validate_planar_crop(
    crop: &crate::schemas::visualization_state::PlanarCropState,
) -> Result<(), ApiError> {
    let values = [crop.u_min_m, crop.u_max_m, crop.v_min_m, crop.v_max_m];
    if values.iter().any(|value| !value.is_finite())
        || crop.u_min_m >= crop.u_max_m
        || crop.v_min_m >= crop.v_max_m
    {
        return Err(ApiError::bad_request(
            "invalid_planar_crop: planar.crop requires finite u_min_m < u_max_m and v_min_m < v_max_m",
        ));
    }
    Ok(())
}

fn validate_planar_target_overrides(
    overrides: &[PlanarTargetPresentationOverrideState],
) -> Result<(), ApiError> {
    for (index, target_override) in overrides.iter().enumerate() {
        if planar_target_override_scope_name(target_override.scope).is_none() {
            return Err(ApiError::bad_request(format!(
                "unsupported_planar_target_override_scope: planar.target_overrides[{index}].scope must be airbox, object, or part"
            )));
        }
        if target_override.scope_id.trim().is_empty() {
            return Err(ApiError::bad_request(format!(
                "planar.target_overrides[{index}].scope_id must not be empty"
            )));
        }
        if target_override.wireframe_style.color.trim().is_empty()
            || !target_override.wireframe_style.opacity.is_finite()
            || !(0.0..=1.0).contains(&target_override.wireframe_style.opacity)
        {
            return Err(ApiError::bad_request(format!(
                "planar.target_overrides[{index}].wireframe_style requires a color and finite opacity between 0 and 1"
            )));
        }
        if overrides[..index].iter().any(|previous| {
            previous.scope == target_override.scope && previous.scope_id == target_override.scope_id
        }) {
            return Err(ApiError::bad_request(format!(
                "planar.target_overrides contains duplicate scope and scope_id at index {index}"
            )));
        }
    }
    Ok(())
}

fn planar_target_override_scope_name(scope: VisualizationScopeKind) -> Option<&'static str> {
    match scope {
        VisualizationScopeKind::Airbox => Some("airbox"),
        VisualizationScopeKind::Object => Some("object"),
        VisualizationScopeKind::Part => Some("part"),
        _ => None,
    }
}

fn planar_target_override_exists_in_registry(
    target_override: &PlanarTargetPresentationOverrideState,
    targets: &VisualizationTargetRegistryState,
) -> bool {
    match target_override.scope {
        VisualizationScopeKind::Airbox => targets.airbox.scope_id == target_override.scope_id,
        VisualizationScopeKind::Object => targets
            .objects
            .iter()
            .any(|target| target.scope_id == target_override.scope_id),
        VisualizationScopeKind::Part => targets
            .parts
            .iter()
            .any(|target| target.scope_id == target_override.scope_id),
        _ => false,
    }
}

fn dormant_planar_target_override_reasons(
    overrides: &[PlanarTargetPresentationOverrideState],
    targets: &VisualizationTargetRegistryState,
) -> Vec<String> {
    overrides
        .iter()
        .filter(|target_override| {
            !planar_target_override_exists_in_registry(target_override, targets)
        })
        .filter_map(|target_override| {
            planar_target_override_scope_name(target_override.scope).map(|scope| {
                format!(
                    "planar_target_override_dormant:scope={scope},scope_id={}",
                    target_override.scope_id
                )
            })
        })
        .collect()
}

fn validate_planar_tensor_projection(state: &PlanarVisualizationState) -> Result<(), ApiError> {
    use crate::schemas::visualization_state::PlanarFieldComponent;
    if matches!(
        state.component,
        PlanarFieldComponent::C0
            | PlanarFieldComponent::C1
            | PlanarFieldComponent::C2
            | PlanarFieldComponent::C3
            | PlanarFieldComponent::C4
            | PlanarFieldComponent::C5
            | PlanarFieldComponent::C6
            | PlanarFieldComponent::C7
            | PlanarFieldComponent::C8
            | PlanarFieldComponent::Frobenius
            | PlanarFieldComponent::SpinFlowX
            | PlanarFieldComponent::SpinFlowY
            | PlanarFieldComponent::SpinFlowZ
            | PlanarFieldComponent::Xx
            | PlanarFieldComponent::Yy
            | PlanarFieldComponent::Zz
            | PlanarFieldComponent::Yz
            | PlanarFieldComponent::Xz
            | PlanarFieldComponent::Xy
            | PlanarFieldComponent::Trace
            | PlanarFieldComponent::VonMises
    ) {
        validate_tensor_projection_quantity(&state.quantity_id)?;
    }
    Ok(())
}

fn validate_planar_visualization_state(state: &PlanarVisualizationState) -> Result<(), ApiError> {
    validate_planar_tensor_projection(state)?;
    validate_planar_visualization_patch(&PlanarVisualizationPatch {
        source: Some(state.source.clone()),
        field_overlays: Some(state.field_overlays.clone()),
        view_scope: Some(state.view_scope.clone()),
        default_slice: Some(state.default_slice.clone()),
        range: Some(state.range.clone()),
        raster_opacity: Some(state.raster_opacity),
        wireframe_style: Some(state.wireframe_style.clone()),
        target_overrides: Some(state.target_overrides.clone()),
        point_style: Some(state.point_style.clone()),
        vector_style: Some(state.vector_style.clone()),
        multislice: Some(state.multislice.clone()),
        crop: Some(state.crop.clone()),
        ..PlanarVisualizationPatch::default()
    })
}

async fn validate_planar_object_scope_identities(
    state: &Arc<AppState>,
    view_scope: Option<&crate::schemas::visualization_state::PlanarViewScopeState>,
    overlays: Option<&[crate::schemas::visualization_state::PlanarFieldOverlayState]>,
) -> Result<(), ApiError> {
    use crate::schemas::visualization_state::PlanarViewScopeState;
    let object_ids = view_scope.into_iter()
        .chain(overlays.unwrap_or_default().iter().map(|overlay| &overlay.view_scope))
        .filter_map(|scope| match scope { PlanarViewScopeState::Object { scope_id } => Some(scope_id), _ => None })
        .collect::<Vec<_>>();
    if object_ids.is_empty() { return Ok(()); }
    let targets = {
        let selection = state.current_display_selection.read().await;
        let presentation = state.current_display_presentation.read().await;
        let live_snapshot = state.current_live_state.read().await;
        build_visualization_state_response(&selection, &presentation, live_snapshot.as_ref()).targets
    };
    for object_id in object_ids {
        if !targets.objects.iter().any(|target| target.scope_id == *object_id) {
            return Err(ApiError::bad_request(format!("unknown_planar_object_scope: '{object_id}' is absent from the current target registry")));
        }
    }
    Ok(())
}

async fn validate_planar_target_override_identities(
    state: &Arc<AppState>,
    overrides: &[PlanarTargetPresentationOverrideState],
) -> Result<(), ApiError> {
    if overrides.is_empty() {
        return Ok(());
    }
    let targets = {
        let selection = state.current_display_selection.read().await;
        let presentation = state.current_display_presentation.read().await;
        let live_snapshot = state.current_live_state.read().await;
        build_visualization_state_response(&selection, &presentation, live_snapshot.as_ref())
            .targets
    };

    for (index, target_override) in overrides.iter().enumerate() {
        if !planar_target_override_exists_in_registry(target_override, &targets) {
            let scope = planar_target_override_scope_name(target_override.scope)
                .expect("planar target override scope was validated");
            return Err(ApiError::bad_request(format!(
                "unknown_planar_target_override_identity: planar.target_overrides[{index}] target ({scope}, {}) does not exist in current target registry",
                target_override.scope_id
            )));
        }
    }
    Ok(())
}

async fn validate_planar_source_selection(
    state: &Arc<AppState>,
    source: &PlanarSourceSelectionState,
) -> Result<(), ApiError> {
    let PlanarSourceSelectionState::Monitor { monitor_id } = source else {
        return Ok(());
    };
    let guard = state.current_live_state.read().await;
    // A presentation patch may arrive while a session is being restored and
    // before its scene document is published. In that state the typed choice
    // is persisted and the data-plane resolver will validate it once a scene
    // exists. When a scene is available, stale monitor IDs fail closed here.
    let Some(scene) = guard
        .as_ref()
        .and_then(|snapshot| snapshot.scene_document.as_ref())
    else {
        return Ok(());
    };
    let exists = scene
        .monitors
        .planar
        .iter()
        .any(|monitor| monitor.id == *monitor_id);
    if !exists {
        return Err(ApiError::not_found(format!(
            "planar_source_monitor_not_found: monitor '{monitor_id}' does not exist in the current scene"
        )));
    }
    Ok(())
}

fn apply_planar_visualization_patch(
    state: &mut PlanarVisualizationState,
    patch: &PlanarVisualizationPatch,
) {
    if let Some(visible) = patch.visible {
        state.visible = visible;
    }
    // A crop lives in the u/v axes of one frame: a new source or plane makes
    // it meaningless, so it is cleared unless the same patch supplies one.
    let frame_changed = patch
        .source
        .as_ref()
        .is_some_and(|source| *source != state.source)
        || patch
            .default_slice
            .as_ref()
            .is_some_and(|slice| slice.plane != state.default_slice.plane);
    if let Some(source) = &patch.source {
        state.source = source.clone();
    }
    if let Some(default_slice) = &patch.default_slice {
        state.default_slice = default_slice.clone();
    }
    match &patch.crop {
        Some(crop) => state.crop = crop.clone(),
        None if frame_changed => state.crop = None,
        None => {}
    }
    if let Some(layer_model) = patch.layer_model {
        state.layer_model = layer_model;
    }
    if let Some(view_scope) = &patch.view_scope {
        state.view_scope = view_scope.clone();
    }
    if let Some(quantity_id) = &patch.quantity_id {
        state.quantity_id = quantity_id.clone();
    }
    if let Some(component) = patch.component {
        state.component = component;
    }
    if let Some(colormap) = &patch.colormap {
        state.colormap = colormap.clone();
    }
    if let Some(range) = &patch.range {
        state.range = range.clone();
    }
    if let Some(raster_opacity) = patch.raster_opacity {
        state.raster_opacity = raster_opacity;
    }
    if let Some(viewport_colorbar_visible) = patch.viewport_colorbar_visible {
        state.viewport_colorbar_visible = viewport_colorbar_visible;
    }
    if let Some(display_unit) = &patch.display_unit {
        state.display_unit = display_unit.clone();
    }
    if let Some(resolution) = &patch.resolution {
        state.resolution = resolution.clone();
    }
    if let Some(quality) = patch.quality {
        state.quality = quality;
    }
    if let Some(layers) = &patch.layers {
        state.layers = layers.clone();
    }
    if let Some(wireframe_style) = &patch.wireframe_style {
        state.wireframe_style = wireframe_style.clone();
    }
    if let Some(target_overrides) = &patch.target_overrides {
        state.target_overrides = target_overrides.clone();
    }
    if let Some(point_style) = &patch.point_style {
        state.point_style = point_style.clone();
    }
    if let Some(vector_style) = &patch.vector_style {
        state.vector_style = vector_style.clone();
    }
    if let Some(interaction) = &patch.interaction {
        state.interaction = interaction.clone();
    }
    if let Some(field_overlays) = &patch.field_overlays {
        state.field_overlays = field_overlays.clone();
    }
    if let Some(multislice) = &patch.multislice {
        state.multislice = multislice.clone();
    }
}

fn validate_camera_patch(camera: &VisualizationCameraPatch) -> Result<(), ApiError> {
    if let Some(position) = camera.position {
        validate_camera_vector("camera.position", position)?;
        if matches!(camera.target, Some(target) if position == target) {
            return Err(ApiError::bad_request(
                "camera.position must not equal camera.target",
            ));
        }
    }
    if let Some(target) = camera.target {
        validate_camera_vector("camera.target", target)?;
    }
    if let Some(up) = camera.up {
        validate_camera_vector("camera.up", up)?;
        if vector_length_squared(up) <= f64::EPSILON {
            return Err(ApiError::bad_request("camera.up must not be zero"));
        }
    }
    if matches!(camera.fov_degrees, Some(value) if !value.is_finite() || !(1.0..=179.0).contains(&value))
    {
        return Err(ApiError::bad_request(
            "camera.fov_degrees must be between 1 and 179",
        ));
    }
    if matches!(camera.orthographic_scale, Some(Some(value)) if !value.is_finite() || value <= 0.0) {
        return Err(ApiError::bad_request(
            "camera.orthographic_scale must be greater than zero",
        ));
    }
    Ok(())
}

fn validate_camera_state(camera: &VisualizationCameraState) -> Result<(), ApiError> {
    validate_camera_vector("camera.position", camera.position)?;
    validate_camera_vector("camera.target", camera.target)?;
    validate_camera_vector("camera.up", camera.up)?;
    if camera.position == camera.target {
        return Err(ApiError::bad_request(
            "camera.position must not equal camera.target",
        ));
    }
    if vector_length_squared(camera.up) <= f64::EPSILON {
        return Err(ApiError::bad_request("camera.up must not be zero"));
    }
    if !camera.fov_degrees.is_finite() || !(1.0..=179.0).contains(&camera.fov_degrees) {
        return Err(ApiError::bad_request(
            "camera.fov_degrees must be between 1 and 179",
        ));
    }
    if matches!(camera.orthographic_scale, Some(value) if !value.is_finite() || value <= 0.0) {
        return Err(ApiError::bad_request(
            "camera.orthographic_scale must be greater than zero",
        ));
    }
    Ok(())
}

fn validate_camera_vector(label: &str, vector: [f64; 3]) -> Result<(), ApiError> {
    if vector.iter().all(|value| value.is_finite()) {
        return Ok(());
    }
    Err(ApiError::bad_request(format!(
        "{label} must contain finite values"
    )))
}

fn vector_length_squared(vector: [f64; 3]) -> f64 {
    vector.iter().map(|component| component * component).sum()
}

fn default_visualization_layers(
    _presentation: &DisplayPresentationState,
    vector_density: u32,
) -> VisualizationLayerState {
    VisualizationLayerState {
        bounds: basic_layer(false, 1.0),
        surface: basic_layer(true, 1.0),
        quantity_overlay: basic_layer(false, 1.0),
        wireframe: basic_layer(false, 1.0),
        volume_mesh: basic_layer(false, 1.0),
        points: basic_layer(false, 1.0),
        vectors: VectorLayerState {
            visible: false,
            density: vector_density,
            domain: VectorLayerDomain::Auto,
        },
        primitives: basic_layer(false, 1.0),
        airbox: AirboxLayerState {
            visible: true,
            bounds: basic_layer(false, 1.0),
            surface: basic_layer(false, 0.18),
            wireframe: basic_layer(false, 1.0),
            points: basic_layer(false, 1.0),
            vectors: VectorLayerState {
                visible: false,
                density: DEFAULT_AIRBOX_VECTOR_BUDGET,
                domain: VectorLayerDomain::AirboxOnly,
            },
            opacity: 0.18,
        },
    }
}

fn default_visualization_domains() -> DomainVisualizationState {
    DomainVisualizationState {
        active_scope: VisualizationScopeKind::Full,
        object_id: None,
        part_id: None,
    }
}

fn default_visualization_sampling(max_points: u32) -> SamplingVisualizationState {
    SamplingVisualizationState {
        profile: SamplingProfile::Balanced,
        max_points,
        max_glyphs: max_points,
        max_bytes: None,
        progressive: true,
    }
}

fn default_fem_visualization() -> FemVisualizationState {
    FemVisualizationState {
        topology_mode: FemTopologyMode::Auto,
        volume_edges_budget: 100_000,
    }
}

fn slice_mode_from_selection(selection: &CurrentDisplaySelection) -> SliceVisualizationMode {
    if selection.selection.all_layers {
        SliceVisualizationMode::AllLayers
    } else {
        SliceVisualizationMode::Single
    }
}

fn default_slice_visualization(
    selection: &CurrentDisplaySelection,
    presentation: &DisplayPresentationState,
    layers: &VisualizationLayerState,
) -> SliceVisualizationState {
    let mut slice = default_slice_visualization_for_presentation(presentation, layers);
    slice.quantity_id = selection.selection.quantity.clone();
    slice.component = match selection.selection.field_component {
        DisplayFieldComponent::X => FieldComponent::X,
        DisplayFieldComponent::Y => FieldComponent::Y,
        DisplayFieldComponent::Z => FieldComponent::Z,
        DisplayFieldComponent::Magnitude => FieldComponent::Magnitude,
    };
    slice.mode = slice_mode_from_selection(selection);
    slice.layer_index = Some(selection.selection.layer as i32);
    slice.auto_contrast = selection.selection.auto_scale_enabled;
    slice
}

fn default_slice_visualization_for_presentation(
    presentation: &DisplayPresentationState,
    layers: &VisualizationLayerState,
) -> SliceVisualizationState {
    SliceVisualizationState {
        quantity_id: "m".to_string(),
        component: FieldComponent::Magnitude,
        axis: ClipAxis::Z,
        mode: SliceVisualizationMode::Single,
        layer_index: Some(0),
        position_percent: 50.0,
        thickness_percent: None,
        colormap: presentation.colormap.clone(),
        auto_contrast: true,
        show_primitives: layers.primitives.visible,
        show_mesh: layers.wireframe.visible || layers.volume_mesh.visible || layers.points.visible,
        show_magnetic_texture: true,
        show_airbox: false,
        airbox_render_mode: SliceAirboxRenderMode::Wireframe,
        show_airbox_vectors: false,
        show_quantity: layers.quantity_overlay.visible,
        show_vectors: false,
        render_mode: SliceRenderMode::Heatmap,
        projection_reduction: "mean_occupied".to_string(),
        projection_include_air_as_zero: false,
        projection_samples: 32,
        projection_resolution: 128,
        mesh_quality_metric: crate::schemas::visualization_state::SliceMeshQualityMetric::Skewness,
        mesh_color_scale: crate::schemas::visualization_state::SliceMeshColorScale::Jet,
        mesh_filter_expression: String::new(),
        mesh_shrink_factor: 1.0,
    }
}

fn default_clip_visualization() -> ClipVisualizationState {
    ClipVisualizationState {
        enabled: false,
        axis: ClipAxis::Z,
        position_percent: 50.0,
        flipped: false,
    }
}

fn default_camera_visualization() -> VisualizationCameraState {
    VisualizationCameraState {
        projection: VisualizationCameraProjection::Perspective,
        position: [2e-6, 1.4e-6, 2e-6],
        target: [0.0, 0.0, 0.0],
        up: [0.0, 0.0, 1.0],
        fov_degrees: 45.0,
        orthographic_scale: None,
    }
}

fn default_trim_axis_visualization() -> TrimAxisVisualizationState {
    TrimAxisVisualizationState {
        enabled: false,
        min_percent: 0.0,
        max_percent: 100.0,
    }
}

fn default_trim_visualization() -> TrimVisualizationState {
    TrimVisualizationState {
        enabled: false,
        axes: TrimAxisVisualizationAxes {
            x: default_trim_axis_visualization(),
            y: default_trim_axis_visualization(),
            z: default_trim_axis_visualization(),
        },
    }
}

fn clamp_trim_percent(value: f64) -> f64 {
    value.clamp(0.0, 100.0)
}

fn normalize_trim_axis(axis: &mut TrimAxisVisualizationState) {
    axis.min_percent = clamp_trim_percent(axis.min_percent);
    axis.max_percent = clamp_trim_percent(axis.max_percent);
    if axis.max_percent - axis.min_percent < 1.0 {
        let center = ((axis.min_percent + axis.max_percent) * 0.5).clamp(0.5, 99.5);
        axis.min_percent = (center - 0.5).max(0.0);
        axis.max_percent = (center + 0.5).min(100.0);
    }
}

fn apply_trim_axis_patch(
    axis: &mut TrimAxisVisualizationState,
    patch: &TrimAxisVisualizationPatch,
) {
    if let Some(enabled) = patch.enabled {
        axis.enabled = enabled;
    }
    if let Some(min_percent) = patch.min_percent {
        axis.min_percent = min_percent;
    }
    if let Some(max_percent) = patch.max_percent {
        axis.max_percent = max_percent;
    }
    normalize_trim_axis(axis);
}

fn apply_trim_axes_patch(
    axes: &mut TrimAxisVisualizationAxes,
    patch: &TrimAxisVisualizationAxesPatch,
) {
    if let Some(x) = &patch.x {
        apply_trim_axis_patch(&mut axes.x, x);
    }
    if let Some(y) = &patch.y {
        apply_trim_axis_patch(&mut axes.y, y);
    }
    if let Some(z) = &patch.z {
        apply_trim_axis_patch(&mut axes.z, z);
    }
}

fn first_enabled_trim_axis(
    trim: &TrimVisualizationState,
) -> Option<(ClipAxis, &TrimAxisVisualizationState)> {
    if trim.axes.x.enabled {
        return Some((ClipAxis::X, &trim.axes.x));
    }
    if trim.axes.y.enabled {
        return Some((ClipAxis::Y, &trim.axes.y));
    }
    if trim.axes.z.enabled {
        return Some((ClipAxis::Z, &trim.axes.z));
    }
    None
}

fn compatibility_clip_from_trim(trim: &TrimVisualizationState) -> ClipVisualizationState {
    if !trim.enabled {
        return default_clip_visualization();
    }
    let Some((axis, state)) = first_enabled_trim_axis(trim) else {
        return default_clip_visualization();
    };
    let use_min_plane = state.min_percent > 0.0;
    ClipVisualizationState {
        enabled: true,
        axis,
        position_percent: if use_min_plane {
            state.min_percent
        } else {
            state.max_percent
        },
        flipped: use_min_plane,
    }
}

fn apply_compatibility_clip_to_trim(
    trim: &mut TrimVisualizationState,
    clip: &ClipVisualizationState,
) {
    trim.enabled = clip.enabled;
    trim.axes.x.enabled = false;
    trim.axes.y.enabled = false;
    trim.axes.z.enabled = false;
    if !clip.enabled {
        return;
    }
    let target = match clip.axis {
        ClipAxis::X => &mut trim.axes.x,
        ClipAxis::Y => &mut trim.axes.y,
        ClipAxis::Z => &mut trim.axes.z,
    };
    target.enabled = true;
    if clip.flipped {
        target.min_percent = clip.position_percent;
        target.max_percent = 100.0;
    } else {
        target.min_percent = 0.0;
        target.max_percent = clip.position_percent;
    }
    normalize_trim_axis(target);
}

fn default_vector_style_visualization() -> VectorStyleVisualizationState {
    VectorStyleVisualizationState {
        color_mode: VectorColorMode::Orientation,
        mono_color: "#00c2ff".to_string(),
        alpha: 1.0,
        length_scale: 1.0,
        thickness: 1.0,
        ferromagnet_visibility: FerromagnetVisibilityMode::Hide,
    }
}

fn apply_basic_layer_patch(state: &mut BasicLayerState, patch: &BasicLayerPatch) {
    if let Some(visible) = patch.visible {
        state.visible = visible;
    }
    if let Some(opacity) = patch.opacity {
        state.opacity = opacity;
    }
}

fn apply_vector_layer_patch(state: &mut VectorLayerState, patch: &VectorLayerPatch) {
    if let Some(visible) = patch.visible {
        state.visible = visible;
    }
    if let Some(density) = patch.density {
        state.density = density;
    }
    if let Some(domain) = patch.domain {
        state.domain = domain;
    }
}

fn apply_airbox_layer_patch(state: &mut AirboxLayerState, patch: &AirboxLayerPatch) {
    if let Some(visible) = patch.visible {
        state.visible = visible;
    }
    if let Some(bounds) = &patch.bounds {
        apply_basic_layer_patch(&mut state.bounds, bounds);
    }
    if let Some(surface) = &patch.surface {
        apply_basic_layer_patch(&mut state.surface, surface);
        if let Some(opacity) = surface.opacity {
            state.opacity = opacity;
        }
    }
    if let Some(wireframe) = &patch.wireframe {
        apply_basic_layer_patch(&mut state.wireframe, wireframe);
    }
    if let Some(points) = &patch.points {
        apply_basic_layer_patch(&mut state.points, points);
    }
    if let Some(vectors) = &patch.vectors {
        apply_vector_layer_patch(&mut state.vectors, vectors);
    }
    if let Some(opacity) = patch.opacity {
        state.opacity = opacity;
        if patch
            .surface
            .as_ref()
            .and_then(|surface| surface.opacity)
            .is_none()
        {
            state.surface.opacity = opacity;
        }
    }
}

fn apply_visualization_layer_patch(
    state: &mut VisualizationLayerState,
    patch: &VisualizationLayerPatch,
) {
    if let Some(bounds) = &patch.bounds {
        apply_basic_layer_patch(&mut state.bounds, bounds);
    }
    if let Some(surface) = &patch.surface {
        apply_basic_layer_patch(&mut state.surface, surface);
    }
    if let Some(quantity_overlay) = &patch.quantity_overlay {
        apply_basic_layer_patch(&mut state.quantity_overlay, quantity_overlay);
    }
    if let Some(wireframe) = &patch.wireframe {
        apply_basic_layer_patch(&mut state.wireframe, wireframe);
    }
    if let Some(volume_mesh) = &patch.volume_mesh {
        apply_basic_layer_patch(&mut state.volume_mesh, volume_mesh);
    }
    if let Some(points) = &patch.points {
        apply_basic_layer_patch(&mut state.points, points);
    }
    if let Some(vectors) = &patch.vectors {
        apply_vector_layer_patch(&mut state.vectors, vectors);
    }
    if let Some(primitives) = &patch.primitives {
        apply_basic_layer_patch(&mut state.primitives, primitives);
    }
    if let Some(airbox) = &patch.airbox {
        apply_airbox_layer_patch(&mut state.airbox, airbox);
    }
}

fn apply_visualization_presentation_patch(
    presentation: &mut DisplayPresentationState,
    update: &VisualizationStatePatch,
) -> Result<(), ApiError> {
    if let Some(layers_patch) = &update.layers {
        let mut layers = presentation
            .visualization_layers
            .take()
            .unwrap_or_else(|| default_visualization_layers(presentation, 1));
        apply_visualization_layer_patch(&mut layers, layers_patch);
        presentation.visualization_layers = Some(layers);
    }
    if let Some(domains_patch) = &update.domains {
        let mut domains = presentation
            .visualization_domains
            .take()
            .unwrap_or_else(default_visualization_domains);
        if let Some(active_scope) = domains_patch.active_scope {
            domains.active_scope = active_scope;
        }
        if let Some(object_id) = &domains_patch.object_id {
            domains.object_id = Some(object_id.clone());
        }
        if let Some(part_id) = &domains_patch.part_id {
            domains.part_id = Some(part_id.clone());
        }
        presentation.visualization_domains = Some(domains);
    }
    if let Some(sampling_patch) = &update.sampling {
        let mut sampling = presentation
            .visualization_sampling
            .take()
            .unwrap_or_else(|| default_visualization_sampling(1));
        if let Some(profile) = sampling_patch.profile {
            sampling.profile = profile;
        }
        if let Some(max_points) = sampling_patch.max_points {
            sampling.max_points = max_points;
        }
        if let Some(max_glyphs) = sampling_patch.max_glyphs {
            sampling.max_glyphs = max_glyphs;
        }
        if let Some(max_bytes) = sampling_patch.max_bytes {
            sampling.max_bytes = Some(max_bytes);
        }
        if let Some(progressive) = sampling_patch.progressive {
            sampling.progressive = progressive;
        }
        presentation.visualization_sampling = Some(sampling);
    }
    if let Some(fem_patch) = &update.fem {
        let mut fem = presentation
            .visualization_fem
            .take()
            .unwrap_or_else(default_fem_visualization);
        if let Some(topology_mode) = fem_patch.topology_mode {
            fem.topology_mode = topology_mode;
        }
        if let Some(volume_edges_budget) = fem_patch.volume_edges_budget {
            fem.volume_edges_budget = volume_edges_budget;
        }
        presentation.visualization_fem = Some(fem);
    }
    if let Some(slice_patch) = &update.slice {
        let layers = presentation
            .visualization_layers
            .clone()
            .unwrap_or_else(|| default_visualization_layers(presentation, 1));
        let mut slice = presentation
            .visualization_slice
            .take()
            .unwrap_or_else(|| default_slice_visualization_for_presentation(presentation, &layers));
        if let Some(quantity_id) = &slice_patch.quantity_id {
            slice.quantity_id = quantity_id.clone();
        }
        if let Some(component) = slice_patch.component {
            slice.component = component;
        }
        if let Some(axis) = slice_patch.axis {
            slice.axis = axis;
        }
        if let Some(mode) = slice_patch.mode {
            slice.mode = mode;
        }
        if let Some(layer_index) = slice_patch.layer_index {
            slice.layer_index = Some(layer_index);
        }
        if let Some(position_percent) = slice_patch.position_percent {
            slice.position_percent = position_percent;
        }
        if let Some(thickness_percent) = slice_patch.thickness_percent {
            slice.thickness_percent = Some(thickness_percent);
        }
        if let Some(colormap) = &slice_patch.colormap {
            slice.colormap = colormap.clone();
        }
        if let Some(auto_contrast) = slice_patch.auto_contrast {
            slice.auto_contrast = auto_contrast;
        }
        if let Some(show_primitives) = slice_patch.show_primitives {
            slice.show_primitives = show_primitives;
        }
        if let Some(show_mesh) = slice_patch.show_mesh {
            slice.show_mesh = show_mesh;
        }
        if let Some(show_magnetic_texture) = slice_patch.show_magnetic_texture {
            slice.show_magnetic_texture = show_magnetic_texture;
        }
        if let Some(show_airbox) = slice_patch.show_airbox {
            slice.show_airbox = show_airbox;
        }
        if let Some(airbox_render_mode) = slice_patch.airbox_render_mode {
            slice.airbox_render_mode = airbox_render_mode;
        }
        if let Some(show_airbox_vectors) = slice_patch.show_airbox_vectors {
            slice.show_airbox_vectors = show_airbox_vectors;
        }
        if let Some(show_quantity) = slice_patch.show_quantity {
            slice.show_quantity = show_quantity;
        }
        if let Some(show_vectors) = slice_patch.show_vectors {
            slice.show_vectors = show_vectors;
        }
        if let Some(render_mode) = slice_patch.render_mode {
            slice.render_mode = render_mode;
        }
        if let Some(projection_reduction) = &slice_patch.projection_reduction {
            slice.projection_reduction = projection_reduction.clone();
        }
        if let Some(projection_include_air_as_zero) = slice_patch.projection_include_air_as_zero {
            slice.projection_include_air_as_zero = projection_include_air_as_zero;
        }
        if let Some(projection_samples) = slice_patch.projection_samples {
            slice.projection_samples = projection_samples.clamp(1, 512);
        }
        if let Some(projection_resolution) = slice_patch.projection_resolution {
            slice.projection_resolution = projection_resolution.clamp(1, 512);
        }
        if let Some(mesh_quality_metric) = slice_patch.mesh_quality_metric {
            slice.mesh_quality_metric = mesh_quality_metric;
        }
        if let Some(mesh_color_scale) = slice_patch.mesh_color_scale {
            slice.mesh_color_scale = mesh_color_scale;
        }
        if let Some(mesh_filter_expression) = &slice_patch.mesh_filter_expression {
            slice.mesh_filter_expression = mesh_filter_expression.clone();
        }
        if let Some(mesh_shrink_factor) = slice_patch.mesh_shrink_factor {
            slice.mesh_shrink_factor = mesh_shrink_factor.clamp(0.5, 1.0);
        }
        presentation.visualization_slice = Some(slice);
    }
    if let Some(planar_patch) = &update.planar {
        let mut planar = presentation
            .visualization_planar
            .take()
            .unwrap_or_else(default_planar_visualization_state);
        apply_planar_visualization_patch(&mut planar, planar_patch);
        presentation.visualization_planar = Some(planar);
        project_planar_patch_to_compatibility_slice(presentation, planar_patch);
    }
    if let Some(trim_patch) = &update.trim {
        let mut trim = presentation
            .visualization_trim
            .take()
            .unwrap_or_else(default_trim_visualization);
        if let Some(enabled) = trim_patch.enabled {
            trim.enabled = enabled;
        }
        if let Some(axes_patch) = &trim_patch.axes {
            apply_trim_axes_patch(&mut trim.axes, axes_patch);
        }
        let clip = compatibility_clip_from_trim(&trim);
        presentation.visualization_trim = Some(trim);
        presentation.visualization_clip = Some(clip);
    }
    if let Some(camera_patch) = &update.camera {
        let mut camera = presentation
            .visualization_camera
            .take()
            .unwrap_or_else(default_camera_visualization);
        apply_camera_patch(&mut camera, camera_patch);
        validate_camera_state(&camera)?;
        presentation.visualization_camera = Some(camera);
    }
    if let Some(clip_patch) = &update.clip {
        let trim_updated_directly = update.trim.is_some();
        let mut clip = presentation.visualization_clip.take().unwrap_or_else(|| {
            compatibility_clip_from_trim(
                &presentation
                    .visualization_trim
                    .clone()
                    .unwrap_or_else(default_trim_visualization),
            )
        });
        if let Some(enabled) = clip_patch.enabled {
            clip.enabled = enabled;
        }
        if let Some(axis) = clip_patch.axis {
            clip.axis = axis;
        }
        if let Some(position_percent) = clip_patch.position_percent {
            clip.position_percent = position_percent;
        }
        if let Some(flipped) = clip_patch.flipped {
            clip.flipped = flipped;
        }
        if !trim_updated_directly {
            let mut trim = presentation
                .visualization_trim
                .take()
                .unwrap_or_else(default_trim_visualization);
            apply_compatibility_clip_to_trim(&mut trim, &clip);
            presentation.visualization_trim = Some(trim);
        }
        presentation.visualization_clip = Some(clip);
    }
    if let Some(style_patch) = &update.vector_style {
        let mut style = presentation
            .visualization_vector_style
            .take()
            .unwrap_or_else(default_vector_style_visualization);
        if let Some(color_mode) = style_patch.color_mode {
            style.color_mode = color_mode;
        }
        if let Some(mono_color) = &style_patch.mono_color {
            style.mono_color = mono_color.clone();
        }
        if let Some(alpha) = style_patch.alpha {
            style.alpha = alpha;
        }
        if let Some(length_scale) = style_patch.length_scale {
            style.length_scale = length_scale;
        }
        if let Some(thickness) = style_patch.thickness {
            style.thickness = thickness;
        }
        if let Some(ferromagnet_visibility) = style_patch.ferromagnet_visibility {
            style.ferromagnet_visibility = ferromagnet_visibility;
        }
        presentation.visualization_vector_style = Some(style);
    }
    if let Some(overrides) = &update.overrides {
        let canonicalized = canonicalize_visualization_overrides_with_diagnostics(overrides);
        presentation.visualization_overrides = Some(canonicalized.overrides);
        append_visualization_restore_warnings(
            &mut presentation.visualization_restore_warnings,
            &canonicalized.warnings,
        );
    }
    if let Some(airbox_patch) = update
        .layers
        .as_ref()
        .and_then(|layers| layers.airbox.as_ref())
    {
        sync_airbox_override_with_layer_patch(presentation, airbox_patch);
    }
    Ok(())
}

fn project_planar_patch_to_compatibility_slice(
    presentation: &mut crate::types::DisplayPresentationState,
    patch: &PlanarVisualizationPatch,
) {
    let has_shared_fields = patch.quantity_id.is_some()
        || patch.component.is_some()
        || patch.colormap.is_some()
        || patch.range.is_some()
        || patch.resolution.is_some()
        || patch.layers.is_some();
    if !has_shared_fields {
        return;
    }

    let layers = presentation
        .visualization_layers
        .clone()
        .unwrap_or_else(|| default_visualization_layers(presentation, 1));
    let mut slice = presentation
        .visualization_slice
        .take()
        .unwrap_or_else(|| default_slice_visualization_for_presentation(presentation, &layers));
    if let Some(quantity_id) = &patch.quantity_id {
        slice.quantity_id = quantity_id.clone();
    }
    if let Some(component) = patch.component {
        slice.component = match component {
            crate::schemas::visualization_state::PlanarFieldComponent::X => FieldComponent::X,
            crate::schemas::visualization_state::PlanarFieldComponent::Y => FieldComponent::Y,
            crate::schemas::visualization_state::PlanarFieldComponent::Z => FieldComponent::Z,
            crate::schemas::visualization_state::PlanarFieldComponent::Magnitude
            | crate::schemas::visualization_state::PlanarFieldComponent::U
            | crate::schemas::visualization_state::PlanarFieldComponent::V
            | crate::schemas::visualization_state::PlanarFieldComponent::Normal
            | crate::schemas::visualization_state::PlanarFieldComponent::InPlaneMagnitude
            | crate::schemas::visualization_state::PlanarFieldComponent::Orientation
            | crate::schemas::visualization_state::PlanarFieldComponent::C0
            | crate::schemas::visualization_state::PlanarFieldComponent::C1
            | crate::schemas::visualization_state::PlanarFieldComponent::C2
            | crate::schemas::visualization_state::PlanarFieldComponent::C3
            | crate::schemas::visualization_state::PlanarFieldComponent::C4
            | crate::schemas::visualization_state::PlanarFieldComponent::C5
            | crate::schemas::visualization_state::PlanarFieldComponent::C6
            | crate::schemas::visualization_state::PlanarFieldComponent::C7
            | crate::schemas::visualization_state::PlanarFieldComponent::C8
            | crate::schemas::visualization_state::PlanarFieldComponent::Frobenius
            | crate::schemas::visualization_state::PlanarFieldComponent::SpinFlowX
            | crate::schemas::visualization_state::PlanarFieldComponent::SpinFlowY
            | crate::schemas::visualization_state::PlanarFieldComponent::SpinFlowZ
            | crate::schemas::visualization_state::PlanarFieldComponent::Xx
            | crate::schemas::visualization_state::PlanarFieldComponent::Yy
            | crate::schemas::visualization_state::PlanarFieldComponent::Zz
            | crate::schemas::visualization_state::PlanarFieldComponent::Yz
            | crate::schemas::visualization_state::PlanarFieldComponent::Xz
            | crate::schemas::visualization_state::PlanarFieldComponent::Xy
            | crate::schemas::visualization_state::PlanarFieldComponent::Trace
            | crate::schemas::visualization_state::PlanarFieldComponent::VonMises => {
                FieldComponent::Magnitude
            }
        };
    }
    if let Some(colormap) = &patch.colormap {
        slice.colormap = colormap.clone();
    }
    if let Some(range) = &patch.range {
        slice.auto_contrast = matches!(range.mode, PlanarColorRangeMode::Auto);
    }
    if let Some(resolution) = &patch.resolution {
        slice.projection_resolution = resolution.width.max(resolution.height).clamp(1, 512);
    }
    if let Some(planar_layers) = &patch.layers {
        slice.show_quantity = planar_layers.raster;
        slice.show_mesh = planar_layers.mesh;
        slice.show_vectors = planar_layers.vectors;
    }
    presentation.visualization_slice = Some(slice);
}

fn sync_airbox_override_with_layer_patch(
    presentation: &mut DisplayPresentationState,
    airbox_patch: &AirboxLayerPatch,
) {
    let Some(overrides) = presentation.visualization_overrides.as_mut() else {
        return;
    };

    for override_state in overrides
        .iter_mut()
        .filter(|entry| entry.scope == VisualizationScopeKind::Airbox && entry.scope_id == "airbox")
    {
        if let Some(visible) = airbox_patch.visible {
            override_state.visible = Some(visible);
            override_display(override_state).visible = Some(visible);
        }
        if let Some(bounds) = &airbox_patch.bounds {
            sync_basic_override_layer(&mut override_display(override_state).bounds, bounds);
        }
        if let Some(surface) = &airbox_patch.surface {
            sync_basic_override_layer(&mut override_display(override_state).surface, surface);
        }
        if let Some(wireframe) = &airbox_patch.wireframe {
            sync_basic_override_layer(&mut override_display(override_state).wireframe, wireframe);
        }
        if let Some(points) = &airbox_patch.points {
            sync_basic_override_layer(&mut override_display(override_state).points, points);
        }
        if let Some(vectors) = &airbox_patch.vectors {
            sync_vector_override_layer(&mut override_display(override_state).vectors, vectors);
        }
        if let Some(opacity) = airbox_patch.opacity {
            override_display(override_state).opacity = Some(opacity);
        }
    }
}

fn override_display(
    override_state: &mut VisualizationOverrideState,
) -> &mut VisualizationTargetDisplayOverride {
    override_state
        .display
        .get_or_insert_with(empty_visualization_target_display_override)
}

fn empty_visualization_target_display_override() -> VisualizationTargetDisplayOverride {
    VisualizationTargetDisplayOverride {
        visible: None,
        bounds: None,
        surface: None,
        wireframe: None,
        points: None,
        vectors: None,
        opacity: None,
        geometry_scope: None,
        wireframe_geometry_scope: None,
    }
}

fn sync_basic_override_layer(target: &mut Option<BasicLayerPatch>, patch: &BasicLayerPatch) {
    if patch.visible.is_none() && patch.opacity.is_none() {
        return;
    }
    let target = target.get_or_insert(BasicLayerPatch {
        visible: None,
        opacity: None,
    });
    if let Some(visible) = patch.visible {
        target.visible = Some(visible);
    }
    if let Some(opacity) = patch.opacity {
        target.opacity = Some(opacity);
    }
}

fn sync_vector_override_layer(target: &mut Option<VectorLayerPatch>, patch: &VectorLayerPatch) {
    if patch.visible.is_none() {
        return;
    }
    let target = target.get_or_insert(VectorLayerPatch {
        visible: None,
        density: None,
        domain: None,
    });
    if let Some(visible) = patch.visible {
        target.visible = Some(visible);
    }
}

fn apply_camera_patch(camera: &mut VisualizationCameraState, patch: &VisualizationCameraPatch) {
    if let Some(projection) = patch.projection {
        camera.projection = projection;
    }
    if let Some(position) = patch.position {
        camera.position = position;
    }
    if let Some(target) = patch.target {
        camera.target = target;
    }
    if let Some(up) = patch.up {
        camera.up = up;
    }
    if let Some(fov_degrees) = patch.fov_degrees {
        camera.fov_degrees = fov_degrees;
    }
    if let Some(orthographic_scale) = patch.orthographic_scale {
        camera.orthographic_scale = orthographic_scale;
    }
}

fn visualization_patch_to_display_patch(update: &VisualizationStatePatch) -> DisplayPatch {
    let quantity = update.quantity.as_ref();
    let layers = update.layers.as_ref();
    let sampling = update.sampling.as_ref();
    let fdm = update.fdm.as_ref();
    let slice = update.slice.as_ref();

    let nested_vectors = layers.and_then(|layers| layers.vectors.as_ref());

    DisplayPatch {
        active_quantity_id: update.active_quantity_id.clone().or_else(|| {
            quantity
                .as_ref()
                .and_then(|quantity| quantity.active_quantity_id.clone())
        }),
        view_mode: update.view_mode,
        field_component: update.field_component.or_else(|| {
            quantity
                .as_ref()
                .and_then(|quantity| quantity.field_component)
        }),
        colormap: update.colormap.clone().or_else(|| {
            quantity
                .as_ref()
                .and_then(|quantity| quantity.colormap.clone())
        }),
        auto_contrast: update.auto_contrast.or_else(|| {
            quantity
                .as_ref()
                .and_then(|quantity| quantity.auto_contrast)
        }),
        contrast_min: update
            .contrast_min
            .or_else(|| quantity.as_ref().and_then(|quantity| quantity.contrast_min)),
        contrast_max: update
            .contrast_max
            .or_else(|| quantity.as_ref().and_then(|quantity| quantity.contrast_max)),
        vector_glyphs: update
            .vector_glyphs
            .or_else(|| nested_vectors.and_then(|vectors| vectors.visible)),
        vector_density: update
            .vector_density
            .or_else(|| nested_vectors.and_then(|vectors| vectors.density)),
        slice_mode: update.slice_mode.clone().or_else(|| {
            slice.and_then(|slice| slice.mode).map(|mode| match mode {
                SliceVisualizationMode::AllLayers => "all".to_string(),
                SliceVisualizationMode::Slab => "slab".to_string(),
                SliceVisualizationMode::Single => "single".to_string(),
            })
        }),
        slice_layer: update
            .slice_layer
            .or_else(|| slice.and_then(|slice| slice.layer_index)),
        max_points: update
            .max_points
            .or_else(|| sampling.and_then(|sampling| sampling.max_points)),
        x_chosen_size: update
            .x_chosen_size
            .or_else(|| fdm.and_then(|fdm| fdm.x_chosen_size)),
        y_chosen_size: update
            .y_chosen_size
            .or_else(|| fdm.and_then(|fdm| fdm.y_chosen_size)),
    }
}

async fn emit_display_realtime_change(
    state: &Arc<AppState>,
    display_revision: u64,
) -> Result<(), ApiError> {
    let (session_id, run_id) = current_live_realtime_identity(state).await;
    crate::publish_current_live_realtime_resource_changes(
        state,
        session_id,
        run_id,
        vec![
            RealtimeResourceChange {
                resource: RealtimeResourceName::Display,
                revision: display_revision,
                resource_id: None,
                quantity_ids: Vec::new(),
                broad: false,
                domain_generation_id: None,
                recommended_fetch: Some("/v2/sessions/current/visualization/display".to_string()),
            },
            RealtimeResourceChange {
                resource: RealtimeResourceName::VisualizationState,
                revision: display_revision,
                resource_id: None,
                quantity_ids: Vec::new(),
                broad: false,
                domain_generation_id: None,
                recommended_fetch: Some("/v2/sessions/current/visualization/state".to_string()),
            },
        ],
        false,
        0,
    )
    .await
}

async fn current_live_realtime_identity(state: &Arc<AppState>) -> (String, Option<String>) {
    state
        .current_live_state
        .read()
        .await
        .as_ref()
        .map(|snapshot| {
            (
                snapshot.session.session_id.clone(),
                snapshot.run.as_ref().map(|run| run.run_id.clone()),
            )
        })
        .unwrap_or_else(|| ("current".to_string(), None))
}

async fn emit_visualization_client_ack_realtime_change(
    state: &Arc<AppState>,
    ack_revision: u64,
) -> Result<(), ApiError> {
    let (session_id, run_id) = current_live_realtime_identity(state).await;
    crate::publish_current_live_realtime_resource_changes(
        state,
        session_id,
        run_id,
        vec![RealtimeResourceChange {
            resource: RealtimeResourceName::VisualizationClientAcks,
            revision: ack_revision,
            resource_id: None,
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: None,
            recommended_fetch: Some("/v2/sessions/current/visualization/client-acks".to_string()),
        }],
        false,
        0,
    )
    .await
}

fn build_visualization_client_ack_entry(
    request: &VisualizationClientAckRequest,
) -> Result<VisualizationClientAckEntry, ApiError> {
    let client_id = validated_ack_string("client_id", &request.client_id, 128)?;
    let client_label =
        validated_optional_ack_string("client_label", request.client_label.as_deref(), 128)?;
    let viewport_id =
        validated_optional_ack_string("viewport_id", request.viewport_id.as_deref(), 96)?;
    let effective_render_mode = validated_optional_ack_string(
        "effective_render_mode",
        request.effective_render_mode.as_deref(),
        128,
    )?;
    let error = validated_optional_ack_string("error", request.error.as_deref(), 512)?;

    Ok(VisualizationClientAckEntry {
        client_id,
        client_label,
        viewport_id,
        revision: request.revision,
        status: request.status,
        effective_render_mode,
        error,
        received_at_unix_ms: unix_ms_now(),
    })
}

fn visualization_client_ack_key(entry: &VisualizationClientAckEntry) -> String {
    match entry.viewport_id.as_deref() {
        Some(viewport_id) => format!("{}\u{1f}{viewport_id}", entry.client_id),
        None => entry.client_id.clone(),
    }
}

fn validated_ack_string(
    field: &'static str,
    value: &str,
    max_len: usize,
) -> Result<String, ApiError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(ApiError::bad_request(format!("{field} must not be empty")));
    }
    if trimmed.len() > max_len {
        return Err(ApiError::bad_request(format!(
            "{field} must be at most {max_len} bytes"
        )));
    }
    Ok(trimmed.to_string())
}

fn validated_optional_ack_string(
    field: &'static str,
    value: Option<&str>,
    max_len: usize,
) -> Result<Option<String>, ApiError> {
    value
        .map(|value| validated_ack_string(field, value, max_len))
        .transpose()
}

fn unix_ms_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

fn visualization_state_to_display_selection(
    replacement: &VisualizationStateResource,
) -> DisplaySelection {
    DisplaySelection {
        active_quantity_id: replacement.active_quantity_id.clone(),
        view_mode: replacement.view_mode,
        field_component: replacement.field_component,
        colormap: replacement.colormap.clone(),
        auto_contrast: replacement.auto_contrast,
        contrast_min: replacement.contrast_min,
        contrast_max: replacement.contrast_max,
        vector_glyphs: replacement.vector_glyphs,
        vector_density: replacement.vector_density,
        slice_mode: replacement.slice_mode.clone(),
        slice_layer: replacement.slice_layer,
        max_points: replacement.max_points,
        x_chosen_size: replacement.x_chosen_size,
        y_chosen_size: replacement.y_chosen_size,
    }
}

pub(crate) fn build_display_selection_response(
    selection: &CurrentDisplaySelection,
    presentation: &DisplayPresentationState,
) -> DisplaySelection {
    DisplaySelection {
        active_quantity_id: selection.selection.quantity.clone(),
        view_mode: match selection.selection.view_mode {
            RunnerDisplayViewMode::TwoD => DisplayViewMode::TwoD,
            RunnerDisplayViewMode::ThreeD => DisplayViewMode::ThreeD,
        },
        field_component: match selection.selection.field_component {
            DisplayFieldComponent::X => FieldComponent::X,
            DisplayFieldComponent::Y => FieldComponent::Y,
            DisplayFieldComponent::Z => FieldComponent::Z,
            DisplayFieldComponent::Magnitude => FieldComponent::Magnitude,
        },
        colormap: presentation.colormap.clone(),
        auto_contrast: selection.selection.auto_scale_enabled,
        contrast_min: presentation.contrast_min,
        contrast_max: presentation.contrast_max,
        vector_glyphs: presentation.vector_glyphs,
        vector_density: selection.selection.every_n,
        slice_mode: if selection.selection.all_layers {
            "all".into()
        } else {
            "single".into()
        },
        slice_layer: selection.selection.layer as i32,
        max_points: selection.selection.max_points,
        x_chosen_size: selection.selection.x_chosen_size,
        y_chosen_size: selection.selection.y_chosen_size,
    }
}

fn basic_layer(visible: bool, opacity: f64) -> BasicLayerState {
    BasicLayerState { visible, opacity }
}

/// Apply an authored initial view once, while publishing a new script session.
/// The resulting presentation uses the same typed patch and persistence path
/// as the Inspector; subsequent GETs cannot reset the user's display choices.
pub(crate) fn initialize_scene_airbox_visualization(
    scene: &fullmag_authoring::SceneDocument,
    presentation: &mut DisplayPresentationState,
) -> Result<(), ApiError> {
    use serde_json::json;
    let Some(hint) = scene.study.visualization_hint.as_ref()
        .and_then(|hint| hint.get("airbox")) else { return Ok(()); };
    let hint = hint.as_object().ok_or_else(|| ApiError::unprocessable(
        "study Airbox visualization hint must be an object"))?;
    let mut airbox = json!({});
    if let Some(mode) = hint.get("mode") {
        let (surface, wireframe, vectors) = match mode.as_str() {
            Some("vectors") => (false, false, true),
            Some("surface") => (true, false, false),
            Some("wireframe") => (false, true, false),
            Some("surface+edges") => (true, true, false),
            _ => return Err(ApiError::unprocessable("unknown authored Airbox visualization mode")),
        };
        airbox["surface"] = json!({"visible": surface});
        airbox["wireframe"] = json!({"visible": wireframe});
        airbox["vectors"] = json!({"visible": vectors, "domain": "airbox_only"});
    }
    if let Some(show) = hint.get("show") { airbox["visible"] = show.clone(); }
    for (authored, layer) in [("shaded", "surface"), ("wireframe", "wireframe"),
        ("bounds", "bounds"), ("points", "points")] {
        if let Some(value) = hint.get(authored) {
            if airbox.get(layer).is_none() { airbox[layer] = json!({}); }
            airbox[layer]["visible"] = value.clone();
        }
    }
    if let Some(opacity) = hint.get("opacity") {
        let opacity = opacity.as_f64().filter(|value| value.is_finite()
            && (0.0..=100.0).contains(value)).ok_or_else(||
                ApiError::unprocessable("authored Airbox opacity must be between 0 and 100"))? / 100.0;
        airbox["opacity"] = json!(opacity);
        if airbox.get("surface").is_none() { airbox["surface"] = json!({}); }
        airbox["surface"]["opacity"] = json!(opacity);
    }
    let mut style = json!({});
    for (authored, target) in [("vector_density", "vector_budget"),
        ("vector_length_scale", "vector_length_scale"), ("vector_thickness", "vector_thickness"),
        ("vector_alpha", "vector_alpha"), ("vector_color_mode", "vector_color_mode")] {
        if let Some(value) = hint.get(authored) { style[target] = value.clone(); }
    }
    if let Some(density) = hint.get("vector_density") {
        if airbox.get("vectors").is_none() { airbox["vectors"] = json!({}); }
        airbox["vectors"]["density"] = density.clone();
        airbox["vectors"]["domain"] = json!("airbox_only");
    }
    let mut target = json!({"scope": "airbox", "scope_id": "airbox", "style": style});
    if let Some(quantity) = hint.get("active_quantity_id") {
        target["quantity"] = json!({"active_quantity_id": quantity});
    }
    if let Some(scope) = hint.get("geometry_scope") {
        target["display"] = json!({"geometry_scope": scope});
    }
    let mut overrides = presentation.visualization_overrides.clone().unwrap_or_default();
    overrides.retain(|entry| !is_airbox_identity_id(&entry.scope_id));
    overrides.push(serde_json::from_value(target).map_err(|error|
        ApiError::unprocessable(format!("invalid authored Airbox target settings: {error}")))?);
    let patch: VisualizationStatePatch = serde_json::from_value(json!({
        "layers": {"airbox": airbox}, "overrides": overrides,
    })).map_err(|error| ApiError::unprocessable(format!("invalid authored Airbox display: {error}")))?;
    validate_visualization_state_patch(&patch)?;
    let mut next = presentation.clone();
    apply_visualization_presentation_patch(&mut next, &patch)?;
    *presentation = next;
    Ok(())
}

pub(crate) fn build_visualization_state_response(
    selection: &CurrentDisplaySelection,
    presentation: &DisplayPresentationState,
    live_snapshot: Option<&SessionStateResponse>,
) -> VisualizationStateResource {
    let quantity = QuantityProjection {
        active_quantity_id: selection.selection.quantity.clone(),
        field_component: match selection.selection.field_component {
            DisplayFieldComponent::X => FieldComponent::X,
            DisplayFieldComponent::Y => FieldComponent::Y,
            DisplayFieldComponent::Z => FieldComponent::Z,
            DisplayFieldComponent::Magnitude => FieldComponent::Magnitude,
        },
        colormap: presentation.colormap.clone(),
        auto_contrast: selection.selection.auto_scale_enabled,
        contrast_min: presentation.contrast_min,
        contrast_max: presentation.contrast_max,
    };
    let vector_density = selection.selection.every_n.max(1);
    let max_points = selection.selection.max_points.max(1);
    let mut layers = presentation
        .visualization_layers
        .clone()
        .unwrap_or_else(|| default_visualization_layers(presentation, vector_density));
    layers.vectors.visible = presentation.vector_glyphs;
    layers.vectors.density = vector_density;
    let mut sampling = presentation
        .visualization_sampling
        .clone()
        .unwrap_or_else(|| default_visualization_sampling(max_points));
    sampling.max_points = max_points;
    let domains = presentation
        .visualization_domains
        .clone()
        .unwrap_or_else(default_visualization_domains);
    let fem = presentation
        .visualization_fem
        .clone()
        .unwrap_or_else(default_fem_visualization);
    let slice = presentation
        .visualization_slice
        .clone()
        .unwrap_or_else(|| default_slice_visualization(selection, presentation, &layers));
    let planar = presentation
        .visualization_planar
        .clone()
        .unwrap_or_else(default_planar_visualization_state);
    let trim = presentation
        .visualization_trim
        .clone()
        .unwrap_or_else(default_trim_visualization);
    let camera = presentation
        .visualization_camera
        .clone()
        .unwrap_or_else(default_camera_visualization);
    let clip = presentation
        .visualization_clip
        .clone()
        .unwrap_or_else(|| compatibility_clip_from_trim(&trim));
    let vector_style = presentation
        .visualization_vector_style
        .clone()
        .unwrap_or_else(default_vector_style_visualization);
    let canonicalized_overrides = canonicalize_visualization_overrides_with_diagnostics(
        presentation
            .visualization_overrides
            .as_deref()
            .unwrap_or_default(),
    );
    let overrides = canonicalized_overrides.overrides;
    let mut restore_warnings = presentation.visualization_restore_warnings.clone();
    append_visualization_restore_warnings(&mut restore_warnings, &canonicalized_overrides.warnings);
    let targets = build_visualization_target_registry(
        &quantity.active_quantity_id,
        &quantity.colormap,
        &layers,
        &vector_style,
        &overrides,
        live_snapshot,
    );
    let degraded_reasons =
        dormant_planar_target_override_reasons(&planar.target_overrides, &targets);

    VisualizationStateResource {
        revision: selection.revision,
        schema_version: 10,
        quantity: crate::schemas::visualization_state::QuantityVisualizationState {
            active_quantity_id: quantity.active_quantity_id.clone(),
            field_component: quantity.field_component,
            colormap: quantity.colormap.clone(),
            auto_contrast: quantity.auto_contrast,
            contrast_min: quantity.contrast_min,
            contrast_max: quantity.contrast_max,
        },
        layers,
        domains,
        sampling,
        fdm: FdmVisualizationState {
            x_chosen_size: selection.selection.x_chosen_size,
            y_chosen_size: selection.selection.y_chosen_size,
        },
        fem,
        slice,
        planar,
        trim,
        camera,
        clip,
        vector_style,
        overrides,
        targets,
        diagnostics: VisualizationDiagnostics {
            warnings: restore_warnings,
            degraded_reasons,
        },
        active_quantity_id: quantity.active_quantity_id,
        view_mode: match selection.selection.view_mode {
            RunnerDisplayViewMode::TwoD => DisplayViewMode::TwoD,
            RunnerDisplayViewMode::ThreeD => DisplayViewMode::ThreeD,
        },
        field_component: quantity.field_component,
        colormap: quantity.colormap,
        auto_contrast: quantity.auto_contrast,
        contrast_min: quantity.contrast_min,
        contrast_max: quantity.contrast_max,
        vector_glyphs: presentation.vector_glyphs,
        vector_density,
        slice_mode: if selection.selection.all_layers {
            "all".into()
        } else {
            "single".into()
        },
        slice_layer: selection.selection.layer as i32,
        max_points,
        x_chosen_size: selection.selection.x_chosen_size,
        y_chosen_size: selection.selection.y_chosen_size,
    }
}

/// Reconcile the internal observation demand with the canonical visualization
/// projection. The demand is deliberately kept on `DisplaySelectionState` so
/// the existing display-sync/control-plane handoff carries it without a new
/// endpoint or a physics command. Callers are mutation paths; GET remains
/// side-effect free and legacy empty-demand payloads retain their fallback.
async fn synchronize_observation_quantities(state: &Arc<AppState>) -> Result<u64, ApiError> {
    let mut selection = state.current_display_selection.write().await;
    let presentation = state.current_display_presentation.read().await;
    let live_snapshot = state.current_live_state.read().await;
    let visualization =
        build_visualization_state_response(&selection, &presentation, live_snapshot.as_ref());
    let observation_quantities = observation_quantities_for_visualization_state(&visualization);
    // Every caller has already advanced the display revision for the
    // mutation that led here. Reconcile the derived demand under that same
    // revision so one API mutation emits one observable revision.
    set_observation_quantities(&mut selection, observation_quantities);
    Ok(selection.revision)
}

fn set_observation_quantities(
    selection: &mut CurrentDisplaySelection,
    observation_quantities: Vec<String>,
) -> bool {
    if selection.observation_quantities == observation_quantities {
        return false;
    }
    selection.observation_quantities = observation_quantities;
    true
}

#[cfg(test)]
fn apply_observation_quantities(
    selection: &mut CurrentDisplaySelection,
    observation_quantities: Vec<String>,
) -> bool {
    if !set_observation_quantities(selection, observation_quantities) {
        return false;
    }
    selection.revision = selection.revision.wrapping_add(1);
    true
}

fn observation_quantities_for_visualization_state(
    visualization: &VisualizationStateResource,
) -> Vec<String> {
    // Retain the global active quantity as a compatibility baseline even when
    // its target is hidden or solid-only. Legacy display-sync consumers only
    // know this selection and must continue to observe it when no demand list
    // is present; target-specific demands below remain visibility-gated.
    let mut candidates = vec![visualization.quantity.active_quantity_id.clone()];
    for target in std::iter::once(&visualization.targets.airbox)
        .chain(visualization.targets.objects.iter())
        .chain(visualization.targets.parts.iter())
    {
        if target_requests_spatial_observation(&target.settings) {
            candidates.push(target.settings.active_quantity_id.clone());
        }
    }
    // The planar field map samples full-domain fields of its own quantity, which
    // may differ from the 3D selection. Without this demand the runtime never
    // materializes it and the 2D view stays stale or unavailable.
    if planar_requests_spatial_observation(&visualization.planar) {
        candidates.push(visualization.planar.quantity_id.clone());
    }
    if visualization.planar.visible {
        for overlay in &visualization.planar.field_overlays {
            if overlay.visible
                && (overlay.raster_visible
                    || overlay.vectors_visible
                    || overlay.points_visible
                    || overlay.contours_visible
                    || overlay.streamlines_visible)
            {
                candidates.push(overlay.quantity_id.clone());
            }
        }
    }

    let mut canonical = CurrentDisplaySelection::default();
    canonical.observation_quantities = candidates;
    canonical.canonicalize_observation_quantities();
    canonical.observation_quantities
}

fn target_requests_spatial_observation(settings: &VisualizationResolvedTargetSettings) -> bool {
    settings.visible
        && ((settings.surface_visible
            && !matches!(settings.surface_color_source, SurfaceColorSource::Solid))
            || (settings.vectors_visible && settings.vector_budget > 0))
}

fn planar_requests_spatial_observation(planar: &PlanarVisualizationState) -> bool {
    planar.visible
        && !planar.quantity_id.trim().is_empty()
        && (planar.layers.raster
            || planar.layers.contours
            || planar.layers.vectors
            || planar.layers.streamlines)
}

const MAX_VISUALIZATION_RESTORE_WARNINGS: usize = 16;
const AIRBOX_OVERRIDE_ORDERING_WARNING: &str = "visualization_override_migration_ambiguous_airbox_ordering: persisted Airbox aliases lack per-entry revision/timestamp evidence; canonical identity was retained when unambiguous and conflicting legacy entries were dropped";

#[derive(Debug, Clone)]
pub(crate) struct CanonicalizedVisualizationOverrides {
    pub(crate) overrides: Vec<VisualizationOverrideState>,
    pub(crate) warnings: Vec<String>,
}

pub(crate) fn append_visualization_restore_warnings(
    warnings: &mut Vec<String>,
    additions: &[String],
) {
    for warning in additions {
        if warnings.iter().any(|existing| existing == warning) {
            continue;
        }
        if warnings.len() >= MAX_VISUALIZATION_RESTORE_WARNINGS {
            break;
        }
        warnings.push(warning.clone());
    }
    bound_visualization_restore_warnings(warnings);
}

pub(crate) fn bound_visualization_restore_warnings(warnings: &mut Vec<String>) {
    warnings.truncate(MAX_VISUALIZATION_RESTORE_WARNINGS);
}

pub(crate) fn canonicalize_visualization_overrides_with_diagnostics(
    overrides: &[VisualizationOverrideState],
) -> CanonicalizedVisualizationOverrides {
    let airbox_entries = overrides
        .iter()
        .filter(|entry| {
            matches!(
                entry.scope,
                VisualizationScopeKind::Airbox
                    | VisualizationScopeKind::Object
                    | VisualizationScopeKind::Part
            ) && is_airbox_identity_id(&entry.scope_id)
        })
        .collect::<Vec<_>>();
    let canonical_entries = airbox_entries
        .iter()
        .filter(|entry| entry.scope == VisualizationScopeKind::Airbox && entry.scope_id == "airbox")
        .collect::<Vec<_>>();

    let mut warnings = Vec::new();
    let canonical = if canonical_entries.len() == 1 {
        if airbox_entries.len() > 1 {
            warnings.push(AIRBOX_OVERRIDE_ORDERING_WARNING.to_string());
        }
        Some((**canonical_entries[0]).clone())
    } else if canonical_entries.len() > 1 {
        if canonical_entries
            .windows(2)
            .all(|entries| **entries[0] == **entries[1])
        {
            if airbox_entries.len() > canonical_entries.len() {
                warnings.push(AIRBOX_OVERRIDE_ORDERING_WARNING.to_string());
            }
            Some((**canonical_entries[0]).clone())
        } else {
            warnings.push(AIRBOX_OVERRIDE_ORDERING_WARNING.to_string());
            None
        }
    } else if airbox_entries.len() == 1 {
        Some(normalize_airbox_override(airbox_entries[0]))
    } else if airbox_entries.is_empty() {
        None
    } else {
        // Multiple legacy aliases have no per-entry revision/timestamp in the
        // persisted contract. Never choose by array order or guessed priority.
        warnings.push(AIRBOX_OVERRIDE_ORDERING_WARNING.to_string());
        None
    };

    let mut normalized = overrides
        .iter()
        .filter(|entry| {
            !matches!(
                entry.scope,
                VisualizationScopeKind::Airbox
                    | VisualizationScopeKind::Object
                    | VisualizationScopeKind::Part
            ) || !is_airbox_identity_id(&entry.scope_id)
        })
        .cloned()
        .collect::<Vec<_>>();
    if let Some(canonical) = canonical {
        normalized.push(canonical);
    }
    bound_visualization_restore_warnings(&mut warnings);
    CanonicalizedVisualizationOverrides {
        overrides: normalized,
        warnings,
    }
}

fn normalize_airbox_override(entry: &VisualizationOverrideState) -> VisualizationOverrideState {
    let mut normalized = entry.clone();
    normalized.scope = VisualizationScopeKind::Airbox;
    normalized.scope_id = "airbox".to_string();
    normalized
}

fn build_visualization_target_registry(
    active_quantity_id: &str,
    scalar_color_palette: &str,
    layers: &VisualizationLayerState,
    vector_style: &VectorStyleVisualizationState,
    overrides: &[VisualizationOverrideState],
    live_snapshot: Option<&SessionStateResponse>,
) -> VisualizationTargetRegistryState {
    let scene_objects = live_snapshot
        .and_then(|snapshot| snapshot.scene_document.as_ref())
        .map(|scene| scene.objects.as_slice())
        .unwrap_or_default();
    VisualizationTargetRegistryState {
        airbox: visualization_target_registry_entry(
            VisualizationScopeKind::Airbox,
            "airbox",
            "Airbox",
            VisualizationTargetSource::Airbox,
            airbox_target_settings(scalar_color_palette, layers, vector_style),
            overrides,
        ),
        objects: if scene_objects.is_empty() {
            Vec::new()
        } else {
            scene_objects
                .iter()
                .filter(|object| !is_airbox_scene_object(object))
                .map(|object| {
                    visualization_target_registry_entry(
                        VisualizationScopeKind::Object,
                        &object.id,
                        &object.name,
                        VisualizationTargetSource::SceneObject,
                        object_target_settings(
                            active_quantity_id,
                            scalar_color_palette,
                            layers,
                            vector_style,
                        ),
                        overrides,
                    )
                })
                .collect()
        },
        parts: live_snapshot
            .and_then(|snapshot| snapshot.fem_mesh.as_ref())
            .map(|mesh| {
                mesh.mesh_parts
                    .iter()
                    .filter(|part| {
                        !is_airbox_mesh_part(part)
                            && mesh_part_requires_visualization_fallback(part, scene_objects)
                    })
                    .map(|part| {
                        visualization_target_registry_entry(
                            VisualizationScopeKind::Part,
                            &part.id,
                            &part.label,
                            VisualizationTargetSource::MeshPart,
                            object_target_settings(
                                active_quantity_id,
                                scalar_color_palette,
                                layers,
                                vector_style,
                            ),
                            overrides,
                        )
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

fn is_airbox_scene_object(object: &fullmag_authoring::SceneObject) -> bool {
    is_airbox_identity_id(&object.id) || is_airbox_role(&object.role)
}

fn is_airbox_mesh_part(part: &fullmag_runner::FemMeshPartPayload) -> bool {
    is_airbox_identity_id(&part.id) || is_airbox_role(&part.role)
}

fn is_airbox_role(role: &str) -> bool {
    matches!(role.trim().to_ascii_lowercase().as_str(), "air" | "airbox")
}

fn is_airbox_identity_id(id: &str) -> bool {
    let mut normalized = id.trim().to_ascii_lowercase();
    while normalized.starts_with("part:") || normalized.starts_with("object:") {
        normalized = normalized
            .split_once(':')
            .map(|(_, value)| value.to_string())
            .unwrap_or_default();
    }
    matches!(
        normalized.as_str(),
        "airbox" | "__air__" | "__airbox__" | "fdm-universe-outside-support"
    )
}

fn mesh_part_requires_visualization_fallback(
    part: &fullmag_runner::FemMeshPartPayload,
    scene_objects: &[fullmag_authoring::SceneObject],
) -> bool {
    if part.object_id.as_deref().is_some_and(|object_id| {
        scene_objects
            .iter()
            .any(|object| visualization_object_ids_match(&object.id, object_id))
    }) {
        return false;
    }
    !part.geometry_id.as_deref().is_some_and(|geometry_id| {
        scene_objects
            .iter()
            .any(|object| visualization_object_ids_match(&object.id, geometry_id))
    })
}

fn visualization_object_ids_match(left: &str, right: &str) -> bool {
    fn normalize(value: &str) -> &str {
        let value = value.strip_prefix("object:").unwrap_or(value);
        value.strip_suffix("_geom").unwrap_or(value)
    }

    normalize(left) == normalize(right)
}

fn visualization_target_registry_entry(
    scope: VisualizationScopeKind,
    scope_id: &str,
    label: &str,
    source: VisualizationTargetSource,
    settings: VisualizationResolvedTargetSettings,
    overrides: &[VisualizationOverrideState],
) -> VisualizationTargetRegistryEntry {
    let override_state = overrides
        .iter()
        .find(|entry| entry.scope == scope && entry.scope_id == scope_id)
        .cloned();
    let settings = override_state
        .as_ref()
        .map(|entry| apply_visualization_target_override(settings.clone(), entry))
        .unwrap_or(settings);

    VisualizationTargetRegistryEntry {
        scope,
        scope_id: scope_id.to_string(),
        label: label.to_string(),
        source,
        settings,
        override_state,
    }
}

fn object_target_settings(
    active_quantity_id: &str,
    scalar_color_palette: &str,
    layers: &VisualizationLayerState,
    vector_style: &VectorStyleVisualizationState,
) -> VisualizationResolvedTargetSettings {
    let mut settings = VisualizationResolvedTargetSettings {
        active_quantity_id: active_quantity_id.to_string(),
        visible: true,
        bounds_visible: layers.bounds.visible,
        bounds_opacity: layers.bounds.opacity,
        geometry_scope: VisualizationTargetGeometryScope::Full,
        wireframe_geometry_scope: Some(VisualizationTargetGeometryScope::Surface),
        opacity: layers.surface.opacity,
        point_color: "var(--fm-border-strong)".to_string(),
        point_opacity: layers.points.opacity,
        points_visible: layers.points.visible,
        render_mode: VisualizationTargetRenderMode::Surface,
        scalar_color_palette: scalar_color_palette.to_string(),
        surface_color_source: surface_color_source_for_quantity(
            active_quantity_id,
            vector_style.color_mode,
        ),
        surface_mono_color: vector_style.mono_color.clone(),
        surface_opacity: layers.surface.opacity,
        surface_projection_mode: SurfaceFieldProjectionMode::RawNodal,
        tensor_projection: None,
        surface_visible: layers.surface.visible,
        viewport_colorbar_visible: false,
        vector_alpha: vector_style.alpha,
        vector_budget: layers.vectors.density,
        vector_color_mode: vector_style.color_mode,
        vector_length_scale: vector_style.length_scale,
        vector_mono_color: vector_style.mono_color.clone(),
        vector_thickness: vector_style.thickness,
        vectors_visible: layers.vectors.visible,
        wireframe_color: "var(--fm-border-strong)".to_string(),
        wireframe_opacity: layers.wireframe.opacity,
        wireframe_visible: layers.wireframe.visible,
    };
    settings.render_mode = visualization_target_render_mode(&settings);
    settings
}

fn airbox_target_settings(
    scalar_color_palette: &str,
    layers: &VisualizationLayerState,
    vector_style: &VectorStyleVisualizationState,
) -> VisualizationResolvedTargetSettings {
    let mut settings = VisualizationResolvedTargetSettings {
        active_quantity_id: "H_demag".to_string(),
        visible: layers.airbox.visible,
        bounds_visible: layers.airbox.bounds.visible,
        bounds_opacity: layers.airbox.bounds.opacity,
        geometry_scope: VisualizationTargetGeometryScope::Full,
        wireframe_geometry_scope: None,
        opacity: layers.airbox.surface.opacity,
        point_color: "var(--fm-info)".to_string(),
        point_opacity: layers.airbox.points.opacity,
        points_visible: layers.airbox.points.visible,
        render_mode: VisualizationTargetRenderMode::Wireframe,
        scalar_color_palette: scalar_color_palette.to_string(),
        surface_color_source: SurfaceColorSource::Solid,
        surface_mono_color: "var(--fm-airbox-fill)".to_string(),
        surface_opacity: layers.airbox.surface.opacity,
        surface_projection_mode: SurfaceFieldProjectionMode::RawNodal,
        tensor_projection: None,
        surface_visible: layers.airbox.surface.visible,
        viewport_colorbar_visible: false,
        vector_alpha: 1.0,
        vector_budget: layers.airbox.vectors.density,
        vector_color_mode: VectorColorMode::Orientation,
        vector_length_scale: vector_style.length_scale,
        vector_mono_color: "var(--fm-accent)".to_string(),
        vector_thickness: 1.0,
        vectors_visible: layers.airbox.vectors.visible,
        wireframe_color: "var(--fm-airbox-wire)".to_string(),
        wireframe_opacity: layers.airbox.wireframe.opacity,
        wireframe_visible: layers.airbox.wireframe.visible,
    };
    settings.render_mode = visualization_target_render_mode(&settings);
    settings
}

fn apply_visualization_target_override(
    mut settings: VisualizationResolvedTargetSettings,
    override_state: &VisualizationOverrideState,
) -> VisualizationResolvedTargetSettings {
    if let Some(visible) = override_state.visible {
        settings.visible = visible;
    }
    if let Some(display) = &override_state.display {
        if let Some(visible) = display.visible {
            settings.visible = visible;
        }
        if let Some(bounds) = &display.bounds {
            if let Some(visible) = bounds.visible {
                settings.bounds_visible = visible;
            }
            if let Some(opacity) = bounds.opacity {
                settings.bounds_opacity = opacity;
            }
        }
        let nested_surface_opacity = display.surface.as_ref().and_then(|surface| surface.opacity);
        if let Some(surface) = &display.surface {
            if let Some(visible) = surface.visible {
                settings.surface_visible = visible;
            }
            if let Some(opacity) = surface.opacity {
                settings.opacity = opacity;
                settings.surface_opacity = opacity;
            }
        }
        if let Some(wireframe) = &display.wireframe {
            if let Some(visible) = wireframe.visible {
                settings.wireframe_visible = visible;
            }
            if let Some(opacity) = wireframe.opacity {
                settings.wireframe_opacity = opacity;
            }
        }
        if let Some(points) = &display.points {
            if let Some(visible) = points.visible {
                settings.points_visible = visible;
            }
            if let Some(opacity) = points.opacity {
                settings.point_opacity = opacity;
            }
        }
        if let Some(vectors) = &display.vectors {
            if let Some(visible) = vectors.visible {
                settings.vectors_visible = visible;
            }
        }
        if nested_surface_opacity.is_none() {
            if let Some(opacity) = display.opacity {
                settings.surface_opacity = opacity;
                settings.opacity = opacity;
            }
        }
        if let Some(geometry_scope) = display.geometry_scope {
            settings.geometry_scope = geometry_scope;
        }
        if let Some(wireframe_geometry_scope) = display.wireframe_geometry_scope {
            settings.wireframe_geometry_scope = Some(wireframe_geometry_scope);
        }
    }
    if let Some(style) = &override_state.style {
        if let Some(scalar_color_palette) = &style.scalar_color_palette {
            settings.scalar_color_palette = scalar_color_palette.clone();
        }
        if let Some(surface_color_source) = style.surface_color_source {
            settings.surface_color_source = surface_color_source;
        }
        if let Some(surface_projection_mode) = style.surface_projection_mode {
            settings.surface_projection_mode = surface_projection_mode;
        }
        if let Some(surface_mono_color) = &style.surface_mono_color {
            settings.surface_mono_color = surface_mono_color.clone();
        }
        if let Some(point_color) = &style.point_color {
            settings.point_color = point_color.clone();
        }
        if let Some(viewport_colorbar_visible) = style.viewport_colorbar_visible {
            settings.viewport_colorbar_visible = viewport_colorbar_visible;
        }
        if let Some(vector_color_mode) = style.vector_color_mode {
            settings.vector_color_mode = vector_color_mode;
        }
        if let Some(vector_mono_color) = &style.vector_mono_color {
            settings.vector_mono_color = vector_mono_color.clone();
        }
        if let Some(vector_alpha) = style.vector_alpha {
            settings.vector_alpha = vector_alpha;
        }
        if let Some(vector_budget) = style.vector_budget {
            settings.vector_budget = vector_budget;
        }
        if let Some(vector_length_scale) = style.vector_length_scale {
            settings.vector_length_scale = vector_length_scale;
        }
        if let Some(vector_thickness) = style.vector_thickness {
            settings.vector_thickness = vector_thickness;
        }
        if let Some(wireframe_color) = &style.wireframe_color {
            settings.wireframe_color = wireframe_color.clone();
        }
    }
    if let Some(quantity) = &override_state.quantity {
        settings.active_quantity_id = quantity.active_quantity_id.clone();
    }
    if let Some(projection) = override_state
        .style
        .as_ref()
        .and_then(|style| style.tensor_projection.as_ref())
    {
        settings.tensor_projection = projection.clone();
    }
    if fullmag_quantities::quantity_spec(&settings.active_quantity_id)
        .and_then(|spec| spec.tensor_descriptor())
        .is_none()
    {
        settings.tensor_projection = None;
    }
    settings.render_mode = visualization_target_render_mode(&settings);
    settings
}

fn visualization_target_render_mode(
    settings: &VisualizationResolvedTargetSettings,
) -> VisualizationTargetRenderMode {
    if settings.points_visible {
        return VisualizationTargetRenderMode::Points;
    }
    if settings.surface_visible && settings.wireframe_visible {
        return VisualizationTargetRenderMode::SurfaceEdges;
    }
    if settings.surface_visible {
        return VisualizationTargetRenderMode::Surface;
    }
    if settings.wireframe_visible {
        return VisualizationTargetRenderMode::Wireframe;
    }
    VisualizationTargetRenderMode::Off
}

fn surface_color_source_from_vector_color_mode(color_mode: VectorColorMode) -> SurfaceColorSource {
    match color_mode {
        VectorColorMode::Orientation => SurfaceColorSource::Orientation,
        VectorColorMode::X => SurfaceColorSource::ComponentX,
        VectorColorMode::Y => SurfaceColorSource::ComponentY,
        VectorColorMode::Z => SurfaceColorSource::ComponentZ,
        VectorColorMode::Magnitude => SurfaceColorSource::Magnitude,
        VectorColorMode::Monochrome => SurfaceColorSource::Solid,
    }
}

fn surface_color_source_for_quantity(
    active_quantity_id: &str,
    vector_color_mode: VectorColorMode,
) -> SurfaceColorSource {
    if fullmag_quantities::quantity_spec(active_quantity_id)
        .is_some_and(|spec| spec.shape == fullmag_quantities::QuantityShape::SpatialScalar)
    {
        SurfaceColorSource::Colormap
    } else {
        surface_color_source_from_vector_color_mode(vector_color_mode)
    }
}

struct QuantityProjection {
    active_quantity_id: String,
    field_component: FieldComponent,
    colormap: String,
    auto_contrast: bool,
    contrast_min: Option<f64>,
    contrast_max: Option<f64>,
}

#[cfg(test)]
mod camera_patch_tests {
    use super::*;

    #[test]
    fn scale_patch_distinguishes_absent_clear_and_set() {
        for (payload, expected) in [
            (serde_json::json!({}), Some(2.0)),
            (serde_json::json!({"orthographic_scale": null}), None),
            (serde_json::json!({"orthographic_scale": 4.0}), Some(4.0)),
        ] {
            let patch: VisualizationCameraPatch =
                serde_json::from_value(payload.clone()).unwrap();
            assert_eq!(serde_json::to_value(&patch).unwrap(), payload);
            assert!(validate_camera_patch(&patch).is_ok());
            let mut camera = default_camera_visualization();
            camera.orthographic_scale = Some(2.0);
            let mut expected_camera = camera.clone();
            expected_camera.orthographic_scale = expected;
            apply_camera_patch(&mut camera, &patch);
            assert_eq!(camera, expected_camera);
            assert!(validate_camera_state(&camera).is_ok());
        }
    }

    #[test]
    fn scale_patch_still_rejects_nonpositive_and_nonfinite_values() {
        let mut patch: VisualizationCameraPatch =
            serde_json::from_value(serde_json::json!({})).unwrap();
        for value in [0.0, -1.0, f64::INFINITY, f64::NAN] {
            patch.orthographic_scale = Some(Some(value));
            assert!(validate_camera_patch(&patch).is_err());
        }
    }
}

#[cfg(test)]
mod visualization_override_migration_tests {
    use super::*;

    #[test]
    fn object_render_mode_preserves_wireframe_when_surface_is_toggled() {
        let mut layers = default_visualization_layers(&DisplayPresentationState::default(), 32);
        let style = default_vector_style_visualization();
        layers.wireframe.visible = true;
        for (surface_visible, expected) in [
            (true, VisualizationTargetRenderMode::SurfaceEdges),
            (false, VisualizationTargetRenderMode::Wireframe),
        ] {
            layers.surface.visible = surface_visible;
            let target = object_target_settings("m", "viridis", &layers, &style);
            assert_eq!(target.render_mode, expected);
            assert!(target.wireframe_visible);
        }
    }

    #[test]
    fn scalar_quantities_use_colormap_while_vector_quantities_keep_vector_mode() {
        assert_eq!(
            surface_color_source_for_quantity("frozen_spins", VectorColorMode::Orientation),
            SurfaceColorSource::Colormap
        );
        assert_eq!(
            surface_color_source_for_quantity("m", VectorColorMode::Orientation),
            SurfaceColorSource::Orientation
        );
    }

    #[test]
    fn observation_demand_unions_visible_targets_and_excludes_hidden_solid_only_targets() {
        let selection = CurrentDisplaySelection::default();
        let presentation = DisplayPresentationState::default();
        let mut visualization = build_visualization_state_response(&selection, &presentation, None);
        let base_settings = object_target_settings(
            "m",
            &visualization.quantity.colormap,
            &visualization.layers,
            &visualization.vector_style,
        );

        let mut visible_override = base_settings.clone();
        visible_override.active_quantity_id = "frozen_spins".to_string();

        let mut hidden = base_settings.clone();
        hidden.active_quantity_id = "H_eff".to_string();
        hidden.visible = false;

        let mut solid_only = base_settings;
        solid_only.active_quantity_id = "H_demag".to_string();
        solid_only.surface_color_source = SurfaceColorSource::Solid;
        solid_only.vectors_visible = false;

        visualization.targets.objects = vec![
            VisualizationTargetRegistryEntry {
                scope: VisualizationScopeKind::Object,
                scope_id: "object-visible".to_string(),
                label: "Visible".to_string(),
                source: VisualizationTargetSource::SceneObject,
                settings: visible_override,
                override_state: None,
            },
            VisualizationTargetRegistryEntry {
                scope: VisualizationScopeKind::Object,
                scope_id: "object-hidden".to_string(),
                label: "Hidden".to_string(),
                source: VisualizationTargetSource::SceneObject,
                settings: hidden,
                override_state: None,
            },
            VisualizationTargetRegistryEntry {
                scope: VisualizationScopeKind::Object,
                scope_id: "object-solid".to_string(),
                label: "Solid".to_string(),
                source: VisualizationTargetSource::SceneObject,
                settings: solid_only,
                override_state: None,
            },
        ];

        assert_eq!(
            observation_quantities_for_visualization_state(&visualization),
            vec!["m".to_string(), "frozen_spins".to_string()]
        );
    }

    #[test]
    fn observation_demand_includes_visible_planar_quantity_only() {
        let selection = CurrentDisplaySelection::default();
        let presentation = DisplayPresentationState::default();
        let mut visualization = build_visualization_state_response(&selection, &presentation, None);
        visualization.planar.quantity_id = "H_demag".to_string();
        assert_eq!(
            observation_quantities_for_visualization_state(&visualization),
            vec!["m".to_string(), "H_demag".to_string()]
        );

        visualization.planar.visible = false;
        assert_eq!(
            observation_quantities_for_visualization_state(&visualization),
            vec!["m".to_string()]
        );

        visualization.planar.visible = true;
        visualization.planar.layers.raster = false;
        visualization.planar.layers.contours = false;
        visualization.planar.layers.vectors = false;
        assert_eq!(
            observation_quantities_for_visualization_state(&visualization),
            vec!["m".to_string()]
        );
    }

    #[test]
    fn observation_demand_change_advances_display_revision_once() {
        let mut selection = CurrentDisplaySelection::default();
        let initial_revision = selection.revision;

        assert!(apply_observation_quantities(
            &mut selection,
            vec!["m".to_string()]
        ));
        assert_eq!(
            selection.revision,
            initial_revision.wrapping_add(1),
            "a changed demand must be delivered under a new display revision"
        );
        assert!(!apply_observation_quantities(
            &mut selection,
            vec!["m".to_string()]
        ));
        assert_eq!(selection.revision, initial_revision.wrapping_add(1));
    }

    fn airbox_override(
        scope: VisualizationScopeKind,
        scope_id: &str,
        visible: bool,
    ) -> VisualizationOverrideState {
        VisualizationOverrideState {
            scope,
            scope_id: scope_id.to_string(),
            visible: Some(visible),
            display: None,
            style: None,
            quantity: None,
        }
    }

    #[test]
    fn canonical_and_legacy_airbox_conflict_retains_canonical_identity_with_warning() {
        let canonical = airbox_override(VisualizationScopeKind::Airbox, "airbox", true);
        let legacy = airbox_override(VisualizationScopeKind::Object, "object:__air__", false);

        let result = canonicalize_visualization_overrides_with_diagnostics(&[canonical, legacy]);

        assert_eq!(result.overrides.len(), 1);
        assert_eq!(result.overrides[0].scope, VisualizationScopeKind::Airbox);
        assert_eq!(result.overrides[0].scope_id, "airbox");
        assert_eq!(result.overrides[0].visible, Some(true));
        assert_eq!(result.warnings.len(), 1);
    }

    #[test]
    fn reversing_legacy_airbox_aliases_does_not_change_the_migration_result() {
        let canonical = airbox_override(VisualizationScopeKind::Airbox, "airbox", true);
        let legacy = airbox_override(VisualizationScopeKind::Object, "object:__airbox__", false);

        let normalized = canonicalize_visualization_overrides_with_diagnostics(&[
            canonical.clone(),
            legacy.clone(),
        ]);
        let reversed = canonicalize_visualization_overrides_with_diagnostics(&[legacy, canonical]);

        assert_eq!(normalized.overrides, reversed.overrides);
        assert_eq!(normalized.warnings, reversed.warnings);
        assert_eq!(normalized.overrides.len(), 1);
        assert_eq!(normalized.overrides[0].scope_id, "airbox");
    }

    #[test]
    fn conflicting_legacy_airbox_aliases_are_dropped_without_ordering_evidence() {
        let first = airbox_override(VisualizationScopeKind::Part, "part:__air__", true);
        let second = airbox_override(VisualizationScopeKind::Part, "part:__airbox__", false);

        let result = canonicalize_visualization_overrides_with_diagnostics(&[first, second]);

        assert!(result.overrides.is_empty());
        assert_eq!(result.warnings.len(), 1);
    }

    #[test]
    fn restore_warnings_are_deduplicated_and_bounded() {
        let additions = (0..(MAX_VISUALIZATION_RESTORE_WARNINGS + 4))
            .map(|index| format!("warning-{index}"))
            .collect::<Vec<_>>();
        let mut warnings = vec!["warning-0".to_string()];

        append_visualization_restore_warnings(&mut warnings, &additions);

        assert_eq!(warnings.len(), MAX_VISUALIZATION_RESTORE_WARNINGS);
        assert_eq!(
            warnings
                .iter()
                .filter(|warning| warning.as_str() == "warning-0")
                .count(),
            1
        );
    }
}

#[cfg(test)]
#[path = "display_field_overlay_tests.rs"]
mod field_overlay_tests;
