//! Runtime-registry engine resolution for backend dispatch.

use fullmag_ir::{BackendPlanIR, ExecutionPlanIR, FdmPlanIR, FemPlanIR, ProblemIR};

use crate::fem::eigen_execution_resolution::{FemEigenExecutionLane, PlannedFemEigenExecution};
use crate::runtime_registry::RuntimeRegistry;
use crate::solver_runtime::diagnostics::runtime_fallback;
use crate::solver_runtime::engine::{
    fem_engine_id, DispatchEngine, DispatchEngineResolution, FdmEngine, FemEngine,
};
use crate::solver_runtime::fem_crossover::resolve_auto_fem_plan_device;
use crate::solver_runtime::fem_selection::{
    has_antenna_field_source, resolve_fem_engine_for_plan_with_trail, resolve_fem_engine_with_trail,
};
use crate::solver_runtime::selection::{
    apply_runtime_gpu_index, effective_fem_device_request, public_fdm_gpu_charge_device_request,
    requested_registry_device_for_fdm, require_public_fdm_gpu_charge_runtime_selection,
    resolve_fdm_engine_for_plan_with_trail, resolve_fdm_engine_with_trail,
    resolve_registry_runtime_for_backend, runtime_fem_order, runtime_precision,
};
use crate::types::RunError;

fn reconcile_pinned_fem_crossover_decision(
    mut decision: Option<crate::types::FemCrossoverDecision>,
    resolved_device: &str,
    fallback: Option<&crate::types::ResolvedFallback>,
) -> Option<crate::types::FemCrossoverDecision> {
    if let Some(decision) = decision.as_mut() {
        decision.resolved = resolved_device.to_string();
        if let Some(fallback) = fallback {
            decision.reason = fallback.reason.clone();
        }
    }
    decision
}

pub(crate) fn resolve_fdm_engine_with_registry(
    problem: &ProblemIR,
    registry: &RuntimeRegistry,
    _explicit_selection: bool,
    plan: Option<&FdmPlanIR>,
) -> Result<DispatchEngineResolution, RunError> {
    apply_runtime_gpu_index(problem, "fdm");
    let requested_device = requested_registry_device_for_fdm(problem);
    let guard_requested_device = public_fdm_gpu_charge_device_request(problem);
    let requested_precision = runtime_precision(problem).to_string();
    let resolved = resolve_registry_runtime_for_backend(
        registry,
        "fdm",
        &requested_device,
        &requested_precision,
    )
    .ok_or_else(|| RunError {
        message: format!(
            "no advertised FDM runtime matches device={} precision={}",
            requested_device, requested_precision
        ),
    })?;

    let engine = match resolved.device.as_str() {
        "gpu" => FdmEngine::CudaFdm,
        _ if crate::solver_runtime::selection::explicit_fdm_cpu_native_hpc_requested(problem) => {
            FdmEngine::CpuNativeHpc
        }
        _ => FdmEngine::CpuReference,
    };
    let fallback = resolved.fallback;
    let guarded_resolution = crate::solver_runtime::engine::EngineResolution {
        engine,
        fallback: fallback.clone(),
    };
    require_public_fdm_gpu_charge_runtime_selection(
        plan.is_some_and(|plan| !plan.fdm_gpu_charge_transports.is_empty()),
        &guard_requested_device,
        &guarded_resolution,
    )?;

    Ok(DispatchEngineResolution {
        engine: DispatchEngine::Fdm(engine),
        fallback,
        runtime_family: Some(resolved.runtime_family),
        worker: Some(resolved.worker),
        resolved_backend: "fdm".to_string(),
        resolved_device: resolved.device,
        resolved_precision: requested_precision,
        fem_crossover_decision: None,
    })
}

pub(crate) fn is_nonlinear_fem_stage(plan: &FemPlanIR) -> bool {
    matches!(
        plan.time_stage.study_kind,
        fullmag_ir::StudyKindIR::NonlinearDispersion | fullmag_ir::StudyKindIR::FloquetStability
    )
}

