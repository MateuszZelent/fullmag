//! FEM relaxation entry point and algorithm dispatch.
//!
//! This module owns the top-level orchestration of FEM relaxation stages.
//! It maps `RelaxationAlgorithmIR` variants to their FEM-specific execution
//! lanes and delegates stop-criteria evaluation to [`stop`].
//!
//! # Algorithm support matrix (FEM)
//!
//! | Algorithm               | CPU MFEM | GPU native | Notes                               |
//! |-------------------------|----------|------------|-------------------------------------|
//! | `LlgOverdamped`         | ✓        | ✓          | primary production path             |
//! | `ProjectedGradientBb`   | ✓        | ✓          | native MFEM/CUDA relaxation ABI     |
//! | `NonlinearCg`           | ✓        | ✓          | native MFEM/CUDA relaxation ABI     |
//! | `TangentPlaneImplicit`  | dev      | dev        | under development; not production-qualified |

pub mod algorithm;
#[cfg(feature = "fem-native")]
pub(crate) mod direct_minimizer;
#[cfg(feature = "fem-native")]
pub(crate) mod finalize;
#[cfg(feature = "fem-native")]
pub(crate) mod lagrange;
pub mod llg_overdamped;
#[cfg(feature = "fem-native")]
pub(crate) mod preview;
#[cfg(feature = "fem-native")]
pub(crate) mod scalars;
#[cfg(feature = "fem-native")]
pub(crate) mod snapshots;
pub mod stop;

use fullmag_ir::{ExecutionMode, FemPlanIR, IntegratorChoice, OutputIR, RelaxationAlgorithmIR};

use crate::artifact_pipeline::ArtifactPipelineSender;
use crate::dispatch::FemEngine;
use crate::types::FemStageExecutionContext;
use crate::types::{ExecutedRun, LiveStepConsumer, RunError};

use super::engine::FemEngineKind;

/// Whether the native FEM LLG lane has a complete, reproducible accepted-step
/// state that can be checkpointed and restored without replaying physics.
///
/// Fixed Heun/RK4 checkpoints carry the accepted magnetization, measured
/// timestep, absolute clock, waveform origin and output cursors. Overdamped
/// relaxation also restores its native energy history and stop controller.
/// Stateful interactions and other integrator histories require their own restore contract.
pub(crate) fn supports_step_recovery(plan: &FemPlanIR, outputs: &[OutputIR]) -> bool {
    supports_recovery(plan, outputs, false)
}

pub(crate) fn supports_script_recovery(plan: &FemPlanIR, outputs: &[OutputIR]) -> bool {
    plan.relaxation.is_none() && supports_recovery(plan, outputs, true)
}

