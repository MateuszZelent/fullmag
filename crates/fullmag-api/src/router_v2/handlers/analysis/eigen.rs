//! Eigen endpoints — spectrum, mode, dispersion, branches.

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::Value;

use crate::artifacts::parse_eigen_dispersion_csv;
use crate::error::ApiError;
use crate::modal_artifact_source::{resolve_current_modal_artifact_source, ModalArtifactSource};
use crate::types::{AppState, EigenDispersionResponse, EigenModeQuery};

async fn read_source_json_optional(
    source: &ModalArtifactSource,
    relative_path: &'static str,
) -> Result<Option<Value>, ApiError> {
    let source = source.clone();
    tokio::task::spawn_blocking(move || {
        Ok(source
            .read_member_json(relative_path, super::results::MAX_RESULT_ARTIFACT_BYTES)?
            .map(|(value, _)| value))
    })
    .await
    .map_err(|error| ApiError::internal(format!("read modal artifact task failed: {error}")))?
}

async fn read_source_json_required(
    source: &ModalArtifactSource,
    relative_path: &str,
) -> Result<Value, ApiError> {
    let source = source.clone();
    let rel = relative_path.to_owned();
    let result = tokio::task::spawn_blocking(move || {
        source.read_member_json(&rel, super::results::MAX_RESULT_ARTIFACT_BYTES)
    })
    .await
    .map_err(|error| ApiError::internal(format!("read modal artifact task failed: {error}")))??;
    result.map(|(value, _)| value).ok_or_else(|| {
        ApiError::not_found(format!(
            "modal artifact `{relative_path}` not found in active generation"
        ))
    })
}

async fn read_source_text_required(
    source: &ModalArtifactSource,
    relative_path: &str,
) -> Result<String, ApiError> {
    let source = source.clone();
    let rel = relative_path.to_owned();
    let bytes = tokio::task::spawn_blocking(move || {
        source.read_member_bytes(&rel, super::results::MAX_RESULT_ARTIFACT_BYTES)
    })
    .await
    .map_err(|error| ApiError::internal(format!("read modal artifact task failed: {error}")))??
    .map(|(bytes, _)| bytes)
    .ok_or_else(|| {
        ApiError::not_found(format!(
            "modal artifact `{relative_path}` not found in active generation"
        ))
    })?;
    String::from_utf8(bytes).map_err(|error| {
        ApiError::internal(format!(
            "invalid UTF-8 in modal artifact `{relative_path}`: {error}"
        ))
    })
}

fn eigen_mode_relative_path(sample_index: Option<u32>, mode_index: u32) -> String {
    match sample_index {
        Some(sample) => format!("eigen/modes/sample_{sample:04}/mode_{mode_index:04}.json"),
        None => format!("eigen/modes/mode_{mode_index:04}.json"),
    }
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/eigenmodes/spectrum",
    responses(
        (status = 200, description = "Eigen spectrum"),
        (status = 404, description = "No eigen spectrum artifact"),
    ),
    tag = "analysis"
)]
pub async fn get_spectrum(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    let (source, request_context) = resolve_current_modal_artifact_source(&state).await?;
    for candidate in ["eigen/spectrum.json", "eigen/metadata/eigen_summary.json"] {
        if let Some(value) = read_source_json_optional(&source, candidate).await? {
            crate::validate_current_live_request_context(&state, &request_context).await?;
            return Ok(Json(value));
        }
    }
    Err(ApiError::not_found(
        "no eigen spectrum artifact found in the active workspace",
    ))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/eigen/spectrum.v2",
    responses(
        (status = 200, description = "Eigen spectrum artifact v2"),
        (status = 404, description = "No eigen spectrum v2 artifact"),
    ),
    tag = "analysis"
)]
pub async fn get_spectrum_v2(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    let (source, request_context) = resolve_current_modal_artifact_source(&state).await?;
    let value = read_source_json_required(&source, "eigen/spectrum.v2.json").await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(value))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/eigenmodes/modes/{mode_id}",
    params(
        ("index" = u32, Query, description = "Mode index"),
        ("sample_index" = Option<u32>, Query, description = "Optional k-sample index"),
    ),
    responses(
        (status = 200, description = "Eigen mode data"),
        (status = 404, description = "Mode not found"),
    ),
    tag = "analysis"
)]
pub async fn get_mode(
    State(state): State<Arc<AppState>>,
    Query(query): Query<EigenModeQuery>,
) -> Result<Json<Value>, ApiError> {
    let (source, request_context) = resolve_current_modal_artifact_source(&state).await?;
    let source_for_read = source.clone();
    let sample_index = query.sample_index;
    let mode_index = query.index;
    let value = tokio::task::spawn_blocking(move || {
        read_selected_eigen_mode(&source_for_read, sample_index, mode_index)
    })
    .await
    .map_err(|error| ApiError::internal(format!("read modal artifact task failed: {error}")))??;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(value))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/eigen/modes/{sample_index}/{mode_index}",
    params(
        ("sample_index" = u32, Path, description = "K-path sample index"),
        ("mode_index" = u32, Path, description = "Raw mode index within the sample"),
    ),
    responses(
        (status = 200, description = "Eigen mode artifact v2"),
        (status = 404, description = "Mode not found"),
    ),
    tag = "analysis"
)]
pub async fn get_mode_v2(
    State(state): State<Arc<AppState>>,
    Path((sample_index, mode_index)): Path<(u32, u32)>,
) -> Result<Json<Value>, ApiError> {
    let (source, request_context) = resolve_current_modal_artifact_source(&state).await?;
    let relative_path = eigen_mode_relative_path(Some(sample_index), mode_index);
    let value = read_source_json_required(&source, &relative_path).await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(value))
}

