//! Opt-in, bounded CUPTI activity capture for headless FEM GPU stages.
use anyhow::{bail, Context, Result};
use fullmag_ir::{BackendPlanIR, ExecutionPlanIR, FemEigenEngineIR, ProblemIR, StudyIR};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const MAX_DURATION_MS: u32 = 120_000;

#[derive(Clone, Copy)]
struct Capture {
    environment: &'static str,
    activity: &'static str,
    receipt: &'static str,
    schema: &'static str,
    max_bytes: u64,
    keep_modal_counters: bool,
}

const MODAL: Capture = Capture {
    environment: "FULLMAG_FEM_MODAL_CUDA_TRACE",
    activity: "modal-cuda-activity.ndjson",
    receipt: "modal-cuda-activity.json",
    schema: "fullmag.headless.modal_cuda_activity.v1",
    max_bytes: 64 * 1024 * 1024,
    keep_modal_counters: true,
};

const NONLINEAR: Capture = Capture {
    environment: "FULLMAG_FEM_NONLINEAR_CUDA_TRACE",
    activity: "nonlinear-cuda-activity.ndjson",
    receipt: "nonlinear-cuda-activity.json",
    schema: "fullmag.headless.nonlinear_cuda_activity.v1",
    max_bytes: 512 * 1024 * 1024,
    keep_modal_counters: false,
};

pub(crate) struct StageCudaTrace {
    target: Capture,
    capture: fullmag_runner::FemCudaTrace,
    activity: File,
    receipt: PathBuf,
}

impl StageCudaTrace {
    pub(crate) fn start(
        headless: bool,
        problem: &ProblemIR,
        plan: &ExecutionPlanIR,
        directory: &Path,
    ) -> Result<Option<Self>> {
        if !headless {
            return Ok(None);
        }
        let target = match &plan.backend_plan {
            BackendPlanIR::FemEigen(_)
                if plan
                    .provenance
                    .fem_eigen_execution_resolution
                    .as_ref()
                    .is_some_and(|resolved| {
                        resolved.resolved_engine == FemEigenEngineIR::GpuModalDeviceKrylov
                    }) =>
            {
                MODAL
            }
            BackendPlanIR::Fem(_)
                if matches!(
                    &problem.study,
                    StudyIR::NonlinearDispersion { .. } | StudyIR::FloquetStability { .. }
                ) && matches!(
                    problem
                        .problem_meta
                        .runtime_metadata
                        .get("runtime_selection")
                        .and_then(|selection| selection.get("device"))
                        .and_then(serde_json::Value::as_str),
                    Some("gpu" | "cuda")
                ) =>
            {
                NONLINEAR
            }
            _ => return Ok(None),
        };
        match std::env::var_os(target.environment) {
            None => return Ok(None),
            Some(value) if value == "0" => return Ok(None),
            Some(value) if value == "1" => {}
            Some(_) => bail!("{} must be 0 or 1", target.environment),
        }
        let path = directory.join(target.activity);
        let activity = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .with_context(|| format!("create CUDA activity artifact {}", path.display()))?;
        let capture = if target.keep_modal_counters {
            fullmag_runner::FemCudaTrace::start_modal_sample(
                &activity,
                target.max_bytes,
                MAX_DURATION_MS,
            )
        } else {
            fullmag_runner::FemCudaTrace::start_device(&activity, target.max_bytes, MAX_DURATION_MS)
        }
        .map_err(anyhow::Error::msg)?;
        Ok(Some(Self {
            target,
            capture,
            activity,
            receipt: directory.join(target.receipt),
        }))
    }

    pub(crate) fn finish(mut self, run_id: &str, stage_id: &str) -> Result<()> {
        let end = self.capture.finish().map_err(anyhow::Error::msg)?;
        self.activity.sync_all()?;
        self.activity.seek(SeekFrom::Start(0))?;
        let mut hasher = Sha256::new();
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let count = self.activity.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            hasher.update(&buffer[..count]);
        }
        crate::script_launch::write_json_atomically(
            &self.receipt,
            &serde_json::json!({
                "schema": self.target.schema,
                "run_id": run_id,
                "stage_id": stage_id,
                "activity_filename": self.target.activity,
                "activity_sha256": format!("{:x}", hasher.finalize()),
                "activity_bytes": self.activity.metadata()?.len(),
                "limits_apply_to": if self.target.keep_modal_counters { "ndjson_sample" } else { "device_activity" },
                "max_bytes": self.target.max_bytes,
                "max_duration_ms": MAX_DURATION_MS,
                "end": end,
            }),
        )?;
        Ok(())
    }
}
