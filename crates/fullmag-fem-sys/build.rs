fn env_flag(name: &str) -> bool {
    std::env::var(name)
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "on" | "true" | "yes"
            )
        })
        .unwrap_or(false)
}

fn explicit_env_flag(name: &str) -> Option<bool> {
    match std::env::var(name) {
        Ok(value) => Some(match value.trim().to_ascii_lowercase().as_str() {
            "1" | "on" | "true" | "yes" => true,
            "0" | "off" | "false" | "no" => false,
            _ => panic!("{name} must be an explicit boolean"),
        }),
        Err(std::env::VarError::NotPresent) => None,
        Err(error) => panic!("{name} is invalid: {error}"),
    }
}

fn native_cmake_build_type(cargo_profile: &str, direct_compose: bool) -> &'static str {
    if direct_compose || cargo_profile == "release" {
        "Release"
    } else {
        "Debug"
    }
}

fn rerun_if_changed_tree(path: impl AsRef<std::path::Path>) {
    let path = path.as_ref();
    println!("cargo:rerun-if-changed={}", path.display());
    let Ok(entries) = std::fs::read_dir(path) else {
        return;
    };
    let mut entries = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect::<Vec<_>>();
    entries.sort();
    for entry in entries {
        if entry.is_dir() {
            rerun_if_changed_tree(&entry);
        } else {
            println!("cargo:rerun-if-changed={}", entry.display());
        }
    }
}

fn generate_gpu_execution_receipt_abi_assertions(out_dir: &std::path::Path) {
    const FIELDS: &[(&str, usize)] = &[
        ("abi_version", 0),
        ("struct_size", 4),
        ("execution_class", 8),
        ("precision", 12),
        ("integrator", 16),
        ("device_ordinal", 20),
        ("required_operator_mask", 24),
        ("resolved_device_operator_mask", 32),
        ("resolved_host_operator_mask", 40),
        ("resolved_unknown_operator_mask", 48),
        ("executed_device_operator_mask", 56),
        ("executed_host_operator_mask", 64),
        ("executed_unknown_operator_mask", 72),
        ("fallback_count", 80),
        ("accepted_step_count", 88),
        ("rejected_attempt_count", 96),
        ("failed_attempt_count", 104),
        ("hot_loop_compute_h2d_bytes", 112),
        ("hot_loop_compute_d2h_bytes", 120),
        ("hot_loop_compute_host_sync_count", 128),
    ];
    let mut generated = String::from(
        "const _: () = {\n    assert!(std::mem::size_of::<fullmag_fem_gpu_execution_receipt_v1>() == 136);\n    assert!(std::mem::align_of::<fullmag_fem_gpu_execution_receipt_v1>() == 8);\n",
    );
    for (field, offset) in FIELDS {
        generated.push_str(&format!(
            "    assert!(std::mem::offset_of!(fullmag_fem_gpu_execution_receipt_v1, {field}) == {offset});\n"
        ));
    }
    generated.push_str("};\n");
    std::fs::write(
        out_dir.join("gpu_execution_receipt_abi_assertions.rs"),
        generated,
    )
    .expect("writing GPU execution receipt ABI assertions should succeed");
}

