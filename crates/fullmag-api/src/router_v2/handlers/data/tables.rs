//! Session table resources for live scalar charting.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderValue};
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;

use crate::error::ApiError;
use crate::schemas::tables::{
    TableColumnMeta, TableDecimationMeta, TableListResource, TableResource,
    TableRowsBinaryDescriptor, TableRowsResource,
};
use crate::schemas::scalars::ScalarSeriesIdentity;
use crate::types::{AppState, ScalarRow, SessionStateResponse};

const DEFAULT_TABLE_LIMIT: u64 = 5_000;
const MAX_TABLE_LIMIT: u64 = 50_000;
const MAX_TARGET_POINTS: u64 = 10_000;
const TABLE_ROWS_BINARY_MAGIC: &[u8; 4] = b"FMTB";
const TABLE_ROWS_BINARY_VERSION: u16 = 1;
// Preserve indices 0..=6 ("step", "t", "mx", "my", "mz", "e_total",
// "max_torque_Apm") for backward compatibility with existing callers/tests,
// and append energy breakdown + convergence/step columns for unified live charts.
const DEFAULT_TABLE_COLUMNS: &[&str] = &[
    "step",
    "t",
    "mx",
    "my",
    "mz",
    "e_total",
    "max_torque_Apm",
    "e_ex",
    "e_demag",
    "e_ext",
    "e_ani",
    "e_dmi",
    "e_rotated_dmi",
    "max_torque_T",
    "max_dm_dt",
    "dt",
];

#[derive(Debug, Deserialize, Default)]
pub struct TableRowsQuery {
    #[serde(default)]
    pub columns: Option<String>,
    #[serde(default)]
    pub cursor: Option<u64>,
    #[serde(default)]
    pub from_row: Option<u64>,
    #[serde(default)]
    pub to_row: Option<u64>,
    #[serde(default)]
    pub from_t: Option<f64>,
    #[serde(default)]
    pub to_t: Option<f64>,
    #[serde(default)]
    pub limit: Option<u64>,
    #[serde(default)]
    pub target_points: Option<u64>,
    #[serde(default)]
    pub decimation: Option<String>,
    #[serde(default)]
    pub include_tail: Option<bool>,
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/tables",
    responses((status = 200, description = "Available table resources", body = TableListResource)),
    tag = "data"
)]
pub async fn list_tables(
    State(state): State<Arc<AppState>>,
) -> Result<Json<TableListResource>, ApiError> {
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
    let all_rows = &snapshot.scalar_rows[..];
    Ok(Json(TableListResource {
        revision: all_rows.len() as u64,
        tables: vec![default_table_resource(Some(snapshot))],
    }))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/tables/{table_id}",
    params(("table_id" = String, Path, description = "Table resource id")),
    responses(
        (status = 200, description = "Table resource metadata", body = TableResource),
        (status = 404, description = "Unknown table id"),
    ),
    tag = "data"
)]
pub async fn get_table(
    State(state): State<Arc<AppState>>,
    Path(table_id): Path<String>,
) -> Result<Json<TableResource>, ApiError> {
    ensure_default_table(&table_id)?;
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
    Ok(Json(default_table_resource(Some(snapshot))))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/tables/{table_id}/columns",
    params(("table_id" = String, Path, description = "Table resource id")),
    responses(
        (status = 200, description = "Table column metadata", body = [TableColumnMeta]),
        (status = 404, description = "Unknown table id"),
    ),
    tag = "data"
)]
pub async fn get_table_columns(
    State(state): State<Arc<AppState>>,
    Path(table_id): Path<String>,
) -> Result<Json<Vec<TableColumnMeta>>, ApiError> {
    ensure_default_table(&table_id)?;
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
    Ok(Json(default_table_columns(Some(snapshot))))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/tables/{table_id}/rows",
    params(
        ("table_id" = String, Path, description = "Table resource id"),
        ("cursor" = Option<u64>, Query, description = "Only rows after this cursor"),
        ("from_row" = Option<u64>, Query, description = "Inclusive one-based row cursor lower bound"),
        ("to_row" = Option<u64>, Query, description = "Inclusive one-based row cursor upper bound"),
        ("from_t" = Option<f64>, Query, description = "Inclusive simulation-time lower bound in seconds"),
        ("to_t" = Option<f64>, Query, description = "Inclusive simulation-time upper bound in seconds"),
        ("limit" = Option<u64>, Query, description = "Max rows to return"),
        ("target_points" = Option<u64>, Query, description = "Display point budget for server-side decimation"),
        ("decimation" = Option<String>, Query, description = "Server-side decimation mode"),
        ("include_tail" = Option<bool>, Query, description = "Preserve the latest row in decimated windows"),
        ("columns" = Option<String>, Query, description = "Comma-separated table columns to return"),
    ),
    responses(
        (status = 200, description = "Table row window", body = TableRowsResource),
        (status = 404, description = "Unknown table id"),
    ),
    tag = "data"
)]
pub async fn get_table_rows(
    State(state): State<Arc<AppState>>,
    Path(table_id): Path<String>,
    Query(query): Query<TableRowsQuery>,
) -> Result<Json<TableRowsResource>, ApiError> {
    ensure_default_table(&table_id)?;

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
    let (all_rows, series) = current_table_rows(snapshot, request_context.run_id.as_deref())?;
    let mut window =
        build_table_rows_resource(table_id, all_rows, &query, table_columns(Some(snapshot)))?;
    window.series = series;

    Ok(Json(window))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/tables/{table_id}/rows.bin",
    params(
        ("table_id" = String, Path, description = "Table resource id"),
        ("cursor" = Option<u64>, Query, description = "Only rows after this cursor"),
        ("from_row" = Option<u64>, Query, description = "Inclusive one-based row cursor lower bound"),
        ("to_row" = Option<u64>, Query, description = "Inclusive one-based row cursor upper bound"),
        ("from_t" = Option<f64>, Query, description = "Inclusive simulation-time lower bound in seconds"),
        ("to_t" = Option<f64>, Query, description = "Inclusive simulation-time upper bound in seconds"),
        ("limit" = Option<u64>, Query, description = "Max rows to return"),
        ("target_points" = Option<u64>, Query, description = "Display point budget for server-side decimation"),
        ("decimation" = Option<String>, Query, description = "Server-side decimation mode"),
        ("include_tail" = Option<bool>, Query, description = "Preserve the latest row in decimated windows"),
        ("columns" = Option<String>, Query, description = "Comma-separated table columns to return"),
    ),
    responses(
        (status = 200, description = "Binary table row window", content_type = "application/vnd.fullmag.table-rows.v1+octet-stream", body = TableRowsBinaryDescriptor, headers(("x-fullmag-table-series" = String, description = "none, or v1 followed by base64url JSON for the exact accepted scalar series owning this payload"))),
        (status = 404, description = "Unknown table id"),
    ),
    tag = "data"
)]
pub async fn get_table_rows_binary(
    State(state): State<Arc<AppState>>,
    Path(table_id): Path<String>,
    Query(query): Query<TableRowsQuery>,
) -> Result<impl IntoResponse, ApiError> {
    ensure_default_table(&table_id)?;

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
    let (all_rows, series) = current_table_rows(snapshot, request_context.run_id.as_deref())?;
    let mut window =
        build_table_rows_window(table_id, all_rows, &query, table_columns(Some(snapshot)), true)?;
    window.series = series;
    let payload = encode_table_rows_binary(&window);
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/vnd.fullmag.table-rows.v1+octet-stream"),
    );
    headers.insert(
        "x-fullmag-table-rows-format",
        HeaderValue::from_static("FMTB.v1.row-major-f64le"),
    );
    headers.insert(
        "x-fullmag-table-series",
        scalar_series_header(window.series.as_ref())?,
    );
    Ok((headers, payload))
}

