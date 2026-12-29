//! FDM execution routing between CPU reference and native CUDA backends.

use fullmag_ir::{FdmMultilayerPlanIR, FdmPlanIR, OutputIR};

use crate::artifact_pipeline::ArtifactPipelineSender;
use crate::fdm::cpu::multilayer_reference;
use crate::fdm::cpu::native_hpc as cpu_native_hpc;
use crate::fdm::cpu::reference as cpu_reference;
use crate::fdm::gpu::cuda::execute::{execute_cuda_fdm, execute_cuda_fdm_with_terminal_vortex};
#[cfg(feature = "cuda")]
use crate::fdm::gpu::cuda::multilayer as multilayer_cuda;
use crate::solver_runtime::engine::FdmEngine;
use crate::solvers::fdm::interactions::capabilities::unsupported_cpu_fdm_terms;
use crate::types::{ExecutedRun, LiveStepConsumer, RunError, StepAction, StepUpdate};

/// Execute an FDM plan using the selected engine.
#[cfg(test)]
pub(crate) fn execute_fdm<'a>(
    engine: FdmEngine,
    plan: &FdmPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    live: Option<LiveStepConsumer<'a>>,
    artifact_writer: Option<ArtifactPipelineSender>,
) -> Result<ExecutedRun, RunError> {
    execute_fdm_in_mode(
        engine,
        fullmag_ir::BackendTarget::Fdm,
        if engine == FdmEngine::CudaFdm {
            "gpu"
        } else {
            "cpu"
        },
        fullmag_ir::ExecutionMode::Strict,
        plan,
        until_seconds,
        outputs,
        live,
        artifact_writer,
    )
}

pub(crate) fn execute_fdm_in_mode<'a>(
    engine: FdmEngine,
    requested_backend: fullmag_ir::BackendTarget,
    requested_device: &str,
    execution_mode: fullmag_ir::ExecutionMode,
    plan: &FdmPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    live: Option<LiveStepConsumer<'a>>,
    artifact_writer: Option<ArtifactPipelineSender>,
) -> Result<ExecutedRun, RunError> {
    execute_fdm_in_mode_with_terminal_context(engine, requested_backend, requested_device,
        execution_mode, plan, until_seconds, outputs, live, artifact_writer, None)
}

