//! Materialize authenticated MicroLab outputs with the normal Fullmag Zarr
//! writer. No remote names or paths are accepted as local filenames.
use super::sha256_hex;
use fullmag_ir::{AutosaveFormatIR, AutosaveLayoutIR};
use fullmag_runner::autosave_storage::{AutosaveTargetState, StageSampleCoordinate};
use fullmag_runner::autosave_zarr::ZarrAutosaveWriter;
use fullmag_workspace_inspect::manifest::{
    collect_outputs, write_run_manifest, RunManifest, RunSource, StageSummary,
};
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::path::Path;
use uuid::Uuid;

const SCHEMA: &str = "fullmag.microlab.study_bridge.v1";
const TRAJECTORY: &str = "time_s,exchange_j,zeeman_j,demag_j,max_torque,max_unit_error,mx,my,mz";
const RESOURCES: &str = "rank,solve_seconds,peak_rss_kib";

fn io(e: std::io::Error) -> String {
    format!("Cannot persist MPI study output: {e}")
}

fn checked_file(root: &Path, receipt: &Value, name: &str, max: u64) -> Result<Vec<u8>, String> {
    let descriptor = &receipt["files"][name];
    let size = descriptor["size"]
        .as_u64()
        .filter(|n| *n > 0 && *n <= max)
        .ok_or("Invalid MPI output size.")?;
    #[cfg(unix)]
    let bytes = super::shared::read_beneath(root, &format!("mpi-attempt/mpi/{name}"), size)?;
    #[cfg(not(unix))]
    let bytes = {
        use std::io::Read;
        let mut bytes = Vec::new();
        super::execution::regular_file(&root.join("mpi-attempt/mpi").join(name))?
            .take(size + 1)
            .read_to_end(&mut bytes)
            .map_err(io)?;
        bytes
    };
    if bytes.len() as u64 != size || descriptor["sha256"] != sha256_hex(&bytes) {
        return Err(format!("MPI output verification failed for {name}."));
    }
    Ok(bytes)
}

fn count(value: &Value, maximum: u64) -> Result<usize, String> {
    value
        .as_u64()
        .filter(|n| (1..=maximum).contains(n))
        .map(|n| n as usize)
        .ok_or_else(|| "Invalid CPU MPI dimensions.".into())
}

fn word(record: &[u8], i: usize) -> [u8; 8] {
    record[i * 8..(i + 1) * 8]
        .try_into()
        .expect("fixed-width MPI record")
}

