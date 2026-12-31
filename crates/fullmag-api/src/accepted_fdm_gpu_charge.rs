//! Accepted output contract for the standalone stationary CUDA charge solve.

use anyhow::{bail, Context, Result};
use fullmag_ir::{BackendPlanIR, ExecutionDevice};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;

#[path = "accepted_charge_fields.rs"]
pub(crate) mod charge_fields;

/// Inspect the lowered, active transport graph. A coupled spin solve still has
/// magnetic steps and uses the ordinary output and receipt contracts.
pub(crate) fn module_id(plan: &BackendPlanIR) -> Option<&str> {
    let BackendPlanIR::Fdm(fdm) = plan else { return None };
    let [charge] = fdm.fdm_gpu_charge_transports.as_slice() else { return None };
    (fdm.spin_transport_plans.is_empty()
        && charge.requested_execution.device == ExecutionDevice::Gpu
        && charge.resolved_device == ExecutionDevice::Gpu)
        .then_some(charge.module_id.as_str())
}

/// Reused during collection and recovery so an invalid result cannot be
/// published first and rejected only when reopening its receipt.
pub(super) struct SnapshotCheck<'a> {
    module_id: &'a str,
    expected: Option<SnapshotBinding>,
}

struct SnapshotBinding {
    sequence: u64,
    digest: String,
    state_digest: [u8; 32],
    time_bits: u64,
    layout: serde_json::Value,
}

fn magnetization_digest(values: &[[f64; 3]]) -> [u8; 32] {
    let mut digest = Sha256::new();
    for component in values.iter().flatten() {
        digest.update(component.to_bits().to_le_bytes());
    }
    digest.finalize().into()
}

/// The runner clears observed module IDs without a physics graph. This route
/// requires the exact graph module identity in its completed receipt.
pub(crate) fn validate_charge_graph(problem: &fullmag_ir::ProblemIR) -> Result<()> {
    if problem.physics_graph.is_none() {
        bail!("stationary FDM GPU charge requires an explicit physics graph for its module receipt");
    }
    Ok(())
}

impl<'a> SnapshotCheck<'a> {
    pub(super) fn new(module_id: &'a str) -> Self {
        Self { module_id, expected: None }
    }

    pub(super) fn observe(&mut self, decoded: &fullmag_application::DecodedStudyArtifact) -> Result<()> {
        let (state, sequence, digest) = validate_stationary_state(decoded, self.module_id)?;
        let state_digest = magnetization_digest(&state.values);
        let expected = self.expected.get_or_insert_with(|| SnapshotBinding {
            sequence, digest: digest.to_owned(), state_digest,
            time_bits: state.time_s.to_bits(), layout: state.layout.clone(),
        });
        if expected.sequence != sequence || expected.digest != digest {
            bail!("stationary charge outputs reference different CUDA snapshots");
        }
        if expected.state_digest != state_digest || expected.time_bits != state.time_s.to_bits()
            || expected.layout != state.layout
        {
            bail!("stationary charge outputs contain different magnetization or state identity");
        }
        Ok(())
    }

    pub(super) fn verify_result(&self, values: &[[f64; 3]]) -> Result<()> {
        let expected = self.expected.as_ref().context("missing verified charge output")?;
        if expected.state_digest != magnetization_digest(values) {
            bail!("stationary charge output differs from runner magnetization");
        }
        Ok(())
    }