fn current_table_rows<'a>(
    snapshot: &'a SessionStateResponse,
    current_run_id: Option<&str>,
) -> Result<(&'a [ScalarRow], Option<ScalarSeriesIdentity>), ApiError> {
    let rows = &snapshot.scalar_rows[..];
    let Some(series) = snapshot.latest_scalar_source.as_ref().and_then(|source| source.series.as_ref()) else {
        return Ok((rows, None));
    };
    if current_run_id != Some(series.identity.run_id.as_str()) {
        return Ok((&[], None));
    }
    if series.row_revisions.len() != rows.len() {
        return Err(ApiError::conflict("scalar table row ownership does not match its source revisions"));
    }
    Ok((rows, Some(series.identity.clone())))
}

fn scalar_series_header(series: Option<&ScalarSeriesIdentity>) -> Result<HeaderValue, ApiError> {
    let value = match series {
        Some(series) => {
            let json = serde_json::to_vec(series)
                .map_err(|error| ApiError::internal(format!("serialize scalar series identity: {error}")))?;
            format!("v1.{}", URL_SAFE_NO_PAD.encode(json))
        }
        None => "none".to_string(),
    };
    HeaderValue::from_str(&value)
        .map_err(|error| ApiError::internal(format!("encode scalar series response header: {error}")))
}

fn ensure_default_table(table_id: &str) -> Result<(), ApiError> {
    if table_id == "default" {
        return Ok(());
    }
    Err(ApiError::not_found(format!("table '{table_id}' not found")))
}

fn default_table_resource(snapshot: Option<&crate::types::SessionStateResponse>) -> TableResource {
    let all_rows = snapshot.map(|state| &state.scalar_rows[..]).unwrap_or(&[]);
    TableResource {
        table_id: "default".to_string(),
        revision: all_rows.len() as u64,
        schema_revision: 1,
        total_rows: all_rows.len() as u64,
        columns: default_table_columns(snapshot),
        rows_href: "/v2/sessions/current/data/tables/default/rows".to_string(),
        columns_href: "/v2/sessions/current/data/tables/default/columns".to_string(),
        binary_rows_href: "/v2/sessions/current/data/tables/default/rows.bin".to_string(),
    }
}

fn default_table_columns(
    snapshot: Option<&crate::types::SessionStateResponse>,
) -> Vec<TableColumnMeta> {
    table_columns(snapshot)
        .into_iter()
        .filter_map(|column| table_column_meta(&column))
        .collect()
}

const DIRECT_SPIN_COLUMNS: &[&str] = &[
    "max_torque_stt",
    "max_torque_sot",
    "prescribed_sot_current_density",
];

pub(crate) fn observed_direct_spin_columns(rows: &[ScalarRow]) -> Vec<&'static str> {
    DIRECT_SPIN_COLUMNS.iter().copied().filter(|column| {
        rows.iter().rev().any(|row| {
            row.is_physical_observation() && table_column_value(row, column).is_some()
        })
    }).collect()
}

fn table_columns(snapshot: Option<&crate::types::SessionStateResponse>) -> Vec<String> {
    let configured = snapshot
        .and_then(|state| state.metadata.as_ref())
        .and_then(|metadata| metadata.get("table_autosave"))
        .and_then(|autosave| autosave.get("quantities"))
        .and_then(serde_json::Value::as_array)
        .map(|quantities| {
            quantities
                .iter()
                .filter_map(serde_json::Value::as_str)
                .filter(|quantity| table_column_meta(quantity).is_some())
                .fold(Vec::new(), |mut columns, quantity| {
                    if !columns.iter().any(|column| column == quantity) {
                        columns.push(quantity.to_string());
                    }
                    columns
                })
        })
        .filter(|columns| !columns.is_empty());

    let mut columns = configured
        .unwrap_or_else(|| resolve_table_columns(None, &[]).expect("legacy defaults are valid"));
    if let Some(expressions) = snapshot
        .and_then(|state| state.metadata.as_ref())
        .and_then(|metadata| metadata.get("table_autosave"))
        .and_then(|autosave| autosave.get("expressions"))
        .and_then(serde_json::Value::as_array)
    {
        for expression in expressions.iter().filter_map(serde_json::Value::as_str) {
            for column in table_expression_column_ids(expression) {
                if !columns.iter().any(|existing| existing == &column) {
                    columns.push(column);
                }
            }
        }
    }
    if let Some(snapshot) = snapshot {
        for column in observed_direct_spin_columns(&snapshot.scalar_rows) {
            if !columns.iter().any(|existing| existing == column) {
                columns.push(column.to_owned());
            }
        }
    }
    columns
}

fn build_table_rows_resource(
    table_id: String,
    all_rows: &[ScalarRow],
    query: &TableRowsQuery,
    available_columns: Vec<String>,
) -> Result<TableRowsResource, ApiError> {
    build_table_rows_window(table_id, all_rows, query, available_columns, false)
}

fn build_table_rows_window(
    table_id: String,
    all_rows: &[ScalarRow],
    query: &TableRowsQuery,
    available_columns: Vec<String>,
    binary: bool,
) -> Result<TableRowsResource, ApiError> {
    let mut column_ids = resolve_table_columns(query.columns.as_deref(), &available_columns)?;
    if !binary && query.columns.is_none() {
        // Keep the existing default JSON query dense. The caller can opt in
        // to the sampled spin columns explicitly.
        column_ids.retain(|column| !DIRECT_SPIN_COLUMNS.contains(&column.as_str()));
    }
    let total_rows = all_rows.len() as u64;
    let required = column_ids.iter().filter(|column| {
        !binary && DIRECT_SPIN_COLUMNS.contains(&column.as_str())
    }).map(String::as_str).collect::<Vec<_>>();
    let selection = select_table_rows_with_required_columns(all_rows, query, &required);
    let decimation_mode = query.decimation.as_deref().unwrap_or("none");
    let decimated_indices = decimated_row_indices(
        &selection.indices,
        all_rows,
        &column_ids,
        query.target_points,
        decimation_mode,
        query.include_tail.unwrap_or(true),
    );
    let rows_source_count = selection.indices.len() as u64;
    let decimation = decimation_meta(
        rows_source_count,
        decimated_indices.len() as u64,
        query.target_points,
        decimation_mode,
    );

    let columns: Vec<TableColumnMeta> = column_ids
        .iter()
        .filter_map(|column| table_column_meta(column))
        .collect();
    let rows: Vec<Vec<f64>> = decimated_indices
        .iter()
        .map(|index| {
            let row = &all_rows[*index];
            column_ids
                .iter()
                .map(|column| table_column_value(row, column).unwrap_or_else(|| {
                    if DIRECT_SPIN_COLUMNS.contains(&column.as_str()) { f64::NAN } else { 0.0 }
                }))
                .collect()
        })
        .collect();

    let returned_rows = rows.len() as u64;
    let cursor_start = decimated_indices
        .first()
        .map(|index| *index as u64 + 1)
        .unwrap_or(selection.cursor_floor);
    let cursor_end = selection.cursor_end;

    Ok(TableRowsResource {
        table_id,
        revision: total_rows,
        schema_revision: 1,
        cursor_start,
        cursor_end,
        total_rows,
        returned_rows,
        series: None,
        columns,
        rows,
        decimation,
        resync_required: selection.resync_required,
    })
}

