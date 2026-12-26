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
        .expect("fullmag-fdm-sys must live below the workspace crates directory");
    cargo_target_guard::enforce_external_target_dir(repo_root);
    println!("cargo:rerun-if-changed=build.rs");
    generate_plan_desc_layout_assertions();
    generate_execution_receipt_layout_assertions();
    generate_execution_receipt_value_assertions();
    generate_elastodynamics_abi_v1_assertions();

    if let Ok(lib_dir) = std::env::var("FULLMAG_FDM_LIB_DIR") {
        println!("cargo:rustc-link-search=native={}", lib_dir);
        println!("cargo:rustc-link-lib=dylib=fullmag_fdm");
        emit_unix_runtime_rpath(&lib_dir);
        println!("cargo:metadata=lib_dir={}", lib_dir);
        println!("cargo:rerun-if-env-changed=FULLMAG_FDM_LIB_DIR");
        return;
    }

    println!("cargo:rerun-if-changed=../../native/include/fullmag_fdm.h");
    println!("cargo:rerun-if-changed=../../native/include/fullmag_cuda_wait_mode.h");
    println!("cargo:rerun-if-changed=../../native/CMakeLists.txt");
    println!("cargo:rerun-if-changed=../../native/cmake/ImportFullmagFdm.cmake");
    println!("cargo:rerun-if-changed=../../native/cmake/RequireFemGpu.cmake");
    println!("cargo:rerun-if-changed=../../native/cmake/FindFullmagMfem.cmake");
    println!("cargo:rerun-if-changed=../../native/cmake/FindFullmagMkl.cmake");
    println!("cargo:rerun-if-changed=../../native/cmake/FindFullmagWindowsModal.cmake");
    println!("cargo:rerun-if-changed=../../backends/fdm/CMakeLists.txt");
    println!("cargo:rerun-if-changed=../../backends/fdm/api");
    println!("cargo:rerun-if-changed=../../backends/fdm/cpu");
    println!("cargo:rerun-if-changed=../../backends/fdm/gpu/cuda");
    println!("cargo:rerun-if-changed=../../backends/fdm/include");
    println!("cargo:rerun-if-env-changed=FULLMAG_FDM_LIB_DIR");
    println!("cargo:rerun-if-env-changed=FULLMAG_FDM_NATIVE_BUILD_ROOT");
    println!("cargo:rerun-if-env-changed=FULLMAG_DIRECT_COMPOSE");
    println!("cargo:rerun-if-env-changed=FULLMAG_FDM_CUDA_ARCHITECTURES");
    println!("cargo:rerun-if-env-changed=FULLMAG_CUDSS_ROOT");
    println!("cargo:rerun-if-env-changed=MKLROOT");
    println!("cargo:rerun-if-env-changed=FULLMAG_FDM_ENABLE_MKL");
    println!("cargo:rerun-if-env-changed=FULLMAG_FDM_ENABLE_MPI");

    let build_native_cuda = std::env::var_os("CARGO_FEATURE_BUILD_NATIVE").is_some();
    let build_native_cpu = std::env::var_os("CARGO_FEATURE_BUILD_NATIVE_CPU").is_some();
    if !build_native_cuda && !build_native_cpu {
        return;
    }

    let manifest_dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let native_root = manifest_dir.join("../../native");
    let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    // Direct Compose supplies a stable, cache-key-scoped root so Cargo
    // fingerprint changes do not create a fresh CMake tree. Standalone
    // callers keep the historical OUT_DIR fallback.
    let build_dir = native_build_dir(&out_dir, "FULLMAG_FDM_NATIVE_BUILD_ROOT");

    std::fs::create_dir_all(&build_dir).expect("creating native build dir should succeed");

    let cmake = std::env::var("FULLMAG_CMAKE").unwrap_or_else(|_| "cmake".to_string());
    let mut configure = std::process::Command::new(&cmake);
    let mut enable_cuda = false;
    let mut cuda_compiler = None;
    if build_native_cuda {
        if let Ok(cudacxx) = std::env::var("CUDACXX") {
            if !cudacxx.trim().is_empty() {
                configure.env("CUDACXX", &cudacxx);
                cuda_compiler = Some(cudacxx);
                enable_cuda = true;
            }
        } else if std::path::Path::new("/usr/local/cuda/bin/nvcc").exists() {
            configure.env("CUDACXX", "/usr/local/cuda/bin/nvcc");
            configure.env("CUDAToolkit_ROOT", "/usr/local/cuda");
            cuda_compiler = Some("/usr/local/cuda/bin/nvcc".to_string());
            enable_cuda = true;
        }
    }

    configure
        .arg("-S")
        .arg(&native_root)
        .arg("-B")
        .arg(&build_dir)
        .arg(format!(
            "-DFULLMAG_ENABLE_CUDA={}",
            if enable_cuda { "ON" } else { "OFF" }
        ));
    if let Some(cuda_compiler) = cuda_compiler {
        configure.arg(format!("-DCMAKE_CUDA_COMPILER={cuda_compiler}"));
    }
    println!("cargo:rerun-if-env-changed=FULLMAG_SOURCE_SNAPSHOT_SHA256");
    let snapshot = std::env::var("FULLMAG_SOURCE_SNAPSHOT_SHA256").unwrap_or_default();
    if !snapshot.is_empty()
        && (snapshot.len() != 64
            || !snapshot
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    {
        panic!("FULLMAG_SOURCE_SNAPSHOT_SHA256 must be a lowercase SHA-256 digest");
    }
    configure.arg(format!(
        "-DFULLMAG_FDM_SOURCE_SNAPSHOT_SHA256:STRING={snapshot}"
    ));
    // Always pass the list so a cached DEV narrowing never outlives its
    // variable; an empty value selects the portable default in CMake.
    let fdm_cuda_architectures =
        std::env::var("FULLMAG_FDM_CUDA_ARCHITECTURES").unwrap_or_default();
    configure.arg(format!(
        "-DFULLMAG_FDM_CUDA_ARCHITECTURES={}",
        fdm_cuda_architectures.trim()
    ));
    // Explicitly pass cuDSS and oneMKL roots so CMakeCache.txt always refreshes
    // when these toolchain paths are set, changed, or cleared.
    let cudss_root = std::env::var("FULLMAG_CUDSS_ROOT").unwrap_or_default();
    configure.arg(format!("-DFULLMAG_CUDSS_ROOT={}", cudss_root.trim()));
    let mkl_root = std::env::var("MKLROOT").unwrap_or_default();
    configure.arg(format!("-DMKLROOT={}", mkl_root.trim()));
    let enable_mkl = std::env::var("FULLMAG_FDM_ENABLE_MKL")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "ON".to_string());
    configure.arg(format!("-DFULLMAG_FDM_ENABLE_MKL={enable_mkl}"));
    let enable_mpi = std::env::var("FULLMAG_FDM_ENABLE_MPI")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "ON".to_string());
    configure.arg(format!("-DFULLMAG_FDM_ENABLE_MPI={enable_mpi}"));
    let configure_status = configure
        .status()
        .expect("cmake not found; install cmake, set FULLMAG_CMAKE, or set FULLMAG_FDM_LIB_DIR to a prebuilt native backend");
    if !configure_status.success() {
        panic!("cmake configure for fullmag_fdm failed");
    }

    let cmake_config = if std::env::var("DEBUG").as_deref() == Ok("true") {
        "Debug"
    } else {
        "Release"
    };
    let direct_compose = std::env::var("FULLMAG_DIRECT_COMPOSE").as_deref() == Ok("1");
    let mut build = std::process::Command::new(&cmake);
    build
        .arg("--build")
        .arg(&build_dir)
        .arg("--config")
        .arg(cmake_config)
        .arg("--target")
        .arg("fullmag_fdm");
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
                    "cargo:warning=direct Compose FDM native build uses --parallel 1: {reason}"
                );
            }
        }
    }
    let build_status = build
        .status()
        .expect("cmake build invocation failed; verify the native toolchain and CUDA setup");
    if !build_status.success() {
        panic!("cmake build for fullmag_fdm failed");
    }

    let native_lib_dir = if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        build_dir.join("backends/fdm").join(&cmake_config)
    } else {
        build_dir.join("backends/fdm")
    };
    println!(
        "cargo:rustc-link-search=native={}",
        native_lib_dir.display()
    );
    println!("cargo:rustc-link-lib=dylib=fullmag_fdm");
    emit_unix_runtime_rpath("$ORIGIN/../lib");
    println!("cargo:metadata=lib_dir={}", native_lib_dir.display());
}