pub(crate) fn resolve_fem_nonlinear_orbit_runtime(
    problem: &ProblemIR,
    registry: Option<&RuntimeRegistry>,
) -> Result<DispatchEngineResolution, RunError> {
    let study = match problem.study {
        fullmag_ir::StudyIR::DispersiveNep { .. } => "dispersive NEP",
        fullmag_ir::StudyIR::FloquetStability { .. } => "Floquet stability",
        _ => "nonlinear orbit",
    };
    let requested = crate::solver_runtime::selection::nonlinear_fem_device_request(problem)?;
    let nonlinear_gpu_2a = matches!(&problem.study,
        fullmag_ir::StudyIR::NonlinearDispersion { orbit, .. }
            if orbit.method == fullmag_ir::NonlinearOrbitMethodIR::HbmS2
                && orbit.regime == fullmag_ir::NonlinearOrbitRegimeIR::ConservativeNnm
                && orbit.waveguide.is_none()
                && orbit.driven_response.is_none()
                && orbit.auto_oscillator.is_none());
    let floquet_gpu_2a = matches!(&problem.study,
        fullmag_ir::StudyIR::FloquetStability { stability, .. }
            if stability.modulation_q_grid.as_slice() == &[[0.0; 3]]
                && stability.orbit_method.is_none_or(|method|
                    method == fullmag_ir::NonlinearOrbitMethodIR::HbmS2));
    let gpu_requested = matches!(requested.as_str(), "gpu" | "cuda");
    let gpu_supported = nonlinear_gpu_2a || floquet_gpu_2a;
    if gpu_requested && !gpu_supported {
        return Err(RunError {
            message: if study == "dispersive NEP" {
                "dispersive NEP is CPU-only; forced FEM GPU is unsupported; fallback=none".into()
            } else {
                format!(
                    "FEM {study} forced GPU currently supports only finite conservative 2A HBM_S2 at Q=0; fallback=none"
                )
            },
        });
    }
    if !gpu_requested && !matches!(requested.as_str(), "auto" | "cpu") {
        return Err(RunError {
            message: format!("FEM {study} does not support requested device '{requested}'"),
        });
    }
    if gpu_requested
        && (runtime_precision(problem) != "double"
            || !crate::solver_runtime::selection::runtime_execution_mode_is_strict(problem))
    {
        return Err(RunError {
            message: format!("FEM {study} forced GPU requires strict FP64 execution; fallback=none"),
        });
    }
    let device = if gpu_requested { "gpu" } else { "cpu" };
    let entry = if let Some(registry) = registry {
        Some(registry.resolve("fem", device, "double").ok_or_else(|| RunError {
            message: format!("no registered native FEM {device} FP64 runtime for the {study}"),
        })?)
    } else {
        let available = if gpu_requested {
            crate::native_fem::is_gpu_available()
        } else {
            crate::native_fem::is_cpu_available()
        };
        if !available {
            return Err(RunError {
                message: format!("FEM {study} requires the native FEM {device}/PETSc runtime"),
            });
        }
        None
    };
    Ok(DispatchEngineResolution {
        engine: DispatchEngine::Fem(if gpu_requested {
            FemEngine::NativeGpu
        } else {
            FemEngine::CpuNative
        }),
        fallback: None,
        runtime_family: entry.as_ref().map(|value| value.runtime_family.clone()),
        worker: entry.map(|value| value.worker),
        resolved_backend: "fem".into(),
        resolved_device: device.into(),
        resolved_precision: "double".into(),
        fem_crossover_decision: None,
    })
}