fn encode_table_rows_binary(window: &TableRowsResource) -> Vec<u8> {
    let column_count = window.columns.len() as u32;
    let row_count = window.rows.len() as u64;
    let mut payload =
        Vec::with_capacity(4 + 2 + 2 + 8 * 6 + 4 + window.rows.len() * window.columns.len() * 8);
    payload.extend_from_slice(TABLE_ROWS_BINARY_MAGIC);
    payload.extend_from_slice(&TABLE_ROWS_BINARY_VERSION.to_le_bytes());
    let flags = if window.resync_required { 1_u16 } else { 0_u16 };
    payload.extend_from_slice(&flags.to_le_bytes());
    payload.extend_from_slice(&window.revision.to_le_bytes());
    payload.extend_from_slice(&window.schema_revision.to_le_bytes());
    payload.extend_from_slice(&window.cursor_start.to_le_bytes());
    payload.extend_from_slice(&window.cursor_end.to_le_bytes());
    payload.extend_from_slice(&window.total_rows.to_le_bytes());
    payload.extend_from_slice(&row_count.to_le_bytes());
    payload.extend_from_slice(&column_count.to_le_bytes());
    for row in &window.rows {
        for value in row {
            payload.extend_from_slice(&value.to_le_bytes());
        }
    }
    payload
}

struct TableRowSelection {
    indices: Vec<usize>,
    cursor_floor: u64,
    cursor_end: u64,
    resync_required: bool,
}

fn is_unqualified_table_row(row: &ScalarRow) -> bool {
    !row.is_physical_observation()
}

fn table_row_passes_query_filters(
    index: usize,
    row: &ScalarRow,
    query: &TableRowsQuery,
) -> bool {
    let cursor = index as u64 + 1;
    if query.cursor.is_none() {
        if let Some(from_row) = query.from_row {
            if cursor < from_row.max(1) {
                return false;
            }
        }
        if let Some(to_row) = query.to_row {
            if cursor > to_row {
                return false;
            }
        }
    }
    if query.from_t.is_some_and(|from_t| row.time < from_t) {
        return false;
    }
    if query.to_t.is_some_and(|to_t| row.time > to_t) {
        return false;
    }
    true
}

#[cfg(test)]
fn select_table_rows(all_rows: &[ScalarRow], query: &TableRowsQuery) -> TableRowSelection {
    select_table_rows_with_required_columns(all_rows, query, &[])
}

fn select_table_rows_with_required_columns(
    all_rows: &[ScalarRow],
    query: &TableRowsQuery,
    required: &[&str],
) -> TableRowSelection {
    let missing_required_sample = |row: &ScalarRow| {
        required.iter().any(|column| table_column_value(row, column).is_none())
    };
    let total_rows = all_rows.len() as u64;
    let limit = query
        .limit
        .unwrap_or(DEFAULT_TABLE_LIMIT)
        .min(MAX_TABLE_LIMIT)
        .max(1);
    let resync_required = query.cursor.is_some_and(|cursor| cursor > total_rows);
    let mut indices: Vec<usize> = Vec::new();

    if !resync_required {
        for (index, row) in all_rows.iter().enumerate() {
            let cursor = index as u64 + 1;
            if query.cursor.is_some_and(|after_cursor| cursor <= after_cursor) {
                continue;
            }
            if is_unqualified_table_row(row) || missing_required_sample(row) ||
                !table_row_passes_query_filters(index, row, query) {
                continue;
            }
            indices.push(index);
        }
    }

    if indices.len() as u64 > limit {
        if query.cursor.is_some() {
            indices.truncate(limit as usize);
        } else {
            let keep_from = indices.len() - limit as usize;
            indices = indices[keep_from..].to_vec();
        }
    }

    let cursor_floor = query.cursor.unwrap_or_else(|| {
        indices
            .first()
            .map(|index| *index as u64)
            .unwrap_or(total_rows)
    });
    let mut cursor_end = indices
        .last()
        .map(|index| *index as u64 + 1)
        .or(query.cursor)
        .unwrap_or(total_rows);

    if !resync_required {
        let scan_start = indices
            .last()
            .map(|index| index + 1)
            .or_else(|| query.cursor.map(|cursor| cursor as usize))
            .unwrap_or(all_rows.len());
        for (index, row) in all_rows.iter().enumerate().skip(scan_start) {
            let source_cursor = index as u64 + 1;
            if query.cursor.is_none() {
                if query.to_row.is_some_and(|to_row| source_cursor > to_row) ||
                    (!is_unqualified_table_row(row) && !missing_required_sample(row)) ||
                    !table_row_passes_query_filters(index, row, query) {
                    break;
                }
            } else if !is_unqualified_table_row(row) && !missing_required_sample(row) &&
                table_row_passes_query_filters(index, row, query) {
                // Do not advance past the next row this query could return,
                // even if the visible-row limit has already been reached.
                break;
            }
            cursor_end = source_cursor;
        }
    }

    TableRowSelection {
        indices,
        cursor_floor,
        cursor_end,
        resync_required,
    }
}

fn is_decimation_coordinate_column(column: &str) -> bool {
    matches!(
        column,
        "step" | "t" | "time" | "pseudo_time_s" | "active_runtime_s"
    )
}

struct ActiveDecimationColumn<'a> {
    name: &'a str,
    scale: f64,
    scaled_half: bool,
}

fn decimation_candidate_columns(column_ids: &[String]) -> Vec<&str> {
    let y_columns: Vec<&str> = column_ids
        .iter()
        .map(String::as_str)
        .filter(|column| !is_decimation_coordinate_column(column))
        .collect();
    if !y_columns.is_empty() {
        return y_columns;
    }
    let non_step: Vec<&str> = column_ids
        .iter()
        .map(String::as_str)
        .filter(|column| *column != "step")
        .collect();
    if !non_step.is_empty() {
        return non_step;
    }
    if !column_ids.is_empty() {
        return column_ids.iter().map(String::as_str).collect();
    }
    vec!["e_total"]
}

fn active_decimation_columns<'a>(
    indices: &[usize],
    all_rows: &[ScalarRow],
    candidate_columns: &[&'a str],
) -> Vec<ActiveDecimationColumn<'a>> {
    let mut active = Vec::new();
    for &name in candidate_columns {
        let mut min_val = f64::INFINITY;
        let mut max_val = f64::NEG_INFINITY;
        for &row_idx in indices {
            if let Some(value) = table_column_value(&all_rows[row_idx], name) {
                if value.is_finite() {
                    if value < min_val {
                        min_val = value;
                    }
                    if value > max_val {
                        max_val = value;
                    }
                }
            }
        }
        if min_val < max_val {
            let span = max_val - min_val;
            let (scale, scaled_half) = if span.is_finite() && span > 0.0 {
                (span, false)
            } else {
                (max_val * 0.5 - min_val * 0.5, true)
            };
            active.push(ActiveDecimationColumn {
                name,
                scale,
                scaled_half,
            });
        }
    }
    active
}

fn normalized_bucket_span(
    bucket_min: f64,
    bucket_max: f64,
    col: &ActiveDecimationColumn<'_>,
) -> f64 {
    let local = if col.scaled_half {
        bucket_max * 0.5 - bucket_min * 0.5
    } else {
        bucket_max - bucket_min
    };
    if col.scale > 0.0 && local.is_finite() {
        (local / col.scale).clamp(0.0, 1.0)
    } else {
        1.0
    }
}

fn bucket_bounds(bucket_idx: usize, bucket_count: usize, len: usize) -> (usize, usize) {
    let start = ((bucket_idx as u128) * (len as u128) / (bucket_count as u128)) as usize;
    let end = (((bucket_idx + 1) as u128) * (len as u128) / (bucket_count as u128)) as usize;
    (start, end)
}

fn bucket_column_extrema(
    bucket: &[usize],
    all_rows: &[ScalarRow],
    column: &str,
) -> Option<(usize, f64, usize, f64)> {
    let mut min_entry: Option<(usize, f64)> = None;
    let mut max_entry: Option<(usize, f64)> = None;
    for &row_idx in bucket {
        let Some(value) = table_column_value(&all_rows[row_idx], column) else {
            continue;
        };
        if !value.is_finite() {
            continue;
        }
        if min_entry.is_none_or(|(_, current)| value < current) {
            min_entry = Some((row_idx, value));
        }
        if max_entry.is_none_or(|(_, current)| value > current) {
            max_entry = Some((row_idx, value));
        }
    }
    match (min_entry, max_entry) {
        (Some((min_idx, min_val)), Some((max_idx, max_val))) => {
            Some((min_idx, min_val, max_idx, max_val))
        }
        _ => None,
    }
}

