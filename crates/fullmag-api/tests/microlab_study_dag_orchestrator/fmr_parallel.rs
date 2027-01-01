//! Exercise the real pool scheduler against a command-bound fake FMR worker.
use super::*;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use serde_json::Value;

#[derive(Clone, Debug)]
pub(super) struct Imported {
    hash: String,
    case: usize,
}

#[derive(Clone, Debug)]
struct Execution {
    shard: String,
    case: usize,
    first: Option<usize>,
    input: Option<String>,
    output: Option<String>,
    script_bound: bool,
}

#[derive(Default)]
pub(super) struct Harness {
    pub(super) interrupted_poll: AtomicBool,
    first_band_started: AtomicBool,
    second_relax_finished: AtomicBool,
    notify: Notify,
    timeline: Mutex<Vec<(String, bool)>>,
    executions: Mutex<Vec<Execution>>,
    imports: Mutex<Vec<(usize, usize)>>,
}

impl Harness {
    async fn wait_for(&self, flag: &AtomicBool) -> Result<(), StatusCode> {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let notified = self.notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if flag.load(Ordering::SeqCst) {
                    return;
                }
                notified.await;
            }
        })
        .await
        .map_err(|_| StatusCode::GATEWAY_TIMEOUT)
    }
}

fn auth(headers: &HeaderMap, state: &FakeWorkerServerState) -> Result<(), StatusCode> {
    let bearer = format!("Bearer {}", state.expected_bearer);
    if headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) == Some(bearer.as_str()) {
        Ok(())
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}

// The transport is deliberately synthetic. Bind the field and the preceding
// handoff into a signed body so that stale or crossed state cannot pass unnoticed.
fn signed_handoff(case: usize, previous: Option<&str>) -> (Value, String) {
    let body = json!({"case": case, "previous": previous}).to_string();
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &[7; 32]);
    let signature = BASE64.encode(ring::hmac::sign(&key, body.as_bytes()).as_ref());
    let bytes = serde_json::to_vec(&json!({"body": body, "signature": signature})).unwrap();
    let hash = sha256_hex(&bytes);
    (json!({"payload_base64": BASE64.encode(bytes)}), hash)
}

fn decode_handoff(payload: &Value) -> Result<Imported, StatusCode> {
    let encoded = payload["payload_base64"].as_str().ok_or(StatusCode::BAD_REQUEST)?;
    let bytes = BASE64.decode(encoded).map_err(|_| StatusCode::BAD_REQUEST)?;
    let envelope: Value = serde_json::from_slice(&bytes).map_err(|_| StatusCode::BAD_REQUEST)?;
    let body = envelope["body"].as_str().ok_or(StatusCode::BAD_REQUEST)?;
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &[7; 32]);
    let signature = BASE64.decode(envelope["signature"].as_str().ok_or(StatusCode::BAD_REQUEST)?)
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    ring::hmac::verify(&key, body.as_bytes(), &signature).map_err(|_| StatusCode::UNAUTHORIZED)?;
    let body: Value = serde_json::from_str(body).map_err(|_| StatusCode::BAD_REQUEST)?;
    let case = body["case"].as_u64().ok_or(StatusCode::BAD_REQUEST)? as usize;
    Ok(Imported { hash: sha256_hex(&bytes), case })
}

pub(super) fn routes(router: Router<Arc<FakeWorkerServerState>>) -> Router<Arc<FakeWorkerServerState>> {
    router
        .route(
            "/v2/sessions/current/simulation/certified-relax-handoffs/import",
            post(|AxumState(st): AxumState<Arc<FakeWorkerServerState>>, headers: HeaderMap,
                  Json(payload): Json<Value>| async move {
                auth(&headers, &st)?;
                let imported = decode_handoff(&payload)?;
                let pin = json!({"artifact_id": format!("fem-relax-{}", imported.case),
                    "content_sha256": imported.hash});
                st.harness.fmr.as_ref().unwrap().imports.lock().unwrap()
                    .push((st.worker_slot, imported.case));
                st.session.lock().unwrap().fmr_imported = Some(imported);
                Ok::<_, StatusCode>(Json(pin))
            }),
        )
        .route(
            "/v2/sessions/current/simulation/commands/:command_id/certified-relax-handoff",
            get(|AxumState(st): AxumState<Arc<FakeWorkerServerState>>, headers: HeaderMap| async move {
                auth(&headers, &st)?;
                let output = st.session.lock().unwrap().fmr_output.clone().ok_or(StatusCode::NOT_FOUND)?;
                Ok::<_, StatusCode>(Json(output))
            }),
        )
        .route(
            "/v2/sessions/current/simulation/commands/:command_id/fmr-band",
            get(|AxumState(st): AxumState<Arc<FakeWorkerServerState>>, headers: HeaderMap| async move {
                auth(&headers, &st)?;
                let output = st.session.lock().unwrap().fmr_output.clone().ok_or(StatusCode::NOT_FOUND)?;
                Ok::<_, StatusCode>(Json(output))
            }),
        )
}

