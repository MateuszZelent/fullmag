use std::path::{Component, Path, PathBuf};

fn env_truthy(name: &str) -> bool {
    std::env::var(name)
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

fn canonical_with_tail(path: &Path) -> PathBuf {
    let lexical = normalize_lexical(path);
    if let Ok(canon) = std::fs::canonicalize(&lexical) {
        return canon;
    }
    let mut tail = Vec::new();
    let mut cursor = lexical.as_path();
    while let Some(parent) = cursor.parent() {
        if let Some(name) = cursor.file_name() {
            tail.push(name.to_os_string());
        }
        if let Ok(mut canon) = std::fs::canonicalize(parent) {
            for part in tail.into_iter().rev() {
                canon.push(part);
            }
            return canon;
        }
        cursor = parent;
    }
    lexical
}

fn is_under(path: &Path, parent: &Path) -> bool {
    let norm_path = canonical_with_tail(path);
    let norm_parent = canonical_with_tail(parent);
    if cfg!(windows) {
        let p = norm_path.to_string_lossy().to_ascii_lowercase();
        let base = norm_parent.to_string_lossy().to_ascii_lowercase();
        let p_trimmed = p.trim_start_matches(r"\\?\");
        let base_trimmed = base.trim_start_matches(r"\\?\");
        p_trimmed == base_trimmed
            || p_trimmed
                .strip_prefix(base_trimmed)
                .is_some_and(|rest| rest.starts_with('\\') || rest.starts_with('/'))
    } else {
        norm_path.starts_with(&norm_parent)
    }
}

/// Fail-closed guard preventing unguarded Cargo builds into `<repo_root>/target`.
///
/// Each unguarded in-tree `target/debug` grows to 20-35 GB per worktree and rapidly
/// exhausts WSL/host disks across parallel agent sessions. Sanctioned Docker builds
/// (`/workspace/.fullmag-build/...`, `/opt/fullmag/shared-cargo/...`), managed storage
/// runner builds (`storage/builds/<worktree_id>/...`), CI (`CI=true`), and explicit
/// opt-in (`FULLMAG_ALLOW_IN_TREE_TARGET=1`) pass cleanly.
pub fn enforce_external_target_dir(repo_root: &Path) {
    println!("cargo:rerun-if-env-changed=CI");
    println!("cargo:rerun-if-env-changed=GITHUB_ACTIONS");
    println!("cargo:rerun-if-env-changed=FULLMAG_ALLOW_IN_TREE_TARGET");
    println!("cargo:rerun-if-env-changed=FULLMAG_ALLOW_HOST_CARGO");
    println!("cargo:rerun-if-env-changed=CARGO_TARGET_DIR");
    println!("cargo:rerun-if-changed=../../scripts/rust/cargo_target_guard.rs");

    let Ok(out_dir_raw) = std::env::var("OUT_DIR") else {
        return;
    };
    if out_dir_raw.trim().is_empty() {
        return;
    }
    if env_truthy("CI")
        || env_truthy("GITHUB_ACTIONS")
        || env_truthy("FULLMAG_ALLOW_IN_TREE_TARGET")
        || env_truthy("FULLMAG_ALLOW_HOST_CARGO")
    {
        return;
    }

    let in_tree_target = repo_root.join("target");
    let out_dir = PathBuf::from(&out_dir_raw);
    if is_under(&out_dir, &in_tree_target) {
        panic!(
            "Refusing to build Rust artifacts into in-tree target directory ({}).\n\
             Each unguarded <worktree>/target grows to 20-35 GB and fills the WSL/host disk.\n\
             Use one of the sanctioned build paths instead:\n\
               1. Docker shared build cache (recommended on Linux/WSL):\n\
                  just docker-dev \"$PWD\"   (or run cargo inside the worktree backend container with CARGO_TARGET_DIR outside /workspace/target)\n\
               2. Managed external build storage:\n\
                  python3 scripts/fullmag_storage.py run -- cargo ...\n\
               3. Explicit external target dir (never inside the worktree):\n\
                  CARGO_TARGET_DIR=/path/outside/worktree cargo ...\n\
               4. Explicit opt-in override (only if you intentionally want in-tree target/):\n\
                  FULLMAG_ALLOW_IN_TREE_TARGET=1 cargo ...",
            in_tree_target.display()
        );
    }
}