fn collect_union_bucket_extrema(
    interior: &[usize],
    all_rows: &[ScalarRow],
    active_columns: &[ActiveDecimationColumn<'_>],
    bucket_count: usize,
) -> BTreeSet<usize> {
    let mut selected = BTreeSet::new();
    for bucket_idx in 0..bucket_count {
        let (start, end) = bucket_bounds(bucket_idx, bucket_count, interior.len());
        let bucket = &interior[start..end];
        if bucket.is_empty() {
            continue;
        }
        let mut added_any = false;
        for col in active_columns {
            if let Some((min_idx, min_val, max_idx, max_val)) =
                bucket_column_extrema(bucket, all_rows, col.name)
            {
                if min_val < max_val {
                    selected.insert(min_idx);
                    selected.insert(max_idx);
                    added_any = true;
                }
            }
        }
        if !added_any {
            selected.insert(bucket[0]);
        }
    }
    selected
}

fn decimated_row_indices(
    indices: &[usize],
    all_rows: &[ScalarRow],
    column_ids: &[String],
    target_points: Option<u64>,
    mode: &str,
    include_tail: bool,
) -> Vec<usize> {
    let Some(target_points) = target_points else {
        return indices.to_vec();
    };
    let target_points = target_points.min(MAX_TARGET_POINTS).max(2) as usize;
    if indices.len() <= target_points || mode == "none" {
        return indices.to_vec();
    }

    let mut keep = BTreeSet::new();
    if let Some(first) = indices.first() {
        keep.insert(*first);
    }
    if let Some(last) = indices.last() {
        keep.insert(*last);
    }
    if include_tail {
        if let Some(last) = indices.last() {
            keep.insert(*last);
        }
    }

    let interior_budget = target_points.saturating_sub(keep.len());
    let interior = if indices.len() > 2 {
        &indices[1..indices.len() - 1]
    } else {
        &[]
    };
    if interior_budget == 0 || interior.is_empty() {
        return keep.into_iter().take(target_points).collect();
    }

    let candidate_columns = decimation_candidate_columns(column_ids);
    let active_columns = active_decimation_columns(indices, all_rows, &candidate_columns);
    if active_columns.is_empty() {
        // Every requested column is constant or non-finite in this window;
        // sample uniformly across the interior to preserve timeline coverage.
        let sample_count = interior_budget.min(interior.len());
        for slot in 0..sample_count {
            let pos = (((slot as u128) * (interior.len() as u128)
                + (interior.len() as u128) / 2)
                / (sample_count as u128)) as usize;
            keep.insert(interior[pos.min(interior.len() - 1)]);
        }
        return keep.into_iter().take(target_points).collect();
    }

    let active_count = active_columns.len();
    let max_extrema_per_bucket = active_count.saturating_mul(2);
    if interior_budget >= max_extrema_per_bucket {
        let b_min = (interior_budget / max_extrema_per_bucket)
            .max(1)
            .min(interior.len());
        let b_max = (interior_budget / 2).max(1).min(interior.len());
        let mut best =
            collect_union_bucket_extrema(interior, all_rows, &active_columns, b_min);
        // When columns share extrema (e.g. max_torque_Apm/max_torque_T or
        // locally flat energy terms), refine bucket count to use the budget
        // without starving later buckets.
        if active_count > 1 && b_min < b_max && best.len() < (interior_budget * 3) / 4 {
            let density = (best.len() as f64 / b_min as f64).max(1.0);
            let b_est = ((interior_budget as f64 / density).floor() as usize)
                .clamp(b_min + 1, b_max);
            let candidate =
                collect_union_bucket_extrema(interior, all_rows, &active_columns, b_est);
            if candidate.len() <= interior_budget {
                best = candidate;
            } else if b_est > b_min + 1 {
                let b_retry = ((b_est * interior_budget) / candidate.len())
                    .clamp(b_min + 1, b_est - 1);
                let retry =
                    collect_union_bucket_extrema(interior, all_rows, &active_columns, b_retry);
                if retry.len() <= interior_budget && retry.len() > best.len() {
                    best = retry;
                }
            }
        }
        keep.extend(best);
    } else {
        // Tight budget (interior_budget < 2 * active_columns): allocate slots
        // evenly across buckets and prioritize extrema with the strongest
        // normalized excursion across requested Y columns.
        let bucket_count = (interior_budget / 2).max(1).min(interior.len());
        let base_slots = interior_budget / bucket_count;
        let extra_slots = interior_budget % bucket_count;
        for bucket_idx in 0..bucket_count {
            let (start, end) = bucket_bounds(bucket_idx, bucket_count, interior.len());
            let bucket = &interior[start..end];
            if bucket.is_empty() {
                continue;
            }
            let slot_budget = base_slots + usize::from(bucket_idx < extra_slots);
            if slot_budget == 0 {
                continue;
            }
            let mut candidates: BTreeMap<usize, (f64, usize)> = BTreeMap::new();
            for (col_order, col) in active_columns.iter().enumerate() {
                if let Some((min_idx, min_val, max_idx, max_val)) =
                    bucket_column_extrema(bucket, all_rows, col.name)
                {
                    if min_val < max_val {
                        let weight = normalized_bucket_span(min_val, max_val, col);
                        for idx in [min_idx, max_idx] {
                            candidates
                                .entry(idx)
                                .and_modify(|(score, order)| {
                                    *score += weight;
                                    if col_order < *order {
                                        *order = col_order;
                                    }
                                })
                                .or_insert((weight, col_order));
                        }
                    }
                }
            }
            if candidates.is_empty() {
                keep.insert(bucket[0]);
                continue;
            }
            let mut ranked: Vec<(usize, f64, usize)> = candidates
                .into_iter()
                .map(|(idx, (score, order))| (idx, score, order))
                .collect();
            ranked.sort_by(|left, right| {
                right
                    .1
                    .total_cmp(&left.1)
                    .then_with(|| left.2.cmp(&right.2))
                    .then_with(|| left.0.cmp(&right.0))
            });
            for (idx, _, _) in ranked.into_iter().take(slot_budget) {
                keep.insert(idx);
            }
        }
    }

    keep.into_iter().take(target_points).collect()
}

fn decimation_meta(
    source_rows: u64,
    returned_points: u64,
    target_points: Option<u64>,
    mode: &str,
) -> Option<TableDecimationMeta> {
    let target_points = target_points?;
    if source_rows <= returned_points || mode == "none" {
        return None;
    }
    Some(TableDecimationMeta {
        mode: mode.to_string(),
        source_rows,
        target_points,
        returned_points,
        endpoints_preserved: true,
        extrema_preserved: true,
    })
}

fn resolve_table_columns(
    columns: Option<&str>,
    available_columns: &[String],
) -> Result<Vec<String>, ApiError> {
    if let Some(columns) = columns {
        let mut resolved = available_columns
            .iter()
            .any(|column| column == "step")
            .then(|| "step".to_string())
            .into_iter()
            .collect::<Vec<_>>();
        for column in columns
            .split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let requested_quantity = table_column_meta(column)
                .map(|metadata| metadata.quantity_id)
                .unwrap_or_default();
            if !available_columns.iter().any(|available| {
                available == column
                    || table_column_meta(available)
                        .is_some_and(|metadata| metadata.quantity_id == requested_quantity)
            }) {
                return Err(ApiError::bad_request(format!(
                    "table column '{column}' is not available in this table"
                )));
            }
            if !resolved.iter().any(|value| value == column) {
                resolved.push(column.to_owned());
            }
        }
        if resolved.is_empty() {
            return Err(ApiError::bad_request("table columns must not be empty"));
        }
        Ok(resolved)
    } else {
        let defaults = if available_columns.is_empty() {
            DEFAULT_TABLE_COLUMNS
                .iter()
                .map(|column| (*column).to_string())
                .collect()
        } else {
            available_columns.to_vec()
        };
        Ok(defaults)
    }
}

