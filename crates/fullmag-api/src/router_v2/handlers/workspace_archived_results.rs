//! The host's result archive is read and restored by a WSL-local broker. The
//! backend sees only metadata and verified result folders in its workspace.

use axum::extract::Path as AxumPath;
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use crate::error::ApiError;
use crate::schemas::workspace_items::{
    WorkspaceAddRequest, WorkspaceArchivedResult, WorkspaceArchivedResultList, WorkspaceItem,
    WorkspaceItemKind,
};

const LIST_TIMEOUT: Duration = Duration::from_secs(8);
const RESTORE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const CACHE_DIRECTORY: &str = "archive-restores";
#[cfg(unix)]
const SOCKET_NAME: &str = ".fullmag-result-archive.sock";
#[cfg(unix)]
const MAX_RESPONSE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct BrokerReply {
    ok: bool,
    entries: Option<Vec<WorkspaceArchivedResult>>,
    path: Option<String>,
    kind: Option<String>,
    message: Option<String>,
}

impl BrokerReply {
    fn require_success(self) -> Result<Self, ApiError> {
        if self.ok {
            return Ok(self);
        }
        let message = self
            .message
            .unwrap_or_else(|| "The archive operation failed.".into());
        Err(match self.kind.as_deref() {
            Some("not_found") => {
                ApiError::not_found_with_code("archived_result_not_found", message)
            }
            Some("unavailable") => archive_unavailable(message),
            Some("busy") => ApiError::too_many_requests_with_code("result_archive_busy", message),
            Some("invalid_archive") => {
                ApiError::conflict_with_code("result_archive_invalid", message)
            }
            _ => ApiError::internal(message),
        })
    }
}

fn archive_unavailable(message: impl Into<String>) -> ApiError {
    ApiError::with_status_and_code(
        StatusCode::SERVICE_UNAVAILABLE,
        "result_archive_unavailable",
        message,
    )
}

fn workspace_database() -> Result<PathBuf, ApiError> {
    fullmag_workspace::default_database_path().map_err(|error| {
        ApiError::internal(format!(
            "cannot resolve the Fullmag workspace directory: {error}"
        ))
    })
}

fn workspace_root(db: &Path) -> Result<&Path, ApiError> {
    db.parent()
        .filter(|root| root.is_absolute())
        .ok_or_else(|| ApiError::internal("the Fullmag workspace directory is not absolute"))
}

fn valid_archive_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[cfg(unix)]
async fn exchange(
    workspace: &Path,
    request: serde_json::Value,
    timeout: Duration,
) -> Result<Option<BrokerReply>, ApiError> {
    use std::io::ErrorKind;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::UnixStream;

    tokio::time::timeout(timeout, async {
        let mut stream = match UnixStream::connect(workspace.join(SOCKET_NAME)).await {
            Ok(stream) => stream,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => {
                return Err(archive_unavailable(
                    "The WSL result archive service is unavailable.",
                ))
            }
        };
        let mut bytes = serde_json::to_vec(&request)
            .map_err(|_| ApiError::internal("cannot encode an archive request"))?;
        bytes.push(b'\n');
        stream
            .write_all(&bytes)
            .await
            .map_err(|_| archive_unavailable("The WSL result archive service disconnected."))?;
        stream
            .shutdown()
            .await
            .map_err(|_| archive_unavailable("The WSL result archive service disconnected."))?;

        let mut response = Vec::new();
        stream
            .take(MAX_RESPONSE_BYTES + 1)
            .read_to_end(&mut response)
            .await
            .map_err(|_| archive_unavailable("Could not read the WSL result archive response."))?;
        if response.len() as u64 > MAX_RESPONSE_BYTES {
            return Err(ApiError::internal(
                "the WSL result archive response exceeds its size limit",
            ));
        }
        let reply: BrokerReply = serde_json::from_slice(&response)
            .map_err(|_| ApiError::internal("the WSL result archive response is invalid"))?;
        Ok(Some(reply))
    })
    .await
    .map_err(|_| archive_unavailable("The WSL result archive did not respond in time."))?
}

#[cfg(not(unix))]
async fn exchange(
    _workspace: &Path,
    _request: serde_json::Value,
    _timeout: Duration,
) -> Result<Option<BrokerReply>, ApiError> {
    Ok(None)
}

fn restored_folder(root: &Path, id: &str, relative: &str) -> Result<PathBuf, ApiError> {
    let path = Path::new(relative);
    let prefix = PathBuf::from(CACHE_DIRECTORY).join(id);
    if path == prefix
        || !path.starts_with(&prefix)
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(ApiError::internal(
            "the archive service returned an invalid result path",
        ));
    }
    let root = root.canonicalize()?;
    let folder = root.join(path);
    if folder.canonicalize()? != folder || !folder.is_dir() {
        return Err(ApiError::internal(
            "the restored result is outside its workspace folder",
        ));
    }
    Ok(folder)
}

