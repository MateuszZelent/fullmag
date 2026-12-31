//! Headless FEM scripts own an independent sequence of attempts. An accepted
//! worker keeps its own lease, admission proof and checkpoint selection.
use anyhow::{bail, ensure, Context, Result};
use fullmag_application::script_stage_contract::{ResolvedScriptStage, ScriptExecutionConfig};
use fullmag_ir::{ExistingOutputIR, OutputStorageIR, ProblemIR, StudyIR};
use fullmag_runner::project_storage::{
    ensure_no_reparse_ancestors, preflight_project_storage, ProjectStorageLease,
};
use fullmag_runner::solver_recovery::{
    latest_script_step, CheckpointOwner, CheckpointSource, StepRecovery,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};

mod relaxation;
pub(super) use relaxation::check_relaxation;
#[cfg(test)]
mod tests;

const DIRECTORY: &str = ".fullmag-solver-recovery";
const INDEX: &str = "attempts.v1.json";
const LOCK: &str = "writer.lock";

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    input_sha256: String,
    build_sha256: String,
    horizons: Vec<Option<u64>>,
}

fn problem_hash(problem: &ProblemIR) -> Result<String> {
    let mut value = serde_json::to_value(problem)?;
    if let Some(meta) = value
        .get_mut("problem_meta")
        .and_then(|v| v.as_object_mut())
    {
        // A plot or a comment can change the script digest without changing a run.
        meta.remove("script_source");
        meta.remove("source_hash");
        if let Some(runtime) = meta
            .get_mut("runtime_metadata")
            .and_then(|v| v.as_object_mut())
        {
            runtime.remove("output_storage");
            runtime.remove("resolved_output_storage");
            runtime.remove("output_storage_source_dir");
            runtime.remove("output_storage_source_stem");
        }
    }
    Ok(fullmag_session::canonical_json_sha256(&value))
}

fn hash_part(hash: &mut Sha256, label: &str, digest: &str) {
    hash.update(label.as_bytes());
    hash.update([0]);
    hash.update(digest.as_bytes());
}

fn value_hash(value: &impl Serialize) -> Result<String> {
    Ok(fullmag_session::canonical_json_sha256(
        &serde_json::to_value(value)?,
    ))
}

/// Check the stages that will run, with the default output target filled in.
fn check_stages(stages: &[ResolvedScriptStage]) -> Result<()> {
    ensure!(
        stages.iter().all(|s| s.action.is_none()),
        "script continuation does not support stage actions"
    );
    ensure!(
        matches!(stages.len(), 1 | 2)
            && (stages.len() == 1 || matches!(stages[0].ir.study, StudyIR::Relaxation { .. }))
            && matches!(
                stages[stages.len() - 1].ir.study,
                StudyIR::TimeEvolution { .. }
            ),
        "script continuation requires one FEM time run, optionally after a relaxation"
    );
    if let [relaxation, time] = stages {
        if let (Some(a), Some(b)) = (
            relaxation.ir.study.sampling().stage_autosave.as_ref(),
            time.ir.study.sampling().stage_autosave.as_ref(),
        ) {
            ensure!(
                a.target != b.target,
                "the relaxation and the time run both save to '{}'. Use separate output targets.",
                a.target
            );
        }
    }
    Ok(())
}

impl Request {
    /// `stages` are the materialized form of `config`. Hash the authored inputs,
    /// because the resolved stages also carry the paths of one attempt.
    pub(super) fn from_script(
        config: &ScriptExecutionConfig,
        stages: &[ResolvedScriptStage],
        initial_magnetization: Option<&[[f64; 3]]>,
    ) -> Result<Self> {
        check_stages(stages)?;
        let mut hash = Sha256::new();
        hash_part(&mut hash, "problem", &problem_hash(&config.ir)?);
        for stage in &config.stages {
            hash_part(&mut hash, "stage", &problem_hash(&stage.ir)?);
        }
        // These inputs are stored once per script, outside the stage problems.
        hash_part(
            &mut hash,
            "geometry",
            &value_hash(&config.shared_geometry_assets)?,
        );
        hash_part(
            &mut hash,
            "antenna",
            &value_hash(&config.antenna_inventory)?,
        );
        hash_part(&mut hash, "pipeline", &value_hash(&config.study_pipeline)?);
        if let Some(values) = initial_magnetization {
            let mut field = Sha256::new();
            for value in values.iter().flatten() {
                field.update(value.to_le_bytes());
            }
            hash_part(&mut hash, "initial", &format!("{:x}", field.finalize()));
        }
        let horizons = stages
            .iter()
            .map(|stage| Some(stage.until_seconds.to_bits()))
            .collect();
        Ok(Self {
            input_sha256: format!("{:x}", hash.finalize()),
            build_sha256: fullmag_session::hex_sha256(fullmag_build_info::stamp().as_bytes()),
            horizons,
        })
    }