    fn verify_metadata(&self, root: &Path, transport: &str) -> Result<()> {
        // Skip the potentially large serialized ProblemIR and plan while reading the receipt.
        #[derive(serde::Deserialize)]
        struct Metadata {
            status: fullmag_runner::RunStatus,
            scalar_rows: u64,
            accepted_solver_steps: u64,
            field_snapshots: u64,
            execution_provenance: serde_json::Value,
        }
        let metadata: Metadata = serde_json::from_reader(std::io::BufReader::new(
            fs::File::open(root.join("metadata.json"))?,
        ))?;
        let (sequence, digest) = validate_charge_provenance(&metadata.execution_provenance, self.module_id)?;
        let expected = self.expected.as_ref().context("missing verified charge output")?;
        let auxiliary: serde_json::Value = serde_json::from_slice(
            &super::read_explicit_runner_artifact(root, transport, 64 * 1024)?,
        )?;
        if metadata.status != fullmag_runner::RunStatus::Completed
            || metadata.scalar_rows != 0 || metadata.accepted_solver_steps != 0
            || metadata.field_snapshots != 2 || expected.sequence != sequence || expected.digest != digest
            || auxiliary["execution"] != metadata.execution_provenance["charge_transport"]
        {
            bail!("charge project metadata differs from the completed CUDA snapshot");
        }
        Ok(())
    }
}

fn validate_stationary_state<'a>(
    decoded: &'a fullmag_application::DecodedStudyArtifact,
    module_id: &str,
) -> Result<(&'a fullmag_application::MagnetizationStateArtifact, u64, &'a str)> {
    let fullmag_application::DecodedStudyArtifact::MagnetizationState(state) = decoded else {
        bail!("stationary FDM GPU charge receipt requires an unchanged magnetic state");
    };
    if state.step != 0 || state.solver_dt_s != 0.0 || state.layout["backend"] != "fdm" {
        bail!("stationary FDM GPU charge receipt has an invalid magnetic clock or layout");
    }
    let (sequence, digest) = validate_charge_provenance(&state.provenance, module_id)?;
    Ok((state, sequence, digest))
}

/// The CUDA commit sequence is also the field revision on this stationary route.
pub(crate) fn validate_charge_provenance<'a>(
    provenance: &'a serde_json::Value,
    module_id: &str,
) -> Result<(u64, &'a str)> {
    validate_module_id(module_id)?;
    let charge = &provenance["charge_transport"];
    let digest = charge["snapshot_content_digest"].as_str().context("missing charge snapshot digest")?;
    let sequence = charge["accepted_sequence"].as_u64().unwrap_or_default();
    if provenance["execution_engine"] != "cuda_fdm_charge_only"
        || provenance["lossy_fallback_used"] != false
        || charge["module_id"] != module_id
        || !provenance["executed_physics_module_ids"].as_array()
            .is_some_and(|ids| ids.len() == 1 && ids[0] == module_id)
        || charge["schema_version"] != "fullmag.fdm.gpu_charge_execution.v1"
        || charge["requested_backend"] != "fdm"
        || charge["requested_execution_mode"] != "strict"
        || charge["requested_device"] != "gpu"
        || charge["requested_precision"] != "double"
        || charge["resolved_device"] != "gpu"
        || charge["resolved_precision"] != "double"
        || charge["resolved_engine"] != "cuda_fdm_charge_only"
        || !charge["fallbacks_triggered"].as_array().is_some_and(Vec::is_empty)
        || sequence == 0
        || digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        bail!("stationary FDM GPU charge receipt lacks a committed CUDA charge snapshot");
    }
    Ok((sequence, digest))
}

pub(super) fn validate_module_id(id: &str) -> Result<()> {
    fullmag_session::repository_path::validate_relative_path(id)?;
    if id.contains('/') {
        bail!("FDM GPU charge module id must be a single path component");
    }
    Ok(())
}