#[utoipa::path(
    get,
    path = "/v2/workspace/archived-results",
    responses(
        (status = 200, description = "Indexed archive metadata without restoring data", body = WorkspaceArchivedResultList),
        (status = 503, description = "The configured WSL archive service is unavailable"),
    ),
    tag = "workspace_items"
)]
pub async fn list_archived_results() -> Result<Json<WorkspaceArchivedResultList>, ApiError> {
    let db = workspace_database()?;
    let mut entries = match exchange(
        workspace_root(&db)?,
        serde_json::json!({"op": "list"}),
        LIST_TIMEOUT,
    )
    .await?
    {
        None => Vec::new(),
        Some(reply) => reply.require_success()?.entries.ok_or_else(|| {
            ApiError::internal("the archive index response is missing its entries")
        })?,
    };
    if entries.iter().any(|entry| !valid_archive_id(&entry.id)) {
        return Err(ApiError::internal(
            "the archive index contains an invalid entry id",
        ));
    }
    entries.sort_by(|a, b| {
        b.completed_at
            .cmp(&a.completed_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(Json(WorkspaceArchivedResultList { entries }))
}

#[utoipa::path(
    post,
    path = "/v2/workspace/archived-results/{id}/restore",
    params(("id" = String, Path, description = "Opaque archive id from the workspace archive index")),
    responses(
        (status = 200, description = "Restored result registered as an ordinary workspace item", body = WorkspaceItem),
        (status = 400, description = "Invalid archive id"),
        (status = 404, description = "Archive id is unknown"),
        (status = 409, description = "Archive integrity or workspace registration conflict"),
        (status = 429, description = "An archive restore is already in progress"),
        (status = 503, description = "The archive share or WSL archive service is unavailable"),
    ),
    tag = "workspace_items"
)]
pub async fn restore_archived_result(
    AxumPath(id): AxumPath<String>,
) -> Result<Json<WorkspaceItem>, ApiError> {
    if !valid_archive_id(&id) {
        return Err(ApiError::bad_request("invalid archive id"));
    }
    let db = workspace_database()?;
    let reply = exchange(
        workspace_root(&db)?,
        serde_json::json!({"op": "restore", "id": id}),
        RESTORE_TIMEOUT,
    )
    .await?
    .ok_or_else(|| archive_unavailable("The WSL result archive service is not configured."))?
    .require_success()?;
    let relative = reply
        .path
        .ok_or_else(|| ApiError::internal("the archive response is missing its restored path"))?;
    tokio::task::spawn_blocking(move || {
        let folder = restored_folder(workspace_root(&db)?, &id, &relative)?;
        let path = folder
            .into_os_string()
            .into_string()
            .map_err(|_| ApiError::internal("the restored result path is not UTF-8"))?;
        super::workspace_items::add_item_at(
            &db,
            &WorkspaceAddRequest {
                path,
                kind: Some(WorkspaceItemKind::Result),
            },
        )
        .map(Json)
    })
    .await
    .map_err(|_| ApiError::internal("workspace archive registration task failed"))?
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn only_a_real_directory_under_the_requested_archive_can_be_registered() {
        let root = tempfile::tempdir().unwrap();
        let id = "a".repeat(64);
        let relative = format!("archive-restores/{id}/sample.zarr/run");
        let folder = root.path().join(&relative);
        std::fs::create_dir_all(&folder).unwrap();
        assert_eq!(
            restored_folder(root.path(), &id, &relative).unwrap(),
            folder.canonicalize().unwrap()
        );
        assert!(restored_folder(root.path(), &"b".repeat(64), &relative).is_err());
        assert!(restored_folder(root.path(), &id, &format!("{relative}/../run")).is_err());
        let alias = folder.with_file_name("alias");
        std::os::unix::fs::symlink(&folder, alias).unwrap();
        assert!(restored_folder(root.path(), &id, &relative.replace("/run", "/alias")).is_err());
    }

    #[tokio::test]
    async fn listing_sends_only_a_metadata_request_and_supports_hosts_without_a_broker() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::UnixListener;

        let root = tempfile::tempdir().unwrap();
        let request = serde_json::json!({"op": "list"});
        assert!(exchange(root.path(), request.clone(), LIST_TIMEOUT)
            .await
            .unwrap()
            .is_none());
        let listener = UnixListener::bind(root.path().join(SOCKET_NAME)).unwrap();
        let server = tokio::spawn(async move {
            let (mut client, _) = listener.accept().await.unwrap();
            let mut query = Vec::new();
            client.read_to_end(&mut query).await.unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&query).unwrap(),
                serde_json::json!({"op": "list"})
            );
            client
                .write_all(b"{\"ok\":true,\"entries\":[]}\n")
                .await
                .unwrap();
        });
        let response = exchange(root.path(), request, LIST_TIMEOUT)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(response.entries.unwrap().len(), 0);
        server.await.unwrap();
    }
}
