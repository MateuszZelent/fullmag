use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Route {
    owner: Option<i64>,
    policy: RemoteEnginePolicy,
    binding: Option<Binding>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Detach {
    owner: i64,
    runner_id: Uuid,
    binding_id: Uuid,
    request_id: Uuid,
    #[serde(default)]
    context: Option<(u64, Uuid, String)>,
    #[serde(default)]
    session_name: Option<String>,
    #[serde(default)]
    context_enabled: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(in super::super) struct State {
    client_instance_id: Uuid,
    sessions: BTreeMap<String, Route>,
    pending: Vec<Detach>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            client_instance_id: super::super::super::queue::client_context::instance_id(),
            sessions: BTreeMap::new(),
            pending: Vec::new(),
        }
    }
}

impl State {
    pub(in super::super) fn client_instance_id(&self) -> Uuid {
        self.client_instance_id
    }

    pub(in super::super) fn normalize_shared_requested_devices(&mut self) {
        for route in self.sessions.values_mut() {
            route.policy.normalize_shared_requested_device();
        }
    }
}

pub(in super::super) fn validate_policy(policy: &RemoteEnginePolicy) -> Result<(), ApiError> {
    let targets = std::iter::once(&policy.default_target)
        .chain(policy.stage_kind_routes.values())
        .chain(policy.stage_overrides.values())
        .copied()
        .collect::<Vec<_>>();
    let shared = targets.contains(&EngineTarget::PcssRunner);
    if shared && !delivery::supported_platform() {
        return Err(invalid(
            "Shared runners require a Linux backend. Use Fullmag in Docker or WSL.",
        ));
    }
    if shared != policy.runner_id.is_some() || (!shared && policy.continue_run_id.is_some()) {
        return Err(invalid(
            "Choose an existing shared runner for all remote stages.",
        ));
    }
    if shared
        && (policy.runner_id.is_some_and(|id| id.is_nil())
            || policy.continue_run_id.is_some_and(|id| id.is_nil())
            || policy
                .stage_override_session_id
                .as_deref()
                .is_none_or(|id| !frozen::safe_id(id))
            || policy.pcss_defaults.project_id.is_some_and(|id| id == 0)
            || targets
                .iter()
                .any(|t| !matches!(t, EngineTarget::Local | EngineTarget::PcssRunner)))
    {
        return Err(invalid(
            "Apply one runner to one local session. Mixing allocations is unsupported.",
        ));
    }
    Ok(())
}

impl State {
    pub(in super::super) fn visible(
        &self,
        owner: Option<i64>,
    ) -> (BTreeMap<String, RemoteEnginePolicy>, Vec<String>) {
        let mut policies = BTreeMap::new();
        let mut locked = vec![];
        for (session, route) in &self.sessions {
            if route.owner.is_none() || route.owner == owner {
                policies.insert(session.clone(), route.policy.clone());
            } else {
                locked.push(session.clone());
            }
        }
        (policies, locked)
    }

    fn remove(&mut self, session: &str) {
        if let Some(Route {
            owner: Some(owner),
            binding: Some(binding),
            ..
        }) = self.sessions.remove(session)
        {
            self.pending.push(Detach {
                owner,
                runner_id: binding.runner_id,
                binding_id: binding.binding_id,
                request_id: Uuid::new_v4(),
                context: Some((binding.task_id, binding.client_instance_id, binding.session_id)),
                session_name: binding.session_name,
                context_enabled: binding.context_enabled,
            });
        }
    }

    pub(in super::super) fn consume_continuation(&mut self, run: &Run) {
        if let Some(route) = self.sessions.get_mut(&run.binding.session_id) {
            route.policy.continue_run_id = None;
        }
    }

