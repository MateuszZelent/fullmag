//! Tangent Newton is a root solve, not a PG-BB or Armijo iteration.
use crate::artifact_pipeline::{ArtifactPipelineSender, ArtifactRecorder};
use crate::native_fem::lagrange_p2::{self, Observation, Problem};
use crate::types::{
    AuxiliaryArtifact, ExecutedRun, ExecutionProvenance, FemStageExecutionContext, LiveStepConsumer,
    RunError, RunResult, RunStatus, StepAction, StepStats, StepUpdate,
};
use fullmag_ir::{ExecutionPrecision, ExchangeBoundaryCondition, FemLinearSolverPolicy, FemPlanIR};

fn error(message: impl Into<String>) -> RunError {
    RunError { message: message.into() }
}

pub(crate) fn execute(
    plan: &FemPlanIR,
    context: &FemStageExecutionContext,
    mut live: Option<LiveStepConsumer<'_>>,
    writer: Option<ArtifactPipelineSender>,
) -> Result<ExecutedRun, RunError> {
    let control = plan.relaxation.as_ref().ok_or_else(|| error("Expected Newton controls"))?;
    let tol = control.stop.torque_tolerance_apm.ok_or_else(|| error("Missing Newton torque stop"))?;
    let mat = &plan.material;
    if !plan.is_lagrange_consistent() || plan.use_consistent_mass != Some(true)
        || plan.mfem_device_string.as_deref() != Some("cpu") || plan.precision != ExecutionPrecision::Double
        || !plan.enable_demag || !plan.enable_exchange || plan.exchange_bc != ExchangeBoundaryCondition::Neumann
        || !plan.mesh.periodic_node_pairs.is_empty() || !plan.mesh.periodic_boundary_pairs.is_empty()
        || !plan.field_drives.is_empty() || !plan.current_modules.is_empty() || !plan.solved_antenna_drive_bases.is_empty()
        || !plan.mask_field_term_bases.is_empty() || !plan.spin_transport_plans.is_empty()
        || !plan.charge_transport_plans.is_empty() || plan.has_oersted_cylinder || plan.oersted_field_xyz.is_some()
        || plan.temperature.is_some() || plan.frozen_spins.is_some() || plan.magnetoelastic.is_some()
        || plan.interfacial_dmi.is_some() || plan.bulk_dmi.is_some() || plan.rotated_interfacial_dmi.is_some()
        || plan.ms_element_field.is_some() || plan.a_element_field.is_some()
        || mat.ms_field.is_some() || mat.a_field.is_some() || mat.alpha_field.is_some()
        || mat.interfacial_dmi.is_some() || mat.bulk_dmi.is_some() || mat.uniaxial_anisotropy.is_some()
        || mat.uniaxial_anisotropy_k2.is_some() || mat.cubic_anisotropy_kc1.is_some()
        || mat.cubic_anisotropy_kc2.is_some() || mat.cubic_anisotropy_kc3.is_some()
        || control.stop.energy_tolerance_j.is_some() || control.stop.max_relaxation_time_s.is_some()
        || !(tol > 0. && tol <= 0.003)
    {
        return Err(error("Lagrange tangent Newton requires CPU FP64, uniform Ms/A/damping, static bias, free exchange, open Poisson and torque stop <= 0.003 A/m. fallback=none"));
    }
    let budget = FemLinearSolverPolicy::resolve_newton_workspace_bytes(
        plan.demag_solver_policy.as_ref(),
    ).map_err(error)?;
    let provenance = ExecutionProvenance {
        execution_engine: "fem_cpu_native".into(), precision: "double".into(),
        requested_energy_minimizer: Some("tangent_newton".into()),
        resolved_energy_minimizer: Some("tangent_newton".into()),
        energy_minimizer_realization: Some("native_mfem_tangent_newton".into()),
        resolved_linear_solver: Some("lagrange_direct_fp32".into()),
        uses_cuda_kernels: Some(false), ..Default::default()
    };
    if writer.as_ref().is_some_and(ArtifactPipelineSender::has_accepted_step_fields) {
        return Err(error("Lagrange P2 supports scalar iteration history and final magnetization only"));
    }
    let observer = writer.as_ref().and_then(ArtifactPipelineSender::activity);
    let report = |phase| {
        if let Some(activity) = &observer {
            activity.runner(phase);
        }
    };
    let mut artifacts = match writer {
        Some(sender) => ArtifactRecorder::streaming(provenance, sender),
        None => ArtifactRecorder::in_memory(provenance),
    };
    let start = std::time::Instant::now();
    let mut steps = Vec::new();
    let mut residuals = Vec::new();
    let mut record_error = None;
    let interrupt = live.as_ref().and_then(|v| v.interrupt_requested);
    let mut observe = |sample: Observation| {
        let [mx,my,mz] = sample.mean;
        let [e_ex,e_demag,e_ext] = sample.energies;
        let mut row = StepStats {
            step: sample.step, time: plan.time_stage.start_time_s, dt: 0.,
            mx, my, mz, e_ex, e_demag, e_ext, e_total: e_ex+e_demag+e_ext,
            max_torque_Apm: sample.torque, max_torque_all_Apm: sample.torque,
            max_torque_T: sample.torque * (4e-7*std::f64::consts::PI),
            wall_time_ns: start.elapsed().as_nanos() as u64,
            ..Default::default()
        };
        super::scalars::ensure_fem_object_scalars(&mut row, plan);
        report("queueing Newton sample");
        if let Err(e) = artifacts.record_scalar(&row) {
            record_error = Some(e);
            return true;
        }
        report("publishing Newton step");
        let stop = live.as_mut().is_some_and(|sink| {
            let action = (sink.on_step)(StepUpdate {
                stats: row.clone(), grid: sink.grid, fem_mesh_generation_id: context.generation_id(),
                coupled_checkpoint: None, magnetization: None, preview_field: None,
                cached_preview_fields: None, magnetization_carrier: None,
                hysteresis_field_m_t: None, hysteresis_point_index: None, hysteresis_settle_step_index: None,
                hysteresis_settle_step_kind: None, hysteresis_settle_step_method: None,
                scalar_row_due: true, terminal_field_snapshot: false, finished: false,
            });
            !matches!(action, StepAction::Continue)
        });
        report("native Newton solve");
        residuals.push(sample.residual);
        steps.push(row);
        stop
    };
    report("native Newton solve");
    let solution = lagrange_p2::solve(Problem {
        mesh: &plan.mesh, material: mat, state: &plan.initial_magnetization, bias: plan.external_field,
        gamma: plan.gyromagnetic_ratio, demag: plan.demag_realization, air: plan.air_box_config.as_ref(),
        poisson_rtol: plan.demag_solver_policy.as_ref().map(|p| p.rtol),
        drive: [0.;3], hz: 0., tol, max_steps: control.stop.max_steps.unwrap_or(40),
        rf_rtol: 1e-9, refinements: 10,
        budget,
    }, interrupt, &mut observe);
    report("checking Newton result");
    if let Some(err) = record_error { return Err(err); }
    let mut solution = solution?;
    let last = &solution.stats;
    if steps.len() != last.steps as usize + 1 {
        return Err(error("Incomplete tangent Newton observations"));
    }
    let completion = crate::relaxation::resolve_stage_completion(
        RunStatus::Completed, Some(control), crate::relaxation::RelaxationCompletionMetrics {
            max_torque_apm: Some(last.torque_apm),
            torque_confirmed: last.torque_apm <= tol, steps: last.steps.into(), ..Default::default()
        },
    );
    solution.report["static_residual_history"] = serde_json::json!(residuals);
    let diagnostic = AuxiliaryArtifact {
        relative_path: "diagnostics/lagrange_p2.v1.json".into(),
        bytes: serde_json::to_vec_pretty(&solution.report).map_err(|e| error(e.to_string()))?,
    };
    report("building equilibrium snapshot");
    let [map, receipt] = snapshot_artifacts(
        solution.snapshot.ok_or_else(|| error("Missing Lagrange P2 endpoint binding"))?,
        last.active_nodes, &solution.m, last.steps.into(), plan.time_stage.start_time_s,
    )?;
    let unavailable = crate::validate_fem_relaxation_producer_source_scope(plan)
        .err()
        .ok_or_else(|| error("Expected a nonmodal Lagrange P2 endpoint"))?;
    let marker = super::finalize::certification_unavailable_artifact(
        Some(&unavailable.message),
        steps.last().ok_or_else(|| error("Missing accepted Newton step"))?,
    )?;
    report("returning equilibrium");
    let (field_snapshots, field_snapshot_count, provenance) = artifacts.finish();
    Ok(ExecutedRun {
        result: RunResult {
            status: RunStatus::Completed, steps, final_magnetization: solution.m, completion: Some(completion),
        },
        initial_magnetization: plan.initial_magnetization.clone(),
        field_snapshots, field_snapshot_count, auxiliary_artifacts: vec![diagnostic, map, receipt, marker], provenance,
    })
}