fn supports_recovery(plan: &FemPlanIR, outputs: &[OutputIR], script: bool) -> bool {
    let fixed = matches!(
        plan.integrator,
        Some(IntegratorChoice::Heun | IntegratorChoice::Rk4)
    ) && plan
        .fixed_timestep
        .is_some_and(|dt| dt.is_finite() && dt > 0.0)
        && plan.adaptive_timestep.is_none();
    let adaptive = script
        && plan.integrator == Some(IntegratorChoice::Rk23)
        && plan.fixed_timestep.is_none()
        && plan.adaptive_timestep.as_ref().is_some_and(|policy| {
            policy.dt_min.is_finite()
                && policy.dt_min > 0.0
                && policy
                    .dt_max
                    .is_some_and(|max| max.is_finite() && max >= policy.dt_min)
        });
    let demag = if plan.enable_demag {
        script
            && matches!(
                plan.demag_realization,
                Some(
                    fullmag_ir::ResolvedFemDemagIR::PoissonRobin
                        | fullmag_ir::ResolvedFemDemagIR::PoissonDirichlet
                )
            )
    } else {
        plan.demag_realization.is_none()
    };
    let temperature = plan.temperature.unwrap_or(0.0);
    let thermal = (temperature == 0.0 && plan.thermal_seed_config.is_none())
        || (script
            && fixed
            && temperature.is_finite()
            && temperature > 0.0
            && plan.thermal_seed_config.as_ref().is_some_and(|config| {
                config.policy == fullmag_ir::SeedPolicy::Fixed && !config.has_invalid_fixed_seed()
            }));
    let supported_relaxation = plan.relaxation.as_ref().is_none_or(|control| {
        control.algorithm == RelaxationAlgorithmIR::LlgOverdamped
            && control.stop.torque_tolerance_apm.is_none()
            && control.stop.energy_tolerance_j.is_none()
    });
    let supported_outputs = outputs.iter().all(|output| match output {
        OutputIR::Field { name, every_seconds }
        | OutputIR::FieldResolvedAuto { name, every_seconds, .. }
        | OutputIR::Scalar { name, every_seconds }
        | OutputIR::ScalarResolvedAuto { name, every_seconds, .. } => {
            every_seconds.is_finite()
                && *every_seconds > 0.0
                && !name.starts_with("vortex_core_")
        }
        OutputIR::Snapshot {
            field,
            component,
            every_seconds,
            layer,
        } => {
            every_seconds.is_finite()
                && *every_seconds > 0.0
                && !field.starts_with("vortex_core_")
                && matches!(component.as_str(), "x" | "y" | "z" | "magnitude" | "3D")
                && layer.is_none()
        }
        _ => false,
    });

    plan.precision == fullmag_ir::ExecutionPrecision::Double
        // The checkpoint stores one magnetization vector per mesh node.
        && plan.fe_order == 1
        && plan.llb.is_none()
        && (fixed || adaptive)
        && supported_relaxation
        && demag
        && plan.field_refresh.is_none()
        && thermal
        && plan.frozen_spins.is_none()
        && plan.mesh.periodic_node_pairs.is_empty()
        && plan.mesh.periodic_boundary_pairs.is_empty()
        && plan.antenna_zeeman_masks.is_empty()
        && plan.solved_antenna_drive_bases.is_empty()
        && (script
            || (plan.field_drives.is_empty()
                && plan.mask_field_term_bases.is_empty()
                && plan.field_drive_geometry_masks.is_empty()))
        && plan.current_modules.is_empty()
        && plan.charge_transport_plans.is_empty()
        && plan.spin_transport_plans.is_empty()
        && plan.current_density.is_none()
        && plan.stt_degree.is_none()
        && plan.stt_beta.is_none()
        && plan.stt_spin_polarization.is_none()
        && plan.stt_lambda.is_none()
        && plan.stt_epsilon_prime.is_none()
        && plan.stt_thickness.is_none()
        && plan.stt_fixed_layer_position.is_none()
        && plan.spin_torque_contract.is_none()
        && !plan.has_oersted_cylinder
        && plan.oersted_current.is_none()
        && plan.oersted_radius.is_none()
        && plan.oersted_center.is_none()
        && plan.oersted_axis.is_none()
        && plan.oersted_field_xyz.is_none()
        && plan.oersted_realization.is_none()
        && plan.oersted_time_dep_kind == 0
        && plan.oersted_time_dep_freq == 0.0
        && plan.oersted_time_dep_phase == 0.0
        && plan.oersted_time_dep_offset == 0.0
        && plan.oersted_time_dep_t_on == 0.0
        && plan.oersted_time_dep_t_off == 0.0
        && plan.magnetoelastic.is_none()
        && plan.mechanics.is_none()
        && plan.mtj_interfaces.is_none()
        && plan.voronoi_realizations.is_empty()
        && plan.gpu_bb_preconditioner.is_none()
        && supported_outputs
}

#[cfg(test)]
mod step_recovery_tests {
    use super::{supports_script_recovery, supports_step_recovery};
    use fullmag_ir::{
        ExecutionPrecision, FemPlanIR, IntegratorChoice, OutputIR, RelaxStopIR,
        RelaxationAlgorithmIR, RelaxationControlIR,
    };