    pub(super) fn binding(
        &self,
        owner: i64,
        session: &str,
        policy: &RemoteEnginePolicy,
    ) -> Result<Binding, ApiError> {
        self.sessions
            .get(session)
            .filter(|r| r.owner == Some(owner) && r.policy == *policy)
            .and_then(|r| r.binding.clone())
            .filter(|b| {
                b.client_instance_id == self.client_instance_id
                    && b.session_id == session
                    && Some(b.runner_id) == policy.runner_id
            })
            .ok_or_else(|| invalid("Reapply the shared runner to this session before computing."))
    }
}

impl CoordinatorInner {
    pub(in super::super) fn session_policy(
        &self,
        owner: Option<i64>,
        workspace: Option<&str>,
    ) -> Result<&RemoteEnginePolicy, ApiError> {
        if let Some(route) = workspace.and_then(|id| self.shared.sessions.get(id)) {
            if route.owner.is_some() && route.owner != owner {
                return Err(invalid(
                    "Sign in to the MicroLab account that owns this session.",
                ));
            }
            return Ok(&route.policy);
        }
        Ok(&self.policy)
    }
}

fn describe(
    value: &Value,
    policy: &RemoteEnginePolicy,
    session: &str,
    client_id: Uuid,
) -> Result<Binding, ApiError> {
    let p = &policy.pcss_defaults;
    let rid = policy.runner_id.ok_or_else(invalid_reply)?;
    let (device, profile) = match p.partition {
        Partition::Proxima => ("gpu", "cuda-90"),
        _ => ("cpu", "cpu"),
    };
    let config = &value["configuration"];
    if value["runner_id"] != rid.to_string()
        || value["cluster"] != "pcss"
        || value["profile"] != profile
        || value.get("project_id") != Some(&json!(p.project_id))
        || config["partition"] != json!(p.partition)
        || config["num_cpus"] != json!(p.num_cpus)
        || config["memory_gb"] != json!(p.memory_gb)
        || !matches!(p.requested_device, RequestedDevice::Auto)
            && p.requested_device.as_str() != device
    {
        return Err(invalid(
            "The selected runner does not match these project and resource settings.",
        ));
    }
    if value["accepting"] != true
        || !value["ended_at"].is_null()
        || matches!(
            value["state"].as_str(),
            None | Some("held_before_submit" | "submission_unknown" | "revoked")
        )
    {
        return Err(invalid(
            "The selected runner is no longer accepting work. Check it in HOME.",
        ));
    }
    let lanes: Vec<String> =
        serde_json::from_value(value["lanes"].clone()).map_err(|_| invalid_reply())?;
    let sif_sha256 = value["sif_sha256"]
        .as_str()
        .filter(|v| frozen::digest(v))
        .ok_or_else(invalid_reply)?
        .to_owned();
    if lanes.is_empty() {
        return Err(invalid("No solver is qualified on this runner."));
    }
    Ok(Binding {
        runner_id: rid,
        client_instance_id: client_id,
        binding_id: Uuid::nil(),
        session_id: session.to_owned(),
        session_name: None,
        task_id: value["task_id"]
            .as_u64()
            .filter(|id| *id > 0)
            .ok_or_else(invalid_reply)?,
        lanes,
        device: device.to_owned(),
        sif_sha256,
        context_enabled: false,
    })
}

impl HybridEngineCoordinator {
    fn change_routes(&self, edit: impl FnOnce(&mut State)) -> Result<(), ApiError> {
        let mut guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
        let previous = guard.shared.clone();
        edit(&mut guard.shared);
        if let Err(e) = self.try_persist_locked(&guard) {
            guard.shared = previous;
            return Err(ApiError::internal(format!(
                "Cannot persist session routing: {e}"
            )));
        }
        Ok(())
    }