fn snapshot_artifacts(
    binding: lagrange_p2::SnapshotBinding,
    active_nodes: u64,
    values: &[[f64; 3]],
    step: u64,
    time_s: f64,
) -> Result<[AuxiliaryArtifact; 2], RunError> {
    use fullmag_quantities::{
        FemMaterialFieldLocation, FemRepresentationReceipt, FemStateRepresentation,
        fem_local_node_map::{FEM_FINAL_NODE_MAP_ARTIFACT, MAX_FEM_LOCAL_NODE_MAP_BYTES},
        fem_state_snapshot_receipt::{FemLocalNodeSnapshotReceipt, FEM_FINAL_SNAPSHOT_RECEIPT_ARTIFACT},
    };

    let map = binding.map;
    let representation = FemRepresentationReceipt {
        schema_version: 1,
        state_space: FemStateRepresentation::LocalNodeAos,
        ms_location: FemMaterialFieldLocation::Scalar,
        a_location: FemMaterialFieldLocation::Scalar,
        local_node_count: map.local_node_count,
        true_node_count: map.core_periodic_class_count,
        periodic_map_revision: map.core_periodic_map_revision,
        // One active gather at entry and one scatter at exit. Count the
        // read and write of each XYZ vector, as in the MFEM AoS audit.
        representation_copy_count: 2,
        gather_scatter_bytes: 2 * 2 * std::mem::size_of::<[f64; 3]>() as u64 * active_nodes,
        invalid_space_assertion_count: 0,
        hot_loop_representation_copy_count: 0,
        hot_loop_gather_scatter_bytes: 0,
    };
    map.validate_representation(&representation).map_err(error)?;
    let mut receipt = FemLocalNodeSnapshotReceipt::capture(step, time_s, 0.0, values, representation)
        .map_err(error)?;
    receipt.native_node_map_sha256 = Some(map.content_sha256().map_err(error)?);
    receipt.native_indexed_geometry_sha256 = Some(binding.indexed_geometry_sha256);
    receipt.validate(values.len()).map_err(error)?;
    let map_bytes = serde_json::to_vec(&map).map_err(|e| error(e.to_string()))?;
    if map_bytes.len() > MAX_FEM_LOCAL_NODE_MAP_BYTES {
        return Err(error("Lagrange P2 final node map exceeds its serialized byte budget"));
    }
    Ok([
        AuxiliaryArtifact {
            relative_path: FEM_FINAL_NODE_MAP_ARTIFACT.into(),
            bytes: map_bytes,
        },
        AuxiliaryArtifact {
            relative_path: FEM_FINAL_SNAPSHOT_RECEIPT_ARTIFACT.into(),
            bytes: serde_json::to_vec(&receipt).map_err(|e| error(e.to_string()))?,
        },
    ])
}