pub(crate) fn resolve_fem_engine_with_registry(
    problem: &ProblemIR,
    registry: &RuntimeRegistry,
    _explicit_selection: bool,
    plan: Option<&FemPlanIR>,
    preview_enabled: bool,
) -> Result<DispatchEngineResolution, RunError> {
    apply_runtime_gpu_index(problem, "fem");
    let requested_device = effective_fem_device_request(problem);
    let forced_device = requested_device != "auto";
    let fem_crossover_decision = plan
        .filter(|_| !forced_device)
        .map(|plan| resolve_auto_fem_plan_device(plan, preview_enabled));
    let requested_precision = runtime_precision(problem).to_string();
    let resolved = resolve_registry_runtime_for_backend(
        registry,
        "fem",
        &requested_device,
        &requested_precision,
    )
    .ok_or_else(|| RunError {
        message: format!(
            "no advertised FEM runtime matches device={} precision={}",
            requested_device, requested_precision
        ),
    })?;

    let engine = match resolved.device.as_str() {
        "gpu" => FemEngine::NativeGpu,
        _ => FemEngine::CpuNative,
    };
    let mut fallback = resolved.fallback;

    if engine == FemEngine::NativeGpu {
        if has_antenna_field_source(problem) {
            if forced_device {
                return Err(RunError {
                    message:
                        "FEM GPU execution was requested, but native FEM GPU currently does not support antenna_field_source current_modules (fallback_reason=current_modules_force_cpu)"
                            .to_string(),
                });
            }
            let cpu_resolved =
                resolve_registry_runtime_for_backend(registry, "fem", "cpu", &requested_precision)
                    .ok_or_else(|| {
                        RunError {
                message: "FEM GPU runtime cannot fall back because no CPU FEM runtime is advertised"
                    .to_string(),
            }
                    })?;
            let message = "FEM engine falling back to MFEM/libCEED/hypre CPU FEM — native FEM GPU does not support antenna_field_source current_modules (fallback_reason=current_modules_force_cpu)".to_string();
            fallback = Some(runtime_fallback(
                fem_engine_id(FemEngine::NativeGpu),
                fem_engine_id(FemEngine::CpuNative),
                "current_modules_force_cpu",
                message,
            ));
            let fem_crossover_decision = reconcile_pinned_fem_crossover_decision(
                fem_crossover_decision,
                "cpu",
                fallback.as_ref(),
            );
            return Ok(DispatchEngineResolution {
                engine: DispatchEngine::Fem(FemEngine::CpuNative),
                fallback,
                runtime_family: Some(cpu_resolved.runtime_family),
                worker: Some(cpu_resolved.worker),
                resolved_backend: "fem".to_string(),
                resolved_device: "cpu".to_string(),
                resolved_precision: requested_precision,
                fem_crossover_decision,
            });
        }

        let fe_order = runtime_fem_order(problem);
        if fe_order != 1 {
            if forced_device {
                return Err(RunError {
                    message: format!(
                        "native FEM GPU execution was requested, but the current native backend supports fe_order=1 only (requested order={}, fallback_reason=fem_gpu_fe_order_unsupported)",
                        fe_order
                    ),
                });
            }
            let cpu_resolved =
                resolve_registry_runtime_for_backend(registry, "fem", "cpu", &requested_precision)
                    .ok_or_else(|| {
                        RunError {
                message: "FEM GPU runtime cannot fall back because no CPU FEM runtime is advertised"
                    .to_string(),
            }
                    })?;
            let message = format!(
                "native FEM GPU backend currently supports fe_order=1 only; falling back to MFEM/libCEED/hypre CPU FEM for requested fe_order={} (fallback_reason=fem_gpu_fe_order_unsupported)",
                fe_order
            );
            fallback = Some(runtime_fallback(
                fem_engine_id(FemEngine::NativeGpu),
                fem_engine_id(FemEngine::CpuNative),
                "fem_gpu_fe_order_unsupported",
                message,
            ));
            let fem_crossover_decision = reconcile_pinned_fem_crossover_decision(
                fem_crossover_decision,
                "cpu",
                fallback.as_ref(),
            );
            return Ok(DispatchEngineResolution {
                engine: DispatchEngine::Fem(FemEngine::CpuNative),
                fallback,
                runtime_family: Some(cpu_resolved.runtime_family),
                worker: Some(cpu_resolved.worker),
                resolved_backend: "fem".to_string(),
                resolved_device: "cpu".to_string(),
                resolved_precision: requested_precision,
                fem_crossover_decision,
            });
        }

        if let Some(fem_plan) = plan {
            if !forced_device {
                let decision = fem_crossover_decision
                    .as_ref()
                    .expect("auto FEM plan must produce a crossover decision");
                if decision.resolved == "cpu" {
                    let cpu_resolved = resolve_registry_runtime_for_backend(
                        registry,
                        "fem",
                        "cpu",
                        &requested_precision,
                    )
                    .ok_or_else(|| RunError {
                        message: "FEM GPU runtime cannot fall back because no CPU FEM runtime is advertised"
                            .to_string(),
                    })?;
                    let message = format!(
                        "FEM auto-device policy resolved {} nodes to CPU ({})",
                        fem_plan.mesh.nodes.len(),
                        decision.reason
                    );
                    fallback = Some(runtime_fallback(
                        fem_engine_id(FemEngine::NativeGpu),
                        fem_engine_id(FemEngine::CpuNative),
                        &decision.reason,
                        message,
                    ));
                    let fem_crossover_decision = reconcile_pinned_fem_crossover_decision(
                        fem_crossover_decision,
                        "cpu",
                        fallback.as_ref(),
                    );
                    return Ok(DispatchEngineResolution {
                        engine: DispatchEngine::Fem(FemEngine::CpuNative),
                        fallback,
                        runtime_family: Some(cpu_resolved.runtime_family),
                        worker: Some(cpu_resolved.worker),
                        resolved_backend: "fem".to_string(),
                        resolved_device: "cpu".to_string(),
                        resolved_precision: requested_precision,
                        fem_crossover_decision,
                    });
                }
            }
        }
    }

    let fem_crossover_decision = reconcile_pinned_fem_crossover_decision(
        fem_crossover_decision,
        &resolved.device,
        fallback.as_ref(),
    );
    Ok(DispatchEngineResolution {
        engine: DispatchEngine::Fem(engine),
        fallback,
        runtime_family: Some(resolved.runtime_family),
        worker: Some(resolved.worker),
        resolved_backend: "fem".to_string(),
        resolved_device: resolved.device,
        resolved_precision: requested_precision,
        fem_crossover_decision,
    })
}