    fn fixed_llg_plan() -> FemPlanIR {
        let mut plan = FemPlanIR::default();
        plan.fe_order = 1;
        plan.precision = ExecutionPrecision::Double;
        plan.integrator = Some(IntegratorChoice::Heun);
        plan.fixed_timestep = Some(1.0e-15);
        plan.relaxation = Some(RelaxationControlIR {
            algorithm: RelaxationAlgorithmIR::LlgOverdamped,
            stop: RelaxStopIR {
                torque_tolerance_apm: None,
                energy_tolerance_j: None,
                max_steps: Some(12),
                max_relaxation_time_s: None,
            },
        });
        plan
    }

    #[test]
    fn accepts_fixed_step_ordinary_and_overdamped_llg_with_periodic_outputs() {
        let outputs = [
            OutputIR::Field {
                name: "m".into(),
                every_seconds: 4.0e-15,
            },
            OutputIR::Scalar {
                name: "E_total".into(),
                every_seconds: 2.0e-15,
            },
            OutputIR::Snapshot {
                field: "m".into(),
                component: "z".into(),
                every_seconds: 3.0e-15,
                layer: None,
            },
        ];
        assert!(supports_step_recovery(&fixed_llg_plan(), &outputs));
        let mut ordinary = fixed_llg_plan();
        ordinary.relaxation = None;
        assert!(supports_step_recovery(&ordinary, &outputs));
    }

    #[test]
    fn rejects_incomplete_or_history_dependent_solver_lanes() {
        let mut adaptive = fixed_llg_plan();
        adaptive.adaptive_timestep = Some(serde_json::from_value(serde_json::json!({
            "tolerance_mode": "advanced", "atol": 1e-8, "rtol": 1e-6,
            "dt_min": 1e-16, "safety": 0.9, "growth_limit": 2.0,
            "shrink_limit": 0.2
        })).expect("valid adaptive plan"));
        assert!(!supports_step_recovery(&adaptive, &[]));

        let mut torque_stop = fixed_llg_plan();
        torque_stop.relaxation.as_mut().unwrap().stop.torque_tolerance_apm = Some(1.0);
        assert!(!supports_step_recovery(&torque_stop, &[]));

        let mut demag = fixed_llg_plan();
        demag.enable_demag = true;
        assert!(!supports_step_recovery(&demag, &[]));

        let mut second_order = fixed_llg_plan();
        second_order.fe_order = 2;
        assert!(!supports_step_recovery(&second_order, &[]));

        let mut dynamic_field = fixed_llg_plan();
        dynamic_field.oersted_time_dep_freq = 1.0e9;
        assert!(!supports_step_recovery(&dynamic_field, &[]));
    }

    #[test]
    fn llb_cannot_restore_an_llg_checkpoint_in_a_worker_or_script() {
        let mut plan = fixed_llg_plan();
        plan.relaxation = None;
        assert!(supports_step_recovery(&plan, &[]));
        assert!(supports_script_recovery(&plan, &[]));

        plan.llb = Some(fullmag_ir::ResolvedLlbPlanIR {
            temperature_k: 50.0,
            spin_s: 1.5,
            lambda_damp: 0.02,
            mu_at: 2.78e-23,
            stochastic: false,
            thermal_seed: None,
            m_reg: 1.0e-12,
            curie_temperature_k: 560.0,
            curie_temperature_field: None,
        });
        assert!(!supports_step_recovery(&plan, &[]));
        assert!(!supports_script_recovery(&plan, &[]));
    }