    pub(in super::super) async fn apply_session_route(
        &self,
        headers: &HeaderMap,
        session: String,
        mut policy: RemoteEnginePolicy,
        session_name: Option<String>,
    ) -> Result<(), ApiError> {
        let _update = self.route_update.lock().await;
        let auth = if headers.contains_key(super::super::super::SESSION_HEADER) {
            let handle = session_handle(headers)?;
            let (_, user) = self.sessions.revalidate_session(&handle).await?;
            Some((user.id, handle))
        } else {
            None
        };
        let owner = auth.as_ref().map(|a| a.0);
        let (client_id, prior) = {
            let guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
            guard.session_policy(owner, Some(&session))?;
            if guard.runs.values().any(|e| {
                e.owner_id == owner.unwrap_or(-1)
                    && e.study_identity
                        .as_ref()
                        .is_some_and(|(sid, _)| sid == &session)
                    && e.inner
                        .lock()
                        .map(|g| g.blocks_new_compute())
                        .unwrap_or(true)
            }) {
                return Err(invalid(
                    "Finish or stop this session’s current computation before changing its runner.",
                ));
            }
            (
                guard.shared.client_instance_id,
                guard
                    .shared
                    .sessions
                    .get(&session)
                    .and_then(|r| r.binding.clone()),
            )
        };
        let client = auth.as_ref().map(|(owner, handle)| Client {
            sessions: &self.sessions,
            handle,
            owner: *owner,
        });
        let binding = if let Some(rid) = policy.runner_id {
            let client = client
                .as_ref()
                .ok_or_else(super::super::super::invalid_session_error)?;
            self.flush_pending(client, Some(rid)).await?;
            let value = client.json(&format!("/{rid}?limit=1"), None).await?;
            let mut binding = describe(&value, &policy, &session, client_id)?;
            binding.session_name = session_name;
            // Readiness advertises the optional protocol separately from runner detail.
            let scope = &policy.pcss_defaults;
            let partition = json!(scope.partition);
            let readiness = match (scope.project_id, partition.as_str()) {
                (Some(id), Some(p)) => Some(format!("/readiness?project_id={id}&partition={p}")),
                (None, Some(p)) => Some(format!("/readiness?partition={p}")),
                _ => None,
            };
            binding.context_enabled = if let Some(path) = readiness {
                tokio::time::timeout(Duration::from_secs(3), client.json(&path, None))
                    .await.ok().and_then(Result::ok)
                    .is_some_and(|v| v["client_context_protocol"] == 1)
            } else { false };
            if let Some(previous) = policy.continue_run_id {
                let guard = self.inner.lock().map_err(|_| coordinator_unavailable())?;
                continuation(&guard, client.owner, &binding, previous)?;
            }
            // Attach is unique per (runner, client, session) on the server,
            // including retries after losing the response.
            let reply = client
                .json(
                    &format!("/{rid}/attach"),
                    Some(json!({
                        "request_id":Uuid::new_v4(),"client_instance_id":client_id,
                        "document_id":session,"session_id":session
                    })),
                )
                .await?;
            if reply["runner_id"] != rid.to_string() || reply["session_id"] != session {
                return Err(invalid_reply());
            }
            binding.binding_id = reply["binding_id"]
                .as_str()
                .and_then(|v| v.parse::<Uuid>().ok())
                .filter(|id| !id.is_nil())
                .ok_or_else(invalid_reply)?;
            if binding.context_enabled {
                super::super::super::queue::client_context::emit_for_binding(
                    client.sessions, client.handle, binding.task_id, "attached",
                    json!({"client_instance_id":binding.client_instance_id,"session_id":binding.session_id,
                        "session_name":binding.session_name}),
                    Some(binding.binding_id),
                ).await;
            }
            Some(binding)
        } else {
            None
        };
        policy.normalize_shared_requested_device();
        let same = prior.as_ref().map(|b| b.binding_id) == binding.as_ref().map(|b| b.binding_id);
        let route = Route {
            owner: owner.filter(|_| {
                policy.default_target.is_remote()
                    || policy
                        .stage_kind_routes
                        .values()
                        .any(|target| target.is_remote())
                    || policy
                        .stage_overrides
                        .values()
                        .any(|target| target.is_remote())
            }),
            policy,
            binding,
        };
        self.change_routes(|state| {
            if !same {
                state.remove(&session);
            }
            state.sessions.insert(session, route);
        })?;
        if let Some(client) = client {
            let _ = self.flush_pending(&client, None).await;
        }
        Ok(())
    }

