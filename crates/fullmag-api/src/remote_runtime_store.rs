//! Bind remote API admission to the local store owned by `fullmag serve`.
//! The project data root can be on shared storage and must never own this journal.

use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use fullmag_runtime_control::accepted_store::writable_product_state_path;
use fullmag_session::runtime_service::RuntimeServiceConfig;

use crate::data_root::DataRootPolicy;

pub(crate) fn resolve(
    repo: &Path,
    state: &Path,
    policy: &DataRootPolicy,
    service_config: Option<&Path>,
) -> Result<Option<PathBuf>> {
    let managed = crate::run_intent_persistence::configured_submit_store_root(repo, state);
    if !policy.server_mode().is_remote() {
        return Ok(managed);
    }
    let Some(path) = service_config else {
        return Ok(managed);
    };
    // External managed services keep their existing resolver. Recognize only
    // the exact private layout created by the CLI supervisor.
    let directory = state.join("serve-runtime");
    if path != directory.join("runtime-service-config.json") {
        return Ok(managed);
    }
    let store = supervisor_store(&directory, path, managed.as_deref())?;
    ensure!(
        !policy.allowed_roots().iter().any(|entry| {
            directory.starts_with(&entry.path) || entry.path.starts_with(&directory)
        }),
        "runtime service state must be separate from browsable data roots"
    );
    Ok(Some(store))
}

fn supervisor_store(directory: &Path, path: &Path, managed: Option<&Path>) -> Result<PathBuf> {
    let root = directory.join("session-store");
    ensure!(
        root.is_dir()
            && writable_product_state_path(&root).as_deref() == Some(root.as_path())
            && crate::data_root::is_supported_local_posix_fs(&root),
        "invalid node-local runtime service store"
    );
    let config =
        RuntimeServiceConfig::read(path).context("read supervised runtime configuration")?;
    ensure!(
        config.store_root == root && managed.is_none_or(|other| other == root),
        "runtime service store does not match the API store"
    );
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_runtime_control::local_resources::{application_service_config, LocalCpuCapacity};
    use std::fs;

    #[test]
    fn use_only_the_configured_node_local_store() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap().join("serve-runtime");
        let store = dir.join("session-store");
        let file = dir.join("runtime-service-config.json");
        fs::create_dir_all(&store).unwrap();
        let mut config = application_service_config(
            &store,
            LocalCpuCapacity {
                cpu_millis: 4000,
                memory_available_bytes: 8 << 30,
                storage_available_bytes: 16 << 30,
            },
        )
        .unwrap();
        fs::write(&file, serde_json::to_vec(&config).unwrap()).unwrap();
        assert_eq!(supervisor_store(&dir, &file, None).unwrap(), store);
        let other = dir.join("other");
        assert!(supervisor_store(&dir, &file, Some(&other)).is_err());
        config.store_root = other;
        fs::write(&file, serde_json::to_vec(&config).unwrap()).unwrap();
        assert!(supervisor_store(&dir, &file, None).is_err());
        fs::write(&file, b"{}").unwrap();
        assert!(supervisor_store(&dir, &file, None).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn reject_a_link_in_the_supervised_store_path() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let store = dir.join("session-store");
        std::os::unix::fs::symlink(&dir, &store).unwrap();
        let error = supervisor_store(&dir, &dir.join("not-read.json"), None).unwrap_err();
        assert!(error.to_string().contains("node-local"));
    }
}