fn decode_field(r: &Value, model: &[u8], fields: &[u8]) -> Result<(Value, Vec<[f64; 3]>), String> {
    let desc = &r["model"];
    let mut ids = Vec::new();
    let mut active = Vec::new();
    let layout = match r["engine"].as_str() {
        Some("fdm") => {
            let cells: [usize; 3] =
                serde_json::from_value(desc["cells"].clone()).map_err(|_| "Invalid grid.")?;
            let spacing: [f64; 3] = serde_json::from_value(desc["spacing_m"].clone())
                .map_err(|_| "Invalid spacing.")?;
            let origin: [f64; 3] = serde_json::from_value(r["grid_origin_m"].clone())
                .map_err(|_| "Missing grid origin.")?;
            if !cells.iter().all(|n| (1..=512).contains(n))
                || cells.iter().product::<usize>() * 40 != model.len()
                || !spacing.iter().all(|v| *v > 0. && v.is_finite())
                || !origin.iter().all(|v| v.is_finite())
            {
                return Err("Grid and MPI payload disagree.".into());
            }
            for (id, cell) in model.chunks_exact(40).enumerate() {
                ids.push(id as u64);
                active.push(f64::from_le_bytes(word(cell, 1)) > 0.);
            }
            let mut grid = json!({"backend":"fdm","origin_m":origin,"grid_cells":cells,"cell_size":spacing,
                "total_cell_count":ids.len(),"active_mask_present":true,"active_mask":active});
            grid["grid_fingerprint"] = json!(sha256_hex(
                &serde_json::to_vec(&grid).map_err(|e| e.to_string())?
            ));
            grid
        }
        Some("fem") => {
            let nv = count(&desc["nvertices"], 100_000)?;
            let nt = count(&desc["ntets"], 200_000)?;
            if model.len() != (nv + nt) * 48 {
                return Err("Tet4 payload size mismatch.".into());
            }
            let mut mask = vec![false; nv];
            let mut topology = Vec::new();
            for node in model[..nv * 48].chunks_exact(48) {
                topology.extend_from_slice(&node[..24]);
            }
            for tet in model[nv * 48..].chunks_exact(48) {
                let magnetic = f64::from_le_bytes(word(tet, 5)) > 0.;
                topology.extend_from_slice(&tet[..32]);
                topology.push(u8::from(magnetic));
                for k in 0..4 {
                    let vertex = usize::try_from(u64::from_le_bytes(word(tet, k)))
                        .map_err(|_| "Invalid vertex.")?;
                    *mask.get_mut(vertex).ok_or("Invalid Tet4 vertex.")? |= magnetic;
                }
            }
            ids.extend(
                mask.iter()
                    .enumerate()
                    .filter_map(|(i, &on)| on.then_some(i as u64)),
            );
            active.resize(ids.len(), true);
            json!({"backend":"fem","fe_order":1,"n_nodes":ids.len(),"n_elements":nt,
                "geometry_node_count":nv,"global_vertex_ids":ids,"topology_fingerprint":sha256_hex(&topology)})
        }
        _ => return Err("Only FEM and FDM fields can be published.".into()),
    };
    if !active.iter().any(|v| *v) || fields.len() != ids.len() * 32 {
        return Err("Missing magnetic samples.".into());
    }
    let mut values = Vec::with_capacity(ids.len());
    for ((id, on), record) in ids.into_iter().zip(active).zip(fields.chunks_exact(32)) {
        let m: [f64; 3] = std::array::from_fn(|i| f64::from_le_bytes(word(record, i + 1)));
        let norm = m.iter().map(|x| x * x).sum::<f64>().sqrt();
        if u64::from_le_bytes(word(record, 0)) != id
            || !norm.is_finite()
            || if on {
                (norm - 1.).abs() > 1e-8
            } else {
                m != [0.; 3]
            }
        {
            return Err("Invalid global ID or magnetization in MPI field.".into());
        }
        values.push(m);
    }
    Ok((layout, values))
}

#[cfg(unix)]
fn verified_initial(
    root: &Path,
    receipt: &Value,
    identity: &Value,
    layout: &Value,
    model: &[u8],
) -> Result<Vec<[f64; 3]>, String> {
    #[derive(serde::Deserialize)]
    struct Previous {
        state_identity: Value,
        values: Vec<[f64; 3]>,
    }
    let bytes =
        super::shared::read_beneath(root, "mpi-attempt/handoff/m_final.json", 128 * 1024 * 1024)?;
    if receipt["handoff"]["files"]["m_final.json"] != sha256_hex(&bytes) {
        return Err("The previous magnetic field has changed.".into());
    }
    let previous: Previous = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if &previous.state_identity != identity
        || identity["sample_count"] != previous.values.len() as u64
    {
        return Err("MPI continuation layout changed.".into());
    }
    for (i, vector) in previous.values.iter().enumerate() {
        let start = if layout["backend"] == "fem" {
            let id = layout["global_vertex_ids"][i]
                .as_u64()
                .ok_or("Missing FEM vertex ID.")?;
            id as usize * 48 + 24
        } else {
            i * 40 + 16
        };
        let row = model
            .get(start..start + 24)
            .ok_or("Missing MPI initial state.")?;
        if vector
            .iter()
            .enumerate()
            .any(|(axis, v)| word(row, axis) != v.to_le_bytes())
        {
            return Err("MPI solver input does not match the previous final field.".into());
        }
    }
    Ok(previous.values)
}

fn table<const N: usize>(
    data: &[u8],
    header: &str,
    expected: usize,
) -> Result<Vec<[f64; N]>, String> {
    let mut lines = std::str::from_utf8(data)
        .map_err(|_| "Invalid MPI CSV.")?
        .lines();
    if lines.next() != Some(header) {
        return Err("MPI table header mismatch.".into());
    }
    let mut rows = Vec::with_capacity(expected);
    for line in lines {
        let mut cols = line.split(',');
        let mut row = [0.; N];
        for val in &mut row {
            *val = cols
                .next()
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|v| v.is_finite())
                .ok_or("Invalid MPI scalar.")?;
        }
        if cols.next().is_some() || rows.len() >= expected {
            return Err("Unexpected MPI table data.".into());
        }
        rows.push(row);
    }
    if rows.len() != expected {
        return Err("Incomplete MPI table.".into());
    }
    Ok(rows)
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-10 * a.abs().max(b.abs())
}

