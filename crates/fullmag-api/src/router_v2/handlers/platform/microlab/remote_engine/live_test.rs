// Opt-in integration gate. The managed service supplies the packaged CLI,
// Node, the MicroLab engine module and a disposable loopback directory.
// Only Slurm/task auth are mocked. No cluster, real token or live API is used.

#[tokio::test]
#[ignore = "requires FULLMAG_TEST_ENGINE_CLI and FULLMAG_TEST_ENGINE_MODULE in a managed DEV backend"]
async fn packaged_study_roundtrips_final_magnetization_and_erases_only_acknowledged_temporary_results(
) {
    use std::process::Stdio;
    use tokio::io::AsyncBufReadExt;
    let module = std::env::var("FULLMAG_TEST_ENGINE_MODULE").unwrap();
    let cli = std::env::var("FULLMAG_TEST_ENGINE_CLI").unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let scratch = temp.path().join("scratch");
    fs::create_dir(&scratch).unwrap();
    let mut node = tokio::process::Command::new("node");
    let mut server = node.arg("-e").arg(r#"
        const { createTemporaryEngine } = require(process.argv[1]);
        const env = {...process.env,FULLMAG_SERVE_SLURM_CPU:'1',FULLMAG_SERVE_SLURM_GPU:'0',
          FULLMAG_STATE_ROOT:process.argv[4],FULLMAG_API_PORT:'1'};
        const gateway = createTemporaryEngine({
          output:process.argv[2], launcher:process.argv[3], env,
          authorize:req=>req.headers.authorization==='Bearer test_worker_token_0123456789abcdef0123456789'
        });
        gateway.listen(0,'127.0.0.1',()=>console.log(gateway.address().port));
    "#).arg(module).arg(&scratch).arg(cli).arg(temp.path().join("state"))
        .kill_on_drop(true).stdout(Stdio::piped()).spawn().unwrap();
    let mut lines = tokio::io::BufReader::new(server.stdout.take().unwrap()).lines();
    let port: u16 = lines.next_line().await.unwrap().unwrap().parse().unwrap();
    tokio::spawn(async move {
        while let Ok(Some(line)) = lines.next_line().await {
            eprintln!("{line}");
        }
    });
    let driver = Arc::new(FakeDriver::new(format!("http://127.0.0.1:{port}")));
    let sessions = Arc::new(MicroLabSessions::with_authenticator(Arc::new(StubAuth {
        expires_at_ms: unix_time_ms() + 3_600_000,
    })));
    let handle = sessions
        .create("cli_valid_token_0123456789abcdef")
        .await
        .unwrap()
        .session_handle;
    let (session, user) = sessions.revalidate_session(&handle).await.unwrap();
    let coord = Arc::new(HybridEngineCoordinator::for_tests(
        sessions,
        driver.clone(),
        PoolFsPolicy::for_tests(vec![temp.path().to_owned()]),
        PoolTimingConfig::default(),
        None,
        true,
    ));
    let mut policy = RemoteEnginePolicy::default();
    policy.local_lane = LocalExecutionLane::FdmCpu;
    policy.pcss_defaults.project_id = Some(42);
    policy.pcss_defaults.partition = Partition::Standard;
    policy.pcss_defaults.requested_device = RequestedDevice::Cpu;
    policy
        .stage_kind_routes
        .insert("run".into(), EngineTarget::PcssPerCompute);
    coord.inner.lock().unwrap().policy = policy.clone();
    let example = root.join("examples/fdm_cpu_relax_smoke.py");
    let mut source = fs::read_to_string(&example).unwrap();
    source.push_str("\nstudy.stages.add_run(4e-13, stage_id='dynamics')\n");
    source.push_str("study.stages.add_relax(algorithm='llg_overdamped',dt=1e-13,tolA=1e-4,max_steps=2,stage_id='finish')\n");
    let scene = crate::script::export_scene_document_from_source_snapshot(
        root,
        temp.path(),
        &example,
        source.as_bytes(),
    )
    .unwrap()
    .scene_document;
    let mut request: CreateHybridRunRequest = serde_json::from_value(serde_json::json!({
        "name":"handoff","workspace_project_id":"local",
        "current_study":{"session_id":"local","request_id":Uuid::new_v4(),"scene_revision":scene.revision},
    })).unwrap();
    request.stages = study::export(root, temp.path(), temp.path(), &scene, &policy).unwrap();
    assert_eq!(request.stages.len(), 3);
    // Exercise both proxy limits (32 MiB requests and 64 MiB responses),
    // including the final short part, using the worker's verified input mirror.
    let payload = temp.path().join("transfer.bin");
    let payload_size = 65 * 1024 * 1024 + 3;
    fs::File::create(&payload)
        .unwrap()
        .set_len(payload_size)
        .unwrap();
    request.stages[1].input_assets.push(
        serde_json::from_value(serde_json::json!({
            "remote_name":"transfer.bin", "local_path":payload
        }))
        .unwrap(),
    );
    let response = coord
        .start_frozen_run(request, policy, handle, user, session.access_token.clone(), None)
        .unwrap();
    let entry = coord.find_owned_run(&response.run_id, 42).unwrap();
    let finished = tokio::time::timeout(Duration::from_secs(90), async {
        loop {
            let detail = build_run_detail(&entry).unwrap();
            if detail.status.is_terminal() {
                break detail;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        finished.status,
        HybridRunStatus::Completed,
        "{:?}",
        finished
            .stages
            .iter()
            .map(|s| (&s.stage_kind, &s.status, &s.error_summary))
            .collect::<Vec<_>>()
    );
    assert_eq!(finished.handoffs.len(), 2);
    for handoff in &finished.handoffs {
        assert_eq!(handoff.artifacts, ["results.zarr/artifacts/m_final.json"]);
    }
    let roots: Vec<_> = finished
        .stages
        .iter()
        .map(|stage| {
            assert_eq!(
                stage.resolved_execution.as_ref().unwrap()["effective_execution"]["device"],
                "cpu"
            );
            Path::new(stage.checkpoint_path.as_ref().unwrap())
                .parent()
                .unwrap()
        })
        .collect();
    let copied = roots[1].join("transfer.bin");
    assert_eq!(fs::metadata(&copied).unwrap().len(), payload_size);
    assert_eq!(fs::read(&copied).unwrap(), fs::read(&payload).unwrap());
    for pair in roots.windows(2) {
        let state = |dir: &Path, name: &str| {
            let file = dir.join(format!("results.zarr/artifacts/m_{name}.json"));
            serde_json::from_slice::<serde_json::Value>(&fs::read(&file).unwrap()).unwrap()
        };
        let previous = state(pair[0], "final");
        let initial = state(pair[1], "initial");
        // The next CLI invocation has its own clock, step counter and provenance.
        // Its unit-vector normalisation can round the state by a few f64 ulps.
        for key in ["layout", "observable", "state_identity", "unit"] {
            assert_eq!(previous[key], initial[key], "changed {key} during handoff");
        }
        let vectors = |object: &serde_json::Value| {
            serde_json::from_value::<Vec<[f64; 3]>>(object["values"].clone()).unwrap()
        };
        let before = vectors(&previous);
        let after = vectors(&initial);
        assert!(
            before.iter().any(|m| m[2].abs() > 1e-8),
            "state must have evolved"
        );
        assert_eq!(before.len(), after.len());
        for (i, (a, b)) in before
            .iter()
            .flatten()
            .zip(after.iter().flatten())
            .enumerate()
        {
            assert!(
                (a - b).abs() <= 16.0 * f64::EPSILON,
                "magnetization component {i} changed: {a} versus {b}"
            );
        }
    }
    assert_eq!(driver.next_task_id.load(Ordering::SeqCst), 701);
    assert_eq!(*driver.cancelled_tasks.lock().unwrap(), [700]);
    assert!(fs::read_dir(scratch).unwrap().next().is_none());
    server.kill().await.unwrap();
}