pub(crate) fn table_column_meta(column: &str) -> Option<TableColumnMeta> {
    if let Some((object_id, component, expression_id)) = parse_table_expression_column(column) {
        return Some(TableColumnMeta {
            column_id: column.to_string(),
            quantity_id: "m".to_string(),
            label: format!("{object_id} m{component}"),
            unit: "1".to_string(),
            dimension: "normalized_magnetization".to_string(),
            component: Some(component.to_string()),
            reduction: Some("average".to_string()),
            value_type: "float".to_string(),
            scope: "object".to_string(),
            object_id: Some(object_id.to_string()),
            expression_id: Some(expression_id),
            weighting: Some("Ms_times_measure".to_string()),
        });
    }
    let (quantity_id, label, unit, dimension, component, reduction, value_type) = match column {
        "step" => ("step", "step", "1", "count", None, None, "integer"),
        "t" | "time" => ("t", "t", "s", "time", None, None, "float"),
        "dt" | "solver_dt" => ("dt", "dt", "s", "time", None, None, "float"),
        "pseudo_time_s" => (
            "pseudo_time_s",
            "pseudo time",
            "s",
            "time",
            None,
            None,
            "float",
        ),
        "active_runtime_s" => (
            "active_runtime_s",
            "active runtime",
            "s",
            "time",
            None,
            None,
            "float",
        ),
        "mx" => (
            "mx",
            "mx",
            "1",
            "normalized_magnetization",
            Some("x"),
            Some("average"),
            "float",
        ),
        "my" => (
            "my",
            "my",
            "1",
            "normalized_magnetization",
            Some("y"),
            Some("average"),
            "float",
        ),
        "mz" => (
            "mz",
            "mz",
            "1",
            "normalized_magnetization",
            Some("z"),
            Some("average"),
            "float",
        ),
        "e_ex" => ("e_ex", "E ex", "J", "energy", None, Some("sum"), "float"),
        "e_demag" => (
            "e_demag",
            "E demag",
            "J",
            "energy",
            None,
            Some("sum"),
            "float",
        ),
        "e_ext" => ("e_ext", "E ext", "J", "energy", None, Some("sum"), "float"),
        "e_ani" => ("e_ani", "E ani", "J", "energy", None, Some("sum"), "float"),
        "e_dmi" => ("e_dmi", "E dmi", "J", "energy", None, Some("sum"), "float"),
        "e_rotated_dmi" => (
            "e_rotated_dmi",
            "E rotated DMI",
            "J",
            "energy",
            None,
            Some("sum"),
            "float",
        ),
        "e_total" => (
            "e_total",
            "E total",
            "J",
            "energy",
            None,
            Some("sum"),
            "float",
        ),
        "max_dm_dt" => (
            "max_dm_dt",
            "max dm/dt",
            "1/s",
            "rate",
            None,
            Some("max"),
            "float",
        ),
        "max_rhs_norm_per_s" => (
            "max_rhs_norm_per_s",
            "max RHS norm",
            "1/s",
            "rate",
            None,
            Some("max"),
            "float",
        ),
        "max_h_eff" => (
            "max_h_eff",
            "max H eff",
            "A/m",
            "effective_field",
            None,
            Some("max"),
            "float",
        ),
        "max_h_demag" => (
            "max_h_demag",
            "max H demag",
            "A/m",
            "effective_field",
            None,
            Some("max"),
            "float",
        ),
        "max_torque_stt" => (
            "max_torque_stt", "Peak STT magnitude", "1/s", "rate",
            Some("magnitude"), Some("max"), "float",
        ),
        "max_torque_sot" => (
            "max_torque_sot", "Peak SOT magnitude", "1/s", "rate",
            Some("magnitude"), Some("max"), "float",
        ),
        "prescribed_sot_current_density" => (
            "prescribed_sot_current_density", "Prescribed SOT current density",
            "A/m^2", "current_density", None, None, "float",
        ),
        "max_torque" | "max_torque_Apm" => (
            "max_torque_Apm",
            "max torque",
            "A/m",
            "effective_field",
            None,
            Some("max"),
            "float",
        ),
        "max_torque_T" => (
            "max_torque_T",
            "max torque (T)",
            "T",
            "effective_field",
            None,
            Some("max"),
            "float",
        ),
        _ => return None,
    };
    Some(TableColumnMeta {
        column_id: column.to_string(),
        quantity_id: quantity_id.to_string(),
        label: label.to_string(),
        unit: unit.to_string(),
        dimension: dimension.to_string(),
        component: component.map(str::to_string),
        reduction: reduction.map(str::to_string),
        value_type: value_type.to_string(),
        scope: "global".to_string(),
        object_id: None,
        expression_id: None,
        weighting: None,
    })
}

fn table_column_value(row: &ScalarRow, column: &str) -> Option<f64> {
    if let Some((object_id, component, _)) = parse_table_expression_column(column) {
        return row
            .per_object_scalars
            .get(object_id)
            .or_else(|| {
                (row.per_object_scalars.len() == 1)
                    .then(|| row.per_object_scalars.get("free"))
                    .flatten()
            })
            .and_then(|values| values.get(&format!("m{component}")))
            .copied();
    }
    Some(match column {
        "step" => row.step as f64,
        "t" | "time" => row.time,
        "dt" | "solver_dt" => row.solver_dt,
        "pseudo_time_s" => row.pseudo_time_s?,
        "active_runtime_s" => row.active_runtime_s?,
        "mx" => row.mx,
        "my" => row.my,
        "mz" => row.mz,
        "e_ex" => row.e_ex,
        "e_demag" => row.e_demag,
        "e_ext" => row.e_ext,
        "e_ani" => row.e_ani,
        "e_dmi" => row.e_dmi,
        "e_rotated_dmi" => row.e_rotated_dmi.unwrap_or(0.0),
        "e_total" => row.e_total,
        "max_dm_dt" | "max_rhs_norm_per_s" => row.max_dm_dt,
        "max_h_eff" => row.max_h_eff,
        "max_h_demag" => row.max_h_demag,
        "max_torque_stt" => row.direct_spin_torque?.max_stt_per_s?,
        "max_torque_sot" => row.direct_spin_torque?.max_sot_per_s?,
        "prescribed_sot_current_density" => row.direct_spin_torque?.prescribed_sot_current_density_am2?,
        "max_torque" | "max_torque_Apm" => row.max_torque_Apm,
        "max_torque_T" => row.max_torque_T,
        _ => return None,
    })
}

fn table_expression_column_ids(expression: &str) -> Vec<String> {
    let parts = expression.split('.').collect::<Vec<_>>();
    if parts.len() < 2 || parts.len() > 3 || parts[0].is_empty() || parts[1] != "m" {
        return Vec::new();
    }
    match parts.get(2).copied() {
        None => ["x", "y", "z"]
            .into_iter()
            .map(|component| format!("{}.m{}", parts[0], component))
            .collect(),
        Some(component @ ("x" | "y" | "z")) => vec![format!("{}.m{component}", parts[0])],
        Some(_) => Vec::new(),
    }
}

fn parse_table_expression_column(column: &str) -> Option<(&str, &str, String)> {
    let (object_id, component) = column.rsplit_once(".m")?;
    if object_id.is_empty() || !matches!(component, "x" | "y" | "z") {
        return None;
    }
    Some((object_id, component, format!("{object_id}.m")))
}

#[cfg(test)]
mod modal_history_tests {
    use super::*;

