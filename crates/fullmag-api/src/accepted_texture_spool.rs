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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_unix_ms: Option<u64>,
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

const PAGED_INDEX: &str = "texture_samples.v2.json";
const PAGED_SCHEMA: &str = "fullmag.accepted_texture_samples.v2";
const PAGE_SCHEMA: &str = "fullmag.accepted_texture_page.v2";
const PAGE_FRAMES: u64 = 64;
const MAX_PAGE_BYTES: u64 = 256 * 1024;
const MAX_HEADER_BYTES: u64 = 1024 * 1024;
const MIN_METADATA_BUDGET: u64 = 64 * 1024;
const MAX_METADATA_BUDGET: u64 = 64 * 1024 * 1024;
const HEADER_RESERVE: u64 = 512;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PagedIndex {
    schema: String,
    run_id: String,
    task_id: String,
    attempt_id: String,
    ownership_epoch: u64,
    stage_id: String,
    /// Authored alias, verified against the durable execution ID by the writer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    authored_stage_id: Option<String>,
    monitors: Vec<fullmag_ir::TextureMonitorIR>,
    first_sequence: u64,
    next_sequence: u64,
    space_fingerprint: Option<String>,
    completed: bool,
    dropped: u64,
    fault: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TexturePage {
    schema: String,
    run_id: String,
    task_id: String,
    attempt_id: String,
    ownership_epoch: u64,
    stage_id: String,
    page_id: u64,
    frames: Vec<TextureSampleRef>,
}

// Hash the exact serialized payload, avoiding floating-point reserialization
// differences. This detects corruption; the attempt directory remains the authority.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckedJson {
    sha256: String,
    payload_json: String,
}

fn encode_checked<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    let payload_json = serde_json::to_string(value)?;
    let sha256 = fullmag_application::study_artifact_content_sha256(payload_json.as_bytes());
    Ok(serde_json::to_vec(&CheckedJson {
        sha256,
        payload_json,
    })?)
}

fn read_bounded(path: &Path, max_bytes: u64) -> Result<Vec<u8>> {
    use std::io::Read;
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > max_bytes {
        bail!("invalid texture metadata file");
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(max_bytes + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        bail!("texture metadata exceeds its size limit");
    }
    Ok(bytes)
}

fn decode_checked<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let checked: CheckedJson = serde_json::from_slice(bytes)?;
    if fullmag_application::study_artifact_content_sha256(checked.payload_json.as_bytes())
        != checked.sha256
    {
        bail!("texture metadata checksum mismatch");
    }
    Ok(serde_json::from_str(&checked.payload_json)?)
}

fn page_name(page_id: u64) -> String {
    format!("texture_samples_page_{page_id:020}.v2.json")
}

fn validate_frame(frame: &TextureSampleRef) -> Result<()> {
    if !frame.time_s.is_finite()
        || frame.time_s < 0.0
        || frame.file_name != format!("texture_field_{:012}.f64", frame.sequence)
        || frame.sha256.len() != 64
        || !frame.sha256.bytes().all(|c| c.is_ascii_hexdigit())
        || frame.space_fingerprint.is_empty()
        || frame.space_fingerprint.len() > 256
    {
        bail!("invalid texture sample reference");
    }
    Ok(())
}

