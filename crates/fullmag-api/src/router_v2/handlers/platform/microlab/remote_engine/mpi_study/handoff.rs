//! Freeze only the verified predecessor, independently of any authored paths.
use super::*;

const FILES: [(&str, u64); 3] = [
    ("mpi.json", 2 * 1024 * 1024),
    ("model.bin", 40 * 1_048_576),
    ("m_final.json", 128 * 1024 * 1024),
];

fn manifest(files: &[PoolOutputFile]) -> Result<BTreeMap<String, (u64, String)>, String> {
    let mut result = BTreeMap::new();
    for (name, limit) in FILES {
        let path = format!("results.zarr/artifacts/{name}");
        let mut matches = files.iter().filter(|f| f.path == path);
        let file = matches
            .next()
            .ok_or("Missing verified MPI handoff artifact.")?;
        let hash = file.sha256.as_ref().ok_or("Missing MPI handoff digest.")?;
        if matches.next().is_some()
            || !(1..=limit).contains(&file.size)
            || hash.len() != 64
            || !hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("Invalid MPI handoff manifest.".into());
        }
        result.insert(name.to_string(), (file.size, hash.clone()));
    }
    Ok(result)
}

#[cfg(unix)]
fn snapshot(
    previous: &Path,
    root: &Path,
    files: &BTreeMap<String, (u64, String)>,
) -> Result<(), String> {
    no_symlink_ancestors(previous)?;
    let dir = root.join("handoff");
    private_dir(&dir)?;
    for (name, (size, digest)) in files {
        let path = format!("results.zarr/artifacts/{name}");
        let bytes = shared::read_beneath(previous, &path, *size)?;
        if bytes.len() as u64 != *size || sha256_hex(&bytes) != *digest {
            return Err(format!(
                "Previous MPI stage changed after verification: {name}."
            ));
        }
        pin_files(&dir, &[(name.clone(), Arc::new(bytes))])?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn snapshot(_: &Path, _: &Path, _: &BTreeMap<String, (u64, String)>) -> Result<(), String> {
    Err("CPU MPI requires a Linux Fullmag backend.".into())
}

pub(super) async fn freeze(
    entry: &HybridRunEntry,
    stage: &ResolvedHybridStage,
    root: &Path,
    resume: bool,
) -> Result<Value, String> {
    let Some(index) = stage.stage_index.checked_sub(1) else {
        return Ok(Value::Null);
    };
    let previous = entry
        .resolved_stages
        .get(index)
        .ok_or("Missing previous MPI stage.")?;
    let scene = previous
        .mpi_scene
        .as_ref()
        .ok_or("Missing previous MPI scene.")?;
    let directory = execution::stage_directory(entry, previous);
    let files = {
        let guard = entry
            .inner
            .lock()
            .map_err(|_| "Engine state unavailable.")?;
        let result = guard
            .stages
            .get(index)
            .ok_or("Missing previous MPI result.")?;
        if !entry.canonical_study
            || result.status != HybridStageStatus::Completed
            || result.stage_index != index
            || result.stage_id != previous.stage_id
            || result.checkpoint_path.as_deref().map(Path::new)
                != Some(directory.join("checkpoint.json").as_path())
        {
            return Err("The previous MPI stage has no verified checkpoint.".into());
        }
        manifest(&result.output_files)?
    };
    let hashes: BTreeMap<_, _> = files
        .iter()
        .map(|(k, (_, v))| (k.clone(), v.clone()))
        .collect();
    if !resume {
        let root = root.to_owned();
        tokio::task::spawn_blocking(move || snapshot(&directory, &root, &files))
            .await
            .map_err(|_| "MPI handoff interrupted.")??;
    }
    // A resumed bridge checks the private snapshot against the same manifest.
    // It must never pick up new public files while a request is unresolved.
    Ok(json!({"stage_id":previous.stage_id, "stage_index":index,
        "scene_sha256":sha256_hex(scene.value.to_string().as_bytes()), "files":hashes}))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[test]
    fn only_complete_unchanged_artifacts_are_pinned() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let private = root.join("next");
        private_dir(&private).unwrap();
        let mut files = Vec::new();
        fs::create_dir_all(root.join("results.zarr/artifacts")).unwrap();
        for (name, _) in FILES {
            let path = format!("results.zarr/artifacts/{name}");
            fs::write(root.join(&path), name).unwrap();
            files.push(PoolOutputFile {
                path,
                size: name.len() as u64,
                sha256: Some(sha256_hex(name.as_bytes())),
            });
        }
        assert!(manifest(&files[..2]).is_err());
        let pinned = manifest(&files).unwrap();
        files.push(files[0].clone());
        assert!(manifest(&files).is_err());
        snapshot(root, &private, &pinned).unwrap();
        let source = root.join("results.zarr/artifacts/model.bin");
        fs::write(&source, b"wrong.bin").unwrap();
        assert!(snapshot(root, &private, &pinned).is_err());
        assert_eq!(
            fs::read(private.join("handoff/model.bin")).unwrap(),
            b"model.bin"
        );
        fs::remove_file(&source).unwrap();
        std::os::unix::fs::symlink(private.join("handoff/model.bin"), &source).unwrap();
        assert!(snapshot(root, &private, &pinned).is_err());
    }
}
