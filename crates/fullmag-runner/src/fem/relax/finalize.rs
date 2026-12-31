//! Native FEM relaxation finalization.
//!
//! The execution loops own stepping. This module owns the post-loop relaxation
//! closure: final stats, cached-preview flush, scheduled field snapshots,
//! provenance refresh, and stage-completion projection.

use fullmag_ir::FemPlanIR;

use crate::artifact_pipeline::{ArtifactRecorder, FieldSampleTargets};
use crate::dispatch::{
    apply_native_fem_gpu_demag_linear_solver_provenance, apply_native_fem_runtime_contract,
    fem_poisson_demag_provenance, FemEngine,
};
use crate::fem::execution_receipt::validate_strict_fem_gpu_execution_receipt;
use crate::native_fem::NativeFemBackend;
use crate::quantities::{active_fem_preview_quantities, field_materialization_quantity_ids};
use crate::relaxation::{resolve_stage_completion, RelaxationCompletionMetrics};
use crate::schedules::{same_time, OutputSchedule};
use crate::types::{
    FEM_LINEARIZATION_FIELD_ABSOLUTE_TOLERANCE_A_PER_M,
    FEM_LINEARIZATION_FIELD_RELATIVE_TOLERANCE,
    FEM_LINEARIZATION_PHI_ABSOLUTE_TOLERANCE_A,
    recomputed_fem_equilibrium_content_sha256, recomputed_fem_linearization_certificate_sha256,
    AuxiliaryArtifact, CertifiedFemEquilibriumFields, ExecutedRun, FieldSnapshot, LiveStepConsumer,
    RecomputedFemLinearizationCertificateV1, RunError, RunResult, RunStatus, StepStats, StepUpdate,
};

use super::preview::FemPreviewHandoff;
use super::scalars::ensure_fem_object_scalars;
use super::snapshots::copy_native_fem_field_snapshot;

#[derive(Debug, Clone)]
struct NativeEquilibriumEvaluation {
    magnetization: Vec<[f64; 3]>,
    fields: CertifiedFemEquilibriumFields,
    representation: fullmag_quantities::FemRepresentationReceipt,
}

#[cfg(test)]
mod tests {
    use super::{run_after_strict_receipt_gate, terminal_scheduled_field_actions};
    use crate::artifact_pipeline::ArtifactRecorder;
    use crate::types::{
        ExecutionProvenance, FemGpuExecutionClass, FemGpuExecutionReceipt, FieldSnapshot,
    };

    #[test]
    fn terminal_confirmation_preserves_the_accepted_minimizer_row() {
        use crate::types::StepStats;

        use crate::artifact_pipeline::ArtifactPipeline;
        use crate::artifacts::FieldArtifactContext;

        let output = tempfile::tempdir().unwrap();
        let context = FieldArtifactContext {
            snapshot_owner: None,
            problem_name: "confirmation".into(),
            ir_version: "v0".into(),
            source_hash: None,
            execution_mode: fullmag_ir::ExecutionMode::Strict,
            layout: serde_json::json!({"kind": "fem"}),
            magnetization_field_semantics: Ok(None),
            execution_resolution: None,
        };
        let mut pipeline = ArtifactPipeline::start(output.path().into(), context, 2).unwrap();
        for streaming in [false, true] {
            let mut recorder = if streaming {
                ArtifactRecorder::streaming(ExecutionProvenance::default(), pipeline.sender())
            } else {
                ArtifactRecorder::in_memory(ExecutionProvenance::default())
            };
            let accepted = StepStats { step: 1, max_dm_dt: 4.0, ..StepStats::default() };
            recorder.record_solver_step(&accepted);
            recorder.record_scalar(&accepted).unwrap();
            let mut rows = vec![accepted];
            let terminal = StepStats { step: 1, max_dm_dt: 0.0, ..StepStats::default() };
            let confirmation = super::record_terminal_observation(&mut recorder, &mut rows, terminal)
                .unwrap();
            assert_eq!(confirmation.is_some(), streaming);
            assert_eq!(rows.len(), if streaming { 1 } else { 2 });
            assert_eq!((rows[0].step, rows[0].max_dm_dt), (1, 4.0));
            let observed = confirmation.as_ref().unwrap_or_else(|| rows.last().unwrap());
            assert_eq!((observed.step, observed.max_dm_dt), (1, 0.0));
            let trace = recorder.take_solver_steps();
            assert_eq!(trace.len(), 1);
            assert_eq!((trace[0].step, trace[0].max_dm_dt), (1, 4.0));
        }
        assert_eq!(pipeline.finish().unwrap().scalar_rows_written, 1);
    }

    #[test]
    fn terminal_fields_follow_the_accepted_state_when_physical_time_does_not_advance() {
        let mut recorder = ArtifactRecorder::in_memory(ExecutionProvenance::default());
        let displacement = |step: u64| FieldSnapshot {
            name: "u".into(),
            step,
            time: 0.0,
            solver_dt: 0.0,
            component_count: 3,
            component_order: "xyz".into(),
            location: "node".into(),
            scope: "mech_submesh".into(),
            revision: step + 1,
            values: vec![step as f64, 0.0, 0.0],
        };
        recorder.record_field_snapshot(displacement(0)).unwrap();
        assert_eq!(recorder.last_field_sample("u"), None);
        recorder.track_fem_field_samples(["u", "u"]);
        recorder.record_field_snapshot(displacement(0)).unwrap();
        let last = recorder.last_field_sample("u");
        assert_eq!(terminal_scheduled_field_actions("u", last, 0, 0.0, true), (false, false));
        assert_eq!(terminal_scheduled_field_actions("u", last, 7, 0.0, true), (true, false));
        recorder.record_field_snapshot(displacement(7)).unwrap();
        let last = recorder.last_field_sample("u");
        assert_eq!(terminal_scheduled_field_actions("u", last, 7, 0.0, true), (false, false));
        assert_eq!(terminal_scheduled_field_actions("m", None, 7, 0.0, false), (true, false));
        assert_eq!(terminal_scheduled_field_actions("H_demag", last, 7, 0.0, true), (false, true));
        assert_eq!(terminal_scheduled_field_actions("demag_phi", None, 7, 0.0, true), (true, true));
        recorder.track_fem_field_samples(["u"]);
        assert_eq!(recorder.last_field_sample("u"), None);
    }

    #[test]
    fn invalid_strict_receipt_executes_zero_terminal_success_side_effects() {
        let receipt = FemGpuExecutionReceipt {
            requested: "strict_device".into(),
            resolved: "device_resident".into(),
            executed: "cuda_fem".into(),
            execution_class: FemGpuExecutionClass::DeviceResident,
            device_ordinal: 0,
            precision: "double".into(),
            integrator: "heun".into(),
            required_operator_mask: 0x3ff,
            resolved_device_operator_mask: 0x3ff,
            resolved_host_operator_mask: 0,
            resolved_unknown_operator_mask: 0,
            executed_device_operator_mask: 0x3ff,
            executed_host_operator_mask: 1,
            executed_unknown_operator_mask: 0,
            fallback_count: 0,
            accepted_step_count: 1,
            rejected_attempt_count: 0,
            failed_attempt_count: 0,
            hot_loop_compute_h2d_bytes: 0,
            hot_loop_compute_d2h_bytes: 0,
            hot_loop_compute_host_sync_count: 0,
            cuda_wait_mode: None,
            accounting_valid: true,
        };
        let mut terminal_side_effects = 0;
        let result = run_after_strict_receipt_gate(&receipt, "strict_device", || {
            terminal_side_effects += 1;
        });
        assert!(result.is_err());
        assert_eq!(terminal_side_effects, 0);
    }

    #[test]
    fn native_fem_accepted_steps_reach_the_diagnostic_trace_boundary() {
        let direct = include_str!("direct_minimizer.rs");
        let llg = include_str!("llg_overdamped.rs");
        let finalize = include_str!("finalize.rs");

        assert!(direct.contains("artifacts.record_solver_step(&accepted_stats);"));
        assert!(llg.contains("artifacts.record_fem_step(stats, steps)?;"));
        assert!(finalize.contains("artifacts.take_solver_steps()"));
        assert!(finalize.contains("solver_diagnostic_trace_artifact(diagnostic_steps)"));
    }
}

