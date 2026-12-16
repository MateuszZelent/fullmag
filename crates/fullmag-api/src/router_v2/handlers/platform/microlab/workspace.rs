use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    extract::Extension,
    http::{header, HeaderMap},
    routing::{get, MethodRouter},
    Json,
};
use chrono::{DateTime, NaiveDateTime};
use serde::{Deserialize, Serialize};

use super::{
    assert_session_current, decode_json_response_with_limit, expired_session_error, map_auth_error,
    map_request_error, registry_unavailable, session_handle, unix_time_ms, MicroLabAuthenticator,
    MicroLabSessions, RequestStage, UpstreamError,
};
use crate::error::ApiError;

const JOBS_URL: &str = "https://amucontainers.orion.zfns.eu.org/api/v1/jobs/";
const TASKS_URL: &str = "https://amucontainers.orion.zfns.eu.org/api/v1/tasks/";
const ALLOWED_MICROLAB_HOST: &str = "amucontainers.orion.zfns.eu.org";
const ALLOWED_MICROLAB_HOST_SUFFIX: &str = ".amucontainers.orion.zfns.eu.org";
const FULLMAG_TEMPLATE: &str = "fullmag.template";
const JOBS_PAGE_SIZE: usize = 16;
const TASKS_PAGE_SIZE: usize = 50;
const HISTORY_PAGE_SIZE: usize = 50;
const MAX_WORKSPACE_PAGES: usize = 20;
const MAX_WORKSPACE_RESPONSE_BYTES: usize = 512 * 1024;
const TASK_LOOKUP_TIMEOUT: Duration = Duration::from_secs(3);
const JOB_LOOKUP_TIMEOUT: Duration = Duration::from_secs(20);
const HISTORY_LOOKUP_TIMEOUT: Duration = Duration::from_secs(4);
const HISTORY_CACHE_TTL: Duration = Duration::from_secs(45);
const MAX_REASON_CHARS: usize = 256;
const MAX_SUMMARY_CHARS: usize = 512;
const MAX_DETAILS_CHARS: usize = 8192;

#[derive(Clone)]
pub(super) struct CachedHistory {
    pub(super) sessions: Vec<WorkspaceSession>,
    pub(super) tasks: Vec<WorkspaceTask>,
    pub(super) expires_at: Instant,
}

#[derive(Clone, Copy, Default)]
pub(super) struct FlexibleTimestamp(pub(super) Option<u64>);

impl<'de> Deserialize<'de> for FlexibleTimestamp {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Option::<serde_json::Value>::deserialize(deserializer)?;
        Ok(Self(value.as_ref().and_then(parse_timestamp_value_ms)))
    }
}

#[derive(Clone, Default)]
pub(super) struct FlexibleText(pub(super) Option<String>);

impl<'de> Deserialize<'de> for FlexibleText {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Option::<serde_json::Value>::deserialize(deserializer)?;
        let extracted = match value {
            Some(serde_json::Value::String(text)) => Some(text),
            Some(serde_json::Value::Object(map)) => ["message", "detail", "summary", "error"]
                .into_iter()
                .find_map(|key| map.get(key).and_then(serde_json::Value::as_str))
                .map(str::to_owned),
            _ => None,
        };
        Ok(Self(extracted))
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct FlexibleI32(pub(super) Option<i32>);

impl<'de> Deserialize<'de> for FlexibleI32 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Option::<serde_json::Value>::deserialize(deserializer)?;
        let parsed = match value {
            Some(serde_json::Value::Number(num)) => {
                num.as_i64().and_then(|v| i32::try_from(v).ok())
            }
            Some(serde_json::Value::String(text)) => text.trim().parse::<i32>().ok(),
            _ => None,
        };
        Ok(Self(parsed))
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct FlexibleU32(pub(super) Option<u32>);

impl<'de> Deserialize<'de> for FlexibleU32 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Option::<serde_json::Value>::deserialize(deserializer)?;
        let parsed = match value {
            Some(serde_json::Value::Number(num)) => {
                num.as_u64().and_then(|v| u32::try_from(v).ok())
            }
            Some(serde_json::Value::String(text)) => text.trim().parse::<u32>().ok(),
            _ => None,
        };
        Ok(Self(parsed))
    }
}

pub(super) fn parse_timestamp_value_ms(value: &serde_json::Value) -> Option<u64> {
    match value {
        serde_json::Value::Number(num) => {
            if let Some(int_val) = num.as_i64() {
                return normalize_epoch_number(int_val as f64);
            }
            num.as_f64().and_then(normalize_epoch_number)
        }
        serde_json::Value::String(raw) => parse_timestamp_str_ms(raw),
        _ => None,
    }
}

pub(super) fn parse_timestamp_str_ms(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(numeric) = trimmed.parse::<f64>() {
        return normalize_epoch_number(numeric);
    }
    if let Ok(parsed) = DateTime::parse_from_rfc3339(trimmed) {
        let millis = parsed.timestamp_millis();
        return (millis > 0).then_some(millis as u64);
    }
    for fmt in [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
    ] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, fmt) {
            let millis = naive.and_utc().timestamp_millis();
            if millis > 0 {
                return Some(millis as u64);
            }
        }
    }
    None
}

fn normalize_epoch_number(raw: f64) -> Option<u64> {
    if !raw.is_finite() || raw <= 0.0 {
        return None;
    }
    if raw < 100_000_000_000.0 {
        Some((raw * 1000.0).round() as u64)
    } else if raw < 100_000_000_000_000.0 {
        Some(raw.round() as u64)
    } else {
        Some((raw / 1000.0).round() as u64)
    }
}

pub(super) fn redact_and_truncate(raw: Option<String>, max_chars: usize) -> Option<String> {
    let text = raw?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let redacted = redact_bearer_tokens(trimmed);
    let mut char_indices = redacted.char_indices();
    if let Some((byte_idx, _)) = char_indices.nth(max_chars) {
        let mut out = redacted[..byte_idx].to_owned();
        out.push('…');
        Some(out)
    } else {
        Some(redacted)
    }
}

pub(super) fn redact_bearer_tokens(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.to_ascii_lowercase().find("bearer ") {
        output.push_str(&rest[..pos]);
        output.push_str("Bearer [REDACTED]");
        let after = &rest[pos + "bearer ".len()..];
        let token_len = after
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';' | ')'))
            .unwrap_or(after.len());
        rest = &after[token_len..];
    }
    output.push_str(rest);
    output
}

fn sanitize_access_url(raw: Option<String>) -> Option<String> {
    let candidate = raw?;
    let trimmed = candidate.trim();
    let without_scheme = trimmed.strip_prefix("https://")?;
    let clean_end = without_scheme
        .find(|c| matches!(c, '?' | '#'))
        .unwrap_or(without_scheme.len());
    let clean = &without_scheme[..clean_end];
    if clean.is_empty() || clean.len() > 500 || clean.chars().any(char::is_control) {
        return None;
    }
    let host_end = clean.find('/').unwrap_or(clean.len());
    let authority = &clean[..host_end];
    if authority.contains('@') {
        return None;
    }
    let host = authority.split(':').next().unwrap_or("");
    let allowed = host.eq_ignore_ascii_case(ALLOWED_MICROLAB_HOST)
        || (host.len() > ALLOWED_MICROLAB_HOST_SUFFIX.len()
            && host
                .to_ascii_lowercase()
                .ends_with(ALLOWED_MICROLAB_HOST_SUFFIX));
    allowed.then(|| format!("https://{clean}"))
}