/// Decodes raw `<f8` LE `[n_nodes, 3, 2]` complex vectors into legacy mode arrays.
///
/// `real`, `imag`, `amplitude`, and `max_amplitude` are exact for complex 2x2 modes.
/// Because orthonormal `(e1, e2)` tangent basis vectors are not persisted in
/// `vector_xyz_complex`, the auxiliary Cartesian-component phase (`atan2(ix + iy + iz, rx + ry + rz)`
/// with dominant-component fallback near cancellation) is returned strictly under the
/// versioned `phase_cartesian_fallback_rad` key (`phase_representation = "cartesian_sum_fallback.v1"`)
/// rather than overloading the native tangent-frame `phase` key (`atan2(Im(u1+u2), Re(u1+u2))`).
/// Exact tangent-frame legacy `phase` requires `legacy_export=true` or `profile="qualification"`.
fn decode_zarr_complex_vectors_f64_le(
    bytes: &[u8],
    zarr_chunk_path: &str,
) -> Result<(Vec<[f64; 3]>, Vec<[f64; 3]>, Vec<f64>, Vec<f64>, f64), ApiError> {
    if bytes.is_empty() || bytes.len() % 48 != 0 {
        return Err(ApiError::internal(format!(
            "mode field Zarr chunk `{zarr_chunk_path}` byte length {} is not a positive multiple of 48",
            bytes.len()
        )));
    }
    let node_count = bytes.len() / 48;
    let mut real = Vec::with_capacity(node_count);
    let mut imag = Vec::with_capacity(node_count);
    let mut amplitude = Vec::with_capacity(node_count);
    let mut phase = Vec::with_capacity(node_count);
    let mut max_amplitude = 0.0_f64;

    for node in 0..node_count {
        let base = node * 48;
        let read_f64 = |offset: usize| -> Result<f64, ApiError> {
            let value = f64::from_le_bytes(
                bytes[base + offset..base + offset + 8]
                    .try_into()
                    .map_err(|_| ApiError::internal("invalid Zarr float64 slice"))?,
            );
            if !value.is_finite() {
                return Err(ApiError::internal(format!(
                    "mode field Zarr chunk `{zarr_chunk_path}` contains non-finite scalar at node {node}"
                )));
            }
            Ok(value)
        };
        let (re0, im0) = (read_f64(0)?, read_f64(8)?);
        let (re1, im1) = (read_f64(16)?, read_f64(24)?);
        let (re2, im2) = (read_f64(32)?, read_f64(40)?);
        let amp = (re0 * re0 + re1 * re1 + re2 * re2 + im0 * im0 + im1 * im1 + im2 * im2).sqrt();
        max_amplitude = max_amplitude.max(amp);
        let ph = if amp == 0.0 {
            0.0
        } else {
            let sum_re = re0 + re1 + re2;
            let sum_im = im0 + im1 + im2;
            if sum_re.hypot(sum_im) > 1.0e-15 * amp {
                sum_im.atan2(sum_re)
            } else {
                let comps = [(re0, im0), (re1, im1), (re2, im2)];
                let (dom_re, dom_im) = comps
                    .into_iter()
                    .max_by(|a, b| (a.0 * a.0 + a.1 * a.1).total_cmp(&(b.0 * b.0 + b.1 * b.1)))
                    .unwrap_or((0.0, 0.0));
                dom_im.atan2(dom_re)
            }
        };
        real.push([re0, re1, re2]);
        imag.push([im0, im1, im2]);
        amplitude.push(amp);
        phase.push(ph);
    }

    Ok((real, imag, amplitude, phase, max_amplitude))
}

