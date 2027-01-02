//! Submit a segment, watch its exact execution and commit a verified local copy.
//! A segment never reserves or releases a Slurm job.
use super::*;
use std::io::Read;

mod poll;

const UNKNOWN: &str = "MicroLab could not confirm the status of the original request.";
const CANCELLED: &str = "Stop requested for this step.";
const CONFLICT: &str =
    "MicroLab returned a different runner, session, input or delivery. Nothing was acknowledged.";

fn uuid(v: &Value) -> Result<Uuid, String> {
    v.as_str()
        .and_then(|v| v.parse().ok())
        .filter(|v: &Uuid| !v.is_nil())
        .ok_or_else(|| CONFLICT.into())
}

fn hash(v: &Value) -> Result<&str, String> {
    v.as_str()
        .filter(|s| frozen::digest(s))
        .ok_or_else(|| CONFLICT.to_owned())
}

fn check_execution(step: &Value, pending: &Pending, binding: &Binding) -> Result<Uuid, String> {
    let id = uuid(&step["execution_id"])?;
    if uuid(&step["runner_id"])? != binding.runner_id
        || uuid(&step["binding_id"])? != binding.binding_id
        || step["run_id"] != pending.input["run_id"]
        || step["step_id"] != pending.input["step_id"]
        || step["revision"] != pending.input["revision"]
        || step
            .get("session_id")
            .is_some_and(|s| s != &binding.session_id)
        || step
            .get("document_id")
            .is_some_and(|s| s != &binding.session_id)
        || step
            .get("client_instance_id")
            .is_some_and(|c| c != &json!(binding.client_instance_id))
    {
        return Err(CONFLICT.into());
    }
    hash(&step["input_sha256"])?;
    uuid(&step["delivery_id"])?;
    if let Some(receipt) = &pending.receipt {
        if id != uuid(&receipt["execution_id"])?
            || step["input_sha256"] != receipt["input_sha256"]
            || step["delivery_id"] != receipt["delivery_id"]
        {
            return Err(CONFLICT.into());
        }
    }
    Ok(id)
}

async fn step_status(
    client: &Client<'_>,
    binding: &Binding,
    pending: &Pending,
) -> Result<Value, poll::ReadError> {
    let mut offset = 0;
    loop {
        let detail = client
            .json(
                &format!("/{}?offset={offset}&limit=128", binding.runner_id),
                None,
            )
            .await?;
        if detail["task_id"] != binding.task_id
            || detail["sif_sha256"] != binding.sif_sha256
            || uuid(&detail["runner_id"])? != binding.runner_id
        {
            return Err(CONFLICT.to_owned().into());
        }
        let rows = detail["steps"]
            .as_array()
            .ok_or_else(|| CONFLICT.to_owned())?;
        if let Some(row) = rows.iter().find(|row| {
            row["run_id"] == pending.input["run_id"]
                && row["step_id"] == pending.input["step_id"]
                && row["binding_id"] == json!(binding.binding_id)
        }) {
            check_execution(row, pending, binding)?;
            return Ok(row.clone());
        }
        let Some(next) = detail["next_offset"]
            .as_u64()
            .filter(|next| *next > offset && *next <= 1_000_000)
        else {
            return Err(poll::ReadError::missing());
        };
        offset = next;
    }
}

fn save_pending(entry: &HybridRunEntry, next: Option<Pending>) -> Result<(), String> {
    let run = entry.shared.as_ref().ok_or(CONFLICT)?;
    *run.pending.lock().map_err(|_| UNKNOWN)? = next;
    save(entry)
}

fn input_body(pending: &Pending, binding: &Binding) -> Result<Value, String> {
    let mut body = pending.input.clone();
    let obj = body.as_object_mut().ok_or(CONFLICT)?;
    for key in ["schema", "session_id", "document_id", "resolved_device"] {
        obj.remove(key);
    }
    obj.insert("binding_id".into(), json!(binding.binding_id));
    obj.insert("request_id".into(), json!(pending.request_id));
    Ok(body)
}