#[derive(Clone, Default)]
struct SimulationFileInfo {
    is_mx3: bool,
    script_path: Option<String>,
}

impl<'de> Deserialize<'de> for SimulationFileInfo {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = Option::<String>::deserialize(deserializer)?;
        Ok(parse_simulation_file(raw.as_deref()))
    }
}

fn parse_simulation_file(raw: Option<&str>) -> SimulationFileInfo {
    let Some(path) = raw.map(str::trim).filter(|p| !p.is_empty()) else {
        return SimulationFileInfo::default();
    };
    let basename = path
        .rsplit(|character| character == '/' || character == '\\')
        .next()
        .unwrap_or("");
    let ext = basename
        .rsplit_once('.')
        .map(|(_, ext)| ext.trim())
        .unwrap_or("");
    if ext.eq_ignore_ascii_case("mx3") {
        return SimulationFileInfo {
            is_mx3: true,
            script_path: None,
        };
    }
    let script_path = if ext.eq_ignore_ascii_case("py") {
        sanitize_relative_py_path(path)
    } else {
        None
    };
    SimulationFileInfo {
        is_mx3: false,
        script_path,
    }
}

pub(super) fn sanitize_relative_py_path(path: &str) -> Option<String> {
    if path.chars().any(char::is_control) {
        return None;
    }
    let normalized = path.replace('\\', "/");
    let segments: Vec<&str> = normalized
        .split('/')
        .filter(|seg| !seg.is_empty() && *seg != ".")
        .collect();
    if segments.is_empty() || segments.contains(&"..") {
        return None;
    }
    let last = *segments.last()?;
    if !last
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("py"))
    {
        return None;
    }
    let display = if normalized.starts_with('/') && segments.len() > 2 {
        segments[segments.len() - 2..].join("/")
    } else {
        segments.join("/")
    };
    (display.len() <= 256).then_some(display)
}

#[derive(Clone, Deserialize)]
pub(super) struct ActiveJobsPage {
    items: Vec<ActiveJobRecord>,
    pagination: JobPagination,
}

#[derive(Clone, Deserialize)]
struct JobPagination {
    page: usize,
    limit: usize,
    total_items: usize,
    total_pages: usize,
    has_next: bool,
    has_previous: bool,
}

#[derive(Clone, Default, Deserialize)]
struct ActiveJobRecord {
    id: i64,
    job_name: String,
    template_name: String,
    status: String,
    #[serde(default)]
    job_id: Option<String>,
    #[serde(default)]
    owner_id: Option<i64>,
    #[serde(default)]
    project_id: Option<i64>,
    #[serde(default)]
    project_name: Option<String>,
    #[serde(default)]
    partition: String,
    #[serde(default)]
    num_cpus: u32,
    #[serde(default)]
    num_gpus: u32,
    #[serde(default)]
    memory_gb: u32,
    #[serde(default)]
    time_limit: String,
    #[serde(default)]
    access_url: FlexibleText,
    #[serde(default)]
    url: FlexibleText,
    #[serde(default)]
    created_at_ms: FlexibleTimestamp,
    #[serde(default)]
    created_at: FlexibleTimestamp,
    #[serde(default)]
    submitted_at: FlexibleTimestamp,
    #[serde(default)]
    started_at_ms: FlexibleTimestamp,
    #[serde(default)]
    started_at: FlexibleTimestamp,
    #[serde(default)]
    start_time: FlexibleTimestamp,
    #[serde(default)]
    ended_at_ms: FlexibleTimestamp,
    #[serde(default)]
    ended_at: FlexibleTimestamp,
    #[serde(default)]
    completed_at: FlexibleTimestamp,
    #[serde(default)]
    finished_at: FlexibleTimestamp,
    #[serde(default)]
    end_time: FlexibleTimestamp,
    #[serde(default)]
    state_reason: FlexibleText,
    #[serde(default)]
    slurm_state_reason: FlexibleText,
    #[serde(default)]
    reason: FlexibleText,
    #[serde(default)]
    error_summary: FlexibleText,
    #[serde(default)]
    error_message: FlexibleText,
    #[serde(default)]
    error: FlexibleText,
}

#[derive(Clone, Deserialize)]
pub(super) struct ActiveTasksPage {
    items: Vec<ActiveTaskRecord>,
    total: usize,
    page: usize,
    page_size: usize,
}

#[derive(Clone, Default, Deserialize)]
struct ActiveTaskRecord {
    id: i64,
    name: String,
    status: String,
    #[serde(default)]
    slurm_job_id: Option<String>,
    #[serde(default)]
    project_id: Option<i64>,
    #[serde(default)]
    owner_id: Option<i64>,
    #[serde(default)]
    progress: Option<i64>,
    #[serde(default)]
    application: Option<String>,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    temporary_engine: bool,
    #[serde(default)]
    simulation_file: SimulationFileInfo,
    #[serde(default)]
    script_path: FlexibleText,
    #[serde(default)]
    partition: FlexibleText,
    #[serde(default)]
    num_cpus: FlexibleU32,
    #[serde(default)]
    memory_gb: FlexibleU32,
    #[serde(default)]
    time_limit: FlexibleText,
    #[serde(default)]
    created_at_ms: FlexibleTimestamp,
    #[serde(default)]
    created_at: FlexibleTimestamp,
    #[serde(default)]
    submitted_at: FlexibleTimestamp,
    #[serde(default)]
    started_at_ms: FlexibleTimestamp,
    #[serde(default)]
    started_at: FlexibleTimestamp,
    #[serde(default)]
    start_time: FlexibleTimestamp,
    #[serde(default)]
    ended_at_ms: FlexibleTimestamp,
    #[serde(default)]
    ended_at: FlexibleTimestamp,
    #[serde(default)]
    completed_at: FlexibleTimestamp,
    #[serde(default)]
    finished_at: FlexibleTimestamp,
    #[serde(default)]
    end_time: FlexibleTimestamp,
    #[serde(default)]
    exit_code: FlexibleI32,
    #[serde(default)]
    return_code: FlexibleI32,
    #[serde(default)]
    state_reason: FlexibleText,
    #[serde(default)]
    slurm_state_reason: FlexibleText,
    #[serde(default)]
    reason: FlexibleText,
    #[serde(default)]
    error_summary: FlexibleText,
    #[serde(default)]
    error_message: FlexibleText,
    #[serde(default)]
    error: FlexibleText,
    #[serde(default)]
    error_details: FlexibleText,
    #[serde(default)]
    traceback: FlexibleText,
    #[serde(default)]
    exception: FlexibleText,
}

#[derive(Serialize)]
pub(super) struct WorkspaceResponse {
    sessions: Vec<WorkspaceSession>,
    tasks: Vec<WorkspaceTask>,
    tasks_available: bool,
    history_sessions: Vec<WorkspaceSession>,
    history_tasks: Vec<WorkspaceTask>,
    fetched_at_ms: u64,
}

#[derive(Clone, Serialize)]
pub(super) struct WorkspaceSession {
    id: i64,
    name: String,
    status: String,
    template_name: String,
    slurm_job_id: Option<String>,
    project_id: Option<i64>,
    project_name: Option<String>,
    partition: String,
    num_cpus: u32,
    num_gpus: u32,
    memory_gb: u32,
    time_limit: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    access_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    created_at_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    started_at_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ended_at_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    state_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_summary: Option<String>,
}