    async fn flush_pending(&self, client: &Client<'_>, only: Option<Uuid>) -> Result<(), ApiError> {
        let items = self
            .inner
            .lock()
            .map_err(|_| coordinator_unavailable())?
            .shared
            .pending
            .clone();
        for item in items
            .into_iter()
            .filter(|p| p.owner == client.owner && only.is_none_or(|id| p.runner_id == id))
        {
            let reply = client
                .json(
                    &format!("/{}/detach", item.runner_id),
                    Some(json!({
                        "request_id":item.request_id,"binding_id":item.binding_id
                    })),
                )
                .await?;
            if reply["runner_id"] != item.runner_id.to_string()
                || reply["binding_id"] != item.binding_id.to_string()
                || reply["detached"] != true
            {
                return Err(invalid_reply());
            }
            if item.context_enabled {
                if let Some((task, instance, session)) = &item.context {
                    super::super::super::queue::client_context::emit_for_binding(
                        client.sessions, client.handle, *task, "detached",
                        json!({"client_instance_id":instance,"session_id":session,"session_name":item.session_name}),
                        Some(item.binding_id),
                    ).await;
                }
            }
            self.change_routes(|state| state.pending.retain(|p| p.request_id != item.request_id))?;
        }
        Ok(())
    }

    pub(in super::super) async fn reconcile_closed(&self, owner: i64, handle: &str) {
        if let Ok(_update) = self.route_update.try_lock() {
            let _ = self
                .flush_pending(
                    &Client {
                        sessions: &self.sessions,
                        handle,
                        owner,
                    },
                    None,
                )
                .await;
        }
    }

