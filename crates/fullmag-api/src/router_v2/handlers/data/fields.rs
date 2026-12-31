//! Field endpoints — catalog, meta, binary vector (P1 component), and 2D slice (P2).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read};
use std::sync::Arc;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::fdm_airbox_membership::resolve_fdm_airbox_membership;
use super::fdm_region_membership::load_resolved_fdm_membership;
use super::field_resolution::{
    current_fem_damping_uses_nodes, current_fem_nodal_projection_kind, extract_fdm_field, extract_fem_field, field_values_match_current_domain,
    flatten_json_field_values, is_fdm_snapshot, json_field_grid, json_field_matches_current_domain, json_field_value_count,
    live_magnetization_available, strict_flat_json_field_values,
};
use super::multilayer_identity::correlate_multilayer_layers;
use super::quantities::{current_field_carriers, resolved_quantity_capability_for_snapshot};
use super::resolved_spatial_field::{
    full_field_publication_carrier_identity, resolve_current_spatial_field, resolve_current_spatial_field_metadata,
    resolve_fdm_object_indices, resolve_fem_node_mapping, resolve_spatial_field_from_values,
    EntityMapping, FdmCellMembership, ResolvedSpatialField, SpatialFieldCarrier,
    SpatialFieldProvenance, SpatialFieldSourceKind,
};
use crate::artifacts::{read_json_artifact_value, try_resolve_artifact_path};
use crate::error::ApiError;
use crate::fem_slice::{fem_tetra_linear_slice, fem_tetra_slab_slice, SlabAggregation};
use crate::fem_slice_overlay::{
    collect_fem_slice_overlay, cut_norm_from_world, fem_normal_bounds_from_nodes,
    overlay_segments_to_pixel_lines, FemSliceOverlayInput, SliceOverlayBounds,
};
use crate::fem_spatial_index::FemNormalAxisIndex;
use crate::field_projection::{
    component_etag_token, parse_component, project_values, ComponentSelection,
};
use crate::field_render_png::{
    encode_rgba_matrix_png, encode_rgba_matrix_png_with_lines, encode_scalar_png,
    encode_scalar_png_with_lines, AutoScaleMode,
};
use crate::field_slice::{
    fdm_projection, fdm_slice, fem_projection_exact, fem_projection_profile, fem_slice_fallback,
    resolve_projection_profile_query, resolve_projection_query, resolve_slice_query,
    slice_etag_token, FdmField, FemField, FieldProjectionProfileQuery, FieldProjectionQuery,
    FieldSliceQuery, ProjectionResult, ResolvedProjectionQuery, SlicePlane,
};
use crate::field_store::{
    serialize_field_vector_binary_v2, serialize_field_vector_binary_v3,
    serialize_field_vector_binary_v5, FieldVectorBinaryMetadata, FieldVectorIndexing,
};
use crate::orientation_color::apply_magnetization_hsl_rgba;
use crate::preview::{quantity_spatial_domain, quantity_unit};
use crate::quantity_data_plane::{
    projection_empty_mask_cache_key, scalar_projection_cache_key, slice_cache_key,
};
use crate::router_v2::handlers::analysis::hysteresis::read_hysteresis_points_if_available;
use crate::router_v2::handlers::sessions::status::{
    domain_generation_id, domain_generation_revision, fdm_grid_fingerprint, fdm_grid_shape,
    field_catalog_revision as current_field_catalog_revision, field_quantity_revision,
};
use crate::schemas::common::AcceptedObservationFrameRef;
use crate::schemas::fields::*;
use crate::session::{
    current_artifact_dir, latest_field_source_is_qualified, latest_field_source_precedence,
    preview_cache_precedes_latest, preview_field_source_is_qualified,
    preview_field_source_precedence, relevant_field_materialization_status,
    resolved_current_field_observation_frame, resolved_current_field_source,
    ResolvedCurrentFieldSource,
};
use crate::types::{AppState, CommandLifecycleState, SessionStateResponse};
use fullmag_quantities::{normalize_quantity_id, quantity_spec};
use fullmag_runner::{FemMeshPayload, QuantityMaterializationCapability, RuntimeEngineId};

// ── Response header constants ────────────────────────────────────────────────

static HDR_FIELD_REVISION: &str = "x-fullmag-field-revision";
const HDR_OBSERVATION_FRAME_ID: &str = "x-fullmag-observation-frame-id";
const HDR_EXPECTED_OBSERVATION_FRAME_ID: &str = "x-fullmag-expected-observation-frame-id";
static HDR_DOMAIN_GEN_ID: &str = "x-fullmag-domain-generation-id";
static HDR_ARTIFACT_GEN_ID: &str = "x-fullmag-artifact-generation-id";
static HDR_QUANTITY_ID: &str = "x-fullmag-quantity-id";
static HDR_COMPONENT: &str = "x-fullmag-component";
static HDR_ENCODING: &str = "x-fullmag-encoding";
static HDR_POINT_COUNT: &str = "x-fullmag-point-count";
static HDR_VALUE_COUNT: &str = "x-fullmag-value-count";
static HDR_SCOPE_KIND: &str = "x-fullmag-scope-kind";
static HDR_SCOPE_ID: &str = "x-fullmag-scope-id";
static HDR_SNAPSHOT_ID: &str = "x-fullmag-snapshot-id";
static HDR_FIELD_INDEXING: &str = "x-fullmag-field-indexing";
static HDR_NODE_INDEX_COUNT: &str = "x-fullmag-node-index-count";
static HDR_PAYLOAD_STATE: &str = "x-fullmag-payload-state";
const HYSTERESIS_ZARR_STORE: &str = "hysteresis.zarr";
const HYSTERESIS_ZARR_M_FIELD: &str = "fields/m";
const FDM_MULTILAYER_AIRBOX_SCHEMA: &str = "fdm_multilayer_observation.v1";
const FDM_MULTILAYER_AIRBOX_SCHEMA_V2: &str = "fdm_multilayer_observation.v2";
const FDM_MULTILAYER_AIRBOX_FIELD_SCHEMA: &str = "fdm_multilayer_observation_field.v1";
const FIELD_VECTOR_PENDING_RETRY_AFTER_MS: u64 = 250;
const STEADY_TRANSPORT_FIELDS: [&str; 5] = [
    "V_electric",
    "J_charge",
    "spin_potential",
    "spin_current_tensor",
    "torque_stt",
];

#[derive(Debug, Clone)]
pub(crate) struct FdmMultilayerAirboxCarrier {
    pub quantity_id: String,
    pub unit: String,
    pub published_quantities: BTreeSet<String>,
    pub unavailable_quantities: BTreeMap<String, String>,
    pub quantity_revision: u64,
    pub grid_revision: u64,
    pub carrier_revision: u64,
    pub field_generation: String,
    pub provenance: SpatialFieldProvenance,
    pub cells: [u32; 3],
    pub origin_m: [f64; 3],
    pub cell_size_m: [f64; 3],
    pub carrier_fingerprint: String,
    pub sample_count: usize,
    pub values: Vec<f64>,
    pub source_policy: String,
    pub source_grid_fingerprints: Vec<String>,
    pub source_runtime_identity: serde_json::Value,
}

pub(crate) fn is_fdm_multilayer_snapshot(snapshot: &SessionStateResponse) -> bool {
    snapshot
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get("artifact_layout"))
        .and_then(|layout| layout.get("backend"))
        .and_then(serde_json::Value::as_str)
        == Some("fdm_multilayer")
        || snapshot
            .metadata
            .as_ref()
            .and_then(|metadata| metadata.get("execution_plan"))
            .and_then(|plan| plan.get("backend_plan"))
            .and_then(|plan| plan.get("kind"))
            .and_then(serde_json::Value::as_str)
            == Some("fdm_multilayer")
}

fn raw_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .as_bytes()
            .iter()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
}

fn sha256_hex_revision(value: &str) -> Option<u64> {
    raw_sha256_hex(value)
        .then(|| u64::from_str_radix(&value[..16], 16).ok())
        .flatten()
        .map(|revision| revision.max(1))
}

fn json_content_revision(value: &serde_json::Value) -> Result<u64, String> {
    let bytes = serde_json::to_vec(value)
        .map_err(|error| format!("content revision serialization failed: {error}"))?;
    let digest = Sha256::digest(bytes);
    Ok(u64::from_be_bytes(digest[..8].try_into().expect("sha256 prefix")).max(1))
}

fn fdm_multilayer_airbox_carrier_fingerprint(
    quantity_id: &str,
    grid: &serde_json::Value,
    source_grid_fingerprints: &serde_json::Value,
    source_common_grid: &serde_json::Value,
    source_runtime_identity: &serde_json::Value,
    field_artifact_sha256: &str,
) -> Result<String, String> {
    // This seed deliberately mirrors the runner byte-for-byte.  It validates
    // the target-only carrier without using the common transform layout as an
    // observation grid.
    let seed = serde_json::json!({
        "schema_version": FDM_MULTILAYER_AIRBOX_SCHEMA,
        "scope_kind": "airbox",
        "quantity_id": quantity_id,
        "source_policy": "target_only",
        "grid": grid,
        "source_grid_fingerprints": source_grid_fingerprints,
        "source_common_grid": source_common_grid,
        "source_runtime_identity": source_runtime_identity,
        "field_artifact_sha256": field_artifact_sha256,
    });
    let bytes = serde_json::to_vec(&seed)
        .map_err(|error| format!("Airbox carrier fingerprint serialization failed: {error}"))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn validated_airbox_grid(
    value: Option<&serde_json::Value>,
    context: &str,
) -> Result<([u32; 3], [f64; 3], [f64; 3]), String> {
    let grid = value
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| format!("{context} grid is missing or malformed"))?;
    let parse_u32 = |field: &str| -> Result<[u32; 3], String> {
        let values = grid
            .get(field)
            .and_then(serde_json::Value::as_array)
            .filter(|values| values.len() == 3)
            .ok_or_else(|| format!("{context} grid.{field} is missing or malformed"))?;
        let parsed = values
            .iter()
            .map(|value| value.as_u64().and_then(|value| u32::try_from(value).ok()))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| format!("{context} grid.{field} must contain u32 values"))?;
        let values = [parsed[0], parsed[1], parsed[2]];
        if values.contains(&0) {
            return Err(format!("{context} grid.{field} must be non-zero"));
        }
        Ok(values)
    };
    let parse_f64 = |field: &str, positive: bool| -> Result<[f64; 3], String> {
        let values = grid
            .get(field)
            .and_then(serde_json::Value::as_array)
            .filter(|values| values.len() == 3)
            .ok_or_else(|| format!("{context} grid.{field} is missing or malformed"))?;
        let parsed = values
            .iter()
            .map(serde_json::Value::as_f64)
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| format!("{context} grid.{field} must contain finite numbers"))?;
        let values = [parsed[0], parsed[1], parsed[2]];
        if values
            .iter()
            .any(|value| !value.is_finite() || (positive && *value <= 0.0))
        {
            return Err(format!("{context} grid.{field} contains invalid values"));
        }
        Ok(values)
    };
    Ok((
        parse_u32("cells")?,
        parse_f64("origin_m", false)?,
        parse_f64("cell_size_m", true)?,
    ))
}

fn read_required_string<'a>(
    value: &'a serde_json::Value,
    field: &str,
    context: &str,
) -> Result<&'a str, String> {
    value
        .get(field)
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{context} {field} is missing or malformed"))
}

/// Decoded Airbox field values keyed by their validated `field_artifact_sha256`.
/// A multilayer Airbox field is millions of JSON triplets in the store; one
/// vector request used to re-read, hash and parse all of them (~8 s on a
/// Windows-folder store) to return a few thousand samples. The key is the
/// content digest the manifest already verifies, so a hit is the same data.
const AIRBOX_VALUES_CACHE_ENTRIES: usize = 2;

static AIRBOX_VALUES_CACHE: std::sync::Mutex<
    std::collections::VecDeque<(String, std::sync::Arc<Vec<f64>>)>,
> = std::sync::Mutex::new(std::collections::VecDeque::new());

fn cached_airbox_values(field_hash: &str) -> Option<Vec<f64>> {
    let cache = AIRBOX_VALUES_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache
        .iter()
        .find(|(hash, _)| hash == field_hash)
        .map(|(_, values)| values.as_ref().clone())
}

fn remember_airbox_values(field_hash: &str, values: &[f64]) {
    let mut cache = AIRBOX_VALUES_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if cache.iter().any(|(hash, _)| hash == field_hash) {
        return;
    }
    if cache.len() == AIRBOX_VALUES_CACHE_ENTRIES {
        cache.pop_front();
    }
    cache.push_back((field_hash.to_string(), std::sync::Arc::new(values.to_vec())));
}

/// Reads the runner-origin Airbox carrier without ever projecting it onto the
/// common FFT layout.  A malformed carrier is deliberately indistinguishable
/// from an unavailable field to browser callers, but is retained here as a
/// detailed reason for the layout resource and diagnostics.
pub(crate) fn load_fdm_multilayer_airbox_carrier(
    snapshot: &SessionStateResponse,
) -> Result<Option<FdmMultilayerAirboxCarrier>, String> {
    load_fdm_multilayer_airbox_carrier_for_quantity(snapshot, "H_demag")
}

pub(crate) fn load_fdm_multilayer_airbox_carrier_for_quantity(
    snapshot: &SessionStateResponse, quantity: &str,
) -> Result<Option<FdmMultilayerAirboxCarrier>, String> {
    load_fdm_multilayer_airbox_carrier_values(snapshot, quantity, false)
}

fn load_fdm_multilayer_airbox_carrier_values(
    snapshot: &SessionStateResponse, requested_quantity: &str, include_values: bool,
) -> Result<Option<FdmMultilayerAirboxCarrier>, String> {
    if !matches!(requested_quantity, "H_demag" | "H_eff") { return Ok(None); }
    if !is_fdm_multilayer_snapshot(snapshot) {
        return Ok(None);
    }
    // Accepted workers publish the same target-only manifest in CAS. Keep its
    // validation identical to persisted runner artifacts, without requiring an
    // API process to expose a worker-private attempt directory as live storage.
    let inline = snapshot.latest_fields.get(requested_quantity)
        .filter(|raw| latest_field_source_is_qualified(snapshot, requested_quantity, raw))
        .and_then(|raw| raw.get("accepted_airbox"));
    if inline.is_none() {
        if let Some(reason) = snapshot.latest_fields.get(requested_quantity)
            .filter(|raw| latest_field_source_is_qualified(snapshot, requested_quantity, raw))
            .and_then(|raw| raw.get("unavailable_scopes")?.get(format!("airbox:{requested_quantity}")))
            .and_then(serde_json::Value::as_str)
        {
            return Err(format!("accepted Airbox {requested_quantity} is unsupported: {reason}"));
        }
    }
    let artifact_dir = current_artifact_dir(snapshot);
    let manifest = if let Some(inline) = inline {
        inline.get("manifest").cloned().ok_or_else(|| "accepted Airbox manifest missing".to_string())?
    } else {
        let Some(artifact_dir) = artifact_dir.as_ref() else { return Ok(None); };
        let manifest_path = format!("fields/{requested_quantity}/airbox/manifest.json");
        if try_resolve_artifact_path(artifact_dir, &manifest_path)
            .map_err(|error| format!("failed to resolve Airbox manifest: {error}"))?.is_none() {
            return Ok(None);
        }
        read_json_artifact_value(artifact_dir, &manifest_path)
            .map_err(|error| format!("failed to read Airbox manifest: {error}"))?
    };
    let quantity_id = read_required_string(&manifest, "quantity_id", "Airbox manifest")?;
    let unit = read_required_string(&manifest, "unit", "Airbox manifest")?;
    let quantity = quantity_spec(quantity_id)
        .ok_or_else(|| format!("Airbox manifest quantity_id '{quantity_id}' is unknown"))?;
    let published_quantities = manifest
        .get("published_quantities")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "Airbox manifest published_quantities is missing or malformed".to_string())?
        .iter()
        .map(serde_json::Value::as_str)
        .collect::<Option<BTreeSet<_>>>()
        .ok_or_else(|| "Airbox manifest published_quantities is malformed".to_string())?;
    let unavailable_quantities = manifest
        .get("unavailable_quantities")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| {
            "Airbox manifest unavailable_quantities is missing or malformed".to_string()
        })?
        .iter()
        .map(|(quantity, reason)| {
            reason
                .as_str()
                .filter(|reason| !reason.is_empty())
                .map(|reason| (quantity.clone(), reason.to_string()))
        })
        .collect::<Option<BTreeMap<_, _>>>()
        .ok_or_else(|| "Airbox manifest unavailable_quantities is malformed".to_string())?;
    let schema = read_required_string(&manifest, "schema_version", "Airbox manifest")?;
    if !matches!(schema, FDM_MULTILAYER_AIRBOX_SCHEMA | FDM_MULTILAYER_AIRBOX_SCHEMA_V2)
        || quantity_id != requested_quantity
        || read_required_string(&manifest, "scope_kind", "Airbox manifest")? != "airbox"
        || quantity.unit != unit
        || read_required_string(&manifest, "source_policy", "Airbox manifest")? != "target_only"
        || manifest
            .get("target_only")
            .and_then(serde_json::Value::as_bool)
            != Some(true)
        || !published_quantities.contains(quantity_id)
        || published_quantities
            .iter()
            .any(|published| unavailable_quantities.contains_key(*published))
    {
        return Err(
            "Airbox manifest identity, target-only, or availability contract is invalid".into(),
        );
    }
    let quantity_revision = manifest
        .get("quantity_revision")
        .and_then(serde_json::Value::as_u64)
        .filter(|revision| *revision > 0)
        .ok_or_else(|| "Airbox manifest quantity_revision is missing or invalid".to_string())?;
    let field_generation =
        read_required_string(&manifest, "field_generation", "Airbox manifest")?.to_string();
    let grid_revision = manifest
        .get("grid_revision")
        .and_then(serde_json::Value::as_u64)
        .filter(|revision| *revision > 0)
        .ok_or_else(|| "Airbox manifest grid_revision is missing or invalid".to_string())?;
    let carrier_revision = manifest
        .get("carrier_revision")
        .and_then(serde_json::Value::as_u64)
        .filter(|revision| *revision > 0)
        .ok_or_else(|| "Airbox manifest carrier_revision is missing or invalid".to_string())?;
    let manifest_grid = manifest
        .get("grid")
        .ok_or_else(|| "Airbox manifest grid is missing".to_string())?;
    let (cells, origin_m, cell_size_m) =
        validated_airbox_grid(Some(manifest_grid), "Airbox manifest")?;
    let carrier_fingerprint =
        read_required_string(&manifest, "carrier_fingerprint", "Airbox manifest")?;
    if !raw_sha256_hex(carrier_fingerprint) {
        return Err("Airbox manifest carrier_fingerprint must be canonical raw sha256 hex".into());
    }
    if grid_revision != json_content_revision(manifest_grid)?
        || Some(carrier_revision) != sha256_hex_revision(carrier_fingerprint)
    {
        return Err(
            "Airbox manifest carrier_fingerprint/content revisions do not match carrier identity"
                .into(),
        );
    }
    let source_grid_fingerprints_value = manifest
        .get("source_grid_fingerprints")
        .and_then(serde_json::Value::as_array)
        .filter(|values| !values.is_empty())
        .ok_or_else(|| {
            "Airbox manifest source_grid_fingerprints is missing or empty".to_string()
        })?;
    let source_grid_fingerprints = source_grid_fingerprints_value
        .iter()
        .map(serde_json::Value::as_str)
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| "Airbox manifest source_grid_fingerprints is malformed".to_string())?;
    if source_grid_fingerprints
        .iter()
        .any(|value| !raw_sha256_hex(value))
    {
        return Err("Airbox manifest source_grid_fingerprints must use raw sha256 hex".into());
    }
    let source_common_grid = manifest
        .get("source_common_grid")
        .filter(|value| value.is_object())
        .ok_or_else(|| "Airbox manifest source_common_grid is missing or malformed".to_string())?;
    let _ = validated_airbox_grid(Some(source_common_grid), "Airbox source_common_grid")?;
    let source_runtime_identity = manifest
        .get("source_runtime_identity")
        .filter(|value| value.is_object())
        .cloned()
        .ok_or_else(|| {
            "Airbox manifest source_runtime_identity is missing or malformed".to_string()
        })?;
    for field in [
        "execution_engine",
        "precision",
        "demag_operator_kind",
        "fft_backend",
        "problem_source_hash",
        "run_status",
    ] {
        read_required_string(
            &source_runtime_identity,
            field,
            "Airbox source_runtime_identity",
        )?;
    }
    let device = source_runtime_identity
        .get("device")
        .map(|value| {
            value
                .as_str()
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .ok_or_else(|| "Airbox source_runtime_identity device is malformed".to_string())
        })
        .transpose()?;
    let provenance = SpatialFieldProvenance {
        backend: Some(
            read_required_string(
                &source_runtime_identity,
                "execution_engine",
                "Airbox source_runtime_identity",
            )?
            .to_string(),
        ),
        device,
        precision: Some(
            read_required_string(
                &source_runtime_identity,
                "precision",
                "Airbox source_runtime_identity",
            )?
            .to_string(),
        ),
    };
    let field_artifact = read_required_string(&manifest, "field_artifact", "Airbox manifest")?;
    let relative_field_path = format!("fields/{quantity_id}/airbox/{field_artifact}");
    let expected_field_hash =
        read_required_string(&manifest, "field_artifact_sha256", "Airbox manifest")?;
    if !raw_sha256_hex(expected_field_hash) {
        return Err(
            "Airbox manifest field_artifact_sha256 must be canonical raw sha256 hex".into(),
        );
    }
    let sample_count = manifest.get("sample_count").and_then(serde_json::Value::as_u64)
        .and_then(|count| usize::try_from(count).ok()).filter(|count| *count > 0)
        .ok_or_else(|| "Airbox sample count missing".to_string())?;
    if cells.iter().try_fold(1usize, |count, axis| count.checked_mul(*axis as usize)) != Some(sample_count) {
        return Err("Airbox metadata sample count differs from its grid".into());
    }
    let value_count = sample_count.checked_mul(3).ok_or_else(|| "Airbox value count overflows usize".to_string())?;
    if inline.is_none() && artifact_dir.as_ref().is_some_and(|root|
        try_resolve_artifact_path(root, &relative_field_path).ok().flatten().is_none()) {
        return Err("Airbox field artifact is missing".into());
    }
    let binary_reference = inline.and_then(|layout| layout.get("accepted_binary_field"))
        .map(|value| serde_json::from_value::<crate::accepted_field_binary::BinaryFieldRef>(value.clone()))
        .transpose().map_err(|error| format!("invalid Airbox binary reference: {error}"))?;
    if let Some(reference) = binary_reference.as_ref() {
        reference.validate().map_err(|error| error.to_string())?;
        if reference.value_count != value_count { return Err("Airbox binary value count differs from its grid".into()); }
        let layout = inline.ok_or_else(|| "Airbox binary proof missing".to_string())?;
        if layout.get("validated_field_artifact_sha256").and_then(serde_json::Value::as_str) != Some(expected_field_hash)
            || layout.get("field_artifact_object_ref").and_then(serde_json::Value::as_str) != Some(expected_field_hash)
            || layout.get("validated_field_values_sha256").and_then(serde_json::Value::as_str) != Some(reference.values_sha256.as_str()) {
            return Err("Airbox binary values lack their exact validated JSON artifact binding".into());
        }
    }
    let cached_values = if include_values {
        cached_airbox_values(expected_field_hash)
    } else {
        None
    };
    let cache_hit = cached_values.is_some();
    let values = if let Some(values) = cached_values {
        values
    } else if include_values && binary_reference.is_some() {
        let reader = snapshot.latest_fields.binary_reader(requested_quantity)
            .ok_or_else(|| "Airbox binary field has no trusted runtime owner".to_string())?;
        reader.read_referenced_values(binary_reference.as_ref().unwrap()).map_err(|error| error.to_string())?
    } else if include_values {
    let field_bytes = if let Some(inline) = inline {
        if let Some(raw) = inline.get("field_artifact_json").and_then(serde_json::Value::as_str) {
            raw.as_bytes().to_vec()
        } else {
            let hash = inline.get("field_artifact_object_ref").and_then(serde_json::Value::as_str)
                .ok_or_else(|| "accepted Airbox exact artifact reference missing".to_string())?;
            if hash != expected_field_hash { return Err("Airbox CAS reference differs from artifact identity".into()); }
            let reader = snapshot.latest_fields.binary_reader(requested_quantity)
                .ok_or_else(|| "Airbox CAS field has no trusted runtime owner".to_string())?;
            let limit = (sample_count as u64).saturating_mul(3).saturating_mul(48).saturating_add(16 * 1024);
            reader.read_artifact_bytes(hash, limit).map_err(|error| error.to_string())?
        }
    } else {
        let artifact_dir = artifact_dir.as_ref().ok_or_else(|| "Airbox artifact directory missing".to_string())?;
        let field_path = try_resolve_artifact_path(artifact_dir, &relative_field_path)
            .map_err(|error| format!("failed to resolve Airbox field artifact: {error}"))?
            .ok_or_else(|| "Airbox field artifact is missing".to_string())?;
        std::fs::read(&field_path).map_err(|error| format!("failed to read Airbox field artifact: {error}"))?
    };
    let actual_field_hash = format!("{:x}", Sha256::digest(&field_bytes));
    if actual_field_hash != expected_field_hash {
        return Err("Airbox field artifact sha256 does not match manifest".into());
    }
    let field_payload: serde_json::Value = serde_json::from_slice(&field_bytes)
        .map_err(|error| format!("Airbox field artifact is malformed JSON: {error}"))?;
    if read_required_string(&field_payload, "schema_version", "Airbox field artifact")?
        != FDM_MULTILAYER_AIRBOX_FIELD_SCHEMA
        || read_required_string(&field_payload, "observable", "Airbox field artifact")?
            != quantity_id
        || read_required_string(&field_payload, "quantity_id", "Airbox field artifact")?
            != quantity_id
        || read_required_string(&field_payload, "scope_kind", "Airbox field artifact")? != "airbox"
        || read_required_string(&field_payload, "unit", "Airbox field artifact")? != unit
    {
        return Err("Airbox field artifact identity is invalid".into());
    }
    let field_grid = validated_airbox_grid(field_payload.get("grid"), "Airbox field artifact")?;
    if field_grid != (cells, origin_m, cell_size_m) {
        return Err("Airbox field artifact grid disagrees with manifest target grid".into());
    }
    let vectors = field_payload
        .get("values")
        .and_then(serde_json::Value::as_array)
        .filter(|values| !values.is_empty())
        .ok_or_else(|| "Airbox field artifact values are missing or empty".to_string())?;
    let mut values = Vec::with_capacity(vectors.len() * 3);
    for vector in vectors {
        let vector = vector
            .as_array()
            .filter(|values| values.len() == 3)
            .ok_or_else(|| "Airbox field artifact values must contain f64 triplets".to_string())?;
        for value in vector {
            let value = value
                .as_f64()
                .filter(|value| value.is_finite())
                .ok_or_else(|| {
                    "Airbox field artifact values contain non-finite data".to_string()
                })?;
            values.push(value);
        }
    }
    let sample_count = manifest
        .get("sample_count")
        .and_then(serde_json::Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .filter(|value| *value > 0)
        .ok_or_else(|| "Airbox manifest sample_count is missing or invalid".to_string())?;
    let grid_count = cells
        .iter()
        .try_fold(1usize, |total, axis| total.checked_mul(*axis as usize))
        .ok_or_else(|| "Airbox target grid cell count overflows usize".to_string())?;
    if sample_count != vectors.len()
        || sample_count != grid_count
        || values.len() != value_count
    {
        return Err("Airbox sample_count, target grid, and vector value count disagree".into());
    }
    values
    } else { Vec::new() };
    if include_values && !cache_hit {
        remember_airbox_values(expected_field_hash, &values);
    }
    let expected_carrier_fingerprint = if schema == FDM_MULTILAYER_AIRBOX_SCHEMA {
        fdm_multilayer_airbox_carrier_fingerprint(
        quantity_id,
        manifest_grid,
        &serde_json::Value::Array(source_grid_fingerprints_value.clone()),
        source_common_grid,
        &source_runtime_identity,
        expected_field_hash,
        )?
    } else {
        let field_seed = serde_json::json!({
            "schema_version": schema, "scope_kind": "airbox", "quantity_id": quantity_id,
            "source_policy": "target_only", "grid": manifest_grid,
            "source_grid_fingerprints": source_grid_fingerprints_value,
            "source_common_grid": source_common_grid,
            "source_runtime_identity": source_runtime_identity,
            "field_artifact_sha256": expected_field_hash,
        });
        let field_hash = format!("{:x}", Sha256::digest(serde_json::to_vec(&field_seed).map_err(|error| error.to_string())?));
        if field_generation != format!("airbox:sha256:{field_hash}") {
            return Err("Airbox field generation differs from its quantity content".into());
        }
        let mut carrier_seed = field_seed;
        if let Some(seed) = carrier_seed.as_object_mut() {
            seed.remove("quantity_id"); seed.remove("field_artifact_sha256");
        }
        format!("{:x}", Sha256::digest(serde_json::to_vec(&carrier_seed).map_err(|error| error.to_string())?))
    };
    if carrier_fingerprint != expected_carrier_fingerprint {
        return Err(
            "Airbox manifest carrier_fingerprint does not match runner carrier seed".into(),
        );
    }
    Ok(Some(FdmMultilayerAirboxCarrier {
        quantity_id: quantity_id.to_string(),
        unit: unit.to_string(),
        published_quantities: published_quantities
            .into_iter()
            .map(str::to_string)
            .collect(),
        unavailable_quantities,
        quantity_revision,
        grid_revision,
        carrier_revision,
        field_generation,
        provenance,
        cells,
        origin_m,
        cell_size_m,
        carrier_fingerprint: carrier_fingerprint.to_string(),
        sample_count,
        values,
        source_policy: "target_only".to_string(),
        source_grid_fingerprints: source_grid_fingerprints
            .into_iter()
            .map(str::to_string)
            .collect(),
        source_runtime_identity,
    }))
}

fn requested_fdm_multilayer_airbox_carrier(
    snapshot: &SessionStateResponse,
    query: &FieldVectorQuery,
    quantity_id: &str,
) -> Result<Option<FdmMultilayerAirboxCarrier>, ApiError> {
    if query.scope_kind.as_deref().map(str::trim) != Some("airbox")
        || !is_fdm_multilayer_snapshot(snapshot)
    {
        return Ok(None);
    }
    if query
        .scope_id
        .as_deref()
        .is_some_and(|scope_id| !scope_id.is_empty() && scope_id != "airbox")
    {
        return Err(ApiError::not_found("multilayer FDM Airbox scope not found"));
    }
    let candidate = load_fdm_multilayer_airbox_carrier_for_quantity(snapshot, quantity_id)
        .map_err(|reason| ApiError::conflict(format!("multilayer FDM Airbox carrier is malformed: {reason}")))?;
    let candidate = match candidate {
        Some(carrier) => Some(carrier),
        None => load_fdm_multilayer_airbox_carrier(snapshot).map_err(ApiError::conflict)?,
    };
    let Some(carrier) = candidate else {
        return Ok(None);
    };
    if let Some(reason) = carrier.unavailable_quantities.get(quantity_id) {
        return Err(ApiError::not_found(format!(
            "multilayer FDM Airbox field '{quantity_id}' is unavailable: {reason}"
        )));
    }
    if !carrier.published_quantities.contains(quantity_id) {
        return Err(ApiError::not_found(format!(
            "field '{quantity_id}' is not published on the multilayer FDM Airbox carrier"
        )));
    }
    Ok(Some(carrier))
}

pub(crate) fn resolved_fdm_multilayer_airbox_field(
    snapshot: &SessionStateResponse,
    quantity_id: &str,
    component_count: usize,
    carrier: &FdmMultilayerAirboxCarrier,
) -> Result<ResolvedSpatialField<'static>, ApiError> {
    let hydrated;
    let carrier = if carrier.quantity_id != quantity_id || carrier.values.is_empty() {
        hydrated = load_fdm_multilayer_airbox_carrier_values(snapshot, quantity_id, true)
            .map_err(ApiError::conflict)?
            .ok_or_else(|| ApiError::not_found("requested Airbox quantity is not published"))?;
        &hydrated
    } else { carrier };
    let air_membership = resolve_fdm_airbox_membership(
        snapshot,
        carrier.cells,
        carrier.origin_m,
        carrier.cell_size_m,
    )?;
    let mut field = ResolvedSpatialField::from_airbox(
        quantity_id,
        &carrier.quantity_id,
        &carrier.unit,
        component_count,
        carrier.values.clone(),
        carrier.cells,
        carrier.origin_m,
        carrier.cell_size_m,
        air_membership,
        carrier.carrier_fingerprint.clone(),
        carrier.quantity_revision,
        carrier.grid_revision,
        carrier.carrier_revision,
        SpatialFieldSourceKind::Persisted,
    )?;
    field.provenance = carrier.provenance.clone();
    field.field_generation = Some(carrier.field_generation.clone());
    field.validate_contract()?;
    Ok(field)
}

#[path = "transport_charge_zarr.rs"]
mod transport_charge_zarr;

pub(crate) enum TransportArtifactFrame {
    Json { relative_path: String, latest_step: Option<u64> },
    ChargeZarr { relative_path: String, attrs: serde_json::Value, expected: usize },
}

fn invalid_charge_series(error: anyhow::Error) -> ApiError {
    ApiError::internal(format!("invalid stationary CUDA charge series: {error:#}"))
}

pub(crate) fn transport_artifact_frame(
    artifact_dir: &std::path::Path,
    quantity_id: &str,
) -> Result<Option<TransportArtifactFrame>, ApiError> {
    if !STEADY_TRANSPORT_FIELDS.contains(&quantity_id) {
        return Ok(None);
    }
    if matches!(quantity_id, "V_electric" | "J_charge")
        && transport_charge_zarr::selected(artifact_dir).map_err(invalid_charge_series)?
    {
        return transport_charge_zarr::frame(artifact_dir, quantity_id).map_err(invalid_charge_series);
    }
    use fullmag_runner::frames_index::{FramesIndexDocument, FRAMES_INDEX_FILE, FRAMES_INDEX_SCHEMA};

    let latest_step = if try_resolve_artifact_path(artifact_dir, FRAMES_INDEX_FILE)?.is_some() {
        let index: FramesIndexDocument =
            serde_json::from_value(read_json_artifact_value(artifact_dir, FRAMES_INDEX_FILE)?)
                .map_err(|error| ApiError::internal(format!("invalid saved frame index: {error}")))?;
        if index.schema != FRAMES_INDEX_SCHEMA {
            return Err(ApiError::internal("unsupported saved frame index schema"));
        }
        index
            .frames
            .iter()
            .filter(|frame| frame.quantity_ids.iter().any(|id| id == quantity_id))
            .map(|frame| frame.step)
            .max()
    } else {
        None
    };
    let step = latest_step.unwrap_or(0);
    let relative_path = format!("fields/{quantity_id}/step_{step:06}.json");
    Ok(try_resolve_artifact_path(artifact_dir, &relative_path)?
        .map(|_| TransportArtifactFrame::Json { relative_path, latest_step }))
}

fn current_transport_artifact_dir(snapshot: &SessionStateResponse) -> Option<std::path::PathBuf> {
    let root = current_artifact_dir(snapshot)?;
    if let Some(run) = snapshot.run.as_ref().filter(|run| run.run_id.starts_with("run-live-")) {
        // Until the projector publishes this run's completed worker, the
        // accepted manifest may still carry the previous session artifact root.
        let receipt = read_json_artifact_value(&root, "worker_execution_completed.v1.json").ok()?;
        if receipt.pointer("/identity/claim/run_id").and_then(serde_json::Value::as_str)
            != Some(run.run_id.as_str())
        {
            return None;
        }
    }
    Some(root)
}

pub(super) fn has_saved_transport_field(snapshot: &SessionStateResponse, quantity_id: &str) -> bool {
    STEADY_TRANSPORT_FIELDS.contains(&quantity_id) && current_transport_artifact_dir(snapshot)
        .is_some_and(|root| transport_artifact_frame(&root, quantity_id).is_ok_and(|frame| frame.is_some()))
}

fn canonical_transport_field_artifact(
    snapshot: &SessionStateResponse,
    quantity_id: &str,
) -> Result<Option<(String, serde_json::Value, Vec<f64>)>, ApiError> {
    if !STEADY_TRANSPORT_FIELDS.contains(&quantity_id) {
        return Ok(None);
    }
    let Some(artifact_dir) = current_transport_artifact_dir(snapshot) else {
        return Ok(None);
    };
    let Some(frame) = transport_artifact_frame(&artifact_dir, quantity_id)? else {
        return Ok(None);
    };
    let (relative_path, latest_step, artifact, values) = match frame {
        TransportArtifactFrame::Json { relative_path, latest_step } => {
            let artifact = read_json_artifact_value(&artifact_dir, &relative_path)?;
            let values = strict_flat_json_field_values(&artifact).ok_or_else(|| {
                ApiError::internal(format!(
                    "canonical transport field artifact '{relative_path}' values must be one flat array of finite JSON numbers"
                ))
            })?;
            (relative_path, latest_step, artifact, values)
        }
        TransportArtifactFrame::ChargeZarr { relative_path, attrs, expected } => {
            let values = transport_charge_zarr::read_values(
                &artifact_dir, &relative_path, expected, quantity_id == "J_charge",
            ).map_err(invalid_charge_series)?;
            (relative_path, Some(0), attrs, values)
        }
    };
    if latest_step.is_some() && artifact.get("step").and_then(serde_json::Value::as_u64) != latest_step {
        return Err(ApiError::internal("saved transport field step differs from the frame index"));
    }
    let component_count = artifact
        .get("component_count")
        .and_then(serde_json::Value::as_u64)
        .and_then(|value| usize::try_from(value).ok());
    let expected_components = quantity_spec(quantity_id).map(|spec| spec.n_comp as usize);
    let revision = artifact
        .get("revision")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    if artifact
        .get("observable")
        .and_then(serde_json::Value::as_str)
        != Some(quantity_id)
        || component_count != expected_components
        || component_count.is_none_or(|count| count == 0 || values.len() % count != 0)
        || revision == 0
    {
        return Err(ApiError::internal(format!(
            "canonical transport field artifact '{relative_path}' has invalid identity, shape, values, or revision"
        )));
    }
    Ok(Some((relative_path, artifact, values)))
}

fn canonical_transport_field_artifact_revision(artifact: Option<&serde_json::Value>) -> u64 {
    artifact
        .and_then(|value| value.get("revision"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0)
}

fn canonical_transport_artifact_provenance(
    artifact: &serde_json::Value,
    quantity_id: &str,
) -> Result<SpatialFieldProvenance, ApiError> {
    let Some(provenance) = artifact.get("provenance") else {
        return Ok(SpatialFieldProvenance {
            backend: None,
            device: None,
            precision: None,
        });
    };
    let provenance = provenance.as_object().ok_or_else(|| {
        ApiError::internal(format!(
            "canonical transport field artifact '{quantity_id}' provenance must be an object"
        ))
    })?;
    let required_string = |key: &str| {
        provenance
            .get(key)
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .ok_or_else(|| {
                ApiError::internal(format!(
                    "canonical transport field artifact '{quantity_id}' provenance.{key} must be a non-empty string"
                ))
            })
    };
    let device = provenance
        .get("device")
        .or_else(|| {
            if matches!(quantity_id, "V_electric" | "J_charge")
                && provenance.get("execution_engine")?.as_str()? == "cuda_fdm_charge_only"
            {
                return provenance.get("charge_transport")?.get("resolved_device");
            }
            None
        })
        .map(|value| {
            value
                .as_str()
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .ok_or_else(|| {
                    ApiError::internal(format!(
                        "canonical transport field artifact '{quantity_id}' provenance.device must be a non-empty string"
                    ))
                })
        })
        .transpose()?;
    Ok(SpatialFieldProvenance {
        backend: Some(required_string("execution_engine")?),
        device,
        precision: Some(required_string("precision")?),
    })
}

pub(super) fn resolve_transport_spatial_field<'a>(
    snapshot: &'a SessionStateResponse,
    quantity_id: &str,
) -> Result<Option<ResolvedSpatialField<'a>>, ApiError> {
    let Some((relative_path, artifact, values)) = canonical_transport_field_artifact(snapshot, quantity_id)? else {
        return Ok(None);
    };
    let spec = quantity_spec(quantity_id).ok_or_else(|| {
        ApiError::not_found(format!("unknown transport quantity '{quantity_id}'"))
    })?;
    let revision = canonical_transport_field_artifact_revision(Some(&artifact));
    let point_count = values.len() / usize::from(spec.n_comp);
    let grid = json_field_grid(&artifact);
    let provenance = canonical_transport_artifact_provenance(&artifact, quantity_id)?;
    let generation = format!("{relative_path}@{revision}");
    let physical_layout = artifact.get("layout");
    let saved_geometry = physical_layout.and_then(|layout| {
        Some((
            serde_json::from_value::<[f64; 3]>(layout.get("origin_m")?.clone()).ok()?,
            serde_json::from_value::<[f64; 3]>(layout.get("cell_size")?.clone()).ok()?,
        ))
    });
    let saved_grid_fingerprint = physical_layout
        .and_then(|layout| layout.get("grid_fingerprint"))
        .and_then(serde_json::Value::as_str);
    if is_fdm_snapshot(snapshot)
        && grid.is_some_and(|cells| {
            cells == crate::router_v2::handlers::sessions::status::fdm_grid_shape(snapshot, None)
        })
        && saved_geometry.is_some()
        && saved_geometry == crate::router_v2::handlers::sessions::status::fdm_grid_geometry(snapshot)
        && saved_grid_fingerprint.is_some()
        && saved_grid_fingerprint
            == crate::router_v2::handlers::sessions::status::fdm_grid_fingerprint(snapshot)
    {
        return super::resolved_spatial_field::resolve_spatial_field_from_values(
            snapshot, quantity_id, usize::from(spec.n_comp), values, grid,
            SpatialFieldSourceKind::Persisted, revision, Some(generation), provenance,
        ).map(Some);
    }
    ResolvedSpatialField::from_artifact_linear(
        quantity_id,
        usize::from(spec.n_comp),
        values,
        grid.unwrap_or([point_count as u32, 1, 1]),
        revision,
        generation,
        provenance,
    )
    .map(Some)
}

#[derive(Debug)]
struct HysteresisZarrSampleRef {
    sample_index: Option<String>,
    point_id: Option<String>,
    field_value_m_t: Option<String>,
    quantity_id: Option<String>,
    branch_id: Option<String>,
    protocol_role: Option<String>,
    mesh_identity: Option<String>,
    field_revision: Option<String>,
    chunk_key: String,
    cell_count: usize,
    grid: [u32; 3],
}

fn canonical_quantity_id(requested: &str) -> Cow<'_, str> {
    normalize_quantity_id(requested)
        .map(|id| Cow::Borrowed(id.as_str()))
        .unwrap_or_else(|_| Cow::Borrowed(requested))
}

fn hysteresis_snapshot_search_dirs(
    artifact_dir: &std::path::Path,
    stage_id: Option<&str>,
) -> Vec<std::path::PathBuf> {
    let mut roots = vec![artifact_dir.to_path_buf()];
    if artifact_dir.file_name().and_then(|name| name.to_str()) == Some("artifacts") {
        if let Some(parent) = artifact_dir.parent() {
            if parent != artifact_dir {
                roots.push(parent.to_path_buf());
            }
        }
    }

    let mut dirs = Vec::new();
    let mut push_unique = |path: std::path::PathBuf| {
        if !dirs.iter().any(|existing| existing == &path) {
            dirs.push(path);
        }
    };

    push_unique(artifact_dir.to_path_buf());

    let preferred_stage = stage_id
        .map(str::trim)
        .filter(|id| {
            !id.is_empty()
                && *id != "."
                && *id != ".."
                && !id.contains('/')
                && !id.contains('\\')
        });

    if let Some(stage_id) = preferred_stage {
        let suffix_under = format!("_{stage_id}");
        let suffix_dash = format!("-{stage_id}");
        for root in &roots {
            for container in ["stages", "hysteresis"] {
                let direct = root.join(container).join(stage_id);
                if direct.is_dir() {
                    push_unique(direct);
                }
                if let Ok(entries) = std::fs::read_dir(root.join(container)) {
                    let mut matched: Vec<std::path::PathBuf> = entries
                        .flatten()
                        .map(|entry| entry.path())
                        .filter(|path| {
                            path.is_dir()
                                && path.file_name().and_then(|n| n.to_str()).is_some_and(|name| {
                                    name == stage_id
                                        || name.ends_with(&suffix_under)
                                        || name.ends_with(&suffix_dash)
                                })
                        })
                        .collect();
                    matched.sort();
                    for path in matched {
                        push_unique(path);
                    }
                }
            }
        }
    }

    for root in &roots {
        for container in ["stages", "hysteresis"] {
            if let Ok(entries) = std::fs::read_dir(root.join(container)) {
                let mut child_dirs: Vec<std::path::PathBuf> = entries
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| path.is_dir())
                    .collect();
                child_dirs.sort();
                for path in child_dirs {
                    push_unique(path);
                }
            }
        }
        push_unique(root.clone());
    }

    dirs
}

pub(crate) fn persisted_hysteresis_magnetization_values(
    snapshot: &SessionStateResponse,
    snapshot_id: &str,
) -> Result<(Vec<f64>, [u32; 3]), ApiError> {
    let snapshot_id = snapshot_id.trim();
    if snapshot_id.is_empty() {
        return Err(ApiError::bad_request("snapshot_id must not be empty"));
    }
    if snapshot_id.contains('/')
        || snapshot_id.contains('\\')
        || snapshot_id == "."
        || snapshot_id == ".."
    {
        return Err(ApiError::bad_request(
            "snapshot_id must be a single path segment",
        ));
    }
    let artifact_dir = current_artifact_dir(snapshot)
        .ok_or_else(|| ApiError::not_found("no artifact directory for persisted field snapshot"))?;
    for search_dir in hysteresis_snapshot_search_dirs(&artifact_dir, None) {
        if let Some((values, grid)) =
            persisted_hysteresis_zarr_magnetization_values(&search_dir, snapshot_id)?
        {
            validate_persisted_hysteresis_snapshot_domain(snapshot, snapshot_id, &values, grid)?;
            return Ok((values, grid));
        }
        let path = search_dir
            .join("hysteresis_snapshots")
            .join(snapshot_id)
            .join("m.json");
        if path.is_file() {
            let content = std::fs::read_to_string(&path).map_err(|error| {
                ApiError::internal(format!(
                    "failed to read hysteresis snapshot '{}': {}",
                    snapshot_id, error
                ))
            })?;
            let raw: serde_json::Value = serde_json::from_str(&content).map_err(|error| {
                ApiError::internal(format!(
                    "failed to parse hysteresis snapshot '{}': {}",
                    snapshot_id, error
                ))
            })?;
            let values = flatten_json_field_values(&raw);
            let element_count = values.len() / 3;
            let grid = json_field_grid(&raw).unwrap_or([element_count as u32, 1, 1]);
            validate_persisted_hysteresis_snapshot_domain(snapshot, snapshot_id, &values, grid)?;
            return Ok((values, grid));
        }
    }
    Err(ApiError::not_found(format!(
        "hysteresis snapshot '{snapshot_id}' was not found"
    )))
}

pub(crate) async fn validate_hysteresis_snapshot_stage_scope(
    state: &Arc<AppState>,
    stage_id: Option<&str>,
    snapshot_id: &str,
) -> Result<(), ApiError> {
    let Some(stage_id) = stage_id.map(str::trim).filter(|id| !id.is_empty()) else {
        return Ok(());
    };
    if stage_id.contains('/') || stage_id.contains('\\') || stage_id == "." || stage_id == ".." {
        return Err(ApiError::bad_request(
            "stage_id must be a single path segment",
        ));
    }
    let points = read_hysteresis_points_if_available(state, stage_id).await?;
    if points
        .iter()
        .any(|point| point.snapshot_id.as_deref() == Some(snapshot_id))
    {
        return Ok(());
    }
    Err(ApiError::not_found(format!(
        "hysteresis snapshot '{snapshot_id}' is not registered for stage '{stage_id}'"
    )))
}

fn validate_persisted_hysteresis_snapshot_domain(
    snapshot: &SessionStateResponse,
    snapshot_id: &str,
    values: &[f64],
    grid: [u32; 3],
) -> Result<(), ApiError> {
    let element_count = values.len() / 3;
    let grid_count = (grid[0] as usize)
        .checked_mul(grid[1] as usize)
        .and_then(|count| count.checked_mul(grid[2] as usize))
        .ok_or_else(|| {
            ApiError::conflict(format!(
                "hysteresis snapshot '{snapshot_id}' grid dimensions overflow"
            ))
        })?;
    if grid_count != element_count {
        return Err(ApiError::conflict(format!(
            "hysteresis snapshot '{snapshot_id}' grid does not match its magnetization payload"
        )));
    }
    if !field_values_match_current_domain(snapshot, "m", 3, values) {
        return Err(ApiError::conflict(format!(
            "hysteresis snapshot '{snapshot_id}' does not match the current magnetic domain"
        )));
    }
    Ok(())
}

fn persisted_hysteresis_zarr_magnetization_values(
    artifact_dir: &std::path::Path,
    snapshot_id: &str,
) -> Result<Option<(Vec<f64>, [u32; 3])>, ApiError> {
    let field_dir = artifact_dir
        .join(HYSTERESIS_ZARR_STORE)
        .join(HYSTERESIS_ZARR_M_FIELD);
    let Some(sample_ref) =
        find_hysteresis_zarr_sample(&field_dir.join("samples.csv"), snapshot_id)?
    else {
        return Ok(None);
    };
    validate_hysteresis_zarr_root_point_index(
        &artifact_dir.join(HYSTERESIS_ZARR_STORE).join("points.csv"),
        snapshot_id,
        &sample_ref,
    )?;
    let chunk_path = field_dir.join(&sample_ref.chunk_key);
    let mut raw = Vec::new();
    std::fs::File::open(&chunk_path)
        .map_err(|error| {
            ApiError::internal(format!(
                "failed to open hysteresis Zarr chunk '{}': {}",
                chunk_path.display(),
                error
            ))
        })?
        .read_to_end(&mut raw)
        .map_err(|error| {
            ApiError::internal(format!(
                "failed to read hysteresis Zarr chunk '{}': {}",
                chunk_path.display(),
                error
            ))
        })?;
    let expected_len = sample_ref.cell_count * 3 * std::mem::size_of::<f64>();
    if raw.len() != expected_len {
        return Err(ApiError::internal(format!(
            "hysteresis Zarr chunk '{}' has {} bytes, expected {}",
            chunk_path.display(),
            raw.len(),
            expected_len
        )));
    }
    let mut values = vec![0.0; sample_ref.cell_count * 3];
    for component in 0..3 {
        for cell in 0..sample_ref.cell_count {
            let source_offset = (component * sample_ref.cell_count + cell) * 8;
            let mut bytes = [0_u8; 8];
            bytes.copy_from_slice(&raw[source_offset..source_offset + 8]);
            values[cell * 3 + component] = f64::from_le_bytes(bytes);
        }
    }
    Ok(Some((values, sample_ref.grid)))
}

fn find_hysteresis_zarr_sample(
    samples_path: &std::path::Path,
    snapshot_id: &str,
) -> Result<Option<HysteresisZarrSampleRef>, ApiError> {
    if !samples_path.exists() {
        return Ok(None);
    }
    let file = std::fs::File::open(samples_path).map_err(|error| {
        ApiError::internal(format!(
            "failed to open hysteresis Zarr sample index '{}': {}",
            samples_path.display(),
            error
        ))
    })?;
    let mut lines = BufReader::new(file).lines();
    let Some(header_line) = lines.next().transpose().map_err(|error| {
        ApiError::internal(format!(
            "failed to read hysteresis Zarr sample index '{}': {}",
            samples_path.display(),
            error
        ))
    })?
    else {
        return Ok(None);
    };
    let headers: Vec<&str> = header_line.split(',').collect();
    let column_index = |name: &str| {
        headers
            .iter()
            .position(|header| header.trim() == name)
            .ok_or_else(|| {
                ApiError::internal(format!(
                    "hysteresis Zarr sample index '{}' is missing '{}' column",
                    samples_path.display(),
                    name
                ))
            })
    };
    let snapshot_col = column_index("snapshot_id")?;
    let chunk_col = column_index("chunk_key")?;
    let cell_count_col = column_index("cell_count")?;
    let grid_x_col = column_index("grid_x")?;
    let grid_y_col = column_index("grid_y")?;
    let grid_z_col = column_index("grid_z")?;
    let optional_column = |name: &str| headers.iter().position(|header| header.trim() == name);
    let sample_index_col = optional_column("sample_index").or_else(|| optional_column("sample"));
    let point_id_col = optional_column("point_id");
    let field_value_col = optional_column("field_value_mT");
    let quantity_col = optional_column("quantity_id");
    let branch_col = optional_column("branch_id");
    let protocol_role_col = optional_column("protocol_role");
    let mesh_identity_col = optional_column("mesh_identity");
    let field_revision_col = optional_column("field_revision");

    for line in lines {
        let line = line.map_err(|error| {
            ApiError::internal(format!(
                "failed to read hysteresis Zarr sample index '{}': {}",
                samples_path.display(),
                error
            ))
        })?;
        let columns: Vec<&str> = line.split(',').collect();
        if columns
            .get(snapshot_col)
            .is_none_or(|candidate| *candidate != snapshot_id)
        {
            continue;
        }
        let parse_column = |index: usize, name: &str| -> Result<&str, ApiError> {
            columns.get(index).copied().ok_or_else(|| {
                ApiError::internal(format!(
                    "hysteresis Zarr sample row for snapshot '{snapshot_id}' is missing '{}' column",
                    name
                ))
            })
        };
        let cell_count = parse_column(cell_count_col, "cell_count")?
            .parse::<usize>()
            .map_err(|error| {
                ApiError::internal(format!(
                    "invalid hysteresis Zarr cell_count for snapshot '{snapshot_id}': {error}"
                ))
            })?;
        let grid = [
            parse_column(grid_x_col, "grid_x")?
                .parse::<u32>()
                .map_err(|error| {
                    ApiError::internal(format!(
                        "invalid hysteresis Zarr grid_x for snapshot '{snapshot_id}': {error}"
                    ))
                })?,
            parse_column(grid_y_col, "grid_y")?
                .parse::<u32>()
                .map_err(|error| {
                    ApiError::internal(format!(
                        "invalid hysteresis Zarr grid_y for snapshot '{snapshot_id}': {error}"
                    ))
                })?,
            parse_column(grid_z_col, "grid_z")?
                .parse::<u32>()
                .map_err(|error| {
                    ApiError::internal(format!(
                        "invalid hysteresis Zarr grid_z for snapshot '{snapshot_id}': {error}"
                    ))
                })?,
        ];
        let optional_value =
            |index: Option<usize>| index.and_then(|column| columns.get(column).copied());
        return Ok(Some(HysteresisZarrSampleRef {
            sample_index: optional_value(sample_index_col).map(str::to_string),
            point_id: optional_value(point_id_col).map(str::to_string),
            field_value_m_t: optional_value(field_value_col).map(str::to_string),
            quantity_id: optional_value(quantity_col).map(str::to_string),
            branch_id: optional_value(branch_col).map(str::to_string),
            protocol_role: optional_value(protocol_role_col).map(str::to_string),
            mesh_identity: optional_value(mesh_identity_col).map(str::to_string),
            field_revision: optional_value(field_revision_col).map(str::to_string),
            chunk_key: parse_column(chunk_col, "chunk_key")?.to_string(),
            cell_count,
            grid,
        }));
    }
    Ok(None)
}

fn validate_hysteresis_zarr_root_point_index(
    points_path: &std::path::Path,
    snapshot_id: &str,
    sample_ref: &HysteresisZarrSampleRef,
) -> Result<(), ApiError> {
    let file = std::fs::File::open(points_path).map_err(|error| {
        ApiError::internal(format!(
            "failed to open hysteresis Zarr root point index '{}': {}",
            points_path.display(),
            error
        ))
    })?;
    let mut lines = BufReader::new(file).lines();
    let Some(header_line) = lines.next().transpose().map_err(|error| {
        ApiError::internal(format!(
            "failed to read hysteresis Zarr root point index '{}': {}",
            points_path.display(),
            error
        ))
    })?
    else {
        return Err(ApiError::internal(format!(
            "hysteresis Zarr root point index '{}' is empty",
            points_path.display()
        )));
    };
    let headers: Vec<&str> = header_line.split(',').collect();
    let column_index = |name: &str| {
        headers
            .iter()
            .position(|header| header.trim() == name)
            .ok_or_else(|| {
                ApiError::internal(format!(
                    "hysteresis Zarr root point index '{}' is missing '{}' column",
                    points_path.display(),
                    name
                ))
            })
    };
    let snapshot_col = column_index("snapshot_id")?;
    let chunk_col = column_index("chunk_key")?;
    let cell_count_col = column_index("cell_count")?;
    let grid_x_col = column_index("grid_x")?;
    let grid_y_col = column_index("grid_y")?;
    let grid_z_col = column_index("grid_z")?;
    let optional_column = |name: &str| headers.iter().position(|header| header.trim() == name);
    let sample_index_col = optional_column("sample_index").or_else(|| optional_column("sample"));
    let point_id_col = optional_column("point_id");
    let field_value_col = optional_column("field_value_mT");
    let quantity_col = optional_column("quantity_id");
    let branch_col = optional_column("branch_id");
    let protocol_role_col = optional_column("protocol_role");
    let mesh_identity_col = optional_column("mesh_identity");
    let field_revision_col = optional_column("field_revision");

    for line in lines {
        let line = line.map_err(|error| {
            ApiError::internal(format!(
                "failed to read hysteresis Zarr root point index '{}': {}",
                points_path.display(),
                error
            ))
        })?;
        let columns: Vec<&str> = line.split(',').collect();
        if columns
            .get(snapshot_col)
            .is_none_or(|candidate| *candidate != snapshot_id)
        {
            continue;
        }
        let parse_column = |index: usize, name: &str| -> Result<&str, ApiError> {
            columns.get(index).copied().ok_or_else(|| {
                ApiError::internal(format!(
                    "hysteresis Zarr root point row for snapshot '{snapshot_id}' is missing '{}' column",
                    name
                ))
            })
        };
        let require_optional_match = |column: Option<usize>,
                                      expected: &Option<String>,
                                      name: &str|
         -> Result<(), ApiError> {
            if let (Some(column), Some(expected)) = (column, expected) {
                let actual = parse_column(column, name)?;
                if actual != expected {
                    return Err(ApiError::internal(format!(
                        "hysteresis Zarr root point index {name} mismatch for snapshot '{snapshot_id}': got {actual:?}, expected {expected:?}"
                    )));
                }
            }
            Ok(())
        };
        require_optional_match(sample_index_col, &sample_ref.sample_index, "sample_index")?;
        require_optional_match(point_id_col, &sample_ref.point_id, "point_id")?;
        require_optional_match(
            field_value_col,
            &sample_ref.field_value_m_t,
            "field_value_mT",
        )?;
        require_optional_match(quantity_col, &sample_ref.quantity_id, "quantity_id")?;
        require_optional_match(branch_col, &sample_ref.branch_id, "branch_id")?;
        require_optional_match(
            protocol_role_col,
            &sample_ref.protocol_role,
            "protocol_role",
        )?;
        require_optional_match(
            mesh_identity_col,
            &sample_ref.mesh_identity,
            "mesh_identity",
        )?;
        require_optional_match(
            field_revision_col,
            &sample_ref.field_revision,
            "field_revision",
        )?;
        let expected_chunk_key = format!("{HYSTERESIS_ZARR_M_FIELD}/{}", sample_ref.chunk_key);
        let actual_chunk_key = parse_column(chunk_col, "chunk_key")?;
        if actual_chunk_key != expected_chunk_key {
            return Err(ApiError::internal(format!(
                "hysteresis Zarr root point index chunk_key mismatch for snapshot '{snapshot_id}': got {actual_chunk_key:?}, expected {expected_chunk_key:?}"
            )));
        }
        let parse_usize = |index: usize, name: &str| -> Result<usize, ApiError> {
            parse_column(index, name)?.parse::<usize>().map_err(|error| {
                ApiError::internal(format!(
                    "invalid hysteresis Zarr root point index {name} for snapshot '{snapshot_id}': {error}"
                ))
            })
        };
        let cell_count = parse_usize(cell_count_col, "cell_count")?;
        let grid = [
            parse_usize(grid_x_col, "grid_x")? as u32,
            parse_usize(grid_y_col, "grid_y")? as u32,
            parse_usize(grid_z_col, "grid_z")? as u32,
        ];
        if cell_count != sample_ref.cell_count || grid != sample_ref.grid {
            return Err(ApiError::internal(format!(
                "hysteresis Zarr root point index grid/cell mismatch for snapshot '{snapshot_id}'"
            )));
        }
        return Ok(());
    }
    Err(ApiError::internal(format!(
        "hysteresis Zarr root point index '{}' has no row for snapshot '{}'",
        points_path.display(),
        snapshot_id
    )))
}

fn insert_field_headers(
    resp: &mut axum::response::Response,
    quantity_id: &str,
    component: &ComponentSelection,
    field_revision: u64,
    domain_gen_id: &str,
    point_count: usize,
    value_count: usize,
) {
    let h = resp.headers_mut();
    let insert_str = |hm: &mut axum::http::HeaderMap, name, val: String| {
        if let Ok(v) = HeaderValue::from_str(&val) {
            hm.insert(name, v);
        }
    };
    insert_str(
        h,
        axum::http::HeaderName::from_static(HDR_FIELD_REVISION),
        field_revision.to_string(),
    );
    insert_str(
        h,
        axum::http::HeaderName::from_static(HDR_DOMAIN_GEN_ID),
        domain_gen_id.to_string(),
    );
    insert_str(
        h,
        axum::http::HeaderName::from_static(HDR_QUANTITY_ID),
        quantity_id.to_string(),
    );
    let comp_str = match component {
        ComponentSelection::Full => "full".to_string(),
        ComponentSelection::Magnitude => "magnitude".to_string(),
        ComponentSelection::Frobenius => "frobenius".to_string(),
        ComponentSelection::SpinFlow(spin) => format!("spin_flow_{}", ["x", "y", "z"][*spin]),
        ComponentSelection::Trace => "trace".to_string(),
        ComponentSelection::VonMises => "von_mises".to_string(),
        ComponentSelection::MagnitudeSquared => "magnitude_squared".to_string(),
        ComponentSelection::AbsIndex(i) => format!("abs_c{}", i),
        ComponentSelection::Index(i) => format!("c{}", i),
    };
    insert_str(
        h,
        axum::http::HeaderName::from_static(HDR_COMPONENT),
        comp_str,
    );
    insert_str(
        h,
        axum::http::HeaderName::from_static(HDR_ENCODING),
        "FMVP;version=2".to_string(),
    );
    insert_str(
        h,
        axum::http::HeaderName::from_static(HDR_POINT_COUNT),
        point_count.to_string(),
    );
    insert_str(
        h,
        axum::http::HeaderName::from_static(HDR_VALUE_COUNT),
        value_count.to_string(),
    );
    let n_comp_out = if point_count > 0 {
        value_count / point_count
    } else {
        0
    };
    insert_str(
        h,
        axum::http::HeaderName::from_static("x-fullmag-n-comp"),
        n_comp_out.to_string(),
    );
}

fn insert_artifact_generation_header(
    resp: &mut axum::response::Response,
    generation_id: Option<&str>,
) {
    let Some(generation_id) = generation_id else {
        return;
    };
    if let Ok(value) = HeaderValue::from_str(generation_id) {
        resp.headers_mut().insert(
            HeaderName::from_static(HDR_ARTIFACT_GEN_ID),
            value,
        );
    }
}

fn insert_scope_headers(resp: &mut axum::response::Response, scope: Option<&ResolvedFieldScope>) {
    let Some(scope) = scope else {
        return;
    };
    let h = resp.headers_mut();
    if let Ok(value) = HeaderValue::from_str(&scope.kind) {
        h.insert(axum::http::HeaderName::from_static(HDR_SCOPE_KIND), value);
    }
    if let Some(id) = scope.id.as_deref() {
        if let Ok(value) = HeaderValue::from_str(id) {
            h.insert(axum::http::HeaderName::from_static(HDR_SCOPE_ID), value);
        }
    }
}

fn insert_snapshot_header(resp: &mut axum::response::Response, snapshot_id: Option<&str>) {
    let Some(snapshot_id) = snapshot_id else {
        return;
    };
    if let Ok(value) = HeaderValue::from_str(snapshot_id) {
        resp.headers_mut()
            .insert(HeaderName::from_static(HDR_SNAPSHOT_ID), value);
    }
}

fn insert_field_vector_binary_headers(
    resp: &mut axum::response::Response,
    encoding_version: u8,
    topology_hash: Option<&str>,
    indexing: Option<FieldVectorIndexing>,
    node_index_count: Option<usize>,
) {
    let h = resp.headers_mut();
    if let Ok(value) = HeaderValue::from_str(&format!("FMVP;version={encoding_version}")) {
        h.insert(HeaderName::from_static(HDR_ENCODING), value);
    }
    h.insert(
        HeaderName::from_static(HDR_PAYLOAD_STATE),
        if encoding_version >= 3 {
            HeaderValue::from_static("current")
        } else {
            HeaderValue::from_static("legacy_unverified")
        },
    );
    if let Some(topology_hash) = topology_hash {
        if let Ok(value) = HeaderValue::from_str(topology_hash) {
            h.insert(
                HeaderName::from_static("x-fullmag-mesh-topology-hash"),
                value,
            );
        }
    }
    if let Some(indexing) = indexing {
        h.insert(
            HeaderName::from_static(HDR_FIELD_INDEXING),
            HeaderValue::from_static(indexing.as_str()),
        );
    }
    if let Some(node_index_count) = node_index_count {
        if let Ok(value) = HeaderValue::from_str(&node_index_count.to_string()) {
            h.insert(HeaderName::from_static(HDR_NODE_INDEX_COUNT), value);
        }
    }
}

fn insert_field_vector_carrier_revision_header(
    resp: &mut axum::response::Response,
    carrier_revision: Option<u64>,
) {
    if let Some(revision) = carrier_revision {
        if let Ok(value) = HeaderValue::from_str(&revision.to_string()) {
            resp.headers_mut().insert(
                HeaderName::from_static("x-fullmag-carrier-revision"),
                value,
            );
        }
    }
}

fn field_vector_binary_header_counts(binary: &[u8]) -> (u8, usize, usize) {
    if binary.len() < 16 || &binary[0..4] != b"FMVP" {
        return (0, 0, 0);
    }
    let version = binary[4];
    let n_comp = (binary[6] as usize).max(1);
    let value_count = u32::from_le_bytes(binary[12..16].try_into().unwrap()) as usize;
    (version, value_count / n_comp, value_count)
}

// ── Catalog ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct FieldFreshness {
    source_step: u64,
    source_time_seconds: Option<f64>,
    source_revision: u64,
    materialized_at_unix_ms: u64,
    stale_by_steps: u64,
    materialization_wall_time_ns: u64,
    state: FieldMaterializationState,
    materialization_reason_code: Option<String>,
    materialization_error: Option<String>,
}

fn completed_field_freshness(
    current_step: u64,
    source_step: u64,
    source_revision: u64,
    materialized_at_unix_ms: u64,
    materialization_wall_time_ns: u64,
) -> FieldFreshness {
    let stale_by_steps = current_step.saturating_sub(source_step);
    FieldFreshness {
        source_step,
        source_time_seconds: None,
        source_revision,
        materialized_at_unix_ms,
        stale_by_steps,
        materialization_wall_time_ns,
        state: if stale_by_steps == 0 {
            FieldMaterializationState::Complete
        } else {
            FieldMaterializationState::StaleComplete
        },
        materialization_reason_code: (stale_by_steps > 0)
            .then_some("field_stale_complete".to_string()),
        materialization_error: None,
    }
}

fn current_source_step(snapshot: &SessionStateResponse) -> u64 {
    if let Some(publication) = crate::live_authored_initial_state::current_publication(snapshot) {
        return publication.frame.source_step;
    }
    snapshot
        .live_state
        .as_ref()
        .map(|state| state.latest_step.step)
        .unwrap_or(0)
}

fn freshness_from_selected_observation_frame(
    snapshot: &SessionStateResponse,
    quantity_id: &str,
    mut freshness: FieldFreshness,
) -> FieldFreshness {
    let n_comp = quantity_spec(quantity_id)
        .map(|spec| usize::from(spec.n_comp))
        .unwrap_or(3);
    let Some(frame) = resolved_current_field_observation_frame(snapshot, quantity_id, n_comp)
    else {
        return freshness;
    };
    freshness.source_step = frame.source_step;
    freshness.source_time_seconds = frame
        .source_time_seconds
        .filter(|time| time.is_finite() && *time >= 0.0);
    freshness.stale_by_steps = current_source_step(snapshot).saturating_sub(frame.source_step);
    freshness.state = if freshness.stale_by_steps == 0 {
        FieldMaterializationState::Complete
    } else {
        FieldMaterializationState::StaleComplete
    };
    freshness.materialization_reason_code = (freshness.stale_by_steps > 0)
        .then_some("field_stale_complete".to_string());
    freshness
}

fn latest_json_field_freshness(
    snapshot: &SessionStateResponse,
    value: &serde_json::Value,
    quantity_id: &str,
) -> FieldFreshness {
    if quantity_id == "mat_alpha" {
        if let Some(revision) = crate::live_authored_damping::publication_revision(snapshot)
            .filter(|_| crate::live_authored_damping::matches_publication(snapshot, value))
        {
            // The edit belongs to a scene revision and has no physical solver clock.
            return completed_field_freshness(0, 0, revision, 0, 0);
        }
    }
    let precedence = latest_field_source_precedence(snapshot, value);
    let current_step = current_source_step(snapshot);
    let mut freshness = completed_field_freshness(
        current_step,
        precedence.source_step,
        precedence.source_revision,
        precedence.materialized_at_unix_ms,
        value
            .get("materialization_wall_time_ns")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
    );
    freshness.source_time_seconds = value
        .get("source_time_seconds")
        .and_then(serde_json::Value::as_f64)
        .filter(|time| time.is_finite() && *time >= 0.0);
    freshness
}

fn preview_field_freshness(
    snapshot: &SessionStateResponse,
    field: &fullmag_runner::LivePreviewField,
) -> FieldFreshness {
    let precedence = preview_field_source_precedence(field);
    let mut freshness = completed_field_freshness(
        current_source_step(snapshot),
        precedence.source_step,
        precedence.source_revision,
        precedence.materialized_at_unix_ms,
        field.materialization_wall_time_ns,
    );
    freshness.source_time_seconds = field
        .source_time_seconds
        .filter(|time| time.is_finite() && *time >= 0.0);
    freshness
}

fn preview_cache_is_fresher(snapshot: &SessionStateResponse, quantity_id: &str) -> bool {
    let Some(preview) = snapshot.preview_cache.get(quantity_id) else {
        return false;
    };
    if !preview_field_source_is_qualified(snapshot, preview) {
        return false;
    }
    let n_comp = quantity_spec(quantity_id)
        .map(|spec| spec.n_comp as usize)
        .unwrap_or(3);
    if !field_values_match_current_domain(
        snapshot,
        quantity_id,
        n_comp,
        &preview.vector_field_values,
    ) {
        return false;
    }
    let Some(latest) = snapshot.latest_fields.get(quantity_id) else {
        return true;
    };
    if !latest_field_source_is_qualified(snapshot, quantity_id, latest) {
        return true;
    }
    preview_cache_precedes_latest(snapshot, quantity_id)
}

fn resolved_current_field_grid(
    snapshot: &SessionStateResponse,
    grid: Option<[u32; 3]>,
    point_count: usize,
) -> [u32; 3] {
    match grid {
        Some(grid)
            if snapshot.fem_mesh.is_some() && !is_fdm_snapshot(snapshot) && grid.contains(&0) =>
        {
            // Unstructured FEM geometry is carried by FMVP v3 topology metadata,
            // while its grid header is the canonical linear node-count carrier.
            [point_count as u32, 1, 1]
        }
        Some(grid) => grid,
        None if is_fdm_snapshot(snapshot) => {
            let domain_grid = fdm_grid_shape(
                snapshot,
                snapshot
                    .live_state
                    .as_ref()
                    .map(|state| state.latest_step.grid),
            );
            let domain_count = domain_grid.into_iter().try_fold(1usize, |count, axis| {
                usize::try_from(axis).ok()?.checked_mul(count)
            });
            (domain_count == Some(point_count))
                .then_some(domain_grid)
                .unwrap_or([point_count as u32, 1, 1])
        }
        None => [point_count as u32, 1, 1],
    }
}

fn resolved_current_field_values<'a>(
    snapshot: &'a SessionStateResponse,
    quantity_id: &str,
    n_comp: usize,
) -> Option<(ResolvedSpatialField<'a>, [u32; 3], FieldFreshness)> {
    let field = resolve_current_spatial_field(snapshot, quantity_id, n_comp)
        .ok()
        .flatten()?;
    let point_count = field.values.len() / n_comp.max(1);
    let grid = resolved_current_field_grid(snapshot, field.source_grid, point_count);
    let mut freshness = match field.source_kind {
        SpatialFieldSourceKind::Materialized => latest_json_field_freshness(
            snapshot,
            snapshot.latest_fields.get(quantity_id)?,
            quantity_id,
        ),
        SpatialFieldSourceKind::Preview => {
            preview_field_freshness(snapshot, snapshot.preview_cache.get(quantity_id)?)
        }
        SpatialFieldSourceKind::Live => completed_field_freshness(
            current_source_step(snapshot),
            current_source_step(snapshot),
            0,
            snapshot
                .live_state
                .as_ref()
                .map(|state| state.updated_at_unix_ms.min(u64::MAX as u128) as u64)
                .unwrap_or(0),
            0,
        ),
        SpatialFieldSourceKind::Persisted => return None,
    };
    if quantity_id == "m" {
        freshness = freshness_from_selected_observation_frame(snapshot, quantity_id, freshness);
    }
    Some((field, grid, freshness))
}

fn snapshot_field_provenance(snapshot: &SessionStateResponse) -> SpatialFieldProvenance {
    SpatialFieldProvenance {
        backend: snapshot.session.resolved_backend.clone(),
        device: snapshot.session.resolved_device.clone(),
        precision: snapshot.session.resolved_precision.clone(),
    }
}

fn materializer_request_freshness(
    snapshot: &SessionStateResponse,
    status: &fullmag_runner::LiveFieldMaterializationStatus,
) -> FieldFreshness {
    let (state, reason_code) = match status.state {
        fullmag_runner::LiveFieldMaterializationState::Pending => (
            FieldMaterializationState::Pending,
            Some("field_materialization_pending".to_string()),
        ),
        fullmag_runner::LiveFieldMaterializationState::Complete => {
            (FieldMaterializationState::Complete, None)
        }
        fullmag_runner::LiveFieldMaterializationState::Superseded => (
            FieldMaterializationState::StaleComplete,
            Some("field_materialization_stale".to_string()),
        ),
        fullmag_runner::LiveFieldMaterializationState::Error => (
            FieldMaterializationState::Error,
            Some("field_materialization_error".to_string()),
        ),
    };
    FieldFreshness {
        source_step: status.source_step,
        source_time_seconds: None,
        source_revision: status.request_revision,
        materialized_at_unix_ms: 0,
        stale_by_steps: current_source_step(snapshot).saturating_sub(status.source_step),
        materialization_wall_time_ns: 0,
        state,
        materialization_reason_code: reason_code,
        materialization_error: status.error.clone(),
    }
}

fn completed_payload_freshness_with_materializer_status(
    mut freshness: FieldFreshness,
    status: &fullmag_runner::LiveFieldMaterializationStatus,
) -> FieldFreshness {
    match status.state {
        fullmag_runner::LiveFieldMaterializationState::Pending
        | fullmag_runner::LiveFieldMaterializationState::Superseded => {
            freshness.state = FieldMaterializationState::StaleComplete;
            freshness.materialization_reason_code = Some("field_stale_complete".to_string());
            freshness.materialization_error = None;
        }
        fullmag_runner::LiveFieldMaterializationState::Error => {
            freshness.state = FieldMaterializationState::Error;
            freshness.materialization_reason_code = Some("field_materialization_error".to_string());
            freshness.materialization_error = status.error.clone();
        }
        fullmag_runner::LiveFieldMaterializationState::Complete => {}
    }
    freshness
}

fn materializer_status<'a>(
    snapshot: &'a SessionStateResponse,
    quantity_id: &str,
) -> Option<&'a fullmag_runner::LiveFieldMaterializationStatus> {
    if quantity_id == "mat_alpha" && crate::live_authored_damping::publication_revision(snapshot).is_some() {
        return None;
    }
    relevant_field_materialization_status(snapshot, quantity_id)
}

fn legacy_pending_field_freshness(snapshot: &SessionStateResponse) -> FieldFreshness {
    FieldFreshness {
        source_step: current_source_step(snapshot),
        source_time_seconds: None,
        source_revision: snapshot.display_selection.revision,
        materialized_at_unix_ms: 0,
        stale_by_steps: 0,
        materialization_wall_time_ns: 0,
        state: FieldMaterializationState::Pending,
        materialization_reason_code: Some("field_unmaterialized".to_string()),
        materialization_error: None,
    }
}

// Run admission binds the SessionManifest and RunManifest to the same run ID.
// The accepted field generation is not a terminal-run marker: same-run
// replacements can be published while a later stage is still running.
fn current_run_has_live_field_provider(snapshot: &SessionStateResponse) -> bool {
    snapshot
        .run
        .as_ref()
        .is_some_and(|run| run.run_id == snapshot.session.run_id && run.status == "running")
}

/// A live run can materialize any resolved field the worker supports, even
/// when the field is not the currently selected viewport quantity. The read
/// itself records demand before reaching this check, so return a retryable
/// response while the worker captures that demand on its next observation.
fn active_run_field_request_pending(
    snapshot: &SessionStateResponse,
    snapshot_id: Option<&str>,
    quantity_id: &str,
) -> bool {
    snapshot_id.is_none()
        && current_run_has_live_field_provider(snapshot)
        && snapshot
            .live_state
            .as_ref()
            .is_some_and(|state| state.status == "running")
        && !materializer_status(snapshot, quantity_id).is_some_and(|status| {
            status.state == fullmag_runner::LiveFieldMaterializationState::Error
        })
        && capability_supports_quantity(snapshot, quantity_id) == Some(true)
}

fn validate_field_vector_generation_precondition(
    query: &FieldVectorQuery,
    snapshot: &SessionStateResponse,
) -> Result<(), ApiError> {
    let Some(expected) = query
        .expected_generation_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok(());
    };
    let actual = domain_generation_id(snapshot);
    if expected != actual {
        return Err(ApiError::conflict(format!(
            "stale_generation_id: expected '{expected}', current generation is '{actual}'"
        )));
    }
    Ok(())
}

fn validate_analysis_artifact_generation_precondition_in_source(
    query: &FieldVectorQuery,
    source: &crate::modal_artifact_source::ModalArtifactSource,
    artifact_path: &str,
) -> Result<Option<String>, ApiError> {
    match source {
        crate::modal_artifact_source::ModalArtifactSource::LocalDirectory {
            generation, ..
        } => validate_analysis_artifact_generation_precondition(
            query,
            generation.as_ref(),
            artifact_path,
        ),
        crate::modal_artifact_source::ModalArtifactSource::CasManifest { manifest, .. } => {
            if !manifest.members.contains_key(artifact_path) {
                return Err(ApiError::conflict(
                    "frequency_domain_artifact_generation_member_missing",
                ));
            }
            let expected = query
                .expected_artifact_generation_id
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty());
            let actual = manifest.generation_id.as_str();
            if expected != Some(actual) {
                return Err(ApiError::conflict(format!(
                    "stale_artifact_generation_id: expected a metadata-bound generation id, current generation is '{actual}'"
                )));
            }
            Ok(Some(actual.to_string()))
        }
    }
}

fn validate_analysis_artifact_generation_precondition(
    query: &FieldVectorQuery,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
    artifact_path: &str,
) -> Result<Option<String>, ApiError> {
    let expected = query
        .expected_artifact_generation_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let Some(generation) = generation else {
        return if expected.is_some() {
            Err(ApiError::conflict(
                "frequency_domain_artifact_generation_unavailable",
            ))
        } else {
            Ok(None)
        };
    };
    if !generation
        .commit
        .content
        .members
        .contains_key(artifact_path)
    {
        return Err(ApiError::conflict(
            "frequency_domain_artifact_generation_member_missing",
        ));
    }
    let actual = generation.commit.generation_id.as_str();
    if expected != Some(actual) {
        return Err(ApiError::conflict(format!(
            "stale_artifact_generation_id: expected a metadata-bound generation id, current generation is '{actual}'"
        )));
    }
    Ok(Some(actual.to_string()))
}

fn validate_field_vector_carrier_precondition(
    query: &FieldVectorQuery,
    carrier_revision: Option<u64>,
) -> Result<(), ApiError> {
    let Some(expected) = query
        .expected_carrier_revision
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok(());
    };
    let Some(actual) = carrier_revision else {
        return Err(ApiError::conflict(
            "stale_carrier_revision: requested field carrier is not published",
        ));
    };
    if expected != actual.to_string() {
        return Err(ApiError::conflict(format!(
            "stale_carrier_revision: expected '{expected}', current carrier revision is '{actual}'"
        )));
    }
    Ok(())
}

fn field_vector_carrier_revision(
    snapshot: &SessionStateResponse,
    resolved_scope: Option<&ResolvedFieldScope>,
    airbox_field: Option<&ResolvedSpatialField<'_>>,
) -> Option<u64> {
    airbox_field
        .map(|field| field.mesh_or_grid_revision)
        .or_else(|| {
            resolved_scope
                .and_then(|scope| scope.carrier_hash.as_deref())
                .and_then(|hash| hash.strip_prefix("sha256:"))
                .and_then(sha256_hex_revision)
        })
        .or_else(|| {
            if is_fdm_snapshot(snapshot) {
                Some(domain_generation_revision(snapshot))
            } else {
                snapshot.fem_mesh.as_ref().map(|_| snapshot.mesh_revision)
            }
        })
}

fn pending_field_scope_point_count(
    snapshot: &SessionStateResponse,
    quantity_id: &str,
) -> Result<usize, ApiError> {
    if is_fdm_snapshot(snapshot) {
        if is_fdm_multilayer_snapshot(snapshot) {
            let count = snapshot
                .metadata
                .as_ref()
                .and_then(|metadata| metadata.get("artifact_layout"))
                .and_then(|layout| layout.get("layers"))
                .and_then(serde_json::Value::as_array)
                .and_then(|layers| {
                    layers.iter().try_fold(0usize, |total, layer| {
                        let count = layer
                            .get("value_count")
                            .and_then(serde_json::Value::as_u64)
                            .and_then(|value| usize::try_from(value).ok())?;
                        total.checked_add(count)
                    })
                });
            return count.ok_or_else(|| {
                ApiError::not_found(
                    "field scope cannot be resolved before the multilayer carrier is published",
                )
            });
        }

        return load_resolved_fdm_membership(snapshot)
            .map(|membership| membership.cell_membership.len())
            .map_err(|error| {
                ApiError::not_found(format!(
                    "field scope cannot be resolved before FDM membership is published: {}",
                    error.message
                ))
            });
    }

    let mesh = snapshot.fem_mesh.as_ref().ok_or_else(|| {
        ApiError::not_found(format!(
            "field scope for '{quantity_id}' cannot be resolved before the FEM mesh is published"
        ))
    })?;
    Ok(
        if !current_fem_damping_uses_nodes(snapshot, quantity_id)
            && quantity_spec(quantity_id).is_some_and(|spec| spec.location.as_str() == "cell") {
            mesh.cell_count()
        } else {
            mesh.nodes.len()
        },
    )
}

fn validate_pending_field_vector_scope(
    query: &FieldVectorQuery,
    snapshot: &SessionStateResponse,
    workspace_selection: Option<&crate::schemas::workspace::WorkspaceSelectionResource>,
    quantity_id: &str,
) -> Result<(), ApiError> {
    let Some(scope_kind) = query
        .scope_kind
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != "full")
    else {
        return Ok(());
    };

    // The multilayer Airbox identity is independent of the field payload and
    // is checked by `requested_fdm_multilayer_airbox_carrier`, including the
    // canonical optional `airbox` scope id. A missing carrier is therefore a
    // pending resource, not an unknown scope.
    if is_fdm_multilayer_snapshot(snapshot) && scope_kind == "airbox" {
        return Ok(());
    }

    let raw_point_count = pending_field_scope_point_count(snapshot, quantity_id)?;
    resolve_field_scope(
        query,
        snapshot,
        workspace_selection,
        raw_point_count,
        quantity_id,
        None,
    )?;
    Ok(())
}

async fn active_compute_fields_command_id_for_pending_quantity(
    state: &AppState,
    snapshot: &SessionStateResponse,
    query: &FieldVectorQuery,
    quantity_id: &str,
) -> Option<String> {
    let scope_kind = query
        .scope_kind
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("full")
        .to_string();
    let scope_id = query
        .scope_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| (scope_kind == "airbox").then(|| "airbox".to_string()));
    let generation_id = domain_generation_id(snapshot);
    let ledger = state.current_command_ledger.lock().await;
    ledger
        .iter()
        .rev()
        .find(|record| {
            record.command.kind == "compute_fields"
                && matches!(
                    record.status,
                    CommandLifecycleState::Queued
                        | CommandLifecycleState::Accepted
                        | CommandLifecycleState::Dispatched
                        | CommandLifecycleState::Running
                )
                && record
                    .command
                    .field_materialization_requirements
                    .iter()
                    .any(|requirement| {
                        requirement.generation_id == generation_id
                            && requirement.scope_kind == scope_kind
                            && requirement.scope_id == scope_id
                            && requirement.quantity_ids.iter().any(|requested| {
                                canonical_quantity_id(requested).as_ref() == quantity_id
                            })
                    })
        })
        .map(|record| record.command.command_id.clone())
}

async fn pending_field_vector_response(
    query: &FieldVectorQuery,
    quantity_id: &str,
    generation_id: String,
    reason_code: &str,
    command_id: Option<String>,
) -> axum::response::Response {
    let scope_kind = query
        .scope_kind
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("full")
        .to_string();
    let scope_id = query
        .scope_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    (
        StatusCode::ACCEPTED,
        Json(FieldVectorPendingResponse {
            state: "pending".to_string(),
            reason_code: reason_code.to_string(),
            retry_after_ms: FIELD_VECTOR_PENDING_RETRY_AFTER_MS,
            command_id,
            quantity_id: quantity_id.to_string(),
            scope_kind,
            scope_id,
            generation_id,
        }),
    )
        .into_response()
}

fn invalid_live_magnetization_is_present(snapshot: &SessionStateResponse) -> bool {
    snapshot
        .live_state
        .as_ref()
        .filter(|state| state.latest_step.is_physical_observation())
        .and_then(|state| state.latest_step.magnetization.as_ref())
        .is_some()
        && !live_magnetization_available(snapshot)
}

fn invalid_current_field_source_is_present(
    snapshot: &SessionStateResponse,
    quantity_id: &str,
    n_comp: usize,
) -> bool {
    let invalid_latest = snapshot
        .latest_fields
        .get(quantity_id)
        .is_some_and(|value| {
            latest_field_source_is_qualified(snapshot, quantity_id, value)
                && !json_field_matches_current_domain(snapshot, quantity_id, n_comp, value)
        });
    let invalid_live = quantity_id == "m" && invalid_live_magnetization_is_present(snapshot);
    invalid_latest || invalid_live
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/fields",
    params(crate::schemas::fields::ArtifactFieldCatalogQuery),
    responses(
        (status = 200, description = "Field catalog", body = FieldCatalog),
        (status = 404, description = "No active workspace"),
    ),
    tag = "data"
)]
pub async fn get_field_catalog(
    State(state): State<Arc<AppState>>,
    Query(query): Query<crate::schemas::fields::ArtifactFieldCatalogQuery>,
) -> Result<Json<FieldCatalog>, ApiError> {
    if let Some(stage) = query.stage_id.as_deref() {
        return super::inspection_field_provider::field_catalog_for_stage(&state, stage).await.map(Json);
    }
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let guard = state.current_live_state.read().await;
    let snapshot = guard
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    crate::ensure_current_live_request_context(
        snapshot,
        &request_context,
        state
            .current_live_session_epoch
            .load(std::sync::atomic::Ordering::Acquire),
    )?;

    let gen_id = domain_generation_id(snapshot);

    let mut quantities = Vec::new();
    let mut materialized_carriers =
        BTreeMap::<String, (String, Option<String>, String, String)>::new();

    for (qid, value) in snapshot.latest_fields.entries() {
        if !latest_field_source_is_qualified(snapshot, qid, value) {
            continue;
        }
        if preview_cache_is_fresher(snapshot, qid) {
            continue;
        }
        let n_comp = quantity_spec(qid)
            .map(|spec| spec.n_comp as usize)
            .unwrap_or(3);
        if let Some(reader) = snapshot.latest_fields.binary_reader(qid) {
            let Some(resolved) = resolve_current_spatial_field_metadata(snapshot, qid, n_comp)? else { continue; };
            remember_materialized_carrier_metadata(&mut materialized_carriers, &resolved);
            push_field_descriptor(&mut quantities, qid, &resolved.canonical_unit,
                value.get("spatial_kind").and_then(serde_json::Value::as_str)
                    .filter(|kind| kind.starts_with("fem_")),
                resolved.quantity_revision, &gen_id, latest_json_field_freshness(snapshot, value, qid),
                reader.reference().value_count > 0);
            continue;
        }
        let resolved = if let Some(field) = resolve_transport_spatial_field(snapshot, qid)? {
            field
        } else {
            let Some(field) = resolve_current_spatial_field_metadata(snapshot, qid, n_comp)? else {
                continue;
            };
            field
        };
        remember_materialized_carrier_metadata(&mut materialized_carriers, &resolved);
        let freshness = latest_json_field_freshness(snapshot, value, qid);
        let freshness = if qid == "m" {
            freshness_from_selected_observation_frame(snapshot, qid, freshness)
        } else {
            freshness
        };
        push_field_descriptor(
            &mut quantities,
            qid,
            &resolved.canonical_unit,
            current_fem_damping_uses_nodes(snapshot, qid).then_some("node").or_else(||
                value.get("spatial_kind").and_then(serde_json::Value::as_str)
                    .filter(|kind| kind.starts_with("fem_"))),
            resolved.quantity_revision,
            &gen_id,
            freshness,
            json_field_value_count(value) > 0 || !resolved.values.is_empty(),
        );
    }

    for (qid, field) in snapshot.preview_cache.iter() {
        if !preview_field_source_is_qualified(snapshot, field) {
            continue;
        }
        if quantities.iter().any(|q| q.quantity_id == *qid) {
            continue;
        }
        let n_comp = quantity_spec(qid)
            .map(|spec| spec.n_comp as usize)
            .unwrap_or(3);
        let Some(resolved) = resolve_current_spatial_field_metadata(snapshot, qid, n_comp)? else {
            continue;
        };
        remember_materialized_carrier_metadata(&mut materialized_carriers, &resolved);
        let freshness = preview_field_freshness(snapshot, field);
        let freshness = if qid == "m" {
            freshness_from_selected_observation_frame(snapshot, qid, freshness)
        } else {
            freshness
        };
        push_field_descriptor(
            &mut quantities,
            qid,
            &resolved.canonical_unit,
            field
                .spatial_kind
                .starts_with("fem_")
                .then_some(field.spatial_kind.as_str()),
            resolved.quantity_revision,
            &gen_id,
            freshness,
            !field.vector_field_values.is_empty(),
        );
    }

    // A multilayer Airbox is a separately materialized observation carrier.
    // It is intentionally not tested against the current magnetic-domain
    // cardinality and is advertised only after its manifest and payload agree.
    for quantity in ["H_demag", "H_eff"] {
    if let Ok(Some(carrier)) = load_fdm_multilayer_airbox_carrier_for_quantity(snapshot, quantity) {
        let quantity_id = carrier.quantity_id.clone();
        let component_count = quantity_spec(&quantity_id)
            .map(|spec| usize::from(spec.n_comp))
            .unwrap_or(0);
        if component_count > 0
            && !quantities
                .iter()
                .any(|quantity| quantity.quantity_id == quantity_id)
        {
                materialized_carriers.insert(quantity_id.clone(), (
                    "airbox".into(), Some("airbox".into()),
                    format!("sha256:{}", carrier.carrier_fingerprint), carrier.carrier_fingerprint.clone(),
                ));
                push_field_descriptor(
                    &mut quantities,
                    &quantity_id,
                    &carrier.unit,
                    Some("airbox_only"),
                    carrier.quantity_revision,
                    &gen_id,
                    completed_field_freshness(
                        current_source_step(snapshot),
                        current_source_step(snapshot),
                        carrier.quantity_revision,
                        0,
                        0,
                    ),
                    carrier.sample_count > 0,
                );
        }
    }
    }

    let mut catalog_revision = current_field_catalog_revision(snapshot);
    let mut saved_transport_quantities = BTreeSet::new();
    for quantity_id in STEADY_TRANSPORT_FIELDS {
        if quantities.iter().any(|q| q.quantity_id == quantity_id) {
            continue;
        }
        let Some(field) = resolve_transport_spatial_field(snapshot, quantity_id)? else {
            continue;
        };
        saved_transport_quantities.insert(quantity_id);
        remember_materialized_carrier(&mut materialized_carriers, &field);
        catalog_revision = catalog_revision.max(field.quantity_revision);
        push_field_descriptor(
            &mut quantities,
            quantity_id,
            quantity_unit(quantity_id),
            None,
            field.quantity_revision,
            &gen_id,
            completed_field_freshness(
                current_source_step(snapshot),
                current_source_step(snapshot),
                field.quantity_revision,
                snapshot
                    .live_state
                    .as_ref()
                    .map(|state| state.updated_at_unix_ms.min(u64::MAX as u128) as u64)
                    .unwrap_or(0),
                0,
            ),
            !field.values.is_empty(),
        );
    }

    let live_magnetization_is_selected = matches!(
        resolved_current_field_source(snapshot, "m", 3),
        Some(ResolvedCurrentFieldSource::LegacyLiveMagnetization { .. })
    );
    if live_magnetization_is_selected {
        let live_magnetization = resolve_current_spatial_field(snapshot, "m", 3)?
            .ok_or_else(|| ApiError::internal("selected live magnetization has no carrier"))?;
        remember_materialized_carrier(&mut materialized_carriers, &live_magnetization);
        quantities.retain(|quantity| quantity.quantity_id != "m");
        let freshness = freshness_from_selected_observation_frame(
            snapshot,
            "m",
            completed_field_freshness(
                current_source_step(snapshot),
                current_source_step(snapshot),
                0,
                snapshot
                    .live_state
                    .as_ref()
                    .map(|state| state.updated_at_unix_ms.min(u64::MAX as u128) as u64)
                    .unwrap_or(0),
                0,
            ),
        );
        push_field_descriptor(
            &mut quantities,
            "m",
            quantity_unit("m"),
            None,
            live_magnetization.quantity_revision,
            &gen_id,
            freshness,
            true,
        );
    }

    let status_quantities = snapshot
        .live_state
        .as_ref()
        .into_iter()
        .flat_map(|state| state.latest_step.field_materialization_states.iter())
        .map(|status| status.quantity.clone())
        .collect::<BTreeSet<_>>();
    for quantity_id in status_quantities {
        let Some(status) = materializer_status(snapshot, &quantity_id) else {
            continue;
        };
        if status.state == fullmag_runner::LiveFieldMaterializationState::Complete {
            continue;
        }
        if let Some(descriptor) = quantities
            .iter_mut()
            .find(|descriptor| descriptor.quantity_id == status.quantity)
        {
            match status.state {
                fullmag_runner::LiveFieldMaterializationState::Pending
                | fullmag_runner::LiveFieldMaterializationState::Superseded => {
                    descriptor.state = FieldMaterializationState::StaleComplete;
                    descriptor.materialization_reason_code =
                        Some("field_stale_complete".to_string());
                    descriptor.materialization_error = None;
                }
                fullmag_runner::LiveFieldMaterializationState::Error => {
                    descriptor.state = FieldMaterializationState::Error;
                    descriptor.materialization_reason_code =
                        Some("field_materialization_error".to_string());
                    descriptor.materialization_error = status.error.clone();
                }
                fullmag_runner::LiveFieldMaterializationState::Complete => {}
            }
        } else {
            let freshness = materializer_request_freshness(snapshot, status);
            push_field_descriptor(
                &mut quantities,
                &status.quantity,
                quantity_unit(&status.quantity),
                snapshot
                    .preview_cache
                    .get(&status.quantity)
                    .filter(|field| field.spatial_kind.starts_with("fem_"))
                    .map(|field| field.spatial_kind.as_str()),
                field_quantity_revision(snapshot, &status.quantity),
                &gen_id,
                freshness,
                false,
            );
        }
    }

    let selected_quantity = canonical_quantity_id(&snapshot.display_selection.selection.quantity);
    if !quantities
        .iter()
        .any(|quantity| quantity.quantity_id == selected_quantity.as_ref())
        && !is_fem_runtime(snapshot)
        && snapshot
            .live_state
            .as_ref()
            .is_some_and(|state| state.status == "running")
        && !(selected_quantity.as_ref() == "m" && invalid_live_magnetization_is_present(snapshot))
    {
        push_field_descriptor(
            &mut quantities,
            selected_quantity.as_ref(),
            quantity_unit(selected_quantity.as_ref()),
            None,
            field_quantity_revision(snapshot, selected_quantity.as_ref()),
            &gen_id,
            legacy_pending_field_freshness(snapshot),
            false,
        );
    }

    for descriptor in &mut quantities {
        let Some(spec) = quantity_spec(&descriptor.quantity_id) else {
            continue;
        };
        let live_spec = super::quantities::gpu_m1_live_preview_spec(snapshot, spec);
        let spec = live_spec.as_ref().unwrap_or(spec);
        if live_spec.is_some() && !saved_transport_quantities.contains(descriptor.quantity_id.as_str()) {
            descriptor.ui_exposed = spec.ui_exposed;
            descriptor.spatial = spec.supports_preview_3d;
            descriptor.location = spec.location.as_str().to_owned();
        }
        let materialization = match descriptor.state {
            FieldMaterializationState::Complete | FieldMaterializationState::StaleComplete => {
                QuantityMaterializationCapability::Materialized
            }
            FieldMaterializationState::Pending => QuantityMaterializationCapability::Pending,
            FieldMaterializationState::Unmaterialized => {
                QuantityMaterializationCapability::Unmaterialized
            }
            FieldMaterializationState::Unsupported | FieldMaterializationState::Error => {
                QuantityMaterializationCapability::Unavailable
            }
        };
        let scope = if descriptor.location == "airbox_only" {
            "airbox"
        } else {
            spec.domain.as_str()
        };
        let carriers = if descriptor.available
            && matches!(
                descriptor.state,
                FieldMaterializationState::Complete | FieldMaterializationState::StaleComplete
            ) {
            materialized_carriers
                .get(&descriptor.quantity_id)
                .map(|(scope_kind, scope_id, carrier_id, carrier_fingerprint)| {
                    current_field_carriers(
                        spec,
                        scope_kind,
                        scope_id.as_deref(),
                        carrier_id,
                        Some(carrier_fingerprint),
                        None,
                    )
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let resolved = if descriptor.available && saved_transport_quantities.contains(descriptor.quantity_id.as_str()) {
            descriptor.ui_exposed = true;
            descriptor.spatial = true;
            super::quantities::saved_transport_capability(snapshot, spec, carriers, scope)
        } else {
            resolved_quantity_capability_for_snapshot(snapshot, spec, materialization, carriers, scope)
        };
        apply_field_descriptor_capability(descriptor, resolved);
    }

    Ok(Json(FieldCatalog {
        revision: catalog_revision,
        domain_generation_id: gen_id,
        quantities,
    }))
}

#[derive(Debug, Clone, Default, Deserialize, utoipa::IntoParams)]
pub struct TargetFieldAvailabilityQuery {
    /// Exact runtime stage that owns the immutable inspection.
    pub stage_id: Option<String>,
    /// Exact immutable carrier selected from field metadata.
    pub carrier_id: Option<String>,
    /// Optional inspection view: full or explicit J_charge cell_centers.
    pub view: Option<String>,
    /// Canonical nonzero decimal u64 precondition for the immutable carrier.
    pub expected_carrier_revision: Option<String>,
    /// Stable canonical frontend target identity. Airbox always uses `airbox`.
    pub target_id: Option<String>,
    /// Field carrier scope. Defaults to the complete domain carrier.
    pub scope_kind: Option<String>,
    /// Scope identity for object, region, part, and native layer carriers. For
    /// `airbox`, omit it or use `airbox` for the aggregate Airbox carrier scope.
    pub scope_id: Option<String>,
    /// Optional owner used to disambiguate duplicate FDM region identifiers.
    pub owner_object_id: Option<String>,
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/fields/{quantity_id}/availability",
    params(
        ("quantity_id" = String, Path, description = "Quantity identifier"),
        TargetFieldAvailabilityQuery,
    ),
    responses(
        (status = 200, description = "Target-scoped field availability", body = FieldAvailabilityResource),
        (status = 400, description = "Invalid target or scope"),
        (status = 409, description = "Ambiguous owner, immutable carrier mismatch, or changed observation"),
        (status = 404, description = "No active workspace or unknown quantity"),
    ),
    tag = "data"
)]
pub async fn get_field_availability(
    State(state): State<Arc<AppState>>,
    AxumPath(quantity_id): AxumPath<String>,
    Query(query): Query<TargetFieldAvailabilityQuery>,
) -> Result<Json<FieldAvailabilityResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    if let Some(field)=super::inspection_field_provider::resolve(&state,canonical_quantity_id(&quantity_id).as_ref(),
        query.stage_id.as_deref(),query.carrier_id.as_deref(),query.view.as_deref()).await? {
        let locator=super::inspection_field_provider::validate_scope(&field,query.scope_kind.as_deref(),query.scope_id.as_deref(),query.expected_carrier_revision.as_deref(),query.owner_object_id.as_deref())?;
        let target_id=locator.carrier_scope_id.clone().unwrap_or_else(||"full_domain".into());
        if query.target_id.as_deref().is_some_and(|id| id!=target_id && id!="full") {
            return Err(ApiError::bad_request("historical field target differs from its owned carrier"));
        }
        super::inspection_field_provider::revalidate_owner(&state,&field).await?;
        crate::validate_current_live_request_context(&state,&request_context).await?;
        let current=state.current_live_state.read().await;
        let snapshot=current.as_ref().ok_or_else(||ApiError::conflict("inspection disappeared"))?;
        crate::ensure_current_live_request_context(snapshot,&request_context,
            state.current_live_session_epoch.load(std::sync::atomic::Ordering::Acquire))?;
        super::inspection_field_provider::ensure_observation(snapshot,&field)?;
        return Ok(Json(FieldAvailabilityResource {quantity_id:field.quantity_id.clone(),
            target_id:query.target_id.clone().unwrap_or(target_id),
            scope_kind:query.scope_kind.clone().unwrap_or_else(||"full".into()),scope_id:query.scope_id.clone(),
            supported:true,materialized:true,pending:false,state:TargetFieldAvailabilityState::Stale,
            carrier_id:Some(locator.carrier_id),generation:locator.carrier_digest,revision:Some(field.quantity_revision),
            reason_code:Some("historical_inspection_read_only".into())}));
    }
    if query.stage_id.is_some() || query.carrier_id.is_some() || query.expected_carrier_revision.is_some() {
        return Err(ApiError::not_found("requested artifact carrier is not published"));
    }
    let guard = state.current_live_state.read().await;
    let snapshot = guard
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    crate::ensure_current_live_request_context(
        snapshot,
        &request_context,
        state
            .current_live_session_epoch
            .load(std::sync::atomic::Ordering::Acquire),
    )?;
    Ok(Json(resolve_target_field_availability(
        snapshot,
        &quantity_id,
        &query,
    )?))
}

/// Resolve target availability from the same field/scope carriers used by
/// the vector endpoint. This is intentionally a read-only proof: it never
/// marks a renderer buffer as adopted.
pub(crate) fn resolve_target_field_availability(
    snapshot: &SessionStateResponse,
    requested_quantity_id: &str,
    query: &TargetFieldAvailabilityQuery,
) -> Result<FieldAvailabilityResource, ApiError> {
    let quantity_id = canonical_quantity_id(requested_quantity_id).into_owned();
    let spec = quantity_spec(&quantity_id)
        .ok_or_else(|| ApiError::not_found(format!("unknown spatial quantity '{quantity_id}'")))?;
    let live_spec = super::quantities::gpu_m1_live_preview_spec(snapshot, spec);
    let spec = live_spec.as_ref().unwrap_or(spec);
    let scope_kind = normalized_availability_scope_kind(query.scope_kind.as_deref());
    validate_availability_scope_kind(&scope_kind)?;
    let scope_id = normalized_optional_query_value(query.scope_id.as_deref());
    let target_id = query
        .target_id
        .as_deref()
        .and_then(|value| normalized_optional_query_value(Some(value)))
        .unwrap_or_else(|| {
            default_availability_target_id(snapshot, &scope_kind, scope_id.as_deref())
        });
    let target_id = if target_id == "fdm-universe-outside-support" {
        "airbox".to_string()
    } else {
        target_id
    };
    let generation = domain_generation_id(snapshot);
    let revision = nonzero_revision(field_quantity_revision(snapshot, &quantity_id));

    let mut result = availability_resource(
        &quantity_id,
        &target_id,
        &scope_kind,
        scope_id.clone(),
        false,
        false,
        false,
        TargetFieldAvailabilityState::Unavailable,
        None,
        generation.clone(),
        revision,
        Some("quantity_not_supported"),
    );

    let transport_field = resolve_transport_spatial_field(snapshot, &quantity_id);
    let (mut supported, support_reason) = if matches!(&transport_field, Ok(Some(_))) {
        (true, None)
    } else {
        target_quantity_support(snapshot, &scope_kind, spec, is_fdm_multilayer_snapshot(snapshot))
    };
    if !supported {
        result.reason_code = support_reason.map(str::to_string);
        return Ok(result);
    }

    let materializer = materializer_status(snapshot, &quantity_id);
    let mut materializer_reason = None;
    let mut materializer_pending = false;
    let mut materializer_stale = false;
    let mut materializer_error = false;
    match materializer.map(|status| status.state) {
        Some(fullmag_runner::LiveFieldMaterializationState::Pending) => {
            materializer_pending = true;
            materializer_reason = Some("field_materialization_pending");
        }
        Some(fullmag_runner::LiveFieldMaterializationState::Superseded) => {
            materializer_stale = true;
            materializer_reason = Some("field_stale_complete");
        }
        Some(fullmag_runner::LiveFieldMaterializationState::Error) => {
            materializer_error = true;
            materializer_reason = Some("field_materialization_error");
        }
        Some(fullmag_runner::LiveFieldMaterializationState::Complete) | None => {}
    }

    if materializer_error {
        result.supported = supported;
        result.state = TargetFieldAvailabilityState::Unavailable;
        result.reason_code = materializer_reason.map(str::to_string);
        return Ok(result);
    }

    // The multilayer Airbox is an independent immutable carrier. Do not
    // advertise the common-grid field as a substitute for it.
    if is_fdm_multilayer_snapshot(snapshot) && scope_kind == "airbox" {
        let selected_carrier = load_fdm_multilayer_airbox_carrier_for_quantity(snapshot, &quantity_id)
            .and_then(|carrier| match carrier {
                Some(carrier) => Ok(Some(carrier)),
                None => load_fdm_multilayer_airbox_carrier(snapshot),
            });
        match selected_carrier {
            Ok(Some(carrier)) => {
                let carrier_id = Some(format!("sha256:{}", carrier.carrier_fingerprint));
                let carrier_generation = carrier.field_generation.clone();
                let carrier_revision = Some(carrier.quantity_revision);
                if let Some(reason) = carrier.unavailable_quantities.get(&quantity_id) {
                    result.supported = supported;
                    result.generation = carrier_generation;
                    result.revision = carrier_revision;
                    result.reason_code = Some(reason.clone());
                    return Ok(result);
                }
                if !carrier.published_quantities.contains(&quantity_id) {
                    result.supported = supported;
                    result.generation = carrier_generation;
                    result.revision = carrier_revision;
                    result.reason_code = Some("target_carrier_quantity_unpublished".into());
                    return Ok(result);
                }
                let materialized = carrier.sample_count > 0 && carrier.quantity_id == quantity_id;
                result = availability_resource(
                    &quantity_id,
                    &target_id,
                    &scope_kind,
                    Some("airbox".to_string()),
                    supported,
                    materialized,
                    materializer_pending,
                    if materializer_pending || materializer_stale {
                        if materialized {
                            TargetFieldAvailabilityState::Stale
                        } else {
                            TargetFieldAvailabilityState::Materializing
                        }
                    } else if materialized {
                        TargetFieldAvailabilityState::Ready
                    } else {
                        TargetFieldAvailabilityState::Supported
                    },
                    materialized.then_some(carrier_id).flatten(),
                    carrier_generation,
                    carrier_revision,
                    materializer_reason,
                );
                return Ok(result);
            }
            Ok(None) => {
                result.supported = supported;
                result.pending = materializer_pending;
                result.state = if materializer_pending {
                    TargetFieldAvailabilityState::Materializing
                } else {
                    TargetFieldAvailabilityState::Supported
                };
                result.reason_code = Some(
                    materializer_reason
                        .unwrap_or("target_carrier_missing")
                        .to_string(),
                );
                return Ok(result);
            }
            Err(_) => {
                result.supported = supported;
                result.pending = false;
                result.reason_code = Some("target_carrier_invalid".into());
                return Ok(result);
            }
        }
    }

    let source =
        transport_field.and_then(
            |transport| match transport {
                Some(field) => Ok(Some(field)),
                None => {
                    resolve_current_spatial_field_metadata(snapshot, &quantity_id, usize::from(spec.n_comp))
                }
            },
        );
    let field = match source {
        Ok(field) => field,
        Err(_) => {
            result.supported = supported;
            result.reason_code = Some("target_carrier_invalid".to_string());
            return Ok(result);
        }
    };

    let Some(field) = field else {
        result.supported = supported;
        result.pending = materializer_pending;
        result.state = if materializer_pending {
            TargetFieldAvailabilityState::Materializing
        } else {
            TargetFieldAvailabilityState::Supported
        };
        result.reason_code = Some(
            materializer_reason
                .unwrap_or("target_carrier_missing")
                .to_string(),
        );
        return Ok(result);
    };

    let value_count = match resolved_current_field_source(snapshot, &quantity_id, usize::from(spec.n_comp)) {
        Some(ResolvedCurrentFieldSource::Latest(value)) => json_field_value_count(value),
        Some(ResolvedCurrentFieldSource::Preview(field)) => field.vector_field_values.len(),
        Some(ResolvedCurrentFieldSource::LegacyLiveMagnetization { values, .. }) => values.len(),
        None => field.values.len(),
    };
    let raw_point_count = value_count / usize::from(spec.n_comp).max(1);
    let scope = if scope_kind == "full" {
        None
    } else {
        let field_query = FieldVectorQuery {
            carrier_id: None,
            component: None,
            scope_kind: Some(scope_kind.clone()),
            scope_id: scope_id.clone(),
            owner_object_id: query.owner_object_id.clone(),
            geometry_scope: None,
            max_samples: None,
            snapshot_id: None,
            stage_id: None,
            view: None,
            phase_rad: None,
            expected_generation_id: None,
            expected_artifact_generation_id: None,
            expected_carrier_revision: None,
        };
        match resolve_field_scope(
            &field_query,
            snapshot,
            None,
            raw_point_count,
            &quantity_id,
            Some(&field),
        ) {
            Ok(scope) => scope,
            Err(_) => {
                result.supported = supported;
                result.pending = materializer_pending;
                result.state = TargetFieldAvailabilityState::Unavailable;
                result.reason_code = Some("target_scope_unavailable".to_string());
                return Ok(result);
            }
        }
    };
    let materialized = scope
        .as_ref()
        .map(|scope| !scope.value_indices.is_empty() || !scope.node_indices.is_empty())
        .unwrap_or(raw_point_count > 0);
    let carrier_id = materialized.then(|| target_carrier_id(&field, scope.as_ref(), &generation));
    let field_generation = field
        .field_generation
        .clone()
        .unwrap_or_else(|| generation.clone());
    let field_revision = nonzero_revision(field.quantity_revision).or(revision);
    let state = if materializer_pending || materializer_stale {
        if materialized {
            TargetFieldAvailabilityState::Stale
        } else {
            TargetFieldAvailabilityState::Materializing
        }
    } else if materialized {
        TargetFieldAvailabilityState::Ready
    } else {
        TargetFieldAvailabilityState::Supported
    };
    supported = true;
    Ok(availability_resource(
        &quantity_id,
        &target_id,
        &scope_kind,
        scope
            .as_ref()
            .and_then(|scope| scope.id.clone())
            .or(scope_id),
        supported,
        materialized,
        materializer_pending,
        state,
        carrier_id,
        field_generation,
        field_revision,
        materializer_reason,
    ))
}

fn normalized_availability_scope_kind(value: Option<&str>) -> String {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("full")
        .to_ascii_lowercase()
}

fn normalized_optional_query_value(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn validate_availability_scope_kind(scope_kind: &str) -> Result<(), ApiError> {
    if matches!(
        scope_kind,
        "full" | "object" | "region" | "part" | "layer" | "airbox"
    ) {
        Ok(())
    } else {
        Err(ApiError::bad_request(format!(
            "unsupported target field availability scope_kind '{scope_kind}'"
        )))
    }
}

fn default_availability_target_id(
    snapshot: &SessionStateResponse,
    scope_kind: &str,
    scope_id: Option<&str>,
) -> String {
    if let Some(scope_id) = scope_id {
        return scope_id.to_string();
    }
    if scope_kind == "airbox" {
        return "airbox".to_string();
    }
    if is_fdm_snapshot(snapshot) {
        if is_fdm_multilayer_snapshot(snapshot) {
            "fdm-multilayer-domain".to_string()
        } else {
            "fdm-domain".to_string()
        }
    } else {
        "fem-domain".to_string()
    }
}

fn target_quantity_support(
    snapshot: &SessionStateResponse,
    scope_kind: &str,
    spec: &fullmag_quantities::QuantitySpec,
    is_multilayer: bool,
) -> (bool, Option<&'static str>) {
    if !spec.ui_exposed || !spec.supports_preview_3d {
        return (false, Some("quantity_not_spatial"));
    }
    if capability_supports_quantity(snapshot, spec.id.as_str()) == Some(false) {
        return (false, Some("quantity_not_supported"));
    }
    match spec.domain {
        fullmag_quantities::QuantityDomain::MechanicalDomain
        | fullmag_quantities::QuantityDomain::MagneticOnly => {
            if scope_kind == "airbox" {
                return (false, Some("quantity_domain_mismatch"));
            }
        }
        fullmag_quantities::QuantityDomain::FullDomain => {}
    }
    if scope_kind != "airbox" && quantity_spatial_domain(spec.id.as_str()) == "airbox_only" {
        return (false, Some("quantity_domain_mismatch"));
    }
    if is_multilayer && scope_kind == "region" {
        return (false, Some("multilayer_region_scope_unavailable"));
    }
    if !is_multilayer && scope_kind == "layer" {
        return (false, Some("native_layer_scope_unavailable"));
    }
    if !is_fdm_snapshot(snapshot) && scope_kind == "layer" {
        return (false, Some("fem_layer_scope_unavailable"));
    }
    (true, None)
}

fn nonzero_revision(revision: u64) -> Option<u64> {
    (revision > 0).then_some(revision)
}

fn availability_resource(
    quantity_id: &str,
    target_id: &str,
    scope_kind: &str,
    scope_id: Option<String>,
    supported: bool,
    materialized: bool,
    pending: bool,
    state: TargetFieldAvailabilityState,
    carrier_id: Option<String>,
    generation: String,
    revision: Option<u64>,
    reason_code: Option<impl Into<String>>,
) -> FieldAvailabilityResource {
    FieldAvailabilityResource {
        quantity_id: quantity_id.to_string(),
        target_id: target_id.to_string(),
        scope_kind: scope_kind.to_string(),
        scope_id,
        supported,
        materialized,
        pending,
        state,
        carrier_id,
        generation,
        revision,
        reason_code: reason_code.map(Into::into),
    }
}

fn target_carrier_id(
    field: &ResolvedSpatialField<'_>,
    scope: Option<&ResolvedFieldScope>,
    generation: &str,
) -> String {
    let scope_token = scope
        .map(|scope| scope.cache_token())
        .unwrap_or_else(|| "full".to_string());
    match &field.carrier {
        SpatialFieldCarrier::ArtifactSamples(carrier) => format!("artifact:{}:{}", carrier.carrier_digest, carrier.indexing.as_str()),
        SpatialFieldCarrier::FdmCells {
            grid_fingerprint, ..
        } => format!(
            "fdm:{}:{scope_token}",
            grid_fingerprint.as_deref().unwrap_or(generation)
        ),
        SpatialFieldCarrier::FdmNativeLayerCells {
            carrier_fingerprint,
            ..
        }
        | SpatialFieldCarrier::FdmAirboxCells {
            carrier_fingerprint,
            ..
        } => format!("sha256:{carrier_fingerprint}"),
        SpatialFieldCarrier::FemNodes {
            topology_fingerprint,
            ..
        }
        | SpatialFieldCarrier::FemElements {
            topology_fingerprint,
            ..
        } => format!("fem:{topology_fingerprint}:{scope_token}"),
        SpatialFieldCarrier::ArtifactLinear {
            artifact_identity, ..
        } => format!("artifact:{artifact_identity}:{scope_token}"),
    }
}

// ── Meta ─────────────────────────────────────────────────────────────────────

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/fields/{quantity_id}/meta",
    params(
        ("quantity_id" = String, Path, description = "Quantity identifier"),
        FieldMetaQuery,
    ),
    responses(
        (status = 200, description = "Field metadata", body = FieldMeta),
        (status = 400, description = "Invalid snapshot or component parameter"),
        (status = 409, description = "Snapshot does not match the current domain"),
        (status = 404, description = "Field not found"),
    ),
    tag = "data"
)]
pub async fn get_field_meta(
    State(state): State<Arc<AppState>>,
    AxumPath(quantity_id): AxumPath<String>,
    Query(query): Query<FieldMetaQuery>,
) -> Result<Json<FieldMeta>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let quantity_id = canonical_quantity_id(&quantity_id);
    let quantity_id = quantity_id.as_ref();
    crate::live_field_demand::note_live_field_request(&state, quantity_id);
    if let Some(field)=super::inspection_field_provider::resolve(&state,quantity_id,query.stage_id.as_deref(),
        query.carrier_id.as_deref(),query.view.as_deref()).await? {
        let locator=super::inspection_field_provider::validate_scope(&field,query.scope_kind.as_deref(),query.scope_id.as_deref(),
            query.expected_carrier_revision.as_deref(),query.owner_object_id.as_deref())?;
        if query.snapshot_id.is_some() {return Err(ApiError::bad_request("inspection carrier is not a magnetic history snapshot"));}
        let component=parse_field_component(quantity_id,query.component.as_deref(),field.component_count)?;
        let stats=projected_field_stats(&field.values,field.component_count,&component)?;
        super::inspection_field_provider::revalidate_owner(&state,&field).await?;
        let current=state.current_live_state.read().await;
        let snapshot=current.as_ref().ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        crate::ensure_current_live_request_context(snapshot,&request_context,state.current_live_session_epoch.load(std::sync::atomic::Ordering::Acquire))?;
        super::inspection_field_provider::ensure_observation(snapshot,&field)?;
        let observation_frame=artifact_observation_frame(&field,&locator);
        let mut publication=crate::schemas::common::FieldPublicationBundle::for_response(observation_frame.clone(),
            snapshot.field_samples_revision,snapshot.scalar_revision,current_field_catalog_revision(snapshot),field.mesh_or_grid_revision,
            locator.carrier_digest.clone(),quantity_id,component_label(&component),&locator.carrier_scope_kind,locator.carrier_scope_id.clone(),
            locator.carrier_id.clone(),locator.carrier_digest.clone());
        publication.field.artifact_field_locator=Some(locator.clone());
        let spec=quantity_spec(quantity_id).ok_or_else(|| ApiError::not_found("unknown field"))?;
        return Ok(Json(FieldMeta {
            artifact_field_locator:Some(locator.clone()),observation_frame,publication_bundle:Some(publication),
            quantity_id:quantity_id.into(),label:spec.label.into(),kind:spec.shape.as_api_kind().into(),components:spec.n_comp,
            location:locator.indexing.as_str().into(),unit:spec.unit.into(),field_revision:field.quantity_revision,
            domain_generation_id:locator.carrier_digest,stats,source_step:0,source_time_seconds:None,
            source_revision:field.quantity_revision,materialized_at_unix_ms:0,stale_by_steps:0,materialization_wall_time_ns:0,
            state:FieldMaterializationState::StaleComplete,materialization_reason_code:Some("historical_inspection_read_only".into()),
            materialization_error:None,resolved_capability:Some(super::inspection_field_provider::capability(&field)?.into()),
        }));
    }
    if query.carrier_id.is_some() {return Err(ApiError::not_found("requested artifact carrier is not published"));}
    let workspace_selection = if query.scope_kind.as_deref() == Some("selection") {
        Some(state.current_workspace_selection.read().await.clone())
    } else {
        None
    };
    let guard = state.current_live_state.read().await;
    let snapshot = guard
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    crate::ensure_current_live_request_context(
        snapshot,
        &request_context,
        state
            .current_live_session_epoch
            .load(std::sync::atomic::Ordering::Acquire),
    )?;

    let spec = quantity_spec(quantity_id);
    let requested_capability_scope = query
        .scope_kind
        .as_deref()
        .unwrap_or_else(|| spec.map(|spec| spec.domain.as_str()).unwrap_or("full"));
    let n_comp = spec.map(|s| s.n_comp).unwrap_or(3);
    let label = spec
        .map(|s| s.label.to_string())
        .unwrap_or_else(|| quantity_id.to_string());
    let kind = spec
        .map(|s| s.shape.as_api_kind().to_string())
        .unwrap_or_else(|| "vector_field".into());
    let unit = quantity_unit(quantity_id).to_string();
    if let Some(spec) = spec {
        match spec.domain {
            fullmag_quantities::QuantityDomain::MechanicalDomain
            | fullmag_quantities::QuantityDomain::MagneticOnly => {
                if query.scope_kind.as_deref() == Some("airbox") {
                    return Err(ApiError::unprocessable(format!(
                        "unsupported_scope: field '{quantity_id}' is not available on airbox scope"
                    )));
                }
            }
            fullmag_quantities::QuantityDomain::FullDomain => {}
        }
    }
    let live_location = spec
        .and_then(|spec| super::quantities::gpu_m1_live_preview_spec(snapshot, spec))
        .map(|spec| spec.location.as_str());
    let location = live_location.or_else(|| current_fem_damping_uses_nodes(snapshot, quantity_id).then_some("node"))
        .or_else(|| current_fem_nodal_projection_kind(snapshot, quantity_id)).map(str::to_string).or_else(|| snapshot
        .preview_cache
        .get(quantity_id)
        .filter(|field| preview_field_source_is_qualified(snapshot, field))
        .filter(|field| field.spatial_kind.starts_with("fem_"))
        .map(|field| field.spatial_kind.clone()))
        .unwrap_or_else(|| quantity_spatial_domain(quantity_id).to_string());
    let component =
        parse_field_component(quantity_id, query.component.as_deref(), n_comp as usize)?;
    let airbox_carrier = requested_fdm_multilayer_airbox_carrier(
        snapshot,
        &FieldVectorQuery {
            carrier_id: None,
            component: query.component.clone(),
            scope_kind: query.scope_kind.clone(),
            scope_id: query.scope_id.clone(),
            owner_object_id: query.owner_object_id.clone(),
            geometry_scope: None,
            max_samples: None,
            snapshot_id: query.snapshot_id.clone(),
            stage_id: query.stage_id.clone(),
            view: None,
            phase_rad: None,
            expected_generation_id: None,
            expected_artifact_generation_id: None,
            expected_carrier_revision: None,
        },
        quantity_id,
    )?;
    let airbox_field = airbox_carrier
        .as_ref()
        .map(|carrier| {
            resolved_fdm_multilayer_airbox_field(snapshot, quantity_id, n_comp as usize, carrier)
        })
        .transpose()?;
    let transport_field = resolve_transport_spatial_field(snapshot, quantity_id)?;

    let gen_id = domain_generation_id(snapshot);
    let requested_snapshot_id = query
        .snapshot_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty());

    let transport_field_values = || {
        transport_field.as_ref().map(|field| {
            let grid = field.source_grid.unwrap_or([
                (field.values.len() / field.component_count) as u32,
                1,
                1,
            ]);
            (
                field.values.clone(),
                grid,
                completed_field_freshness(
                    current_source_step(snapshot),
                    current_source_step(snapshot),
                    field.quantity_revision,
                    0,
                    0,
                ),
                Some(field.clone()),
            )
        })
    };
    let raw_values_opt: Option<(
        Vec<f64>,
        [u32; 3],
        FieldFreshness,
        Option<ResolvedSpatialField<'_>>,
    )> = if let Some(field) = airbox_field.as_ref() {
        let SpatialFieldCarrier::FdmAirboxCells { cells, .. } = &field.carrier else {
            return Err(ApiError::internal(
                "resolved multilayer Airbox field has a non-Airbox carrier",
            ));
        };
        Some((
            field.values.clone(),
            *cells,
            completed_field_freshness(
                current_source_step(snapshot),
                current_source_step(snapshot),
                field.quantity_revision,
                0,
                0,
            ),
            Some(field.clone()),
        ))
    } else if let Some(snapshot_id) = requested_snapshot_id {
        if quantity_id != "m" {
            return Err(ApiError::bad_request(format!(
                "persisted hysteresis snapshot '{snapshot_id}' is only available for magnetization"
            )));
        }
        validate_hysteresis_snapshot_stage_scope(&state, query.stage_id.as_deref(), snapshot_id)
            .await?;
        crate::ensure_current_live_request_context(
            snapshot,
            &request_context,
            state
                .current_live_session_epoch
                .load(std::sync::atomic::Ordering::Acquire),
        )?;
        let (values, grid) = persisted_hysteresis_magnetization_values(snapshot, snapshot_id)?;
        let revision = field_quantity_revision(snapshot, quantity_id);
        let resolved = resolve_spatial_field_from_values(
            snapshot,
            quantity_id,
            n_comp as usize,
            values.clone(),
            Some(grid),
            SpatialFieldSourceKind::Persisted,
            revision,
            Some(format!("hysteresis:{snapshot_id}")),
            snapshot_field_provenance(snapshot),
        )?;
        Some((
            values,
            grid,
            completed_field_freshness(
                current_source_step(snapshot),
                current_source_step(snapshot),
                revision,
                snapshot
                    .live_state
                    .as_ref()
                    .map(|state| state.updated_at_unix_ms.min(u64::MAX as u128) as u64)
                    .unwrap_or(0),
                0,
            ),
            Some(resolved),
        ))
    } else {
        transport_field_values().or_else(|| {
            resolved_current_field_values(snapshot, quantity_id, n_comp as usize).map(
                |(field, grid, freshness)| (field.values.clone(), grid, freshness, Some(field)),
            )
        })
    };

    let materializer_status = materializer_status(snapshot, quantity_id)
        .filter(|status| status.state != fullmag_runner::LiveFieldMaterializationState::Complete);
    let Some((raw_values, grid, freshness, resolved_field)) = raw_values_opt else {
        if invalid_current_field_source_is_present(snapshot, quantity_id, n_comp as usize) {
            return Err(ApiError::not_found(format!(
                "field '{}' has no valid current value source",
                quantity_id
            )));
        }
        if let Some(status) = materializer_status {
            let freshness = materializer_request_freshness(snapshot, status);
            return Ok(Json(FieldMeta {
                artifact_field_locator: None,
                observation_frame: field_observation_frame_ref(
                    snapshot,
                    quantity_id,
                    &gen_id,
                    freshness.source_step,
                    freshness.source_time_seconds,
                ),
                publication_bundle: None,
                quantity_id: quantity_id.to_string(),
                label,
                kind,
                components: n_comp,
                location,
                unit,
                field_revision: field_quantity_revision(snapshot, quantity_id),
                domain_generation_id: gen_id.clone(),
                stats: None,
                source_step: freshness.source_step,
                source_time_seconds: freshness.source_time_seconds,
                source_revision: freshness.source_revision,
                materialized_at_unix_ms: freshness.materialized_at_unix_ms,
                stale_by_steps: freshness.stale_by_steps,
                materialization_wall_time_ns: freshness.materialization_wall_time_ns,
                state: freshness.state,
                materialization_reason_code: freshness.materialization_reason_code,
                materialization_error: freshness.materialization_error,
                resolved_capability: field_meta_resolved_capability(
                    snapshot,
                    quantity_id,
                    freshness.state,
                    requested_capability_scope,
                    query.scope_id.as_deref(),
                    None,
                    None,
                ),
            }));
        }
        let selected_quantity =
            canonical_quantity_id(&snapshot.display_selection.selection.quantity);
        if requested_snapshot_id.is_none()
            && selected_quantity.as_ref() == quantity_id
            && !is_fem_runtime(snapshot)
            && snapshot
                .live_state
                .as_ref()
                .is_some_and(|state| state.status == "running")
            && !(quantity_id == "m" && invalid_live_magnetization_is_present(snapshot))
        {
            let freshness = legacy_pending_field_freshness(snapshot);
            return Ok(Json(FieldMeta {
                artifact_field_locator: None,
                observation_frame: field_observation_frame_ref(
                    snapshot,
                    quantity_id,
                    &gen_id,
                    freshness.source_step,
                    freshness.source_time_seconds,
                ),
                publication_bundle: None,
                quantity_id: quantity_id.to_string(),
                label,
                kind,
                components: n_comp,
                location,
                unit,
                field_revision: field_quantity_revision(snapshot, quantity_id),
                domain_generation_id: gen_id.clone(),
                stats: None,
                source_step: freshness.source_step,
                source_time_seconds: freshness.source_time_seconds,
                source_revision: freshness.source_revision,
                materialized_at_unix_ms: freshness.materialized_at_unix_ms,
                stale_by_steps: freshness.stale_by_steps,
                materialization_wall_time_ns: freshness.materialization_wall_time_ns,
                state: freshness.state,
                materialization_reason_code: freshness.materialization_reason_code,
                materialization_error: freshness.materialization_error,
                resolved_capability: field_meta_resolved_capability(
                    snapshot,
                    quantity_id,
                    freshness.state,
                    requested_capability_scope,
                    query.scope_id.as_deref(),
                    None,
                    None,
                ),
            }));
        }
        if let Some(supported) = capability_supports_quantity(snapshot, quantity_id) {
            let (state, reason_code) = if supported {
                (
                    FieldMaterializationState::Unmaterialized,
                    Some("field_unmaterialized".to_string()),
                )
            } else {
                (
                    FieldMaterializationState::Unsupported,
                    Some("quantity_unsupported".to_string()),
                )
            };
            return Ok(Json(FieldMeta {
                artifact_field_locator: None,
                observation_frame: field_observation_frame_ref(
                    snapshot,
                    quantity_id,
                    &gen_id,
                    current_source_step(snapshot),
                    None,
                ),
                publication_bundle: None,
                quantity_id: quantity_id.to_string(),
                label,
                kind,
                components: n_comp,
                location,
                unit,
                field_revision: field_quantity_revision(snapshot, quantity_id),
                domain_generation_id: gen_id.clone(),
                stats: None,
                source_step: current_source_step(snapshot),
                source_time_seconds: None,
                source_revision: snapshot.display_selection.revision,
                materialized_at_unix_ms: 0,
                stale_by_steps: 0,
                materialization_wall_time_ns: 0,
                state,
                materialization_reason_code: reason_code,
                materialization_error: None,
                resolved_capability: field_meta_resolved_capability(
                    snapshot,
                    quantity_id,
                    state,
                    requested_capability_scope,
                    query.scope_id.as_deref(),
                    None,
                    None,
                ),
            }));
        }
        return Err(ApiError::not_found(format!(
            "field '{}' not available in memory",
            quantity_id
        )));
    };
    let freshness = materializer_status
        .map(|status| {
            completed_payload_freshness_with_materializer_status(freshness.clone(), status)
        })
        .unwrap_or(freshness);
    let raw_point_count = if n_comp > 0 {
        raw_values.len() / n_comp as usize
    } else {
        raw_values.len()
    };
    let scope_query = FieldVectorQuery {
        carrier_id: None,
        component: query.component.clone(),
        scope_kind: query.scope_kind.clone(),
        scope_id: query.scope_id.clone(),
        owner_object_id: query.owner_object_id.clone(),
        geometry_scope: None,
        max_samples: None,
        snapshot_id: query.snapshot_id.clone(),
        stage_id: query.stage_id.clone(),
        view: None,
        phase_rad: None,
        expected_generation_id: None,
        expected_artifact_generation_id: None,
        expected_carrier_revision: None,
    };
    let resolved_scope = resolve_field_scope(
        &scope_query,
        snapshot,
        workspace_selection.as_ref(),
        raw_point_count,
        quantity_id,
        resolved_field.as_ref(),
    )?;
    let raw_values = apply_field_scope(raw_values, grid, n_comp as usize, resolved_scope.as_ref());
    let observation_frame = field_observation_frame_ref(
        snapshot,
        quantity_id,
        &gen_id,
        freshness.source_step,
        freshness.source_time_seconds,
    );
    let scope_kind = resolved_scope
        .as_ref()
        .map(|scope| scope.kind.clone())
        .or_else(|| query.scope_kind.clone())
        .unwrap_or_else(|| "full".to_string());
    let scope_id = resolved_scope
        .as_ref()
        .and_then(|scope| scope.id.clone())
        .or_else(|| query.scope_id.clone());
    let component_name = component_label(&component);
    let publication_bundle = snapshot
        .field_publication_bundles
        .get(quantity_id)
        .filter(|bundle| {
            bundle.observation_frame == observation_frame
                && bundle.field.component == component_name
                && bundle.field.scope_kind == scope_kind
                && bundle.field.scope_id == scope_id
        })
        .cloned();
    let carrier_identity = airbox_field
        .as_ref()
        .or(resolved_field.as_ref())
        .and_then(|field| {
            let identity = full_field_publication_carrier_identity(field)?;
            Some((
                target_carrier_id(field, resolved_scope.as_ref(), &gen_id),
                identity.carrier_fingerprint,
            ))
        })
        .or_else(|| {
            let bundle = publication_bundle.as_ref()?;
            Some((bundle.field.carrier_id.clone(), bundle.field.carrier_fingerprint.clone()))
        });

    Ok(Json(FieldMeta {
        artifact_field_locator: None,
        observation_frame,
        publication_bundle,
        quantity_id: quantity_id.to_string(),
        label,
        kind,
        components: n_comp,
        location,
        unit,
        field_revision: airbox_field
            .as_ref()
            .or(resolved_field.as_ref())
            .map(|field| field.quantity_revision)
            .unwrap_or_else(|| field_quantity_revision(snapshot, quantity_id)),
        domain_generation_id: gen_id,
        stats: projected_field_stats(&raw_values, n_comp as usize, &component)?,
        source_step: freshness.source_step,
        source_time_seconds: freshness.source_time_seconds,
        source_revision: freshness.source_revision,
        materialized_at_unix_ms: freshness.materialized_at_unix_ms,
        stale_by_steps: freshness.stale_by_steps,
        materialization_wall_time_ns: freshness.materialization_wall_time_ns,
        state: freshness.state,
        materialization_reason_code: freshness.materialization_reason_code,
        materialization_error: freshness.materialization_error,
        resolved_capability: field_meta_resolved_capability(
            snapshot,
            quantity_id,
            freshness.state,
            &scope_kind,
            scope_id.as_deref(),
            carrier_identity
                .as_ref()
                .map(|(carrier_id, _)| carrier_id.as_str()),
            carrier_identity
                .as_ref()
                .map(|(_, fingerprint)| fingerprint.as_str()),
        ),
    }))
}

fn field_observation_frame_ref(
    snapshot: &SessionStateResponse,
    quantity_id: &str,
    domain_generation_id: &str,
    source_step: u64,
    source_time_seconds: Option<f64>,
) -> AcceptedObservationFrameRef {
    if quantity_id == "m" {
        if let Some(frame) = resolved_current_field_observation_frame(snapshot, "m", 3) {
            return frame;
        }
    }
    snapshot
        .latest_fields
        .get(quantity_id)
        .filter(|value| latest_field_source_is_qualified(snapshot, quantity_id, value))
        .and_then(|value| value.get("observation_frame"))
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_else(|| {
            AcceptedObservationFrameRef::for_snapshot(
                &snapshot.session.session_id,
                snapshot.session.started_at_unix_ms,
                domain_generation_id,
                snapshot.mesh_revision,
                source_step,
                source_time_seconds,
            )
        })
}

#[derive(Debug, Clone, Deserialize, utoipa::IntoParams)]
pub struct FieldMetaQuery {
    pub carrier_id: Option<String>,
    pub view: Option<String>,
    pub expected_carrier_revision: Option<String>,
    /// Optional component projection used for statistics (`x`, `y`, `z`, `magnitude`, `full`).
    pub component: Option<String>,
    /// Optional FEM or FDM scope used for statistics.
    pub scope_kind: Option<String>,
    /// Scope identifier for `object`, `layer`, `region`, and `part` scopes.
    pub scope_id: Option<String>,
    /// Optional canonical owner of a `region` scope.
    pub owner_object_id: Option<String>,
    /// Optional persisted analysis snapshot id, for example a saved
    /// hysteresis-point magnetization state.
    pub snapshot_id: Option<String>,
    /// Optional hysteresis stage id that owns `snapshot_id`.
    pub stage_id: Option<String>,
}

fn projected_field_stats(
    values: &[f64],
    n_comp: usize,
    component: &ComponentSelection,
) -> Result<Option<FieldStats>, ApiError> {
    let (_, projected) = project_values(values, n_comp, component)?;
    Ok(field_stats(&projected))
}

fn field_stats(values: &[f64]) -> Option<FieldStats> {
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    let mut sum = 0.0;
    let mut count = 0usize;
    for value in values.iter().copied().filter(|value| value.is_finite()) {
        min = min.min(value);
        max = max.max(value);
        sum += value;
        count += 1;
    }
    if count == 0 {
        return None;
    }
    Some(FieldStats {
        min,
        max,
        mean: sum / count as f64,
    })
}

fn push_field_descriptor(
    quantities: &mut Vec<FieldDescriptor>,
    quantity_id: &str,
    unit: &str,
    location: Option<&str>,
    field_revision: u64,
    domain_generation_id: &str,
    freshness: FieldFreshness,
    available: bool,
) {
    let spec = quantity_spec(quantity_id);
    let n_comp = spec.map(|s| s.n_comp).unwrap_or(3);
    quantities.push(FieldDescriptor {
        artifact_field_locator: None,
        quantity_id: quantity_id.to_string(),
        label: spec
            .map(|s| s.label.to_string())
            .unwrap_or_else(|| quantity_id.to_string()),
        ui_exposed: spec.is_some_and(|s| s.ui_exposed),
        spatial: spec.is_some_and(|s| s.supports_preview_3d),
        domain: spec
            .map(|s| s.domain.as_str().to_string())
            .unwrap_or_else(|| "magnetic_only".to_string()),
        kind: spec
            .map(|s| s.shape.as_api_kind().to_string())
            .unwrap_or_else(|| "vector_field".into()),
        components: n_comp,
        location: location
            .or_else(|| spec.map(|quantity| quantity.location.as_str()))
            .unwrap_or("node")
            .to_string(),
        unit: unit.to_string(),
        field_revision,
        domain_generation_id: domain_generation_id.to_string(),
        available,
        source_step: freshness.source_step,
        source_time_seconds: freshness.source_time_seconds,
        source_revision: freshness.source_revision,
        materialized_at_unix_ms: freshness.materialized_at_unix_ms,
        stale_by_steps: freshness.stale_by_steps,
        materialization_wall_time_ns: freshness.materialization_wall_time_ns,
        state: freshness.state,
        materialization_reason_code: freshness.materialization_reason_code,
        materialization_error: freshness.materialization_error,
        resolved_capability: None,
    });
}

fn remember_materialized_carrier(
    carriers: &mut BTreeMap<String, (String, Option<String>, String, String)>,
    field: &ResolvedSpatialField<'_>,
) {
    if field.values.is_empty() {
        return;
    }
    remember_materialized_carrier_metadata(carriers, field);
}

fn remember_materialized_carrier_metadata(
    carriers: &mut BTreeMap<String, (String, Option<String>, String, String)>,
    field: &ResolvedSpatialField<'_>,
) {
    let Some(identity) = full_field_publication_carrier_identity(field) else {
        return;
    };
    carriers.insert(
        field.quantity_id.clone(),
        (
            identity.scope_kind,
            identity.scope_id,
            identity.carrier_id,
            identity.carrier_fingerprint,
        ),
    );
}

fn apply_field_descriptor_capability(
    descriptor: &mut FieldDescriptor,
    resolved: fullmag_runner::ResolvedQuantityCapability,
) {
    // Payload presence alone must not contradict the canonical provider plane.
    descriptor.available &=
        resolved.provider == fullmag_runner::QuantityProviderCapability::Available;
    descriptor.resolved_capability = Some(resolved.into());
}

fn capability_supports_quantity(
    snapshot: &SessionStateResponse,
    quantity_id: &str,
) -> Option<bool> {
    let field_only = snapshot.metadata.as_ref()
        .and_then(|metadata| metadata.get("magnetic_state_present"))
        .and_then(serde_json::Value::as_bool) == Some(false);
    if snapshot.capabilities.is_none() && !field_only {
        return None;
    }
    let spec = quantity_spec(quantity_id)?;
    // A stored read provider needs its actual qualified payload and carrier.
    let stored_field = if snapshot.capabilities.is_none() {
        resolve_transport_spatial_field(snapshot, quantity_id)
            .and_then(|field| match field {
                Some(field) => Ok(Some(field)),
                None => resolve_current_spatial_field_metadata(snapshot, quantity_id, usize::from(spec.n_comp)),
            }).ok().flatten()
    } else {
        None
    };
    let carriers = stored_field.as_ref()
        .and_then(full_field_publication_carrier_identity)
        .map(|identity| current_field_carriers(spec, &identity.scope_kind,
            identity.scope_id.as_deref(), &identity.carrier_id,
            Some(&identity.carrier_fingerprint), None))
        .unwrap_or_default();
    let materialization = if carriers.is_empty() {
        QuantityMaterializationCapability::Unmaterialized
    } else {
        QuantityMaterializationCapability::Materialized
    };
    let resolved = resolved_quantity_capability_for_snapshot(
        snapshot, spec, materialization, carriers, spec.domain.as_str(),
    );
    Some(resolved.provider == fullmag_runner::QuantityProviderCapability::Available)
}

fn field_meta_resolved_capability(
    snapshot: &SessionStateResponse,
    quantity_id: &str,
    state: FieldMaterializationState,
    scope_kind: &str,
    scope_id: Option<&str>,
    carrier_id: Option<&str>,
    carrier_fingerprint: Option<&str>,
) -> Option<crate::schemas::quantities::ResolvedQuantityCapability> {
    let spec = quantity_spec(quantity_id)?;
    let live_spec = super::quantities::gpu_m1_live_preview_spec(snapshot, spec);
    let spec = live_spec.as_ref().unwrap_or(spec);
    let materialization = match state {
        FieldMaterializationState::Complete | FieldMaterializationState::StaleComplete => {
            QuantityMaterializationCapability::Materialized
        }
        FieldMaterializationState::Pending => QuantityMaterializationCapability::Pending,
        FieldMaterializationState::Unmaterialized => {
            QuantityMaterializationCapability::Unmaterialized
        }
        FieldMaterializationState::Unsupported | FieldMaterializationState::Error => {
            QuantityMaterializationCapability::Unavailable
        }
    };
    let carriers = if matches!(
        state,
        FieldMaterializationState::Complete | FieldMaterializationState::StaleComplete
    ) {
        carrier_id
            .zip(carrier_fingerprint)
            .map(|(carrier_id, carrier_fingerprint)| {
                current_field_carriers(
                    spec,
                    scope_kind,
                    scope_id,
                    carrier_id,
                    Some(carrier_fingerprint),
                    None,
                )
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    Some(
        resolved_quantity_capability_for_snapshot(
            snapshot,
            spec,
            materialization,
            carriers,
            scope_kind,
        )
        .into(),
    )
}

// ── Internal helpers ──────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct ResolvedFieldScope {
    domain: ResolvedFieldScopeDomain,
    kind: String,
    id: Option<String>,
    node_indices: Vec<usize>,
    value_indices: Vec<usize>,
    grid: Option<[u32; 3]>,
    carrier_hash: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResolvedFieldScopeDomain {
    Air,
    Conductive,
    Magnetic,
    NonMagneticSolid,
}

impl ResolvedFieldScope {
    fn cache_token(&self) -> String {
        match self.id.as_deref() {
            Some(id) => format!("{}:{id}", self.kind),
            None => self.kind.clone(),
        }
    }
}

fn resolve_field_geometry_scope(query: &FieldVectorQuery) -> Result<&str, ApiError> {
    let geometry_scope = query
        .geometry_scope
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("full");
    if geometry_scope != "full" && geometry_scope != "surface" {
        return Err(ApiError::bad_request(format!(
            "unsupported field geometry_scope '{geometry_scope}'"
        )));
    }
    let scope_kind = query
        .scope_kind
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if geometry_scope == "surface" && scope_kind != Some("airbox") {
        return Err(ApiError::bad_request(
            "field geometry_scope 'surface' currently requires scope_kind 'airbox'",
        ));
    }
    Ok(geometry_scope)
}

fn resolve_field_scope(
    query: &FieldVectorQuery,
    snapshot: &SessionStateResponse,
    workspace_selection: Option<&crate::schemas::workspace::WorkspaceSelectionResource>,
    raw_point_count: usize,
    quantity_id: &str,
    resolved_field: Option<&ResolvedSpatialField<'_>>,
) -> Result<Option<ResolvedFieldScope>, ApiError> {
    let quantity_domain = quantity_spec(quantity_id).map(|spec| spec.domain);
    let geometry_scope = resolve_field_geometry_scope(query)?;
    let Some(scope_kind) = query
        .scope_kind
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    else {
        return Ok(None);
    };
    if scope_kind == "full"
        || (scope_kind == "mechanical_domain"
            && quantity_domain == Some(fullmag_quantities::QuantityDomain::MechanicalDomain))
    {
        return Ok(None);
    }
    if scope_kind == "airbox"
        && matches!(
            quantity_domain,
            Some(
                fullmag_quantities::QuantityDomain::MechanicalDomain
                    | fullmag_quantities::QuantityDomain::MagneticOnly
            )
        )
    {
        return Err(ApiError::unprocessable(format!(
            "unsupported_scope: field '{quantity_id}' is not available on airbox scope"
        )));
    }
    if let Some(ResolvedSpatialField {
        carrier:
            SpatialFieldCarrier::FdmAirboxCells {
                cells,
                carrier_fingerprint,
                air_membership,
                ..
            },
        ..
    }) = resolved_field
    {
        if scope_kind != "airbox"
            || query
                .scope_id
                .as_deref()
                .is_some_and(|id| !id.is_empty() && id != "airbox")
        {
            return Err(ApiError::not_found(format!(
                "field '{quantity_id}' Airbox carrier does not provide scope '{scope_kind}'"
            )));
        }
        let indices = air_membership
            .iter()
            .enumerate()
            .filter_map(|(index, air)| {
                (*air && (geometry_scope == "full" || fdm_cell_is_domain_surface(index, *cells)))
                    .then_some(index)
            })
            .collect::<Vec<_>>();
        if indices.is_empty() {
            return Err(ApiError::not_found("FDM Airbox scope has no realized air cells"));
        }
        let grid = if indices.len() == raw_point_count {
            *cells
        } else {
            [u32::try_from(indices.len()).map_err(|_| {
                ApiError::conflict("Airbox scope cell count exceeds FMVP capacity")
            })?, 1, 1]
        };
        return Ok(Some(ResolvedFieldScope {
            domain: ResolvedFieldScopeDomain::Air,
            kind: "airbox".to_string(),
            id: Some("airbox".to_string()),
            node_indices: indices.clone(),
            value_indices: indices,
            grid: Some(grid),
            carrier_hash: Some(format!("sha256:{carrier_fingerprint}")),
        }));
    }
    if matches!(
        resolved_field.map(|field| &field.carrier),
        Some(SpatialFieldCarrier::ArtifactLinear { .. })
    ) {
        return Err(ApiError::bad_request(format!(
            "artifact field '{quantity_id}' does not provide geometric scope '{scope_kind}'"
        )));
    }
    if is_fdm_snapshot(snapshot) {
        if scope_kind == "object" {
            if let Some(scope) = resolve_fdm_conductor_field_scope(
                query, snapshot, quantity_id, raw_point_count,
            )? {
                return Ok(Some(scope));
            }
        }
        if let Some(ResolvedSpatialField {
            carrier:
                SpatialFieldCarrier::FdmCells {
                    cells,
                    membership: Some(membership),
                    grid_fingerprint,
                    ..
                },
            ..
        }) = resolved_field
        {
            return resolve_fdm_field_scope_from_carrier(
                query,
                *cells,
                membership,
                grid_fingerprint.as_deref(),
                scope_kind,
                geometry_scope,
                quantity_id,
            )
            .map(Some);
        }
        if let Some(ResolvedSpatialField {
            carrier:
                SpatialFieldCarrier::FdmCells {
                    multilayer_scope: Some(multilayer_scope),
                    ..
                },
            ..
        }) = resolved_field
        {
            if let Some(scope) = resolve_multilayer_native_layer_scope_from_carrier(
                query,
                multilayer_scope.artifact_layout,
                multilayer_scope.execution_plan,
                raw_point_count,
                scope_kind,
            )? {
                return Ok(Some(scope));
            }
        }
        let scope =
            resolve_fdm_field_scope(query, snapshot, raw_point_count, scope_kind, geometry_scope)?;
        if matches!(
            quantity_domain,
            Some(
                fullmag_quantities::QuantityDomain::MagneticOnly
                    | fullmag_quantities::QuantityDomain::MechanicalDomain
            )
        ) && scope.domain == ResolvedFieldScopeDomain::Air
        {
            return Err(ApiError::not_found(format!(
                "field '{quantity_id}' is not available on airbox grid scope"
            )));
        }
        return Ok(Some(scope));
    }
    let (mesh, mapping) = match resolved_field.map(|field| &field.carrier) {
        Some(SpatialFieldCarrier::FemNodes {
            topology, mapping, ..
        })
        | Some(SpatialFieldCarrier::FemElements {
            topology, mapping, ..
        }) => (*topology, Some(mapping)),
        _ => (
            snapshot.fem_mesh.as_deref().ok_or_else(|| {
                ApiError::bad_request(format!(
                    "field scope '{scope_kind}' requires FEM mesh topology"
                ))
            })?,
            None,
        ),
    };
    let scope = match scope_kind {
        "object" => {
            let object_id = required_scope_id(query, "object")?;
            resolve_object_scope(mesh, object_id)?
        }
        "part" => {
            let part_id = required_scope_id(query, "part")?;
            resolve_part_scope(mesh, part_id, "part")?
        }
        "airbox" => {
            resolve_airbox_scope(mesh, query.scope_id.as_deref(), geometry_scope == "surface")?
        }
        "selection" => {
            let selection = workspace_selection.ok_or_else(|| {
                ApiError::bad_request("field scope 'selection' requires workspace selection state")
            })?;
            resolve_selection_scope(mesh, selection)?
        }
        _ => {
            return Err(ApiError::bad_request(format!(
                "unsupported field scope_kind '{scope_kind}'"
            )));
        }
    };
    if matches!(
        quantity_domain,
        Some(
            fullmag_quantities::QuantityDomain::MagneticOnly
                | fullmag_quantities::QuantityDomain::MechanicalDomain
        )
    ) && scope.domain == ResolvedFieldScopeDomain::Air
    {
        return Err(ApiError::unprocessable(format!(
            "unsupported_scope: field '{quantity_id}' is not available on airbox mesh scope"
        )));
    }
    if matches!(
        quantity_domain,
        Some(fullmag_quantities::QuantityDomain::MagneticOnly)
    ) && scope.domain == ResolvedFieldScopeDomain::NonMagneticSolid
    {
        return Err(ApiError::unprocessable(format!(
            "unsupported_scope: magnetic field '{quantity_id}' is not available on non-magnetic solid mesh scope"
        )));
    }
    let raw_node_indices = scope
        .node_indices
        .into_iter()
        .filter(|index| *index < mesh.nodes.len())
        .collect::<Vec<_>>();
    let carrier_is_fem_nodes = matches!(
        resolved_field.map(|field| &field.carrier),
        Some(SpatialFieldCarrier::FemNodes { .. })
    );
    let (node_indices, value_indices) =
        if !carrier_is_fem_nodes
            && !current_fem_damping_uses_nodes(snapshot, quantity_id)
            && quantity_spec(quantity_id).is_some_and(|spec| spec.location.as_str() == "cell")
        {
            let filtered = raw_node_indices
                .into_iter()
                .filter(|index| *index < raw_point_count)
                .collect::<Vec<_>>();
            (filtered.clone(), filtered)
        } else {
            let effective_mapping = match mapping {
                Some(existing) => existing.clone(),
                None => resolve_fem_node_mapping(mesh, quantity_id, raw_point_count)?,
            };
            effective_mapping.global_and_value_indices_for_global_entities(&raw_node_indices)
        };
    if node_indices.is_empty() {
        return Err(ApiError::unprocessable(format!(
            "unsupported_scope: field '{quantity_id}' has no mapped samples on scope '{scope_kind}'"
        )));
    }
    Ok(Some(ResolvedFieldScope {
        node_indices,
        value_indices,
        ..scope
    }))
}

fn resolve_fdm_conductor_field_scope(
    query: &FieldVectorQuery,
    snapshot: &SessionStateResponse,
    quantity_id: &str,
    point_count: usize,
) -> Result<Option<ResolvedFieldScope>, ApiError> {
    let spin = match quantity_id {
        "V_electric" | "J_charge" => false,
        "spin_potential" | "spin_current_tensor" => true,
        _ => return Ok(None),
    };
    let scope_id = required_scope_id(query, "object")?;
    let object_id = scope_id.strip_prefix("object:").unwrap_or(scope_id);
    let Some(object) = snapshot.scene_document.as_ref().and_then(|scene| {
        scene.objects.iter().find(|object| object.id == object_id)
    }) else {
        return Ok(None);
    };
    if !matches!(object.role.as_str(), "conductor" | "electrode") {
        return Ok(None);
    }

    let missing_scope = || ApiError::not_found(format!(
        "No resolved conductor cells for '{quantity_id}' on object '{}'", object.id,
    ));
    let plan = snapshot.metadata.as_ref().and_then(|metadata| metadata.execution_plan())
        .ok_or_else(missing_scope)?;
    let fullmag_ir::BackendPlanIR::Fdm(plan) = &plan.backend_plan else {
        return Err(missing_scope());
    };
    let grid = plan.grid_certificate.as_ref().ok_or_else(missing_scope)?;
    if grid.counts.iter().try_fold(1usize, |count, edge| count.checked_mul(*edge as usize))
        != Some(point_count)
    {
        return Err(ApiError::conflict("Transport field does not match the certified FDM grid"));
    }

    let mut module_ranges = plan.spin_transport_plans.iter()
        .filter_map(|module| module.fdm_object_cells.get(&object.id))
        .map(|cells| if spin { &cells.spin } else { &cells.charge })
        .filter(|ranges| !ranges.is_empty());
    let ranges = module_ranges.next().ok_or_else(missing_scope)?;
    if module_ranges.any(|other| other != ranges) {
        return Err(ApiError::conflict(format!(
            "Transport sources disagree on realized cells for conductor '{}'", object.id,
        )));
    }
    let indices = expand_fdm_transport_cell_ranges(ranges, point_count)?;
    Ok(Some(ResolvedFieldScope {
        domain: ResolvedFieldScopeDomain::Conductive,
        kind: "object".to_string(),
        id: Some(object.id.clone()),
        node_indices: indices.clone(),
        value_indices: indices,
        grid: None,
        carrier_hash: Some(format!("sha256:{}", grid.grid_fingerprint)),
    }))
}

fn expand_fdm_transport_cell_ranges(
    ranges: &[[usize; 2]],
    point_count: usize,
) -> Result<Vec<usize>, ApiError> {
    let mut indices = Vec::new();
    let mut previous_end = 0;
    for &[start, end] in ranges {
        if start < previous_end || start >= end || end > point_count {
            return Err(ApiError::conflict(
                "Resolved conductor cell ranges overlap or exceed the FDM grid",
            ));
        }
        indices.extend(start..end);
        previous_end = end;
    }
    Ok(indices)
}

fn resolve_fdm_field_scope_from_carrier(
    query: &FieldVectorQuery,
    cells: [u32; 3],
    membership: &FdmCellMembership,
    grid_fingerprint: Option<&str>,
    scope_kind: &str,
    geometry_scope: &str,
    quantity_id: &str,
) -> Result<ResolvedFieldScope, ApiError> {
    let scope_id = if scope_kind == "airbox" {
        query.scope_id.as_deref().unwrap_or("airbox")
    } else {
        required_scope_id(query, scope_kind)?
    };
    let mut canonical_scope_id = scope_id.to_string();
    let mut selected = match scope_kind {
        "object" => resolve_fdm_object_indices(membership, scope_id)?,
        "region" => {
            let owner = query.owner_object_id.as_deref();
            let mut entries = membership.region_legend.iter().filter(|entry| {
                entry.region_id == scope_id
                    && owner
                        .map(|id| object_ids_match(&entry.object_id, id))
                        .unwrap_or(true)
            });
            let entry = entries.next().ok_or_else(|| {
                ApiError::not_found(format!("FDM region membership not found: {scope_id}"))
            })?;
            if entries.next().is_some() {
                return Err(ApiError::conflict(format!(
                    "FDM region membership '{scope_id}' is ambiguous; provide owner_object_id"
                )));
            }
            canonical_scope_id = format!("region:{}:{}", entry.object_id, entry.region_id);
            membership
                .cell_membership
                .iter()
                .enumerate()
                .filter_map(|(index, numeric_id)| {
                    (*numeric_id == entry.numeric_id).then_some(index)
                })
                .collect()
        }
        "airbox" => membership
            .cell_membership
            .iter()
            .enumerate()
            .filter_map(|(index, numeric_id)| (*numeric_id == u32::MAX).then_some(index))
            .collect(),
        _ => {
            return Err(ApiError::bad_request(format!(
                "unsupported FDM field scope_kind '{scope_kind}'"
            )));
        }
    };
    if scope_kind == "airbox" && geometry_scope == "surface" {
        selected.retain(|index| fdm_cell_is_domain_surface(*index, cells));
    }
    if selected.is_empty() {
        return Err(ApiError::not_found(format!(
            "FDM field scope '{scope_kind}/{scope_id}' has no realized cells"
        )));
    }
    let domain = if scope_kind == "airbox" {
        ResolvedFieldScopeDomain::Air
    } else {
        ResolvedFieldScopeDomain::Magnetic
    };
    if let Some(spec) = quantity_spec(quantity_id) {
        match spec.domain {
            fullmag_quantities::QuantityDomain::MechanicalDomain
            | fullmag_quantities::QuantityDomain::MagneticOnly
                if domain == ResolvedFieldScopeDomain::Air =>
            {
                return Err(ApiError::unprocessable(format!(
                    "unsupported_scope: field '{quantity_id}' is not available on airbox grid scope"
                )));
            }
            fullmag_quantities::QuantityDomain::MechanicalDomain
            | fullmag_quantities::QuantityDomain::MagneticOnly
            | fullmag_quantities::QuantityDomain::FullDomain => {}
        }
    }
    Ok(ResolvedFieldScope {
        domain,
        kind: scope_kind.to_string(),
        id: Some(canonical_scope_id),
        node_indices: selected.clone(),
        value_indices: selected,
        grid: None,
        carrier_hash: grid_fingerprint.map(|hash| format!("sha256:{hash}")),
    })
}

fn resolve_fdm_field_scope(
    query: &FieldVectorQuery,
    snapshot: &SessionStateResponse,
    raw_point_count: usize,
    scope_kind: &str,
    geometry_scope: &str,
) -> Result<ResolvedFieldScope, ApiError> {
    if let Some(scope) =
        resolve_multilayer_native_layer_scope(query, snapshot, raw_point_count, scope_kind)?
    {
        return Ok(scope);
    }
    let membership = load_resolved_fdm_membership(snapshot)?;
    if membership.cell_membership.len() != raw_point_count {
        return Err(ApiError::conflict(
            "FDM field length does not match current membership cell count",
        ));
    }
    let scope_id = if scope_kind == "airbox" {
        query.scope_id.as_deref().unwrap_or("airbox")
    } else {
        required_scope_id(query, scope_kind)?
    };
    let mut canonical_scope_id = scope_id.to_string();
    let mut selected = match scope_kind {
        "object" => resolve_fdm_object_indices(
            &FdmCellMembership::for_magnetic_domain(&membership, snapshot),
            scope_id,
        )?,
        "region" => {
            let requested_owner_object_id = query.owner_object_id.as_deref();
            let mut entries = membership.region_legend.iter().filter(|entry| {
                entry.region_id == scope_id
                    && requested_owner_object_id
                        .map(|owner| object_ids_match(&entry.object_id, owner))
                        .unwrap_or(true)
            });
            let entry = entries.next().ok_or_else(|| {
                if let Some(owner) = requested_owner_object_id {
                    ApiError::not_found(format!(
                        "FDM region membership not found: {owner}/{scope_id}"
                    ))
                } else {
                    ApiError::not_found(format!("FDM region membership not found: {scope_id}"))
                }
            })?;
            if entries.next().is_some() {
                let identity = requested_owner_object_id
                    .map(|owner| format!("{owner}/{scope_id}"))
                    .unwrap_or_else(|| scope_id.to_string());
                let hint = requested_owner_object_id
                    .is_none()
                    .then_some("; provide owner_object_id")
                    .unwrap_or("");
                return Err(ApiError::conflict(format!(
                    "FDM region membership '{identity}' is ambiguous{hint}"
                )));
            }
            canonical_scope_id = format!("region:{}:{}", entry.object_id, entry.region_id);
            membership
                .cell_membership
                .iter()
                .enumerate()
                .filter_map(|(index, numeric_id)| {
                    (*numeric_id == entry.numeric_id).then_some(index)
                })
                .collect::<Vec<_>>()
        }
        "airbox" => membership
            .cell_membership
            .iter()
            .enumerate()
            .filter_map(|(index, numeric_id)| (*numeric_id == u32::MAX).then_some(index))
            .collect::<Vec<_>>(),
        _ => {
            return Err(ApiError::bad_request(format!(
                "unsupported FDM field scope_kind '{scope_kind}'"
            )));
        }
    };
    if scope_kind == "airbox" && geometry_scope == "surface" {
        selected.retain(|index| fdm_cell_is_domain_surface(*index, membership.counts));
    }
    if selected.is_empty() {
        return Err(ApiError::not_found(format!(
            "FDM field scope '{scope_kind}/{scope_id}' has no realized cells"
        )));
    }
    Ok(ResolvedFieldScope {
        domain: if scope_kind == "airbox" {
            ResolvedFieldScopeDomain::Air
        } else {
            ResolvedFieldScopeDomain::Magnetic
        },
        kind: scope_kind.to_string(),
        id: Some(canonical_scope_id),
        node_indices: selected.clone(),
        value_indices: selected,
        grid: None,
        carrier_hash: Some(format!("sha256:{}", membership.grid_fingerprint)),
    })
}

fn resolve_multilayer_native_layer_scope(
    query: &FieldVectorQuery,
    snapshot: &SessionStateResponse,
    raw_point_count: usize,
    scope_kind: &str,
) -> Result<Option<ResolvedFieldScope>, ApiError> {
    let Some(layout) = snapshot
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get("artifact_layout"))
        .filter(|layout| {
            layout.get("backend").and_then(serde_json::Value::as_str) == Some("fdm_multilayer")
        })
    else {
        return Ok(None);
    };
    if scope_kind == "region" {
        return Err(ApiError::unprocessable(
            "multilayer FDM region scope is unavailable: independent native grids have no single FMRM membership carrier; use layer or object scope",
        ));
    }
    let plan = snapshot
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get("execution_plan"))
        .ok_or_else(|| ApiError::conflict("multilayer FDM execution plan is unavailable"))?;
    resolve_multilayer_native_layer_scope_from_carrier(
        query,
        layout,
        plan,
        raw_point_count,
        scope_kind,
    )
}

fn resolve_multilayer_native_layer_scope_from_carrier(
    query: &FieldVectorQuery,
    layout: &serde_json::Value,
    execution_plan: &serde_json::Value,
    raw_point_count: usize,
    scope_kind: &str,
) -> Result<Option<ResolvedFieldScope>, ApiError> {
    if scope_kind != "layer" && scope_kind != "object" {
        if scope_kind == "region" {
            return Err(ApiError::unprocessable(
                "multilayer FDM region scope is unavailable: independent native grids have no single FMRM membership carrier; use layer or object scope",
            ));
        }
        return Err(ApiError::bad_request(format!(
            "multilayer FDM field scope_kind '{scope_kind}' is unsupported; use layer or object"
        )));
    }
    let scope_id = required_scope_id(query, scope_kind)?;
    let layers = layout
        .get("layers")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| ApiError::conflict("multilayer FDM field layout has no native layers"))?;
    let plan_layers = execution_plan
        .get("backend_plan")
        .and_then(|plan| plan.get("layers"))
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| ApiError::conflict("multilayer FDM execution plan has no native layers"))?;
    let total_count = layers.iter().try_fold(0usize, |total, layer| {
        let count = layer.get("value_count")?.as_u64()?;
        total.checked_add(usize::try_from(count).ok()?)
    });
    if total_count != Some(raw_point_count) {
        return Err(ApiError::conflict(
            "multilayer FDM field length does not match native layer payload layout",
        ));
    }
    let paired_layers = correlate_multilayer_layers(layers, plan_layers)?;
    let matching_layers = paired_layers
        .into_iter()
        .filter(|(layer, plan_layer)| {
            let artifact_alias =
                layer.get("magnet_name").and_then(serde_json::Value::as_str) == Some(scope_id);
            match scope_kind {
                "layer" => {
                    plan_layer
                        .get("layer_id")
                        .and_then(serde_json::Value::as_str)
                        == Some(scope_id)
                        || artifact_alias
                }
                "object" => {
                    plan_layer
                        .get("object_id")
                        .and_then(serde_json::Value::as_str)
                        == Some(scope_id)
                        || artifact_alias
                }
                _ => false,
            }
        })
        .collect::<Vec<_>>();
    let (layer, plan_layer) = match matching_layers.as_slice() {
        [] => {
            return Err(ApiError::not_found(format!(
                "multilayer FDM {scope_kind} not found: {scope_id}"
            )));
        }
        [pair] => *pair,
        _ => {
            return Err(ApiError::conflict(format!(
                "multilayer FDM {scope_kind} is ambiguous: {scope_id}"
            )));
        }
    };
    let canonical_scope_id = plan_layer
        .get(if scope_kind == "layer" {
            "layer_id"
        } else {
            "object_id"
        })
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            ApiError::conflict(format!(
                "multilayer FDM {scope_kind} has no canonical scope identity"
            ))
        })?;
    let offset = layer
        .get("value_offset")
        .and_then(serde_json::Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .ok_or_else(|| ApiError::conflict("multilayer FDM layer has no valid value_offset"))?;
    let count = layer
        .get("value_count")
        .and_then(serde_json::Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .ok_or_else(|| ApiError::conflict("multilayer FDM layer has no valid value_count"))?;
    let grid = layer
        .get("native_grid")
        .and_then(serde_json::Value::as_array)
        .filter(|values| values.len() == 3)
        .and_then(|values| {
            Some([
                u32::try_from(values[0].as_u64()?).ok()?,
                u32::try_from(values[1].as_u64()?).ok()?,
                u32::try_from(values[2].as_u64()?).ok()?,
            ])
        })
        .ok_or_else(|| ApiError::conflict("multilayer FDM layer has no valid native_grid"))?;
    if grid
        .into_iter()
        .map(|value| value as usize)
        .product::<usize>()
        != count
        || offset
            .checked_add(count)
            .is_none_or(|end| end > raw_point_count)
    {
        return Err(ApiError::conflict(
            "multilayer FDM native layer grid disagrees with its payload range",
        ));
    }
    let native_origin = serde_json::from_value::<[f64; 3]>(
        layer
            .get("native_origin")
            .cloned()
            .unwrap_or(serde_json::Value::Null),
    )
    .map_err(|error| {
        ApiError::conflict(format!(
            "multilayer FDM layer has no valid native_origin: {error}"
        ))
    })?;
    let native_cell_size = serde_json::from_value::<[f64; 3]>(
        layer
            .get("native_cell_size")
            .cloned()
            .unwrap_or(serde_json::Value::Null),
    )
    .map_err(|error| {
        ApiError::conflict(format!(
            "multilayer FDM layer has no valid native_cell_size: {error}"
        ))
    })?;
    let active_cells = layer
        .get("active_cell_count")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(count as u64);
    // The artifact layout fingerprints a multilayer native grid together with
    // its topology masks. Recompute the same certificate for field scopes;
    // the geometry-only constructor would make the response carrier hash
    // disagree with `native_grid_fingerprint` and block field adoption.
    let native_active_mask = parse_multilayer_active_mask(plan_layer, count, canonical_scope_id)?;
    let native_region_mask =
        parse_multilayer_region_mask(plan_layer, count, canonical_scope_id)?.unwrap_or_default();
    let native_grid_fingerprint = fullmag_ir::FdmGridCertificateIR::new_with_topology_tokens(
        native_origin,
        grid,
        native_cell_size,
        active_cells,
        1,
        native_active_mask.as_deref(),
        &native_region_mask,
    )
    .map_err(|error| {
        ApiError::conflict(format!(
            "multilayer FDM native layer cannot establish a grid carrier: {error}"
        ))
    })?
    .grid_fingerprint;
    Ok(Some(ResolvedFieldScope {
        domain: ResolvedFieldScopeDomain::Magnetic,
        kind: scope_kind.to_string(),
        id: Some(canonical_scope_id.to_string()),
        node_indices: (0..count).collect(),
        value_indices: (offset..offset + count).collect(),
        grid: Some(grid),
        carrier_hash: Some(format!("sha256:{native_grid_fingerprint}")),
    }))
}

fn parse_multilayer_active_mask(
    plan_layer: &serde_json::Value,
    count: usize,
    layer_id: &str,
) -> Result<Option<Vec<bool>>, ApiError> {
    let Some(value) = plan_layer.get("native_active_mask") else {
        return Ok(None);
    };
    let values = value.as_array().ok_or_else(|| {
        ApiError::conflict(format!(
            "multilayer FDM layer '{layer_id}' native_active_mask is malformed"
        ))
    })?;
    if values.len() != count {
        return Err(ApiError::conflict(format!(
            "multilayer FDM layer '{layer_id}' native_active_mask length disagrees with its grid"
        )));
    }
    values
        .iter()
        .map(|value| {
            value.as_bool().ok_or_else(|| {
                ApiError::conflict(format!(
                    "multilayer FDM layer '{layer_id}' native_active_mask contains a non-boolean value"
                ))
            })
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

fn parse_multilayer_region_mask(
    plan_layer: &serde_json::Value,
    count: usize,
    layer_id: &str,
) -> Result<Option<Vec<u32>>, ApiError> {
    let Some(value) = plan_layer.get("native_region_mask") else {
        return Ok(None);
    };
    let values = value.as_array().ok_or_else(|| {
        ApiError::conflict(format!(
            "multilayer FDM layer '{layer_id}' native_region_mask is malformed"
        ))
    })?;
    if values.len() != count {
        return Err(ApiError::conflict(format!(
            "multilayer FDM layer '{layer_id}' native_region_mask length disagrees with its grid"
        )));
    }
    values
        .iter()
        .map(|value| {
            value
                .as_u64()
                .and_then(|value| u32::try_from(value).ok())
                .ok_or_else(|| {
                    ApiError::conflict(format!(
                        "multilayer FDM layer '{layer_id}' native_region_mask contains an invalid region id"
                    ))
                })
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

fn fdm_cell_is_domain_surface(index: usize, counts: [u32; 3]) -> bool {
    let [nx, ny, nz] = counts.map(|count| count as usize);
    if nx == 0 || ny == 0 || nz == 0 {
        return false;
    }
    let plane_stride = nx.saturating_mul(ny);
    if index >= plane_stride.saturating_mul(nz) {
        return false;
    }
    let x = index % nx;
    let y = (index / nx) % ny;
    let z = index / plane_stride;
    x == 0 || x + 1 == nx || y == 0 || y + 1 == ny || z == 0 || z + 1 == nz
}

fn required_scope_id<'a>(
    query: &'a FieldVectorQuery,
    scope_kind: &str,
) -> Result<&'a str, ApiError> {
    query
        .scope_id
        .as_deref()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            ApiError::bad_request(format!("scope_id is required for {scope_kind} scope"))
        })
}

fn object_ids_match(a: &str, b: &str) -> bool {
    let a = a.strip_prefix("object:").unwrap_or(a);
    let b = b.strip_prefix("object:").unwrap_or(b);
    if a == b {
        return true;
    }
    let clean_a = a.strip_suffix("_geom").unwrap_or(a);
    let clean_b = b.strip_suffix("_geom").unwrap_or(b);
    clean_a == clean_b
}

fn object_segment_ids_match(
    segment: &fullmag_runner::FemMeshObjectSegment,
    object_id: &str,
) -> bool {
    object_ids_match(&segment.object_id, object_id)
        || segment
            .geometry_id
            .as_deref()
            .map(|id| object_ids_match(id, object_id))
            .unwrap_or(false)
}

fn is_air_fem_part(part: &fullmag_runner::FemMeshPartPayload) -> bool {
    matches!(part.role.as_str(), "air" | "airbox")
        || matches!(part.object_id.as_deref(), Some("__air__" | "airbox"))
        || matches!(part.id.as_str(), "__air__" | "airbox")
}

fn fem_part_scope_domain(part: &fullmag_runner::FemMeshPartPayload) -> ResolvedFieldScopeDomain {
    if is_air_fem_part(part) {
        ResolvedFieldScopeDomain::Air
    } else if matches!(
        part.role.as_str(),
        "solid"
            | "solid_object"
            | "non_magnetic"
            | "non_magnetic_solid"
            | "substrate"
            | "mechanical_solid"
            | "elastic_solid"
    ) {
        ResolvedFieldScopeDomain::NonMagneticSolid
    } else {
        ResolvedFieldScopeDomain::Magnetic
    }
}

fn part_matches_object_id(part: &fullmag_runner::FemMeshPartPayload, object_id: &str) -> bool {
    part.object_id
        .as_deref()
        .map(|id| object_ids_match(id, object_id))
        .unwrap_or(false)
        || part
            .geometry_id
            .as_deref()
            .map(|id| object_ids_match(id, object_id))
            .unwrap_or(false)
        || object_ids_match(&part.id, object_id)
}

fn resolve_object_scope(
    mesh: &FemMeshPayload,
    object_id: &str,
) -> Result<ResolvedFieldScope, ApiError> {
    let matched_part = mesh
        .mesh_parts
        .iter()
        .find(|part| part.role == "magnetic_object" && part_matches_object_id(part, object_id))
        .or_else(|| {
            mesh.mesh_parts
                .iter()
                .find(|part| !is_air_fem_part(part) && part_matches_object_id(part, object_id))
        });
    if let Some(part) = matched_part {
        return Ok(ResolvedFieldScope {
            domain: fem_part_scope_domain(part),
            kind: "object".to_string(),
            id: Some(object_id.to_string()),
            node_indices: node_indices_for_part(part),
            value_indices: Vec::new(),
            grid: None,
            carrier_hash: None,
        });
    }

    let segment = mesh
        .object_segments
        .iter()
        .find(|segment| object_segment_ids_match(segment, object_id))
        .ok_or_else(|| ApiError::not_found(format!("object mesh not found: {object_id}")))?;
    Ok(ResolvedFieldScope {
        domain: if segment.object_id == "__air__" {
            ResolvedFieldScopeDomain::Air
        } else {
            ResolvedFieldScopeDomain::Magnetic
        },
        kind: "object".to_string(),
        id: Some(object_id.to_string()),
        node_indices: node_indices_for_segment(mesh, segment),
        value_indices: Vec::new(),
        grid: None,
        carrier_hash: None,
    })
}

fn node_indices_for_part(part: &fullmag_runner::FemMeshPartPayload) -> Vec<usize> {
    if part.node_indices.is_empty() {
        let start = part.node_start as usize;
        let end = start.saturating_add(part.node_count as usize);
        (start..end).collect()
    } else {
        part.node_indices
            .iter()
            .map(|index| *index as usize)
            .collect()
    }
}

fn resolve_airbox_scope(
    mesh: &FemMeshPayload,
    requested_scope_id: Option<&str>,
    surface_only: bool,
) -> Result<ResolvedFieldScope, ApiError> {
    let requested_scope_id = requested_scope_id
        .map(str::trim)
        .filter(|id| !id.is_empty());
    let parts = if requested_scope_id.is_some_and(|id| id != "airbox") {
        mesh.mesh_parts
            .iter()
            .filter(|part| part.role == "air" && Some(part.id.as_str()) == requested_scope_id)
            .collect::<Vec<_>>()
    } else {
        mesh.mesh_parts
            .iter()
            .filter(|part| part.role == "air")
            .collect::<Vec<_>>()
    };
    if parts.is_empty() {
        let missing_id = requested_scope_id.unwrap_or("airbox");
        return Err(ApiError::not_found(format!(
            "airbox mesh part not found: {missing_id}"
        )));
    }
    let mut node_indices = BTreeSet::new();
    for part in parts {
        node_indices.extend(node_indices_for_airbox_part(mesh, part, surface_only)?);
    }
    Ok(ResolvedFieldScope {
        domain: ResolvedFieldScopeDomain::Air,
        kind: "airbox".to_string(),
        id: Some(requested_scope_id.unwrap_or("airbox").to_string()),
        node_indices: node_indices.into_iter().collect(),
        value_indices: Vec::new(),
        grid: None,
        carrier_hash: None,
    })
}
fn node_indices_for_airbox_part(
    mesh: &FemMeshPayload,
    part: &fullmag_runner::FemMeshPartPayload,
    surface_only: bool,
) -> Result<Vec<usize>, ApiError> {
    let mut node_indices = if surface_only {
        crate::router_v2::handlers::shared::mesh_part_surface_node_indices(mesh, part)
            .map(|indices| indices.into_iter().map(|index| index as usize).collect())
            .ok_or_else(|| {
                ApiError::bad_request(format!(
                    "airbox surface membership is unavailable for mesh part '{}'",
                    part.id
                ))
            })?
    } else {
        node_indices_for_part(part)
    };
    let magnetic_nodes = magnetic_node_index_set(mesh);
    if magnetic_nodes.is_empty() {
        return Ok(node_indices);
    }
    node_indices.retain(|index| !magnetic_nodes.contains(index));
    Ok(node_indices)
}

pub(crate) fn magnetic_node_index_set(mesh: &FemMeshPayload) -> BTreeSet<usize> {
    let mut node_indices = BTreeSet::new();
    for part in &mesh.mesh_parts {
        if part.role == "magnetic_object" {
            node_indices.extend(node_indices_for_part(part));
        }
    }
    if !node_indices.is_empty() {
        return node_indices;
    }

    for segment in &mesh.object_segments {
        if segment.object_id != "__air__" {
            node_indices.extend(node_indices_for_segment(mesh, segment));
        }
    }
    if !node_indices.is_empty() {
        return node_indices;
    }

    for (element_index, marker) in mesh.element_markers.iter().enumerate() {
        if *marker == 0 {
            continue;
        }
        if let Some(element) = mesh.cells.item_nodes(element_index) {
            node_indices.extend(element.iter().map(|index| *index as usize));
        }
    }
    node_indices
}

fn node_indices_for_segment(
    mesh: &FemMeshPayload,
    segment: &fullmag_runner::FemMeshObjectSegment,
) -> Vec<usize> {
    let mut node_indices = BTreeSet::new();

    let start = segment.node_start as usize;
    let end = start.saturating_add(segment.node_count as usize);
    node_indices.extend(start..end);

    let element_start = segment.element_start as usize;
    let element_end = element_start.saturating_add(segment.element_count as usize);
    if element_end <= mesh.cell_count() {
        for element_index in element_start..element_end {
            let Some(element) = mesh.cells.item_nodes(element_index) else {
                continue;
            };
            node_indices.extend(element.iter().map(|index| *index as usize));
        }
    }

    let face_start = segment.boundary_face_start as usize;
    let face_end = face_start.saturating_add(segment.boundary_face_count as usize);
    if face_end <= mesh.facet_count() {
        for face_index in face_start..face_end {
            let Some(face) = mesh.facets.item_nodes(face_index) else {
                continue;
            };
            node_indices.extend(face.iter().map(|index| *index as usize));
        }
    }

    node_indices.into_iter().collect()
}

fn resolve_part_scope(
    mesh: &FemMeshPayload,
    part_id: &str,
    public_kind: &str,
) -> Result<ResolvedFieldScope, ApiError> {
    let part = mesh
        .mesh_parts
        .iter()
        .find(|part| part.id == part_id)
        .ok_or_else(|| ApiError::not_found(format!("mesh part not found: {part_id}")))?;
    Ok(ResolvedFieldScope {
        domain: fem_part_scope_domain(part),
        kind: public_kind.to_string(),
        id: Some(part.id.clone()),
        node_indices: node_indices_for_part(part),
        value_indices: Vec::new(),
        grid: None,
        carrier_hash: None,
    })
}

fn resolve_selection_scope(
    mesh: &FemMeshPayload,
    selection: &crate::schemas::workspace::WorkspaceSelectionResource,
) -> Result<ResolvedFieldScope, ApiError> {
    if let Some(object_id) = selection.selected_object_id.as_deref() {
        return resolve_object_scope(mesh, object_id);
    }
    if let Some(entity_id) = selection.selected_entity_id.as_deref() {
        if is_airbox_selection_id(entity_id) {
            let mut scope = resolve_airbox_scope(mesh, Some("airbox"), false)?;
            scope.kind = "selection".to_string();
            return Ok(scope);
        }
        if mesh.mesh_parts.iter().any(|part| part.id == entity_id) {
            return resolve_part_scope(mesh, entity_id, "selection");
        }
        if mesh
            .object_segments
            .iter()
            .any(|segment| object_segment_ids_match(segment, entity_id))
        {
            let mut scope = resolve_object_scope(mesh, entity_id)?;
            scope.kind = "selection".to_string();
            return Ok(scope);
        }
    }
    if let Some(node_id) = selection.selected_node_id.as_deref() {
        if is_airbox_selection_id(node_id) {
            let mut scope = resolve_airbox_scope(mesh, Some("airbox"), false)?;
            scope.kind = "selection".to_string();
            return Ok(scope);
        }
        if mesh.mesh_parts.iter().any(|part| part.id == node_id) {
            return resolve_part_scope(mesh, node_id, "selection");
        }
        if mesh
            .object_segments
            .iter()
            .any(|segment| object_segment_ids_match(segment, node_id))
        {
            let mut scope = resolve_object_scope(mesh, node_id)?;
            scope.kind = "selection".to_string();
            return Ok(scope);
        }
    }
    Err(ApiError::bad_request(
        "current workspace selection does not resolve to a mesh scope",
    ))
}

fn apply_field_scope(
    raw_values: Vec<f64>,
    grid: [u32; 3],
    n_comp: usize,
    scope: Option<&ResolvedFieldScope>,
) -> Vec<f64> {
    let Some(scope) = scope else {
        return raw_values;
    };
    if n_comp == 0 {
        return raw_values;
    }
    let mut scoped = Vec::with_capacity(scope.value_indices.len() * n_comp);
    for point_index in &scope.value_indices {
        let start = point_index.saturating_mul(n_comp);
        let end = start.saturating_add(n_comp);
        if end <= raw_values.len() {
            scoped.extend_from_slice(&raw_values[start..end]);
        }
    }
    let _ = grid;
    scoped
}

fn resolve_field_vector_sample_limit(
    query: &FieldVectorQuery,
    scope: Option<&ResolvedFieldScope>,
    is_fdm: bool,
) -> Result<Option<usize>, ApiError> {
    let Some(max_samples) = query.max_samples else {
        return Ok(None);
    };
    if max_samples == 0 {
        return Err(ApiError::bad_request(
            "max_samples must be greater than zero",
        ));
    }
    // FDM requests may be sampled as well as scoped. Scoped carriers expose
    // explicit ordinals; unscoped regular-grid responses retain their grid
    // coordinates in the sampled FMVP payload.
    let _ = (is_fdm, scope);
    Ok(Some(max_samples as usize))
}

fn sample_field_scope(
    mut scope: ResolvedFieldScope,
    max_samples: Option<usize>,
) -> ResolvedFieldScope {
    let Some(max_samples) = max_samples else {
        return scope;
    };
    if max_samples >= scope.node_indices.len() {
        return scope;
    }

    let sampled_positions = uniform_sample_positions(scope.node_indices.len(), max_samples);
    scope.node_indices = sampled_positions
        .iter()
        .filter_map(|position| scope.node_indices.get(*position).copied())
        .collect();
    scope.value_indices = sampled_positions
        .iter()
        .filter_map(|position| scope.value_indices.get(*position).copied())
        .collect();
    scope.grid = Some([scope.node_indices.len() as u32, 1, 1]);
    scope
}

fn field_vector_sample_cache_token(max_samples: Option<usize>) -> String {
    max_samples
        .map(|value| format!(":max_samples={value}"))
        .unwrap_or_default()
}

fn field_node_indices_cache_token(node_indices: Option<&[u32]>) -> String {
    let Some(node_indices) = node_indices else {
        return "none".to_string();
    };
    if node_indices.is_empty() {
        return "empty".to_string();
    }
    // A digest keeps the key bounded; the text form of a 1.75 M-cell layer was ~13 MB.
    let mut hasher = Sha256::new();
    for index in node_indices {
        hasher.update(index.to_le_bytes());
    }
    format!("{}:{:x}", node_indices.len(), hasher.finalize())
}

pub(crate) fn mesh_topology_hash_bytes(hash: &str) -> Result<[u8; 32], ApiError> {
    let hash = hash.strip_prefix("sha256:").ok_or_else(|| {
        ApiError::internal("mesh topology fingerprint must use the canonical sha256: prefix")
    })?;
    let mut bytes = [0u8; 32];
    if hash.len() != 64 {
        return Err(ApiError::internal(format!(
            "mesh topology hash must be 64 hex characters, got {}",
            hash.len()
        )));
    }
    for (index, chunk) in hash.as_bytes().chunks_exact(2).enumerate() {
        let raw = std::str::from_utf8(chunk).map_err(|error| {
            ApiError::internal(format!(
                "mesh topology hash is not valid UTF-8 hex: {error}"
            ))
        })?;
        bytes[index] = u8::from_str_radix(raw, 16).map_err(|error| {
            ApiError::internal(format!("mesh topology hash contains invalid hex: {error}"))
        })?;
    }
    Ok(bytes)
}

fn sample_unscoped_field_values(
    raw_values: Vec<f64>,
    grid: [u32; 3],
    n_comp: usize,
    max_samples: Option<usize>,
) -> (Vec<f64>, [u32; 3], Option<Vec<usize>>) {
    let Some(max_samples) = max_samples else {
        return (raw_values, grid, None);
    };
    let n_comp = n_comp.max(1);
    let point_count = raw_values.len() / n_comp;
    if max_samples >= point_count {
        return (raw_values, grid, None);
    }

    let positions = uniform_sample_positions(point_count, max_samples);
    let mut sampled = Vec::with_capacity(positions.len() * n_comp);
    for &point_index in &positions {
        let offset = point_index * n_comp;
        sampled.extend_from_slice(&raw_values[offset..offset + n_comp]);
    }

    (sampled, [positions.len() as u32, 1, 1], Some(positions))
}

/// Deterministic display sample of `total` ordinals: `floor(i * total / count)`.
///
/// This is the same rule as the Control Room's `sampleFdmDisplayCellIndices`,
/// so a budgeted response covers exactly the cells the renderer draws. A
/// stride of `floor(total / count)` instead would return only a contiguous
/// prefix whenever `count < total < 2 * count`.
fn uniform_sample_positions(total: usize, max_samples: usize) -> Vec<usize> {
    let count = max_samples.max(1).min(total);
    (0..count)
        .map(|sample| {
            let position = (sample as u128 * total as u128 / count as u128) as usize;
            position.min(total - 1)
        })
        .collect()
}

// ── Binary vector — P1 ───────────────────────────────────────────────────────

fn authored_vector_frame_id(
    snapshot: &SessionStateResponse,
    quantity_id: &str,
    query: &FieldVectorQuery,
) -> Option<String> {
    if quantity_id != "m"
        || query.snapshot_id.is_some()
        || query.view.is_some()
        || query.scope_kind.as_deref() == Some("airbox")
    {
        return None;
    }
    let frame = resolved_current_field_observation_frame(snapshot, quantity_id, 3)?;
    frame.authored_initial_state.map(|_| frame.observation_frame_id)
}

fn field_observation_frame_changed() -> ApiError {
    ApiError::conflict_with_code(
        "field_observation_frame_changed",
        "The prepared magnetization frame changed. Refresh the field metadata.",
    )
}

fn insert_authored_vector_frame_header(
    response: &mut axum::response::Response,
    frame_id: Option<&str>,
) {
    if let Some(value) = frame_id.and_then(|id| HeaderValue::from_str(id).ok()) {
        response.headers_mut().insert(HDR_OBSERVATION_FRAME_ID, value);
    }
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/fields/{quantity_id}/samples/vector",
    params(
        ("quantity_id" = String, Path, description = "Quantity identifier"),
        ("If-None-Match" = Option<String>, Header, description = "Strong ETag from a previous field-vector response"),
        ("x-fullmag-expected-observation-frame-id" = Option<String>, Header, description = "Expected authored magnetization frame from the current field metadata"),
        FieldVectorQuery,
    ),
    responses(
        (status = 200, description = "Binary FMVP field vector. Immutable artifact inspections use separate FMVP v6 metadata with lossless u64 sample identities, source ownership and carrier revision/digest; this does not change the generic v5 full-quantity-ID layout. Analysis response and eigen-mode vectors use FMVP v5 metadata with the full quantity ID and domain generation identity; when a mesh carrier is available they also include topology, scope, and indexing metadata. Analysis vectors without a mesh use the explicit legacy_count_only absent-topology sentinel and cannot establish topology-bound overlay compatibility. Other scoped FEM and FDM payloads use FMVP v3 metadata with domain_generation_id, carrier topology revision/hash, scope kind/id, indexing, and optional node_indices. Multilayer FDM layer/object scopes identify their native grid carrier. Full-domain regular-grid FDM uses FMVP v3 sampled indices when max_samples is supplied and may use FMVP v2 for an uncapped complete payload.", content_type = "application/octet-stream", headers(
            ("x-fullmag-field-revision" = String, description = "Field revision"),
            ("x-fullmag-observation-frame-id" = String, description = "Identity of the authored magnetization frame, when served"),
            ("x-fullmag-domain-generation-id" = String, description = "Domain generation identity"),
            ("x-fullmag-artifact-generation-id" = String, description = "Committed analysis artifact generation identity; present only when the served field member is verified"),
            ("x-fullmag-quantity-id" = String, description = "Canonical quantity identifier"),
            ("x-fullmag-component" = String, description = "Resolved component projection"),
            ("x-fullmag-encoding" = String, description = "FMVP encoding and version, including FMVP;version=6 for immutable artifact inspections"),
            ("x-fullmag-carrier-id" = String, description = "Immutable artifact carrier ID; present for FMVP v6"),
            ("x-fullmag-carrier-revision" = String, description = "Lossless decimal u64 carrier revision used by expected_carrier_revision; present for live carriers when available and artifact inspection FMVP v6"),
            ("x-fullmag-carrier-digest" = String, description = "Bare lowercase SHA256 artifact carrier digest; present for FMVP v6"),
            ("x-fullmag-point-count" = usize, description = "Decoded point count"),
            ("x-fullmag-value-count" = usize, description = "Scalar value count"),
            ("x-fullmag-n-comp" = usize, description = "Components per point"),
            ("x-fullmag-scope-kind" = String, description = "Resolved scope kind"),
            ("x-fullmag-scope-id" = String, description = "Resolved optional scope identifier"),
            ("x-fullmag-snapshot-id" = String, description = "Optional persisted snapshot identifier"),
            ("x-fullmag-mesh-topology-hash" = String, description = "Optional FMVP v3/v5 mesh topology hash"),
            ("x-fullmag-field-indexing" = String, description = "Optional FMVP v3/v5 field indexing"),
            ("x-fullmag-node-index-count" = usize, description = "Optional FMVP v3/v5 node-index count"),
            ("x-fullmag-payload-state" = String, description = "current for metadata-complete FMVP v3 through v5; legacy_unverified for FMVP v2")
        )),
        (status = 202, description = "Field vector materialization is pending. The JSON body contains a stable reason_code, retry_after_ms, requested quantity/scope, and domain generation; clients may retry this resource.", body = FieldVectorPendingResponse, content_type = "application/json"),
        (status = 204, description = "Recognized field quantity has no materialized source and no active pending materialization is reported (not requested or currently unavailable); no payload is returned."),
        (status = 304, description = "Not modified — ETag matched"),
        (status = 400, description = "Invalid component, snapshot, or vector-sampling parameter (including max_samples=0)", body = crate::schemas::common::ApiErrorResponse, content_type = "application/json"),
        (status = 404, description = "Unknown quantity or scope, or a requested field source is missing or invalid for the current domain", body = crate::schemas::common::ApiErrorResponse, content_type = "application/json"),
        (status = 409, description = "Stale or mismatched domain generation/carrier revision, malformed or stale carrier, or inconsistent multilayer artifact and execution-plan identities", body = crate::schemas::common::ApiErrorResponse, content_type = "application/json"),
    ),
    tag = "data"
)]
pub async fn get_field_vector(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(quantity_id): AxumPath<String>,
    Query(query): Query<FieldVectorQuery>,
) -> Result<axum::response::Response, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    let canonical=canonical_quantity_id(&quantity_id);
    // A read keeps its quantity in the live capture demand of an active run.
    crate::live_field_demand::note_live_field_request(&state, canonical.as_ref());
    if let Some(field)=super::inspection_field_provider::resolve(&state,canonical.as_ref(),query.stage_id.as_deref(),
        query.carrier_id.as_deref(),query.view.as_deref()).await? {
        if headers.contains_key(HDR_EXPECTED_OBSERVATION_FRAME_ID) {
            return Err(field_observation_frame_changed());
        }
        super::inspection_field_provider::require_binary_pins(query.stage_id.as_deref(),
            query.carrier_id.as_deref(),query.expected_carrier_revision.as_deref())?;
        let response_field=Arc::clone(&field);
        let response_query=query.clone();
        let response_headers=headers.clone();
        let response=tokio::task::spawn_blocking(move || {
            artifact_field_vector_response(&response_field,&response_query,&response_headers)
        }).await.map_err(|error| ApiError::internal(format!("inspection field serialization failed: {error}")))??;
        super::inspection_field_provider::revalidate_owner(&state,&field).await?;
        crate::validate_current_live_request_context(&state,&request_context).await?;
        let current=state.current_live_state.read().await;
        let snapshot=current.as_ref().ok_or_else(||ApiError::conflict("inspection disappeared"))?;
        crate::ensure_current_live_request_context(snapshot,&request_context,
            state.current_live_session_epoch.load(std::sync::atomic::Ordering::Acquire))?;
        super::inspection_field_provider::ensure_observation(snapshot,&field)?;
        return Ok(response);
    }
    if query.carrier_id.is_some() {return Err(ApiError::not_found("requested artifact carrier is not published"));}
    let field_domain = {
        let current = state.current_live_state.read().await;
        let snapshot = current.as_ref().ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        crate::ensure_current_live_request_context(
            snapshot,
            &request_context,
            state.current_live_session_epoch.load(std::sync::atomic::Ordering::Acquire),
        )?;
        crate::session::current_live_field_domain_identity(snapshot)
    };
    let response = get_field_vector_unfenced(&state, &headers, canonical.as_ref(), &query).await?;
    let current = state.current_live_state.read().await;
    let snapshot = current.as_ref().ok_or_else(|| ApiError::conflict("request_context_stale"))?;
    crate::ensure_current_live_request_context(
        snapshot,
        &request_context,
        state.current_live_session_epoch.load(std::sync::atomic::Ordering::Acquire),
    )?;
    if field_domain != crate::session::current_live_field_domain_identity(snapshot) {
        return Err(ApiError::conflict_with_code(
            "field_domain_changed",
            "The spatial domain changed during the read. Refresh the topology and field metadata.",
        ));
    }
    if canonical == "m" {
        let response_frame_id = response
            .headers()
            .get(HDR_OBSERVATION_FRAME_ID)
            .and_then(|value| value.to_str().ok());
        let current_frame_id = authored_vector_frame_id(snapshot, canonical.as_ref(), &query);
        if response_frame_id != current_frame_id.as_deref() {
            return Err(field_observation_frame_changed());
        }
    }
    Ok(response)
}

async fn get_field_vector_unfenced(
    state: &Arc<AppState>,
    headers: &HeaderMap,
    quantity_id: &str,
    query: &FieldVectorQuery,
) -> Result<axum::response::Response, ApiError> {
    resolve_field_geometry_scope(query)?;
    let expected_frame_id = headers
        .get(HDR_EXPECTED_OBSERVATION_FRAME_ID)
        .map(|value| value.to_str().map_err(|_| ApiError::bad_request("invalid observation frame ID")))
        .transpose()?;
    if parse_analysis_eigen_mode_field_id(quantity_id).is_some() {
        let snapshot = {
            let guard = state.current_live_state.read().await;
            let Some(snapshot) = guard.as_ref() else {
                if expected_frame_id.is_some() {
                    return Err(field_observation_frame_changed());
                }
                return Ok(StatusCode::NO_CONTENT.into_response());
            };
            validate_field_vector_generation_precondition(query, snapshot)?;
            let authored_frame_id = authored_vector_frame_id(snapshot, quantity_id, query);
            if expected_frame_id
                .is_some_and(|expected| Some(expected) != authored_frame_id.as_deref())
            {
                return Err(field_observation_frame_changed());
            }
            snapshot.clone()
        };
        let (source, _) =
            crate::modal_artifact_source::resolve_current_modal_artifact_source(state).await?;
        let quantity_owned = quantity_id.to_owned();
        let query_cloned = query.clone();
        let headers_cloned = headers.clone();
        if let Some(response) = tokio::task::spawn_blocking(move || {
            analysis_eigen_mode_vector_response_with_source(
                &snapshot,
                &source,
                &quantity_owned,
                &query_cloned,
                &headers_cloned,
            )
        })
        .await
        .map_err(|error| ApiError::internal(format!("eigen mode vector task failed: {error}")))??
        {
            return Ok(response);
        }
    }
    let workspace_selection = if query.scope_kind.as_deref() == Some("selection") {
        Some(state.current_workspace_selection.read().await.clone())
    } else {
        None
    };
    let guard = state.current_live_state.read().await;
    let Some(snapshot) = guard.as_ref() else {
        if expected_frame_id.is_some() {
            return Err(field_observation_frame_changed());
        }
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    validate_field_vector_generation_precondition(query, snapshot)?;
    let authored_frame_id = authored_vector_frame_id(snapshot, quantity_id, query);
    if expected_frame_id.is_some_and(|expected| Some(expected) != authored_frame_id.as_deref()) {
        return Err(field_observation_frame_changed());
    }
    if let Some(response) =
        analysis_frequency_response_vector_response(snapshot, quantity_id, query, headers)?
    {
        return Ok(response);
    }
    if let Some(response) =
        analysis_eigen_mode_vector_response(snapshot, quantity_id, query, headers)?
    {
        return Ok(response);
    }

    let spec = quantity_spec(quantity_id)
        .ok_or_else(|| ApiError::not_found(format!("unknown field quantity '{quantity_id}'")))?;
    let scope = query.scope_kind.as_deref().unwrap_or(spec.domain.as_str());
    let resolved_capability = resolved_quantity_capability_for_snapshot(
        snapshot,
        spec,
        QuantityMaterializationCapability::Unmaterialized,
        Vec::new(),
        scope,
    );
    if resolved_capability.request != fullmag_runner::QuantityRequestCapability::FieldVector {
        return Err(ApiError::bad_request(format!(
            "quantity '{quantity_id}' is not requestable as a field vector: {}",
            resolved_capability
                .reason_code
                .as_deref()
                .unwrap_or("quantity_not_requestable")
        )));
    }
    let n_comp = spec.n_comp as usize;

    let component = parse_field_component(quantity_id, query.component.as_deref(), n_comp)?;
    let airbox_carrier = requested_fdm_multilayer_airbox_carrier(snapshot, query, quantity_id)?;
    let multilayer_airbox_scope =
        is_fdm_multilayer_snapshot(snapshot) && query.scope_kind.as_deref() == Some("airbox");
    if multilayer_airbox_scope && airbox_carrier.is_none() {
        validate_field_vector_carrier_precondition(query, None)?;
    }
    let airbox_field = airbox_carrier
        .as_ref()
        .map(|carrier| resolved_fdm_multilayer_airbox_field(snapshot, quantity_id, n_comp, carrier))
        .transpose()?;

    let session_id = snapshot.session.session_id.clone();
    let transport_field = resolve_transport_spatial_field(snapshot, quantity_id)?;
    let gen_id = domain_generation_id(snapshot);
    let gen_revision = domain_generation_revision(snapshot);
    let requested_snapshot_id = query
        .snapshot_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty());

    // Collect raw values under the lock, then drop the lock before any heavy work
    let transport_field_values = || {
        transport_field.as_ref().map(|field| {
            let grid = field.source_grid.unwrap_or([
                (field.values.len() / field.component_count) as u32,
                1,
                1,
            ]);
            (field.values.clone(), grid, field.clone())
        })
    };
    let raw_values_opt: Option<(Vec<f64>, [u32; 3], Option<ResolvedSpatialField<'_>>)> =
        if multilayer_airbox_scope && airbox_carrier.is_none() {
            None
        } else if let Some(field) = airbox_field.as_ref() {
            let SpatialFieldCarrier::FdmAirboxCells { cells, .. } = &field.carrier else {
                return Err(ApiError::internal(
                    "resolved multilayer Airbox field has a non-Airbox carrier",
                ));
            };
            Some((field.values.clone(), *cells, Some(field.clone())))
        } else if let Some(snapshot_id) = requested_snapshot_id {
            if quantity_id != "m" {
                return Err(ApiError::bad_request(format!(
                    "persisted hysteresis snapshot '{snapshot_id}' is only available for magnetization"
                )));
            }
            validate_hysteresis_snapshot_stage_scope(
                state,
                query.stage_id.as_deref(),
                snapshot_id,
            )
            .await?;
            let (values, grid) = persisted_hysteresis_magnetization_values(snapshot, snapshot_id)?;
            let resolved = resolve_spatial_field_from_values(
                snapshot,
                quantity_id,
                n_comp,
                values.clone(),
                Some(grid),
                SpatialFieldSourceKind::Persisted,
                field_quantity_revision(snapshot, quantity_id),
                Some(format!("hysteresis:{snapshot_id}")),
                snapshot_field_provenance(snapshot),
            )?;
            Some((values, grid, Some(resolved)))
        } else {
            transport_field_values()
                .map(|(values, grid, resolved)| (values, grid, Some(resolved)))
                .or_else(|| {
                    resolved_current_field_values(snapshot, quantity_id, n_comp)
                        .map(|(field, grid, _freshness)| (field.values.clone(), grid, Some(field)))
                })
        };
    let has_qualified_latest = snapshot.latest_fields.get(quantity_id).is_some_and(|value| {
        latest_field_source_is_qualified(snapshot, quantity_id, value)
    });
    let has_qualified_preview = snapshot
        .preview_cache
        .get(quantity_id)
        .is_some_and(|field| preview_field_source_is_qualified(snapshot, field));
    let has_field_source = airbox_field.is_some()
        || (!multilayer_airbox_scope
            && (has_qualified_latest || has_qualified_preview || transport_field.is_some()))
        || (quantity_id == "m" && live_magnetization_available(snapshot));

    if raw_values_opt.is_none() {
        validate_pending_field_vector_scope(
            query,
            snapshot,
            workspace_selection.as_ref(),
            quantity_id,
        )?;
        let pending_carrier_revision = {
            let scope_kind = query
                .scope_kind
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty() && *value != "full");
            if scope_kind.is_none() {
                field_vector_carrier_revision(snapshot, None, None)
            } else {
                None
            }
        };
        if !(multilayer_airbox_scope && airbox_carrier.is_none()) {
            validate_field_vector_carrier_precondition(query, pending_carrier_revision)?;
        }
    }

    let (raw_values, grid, resolved_field) = match raw_values_opt {
        Some(values) => values,
        None => {
            if invalid_current_field_source_is_present(snapshot, quantity_id, n_comp) {
                return Err(ApiError::not_found(format!(
                    "field '{}' has no valid current value source",
                    quantity_id
                )));
            }
            let materializer_pending =
                materializer_status(snapshot, quantity_id).is_some_and(|status| {
                    status.state == fullmag_runner::LiveFieldMaterializationState::Pending
                });
            let active_command_id = active_compute_fields_command_id_for_pending_quantity(
                state,
                snapshot,
                query,
                quantity_id,
            )
            .await;
            let live_run_pending = active_run_field_request_pending(
                snapshot,
                requested_snapshot_id,
                quantity_id,
            ) && !(quantity_id == "m" && invalid_live_magnetization_is_present(snapshot));
            if materializer_pending {
                let generation_id = domain_generation_id(snapshot);
                return Ok(pending_field_vector_response(
                    query,
                    quantity_id,
                    generation_id,
                    "field_materialization_pending",
                    active_command_id,
                )
                .await);
            }
            if active_command_id.is_some() {
                let generation_id = domain_generation_id(snapshot);
                return Ok(pending_field_vector_response(
                    query,
                    quantity_id,
                    generation_id,
                    "field_materialization_pending",
                    active_command_id,
                )
                .await);
            }
            if live_run_pending {
                let generation_id = domain_generation_id(snapshot);
                return Ok(pending_field_vector_response(
                    query,
                    quantity_id,
                    generation_id,
                    "field_materialization_pending",
                    None,
                )
                .await);
            }
            if !has_field_source || multilayer_airbox_scope {
                return Ok(StatusCode::NO_CONTENT.into_response());
            }
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
    };
    let field_revision = airbox_field
        .as_ref()
        .or(resolved_field.as_ref())
        .map(|field| field.quantity_revision)
        .unwrap_or_else(|| field_quantity_revision(snapshot, quantity_id));
    let raw_point_count = if n_comp > 0 {
        raw_values.len() / n_comp
    } else {
        raw_values.len()
    };
    let resolved_scope = resolve_field_scope(
        query,
        snapshot,
        workspace_selection.as_ref(),
        raw_point_count,
        quantity_id,
        resolved_field.as_ref(),
    )?;
    let carrier_revision =
        field_vector_carrier_revision(snapshot, resolved_scope.as_ref(), airbox_field.as_ref());
    validate_field_vector_carrier_precondition(query, carrier_revision)?;
    let sample_limit = resolve_field_vector_sample_limit(
        query,
        resolved_scope.as_ref(),
        is_fdm_snapshot(snapshot),
    )?;
    let resolved_scope = resolved_scope.map(|scope| sample_field_scope(scope, sample_limit));
    let topology_hash = if is_fdm_snapshot(snapshot) {
        resolved_scope
            .as_ref()
            .and_then(|scope| scope.carrier_hash.clone())
            .or_else(|| {
                sample_limit.and_then(|_| {
                    let field_carrier_hash = resolved_field.as_ref().and_then(|field| match &field
                        .carrier
                    {
                        SpatialFieldCarrier::FdmCells {
                            grid_fingerprint: Some(hash),
                            ..
                        }
                        | SpatialFieldCarrier::FdmAirboxCells {
                            carrier_fingerprint: hash,
                            ..
                        }
                        | SpatialFieldCarrier::FdmNativeLayerCells {
                            carrier_fingerprint: hash,
                            ..
                        } => Some(hash.as_str()),
                        _ => None,
                    });
                    field_carrier_hash
                        .or_else(|| fdm_grid_fingerprint(snapshot))
                        .map(|hash| {
                            hash.strip_prefix("sha256:")
                                .map_or_else(|| format!("sha256:{hash}"), str::to_string)
                        })
                })
            })
    } else {
        snapshot
            .fem_mesh
            .as_ref()
            .map(|mesh| mesh.topology_fingerprint().to_owned())
    };
    let topology_hash_bytes = topology_hash
        .as_deref()
        .map(mesh_topology_hash_bytes)
        .transpose()?;
    let topology_revision = if let Some(field) = airbox_field.as_ref() {
        field.mesh_or_grid_revision
    } else if is_fdm_snapshot(snapshot) {
        gen_revision
    } else {
        snapshot.mesh_revision
    };
    let scoped_node_indices = resolved_scope
        .as_ref()
        .map(|scope| scope.node_indices.clone());
    let unscoped_node_mapping = if resolved_scope.is_none() {
        match resolved_field.as_ref().map(|field| &field.carrier) {
            Some(SpatialFieldCarrier::FemNodes {
                mapping: EntityMapping::ExplicitLocalToGlobal(indices),
                ..
            }) => Some(indices.clone()),
            _ => None,
        }
    } else {
        None
    };

    drop(guard);

    let scope_token = resolved_scope
        .as_ref()
        .map(ResolvedFieldScope::cache_token)
        .unwrap_or_else(|| "full-domain".to_string());
    let sample_token = field_vector_sample_cache_token(sample_limit);
    let geometry_scope_token = query
        .geometry_scope
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != "full")
        .map(|value| format!(":geometry_scope={value}"))
        .unwrap_or_default();
    let snapshot_token = requested_snapshot_id
        .map(|snapshot_id| format!(":snapshot={snapshot_id}"))
        .unwrap_or_default();
    let observation_token = authored_frame_id
        .as_deref()
        .map(|id| format!(":observation={id}"))
        .unwrap_or_default();
    let topology_etag_token = topology_hash
        .as_ref()
        .map(|hash| format!(":topology_revision={topology_revision}:topology_hash={hash}"))
        .unwrap_or_default();
    let scoped_grid = resolved_scope
        .as_ref()
        .map(|scope| {
            scope
                .grid
                .unwrap_or([scope.node_indices.len() as u32, 1, 1])
        })
        .unwrap_or(grid);
    let (raw_values, scoped_grid, sampled_node_indices) = if resolved_scope.is_some() {
        (
            apply_field_scope(raw_values, grid, n_comp, resolved_scope.as_ref()),
            scoped_grid,
            None,
        )
    } else {
        sample_unscoped_field_values(raw_values, scoped_grid, n_comp, sample_limit)
    };
    // Sampling addresses the compact value array. FMVP identities must still
    // address the global mesh, including when the whole compact field is read.
    let field_node_indices = match unscoped_node_mapping {
        Some(mapping) => Some(match sampled_node_indices {
            Some(indices) => indices
                .into_iter()
                .map(|index| {
                    mapping
                        .get(index)
                        .map(|global| *global as usize)
                        .ok_or_else(|| {
                            ApiError::conflict("sampled field index exceeds its FEM node mapping")
                        })
                })
                .collect::<Result<Vec<_>, ApiError>>()?,
            None => mapping.into_iter().map(|index| index as usize).collect(),
        }),
        None => scoped_node_indices.or(sampled_node_indices),
    };
    let field_node_indices_u32 = field_node_indices
        .as_ref()
        .map(|node_indices| {
            node_indices
                .iter()
                .map(|index| {
                    u32::try_from(*index).map_err(|_| {
                        ApiError::internal(format!(
                            "field node index {index} exceeds u32 payload capacity"
                        ))
                    })
                })
                .collect::<Result<Vec<_>, ApiError>>()
        })
        .transpose()?;
    let field_indexing = topology_hash
        .as_ref()
        .map(|_| match field_node_indices_u32.as_ref() {
            Some(_) if sample_limit.is_some() => FieldVectorIndexing::SampledNodeIndices,
            Some(_) => FieldVectorIndexing::ExplicitNodeIndices,
            None => FieldVectorIndexing::FullDomain,
        });
    let is_mechanical_domain = quantity_spec(quantity_id)
        .is_some_and(|spec| spec.domain == fullmag_quantities::QuantityDomain::MechanicalDomain);
    let scope_kind_for_metadata = resolved_scope
        .as_ref()
        .map(|scope| scope.kind.as_str())
        .unwrap_or(if is_mechanical_domain {
            "mechanical_domain"
        } else {
            "full"
        });
    let scope_id_for_metadata = resolved_scope
        .as_ref()
        .and_then(|scope| scope.id.as_deref())
        .unwrap_or("");
    let node_indices_token = field_node_indices_cache_token(field_node_indices_u32.as_deref());
    let membership_token = if airbox_field.is_some() {
        format!(":airbox_membership=active_cells.v1:{node_indices_token}")
    } else if is_mechanical_domain {
        format!(":mechanical_domain_v5:{scope_kind_for_metadata}:{node_indices_token}")
    } else if resolved_scope.as_ref().is_some_and(|scope| scope.domain == ResolvedFieldScopeDomain::Conductive) {
        format!(":conductor_membership={node_indices_token}")
    } else {
        String::new()
    };
    let etag = crate::router_v2::handlers::shared::stable_strong_etag(&format!(
        "{}:{scope_token}{geometry_scope_token}{sample_token}{snapshot_token}{topology_etag_token}{membership_token}{observation_token}",
        component_etag_token(
            quantity_id,
            session_id.as_str(),
            field_revision,
            gen_revision,
            &component,
        )
    ));
    let topology_cache_token = topology_hash
        .as_ref()
        .map(|hash| {
            format!(
                ":topology_revision={topology_revision}:topology_hash={hash}:node_indices={node_indices_token}",
            )
        })
        .unwrap_or_default();

    // P4: check projection cache before doing heavy projection work
    let comp_key = match &component {
        ComponentSelection::Full => "full".to_string(),
        ComponentSelection::Magnitude => "magnitude".to_string(),
        ComponentSelection::Frobenius => "frobenius".to_string(),
        ComponentSelection::SpinFlow(spin) => format!("spin_flow_{}", ["x", "y", "z"][*spin]),
        ComponentSelection::Trace => "trace".to_string(),
        ComponentSelection::VonMises => "von_mises".to_string(),
        ComponentSelection::MagnitudeSquared => "magnitude_squared".to_string(),
        ComponentSelection::AbsIndex(i) => format!("abs_c{}", i),
        ComponentSelection::Index(i) => format!("c{}", i),
    };
    let cache_key = crate::quantity_data_plane::projection_cache_key(
        quantity_id,
        session_id.as_str(),
        field_revision,
        gen_revision,
        &format!("{comp_key}:{scope_token}{sample_token}{snapshot_token}{topology_cache_token}{membership_token}{observation_token}"),
    );
    {
        let mut proj_cache = state.quantity_data_plane.projection_cache.lock().await;
        if let Some(cached) = proj_cache.get(&cache_key) {
            let binary = cached.bytes.clone();
            drop(proj_cache);
            let (encoding_version, point_count, total_value_count) =
                field_vector_binary_header_counts(&binary);
            let mut resp = crate::router_v2::handlers::shared::conditional_binary_response(
                headers, &etag, binary,
            );
            insert_field_headers(
                &mut resp,
                quantity_id,
                &component,
                field_revision,
                &gen_id,
                point_count,
                total_value_count,
            );
            insert_field_vector_binary_headers(
                &mut resp,
                encoding_version,
                topology_hash.as_deref(),
                field_indexing,
                field_node_indices_u32.as_ref().map(Vec::len),
            );
            insert_field_vector_carrier_revision_header(&mut resp, carrier_revision);
            insert_scope_headers(&mut resp, resolved_scope.as_ref());
            if resolved_scope.is_none() && scope_kind_for_metadata == "mechanical_domain" {
                if let Ok(value) = HeaderValue::from_str("mechanical_domain") {
                    resp.headers_mut()
                        .insert(axum::http::HeaderName::from_static(HDR_SCOPE_KIND), value);
                }
            }
            insert_snapshot_header(&mut resp, requested_snapshot_id);
            insert_authored_vector_frame_header(&mut resp, authored_frame_id.as_deref());
            return Ok(resp);
        }
    }

    // Heavy work outside the lock
    let (out_n_comp, projected) = project_values(&raw_values, n_comp, &component)?;
    let point_count = if out_n_comp > 0 {
        projected.len() / out_n_comp
    } else {
        projected.len()
    };
    let value_count = projected.len();

    // Adjust grid for scalar output
    let out_grid = if out_n_comp == 1 && n_comp > 1 {
        [scoped_grid[0], scoped_grid[1], scoped_grid[2]]
    } else {
        scoped_grid
    };

    let (binary, encoding_version, response_indexing, response_node_index_count) =
        if is_mechanical_domain {
            if let (Some(topology_hash_bytes), Some(topology_hash)) =
                (topology_hash_bytes, topology_hash.as_deref())
            {
                let indexing = field_indexing.unwrap_or(FieldVectorIndexing::FullDomain);
                let metadata = FieldVectorBinaryMetadata {
                    domain_generation_id: if gen_id.is_empty() { "mechanical" } else { &gen_id },
                    mesh_topology_revision: topology_revision,
                    mesh_topology_hash: topology_hash_bytes,
                    scope_kind: scope_kind_for_metadata,
                    scope_id: scope_id_for_metadata,
                    indexing,
                    node_indices: field_node_indices_u32.as_deref().unwrap_or(&[]),
                };
                let binary = serialize_field_vector_binary_v5(
                    quantity_id,
                    out_n_comp,
                    out_grid,
                    &projected,
                    &metadata,
                    None,
                )
                .map_err(ApiError::internal)?;
                debug_assert!(!topology_hash.is_empty());
                (
                    binary,
                    5u8,
                    Some(indexing),
                    field_node_indices_u32.as_ref().map(Vec::len),
                )
            } else {
                let metadata = FieldVectorBinaryMetadata {
                    domain_generation_id: if gen_id.is_empty() { "mechanical" } else { &gen_id },
                    mesh_topology_revision: 0,
                    mesh_topology_hash: [0; 32],
                    scope_kind: scope_kind_for_metadata,
                    scope_id: scope_id_for_metadata,
                    indexing: FieldVectorIndexing::LegacyCountOnly,
                    node_indices: &[],
                };
                let binary = serialize_field_vector_binary_v5(
                    quantity_id,
                    out_n_comp,
                    out_grid,
                    &projected,
                    &metadata,
                    None,
                )
                .map_err(ApiError::internal)?;
                (
                    binary,
                    5u8,
                    Some(FieldVectorIndexing::LegacyCountOnly),
                    Some(0),
                )
            }
        } else if let (Some(topology_hash_bytes), Some(topology_hash)) =
            (topology_hash_bytes, topology_hash.as_deref())
        {
            let indexing = field_indexing.unwrap_or(FieldVectorIndexing::FullDomain);
            let metadata = FieldVectorBinaryMetadata {
                domain_generation_id: &gen_id,
                mesh_topology_revision: topology_revision,
                mesh_topology_hash: topology_hash_bytes,
                scope_kind: scope_kind_for_metadata,
                scope_id: scope_id_for_metadata,
                indexing,
                node_indices: field_node_indices_u32.as_deref().unwrap_or(&[]),
            };
            let binary = serialize_field_vector_binary_v3(
                quantity_id,
                out_n_comp,
                out_grid,
                &projected,
                &metadata,
            )
            .map_err(ApiError::internal)?;
            debug_assert!(!topology_hash.is_empty());
            (
                binary,
                3u8,
                field_indexing,
                field_node_indices_u32.as_ref().map(Vec::len),
            )
        } else {
            let binary =
                serialize_field_vector_binary_v2(quantity_id, out_n_comp, out_grid, &projected)
                    .map_err(ApiError::internal)?;
            (binary, 2u8, field_indexing, field_node_indices_u32.as_ref().map(Vec::len))
        };

    // P4: populate projection cache
    {
        let mut proj_cache = state.quantity_data_plane.projection_cache.lock().await;
        proj_cache.insert(cache_key, binary.clone(), etag.clone());
    }

    let mut resp =
        crate::router_v2::handlers::shared::conditional_binary_response(headers, &etag, binary);

    // Add informational headers (present on both 200 and 304)
    insert_field_headers(
        &mut resp,
        quantity_id,
        &component,
        field_revision,
        &gen_id,
        point_count,
        value_count,
    );
    insert_field_vector_binary_headers(
        &mut resp,
        encoding_version,
        topology_hash.as_deref(),
        response_indexing,
        response_node_index_count,
    );
    insert_field_vector_carrier_revision_header(&mut resp, carrier_revision);
    insert_scope_headers(&mut resp, resolved_scope.as_ref());
    if resolved_scope.is_none() && scope_kind_for_metadata == "mechanical_domain" {
        if let Ok(value) = HeaderValue::from_str("mechanical_domain") {
            resp.headers_mut()
                .insert(axum::http::HeaderName::from_static(HDR_SCOPE_KIND), value);
        }
    }
    insert_snapshot_header(&mut resp, requested_snapshot_id);
    insert_authored_vector_frame_header(&mut resp, authored_frame_id.as_deref());

    Ok(resp)
}

fn artifact_observation_frame(field: &ResolvedSpatialField<'_>, locator: &ArtifactFieldLocatorResource) -> AcceptedObservationFrameRef {
    AcceptedObservationFrameRef {
        observation_frame_id:format!("artifact-obs:{}:{}:{}:{}",locator.owner.session_epoch,locator.owner.run_id,
            locator.carrier_digest,field.quantity_revision),session_epoch:locator.owner.session_epoch.clone(),
        domain_generation_id:locator.carrier_digest.clone(),topology_revision:locator.carrier_revision.to_string(),
        source_step:0,source_time_seconds:None,authored_initial_state:None,
    }
}

fn artifact_field_vector_response(
    field: &ResolvedSpatialField<'_>, query: &FieldVectorQuery, headers: &HeaderMap,
) -> Result<axum::response::Response,ApiError> {
    let locator=super::inspection_field_provider::validate_scope(field,query.scope_kind.as_deref(),query.scope_id.as_deref(),
        query.expected_carrier_revision.as_deref(),query.owner_object_id.as_deref())?;
    if query.snapshot_id.is_some() || query.phase_rad.is_some() || query.geometry_scope.as_deref().is_some_and(|v|v!="full")
        || query.max_samples.is_some_and(|limit|limit==0 || u64::from(limit)<locator.sample_count) {
        return Err(ApiError::bad_request("inspection requires complete owned samples; history/complex/surface/subsample views are not available"));
    }
    if query.expected_generation_id.as_deref().is_some_and(|id|id!=locator.carrier_digest) {
        return Err(ApiError::conflict("inspection geometry generation changed"));
    }
    let SpatialFieldCarrier::ArtifactSamples(carrier)=&field.carrier else {return Err(ApiError::internal("artifact carrier mismatch"));};
    let component=parse_field_component(&field.quantity_id,query.component.as_deref(),field.component_count)?;
    let (n_comp,values)=project_values(&field.values,field.component_count,&component)?;
    let digest=mesh_topology_hash_bytes(&format!("sha256:{}", locator.carrier_digest))?;
    let metadata=crate::field_store::FieldVectorBinaryMetadataV6 {
        domain_generation_id:&locator.carrier_digest,carrier_revision:field.mesh_or_grid_revision,carrier_digest:digest,
        scope_kind:&locator.carrier_scope_kind,scope_id:locator.carrier_scope_id.as_deref().unwrap_or(""),indexing:locator.indexing,sample_identity:&carrier.sample_identity,
        source_id:&locator.owner.source_digest,source_revision:field.quantity_revision,field_generation_id:&locator.owner.content_digest,
    };
    let binary=crate::field_store::serialize_field_vector_binary_v6(&field.quantity_id,n_comp,&values,&metadata).map_err(ApiError::conflict)?;
    let etag=crate::router_v2::handlers::shared::stable_strong_etag(&format!("artifact-field-v6:{}:{}:{}:{}:{}",locator.owner.content_digest,
        locator.carrier_digest,field.quantity_revision,field.quantity_id,component_label(&component)));
    let mut response=crate::router_v2::handlers::shared::conditional_binary_response(headers,&etag,binary);
    insert_field_headers(&mut response,&field.quantity_id,&component,field.quantity_revision,&locator.carrier_digest,
        locator.sample_count as usize,values.len());
    if let Some(scope_id)=locator.carrier_scope_id.as_deref() {
        response.headers_mut().insert(HeaderName::from_static(HDR_SCOPE_ID),
            HeaderValue::from_str(scope_id).map_err(|_| ApiError::conflict("invalid artifact response header"))?);
    }
    for (name,value) in [(HDR_ENCODING,"FMVP;version=6".to_owned()),
        (HDR_SCOPE_KIND,locator.carrier_scope_kind),("x-fullmag-mesh-topology-hash",locator.carrier_digest.clone()),
        (HDR_FIELD_INDEXING,locator.indexing.as_str().to_owned()),
        ("x-fullmag-carrier-id",locator.carrier_id),("x-fullmag-carrier-revision",locator.carrier_revision.to_string()),
        ("x-fullmag-carrier-digest",locator.carrier_digest),("x-fullmag-source-kind","artifact_inspection".into()),
        ("x-fullmag-source-id",locator.owner.source_digest),("x-fullmag-source-revision",field.quantity_revision.to_string()),
        ("x-fullmag-field-generation-id",locator.owner.content_digest.clone()),("x-fullmag-field-generation",locator.owner.content_digest)] {
        response.headers_mut().insert(HeaderName::from_static(name),HeaderValue::from_str(&value).map_err(|_| ApiError::conflict("invalid artifact response header"))?);
    }
    Ok(response)
}

fn analysis_frequency_response_vector_response(
    snapshot: &SessionStateResponse,
    field_id: &str,
    query: &FieldVectorQuery,
    headers: &HeaderMap,
) -> Result<Option<axum::response::Response>, ApiError> {
    let Some(frequency_index) = parse_analysis_frequency_response_field_id(field_id) else {
        return Ok(None);
    };
    let artifact_dir = current_artifact_dir(snapshot)
        .ok_or_else(|| ApiError::not_found("no artifact directory for analysis field payload"))?;
    let generation = fullmag_runner::artifact_generation::capture(&artifact_dir).map_err(|error| {
        ApiError::internal(format!("invalid frequency-domain artifact generation: {error}"))
    })?;
    let frequency_point_path =
        response_frequency_point_path(&artifact_dir, frequency_index, generation.as_ref())?;
    let relative_path = if let Some(path) =
        response_field_payload_path_from_manifest(&artifact_dir, frequency_index, generation.as_ref())?
    {
        path
    } else if let Some(path) =
        response_field_payload_path_from_sweep(&artifact_dir, frequency_index, generation.as_ref())?
    {
        path
    } else if let Some(path) =
        response_field_payload_path_from_point_artifact(
            &artifact_dir,
            &frequency_point_path,
            generation.as_ref(),
        )?
    {
        path
    } else {
        format!(
            "response/field_payloads.zarr/frequency_{frequency_index:04}/vector_xyz_complex/0.0.0"
        )
    };
    let artifact_generation_id = validate_analysis_artifact_generation_precondition(
        query,
        generation.as_ref(),
        &relative_path,
    )?;
    crate::router_v2::handlers::analysis::frequency_domain::
        validate_frequency_domain_field_artifact_owner(snapshot, &relative_path, generation.as_ref())?;
    let metadata = response_field_data_plane_metadata_from_point_artifact(
        &artifact_dir,
        &frequency_point_path,
        generation.as_ref(),
    )?;
    let Some((bytes, member)) =
        crate::router_v2::handlers::analysis::results::read_frequency_domain_field_payload_in_generation(
            &artifact_dir,
            &relative_path,
            generation.as_ref(),
        )?
    else {
        return Err(ApiError::not_found(format!(
            "analysis frequency-response field payload is missing: {relative_path}"
        )));
    };
    let effective_view = query.view.as_deref().unwrap_or(&metadata.default_view);
    let effective_phase_rad = query.phase_rad.unwrap_or(metadata.default_phase_rad);
    validate_response_field_requested_view(
        &frequency_point_path,
        &metadata.available_views,
        Some(effective_view),
    )?;
    if let Some(payload_value_count) = metadata.payload_value_count {
        let expected_size = payload_value_count.checked_mul(8).ok_or_else(|| {
            ApiError::internal(format!(
                "frequency response field payload_value_count overflows byte size in '{}'",
                frequency_point_path
            ))
        })?;
        if bytes.len() as u64 != expected_size {
            return Err(ApiError::internal(format!(
                "analysis frequency-response field payload '{}' has {} bytes, expected {}",
                relative_path,
                bytes.len(),
                expected_size
            )));
        }
    }
    let mut values = decode_complex_f64_pairs_little_endian(&bytes)?;
    let raw_count = response_raw_count(&values, metadata.component_count)?;
    let display = (metadata.p2_response && super::bernstein_trace::requested(headers))
        .then_some(&mut values);
    let source_map = super::response_source_map::resolve_source_map(
        snapshot.fem_mesh.as_ref().map(|mesh| (&**mesh, mesh.topology_fingerprint())),
        &artifact_dir, &frequency_point_path, generation.as_ref(), raw_count, display,
    )?;
    let sampled = source_map.as_ref().is_some_and(|map| map.map_sha256.is_some());
    let (raw_values, n_comp, default_component) =
        if let Some(component_count) = metadata.component_count {
            analysis_complex_component_view_values(
                &values,
                component_count,
                Some(effective_view),
                Some(effective_phase_rad),
            )?
        } else {
            analysis_frequency_response_view_values(
                &values,
                Some(effective_view),
                Some(effective_phase_rad),
            )?
        };
    let component = parse_field_component(
        field_id,
        query.component.as_deref().or(default_component),
        n_comp,
    )?;
    let (out_n_comp, projected) = project_values(&raw_values, n_comp, &component)?;
    let point_count = raw_values.len() / n_comp;
    let exact_scope = source_map.map(|map| ResolvedFieldScope {
        domain: ResolvedFieldScopeDomain::Magnetic,
        kind: if sampled { super::bernstein_trace::SCOPE } else { "magnetic_only" }.into(),
        id: map.map_sha256,
        node_indices: map.indices.into_iter().map(|index| index as usize).collect(),
        value_indices: Vec::new(), grid: None, carrier_hash: None,
    });
    let point_count = exact_scope.as_ref().map_or(point_count, |scope| scope.node_indices.len());
    let (out_grid, projected) = response_display_trace(&projected, out_n_comp, point_count)?;
    let AnalysisFieldVectorBinary {
        bytes: binary,
        topology_hash,
        indexing,
        node_index_count,
    } = serialize_analysis_field_vector_binary(
        snapshot, field_id, out_n_comp, out_grid, projected, exact_scope.as_ref(),
    )?;
    let content_digest = crate::router_v2::handlers::analysis::frequency_domain::response_field_content_digest_from_bytes(
        &artifact_dir,
        &frequency_point_path,
        &relative_path,
        &bytes,
        generation.as_ref(),
    )?;
    let revision = sha256_hex_revision(
        content_digest.strip_prefix("sha256:").unwrap_or(&content_digest),
    )
    .ok_or_else(|| ApiError::internal("invalid frequency-response source content digest"))?;
    let etag = analysis_response_field_etag(
        field_id,
        &content_digest,
        effective_view,
        query
            .component
            .as_deref()
            .unwrap_or(default_component.unwrap_or("full")),
        effective_phase_rad,
        &binary,
    );
    let mut resp =
        crate::router_v2::handlers::shared::conditional_binary_response(headers, &etag, binary);
    insert_field_headers(
        &mut resp,
        field_id,
        &component,
        revision,
        &domain_generation_id(snapshot),
        point_count,
        projected.len(),
    );
    insert_field_vector_binary_headers(
        &mut resp,
        5,
        topology_hash.as_deref(),
        Some(indexing),
        node_index_count,
    );
    insert_artifact_generation_header(&mut resp, artifact_generation_id.as_deref());
    super::bernstein_trace::vary(resp.headers_mut(), sampled);
    if artifact_generation_id.is_some() != member.is_some() {
        return Err(ApiError::internal(
            "frequency-domain artifact generation membership was not preserved",
        ));
    }
    crate::router_v2::handlers::analysis::results::ensure_generation_capture_current(
        &artifact_dir,
        generation.as_ref(),
    )?;
    Ok(Some(resp))
}

#[test]
fn bernstein_rf_samples_complex_coefficients_before_amplitude_and_phase() {
    // All values are global XYZ pairs. Averaging amplitudes or angles first
    // would miss cancellation of the real part.
    let space = fullmag_runner::P2MagnetizationSpace {
        vertex_count: 2,
        edge_dofs: Vec::new(),
        edge_vertices: vec![[0, 1]],
        coordinates: Vec::new(),
        active: vec![true; 3],
        map_sha256: format!("sha256:{}", "a".repeat(64)),
    };
    let endpoint = [-1., 0., 0., 0., 0., 0.];
    let input = [endpoint, endpoint, [1., 2., 2., 0., 0., 0.]];
    let trace = super::bernstein_trace::sample_trace(
        &space, &[[0, 1]], 0..input.len(), |i| input[i],
    ).unwrap();
    let view = |kind| analysis_complex_component_view_values(
        &trace.values, 3, Some(kind), Some(std::f64::consts::FRAC_PI_2),
    ).unwrap().0;
    assert_eq!(&trace.values[12..], &[0., 1., 1., 0., 0., 0.]);
    assert_eq!(&view("amplitude")[6..], &[1., 1., 0.]);
    assert!((view("phase")[6] - std::f64::consts::FRAC_PI_2).abs() < 1e-14);
    assert!((view("phase_rotated_real")[6] + 1.).abs() < 1e-14);
}

fn response_raw_count(values: &[f64], component_count: Option<usize>) -> Result<usize, ApiError> {
    let count = component_count.unwrap_or(if values.len() % 6 == 0 { 3 } else { 1 });
    let stride = count.checked_mul(2).filter(|&n| n != 0 && values.len() % n == 0)
        .ok_or_else(|| ApiError::conflict("response_field_invalid_complex_stride"))?;
    Ok(values.len() / stride)
}

// Legacy P2 maps select the vertex prefix. The negotiated midpoint map
// already has exactly one row per display sample, in FMMT order.
fn response_display_trace(
    values: &[f64],
    components: usize,
    point_count: usize,
) -> Result<([u32; 3], &[f64]), ApiError> {
    let count = u32::try_from(point_count)
        .map_err(|_| ApiError::conflict("response_field_source_grid_overflow"))?;
    let extent = point_count.checked_mul(components)
        .ok_or_else(|| ApiError::conflict("response_field_source_extent_overflow"))?;
    let trace = values.get(..extent)
        .ok_or_else(|| ApiError::conflict("response_field_source_extent_mismatch"))?;
    Ok(([count, 1, 1], trace))
}

fn response_field_payload_path_from_manifest(
    artifact_dir: &std::path::Path,
    frequency_index: u32,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<Option<String>, ApiError> {
    let Some((manifest, _)) = crate::router_v2::handlers::analysis::results::
        read_result_artifact_snapshot_in_generation(
            artifact_dir,
            "frequency_domain/manifest.v1.json",
            generation,
        )?
    else {
        return Ok(None);
    };
    Ok(manifest
        .get("resources")
        .and_then(|resources| resources.get("response_field_resources"))
        .and_then(serde_json::Value::as_array)
        .and_then(|resources| {
            resources.iter().find_map(|resource| {
                let resource = resource.as_object()?;
                let index = resource.get("frequency_index")?.as_u64()?;
                if index == u64::from(frequency_index) {
                    resource
                        .get("payload_path")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string)
                } else {
                    None
                }
            })
        }))
}

fn response_field_payload_path_from_sweep(
    artifact_dir: &std::path::Path,
    frequency_index: u32,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<Option<String>, ApiError> {
    response_sweep_linked_path(
        artifact_dir,
        frequency_index,
        "response_field_payload_path",
        "response_field_payload_paths",
        generation,
    )
}

fn response_frequency_point_path_from_sweep(
    artifact_dir: &std::path::Path,
    frequency_index: u32,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<Option<String>, ApiError> {
    response_sweep_linked_path(
        artifact_dir,
        frequency_index,
        "frequency_point_artifact_path",
        "frequency_point_artifact_paths",
        generation,
    )
}

fn response_frequency_point_path(
    artifact_dir: &std::path::Path,
    frequency_index: u32,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<String, ApiError> {
    Ok(
        response_frequency_point_path_from_sweep(artifact_dir, frequency_index, generation)?
            .unwrap_or_else(|| format!("response/frequency_points/frequency_{frequency_index:04}.json")),
    )
}

fn response_field_payload_path_from_point_artifact(
    artifact_dir: &std::path::Path,
    frequency_point_artifact_path: &str,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<Option<String>, ApiError> {
    let Some((payload, _)) = crate::router_v2::handlers::analysis::results::
        read_result_artifact_snapshot_in_generation(
            artifact_dir,
            frequency_point_artifact_path,
            generation,
        )?
    else {
        return Ok(None);
    };
    payload
        .get("field_payload_path")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .map(Some)
        .ok_or_else(|| {
            ApiError::internal(format!(
                "missing required frequency response field_payload_path in '{}'",
                frequency_point_artifact_path
            ))
        })
}

pub(crate) struct AnalysisFieldVectorBinary {
    pub(crate) bytes: Vec<u8>,
    topology_hash: Option<String>,
    indexing: FieldVectorIndexing,
    node_index_count: Option<usize>,
}

fn serialize_analysis_field_vector_binary(
    snapshot: &SessionStateResponse,
    field_id: &str,
    out_n_comp: usize,
    out_grid: [u32; 3],
    projected: &[f64],
    scope: Option<&ResolvedFieldScope>,
) -> Result<AnalysisFieldVectorBinary, ApiError> {
    if out_n_comp == 0 {
        return Err(ApiError::internal(
            "analysis field vector cannot serialize zero components",
        ));
    }
    let domain_generation_id = domain_generation_id(snapshot);
    let point_count = projected.len() / out_n_comp;
    let Some(mesh) = snapshot.fem_mesh.as_ref() else {
        if scope.is_some() {
            return Err(ApiError::conflict(
                "analysis_field_node_mapping_unavailable: scoped fields require current mesh topology",
            ));
        }
        let metadata = FieldVectorBinaryMetadata {
            domain_generation_id: &domain_generation_id,
            mesh_topology_revision: 0,
            mesh_topology_hash: [0; 32],
            scope_kind: "full",
            scope_id: "",
            indexing: FieldVectorIndexing::LegacyCountOnly,
            node_indices: &[],
        };
        let bytes = serialize_field_vector_binary_v5(
            field_id, out_n_comp, out_grid, projected, &metadata, None,
        )
        .map_err(ApiError::internal)?;
        return Ok(AnalysisFieldVectorBinary {
            bytes,
            topology_hash: None,
            indexing: FieldVectorIndexing::LegacyCountOnly,
            node_index_count: Some(0),
        });
    };

    let full_node_count = mesh.nodes.len();
    let (node_indices, indexing) = if let Some(scope) = scope {
        if scope.node_indices.len() != point_count {
            return Err(ApiError::conflict(format!(
                "mode_field_object_coverage_incomplete: object scope has {} nodes but the scoped mode payload has {point_count} points",
                scope.node_indices.len()
            )));
        }
        let node_indices = scope
            .node_indices
            .iter()
            .map(|index| {
                u32::try_from(*index).map_err(|_| {
                    ApiError::internal(format!(
                        "analysis field node index {index} exceeds u32 payload capacity"
                    ))
                })
            })
            .collect::<Result<Vec<_>, ApiError>>()?;
        (node_indices, FieldVectorIndexing::ExplicitNodeIndices)
    } else if point_count == full_node_count {
        (Vec::new(), FieldVectorIndexing::FullDomain)
    } else {
        let indices = magnetic_node_index_set(mesh);
        if indices.len() != point_count {
            return Err(ApiError::conflict(format!(
                "analysis_field_node_mapping_unavailable: field has {point_count} points but current mesh cannot provide a matching node map"
            )));
        }
        let node_indices = indices
            .into_iter()
            .map(|index| {
                u32::try_from(index).map_err(|_| {
                    ApiError::internal(format!(
                        "analysis field node index {index} exceeds u32 payload capacity"
                    ))
                })
            })
            .collect::<Result<Vec<_>, ApiError>>()?;
        (node_indices, FieldVectorIndexing::ExplicitNodeIndices)
    };

    let topology_hash = mesh.topology_fingerprint().to_owned();
    let topology_hash_bytes = mesh_topology_hash_bytes(&topology_hash)?;
    let (scope_kind, scope_id) = match scope {
        Some(scope) => (scope.kind.as_str(), scope.id.as_deref().unwrap_or("")),
        None if indexing == FieldVectorIndexing::FullDomain => ("full", ""),
        None => ("magnetic_only", ""),
    };
    let metadata = FieldVectorBinaryMetadata {
        domain_generation_id: &domain_generation_id,
        mesh_topology_revision: snapshot.mesh_revision,
        mesh_topology_hash: topology_hash_bytes,
        scope_kind,
        scope_id,
        indexing,
        node_indices: &node_indices,
    };
    let bytes = serialize_field_vector_binary_v5(
        field_id, out_n_comp, out_grid, projected, &metadata, None,
    )
    .map_err(ApiError::internal)?;
    Ok(AnalysisFieldVectorBinary {
        bytes,
        topology_hash: Some(topology_hash),
        indexing,
        node_index_count: (indexing == FieldVectorIndexing::ExplicitNodeIndices)
            .then_some(node_indices.len()),
    })
}

struct ResponseFieldDataPlaneMetadata {
    payload_path: String,
    component_count: Option<usize>,
    payload_value_count: Option<u64>,
    available_views: Vec<String>,
    default_view: String,
    default_phase_rad: f64,
    source_mesh_identity: Option<EigenModeSourceMeshIdentity>,
    p2_response: bool,
    component_basis: Option<String>,
    object_coverage: Option<Vec<EigenModeObjectCoverage>>,
}

#[derive(Debug, Clone, Deserialize)]
struct EigenModeSourceMeshIdentity {
    mesh_generation_id: Option<String>,
    mesh_revision: Option<u64>,
    topology_fingerprint: String,
    indexing: String,
    node_count: u64,
}

#[derive(Debug, Clone, Deserialize)]
struct EigenModeObjectCoverage {
    object_id: String,
    point_count: u64,
}

fn default_frequency_domain_field_views() -> Vec<String> {
    vec![
        "complex".to_string(),
        "real".to_string(),
        "imag".to_string(),
        "abs".to_string(),
        "amplitude".to_string(),
        "phase".to_string(),
        "phase_rotated_real".to_string(),
    ]
}

fn response_sweep_linked_path(
    artifact_dir: &std::path::Path,
    frequency_index: u32,
    point_field: &str,
    list_field: &str,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<Option<String>, ApiError> {
    let Some((sweep, _)) = crate::router_v2::handlers::analysis::frequency_domain::
        read_preferred_response_sweep(artifact_dir, generation)?
    else {
        return Ok(None);
    };
    if let Some(path) = sweep
        .get("points")
        .and_then(serde_json::Value::as_array)
        .and_then(|points| {
            points.iter().find_map(|point| {
                let point = point.as_object()?;
                let index = point.get("frequency_index")?.as_u64()?;
                if index == u64::from(frequency_index) {
                    point
                        .get(point_field)
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string)
                } else {
                    None
                }
            })
        })
    {
        return Ok(Some(path));
    }
    Ok(sweep
        .get(list_field)
        .and_then(serde_json::Value::as_array)
        .and_then(|paths| paths.get(frequency_index as usize))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string))
}

fn response_field_data_plane_metadata_from_point_artifact(
    artifact_dir: &std::path::Path,
    relative_path: &str,
    generation: Option<&fullmag_runner::artifact_generation::GenerationCapture>,
) -> Result<ResponseFieldDataPlaneMetadata, ApiError> {
    let Some((point, _)) = crate::router_v2::handlers::analysis::results::
        read_result_artifact_snapshot_in_generation(artifact_dir, relative_path, generation)?
    else {
        if generation.is_some() {
            return Err(ApiError::conflict(
                "frequency_domain_artifact_generation_field_metadata_missing",
            ));
        }
        return Ok(ResponseFieldDataPlaneMetadata {
            payload_path: relative_path.to_string(),
            component_count: Some(3),
            payload_value_count: None,
            available_views: default_frequency_domain_field_views(),
            default_view: "complex".to_string(),
            default_phase_rad: 0.0,
            source_mesh_identity: None,
            p2_response: false,
            component_basis: None,
            object_coverage: None,
        });
    };
    let Some(component_count) = point
        .get("component_count")
        .and_then(serde_json::Value::as_u64)
    else {
        return Err(ApiError::internal(format!(
            "missing required frequency response field component_count in '{}'",
            relative_path
        )));
    };
    if component_count == 0 || component_count > 64 {
        return Err(ApiError::internal(format!(
            "invalid frequency response field component_count in '{}'",
            relative_path
        )));
    }
    let Some(complex_pair_count) = point
        .get("complex_pair_count")
        .and_then(serde_json::Value::as_u64)
    else {
        return Err(ApiError::internal(format!(
            "missing required frequency response field complex_pair_count in '{}'",
            relative_path
        )));
    };
    let Some(payload_value_count) = point
        .get("payload_value_count")
        .and_then(serde_json::Value::as_u64)
    else {
        return Err(ApiError::internal(format!(
            "missing required frequency response field payload_value_count in '{}'",
            relative_path
        )));
    };
    let Some(expected_payload_value_count) = complex_pair_count.checked_mul(2) else {
        return Err(ApiError::internal(format!(
            "frequency response field complex_pair_count overflows payload_value_count in '{}'",
            relative_path
        )));
    };
    if payload_value_count != expected_payload_value_count {
        return Err(ApiError::internal(format!(
            "invalid frequency response field payload_value_count in '{}'",
            relative_path
        )));
    }
    let available_views = validate_response_field_available_views(&point, relative_path)?;
    let default_view = validate_response_field_default_view(&point, relative_path)?;
    let default_phase_rad = validate_response_field_default_phase_rad(&point, relative_path)?;
    let compact = point.get("schema_version").and_then(serde_json::Value::as_str)
        == Some("fullmag.fem.driven_response_point.v1");
    let p2_response = compact && point.get("p2_map_sha256").is_some_and(|sha| !sha.is_null());
    Ok(ResponseFieldDataPlaneMetadata {
        payload_path: relative_path.to_string(),
        component_count: Some(component_count as usize),
        payload_value_count: Some(payload_value_count),
        available_views,
        default_view,
        default_phase_rad,
        p2_response,
        // A P2 point counts coefficients. Its source geometry and ordered
        // map are verified from the immutable descriptor, not Eigen metadata.
        source_mesh_identity: if p2_response {
            None
        } else if compact {
            Some(serde_json::from_value(serde_json::json!({
                "mesh_generation_id": point.get("source_mesh_generation_id"),
                "topology_fingerprint": point.get("source_mesh_topology_fingerprint"),
                "node_count": point.get("full_node_count"),
                "indexing": "full_domain_node_order",
            })).map_err(|e| ApiError::conflict(format!("response_field_source_mesh_identity_invalid: {e}")))?)
        } else {
            point.get("source_mesh_identity").cloned().map(serde_json::from_value).transpose()
                .map_err(|e| ApiError::conflict(format!("response_field_source_mesh_identity_invalid: {e}")))?
        },
        component_basis: point.get("component_basis").or_else(|| point.pointer("/field/component_basis"))
            .and_then(serde_json::Value::as_str).map(str::to_string),
        object_coverage: None,
    })
}

fn is_cartesian_eigen_vector(data: &ResponseFieldDataPlaneMetadata) -> bool {
    data.component_count == Some(3)
        && matches!(data.component_basis.as_deref(), Some("global_xyz" | "global_cartesian_xyz"))
}

fn eigen_magnetization_paths(sample: u32, mode: u32) -> [String; 4] {
    let pair = format!("sample_{sample:04}/mode_{mode:04}");
    [
        format!("eigen/mode_fields.zarr/{pair}/vector_xyz_complex/0.0.0"),
        format!("eigen/mode_fields/{pair}/vector.bin"),
        format!("eigen/mode_fields/{pair}.zarr/0.0.0"),
        format!("eigen/mode_fields/{pair}.field.zarr/0.0.0"),
    ]
}

/// The catalog and the field reader use the same metadata and payload selection. Inventory only
/// checks the vector's backed byte length; the data-plane read verifies its digest and contents.
pub(crate) fn has_stored_eigen_magnetization(
    source: &crate::modal_artifact_source::ModalArtifactSource,
    sample: u32,
    mode: u32,
) -> bool {
    let path = format!("eigen/modes/sample_{sample:04}/mode_{mode:04}.json");
    if !source.member_byte_length(&path).is_some_and(|size| {
        size <= crate::modal_artifact_source::MAX_MODAL_MANIFEST_CONTROL_BYTES
    }) {
        return false;
    }
    let Ok(data) = eigen_mode_data_plane_metadata_from_mode_artifact_in_source(source, sample, mode) else {
        return false;
    };
    let Some(mesh) = data.source_mesh_identity.as_ref() else { return false };
    let Some(values) = mesh.node_count.checked_mul(6).filter(|count| *count > 0) else { return false };
    is_cartesian_eigen_vector(&data) && mesh.indexing == "full_domain_node_order"
        && data.payload_value_count == Some(values)
        && values.checked_mul(8).is_some_and(|length| source.stored_member_length(&data.payload_path) == Some(length))
}

fn eigen_mode_data_plane_metadata_from_mode_artifact_in_source(
    source: &crate::modal_artifact_source::ModalArtifactSource,
    sample_index: u32,
    mode_index: u32,
) -> Result<ResponseFieldDataPlaneMetadata, ApiError> {
    let relative_path = format!("eigen/modes/sample_{sample_index:04}/mode_{mode_index:04}.json");
    let Some((mode, _)) = source.read_member_json(
        &relative_path,
        crate::router_v2::handlers::analysis::results::MAX_RESULT_ARTIFACT_BYTES,
    )? else {
        if eigen_magnetization_paths(sample_index, mode_index).iter().any(|path| source.contains_member(path)) {
            return Err(ApiError::internal(format!(
                "eigen mode field payload is present but metadata '{}' is missing",
                relative_path
            )));
        }
        return Err(ApiError::not_found(format!(
            "mode_field_not_saved: eigen mode sample_{sample_index:04}/mode_{mode_index:04} is spectrum-only (3D spatial field was not saved for this mode)"
        )));
    };
    if mode.get("sample_index").is_some_and(|value| value.as_u64() != Some(u64::from(sample_index)))
        || mode.get("raw_mode_index").or_else(|| mode.get("mode_index"))
            .is_some_and(|value| value.as_u64() != Some(u64::from(mode_index)))
    {
        return Err(ApiError::conflict(format!("eigen mode metadata identity differs from {relative_path}")));
    }
    let paths = eigen_magnetization_paths(sample_index, mode_index);
    if !paths.iter().any(|path| source.contains_member(path))
        && (mode.get("mode_field_available").and_then(serde_json::Value::as_bool) == Some(false)
            || mode.get("potential_payload_path").is_some())
    {
        return Err(ApiError::not_found(format!("mode_field_not_saved: no Cartesian eigenmode vector for {relative_path}")));
    }
    parse_eigen_mode_data_plane_metadata_from_json(mode, sample_index, mode_index, &relative_path, |path| {
        Ok(paths.iter().any(|vector| vector == path) && source.contains_member(path))
    })
}

fn parse_eigen_mode_data_plane_metadata_from_json(
    mode: serde_json::Value,
    sample_index: u32,
    mode_index: u32,
    relative_path: &str,
    mut is_present: impl FnMut(&str) -> Result<bool, ApiError>,
) -> Result<ResponseFieldDataPlaneMetadata, ApiError> {
    let Some(component_count) = mode
        .get("component_count")
        .and_then(serde_json::Value::as_u64)
    else {
        return Err(ApiError::internal(format!(
            "missing required eigen mode field component_count in '{}'",
            relative_path
        )));
    };
    if component_count == 0 || component_count > 64 {
        return Err(ApiError::internal(format!(
            "invalid eigen mode field component_count in '{}'",
            relative_path
        )));
    }
    let Some(complex_pair_count) = mode
        .get("complex_pair_count")
        .and_then(serde_json::Value::as_u64)
    else {
        return Err(ApiError::internal(format!(
            "missing required eigen mode field complex_pair_count in '{}'",
            relative_path
        )));
    };
    let Some(payload_value_count) = mode
        .get("payload_value_count")
        .and_then(serde_json::Value::as_u64)
    else {
        return Err(ApiError::internal(format!(
            "missing required eigen mode field payload_value_count in '{}'",
            relative_path
        )));
    };
    let Some(expected_payload_value_count) = complex_pair_count.checked_mul(2) else {
        return Err(ApiError::internal(format!(
            "eigen mode field complex_pair_count overflows payload_value_count in '{}'",
            relative_path
        )));
    };
    if payload_value_count != expected_payload_value_count {
        return Err(ApiError::internal(format!(
            "invalid eigen mode field payload_value_count in '{}'",
            relative_path
        )));
    }
    let available_views = validate_response_field_available_views(&mode, relative_path)?;
    let default_view = validate_response_field_default_view(&mode, relative_path)?;
    let default_phase_rad = validate_response_field_default_phase_rad(&mode, relative_path)?;
    let source_mesh_identity = mode
        .get("source_mesh_identity")
        .cloned()
        .ok_or_else(|| {
            ApiError::conflict(format!(
                "stale_eigen_mode_mesh: eigen mode metadata '{}' has no immutable source mesh identity",
                relative_path
            ))
        })
        .and_then(|value| {
            serde_json::from_value::<EigenModeSourceMeshIdentity>(value).map_err(|error| {
                ApiError::conflict(format!(
                    "stale_eigen_mode_mesh: eigen mode metadata '{}' has invalid source mesh identity: {}",
                    relative_path, error
                ))
            })
        })?;
    let component_basis = mode
        .get("component_basis")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let object_coverage = mode
        .get("object_coverage")
        .cloned()
        .map(serde_json::from_value::<Vec<EigenModeObjectCoverage>>)
        .transpose()
        .map_err(|error| {
            ApiError::internal(format!(
                "invalid eigen mode field object_coverage in '{}': {error}",
                relative_path
            ))
        })?;
    let mut payload_path = None;
    for field in ["zarr_chunk_path", "compatibility_binary_payload_path"] {
        if let Some(path) = mode.get(field).and_then(serde_json::Value::as_str) {
            if is_present(path)? {
                payload_path = Some(path.to_string());
                break;
            }
        }
    }
    let payload_path = match payload_path {
        Some(path) => path,
        None => {
            let legacy_path = format!(
                "eigen/mode_fields/sample_{sample_index:04}/mode_{mode_index:04}/vector.bin"
            );
            if is_present(&legacy_path)? {
                legacy_path
            } else if mode.get("zarr_chunk_path").is_some()
                || mode.get("compatibility_binary_payload_path").is_some()
            {
                return Err(ApiError::not_found(format!(
                    "analysis eigen mode field payload is missing for metadata: {relative_path}"
                )));
            } else {
                legacy_path
            }
        }
    };
    Ok(ResponseFieldDataPlaneMetadata {
        payload_path,
        component_count: Some(component_count as usize),
        payload_value_count: Some(payload_value_count),
        available_views,
        default_view,
        default_phase_rad,
        source_mesh_identity: Some(source_mesh_identity),
        p2_response: false,
        component_basis,
        object_coverage,
    })
}

fn validate_response_field_available_views(
    point: &serde_json::Value,
    relative_path: &str,
) -> Result<Vec<String>, ApiError> {
    let Some(available_views) = point
        .get("available_views")
        .and_then(serde_json::Value::as_array)
    else {
        return Err(ApiError::internal(format!(
            "missing required frequency response field available_views in '{}'",
            relative_path
        )));
    };
    if available_views.is_empty() || available_views.iter().any(|view| !view.is_string()) {
        return Err(ApiError::internal(format!(
            "invalid frequency response field available_views in '{}'",
            relative_path
        )));
    }
    for required_view in ["complex", "real", "imag", "phase", "phase_rotated_real"] {
        if !available_views
            .iter()
            .filter_map(serde_json::Value::as_str)
            .any(|view| view == required_view)
        {
            return Err(ApiError::internal(format!(
                "missing required frequency response field available view '{required_view}' in '{}'",
                relative_path
            )));
        }
    }
    if !available_views
        .iter()
        .filter_map(serde_json::Value::as_str)
        .any(|view| view == "abs" || view == "amplitude")
    {
        return Err(ApiError::internal(format!(
            "missing required frequency response field available view 'abs' or 'amplitude' in '{}'",
            relative_path
        )));
    }
    Ok(available_views
        .iter()
        .filter_map(serde_json::Value::as_str)
        .map(str::to_string)
        .collect())
}

fn validate_response_field_requested_view(
    relative_path: &str,
    available_views: &[String],
    requested_view: Option<&str>,
) -> Result<(), ApiError> {
    let requested_view = requested_view.unwrap_or("complex");
    let is_available = match requested_view {
        "complex" | "full" => available_views
            .iter()
            .any(|view| view == "complex" || view == "full"),
        "abs" | "amplitude" => available_views
            .iter()
            .any(|view| view == "abs" || view == "amplitude"),
        other => available_views.iter().any(|view| view == other),
    };
    if is_available {
        return Ok(());
    }
    Err(ApiError::bad_request(format!(
        "frequency-domain field view '{requested_view}' is not listed in available_views in '{}'",
        relative_path
    )))
}

fn validate_response_field_default_view(
    point: &serde_json::Value,
    relative_path: &str,
) -> Result<String, ApiError> {
    let Some(default_view) = point
        .get("default_view")
        .and_then(serde_json::Value::as_str)
    else {
        return Err(ApiError::internal(format!(
            "missing required frequency response field default_view in '{}'",
            relative_path
        )));
    };
    let default_is_available = point
        .get("available_views")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|views| {
            views
                .iter()
                .filter_map(serde_json::Value::as_str)
                .any(|view| view == default_view)
        });
    if !default_is_available {
        return Err(ApiError::internal(format!(
            "invalid frequency response field default_view '{default_view}' is not listed in available_views in '{}'",
            relative_path
        )));
    }
    Ok(default_view.to_string())
}

fn validate_response_field_default_phase_rad(
    point: &serde_json::Value,
    relative_path: &str,
) -> Result<f64, ApiError> {
    let Some(default_phase_rad) = point
        .get("default_phase_rad")
        .and_then(serde_json::Value::as_f64)
    else {
        return Err(ApiError::internal(format!(
            "missing required frequency response field default_phase_rad in '{}'",
            relative_path
        )));
    };
    if !default_phase_rad.is_finite() {
        return Err(ApiError::internal(format!(
            "invalid frequency response field default_phase_rad in '{}'",
            relative_path
        )));
    }
    Ok(default_phase_rad)
}

fn validate_eigen_mode_source_mesh_identity(
    snapshot: &SessionStateResponse,
    relative_path: &str,
    source: &EigenModeSourceMeshIdentity,
) -> Result<(), ApiError> {
    let mesh = snapshot.fem_mesh.as_ref().ok_or_else(|| {
        ApiError::conflict(format!(
            "mode_field_mesh_generation_mismatch: eigen mode metadata '{}' has no current FEM mesh for identity validation",
            relative_path
        ))
    })?;
    if source.indexing != "full_domain_node_order" {
        return Err(ApiError::conflict(format!(
            "mode_field_indexing_mismatch: eigen mode metadata '{}' uses unsupported source indexing '{}'",
            relative_path, source.indexing
        )));
    }
    let current_topology_fingerprint = mesh.topology_fingerprint().to_owned();
    if source.topology_fingerprint.is_empty()
        || source.topology_fingerprint != current_topology_fingerprint
    {
        return Err(ApiError::conflict(format!(
            "mode_field_mesh_topology_mismatch: eigen mode metadata '{}' topology fingerprint '{}' does not match current mesh '{}'",
            relative_path, source.topology_fingerprint, current_topology_fingerprint
        )));
    }
    if let Some(source_generation_id) = source.mesh_generation_id.as_deref() {
        if mesh.generation_id.as_deref() != Some(source_generation_id) {
            return Err(ApiError::conflict(format!(
                "mode_field_mesh_generation_mismatch: eigen mode metadata '{}' mesh generation '{}' does not match current mesh generation '{}'",
                relative_path,
                source_generation_id,
                mesh.generation_id.as_deref().unwrap_or("missing")
            )));
        }
    }
    if source
        .mesh_revision
        .is_some_and(|revision| revision != snapshot.mesh_revision)
    {
        return Err(ApiError::conflict(format!(
            "mode_field_revision_stale: eigen mode metadata '{}' mesh revision {:?} does not match current mesh revision {}",
            relative_path, source.mesh_revision, snapshot.mesh_revision
        )));
    }
    if usize::try_from(source.node_count).ok() != Some(mesh.nodes.len()) {
        return Err(ApiError::conflict(format!(
            "mode_field_mesh_topology_mismatch: eigen mode metadata '{}' source node count {} does not match current mesh node count {}",
            relative_path,
            source.node_count,
            mesh.nodes.len()
        )));
    }
    Ok(())
}

fn resolve_eigen_mode_scope(
    snapshot: &SessionStateResponse,
    field_id: &str,
    query: &FieldVectorQuery,
    raw_point_count: usize,
    object_coverage: Option<&[EigenModeObjectCoverage]>,
) -> Result<Option<ResolvedFieldScope>, ApiError> {
    let scope_kind = query
        .scope_kind
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("full");
    if scope_kind == "full" {
        return Ok(None);
    }
    if scope_kind != "object" {
        return Err(ApiError::bad_request(format!(
            "unsupported eigen mode field scope_kind '{scope_kind}'"
        )));
    }
    let object_id = required_scope_id(query, "object")?;
    let mesh = snapshot.fem_mesh.as_ref().ok_or_else(|| {
        ApiError::conflict(
            "mode_field_mesh_generation_mismatch: object-scoped eigen mode field requires current FEM mesh topology",
        )
    })?;
    let matches_nonmagnetic_part = mesh.mesh_parts.iter().any(|part| {
        part.role != "magnetic_object"
            && (object_ids_match(&part.id, object_id)
                || part
                    .object_id
                    .as_deref()
                    .is_some_and(|id| object_ids_match(id, object_id))
                || part
                    .geometry_id
                    .as_deref()
                    .is_some_and(|id| object_ids_match(id, object_id)))
    });
    let matches_air_segment = mesh.object_segments.iter().any(|segment| {
        segment.object_id == "__air__" && object_segment_ids_match(segment, object_id)
    });
    if matches_nonmagnetic_part || matches_air_segment {
        return Err(ApiError::unprocessable(format!(
            "mode_field_object_not_magnetic: object '{object_id}' is not a magnetic mode-field carrier"
        )));
    }
    let scope = resolve_field_scope(query, snapshot, None, raw_point_count, "m", None).map_err(
        |error| {
            if error.status == StatusCode::NOT_FOUND {
                ApiError::not_found(format!(
                    "mode_field_object_scope_missing: magnetic object scope '{object_id}' is not present in the current shared-domain mesh"
                ))
            } else {
                error
            }
        },
    )?;
    let scope = scope.ok_or_else(|| {
        ApiError::not_found(format!(
            "mode_field_object_scope_missing: magnetic object scope '{object_id}' did not resolve"
        ))
    })?;
    let coverage = object_coverage
        .and_then(|coverage| {
            coverage
                .iter()
                .find(|entry| object_ids_match(&entry.object_id, object_id))
        })
        .ok_or_else(|| {
            ApiError::conflict(format!(
                "mode_field_object_coverage_incomplete: eigen mode field '{field_id}' does not cover object '{object_id}'"
            ))
        })?;
    if usize::try_from(coverage.point_count).ok() != Some(scope.node_indices.len()) {
        return Err(ApiError::conflict(format!(
            "mode_field_object_coverage_incomplete: eigen mode field '{field_id}' declares {} points for object '{object_id}', current membership has {}",
            coverage.point_count,
            scope.node_indices.len()
        )));
    }
    Ok(Some(scope))
}

fn validate_frequency_domain_field_artifact_owner_in_source(
    snapshot: &SessionStateResponse,
    source: &crate::modal_artifact_source::ModalArtifactSource,
    relative_path: &str,
) -> Result<(), ApiError> {
    match source {
        crate::modal_artifact_source::ModalArtifactSource::LocalDirectory {
            generation, ..
        } => crate::router_v2::handlers::analysis::frequency_domain::
            validate_frequency_domain_field_artifact_owner(
                snapshot,
                relative_path,
                generation.as_ref(),
            ),
        crate::modal_artifact_source::ModalArtifactSource::CasManifest { manifest, .. } => {
            if !manifest.members.contains_key(relative_path) {
                return Err(ApiError::conflict(
                    "frequency_domain_artifact_generation_member_missing",
                ));
            }
            let active_run_id = snapshot
                .run
                .as_ref()
                .map(|run| run.run_id.as_str())
                .filter(|id| !id.trim().is_empty())
                .unwrap_or_else(|| snapshot.session.run_id.as_str());
            if manifest.owner.run_id != active_run_id
                || manifest.owner.session_id != snapshot.session.session_id
            {
                return Err(ApiError::conflict(
                    "frequency_domain_artifact_generation_owner_mismatch",
                ));
            }
            Ok(())
        }
    }
}

fn analysis_eigen_mode_vector_response(
    snapshot: &SessionStateResponse,
    field_id: &str,
    query: &FieldVectorQuery,
    headers: &HeaderMap,
) -> Result<Option<axum::response::Response>, ApiError> {
    let Some(_) = parse_analysis_eigen_mode_field_id(field_id) else {
        return Ok(None);
    };
    let artifact_dir = current_artifact_dir(snapshot)
        .ok_or_else(|| ApiError::not_found("no artifact directory for analysis field payload"))?;
    let source = crate::modal_artifact_source::ModalArtifactSource::from_local_root(artifact_dir)?;
    analysis_eigen_mode_vector_response_with_source(snapshot, &source, field_id, query, headers)
}

fn analysis_eigen_mode_vector_response_with_source(
    snapshot: &SessionStateResponse,
    source: &crate::modal_artifact_source::ModalArtifactSource,
    field_id: &str,
    query: &FieldVectorQuery,
    headers: &HeaderMap,
) -> Result<Option<axum::response::Response>, ApiError> {
    let Some((sample_index, mode_index)) = parse_analysis_eigen_mode_field_id(field_id) else {
        return Ok(None);
    };
    let metadata = eigen_mode_data_plane_metadata_from_mode_artifact_in_source(
        source,
        sample_index,
        mode_index,
    )?;
    let relative_path = metadata.payload_path.clone();
    let artifact_generation_id = validate_analysis_artifact_generation_precondition_in_source(
        query,
        source,
        &relative_path,
    )?;
    validate_frequency_domain_field_artifact_owner_in_source(snapshot, source, &relative_path)?;
    let source_mesh_identity = metadata.source_mesh_identity.as_ref().ok_or_else(|| {
        ApiError::conflict(format!(
            "mode_field_mesh_generation_mismatch: eigen mode payload '{}' has no immutable source mesh identity",
            relative_path
        ))
    })?;
    validate_eigen_mode_source_mesh_identity(snapshot, &relative_path, source_mesh_identity)?;
    if !is_cartesian_eigen_vector(&metadata) {
        return Err(ApiError::unprocessable(format!(
            "mode_field_basis_unsupported: eigen mode field '{}' must publish a three-component global Cartesian basis",
            relative_path
        )));
    }
    let expected_bytes = metadata
        .payload_value_count
        .and_then(|count| count.checked_mul(8));
    let Some((bytes, _member)) = source.read_field_payload(&relative_path, expected_bytes)? else {
        return Err(ApiError::not_found(format!(
            "analysis eigen mode field payload is missing: {relative_path}"
        )));
    };
    if let Some(payload_value_count) = metadata.payload_value_count {
        let expected_size = payload_value_count.checked_mul(8).ok_or_else(|| {
            ApiError::internal(format!(
                "eigen mode field payload_value_count overflows byte size in '{}'",
                relative_path
            ))
        })?;
        if bytes.len() as u64 != expected_size {
            return Err(ApiError::internal(format!(
                "analysis eigen mode field payload '{}' has {} bytes, expected {}",
                relative_path,
                bytes.len(),
                expected_size
            )));
        }
    }
    let values = decode_complex_f64_pairs_little_endian(&bytes)?;
    let effective_view = query.view.as_deref().unwrap_or(&metadata.default_view);
    let effective_phase_rad = query.phase_rad.unwrap_or(metadata.default_phase_rad);
    validate_response_field_requested_view(
        &relative_path,
        &metadata.available_views,
        Some(effective_view),
    )?;
    let (raw_values, n_comp, default_component) = analysis_complex_component_view_values(
        &values,
        metadata.component_count.unwrap_or(3),
        Some(effective_view),
        Some(effective_phase_rad),
    )?;
    let component = parse_field_component(
        field_id,
        query.component.as_deref().or(default_component),
        n_comp,
    )?;
    let (out_n_comp, projected) = project_values(&raw_values, n_comp, &component)?;
    let point_count = raw_values.len() / n_comp;
    if u64::try_from(point_count).ok() != Some(source_mesh_identity.node_count) {
        return Err(ApiError::conflict(format!(
            "mode_field_mesh_topology_mismatch: eigen mode payload '{}' point count {} does not match its source mesh node count {}",
            relative_path, point_count, source_mesh_identity.node_count
        )));
    }
    let resolved_scope = resolve_eigen_mode_scope(
        snapshot,
        field_id,
        query,
        point_count,
        metadata.object_coverage.as_deref(),
    )?;
    let projected = apply_field_scope(
        projected,
        [point_count as u32, 1, 1],
        out_n_comp,
        resolved_scope.as_ref(),
    );
    let scoped_point_count = if out_n_comp > 0 {
        projected.len() / out_n_comp
    } else {
        projected.len()
    };
    let out_grid = [scoped_point_count as u32, 1, 1];
    let AnalysisFieldVectorBinary {
        bytes: binary,
        topology_hash,
        indexing,
        node_index_count,
    } = serialize_analysis_field_vector_binary(
        snapshot,
        field_id,
        out_n_comp,
        out_grid,
        &projected,
        resolved_scope.as_ref(),
    )?;
    let revision = analysis_payload_revision(
        snapshot,
        &relative_path,
        bytes.len(),
        artifact_generation_id.as_deref(),
    );
    let scope_token = resolved_scope
        .as_ref()
        .map(ResolvedFieldScope::cache_token)
        .unwrap_or_else(|| "full-domain".to_string());
    let node_indices_token = resolved_scope
        .as_ref()
        .map(|scope| {
            let indices = scope
                .node_indices
                .iter()
                .map(|index| u32::try_from(*index))
                .collect::<Result<Vec<_>, _>>()
                .unwrap_or_default();
            field_node_indices_cache_token(Some(&indices))
        })
        .unwrap_or_else(|| "none".to_string());
    let etag = crate::router_v2::handlers::shared::stable_strong_etag(&format!(
        "fmvp5:{field_id}:{revision}:{}:{}:{}:{scope_token}:{node_indices_token}:{:x}",
        effective_view,
        query
            .component
            .as_deref()
            .unwrap_or(default_component.unwrap_or("full")),
        effective_phase_rad,
        Sha256::digest(&binary)
    ));
    let mut resp =
        crate::router_v2::handlers::shared::conditional_binary_response(headers, &etag, binary);
    insert_field_headers(
        &mut resp,
        field_id,
        &component,
        revision,
        &domain_generation_id(snapshot),
        scoped_point_count,
        projected.len(),
    );
    insert_field_vector_binary_headers(
        &mut resp,
        5,
        topology_hash.as_deref(),
        Some(indexing),
        node_index_count,
    );
    insert_scope_headers(&mut resp, resolved_scope.as_ref());
    insert_artifact_generation_header(&mut resp, artifact_generation_id.as_deref());
    if artifact_generation_id.is_some() != source.generation_id().is_some() {
        return Err(ApiError::internal(
            "frequency-domain artifact generation membership was not preserved",
        ));
    }
    source.ensure_current(artifact_generation_id.as_deref())?;
    Ok(Some(resp))
}

// ============================================================================
// Sessionless Run/Folder-Scoped FMVP v5 & FMMT v2 Helpers
// ============================================================================

#[derive(Debug, Clone)]
pub(crate) struct RunScopedFemMesh {
    pub payload: FemMeshPayload,
    pub mesh_revision: u64,
    pub topology_fingerprint: String,
}

fn try_parse_fem_mesh_bytes(bytes: &[u8]) -> Option<FemMeshPayload> {
    if let Ok(mesh) = serde_json::from_slice::<FemMeshPayload>(bytes) {
        return Some(mesh);
    }
    if let Ok(mesh_ir) = serde_json::from_slice::<fullmag_ir::MeshIR>(bytes) {
        return Some(FemMeshPayload::from_geometry_only_domain_mesh(
            &mesh_ir,
            &[],
            &[],
            None,
        ));
    }
    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) {
        if let Some(mesh) = crate::quantities::extract_fem_mesh_from_metadata(
            &crate::shared_json::SharedJson::from(value),
        ) {
            return Some(mesh);
        }
    }
    None
}

fn try_parse_fem_mesh_json(path: &std::path::Path) -> Result<Option<FemMeshPayload>, ApiError> {
    if !path.is_file() {
        return Ok(None);
    }
    let bytes = std::fs::read(path).map_err(|error| {
        ApiError::internal(format!("failed to read run mesh '{}': {error}", path.display()))
    })?;
    Ok(try_parse_fem_mesh_bytes(&bytes))
}

fn generation_fem_mesh_cache(
) -> &'static std::sync::Mutex<std::collections::VecDeque<(std::path::PathBuf, String, RunScopedFemMesh)>>
{
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::VecDeque<(std::path::PathBuf, String, RunScopedFemMesh)>>,
    > = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::VecDeque::with_capacity(4)))
}

/// Maximum allowed byte length when reading FEM mesh JSON from CAS (256 MiB, covering 41k+ node meshes).
pub(crate) const MAX_CAS_FEM_MESH_JSON_BYTES: u64 = 256 * 1024 * 1024;

/// Load a FEM mesh directly from a run/folder directory without touching any active live session.
pub(crate) fn load_run_scoped_fem_mesh_from_source(
    source: &crate::modal_artifact_source::ModalArtifactSource,
) -> Result<Option<RunScopedFemMesh>, ApiError> {
    match source {
        crate::modal_artifact_source::ModalArtifactSource::LocalDirectory { root, .. } => {
            load_run_scoped_fem_mesh(root)
        }
        crate::modal_artifact_source::ModalArtifactSource::CasManifest {
            manifest,
            local_fast_root,
            ..
        } => {
            let gen_id = manifest.generation_id.clone();
            let cache_dir = std::path::PathBuf::from(format!("cas://{}", manifest.owner.run_id));
            if let Ok(guard) = generation_fem_mesh_cache().lock() {
                if let Some((_, _, cached)) = guard
                    .iter()
                    .find(|(cached_dir, cached_id, _)| cached_dir == &cache_dir && cached_id == &gen_id)
                {
                    return Ok(Some(cached.clone()));
                }
            }
            const CAS_MESH_CANDIDATES: [&str; 7] = [
                "fem_mesh.json",
                "mesh.json",
                "mesh/fem_mesh.json",
                "mesh/shared_domain.json",
                "eigen/source_mesh.json",
                "execution_plan.json",
                "metadata.json",
            ];
            for rel in CAS_MESH_CANDIDATES {
                if let Some((bytes, _)) =
                    source.read_member_bytes(rel, MAX_CAS_FEM_MESH_JSON_BYTES)?
                {
                    if let Some(payload) = try_parse_fem_mesh_bytes(&bytes) {
                        let topology_fingerprint =
                            fullmag_runner::fem_mesh_topology_fingerprint(&payload);
                        let resolved = RunScopedFemMesh {
                            payload,
                            mesh_revision: 1,
                            topology_fingerprint,
                        };
                        if let Ok(mut guard) = generation_fem_mesh_cache().lock() {
                            if !guard.iter().any(|(cached_dir, cached_id, _)| {
                                cached_dir == &cache_dir && cached_id == &gen_id
                            }) {
                                if guard.len() >= 4 {
                                    guard.pop_front();
                                }
                                guard.push_back((cache_dir, gen_id, resolved.clone()));
                            }
                        }
                        return Ok(Some(resolved));
                    }
                }
            }
            if let Some(local_root) = local_fast_root {
                return load_run_scoped_fem_mesh(local_root);
            }
            Ok(None)
        }
    }
}

pub(crate) fn load_run_scoped_fem_mesh(
    artifact_dir: &std::path::Path,
) -> Result<Option<RunScopedFemMesh>, ApiError> {
    let mut search_dirs = vec![artifact_dir.to_path_buf()];
    if artifact_dir
        .file_name()
        .and_then(|v| v.to_str())
        .is_some_and(|name| name == "artifacts")
    {
        if let Some(parent) = artifact_dir.parent() {
            search_dirs.push(parent.to_path_buf());
        }
    }

    const MESH_CANDIDATES: [&str; 8] = [
        "fem_mesh.json",
        "mesh.json",
        "mesh/fem_mesh.json",
        "mesh/shared_domain.json",
        "eigen/source_mesh.json",
        "response/source_mesh.json",
        "execution_plan.json",
        "metadata.json",
    ];

    for dir in &search_dirs {
        for rel in MESH_CANDIDATES {
            let candidate = dir.join(rel);
            if let Some(payload) = try_parse_fem_mesh_json(&candidate)? {
                let topology_fingerprint = fullmag_runner::fem_mesh_topology_fingerprint(&payload);
                return Ok(Some(RunScopedFemMesh {
                    payload,
                    mesh_revision: 1,
                    topology_fingerprint,
                }));
            }
        }
        // Fallback to active frequency-domain generation metadata (e.g. live accepted modal worker output).
        if let Ok(Some(generation)) = fullmag_runner::artifact_generation::capture(dir) {
            let gen_id = generation.commit.generation_id.clone();
            if let Ok(guard) = generation_fem_mesh_cache().lock() {
                if let Some((_, _, cached)) = guard
                    .iter()
                    .find(|(cached_dir, cached_id, _)| cached_dir == dir && cached_id == &gen_id)
                {
                    return Ok(Some(cached.clone()));
                }
            }
            let payload = generation.read_member(dir, "metadata.json").ok()
                .and_then(|bytes| try_parse_fem_mesh_bytes(&bytes))
                .or_else(|| {
                    // Accepted driven response stores the source plan instead of metadata.json.
                    if !generation.is_immutable() || !generation.commit.content.members
                        .contains_key("response/magnetic_response_sweep.v3.json")
                    {
                        return None;
                    }
                    let bytes = generation.read_member_bounded(
                        dir, "input/plan.v1.json", MAX_CAS_FEM_MESH_JSON_BYTES,
                    ).ok()?;
                    let plan: fullmag_ir::FemFrequencyResponsePlanIR =
                        serde_json::from_slice(&bytes).ok()?;
                    Some(fullmag_runner::StageFemMeshAsset::build_from_fem_frequency_response_plan(
                        &plan,
                    ).payload)
                });
            if let Some(payload) = payload {
                let topology_fingerprint =
                    fullmag_runner::fem_mesh_topology_fingerprint(&payload);
                let resolved = RunScopedFemMesh {
                    payload,
                    mesh_revision: 1,
                    topology_fingerprint,
                };
                if let Ok(mut guard) = generation_fem_mesh_cache().lock() {
                    if !guard
                        .iter()
                        .any(|(cached_dir, cached_id, _)| cached_dir == dir && cached_id == &gen_id)
                    {
                        if guard.len() >= 4 {
                            guard.pop_front();
                        }
                        guard.push_back((dir.clone(), gen_id, resolved.clone()));
                    }
                }
                return Ok(Some(resolved));
            }
        }
        // Fallback to saved playback sidecar geometry (playback.json + geometry artifact).
        if dir.join("playback.json").is_file() {
            if let Ok(inspection) = fullmag_workspace_inspect::read_playback_with_geometry(dir) {
                if let Some(geometry) = inspection.fem_geometry {
                    let topology_fingerprint = geometry.mesh.topology_fingerprint_v6();
                    let payload =
                        crate::router_v2::handlers::persistence::solutions::saved_geometry::fem_mesh_payload(
                            geometry,
                            topology_fingerprint.clone(),
                        )?;
                    let resolved_fp = fullmag_runner::fem_mesh_topology_fingerprint(&payload);
                    return Ok(Some(RunScopedFemMesh {
                        payload,
                        mesh_revision: 1,
                        topology_fingerprint: resolved_fp,
                    }));
                }
            }
        }
    }

    Ok(None)
}

fn validate_eigen_mode_source_mesh_identity_against_run_mesh(
    run_mesh: &RunScopedFemMesh,
    relative_path: &str,
    source: &EigenModeSourceMeshIdentity,
) -> Result<(), ApiError> {
    if source.indexing != "full_domain_node_order" {
        return Err(ApiError::conflict(format!(
            "mode_field_indexing_mismatch: eigen mode metadata '{}' uses unsupported source indexing '{}'",
            relative_path, source.indexing
        )));
    }
    if source.topology_fingerprint.is_empty()
        || source.topology_fingerprint != run_mesh.topology_fingerprint
    {
        return Err(ApiError::conflict(format!(
            "mode_field_mesh_topology_mismatch: eigen mode metadata '{}' topology fingerprint '{}' does not match run mesh '{}'",
            relative_path, source.topology_fingerprint, run_mesh.topology_fingerprint
        )));
    }
    if let (Some(source_gen), Some(mesh_gen)) = (
        source.mesh_generation_id.as_deref(),
        run_mesh.payload.generation_id.as_deref(),
    ) {
        if source_gen != mesh_gen {
            return Err(ApiError::conflict(format!(
                "mode_field_mesh_generation_mismatch: eigen mode metadata '{}' mesh generation '{}' does not match run mesh generation '{}'",
                relative_path, source_gen, mesh_gen
            )));
        }
    }
    if usize::try_from(source.node_count).ok() != Some(run_mesh.payload.nodes.len()) {
        return Err(ApiError::conflict(format!(
            "mode_field_mesh_topology_mismatch: eigen mode metadata '{}' source node count {} does not match run mesh node count {}",
            relative_path,
            source.node_count,
            run_mesh.payload.nodes.len()
        )));
    }
    Ok(())
}

pub(crate) fn serialize_analysis_field_vector_binary_for_run_mesh(
    domain_generation_id: &str,
    run_mesh: Option<&RunScopedFemMesh>,
    field_id: &str,
    out_n_comp: usize,
    out_grid: [u32; 3],
    projected: &[f64],
    explicit_node_indices: Option<&[u32]>,
) -> Result<AnalysisFieldVectorBinary, ApiError> {
    serialize_run_mesh_samples(
        domain_generation_id, run_mesh, field_id, out_n_comp, out_grid, projected,
        explicit_node_indices, None,
    )
}

#[allow(clippy::too_many_arguments)]
fn serialize_run_mesh_samples(
    domain_generation_id: &str,
    run_mesh: Option<&RunScopedFemMesh>,
    field_id: &str,
    out_n_comp: usize,
    out_grid: [u32; 3],
    projected: &[f64],
    explicit_node_indices: Option<&[u32]>,
    display_digest: Option<&str>,
) -> Result<AnalysisFieldVectorBinary, ApiError> {
    if out_n_comp == 0 {
        return Err(ApiError::internal(
            "analysis field vector cannot serialize zero components",
        ));
    }
    let point_count = projected.len() / out_n_comp;
    let Some(run_mesh) = run_mesh else {
        let metadata = FieldVectorBinaryMetadata {
            domain_generation_id,
            mesh_topology_revision: 0,
            mesh_topology_hash: [0; 32],
            scope_kind: "full",
            scope_id: "",
            indexing: FieldVectorIndexing::LegacyCountOnly,
            node_indices: &[],
        };
        let bytes = serialize_field_vector_binary_v5(
            field_id, out_n_comp, out_grid, projected, &metadata, None,
        )
        .map_err(ApiError::internal)?;
        return Ok(AnalysisFieldVectorBinary {
            bytes,
            topology_hash: None,
            indexing: FieldVectorIndexing::LegacyCountOnly,
            node_index_count: Some(0),
        });
    };

    let full_node_count = run_mesh.payload.nodes.len();
    let (node_indices, indexing, scope_kind) = if let Some(explicit) = explicit_node_indices {
        if explicit.len() != point_count {
            return Err(ApiError::conflict(format!(
                "mode_field_object_coverage_incomplete: explicit scope has {} nodes but payload has {point_count} points",
                explicit.len()
            )));
        }
        (explicit.to_vec(), FieldVectorIndexing::ExplicitNodeIndices, "magnetic_only")
    } else if point_count == full_node_count {
        (Vec::new(), FieldVectorIndexing::FullDomain, "full")
    } else {
        let indices = magnetic_node_index_set(&run_mesh.payload);
        if indices.len() != point_count {
            return Err(ApiError::conflict(format!(
                "analysis_field_node_mapping_unavailable: field has {point_count} points but run mesh has {full_node_count} nodes ({} magnetic)",
                indices.len()
            )));
        }
        let converted = indices
            .into_iter()
            .map(|idx| {
                u32::try_from(idx).map_err(|_| {
                    ApiError::internal(format!(
                        "analysis field node index {idx} exceeds u32 payload capacity"
                    ))
                })
            })
            .collect::<Result<Vec<_>, ApiError>>()?;
        (converted, FieldVectorIndexing::ExplicitNodeIndices, "magnetic_only")
    };

    let topology_hash = run_mesh.topology_fingerprint.clone();
    let topology_hash_bytes = mesh_topology_hash_bytes(&topology_hash)?;
    let metadata = FieldVectorBinaryMetadata {
        domain_generation_id,
        mesh_topology_revision: run_mesh.mesh_revision,
        mesh_topology_hash: topology_hash_bytes,
        scope_kind: if display_digest.is_some() { super::bernstein_trace::SCOPE } else { scope_kind },
        scope_id: display_digest.unwrap_or(""),
        indexing,
        node_indices: &node_indices,
    };
    let bytes = serialize_field_vector_binary_v5(
        field_id, out_n_comp, out_grid, projected, &metadata, None,
    )
    .map_err(ApiError::internal)?;
    Ok(AnalysisFieldVectorBinary {
        bytes,
        topology_hash: Some(topology_hash),
        indexing,
        node_index_count: (indexing == FieldVectorIndexing::ExplicitNodeIndices)
            .then_some(node_indices.len()),
    })
}

fn load_run_scoped_plain_field_values(
    artifact_dir: &std::path::Path,
    quantity_id: &str,
    snapshot_id: Option<&str>,
    stage_id: Option<&str>,
) -> Result<(Vec<f64>, [u32; 3]), ApiError> {
    if let Some(snapshot_id) = snapshot_id.map(str::trim).filter(|s| !s.is_empty()) {
        if snapshot_id.contains('/')
            || snapshot_id.contains('\\')
            || snapshot_id == "."
            || snapshot_id == ".."
        {
            return Err(ApiError::bad_request(
                "snapshot_id must be a single path segment",
            ));
        }
        for search_dir in hysteresis_snapshot_search_dirs(artifact_dir, stage_id) {
            if let Some((values, grid)) =
                persisted_hysteresis_zarr_magnetization_values(&search_dir, snapshot_id)?
            {
                return Ok((values, grid));
            }
            let snap_path = search_dir
                .join("hysteresis_snapshots")
                .join(snapshot_id)
                .join("m.json");
            if snap_path.is_file() {
                let content = std::fs::read_to_string(&snap_path).map_err(|error| {
                    ApiError::internal(format!(
                        "failed to read hysteresis snapshot '{snapshot_id}': {error}"
                    ))
                })?;
                let raw: serde_json::Value = serde_json::from_str(&content).map_err(|error| {
                    ApiError::unprocessable(format!(
                        "failed to parse hysteresis snapshot '{snapshot_id}': {error}"
                    ))
                })?;
                let values = flatten_json_field_values(&raw);
                let point_count = values.len() / 3;
                let grid = json_field_grid(&raw).unwrap_or([point_count as u32, 1, 1]);
                return Ok((values, grid));
            }
        }
        return Err(ApiError::not_found(format!(
            "hysteresis snapshot '{snapshot_id}' was not found in run directory"
        )));
    }

    let canonical = canonical_quantity_id(quantity_id);
    let mut candidates = vec![
        artifact_dir.join("fields").join(canonical.as_ref()).join("latest.json"),
        artifact_dir.join("fields").join(format!("{canonical}.json")),
        artifact_dir.join(format!("{canonical}.json")),
    ];
    let step_dir = artifact_dir.join("fields").join(canonical.as_ref());
    if let Ok(entries) = std::fs::read_dir(&step_dir) {
        let mut step_files: Vec<std::path::PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension().and_then(|e| e.to_str()) == Some("json")
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("step_"))
            })
            .collect();
        step_files.sort();
        if let Some(latest) = step_files.pop() {
            candidates.insert(1, latest);
        }
    }

    for path in candidates {
        if path.is_file() {
            let content = std::fs::read_to_string(&path).map_err(|error| {
                ApiError::internal(format!("failed to read field '{}': {error}", path.display()))
            })?;
            let raw: serde_json::Value = serde_json::from_str(&content).map_err(|error| {
                ApiError::unprocessable(format!(
                    "failed to parse field '{}': {error}",
                    path.display()
                ))
            })?;
            let values = flatten_json_field_values(&raw);
            if values.is_empty() {
                continue;
            }
            let point_count = values.len() / 3;
            let grid = json_field_grid(&raw).unwrap_or([point_count as u32, 1, 1]);
            return Ok((values, grid));
        }
    }

    if let Some(field) = last_stage_store_vectors(artifact_dir, canonical.as_ref())? {
        return Ok(field);
    }
    if let Some(field) = last_hdf5_store_vectors(artifact_dir, canonical.as_ref())? {
        return Ok(field);
    }

    Err(ApiError::not_found(format!(
        "run-scoped field '{quantity_id}' was not found in '{}'",
        artifact_dir.display()
    )))
}

/// Vectors stored as x.., y.., z.. or already as x, y, z per point.
fn interleaved_vectors(stored: Vec<f64>, component_major: bool) -> Vec<f64> {
    if !component_major {
        return stored;
    }
    let points = stored.len() / 3;
    (0..points * 3)
        .map(|index| stored[(index % 3) * points + index / 3])
        .collect()
}

/// `.h5` files that the run left in its artifact directory, in name order.
fn hdf5_stores(artifact_dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut stores: Vec<std::path::PathBuf> = std::fs::read_dir(artifact_dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "h5"))
        .collect();
    stores.sort();
    stores
}

#[cfg(not(feature = "stage-autosave-hdf5"))]
fn last_hdf5_store_vectors(
    artifact_dir: &std::path::Path,
    _quantity: &str,
) -> Result<Option<(Vec<f64>, [u32; 3])>, ApiError> {
    if hdf5_stores(artifact_dir).is_empty() {
        return Ok(None);
    }
    Err(ApiError::with_status_and_code(
        axum::http::StatusCode::NOT_IMPLEMENTED,
        "hdf5_feature_disabled",
        "This run saved its fields in HDF5, but fullmag-api was built without the 'stage-autosave-hdf5' feature.",
    ))
}

/// The HDF5 counterpart of `last_stage_store_vectors`.
#[cfg(feature = "stage-autosave-hdf5")]
fn last_hdf5_store_vectors(
    artifact_dir: &std::path::Path,
    quantity: &str,
) -> Result<Option<(Vec<f64>, [u32; 3])>, ApiError> {
    for store in hdf5_stores(artifact_dir).into_iter().rev() {
        let failed = |error: hdf5::Error| {
            ApiError::internal(format!("failed to read '{}': {error}", store.display()))
        };
        let file = hdf5::File::open(&store).map_err(failed)?;
        if !file.link_exists("stages") {
            continue;
        }
        let stages = file.group("stages").map_err(failed)?;
        let mut names = stages.member_names().map_err(failed)?;
        // Stage groups start with their index, so the last one is the newest.
        names.sort();
        for name in names.into_iter().rev() {
            let Ok(dataset) = stages.dataset(&format!("{name}/fields/{quantity}")) else {
                continue;
            };
            let shape = dataset.shape();
            let component_major = match dataset
                .attr("storage_layout")
                .and_then(|attribute| attribute.read_scalar::<hdf5::types::VarLenUnicode>())
                .as_ref()
                .map(|layout| layout.as_str())
            {
                Ok("soa_component_major") => true,
                Ok("aos_interleaved") => false,
                // Older files do not say how the components are arranged.
                _ => continue,
            };
            let components = dataset
                .attr("component_count")
                .and_then(|attribute| attribute.read_scalar::<u64>());
            if shape.len() != 2
                || shape[0] == 0
                || shape[1] == 0
                || shape[1] % 3 != 0
                || !matches!(components, Ok(3))
            {
                continue;
            }
            let selection = hdf5::Selection::Hyperslab(hdf5::Hyperslab::from(vec![
                hdf5::SliceOrIndex::Index(shape[0] - 1),
                hdf5::SliceOrIndex::SliceTo {
                    start: 0,
                    step: 1,
                    end: shape[1],
                    block: 1,
                },
            ]));
            let stored = dataset
                .read_slice_1d::<f64, _>(selection)
                .map_err(failed)?
                .to_vec();
            let points = shape[1] / 3;
            let grid = dataset
                .attr("grid_cells")
                .and_then(|attribute| attribute.read_raw::<u64>())
                .ok()
                .filter(|cells| cells.len() == 3)
                .filter(|cells| cells.iter().product::<u64>() == points as u64)
                .map(|cells| [cells[0] as u32, cells[1] as u32, cells[2] as u32])
                .unwrap_or([points as u32, 1, 1]);
            return Ok(Some((interleaved_vectors(stored, component_major), grid)));
        }
    }
    Ok(None)
}

/// Last saved sample of a vector field in the primary store of the run
/// (`<target>.zarr/stages/<stage>/fields/<quantity>`), as interleaved x, y, z.
fn last_stage_store_vectors(
    artifact_dir: &std::path::Path,
    quantity: &str,
) -> Result<Option<(Vec<f64>, [u32; 3])>, ApiError> {
    let sorted = |dir: &std::path::Path| {
        let mut paths: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .collect();
        paths.sort();
        paths
    };
    let mut arrays = Vec::new();
    for store in sorted(artifact_dir) {
        if store.extension().is_some_and(|extension| extension == "zarr") {
            for stage in sorted(&store.join("stages")) {
                arrays.push(stage.join("fields").join(quantity));
            }
        }
    }
    let document = |path: std::path::PathBuf| -> Option<serde_json::Value> {
        serde_json::from_slice(&std::fs::read(path).ok()?).ok()
    };
    // Stage folders start with their index, so the last one is the newest.
    for array in arrays.into_iter().rev() {
        let (Some(meta), Some(attrs)) =
            (document(array.join(".zarray")), document(array.join(".zattrs")))
        else {
            continue;
        };
        let extent = |pointer: &str| {
            meta.pointer(pointer)
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| usize::try_from(value).ok())
                .unwrap_or(0)
        };
        let (samples, width) = (extent("/shape/0"), extent("/shape/1"));
        let chunk_rows = extent("/chunks/0");
        let component_major = match attrs["storage_layout"].as_str() {
            Some("soa_component_major") => true,
            Some("aos_interleaved") => false,
            // Older stores do not say how the components are arranged.
            _ => continue,
        };
        if samples == 0
            || width == 0
            || chunk_rows == 0
            || extent("/chunks/1") != width
            || width % 3 != 0
            || attrs["component_count"].as_u64() != Some(3)
            || meta["dtype"].as_str() != Some("<f8")
            || !meta["compressor"].is_null()
        {
            continue;
        }
        let sample = samples - 1;
        let path = array.join(format!("{}.0", sample / chunk_rows));
        let read = || -> std::io::Result<Vec<u8>> {
            use std::io::{Read, Seek, SeekFrom};
            let row_bytes = width * std::mem::size_of::<f64>();
            let mut file = std::fs::File::open(&path)?;
            file.seek(SeekFrom::Start(((sample % chunk_rows) * row_bytes) as u64))?;
            let mut bytes = vec![0_u8; row_bytes];
            file.read_exact(&mut bytes)?;
            Ok(bytes)
        };
        let stored: Vec<f64> = read()
            .map_err(|error| {
                ApiError::internal(format!("failed to read field '{}': {error}", path.display()))
            })?
            .chunks_exact(8)
            .map(|bytes| f64::from_le_bytes(bytes.try_into().expect("eight bytes")))
            .collect();
        let points = width / 3;
        let values = interleaved_vectors(stored, component_major);
        let grid = attrs
            .pointer("/provenance/layout/grid_cells")
            .and_then(|cells| serde_json::from_value::<[u32; 3]>(cells.clone()).ok())
            .filter(|cells| cells.iter().map(|n| *n as usize).product::<usize>() == points)
            .unwrap_or([points as u32, 1, 1]);
        return Ok(Some((values, grid)));
    }
    Ok(None)
}

/// Sessionless run/folder-scoped FMVP v5 binary vector encoder.
/// Validates mesh identity strictly against the *run's* FEM mesh (never an unrelated live session).
#[allow(dead_code)]
pub(crate) fn build_run_scoped_field_vector_response(
    artifact_dir: &std::path::Path,
    run_id: &str,
    field_id: &str,
    query: &crate::schemas::analysis_sessionless::RunScopedFieldQuery,
    headers: &HeaderMap,
) -> Result<axum::response::Response, ApiError> {
    build_run_scoped_field_vector_response_with_fallback_mesh(
        artifact_dir,
        run_id,
        field_id,
        query,
        headers,
        None,
    )
}

pub(crate) fn build_run_scoped_field_vector_response_with_fallback_mesh(
    artifact_dir: &std::path::Path,
    run_id: &str,
    field_id: &str,
    query: &crate::schemas::analysis_sessionless::RunScopedFieldQuery,
    headers: &HeaderMap,
    active_session_mesh_fallback: Option<RunScopedFemMesh>,
) -> Result<axum::response::Response, ApiError> {
    let source =
        crate::modal_artifact_source::ModalArtifactSource::from_local_root(artifact_dir.to_path_buf())?;
    build_run_scoped_field_vector_response_with_fallback_mesh_and_source(
        &source,
        run_id,
        field_id,
        query,
        headers,
        active_session_mesh_fallback,
    )
}

pub(crate) fn build_run_scoped_field_vector_response_with_fallback_mesh_and_source(
    source: &crate::modal_artifact_source::ModalArtifactSource,
    run_id: &str,
    field_id: &str,
    query: &crate::schemas::analysis_sessionless::RunScopedFieldQuery,
    headers: &HeaderMap,
    active_session_mesh_fallback: Option<RunScopedFemMesh>,
) -> Result<axum::response::Response, ApiError> {
    let run_mesh = match active_session_mesh_fallback {
        Some(mesh) => Some(mesh),
        None => load_run_scoped_fem_mesh_from_source(source)?,
    };
    let domain_gen = run_mesh
        .as_ref()
        .and_then(|m| m.payload.generation_id.clone())
        .or_else(|| source.generation_id().map(ToOwned::to_owned))
        .unwrap_or_else(|| format!("run:{run_id}"));

    if let Some((sample_index, mode_index)) = parse_analysis_eigen_mode_field_id(field_id) {
        if let Some(expected_stage) = query
            .stage_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let actual_stage = source
                .cas_manifest()
                .map(|m| m.owner.step_id.as_str())
                .or_else(|| {
                    source
                        .local_generation()
                        .and_then(|g| g.commit.content.producer.as_ref())
                        .map(|p| p.stage_id.as_str())
                });
            if let Some(actual) = actual_stage {
                if actual != expected_stage {
                    return Err(ApiError::conflict(format!(
                        "stale_stage_id: requested modal stage '{expected_stage}', resolved stage is '{actual}'"
                    )));
                }
            }
        }
        if let Some(expected_generation_id) = query
            .artifact_generation_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            match source.generation_id() {
                Some(actual) if actual == expected_generation_id => {}
                Some(actual) => {
                    return Err(ApiError::conflict(format!(
                        "stale_artifact_generation_id: expected '{expected_generation_id}', current generation is '{actual}'"
                    )));
                }
                None => {
                    return Err(ApiError::conflict(format!(
                        "stale_artifact_generation_id: expected '{expected_generation_id}', resolved modal source has no immutable generation id"
                    )));
                }
            }
        }
        let metadata = eigen_mode_data_plane_metadata_from_mode_artifact_in_source(
            source,
            sample_index,
            mode_index,
        )?;
        let relative_path = metadata.payload_path.clone();
        let source_mesh_identity = metadata.source_mesh_identity.as_ref().ok_or_else(|| {
            ApiError::conflict(format!(
                "mode_field_mesh_generation_mismatch: eigen mode payload '{relative_path}' has no immutable source mesh identity"
            ))
        })?;
        let Some(mesh) = run_mesh.as_ref() else {
            return Err(ApiError::conflict(format!(
                "mode_field_mesh_generation_mismatch: eigen mode metadata '{relative_path}' requires the run's FEM mesh for identity validation"
            )));
        };
        validate_eigen_mode_source_mesh_identity_against_run_mesh(
            mesh,
            &relative_path,
            source_mesh_identity,
        )?;
        if !is_cartesian_eigen_vector(&metadata) {
            return Err(ApiError::unprocessable(format!(
                "mode_field_basis_unsupported: eigen mode field '{relative_path}' must publish a three-component global Cartesian basis"
            )));
        }
        let expected_bytes = metadata
            .payload_value_count
            .and_then(|count| count.checked_mul(8));
        let Some((bytes, _member)) = source.read_field_payload(&relative_path, expected_bytes)?
        else {
            return Err(ApiError::not_found(format!(
                "analysis eigen mode field payload is missing: {relative_path}"
            )));
        };
        if let Some(payload_value_count) = metadata.payload_value_count {
            let expected_size = payload_value_count.checked_mul(8).ok_or_else(|| {
                ApiError::internal("eigen mode field payload_value_count overflows byte size")
            })?;
            if bytes.len() as u64 != expected_size {
                return Err(ApiError::internal(format!(
                    "analysis eigen mode field payload '{relative_path}' has {} bytes, expected {expected_size}",
                    bytes.len()
                )));
            }
        }
        let values = decode_complex_f64_pairs_little_endian(&bytes)?;
        let effective_view = query.view.as_deref().unwrap_or(&metadata.default_view);
        let effective_phase_rad = query.phase_rad.unwrap_or(metadata.default_phase_rad);
        validate_response_field_requested_view(
            &relative_path,
            &metadata.available_views,
            Some(effective_view),
        )?;
        let (raw_values, n_comp, default_component) = analysis_complex_component_view_values(
            &values,
            metadata.component_count.unwrap_or(3),
            Some(effective_view),
            Some(effective_phase_rad),
        )?;
        let component = parse_field_component(
            field_id,
            query.component.as_deref().or(default_component),
            n_comp,
        )?;
        let (out_n_comp, projected) = project_values(&raw_values, n_comp, &component)?;
        let point_count = raw_values.len() / n_comp;
        if u64::try_from(point_count).ok() != Some(source_mesh_identity.node_count) {
            return Err(ApiError::conflict(format!(
                "mode_field_mesh_topology_mismatch: eigen mode payload '{relative_path}' point count {point_count} does not match run mesh node count {}",
                source_mesh_identity.node_count
            )));
        }
        let out_grid = [point_count as u32, 1, 1];
        let encoded = serialize_analysis_field_vector_binary_for_run_mesh(
            &domain_gen,
            Some(mesh),
            field_id,
            out_n_comp,
            out_grid,
            &projected,
            None,
        )?;
        let digest_hex = format!("{:x}", Sha256::digest(&encoded.bytes));
        let revision = sha256_hex_revision(&digest_hex).unwrap_or(1);
        let etag = crate::router_v2::handlers::shared::stable_strong_etag(&format!(
            "run-fmvp5:{run_id}:{field_id}:{effective_view}:{effective_phase_rad}:{digest_hex}"
        ));
        let mut resp = crate::router_v2::handlers::shared::conditional_binary_response(
            headers,
            &etag,
            encoded.bytes,
        );
        insert_field_headers(
            &mut resp,
            field_id,
            &component,
            revision,
            &domain_gen,
            point_count,
            projected.len(),
        );
        insert_field_vector_binary_headers(
            &mut resp,
            5,
            encoded.topology_hash.as_deref(),
            Some(encoded.indexing),
            encoded.node_index_count,
        );
        insert_artifact_generation_header(&mut resp, source.generation_id());
        return Ok(resp);
    }

    let artifact_dir = source.local_root().ok_or_else(|| {
        ApiError::not_found(format!(
            "run_field_not_in_cas_manifest: field '{field_id}' requires local artifacts"
        ))
    })?;
    let generation = source.local_generation().cloned();

    if let Some(frequency_index) = parse_analysis_frequency_response_field_id(field_id) {
        if let Some(expected) = query.artifact_generation_id.as_deref()
            .map(str::trim).filter(|id| !id.is_empty())
        {
            if source.generation_id() != Some(expected) {
                return Err(ApiError::conflict("stale_artifact_generation_id: response generation differs"));
            }
        }
        let frequency_point_path =
            response_frequency_point_path(artifact_dir, frequency_index, generation.as_ref())?;
        let relative_path = if let Some(path) =
            response_field_payload_path_from_manifest(artifact_dir, frequency_index, generation.as_ref())?
        {
            path
        } else if let Some(path) =
            response_field_payload_path_from_sweep(artifact_dir, frequency_index, generation.as_ref())?
        {
            path
        } else if let Some(path) = response_field_payload_path_from_point_artifact(
            artifact_dir,
            &frequency_point_path,
            generation.as_ref(),
        )? {
            path
        } else {
            format!(
                "response/field_payloads.zarr/frequency_{frequency_index:04}/vector_xyz_complex/0.0.0"
            )
        };
        let metadata = response_field_data_plane_metadata_from_point_artifact(
            artifact_dir,
            &frequency_point_path,
            generation.as_ref(),
        )?;
        if let (Some(source), Some(mesh)) =
            (metadata.source_mesh_identity.as_ref(), run_mesh.as_ref())
        {
            validate_eigen_mode_source_mesh_identity_against_run_mesh(
                mesh,
                &frequency_point_path,
                source,
            )?;
        }
        let Some((bytes, _member)) =
            crate::router_v2::handlers::analysis::results::read_frequency_domain_field_payload_in_generation(
                artifact_dir,
                &relative_path,
                generation.as_ref(),
            )?
        else {
            return Err(ApiError::not_found(format!(
                "analysis frequency-response field payload is missing: {relative_path}"
            )));
        };
        let effective_view = query.view.as_deref().unwrap_or(&metadata.default_view);
        let effective_phase_rad = query.phase_rad.unwrap_or(metadata.default_phase_rad);
        validate_response_field_requested_view(
            &frequency_point_path,
            &metadata.available_views,
            Some(effective_view),
        )?;
        let mut values = decode_complex_f64_pairs_little_endian(&bytes)?;
        if metadata.payload_value_count.is_some_and(|count| count != values.len() as u64) {
            return Err(ApiError::conflict("response_field_payload_value_count_mismatch"));
        }
        let mapped_v3 = run_mesh.is_some() && generation.as_ref().is_some_and(|generation| {
            generation.commit.content.members.contains_key("response/magnetic_response_sweep.v3.json")
        });
        let source_map = if metadata.p2_response || mapped_v3 {
            let mesh = run_mesh.as_ref().map(|m| (&m.payload, m.topology_fingerprint.as_str()));
            let raw_count = response_raw_count(&values, metadata.component_count)?;
            let display = (metadata.p2_response && super::bernstein_trace::requested(headers))
                .then_some(&mut values);
            let map = super::response_source_map::resolve_source_map(
                mesh, artifact_dir, &frequency_point_path, generation.as_ref(), raw_count, display,
            )?.ok_or_else(|| ApiError::conflict("response_field_source_map_unavailable"))?;
            Some(map)
        } else {
            None
        };
        let display_digest = source_map.as_ref().and_then(|map| map.map_sha256.as_deref());
        let (raw_values, n_comp, default_component) =
            if let Some(component_count) = metadata.component_count {
                analysis_complex_component_view_values(
                    &values,
                    component_count,
                    Some(effective_view),
                    Some(effective_phase_rad),
                )?
            } else {
                analysis_frequency_response_view_values(
                    &values,
                    Some(effective_view),
                    Some(effective_phase_rad),
                )?
            };
        let component = parse_field_component(
            field_id,
            query.component.as_deref().or(default_component),
            n_comp,
        )?;
        let (out_n_comp, projected) = project_values(&raw_values, n_comp, &component)?;
        let point_count = raw_values.len() / n_comp;
        let point_count = source_map.as_ref().map_or(point_count, |map| map.indices.len());
        let (out_grid, projected) = response_display_trace(&projected, out_n_comp, point_count)?;
        let encoded = serialize_run_mesh_samples(
            &domain_gen,
            run_mesh.as_ref(),
            field_id,
            out_n_comp,
            out_grid,
            projected,
            source_map.as_ref().map(|map| map.indices.as_slice()),
            display_digest,
        )?;
        let digest_hex = format!("{:x}", Sha256::digest(&encoded.bytes));
        let revision = sha256_hex_revision(&digest_hex).unwrap_or(1);
        let etag = crate::router_v2::handlers::shared::stable_strong_etag(&format!(
            "run-resp-fmvp5:{run_id}:{field_id}:{effective_view}:{effective_phase_rad}:{digest_hex}"
        ));
        let mut resp = crate::router_v2::handlers::shared::conditional_binary_response(
            headers,
            &etag,
            encoded.bytes,
        );
        insert_field_headers(
            &mut resp,
            field_id,
            &component,
            revision,
            &domain_gen,
            point_count,
            projected.len(),
        );
        insert_field_vector_binary_headers(
            &mut resp,
            5,
            encoded.topology_hash.as_deref(),
            Some(encoded.indexing),
            encoded.node_index_count,
        );
        insert_artifact_generation_header(&mut resp, source.generation_id());
        super::bernstein_trace::vary(resp.headers_mut(), display_digest.is_some());
        crate::router_v2::handlers::analysis::results::ensure_generation_capture_current(
            artifact_dir, generation.as_ref(),
        )?;
        return Ok(resp);
    }

    // Standard real vector fields & hysteresis snapshots (e.g. `m`, `H_eff`).
    let (raw_values, grid) = load_run_scoped_plain_field_values(
        artifact_dir,
        field_id,
        query.snapshot_id.as_deref(),
        query.stage_id.as_deref(),
    )?;
    let component = parse_field_component(field_id, query.component.as_deref(), 3)?;
    let (out_n_comp, projected) = project_values(&raw_values, 3, &component)?;
    let point_count = raw_values.len() / 3;
    let encoded = serialize_analysis_field_vector_binary_for_run_mesh(
        &domain_gen,
        run_mesh.as_ref(),
        field_id,
        out_n_comp,
        grid,
        &projected,
        None,
    )?;
    let digest_hex = format!("{:x}", Sha256::digest(&encoded.bytes));
    let revision = sha256_hex_revision(&digest_hex).unwrap_or(1);
    let etag = crate::router_v2::handlers::shared::stable_strong_etag(&format!(
        "run-field-fmvp5:{run_id}:{field_id}:{}:{digest_hex}",
        query.snapshot_id.as_deref().unwrap_or("")
    ));
    let mut resp = crate::router_v2::handlers::shared::conditional_binary_response(
        headers,
        &etag,
        encoded.bytes,
    );
    insert_field_headers(
        &mut resp,
        field_id,
        &component,
        revision,
        &domain_gen,
        point_count,
        projected.len(),
    );
    insert_field_vector_binary_headers(
        &mut resp,
        5,
        encoded.topology_hash.as_deref(),
        Some(encoded.indexing),
        encoded.node_index_count,
    );
    insert_snapshot_header(&mut resp, query.snapshot_id.as_deref());
    Ok(resp)
}

/// Sessionless run/folder-scoped FMMT binary mesh encoder.
/// Validates mesh identity against the *run's* field metadata when applicable.
#[allow(dead_code)]
pub(crate) fn build_run_scoped_field_mesh_response(
    artifact_dir: &std::path::Path,
    run_id: &str,
    field_id: &str,
    headers: &HeaderMap,
) -> Result<axum::response::Response, ApiError> {
    build_run_scoped_field_mesh_response_with_fallback_mesh(
        artifact_dir,
        run_id,
        field_id,
        headers,
        None,
    )
}

pub(crate) fn build_run_scoped_field_mesh_response_with_fallback_mesh(
    artifact_dir: &std::path::Path,
    run_id: &str,
    field_id: &str,
    headers: &HeaderMap,
    active_session_mesh_fallback: Option<RunScopedFemMesh>,
) -> Result<axum::response::Response, ApiError> {
    let source =
        crate::modal_artifact_source::ModalArtifactSource::from_local_root(artifact_dir.to_path_buf())?;
    build_run_scoped_field_mesh_response_with_fallback_mesh_and_source(
        &source,
        run_id,
        field_id,
        headers,
        active_session_mesh_fallback,
    )
}

pub(crate) fn build_run_scoped_field_mesh_response_with_fallback_mesh_and_source(
    source: &crate::modal_artifact_source::ModalArtifactSource,
    run_id: &str,
    field_id: &str,
    headers: &HeaderMap,
    active_session_mesh_fallback: Option<RunScopedFemMesh>,
) -> Result<axum::response::Response, ApiError> {
    let run_mesh = match active_session_mesh_fallback {
        Some(mesh) => Some(mesh),
        None => load_run_scoped_fem_mesh_from_source(source)?,
    };
    let Some(run_mesh) = run_mesh else {
        return Err(ApiError::not_found(format!(
            "run_fem_mesh_not_found: no FEM mesh artifact found for run '{run_id}'"
        )));
    };

    if let Some((sample_index, mode_index)) = parse_analysis_eigen_mode_field_id(field_id) {
        if let Ok(metadata) = eigen_mode_data_plane_metadata_from_mode_artifact_in_source(
            source,
            sample_index,
            mode_index,
        ) {
            if let Some(source_mesh) = metadata.source_mesh_identity.as_ref() {
                validate_eigen_mode_source_mesh_identity_against_run_mesh(
                    &run_mesh,
                    &metadata.payload_path,
                    source_mesh,
                )?;
            }
        }
    }

    let binary = crate::field_store::serialize_fem_mesh_topology_binary_v2(&run_mesh.payload)
        .map_err(|error| ApiError::unprocessable(format!("run FEM topology is unsupported: {error}")))?;
    let digest_hex = format!("{:x}", Sha256::digest(&binary));
    let version = binary[4];
    let etag = crate::router_v2::handlers::shared::stable_strong_etag(&format!(
        "run-fmmt{version}:{run_id}:{}:{digest_hex}",
        run_mesh.topology_fingerprint
    ));
    let mut resp =
        crate::router_v2::handlers::shared::conditional_binary_response(headers, &etag, binary);
    let h = resp.headers_mut();
    h.insert(
        HeaderName::from_static(HDR_ENCODING),
        HeaderValue::from_static(if version == 3 {
            "FMMT;version=3"
        } else {
            "FMMT;version=2"
        }),
    );
    if let Ok(val) = HeaderValue::from_str(&run_mesh.topology_fingerprint) {
        h.insert(HeaderName::from_static("x-fullmag-mesh-topology-hash"), val);
    }
    let domain_gen = run_mesh
        .payload
        .generation_id
        .clone()
        .unwrap_or_else(|| format!("run:{run_id}"));
    if let Ok(val) = HeaderValue::from_str(&domain_gen) {
        h.insert(HeaderName::from_static(HDR_DOMAIN_GEN_ID), val);
    }
    Ok(resp)
}

fn analysis_frequency_response_view_values(
    values: &[f64],
    view: Option<&str>,
    phase_rad: Option<f64>,
) -> Result<(Vec<f64>, usize, Option<&'static str>), ApiError> {
    if values.len() % 6 == 0 {
        return analysis_complex_vector_view_values(values, view, phase_rad);
    }
    match view.unwrap_or("complex") {
        "complex" | "full" => Ok((values.to_vec(), 2, None)),
        "real" => Ok((
            complex_pair_scalar_view(values, |real, _imag| real),
            1,
            Some("full"),
        )),
        "imag" => Ok((
            complex_pair_scalar_view(values, |_real, imag| imag),
            1,
            Some("full"),
        )),
        "abs" | "amplitude" => Ok((
            complex_pair_scalar_view(values, |real, imag| real.hypot(imag)),
            1,
            Some("full"),
        )),
        "phase" => Ok((
            complex_pair_scalar_view(values, |real, imag| imag.atan2(real)),
            1,
            Some("full"),
        )),
        "phase_rotated_real" => {
            let phase = phase_rad.unwrap_or(0.0);
            if !phase.is_finite() {
                return Err(ApiError::bad_request("phase_rad must be finite"));
            }
            let cos_phase = phase.cos();
            let sin_phase = phase.sin();
            Ok((
                complex_pair_scalar_view(values, |real, imag| real * cos_phase - imag * sin_phase),
                1,
                Some("full"),
            ))
        }
        other => Err(ApiError::bad_request(format!(
            "unsupported frequency-domain field view '{other}'"
        ))),
    }
}

fn analysis_complex_component_view_values(
    values: &[f64],
    component_count: usize,
    view: Option<&str>,
    phase_rad: Option<f64>,
) -> Result<(Vec<f64>, usize, Option<&'static str>), ApiError> {
    if component_count == 0 || values.len() % (component_count * 2) != 0 {
        return Err(ApiError::internal(
            "analysis frequency-response payload does not match declared complex component count",
        ));
    }
    match view.unwrap_or("complex") {
        "complex" | "full" => Ok((values.to_vec(), component_count * 2, None)),
        "real" => Ok((
            complex_vector_view(values, |real, _imag| real),
            component_count,
            Some("full"),
        )),
        "imag" => Ok((
            complex_vector_view(values, |_real, imag| imag),
            component_count,
            Some("full"),
        )),
        "abs" | "amplitude" => Ok((
            complex_vector_view(values, |real, imag| real.hypot(imag)),
            component_count,
            Some("full"),
        )),
        "phase" => Ok((
            complex_vector_view(values, |real, imag| imag.atan2(real)),
            component_count,
            Some("full"),
        )),
        "phase_rotated_real" => {
            let phase = phase_rad.unwrap_or(0.0);
            if !phase.is_finite() {
                return Err(ApiError::bad_request("phase_rad must be finite"));
            }
            let cos_phase = phase.cos();
            let sin_phase = phase.sin();
            Ok((
                complex_vector_view(values, |real, imag| real * cos_phase - imag * sin_phase),
                component_count,
                Some("full"),
            ))
        }
        other => Err(ApiError::bad_request(format!(
            "unsupported frequency-domain field view '{other}'"
        ))),
    }
}

fn analysis_complex_vector_view_values(
    values: &[f64],
    view: Option<&str>,
    phase_rad: Option<f64>,
) -> Result<(Vec<f64>, usize, Option<&'static str>), ApiError> {
    if values.len() % 6 != 0 {
        return Err(ApiError::internal(
            "analysis eigen mode payload must contain complex xyz vector values",
        ));
    }
    match view.unwrap_or("complex") {
        "complex" | "full" => Ok((values.to_vec(), 6, None)),
        "real" => Ok((
            complex_vector_view(values, |real, _imag| real),
            3,
            Some("full"),
        )),
        "imag" => Ok((
            complex_vector_view(values, |_real, imag| imag),
            3,
            Some("full"),
        )),
        "abs" | "amplitude" => Ok((
            complex_vector_view(values, |real, imag| real.hypot(imag)),
            3,
            Some("full"),
        )),
        "phase" => Ok((
            complex_vector_view(values, |real, imag| imag.atan2(real)),
            3,
            Some("full"),
        )),
        "phase_rotated_real" => {
            let phase = phase_rad.unwrap_or(0.0);
            if !phase.is_finite() {
                return Err(ApiError::bad_request("phase_rad must be finite"));
            }
            let cos_phase = phase.cos();
            let sin_phase = phase.sin();
            Ok((
                complex_vector_view(values, |real, imag| real * cos_phase - imag * sin_phase),
                3,
                Some("full"),
            ))
        }
        other => Err(ApiError::bad_request(format!(
            "unsupported frequency-domain field view '{other}'"
        ))),
    }
}

fn complex_pair_scalar_view(values: &[f64], map: impl Fn(f64, f64) -> f64) -> Vec<f64> {
    values
        .chunks_exact(2)
        .map(|pair| map(pair[0], pair[1]))
        .collect()
}

fn complex_vector_view(values: &[f64], map: impl Fn(f64, f64) -> f64) -> Vec<f64> {
    values
        .chunks_exact(2)
        .map(|pair| map(pair[0], pair[1]))
        .collect()
}

fn parse_analysis_frequency_response_field_id(field_id: &str) -> Option<u32> {
    field_id
        .strip_prefix("analysis:frequency-response:frequency-")
        .and_then(|index| index.parse::<u32>().ok())
}

pub(crate) fn parse_analysis_eigen_mode_field_id(field_id: &str) -> Option<(u32, u32)> {
    let rest = field_id.strip_prefix("analysis:eigen:sample-")?;
    let (sample_index, mode_index) = rest.split_once(":mode-")?;
    Some((sample_index.parse().ok()?, mode_index.parse().ok()?))
}

fn decode_complex_f64_pairs_little_endian(bytes: &[u8]) -> Result<Vec<f64>, ApiError> {
    if bytes.len() % std::mem::size_of::<f64>() != 0 || bytes.len() % 16 != 0 {
        return Err(ApiError::internal(
            "analysis frequency-response payload must contain little-endian f64 complex pairs",
        ));
    }
    let mut values = Vec::with_capacity(bytes.len() / std::mem::size_of::<f64>());
    for chunk in bytes.chunks_exact(std::mem::size_of::<f64>()) {
        let mut raw = [0u8; std::mem::size_of::<f64>()];
        raw.copy_from_slice(chunk);
        let value = f64::from_le_bytes(raw);
        if !value.is_finite() {
            return Err(ApiError::internal(
                "analysis frequency-response payload contains non-finite values",
            ));
        }
        values.push(value);
    }
    Ok(values)
}

fn analysis_response_field_etag(
    field_id: &str,
    content_digest: &str,
    view: &str,
    component: &str,
    phase_rad: f64,
    binary: &[u8],
) -> String {
    let representation_digest = format!("{:x}", Sha256::digest(binary));
    crate::router_v2::handlers::shared::stable_strong_etag(&format!(
        "{field_id}:{content_digest}:{view}:{component}:{phase_rad}:{representation_digest}"
    ))
}

fn analysis_payload_revision(
    snapshot: &SessionStateResponse,
    relative_path: &str,
    byte_len: usize,
    artifact_generation_id: Option<&str>,
) -> u64 {
    let mut hash = domain_generation_revision(snapshot) ^ (byte_len as u64);
    for byte in relative_path.as_bytes() {
        hash = hash.wrapping_mul(1099511628211).wrapping_add(*byte as u64);
    }
    if let Some(generation_id) = artifact_generation_id {
        for byte in generation_id.as_bytes() {
            hash = hash.wrapping_mul(1099511628211).wrapping_add(*byte as u64);
        }
    }
    hash
}

// ── 2D slice — P2 ────────────────────────────────────────────────────────────

fn compute_projection(
    fdm_field: &FdmField,
    fem_field: Option<&FemField>,
    resolved: &ResolvedProjectionQuery,
) -> Result<ProjectionResult, ApiError> {
    match fem_field {
        Some(field) => fem_projection_exact(field, resolved),
        None => fdm_projection(fdm_field, resolved),
    }
}

fn projection_error_estimate(
    fdm_field: &FdmField,
    fem_field: Option<&FemField>,
    resolved: &ResolvedProjectionQuery,
    projection: &ProjectionResult,
) -> Result<(Option<f64>, Option<String>), ApiError> {
    if fem_field.is_some() {
        return Ok((Some(0.0), Some("exact_tetra_volume".to_string())));
    }
    if resolved.samples <= 1 {
        return Ok((None, None));
    }
    let mut coarse_query = resolved.clone();
    coarse_query.adaptive = false;
    coarse_query.samples = (resolved.samples / 2).max(1);
    let coarse = fdm_projection(fdm_field, &coarse_query)?;
    let mut max_abs_diff = 0.0f64;
    for (fine, coarse) in projection
        .scalar_values
        .iter()
        .zip(coarse.scalar_values.iter())
    {
        if fine.is_finite() && coarse.is_finite() {
            max_abs_diff = max_abs_diff.max((fine - coarse).abs());
        }
    }
    Ok((
        Some(max_abs_diff),
        Some("coarse_fine_sample_delta_max_abs".to_string()),
    ))
}

fn is_fem_runtime(snapshot: &crate::types::SessionStateResponse) -> bool {
    matches!(
        snapshot.capabilities.as_ref().map(|cap| cap.engine_id),
        Some(
            RuntimeEngineId::FemCpuNative
                | RuntimeEngineId::FemNativeGpu
                | RuntimeEngineId::FemEigenCpuBaseline
                | RuntimeEngineId::FemEigenNativeGpu
                | RuntimeEngineId::FemFrequencyResponseDenseValidation
                | RuntimeEngineId::FemFrequencyResponseProductionCpu
                | RuntimeEngineId::FemFrequencyResponseProductionGpu
        )
    ) || (snapshot.fem_mesh.is_some() && !is_fdm_snapshot(snapshot))
}

fn fem_topology_available(snapshot: &crate::types::SessionStateResponse) -> bool {
    snapshot.fem_mesh.as_ref().is_some_and(|mesh| {
        !mesh.nodes.is_empty() && (!mesh.cells.is_empty() || !mesh.facets.is_empty())
    })
}

fn parse_field_component(
    quantity_id: &str,
    input: Option<&str>,
    n_comp: usize,
) -> Result<ComponentSelection, ApiError> {
    let tensor = quantity_spec(quantity_id).and_then(|spec| spec.tensor_descriptor());
    crate::field_projection::parse_quantity_component(input, n_comp, tensor.as_ref())
}

fn component_label(c: &ComponentSelection) -> String {
    match c {
        ComponentSelection::Full => "full".into(),
        ComponentSelection::Magnitude => "magnitude".into(),
        ComponentSelection::Frobenius => "frobenius".into(),
        ComponentSelection::SpinFlow(spin) => format!("spin_flow_{}", ["x", "y", "z"][*spin]),
        ComponentSelection::Trace => "trace".into(),
        ComponentSelection::VonMises => "von_mises".into(),
        ComponentSelection::MagnitudeSquared => "magnitude_squared".into(),
        ComponentSelection::AbsIndex(i) => format!("abs_c{}", i),
        ComponentSelection::Index(i) => format!("c{}", i),
    }
}

fn projection_etag_token(
    quantity_id: &str,
    session_id: &str,
    field_revision: u64,
    domain_generation_id: &str,
    q: &crate::field_slice::ResolvedProjectionQuery,
    sampling_method: &str,
) -> String {
    format!(
        "fmpr:{quantity_id}:{session_id}:{field_revision}:{domain_generation_id}:method={sampling_method}:{}:{}x{}:{}:{}:air={}:samples={}:adaptive={}:tol={}:min_samples={}:tile={},{},{}:v4",
        q.plane.as_str(),
        q.full_x_size,
        q.full_y_size,
        component_label(&q.component),
        q.reduction.as_str(),
        u8::from(q.include_air_as_zero),
        q.samples,
        u8::from(q.adaptive),
        q.error_tolerance
            .map(|value| value.to_bits().to_string())
            .unwrap_or_else(|| "none".to_string()),
        q.min_samples,
        q.tile_x
            .map_or_else(|| "full".to_string(), |value| value.to_string()),
        q.tile_y
            .map_or_else(|| "full".to_string(), |value| value.to_string()),
        q.tile_size
            .map_or_else(|| "full".to_string(), |value| value.to_string()),
    )
}

fn slice_cut_cache_key(q: &crate::field_slice::ResolvedSliceQuery) -> String {
    q.cut_world
        .map(|value| format!("world:{}", value.to_bits()))
        .unwrap_or_else(|| format!("norm:{}", q.cut_norm.to_bits()))
}

#[derive(Debug, Clone, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FieldSliceMatrixQuery {
    pub plane: SlicePlane,
    pub component: Option<String>,
    pub color_mode: Option<String>,
    pub cut_world: Option<f64>,
    pub cut_norm: Option<f64>,
    pub mode: Option<String>,
    pub thickness_world: Option<f64>,
    pub aggregation: Option<String>,
    pub x_size: Option<u32>,
    pub y_size: Option<u32>,
    pub max_points: Option<u32>,
    pub samples: Option<u32>,
    pub format: Option<String>,
}

#[derive(Debug, Clone, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FieldProjectionMatrixQuery {
    pub plane: SlicePlane,
    pub component: Option<String>,
    pub color_mode: Option<String>,
    pub mode: Option<String>,
    pub aggregation: Option<String>,
    pub reduction: Option<String>,
    pub include_air_as_zero: Option<bool>,
    pub samples: Option<u32>,
    pub adaptive: Option<bool>,
    pub error_tolerance: Option<f64>,
    pub min_samples: Option<u32>,
    pub x_size: Option<u32>,
    pub y_size: Option<u32>,
    pub max_points: Option<u32>,
    pub format: Option<String>,
}

#[derive(Debug, Clone, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FieldRenderPngQuery {
    pub plane: SlicePlane,
    pub component: Option<String>,
    pub color_mode: Option<String>,
    pub cut_world: Option<f64>,
    pub cut_norm: Option<f64>,
    pub mode: Option<String>,
    pub thickness_world: Option<f64>,
    pub aggregation: Option<String>,
    pub reduction: Option<String>,
    pub include_air_as_zero: Option<bool>,
    pub samples: Option<u32>,
    pub adaptive: Option<bool>,
    pub error_tolerance: Option<f64>,
    pub min_samples: Option<u32>,
    pub x_size: Option<u32>,
    pub y_size: Option<u32>,
    pub max_points: Option<u32>,
    pub colormap: Option<String>,
    pub vmin: Option<f64>,
    pub vmax: Option<f64>,
    pub auto_scale: Option<String>,
    pub alpha_mask: Option<bool>,
    pub show_mesh: Option<bool>,
    pub show_arrows: Option<bool>,
}

struct MatrixBuild {
    response: FieldMatrixResponse,
    scalar_values: Option<Vec<f64>>,
    rgba_pixels: Option<Vec<[u8; 4]>>,
    mask_flat: Vec<u8>,
    mesh_lines: Vec<[f64; 4]>,
}

fn slice_matrix_mode(mode: Option<&str>) -> Result<&'static str, ApiError> {
    match mode.unwrap_or("exact") {
        "exact" => Ok("exact"),
        "slab" => Ok("slab"),
        "projection" => Err(ApiError::bad_request(
            "invalid_query: use projection/matrix.json for mode=projection",
        )),
        other => Err(ApiError::bad_request(format!(
            "invalid_query: unsupported slice matrix mode '{other}'"
        ))),
    }
}

fn matrix_format(format: Option<&str>) -> Result<&'static str, ApiError> {
    match format.unwrap_or("values") {
        "values" => Ok("values"),
        "rgba" => Ok("rgba"),
        "both" => Ok("both"),
        other => Err(ApiError::bad_request(format!(
            "invalid_query: unsupported matrix format '{other}'"
        ))),
    }
}

fn color_mode(color_mode: Option<&str>, component: Option<&str>) -> Result<&'static str, ApiError> {
    let inferred = if component == Some("orientation") {
        "orientation"
    } else {
        color_mode.unwrap_or("scalar")
    };
    match inferred {
        "scalar" => Ok("scalar"),
        "orientation" => Ok("orientation"),
        other => Err(ApiError::bad_request(format!(
            "invalid_query: unsupported color_mode '{other}'"
        ))),
    }
}

fn matrix_axes(plane: SlicePlane) -> (&'static str, &'static str, &'static str) {
    match plane {
        SlicePlane::Xy => ("x", "y", "z"),
        SlicePlane::Xz => ("x", "z", "y"),
        SlicePlane::Yz => ("y", "z", "x"),
    }
}

fn slice_normal_axis(plane: SlicePlane) -> usize {
    match plane {
        SlicePlane::Xy => 2,
        SlicePlane::Xz => 1,
        SlicePlane::Yz => 0,
    }
}

fn fdm_normal_bounds(field: &FdmField, plane: SlicePlane) -> Option<(f64, f64)> {
    let axis = slice_normal_axis(plane);
    let origin = field.origin?;
    let spacing = field.spacing?;
    let extent = field.grid[axis] as f64 * spacing[axis];
    if !origin[axis].is_finite() || !extent.is_finite() || extent.abs() <= f64::EPSILON {
        return None;
    }
    let end = origin[axis] + extent;
    Some((origin[axis].min(end), origin[axis].max(end)))
}

fn matrix_hash(raw: &str) -> String {
    crate::router_v2::handlers::shared::stable_strong_etag(raw)
}

fn spatial_index_key(
    quantity_id: &str,
    domain_generation_id: &str,
    normal_axis: usize,
    field: &FemField,
) -> String {
    format!(
        "fem-spatial:{quantity_id}:{domain_generation_id}:axis={normal_axis}:nodes={}:elements={}:v1",
        field.nodes.len(),
        field.elements.len()
    )
}

async fn get_or_build_fem_spatial_index(
    state: &AppState,
    quantity_id: &str,
    domain_generation_id: &str,
    plane: SlicePlane,
    field: &FemField,
) -> std::sync::Arc<FemNormalAxisIndex> {
    let normal_axis = match plane {
        SlicePlane::Xy => 2,
        SlicePlane::Xz => 1,
        SlicePlane::Yz => 0,
    };
    let key = spatial_index_key(quantity_id, domain_generation_id, normal_axis, field);
    let mut cache = state
        .quantity_data_plane
        .fem_spatial_index_cache
        .lock()
        .await;
    if let Some(index) = cache.get(&key) {
        return index.clone();
    }
    let bins = (field.elements.len() as f64).sqrt().ceil().max(16.0) as usize;
    let index = std::sync::Arc::new(FemNormalAxisIndex::build(
        &field.nodes,
        &field.elements,
        normal_axis,
        bins,
    ));
    cache.insert(key, index.clone());
    index
}

fn slice_query_from_matrix(query: &FieldSliceMatrixQuery, component: String) -> FieldSliceQuery {
    FieldSliceQuery {
        plane: query.plane,
        component: Some(component),
        cut_world: query.cut_world,
        cut_norm: query.cut_norm,
        x_size: query.x_size,
        y_size: query.y_size,
        max_points: query.max_points,
        include_arrows: None,
        arrow_every: None,
        max_arrows: None,
    }
}

fn projection_query_from_matrix(query: &FieldProjectionMatrixQuery) -> FieldProjectionQuery {
    FieldProjectionQuery {
        plane: query.plane,
        component: query.component.clone(),
        reduction: query
            .reduction
            .clone()
            .or_else(|| query.aggregation.clone())
            .or_else(|| Some("mean_occupied".to_string())),
        include_air_as_zero: query.include_air_as_zero,
        samples: query.samples,
        adaptive: query.adaptive,
        error_tolerance: query.error_tolerance,
        min_samples: query.min_samples,
        x_size: query.x_size,
        y_size: query.y_size,
        max_points: query.max_points,
        tile_x: None,
        tile_y: None,
        tile_size: None,
    }
}

fn matrix_rows(values: &[f64], mask: &[u8], x_size: u32, y_size: u32) -> Vec<Vec<Option<f64>>> {
    let width = x_size as usize;
    (0..y_size as usize)
        .map(|row| {
            (0..width)
                .map(|col| {
                    let index = row * width + col;
                    let value = values.get(index).copied().unwrap_or(f64::NAN);
                    if mask.get(index).copied().unwrap_or(1) == 0 && value.is_finite() {
                        Some(value)
                    } else {
                        None
                    }
                })
                .collect()
        })
        .collect()
}

fn mask_rows(mask: &[u8], x_size: u32, y_size: u32) -> Vec<Vec<u8>> {
    let width = x_size as usize;
    (0..y_size as usize)
        .map(|row| {
            (0..width)
                .map(|col| mask.get(row * width + col).copied().unwrap_or(1))
                .collect()
        })
        .collect()
}

fn rgba_rows(rgba: &[[u8; 4]], x_size: u32, y_size: u32) -> Vec<Vec<[u8; 4]>> {
    let width = x_size as usize;
    (0..y_size as usize)
        .map(|row| {
            (0..width)
                .map(|col| rgba.get(row * width + col).copied().unwrap_or([0, 0, 0, 0]))
                .collect()
        })
        .collect()
}

fn finite_min_max(values: &[f64], mask: &[u8]) -> (Option<f64>, Option<f64>) {
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    for (index, value) in values.iter().copied().enumerate() {
        if mask.get(index).copied().unwrap_or(1) == 0 && value.is_finite() {
            min = min.min(value);
            max = max.max(value);
        }
    }
    if min.is_infinite() || max.is_infinite() {
        (None, None)
    } else {
        (Some(min), Some(max))
    }
}

fn orientation_rgba_from_full_values(result: &crate::field_slice::SliceResult) -> Vec<[u8; 4]> {
    let width = result.x_size as usize;
    let height = result.y_size as usize;
    let mut rgba = Vec::with_capacity(width * height);
    for pixel in 0..width * height {
        if result.empty_mask.get(pixel).copied().unwrap_or(1) != 0 || result.n_comp_out != 3 {
            rgba.push([0, 0, 0, 0]);
            continue;
        }
        let base = pixel * result.n_comp_out;
        let mx = result.scalar_values.get(base).copied().unwrap_or(0.0);
        let my = result.scalar_values.get(base + 1).copied().unwrap_or(0.0);
        let mz = result.scalar_values.get(base + 2).copied().unwrap_or(0.0);
        rgba.push(apply_magnetization_hsl_rgba(mx, my, mz, 255));
    }
    rgba
}

fn magnitude_values_from_full(result: &crate::field_slice::SliceResult) -> Vec<f64> {
    let pixel_count = result.x_size as usize * result.y_size as usize;
    (0..pixel_count)
        .map(|pixel| {
            if result.empty_mask.get(pixel).copied().unwrap_or(1) != 0 || result.n_comp_out != 3 {
                return f64::NAN;
            }
            let base = pixel * result.n_comp_out;
            let mx = result.scalar_values.get(base).copied().unwrap_or(0.0);
            let my = result.scalar_values.get(base + 1).copied().unwrap_or(0.0);
            let mz = result.scalar_values.get(base + 2).copied().unwrap_or(0.0);
            (mx * mx + my * my + mz * mz).sqrt()
        })
        .collect()
}

fn matrix_response_from_slice(
    quantity_id: &str,
    plane: SlicePlane,
    mode: &str,
    component: &str,
    color_mode: &str,
    format: &str,
    aggregation: Option<String>,
    effective_thickness_world: Option<f64>,
    result: crate::field_slice::SliceResult,
    hash: String,
) -> Result<MatrixBuild, ApiError> {
    let (u_axis, v_axis, normal_axis) = matrix_axes(plane);
    let mask_flat = result.empty_mask.clone();
    let mut scalar_values = None;
    let mut values = None;
    let mut rgba_pixels = None;
    let mut rgba = None;

    if color_mode == "orientation" {
        if result.n_comp_out != 3 {
            return Err(ApiError::bad_request(
                "invalid_query: color_mode=orientation requires an explicit three-component vector field",
            ));
        }
        let pixels = orientation_rgba_from_full_values(&result);
        if format == "rgba" || format == "both" || format == "values" {
            rgba = Some(rgba_rows(&pixels, result.x_size, result.y_size));
            rgba_pixels = Some(pixels);
        }
        if format == "both" {
            let magnitudes = magnitude_values_from_full(&result);
            values = Some(matrix_rows(
                &magnitudes,
                &mask_flat,
                result.x_size,
                result.y_size,
            ));
            scalar_values = Some(magnitudes);
        }
    } else {
        if result.n_comp_out != 1 {
            return Err(ApiError::bad_request(
                "invalid_query: matrix.json scalar mode requires a scalar component",
            ));
        }
        scalar_values = Some(result.scalar_values.clone());
        values = Some(matrix_rows(
            &result.scalar_values,
            &mask_flat,
            result.x_size,
            result.y_size,
        ));
    }

    let (min, max) = scalar_values
        .as_ref()
        .map(|values| finite_min_max(values, &mask_flat))
        .unwrap_or((None, None));
    let response = FieldMatrixResponse {
        schema: "fullmag.field_2d.matrix.v1".to_string(),
        quantity_id: quantity_id.to_string(),
        plane: plane.as_str().to_string(),
        mode: mode.to_string(),
        component: component.to_string(),
        color_mode: color_mode.to_string(),
        x_size: result.x_size,
        y_size: result.y_size,
        u_axis: u_axis.to_string(),
        v_axis: v_axis.to_string(),
        normal_axis: normal_axis.to_string(),
        cut_world: result.cut_world,
        bounds: FieldSliceBounds {
            u_min: result.u_min,
            u_max: result.u_max,
            v_min: result.v_min,
            v_max: result.v_max,
        },
        values,
        rgba,
        mask: mask_rows(&mask_flat, result.x_size, result.y_size),
        min,
        max,
        sampling_method: result.sampling_method.to_string(),
        aggregation,
        effective_thickness_world,
        matrix_hash: hash,
        warnings: Vec::new(),
    };

    Ok(MatrixBuild {
        response,
        scalar_values,
        rgba_pixels,
        mask_flat,
        mesh_lines: Vec::new(),
    })
}

fn matrix_response_from_projection(
    quantity_id: &str,
    plane: SlicePlane,
    component: &str,
    aggregation: &str,
    projection: ProjectionResult,
    hash: String,
) -> MatrixBuild {
    let (u_axis, v_axis, normal_axis) = matrix_axes(plane);
    let mask_flat = projection.empty_mask.clone();
    let values = matrix_rows(
        &projection.scalar_values,
        &mask_flat,
        projection.x_size,
        projection.y_size,
    );
    let (min, max) = finite_min_max(&projection.scalar_values, &mask_flat);
    let response = FieldMatrixResponse {
        schema: "fullmag.field_2d.matrix.v1".to_string(),
        quantity_id: quantity_id.to_string(),
        plane: plane.as_str().to_string(),
        mode: "projection".to_string(),
        component: component.to_string(),
        color_mode: "scalar".to_string(),
        x_size: projection.x_size,
        y_size: projection.y_size,
        u_axis: u_axis.to_string(),
        v_axis: v_axis.to_string(),
        normal_axis: normal_axis.to_string(),
        cut_world: None,
        bounds: FieldSliceBounds {
            u_min: projection.u_min,
            u_max: projection.u_max,
            v_min: projection.v_min,
            v_max: projection.v_max,
        },
        values: Some(values),
        rgba: None,
        mask: mask_rows(&mask_flat, projection.x_size, projection.y_size),
        min,
        max,
        sampling_method: projection.sampling_method.to_string(),
        aggregation: Some(aggregation.to_string()),
        effective_thickness_world: None,
        matrix_hash: hash,
        warnings: Vec::new(),
    };
    MatrixBuild {
        response,
        scalar_values: Some(projection.scalar_values),
        rgba_pixels: None,
        mask_flat,
        mesh_lines: Vec::new(),
    }
}

fn matrix_etag_token(
    quantity_id: &str,
    session_id: &str,
    field_revision: u64,
    domain_generation_id: &str,
    plane: SlicePlane,
    mode: &str,
    component: &str,
    color_mode: &str,
    x_size: u32,
    y_size: u32,
    extra: &str,
) -> String {
    format!(
        "fmmatrix:{quantity_id}:{session_id}:{field_revision}:{domain_generation_id}:{}:{mode}:{component}:{color_mode}:{x_size}x{y_size}:{extra}:v2",
        plane.as_str()
    )
}

fn component_for_matrix(
    n_comp: usize,
    color_mode: &str,
    component: Option<&str>,
) -> Result<(String, ComponentSelection), ApiError> {
    if color_mode == "orientation" {
        if n_comp != 3 {
            return Err(ApiError::bad_request(
                "invalid_query: color_mode=orientation requires n_comp = 3",
            ));
        }
        return Ok(("orientation".to_string(), ComponentSelection::Full));
    }
    let raw = component.unwrap_or(if n_comp == 1 { "full" } else { "magnitude" });
    let parsed = parse_component(Some(raw), n_comp)?;
    if matches!(parsed, ComponentSelection::Full) && n_comp > 1 {
        return Err(ApiError::bad_request(
            "invalid_query: scalar matrix requires a scalar component, not full",
        ));
    }
    Ok((component_label(&parsed), parsed))
}

async fn build_slice_matrix(
    state: &AppState,
    quantity_id: &str,
    query: &FieldSliceMatrixQuery,
) -> Result<(String, MatrixBuild), ApiError> {
    let mode = slice_matrix_mode(query.mode.as_deref())?;
    let format = matrix_format(query.format.as_deref())?;
    let color_mode = color_mode(query.color_mode.as_deref(), query.component.as_deref())?;
    let guard = state.current_live_state.read().await;
    let snapshot = guard
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    let spec = quantity_spec(quantity_id);
    let n_comp: usize = spec.map(|s| s.n_comp as usize).unwrap_or(3);
    let (component_label, component) =
        component_for_matrix(n_comp, color_mode, query.component.as_deref())?;
    let resolved_component = if color_mode == "orientation" {
        "full".to_string()
    } else {
        component_label.clone()
    };
    let mut resolved =
        resolve_slice_query(&slice_query_from_matrix(query, resolved_component), n_comp)?;
    resolved.component = component;

    let field_revision = field_quantity_revision(snapshot, &quantity_id);
    let gen_id = domain_generation_id(snapshot);
    let session_id = snapshot.session.session_id.clone();
    let fdm_field = extract_fdm_field(snapshot, quantity_id, n_comp)
        .ok_or_else(|| ApiError::not_found(format!("field '{}' not available", quantity_id)))?;
    let fem_field = extract_fem_field(snapshot, quantity_id, n_comp);
    drop(guard);

    let spatial_index = if let Some(fem_field) = fem_field.as_ref() {
        Some(
            get_or_build_fem_spatial_index(state, quantity_id, &gen_id, query.plane, fem_field)
                .await,
        )
    } else {
        None
    };
    let result = match mode {
        "exact" => {
            if let Some(fem_field) = fem_field.as_ref() {
                fem_tetra_linear_slice(fem_field, &resolved, spatial_index.as_deref())?
            } else {
                fdm_slice(&fdm_field, &resolved)?
            }
        }
        "slab" => {
            let fem_field = fem_field.as_ref().ok_or_else(|| {
                ApiError::conflict("mode=slab requires a nodal FEM field matching the current mesh")
            })?;
            let aggregation = SlabAggregation::parse(query.aggregation.as_deref())?;
            fem_tetra_slab_slice(
                fem_field,
                &resolved,
                query.thickness_world.unwrap_or(0.0),
                aggregation,
                query.samples.unwrap_or(5),
                spatial_index.as_deref(),
            )?
        }
        _ => unreachable!("slice_matrix_mode only returns exact or slab"),
    };

    let aggregation = if mode == "slab" {
        Some(
            SlabAggregation::parse(query.aggregation.as_deref())?
                .as_str()
                .to_string(),
        )
    } else {
        None
    };
    let extra = format!(
        "cut={}:thickness={}:aggregation={}:samples={}:method={}",
        resolved
            .cut_world
            .map(|value| format!("world:{}", value.to_bits()))
            .unwrap_or_else(|| format!("norm:{}", resolved.cut_norm.to_bits())),
        query
            .thickness_world
            .map(|value| value.to_bits().to_string())
            .unwrap_or_else(|| "none".to_string()),
        aggregation.as_deref().unwrap_or("sample"),
        query.samples.unwrap_or(1),
        result.sampling_method
    );
    let hash = matrix_hash(&matrix_etag_token(
        quantity_id,
        &session_id,
        field_revision,
        &gen_id,
        query.plane,
        mode,
        &component_label,
        color_mode,
        result.x_size,
        result.y_size,
        &extra,
    ));
    let mut matrix = matrix_response_from_slice(
        quantity_id,
        query.plane,
        mode,
        &component_label,
        color_mode,
        format,
        aggregation,
        if mode == "slab" {
            query.thickness_world
        } else {
            None
        },
        result,
        hash.clone(),
    )?;
    if let Some(fem_field) = fem_field.as_ref() {
        if let Ok(overlay) = collect_fem_slice_overlay(
            FemSliceOverlayInput {
                nodes: &fem_field.nodes,
                elements: &fem_field.elements,
                element_markers: &fem_field.element_markers,
            },
            &resolved,
        ) {
            matrix.mesh_lines = overlay_segments_to_pixel_lines(
                &overlay.segments,
                SliceOverlayBounds {
                    u_min: matrix.response.bounds.u_min,
                    u_max: matrix.response.bounds.u_max,
                    v_min: matrix.response.bounds.v_min,
                    v_max: matrix.response.bounds.v_max,
                },
                matrix.response.x_size,
                matrix.response.y_size,
            );
        }
    }
    Ok((hash, matrix))
}

async fn build_projection_matrix(
    state: &AppState,
    quantity_id: &str,
    query: &FieldProjectionMatrixQuery,
) -> Result<(String, MatrixBuild), ApiError> {
    if query
        .mode
        .as_deref()
        .is_some_and(|mode| mode != "projection")
    {
        return Err(ApiError::bad_request(
            "invalid_query: projection/matrix.json only supports mode=projection",
        ));
    }
    let color_mode = color_mode(query.color_mode.as_deref(), query.component.as_deref())?;
    if color_mode == "orientation" {
        return Err(ApiError::bad_request(
            "invalid_query: projection/matrix.json does not yet support color_mode=orientation",
        ));
    }
    let _ = matrix_format(query.format.as_deref())?;
    let guard = state.current_live_state.read().await;
    let snapshot = guard
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    let spec = quantity_spec(quantity_id);
    let n_comp: usize = spec.map(|s| s.n_comp as usize).unwrap_or(3);
    let resolved = resolve_projection_query(&projection_query_from_matrix(query), n_comp)?;
    let field_revision = field_quantity_revision(snapshot, &quantity_id);
    let gen_id = domain_generation_id(snapshot);
    let session_id = snapshot.session.session_id.clone();
    let fdm_field = extract_fdm_field(snapshot, quantity_id, n_comp)
        .ok_or_else(|| ApiError::not_found(format!("field '{}' not available", quantity_id)))?;
    let fem_field = extract_fem_field(snapshot, quantity_id, n_comp);
    drop(guard);

    let projection = compute_projection(&fdm_field, fem_field.as_ref(), &resolved)?;
    let component = component_label(&resolved.component);
    let extra = format!(
        "reduction={}:samples={}:adaptive={}:method={}",
        resolved.reduction.as_str(),
        resolved.samples,
        u8::from(resolved.adaptive),
        projection.sampling_method
    );
    let hash = matrix_hash(&matrix_etag_token(
        quantity_id,
        &session_id,
        field_revision,
        &gen_id,
        query.plane,
        "projection",
        &component,
        "scalar",
        projection.x_size,
        projection.y_size,
        &extra,
    ));
    let matrix = matrix_response_from_projection(
        quantity_id,
        query.plane,
        &component,
        resolved.reduction.as_str(),
        projection,
        hash.clone(),
    );
    Ok((hash, matrix))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/fields/{quantity_id}/projection/meta",
    params(
        ("quantity_id" = String, Path, description = "Quantity identifier"),
        FieldProjectionQuery,
    ),
    responses(
        (status = 200, description = "Projection metadata with binary scalar URL", body = FieldProjectionMeta),
        (status = 304, description = "Not modified"),
        (status = 400, description = "Invalid query parameters"),
        (status = 404, description = "Field not found"),
    ),
    tag = "data"
)]
pub async fn get_field_projection_meta(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(quantity_id): AxumPath<String>,
    Query(query): Query<FieldProjectionQuery>,
) -> Result<axum::response::Response, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    let response = get_field_projection_meta_unfenced(
        State(state.clone()),
        headers,
        AxumPath(quantity_id),
        Query(query),
    )
    .await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(response)
}

async fn get_field_projection_meta_unfenced(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(quantity_id): AxumPath<String>,
    Query(query): Query<FieldProjectionQuery>,
) -> Result<axum::response::Response, ApiError> {
    let guard = state.current_live_state.read().await;
    let snapshot = guard
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;

    let spec = quantity_spec(&quantity_id);
    let n_comp: usize = spec.map(|s| s.n_comp as usize).unwrap_or(3);
    let resolved = resolve_projection_query(&query, n_comp)?;
    let field_revision = field_quantity_revision(snapshot, &quantity_id);
    let gen_id = domain_generation_id(snapshot);
    let session_id = snapshot.session.session_id.clone();
    let fdm_field = extract_fdm_field(snapshot, &quantity_id, n_comp)
        .ok_or_else(|| ApiError::not_found(format!("field '{}' not available", quantity_id)))?;
    let fem_field = extract_fem_field(snapshot, &quantity_id, n_comp);
    drop(guard);

    let projection = compute_projection(&fdm_field, fem_field.as_ref(), &resolved)?;
    let (error_estimate, error_method) =
        projection_error_estimate(&fdm_field, fem_field.as_ref(), &resolved, &projection)?;
    let etag_token = projection_etag_token(
        &quantity_id,
        &session_id,
        field_revision,
        &gen_id,
        &resolved,
        projection.sampling_method,
    );
    let etag = crate::router_v2::handlers::shared::stable_strong_etag(&etag_token);
    let mask_etag_token = format!("empty-mask:{etag_token}");
    let mask_etag = crate::router_v2::handlers::shared::stable_strong_etag(&mask_etag_token);
    let comp_label = component_label(&resolved.component);
    let tile_query = match (resolved.tile_x, resolved.tile_y, resolved.tile_size) {
        (Some(tile_x), Some(tile_y), Some(tile_size)) => {
            format!("&tile_x={tile_x}&tile_y={tile_y}&tile_size={tile_size}")
        }
        _ => String::new(),
    };
    let adaptive_query = if resolved.adaptive {
        format!(
            "&adaptive=true&min_samples={}{}",
            resolved.min_samples,
            resolved
                .error_tolerance
                .map(|value| format!("&error_tolerance={value}"))
                .unwrap_or_default()
        )
    } else {
        String::new()
    };
    let scalar_href = format!(
        "/v2/sessions/current/data/fields/{}/projection/scalar?plane={}&component={}&reduction={}&include_air_as_zero={}&samples={}&x_size={}&y_size={}{}{}",
        urlencoding(&quantity_id),
        urlencoding(resolved.plane.as_str()),
        urlencoding(&comp_label),
        urlencoding(resolved.reduction.as_str()),
        resolved.include_air_as_zero,
        resolved.samples,
        resolved.full_x_size,
        resolved.full_y_size,
        adaptive_query,
        tile_query,
    );
    let empty_mask_href = format!(
        "/v2/sessions/current/data/fields/{}/projection/empty-mask?plane={}&component={}&reduction={}&include_air_as_zero={}&samples={}&x_size={}&y_size={}{}{}",
        urlencoding(&quantity_id),
        urlencoding(resolved.plane.as_str()),
        urlencoding(&comp_label),
        urlencoding(resolved.reduction.as_str()),
        resolved.include_air_as_zero,
        resolved.samples,
        resolved.full_x_size,
        resolved.full_y_size,
        adaptive_query,
        tile_query,
    );
    let meta = FieldProjectionMeta {
        quantity_id: quantity_id.clone(),
        component: comp_label,
        plane: resolved.plane.as_str().to_string(),
        reduction: resolved.reduction.as_str().to_string(),
        include_air_as_zero: resolved.include_air_as_zero,
        samples: projection.samples,
        field_revision,
        domain_generation_id: gen_id,
        sampling_method: projection.sampling_method.to_string(),
        etag: etag.clone(),
        projection_revision: etag_token,
        x_pixels: projection.x_size,
        y_pixels: projection.y_size,
        grid: FieldSliceGrid {
            x_size: projection.x_size,
            y_size: projection.y_size,
            point_count: projection.x_size * projection.y_size,
        },
        bounds: Some(FieldSliceBounds {
            u_min: projection.u_min,
            u_max: projection.u_max,
            v_min: projection.v_min,
            v_max: projection.v_max,
        }),
        occupied_count: projection.occupied_count,
        occupied_measure: projection.occupied_measure,
        empty_count: projection.empty_count,
        error_estimate,
        error_method,
        scalar: FieldSliceBinaryDescriptor {
            available: true,
            n_comp: 1,
            point_count: projection.x_size * projection.y_size,
            min: Some(projection.min),
            max: Some(projection.max),
            etag: Some(etag.clone()),
            href: Some(scalar_href),
        },
        empty_mask: FieldProjectionMaskDescriptor {
            available: true,
            point_count: projection.x_size * projection.y_size,
            etag: Some(mask_etag),
            href: Some(empty_mask_href),
        },
    };

    Ok(crate::router_v2::handlers::shared::conditional_json_response(&headers, &etag, &meta))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/fields/{quantity_id}/projection/scalar",
    params(
        ("quantity_id" = String, Path, description = "Quantity identifier"),
        FieldProjectionQuery,
    ),
    responses(
        (status = 200, description = "Binary FMVP v2 projected scalar raster", content_type = "application/octet-stream"),
        (status = 304, description = "Not modified"),
        (status = 400, description = "Invalid query parameters"),
        (status = 404, description = "Field not found"),
    ),
    tag = "data"
)]
pub async fn get_field_projection_scalar(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(quantity_id): AxumPath<String>,
    Query(query): Query<FieldProjectionQuery>,
) -> Result<axum::response::Response, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    let response = get_field_projection_scalar_unfenced(
        State(state.clone()),
        headers,
        AxumPath(quantity_id),
        Query(query),
    )
    .await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(response)
}

async fn get_field_projection_scalar_unfenced(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(quantity_id): AxumPath<String>,
    Query(query): Query<FieldProjectionQuery>,
) -> Result<axum::response::Response, ApiError> {
    let guard = state.current_live_state.read().await;
    let snapshot = guard
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;

    let spec = quantity_spec(&quantity_id);
    let n_comp: usize = spec.map(|s| s.n_comp as usize).unwrap_or(3);
    let resolved = resolve_projection_query(&query, n_comp)?;
    let field_revision = field_quantity_revision(snapshot, &quantity_id);
    let gen_id = domain_generation_id(snapshot);
    let session_id = snapshot.session.session_id.clone();
    let fdm_field = extract_fdm_field(snapshot, &quantity_id, n_comp)
        .ok_or_else(|| ApiError::not_found(format!("field '{}' not available", quantity_id)))?;
    let fem_field = extract_fem_field(snapshot, &quantity_id, n_comp);
    let sampling_method = if fem_field.is_some() {
        "fem_tetra_volume_projection_conservative"
    } else if resolved.adaptive {
        "fdm_layer_projection_adaptive_nearest"
    } else {
        "fdm_layer_projection_nearest"
    };
    let component = component_label(&resolved.component);
    let component_cache_token = format!(
        "{component}:method={sampling_method}:tol={}:min={}",
        resolved
            .error_tolerance
            .map(|value| value.to_bits().to_string())
            .unwrap_or_else(|| "none".to_string()),
        resolved.min_samples
    );
    let cache_key = scalar_projection_cache_key(
        &quantity_id,
        &session_id,
        field_revision,
        &gen_id,
        resolved.plane.as_str(),
        resolved.x_size,
        resolved.y_size,
        &component_cache_token,
        resolved.reduction.as_str(),
        resolved.include_air_as_zero,
        resolved.samples,
        resolved.tile_x,
        resolved.tile_y,
        resolved.tile_size,
    );
    let etag_token = projection_etag_token(
        &quantity_id,
        &session_id,
        field_revision,
        &gen_id,
        &resolved,
        sampling_method,
    );
    let etag = crate::router_v2::handlers::shared::stable_strong_etag(&etag_token);
    drop(guard);

    {
        let mut cache = state.quantity_data_plane.scalar_slice_cache.lock().await;
        if let Some(cached) = cache.get(&cache_key) {
            return Ok(
                crate::router_v2::handlers::shared::conditional_binary_response(
                    &headers,
                    &cached.etag,
                    cached.bytes.clone(),
                ),
            );
        }
    }

    let projection = compute_projection(&fdm_field, fem_field.as_ref(), &resolved)?;
    let binary = serialize_field_vector_binary_v2(
        &quantity_id,
        1,
        [projection.x_size, projection.y_size, 1],
        &projection.scalar_values,
    )
    .map_err(ApiError::internal)?;
    {
        let mut cache = state.quantity_data_plane.scalar_slice_cache.lock().await;
        cache.insert(cache_key, binary.clone(), etag.clone());
    }

    Ok(crate::router_v2::handlers::shared::conditional_binary_response(&headers, &etag, binary))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/fields/{quantity_id}/projection/profile",
    params(
        ("quantity_id" = String, Path, description = "Quantity identifier"),
        FieldProjectionProfileQuery,
    ),
    responses(
        (status = 200, description = "Depth-resolved FEM projection profile for one raster pixel", body = FieldProjectionProfile),
        (status = 400, description = "Invalid query parameters"),
        (status = 404, description = "Field not found"),
        (status = 409, description = "Projection profile requires nodal FEM field and tetrahedral mesh"),
    ),
    tag = "data"
)]
pub async fn get_field_projection_profile(
    State(state): State<Arc<AppState>>,
    AxumPath(quantity_id): AxumPath<String>,
    Query(query): Query<FieldProjectionProfileQuery>,
) -> Result<Json<FieldProjectionProfile>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    let response = get_field_projection_profile_unfenced(
        State(state.clone()),
        AxumPath(quantity_id),
        Query(query),
    )
    .await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(response)
}

async fn get_field_projection_profile_unfenced(
    State(state): State<Arc<AppState>>,
    AxumPath(quantity_id): AxumPath<String>,
    Query(query): Query<FieldProjectionProfileQuery>,
) -> Result<Json<FieldProjectionProfile>, ApiError> {
    let guard = state.current_live_state.read().await;
    let snapshot = guard
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;

    let spec = quantity_spec(&quantity_id);
    let n_comp: usize = spec.map(|s| s.n_comp as usize).unwrap_or(3);
    let resolved = resolve_projection_profile_query(&query, n_comp)?;
    let field_revision = field_quantity_revision(snapshot, &quantity_id);
    let gen_id = domain_generation_id(snapshot);
    let fem_field = extract_fem_field(snapshot, &quantity_id, n_comp).ok_or_else(|| {
        ApiError::conflict(
            "projection profile requires a nodal FEM field matching the current mesh",
        )
    })?;
    drop(guard);

    let profile = fem_projection_profile(&fem_field, &resolved)?;
    let sample_count = profile.samples.len() as u32;
    let truncated = sample_count >= resolved.max_samples;
    Ok(Json(FieldProjectionProfile {
        quantity_id: quantity_id.clone(),
        component: component_label(&resolved.component),
        plane: resolved.plane.as_str().to_string(),
        field_revision,
        domain_generation_id: gen_id,
        sampling_method: profile.sampling_method.to_string(),
        pixel_x: resolved.pixel_x,
        pixel_y: resolved.pixel_y,
        x_pixels: resolved.x_size,
        y_pixels: resolved.y_size,
        u: profile.u,
        v: profile.v,
        bounds: Some(FieldSliceBounds {
            u_min: profile.u_min,
            u_max: profile.u_max,
            v_min: profile.v_min,
            v_max: profile.v_max,
        }),
        sample_count,
        truncated,
        samples: profile
            .samples
            .into_iter()
            .map(|sample| FieldProjectionProfileSample {
                element_index: sample.element_index,
                marker: sample.marker,
                normal_coord: sample.normal_coord,
                value: sample.value,
                measure: sample.measure,
            })
            .collect(),
    }))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/fields/{quantity_id}/projection/empty-mask",
    params(
        ("quantity_id" = String, Path, description = "Quantity identifier"),
        FieldProjectionQuery,
    ),
    responses(
        (status = 200, description = "Binary projected empty-column mask, one byte per raster cell", content_type = "application/octet-stream"),
        (status = 304, description = "Not modified"),
        (status = 400, description = "Invalid query parameters"),
        (status = 404, description = "Field not found"),
    ),
    tag = "data"
)]
pub async fn get_field_projection_empty_mask(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(quantity_id): AxumPath<String>,
    Query(query): Query<FieldProjectionQuery>,
) -> Result<axum::response::Response, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    let response = get_field_projection_empty_mask_unfenced(
        State(state.clone()),
        headers,
        AxumPath(quantity_id),
        Query(query),
    )
    .await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(response)
}

async fn get_field_projection_empty_mask_unfenced(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(quantity_id): AxumPath<String>,
    Query(query): Query<FieldProjectionQuery>,
) -> Result<axum::response::Response, ApiError> {
    let guard = state.current_live_state.read().await;
    let snapshot = guard
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;

    let spec = quantity_spec(&quantity_id);
    let n_comp: usize = spec.map(|s| s.n_comp as usize).unwrap_or(3);
    let resolved = resolve_projection_query(&query, n_comp)?;
    let field_revision = field_quantity_revision(snapshot, &quantity_id);
    let gen_id = domain_generation_id(snapshot);
    let session_id = snapshot.session.session_id.clone();
    let fdm_field = extract_fdm_field(snapshot, &quantity_id, n_comp)
        .ok_or_else(|| ApiError::not_found(format!("field '{}' not available", quantity_id)))?;
    let fem_field = extract_fem_field(snapshot, &quantity_id, n_comp);
    let sampling_method = if fem_field.is_some() {
        "fem_tetra_volume_projection_conservative"
    } else if resolved.adaptive {
        "fdm_layer_projection_adaptive_nearest"
    } else {
        "fdm_layer_projection_nearest"
    };
    let component = component_label(&resolved.component);
    let component_cache_token = format!(
        "{component}:method={sampling_method}:tol={}:min={}",
        resolved
            .error_tolerance
            .map(|value| value.to_bits().to_string())
            .unwrap_or_else(|| "none".to_string()),
        resolved.min_samples
    );
    let cache_key = projection_empty_mask_cache_key(
        &quantity_id,
        &session_id,
        field_revision,
        &gen_id,
        resolved.plane.as_str(),
        resolved.x_size,
        resolved.y_size,
        &component_cache_token,
        resolved.reduction.as_str(),
        resolved.include_air_as_zero,
        resolved.samples,
        resolved.tile_x,
        resolved.tile_y,
        resolved.tile_size,
    );
    let etag_token = projection_etag_token(
        &quantity_id,
        &session_id,
        field_revision,
        &gen_id,
        &resolved,
        sampling_method,
    );
    let etag =
        crate::router_v2::handlers::shared::stable_strong_etag(&format!("empty-mask:{etag_token}"));
    drop(guard);

    {
        let mut cache = state.quantity_data_plane.scalar_slice_cache.lock().await;
        if let Some(cached) = cache.get(&cache_key) {
            return Ok(
                crate::router_v2::handlers::shared::conditional_binary_response(
                    &headers,
                    &cached.etag,
                    cached.bytes.clone(),
                ),
            );
        }
    }

    let projection = compute_projection(&fdm_field, fem_field.as_ref(), &resolved)?;
    let binary = projection.empty_mask;
    {
        let mut cache = state.quantity_data_plane.scalar_slice_cache.lock().await;
        cache.insert(cache_key, binary.clone(), etag.clone());
    }

    Ok(crate::router_v2::handlers::shared::conditional_binary_response(&headers, &etag, binary))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/fields/{quantity_id}/samples/slice/matrix.json",
    params(
        ("quantity_id" = String, Path, description = "Quantity identifier"),
        FieldSliceMatrixQuery,
    ),
    responses(
        (status = 200, description = "Debug JSON 2D slice matrix", body = FieldMatrixResponse),
        (status = 304, description = "Not modified"),
        (status = 400, description = "Invalid query parameters"),
        (status = 404, description = "Field not found"),
        (status = 409, description = "Requested FEM mode requires mesh/field parity"),
    ),
    tag = "data"
)]
pub async fn get_field_slice_matrix_json(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(quantity_id): AxumPath<String>,
    Query(query): Query<FieldSliceMatrixQuery>,
) -> Result<axum::response::Response, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    let response = get_field_slice_matrix_json_unfenced(
        State(state.clone()),
        headers,
        AxumPath(quantity_id),
        Query(query),
    )
    .await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(response)
}

async fn get_field_slice_matrix_json_unfenced(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(quantity_id): AxumPath<String>,
    Query(query): Query<FieldSliceMatrixQuery>,
) -> Result<axum::response::Response, ApiError> {
    let (etag, matrix) = build_slice_matrix(&state, &quantity_id, &query).await?;
    Ok(
        crate::router_v2::handlers::shared::conditional_json_response(
            &headers,
            &etag,
            &matrix.response,
        ),
    )
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/fields/{quantity_id}/projection/matrix.json",
    params(
        ("quantity_id" = String, Path, description = "Quantity identifier"),
        FieldProjectionMatrixQuery,
    ),
    responses(
        (status = 200, description = "Debug JSON 2D projection matrix", body = FieldMatrixResponse),
        (status = 304, description = "Not modified"),
        (status = 400, description = "Invalid query parameters"),
        (status = 404, description = "Field not found"),
    ),
    tag = "data"
)]
pub async fn get_field_projection_matrix_json(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(quantity_id): AxumPath<String>,
    Query(query): Query<FieldProjectionMatrixQuery>,
) -> Result<axum::response::Response, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    let response = get_field_projection_matrix_json_unfenced(
        State(state.clone()),
        headers,
        AxumPath(quantity_id),
        Query(query),
    )
    .await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(response)
}

async fn get_field_projection_matrix_json_unfenced(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(quantity_id): AxumPath<String>,
    Query(query): Query<FieldProjectionMatrixQuery>,
) -> Result<axum::response::Response, ApiError> {
    let (etag, matrix) = build_projection_matrix(&state, &quantity_id, &query).await?;
    Ok(
        crate::router_v2::handlers::shared::conditional_json_response(
            &headers,
            &etag,
            &matrix.response,
        ),
    )
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/fields/{quantity_id}/samples/slice/render.png",
    params(
        ("quantity_id" = String, Path, description = "Quantity identifier"),
        FieldRenderPngQuery,
    ),
    responses(
        (status = 200, description = "Diagnostic PNG for a 2D slice", content_type = "image/png"),
        (status = 304, description = "Not modified"),
        (status = 400, description = "Invalid query parameters"),
        (status = 404, description = "Field not found"),
        (status = 409, description = "Requested FEM mode requires mesh/field parity"),
    ),
    tag = "data"
)]
pub async fn get_field_slice_render_png(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(quantity_id): AxumPath<String>,
    Query(query): Query<FieldRenderPngQuery>,
) -> Result<axum::response::Response, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    let response = get_field_slice_render_png_unfenced(
        State(state.clone()),
        headers,
        AxumPath(quantity_id),
        Query(query),
    )
    .await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(response)
}

async fn get_field_slice_render_png_unfenced(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(quantity_id): AxumPath<String>,
    Query(query): Query<FieldRenderPngQuery>,
) -> Result<axum::response::Response, ApiError> {
    let matrix_query = FieldSliceMatrixQuery {
        plane: query.plane,
        component: query.component.clone(),
        color_mode: query.color_mode.clone(),
        cut_world: query.cut_world,
        cut_norm: query.cut_norm,
        mode: query.mode.clone(),
        thickness_world: query.thickness_world,
        aggregation: query.aggregation.clone(),
        x_size: query.x_size,
        y_size: query.y_size,
        max_points: query.max_points,
        samples: query.samples,
        format: Some("both".to_string()),
    };
    let (matrix_etag, matrix) = build_slice_matrix(&state, &quantity_id, &matrix_query).await?;
    let png = encode_png_from_matrix(&matrix, &query)?;
    let render_etag = matrix_hash(&format!(
        "render:{}:colormap={}:auto={}:vmin={}:vmax={}:alpha={}:mesh={}:arrows={}",
        matrix_etag,
        query.colormap.as_deref().unwrap_or("viridis"),
        query.auto_scale.as_deref().unwrap_or("slice"),
        query
            .vmin
            .map_or_else(|| "none".to_string(), |value| value.to_bits().to_string()),
        query
            .vmax
            .map_or_else(|| "none".to_string(), |value| value.to_bits().to_string()),
        u8::from(query.alpha_mask.unwrap_or(true)),
        u8::from(query.show_mesh.unwrap_or(false)),
        u8::from(query.show_arrows.unwrap_or(false)),
    ));
    let mut response =
        crate::router_v2::handlers::shared::conditional_binary_response_with_content_type(
            &headers,
            &render_etag,
            png,
            HeaderValue::from_static("image/png"),
        );
    insert_matrix_headers(
        &mut response,
        &matrix_etag,
        &matrix.response.sampling_method,
    );
    Ok(response)
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/fields/{quantity_id}/projection/render.png",
    params(
        ("quantity_id" = String, Path, description = "Quantity identifier"),
        FieldRenderPngQuery,
    ),
    responses(
        (status = 200, description = "Diagnostic PNG for a 2D projection", content_type = "image/png"),
        (status = 304, description = "Not modified"),
        (status = 400, description = "Invalid query parameters"),
        (status = 404, description = "Field not found"),
    ),
    tag = "data"
)]
pub async fn get_field_projection_render_png(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(quantity_id): AxumPath<String>,
    Query(query): Query<FieldRenderPngQuery>,
) -> Result<axum::response::Response, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    let response = get_field_projection_render_png_unfenced(
        State(state.clone()),
        headers,
        AxumPath(quantity_id),
        Query(query),
    )
    .await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(response)
}

async fn get_field_projection_render_png_unfenced(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(quantity_id): AxumPath<String>,
    Query(query): Query<FieldRenderPngQuery>,
) -> Result<axum::response::Response, ApiError> {
    let matrix_query = FieldProjectionMatrixQuery {
        plane: query.plane,
        component: query.component.clone(),
        color_mode: query.color_mode.clone(),
        mode: query
            .mode
            .clone()
            .or_else(|| Some("projection".to_string())),
        aggregation: query.aggregation.clone(),
        reduction: query.reduction.clone(),
        include_air_as_zero: query.include_air_as_zero,
        samples: query.samples,
        adaptive: query.adaptive,
        error_tolerance: query.error_tolerance,
        min_samples: query.min_samples,
        x_size: query.x_size,
        y_size: query.y_size,
        max_points: query.max_points,
        format: Some("values".to_string()),
    };
    let (matrix_etag, matrix) =
        build_projection_matrix(&state, &quantity_id, &matrix_query).await?;
    let png = encode_png_from_matrix(&matrix, &query)?;
    let render_etag = matrix_hash(&format!(
        "render:{}:colormap={}:auto={}:vmin={}:vmax={}:alpha={}:mesh={}:arrows={}",
        matrix_etag,
        query.colormap.as_deref().unwrap_or("viridis"),
        query.auto_scale.as_deref().unwrap_or("slice"),
        query
            .vmin
            .map_or_else(|| "none".to_string(), |value| value.to_bits().to_string()),
        query
            .vmax
            .map_or_else(|| "none".to_string(), |value| value.to_bits().to_string()),
        u8::from(query.alpha_mask.unwrap_or(true)),
        u8::from(query.show_mesh.unwrap_or(false)),
        u8::from(query.show_arrows.unwrap_or(false)),
    ));
    let mut response =
        crate::router_v2::handlers::shared::conditional_binary_response_with_content_type(
            &headers,
            &render_etag,
            png,
            HeaderValue::from_static("image/png"),
        );
    insert_matrix_headers(
        &mut response,
        &matrix_etag,
        &matrix.response.sampling_method,
    );
    Ok(response)
}

fn encode_png_from_matrix(
    matrix: &MatrixBuild,
    query: &FieldRenderPngQuery,
) -> Result<Vec<u8>, ApiError> {
    let mesh_lines: &[[f64; 4]] = if query.show_mesh.unwrap_or(false) {
        &matrix.mesh_lines
    } else {
        &[]
    };
    if let Some(rgba) = matrix.rgba_pixels.as_ref() {
        if mesh_lines.is_empty() {
            return encode_rgba_matrix_png(
                matrix.response.x_size,
                matrix.response.y_size,
                rgba,
                &matrix.mask_flat,
                query.alpha_mask.unwrap_or(true),
            );
        }
        return encode_rgba_matrix_png_with_lines(
            matrix.response.x_size,
            matrix.response.y_size,
            rgba,
            &matrix.mask_flat,
            query.alpha_mask.unwrap_or(true),
            mesh_lines,
        );
    }
    let values = matrix.scalar_values.as_ref().ok_or_else(|| {
        ApiError::internal("render_png: scalar matrix values missing for PNG render")
    })?;
    if mesh_lines.is_empty() {
        return encode_scalar_png(
            matrix.response.x_size,
            matrix.response.y_size,
            values,
            &matrix.mask_flat,
            query.colormap.as_deref().unwrap_or("viridis"),
            AutoScaleMode::parse(query.auto_scale.as_deref())?,
            query.vmin,
            query.vmax,
            query.alpha_mask.unwrap_or(true),
        );
    }
    encode_scalar_png_with_lines(
        matrix.response.x_size,
        matrix.response.y_size,
        values,
        &matrix.mask_flat,
        query.colormap.as_deref().unwrap_or("viridis"),
        AutoScaleMode::parse(query.auto_scale.as_deref())?,
        query.vmin,
        query.vmax,
        query.alpha_mask.unwrap_or(true),
        mesh_lines,
    )
}

fn insert_matrix_headers(
    response: &mut axum::response::Response,
    matrix_hash: &str,
    sampling_method: &str,
) {
    if let Ok(value) = HeaderValue::from_str(matrix_hash) {
        response
            .headers_mut()
            .insert(HeaderName::from_static("x-fullmag-matrix-hash"), value);
    }
    if let Ok(value) = HeaderValue::from_str(sampling_method) {
        response
            .headers_mut()
            .insert(HeaderName::from_static("x-fullmag-sampling-method"), value);
    }
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/fields/{quantity_id}/samples/slice/meta",
    params(
        ("quantity_id" = String, Path, description = "Quantity identifier"),
        FieldSliceQuery,
    ),
    responses(
        (status = 200, description = "Slice metadata with resolved parameters and binary URLs", body = FieldSliceMeta),
        (status = 304, description = "Not modified"),
        (status = 400, description = "Invalid query parameters"),
        (status = 404, description = "Field not found"),
        (status = 409, description = "Slice requires mesh topology (FEM only)"),
    ),
    tag = "data"
)]
pub async fn get_field_slice_meta(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(quantity_id): AxumPath<String>,
    Query(query): Query<FieldSliceQuery>,
) -> Result<axum::response::Response, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    let response = get_field_slice_meta_unfenced(
        State(state.clone()),
        headers,
        AxumPath(quantity_id),
        Query(query),
    )
    .await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(response)
}

async fn get_field_slice_meta_unfenced(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(quantity_id): AxumPath<String>,
    Query(query): Query<FieldSliceQuery>,
) -> Result<axum::response::Response, ApiError> {
    let guard = state.current_live_state.read().await;
    let snapshot = guard
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;

    let spec = quantity_spec(&quantity_id);
    let n_comp: usize = spec.map(|s| s.n_comp as usize).unwrap_or(3);

    let resolved = resolve_slice_query(&query, n_comp)?;
    let is_fem = is_fem_runtime(snapshot);
    if is_fem && !fem_topology_available(snapshot) {
        return Err(ApiError::conflict(
            "quantity slice requires mesh topology for FEM runtime",
        ));
    }

    let field_revision = field_quantity_revision(snapshot, &quantity_id);
    let gen_id = domain_generation_id(snapshot);
    let session_id = snapshot.session.session_id.clone();

    let fdm_field = extract_fdm_field(snapshot, &quantity_id, n_comp)
        .ok_or_else(|| ApiError::not_found(format!("field '{}' not available", quantity_id)))?;
    let fem_field = extract_fem_field(snapshot, &quantity_id, n_comp);

    drop(guard);
    let spatial_index = if let Some(fem_field) = fem_field.as_ref() {
        Some(
            get_or_build_fem_spatial_index(
                &state,
                &quantity_id,
                &gen_id,
                resolved.plane,
                fem_field,
            )
            .await,
        )
    } else {
        None
    };

    // Perform slice outside lock
    let slice_result = if let Some(fem_field) = fem_field.as_ref() {
        fem_tetra_linear_slice(fem_field, &resolved, spatial_index.as_deref())?
    } else if is_fem {
        fem_slice_fallback(&fdm_field, &resolved)?
    } else {
        fdm_slice(&fdm_field, &resolved)?
    };
    let response_cut_norm = cut_norm_from_world(
        slice_result.cut_world,
        fem_field
            .as_ref()
            .and_then(|field| fem_normal_bounds_from_nodes(&field.nodes, resolved.plane))
            .or_else(|| fdm_normal_bounds(&fdm_field, resolved.plane)),
        resolved.cut_norm,
    );

    let scalar_etag_token = slice_etag_token(
        &quantity_id,
        &session_id,
        field_revision,
        &gen_id,
        &resolved,
    );
    let scalar_etag = crate::router_v2::handlers::shared::stable_strong_etag(&scalar_etag_token);

    let meta_etag_token = format!("meta:{}", scalar_etag_token);
    let meta_etag = crate::router_v2::handlers::shared::stable_strong_etag(&meta_etag_token);

    let mut arrows_query = resolved.clone();
    arrows_query.component = ComponentSelection::Full;
    arrows_query.include_arrows = true;
    let arrows_etag_token = format!(
        "arrows:{}",
        slice_etag_token(
            &quantity_id,
            &session_id,
            field_revision,
            &gen_id,
            &arrows_query,
        )
    );
    let arrows_etag = crate::router_v2::handlers::shared::stable_strong_etag(&arrows_etag_token);

    let comp_label = component_label(&resolved.component);
    let plane_str = resolved.plane.as_str().to_string();
    let cut_kind = if query.cut_world.is_some() {
        "world"
    } else {
        "normalized"
    };

    // Build canonical href parameters for binary endpoints
    let comp_param = urlencoding(&comp_label);
    let plane_param = urlencoding(&plane_str);
    let cut_param = if query.cut_world.is_some() {
        resolved
            .cut_world
            .map(|value| format!("cut_world={value}"))
            .unwrap_or_else(|| format!("cut_norm={response_cut_norm:.6}"))
    } else {
        format!("cut_norm={response_cut_norm:.6}")
    };
    let size_param = format!("x_size={}&y_size={}", resolved.x_size, resolved.y_size);

    let scalar_href = format!(
        "/v2/sessions/current/data/fields/{}/samples/slice/scalar?plane={}&component={}&{}&{}",
        urlencoding(&quantity_id),
        plane_param,
        comp_param,
        cut_param,
        size_param
    );
    let arrows_href = if resolved.include_arrows {
        Some(format!(
            "/v2/sessions/current/data/fields/{}/samples/slice/arrows?plane={}&component=full&{}&{}&arrow_every={}&max_arrows={}",
            urlencoding(&quantity_id),
            plane_param,
            cut_param,
            size_param,
            resolved.arrow_every,
            resolved.max_arrows
        ))
    } else {
        None
    };

    let meta = FieldSliceMeta {
        quantity_id: quantity_id.clone(),
        component: comp_label,
        plane: plane_str,
        cut_kind: cut_kind.to_string(),
        cut_norm: response_cut_norm,
        cut_world: slice_result.cut_world,
        field_revision,
        domain_generation_id: gen_id,
        sampling_method: slice_result.sampling_method.to_string(),
        etag: meta_etag.clone(),
        slice_revision: meta_etag_token.clone(),
        x_pixels: slice_result.x_size,
        y_pixels: slice_result.y_size,
        grid: FieldSliceGrid {
            x_size: slice_result.x_size,
            y_size: slice_result.y_size,
            point_count: slice_result.x_size * slice_result.y_size,
        },
        bounds: Some(FieldSliceBounds {
            u_min: slice_result.u_min,
            u_max: slice_result.u_max,
            v_min: slice_result.v_min,
            v_max: slice_result.v_max,
        }),
        scalar: FieldSliceBinaryDescriptor {
            available: true,
            n_comp: slice_result.n_comp_out as u8,
            point_count: slice_result.x_size * slice_result.y_size,
            min: Some(slice_result.min),
            max: Some(slice_result.max),
            etag: Some(scalar_etag.clone()),
            href: Some(scalar_href),
        },
        arrows: FieldSliceBinaryDescriptor {
            available: resolved.include_arrows && slice_result.arrow_count > 0,
            n_comp: 2,
            point_count: slice_result.arrow_count as u32,
            min: None,
            max: None,
            etag: if resolved.include_arrows {
                Some(arrows_etag)
            } else {
                None
            },
            href: arrows_href,
        },
    };

    Ok(crate::router_v2::handlers::shared::conditional_json_response(&headers, &meta_etag, &meta))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/fields/{quantity_id}/samples/slice/scalar",
    params(
        ("quantity_id" = String, Path, description = "Quantity identifier"),
        FieldSliceQuery,
    ),
    responses(
        (status = 200, description = "Binary FMVP v2 2D scalar slice", content_type = "application/octet-stream"),
        (status = 304, description = "Not modified"),
        (status = 400, description = "Invalid query parameters"),
        (status = 404, description = "Field not found"),
        (status = 409, description = "Slice requires mesh topology"),
    ),
    tag = "data"
)]
pub async fn get_field_slice_scalar(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(quantity_id): AxumPath<String>,
    Query(query): Query<FieldSliceQuery>,
) -> Result<axum::response::Response, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    let response = get_field_slice_scalar_unfenced(
        State(state.clone()),
        headers,
        AxumPath(quantity_id),
        Query(query),
    )
    .await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(response)
}

async fn get_field_slice_scalar_unfenced(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(quantity_id): AxumPath<String>,
    Query(query): Query<FieldSliceQuery>,
) -> Result<axum::response::Response, ApiError> {
    let guard = state.current_live_state.read().await;
    let snapshot = guard
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;

    let spec = quantity_spec(&quantity_id);
    let n_comp: usize = spec.map(|s| s.n_comp as usize).unwrap_or(3);

    let mut resolved = resolve_slice_query(&query, n_comp)?;
    resolved.include_arrows = false;
    let is_fem = is_fem_runtime(snapshot);
    if is_fem && !fem_topology_available(snapshot) {
        return Err(ApiError::conflict(
            "quantity slice requires mesh topology for FEM runtime",
        ));
    }
    let field_revision = field_quantity_revision(snapshot, &quantity_id);
    let gen_id = domain_generation_id(snapshot);
    let session_id = snapshot.session.session_id.clone();

    let fdm_field = extract_fdm_field(snapshot, &quantity_id, n_comp)
        .ok_or_else(|| ApiError::not_found(format!("field '{}' not available", quantity_id)))?;
    let fem_field = extract_fem_field(snapshot, &quantity_id, n_comp);

    let component = component_label(&resolved.component);
    let cache_key = slice_cache_key(
        &quantity_id,
        &session_id,
        field_revision,
        &gen_id,
        resolved.plane.as_str(),
        &slice_cut_cache_key(&resolved),
        resolved.x_size,
        resolved.y_size,
        &component,
        resolved.include_arrows,
        resolved.arrow_every,
        resolved.max_arrows,
    );
    let etag_token = slice_etag_token(
        &quantity_id,
        &session_id,
        field_revision,
        &gen_id,
        &resolved,
    );
    let etag = crate::router_v2::handlers::shared::stable_strong_etag(&etag_token);

    drop(guard);
    let spatial_index = if let Some(fem_field) = fem_field.as_ref() {
        Some(
            get_or_build_fem_spatial_index(
                &state,
                &quantity_id,
                &gen_id,
                resolved.plane,
                fem_field,
            )
            .await,
        )
    } else {
        None
    };

    {
        let mut cache = state.quantity_data_plane.scalar_slice_cache.lock().await;
        if let Some(cached) = cache.get(&cache_key) {
            let mut resp = crate::router_v2::handlers::shared::conditional_binary_response(
                &headers,
                &cached.etag,
                cached.bytes.clone(),
            );
            if let Ok(v) = HeaderValue::from_str(&field_revision.to_string()) {
                resp.headers_mut()
                    .insert(axum::http::HeaderName::from_static(HDR_FIELD_REVISION), v);
            }
            return Ok(resp);
        }
    }

    let slice_result = if let Some(fem_field) = fem_field.as_ref() {
        fem_tetra_linear_slice(fem_field, &resolved, spatial_index.as_deref())?
    } else if is_fem {
        fem_slice_fallback(&fdm_field, &resolved)?
    } else {
        fdm_slice(&fdm_field, &resolved)?
    };

    let grid = [resolved.x_size, resolved.y_size, 1];
    let binary = serialize_field_vector_binary_v2(
        &quantity_id,
        slice_result.n_comp_out,
        grid,
        &slice_result.scalar_values,
    )
    .map_err(ApiError::internal)?;

    {
        let mut cache = state.quantity_data_plane.scalar_slice_cache.lock().await;
        cache.insert(cache_key, binary.clone(), etag.clone());
    }

    let mut resp =
        crate::router_v2::handlers::shared::conditional_binary_response(&headers, &etag, binary);
    if let Ok(v) = HeaderValue::from_str(&field_revision.to_string()) {
        resp.headers_mut()
            .insert(axum::http::HeaderName::from_static(HDR_FIELD_REVISION), v);
    }
    Ok(resp)
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/fields/{quantity_id}/samples/slice/arrows",
    params(
        ("quantity_id" = String, Path, description = "Quantity identifier"),
        FieldSliceQuery,
    ),
    responses(
        (status = 200, description = "Binary FMVP v2 2D arrow (u,v) pairs", content_type = "application/octet-stream"),
        (status = 304, description = "Not modified"),
        (status = 400, description = "Invalid query parameters"),
        (status = 404, description = "Field not found"),
        (status = 409, description = "Slice requires mesh topology"),
    ),
    tag = "data"
)]
pub async fn get_field_slice_arrows(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(quantity_id): AxumPath<String>,
    Query(query): Query<FieldSliceQuery>,
) -> Result<axum::response::Response, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    let response = get_field_slice_arrows_unfenced(
        State(state.clone()),
        headers,
        AxumPath(quantity_id),
        Query(query),
    )
    .await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(response)
}

async fn get_field_slice_arrows_unfenced(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(quantity_id): AxumPath<String>,
    Query(mut query): Query<FieldSliceQuery>,
) -> Result<axum::response::Response, ApiError> {
    // Arrows always use the full vector
    query.component = Some("full".to_string());
    query.include_arrows = Some(true);

    let guard = state.current_live_state.read().await;
    let snapshot = guard
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;

    let spec = quantity_spec(&quantity_id);
    let n_comp: usize = spec.map(|s| s.n_comp as usize).unwrap_or(3);

    let mut resolved = resolve_slice_query(&query, n_comp)?;
    resolved.component = ComponentSelection::Full;
    resolved.include_arrows = true;
    let is_fem = is_fem_runtime(snapshot);
    if is_fem && !fem_topology_available(snapshot) {
        return Err(ApiError::conflict(
            "quantity slice requires mesh topology for FEM runtime",
        ));
    }
    let field_revision = field_quantity_revision(snapshot, &quantity_id);
    let gen_id = domain_generation_id(snapshot);
    let session_id = snapshot.session.session_id.clone();

    let fdm_field = extract_fdm_field(snapshot, &quantity_id, n_comp)
        .ok_or_else(|| ApiError::not_found(format!("field '{}' not available", quantity_id)))?;
    let fem_field = extract_fem_field(snapshot, &quantity_id, n_comp);

    let cache_key = slice_cache_key(
        &quantity_id,
        &session_id,
        field_revision,
        &gen_id,
        resolved.plane.as_str(),
        &slice_cut_cache_key(&resolved),
        resolved.x_size,
        resolved.y_size,
        "full",
        true,
        resolved.arrow_every,
        resolved.max_arrows,
    );
    let etag_token = format!(
        "arrows:{}",
        slice_etag_token(
            &quantity_id,
            &session_id,
            field_revision,
            &gen_id,
            &resolved
        )
    );
    let etag = crate::router_v2::handlers::shared::stable_strong_etag(&etag_token);

    drop(guard);
    let spatial_index = if let Some(fem_field) = fem_field.as_ref() {
        Some(
            get_or_build_fem_spatial_index(
                &state,
                &quantity_id,
                &gen_id,
                resolved.plane,
                fem_field,
            )
            .await,
        )
    } else {
        None
    };

    {
        let mut cache = state.quantity_data_plane.arrow_slice_cache.lock().await;
        if let Some(cached) = cache.get(&cache_key) {
            return Ok(
                crate::router_v2::handlers::shared::conditional_binary_response(
                    &headers,
                    &cached.etag,
                    cached.bytes.clone(),
                ),
            );
        }
    }

    let slice_result = if let Some(fem_field) = fem_field.as_ref() {
        fem_tetra_linear_slice(fem_field, &resolved, spatial_index.as_deref())?
    } else if is_fem {
        fem_slice_fallback(&fdm_field, &resolved)?
    } else {
        fdm_slice(&fdm_field, &resolved)?
    };

    let arrow_count = slice_result.arrow_count as u32;
    let binary = serialize_field_vector_binary_v2(
        &quantity_id,
        2,
        [arrow_count, 1, 1],
        &slice_result.arrow_values,
    )
    .map_err(ApiError::internal)?;

    {
        let mut cache = state.quantity_data_plane.arrow_slice_cache.lock().await;
        cache.insert(cache_key, binary.clone(), etag.clone());
    }

    Ok(crate::router_v2::handlers::shared::conditional_binary_response(&headers, &etag, binary))
}

// ── URL encoding helper ───────────────────────────────────────────────────────

fn urlencoding(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for byte in s.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => {
                out.push('%');
                out.push_str(&format!("{:02X}", byte));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn expands_only_exact_conductor_cells_inside_the_fdm_grid() {
        let indices = super::expand_fdm_transport_cell_ranges(&[[1, 3], [5, 7]], 8).unwrap();
        assert_eq!(indices, [1, 2, 5, 6]);
        for invalid in [[[1, 4], [3, 7]], [[1, 4], [7, 9]], [[1, 4], [7, 7]]] {
            assert!(super::expand_fdm_transport_cell_ranges(&invalid, 8).is_err());
        }
    }

    #[test]
    fn artifact_response_headers_follow_owned_scope_on_200_and_304() {
        use crate::router_v2::handlers::data::artifact_field_carrier::{
            ArtifactSampleCarrier, ArtifactSampleIdentity,
        };
        use crate::schemas::fields::{ArtifactFieldOwnerBinding, ArtifactSampleIndexing};
        use axum::http::{HeaderMap, StatusCode, header::{ETAG, IF_NONE_MATCH}};

        for (quantity, indexing, components, scope) in [
            ("V_electric", ArtifactSampleIndexing::SourceNodes, 1, "object"),
            ("J_charge", ArtifactSampleIndexing::Tet4CellLocalNodes, 3, "object"),
            ("H_ant", ArtifactSampleIndexing::SampleNodes, 3, "object"),
            ("H_ant", ArtifactSampleIndexing::SampleNodes, 3, "full"),
        ] {
            let owner = ArtifactFieldOwnerBinding {
                session_id: "header-session".into(), session_epoch: "header-epoch".into(),
                request_scope_epoch: "header-scope".into(), run_id: "header-run".into(),
                runtime_stage_id: "header-runtime-stage".into(), authored_stage_id: "inspect".into(),
                module_id: "transport".into(), object_id: "antenna".into(), output_id: "inspection".into(),
                source_digest: format!("sha256:{}", "b".repeat(64)),
                content_digest: format!("sha256:{}", "c".repeat(64)),
                observation_mesh_revision: 1, observation_topology_revision: 1,
                historical_inspection: true, accepted_artifact: None,
                native_mesh_identity: "native-mesh".into(), native_topology_identity: "native-topology".into(),
            };
            let identities = (0_u8..4).map(|local| match indexing {
                ArtifactSampleIndexing::SourceNodes => ArtifactSampleIdentity::SourceNode(10 + u64::from(local)),
                ArtifactSampleIndexing::Tet4CellLocalNodes => ArtifactSampleIdentity::CellLocal {
                    source_element_ordinal: 7, local_vertex_index: local, stable_vertex_id: 10 + u64::from(local),
                },
                ArtifactSampleIndexing::SampleNodes => ArtifactSampleIdentity::SampleOrdinal(u64::from(local)),
                _ => unreachable!(),
            }).collect();
            let carrier = std::sync::Arc::new(ArtifactSampleCarrier {
                owner, sample_carrier: None, carrier_scope_kind: scope.into(),
                carrier_scope_id: (scope == "object").then(|| "antenna".into()),
                indexing, positions_xyz_m: vec![[0., 0., 0.], [1e-6, 0., 0.],
                    [0., 1e-6, 0.], [0., 0., 1e-6]],
                sample_identity: identities,
                // This response serializes FMVP samples, not a topology response.
                topology: None, carrier_digest: "a".repeat(64),
                carrier_revision: u64::from_le_bytes([0xaa; 8]),
            });
            let field = ResolvedSpatialField::from_artifact_samples(
                quantity, vec![1.; 4 * components], carrier, 3,
            ).unwrap();
            let locator = crate::router_v2::handlers::data::inspection_field_provider::locator(&field).unwrap();
            // "full" is a supported complete-carrier alias, even for an object-owned carrier.
            let query: FieldVectorQuery = serde_json::from_value(serde_json::json!({
                "component": "full", "scope_kind": "full",
                "carrier_id": locator.carrier_id, "stage_id": locator.owner.runtime_stage_id,
                "expected_carrier_revision": locator.carrier_revision,
                "expected_generation_id": locator.carrier_digest
            })).unwrap();
            let response = super::artifact_field_vector_response(&field, &query, &HeaderMap::new()).unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let mut conditional = HeaderMap::new();
            conditional.insert(IF_NONE_MATCH, response.headers().get(ETAG).unwrap().clone());
            let cached = super::artifact_field_vector_response(&field, &query, &conditional).unwrap();
            assert_eq!(cached.status(), StatusCode::NOT_MODIFIED);
            for response in [&response, &cached] {
                let headers = response.headers();
                assert_eq!(headers.get("x-fullmag-scope-kind").unwrap().to_str().unwrap(),
                    locator.carrier_scope_kind.as_str());
                assert_eq!(headers.get("x-fullmag-scope-id").map(|v| v.to_str().unwrap()),
                    locator.carrier_scope_id.as_deref());
                let hash = headers.get("x-fullmag-mesh-topology-hash").unwrap().to_str().unwrap();
                assert_eq!(hash.strip_prefix("sha256:").unwrap_or(hash), locator.carrier_digest.as_str());
                assert_eq!(headers.get("x-fullmag-encoding").unwrap().to_str().unwrap(), "FMVP;version=6");
                assert_eq!(headers.get("x-fullmag-n-comp").unwrap().to_str().unwrap(), components.to_string());
            }
        }
    }

    #[test]
    fn response_etag_tracks_source_and_representation_independently() {
        let etag = |digest, view, component, phase| {
            super::analysis_response_field_etag(
                "analysis:frequency-response:frequency-0000",
                digest, view, component, phase, b"binary",
            )
        };
        let baseline = etag("sha256:a", "complex", "full", 0.0);
        assert_eq!(baseline, etag("sha256:a", "complex", "full", 0.0));
        assert_ne!(baseline, etag("sha256:b", "complex", "full", 0.0));
        assert_ne!(baseline, etag("sha256:a", "real", "full", 0.0));
        assert_ne!(baseline, etag("sha256:a", "complex", "c0", 0.0));
        assert_ne!(baseline, etag("sha256:a", "complex", "full", 0.5));
        assert_ne!(baseline, super::analysis_response_field_etag(
            "analysis:frequency-response:frequency-0000",
            "sha256:a", "complex", "full", 0.0, b"changed",
        ));
    }

    use super::{
        analysis_complex_vector_view_values, analysis_frequency_response_view_values,
        AcceptedObservationFrameRef,
        apply_field_scope, decode_complex_f64_pairs_little_endian,
        domain_generation_id,
        insert_field_vector_binary_headers, is_fem_runtime, materializer_status,
        parse_analysis_eigen_mode_field_id, parse_analysis_frequency_response_field_id,
        parse_component, preview_cache_is_fresher, project_values, push_field_descriptor,
        resolve_field_scope, resolve_target_field_availability, resolve_transport_spatial_field,
        serialize_analysis_field_vector_binary, FieldFreshness, FieldMaterializationState,
        FieldVectorIndexing, FieldVectorQuery, ResolvedFieldScopeDomain,
        TargetFieldAvailabilityQuery,
    };
    use crate::router_v2::handlers::data::resolved_spatial_field::{
        resolve_current_spatial_field, ResolvedSpatialField, SpatialFieldSourceKind,
    };
    use crate::session::default_current_live_state;
    use crate::types::CurrentLiveSnapshotRequest;
    use fullmag_runner::{
        BackendCapabilities, FemMeshPartPayload, FemMeshPayload, LivePreviewField,
        ResolvedQuantityProviderRegistry, RuntimeEngineId,
    };

    fn snapshot_with_field_provider(quantity_id: &str) -> crate::types::SessionStateResponse {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(serde_json::json!({
            "session_id": "field-carrier-contract"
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

    fn snapshot_with_gpu_m1_live_field_provider() -> crate::types::SessionStateResponse {
        const LIVE_FIELDS: [&str; 5] = [
            "V_electric",
            "J_charge",
            "spin_potential",
            "spin_current_tensor",
            "torque_stt",
        ];
        let mut snapshot = snapshot_with_field_provider("V_electric");
        let capabilities = snapshot
            .capabilities
            .as_mut()
            .expect("field provider capabilities");
        capabilities.engine_id = RuntimeEngineId::FdmCuda;
        capabilities.preview_quantities = LIVE_FIELDS.iter().map(|id| (*id).to_string()).collect();
        capabilities.resolved_quantity_registry =
            Some(ResolvedQuantityProviderRegistry::from_resolved_plan(
                RuntimeEngineId::FdmCuda.as_str(),
                "double",
                LIVE_FIELDS,
                std::iter::empty::<&str>(),
            ));
        snapshot.metadata = Some(
            serde_json::json!({
                "artifact_layout": {
                    "backend": "fdm",
                    "grid_cells": [1, 1, 1]
                }
            })
            .into(),
        );
        snapshot
    }

    fn mark_field_provider_running(snapshot: &mut crate::types::SessionStateResponse) {
        snapshot.run = Some(crate::types::RunManifest {
            run_id: snapshot.session.run_id.clone(),
            session_id: snapshot.session.session_id.clone(),
            status: "running".into(),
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
        snapshot.live_state = Some(
            serde_json::from_value(serde_json::json!({
                "status": "running",
                "updated_at_unix_ms": 1,
                "latest_step": {
                    "step": 1,
                    "time": 1.0e-12,
                    "dt": 1.0e-12,
                    "e_ex": 0.0,
                    "e_demag": 0.0,
                    "e_ext": 0.0,
                    "e_total": 0.0,
                    "max_dm_dt": 0.0,
                    "max_h_eff": 0.0,
                    "wall_time_ns": 0,
                    "grid": [1, 1, 1],
                    "field_materialization_states": [],
                    "finished": false
                }
            }))
            .expect("running live state should deserialize"),
        );
    }

    #[test]
    fn requested_supported_field_waits_for_live_capture_even_when_not_selected() {
        let mut snapshot = snapshot_with_field_provider("H_demag");
        mark_field_provider_running(&mut snapshot);
        assert_eq!(snapshot.display_selection.selection.quantity, "m");

        assert!(super::active_run_field_request_pending(
            &snapshot,
            None,
            "H_demag",
        ));
        assert!(!super::active_run_field_request_pending(
            &snapshot,
            Some("historical-stage"),
            "H_demag",
        ));
        assert!(!super::active_run_field_request_pending(
            &snapshot,
            None,
            "unknown-field",
        ));

        let mut torque_snapshot = snapshot_with_field_provider("torque");
        mark_field_provider_running(&mut torque_snapshot);
        assert!(super::active_run_field_request_pending(
            &torque_snapshot,
            None,
            "torque",
        ));

        let mut failed_materialization = snapshot.clone();
        failed_materialization
            .live_state
            .as_mut()
            .unwrap()
            .latest_step
            .field_materialization_states
            .push(fullmag_runner::LiveFieldMaterializationStatus {
                quantity: "H_demag".into(),
                source_step: 1,
                request_revision: 1,
                state: fullmag_runner::LiveFieldMaterializationState::Error,
                error: Some("capture failed".into()),
            });
        assert!(!super::active_run_field_request_pending(
            &failed_materialization,
            None,
            "H_demag",
        ));

        snapshot.live_state.as_mut().unwrap().status = "completed".into();
        assert!(!super::active_run_field_request_pending(
            &snapshot,
            None,
            "H_demag",
        ));
    }

    #[test]
    fn same_run_replacement_generation_does_not_hide_active_field_provider() {
        let mut snapshot = snapshot_with_field_provider("H_demag");
        mark_field_provider_running(&mut snapshot);
        assert!(super::active_run_field_request_pending(
            &snapshot,
            None,
            "H_demag",
        ));

        snapshot.accepted_terminal_field_generation =
            Some(crate::types::CurrentLiveFieldGeneration {
                run_id: snapshot.session.run_id.clone(),
                sequence: 1,
            });
        assert!(super::active_run_field_request_pending(
            &snapshot,
            None,
            "H_demag",
        ));

        snapshot.run.as_mut().unwrap().status = "completed".into();
        assert!(!super::active_run_field_request_pending(
            &snapshot,
            None,
            "H_demag",
        ));
    }

    fn add_physical_field_source(
        snapshot: &mut crate::types::SessionStateResponse,
        step: u64,
        time: Option<f64>,
    ) {
        let mut row: crate::types::ScalarRow = serde_json::from_value(serde_json::json!({
            "kind": "physical_observation",
            "step": step,
            "time": time.unwrap_or(step as f64 * 1.0e-12),
            "solver_dt": 1.0e-12,
            "mx": 0.0,
            "my": 0.0,
            "mz": 1.0,
            "e_ex": 0.0,
            "e_demag": 0.0,
            "e_ext": 0.0,
            "e_total": 0.0,
            "max_dm_dt": 0.0,
            "max_h_eff": 0.0,
            "max_h_demag": 0.0
        }))
        .expect("physical source row fixture");
        row.observation_frame = Some(AcceptedObservationFrameRef::for_snapshot(
            &snapshot.session.session_id,
            snapshot.session.started_at_unix_ms,
            domain_generation_id(snapshot),
            snapshot.mesh_revision,
            row.step,
            Some(row.time),
        ));
        snapshot.scalar_rows.push(row);
    }

    #[test]
    fn absorbing_boundary_publication_stays_current_after_a_physical_step() {
        let mut snapshot = snapshot_with_field_provider("mat_alpha");
        snapshot.live_state = Some(serde_json::from_value(serde_json::json!({
            "status": "completed", "updated_at_unix_ms": 1234,
            "latest_step": {
                "kind": "physical_observation", "step": 8, "time": 8e-12, "dt": 1e-12,
                "e_ex": 0.0, "e_demag": 0.0, "e_ext": 0.0, "e_total": 0.0,
                "max_dm_dt": 0.0, "max_h_eff": 0.0, "wall_time_ns": 0, "grid": [1,1,1],
                "field_materialization_states": [{
                    "quantity": "mat_alpha", "source_step": 8, "request_revision": 4,
                    "state": "error", "error": "previous run"
                }], "finished": true
            }
        })).unwrap());
        let field = serde_json::json!({"values": [0.3], "layout": {"grid_cells": [1,1,1]},
            "authored_damping_revision": 12, "source_revision": 12});
        snapshot.metadata = Some(serde_json::json!({"authored_damping":
            crate::live_authored_damping::binding(12, Some(&field))}).into());
        crate::session::replace_authored_damping(&mut snapshot, Some(field));
        let alpha = snapshot.latest_fields.get("mat_alpha").unwrap();
        let freshness = super::latest_json_field_freshness(&snapshot, alpha, "mat_alpha");
        assert_eq!(freshness.state, FieldMaterializationState::Complete);
        assert_eq!((freshness.source_revision, freshness.stale_by_steps), (12, 0));
        assert_eq!((freshness.source_step, freshness.source_time_seconds), (0, None));
        assert_eq!(freshness.materialized_at_unix_ms, 0);
        assert!(freshness.materialization_reason_code.is_none());
        assert!(materializer_status(&snapshot, "mat_alpha").is_none());
    }

    #[test]
    fn field_vector_payload_state_is_fail_closed_for_legacy_fmvp() {
        let mut legacy = axum::response::Response::new(axum::body::Body::empty());
        insert_field_vector_binary_headers(&mut legacy, 2, None, None, None);
        assert_eq!(
            legacy
                .headers()
                .get(super::HDR_PAYLOAD_STATE)
                .and_then(|value| value.to_str().ok()),
            Some("legacy_unverified")
        );

        let mut current = axum::response::Response::new(axum::body::Body::empty());
        insert_field_vector_binary_headers(&mut current, 3, None, None, None);
        assert_eq!(
            current
                .headers()
                .get(super::HDR_PAYLOAD_STATE)
                .and_then(|value| value.to_str().ok()),
            Some("current")
        );
    }

    #[test]
    fn artifact_generation_header_is_emitted_only_for_a_verified_member() {
        let mut legacy = axum::response::Response::new(axum::body::Body::empty());
        super::insert_artifact_generation_header(&mut legacy, None);
        assert!(legacy.headers().get(super::HDR_ARTIFACT_GEN_ID).is_none());

        let generation_id = format!("sha256:{}", "a".repeat(64));
        let mut verified = axum::response::Response::new(axum::body::Body::empty());
        super::insert_artifact_generation_header(&mut verified, Some(&generation_id));
        assert_eq!(
            verified
                .headers()
                .get(super::HDR_ARTIFACT_GEN_ID)
                .and_then(|value| value.to_str().ok()),
            Some(generation_id.as_str())
        );
    }

    #[test]
    fn field_meta_pending_error_and_unmaterialized_states_have_no_carrier() {
        let snapshot = snapshot_with_field_provider("H_demag");

        for state in [
            FieldMaterializationState::Pending,
            FieldMaterializationState::Error,
            FieldMaterializationState::Unmaterialized,
        ] {
            let resolved = super::field_meta_resolved_capability(
                &snapshot,
                "H_demag",
                state,
                "full",
                None,
                Some("fdm:verified-grid:full"),
                None,
            )
            .expect("resolved capability");
            assert!(
                resolved.carriers.is_empty(),
                "{state:?} must not publish a carrier"
            );
        }
    }

    #[test]
    fn field_meta_complete_payload_carrier_has_identity_without_guessed_version() {
        let snapshot = snapshot_with_field_provider("H_demag");
        let resolved = super::field_meta_resolved_capability(
            &snapshot,
            "H_demag",
            FieldMaterializationState::Complete,
            "full",
            None,
            Some("fdm:verified-grid:full"),
            Some("verified-grid"),
        )
        .expect("resolved capability");

        assert_eq!(resolved.carriers.len(), 1);
        assert!(!resolved.carriers[0].carrier_id.is_empty());
        assert!(!resolved.carriers[0].carrier_id.starts_with("declared:"));
        assert_eq!(resolved.carriers[0].carrier_fingerprint, "verified-grid");
        assert_eq!(resolved.carriers[0].payload_version, None);
        assert_eq!(
            resolved.carriers[0].payload_state,
            crate::schemas::quantities::FieldPayloadState::Current
        );
    }

    #[test]
    fn field_meta_carrier_uses_resolved_airbox_scope() {
        let snapshot = snapshot_with_field_provider("H_demag");
        let resolved = super::field_meta_resolved_capability(
            &snapshot,
            "H_demag",
            FieldMaterializationState::Complete,
            "airbox",
            Some("airbox"),
            Some("sha256:verified-airbox-carrier"),
            Some("verified-airbox-fingerprint"),
        )
        .expect("resolved capability");

        assert_eq!(resolved.scope, "airbox");
        assert_eq!(resolved.carriers.len(), 1);
        assert_eq!(resolved.carriers[0].scope, "airbox");
        assert_eq!(resolved.carriers[0].scope_kind, "airbox");
        assert_eq!(resolved.carriers[0].scope_id.as_deref(), Some("airbox"));
        assert_eq!(
            resolved.carriers[0].carrier_id,
            "sha256:verified-airbox-carrier"
        );
        assert_eq!(
            resolved.carriers[0].carrier_fingerprint,
            "verified-airbox-fingerprint"
        );
    }

    #[test]
    fn field_meta_carrier_uses_resolved_layer_identity() {
        let snapshot = snapshot_with_field_provider("H_demag");
        let resolved = super::field_meta_resolved_capability(
            &snapshot,
            "H_demag",
            FieldMaterializationState::Complete,
            "layer",
            Some("layer:top"),
            Some("sha256:verified-layer-carrier"),
            Some("verified-layer-fingerprint"),
        )
        .expect("resolved capability");

        assert_eq!(resolved.scope, "layer");
        assert_eq!(resolved.carriers.len(), 1);
        assert_eq!(resolved.carriers[0].scope, "layer");
        assert_eq!(resolved.carriers[0].scope_kind, "layer");
        assert_eq!(resolved.carriers[0].scope_id.as_deref(), Some("layer:top"));
        assert_eq!(
            resolved.carriers[0].carrier_id,
            "sha256:verified-layer-carrier"
        );
        assert_eq!(
            resolved.carriers[0].carrier_fingerprint,
            "verified-layer-fingerprint"
        );
    }

    #[test]
    fn gpu_m1_live_availability_accepts_native_scalar_vector_and_tensor_shapes() {
        let mut snapshot = snapshot_with_gpu_m1_live_field_provider();
        mark_field_provider_running(&mut snapshot);

        for quantity in [
            "V_electric",
            "J_charge",
            "spin_potential",
            "spin_current_tensor",
        ] {
            let availability = resolve_target_field_availability(
                &snapshot,
                quantity,
                &TargetFieldAvailabilityQuery {
                    target_id: Some("fdm-domain".to_string()),
                    scope_kind: Some("full".to_string()),
                    ..Default::default()
                },
            )
            .expect("live M1 availability should resolve");

            assert!(availability.supported, "{quantity}");
            assert!(!availability.materialized, "{quantity}");
            assert!(!availability.pending, "{quantity}");
            assert_eq!(
                availability.reason_code.as_deref(),
                Some("target_carrier_missing"),
                "{quantity}"
            );
        }
    }

    #[test]
    fn target_availability_proves_fdm_single_grid_carrier_without_adoption() {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(serde_json::json!({
            "session_id": "target-availability-fdm-single-grid"
        }))
        .expect("minimal live snapshot request should deserialize");
        let mut snapshot = default_current_live_state(&request);
        snapshot.metadata = Some(serde_json::json!({
            "artifact_layout": {
                "backend": "fdm",
                "grid_cells": [2, 1, 1],
                "origin_m": [0.0, 0.0, 0.0],
                "cell_size": [1.0, 1.0, 1.0]
            }
        }).into());
        snapshot
            .field_quantity_revisions
            .insert("H_demag".to_string(), 7);
        add_physical_field_source(&mut snapshot, 3, None);
        snapshot.preview_cache.insert(LivePreviewField {
            config_revision: 1,
            source_step: 3,
            source_time_seconds: None,
            source_revision: 3,
            materialized_at_unix_ms: 1,
            materialization_wall_time_ns: 1,
            quantity: "H_demag".to_string(),
            unit: "A/m".to_string(),
            spatial_kind: "grid".to_string(),
            quantity_domain: "full_domain".to_string(),
            preview_grid: [2, 1, 1],
            original_grid: [2, 1, 1],
            vector_field_values: vec![1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            x_chosen_size: 2,
            y_chosen_size: 1,
            applied_x_chosen_size: 2,
            applied_y_chosen_size: 1,
            applied_layer_stride: 1,
            auto_downscaled: false,
            auto_downscale_message: None,
            active_mask: None,
        });

        let availability = resolve_target_field_availability(
            &snapshot,
            "H_demag",
            &TargetFieldAvailabilityQuery {
                target_id: Some("fdm-universe-outside-support".to_string()),
                scope_kind: Some("full".to_string()),
                scope_id: None,
                owner_object_id: None,
                ..Default::default()
            },
        )
        .expect("single-grid availability should resolve");

        assert!(availability.supported);
        assert!(availability.materialized);
        assert!(!availability.pending);
        assert_eq!(
            availability.state,
            super::TargetFieldAvailabilityState::Ready
        );
        assert!(availability.carrier_id.is_some());
        assert!(!availability.generation.is_empty());
        assert_eq!(availability.reason_code, None);
        let wire = serde_json::to_value(&availability).expect("availability should serialize");
        assert_eq!(wire.get("scope_id"), Some(&serde_json::Value::Null));
        assert!(wire.get("carrier_id").is_some_and(|value| !value.is_null()));
        assert_eq!(
            wire.get("revision").and_then(serde_json::Value::as_u64),
            Some(7)
        );
        assert_eq!(wire.get("reason_code"), Some(&serde_json::Value::Null));
        assert!(wire.get("adopted").is_none());
    }

    #[test]
    fn target_availability_reports_pending_materialization_before_carrier_exists() {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(serde_json::json!({
            "session_id": "target-availability-pending"
        }))
        .expect("minimal live snapshot request should deserialize");
        let mut snapshot = default_current_live_state(&request);
        snapshot.metadata = Some(serde_json::json!({
            "artifact_layout": {
                "backend": "fdm",
                "grid_cells": [1, 1, 1]
            }
        }).into());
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
                        "state": "pending",
                        "error": null
                    }],
                    "finished": false
                }
            }))
            .expect("pending live state should deserialize"),
        );

        let availability = resolve_target_field_availability(
            &snapshot,
            "H_demag",
            &TargetFieldAvailabilityQuery {
                target_id: Some("fdm-universe-outside-support".to_string()),
                scope_kind: Some("full".to_string()),
                scope_id: None,
                owner_object_id: None,
                ..Default::default()
            },
        )
        .expect("pending availability should resolve");

        assert!(availability.supported);
        assert!(!availability.materialized);
        assert!(availability.pending);
        assert_eq!(
            availability.state,
            super::TargetFieldAvailabilityState::Materializing
        );
        assert_eq!(
            availability.reason_code.as_deref(),
            Some("field_materialization_pending")
        );
        assert_eq!(availability.carrier_id, None);
    }

    #[test]
    fn field_meta_uses_latest_materialization_status_after_pending() {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(serde_json::json!({
            "session_id": "field-meta-latest-materialization-status"
        }))
        .expect("minimal live snapshot request should deserialize");
        let mut snapshot = default_current_live_state(&request);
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
                    "field_materialization_states": [
                        {
                            "quantity": "H_demag",
                            "source_step": 1,
                            "request_revision": 4,
                            "state": "pending",
                            "error": null
                        },
                        {
                            "quantity": "H_demag",
                            "source_step": 1,
                            "request_revision": 4,
                            "state": "complete",
                            "error": null
                        }
                    ],
                    "finished": false
                }
            }))
            .expect("materialization status history should deserialize"),
        );

        assert_eq!(
            materializer_status(&snapshot, "H_demag").map(|status| status.state),
            Some(fullmag_runner::LiveFieldMaterializationState::Complete)
        );
    }

    #[test]
    fn target_availability_does_not_substitute_common_grid_for_multilayer_airbox() {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(serde_json::json!({
            "session_id": "target-availability-multilayer-airbox"
        }))
        .expect("minimal live snapshot request should deserialize");
        let mut snapshot = default_current_live_state(&request);
        snapshot.metadata = Some(serde_json::json!({
            "artifact_layout": {
                "backend": "fdm_multilayer",
                "grid_cells": [2, 1, 1]
            }
        }).into());
        add_physical_field_source(&mut snapshot, 2, None);
        snapshot.preview_cache.insert(LivePreviewField {
            config_revision: 1,
            source_step: 2,
            source_time_seconds: None,
            source_revision: 2,
            materialized_at_unix_ms: 1,
            materialization_wall_time_ns: 1,
            quantity: "H_demag".to_string(),
            unit: "A/m".to_string(),
            spatial_kind: "grid".to_string(),
            quantity_domain: "full_domain".to_string(),
            preview_grid: [2, 1, 1],
            original_grid: [2, 1, 1],
            vector_field_values: vec![1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            x_chosen_size: 2,
            y_chosen_size: 1,
            applied_x_chosen_size: 2,
            applied_y_chosen_size: 1,
            applied_layer_stride: 1,
            auto_downscaled: false,
            auto_downscale_message: None,
            active_mask: None,
        });

        let availability = resolve_target_field_availability(
            &snapshot,
            "H_demag",
            &TargetFieldAvailabilityQuery {
                target_id: Some("airbox".to_string()),
                scope_kind: Some("airbox".to_string()),
                scope_id: Some("airbox".to_string()),
                owner_object_id: None,
                ..Default::default()
            },
        )
        .expect("multilayer Airbox availability should resolve");

        assert!(availability.supported);
        assert!(!availability.materialized);
        assert_eq!(
            availability.state,
            super::TargetFieldAvailabilityState::Supported
        );
        assert_eq!(
            availability.reason_code.as_deref(),
            Some("target_carrier_missing")
        );
        assert_eq!(availability.carrier_id, None);
    }

    #[test]
    fn target_availability_proves_fem_topology_carrier() {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(serde_json::json!({
            "session_id": "target-availability-fem"
        }))
        .expect("minimal live snapshot request should deserialize");
        let mut snapshot = default_current_live_state(&request);
        snapshot.fem_mesh = Some(FemMeshPayload {
            quadratic_geometry: None,
            mesh_name: "availability-fem".to_string(),
            mesh_id: "mesh:availability-fem".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
            ],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
            element_markers: vec![1],
            facets: fullmag_ir::FemFacetConnectivityIR::empty(),
            boundary_markers: Vec::new(),
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            object_segments: Vec::new(),
            mesh_parts: Vec::new(),
            domain_mesh_mode: None,
            domain_frame: None,
            generation_id: Some("mesh-generation-1".to_string()),
            per_domain_quality: std::collections::HashMap::new(),
            build_report: None,
        }.into());
        snapshot.field_quantity_revisions.insert("m".to_string(), 9);
        add_physical_field_source(&mut snapshot, 2, None);
        snapshot.preview_cache.insert(LivePreviewField {
            config_revision: 1,
            source_step: 2,
            source_time_seconds: None,
            source_revision: 2,
            materialized_at_unix_ms: 1,
            materialization_wall_time_ns: 1,
            quantity: "m".to_string(),
            unit: "1".to_string(),
            spatial_kind: "fem_nodes".to_string(),
            quantity_domain: "magnetic_only".to_string(),
            preview_grid: [4, 1, 1],
            original_grid: [4, 1, 1],
            vector_field_values: vec![1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            x_chosen_size: 4,
            y_chosen_size: 1,
            applied_x_chosen_size: 4,
            applied_y_chosen_size: 1,
            applied_layer_stride: 1,
            auto_downscaled: false,
            auto_downscale_message: None,
            active_mask: None,
        });

        let availability = resolve_target_field_availability(
            &snapshot,
            "m",
            &TargetFieldAvailabilityQuery {
                target_id: Some("fem-domain".to_string()),
                scope_kind: Some("full".to_string()),
                scope_id: None,
                owner_object_id: None,
                ..Default::default()
            },
        )
        .expect("FEM availability should resolve");

        assert!(availability.supported);
        assert!(availability.materialized);
        assert_eq!(
            availability.state,
            super::TargetFieldAvailabilityState::Ready
        );
        assert!(availability
            .carrier_id
            .as_deref()
            .is_some_and(|carrier| carrier.starts_with("fem:")));
    }

    #[test]
    fn target_availability_marks_materialization_error_unavailable() {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(serde_json::json!({
            "session_id": "target-availability-error"
        }))
        .expect("minimal live snapshot request should deserialize");
        let mut snapshot = default_current_live_state(&request);
        snapshot.metadata = Some(serde_json::json!({
            "artifact_layout": {
                "backend": "fdm",
                "grid_cells": [1, 1, 1]
            }
        }).into());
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
                        "state": "error",
                        "error": "solver rejected quantity"
                    }],
                    "finished": false
                }
            }))
            .expect("error live state should deserialize"),
        );

        let availability = resolve_target_field_availability(
            &snapshot,
            "H_demag",
            &TargetFieldAvailabilityQuery {
                target_id: Some("fdm-universe-outside-support".to_string()),
                scope_kind: Some("full".to_string()),
                scope_id: None,
                owner_object_id: None,
                ..Default::default()
            },
        )
        .expect("error availability should resolve");

        assert!(availability.supported);
        assert!(!availability.materialized);
        assert!(!availability.pending);
        assert_eq!(
            availability.state,
            super::TargetFieldAvailabilityState::Unavailable
        );
        assert_eq!(
            availability.reason_code.as_deref(),
            Some("field_materialization_error")
        );
        assert_eq!(availability.carrier_id, None);
    }

    #[test]
    fn field_only_availability_rejects_magnetic_fields_with_missing_or_inherited_capabilities() {
        let mut snapshot = snapshot_with_field_provider("m");
        snapshot.metadata = Some(serde_json::json!({"magnetic_state_present": false}).into());
        for inherited in [true, false] {
            if !inherited { snapshot.capabilities = None; }
            for spec in fullmag_quantities::quantity_specs().iter()
                .filter(|spec| spec.domain == fullmag_quantities::QuantityDomain::MagneticOnly)
            {
                assert_eq!(super::capability_supports_quantity(&snapshot, spec.id.as_str()),
                    Some(false), "{}", spec.id.as_str());
            }
            let availability = resolve_target_field_availability(&snapshot, "m",
                &TargetFieldAvailabilityQuery { scope_kind: Some("full".into()), ..Default::default() })
                .expect("resolved nonmagnetic availability");
            assert!(!availability.supported && !availability.materialized && !availability.pending);
            assert_eq!(availability.reason_code.as_deref(), Some("quantity_not_supported"));
        }
        snapshot.metadata = None;
        assert_eq!(super::capability_supports_quantity(&snapshot, "m"), None,
            "An unresolved workspace retains unknown capability");
    }

    #[test]
    fn field_only_availability_preserves_only_qualified_stored_read_providers() {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(serde_json::json!({
            "session_id": "field-only-stored-availability"
        })).expect("minimal snapshot");
        let mut snapshot = default_current_live_state(&request);
        snapshot.capabilities = None;
        snapshot.metadata = Some(serde_json::json!({"magnetic_state_present": false}).into());
        snapshot.fem_mesh = Some(FemMeshPayload {
            quadratic_geometry: None,
            mesh_name: "stored-domain".into(), mesh_id: "mesh:stored-domain".into(),
            nodes: vec![[0.0,0.0,0.0],[1.0,0.0,0.0],[0.0,1.0,0.0],[0.0,0.0,1.0]],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0,1,2,3]]),
            element_markers: vec![1], facets: fullmag_ir::FemFacetConnectivityIR::empty(),
            boundary_markers: Vec::new(), periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(), object_segments: Vec::new(), mesh_parts: Vec::new(),
            domain_mesh_mode: None, domain_frame: None, generation_id: Some("stored-generation".into()),
            per_domain_quality: std::collections::HashMap::new(), build_report: None,
        }.into());
        add_physical_field_source(&mut snapshot, 2, None);
        for quantity in ["V_electric", "J_charge", "H_ant", "spin_current_tensor"] {
            let spec = fullmag_quantities::quantity_spec(quantity).expect("canonical stored quantity");
            let points = if spec.location == fullmag_quantities::QuantityLocation::Node { 4 } else { 1 };
            assert_eq!(super::capability_supports_quantity(&snapshot, quantity), Some(false),
                "No descriptor may invent a stored provider");
            snapshot.field_quantity_revisions.insert(quantity.into(), 9);
            snapshot.preview_cache.insert(LivePreviewField {
                config_revision: 1, source_step: 2, source_time_seconds: None, source_revision: 2,
                materialized_at_unix_ms: 1, materialization_wall_time_ns: 1,
                quantity: quantity.into(), unit: spec.unit.into(),
                spatial_kind: if points == 4 { "fem_nodes" } else { "fem_elements" }.into(),
                quantity_domain: spec.domain.as_str().into(),
                preview_grid: [points,1,1], original_grid: [points,1,1],
                vector_field_values: vec![1.0; points as usize * usize::from(spec.n_comp)],
                x_chosen_size: points, y_chosen_size: 1, applied_x_chosen_size: points,
                applied_y_chosen_size: 1, applied_layer_stride: 1, auto_downscaled: false,
                auto_downscale_message: None, active_mask: None,
            });
            let field = super::resolve_current_spatial_field_metadata(&snapshot, quantity, usize::from(spec.n_comp))
                .expect("stored metadata").expect("qualified stored payload");
            let identity = super::full_field_publication_carrier_identity(&field)
                .expect("actual FEM topology identity");
            let carriers = super::current_field_carriers(spec, &identity.scope_kind,
                identity.scope_id.as_deref(), &identity.carrier_id, Some(&identity.carrier_fingerprint), None);
            let resolved = super::resolved_quantity_capability_for_snapshot(&snapshot, spec,
                fullmag_runner::QuantityMaterializationCapability::Materialized, carriers, "full");
            assert_eq!(super::capability_supports_quantity(&snapshot, quantity), Some(true));
            assert_eq!(resolved.lane, "stored_field_read_only");
            assert_eq!(resolved.carriers.len(), 1);
            let mut descriptors = Vec::new();
            push_field_descriptor(&mut descriptors, quantity, spec.unit, None, 9, "stored-generation",
                FieldFreshness { source_step: 2, source_time_seconds: None, source_revision: 2,
                    materialized_at_unix_ms: 1, stale_by_steps: 0, materialization_wall_time_ns: 1,
                    state: FieldMaterializationState::Complete, materialization_reason_code: None,
                    materialization_error: None }, true);
            if quantity == "spin_current_tensor" {
                assert_eq!(resolved.render, fullmag_runner::QuantityRenderCapability::UnsupportedShape);
                assert_eq!(resolved.publication, fullmag_runner::QuantityPublicationCapability::ExportOnly);
            } else if spec.supports_preview_3d {
                let availability = resolve_target_field_availability(&snapshot, quantity,
                    &TargetFieldAvailabilityQuery { scope_kind: Some("full".into()), ..Default::default() })
                    .expect("stored availability");
                assert!(availability.supported && availability.materialized, "{quantity}");
            }
            let mut missing_payload: super::FieldDescriptor = serde_json::from_value(
                serde_json::to_value(&descriptors[0]).expect("descriptor JSON"),
            ).expect("descriptor round trip");
            missing_payload.available = false;
            super::apply_field_descriptor_capability(&mut missing_payload, resolved.clone());
            assert!(!missing_payload.available, "A provider alone cannot invent payload presence");
            super::apply_field_descriptor_capability(&mut descriptors[0], resolved);
            assert!(descriptors[0].available, "Read availability must not depend on renderability");
            snapshot.preview_cache.clear_fields();
            assert_eq!(super::capability_supports_quantity(&snapshot, quantity), Some(false),
                "Removing the actual descriptor removes the read provider");
        }
        assert!(snapshot.capabilities.is_none(), "Read providers never invent solver capabilities");
    }

    #[test]
    fn field_catalog_descriptors_transport_canonical_quantity_domains() {
        let freshness = FieldFreshness {
            source_step: 0,
            source_time_seconds: Some(2.5e-12),
            source_revision: 0,
            materialized_at_unix_ms: 0,
            stale_by_steps: 0,
            materialization_wall_time_ns: 0,
            state: FieldMaterializationState::Complete,
            materialization_reason_code: None,
            materialization_error: None,
        };
        let mut quantities = Vec::new();
        push_field_descriptor(
            &mut quantities,
            "H_ant",
            "A/m",
            None,
            1,
            "generation-1",
            freshness.clone(),
            true,
        );
        push_field_descriptor(
            &mut quantities,
            "m",
            "1",
            None,
            1,
            "generation-1",
            freshness,
            true,
        );

        assert_eq!(quantities[0].domain, "full_domain");
        assert_eq!(quantities[1].domain, "magnetic_only");
        assert_eq!(quantities[0].location, "node");
        assert_eq!(quantities[1].location, "node");
        assert_eq!(quantities[0].source_time_seconds, Some(2.5e-12));
        let mut snapshot = snapshot_with_field_provider("m");
        snapshot.metadata = Some(serde_json::json!({"magnetic_state_present": false}).into());
        let resolved = super::resolved_quantity_capability_for_snapshot(&snapshot,
            fullmag_quantities::quantity_spec("m").unwrap(),
            fullmag_runner::QuantityMaterializationCapability::Materialized, Vec::new(), "full");
        super::apply_field_descriptor_capability(&mut quantities[1], resolved);
        assert!(!quantities[1].available, "Inherited magnetic payload presence is not provider truth");
        assert_eq!(quantities[1].resolved_capability.as_ref().unwrap().provider,
            crate::schemas::quantities::QuantityProviderCapability::Unavailable);
    }

    #[test]
    fn preview_carrier_uses_exact_quantity_revision_not_source_revision() {
        let request: CurrentLiveSnapshotRequest =
            serde_json::from_value(serde_json::json!({ "session_id": "preview-exact-revision" }))
                .expect("minimal live snapshot request should deserialize");
        let mut snapshot = default_current_live_state(&request);
        snapshot.metadata = Some(serde_json::json!({
            "execution_plan": { "backend_plan": { "kind": "fdm" } },
            "artifact_layout": {
                "backend": "fdm",
                "grid_cells": [1, 1, 1],
                "origin_m": [0.0, 0.0, 0.0],
                "cell_size": [1.0, 1.0, 1.0]
            }
        }).into());
        snapshot.field_samples_revision = 91;
        snapshot
            .field_quantity_revisions
            .insert("H_demag".to_string(), 17);
        add_physical_field_source(&mut snapshot, 5, None);
        snapshot.preview_cache.insert(LivePreviewField {
            config_revision: 31,
            source_step: 5,
            source_time_seconds: None,
            source_revision: 43,
            materialized_at_unix_ms: 1,
            materialization_wall_time_ns: 0,
            quantity: "H_demag".to_string(),
            unit: "A/m".to_string(),
            spatial_kind: "grid".to_string(),
            quantity_domain: "full_domain".to_string(),
            preview_grid: [1, 1, 1],
            original_grid: [1, 1, 1],
            vector_field_values: vec![1.0, 2.0, 3.0],
            x_chosen_size: 1,
            y_chosen_size: 1,
            applied_x_chosen_size: 1,
            applied_y_chosen_size: 1,
            applied_layer_stride: 1,
            auto_downscaled: false,
            auto_downscale_message: None,
            active_mask: None,
        });

        let field = resolve_current_spatial_field(&snapshot, "H_demag", 3)
            .expect("preview field contract")
            .expect("preview field should resolve");

        assert_eq!(field.quantity_revision, 17);
        assert_ne!(field.quantity_revision, 43);
        assert_ne!(field.quantity_revision, 91);
        assert_ne!(field.quantity_revision, 31);
    }

    #[test]
    fn airbox_scope_is_derived_from_resolved_field_carrier() {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(serde_json::json!({
            "session_id": "airbox-carrier-scope"
        }))
        .expect("minimal live snapshot request should deserialize");
        let snapshot = default_current_live_state(&request);
        let field = ResolvedSpatialField::from_airbox(
            "H_demag",
            "H_demag",
            "A/m",
            3,
            vec![0.0; 12],
            [2, 2, 1],
            [10.0, 20.0, 30.0],
            [0.5, 0.25, 2.0],
            vec![false, true, false, true],
            "a".repeat(64),
            17,
            19,
            23,
            SpatialFieldSourceKind::Persisted,
        )
        .expect("Airbox carrier should resolve");
        let query = FieldVectorQuery {
            carrier_id: None,
            component: None,
            scope_kind: Some("airbox".to_string()),
            scope_id: Some("airbox".to_string()),
            owner_object_id: None,
            geometry_scope: None,
            max_samples: None,
            snapshot_id: None,
            stage_id: None,
            view: None,
            phase_rad: None,
            expected_generation_id: None,
            expected_artifact_generation_id: None,
            expected_carrier_revision: None,
        };

        let scope = resolve_field_scope(&query, &snapshot, None, 4, "H_demag", Some(&field))
            .expect("scope should resolve from carrier")
            .expect("Airbox query should produce scope");

        assert_eq!(scope.kind, "airbox");
        assert_eq!(scope.id.as_deref(), Some("airbox"));
        assert_eq!(scope.grid, Some([2, 1, 1]));
        assert_eq!(scope.node_indices, vec![1, 3]);
        assert_eq!(scope.value_indices, vec![1, 3]);
        let sampled = super::sample_field_scope(scope.clone(), Some(1));
        assert_eq!(sampled.node_indices, vec![1]);
        assert_eq!(sampled.value_indices, vec![1]);
        let expected_hash = format!("sha256:{}", "a".repeat(64));
        assert_eq!(scope.carrier_hash.as_deref(), Some(expected_hash.as_str()));
    }

    #[test]
    fn accepted_transport_rejects_artifact_root_inherited_from_the_previous_run() {
        let request = serde_json::from_value(serde_json::json!({
            "session_id": "transport-artifact-ownership",
        })).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let mut snapshot = default_current_live_state(&request);
        snapshot.run = Some(serde_json::from_value(serde_json::json!({
            "run_id": "run-live-current", "session_id": "transport-artifact-ownership",
            "status": "running", "total_steps": 1, "artifact_dir": directory.path(),
        })).unwrap());
        let receipt = directory.path().join("worker_execution_completed.v1.json");
        for (owner, accepted) in [("run-live-previous", false), ("run-live-current", true)] {
            std::fs::write(&receipt, serde_json::to_vec(&serde_json::json!({
                "identity": { "claim": { "run_id": owner } },
            })).unwrap()).unwrap();
            assert_eq!(super::current_transport_artifact_dir(&snapshot).is_some(), accepted);
        }
    }

    fn stationary_charge_zarr_fixture() -> (tempfile::TempDir, crate::types::SessionStateResponse) {
        use fullmag_runner::frames_index::FramesIndexWriter;
        use serde_json::json;
        use std::fs;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut snapshot = default_current_live_state(&serde_json::from_value(json!({
            "session_id": "charge-zarr",
        })).unwrap());
        snapshot.run = Some(serde_json::from_value(json!({
            "run_id": "run-live-charge", "session_id": "charge-zarr",
            "status": "completed", "total_steps": 0, "artifact_dir": root,
        })).unwrap());
        fs::write(root.join("worker_execution_completed.v1.json"), json!({
            "identity": { "claim": { "run_id": "run-live-charge" } },
        }).to_string()).unwrap();
        fs::write(root.join("field-storage.v1.json"), json!({
            "schema_version": "fullmag_field_storage.v1", "storage": "zarr_v2_uncompressed",
            "authoritative": true,
        }).to_string()).unwrap();
        let mut frames = FramesIndexWriter::new(root, Some("charge_only".into()));
        for (quantity, unit, order, values) in [
            ("V_electric", "V", json!(["scalar"]), vec![0.025_f64, 0.075]),
            ("J_charge", "A/m^2", json!(["x","y","z"]), vec![1., 4., 2., 5., 3., 6.]),
        ] {
            let path = root.join(format!("fields/{quantity}.zarr"));
            fs::create_dir_all(&path).unwrap();
            let components = values.len() / 2;
            fs::write(path.join(".zarray"), json!({
                "zarr_format": 2, "shape": [1, components, 2], "chunks": [1, components, 2],
                "order": "C", "dtype": "<f8", "compressor": null, "filters": null,
                "dimension_separator": ".",
            }).to_string()).unwrap();
            fs::write(path.join(".zattrs"), json!({
                "observable": quantity, "component_count": components, "unit": unit,
                "axes": ["sample", "component", "cell"], "component_order": order,
                "storage_layout": "soa_component_major", "location": "cell",
                "scope": "module:charge", "sample_index_file": "samples.csv",
                "layout": {"backend": "fdm", "grid_cells": [2, 1, 1]},
                "provenance": {
                    "execution_engine": "cuda_fdm_charge_only", "precision": "double",
                    "executed_physics_module_ids": ["charge"],
                    "lossy_fallback_used": false, "charge_transport": {
                        "schema_version": "fullmag.fdm.gpu_charge_execution.v1", "module_id": "charge",
                        "requested_backend": "fdm", "requested_execution_mode": "strict",
                        "requested_device": "gpu", "requested_precision": "double",
                        "resolved_device": "gpu", "resolved_precision": "double",
                        "resolved_engine": "cuda_fdm_charge_only", "fallbacks_triggered": [],
                        "accepted_sequence": 7, "snapshot_content_digest": "a".repeat(64),
                    },
                },
            }).to_string()).unwrap();
            fs::write(path.join("samples.csv"), concat!(
                "sample,step,time,solver_dt,chunk_key,dtype,scalar_bytes,cell_count\n",
                "0,0,1.000000000000000e-12,0.000000000000000e0,0.0.0,<f8,8,2\n",
            )).unwrap();
            let bytes = values.into_iter().flat_map(f64::to_le_bytes).collect::<Vec<_>>();
            fs::write(path.join("0.0.0"), bytes).unwrap();
            frames.record_buffered(quantity, 0, 1e-12, format!("fields/{quantity}"), None).unwrap();
        }
        frames.finish().unwrap();
        (dir, snapshot)
    }

    #[test]
    fn fdm_gpu_charge_zarr_resolves_saved_fields_after_solve() {
        let (_dir, mut snapshot) = stationary_charge_zarr_fixture();
        let query = TargetFieldAvailabilityQuery { scope_kind: Some("full".into()), ..Default::default() };
        for (quantity, expected) in [
            ("V_electric", vec![0.025, 0.075]),
            ("J_charge", vec![1., 2., 3., 4., 5., 6.]),
        ] {
            assert!(super::has_saved_transport_field(&snapshot, quantity));
            let field = resolve_transport_spatial_field(&snapshot, quantity).unwrap().unwrap();
            assert_eq!(field.values, expected);
            assert_eq!(field.source_grid, Some([2, 1, 1]));
            assert_eq!(field.quantity_revision, 7);
            assert_eq!(field.provenance.device.as_deref(), Some("gpu"));
            assert_eq!(field.provenance.backend.as_deref(), Some("cuda_fdm_charge_only"));
            let available = resolve_target_field_availability(&snapshot, quantity, &query).unwrap();
            assert!(available.supported && available.materialized);
            assert_eq!(available.revision, Some(7));
        }
        assert!(!super::has_saved_transport_field(&snapshot, "torque_stt"));
        snapshot.run.as_mut().unwrap().run_id = "run-live-other".into();
        assert!(!super::has_saved_transport_field(&snapshot, "J_charge"));
        assert!(resolve_transport_spatial_field(&snapshot, "J_charge").unwrap().is_none());
    }

    #[test]
    fn fdm_gpu_charge_zarr_rejects_mismatched_metadata_or_payload() {
        use std::fs;
        let (dir, snapshot) = stationary_charge_zarr_fixture();
        let array = dir.path().join("fields/J_charge.zarr");
        let stale = dir.path().join("fields/J_charge");
        fs::create_dir(&stale).unwrap();
        fs::write(stale.join("step_000000.json"), serde_json::json!({
            "observable": "J_charge", "step": 0, "component_count": 3,
            "revision": 99, "values": [0., 0., 0., 0., 0., 0.],
        }).to_string()).unwrap();
        for (file, from, to) in [
            (".zarray", "<f8", "<f4"),
            (".zarray", "\"compressor\":null", "\"compressor\":\"gzip\""),
            (".zattrs", "soa_component_major", "aos_interleaved"),
            (".zattrs", "\"resolved_device\":\"gpu\"", "\"resolved_device\":\"cpu\""),
            ("samples.csv", "0.0.0,<f8", "../bad,<f8"),
            ("samples.csv", "0,0,1.0", "0,1,1.0"),
        ] {
            let path = array.join(file);
            let original = fs::read_to_string(&path).unwrap();
            assert!(original.contains(from));
            fs::write(&path, original.replace(from, to)).unwrap();
            assert!(resolve_transport_spatial_field(&snapshot, "J_charge").is_err(), "{from}");
            fs::write(&path, original).unwrap();
        }
        let chunk = array.join("0.0.0");
        for bad in [vec![0_u8; 47], f64::NAN.to_le_bytes().repeat(6)] {
            fs::write(&chunk, bad).unwrap();
            assert!(resolve_transport_spatial_field(&snapshot, "J_charge").is_err());
        }
    }

    #[test]
    fn saved_transport_requires_matching_lattice_for_geometric_scope() {
        let request = serde_json::from_value(serde_json::json!({
            "session_id": "transport-field-lattice",
        })).unwrap();
        let mut snapshot = default_current_live_state(&request);
        snapshot.session.resolved_backend = Some("fdm".into());
        snapshot.metadata = Some(serde_json::json!({
            "artifact_layout": { "backend": "fdm", "origin_m": [0.0, 0.0, 0.0],
                "cell_size": [1.0, 1.0, 1.0], "grid_cells": [2, 2, 1] },
            "execution_plan": { "backend_plan": { "kind": "fdm",
                "grid_certificate": { "grid_fingerprint": "current-grid" } } },
        }).into());
        let directory = tempfile::tempdir().unwrap();
        let quantity_dir = directory.path().join("fields/V_electric");
        std::fs::create_dir_all(&quantity_dir).unwrap();
        snapshot.session.artifact_dir = directory.path().display().to_string();

        for (cells, fingerprint, geometric) in [
            ([2, 2, 1], "current-grid", true),
            ([4, 1, 1], "current-grid", false),
            ([2, 2, 1], "stale-grid", false),
        ] {
            std::fs::write(
                quantity_dir.join("step_000000.json"),
                serde_json::to_vec(&serde_json::json!({
                    "observable": "V_electric", "component_count": 1, "revision": 1,
                    "layout": { "origin_m": [0.0, 0.0, 0.0], "cell_size": [1.0, 1.0, 1.0],
                        "grid_cells": cells, "grid_fingerprint": fingerprint },
                    "values": [1.0, 2.0, 3.0, 4.0],
                })).unwrap(),
            ).unwrap();
            let field = resolve_transport_spatial_field(&snapshot, "V_electric").unwrap().unwrap();
            assert_eq!(matches!(field.carrier, super::SpatialFieldCarrier::FdmCells { .. }), geometric);
        }
    }

    #[test]
    fn transport_carrier_provenance_comes_only_from_artifact() {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(serde_json::json!({
            "session_id": "transport-artifact-provenance"
        }))
        .expect("minimal live snapshot request should deserialize");
        let mut snapshot = default_current_live_state(&request);
        snapshot.session.resolved_backend = Some("session-backend".to_string());
        snapshot.session.resolved_device = Some("session-device".to_string());
        snapshot.session.resolved_precision = Some("session-precision".to_string());
        let artifact_dir = std::env::temp_dir().join(format!(
            "fullmag-api-transport-provenance-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system time")
                .as_nanos()
        ));
        for (quantity_id, component_count, provenance) in [
            (
                "V_electric",
                1,
                Some(serde_json::json!({
                    "execution_engine": "artifact-engine",
                    "precision": "artifact-precision",
                    "device": "artifact-device"
                })),
            ),
            ("J_charge", 3, None),
        ] {
            let quantity_dir = artifact_dir.join("fields").join(quantity_id);
            std::fs::create_dir_all(&quantity_dir).expect("transport quantity directory");
            let mut artifact = serde_json::json!({
                "observable": quantity_id,
                "component_count": component_count,
                "revision": 7,
                "values": vec![1.0; component_count * 2],
            });
            if let Some(provenance) = provenance {
                artifact["provenance"] = provenance;
            }
            std::fs::write(
                quantity_dir.join("step_000000.json"),
                serde_json::to_vec(&artifact).expect("transport artifact JSON"),
            )
            .expect("write transport artifact");
        }
        snapshot.session.artifact_dir = artifact_dir.display().to_string();

        let with_provenance = resolve_transport_spatial_field(&snapshot, "V_electric")
            .expect("artifact provenance should validate")
            .expect("transport field should resolve");
        assert_eq!(
            with_provenance.provenance.backend.as_deref(),
            Some("artifact-engine")
        );
        assert_eq!(
            with_provenance.provenance.device.as_deref(),
            Some("artifact-device")
        );
        assert_eq!(
            with_provenance.provenance.precision.as_deref(),
            Some("artifact-precision")
        );

        let without_provenance = resolve_transport_spatial_field(&snapshot, "J_charge")
            .expect("missing provenance is legal")
            .expect("transport field should resolve");
        assert_eq!(without_provenance.provenance.backend, None);
        assert_eq!(without_provenance.provenance.device, None);
        assert_eq!(without_provenance.provenance.precision, None);

        let torque_dir = artifact_dir.join("fields/torque_stt");
        std::fs::create_dir_all(&torque_dir).unwrap();
        for step in [1_u64, 5] {
            std::fs::write(
                torque_dir.join(format!("step_{step:06}.json")),
                serde_json::to_vec(&serde_json::json!({
                    "observable": "torque_stt",
                    "component_count": 3,
                    "step": step,
                    "revision": step + 10,
                    "values": [1.0, 0.0, 0.0],
                })).unwrap(),
            ).unwrap();
        }
        let mut frames = fullmag_runner::frames_index::FramesIndexWriter::new(&artifact_dir, Some("pulse".into()));
        for step in [1_u64, 5] {
            frames.record_buffered(
                "torque_stt", step, (step as f64) * 2e-14,
                format!("fields/torque_stt/step_{step:06}.json").into(), None
            ).unwrap();
        }
        frames.finish().unwrap();
        let (path, artifact, _) = super::canonical_transport_field_artifact(&snapshot, "torque_stt")
            .unwrap().unwrap();
        assert_eq!(path, "fields/torque_stt/step_000005.json");
        assert_eq!(artifact["revision"].as_u64(), Some(15));
        let query = TargetFieldAvailabilityQuery { scope_kind: Some("full".into()), ..Default::default() };
        let torque = resolve_target_field_availability(&snapshot, "torque_stt", &query).unwrap();
        assert!(torque.supported && torque.materialized);
        assert_eq!(torque.revision, Some(15));
        let absent_spin = resolve_target_field_availability(&snapshot, "spin_current_tensor", &query).unwrap();
        assert!(!absent_spin.materialized);

        let malformed_dir = artifact_dir.join("fields/spin_current_tensor");
        std::fs::create_dir_all(&malformed_dir).expect("malformed transport quantity directory");
        std::fs::write(
            malformed_dir.join("step_000000.json"),
            serde_json::to_vec(&serde_json::json!({
                "observable": "spin_current_tensor",
                "component_count": 9,
                "revision": 8,
                "provenance": {
                    "execution_engine": 7,
                    "precision": "double"
                },
                "values": vec![1.0; 18],
            }))
            .expect("malformed transport artifact JSON"),
        )
        .expect("write malformed transport artifact");
        assert!(resolve_transport_spatial_field(&snapshot, "spin_current_tensor").is_err());
        let bad_spin = resolve_target_field_availability(&snapshot, "spin_current_tensor", &query).unwrap();
        assert!(!bad_spin.materialized);

        std::fs::remove_dir_all(artifact_dir).expect("remove transport provenance fixture");
    }

    #[test]
    fn downscaled_preview_does_not_hide_full_latest_field() {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(
            serde_json::json!({ "session_id": "downscaled-preview-precedence" }),
        )
        .expect("minimal live snapshot request should deserialize");
        let mut snapshot = default_current_live_state(&request);
        snapshot.metadata = Some(serde_json::json!({
            "execution_plan": { "backend_plan": { "kind": "fdm" } }
        }).into());
        snapshot.latest_fields = serde_json::from_value(serde_json::json!({
            "H_demag": {
                "source_step": 12,
                "source_revision": 12,
                "layout": {
                    "grid_cells": [4, 1, 1],
                    "original_grid_cells": [4, 1, 1]
                },
                "values": [
                    [1.0, 0.0, 0.0],
                    [2.0, 0.0, 0.0],
                    [3.0, 0.0, 0.0],
                    [4.0, 0.0, 0.0]
                ]
            }
        }))
        .expect("full latest field should deserialize");
        add_physical_field_source(&mut snapshot, 12, None);
        add_physical_field_source(&mut snapshot, 13, None);
        snapshot.preview_cache.insert(LivePreviewField {
            config_revision: 13,
            source_step: 13,
            source_time_seconds: None,
            source_revision: 13,
            materialized_at_unix_ms: 1,
            materialization_wall_time_ns: 0,
            quantity: "H_demag".to_string(),
            unit: "A/m".to_string(),
            spatial_kind: "grid".to_string(),
            quantity_domain: "full_domain".to_string(),
            preview_grid: [2, 1, 1],
            original_grid: [4, 1, 1],
            vector_field_values: vec![1.0, 0.0, 0.0, 4.0, 0.0, 0.0],
            x_chosen_size: 2,
            y_chosen_size: 1,
            applied_x_chosen_size: 2,
            applied_y_chosen_size: 1,
            applied_layer_stride: 1,
            auto_downscaled: true,
            auto_downscale_message: Some("preview only".to_string()),
            active_mask: None,
        });
        if let Some(live_state) = snapshot.live_state.as_mut() {
            live_state.latest_step.grid = [4, 1, 1];
        }

        assert!(!preview_cache_is_fresher(&snapshot, "H_demag"));
    }

    #[test]
    fn parses_frequency_response_analysis_field_id() {
        assert_eq!(
            parse_analysis_frequency_response_field_id(
                "analysis:frequency-response:frequency-0007"
            ),
            Some(7)
        );
        assert_eq!(
            parse_analysis_frequency_response_field_id("analysis:eigen:sample-0000:mode-0001"),
            None
        );
    }

    #[test]
    fn parses_eigen_mode_analysis_field_id() {
        assert_eq!(
            parse_analysis_eigen_mode_field_id("analysis:eigen:sample-0007:mode-0011"),
            Some((7, 11))
        );
        assert_eq!(
            parse_analysis_eigen_mode_field_id("analysis:frequency-response:frequency-0001"),
            None
        );
    }

    #[test]
    fn decodes_complex_f64_pair_payload() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&1.25f64.to_le_bytes());
        bytes.extend_from_slice(&(-0.5f64).to_le_bytes());

        let values = decode_complex_f64_pairs_little_endian(&bytes)
            .expect("complex f64 pair payload should decode");

        assert_eq!(values, vec![1.25, -0.5]);
    }

    #[test]
    fn airbox_field_scope_honors_explicit_part_scope_id() {
        let mesh = FemMeshPayload {
            quadratic_geometry: None,
            mesh_name: "multi-airbox-test".to_string(),
            mesh_id: "multi-airbox-test:1".to_string(),
            nodes: vec![[0.0, 0.0, 0.0]; 8],
            cells: fullmag_ir::FemConnectivityIR::empty(),
            element_markers: Vec::new(),
            facets: fullmag_ir::FemFacetConnectivityIR::empty(),
            boundary_markers: Vec::new(),
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            object_segments: Vec::new(),
            mesh_parts: vec![
                FemMeshPartPayload {
                    id: "body".to_string(),
                    label: "body".to_string(),
                    role: "magnetic_object".to_string(),
                    object_id: Some("body".to_string()),
                    geometry_id: Some("body".to_string()),
                    material_id: Some("mat-body".to_string()),
                    element_start: 0,
                    element_count: 0,
                    boundary_face_start: 0,
                    boundary_face_count: 0,
                    boundary_face_indices: Vec::new(),
                    node_start: 0,
                    node_count: 4,
                    node_indices: vec![0, 1, 2, 3],
                    facet_global_ordinals: Vec::new(),
                    bounds_min: None,
                    bounds_max: None,
                },
                FemMeshPartPayload {
                    id: "airbox-a".to_string(),
                    label: "airbox-a".to_string(),
                    role: "air".to_string(),
                    object_id: None,
                    geometry_id: None,
                    material_id: None,
                    element_start: 0,
                    element_count: 0,
                    boundary_face_start: 0,
                    boundary_face_count: 0,
                    boundary_face_indices: Vec::new(),
                    node_start: 4,
                    node_count: 2,
                    node_indices: vec![4, 5],
                    facet_global_ordinals: Vec::new(),
                    bounds_min: None,
                    bounds_max: None,
                },
                FemMeshPartPayload {
                    id: "airbox-b".to_string(),
                    label: "airbox-b".to_string(),
                    role: "air".to_string(),
                    object_id: None,
                    geometry_id: None,
                    material_id: None,
                    element_start: 0,
                    element_count: 0,
                    boundary_face_start: 0,
                    boundary_face_count: 0,
                    boundary_face_indices: Vec::new(),
                    node_start: 6,
                    node_count: 2,
                    node_indices: vec![6, 7],
                    facet_global_ordinals: Vec::new(),
                    bounds_min: None,
                    bounds_max: None,
                },
            ],
            domain_mesh_mode: Some("shared_domain".to_string()),
            domain_frame: None,
            generation_id: Some("multi-airbox-generation".to_string()),
            per_domain_quality: Default::default(),
            build_report: None,
        };
        let request: CurrentLiveSnapshotRequest =
            serde_json::from_value(serde_json::json!({ "session_id": "scope-test" }))
                .expect("minimal live snapshot request should deserialize");
        let mut snapshot = default_current_live_state(&request);
        snapshot.fem_mesh = Some(mesh.into());

        let aggregate_scope = resolve_field_scope(
            &FieldVectorQuery {
                carrier_id: None,
                component: Some("full".to_string()),
                geometry_scope: None,
                max_samples: None,
                phase_rad: None,
                scope_id: Some("airbox".to_string()),
                owner_object_id: None,
                scope_kind: Some("airbox".to_string()),
                snapshot_id: None,
                stage_id: None,
                view: None,
                expected_generation_id: None,
                expected_artifact_generation_id: None,
                expected_carrier_revision: None,
            },
            &snapshot,
            None,
            8,
            "H_demag",
            None,
        )
        .expect("canonical airbox scope should resolve")
        .expect("canonical airbox scope should be scoped");

        assert_eq!(aggregate_scope.id.as_deref(), Some("airbox"));
        assert_eq!(aggregate_scope.node_indices, vec![4, 5, 6, 7]);
        assert_eq!(aggregate_scope.value_indices, vec![4, 5, 6, 7]);

        let selection = super::resolve_selection_scope(
            &snapshot.fem_mesh.as_ref().unwrap(),
            &crate::schemas::workspace::WorkspaceSelectionResource {
                selected_node_id: Some("universe-airbox".to_string()),
                ..Default::default()
            },
        )
        .expect("canonical Airbox selection should resolve");
        assert_eq!(selection.kind, "selection");
        assert_eq!(selection.id.as_deref(), Some("airbox"));
        assert_eq!(selection.node_indices, vec![4, 5, 6, 7]);
        let scope = resolve_field_scope(
            &FieldVectorQuery {
                carrier_id: None,
                component: Some("full".to_string()),
                geometry_scope: None,
                max_samples: None,
                phase_rad: None,
                scope_id: Some("airbox-b".to_string()),
                owner_object_id: None,
                scope_kind: Some("airbox".to_string()),
                snapshot_id: None,
                stage_id: None,
                view: None,
                expected_generation_id: None,
                expected_artifact_generation_id: None,
                expected_carrier_revision: None,
            },
            &snapshot,
            None,
            8,
            "H_demag",
            None,
        )
        .expect("airbox scope should resolve")
        .expect("airbox scope should be scoped");

        assert_eq!(scope.domain, ResolvedFieldScopeDomain::Air);
        assert_eq!(scope.id.as_deref(), Some("airbox-b"));
        assert_eq!(scope.node_indices, vec![6, 7]);

        let magnetic_scope = resolve_field_scope(
            &FieldVectorQuery {
                carrier_id: None,
                component: Some("full".to_string()),
                geometry_scope: None,
                max_samples: None,
                phase_rad: None,
                scope_id: Some("body".to_string()),
                owner_object_id: None,
                scope_kind: Some("part".to_string()),
                snapshot_id: None,
                stage_id: None,
                view: None,
                expected_generation_id: None,
                expected_artifact_generation_id: None,
                expected_carrier_revision: None,
            },
            &snapshot,
            None,
            8,
            "H_demag",
            None,
        )
        .expect("magnetic part scope should resolve")
        .expect("magnetic part scope should be scoped");

        assert_eq!(magnetic_scope.domain, ResolvedFieldScopeDomain::Magnetic);
        assert_eq!(magnetic_scope.node_indices, vec![0, 1, 2, 3]);
        assert!(
            scope
                .node_indices
                .iter()
                .all(|index| !magnetic_scope.node_indices.contains(index)),
            "airbox and magnetic-part carrier masks must be disjoint"
        );
        assert_eq!(scope.value_indices, vec![6, 7]);
        assert_eq!(magnetic_scope.value_indices, vec![0, 1, 2, 3]);
    }

    #[test]
    fn compact_magnetic_field_scope_keeps_global_nodes_and_uses_compact_offsets() {
        let mesh = FemMeshPayload {
            quadratic_geometry: None,
            mesh_name: "compact-scope-test".to_string(),
            mesh_id: "compact-scope-test:1".to_string(),
            nodes: vec![[0.0, 0.0, 0.0]; 5],
            cells: fullmag_ir::FemConnectivityIR::empty(),
            element_markers: Vec::new(),
            facets: fullmag_ir::FemFacetConnectivityIR::empty(),
            boundary_markers: Vec::new(),
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            object_segments: Vec::new(),
            mesh_parts: vec![
                FemMeshPartPayload {
                    id: "body-a".to_string(),
                    label: "body-a".to_string(),
                    role: "magnetic_object".to_string(),
                    object_id: Some("body-a".to_string()),
                    geometry_id: Some("body-a".to_string()),
                    material_id: None,
                    element_start: 0,
                    element_count: 0,
                    boundary_face_start: 0,
                    boundary_face_count: 0,
                    boundary_face_indices: Vec::new(),
                    node_start: 0,
                    node_count: 1,
                    node_indices: vec![1],
                    facet_global_ordinals: Vec::new(),
                    bounds_min: None,
                    bounds_max: None,
                },
                FemMeshPartPayload {
                    id: "body-b".to_string(),
                    label: "body-b".to_string(),
                    role: "magnetic_object".to_string(),
                    object_id: Some("body-b".to_string()),
                    geometry_id: Some("body-b".to_string()),
                    material_id: None,
                    element_start: 0,
                    element_count: 0,
                    boundary_face_start: 0,
                    boundary_face_count: 0,
                    boundary_face_indices: Vec::new(),
                    node_start: 0,
                    node_count: 1,
                    node_indices: vec![3],
                    facet_global_ordinals: Vec::new(),
                    bounds_min: None,
                    bounds_max: None,
                },
            ],
            domain_mesh_mode: Some("shared_domain".to_string()),
            domain_frame: None,
            generation_id: Some("compact-scope-generation".to_string()),
            per_domain_quality: Default::default(),
            build_report: None,
        };
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(serde_json::json!({
            "session_id": "compact-scope-test"
        }))
        .expect("minimal live snapshot request should deserialize");
        let mut snapshot = default_current_live_state(&request);
        snapshot.fem_mesh = Some(mesh.into());

        let scope = resolve_field_scope(
            &FieldVectorQuery {
                carrier_id: None,
                component: Some("full".to_string()),
                geometry_scope: None,
                max_samples: None,
                phase_rad: None,
                scope_id: Some("body-b".to_string()),
                owner_object_id: None,
                scope_kind: Some("part".to_string()),
                snapshot_id: None,
                stage_id: None,
                view: None,
                expected_generation_id: None,
                expected_artifact_generation_id: None,
                expected_carrier_revision: None,
            },
            &snapshot,
            None,
            2,
            "m",
            None,
        )
        .expect("compact magnetic scope should resolve")
        .expect("part scope should be scoped");

        assert_eq!(scope.node_indices, vec![3]);
        assert_eq!(scope.value_indices, vec![1]);
        assert_eq!(
            apply_field_scope(
                vec![1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                [2, 1, 1],
                3,
                Some(&scope),
            ),
            vec![0.0, 1.0, 0.0],
        );
    }

    #[test]
    fn rejects_incomplete_complex_f64_pair_payload() {
        let bytes = 1.25f64.to_le_bytes();

        let error = decode_complex_f64_pairs_little_endian(&bytes)
            .expect_err("single f64 is not a complete complex pair");

        assert!(error.message.contains("complex pairs"), "{}", error.message);
    }

    #[test]
    fn frequency_response_view_amplitude_returns_scalar_values_for_single_component_payload() {
        let (values, n_comp, default_component) =
            analysis_frequency_response_view_values(&[3.0, 4.0], Some("amplitude"), None)
                .expect("amplitude view should resolve");

        assert_eq!(values, vec![5.0]);
        assert_eq!(n_comp, 1);
        assert_eq!(default_component, Some("full"));
    }

    #[test]
    fn frequency_response_view_abs_alias_returns_scalar_values_for_single_component_payload() {
        let (values, n_comp, default_component) =
            analysis_frequency_response_view_values(&[3.0, 4.0], Some("abs"), None)
                .expect("abs view should resolve");

        assert_eq!(values, vec![5.0]);
        assert_eq!(n_comp, 1);
        assert_eq!(default_component, Some("full"));
    }

    #[test]
    fn frequency_response_view_real_returns_scalar_values_for_single_component_payload() {
        let (values, n_comp, default_component) =
            analysis_frequency_response_view_values(&[3.0, 4.0, -2.0, 7.0], Some("real"), None)
                .expect("real view should resolve");

        assert_eq!(values, vec![3.0, -2.0]);
        assert_eq!(n_comp, 1);
        assert_eq!(default_component, Some("full"));
    }

    #[test]
    fn frequency_response_view_imag_returns_scalar_values_for_single_component_payload() {
        let (values, n_comp, default_component) =
            analysis_frequency_response_view_values(&[3.0, 4.0, -2.0, 7.0], Some("imag"), None)
                .expect("imag view should resolve");

        assert_eq!(values, vec![4.0, 7.0]);
        assert_eq!(n_comp, 1);
        assert_eq!(default_component, Some("full"));
    }

    #[test]
    fn frequency_response_view_phase_returns_scalar_values_for_single_component_payload() {
        let (values, n_comp, default_component) =
            analysis_frequency_response_view_values(&[1.0, 0.0, 0.0, 1.0], Some("phase"), None)
                .expect("phase view should resolve");

        assert!((values[0]).abs() < 1.0e-12);
        assert!((values[1] - std::f64::consts::FRAC_PI_2).abs() < 1.0e-12);
        assert_eq!(n_comp, 1);
        assert_eq!(default_component, Some("full"));
    }

    #[test]
    fn frequency_response_view_real_returns_xyz_values_for_vector_payload() {
        let (values, n_comp, default_component) = analysis_frequency_response_view_values(
            &[1.0, 2.0, 3.0, 4.0, -5.0, 6.0],
            Some("real"),
            None,
        )
        .expect("real vector response view should resolve");

        assert_eq!(values, vec![1.0, 3.0, -5.0]);
        assert_eq!(n_comp, 3);
        assert_eq!(default_component, Some("full"));
    }

    #[test]
    fn frequency_response_view_imag_returns_xyz_values_for_vector_payload() {
        let (values, n_comp, default_component) = analysis_frequency_response_view_values(
            &[1.0, 2.0, 3.0, 4.0, -5.0, 6.0],
            Some("imag"),
            None,
        )
        .expect("imag vector response view should resolve");

        assert_eq!(values, vec![2.0, 4.0, 6.0]);
        assert_eq!(n_comp, 3);
        assert_eq!(default_component, Some("full"));
    }

    #[test]
    fn frequency_response_view_phase_returns_xyz_values_for_vector_payload() {
        let (values, n_comp, default_component) = analysis_frequency_response_view_values(
            &[1.0, 0.0, 0.0, 1.0, -1.0, 0.0],
            Some("phase"),
            None,
        )
        .expect("phase vector response view should resolve");

        assert!((values[0]).abs() < 1.0e-12);
        assert!((values[1] - std::f64::consts::FRAC_PI_2).abs() < 1.0e-12);
        assert!((values[2] - std::f64::consts::PI).abs() < 1.0e-12);
        assert_eq!(n_comp, 3);
        assert_eq!(default_component, Some("full"));
    }

    #[test]
    fn frequency_response_view_phase_rotated_real_returns_xyz_values_for_vector_payload() {
        let (values, n_comp, default_component) = analysis_frequency_response_view_values(
            &[1.0, 0.0, 0.0, 1.0, 3.0, 4.0],
            Some("phase_rotated_real"),
            Some(0.0),
        )
        .expect("vector response view should resolve");

        assert_eq!(values, vec![1.0, 0.0, 3.0]);
        assert_eq!(n_comp, 3);
        assert_eq!(default_component, Some("full"));
    }

    #[test]
    fn frequency_response_view_phase_rotated_real_applies_phase() {
        let (values, n_comp, _) = analysis_frequency_response_view_values(
            &[1.0, 0.0],
            Some("phase_rotated_real"),
            Some(std::f64::consts::FRAC_PI_2),
        )
        .expect("phase rotated view should resolve");

        assert!((values[0]).abs() < 1.0e-12);
        assert_eq!(n_comp, 1);
    }

    #[test]
    fn production_cpu_frequency_response_runtime_is_fem_runtime() {
        let mut snapshot = default_current_live_state(&CurrentLiveSnapshotRequest {
            frozen_spins_runtime_status: None,
            session_id: "frequency-response-production-cpu".to_string(),
            coupled_checkpoint: None,
            session: None,
            session_status: None,
            metadata: None,
            mesh_workspace: None,
            stage_execution: None,
            simulation_preparation: None,
            run: None,
            live_state: None,
            latest_scalar_row: None,
            latest_fields: None,
            replace_latest_fields: false,
            field_generation: None,
            preview_fields: None,
            clear_preview_cache: false,
            engine_log: None,
            solver_profile: None,
            fem_mesh: None,
        });
        snapshot.capabilities = Some(BackendCapabilities {
            engine_id: RuntimeEngineId::FemFrequencyResponseProductionCpu,
            capability_profile_version: "test".to_string(),
            supported_terms: Vec::new(),
            term_scopes: std::collections::BTreeMap::new(),
            feature_capabilities: std::collections::BTreeMap::new(),
            supported_demag_realizations: Vec::new(),
            preview_quantities: Vec::new(),
            snapshot_quantities: Vec::new(),
            scalar_outputs: Vec::new(),
            resolved_quantity_registry: None,
            approximate_operators: Vec::new(),
            supports_frequency_response: false,
            supports_coupled_magnetoelastic_quasistatic: false,
            supports_coupled_magnetoelastic_elastodynamic: false,
            supports_frequency_domain_elastodynamics: false,
            supports_coupled_eigenmodes: false,
            supports_lossy_fallback_override: false,
        });

        assert!(is_fem_runtime(&snapshot));
    }

    #[test]
    fn eigen_mode_view_phase_rotated_real_returns_xyz_values() {
        let (values, n_comp, default_component) = analysis_complex_vector_view_values(
            &[1.0, 0.0, 0.0, 1.0, 3.0, 4.0],
            Some("phase_rotated_real"),
            Some(std::f64::consts::FRAC_PI_2),
        )
        .expect("phase rotated vector view should resolve");

        assert!((values[0]).abs() < 1.0e-12);
        assert!((values[1] + 1.0).abs() < 1.0e-12);
        assert_eq!(values[2], -4.0);
        assert_eq!(n_comp, 3);
        assert_eq!(default_component, Some("full"));
    }

    #[test]
    fn eigen_mode_view_abs_alias_returns_xyz_amplitudes() {
        let (values, n_comp, default_component) = analysis_complex_vector_view_values(
            &[3.0, 4.0, 5.0, 12.0, 8.0, 15.0],
            Some("abs"),
            None,
        )
        .expect("abs vector view should resolve");

        assert_eq!(values, vec![5.0, 13.0, 17.0]);
        assert_eq!(n_comp, 3);
        assert_eq!(default_component, Some("full"));
    }

    #[test]
    fn analysis_field_vector_binary_uses_fmvp_v5_explicit_nodes_for_analysis_payload() {
        let mut snapshot = default_current_live_state(&CurrentLiveSnapshotRequest {
            frozen_spins_runtime_status: None,
            session_id: "analysis-field-fem-scope".to_string(),
            coupled_checkpoint: None,
            session: None,
            session_status: None,
            metadata: None,
            mesh_workspace: None,
            stage_execution: None,
            simulation_preparation: None,
            run: None,
            live_state: None,
            latest_scalar_row: None,
            latest_fields: None,
            replace_latest_fields: false,
            field_generation: None,
            preview_fields: None,
            clear_preview_cache: false,
            engine_log: None,
            solver_profile: None,
            fem_mesh: None,
        });
        snapshot.fem_mesh = Some(FemMeshPayload {
            quadratic_geometry: None,
            facets: fullmag_ir::FemFacetConnectivityIR::empty(),
            boundary_markers: Vec::new(),
            domain_frame: None,
            domain_mesh_mode: None,
            element_markers: vec![1],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[1, 2, 3, 4]]),
            generation_id: None,
            mesh_id: "mesh:analysis-field-fem-scope".to_string(),
            mesh_name: "analysis-field-fem-scope".to_string(),
            mesh_parts: vec![FemMeshPartPayload {
                boundary_face_count: 0,
                boundary_face_indices: Vec::new(),
                boundary_face_start: 0,
                bounds_max: None,
                bounds_min: None,
                element_count: 1,
                element_start: 0,
                geometry_id: Some("film_geom".to_string()),
                id: "part:film".to_string(),
                label: "Film".to_string(),
                material_id: None,
                node_count: 2,
                node_indices: vec![1, 3],
                node_start: 0,
                object_id: Some("film".to_string()),
                role: "magnetic_object".to_string(),
                facet_global_ordinals: Vec::new(),
            }],
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [1.0, 1.0, 1.0],
            ],
            object_segments: Vec::new(),
            per_domain_quality: std::collections::HashMap::new(),
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            build_report: None,
        }.into());
        let values = vec![1.0, 0.0, 0.0, 0.0, 1.0, 0.0];

        let serialized = serialize_analysis_field_vector_binary(
            &snapshot,
            "analysis:frequency-response:frequency-0000",
            3,
            [2, 1, 1],
            &values,
            None,
        )
        .expect("analysis FEM field should serialize");
        let binary = serialized.bytes;

        assert_eq!(&binary[0..4], b"FMVP");
        assert_eq!(binary[4], 5);
        assert_eq!(
            serialized.indexing,
            FieldVectorIndexing::ExplicitNodeIndices
        );
        assert!(serialized.topology_hash.is_some());
        assert_eq!(binary[6], 3);
        assert_eq!(u32::from_le_bytes(binary[12..16].try_into().unwrap()), 6);
        assert_eq!(u32::from_le_bytes(binary[16..20].try_into().unwrap()), 2);
        let metadata_len = u32::from_le_bytes(binary[8..12].try_into().unwrap()) as usize;
        assert!(metadata_len >= 88);
        let metadata_start = 48;
        assert_eq!(&binary[metadata_start..metadata_start + 4], b"FMMI");
        assert_eq!(
            u32::from_le_bytes(
                binary[metadata_start + 56..metadata_start + 60]
                    .try_into()
                    .unwrap()
            ),
            1
        );
        assert_eq!(
            u32::from_le_bytes(
                binary[metadata_start + 60..metadata_start + 64]
                    .try_into()
                    .unwrap()
            ),
            2
        );
        let scope_kind_len = u16::from_le_bytes(
            binary[metadata_start + 64..metadata_start + 66]
                .try_into()
                .unwrap(),
        ) as usize;
        let scope_id_len = u16::from_le_bytes(
            binary[metadata_start + 66..metadata_start + 68]
                .try_into()
                .unwrap(),
        ) as usize;
        let generation_id_len = u16::from_le_bytes(
            binary[metadata_start + 8..metadata_start + 10]
                .try_into()
                .unwrap(),
        ) as usize;
        assert_eq!(
            u16::from_le_bytes(
                binary[metadata_start + 4..metadata_start + 6]
                    .try_into()
                    .unwrap()
            ),
            4
        );
        let source_lengths = [10usize, 12, 14].map(|offset| {
            u16::from_le_bytes(
                binary[metadata_start + offset..metadata_start + offset + 2]
                    .try_into()
                    .unwrap(),
            ) as usize
        });
        let full_quantity_id_len = u16::from_le_bytes(
            binary[metadata_start + 80..metadata_start + 82]
                .try_into()
                .unwrap(),
        ) as usize;
        let node_indices_start = metadata_start
            + 88
            + scope_kind_len
            + scope_id_len
            + generation_id_len
            + source_lengths.iter().sum::<usize>()
            + full_quantity_id_len;
        assert_eq!(
            u32::from_le_bytes(
                binary[node_indices_start..node_indices_start + 4]
                    .try_into()
                    .unwrap()
            ),
            1
        );
        assert_eq!(
            u32::from_le_bytes(
                binary[node_indices_start + 4..node_indices_start + 8]
                    .try_into()
                    .unwrap()
            ),
            3
        );

        // The accepted native map overrides marker-derived membership even
        // when both maps have the same number of samples.
        let exact_scope = super::ResolvedFieldScope {
            domain: ResolvedFieldScopeDomain::Magnetic, kind: "magnetic_only".into(), id: None,
            node_indices: vec![0, 4], value_indices: Vec::new(), grid: None, carrier_hash: None,
        };
        let exact = serialize_analysis_field_vector_binary(
            &snapshot, "analysis:frequency-response:frequency-0000", 3, [2,1,1], &values, Some(&exact_scope),
        ).expect("exact native sample mapping must be retained");
        assert_eq!(exact.indexing, FieldVectorIndexing::ExplicitNodeIndices);
        assert_eq!(exact.node_index_count, Some(2));
        assert_eq!(u32::from_le_bytes(exact.bytes[node_indices_start..node_indices_start+4].try_into().unwrap()), 0);
        assert_eq!(u32::from_le_bytes(exact.bytes[node_indices_start+4..node_indices_start+8].try_into().unwrap()), 4);

        let unmappable_values = vec![0.0; 6 * 3];
        let error = match serialize_analysis_field_vector_binary(
            &snapshot,
            "analysis:eigen:sample-0000:mode-0002",
            3,
            [6, 1, 1],
            &unmappable_values,
            None,
        ) {
            Err(error) => error,
            Ok(_) => panic!("unmapped analysis points must not fall back to unverified binary"),
        };
        assert_eq!(error.status, axum::http::StatusCode::CONFLICT);
        assert!(error
            .message
            .contains("analysis_field_node_mapping_unavailable"));
    }

    #[test]
    fn frequency_response_real_view_can_project_xyz_components() {
        let (values, n_comp, default_component) = analysis_frequency_response_view_values(
            &[
                1.0, 10.0, 2.0, 20.0, 3.0, 30.0, 4.0, 40.0, 5.0, 50.0, 6.0, 60.0,
            ],
            Some("real"),
            None,
        )
        .expect("real vector response view should resolve");
        let component = parse_component(Some("y"), n_comp).expect("y component is valid");
        let (out_n_comp, projected) =
            project_values(&values, n_comp, &component).expect("y projection should resolve");

        assert_eq!(values, vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        assert_eq!(n_comp, 3);
        assert_eq!(default_component, Some("full"));
        assert_eq!(out_n_comp, 1);
        assert_eq!(projected, vec![2.0, 5.0]);
    }

    #[test]
    fn rejects_unknown_frequency_response_view() {
        let error = analysis_frequency_response_view_values(&[1.0, 0.0], Some("bad"), None)
            .expect_err("unknown view should fail");

        assert!(
            error
                .message
                .contains("unsupported frequency-domain field view"),
            "{}",
            error.message
        );
    }

    #[test]
    fn analysis_artifact_generation_precondition_requires_metadata_binding() {
        use fullmag_runner::artifact_generation::{
            GenerationBody, GenerationCommit, GenerationMember, COMMIT_PATH,
        };
        use sha2::{Digest, Sha256};
        use std::collections::BTreeMap;

        let root = std::env::temp_dir().join(format!(
            "field-artifact-generation-precondition-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(root.join("frequency_domain")).unwrap();
        std::fs::create_dir_all(root.join("eigen")).unwrap();
        let member_path = "eigen/field.bin";
        let member_bytes = b"verified field";
        std::fs::write(root.join(member_path), member_bytes).unwrap();
        let content = GenerationBody {
            schema_version: "frequency_domain_artifact_generation.v1".to_string(),
            producer: None,
            members: BTreeMap::from([(
                member_path.to_string(),
                GenerationMember {
                    byte_length: member_bytes.len() as u64,
                    sha256: format!("sha256:{:x}", Sha256::digest(member_bytes)),
                },
            )]),
        };
        let generation_id = format!(
            "sha256:{:x}",
            Sha256::digest(serde_json::to_vec(&content).unwrap())
        );
        let commit = GenerationCommit {
            generation_id: generation_id.clone(),
            content,
        };
        std::fs::write(
            root.join(COMMIT_PATH),
            serde_json::to_vec_pretty(&commit).unwrap(),
        )
        .unwrap();
        let generation = fullmag_runner::artifact_generation::capture(&root)
            .unwrap()
            .unwrap();
        let query = |expected_artifact_generation_id: Option<&str>| {
            serde_json::from_value::<FieldVectorQuery>(serde_json::json!({
                "expected_artifact_generation_id": expected_artifact_generation_id
            }))
            .unwrap()
        };

        assert_eq!(
            super::validate_analysis_artifact_generation_precondition(
                &query(Some(&generation_id)),
                Some(&generation),
                member_path,
            )
            .unwrap()
            .as_deref(),
            Some(generation_id.as_str())
        );
        assert!(super::validate_analysis_artifact_generation_precondition(
            &query(None),
            Some(&generation),
            member_path,
        )
        .is_err());
        assert!(super::validate_analysis_artifact_generation_precondition(
            &query(Some("sha256:wrong")),
            Some(&generation),
            member_path,
        )
        .is_err());
        assert!(super::validate_analysis_artifact_generation_precondition(
            &query(Some(&generation_id)),
            None,
            member_path,
        )
        .is_err());
        assert_eq!(
            super::validate_analysis_artifact_generation_precondition(
                &query(None),
                None,
                member_path,
            )
            .unwrap(),
            None
        );

        std::fs::remove_dir_all(root).unwrap();
    }

    fn generation_test_mesh() -> FemMeshPayload {
        FemMeshPayload {
            quadratic_geometry: None,
            mesh_name: "gen-cache-test".to_string(),
            mesh_id: "mesh:gen-cache-test".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
            ],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
            element_markers: vec![1],
            facets: fullmag_ir::FemFacetConnectivityIR::empty(),
            boundary_markers: Vec::new(),
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            object_segments: Vec::new(),
            mesh_parts: Vec::new(),
            domain_mesh_mode: None,
            domain_frame: None,
            generation_id: Some("mesh-gen-immutable-1".to_string()),
            per_domain_quality: std::collections::HashMap::new(),
            build_report: None,
        }
    }

    #[test]
    fn response_map_p2_run_scoped_fmvp_projects_only_authenticated_vertices() {
        assert_run_scoped_response_map(true);
    }

    #[test]
    fn response_map_p1_run_scoped_fmvp_uses_verified_nonprefix_map() {
        assert_run_scoped_response_map(false);
    }

    fn assert_run_scoped_response_map(p2: bool) {
        use serde_json::json;

        let root = tempfile::tempdir().unwrap();
        let mesh = generation_test_mesh();
        let fingerprint = fullmag_runner::fem_mesh_topology_fingerprint(&mesh);
        // Geometry alone would mark all four vertices as magnetic. The
        // immutable input restricts the samples to vertices 1 and 3.
        let (map, full_count, indexing, p2_map) = if p2 {
            (
                vec![1_u64, 3, 5, 9],
                10,
                "bernstein_p2_vertices_then_mfem_edges",
                Some(format!("sha256:{}", "d".repeat(64))),
            )
        } else {
            (vec![1_u64, 3], 4, "full_domain_node_order", None)
        };
        let bytes = map.iter().flat_map(|i| i.to_le_bytes()).collect::<Vec<_>>();
        let binding = json!({
            "full_node_count": full_count, "native_node_count": map.len(),
            "topology_fingerprint": format!("sha256:{}", "a".repeat(64)),
            "equilibrium_sha256": "b".repeat(64),
            "magnetic_node_indices_sha256": fullmag_session::hex_sha256(&bytes),
        });
        let mut descriptor = binding.clone();
        descriptor["magnetic_node_indices"] = json!(map);
        let input = json!({
            "schema_version": "fullmag.fem.driven_response_input.v1",
            "descriptor": descriptor, "equilibrium_verified": !p2,
            "source_mesh_identity": {
                "mesh_generation_id": mesh.generation_id, "topology_fingerprint": fingerprint,
                "node_count": 4, "indexing": indexing,
                "p2_map_sha256": p2_map,
            },
        });
        let payload = "response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0";
        let mut point = json!({
            "schema_version": "fullmag.fem.driven_response_point.v1",
            "source_mesh_generation_id": mesh.generation_id,
            "source_mesh_topology_fingerprint": fingerprint, "p2_map_sha256": p2_map,
            "component_count": 3, "component_basis": "global_xyz",
            "complex_pair_count": map.len() * 3, "payload_value_count": map.len() * 6,
            "field_payload_path": payload,
            "available_views": super::default_frequency_domain_field_views(),
            "default_view": "real", "default_phase_rad": 0.0,
        });
        point.as_object_mut().unwrap().extend(binding.as_object().unwrap().clone());
        let sweep = "response/magnetic_response_sweep.v3.json";
        let mut manifest = json!({"artifacts": {
            "response_sweep_v3_path": sweep,
            "response_input_descriptor_v1_path": "input/descriptor.v1.json",
        }});
        if !p2 {
            manifest["equilibrium_verified"] = json!(true);
            manifest["input_provenance"] = json!({
                "equilibrium_verified": true, "equilibrium_sha256": "b".repeat(64),
            });
        }
        fullmag_runner::artifact_generation::publish_immutable(root.path(), None, vec![
            ("metadata.json".into(), serde_json::to_vec(&mesh).unwrap()),
            ("frequency_domain/manifest.v1.json".into(), serde_json::to_vec(&manifest).unwrap()),
            (sweep.into(), b"{}".to_vec()),
            ("input/descriptor.v1.json".into(), serde_json::to_vec(&input).unwrap()),
            ("input/magnetic_node_indices.u64le".into(), bytes),
            ("response/frequency_points/frequency_0000.json".into(), serde_json::to_vec(&point).unwrap()),
            (payload.into(), vec![0_u8; map.len() * 6 * 8]),
        ]).unwrap();
        let response = super::build_run_scoped_field_vector_response(
            root.path(), "response-run", "analysis:frequency-response:frequency-0000",
            &Default::default(), &axum::http::HeaderMap::new(),
        ).unwrap();
        assert_eq!(response.headers()["x-fullmag-point-count"], "2");
        assert_eq!(response.headers()["x-fullmag-node-index-count"], "2");
    }

    #[test]
    fn load_run_scoped_fem_mesh_reads_and_caches_immutable_generation_metadata() {
        let root = std::env::temp_dir().join(format!(
            "run-scoped-fem-mesh-gen-cache-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&root).unwrap();

        let mesh = generation_test_mesh();
        let expected_fp = fullmag_runner::fem_mesh_topology_fingerprint(&mesh);
        let mesh_bytes = serde_json::to_vec(&mesh).unwrap();
        let commit = fullmag_runner::artifact_generation::publish_immutable(
            &root,
            None,
            vec![("metadata.json".to_string(), mesh_bytes)],
        )
        .unwrap();

        // First load parses immutable generation metadata.json and populates cache.
        let loaded = super::load_run_scoped_fem_mesh(&root)
            .unwrap()
            .expect("immutable generation metadata.json should resolve RunScopedFemMesh");
        assert_eq!(loaded.topology_fingerprint, expected_fp);
        assert_eq!(loaded.payload.nodes.len(), 4);

        // Removing the underlying generation metadata file while preserving the commit
        // pointer proves a subsequent load is served from the immutable generation cache.
        let gen_hex = commit
            .generation_id
            .strip_prefix("sha256:")
            .unwrap_or(&commit.generation_id);
        let stored_metadata = root
            .join("frequency_domain")
            .join("generations")
            .join(gen_hex)
            .join("metadata.json");
        assert!(stored_metadata.is_file());
        std::fs::remove_file(&stored_metadata).unwrap();

        let cached = super::load_run_scoped_fem_mesh(&root)
            .unwrap()
            .expect("cached generation mesh must resolve without re-reading metadata.json");
        assert_eq!(cached.topology_fingerprint, expected_fp);
        assert_eq!(cached.payload.nodes.len(), 4);

        // Run-scoped FMMT v2 mesh response succeeds using the resolved mesh.
        let resp = super::build_run_scoped_field_mesh_response_with_fallback_mesh(
            &root,
            "current",
            "analysis:eigen:sample-0000:mode-0000",
            &axum::http::HeaderMap::new(),
            None,
        )
        .expect("run-scoped mesh response should succeed from cached generation mesh");
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get("x-fullmag-mesh-topology-hash")
                .and_then(|v| v.to_str().ok()),
            Some(expected_fp.as_str())
        );

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn load_run_scoped_fem_mesh_from_source_rejects_oversized_member_byte_length() {
        use crate::accepted_study_worker::recovered_modal_publication::{
            recover_modal_publication, tests::setup_failed_modal_attempt,
            RecoverModalPublicationRequest,
        };
        use crate::modal_artifact_source::{resolve_cas_modal_source_for_run, ModalArtifactSource};
        use fullmag_application::ModalEigenManifestMember;

        let fixture = setup_failed_modal_attempt(false);
        recover_modal_publication(
            &fixture.store,
            &fixture.run_id,
            &RecoverModalPublicationRequest {
                task_id: fixture.task_id.clone(),
                attempt_id: fixture.attempt_id.clone(),
                ownership_epoch: fixture.ownership_epoch,
                reason: "verify bounded FEM mesh ceiling".into(),
            },
        )
        .expect("recover modal publication");
        std::fs::remove_dir_all(&fixture.attempt_dir).expect("delete attempt dir");

        let store = std::sync::Arc::new(
            fullmag_session::SessionStore::open_existing(fixture.store.root()).unwrap(),
        );
        let resolved = resolve_cas_modal_source_for_run(&store, &fixture.run_id)
            .unwrap()
            .expect("recovered CAS source");
        let ModalArtifactSource::CasManifest {
            manifest,
            local_fast_root,
            is_recovered,
            ..
        } = resolved.source
        else {
            panic!("expected CasManifest source");
        };

        let mut oversized_manifest = (*manifest).clone();
        oversized_manifest.members.insert(
            "metadata.json".into(),
            ModalEigenManifestMember {
                object_ref: "0".repeat(64),
                byte_length: super::MAX_CAS_FEM_MESH_JSON_BYTES + 1,
            },
        );
        let forged_source = ModalArtifactSource::CasManifest {
            store,
            manifest: std::sync::Arc::new(oversized_manifest),
            local_fast_root,
            is_recovered,
        };

        let err = super::load_run_scoped_fem_mesh_from_source(&forged_source)
            .expect_err("oversized CAS metadata.json member.byte_length must be rejected");
        assert_eq!(err.status, axum::http::StatusCode::CONFLICT);
        assert!(
            err.message.contains("exceeds byte limit"),
            "oversized metadata.json must fail byte ceiling check before reading CAS: {}",
            err.message
        );
    }

    #[test]
    fn eigen_mode_metadata_returns_404_for_spectrum_only_mode_and_500_for_orphaned_payload() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("eigen")).unwrap();
        let source = crate::modal_artifact_source::ModalArtifactSource::from_local_root(
            dir.path().to_path_buf(),
        )
        .unwrap();

        // 1. Spectrum-only mode (no metadata JSON and no Zarr/binary field payload) -> 404 Not Found.
        let err_404 =
            super::eigen_mode_data_plane_metadata_from_mode_artifact_in_source(&source, 0, 4)
                .err()
                .expect("spectrum-only mode must return 404, not 500");
        assert_eq!(err_404.status, axum::http::StatusCode::NOT_FOUND);
        assert!(
            err_404.message.contains("mode_field_not_saved"),
            "expected mode_field_not_saved message, got: {}",
            err_404.message
        );

        // A scalar potential certificate is valid without a saved magnetization vector.
        let mode = dir.path().join("eigen/modes/sample_0000/mode_0004.json");
        std::fs::create_dir_all(mode.parent().unwrap()).unwrap();
        std::fs::write(&mode, br#"{"potential_payload_path":"eigen/mode_fields/sample_0000/mode_0004/potential_real_split.bin"}"#).unwrap();
        let scalar_only = super::eigen_mode_data_plane_metadata_from_mode_artifact_in_source(&source, 0, 4)
            .err().expect("pure potential does not publish m");
        assert_eq!(scalar_only.status, axum::http::StatusCode::NOT_FOUND);

        // 2. Orphaned Zarr payload present without its metadata JSON -> 500 Internal Server Error.
        let zarr_chunk_dir = dir
            .path()
            .join("eigen/mode_fields.zarr/sample_0000/mode_0005/vector_xyz_complex");
        std::fs::create_dir_all(&zarr_chunk_dir).unwrap();
        std::fs::write(zarr_chunk_dir.join("0.0.0"), vec![0u8; 48]).unwrap();
        let source_with_orphan = crate::modal_artifact_source::ModalArtifactSource::from_local_root(
            dir.path().to_path_buf(),
        )
        .unwrap();
        let err_500 = super::eigen_mode_data_plane_metadata_from_mode_artifact_in_source(
            &source_with_orphan,
            0,
            5,
        )
        .err()
        .expect("orphaned payload without metadata must remain 500 integrity error");
        assert_eq!(err_500.status, axum::http::StatusCode::INTERNAL_SERVER_ERROR);
        assert!(
            err_500
                .message
                .contains("eigen mode field payload is present but metadata"),
            "unexpected error message: {}",
            err_500.message
        );
    }

    #[test]
    fn run_scoped_plain_field_values_finds_snapshot_in_sibling_stage_dir() {
        let dir = tempfile::tempdir().expect("tempdir");
        let artifacts_dir = dir.path().join("artifacts");
        let snap_dir = dir
            .path()
            .join("stages/stage_01_flat_hysteresis/hysteresis_snapshots/pt_0005");
        std::fs::create_dir_all(&artifacts_dir).unwrap();
        std::fs::create_dir_all(&snap_dir).unwrap();
        std::fs::write(
            snap_dir.join("m.json"),
            serde_json::json!({
                "grid": [2, 1, 1],
                "values": [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]
            })
            .to_string(),
        )
        .unwrap();

        let (values, grid) = super::load_run_scoped_plain_field_values(
            &artifacts_dir,
            "m",
            Some("pt_0005"),
            Some("stage_01_flat_hysteresis"),
        )
        .expect("load hysteresis snapshot from sibling stage dir");
        assert_eq!(grid, [2, 1, 1]);
        assert_eq!(values, vec![1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    }

    #[test]
    fn run_scoped_plain_field_values_reads_last_sample_of_primary_store() {
        let dir = tempfile::tempdir().expect("tempdir");
        let array = dir.path().join("results.zarr/stages/stage_0000_run/fields/m");
        std::fs::create_dir_all(&array).unwrap();
        std::fs::write(
            array.join(".zarray"),
            serde_json::json!({
                "zarr_format": 2, "shape": [3, 6], "chunks": [2, 6], "dtype": "<f8",
                "compressor": null, "order": "C", "filters": null, "fill_value": null
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            array.join(".zattrs"),
            serde_json::json!({
                "component_count": 3, "storage_layout": "soa_component_major",
                "provenance": {"layout": {"grid_cells": [2, 1, 1]}}
            })
            .to_string(),
        )
        .unwrap();
        // The last chunk holds one real sample and one padding row.
        let last = [1.0_f64, 0.0, 0.0, 1.0, 0.0, 0.0];
        let chunk: Vec<u8> = last
            .iter()
            .chain([9.0; 6].iter())
            .flat_map(|value| value.to_le_bytes())
            .collect();
        std::fs::write(array.join("1.0"), chunk).unwrap();

        let (values, grid) =
            super::load_run_scoped_plain_field_values(dir.path(), "m", None, None)
                .expect("load the last stored sample");
        assert_eq!(grid, [2, 1, 1]);
        assert_eq!(values, vec![1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    }
}
fn is_airbox_selection_id(id: &str) -> bool {
    matches!(id, "universe-airbox" | "universe-airbox-mesh")
}