fn run_after_strict_receipt_gate<T>(
    receipt: &crate::types::FemGpuExecutionReceipt,
    request: &str,
    success: impl FnOnce() -> T,
) -> Result<T, RunError> {
    if request == "strict_device" {
        validate_strict_fem_gpu_execution_receipt(receipt).map_err(|error| RunError {
            message: format!(
                "strict native FEM GPU execution receipt rejected: {}",
                error.token()
            ),
        })?;
    }
    Ok(success())
}

pub(crate) struct NativeFemRelaxationFinalization {
    pub(crate) latest_stats: Option<StepStats>,
    pub(crate) terminal_stats: Option<StepStats>,
    pub(crate) backend_completion: Option<fullmag_ir::StageCompletionIR>,
    pub(crate) cancelled: bool,
    pub(crate) paused: bool,
    pub(crate) preview_handoff: FemPreviewHandoff,
    pub(crate) fem_gpu_receipt_request: Option<String>,
}

fn record_terminal_observation(
    artifacts: &mut ArtifactRecorder,
    steps: &mut Vec<StepStats>,
    terminal: StepStats,
) -> Result<Option<StepStats>, RunError> {
    if artifacts.is_streaming() && steps.last().is_some_and(|row| row.step == terminal.step) {
        // The initial or accepted state is already in both output traces.
        // Retain the new diagnostics separately from the sampled state.
        return Ok(Some(terminal));
    }
    // A standalone probe has no prior sample. In-memory consumers such as
    // hysteresis read the confirmed torque and energy from the final row.
    artifacts.record_scalar(&terminal)?;
    steps.push(terminal);
    Ok(None)
}

fn terminal_scheduled_field_actions(
    name: &str,
    last_sample: Option<(u64, f64)>,
    final_step: u64,
    final_time: f64,
    streaming: bool,
) -> (bool, bool) {
    // Direct minimizers publish successive accepted states at the same physical time.
    let sampled = last_sample
        .is_some_and(|(step, time)| step == final_step && same_time(time, final_time));
    let diagnostic_copy = streaming && matches!(name, "H_demag" | "demag_phi");
    (!sampled, diagnostic_copy)
}

fn copy_native_equilibrium_evaluation(
    backend: &NativeFemBackend,
    node_count: usize,
    plan: &FemPlanIR,
) -> Result<NativeEquilibriumEvaluation, RunError> {
    let phi_a = if plan.enable_demag {
        backend.copy_demag_phi(node_count)?
    } else {
        vec![0.0; node_count]
    };
    let h_ex = backend.copy_linearization_field(
        fullmag_fem_sys::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_EX,
        node_count,
    )?;
    let h_demag = backend.copy_linearization_field(
        fullmag_fem_sys::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_DEMAG,
        node_count,
    )?;
    let h_ext = backend.copy_linearization_field(
        fullmag_fem_sys::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_EXT,
        node_count,
    )?;
    let h_eff = backend.copy_linearization_field(
        fullmag_fem_sys::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_EFF,
        node_count,
    )?;
    let h_anisotropy = if CertifiedFemEquilibriumFields::material_has_uniaxial_observable(
        &plan.material,
    ) {
        Some(backend.copy_linearization_field(
            fullmag_fem_sys::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_ANI,
            node_count,
        )?)
    } else {
        None
    };
    let h_cubic_anisotropy = if CertifiedFemEquilibriumFields::material_has_cubic_observable(
        &plan.material,
    ) {
        Some(backend.copy_linearization_field(
            fullmag_fem_sys::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_ANI_CUBIC,
            node_count,
        )?)
    } else {
        None
    };
    let h_dmi = if CertifiedFemEquilibriumFields::plan_has_interfacial_dmi_observable(
        plan.interfacial_dmi,
        plan.dind_field.as_deref(),
        &plan.material,
    ) {
        Some(backend.copy_linearization_field(
            fullmag_fem_sys::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_DMI,
            node_count,
        )?)
    } else {
        None
    };
    let h_bulk_dmi = if CertifiedFemEquilibriumFields::plan_has_bulk_dmi_observable(
        plan.bulk_dmi,
        plan.dbulk_field.as_deref(),
        &plan.material,
    ) {
        Some(backend.copy_linearization_field(
            fullmag_fem_sys::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_DMI_BULK,
            node_count,
        )?)
    } else {
        None
    };
    let has_mtj_surface = crate::types::plan_has_mtj_surface_terms(plan.mtj_interfaces.as_ref());
    let h_mtj = if has_mtj_surface {
        let mut computed = Vec::with_capacity(node_count);
        for node in 0..node_count {
            let mut row = [0.0; 3];
            for c in 0..3 {
                let ani = h_anisotropy.as_ref().map_or(0.0, |a| a[node][c]);
                let cubic = h_cubic_anisotropy.as_ref().map_or(0.0, |a| a[node][c]);
                let dmi = h_dmi.as_ref().map_or(0.0, |a| a[node][c]);
                let bdmi = h_bulk_dmi.as_ref().map_or(0.0, |a| a[node][c]);
                row[c] = h_eff[node][c]
                    - ((((h_ex[node][c] + h_demag[node][c]) + ani) + h_ext[node][c])
                        + cubic
                        + dmi
                        + bdmi);
            }
            computed.push(row);
        }
        Some(computed)
    } else {
        None
    };
    let fields = CertifiedFemEquilibriumFields::from_all_component_fields(
        h_ex,
        h_demag,
        h_ext,
        h_anisotropy,
        h_mtj,
        h_cubic_anisotropy,
        h_dmi,
        h_bulk_dmi,
        h_eff,
        phi_a,
    )?;
    Ok(NativeEquilibriumEvaluation {
        magnetization: copy_native_fem_field_snapshot(backend, "m", node_count)?,
        fields,
        representation: backend.representation_receipt()?,
    })
}

fn max_vector_difference(left: &[[f64; 3]], right: &[[f64; 3]]) -> Option<f64> {
    (left.len() == right.len()).then(|| {
        left.iter()
            .zip(right)
            .flat_map(|(left, right)| left.iter().zip(right))
            .map(|(left, right)| (left - right).abs())
            .fold(0.0_f64, f64::max)
    })
}

fn max_scalar_difference(left: &[f64], right: &[f64]) -> Option<f64> {
    (left.len() == right.len()).then(|| {
        left.iter()
            .zip(right)
            .map(|(left, right)| (left - right).abs())
            .fold(0.0_f64, f64::max)
    })
}

fn max_vector_amplitude(values: &[[f64; 3]]) -> f64 {
    values
        .iter()
        .flatten()
        .map(|value| value.abs())
        .fold(0.0_f64, f64::max)
}

fn max_scalar_amplitude(values: &[f64]) -> f64 {
    values
        .iter()
        .map(|value| value.abs())
        .fold(0.0_f64, f64::max)
}