/// Keep the private attempt for live field reads. Stage only the charge result
/// files for the project, in the same layout as the public charge oracle.
pub(super) fn stage_artifacts(attempt: &Path, project: &Path, check: &SnapshotCheck<'_>) -> Result<()> {
    validate_module_id(check.module_id)?;
    let destination = project.join("artifacts");
    fullmag_runner::project_storage::ensure_no_reparse_ancestors(&destination)
        .map_err(anyhow::Error::msg)?;
    if destination.try_exists()? {
        bail!("refusing to overwrite an existing charge result");
    }
    // A failed copy can be retried in this private staging area. Only a
    // complete, verified tree is exposed to the project publication lease.
    let staging = tempfile::Builder::new().prefix(".charge-").tempdir_in(project)?;
    let root = staging.path();
    let copy = |relative: &str| -> Result<()> {
        let target = root.join(relative);
        fs::create_dir_all(target.parent().context("missing charge artifact parent")?)?;
        fullmag_runner::project_storage::copy_owned_artifact(attempt, Path::new(relative), &target)
            .map_err(anyhow::Error::msg)
            .with_context(|| format!("stage FDM GPU charge artifact `{relative}`"))
    };
    copy("metadata.json")?;
    copy(fullmag_runner::frames_index::FRAMES_INDEX_FILE)?;
    let transport = format!("transport/{}/fdm_gpu_charge_v1.json", check.module_id);
    copy(&transport)?;
    check.verify_metadata(root, &transport)?;
    copy("field-storage.v1.json")?;
    let descriptor: serde_json::Value = serde_json::from_slice(
        &super::read_explicit_runner_artifact(root, "field-storage.v1.json", 4096)?,
    )?;
    if descriptor["schema_version"] != "fullmag_field_storage.v1" || descriptor["authoritative"] != true {
        bail!("missing authoritative FDM GPU charge field storage descriptor");
    }
    for field in ["V_electric", "J_charge"] {
        match descriptor["storage"].as_str() {
            Some("json_snapshot_files") => {
                copy(&fullmag_runner::frames_index::snapshot_relative_path(field, 0, true))?;
            }
            Some("zarr_v2_uncompressed") => {
                // Both series have exactly one sample with a full-grid chunk.
                for file in [".zattrs", ".zarray", "samples.csv", "0.0.0"] {
                    copy(&format!("fields/{field}.zarr/{file}"))?;
                }
            }
            _ => bail!("unsupported FDM GPU charge field storage"),
        }
    }
    let expected = check.expected.as_ref().context("missing verified charge output")?;
    charge_fields::validate_stationary_charge_publication(
        root, check.module_id, expected.sequence, &expected.digest, &expected.layout,
    )?;
    fs::rename(root, destination)?;
    let _ = staging.keep();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn write_json(path: &Path, value: &Value) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
    }

    fn publication_fixture(attempt: &Path, storage: &str) -> SnapshotCheck<'static> {
        let transport = json!({
            "schema_version": "fullmag.fdm.gpu_charge_execution.v1", "module_id": "strip",
            "requested_backend": "fdm", "requested_execution_mode": "strict",
            "requested_device": "gpu", "requested_precision": "double",
            "resolved_device": "gpu", "resolved_precision": "double",
            "resolved_engine": "cuda_fdm_charge_only", "fallbacks_triggered": [],
            "accepted_sequence": 7, "snapshot_content_digest": "a".repeat(64),
        });
        let provenance = json!({
            "execution_engine": "cuda_fdm_charge_only", "precision": "double",
            "lossy_fallback_used": false, "executed_physics_module_ids": ["strip"],
            "charge_transport": transport,
        });
        let layout = json!({
            "backend": "fdm", "grid_cells": [2, 1, 1], "origin_m": [0., 0., 0.],
            "cell_size": [1., 1., 1.], "grid_fingerprint": "c".repeat(64),
            "total_cell_count": 2,
        });
        write_json(&attempt.join("metadata.json"), &json!({
            "status": "completed", "scalar_rows": 0, "accepted_solver_steps": 0,
            "field_snapshots": 2, "execution_provenance": provenance,
        }));
        write_json(&attempt.join("transport/strip/fdm_gpu_charge_v1.json"), &json!({"execution": transport}));
        write_json(&attempt.join("field-storage.v1.json"), &json!({
            "schema_version": "fullmag_field_storage.v1", "storage": storage, "authoritative": true,
        }));
        write_json(&attempt.join("frames.json"), &json!({
            "schema": "fullmag.frames_index.v1", "truncated": false,
            "frames": [{"index": 0, "step": 0, "time_s": 0., "quantity_ids": ["V_electric", "J_charge"], "path": "fields"}],
        }));
        for (quantity, unit, components, values) in [
            ("V_electric", "V", 1, vec![0.025_f64, 0.075]),
            ("J_charge", "A/m^2", 3, vec![1., 2., 3., 4., 5., 6.]),
        ] {
            if storage == "json_snapshot_files" {
                write_json(&attempt.join(format!("fields/{quantity}/step_000000.json")), &json!({
                    "observable": quantity, "unit": unit, "step": 0, "time": 0., "solver_dt": 0.,
                    "component_count": components, "component_order": if components == 1 { "scalar" } else { "xyz" },
                    "location": "cell", "scope": "module:strip", "revision": 7,
                    "layout": layout, "provenance": provenance, "values": values,
                }));
            } else {
                let dir = attempt.join(format!("fields/{quantity}.zarr"));
                fs::create_dir_all(&dir).unwrap();
                write_json(&dir.join(".zattrs"), &json!({
                    "observable": quantity, "unit": unit, "component_count": components,
                    "component_order": if components == 1 { json!(["scalar"]) } else { json!(["x","y","z"]) },
                    "axes": ["sample", "component", "cell"], "storage_layout": "soa_component_major",
                    "location": "cell", "scope": "module:strip", "sample_index_file": "samples.csv",
                    "layout": layout, "provenance": provenance,
                }));
                write_json(&dir.join(".zarray"), &json!({
                    "zarr_format": 2, "shape": [1, components, 2], "chunks": [1, components, 2],
                    "dtype": "<f8", "order": "C", "dimension_separator": ".", "compressor": null, "filters": null,
                }));
                fs::write(dir.join("samples.csv"), concat!(
                    "sample,step,time,solver_dt,chunk_key,dtype,scalar_bytes,cell_count\n",
                    "0,0,0.000000000000000e0,0.000000000000000e0,0.0.0,<f8,8,2\n",
                )).unwrap();
                let stored = if components == 3 { vec![1., 4., 2., 5., 3., 6.] } else { values };
                fs::write(dir.join("0.0.0"), stored.into_iter().flat_map(f64::to_le_bytes).collect::<Vec<_>>()).unwrap();
            }
        }
        SnapshotCheck { module_id: "strip", expected: Some(SnapshotBinding {
            sequence: 7, digest: "a".repeat(64), state_digest: [0; 32], time_bits: 0, layout,
        }) }
    }

    #[test]
    fn fdm_gpu_charge_rejects_unverified_publication_and_retries_incomplete_staging() {
        let attempt = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let check = publication_fixture(attempt.path(), "json_snapshot_files");
        let stage = || stage_artifacts(attempt.path(), project.path(), &check);
        let destination = project.path().join("artifacts");
        let current = attempt.path().join("fields/J_charge/step_000000.json");
        let bytes = fs::read(&current).unwrap();
        fs::remove_file(&current).unwrap();
        assert!(stage().is_err());
        assert!(!destination.exists());
        fs::write(&current, &bytes).unwrap();
        let path = attempt.path().join("metadata.json");
        let metadata: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        for (pointer, invalid) in [
            ("/status", json!("failed")),
            ("/accepted_solver_steps", json!(1)),
            ("/execution_provenance/lossy_fallback_used", json!(true)),
            ("/execution_provenance/charge_transport/snapshot_content_digest", json!("b".repeat(64))),
        ] {
            let mut corrupted = metadata.clone();
            *corrupted.pointer_mut(pointer).unwrap() = invalid;
            fs::write(&path, corrupted.to_string()).unwrap();
            assert!(stage().is_err(), "{pointer}");
            assert!(!destination.exists());
        }
        fs::write(&path, metadata.to_string()).unwrap();
        stage().unwrap();
        assert!(stage().is_err());
        assert_eq!(
            fs::read(destination.join("fields/J_charge/step_000000.json")).unwrap().as_slice(),
            bytes.as_slice()
        );
    }

    #[test]
    fn fdm_gpu_charge_publishes_only_solver_artifacts() {
        for storage in ["json_snapshot_files", "zarr_v2_uncompressed"] {
            let attempt = tempfile::tempdir().unwrap();
            let project = tempfile::tempdir().unwrap();
            let check = publication_fixture(attempt.path(), storage);
            fs::write(attempt.path().join("worker_execution_started.v1.json"), "private").unwrap();
            stage_artifacts(attempt.path(), project.path(), &check).unwrap();
            let artifacts = project.path().join("artifacts");
            assert!(!artifacts.join("worker_execution_started.v1.json").exists());
            let paths = ["metadata.json", "field-storage.v1.json", "frames.json", "transport/strip/fdm_gpu_charge_v1.json"];
            for path in paths {
                assert_eq!(fs::read(artifacts.join(path)).unwrap(), fs::read(attempt.path().join(path)).unwrap());
            }
            for field in ["V_electric", "J_charge"] {
                let paths = if storage == "json_snapshot_files" {
                    vec![format!("fields/{field}/step_000000.json")]
                } else {
                    [".zattrs", ".zarray", "samples.csv", "0.0.0"].iter()
                        .map(|name| format!("fields/{field}.zarr/{name}")).collect()
                };
                for path in paths {
                    assert_eq!(fs::read(artifacts.join(&path)).unwrap(), fs::read(attempt.path().join(path)).unwrap());
                }
            }
            let incomplete = tempfile::tempdir().unwrap();
            assert!(stage_artifacts(attempt.path(), incomplete.path(), &SnapshotCheck::new("missing")).is_err());
            assert!(stage_artifacts(attempt.path(), incomplete.path(), &SnapshotCheck::new("../strip")).is_err());
            assert!(stage_artifacts(attempt.path(), project.path(), &check).is_err());
        }
    }

    #[test]
    fn fdm_gpu_charge_rejects_corrupt_fields_before_publication() {
        for storage in ["json_snapshot_files", "zarr_v2_uncompressed"] {
            let attempt = tempfile::tempdir().unwrap();
            let project = tempfile::tempdir().unwrap();
            let check = publication_fixture(attempt.path(), storage);
            let path = if storage == "json_snapshot_files" {
                attempt.path().join("fields/J_charge/step_000000.json")
            } else {
                attempt.path().join("fields/J_charge.zarr/.zattrs")
            };
            let original: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            for (pointer, invalid) in [
                ("/provenance/charge_transport/snapshot_content_digest", json!("b".repeat(64))),
                ("/provenance/charge_transport/accepted_sequence", json!(8)),
                ("/layout/grid_cells", json!([1, 2, 1])),
                ("/scope", json!("module:foreign")),
            ] {
                let mut changed = original.clone();
                *changed.pointer_mut(pointer).unwrap() = invalid;
                write_json(&path, &changed);
                assert!(stage_artifacts(attempt.path(), project.path(), &check).is_err(), "{storage} {pointer}");
                assert!(!project.path().join("artifacts").exists());
            }
            write_json(&path, &original);
            fs::write(attempt.path().join("frames.json"), b"{}").unwrap();
            assert!(stage_artifacts(attempt.path(), project.path(), &check).is_err());
            assert!(!project.path().join("artifacts").exists());
        }
    }

    #[test]
    fn fdm_gpu_charge_rejects_changed_runner_magnetization() {
        let attempt = tempfile::tempdir().unwrap();
        let mut check = publication_fixture(attempt.path(), "json_snapshot_files");
        let values = [[1.0, 0.0, 0.0]; 2];
        check.expected.as_mut().unwrap().state_digest = magnetization_digest(&values);
        check.verify_result(&values).unwrap();
        assert!(check.verify_result(&[[0.0, 1.0, 0.0]; 2]).is_err());
    }

    #[test]
    fn fdm_gpu_charge_requires_explicit_physics_graph() {
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        problem.physics_graph = None;
        assert!(validate_charge_graph(&problem).is_err());
    }
}