fn synthesize_legacy_mode_json_from_sample0(
    source: &ModalArtifactSource,
    sample0_path: &str,
    sample0_meta: &Value,
    mode_index: u32,
) -> Result<Value, ApiError> {
    let Some(obj) = sample0_meta.as_object() else {
        return Err(ApiError::internal(format!(
            "modal artifact `{sample0_path}` must be a JSON object"
        )));
    };
    let Some(zarr_chunk_path) = obj
        .get("zarr_chunk_path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
    else {
        return Err(ApiError::internal(format!(
            "modal artifact `{sample0_path}` has invalid `zarr_chunk_path`"
        )));
    };
    match obj.get("zarr_dtype") {
        None => {}
        Some(Value::String(dtype)) if dtype == "<f8" => {}
        Some(other) => {
            return Err(ApiError::internal(format!(
                "modal artifact `{sample0_path}` declares unsupported zarr_dtype `{other}`"
            )));
        }
    }
    match obj.get("zarr_compressor") {
        None | Some(Value::Null) => {}
        Some(other) => {
            return Err(ApiError::internal(format!(
                "modal artifact `{sample0_path}` declares unsupported zarr_compressor `{other}`"
            )));
        }
    }
    let sample_count = match obj.get("mode_field_sample_count").filter(|v| !v.is_null()) {
        Some(value) => Some(value.as_u64().ok_or_else(|| {
            ApiError::internal(format!(
                "modal artifact `{sample0_path}` has invalid `mode_field_sample_count`"
            ))
        })?),
        None => None,
    };
    let shape_count = match obj.get("zarr_shape").filter(|v| !v.is_null()) {
        Some(value) => {
            let dims = value.as_array().ok_or_else(|| {
                ApiError::internal(format!(
                    "modal artifact `{sample0_path}` has non-array `zarr_shape`"
                ))
            })?;
            if dims.len() != 3 || dims[1].as_u64() != Some(3) || dims[2].as_u64() != Some(2) {
                return Err(ApiError::internal(format!(
                    "modal artifact `{sample0_path}` has invalid `zarr_shape`: must be [n, 3, 2]"
                )));
            }
            Some(dims[0].as_u64().ok_or_else(|| {
                ApiError::internal(format!(
                    "modal artifact `{sample0_path}` has non-integer node count in `zarr_shape`"
                ))
            })?)
        }
        None => None,
    };
    let expected_nodes = match (sample_count, shape_count) {
        (Some(a), Some(b)) if a != b => {
            return Err(ApiError::internal(format!(
                "modal artifact `{sample0_path}` disagrees between mode_field_sample_count ({a}) and zarr_shape ({b})"
            )));
        }
        (Some(n), _) | (None, Some(n)) => Some(n),
        (None, None) => None,
    };
    let expected_bytes = expected_nodes
        .map(|n| {
            n.checked_mul(48).ok_or_else(|| {
                ApiError::internal(format!(
                    "modal artifact `{sample0_path}` node count {n} overflows byte length"
                ))
            })
        })
        .transpose()?;

    let (bytes, _) = source
        .read_field_payload(zarr_chunk_path, expected_bytes)?
        .ok_or_else(|| {
            ApiError::internal(format!(
                "mode field Zarr chunk `{zarr_chunk_path}` referenced by `{sample0_path}` not found"
            ))
        })?;
    if let Some(expected) = expected_bytes {
        if bytes.len() as u64 != expected {
            return Err(ApiError::internal(format!(
                "mode field Zarr chunk `{zarr_chunk_path}` byte length {} differs from expected {expected}",
                bytes.len()
            )));
        }
    }
    if let Some(declared_sha_value) = obj.get("payload_sha256").filter(|v| !v.is_null()) {
        let Some(declared_sha) = declared_sha_value.as_str() else {
            return Err(ApiError::internal(format!(
                "modal artifact `{sample0_path}` has non-string `payload_sha256`"
            )));
        };
        let actual_sha = format!("sha256:{}", fullmag_session::hex_sha256(&bytes));
        if actual_sha != declared_sha {
            return Err(ApiError::internal(format!(
                "mode field Zarr chunk `{zarr_chunk_path}` SHA-256 mismatch: expected {declared_sha}, got {actual_sha}"
            )));
        }
    }

    let (real, imag, amplitude, phase_cartesian_fallback, max_amplitude) =
        decode_zarr_complex_vectors_f64_le(&bytes, zarr_chunk_path)?;

    let mut synthesized = obj.clone();
    synthesized.remove("phase");
    synthesized.insert("index".to_string(), Value::from(mode_index));
    synthesized.insert("synthesized_from_zarr".to_string(), Value::Bool(true));
    synthesized.insert("max_amplitude".to_string(), serde_json::json!(max_amplitude));
    synthesized.insert("real".to_string(), serde_json::json!(real));
    synthesized.insert("imag".to_string(), serde_json::json!(imag));
    synthesized.insert("amplitude".to_string(), serde_json::json!(amplitude));
    synthesized.insert("legacy_tangent_phase_available".to_string(), Value::Bool(false));
    synthesized.insert(
        "phase_representation".to_string(),
        Value::String("cartesian_sum_fallback.v1".to_string()),
    );
    synthesized.insert(
        "phase_cartesian_fallback_rad".to_string(),
        serde_json::json!(phase_cartesian_fallback),
    );
    Ok(Value::Object(synthesized))
}

// An explicit sample is authoritative. Missing, unreadable or malformed
// sample artifacts must preserve their error instead of selecting a legacy mode.
pub(crate) fn read_selected_eigen_mode(
    source: &ModalArtifactSource,
    sample_index: Option<u32>,
    mode_index: u32,
) -> Result<Value, ApiError> {
    let relative_path = eigen_mode_relative_path(sample_index, mode_index);
    if let Some((value, _)) =
        source.read_member_json(&relative_path, super::results::MAX_RESULT_ARTIFACT_BYTES)?
    {
        return Ok(value);
    }
    if sample_index.is_some() {
        return Err(ApiError::not_found(format!(
            "modal artifact `{relative_path}` not found in active generation"
        )));
    }
    let sample0_rel = eigen_mode_relative_path(Some(0), mode_index);
    let Some((sample0_meta, _)) =
        source.read_member_json(&sample0_rel, super::results::MAX_RESULT_ARTIFACT_BYTES)?
    else {
        return Err(ApiError::not_found(format!(
            "modal artifact `{relative_path}` not found in active generation"
        )));
    };
    let has_zarr_chunk = sample0_meta
        .as_object()
        .and_then(|obj| obj.get("zarr_chunk_path"))
        .is_some_and(|value| !value.is_null());
    if !has_zarr_chunk {
        return Err(ApiError::not_found(format!(
            "modal artifact `{relative_path}` not found in active generation"
        )));
    }
    synthesize_legacy_mode_json_from_sample0(source, &sample0_rel, &sample0_meta, mode_index)
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/eigenmodes/dispersion",
    responses(
        (status = 200, description = "Eigen dispersion data"),
        (status = 404, description = "No dispersion data"),
    ),
    tag = "analysis"
)]
pub async fn get_dispersion(
    State(state): State<Arc<AppState>>,
) -> Result<Json<EigenDispersionResponse>, ApiError> {
    let (source, request_context) = resolve_current_modal_artifact_source(&state).await?;
    let csv_path = if source.contains_member("eigen/dispersion.csv") {
        "eigen/dispersion.csv"
    } else {
        "eigen/dispersion/branch_table.csv"
    };
    let csv_content = read_source_text_required(&source, csv_path).await?;
    let path_metadata =
        read_source_json_optional(&source, "eigen/dispersion/path.json").await?;
    let response = EigenDispersionResponse {
        csv_path: csv_path.to_string(),
        path_metadata,
        rows: parse_eigen_dispersion_csv(&csv_content)?,
    };
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(response))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/eigen/dispersion.csv",
    responses(
        (status = 200, description = "Eigen dispersion CSV v2"),
        (status = 404, description = "No dispersion CSV"),
    ),
    tag = "analysis"
)]
pub async fn get_dispersion_csv(State(state): State<Arc<AppState>>) -> Result<Response, ApiError> {
    let (source, request_context) = resolve_current_modal_artifact_source(&state).await?;
    let csv = read_source_text_required(&source, "eigen/dispersion.csv").await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(([(header::CONTENT_TYPE, "text/csv; charset=utf-8")], csv).into_response())
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/eigenmodes/branches",
    responses(
        (status = 200, description = "Tracked branches"),
        (status = 404, description = "No branches data"),
    ),
    tag = "analysis"
)]
pub async fn get_branches(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    let (source, request_context) = resolve_current_modal_artifact_source(&state).await?;
    match read_source_json_optional(&source, "eigen/branches.json").await? {
        Some(value) => {
            crate::validate_current_live_request_context(&state, &request_context).await?;
            Ok(Json(value))
        }
        None => Err(ApiError::not_found(
            "no eigen/branches.json artifact found (single-k solve or legacy run)",
        )),
    }
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/eigen/branches.v2",
    responses(
        (status = 200, description = "Tracked eigen branches v2"),
        (status = 404, description = "No branches v2 data"),
    ),
    tag = "analysis"
)]
pub async fn get_branches_v2(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    let (source, request_context) = resolve_current_modal_artifact_source(&state).await?;
    let value = read_source_json_required(&source, "eigen/branches.v2.json").await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(value))
}