fn generate_mechanics_abi_v1_assertions(out_dir: &std::path::Path) {
    let structs: &[(&str, usize, usize, &[(&str, usize)])] = &[
        (
            "fullmag_fem_sponge_abl_desc_v1",
            32,
            8,
            &[
                ("region_marker", 0),
                ("face_mask", 4),
                ("thickness_m", 8),
                ("max_damping_per_s", 16),
                ("exponent", 24),
            ],
        ),
        (
            "fullmag_fem_mechanics_ext_v1",
            104,
            8,
            &[
                ("abi_version", 0),
                ("struct_size", 4),
                ("use_mitc6_ans_eas", 8),
                ("use_b_bar_sri", 12),
                ("has_explicit_rho_inf", 16),
                ("reserved_pad", 20),
                ("sponge_abls", 24),
                ("sponge_abl_count", 32),
                ("drive_envelopes", 40),
                ("drive_envelope_count", 48),
                ("loads", 56),
                ("load_count", 64),
                ("mech_abs_tol", 72),
                ("sponge_abl_ramp_widths_m", 80),
                ("sponge_abl_profile_kinds", 88),
                ("sponge_abl_use_global_bbox", 96),
            ],
        ),
        (
            "fullmag_fem_elastic_region_desc_v1",
            472,
            8,
            &[
                ("cell_marker", 0),
                ("symmetry_class", 4),
                ("density_kg_per_m3", 8),
                ("c_voigt_upper_pa", 16),
                ("crystal_rotation_row_major", 184),
                ("eta_mass_per_s", 256),
                ("eta_kv_voigt_upper_pa_s", 264),
                ("b_mel_constants_pa", 432),
                ("include_lattice_rotation", 464),
                ("reserved_pad", 468),
            ],
        ),
        (
            "fullmag_fem_mech_bc_desc_v1",
            64,
            8,
            &[
                ("facet_marker", 0),
                ("bc_kind", 4),
                ("value_xyz", 8),
                ("pml_width_m", 32),
                ("pml_target_reflection", 40),
                ("pml_f0_hz", 48),
                ("waveform_drive_index", 56),
                ("reserved_pad", 60),
            ],
        ),
        (
            "fullmag_fem_acoustic_drive_desc_v1",
            136,
            8,
            &[
                ("drive_kind", 0),
                ("target_marker", 4),
                ("geometry_params", 8),
                ("waveform_params", 72),
            ],
        ),
        (
            "fullmag_fem_mechanics_desc_v1",
            128,
            8,
            &[
                ("abi_version", 0),
                ("struct_size", 4),
                ("mode", 8),
                ("displacement_order", 12),
                ("time_scheme", 16),
                ("linear_solver_policy", 20),
                ("rho_inf", 24),
                ("mech_rel_tol", 32),
                ("dt_refactor_min_ratio", 40),
                ("dt_refactor_max_ratio", 48),
                ("max_frozen_pcg_iters", 56),
                ("strong_coupling_corrector", 60),
                ("thermal_temperature_k", 64),
                ("thermal_rng_seed", 72),
                ("regions", 80),
                ("region_count", 88),
                ("boundary_conditions", 96),
                ("boundary_condition_count", 104),
                ("acoustic_drives", 112),
                ("acoustic_drive_count", 120),
            ],
        ),
        (
            "fullmag_fem_magnon_polaron_desc_v1",
            88,
            8,
            &[
                ("abi_version", 0),
                ("struct_size", 4),
                ("backend_handle", 8),
                ("mechanics", 16),
                ("m0_nodal_soa", 24),
                ("u0_mech_nodal", 32),
                ("k_vectors_rad_per_m", 40),
                ("frequencies_hz", 48),
                ("target_omega_rad_s", 56),
                ("modal_residual_tol", 64),
                ("k_point_count", 72),
                ("freq_count", 76),
                ("requested_mode_count", 80),
                ("waveguide_2p5d_axis_z", 84),
            ],
        ),
        (
            "fullmag_fem_magnon_polaron_result_v1",
            40,
            8,
            &[
                ("out_omega_re_rad_s", 0),
                ("out_omega_im_rad_s", 8),
                ("out_hybridization_chi_ph", 16),
                ("out_max_block_residual", 24),
                ("out_modes_q_u_re_im", 32),
            ],
        ),
        (
            "fullmag_fem_region_piezo_v1",
            208,
            8,
            &[
                ("cell_marker", 0),
                ("piezo_active", 4),
                ("e_voigt_lab_c_m2", 8),
                ("epsilon_s_lab_upper", 152),
                ("free_charge_density_c_m3", 200),
            ],
        ),
        (
            "fullmag_fem_electric_bc_desc_v1",
            200,
            8,
            &[
                ("facet_marker", 0),
                ("kind", 4),
                ("face_mask", 8),
                ("region_marker", 12),
                ("electrode_index", 16),
                ("finger_pairs", 20),
                ("bipolar", 24),
                ("env_kind", 28),
                ("env_table_offset", 32),
                ("env_table_count", 36),
                ("env_interp_extrap", 40),
                ("reserved0", 44),
                ("voltage_v", 48),
                ("voltage_phasor_re_im", 56),
                ("total_charge_c", 72),
                ("center_m", 80),
                ("direction_unit", 104),
                ("pitch_m", 128),
                ("metallization_ratio", 136),
                ("aperture_m", 144),
                ("frequency_hz", 152),
                ("phase_rad", 160),
                ("env_params", 168),
            ],
        ),
        (
            "fullmag_fem_mechanics_piezo_ext_v1",
            96,
            8,
            &[
                ("abi_version", 0),
                ("struct_size", 4),
                ("potential_order", 8),
                ("floating_electrode_count", 12),
                ("gauss_solver_policy", 16),
                ("reserved0", 20),
                ("gauss_rel_tol", 24),
                ("gauss_abs_tol", 32),
                ("region_piezo", 40),
                ("region_piezo_count", 48),
                ("electric_bcs", 56),
                ("electric_bc_count", 64),
                ("env_times_s", 72),
                ("env_values", 80),
                ("env_table_len", 88),
            ],
        ),
        (
            "fullmag_fem_mechanics_piezo_telemetry_v1",
            64,
            8,
            &[
                ("abi_version", 0),
                ("struct_size", 4),
                ("piezo_active", 8),
                ("potential_order", 12),
                ("potential_dofs", 16),
                ("floating_electrode_dofs", 24),
                ("e_elec_j", 32),
                ("h_piezo_j", 40),
                ("gauss_residual_norm", 48),
                ("max_abs_phi_e_v", 56),
            ],
        ),
    ];

    let mut generated = String::from(
        "const _: () = {\n\
         \x20   assert!(FULLMAG_FEM_MECHANICS_DESC_V1_ABI_VERSION == 1);\n\
         \x20   assert!(FULLMAG_FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION == (1_u64 << 13));\n\
         \x20   assert!(FULLMAG_FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE == (1_u64 << 14));\n\
         \x20   assert!(FULLMAG_FEM_GPU_OPERATOR_MECHANICS_FROZEN_FACTOR_PCG == (1_u64 << 15));\n\
         \x20   assert!(FULLMAG_FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG == (1_u64 << 16));\n\
         \x20   assert!(FULLMAG_FEM_GPU_OPERATOR_PIEZO_GAUSS_SOLVE == (1_u64 << 17));\n\
         \x20   assert!(FULLMAG_FEM_MECHANICS_PIEZO_EXT_ABI_VERSION == 1);\n\
         \x20   assert!(FULLMAG_FEM_MECHANICS_PIEZO_TELEMETRY_ABI_VERSION == 1);\n",
    );
    for (struct_name, size, align, fields) in structs {
        generated.push_str(&format!(
            "    assert!(std::mem::size_of::<{struct_name}>() == {size});\n\
             \x20   assert!(std::mem::align_of::<{struct_name}>() == {align});\n"
        ));
        for (field, offset) in *fields {
            generated.push_str(&format!(
                "    assert!(std::mem::offset_of!({struct_name}, {field}) == {offset});\n"
            ));
        }
    }
    generated.push_str("};\n");
    std::fs::write(
        out_dir.join("mechanics_abi_v1_layout_assertions.rs"),
        generated,
    )
    .expect("writing FEM mechanics ABI v1 layout assertions should succeed");
}