    pub(crate) async fn close_binding(&self, session: &str) {
        let _update = self.route_update.lock().await;
        let Some(owner) = self
            .inner
            .lock()
            .ok()
            .and_then(|g| g.shared.sessions.get(session).map(|r| r.owner))
        else {
            return;
        };
        if let Err(error) = self.change_routes(|s| s.remove(session)) {
            tracing::warn!(%error.message,"Could not record runner detach");
            return;
        }
        let Some(owner) = owner else { return };
        let handle = self.sessions.registry.lock().ok().and_then(|reg| {
            reg.entries
                .iter()
                .find(|(_, s)| s.user_id == owner)
                .map(|(handle, _)| handle.clone())
        });
        if let Some(handle) = handle {
            let _ = self
                .flush_pending(
                    &Client {
                        sessions: &self.sessions,
                        handle: &handle,
                        owner,
                    },
                    None,
                )
                .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detach_preserves_the_bound_session_name_and_identity() {
        let mut state = State::default();
        let binding = route(&mut state, 42, "session", Uuid::new_v4());
        state.sessions.get_mut("session").unwrap().binding.as_mut().unwrap()
            .session_name = Some("Visible session".into());
        state.remove("session");
        let pending = &state.pending[0];
        assert_eq!(pending.binding_id, binding.binding_id);
        assert_eq!(pending.session_name.as_deref(), Some("Visible session"));
    }

    fn route(state: &mut State, owner: i64, session: &str, runner_id: Uuid) -> Binding {
        let policy = RemoteEnginePolicy {
            default_target: EngineTarget::PcssRunner,
            stage_kind_routes: BTreeMap::new(),
            pcss_defaults: PcssEngineDefaults {
                project_id: Some(11),
                partition: Partition::Standard,
                requested_device: RequestedDevice::Cpu,
                num_cpus: 5,
                memory_gb: 24,
                ..Default::default()
            },
            stage_override_session_id: Some(session.into()),
            runner_id: Some(runner_id),
            ..Default::default()
        };
        let mut binding = describe(
            &json!({
                "runner_id":runner_id, "project_id":11, "profile":"cpu", "cluster":"pcss",
                "state":"ready", "task_id":17, "accepting":true,
                "configuration":{"partition":"standard","num_cpus":5,"memory_gb":24},
                "sif_sha256":"a".repeat(64), "lanes":["fdm:double"],
            }),
            &policy,
            session,
            state.client_instance_id,
        )
        .unwrap();
        binding.binding_id = Uuid::new_v4();
        state.sessions.insert(
            session.into(),
            Route {
                owner: Some(owner),
                policy,
                binding: Some(binding.clone()),
            },
        );
        binding
    }

    #[test]
    fn personal_runner_binding_requires_an_explicit_null_project() {
        let runner = Uuid::new_v4();
        let policy = RemoteEnginePolicy {
            default_target: EngineTarget::PcssRunner,
            stage_kind_routes: BTreeMap::new(),
            runner_id: Some(runner),
            stage_override_session_id: Some("session".into()),
            pcss_defaults: PcssEngineDefaults {
                project_id: None,
                partition: Partition::Standard,
                requested_device: RequestedDevice::Cpu,
                num_cpus: 10,
                memory_gb: 24,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(policy.validate().is_ok());
        let mut reply = json!({"runner_id":runner,"project_id":null,"profile":"cpu","cluster":"pcss",
            "state":"ready","task_id":17,"accepting":true,
            "configuration":{"partition":"standard","num_cpus":10,"memory_gb":24},
            "sif_sha256":"a".repeat(64),"lanes":["fdm:double"]});
        assert!(describe(&reply, &policy, "session", Uuid::new_v4()).is_ok());
        reply["project_id"] = json!(11);
        assert!(describe(&reply, &policy, "session", Uuid::new_v4()).is_err());
        reply.as_object_mut().unwrap().remove("project_id");
        assert!(describe(&reply, &policy, "session", Uuid::new_v4()).is_err());
    }

    #[test]
    fn two_sessions_share_an_allocation_without_sharing_a_binding_or_continuation() {
        let mut state = State::default();
        let runner = Uuid::new_v4();
        let a = route(&mut state, 42, "a", runner);
        let b = route(&mut state, 42, "b", runner);
        assert_eq!(a.task_id, b.task_id);
        assert_eq!(a.client_instance_id, b.client_instance_id);
        assert_ne!(a.binding_id, b.binding_id);
        let previous_b = Uuid::new_v4();
        state.sessions.get_mut("a").unwrap().policy.continue_run_id = Some(Uuid::new_v4());
        state.sessions.get_mut("b").unwrap().policy.continue_run_id = Some(previous_b);
        let previous_a = state.sessions["a"].policy.clone();
        assert!(state.binding(55, "a", &previous_a).is_err());
        assert!(state.binding(42, "b", &previous_a).is_err());
        assert!(state.binding(42, "a", &previous_a).is_ok());
        let (visible, locked) = state.visible(None);
        assert!(visible.is_empty());
        assert_eq!(locked, ["a", "b"]);
        assert!(state.visible(Some(55)).0.is_empty());
        state.consume_continuation(&Run {
            binding: a.clone(),
            run_id: Uuid::new_v4(),
            previous: None,
            pending: Mutex::new(None),
        });
        assert!(state.sessions["a"].policy.continue_run_id.is_none());
        assert_eq!(state.sessions["b"].policy.continue_run_id, Some(previous_b));
        state.remove("a");
        state.remove("a");
        let restored: State = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert_eq!(restored.pending.len(), 1);
        assert_eq!(restored.pending[0].binding_id, a.binding_id);
        assert_eq!(restored.pending[0].owner, 42);
        assert_eq!(
            restored.sessions["b"].binding.as_ref().unwrap().binding_id,
            b.binding_id
        );
    }

    #[test]
    fn legacy_primary_device_policy_normalizes_and_roundtrips_as_auto() {
        let mut state = State::default();
        route(&mut state, 42, "a", Uuid::new_v4());
        assert_eq!(
            state.sessions["a"].policy.pcss_defaults.requested_device,
            RequestedDevice::Cpu
        );
        state.normalize_shared_requested_devices();
        assert_eq!(
            state.sessions["a"].policy.pcss_defaults.requested_device,
            RequestedDevice::Auto
        );
        let wire = serde_json::to_value(&state).unwrap();
        assert_eq!(
            wire["sessions"]["a"]["policy"]["pcss_defaults"]["requested_device"],
            "auto"
        );
        let restored: State = serde_json::from_value(wire).unwrap();
        assert_eq!(
            restored.sessions["a"].policy.pcss_defaults.requested_device,
            RequestedDevice::Auto
        );

        let mut proxima = RemoteEnginePolicy {
            default_target: EngineTarget::PcssRunner,
            stage_kind_routes: BTreeMap::new(),
            pcss_defaults: PcssEngineDefaults {
                project_id: Some(11),
                partition: Partition::Proxima,
                requested_device: RequestedDevice::Gpu,
                ..Default::default()
            },
            stage_override_session_id: Some("proxima-session".into()),
            runner_id: Some(Uuid::new_v4()),
            ..Default::default()
        };
        proxima.normalize_shared_requested_device();
        assert_eq!(
            proxima.pcss_defaults.requested_device,
            RequestedDevice::Auto
        );
    }

    #[test]
    fn future_lane_labels_do_not_reject_a_runner_or_match_a_known_job() {
        let state = State::default();
        let runner_id = Uuid::new_v4();
        let policy = RemoteEnginePolicy {
            default_target: EngineTarget::PcssRunner,
            stage_kind_routes: BTreeMap::new(),
            pcss_defaults: PcssEngineDefaults {
                project_id: Some(11),
                partition: Partition::Standard,
                requested_device: RequestedDevice::Auto,
                num_cpus: 5,
                memory_gb: 24,
                ..Default::default()
            },
            stage_override_session_id: Some("session".into()),
            runner_id: Some(runner_id),
            ..Default::default()
        };
        let described = describe(
            &json!({
                "runner_id":runner_id, "project_id":11, "profile":"cpu", "cluster":"pcss",
                "state":"ready", "task_id":17, "accepting":true,
                "configuration":{"partition":"standard","num_cpus":5,"memory_gb":24},
                "sif_sha256":"a".repeat(64), "lanes":["future:solver:precision"],
            }),
            &policy,
            "session",
            state.client_instance_id,
        )
        .unwrap();
        let segment = Segment::new(
            json!({"version":"scene.v2","revision":4,
                "study":{"requested_backend":"fdm","requested_device":"auto","requested_precision":"double",
                    "stages":[{"kind":"relax","stage_id":"s"}]}}),
            "s",
        )
        .unwrap();
        assert!(segment.validate(&described, 4).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_shared_policy_must_target_one_specific_session_runner_and_project() {
        let mut state = State::default();
        route(&mut state, 42, "a", Uuid::new_v4());
        let policy = &state.sessions["a"].policy;
        assert!(policy.validate().is_ok());
        for rejected in [
            RemoteEnginePolicy {
                stage_override_session_id: None,
                ..policy.clone()
            },
            RemoteEnginePolicy {
                runner_id: None,
                ..policy.clone()
            },
            RemoteEnginePolicy {
                runner_id: Some(Uuid::nil()),
                ..policy.clone()
            },
            RemoteEnginePolicy {
                continue_run_id: Some(Uuid::nil()),
                ..policy.clone()
            },
            RemoteEnginePolicy {
                pcss_defaults: PcssEngineDefaults {
                    project_id: Some(0),
                    ..Default::default()
                },
                ..policy.clone()
            },
            RemoteEnginePolicy {
                stage_overrides: BTreeMap::from([("s".to_owned(), EngineTarget::PcssPerCompute)]),
                ..policy.clone()
            },
        ] {
            assert!(rejected.validate().is_err());
        }
    }
}
