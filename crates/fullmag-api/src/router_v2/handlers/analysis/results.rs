//! Run-scoped, backend-neutral result dataset resources.
//!
//! This module is an adapter over immutable, product-specific artifacts.  It
//! deliberately keeps large arrays in their native data plane and exposes
//! only bounded identity, coordinates, summaries, and resource links.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

use axum::{
    extract::{Path as AxumPath, Query, State},
    Json,
};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use utoipa::{IntoParams, ToSchema};

use crate::artifacts::{sanitize_artifact_relative_path, try_resolve_artifact_path};
use crate::error::ApiError;
use crate::router_v2::handlers::analysis::frequency_domain::{
    decode_frequency_domain_artifact_payload, FrequencyDomainFieldSweepArtifactPayload,
    FrequencyDomainFieldSweepModePayload, FrequencyDomainFieldSweepTopologyPayload,
    FrequencyDomainJsonArtifactPayload, FrequencyDomainResponsePointPayload,
    FrequencyDomainResponseSweepArtifactPayload, FrequencyDomainSpectrumArtifactPayload,
    FrequencyDomainSpectrumModePayload, FrequencyDomainSpectrumV3ArtifactPayload,
    FrequencyDomainSpectrumV3ModePayload,
};
use crate::router_v2::handlers::analysis::spin_wave_response::{
    dynamic_structure_factor_axis_indices, DynamicStructureFactorResource, SpinWaveGammaResource,
    MAX_DYNAMIC_STRUCTURE_FACTOR_CELLS,
};
use crate::schemas::hysteresis::HysteresisPointSchema;
use crate::types::{AppState, StageExecutionRecord, StageLifecycleState};

pub const ANALYSIS_RESULT_INDEX_SCHEMA_VERSION: &str = "fullmag.analysis.result_dataset_index.v1";
const DEFAULT_PAGE_LIMIT: usize = 100;
const MAX_PAGE_LIMIT: usize = 500;
const MAX_INLINE_AXIS_VALUES: usize = 256;
// Transitional JSON/CSV adapters have a raw-byte budget. Large datasets belong on
// the bounded binary data plane; this is not a bound on serde's parsed heap.
pub(crate) const MAX_RESULT_ARTIFACT_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AnalysisResultProductKind {
    ModalEigen,
    DrivenResponse,
    TimeDomainSpectrum,
    DynamicStructureFactor,
    HysteresisLoop,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AnalysisResultItemKind {
    EigenMode,
    DrivenFrequencyPoint,
    SpectralFeature,
    DsfPoint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AnalysisResultSpectrumOutputScope {
    PerSample,
    Global,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultSourceArtifactRef {
    pub artifact: String,
    pub revision: String,
    pub relation: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultAxisProjection {
    pub projection_id: String,
    pub label: String,
    pub unit: String,
    pub operation: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultAxisValueResource {
    pub token: String,
    pub scalar_si: Option<f64>,
    pub vector3_si: Option<[f64; 3]>,
    pub category: Option<String>,
    pub entity_ref: Option<String>,
    pub label: Option<String>,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultAxisResource {
    pub axis_id: String,
    pub role: String,
    pub value_kind: String,
    pub semantic_id: String,
    pub label: String,
    pub symbol: Option<String>,
    pub unit_si: Option<String>,
    pub preferred_display_units: Vec<String>,
    pub ordering: String,
    pub cardinality: u64,
    pub values_resource_key: Option<String>,
    pub inline_values: Option<Vec<AnalysisResultAxisValueResource>>,
    pub projections: Vec<AnalysisResultAxisProjection>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultCoordinateResource {
    pub axis_id: String,
    pub token: String,
    pub scalar_si: Option<f64>,
    pub vector3_si: Option<[f64; 3]>,
    pub category: Option<String>,
    pub entity_ref: Option<String>,
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultMeshRef {
    pub mesh_id: String,
    pub mesh_revision: Option<String>,
    pub topology_fingerprint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultStatusFacets {
    pub resource: String,
    pub execution: String,
    pub completeness: String,
    pub qualification: String,
    pub reason_code: Option<String>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultDatasetCapabilities {
    pub sample_paging: bool,
    pub item_paging: bool,
    pub server_filtering: bool,
    pub server_sorting: bool,
    pub branch_tracking: bool,
    pub fields: bool,
    pub result_meshes: bool,
    pub comparison: bool,
    pub export: bool,
    pub live_partial_results: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultProjectionDescriptor {
    pub projection_id: String,
    pub kind: String,
    pub title: String,
    pub resource_key: String,
    pub x_axis_id: Option<String>,
    pub y_axis_id: Option<String>,
    pub selectable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultDefaultCursor {
    pub sample_id: Option<String>,
    pub item_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultDatasetSummaryResource {
    pub dataset_id: String,
    pub dataset_revision: String,
    pub run_id: String,
    pub stage_id: String,
    pub product_kind: AnalysisResultProductKind,
    pub title: String,
    pub status: AnalysisResultStatusFacets,
    pub sample_count: u64,
    pub item_count: u64,
    pub manifest_resource_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultDatasetCatalogResource {
    pub schema_version: String,
    pub run_id: String,
    pub revision: String,
    pub status: String,
    pub items: Vec<AnalysisResultDatasetSummaryResource>,
    pub next_cursor: Option<String>,
    pub total_count: u64,
    pub unsupported_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultDatasetManifestResource {
    pub schema_version: String,
    pub dataset_id: String,
    pub dataset_revision: String,
    pub run_id: String,
    pub stage_id: String,
    pub product_kind: AnalysisResultProductKind,
    pub title: String,
    pub description: Option<String>,
    /// Requested output scopes declared by the producer manifest. This does not
    /// describe which requested outputs completed or were resolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spectrum_output_scopes: Option<Vec<AnalysisResultSpectrumOutputScope>>,
    pub status: AnalysisResultStatusFacets,
    pub source_artifacts: Vec<AnalysisResultSourceArtifactRef>,
    pub axes: Vec<AnalysisResultAxisResource>,
    pub item_kinds: Vec<AnalysisResultItemKind>,
    pub projections: Vec<AnalysisResultProjectionDescriptor>,
    pub capabilities: AnalysisResultDatasetCapabilities,
    pub default_cursor: AnalysisResultDefaultCursor,
    pub topology_policy: String,
    pub units_policy: String,
    pub provenance: BTreeMap<String, String>,
    pub sample_index_resource: String,
    pub item_index_resource: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultSampleIndexEntry {
    pub sample_id: String,
    pub sample_index: Option<u64>,
    pub coordinates: Vec<AnalysisResultCoordinateResource>,
    pub status: AnalysisResultStatusFacets,
    pub item_count: u64,
    pub branch_count: Option<u64>,
    pub source_revision: String,
    pub equilibrium_ref: Option<AnalysisResultSourceArtifactRef>,
    pub linearization_ref: Option<AnalysisResultSourceArtifactRef>,
    pub mesh_ref: Option<AnalysisResultMeshRef>,
    pub items_resource: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultFieldRef {
    pub field_id: String,
    pub field_revision: String,
    pub resource_key: String,
    pub status: String,
    pub quantity_id: Option<String>,
    pub representation: Option<String>,
    pub mesh_ref: Option<AnalysisResultMeshRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultQualitySummary {
    pub residual_relative_l2: Option<f64>,
    pub tracking_score: Option<f64>,
    pub qualification: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultItemRelation {
    pub relation: String,
    pub target_dataset_id: Option<String>,
    pub target_sample_id: Option<String>,
    pub target_item_id: Option<String>,
    pub method: Option<String>,
    pub score: Option<f64>,
    pub frequency_delta_hz: Option<f64>,
    pub source_revision: String,
    pub target_revision: Option<String>,
    pub qualification: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultSpectralItemSummary {
    pub item_id: String,
    pub item_kind: AnalysisResultItemKind,
    pub sample_id: String,
    pub display_index: Option<u64>,
    pub frequency_hz: Option<f64>,
    pub wavevector_kf: Option<[f64; 3]>,
    pub branch_id: Option<String>,
    pub status: AnalysisResultStatusFacets,
    pub quality: AnalysisResultQualitySummary,
    pub field_ref: Option<AnalysisResultFieldRef>,
    pub detail_resource: String,
    pub source_revision: String,
    pub relations: Vec<AnalysisResultItemRelation>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultSamplePageResource {
    pub schema_version: String,
    pub run_id: String,
    pub dataset_id: String,
    pub dataset_revision: String,
    pub cursor: Option<String>,
    pub next_cursor: Option<String>,
    pub limit: usize,
    pub total_count: u64,
    pub items: Vec<AnalysisResultSampleIndexEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultItemPageResource {
    pub schema_version: String,
    pub run_id: String,
    pub dataset_id: String,
    pub dataset_revision: String,
    pub cursor: Option<String>,
    pub next_cursor: Option<String>,
    pub limit: usize,
    pub total_count: u64,
    pub items: Vec<AnalysisResultSpectralItemSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultBranchPointResource {
    pub branch_id: String,
    pub sample_id: String,
    pub item_id: String,
    pub sample_index: Option<u64>,
    pub raw_mode_index: Option<u64>,
    pub frequency_hz: Option<f64>,
    pub status: AnalysisResultStatusFacets,
    pub source_revision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultBranchSummaryResource {
    pub branch_id: String,
    pub label: String,
    pub point_count: u64,
    pub status: AnalysisResultStatusFacets,
    pub source_revision: String,
    pub points_resource: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultBranchPageResource {
    pub schema_version: String,
    pub run_id: String,
    pub dataset_id: String,
    pub dataset_revision: String,
    pub cursor: Option<String>,
    pub next_cursor: Option<String>,
    pub limit: usize,
    pub total_count: u64,
    pub items: Vec<AnalysisResultBranchSummaryResource>,
    pub unsupported_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultBranchResource {
    pub schema_version: String,
    pub run_id: String,
    pub dataset_id: String,
    pub dataset_revision: String,
    pub branch_id: String,
    pub label: String,
    pub point_count: u64,
    pub status: AnalysisResultStatusFacets,
    pub source_revision: String,
    pub points_resource: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultBranchPointPageResource {
    pub schema_version: String,
    pub run_id: String,
    pub dataset_id: String,
    pub dataset_revision: String,
    pub branch_id: String,
    pub cursor: Option<String>,
    pub next_cursor: Option<String>,
    pub limit: usize,
    pub total_count: u64,
    pub items: Vec<AnalysisResultBranchPointResource>,
    pub unsupported_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultRelationResource {
    pub relation_id: String,
    pub source_item_id: String,
    pub source_sample_id: String,
    pub relation: AnalysisResultItemRelation,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultRelationPageResource {
    pub schema_version: String,
    pub run_id: String,
    pub dataset_id: String,
    pub dataset_revision: String,
    pub cursor: Option<String>,
    pub next_cursor: Option<String>,
    pub limit: usize,
    pub total_count: u64,
    pub items: Vec<AnalysisResultRelationResource>,
    pub unsupported_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultProjectionSelectionEntry {
    pub ordinal: u64,
    pub sample_id: Option<String>,
    pub item_id: Option<String>,
    pub item_kind: Option<AnalysisResultItemKind>,
    pub branch_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultProjectionPoint {
    pub ordinal: u64,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub value: Option<f64>,
    pub sample_id: Option<String>,
    pub item_id: Option<String>,
    pub branch_id: Option<String>,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultProjectionSeries {
    pub series_id: String,
    pub label: String,
    pub points: Vec<AnalysisResultProjectionPoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultProjectionResource {
    pub schema_version: String,
    pub run_id: String,
    pub dataset_id: String,
    pub dataset_revision: String,
    pub projection_id: String,
    pub projection_revision: String,
    pub axis_labels: BTreeMap<String, String>,
    pub axis_mapping: BTreeMap<String, String>,
    pub axis_units: BTreeMap<String, String>,
    pub fixed_coordinates: Vec<AnalysisResultCoordinateResource>,
    pub series: Vec<AnalysisResultProjectionSeries>,
    pub selection_index: Vec<AnalysisResultProjectionSelectionEntry>,
    pub status: AnalysisResultStatusFacets,
    pub unsupported_reason: Option<String>,
}

#[derive(Debug, Clone)]
struct ResultDatasetIndex {
    manifest: AnalysisResultDatasetManifestResource,
    samples: Vec<AnalysisResultSampleIndexEntry>,
    items: Vec<AnalysisResultSpectralItemSummary>,
    axis_values: BTreeMap<String, Vec<AnalysisResultAxisValueResource>>,
    projections: BTreeMap<String, AnalysisResultProjectionResource>,
}

#[derive(Debug, Clone, Default)]
struct SpectrumOutputScopeMetadata {
    requested_scopes: Option<Vec<AnalysisResultSpectrumOutputScope>>,
    source_manifest_digest: Option<String>,
}

#[derive(Debug, Clone)]
struct ResultIndexCollection {
    run_id: String,
    datasets: Vec<ResultDatasetIndex>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ResultPageCursor {
    schema: u8,
    dataset_revision: String,
    query_digest: String,
    last_stable_id: String,
}

#[derive(Debug, Clone, Default)]
struct ParsedPageQuery {
    cursor: Option<String>,
    limit: usize,
    stage_id: Option<String>,
    product_kind: Option<String>,
    search: Option<String>,
    from_si: Option<f64>,
    to_si: Option<f64>,
    sample_id: Option<String>,
    item_kind: Option<String>,
    branch_id: Option<String>,
    status: Option<String>,
    has_field: Option<bool>,
    frequency_min_hz: Option<f64>,
    frequency_max_hz: Option<f64>,
    residual_max: Option<f64>,
    sort: Option<String>,
    coordinate_tokens: BTreeMap<String, String>,
    raw: BTreeMap<String, String>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AnalysisResultPageQuery {
    pub cursor: Option<String>,
    pub limit: Option<usize>,
    pub stage_id: Option<String>,
    pub product_kind: Option<String>,
    pub search: Option<String>,
    pub from_si: Option<f64>,
    pub to_si: Option<f64>,
    pub sample_id: Option<String>,
    pub item_kind: Option<String>,
    pub branch_id: Option<String>,
    pub status: Option<String>,
    pub has_field: Option<bool>,
    pub has_fields: Option<bool>,
    pub frequency_min_hz: Option<f64>,
    pub frequency_max_hz: Option<f64>,
    pub residual_max: Option<f64>,
    pub sort: Option<String>,
    pub folder_path: Option<String>,
    pub project_id: Option<String>,
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/results/runs/{run_id}/datasets",
    params(("run_id" = String, Path), AnalysisResultPageQuery),
    responses((status = 200, description = "Run-scoped result dataset catalog", body = AnalysisResultDatasetCatalogResource)),
    tag = "analysis"
)]
pub async fn get_analysis_result_dataset_catalog(
    State(state): State<Arc<AppState>>,
    AxumPath(run_id): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<AnalysisResultDatasetCatalogResource>, ApiError> {
    let collection = load_result_indices_for_run_or_folder(
        &state,
        &run_id,
        query.get("folder_path").map(String::as_str),
        query.get("project_id").map(String::as_str),
    )
    .await?;
    ensure_run(&collection, &run_id)?;
    let parsed = parse_page_query(&query)?;
    let mut all_items = collection
        .datasets
        .iter()
        .map(dataset_summary)
        .filter(|dataset| {
            parsed
                .stage_id
                .as_deref()
                .is_none_or(|stage_id| stage_id == dataset.stage_id)
                && parsed.product_kind.as_deref().is_none_or(|product_kind| {
                    serde_json::to_value(&dataset.product_kind)
                        .ok()
                        .and_then(|value| value.as_str().map(str::to_owned))
                        .as_deref()
                        == Some(product_kind)
                })
                && parsed.search.as_deref().is_none_or(|search| {
                    let search = search.to_lowercase();
                    dataset.dataset_id.to_lowercase().contains(&search)
                        || dataset.title.to_lowercase().contains(&search)
                })
                && parsed.status.as_deref().is_none_or(|status| {
                    status == dataset.status.resource
                        || status == dataset.status.execution
                        || status == dataset.status.completeness
                        || status == dataset.status.qualification
                })
        })
        .collect::<Vec<_>>();
    sort_dataset_summaries(&mut all_items, parsed.sort.as_deref())?;
    let revision = digest_json(&all_items);
    let start = cursor_start(
        all_items.iter().map(|item| item.dataset_id.as_str()),
        &revision,
        &parsed,
        "catalog",
    )?;
    let items = all_items
        .iter()
        .skip(start)
        .take(parsed.limit)
        .cloned()
        .collect::<Vec<_>>();
    let next_cursor = (start + items.len() < all_items.len()).then(|| {
        encode_cursor(
            &revision,
            &parsed,
            &items
                .last()
                .map(|item| item.dataset_id.clone())
                .unwrap_or_default(),
            "catalog",
        )
    });
    Ok(Json(AnalysisResultDatasetCatalogResource {
        schema_version: ANALYSIS_RESULT_INDEX_SCHEMA_VERSION.to_string(),
        run_id: collection.run_id,
        revision,
        status: if items.is_empty() {
            "unsupported"
        } else {
            "ready"
        }
        .to_string(),
        items,
        next_cursor,
        total_count: all_items.len() as u64,
        unsupported_reason: if all_items.is_empty() {
            Some("no validated result dataset artifacts are published".to_string())
        } else {
            None
        },
    }))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/results/runs/{run_id}/datasets/{dataset_id}",
    params(("run_id" = String, Path), ("dataset_id" = String, Path)),
    responses((status = 200, description = "Result dataset manifest", body = AnalysisResultDatasetManifestResource)),
    tag = "analysis"
)]
pub async fn get_analysis_result_dataset_manifest(
    State(state): State<Arc<AppState>>,
    AxumPath((run_id, dataset_id)): AxumPath<(String, String)>,
) -> Result<Json<AnalysisResultDatasetManifestResource>, ApiError> {
    get_analysis_result_dataset_manifest_with_scope(&state, &run_id, &dataset_id, None, None).await
}

pub(crate) async fn get_analysis_result_dataset_manifest_with_scope(
    state: &Arc<AppState>,
    run_id: &str,
    dataset_id: &str,
    folder_path: Option<&str>,
    project_id: Option<&str>,
) -> Result<Json<AnalysisResultDatasetManifestResource>, ApiError> {
    let collection =
        load_result_indices_for_run_or_folder(state, run_id, folder_path, project_id).await?;
    ensure_run(&collection, run_id)?;
    collection
        .datasets
        .into_iter()
        .find(|dataset| dataset.manifest.dataset_id == dataset_id)
        .map(|dataset| Json(dataset.manifest))
        .ok_or_else(|| {
            ApiError::not_found(format!(
                "RESULT_DATASET_NOT_FOUND: dataset '{dataset_id}' was not found"
            ))
        })
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/results/runs/{run_id}/datasets/{dataset_id}/axes/{axis_id}/values",
    params(("run_id" = String, Path), ("dataset_id" = String, Path), ("axis_id" = String, Path), AnalysisResultPageQuery),
    responses((status = 200, description = "Bounded result axis values", body = AnalysisResultAxisValuesResource)),
    tag = "analysis"
)]
pub async fn get_analysis_result_axis_values(
    State(state): State<Arc<AppState>>,
    AxumPath((run_id, dataset_id, axis_id)): AxumPath<(String, String, String)>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<AnalysisResultAxisValuesResource>, ApiError> {
    let collection = load_result_indices_for_run_or_folder(
        &state,
        &run_id,
        query.get("folder_path").map(String::as_str),
        query.get("project_id").map(String::as_str),
    )
    .await?;
    ensure_run(&collection, &run_id)?;
    let dataset = find_dataset(&collection, &dataset_id)?;
    let values = dataset.axis_values.get(&axis_id).ok_or_else(|| {
        ApiError::unprocessable(format!(
            "RESULT_INVALID_AXIS_FILTER: unknown axis '{axis_id}'"
        ))
    })?;
    let parsed = parse_page_query(&query)?;
    validate_axis_range_filter(dataset, &axis_id, &parsed)?;
    let filtered_values = values
        .iter()
        .filter(|value| axis_value_matches(value, &parsed))
        .cloned()
        .collect::<Vec<_>>();
    let start = cursor_start(
        filtered_values.iter().map(|value| value.token.as_str()),
        &dataset.manifest.dataset_revision,
        &parsed,
        "axis",
    )?;
    let page = filtered_values
        .iter()
        .skip(start)
        .take(parsed.limit)
        .cloned()
        .collect::<Vec<_>>();
    let next_cursor = (start + page.len() < filtered_values.len()).then(|| {
        encode_cursor(
            &dataset.manifest.dataset_revision,
            &parsed,
            &page
                .last()
                .map(|value| value.token.clone())
                .unwrap_or_default(),
            "axis",
        )
    });
    Ok(Json(AnalysisResultAxisValuesResource {
        schema_version: ANALYSIS_RESULT_INDEX_SCHEMA_VERSION.to_string(),
        run_id,
        dataset_id,
        dataset_revision: dataset.manifest.dataset_revision.clone(),
        axis_id,
        cursor: parsed.cursor,
        next_cursor,
        limit: parsed.limit,
        total_count: filtered_values.len() as u64,
        values: page,
    }))
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalysisResultAxisValuesResource {
    pub schema_version: String,
    pub run_id: String,
    pub dataset_id: String,
    pub dataset_revision: String,
    pub axis_id: String,
    pub cursor: Option<String>,
    pub next_cursor: Option<String>,
    pub limit: usize,
    pub total_count: u64,
    pub values: Vec<AnalysisResultAxisValueResource>,
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/results/runs/{run_id}/datasets/{dataset_id}/samples",
    params(("run_id" = String, Path), ("dataset_id" = String, Path), AnalysisResultPageQuery),
    responses((status = 200, description = "Paged result samples", body = AnalysisResultSamplePageResource)),
    tag = "analysis"
)]
pub async fn get_analysis_result_samples(
    State(state): State<Arc<AppState>>,
    AxumPath((run_id, dataset_id)): AxumPath<(String, String)>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<AnalysisResultSamplePageResource>, ApiError> {
    let collection = load_result_indices_for_run_or_folder(
        &state,
        &run_id,
        query.get("folder_path").map(String::as_str),
        query.get("project_id").map(String::as_str),
    )
    .await?;
    ensure_run(&collection, &run_id)?;
    let dataset = find_dataset(&collection, &dataset_id)?;
    let parsed = parse_page_query(&query)?;
    validate_coordinate_filters(dataset, &parsed)?;
    let samples = dataset
        .samples
        .iter()
        .filter(|sample| sample_matches(sample, &parsed))
        .cloned()
        .collect::<Vec<_>>();
    let mut samples = samples;
    sort_samples(&mut samples, parsed.sort.as_deref())?;
    let start = cursor_start(
        samples.iter().map(|sample| sample.sample_id.as_str()),
        &dataset.manifest.dataset_revision,
        &parsed,
        "samples",
    )?;
    let page = samples
        .iter()
        .skip(start)
        .take(parsed.limit)
        .cloned()
        .collect::<Vec<_>>();
    let next_cursor = (start + page.len() < samples.len()).then(|| {
        encode_cursor(
            &dataset.manifest.dataset_revision,
            &parsed,
            &page
                .last()
                .map(|sample| sample.sample_id.clone())
                .unwrap_or_default(),
            "samples",
        )
    });
    Ok(Json(AnalysisResultSamplePageResource {
        schema_version: ANALYSIS_RESULT_INDEX_SCHEMA_VERSION.to_string(),
        run_id,
        dataset_id,
        dataset_revision: dataset.manifest.dataset_revision.clone(),
        cursor: parsed.cursor,
        next_cursor,
        limit: parsed.limit,
        total_count: samples.len() as u64,
        items: page,
    }))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/results/runs/{run_id}/datasets/{dataset_id}/items",
    params(("run_id" = String, Path), ("dataset_id" = String, Path), AnalysisResultPageQuery),
    responses((status = 200, description = "Paged result items", body = AnalysisResultItemPageResource)),
    tag = "analysis"
)]
pub async fn get_analysis_result_items(
    State(state): State<Arc<AppState>>,
    AxumPath((run_id, dataset_id)): AxumPath<(String, String)>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<AnalysisResultItemPageResource>, ApiError> {
    let collection = load_result_indices_for_run_or_folder(
        &state,
        &run_id,
        query.get("folder_path").map(String::as_str),
        query.get("project_id").map(String::as_str),
    )
    .await?;
    ensure_run(&collection, &run_id)?;
    let dataset = find_dataset(&collection, &dataset_id)?;
    let parsed = parse_page_query(&query)?;
    validate_coordinate_filters(dataset, &parsed)?;
    let items = dataset
        .items
        .iter()
        .filter(|item| item_matches(item, &parsed, dataset))
        .cloned()
        .collect::<Vec<_>>();
    let mut items = items;
    sort_items(&mut items, parsed.sort.as_deref())?;
    let start = cursor_start(
        items.iter().map(|item| item.item_id.as_str()),
        &dataset.manifest.dataset_revision,
        &parsed,
        "items",
    )?;
    let page = items
        .iter()
        .skip(start)
        .take(parsed.limit)
        .cloned()
        .collect::<Vec<_>>();
    let next_cursor = (start + page.len() < items.len()).then(|| {
        encode_cursor(
            &dataset.manifest.dataset_revision,
            &parsed,
            &page
                .last()
                .map(|item| item.item_id.clone())
                .unwrap_or_default(),
            "items",
        )
    });
    Ok(Json(AnalysisResultItemPageResource {
        schema_version: ANALYSIS_RESULT_INDEX_SCHEMA_VERSION.to_string(),
        run_id,
        dataset_id,
        dataset_revision: dataset.manifest.dataset_revision.clone(),
        cursor: parsed.cursor,
        next_cursor,
        limit: parsed.limit,
        total_count: items.len() as u64,
        items: page,
    }))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/results/runs/{run_id}/datasets/{dataset_id}/items/{item_id}",
    params(("run_id" = String, Path), ("dataset_id" = String, Path), ("item_id" = String, Path)),
    responses((status = 200, description = "Result item detail", body = AnalysisResultSpectralItemSummary)),
    tag = "analysis"
)]
pub async fn get_analysis_result_item(
    State(state): State<Arc<AppState>>,
    AxumPath((run_id, dataset_id, item_id)): AxumPath<(String, String, String)>,
) -> Result<Json<AnalysisResultSpectralItemSummary>, ApiError> {
    let collection = load_result_indices_for_run(&state, &run_id).await?;
    ensure_run(&collection, &run_id)?;
    let dataset = find_dataset(&collection, &dataset_id)?;
    dataset
        .items
        .iter()
        .find(|item| item.item_id == item_id)
        .cloned()
        .map(Json)
        .ok_or_else(|| {
            ApiError::not_found(format!(
                "RESULT_ITEM_NOT_FOUND: item '{item_id}' was not found"
            ))
        })
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/results/runs/{run_id}/datasets/{dataset_id}/branches",
    params(("run_id" = String, Path), ("dataset_id" = String, Path), AnalysisResultPageQuery),
    responses((status = 200, description = "Paged tracked result branches", body = AnalysisResultBranchPageResource)),
    tag = "analysis"
)]
pub async fn get_analysis_result_branches(
    State(state): State<Arc<AppState>>,
    AxumPath((run_id, dataset_id)): AxumPath<(String, String)>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<AnalysisResultBranchPageResource>, ApiError> {
    let collection = load_result_indices_for_run_or_folder(
        &state,
        &run_id,
        query.get("folder_path").map(String::as_str),
        query.get("project_id").map(String::as_str),
    )
    .await?;
    ensure_run(&collection, &run_id)?;
    let dataset = find_dataset(&collection, &dataset_id)?;
    let parsed = parse_page_query(&query)?;
    let mut branches = branch_summaries(dataset, &run_id, &dataset_id);
    if let Some(branch_id) = parsed.branch_id.as_deref() {
        branches.retain(|branch| branch.branch_id == branch_id);
    }
    match parsed.sort.as_deref() {
        None | Some("branch_id_asc") => {
            branches.sort_by(|left, right| left.branch_id.cmp(&right.branch_id));
        }
        Some("branch_id_desc") => {
            branches.sort_by(|left, right| right.branch_id.cmp(&left.branch_id));
        }
        Some(sort) => {
            return Err(ApiError::unprocessable(format!(
                "RESULT_INVALID_SORT: sort '{sort}' is not valid for branches"
            )));
        }
    }
    let total_count = branches.len() as u64;
    let start = cursor_start(
        branches.iter().map(|branch| branch.branch_id.as_str()),
        &dataset.manifest.dataset_revision,
        &parsed,
        "branches",
    )?;
    let items = branches
        .iter()
        .skip(start)
        .take(parsed.limit)
        .cloned()
        .collect::<Vec<_>>();
    let next_cursor = (start + items.len() < branches.len()).then(|| {
        encode_cursor(
            &dataset.manifest.dataset_revision,
            &parsed,
            &items
                .last()
                .map(|branch| branch.branch_id.clone())
                .unwrap_or_default(),
            "branches",
        )
    });
    Ok(Json(AnalysisResultBranchPageResource {
        schema_version: ANALYSIS_RESULT_INDEX_SCHEMA_VERSION.to_string(),
        run_id,
        dataset_id,
        dataset_revision: dataset.manifest.dataset_revision.clone(),
        cursor: parsed.cursor,
        next_cursor,
        limit: parsed.limit,
        total_count,
        items,
        unsupported_reason: (total_count == 0)
            .then_some("branch tracking is not published for this result dataset".to_string()),
    }))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/results/runs/{run_id}/datasets/{dataset_id}/branches/{branch_id}",
    params(("run_id" = String, Path), ("dataset_id" = String, Path), ("branch_id" = String, Path)),
    responses((status = 200, description = "Tracked result branch", body = AnalysisResultBranchResource)),
    tag = "analysis"
)]
pub async fn get_analysis_result_branch(
    State(state): State<Arc<AppState>>,
    AxumPath((run_id, dataset_id, branch_id)): AxumPath<(String, String, String)>,
) -> Result<Json<AnalysisResultBranchResource>, ApiError> {
    let collection = load_result_indices_for_run(&state, &run_id).await?;
    ensure_run(&collection, &run_id)?;
    let dataset = find_dataset(&collection, &dataset_id)?;
    branch_summaries(dataset, &run_id, &dataset_id)
        .into_iter()
        .find(|branch| branch.branch_id == branch_id)
        .map(|branch| {
            Json(AnalysisResultBranchResource {
                schema_version: ANALYSIS_RESULT_INDEX_SCHEMA_VERSION.to_string(),
                run_id,
                dataset_id,
                dataset_revision: dataset.manifest.dataset_revision.clone(),
                branch_id: branch.branch_id,
                label: branch.label,
                point_count: branch.point_count,
                status: branch.status,
                source_revision: branch.source_revision,
                points_resource: branch.points_resource,
            })
        })
        .ok_or_else(|| {
            ApiError::not_found(format!(
                "RESULT_BRANCH_NOT_FOUND: branch '{branch_id}' was not found"
            ))
        })
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/results/runs/{run_id}/datasets/{dataset_id}/branches/{branch_id}/points",
    params(("run_id" = String, Path), ("dataset_id" = String, Path), ("branch_id" = String, Path), AnalysisResultPageQuery),
    responses((status = 200, description = "Paged tracked result branch points", body = AnalysisResultBranchPointPageResource)),
    tag = "analysis"
)]
pub async fn get_analysis_result_branch_points(
    State(state): State<Arc<AppState>>,
    AxumPath((run_id, dataset_id, branch_id)): AxumPath<(String, String, String)>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<AnalysisResultBranchPointPageResource>, ApiError> {
    let collection = load_result_indices_for_run(&state, &run_id).await?;
    ensure_run(&collection, &run_id)?;
    let dataset = find_dataset(&collection, &dataset_id)?;
    let parsed = parse_page_query(&query)?;
    let points = branch_points(dataset).remove(&branch_id).ok_or_else(|| {
        ApiError::not_found(format!(
            "RESULT_BRANCH_NOT_FOUND: branch '{branch_id}' was not found"
        ))
    })?;
    let start_resource = format!("branch_points:{branch_id}");
    let start = cursor_start(
        points.iter().map(|point| point.item_id.as_str()),
        &dataset.manifest.dataset_revision,
        &parsed,
        &start_resource,
    )?;
    let items = points
        .iter()
        .skip(start)
        .take(parsed.limit)
        .cloned()
        .collect::<Vec<_>>();
    let next_cursor = (start + items.len() < points.len()).then(|| {
        encode_cursor(
            &dataset.manifest.dataset_revision,
            &parsed,
            &items
                .last()
                .map(|point| point.item_id.clone())
                .unwrap_or_default(),
            &start_resource,
        )
    });
    Ok(Json(AnalysisResultBranchPointPageResource {
        schema_version: ANALYSIS_RESULT_INDEX_SCHEMA_VERSION.to_string(),
        run_id,
        dataset_id,
        dataset_revision: dataset.manifest.dataset_revision.clone(),
        branch_id,
        cursor: parsed.cursor,
        next_cursor,
        limit: parsed.limit,
        total_count: points.len() as u64,
        items,
        unsupported_reason: None,
    }))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/results/runs/{run_id}/datasets/{dataset_id}/relations",
    params(("run_id" = String, Path), ("dataset_id" = String, Path), AnalysisResultPageQuery),
    responses((status = 200, description = "Paged result relations", body = AnalysisResultRelationPageResource)),
    tag = "analysis"
)]
pub async fn get_analysis_result_relations(
    State(state): State<Arc<AppState>>,
    AxumPath((run_id, dataset_id)): AxumPath<(String, String)>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<AnalysisResultRelationPageResource>, ApiError> {
    let collection = load_result_indices_for_run(&state, &run_id).await?;
    ensure_run(&collection, &run_id)?;
    let dataset = find_dataset(&collection, &dataset_id)?;
    let parsed = parse_page_query(&query)?;
    let relations = relation_resources(dataset);
    let start = cursor_start(
        relations
            .iter()
            .map(|relation| relation.relation_id.as_str()),
        &dataset.manifest.dataset_revision,
        &parsed,
        "relations",
    )?;
    let items = relations
        .iter()
        .skip(start)
        .take(parsed.limit)
        .cloned()
        .collect::<Vec<_>>();
    let next_cursor = (start + items.len() < relations.len()).then(|| {
        encode_cursor(
            &dataset.manifest.dataset_revision,
            &parsed,
            &items
                .last()
                .map(|relation| relation.relation_id.clone())
                .unwrap_or_default(),
            "relations",
        )
    });
    Ok(Json(AnalysisResultRelationPageResource {
        schema_version: ANALYSIS_RESULT_INDEX_SCHEMA_VERSION.to_string(),
        run_id,
        dataset_id,
        dataset_revision: dataset.manifest.dataset_revision.clone(),
        cursor: parsed.cursor,
        next_cursor,
        limit: parsed.limit,
        total_count: relations.len() as u64,
        items,
        unsupported_reason: relations
            .is_empty()
            .then_some("no versioned result relations are published for this dataset".to_string()),
    }))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/results/runs/{run_id}/datasets/{dataset_id}/relations/{relation_id}",
    params(("run_id" = String, Path), ("dataset_id" = String, Path), ("relation_id" = String, Path)),
    responses((status = 200, description = "Result relation", body = AnalysisResultRelationResource)),
    tag = "analysis"
)]
pub async fn get_analysis_result_relation(
    State(state): State<Arc<AppState>>,
    AxumPath((run_id, dataset_id, relation_id)): AxumPath<(String, String, String)>,
) -> Result<Json<AnalysisResultRelationResource>, ApiError> {
    let collection = load_result_indices_for_run(&state, &run_id).await?;
    ensure_run(&collection, &run_id)?;
    let dataset = find_dataset(&collection, &dataset_id)?;
    relation_resources(dataset)
        .into_iter()
        .find(|relation| relation.relation_id == relation_id)
        .map(Json)
        .ok_or_else(|| {
            ApiError::not_found(format!(
                "RESULT_RELATION_NOT_FOUND: relation '{relation_id}' was not found"
            ))
        })
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/results/runs/{run_id}/datasets/{dataset_id}/projections/{projection_id}",
    params(("run_id" = String, Path), ("dataset_id" = String, Path), ("projection_id" = String, Path)),
    responses((status = 200, description = "Bounded result projection", body = AnalysisResultProjectionResource)),
    tag = "analysis"
)]
pub async fn get_analysis_result_projection(
    State(state): State<Arc<AppState>>,
    AxumPath((run_id, dataset_id, projection_id)): AxumPath<(String, String, String)>,
) -> Result<Json<AnalysisResultProjectionResource>, ApiError> {
    let collection = load_result_indices_for_run(&state, &run_id).await?;
    ensure_run(&collection, &run_id)?;
    let dataset = find_dataset(&collection, &dataset_id)?;
    dataset
        .projections
        .get(&projection_id)
        .cloned()
        .map(Json)
        .ok_or_else(|| {
            ApiError::not_found(format!(
                "RESULT_PROJECTION_NOT_FOUND: projection '{projection_id}' was not found"
            ))
        })
}

async fn load_result_indices_for_run_or_folder(
    state: &Arc<AppState>,
    requested_run_id: &str,
    folder_path: Option<&str>,
    project_id: Option<&str>,
) -> Result<ResultIndexCollection, ApiError> {
    if let Some(raw_folder) = folder_path.map(str::trim).filter(|p| !p.is_empty()) {
        let canonical =
            crate::router_v2::handlers::analysis::sessionless_data::canonicalize_validated_host_path(
                raw_folder, true,
            )?;
        let effective_dir = resolve_saved_run_candidate(&canonical).unwrap_or(canonical);
        let mut collection = load_result_indices_from_saved_dir(&effective_dir, requested_run_id)?;
        let active_snapshot = {
            let current = state.current_live_state.read().await;
            current.as_ref().and_then(|snapshot| {
                let run_id = snapshot
                    .run
                    .as_ref()
                    .map(|run| run.run_id.clone())
                    .unwrap_or_else(|| snapshot.session.run_id.clone());
                let artifact_dir = crate::session::current_artifact_dir(snapshot)?;
                Some((run_id, artifact_dir))
            })
        };
        let available_runs = count_available_result_runs(
            state,
            active_snapshot.as_ref().map(|(id, _)| id.as_str()),
            active_snapshot.as_ref().map(|(_, dir)| dir.as_path()),
            Some(requested_run_id),
        );
        let comparison_available = available_runs > 1;
        for dataset in &mut collection.datasets {
            dataset.manifest.capabilities.comparison = comparison_available;
        }
        return Ok(collection);
    }

    load_result_indices_for_run_with_project(state, requested_run_id, project_id).await
}

async fn load_result_indices_for_run(
    state: &Arc<AppState>,
    requested_run_id: &str,
) -> Result<ResultIndexCollection, ApiError> {
    load_result_indices_for_run_with_project(state, requested_run_id, None).await
}

async fn load_result_indices_for_run_with_project(
    state: &Arc<AppState>,
    requested_run_id: &str,
    project_id: Option<&str>,
) -> Result<ResultIndexCollection, ApiError> {
    let active_snapshot = {
        let current = state.current_live_state.read().await;
        current.as_ref().map(|snapshot| {
            let run_id = snapshot
                .run
                .as_ref()
                .map(|run| run.run_id.clone())
                .unwrap_or_else(|| snapshot.session.run_id.clone());
            let artifact_dir = crate::session::current_artifact_dir(snapshot);
            (run_id, artifact_dir)
        })
    };

    let project_id = project_id.map(str::trim).filter(|id| !id.is_empty());
    let alias = matches!(requested_run_id, "run:current" | "current");
    let requested_run_id = if alias && project_id.is_some() {
        active_snapshot.as_ref().map(|(id, _)| id.as_str()).filter(|id| !id.is_empty())
            .ok_or_else(|| ApiError::not_found("RESULT_RUN_NOT_FOUND: no current run for the requested project"))?
    } else {
        requested_run_id
    };
    let targets_active = project_id.is_none()
        && (alias || active_snapshot.as_ref().is_some_and(|(active_id, _)| active_id == requested_run_id));
    let can_bridge_global = project_id.is_none_or(|pid| durable_run_matches_project(state, requested_run_id, pid));

    let active_dir = active_snapshot
        .as_ref()
        .and_then(|(_, dir)| dir.as_deref());
    let explicit_project_dir = project_id
        .map(str::trim)
        .filter(|pid| !pid.is_empty())
        .and_then(|pid| resolve_explicit_project_saved_run_dir(state, requested_run_id, pid));

    let live_session_dir = if !targets_active && explicit_project_dir.is_none() {
        crate::router_v2::handlers::analysis::sessionless_data::find_live_session_artifact_dir(
            state,
            requested_run_id,
            project_id,
        ).await
    } else {
        None
    };

    let mut collection = if targets_active {
        load_result_indices(state).await?
    } else if let Some(saved_dir) = explicit_project_dir {
        let mut loaded = load_result_indices_from_saved_dir(&saved_dir, requested_run_id)?;
        if can_bridge_global {
            bridge_session_store_solution_sets_into_collection(state, requested_run_id, &mut loaded.datasets);
        }
        loaded
    } else if let Some(mut cas_loaded) =
        try_load_cas_modal_result_indices_for_run(state, requested_run_id, project_id).await?
    {
        if let Some(saved_dir) = live_session_dir.clone().or_else(|| {
            resolve_saved_run_artifact_dir_with_project(state, active_dir, requested_run_id, project_id)
        }) {
            if let Ok(local_loaded) =
                load_result_indices_from_saved_dir(&saved_dir, requested_run_id)
            {
                let existing_ids: std::collections::HashSet<String> = cas_loaded
                    .datasets
                    .iter()
                    .map(|d| d.manifest.dataset_id.clone())
                    .collect();
                for dataset in local_loaded.datasets {
                    if !existing_ids.contains(&dataset.manifest.dataset_id) {
                        cas_loaded.datasets.push(dataset);
                    }
                }
            }
        }
        cas_loaded
    } else {
        if let Some(saved_dir) = live_session_dir.or_else(|| {
            resolve_saved_run_artifact_dir_with_project(state, active_dir, requested_run_id, project_id)
        }) {
            let mut loaded = load_result_indices_from_saved_dir(&saved_dir, requested_run_id)?;
            if can_bridge_global {
                bridge_session_store_solution_sets_into_collection(state, requested_run_id, &mut loaded.datasets);
            }
            loaded
        } else if let Some(store_datasets) = can_bridge_global
            .then(|| load_session_store_datasets_for_run(state, requested_run_id)).flatten()
        {
            ResultIndexCollection {
                run_id: requested_run_id.to_string(),
                datasets: store_datasets,
            }
        } else {
            return Err(ApiError::not_found(format!(
                "RESULT_RUN_NOT_FOUND: run '{requested_run_id}' is not the active result run and was not found in saved run storage"
            )));
        }
    };

    let available_runs = count_available_result_runs(
        state,
        active_snapshot.as_ref().map(|(id, _)| id.as_str()),
        active_snapshot.as_ref().and_then(|(_, dir)| dir.as_deref()),
        (!targets_active).then_some(requested_run_id),
    );
    let comparison_available = available_runs > 1;
    for dataset in &mut collection.datasets {
        dataset.manifest.capabilities.comparison = comparison_available;
    }

    Ok(collection)
}

fn is_safe_saved_run_id(run_id: &str) -> bool {
    let trimmed = run_id.trim();
    !trimmed.is_empty()
        && trimmed.len() <= 256
        && trimmed != "."
        && trimmed != ".."
        && !trimmed.contains('/')
        && !trimmed.contains('\\')
        && !trimmed.contains("..")
        && !trimmed.chars().any(char::is_control)
}

fn is_system_temp_root(path: &Path) -> bool {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let temp = std::env::temp_dir()
        .canonicalize()
        .unwrap_or_else(|_| std::env::temp_dir());
    canonical == temp
}

fn saved_run_container_dirs(state: &AppState, active_artifact_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut containers = Vec::new();
    let mut seen = BTreeSet::new();
    let mut push_container = |dir: PathBuf| {
        if !dir.is_dir() || is_system_temp_root(&dir) {
            return;
        }
        let canonical = dir.canonicalize().unwrap_or(dir);
        if seen.insert(canonical.clone()) {
            containers.push(canonical);
        }
    };

    if let Some(artifact_dir) = active_artifact_dir {
        if let Some(parent) = artifact_dir.parent() {
            let parent_name = parent
                .file_name()
                .and_then(|v| v.to_str())
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();
            if matches!(
                parent_name.as_str(),
                "runs" | "results" | "output" | "outputs"
            ) {
                push_container(parent.to_path_buf());
            } else if parent.join("runs").is_dir() {
                push_container(parent.join("runs"));
            }
            if let Some(grandparent) = parent.parent() {
                let gp_name = grandparent
                    .file_name()
                    .and_then(|v| v.to_str())
                    .map(str::to_ascii_lowercase)
                    .unwrap_or_default();
                if matches!(gp_name.as_str(), "runs" | "results" | "output" | "outputs") {
                    push_container(grandparent.to_path_buf());
                }
            }
        }
    }

    if state.current_workspace_root.is_dir() && !is_system_temp_root(&state.current_workspace_root)
    {
        for sub in ["runs", "results", "output", "outputs"] {
            push_container(state.current_workspace_root.join(sub));
        }
        let ws_projects = state.current_workspace_root.join("projects");
        if let Ok(entries) = std::fs::read_dir(ws_projects) {
            for entry in entries.flatten() {
                let candidate = entry.path().join("runs");
                if candidate.is_dir() {
                    push_container(candidate);
                }
            }
        }
    }

    if let Some(store_root) = state.submit_store_root.as_ref() {
        if store_root.is_dir() {
            push_container(store_root.join("runs"));
            let projects_dir = store_root.join("projects");
            if let Ok(entries) = std::fs::read_dir(projects_dir) {
                for entry in entries.flatten() {
                    let candidate = entry.path().join("runs");
                    if candidate.is_dir() {
                        push_container(candidate);
                    }
                }
            }
        }
    }

    containers
}

pub(crate) fn dir_has_direct_result_artifacts(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    const MARKERS: [&str; 14] = [
        "eigen/field_sweep.v1.json",
        "eigen/spectrum.v3.json",
        "eigen/spectrum.v2.json",
        "eigen/fourier_spectrum.v2.json",
        "eigen/fourier_spectrum.v1.json",
        "response/magnetic_response_sweep.v3.json",
        "response/magnetic_response_sweep.v2.json",
        "response/magnetic_response_sweep.v1.json",
        "analysis/spin_wave_response.gamma.v1.json",
        "analysis/dynamic_structure_factor.1d.v1.json",
        "frequency_domain/manifest.v1.json",
        "frequency_domain/generation.v2.json",
        "hysteresis_points.json",
        "frequency_domain/generation.commit.v1.json",
    ];
    if MARKERS.iter().any(|rel| dir.join(rel).is_file()) {
        return true;
    }
    for sub in ["hysteresis", "stages"] {
        let sub_dir = dir.join(sub);
        if let Ok(entries) = std::fs::read_dir(sub_dir) {
            for entry in entries.flatten() {
                if entry.path().join("hysteresis_points.json").is_file() {
                    return true;
                }
            }
        }
    }
    for mfm_root in [
        dir.join("analysis").join("mfm_lift_scans"),
        dir.join("mfm_lift_scans"),
    ] {
        if let Ok(entries) = std::fs::read_dir(&mfm_root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file()
                    && path
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
                {
                    return true;
                }
            }
        }
    }
    if dir.join("fullmag-study-manifest.v1.json").is_file() {
        return true;
    }
    for cube_root in [
        dir.to_path_buf(),
        dir.join("parametric_cubes"),
        dir.join("results"),
    ] {
        if let Ok(entries) = std::fs::read_dir(&cube_root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("zarr"))
                    && path.join("fullmag-study-manifest.v1.json").is_file()
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Resolve the restored immutable `analysis/` directory inside an accepted
/// SessionStore run's `worker-attempts/<task>/<attempt>/epoch-<n>/analysis`
/// tree (preferring succeeded downstream tasks listed in `run_catalog.json`).
pub(crate) fn resolve_worker_attempt_analysis_dir(run_dir: &Path) -> Option<PathBuf> {
    let attempts_root = run_dir.join("worker-attempts");
    if !attempts_root.is_dir() {
        return None;
    }

    // 1. Prefer exact succeeded attempt paths from `run_catalog.json` (reverse order
    //    so downstream eigenmodes/frequency-response wins over upstream relax).
    let catalog_path = run_dir.join("run_catalog.json");
    if let Ok(raw) = std::fs::read(&catalog_path) {
        if let Ok(catalog) = serde_json::from_slice::<serde_json::Value>(&raw) {
            if let Some(tasks) = catalog.get("tasks").and_then(serde_json::Value::as_array) {
                for task in tasks.iter().rev() {
                    let lifecycle = task
                        .get("lifecycle")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("");
                    if lifecycle != "succeeded" {
                        continue;
                    }
                    let (Some(task_id), Some(attempt_id), Some(epoch)) = (
                        task.get("task_id").and_then(serde_json::Value::as_str),
                        task.get("attempt_id").and_then(serde_json::Value::as_str),
                        task.get("ownership_epoch").and_then(serde_json::Value::as_u64),
                    ) else {
                        continue;
                    };
                    let analysis_dir = attempts_root
                        .join(task_id)
                        .join(attempt_id)
                        .join(format!("epoch-{epoch}"))
                        .join("analysis");
                    if dir_has_direct_result_artifacts(&analysis_dir) {
                        return Some(analysis_dir);
                    }
                }
            }
        }
    }

    // 2. Deterministic fallback scan over worker-attempts/*/*/epoch-*/analysis.
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(tasks) = std::fs::read_dir(&attempts_root) {
        for task_entry in tasks.flatten() {
            let task_path = task_entry.path();
            if !task_path.is_dir() {
                continue;
            }
            if let Ok(attempts) = std::fs::read_dir(&task_path) {
                for attempt_entry in attempts.flatten() {
                    let attempt_path = attempt_entry.path();
                    if !attempt_path.is_dir() {
                        continue;
                    }
                    if let Ok(epochs) = std::fs::read_dir(&attempt_path) {
                        for epoch_entry in epochs.flatten() {
                            let analysis_dir = epoch_entry.path().join("analysis");
                            if dir_has_direct_result_artifacts(&analysis_dir) {
                                candidates.push(analysis_dir);
                            }
                        }
                    }
                }
            }
        }
    }
    candidates.sort();
    candidates.pop()
}

pub(crate) fn dir_has_saved_result_artifacts(dir: &Path) -> bool {
    if dir_has_direct_result_artifacts(dir) {
        return true;
    }
    if resolve_worker_attempt_analysis_dir(dir).is_some() {
        return true;
    }
    dir_has_persistence_project_results(dir)
}

fn dir_has_persistence_project_results(dir: &Path) -> bool {
    if dir.join("run_intent.json").is_file() {
        return true;
    }
    for sub in ["study-results", "solution-sets"] {
        let sub_dir = dir.join(sub);
        if sub_dir.is_dir() {
            if let Ok(mut entries) = std::fs::read_dir(&sub_dir) {
                if entries.any(|entry| entry.is_ok()) {
                    return true;
                }
            }
        }
    }
    false
}

pub(crate) fn resolve_saved_run_candidate(run_dir: &Path) -> Option<PathBuf> {
    if dir_has_direct_result_artifacts(run_dir) {
        return Some(run_dir.to_path_buf());
    }
    let nested = run_dir.join("artifacts");
    if dir_has_direct_result_artifacts(&nested) {
        return Some(nested);
    }
    if let Some(analysis_dir) = resolve_worker_attempt_analysis_dir(run_dir) {
        return Some(analysis_dir);
    }
    if dir_has_persistence_project_results(run_dir) {
        return Some(run_dir.to_path_buf());
    }
    None
}

pub(crate) fn durable_run_matches_project(state: &AppState, run_id: &str, project: &str) -> bool {
    state.submit_store_root.as_ref().and_then(|root| fullmag_session::SessionStore::open_existing(root).ok())
        .is_some_and(|store| crate::modal_artifact_source::cas_run_matches_project_id(&store, run_id, project))
}

pub(crate) fn saved_run_dir_matches_project(state: &AppState, run_id: &str, resolved_dir: &Path, expected_project_id: &str) -> bool {
    let mut probe = Some(resolved_dir);
    for _ in 0..5 {
        let Some(dir) = probe else { break };
        for candidate in ["manifest.json", "run_intent.json"] {
            let path = dir.join(candidate);
            if let Ok(raw) = std::fs::read_to_string(&path) {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                    let pid = val
                        .get("project_id")
                        .and_then(serde_json::Value::as_str)
                        .or_else(|| {
                            val.get("specification")
                                .and_then(|s| s.get("snapshot"))
                                .and_then(|s| s.get("project_id"))
                                .and_then(serde_json::Value::as_str)
                        });
                    if let Some(pid) = pid {
                        if !pid.trim().is_empty() {
                            return pid == expected_project_id;
                        }
                    }
                }
            }
        }
        probe = dir.parent();
    }
    // Check if the path is nested inside `projects/<other_project_id>/runs/...`.
    let parts: Vec<&str> = resolved_dir
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect();
    for window in parts.windows(2) {
        if window[0] == "projects" {
            return window[1] == expected_project_id;
        }
    }
    // A RunIntent owns its own store directory; a matching name alone cannot bind an external live directory.
    let stored = state.submit_store_root.as_ref().and_then(|root| root.join("runs").join(run_id).canonicalize().ok());
    stored.is_some_and(|root| resolved_dir.canonicalize().is_ok_and(|dir| dir.starts_with(root)))
        && durable_run_matches_project(state, run_id, expected_project_id)
}

pub(crate) fn resolve_explicit_project_saved_run_dir(
    state: &AppState,
    requested_run_id: &str,
    project_id: &str,
) -> Option<PathBuf> {
    if !is_safe_saved_run_id(requested_run_id) || !is_safe_saved_run_id(project_id) {
        return None;
    }
    for base in [
        state.submit_store_root.as_deref(),
        Some(state.current_workspace_root.as_path()),
    ]
    .into_iter()
    .flatten()
    {
        if base.is_dir() && !is_system_temp_root(base) {
            let candidate = base
                .join("projects")
                .join(project_id)
                .join("runs")
                .join(requested_run_id);
            if let Some(resolved) = resolve_saved_run_candidate(&candidate) {
                return Some(resolved);
            }
        }
    }
    None
}

pub(crate) fn resolve_saved_run_artifact_dir_with_project(
    state: &AppState,
    active_artifact_dir: Option<&Path>,
    requested_run_id: &str,
    project_id: Option<&str>,
) -> Option<PathBuf> {
    if !is_safe_saved_run_id(requested_run_id) {
        return None;
    }
    if let Some(project_id) = project_id.map(str::trim).filter(|id| !id.is_empty()) {
        if !is_safe_saved_run_id(project_id) { return None; }
        if let Some(resolved) =
            resolve_explicit_project_saved_run_dir(state, requested_run_id, project_id)
        {
            return Some(resolved);
        }
        // Fallback into SessionStore runs ONLY when the resolved run's manifest does not
        // belong to a different project (prevents cross-project silent leaks).
        let fallback = resolve_saved_run_artifact_dir(state, active_artifact_dir, requested_run_id)?;
        if saved_run_dir_matches_project(state, requested_run_id, &fallback, project_id) {
            return Some(fallback);
        }
        return None;
    }
    resolve_saved_run_artifact_dir(state, active_artifact_dir, requested_run_id)
}

fn resolve_saved_run_artifact_dir(
    state: &AppState,
    active_artifact_dir: Option<&Path>,
    requested_run_id: &str,
) -> Option<PathBuf> {
    if !is_safe_saved_run_id(requested_run_id) {
        return None;
    }
    for container in saved_run_container_dirs(state, active_artifact_dir) {
        let candidate = container.join(requested_run_id);
        if let Some(resolved) = resolve_saved_run_candidate(&candidate) {
            return Some(resolved);
        }
    }
    if state.current_workspace_root.is_dir() && !is_system_temp_root(&state.current_workspace_root)
    {
        let direct = state.current_workspace_root.join(requested_run_id);
        if let Some(resolved) = resolve_saved_run_candidate(&direct) {
            return Some(resolved);
        }
    }
    None
}

fn count_available_result_runs(
    state: &AppState,
    active_run_id: Option<&str>,
    active_artifact_dir: Option<&Path>,
    extra_resolved_run_id: Option<&str>,
) -> usize {
    let mut run_ids = BTreeSet::new();
    if let Some(active_id) = active_run_id.filter(|id| !id.trim().is_empty()) {
        run_ids.insert(active_id.to_string());
    }
    if let Some(extra_id) = extra_resolved_run_id.filter(|id| !id.trim().is_empty()) {
        run_ids.insert(extra_id.to_string());
    }
    for container in saved_run_container_dirs(state, active_artifact_dir) {
        let Ok(entries) = std::fs::read_dir(&container) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|v| v.to_str()) else {
                continue;
            };
            if is_safe_saved_run_id(name) && resolve_saved_run_candidate(&path).is_some() {
                run_ids.insert(name.to_string());
            }
        }
    }
    run_ids.len()
}

fn collect_saved_hysteresis_artifacts(artifact_dir: &Path) -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    let direct = artifact_dir.join("hysteresis_points.json");
    if direct.is_file() {
        found.push(("stage:hysteresis".to_string(), direct));
    }
    for sub in ["hysteresis", "stages"] {
        let parent = artifact_dir.join(sub);
        if let Ok(entries) = std::fs::read_dir(parent) {
            for entry in entries.flatten() {
                let candidate = entry.path().join("hysteresis_points.json");
                if candidate.is_file() {
                    let stage_id = entry
                        .file_name()
                        .to_string_lossy()
                        .into_owned();
                    found.push((stage_id, candidate));
                }
            }
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

fn load_result_indices_from_saved_dir(
    artifact_dir: &Path,
    run_id: &str,
) -> Result<ResultIndexCollection, ApiError> {
    let generation = fullmag_runner::artifact_generation::capture(artifact_dir).map_err(|error| {
        ApiError::internal(format!(
            "invalid frequency-domain artifact generation: {error}"
        ))
    })?;
    let generation_id = generation
        .as_ref()
        .map(|generation| generation.commit.generation_id.as_str());
    let stage_for = |artifact_path: &str, digest: &str, byte_length: u64| {
        result_artifact_stage_id_with_identity(
            artifact_dir,
            artifact_path,
            run_id,
            &[],
            generation.as_ref(),
            digest,
            byte_length,
        )
        .or_else(|_| Ok::<String, ApiError>("stage:analysis".to_string()))
    };

    let mut datasets = Vec::new();

    if let Some((value, digest, byte_length)) =
        read_result_artifact_snapshot_with_identity_in_generation(
            artifact_dir,
            "eigen/field_sweep.v1.json",
            generation.as_ref(),
        )?
    {
        let payload =
            match decode_frequency_domain_artifact_payload("eigen/field_sweep.v1.json", value)? {
                FrequencyDomainJsonArtifactPayload::FieldSweep(payload) => payload,
                _ => {
                    return Err(ApiError::internal(
                        "eigen/field_sweep.v1 artifact decoded to an unexpected payload",
                    ));
                }
            };
        let stage_id = stage_for("eigen/field_sweep.v1.json", &digest, byte_length)?;
        datasets.push(build_field_sweep_index(
            payload,
            digest,
            run_id,
            stage_id.as_str(),
            generation_id,
        )?);
    }

    if let Some((value, digest, byte_length)) =
        read_result_artifact_snapshot_with_identity_in_generation(
            artifact_dir,
            "eigen/spectrum.v3.json",
            generation.as_ref(),
        )?
    {
        let payload =
            match decode_frequency_domain_artifact_payload("eigen/spectrum.v3.json", value)? {
                FrequencyDomainJsonArtifactPayload::SpectrumV3(payload) => payload,
                _ => {
                    return Err(ApiError::internal(
                        "eigen/spectrum.v3 artifact decoded to an unexpected payload",
                    ));
                }
            };
        let scope_metadata = spectrum_output_scope_metadata_from_snapshot(
            read_result_artifact_snapshot_in_generation(
                artifact_dir,
                "frequency_domain/manifest.v1.json",
                generation.as_ref(),
            )?,
        )?;
        let stage_id = stage_for("eigen/spectrum.v3.json", &digest, byte_length)?;
        datasets.push(build_spectrum_v3_index_with_generation(
            payload,
            digest,
            run_id,
            stage_id.as_str(),
            scope_metadata,
            generation_id,
        )?);
    } else if let Some((value, digest, byte_length)) =
        read_result_artifact_snapshot_with_identity_in_generation(
            artifact_dir,
            "eigen/spectrum.v2.json",
            generation.as_ref(),
        )?
    {
        let payload =
            match decode_frequency_domain_artifact_payload("eigen/spectrum.v2.json", value)? {
                FrequencyDomainJsonArtifactPayload::Spectrum(payload) => payload,
                _ => {
                    return Err(ApiError::internal(
                        "eigen/spectrum.v2 artifact decoded to an unexpected payload",
                    ));
                }
            };
        let scope_metadata = spectrum_output_scope_metadata_from_snapshot(
            read_result_artifact_snapshot_in_generation(
                artifact_dir,
                "frequency_domain/manifest.v1.json",
                generation.as_ref(),
            )?,
        )?;
        let stage_id = stage_for("eigen/spectrum.v2.json", &digest, byte_length)?;
        datasets.push(build_spectrum_v2_index(
            payload,
            digest,
            run_id,
            stage_id.as_str(),
            scope_metadata,
        )?);
    }

    let response_snapshot = if let Some((value, digest, byte_length)) =
        read_result_artifact_snapshot_with_identity_in_generation(
            artifact_dir,
            "response/magnetic_response_sweep.v3.json",
            generation.as_ref(),
        )?
    {
        Some((
            "response/magnetic_response_sweep.v3.json",
            value,
            digest,
            byte_length,
        ))
    } else if let Some((value, digest, byte_length)) =
        read_result_artifact_snapshot_with_identity_in_generation(
            artifact_dir,
            "response/magnetic_response_sweep.v2.json",
            generation.as_ref(),
        )?
    {
        Some((
            "response/magnetic_response_sweep.v2.json",
            value,
            digest,
            byte_length,
        ))
    } else {
        read_result_artifact_snapshot_with_identity_in_generation(
            artifact_dir,
            "response/magnetic_response_sweep.v1.json",
            generation.as_ref(),
        )?
        .map(|(value, digest, byte_length)| {
            (
                "response/magnetic_response_sweep.v1.json",
                value,
                digest,
                byte_length,
            )
        })
    };
    if let Some((source_artifact, value, digest, byte_length)) = response_snapshot {
        let payload = match decode_frequency_domain_artifact_payload(source_artifact, value)? {
            FrequencyDomainJsonArtifactPayload::ResponseSweep(payload) => payload,
            _ => {
                return Err(ApiError::internal(
                    "response sweep artifact decoded to an unexpected payload",
                ));
            }
        };
        let stage_id = stage_for(source_artifact, &digest, byte_length)?;
        datasets.push(build_response_index(
            payload,
            digest,
            run_id,
            stage_id.as_str(),
            source_artifact,
        )?);
    }

    if let Some((value, digest, byte_length)) =
        read_result_artifact_snapshot_with_identity_and_generation_fallback(
            artifact_dir,
            "analysis/spin_wave_response.gamma.v1.json",
            generation.as_ref(),
        )?
    {
        let payload = serde_json::from_value::<SpinWaveGammaResource>(value)
            .map_err(|error| ApiError::internal(format!("invalid gamma artifact: {error}")))?;
        let stage_id = stage_for(
            "analysis/spin_wave_response.gamma.v1.json",
            &digest,
            byte_length,
        )?;
        datasets.push(build_gamma_index(payload, digest, run_id, stage_id.as_str())?);
    }

    if let Some((value, digest, byte_length)) =
        read_result_artifact_snapshot_with_identity_and_generation_fallback(
            artifact_dir,
            "analysis/dynamic_structure_factor.1d.v1.json",
            generation.as_ref(),
        )?
    {
        let payload = serde_json::from_value::<DynamicStructureFactorResource>(value)
            .map_err(|error| ApiError::internal(format!("invalid DSF artifact: {error}")))?;
        let stage_id = stage_for(
            "analysis/dynamic_structure_factor.1d.v1.json",
            &digest,
            byte_length,
        )?;
        datasets.push(build_dsf_index(payload, digest, run_id, stage_id.as_str())?);
    }

    for (stage_id, path) in collect_saved_hysteresis_artifacts(artifact_dir) {
        let source_artifact = resolved_hysteresis_source_artifact_ref(artifact_dir, &path)?;
        let file = std::fs::File::open(&path).map_err(|error| {
            ApiError::internal(format!(
                "failed to open saved hysteresis points of stage '{stage_id}': {error}"
            ))
        })?;
        let (value, digest) =
            decode_result_artifact_snapshot(file, &source_artifact, MAX_RESULT_ARTIFACT_BYTES)?;
        let points = serde_json::from_value::<Vec<HysteresisPointSchema>>(value).map_err(
            |error| ApiError::internal(format!("invalid hysteresis points artifact: {error}")),
        )?;
        datasets.push(build_hysteresis_index(
            &points,
            digest,
            &source_artifact,
            run_id,
            &stage_id,
            Some(StageLifecycleState::Completed),
        ));
    }

    // Bridge `/v2/persistence/projects/{project_id}/runs/{run_id}` directory layouts
    // (`study-results/` and `solution-sets/`) into the unified run-scoped result index.
    bridge_project_run_subdirs_into_datasets(artifact_dir, run_id, &mut datasets)?;

    Ok(ResultIndexCollection {
        run_id: run_id.to_string(),
        datasets,
    })
}

fn product_kind_from_hint(hint: Option<&str>) -> AnalysisResultProductKind {
    match hint.unwrap_or("").to_ascii_lowercase().as_str() {
        "modal_eigen" | "eigen" | "eigenmodes" | "dispersion" | "dispersion_modal" => {
            AnalysisResultProductKind::ModalEigen
        }
        "driven_response" | "frequency_response" | "response" | "fmr" | "fmr_response" => {
            AnalysisResultProductKind::DrivenResponse
        }
        "dynamic_structure_factor" | "dsf" => AnalysisResultProductKind::DynamicStructureFactor,
        "hysteresis_loop" | "hysteresis" => AnalysisResultProductKind::HysteresisLoop,
        _ => AnalysisResultProductKind::TimeDomainSpectrum,
    }
}

fn build_bridged_persistence_dataset_index(
    run_id: &str,
    dataset_id: String,
    stage_id: String,
    title: String,
    product_kind: AnalysisResultProductKind,
    source_artifact: String,
    digest: String,
    bridge_source: &str,
    sample_count: u64,
    item_count: u64,
    extra_provenance: BTreeMap<String, String>,
) -> ResultDatasetIndex {
    let mut provenance = extra_provenance;
    provenance.insert("bridge_source".to_string(), bridge_source.to_string());
    provenance.insert("run_id".to_string(), run_id.to_string());

    let status = AnalysisResultStatusFacets {
        resource: "ready".to_string(),
        execution: "completed".to_string(),
        completeness: "complete".to_string(),
        qualification: "validated".to_string(),
        reason_code: None,
        detail: None,
    };

    let manifest = AnalysisResultDatasetManifestResource {
        schema_version: ANALYSIS_RESULT_INDEX_SCHEMA_VERSION.to_string(),
        dataset_id: dataset_id.clone(),
        dataset_revision: digest.clone(),
        run_id: run_id.to_string(),
        stage_id,
        product_kind,
        title,
        description: Some(format!(
            "Bridged from persistent project run storage ({bridge_source})"
        )),
        spectrum_output_scopes: None,
        status: status.clone(),
        source_artifacts: vec![AnalysisResultSourceArtifactRef {
            artifact: source_artifact,
            revision: digest.clone(),
            relation: bridge_source.to_string(),
        }],
        axes: Vec::new(),
        item_kinds: Vec::new(),
        projections: Vec::new(),
        capabilities: AnalysisResultDatasetCapabilities {
            sample_paging: false,
            item_paging: false,
            server_filtering: false,
            server_sorting: false,
            branch_tracking: false,
            fields: true,
            result_meshes: true,
            comparison: false,
            export: true,
            live_partial_results: false,
        },
        default_cursor: AnalysisResultDefaultCursor {
            sample_id: None,
            item_id: None,
        },
        topology_policy: "immutable_run_bound".to_string(),
        units_policy: "si".to_string(),
        provenance,
        sample_index_resource: format!(
            "/v2/analysis/runs/{run_id}/datasets/{dataset_id}/samples"
        ),
        item_index_resource: format!(
            "/v2/analysis/runs/{run_id}/datasets/{dataset_id}/items"
        ),
    };

    let mut samples = Vec::new();
    for idx in 0..sample_count.min(64) {
        let sample_id = format!("sample:{idx}");
        samples.push(AnalysisResultSampleIndexEntry {
            sample_id: sample_id.clone(),
            sample_index: Some(idx),
            coordinates: Vec::new(),
            status: status.clone(),
            item_count: if idx == 0 { item_count } else { 0 },
            branch_count: None,
            source_revision: digest.clone(),
            equilibrium_ref: None,
            linearization_ref: None,
            mesh_ref: None,
            items_resource: format!(
                "/v2/analysis/runs/{run_id}/datasets/{dataset_id}/items?sample_id={sample_id}"
            ),
        });
    }

    ResultDatasetIndex {
        manifest,
        samples,
        items: Vec::new(),
        axis_values: BTreeMap::new(),
        projections: BTreeMap::new(),
    }
}

fn bridge_project_run_subdirs_into_datasets(
    artifact_dir: &Path,
    run_id: &str,
    datasets: &mut Vec<ResultDatasetIndex>,
) -> Result<(), ApiError> {
    let mut existing_ids: BTreeSet<String> = datasets
        .iter()
        .map(|d| d.manifest.dataset_id.clone())
        .collect();

    // 1. Check `study-results/` directory (may contain standard sub-artifacts or JSON descriptors).
    let study_results_dir = artifact_dir.join("study-results");
    if study_results_dir.is_dir() {
        // First check if standard result artifacts were stored directly inside `study-results/`.
        if study_results_dir.join("analysis/spin_wave_response.gamma.v1.json").is_file()
            || study_results_dir.join("eigen/spectrum.v2.json").is_file()
            || study_results_dir.join("eigen/spectrum.v3.json").is_file()
            || study_results_dir.join("eigen/field_sweep.v1.json").is_file()
            || study_results_dir.join("response/magnetic_response_sweep.v1.json").is_file()
            || study_results_dir.join("response/magnetic_response_sweep.v2.json").is_file()
            || study_results_dir.join("response/magnetic_response_sweep.v3.json").is_file()
            || study_results_dir.join("hysteresis_points.json").is_file()
        {
            if let Ok(nested) = load_result_indices_from_saved_dir(&study_results_dir, run_id) {
                for ds in nested.datasets {
                    if existing_ids.insert(ds.manifest.dataset_id.clone()) {
                        datasets.push(ds);
                    }
                }
            }
        }

        if let Ok(entries) = std::fs::read_dir(&study_results_dir) {
            let mut sorted_paths: Vec<PathBuf> =
                entries.flatten().map(|e| e.path()).collect();
            sorted_paths.sort();
            for path in sorted_paths {
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("json") {
                    let Ok(bytes) = std::fs::read(&path) else {
                        continue;
                    };
                    let Ok(doc) = serde_json::from_slice::<Value>(&bytes) else {
                        continue;
                    };
                    let digest = format!("sha256:{:x}", Sha256::digest(&bytes));
                    let rel = format!(
                        "study-results/{}",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    );
                    // Handle either a manifest containing an `items`/`results` array or a single artifact descriptor.
                    if let Some(items) = doc
                        .get("items")
                        .or_else(|| doc.get("results"))
                        .and_then(Value::as_array)
                    {
                        for (idx, item) in items.iter().enumerate() {
                            let artifact_id = item
                                .get("artifact_id")
                                .or_else(|| item.get("id"))
                                .and_then(Value::as_str)
                                .map(str::to_string)
                                .unwrap_or_else(|| format!("{stem}-{idx}"));
                            let dataset_id = format!("study-result:{artifact_id}");
                            if !existing_ids.insert(dataset_id.clone()) {
                                continue;
                            }
                            let stage_id = item
                                .get("stage_id")
                                .or_else(|| item.get("step_id"))
                                .and_then(Value::as_str)
                                .unwrap_or("stage:study-result")
                                .to_string();
                            let title = item
                                .get("title")
                                .or_else(|| item.get("label"))
                                .and_then(Value::as_str)
                                .map(str::to_string)
                                .unwrap_or_else(|| format!("Study Result {artifact_id}"));
                            let kind_hint = item
                                .get("product_kind")
                                .or_else(|| item.get("stage_kind"))
                                .or_else(|| item.get("kind"))
                                .and_then(Value::as_str);
                            let mut extra = BTreeMap::new();
                            extra.insert("artifact_id".to_string(), artifact_id);
                            datasets.push(build_bridged_persistence_dataset_index(
                                run_id,
                                dataset_id,
                                stage_id,
                                title,
                                product_kind_from_hint(kind_hint),
                                rel.clone(),
                                digest.clone(),
                                "persistence_study_results",
                                1,
                                1,
                                extra,
                            ));
                        }
                    } else if doc.is_object() {
                        let artifact_id = doc
                            .get("artifact_id")
                            .or_else(|| doc.get("id"))
                            .and_then(Value::as_str)
                            .unwrap_or(stem)
                            .to_string();
                        let dataset_id = format!("study-result:{artifact_id}");
                        if existing_ids.insert(dataset_id.clone()) {
                            let stage_id = doc
                                .get("stage_id")
                                .or_else(|| doc.get("step_id"))
                                .and_then(Value::as_str)
                                .unwrap_or("stage:study-result")
                                .to_string();
                            let title = doc
                                .get("title")
                                .or_else(|| doc.get("label"))
                                .and_then(Value::as_str)
                                .map(str::to_string)
                                .unwrap_or_else(|| format!("Study Result {artifact_id}"));
                            let kind_hint = doc
                                .get("product_kind")
                                .or_else(|| doc.get("stage_kind"))
                                .or_else(|| doc.get("kind"))
                                .and_then(Value::as_str);
                            let mut extra = BTreeMap::new();
                            extra.insert("artifact_id".to_string(), artifact_id);
                            datasets.push(build_bridged_persistence_dataset_index(
                                run_id,
                                dataset_id,
                                stage_id,
                                title,
                                product_kind_from_hint(kind_hint),
                                rel,
                                digest,
                                "persistence_study_results",
                                1,
                                1,
                                extra,
                            ));
                        }
                    }
                } else if path.is_dir() {
                    if let Ok(nested) = load_result_indices_from_saved_dir(&path, run_id) {
                        for ds in nested.datasets {
                            if existing_ids.insert(ds.manifest.dataset_id.clone()) {
                                datasets.push(ds);
                            }
                        }
                    }
                }
            }
        }
    }

    // 2. Check `solution-sets/` directory for saved SolutionSet manifests.
    let solution_sets_dir = artifact_dir.join("solution-sets");
    if solution_sets_dir.is_dir() {
        if let Ok(entries) = std::fs::read_dir(&solution_sets_dir) {
            let mut sorted_paths: Vec<PathBuf> =
                entries.flatten().map(|e| e.path()).collect();
            sorted_paths.sort();
            for path in sorted_paths {
                let candidate_json = if path.is_file()
                    && path.extension().and_then(|e| e.to_str()) == Some("json")
                {
                    Some(path.clone())
                } else if path.is_dir() {
                    ["manifest.json", "solution_set.json"]
                        .iter()
                        .map(|f| path.join(f))
                        .find(|p| p.is_file())
                } else {
                    None
                };
                let Some(json_path) = candidate_json else {
                    continue;
                };
                let Ok(bytes) = std::fs::read(&json_path) else {
                    continue;
                };
                let Ok(doc) = serde_json::from_slice::<Value>(&bytes) else {
                    continue;
                };
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("solution");
                let ss_id = doc
                    .get("solution_set_id")
                    .or_else(|| doc.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or(stem)
                    .to_string();
                let dataset_id = format!("solution-set:{ss_id}");
                if !existing_ids.insert(dataset_id.clone()) {
                    continue;
                }
                let digest = format!("sha256:{:x}", Sha256::digest(&bytes));
                let member_count = doc
                    .get("members")
                    .and_then(Value::as_array)
                    .map(|m| m.len() as u64)
                    .or_else(|| doc.get("member_count").and_then(Value::as_u64))
                    .unwrap_or(1)
                    .max(1);
                let stage_id = doc
                    .get("stage_id")
                    .and_then(Value::as_str)
                    .unwrap_or("stage:solution-set")
                    .to_string();
                let title = doc
                    .get("title")
                    .or_else(|| doc.get("label"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("Solution Set {ss_id}"));
                let kind_hint = doc
                    .get("product_kind")
                    .or_else(|| doc.get("kind"))
                    .and_then(Value::as_str);
                let mut extra = BTreeMap::new();
                extra.insert("solution_set_id".to_string(), ss_id);
                if let Some(rev) = doc.get("revision").and_then(Value::as_u64) {
                    extra.insert("revision".to_string(), rev.to_string());
                }
                let rel = json_path
                    .strip_prefix(artifact_dir)
                    .unwrap_or(&json_path)
                    .to_string_lossy()
                    .replace('\\', "/");
                datasets.push(build_bridged_persistence_dataset_index(
                    run_id,
                    dataset_id,
                    stage_id,
                    title,
                    product_kind_from_hint(kind_hint),
                    rel,
                    digest,
                    "persistence_solution_sets",
                    member_count,
                    member_count,
                    extra,
                ));
            }
        }
    }

    Ok(())
}

fn load_session_store_datasets_for_run(
    state: &AppState,
    run_id: &str,
) -> Option<Vec<ResultDatasetIndex>> {
    let mut datasets = Vec::new();
    bridge_session_store_solution_sets_into_collection(state, run_id, &mut datasets);
    (!datasets.is_empty()).then_some(datasets)
}

fn bridge_session_store_solution_sets_into_collection(
    state: &AppState,
    run_id: &str,
    datasets: &mut Vec<ResultDatasetIndex>,
) {
    let Some(store_root) = state.submit_store_root.as_deref() else {
        return;
    };
    let Ok(store) = fullmag_session::SessionStore::open_existing(store_root) else {
        return;
    };
    let mut existing_ids: BTreeSet<String> = datasets
        .iter()
        .map(|d| d.manifest.dataset_id.clone())
        .collect();

    if let Ok(page) = store.solution_sets().list_run_page(run_id, None, 50) {
        for item in page.items {
            let dataset_id = format!("solution-set:{}:rev-{}", item.solution_set_id, item.revision);
            if !existing_ids.insert(dataset_id.clone()) {
                continue;
            }
            let mut extra = BTreeMap::new();
            extra.insert("solution_set_id".to_string(), item.solution_set_id.clone());
            extra.insert("revision".to_string(), item.revision.to_string());
            datasets.push(build_bridged_persistence_dataset_index(
                run_id,
                dataset_id,
                "stage:solution-set".to_string(),
                format!("Solution Set {} (rev {})", item.solution_set_id, item.revision),
                AnalysisResultProductKind::TimeDomainSpectrum,
                format!("solution-sets/{}/revisions/{}", item.solution_set_id, item.revision),
                item.manifest_digest,
                "persistence_solution_sets",
                1,
                1,
                extra,
            ));
        }
    }

    if let Ok(Some(final_states)) =
        crate::live_accepted_continuation::list_published_final_states(&store, run_id, &[])
    {
        for published in final_states.outputs {
            let dataset_id = format!("study-result:{}", published.output.artifact_id);
            if !existing_ids.insert(dataset_id.clone()) {
                continue;
            }
            let mut extra = BTreeMap::new();
            extra.insert("artifact_id".to_string(), published.output.artifact_id.clone());
            extra.insert("step_id".to_string(), published.identity.step_id.clone());
            datasets.push(build_bridged_persistence_dataset_index(
                run_id,
                dataset_id,
                published.identity.step_id.clone(),
                format!("Study Result ({})", published.identity.step_id),
                AnalysisResultProductKind::TimeDomainSpectrum,
                format!("study-results/{}", published.output.artifact_id),
                format!("sha256:{}", published.output.content_sha256),
                "persistence_study_results",
                1,
                1,
                extra,
            ));
        }
    }
}

async fn try_load_cas_modal_result_indices_for_run(
    state: &Arc<AppState>,
    run_id: &str,
    project_id: Option<&str>,
) -> Result<Option<ResultIndexCollection>, ApiError> {
    let Some(store_root) = state.submit_store_root.clone() else {
        return Ok(None);
    };
    let state_for_bridge = Arc::clone(state);
    let run_id_owned = crate::modal_artifact_source::resolve_run_id_alias(state, run_id).await;
    let project_id_owned = project_id
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(ToOwned::to_owned);
    tokio::task::spawn_blocking(move || -> Result<Option<ResultIndexCollection>, ApiError> {
        let Ok(store) = fullmag_session::SessionStore::open_existing(&store_root) else {
            return Ok(None);
        };
        if let Some(expected_project_id) = project_id_owned.as_deref() {
            if !crate::modal_artifact_source::cas_run_matches_project_id(
                &store,
                &run_id_owned,
                expected_project_id,
            ) {
                return Ok(None);
            }
        }
        let store = Arc::new(store);
        let Some(resolved) =
            crate::modal_artifact_source::resolve_cas_modal_source_for_run(&store, &run_id_owned)?
        else {
            return Ok(None);
        };
        Ok(Some(
            load_cas_modal_result_collection_with_bridged_solution_sets(
                &state_for_bridge,
                &resolved.source,
                &run_id_owned,
            )?,
        ))
    })
    .await
    .map_err(|error| ApiError::internal(format!("load CAS result indices task failed: {error}")))?
}

fn load_cas_modal_result_collection_with_bridged_solution_sets(
    state: &AppState,
    source: &crate::modal_artifact_source::ModalArtifactSource,
    run_id: &str,
) -> Result<ResultIndexCollection, ApiError> {
    let mut collection = load_modal_result_indices_from_cas_source(source, run_id)?;
    bridge_session_store_solution_sets_into_collection(state, run_id, &mut collection.datasets);
    Ok(collection)
}

fn load_modal_result_indices_from_cas_source(
    source: &crate::modal_artifact_source::ModalArtifactSource,
    run_id: &str,
) -> Result<ResultIndexCollection, ApiError> {
    let manifest = source.cas_manifest().ok_or_else(|| {
        ApiError::internal("load_modal_result_indices_from_cas_source requires CasManifest")
    })?;
    let generation_id = Some(manifest.generation_id.as_str());
    let stage_id = manifest.owner.step_id.as_str();
    let mut datasets = Vec::new();

    if let Some((value, digest)) =
        source.read_member_json("eigen/field_sweep.v1.json", MAX_RESULT_ARTIFACT_BYTES)?
    {
        let payload =
            match decode_frequency_domain_artifact_payload("eigen/field_sweep.v1.json", value)? {
                FrequencyDomainJsonArtifactPayload::FieldSweep(payload) => payload,
                _ => {
                    return Err(ApiError::internal(
                        "eigen/field_sweep.v1 artifact decoded to an unexpected payload",
                    ));
                }
            };
        datasets.push(build_field_sweep_index(
            payload,
            digest,
            run_id,
            stage_id,
            generation_id,
        )?);
    }

    if let Some((value, digest)) =
        source.read_member_json("eigen/spectrum.v3.json", MAX_RESULT_ARTIFACT_BYTES)?
    {
        let payload =
            match decode_frequency_domain_artifact_payload("eigen/spectrum.v3.json", value)? {
                FrequencyDomainJsonArtifactPayload::SpectrumV3(payload) => payload,
                _ => {
                    return Err(ApiError::internal(
                        "eigen/spectrum.v3 artifact decoded to an unexpected payload",
                    ));
                }
            };
        let scope_metadata = spectrum_output_scope_metadata_from_snapshot(
            source.read_member_json("frequency_domain/manifest.v1.json", MAX_RESULT_ARTIFACT_BYTES)?,
        )?;
        datasets.push(build_spectrum_v3_index_with_generation(
            payload,
            digest,
            run_id,
            stage_id,
            scope_metadata,
            generation_id,
        )?);
    } else if let Some((value, digest)) =
        source.read_member_json("eigen/spectrum.v2.json", MAX_RESULT_ARTIFACT_BYTES)?
    {
        let payload =
            match decode_frequency_domain_artifact_payload("eigen/spectrum.v2.json", value)? {
                FrequencyDomainJsonArtifactPayload::Spectrum(payload) => payload,
                _ => {
                    return Err(ApiError::internal(
                        "eigen/spectrum.v2 artifact decoded to an unexpected payload",
                    ));
                }
            };
        let scope_metadata = spectrum_output_scope_metadata_from_snapshot(
            source.read_member_json("frequency_domain/manifest.v1.json", MAX_RESULT_ARTIFACT_BYTES)?,
        )?;
        datasets.push(build_spectrum_v2_index(
            payload,
            digest,
            run_id,
            stage_id,
            scope_metadata,
        )?);
    }

    Ok(ResultIndexCollection {
        run_id: run_id.to_string(),
        datasets,
    })
}

async fn load_result_indices(state: &Arc<AppState>) -> Result<ResultIndexCollection, ApiError> {
    match crate::modal_artifact_source::resolve_current_modal_artifact_source(state).await {
        Ok((
            source @ crate::modal_artifact_source::ModalArtifactSource::CasManifest { .. },
            request_context,
        )) => {
            let (run_id, local_artifact_dir) = {
                let current = state.current_live_state.read().await;
                let snapshot = current
                    .as_ref()
                    .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
                let run_id = snapshot
                    .run
                    .as_ref()
                    .map(|run| run.run_id.clone())
                    .filter(|id| !id.trim().is_empty())
                    .unwrap_or_else(|| snapshot.session.run_id.clone());
                (run_id, crate::session::current_artifact_dir(snapshot))
            };
            let state_for_bridge = Arc::clone(state);
            let collection = tokio::task::spawn_blocking(move || {
                let mut collection = load_cas_modal_result_collection_with_bridged_solution_sets(
                    &state_for_bridge,
                    &source,
                    &run_id,
                )?;
                if let Some(local_dir) = local_artifact_dir.filter(|p| p.is_dir()) {
                    if let Ok(local_loaded) = load_result_indices_from_saved_dir(&local_dir, &run_id)
                    {
                        let existing_ids: std::collections::HashSet<String> = collection
                            .datasets
                            .iter()
                            .map(|d| d.manifest.dataset_id.clone())
                            .collect();
                        for dataset in local_loaded.datasets {
                            if !existing_ids.contains(&dataset.manifest.dataset_id) {
                                collection.datasets.push(dataset);
                            }
                        }
                    }
                }
                Ok::<_, ApiError>(collection)
            })
            .await
            .map_err(|error| {
                ApiError::internal(format!("load CAS current result indices failed: {error}"))
            })??;
            crate::validate_current_live_request_context(state, &request_context).await?;
            return Ok(collection);
        }
        Ok((
            crate::modal_artifact_source::ModalArtifactSource::LocalDirectory { .. },
            _,
        )) => {}
        Err(error) if error.status == axum::http::StatusCode::NOT_FOUND => {}
        Err(error) => return Err(error),
    }
    let request_context = crate::capture_current_live_request_context(state).await?;
    let owner_snapshot = capture_result_owner_snapshot(state).await?;
    let artifact_dir = owner_snapshot.artifact_dir;
    let run_id = owner_snapshot.run_id;
    let generation =
        fullmag_runner::artifact_generation::capture(&artifact_dir).map_err(|error| {
            ApiError::internal(format!(
                "invalid frequency-domain artifact generation: {error}"
            ))
        })?;
    validate_generation_producer(generation.as_ref(), Some(run_id.as_str()), None)?;
    let generation_id = generation
        .as_ref()
        .map(|generation| generation.commit.generation_id.as_str());
    let stage_for = |artifact_path: &str, digest: &str, byte_length: u64| {
        result_artifact_stage_id_with_identity(
            &artifact_dir,
            artifact_path,
            &run_id,
            &owner_snapshot.stage_records,
            generation.as_ref(),
            digest,
            byte_length,
        )
    };
    let mut datasets = Vec::new();

    if let Some((value, digest, byte_length)) = read_result_artifact_snapshot_with_identity_in_generation(
        &artifact_dir,
        "eigen/field_sweep.v1.json",
        generation.as_ref(),
    )? {
        let payload =
            match decode_frequency_domain_artifact_payload("eigen/field_sweep.v1.json", value)? {
                FrequencyDomainJsonArtifactPayload::FieldSweep(payload) => payload,
                _ => {
                    return Err(ApiError::internal(
                        "eigen/field_sweep.v1 artifact decoded to an unexpected payload",
                    ));
                }
            };
        let stage_id = stage_for("eigen/field_sweep.v1.json", &digest, byte_length)?;
        datasets.push(build_field_sweep_index(
            payload,
            digest,
            &run_id,
            stage_id.as_str(),
            generation_id,
        )?);
    }
    if let Some((value, digest, byte_length)) = read_result_artifact_snapshot_with_identity_in_generation(
        &artifact_dir,
        "eigen/spectrum.v3.json",
        generation.as_ref(),
    )? {
        let payload =
            match decode_frequency_domain_artifact_payload("eigen/spectrum.v3.json", value)? {
                FrequencyDomainJsonArtifactPayload::SpectrumV3(payload) => payload,
                _ => {
                    return Err(ApiError::internal(
                        "eigen/spectrum.v3 artifact decoded to an unexpected payload",
                    ));
                }
            };
        let scope_metadata = spectrum_output_scope_metadata_from_snapshot(
            read_result_artifact_snapshot_in_generation(
                &artifact_dir,
                "frequency_domain/manifest.v1.json",
                generation.as_ref(),
            )?,
        )?;
        let stage_id = stage_for("eigen/spectrum.v3.json", &digest, byte_length)?;
        datasets.push(build_spectrum_v3_index_with_generation(
            payload,
            digest,
            &run_id,
            stage_id.as_str(),
            scope_metadata,
            generation_id,
        )?);
    } else if let Some((value, digest, byte_length)) = read_result_artifact_snapshot_with_identity_in_generation(
        &artifact_dir,
        "eigen/spectrum.v2.json",
        generation.as_ref(),
    )? {
        let payload =
            match decode_frequency_domain_artifact_payload("eigen/spectrum.v2.json", value)? {
                FrequencyDomainJsonArtifactPayload::Spectrum(payload) => payload,
                _ => {
                    return Err(ApiError::internal(
                        "eigen/spectrum.v2 artifact decoded to an unexpected payload",
                    ));
                }
            };
        let scope_metadata = spectrum_output_scope_metadata_from_snapshot(
            read_result_artifact_snapshot_in_generation(
                &artifact_dir,
                "frequency_domain/manifest.v1.json",
                generation.as_ref(),
            )?,
        )?;
        let stage_id = stage_for("eigen/spectrum.v2.json", &digest, byte_length)?;
        datasets.push(build_spectrum_v2_index(
            payload,
            digest,
            &run_id,
            stage_id.as_str(),
            scope_metadata,
        )?);
    }

    // Prefer the compact v3 projection; preserve historical v2/v1 readers.
    // A present malformed current version is an error, never a stale fallback.
    let response_snapshot = if let Some((value, digest, byte_length)) = read_result_artifact_snapshot_with_identity_in_generation(
        &artifact_dir, "response/magnetic_response_sweep.v3.json", generation.as_ref(),
    )? {
        Some(("response/magnetic_response_sweep.v3.json", value, digest, byte_length))
    } else { match read_result_artifact_snapshot_with_identity_in_generation(
        &artifact_dir,
        "response/magnetic_response_sweep.v2.json",
        generation.as_ref(),
    )? {
        Some((value, digest, byte_length)) => Some(("response/magnetic_response_sweep.v2.json", value, digest, byte_length)),
        None => read_result_artifact_snapshot_with_identity_in_generation(
            &artifact_dir,
            "response/magnetic_response_sweep.v1.json",
            generation.as_ref(),
        )?.map(|(value, digest, byte_length)| ("response/magnetic_response_sweep.v1.json", value, digest, byte_length)),
    }};
    if let Some((source_artifact, value, digest, byte_length)) = response_snapshot {
        let payload = match decode_frequency_domain_artifact_payload(
            source_artifact,
            value,
        )? {
            FrequencyDomainJsonArtifactPayload::ResponseSweep(payload) => payload,
            _ => {
                return Err(ApiError::internal(
                    "response sweep artifact decoded to an unexpected payload",
                ));
            }
        };
        let stage_id = stage_for(source_artifact, &digest, byte_length)?;
        datasets.push(build_response_index(
            payload,
            digest,
            &run_id,
            stage_id.as_str(),
            source_artifact,
        )?);
    }

    if let Some((value, digest, byte_length)) = read_result_artifact_snapshot_with_identity_and_generation_fallback(
        &artifact_dir,
        "analysis/spin_wave_response.gamma.v1.json",
        generation.as_ref(),
    )?
    {
        let payload = serde_json::from_value::<SpinWaveGammaResource>(value)
            .map_err(|error| ApiError::internal(format!("invalid gamma artifact: {error}")))?;
        let stage_id = stage_for("analysis/spin_wave_response.gamma.v1.json", &digest, byte_length)?;
        datasets.push(build_gamma_index(
            payload,
            digest,
            &run_id,
            stage_id.as_str(),
        )?);
    }

    if let Some((value, digest, byte_length)) = read_result_artifact_snapshot_with_identity_and_generation_fallback(
        &artifact_dir,
        "analysis/dynamic_structure_factor.1d.v1.json",
        generation.as_ref(),
    )? {
        let payload = serde_json::from_value::<DynamicStructureFactorResource>(value)
            .map_err(|error| ApiError::internal(format!("invalid DSF artifact: {error}")))?;
        let stage_id = stage_for("analysis/dynamic_structure_factor.1d.v1.json", &digest, byte_length)?;
        datasets.push(build_dsf_index(
            payload,
            digest,
            &run_id,
            stage_id.as_str(),
        )?);
    }

    for artifact in super::hysteresis::hysteresis_stage_point_artifacts(state).await? {
        let source_artifact =
            resolved_hysteresis_source_artifact_ref(&artifact_dir, &artifact.path)?;
        let file = std::fs::File::open(&artifact.path).map_err(|error| {
            ApiError::internal(format!(
                "failed to open hysteresis points of stage '{}': {error}",
                artifact.stage_id
            ))
        })?;
        let (value, digest) =
            decode_result_artifact_snapshot(file, &source_artifact, MAX_RESULT_ARTIFACT_BYTES)?;
        let points = serde_json::from_value::<Vec<HysteresisPointSchema>>(value).map_err(
            |error| ApiError::internal(format!("invalid hysteresis points artifact: {error}")),
        )?;
        datasets.push(build_hysteresis_index(
            &points,
            digest,
            &source_artifact,
            &run_id,
            &artifact.stage_id,
            artifact.lifecycle,
        ));
    }

    crate::validate_current_live_request_context(state, &request_context).await?;
    ensure_generation_capture_current(&artifact_dir, generation.as_ref())?;
    Ok(ResultIndexCollection { run_id, datasets })
}

fn spectrum_output_scope_metadata_from_snapshot(
    snapshot: Option<(Value, String)>,
) -> Result<SpectrumOutputScopeMetadata, ApiError> {
    let Some((manifest_value, manifest_digest)) = snapshot else {
        return Ok(SpectrumOutputScopeMetadata::default());
    };
    let manifest = match decode_frequency_domain_artifact_payload(
        "frequency_domain/manifest.v1.json",
        manifest_value,
    )? {
        FrequencyDomainJsonArtifactPayload::Manifest(manifest) => manifest,
        _ => {
            return Err(ApiError::internal(
                "frequency-domain manifest artifact decoded to an unexpected payload",
            ));
        }
    };
    let requested_scopes = manifest
        .extra
        .0
        .get("spectrum_output_scopes")
        .map(|value| {
            serde_json::from_value::<Vec<AnalysisResultSpectrumOutputScope>>(value.clone())
                .map_err(|_| {
                    ApiError::internal(
                        "frequency-domain manifest spectrum_output_scopes must be an array containing only 'per_sample' or 'global'",
                    )
                })
        })
        .transpose()?;
    Ok(SpectrumOutputScopeMetadata {
        requested_scopes,
        source_manifest_digest: Some(manifest_digest),
    })
}

struct ResultOwnerSnapshot {
    run_id: String,
    artifact_dir: PathBuf,
    stage_records: Vec<StageExecutionRecord>,
}

async fn capture_result_owner_snapshot(
    state: &Arc<AppState>,
) -> Result<ResultOwnerSnapshot, ApiError> {
    let current = state.current_live_state.read().await;
    let snapshot = current.as_ref().ok_or_else(|| {
        ApiError::not_found("RESULT_RUN_NOT_FOUND: no active local live workspace")
    })?;
    let run_id = snapshot
        .run
        .as_ref()
        .map(|run| run.run_id.clone())
        .unwrap_or_else(|| snapshot.session.run_id.clone());
    let artifact_dir = crate::session::current_artifact_dir(snapshot).ok_or_else(|| {
        ApiError::not_found("no artifact directory for the active workspace")
    })?;
    let stage_records = snapshot
        .stage_execution
        .as_ref()
        .map(|execution| execution.stages.clone())
        .unwrap_or_default();
    Ok(ResultOwnerSnapshot {
        run_id,
        artifact_dir,
        stage_records,
    })
}

#[cfg(test)]
fn result_artifact_stage_id(
    artifact_dir: &Path,
    artifact_path: &str,
    captured_run_id: &str,
    stage_records: &[StageExecutionRecord],
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<String, ApiError> {
    let generation_for_artifact = generation.filter(|generation| {
        generation
            .commit
            .content
            .members
            .contains_key(artifact_path)
    });
    let (bytes, digest) = read_result_artifact_bytes_snapshot_in_generation(
        artifact_dir,
        artifact_path,
        generation_for_artifact,
        MAX_RESULT_ARTIFACT_BYTES,
    )?
    .ok_or_else(result_owner_mismatch)?;
    result_artifact_stage_id_with_identity(
        artifact_dir,
        artifact_path,
        captured_run_id,
        stage_records,
        generation,
        &digest,
        bytes.len() as u64,
    )
}

fn result_artifact_stage_id_with_identity(
    artifact_dir: &Path,
    artifact_path: &str,
    captured_run_id: &str,
    stage_records: &[StageExecutionRecord],
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
    source_digest: &str,
    source_byte_length: u64,
) -> Result<String, ApiError> {
    // A publication's producer owns only an exact member. Legacy artifacts
    // need one unambiguous stage reference; active stage and payload fields do
    // not supply ownership. The exact source snapshot identity also prevents a
    // same-named artifact from an older sibling stage from claiming ownership.
    let artifact_relative = sanitize_artifact_relative_path(artifact_path)?;
    if let Some(generation) = generation.filter(|generation| generation.is_immutable()) {
        let Some(member) = generation.commit.content.members.get(artifact_path) else {
            ensure_generation_capture_current(artifact_dir, Some(generation))?;
            return Ok("stage:analysis".to_string());
        };
        if member.sha256 != source_digest || member.byte_length != source_byte_length {
            return Err(result_owner_mismatch());
        }
        validate_generation_producer(Some(generation), Some(captured_run_id), None)?;
        let stage_id = generation
            .commit
            .content
            .producer
            .as_ref()
            .map(|producer| producer.stage_id.clone())
            .unwrap_or_else(|| "stage:analysis".to_string());
        ensure_generation_capture_current(artifact_dir, Some(generation))?;
        return Ok(stage_id);
    }
    let canonical_root = artifact_dir
        .canonicalize()
        .map_err(|_| result_owner_mismatch())?;
    let canonical_artifact = canonical_root
        .join(&artifact_relative)
        .canonicalize()
        .map_err(|_| result_owner_mismatch())?;
    if !canonical_artifact.starts_with(&canonical_root) || !canonical_artifact.is_file() {
        return Err(result_owner_mismatch());
    }

    let producer = generation
        .filter(|generation| {
            generation
                .commit
                .content
                .members
                .contains_key(artifact_path)
        })
        .and_then(|generation| generation.commit.content.producer.as_ref());
    if producer.is_some_and(|producer| {
        producer.run_id.as_str() != captured_run_id || producer.stage_id.trim().is_empty()
    }) {
        return Err(result_owner_mismatch());
    }

    let mut reference_owners = Vec::new();
    for stage in stage_records {
        let mut stage_matches = false;
        for reference in &stage.artifact_refs {
            if result_stage_ref_covers_artifact(
                &canonical_root,
                &artifact_relative,
                &canonical_artifact,
                reference,
                source_digest,
                source_byte_length,
            ) {
                stage_matches = true;
                break;
            }
        }
        if stage_matches {
            let Some(stage_id) = stage
                .stage_id
                .as_deref()
                .filter(|stage_id| !stage_id.trim().is_empty())
            else {
                return Err(result_owner_mismatch());
            };
            reference_owners.push(stage_id);
        }
    }
    if reference_owners.len() > 1 {
        return Err(result_owner_mismatch());
    }
    let reference_owner = reference_owners.first().copied();

    if let Some(producer) = producer {
        if reference_owner.is_some_and(|stage_id| stage_id != producer.stage_id.as_str()) {
            return Err(result_owner_mismatch());
        }
        return Ok(producer.stage_id.clone());
    }

    Ok(reference_owner
        .unwrap_or("stage:analysis")
        .to_string())
}

fn result_stage_ref_covers_artifact(
    canonical_root: &Path,
    artifact_relative: &Path,
    canonical_artifact: &Path,
    raw_reference: &str,
    source_digest: &str,
    source_byte_length: u64,
) -> bool {
    let raw_path = Path::new(raw_reference);
    let is_absolute = raw_path.is_absolute();
    let candidate = if is_absolute {
        let Ok(candidate) = raw_path.canonicalize() else {
            return false;
        };
        candidate
    } else {
        let Ok(relative) = sanitize_artifact_relative_path(raw_reference) else {
            return false;
        };
        let Ok(candidate) = canonical_root.join(relative).canonicalize() else {
            return false;
        };
        candidate
    };

    let canonical_parent = canonical_root.parent().unwrap_or(canonical_root);
    let allowed = if is_absolute {
        candidate.starts_with(canonical_root)
            || (candidate != canonical_parent && candidate.starts_with(canonical_parent))
    } else {
        candidate.starts_with(canonical_root)
    };
    if !allowed {
        return false;
    }

    if candidate.is_file() {
        if candidate == canonical_artifact {
            return true;
        }
        return is_absolute
            && result_stage_ref_is_legal_sibling(canonical_root, &candidate)
            && candidate
                .strip_prefix(canonical_parent)
                .is_ok_and(|relative| relative.ends_with(artifact_relative))
            && result_stage_ref_matches_snapshot(
                &candidate,
                source_digest,
                source_byte_length,
            );
    }

    if !candidate.is_dir() {
        return false;
    }
    if canonical_artifact.starts_with(&candidate) {
        return true;
    }
    let Ok(expected_artifact) = candidate.join(artifact_relative).canonicalize() else {
        return false;
    };
    if !expected_artifact.starts_with(&candidate) || !expected_artifact.is_file() {
        return false;
    }
    expected_artifact == canonical_artifact
        || (result_stage_ref_is_legal_sibling(canonical_root, &candidate)
            && result_stage_ref_matches_snapshot(
                &expected_artifact,
                source_digest,
                source_byte_length,
            ))
}

fn result_stage_ref_is_legal_sibling(canonical_root: &Path, candidate: &Path) -> bool {
    let canonical_parent = canonical_root.parent().unwrap_or(canonical_root);
    candidate != canonical_parent
        && !candidate.starts_with(canonical_root)
        && candidate.starts_with(canonical_parent)
}

fn result_stage_ref_matches_snapshot(
    candidate: &Path,
    source_digest: &str,
    source_byte_length: u64,
) -> bool {
    if source_byte_length > MAX_RESULT_ARTIFACT_BYTES {
        return false;
    }
    let Ok(file) = std::fs::File::open(candidate) else {
        return false;
    };
    let Ok(metadata) = file.metadata() else {
        return false;
    };
    if !metadata.is_file() || metadata.len() != source_byte_length {
        return false;
    }
    let Ok(bytes) = read_result_artifact_bytes(
        file,
        candidate.to_string_lossy().as_ref(),
        MAX_RESULT_ARTIFACT_BYTES,
    ) else {
        return false;
    };
    bytes.len() as u64 == source_byte_length
        && format!("sha256:{:x}", Sha256::digest(&bytes)) == source_digest
}

fn result_owner_mismatch() -> ApiError {
    ApiError::conflict("frequency_domain_artifact_generation_owner_mismatch")
}

fn ensure_run(collection: &ResultIndexCollection, requested_run_id: &str) -> Result<(), ApiError> {
    if requested_run_id == collection.run_id
        || requested_run_id == "run:current"
        || requested_run_id == "current"
    {
        Ok(())
    } else {
        Err(ApiError::not_found(format!(
            "RESULT_RUN_NOT_FOUND: run '{requested_run_id}' is not the active result run"
        )))
    }
}

fn find_dataset<'a>(
    collection: &'a ResultIndexCollection,
    dataset_id: &str,
) -> Result<&'a ResultDatasetIndex, ApiError> {
    collection
        .datasets
        .iter()
        .find(|dataset| dataset.manifest.dataset_id == dataset_id)
        .ok_or_else(|| {
            ApiError::not_found(format!(
                "RESULT_DATASET_NOT_FOUND: dataset '{dataset_id}' was not found"
            ))
        })
}

fn build_field_sweep_index(
    payload: FrequencyDomainFieldSweepArtifactPayload,
    source_digest: String,
    run_id: &str,
    stage_id: &str,
    generation_id: Option<&str>,
) -> Result<ResultDatasetIndex, ApiError> {
    // The caller resolves stage ownership from the captured artifact owner;
    // the payload's legacy stage_id is descriptive data, not authority.
    let dataset_id = format!("result:{run_id}:{stage_id}:modal-eigen-field-sweep");
    let source_revision = payload
        .source_revision
        .clone()
        .or(payload.revision.clone())
        .unwrap_or_else(|| source_digest.clone());
    let root_status = declared_status(
        payload.status.as_deref(),
        payload.complete,
        payload.interrupted.unwrap_or(false),
    );
    let axis = payload
        .scan_axis
        .clone()
        .map(|axis| {
            axis_resource(
                "bias-field",
                "outer_sweep",
                "vector3",
                axis.coordinate,
                axis.unit,
                axis.display_conversions
                    .iter()
                    .map(|conversion| conversion.unit.clone())
                    .collect(),
                axis.display_conversions
                    .iter()
                    .map(|conversion| AnalysisResultAxisProjection {
                        projection_id: conversion.name.clone(),
                        label: conversion.name.clone(),
                        unit: conversion.unit.clone(),
                        operation: "scale_vector_component_or_magnitude".to_string(),
                    })
                    .collect(),
            )
        })
        .unwrap_or_else(|| {
            axis_resource(
                "bias-field",
                "outer_sweep",
                "vector3",
                "bias_field_a_per_m".to_string(),
                "A/m".to_string(),
                vec!["T".to_string()],
                vec![AnalysisResultAxisProjection {
                    projection_id: "mu0_H".to_string(),
                    label: "mu0 H".to_string(),
                    unit: "T".to_string(),
                    operation: "scale_vector_component_or_magnitude".to_string(),
                }],
            )
        });
    let raw_samples = payload.samples.unwrap_or_default();
    let mut samples = Vec::with_capacity(raw_samples.len());
    let mut items = Vec::new();
    let mut axis_values = Vec::with_capacity(raw_samples.len());
    let mut invalid = false;
    for sample in raw_samples {
        let Some(sample_id) = sample.sample_id.clone() else {
            invalid = true;
            continue;
        };
        let sample_completeness = declared_status(sample.status.as_deref(), None, false);
        let sample_status = status_facets(
            &sample_completeness,
            "published",
            &sample_completeness,
            "unvalidated",
            (sample_completeness == "partial").then_some("sample_artifact_incomplete"),
            None,
        );
        let sample_revision = sample
            .linearization_state_sha256
            .clone()
            .or(sample.equilibrium_artifact_sha256.clone())
            .unwrap_or_else(|| source_revision.clone());
        let sample_label = bias_field_label(sample.bias_field_mu0_t);
        let coordinates = vec![AnalysisResultCoordinateResource {
            axis_id: "bias-field".to_string(),
            token: sample_id.clone(),
            scalar_si: None,
            vector3_si: sample.bias_field_a_per_m,
            category: None,
            entity_ref: None,
            label: Some(sample_label.clone()),
        }];
        axis_values.push(AnalysisResultAxisValueResource {
            token: sample_id.clone(),
            scalar_si: None,
            vector3_si: sample.bias_field_a_per_m,
            category: None,
            entity_ref: None,
            label: Some(sample_label),
            status: sample_status.completeness.clone(),
        });
        let mesh_ref = sample.topology.as_ref().and_then(result_mesh_ref);
        let sample_modes = sample.modes.unwrap_or_default();
        let mut sample_item_count = 0_u64;
        for mode in sample_modes {
            if mode.sample_id != sample_id {
                invalid = true;
                continue;
            }
            let item = field_sweep_item_with_generation(
                run_id,
                &dataset_id,
                &sample_id,
                &source_revision,
                mode,
                mesh_ref.clone(),
                generation_id,
            );
            sample_item_count += 1;
            items.push(item);
        }
        let branch_count = sample
            .branch_ids
            .as_ref()
            .map(|branches| branches.len() as u64);
        samples.push(AnalysisResultSampleIndexEntry {
            sample_id: sample_id.clone(),
            sample_index: sample.sample_index,
            coordinates,
            status: sample_status,
            item_count: sample_item_count,
            branch_count,
            source_revision: sample_revision,
            equilibrium_ref: sample.equilibrium_artifact_sha256.map(|revision| {
                AnalysisResultSourceArtifactRef {
                    artifact: "eigen/equilibrium".to_string(),
                    revision,
                    relation: "sample_equilibrium".to_string(),
                }
            }),
            linearization_ref: sample.linearization_state_sha256.map(|revision| {
                AnalysisResultSourceArtifactRef {
                    artifact: "eigen/linearization".to_string(),
                    revision,
                    relation: "sample_linearization".to_string(),
                }
            }),
            mesh_ref,
            items_resource: items_path(run_id, &dataset_id, &sample_id),
        });
    }
    let axis = finalize_axis(axis, axis_values.clone(), samples.len());
    let mut source_artifacts = vec![AnalysisResultSourceArtifactRef {
        artifact: "eigen/field_sweep.v1.json".to_string(),
        revision: source_digest,
        relation: "adapter_source".to_string(),
    }];
    if let Some(source) = payload.source {
        source_artifacts.push(AnalysisResultSourceArtifactRef {
            artifact: source.artifact,
            revision: source.revision,
            relation: "source_spectrum".to_string(),
        });
    }
    for reference in payload.cross_artifact_refs.unwrap_or_default() {
        source_artifacts.push(AnalysisResultSourceArtifactRef {
            artifact: reference.artifact,
            revision: reference.revision,
            relation: reference.relation,
        });
    }
    let status = if invalid {
        status_facets(
            "partial",
            "published",
            "partial",
            "unvalidated",
            Some("invalid_sample_or_mode_identity"),
            None,
        )
    } else {
        status_facets(
            &root_status,
            "published",
            &root_status,
            "unvalidated",
            (root_status == "partial").then_some("source_artifact_incomplete"),
            None,
        )
    };
    let dataset_revision = derived_dataset_revision(
        &dataset_id,
        &source_revision,
        std::slice::from_ref(&axis),
        &source_artifacts,
    );
    let projections = build_modal_projections(
        run_id,
        &dataset_id,
        &dataset_revision,
        &axis,
        &samples,
        &items,
        &status,
    );
    let manifest = build_manifest(
        dataset_id,
        dataset_revision,
        run_id,
        stage_id,
        AnalysisResultProductKind::ModalEigen,
        "Modal eigen field sweep",
        Some("Validated adapter over eigen/field_sweep.v1 and its source artifacts"),
        status,
        source_artifacts,
        vec![axis],
        vec![AnalysisResultItemKind::EigenMode],
        &projections,
        &samples,
        &items,
        "shared_across_dataset",
        payload
            .units
            .as_ref()
            .map(|units| units.bias_field_display.as_str())
            .unwrap_or("T"),
    );
    Ok(ResultDatasetIndex {
        manifest,
        samples,
        items,
        axis_values: BTreeMap::from([(String::from("bias-field"), axis_values)]),
        projections,
    })
}

fn modal_field_vector_resource_key(field_id: Option<&str>) -> Option<String> {
    let field_id = field_id.filter(|id| !id.trim().is_empty())?;
    Some(format!(
        "/v2/sessions/current/data/fields/{}/samples/vector?phase_rad=0&view=phase_rotated_real",
        encode_path_segment(field_id),
    ))
}

fn bind_field_resource_key_to_generation(
    resource_key: &str,
    generation_id: Option<&str>,
) -> String {
    let Some(generation_id) = generation_id else {
        // Preserve legacy resource keys when there is no captured generation.
        return resource_key.to_string();
    };

    let (resource, fragment) = resource_key
        .split_once('#')
        .map_or((resource_key, ""), |(resource, _fragment)| {
            (resource, &resource_key[resource.len()..])
        });
    let (path, query) = resource
        .split_once('?')
        .map_or((resource, None), |(path, query)| (path, Some(query)));
    let query_parts = query
        .into_iter()
        .flat_map(|query| query.split('&'))
        .filter(|part| !is_artifact_generation_query_parameter(part))
        .collect::<Vec<_>>();
    let mut query = query_parts.join("&");
    if !query.is_empty() {
        query.push('&');
    }
    query.push_str("expected_artifact_generation_id=");
    query.push_str(generation_id);
    format!("{path}?{query}{fragment}")
}

fn is_artifact_generation_query_parameter(part: &str) -> bool {
    let name = part.split_once('=').map_or(part, |(name, _)| name);
    let bytes = name.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                decoded.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                let Some(high) = hex_digit(bytes[index + 1]) else {
                    return false;
                };
                let Some(low) = hex_digit(bytes[index + 2]) else {
                    return false;
                };
                decoded.push((high << 4) | low);
                index += 3;
            }
            b'%' => return false,
            byte => {
                decoded.push(byte);
                index += 1;
            }
        }
    }
    decoded == b"expected_artifact_generation_id"
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
fn field_sweep_item(
    run_id: &str,
    dataset_id: &str,
    sample_id: &str,
    dataset_source_revision: &str,
    mode: FrequencyDomainFieldSweepModePayload,
    mesh_ref: Option<AnalysisResultMeshRef>,
) -> AnalysisResultSpectralItemSummary {
    field_sweep_item_with_generation(
        run_id,
        dataset_id,
        sample_id,
        dataset_source_revision,
        mode,
        mesh_ref,
        None,
    )
}

fn field_sweep_item_with_generation(
    run_id: &str,
    dataset_id: &str,
    sample_id: &str,
    dataset_source_revision: &str,
    mode: FrequencyDomainFieldSweepModePayload,
    mesh_ref: Option<AnalysisResultMeshRef>,
    generation_id: Option<&str>,
) -> AnalysisResultSpectralItemSummary {
    // Derive transport only in the result projection, preserving the hashed source payload.
    let field_resource_key = mode.mode_field_resource_key.as_ref()
        .filter(|key| !key.trim().is_empty())
        .map(|key| bind_field_resource_key_to_generation(key, generation_id))
        .or_else(|| {
            mode.mode_artifact_path.as_deref().filter(|path| !path.trim().is_empty())?;
            modal_field_vector_resource_key(mode.mode_field_id.as_deref())
                .map(|key| bind_field_resource_key_to_generation(&key, generation_id))
        });
    let field_ready = mode.mode_field_available != Some(false)
        && mode.field_status.as_deref() == Some("ready")
        && mode
            .mode_field_id
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty())
        && field_resource_key.is_some()
        && mesh_ref.is_some();
    let field_reason = if field_ready {
        None
    } else if mode.field_status.as_deref() == Some("ready") && mesh_ref.is_none() {
        Some("field_mesh_identity_not_published")
    } else {
        Some("field_payload_not_published")
    };
    let item_id = mode.mode_id.clone();
    let item_status = if mode.source_revision != dataset_source_revision {
        "stale"
    } else {
        mode.status.as_str()
    };
    AnalysisResultSpectralItemSummary {
        item_id: item_id.clone(),
        item_kind: AnalysisResultItemKind::EigenMode,
        sample_id: sample_id.to_string(),
        display_index: Some(mode.raw_mode_index),
        frequency_hz: Some(mode.frequency_hz),
        wavevector_kf: None,
        branch_id: mode.branch_id.map(|branch| branch.to_string()),
        status: status_facets(
            item_status,
            "published",
            if field_ready {
                "ready"
            } else {
                "spectrum_only"
            },
            "unvalidated",
            field_reason,
            None,
        ),
        quality: AnalysisResultQualitySummary {
            residual_relative_l2: mode.residual_relative_l2,
            tracking_score: None,
            qualification: "unvalidated".to_string(),
        },
        field_ref: field_ready.then(|| AnalysisResultFieldRef {
            field_id: mode.mode_field_id.unwrap_or_default(),
            field_revision: mode.source_revision.clone(),
            resource_key: field_resource_key.unwrap_or_default(),
            status: "ready".to_string(),
            quantity_id: Some("m".to_string()),
            representation: Some("complex-vector-xyz".to_string()),
            mesh_ref,
        }),
        detail_resource: item_path(run_id, dataset_id, sample_id, &item_id),
        source_revision: mode.source_revision,
        relations: Vec::new(),
    }
}

fn result_mesh_ref(
    topology: &FrequencyDomainFieldSweepTopologyPayload,
) -> Option<AnalysisResultMeshRef> {
    let mesh_id = topology.mesh_id.trim();
    let mesh_revision = topology.topology_revision.trim();
    let topology_fingerprint = topology.topology_fingerprint.as_deref()?.trim();
    if mesh_id.is_empty()
        || mesh_id == "topology:not_provided"
        || mesh_id == "topology:inconsistent"
        || mesh_revision.is_empty()
        || mesh_revision == "topology:not_provided"
        || mesh_revision == "topology:inconsistent"
        || topology_fingerprint.is_empty()
    {
        return None;
    }
    Some(AnalysisResultMeshRef {
        mesh_id: mesh_id.to_string(),
        mesh_revision: Some(mesh_revision.to_string()),
        topology_fingerprint: Some(topology_fingerprint.to_string()),
    })
}

#[cfg(test)]
fn build_spectrum_v3_index(
    payload: FrequencyDomainSpectrumV3ArtifactPayload,
    source_digest: String,
    run_id: &str,
    stage_id: &str,
    scope_metadata: SpectrumOutputScopeMetadata,
) -> Result<ResultDatasetIndex, ApiError> {
    build_spectrum_v3_index_with_generation(
        payload,
        source_digest,
        run_id,
        stage_id,
        scope_metadata,
        None,
    )
}

fn build_spectrum_v3_index_with_generation(
    payload: FrequencyDomainSpectrumV3ArtifactPayload,
    source_digest: String,
    run_id: &str,
    stage_id: &str,
    scope_metadata: SpectrumOutputScopeMetadata,
    generation_id: Option<&str>,
) -> Result<ResultDatasetIndex, ApiError> {
    let dataset_id = format!("result:{run_id}:{stage_id}:modal-eigen-spectrum");
    let source_revision = source_digest.clone();
    let mut samples = Vec::new();
    let mut items = Vec::new();
    let mut axis_values = BTreeMap::new();
    let mut k_values = Vec::new();
    for sample in payload.samples {
        let coordinates = spectrum_sample_coordinates(&sample.sample_id, &sample.extra);
        if let Some(coordinate) = coordinates.first() {
            if coordinate.axis_id == "wavevector" {
                k_values.push(AnalysisResultAxisValueResource {
                    token: coordinate.token.clone(),
                    scalar_si: None,
                    vector3_si: coordinate.vector3_si,
                    category: None,
                    entity_ref: None,
                    label: coordinate.label.clone(),
                    status: "ready".to_string(),
                });
            }
        }
        let sample_id = sample.sample_id.clone();
        let mesh_ref = None;
        for mode in sample.modes {
            items.push(spectrum_v3_item_with_generation(
                run_id,
                &dataset_id,
                &sample_id,
                &source_revision,
                mode,
                mesh_ref.clone(),
                generation_id,
            ));
        }
        samples.push(AnalysisResultSampleIndexEntry {
            sample_id: sample_id.clone(),
            sample_index: Some(sample.sample_index),
            coordinates,
            status: status_facets("ready", "published", "ready", "unvalidated", None, None),
            item_count: items
                .iter()
                .filter(|item| item.sample_id == sample_id)
                .count() as u64,
            branch_count: None,
            source_revision: source_revision.clone(),
            equilibrium_ref: None,
            linearization_ref: None,
            mesh_ref,
            items_resource: items_path(run_id, &dataset_id, &sample_id),
        });
    }
    let axes = if k_values.is_empty() {
        Vec::new()
    } else {
        let axis = finalize_axis(
            axis_resource(
                "wavevector",
                "wavevector",
                "vector3",
                "wavevector_kf".to_string(),
                "rad/m".to_string(),
                vec!["rad/m".to_string()],
                Vec::new(),
            ),
            k_values.clone(),
            samples.len(),
        );
        axis_values.insert("wavevector".to_string(), k_values);
        vec![axis]
    };
    let status = status_facets(
        if payload.solve_succeeded == Some(false) {
            "partial"
        } else {
            "ready"
        },
        "published",
        if payload.solve_succeeded == Some(false) {
            "partial"
        } else {
            "ready"
        },
        "unvalidated",
        None,
        None,
    );
    let mut source_artifacts = vec![AnalysisResultSourceArtifactRef {
        artifact: "eigen/spectrum.v3.json".to_string(),
        revision: source_digest.clone(),
        relation: "adapter_source".to_string(),
    }];
    if let Some(manifest_digest) = scope_metadata.source_manifest_digest.as_ref() {
        source_artifacts.push(AnalysisResultSourceArtifactRef {
            artifact: "frequency_domain/manifest.v1.json".to_string(),
            revision: manifest_digest.clone(),
            relation: "requested_output_scopes".to_string(),
        });
    }
    let dataset_revision =
        derived_dataset_revision(&dataset_id, &source_revision, &axes, &source_artifacts);
    let projections = build_modal_projections(
        run_id,
        &dataset_id,
        &dataset_revision,
        &axes.first().cloned().unwrap_or_else(|| {
            axis_resource(
                "frequency",
                "spectral",
                "scalar",
                "frequency_hz".to_string(),
                "Hz".to_string(),
                vec!["Hz".to_string()],
                Vec::new(),
            )
        }),
        &samples,
        &items,
        &status,
    );
    let mut manifest = build_manifest(
        dataset_id,
        dataset_revision,
        run_id,
        stage_id,
        AnalysisResultProductKind::ModalEigen,
        "Modal eigen spectrum",
        Some("Validated adapter over eigen/spectrum.v3"),
        status,
        source_artifacts,
        axes,
        vec![AnalysisResultItemKind::EigenMode],
        &projections,
        &samples,
        &items,
        "shared_across_dataset",
        "Hz",
    );
    manifest.spectrum_output_scopes = scope_metadata.requested_scopes;
    Ok(ResultDatasetIndex {
        manifest,
        samples,
        items,
        axis_values,
        projections,
    })
}

fn build_spectrum_v2_index(
    payload: FrequencyDomainSpectrumArtifactPayload,
    source_digest: String,
    run_id: &str,
    stage_id: &str,
    scope_metadata: SpectrumOutputScopeMetadata,
) -> Result<ResultDatasetIndex, ApiError> {
    let dataset_id = format!("result:{run_id}:{stage_id}:modal-eigen-spectrum");
    let source_revision = source_digest.clone();
    let mut samples = Vec::new();
    let mut items = Vec::new();
    for sample in payload.samples {
        let sample_id = sample
            .sample_id
            .clone()
            .unwrap_or_else(|| format!("legacy-sample-{:04}", sample.sample_index.unwrap_or(0)));
        for mode in sample.modes.unwrap_or_default() {
            items.push(spectrum_v2_item(
                run_id,
                &dataset_id,
                &sample_id,
                &source_revision,
                mode,
            ));
        }
        samples.push(AnalysisResultSampleIndexEntry {
            sample_id: sample_id.clone(),
            sample_index: sample.sample_index,
            coordinates: Vec::new(),
            status: status_facets(
                "partial",
                "published",
                "partial",
                "legacy",
                Some("legacy_spectrum_v2_without_typed_coordinates"),
                None,
            ),
            item_count: items
                .iter()
                .filter(|item| item.sample_id == sample_id)
                .count() as u64,
            branch_count: None,
            source_revision: source_revision.clone(),
            equilibrium_ref: None,
            linearization_ref: None,
            mesh_ref: None,
            items_resource: items_path(run_id, &dataset_id, &sample_id),
        });
    }
    let status = status_facets(
        "partial",
        "published",
        "partial",
        "legacy",
        Some("legacy_spectrum_v2"),
        None,
    );
    let mut source_artifacts = vec![AnalysisResultSourceArtifactRef {
        artifact: "eigen/spectrum.v2.json".to_string(),
        revision: source_digest,
        relation: "adapter_source".to_string(),
    }];
    if let Some(manifest_digest) = scope_metadata.source_manifest_digest.as_ref() {
        source_artifacts.push(AnalysisResultSourceArtifactRef {
            artifact: "frequency_domain/manifest.v1.json".to_string(),
            revision: manifest_digest.clone(),
            relation: "requested_output_scopes".to_string(),
        });
    }
    let dataset_revision =
        derived_dataset_revision(&dataset_id, &source_revision, &[], &source_artifacts);
    let projections = BTreeMap::new();
    let mut manifest = build_manifest(
        dataset_id,
        dataset_revision,
        run_id,
        stage_id,
        AnalysisResultProductKind::ModalEigen,
        "Modal eigen spectrum (legacy)",
        Some("Legacy adapter; typed coordinate metadata is unavailable"),
        status,
        source_artifacts,
        Vec::new(),
        vec![AnalysisResultItemKind::EigenMode],
        &projections,
        &samples,
        &items,
        "shared_across_dataset",
        "Hz",
    );
    manifest.spectrum_output_scopes = scope_metadata.requested_scopes;
    Ok(ResultDatasetIndex {
        manifest,
        samples,
        items,
        axis_values: BTreeMap::new(),
        projections,
    })
}

fn build_response_index(
    payload: FrequencyDomainResponseSweepArtifactPayload,
    source_digest: String,
    run_id: &str,
    stage_id: &str,
    source_artifact: &str,
) -> Result<ResultDatasetIndex, ApiError> {
    let dataset_id = format!("result:{run_id}:{stage_id}:driven-response");
    let source_revision = source_digest.clone();
    let mut items = Vec::new();
    let mut amplitudes = Vec::new();
    let sample_id = "response-sample-0000".to_string();
    for point in payload.points.unwrap_or_default() {
        let amplitude = (payload.schema_version == "magnetic_response_sweep.v3")
            .then(|| point.extra.0.get("response_amplitude")?.as_f64())
            .flatten()
            .filter(|value| value.is_finite() && *value >= 0.0);
        amplitudes.push(amplitude);
        items.push(response_item(
            run_id,
            &dataset_id,
            &sample_id,
            &source_revision,
            point,
        ));
    }
    let sample = AnalysisResultSampleIndexEntry {
        sample_id: sample_id.clone(),
        sample_index: Some(0),
        coordinates: Vec::new(),
        status: status_facets(
            "partial",
            "published",
            "partial",
            "legacy",
            Some("outer_sweep_coordinates_not_typed"),
            None,
        ),
        item_count: items.len() as u64,
        branch_count: None,
        source_revision: source_revision.clone(),
        equilibrium_ref: None,
        linearization_ref: None,
        mesh_ref: None,
        items_resource: items_path(run_id, &dataset_id, &sample_id),
    };
    let axis = axis_resource(
        "drive-frequency",
        "spectral",
        "scalar",
        "frequency_hz".to_string(),
        "Hz".to_string(),
        vec!["GHz".to_string()],
        Vec::new(),
    );
    let values = items
        .iter()
        .filter_map(|item| {
            item.frequency_hz
                .map(|frequency| AnalysisResultAxisValueResource {
                    token: item.item_id.clone(),
                    scalar_si: Some(frequency),
                    vector3_si: None,
                    category: None,
                    entity_ref: None,
                    label: Some(format_frequency(frequency)),
                    status: item.status.completeness.clone(),
                })
        })
        .collect::<Vec<_>>();
    let axes = vec![finalize_axis(axis, values.clone(), 1)];
    let status = declared_status(
        payload.status.as_deref(),
        payload.complete,
        payload.interrupted.unwrap_or(false),
    );
    let status = status_facets(
        &status,
        "published",
        &status,
        "legacy",
        Some("response_outer_sweep_not_typed"),
        None,
    );
    let source_artifacts = vec![AnalysisResultSourceArtifactRef {
        artifact: source_artifact.to_string(),
        revision: source_digest,
        relation: "adapter_source".to_string(),
    }];
    let dataset_revision =
        derived_dataset_revision(&dataset_id, &source_revision, &axes, &source_artifacts);
    let projections = build_response_projection(
        run_id,
        &dataset_id,
        &dataset_revision,
        &items,
        &amplitudes,
        &status,
    );
    let manifest = build_manifest(
        dataset_id,
        dataset_revision,
        run_id,
        stage_id,
        AnalysisResultProductKind::DrivenResponse,
        "Driven response frequency sweep",
        Some(
            "Typed frequency-point adapter; outer coordinates remain unavailable until response metadata is published",
        ),
        status,
        source_artifacts,
        axes,
        vec![AnalysisResultItemKind::DrivenFrequencyPoint],
        &projections,
        &[sample.clone()],
        &items,
        "shared_across_dataset",
        "Hz",
    );
    Ok(ResultDatasetIndex {
        manifest,
        samples: vec![sample],
        items,
        axis_values: BTreeMap::from([(String::from("drive-frequency"), values)]),
        projections,
    })
}

fn resolved_hysteresis_source_artifact_ref(
    artifact_dir: &Path,
    resolved_path: &Path,
) -> Result<String, ApiError> {
    // The stage resolver accepts absolute stage refs under this same parent run root.
    let run_root = artifact_dir.parent().unwrap_or(artifact_dir);
    let relative_path = resolved_path.strip_prefix(run_root).map_err(|_| {
        ApiError::internal("resolved hysteresis artifact path is outside the active run root")
    })?;
    let relative_path = relative_path
        .to_str()
        .ok_or_else(|| ApiError::internal("resolved hysteresis artifact path is not valid UTF-8"))?
        .replace('\\', "/");
    let sanitized_path = sanitize_artifact_relative_path(&relative_path)?;
    let sanitized_path = sanitized_path.to_str().ok_or_else(|| {
        ApiError::internal("sanitized hysteresis artifact path is not valid UTF-8")
    })?;
    Ok(sanitized_path.replace('\\', "/"))
}

/// Hysteresis loops publish their applied-field sweep as an outer axis. The
/// magnetization points stay on the dedicated hysteresis resources, so the
/// dataset carries no spectral items.
fn build_hysteresis_index(
    points: &[HysteresisPointSchema],
    source_digest: String,
    source_artifact: &str,
    run_id: &str,
    stage_id: &str,
    stage_lifecycle: Option<StageLifecycleState>,
) -> ResultDatasetIndex {
    const MU0: f64 = 4.0e-7 * std::f64::consts::PI;
    let dataset_id = format!("result:{run_id}:{stage_id}:hysteresis-loop");
    let sample_id = "hysteresis-sample-0000".to_string();
    let values = points
        .iter()
        .map(|point| {
            let field_si = point.field_value_m_t * 1.0e-3 / MU0;
            AnalysisResultAxisValueResource {
                token: format!("point-{:05}", point.point_id),
                scalar_si: Some(field_si),
                vector3_si: point.field_vector_a_per_m,
                category: point.branch_id.clone(),
                entity_ref: None,
                label: Some(format!("{:.3} mT", point.field_value_m_t)),
                status: point.status.clone(),
            }
        })
        .collect::<Vec<_>>();
    let mut axis = axis_resource(
        "applied-field",
        "outer_sweep",
        "scalar",
        "applied_field_a_per_m".to_string(),
        "A/m".to_string(),
        vec!["mT".to_string()],
        Vec::new(),
    );
    axis.label = "Applied field".to_string();
    let axes = vec![finalize_axis(axis, values.clone(), 0)];
    let status = hysteresis_dataset_status(points, stage_lifecycle);
    let sample = AnalysisResultSampleIndexEntry {
        sample_id: sample_id.clone(),
        sample_index: Some(0),
        coordinates: Vec::new(),
        status: status.clone(),
        item_count: 0,
        branch_count: None,
        source_revision: source_digest.clone(),
        equilibrium_ref: None,
        linearization_ref: None,
        mesh_ref: None,
        items_resource: items_path(run_id, &dataset_id, &sample_id),
    };
    let source_artifacts = vec![AnalysisResultSourceArtifactRef {
        artifact: source_artifact.to_string(),
        revision: source_digest.clone(),
        relation: "adapter_source".to_string(),
    }];
    let dataset_revision = derived_hysteresis_dataset_revision(
        &dataset_id,
        &source_digest,
        &axes,
        &source_artifacts,
        stage_lifecycle,
    );
    let projections = BTreeMap::new();
    let mut manifest = build_manifest(
        dataset_id,
        dataset_revision,
        run_id,
        stage_id,
        AnalysisResultProductKind::HysteresisLoop,
        "Hysteresis loop",
        Some("Quasi-static applied-field sweep; M(H) points are served by the hysteresis resources"),
        status,
        source_artifacts,
        axes,
        Vec::new(),
        &projections,
        &[sample.clone()],
        &[],
        "shared_across_dataset",
        "A/m",
    );
    manifest.capabilities.item_paging = false;
    ResultDatasetIndex {
        manifest,
        samples: vec![sample],
        items: Vec::new(),
        axis_values: BTreeMap::from([(String::from("applied-field"), values)]),
        projections,
    }
}

fn hysteresis_dataset_status(
    points: &[HysteresisPointSchema],
    stage_lifecycle: Option<StageLifecycleState>,
) -> AnalysisResultStatusFacets {
    let complete = stage_lifecycle == Some(StageLifecycleState::Completed)
        && has_complete_hysteresis_data(points);
    let reason_code = if complete {
        None
    } else {
        Some(match stage_lifecycle {
            Some(StageLifecycleState::Completed) => "hysteresis_artifact_incomplete",
            Some(StageLifecycleState::Failed) => "hysteresis_stage_failed",
            Some(StageLifecycleState::Cancelled) => "hysteresis_stage_cancelled",
            Some(StageLifecycleState::Stopped) => "hysteresis_stage_stopped",
            Some(
                StageLifecycleState::Pending
                | StageLifecycleState::Running
                | StageLifecycleState::Paused,
            ) => {
                "hysteresis_stage_nonterminal"
            }
            Some(StageLifecycleState::Skipped) => "hysteresis_stage_skipped",
            Some(StageLifecycleState::Unknown) | None => "hysteresis_stage_lifecycle_unknown",
        })
    };
    status_facets(
        "ready",
        stage_lifecycle
            .map(StageLifecycleState::as_str)
            .unwrap_or("unknown"),
        if complete { "complete" } else { "partial" },
        "legacy",
        reason_code,
        None,
    )
}

fn has_complete_hysteresis_data(points: &[HysteresisPointSchema]) -> bool {
    if points.is_empty() {
        return false;
    }

    let mut point_ids = BTreeSet::new();
    points.iter().all(|point| {
        let point_status_is_complete = is_completed_hysteresis_point_status(&point.status)
            && point
                .run_status
                .as_deref()
                .map(is_completed_hysteresis_point_status)
                .unwrap_or(true);
        point_ids.insert(point.point_id)
            && point_status_is_complete
            && point.field_value_m_t.is_finite()
            && point.m_parallel.is_finite()
            && point.m_oop.is_finite()
            && point.m_ip.is_finite()
            && point.m_avg.iter().all(|value| value.is_finite())
            && point
                .field_vector_a_per_m
                .as_ref()
                .map(|vector| vector.iter().all(|value| value.is_finite()))
                .unwrap_or(true)
    })
}

fn is_completed_hysteresis_point_status(status: &str) -> bool {
    status.eq_ignore_ascii_case("complete") || status.eq_ignore_ascii_case("completed")
}

fn build_gamma_index(
    payload: SpinWaveGammaResource,
    source_digest: String,
    run_id: &str,
    stage_id: &str,
) -> Result<ResultDatasetIndex, ApiError> {
    let dataset_id = format!("result:{run_id}:{stage_id}:time-domain-spectrum");
    let sample_id = "gamma-spectrum-sample-0000".to_string();
    let provenance = legacy_gamma_provenance(&payload);
    let peaks = &payload.peaks;
    let items = peaks
        .iter()
        .map(|peak| AnalysisResultSpectralItemSummary {
            item_id: format!("legacy:gamma:peak:{}", peak.index),
            item_kind: AnalysisResultItemKind::SpectralFeature,
            sample_id: sample_id.clone(),
            display_index: Some(peak.index as u64),
            frequency_hz: Some(peak.frequency_hz),
            wavevector_kf: None,
            branch_id: None,
            status: status_facets(
                "partial",
                "published",
                "partial",
                "legacy",
                Some("legacy_gamma_feature"),
                None,
            ),
            quality: AnalysisResultQualitySummary {
                residual_relative_l2: None,
                tracking_score: None,
                qualification: "legacy".to_string(),
            },
            field_ref: None,
            detail_resource: item_path(
                run_id,
                &dataset_id,
                &sample_id,
                &format!("legacy:gamma:peak:{}", peak.index),
            ),
            source_revision: source_digest.clone(),
            relations: Vec::new(),
        })
        .collect::<Vec<_>>();
    let sample = AnalysisResultSampleIndexEntry {
        sample_id: sample_id.clone(),
        sample_index: Some(0),
        coordinates: Vec::new(),
        status: status_facets(
            "partial",
            "published",
            "partial",
            "legacy",
            Some("legacy_gamma_schema"),
            None,
        ),
        item_count: items.len() as u64,
        branch_count: None,
        source_revision: source_digest.clone(),
        equilibrium_ref: None,
        linearization_ref: None,
        mesh_ref: None,
        items_resource: items_path(run_id, &dataset_id, &sample_id),
    };
    let axis = axis_resource(
        "frequency",
        "spectral",
        "scalar",
        "frequency_hz".to_string(),
        "Hz".to_string(),
        vec!["GHz".to_string()],
        Vec::new(),
    );
    let values = items
        .iter()
        .filter_map(|item| {
            item.frequency_hz
                .map(|frequency| AnalysisResultAxisValueResource {
                    token: item.item_id.clone(),
                    scalar_si: Some(frequency),
                    vector3_si: None,
                    category: None,
                    entity_ref: None,
                    label: Some(format_frequency(frequency)),
                    status: "partial".to_string(),
                })
        })
        .collect::<Vec<_>>();
    let axes = vec![finalize_axis(axis, values.clone(), 1)];
    let status = status_facets(
        "partial",
        "published",
        "partial",
        "legacy",
        Some("legacy_gamma_adapter"),
        None,
    );
    let source_artifacts = vec![AnalysisResultSourceArtifactRef {
        artifact: "analysis/spin_wave_response.gamma.v1.json".to_string(),
        revision: source_digest.clone(),
        relation: "adapter_source".to_string(),
    }];
    let dataset_revision =
        derived_dataset_revision(&dataset_id, &source_digest, &axes, &source_artifacts);
    let projections =
        build_gamma_projection(run_id, &dataset_id, &dataset_revision, &payload, &status);
    let mut manifest = build_manifest(
        dataset_id,
        dataset_revision,
        run_id,
        stage_id,
        AnalysisResultProductKind::TimeDomainSpectrum,
        "LLG Gamma spectrum",
        Some("Bounded legacy adapter; peaks are spectral features, never eigenmodes"),
        status,
        source_artifacts,
        axes,
        vec![AnalysisResultItemKind::SpectralFeature],
        &projections,
        &[sample.clone()],
        &items,
        "shared_across_dataset",
        "Hz",
    );
    manifest.provenance.extend(provenance);
    Ok(ResultDatasetIndex {
        manifest,
        samples: vec![sample],
        items,
        axis_values: BTreeMap::from([(String::from("frequency"), values)]),
        projections,
    })
}

fn build_gamma_projection(
    run_id: &str,
    dataset_id: &str,
    dataset_revision: &str,
    payload: &SpinWaveGammaResource,
    status: &AnalysisResultStatusFacets,
) -> BTreeMap<String, AnalysisResultProjectionResource> {
    let sample_id = "gamma-spectrum-sample-0000";
    let psd_unit = format!("{}²", payload.trace_unit);
    let response_points = finite_gamma_points(
        &payload.frequency_hz,
        &payload.response_psd,
        sample_id,
        |_| None,
        status,
    );
    let feature_points = payload
        .peaks
        .iter()
        .filter(|peak| peak.frequency_hz.is_finite() && peak.power.is_finite())
        .map(|peak| AnalysisResultProjectionPoint {
            ordinal: peak.index as u64,
            x: Some(peak.frequency_hz),
            y: Some(peak.power),
            value: Some(peak.power),
            sample_id: Some(sample_id.to_string()),
            item_id: Some(format!("legacy:gamma:peak:{}", peak.index)),
            branch_id: None,
            status: status.completeness.clone(),
        })
        .collect::<Vec<_>>();
    let susceptibility_points = payload
        .frequency_hz
        .iter()
        .zip(&payload.susceptibility_abs)
        .enumerate()
        .filter_map(|(index, (frequency, susceptibility))| {
            (frequency.is_finite()
                && susceptibility
                    .as_ref()
                    .is_some_and(|value| value.is_finite()))
            .then(|| {
                let value = *susceptibility
                    .as_ref()
                    .expect("finite susceptibility was checked");
                AnalysisResultProjectionPoint {
                    ordinal: index as u64,
                    x: Some(*frequency),
                    y: Some(value),
                    value: Some(value),
                    sample_id: Some(sample_id.to_string()),
                    item_id: None,
                    branch_id: None,
                    status: status.completeness.clone(),
                }
            })
        })
        .collect::<Vec<_>>();

    BTreeMap::from([
        (
            String::from("response-spectrum"),
            gamma_projection_resource(
                run_id,
                dataset_id,
                dataset_revision,
                "response-spectrum",
                "Frequency",
                "Response PSD",
                "frequency_hz",
                "response_psd",
                &payload.frequency_unit,
                &psd_unit,
                None,
                response_points,
                "response spectrum has no finite frequency_hz/response_psd pairs",
                status,
            ),
        ),
        (
            String::from("spectral-features"),
            gamma_projection_resource(
                run_id,
                dataset_id,
                dataset_revision,
                "spectral-features",
                "Frequency",
                "Spectral power",
                "frequency_hz",
                "response_psd",
                &payload.frequency_unit,
                &psd_unit,
                Some(AnalysisResultItemKind::SpectralFeature),
                feature_points,
                "spectral features contain no finite published peaks",
                status,
            ),
        ),
        (
            String::from("susceptibility"),
            gamma_projection_resource(
                run_id,
                dataset_id,
                dataset_revision,
                "susceptibility",
                "Frequency",
                "Susceptibility",
                "frequency_hz",
                "susceptibility_abs",
                &payload.frequency_unit,
                &payload.susceptibility_unit,
                None,
                susceptibility_points,
                "susceptibility has no finite published values",
                status,
            ),
        ),
    ])
}

fn finite_gamma_points(
    frequencies: &[f64],
    values: &[f64],
    sample_id: &str,
    item_id: impl Fn(usize) -> Option<String>,
    status: &AnalysisResultStatusFacets,
) -> Vec<AnalysisResultProjectionPoint> {
    frequencies
        .iter()
        .zip(values)
        .enumerate()
        .filter_map(|(index, (frequency, value))| {
            (frequency.is_finite() && value.is_finite()).then(|| AnalysisResultProjectionPoint {
                ordinal: index as u64,
                x: Some(*frequency),
                y: Some(*value),
                value: Some(*value),
                sample_id: Some(sample_id.to_string()),
                item_id: item_id(index),
                branch_id: None,
                status: status.completeness.clone(),
            })
        })
        .collect()
}

fn gamma_projection_resource(
    run_id: &str,
    dataset_id: &str,
    dataset_revision: &str,
    projection_id: &str,
    x_label: &str,
    y_label: &str,
    x_mapping: &str,
    y_mapping: &str,
    x_unit: &str,
    y_unit: &str,
    item_kind: Option<AnalysisResultItemKind>,
    points: Vec<AnalysisResultProjectionPoint>,
    empty_reason: &str,
    status: &AnalysisResultStatusFacets,
) -> AnalysisResultProjectionResource {
    let selection_index = points
        .iter()
        .map(|point| AnalysisResultProjectionSelectionEntry {
            ordinal: point.ordinal,
            sample_id: point.sample_id.clone(),
            item_id: point.item_id.clone(),
            item_kind: item_kind.clone().filter(|_| point.item_id.is_some()),
            branch_id: None,
        })
        .collect::<Vec<_>>();
    let projection_revision = digest_json(&(points.clone(), &selection_index));
    AnalysisResultProjectionResource {
        schema_version: ANALYSIS_RESULT_INDEX_SCHEMA_VERSION.to_string(),
        run_id: run_id.to_string(),
        dataset_id: dataset_id.to_string(),
        dataset_revision: dataset_revision.to_string(),
        projection_id: projection_id.to_string(),
        projection_revision,
        axis_labels: BTreeMap::from([
            (String::from("x"), x_label.to_string()),
            (String::from("y"), y_label.to_string()),
        ]),
        axis_mapping: BTreeMap::from([
            (String::from("x"), x_mapping.to_string()),
            (String::from("y"), y_mapping.to_string()),
        ]),
        axis_units: BTreeMap::from([
            (String::from("x"), x_unit.to_string()),
            (String::from("y"), y_unit.to_string()),
        ]),
        fixed_coordinates: Vec::new(),
        series: vec![AnalysisResultProjectionSeries {
            series_id: projection_id.to_string(),
            label: y_label.to_string(),
            points,
        }],
        status: status.clone(),
        unsupported_reason: projection_empty_reason(&selection_index, empty_reason),
        selection_index,
    }
}

fn projection_empty_reason(
    selection_index: &[AnalysisResultProjectionSelectionEntry],
    reason: &str,
) -> Option<String> {
    selection_index.is_empty().then(|| reason.to_string())
}

fn build_dsf_index(
    payload: DynamicStructureFactorResource,
    source_digest: String,
    run_id: &str,
    stage_id: &str,
) -> Result<ResultDatasetIndex, ApiError> {
    let dataset_id = format!("result:{run_id}:{stage_id}:dynamic-structure-factor");
    let sample_id = "dsf-sample-0000".to_string();
    let provenance = legacy_dsf_provenance(&payload);
    let (frequency_indices, wavevector_indices) = dynamic_structure_factor_axis_indices(
        payload.frequency_count,
        payload.wavevector_count,
        MAX_DYNAMIC_STRUCTURE_FACTOR_CELLS,
    );
    let mut items = Vec::new();
    for &frequency_index in &frequency_indices {
        for &wavevector_index in &wavevector_indices {
            let ordinal = (frequency_index * payload.wavevector_count + wavevector_index) as u64;
            let item_id = format!("legacy:dsf:{frequency_index}:{wavevector_index}");
            let invalid_probe = payload
                .invalid_probe_mask
                .get(wavevector_index)
                .copied()
                .unwrap_or(true);
            items.push(AnalysisResultSpectralItemSummary {
                item_id: item_id.clone(),
                item_kind: AnalysisResultItemKind::DsfPoint,
                sample_id: sample_id.clone(),
                display_index: Some(ordinal),
                frequency_hz: payload.frequency_hz.get(frequency_index).copied(),
                wavevector_kf: payload
                    .k_rad_per_m
                    .get(wavevector_index)
                    .map(|value| [*value, 0.0, 0.0]),
                branch_id: None,
                status: if invalid_probe {
                    status_facets(
                        "unsupported",
                        "published",
                        "unsupported",
                        "legacy",
                        Some("invalid_spatial_probe"),
                        None,
                    )
                } else {
                    status_facets(
                        "partial",
                        "published",
                        "partial",
                        "legacy",
                        Some("legacy_dsf_adapter"),
                        None,
                    )
                },
                quality: AnalysisResultQualitySummary {
                    residual_relative_l2: None,
                    tracking_score: None,
                    qualification: "legacy".to_string(),
                },
                field_ref: None,
                detail_resource: item_path(run_id, &dataset_id, &sample_id, &item_id),
                source_revision: source_digest.clone(),
                relations: Vec::new(),
            });
        }
    }
    let sample = AnalysisResultSampleIndexEntry {
        sample_id: sample_id.clone(),
        sample_index: Some(0),
        coordinates: Vec::new(),
        status: status_facets(
            "partial",
            "published",
            "partial",
            "legacy",
            Some("legacy_dsf_schema"),
            None,
        ),
        item_count: items.len() as u64,
        branch_count: None,
        source_revision: source_digest.clone(),
        equilibrium_ref: None,
        linearization_ref: None,
        mesh_ref: None,
        items_resource: items_path(run_id, &dataset_id, &sample_id),
    };
    let frequency_values = payload
        .frequency_hz
        .iter()
        .enumerate()
        .filter(|(index, _)| frequency_indices.contains(index))
        .map(|(index, value)| AnalysisResultAxisValueResource {
            token: format!("frequency:{index}"),
            scalar_si: Some(*value),
            vector3_si: None,
            category: None,
            entity_ref: None,
            label: Some(format_frequency(*value)),
            status: "partial".to_string(),
        })
        .collect::<Vec<_>>();
    let wavevector_values = payload
        .k_rad_per_m
        .iter()
        .enumerate()
        .filter(|(index, _)| wavevector_indices.contains(index))
        .map(|(index, value)| AnalysisResultAxisValueResource {
            token: format!("wavevector:{index}"),
            scalar_si: Some(*value),
            vector3_si: None,
            category: None,
            entity_ref: None,
            label: Some(format!("k[{index}]")),
            status: "partial".to_string(),
        })
        .collect::<Vec<_>>();
    let axes = vec![
        finalize_axis(
            axis_resource(
                "frequency",
                "spectral",
                "scalar",
                "frequency_hz".to_string(),
                payload.frequency_unit.clone(),
                vec!["GHz".to_string()],
                Vec::new(),
            ),
            frequency_values.clone(),
            1,
        ),
        finalize_axis(
            axis_resource(
                "wavevector",
                "wavevector",
                "scalar",
                "k_rad_per_m".to_string(),
                payload.wavevector_unit.clone(),
                vec!["rad/um".to_string()],
                Vec::new(),
            ),
            wavevector_values.clone(),
            1,
        ),
    ];
    let status = status_facets(
        "partial",
        "published",
        "partial",
        "legacy",
        Some("legacy_dsf_adapter"),
        None,
    );
    let source_artifacts = vec![AnalysisResultSourceArtifactRef {
        artifact: "analysis/dynamic_structure_factor.1d.v1.json".to_string(),
        revision: source_digest.clone(),
        relation: "adapter_source".to_string(),
    }];
    let dataset_revision =
        derived_dataset_revision(&dataset_id, &source_digest, &axes, &source_artifacts);
    let projections =
        build_dsf_projection(run_id, &dataset_id, &dataset_revision, &payload, &status);
    let mut manifest = build_manifest(
        dataset_id,
        dataset_revision,
        run_id,
        stage_id,
        AnalysisResultProductKind::DynamicStructureFactor,
        "Dynamic structure factor",
        Some("Bounded legacy adapter; dense tiles remain in the native data plane"),
        status,
        source_artifacts,
        axes,
        vec![AnalysisResultItemKind::DsfPoint],
        &projections,
        &[sample.clone()],
        &items,
        "shared_across_dataset",
        &payload.frequency_unit,
    );
    manifest.provenance.extend(provenance);
    Ok(ResultDatasetIndex {
        manifest,
        samples: vec![sample],
        items,
        axis_values: BTreeMap::from([
            (String::from("frequency"), frequency_values),
            (String::from("wavevector"), wavevector_values),
        ]),
        projections,
    })
}

fn legacy_gamma_provenance(payload: &SpinWaveGammaResource) -> BTreeMap<String, String> {
    let (sampling_clock, uniformity_proof) =
        time_sampling_metadata(&payload.time_s, &payload.time_unit);
    let response_components = payload
        .transverse_components
        .iter()
        .take(2)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" / ");
    let response_components = if response_components.is_empty() {
        "unavailable".to_string()
    } else {
        response_components
    };
    BTreeMap::from([
        ("legacy_schema".to_string(), payload.schema_version.clone()),
        ("sampling_clock".to_string(), sampling_clock),
        ("uniformity_proof".to_string(), uniformity_proof),
        ("window".to_string(), payload.window.clone()),
        ("detrend".to_string(), payload.detrend.clone()),
        ("normalization".to_string(), payload.normalization.clone()),
        ("nyquist_hz".to_string(), payload.nyquist_hz.to_string()),
        (
            "response_components".to_string(),
            format!(
                "{response_components} (primary: {})",
                payload.response_component
            ),
        ),
        (
            "source_drive".to_string(),
            "not published by legacy artifact".to_string(),
        ),
    ])
}

fn legacy_dsf_provenance(payload: &DynamicStructureFactorResource) -> BTreeMap<String, String> {
    let (sampling_clock, uniformity_proof) = time_sampling_metadata(&payload.time_s, "s");
    let invalid_probe_count = payload
        .invalid_probe_mask
        .iter()
        .filter(|invalid| **invalid)
        .count();
    BTreeMap::from([
        ("legacy_schema".to_string(), payload.schema_version.clone()),
        ("sampling_clock".to_string(), sampling_clock),
        ("uniformity_proof".to_string(), uniformity_proof),
        (
            "window".to_string(),
            "legacy artifact (window kind not encoded)".to_string(),
        ),
        ("normalization".to_string(), payload.normalization.clone()),
        ("spatial_axis".to_string(), payload.propagation_axis.clone()),
        (
            "source_observable".to_string(),
            payload.source_observable.clone(),
        ),
        (
            "source_drive".to_string(),
            format!("{} [{}]", payload.source_observable, payload.source_unit),
        ),
        (
            "phase_convention".to_string(),
            payload.phase_convention.clone(),
        ),
        (
            "mesh_probe_signature".to_string(),
            payload.mesh_probe_signature.clone(),
        ),
        (
            "array_bounds".to_string(),
            format!(
                "{} × {} cells; original {} × {}; {} invalid probes",
                payload.frequency_count,
                payload.wavevector_count,
                payload.original_frequency_count,
                payload.original_wavevector_count,
                invalid_probe_count,
            ),
        ),
    ])
}

fn time_sampling_metadata(time_s: &[f64], unit: &str) -> (String, String) {
    let sample_count = time_s.len();
    let Some(first_pair) = time_s.windows(2).next() else {
        return (
            format!("N={sample_count}; dt unavailable {unit}"),
            "not certified: fewer than two samples".to_string(),
        );
    };
    let dt = first_pair[1] - first_pair[0];
    let tolerance = dt.abs() * 1e-9 + f64::EPSILON;
    let uniform = dt.is_finite()
        && dt > 0.0
        && time_s.iter().all(|value| value.is_finite())
        && time_s
            .windows(2)
            .all(|pair| ((pair[1] - pair[0]) - dt).abs() <= tolerance);
    (
        format!("N={sample_count}; dt={dt:.6e} {unit}"),
        if uniform {
            "certified by bounded legacy adapter".to_string()
        } else {
            "not certified: nonuniform or invalid time axis".to_string()
        },
    )
}

fn build_dsf_projection(
    run_id: &str,
    dataset_id: &str,
    dataset_revision: &str,
    payload: &DynamicStructureFactorResource,
    status: &AnalysisResultStatusFacets,
) -> BTreeMap<String, AnalysisResultProjectionResource> {
    let (frequency_indices, wavevector_indices) = dynamic_structure_factor_axis_indices(
        payload.frequency_count,
        payload.wavevector_count,
        MAX_DYNAMIC_STRUCTURE_FACTOR_CELLS,
    );
    let points = frequency_indices
        .iter()
        .flat_map(|frequency_index| {
            wavevector_indices
                .iter()
                .filter_map(move |wavevector_index| {
                    let ordinal =
                        (*frequency_index * payload.wavevector_count + *wavevector_index) as u64;
                    let is_invalid_probe = payload
                        .invalid_probe_mask
                        .get(*wavevector_index)
                        .copied()
                        .unwrap_or(true);
                    let flat_index = (*frequency_index)
                        .checked_mul(payload.wavevector_count)?
                        .checked_add(*wavevector_index)?;
                    let x = payload.k_rad_per_m.get(*wavevector_index).copied();
                    let y = payload.frequency_hz.get(*frequency_index).copied();
                    let value = payload.power.get(flat_index).copied();
                    Some(AnalysisResultProjectionPoint {
                        ordinal,
                        x: (!is_invalid_probe)
                            .then_some(x?)
                            .filter(|value| value.is_finite()),
                        y: (!is_invalid_probe)
                            .then_some(y?)
                            .filter(|value| value.is_finite()),
                        value: (!is_invalid_probe)
                            .then_some(value?)
                            .filter(|value| value.is_finite()),
                        sample_id: Some(String::from("dsf-sample-0000")),
                        item_id: Some(format!("legacy:dsf:{frequency_index}:{wavevector_index}")),
                        branch_id: None,
                        status: if is_invalid_probe {
                            String::from("unsupported")
                        } else {
                            status.completeness.clone()
                        },
                    })
                })
        })
        .collect::<Vec<_>>();
    let selection_index = points
        .iter()
        .filter(|point| point.x.is_some() && point.y.is_some() && point.value.is_some())
        .map(|point| AnalysisResultProjectionSelectionEntry {
            ordinal: point.ordinal,
            sample_id: point.sample_id.clone(),
            item_id: point.item_id.clone(),
            item_kind: point
                .item_id
                .as_ref()
                .map(|_| AnalysisResultItemKind::DsfPoint),
            branch_id: None,
        })
        .collect::<Vec<_>>();
    let projection_id = String::from("dsf-map");
    let projection = AnalysisResultProjectionResource {
        schema_version: ANALYSIS_RESULT_INDEX_SCHEMA_VERSION.to_string(),
        run_id: run_id.to_string(),
        dataset_id: dataset_id.to_string(),
        dataset_revision: dataset_revision.to_string(),
        projection_id: projection_id.clone(),
        projection_revision: digest_json(&(points.clone(), &selection_index)),
        axis_labels: BTreeMap::from([
            (String::from("x"), String::from("Wavevector")),
            (String::from("y"), String::from("Frequency")),
        ]),
        axis_mapping: BTreeMap::from([
            (String::from("x"), String::from("k_rad_per_m")),
            (String::from("y"), String::from("frequency_hz")),
        ]),
        axis_units: BTreeMap::from([
            (String::from("x"), payload.wavevector_unit.clone()),
            (String::from("y"), payload.frequency_unit.clone()),
        ]),
        fixed_coordinates: Vec::new(),
        series: vec![AnalysisResultProjectionSeries {
            series_id: String::from("dsf"),
            label: String::from("S(k, f)"),
            points,
        }],
        selection_index,
        status: status.clone(),
        unsupported_reason: None,
    };
    BTreeMap::from([(projection_id, projection)])
}

#[cfg(test)]
fn spectrum_v3_item(
    run_id: &str,
    dataset_id: &str,
    sample_id: &str,
    source_revision: &str,
    mode: FrequencyDomainSpectrumV3ModePayload,
    mesh_ref: Option<AnalysisResultMeshRef>,
) -> AnalysisResultSpectralItemSummary {
    spectrum_v3_item_with_generation(
        run_id,
        dataset_id,
        sample_id,
        source_revision,
        mode,
        mesh_ref,
        None,
    )
}

fn spectrum_v3_item_with_generation(
    run_id: &str,
    dataset_id: &str,
    sample_id: &str,
    source_revision: &str,
    mode: FrequencyDomainSpectrumV3ModePayload,
    mesh_ref: Option<AnalysisResultMeshRef>,
    generation_id: Option<&str>,
) -> AnalysisResultSpectralItemSummary {
    let field_resource_key = mode.mode_field_resource_key.as_ref()
        .filter(|key| !key.trim().is_empty())
        .map(|key| bind_field_resource_key_to_generation(key, generation_id))
        .or_else(|| {
            modal_field_vector_resource_key(mode.mode_field_id.as_deref())
                .map(|key| bind_field_resource_key_to_generation(&key, generation_id))
        });
    let field_ready = mode.mode_field_available != Some(false)
        && mode.mode_field_id.as_deref().is_some_and(|id| !id.trim().is_empty())
        && field_resource_key.is_some();
    let item_id = mode.mode_id.clone();
    AnalysisResultSpectralItemSummary {
        item_id: item_id.clone(),
        item_kind: AnalysisResultItemKind::EigenMode,
        sample_id: sample_id.to_string(),
        display_index: Some(mode.raw_mode_index),
        frequency_hz: Some(mode.frequency_hz),
        wavevector_kf: None,
        branch_id: mode.branch_id.map(|branch| branch.to_string()),
        status: status_facets(
            "ready",
            "published",
            if field_ready {
                "ready"
            } else {
                "spectrum_only"
            },
            "unvalidated",
            (!field_ready).then_some("field_payload_not_published"),
            None,
        ),
        quality: AnalysisResultQualitySummary {
            residual_relative_l2: mode.residual_relative_l2,
            tracking_score: None,
            qualification: "unvalidated".to_string(),
        },
        field_ref: field_ready.then(|| AnalysisResultFieldRef {
            field_id: mode.mode_field_id.unwrap_or_default(),
            field_revision: source_revision.to_string(),
            resource_key: field_resource_key.unwrap_or_default(),
            status: "ready".to_string(),
            quantity_id: Some("m".to_string()),
            representation: Some("complex-vector-xyz".to_string()),
            mesh_ref,
        }),
        detail_resource: item_path(run_id, dataset_id, sample_id, &item_id),
        source_revision: source_revision.to_string(),
        relations: Vec::new(),
    }
}

fn spectrum_v2_item(
    run_id: &str,
    dataset_id: &str,
    sample_id: &str,
    source_revision: &str,
    mode: FrequencyDomainSpectrumModePayload,
) -> AnalysisResultSpectralItemSummary {
    let item_id = mode.mode_id.clone().unwrap_or_else(|| {
        format!(
            "legacy:{sample_id}:mode:{}",
            mode.raw_mode_index.unwrap_or(0)
        )
    });
    AnalysisResultSpectralItemSummary {
        item_id: item_id.clone(),
        item_kind: AnalysisResultItemKind::EigenMode,
        sample_id: sample_id.to_string(),
        display_index: mode.raw_mode_index,
        frequency_hz: mode.frequency_hz.or(mode.frequency_real_hz),
        wavevector_kf: None,
        branch_id: mode.branch_id.map(|branch| branch.to_string()),
        status: status_facets(
            "partial",
            "published",
            "spectrum_only",
            "legacy",
            Some("legacy_spectrum_v2"),
            None,
        ),
        quality: AnalysisResultQualitySummary {
            residual_relative_l2: None,
            tracking_score: None,
            qualification: "legacy".to_string(),
        },
        field_ref: None,
        detail_resource: item_path(run_id, dataset_id, sample_id, &item_id),
        source_revision: source_revision.to_string(),
        relations: Vec::new(),
    }
}

fn response_item(
    run_id: &str,
    dataset_id: &str,
    sample_id: &str,
    source_revision: &str,
    point: FrequencyDomainResponsePointPayload,
) -> AnalysisResultSpectralItemSummary {
    let item_id = point.point_id.clone().unwrap_or_else(|| {
        format!(
            "legacy:response:point:{}",
            point.frequency_index.unwrap_or(0)
        )
    });
    AnalysisResultSpectralItemSummary {
        item_id: item_id.clone(),
        item_kind: AnalysisResultItemKind::DrivenFrequencyPoint,
        sample_id: sample_id.to_string(),
        display_index: point.frequency_index,
        frequency_hz: point.frequency_hz,
        wavevector_kf: None,
        branch_id: None,
        status: status_facets(
            "partial",
            "published",
            "partial",
            "legacy",
            Some("response_point_field_contract_not_published"),
            None,
        ),
        quality: AnalysisResultQualitySummary {
            residual_relative_l2: None,
            tracking_score: None,
            qualification: "legacy".to_string(),
        },
        field_ref: None,
        detail_resource: item_path(run_id, dataset_id, sample_id, &item_id),
        source_revision: source_revision.to_string(),
        relations: Vec::new(),
    }
}

fn branch_points(
    dataset: &ResultDatasetIndex,
) -> BTreeMap<String, Vec<AnalysisResultBranchPointResource>> {
    let sample_indices = dataset
        .samples
        .iter()
        .map(|sample| (sample.sample_id.as_str(), sample.sample_index))
        .collect::<BTreeMap<_, _>>();
    let mut points = BTreeMap::<String, Vec<AnalysisResultBranchPointResource>>::new();
    for item in &dataset.items {
        let Some(branch_id) = item.branch_id.clone() else {
            continue;
        };
        points
            .entry(branch_id.clone())
            .or_default()
            .push(AnalysisResultBranchPointResource {
                branch_id,
                sample_id: item.sample_id.clone(),
                item_id: item.item_id.clone(),
                sample_index: sample_indices
                    .get(item.sample_id.as_str())
                    .copied()
                    .flatten(),
                raw_mode_index: item.display_index,
                frequency_hz: item.frequency_hz,
                status: item.status.clone(),
                source_revision: item.source_revision.clone(),
            });
    }
    for branch in points.values_mut() {
        branch.sort_by(|left, right| {
            left.sample_index
                .unwrap_or(u64::MAX)
                .cmp(&right.sample_index.unwrap_or(u64::MAX))
                .then_with(|| {
                    left.raw_mode_index
                        .unwrap_or(u64::MAX)
                        .cmp(&right.raw_mode_index.unwrap_or(u64::MAX))
                })
                .then_with(|| left.item_id.cmp(&right.item_id))
        });
    }
    points
}

fn branch_summaries(
    dataset: &ResultDatasetIndex,
    run_id: &str,
    dataset_id: &str,
) -> Vec<AnalysisResultBranchSummaryResource> {
    branch_points(dataset)
        .into_iter()
        .map(|(branch_id, points)| {
            let complete = points
                .iter()
                .all(|point| matches!(point.status.completeness.as_str(), "ready" | "complete"));
            let first_source_revision = points[0].source_revision.as_str();
            let source_revision = if points
                .iter()
                .map(|point| point.source_revision.as_str())
                .all(|revision| revision == first_source_revision)
            {
                points[0].source_revision.clone()
            } else {
                digest_json(&points)
            };
            AnalysisResultBranchSummaryResource {
                points_resource: branch_points_path(run_id, dataset_id, &branch_id),
                branch_id: branch_id.clone(),
                label: format!("Branch {branch_id}"),
                point_count: points.len() as u64,
                status: status_facets(
                    if complete { "ready" } else { "stale" },
                    "published",
                    if complete { "complete" } else { "partial" },
                    "unvalidated",
                    (!complete).then_some("branch_points_partial"),
                    None,
                ),
                source_revision,
            }
        })
        .collect()
}

fn relation_resources(dataset: &ResultDatasetIndex) -> Vec<AnalysisResultRelationResource> {
    dataset
        .items
        .iter()
        .flat_map(|item| {
            item.relations.iter().map(|relation| {
                let relation_id = format!("relation:{}:{}", item.item_id, digest_json(relation));
                AnalysisResultRelationResource {
                    relation_id,
                    source_item_id: item.item_id.clone(),
                    source_sample_id: item.sample_id.clone(),
                    relation: relation.clone(),
                }
            })
        })
        .collect()
}

fn spectrum_sample_coordinates(
    sample_id: &str,
    extra: &crate::router_v2::handlers::analysis::frequency_domain::FrequencyDomainArtifactExtras,
) -> Vec<AnalysisResultCoordinateResource> {
    let vector = extra
        .0
        .get("k_vector")
        .and_then(|value| value.as_array())
        .and_then(|values| {
            let values = values
                .iter()
                .map(Value::as_f64)
                .collect::<Option<Vec<_>>>()?;
            (values.len() == 3).then(|| [values[0], values[1], values[2]])
        });
    vector
        .map(|vector| {
            vec![AnalysisResultCoordinateResource {
                axis_id: "wavevector".to_string(),
                token: sample_id.to_string(),
                scalar_si: None,
                vector3_si: Some(vector),
                category: None,
                entity_ref: None,
                label: Some(sample_id.to_string()),
            }]
        })
        .unwrap_or_default()
}

fn build_manifest(
    dataset_id: String,
    dataset_revision: String,
    run_id: &str,
    stage_id: &str,
    product_kind: AnalysisResultProductKind,
    title: &str,
    description: Option<&str>,
    status: AnalysisResultStatusFacets,
    source_artifacts: Vec<AnalysisResultSourceArtifactRef>,
    axes: Vec<AnalysisResultAxisResource>,
    item_kinds: Vec<AnalysisResultItemKind>,
    projections: &BTreeMap<String, AnalysisResultProjectionResource>,
    samples: &[AnalysisResultSampleIndexEntry],
    items: &[AnalysisResultSpectralItemSummary],
    topology_policy: &str,
    units_policy: &str,
) -> AnalysisResultDatasetManifestResource {
    let axes = axes
        .into_iter()
        .map(|mut axis| {
            axis.values_resource_key = Some(axis_values_path(run_id, &dataset_id, &axis.axis_id));
            axis
        })
        .collect::<Vec<_>>();
    let projection_descriptors = projections
        .values()
        .map(|projection| AnalysisResultProjectionDescriptor {
            projection_id: projection.projection_id.clone(),
            kind: "line".to_string(),
            title: projection_descriptor_title(&projection.projection_id),
            resource_key: projection_path(run_id, &dataset_id, &projection.projection_id),
            x_axis_id: projection.axis_mapping.get("x").cloned(),
            y_axis_id: projection.axis_mapping.get("y").cloned(),
            selectable: !projection.selection_index.is_empty(),
        })
        .collect::<Vec<_>>();
    let fields = items.iter().any(|item| item.field_ref.is_some());
    let branch_tracking = items.iter().any(|item| item.branch_id.is_some());
    AnalysisResultDatasetManifestResource {
        schema_version: ANALYSIS_RESULT_INDEX_SCHEMA_VERSION.to_string(),
        dataset_id: dataset_id.clone(),
        dataset_revision,
        run_id: run_id.to_string(),
        stage_id: stage_id.to_string(),
        product_kind,
        title: title.to_string(),
        description: description.map(str::to_string),
        spectrum_output_scopes: None,
        status,
        source_artifacts,
        axes,
        item_kinds,
        projections: projection_descriptors,
        capabilities: AnalysisResultDatasetCapabilities {
            sample_paging: true,
            item_paging: true,
            server_filtering: true,
            server_sorting: true,
            branch_tracking,
            fields,
            result_meshes: false,
            comparison: false,
            export: true,
            live_partial_results: true,
        },
        default_cursor: AnalysisResultDefaultCursor {
            sample_id: samples.first().map(|sample| sample.sample_id.clone()),
            item_id: items.first().map(|item| item.item_id.clone()),
        },
        topology_policy: topology_policy.to_string(),
        units_policy: units_policy.to_string(),
        provenance: BTreeMap::from([
            (
                String::from("adapter"),
                String::from(ANALYSIS_RESULT_INDEX_SCHEMA_VERSION),
            ),
            (String::from("qualification"), String::from("unvalidated")),
        ]),
        sample_index_resource: samples_path(run_id, &dataset_id),
        item_index_resource: items_path(run_id, &dataset_id, ""),
    }
}

fn projection_descriptor_title(projection_id: &str) -> String {
    match projection_id {
        "dsf-map" => "Dynamic structure factor".to_string(),
        "response-spectrum" => "Response spectrum".to_string(),
        "spectral-features" => "Spectral features".to_string(),
        "susceptibility" => "Susceptibility".to_string(),
        _ => projection_id.to_string(),
    }
}

fn build_modal_projections(
    run_id: &str,
    dataset_id: &str,
    dataset_revision: &str,
    axis: &AnalysisResultAxisResource,
    samples: &[AnalysisResultSampleIndexEntry],
    items: &[AnalysisResultSpectralItemSummary],
    status: &AnalysisResultStatusFacets,
) -> BTreeMap<String, AnalysisResultProjectionResource> {
    let sample_metadata = samples
        .iter()
        .map(|sample| {
            (
                sample.sample_id.as_str(),
                (
                    sample.sample_index,
                    sample
                        .coordinates
                        .first()
                        .and_then(projection_scalar_for_coordinate),
                ),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let mut by_branch: BTreeMap<String, Vec<(Option<u64>, AnalysisResultProjectionPoint)>> =
        BTreeMap::new();
    let spectrum_projection = axis.axis_id == "frequency";
    for (ordinal, item) in items.iter().enumerate() {
        let Some(frequency) = item.frequency_hz else {
            continue;
        };
        let branch = item
            .branch_id
            .clone()
            .unwrap_or_else(|| format!("item:{}", item.item_id));
        let (sample_index, sample_coordinate) = sample_metadata
            .get(item.sample_id.as_str())
            .copied()
            .unwrap_or((None, None));
        let (x, y) = if spectrum_projection {
            (
                Some(frequency),
                item.display_index.map(|index| index as f64),
            )
        } else {
            (sample_coordinate, Some(frequency))
        };
        if x.is_some_and(|value| !value.is_finite()) || y.is_some_and(|value| !value.is_finite()) {
            continue;
        }
        if x.is_none() || y.is_none() {
            continue;
        }
        by_branch.entry(branch).or_default().push((
            sample_index,
            AnalysisResultProjectionPoint {
                ordinal: ordinal as u64,
                x,
                y,
                value: Some(frequency),
                sample_id: Some(item.sample_id.clone()),
                item_id: Some(item.item_id.clone()),
                branch_id: item.branch_id.clone(),
                status: item.status.completeness.clone(),
            },
        ));
    }
    let mut next_gap_ordinal = u64::MAX;
    let series = by_branch
        .into_iter()
        .map(|(series_id, mut indexed_points)| {
            indexed_points.sort_by(|(left_index, left), (right_index, right)| {
                left_index
                    .unwrap_or(u64::MAX)
                    .cmp(&right_index.unwrap_or(u64::MAX))
                    .then_with(|| left.ordinal.cmp(&right.ordinal))
            });
            let mut previous_sample_index: Option<u64> = None;
            let mut points = Vec::with_capacity(indexed_points.len());
            for (sample_index, point) in indexed_points {
                if let (Some(previous), Some(current)) = (previous_sample_index, sample_index) {
                    if current > previous.saturating_add(1) {
                        points.push(AnalysisResultProjectionPoint {
                            ordinal: next_gap_ordinal,
                            x: None,
                            y: None,
                            value: None,
                            sample_id: None,
                            item_id: None,
                            branch_id: Some(series_id.clone()),
                            status: String::from("gap"),
                        });
                        next_gap_ordinal = next_gap_ordinal.saturating_sub(1);
                    }
                }
                previous_sample_index = sample_index;
                points.push(point);
            }
            AnalysisResultProjectionSeries {
                label: series_id.clone(),
                series_id,
                points,
            }
        })
        .collect::<Vec<_>>();
    let item_kinds_by_id = items
        .iter()
        .map(|item| (item.item_id.as_str(), item.item_kind.clone()))
        .collect::<BTreeMap<_, _>>();
    let selection_index = series
        .iter()
        .flat_map(|series| {
            series.points.iter().filter_map(|point| {
                point
                    .item_id
                    .as_ref()
                    .map(|item_id| AnalysisResultProjectionSelectionEntry {
                        ordinal: point.ordinal,
                        sample_id: point.sample_id.clone(),
                        item_id: Some(item_id.clone()),
                        item_kind: item_kinds_by_id.get(item_id.as_str()).cloned(),
                        branch_id: point.branch_id.clone(),
                    })
            })
        })
        .collect::<Vec<_>>();
    let projection_id = if spectrum_projection {
        "spectrum"
    } else if axis.axis_id == "drive-frequency" {
        "response-sweep"
    } else {
        "field-frequency-map"
    };
    let projection_revision = digest_json(&(series.clone(), &selection_index));
    let unsupported_reason = selection_index
        .is_empty()
        .then_some(if spectrum_projection {
            String::from("spectrum projection requires finite mode frequencies and display indices")
        } else {
            String::from("projection requires a scalar or axis-aligned vector coordinate")
        });
    let (axis_labels, axis_mapping, axis_units) = if spectrum_projection {
        (
            BTreeMap::from([
                (String::from("x"), String::from("Frequency")),
                (String::from("y"), String::from("Mode index")),
            ]),
            BTreeMap::from([
                (String::from("x"), String::from("frequency_hz")),
                (String::from("y"), String::from("display_index")),
            ]),
            BTreeMap::from([
                (
                    String::from("x"),
                    axis.unit_si.clone().unwrap_or_else(|| String::from("Hz")),
                ),
                (String::from("y"), String::from("index")),
            ]),
        )
    } else {
        (
            BTreeMap::from([
                (String::from("x"), axis.label.clone()),
                (String::from("y"), String::from("Frequency")),
            ]),
            BTreeMap::from([
                (String::from("x"), axis.axis_id.clone()),
                (String::from("y"), String::from("frequency_hz")),
            ]),
            BTreeMap::from([
                (
                    String::from("x"),
                    axis.unit_si
                        .clone()
                        .unwrap_or_else(|| String::from("unknown")),
                ),
                (String::from("y"), String::from("Hz")),
            ]),
        )
    };
    BTreeMap::from([(
        projection_id.to_string(),
        AnalysisResultProjectionResource {
            schema_version: ANALYSIS_RESULT_INDEX_SCHEMA_VERSION.to_string(),
            run_id: run_id.to_string(),
            dataset_id: dataset_id.to_string(),
            dataset_revision: dataset_revision.to_string(),
            projection_id: projection_id.to_string(),
            projection_revision,
            axis_labels,
            axis_mapping,
            axis_units,
            fixed_coordinates: Vec::new(),
            series,
            selection_index,
            status: status.clone(),
            unsupported_reason,
        },
    )])
}

fn projection_scalar_for_coordinate(coordinate: &AnalysisResultCoordinateResource) -> Option<f64> {
    if let Some(scalar) = coordinate.scalar_si {
        return scalar.is_finite().then_some(scalar);
    }
    let vector = coordinate.vector3_si?;
    if vector.iter().any(|value| !value.is_finite()) {
        return None;
    }
    let non_zero = vector
        .iter()
        .filter(|value| value.abs() > f64::EPSILON)
        .count();
    (non_zero <= 1).then(|| vector.iter().map(|value| value * value).sum::<f64>().sqrt())
}

fn build_response_projection(
    run_id: &str,
    dataset_id: &str,
    dataset_revision: &str,
    items: &[AnalysisResultSpectralItemSummary],
    amplitudes: &[Option<f64>],
    status: &AnalysisResultStatusFacets,
) -> BTreeMap<String, AnalysisResultProjectionResource> {
    let projection_id = "response-sweep";
    let selection_index = items
        .iter()
        .enumerate()
        .map(|(ordinal, item)| AnalysisResultProjectionSelectionEntry {
            ordinal: ordinal as u64,
            sample_id: Some(item.sample_id.clone()),
            item_id: Some(item.item_id.clone()),
            item_kind: Some(item.item_kind.clone()),
            branch_id: item.branch_id.clone(),
        })
        .collect::<Vec<_>>();
    let points = items
        .iter()
        .zip(amplitudes.iter().copied())
        .enumerate()
        .map(|(ordinal, (item, amplitude))| AnalysisResultProjectionPoint {
            ordinal: ordinal as u64,
            x: item.frequency_hz,
            y: amplitude,
            value: amplitude,
            sample_id: Some(item.sample_id.clone()),
            item_id: Some(item.item_id.clone()),
            branch_id: item.branch_id.clone(),
            status: item.status.completeness.clone(),
        })
        .collect::<Vec<_>>();
    let has_amplitude = points.iter().any(|point| point.x.is_some() && point.y.is_some());
    let projection_revision = if has_amplitude {
        digest_json(&(&points, &selection_index))
    } else {
        digest_json(&selection_index)
    };
    let (label, observable) = if has_amplitude {
        ("Response amplitude", "response_amplitude")
    } else {
        ("Response observable", "response-observable")
    };
    let mut axis_units = BTreeMap::from([("x".to_string(), "Hz".to_string())]);
    if has_amplitude {
        axis_units.insert("y".to_string(), "1".to_string());
    }
    let projection = AnalysisResultProjectionResource {
        schema_version: ANALYSIS_RESULT_INDEX_SCHEMA_VERSION.to_string(),
        run_id: run_id.to_string(),
        dataset_id: dataset_id.to_string(),
        dataset_revision: dataset_revision.to_string(),
        projection_id: projection_id.to_string(),
        projection_revision,
        axis_labels: BTreeMap::from([
            (String::from("x"), String::from("Drive frequency")),
            (String::from("y"), String::from(label)),
        ]),
        axis_mapping: BTreeMap::from([
            (String::from("x"), String::from("drive-frequency")),
            (String::from("y"), String::from(observable)),
        ]),
        axis_units,
        fixed_coordinates: Vec::new(),
        series: vec![AnalysisResultProjectionSeries {
            series_id: String::from("response"),
            label: String::from(label),
            points,
        }],
        selection_index,
        status: status.clone(),
        unsupported_reason: (!has_amplitude).then(|| {
            "response observable is not published by the typed response-point artifact".to_string()
        }),
    };
    BTreeMap::from([(projection_id.to_string(), projection)])
}

fn axis_resource(
    axis_id: &str,
    role: &str,
    value_kind: &str,
    semantic_id: String,
    unit_si: String,
    preferred_display_units: Vec<String>,
    projections: Vec<AnalysisResultAxisProjection>,
) -> AnalysisResultAxisResource {
    AnalysisResultAxisResource {
        axis_id: axis_id.to_string(),
        role: role.to_string(),
        value_kind: value_kind.to_string(),
        semantic_id,
        label: axis_id.to_string(),
        symbol: None,
        unit_si: Some(unit_si),
        preferred_display_units,
        ordering: "source_order".to_string(),
        cardinality: 0,
        values_resource_key: None,
        inline_values: None,
        projections,
    }
}

fn finalize_axis(
    mut axis: AnalysisResultAxisResource,
    values: Vec<AnalysisResultAxisValueResource>,
    sample_count: usize,
) -> AnalysisResultAxisResource {
    axis.cardinality = values.len().max(sample_count) as u64;
    axis.inline_values = (values.len() <= MAX_INLINE_AXIS_VALUES).then_some(values);
    axis.values_resource_key = Some(format!("axis:{}/values", axis.axis_id));
    axis
}

fn status_facets(
    resource: &str,
    execution: &str,
    completeness: &str,
    qualification: &str,
    reason_code: Option<&str>,
    detail: Option<&str>,
) -> AnalysisResultStatusFacets {
    AnalysisResultStatusFacets {
        resource: resource.to_string(),
        execution: execution.to_string(),
        completeness: completeness.to_string(),
        qualification: qualification.to_string(),
        reason_code: reason_code.map(str::to_string),
        detail: detail.map(str::to_string),
    }
}

fn declared_status(status: Option<&str>, complete: Option<bool>, interrupted: bool) -> String {
    if interrupted || status.is_some_and(|status| status.eq_ignore_ascii_case("interrupted")) {
        return "interrupted".to_string();
    }
    if status.is_some_and(|status| status.eq_ignore_ascii_case("corrupt")) {
        return "corrupt".to_string();
    }
    if complete == Some(true)
        || status.is_some_and(|status| status.eq_ignore_ascii_case("complete"))
    {
        "ready".to_string()
    } else {
        "partial".to_string()
    }
}

fn dataset_summary(dataset: &ResultDatasetIndex) -> AnalysisResultDatasetSummaryResource {
    AnalysisResultDatasetSummaryResource {
        dataset_id: dataset.manifest.dataset_id.clone(),
        dataset_revision: dataset.manifest.dataset_revision.clone(),
        run_id: dataset.manifest.run_id.clone(),
        stage_id: dataset.manifest.stage_id.clone(),
        product_kind: dataset.manifest.product_kind.clone(),
        title: dataset.manifest.title.clone(),
        status: dataset.manifest.status.clone(),
        sample_count: dataset.samples.len() as u64,
        item_count: dataset.items.len() as u64,
        manifest_resource_key: dataset
            .manifest
            .sample_index_resource
            .replace("/samples", ""),
    }
}

fn read_result_artifact_snapshot_with_identity_and_generation_fallback(
    artifact_dir: &Path,
    artifact_path: &str,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<Option<(Value, String, u64)>, ApiError> {
    if generation.is_some_and(|generation| {
        generation
            .commit
            .content
            .members
            .contains_key(artifact_path)
    }) {
        read_result_artifact_snapshot_with_identity_in_generation(
            artifact_dir,
            artifact_path,
            generation,
        )
    } else {
        // Gamma and DSF are legal mixed legacy products; a different committed
        // generation member must not lend them its producer identity.
        read_result_artifact_snapshot_with_identity_in_generation(
            artifact_dir,
            artifact_path,
            None,
        )
    }
}

/// Read an artifact from the captured publication when one is available.
/// A missing member is not read from the mutable directory as a fallback.
pub(crate) fn read_result_artifact_snapshot_in_generation(
    artifact_dir: &Path,
    artifact_path: &str,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<Option<(Value, String)>, ApiError> {
    Ok(read_result_artifact_snapshot_with_identity_in_generation(
        artifact_dir,
        artifact_path,
        generation,
    )?
    .map(|(value, digest, _)| (value, digest)))
}

fn read_result_artifact_snapshot_with_identity_in_generation(
    artifact_dir: &Path,
    artifact_path: &str,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<Option<(Value, String, u64)>, ApiError> {
    let Some((bytes, digest)) = read_result_artifact_bytes_snapshot_in_generation(
        artifact_dir,
        artifact_path,
        generation,
        MAX_RESULT_ARTIFACT_BYTES,
    )?
    else {
        return Ok(None);
    };
    let value = parse_result_artifact_bytes(&bytes, artifact_path)?;
    Ok(Some((value, digest, bytes.len() as u64)))
}

/// Return the exact bounded bytes and digest read from either a committed
/// generation member or the explicitly unverified legacy directory path.
pub(crate) fn read_result_artifact_bytes_snapshot_in_generation(
    artifact_dir: &Path,
    artifact_path: &str,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
    byte_limit: u64,
) -> Result<Option<(Vec<u8>, String)>, ApiError> {
    let bytes = if let Some(generation) = generation {
        if !generation
            .commit
            .content
            .members
            .contains_key(artifact_path)
        {
            return Ok(None);
        }
        generation
            .read_member_bounded(artifact_dir, artifact_path, byte_limit)
            .map_err(|error| {
                if generation.ensure_current(artifact_dir).is_err() {
                    ApiError::conflict("frequency_domain_artifact_generation_stale")
                } else {
                    ApiError::internal(format!(
                        "failed to read committed result artifact '{artifact_path}': {error}"
                    ))
                }
            })?
    } else {
        let Some(path) = try_resolve_artifact_path(artifact_dir, artifact_path)? else {
            return Ok(None);
        };
        let file = std::fs::File::open(path).map_err(|error| {
            ApiError::internal(format!(
                "failed to open result artifact '{artifact_path}': {error}"
            ))
        })?;
        if !file.metadata()?.is_file() {
            return Err(ApiError::internal(format!(
                "RESULT_ARTIFACT_NOT_REGULAR: '{artifact_path}' must be a regular file"
            )));
        }
        read_result_artifact_bytes(file, artifact_path, byte_limit)?
    };
    let digest = format!("sha256:{:x}", Sha256::digest(&bytes));
    Ok(Some((bytes, digest)))
}

/// Read the exact field payload bytes bounded by the captured member length.
/// `try_reserve` reports address-space/allocation failure without an arbitrary
/// scientific-size cutoff; this adapter has no independent field-size ceiling.
/// The returned bytes are the ones whose digest and generation fence were checked.
pub(crate) fn read_frequency_domain_field_payload_in_generation(
    artifact_dir: &Path,
    artifact_path: &str,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<Option<(Vec<u8>, Option<fullmag_runner::artifact_generation::GenerationMember>)>, ApiError>
{
    if let Some(generation) = generation {
        let Some(expected) = generation.commit.content.members.get(artifact_path).cloned() else {
            ensure_generation_capture_current(artifact_dir, Some(generation))?;
            return Ok(None);
        };
        let bytes = generation.read_member(artifact_dir, artifact_path).map_err(|error| {
            if generation.ensure_current(artifact_dir).is_err() {
                ApiError::conflict("frequency_domain_artifact_generation_stale")
            } else {
                match error.kind() {
                    std::io::ErrorKind::NotFound => ApiError::conflict(
                        "frequency_domain_artifact_generation_member_missing",
                    ),
                    std::io::ErrorKind::InvalidData => ApiError::conflict(format!(
                        "frequency_domain_artifact_generation_member_mismatch: {artifact_path}: {error}"
                    )),
                    _ => ApiError::internal(format!(
                        "failed to read committed frequency-domain field payload '{artifact_path}': {error}"
                    )),
                }
            }
        })?;
        return Ok(Some((bytes, Some(expected))));
    }

    let Some(path) = try_resolve_artifact_path(artifact_dir, artifact_path)? else {
        ensure_generation_capture_current(artifact_dir, None)?;
        return Ok(None);
    };
    let file = std::fs::File::open(path).map_err(|error| {
        ApiError::internal(format!(
            "failed to open frequency-domain field payload '{artifact_path}': {error}"
        ))
    })?;
    let metadata = file.metadata().map_err(|error| {
        ApiError::internal(format!(
            "failed to inspect frequency-domain field payload '{artifact_path}': {error}"
        ))
    })?;
    if !metadata.is_file() {
        return Err(ApiError::internal(format!(
            "frequency-domain field payload '{artifact_path}' is not a regular file"
        )));
    }
    let byte_length = metadata.len();
    let read_limit = byte_length.checked_add(1).ok_or_else(|| {
        ApiError::internal(format!(
            "frequency-domain field payload '{artifact_path}' length cannot be bounded"
        ))
    })?;
    let reserve = usize::try_from(read_limit).map_err(|_| {
        ApiError::internal(format!(
            "frequency-domain field payload '{artifact_path}' exceeds addressable memory"
        ))
    })?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(reserve).map_err(|error| {
        ApiError::internal(format!(
            "cannot allocate bounded frequency-domain field payload '{artifact_path}': {error}"
        ))
    })?;
    let mut reader = file.take(read_limit);
    let mut measured_length = 0u64;
    let mut buffer = [0u8; 65536];
    loop {
        let count = reader.read(&mut buffer).map_err(|error| {
            ApiError::internal(format!(
                "failed to read frequency-domain field payload '{artifact_path}': {error}"
            ))
        })?;
        if count == 0 {
            break;
        }
        measured_length = measured_length.checked_add(count as u64).ok_or_else(|| {
            ApiError::internal(format!(
                "frequency-domain field payload '{artifact_path}' length overflow"
            ))
        })?;
        if measured_length > byte_length {
            return Err(ApiError::internal(format!(
                "frequency-domain field payload '{artifact_path}' grew while being read"
            )));
        }
        bytes.extend_from_slice(&buffer[..count]);
    }
    if measured_length != byte_length {
        return Err(ApiError::internal(format!(
            "frequency-domain field payload '{artifact_path}' changed while being read"
        )));
    }
    ensure_generation_capture_current(artifact_dir, None)?;
    Ok(Some((bytes, None)))
}

/// Fence both committed publications and the absence captured for legacy reads.
pub(crate) fn ensure_generation_capture_current(
    root: &Path,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<(), ApiError> {
    if let Some(generation) = generation {
        generation.ensure_current(root)
            .map_err(|_| ApiError::conflict("frequency_domain_artifact_generation_stale"))
    } else {
        match fullmag_runner::artifact_generation::capture(root) {
            Ok(None) => Ok(()),
            _ => Err(ApiError::conflict("frequency_domain_artifact_generation_stale")),
        }
    }
}

pub(super) fn validate_generation_producer(
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
    request_run_id: Option<&str>,
    request_stage_id: Option<&str>,
) -> Result<(), ApiError> {
    let Some(producer) =
        generation.and_then(|generation| generation.commit.content.producer.as_ref())
    else {
        return Ok(());
    };
    if request_run_id.is_some_and(|run_id| run_id != producer.run_id.as_str())
        || request_stage_id.is_some_and(|stage_id| stage_id != producer.stage_id.as_str())
    {
        return Err(ApiError::conflict(
            "frequency_domain_artifact_generation_owner_mismatch",
        ));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn write_result_generation_for_test(
    root: &Path,
    artifact_path: &str,
    bytes: &[u8],
    producer: Option<fullmag_runner::artifact_generation::PublicationOwner>,
) {
    use fullmag_runner::artifact_generation::{
        GenerationBody, GenerationCommit, GenerationMember, COMMIT_PATH,
    };

    let relative = sanitize_artifact_relative_path(artifact_path)
        .expect("test artifact path should be safe and relative");
    let member_path = root.join(relative);
    std::fs::create_dir_all(member_path.parent().expect("member has a parent"))
        .expect("member directory should be created");
    std::fs::create_dir_all(root.join("frequency_domain"))
        .expect("generation directory should be created");
    std::fs::write(member_path, bytes).expect("generation member should be written");

    let content = GenerationBody {
        schema_version: "frequency_domain_artifact_generation.v1".to_string(),
        producer,
        members: BTreeMap::from([(
            artifact_path.to_string(),
            GenerationMember {
                byte_length: bytes.len() as u64,
                sha256: format!("sha256:{:x}", Sha256::digest(bytes)),
            },
        )]),
    };
    let generation_id = format!(
        "sha256:{:x}",
        Sha256::digest(
            serde_json::to_vec(&content).expect("generation content should serialize")
        )
    );
    let commit = GenerationCommit {
        generation_id,
        content,
    };
    std::fs::write(
        root.join(COMMIT_PATH),
        serde_json::to_vec_pretty(&commit).expect("generation commit should serialize"),
    )
    .expect("generation commit should be written");
}

#[cfg(test)]
pub(crate) fn write_immutable_result_generation_for_test(
    root: &Path,
    member_bytes: impl IntoIterator<Item = (String, Vec<u8>)>,
    producer: Option<fullmag_runner::artifact_generation::PublicationOwner>,
) -> fullmag_runner::artifact_generation::GenerationCapture {
    use fullmag_runner::artifact_generation::{
        GenerationBody, GenerationCommit, GenerationMember, IMMUTABLE_COMMIT_PATH,
    };

    let mut payloads = BTreeMap::new();
    let mut members = BTreeMap::new();
    for (relative, bytes) in member_bytes {
        sanitize_artifact_relative_path(&relative)
            .expect("immutable test member path should be safe");
        let member = GenerationMember {
            byte_length: bytes.len() as u64,
            sha256: format!("sha256:{:x}", Sha256::digest(&bytes)),
        };
        assert!(members.insert(relative.clone(), member).is_none());
        payloads.insert(relative, bytes);
    }

    let content = GenerationBody {
        schema_version: "frequency_domain_artifact_generation.v2".to_string(),
        producer,
        members,
    };
    let generation_id = format!("sha256:{:x}", Sha256::digest(serde_json::to_vec(&content).unwrap()));
    let commit = GenerationCommit {
        generation_id: generation_id.clone(),
        content,
    };
    let generation_name = generation_id.strip_prefix("sha256:").unwrap();
    let generation_root = root
        .join("frequency_domain/generations")
        .join(generation_name);
    for (relative, bytes) in payloads {
        let path = generation_root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    std::fs::create_dir_all(root.join("frequency_domain")).unwrap();
    std::fs::write(
        root.join(IMMUTABLE_COMMIT_PATH),
        serde_json::to_vec_pretty(&commit).unwrap(),
    )
    .unwrap();
    fullmag_runner::artifact_generation::capture(root)
        .unwrap()
        .expect("immutable fixture should publish a capture")
}

fn read_result_artifact_bytes(
    reader: impl Read,
    artifact_path: &str,
    byte_limit: u64,
) -> Result<Vec<u8>, ApiError> {
    // The extra byte detects growth beyond the budget without trusting metadata.
    let mut bytes = Vec::new();
    reader
        .take(byte_limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            ApiError::internal(format!(
                "failed to read result artifact '{artifact_path}': {error}"
            ))
        })?;
    if bytes.len() as u64 > byte_limit {
        return Err(ApiError::internal(format!(
            "RESULT_ARTIFACT_BYTE_LIMIT: '{artifact_path}' exceeds the {byte_limit}-byte adapter budget"
        )));
    }
    Ok(bytes)
}

fn decode_result_artifact_snapshot(
    reader: impl Read,
    artifact_path: &str,
    byte_limit: u64,
) -> Result<(Value, String), ApiError> {
    let bytes = read_result_artifact_bytes(reader, artifact_path, byte_limit)?;
    let value = parse_result_artifact_bytes(&bytes, artifact_path)?;
    let digest = format!("sha256:{:x}", Sha256::digest(&bytes));
    Ok((value, digest))
}

fn parse_result_artifact_bytes(bytes: &[u8], artifact_path: &str) -> Result<Value, ApiError> {
    let value = serde_json::from_slice(bytes).map_err(|error| {
        ApiError::internal(format!(
            "failed to parse result artifact '{artifact_path}': {error}"
        ))
    })?;
    Ok(value)
}

fn derived_dataset_revision(
    dataset_id: &str,
    source_revision: &str,
    axes: &[AnalysisResultAxisResource],
    sources: &[AnalysisResultSourceArtifactRef],
) -> String {
    digest_json(&(
        ANALYSIS_RESULT_INDEX_SCHEMA_VERSION,
        dataset_id,
        source_revision,
        axes,
        sources,
    ))
}

fn derived_hysteresis_dataset_revision(
    dataset_id: &str,
    source_revision: &str,
    axes: &[AnalysisResultAxisResource],
    sources: &[AnalysisResultSourceArtifactRef],
    stage_lifecycle: Option<StageLifecycleState>,
) -> String {
    let data_revision = derived_dataset_revision(dataset_id, source_revision, axes, sources);
    digest_json(&(data_revision, stage_lifecycle.map(StageLifecycleState::as_str)))
}

fn digest_json<T: Serialize>(value: &T) -> String {
    let bytes = serde_json::to_vec(value).expect("result index values must serialize");
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn encode_path_segment(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn samples_path(run_id: &str, dataset_id: &str) -> String {
    format!(
        "/v2/sessions/current/analysis/results/runs/{}/datasets/{}/samples",
        encode_path_segment(run_id),
        encode_path_segment(dataset_id),
    )
}

fn axis_values_path(run_id: &str, dataset_id: &str, axis_id: &str) -> String {
    format!(
        "/v2/sessions/current/analysis/results/runs/{}/datasets/{}/axes/{}/values",
        encode_path_segment(run_id),
        encode_path_segment(dataset_id),
        encode_path_segment(axis_id),
    )
}

fn items_path(run_id: &str, dataset_id: &str, sample_id: &str) -> String {
    let base = format!(
        "/v2/sessions/current/analysis/results/runs/{}/datasets/{}/items",
        encode_path_segment(run_id),
        encode_path_segment(dataset_id),
    );
    if sample_id.is_empty() {
        base
    } else {
        format!("{base}?sample_id={}", encode_path_segment(sample_id))
    }
}

fn item_path(run_id: &str, dataset_id: &str, sample_id: &str, item_id: &str) -> String {
    if item_id.is_empty() {
        items_path(run_id, dataset_id, sample_id)
    } else {
        format!(
            "/v2/sessions/current/analysis/results/runs/{}/datasets/{}/items/{}",
            encode_path_segment(run_id),
            encode_path_segment(dataset_id),
            encode_path_segment(item_id),
        )
    }
}

fn projection_path(run_id: &str, dataset_id: &str, projection_id: &str) -> String {
    format!(
        "/v2/sessions/current/analysis/results/runs/{}/datasets/{}/projections/{}",
        encode_path_segment(run_id),
        encode_path_segment(dataset_id),
        encode_path_segment(projection_id),
    )
}

fn branch_points_path(run_id: &str, dataset_id: &str, branch_id: &str) -> String {
    format!(
        "/v2/sessions/current/analysis/results/runs/{}/datasets/{}/branches/{}/points",
        encode_path_segment(run_id),
        encode_path_segment(dataset_id),
        encode_path_segment(branch_id),
    )
}

fn format_frequency(value: f64) -> String {
    if value.abs() >= 1.0e9 {
        format!("{:.6} GHz", value / 1.0e9)
    } else {
        format!("{value:.6} Hz")
    }
}
fn bias_field_label(field: Option<[f64; 3]>) -> String {
    let Some(field) = field else {
        return "bias field unavailable".to_string();
    };
    let magnitude = field.iter().map(|value| value * value).sum::<f64>().sqrt();
    if !magnitude.is_finite() {
        return "bias field unavailable".to_string();
    }
    if magnitude.abs() >= 1.0e-3 {
        format!("μ₀H = {:.3} mT", magnitude * 1.0e3)
    } else {
        format!("μ₀H = {:.6} T", magnitude)
    }
}

fn parse_page_query(query: &HashMap<String, String>) -> Result<ParsedPageQuery, ApiError> {
    const ALLOWED_KEYS: &[&str] = &[
        "cursor",
        "limit",
        "stage_id",
        "product_kind",
        "search",
        "from_si",
        "to_si",
        "sample_id",
        "item_kind",
        "branch_id",
        "status",
        "has_field",
        "has_fields",
        "frequency_min_hz",
        "frequency_max_hz",
        "residual_max",
        "sort",
        "folder_path",
        "project_id",
    ];
    if let Some(key) = query
        .keys()
        .find(|key| !ALLOWED_KEYS.contains(&key.as_str()) && !key.starts_with("coordinate."))
    {
        return Err(ApiError::unprocessable(format!(
            "RESULT_INVALID_FILTER: unsupported query parameter '{key}'"
        )));
    }
    let limit = match query.get("limit") {
        None => DEFAULT_PAGE_LIMIT,
        Some(value) => value.parse::<usize>().map_err(|_| {
            ApiError::unprocessable("RESULT_INVALID_PAGE_LIMIT: limit must be an integer")
        })?,
    };
    if limit == 0 || limit > MAX_PAGE_LIMIT {
        return Err(ApiError::unprocessable(format!(
            "RESULT_INVALID_PAGE_LIMIT: limit must be between 1 and {MAX_PAGE_LIMIT}"
        )));
    }
    let parse_finite = |key: &str| -> Result<Option<f64>, ApiError> {
        query
            .get(key)
            .map(|value| {
                value
                    .parse::<f64>()
                    .ok()
                    .filter(|number| number.is_finite())
                    .ok_or_else(|| {
                        ApiError::unprocessable(format!(
                            "RESULT_INVALID_RANGE: {key} must be finite"
                        ))
                    })
            })
            .transpose()
    };
    let frequency_min_hz = parse_finite("frequency_min_hz")?;
    let frequency_max_hz = parse_finite("frequency_max_hz")?;
    if let (Some(min), Some(max)) = (frequency_min_hz, frequency_max_hz) {
        if min > max {
            return Err(ApiError::unprocessable(
                "RESULT_INVALID_RANGE: frequency_min_hz must not exceed frequency_max_hz",
            ));
        }
    }
    let residual_max = parse_finite("residual_max")?;
    if residual_max.is_some_and(|value| value < 0.0) {
        return Err(ApiError::unprocessable(
            "RESULT_INVALID_RANGE: residual_max must not be negative",
        ));
    }
    let has_field = parse_bool_filter(query, "has_field")?;
    let has_fields = parse_bool_filter(query, "has_fields")?;
    if let (Some(has_field), Some(has_fields)) = (has_field, has_fields) {
        if has_field != has_fields {
            return Err(ApiError::unprocessable(
                "RESULT_INVALID_FILTER: has_field and has_fields must agree",
            ));
        }
    }
    let has_field = has_field.or(has_fields);
    let from_si = parse_finite("from_si")?;
    let to_si = parse_finite("to_si")?;
    if let (Some(min), Some(max)) = (from_si, to_si) {
        if min > max {
            return Err(ApiError::unprocessable(
                "RESULT_INVALID_RANGE: from_si must not exceed to_si",
            ));
        }
    }
    if query
        .get("search")
        .is_some_and(|value| value.chars().count() > 128)
    {
        return Err(ApiError::unprocessable(
            "RESULT_INVALID_FILTER: search must be at most 128 characters",
        ));
    }
    let mut raw = BTreeMap::new();
    for (key, value) in query {
        if key != "cursor" {
            raw.insert(key.clone(), value.clone());
        }
    }
    let coordinate_tokens = query
        .iter()
        .filter_map(|(key, value)| {
            key.strip_prefix("coordinate.")
                .map(|axis| (axis.to_string(), value.clone()))
        })
        .collect::<BTreeMap<_, _>>();
    if coordinate_tokens.len() > 16 {
        return Err(ApiError::unprocessable(
            "RESULT_INVALID_FILTER: at most 16 coordinate filters are supported",
        ));
    }
    let sort = query.get("sort").cloned();
    validate_sort(sort.as_deref())?;
    validate_enum_filter(
        query.get("product_kind").map(String::as_str),
        "product_kind",
        &[
            "modal_eigen",
            "driven_response",
            "time_domain_spectrum",
            "dynamic_structure_factor",
            "hysteresis_loop",
        ],
    )?;
    validate_enum_filter(
        query.get("item_kind").map(String::as_str),
        "item_kind",
        &[
            "eigen_mode",
            "driven_frequency_point",
            "spectral_feature",
            "dsf_point",
        ],
    )?;
    Ok(ParsedPageQuery {
        cursor: query.get("cursor").cloned(),
        limit,
        stage_id: query.get("stage_id").cloned(),
        product_kind: query.get("product_kind").cloned(),
        search: query.get("search").cloned(),
        from_si,
        to_si,
        sample_id: query.get("sample_id").cloned(),
        item_kind: query.get("item_kind").cloned(),
        branch_id: query.get("branch_id").cloned(),
        status: query.get("status").cloned(),
        has_field,
        frequency_min_hz,
        frequency_max_hz,
        residual_max,
        sort,
        coordinate_tokens,
        raw,
    })
}

fn validate_enum_filter(
    value: Option<&str>,
    key: &str,
    supported: &[&str],
) -> Result<(), ApiError> {
    if let Some(value) = value {
        if !supported.contains(&value) {
            return Err(ApiError::unprocessable(format!(
                "RESULT_INVALID_FILTER: unsupported {key} '{value}'"
            )));
        }
    }
    Ok(())
}

fn parse_bool_filter(query: &HashMap<String, String>, key: &str) -> Result<Option<bool>, ApiError> {
    query
        .get(key)
        .map(|value| match value.as_str() {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err(ApiError::unprocessable(format!(
                "RESULT_INVALID_FILTER: {key} must be true or false"
            ))),
        })
        .transpose()
}

fn validate_sort(sort: Option<&str>) -> Result<(), ApiError> {
    let supported = [
        "dataset_id_asc",
        "dataset_id_desc",
        "sample_id_asc",
        "sample_id_desc",
        "sample_index_asc",
        "sample_index_desc",
        "branch_id_asc",
        "branch_id_desc",
        "frequency_asc",
        "frequency_desc",
        "display_index_asc",
        "display_index_desc",
        "item_id_asc",
        "item_id_desc",
    ];
    if let Some(sort) = sort {
        if !supported.contains(&sort) {
            return Err(ApiError::unprocessable(format!(
                "RESULT_INVALID_SORT: unsupported sort '{sort}'"
            )));
        }
    }
    Ok(())
}

fn sort_dataset_summaries(
    datasets: &mut [AnalysisResultDatasetSummaryResource],
    sort: Option<&str>,
) -> Result<(), ApiError> {
    match sort {
        None => {}
        Some("dataset_id_asc") => {
            datasets.sort_by(|left, right| left.dataset_id.cmp(&right.dataset_id))
        }
        Some("dataset_id_desc") => {
            datasets.sort_by(|left, right| right.dataset_id.cmp(&left.dataset_id))
        }
        Some(sort) => {
            return Err(ApiError::unprocessable(format!(
                "RESULT_INVALID_SORT: sort '{sort}' is not valid for dataset catalog"
            )));
        }
    }
    Ok(())
}

fn sort_samples(
    samples: &mut [AnalysisResultSampleIndexEntry],
    sort: Option<&str>,
) -> Result<(), ApiError> {
    match sort {
        None => {}
        Some("sample_id_asc") => {
            samples.sort_by(|left, right| left.sample_id.cmp(&right.sample_id))
        }
        Some("sample_id_desc") => {
            samples.sort_by(|left, right| right.sample_id.cmp(&left.sample_id))
        }
        Some("sample_index_asc") => samples.sort_by(|left, right| {
            left.sample_index
                .unwrap_or(u64::MAX)
                .cmp(&right.sample_index.unwrap_or(u64::MAX))
                .then_with(|| left.sample_id.cmp(&right.sample_id))
        }),
        Some("sample_index_desc") => samples.sort_by(|left, right| {
            right
                .sample_index
                .unwrap_or(u64::MIN)
                .cmp(&left.sample_index.unwrap_or(u64::MIN))
                .then_with(|| left.sample_id.cmp(&right.sample_id))
        }),
        Some(sort) => {
            return Err(ApiError::unprocessable(format!(
                "RESULT_INVALID_SORT: sort '{sort}' is not valid for samples"
            )));
        }
    }
    Ok(())
}

fn sort_items(
    items: &mut [AnalysisResultSpectralItemSummary],
    sort: Option<&str>,
) -> Result<(), ApiError> {
    match sort {
        None => {}
        Some("item_id_asc") => items.sort_by(|left, right| left.item_id.cmp(&right.item_id)),
        Some("item_id_desc") => items.sort_by(|left, right| right.item_id.cmp(&left.item_id)),
        Some("frequency_asc") => items.sort_by(|left, right| {
            left.frequency_hz
                .partial_cmp(&right.frequency_hz)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| left.item_id.cmp(&right.item_id))
        }),
        Some("frequency_desc") => items.sort_by(|left, right| {
            right
                .frequency_hz
                .partial_cmp(&left.frequency_hz)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| left.item_id.cmp(&right.item_id))
        }),
        Some("display_index_asc") => items.sort_by(|left, right| {
            left.display_index
                .unwrap_or(u64::MAX)
                .cmp(&right.display_index.unwrap_or(u64::MAX))
                .then_with(|| left.item_id.cmp(&right.item_id))
        }),
        Some("display_index_desc") => items.sort_by(|left, right| {
            right
                .display_index
                .unwrap_or(u64::MIN)
                .cmp(&left.display_index.unwrap_or(u64::MIN))
                .then_with(|| left.item_id.cmp(&right.item_id))
        }),
        Some(sort) => {
            return Err(ApiError::unprocessable(format!(
                "RESULT_INVALID_SORT: sort '{sort}' is not valid for items"
            )));
        }
    }
    Ok(())
}

fn query_digest(query: &ParsedPageQuery, resource: &str) -> String {
    digest_json(&(resource, &query.raw))
}

fn encode_cursor(
    dataset_revision: &str,
    query: &ParsedPageQuery,
    last_stable_id: &str,
    resource: &str,
) -> String {
    let cursor = ResultPageCursor {
        schema: 1,
        dataset_revision: dataset_revision.to_string(),
        query_digest: query_digest(query, resource),
        last_stable_id: last_stable_id.to_string(),
    };
    let bytes = serde_json::to_vec(&cursor).expect("cursor serializes");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn decode_cursor(cursor: &str) -> Result<ResultPageCursor, ApiError> {
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(cursor)
        .map_err(|_| {
            ApiError::bad_request("RESULT_INVALID_CURSOR: cursor is not valid base64url")
        })?;
    serde_json::from_slice(&bytes)
        .map_err(|_| ApiError::bad_request("RESULT_INVALID_CURSOR: cursor payload is invalid"))
}

fn cursor_start<'a, I>(
    ids: I,
    dataset_revision: &str,
    query: &ParsedPageQuery,
    resource: &str,
) -> Result<usize, ApiError>
where
    I: Iterator<Item = &'a str>,
{
    let Some(cursor) = query.cursor.as_deref() else {
        return Ok(0);
    };
    let cursor = decode_cursor(cursor)?;
    if cursor.schema != 1
        || cursor.dataset_revision != dataset_revision
        || cursor.query_digest != query_digest(query, resource)
    {
        return Err(ApiError::conflict_with_code(
            "RESULT_PAGE_CURSOR_STALE",
            "result page cursor is stale for the current dataset revision, query, or resource",
        ));
    }
    let ids = ids.collect::<Vec<_>>();
    ids.iter()
        .position(|id| *id == cursor.last_stable_id)
        .map(|index| index + 1)
        .ok_or_else(|| {
            ApiError::conflict_with_code(
                "RESULT_PAGE_CURSOR_STALE",
                format!(
                    "cursor stable id '{}' is no longer present",
                    cursor.last_stable_id
                ),
            )
        })
}

fn validate_coordinate_filters(
    dataset: &ResultDatasetIndex,
    query: &ParsedPageQuery,
) -> Result<(), ApiError> {
    for (axis_id, token) in &query.coordinate_tokens {
        let values = dataset.axis_values.get(axis_id).ok_or_else(|| {
            ApiError::unprocessable(format!(
                "RESULT_INVALID_AXIS_FILTER: unknown axis '{axis_id}'"
            ))
        })?;
        if !values.iter().any(|value| value.token == *token) {
            return Err(ApiError::unprocessable(format!(
                "RESULT_UNKNOWN_AXIS_VALUE_TOKEN: unknown value token '{token}' for axis '{axis_id}'"
            )));
        }
    }
    Ok(())
}

fn validate_axis_range_filter(
    dataset: &ResultDatasetIndex,
    axis_id: &str,
    query: &ParsedPageQuery,
) -> Result<(), ApiError> {
    if (query.from_si.is_some() || query.to_si.is_some())
        && dataset
            .manifest
            .axes
            .iter()
            .find(|axis| axis.axis_id == axis_id)
            .is_some_and(|axis| axis.value_kind != "scalar")
    {
        return Err(ApiError::unprocessable(format!(
            "RESULT_INVALID_RANGE: axis '{axis_id}' does not publish scalar SI values"
        )));
    }
    Ok(())
}

fn axis_value_matches(value: &AnalysisResultAxisValueResource, query: &ParsedPageQuery) -> bool {
    let search_matches = query.search.as_deref().is_none_or(|search| {
        let search = search.to_lowercase();
        value.token.to_lowercase().contains(&search)
            || value
                .label
                .as_deref()
                .is_some_and(|label| label.to_lowercase().contains(&search))
            || value
                .category
                .as_deref()
                .is_some_and(|category| category.to_lowercase().contains(&search))
            || value
                .entity_ref
                .as_deref()
                .is_some_and(|entity| entity.to_lowercase().contains(&search))
    });
    let range_matches = value.scalar_si.is_none_or(|scalar| {
        query.from_si.is_none_or(|from| scalar >= from) && query.to_si.is_none_or(|to| scalar <= to)
    });
    let status_matches = query
        .status
        .as_deref()
        .is_none_or(|status| status == value.status);
    search_matches && range_matches && status_matches
}

fn sample_matches(sample: &AnalysisResultSampleIndexEntry, query: &ParsedPageQuery) -> bool {
    if query
        .sample_id
        .as_deref()
        .is_some_and(|sample_id| sample_id != sample.sample_id)
    {
        return false;
    }
    if query.status.as_deref().is_some_and(|status| {
        status != sample.status.completeness && status != sample.status.resource
    }) {
        return false;
    }
    if query.search.as_deref().is_some_and(|search| {
        let search = search.to_lowercase();
        !sample.sample_id.to_lowercase().contains(&search)
            && !sample.coordinates.iter().any(|coordinate| {
                coordinate.token.to_lowercase().contains(&search)
                    || coordinate
                        .label
                        .as_deref()
                        .is_some_and(|label| label.to_lowercase().contains(&search))
            })
    }) {
        return false;
    }
    query.coordinate_tokens.iter().all(|(axis_id, token)| {
        sample
            .coordinates
            .iter()
            .any(|coordinate| &coordinate.axis_id == axis_id && &coordinate.token == token)
    })
}

fn item_matches(
    item: &AnalysisResultSpectralItemSummary,
    query: &ParsedPageQuery,
    dataset: &ResultDatasetIndex,
) -> bool {
    if query
        .sample_id
        .as_deref()
        .is_some_and(|sample_id| sample_id != item.sample_id)
    {
        return false;
    }
    if query.item_kind.as_deref().is_some_and(|kind| {
        serde_json::to_value(&item.item_kind)
            .ok()
            .and_then(|value| value.as_str().map(str::to_string))
            .as_deref()
            != Some(kind)
    }) {
        return false;
    }
    if query
        .branch_id
        .as_deref()
        .is_some_and(|branch| item.branch_id.as_deref() != Some(branch))
    {
        return false;
    }
    if query
        .status
        .as_deref()
        .is_some_and(|status| status != item.status.completeness && status != item.status.resource)
    {
        return false;
    }
    if query
        .has_field
        .is_some_and(|has_field| item.field_ref.is_some() != has_field)
    {
        return false;
    }
    if query
        .frequency_min_hz
        .is_some_and(|min| item.frequency_hz.is_none_or(|frequency| frequency < min))
    {
        return false;
    }
    if query
        .frequency_max_hz
        .is_some_and(|max| item.frequency_hz.is_none_or(|frequency| frequency > max))
    {
        return false;
    }
    if query.residual_max.is_some_and(|max| {
        item.quality
            .residual_relative_l2
            .is_none_or(|residual| residual > max)
    }) {
        return false;
    }
    if query.search.as_deref().is_some_and(|search| {
        let search = search.to_lowercase();
        !item.item_id.to_lowercase().contains(&search)
            && !item
                .branch_id
                .as_deref()
                .is_some_and(|branch| branch.to_lowercase().contains(&search))
            && !item.detail_resource.to_lowercase().contains(&search)
    }) {
        return false;
    }
    if !query.coordinate_tokens.is_empty() {
        dataset
            .samples
            .iter()
            .find(|sample| sample.sample_id == item.sample_id)
            .is_some_and(|sample| {
                query.coordinate_tokens.iter().all(|(axis_id, token)| {
                    sample.coordinates.iter().any(|coordinate| {
                        &coordinate.axis_id == axis_id && &coordinate.token == token
                    })
                })
            })
    } else {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::router_v2::handlers::analysis::frequency_domain::FrequencyDomainArtifactExtras;
    use crate::router_v2::handlers::analysis::spin_wave_response::SpinWavePeakResource;

    #[test]
    fn accepted_response_reader_tests_compact_sweep_projects_native_amplitude() {
        let index = |schema: &str, amplitude: f64| {
            let payload = serde_json::from_value(serde_json::json!({
                "schema_version": schema, "status": "ready", "complete": true,
                "points": [
                    {"frequency_index": 0, "frequency_hz": 1e9, "response_amplitude": amplitude},
                    {"frequency_index": 1, "frequency_hz": 2e9}
                ]
            })).unwrap();
            build_response_index(payload, "source".into(), "run", "stage", "response.json").unwrap()
        };
        let ready = index("magnetic_response_sweep.v3", 0.25);
        let projection = &ready.projections["response-sweep"];
        let points = &projection.series[0].points;
        assert!(projection.unsupported_reason.is_none());
        assert_eq!(projection.axis_mapping["y"], "response_amplitude");
        assert_eq!(projection.axis_units["y"], "1");
        assert_eq!((points[0].x, points[0].y, points[0].value), (Some(1e9), Some(0.25), Some(0.25)));
        assert_eq!(points[1].y, None);
        assert_eq!(points[0].item_id, projection.selection_index[0].item_id);
        let updated = index("magnetic_response_sweep.v3", 0.50);
        assert_ne!(projection.projection_revision, updated.projections["response-sweep"].projection_revision);

        let legacy = index("magnetic_response_sweep.v2", 0.25);
        let projection = &legacy.projections["response-sweep"];
        assert!(projection.unsupported_reason.is_some());
        assert_eq!(projection.series[0].points[0].y, None);
    }

    #[test]
    fn generation_binding_replaces_every_payload_generation_query_without_changing_legacy_keys() {
        let payload_key = "/v2/data/fields/m/samples/vector?view=complex&expected_artifact_generation_id=old&%65xpected_artifact_generation_id=older#mode";
        let bound = bind_field_resource_key_to_generation(payload_key, Some("sha256:current"));

        assert_eq!(
            bound,
            "/v2/data/fields/m/samples/vector?view=complex&expected_artifact_generation_id=sha256:current#mode"
        );
        assert_eq!(
            bound.matches("expected_artifact_generation_id=").count(),
            1
        );
        assert_eq!(
            bind_field_resource_key_to_generation(payload_key, None),
            payload_key
        );
    }

    fn v3_spectrum_with_signed_wavevector_samples() -> FrequencyDomainSpectrumV3ArtifactPayload {
        let participation = serde_json::json!({
            "schema_version": "modal_component_participation.v1",
            "definition_id": "volume_weighted_complex_l2_fraction.v1",
            "status": "unavailable",
            "quantity_id": "m",
            "quantity_symbol": "m",
            "unit": "1",
            "component_basis": "global_xyz",
            "integration_method": "not_available",
            "qualification": "unvalidated",
            "provenance": {"solver_device": "cpu", "observable_lane": "reference"},
            "objects": [],
            "unavailable": {"reason_code": "not_computed", "detail": "fixture"}
        });
        let mode = |mode_id: &str, raw_mode_index: u64, branch_id: u64, frequency_hz: f64| {
            serde_json::json!({
                "mode_id": mode_id,
                "raw_mode_index": raw_mode_index,
                "branch_id": branch_id,
                "frequency_hz": frequency_hz,
                "residual_relative_l2": null,
                "component_participation": participation.clone()
            })
        };
        let sample = |sample_id: &str, sample_index: u64, kx: f64, modes: Vec<Value>| {
            serde_json::json!({
                "sample_id": sample_id,
                "sample_index": sample_index,
                "k_vector": [kx, 0.0, 0.0],
                "modes": modes
            })
        };
        serde_json::from_value(serde_json::json!({
            "schema_version": "eigen_spectrum.v3",
            "samples": [
                sample("sample:k-negative", 0, -1.0, vec![
                    mode("mode:k-negative:0", 0, 10, 1.0e9)
                ]),
                sample("sample:k-zero", 1, 0.0, vec![
                    mode("mode:k-zero:degenerate-a", 0, 20, 2.0e9),
                    mode("mode:k-zero:degenerate-b", 1, 21, 2.0e9)
                ]),
                sample("sample:k-positive", 2, 1.0, vec![
                    mode("mode:k-positive:0", 0, 30, 3.0e9)
                ])
            ]
        }))
        .expect("V3 spectrum fixture")
    }

    #[test]
    fn artifact_snapshot_binds_raw_bytes_including_insignificant_whitespace() {
        let first = br#"{"generation":1}"#;
        let second = br#"{ "generation": 1 }"#;
        let (value, revision) =
            decode_result_artifact_snapshot(&first[..], "fixture.json", 100).unwrap();
        let (other_value, other_revision) =
            decode_result_artifact_snapshot(&second[..], "fixture.json", 100).unwrap();
        assert_eq!(value, other_value);
        assert_eq!(revision, format!("sha256:{:x}", Sha256::digest(first)));
        assert_ne!(revision, other_revision);
    }

    #[test]
    fn artifact_snapshot_reads_no_more_than_budget_plus_one_byte() {
        let bytes = br#"{"generation":1}"#;
        assert!(
            decode_result_artifact_snapshot(&bytes[..], "fixture.json", bytes.len() as u64).is_ok()
        );
        let mut reader = std::io::Cursor::new(&bytes[..]);
        let error = decode_result_artifact_snapshot(&mut reader, "fixture.json", 4).unwrap_err();
        assert!(error.message.starts_with("RESULT_ARTIFACT_BYTE_LIMIT:"));
        assert_eq!(reader.position(), 5);
    }

    #[test]
    fn artifact_snapshot_rejects_truncated_json_and_read_errors() {
        assert!(
            decode_result_artifact_snapshot(&br#"{"generation":"#[..], "fixture.json", 100)
                .is_err()
        );
        struct FailedRead;
        impl Read for FailedRead {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "injected reader failure",
                ))
            }
        }
        let error = decode_result_artifact_snapshot(FailedRead, "fixture.json", 100).unwrap_err();
        assert!(error.message.contains("injected reader failure"));
    }

    #[test]
    fn artifact_snapshot_does_not_reopen_a_replaced_generation_after_read() {
        struct TestFile(std::path::PathBuf);
        impl Drop for TestFile {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        struct ReplaceOnEof {
            file: std::fs::File,
            path: std::path::PathBuf,
            replaced: bool,
        }
        impl Read for ReplaceOnEof {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                let count = self.file.read(buffer)?;
                if count == 0 && !self.replaced {
                    std::fs::write(&self.path, br#"{"generation":2}"#)?;
                    self.replaced = true;
                }
                Ok(count)
            }
        }
        let owned = TestFile(
            std::env::temp_dir().join(format!("result-snapshot-{}.json", uuid::Uuid::new_v4())),
        );
        let original = br#"{"generation":1}"#;
        std::fs::write(&owned.0, original).unwrap();
        let reader = ReplaceOnEof {
            file: std::fs::File::open(&owned.0).unwrap(),
            path: owned.0.clone(),
            replaced: false,
        };
        let (value, digest) = decode_result_artifact_snapshot(reader, "fixture.json", 100).unwrap();
        assert_eq!(value["generation"], 1);
        assert_eq!(digest, format!("sha256:{:x}", Sha256::digest(original)));
        assert_eq!(
            serde_json::from_slice::<Value>(&std::fs::read(&owned.0).unwrap()).unwrap()
                ["generation"],
            2
        );
    }

    #[test]
    fn dataset_and_projection_revisions_bind_the_snapshot_digest() {
        let payload = gamma_projection_fixture();
        let bytes = serde_json::to_vec(&payload).unwrap();
        let mut changed_bytes = bytes.clone();
        changed_bytes.push(b' ');
        let (_, digest) =
            decode_result_artifact_snapshot(&bytes[..], "gamma.json", MAX_RESULT_ARTIFACT_BYTES)
                .unwrap();
        let (_, changed_digest) = decode_result_artifact_snapshot(
            &changed_bytes[..],
            "gamma.json",
            MAX_RESULT_ARTIFACT_BYTES,
        )
        .unwrap();
        let first =
            build_gamma_index(payload.clone(), digest.clone(), "run:test", "stage:test").unwrap();
        let second =
            build_gamma_index(payload, changed_digest.clone(), "run:test", "stage:test").unwrap();
        assert_eq!(first.manifest.source_artifacts[0].revision, digest);
        assert_eq!(second.manifest.source_artifacts[0].revision, changed_digest);
        assert_ne!(
            first.manifest.dataset_revision,
            second.manifest.dataset_revision
        );
        for projection in first.projections.values() {
            assert_eq!(projection.dataset_revision, first.manifest.dataset_revision);
        }
        assert!(!first.projections.is_empty());
    }

    #[test]
    fn page_limit_is_bounded_and_finite_ranges_are_validated() {
        let query = HashMap::from([(String::from("limit"), String::from("501"))]);
        let error = parse_page_query(&query).expect_err("limit must be rejected");
        assert!(error.message.starts_with("RESULT_INVALID_PAGE_LIMIT"));

        let query = HashMap::from([
            (String::from("frequency_min_hz"), String::from("2")),
            (String::from("frequency_max_hz"), String::from("1")),
        ]);
        let error = parse_page_query(&query).expect_err("reversed range must be rejected");
        assert!(error.message.starts_with("RESULT_INVALID_RANGE"));
    }

    #[test]
    fn cursor_binds_revision_and_query_without_exposing_offset() {
        let query =
            parse_page_query(&HashMap::from([(String::from("limit"), String::from("2"))])).unwrap();
        let encoded = encode_cursor("sha256:revision", &query, "sample-0001", "samples");
        assert!(!encoded.contains("sample-0001"));
        let next_query = parse_page_query(&HashMap::from([
            (String::from("cursor"), encoded.clone()),
            (String::from("limit"), String::from("2")),
        ]))
        .unwrap();
        assert_eq!(
            cursor_start(
                ["sample-0000", "sample-0001", "sample-0002"].into_iter(),
                "sha256:revision",
                &next_query,
                "samples"
            )
            .unwrap(),
            2
        );
        let stale = parse_page_query(&HashMap::from([
            (String::from("cursor"), encoded.clone()),
            (String::from("limit"), String::from("3")),
        ]))
        .unwrap();
        let error = cursor_start(
            ["sample-0000", "sample-0001"].into_iter(),
            "sha256:revision",
            &stale,
            "samples",
        )
        .expect_err("changed query must stale");
        assert_eq!(error.code.as_deref(), Some("RESULT_PAGE_CURSOR_STALE"));

        let cross_resource_query = parse_page_query(&HashMap::from([
            (String::from("cursor"), encoded),
            (String::from("limit"), String::from("2")),
        ]))
        .unwrap();
        let error = cursor_start(
            ["sample-0000", "sample-0001"].into_iter(),
            "sha256:revision",
            &cross_resource_query,
            "items",
        )
        .expect_err("a samples cursor must not be accepted by items");
        assert_eq!(error.code.as_deref(), Some("RESULT_PAGE_CURSOR_STALE"));
    }

    #[test]
    fn frequency_labels_are_display_only() {
        assert_eq!(format_frequency(2.5e9), "2.500000 GHz");
    }

    #[test]
    fn query_filters_are_bounded_and_has_fields_alias_is_consistent() {
        let query = HashMap::from([(String::from("unknown"), String::from("value"))]);
        let error = parse_page_query(&query).expect_err("unknown filters must be rejected");
        assert!(error.message.starts_with("RESULT_INVALID_FILTER"));

        let query = HashMap::from([(String::from("item_kind"), String::from("mode"))]);
        let error = parse_page_query(&query).expect_err("unknown item kinds must be rejected");
        assert!(error.message.starts_with("RESULT_INVALID_FILTER"));

        let query = HashMap::from([(String::from("search"), "x".repeat(129))]);
        let error = parse_page_query(&query).expect_err("search must be bounded");
        assert!(error.message.starts_with("RESULT_INVALID_FILTER"));

        let query = (1..=17)
            .map(|index| (format!("coordinate.axis-{index}"), String::from("v")))
            .collect::<HashMap<_, _>>();
        let error = parse_page_query(&query).expect_err("coordinate filters must be bounded");
        assert!(error.message.starts_with("RESULT_INVALID_FILTER"));

        let query = HashMap::from([(String::from("has_fields"), String::from("true"))]);
        assert_eq!(parse_page_query(&query).unwrap().has_field, Some(true));
    }

    #[test]
    fn published_hysteresis_product_kind_is_a_valid_catalog_filter() {
        let query = HashMap::from([(
            String::from("product_kind"),
            String::from("hysteresis_loop"),
        )]);
        let parsed = parse_page_query(&query)
            .expect("the published hysteresis product must be queryable");
        assert_eq!(parsed.product_kind.as_deref(), Some("hysteresis_loop"));

        let invalid = HashMap::from([(
            String::from("product_kind"),
            String::from("hysteresis_looop"),
        )]);
        let error = parse_page_query(&invalid)
            .expect_err("unpublished product kinds must still be rejected");
        assert!(error.message.starts_with("RESULT_INVALID_FILTER"));
    }

    #[test]
    fn field_sweep_items_keep_their_owner_identity_and_encode_resource_paths() {
        let mesh_ref = Some(AnalysisResultMeshRef {
            mesh_id: "mesh/test".to_string(),
            mesh_revision: Some("mesh-rev-1".to_string()),
            topology_fingerprint: Some(
                "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                    .to_string(),
            ),
        });
        let durable_mode = FrequencyDomainFieldSweepModePayload {
            mode_artifact_path: Some("eigen/modes/sample_0000/mode_0003.json".to_string()),
            mode_field_id: Some(" field/1:α ".to_string()),
            mode_field_resource_key: None,
            ..FrequencyDomainFieldSweepModePayload {
                sample_id: "sample/1".to_string(),
                mode_id: "mode/1".to_string(),
                raw_mode_index: 3,
                branch_id: Some(7),
                frequency_hz: 2.5e9,
                angular_frequency_rad_per_s: 2.5e9,
                mode_artifact_path: None,
                mode_field_id: Some("field-1".to_string()),
                mode_field_resource_key: Some("data/fields/field-1".to_string()),
                residual_relative_l2: Some(1.0e-8),
                source_revision: "revision-1".to_string(),
                field_status: Some("ready".to_string()),
                status: "ready".to_string(),
                mode_field_available: Some(true),
                extra: FrequencyDomainArtifactExtras(BTreeMap::new()),
            }
        };
        let durable_payload = serde_json::to_value(&durable_mode).unwrap();
        assert_eq!(durable_payload["mode_field_available"], true);
        let mut invalid_availability = durable_payload.clone();
        invalid_availability["mode_field_available"] = serde_json::json!("false");
        assert!(
            serde_json::from_value::<FrequencyDomainFieldSweepModePayload>(invalid_availability)
                .is_err()
        );
        let durable_item = field_sweep_item(
            "run/1",
            "dataset/1",
            "sample/1",
            "revision-1",
            durable_mode.clone(),
            mesh_ref.clone(),
        );
        assert_eq!(durable_item.status.completeness, "ready");
        assert_eq!(durable_item.field_ref.as_ref().unwrap().field_id, " field/1:α ");
        assert_eq!(
            durable_item.field_ref.as_ref().unwrap().resource_key,
            "/v2/sessions/current/data/fields/%20field%2F1%3A%CE%B1%20/samples/vector?phase_rad=0&view=phase_rotated_real",
        );
        let mut provided_mode = durable_mode.clone();
        provided_mode.mode_field_resource_key = Some(
            "/v2/data/fields/m/samples/vector?view=complex&expected_artifact_generation_id=old"
                .to_string(),
        );
        let generation_bound_item = field_sweep_item_with_generation(
            "run/1",
            "dataset/1",
            "sample/1",
            "revision-1",
            provided_mode,
            mesh_ref.clone(),
            Some("sha256:captured"),
        );
        assert_eq!(
            generation_bound_item.field_ref.as_ref().unwrap().resource_key,
            "/v2/data/fields/m/samples/vector?view=complex&expected_artifact_generation_id=sha256:captured"
        );
        assert_eq!(
            serde_json::to_value(&durable_mode).unwrap(),
            durable_payload
        );

        let mut unavailable_mode = durable_mode.clone();
        unavailable_mode.mode_field_available = Some(false);
        let unavailable_item = field_sweep_item(
            "run/1",
            "dataset/1",
            "sample/1",
            "revision-1",
            unavailable_mode,
            mesh_ref.clone(),
        );
        assert!(unavailable_item.field_ref.is_none());
        assert_eq!(unavailable_item.status.completeness, "spectrum_only");

        let item = field_sweep_item(
            "run/1",
            "dataset/1",
            "sample/1",
            "revision-1",
            FrequencyDomainFieldSweepModePayload {
                sample_id: "sample/1".to_string(),
                mode_id: "mode/1".to_string(),
                raw_mode_index: 3,
                branch_id: Some(7),
                frequency_hz: 2.5e9,
                angular_frequency_rad_per_s: 2.5e9,
                mode_artifact_path: None,
                mode_field_id: Some("field-1".to_string()),
                mode_field_resource_key: Some("data/fields/field-1".to_string()),
                residual_relative_l2: Some(1.0e-8),
                source_revision: "revision-1".to_string(),
                field_status: Some("ready".to_string()),
                status: "ready".to_string(),
                mode_field_available: None,
                extra: FrequencyDomainArtifactExtras(BTreeMap::new()),
            },
            mesh_ref,
        );

        assert_eq!(item.sample_id, "sample/1");
        assert_eq!(item.status.completeness, "ready");
        assert_eq!(
            item.detail_resource,
            "/v2/sessions/current/analysis/results/runs/run%2F1/datasets/dataset%2F1/items/mode%2F1",
        );
        assert_eq!(
            item.field_ref
                .as_ref()
                .and_then(|field| field.mesh_ref.as_ref())
                .and_then(|mesh| mesh.topology_fingerprint.as_deref()),
            Some("sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
        );

        let spectrum_only = field_sweep_item(
            "run/1",
            "dataset/1",
            "sample/1",
            "revision-1",
            FrequencyDomainFieldSweepModePayload {
                sample_id: "sample/1".to_string(),
                mode_id: "mode/without-mesh".to_string(),
                raw_mode_index: 4,
                branch_id: None,
                frequency_hz: 2.5e9,
                angular_frequency_rad_per_s: 2.5e9,
                mode_artifact_path: None,
                mode_field_id: Some("field-2".to_string()),
                mode_field_resource_key: Some("data/fields/field-2".to_string()),
                residual_relative_l2: None,
                source_revision: "revision-1".to_string(),
                field_status: Some("ready".to_string()),
                status: "ready".to_string(),
                mode_field_available: None,
                extra: FrequencyDomainArtifactExtras(BTreeMap::new()),
            },
            None,
        );
        assert!(spectrum_only.field_ref.is_none());
        assert_eq!(
            spectrum_only.status.reason_code.as_deref(),
            Some("field_mesh_identity_not_published")
        );
    }

    #[test]
    fn result_resource_paths_encode_sample_query_values() {
        assert_eq!(
            items_path("run/1", "dataset/1", "sample/1"),
            "/v2/sessions/current/analysis/results/runs/run%2F1/datasets/dataset%2F1/items?sample_id=sample%2F1",
        );
        assert_eq!(
            axis_values_path("run/1", "dataset/1", "bias/field"),
            "/v2/sessions/current/analysis/results/runs/run%2F1/datasets/dataset%2F1/axes/bias%2Ffield/values",
        );
    }

    #[test]
    fn spectrum_scope_metadata_keeps_legacy_unknown_empty_and_invalid_distinct() {
        let absent = spectrum_output_scope_metadata_from_snapshot(None).unwrap();
        assert_eq!(absent.requested_scopes, None);
        assert_eq!(absent.source_manifest_digest, None);

        let legacy = spectrum_output_scope_metadata_from_snapshot(Some((
            serde_json::json!({"schema_version": "frequency_domain_manifest.v1"}),
            "sha256:legacy-manifest".to_string(),
        )))
        .unwrap();
        assert_eq!(legacy.requested_scopes, None);
        assert_eq!(legacy.source_manifest_digest.as_deref(), Some("sha256:legacy-manifest"));
        let legacy_index = build_spectrum_v3_index(
            v3_spectrum_with_signed_wavevector_samples(),
            "sha256:spectrum".to_string(),
            "run",
            "stage",
            legacy,
        )
        .unwrap();
        let legacy_manifest = serde_json::to_value(&legacy_index.manifest).unwrap();
        assert!(legacy_manifest.get("spectrum_output_scopes").is_none());
        assert_eq!(
            legacy_index.manifest.source_artifacts[1].revision,
            "sha256:legacy-manifest"
        );

        let empty = spectrum_output_scope_metadata_from_snapshot(Some((
            serde_json::json!({
                "schema_version": "frequency_domain_manifest.v1",
                "spectrum_output_scopes": []
            }),
            "sha256:empty-scopes".to_string(),
        )))
        .unwrap();
        assert_eq!(empty.requested_scopes, Some(Vec::new()));
        let empty_index = build_spectrum_v3_index(
            v3_spectrum_with_signed_wavevector_samples(),
            "sha256:spectrum".to_string(),
            "run",
            "stage",
            empty,
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(&empty_index.manifest).unwrap()["spectrum_output_scopes"],
            serde_json::json!([])
        );

        for invalid_scope in [
            serde_json::json!("per_sample"),
            serde_json::json!(["per_sample", "unsupported"]),
            serde_json::json!(null),
            serde_json::json!(false),
        ] {
            let error = spectrum_output_scope_metadata_from_snapshot(Some((
                serde_json::json!({
                    "schema_version": "frequency_domain_manifest.v1",
                    "spectrum_output_scopes": invalid_scope
                }),
                "sha256:invalid-scopes".to_string(),
            )))
            .expect_err("malformed or unsupported scope declarations must fail closed");
            assert!(error.message.contains("spectrum_output_scopes"));
        }
    }

    #[test]
    fn spectrum_v3_scope_manifest_preserves_signed_k_samples_and_degenerate_modes() {
        let scope_metadata = spectrum_output_scope_metadata_from_snapshot(Some((
            serde_json::json!({
                "schema_version": "frequency_domain_manifest.v1",
                "spectrum_output_scopes": ["per_sample", "global"]
            }),
            "sha256:scope-manifest".to_string(),
        )))
        .unwrap();
        let index = build_spectrum_v3_index(
            v3_spectrum_with_signed_wavevector_samples(),
            "sha256:spectrum".to_string(),
            "run:scope",
            "stage:scope",
            scope_metadata,
        )
        .unwrap();

        assert_eq!(
            index.manifest.spectrum_output_scopes,
            Some(vec![
                AnalysisResultSpectrumOutputScope::PerSample,
                AnalysisResultSpectrumOutputScope::Global,
            ])
        );
        assert_eq!(
            index
                .samples
                .iter()
                .map(|sample| sample.sample_id.as_str())
                .collect::<Vec<_>>(),
            vec!["sample:k-negative", "sample:k-zero", "sample:k-positive"]
        );
        assert_eq!(
            index.samples[0].items_resource,
            items_path(
                "run:scope",
                &index.manifest.dataset_id,
                "sample:k-negative"
            )
        );
        assert_eq!(
            index.samples[1].items_resource,
            items_path("run:scope", &index.manifest.dataset_id, "sample:k-zero")
        );
        assert_eq!(
            index.samples[2].items_resource,
            items_path(
                "run:scope",
                &index.manifest.dataset_id,
                "sample:k-positive"
            )
        );
        assert_eq!(
            index.manifest.item_index_resource,
            items_path("run:scope", &index.manifest.dataset_id, "")
        );
        assert_eq!(
            index.samples[0].coordinates[0].vector3_si,
            Some([-1.0, 0.0, 0.0])
        );
        assert_eq!(
            index.samples[1].coordinates[0].vector3_si,
            Some([0.0, 0.0, 0.0])
        );
        assert_eq!(
            index.samples[2].coordinates[0].vector3_si,
            Some([1.0, 0.0, 0.0])
        );
        assert_eq!(
            index
                .items
                .iter()
                .map(|item| item.item_id.as_str())
                .collect::<Vec<_>>(),
            vec![
                "mode:k-negative:0",
                "mode:k-zero:degenerate-a",
                "mode:k-zero:degenerate-b",
                "mode:k-positive:0",
            ]
        );
        let degenerate_modes = index
            .items
            .iter()
            .filter(|item| item.sample_id == "sample:k-zero")
            .collect::<Vec<_>>();
        assert_eq!(degenerate_modes.len(), 2);
        assert_eq!(degenerate_modes[0].frequency_hz, degenerate_modes[1].frequency_hz);
        assert_ne!(degenerate_modes[0].item_id, degenerate_modes[1].item_id);
        assert_eq!(degenerate_modes[0].branch_id.as_deref(), Some("20"));
        assert_eq!(degenerate_modes[1].branch_id.as_deref(), Some("21"));
        assert_eq!(index.manifest.source_artifacts.len(), 2);
        assert_eq!(
            index.manifest.source_artifacts[1].artifact,
            "frequency_domain/manifest.v1.json"
        );
        assert_eq!(
            index.manifest.source_artifacts[1].revision,
            "sha256:scope-manifest"
        );
    }

    #[test]
    fn spectrum_v3_manifest_digest_changes_dataset_revision() {
        let payload = v3_spectrum_with_signed_wavevector_samples();
        let scope_metadata = |manifest_digest: &str| SpectrumOutputScopeMetadata {
            requested_scopes: Some(vec![AnalysisResultSpectrumOutputScope::PerSample]),
            source_manifest_digest: Some(manifest_digest.to_string()),
        };
        let first = build_spectrum_v3_index(
            payload.clone(),
            "sha256:spectrum".to_string(),
            "run:scope",
            "stage:scope",
            scope_metadata("sha256:manifest-one"),
        )
        .unwrap();
        let second = build_spectrum_v3_index(
            payload,
            "sha256:spectrum".to_string(),
            "run:scope",
            "stage:scope",
            scope_metadata("sha256:manifest-two"),
        )
        .unwrap();

        assert_ne!(
            first.manifest.dataset_revision,
            second.manifest.dataset_revision
        );
        assert_eq!(first.samples[0].source_revision, "sha256:spectrum");
        assert_eq!(
            first.manifest.source_artifacts[1].revision,
            "sha256:manifest-one"
        );
        assert_eq!(
            second.manifest.source_artifacts[1].revision,
            "sha256:manifest-two"
        );
    }

    #[test]
    fn spectrum_v3_items_project_durable_field_identity_without_mutating_payload() {
        let mode: FrequencyDomainSpectrumV3ModePayload = serde_json::from_value(serde_json::json!({
            "mode_id": "sample-0000/mode-0000",
            "raw_mode_index": 0,
            "frequency_hz": 1.0e9,
            "mode_field_id": "analysis:eigen:field/α",
            "residual_relative_l2": 1.0e-8,
            "component_participation": {
                "schema_version": "modal_component_participation.v1",
                "definition_id": "volume_weighted_complex_l2_fraction.v1",
                "status": "unavailable", "quantity_id": "m", "quantity_symbol": "m",
                "unit": "1", "component_basis": "global_xyz",
                "integration_method": "not_available", "qualification": "unvalidated",
                "provenance": {"solver_device": "cpu", "observable_lane": "reference"},
                "objects": [],
                "unavailable": {"reason_code": "not_computed", "detail": "fixture"}
            }
        })).unwrap();
        let mut mode = mode;
        mode.mode_field_available = Some(true);
        let before = serde_json::to_value(&mode).unwrap();
        assert_eq!(before["mode_field_available"], true);
        let mut invalid_availability = before.clone();
        invalid_availability["mode_field_available"] = serde_json::json!("false");
        assert!(
            serde_json::from_value::<FrequencyDomainSpectrumV3ModePayload>(invalid_availability)
                .is_err()
        );
        let item = spectrum_v3_item("run", "dataset", "sample", "revision", mode.clone(), None);
        assert_eq!(item.field_ref.as_ref().unwrap().field_id, "analysis:eigen:field/α");
        assert_eq!(item.field_ref.as_ref().unwrap().resource_key,
            "/v2/sessions/current/data/fields/analysis%3Aeigen%3Afield%2F%CE%B1/samples/vector?phase_rad=0&view=phase_rotated_real");
        let generation_bound_fallback = spectrum_v3_item_with_generation(
            "run",
            "dataset",
            "sample",
            "revision",
            mode.clone(),
            None,
            Some("sha256:captured"),
        );
        let fallback_key = &generation_bound_fallback
            .field_ref
            .as_ref()
            .expect("fallback field reference should remain available")
            .resource_key;
        assert!(fallback_key.ends_with("expected_artifact_generation_id=sha256:captured"));
        assert_eq!(fallback_key.matches("expected_artifact_generation_id=").count(), 1);
        assert_eq!(serde_json::to_value(&mode).unwrap(), before);
        let mut legacy_mode = mode.clone();
        legacy_mode.mode_field_available = None;
        let legacy_item =
            spectrum_v3_item("run", "dataset", "sample", "revision", legacy_mode, None);
        assert!(legacy_item.field_ref.is_some());
        let mut unavailable_mode = mode.clone();
        unavailable_mode.mode_field_available = Some(false);
        let unavailable_item = spectrum_v3_item(
            "run",
            "dataset",
            "sample",
            "revision",
            unavailable_mode,
            None,
        );
        assert!(unavailable_item.field_ref.is_none());
        assert_eq!(unavailable_item.status.completeness, "spectrum_only");
    }

    #[test]
    fn branch_resources_are_derived_from_stable_item_ids() {
        let status = status_facets("ready", "published", "ready", "unvalidated", None, None);
        let dataset = ResultDatasetIndex {
            manifest: AnalysisResultDatasetManifestResource {
                schema_version: ANALYSIS_RESULT_INDEX_SCHEMA_VERSION.to_string(),
                dataset_id: "dataset/1".to_string(),
                dataset_revision: "revision-1".to_string(),
                run_id: "run/1".to_string(),
                stage_id: "stage-1".to_string(),
                product_kind: AnalysisResultProductKind::ModalEigen,
                title: "Modal".to_string(),
                description: None,
                spectrum_output_scopes: None,
                status: status.clone(),
                source_artifacts: Vec::new(),
                axes: Vec::new(),
                item_kinds: vec![AnalysisResultItemKind::EigenMode],
                projections: Vec::new(),
                capabilities: AnalysisResultDatasetCapabilities {
                    sample_paging: true,
                    item_paging: true,
                    server_filtering: true,
                    server_sorting: true,
                    branch_tracking: true,
                    fields: false,
                    result_meshes: false,
                    comparison: false,
                    export: true,
                    live_partial_results: true,
                },
                default_cursor: AnalysisResultDefaultCursor {
                    sample_id: None,
                    item_id: None,
                },
                topology_policy: "shared".to_string(),
                units_policy: "SI".to_string(),
                provenance: BTreeMap::new(),
                sample_index_resource: "samples".to_string(),
                item_index_resource: "items".to_string(),
            },
            samples: vec![AnalysisResultSampleIndexEntry {
                sample_id: "sample/1".to_string(),
                sample_index: Some(4),
                coordinates: Vec::new(),
                status: status.clone(),
                item_count: 1,
                branch_count: Some(1),
                source_revision: "revision-1".to_string(),
                equilibrium_ref: None,
                linearization_ref: None,
                mesh_ref: None,
                items_resource: "items".to_string(),
            }],
            items: vec![AnalysisResultSpectralItemSummary {
                item_id: "mode/1".to_string(),
                item_kind: AnalysisResultItemKind::EigenMode,
                sample_id: "sample/1".to_string(),
                display_index: Some(2),
                frequency_hz: Some(2.5e9),
                wavevector_kf: None,
                branch_id: Some("branch/7".to_string()),
                status: status.clone(),
                quality: AnalysisResultQualitySummary {
                    residual_relative_l2: None,
                    tracking_score: Some(0.99),
                    qualification: "unvalidated".to_string(),
                },
                field_ref: None,
                detail_resource: "item".to_string(),
                source_revision: "revision-1".to_string(),
                relations: Vec::new(),
            }],
            axis_values: BTreeMap::new(),
            projections: BTreeMap::new(),
        };
        let summaries = branch_summaries(&dataset, "run/1", "dataset/1");
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].branch_id, "branch/7");
        assert_eq!(summaries[0].point_count, 1);
        assert_eq!(
            summaries[0].points_resource,
            "/v2/sessions/current/analysis/results/runs/run%2F1/datasets/dataset%2F1/branches/branch%2F7/points"
        );
        let points = branch_points(&dataset);
        assert_eq!(points["branch/7"][0].item_id, "mode/1");
    }

    #[test]
    fn hysteresis_loop_dataset_publishes_the_applied_field_sweep() {
        let points: Vec<HysteresisPointSchema> = serde_json::from_value(serde_json::json!([
            {"point_id": 0, "field_value_mT": 100.0, "m_parallel": 1.0, "m_oop": 0.0,
             "m_ip": 1.0, "m_avg": [1.0, 0.0, 0.0], "status": "complete", "branch_id": "descending"},
            {"point_id": 1, "field_value_mT": -100.0, "m_parallel": -1.0, "m_oop": 0.0,
             "m_ip": -1.0, "m_avg": [-1.0, 0.0, 0.0], "status": "complete", "branch_id": "descending"}
        ]))
        .expect("hysteresis fixture");
        let index = build_hysteresis_index(
            &points,
            "sha256:abc".to_string(),
            "hysteresis_points.json",
            "run:1",
            "stage-002",
            Some(StageLifecycleState::Completed),
        );
        let manifest = &index.manifest;
        assert_eq!(manifest.dataset_id, "result:run:1:stage-002:hysteresis-loop");
        assert_eq!(manifest.stage_id, "stage-002");
        assert_eq!(manifest.status.execution, "completed");
        assert_eq!(manifest.status.completeness, "complete");
        assert_eq!(
            serde_json::to_value(&manifest.product_kind).unwrap(),
            serde_json::json!("hysteresis_loop")
        );
        assert_eq!(manifest.axes.len(), 1);
        let axis = &manifest.axes[0];
        assert_eq!((axis.axis_id.as_str(), axis.role.as_str()), ("applied-field", "outer_sweep"));
        assert_eq!(axis.cardinality, 2);
        let first = &index.axis_values["applied-field"][0];
        let expected = 0.1 / (4.0e-7 * std::f64::consts::PI);
        assert!((first.scalar_si.unwrap() - expected).abs() < 1e-6 * expected);
        assert!(index.items.is_empty());
        assert!(!manifest.capabilities.item_paging);
        assert!(manifest.capabilities.live_partial_results);
    }

    #[test]
    fn resolved_hysteresis_source_ref_rejects_paths_outside_run_root() {
        let run_root = std::path::Path::new("run");
        let artifact_dir = run_root.join("artifacts");
        let resolved_path = std::path::Path::new("other-run")
            .join("stages")
            .join("stage-000")
            .join("hysteresis_points.json");

        let error = resolved_hysteresis_source_artifact_ref(&artifact_dir, &resolved_path)
            .expect_err("a path outside the run root must be rejected");
        assert_eq!(
            error.message,
            "resolved hysteresis artifact path is outside the active run root"
        );
    }

    #[test]
    fn resolved_hysteresis_source_ref_rejects_parent_components() {
        let run_root = std::path::Path::new("run");
        let artifact_dir = run_root.join("artifacts");
        let resolved_path = run_root
            .join("..")
            .join("outside")
            .join("hysteresis_points.json");

        let error = resolved_hysteresis_source_artifact_ref(&artifact_dir, &resolved_path)
            .expect_err("parent path components must be rejected");
        assert_eq!(
            error.message,
            "artifact path must not contain '..' or root prefixes"
        );
    }

    #[test]
    fn resolved_hysteresis_source_ref_rejects_empty_paths() {
        let run_root = std::path::Path::new("run");
        let artifact_dir = run_root.join("artifacts");

        let error = resolved_hysteresis_source_artifact_ref(&artifact_dir, run_root)
            .expect_err("an empty run-relative path must be rejected");
        assert_eq!(error.message, "artifact path must not be empty");
    }

    #[test]
    fn resolved_hysteresis_source_ref_keeps_flat_artifact_run_relative() {
        let run_root = std::path::Path::new("run");
        let artifact_dir = run_root.join("artifacts");
        let resolved_path = artifact_dir.join("hysteresis_points.json");

        let source_artifact =
            resolved_hysteresis_source_artifact_ref(&artifact_dir, &resolved_path)
                .expect("flat artifact ref");

        assert_eq!(source_artifact, "artifacts/hysteresis_points.json");
    }

    #[test]
    fn multi_stage_hysteresis_manifests_preserve_resolved_source_paths_and_revisions() {
        let points: Vec<HysteresisPointSchema> = serde_json::from_value(serde_json::json!([
            {"point_id": 0, "field_value_mT": 100.0, "m_parallel": 1.0, "m_oop": 0.0,
             "m_ip": 1.0, "m_avg": [1.0, 0.0, 0.0], "status": "complete"}
        ]))
        .expect("hysteresis fixture");
        let source_bytes = serde_json::to_vec(&points).expect("hysteresis points should serialize");
        let (_, source_digest) = decode_result_artifact_snapshot(
            &source_bytes[..],
            "hysteresis_points.json",
            MAX_RESULT_ARTIFACT_BYTES,
        )
        .expect("hysteresis source digest");

        let run_root = std::path::Path::new("run");
        let artifact_dir = run_root.join("artifacts");
        let source_paths = [
            ("stage-000", "stages/stage-000/hysteresis_points.json"),
            ("stage-001", "stages/stage-001/hysteresis_points.json"),
        ];
        let indices = source_paths.map(|(stage_id, relative_path)| {
            let resolved_path = run_root.join(relative_path);
            let source_artifact =
                resolved_hysteresis_source_artifact_ref(&artifact_dir, &resolved_path)
                    .expect("resolved stage artifact path");
            assert_eq!(source_artifact.as_str(), relative_path);
            build_hysteresis_index(
                &points,
                source_digest.clone(),
                &source_artifact,
                "run:multi",
                stage_id,
                Some(StageLifecycleState::Completed),
            )
        });

        for ((_, relative_path), index) in source_paths.iter().zip(&indices) {
            assert_eq!(
                index.manifest.source_artifacts[0].artifact.as_str(),
                *relative_path
            );
            assert_eq!(
                index.manifest.source_artifacts[0].revision.as_str(),
                source_digest.as_str()
            );
            assert_eq!(
                index.samples[0].source_revision.as_str(),
                source_digest.as_str()
            );
        }
        assert_ne!(
            indices[0].manifest.dataset_revision,
            indices[1].manifest.dataset_revision
        );

        let moved_path = run_root.join("stages/stage-000/alternate/hysteresis_points.json");
        let moved_source = resolved_hysteresis_source_artifact_ref(&artifact_dir, &moved_path)
            .expect("resolved alternate stage artifact path");
        let moved_index = build_hysteresis_index(
            &points,
            source_digest,
            &moved_source,
            "run:multi",
            "stage-000",
            Some(StageLifecycleState::Completed),
        );
        assert_ne!(
            indices[0].manifest.dataset_revision,
            moved_index.manifest.dataset_revision,
            "the resolved source path participates in dataset identity"
        );
    }

    #[test]
    fn running_hysteresis_publishes_accepted_axis_values_as_partial_and_revises_on_completion() {
        let points: Vec<HysteresisPointSchema> = serde_json::from_value(serde_json::json!([
            {"point_id": 0, "field_value_mT": 100.0, "m_parallel": 1.0, "m_oop": 0.0,
             "m_ip": 1.0, "m_avg": [1.0, 0.0, 0.0], "status": "Completed", "branch_id": "descending"}
        ]))
        .expect("hysteresis fixture");
        let running = build_hysteresis_index(
            &points,
            "sha256:abc".to_string(),
            "hysteresis_points.json",
            "run:1",
            "stage-002",
            Some(StageLifecycleState::Running),
        );
        assert_eq!(running.manifest.status.execution, "running");
        assert_eq!(running.manifest.status.completeness, "partial");
        assert!(running.manifest.capabilities.live_partial_results);
        assert_eq!(running.axis_values["applied-field"].len(), 1);
        assert_eq!(running.manifest.axes[0].cardinality, 1);

        let completed = build_hysteresis_index(
            &points,
            "sha256:abc".to_string(),
            "hysteresis_points.json",
            "run:1",
            "stage-002",
            Some(StageLifecycleState::Completed),
        );
        assert_eq!(completed.manifest.status.execution, "completed");
        assert_eq!(completed.manifest.status.completeness, "complete");
        assert_ne!(
            running.manifest.dataset_revision,
            completed.manifest.dataset_revision,
            "stage lifecycle must invalidate result resource identity when point bytes stay unchanged"
        );
    }

    #[test]
    fn hysteresis_dataset_lifecycle_failures_and_unknown_state_remain_partial() {
        let points: Vec<HysteresisPointSchema> = serde_json::from_value(serde_json::json!([
            {"point_id": 0, "field_value_mT": 100.0, "m_parallel": 1.0, "m_oop": 0.0,
             "m_ip": 1.0, "m_avg": [1.0, 0.0, 0.0], "status": "Completed"}
        ]))
        .expect("hysteresis fixture");

        for lifecycle in [
            StageLifecycleState::Failed,
            StageLifecycleState::Cancelled,
            StageLifecycleState::Stopped,
            StageLifecycleState::Pending,
            StageLifecycleState::Paused,
            StageLifecycleState::Skipped,
            StageLifecycleState::Unknown,
        ] {
            let index = build_hysteresis_index(
                &points,
                "sha256:abc".to_string(),
                "hysteresis_points.json",
                "run:1",
                "stage-002",
                Some(lifecycle),
            );
            assert_eq!(index.manifest.status.execution, lifecycle.as_str());
            assert_eq!(index.manifest.status.completeness, "partial");
        }

        let missing_lifecycle = build_hysteresis_index(
            &points,
            "sha256:abc".to_string(),
            "hysteresis_points.json",
            "run:1",
            "stage-002",
            None,
        );
        assert_eq!(missing_lifecycle.manifest.status.execution, "unknown");
        assert_eq!(missing_lifecycle.manifest.status.completeness, "partial");
    }

    #[test]
    fn empty_or_point_failed_hysteresis_artifact_is_not_complete() {
        let empty = build_hysteresis_index(
            &[],
            "sha256:empty".to_string(),
            "hysteresis_points.json",
            "run:1",
            "stage-002",
            Some(StageLifecycleState::Completed),
        );
        assert_eq!(empty.manifest.status.execution, "completed");
        assert_eq!(empty.manifest.status.completeness, "partial");
        assert_eq!(empty.manifest.axes[0].cardinality, 0);
        assert!(empty.axis_values["applied-field"].is_empty());

        let failed_point: Vec<HysteresisPointSchema> = serde_json::from_value(serde_json::json!([
            {"point_id": 0, "field_value_mT": 100.0, "m_parallel": 1.0, "m_oop": 0.0,
             "m_ip": 1.0, "m_avg": [1.0, 0.0, 0.0], "status": "complete", "run_status": "Failed"}
        ]))
        .expect("hysteresis fixture");
        let incomplete = build_hysteresis_index(
            &failed_point,
            "sha256:failed-point".to_string(),
            "hysteresis_points.json",
            "run:1",
            "stage-002",
            Some(StageLifecycleState::Completed),
        );
        assert_eq!(incomplete.manifest.status.execution, "completed");
        assert_eq!(incomplete.manifest.status.completeness, "partial");
    }

    #[test]
    fn single_sample_modal_spectrum_has_a_selectable_projection() {
        let axis = finalize_axis(
            axis_resource(
                "frequency",
                "spectral",
                "scalar",
                "frequency_hz".to_string(),
                "Hz".to_string(),
                vec!["GHz".to_string()],
                Vec::new(),
            ),
            Vec::new(),
            1,
        );
        let item = AnalysisResultSpectralItemSummary {
            item_id: "mode-1".to_string(),
            item_kind: AnalysisResultItemKind::EigenMode,
            sample_id: "sample-1".to_string(),
            display_index: Some(0),
            frequency_hz: Some(2.5e9),
            wavevector_kf: None,
            branch_id: None,
            status: status_facets("ready", "published", "ready", "unvalidated", None, None),
            quality: AnalysisResultQualitySummary {
                residual_relative_l2: None,
                tracking_score: None,
                qualification: "unvalidated".to_string(),
            },
            field_ref: None,
            detail_resource: "item".to_string(),
            source_revision: "revision".to_string(),
            relations: Vec::new(),
        };
        let status = status_facets("ready", "published", "ready", "unvalidated", None, None);
        let projection = build_modal_projections(
            "run",
            "dataset",
            "dataset-revision",
            &axis,
            &[AnalysisResultSampleIndexEntry {
                sample_id: "sample-1".to_string(),
                sample_index: Some(0),
                coordinates: Vec::new(),
                status: status.clone(),
                item_count: 1,
                branch_count: None,
                source_revision: "revision".to_string(),
                equilibrium_ref: None,
                linearization_ref: None,
                mesh_ref: None,
                items_resource: "samples".to_string(),
            }],
            &[item],
            &status,
        );
        let projection = projection.get("spectrum").expect("spectrum projection");
        assert_eq!(
            projection.axis_mapping.get("x").map(String::as_str),
            Some("frequency_hz")
        );
        assert_eq!(
            projection.axis_units.get("y").map(String::as_str),
            Some("index")
        );
        assert_eq!(projection.selection_index.len(), 1);
        assert_eq!(
            serde_json::to_value(&projection.selection_index[0]).expect("selection entry JSON")
                ["item_kind"],
            serde_json::Value::String("eigen_mode".to_string()),
        );
        assert_eq!(projection.series[0].points[0].x, Some(2.5e9));
    }

    #[test]
    fn modal_sweep_projection_exposes_branch_gaps_without_selectable_placeholders() {
        let axis = finalize_axis(
            axis_resource(
                "mu0_H",
                "outer_sweep",
                "scalar",
                "mu0_H".to_string(),
                "T".to_string(),
                vec!["mT".to_string()],
                Vec::new(),
            ),
            Vec::new(),
            2,
        );
        let status = status_facets("ready", "published", "ready", "unvalidated", None, None);
        let samples = [
            AnalysisResultSampleIndexEntry {
                sample_id: "sample-0".to_string(),
                sample_index: Some(0),
                coordinates: vec![AnalysisResultCoordinateResource {
                    axis_id: "mu0_H".to_string(),
                    token: "sample-0".to_string(),
                    scalar_si: Some(0.05),
                    vector3_si: None,
                    category: None,
                    entity_ref: None,
                    label: Some("50 mT".to_string()),
                }],
                status: status.clone(),
                item_count: 1,
                branch_count: Some(1),
                source_revision: "revision".to_string(),
                equilibrium_ref: None,
                linearization_ref: None,
                mesh_ref: None,
                items_resource: "items".to_string(),
            },
            AnalysisResultSampleIndexEntry {
                sample_id: "sample-2".to_string(),
                sample_index: Some(2),
                coordinates: vec![AnalysisResultCoordinateResource {
                    axis_id: "mu0_H".to_string(),
                    token: "sample-2".to_string(),
                    scalar_si: Some(0.075),
                    vector3_si: None,
                    category: None,
                    entity_ref: None,
                    label: Some("75 mT".to_string()),
                }],
                status: status.clone(),
                item_count: 1,
                branch_count: Some(1),
                source_revision: "revision".to_string(),
                equilibrium_ref: None,
                linearization_ref: None,
                mesh_ref: None,
                items_resource: "items".to_string(),
            },
        ];
        let item = |item_id: &str, sample_id: &str, display_index: u64, frequency_hz: f64| {
            AnalysisResultSpectralItemSummary {
                item_id: item_id.to_string(),
                item_kind: AnalysisResultItemKind::EigenMode,
                sample_id: sample_id.to_string(),
                display_index: Some(display_index),
                frequency_hz: Some(frequency_hz),
                wavevector_kf: None,
                branch_id: Some("branch-1".to_string()),
                status: status.clone(),
                quality: AnalysisResultQualitySummary {
                    residual_relative_l2: None,
                    tracking_score: Some(0.99),
                    qualification: "unvalidated".to_string(),
                },
                field_ref: None,
                detail_resource: "item".to_string(),
                source_revision: "revision".to_string(),
                relations: Vec::new(),
            }
        };

        let projection = build_modal_projections(
            "run",
            "dataset",
            "dataset-revision",
            &axis,
            &samples,
            &[
                item("mode-0", "sample-0", 0, 2.5e9),
                item("mode-2", "sample-2", 0, 3.0e9),
            ],
            &status,
        );
        let projection = projection
            .get("field-frequency-map")
            .expect("field-frequency projection");

        assert_eq!(projection.series[0].points.len(), 3);
        assert_eq!(projection.series[0].points[1].status, "gap");
        assert_eq!(projection.series[0].points[1].item_id, None);
        assert_eq!(projection.series[0].points[1].x, None);
        assert_eq!(projection.series[0].points[1].y, None);
        assert_eq!(projection.selection_index.len(), 2);
        assert!(projection
            .selection_index
            .iter()
            .all(|entry| entry.item_id.is_some()));
    }

    #[test]
    fn legacy_gamma_index_exposes_semantic_projections_and_stable_peak_ids() {
        let index = build_gamma_index(
            gamma_projection_fixture(),
            "sha256:gamma".to_string(),
            "run-1",
            "stage-1",
        )
        .expect("legacy Gamma payload should be indexable");

        assert_eq!(index.projections.len(), 3);
        assert!(matches!(
            index.manifest.item_kinds.as_slice(),
            [AnalysisResultItemKind::SpectralFeature]
        ));
        assert_eq!(index.manifest.projections[0].title, "Response spectrum");
        assert_eq!(index.manifest.projections[1].title, "Spectral features");
        assert_eq!(index.manifest.projections[2].title, "Susceptibility");

        let response = &index.projections["response-spectrum"];
        assert_eq!(response.axis_units["x"], "Hz");
        assert_eq!(response.axis_units["y"], "1²");
        assert_eq!(response.selection_index[0].item_id, None);
        assert_eq!(
            serde_json::to_value(&response.selection_index[0]).expect("selection entry JSON")
                ["item_kind"],
            serde_json::Value::Null,
        );
        assert_eq!(response.series[0].points.len(), 3);

        let features = &index.projections["spectral-features"];
        assert_eq!(features.axis_units["y"], "1²");
        assert_eq!(
            features.selection_index[0].item_id.as_deref(),
            Some("legacy:gamma:peak:2")
        );
        assert_eq!(
            serde_json::to_value(&features.selection_index[0]).expect("selection entry JSON")
                ["item_kind"],
            serde_json::Value::String("spectral_feature".to_string()),
        );
        assert!(index
            .items
            .iter()
            .any(|item| item.item_id == "legacy:gamma:peak:2"));

        let susceptibility = &index.projections["susceptibility"];
        assert_eq!(susceptibility.axis_units["y"], "m/A");
        assert_eq!(susceptibility.selection_index[0].item_id, None);
        assert_eq!(
            serde_json::to_value(&susceptibility.selection_index[0]).expect("selection entry JSON")
                ["item_kind"],
            serde_json::Value::Null,
        );
    }

    #[test]
    fn legacy_gamma_projections_drop_non_finite_spectrum_and_susceptibility_values() {
        let index = build_gamma_index(
            gamma_projection_fixture_with_non_finite_values(),
            "sha256:gamma".to_string(),
            "run-1",
            "stage-1",
        )
        .expect("legacy Gamma payload should remain indexable");

        let response = &index.projections["response-spectrum"];
        assert_eq!(response.series[0].points.len(), 1);
        assert_eq!(response.series[0].points[0].ordinal, 0);
        assert_eq!(response.selection_index.len(), 1);

        let susceptibility = &index.projections["susceptibility"];
        assert_eq!(susceptibility.series[0].points.len(), 1);
        assert_eq!(susceptibility.series[0].points[0].ordinal, 1);
        assert_eq!(susceptibility.selection_index.len(), 1);
    }

    fn gamma_projection_fixture() -> SpinWaveGammaResource {
        SpinWaveGammaResource {
            schema_version: "spin_wave_response.gamma.v1".to_string(),
            time_unit: "s".to_string(),
            frequency_unit: "Hz".to_string(),
            trace_unit: "1".to_string(),
            source_unit: "A/m".to_string(),
            susceptibility_unit: "m/A".to_string(),
            weighting: "Ms_times_lumped_volume".to_string(),
            detrend: "mean".to_string(),
            window: "hann".to_string(),
            normalization: "one_sided_psd".to_string(),
            reference_m0: 1.0,
            reference_m0_secondary: 0.0,
            response_component: "my".to_string(),
            transverse_components: ["my".to_string(), "mz".to_string()],
            time_s: vec![0.0, 1.0, 2.0],
            response_trace: vec![0.0; 3],
            secondary_response_trace: vec![0.0; 3],
            source_trace: vec![1.0; 3],
            frequency_hz: vec![1.0e9, 2.0e9, 3.0e9],
            response_psd: vec![1.0, 2.0, 3.0],
            primary_response_psd: vec![1.0, 2.0, 3.0],
            secondary_response_psd: vec![0.0; 3],
            source_psd: vec![1.0; 3],
            response_spectrum_real: vec![0.0; 3],
            response_spectrum_imag: vec![0.0; 3],
            secondary_response_spectrum_real: vec![0.0; 3],
            secondary_response_spectrum_imag: vec![0.0; 3],
            source_spectrum_real: vec![0.0; 3],
            source_spectrum_imag: vec![0.0; 3],
            window_values: vec![1.0; 3],
            window_power_sum: 3.0,
            nyquist_hz: 3.0e9,
            susceptibility_abs: vec![Some(0.1), Some(0.2), Some(0.3)],
            peaks: vec![SpinWavePeakResource {
                index: 2,
                frequency_hz: 3.0e9,
                power: 3.0,
            }],
        }
    }

    fn gamma_projection_fixture_with_non_finite_values() -> SpinWaveGammaResource {
        let mut payload = gamma_projection_fixture();
        payload.frequency_hz = vec![1.0e9, 2.0e9, f64::NAN];
        payload.response_psd = vec![1.0, f64::NAN, 3.0];
        payload.susceptibility_abs = vec![Some(f64::NAN), Some(0.2), Some(f64::INFINITY)];
        payload
    }

    #[test]
    fn legacy_dsf_index_preserves_provenance_and_rejects_invalid_probes() {
        let payload = DynamicStructureFactorResource {
            schema_version: "dynamic_structure_factor.1d.v1".to_string(),
            artifact_ref: "analysis/dynamic_structure_factor.1d.v1.json".to_string(),
            bounded: false,
            original_frequency_count: 2,
            original_wavevector_count: 2,
            wavevector_unit: "rad/m".to_string(),
            frequency_unit: "Hz".to_string(),
            x_m: vec![0.0, 1.0],
            time_s: vec![0.0, 1.0e-12, 2.0e-12],
            k_rad_per_m: vec![0.0, 1.0e6],
            frequency_hz: vec![1.0e9, 2.0e9],
            power: vec![1.0, 2.0, 3.0, 4.0],
            spectrum_real: vec![0.0; 4],
            spectrum_imag: vec![0.0; 4],
            source_power: vec![1.0; 4],
            source_spectrum_real: vec![0.0; 4],
            source_spectrum_imag: vec![0.0; 4],
            source_observable: "H_drive_y".to_string(),
            source_unit: "A/m".to_string(),
            component: "my".to_string(),
            propagation_axis: "x".to_string(),
            phase_convention: "exp[-i(k*x-2*pi*f*t)]".to_string(),
            normalization: "canonical".to_string(),
            spatial_window: vec![1.0; 2],
            temporal_window: vec![1.0; 3],
            spatial_window_power_sum: 2.0,
            temporal_window_power_sum: 3.0,
            mesh_probe_signature: "mesh-probe-1".to_string(),
            invalid_probe_mask: vec![false, true],
            excluded_absorber_ranges_m: Vec::new(),
            frequency_count: 2,
            wavevector_count: 2,
        };

        let index = build_dsf_index(payload, "sha256:source".to_string(), "run-1", "stage-1")
            .expect("legacy DSF payload should be indexable");
        assert_eq!(index.items.len(), 4);
        assert_eq!(index.items[0].item_id, "legacy:dsf:0:0");
        assert_eq!(index.items[0].status.completeness, "partial");
        assert_eq!(index.items[1].item_id, "legacy:dsf:0:1");
        assert_eq!(index.items[1].status.completeness, "unsupported");
        assert_eq!(
            index.items[1].status.reason_code.as_deref(),
            Some("invalid_spatial_probe")
        );
        assert_eq!(index.projections["dsf-map"].selection_index.len(), 2);
        assert_eq!(
            serde_json::to_value(&index.projections["dsf-map"].selection_index[0])
                .expect("selection entry JSON")["item_kind"],
            serde_json::Value::String("dsf_point".to_string()),
        );
        assert_eq!(
            index.manifest.provenance["sampling_clock"],
            "N=3; dt=1.000000e-12 s"
        );
        assert_eq!(
            index.manifest.provenance["uniformity_proof"],
            "certified by bounded legacy adapter"
        );
        assert_eq!(index.manifest.provenance["source_drive"], "H_drive_y [A/m]");
    }
}

#[cfg(test)]
mod generation_snapshot_tests {
    use super::*;
    use fullmag_runner::artifact_generation::{
        GenerationBody, GenerationCommit, GenerationMember, PublicationOwner, COMMIT_PATH,
    };
    use sha2::{Digest, Sha256};
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    struct TempGenerationRoot(PathBuf);

    impl TempGenerationRoot {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "result-generation-snapshot-{}",
                uuid::Uuid::new_v4()
            ));
            std::fs::create_dir_all(&root).unwrap();
            Self(root)
        }
    }

    impl Drop for TempGenerationRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn publish_one_member(
        root: &Path,
        path: &str,
        bytes: &[u8],
        producer: Option<PublicationOwner>,
    ) -> fullmag_runner::artifact_generation::GenerationCapture {
        let member_path = root.join(path);
        std::fs::create_dir_all(member_path.parent().unwrap()).unwrap();
        std::fs::create_dir_all(root.join("frequency_domain")).unwrap();
        std::fs::write(&member_path, bytes).unwrap();
        let members = BTreeMap::from([(
            path.to_string(),
            GenerationMember {
                byte_length: bytes.len() as u64,
                sha256: format!("sha256:{:x}", Sha256::digest(bytes)),
            },
        )]);
        let content = GenerationBody {
            schema_version: "frequency_domain_artifact_generation.v1".to_string(),
            producer,
            members,
        };
        let generation_id = format!(
            "sha256:{:x}",
            Sha256::digest(serde_json::to_vec(&content).unwrap())
        );
        let commit = GenerationCommit {
            generation_id,
            content,
        };
        std::fs::write(
            root.join(COMMIT_PATH),
            serde_json::to_vec_pretty(&commit).unwrap(),
        )
        .unwrap();
        fullmag_runner::artifact_generation::capture(root)
            .unwrap()
            .unwrap()
    }

    #[test]
    fn legacy_capture_fence_rejects_a_new_publication() {
        let root = TempGenerationRoot::new();
        assert!(ensure_generation_capture_current(&root.0, None).is_ok());
        let generation = publish_one_member(&root.0, "eigen/spectrum.v3.json", b"{}", None);
        assert!(ensure_generation_capture_current(&root.0, None).is_err());
        assert!(ensure_generation_capture_current(&root.0, Some(&generation)).is_ok());
        publish_one_member(&root.0, "eigen/spectrum.v3.json", b"{ }", None);
        assert!(ensure_generation_capture_current(&root.0, Some(&generation)).is_err());
    }

    #[test]
    fn committed_snapshot_reads_only_bounded_digest_verified_members() {
        let root = TempGenerationRoot::new();
        let member = br#"{"schema_version":"eigen_spectrum.v3","generation":1}"#;
        let generation = publish_one_member(
            &root.0,
            "eigen/spectrum.v3.json",
            member,
            Some(PublicationOwner {
                run_id: "run:one".to_string(),
                stage_id: "stage:one".to_string(),
                stage_kind: "eigen".to_string(),
            }),
        );
        std::fs::write(
            root.0.join("eigen/spectrum.v2.json"),
            br#"{"schema_version":"eigen_spectrum.v2"}"#,
        )
        .unwrap();

        let (value, digest) = read_result_artifact_snapshot_in_generation(
            &root.0,
            "eigen/spectrum.v3.json",
            Some(&generation),
        )
        .unwrap()
        .unwrap();
        assert_eq!(value["schema_version"], "eigen_spectrum.v3");
        assert_eq!(value["generation"], 1);
        assert_eq!(digest, format!("sha256:{:x}", Sha256::digest(member)));
        assert!(read_result_artifact_snapshot_in_generation(
            &root.0,
            "eigen/spectrum.v2.json",
            Some(&generation),
        )
        .unwrap()
        .is_none());
        assert!(read_result_artifact_bytes_snapshot_in_generation(
            &root.0,
            "eigen/spectrum.v3.json",
            Some(&generation),
            1,
        )
        .is_err());

        let changed_member = br#"{"schema_version":"eigen_spectrum.v3","generation":2}"#;
        assert_eq!(member.len(), changed_member.len());
        std::fs::write(root.0.join("eigen/spectrum.v3.json"), changed_member).unwrap();
        assert!(read_result_artifact_snapshot_in_generation(
            &root.0,
            "eigen/spectrum.v3.json",
            Some(&generation),
        )
        .is_err());
    }

    #[test]
    fn legacy_absence_stays_unbound_and_generation_owner_is_only_compared_when_present() {
        let root = TempGenerationRoot::new();
        let member = br#"{"schema_version":"eigen_spectrum.v3","samples":[]}"#;
        let generation = publish_one_member(
            &root.0,
            "eigen/spectrum.v3.json",
            member,
            Some(PublicationOwner {
                run_id: "run:one".to_string(),
                stage_id: "stage:one".to_string(),
                stage_kind: "eigen".to_string(),
            }),
        );
        assert!(validate_generation_producer(
            Some(&generation),
            Some("run:one"),
            Some("stage:one"),
        )
        .is_ok());
        assert!(validate_generation_producer(Some(&generation), Some("run:other"), None).is_err());

        std::fs::remove_file(root.0.join(COMMIT_PATH)).unwrap();
        let legacy_generation = fullmag_runner::artifact_generation::capture(&root.0).unwrap();
        assert!(legacy_generation.is_none());
        assert!(validate_generation_producer(None, Some("run:other"), Some("stage:other")).is_ok());
        let (value, _) =
            read_result_artifact_snapshot_in_generation(&root.0, "eigen/spectrum.v3.json", None)
                .unwrap()
                .unwrap();
        assert_eq!(value["schema_version"], "eigen_spectrum.v3");
    }

    fn result_stage_record(stage_id: &str, artifact_refs: Vec<String>) -> crate::types::StageExecutionRecord {
        serde_json::from_value(serde_json::json!({
            "stage_id": stage_id,
            "kind": "flat_eigenmodes",
            "status": "completed",
            "artifact_refs": artifact_refs,
        }))
        .expect("stage owner fixture should deserialize")
    }

    fn modal_field_generation_members(
        topology_fingerprint: &str,
        vector_offset: f64,
    ) -> Vec<(String, Vec<u8>)> {
        let spectrum = serde_json::json!({
            "schema_version": "eigen_spectrum.v3",
            "samples": [{
                "sample_id": "sample-0000",
                "sample_index": 0,
                "modes": [{
                    "mode_id": "sample-0000/mode-0000",
                    "raw_mode_index": 0,
                    "frequency_hz": 1.0e9,
                    "mode_field_id": "analysis:eigen:sample-0000:mode-0000",
                    "mode_field_resource_key": "/v2/sessions/current/data/fields/analysis%3Aeigen%3Asample-0000%3Amode-0000/samples/vector?view=phase_rotated_real&phase_rad=0&expected_artifact_generation_id=old&%65xpected_artifact_generation_id=older",
                    "mode_field_available": true,
                    "residual_relative_l2": 1.0e-8,
                    "component_participation": {
                        "schema_version": "modal_component_participation.v1",
                        "definition_id": "volume_weighted_complex_l2_fraction.v1",
                        "status": "unavailable",
                        "quantity_id": "m",
                        "quantity_symbol": "m",
                        "unit": "1",
                        "component_basis": "global_cartesian_xyz",
                        "integration_method": "not_available",
                        "qualification": "unvalidated",
                        "provenance": {"solver_device": "cpu", "observable_lane": "reference"},
                        "objects": [],
                        "unavailable": {"reason_code": "component_participation_unavailable", "detail": "fixture"}
                    }
                }]
            }]
        });
        let mode_metadata = serde_json::json!({
            "schema_version": "eigen_mode.v2",
            "sample_index": 0,
            "raw_mode_index": 0,
            "source_mesh_identity": {
                "mesh_generation_id": "42",
                "mesh_revision": 9,
                "topology_fingerprint": topology_fingerprint,
                "indexing": "full_domain_node_order",
                "node_count": 4
            },
            "value_kind": "complex_spatial_vector",
            "component_basis": "global_xyz",
            "component_count": 3,
            "components": ["x", "y", "z"],
            "compatibility_binary_payload_path": "eigen/mode_fields/sample_0000/mode_0000/vector.bin",
            "payload_encoding": "f64_interleaved_real_imag_xyz",
            "binary_layout": "complex_f64_pairs_little_endian",
            "complex_pair_count": 12,
            "payload_value_count": 24,
            "available_views": ["complex", "real", "imag", "abs", "amplitude", "phase", "phase_rotated_real"],
            "default_view": "phase_rotated_real",
            "default_phase_rad": 0.0
        });
        let vector = (0..24)
            .flat_map(|index| (vector_offset + f64::from(index)).to_le_bytes())
            .collect::<Vec<_>>();
        vec![
            (
                "eigen/spectrum.v3.json".to_string(),
                serde_json::to_vec(&spectrum).unwrap(),
            ),
            (
                "eigen/modes/sample_0000/mode_0000.json".to_string(),
                serde_json::to_vec(&mode_metadata).unwrap(),
            ),
            (
                "eigen/mode_fields/sample_0000/mode_0000/vector.bin".to_string(),
                vector,
            ),
        ]
    }

    fn assert_valid_modal_field_generation_fixture(members: &[(String, Vec<u8>)]) {
        let spectrum_bytes = members
            .iter()
            .find(|(path, _)| path == "eigen/spectrum.v3.json")
            .map(|(_, bytes)| bytes.as_slice())
            .expect("generation fixture should contain the V3 spectrum");
        let spectrum: Value = serde_json::from_slice(spectrum_bytes)
            .expect("generation fixture spectrum should be valid JSON");
        decode_frequency_domain_artifact_payload("eigen/spectrum.v3.json", spectrum)
            .expect("generation fixture should satisfy the production V3 spectrum validator");
    }

    #[tokio::test]
    async fn spectrum_v3_projection_field_link_is_bound_to_the_captured_binary_generation() {
        use axum::body::{to_bytes, Body};
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;

        let temporary = TempGenerationRoot::new();
        let artifact_root = temporary.0.clone();
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let mesh = fullmag_runner::FemMeshPayload {
            quadratic_geometry: None,
            mesh_name: "generation-bound-mode".to_string(),
            mesh_id: "generation-bound-mode:1".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
            ],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
            element_markers: vec![7],
            facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
            boundary_markers: vec![3],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            object_segments: vec![fullmag_runner::FemMeshObjectSegment {
                object_id: "body".to_string(),
                geometry_id: Some("body".to_string()),
                node_start: 0,
                node_count: 4,
                element_start: 0,
                element_count: 1,
                boundary_face_start: 0,
                boundary_face_count: 1,
            }],
            mesh_parts: Vec::new(),
            domain_mesh_mode: Some("shared_domain".to_string()),
            domain_frame: None,
            generation_id: Some("42".to_string()),
            per_domain_quality: Default::default(),
            build_report: None,
        };
        let topology_fingerprint = fullmag_runner::fem_mesh_topology_fingerprint(&mesh);
        {
            let mut current = state.current_live_state.write().await;
            let snapshot = current
                .as_mut()
                .expect("test live session should have a snapshot");
            snapshot.session.artifact_dir = artifact_root.display().to_string();
            snapshot.mesh_revision = 9;
            snapshot.fem_mesh = Some(mesh.into());
        }

        let producer = Some(PublicationOwner {
            run_id: "test-run".to_string(),
            stage_id: "eigen-stage".to_string(),
            stage_kind: "flat_eigenmodes".to_string(),
        });
        let first_members = modal_field_generation_members(&topology_fingerprint, 1.0);
        assert_valid_modal_field_generation_fixture(&first_members);
        let first_generation = write_immutable_result_generation_for_test(
            &artifact_root,
            first_members,
            producer.clone(),
        );
        for (path, bytes) in [
            ("eigen/spectrum.v3.json", b"stale root spectrum alias".as_slice()),
            (
                "eigen/modes/sample_0000/mode_0000.json",
                b"stale root mode metadata".as_slice(),
            ),
            (
                "eigen/mode_fields/sample_0000/mode_0000/vector.bin",
                b"stale root vector payload".as_slice(),
            ),
        ] {
            let path = artifact_root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }

        let app = crate::router_v2::build_v2_router().with_state(state.clone());
        let catalog_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/v2/sessions/current/analysis/results/runs/test-run/datasets")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let catalog_status = catalog_response.status();
        let catalog_body = to_bytes(catalog_response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        assert_eq!(
            catalog_status,
            StatusCode::OK,
            "catalog response body: {}",
            String::from_utf8_lossy(&catalog_body)
        );
        let catalog: Value = serde_json::from_slice(&catalog_body).unwrap();
        let dataset_id = catalog["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|dataset| {
                dataset["dataset_id"]
                    .as_str()
                    .is_some_and(|id| id.ends_with(":modal-eigen-spectrum"))
            })
            .and_then(|dataset| dataset["dataset_id"].as_str())
            .expect("public catalog should include the V3 modal spectrum")
            .to_string();
        let items_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/v2/sessions/current/analysis/results/runs/test-run/datasets/{dataset_id}/items"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(items_response.status(), StatusCode::OK);
        let items: Value = serde_json::from_slice(
            &to_bytes(items_response.into_body(), 1024 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        let field_key = items["items"][0]["field_ref"]["resource_key"]
            .as_str()
            .expect("public V3 item should retain its canonical field resource key")
            .to_string();
        assert_eq!(
            field_key.matches("expected_artifact_generation_id=").count(),
            1
        );
        assert!(field_key.ends_with(&format!(
            "expected_artifact_generation_id={}",
            first_generation.commit.generation_id
        )));

        let first_field_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(field_key.as_str())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(first_field_response.status(), StatusCode::OK);
        assert_eq!(
            first_field_response
                .headers()
                .get("x-fullmag-artifact-generation-id")
                .and_then(|value| value.to_str().ok()),
            Some(first_generation.commit.generation_id.as_str())
        );
        let first_field_bytes = to_bytes(first_field_response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        assert_eq!(&first_field_bytes[..4], b"FMVP");
        assert_eq!(first_field_bytes[4], 5);
        let metadata_length =
            u32::from_le_bytes(first_field_bytes[8..12].try_into().unwrap()) as usize;
        let value_offset = 48 + metadata_length;
        let first_generation_values = first_field_bytes[value_offset..]
            .chunks_exact(8)
            .map(|chunk| f64::from_le_bytes(chunk.try_into().unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(
            first_generation_values,
            vec![1.0, 3.0, 5.0, 7.0, 9.0, 11.0, 13.0, 15.0, 17.0, 19.0, 21.0, 23.0]
        );

        let second_members = modal_field_generation_members(&topology_fingerprint, 100.0);
        assert_valid_modal_field_generation_fixture(&second_members);
        let second_generation = write_immutable_result_generation_for_test(
            &artifact_root,
            second_members,
            producer,
        );
        assert_ne!(
            first_generation.commit.generation_id,
            second_generation.commit.generation_id
        );
        let stale_field_response = app
            .oneshot(
                Request::builder()
                    .uri(field_key.as_str())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(stale_field_response.status(), StatusCode::CONFLICT);
        let stale_error: Value = serde_json::from_slice(
            &to_bytes(stale_field_response.into_body(), 1024 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        assert!(stale_error["error"]
            .as_str()
            .is_some_and(|message| message.contains("stale_artifact_generation_id")));
    }

    #[test]
    fn result_owner_uses_producer_only_for_exact_generation_members() {
        let temporary = TempGenerationRoot::new();
        let root = temporary.0.join("artifacts");
        let member = br#"{"schema_version":"eigen_spectrum.v2","samples":[]}"#;
        let generation = publish_one_member(
            &root,
            "eigen/spectrum.v2.json",
            member,
            Some(PublicationOwner {
                run_id: "run:current".into(),
                stage_id: "eigen-stage".into(),
                stage_kind: "flat_eigenmodes".into(),
            }),
        );
        std::fs::create_dir_all(root.join("analysis")).unwrap();
        for artifact_path in [
            "analysis/spin_wave_response.gamma.v1.json",
            "analysis/dynamic_structure_factor.1d.v1.json",
        ] {
            std::fs::write(root.join(artifact_path), b"{}").unwrap();
        }
        let stages = vec![result_stage_record("eigen-stage", Vec::new())];

        assert_eq!(
            result_artifact_stage_id(
                &root,
                "eigen/spectrum.v2.json",
                "run:current",
                &stages,
                Some(&generation),
            )
            .expect("generation member should use its producer"),
            "eigen-stage"
        );
        for artifact_path in [
            "analysis/spin_wave_response.gamma.v1.json",
            "analysis/dynamic_structure_factor.1d.v1.json",
        ] {
            assert_eq!(
                result_artifact_stage_id(
                    &root,
                    artifact_path,
                    "run:current",
                    &stages,
                    Some(&generation),
                )
                .expect("nonmember legacy product should remain unbound"),
                "stage:analysis"
            );
        }
        assert_eq!(
            result_artifact_stage_id(&root, "eigen/spectrum.v2.json", "run:current", &[], None)
                .expect("legacy artifact without an owner should remain unbound"),
            "stage:analysis"
        );
    }

    #[test]
    fn immutable_result_owner_uses_only_the_exact_commit_producer() {
        let temporary = TempGenerationRoot::new();
        let root = temporary.0.join("artifacts");
        let artifact_path = "eigen/spectrum.v2.json";
        let member = br#"{"schema_version":"eigen_spectrum.v2","samples":[]}"#;
        let generation = write_immutable_result_generation_for_test(
            &root,
            [(artifact_path.to_string(), member.to_vec())],
            Some(PublicationOwner {
                run_id: "run:current".into(),
                stage_id: "immutable-eigen-stage".into(),
                stage_kind: "flat_eigenmodes".into(),
            }),
        );
        assert!(generation.is_immutable());
        assert!(!root.join(artifact_path).exists());

        assert_eq!(
            result_artifact_stage_id(
                &root,
                artifact_path,
                "run:current",
                &[],
                Some(&generation),
            )
            .expect("immutable member should bind to the commit producer without a root alias"),
            "immutable-eigen-stage"
        );
        assert!(result_artifact_stage_id(
            &root,
            artifact_path,
            "run:other",
            &[],
            Some(&generation),
        )
        .is_err());
        assert!(result_artifact_stage_id_with_identity(
            &root,
            artifact_path,
            "run:current",
            &[],
            Some(&generation),
            "sha256:wrong-content",
            member.len() as u64,
        )
        .is_err());

        let root_alias = root.join(artifact_path);
        std::fs::create_dir_all(root_alias.parent().unwrap()).unwrap();
        std::fs::write(&root_alias, b"stale mutable alias").unwrap();
        let stale_root_reference = result_stage_record(
            "stale-root-stage",
            vec![artifact_path.to_string()],
        );
        assert_eq!(
            result_artifact_stage_id(
                &root,
                artifact_path,
                "run:current",
                &[stale_root_reference],
                Some(&generation),
            )
            .expect("mutable aliases and stage refs must not override a v2 producer"),
            "immutable-eigen-stage"
        );

        let unbound_path = "eigen/unbound.json";
        let unbound = write_immutable_result_generation_for_test(
            &root,
            [(unbound_path.to_string(), b"{}".to_vec())],
            None,
        );
        let unbound_alias = root.join(unbound_path);
        std::fs::create_dir_all(unbound_alias.parent().unwrap()).unwrap();
        std::fs::write(&unbound_alias, b"stale root alias").unwrap();
        let stale_unbound_reference = result_stage_record(
            "must-not-bind",
            vec![unbound_path.to_string()],
        );
        assert_eq!(
            result_artifact_stage_id(
                &root,
                unbound_path,
                "run:current",
                &[stale_unbound_reference],
                Some(&unbound),
            )
            .expect("missing v2 producer remains explicitly unbound"),
            "stage:analysis"
        );
    }

    #[test]
    fn result_owner_resolves_exact_file_and_safe_directory_references() {
        let temporary = TempGenerationRoot::new();
        let root = temporary.0.join("artifacts");
        let artifact_path = "eigen/spectrum.v2.json";
        let artifact_file = root.join(artifact_path);
        std::fs::create_dir_all(artifact_file.parent().unwrap()).unwrap();
        std::fs::write(&artifact_file, b"{}").unwrap();

        let file_owner = result_stage_record(
            "file-stage",
            vec![artifact_file.to_string_lossy().into_owned()],
        );
        assert_eq!(
            result_artifact_stage_id(&root, artifact_path, "run:current", &[file_owner], None)
                .expect("exact file ref should resolve its owner"),
            "file-stage"
        );

        let relative_file_owner = result_stage_record("relative-file-stage", vec![artifact_path.into()]);
        assert_eq!(
            result_artifact_stage_id(
                &root,
                artifact_path,
                "run:current",
                &[relative_file_owner],
                None,
            )
            .expect("root-relative file ref should resolve its owner"),
            "relative-file-stage"
        );

        let directory_owner = result_stage_record(
            "directory-stage",
            vec![root.to_string_lossy().into_owned()],
        );
        assert_eq!(
            result_artifact_stage_id(
                &root,
                artifact_path,
                "run:current",
                &[directory_owner],
                None,
            )
            .expect("artifact root directory should cover the exact file"),
            "directory-stage"
        );

        let stale_sibling_stage = temporary.0.join("stages/stage_00_eigen");
        let stale_sibling_artifact = stale_sibling_stage.join(artifact_path);
        std::fs::create_dir_all(stale_sibling_artifact.parent().unwrap()).unwrap();
        std::fs::write(&stale_sibling_artifact, b"older stage contents").unwrap();
        let stale_sibling_owner = result_stage_record(
            "stale-sibling-stage",
            vec![stale_sibling_stage.to_string_lossy().into_owned()],
        );
        assert_eq!(
            result_artifact_stage_id(
                &root,
                artifact_path,
                "run:current",
                &[stale_sibling_owner],
                None,
            )
            .expect("different bytes in a same-named sibling must not claim ownership"),
            "stage:analysis"
        );

        let matching_sibling_stage = temporary.0.join("stages/stage_01_eigen");
        let matching_sibling_artifact = matching_sibling_stage.join(artifact_path);
        std::fs::create_dir_all(matching_sibling_artifact.parent().unwrap()).unwrap();
        std::fs::write(&matching_sibling_artifact, b"{}").unwrap();
        let matching_sibling_owner = result_stage_record(
            "matching-sibling-stage",
            vec![matching_sibling_stage.to_string_lossy().into_owned()],
        );
        assert_eq!(
            result_artifact_stage_id(
                &root,
                artifact_path,
                "run:current",
                &[matching_sibling_owner.clone()],
                None,
            )
            .expect("identical bounded content in a legal sibling should resolve ownership"),
            "matching-sibling-stage"
        );

        let second_matching_sibling_stage = temporary.0.join("stages/stage_02_eigen");
        let second_matching_sibling_artifact = second_matching_sibling_stage.join(artifact_path);
        std::fs::create_dir_all(second_matching_sibling_artifact.parent().unwrap()).unwrap();
        std::fs::write(&second_matching_sibling_artifact, b"{}").unwrap();
        let second_matching_sibling_owner = result_stage_record(
            "second-matching-sibling-stage",
            vec![second_matching_sibling_stage.to_string_lossy().into_owned()],
        );
        assert!(result_artifact_stage_id(
            &root,
            artifact_path,
            "run:current",
            &[matching_sibling_owner, second_matching_sibling_owner],
            None,
        )
        .is_err(), "two identical sibling owners remain ambiguous");
    }

    #[test]
    fn result_owner_rejects_stage_reference_conflict_and_ambiguity() {
        let temporary = TempGenerationRoot::new();
        let root = temporary.0.join("artifacts");
        let artifact_path = "eigen/spectrum.v2.json";
        let member = br#"{"schema_version":"eigen_spectrum.v2","samples":[]}"#;
        let generation = publish_one_member(
            &root,
            artifact_path,
            member,
            Some(PublicationOwner {
                run_id: "run:current".into(),
                stage_id: "eigen-stage".into(),
                stage_kind: "flat_eigenmodes".into(),
            }),
        );
        let file_ref = root.join(artifact_path).to_string_lossy().into_owned();
        let conflict = vec![result_stage_record("relax-stage", vec![file_ref.clone()])];
        assert!(result_artifact_stage_id(
            &root,
            artifact_path,
            "run:current",
            &conflict,
            Some(&generation),
        )
        .is_err());

        let ambiguous = vec![
            result_stage_record("eigen-stage", vec![file_ref.clone()]),
            result_stage_record("relax-stage", vec![file_ref]),
        ];
        assert!(result_artifact_stage_id(
            &root,
            artifact_path,
            "run:current",
            &ambiguous,
            Some(&generation),
        )
        .is_err());
    }

    #[test]
    fn committed_csv_snapshot_returns_the_exact_bounded_member_bytes() {
        let root = TempGenerationRoot::new();
        let csv = b"sample_index,kx_rad_per_m,ky_rad_per_m,kz_rad_per_m\n0,1,0,0\n";
        let generation = publish_one_member(&root.0, "eigen/dispersion.csv", csv, None);

        let (bytes, digest) = read_result_artifact_bytes_snapshot_in_generation(
            &root.0,
            "eigen/dispersion.csv",
            Some(&generation),
            csv.len() as u64,
        )
        .unwrap()
        .unwrap();
        assert_eq!(bytes.as_slice(), csv.as_slice());
        assert_eq!(digest, format!("sha256:{:x}", Sha256::digest(csv)));
        assert!(read_result_artifact_bytes_snapshot_in_generation(
            &root.0,
            "eigen/dispersion.csv",
            Some(&generation),
            csv.len() as u64 - 1,
        )
        .is_err());
    }

    #[test]
    fn committed_field_reader_returns_only_digest_verified_generation_bytes() {
        let root = TempGenerationRoot::new();
        let payload = b"field-vector-generation-one";
        let generation = publish_one_member(&root.0, "eigen/field.bin", payload, None);

        let (served, member) = read_frequency_domain_field_payload_in_generation(
            &root.0,
            "eigen/field.bin",
            Some(&generation),
        )
        .unwrap()
        .unwrap();
        assert_eq!(served.as_slice(), payload.as_slice());
        let member = member.expect("committed reader must return the member identity");
        assert_eq!(member.byte_length, payload.len() as u64);
        assert_eq!(member.sha256, format!("sha256:{:x}", Sha256::digest(payload)));

        std::fs::write(root.0.join("eigen/field.bin"), b"field-vector-generation-two").unwrap();
        assert!(read_frequency_domain_field_payload_in_generation(
            &root.0,
            "eigen/field.bin",
            Some(&generation),
        )
        .is_err());

        std::fs::remove_file(root.0.join(COMMIT_PATH)).unwrap();
        let (legacy, member) = read_frequency_domain_field_payload_in_generation(
            &root.0,
            "eigen/field.bin",
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(legacy.as_slice(), b"field-vector-generation-two");
        assert!(member.is_none(), "legacy reads stay explicitly unbound");
    }

    #[test]
    fn immutable_field_reader_uses_generation_prefix_and_rejects_corruption() {
        let root = TempGenerationRoot::new();
        let artifact_path = "eigen/modes/sample_0000/mode_0000/vector.bin";
        let payload = b"immutable complex field bytes";
        let generation = write_immutable_result_generation_for_test(
            &root.0,
            [(artifact_path.to_string(), payload.to_vec())],
            None,
        );
        assert!(generation.is_immutable());
        assert!(!root.0.join(artifact_path).exists());
        assert!(read_frequency_domain_field_payload_in_generation(
            &root.0,
            "eigen/modes/sample_0000/mode_0001/vector.bin",
            Some(&generation),
        )
        .unwrap()
        .is_none());

        let (served, member) = read_frequency_domain_field_payload_in_generation(
            &root.0,
            artifact_path,
            Some(&generation),
        )
        .unwrap()
        .expect("immutable generation member should be served without a logical root file");
        assert_eq!(served.as_slice(), payload.as_slice());
        assert_eq!(
            member.expect("immutable reader returns committed member identity").sha256,
            format!("sha256:{:x}", Sha256::digest(payload))
        );

        let root_alias = root.0.join(artifact_path);
        std::fs::create_dir_all(root_alias.parent().unwrap()).unwrap();
        std::fs::write(&root_alias, b"stale root bytes").unwrap();
        let (served, _) = read_frequency_domain_field_payload_in_generation(
            &root.0,
            artifact_path,
            Some(&generation),
        )
        .unwrap()
        .expect("stale root alias must not shadow the immutable member");
        assert_eq!(served.as_slice(), payload.as_slice());

        let generation_name = generation
            .commit
            .generation_id
            .strip_prefix("sha256:")
            .unwrap();
        let immutable_member = root
            .0
            .join("frequency_domain/generations")
            .join(generation_name)
            .join(artifact_path);
        let mut corrupted = payload.to_vec();
        corrupted[0] ^= 1;
        std::fs::write(immutable_member, corrupted).unwrap();
        let error = read_frequency_domain_field_payload_in_generation(
            &root.0,
            artifact_path,
            Some(&generation),
        )
        .expect_err("corrupt immutable member must not fall back to the stale root alias");
        assert_eq!(error.status, axum::http::StatusCode::CONFLICT);
        assert!(error.message.contains("frequency_domain_artifact_generation_member_mismatch"));
    }

    #[test]
    fn legacy_field_reader_rejects_a_receipt_published_after_absence_capture() {
        let root = TempGenerationRoot::new();
        let field_path = "eigen/field.bin";
        let earlier_bytes = b"legacy field";
        std::fs::create_dir_all(root.0.join("eigen")).unwrap();
        std::fs::write(root.0.join(field_path), earlier_bytes).unwrap();
        assert!(fullmag_runner::artifact_generation::capture(&root.0)
            .unwrap()
            .is_none());

        // The caller passes None because it captured an earlier absence. A
        // publication arriving before the read returns must invalidate it.
        let published_bytes = b"published field";
        publish_one_member(&root.0, field_path, published_bytes, None);
        assert!(read_frequency_domain_field_payload_in_generation(
            &root.0,
            field_path,
            None,
        )
        .is_err());
    }

    #[tokio::test]
    async fn saved_run_can_be_queried_and_enables_comparison_capability() {
        let workspace = TempGenerationRoot::new();
        let active_dir = workspace.0.join("runs/run-active");
        let saved_dir = workspace.0.join("runs/run-saved-01");
        std::fs::create_dir_all(active_dir.join("analysis")).unwrap();
        std::fs::create_dir_all(saved_dir.join("analysis")).unwrap();

        let gamma_json = serde_json::json!({
            "schema_version": "spin_wave_response.gamma.v1",
            "time_unit": "s",
            "frequency_unit": "Hz",
            "trace_unit": "1",
            "source_unit": "A/m",
            "susceptibility_unit": "1/(A/m)",
            "weighting": "moment",
            "detrend": "mean",
            "window": "hann",
            "normalization": "canonical",
            "reference_m0": 1.0,
            "reference_m0_secondary": 0.0,
            "response_component": "my",
            "transverse_components": ["my", "mz"],
            "time_s": [0.0, 1e-12, 2e-12, 3e-12],
            "response_trace": [0.0, 0.1, 0.0, -0.1],
            "secondary_response_trace": [0.0, 0.0, 0.1, 0.0],
            "source_trace": [1.0, 0.0, 0.0, 0.0],
            "frequency_hz": [0.0, 10e9, 20e9],
            "response_psd": [0.0, 1.0, 0.2],
            "primary_response_psd": [0.0, 0.8, 0.1],
            "secondary_response_psd": [0.0, 0.2, 0.1],
            "source_psd": [1.0, 1.0, 1.0],
            "response_spectrum_real": [0.0, 0.5, 0.1],
            "response_spectrum_imag": [0.0, 0.8, 0.05],
            "secondary_response_spectrum_real": [0.0, 0.1, 0.02],
            "secondary_response_spectrum_imag": [0.0, 0.1, 0.02],
            "source_spectrum_real": [1.0, 1.0, 1.0],
            "source_spectrum_imag": [0.0, 0.0, 0.0],
            "window_values": [0.0, 1.0, 1.0, 0.0],
            "window_power_sum": 2.0,
            "nyquist_hz": 500e9,
            "susceptibility_abs": [0.0, 0.94, 0.11],
            "peaks": [{"index": 1, "frequency_hz": 10e9, "power": 1.0}]
        });
        std::fs::write(
            active_dir.join("analysis/spin_wave_response.gamma.v1.json"),
            serde_json::to_vec(&gamma_json).unwrap(),
        )
        .unwrap();
        std::fs::write(
            saved_dir.join("analysis/spin_wave_response.gamma.v1.json"),
            serde_json::to_vec(&gamma_json).unwrap(),
        )
        .unwrap();

        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        Arc::get_mut(&mut state).unwrap().current_workspace_root = workspace.0.clone();
        {
            let mut live = state.current_live_state.write().await;
            let snapshot = live.as_mut().unwrap();
            snapshot.session.run_id = "run-active".to_string();
            snapshot.session.artifact_dir = active_dir.to_string_lossy().into_owned();
            if let Some(run) = snapshot.run.as_mut() {
                run.run_id = "run-active".to_string();
                run.artifact_dir = active_dir.to_string_lossy().into_owned();
            }
        }

        // Query saved run directly by its run_id.
        let Json(saved_catalog) = get_analysis_result_dataset_catalog(
            State(state.clone()),
            AxumPath("run-saved-01".to_string()),
            Query(HashMap::new()),
        )
        .await
        .expect("saved run catalog should load");
        assert_eq!(saved_catalog.run_id, "run-saved-01");
        assert_eq!(saved_catalog.items.len(), 1);
        let saved_dataset_id = saved_catalog.items[0].dataset_id.clone();

        let Json(saved_manifest) = get_analysis_result_dataset_manifest(
            State(state.clone()),
            AxumPath(("run-saved-01".to_string(), saved_dataset_id)),
        )
        .await
        .expect("saved run manifest should load");
        assert!(
            saved_manifest.capabilities.comparison,
            "comparison must be enabled when >1 run is available"
        );

        // Active run manifest should also report comparison == true.
        let Json(active_catalog) = get_analysis_result_dataset_catalog(
            State(state.clone()),
            AxumPath("run:current".to_string()),
            Query(HashMap::new()),
        )
        .await
        .expect("active run catalog should load");
        let active_dataset_id = active_catalog.items[0].dataset_id.clone();
        let Json(active_manifest) = get_analysis_result_dataset_manifest(
            State(state.clone()),
            AxumPath(("run:current".to_string(), active_dataset_id)),
        )
        .await
        .expect("active run manifest should load");
        assert!(active_manifest.capabilities.comparison);

        // Unknown run still returns 404 RESULT_RUN_NOT_FOUND.
        let err = get_analysis_result_dataset_catalog(
            State(state),
            AxumPath("run-does-not-exist".to_string()),
            Query(HashMap::new()),
        )
        .await
        .expect_err("missing run should fail with 404");
        assert_eq!(err.status, axum::http::StatusCode::NOT_FOUND);
        assert!(err.message.contains("RESULT_RUN_NOT_FOUND"));
    }

    #[tokio::test]
    async fn persistence_project_runs_bridge_exposes_solution_sets_in_results_index() {
        let workspace = TempGenerationRoot::new();
        let proj_run_1 = workspace.0.join("projects/proj-alpha/runs/run-proj-01");
        let proj_run_2 = workspace.0.join("projects/proj-alpha/runs/run-proj-02");
        std::fs::create_dir_all(proj_run_1.join("study-results")).unwrap();
        std::fs::create_dir_all(proj_run_1.join("solution-sets/ss-01")).unwrap();
        std::fs::create_dir_all(proj_run_2.join("study-results")).unwrap();

        std::fs::write(
            proj_run_1.join("study-results/relax_final.json"),
            serde_json::to_vec(&serde_json::json!({
                "artifact_id": "art-relax-01",
                "stage_id": "stage:relax",
                "title": "Relax Final State",
                "product_kind": "time_domain_spectrum"
            }))
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            proj_run_1.join("solution-sets/ss-01/manifest.json"),
            serde_json::to_vec(&serde_json::json!({
                "solution_set_id": "ss-01",
                "revision": 1,
                "stage_id": "stage:eigen",
                "title": "Modal Solution Set",
                "product_kind": "modal_eigen",
                "member_count": 3
            }))
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            proj_run_2.join("study-results/relax_final.json"),
            serde_json::to_vec(&serde_json::json!({
                "artifact_id": "art-relax-02",
                "stage_id": "stage:relax",
                "title": "Relax Final State 2"
            }))
            .unwrap(),
        )
        .unwrap();

        // Pure empty-session AppState (no active live session!).
        let mut state = crate::router_v2::tests::test_app_state();
        Arc::get_mut(&mut state).unwrap().submit_store_root = Some(workspace.0.clone());

        let Json(catalog) = get_analysis_result_dataset_catalog(
            State(state.clone()),
            AxumPath("run-proj-01".to_string()),
            Query(HashMap::new()),
        )
        .await
        .expect("project run under projects/{project_id}/runs/{run_id} should resolve sessionlessly");
        assert_eq!(catalog.run_id, "run-proj-01");
        assert!(
            catalog
                .items
                .iter()
                .any(|item| item.dataset_id == "study-result:art-relax-01"),
            "study-results entry should be bridged into dataset catalog"
        );
        assert!(
            catalog
                .items
                .iter()
                .any(|item| item.dataset_id == "solution-set:ss-01"),
            "solution-sets entry should be bridged into dataset catalog"
        );

        let Json(manifest) = get_analysis_result_dataset_manifest(
            State(state),
            AxumPath(("run-proj-01".to_string(), "solution-set:ss-01".to_string())),
        )
        .await
        .expect("bridged solution-set manifest should load");
        assert!(
            manifest.capabilities.comparison,
            "comparison capability must be enabled when >1 project run is available"
        );
        assert_eq!(
            manifest.provenance.get("bridge_source").map(String::as_str),
            Some("persistence_solution_sets")
        );
    }

    #[tokio::test]
    async fn cas_active_and_non_active_runs_expose_identical_bridged_solution_set_datasets() {
        use crate::accepted_study_worker::recovered_modal_publication::{
            recover_modal_publication, tests::setup_failed_modal_attempt,
            RecoverModalPublicationRequest,
        };

        let fixture = setup_failed_modal_attempt(false);
        let recovery = recover_modal_publication(
            &fixture.store,
            &fixture.run_id,
            &RecoverModalPublicationRequest {
                task_id: fixture.task_id.clone(),
                attempt_id: fixture.attempt_id.clone(),
                ownership_epoch: fixture.ownership_epoch,
                reason: "verify bridged datasets on active vs non-active CAS run".into(),
            },
        )
        .expect("recover modal publication");
        std::fs::remove_dir_all(&fixture.attempt_dir).expect("delete attempt dir");

        let active_state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let active_state = {
            let mut snap = active_state.current_live_state.write().await;
            let s = snap.as_mut().unwrap();
            s.session.session_id = fixture.session_id.clone();
            s.session.run_id = fixture.run_id.clone();
            s.run = Some(crate::types::RunManifest {
                run_id: fixture.run_id.clone(),
                session_id: fixture.session_id.clone(),
                status: "failed".into(),
                total_steps: 0,
                final_time: None,
                final_e_ex: None,
                final_e_demag: None,
                final_e_ext: None,
                final_e_ani: None,
                final_e_dmi: None,
                final_e_rotated_dmi: None,
                final_e_total: None,
                artifact_dir: String::new(),
            });
            drop(snap);
            let mut app = (*active_state).clone();
            app.submit_store_root = Some(fixture.store.root().to_path_buf());
            Arc::new(app)
        };

        let non_active_state = {
            let base = crate::router_v2::tests::test_app_state();
            let mut app = (*base).clone();
            app.submit_store_root = Some(fixture.store.root().to_path_buf());
            Arc::new(app)
        };

        let active_collection = super::load_result_indices_for_run(&active_state, &fixture.run_id)
            .await
            .expect("active CAS run /datasets");
        let non_active_collection =
            super::load_result_indices_for_run(&non_active_state, &fixture.run_id)
                .await
                .expect("non-active CAS run /datasets");

        let mut active_ids: Vec<String> = active_collection
            .datasets
            .iter()
            .map(|d| d.manifest.dataset_id.clone())
            .collect();
        let mut non_active_ids: Vec<String> = non_active_collection
            .datasets
            .iter()
            .map(|d| d.manifest.dataset_id.clone())
            .collect();
        active_ids.sort();
        non_active_ids.sort();

        let expected_solution_set_dataset =
            format!("solution-set:{}:rev-1", recovery.solution_set_id);
        assert!(
            non_active_ids.contains(&expected_solution_set_dataset),
            "non-active CAS collection should bridge solution set dataset: {non_active_ids:?}"
        );
        assert!(
            active_ids.contains(&expected_solution_set_dataset),
            "active CAS collection MUST include bridged solution set dataset: {active_ids:?}"
        );
        assert_eq!(active_ids, non_active_ids);
    }
}