fn emit_unix_runtime_rpath(path: &str) {
    // Cargo's target may differ from the host running this build script.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,{path}");
    }
}

fn cargo_makeflags_for_unix_makefiles(
    build_dir: &std::path::Path,
    cargo_makeflags: Option<String>,
) -> Result<String, &'static str> {
    let cache = std::fs::read_to_string(build_dir.join("CMakeCache.txt"))
        .map_err(|_| "CMakeCache.txt is unavailable")?;
    let generator = cache
        .lines()
        .find_map(|line| {
            let (key, value) = line.split_once('=')?;
            (key.split(':').next() == Some("CMAKE_GENERATOR")).then_some(value.trim())
        })
        .ok_or("CMAKE_GENERATOR is missing from CMakeCache.txt")?;
    if generator != "Unix Makefiles" {
        return Err("CMake generator is not Unix Makefiles");
    }

    let makeflags = cargo_makeflags.ok_or("CARGO_MAKEFLAGS is unavailable")?;
    if !makeflags.split_whitespace().any(|flag| {
        flag.starts_with("--jobserver-auth=") || flag.starts_with("--jobserver-fds=")
    }) {
        return Err("CARGO_MAKEFLAGS does not contain Cargo jobserver flags");
    }
    Ok(makeflags)
}

#[path = "../../scripts/rust/cargo_target_guard.rs"]
mod cargo_target_guard;

