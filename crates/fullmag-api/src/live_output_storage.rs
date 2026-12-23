//! Default results folder of a live accepted run.
//!
//! A run without an authored `output_dir` keeps its results in the user's
//! default output folder, never in the session store: the store is working
//! state, results are not. The folder is resolved once, before the run is
//! accepted, and travels in the accepted input. The worker and every recovery
//! therefore use the same path even if the defaults change later. Batch
//! submission follows the same rule in `run_intent_persistence`.

use std::path::Path;

use fullmag_ir::{AutosaveFormatIR, OutputDataFormatIR, OutputStorageIR, ProblemIR};
use serde_json::Value;

use crate::data_root::DataRootPolicy;
use crate::error::ApiError;
use crate::router_v2::handlers::platform::output_storage::{
    default_settings_for_policy, load_defaults_with_policy,
};
use crate::schemas::output_storage::OutputStorageDefaultsRequest;

const FALLBACK_NAME: &str = "simulation";
const MAX_NAME_CHARS: usize = 80;

/// Saved defaults, or the built-in ones when the user database cannot be read.
/// An unreadable database must not stop a simulation.
pub(crate) fn defaults(policy: &DataRootPolicy) -> Result<OutputStorageDefaultsRequest, ApiError> {
    load_defaults_with_policy(policy).or_else(|error| {
        tracing::warn!(
            %error,
            "saved output defaults are unavailable; using the built-in results folder"
        );
        default_settings_for_policy(policy)
    })
}

/// Give every problem an absolute results folder. An authored absolute folder,
/// and a relative one with a known source folder, stay unchanged.
pub(crate) fn bind_default<'a>(
    problems: impl IntoIterator<Item = &'a mut ProblemIR>,
    defaults: &OutputStorageDefaultsRequest,
    source_script_path: Option<&Path>,
    scene_name: &str,
) -> Result<(), ApiError> {
    let name = source_script_path
        .and_then(Path::file_stem)
        .and_then(|stem| stem.to_str())
        .unwrap_or(scene_name);
    let name = folder_name(name);
    for problem in problems {
        let metadata = &problem.problem_meta.runtime_metadata;
        let authored = match metadata.get("output_storage") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                serde_json::from_value::<OutputStorageIR>(value.clone()).map_err(|error| {
                    ApiError::bad_request(format!("invalid output_storage policy: {error}"))
                })?,
            ),
        };
        let has_source_dir = metadata
            .get("output_storage_source_dir")
            .and_then(Value::as_str)
            .is_some_and(|path| !path.is_empty());
        let stage_format = problem
            .study
            .sampling()
            .stage_autosave
            .as_ref()
            .map(|policy| policy.format);
        let mut storage = match authored {
            Some(storage) => storage,
            None => OutputStorageIR {
                // The worker refuses a folder format that differs from the
                // authored stage format, so an explicit stage choice wins.
                data_format: match stage_format {
                    Some(AutosaveFormatIR::Zarr) => OutputDataFormatIR::Zarr,
                    Some(AutosaveFormatIR::Hdf5) => OutputDataFormatIR::Hdf5,
                    // No results folder has a text format; keep the old route.
                    Some(AutosaveFormatIR::Txt) => continue,
                    None => defaults.data_format.into(),
                },
                cleanup: defaults.cleanup.into(),
                existing_output: defaults.existing_output.into(),
                ..OutputStorageIR::default()
            },
        };
        let parent = Path::new(&defaults.output_parent);
        let output_dir = match storage.output_dir.as_deref() {
            Some(path) if has_source_dir || Path::new(path).is_absolute() => continue,
            Some(relative) => parent.join(relative),
            None => {
                let extension = match storage.data_format {
                    OutputDataFormatIR::Zarr => "zarr",
                    OutputDataFormatIR::Hdf5 => "results",
                };
                parent.join(format!("{name}.{extension}"))
            }
        };
        storage.output_dir = Some(output_dir.to_string_lossy().into_owned());
        if storage.temp_dir.is_none() {
            storage.temp_dir = defaults.temp_parent.clone();
        }
        storage
            .validate()
            .map_err(|errors| ApiError::bad_request(errors.join("; ")))?;
        let storage = serde_json::to_value(&storage).map_err(|error| {
            ApiError::internal(format!("encode the default output policy: {error}"))
        })?;
        let metadata = &mut problem.problem_meta.runtime_metadata;
        if let Some(runtime) = metadata
            .get_mut("model_builder")
            .and_then(|builder| builder.pointer_mut("/problem/runtime"))
            .and_then(Value::as_object_mut)
        {
            runtime.insert("output_storage".into(), storage.clone());
        }
        metadata.insert("output_storage".into(), storage);
    }
    Ok(())
}

