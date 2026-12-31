//! Restore the output through the same bounded queue as a live FEM time stage.
//! The checkpoint covers only the flushed prefix. A crash can leave newer bytes.
use crate::artifact_pipeline::{ArtifactRecorder, FieldSampleTargets};
use crate::project_storage::open_verified_artifact;
use crate::solver_diagnostics::SOLVER_TRACE_SCHEMA;
use crate::types::{FieldSnapshot, RunError, StepStats};
use serde::de::{Deserializer as _, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};

#[cfg(test)]
mod tests;

pub(crate) fn check_outputs(
    problem: &fullmag_ir::ProblemIR,
    outputs: &[fullmag_ir::OutputIR],
) -> Result<(), RunError> {
    use fullmag_ir::{AutosaveFormatIR, OutputIR};
    let sampling = problem.study.sampling();
    let policy = sampling.stage_autosave.as_ref();
    let tracks_vortex = problem
        .problem_meta
        .runtime_metadata
        .contains_key("vortex_diagnostics")
        || policy.and_then(|p| p.table.as_ref()).is_some_and(|table| {
            table
                .quantities
                .iter()
                .any(|quantity| quantity.starts_with("vortex_core_"))
        });
    if tracks_vortex {
        return Err(RunError {
            message: "script continuation does not restore the vortex core tracker. \
                      Remove the vortex diagnostics or use a new result."
                .into(),
        });
    }
    let has_m = policy.is_some_and(|p| p.fields.iter().any(|field| field.quantity == "m"));
    if sampling.table_autosave.is_some()
        || policy.is_some_and(|p| {
            p.format != AutosaveFormatIR::Zarr
                || p.table
                    .as_ref()
                    .is_some_and(|table| table.every_steps.is_some())
                || p.fields
                    .iter()
                    .any(|field| field.quantity != "m" || field.every_steps.is_some())
        })
        || outputs.iter().any(|output| match output {
            OutputIR::Field { name, .. } | OutputIR::FieldResolvedAuto { name, .. } => {
                !has_m || name != "m"
            }
            OutputIR::Scalar { .. } | OutputIR::ScalarResolvedAuto { .. } => false,
            _ => true,
        })
    {
        return Err(RunError {
            message: "script continuation supports physical-time Zarr tables and magnetization fields only"
                .into(),
        });
    }
    Ok(())
}

pub(crate) const TRACE: &str = "trace.part";
const FRAMES: &str = "m-index.v1.bin";

fn message(e: impl std::fmt::Display) -> String {
    format!("FEM script output recovery: {e}")
}

fn result_root(control: &Path) -> Result<&Path, String> {
    control
        .parent()
        .ok_or_else(|| message("missing result folder"))
}

fn relative(root: &Path, path: &Path) -> Result<PathBuf, String> {
    let relative = path.strip_prefix(root).map_err(message)?;
    if relative
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(message("invalid artifact path"));
    }
    Ok(relative.to_path_buf())
}

fn artifact(control: &Path, path: &Path) -> Result<File, String> {
    let root = result_root(control)?;
    let relative = relative(root, &root.join(path))?;
    open_verified_artifact(root, &relative)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub(crate) struct TracePrefix {
    published: PathBuf,
    bytes: u64,
    sha256: [u8; 32],
}

pub(crate) struct TraceDigest {
    published: PathBuf,
    hash: Sha256,
    bytes: u64,
}

impl TraceDigest {
    pub(crate) fn new(control: &Path, output: &Path) -> Result<Self, String> {
        let path = output.join(crate::artifacts::SOLVER_DIAGNOSTIC_TRACE_ARTIFACT);
        Ok(Self {
            published: relative(result_root(control)?, &path)?,
            hash: Sha256::new(),
            bytes: 0,
        })
    }

    pub(crate) fn update(&mut self, data: &[u8]) {
        self.hash.update(data);
        self.bytes += data.len() as u64;
    }

    pub(crate) fn prefix(&self) -> TracePrefix {
        TracePrefix {
            published: self.published.clone(),
            bytes: self.bytes,
            sha256: self.hash.clone().finalize().into(),
        }
    }
}

struct Rows<F>(F);

impl<'de, F> Visitor<'de> for Rows<F>
where
    F: FnMut(StepStats) -> Result<(), String>,
{
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the accepted solver steps")
    }
    fn visit_seq<A: SeqAccess<'de>>(mut self, mut seq: A) -> Result<(), A::Error> {
        while let Some(step) = seq.next_element::<StepStats>()? {
            (self.0)(step).map_err(serde::de::Error::custom)?;
        }
        Ok(())
    }
}

struct PrefixReader {
    file: io::Take<File>,
    hash: Sha256,
}

impl Read for PrefixReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.file.read(buf)?;
        self.hash.update(&buf[..count]);
        Ok(count)
    }
}

impl TracePrefix {
    fn open(&self, control: &Path) -> Result<PrefixReader, String> {
        let file = if control.join(TRACE).try_exists().map_err(message)? {
            open_verified_artifact(control, Path::new(TRACE))?
        } else {
            artifact(control, &self.published)?
        };
        Ok(PrefixReader {
            file: file.take(self.bytes),
            hash: Sha256::new(),
        })
    }