    #[test]
    fn table_views_exclude_unqualified_rows_without_renumbering_source_cursors() {
        let row: ScalarRow = serde_json::from_value(serde_json::json!({
            "kind": "physical_observation",
            "step": 1, "time": 1.0, "solver_dt": 0.1,
            "mx": 1.0, "my": 0.0, "mz": 0.0,
            "e_ex": 0.0, "e_demag": 0.0, "e_ext": 0.0, "e_total": 1.25,
            "max_dm_dt": 0.0, "max_h_eff": 0.0, "max_h_demag": 0.0
        }))
        .unwrap();
        let mut modal = row.clone();
        modal.step = 2;
        modal.e_total = 0.0;
        modal.kind = fullmag_quantities::StepDataKind::LegacyUnclassified;
        modal
            .per_object_scalars
            .insert("fem_eigen_progress".into(), Default::default());
        let mut measured_zero = row.clone();
        measured_zero.step = 3;
        measured_zero.e_total = 0.0;
        let rows = vec![row, modal, measured_zero];
        let query = TableRowsQuery {
            columns: Some("e_total".into()),
            ..Default::default()
        };
        assert_eq!(select_table_rows(&rows, &query).indices, vec![0, 2]);
        let window = build_table_rows_resource(
            "default".into(),
            &rows,
            &query,
            vec!["step".into(), "e_total".into()],
        )
        .unwrap();
        assert_eq!(window.returned_rows, 2);
        assert_eq!(window.cursor_start, 1);
        assert_eq!(window.cursor_end, 3);
        assert_eq!(window.rows, vec![vec![1.0, 1.25], vec![3.0, 0.0]]);
        assert_eq!(rows.len(), 3, "historical source data is preserved");
        assert!(!encode_table_rows_binary(&window).is_empty());
    }

    fn table_row(step: u64, time: f64, e_total: f64) -> ScalarRow {
        serde_json::from_value(serde_json::json!({
            "kind": "physical_observation",
            "step": step, "time": time, "solver_dt": 0.1,
            "mx": 1.0, "my": 0.0, "mz": 0.0,
            "e_ex": 0.0, "e_demag": 0.0, "e_ext": 0.0, "e_total": e_total,
            "max_dm_dt": 0.0, "max_h_eff": 0.0, "max_h_demag": 0.0
        }))
        .unwrap()
    }

    #[test]
    fn direct_torque_columns_keep_real_zeros_and_leave_unsampled_steps_empty() {
        let mut measured = table_row(2, 0.2, 2.0);
        measured.direct_spin_torque = Some(fullmag_runner::DirectSpinTorqueSample {
            max_stt_per_s: None,
            max_sot_per_s: Some(0.0),
            prescribed_sot_current_density_am2: Some(-2.6e10),
        });
        let rows = [table_row(1, 0.1, 1.0), measured, table_row(3, 0.3, 3.0)];
        let columns = ["step", "t", "e_total", "max_torque_sot", "prescribed_sot_current_density"];
        let query = TableRowsQuery {
            columns: Some(columns.join(",")),
            ..Default::default()
        };
        let available = || columns.map(str::to_owned).to_vec();

        let binary = build_table_rows_window("default".into(), &rows, &query, available(), true)
            .expect("sparse binary samples");
        assert!(binary.rows[0][3].is_nan());
        assert_eq!(binary.rows[1], vec![2.0, 0.2, 2.0, 0.0, -2.6e10]);
        assert!(binary.rows[2][4].is_nan());
        assert_eq!(binary.columns[3].unit, "1/s");
        assert_eq!(binary.columns[4].unit, "A/m^2");

        let json = build_table_rows_resource("default".into(), &rows, &query, available())
            .expect("complete JSON samples");
        assert_eq!(json.rows, vec![vec![2.0, 0.2, 2.0, 0.0, -2.6e10]]);
        assert_eq!(json.cursor_end, 3);
    }

    #[test]
    fn live_view_continuity_binary_rows_header_pins_exact_a1_and_b1_attempts() {
        let identity = |step_id: &str, attempt_id: &str| ScalarSeriesIdentity {
            run_id: "run-1".into(),
            task_id: format!("task-{step_id}"),
            step_id: step_id.into(),
            case_id: "default".into(),
            attempt_id: attempt_id.into(),
            ownership_epoch: 4,
        };
        let a1 = identity("A1", "attempt-a1");
        let b1 = identity("B1", "attempt-b1");
        let decode = |header: &HeaderValue| {
            let value = header.to_str().unwrap();
            let encoded = value.strip_prefix("v1.").unwrap();
            let bytes = URL_SAFE_NO_PAD.decode(encoded).unwrap();
            serde_json::from_slice::<ScalarSeriesIdentity>(&bytes).unwrap()
        };

        let a1_header = scalar_series_header(Some(&a1)).unwrap();
        let b1_header = scalar_series_header(Some(&b1)).unwrap();
        assert_eq!(decode(&a1_header), a1);
        assert_eq!(decode(&b1_header), b1);
        assert_ne!(decode(&a1_header), decode(&b1_header));
        assert_eq!(scalar_series_header(None).unwrap(), "none");
    }

    #[tokio::test]
    async fn live_view_continuity_rejects_unbound_scalar_table_rows() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let mut guard = state.current_live_state.write().await;
        let snapshot = guard.as_mut().unwrap();
        snapshot.scalar_rows = vec![table_row(1, 1e-12, 0.0)];
        let identity = ScalarSeriesIdentity {
            run_id: "run-b".into(),
            task_id: "task-b".into(),
            step_id: "B1".into(),
            case_id: "default".into(),
            attempt_id: "attempt-b".into(),
            ownership_epoch: 1,
        };
        snapshot.latest_scalar_source = Some(crate::types::CurrentScalarSourceState {
            series: Some(crate::types::CurrentScalarSeries {
                identity: identity.clone(),
                row_revisions: vec![1],
            }),
            ..Default::default()
        });

        let (rows, series) = current_table_rows(snapshot, Some("run-b")).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(series, Some(identity));
        let (rows, series) = current_table_rows(snapshot, Some("run-a")).unwrap();
        assert!(rows.is_empty());
        assert!(series.is_none());