fn planned_fem_eigen_dispatch_resolution(
    execution: PlannedFemEigenExecution<'_>,
    registry: Option<&RuntimeRegistry>,
) -> Result<DispatchEngineResolution, RunError> {
    let resolution = execution.resolution().ok_or_else(|| RunError {
        message: "planned_fem_eigen_resolution_missing_at_session_boundary".to_string(),
    })?;
    let (engine, device) = match execution.lane() {
        FemEigenExecutionLane::Cpu => (FemEngine::CpuNative, "cpu"),
        FemEigenExecutionLane::Gpu => (FemEngine::NativeGpu, "gpu"),
    };
    let precision = match resolution.resolved_precision {
        fullmag_ir::ExecutionPrecision::Double => "double",
        fullmag_ir::ExecutionPrecision::Single => "single",
    };
    let runtime = registry
        .map(|registry| {
            registry.resolve("fem", device, precision).ok_or_else(|| RunError {
                message: format!(
                    "planned_fem_eigen_runtime_unavailable: resolved_engine={} device={device} precision={precision}",
                    execution.engine_id()
                ),
            })
        })
        .transpose()?;
    Ok(DispatchEngineResolution {
        engine: DispatchEngine::Fem(engine),
        fallback: resolution.fallback_reason.as_ref().map(|reason| {
            runtime_fallback(
                "auto",
                execution.engine_id(),
                reason,
                format!(
                    "FEM eigen planner resolved auto execution to {} ({})",
                    execution.engine_id(),
                    resolution.selection_reason
                ),
            )
        }),
        runtime_family: runtime
            .as_ref()
            .map(|runtime| runtime.runtime_family.clone()),
        worker: runtime.map(|runtime| runtime.worker),
        resolved_backend: "fem".to_string(),
        resolved_device: device.to_string(),
        resolved_precision: precision.to_string(),
        fem_crossover_decision: None,
    })
}