// The final compute stage, not an earlier relaxation used to prepare a
// spectrum, determines whether the solver owes a continuation artifact.
fn requires_final(segment: &Segment, has_successor: bool) -> bool {
    if has_successor {
        return true;
    }
    let Some(last) = segment.stage_ids.last() else {
        return false;
    };
    let study = &segment.scene["study"];
    let (nodes, id, kind) = match study["study_pipeline"]["nodes"].as_array() {
        Some(nodes) => (Some(nodes), "id", "stage_kind"),
        None => (study["stages"].as_array(), "stage_id", "kind"),
    };
    nodes.is_some_and(|nodes| {
        nodes.iter().any(|node| {
            node[id].as_str() == Some(last.as_str())
                && node.get("enabled") != Some(&Value::Bool(false))
                && matches!(node[kind].as_str(), Some("relax" | "run"))
        })
    })
}

async fn predecessor(
    entry: &HybridRunEntry,
    stage: &ResolvedHybridStage,
    run: &Run,
) -> Result<Option<Previous>, String> {
    if stage.stage_index == 0 {
        return Ok(run.previous.clone());
    }
    let (path, sha256) = execution::handoff(entry, stage)
        .await?
        .ok_or("Missing verified predecessor.")?;
    let inner = entry.inner.lock().map_err(|_| UNKNOWN)?;
    let previous = &inner.stages[stage.stage_index - 1];
    let execution_id = if previous.resolved_target == EngineTarget::PcssRunner {
        uuid(&previous.resolved_execution.as_ref().ok_or(CONFLICT)?["execution_id"])?
    } else {
        // A local segment has no MicroLab execution ID. Its run is unique
        // and the particular state is identified by its verified digest.
        run.run_id
    };
    Ok(Some(Previous {
        execution_id,
        path,
        sha256,
    }))
}

async fn previous_identity(previous: &Previous) -> Result<Value, String> {
    let (size, digest) = execution::checked_hash(previous.path.clone()).await?;
    if size == 0 || size > 128 << 20 || digest != previous.sha256 {
        return Err(
            "The previous magnetic state changed or exceeds the 128 MiB transfer limit.".into(),
        );
    }
    let path = previous.path.clone();
    let state = tokio::task::spawn_blocking(move || execution::state_identity(&path))
        .await
        .map_err(|_| UNKNOWN)??;
    Ok(
        json!({"execution_id":previous.execution_id,"size":size,"sha256":digest,"backend":state.backend,
        "sample_count":state.sample_count,"layout_sha256":state.layout_sha256}),
    )
}