fn main() {
    let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("fullmag-fem-sys must live below the workspace crates directory");
    cargo_target_guard::enforce_external_target_dir(repo_root);
    let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    generate_gpu_execution_receipt_abi_assertions(&out_dir);
    generate_mechanics_abi_v1_assertions(&out_dir);
    // Capsules preserve source mtimes. A later capture can therefore contain
    // changed C++ older than objects built by an earlier concurrent job.
    println!("cargo:rerun-if-env-changed=FULLMAG_SOURCE_SNAPSHOT_SHA256");
    println!("cargo:rerun-if-env-changed=FULLMAG_DIRECT_COMPOSE");
    println!("cargo:rerun-if-env-changed=FULLMAG_FEM_NATIVE_BUILD_ROOT");
    let source_snapshot = std::env::var("FULLMAG_SOURCE_SNAPSHOT_SHA256").unwrap_or_default();
    if !source_snapshot.is_empty()
        && (source_snapshot.len() != 64
            || !source_snapshot
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    {
        panic!("FULLMAG_SOURCE_SNAPSHOT_SHA256 must be a lowercase SHA-256 digest");
    }
    println!("cargo:rerun-if-env-changed=FULLMAG_CUDA_ARCHITECTURES");
    for name in [
        "CMAKE_PREFIX_PATH",
        "PKG_CONFIG_PATH",
        "PETSC_DIR",
        "PETSC_ARCH",
        "SLEPC_DIR",
        "CPATH",
        "LIBRARY_PATH",
    ] {
        println!("cargo:rerun-if-env-changed={name}");
    }

    if let Ok(lib_dir) = std::env::var("FULLMAG_FEM_LIB_DIR") {
        println!("cargo:rustc-link-search=native={}", lib_dir);
        println!("cargo:rustc-link-lib=dylib=fullmag_fem");
        emit_unix_runtime_rpath(&lib_dir);
        println!("cargo:rerun-if-env-changed=FULLMAG_FEM_LIB_DIR");
        return;
    }

    println!("cargo:rerun-if-changed=../../native/include/fullmag_fem.h");
    println!("cargo:rerun-if-changed=../../native/include/fullmag_fem_nonlinear_orbit.h");
    println!("cargo:rerun-if-changed=../../native/include/fullmag_fem_autonomous_orbit.h");
    println!("cargo:rerun-if-changed=../../native/include/fullmag_fem_driven_orbit.h");
    println!("cargo:rerun-if-changed=../../native/include/fullmag_fem_floquet_hill.h");
    println!("cargo:rerun-if-changed=../../native/include/fullmag_fem_nonlinear_gpu.h");
    println!("cargo:rerun-if-changed=../../native/include/fullmag_fem_waveguide_orbit.h");
    println!("cargo:rerun-if-changed=../../native/include/fullmag_cuda_wait_mode.h");
    println!("cargo:rerun-if-changed=../../native/include/fullmag_fem_cuda_trace.h");
    println!("cargo:rerun-if-changed=../../native/CMakeLists.txt");
    println!("cargo:rerun-if-changed=../../native/cmake/ImportFullmagFdm.cmake");
    println!("cargo:rerun-if-changed=../../native/cmake/RequireFemGpu.cmake");
    println!("cargo:rerun-if-changed=../../native/cmake/FindFullmagMfem.cmake");
    println!("cargo:rerun-if-changed=../../native/cmake/FindFullmagMkl.cmake");
    println!("cargo:rerun-if-changed=../../native/cmake/FindFullmagWindowsModal.cmake");
    println!("cargo:rerun-if-changed=../../backends/fem/CMakeLists.txt");
    rerun_if_changed_tree("../../backends/fem/core");
    rerun_if_changed_tree("../../backends/fem/cpu");
    println!("cargo:rerun-if-changed=../../backends/fem/gpu");
    rerun_if_changed_tree("../../backends/fem/gpu");
    rerun_if_changed_tree("../../backends/fem/src");
    rerun_if_changed_tree("../../backends/fem/include");
    println!("cargo:rerun-if-env-changed=FULLMAG_FEM_LIB_DIR");
    println!("cargo:rerun-if-env-changed=FULLMAG_USE_MFEM_STACK");
    println!("cargo:rerun-if-env-changed=FULLMAG_FEM_NATIVE_CUDA");
    println!("cargo:rerun-if-env-changed=FULLMAG_FEM_DEPENDENCY_PREFIX");
    println!("cargo:rerun-if-env-changed=FULLMAG_FEM_REQUIRE_GPU");
    println!("cargo:rerun-if-env-changed=FULLMAG_FEM_ENABLE_CUDA");
    println!("cargo:rerun-if-env-changed=FULLMAG_FEM_WITH_SLEPC");
    println!("cargo:rerun-if-env-changed=FULLMAG_FEM_WITH_MKL");
    println!("cargo:rerun-if-env-changed=FULLMAG_CUDSS_ROOT");
    println!("cargo:rerun-if-env-changed=MKLROOT");
    println!("cargo:rerun-if-env-changed=FULLMAG_ENABLE_NVTX");

    if std::env::var_os("CARGO_FEATURE_BUILD_NATIVE").is_none() {
        return;
    }

    let manifest_dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let native_root = manifest_dir.join("../../native");
    // Direct Compose supplies a stable, cache-key-scoped root so Cargo
    // fingerprint changes do not create a fresh CMake tree. Standalone
    // callers keep the historical OUT_DIR fallback.
    let build_dir = native_build_dir(&out_dir, "FULLMAG_FEM_NATIVE_BUILD_ROOT");

    std::fs::create_dir_all(&build_dir).expect("creating native build dir should succeed");

    let cmake = std::env::var("FULLMAG_CMAKE").unwrap_or_else(|_| "cmake".to_string());
    let cargo_profile = std::env::var("PROFILE").unwrap_or_else(|_| "debug".to_string());
    let direct_compose = explicit_env_flag("FULLMAG_DIRECT_COMPOSE").unwrap_or(false);
    let cmake_build_type = native_cmake_build_type(&cargo_profile, direct_compose);
    let use_mfem_stack = env_flag("FULLMAG_USE_MFEM_STACK");
    let require_gpu = env_flag("FULLMAG_FEM_REQUIRE_GPU");
    let native_cuda = explicit_env_flag("FULLMAG_FEM_NATIVE_CUDA");
    let configured_cuda = explicit_env_flag("FULLMAG_FEM_ENABLE_CUDA");
    if let (Some(native), Some(configured)) = (native_cuda, configured_cuda) {
        if native != configured {
            panic!("FULLMAG_FEM_NATIVE_CUDA and FULLMAG_FEM_ENABLE_CUDA must agree");
        }
    }
    // MFEM itself is shared by CPU and GPU. Merely selecting that stack must
    // not make a standalone fem-native build require a CUDA toolchain.
    // Explicit managed recipe flags retain precedence over Cargo defaults.
    let cargo_cuda = std::env::var_os("CARGO_FEATURE_CUDA").is_some();
    let enable_cuda = native_cuda.or(configured_cuda)
        .unwrap_or(use_mfem_stack && (cargo_cuda || require_gpu));
    if enable_cuda && !use_mfem_stack {
        panic!("CUDA-enabled FEM requires FULLMAG_USE_MFEM_STACK=ON");
    }
    if require_gpu && !enable_cuda {
        panic!("FULLMAG_FEM_REQUIRE_GPU=1 requires CUDA to be enabled");
    }
    let enable_nvtx = env_flag("FULLMAG_ENABLE_NVTX");
    let with_slepc = std::env::var("FULLMAG_FEM_WITH_SLEPC").unwrap_or_else(|_| {
        if use_mfem_stack && enable_cuda {
            "ON".to_string()
        } else {
            "OFF".to_string()
        }
    });
    if require_gpu && !use_mfem_stack {
        panic!(
            "FULLMAG_FEM_REQUIRE_GPU=1 but FULLMAG_USE_MFEM_STACK is OFF; set FULLMAG_USE_MFEM_STACK=ON or provide a prebuilt FEM GPU runtime via FULLMAG_FEM_LIB_DIR"
        );
    }
    let mut configure = std::process::Command::new(&cmake);
    configure
        .arg("-S")
        .arg(&native_root)
        .arg("-B")
        .arg(&build_dir)
        // Re-resolve dependencies on every configure; a retained CMake cache
        // must not pin a former CPU/GPU prefix after the execution policy changes.
        .arg("-UPETSc_*")
        .arg("-USLEPc_*")
        .arg("-UMFEM_DIR")
        .arg("-UFULLMAG_MKL_*")
        .arg("-UCMAKE_PREFIX_PATH")
        .arg(format!("-DCMAKE_BUILD_TYPE={}", cmake_build_type))
        .arg(format!(
            "-DFULLMAG_FEM_SOURCE_SNAPSHOT_SHA256={}",
            source_snapshot
        ))
        .arg(format!(
            "-DFULLMAG_DIRECT_COMPOSE={}",
            if direct_compose { "1" } else { "0" }
        ))
        .arg(format!(
            "-DFULLMAG_ENABLE_CUDA={}",
            if enable_cuda { "ON" } else { "OFF" }
        ))
        .arg(format!(
            "-DFULLMAG_ENABLE_FEM_GPU={}",
            if use_mfem_stack && enable_cuda {
                "ON"
            } else {
                "OFF"
            }
        ))
        .arg(format!(
            "-DFULLMAG_FEM_REQUIRE_GPU={}",
            if require_gpu { "ON" } else { "OFF" }
        ))
        .arg(format!(
            "-DFULLMAG_USE_MFEM_STACK={}",
            if use_mfem_stack { "ON" } else { "OFF" }
        ))
        .arg(format!(
            "-DFULLMAG_ENABLE_NVTX={}",
            if enable_nvtx { "ON" } else { "OFF" }
        ))
        .arg(format!("-DFULLMAG_FEM_WITH_SLEPC={}", with_slepc));
    // Clear a previous CMake cache entry when the operator removes the prefix.
    let prefix = std::env::var("FULLMAG_FEM_DEPENDENCY_PREFIX").unwrap_or_default();
    configure.arg(format!("-DFULLMAG_FEM_DEPENDENCY_PREFIX={prefix}"));
    // Explicitly pass cuDSS and oneMKL roots so CMakeCache.txt always refreshes
    // when these toolchain paths are set, changed, or cleared.
    let cudss_root = std::env::var("FULLMAG_CUDSS_ROOT").unwrap_or_default();
    configure.arg(format!("-DFULLMAG_CUDSS_ROOT={}", cudss_root.trim()));
    let mkl_root = std::env::var("MKLROOT").unwrap_or_default();
    configure.arg(format!("-DMKLROOT={}", mkl_root.trim()));
    let with_mkl = std::env::var("FULLMAG_FEM_WITH_MKL")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "ON".to_string());
    configure.arg(format!("-DFULLMAG_FEM_WITH_MKL={with_mkl}"));
    if let Ok(value) = std::env::var("FULLMAG_CUDA_ARCHITECTURES") {
        let value = value.trim();
        if !value.is_empty() {
            configure.arg(format!("-DCMAKE_CUDA_ARCHITECTURES={value}"));
        }
    }

    let configure_status = configure
        .status()
        .expect(
            "cmake not found; install cmake, set FULLMAG_CMAKE, or set FULLMAG_FEM_LIB_DIR to a prebuilt native backend",
        );
    if !configure_status.success() {
        panic!(
            "cmake configure for fullmag_fem failed{}",
            if use_mfem_stack {
                " (FULLMAG_USE_MFEM_STACK=ON; verify MFEM is installed and visible via CMAKE_PREFIX_PATH)"
            } else {
                ""
            }
        );
    }

    let mut build = std::process::Command::new(&cmake);
    build
        .arg("--build")
        .arg(&build_dir)
        .arg("--config")
        .arg(cmake_build_type)
        .arg("--target")
        .arg("fullmag_fem");
    if direct_compose && cfg!(unix) {
        build.env_remove("CMAKE_BUILD_PARALLEL_LEVEL");
        match cargo_makeflags_for_unix_makefiles(
            &build_dir,
            std::env::var("CARGO_MAKEFLAGS").ok(),
        ) {
            Ok(makeflags) => {
                build.env("MAKEFLAGS", makeflags);
            }
            Err(reason) => {
                build
                    .env_remove("MAKEFLAGS")
                    .arg("--parallel")
                    .arg("1");
                println!(
                    "cargo:warning=direct Compose FEM native build uses --parallel 1: {reason}"
                );
            }
        }
    } else if let Ok(jobs) = std::env::var("NUM_JOBS") {
        if jobs.parse::<usize>().is_ok_and(|value| value > 0) {
            build.arg("--parallel").arg(jobs);
        }
    }
    let build_status = build
        .status()
        .expect("cmake build invocation failed; verify the native toolchain and FEM backend setup");
    if !build_status.success() {
        panic!("cmake build for fullmag_fem failed");
    }

    let native_lib_root = build_dir.join("backends/fem");
    let native_lib_dir = if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        let configured = native_lib_root.join(cmake_build_type);
        if configured.join("fullmag_fem.lib").is_file() {
            configured
        } else if native_lib_root.join("fullmag_fem.lib").is_file() {
            // Single-configuration generators such as Ninja use the flat path.
            native_lib_root
        } else {
            panic!("native FEM build did not produce the MSVC fullmag_fem.lib import library");
        }
    } else {
        native_lib_root
    };
    println!(
        "cargo:rustc-link-search=native={}",
        native_lib_dir.display()
    );
    println!("cargo:rustc-link-lib=dylib=fullmag_fem");
    emit_unix_runtime_rpath("$ORIGIN/../lib");
    emit_unix_runtime_rpath(&native_lib_dir.to_string_lossy());
}

fn native_build_dir(out_dir: &std::path::Path, env_name: &str) -> std::path::PathBuf {
    std::env::var_os(env_name)
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| out_dir.join("native-build"))
}