    fn verify(&self, requested: &Self) -> Result<()> {
        ensure!(self.horizons == requested.horizons,
            "the stage end time changed. Continue a stopped run with the original until value. Use a new result to extend it.");
        ensure!(
            self.build_sha256 == requested.build_sha256,
            "the Fullmag build changed"
        );
        ensure!(self.input_sha256 == requested.input_sha256,
            "the script inputs changed. Check the mesh, material, field drive, seed, solver and sampling.");
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Attempt {
    owner: CheckpointOwner,
    leaf: String,
    source_sha256: Option<String>,
}

impl Attempt {
    fn output(&self, root: &Path) -> Result<PathBuf> {
        let original = root
            .file_name()
            .and_then(|s| s.to_str())
            .context("invalid result name")?;
        fullmag_session::repository_path::validate_store_id(&self.owner.attempt_id)?;
        fullmag_session::repository_path::validate_store_id(&self.owner.run_id)?;
        let valid = if self.owner.ownership_epoch == 1 {
            self.leaf == original && self.owner.run_id == self.owner.attempt_id
        } else {
            let (stem, suffix) = original
                .strip_suffix(".zarr")
                .map_or((original, ""), |stem| (stem, ".zarr"));
            (0..100).any(|n| self.leaf == format!("{stem}-{}-{n}{suffix}", self.owner.attempt_id))
        };
        ensure!(valid, "invalid script checkpoint result name");
        let path = root.with_file_name(&self.leaf);
        ensure_no_reparse_ancestors(&path).map_err(anyhow::Error::msg)?;
        ensure!(
            path.is_dir(),
            "prior result is unavailable at {}",
            path.display()
        );
        Ok(path)
    }

    fn source(&self, root: &Path, request: &Request) -> Result<Option<CheckpointSource>> {
        ensure!(
            self.owner.plan_sha256 == request.input_sha256 && self.owner.task_id == "time",
            "the checkpoint owner does not match the requested time stage"
        );
        let directory = self.output(root)?.join(DIRECTORY);
        ensure_no_reparse_ancestors(&directory).map_err(anyhow::Error::msg)?;
        let saved = latest_script_step(&directory, &self.owner)?;
        Ok(saved.map(|record| CheckpointSource {
            directory,
            owner: self.owner.clone(),
            sha256: record.sha256,
        }))
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Lineage {
    request: Request,
    latest: Attempt,
    // A retry can itself crash before publishing its first verified step.
    fallback: Option<Attempt>,
    completed: bool,
}

impl Lineage {
    fn read(path: &Path) -> Result<Self> {
        ensure_no_reparse_ancestors(path).map_err(anyhow::Error::msg)?;
        let file = File::open(path)?;
        ensure!(
            file.metadata()?.is_file() && file.metadata()?.len() <= 65536,
            "invalid script recovery index"
        );
        Ok(serde_json::from_reader(file)?)
    }

    fn write(&self, control: &Path) -> Result<()> {
        let path = control.join(INDEX);
        ensure_no_reparse_ancestors(&path).map_err(anyhow::Error::msg)?;
        let tmp = control.join(format!(".attempts-{}.tmp", uuid::Uuid::new_v4()));
        let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        serde_json::to_writer(&mut file, self)?;
        file.sync_all()?;
        drop(file);
        fs::rename(tmp, path)?;
        #[cfg(unix)]
        File::open(control)?.sync_all()?;
        Ok(())
    }
}

pub(super) struct ScriptRecovery {
    _lock: File,
    control: PathBuf,
    directory: PathBuf,
    state: Lineage,
    source: Option<CheckpointSource>,
}

fn lock_writer(control: &Path, fresh: bool) -> Result<File> {
    let lock_path = control.join(LOCK);
    ensure_no_reparse_ancestors(&lock_path).map_err(anyhow::Error::msg)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(fresh)
        .open(lock_path)
        .context("this result was not started with existing_output='continue'")?;
    ensure!(file.metadata()?.is_file(), "invalid script writer lock");
    match file.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => bail!(
            "the script result has an active writer at {}",
            control.display()
        ),
        Err(fs::TryLockError::Error(e)) => {
            return Err(e).with_context(|| {
                format!(
                    "cannot lock {}. Use a file system with exclusive file locks.",
                    control.display()
                )
            })
        }
    }
    Ok(file)
}

impl ScriptRecovery {
    pub(super) fn prepare(
        settings: &OutputStorageIR,
        default: &Path,
        script_dir: &Path,
        run_id: &str,
        request: Request,
        source_sha256: Option<String>,
    ) -> Result<Option<(ProjectStorageLease, Self)>> {
        let (root, _) =
            preflight_project_storage(settings, default, script_dir).map_err(anyhow::Error::msg)?;
        let control = root.join(DIRECTORY);
        let fresh = !root.try_exists()?;
        let mut reservation = settings.clone();
        let mut previous = None;
        let mut source = None;
        let mut lock = None;
        let (first_id, epoch) = if fresh {
            // If another launcher creates this result now, lose the reservation
            // instead of silently starting an unrelated continuation.
            reservation.existing_output = ExistingOutputIR::Error;
            (run_id.to_owned(), 1)
        } else {
            lock = Some(lock_writer(&control, false)?);
            let index_path = control.join(INDEX);
            let index = Lineage::read(&index_path).with_context(|| {
                format!(
                    "cannot read {}. Keep the prior result and select a new output directory.",
                    index_path.display()
                )
            })?;
            if index.completed {
                index.request.verify(&request)?;
                let output = index.latest.output(&root)?;
                #[derive(Deserialize)]
                struct Status {
                    status: String,
                }
                let metadata = output.join("artifacts/metadata.json");
                let final_state = output.join("artifacts/m_final.json");
                ensure_no_reparse_ancestors(&metadata).map_err(anyhow::Error::msg)?;
                ensure_no_reparse_ancestors(&final_state).map_err(anyhow::Error::msg)?;
                let saved: Status =
                    serde_json::from_reader(std::io::BufReader::new(File::open(metadata)?))?;
                ensure!(
                    saved.status == "completed" && final_state.is_file(),
                    "the completed result is incomplete at {}",
                    output.display()
                );
                println!("- already completed: {}", output.display());
                return Ok(None);
            }
            if let Some(fallback) = &index.fallback {
                ensure!(
                    fallback.owner.run_id == index.latest.owner.run_id
                        && fallback.owner.ownership_epoch.checked_add(1)
                            == Some(index.latest.owner.ownership_epoch),
                    "invalid script checkpoint lineage"
                );
            }
            // A refused first plan can leave an index without any saved state.
            // Inspect the old attempts with their own request before comparing inputs.
            for attempt in std::iter::once(&index.latest).chain(index.fallback.as_ref()) {
                if let Some(found) = attempt.source(&root, &index.request)? {
                    source = Some(found);
                    previous = Some(attempt.clone());
                    break;
                }
                if previous.is_none() {
                    let receipt = attempt
                        .output(&root)?
                        .join(DIRECTORY)
                        .join(relaxation::RECEIPT);
                    ensure_no_reparse_ancestors(&receipt).map_err(anyhow::Error::msg)?;
                    if receipt.try_exists()? {
                        previous = Some(attempt.clone());
                    }
                }
            }
            let parent = if let Some(saved) = &previous {
                index.request.verify(&request)?;
                let prior = saved.output(&root)?;
                let replay = tree_bytes(&prior)?;
                let available = fullmag_session::available_storage_bytes(&root)?;
                ensure!(
                    available >= replay,
                    "output replay needs {replay} bytes, only {available} are available"
                );
                eprintln!("- resume source: {}", prior.display());
                saved
            } else {
                eprintln!(
                    "- stopped before the first checkpoint in {}. Start in a new result.",
                    root.display()
                );
                &index.latest
            };
            reservation.existing_output = ExistingOutputIR::Timestamp;
            (
                parent.owner.run_id.clone(),
                parent
                    .owner
                    .ownership_epoch
                    .checked_add(1)
                    .context("script attempt counter exhausted")?,
            )
        };
        let lease = ProjectStorageLease::prepare(&reservation, default, script_dir, run_id)
            .map_err(anyhow::Error::msg)?;
        let output = &lease.resolved().output_dir;
        let directory = output.join(DIRECTORY);
        fs::create_dir(&directory)?;
        let lock = match lock {
            Some(lock) => lock,
            None => lock_writer(&control, true)?,
        };
        eprintln!("- script result: {}", output.display());
        let latest = Attempt {
            owner: CheckpointOwner {
                run_id: first_id,
                task_id: "time".into(),
                attempt_id: run_id.to_owned(),
                ownership_epoch: epoch,
                plan_sha256: request.input_sha256.clone(),
            },
            leaf: output
                .file_name()
                .and_then(|s| s.to_str())
                .context("invalid result name")?
                .into(),
            source_sha256,
        };
        let state = Lineage {
            request,
            latest,
            fallback: previous,
            completed: false,
        };
        state.write(&control)?;
        Ok(Some((
            lease,
            Self {
                _lock: lock,
                control,
                directory,
                state,
                source,
            },
        )))
    }

    pub(super) fn bind(
        &self,
        plan: &fullmag_ir::ExecutionPlanIR,
        problem: &ProblemIR,
        until: f64,
        stage: usize,
    ) -> Result<StepRecovery> {
        let fullmag_ir::BackendPlanIR::Fem(fem) = &plan.backend_plan else {
            bail!("script continuation requires a native FEM time run");
        };
        check_duration(fem.time_stage.start_time_s, until)?;
        let execution = fullmag_session::canonical_json_sha256(&serde_json::to_value((
            plan,
            problem.study.sampling(),
            // The IR intentionally skips the runtime thermal stream in JSON.
            fem.thermal_seed_config
                .as_ref()
                .map(|seed| (seed.resolved_seed(), seed.interval_offset())),
            until.to_bits(),
            stage,
            self.relaxation_digest()?,
        ))?);
        let potential_dofs = if fem.enable_demag {
            poisson_dof_bound(&fem.mesh)?
        } else {
            0
        };
        let budget =
            checkpoint_budget(fem.mesh.nodes.len() as u64, potential_dofs, fem.integrator)?;
        let available = fullmag_session::available_storage_bytes(&self.directory)?;
        ensure!(
            available >= budget,
            "the checkpoints need {budget} bytes, only {available} are available"
        );
        let recovery = StepRecovery::new(
            self.directory.clone(),
            self.state.latest.owner.clone(),
            execution,
            budget,
            self.source.clone(),
        )?;
        Ok(recovery.with_script_outputs())
    }

    pub(super) fn complete(&mut self) -> Result<()> {
        self.state.completed = true;
        self.state.write(&self.control)
    }
}

/// `duration` is relative to the stage start, which follows the relaxation.
fn check_duration(start: f64, duration: f64) -> Result<()> {
    ensure!(
        duration > 0.0 && (start + duration).is_finite() && start + duration > start,
        "script continuation needs a finite positive run time"
    );
    Ok(())
}

/// Each rank would open its own attempt, and a checkpoint covers one process.
pub(super) fn is_distributed(variable: impl Fn(&str) -> Option<String>) -> bool {
    [
        "OMPI_COMM_WORLD_SIZE",
        "PMIX_SIZE",
        "PMI_SIZE",
        "MPI_LOCALNRANKS",
    ]
    .iter()
    .filter_map(|name| variable(name))
    .any(|size| size.trim().parse::<u64>().is_ok_and(|size| size > 1))
}

// The magnetization is P1. The native Poisson solve normally uses P2,
// including the air region. A pyramid selects P1 on the whole mesh.
fn poisson_dof_bound(mesh: &fullmag_ir::MeshIR) -> Result<u64> {
    use fullmag_ir::FemCellTypeIR::{Hex8, Prism6, Pyramid5, Tet4};

    let cells = &mesh.cells.types;
    if cells.contains(&Pyramid5) {
        return Ok(mesh.nodes.len() as u64);
    }
    if cells.iter().all(|cell| *cell == Tet4) {
        return mesh
            .p2_tet4_dof_count()
            .map(|n| n as u64)
            .map_err(anyhow::Error::msg);
    }
    // Bound the extra edge, face and interior values by counting shared
    // entities in each incident cell. No extra connectivity map is needed.
    cells
        .iter()
        .try_fold(mesh.nodes.len() as u64, |count, cell| {
            let extra = match cell {
                Tet4 => 6,
                Prism6 => 12,
                Hex8 => 19,
                Pyramid5 => 0,
            };
            count.checked_add(extra).context("Poisson size overflow")
        })
}

fn checkpoint_budget(
    nodes: u64,
    potential_dofs: u64,
    integrator: Option<fullmag_ir::IntegratorChoice>,
) -> Result<u64> {
    let save_derivative =
        potential_dofs != 0 && integrator == Some(fullmag_ir::IntegratorChoice::Rk23);
    // Two generations and one in-flight replacement. Each has a control record.
    nodes
        .checked_mul(if save_derivative { 6 } else { 3 })
        .and_then(|n| n.checked_add(potential_dofs))
        .and_then(|n| n.checked_mul(8))
        .and_then(|n| n.checked_add(8 * 1024 * 1024))
        .and_then(|n| n.checked_mul(3))
        .context("checkpoint budget overflow")
}

fn tree_bytes(root: &Path) -> Result<u64> {
    ensure_no_reparse_ancestors(root).map_err(anyhow::Error::msg)?;
    let mut total = 0u64;
    let mut stack = vec![root.to_owned()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(dir)? {
            let item = entry?;
            let ty = item.file_type()?;
            ensure_no_reparse_ancestors(&item.path()).map_err(anyhow::Error::msg)?;
            if ty.is_dir() {
                stack.push(item.path());
            } else {
                ensure!(ty.is_file(), "invalid entry in the prior result");
                total = total
                    .checked_add(item.metadata()?.len())
                    .context("result size overflow")?;
            }
        }
    }
    Ok(total)
}
