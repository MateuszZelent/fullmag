//! Execution and phase-resolved publication for the nonlinear LLG orbit study.

use crate::types::{RunError, RunResult};
use fullmag_ir::{ExecutionPlanIR, ProblemIR};
use std::path::Path;
use std::sync::atomic::AtomicBool;

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) fn run_nonlinear_dispersion(
    problem: &ProblemIR,
    plan: &ExecutionPlanIR,
    output_dir: &Path,
    interrupt: Option<&AtomicBool>,
) -> Result<RunResult, RunError> {
    use crate::native_fem::NativeFemBackend;
    use crate::types::RunStatus;
    use fullmag_ir::{BackendPlanIR, StudyIR, StudyKindIR};
    use serde_json::json;
    use std::sync::atomic::Ordering;

    let err = |message: String| RunError { message };
    let StudyIR::NonlinearDispersion { orbit, .. } = &problem.study else {
        return Err(err(
            "nonlinear FEM orbit needs a nonlinear_dispersion study".into(),
        ));
    };
    orbit.validate().map_err(|errors| err(errors.join("\n")))?;
    if let BackendPlanIR::FemWaveguideOrbit(waveguide) = &plan.backend_plan {
        return run_waveguide_dispersion(problem, waveguide, orbit, output_dir, interrupt);
    }
    let BackendPlanIR::Fem(fem) = &plan.backend_plan else {
        return Err(err(
            "nonlinear_dispersion requires the native FEM orbit plan".into(),
        ));
    };
    if fem.time_stage.study_kind != StudyKindIR::NonlinearDispersion {
        return Err(err(
            "nonlinear_dispersion problem and resolved plan disagree".into(),
        ));
    }
    let requested = crate::solver_runtime::selection::nonlinear_fem_device_request(problem)?;
    let gpu_requested = matches!(requested.as_str(), "gpu" | "cuda");
    if gpu_requested
        && (!matches!(
            fullmag_ir::nonlinear_fem_gpu_stage(&problem.study),
            Some(
                fullmag_ir::NonlinearFemGpuStage::ConservativeOrbit2A
                    | fullmag_ir::NonlinearFemGpuStage::DrivenOrbit2B
                    | fullmag_ir::NonlinearFemGpuStage::AutoOscillator2C
            )
        ) || crate::solver_runtime::selection::runtime_precision(problem) != "double"
            || !crate::solver_runtime::selection::runtime_execution_mode_is_strict(problem)
            || problem.backend_policy.execution_precision != fullmag_ir::ExecutionPrecision::Double)
    {
        return Err(err(
            "forced FEM GPU supports strict FP64 finite conservative 2A, driven 2B, or autonomous 2C HBM_S2 only; fallback=none"
                .into(),
        ));
    }
    if !gpu_requested && !matches!(requested.as_str(), "auto" | "cpu") {
        return Err(err(format!(
            "unsupported FEM nonlinear orbit device '{requested}'"
        )));
    }
    let requested_device = if gpu_requested {
        "gpu"
    } else {
        requested.as_str()
    };
    let resolved_device = if gpu_requested { "gpu" } else { "cpu" };
    let mut fem = crate::dispatch::normalized_fem_plan_for_runtime(fem)?;
    if gpu_requested {
        fem = crate::native_fem::fem_plan_for_engine_session(
            crate::dispatch::FemEngine::NativeGpu,
            &fem,
        )?;
    } else {
        // Preserve the established CPU plan shape, including excluding any
        // launcher GPU ordinal from the resolved CPU artifact provenance.
        fem.mfem_device_string = Some("cpu".into());
        fem.gpu_device_index = None;
    }
    let mut backend = NativeFemBackend::create_for_coupled_spectral(&fem)?;
    let reference = backend.copy_field(
        fullmag_fem_sys::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_M,
        fem.mesh.nodes.len(),
    )?;
    if let Some(auto) = orbit.auto_oscillator.as_deref() {
        return crate::autonomous_orbit::run_autonomous_orbit(
            fem,
            orbit,
            auto,
            requested_device,
            &mut backend,
            reference,
            output_dir,
            interrupt,
        );
    }
    if let Some(drive) = orbit.driven_response.as_deref() {
        return crate::driven_frc::run_driven_frc(
            &fem,
            orbit,
            drive,
            requested_device,
            &mut backend,
            reference,
            output_dir,
            interrupt,
        );
    }
    let stop_requested = || interrupt.is_some_and(|flag| flag.load(Ordering::Relaxed));
    let cancelled = || RunResult {
        status: RunStatus::Cancelled,
        steps: Vec::new(),
        final_magnetization: reference.clone(),
        completion: None,
    };
    if stop_requested() {
        return Ok(cancelled());
    }
    let phase_count = orbit.output_phase_count as usize;
    let seed = cone_seed(&reference, orbit.seed_angle_rad, phase_count)?;
    backend.set_interrupt_signal(interrupt)?;
    let solved = backend.solve_conservative_orbit(&reference, &seed, orbit);
    backend.set_interrupt_signal(None)?;
    if stop_requested() {
        return Ok(cancelled());
    }
    let solved = solved?;
    drop(seed);
    let execution = solved
        .gpu_receipt
        .as_ref()
        .map(|receipt| {
            crate::native_fem::nonlinear_gpu_execution::execution_json(
                receipt,
                requested_device,
                "double",
                "strict",
                "mfem_cuda_conservative_orbit_hbm_v1",
                0,
            )
        })
        .transpose()?;
    let certificate = solved.certificate;
    let period_s = std::f64::consts::TAU / certificate.angular_frequency_rad_s;
    let mesh_sha256 = fullmag_ir::canonical_ir_json_sha256(
        &serde_json::to_value(&fem.mesh).map_err(|e| err(e.to_string()))?,
    )
    .map_err(|e| err(e.to_string()))?;
    let resolved_plan = serde_json::to_value(&fem).map_err(|error| err(error.to_string()))?;
    let physics_sha256 = fullmag_ir::canonical_ir_json_sha256(&resolved_plan)
        .map_err(|error| err(error.to_string()))?;
    let plan_descriptor = "resolved_fem_orbit_plan.json";
    let mut provenance = json!({
        "schema_version": "fullmag.nonlinear_spin_wave_orbit.v1",
        "method": "hbm_s2",
        "parameters": orbit,
        "wavevector_rad_per_m": [0.0, 0.0, 0.0],
        "mesh_name": fem.mesh_name,
        "resolved_mesh_sha256": mesh_sha256,
        "resolved_physics_sha256": physics_sha256,
        "resolved_plan_descriptor": plan_descriptor,
        "active_stage_id": fem.time_stage.active_stage_id,
        "node_count": reference.len(),
        "requested_device": requested_device,
        "resolved_device": resolved_device,
        "resolved_backend": "fem",
        "resolved_precision": "double",
        "angular_frequency_rad_s": certificate.angular_frequency_rad_s,
        "period_s": period_s,
        "action_j_s": certificate.action_j_s,
        "relative_llg_residual": certificate.relative_llg_residual,
        "projected_residual": certificate.projected_residual,
        "unfolding_parameter": certificate.unfolding_parameter,
        "phase_samples": certificate.phase_samples,
        "validation_samples": certificate.validation_samples,
        "output_phase_count": certificate.output_phase_count,
        "coordinate_mapping": "phase_rad = angular_frequency_rad_s * time_s",
        "magnetization_layout": "node-major, interleaved xyz"
    });
    if let Some(execution) = execution {
        provenance["execution"] = execution;
    }
    publish_orbit(
        output_dir,
        reference,
        solved.samples,
        phase_count,
        Some(period_s),
        certificate.relative_llg_residual,
        orbit.llg_residual_rtol,
        provenance,
        (plan_descriptor, resolved_plan),
        &[],
    )
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn run_waveguide_dispersion(
    problem: &ProblemIR,
    plan: &fullmag_ir::FemWaveguideOrbitPlanIR,
    orbit: &fullmag_ir::NonlinearOrbitParametersIR,
    output_dir: &Path,
    interrupt: Option<&AtomicBool>,
) -> Result<RunResult, RunError> {
    use serde_json::json;
    use sha2::{Digest, Sha256};

    let err = |message: String| RunError { message };
    let authored = orbit
        .waveguide
        .as_deref()
        .ok_or_else(|| err("tw_bloch_s2 has no authored waveguide".into()))?;
    let requested = crate::solver_runtime::selection::nonlinear_fem_device_request(problem)?;
    if !matches!(requested.as_str(), "auto" | "cpu") {
        return Err(err(format!(
            "tw_bloch_s2 requires FEM CPU, requested '{requested}'; fallback=none"
        )));
    }
    let seed = cone_seed(
        &plan.reference_m_xyz,
        orbit.seed_angle_rad,
        orbit.output_phase_count as usize,
    )?;
    let Some(solved) =
        crate::native_fem::waveguide_orbit::solve_waveguide_orbit(plan, orbit, &seed, interrupt)?
    else {
        return Ok(RunResult {
            status: crate::types::RunStatus::Cancelled,
            steps: Vec::new(),
            final_magnetization: plan.reference_m_xyz.clone(),
            completion: None,
        });
    };
    drop(seed);
    let certificate = solved.certificate;
    let geometry = json!({
        "schema_version": "fullmag.waveguide_orbit_section.v1",
        "frame": plan.frame,
        "nodes_uv_m": plan.nodes_uv_m,
        "triangles": plan.triangles,
        "magnetic_element_mask": plan.magnetic_element_mask,
        "outer_dirichlet_edges": plan.outer_dirichlet_edges
    });
    let mesh_sha256 =
        fullmag_ir::canonical_ir_json_sha256(&geometry).map_err(|error| err(error.to_string()))?;
    let resolved_plan = serde_json::to_value(plan).map_err(|error| err(error.to_string()))?;
    let physics_sha256 = fullmag_ir::canonical_ir_json_sha256(&resolved_plan)
        .map_err(|error| err(error.to_string()))?;
    let resolved_plan_bytes =
        serde_json::to_vec(&resolved_plan).map_err(|error| err(error.to_string()))?;
    let resolved_plan_sha256 = format!("{:x}", Sha256::digest(&resolved_plan_bytes));
    let period_s = std::f64::consts::TAU / certificate.angular_frequency_rad_s;
    let provenance = json!({
        "schema_version": "fullmag.nonlinear_spin_wave_orbit.v1",
        "method": "tw_bloch_s2",
        "active_stage_id": problem.problem_meta.runtime_metadata.get("active_stage_id")
            .or_else(|| problem.problem_meta.runtime_metadata.get("producer_stage_id")),
        "parameters": orbit,
        "wavevector_rad_per_m": authored.k_vector_rad_per_m,
        "signed_wave_number_rad_per_m": plan.wave_number_rad_per_m,
        "resolved_mesh_sha256": mesh_sha256,
        "resolved_physics_sha256": physics_sha256,
        "mesh_descriptor": "waveguide_section.json",
        "resolved_plan_descriptor": "resolved_fem_waveguide_orbit_plan.json",
        "resolved_plan_sha256": resolved_plan_sha256,
        "seed_angle_rad": orbit.seed_angle_rad,
        "frequency_seed_rad_s": orbit.frequency_seed_rad_s,
        "action_target_j_s_per_m": authored.action_target_j_s_per_m,
        "harmonics": orbit.harmonics,
        "node_count": plan.reference_m_xyz.len(),
        "requested_device": requested,
        "resolved_device": "cpu",
        "resolved_backend": "fem",
        "angular_frequency_rad_s": certificate.angular_frequency_rad_s,
        "period_s": period_s,
        "output_phase_count": certificate.output_phase_count,
        "action_j_s_per_m": certificate.action_j_s_per_m,
        "relative_llg_residual": certificate.relative_llg_residual,
        "projected_residual": certificate.projected_residual,
        "unfolding_parameter": certificate.unfolding_parameter,
        "phase_samples": certificate.phase_samples,
        "validation_samples": certificate.validation_samples,
        "output_phase_count": certificate.output_phase_count,
        "coordinate_mapping": "phase_rad = angular_frequency_rad_s * time_s - signed_wave_number_rad_per_m * dot(axis_unit, position_m - origin_m)",
        "magnetization_layout": "node-major, interleaved global xyz"
    });
    publish_orbit(
        output_dir,
        plan.reference_m_xyz.clone(),
        solved.samples,
        orbit.output_phase_count as usize,
        None,
        certificate.relative_llg_residual,
        orbit.llg_residual_rtol,
        provenance,
        ("waveguide_section.json", geometry),
        &[("resolved_fem_waveguide_orbit_plan.json", resolved_plan)],
    )
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn publish_orbit(
    output_dir: &Path,
    reference: Vec<[f64; 3]>,
    samples: Vec<[f64; 3]>,
    phase_count: usize,
    physical_time_period_s: Option<f64>,
    residual: f64,
    tolerance: f64,
    provenance: serde_json::Value,
    descriptor: (&str, serde_json::Value),
    additional_descriptors: &[(&str, serde_json::Value)],
) -> Result<RunResult, RunError> {
    use crate::autosave_storage::{
        AutosaveSampleKind, AutosaveTargetWriter, ContinuousIndexEntry, StageManifest,
        StageSampleCoordinate,
    };
    use crate::autosave_zarr::ZarrAutosaveWriter;
    use crate::types::RunStatus;
    use fullmag_ir::{AutosaveFormatIR, AutosaveLayoutIR, StageCompletionIR};
    let err = |message: String| RunError { message };
    validate_orbit_publication(
        &reference,
        &samples,
        phase_count,
        physical_time_period_s,
        residual,
        tolerance,
    )?;
    let completion = StageCompletionIR {
        status: "completed".into(),
        converged: true,
        reason: None,
        metric: None,
        metric_name: Some("relative_llg_residual".into()),
        metric_value: Some(residual),
        threshold: Some(tolerance),
    };
    let target = "nonlinear_orbit";
    // Each run owns its output directory. The store uses a fixed stage name
    // and carries the authored activation ID as provenance.
    let mut manifest = StageManifest {
        schema_version: "fullmag.stage_autosave.v1".into(),
        target: target.into(),
        stage_id: "orbit".into(),
        stage_index: 0,
        layout: AutosaveLayoutIR::Continuous,
        format: AutosaveFormatIR::Zarr,
        table_quantities: Vec::new(),
        field_quantities: vec!["m".into()],
        complete: false,
        table_sample_count: 0,
        field_sample_count: 0,
        provenance: Some(provenance),
        completion: None,
    };
    let mut writer = ZarrAutosaveWriter::new(output_dir);
    let store = writer.claim_new_store(target).map_err(err)?;
    writer.begin_stage(&manifest).map_err(err)?;
    for (descriptor_name, descriptor_value) in
        std::iter::once(&descriptor).chain(additional_descriptors.iter())
    {
        let descriptor_path = store.join(descriptor_name);
        let descriptor_bytes =
            serde_json::to_vec(descriptor_value).map_err(|error| err(error.to_string()))?;
        crate::autosave_zarr::write_bytes_atomic(&descriptor_path, &descriptor_bytes)
            .map_err(err)?;
    }
    for (p, frame) in samples.chunks_exact(reference.len()).enumerate() {
        let ordinal = p as u64;
        let entry = ContinuousIndexEntry {
            target_sample_index: ordinal,
            stage_index: 0,
            stage_id: manifest.stage_id.clone(),
            stage_sample_index: ordinal,
            sample_kind: AutosaveSampleKind::Field,
            coordinate: match physical_time_period_s {
                Some(period_s) => StageSampleCoordinate::PhysicalTime {
                    time_s: (p as f64 / phase_count as f64) * period_s,
                },
                None => StageSampleCoordinate::OrbitalPhase {
                    phase_rad: (p as f64 / phase_count as f64) * std::f64::consts::TAU,
                },
            },
            payload_ref: format!("stages/stage_0000_orbit/fields/m/{p}"),
        };
        writer
            .append_field_sample(&entry, "m", frame.as_flattened())
            .map_err(err)?;
    }
    manifest.complete = true;
    manifest.completion = Some(completion.clone());
    manifest.field_sample_count = phase_count as u64;
    writer.finish_stage(&manifest).map_err(err)?;

    Ok(RunResult {
        status: RunStatus::Completed,
        steps: Vec::new(),
        final_magnetization: reference,
        completion: Some(completion),
    })
}

/// Validate the samples as received, without normalizing away native errors.
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) fn unit_spin(m: &[f64]) -> bool {
    let &[x, y, z] = m else { return false };
    (x * x + y * y + z * z - 1.0).abs() <= 2.0e-8
}

#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
fn validate_orbit_publication(
    reference: &[[f64; 3]],
    samples: &[[f64; 3]],
    phase_count: usize,
    physical_time_period_s: Option<f64>,
    residual: f64,
    tolerance: f64,
) -> Result<(), RunError> {
    let error = |message: &str| RunError {
        message: message.to_string(),
    };
    let expected_samples = reference
        .len()
        .checked_mul(phase_count)
        .filter(|&count| count > 0)
        .ok_or_else(|| error("nonlinear_dispersion orbit dimensions are empty or overflow"))?;
    if samples.len() != expected_samples
        || reference.iter().flatten().any(|value| !value.is_finite())
        || samples.iter().flatten().any(|value| !value.is_finite())
    {
        return Err(error(
            "nonlinear_dispersion returned a non-finite or incomplete phase-resolved orbit",
        ));
    }
    if !(tolerance.is_finite()
        && tolerance > 0.0
        && residual.is_finite()
        && residual >= 0.0
        && residual <= tolerance)
    {
        return Err(error(
            "nonlinear_dispersion returned an invalid full-LLG residual certificate",
        ));
    }
    if physical_time_period_s.is_some_and(|period| !period.is_finite() || period <= 0.0) {
        return Err(error(
            "nonlinear_dispersion returned an invalid physical orbit period",
        ));
    }
    Ok(())
}

#[cfg(not(any(feature = "fem-gpu", feature = "fem-native")))]
pub(crate) fn run_nonlinear_dispersion(
    _: &ProblemIR,
    _: &ExecutionPlanIR,
    _: &Path,
    _: Option<&AtomicBool>,
) -> Result<RunResult, RunError> {
    Err(RunError {
        message: "nonlinear_dispersion requires a native FEM build with PETSc".into(),
    })
}

#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
pub(crate) fn cone_seed(
    reference: &[[f64; 3]],
    angle: f64,
    phase_count: usize,
) -> Result<Vec<[f64; 3]>, RunError> {
    let count = reference
        .len()
        .checked_mul(phase_count)
        .ok_or_else(|| RunError {
            message: "nonlinear_dispersion orbit seed dimensions overflow".into(),
        })?;
    if reference.is_empty() || phase_count == 0 {
        return Err(RunError {
            message: "nonlinear_dispersion requires a nonempty seed".into(),
        });
    }
    let mut seed = Vec::new();
    seed.try_reserve_exact(count).map_err(|error| RunError {
        message: error.to_string(),
    })?;
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let frames: Vec<_> = reference
        .iter()
        .map(|&m| {
            if m == [0.0; 3] {
                return ([0.0; 3], [0.0; 3]);
            }
            let axis = (0..3)
                .min_by(|&a, &b| m[a].abs().total_cmp(&m[b].abs()))
                .unwrap();
            let mut e1 = m.map(|v| -v * m[axis]);
            e1[axis] += 1.0;
            let norm = e1.iter().map(|v| v * v).sum::<f64>().sqrt();
            let e1 = e1.map(|v| v / norm);
            (e1, cross(m, e1))
        })
        .collect();
    let (sin_angle, cos_angle) = angle.sin_cos();
    for p in 0..phase_count {
        let (sin_phase, cos_phase) =
            (std::f64::consts::TAU * (p as f64 / phase_count as f64)).sin_cos();
        for (m, (e1, e2)) in reference.iter().zip(&frames) {
            seed.push(std::array::from_fn(|i| {
                cos_angle * m[i] + sin_angle * (cos_phase * e1[i] + sin_phase * e2[i])
            }));
        }
    }
    Ok(seed)
}

#[cfg(test)]
mod tests {
    use super::{cone_seed, validate_orbit_publication};

    #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
    #[test]
    fn conservative_publication_refuses_a_store_with_another_stage() {
        let root = tempfile::tempdir().unwrap();
        let store = root.path().join("nonlinear_orbit.zarr");
        std::fs::create_dir_all(store.join("stages/stage_0001_orbit")).unwrap();
        let plan = store.join("resolved_fem_orbit_plan.json");
        std::fs::write(&plan, b"previous run").unwrap();
        let result = super::publish_orbit(
            root.path(),
            vec![[0.0, 0.0, 1.0]],
            vec![[1.0, 0.0, 0.0], [-1.0, 0.0, 0.0]],
            2,
            Some(1.0),
            1.0e-9,
            1.0e-8,
            serde_json::json!({}),
            ("resolved_fem_orbit_plan.json", serde_json::json!({})),
            &[],
        );
        assert!(result.is_err());
        assert_eq!(std::fs::read(plan).unwrap(), b"previous run");
        assert!(!store.join("stages/stage_0000_orbit").exists());
    }

    #[test]
    fn publication_rejects_incomplete_or_nonfinite_orbit_payloads() {
        let reference = [[0.0, 0.0, 1.0], [0.0; 3]];
        let valid = [[1.0, 0.0, 0.0], [0.0; 3], [0.0, 1.0, 0.0], [0.0; 3]];
        assert!(
            validate_orbit_publication(&reference, &valid, 2, Some(1.0), 1.0e-9, 1.0e-8,).is_ok()
        );

        assert!(
            validate_orbit_publication(&reference, &valid[..2], 2, Some(1.0), 1.0e-9, 1.0e-8,)
                .is_err()
        );

        let mut nonfinite = valid;
        nonfinite[0][0] = f64::NAN;
        assert!(
            validate_orbit_publication(&reference, &nonfinite, 2, Some(1.0), 1.0e-9, 1.0e-8,)
                .is_err()
        );
    }

    #[test]
    fn publication_rejects_uncertified_residuals_and_periods() {
        let reference = [[0.0, 0.0, 1.0]];
        let samples = [[1.0, 0.0, 0.0]];
        assert!(
            validate_orbit_publication(&reference, &samples, 1, Some(1.0), 2.0e-8, 1.0e-8,)
                .is_err()
        );
        assert!(validate_orbit_publication(
            &reference,
            &samples,
            1,
            Some(f64::INFINITY),
            1.0e-9,
            1.0e-8,
        )
        .is_err());
    }

    #[test]
    fn seed_uses_positive_time_phase_and_preserves_inactive_nodes() {
        let seed = cone_seed(&[[0.0, 0.0, 1.0], [0.0; 3]], 0.7, 4).unwrap();
        assert_eq!(seed.len(), 8);
        for (i, phase) in [
            0.0_f64,
            std::f64::consts::FRAC_PI_2,
            std::f64::consts::PI,
            3.0 * std::f64::consts::FRAC_PI_2,
        ]
        .iter()
        .enumerate()
        {
            let expected = [
                0.7_f64.sin() * phase.cos(),
                0.7_f64.sin() * phase.sin(),
                0.7_f64.cos(),
            ];
            assert!(seed[2 * i]
                .iter()
                .zip(expected)
                .all(|(&a, b)| (a - b).abs() < 1e-14));
            assert_eq!(seed[2 * i + 1], [0.0; 3]);
        }
    }
}