fn native_build_dir(out_dir: &std::path::Path, env_name: &str) -> std::path::PathBuf {
    std::env::var_os(env_name)
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| out_dir.join("native-build"))
}

fn emit_unix_runtime_rpath(path: &str) {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,{path}");
    }
}

fn generate_execution_receipt_value_assertions() {
    let manifest_dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let values_manifest =
        manifest_dir.join("../../native/include/fullmag_fdm_execution_receipt_v1_values.def");
    println!("cargo:rerun-if-changed={}", values_manifest.display());
    let source = std::fs::read_to_string(&values_manifest)
        .expect("reading execution receipt values manifest should succeed");
    let mut assertions = String::new();
    let mut execution_class_count = 0usize;
    let mut executed_backend_count = 0usize;
    let mut operator_location_count = 0usize;
    let mut operator_mask_count = 0usize;
    for line in source
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let (macro_name, arguments) = line
            .split_once('(')
            .expect("receipt values line must be a macro invocation");
        let arguments = arguments
            .strip_suffix(')')
            .expect("receipt values invocation must end with ')'");
        let (name, value) = arguments
            .split_once(',')
            .expect("receipt value requires name and value");
        match macro_name {
            "FULLMAG_FDM_EXECUTION_CLASS_VALUE" => execution_class_count += 1,
            "FULLMAG_FDM_EXECUTED_BACKEND_VALUE" => executed_backend_count += 1,
            "FULLMAG_FDM_OPERATOR_LOCATION_VALUE" => operator_location_count += 1,
            "FULLMAG_FDM_OPERATOR_MASK_VALUE" => operator_mask_count += 1,
            other => panic!("unknown receipt values macro: {other}"),
        }
        let rust_value = value.trim().replace("ull", "u64");
        assertions.push_str(&format!(
            "assert_eq!({}, {}, \"unexpected receipt ABI value for {}\");\n",
            name.trim(),
            rust_value,
            name.trim()
        ));
    }
    assert_eq!(
        execution_class_count, 5,
        "execution class value count drift"
    );
    assert_eq!(
        executed_backend_count, 2,
        "executed backend value count drift"
    );
    assert_eq!(
        operator_location_count, 5,
        "operator location value count drift"
    );
    assert_eq!(operator_mask_count, 24, "operator mask value count drift");
    let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    std::fs::write(
        out_dir.join("execution_receipt_v1_value_assertions.rs"),
        format!("{{\n{assertions}}}\n"),
    )
    .expect("writing generated execution receipt value assertions should succeed");
}

