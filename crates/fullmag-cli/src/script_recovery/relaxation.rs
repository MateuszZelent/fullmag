//! Carry a completed relaxation into the next attempt. The drive checkpoint
//! pins the receipt. The original run keeps its own files and identifiers.
use super::*;
use fullmag_runner::{RunResult, RunStatus, StepStats};
use std::io::BufReader;
use std::path::Component;

pub(super) const RECEIPT: &str = "relaxation.v1.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Relaxation {
    plan_sha256: String,
    archive_sha256: String,
    rows: usize,
    initial: Option<StepStats>,
    last: Option<StepStats>,
    completion: Option<fullmag_ir::StageCompletionIR>,
}

#[derive(Deserialize)]
struct Trace {
    steps: Vec<StepStats>,
}

#[derive(Deserialize)]
struct FinalState {
    values: Vec<[f64; 3]>,
}

fn archive(
    root: &Path,
    stage: &Path,
    target: Option<&str>,
    copy_to: Option<&Path>,
) -> Result<String> {
    ensure!(
        stage.starts_with("stages")
            && stage.components().count() == 2
            && stage
                .components()
                .all(|c| matches!(c, Component::Normal(_))),
        "invalid relaxation stage"
    );
    let mut stack = vec![stage.to_owned()];
    if let Some(target) = target {
        ensure!(
            matches!(
                Path::new(target).components().next(),
                Some(Component::Normal(_))
            ) && Path::new(target).components().count() == 1,
            "invalid relaxation target"
        );
        for suffix in [".autosave.json", ".zarr"] {
            stack.push(Path::new("artifacts").join(format!("{target}{suffix}")));
        }
    }
    let mut digest = Sha256::new();
    while let Some(path) = stack.pop() {
        let source = root.join(&path);
        ensure_no_reparse_ancestors(&source).map_err(anyhow::Error::msg)?;
        let metadata = fs::symlink_metadata(&source)?;
        let dest = copy_to.map(|r| r.join(&path));
        if let Some(to) = dest.as_ref() {
            ensure_no_reparse_ancestors(to).map_err(anyhow::Error::msg)?;
            fs::create_dir_all(to.parent().context("missing archive parent")?)?;
        }
        if metadata.is_dir() {
            if let Some(to) = dest {
                fs::create_dir_all(to)?;
            }
            let mut children = fs::read_dir(source)?
                .map(|e| e.map(|e| path.join(e.file_name())))
                .collect::<std::io::Result<Vec<_>>>()?;
            children.sort();
            stack.extend(children);
            continue;
        }
        ensure!(metadata.is_file(), "invalid relaxation artifact");
        let file = if let Some(to) = dest {
            fullmag_runner::project_storage::copy_owned_artifact(root, &path, &to)
                .map_err(anyhow::Error::msg)?;
            to
        } else {
            source
        };
        let name = path.to_str().context("invalid artifact name")?;
        digest.update((name.len() as u64).to_le_bytes());
        digest.update(name.as_bytes());
        digest.update(metadata.len().to_le_bytes());
        let size = std::io::copy(&mut File::open(file)?, &mut digest)?;
        ensure!(
            size == metadata.len(),
            "relaxation artifact changed during verification"
        );
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn check_plan(plan: &fullmag_ir::ExecutionPlanIR) -> Result<String> {
    let fullmag_ir::BackendPlanIR::Fem(fem) = &plan.backend_plan else {
        bail!("script continuation requires a native FEM relaxation")
    };
    let algorithm = fem.relaxation.as_ref().map(|control| control.algorithm);
    ensure!(
        algorithm.is_some_and(|a| a != fullmag_ir::RelaxationAlgorithmIR::TangentNewton)
            && fem.fe_order == 1,
        "script continuation stores P1 magnetization. Use order=1 and a P1 relaxation method."
    );
    ensure!(
        fem.llb.is_none(),
        "script continuation requires an LLG relaxation, not LLB"
    );
    ensure!(
        fem.mechanics.is_none()
            && fem.magnetoelastic.is_none()
            && fem.mtj_interfaces.is_none()
            && fem.current_modules.is_empty()
            && fem.charge_transport_plans.is_empty()
            && fem.spin_transport_plans.is_empty()
            && fem.current_density.is_none()
            && fem.spin_torque_contract.is_none()
            && !fem.has_oersted_cylinder
            && fem.oersted_field_xyz.is_none()
            && fem.oersted_realization.is_none(),
        "script continuation requires an uncoupled FEM relaxation without currents"
    );
    Ok(fullmag_session::canonical_json_sha256(
        &serde_json::to_value(plan)?,
    ))
}

/// Refuse a relaxation that a later attempt could not reuse before it runs.
pub(crate) fn check_relaxation(
    problem: &ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
) -> Result<()> {
    check_plan(plan)?;
    target(problem)?;
    Ok(())
}

fn target(problem: &ProblemIR) -> Result<Option<&str>> {
    let policy = problem.study.sampling().stage_autosave.as_ref();
    if let Some(p) = policy {
        ensure!(
            p.format == fullmag_ir::AutosaveFormatIR::Zarr
                && p.layout == fullmag_ir::AutosaveLayoutIR::Separate,
            "script continuation needs format=\"zarr\" and layout=\"separate\" in the relaxation autosave"
        );
    }
    Ok(policy.map(|p| p.target.as_str()))
}

impl ScriptRecovery {
    pub(in crate::script_recovery) fn relaxation_digest(&self) -> Result<Option<String>> {
        if self.state.request.horizons.len() == 1 {
            return Ok(None);
        }
        let receipt = self.directory.join(RECEIPT);
        ensure_no_reparse_ancestors(&receipt).map_err(anyhow::Error::msg)?;
        Ok(Some(fullmag_session::hex_sha256(&fs::read(receipt)?)))
    }

    pub(crate) fn save_relaxation(
        &self,
        problem: &ProblemIR,
        plan: &fullmag_ir::ExecutionPlanIR,
        stage_dir: &Path,
        result: &RunResult,
    ) -> Result<()> {
        let root = self.directory.parent().context("missing script result")?;
        let stage = stage_dir.strip_prefix(root)?;
        let receipt = Relaxation {
            plan_sha256: check_plan(plan)?,
            archive_sha256: archive(root, stage, target(problem)?, None)?,
            rows: result.steps.len(),
            initial: result.steps.first().filter(|s| s.step == 0).cloned(),
            last: result.steps.last().cloned(),
            completion: result.completion.clone(),
        };
        let pending = self.directory.join("relaxation.part");
        let mut file = File::create_new(&pending)?;
        serde_json::to_writer(&mut file, &receipt)?;
        file.sync_all()?;
        drop(file);
        fs::rename(pending, self.directory.join(RECEIPT))?;
        Ok(())
    }

    pub(crate) fn restore_relaxation(
        &self,
        problem: &ProblemIR,
        plan: &fullmag_ir::ExecutionPlanIR,
        stage_dir: &Path,
    ) -> Result<Option<RunResult>> {
        let plan_hash = check_plan(plan)?;
        let target = target(problem)?;
        let Some(previous) = self.state.fallback.as_ref() else {
            return Ok(None);
        };
        let original = self.control.parent().context("missing script result")?;
        let prior = previous.output(original)?;
        let directory = prior.join(DIRECTORY);
        if self.source.is_none() && !directory.join(RECEIPT).try_exists()? {
            return Ok(None);
        }
        let root = self.directory.parent().context("missing script result")?;
        let stage = stage_dir.strip_prefix(root)?;
        let path = self.directory.join("relaxation.part");
        fullmag_runner::project_storage::copy_owned_artifact(&directory, Path::new(RECEIPT), &path)
            .map_err(anyhow::Error::msg)?;
        let saved: Relaxation = serde_json::from_reader(BufReader::new(File::open(&path)?))?;
        ensure!(
            saved.plan_sha256 == plan_hash,
            "the relaxation plan changed"
        );
        ensure!(
            saved.archive_sha256 == archive(&prior, stage, target, Some(root))?,
            "the completed relaxation in {} changed",
            prior.display()
        );
        let state: FinalState =
            serde_json::from_reader(BufReader::new(File::open(stage_dir.join("m_final.json"))?))?;
        let mut steps = Vec::new();
        if let Some(initial) = saved.initial {
            steps.push(initial);
        }
        if steps.len() < saved.rows {
            let path = stage_dir.join("solver/accepted_steps.v1.json");
            let mut trace: Trace = serde_json::from_reader(BufReader::new(File::open(&path)?))?;
            steps.append(&mut trace.steps);
        }
        ensure!(
            steps.len() == saved.rows
                && steps.last().map(|s| s.step) == saved.last.as_ref().map(|s| s.step),
            "the prior relaxation trace is incomplete"
        );
        if let (Some(row), Some(last)) = (steps.last_mut(), saved.last) {
            *row = last;
        }
        fs::rename(path, self.directory.join(RECEIPT))?;
        eprintln!(
            "- completed relaxation from {}",
            prior.join(stage).display()
        );
        Ok(Some(RunResult {
            status: RunStatus::Completed,
            steps,
            final_magnetization: state.values,
            completion: saved.completion,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn relaxation_replay_copies_only_the_selected_stage_and_target() {
        let prior = tempfile::tempdir().unwrap();
        let new = tempfile::tempdir().unwrap();
        for path in [
            "stages/stage_00_flat_relax/m_final.json",
            "artifacts/relax.autosave.json",
            "artifacts/relax.zarr/table/0.0",
            "artifacts/time.zarr/table/0.0",
        ] {
            let file = prior.path().join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, b"field").unwrap();
        }
        let stage = Path::new("stages/stage_00_flat_relax");
        let target = Some("relax");
        let expected = archive(prior.path(), stage, target, None).unwrap();
        let got = archive(prior.path(), stage, target, Some(new.path())).unwrap();
        assert_eq!(expected, got);
        assert!(new.path().join(stage).join("m_final.json").is_file());
        assert!(!new.path().join("artifacts/time.zarr").exists());
        fs::write(new.path().join("artifacts/relax.zarr/table/0.0"), b"other").unwrap();
        assert_ne!(expected, archive(new.path(), stage, target, None).unwrap());
        assert!(archive(prior.path(), stage, Some("../relax"), None).is_err());
        assert!(archive(prior.path(), Path::new("../stages"), target, None).is_err());
    }
}