fn certify_native_linearization_recompute(
    source_plan: &FemPlanIR,
    plan: &FemPlanIR,
    accepted: &NativeEquilibriumEvaluation,
    recomputed: &NativeEquilibriumEvaluation,
) -> Result<RecomputedFemLinearizationCertificateV1, RunError> {
    let equilibrium_content_sha256 =
        recomputed_fem_equilibrium_content_sha256(&accepted.magnetization);
    let recomputed_equilibrium_content_sha256 =
        recomputed_fem_equilibrium_content_sha256(&recomputed.magnetization);
    if equilibrium_content_sha256 != recomputed_equilibrium_content_sha256 {
        return Err(RunError {
            message: "native_linearization_recompute_m0_changed_during_refresh".to_string(),
        });
    }

    crate::fem::eigen_equilibrium_contract::validate_certified_equilibrium_fields(
        &accepted.fields, accepted.magnetization.len())?;
    crate::fem::eigen_equilibrium_contract::validate_certified_equilibrium_fields(
        &recomputed.fields, recomputed.magnetization.len())?;
    let has_mtj_surface = crate::types::plan_has_mtj_surface_terms(plan.mtj_interfaces.as_ref());
    let has_uniaxial =
        CertifiedFemEquilibriumFields::material_has_uniaxial_observable(&plan.material);
    let has_cubic = CertifiedFemEquilibriumFields::material_has_cubic_observable(&plan.material);
    let has_interfacial_dmi = CertifiedFemEquilibriumFields::plan_has_interfacial_dmi_observable(
        plan.interfacial_dmi,
        plan.dind_field.as_deref(),
        &plan.material,
    );
    let has_bulk_dmi = CertifiedFemEquilibriumFields::plan_has_bulk_dmi_observable(
        plan.bulk_dmi,
        plan.dbulk_field.as_deref(),
        &plan.material,
    );
    if accepted.fields.schema_version != recomputed.fields.schema_version
        || accepted.fields.h_anisotropy_a_per_m.is_some() != has_uniaxial
        || recomputed.fields.h_anisotropy_a_per_m.is_some() != has_uniaxial
        || accepted.fields.h_mtj_a_per_m.is_some() != has_mtj_surface
        || recomputed.fields.h_mtj_a_per_m.is_some() != has_mtj_surface
        || accepted.fields.h_cubic_anisotropy_a_per_m.is_some() != has_cubic
        || recomputed.fields.h_cubic_anisotropy_a_per_m.is_some() != has_cubic
        || accepted.fields.h_dmi_a_per_m.is_some() != has_interfacial_dmi
        || recomputed.fields.h_dmi_a_per_m.is_some() != has_interfacial_dmi
        || accepted.fields.h_bulk_dmi_a_per_m.is_some() != has_bulk_dmi
        || recomputed.fields.h_bulk_dmi_a_per_m.is_some() != has_bulk_dmi
    {
        return Err(RunError { message: "native_linearization_recompute_anisotropy_schema_mismatch".to_string() });
    }
    let mut compared = vec![
        (
            "h_ex0",
            max_vector_difference(
                &accepted.fields.h_ex_a_per_m,
                &recomputed.fields.h_ex_a_per_m,
            ),
            max_vector_amplitude(&accepted.fields.h_ex_a_per_m)
                .max(max_vector_amplitude(&recomputed.fields.h_ex_a_per_m)),
        ),
        (
            "h_demag0",
            max_vector_difference(
                &accepted.fields.h_demag_a_per_m,
                &recomputed.fields.h_demag_a_per_m,
            ),
            max_vector_amplitude(&accepted.fields.h_demag_a_per_m)
                .max(max_vector_amplitude(&recomputed.fields.h_demag_a_per_m)),
        ),
        (
            "h_ext0",
            max_vector_difference(
                &accepted.fields.h_ext_a_per_m,
                &recomputed.fields.h_ext_a_per_m,
            ),
            max_vector_amplitude(&accepted.fields.h_ext_a_per_m)
                .max(max_vector_amplitude(&recomputed.fields.h_ext_a_per_m)),
        ),
        (
            "h_eff0",
            max_vector_difference(
                &accepted.fields.h_eff_a_per_m,
                &recomputed.fields.h_eff_a_per_m,
            ),
            max_vector_amplitude(&accepted.fields.h_eff_a_per_m)
                .max(max_vector_amplitude(&recomputed.fields.h_eff_a_per_m)),
        ),
    ];
    let mut max_h_anisotropy_difference_a_per_m = None;
    if let (Some(accepted_anisotropy), Some(recomputed_anisotropy)) =
        (&accepted.fields.h_anisotropy_a_per_m, &recomputed.fields.h_anisotropy_a_per_m)
    {
        let diff = max_vector_difference(accepted_anisotropy, recomputed_anisotropy);
        max_h_anisotropy_difference_a_per_m = Some(diff.unwrap_or(f64::INFINITY));
        compared.push((
            "h_anisotropy0",
            diff,
            max_vector_amplitude(accepted_anisotropy).max(max_vector_amplitude(recomputed_anisotropy)),
        ));
    }
    for (label, accepted_opt, recomputed_opt) in [
        (
            "h_cubic_anisotropy0",
            &accepted.fields.h_cubic_anisotropy_a_per_m,
            &recomputed.fields.h_cubic_anisotropy_a_per_m,
        ),
        ("h_dmi0", &accepted.fields.h_dmi_a_per_m, &recomputed.fields.h_dmi_a_per_m),
        (
            "h_bulk_dmi0",
            &accepted.fields.h_bulk_dmi_a_per_m,
            &recomputed.fields.h_bulk_dmi_a_per_m,
        ),
    ] {
        if let (Some(accepted_field), Some(recomputed_field)) = (accepted_opt, recomputed_opt) {
            compared.push((
                label,
                max_vector_difference(accepted_field, recomputed_field),
                max_vector_amplitude(accepted_field).max(max_vector_amplitude(recomputed_field)),
            ));
        }
    }
    let mut mtj_diff: Option<f64> = None;
    if let (Some(accepted_mtj), Some(recomputed_mtj)) =
        (&accepted.fields.h_mtj_a_per_m, &recomputed.fields.h_mtj_a_per_m)
    {
        let diff = max_vector_difference(accepted_mtj, recomputed_mtj);
        mtj_diff = diff;
        compared.push(("h_mtj0", diff,
            max_vector_amplitude(accepted_mtj).max(max_vector_amplitude(recomputed_mtj))));
    }
    for (label, difference, scale) in compared.iter().copied() {
        let difference = difference.ok_or_else(|| RunError {
            message: format!("native_linearization_recompute_{label}_shape_mismatch"),
        })?;
        let tolerance = FEM_LINEARIZATION_FIELD_ABSOLUTE_TOLERANCE_A_PER_M
            + FEM_LINEARIZATION_FIELD_RELATIVE_TOLERANCE * scale.max(1.0);
        if !difference.is_finite() || difference > tolerance {
            return Err(RunError {
                message: format!(
                    "native_linearization_recompute_{label}_mismatch: maximum difference {difference:.3e} exceeds {tolerance:.3e} A/m"
                ),
            });
        }
    }
    let max_phi_difference_a =
        max_scalar_difference(&accepted.fields.phi_a, &recomputed.fields.phi_a).ok_or_else(
            || RunError {
                message: "native_linearization_recompute_phi0_shape_mismatch".to_string(),
            },
        )?;
    let phi_tolerance = FEM_LINEARIZATION_PHI_ABSOLUTE_TOLERANCE_A
        + FEM_LINEARIZATION_FIELD_RELATIVE_TOLERANCE
            * max_scalar_amplitude(&accepted.fields.phi_a)
                .max(max_scalar_amplitude(&recomputed.fields.phi_a))
                .max(1.0);
    if !max_phi_difference_a.is_finite() || max_phi_difference_a > phi_tolerance {
        return Err(RunError {
            message: format!(
                "native_linearization_recompute_phi0_mismatch: maximum difference {max_phi_difference_a:.3e} exceeds {phi_tolerance:.3e} A"
            ),
        });
    }

    let mesh_topology_sha256 =
        crate::fem::eigen_equilibrium_contract::certified_source_mesh_topology_sha256(
            source_plan, plan,
        )?;
    let identity =
        crate::fem::equilibrium_identity::EquilibriumIdentitySignaturesV1::from_relax_plan(plan)?;
    let (schema_version, recompute_provider) = if has_mtj_surface {
        ("RecomputedFemLinearizationCertificate.v3", "native_fem_final_state_refresh.v3")
    } else if has_uniaxial {
        ("RecomputedFemLinearizationCertificate.v2", "native_fem_final_state_refresh.v2")
    } else {
        ("RecomputedFemLinearizationCertificate.v1", "native_fem_final_state_refresh.v1")
    };
    let mut certificate = RecomputedFemLinearizationCertificateV1 {
        schema_version: schema_version.to_string(),
        status: "matched".to_string(),
        recompute_provider: recompute_provider.to_string(),
        node_count: accepted.magnetization.len(),
        equilibrium_content_sha256,
        // The runtime plan may normalize element markers before native
        // allocation. The stage mesh identity is computed from the immutable
        // authoring payload before that normalization and is also what the
        // orchestrator persists and hands to the following eigen stage.
        mesh_topology_sha256,
        equilibrium_material_signature: identity.equilibrium_material_signature,
        equilibrium_static_physics_signature: identity.equilibrium_static_physics_signature,
        equilibrium_boundary_signature: identity.equilibrium_boundary_signature,
        accepted_fields_content_sha256: accepted.fields.content_sha256.clone(),
        recomputed_fields_content_sha256: recomputed.fields.content_sha256.clone(),
        max_h_ex_difference_a_per_m: compared[0].1.unwrap_or(f64::INFINITY),
        max_h_demag_difference_a_per_m: compared[1].1.unwrap_or(f64::INFINITY),
        max_h_ext_difference_a_per_m: compared[2].1.unwrap_or(f64::INFINITY),
        max_h_anisotropy_difference_a_per_m,
        max_h_mtj_difference_a_per_m: if has_mtj_surface {
            Some(mtj_diff.unwrap_or(f64::INFINITY))
        } else {
            None
        },
        max_h_eff_difference_a_per_m: compared[3].1.unwrap_or(f64::INFINITY),
        max_phi_difference_a,
        field_absolute_tolerance_a_per_m: FEM_LINEARIZATION_FIELD_ABSOLUTE_TOLERANCE_A_PER_M,
        field_relative_tolerance: FEM_LINEARIZATION_FIELD_RELATIVE_TOLERANCE,
        phi_absolute_tolerance_a: FEM_LINEARIZATION_PHI_ABSOLUTE_TOLERANCE_A,
        content_sha256: String::new(),
    };
    certificate.content_sha256 = recomputed_fem_linearization_certificate_sha256(&certificate)?;
    Ok(certificate)
}