pub(crate) fn resolve_antenna_inspection_runtime(
    inspection: &fullmag_ir::AntennaExternalLeadInspectionBackendPlanIR,
    registry: Option<&RuntimeRegistry>,
) -> Result<DispatchEngineResolution, RunError> {
    crate::antenna_external_lead_solution::validate_execution(&inspection.requested_execution)?;
    let runtime = registry
        .map(|registry| {
            registry.resolve("fem", "cpu", "double").ok_or_else(|| RunError {
                message: "antenna inspection requires an advertised FEM CPU double runtime; no GPU or magnetic fallback".into(),
            })
        })
        .transpose()?;
    if registry.is_none() && !crate::native_fem::is_cpu_available() {
        return Err(RunError {
            message: "antenna inspection requires native FEM CPU availability; no legacy or magnetic fallback".into(),
        });
    }
    Ok(DispatchEngineResolution {
        engine: DispatchEngine::Fem(FemEngine::CpuNative),
        fallback: None,
        runtime_family: runtime
            .as_ref()
            .map(|runtime| runtime.runtime_family.clone()),
        worker: runtime.map(|runtime| runtime.worker),
        resolved_backend: "fem".into(),
        resolved_device: "cpu".into(),
        resolved_precision: "double".into(),
        fem_crossover_decision: None,
    })
}