pub(super) async fn prepare_pending(
    entry: &HybridRunEntry,
    run: &Run,
    stage: &ResolvedHybridStage,
) -> Result<Pending, String> {
    if let Some(saved) = run.pending.lock().map_err(|_| UNKNOWN)?.clone() {
        let segment = stage.scene.as_ref().ok_or(CONFLICT)?;
        let resolved_device = segment
            .resolved_device(&run.binding)
            .map_err(|_| CONFLICT)?;
        let final_required =
            requires_final(segment, stage.stage_index + 1 < entry.resolved_stages.len());
        let saved_requires_final = saved.input["require_final"].as_bool().ok_or(CONFLICT)?;
        if saved.index != stage.stage_index
            || saved.input["step_id"] != stage.stage_id
            || saved.input["session_id"] != run.binding.session_id
            || saved.input["document_id"] != run.binding.session_id
            || saved.input["scene"] != segment.scene
            || saved.input.get("meshes").cloned()
                != (!segment.meshes.is_empty()).then(|| json!(segment.meshes))
            || saved.input["execution"] != segment.execution
            || saved.input["stage_ids"] != json!(segment.stage_ids)
            || saved.input["revision"] != segment.scene["revision"]
            || saved.input["resolved_device"] != json!(resolved_device)
            || saved_requires_final != final_required
            || saved.input["budget_bytes"] != (8_u64 << 30)
            || saved.input["minimum_seconds"] != 60
            || saved.input["schema"] != "fullmag.runner_input.v1"
            || saved.request_id.is_nil()
            || saved.ack_id.is_nil()
            || uuid(&saved.input["run_id"])? != run.run_id
        {
            return Err(CONFLICT.into());
        }
        return Ok(saved);
    }
    let segment = stage.scene.as_ref().ok_or(CONFLICT)?;
    let resolved_device = segment
        .resolved_device(&run.binding)
        .map_err(|_| CONFLICT)?;
    let final_required =
        requires_final(segment, stage.stage_index + 1 < entry.resolved_stages.len());
    let parent = match predecessor(entry, stage, run).await? {
        Some(file) => previous_identity(&file).await?,
        None => Value::Null,
    };
    if !parent.is_null() && parent["backend"] != segment.execution["method"] {
        return Err(
            "The predecessor and the requested segment use different discretizations.".into(),
        );
    }
    let mut pending = Pending {
        index: stage.stage_index,
        request_id: Uuid::new_v4(),
        ack_id: Uuid::new_v4(),
        receipt: None,
        input: json!({"schema":"fullmag.runner_input.v1","session_id":run.binding.session_id,"document_id":run.binding.session_id,
          "resolved_device":resolved_device,"run_id":run.run_id,"step_id":stage.stage_id,
          "revision":segment.scene["revision"],"scene":segment.scene,"stage_ids":segment.stage_ids,
          "execution":segment.execution,"predecessor":parent,"require_final":final_required,
          "budget_bytes":8_u64<<30,"minimum_seconds":60}),
    };
    if !segment.meshes.is_empty() {
        pending.input["meshes"] = json!(segment.meshes);
    }
    if is_run_cancelled(entry) {
        return Err(CANCELLED.into());
    }
    // Record the UUIDs and the immutable payload before the first network write.
    save_pending(entry, Some(pending.clone()))?;
    Ok(pending)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_segment(scene: Value, stage_ids: &[&str]) -> Segment {
        Segment {
            scene,
            stage_ids: stage_ids.iter().map(|id| (*id).to_owned()).collect(),
            execution: json!({"method":"fdm","precision":"double","device":"auto"}),
            meshes: Vec::new(),
        }
    }

    #[test]
    fn final_state_is_required_for_relax_run_or_a_following_segment() {
        let spectral = test_segment(
            json!({"study":{"stages":[{"stage_id":"fft","kind":"fft_response"}]}}),
            &["fft"],
        );
        assert!(!requires_final(&spectral, false));
        assert!(requires_final(&spectral, true));

        let relax = test_segment(
            json!({"study":{"study_pipeline":{"nodes":[
                {"node_kind":"primitive","id":"relax","stage_kind":"relax","enabled":true}
            ]}}}),
            &["relax"],
        );
        assert!(requires_final(&relax, false));

        let run_after_spectral = test_segment(
            json!({"study":{"stages":[
                {"stage_id":"fft","kind":"fft_response"},
                {"stage_id":"run","kind":"run"}
            ]}}),
            &["fft", "run"],
        );
        assert!(requires_final(&run_after_spectral, false));

        let prepared_spectrum = test_segment(
            json!({"study":{"stages":[
                {"stage_id":"prepare","kind":"relax"},
                {"stage_id":"modes","kind":"eigenmodes"}
            ]}}),
            &["prepare", "modes"],
        );
        assert!(!requires_final(&prepared_spectrum, false));

        let disabled_relax = test_segment(
            json!({"study":{"study_pipeline":{"nodes":[
                {"node_kind":"primitive","id":"relax","stage_kind":"relax","enabled":false}
            ]}}}),
            &["relax"],
        );
        assert!(!requires_final(&disabled_relax, false));
    }

    #[test]
    fn server_resolved_device_stays_local_while_the_request_preserves_study_intent() {
        let pending = Pending {
            index: 0,
            request_id: Uuid::new_v4(),
            ack_id: Uuid::new_v4(),
            receipt: None,
            input: json!({
                "schema":"fullmag.runner_input.v1",
                "execution":{"method":"fdm","precision":"double","device":"auto"},
                "resolved_device":"cpu"
            }),
        };
        let binding = Binding {
            runner_id: Uuid::new_v4(),
            binding_id: Uuid::new_v4(),
            client_instance_id: Uuid::new_v4(),
            session_id: "session".into(),
            session_name: None,
            task_id: 17,
            lanes: vec!["fdm:double".into()],
            device: "cpu".into(),
            sif_sha256: "a".repeat(64),
            context_enabled: false,
        };
        let body = input_body(&pending, &binding).unwrap();
        assert_eq!(body["execution"]["device"], "auto");
        assert!(body.get("resolved_device").is_none());
        assert_eq!(pending.input["resolved_device"], "cpu");
    }
}