    fn finish(&self, bytes: PrefixReader) -> Result<(), String> {
        if bytes.file.limit() != 0 || <[u8; 32]>::from(bytes.hash.finalize()) != self.sha256 {
            return Err(message("missing or changed solver steps"));
        }
        Ok(())
    }

    fn verify(&self, control: &Path) -> Result<(), String> {
        let mut bytes = self.open(control)?;
        io::copy(&mut bytes, &mut io::sink()).map_err(message)?;
        self.finish(bytes)
    }

    fn read(
        &self,
        control: &Path,
        consume: impl FnMut(StepStats) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut bytes = self.open(control)?;
        let mut input = BufReader::new(&mut bytes);
        let header = format!("{{\"schema_version\":\"{SOLVER_TRACE_SCHEMA}\",\"steps\":");
        let mut found = vec![0; header.len()];
        input.read_exact(&mut found).map_err(message)?;
        if header.as_bytes() != found {
            return Err(message("invalid solver trace header"));
        }
        // The last committed row has neither a comma nor a closing bracket.
        let mut json = serde_json::Deserializer::from_reader(input.chain(&b"]"[..]));
        json.deserialize_seq(Rows(consume)).map_err(message)?;
        json.end().map_err(message)?;
        self.finish(bytes)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub(crate) struct FramePrefix {
    field: PathBuf,
    count: u64,
    sha256: [u8; 32],
}

pub(crate) struct FrameWriter {
    field: PathBuf,
    count: u64,
    hash: Sha256,
    index: BufWriter<File>,
}

impl FrameWriter {
    pub(crate) fn new(control: &Path, field: &Path) -> Result<Self, String> {
        let field = relative(result_root(control)?, field)?;
        let file = File::create_new(control.join(FRAMES)).map_err(message)?;
        Ok(Self {
            field,
            count: 0,
            hash: Sha256::new(),
            index: BufWriter::new(file),
        })
    }

    pub(crate) fn append(
        &mut self,
        step: u64,
        time: f64,
        dt: f64,
        values: &[f64],
    ) -> Result<(), String> {
        for bits in [step, time.to_bits(), dt.to_bits()] {
            let bytes = bits.to_le_bytes();
            self.index.write_all(&bytes).map_err(message)?;
            self.hash.update(bytes);
        }
        for value in values {
            self.hash.update(value.to_le_bytes());
        }
        self.count += 1;
        Ok(())
    }

    pub(crate) fn checkpoint(&mut self) -> Result<FramePrefix, String> {
        self.index.flush().map_err(message)?;
        self.index.get_ref().sync_all().map_err(message)?;
        Ok(FramePrefix {
            field: self.field.clone(),
            count: self.count,
            sha256: self.hash.clone().finalize().into(),
        })
    }
}

struct FrameReader<'a> {
    prefix: &'a FramePrefix,
    control: &'a Path,
    nodes: usize,
    chunk_rows: u64,
    chunk: Option<File>,
    index: BufReader<File>,
    next: Option<[u64; 3]>,
    row: u64,
    hash: Sha256,
}

impl<'a> FrameReader<'a> {
    fn new(control: &'a Path, prefix: &'a FramePrefix, nodes: usize) -> Result<Self, String> {
        let mut chunk_rows = 1;
        if prefix.count > 0 {
            let metadata = artifact(control, &prefix.field.join(".zarray"))?;
            let a: serde_json::Value =
                serde_json::from_reader(metadata.take(64 * 1024)).map_err(message)?;
            let width = nodes.checked_mul(3).ok_or("invalid magnetization width")?;
            chunk_rows = a["chunks"][0].as_u64().unwrap_or(0);
            if nodes == 0
                || chunk_rows == 0
                || a["shape"][0].as_u64().unwrap_or(0) < prefix.count
                || a["chunks"][1] != width
                || a["shape"][1] != width
                || a["dtype"] != "<f8"
                || a["order"] != "C"
                || !a["filters"].is_null()
                || !a["compressor"].is_null()
            {
                return Err(message("the Zarr magnetization layout or length changed"));
            }
        }
        let index = BufReader::new(open_verified_artifact(control, Path::new(FRAMES))?);
        let mut reader = Self {
            prefix,
            control,
            nodes,
            chunk_rows,
            chunk: None,
            index,
            next: None,
            row: 0,
            hash: Sha256::new(),
        };
        reader.advance()?;
        Ok(reader)
    }

    fn advance(&mut self) -> Result<(), String> {
        if self.row == self.prefix.count {
            self.next = None;
            return Ok(());
        }
        let mut stamp = [0; 3];
        for part in &mut stamp {
            let mut word = [0; 8];
            self.index.read_exact(&mut word).map_err(message)?;
            self.hash.update(word);
            *part = u64::from_le_bytes(word);
        }
        self.next = Some(stamp);
        Ok(())
    }

