//! Explicit reservation lifecycle. A pending queue item, a granted tunnel and a
//! verified temporary worker are separate states. Never cache bearer grants.
use super::*;

fn upstream(error: String) -> ApiError {
    ApiError::with_status_and_code(
        StatusCode::BAD_GATEWAY,
        "remote_engine_worker_unavailable",
        workspace::redact_and_truncate(Some(error), 384)
            .unwrap_or_else(|| "Unable to contact PCSS.".into()),
    )
}

pub(super) fn active_run(guard: &CoordinatorInner, id: &str) -> bool {
    guard.runs.values().any(|entry| {
        entry.reservation_id.as_deref() == Some(id)
            && (entry
                .inner
                .lock()
                .map(|run| !run.status.is_terminal())
                .unwrap_or(true)
                || entry
                    .attempts
                    .lock()
                    .map(|attempts| !attempts.is_empty())
                    .unwrap_or(true))
    })
}

impl HybridEngineCoordinator {
    pub(super) async fn probe_worker(
        &self,
        grant: &WorkerGrant,
        device: RequestedDevice,
    ) -> Result<serde_json::Value, String> {
        let response = self
            .driver
            .worker_http_client()?
            .get(format!("{}/healthz", grant.base_url.trim_end_matches('/')))
            .bearer_auth(&grant.token)
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|_| "PCSS tunnel did not reach the temporary worker.".to_string())?;
        if response.status() != StatusCode::OK {
            return Err(format!(
                "PCSS health check returned HTTP {}.",
                response.status()
            ));
        }
        let doc = response
            .json::<serde_json::Value>()
            .await
            .map_err(|_| "Invalid worker health response.".to_owned())?;
        if doc["ok"] != true
            || doc["engine_protocol"] != 1
            || !matches!(doc["device"].as_str(), Some("cpu" | "gpu"))
        {
            return Err("The selected MicroLab worker does not support temporary compute protocol v1. Check the template and image.".into());
        }
        if device != RequestedDevice::Auto && doc["device"] != device.as_str() {
            return Err(format!(
                "PCSS worker does not provide the requested {} profile.",
                device.as_str()
            ));
        }
        Ok(doc)
    }

    async fn ready_worker(
        &self,
        token: &str,
        username: &str,
        task: u64,
        device: RequestedDevice,
    ) -> Result<Option<serde_json::Value>, String> {
        let grant = self.driver.connect_worker(token, username, task).await?;
        if !grant.ready {
            return Ok(None);
        }
        if !self
            .driver
            .validate_worker_url(&grant.base_url, username, task)
        {
            return Err("Worker does not match the reserved PCSS task.".into());
        }
        Ok(Some(self.probe_worker(&grant, device).await?))
    }

    pub(super) async fn monitor_reservation_startup(
        self: Arc<Self>,
        id: String,
        task: u64,
        owner: i64,
        username: String,
        handle: String,
        mut token: String,
    ) {
        let mut failure = "Timed out waiting for a PCSS allocation.".to_string();
        let mut errors = 0;
        for _ in 0..self.timings.max_connect_polls {
            let device = self.inner.lock().ok().and_then(|guard| {
                guard
                    .reservations
                    .get(&id)
                    .filter(|r| r.status == ReservationStatus::Provisioning)
                    .map(|r| r.requested_device)
            });
            let Some(device) = device else {
                return;
            };
            match self
                .sessions
                .ensure_fresh_access_token(&handle, &token)
                .await
            {
                Ok(fresh) => token = fresh,
                Err(_) => {
                    // A client logout does not cancel the underlying task.
                    if let Ok(mut guard) = self.inner.lock() {
                        if let Some(lease) = guard
                            .reservations
                            .get_mut(&id)
                            .filter(|r| r.status == ReservationStatus::Provisioning)
                        {
                            lease.status = ReservationStatus::Detached;
                            lease.last_error =
                                Some("Sign in again and attach to check this reservation.".into());
                            lease.updated_at_ms = unix_time_ms();
                            self.persist_locked(&guard);
                        }
                    }
                    return;
                }
            }
            match self.ready_worker(&token, &username, task, device).await {
                Ok(Some(doc)) => {
                    let now = unix_time_ms();
                    if let Ok(mut guard) = self.inner.lock() {
                        let Some(lease) = guard
                            .reservations
                            .get_mut(&id)
                            .filter(|r| r.status == ReservationStatus::Provisioning)
                        else {
                            return;
                        };
                        lease.status = if lease.attached_workspace_project_id.is_some() {
                            ReservationStatus::Ready
                        } else {
                            ReservationStatus::Detached
                        };
                        lease.ready_at_ms = Some(now);
                        lease.last_activity_ms = Some(now);
                        lease.last_error = None;
                        lease.expires_at_ms =
                            Some(now.saturating_add(u64::from(lease.duration_minutes) * 60_000));
                        lease.worker_host_summary = Some(format!("PCSS task #{task}"));
                        lease.resolved_execution = Some(doc);
                        lease.updated_at_ms = now;
                        self.persist_locked(&guard);
                    }
                    self.watch_idle(id, owner, handle, token).await;
                    return;
                }
                Ok(None) => errors = 0,
                Err(error) => {
                    errors += 1;
                    if let Ok(mut guard) = self.inner.lock() {
                        if let Some(lease) = guard
                            .reservations
                            .get_mut(&id)
                            .filter(|r| r.status == ReservationStatus::Provisioning)
                        {
                            lease.last_error =
                                workspace::redact_and_truncate(Some(error.clone()), 256);
                            lease.updated_at_ms = unix_time_ms();
                        }
                    }
                    if errors >= 3 {
                        failure = error;
                        break;
                    }
                }
            }
            tokio::time::sleep(self.timings.connect_poll_interval).await;
        }
        let _result = self
            .release_reservation(&id, owner, &token, Some(failure), None)
            .await;
    }

    async fn watch_idle(&self, id: String, owner: i64, handle: String, mut token: String) {
        loop {
            let now = unix_time_ms();
            let expiry = {
                let Ok(guard) = self.inner.lock() else {
                    return;
                };
                let Some(lease) = guard.reservations.get(&id).filter(|r| r.status.is_live()) else {
                    return;
                };
                if lease.idle_auto_release_minutes == 0 {
                    return;
                }
                if lease.status == ReservationStatus::Busy || active_run(&guard, &id) {
                    now.saturating_add(30_000)
                } else {
                    lease
                        .last_activity_ms
                        .unwrap_or(now)
                        .saturating_add(u64::from(lease.idle_auto_release_minutes) * 60_000)
                }
            };
            if expiry > now {
                tokio::time::sleep(Duration::from_millis((expiry - now).min(60_000))).await;
                continue;
            }
            if let Ok(fresh) = self
                .sessions
                .ensure_fresh_access_token(&handle, &token)
                .await
            {
                token = fresh;
            }
            match self
                .release_reservation(&id, owner, &token, None, Some(now))
                .await
            {
                Err(error) if error.status == StatusCode::CONFLICT => continue,
                _ => return,
            }
        }
    }

    async fn release_reservation(
        &self,
        id: &str,
        owner: i64,
        token: &str,
        failure: Option<String>,
        idle_cutoff: Option<u64>,
    ) -> Result<ReservedEngineLease, ApiError> {
        let task = {
            let mut guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
            if active_run(&guard, id) {
                return Err(ApiError::conflict_with_code(
                    "remote_engine_reservation_busy",
                    "Finish or cancel the active run before releasing its reservation.",
                ));
            }
            let lease = guard
                .reservations
                .get_mut(id)
                .filter(|r| r.owner_id == owner)
                .ok_or_else(coordinator_unavailable)?;
            if matches!(
                lease.status,
                ReservationStatus::Released | ReservationStatus::Failed
            ) {
                return Ok(lease.clone());
            }
            if lease.status == ReservationStatus::Busy
                || (failure.is_some() && lease.status != ReservationStatus::Provisioning)
                || (lease.status == ReservationStatus::Releasing && lease.last_error.is_none())
                || idle_cutoff.is_some_and(|now| {
                    !matches!(
                        lease.status,
                        ReservationStatus::Ready | ReservationStatus::Detached
                    ) || lease.last_activity_ms.is_none_or(|t| {
                        t.saturating_add(u64::from(lease.idle_auto_release_minutes) * 60_000) > now
                    })
                })
            {
                return Err(ApiError::conflict_with_code(
                    "remote_engine_reservation_changed",
                    "Reservation changed. Refresh its status.",
                ));
            }
            let task = lease.task_id.ok_or_else(coordinator_unavailable)?;
            lease.status = ReservationStatus::Releasing;
            lease.last_error = None;
            lease.updated_at_ms = unix_time_ms();
            self.persist_locked(&guard);
            task
        };
        let confirmation = self.driver.cancel_worker(token, owner, task).await;
        self.sessions.invalidate_history_cache(owner);
        let mut guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
        let lease = guard
            .reservations
            .get_mut(id)
            .ok_or_else(coordinator_unavailable)?;
        lease.updated_at_ms = unix_time_ms();
        if let Err(error) = confirmation {
            let message = format!(
                "{}Release of task #{task} is unconfirmed. Retry release. {error}",
                failure.map(|s| format!("{s} ")).unwrap_or_default()
            );
            lease.last_error = workspace::redact_and_truncate(Some(message.clone()), 384);
            self.persist_locked(&guard);
            return Err(upstream(message));
        }
        lease.status = if failure.is_some() {
            ReservationStatus::Failed
        } else {
            ReservationStatus::Released
        };
        lease.last_error = workspace::redact_and_truncate(failure, 384);
        lease.attached_workspace_project_id = None;
        lease.worker_host_summary = Some(format!("PCSS task #{task} stopped"));
        let updated = lease.clone();
        self.persist_locked(&guard);
        Ok(updated)
    }

    pub(super) async fn control_reservation(
        self: &Arc<Self>,
        headers: &HeaderMap,
        id: &str,
        req: ReservationControlRequest,
    ) -> Result<ReservedEngineLease, ApiError> {
        self.require_local_deployment()?;
        let handle = session_handle(headers)?;
        let (session, user) = self.sessions.revalidate_session(&handle).await?;
        let current = {
            let guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
            if req.action == ReservationControlAction::Attach {
                guard
                    .session_policy(Some(user.id), req.workspace_project_id.as_deref())?
                    .require_legacy_worker(EngineTarget::PcssReserved)?;
            }
            guard
                .reservations
                .get(id)
                .filter(|r| r.owner_id == user.id)
                .cloned()
                .ok_or_else(|| {
                    ApiError::with_status_and_code(
                        StatusCode::NOT_FOUND,
                        "remote_engine_reservation_not_found",
                        "Reservation not found.",
                    )
                })?
        };
        if req.action == ReservationControlAction::Release {
            return self
                .release_reservation(id, user.id, &session.access_token, None, None)
                .await;
        }
        if req.action == ReservationControlAction::SyncAssets || !req.assets.is_empty() {
            return Err(bad_request("remote_engine_inputs_per_run","Inputs are verified in the temporary directory of each run. Preloading is not supported.".into()));
        }
        if !matches!(
            current.status,
            ReservationStatus::Ready | ReservationStatus::Detached
        ) {
            return Err(bad_request(
                "remote_engine_not_ready",
                "Only idle reservations can be attached or detached.".into(),
            ));
        }
        let verified = if req.action == ReservationControlAction::Attach {
            let task = current.task_id.ok_or_else(coordinator_unavailable)?;
            let doc = self
                .ready_worker(
                    &session.access_token,
                    &user.username,
                    task,
                    current.requested_device,
                )
                .await
                .map_err(upstream)?
                .ok_or_else(|| upstream("PCSS worker is not ready yet.".into()))?;
            Some(doc)
        } else {
            None
        };
        let now = unix_time_ms();
        let mut guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
        if active_run(&guard, id) {
            return Err(ApiError::conflict_with_code(
                "remote_engine_reservation_busy",
                "Reservation is in use.",
            ));
        }
        let lease = guard
            .reservations
            .get_mut(id)
            .filter(|r| {
                r.owner_id == user.id
                    && r.status == current.status
                    && r.updated_at_ms == current.updated_at_ms
            })
            .ok_or_else(|| {
                ApiError::conflict_with_code(
                    "remote_engine_reservation_changed",
                    "Refresh the reservation before attaching.",
                )
            })?;
        let restart_watch = verified.is_some() && lease.ready_at_ms.is_none();
        if let Some(doc) = verified {
            lease.attached_workspace_project_id = req
                .workspace_project_id
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
            lease.status = ReservationStatus::Ready;
            lease.resolved_execution = Some(doc);
            lease.ready_at_ms.get_or_insert(now);
            lease
                .expires_at_ms
                .get_or_insert(now.saturating_add(u64::from(lease.duration_minutes) * 60_000));
            lease.last_error = None;
        } else {
            lease.attached_workspace_project_id = None;
            lease.status = ReservationStatus::Detached;
        }
        lease.last_activity_ms = Some(now);
        lease.updated_at_ms = now;
        let updated = lease.clone();
        self.persist_locked(&guard);
        if restart_watch {
            let coord = Arc::clone(self);
            let id = id.to_owned();
            tokio::spawn(async move {
                coord
                    .watch_idle(id, user.id, handle, session.access_token.clone())
                    .await;
            });
        }
        Ok(updated)
    }
}