pub(super) async fn execute(st: &FakeWorkerServerState) -> Result<(), StatusCode> {
    let harness = st.harness.fmr.as_ref().ok_or(StatusCode::BAD_REQUEST)?;
    let (params, shard, imported, script) = {
        let session = st.session.lock().unwrap();
        let params: Value = serde_json::from_slice(
            session.files.get("fullmag_shard_parameters.json").ok_or(StatusCode::BAD_REQUEST)?
        ).map_err(|_| StatusCode::BAD_REQUEST)?;
        let script = String::from_utf8_lossy(
            session.files.get("shard.py").ok_or(StatusCode::BAD_REQUEST)?
        ).into_owned();
        (params, session.shard_id.clone(), session.fmr_imported.clone(), script)
    };
    let case = params["case_index"].as_u64().ok_or(StatusCode::BAD_REQUEST)? as usize;
    let stage = params["fmr_stage"].as_str().ok_or(StatusCode::BAD_REQUEST)?;
    let first = params["frequency_band"]["start_index"].as_u64().map(|n| n as usize);
    let input = imported.as_ref().map(|pin| pin.hash.clone());
    let script_bound = imported.as_ref().is_none_or(|pin|
        script.contains(&pin.hash) && script.contains(&format!("fem-relax-{}", pin.case))
    );
    let valid_seed = match (stage, case, imported.as_ref()) {
        ("relax", 0, None) => true,
        ("relax", n, Some(pin)) if n > 0 => pin.case == n - 1,
        ("rf", n, Some(pin)) => pin.case == n,
        _ => false,
    };
    if !valid_seed || !script_bound {
        return Err(StatusCode::CONFLICT);
    }
    harness.timeline.lock().unwrap().push((shard.clone(), true));

    // Hold the first band until the next Relax has completed. The other
    // worker must finish the second band and then claim that Relax.
    if stage == "rf" && case == 0 && first == Some(0) {
        harness.first_band_started.store(true, Ordering::SeqCst);
        harness.notify.notify_waiters();
        harness.wait_for(&harness.second_relax_finished).await?;
    } else if stage == "rf" && case == 0 {
        harness.wait_for(&harness.first_band_started).await?;
    }

    let (output, output_hash) = if stage == "relax" {
        let (payload, hash) = signed_handoff(case, input.as_deref());
        (payload, Some(hash))
    } else {
        let hz = params["fmr_frequencies_hz"].as_array().ok_or(StatusCode::BAD_REQUEST)?;
        let indices = params["fmr_frequency_indices"].as_array().ok_or(StatusCode::BAD_REQUEST)?;
        if hz.len() != indices.len() {
            return Err(StatusCode::BAD_REQUEST);
        }
        let points: Vec<_> = hz.iter().zip(indices).enumerate().map(|(ordinal, (freq, index))| {
            let index = index.as_u64().unwrap() as usize;
            json!({
                "frequency_index":ordinal, "frequency_hz":freq,
                "absorbed_power_density":(case * 1000 + index + 1) as f64,
                "physical_power_density":true, "susceptibility_re":0.1, "susceptibility_im":0.2,
                "susceptibility_provenance":null, "absorption_provenance":null,
                "relative_residual_l2_norm":1e-10, "solver_relative_tolerance":1e-8,
                "converged":true
            })
        }).collect();
        let equilibrium = sha256_hex(format!("equilibrium-{case}").as_bytes());
        let source = sha256_hex(format!("source-{shard}").as_bytes());
        (json!({
            "schema_version":"fullmag.fmr.band.v1", "case_index":case,
            "run_id":format!("run-{shard}"), "command_id":"cmd-1",
            "stage_id":params["stage_id"], "generation_id":format!("generation-{shard}"),
            "source_content_sha256":source, "equilibrium_sha256":equilibrium,
            "handoff_sha256":input, "resolved_execution":{"backend":"fem","device":"cpu"},
            "points":points
        }), None)
    };
    st.session.lock().unwrap().fmr_output = Some(output);
    harness.executions.lock().unwrap().push(Execution {
        shard: shard.clone(), case, first, input, output: output_hash, script_bound,
    });
    harness.timeline.lock().unwrap().push((shard, false));
    if stage == "relax" && case == 1 {
        harness.second_relax_finished.store(true, Ordering::SeqCst);
        harness.notify.notify_waiters();
    }
    Ok(())
}

