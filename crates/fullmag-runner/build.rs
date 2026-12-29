use std::path::{Component, Path};
use std::process::Command;

fn hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn watch(path: &Path) {
    println!("cargo:rerun-if-changed={}", path.display());
}

fn main() {
    for name in [
        "FULLMAG_DIRECT_COMPOSE",
        "FULLMAG_SOURCE_GIT_COMMIT",
        "FULLMAG_SOURCE_WORKTREE_STATE",
        "FULLMAG_LLG_RK45_CONFIGURATION_SHA256",
        "FULLMAG_SOURCE_SNAPSHOT_SHA256",
        "PATH",
    ] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("runner must be inside workspace");
    let registry = root.join("benchmarks/fem-llg/qualification-registry-v1.json");
    watch(&registry);
    // Always override these values, including when a previous build had a binding.
    let mut binding = None;
    let managed_clean = std::env::var("FULLMAG_DIRECT_COMPOSE").as_deref() == Ok("1")
        && std::env::var("FULLMAG_SOURCE_WORKTREE_STATE").as_deref() == Ok("clean")
        && std::env::var("FULLMAG_SOURCE_GIT_COMMIT").is_ok_and(|v| hex(&v, 40))
        && std::env::var("FULLMAG_SOURCE_SNAPSHOT_SHA256").is_ok_and(|v| hex(&v, 64));
    let promoted = std::fs::read_to_string(&registry).is_ok_and(|text| {
        text.split(r#""validation_state""#).skip(1).any(|tail| {
            tail.trim_start()
                .strip_prefix(':')
                .is_some_and(|v| v.trim_start().starts_with(r#""algebra_validated""#))
        })
    });
    println!(
        "cargo:rustc-env=FULLMAG_RK45_MEASURED_CONFIGURATION={}",
        std::env::var("FULLMAG_LLG_RK45_CONFIGURATION_SHA256")
            .ok()
            .filter(|v| hex(v, 64))
            .unwrap_or_default()
    );
    if managed_clean && promoted {
        let manifest = root.join("scripts/llg_rk45_runtime_source_inputs.v1.txt");
        let helper = root.join("scripts/resolve_llg_rk45_build_binding.py");
        watch(&manifest);
        watch(&helper);
        watch(&root.join("benchmarks/fem-llg"));
        for path in [
            "scripts/validate_llg_qualification_registry.py",
            "scripts/compare_fem_llg_time_domain_qualification.py",
            "scripts/validate_fem_llg_time_domain_qualification.py",
        ] {
            watch(&root.join(path));
        }
        // Directory watches also detect newly added source inputs.
        let valid_manifest = std::fs::read_to_string(&manifest).ok().is_some_and(|text| {
            // Optional inputs may be absent. Snapshot changes still invalidate
            // the binding when a previously absent configuration is created.
            let entries: Vec<_> = text
                .lines()
                .map(|s| s.strip_prefix('?').unwrap_or(s))
                .collect();
            if entries.is_empty()
                || entries.iter().any(|entry| {
                    entry.is_empty()
                        || !Path::new(entry)
                            .components()
                            .all(|part| matches!(part, Component::Normal(_)))
                })
            {
                return false;
            }
            for entry in entries {
                let input = root.join(entry);
                if input.exists() {
                    watch(&input);
                }
            }
            true
        });
        if valid_manifest {
            let result = Command::new("python3")
                .arg("-B")
                .arg(&helper)
                .arg("--repo-root")
                .arg(root)
                .env_remove("PYTHONPATH")
                .env_remove("PYTHONHOME")
                .output();
            if let Ok(output) = result {
                if output.status.success() {
                    let stdout = String::from_utf8_lossy(&output.stdout);
                    let parts: Vec<_> = stdout.split_whitespace().collect();
                    if parts.len() == 2 && hex(parts[0], 64) && hex(parts[1], 64) {
                        binding = Some((parts[0].to_owned(), parts[1].to_owned()));
                    }
                }
            }
        }
        if binding.is_none() {
            println!(
                "cargo:warning=RK45 build binding unavailable; qualification remains unvalidated"
            );
        }
    }
    let (inputs, artifact) = binding.unwrap_or_default();
    println!("cargo:rustc-env=FULLMAG_RK45_BUILD_INPUTS_SHA256={inputs}");
    println!("cargo:rustc-env=FULLMAG_RK45_BUILD_ARTIFACT_SHA256={artifact}");
}