fn read_page(dir: &Path, index: &PagedIndex, page_id: u64) -> Result<TexturePage> {
    let bytes = read_bounded(&dir.join(page_name(page_id)), MAX_PAGE_BYTES)?;
    let page: TexturePage = decode_checked(&bytes)?;
    if page.schema != PAGE_SCHEMA
        || page.run_id != index.run_id
        || page.task_id != index.task_id
        || page.attempt_id != index.attempt_id
        || page.ownership_epoch != index.ownership_epoch
        || page.stage_id != index.stage_id
        || page.page_id != page_id
        || page.frames.is_empty()
        || page.frames.len() as u64 > PAGE_FRAMES
    {
        bail!("invalid texture page ownership or dimensions");
    }
    for (i, frame) in page.frames.iter().enumerate() {
        validate_frame(frame)?;
        let expected = page_id
            .checked_mul(PAGE_FRAMES)
            .and_then(|n| n.checked_add(i as u64))
            .context("texture page sequence overflow")?;
        if frame.sequence != expected
            || index
                .space_fingerprint
                .as_ref()
                .is_some_and(|fp| fp != &frame.space_fingerprint)
            || (i > 0 && frame.time_s <= page.frames[i - 1].time_s)
        {
            bail!("invalid texture page sequence or geometry");
        }
    }
    Ok(page)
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
    index: PagedIndex,
    authored_every_s: Option<f64>,
    replayable: bool,
    blocked_existing: bool,
    demand_every_s: Vec<f64>,
    last_check: Option<Instant>,
    next_due: std::collections::BTreeMap<u64, f64>,
    last_time: Option<f64>,
    data_bytes: u64,
    max_bytes: u64,
    // At most one page is rewritten per sample. The map is bounded by the
    // metadata budget and is never serialized into the public index.
    page_sizes: std::collections::BTreeMap<u64, u64>,
    page_bytes: u64,
    tail: Vec<TextureSampleRef>,
    preview: std::collections::VecDeque<TextureSampleRef>,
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
        // Never overwrite an earlier stream in the same attempt directory.
        let blocked_existing = [
            PAGED_INDEX.to_string(),
            INDEX.to_string(),
            page_name(0),
            "texture_field_000000000000.f64".into(),
        ]
        .iter()
        .any(|name| match fs::symlink_metadata(dir.join(name)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            _ => true,
        });
        let this = Self {
            dir: dir.into(),
            index: PagedIndex {
                schema: PAGED_SCHEMA.into(),
                run_id: run.into(),
                task_id: task.into(),
                attempt_id: attempt.into(),
                ownership_epoch: epoch,
                stage_id: stage_id.into(),
                authored_stage_id: None,
                monitors,
                first_sequence: 0,
                next_sequence: 0,
                space_fingerprint: None,
                completed: false,
                dropped: 0,
                fault: blocked_existing.then(|| "texture_spool_already_exists".into()),
            },
            authored_every_s,
            replayable,
            blocked_existing,
            demand_every_s,
            last_check: None,
            next_due: Default::default(),
            last_time: None,
            data_bytes: 0,
            max_bytes,
            page_sizes: Default::default(),
            page_bytes: 0,
            tail: Vec::new(),
            preview: Default::default(),
        };
        this.publish_capture_deadline();
        this
    }

    pub(crate) fn with_authored_stage_id(mut self, stage_id: Option<&str>) -> Self {
        self.index.authored_stage_id = stage_id.map(str::to_owned);
        self
    }

    fn metadata_budget(&self) -> u64 {
        // Separate, bounded metadata allowance in addition to the field budget.
        // A small fixed minimum permits recording a budget fault for tiny fields.
        self.max_bytes
            .clamp(MIN_METADATA_BUDGET, MAX_METADATA_BUDGET)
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
        self.index.fault.is_none() && self.every_s().is_some()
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

    fn capture_deadline(&self) -> Option<f64> {
        if self.index.fault.is_some() {
            return None;
        }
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
        if self.index.fault.is_some() || !time.is_finite() || time < 0.0 {
            return false;
        }
        let periods = self.periods();
        let tolerance = periods
            .iter()
            .map(|p| (p * 1.0e-6).min(1.0e-18))
            .reduce(f64::min)
            .unwrap_or(0.0);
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
        let bytes = encode_checked(&self.index)?;
        if bytes.len() as u64 > MAX_HEADER_BYTES
            || bytes.len() as u64 + self.page_bytes > self.metadata_budget()
        {
            bail!("texture metadata budget exceeded");
        }
        crate::accepted_study_worker::write_live_file_atomically(&self.dir, PAGED_INDEX, &bytes)
    }

    fn fail(&mut self, reason: &str) -> Result<()> {
        self.index.dropped = self.index.dropped.saturating_add(1);
        self.index.fault = Some(reason.into());
        self.publish_capture_deadline();
        self.publish_index()
    }

    fn page(&self, page_id: u64, frames: Vec<TextureSampleRef>) -> TexturePage {
        TexturePage {
            schema: PAGE_SCHEMA.into(),
            run_id: self.index.run_id.clone(),
            task_id: self.index.task_id.clone(),
            attempt_id: self.index.attempt_id.clone(),
            ownership_epoch: self.index.ownership_epoch,
            stage_id: self.index.stage_id.clone(),
            page_id,
            frames,
        }
    }

    /// Consume the exact bytes just published for the accepted step. The
    /// caller never has to reopen the mutable live field to spool its prefix.
    pub(crate) fn record_payload(
        &mut self,
        reference: &crate::accepted_study_worker::AcceptedLiveMagnetizationRef,
        payload: &[u8],
    ) -> Result<()> {
        if self.blocked_existing {
            bail!("texture spool already exists for this attempt");
        }
        let time = reference.source_time_s;
        if !self.due(time) {
            return Ok(());
        }
        // Record the start of the accepted field handoff, before spool I/O.
        // Never use wall time for cadence, lineage or the physical time axis.
        let handoff_unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|d| d.as_millis().try_into().ok());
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
        let result = self.record_inner(reference, payload, handoff_unix_ms);
        if let Err(error) = &result {
            // A failed read/write must not be reported as a complete stream.
            let _ = self.fail("texture_spool_write_failed");
            return Err(anyhow::anyhow!("{error:#}"));
        }
        result
    }

    fn record_inner(
        &mut self,
        reference: &crate::accepted_study_worker::AcceptedLiveMagnetizationRef,
        payload: &[u8],
        handoff_unix_ms: Option<u64>,
    ) -> Result<()> {
        let seq = self.index.next_sequence;
        let next = seq.checked_add(1).context("texture sequence overflow")?;
        if reference.space_fingerprint.is_empty()
            || reference.space_fingerprint.len() > 256
            || self
                .index
                .space_fingerprint
                .as_ref()
                .is_some_and(|fp| fp != &reference.space_fingerprint)
        {
            bail!("accepted texture geometry changed");
        }
        let size = reference
            .sample_count
            .checked_mul(24)
            .context("texture field size overflow")?;
        if size > 512 * 1024 * 1024 {
            return self.fail("texture_field_limit_exceeded");
        }
        if size > self.max_bytes
            || (self.replayable && self.data_bytes.saturating_add(size) > self.max_bytes)
        {
            return self.fail("texture_storage_budget_exceeded");
        }
        let frame = TextureSampleRef {
            sequence: seq,
            handoff_unix_ms,
            source_step: reference.source_step,
            time_s: reference.source_time_s,
            file_name: format!("texture_field_{seq:012}.f64"),
            sha256: String::new(),
            sample_count: reference.sample_count,
            space_fingerprint: reference.space_fingerprint.clone(),
        };
        let page_id = seq / PAGE_FRAMES;
        let mut frames = if seq % PAGE_FRAMES == 0 {
            Vec::new()
        } else {
            self.tail.clone()
        };
        // A SHA-256 placeholder has the same encoded length as the final digest.
        let mut frame = frame;
        frame.sha256 = "0".repeat(64);
        frames.push(frame.clone());
        let page_len = encode_checked(&self.page(page_id, frames.clone()))?.len() as u64;
        if page_len > MAX_PAGE_BYTES {
            bail!("texture page exceeds its size limit");
        }
        let mut retired_files: Vec<String> = Vec::new();
        // Keep the published index unchanged until the new page is written.
        let mut first = self.index.first_sequence;
        loop {
            let old_page = self.page_sizes.get(&page_id).copied().unwrap_or(0);
            let pages = self
                .page_bytes
                .saturating_sub(old_page)
                .saturating_add(page_len);
            let mut candidate = self.index.clone();
            candidate.first_sequence = first;
            candidate.next_sequence = next;
            candidate.space_fingerprint = Some(reference.space_fingerprint.clone());
            candidate.dropped = self.index.dropped.saturating_add(
                retired_files
                    .iter()
                    .filter(|n| n.starts_with("texture_field_"))
                    .count() as u64,
            );
            let header_len = encode_checked(&candidate)?.len() as u64;
            let fits = header_len <= MAX_HEADER_BYTES
                && pages
                    .saturating_add(header_len)
                    .saturating_add(HEADER_RESERVE)
                    <= self.metadata_budget()
                && self.data_bytes.saturating_add(size) <= self.max_bytes
                && (self.replayable || self.preview.len() < PREVIEW_FRAMES);
            if fits {
                break;
            }
            if self.replayable {
                let reason = if pages
                    .saturating_add(header_len)
                    .saturating_add(HEADER_RESERVE)
                    > self.metadata_budget()
                    || header_len > MAX_HEADER_BYTES
                {
                    "texture_metadata_budget_exceeded"
                } else {
                    "texture_storage_budget_exceeded"
                };
                return self.fail(reason);
            }
            let Some(old) = self.preview.pop_front() else {
                return self.fail("texture_metadata_budget_exceeded");
            };
            self.data_bytes = self
                .data_bytes
                .saturating_sub(old.sample_count.saturating_mul(24));
            first = old.sequence.saturating_add(1);
            retired_files.push(old.file_name);
            let old_page_id = old.sequence / PAGE_FRAMES;
            if first / PAGE_FRAMES != old_page_id && old_page_id != page_id {
                self.page_bytes = self
                    .page_bytes
                    .saturating_sub(self.page_sizes.remove(&old_page_id).unwrap_or(0));
                retired_files.push(page_name(old_page_id));
            }
        }
        let digest = fullmag_application::study_artifact_content_sha256(payload);
        if digest != reference.content_sha256 {
            bail!("accepted texture field checksum mismatch");
        }
        let m_bytes = usize::try_from(size).context("texture field too large")?;
        let bytes = payload
            .get(..m_bytes)
            .context("accepted texture magnetization length mismatch")?;
        frame.sha256 = if m_bytes == payload.len() {
            digest
        } else {
            fullmag_application::study_artifact_content_sha256(bytes)
        };
        *frames.last_mut().expect("new frame") = frame.clone();
        let page_bytes = encode_checked(&self.page(page_id, frames.clone()))?;
        if page_bytes.len() as u64 != page_len {
            bail!("texture page size changed unexpectedly");
        }
        crate::accepted_study_worker::write_live_file_atomically(
            &self.dir,
            &frame.file_name,
            bytes,
        )?;
        crate::accepted_study_worker::write_live_file_atomically(
            &self.dir,
            &page_name(page_id),
            &page_bytes,
        )?;
        let mut candidate = self.index.clone();
        candidate.first_sequence = first;
        candidate.next_sequence = next;
        candidate.space_fingerprint = Some(reference.space_fingerprint.clone());
        candidate.dropped = candidate.dropped.saturating_add(
            retired_files
                .iter()
                .filter(|n| n.starts_with("texture_field_"))
                .count() as u64,
        );
        let header = encode_checked(&candidate)?;
        crate::accepted_study_worker::write_live_file_atomically(&self.dir, PAGED_INDEX, &header)?;
        self.index = candidate;
        let previous_len = self.page_sizes.insert(page_id, page_len).unwrap_or(0);
        self.page_bytes = self
            .page_bytes
            .saturating_sub(previous_len)
            .saturating_add(page_len);
        self.tail = frames;
        self.data_bytes = self.data_bytes.saturating_add(size);
        if !self.replayable {
            self.preview.push_back(frame);
        }
        // Old readers may race this rotation and must retry on a new index.
        for name in retired_files {
            let _ = fs::remove_file(self.dir.join(name));
        }
        Ok(())
    }

    pub(crate) fn finish(&mut self) {
        fullmag_runner::set_live_texture_deadline(None);
        if self.blocked_existing {
            return;
        }
        if self.authored_every_s.is_some()
            || self.index.next_sequence > 0
            || self.index.fault.is_some()
        {
            self.index.completed = self.index.fault.is_none();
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

enum IndexStorage {
    Legacy(Vec<TextureSampleRef>),
    Paged {
        first: u64,
        next: u64,
        index: PagedIndex,
    },
}

struct ReadIndex {
    stage_id: String,
    authored_stage_id: Option<String>,
    monitors: Vec<fullmag_ir::TextureMonitorIR>,
    completed: bool,
    fault: Option<String>,
    space_fingerprint: Option<String>,
    storage: IndexStorage,
}

fn check_owner(
    run: &str,
    task: &str,
    attempt: &str,
    epoch: u64,
    stage: &str,
    id: &TextureStreamIdentity,
) -> Result<()> {
    if run != id.run_id
        || task != id.task_id
        || attempt != id.attempt_id
        || epoch != id.ownership_epoch
        || (!id.stage_id.is_empty() && stage != id.stage_id)
    {
        bail!("accepted texture index ownership mismatch");
    }
    Ok(())
}

fn read_index(dir: &Path, id: &TextureStreamIdentity) -> Result<Option<ReadIndex>> {
    let path = dir.join(PAGED_INDEX);
    match fs::symlink_metadata(&path) {
        Ok(_) => {
            let index: PagedIndex = decode_checked(&read_bounded(&path, MAX_HEADER_BYTES)?)?;
            if index.schema != PAGED_SCHEMA
                || index.first_sequence > index.next_sequence
                || (index.next_sequence > 0 && index.space_fingerprint.is_none())
                || index
                    .space_fingerprint
                    .as_ref()
                    .is_some_and(|s| s.is_empty() || s.len() > 256)
            {
                bail!("invalid paged texture index");
            }
            check_owner(
                &index.run_id,
                &index.task_id,
                &index.attempt_id,
                index.ownership_epoch,
                &index.stage_id,
                id,
            )?;
            Ok(Some(ReadIndex {
                stage_id: index.stage_id.clone(),
                authored_stage_id: index.authored_stage_id.clone(),
                monitors: index.monitors.clone(),
                completed: index.completed,
                fault: index.fault.clone(),
                space_fingerprint: index.space_fingerprint.clone(),
                storage: IndexStorage::Paged {
                    first: index.first_sequence,
                    next: index.next_sequence,
                    index,
                },
            }))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let path = dir.join(INDEX);
            match fs::symlink_metadata(&path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e.into()),
                Ok(_) => {
                    let legacy: TextureIndex =
                        serde_json::from_slice(&read_bounded(&path, 32 * 1024 * 1024)?)?;
                    if legacy.schema != SCHEMA {
                        bail!("invalid legacy texture index");
                    }
                    check_owner(
                        &legacy.run_id,
                        &legacy.task_id,
                        &legacy.attempt_id,
                        legacy.ownership_epoch,
                        &legacy.stage_id,
                        id,
                    )?;
                    Ok(Some(ReadIndex {
                        stage_id: legacy.stage_id,
                        authored_stage_id: None,
                        monitors: legacy.monitors,
                        completed: legacy.completed,
                        fault: legacy.fault,
                        space_fingerprint: legacy
                            .frames
                            .first()
                            .map(|f| f.space_fingerprint.clone()),
                        storage: IndexStorage::Legacy(legacy.frames),
                    }))
                }
            }
        }
        Err(e) => Err(e.into()),
    }
}

/// Resolve the authored alias only after validating the durable stream owner.
/// Legacy indexes without an alias retain their exact execution identity.
pub(crate) fn stream_authored_stage_id(
    dir: &Path,
    id: &TextureStreamIdentity,
) -> Result<Option<String>> {
    let index = read_index(dir, id)?.context("accepted texture index disappeared")?;
    if id.space_fingerprint.as_ref().is_some_and(|expected| {
        index.space_fingerprint.as_ref().is_some_and(|actual| actual != expected)
    }) {
        bail!("accepted texture index geometry mismatch");
    }
    Ok(index.authored_stage_id)
}

/// Match a requested authored stage without weakening the durable attempt owner
/// check. The alias is taken only from the checksummed, owner-validated index.
pub(crate) fn stream_targets_stage(
    dir: &Path,
    id: &TextureStreamIdentity,
    requested: &str,
) -> Result<bool> {
    let Some(index) = read_index(dir, id)? else {
        return Ok(false);
    };
    Ok(index.stage_id == requested || index.authored_stage_id.as_deref() == Some(requested))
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
            id.space_fingerprint = index.space_fingerprint.clone();
            streams.push((dir, id, index.monitors, index.completed));
        }
    }
    Ok(streams)
}

