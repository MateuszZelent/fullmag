//! Single-writer, append-only snapshots shared by the two continued FEM orbit regimes.

use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
};

use fullmag_ir::{AutosaveFormatIR, AutosaveLayoutIR};
use serde::Serialize;
use serde_json::{json, Value};

use crate::{
    autosave_storage::{AutosaveTargetWriter, StageManifest},
    autosave_zarr::{sync_directory, write_bytes_atomic, write_json_atomic, ZarrAutosaveWriter},
    types::RunError,
};

pub(crate) const PLAN_FILE: &str = "resolved_fem_orbit_plan.json";
pub(crate) const INDEX_FILE: &str = "points.jsonl";

fn error(message: impl ToString) -> RunError {
    RunError {
        message: message.to_string(),
    }
}

/// Wall time of the synchronous Rust callback, including certification, writes
/// and the durable index/manifest update. It is part of the native wall time.
#[derive(Default)]
pub(crate) struct OrbitPublicationTime {
    points: u64,
    elapsed: std::time::Duration,
}

impl OrbitPublicationTime {
    pub(crate) fn measure(
        &mut self,
        publish: impl FnOnce() -> Result<(), RunError>,
    ) -> Result<(), RunError> {
        let start = std::time::Instant::now();
        publish()?;
        self.elapsed += start.elapsed();
        self.points += 1;
        Ok(())
    }

    pub(crate) fn attach(&self, execution: &mut Option<Value>) {
        if let Some(record) = execution {
            record["host_point_publication"] = json!({
                "point_count": self.points,
                "wall_seconds": self.elapsed.as_secs_f64(),
            });
        }
    }
}

pub(crate) struct OrbitBranch {
    writer: ZarrAutosaveWriter,
    target: &'static str,
    store: PathBuf,
    index: File,
    attributes: Value,
    mask: Vec<bool>,
    phase_count: usize,
    accepted: u64,
}

impl OrbitBranch {
    pub(crate) fn new(
        output_dir: &Path,
        target: &'static str,
        mask: &[bool],
        phase_count: usize,
        attributes: Value,
        resolved_plan: &[u8],
    ) -> Result<Self, RunError> {
        if phase_count == 0 || !mask.iter().any(|&active| active) {
            return Err(error(
                "A continued FEM orbit requires magnetic nodes and phase samples",
            ));
        }
        let mut writer = ZarrAutosaveWriter::new(output_dir);
        let store = writer.claim_new_store(target).map_err(error)?;
        write_json_atomic(&store.join(".zgroup"), &json!({"zarr_format":2})).map_err(error)?;
        write_json_atomic(&store.join(".zattrs"), &json!({"provenance": attributes}))
            .map_err(error)?;
        write_bytes_atomic(&store.join(PLAN_FILE), resolved_plan).map_err(error)?;
        let index = File::options()
            .write(true)
            .create_new(true)
            .open(store.join(INDEX_FILE))
            .map_err(error)?;
        Ok(Self {
            writer,
            target,
            store,
            index,
            attributes,
            mask: mask.to_vec(),
            phase_count,
            accepted: 0,
        })
    }

    pub(crate) fn count(&self) -> u64 {
        self.accepted
    }
    pub(crate) fn mask(&self) -> &[bool] {
        &self.mask
    }
    pub(crate) fn provenance(&self) -> &Value {
        &self.attributes
    }

    pub(crate) fn field_array(&self) -> String {
        format!("stages/stage_{:04}_orbit/fields/m", self.accepted)
    }

    /// Check the entire native buffer before any reductions or writes. Do not
    /// normalize invalid spins or overwrite a nonzero vacuum sample.
    pub(crate) fn checked_frames<'a>(
        &self,
        index: u64,
        values: &'a [f64],
    ) -> Result<OrbitFrames<'a>, RunError> {
        let width = self
            .mask
            .len()
            .checked_mul(3)
            .ok_or_else(|| error("FEM orbit frame width overflow"))?;
        if index != self.accepted
            || width.checked_mul(self.phase_count) != Some(values.len())
            || !values
                .chunks_exact(3)
                .zip(self.mask.iter().cycle())
                .all(|(m, &active)| {
                    if active {
                        crate::nonlinear_orbit::unit_spin(m)
                    } else {
                        m == [0.; 3]
                    }
                })
        {
            return Err(error("FEM returned an invalid orbit index or phase buffer"));
        }
        Ok(OrbitFrames {
            index,
            width,
            values,
        })
    }

    /// Commit the stage before publishing its index row. The caller advances
    /// the branch manifest only after both are durable.
    pub(crate) fn append(
        &mut self,
        frames: OrbitFrames<'_>,
        row: &impl Serialize,
    ) -> Result<(), RunError> {
        if self.accepted != frames.index
            || self.mask.len().checked_mul(3) != Some(frames.width)
            || frames.width.checked_mul(self.phase_count) != Some(frames.values.len())
        {
            return Err(error("Out-of-order FEM branch frame"));
        }
        let mut row_bytes = serde_json::to_vec(row).map_err(error)?;
        row_bytes.push(b'\n');
        let mut manifest = StageManifest {
            schema_version: "fullmag.stage_autosave.v1".into(),
            target: self.target.into(),
            stage_id: "orbit".into(),
            stage_index: self.accepted,
            layout: AutosaveLayoutIR::Separate,
            format: AutosaveFormatIR::Zarr,
            table_quantities: Vec::new(),
            field_quantities: vec!["m".into()],
            complete: false,
            table_sample_count: 0,
            field_sample_count: 0,
            provenance: Some(self.attributes.clone()),
            completion: None,
        };
        self.writer.begin_stage(&manifest).map_err(error)?;
        self.writer
            .write_separate_field_frames("m", frames.width, frames.values)
            .map_err(error)?;
        manifest.complete = true;
        manifest.field_sample_count = self.phase_count as u64;
        self.writer.finish_stage(&manifest).map_err(error)?;
        self.index.write_all(&row_bytes).map_err(error)?;
        self.index.sync_data().map_err(error)?;
        self.accepted += 1;
        Ok(())
    }

    pub(crate) fn seal(&self, file: &str, body: &Value) -> Result<(), RunError> {
        write_json_atomic(&self.store.join(file), body)
            .and_then(|()| sync_directory(&self.store))
            .map_err(error)
    }
}

pub(crate) struct OrbitFrames<'a> {
    index: u64,
    pub(crate) width: usize,
    values: &'a [f64],
}

impl OrbitFrames<'_> {
    /// Digest of the exact little-endian phase chunks, in increasing phase order.
    pub(crate) fn phase_samples_sha256(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut digest = Sha256::new();
        for value in self.values {
            digest.update(value.to_le_bytes());
        }
        format!("{:x}", digest.finalize())
    }
}

#[cfg(test)]
mod timing_tests {
    use super::*;

    #[test]
    fn driven_frc_timing_counts_only_committed_points_and_keeps_native_receipt() {
        let mut timer = OrbitPublicationTime::default();
        timer.measure(|| Ok(())).unwrap();
        assert!(timer.measure(|| Err(error("write error"))).is_err());
        let mut cpu = None;
        timer.attach(&mut cpu);
        assert!(cpu.is_none());

        let receipt = json!({"abi_version": 1, "total_seconds": 1.0});
        let mut gpu = Some(json!({"receipt": receipt}));
        timer.attach(&mut gpu);
        let value = gpu.unwrap();
        assert_eq!(value["receipt"], receipt);
        assert_eq!(value["host_point_publication"]["point_count"], 1);
        assert!(value["host_point_publication"]["wall_seconds"].as_f64().unwrap() >= 0.0);
    }
}