    #[test]
    fn script_recovers_only_supported_time_policies_and_preserves_the_worker_gate() {
        let mut plan = fixed_llg_plan();
        assert!(!supports_script_recovery(&plan, &[]));
        plan.relaxation = None;
        plan.enable_demag = true;
        plan.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin);
        assert!(supports_script_recovery(&plan, &[]));
        assert!(!supports_step_recovery(&plan, &[]));
        plan.field_refresh = Some(fullmag_ir::FieldRefreshPolicyIR {
            demag_interval_s: Some(1e-12),
        });
        assert!(!supports_script_recovery(&plan, &[]));
        plan.field_refresh = None;
        plan.temperature = Some(300.0);
        assert!(!supports_script_recovery(&plan, &[]));
        plan.thermal_seed_config = Some(fullmag_ir::ThermalSeedConfig {
            policy: fullmag_ir::SeedPolicy::Fixed,
            seed: Some(17),
            runtime_stream: None,
        });
        assert!(supports_script_recovery(&plan, &[]));
        plan.thermal_seed_config.as_mut().unwrap().seed = Some(0);
        assert!(!supports_script_recovery(&plan, &[]));
        plan.thermal_seed_config.as_mut().unwrap().seed = Some(17);
        plan.integrator = Some(IntegratorChoice::Rk23);
        plan.fixed_timestep = None;
        plan.adaptive_timestep = Some(
            serde_json::from_value(serde_json::json!({
                "tolerance_mode": "max_error", "atol": 1e-6, "rtol": 0.0,
                "dt_min": 1e-16, "dt_max": 5e-12, "dt_initial": 1e-13,
                "safety": 0.9, "growth_limit": 2.0, "shrink_limit": 0.2
            }))
            .unwrap(),
        );
        assert!(!supports_script_recovery(&plan, &[]));
        plan.temperature = None;
        plan.thermal_seed_config = None;
        assert!(supports_script_recovery(&plan, &[]));
        assert!(!supports_step_recovery(&plan, &[]));
        plan.adaptive_timestep.as_mut().unwrap().dt_max = None;
        assert!(!supports_script_recovery(&plan, &[]));
    }

    #[test]
    fn rejects_non_fixed_integrators_and_untracked_outputs() {
        let mut adaptive_integrator = fixed_llg_plan();
        adaptive_integrator.integrator = Some(IntegratorChoice::Rk45);
        assert!(!supports_step_recovery(&adaptive_integrator, &[]));

        let output = OutputIR::SaveQuantity {
            quantity_id: "M".into(),
            every_seconds: 1.0e-15,
            reduction: None,
            component: None,
        };
        assert!(!supports_step_recovery(&fixed_llg_plan(), &[output]));
    }
}

// ── Public entry point ────────────────────────────────────────────────────────

/// Execute a FEM relaxation stage.
///
/// This is the single entry point for all FEM relaxation algorithms.
/// It validates that the requested algorithm is supported on the chosen
/// engine, applies algorithm-specific provenance fields, then delegates
/// to the underlying backend.
///
/// # Errors
///
/// Returns [`RunError`] if:
/// * the selected engine cannot execute the requested algorithm,
/// * the backend returns an execution error.
pub fn execute_fem_relax<'a>(
    engine: FemEngineKind,
    plan: &FemPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    live: Option<LiveStepConsumer<'a>>,
    artifact_writer: Option<ArtifactPipelineSender>,
) -> Result<ExecutedRun, RunError> {
    execute_fem_relax_in_mode(
        engine,
        plan,
        until_seconds,
        outputs,
        live,
        artifact_writer,
        ExecutionMode::Strict,
    )
}

