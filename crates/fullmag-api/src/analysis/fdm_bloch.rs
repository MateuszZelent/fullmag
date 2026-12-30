//! Supervised, session-independent CPU analysis. Only completed output directories
//! become addressable. Cancellation and publication share one linearization point.
mod storage;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use crate::{
    error::ApiError,
    router_v2::handlers::analysis::sessionless_data::canonicalize_host_path_with_policy,
    schemas::fdm_bloch::*,
    script::{run_python_helper_with_progress_cancellable, PythonHelperProgress},
    types::{AppState, PythonHelperCancelHandle},
};

pub(crate) use storage::{read_mode, read_result};
use storage::Pending;

impl FdmBlochRequest {
    fn sample_count(&self) -> Result<usize, ApiError> {
        let segments = match self.route {
            FdmBlochRoute::G => 0,
            FdmBlochRoute::Gx | FdmBlochRoute::Gy => 1,
            FdmBlochRoute::Gxmg => 3,
            FdmBlochRoute::Gxmyg => 4,
        };
        if !(1..=16).contains(&self.intervals) || !(1..=32).contains(&self.count) {
            return Err(ApiError::bad_request("Expected 1–16 intervals and 1–32 modes"));
        }
        let samples = 1 + segments * self.intervals;
        if samples * self.count > 256 {
            return Err(ApiError::bad_request("The path exceeds the 256-mode budget"));
        }
        Ok(samples as usize)
    }
}

pub(crate) fn validate_job_id(id: &str) -> Result<(), ApiError> {
    if id.len() != 32 || !id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(ApiError::bad_request("Invalid Bloch job identifier"));
    }
    Ok(())
}

pub(crate) fn output_root(state: &AppState) -> PathBuf {
    let policy = &state.data_root_policy;
    if policy.is_locked() || policy.server_mode().is_remote() {
        policy.primary_data_root().to_owned()
    } else {
        policy.workspace_state_dir().to_owned()
    }
}

// The worker reads children of a directory store. Checking just the canonical
// store itself would permit a symlinked field or metadata file to leave the jail.
fn check_input_tree(root: &Path) -> Result<(), ApiError> {
    let mut pending = vec![root.to_owned()];
    let mut entries = 0;
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir)? {
            entries += 1;
            if entries > 65_536 {
                return Err(ApiError::bad_request("Equilibrium bundle has too many entries"));
            }
            let path = entry?.path();
            let meta = fs::symlink_metadata(&path)?;
            if crate::data_root::is_symlink_or_reparse(&meta) || !(meta.is_dir() || meta.is_file()) {
                return Err(ApiError::with_status_and_code(
                    axum::http::StatusCode::FORBIDDEN,
                    "invalid_bloch_source",
                    "Equilibrium bundles must contain only regular files and directories",
                ));
            }
            if meta.is_dir() {
                pending.push(path);
            }
        }
    }
    Ok(())
}

#[derive(Debug, Default)]
struct Jobs {
    active: Option<(FdmBlochJob, PythonHelperCancelHandle)>,
    // Completed results are recovered directly from persistent storage.
    recent_errors: VecDeque<FdmBlochJob>,
}

#[derive(Debug, Default)]
pub struct FdmBlochJobs(Mutex<Jobs>);

impl FdmBlochJobs {
    fn reserve(&self) -> Result<(FdmBlochJob, PythonHelperCancelHandle), ApiError> {
        let mut jobs = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if jobs.active.is_some() {
            return Err(ApiError::too_many_requests_with_code(
                "fdm_bloch_busy",
                "A Bloch analysis is already running. Wait for the worker to finish.",
            ));
        }
        let entry = (
            FdmBlochJob {
                job_id: uuid::Uuid::new_v4().simple().to_string(),
                state: FdmBlochState::Running,
                message: "Starting CPU FP64 Bloch analysis".into(),
                result: None,
            },
            PythonHelperCancelHandle::new(),
        );
        jobs.active = Some(entry.clone());
        Ok(entry)
    }

    pub(crate) fn transient(&self, id: &str, cancel: bool) -> Option<FdmBlochJob> {
        let mut jobs = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((job, handle)) = jobs.active.as_mut().filter(|(job, _)| job.job_id == id) {
            if cancel {
                handle.request_cancel();
                job.state = FdmBlochState::Cancelled;
                job.message = "Bloch analysis cancelled".into();
            }
            return Some(job.clone());
        }
        jobs.recent_errors.iter().find(|job| job.job_id == id).cloned()
    }

