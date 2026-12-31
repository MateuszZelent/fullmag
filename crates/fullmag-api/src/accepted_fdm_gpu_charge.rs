//! Accepted output contract for the standalone stationary CUDA charge solve.

use anyhow::{bail, Context, Result};
use fullmag_ir::{BackendPlanIR, ExecutionDevice};
use std::fs;
use std::path::Path;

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
    expected: Option<(u64, String)>,
}

impl<'a> SnapshotCheck<'a> {
    pub(super) fn new(module_id: &'a str) -> Self {
        Self { module_id, expected: None }
    }

    pub(super) fn observe(&mut self, decoded: &fullmag_application::DecodedStudyArtifact) -> Result<()> {
        let (sequence, digest) = validate_stationary_state(decoded, self.module_id)?;
        let expected = self.expected.get_or_insert_with(|| (sequence, digest.to_owned()));
        if expected.0 != sequence || expected.1 != digest {
            bail!("stationary charge outputs reference different CUDA snapshots");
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
            || metadata.field_snapshots != 2 || expected.0 != sequence || expected.1 != digest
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
) -> Result<(u64, &'a str)> {
    let fullmag_application::DecodedStudyArtifact::MagnetizationState(state) = decoded else {
        bail!("stationary FDM GPU charge receipt requires an unchanged magnetic state");
    };
    if state.step != 0 || state.solver_dt_s != 0.0 || state.layout["backend"] != "fdm" {
        bail!("stationary FDM GPU charge receipt has an invalid magnetic clock or layout");
    }
    validate_charge_provenance(&state.provenance, module_id)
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
    fs::rename(root, destination)?;
    let _ = staging.keep();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn publication_fixture(attempt: &Path) -> SnapshotCheck<'static> {
        use serde_json::json;
        let transport = json!({
            "schema_version": "fullmag.fdm.gpu_charge_execution.v1", "module_id": "strip",
            "requested_backend": "fdm", "requested_execution_mode": "strict",
            "requested_device": "gpu", "requested_precision": "double",
            "resolved_device": "gpu", "resolved_precision": "double",
            "resolved_engine": "cuda_fdm_charge_only", "fallbacks_triggered": [],
            "accepted_sequence": 7, "snapshot_content_digest": "a".repeat(64),
        });
        let metadata = json!({
            "status": "completed", "scalar_rows": 0, "accepted_solver_steps": 0,
            "field_snapshots": 2, "execution_provenance": {
                "execution_engine": "cuda_fdm_charge_only", "lossy_fallback_used": false,
                "executed_physics_module_ids": ["strip"], "charge_transport": transport,
            },
        });
        fs::create_dir_all(attempt.join("transport/strip")).unwrap();
        fs::write(attempt.join("transport/strip/fdm_gpu_charge_v1.json"),
            json!({"execution": transport}).to_string()).unwrap();
        fs::write(attempt.join("metadata.json"), metadata.to_string()).unwrap();
        SnapshotCheck { module_id: "strip", expected: Some((7, "a".repeat(64))) }
    }

    #[test]
    fn fdm_gpu_charge_rejects_unverified_publication_and_retries_incomplete_staging() {
        use serde_json::json;
        let attempt = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let check = publication_fixture(attempt.path());
        let stage = || stage_artifacts(attempt.path(), project.path(), &check);
        let destination = project.path().join("artifacts");
        fs::write(attempt.path().join("frames.json"), "{}").unwrap();
        fs::write(attempt.path().join("field-storage.v1.json"), json!({
            "schema_version": "fullmag_field_storage.v1", "storage": "json_snapshot_files",
            "authoritative": true,
        }).to_string()).unwrap();
        fs::create_dir_all(attempt.path().join("fields/V_electric")).unwrap();
        fs::write(attempt.path().join("fields/V_electric/step_000000.json"), "voltage").unwrap();
        assert!(stage().is_err());
        assert!(!destination.exists());
        fs::create_dir_all(attempt.path().join("fields/J_charge")).unwrap();
        fs::write(attempt.path().join("fields/J_charge/step_000000.json"), "current").unwrap();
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
            b"current"
        );
    }

    #[test]
    fn fdm_gpu_charge_publishes_only_solver_artifacts() {
        for storage in ["json_snapshot_files", "zarr_v2_uncompressed"] {
            let attempt = tempfile::tempdir().unwrap();
            let project = tempfile::tempdir().unwrap();
            let mut paths = vec![
                "metadata.json".to_string(),
                "frames.json".to_string(),
                "transport/strip/fdm_gpu_charge_v1.json".to_string(),
            ];
            for field in ["V_electric", "J_charge"] {
                if storage == "json_snapshot_files" {
                    paths.push(format!("fields/{field}/step_000000.json"));
                } else {
                    for file in [".zattrs", ".zarray", "samples.csv", "0.0.0"] {
                        paths.push(format!("fields/{field}.zarr/{file}"));
                    }
                }
            }
            for path in &paths {
                let file = attempt.path().join(path);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, path.as_bytes()).unwrap();
            }
            let descriptor = serde_json::json!({
                "schema_version": "fullmag_field_storage.v1", "storage": storage, "authoritative": true
            });
            fs::write(attempt.path().join("field-storage.v1.json"), descriptor.to_string()).unwrap();
            fs::write(attempt.path().join("worker_execution_started.v1.json"), "private").unwrap();
            let check = publication_fixture(attempt.path());
            stage_artifacts(attempt.path(), project.path(), &check).unwrap();
            let artifacts = project.path().join("artifacts");
            assert!(!artifacts.join("worker_execution_started.v1.json").exists());
            paths.push("field-storage.v1.json".to_string());
            for path in &paths {
                assert_eq!(
                    fs::read(artifacts.join(path)).unwrap(),
                    fs::read(attempt.path().join(path)).unwrap()
                );
            }
            let incomplete = tempfile::tempdir().unwrap();
            assert!(stage_artifacts(attempt.path(), incomplete.path(), &SnapshotCheck::new("missing")).is_err());
            assert!(stage_artifacts(attempt.path(), incomplete.path(), &SnapshotCheck::new("../strip")).is_err());
        }
    }
}