pub(crate) fn execute_fem_relax_in_mode<'a>(
    engine: FemEngineKind,
    plan: &FemPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    live: Option<LiveStepConsumer<'a>>,
    artifact_writer: Option<ArtifactPipelineSender>,
    execution_mode: ExecutionMode,
) -> Result<ExecutedRun, RunError> {
    if !matches!(engine, FemEngineKind::CpuNative | FemEngineKind::NativeGpu)
        || plan.precision != fullmag_ir::ExecutionPrecision::Double
        || live.is_some()
    {
        crate::validate_fem_plan_mechanics_execution_support(plan)?;
    }
    // Validate algorithm support on the requested engine.
    algorithm::check_algorithm_support(plan.relaxation.as_ref(), engine)?;

    // Map our local engine kind back to the dispatch enum that execute_fem()
    // expects.  This bridge will shrink as dispatch.rs is split further.
    let dispatch_engine = match engine {
        FemEngineKind::CpuNative => FemEngine::CpuNative,
        FemEngineKind::NativeGpu => FemEngine::NativeGpu,
    };

    crate::dispatch::execute_fem_in_mode(
        dispatch_engine,
        plan,
        until_seconds,
        outputs,
        live,
        artifact_writer,
        execution_mode,
    )
}

pub(crate) fn execute_fem_relax_with_context<'a>(
    engine: FemEngineKind,
    plan: &FemPlanIR,
    stage_context: &FemStageExecutionContext,
    until_seconds: f64,
    outputs: &[OutputIR],
    live: Option<LiveStepConsumer<'a>>,
    artifact_writer: Option<ArtifactPipelineSender>,
    physics_execution_context: Option<
        &crate::physics_graph_execution::PhysicsGraphExecutionContext,
    >,
) -> Result<ExecutedRun, RunError> {
    execute_fem_relax_with_context_in_mode(
        engine,
        plan,
        stage_context,
        until_seconds,
        outputs,
        live,
        artifact_writer,
        physics_execution_context,
        ExecutionMode::Strict,
    )
}

pub(crate) fn execute_fem_relax_with_context_in_mode<'a>(
    engine: FemEngineKind,
    plan: &FemPlanIR,
    stage_context: &FemStageExecutionContext,
    until_seconds: f64,
    outputs: &[OutputIR],
    live: Option<LiveStepConsumer<'a>>,
    artifact_writer: Option<ArtifactPipelineSender>,
    physics_execution_context: Option<
        &crate::physics_graph_execution::PhysicsGraphExecutionContext,
    >,
    execution_mode: ExecutionMode,
) -> Result<ExecutedRun, RunError> {
    execute_fem_relax_with_context_in_mode_and_vortex(
        engine,
        plan,
        stage_context,
        until_seconds,
        outputs,
        live,
        artifact_writer,
        physics_execution_context,
        execution_mode,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_fem_relax_with_context_in_mode_and_vortex<'a>(
    engine: FemEngineKind,
    plan: &FemPlanIR,
    stage_context: &FemStageExecutionContext,
    until_seconds: f64,
    outputs: &[OutputIR],
    live: Option<LiveStepConsumer<'a>>,
    artifact_writer: Option<ArtifactPipelineSender>,
    physics_execution_context: Option<
        &crate::physics_graph_execution::PhysicsGraphExecutionContext,
    >,
    execution_mode: ExecutionMode,
    vortex_terminal_override: Option<&crate::fdm::multilayer::ResolvedVortexTrackerParams>,
) -> Result<ExecutedRun, RunError> {
    if !matches!(engine, FemEngineKind::CpuNative | FemEngineKind::NativeGpu)
        || plan.precision != fullmag_ir::ExecutionPrecision::Double
        || live.is_some()
    {
        crate::validate_fem_plan_mechanics_execution_support(plan)?;
    }
    algorithm::check_algorithm_support(plan.relaxation.as_ref(), engine)?;
    let dispatch_engine = match engine {
        FemEngineKind::CpuNative => FemEngine::CpuNative,
        FemEngineKind::NativeGpu => FemEngine::NativeGpu,
    };
    crate::dispatch::execute_fem_with_context_in_mode_and_vortex(
        dispatch_engine,
        plan,
        stage_context,
        until_seconds,
        outputs,
        live,
        artifact_writer,
        physics_execution_context,
        execution_mode,
        vortex_terminal_override,
    )
}