async fn submit(
    client: &Client<'_>,
    entry: &HybridRunEntry,
    binding: &Binding,
    pending: &mut Pending,
) -> Result<(), String> {
    if pending.receipt.is_some() {
        return Ok(());
    }
    if binding.context_enabled {
        let mut context = json!({"client_instance_id":binding.client_instance_id,
            "session_id":binding.session_id,"session_name":binding.session_name,"run_id":pending.input["run_id"],
            "stage_id":pending.input["step_id"]});
        if let Some(name) = pending.input["scene"]["scene"]["name"].as_str() {
            context["model_name"] = json!(name);
        }
        super::super::super::queue::client_context::emit_for_binding(
            client.sessions, client.handle, binding.task_id, "run_requested", context,
            Some(binding.binding_id),
        ).await;
    }
    let path = format!("/{}/steps", binding.runner_id);
    let response = client
        .json(&path, Some(input_body(pending, binding)?))
        .await;
    let receipt = match response {
        Ok(step) => step,
        Err(e) => {
            if matches!(
                e.status,
                StatusCode::UNPROCESSABLE_ENTITY
                    | StatusCode::BAD_REQUEST
                    | StatusCode::PAYLOAD_TOO_LARGE
            ) || e.status == StatusCode::CONFLICT
                && e.code
                    .as_deref()
                    .is_some_and(|s| s.starts_with("RUNNER_") && s != "RUNNER_REQUEST_CONFLICT")
            {
                save_pending(entry, None)?;
            }
            return Err(e.message);
        }
    };
    // Two windows may have submitted identical scenes with different run IDs.
    // MicroLab coalesces them. Do not steal or stop the other window's work.
    if receipt["run_id"] != pending.input["run_id"]
        && uuid(&receipt["runner_id"])? == binding.runner_id
        && uuid(&receipt["binding_id"])? == binding.binding_id
    {
        save_pending(entry, None)?;
        return Err("This study is already queued. Check its original step in HOME.".into());
    }
    check_execution(&receipt, pending, binding)?;
    pending.receipt = Some(receipt);
    save_pending(entry, Some(pending.clone()))
}

async fn upload_inputs(
    client: &Client<'_>,
    entry: &HybridRunEntry,
    stage: &ResolvedHybridStage,
    run: &Run,
    pending: &Pending,
    eid: Uuid,
) -> Result<(), String> {
    let mut number = 0;
    if !pending.input["predecessor"].is_null() {
        upload_previous(client, entry, stage, run, pending, eid).await?;
        number = pending.input["predecessor"]["size"]
            .as_u64()
            .ok_or(CONFLICT)?
            .div_ceil(4 << 20);
    }
    for mesh in &stage.scene.as_ref().ok_or(CONFLICT)?.meshes {
        let directory = entry.output_directory.clone();
        let mesh = mesh.clone();
        let bytes = tokio::task::spawn_blocking(move || mesh.load(&directory))
            .await
            .map_err(|_| UNKNOWN)??;
        for block in bytes.chunks(4 << 20) {
            if is_run_cancelled(entry) {
                return Err(CANCELLED.into());
            }
            let response = client
                .upload(
                    &format!("/{}/executions/{eid}/input/{number}", run.binding.runner_id),
                    block.to_vec(),
                )
                .await?;
            check_execution(&response, pending, &run.binding)?;
            number += 1;
        }
    }
    Ok(())
}

