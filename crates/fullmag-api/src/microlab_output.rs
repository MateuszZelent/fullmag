//! Bind live MicroLab runs before constructing the durable run specification.
//! A script may supply a format or file name, or omit storage altogether.
//! Controlled sessions publish only into their own downloadable task tree.

use std::{env, fs, path::PathBuf};

use anyhow::{ensure, Context, Result};
use fullmag_ir::{OutputDataFormatIR, OutputStorageIR, ProblemIR};
use serde_json::Value;

pub(crate) fn configured() -> Result<Option<OutputRoot>> {
    if fullmag_session::slurm_allocation::requested_device()?.is_none()
        || env::var_os("MICROLAB_FULLMAG_MODE").is_none()
    {
        return Ok(None);
    }
    let mode = env::var("MICROLAB_FULLMAG_MODE")?;
    let data =
        PathBuf::from(env::var_os("FULLMAG_DATA_ROOT").context("missing project data root")?);
    let output = PathBuf::from(
        env::var_os("MICROLAB_FULLMAG_OUTPUT").context("missing project output root")?,
    );
    OutputRoot::new(&mode, data, output).map(Some)
}

pub(crate) struct OutputRoot {
    allowed: PathBuf,
    pub(crate) output: PathBuf,
}

impl OutputRoot {
    pub(super) fn new(mode: &str, data: PathBuf, output: PathBuf) -> Result<Self> {
        ensure!(
            matches!(mode, "remote" | "remote-controlled")
                && data.is_absolute()
                && data.is_dir()
                && fs::canonicalize(&data)? == data
                && output != data
                && output.starts_with(&data)
                && output.is_dir()
                && fs::canonicalize(&output)? == output,
            "invalid MicroLab project output root"
        );
        let allowed = if mode == "remote-controlled" {
            output.clone()
        } else {
            data
        };
        Ok(Self { allowed, output })
    }

    fn destination(&self, name: Option<&str>, fallback: &str) -> Result<String> {
        let path = self.output.join(name.unwrap_or(fallback));
        ensure!(
            path.starts_with(&self.allowed)
                && path != self.allowed
                && !path
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir)),
            "choose a result directory under {}",
            self.allowed.display()
        );
        fullmag_runner::project_storage::ensure_no_reparse_ancestors(&path)
            .map_err(anyhow::Error::msg)?;
        Ok(path
            .to_str()
            .context("output path is not UTF-8")?
            .to_owned())
    }

    pub(crate) fn settings(&self, problem: &ProblemIR) -> Result<OutputStorageIR> {
        let metadata = &problem.problem_meta.runtime_metadata;
        let mut settings: OutputStorageIR = metadata
            .get("output_storage")
            .filter(|value| !value.is_null())
            .cloned()
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_default();
        settings
            .validate()
            .map_err(|e| anyhow::anyhow!(e.join("; ")))?;
        let name = match settings.data_format {
            OutputDataFormatIR::Zarr => "results.zarr",
            OutputDataFormatIR::Hdf5 => "results.h5",
        };
        settings.output_dir = Some(self.destination(settings.output_dir.as_deref(), name)?);
        settings.temp_dir = Some(self.destination(settings.temp_dir.as_deref(), ".fullmag-tmp")?);
        Ok(settings)
    }

    pub(crate) fn bind(&self, problem: &mut ProblemIR) -> Result<()> {
        let settings = self.settings(problem)?;
        let metadata = &mut problem.problem_meta.runtime_metadata;
        for (key, value) in [
            ("output_storage", serde_json::to_value(settings)?),
            (
                "output_storage_source_dir",
                serde_json::to_value(&self.output)?,
            ),
        ] {
            if let Some(runtime) = metadata
                .get_mut("model_builder")
                .and_then(|v| v.pointer_mut("/problem/runtime"))
                .and_then(Value::as_object_mut)
            {
                runtime.insert(key.to_owned(), value.clone());
            }
            metadata.insert(key.to_owned(), value);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn omitted_storage_goes_to_the_downloadable_attempt_even_after_script_apply() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().canonicalize().unwrap();
        let output = data.join("tasks/worker/123");
        fs::create_dir_all(&output).unwrap();
        let root = OutputRoot::new("remote-controlled", data, output.clone()).unwrap();
        let mut problem = ProblemIR::bootstrap_example();
        problem
            .problem_meta
            .runtime_metadata
            .insert("model_builder".into(), json!({"problem":{"runtime":{}}}));
        root.bind(&mut problem).unwrap();
        let meta = &problem.problem_meta.runtime_metadata;
        assert_eq!(
            meta["output_storage"]["output_dir"],
            json!(output.join("results.zarr"))
        );
        assert_eq!(
            meta["output_storage"]["temp_dir"],
            json!(output.join(".fullmag-tmp"))
        );
        assert_eq!(
            meta["model_builder"]["problem"]["runtime"]["output_storage"],
            meta["output_storage"]
        );
        assert_eq!(meta["output_storage_source_dir"], json!(output));
    }

    #[test]
    fn web_project_paths_and_controlled_task_paths_are_separate() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().canonicalize().unwrap();
        let output = data.join("results");
        fs::create_dir(&output).unwrap();
        let web = OutputRoot::new("remote", data.clone(), output.clone()).unwrap();
        let worker = OutputRoot::new("remote-controlled", data.clone(), output.clone()).unwrap();
        let mut problem = ProblemIR::bootstrap_example();
        let path = data.join("custom/results.zarr");
        problem.problem_meta.runtime_metadata.insert(
            "output_storage".into(),
            json!({"output_dir":path,"cleanup":"never"}),
        );
        assert!(worker.bind(&mut problem).is_err());
        web.bind(&mut problem).unwrap();
        assert_eq!(
            problem.problem_meta.runtime_metadata["output_storage"]["output_dir"],
            json!(path)
        );
        assert_eq!(
            problem.problem_meta.runtime_metadata["output_storage"]["cleanup"],
            "never"
        );
        assert!(worker.destination(Some("../foreign"), "").is_err());
        assert_eq!(
            worker.destination(Some("run/custom.zarr"), "").unwrap(),
            output.join("run/custom.zarr").to_str().unwrap()
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&data, output.join("link")).unwrap();
            assert!(worker.destination(Some("link/foreign"), "").is_err());
        }
    }
}