fn read_frame_bytes(dir: &Path, frame: &TextureSampleRef) -> Result<Vec<f64>> {
    validate_frame(frame)?;
    let size = frame
        .sample_count
        .checked_mul(24)
        .context("texture field size overflow")?;
    // The accepted live field budget is bounded independently of index size.
    if size > 512 * 1024 * 1024 {
        bail!("accepted texture field exceeds reader limit");
    }
    let path = dir.join(&frame.file_name);
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() != size {
        bail!("invalid accepted texture field length");
    }
    let bytes = read_bounded(&path, size)?;
    if bytes.len() as u64 != size
        || fullmag_application::study_artifact_content_sha256(&bytes) != frame.sha256
    {
        bail!("accepted texture field checksum mismatch");
    }
    Ok(bytes
        .chunks_exact(8)
        .map(|v| f64::from_le_bytes(v.try_into().unwrap()))
        .collect())
}

fn next_paged_frame(
    dir: &Path,
    index: &PagedIndex,
    first: u64,
    next: u64,
    after_sequence: Option<u64>,
    not_before: Option<f64>,
) -> Result<Option<TextureSampleRef>> {
    let start = match after_sequence {
        Some(u64::MAX) => return Ok(None),
        Some(s) => first.max(s + 1),
        None => first,
    };
    if start >= next {
        return Ok(None);
    }
    let mut lo = start / PAGE_FRAMES;
    let mut hi = (next - 1) / PAGE_FRAMES;
    // A time-qualified subscription can seek without scanning the entire run.
    if let Some(time) = not_before {
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let page = read_page(dir, index, mid)?;
            let last = page.frames.last().context("empty texture page")?;
            if last.time_s < time {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
    }
    let page = read_page(dir, index, lo)?;
    Ok(page.frames.into_iter().find(|f| {
        f.sequence >= start && f.sequence < next && not_before.is_none_or(|t| f.time_s >= t)
    }))
}

pub(crate) fn read_next_sample(
    dir: &Path,
    id: &TextureStreamIdentity,
    monitor_id: &str,
    after_sequence: Option<u64>,
    not_before: Option<f64>,
) -> Result<(Option<(TextureSampleRef, Vec<f64>)>, Option<String>)> {
    // A preview writer can retire a page after we read its header. Retry only
    // when the new header proves that the retention window advanced.
    for retry in 0..2 {
        let Some(index) = read_index(dir, id)? else {
            return Ok((None, None));
        };
        let not_before = if index.monitors.iter().any(|m| m.monitor_id == monitor_id) {
            None
        } else {
            not_before
        };
        let first = match &index.storage {
            IndexStorage::Paged { first, .. } => Some(*first),
            _ => None,
        };
        let result = (|| -> Result<Option<(TextureSampleRef, Vec<f64>)>> {
            let frame = match &index.storage {
                IndexStorage::Legacy(frames) => frames
                    .iter()
                    .find(|f| {
                        after_sequence.is_none_or(|s| f.sequence > s)
                            && not_before.is_none_or(|t| f.time_s >= t)
                    })
                    .cloned(),
                IndexStorage::Paged { first, next, index } => {
                    next_paged_frame(dir, index, *first, *next, after_sequence, not_before)?
                }
            };
            let Some(frame) = frame else {
                return Ok(None);
            };
            if id
                .space_fingerprint
                .as_ref()
                .is_some_and(|fp| fp != &frame.space_fingerprint)
            {
                bail!("accepted texture geometry differs from current field");
            }
            let values = read_frame_bytes(dir, &frame)?;
            Ok(Some((frame, values)))
        })();
        if result.is_err() && retry == 0 && first.is_some() {
            let newer = read_index(dir, id)?;
            let newer_first = newer.as_ref().and_then(|i| match &i.storage {
                IndexStorage::Paged { first, .. } => Some(*first),
                _ => None,
            });
            if newer_first > first {
                continue;
            }
        }
        return Ok((result?, index.fault));
    }
    unreachable!("bounded preview retry")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accepted_study_worker::AcceptedLiveMagnetizationRef;

    impl TextureSpoolWriter {
        fn record(&mut self, reference: &AcceptedLiveMagnetizationRef) -> Result<()> {
            let bytes = fs::read(self.dir.join(&reference.file_name))?;
            self.record_payload(reference, &bytes)
        }
    }

    fn writer(dir: &Path, replayable: bool) -> TextureSpoolWriter {
        TextureSpoolWriter::new(
            dir,
            "run",
            "task",
            "attempt",
            1,
            Some(1.0e-9),
            replayable,
            48,
            vec![],
            "stage",
        )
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
    fn authored_stage_alias_preserves_durable_ownership() {
        let dir = tempfile::tempdir().unwrap();
        let execution = fullmag_application::script_execution_id("dynamics", 3).unwrap();
        let mut writer = TextureSpoolWriter::new(
            dir.path(), "run", "task", "attempt", 1, Some(1.0e-9),
            true, 1_000_000, vec![], &execution,
        ).with_authored_stage_id(Some("dynamics"));
        writer.record(&reference(dir.path(), 0)).unwrap();
        let mut id = identity();
        id.stage_id = execution;
        assert_eq!(stream_authored_stage_id(dir.path(), &id).unwrap().as_deref(), Some("dynamics"));
        assert!(stream_targets_stage(dir.path(), &id, "dynamics").unwrap());
        assert!(stream_targets_stage(dir.path(), &id, &id.stage_id).unwrap());
        assert!(!stream_targets_stage(dir.path(), &id, "relax").unwrap());
        id.ownership_epoch = 2;
        assert!(stream_targets_stage(dir.path(), &id, "dynamics").is_err());
        assert!(stream_authored_stage_id(dir.path(), &id).is_err());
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
        let frame = first.unwrap().0;
        assert_eq!(frame.sequence, 1);
        assert!(frame.handoff_unix_ms.is_some_and(|t| t > 0));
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
        // The live file has already been superseded. Only the authenticated
        // handoff payload belongs to this accepted step.
        fs::write(&path, [0u8; 24]).unwrap();
        frame.content_sha256 = fullmag_application::study_artifact_content_sha256(&bytes);
        writer.record_payload(&frame, &bytes).unwrap();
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

    #[test]
    fn paged_replay_seeks_across_boundaries_and_checks_page_integrity() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = TextureSpoolWriter::new(
            dir.path(),
            "run",
            "task",
            "attempt",
            1,
            Some(1.0e-9),
            true,
            1_000_000,
            vec![],
            "stage",
        );
        for step in 0..130 {
            writer.record(&reference(dir.path(), step)).unwrap();
        }
        let (sample, _) =
            read_next_sample(dir.path(), &identity(), "live", Some(63), None).unwrap();
        assert_eq!(sample.unwrap().0.sequence, 64);
        let (sample, _) =
            read_next_sample(dir.path(), &identity(), "live", None, Some(80.5e-9)).unwrap();
        assert_eq!(sample.unwrap().0.sequence, 81);
        assert!(
            read_next_sample(dir.path(), &identity(), "live", Some(129), None)
                .unwrap()
                .0
                .is_none()
        );
        let path = dir.path().join(page_name(1));
        let mut bytes = fs::read(&path).unwrap();
        bytes[10] ^= 1;
        fs::write(&path, bytes).unwrap();
        assert!(read_next_sample(dir.path(), &identity(), "live", Some(63), None).is_err());
    }

    #[test]
    fn preview_rotates_pages_and_bounds_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = TextureSpoolWriter::new(
            dir.path(),
            "run",
            "task",
            "attempt",
            1,
            Some(1.0e-9),
            false,
            24 * PREVIEW_FRAMES as u64,
            vec![],
            "stage",
        );
        for step in 0..400 {
            writer.record(&reference(dir.path(), step)).unwrap();
        }
        assert!(writer.index.fault.is_none());
        assert!(writer.index.first_sequence > 0);
        assert!(writer.preview.len() <= PREVIEW_FRAMES);
        assert!(writer.page_bytes <= writer.metadata_budget());
        let (sample, _) = read_next_sample(dir.path(), &identity(), "live", Some(0), None).unwrap();
        assert_eq!(sample.unwrap().0.sequence, writer.index.first_sequence);
        assert!(!dir.path().join(page_name(0)).exists());
    }

    #[test]
    fn replayable_stops_at_metadata_budget_without_evicting() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = TextureSpoolWriter::new(
            dir.path(),
            "run",
            "task",
            "attempt",
            1,
            Some(1.0e-9),
            true,
            64 * 1024,
            vec![],
            "stage",
        );
        for step in 0..500 {
            writer.record(&reference(dir.path(), step)).unwrap();
        }
        assert_eq!(
            writer.index.fault.as_deref(),
            Some("texture_metadata_budget_exceeded")
        );
        assert_eq!(writer.index.first_sequence, 0);
        assert!(!writer.due(501.0e-9));
        writer.finish();
        assert!(!writer.index.completed);
        assert_eq!(
            read_next_sample(dir.path(), &identity(), "live", None, None)
                .unwrap()
                .0
                .unwrap()
                .0
                .sequence,
            0
        );
    }

    #[test]
    fn failed_field_read_is_not_reported_complete() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = writer(dir.path(), true);
        let mut frame = reference(dir.path(), 0);
        frame.content_sha256 = "bad".into();
        assert!(writer.record(&frame).is_err());
        assert_eq!(
            writer.index.fault.as_deref(),
            Some("texture_spool_write_failed")
        );
        writer.finish();
        assert!(!writer.index.completed);
        assert!(!writer.due(1.0e-9));
    }

    #[test]
    fn legacy_index_remains_readable() {
        let dir = tempfile::tempdir().unwrap();
        let source = reference(dir.path(), 0);
        let frame = TextureSampleRef {
            sequence: 0,
            source_step: 0,
            time_s: 0.0,
            handoff_unix_ms: None,
            file_name: "texture_field_000000000000.f64".into(),
            sha256: source.content_sha256,
            sample_count: 1,
            space_fingerprint: "layout".into(),
        };
        fs::copy(
            dir.path().join("source.f64"),
            dir.path().join(&frame.file_name),
        )
        .unwrap();
        let index = TextureIndex {
            schema: SCHEMA.into(),
            run_id: "run".into(),
            task_id: "task".into(),
            attempt_id: "attempt".into(),
            ownership_epoch: 1,
            stage_id: "stage".into(),
            frames: vec![frame],
            monitors: vec![],
            completed: true,
            dropped: 0,
            fault: None,
        };
        fs::write(dir.path().join(INDEX), serde_json::to_vec(&index).unwrap()).unwrap();
        let (sample, _) = read_next_sample(dir.path(), &identity(), "live", None, None).unwrap();
        let (reference, values) = sample.unwrap();
        assert_eq!(reference.handoff_unix_ms, None);
        assert_eq!(values, vec![0.0, 0.0, 1.0]);
    }

    #[test]
    fn unpublished_page_tail_is_not_visible_after_interrupted_publication() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = TextureSpoolWriter::new(
            dir.path(),
            "run",
            "task",
            "attempt",
            1,
            Some(1.0e-9),
            true,
            1_000_000,
            vec![],
            "stage",
        );
        writer.record(&reference(dir.path(), 0)).unwrap();
        let old_header = fs::read(dir.path().join(PAGED_INDEX)).unwrap();
        writer.record(&reference(dir.path(), 1)).unwrap();
        fs::write(dir.path().join(PAGED_INDEX), old_header).unwrap();
        assert!(
            read_next_sample(dir.path(), &identity(), "live", Some(0), None)
                .unwrap()
                .0
                .is_none()
        );
        assert_eq!(
            read_next_sample(dir.path(), &identity(), "live", None, None)
                .unwrap()
                .0
                .unwrap()
                .0
                .sequence,
            0
        );
    }

    #[test]
    fn writer_does_not_replace_an_existing_legacy_stream() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(INDEX), b"existing").unwrap();
        let mut writer = writer(dir.path(), true);
        assert!(writer.blocked_existing);
        assert!(writer.record(&reference(dir.path(), 0)).is_err());
        writer.finish();
        assert_eq!(fs::read(dir.path().join(INDEX)).unwrap(), b"existing");
        assert!(!dir.path().join(PAGED_INDEX).exists());
    }
}