    fn progress(&self, id: &str, update: PythonHelperProgress) {
        let mut jobs = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((job, _)) = &mut jobs.active {
            if job.job_id == id && job.state == FdmBlochState::Running {
                job.message = update.message;
            }
        }
    }

    fn finish(&self, id: &str, outcome: Result<Pending, ApiError>) {
        let mut jobs = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if !jobs.active.as_ref().is_some_and(|(job, _)| job.job_id == id) {
            return;
        }
        let (mut job, _) = jobs.active.take().expect("checked job");
        if job.state != FdmBlochState::Cancelled {
            match outcome.and_then(|pending| pending.publish(id)) {
                Ok(()) => return,
                Err(error) => {
                    job.state = FdmBlochState::Failed;
                    job.message = error.message.chars().take(1024).collect();
                }
            }
        }
        jobs.recent_errors.push_front(job);
        jobs.recent_errors.truncate(64);
    }
}

pub(crate) async fn submit(
    state: &AppState,
    mut request: FdmBlochRequest,
) -> Result<FdmBlochJob, ApiError> {
    request.sample_count()?;
    let policy = state.data_root_policy.clone();
    let submit_root = state.submit_store_root.clone();
    // The local API may resolve the original receipt behind a UI publication.
    // A remote or locked API only accepts self-contained artifacts.
    let project_runs = if policy.is_locked() || policy.server_mode().is_remote() {
        None
    } else {
        submit_root.as_ref().map(|root| root.join("runs"))
    };
    let root = output_root(state);
    let (request, pending) = tokio::task::spawn_blocking(move || {
        let path = canonicalize_host_path_with_policy(
            &request.path, true, &policy, None, submit_root.as_deref(),
        )?;
        if path.extension().and_then(|ext| ext.to_str()) != Some("zarr") {
            return Err(ApiError::bad_request("Select an equilibrium .zarr directory"));
        }
        check_input_tree(&path)?;
        request.path = path.to_str().ok_or_else(|| ApiError::bad_request("Invalid path encoding"))?.into();
        let pending = Pending::new(&root, &request)?;
        Ok::<_, ApiError>((request, pending))
    })
    .await
    .map_err(|error| ApiError::internal(format!("Bloch input task failed: {error}")))??;

    let jobs = state.fdm_bloch_jobs.clone();
    let repo = state.repo_root.clone();
    let (job, cancel) = jobs.reserve()?;
    let id = job.job_id.clone();
    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let updates = jobs.clone();
    let update_id = id.clone();
    tokio::spawn(async move {
        while let Some(update) = rx.recv().await {
            updates.progress(&update_id, update);
        }
    });
    let worker_cancel = cancel.clone();
    let mut task = tokio::task::spawn_blocking(move || {
        let mut args = vec![
            "-m".to_owned(),
            "fullmag.analysis.fdm_bloch".to_owned(),
            pending.request_path().to_string_lossy().into_owned(),
            pending.output().to_string_lossy().into_owned(),
        ];
        if let Some(root) = project_runs {
            args.push(root.to_string_lossy().into_owned());
        }
        let output = run_python_helper_with_progress_cancellable(&repo, &args, &tx, &worker_cancel)?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let detail = stderr.lines().rev()
                .find(|line| !line.trim().is_empty() && !line.starts_with("[fullmag-progress]"))
                .unwrap_or("Bloch analysis worker failed");
            return Err(ApiError::unprocessable(detail));
        }
        pending.check(&request)?;
        Ok(pending)
    });
    tokio::spawn(async move {
        let outcome = match tokio::time::timeout(Duration::from_secs(24 * 3600), &mut task).await {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(error)) => Err(ApiError::internal(format!("Bloch worker failed: {error}"))),
            Err(_) => {
                cancel.request_cancel();
                let _ = task.await;
                Err(ApiError::internal("Bloch analysis exceeded the 24-hour time limit"))
            }
        };
        let _ = tokio::task::spawn_blocking(move || jobs.finish(&id, outcome)).await;
    });
    Ok(job)
}