#[derive(Clone, Serialize)]
pub(super) struct WorkspaceTask {
    id: i64,
    name: String,
    status: String,
    slurm_job_id: Option<String>,
    project_id: Option<i64>,
    mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    temporary_engine: Option<bool>,
    progress: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    partition: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    num_cpus: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    memory_gb: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    time_limit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    created_at_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    started_at_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ended_at_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    state_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_details: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    script_path: Option<String>,
}

struct TaskProjection {
    tasks: Vec<WorkspaceTask>,
    available: bool,
}

pub(super) async fn fetch_jobs_page(
    client: &reqwest::Client,
    access_token: &str,
    skip: usize,
    limit: usize,
) -> Result<ActiveJobsPage, UpstreamError> {
    let url = format!("{JOBS_URL}?status=active&skip={skip}&limit={limit}");
    let response = client
        .get(url)
        .bearer_auth(access_token)
        .header(header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(map_request_error)?;
    decode_json_response_with_limit(
        response,
        RequestStage::ActiveJobs,
        MAX_WORKSPACE_RESPONSE_BYTES,
    )
    .await
}

pub(super) async fn fetch_tasks_page(
    client: &reqwest::Client,
    access_token: &str,
    page: usize,
    page_size: usize,
) -> Result<ActiveTasksPage, UpstreamError> {
    let url = format!(
        "{TASKS_URL}?status_group=active&queue_scope=all&cluster=SLURM&page={page}&page_size={page_size}"
    );
    let response = client
        .get(url)
        .bearer_auth(access_token)
        .header(header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(map_request_error)?;
    decode_json_response_with_limit(
        response,
        RequestStage::ActiveTasks,
        MAX_WORKSPACE_RESPONSE_BYTES,
    )
    .await
}

pub(super) async fn fetch_inactive_jobs_page(
    client: &reqwest::Client,
    access_token: &str,
    skip: usize,
    limit: usize,
) -> Result<ActiveJobsPage, UpstreamError> {
    for query in [
        format!("{JOBS_URL}?status=inactive&skip={skip}&limit={limit}"),
        format!("{JOBS_URL}?skip={skip}&limit={limit}"),
    ] {
        let response = client
            .get(query)
            .bearer_auth(access_token)
            .header(header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(map_request_error)?;
        match decode_json_response_with_limit(
            response,
            RequestStage::History,
            MAX_WORKSPACE_RESPONSE_BYTES,
        )
        .await
        {
            Ok(page) => return Ok(page),
            Err(UpstreamError::InvalidResponse) => continue,
            Err(err) => return Err(err),
        }
    }
    Err(UpstreamError::InvalidResponse)
}

pub(super) async fn fetch_inactive_tasks_page(
    client: &reqwest::Client,
    access_token: &str,
    page: usize,
    page_size: usize,
) -> Result<ActiveTasksPage, UpstreamError> {
    for query in [
        format!(
            "{TASKS_URL}?status_group=inactive&queue_scope=all&cluster=SLURM&page={page}&page_size={page_size}"
        ),
        format!(
            "{TASKS_URL}?queue_scope=all&cluster=SLURM&page={page}&page_size={page_size}"
        ),
    ] {
        let response = client
            .get(query)
            .bearer_auth(access_token)
            .header(header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(map_request_error)?;
        match decode_json_response_with_limit(
            response,
            RequestStage::History,
            MAX_WORKSPACE_RESPONSE_BYTES,
        )
        .await
        {
            Ok(page) => return Ok(page),
            Err(UpstreamError::InvalidResponse) => continue,
            Err(err) => return Err(err),
        }
    }
    Err(UpstreamError::InvalidResponse)
}

pub(super) fn routes_with_sessions<S>(sessions: Arc<MicroLabSessions>) -> MethodRouter<S>
where
    S: Clone + Send + Sync + 'static,
{
    get(get_workspace)
        .route_layer(Extension(sessions))
        .route_layer(axum::middleware::from_fn(super::no_store))
}

async fn get_workspace(
    Extension(sessions): Extension<Arc<MicroLabSessions>>,
    headers: HeaderMap,
) -> Result<Json<WorkspaceResponse>, ApiError> {
    let handle = session_handle(&headers)?;
    build_workspace(&sessions, &handle).await.map(Json)
}

async fn build_workspace(
    sessions: &MicroLabSessions,
    handle: &str,
) -> Result<WorkspaceResponse, ApiError> {
    let (session, user) = sessions.revalidate_session(handle).await?;
    let user_id = user.id;

    let (jobs_result, tasks_result, (history_sessions, history_tasks)) = tokio::join!(
        tokio::time::timeout(
            JOB_LOOKUP_TIMEOUT,
            collect_active_sessions(
                sessions.authenticator.as_ref(),
                &session.access_token,
                user_id,
            ),
        ),
        tokio::time::timeout(
            TASK_LOOKUP_TIMEOUT,
            collect_active_tasks(
                sessions.authenticator.as_ref(),
                &session.access_token,
                user_id,
            ),
        ),
        resolve_history(sessions, &session.access_token, user_id),
    );

    {
        let mut registry = sessions
            .registry
            .lock()
            .map_err(|_| registry_unavailable())?;
        assert_session_current(&mut registry, handle, &session)?;
        if matches!(&jobs_result, Ok(Err(UpstreamError::InvalidCredentials)))
            || matches!(&tasks_result, Ok(Err(UpstreamError::InvalidCredentials)))
        {
            registry.entries.remove(handle);
            return Err(expired_session_error());
        }
    }
    let sessions_result = match jobs_result {
        Ok(result) => result.map_err(|error| map_auth_error(error, RequestStage::ActiveJobs))?,
        Err(_) => {
            return Err(map_auth_error(
                UpstreamError::Timeout,
                RequestStage::ActiveJobs,
            ));
        }
    };
    let task_projection = match tasks_result {
        Ok(Ok(tasks)) => tasks,
        Ok(Err(_)) | Err(_) => TaskProjection {
            tasks: Vec::new(),
            available: false,
        },
    };

    Ok(WorkspaceResponse {
        sessions: sessions_result,
        tasks: task_projection.tasks,
        tasks_available: task_projection.available,
        history_sessions,
        history_tasks,
        fetched_at_ms: unix_time_ms(),
    })
}

async fn resolve_history(
    sessions: &MicroLabSessions,
    access_token: &str,
    user_id: i64,
) -> (Vec<WorkspaceSession>, Vec<WorkspaceTask>) {
    let now = Instant::now();
    let stale_fallback = if let Ok(cache) = sessions.history_cache.lock() {
        if let Some(entry) = cache.get(&user_id) {
            if entry.expires_at > now {
                return (entry.sessions.clone(), entry.tasks.clone());
            }
            Some((entry.sessions.clone(), entry.tasks.clone()))
        } else {
            None
        }
    } else {
        None
    };

    let authenticator = sessions.authenticator.as_ref();
    let (jobs_res, tasks_res) = tokio::join!(
        tokio::time::timeout(
            HISTORY_LOOKUP_TIMEOUT,
            authenticator.inactive_jobs_page(access_token, 0, HISTORY_PAGE_SIZE),
        ),
        tokio::time::timeout(
            HISTORY_LOOKUP_TIMEOUT,
            authenticator.inactive_tasks_page(access_token, 1, HISTORY_PAGE_SIZE),
        ),
    );

    let jobs_ok = matches!(jobs_res, Ok(Ok(_)));
    let tasks_ok = matches!(tasks_res, Ok(Ok(_)));

    if !jobs_ok && !tasks_ok {
        return stale_fallback.unwrap_or_default();
    }

    let history_sessions = match jobs_res {
        Ok(Ok(page)) => project_history_sessions(page.items, user_id),
        _ => stale_fallback
            .as_ref()
            .map(|(prev_sessions, _)| prev_sessions.clone())
            .unwrap_or_default(),
    };

    let history_tasks = match tasks_res {
        Ok(Ok(page)) => project_history_tasks(page.items, user_id),
        _ => stale_fallback
            .map(|(_, prev_tasks)| prev_tasks)
            .unwrap_or_default(),
    };

    if let Ok(mut cache) = sessions.history_cache.lock() {
        cache.insert(
            user_id,
            CachedHistory {
                sessions: history_sessions.clone(),
                tasks: history_tasks.clone(),
                expires_at: Instant::now() + HISTORY_CACHE_TTL,
            },
        );
    }

    (history_sessions, history_tasks)
}

async fn collect_active_sessions(
    authenticator: &dyn MicroLabAuthenticator,
    access_token: &str,
    user_id: i64,
) -> Result<Vec<WorkspaceSession>, UpstreamError> {
    let mut jobs = Vec::new();
    for page_index in 0..MAX_WORKSPACE_PAGES {
        let skip = page_index * JOBS_PAGE_SIZE;
        let page = authenticator
            .active_jobs_page(access_token, skip, JOBS_PAGE_SIZE)
            .await?;
        let expected_page = page_index + 1;
        let expected_total_pages = (page.pagination.total_items / JOBS_PAGE_SIZE
            + if page.pagination.total_items % JOBS_PAGE_SIZE != 0 {
                1
            } else {
                0
            })
        .max(1);
        if page.pagination.page != expected_page
            || page.pagination.limit != JOBS_PAGE_SIZE
            || page.pagination.total_pages != expected_total_pages
            || expected_page > page.pagination.total_pages
            || page.pagination.total_items < page.items.len()
            || page.pagination.has_next != (expected_page < page.pagination.total_pages)
            || page.pagination.has_previous != (expected_page > 1)
            || page.items.len() > JOBS_PAGE_SIZE
            || (page.pagination.has_next && page.items.len() != JOBS_PAGE_SIZE)
            || (page.pagination.has_next
                && page.pagination.total_items
                    < expected_page
                        .saturating_mul(JOBS_PAGE_SIZE)
                        .saturating_add(1))
        {
            return Err(UpstreamError::InvalidResponse);
        }
        let has_next = page.pagination.has_next;
        jobs.extend(page.items);
        if !has_next {
            return project_sessions(jobs, user_id);
        }
    }
    Err(UpstreamError::TooManyRecords)
}

async fn collect_active_tasks(
    authenticator: &dyn MicroLabAuthenticator,
    access_token: &str,
    user_id: i64,
) -> Result<TaskProjection, UpstreamError> {
    let mut tasks = Vec::new();
    for page_index in 0..MAX_WORKSPACE_PAGES {
        let page_number = page_index + 1;
        let page = authenticator
            .active_tasks_page(access_token, page_number, TASKS_PAGE_SIZE)
            .await?;
        if page.page != page_number
            || page.page_size != TASKS_PAGE_SIZE
            || page.items.len() > TASKS_PAGE_SIZE
            || page.total < page.items.len()
            || (page_number.saturating_mul(TASKS_PAGE_SIZE) < page.total
                && page.items.len() != TASKS_PAGE_SIZE)
        {
            return Err(UpstreamError::InvalidResponse);
        }
        // A validated first page with zero total proves the queue is empty.
        // A non-empty queue still needs explicit, owner-scoped workload markers.
        if page_number == 1 && page.total == 0 {
            return Ok(TaskProjection {
                tasks: Vec::new(),
                available: true,
            });
        }
        let total = page.total;
        tasks.extend(page.items);
        let consumed = page_number.saturating_mul(TASKS_PAGE_SIZE);
        if consumed >= total {
            return Ok(project_tasks(tasks, user_id));
        }
    }
    Err(UpstreamError::TooManyRecords)
}

fn map_job_record(job: ActiveJobRecord, require_strict_resources: bool) -> Option<WorkspaceSession> {
    if job.id <= 0 || job.job_name.is_empty() || job.status.is_empty() {
        return None;
    }
    if require_strict_resources
        && (job.partition.is_empty()
            || job.num_cpus == 0
            || job.memory_gb == 0
            || job.time_limit.is_empty())
    {
        return None;
    }
    let slurm_job_id = job
        .job_id
        .filter(|id| !id.is_empty() && !id.eq_ignore_ascii_case("pending"));
    let access_url = sanitize_access_url(job.access_url.0.or(job.url.0));
    let created_at_ms = job
        .created_at_ms
        .0
        .or(job.created_at.0)
        .or(job.submitted_at.0);
    let started_at_ms = job
        .started_at_ms
        .0
        .or(job.started_at.0)
        .or(job.start_time.0);
    let ended_at_ms = job
        .ended_at_ms
        .0
        .or(job.ended_at.0)
        .or(job.completed_at.0)
        .or(job.finished_at.0)
        .or(job.end_time.0);
    let state_reason = redact_and_truncate(
        job.state_reason
            .0
            .or(job.slurm_state_reason.0)
            .or(job.reason.0),
        MAX_REASON_CHARS,
    );
    let error_summary = redact_and_truncate(
        job.error_summary
            .0
            .or(job.error_message.0)
            .or(job.error.0),
        MAX_SUMMARY_CHARS,
    );
    Some(WorkspaceSession {
        id: job.id,
        name: job.job_name,
        status: job.status,
        template_name: job.template_name,
        slurm_job_id,
        project_id: job.project_id,
        project_name: job.project_name.filter(|name| !name.is_empty()),
        partition: job.partition,
        num_cpus: job.num_cpus,
        num_gpus: job.num_gpus,
        memory_gb: job.memory_gb,
        time_limit: job.time_limit,
        access_url,
        created_at_ms,
        started_at_ms,
        ended_at_ms,
        state_reason,
        error_summary,
    })
}

fn project_sessions(
    jobs: Vec<ActiveJobRecord>,
    user_id: i64,
) -> Result<Vec<WorkspaceSession>, UpstreamError> {
    jobs.into_iter()
        .filter(|job| {
            job.owner_id == Some(user_id)
                && job.template_name == FULLMAG_TEMPLATE
                && is_active_job_status(&job.status)
        })
        .map(|job| map_job_record(job, true).ok_or(UpstreamError::InvalidResponse))
        .collect()
}

fn project_history_sessions(jobs: Vec<ActiveJobRecord>, user_id: i64) -> Vec<WorkspaceSession> {
    let mut items: Vec<WorkspaceSession> = jobs
        .into_iter()
        .filter(|job| {
            job.owner_id == Some(user_id)
                && job.template_name == FULLMAG_TEMPLATE
                && !is_active_job_status(&job.status)
        })
        .filter_map(|job| map_job_record(job, false))
        .collect();
    items.sort_by(|a, b| {
        let a_ts = a.ended_at_ms.or(a.started_at_ms).or(a.created_at_ms);
        let b_ts = b.ended_at_ms.or(b.started_at_ms).or(b.created_at_ms);
        b_ts.cmp(&a_ts).then_with(|| b.id.cmp(&a.id))
    });
    items.truncate(HISTORY_PAGE_SIZE);
    items
}

fn map_task_record(task: ActiveTaskRecord) -> Option<WorkspaceTask> {
    let mode = task.mode?;
    let partition = redact_and_truncate(task.partition.0, 64);
    let num_cpus = task.num_cpus.0.filter(|&cpus| cpus > 0);
    let memory_gb = task.memory_gb.0.filter(|&mem| mem > 0);
    let time_limit = redact_and_truncate(task.time_limit.0, 64);
    let created_at_ms = task
        .created_at_ms
        .0
        .or(task.created_at.0)
        .or(task.submitted_at.0);
    let started_at_ms = task
        .started_at_ms
        .0
        .or(task.started_at.0)
        .or(task.start_time.0);
    let ended_at_ms = task
        .ended_at_ms
        .0
        .or(task.ended_at.0)
        .or(task.completed_at.0)
        .or(task.finished_at.0)
        .or(task.end_time.0);
    let exit_code = task.exit_code.0.or(task.return_code.0);
    let state_reason = redact_and_truncate(
        task.state_reason
            .0
            .or(task.slurm_state_reason.0)
            .or(task.reason.0),
        MAX_REASON_CHARS,
    );
    let error_summary = redact_and_truncate(
        task.error_summary
            .0
            .or(task.error_message.0)
            .or(task.error.0),
        MAX_SUMMARY_CHARS,
    );
    let error_details = redact_and_truncate(
        task.error_details
            .0
            .or(task.traceback.0)
            .or(task.exception.0),
        MAX_DETAILS_CHARS,
    );
    let script_path = task
        .script_path
        .0
        .as_deref()
        .and_then(sanitize_relative_py_path)
        .or(task.simulation_file.script_path);
    Some(WorkspaceTask {
        id: task.id,
        name: task.name,
        status: task.status,
        slurm_job_id: task
            .slurm_job_id
            .filter(|id| !id.is_empty() && id.len() <= 128),
        project_id: task.project_id,
        mode,
        temporary_engine: task.temporary_engine.then_some(true),
        progress: task
            .progress
            .filter(|progress| (0..=100).contains(progress))
            .map(|progress| progress as u8),
        partition,
        num_cpus,
        memory_gb,
        time_limit,
        created_at_ms,
        started_at_ms,
        ended_at_ms,
        exit_code,
        state_reason,
        error_summary,
        error_details,
        script_path,
    })
}

fn project_tasks(tasks: Vec<ActiveTaskRecord>, user_id: i64) -> TaskProjection {
    let marker_support = tasks.iter().any(|task| {
        task.owner_id == Some(user_id)
            && is_active_task_status(&task.status)
            && !task.simulation_file.is_mx3
            && task.application.as_deref() == Some("fullmag")
            && task.mode.as_deref().is_some_and(is_supported_mode)
    });
    let projected = tasks
        .into_iter()
        .filter(|task| {
            task.owner_id == Some(user_id)
                && task.application.as_deref() == Some("fullmag")
                && task.mode.as_deref().is_some_and(is_supported_mode)
                && is_active_task_status(&task.status)
                && !task.simulation_file.is_mx3
                && task.id > 0
                && !task.name.is_empty()
        })
        .filter_map(map_task_record)
        .collect();
    TaskProjection {
        tasks: if marker_support {
            projected
        } else {
            Vec::new()
        },
        available: marker_support,
    }
}

fn project_history_tasks(tasks: Vec<ActiveTaskRecord>, user_id: i64) -> Vec<WorkspaceTask> {
    let mut items: Vec<WorkspaceTask> = tasks
        .into_iter()
        .filter(|task| {
            task.owner_id == Some(user_id)
                && task.application.as_deref() == Some("fullmag")
                && task.mode.as_deref().is_some_and(is_supported_mode)
                && !is_active_task_status(&task.status)
                && !task.simulation_file.is_mx3
                && task.id > 0
                && !task.name.is_empty()
        })
        .filter_map(map_task_record)
        .collect();
    items.sort_by(|a, b| {
        let a_ts = a.ended_at_ms.or(a.started_at_ms).or(a.created_at_ms);
        let b_ts = b.ended_at_ms.or(b.started_at_ms).or(b.created_at_ms);
        b_ts.cmp(&a_ts).then_with(|| b.id.cmp(&a.id))
    });
    items.truncate(HISTORY_PAGE_SIZE);
    items
}

pub(super) fn is_supported_mode(mode: &str) -> bool {
    matches!(mode, "headless" | "ui" | "remote-controlled")
}

fn is_active_job_status(status: &str) -> bool {
    matches!(
        status.to_ascii_uppercase().as_str(),
        "RUNNING" | "PENDING" | "CONFIGURING" | "COMPLETING"
    )
}

fn is_active_task_status(status: &str) -> bool {
    matches!(
        status.to_ascii_uppercase().as_str(),
        "CREATED"
            | "PENDING"
            | "DISPATCHING"
            | "ASSIGNED"
            | "RUNNING"
            | "CONFIGURING"
            | "FROZEN"
            | "WAITING"
    )
}

#[cfg(test)]
mod tests {
    use super::super::{unix_time_ms, BoxFuture, MicroLabUser, UpstreamToken, SESSION_HEADER};
    use super::*;
    use axum::{
        body::{to_bytes, Body},
        http::{Request, StatusCode},
        Router,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tower::ServiceExt;

    const TEST_CLI_TOKEN: &str = "A_valid_cli_token-123";
    const TEST_USER_ID: i64 = 17;

    fn job(id: i64, owner_id: Option<i64>, template_name: &str) -> ActiveJobRecord {
        ActiveJobRecord {
            id,
            job_name: format!("container_{id}"),
            template_name: template_name.to_string(),
            status: "RUNNING".to_string(),
            job_id: Some(format!("900{id}")),
            owner_id,
            project_id: Some(44),
            project_name: Some("Example project".to_string()),
            partition: "proxima".to_string(),
            num_cpus: 8,
            num_gpus: 1,
            memory_gb: 64,
            time_limit: "12:00:00".to_string(),
            ..ActiveJobRecord::default()
        }
    }

    fn task(
        id: i64,
        owner_id: Option<i64>,
        application: Option<&str>,
        mode: Option<&str>,
        status: &str,
    ) -> ActiveTaskRecord {
        ActiveTaskRecord {
            id,
            name: format!("task_{id}"),
            status: status.to_string(),
            slurm_job_id: Some(format!("800{id}")),
            project_id: Some(44),
            owner_id,
            progress: Some(25),
            application: application.map(str::to_string),
            mode: mode.map(str::to_string),
            ..ActiveTaskRecord::default()
        }
    }

    #[test]
    fn session_projection_requires_exact_owner_and_fullmag_template() {
        let jobs = vec![
            job(1, Some(TEST_USER_ID), FULLMAG_TEMPLATE),
            job(2, Some(TEST_USER_ID), "mumax.template"),
            job(3, Some(TEST_USER_ID + 1), FULLMAG_TEMPLATE),
            job(4, None, FULLMAG_TEMPLATE),
            {
                let mut completed = job(5, Some(TEST_USER_ID), FULLMAG_TEMPLATE);
                completed.status = "COMPLETED".to_string();
                completed
            },
        ];

        let sessions = project_sessions(jobs, TEST_USER_ID).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, 1);
        assert_eq!(sessions[0].slurm_job_id.as_deref(), Some("9001"));
        assert_eq!(sessions[0].project_name.as_deref(), Some("Example project"));
    }

    #[tokio::test]
    async fn job_lookup_follows_bounded_active_job_pagination() {
        let first_page = (1..=JOBS_PAGE_SIZE as i64)
            .map(|id| job(id, Some(TEST_USER_ID), FULLMAG_TEMPLATE))
            .collect();
        let pages = vec![
            jobs_page(first_page, 1, JOBS_PAGE_SIZE + 1),
            jobs_page(
                vec![job(
                    JOBS_PAGE_SIZE as i64 + 1,
                    Some(TEST_USER_ID),
                    FULLMAG_TEMPLATE,
                )],
                2,
                JOBS_PAGE_SIZE + 1,
            ),
        ];
        let api = MockWorkspaceApi::new(pages, Vec::new());

        let sessions = collect_active_sessions(&api, "mock-token", TEST_USER_ID)
            .await
            .unwrap();
        assert_eq!(sessions.len(), JOBS_PAGE_SIZE + 1);
        assert_eq!(sessions.last().unwrap().id, JOBS_PAGE_SIZE as i64 + 1);
    }

    #[test]
    fn task_projection_requires_top_level_server_markers_and_owner_match() {
        let tasks = vec![
            task(
                1,
                Some(TEST_USER_ID),
                Some("fullmag"),
                Some("headless"),
                "RUNNING",
            ),
            task(
                2,
                Some(TEST_USER_ID),
                Some("fullmag"),
                Some("ui"),
                "PENDING",
            ),
            task(
                3,
                Some(TEST_USER_ID + 1),
                Some("fullmag"),
                Some("ui"),
                "RUNNING",
            ),
            task(4, Some(TEST_USER_ID), Some("mumax"), Some("ui"), "RUNNING"),
            task(
                5,
                Some(TEST_USER_ID),
                Some("fullmag"),
                Some("ui"),
                "COMPLETED",
            ),
            task(6, Some(TEST_USER_ID), None, None, "RUNNING"),
        ];

        let projected = project_tasks(tasks, TEST_USER_ID);
        assert!(projected.available);
        assert_eq!(projected.tasks.len(), 2);
        assert_eq!(projected.tasks[0].mode, "headless");
        assert_eq!(projected.tasks[1].mode, "ui");
    }

    #[test]
    fn temporary_worker_is_not_an_interactive_session() {
        let mut record = task(1, Some(TEST_USER_ID), Some("fullmag"), Some("headless"), "RUNNING");
        record.temporary_engine = true;
        let projected = project_tasks(vec![record], TEST_USER_ID);
        assert_eq!(projected.tasks[0].mode, "headless");
        assert_eq!(projected.tasks[0].temporary_engine, Some(true));
    }

    #[test]
    fn empty_or_nested_task_markers_do_not_claim_task_support() {
        let nested: ActiveTaskRecord = serde_json::from_value(serde_json::json!({
            "id": 9,
            "name": "nested-marker",
            "status": "RUNNING",
            "owner_id": TEST_USER_ID,
            "slurm_job_id": "9009",
            "project_id": null,
            "progress": null,
            "parameters": {"application": "fullmag", "mode": "headless"}
        }))
        .unwrap();
        let projected = project_tasks(vec![nested], TEST_USER_ID);
        assert!(!projected.available);
        assert!(projected.tasks.is_empty());

        let empty = project_tasks(Vec::new(), TEST_USER_ID);
        assert!(!empty.available);
        assert!(empty.tasks.is_empty());

        let mx3: ActiveTaskRecord = serde_json::from_value(serde_json::json!({
            "id": 10,
            "name": "mumax-source",
            "status": "RUNNING",
            "owner_id": TEST_USER_ID,
            "application": "fullmag",
            "mode": "headless",
            "simulation_file": "/projects/run.MX3"
        }))
        .unwrap();
        assert!(mx3.simulation_file.is_mx3);
        let projected = project_tasks(vec![mx3], TEST_USER_ID);
        assert!(!projected.available);
        assert!(projected.tasks.is_empty());
    }

    struct MockWorkspaceApi {
        jobs: Vec<ActiveJobsPage>,
        tasks: Vec<ActiveTasksPage>,
        inactive_jobs: Option<ActiveJobsPage>,
        inactive_tasks: Option<ActiveTasksPage>,
        job_error: Option<UpstreamError>,
        task_error: Option<UpstreamError>,
        inactive_error: Option<UpstreamError>,
        user: MicroLabUser,
        calls: AtomicUsize,
        inactive_calls: AtomicUsize,
    }

    impl MockWorkspaceApi {
        fn new(jobs: Vec<ActiveJobsPage>, tasks: Vec<ActiveTasksPage>) -> Self {
            Self {
                jobs,
                tasks,
                inactive_jobs: None,
                inactive_tasks: None,
                job_error: None,
                task_error: None,
                inactive_error: None,
                user: MicroLabUser {
                    id: TEST_USER_ID,
                    username: "researcher".to_string(),
                    is_active: true,
                    requires_two_fa_setup: false,
                },
                calls: AtomicUsize::new(0),
                inactive_calls: AtomicUsize::new(0),
            }
        }
    }

    impl MicroLabAuthenticator for MockWorkspaceApi {
        fn cli_login<'a>(
            &'a self,
            _cli_token: &'a str,
        ) -> BoxFuture<'a, Result<UpstreamToken, UpstreamError>> {
            Box::pin(async move {
                Ok(UpstreamToken {
                    access_token: "mock-workspace-token".to_string(),
                    expires_at_ms: unix_time_ms() + 60_000,
                })
            })
        }

        fn current_user<'a>(
            &'a self,
            _access_token: &'a str,
        ) -> BoxFuture<'a, Result<MicroLabUser, UpstreamError>> {
            Box::pin(async move {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok(self.user.clone())
            })
        }

        fn active_jobs_page<'a>(
            &'a self,
            _access_token: &'a str,
            skip: usize,
            limit: usize,
        ) -> BoxFuture<'a, Result<ActiveJobsPage, UpstreamError>> {
            Box::pin(async move {
                if let Some(error) = self.job_error {
                    return Err(error);
                }
                self.jobs
                    .get(skip / limit)
                    .cloned()
                    .ok_or(UpstreamError::InvalidResponse)
            })
        }

        fn active_tasks_page<'a>(
            &'a self,
            _access_token: &'a str,
            page: usize,
            _page_size: usize,
        ) -> BoxFuture<'a, Result<ActiveTasksPage, UpstreamError>> {
            Box::pin(async move {
                if let Some(error) = self.task_error {
                    return Err(error);
                }
                self.tasks
                    .get(page.saturating_sub(1))
                    .cloned()
                    .ok_or(UpstreamError::InvalidResponse)
            })
        }

        fn inactive_jobs_page<'a>(
            &'a self,
            _access_token: &'a str,
            _skip: usize,
            _limit: usize,
        ) -> BoxFuture<'a, Result<ActiveJobsPage, UpstreamError>> {
            Box::pin(async move {
                self.inactive_calls.fetch_add(1, Ordering::SeqCst);
                if let Some(error) = self.inactive_error {
                    return Err(error);
                }
                self.inactive_jobs
                    .clone()
                    .ok_or(UpstreamError::Unavailable)
            })
        }

        fn inactive_tasks_page<'a>(
            &'a self,
            _access_token: &'a str,
            _page: usize,
            _page_size: usize,
        ) -> BoxFuture<'a, Result<ActiveTasksPage, UpstreamError>> {
            Box::pin(async move {
                self.inactive_calls.fetch_add(1, Ordering::SeqCst);
                if let Some(error) = self.inactive_error {
                    return Err(error);
                }
                self.inactive_tasks
                    .clone()
                    .ok_or(UpstreamError::Unavailable)
            })
        }
    }

    fn jobs_page(items: Vec<ActiveJobRecord>, page: usize, total_items: usize) -> ActiveJobsPage {
        let total_pages = (total_items / JOBS_PAGE_SIZE
            + if total_items % JOBS_PAGE_SIZE != 0 {
                1
            } else {
                0
            })
        .max(1);
        ActiveJobsPage {
            items,
            pagination: JobPagination {
                page,
                limit: JOBS_PAGE_SIZE,
                total_items,
                total_pages,
                has_next: page < total_pages,
                has_previous: page > 1,
            },
        }
    }

    fn tasks_page(items: Vec<ActiveTaskRecord>, page: usize, total: usize) -> ActiveTasksPage {
        ActiveTasksPage {
            items,
            total,
            page,
            page_size: TASKS_PAGE_SIZE,
        }
    }

    #[tokio::test]
    async fn only_a_confirmed_empty_task_page_can_report_zero_without_task_markers() {
        for (page, total, available) in [(1, 0, true), (2, 0, false), (1, 1, false)] {
            let api = MockWorkspaceApi::new(
                vec![jobs_page(Vec::new(), 1, 0)],
                vec![tasks_page(Vec::new(), page, total)],
            );
            let sessions = Arc::new(MicroLabSessions::with_authenticator(Arc::new(api)));
            let login = sessions.create(TEST_CLI_TOKEN).await.unwrap();
            let resource = build_workspace(&sessions, &login.session_handle)
                .await
                .unwrap();
            assert!(resource.tasks.is_empty());
            assert_eq!(
                resource.tasks_available, available,
                "page {page}, total {total}"
            );
        }
    }

    #[tokio::test]
    async fn workspace_keeps_sessions_when_task_api_fails() {
        let mut api = MockWorkspaceApi::new(
            vec![jobs_page(
                vec![job(1, Some(TEST_USER_ID), FULLMAG_TEMPLATE)],
                1,
                1,
            )],
            Vec::new(),
        );
        api.task_error = Some(UpstreamError::Unavailable);
        let sessions = Arc::new(MicroLabSessions::with_authenticator(Arc::new(api)));
        let login = sessions.create(TEST_CLI_TOKEN).await.unwrap();

        let resource = build_workspace(&sessions, &login.session_handle)
            .await
            .unwrap();
        assert_eq!(resource.sessions.len(), 1);
        assert!(resource.tasks.is_empty());
        assert!(!resource.tasks_available);
    }

    #[tokio::test]
    async fn unauthorized_task_lookup_expires_and_removes_the_local_session() {
        let mut api = MockWorkspaceApi::new(
            vec![jobs_page(
                vec![job(1, Some(TEST_USER_ID), FULLMAG_TEMPLATE)],
                1,
                1,
            )],
            Vec::new(),
        );
        api.task_error = Some(UpstreamError::InvalidCredentials);
        let sessions = MicroLabSessions::with_authenticator(Arc::new(api));
        let login = sessions.create(TEST_CLI_TOKEN).await.unwrap();

        let error = build_workspace(&sessions, &login.session_handle)
            .await
            .err()
            .expect("task endpoint unauthorized response should expire the session");
        assert_eq!(error.status, StatusCode::UNAUTHORIZED);
        assert_eq!(error.code.as_deref(), Some("microlab_session_expired"));
        assert!(sessions.registry.lock().unwrap().entries.is_empty());
    }

    #[tokio::test]
    async fn unauthorized_job_lookup_expires_and_removes_the_local_session() {
        let mut api = MockWorkspaceApi::new(Vec::new(), Vec::new());
        api.job_error = Some(UpstreamError::InvalidCredentials);
        let sessions = MicroLabSessions::with_authenticator(Arc::new(api));
        let login = sessions.create(TEST_CLI_TOKEN).await.unwrap();

        let error = build_workspace(&sessions, &login.session_handle)
            .await
            .err()
            .expect("jobs endpoint unauthorized response should expire the session");
        assert_eq!(error.status, StatusCode::UNAUTHORIZED);
        assert_eq!(error.code.as_deref(), Some("microlab_session_expired"));
        assert!(sessions.registry.lock().unwrap().entries.is_empty());
    }

    #[tokio::test]
    async fn forbidden_job_lookup_returns_static_access_denied_error() {
        let mut api = MockWorkspaceApi::new(Vec::new(), Vec::new());
        api.job_error = Some(UpstreamError::AccessDenied);
        let sessions = MicroLabSessions::with_authenticator(Arc::new(api));
        let login = sessions.create(TEST_CLI_TOKEN).await.unwrap();

        let error = build_workspace(&sessions, &login.session_handle)
            .await
            .err()
            .expect("jobs endpoint forbidden response should fail workspace lookup");
        assert_eq!(error.status, StatusCode::FORBIDDEN);
        assert_eq!(error.code.as_deref(), Some("microlab_access_denied"));
    }

    #[tokio::test]
    async fn forbidden_task_lookup_only_disables_task_listing() {
        let mut api = MockWorkspaceApi::new(
            vec![jobs_page(
                vec![job(1, Some(TEST_USER_ID), FULLMAG_TEMPLATE)],
                1,
                1,
            )],
            Vec::new(),
        );
        api.task_error = Some(UpstreamError::AccessDenied);
        let sessions = Arc::new(MicroLabSessions::with_authenticator(Arc::new(api)));
        let login = sessions.create(TEST_CLI_TOKEN).await.unwrap();

        let resource = build_workspace(&sessions, &login.session_handle)
            .await
            .unwrap();
        assert_eq!(resource.sessions.len(), 1);
        assert!(resource.tasks.is_empty());
        assert!(!resource.tasks_available);
        assert_eq!(sessions.registry.lock().unwrap().entries.len(), 1);
    }

    #[tokio::test]
    async fn workspace_returns_server_attributed_fullmag_tasks_without_sensitive_fields() {
        let api = MockWorkspaceApi::new(
            vec![jobs_page(
                vec![job(1, Some(TEST_USER_ID), FULLMAG_TEMPLATE)],
                1,
                1,
            )],
            vec![tasks_page(
                vec![
                    task(
                        10,
                        Some(TEST_USER_ID),
                        Some("fullmag"),
                        Some("headless"),
                        "RUNNING",
                    ),
                    task(
                        11,
                        Some(TEST_USER_ID + 1),
                        Some("fullmag"),
                        Some("ui"),
                        "RUNNING",
                    ),
                    task(12, Some(TEST_USER_ID), Some("mumax"), Some("ui"), "RUNNING"),
                ],
                1,
                3,
            )],
        );
        let sessions = Arc::new(MicroLabSessions::with_authenticator(Arc::new(api)));
        let login = sessions.create(TEST_CLI_TOKEN).await.unwrap();
        let resource = build_workspace(&sessions, &login.session_handle)
            .await
            .unwrap();

        assert_eq!(resource.sessions.len(), 1);
        assert!(resource.tasks_available);
        assert_eq!(resource.tasks.len(), 1);
        assert_eq!(resource.tasks[0].id, 10);
        let serialized = serde_json::to_string(&resource).unwrap();
        for forbidden in ["mock-workspace-token", "script", "tunnels", "parameters"] {
            assert!(!serialized.contains(forbidden));
        }
    }

    #[tokio::test]
    async fn workspace_route_serializes_the_public_contract_and_no_store_header() {
        let api = MockWorkspaceApi::new(
            vec![jobs_page(Vec::new(), 1, 0)],
            vec![tasks_page(Vec::new(), 1, 0)],
        );
        let sessions = Arc::new(MicroLabSessions::with_authenticator(Arc::new(api)));
        let login = sessions.create(TEST_CLI_TOKEN).await.unwrap();
        let app = Router::new().route("/workspace", routes_with_sessions(sessions));
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/workspace")
                    .header(SESSION_HEADER, &login.session_handle)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let body = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(value["sessions"].is_array());
        assert!(value["tasks"].is_array());
        assert_eq!(value["tasks_available"], true);
        assert!(value["history_sessions"].is_array());
        assert!(value["history_tasks"].is_array());
        assert!(value["fetched_at_ms"].as_u64().unwrap() > 0);
        assert_eq!(value.as_object().unwrap().len(), 6);
    }

    #[tokio::test]
    async fn login_and_workspace_routes_share_one_session_registry() {
        const LOGIN_PATH: &str = "/session";
        const WORKSPACE_PATH: &str = "/workspace";
        let api = MockWorkspaceApi::new(
            vec![jobs_page(Vec::new(), 1, 0)],
            vec![tasks_page(Vec::new(), 1, 0)],
        );
        let sessions = Arc::new(MicroLabSessions::with_authenticator(Arc::new(api)));
        let app = Router::new()
            .route(
                LOGIN_PATH,
                super::super::routes_with_sessions(sessions.clone()),
            )
            .route(WORKSPACE_PATH, routes_with_sessions(sessions));

        let login = app
            .clone()
            .oneshot(
                Request::post(LOGIN_PATH)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({"cli_token": TEST_CLI_TOKEN}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(login.status(), StatusCode::OK);
        assert_eq!(login.headers()[header::CACHE_CONTROL], "no-store");
        let login_body = to_bytes(login.into_body(), 2048).await.unwrap();
        let login_json: serde_json::Value = serde_json::from_slice(&login_body).unwrap();
        let session_handle = login_json["session_handle"].as_str().unwrap();

        let workspace = app
            .oneshot(
                Request::get(WORKSPACE_PATH)
                    .header(super::super::SESSION_HEADER, session_handle)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(workspace.status(), StatusCode::OK);
        assert_eq!(workspace.headers()[header::CACHE_CONTROL], "no-store");
    }

    #[tokio::test]
    async fn history_parses_iso_and_epoch_timestamps_errors_and_caches_for_45_seconds() {
        let completed_job: ActiveJobRecord = serde_json::from_value(serde_json::json!({
            "id": 201,
            "job_name": "interactive-gpu-run",
            "template_name": FULLMAG_TEMPLATE,
            "status": "FAILED",
            "job_id": "990201",
            "owner_id": TEST_USER_ID,
            "project_id": 44,
            "project_name": "Spinwave sweep",
            "partition": "proxima",
            "num_cpus": 8,
            "num_gpus": 1,
            "memory_gb": 64,
            "time_limit": "04:00:00",
            "access_url": "https://workloads.amucontainers.orion.zfns.eu.org/@researcher/job-201?token=secret#frag",
            "created_at": "2026-12-15T10:00:00Z",
            "started_at": 1797328860,
            "ended_at": 1797332400000_u64,
            "state_reason": "OutOfMemory",
            "error_message": "Job exceeded 64G cgroup memory limit with Bearer super_secret_jwt_123"
        }))
        .unwrap();

        let failed_task: ActiveTaskRecord = serde_json::from_value(serde_json::json!({
            "id": 301,
            "name": "eigensolve_field_45mT",
            "status": "FAILED",
            "slurm_job_id": "880301",
            "project_id": 44,
            "owner_id": TEST_USER_ID,
            "application": "fullmag",
            "mode": "headless",
            "simulation_file": "/projects/44/sweeps/field_45mT.py",
            "partition": "proxima-cpu",
            "num_cpus": 16,
            "memory_gb": 32,
            "time_limit": "02:00:00",
            "created_at": "2026-12-15 11:00:00.250",
            "started_at": "2026-12-15T11:01:00+00:00",
            "ended_at_ms": 1797336120000_u64,
            "exit_code": 1,
            "state_reason": "NonZeroExitCode",
            "error_summary": "RuntimeError: singular matrix in eigensolve",
            "traceback": "Traceback (most recent call last):\n  File \"field_45mT.py\", line 42\nRuntimeError: singular matrix"
        }))
        .unwrap();

        let foreign_task = task(
            302,
            Some(TEST_USER_ID + 1),
            Some("fullmag"),
            Some("headless"),
            "COMPLETED",
        );

        let mut api = MockWorkspaceApi::new(
            vec![jobs_page(Vec::new(), 1, 0)],
            vec![tasks_page(Vec::new(), 1, 0)],
        );
        api.inactive_jobs = Some(jobs_page(vec![completed_job], 1, 1));
        api.inactive_tasks = Some(tasks_page(vec![failed_task, foreign_task], 1, 2));
        let api = Arc::new(api);
        let sessions = Arc::new(MicroLabSessions::with_authenticator(api.clone()));
        let login = sessions.create(TEST_CLI_TOKEN).await.unwrap();

        let first = build_workspace(&sessions, &login.session_handle)
            .await
            .unwrap();
        assert_eq!(first.history_sessions.len(), 1);
        let hs = &first.history_sessions[0];
        assert_eq!(hs.id, 201);
        assert_eq!(hs.template_name, FULLMAG_TEMPLATE);
        assert_eq!(
            hs.access_url.as_deref(),
            Some("https://workloads.amucontainers.orion.zfns.eu.org/@researcher/job-201")
        );
        assert_eq!(hs.created_at_ms, Some(1_797_328_800_000));
        assert_eq!(hs.started_at_ms, Some(1_797_328_860_000));
        assert_eq!(hs.ended_at_ms, Some(1_797_332_400_000));
        assert_eq!(hs.state_reason.as_deref(), Some("OutOfMemory"));
        assert!(hs
            .error_summary
            .as_deref()
            .unwrap()
            .contains("Bearer [REDACTED]"));
        assert!(!hs
            .error_summary
            .as_deref()
            .unwrap()
            .contains("super_secret_jwt_123"));

        assert_eq!(first.history_tasks.len(), 1);
        let ht = &first.history_tasks[0];
        assert_eq!(ht.id, 301);
        assert_eq!(ht.exit_code, Some(1));
        assert_eq!(ht.partition.as_deref(), Some("proxima-cpu"));
        assert_eq!(ht.num_cpus, Some(16));
        assert_eq!(ht.memory_gb, Some(32));
        assert_eq!(ht.script_path.as_deref(), Some("sweeps/field_45mT.py"));
        assert_eq!(ht.state_reason.as_deref(), Some("NonZeroExitCode"));
        assert!(ht
            .error_details
            .as_deref()
            .unwrap()
            .contains("RuntimeError: singular matrix"));
        assert_eq!(api.inactive_calls.load(Ordering::SeqCst), 2);

        // Second poll within 45s hits in-memory history cache without extra upstream history calls.
        let second = build_workspace(&sessions, &login.session_handle)
            .await
            .unwrap();
        assert_eq!(second.history_sessions.len(), 1);
        assert_eq!(second.history_tasks.len(), 1);
        assert_eq!(api.inactive_calls.load(Ordering::SeqCst), 2);

        // Explicit cache invalidation (e.g. after cancel) refreshes upstream immediately.
        sessions.invalidate_history_cache(TEST_USER_ID);
        let _third = build_workspace(&sessions, &login.session_handle)
            .await
            .unwrap();
        assert_eq!(api.inactive_calls.load(Ordering::SeqCst), 4);
    }
}