async fn upload_previous(
    client: &Client<'_>,
    entry: &HybridRunEntry,
    stage: &ResolvedHybridStage,
    run: &Run,
    pending: &Pending,
    eid: Uuid,
) -> Result<(), String> {
    let prev = predecessor(entry, stage, run).await?.ok_or(CONFLICT)?;
    if previous_identity(&prev).await? != pending.input["predecessor"] {
        return Err(CONFLICT.into());
    }
    let size = pending.input["predecessor"]["size"]
        .as_u64()
        .ok_or(CONFLICT)?;
    let mut file = execution::regular_file(&prev.path)?;
    let mut remaining = size;
    for number in 0..size.div_ceil(4 << 20) {
        if is_run_cancelled(entry) {
            return Err(CANCELLED.into());
        }
        let count = remaining.min(4 << 20) as usize;
        let (reader, bytes) = tokio::task::spawn_blocking(move || {
            let mut bytes = vec![0; count];
            file.read_exact(&mut bytes)
                .map_err(|_| "Could not read the previous magnetic state.")?;
            Ok::<_, String>((file, bytes))
        })
        .await
        .map_err(|_| UNKNOWN)??;
        file = reader;
        let response = client
            .upload(
                &format!("/{}/executions/{eid}/input/{number}", run.binding.runner_id),
                bytes,
            )
            .await?;
        check_execution(&response, pending, &run.binding)?;
        remaining -= count as u64;
    }
    Ok(())
}

fn show_progress(entry: &HybridRunEntry, index: usize, task_id: u64, state: &str) {
    if let Ok(mut inner) = entry.inner.lock() {
        let stage = &mut inner.stages[index];
        stage.status = match state {
            "staging" | "completed" => HybridStageStatus::Syncing,
            "ready" | "dispatching" => HybridStageStatus::Provisioning,
            _ => HybridStageStatus::Running,
        };
        stage.worker_task_ids = vec![task_id];
        stage.error_summary = None;
        inner.updated_at_ms = unix_time_ms();
    }
}