fn generate_execution_receipt_layout_assertions_for(
    abi_suffix: &str,
    rust_type: &str,
    expected_field_count: usize,
) {
    let manifest_dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let layout_manifest = manifest_dir.join(format!(
        "../../native/include/fullmag_fdm_execution_receipt_{abi_suffix}_layout.def"
    ));
    println!("cargo:rerun-if-changed={}", layout_manifest.display());
    let source = std::fs::read_to_string(&layout_manifest)
        .expect("reading execution receipt layout manifest should succeed");
    let mut assertions = String::new();
    let mut field_count = 0usize;
    let mut size_count = 0usize;
    for line in source
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let (macro_name, arguments) = line
            .split_once('(')
            .expect("receipt layout line must be a macro invocation");
        let arguments = arguments
            .strip_suffix(')')
            .expect("receipt layout invocation must end with ')'");
        match macro_name {
            "FULLMAG_FDM_EXECUTION_RECEIPT_FIELD" => {
                let parts = arguments.split(',').map(str::trim).collect::<Vec<_>>();
                assert_eq!(parts.len(), 3, "receipt field requires type, name, offset");
                field_count += 1;
                assertions.push_str(&format!(
                    "assert_eq!(std::mem::offset_of!({rust_type}, {}), {}, \"unexpected receipt offset for {}\");\n",
                    parts[1], parts[2], parts[1]
                ));
            }
            "FULLMAG_FDM_EXECUTION_RECEIPT_SIZE" => {
                size_count += 1;
                assertions.push_str(&format!(
                    "assert_eq!(std::mem::size_of::<{rust_type}>(), {}, \"unexpected receipt size\");\n",
                    arguments.trim()
                ));
            }
            other => panic!("unknown receipt layout macro: {other}"),
        }
    }
    assert_eq!(
        field_count, expected_field_count,
        "receipt layout field count drift"
    );
    assert_eq!(size_count, 1, "receipt layout size declaration drift");
    let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    std::fs::write(
        out_dir.join(format!(
            "execution_receipt_{abi_suffix}_layout_assertions.rs"
        )),
        format!("{{\n{assertions}}}\n"),
    )
    .expect("writing generated execution receipt layout assertions should succeed");
}

