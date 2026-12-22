//! Study execution for temporal Floquet stability on a certified FEM orbit.
use crate::types::{RunError, RunResult};
use fullmag_ir::{ExecutionPlanIR, ProblemIR};
use std::path::Path;
use std::sync::atomic::AtomicBool;

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn require_same_gpu_identity(
    source: &serde_json::Value,
    current: &serde_json::Value,
) -> Result<(), RunError> {
    let source_resolved = source.get("resolved_execution");
    let current_resolved = current.get("resolved_execution");
    if source_resolved.is_none()
        || current_resolved.is_none()
        || ["device_ordinal", "compute_capability", "device_uuid"]
            .iter()
            .any(|key| source_resolved.and_then(|value| value.get(key))
                != current_resolved.and_then(|value| value.get(key)))
    {
        return Err(RunError {
            message: "Floquet GPU receipt resolved a different device from the source orbit".into(),
        });
    }
    Ok(())
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn verify_source_fem_physics(
    carrier: &fullmag_ir::FemPlanIR,
    resolved_source_fem: &fullmag_ir::FemPlanIR,
    gpu_requested: bool,
    gpu_device_ordinal: Option<i32>,
) -> Result<(), RunError> {
    let error = |message: &str| RunError {
        message: message.into(),
    };
    let mut expected = crate::dispatch::normalized_fem_plan_for_runtime(carrier)?;
    if resolved_source_fem.mesh != expected.mesh {
        return Err(error(
            "Floquet source orbit and current stage must use the same FEM mesh",
        ));
    }
    // The plan belongs to this analysis stage. Its physics must match the
    // separately authenticated orbit source across all regimes (2A, 2B, 2C,
    // CPU and GPU); the device lane is checked independently through the
    // source receipt and ordinal.
    if gpu_requested {
        expected = crate::native_fem::fem_plan_for_engine_session(
            crate::dispatch::FemEngine::NativeGpu,
            &expected,
        )?;
        if expected
            .gpu_device_index
            .is_some_and(|index| Some(index) != gpu_device_ordinal)
        {
            return Err(error(
                "Floquet GPU request selected a different ordinal from its source orbit",
            ));
        }
        expected.gpu_device_index = gpu_device_ordinal;
    } else {
        expected.mfem_device_string = Some("cpu".into());
        expected.gpu_device_index = None;
    }
    expected.time_stage = resolved_source_fem.time_stage.clone();
    expected
        .initial_magnetization
        .clone_from(&resolved_source_fem.initial_magnetization);
    if resolved_source_fem != &expected {
        return Err(error(
            "Floquet stage and stored orbit have different resolved FEM physics",
        ));
    }
    Ok(())
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub fn run_planned_floquet_stability(
    problem: &ProblemIR,
    plan: &ExecutionPlanIR,
    source_dir: &Path,
    output_dir: &Path,
    interrupt: Option<&AtomicBool>,
) -> Result<RunResult, RunError> {
    use crate::autosave_zarr::write_json_atomic;
    use crate::floquet_orbit_source::StoredOrbitSource;
    use crate::native_fem::{
        floquet_hill::{FloquetOrbitKind, FloquetOrbitOptions},
        NativeFemBackend,
    };
    use crate::types::RunStatus;
    use fullmag_ir::{BackendPlanIR, ResolvedFemDemagIR, StageCompletionIR, StudyIR, StudyKindIR};
    use serde_json::json;
    use std::{
        fs,
        io::{BufWriter, Write},
        sync::atomic::Ordering,
    };

    let error = |message: String| RunError { message };
    let StudyIR::FloquetStability { stability, .. } = &problem.study else {
        return Err(error(
            "Floquet execution requires a floquet_stability study".into(),
        ));
    };
    stability
        .validate()
        .map_err(|errors| error(errors.join("\n")))?;
    if stability.orbit_method == Some(fullmag_ir::NonlinearOrbitMethodIR::TwBlochS2) {
        return run_planned_tw_bloch_floquet_stability(
            problem, plan, source_dir, output_dir, interrupt, stability,
        );
    }
    let BackendPlanIR::Fem(carrier) = &plan.backend_plan else {
        return Err(error(
            "finite-orbit Floquet stability requires a native FEM plan".into(),
        ));
    };
    if carrier.time_stage.study_kind != StudyKindIR::FloquetStability {
        return Err(error("Floquet study and resolved stage disagree".into()));
    }
    let requested = crate::solver_runtime::selection::nonlinear_fem_device_request(problem)?;
    let gpu_requested = matches!(requested.as_str(), "gpu" | "cuda");
    if !gpu_requested && !matches!(requested.as_str(), "auto" | "cpu") {
        return Err(error(format!(
            "Floquet stability does not support requested FEM device '{requested}'; fallback=none"
        )));
    }
    if gpu_requested
        && (!matches!(
            fullmag_ir::nonlinear_fem_gpu_stage(&problem.study),
            Some(fullmag_ir::NonlinearFemGpuStage::FloquetHill)
        ) || crate::solver_runtime::selection::runtime_precision(problem) != "double"
            || !crate::solver_runtime::selection::runtime_execution_mode_is_strict(problem)
            || problem.backend_policy.execution_precision != fullmag_ir::ExecutionPrecision::Double)
    {
        return Err(error(
            "forced FEM GPU Floquet requires strict FP64 HBM_S2; nonzero Q requires a pinned periodic 2B source; autonomous 2C supports finite Q=0; fallback=none"
                .into(),
        ));
    }
    let cancelled = || RunResult {
        status: RunStatus::Cancelled,
        steps: Vec::new(),
        final_magnetization: carrier.initial_magnetization.clone(),
        completion: None,
    };
    let stopped = || interrupt.is_some_and(|flag| flag.load(Ordering::Relaxed));
    if stopped() {
        return Ok(cancelled());
    }
    let source = StoredOrbitSource::open(
        source_dir,
        &stability.orbit_stage_id,
        &stability.arc_step_selector,
    )?;
    if gpu_requested != source.execution.is_some()
        || (gpu_requested
            && (source.parameters.method != fullmag_ir::NonlinearOrbitMethodIR::HbmS2
                || !matches!(
                    source.parameters.regime,
                    fullmag_ir::NonlinearOrbitRegimeIR::ConservativeNnm
                        | fullmag_ir::NonlinearOrbitRegimeIR::DrivenFrc
                        | fullmag_ir::NonlinearOrbitRegimeIR::AutoOscillator
                )))
    {
        return Err(error(
            "forced FEM GPU Hill requires an attested 2A, driven 2B, or autonomous 2C HBM_S2 orbit produced on the same GPU lane; fallback=none"
                .into(),
        ));
    }
    let gpu_device_ordinal = if gpu_requested {
        Some(
            source
                .execution
                .as_ref()
                .and_then(|execution| execution.pointer("/resolved_execution/device_ordinal"))
                .and_then(serde_json::Value::as_i64)
                .and_then(|ordinal| i32::try_from(ordinal).ok())
                .ok_or_else(|| error("GPU source orbit has no usable device ordinal".into()))?,
        )
    } else {
        None
    };
    let mut resolved_source_fem = source.fem.clone();
    if let Some(ordinal) = gpu_device_ordinal {
        resolved_source_fem.gpu_device_index = Some(ordinal);
    }
    let dc = source.parameters.regime == fullmag_ir::NonlinearOrbitRegimeIR::AutoOscillator;
    verify_source_fem_physics(carrier, &resolved_source_fem, gpu_requested, gpu_device_ordinal)?;
    let has_periodic_metadata = !source.fem.mesh.periodic_boundary_pairs.is_empty()
        || !source.fem.mesh.periodic_node_pairs.is_empty();
    let driven = source.parameters.regime == fullmag_ir::NonlinearOrbitRegimeIR::DrivenFrc;
    let periodic_driven_2b = driven && has_periodic_metadata;
    let has_nonzero_q = stability
        .modulation_q_grid
        .iter()
        .flatten()
        .any(|component| *component != 0.0);
    if has_nonzero_q && !driven {
        return Err(error(
            "nonzero Floquet Q for HBM requires the earlier driven 2B orbit; autonomous HBM remains at Q=0".into(),
        ));
    }
    if has_nonzero_q && !has_periodic_metadata {
        return Err(error(
            "nonzero Floquet Q for driven HBM requires periodic FEM node-pair metadata; fallback=none".into(),
        ));
    }
    if !periodic_driven_2b && stability.modulation_q_grid.as_slice() != &[[0.0; 3]] {
        return Err(error(
            "finite HBM Floquet stability requires Q=0 unless the source is driven 2B on a periodic cell".into(),
        ));
    }
    if periodic_driven_2b && (source.fem.fe_order != 1 || carrier.fe_order != 1) {
        return Err(error(
            "periodic driven 2B Floquet currently requires the same FEM P1 source mesh".into(),
        ));
    }
    if has_nonzero_q
        && source.fem.enable_demag
        && source.fem.demag_realization != Some(ResolvedFemDemagIR::PoissonDirichlet)
    {
        return Err(error(
            "nonzero-Q driven Bloch demag requires a source Dirichlet airbox; fallback=none".into(),
        ));
    }
    let periodic_mesh_certificate = if periodic_driven_2b {
        let certificate = source
            .fem
            .mesh
            .periodic_mesh_certificate_v6()
            .map_err(|errors| {
                error(format!(
                    "periodic driven 2B Floquet requires a complete periodic mesh certificate: {}",
                    errors.join("; ")
                ))
            })?;
        if certificate.certificate_status != "accepted"
            || certificate.axis_pairs.is_empty()
            || certificate.magnetic_pair_count == 0
        {
            return Err(error(
                "periodic driven 2B Floquet requires accepted P1 magnetic period-pair evidence"
                    .into(),
            ));
        }
        Some(certificate)
    } else {
        None
    };
    if stability.hill_harmonics < source.harmonics {
        return Err(error(
            "Floquet Hill truncation must cover the harmonic order of the stored orbit".into(),
        ));
    }
    let mut backend = NativeFemBackend::create_for_coupled_spectral(&resolved_source_fem)?;
    let periodic_nodes = periodic_driven_2b
        .then(|| backend.periodic_floquet_node_count(&source.fem.mesh))
        .transpose()?;
    let folder = output_dir.join("floquet_stability");
    fs::create_dir_all(output_dir).map_err(|e| error(e.to_string()))?;
    fs::create_dir(&folder).map_err(|e| error(e.to_string()))?;
    let mut spectra = BufWriter::new(
        fs::File::options()
            .write(true)
            .create_new(true)
            .open(folder.join("spectra.jsonl"))
            .map_err(|e| error(e.to_string()))?,
    );
    let mut published = 0usize;
    let mut max_backward_error = 0.0_f64;
    let source_mesh_fingerprint = source.fem.mesh.topology_fingerprint_v6();
    let periodic_pairs = periodic_driven_2b.then(|| {
        source
            .fem
            .mesh
            .periodic_boundary_pairs
            .iter()
            .map(|pair| {
                json!({
                    "pair_id": pair.pair_id,
                    "source_marker": pair.source_marker,
                    "destination_marker": pair.destination_marker,
                    "marker_a": pair.marker_a,
                    "marker_b": pair.marker_b,
                    "translation_m": pair.translation,
                    "axis_hint": pair.axis_hint,
                })
            })
            .collect::<Vec<_>>()
    });
    let pump_phase_rad = source
        .parameters
        .driven_response
        .as_deref()
        .map(|drive| drive.excitation_phase_rad);
    let requested_device = if gpu_requested { "gpu" } else { requested.as_str() };
    let resolved_device = if gpu_requested { "gpu" } else { "cpu" };
    let manifest = |status: &str, count: usize, failure: Option<&str>| {
        json!({
            "schema_version": "fullmag.floquet_stability.v1",
            "state": status, "failure": failure, "sample_count": count,
            "spectra": "spectra.jsonl", "source_orbit_stage_id": stability.orbit_stage_id,
            "source_orbit_manifest_sha256": source.manifest_sha256,
            "source_physics_sha256": source.physics_digest,
            "source_orbit_kind": if periodic_driven_2b { "periodic_driven_frc_2b" } else if driven { "driven_frc" } else if dc { "auto_oscillator" } else { "conservative_nnm" },
            "source_orbit_parameters": source.parameters,
            "source_rf_cos_a_per_m": source.rf_cos,
            "source_rf_sin_a_per_m": source.rf_sin,
            "fixed_pump_phase_rad": pump_phase_rad,
            "source_mesh_topology_fingerprint_v6": source_mesh_fingerprint,
            "periodic_pairs": periodic_pairs,
            "periodic_mesh_certificate": periodic_mesh_certificate,
            "parameters": stability, "requested_device": requested_device, "resolved_device": resolved_device,
            "resolved_backend": "fem", "resolved_precision": "double",
            "run_id": problem.problem_meta.runtime_metadata.get("producer_run_id"),
            "stage_id": problem.problem_meta.runtime_metadata.get("producer_stage_id"),
            "authored_stage_id": problem.problem_meta.runtime_metadata.get("active_stage_id"),
            "engine": if gpu_requested && dc { "mfem_cuda_dc_fourier_hill_v1" } else if gpu_requested && periodic_driven_2b { "mfem_cuda_periodic_fourier_hill_v1" } else if gpu_requested { "mfem_cuda_fourier_hill_v1" } else if periodic_driven_2b { "fem_cpu_periodic_cell_driven_2b_fourier_hill" } else if dc { "fem_cpu_llgs_fourier_hill" } else { "fem_cpu_fourier_hill" },
            "fourier_convention": if periodic_driven_2b { "exp(mu*t) exp(-i*Q dot (r-r_rep)) sum_h eta_h exp(+i*h*omega_p*t)" } else { "exp(mu*t) sum_h eta_h exp(+i*h*omega_p*t)" },
            "bloch_phase_convention": periodic_driven_2b.then_some("exp_minus_i_q_dot_delta_r"),
            "goldstone_policy": if periodic_driven_2b { "not_applicable_for_driven_2b" } else { "autonomous_source_only" }
        })
    };
    let manifest_path = folder.join("manifest.json");
    write_json_atomic(&manifest_path, &manifest("running", 0, None)).map_err(error)?;
    let execution: Result<(), RunError> = (|| {
        for point in &source.points {
            if stopped() {
                break;
            }
            let (samples, orbit_digest) = source.read_samples(point)?;
            for modulation_q in &stability.modulation_q_grid {
                if stopped() {
                    break;
                }
                let options = FloquetOrbitOptions {
                    phase_count: source.phase_count,
                    angular_frequency_rad_s: point.omega,
                    kind: if dc {
                        FloquetOrbitKind::AutoOscillator {
                            current_density_a_per_m2: point
                                .current_density_a_per_m2
                                .ok_or_else(|| error("Missing accepted 2C current".into()))?,
                        }
                    } else if driven {
                        FloquetOrbitKind::Driven
                    } else {
                        FloquetOrbitKind::Conservative
                    },
                    source_residual_tolerance: source.tolerance,
                    rf_cos_a_per_m: source.rf_cos,
                    rf_sin_a_per_m: source.rf_sin,
                    hill_harmonics: stability.hill_harmonics,
                    num_exponents: stability.num_exponents,
                    goldstone_multiplier_tol: stability.goldstone_multiplier_tol,
                };
                let bloch_demag = periodic_driven_2b
                    && source.fem.enable_demag
                    && modulation_q.iter().any(|component| *component != 0.0);
                let result = if let Some(independent_nodes) = periodic_nodes {
                    backend.solve_periodic_bloch_floquet_hill(
                        &samples,
                        &options,
                        *modulation_q,
                        independent_nodes,
                        bloch_demag,
                        interrupt,
                    )?
                } else {
                    backend.solve_floquet_hill(&samples, &options, interrupt)?
                };
                if stopped() {
                    break;
                }
                max_backward_error = max_backward_error.max(result.max_backward_error);
                let hill_executor = if dc {
                    "mfem_cuda_dc_fourier_hill_v1"
                } else if periodic_nodes.is_some() {
                    "mfem_cuda_periodic_fourier_hill_v1"
                } else {
                    "mfem_cuda_fourier_hill_v1"
                };
                let demag_policy = source
                    .fem
                    .enable_demag
                    .then(|| source.fem.demag_solver_policy.clone().unwrap_or_default());
                if dc && gpu_requested && source.fem.enable_demag {
                    result.require_dc_poisson_work()?;
                }
                let execution = crate::native_fem::nonlinear_gpu_execution::execution_with_poisson(
                    requested_device,
                    hill_executor,
                    result.gpu_receipt.as_ref(),
                    result.gpu_poisson_receipt.as_ref(),
                    demag_policy.as_ref(),
                    bloch_demag,
                )?;
                if let (Some(source_execution), Some(execution)) =
                    (source.execution.as_ref(), execution.as_ref())
                {
                    require_same_gpu_identity(source_execution, execution)?;
                }
                let mut record = json!({
                    "source_point_index": point.index,
                    "source_point_certificate_sha256": point.digest,
                    "source_phase_samples_sha256": orbit_digest,
                    "source_relative_llg_residual": point.residual,
                    "pump_angular_frequency_rad_s": point.omega,
                    "fixed_pump_phase_rad": pump_phase_rad,
                    "pump_rf_cos_a_per_m": source.rf_cos,
                    "pump_rf_sin_a_per_m": source.rf_sin,
                    "modulation_q_rad_per_m": modulation_q,
                    "spatial_bloch_demag": bloch_demag.then_some("source_dirichlet_poisson"),
                    "source_mesh_topology_fingerprint_v6": source_mesh_fingerprint,
                    "analysis": result,
                });
                if let Some(execution) = execution {
                    record["execution"] = execution;
                }
                if dc {
                    record["source_current_density_a_per_m2"] =
                        json!(point.current_density_a_per_m2);
                    record["source_angular_frequency_rad_s"] = json!(point.omega);
                    record["source_relative_llgs_residual"] = json!(point.residual);
                    record["dc_torque_linearized"] = json!(true);
                }
                serde_json::to_writer(&mut spectra, &record).map_err(|e| error(e.to_string()))?;
                spectra
                    .write_all(b"\n")
                    .and_then(|_| spectra.flush())
                    .map_err(|e| error(e.to_string()))?;
                published += 1;
            }
        }
        spectra
            .get_ref()
            .sync_data()
            .map_err(|e| error(e.to_string()))
    })();
    if stopped() {
        write_json_atomic(&manifest_path, &manifest("cancelled", published, None))
            .map_err(error)?;
        return Ok(cancelled());
    }
    if let Err(failure) = execution {
        write_json_atomic(
            &manifest_path,
            &manifest("failed", published, Some(&failure.message)),
        )
        .map_err(error)?;
        return Err(failure);
    }
    write_json_atomic(&manifest_path, &manifest("completed", published, None)).map_err(error)?;
    Ok(RunResult {
        status: RunStatus::Completed,
        steps: Vec::new(),
        final_magnetization: carrier.initial_magnetization.clone(),
        completion: Some(StageCompletionIR {
            status: "completed".into(),
            converged: true,
            reason: None,
            metric: None,
            metric_name: Some("floquet_hill_max_backward_error".into()),
            metric_value: Some(max_backward_error),
            threshold: None,
        }),
    })
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn run_planned_tw_bloch_floquet_stability(
    problem: &ProblemIR,
    plan: &ExecutionPlanIR,
    source_dir: &Path,
    output_dir: &Path,
    interrupt: Option<&AtomicBool>,
    stability: &fullmag_ir::FloquetStabilityParametersIR,
) -> Result<RunResult, RunError> {
    use crate::autosave_zarr::write_json_atomic;
    use crate::floquet_orbit_source::StoredWaveguideOrbitSource;
    use crate::native_fem::{
        floquet_hill::{FloquetOrbitKind, FloquetOrbitOptions},
        NativeFemBackend,
    };
    use crate::types::RunStatus;
    use fullmag_ir::{BackendPlanIR, StageCompletionIR, StudyIR};
    use serde_json::json;
    use std::{
        fs,
        io::{BufWriter, Write},
        sync::atomic::Ordering,
    };

    let error = |message: String| RunError { message };
    let BackendPlanIR::FemWaveguideOrbit(carrier) = &plan.backend_plan else {
        return Err(error(
            "TW Bloch Floquet requires the exact source FEM waveguide orbit plan".into(),
        ));
    };
    if plan.common.resolved_backend != fullmag_ir::BackendTarget::Fem
        || !matches!(
            plan.common.requested_backend,
            fullmag_ir::BackendTarget::Auto | fullmag_ir::BackendTarget::Fem
        )
        || !matches!(
            problem.backend_policy.requested_backend,
            fullmag_ir::BackendTarget::Auto | fullmag_ir::BackendTarget::Fem
        )
        || problem.backend_policy.execution_precision != fullmag_ir::ExecutionPrecision::Double
        || carrier.wave_number_rad_per_m == 0.0
    {
        return Err(error(
            "TW Bloch Floquet requires native FEM CPU FP64 and a nonzero carrier wave number k0"
                .into(),
        ));
    }
    let requested = crate::solver_runtime::selection::nonlinear_fem_device_request(problem)?;
    if !matches!(requested.as_str(), "auto" | "cpu") {
        return Err(error(format!(
            "TW Bloch Floquet stability requires FEM CPU, requested '{requested}'; fallback=none"
        )));
    }
    let StudyIR::FloquetStability { .. } = &problem.study else {
        return Err(error(
            "TW Bloch Floquet requires a floquet_stability study".into(),
        ));
    };
    let source = StoredWaveguideOrbitSource::open(
        source_dir,
        &stability.orbit_stage_id,
        &stability.arc_step_selector,
        carrier,
    )?;
    if stability.hill_harmonics < source.harmonics {
        return Err(error(
            "Floquet Hill truncation must cover the harmonic order of the stored TW orbit".into(),
        ));
    }
    let frame = fullmag_ir::validate_waveguide_frame(carrier.frame)
        .map_err(|reason| error(format!("invalid TW Floquet frame: {reason}")))?;
    for q in &stability.modulation_q_grid {
        frame
            .project_global_k(*q)
            .map_err(|reason| error(format!("invalid TW Floquet modulation Q: {reason}")))?;
    }
    let stop_requested = || interrupt.is_some_and(|flag| flag.load(Ordering::Relaxed));
    let cancelled = || RunResult {
        status: RunStatus::Cancelled,
        steps: Vec::new(),
        final_magnetization: carrier.reference_m_xyz.clone(),
        completion: None,
    };
    if stop_requested() {
        return Ok(cancelled());
    }
    let (samples, orbit_digest) = source.read_samples()?;
    let folder = output_dir.join("floquet_stability");
    fs::create_dir_all(output_dir).map_err(|e| error(e.to_string()))?;
    fs::create_dir(&folder).map_err(|e| error(e.to_string()))?;
    let mut spectra = BufWriter::new(
        fs::File::options()
            .write(true)
            .create_new(true)
            .open(folder.join("spectra.jsonl"))
            .map_err(|e| error(e.to_string()))?,
    );
    let mut published = 0usize;
    let mut max_backward_error = 0.0_f64;
    let manifest = |status: &str, count: usize, failure: Option<&str>| {
        json!({
            "schema_version": "fullmag.floquet_stability.v1",
            "state": status, "failure": failure, "sample_count": count,
            "spectra": "spectra.jsonl", "source_orbit_stage_id": stability.orbit_stage_id,
            "source_physics_sha256": source.physics_digest,
            "source_orbit_kind": "tw_bloch_s2_conservative_nnm",
            "parameters": stability, "requested_device": requested, "resolved_device": "cpu",
            "resolved_backend": "fem", "resolved_precision": "double",
            "engine": "fem_cpu_waveguide_fixed_q_fourier_hill",
            "fourier_convention": "exp(mu*t-i*Q*x) W(theta) sum_h eta_h exp(+i*h*theta)",
            "carrier_phase_convention": "theta=omega_p*t-k0*x",
            "exponent_representation": "raw_fixed_q",
            "carrier_wave_number_rad_per_m": carrier.wave_number_rad_per_m,
        })
    };
    let manifest_path = folder.join("manifest.json");
    write_json_atomic(&manifest_path, &manifest("running", 0, None)).map_err(error)?;
    let execution: Result<(), RunError> = (|| {
        for q in &stability.modulation_q_grid {
            if stop_requested() {
                break;
            }
            let options = FloquetOrbitOptions {
                phase_count: source.phase_count,
                angular_frequency_rad_s: source.point.omega,
                kind: FloquetOrbitKind::Conservative,
                source_residual_tolerance: source.tolerance,
                rf_cos_a_per_m: [0.0; 3],
                rf_sin_a_per_m: [0.0; 3],
                hill_harmonics: stability.hill_harmonics,
                num_exponents: stability.num_exponents,
                goldstone_multiplier_tol: stability.goldstone_multiplier_tol,
            };
            let result = NativeFemBackend::solve_waveguide_floquet_hill(
                &source.plan,
                &source.parameters,
                &samples,
                &options,
                *q,
                interrupt,
            )?;
            if stop_requested() {
                break;
            }
            let signed_q = frame
                .project_global_k(*q)
                .map_err(|reason| error(format!("invalid TW Floquet modulation Q: {reason}")))?
                .signed_k_rad_per_m();
            max_backward_error = max_backward_error.max(result.max_backward_error);
            let record = json!({
                "source_point_index": 0,
                "source_point_certificate_sha256": source.point.digest,
                "source_phase_samples_sha256": orbit_digest,
                "source_relative_llg_residual": source.point.residual,
                "pump_angular_frequency_rad_s": source.point.omega,
                "modulation_q_rad_per_m": q,
                "modulation_q_axial_rad_per_m": signed_q,
                "analysis": result,
            });
            serde_json::to_writer(&mut spectra, &record).map_err(|e| error(e.to_string()))?;
            spectra
                .write_all(b"\n")
                .and_then(|_| spectra.flush())
                .map_err(|e| error(e.to_string()))?;
            published += 1;
        }
        spectra
            .get_ref()
            .sync_data()
            .map_err(|e| error(e.to_string()))
    })();
    if stop_requested() {
        write_json_atomic(&manifest_path, &manifest("cancelled", published, None))
            .map_err(error)?;
        return Ok(cancelled());
    }
    if let Err(failure) = execution {
        write_json_atomic(
            &manifest_path,
            &manifest("failed", published, Some(&failure.message)),
        )
        .map_err(error)?;
        return Err(failure);
    }
    write_json_atomic(&manifest_path, &manifest("completed", published, None)).map_err(error)?;
    Ok(RunResult {
        status: RunStatus::Completed,
        steps: Vec::new(),
        final_magnetization: carrier.reference_m_xyz.clone(),
        completion: Some(StageCompletionIR {
            status: "completed".into(),
            converged: true,
            reason: None,
            metric: None,
            metric_name: Some("floquet_hill_max_backward_error".into()),
            metric_value: Some(max_backward_error),
            threshold: None,
        }),
    })
}

#[cfg(not(any(feature = "fem-gpu", feature = "fem-native")))]
pub fn run_planned_floquet_stability(
    _: &ProblemIR,
    _: &ExecutionPlanIR,
    _: &Path,
    _: &Path,
    _: Option<&AtomicBool>,
) -> Result<RunResult, RunError> {
    Err(RunError {
        message: "floquet_stability requires a native FEM build with SLEPc".into(),
    })
}

#[cfg(all(test, any(feature = "fem-gpu", feature = "fem-native")))]
mod tests {
    use super::verify_source_fem_physics;

    #[test]
    fn cpu_driven_and_conservative_floquet_reject_mismatched_source_fem_physics() {
        let carrier = crate::native_fem::make_test_plan();
        let mut source = crate::dispatch::normalized_fem_plan_for_runtime(&carrier).unwrap();
        source.mfem_device_string = Some("cpu".into());
        source.gpu_device_index = None;
        verify_source_fem_physics(&carrier, &source, false, None)
            .expect("matching CPU FEM physics must pass verification");

        let mut altered_field = source.clone();
        altered_field.external_field = Some([10.0, 20.0, 30.0]);
        let err = verify_source_fem_physics(&carrier, &altered_field, false, None)
            .expect_err("CPU Floquet must reject altered external_field in stored orbit");
        assert!(err.message.contains("different resolved FEM physics"));

        let mut altered_damping = source;
        altered_damping.material.damping = 0.05;
        let err = verify_source_fem_physics(&carrier, &altered_damping, false, None)
            .expect_err("CPU Floquet must reject altered damping in stored orbit");
        assert!(err.message.contains("different resolved FEM physics"));
    }
}