fn two_field_scene() -> SceneDocument {
    let sweep = SweepLoopNode {
        id: "sweep_fmr".into(),
        label: "Two-field FMR".into(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![build_bias_field_axis(2)],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::PipelinedContinuation {
            carry_ports: vec![PortCarryRule {
                from_stage_id: "relax".into(),
                from_port: "final_state".into(),
                to_stage_id: "relax".into(),
                to_port: "initial_state".into(),
            }],
            rollback_supervisor: None,
            sequential_prefix_until_stage_id: "relax".into(),
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![
            make_primitive("relax", StudyPrimitiveStageKind::Relax),
            StudyPipelineNode::Primitive(PrimitiveStageNode {
                id: "rf".into(),
                label: "Driven FMR".into(),
                enabled: true,
                notes: None,
                source: None,
                stage_kind: StudyPrimitiveStageKind::FrequencyResponse,
                payload: BTreeMap::from([
                    ("frequency_values_hz".into(), json!((0..=300).map(|i| 1e9 + f64::from(i) * 1e7).collect::<Vec<_>>())),
                    ("frequency_equilibrium_source".into(), "relax".into()),
                    ("frequency_observable".into(), "absorbed_power_density".into()),
                ]),
            }),
        ],
    };
    let mut scene = build_scene_with_sweep(sweep);
    scene.study.requested_precision = "double".into();
    scene.study.requested_mode = "strict".into();
    scene
}

#[test]
fn fmr_pilot_sizes_parallel_bands_and_respects_the_relax_chain() {
    let mut req = base_submit_request(10, Partition::ProximaCpu, RequestedDevice::Cpu);
    req.pilot_only = true;
    let (mut plan, pool) = compile_study_sweep_pool_request(&two_field_scene(), &req).unwrap();
    assert_eq!((plan.total_cases, pool.tasks.len()), (2, 3));
    let shards: Vec<_> = pool.tasks.iter().zip([2000, 10000, 8000]).map(|(task, ms)| {
        json!({"shard_id":task.shard_id,"label":"pilot","status":"completed",
               "attempts":1,"elapsed_ms":ms,"output_files":[]})
    }).collect();
    let mut detail: MicroLabPoolDetail = serde_json::from_value(json!({
        "pool_id":"pilot","name":"FMR","status":"completed","project_id":44,
        "partition":"proxima-cpu","requested_device":"cpu","failure_policy":"continue_independent",
        "max_workers":1,"num_cpus":10,"memory_gb":24,"time_limit":"01:00:00",
        "total_tasks":3,"completed_tasks":3,"running_tasks":0,"failed_tasks":0,
        "queued_tasks":0,"output_directory":"/results","shards":shards,
        "workers":[],"created_at_ms":1,"updated_at_ms":20001,"ended_at_ms":20001
    })).unwrap();

    // Four RF slots are legal. Relax 1 can start at 2 s and its last band ends at 14 s.
    for (cap, workers, seconds) in [(10, 4, 14), (3, 3, 18), (2, 2, 22), (1, 1, 40)] {
        plan.requested_max_workers = cap;
        let estimate = estimate_pilot_sizing(&plan, &detail).unwrap();
        assert_eq!(estimate.measured_wall_ms, 20000);
        assert_eq!((estimate.recommended_workers, estimate.estimated_full_sweep_wall_s),
                   (workers, seconds));
    }
    plan.requested_max_workers = 10;
    plan.dag_effective_max_parallelism = 2;
    assert_eq!(estimate_pilot_sizing(&plan, &detail).unwrap().recommended_workers, 2);
    // A long prefix leaves no work for a fourth worker.
    plan.dag_effective_max_parallelism = 4;
    detail.shards[0].elapsed_ms = Some(15000);
    let estimate = estimate_pilot_sizing(&plan, &detail).unwrap();
    assert_eq!((estimate.recommended_workers, estimate.estimated_full_sweep_wall_s), (3, 40));
    // A local pilot proves just one slot. Never promise extra local allocations.
    detail.project_id = 0;
    let local = estimate_pilot_sizing(&plan, &detail).unwrap();
    assert_eq!((local.recommended_workers, local.estimated_full_sweep_wall_s), (1, 66));
    detail.shards[2].elapsed_ms = None;
    assert!(estimate_pilot_sizing(&plan, &detail).is_none());
    detail.shards[2].elapsed_ms = Some(8000);
    plan.total_cases = 1000;
    assert!(estimate_pilot_sizing(&plan, &detail).is_none());
}

#[tokio::test]
async fn two_field_fmr_bands_keep_their_own_handoff_across_parallel_relaxation() {
    let temp = tempfile::tempdir().unwrap();
    let fmr = Arc::new(Harness::default());
    let mut shared = SharedTestHarness::new();
    Arc::get_mut(&mut shared).unwrap().fmr = Some(fmr.clone());
    let mut endpoints = Vec::new();
    let mut servers = Vec::new();
    for slot in 0..2 {
        let token = format!("worker_fmr_{slot}_0123456789abcdef01234567");
        let (url, handle) = spawn_fake_worker_server(slot, &token, shared.clone()).await;
        endpoints.push((url, token));
        servers.push(handle);
    }
    let driver = Arc::new(MockSlurmDriver::new(endpoints));
    let manager = Arc::new(PoolManager::with_driver_and_policy(
        driver.clone(),
        PoolFsPolicy::for_roots(vec![temp.path().to_path_buf()]),
        fast_timings(),
    ));
    let orchestrator = StudyDagOrchestrator::new(manager);
    let scene = two_field_scene();
    let mut req = base_submit_request(10, Partition::ProximaCpu, RequestedDevice::Cpu);
    req.fmr_mesh_nodes = Some(100_000);
    req.memory_gb = 96;
    let preview = plan_study_sweep_dag(&scene, &req).expect("FMR plan");
    assert_eq!(preview.dag_effective_max_parallelism, 4);
    assert_eq!(preview.effective_max_workers, 4);
    assert_eq!(preview.total_dag_shards, 6);
    assert_eq!(preview.fmr_frequency_bands.len(), 2);
    assert_eq!((preview.fmr_frequency_bands[0].start_index, preview.fmr_frequency_bands[0].end_index_exclusive), (0, 151));
    assert_eq!((preview.fmr_frequency_bands[1].start_index, preview.fmr_frequency_bands[1].end_index_exclusive), (151, 301));

    req.max_workers = 2;
    let submitted = orchestrator.submit_scene_sweep_direct(
        &scene, req, TEST_OWNER_ID, TEST_USERNAME.into(), TEST_ACCESS_TOKEN.into(),
    ).await.expect("submit FMR");
    assert_eq!(submitted.plan.effective_max_workers, 2);
    let finished = wait_for_terminal_run(&orchestrator, &submitted.pool_id).await;
    assert_eq!(finished.pool.status, PoolStatus::Completed);
    assert_eq!(finished.pool.completed_tasks, 6);
    assert!(fmr.interrupted_poll.load(Ordering::SeqCst));
    assert!(finished.pool.shards.iter().all(|shard| shard.attempts == 1));
    assert!(finished.pool.workers.iter().all(|w| w.status == "released"));
    let hooks = orchestrator.recorded_shard_events(&submitted.pool_id, TEST_OWNER_ID).unwrap();
    assert_eq!(hooks.len(), 6);
    assert!(hooks.iter().all(|(_, status)| *status == ShardStatus::Completed));

    // Both workers need field 0. Its second band and the next Relax share
    // one worker and must not import the same signed envelope twice.
    let imports = fmr.imports.lock().unwrap().clone();
    assert_eq!(imports.iter().filter(|(_, case)| *case == 0).count(), 2);
    assert_eq!(imports.iter().collect::<std::collections::HashSet<_>>().len(), imports.len());
    let executions = fmr.executions.lock().unwrap().clone();
    assert_eq!(executions.len(), 6);
    let relax = |case| executions.iter().find(|e| e.case == case && e.first.is_none()).unwrap();
    let band = |case, first| executions.iter().find(|e| e.case == case && e.first == Some(first)).unwrap();
    let first = relax(0).output.as_ref().unwrap();
    let second = relax(1).output.as_ref().unwrap();
    assert_ne!(first, second);
    assert_eq!(relax(1).input.as_ref(), Some(first));
    for (case, expected) in [(0, first), (1, second)] {
        for start in [0, 151] {
            assert_eq!(band(case, start).input.as_ref(), Some(expected));
            assert!(band(case, start).script_bound);
        }
    }
    assert!(relax(1).script_bound);
    let timeline = fmr.timeline.lock().unwrap();
    let at = |shard: &str, started| timeline.iter().position(|(id, start)| id == shard && *start == started).unwrap();
    assert!(at(&relax(0).shard, false) < at(&band(0, 0).shard, true));
    assert!(at(&band(0, 0).shard, true) < at(&relax(1).shard, false));
    assert!(at(&relax(1).shard, false) < at(&band(0, 0).shard, false));
    assert!(at(&band(0, 151).shard, false) < at(&relax(1).shard, true));
    drop(timeline);

    let root = std::path::Path::new(&finished.pool.output_directory)
        .join(finished.fmr_map_directory.as_ref().unwrap());
    for row in 0..2 {
        let mask = fs::read(root.join(format!("mask/c/{row}/0"))).unwrap();
        assert_eq!(mask, vec![1; 301]);
        let power = fs::read(root.join(format!("absorbed_power_density/c/{row}/0"))).unwrap();
        let values: Vec<_> = power.chunks_exact(8)
            .map(|b| f64::from_le_bytes(b.try_into().unwrap())).collect();
        assert_eq!(values, (0..301).map(|i| (row * 1000 + i + 1) as f64).collect::<Vec<_>>());
        let manifest: Value = serde_json::from_slice(
            &fs::read(root.join(format!("manifest/{row}.json"))).unwrap()
        ).unwrap();
        assert_eq!(manifest["handoff_sha256"], if row == 0 { first.as_str() } else { second.as_str() });
        assert_eq!(manifest["complete"], true);
        assert_eq!(manifest["bands"].as_array().unwrap().len(), 2);
    }
    // The checkpoint fixes the band boundaries. A smaller allocation must
    // be rejected before reserving any new worker or replacing a row.
    let rejected = orchestrator.retry_run_direct(
        &submitted.pool_id,
        TEST_OWNER_ID,
        TEST_USERNAME.into(),
        TEST_ACCESS_TOKEN.into(),
        RetryStudySweepCasesRequest {
            case_ids: Some(vec!["case_0001".into()]),
            memory_gb: Some(24),
            ..Default::default()
        },
    ).await.expect_err("the 151-point band needs more than 24 GiB at 100k nodes");
    assert_eq!(rejected.code.as_deref(), Some("microlab_study_sweep_invalid"));
    assert!(rejected.message.contains("78"), "{}", rejected.message);
    assert_eq!(fs::read(root.join("mask/c/1/0")).unwrap(), vec![1; 301]);

    let mut allocated = driver.enqueued_tasks.lock().unwrap().clone();
    let mut released = driver.cancelled_tasks.lock().unwrap().clone();
    allocated.sort_unstable();
    released.sort_unstable();
    assert_eq!(allocated.len(), 2);
    assert_eq!(released, allocated);
    for server in servers {
        server.abort();
    }
}