pub(crate) fn execute_fdm_in_mode_with_terminal_context<'a>(
    engine: FdmEngine,
    requested_backend: fullmag_ir::BackendTarget,
    requested_device: &str,
    execution_mode: fullmag_ir::ExecutionMode,
    plan: &FdmPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    live: Option<LiveStepConsumer<'a>>,
    artifact_writer: Option<ArtifactPipelineSender>,
    terminal: Option<crate::constraints::FdmTerminalContext<'a>>,
) -> Result<ExecutedRun, RunError> {
    execute_fdm_in_mode_with_terminal_context_and_vortex(
        engine,
        requested_backend,
        requested_device,
        execution_mode,
        plan,
        until_seconds,
        outputs,
        live,
        artifact_writer,
        terminal,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_fdm_in_mode_with_terminal_vortex<'a>(
    engine: FdmEngine,
    requested_backend: fullmag_ir::BackendTarget,
    requested_device: &str,
    execution_mode: fullmag_ir::ExecutionMode,
    plan: &FdmPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    live: Option<LiveStepConsumer<'a>>,
    artifact_writer: Option<ArtifactPipelineSender>,
    terminal_vortex: Option<&fullmag_engine::mtj_observables::VortexTrackerConfig>,
) -> Result<ExecutedRun, RunError> {
    execute_fdm_in_mode_with_terminal_context_and_vortex(
        engine,
        requested_backend,
        requested_device,
        execution_mode,
        plan,
        until_seconds,
        outputs,
        live,
        artifact_writer,
        None,
        terminal_vortex,
    )
}

#[allow(clippy::too_many_arguments)]
fn execute_fdm_in_mode_with_terminal_context_and_vortex<'a>(
    engine: FdmEngine,
    requested_backend: fullmag_ir::BackendTarget,
    requested_device: &str,
    execution_mode: fullmag_ir::ExecutionMode,
    plan: &FdmPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    live: Option<LiveStepConsumer<'a>>,
    artifact_writer: Option<ArtifactPipelineSender>,
    terminal: Option<crate::constraints::FdmTerminalContext<'a>>,
    terminal_vortex: Option<&fullmag_engine::mtj_observables::VortexTrackerConfig>,
) -> Result<ExecutedRun, RunError> {
    if terminal.is_some() && matches!(engine, FdmEngine::CpuReference) {
        // Only the existing vector field recorder is realized in this path.
        // Refuse unsupported spatial scalar/tensor history before solving.
        let (_,fields)=crate::terminal_output_schedule_bindings(outputs)?;
        for field in fields {crate::terminal_output_field_component_count(&field.name)?;}
    }
    use crate::fdm::gpu::cuda::route::{public_gpu_transport_route, PublicGpuTransportRoute};

    let transport_route = public_gpu_transport_route(plan, matches!(engine, FdmEngine::CudaFdm));
    if matches!(transport_route, PublicGpuTransportRoute::InvalidGpuSpinPlan) {
        let _ = (until_seconds, outputs, live, artifact_writer);
        return Err(RunError {
            message: "public FDM GPU M1 spin execution requires exactly one requested/resolved GPU plan with exactly one fdm_gpu_double descriptor; fallback and partial execution are forbidden"
                .to_string(),
        });
    }
    if matches!(
        transport_route,
        PublicGpuTransportRoute::SpinOnNonCudaForbidden
    ) {
        let _ = (until_seconds, outputs, live, artifact_writer);
        return Err(RunError {
            message: "public FDM GPU M1 spin plan resolved to a non-CUDA engine; hidden fallback is forbidden"
                .to_string(),
        });
    }
    if matches!(transport_route, PublicGpuTransportRoute::ChargeOnly) {
        if terminal.is_some() {
            return Err(RunError {
                message: "CUDA frozen stage lifecycle cannot use the charge-only route".into(),
            });
        }
        if !matches!(engine, FdmEngine::CudaFdm) {
            return Err(RunError {
                message: "public FDM GPU charge-only plan resolved to a non-CUDA engine; fallback is forbidden"
                    .to_string(),
            });
        }
        #[cfg(feature = "cuda")]
        {
            let _ = (until_seconds, outputs, live);
            return crate::fdm::gpu::cuda::charge_transport::execute_public_gpu_charge_only(
                plan,
                artifact_writer,
            );
        }
        #[cfg(not(feature = "cuda"))]
        {
            let _ = (until_seconds, outputs, live, artifact_writer);
            return Err(RunError {
                message: "public FDM GPU charge-only execution requires a runner built with the cuda feature; fallback is forbidden"
                    .to_string(),
            });
        }
    }
    if matches!(engine, FdmEngine::CpuReference | FdmEngine::CpuNativeHpc) {
        let unsupported = unsupported_cpu_fdm_terms(engine, plan, outputs);
        if !unsupported.is_empty() {
            let label = match engine {
                FdmEngine::CpuReference => "CPU reference FDM",
                FdmEngine::CpuNativeHpc => "CPU native HPC FDM",
                FdmEngine::CudaFdm => "CUDA FDM",
            };
            return Err(RunError {
                message: format!(
                    "{label} engine cannot execute this plan faithfully; unsupported terms: [{}]",
                    unsupported.join(", ")
                ),
            });
        }
    }
    let mut executed = match engine {
        FdmEngine::CpuReference if plan.is_elastic_only() => {
            if live.is_some() || terminal.is_some() {
                return Err(RunError {
                    message: "elastic_only FDM CPU elastodynamics does not support live preview/callbacks or frozen-spins terminal replay yet".to_string(),
                });
            }
            let prov = crate::types::ExecutionProvenance {
                execution_engine: "fdm_cpu_reference".to_string(),
                precision: "double".to_string(),
                uses_cuda_kernels: Some(false),
                ..crate::types::ExecutionProvenance::default()
            };
            let recorder = match artifact_writer {
                Some(writer) => crate::artifact_pipeline::ArtifactRecorder::streaming(prov, writer),
                None => crate::artifact_pipeline::ArtifactRecorder::in_memory(prov),
            };
            crate::fdm::cpu::elastodynamics_driver::execute_pure_elastic_fdm_cpu(
                plan,
                until_seconds,
                outputs,
                recorder,
            )
        }
        FdmEngine::CpuNativeHpc if plan.is_elastic_only() => Err(RunError {
            message: "UnsupportedCapability(\"fdm_cpu_native_hpc_elastic_only_unsupported\"): fdm_cpu_native_hpc does not yet support elastic_only (zero-magnet) execution; use fdm_cpu_reference or cuda_fdm".to_string(),
        }),
        FdmEngine::CpuReference => cpu_reference::execute_reference_fdm_with_terminal_context_and_vortex(
            plan, until_seconds, outputs, live, artifact_writer, None, terminal, terminal_vortex,
        ),
        FdmEngine::CpuNativeHpc => cpu_native_hpc::execute_native_hpc_fdm(
            plan,
            until_seconds,
            outputs,
            live,
            artifact_writer,
            terminal,
        ),
        FdmEngine::CudaFdm => {
            if live.is_some() {
                crate::validate_fdm_plan_mechanics_execution_support(plan)?;
            }
            if let Some(vortex_cfg) = terminal_vortex {
                execute_cuda_fdm_with_terminal_vortex(
                    requested_backend,
                    requested_device,
                    execution_mode,
                    plan,
                    until_seconds,
                    outputs,
                    live,
                    artifact_writer,
                    terminal,
                    Some(vortex_cfg),
                )
            } else {
                execute_cuda_fdm(
                    requested_backend,
                    requested_device,
                    execution_mode,
                    plan,
                    until_seconds,
                    outputs,
                    live,
                    artifact_writer,
                    terminal,
                )
            }
        }
    }?;
    if let Some(artifact) = crate::regional_field_drive_artifacts::regional_field_drive_artifact(
        &plan.field_drives,
        &plan.time_stage,
        until_seconds,
        outputs,
        &executed.provenance,
    )? {
        executed.auxiliary_artifacts.push(artifact);
    }
    Ok(executed)
}