fn generate_execution_receipt_layout_assertions() {
    generate_execution_receipt_layout_assertions_for("v1", "fullmag_fdm_execution_receipt_v1", 32);
    generate_execution_receipt_layout_assertions_for("v2", "fullmag_fdm_execution_receipt_v2", 36);
}

fn generate_plan_desc_layout_assertions() {
    let manifest_dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let layout_manifest =
        manifest_dir.join("../../native/include/fullmag_fdm_plan_desc_v2_layout.def");
    println!("cargo:rerun-if-changed={}", layout_manifest.display());
    let source = std::fs::read_to_string(&layout_manifest)
        .expect("reading fullmag_fdm_plan_desc_v2 layout manifest should succeed");

    let mut assertions = String::new();
    let mut header_fields = 0usize;
    let mut aggregate_fields = 0usize;
    let mut base_fields = 0usize;
    let mut grid_fields = 0usize;
    let mut material_fields = 0usize;
    let mut time_fields = 0usize;
    let mut extension_fields = 0usize;
    for line in source.lines().map(str::trim) {
        if line.is_empty() || line.starts_with("/*") {
            continue;
        }
        let (macro_name, arguments) = line
            .split_once('(')
            .expect("layout manifest line must be a macro invocation");
        let arguments = arguments
            .strip_suffix(')')
            .expect("layout manifest macro invocation must end with ')'");
        let (field, expected) = arguments
            .split_once(',')
            .expect("layout manifest macro must contain field and offset");
        let field = field.trim();
        let expected = expected.trim();
        let (label, offset_expression) = match macro_name {
            "FULLMAG_FDM_PLAN_V2_HEADER_FIELD" => {
                header_fields += 1;
                (
                    field.to_string(),
                    format!("std::mem::offset_of!(fullmag_fdm_plan_desc_v2, {field})"),
                )
            }
            "FULLMAG_FDM_PLAN_V2_AGGREGATE_FIELD" => {
                aggregate_fields += 1;
                (
                    field.to_string(),
                    format!("std::mem::offset_of!(fullmag_fdm_plan_desc_v2, {field})"),
                )
            }
            "FULLMAG_FDM_PLAN_V2_BASE_FIELD" => {
                base_fields += 1;
                (
                    format!("base.{field}"),
                    format!(
                    "std::mem::offset_of!(fullmag_fdm_plan_desc_v2, base) + std::mem::offset_of!(fullmag_fdm_plan_desc, {field})"
                    ),
                )
            }
            "FULLMAG_FDM_PLAN_V2_GRID_FIELD" => {
                grid_fields += 1;
                (
                    format!("base.grid.{field}"),
                    format!(
                    "std::mem::offset_of!(fullmag_fdm_plan_desc_v2, base) + std::mem::offset_of!(fullmag_fdm_plan_desc, grid) + std::mem::offset_of!(fullmag_fdm_grid_desc, {field})"
                    ),
                )
            }
            "FULLMAG_FDM_PLAN_V2_MATERIAL_FIELD" => {
                material_fields += 1;
                (
                    format!("base.material.{field}"),
                    format!(
                    "std::mem::offset_of!(fullmag_fdm_plan_desc_v2, base) + std::mem::offset_of!(fullmag_fdm_plan_desc, material) + std::mem::offset_of!(fullmag_fdm_material_desc, {field})"
                    ),
                )
            }
            "FULLMAG_FDM_PLAN_V2_TIME_FIELD" => {
                time_fields += 1;
                (
                    format!("time_policy.{field}"),
                    format!(
                    "std::mem::offset_of!(fullmag_fdm_plan_desc_v2, time_policy) + std::mem::offset_of!(fullmag_fdm_time_policy_desc_v2, {field})"
                    ),
                )
            }
            "FULLMAG_FDM_PLAN_V2_EXTENSION_FIELD" => {
                extension_fields += 1;
                (
                    field.to_string(),
                    format!("std::mem::offset_of!(fullmag_fdm_plan_desc_v2, {field})"),
                )
            }
            other => panic!("unknown layout manifest macro: {other}"),
        };
        assertions.push_str(&format!(
            "assert_eq!({offset_expression}, {expected}, \"unexpected offset for {label}\");\n"
        ));
    }
    assert_eq!(
        header_fields, 2,
        "v2 layout manifest header field count drift"
    );
    assert_eq!(
        aggregate_fields, 2,
        "v2 layout manifest aggregate field count drift"
    );
    assert_eq!(base_fields, 140, "base plan descriptor field count drift");
    assert_eq!(grid_fields, 6, "grid descriptor field count drift");
    assert_eq!(material_fields, 4, "material descriptor field count drift");
    assert_eq!(time_fields, 13, "time policy descriptor field count drift");
    assert_eq!(extension_fields, 8, "v2 extension field count drift");

    let generated = format!("{{\n{assertions}}}\n");
    let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    std::fs::write(out_dir.join("plan_desc_v2_layout_assertions.rs"), generated)
        .expect("writing generated plan descriptor layout assertions should succeed");
}