/// The bridge checks the MicroLab signatures and job identity. Recheck the
/// frozen input, sizes, result hashes, ordinals and scientific summary here
/// before exposing any final result directory to workspace discovery.
pub(super) fn publish(
    root: &Path,
    r: &Value,
    revision: u64,
    run_id: Uuid,
    scene_sha: &str,
    stage_id: &str,
    authored_device: &str,
) -> Result<Value, String> {
    if !super::mpi_study::valid_stage_id(stage_id) {
        return Err("Invalid MPI stage name.".into());
    }
    if !matches!(authored_device, "cpu" | "auto") {
        return Err("Invalid authored device for CPU MPI.".into());
    }
    let model = &r["model"];
    let summary = &r["summary"];
    let steps = count(&r["steps"], 100_000)?;
    let dt = r["dt_s"]
        .as_f64()
        .filter(|v| (1e-21..=1e-9).contains(v))
        .ok_or("Invalid MPI interval.")?;
    let ranks = count(&r["ranks"], 30)?;
    let nodes = count(&r["nodes"], 15)?;
    let n = count(&r["count"], 1_048_576)?;
    let allocation = &r["spec"]["allocation"];
    let started = r["started_at"]
        .as_str()
        .filter(|s| chrono::DateTime::parse_from_rfc3339(s).is_ok())
        .ok_or("Missing MPI start time.")?;
    if r["schema"] != SCHEMA
        || r["run_id"] != run_id.to_string()
        || r["scene_revision"] != revision
        || r["scene_sha256"] != scene_sha
        || scene_sha.len() != 64
        || model["schema"] != "fullmag.cpu_mpi.model.v2"
        || model["engine"] != r["engine"]
        || model["steps"] != r["steps"]
        || model["dt_s"] != r["dt_s"]
        || !matches!(model["integrator"].as_str(), Some("rk4" | "rk45"))
        || summary["steps"] != r["steps"]
        || allocation["nodes"] != r["nodes"]
        || nodes * count(&allocation["ranks_per_node"], 2)? != ranks
        || r["files"].as_object().map(|m| m.len()) != Some(4)
        || ["solve_id", "request_id"].iter().any(|key| {
            r[*key]
                .as_str()
                .and_then(|s| Uuid::parse_str(s).ok())
                .is_none_or(|id| id.is_nil())
        })
        || r["task_id"].as_u64().unwrap_or(0) == 0
        || r["expected_slurm_job_id"]
            .as_str()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0)
            == 0
        || r["expected_attempt_id"].as_str().is_none_or(str::is_empty)
    {
        return Err("MPI receipt does not identify this run.".into());
    }
    let payload = checked_file(root, r, "model.bin", 40 * 1_048_576)?;
    if model["payload_sha256"] != r["files"]["model.bin"]["sha256"]
        || model["payload_bytes"] != payload.len() as u64
    {
        return Err("MPI model identity changed.".into());
    }
    let raw = checked_file(root, r, "fields.bin", n as u64 * 32)?;
    let (layout, values) = decode_field(r, &payload, &raw)?;
    if values.len() != n {
        return Err("MPI field count mismatch.".into());
    }
    let csv = checked_file(root, r, "trajectory.csv", 32 * 1024 * 1024)?;
    let resources = checked_file(root, r, "resources.csv", 8192)?;
    let rows = table::<9>(&csv, TRAJECTORY, steps)?;
    let usage = table::<3>(&resources, RESOURCES, ranks)?;
    let last = rows.last().ok_or("Empty trajectory.")?;
    let peak = usage.iter().map(|row| row[2]).fold(0., f64::max);
    let elapsed = usage.iter().map(|row| row[1]).fold(0., f64::max);
    let energy = summary["energy_j"]
        .as_f64()
        .ok_or("Missing total energy.")?;
    let scale = last[1].abs() + last[2].abs() + last[3].abs();
    if usage
        .iter()
        .enumerate()
        .any(|(i, row)| row[0] != i as f64 || row[1] <= 0. || row[2] <= 0. || row[2].fract() != 0.)
        || !close(peak, summary["peak_rss_kib"].as_f64().unwrap_or(-1.))
        || !close(elapsed, summary["solve_seconds"].as_f64().unwrap_or(-1.))
        || rows
            .iter()
            .enumerate()
            .any(|(i, row)| !close(row[0], (i + 1) as f64 * dt) || !(0.0..=1e-8).contains(&row[5]))
        || !close(last[0], summary["time_s"].as_f64().unwrap_or(-1.))
        || (last[1] + last[2] + last[3] - energy).abs() > 1e-12 * scale
        || (0..3).any(|i| {
            summary["mean_m"][i]
                .as_f64()
                .is_none_or(|v| !close(v, last[i + 6]))
        })
    {
        return Err("MPI samples disagree with the signed result.".into());
    }
    let staging = tempfile::Builder::new()
        .prefix(".mpi-stage-")
        .tempdir_in(root)
        .map_err(io)?;
    let mut writer = ZarrAutosaveWriter::new(staging.path());
    let mut state = AutosaveTargetState::new("results");
    let resolved = json!({"backend":r["engine"],"device":"cpu","precision":"double","mode":"strict","parallelism":"mpi",
        "execution_engine":format!("{}_cpu_mpi",r["engine"].as_str().unwrap_or_default()),
        "allocation":allocation,"microlab_mode":r["spec"]["mode"],"solve_id":r["solve_id"],
        "task_id":r["task_id"],"job":r["expected_slurm_job_id"],"ranks":ranks});
    let mut provenance = json!({"execution":resolved,"scene_sha256":scene_sha,"revision":revision,
        "integrator":model["integrator"],"sample_interval_s":dt,"field_samples":"final_only",
        "step_kind":"sampling_interval","model_sha256":model["payload_sha256"]});
    if !r["handoff"].is_null() {
        provenance["handoff"] = r["handoff"].clone();
    }
    state.begin_stage(
        &mut writer,
        stage_id,
        AutosaveLayoutIR::Continuous,
        AutosaveFormatIR::Zarr,
        TRAJECTORY.split(',').map(str::to_string).collect(),
        vec!["m".into()],
    )?;
    state.update_active_provenance(provenance.clone())?;
    for row in &rows {
        state.append_table_row(
            &mut writer,
            StageSampleCoordinate::PhysicalTime { time_s: row[0] },
            row,
        )?;
    }
    state.append_field_sample(
        &mut writer,
        StageSampleCoordinate::PhysicalTime { time_s: last[0] },
        "m",
        values.as_flattened(),
    )?;
    state.finish_stage(&mut writer)?;
    let store = writer.store_path("results");
    drop(writer);
    let artifacts = store.join("artifacts");
    fs::create_dir(&artifacts).map_err(io)?;
    for (name, bytes) in [
        ("scalars.csv", &csv[..]),
        ("resources.csv", &resources[..]),
        ("model.bin", &payload[..]),
    ] {
        fs::write(artifacts.join(name), bytes).map_err(io)?;
    }
    fs::write(
        artifacts.join("mpi.json"),
        serde_json::to_vec(r).map_err(|e| e.to_string())?,
    )
    .map_err(io)?;
    // Sampling intervals are not adaptive solver steps. No integrator state
    // is exported; a zero solver_dt denotes an unknown final RK45 substep.
    let identity = json!({"schema_version":"magnetization_state.v1","backend":r["engine"],"sample_count":n,
        "layout_sha256":sha256_hex(&serde_json::to_vec(&layout).map_err(|e|e.to_string())?)});
    #[derive(serde::Serialize)]
    struct Field<'a> {
        observable: &'a str,
        unit: &'a str,
        step: usize,
        time: f64,
        solver_dt: f64,
        layout: Value,
        provenance: Value,
        state_identity: Value,
        values: &'a [[f64; 3]],
    }
    #[cfg(unix)]
    if !r["handoff"].is_null() {
        let initial = verified_initial(root, r, &identity, &layout, &payload)?;
        let mut start = std::io::BufWriter::new(
            fs::File::create_new(artifacts.join("m_initial.json")).map_err(io)?,
        );
        let mut origin = provenance.clone();
        origin["field_samples"] = json!("initial");
        serde_json::to_writer(
            &mut start,
            &Field {
                observable: "m",
                unit: "1",
                step: 0,
                time: 0.,
                solver_dt: 0.,
                layout: layout.clone(),
                provenance: origin,
                state_identity: identity.clone(),
                values: &initial,
            },
        )
        .map_err(|e| e.to_string())?;
        start.flush().map_err(io)?;
    }
    let mut out =
        std::io::BufWriter::new(fs::File::create_new(artifacts.join("m_final.json")).map_err(io)?);
    serde_json::to_writer(
        &mut out,
        &Field {
            observable: "m",
            unit: "1",
            step: steps,
            time: last[0],
            solver_dt: if model["integrator"] == "rk4" { dt } else { 0. },
            layout,
            provenance,
            state_identity: identity,
            values: &values,
        },
    )
    .map_err(|e| e.to_string())?;
    out.flush().map_err(io)?;
    drop(out);
    let mut manifest = RunManifest::new(
        run_id.to_string(),
        RunSource {
            kind: "project".into(),
            path: String::new(),
            sha256: Some(scene_sha.into()),
            project_id: None,
            revision: Some(revision),
        },
        fullmag_build_info::version(),
        started,
    );
    manifest.requested = json!({"device":authored_device,"backend":r["engine"],
        "precision":"double","mode":"strict","microlab":r["spec"],"allocation_device":"cpu"});
    manifest.resolved = resolved.clone();
    manifest.launched_by = Some("api".into());
    manifest.stages = vec![StageSummary {
        id: stage_id.into(),
        kind: Some("run".into()),
        steps: Some(steps as u64),
        time_s: Some(last[0]),
    }];
    manifest.outputs = collect_outputs(&store);
    manifest.status = "completed".into();
    manifest.exit_code = Some(0);
    manifest.finished_at = Some(fullmag_workspace::now_rfc3339());
    write_run_manifest(&store, &manifest).map_err(io)?;
    #[cfg(unix)]
    super::shared::publish_mpi_store(staging.path(), root)?;
    #[cfg(not(unix))]
    fs::rename(&store, root.join("results.zarr")).map_err(io)?;
    Ok(
        json!({"requested_device":"cpu","effective_execution":resolved,
        "run_id":run_id,"fullmag_version":manifest.fullmag_version}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_workspace_inspect::manifest::read_run_manifest;

    fn fixture(root: &Path) -> Value {
        let dir = root.join("mpi-attempt/mpi");
        fs::create_dir_all(&dir).unwrap();
        let data = [1e-11_f64, 800000., 1., 0., 0.]
            .into_iter()
            .flat_map(f64::to_le_bytes)
            .collect::<Vec<_>>();
        let mut fields = vec![0; 8];
        fields.extend([0_f64, 1., 0.].into_iter().flat_map(f64::to_le_bytes));
        let trajectory = format!("{TRAJECTORY}\n1e-12,1,2,3,0,0,0,1,0\n");
        let resources = format!("{RESOURCES}\n0,2,70\n");
        let mut files = json!({});
        for (name, bytes) in [
            ("model.bin", &data[..]),
            ("fields.bin", &fields[..]),
            ("trajectory.csv", trajectory.as_bytes()),
            ("resources.csv", resources.as_bytes()),
        ] {
            fs::write(dir.join(name), bytes).unwrap();
            files[name] = json!({"size":bytes.len(),"sha256":sha256_hex(bytes)});
        }
        json!({"schema":SCHEMA,"run_id":Uuid::nil(),"scene_revision":3,"scene_sha256":"a".repeat(64),
            "started_at":"2027-01-01T01:02:03Z","engine":"fdm","steps":1,"dt_s":1e-12,"count":1,"nodes":1,"ranks":1,
            "model":{"engine":"fdm","schema":"fullmag.cpu_mpi.model.v2","integrator":"rk4","cells":[1,1,1],
               "spacing_m":[1e-9,1e-9,1e-9],"steps":1,"dt_s":1e-12,"payload_sha256":sha256_hex(&data),"payload_bytes":data.len()},
            "grid_origin_m":[0,0,0],"files":files,"summary":{"steps":1,"time_s":1e-12,"mean_m":[0.,1.,0.],"energy_j":6.,"peak_rss_kib":70,"solve_seconds":2.},
            "spec":{"mode":"pcss_per_compute","allocation":{"nodes":1,"ranks_per_node":1}},
            "task_id":7,"expected_slurm_job_id":"123","expected_attempt_id":"abc","request_id":Uuid::new_v4(),"solve_id":Uuid::new_v4()})
    }

    fn emit(root: &Path, receipt: &Value) -> Result<Value, String> {
        publish(
            root,
            receipt,
            3,
            Uuid::nil(),
            &"a".repeat(64),
            "run-17",
            "auto",
        )
    }

    #[cfg(unix)]
    #[test]
    fn continuation_publishes_only_the_exact_preceding_field() {
        for spin in [1.0, -1.0] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let mut r = fixture(root);
            let payload = fs::read(root.join("mpi-attempt/mpi/model.bin")).unwrap();
            let raw = fs::read(root.join("mpi-attempt/mpi/fields.bin")).unwrap();
            let (layout, _) = decode_field(&r, &payload, &raw).unwrap();
            let identity = json!({"schema_version":"magnetization_state.v1","backend":"fdm","sample_count":1,
                "layout_sha256":sha256_hex(&serde_json::to_vec(&layout).unwrap())});
            let prev =
                serde_json::to_vec(&json!({"state_identity":identity,"values":[[spin,0.,0.]]}))
                    .unwrap();
            let folder = root.join("mpi-attempt/handoff");
            fs::create_dir(&folder).unwrap();
            fs::write(folder.join("m_final.json"), &prev).unwrap();
            r["handoff"] = json!({"stage_id":"before","stage_index":0,"files":{"m_final.json":sha256_hex(&prev)}});
            let published = emit(root, &r);
            if spin < 0. {
                assert!(published.is_err());
                assert!(!root.join("results.zarr").exists());
            } else {
                published.unwrap();
                let initial: Value = serde_json::from_slice(
                    &fs::read(root.join("results.zarr/artifacts/m_initial.json")).unwrap(),
                )
                .unwrap();
                assert_eq!(initial["values"], json!([[1., 0., 0.]]));
                assert_eq!(initial["provenance"]["handoff"], r["handoff"]);
            }
        }
    }

    #[test]
    fn published_run_is_readable_as_a_fullmag_result_and_cannot_be_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let r = fixture(dir.path());
        emit(dir.path(), &r).unwrap();
        let store = dir.path().join("results.zarr");
        let m = read_run_manifest(&store).unwrap().unwrap();
        assert_eq!(m.status, "completed");
        assert_eq!(m.requested["device"], "auto");
        assert_eq!(m.resolved["device"], "cpu");
        assert_eq!(m.resolved["parallelism"], "mpi");
        assert_eq!(m.stages[0].steps, Some(1));
        assert_eq!(m.stages[0].id, "run-17");
        assert_eq!(
            fullmag_runner::autosave_zarr::read_logical_index(&store)
                .unwrap()
                .len(),
            2
        );
        let field: Value =
            serde_json::from_slice(&fs::read(store.join("artifacts/m_final.json")).unwrap())
                .unwrap();
        assert_eq!(field["values"], json!([[0., 1., 0.]]));
        assert_eq!(field["state_identity"]["sample_count"], 1);
        assert!(emit(dir.path(), &r).is_err());
    }

    #[test]
    fn changed_input_or_output_never_becomes_a_completed_stage() {
        for key in [
            "scene_sha256",
            "scene_revision",
            "run_id",
            "count",
            "engine",
            "model",
            "files",
            "summary",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let mut r = fixture(dir.path());
            r[key] = Value::Null;
            assert!(emit(dir.path(), &r).is_err(), "{key}");
            assert!(!dir.path().join("results.zarr").exists());
        }
        for file in ["model.bin", "fields.bin", "resources.csv", "trajectory.csv"] {
            let dir = tempfile::tempdir().unwrap();
            let r = fixture(dir.path());
            fs::write(dir.path().join("mpi-attempt/mpi").join(file), [0; 32]).unwrap();
            assert!(emit(dir.path(), &r).is_err());
            assert!(!dir.path().join("results.zarr").exists());
        }
    }

    #[test]
    fn fem_uses_global_vertex_ids_and_omits_air_only_nodes() {
        let mut model = vec![0; 5 * 48];
        model.extend([0_u64, 1, 3, 4].into_iter().flat_map(u64::to_le_bytes));
        model.extend([1e-11_f64, 800000.].into_iter().flat_map(f64::to_le_bytes));
        let mut fields = Vec::new();
        for id in [0_u64, 1, 3, 4] {
            fields.extend(id.to_le_bytes());
            fields.extend([1_f64, 0., 0.].into_iter().flat_map(f64::to_le_bytes));
        }
        let receipt = json!({"engine":"fem","model":{"nvertices":5,"ntets":1}});
        let (layout, values) = decode_field(&receipt, &model, &fields).unwrap();
        assert_eq!(layout["global_vertex_ids"], json!([0, 1, 3, 4]));
        assert_eq!(values.len(), 4);
        fields[64] = 2;
        assert!(decode_field(&receipt, &model, &fields).is_err());
    }
}