/// One portable path component from a script stem or a scene name.
fn folder_name(name: &str) -> String {
    let safe: String = name
        .trim()
        .chars()
        .take(MAX_NAME_CHARS)
        .map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_') { c } else { '-' })
        .collect();
    let safe = safe.trim_matches('-');
    if safe.is_empty() {
        FALLBACK_NAME.into()
    } else {
        safe.into()
    }
}

#[cfg(test)]
mod live_output_storage_tests {
    use super::*;

    fn defaults() -> OutputStorageDefaultsRequest {
        // Absolute on every host, so the check also holds on Windows.
        let parent = std::env::temp_dir().join("fullmag-default-results");
        serde_json::from_value(serde_json::json!({
            "output_parent": parent, "temp_parent": null,
        }))
        .unwrap()
    }

    fn bound_dir(problem: &ProblemIR) -> std::path::PathBuf {
        problem.problem_meta.runtime_metadata["output_storage"]["output_dir"]
            .as_str()
            .unwrap()
            .into()
    }

    #[test]
    fn a_run_without_a_folder_uses_the_user_default() {
        let defaults = defaults();
        let parent = Path::new(&defaults.output_parent);
        let mut problem = ProblemIR::bootstrap_example();
        problem.problem_meta.runtime_metadata.remove("output_storage");
        bind_default([&mut problem], &defaults, None, "Vortex core / test").unwrap();
        assert_eq!(bound_dir(&problem), parent.join("Vortex-core---test.zarr"));

        let mut problem = ProblemIR::bootstrap_example();
        problem.problem_meta.runtime_metadata.insert(
            "output_storage".into(),
            serde_json::to_value(OutputStorageIR::default()).unwrap(),
        );
        let script = Path::new("relax_disk.py");
        bind_default([&mut problem], &defaults, Some(script), "ignored").unwrap();
        assert_eq!(bound_dir(&problem), parent.join("relax_disk.zarr"));
        assert!(problem.validate().is_ok());
    }

    #[test]
    fn an_authored_folder_is_kept() {
        let defaults = defaults();
        let authored = std::env::temp_dir().join("chosen.zarr");
        let mut absolute = ProblemIR::bootstrap_example();
        absolute.problem_meta.runtime_metadata.insert(
            "output_storage".into(),
            serde_json::to_value(OutputStorageIR {
                output_dir: Some(authored.to_string_lossy().into_owned()),
                ..OutputStorageIR::default()
            })
            .unwrap(),
        );
        let mut relative = ProblemIR::bootstrap_example();
        relative.problem_meta.runtime_metadata.insert(
            "output_storage".into(),
            serde_json::to_value(OutputStorageIR {
                output_dir: Some("results.zarr".into()),
                ..OutputStorageIR::default()
            })
            .unwrap(),
        );
        let mut with_source = relative.clone();
        with_source.problem_meta.runtime_metadata.insert(
            "output_storage_source_dir".into(),
            serde_json::json!(std::env::temp_dir()),
        );
        bind_default(
            [&mut absolute, &mut relative, &mut with_source],
            &defaults,
            None,
            "x",
        )
        .unwrap();
        assert_eq!(bound_dir(&absolute), authored);
        assert_eq!(bound_dir(&with_source), Path::new("results.zarr"));
        // Without a source folder this used to land in the session store.
        assert_eq!(
            bound_dir(&relative),
            Path::new(&defaults.output_parent).join("results.zarr")
        );
    }

    #[test]
    fn names_never_leave_the_results_folder() {
        assert_eq!(folder_name("../../etc"), "etc");
        assert_eq!(folder_name("  "), FALLBACK_NAME);
        assert_eq!(folder_name("dysk żelaza"), "dysk-żelaza");
    }
}
