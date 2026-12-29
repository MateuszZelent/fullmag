//! Bounded accepted-step texture input spool. Only the worker writes these files.
//! The index is published after immutable, checksummed native magnetization bytes.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const INDEX: &str = "texture_samples.v1.json";
const DEMAND: &str = "live_texture_demand.v1.json";
const SCHEMA: &str = "fullmag.accepted_texture_samples.v1";
const DEMAND_SCHEMA: &str = "fullmag.live_texture_demand.v1";
const PREVIEW_FRAMES: usize = 256;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TextureSampleRef {
    pub sequence: u64,
    pub source_step: u64,
    pub time_s: f64,
    pub file_name: String,
    pub sha256: String,
    pub sample_count: u64,
    pub space_fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TextureIndex {
    schema: String,
    run_id: String,
    task_id: String,
    attempt_id: String,
    ownership_epoch: u64,
    #[serde(default)]
    stage_id: String,
    frames: Vec<TextureSampleRef>,
    #[serde(default)]
    monitors: Vec<fullmag_ir::TextureMonitorIR>,
    #[serde(default)]
    completed: bool,
    dropped: u64,
    fault: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TextureDemand {
    schema: String,
    run_id: String,
    intervals_s: Vec<f64>,
}

fn run_dir(root: &Path, run_id: &str) -> Result<PathBuf> {
    fullmag_session::repository_path::validate_store_id(run_id)
        .context("invalid texture run identity")?;
    let dir = root.join("runs").join(run_id);
    let meta = fs::symlink_metadata(&dir).context("inspect texture run directory")?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        bail!("texture run directory is not a real directory");
    }
    Ok(dir)
}

pub(crate) fn write_demand(root: &Path, run_id: &str, intervals_s: Vec<f64>) -> Result<bool> {
    let dir = match run_dir(root, run_id) {
        Ok(dir) => dir,
        Err(_) if !root.join("runs").join(run_id).exists() => return Ok(false),
        Err(e) => return Err(e),
    };
    let demand = TextureDemand {
        schema: DEMAND_SCHEMA.into(),
        run_id: run_id.into(),
        intervals_s,
    };
    crate::accepted_study_worker::write_live_file_atomically(
        &dir,
        DEMAND,
        &serde_json::to_vec(&demand)?,
    )?;
    Ok(true)
}

fn read_demand(attempt: &Path, run_id: &str) -> Vec<f64> {
    let read = || -> Option<Vec<f64>> {
        let dir = attempt.ancestors().nth(4)?;
        if dir.file_name()?.to_str()? != run_id {
            return None;
        }
        let path = dir.join(DEMAND);
        let meta = fs::symlink_metadata(&path).ok()?;
        if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > 4096 {
            return None;
        }
        let d: TextureDemand = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        if d.schema != DEMAND_SCHEMA || d.run_id != run_id {
            return None;
        }
        Some(
            d.intervals_s
                .into_iter()
                .filter(|v| v.is_finite() && *v > 0.0)
                .collect(),
        )
    };
    read().unwrap_or_default()
}

pub(crate) struct TextureSpoolWriter {
    dir: PathBuf,
    index: TextureIndex,
    authored_every_s: Option<f64>,
    replayable: bool,
    demand_every_s: Vec<f64>,
    last_check: Option<Instant>,
    next_due: std::collections::BTreeMap<u64, f64>,
    last_time: Option<f64>,
    next_sequence: u64,
    bytes: u64,
    max_bytes: u64,
}

impl TextureSpoolWriter {
    pub(crate) fn new(
        dir: &Path,
        run: &str,
        task: &str,
        attempt: &str,
        epoch: u64,
        authored_every_s: Option<f64>,
        replayable: bool,
        max_bytes: u64,
        monitors: Vec<fullmag_ir::TextureMonitorIR>,
        stage_id: &str,
    ) -> Self {
        let demand_every_s = read_demand(dir, run);
        let this = Self {
            dir: dir.into(),
            index: TextureIndex {
                schema: SCHEMA.into(),
                run_id: run.into(),
                task_id: task.into(),
                attempt_id: attempt.into(),
                ownership_epoch: epoch,
                stage_id: stage_id.into(),
                frames: vec![],
                monitors,
                completed: false,
                dropped: 0,
                fault: None,
            },
            authored_every_s,
            replayable,
            demand_every_s,
            last_check: None,
            next_due: std::collections::BTreeMap::new(),
            last_time: None,
            next_sequence: 0,
            bytes: 0,
            max_bytes,
        };
        this.publish_capture_deadline();
        this
    }

    fn every_s(&self) -> Option<f64> {
        self.authored_every_s
            .into_iter()
            .chain(self.demand_every_s.iter().copied())
            .reduce(f64::min)
    }

    pub(crate) fn refresh(&mut self) {
        if self
            .last_check
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(100))
        {
            let demand = read_demand(&self.dir, &self.index.run_id);
            if demand != self.demand_every_s {
                self.demand_every_s = demand;
            }
            self.last_check = Some(Instant::now());
            self.publish_capture_deadline();
        }
    }

    pub(crate) fn active(&self) -> bool {
        self.every_s().is_some()
    }

    fn periods(&self) -> Vec<f64> {
        let mut periods = self
            .index
            .monitors
            .iter()
            .map(|m| m.every_s)
            .chain(self.authored_every_s)
            .chain(self.demand_every_s.iter().copied())
            .filter(|p| p.is_finite() && *p > 0.0)
            .collect::<Vec<_>>();
        periods.sort_by(f64::total_cmp);
        periods.dedup_by(|a, b| a.to_bits() == b.to_bits());
        periods
    }

    /// Publish the earliest physical deadline without waking the solver for
    /// intermediate accepted steps. Match the tolerance used by `due`.
    fn capture_deadline(&self) -> Option<f64> {
        self.periods()
            .into_iter()
            .map(|period| {
                let eps = (period * 1.0e-6).min(1.0e-18);
                self.next_due
                    .get(&period.to_bits())
                    .copied()
                    .unwrap_or(0.0)
                    .max(0.0)
                    - eps
            })
            .filter(|v| v.is_finite())
            .map(|v| v.max(0.0))
            .reduce(f64::min)
    }

    fn publish_capture_deadline(&self) {
        fullmag_runner::set_live_texture_deadline(self.capture_deadline());
    }

    pub(crate) fn due(&self, time: f64) -> bool {
        if !time.is_finite() || time < 0.0 {
            return false;
        }
        let periods = self.periods();
        // A terminal roundoff step can be numerically later than the previous
        // physical state by far less than the sampling tolerance.
        let tolerance = periods.iter().map(|p| (p * 1.0e-6).min(1.0e-18))
            .reduce(f64::min).unwrap_or(0.0);
        if self.last_time.is_some_and(|last| time <= last + tolerance) {
            return false;
        }
        periods.into_iter().any(|period| {
            let eps = (period * 1.0e-6).min(1.0e-18);
            self.next_due
                .get(&period.to_bits())
                .is_none_or(|next| time + eps >= *next)
        })
    }

    fn publish_index(&self) -> Result<()> {
        crate::accepted_study_worker::write_live_file_atomically(
            &self.dir,
            INDEX,
            &serde_json::to_vec(&self.index)?,
        )
    }

    pub(crate) fn record(
        &mut self,
        reference: &crate::accepted_study_worker::AcceptedLiveMagnetizationRef,
    ) -> Result<()> {
        let time = reference.source_time_s;
        if !self.due(time) {
            return Ok(());
        }
        for period in self.periods() {
            let eps = (period * 1.0e-6).min(1.0e-18);
            let due = self
                .next_due
                .get(&period.to_bits())
                .copied()
                .unwrap_or(time);
            if time + eps < due {
                continue;
            }
            let next = due + (((time + eps - due) / period).floor().max(0.0) + 1.0) * period;
            self.next_due.insert(
                period.to_bits(),
                if next > time + eps {
                    next
                } else {
                    f64::INFINITY
                },
            );
        }
        self.last_time = Some(time);
        self.publish_capture_deadline();
        let seq = self.next_sequence;
        self.next_sequence += 1;
        let bytes =
            fs::read(self.dir.join(&reference.file_name)).context("read accepted texture field")?;
        if fullmag_application::study_artifact_content_sha256(&bytes) != reference.content_sha256 {
            bail!("accepted texture field checksum mismatch");
        }
        // The live generation can also contain derived fields. The texture
        // stream stores only the leading, complete cell-major magnetization.
        let m_bytes = usize::try_from(reference.sample_count)
            .ok()
            .and_then(|n| n.checked_mul(24))
            .filter(|&n| n <= bytes.len())
            .context("accepted texture magnetization length mismatch")?;
        let bytes = &bytes[..m_bytes];
        let texture_sha256 = fullmag_application::study_artifact_content_sha256(bytes);
        let size = bytes.len() as u64;
        if size > self.max_bytes
            || (self.replayable && self.bytes.saturating_add(size) > self.max_bytes)
        {
            self.index.dropped += 1;
            self.index.fault = Some("texture_storage_budget_exceeded".into());
            return self.publish_index();
        }
        while !self.replayable
            && (self.index.frames.len() >= PREVIEW_FRAMES
                || self.bytes.saturating_add(size) > self.max_bytes)
        {
            if self.index.frames.is_empty() {
                break;
            }
            let old = self.index.frames.remove(0);
            let old_path = self.dir.join(&old.file_name);
            self.bytes = self
                .bytes
                .saturating_sub(fs::metadata(&old_path).map_or(0, |m| m.len()));
            let _ = fs::remove_file(old_path);
            self.index.dropped += 1;
        }
        let file_name = format!("texture_field_{seq:012}.f64");
        crate::accepted_study_worker::write_live_file_atomically(&self.dir, &file_name, bytes)?;
        self.bytes = self.bytes.saturating_add(size);
        self.index.frames.push(TextureSampleRef {
            sequence: seq,
            source_step: reference.source_step,
            time_s: time,
            file_name,
            sha256: texture_sha256,
            sample_count: reference.sample_count,
            space_fingerprint: reference.space_fingerprint.clone(),
        });
        self.publish_index()
    }

    pub(crate) fn finish(&mut self) {
        fullmag_runner::set_live_texture_deadline(None);
        if self.authored_every_s.is_some() || !self.index.frames.is_empty() {
            self.index.completed = true;
            let _ = self.publish_index();
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct TextureStreamIdentity {
    pub run_id: String,
    pub task_id: String,
    pub attempt_id: String,
    pub ownership_epoch: u64,
    pub stage_id: String,
    pub space_fingerprint: Option<String>,
}

impl TextureStreamIdentity {
    pub(crate) fn from_header(
        h: &crate::accepted_study_worker::AcceptedLiveObservationHeader,
    ) -> Self {
        Self {
            run_id: h.run_id.clone(),
            task_id: h.task_id.clone(),
            attempt_id: h.attempt_id.clone(),
            ownership_epoch: h.ownership_epoch,
            stage_id: h.step_id.clone(),
            space_fingerprint: h
                .magnetization
                .as_ref()
                .map(|m| m.space_fingerprint.clone()),
        }
    }
}

fn read_index(dir: &Path, id: &TextureStreamIdentity) -> Result<Option<TextureIndex>> {
    let path = dir.join(INDEX);
    let meta = match fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > 32 * 1024 * 1024 {
        bail!("invalid accepted texture index");
    }
    let index: TextureIndex = serde_json::from_slice(&fs::read(path)?)?;
    if index.schema != SCHEMA
        || index.run_id != id.run_id
        || index.task_id != id.task_id
        || index.attempt_id != id.attempt_id
        || index.ownership_epoch != id.ownership_epoch
        || (!id.stage_id.is_empty() && index.stage_id != id.stage_id)
    {
        bail!("accepted texture index ownership mismatch");
    }
    Ok(Some(index))
}

/// Locate authored monitors in the currently owned attempts, including completed
/// runs that finished before the first viewport subscription.
pub(crate) fn authored_streams(
    root: &Path,
    run_id: &str,
) -> Result<
    Vec<(
        PathBuf,
        TextureStreamIdentity,
        Vec<fullmag_ir::TextureMonitorIR>,
        bool,
    )>,
> {
    fullmag_session::repository_path::validate_store_id(run_id)
        .context("invalid texture run identity")?;
    let store = fullmag_session::SessionStore::open_existing(root)?;
    let Some(catalog) = store.read_run_catalog(run_id)? else {
        return Ok(vec![]);
    };
    catalog.validate()?;
    if catalog.run_id != run_id {
        bail!("texture run catalog identity mismatch");
    }
    let mut streams = vec![];
    for task in catalog.tasks {
        let (Some(attempt_id), Some(epoch)) = (task.attempt_id, task.ownership_epoch) else {
            continue;
        };
        let dir = root
            .join("runs")
            .join(run_id)
            .join("worker-attempts")
            .join(&task.task_id)
            .join(&attempt_id)
            .join(format!("epoch-{epoch}"));
        let mut id = TextureStreamIdentity {
            run_id: run_id.into(),
            task_id: task.task_id,
            attempt_id,
            ownership_epoch: epoch,
            stage_id: String::new(),
            space_fingerprint: None,
        };
        if let Some(index) = read_index(&dir, &id)? {
            if index.monitors.is_empty() {
                continue;
            }
            id.stage_id = index.stage_id.clone();
            id.space_fingerprint = index.frames.first().map(|f| f.space_fingerprint.clone());
            streams.push((dir, id, index.monitors, index.completed));
        }
    }
    Ok(streams)
}

pub(crate) fn read_next_sample(
    dir: &Path,
    id: &TextureStreamIdentity,
    monitor_id: &str,
    after_sequence: Option<u64>,
    not_before: Option<f64>,
) -> Result<(Option<(TextureSampleRef, Vec<f64>)>, Option<String>)> {
    let Some(index) = read_index(dir, id)? else {
        return Ok((None, None));
    };
    let not_before = if index.monitors.iter().any(|m| m.monitor_id == monitor_id) {
        None
    } else {
        not_before
    };
    for frame in index.frames {
        if after_sequence.is_some_and(|s| frame.sequence <= s)
            || not_before.is_some_and(|t| frame.time_s < t)
        {
            continue;
        }
        if id
            .space_fingerprint
            .as_ref()
            .is_some_and(|fp| fp != &frame.space_fingerprint)
        {
            bail!("accepted texture geometry differs from current field");
        }
        if frame.file_name != format!("texture_field_{:012}.f64", frame.sequence) {
            bail!("invalid texture field path");
        }
        let path = dir.join(&frame.file_name);
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_file()
            || meta.file_type().is_symlink()
            || meta.len() != frame.sample_count.saturating_mul(24)
        {
            bail!("invalid accepted texture field length");
        }
        let bytes = fs::read(path)?;
        if fullmag_application::study_artifact_content_sha256(&bytes) != frame.sha256 {
            bail!("accepted texture field checksum mismatch");
        }
        let values = bytes
            .chunks_exact(8)
            .map(|v| f64::from_le_bytes(v.try_into().unwrap()))
            .collect();
        return Ok((Some((frame, values)), index.fault));
    }
    Ok((None, index.fault))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accepted_study_worker::AcceptedLiveMagnetizationRef;

    fn writer(dir: &Path, replayable: bool) -> TextureSpoolWriter {
        TextureSpoolWriter {
            dir: dir.into(),
            index: TextureIndex {
                schema: SCHEMA.into(),
                run_id: "run".into(),
                task_id: "task".into(),
                attempt_id: "attempt".into(),
                ownership_epoch: 1,
                stage_id: "stage".into(),
                frames: vec![],
                monitors: vec![],
                completed: false,
                dropped: 0,
                fault: None,
            },
            authored_every_s: Some(1.0e-9),
            replayable,
            demand_every_s: vec![],
            last_check: None,
            next_due: std::collections::BTreeMap::new(),
            last_time: None,
            next_sequence: 0,
            bytes: 0,
            max_bytes: 48,
        }
    }

    fn reference(dir: &Path, step: u64) -> AcceptedLiveMagnetizationRef {
        let bytes = [0.0_f64, 0.0, 1.0]
            .into_iter()
            .flat_map(f64::to_le_bytes)
            .collect::<Vec<_>>();
        fs::write(dir.join("source.f64"), &bytes).unwrap();
        AcceptedLiveMagnetizationRef {
            sequence: step,
            source_step: step,
            source_time_s: step as f64 * 1.0e-9,
            solver_dt_s: 1.0e-9,
            sample_count: 1,
            file_name: "source.f64".into(),
            content_sha256: fullmag_application::study_artifact_content_sha256(&bytes),
            layout: serde_json::json!({}),
            space_fingerprint: "layout".into(),
            active_support_mask: None,
            fem_local_node_map: None,
            fields: vec![],
        }
    }

    fn identity() -> TextureStreamIdentity {
        TextureStreamIdentity {
            run_id: "run".into(),
            task_id: "task".into(),
            attempt_id: "attempt".into(),
            ownership_epoch: 1,
            stage_id: "stage".into(),
            space_fingerprint: Some("layout".into()),
        }
    }

    #[test]
    fn preview_evicts_with_sequence_gap_and_rejects_tampering() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = writer(dir.path(), false);
        for step in 0..3 {
            let frame = reference(dir.path(), step);
            assert!(writer.due(frame.source_time_s));
            writer.record(&frame).unwrap();
            assert!(!writer.due(frame.source_time_s));
        }
        let (first, _) = read_next_sample(dir.path(), &identity(), "live", None, None).unwrap();
        assert_eq!(first.unwrap().0.sequence, 1);
        fs::write(dir.path().join("texture_field_000000000001.f64"), [0u8; 24]).unwrap();
        assert!(read_next_sample(dir.path(), &identity(), "live", None, None).is_err());
    }

    #[test]
    fn captures_only_magnetization_from_a_full_field_generation() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = writer(dir.path(), true);
        let mut frame = reference(dir.path(), 0);
        let path = dir.path().join("source.f64");
        let mut bytes = fs::read(&path).unwrap();
        bytes.extend_from_slice(&42.0_f64.to_le_bytes());
        fs::write(&path, &bytes).unwrap();
        frame.content_sha256 = fullmag_application::study_artifact_content_sha256(&bytes);
        writer.record(&frame).unwrap();
        let (sample, _) = read_next_sample(dir.path(), &identity(), "live", None, None).unwrap();
        assert_eq!(sample.unwrap().1, vec![0.0, 0.0, 1.0]);
    }

    #[test]
    fn next_deadline_uses_the_earliest_requested_physical_period() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = writer(dir.path(), true);
        writer.demand_every_s = vec![2.0e-9];
        writer.next_due.insert(1.0e-9_f64.to_bits(), 3.0e-9);
        writer.next_due.insert(2.0e-9_f64.to_bits(), 2.0e-9);
        assert!((writer.capture_deadline().unwrap() - 2.0e-9).abs() <= 1.1e-18);
        assert!(!writer.due(1.0e-9));
        assert!(writer.due(2.0e-9));
    }

    #[test]
    fn initial_sample_and_terminal_roundoff_preserve_the_physical_schedule() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = writer(dir.path(), false);
        assert!(writer.due(0.0));
        writer.record(&reference(dir.path(), 0)).unwrap();
        assert!(!writer.due(1.0e-23));
        assert!(writer.due(1.0e-9));
        writer.record(&reference(dir.path(), 1)).unwrap();
        assert!(!writer.due(1.0e-9 + 1.0e-23));
        assert!(writer.due(2.0e-9));
        let (first, _) = read_next_sample(dir.path(), &identity(), "live", None, None).unwrap();
        assert_eq!(first.unwrap().0.time_s, 0.0);
    }

    #[test]
    fn replayable_reports_budget_loss_without_evicting_committed_samples() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = writer(dir.path(), true);
        for step in 0..3 {
            writer.record(&reference(dir.path(), step)).unwrap();
        }
        let (first, fault) = read_next_sample(dir.path(), &identity(), "live", None, None).unwrap();
        assert_eq!(first.unwrap().0.sequence, 0);
        assert_eq!(fault.as_deref(), Some("texture_storage_budget_exceeded"));
        let mut wrong_owner = identity();
        wrong_owner.ownership_epoch = 2;
        assert!(read_next_sample(dir.path(), &wrong_owner, "live", None, None).is_err());
    }
}