fn generate_elastodynamics_abi_v1_assertions() {
    let structs: &[(&str, usize, usize, &[(&str, usize)])] = &[
        (
            "fullmag_fdm_elastic_material_v1",
            480,
            8,
            &[
                ("density_kg_m3", 0),
                ("c_voigt_upper_pa", 8),
                ("eta_voigt_upper_pas", 176),
                ("rayleigh_gamma_inv_s", 344),
                ("b_mel_sym_pa", 352),
                ("crystal_rot_row_major", 400),
                ("symmetry_class", 472),
                ("reserved0", 476),
            ],
        ),
        (
            "fullmag_fdm_mech_bc_desc_v1",
            56,
            8,
            &[
                ("face_id", 0),
                ("kind", 4),
                ("absorber_cells", 8),
                ("drive_expr_id", 12),
                ("target_reflection", 16),
                ("cfs_f0_hz", 24),
                ("prescribed_value", 32),
            ],
        ),
        (
            "fullmag_fdm_acoustic_drive_desc_v1",
            136,
            8,
            &[
                ("drive_kind", 0),
                ("face_id", 4),
                ("geometry_params", 8),
                ("waveform_params", 72),
            ],
        ),
        (
            "fullmag_fdm_mech_checkpoint_v1",
            48,
            8,
            &[
                ("abi_version", 0),
                ("struct_size", 4),
                ("pitched_element_count", 8),
                ("u_xyz_host", 16),
                ("v_xyz_host", 24),
                ("pml_psi_host", 32),
                ("pml_psi_bytes", 40),
            ],
        ),
        (
            "fullmag_fdm_elastodynamics_desc_v1",
            200,
            8,
            &[
                ("abi_version", 0),
                ("struct_size", 4),
                ("mode", 8),
                ("layout", 12),
                ("linear_solver", 16),
                ("mech_grid", 24),
                ("mag_subgrid_offset", 64),
                ("include_rotational_mel", 76),
                ("hht_alpha", 80),
                ("cfl_safety", 88),
                ("linear_tol", 96),
                ("adaptive_u_atol_m", 104),
                ("adaptive_u_rtol", 112),
                ("thermal_temperature_k", 120),
                ("thermal_rng_seed", 128),
                ("linear_max_iter", 136),
                ("material_count", 140),
                ("materials", 144),
                ("domain_mask", 152),
                ("material_id", 160),
                ("cell_count", 168),
                ("boundary_conditions", 176),
                ("boundary_condition_count", 184),
                ("acoustic_drive_count", 188),
                ("acoustic_drives", 192),
            ],
        ),
        (
            "fullmag_fdm_floquet_1d_desc_v1",
            96,
            8,
            &[
                ("abi_version", 0),
                ("struct_size", 4),
                ("elastodynamics", 8),
                ("m0_layers_xyz", 16),
                ("u0_layers_xyz", 24),
                ("k_xy_rad_per_m", 32),
                ("gyromagnetic_ratio", 40),
                ("gilbert_alpha", 48),
                ("external_field_a_per_m", 56),
                ("nz_mag", 80),
                ("nz_mech", 84),
                ("k_point_count", 88),
                ("requested_mode_count", 92),
            ],
        ),
        (
            "fullmag_fdm_floquet_1d_result_v1",
            32,
            8,
            &[
                ("out_omega_re_rad_s", 0),
                ("out_omega_im_rad_s", 8),
                ("out_hybridization_chi_ph", 16),
                ("out_eigenvectors_re_im", 24),
            ],
        ),
        (
            "fullmag_fdm_piezo_material_v1",
            208,
            8,
            &[
                ("piezo_active", 0),
                ("reserved0", 4),
                ("e_voigt_lab_c_m2", 8),
                ("epsilon_s_lab_upper", 152),
                ("free_charge_density_c_m3", 200),
            ],
        ),
        (
            "fullmag_fdm_electric_bc_desc_v1",
            192,
            8,
            &[
                ("kind", 0),
                ("face_mask", 4),
                ("material_id", 8),
                ("electrode_index", 12),
                ("finger_pairs", 16),
                ("bipolar", 20),
                ("env_kind", 24),
                ("env_table_offset", 28),
                ("env_table_count", 32),
                ("env_interp_extrap", 36),
                ("voltage_v", 40),
                ("voltage_phasor_re_im", 48),
                ("total_charge_c", 64),
                ("center_m", 72),
                ("direction_unit", 96),
                ("pitch_m", 120),
                ("metallization_ratio", 128),
                ("aperture_m", 136),
                ("frequency_hz", 144),
                ("phase_rad", 152),
                ("env_params", 160),
            ],
        ),
        (
            "fullmag_fdm_piezo_desc_v1",
            80,
            8,
            &[
                ("abi_version", 0),
                ("struct_size", 4),
                ("material_count", 8),
                ("electric_bc_count", 12),
                ("floating_electrode_count", 16),
                ("gauss_solver_policy", 20),
                ("gauss_rel_tol", 24),
                ("gauss_abs_tol", 32),
                ("materials", 40),
                ("electric_bcs", 48),
                ("env_times_s", 56),
                ("env_values", 64),
                ("env_table_len", 72),
            ],
        ),
        (
            "fullmag_fdm_piezo_scalars_v1",
            48,
            8,
            &[
                ("abi_version", 0),
                ("struct_size", 4),
                ("piezo_active", 8),
                ("reserved0", 12),
                ("e_elec_j", 16),
                ("h_piezo_j", 24),
                ("gauss_residual_norm", 32),
                ("max_abs_phi_e_v", 40),
            ],
        ),
        (
            "fullmag_fdm_floquet_1d_piezo_layer_v1",
            200,
            8,
            &[
                ("piezo_active", 0),
                ("reserved0", 4),
                ("e_voigt_lab_c_m2", 8),
                ("epsilon_s_lab_upper", 152),
            ],
        ),
        (
            "fullmag_fdm_floquet_1d_piezo_desc_v1",
            32,
            8,
            &[
                ("abi_version", 0),
                ("struct_size", 4),
                ("layer_count", 8),
                ("electric_bc_z_minus", 12),
                ("electric_bc_z_plus", 16),
                ("reserved0", 20),
                ("layers", 24),
            ],
        ),
    ];

    let mut generated = String::from(
        "const _: () = {\n\
         \x20   assert!(FULLMAG_FDM_ERR_UNSUPPORTED == -9);\n\
         \x20   assert!(FULLMAG_FDM_ELASTODYNAMICS_ABI_V1 == 1);\n\
         \x20   assert!(FULLMAG_FDM_CAPABILITY_ELASTODYNAMICS_V1 == (1_u64 << 3));\n\
         \x20   assert!(FULLMAG_FDM_PIEZOELECTRIC_ABI_V1 == 1);\n\
         \x20   assert!(FULLMAG_FDM_CAPABILITY_PIEZOELECTRIC_V1 == (1_u64 << 4));\n\
         \x20   assert!(FULLMAG_FDM_OPERATOR_ELASTODYNAMICS_VERLET == (1_u64 << 19));\n\
         \x20   assert!(FULLMAG_FDM_OPERATOR_ELASTODYNAMICS_IMEX_Z == (1_u64 << 20));\n\
         \x20   assert!(FULLMAG_FDM_OPERATOR_MECH_DIRECT_SOLVE == (1_u64 << 21));\n\
         \x20   assert!(FULLMAG_FDM_OPERATOR_MECH_ITERATIVE_SOLVE == (1_u64 << 22));\n\
         \x20   assert!(FULLMAG_FDM_OPERATOR_PIEZO_GAUSS_SOLVE == (1_u64 << 23));\n\
         \x20   assert!(std::mem::size_of::<fullmag_fdm_mech_mode>() == 4);\n\
         \x20   assert!(std::mem::size_of::<fullmag_fdm_mech_layout>() == 4);\n\
         \x20   assert!(std::mem::size_of::<fullmag_fdm_mech_linear_solver>() == 4);\n\
         \x20   assert!(std::mem::size_of::<fullmag_fdm_mech_bc_kind>() == 4);\n",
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

    let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    std::fs::write(
        out_dir.join("elastodynamics_abi_v1_layout_assertions.rs"),
        generated,
    )
    .expect("writing generated elastodynamics ABI v1 layout assertions should succeed");
}