        snapshot.scalar_rows.push(table_row(2, 2e-12, 0.0));
        assert!(current_table_rows(snapshot, Some("run-b")).is_err());
    }

    fn hidden_modal_row(step: u64, time: f64) -> ScalarRow {
        let mut row = table_row(step, time, 0.0);
        row.kind = fullmag_quantities::StepDataKind::LegacyUnclassified;
        row.per_object_scalars
            .insert("fem_eigen_progress".into(), Default::default());
        row
    }

    #[test]
    fn physical_table_row_keeps_legal_fem_eigen_progress_object_id() {
        let mut row = table_row(1, 1.0, 4.0);
        row.per_object_scalars.insert(
            "fem_eigen_progress".into(),
            std::collections::HashMap::from([("measured_value".into(), 4.0)]),
        );
        let query = TableRowsQuery {
            columns: Some("e_total".into()),
            ..Default::default()
        };

        let window = build_table_rows_resource(
            "default".into(),
            &[row],
            &query,
            vec!["step".into(), "e_total".into()],
        )
        .unwrap();

        assert_eq!(window.returned_rows, 1);
        assert_eq!(window.rows, vec![vec![1.0, 4.0]]);
    }

    fn delta_query(cursor: u64, limit: u64) -> TableRowsQuery {
        TableRowsQuery {
            columns: Some("e_total".into()),
            cursor: Some(cursor),
            limit: Some(limit),
            ..Default::default()
        }
    }

    fn table_window(rows: &[ScalarRow], query: &TableRowsQuery) -> TableRowsResource {
        build_table_rows_resource(
            "default".into(),
            rows,
            query,
            vec!["step".into(), "t".into(), "e_total".into()],
        )
        .unwrap()
    }

    fn binary_cursor_end(window: &TableRowsResource) -> u64 {
        let payload = encode_table_rows_binary(window);
        u64::from_le_bytes(payload[32..40].try_into().expect("cursor_end occupies eight bytes"))
    }

    #[test]
    fn delta_cursor_advances_past_trailing_hidden_rows_after_physical_data() {
        let rows = vec![
            table_row(1, 1.0, 1.25),
            hidden_modal_row(2, 2.0),
            hidden_modal_row(3, 3.0),
        ];
        let window = table_window(&rows, &delta_query(0, 1));

        assert_eq!(window.rows, vec![vec![1.0, 1.25]]);
        assert_eq!(window.cursor_start, 1);
        assert_eq!(window.cursor_end, 3);
        assert_eq!(window.revision, 3);
        assert_eq!(window.total_rows, 3);
        assert_eq!(window.returned_rows, 1);
        assert_eq!(binary_cursor_end(&window), window.cursor_end);
    }

    #[test]
    fn empty_delta_cursor_advances_past_a_trailing_hidden_raw_row() {
        let rows = vec![table_row(1, 1.0, 1.25), hidden_modal_row(2, 2.0)];
        let window = table_window(&rows, &delta_query(1, 1));

        assert!(window.rows.is_empty());
        assert_eq!(window.cursor_start, 1);
        assert_eq!(window.cursor_end, 2);
        assert_eq!(window.revision, 2);
        assert_eq!(window.total_rows, 2);
        assert_eq!(window.returned_rows, 0);
        assert_eq!(binary_cursor_end(&window), window.cursor_end);
    }

    #[test]
    fn all_hidden_delta_page_advances_to_the_raw_end() {
        let rows = vec![hidden_modal_row(1, 1.0), hidden_modal_row(2, 2.0)];
        let window = table_window(&rows, &delta_query(0, 1));

        assert!(window.rows.is_empty());
        assert_eq!(window.cursor_start, 0);
        assert_eq!(window.cursor_end, 2);
        assert_eq!(window.revision, 2);
        assert_eq!(window.total_rows, 2);
        assert_eq!(window.returned_rows, 0);
    }

    #[test]
    fn limit_does_not_advance_over_the_next_visible_row_after_a_hidden_gap() {
        let rows = vec![
            table_row(1, 1.0, 1.25),
            hidden_modal_row(2, 2.0),
            table_row(3, 3.0, 3.25),
        ];
        let first = table_window(&rows, &delta_query(0, 1));

        assert_eq!(first.rows, vec![vec![1.0, 1.25]]);
        assert_eq!(first.cursor_end, 2);

        let next = table_window(&rows, &delta_query(first.cursor_end, 1));
        assert_eq!(next.rows, vec![vec![3.0, 3.25]]);
        assert_eq!(next.cursor_start, 3);
        assert_eq!(next.cursor_end, 3);
    }

    #[test]
    fn row_and_time_filters_preserve_raw_source_indices_around_hidden_rows() {
        let rows = vec![
            table_row(1, 1.0, 1.25),
            hidden_modal_row(2, 2.0),
            table_row(3, 3.0, 3.25),
            table_row(4, 4.0, 4.25),
        ];
        let query = TableRowsQuery {
            columns: Some("e_total".into()),
            from_row: Some(2),
            to_row: Some(3),
            from_t: Some(2.0),
            to_t: Some(3.5),
            limit: Some(4),
            ..Default::default()
        };
        assert_eq!(select_table_rows(&rows, &query).indices, vec![2]);

        let window = table_window(&rows, &query);
        assert_eq!(window.rows, vec![vec![3.0, 3.25]]);
        assert_eq!(window.cursor_start, 3);
        assert_eq!(window.cursor_end, 3);
        assert_eq!(window.total_rows, 4);
    }

    #[test]
    fn resync_keeps_the_requested_cursor_and_decimation_keeps_raw_consumption_metadata() {
        let resync_rows = vec![table_row(1, 1.0, 1.25), hidden_modal_row(2, 2.0)];
        let resync = table_window(&resync_rows, &delta_query(8, 1));
        assert!(resync.resync_required);
        assert!(resync.rows.is_empty());
        assert_eq!(resync.cursor_start, 8);
        assert_eq!(resync.cursor_end, 8);
        assert_eq!(resync.revision, 2);
        assert_eq!(resync.total_rows, 2);

        let rows = vec![
            table_row(1, 1.0, 1.0),
            hidden_modal_row(2, 2.0),
            table_row(3, 3.0, 3.0),
            table_row(4, 4.0, 4.0),
            hidden_modal_row(5, 5.0),
        ];
        let query = TableRowsQuery {
            columns: Some("e_total".into()),
            cursor: Some(0),
            limit: Some(10),
            target_points: Some(2),
            decimation: Some("minmax_lttb".into()),
            include_tail: Some(true),
            ..Default::default()
        };
        let decimated = table_window(&rows, &query);
        assert_eq!(decimated.rows, vec![vec![1.0, 1.0], vec![4.0, 4.0]]);
        assert_eq!(decimated.cursor_start, 1);
        assert_eq!(decimated.cursor_end, 5);
        assert_eq!(decimated.revision, 5);
        assert_eq!(decimated.total_rows, 5);
        assert_eq!(decimated.returned_rows, 2);
        let decimation = decimated.decimation.as_ref().expect("source was decimated");
        assert_eq!(decimation.source_rows, 3);
        assert_eq!(decimation.returned_points, 2);
        assert_eq!(binary_cursor_end(&decimated), decimated.cursor_end);
    }

    #[test]
    fn default_table_columns_expose_energies_and_convergence_with_stable_prefix_and_fmtb_framing() {
        let meta = default_table_columns(None);
        let ids: Vec<&str> = meta.iter().map(|col| col.column_id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "step",
                "t",
                "mx",
                "my",
                "mz",
                "e_total",
                "max_torque_Apm",
                "e_ex",
                "e_demag",
                "e_ext",
                "e_ani",
                "e_dmi",
                "e_rotated_dmi",
                "max_torque_T",
                "max_dm_dt",
                "dt",
            ]
        );
        for energy_col in [
            "e_ex",
            "e_demag",
            "e_ext",
            "e_ani",
            "e_dmi",
            "e_rotated_dmi",
            "e_total",
        ] {
            let col = meta
                .iter()
                .find(|entry| entry.column_id == energy_col)
                .expect("energy column should exist in default table metadata");
            assert_eq!(col.unit, "J");
            assert_eq!(col.dimension, "energy");
        }
        assert_eq!(
            meta.iter()
                .find(|entry| entry.column_id == "max_torque_T")
                .unwrap()
                .unit,
            "T"
        );
        assert_eq!(
            meta.iter()
                .find(|entry| entry.column_id == "max_dm_dt")
                .unwrap()
                .unit,
            "1/s"
        );
        assert_eq!(
            meta.iter()
                .find(|entry| entry.column_id == "dt")
                .unwrap()
                .unit,
            "s"
        );

        let mut row = table_row(7, 2.5e-9, -1.2e-18);
        row.solver_dt = 5.0e-14;
        row.mx = 0.25;
        row.my = -0.5;
        row.mz = 0.75;
        row.e_ex = 1.1e-18;
        row.e_demag = 2.2e-18;
        row.e_ext = -3.3e-18;
        row.e_ani = -0.4e-18;
        row.e_dmi = -0.5e-18;
        row.e_rotated_dmi = Some(-0.3e-18);
        row.max_torque_Apm = 4.2e3;
        row.max_torque_T = 5.2e-3;
        row.max_dm_dt = 9.5e8;

        let window = build_table_rows_resource(
            "default".into(),
            &[row],
            &TableRowsQuery::default(),
            table_columns(None),
        )
        .unwrap();
        assert_eq!(window.columns.len(), DEFAULT_TABLE_COLUMNS.len());
        assert_eq!(window.returned_rows, 1);
        assert_eq!(
            window.rows[0],
            vec![
                7.0,
                2.5e-9,
                0.25,
                -0.5,
                0.75,
                -1.2e-18,
                4.2e3,
                1.1e-18,
                2.2e-18,
                -3.3e-18,
                -0.4e-18,
                -0.5e-18,
                -0.3e-18,
                5.2e-3,
                9.5e8,
                5.0e-14,
            ]
        );

        let payload = encode_table_rows_binary(&window);
        assert_eq!(&payload[0..4], b"FMTB");
        assert_eq!(u16::from_le_bytes(payload[4..6].try_into().unwrap()), 1);
        assert_eq!(u64::from_le_bytes(payload[48..56].try_into().unwrap()), 1);
        assert_eq!(
            u32::from_le_bytes(payload[56..60].try_into().unwrap()),
            DEFAULT_TABLE_COLUMNS.len() as u32
        );
        let decoded: Vec<f64> = payload[60..]
            .chunks_exact(8)
            .map(|chunk| f64::from_le_bytes(chunk.try_into().unwrap()))
            .collect();
        assert_eq!(decoded, window.rows[0]);
    }

    #[test]
    fn minmax_lttb_preserves_oscillating_magnetization_extrema_when_energy_is_flat() {
        let mut rows: Vec<ScalarRow> = (1..=80)
            .map(|step| {
                let mut row = table_row(step, step as f64 * 1e-12, 1.0);
                row.mx = 0.0;
                row.my = 0.0;
                row.mz = 1.0;
                row
            })
            .collect();
        rows[14].mx = 1.0;
        rows[29].mx = -1.0;
        rows[49].mx = 0.95;
        rows[64].mx = -0.95;
        rows[21].my = 0.9;
        rows[41].my = -0.9;
        rows[57].my = 0.85;
        rows[71].my = -0.85;

        let query = TableRowsQuery {
            columns: Some("t,mx,my,e_total".into()),
            target_points: Some(18),
            decimation: Some("minmax_lttb".into()),
            include_tail: Some(true),
            ..Default::default()
        };
        let window = build_table_rows_resource(
            "default".into(),
            &rows,
            &query,
            table_columns(None),
        )
        .unwrap();

        assert!(window.returned_rows <= 18);
        assert!(window.returned_rows >= 10);
        let steps: Vec<u64> = window.rows.iter().map(|row| row[0] as u64).collect();
        assert_eq!(steps.first().copied(), Some(1));
        assert_eq!(steps.last().copied(), Some(80));
        assert!(steps.windows(2).all(|pair| pair[0] < pair[1]));
        for expected_step in [15, 22, 30, 42, 50, 58, 65, 72] {
            assert!(
                steps.contains(&expected_step),
                "expected oscillating extremum at step {expected_step} to be preserved, got {steps:?}"
            );
        }
        let decimation = window.decimation.as_ref().expect("window was decimated");
        assert!(decimation.endpoints_preserved);
        assert!(decimation.extrema_preserved);
    }

    #[test]
    fn minmax_lttb_respects_budget_and_coverage_across_many_columns_and_edge_cases() {
        let rows: Vec<ScalarRow> = (1..=180)
            .map(|step| {
                let phase = step as f64 * 0.25;
                let mut row = table_row(step, step as f64 * 1e-12, -1e-18 + 1e-20 * phase.cos());
                row.mx = phase.sin();
                row.my = (phase * 1.3).cos();
                row.mz = (phase * 0.7).sin();
                row.e_ex = 2e-18 * (phase * 0.5).sin();
                row.e_demag = 3e-18 * (phase * 0.9).cos();
                row.e_ext = -1e-18 * (phase * 0.3).sin();
                row.e_ani = 5e-19 * (phase * 0.6).cos();
                row.e_dmi = -2e-19 * (phase * 0.8).sin();
                row.e_rotated_dmi = Some(-1e-19 * (phase * 0.4).cos());
                row.max_torque_Apm = 1e4 / (step as f64);
                row.max_torque_T = row.max_torque_Apm * 1.256_637e-6;
                row.max_dm_dt = 1e9 / (step as f64);
                row.solver_dt = 1e-13 * (1.0 + 0.5 * (phase * 0.2).sin());
                row
            })
            .collect();

        // Standard multi-column budget with all 16 default columns (14 active Y columns,
        // interior_budget = 84 >= 3 * 28 so every third of the timeline gets full extrema).
        let wide_query = TableRowsQuery {
            target_points: Some(86),
            decimation: Some("minmax_lttb".into()),
            include_tail: Some(true),
            ..Default::default()
        };
        let wide = build_table_rows_resource(
            "default".into(),
            &rows,
            &wide_query,
            table_columns(None),
        )
        .unwrap();
        let wide_steps: Vec<u64> = wide.rows.iter().map(|row| row[0] as u64).collect();
        assert!(wide_steps.len() <= 86);
        assert_eq!(wide_steps.first().copied(), Some(1));
        assert_eq!(wide_steps.last().copied(), Some(180));
        assert!(wide_steps.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(wide_steps.iter().any(|&step| (2..=60).contains(&step)));
        assert!(wide_steps.iter().any(|&step| (61..=120).contains(&step)));
        assert!(wide_steps.iter().any(|&step| (121..=179).contains(&step)));

        // Tight budget where interior_budget < 2 * active_columns.
        let tight_query = TableRowsQuery {
            target_points: Some(6),
            decimation: Some("minmax_lttb".into()),
            include_tail: Some(true),
            ..Default::default()
        };
        let tight = build_table_rows_resource(
            "default".into(),
            &rows,
            &tight_query,
            table_columns(None),
        )
        .unwrap();
        let tight_steps: Vec<u64> = tight.rows.iter().map(|row| row[0] as u64).collect();
        assert!(tight_steps.len() <= 6);
        assert!(tight_steps.len() >= 2);
        assert_eq!(tight_steps.first().copied(), Some(1));
        assert_eq!(tight_steps.last().copied(), Some(180));
        assert!(tight_steps.windows(2).all(|pair| pair[0] < pair[1]));

        // All-flat requested columns still preserve endpoints and budget uniformly.
        let flat_rows: Vec<ScalarRow> = (1..=40)
            .map(|step| table_row(step, step as f64 * 1e-12, 1.0))
            .collect();
        let flat_query = TableRowsQuery {
            columns: Some("t,e_total".into()),
            target_points: Some(8),
            decimation: Some("minmax_lttb".into()),
            include_tail: Some(true),
            ..Default::default()
        };
        let flat = build_table_rows_resource(
            "default".into(),
            &flat_rows,
            &flat_query,
            table_columns(None),
        )
        .unwrap();
        let flat_steps: Vec<u64> = flat.rows.iter().map(|row| row[0] as u64).collect();
        assert_eq!(flat_steps.len(), 8);
        assert_eq!(flat_steps.first().copied(), Some(1));
        assert_eq!(flat_steps.last().copied(), Some(40));
        assert!(flat_steps.windows(2).all(|pair| pair[0] < pair[1]));

        // Coordinate-only query falls back safely without panicking.
        let coord_only_query = TableRowsQuery {
            columns: Some("t".into()),
            target_points: Some(8),
            decimation: Some("minmax_lttb".into()),
            include_tail: Some(true),
            ..Default::default()
        };
        let coord_only = build_table_rows_resource(
            "default".into(),
            &rows,
            &coord_only_query,
            table_columns(None),
        )
        .unwrap();
        let coord_steps: Vec<u64> = coord_only.rows.iter().map(|row| row[0] as u64).collect();
        assert!(coord_steps.len() <= 8);
        assert_eq!(coord_steps.first().copied(), Some(1));
        assert_eq!(coord_steps.last().copied(), Some(180));
        assert!(coord_steps.windows(2).all(|pair| pair[0] < pair[1]));
    }
}