pub(crate) fn resolve_with_registry(
    problem: &ProblemIR,
    plan: &ExecutionPlanIR,
    registry: Option<&RuntimeRegistry>,
    explicit_selection: bool,
    preview_enabled: bool,
) -> Result<DispatchEngineResolution, RunError> {
    if matches!(problem.study, fullmag_ir::StudyIR::DispersiveNep { .. }) {
        crate::dispersive_nep::checked_plan(problem, plan)?;
        crate::validate_execution_plan_mechanics_support_for_device(problem, plan)?;
        return resolve_fem_nonlinear_orbit_runtime(problem, registry);
    }
    let resolved = match registry {
        Some(registry) => match &plan.backend_plan {
            BackendPlanIR::AntennaFieldOnly(_)
            | BackendPlanIR::AntennaRetainedCurrentFieldInspection(_)
            | BackendPlanIR::AntennaRetainedDirectFieldInspection(_) | BackendPlanIR::AntennaRetainedPreparationFieldInspection(_) => Err(crate::field_only_plan_not_executable_as_llg()),
            BackendPlanIR::Fdm(fdm) => {
                resolve_fdm_engine_with_registry(problem, registry, explicit_selection, Some(fdm))
            }
            BackendPlanIR::FdmMultilayer(_) => {
                resolve_fdm_engine_with_registry(problem, registry, explicit_selection, None)
            }
            BackendPlanIR::Fem(fem) if crate::solver_runtime::registry::is_nonlinear_fem_stage(fem) => {
                resolve_fem_nonlinear_orbit_runtime(problem, Some(registry))
            }
            BackendPlanIR::Fem(fem) => resolve_fem_engine_with_registry(
                problem,
                registry,
                explicit_selection,
                Some(fem),
                preview_enabled,
            ),
            BackendPlanIR::FemEigen(fem) => {
                match crate::fem::eigen_execution_resolution::resolve_planned_fem_eigen_execution(
                    plan, fem,
                )? {
                    Some(execution) => {
                        planned_fem_eigen_dispatch_resolution(execution, Some(registry))
                    }
                    None => resolve_fem_engine_with_registry(
                        problem,
                        registry,
                        explicit_selection,
                        None,
                        false,
                    ),
                }
            }
            BackendPlanIR::FemFrequencyResponse(_) => {
                resolve_fem_engine_with_registry(problem, registry, explicit_selection, None, false)
            }
            BackendPlanIR::FemWaveguideOrbit(_) => resolve_fem_nonlinear_orbit_runtime(problem, Some(registry)),
            BackendPlanIR::FdmEigen(fdm_eigen) => {
                crate::fdm::spectral::validate_fdm_eigen_execution_support(fdm_eigen)?;
                resolve_fdm_engine_with_registry(
                    problem,
                    registry,
                    explicit_selection,
                    Some(&fdm_eigen.fdm_base),
                )
            }
            BackendPlanIR::FdmFrequencyResponse(fdm_fr) => {
                crate::fdm::spectral::validate_fdm_frequency_response_execution_support(fdm_fr)?;
                resolve_fdm_engine_with_registry(
                    problem,
                    registry,
                    explicit_selection,
                    Some(&fdm_fr.fdm_base),
                )
            }
            BackendPlanIR::AntennaExternalLeadInspection(inspection) => {
                resolve_antenna_inspection_runtime(inspection, Some(registry))
            }
        },
        None => match &plan.backend_plan {
            BackendPlanIR::AntennaFieldOnly(_)
            | BackendPlanIR::AntennaRetainedCurrentFieldInspection(_)
            | BackendPlanIR::AntennaRetainedDirectFieldInspection(_) | BackendPlanIR::AntennaRetainedPreparationFieldInspection(_) => Err(crate::field_only_plan_not_executable_as_llg()),
            BackendPlanIR::Fdm(fdm) => {
                let resolution = resolve_fdm_engine_for_plan_with_trail(problem, fdm)?;
                Ok(DispatchEngineResolution {
                    engine: DispatchEngine::Fdm(resolution.engine),
                    fallback: resolution.fallback,
                    runtime_family: None,
                    worker: None,
                    resolved_backend: "fdm".to_string(),
                    resolved_device: match resolution.engine {
                        FdmEngine::CudaFdm => "gpu".to_string(),
                        FdmEngine::CpuReference | FdmEngine::CpuNativeHpc => "cpu".to_string(),
                    },
                    resolved_precision: runtime_precision(problem).to_string(),
                    fem_crossover_decision: None,
                })
            }
            BackendPlanIR::FdmMultilayer(_) => {
                let resolution = resolve_fdm_engine_with_trail(problem)?;
                Ok(DispatchEngineResolution {
                    engine: DispatchEngine::Fdm(resolution.engine),
                    fallback: resolution.fallback,
                    runtime_family: None,
                    worker: None,
                    resolved_backend: "fdm".to_string(),
                    resolved_device: match resolution.engine {
                        FdmEngine::CudaFdm => "gpu".to_string(),
                        FdmEngine::CpuReference | FdmEngine::CpuNativeHpc => "cpu".to_string(),
                    },
                    resolved_precision: runtime_precision(problem).to_string(),
                    fem_crossover_decision: None,
                })
            }
            BackendPlanIR::Fem(fem) if crate::solver_runtime::registry::is_nonlinear_fem_stage(fem) => {
                resolve_fem_nonlinear_orbit_runtime(problem, None)
            }
            BackendPlanIR::Fem(fem) => {
                let resolution =
                    resolve_fem_engine_for_plan_with_trail(problem, fem, preview_enabled)?;
                Ok(DispatchEngineResolution {
                    engine: DispatchEngine::Fem(resolution.engine),
                    fallback: resolution.fallback,
                    runtime_family: None,
                    worker: None,
                    resolved_backend: "fem".to_string(),
                    resolved_device: match resolution.engine {
                        FemEngine::NativeGpu => "gpu".to_string(),
                        FemEngine::CpuNative => "cpu".to_string(),
                    },
                    resolved_precision: runtime_precision(problem).to_string(),
                    fem_crossover_decision: resolution.fem_crossover_decision,
                })
            }
            BackendPlanIR::FemEigen(fem) => {
                match crate::fem::eigen_execution_resolution::resolve_planned_fem_eigen_execution(
                    plan, fem,
                )? {
                    Some(execution) => planned_fem_eigen_dispatch_resolution(execution, None),
                    None => {
                        let resolution = resolve_fem_engine_with_trail(problem)?;
                        Ok(DispatchEngineResolution {
                            engine: DispatchEngine::Fem(resolution.engine),
                            fallback: resolution.fallback,
                            runtime_family: None,
                            worker: None,
                            resolved_backend: "fem".to_string(),
                            resolved_device: match resolution.engine {
                                FemEngine::NativeGpu => "gpu".to_string(),
                                FemEngine::CpuNative => "cpu".to_string(),
                            },
                            resolved_precision: runtime_precision(problem).to_string(),
                            fem_crossover_decision: None,
                        })
                    }
                }
            }
            BackendPlanIR::FemWaveguideOrbit(_) => resolve_fem_nonlinear_orbit_runtime(problem, None),
            BackendPlanIR::FemFrequencyResponse(_) => {
                let resolution = resolve_fem_engine_with_trail(problem)?;
                Ok(DispatchEngineResolution {
                    engine: DispatchEngine::Fem(resolution.engine),
                    fallback: resolution.fallback,
                    runtime_family: None,
                    worker: None,
                    resolved_backend: "fem".to_string(),
                    resolved_device: match resolution.engine {
                        FemEngine::NativeGpu => "gpu".to_string(),
                        FemEngine::CpuNative => "cpu".to_string(),
                    },
                    resolved_precision: runtime_precision(problem).to_string(),
                    fem_crossover_decision: None,
                })
            }
            BackendPlanIR::FdmEigen(fdm_eigen) => {
                crate::fdm::spectral::validate_fdm_eigen_execution_support(fdm_eigen)?;
                let resolution = resolve_fdm_engine_with_trail(problem)?;
                Ok(DispatchEngineResolution {
                    engine: DispatchEngine::Fdm(resolution.engine),
                    fallback: resolution.fallback,
                    runtime_family: None,
                    worker: None,
                    resolved_backend: "fdm".to_string(),
                    resolved_device: match resolution.engine {
                        FdmEngine::CudaFdm => "gpu".to_string(),
                        FdmEngine::CpuReference | FdmEngine::CpuNativeHpc => "cpu".to_string(),
                    },
                    resolved_precision: runtime_precision(problem).to_string(),
                    fem_crossover_decision: None,
                })
            }
            BackendPlanIR::FdmFrequencyResponse(fdm_fr) => {
                crate::fdm::spectral::validate_fdm_frequency_response_execution_support(fdm_fr)?;
                let resolution = resolve_fdm_engine_with_trail(problem)?;
                Ok(DispatchEngineResolution {
                    engine: DispatchEngine::Fdm(resolution.engine),
                    fallback: resolution.fallback,
                    runtime_family: None,
                    worker: None,
                    resolved_backend: "fdm".to_string(),
                    resolved_device: match resolution.engine {
                        FdmEngine::CudaFdm => "gpu".to_string(),
                        FdmEngine::CpuReference | FdmEngine::CpuNativeHpc => "cpu".to_string(),
                    },
                    resolved_precision: runtime_precision(problem).to_string(),
                    fem_crossover_decision: None,
                })
            }
            BackendPlanIR::AntennaExternalLeadInspection(inspection) => {
                resolve_antenna_inspection_runtime(inspection, None)
            }
        },
    }?;
    if let (BackendPlanIR::FdmEigen(eigen), DispatchEngine::Fdm(engine)) =
        (&plan.backend_plan, resolved.engine)
    {
        crate::fdm::spectral::validate_fdm_eigen_engine(eigen, engine)?;
    }
    Ok(resolved)
}
