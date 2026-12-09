use std::path::{Path, PathBuf};
use std::process::Command;

fn emit_unix_runtime_rpath(lib_dir: &str) {
    #[cfg(target_os = "linux")]
    println!("cargo:rustc-link-arg=-Wl,-rpath,{lib_dir}");
    #[cfg(target_os = "macos")]
    println!("cargo:rustc-link-arg=-Wl,-rpath,{lib_dir}");
}

fn find_cmake() -> String {
    if let Ok(explicit) = std::env::var("FULLMAG_CMAKE") {
        if !explicit.trim().is_empty() {
            return explicit;
        }
    }
    if Command::new("cmake").arg("--version").output().is_ok() {
        return "cmake".to_string();
    }
    if let Ok(home) = std::env::var("HOME") {
        let local = Path::new(&home).join(".local/bin/cmake");
        if local.exists() {
            return local.to_string_lossy().into_owned();
        }
    }
    "cmake".to_string()
}

fn find_nvcc() -> Option<(String, Option<String>)> {
    if let Ok(cudacxx) = std::env::var("CUDACXX") {
        if !cudacxx.trim().is_empty() && Path::new(cudacxx.trim()).exists() {
            let root = Path::new(cudacxx.trim())
                .parent()
                .and_then(Path::parent)
                .map(|p| p.to_string_lossy().into_owned());
            return Some((cudacxx.trim().to_string(), root));
        }
    }
    for root in ["/usr/local/cuda", "/usr/local/cuda-12.6", "/usr/local/cuda-12"] {
        let nvcc = Path::new(root).join("bin/nvcc");
        if nvcc.exists() {
            return Some((nvcc.to_string_lossy().into_owned(), Some(root.to_string())));
        }
    }
    if Command::new("nvcc").arg("--version").output().is_ok() {
        return Some(("nvcc".to_string(), None));
    }
    None
}

#[path = "../../scripts/rust/cargo_target_guard.rs"]
mod cargo_target_guard;