/// Bind a nonmodal endpoint to the accepted scalar row used by the artifact writer.
pub(crate) fn certification_unavailable_artifact(
    reason: Option<&str>,
    endpoint: &StepStats,
) -> Result<AuxiliaryArtifact, RunError> {
    Ok(AuxiliaryArtifact {
        relative_path: "equilibrium/certification_unavailable.v1.json".into(),
        bytes: serde_json::to_vec(&serde_json::json!({
            "schema_version": "fullmag.fem_equilibrium_certification_unavailable.v1",
            "reason": reason,
            "accepted_step": endpoint.step,
            "time_seconds": endpoint.time,
            "state_role": "time_domain_observation_only",
        }))
        .map_err(|error| RunError {
            message: format!("encode FEM certification availability: {error}"),
        })?,
    })
}

pub(crate) fn finalize_native_fem_relaxation(
    backend: &mut NativeFemBackend,
    engine: FemEngine,
    source_plan: &FemPlanIR,
    plan: &FemPlanIR,
    fem_mesh_generation_id: &Option<String>,
    node_count: usize,
    initial_magnetization: Vec<[f64; 3]>,
    field_schedules: Vec<OutputSchedule>,
    live: Option<&mut LiveStepConsumer<'_>>,
    artifacts: ArtifactRecorder,
    steps: Vec<StepStats>,
    finalization: NativeFemRelaxationFinalization,
) -> Result<ExecutedRun, RunError> {
    finalize_native_fem_relaxation_with_vortex(
        backend,
        engine,
        source_plan,
        plan,
        fem_mesh_generation_id,
        node_count,
        initial_magnetization,
        field_schedules,
        live,
        artifacts,
        steps,
        finalization,
        None,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn finalize_native_fem_relaxation_with_vortex(
    backend: &mut NativeFemBackend,
    engine: FemEngine,
    source_plan: &FemPlanIR,
    plan: &FemPlanIR,
    fem_mesh_generation_id: &Option<String>,
    node_count: usize,
    initial_magnetization: Vec<[f64; 3]>,
    field_schedules: Vec<OutputSchedule>,
    live: Option<&mut LiveStepConsumer<'_>>,
    artifacts: ArtifactRecorder,
    steps: Vec<StepStats>,
    finalization: NativeFemRelaxationFinalization,
    vortex_terminal: Option<&crate::native_fem::mtj_transport::NativeFemVortexTrackerContext>,
    vortex_during_run: bool,
) -> Result<ExecutedRun, RunError> {
    finalize_native_fem_relaxation_with_vortex_and_options(
        backend,
        engine,
        source_plan,
        plan,
        fem_mesh_generation_id,
        node_count,
        initial_magnetization,
        field_schedules,
        live,
        artifacts,
        steps,
        finalization,
        vortex_terminal,
        vortex_during_run,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn finalize_native_fem_relaxation_with_vortex_and_options(
    backend: &mut NativeFemBackend,
    engine: FemEngine,
    source_plan: &FemPlanIR,
    plan: &FemPlanIR,
    fem_mesh_generation_id: &Option<String>,
    node_count: usize,
    initial_magnetization: Vec<[f64; 3]>,
    mut field_schedules: Vec<OutputSchedule>,
    mut live: Option<&mut LiveStepConsumer<'_>>,
    artifacts: ArtifactRecorder,
    mut steps: Vec<StepStats>,
    finalization: NativeFemRelaxationFinalization,
    vortex_terminal: Option<&crate::native_fem::mtj_transport::NativeFemVortexTrackerContext>,
    vortex_during_run: bool,
    skip_m_download: bool,
) -> Result<ExecutedRun, RunError> {
    // Modal certification covers a narrower static physics contract than
    // time-domain execution. Keep that gate on the certificate itself; a
    // legal driven/current/thermal run must still publish its accepted state.
    let certification_unavailable = if skip_m_download {
        Some("device-resident hysteresis supervisor candidate solve".into())
    } else {
        crate::validate_fem_relaxation_producer_source_scope(plan)
            .err().map(|error| error.message)
    };
    let mut artifacts = artifacts;
    let mut final_stats = finalization.latest_stats.unwrap_or(StepStats {
        step: 0,
        time: 0.0,
        dt: 0.0,
        e_ex: 0.0,
        e_demag: 0.0,
        e_ext: 0.0,
        e_ani: 0.0,
        e_total: 0.0,
        max_dm_dt: 0.0,
        max_h_eff: 0.0,
        max_h_demag: 0.0,
        wall_time_ns: 0,
        ..StepStats::default()
    });
    // Construct the one final provenance value before any terminal success
    // side effect. The same value is published to open stores and returned in
    // ExecutedRun. Cumulative CPU transfer diagnostics are read again after
    // final field refreshes, without changing this scientific state identity.
    let mut final_provenance = artifacts.provenance_snapshot();
    final_provenance.fem_poisson_demag = fem_poisson_demag_provenance(plan, Some(&final_stats));
    if plan.demag_realization == Some(fullmag_ir::ResolvedFemDemagIR::FredkinKoehler) {
        final_provenance.fem_bem_demag = backend
            .demag_fem_bem_provenance()?
            .map(|value| value.into_provenance());
    }
    let gpu_demag_provenance = backend.gpu_demag_linear_solver_provenance()?;
    apply_native_fem_gpu_demag_linear_solver_provenance(
        &mut final_provenance,
        Some(gpu_demag_provenance.requested_strategy),
        gpu_demag_provenance.resolved_linear_solver,
        gpu_demag_provenance.fallback_reason,
    );
    if engine == FemEngine::NativeGpu
        && plan.relaxation.as_ref().is_some_and(|control| {
            control.algorithm == fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb
        })
    {
        let bb_status = backend.gpu_bb_preconditioner_status()?;
        crate::relaxation::apply_native_fem_gpu_bb_preconditioner_runtime_provenance(
            &mut final_provenance,
            Some(bb_status.requested_policy),
            bb_status.resolved_enabled,
            &bb_status.solver_kind,
            &bb_status.preconditioner_kind,
            bb_status.fallback_reason.as_deref(),
        );
    }
    let gpu_state_info = backend.gpu_state_info()?;
    let gpu_rk_plan_info = backend.gpu_rk_plan_info()?;
    apply_native_fem_runtime_contract(
        &mut final_provenance,
        plan,
        Some(&final_stats),
        Some(&gpu_state_info),
        Some(&gpu_rk_plan_info),
    );
    if engine == FemEngine::NativeGpu {
        if let Some(receipt_request) = finalization.fem_gpu_receipt_request.as_deref() {
            let native_receipt = backend.gpu_execution_receipt()?;
            let cuda_wait_mode = backend.cuda_wait_mode_provenance()?;
            if plan.relaxation.as_ref().is_some_and(|control| {
                super::algorithm::is_direct_minimizer(control.algorithm)
            }) {
                let mut receipt = native_receipt.into_minimizer_provenance(receipt_request)?;
                receipt.accounting.cuda_wait_mode = Some(cuda_wait_mode);
                if receipt_request == "strict_device" {
                    let initial_torque_convergence = final_stats.step == 0
                        && finalization.terminal_stats.as_ref().is_some_and(|stats| stats.step == 0)
                        && finalization.backend_completion.as_ref().is_some_and(|completion| {
                            completion.status == "completed"
                                && completion.converged
                                && completion.reason == Some(fullmag_ir::StageStopReason::Torque)
                                && completion.metric == Some(fullmag_ir::StageMetricKind::MaxTorqueApm)
                                && completion.metric_value.zip(completion.threshold).is_some_and(
                                    |(value, threshold)| value.is_finite()
                                        && threshold.is_finite()
                                        && value <= threshold,
                                )
                        });
                    let validation = if initial_torque_convergence {
                        receipt.validate_strict_initial_equilibrium()
                    } else {
                        receipt.validate_strict_device()
                    };
                    validation.map_err(|error| RunError {
                        message: format!("strict native FEM GPU minimizer receipt rejected: {error}"),
                    })?;
                }
                final_provenance.fem_gpu_minimizer_execution_receipt = Some(receipt);
            } else if let Some(probe) = plan.time_stage.static_field_probe {
                let mut receipt = native_receipt.into_static_probe_provenance(
                    receipt_request, probe.quantity,
                )?;
                receipt.cuda_wait_mode = Some(cuda_wait_mode);
                final_provenance.fem_gpu_execution_receipt = Some(receipt);
            } else {
                let mut receipt = native_receipt.into_provenance(receipt_request);
                receipt.cuda_wait_mode = Some(cuda_wait_mode);
                run_after_strict_receipt_gate(&receipt, receipt_request, || {
                    final_provenance.fem_gpu_execution_receipt = Some(receipt.clone())
                })?;
            }
        }
    }
    artifacts.replace_provenance_synchronously(final_provenance.clone())?;
    let mut confirmation = None;
    if let Some(mut terminal_stats) = finalization.terminal_stats {
        ensure_fem_object_scalars(&mut terminal_stats, plan);
        if terminal_stats.vortex_core.is_none() {
            if let Some(tracker) = vortex_terminal.filter(|_| vortex_during_run) {
                terminal_stats.vortex_core = backend.evaluate_vortex_core(plan, tracker)?;
            }
        }
        confirmation = record_terminal_observation(&mut artifacts, &mut steps, terminal_stats)?;
    }
    ensure_fem_object_scalars(&mut final_stats, plan);
    let finalization_start = std::time::Instant::now();
    let mut finalization_field_copy_wall_time_ns = 0_u64;
    let mut finalization_field_copy_bytes = 0_u64;
    let mut diagnostic_field_snapshots = Vec::<FieldSnapshot>::new();

    let terminal_preview_started = std::time::Instant::now();
    let terminal_preview_deadline = terminal_preview_started + std::time::Duration::from_secs(5);
    let mut preview_handoff = finalization.preview_handoff;
    let initial_drain_started = std::time::Instant::now();
    let pending_preview_completed =
        preview_handoff.finalize_pending_until(terminal_preview_deadline);
    eprintln!(
        "[fullmag-runner] native-fem terminal preview phase: phase=initial_pending_drain completed={} wall_time_ns={} deadline_remaining_ms={}",
        pending_preview_completed,
        elapsed_ns(initial_drain_started),
        terminal_preview_deadline
            .saturating_duration_since(std::time::Instant::now())
            .as_millis(),
    );

    // Preserve the accepted endpoint evaluation before the mandatory fresh
    // snapshot. The post-refresh evaluation below is compared against this
    // value and bound into a linearization certificate.
    let accepted_native_equilibrium = if certification_unavailable.is_none() {
        Some(copy_native_equilibrium_evaluation(backend, node_count, plan)?)
    } else { None };

    // Refresh device-resident component fields at the accepted final state
    // before any synchronous or asynchronous field snapshot selects H_eff.
    // This is required for strict GPU runs without device Poisson demag too.
    let _refreshed_final_snapshot_stats = if plan.time_stage.static_field_probe.is_some() {
        // The probe just refreshed this same state and its device receipt.
        final_stats.clone()
    } else {
        backend.snapshot_step_stats(node_count)?
    };
    if let Some(tracker) = vortex_terminal {
        let missing_final = final_stats.vortex_core.is_none();
        let missing_last = steps
            .last()
            .is_none_or(|last| last.vortex_core.is_none());
        if missing_final || missing_last {
            let vc = backend.evaluate_vortex_core(plan, tracker)?;
            if final_stats.vortex_core.is_none() {
                final_stats.vortex_core = vc.clone();
            }
            if let Some(last) = steps.last_mut() {
                if last.vortex_core.is_none() {
                    last.vortex_core = vc;
                }
            } else if !finalization.cancelled && !finalization.paused {
                let mut refreshed = _refreshed_final_snapshot_stats.clone();
                ensure_fem_object_scalars(&mut refreshed, plan);
                refreshed.vortex_core = vc;
                if vortex_during_run {
                    artifacts.record_scalar(&refreshed)?;
                }
                steps.push(refreshed);
            }
        }
    }

    if let Some(live) = live.as_mut() {
        let mut publication =
            preview_handoff.take_terminal_publication(elapsed_ns(terminal_preview_started));
        let mut terminal_stats = final_stats.clone();
        if let Err(error) = backend.sample_direct_spin_torque(plan, &mut terminal_stats) {
            eprintln!("[fullmag-runner] native FEM terminal spin torque sample: {}", error.message);
        }
        terminal_stats.cached_preview_wall_time_ns = publication.wall_time_ns;
        terminal_stats.field_materialization_states = publication.materialization_states;
        terminal_stats.wall_time_ns = terminal_stats
            .wall_time_ns
            .saturating_add(publication.wall_time_ns);

        // Existing asynchronous previews remain bounded by their display
        // demand. Release their ready field buffers before the accepted
        // endpoint is copied quantity by quantity below.
        let asynchronous_magnetization = publication.magnetization.take();
        let cached_field_count = publication
            .cached_fields
            .as_ref()
            .map_or(0, |fields| fields.len());
        drop(publication.cached_fields.take());
        eprintln!(
            "[fullmag-runner] native-fem terminal preview phase: phase=publication cached_fields={} magnetization={} states={} wall_time_ns={} deadline_remaining_ms={}",
            cached_field_count,
            asynchronous_magnetization.is_some(),
            terminal_stats.field_materialization_states.len(),
            publication.wall_time_ns,
            terminal_preview_deadline
                .saturating_duration_since(std::time::Instant::now())
                .as_millis(),
        );
        drop(preview_handoff);

        let clock = crate::ObservationClock {
            accepted_step: final_stats.step,
            time_seconds: final_stats.time,
            dt_seconds: (final_stats.dt > 0.0).then_some(final_stats.dt),
        };
        let node_map = super::preview::native_local_node_map_identity(
            backend,
            fem_mesh_generation_id.as_deref(),
            node_count,
        );
        let quantity_ids = field_materialization_quantity_ids();
        let quantities = active_fem_preview_quantities(engine, plan, &quantity_ids);
        terminal_stats.field_materialization_states.clear();
        for quantity in &quantities {
            terminal_stats.field_materialization_states.push(
                crate::types::LiveFieldMaterializationStatus {
                    quantity: (*quantity).to_string(),
                    source_step: clock.accepted_step,
                    request_revision: clock.accepted_step,
                    state: crate::types::LiveFieldMaterializationState::Pending,
                    error: None,
                },
            );
        }

        let asynchronous_magnetization = asynchronous_magnetization.filter(|payload| {
            payload.source_step == clock.accepted_step
                && payload.source_clock == clock
                && node_map.as_ref().is_some_and(|map| {
                    payload.fem_local_node_map == *map
                        && payload.values.len() == node_count.saturating_mul(3)
                        && payload.values.iter().all(|value| value.is_finite())
                })
        });
        let mut fallback_terminal_magnetization = None;
        let mut magnetization_field = if quantities.contains(&"m") {
            Some(match super::preview::capture_native_fem_observable_field(
                backend, engine, plan, clock, "m",
            ) {
                Ok(field) => Ok(field),
                Err(copy_error) => {
                    eprintln!(
                        "[fullmag-runner] native FEM terminal magnetization field copy failed; trying the exact accepted payload: {}",
                        copy_error.message
                    );
                    let flat_values = asynchronous_magnetization
                        .as_ref()
                        .map(|payload| payload.values.clone())
                        .or_else(|| {
                            accepted_native_equilibrium
                                .as_ref()
                                .map(|accepted| crate::dispatch::flatten_vectors(&accepted.magnetization))
                        })
                        .or_else(|| match copy_native_fem_field_snapshot(backend, "m", node_count) {
                            Ok(values) => Some(crate::dispatch::flatten_vectors(&values)),
                            Err(error) => {
                                eprintln!(
                                    "[fullmag-runner] native FEM terminal magnetization fallback copy failed: {}",
                                    error.message
                                );
                                None
                            }
                        });
                    if let Some(flat_values) = flat_values {
                        let vectors = flat_values
                            .chunks_exact(3)
                            .map(|values| [values[0], values[1], values[2]])
                            .collect::<Vec<_>>();
                        fallback_terminal_magnetization = Some(flat_values);
                        super::preview::build_native_fem_magnetization_field_from_values(
                            plan, clock, &vectors,
                        )
                    } else {
                        Err(copy_error)
                    }
                }
            })
        } else {
            None
        };
        let magnetization_carrier = asynchronous_magnetization
            .as_ref()
            .map(super::preview::live_magnetization_carrier)
            .or_else(|| {
                node_map.clone().map(|fem_local_node_map| {
                    crate::types::LiveMagnetizationCarrier {
                        // The outer plan binder replaces this placeholder with
                        // the exact canonical FEM layout before the callback.
                        layout: serde_json::Value::Null,
                        source_clock: clock,
                        fem_local_node_map: Some(fem_local_node_map),
                    }
                })
            });
        let terminal_magnetization = magnetization_field
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .map(|field| field.vector_field_values.clone())
            .or(fallback_terminal_magnetization)
            .or_else(|| asynchronous_magnetization.as_ref().map(|payload| payload.values.clone()))
            .or_else(|| {
                accepted_native_equilibrium
                    .as_ref()
                    .map(|accepted| crate::dispatch::flatten_vectors(&accepted.magnetization))
            });
        if terminal_magnetization.is_some() {
            terminal_stats.magnetization_source_step = Some(clock.accepted_step);
        }

        for quantity in &quantities {
            let capture_started = std::time::Instant::now();
            let capture_result = if *quantity == "m" {
                magnetization_field.take().unwrap_or_else(|| {
                    Err(RunError {
                        message: "native FEM terminal observation omitted m".into(),
                    })
                })
            } else {
                super::preview::capture_native_fem_observable_field(
                    backend, engine, plan, clock, quantity,
                )
            };
            let cached_preview_fields = match capture_result {
                Ok(field) => {
                    terminal_stats
                        .field_materialization_states
                        .retain(|status| status.quantity != *quantity);
                    terminal_stats.field_materialization_states.push(
                        crate::types::LiveFieldMaterializationStatus {
                            quantity: (*quantity).to_string(),
                            source_step: clock.accepted_step,
                            request_revision: clock.accepted_step,
                            state: crate::types::LiveFieldMaterializationState::Complete,
                            error: None,
                        },
                    );
                    Some(vec![field])
                }
                Err(error) => {
                    eprintln!(
                        "[fullmag-runner] native FEM terminal observation quantity {}: {}",
                        quantity, error.message
                    );
                    terminal_stats
                        .field_materialization_states
                        .retain(|status| status.quantity != *quantity);
                    terminal_stats.field_materialization_states.push(
                        crate::types::LiveFieldMaterializationStatus {
                            quantity: (*quantity).to_string(),
                            source_step: clock.accepted_step,
                            request_revision: clock.accepted_step,
                            state: crate::types::LiveFieldMaterializationState::Error,
                            error: Some(error.message),
                        },
                    );
                    None
                }
            };
            let copy_wall_time_ns = capture_started.elapsed().as_nanos() as u64;
            let field_copy_bytes = cached_preview_fields
                .as_ref()
                .and_then(|fields| fields.first())
                .map_or(0, |field| (field.vector_field_values.len() as u64).saturating_mul(8));
            let magnetization_bytes = terminal_magnetization
                .as_ref()
                .map_or(0, |values| (values.len() as u64).saturating_mul(8));
            terminal_stats.field_copy_bytes = terminal_stats
                .field_copy_bytes
                .saturating_add(field_copy_bytes)
                .saturating_add(magnetization_bytes);
            terminal_stats.field_copy_wall_time_ns = terminal_stats
                .field_copy_wall_time_ns
                .saturating_add(copy_wall_time_ns);

            let _ = (live.on_step)(StepUpdate {
                coupled_checkpoint: None,
                stats: terminal_stats.clone(),
                grid: live.grid,
                fem_mesh_generation_id: fem_mesh_generation_id.clone(),
                magnetization: terminal_magnetization.clone(),
                preview_field: None,
                cached_preview_fields,
                hysteresis_field_m_t: None,
                hysteresis_point_index: None,
                hysteresis_settle_step_index: None,
                hysteresis_settle_step_kind: None,
                hysteresis_settle_step_method: None,
                scalar_row_due: false,
                terminal_field_snapshot: true,
                finished: false,
                magnetization_carrier: magnetization_carrier.clone(),
            });
        }
        if let Some(observation) = confirmation.as_mut() {
            *observation = terminal_stats;
        } else if let Some(last_step) = steps.last_mut() {
            *last_step = terminal_stats;
        }
    } else {
        drop(preview_handoff);
    }

    if !pending_preview_completed {
        let _refreshed_final_snapshot_stats = backend.snapshot_step_stats(node_count)?;
    }

    let scheduled_names = field_schedules
        .iter()
        .map(|schedule| schedule.name.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    let separate = artifacts.separates_fem_llg_field_schedules(plan);
    let accepted: std::collections::BTreeSet<_> = artifacts
        .due_accepted_step_fields(final_stats.step, true)
        .into_iter()
        .collect();
    for name in &accepted {
        if scheduled_names.contains(name.as_str()) {
            let (regular_pending, _) = terminal_scheduled_field_actions(
                name,
                artifacts.last_field_sample(name),
                final_stats.step,
                final_stats.time,
                artifacts.is_streaming(),
            );
            if separate && !regular_pending {
                artifacts.autosave_last_regular_fem_field(name, &final_stats)?;
            }
            continue;
        }
        let copy_start = std::time::Instant::now();
        let targets = if separate {
            FieldSampleTargets::StageOnly
        } else {
            FieldSampleTargets::RegularAndStage
        };
        super::snapshots::record_field_sample(
            backend,
            engine,
            plan,
            &mut artifacts,
            node_count,
            name.clone(),
            &final_stats,
            targets,
        )?;
        finalization_field_copy_wall_time_ns =
            finalization_field_copy_wall_time_ns.saturating_add(elapsed_ns(copy_start));
    }

    for schedule in &mut field_schedules {
        let targets = if separate && !accepted.contains(&schedule.name) {
            FieldSampleTargets::RegularOnly
        } else {
            FieldSampleTargets::RegularAndStage
        };
        let (enqueue_payload, copy_diagnostic) = terminal_scheduled_field_actions(
            &schedule.name,
            artifacts.last_field_sample(&schedule.name),
            final_stats.step,
            final_stats.time,
            artifacts.is_streaming(),
        );
        if !enqueue_payload && !copy_diagnostic {
            continue;
        }
        let copy_start = std::time::Instant::now();
        if let Some(snapshot) = super::snapshots::energy_snapshot(
            backend, node_count, &schedule.name, &final_stats,
        )? {
            if copy_diagnostic {
                diagnostic_field_snapshots.push(snapshot.clone());
            }
            if enqueue_payload {
                artifacts.record_field_sample(snapshot, targets)?;
            }
        } else if engine == FemEngine::CpuNative
            && super::snapshots::is_antenna_field_snapshot(&schedule.name)
        {
            if enqueue_payload {
                artifacts.record_field_sample(super::snapshots::build_antenna_field_snapshot(
                    plan,
                    &schedule.name,
                    final_stats.step,
                    final_stats.time,
                    final_stats.dt,
                )?, targets)?;
            }
        } else if backend.has_cpu_mechanics()
            && super::snapshots::is_mechanics_field_snapshot(&schedule.name)
        {
            let snap = super::snapshots::build_mechanics_field_snapshot(
                backend,
                &schedule.name,
                final_stats.step,
                final_stats.time,
                final_stats.dt,
            )?;
            if copy_diagnostic {
                diagnostic_field_snapshots.push(snap.clone());
            }
            if enqueue_payload {
                artifacts.record_field_sample(snap, targets)?;
            }
        } else if artifacts.is_streaming() {
            if enqueue_payload {
                let snapshot = backend.begin_field_snapshot(
                    &schedule.name,
                    final_stats.step,
                    final_stats.time,
                    final_stats.dt,
                )?;
                artifacts.record_native_fem_field_sample(snapshot, targets)?;
            }
            if copy_diagnostic {
                let values = copy_native_fem_field_snapshot(backend, &schedule.name, node_count)?;
                diagnostic_field_snapshots.push(FieldSnapshot {
                    name: schedule.name.clone(),
                    step: final_stats.step,
                    time: final_stats.time,
                    solver_dt: final_stats.dt,
                    component_count: 3,
                    component_order: "xyz".into(),
                    location: "sample".into(),
                    scope: "full".into(),
                    revision: (final_stats.step as u64).saturating_add(1),
                    values: FieldSnapshot::flatten_vec3(values),
                });
            }
            finalization_field_copy_wall_time_ns =
                finalization_field_copy_wall_time_ns.saturating_add(elapsed_ns(copy_start));
            finalization_field_copy_bytes =
                finalization_field_copy_bytes.saturating_add(vector3_f64_bytes(node_count));
        } else {
            let values = copy_native_fem_field_snapshot(backend, &schedule.name, node_count)?;
            finalization_field_copy_wall_time_ns =
                finalization_field_copy_wall_time_ns.saturating_add(elapsed_ns(copy_start));
            finalization_field_copy_bytes =
                finalization_field_copy_bytes.saturating_add(vector3_f64_bytes(values.len()));
            artifacts.record_field_snapshot(FieldSnapshot {
                name: schedule.name.clone(),
                step: final_stats.step,
                time: final_stats.time,
                solver_dt: final_stats.dt,
                component_count: 3,
                component_order: "xyz".into(),
                location: "sample".into(),
                scope: "full".into(),
                revision: (final_stats.step as u64).saturating_add(1),
                values: FieldSnapshot::flatten_vec3(values),
            })?;
        }
    }

    let copy_start = std::time::Instant::now();
    let mut equilibrium_artifacts = Vec::new();
    let (final_magnetization, final_node_map_opt, final_snapshot_receipt_opt) = if skip_m_download {
        (Vec::new(), None, None)
    } else {
        let (final_magnetization, final_representation) =
            if let Some(accepted) = accepted_native_equilibrium {
                let recomputed = copy_native_equilibrium_evaluation(backend, node_count, plan)?;
                let certificate = certify_native_linearization_recompute(
                    source_plan, plan, &accepted, &recomputed,
                )?;
                let accepted_path = CertifiedFemEquilibriumFields::accepted_artifact_path_for_plan(
                    &plan.material,
                    plan.mtj_interfaces.as_ref(),
                );
                let (fields_path, refresh_path) = CertifiedFemEquilibriumFields::artifact_paths_for_plan(
                    &plan.material,
                    plan.mtj_interfaces.as_ref(),
                );
                for (relative_path, bytes) in [
                    (accepted_path, serde_json::to_vec_pretty(&accepted.fields)),
                    (fields_path, serde_json::to_vec_pretty(&recomputed.fields)),
                    (refresh_path, serde_json::to_vec_pretty(&certificate)),
                ] {
                    equilibrium_artifacts.push(AuxiliaryArtifact {
                        relative_path: relative_path.into(),
                        bytes: bytes.map_err(|error| RunError {
                            message: format!("encode native FEM certificate: {error}"),
                        })?,
                    });
                }
                (recomputed.magnetization, recomputed.representation)
            } else {
                equilibrium_artifacts.push(certification_unavailable_artifact(
                    certification_unavailable.as_deref(),
                    &final_stats,
                )?);
                (
                    copy_native_fem_field_snapshot(backend, "m", node_count)?,
                    backend.representation_receipt()?,
                )
            };
        let final_node_map = backend.local_node_index_map()?;
        final_node_map
            .validate_representation(&final_representation)
            .map_err(|message| RunError { message })?;
        let native_indexed_geometry = backend
            .indexed_geometry_sha256(plan.mesh.nodes.len() as u64, plan.mesh.cells.len() as u64)?;
        let expected_indexed_geometry =
            fullmag_ir::native_indexed_geometry::fem_native_indexed_geometry_sha256(
                &plan.mesh.nodes,
                &plan.mesh.cells,
            )
            .map_err(|message| RunError { message })?;
        if native_indexed_geometry != expected_indexed_geometry {
            return Err(RunError {
                message:
                    "live native FEM indexed geometry differs from the accepted MeshIR projection"
                        .into(),
            });
        }
        let mut final_snapshot_receipt =
            fullmag_quantities::fem_state_snapshot_receipt::FemLocalNodeSnapshotReceipt::capture(
                final_stats.step,
                final_stats.time,
                final_stats.dt,
                &final_magnetization,
                final_representation,
            )
            .map_err(|message| RunError { message })?;
        final_snapshot_receipt.native_node_map_sha256 = Some(
            final_node_map
                .content_sha256()
                .map_err(|message| RunError { message })?,
        );
        final_snapshot_receipt.native_indexed_geometry_sha256 = Some(native_indexed_geometry);
        (
            final_magnetization,
            Some(final_node_map),
            Some(final_snapshot_receipt),
        )
    };
    finalization_field_copy_wall_time_ns =
        finalization_field_copy_wall_time_ns.saturating_add(elapsed_ns(copy_start));
    finalization_field_copy_bytes =
        finalization_field_copy_bytes.saturating_add(vector3_f64_bytes(final_magnetization.len()));
    let trace_writer = artifacts.solver_trace_sender().cloned();
    let mut diagnostic_steps = artifacts.take_solver_steps();
    let final_cpu_fixed_coupling = backend.cpu_fixed_coupling_telemetry()?;
    let final_mech_solver = if backend.has_cpu_mechanics() {
        backend.mechanics_resolved_linear_solver()?
    } else {
        None
    };
    let final_mech_v21_telemetry = if backend.has_cpu_mechanics() {
        backend.mechanics_v21_telemetry_provenance()?
    } else {
        None
    };
    let final_piezo_telemetry = if backend.has_cpu_mechanics() {
        backend.mechanics_piezo_telemetry_provenance()?
    } else {
        None
    };
    let mut replace_provenance = false;
    if final_cpu_fixed_coupling.is_some() {
        final_stats.cpu_fixed_coupling = final_cpu_fixed_coupling.clone();
        if let Some(last) = steps.last_mut() {
            last.cpu_fixed_coupling = final_cpu_fixed_coupling.clone();
        }
        if let Some(last) = diagnostic_steps.last_mut() {
            last.cpu_fixed_coupling = final_cpu_fixed_coupling.clone();
        }
        final_provenance.cpu_fixed_coupling = final_cpu_fixed_coupling;
        replace_provenance = true;
    }
    if final_mech_solver.is_some() && final_provenance.resolved_linear_solver != final_mech_solver {
        final_provenance.resolved_linear_solver = final_mech_solver;
        replace_provenance = true;
    }
    if final_mech_v21_telemetry.is_some()
        && final_provenance.fem_mechanics_v21_telemetry != final_mech_v21_telemetry
    {
        final_provenance.fem_mechanics_v21_telemetry = final_mech_v21_telemetry;
        replace_provenance = true;
    }
    if final_piezo_telemetry.is_some()
        && final_provenance.piezoelectric_telemetry != final_piezo_telemetry
    {
        final_provenance.piezoelectric_telemetry = final_piezo_telemetry;
        replace_provenance = true;
    }
    if replace_provenance {
        artifacts.replace_provenance_synchronously(final_provenance)?;
    }
    let (mut field_snapshots, field_snapshot_count, provenance) = artifacts.finish();
    let mut auxiliary_artifacts = Vec::new();
    if let Some(observation) = confirmation {
        auxiliary_artifacts.push(AuxiliaryArtifact {
            relative_path: "solver/terminal_observation.v1.json".into(),
            bytes: serde_json::to_vec(&observation).map_err(|error| RunError {
                message: format!("failed to encode FEM terminal observation: {error}"),
            })?,
        });
    }
    if let Some(final_node_map) = final_node_map_opt {
        let node_map_bytes = serde_json::to_vec(&final_node_map).map_err(|error| RunError {
            message: format!("failed to encode final FEM local-node map: {error}"),
        })?;
        if node_map_bytes.len()
            > fullmag_quantities::fem_local_node_map::MAX_FEM_LOCAL_NODE_MAP_BYTES
        {
            return Err(RunError {
                message: "final FEM local-node map exceeds serialized byte budget".into(),
            });
        }
        auxiliary_artifacts.push(AuxiliaryArtifact {
            relative_path: fullmag_quantities::fem_local_node_map::FEM_FINAL_NODE_MAP_ARTIFACT
                .into(),
            bytes: node_map_bytes,
        });
    }
    if let Some(final_snapshot_receipt) = final_snapshot_receipt_opt {
        auxiliary_artifacts.push(AuxiliaryArtifact {
            relative_path:
                fullmag_quantities::fem_state_snapshot_receipt::FEM_FINAL_SNAPSHOT_RECEIPT_ARTIFACT
                    .into(),
            bytes: serde_json::to_vec(&final_snapshot_receipt).map_err(|error| RunError {
                message: format!("failed to encode final FEM state representation: {error}"),
            })?,
        });
    }
    auxiliary_artifacts.extend(equilibrium_artifacts);
    if let Some(telemetry) = backend.stage_oersted_telemetry() {
        auxiliary_artifacts.push(AuxiliaryArtifact {
            relative_path: "transport/fem_stage_oersted_callback.v1.json".into(),
            bytes: serde_json::to_vec_pretty(&telemetry).map_err(|error| RunError {
                message: format!("failed to encode FEM stage Oersted telemetry: {error}"),
            })?,
        });
    }
    if let Some(telemetry) = backend.stage_transport_telemetry() {
        auxiliary_artifacts.push(AuxiliaryArtifact {
            relative_path: "transport/fem_stage_transport_callback.v1.json".into(),
            bytes: serde_json::to_vec_pretty(&telemetry).map_err(|error| RunError {
                message: format!("failed to encode FEM stage transport telemetry: {error}"),
            })?,
        });
    }
    if let Some(artifact) = backend.mtj_electrical_final_artifact()? {
        auxiliary_artifacts.push(AuxiliaryArtifact {
            relative_path:
                crate::fdm::cpu::multilayer_mtj_driver::MTJ_ELECTRICAL_FINAL_ARTIFACT_PATH.into(),
            bytes: serde_json::to_vec_pretty(&artifact).map_err(|error| RunError {
                message: format!("failed to encode FEM MTJ final electrical artifact: {error}"),
            })?,
        });
    }
    field_snapshots.extend(diagnostic_field_snapshots);
    let finalization_wall_time_ns = elapsed_ns(finalization_start);
    final_stats.finalization_wall_time_ns = finalization_wall_time_ns;
    final_stats.finalization_field_copy_wall_time_ns = finalization_field_copy_wall_time_ns;
    final_stats.finalization_field_copy_bytes = finalization_field_copy_bytes;
    final_stats.wall_time_ns = final_stats
        .wall_time_ns
        .saturating_add(finalization_wall_time_ns);
    if let Some(last_step) = steps.last_mut() {
        last_step.finalization_wall_time_ns = finalization_wall_time_ns;
        last_step.finalization_field_copy_wall_time_ns = finalization_field_copy_wall_time_ns;
        last_step.finalization_field_copy_bytes = finalization_field_copy_bytes;
        last_step.wall_time_ns = last_step
            .wall_time_ns
            .saturating_add(finalization_wall_time_ns);
    }
    if let Some(last_step) = diagnostic_steps.last_mut() {
        last_step.finalization_wall_time_ns = finalization_wall_time_ns;
        last_step.finalization_field_copy_wall_time_ns = finalization_field_copy_wall_time_ns;
        last_step.finalization_field_copy_bytes = finalization_field_copy_bytes;
        last_step.wall_time_ns = last_step
            .wall_time_ns
            .saturating_add(finalization_wall_time_ns);
    }
    if let Some(writer) = trace_writer {
        for step in diagnostic_steps {
            writer.send_solver_step(step)?;
        }
    } else if let Some(trace) = crate::artifacts::solver_diagnostic_trace_artifact(diagnostic_steps)
    {
        auxiliary_artifacts.push(trace);
    }
    let status = if finalization.paused {
        RunStatus::Paused
    } else if finalization.cancelled {
        RunStatus::Cancelled
    } else {
        RunStatus::Completed
    };
    let completion = if let Some(mut completion) = finalization.backend_completion {
        completion.status = match status {
            RunStatus::Completed => "completed",
            RunStatus::Cancelled => "cancelled",
            RunStatus::Paused => "paused",
            RunStatus::Failed => "failed",
        }
        .to_string();
        completion
    } else {
        resolve_stage_completion(
            status,
            plan.relaxation.as_ref(),
            RelaxationCompletionMetrics {
                max_torque_apm: None,
                torque_confirmed: false,
                accepted_energy_plateau_range_j: None,
                steps: final_stats.step,
                relaxation_time_s: Some(final_stats.time),
                numerical_stagnation: false,
            },
        )
    };

    Ok(ExecutedRun {
        result: RunResult {
            status,
            steps,
            final_magnetization,
            completion: Some(completion),
        },
        initial_magnetization,
        field_snapshots,
        field_snapshot_count,
        auxiliary_artifacts,
        provenance,
    })
}

fn elapsed_ns(start: std::time::Instant) -> u64 {
    start.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64
}

fn vector3_f64_bytes(len: usize) -> u64 {
    let bytes = len
        .saturating_mul(3)
        .saturating_mul(std::mem::size_of::<f64>());
    bytes.min(u64::MAX as usize) as u64
}