/// Execute a multilayer FDM plan using the selected engine.
pub(crate) fn execute_fdm_multilayer<'a>(
    engine: FdmEngine,
    plan: &FdmMultilayerPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    live: Option<(&'a [u32; 3], crate::LiveFieldCadence, Option<&'a serde_json::Value>, &'a mut dyn FnMut(StepUpdate) -> StepAction)>,
    artifact_writer: Option<ArtifactPipelineSender>,
) -> Result<ExecutedRun, RunError> {
    match engine {
        FdmEngine::CpuReference => multilayer_reference::execute_reference_fdm_multilayer(
            plan,
            until_seconds,
            outputs,
            live,
            artifact_writer,
        ),
        FdmEngine::CpuNativeHpc => cpu_native_hpc::execute_native_hpc_fdm_multilayer(
            plan,
            until_seconds,
            outputs,
            live,
            artifact_writer,
        ),
        FdmEngine::CudaFdm => {
            if live.is_some() {
                crate::validate_fdm_multilayer_plan_mechanics_execution_support(plan)?;
            }
            if plan.frozen_spins.is_some() {
                return Err(RunError {
                    message: "frozen_spins_fdm_multilayer_cuda_unqualified: resolved Frozen Spins carriers are executable only by the CPU double-precision multilayer lane"
                        .to_string(),
                });
            }
            #[cfg(feature = "cuda")]
            {
                return multilayer_cuda::execute_cuda_fdm_multilayer_with_live(
                    plan,
                    until_seconds,
                    outputs,
                    live,
                    artifact_writer,
                );
            }
            #[cfg(not(feature = "cuda"))]
            {
                return Err(RunError {
                    message:
                        "FULLMAG_FDM_EXECUTION=cuda requested for multilayer FDM, but fullmag-runner was built without the cuda feature"
                            .to_string(),
                });
            }
        }
    }
}