impl HybridEngineCoordinator {
    pub(in super::super) async fn execute_runner_stage(
        &self,
        entry: &HybridRunEntry,
        stage: &ResolvedHybridStage,
        directory: &Path,
    ) -> Result<StageExecOutcome, String> {
        let run = entry.shared.as_ref().ok_or(CONFLICT)?;
        let handle = entry.credentials.lock().map_err(|_| UNKNOWN)?.0.clone();
        let client = Client {
            sessions: &self.sessions,
            handle: &handle,
            owner: entry.owner_id,
        };
        let binding = &run.binding;
        let mut pending = prepare_pending(entry, run, stage).await?;
        submit(&client, entry, binding, &mut pending).await?;
        let eid = check_execution(pending.receipt.as_ref().ok_or(CONFLICT)?, &pending, binding)?;
        let mut uploaded = false;
        let mut delay = Duration::ZERO;
        loop {
            let step = poll::observe(
                &entry.notify,
                || is_run_cancelled(entry),
                delay,
                || step_status(&client, binding, &pending),
            )
            .await?;
            let state = step["state"].as_str().ok_or(CONFLICT)?;
            show_progress(entry, stage.stage_index, binding.task_id, state);
            match state {
                "staging" if !uploaded => {
                    upload_inputs(&client, entry, stage, run, &pending, eid).await?;
                    uploaded = true;
                    continue;
                }
                "staging" => return Err(UNKNOWN.into()),
                "ready" | "dispatching" | "running" | "stopping" | "reconciling" => {}
                "completed" => {
                    let delivery_id = uuid(&step["delivery_id"])?;
                    let (files, mut provenance) = delivery::receive(
                        &client,
                        delivery::Delivery {
                            runner_id: &binding.runner_id.to_string(),
                            execution_id: &eid.to_string(),
                            delivery_id: &delivery_id.to_string(),
                            client_instance_id: &binding.client_instance_id.to_string(),
                            input_sha256: hash(&step["input_sha256"])?,
                            manifest_sha256: hash(&step["manifest_sha256"])?,
                            ack_request_id: &pending.ack_id.to_string(),
                            snapshot: &pending.input,
                            stage_directory: directory,
                        },
                    )
                    .await?;
                    provenance["runner_id"] = json!(binding.runner_id);
                    provenance["execution_id"] = json!(eid);
                    provenance["sif_sha256"] = json!(binding.sif_sha256);
                    let checkpoint = write_stage_checkpoint(directory, stage, &provenance, &files)?;
                    let outcome = StageExecOutcome {
                        worker_task_ids: vec![binding.task_id],
                        cache_hits: 0,
                        uploaded_bytes: pending.input["predecessor"]["size"]
                            .as_u64()
                            .unwrap_or_default()
                            + stage
                                .scene
                                .as_ref()
                                .ok_or(CONFLICT)?
                                .meshes
                                .iter()
                                .map(|m| m.size)
                                .sum::<u64>(),
                        downloaded_bytes: files.iter().map(|f| f.size).sum(),
                        resolved_execution: provenance,
                        output_files: files,
                        checkpoint_path: Some(checkpoint),
                    };
                    // Persist the cleared request together with the caller's
                    // completed stage, never in the gap between the two.
                    *run.pending.lock().map_err(|_| UNKNOWN)? = None;
                    return Ok(outcome);
                }
                "failed" | "cancelled" | "needs_reassignment" | "expired" | "revoked" | "lost" => {
                    save_pending(entry, None)?;
                    let reason = step["reason"]
                        .as_str()
                        .filter(|s| {
                            s.len() <= 96
                                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                        })
                        .unwrap_or("check the allocation log in HOME");
                    return Err(format!("Runner step {state}: {reason}"));
                }
                _ => return Err(UNKNOWN.into()),
            }
            delay = poll::interval(state);
        }
    }

    pub(in super::super) async fn stop_runner_step(
        &self,
        entry: &HybridRunEntry,
    ) -> Result<StopOutcome, String> {
        let run = entry.shared.as_ref().ok_or(CONFLICT)?;
        let Some(pending) = run.pending.lock().map_err(|_| UNKNOWN)?.clone() else {
            return Ok(StopOutcome::Stopped);
        };
        let handle = entry.credentials.lock().map_err(|_| UNKNOWN)?.0.clone();
        let client = Client {
            sessions: &self.sessions,
            handle: &handle,
            owner: entry.owner_id,
        };
        let binding = &run.binding;
        for _ in 0..15 {
            let step = step_status(&client, binding, &pending)
                .await
                .map_err(|error| error.message)?;
            match step["state"].as_str() {
                Some(
                    "failed" | "cancelled" | "needs_reassignment" | "expired" | "revoked" | "lost",
                ) => {
                    save_pending(entry, None)?;
                    return Ok(StopOutcome::Stopped);
                }
                Some("completed") => {
                    // Cancellation raced the solver. Protect the result on
                    // PCSS and let the client resume delivery.
                    return Ok(StopOutcome::DeliveryPending);
                }
                Some("stopping" | "reconciling") => {}
                Some("staging" | "ready" | "running" | "dispatching") => {
                    let response=client.post(&format!("/{}/stop",binding.runner_id),json!({
                        "execution_id":uuid(&step["execution_id"])?,"request_id":Uuid::new_v4(),
                        "expected_version":step["version"].as_u64().ok_or(CONFLICT)?,"interrupt":true,
                    })).await?;
                    check_execution(&response, &pending, binding)?;
                }
                _ => return Err(UNKNOWN.into()),
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        Err(
            "MicroLab has not yet confirmed that this step stopped. Check HOME and retry Stop."
                .into(),
        )
    }
}
