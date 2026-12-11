//! Study execution for temporal Floquet stability on a certified FEM orbit.
use crate::types::{RunError, RunResult};
use fullmag_ir::{ExecutionPlanIR, ProblemIR};
use std::path::Path;
use std::sync::atomic::AtomicBool;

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
    use crate::native_fem::{floquet_hill::FloquetOrbitOptions, NativeFemBackend};
    use crate::types::RunStatus;
    use fullmag_ir::{BackendPlanIR, StageCompletionIR, StudyIR, StudyKindIR};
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
    let BackendPlanIR::Fem(carrier) = &plan.backend_plan else {
        return Err(error(
            "Floquet stability requires a native FEM CPU plan".into(),
        ));
    };
    if carrier.time_stage.study_kind != StudyKindIR::FloquetStability {
        return Err(error("Floquet study and resolved stage disagree".into()));
    }
    let requested = crate::solver_runtime::selection::effective_fem_device_request(problem);
    if !matches!(requested.as_str(), "auto" | "cpu") {
        return Err(error(format!(
            "Floquet stability requires FEM CPU, requested '{requested}'; fallback=none"
        )));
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
    if source.fem.mesh != crate::dispatch::normalized_fem_plan_for_runtime(carrier)?.mesh {
        return Err(error(
            "Floquet source orbit and current stage must use the same FEM mesh".into(),
        ));
    }
    if stability.modulation_q_grid.as_slice() != &[[0.0; 3]] {
        return Err(error(
            "Floquet stability of a finite HBM orbit requires Q=0".into(),
        ));
    }
    if stability.hill_harmonics < source.harmonics {
        return Err(error(
            "Floquet Hill truncation must cover the harmonic order of the stored orbit".into(),
        ));
    }
    let mut backend = NativeFemBackend::create_for_coupled_spectral(&source.fem)?;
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
            "source_orbit_kind": if source.driven { "driven_frc" } else { "conservative_nnm" },
            "parameters": stability, "requested_device": requested, "resolved_device": "cpu",
            "resolved_backend": "fem", "resolved_precision": "double",
            "engine": "fem_cpu_fourier_hill",
            "fourier_convention": "exp(mu*t) sum_h eta_h exp(+i*h*omega_p*t)"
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
            let options = FloquetOrbitOptions {
                phase_count: source.phase_count,
                angular_frequency_rad_s: point.omega,
                autonomous: !source.driven,
                source_residual_tolerance: source.tolerance,
                rf_cos_a_per_m: source.rf_cos,
                rf_sin_a_per_m: source.rf_sin,
                hill_harmonics: stability.hill_harmonics,
                num_exponents: stability.num_exponents,
                goldstone_multiplier_tol: stability.goldstone_multiplier_tol,
            };
            let result = backend.solve_floquet_hill(&samples, &options, interrupt)?;
            if stopped() {
                break;
            }
            max_backward_error = max_backward_error.max(result.max_backward_error);
            let record = json!({
                "source_point_index": point.index,
                "source_point_certificate_sha256": point.digest,
                "source_phase_samples_sha256": orbit_digest,
                "source_relative_llg_residual": point.residual,
                "pump_angular_frequency_rad_s": point.omega,
                "modulation_q_rad_per_m": [0.0, 0.0, 0.0],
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

#[cfg(not(any(feature = "fem-gpu", feature = "fem-native")))]
pub fn run_planned_floquet_stability(
    _: &ProblemIR,
    _: &ExecutionPlanIR,
    _: &Path,
    _: &Path,
    _: Option<&AtomicBool>,
) -> Result<RunResult, RunError> {
    Err(RunError {
        message: "floquet_stability requires a native FEM CPU build with SLEPc".into(),
    })
}