    fn read_row(&mut self, buffer: &mut [u8]) -> Result<(), String> {
        if self.row % self.chunk_rows == 0 {
            let path = self
                .prefix
                .field
                .join(format!("{}.0", self.row / self.chunk_rows));
            self.chunk = Some(artifact(self.control, &path)?);
        }
        let chunk = self.chunk.as_mut().expect("opened the field chunk");
        let mut left = self.nodes.checked_mul(24).ok_or("invalid field size")?;
        while left > 0 {
            let count = left.min(buffer.len());
            chunk.read_exact(&mut buffer[..count]).map_err(message)?;
            self.hash.update(&buffer[..count]);
            left -= count;
        }
        self.row += 1;
        self.advance()
    }

    fn verify(mut self) -> Result<(), String> {
        let mut buffer = [0; 65536];
        while self.next.is_some() {
            self.read_row(&mut buffer)?;
        }
        self.finish()
    }

    fn at(&mut self, step: u64, time: f64) -> Result<Option<FieldSnapshot>, String> {
        let Some([next, t, dt]) = self.next else {
            return Ok(None);
        };
        if next > step {
            return Ok(None);
        }
        if next != step || t != time.to_bits() {
            return Err(message(
                "the magnetization frame clock differs from the solver clock",
            ));
        }
        let mut bytes = vec![0u8; self.nodes.checked_mul(24).ok_or("invalid field size")?];
        self.read_row(&mut bytes)?;
        let mut values = vec![0.0; self.nodes * 3];
        for (i, word) in bytes.chunks_exact(8).enumerate() {
            values[(i % self.nodes) * 3 + i / self.nodes] =
                f64::from_le_bytes(word.try_into().expect("f64 width"));
        }
        Ok(Some(FieldSnapshot {
            name: "m".into(),
            step,
            time,
            solver_dt: f64::from_bits(dt),
            component_count: 3,
            component_order: "xyz".into(),
            location: "node".into(),
            scope: "full".into(),
            revision: step.saturating_add(1),
            values,
        }))
    }

    fn finish(self) -> Result<(), String> {
        if self.row != self.prefix.count
            || <[u8; 32]>::from(self.hash.finalize()) != self.prefix.sha256
        {
            return Err(message("missing or changed magnetization frames"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct OutputPrefix {
    pub(crate) trace: TracePrefix,
    pub(crate) frames: Option<FramePrefix>,
    pub(crate) initial: Option<Box<StepStats>>,
    pub(crate) last: Box<StepStats>,
}

impl OutputPrefix {
    // Refuse a damaged prefix before claiming a new result. Replay checks
    // the bytes again to catch changes between preflight and consumption.
    pub(crate) fn verify(&self, control: &Path, nodes: usize) -> Result<(), String> {
        self.trace.verify(control)?;
        if let Some(prefix) = self.frames.as_ref() {
            FrameReader::new(control, prefix, nodes)?.verify()?;
        }
        Ok(())
    }

    pub(crate) fn replay(
        &self,
        control: &Path,
        nodes: usize,
        start: f64,
        step: u64,
        time: f64,
        artifacts: &mut ArtifactRecorder,
        steps: &mut Vec<StepStats>,
    ) -> Result<(), RunError> {
        let error = |message| RunError { message };
        let mut frames = self
            .frames
            .as_ref()
            .map(|prefix| FrameReader::new(control, prefix, nodes))
            .transpose()
            .map_err(error)?;
        let mut frame = |n, t, writer: &mut ArtifactRecorder| -> Result<(), String> {
            if let Some(reader) = frames.as_mut() {
                if let Some(sample) = reader.at(n, t)? {
                    writer
                        .record_field_sample(sample, FieldSampleTargets::RegularAndStage)
                        .map_err(|e| e.message)?;
                }
            }
            Ok(())
        };
        frame(0, start, artifacts).map_err(error)?;
        if let Some(initial) = self.initial.as_deref() {
            if initial.step != 0 || initial.time != start {
                return Err(error(message("wrong initial table coordinate")));
            }
            artifacts.record_stage_autosave_scalar(initial)?;
        }
        let mut previous = (0u64, start);
        let mut accept = |stats: StepStats| -> Result<(), String> {
            if stats.step != previous.0 + 1
                || stats.step > step
                || !stats.time.is_finite()
                || stats.time <= previous.1
                || stats.time > time
            {
                return Err(message("the accepted solver sequence is incomplete"));
            }
            previous = (stats.step, stats.time);
            frame(stats.step, stats.time, artifacts)?;
            artifacts.record_scalar(&stats).map_err(|e| e.message)?;
            artifacts
                .record_fem_step(stats, steps)
                .map_err(|e| e.message)
        };
        self.trace.read(control, &mut accept).map_err(error)?;
        // The stream holds back one row to attach end-of-run diagnostics.
        accept((*self.last).clone()).map_err(error)?;
        if previous != (step, time) {
            return Err(error(message("the output does not end at the checkpoint")));
        }
        if let Some(reader) = frames {
            reader.finish().map_err(error)?;
        }
        Ok(())
    }
}