fn main() {
    let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("fullmag-postprocess-sys must live below the workspace crates directory");
    cargo_target_guard::enforce_external_target_dir(repo_root);
    println!("cargo::rustc-check-cfg=cfg(fullmag_postprocess_linked)");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../native/include/fullmag_postprocess.h");
    println!("cargo:rerun-if-changed=../../backends/postprocess/CMakeLists.txt");
    println!("cargo:rerun-if-changed=../../backends/postprocess/cpu");
    println!("cargo:rerun-if-changed=../../backends/postprocess/gpu/cuda");
    println!("cargo:rerun-if-env-changed=FULLMAG_POSTPROCESS_LIB_DIR");
    println!("cargo:rerun-if-env-changed=FULLMAG_POSTPROCESS_NATIVE_BUILD_ROOT");
    println!("cargo:rerun-if-env-changed=FULLMAG_POSTPROCESS_CUDA_ARCHITECTURES");
    println!("cargo:rerun-if-env-changed=FULLMAG_CUDSS_ROOT");
    println!("cargo:rerun-if-env-changed=MKLROOT");
    println!("cargo:rerun-if-env-changed=CUDACXX");
    println!("cargo:rerun-if-env-changed=FULLMAG_CMAKE");

    if let Ok(lib_dir) = std::env::var("FULLMAG_POSTPROCESS_LIB_DIR") {
        let trimmed = lib_dir.trim();
        if !trimmed.is_empty() {
            println!("cargo:rustc-link-search=native={trimmed}");
            println!("cargo:rustc-link-lib=dylib=fullmag_postprocess");
            emit_unix_runtime_rpath(trimmed);
            println!("cargo:rustc-cfg=fullmag_postprocess_linked");
            println!("cargo:metadata=lib_dir={trimmed}");
            return;
        }
    }

    let build_native_cuda = std::env::var_os("CARGO_FEATURE_BUILD_NATIVE").is_some();
    let build_native_cpu = std::env::var_os("CARGO_FEATURE_BUILD_NATIVE_CPU").is_some();
    if !build_native_cuda && !build_native_cpu {
        return;
    }

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let source_dir = manifest_dir.join("../../backends/postprocess");
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let build_dir = std::env::var("FULLMAG_POSTPROCESS_NATIVE_BUILD_ROOT")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| out_dir.join("postprocess-cmake-build"));

    std::fs::create_dir_all(&build_dir).expect("creating postprocess build dir should succeed");

    let cmake = find_cmake();
    let mut configure = Command::new(&cmake);
    let mut enable_cuda = false;
    if build_native_cuda {
        if let Some((nvcc, cuda_root)) = find_nvcc() {
            configure.env("CUDACXX", &nvcc);
            configure.arg(format!("-DCMAKE_CUDA_COMPILER={nvcc}"));
            if let Some(root) = cuda_root {
                configure.env("CUDAToolkit_ROOT", &root);
            }
            enable_cuda = true;
        } else {
            println!("cargo:warning=build-native enabled for fullmag-postprocess-sys, but nvcc was not found; building CPU OpenMP backend");
        }
    }

    let cmake_config = if std::env::var("DEBUG").as_deref() == Ok("true") {
        "RelWithDebInfo"
    } else {
        "Release"
    };

    configure
        .arg("-S")
        .arg(&source_dir)
        .arg("-B")
        .arg(&build_dir)
        .arg(format!("-DCMAKE_BUILD_TYPE={cmake_config}"))
        .arg(format!(
            "-DFULLMAG_ENABLE_CUDA={}",
            if enable_cuda { "ON" } else { "OFF" }
        ))
        .arg("-DFULLMAG_POSTPROCESS_BUILD_TESTS=OFF");

    if let Ok(archs) = std::env::var("FULLMAG_POSTPROCESS_CUDA_ARCHITECTURES") {
        if !archs.trim().is_empty() {
            configure.arg(format!("-DCMAKE_CUDA_ARCHITECTURES={}", archs.trim()));
        }
    } else if enable_cuda {
        configure.arg("-DCMAKE_CUDA_ARCHITECTURES=native");
    }
    if let Ok(cudss_root) = std::env::var("FULLMAG_CUDSS_ROOT") {
        if !cudss_root.trim().is_empty() {
            configure.arg(format!("-DFULLMAG_CUDSS_ROOT={}", cudss_root.trim()));
        }
    }
    if let Ok(mkl_root) = std::env::var("MKLROOT") {
        if !mkl_root.trim().is_empty() {
            configure.arg(format!("-DMKLROOT={}", mkl_root.trim()));
        }
    }

    let cfg_status = configure
        .status()
        .expect("cmake failed to execute; install cmake or set FULLMAG_CMAKE / FULLMAG_POSTPROCESS_LIB_DIR");
    if !cfg_status.success() {
        panic!("cmake configure for fullmag_postprocess failed");
    }

    let build_status = Command::new(&cmake)
        .arg("--build")
        .arg(&build_dir)
        .arg("--config")
        .arg(cmake_config)
        .arg("--target")
        .arg("fullmag_postprocess")
        .arg("--parallel")
        .status()
        .expect("cmake build for fullmag_postprocess failed to execute");
    if !build_status.success() {
        panic!("cmake build for fullmag_postprocess failed");
    }

    let lib_dir = if build_dir.join(cmake_config).exists() {
        build_dir.join(cmake_config)
    } else {
        build_dir.clone()
    };
    let lib_dir_str = lib_dir.to_string_lossy().into_owned();
    println!("cargo:rustc-link-search=native={lib_dir_str}");
    println!("cargo:rustc-link-lib=dylib=fullmag_postprocess");
    emit_unix_runtime_rpath(&lib_dir_str);
    println!("cargo:rustc-cfg=fullmag_postprocess_linked");
    println!("cargo:metadata=lib_dir={lib_dir_str}");
}