#[cfg(test)]
mod sample_selection_tests {
    use super::read_selected_eigen_mode;
    use crate::modal_artifact_source::ModalArtifactSource;
    use axum::http::StatusCode;
    use fullmag_application::{
        ModalEigenManifestMember, ModalEigenManifestOwner, ModalEigenManifestV2,
        MODAL_EIGEN_MANIFEST_SCHEMA_V2,
    };
    use fullmag_session::{hex_sha256, SessionStore};
    use serde_json::json;
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    struct ModeFixture(PathBuf);

    impl ModeFixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "fullmag-eigen-sample-{}-{nonce}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn write(&self, relative: &str, content: &str) {
            self.write_bytes(relative, content.as_bytes());
        }

        fn write_bytes(&self, relative: &str, content: &[u8]) {
            let path = self.0.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }

        fn source(&self) -> ModalArtifactSource {
            ModalArtifactSource::local_directory(self.0.clone(), None)
        }
    }

    impl Drop for ModeFixture {
        fn drop(&mut self) {
            // This directory is created exclusively by this fixture.
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn encode_complex_vectors_f64_le(vectors: &[[[f64; 2]; 3]]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(vectors.len() * 48);
        for node in vectors {
            for comp in node {
                bytes.extend_from_slice(&comp[0].to_le_bytes());
                bytes.extend_from_slice(&comp[1].to_le_bytes());
            }
        }
        bytes
    }

    #[test]
    fn missing_explicit_sample_does_not_read_existing_legacy_mode() {
        let fixture = ModeFixture::new();
        fixture.write("eigen/modes/mode_0000.json", r#"{"source":"legacy"}"#);
        let source = fixture.source();
        for sample in [0, 1] {
            let error = read_selected_eigen_mode(&source, Some(sample), 0).unwrap_err();
            assert_eq!(error.status, StatusCode::NOT_FOUND);
            assert!(error.message.contains(&format!("sample_{sample:04}")));
        }
        assert_eq!(
            read_selected_eigen_mode(&source, None, 0).unwrap()["source"],
            "legacy"
        );
    }

    #[test]
    fn corrupt_explicit_sample_preserves_parse_error_with_legacy_present() {
        let fixture = ModeFixture::new();
        fixture.write("eigen/modes/mode_0000.json", r#"{"source":"legacy"}"#);
        fixture.write("eigen/modes/sample_0001/mode_0000.json", "{broken");
        let source = fixture.source();
        let error = read_selected_eigen_mode(&source, Some(1), 0).unwrap_err();
        assert_eq!(error.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(error.message.contains("invalid JSON in modal artifact"));
        assert!(error.message.contains("sample_0001/mode_0000.json"));
    }

    #[test]
    fn identical_raw_indices_keep_distinct_sample_coordinates() {
        let fixture = ModeFixture::new();
        let source = fixture.source();
        for (sample, k) in [(0, -2.0e6), (1, 2.0e6)] {
            let mode = json!({"sample_index":sample, "raw_mode_index":0, "ky_rad_per_m":k});
            fixture.write(
                &format!("eigen/modes/sample_{sample:04}/mode_0000.json"),
                &mode.to_string(),
            );
            assert_eq!(
                read_selected_eigen_mode(&source, Some(sample), 0).unwrap(),
                mode
            );
        }
        assert_eq!(
            read_selected_eigen_mode(&source, None, 0)
                .unwrap_err()
                .status,
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn selected_mode_is_read_only_from_supplied_artifact_root() {
        let run_a = ModeFixture::new();
        let run_b = ModeFixture::new();
        let relative = "eigen/modes/sample_0001/mode_0000.json";
        run_a.write(relative, r#"{"run_id":"A"}"#);
        run_b.write(relative, r#"{"run_id":"B"}"#);
        assert_eq!(
            read_selected_eigen_mode(&run_a.source(), Some(1), 0).unwrap()["run_id"],
            "A"
        );
        assert_eq!(
            read_selected_eigen_mode(&run_b.source(), Some(1), 0).unwrap()["run_id"],
            "B"
        );
    }

    #[test]
    fn legacy_mode_endpoint_synthesizes_compatible_json_when_legacy_file_omitted() {
        let vectors = [
            [[3.0, 4.0], [0.0, 0.0], [0.0, 0.0]],
            [[0.0, 0.0], [0.0, 0.0], [0.0, 0.0]],
            [[-1.0, 2.0], [1.0, 2.0], [0.0, 0.0]],
        ];
        let zarr_bytes = encode_complex_vectors_f64_le(&vectors);
        let zarr_sha = format!("sha256:{}", hex_sha256(&zarr_bytes));
        let zarr_rel = "eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex/0.0.0";
        let mode_rel = "eigen/modes/sample_0000/mode_0000.json";
        let sample0_mode = json!({
            "schema_version": "2",
            "sample_index": 0,
            "raw_mode_index": 0,
            "frequency_hz": 9.85e9,
            "frequency_real_hz": 9.85e9,
            "frequency_imag_hz": 0.0,
            "angular_frequency_rad_per_s": 6.188937527e10,
            "phasor_convention": "exp_i_omega_t",
            "mode_field_sample_count": 3,
            "storage_format": "zarr",
            "zarr_chunk_path": zarr_rel,
            "zarr_dtype": "<f8",
            "zarr_shape": [3, 3, 2],
            "payload_sha256": zarr_sha,
        });
        let sample0_bytes = serde_json::to_vec(&sample0_mode).unwrap();

        let assert_synthesized = |value: &serde_json::Value| {
            assert_eq!(value["index"], 0);
            assert_eq!(value["frequency_hz"], 9.85e9);
            assert_eq!(
                value["real"],
                json!([[3.0, 0.0, 0.0], [0.0, 0.0, 0.0], [-1.0, 1.0, 0.0]])
            );
            assert_eq!(
                value["imag"],
                json!([[4.0, 0.0, 0.0], [0.0, 0.0, 0.0], [2.0, 2.0, 0.0]])
            );
            let amps = value["amplitude"].as_array().unwrap();
            assert!((amps[0].as_f64().unwrap() - 5.0).abs() < 1e-12);
            assert!((amps[1].as_f64().unwrap() - 0.0).abs() < 1e-12);
            let expected_amp2 = (1.0_f64 + 4.0 + 1.0 + 4.0).sqrt();
            assert!((amps[2].as_f64().unwrap() - expected_amp2).abs() < 1e-12);
            assert!((value["max_amplitude"].as_f64().unwrap() - 5.0).abs() < 1e-12);

            // Legacy tangent-frame `phase` must NOT be silently overwritten with Cartesian sum;
            // instead, synthesized compatibility payloads emit explicit versioned fallback fields.
            assert!(
                value.get("phase").is_none(),
                "synthesized payload must not overload tangent-frame `phase` key"
            );
            assert_eq!(value["synthesized_from_zarr"], json!(true));
            assert_eq!(value["legacy_tangent_phase_available"], json!(false));
            assert_eq!(
                value["phase_representation"],
                json!("cartesian_sum_fallback.v1")
            );
            let phases = value["phase_cartesian_fallback_rad"].as_array().unwrap();
            assert!((phases[0].as_f64().unwrap() - 4.0_f64.atan2(3.0)).abs() < 1e-12);
            assert_eq!(phases[1].as_f64().unwrap(), 0.0);
            // Node 2 real sum = -1+1 = 0, imag sum = 4 => atan2(4, 0) = pi/2
            assert!((phases[2].as_f64().unwrap() - 4.0_f64.atan2(0.0)).abs() < 1e-12);
        };

        // 1. LocalDirectory without eigen/modes/mode_0000.json
        let fixture = ModeFixture::new();
        fixture.write_bytes(mode_rel, &sample0_bytes);
        fixture.write_bytes(zarr_rel, &zarr_bytes);
        let local_value = read_selected_eigen_mode(&fixture.source(), None, 0)
            .expect("local directory source should synthesize legacy mode JSON");
        assert_synthesized(&local_value);

        // 2. CasManifest without eigen/modes/mode_0000.json
        let cas_dir = ModeFixture::new();
        let store = Arc::new(SessionStore::open(cas_dir.0.join("session-store")).unwrap());
        let mut members = BTreeMap::new();
        for (rel, bytes) in [(mode_rel, &sample0_bytes), (zarr_rel, &zarr_bytes)] {
            let obj_ref = store.cas().put(bytes).unwrap();
            members.insert(
                rel.to_string(),
                ModalEigenManifestMember {
                    object_ref: obj_ref,
                    byte_length: bytes.len() as u64,
                },
            );
        }
        let cas_source = ModalArtifactSource::CasManifest {
            store,
            manifest: Arc::new(ModalEigenManifestV2 {
                schema_version: MODAL_EIGEN_MANIFEST_SCHEMA_V2.into(),
                generation_id: format!("sha256:{}", "a".repeat(64)),
                commit: json!({"generation_id": format!("sha256:{}", "a".repeat(64))}),
                owner: ModalEigenManifestOwner {
                    session_id: "sess".into(),
                    run_id: "run".into(),
                    step_id: "eigen".into(),
                    stage_kind: "eigenmodes".into(),
                    task_id: "task".into(),
                    attempt_id: "att".into(),
                    ownership_epoch: 1,
                    runtime_id: "rt".into(),
                },
                logical_bytes: (sample0_bytes.len() + zarr_bytes.len()) as u64,
                unique_cas_bytes: (sample0_bytes.len() + zarr_bytes.len()) as u64,
                member_count: members.len(),
                members,
                recovery: None,
            }),
            local_fast_root: None,
            is_recovered: false,
        };
        let cas_value = read_selected_eigen_mode(&cas_source, None, 0)
            .expect("CAS manifest source should synthesize legacy mode JSON");
        assert_synthesized(&cas_value);
    }

    #[test]
    fn legacy_mode_endpoint_rejects_corrupt_existing_legacy_file_without_fallback() {
        let vectors = [[[1.0, 0.0], [0.0, 0.0], [0.0, 0.0]]];
        let zarr_bytes = encode_complex_vectors_f64_le(&vectors);
        let zarr_rel = "eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex/0.0.0";

        let fixture = ModeFixture::new();
        fixture.write(
            "eigen/modes/sample_0000/mode_0000.json",
            &json!({
                "raw_mode_index": 0,
                "frequency_hz": 5.0e9,
                "mode_field_sample_count": 1,
                "zarr_chunk_path": zarr_rel,
                "zarr_dtype": "<f8",
                "zarr_shape": [1, 3, 2],
            })
            .to_string(),
        );
        fixture.write_bytes(zarr_rel, &zarr_bytes);
        fixture.write("eigen/modes/mode_0000.json", "{corrupt");

        let err = read_selected_eigen_mode(&fixture.source(), None, 0).unwrap_err();
        assert_eq!(err.status, StatusCode::INTERNAL_SERVER_ERROR);

        fixture.write_bytes("eigen/modes/mode_0000.json", &[0xff, 0xfe]);
        let utf8_err = read_selected_eigen_mode(&fixture.source(), None, 0).unwrap_err();
        assert_eq!(utf8_err.status, StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[test]
    fn legacy_mode_endpoint_rejects_invalid_or_tampered_zarr_chunk() {
        let zarr_rel = "eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex/0.0.0";
        let valid_bytes = encode_complex_vectors_f64_le(&[[[1.0, 0.0], [0.0, 0.0], [0.0, 0.0]]]);

        // SHA-256 mismatch
        let bad_sha = ModeFixture::new();
        bad_sha.write(
            "eigen/modes/sample_0000/mode_0000.json",
            &json!({
                "raw_mode_index": 0,
                "frequency_hz": 5.0e9,
                "mode_field_sample_count": 1,
                "zarr_chunk_path": zarr_rel,
                "zarr_dtype": "<f8",
                "zarr_shape": [1, 3, 2],
                "payload_sha256": format!("sha256:{}", "0".repeat(64)),
            })
            .to_string(),
        );
        bad_sha.write_bytes(zarr_rel, &valid_bytes);
        assert_eq!(
            read_selected_eigen_mode(&bad_sha.source(), None, 0)
                .unwrap_err()
                .status,
            StatusCode::INTERNAL_SERVER_ERROR
        );

        // Non-finite scalar in Zarr chunk
        let non_finite = ModeFixture::new();
        non_finite.write(
            "eigen/modes/sample_0000/mode_0000.json",
            &json!({
                "raw_mode_index": 0,
                "frequency_hz": 5.0e9,
                "mode_field_sample_count": 1,
                "zarr_chunk_path": zarr_rel,
                "zarr_dtype": "<f8",
                "zarr_shape": [1, 3, 2],
            })
            .to_string(),
        );
        non_finite.write_bytes(
            zarr_rel,
            &encode_complex_vectors_f64_le(&[[[f64::NAN, 0.0], [0.0, 0.0], [0.0, 0.0]]]),
        );
        assert_eq!(
            read_selected_eigen_mode(&non_finite.source(), None, 0)
                .unwrap_err()
                .status,
            StatusCode::INTERNAL_SERVER_ERROR
        );

        // Unsupported zarr_compressor
        let bad_comp = ModeFixture::new();
        bad_comp.write(
            "eigen/modes/sample_0000/mode_0000.json",
            &json!({
                "raw_mode_index": 0,
                "frequency_hz": 5.0e9,
                "mode_field_sample_count": 1,
                "zarr_chunk_path": zarr_rel,
                "zarr_dtype": "<f8",
                "zarr_compressor": "blosc",
                "zarr_shape": [1, 3, 2],
            })
            .to_string(),
        );
        bad_comp.write_bytes(zarr_rel, &valid_bytes);
        assert_eq!(
            read_selected_eigen_mode(&bad_comp.source(), None, 0)
                .unwrap_err()
                .status,
            StatusCode::INTERNAL_SERVER_ERROR
        );

        // Non-<f8 or explicit null zarr_dtype rejected
        for dtype_val in [json!("<f4"), json!(null)] {
            let bad_dtype = ModeFixture::new();
            bad_dtype.write(
                "eigen/modes/sample_0000/mode_0000.json",
                &json!({
                    "raw_mode_index": 0,
                    "frequency_hz": 5.0e9,
                    "mode_field_sample_count": 1,
                    "zarr_chunk_path": zarr_rel,
                    "zarr_dtype": dtype_val,
                    "zarr_shape": [1, 3, 2],
                })
                .to_string(),
            );
            bad_dtype.write_bytes(zarr_rel, &valid_bytes);
            assert_eq!(
                read_selected_eigen_mode(&bad_dtype.source(), None, 0)
                    .unwrap_err()
                    .status,
                StatusCode::INTERNAL_SERVER_ERROR
            );
        }

        // Declared expected length mismatch caught by read_field_payload(..., Some(expected_bytes))
        let bad_len = ModeFixture::new();
        bad_len.write(
            "eigen/modes/sample_0000/mode_0000.json",
            &json!({
                "raw_mode_index": 0,
                "frequency_hz": 5.0e9,
                "mode_field_sample_count": 2,
                "zarr_chunk_path": zarr_rel,
                "zarr_dtype": "<f8",
                "zarr_shape": [2, 3, 2],
            })
            .to_string(),
        );
        bad_len.write_bytes(zarr_rel, &valid_bytes);
        assert_eq!(
            read_selected_eigen_mode(&bad_len.source(), None, 0)
                .unwrap_err()
                .status,
            StatusCode::CONFLICT
        );
    }
}
