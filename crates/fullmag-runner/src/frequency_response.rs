#[cfg(feature = "fem-native")]
mod open_p1;
mod open_p2;
mod lagrange;
#[cfg(feature = "fem-native")]
mod lagrange_artifacts;
#[cfg(test)]
mod p2_tests;
#[cfg(all(test, feature = "fem-gpu"))]
mod rf_observables_tests;
mod accepted_input;
pub(crate) use accepted_input::{mapped_dg0_handoff_sha256, mapped_uniform_handoff_sha256};
pub use accepted_input::{FrequencyResponseInputDescriptor, frequency_response_input_descriptor};
mod accepted_artifacts;
pub use accepted_artifacts::{
    collect_publish_accepted_frequency_response_artifacts,
    frequency_response_equilibrium_verified,
    preflight_frequency_response_artifact_resources, AcceptedFrequencyResponseArtifactLimits,
    AcceptedFrequencyResponseArtifacts, AcceptedFrequencyResponsePoint,
    AcceptedFrequencyResponseResourceEstimate, AcceptedFrequencyResponseArtifactRole, ArtifactFileBytes,
};

#[cfg(test)]
pub(crate) mod lifecycle_test_oscillator;

use crate::eigen::FrequencyDomainArtifactIdentity;
#[cfg(any(feature = "fem-native", test))]
use crate::native_fem::NativeFrequencyDomainProgress;
#[cfg(any(feature = "fem-native", test))]
use crate::native_fem::NativeFrequencyDomainStatus;
#[cfg(feature = "fem-native")]
use crate::native_fem::{
    solve_native_driven_frequency_response, NativeDrivenFrequencyResponseDmiElement,
    NativeDrivenFrequencyResponseDmiKind, NativeDrivenFrequencyResponseExchangeEdge,
    NativeDrivenFrequencyResponseFloquetPeriodicPair,
    NativeDrivenFrequencyResponseMfemOperatorProblem,
    NativeDrivenFrequencyResponsePeriodicAirboxCoupledBlockProblem,
    NativeDrivenFrequencyResponsePeriodicNodePair, NativeDrivenFrequencyResponseRequest,
    NativeFemBackend, NativeFrequencyDomainExecutionLane,
};
#[cfg(feature = "fem-native")]
use crate::native_fem::{
    NativeFrequencyDomainCancelCallback, NativeFrequencyDomainProgressCallback,
};
use crate::types::{ExecutedRun, RunError, StepAction, StepUpdate};
#[cfg(feature = "fem-native")]
use crate::types::{ExecutionProvenance, RunResult};
#[cfg(any(feature = "fem-native", test))]
use crate::types::{RunStatus, StepStats};
#[cfg(feature = "fem-native")]
use fullmag_fem_sys as ffi;
use num_complex::Complex64;
#[cfg(feature = "fem-native")]
use sha2::{Digest, Sha256};
#[cfg(feature = "fem-native")]
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
#[cfg(feature = "fem-native")]
use std::ffi::{c_char, c_void};
use std::path::Path;
use std::sync::atomic::AtomicBool;
#[cfg(feature = "fem-native")]
use std::sync::atomic::Ordering;
#[cfg(feature = "fem-native")]
use std::time::Instant;

#[cfg(feature = "fem-native")]
fn frequency_response_trace_enabled() -> bool {
    std::env::var("FULLMAG_FEM_FREQUENCY_RESPONSE_TRACE")
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

#[cfg(any(feature = "fem-native", test))]
const ABI_PRECONDITIONER_AUTO: u32 = 1;
#[cfg(any(feature = "fem-native", test))]
const ABI_PRECONDITIONER_GRAPH_DEMAG_COARSE: u32 = 2;
#[cfg(any(feature = "fem-native", test))]
const ABI_PRECONDITIONER_DEMAG_COARSE: u32 = 3;
#[cfg(any(feature = "fem-native", test))]
const ABI_PRECONDITIONER_BLOCK_JACOBI: u32 = 4;
#[cfg(any(feature = "fem-native", test))]
const ABI_PRECONDITIONER_NONE: u32 = 5;
#[cfg(any(feature = "fem-native", test))]
const ABI_PRECONDITIONER_BERNSTEIN_TWO_LEVEL: u32 = 6;
#[cfg(any(feature = "fem-native", test))]
const ABI_PRECONDITIONER_BERNSTEIN_POISSON: u32 = 7;
#[cfg(any(feature = "fem-native", test))]
const ABI_PRECONDITIONER_BERNSTEIN_POISSON_RAS: u32 = 8;
#[cfg(any(feature = "fem-native", test))]
const ABI_PRECONDITIONER_BERNSTEIN_POISSON_FP32: u32 = 9;

#[cfg(any(feature = "fem-native", test))]
const ABI_GPU_DEMAG_MODE_DEVICE: u32 = 1;
#[cfg(any(feature = "fem-native", test))]
const ABI_GPU_DEMAG_MODE_HYBRID_CPU_POISSON: u32 = 2;

#[cfg(feature = "fem-native")]
const _: () = {
    assert!(ABI_PRECONDITIONER_AUTO == ffi::FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_AUTO);
    assert!(
        ABI_PRECONDITIONER_GRAPH_DEMAG_COARSE
            == ffi::FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_GRAPH_DEMAG_COARSE
    );
    assert!(
        ABI_PRECONDITIONER_DEMAG_COARSE
            == ffi::FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_DEMAG_COARSE
    );
    assert!(
        ABI_PRECONDITIONER_BLOCK_JACOBI
            == ffi::FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BLOCK_JACOBI
    );
    assert!(ABI_PRECONDITIONER_NONE == ffi::FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_NONE);
    assert!(ABI_PRECONDITIONER_BERNSTEIN_TWO_LEVEL
        == ffi::FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_TWO_LEVEL);
    assert!(ABI_PRECONDITIONER_BERNSTEIN_POISSON
        == ffi::FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON);
    assert!(ABI_PRECONDITIONER_BERNSTEIN_POISSON_RAS
        == ffi::FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON_RAS);
    assert!(ABI_PRECONDITIONER_BERNSTEIN_POISSON_FP32
        == ffi::FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON_FP32);
    assert!(ABI_GPU_DEMAG_MODE_DEVICE == ffi::FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_DEVICE);
    assert!(
        ABI_GPU_DEMAG_MODE_HYBRID_CPU_POISSON
            == ffi::FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_HYBRID_CPU_POISSON
    );
};

#[cfg(any(feature = "fem-native", test))]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct NativeDrivenResponseSolverAbiOptions {
    solver_relative_tolerance: Option<f64>,
    solver_max_iterations: Option<u64>,
    solver_restart_iterations: Option<u64>,
    preconditioner_variant: Option<u32>,
    preconditioner_workspace_bytes: Option<u64>,
    gpu_demag_mode: Option<u32>,
}

#[cfg(any(feature = "fem-native", test))]
fn frequency_response_preconditioner_abi_code(
    preconditioner: fullmag_ir::FrequencyResponsePreconditionerIR,
) -> u32 {
    match preconditioner {
        fullmag_ir::FrequencyResponsePreconditionerIR::Auto => ABI_PRECONDITIONER_AUTO,
        fullmag_ir::FrequencyResponsePreconditionerIR::GraphDemagCoarse => {
            ABI_PRECONDITIONER_GRAPH_DEMAG_COARSE
        }
        fullmag_ir::FrequencyResponsePreconditionerIR::DemagCoarse => {
            ABI_PRECONDITIONER_DEMAG_COARSE
        }
        fullmag_ir::FrequencyResponsePreconditionerIR::BlockJacobi => {
            ABI_PRECONDITIONER_BLOCK_JACOBI
        }
        fullmag_ir::FrequencyResponsePreconditionerIR::None => ABI_PRECONDITIONER_NONE,
        fullmag_ir::FrequencyResponsePreconditionerIR::BernsteinTwoLevel => {
            ABI_PRECONDITIONER_BERNSTEIN_TWO_LEVEL
        }
        fullmag_ir::FrequencyResponsePreconditionerIR::BernsteinPoisson => {
            ABI_PRECONDITIONER_BERNSTEIN_POISSON
        }
        fullmag_ir::FrequencyResponsePreconditionerIR::BernsteinPoissonRas => {
            ABI_PRECONDITIONER_BERNSTEIN_POISSON_RAS
        }
        fullmag_ir::FrequencyResponsePreconditionerIR::BernsteinPoissonFp32 => {
            ABI_PRECONDITIONER_BERNSTEIN_POISSON_FP32
        }
    }
}

#[cfg(any(feature = "fem-native", test))]
fn frequency_response_gpu_demag_mode_abi_code(effective_mode: Option<&str>) -> Option<u32> {
    let mode = effective_mode?.trim();
    if mode.is_empty() {
        return None;
    }
    if matches!(
        mode.to_ascii_lowercase().as_str(),
        "hybrid_cpu_poisson" | "hybrid" | "compat"
    ) {
        Some(ABI_GPU_DEMAG_MODE_HYBRID_CPU_POISSON)
    } else {
        Some(ABI_GPU_DEMAG_MODE_DEVICE)
    }
}

#[cfg(any(feature = "fem-native", test))]
fn native_driven_response_solver_abi_options(
    policy: Option<&fullmag_ir::FrequencyResponseSolverPolicyIR>,
    effective_gpu_demag_mode: Option<&str>,
) -> NativeDrivenResponseSolverAbiOptions {
    NativeDrivenResponseSolverAbiOptions {
        solver_relative_tolerance: policy.and_then(|p| p.rtol),
        solver_max_iterations: policy.and_then(|p| p.max_iterations),
        solver_restart_iterations: policy.and_then(|p| p.restart_iterations),
        preconditioner_variant: policy
            .and_then(|p| p.preconditioner)
            .map(frequency_response_preconditioner_abi_code),
        preconditioner_workspace_bytes: policy.and_then(|p| p.preconditioner_workspace_bytes),
        gpu_demag_mode: frequency_response_gpu_demag_mode_abi_code(effective_gpu_demag_mode),
    }
}

#[cfg(any(feature = "fem-native", test))]
thread_local! {
    static THREAD_FREQUENCY_RESPONSE_MAX_ITERATIONS: std::cell::Cell<Option<u64>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(any(feature = "fem-native", test))]
struct ThreadMaxIterationsGuard {
    previous: Option<u64>,
}

#[cfg(any(feature = "fem-native", test))]
impl ThreadMaxIterationsGuard {
    fn apply(max_iterations: Option<u64>) -> Self {
        let previous = THREAD_FREQUENCY_RESPONSE_MAX_ITERATIONS
            .with(|slot| slot.replace(max_iterations.filter(|value| *value > 0)));
        Self { previous }
    }
}

#[cfg(any(feature = "fem-native", test))]
impl Drop for ThreadMaxIterationsGuard {
    fn drop(&mut self) {
        let previous = self.previous;
        THREAD_FREQUENCY_RESPONSE_MAX_ITERATIONS.with(|slot| slot.set(previous));
    }
}

fn frequency_response_solver_method_name(
    method: fullmag_ir::FrequencyResponseSolverMethodIR,
) -> &'static str {
    match method {
        fullmag_ir::FrequencyResponseSolverMethodIR::LagrangeDirectFp32 => "lagrange_direct_fp32",
        fullmag_ir::FrequencyResponseSolverMethodIR::Auto => "auto",
        fullmag_ir::FrequencyResponseSolverMethodIR::DenseReference => "dense_reference",
        fullmag_ir::FrequencyResponseSolverMethodIR::CpuSparseDirect => "cpu_sparse_direct",
        fullmag_ir::FrequencyResponseSolverMethodIR::FullCoupledFieldSplit => {
            "full_coupled_field_split"
        }
        fullmag_ir::FrequencyResponseSolverMethodIR::SchurReduced => "schur_reduced",
        fullmag_ir::FrequencyResponseSolverMethodIR::ModalReduced => "modal_reduced",
        fullmag_ir::FrequencyResponseSolverMethodIR::GpuOperatorHostKrylov => {
            "gpu_operator_host_krylov"
        }
        fullmag_ir::FrequencyResponseSolverMethodIR::GpuDeviceKrylov => "gpu_device_krylov",
        fullmag_ir::FrequencyResponseSolverMethodIR::GpuSparseDirect => "gpu_sparse_direct",
    }
}

fn frequency_response_preconditioner_name(
    preconditioner: fullmag_ir::FrequencyResponsePreconditionerIR,
) -> &'static str {
    match preconditioner {
        fullmag_ir::FrequencyResponsePreconditionerIR::Auto => "auto",
        fullmag_ir::FrequencyResponsePreconditionerIR::GraphDemagCoarse => "graph_demag_coarse",
        fullmag_ir::FrequencyResponsePreconditionerIR::DemagCoarse => "demag_coarse",
        fullmag_ir::FrequencyResponsePreconditionerIR::BlockJacobi => "block_jacobi",
        fullmag_ir::FrequencyResponsePreconditionerIR::None => "none",
        fullmag_ir::FrequencyResponsePreconditionerIR::BernsteinTwoLevel => "bernstein_two_level",
        fullmag_ir::FrequencyResponsePreconditionerIR::BernsteinPoisson => "bernstein_poisson",
        fullmag_ir::FrequencyResponsePreconditionerIR::BernsteinPoissonRas => "bernstein_poisson_ras",
        fullmag_ir::FrequencyResponsePreconditionerIR::BernsteinPoissonFp32 => "bernstein_poisson_fp32",
    }
}

#[cfg(feature = "fem-native")]
fn requested_frequency_response_solver_method_name(
    policy: Option<&fullmag_ir::FrequencyResponseSolverPolicyIR>,
) -> &'static str {
    policy
        .and_then(|policy| policy.method)
        .map(frequency_response_solver_method_name)
        .unwrap_or("auto")
}

#[cfg(feature = "fem-native")]
fn requested_frequency_response_preconditioner_name(
    policy: Option<&fullmag_ir::FrequencyResponseSolverPolicyIR>,
) -> &'static str {
    policy
        .and_then(|policy| policy.preconditioner)
        .map(frequency_response_preconditioner_name)
        .unwrap_or("auto")
}

#[derive(Clone, Copy, Default)]
#[cfg_attr(not(feature = "fem-native"), allow(dead_code))]
struct FrequencyResponseProgressMetadata<'a> {
    solver_method: Option<&'a str>,
    solver_preconditioner: Option<&'a str>,
}

#[cfg(feature = "fem-native")]
fn resolved_frequency_response_solver_method_name(
    requested_gpu: bool,
    uses_periodic_airbox_schur: bool,
) -> &'static str {
    if requested_gpu {
        "gpu_operator_host_krylov"
    } else if uses_periodic_airbox_schur {
        "schur_reduced"
    } else {
        "production_cpu_host_gmres"
    }
}

fn requests_bernstein_two_level(plan: &fullmag_ir::FemFrequencyResponsePlanIR) -> bool {
    plan.solver_policy.as_ref().and_then(|p| p.preconditioner).is_some_and(|pc| {
        pc == fullmag_ir::FrequencyResponsePreconditionerIR::BernsteinTwoLevel || pc.is_bernstein_poisson()
    })
}

fn requests_bernstein_poisson(plan: &fullmag_ir::FemFrequencyResponsePlanIR) -> bool {
    plan.solver_policy.as_ref().and_then(|p| p.preconditioner)
        .is_some_and(fullmag_ir::FrequencyResponsePreconditionerIR::is_bernstein_poisson)
}

// Run before the coupled/periodic/GPU dispatch too. The full mapped-P2
// validation (material, mask, Q2 Jacobians and equilibrium) remains mandatory.
fn bernstein_two_level_rejection(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    resolved_use_gpu: Option<bool>,
) -> Option<String> {
    if let Some(policy) = &plan.solver_policy {
        if let Err(message) = policy.validate_preconditioner_workspace() {
            return Some(format!("{message}. fallback=none"));
        }
    }
    if !requests_bernstein_two_level(plan) {
        return None;
    }
    let coupled = requests_bernstein_poisson(plan);
    let kind = frequency_response_preconditioner_name(
        plan.solver_policy.as_ref().and_then(|p| p.preconditioner)?,
    );
    let reason = if coupled && plan.dg0_material.is_some() {
        "requires one uniform magnetic material"
    } else if plan.solver_policy.as_ref().and_then(|p| p.method)
        .is_some_and(|m| m != fullmag_ir::FrequencyResponseSolverMethodIR::Auto)
    {
        "requires solver_method=auto for production_cpu_host_gmres"
    } else if plan.fe_order != 2 || plan.mesh.quadratic_geometry.is_none() {
        "requires Bernstein P2 magnetization and Q2 Tet4 geometry"
    } else if plan.requested_device != fullmag_ir::ExecutionDevice::Cpu
        || resolved_use_gpu == Some(true) || plan.precision != fullmag_ir::ExecutionPrecision::Double
        || !cfg!(feature = "fem-native")
    {
        "requires explicit double-precision native FEM CPU"
    } else if !matches!(plan.frequencies_hz.values_hz.as_slice(), [f] if f.is_finite() && *f > 0.) {
        "requires one positive finite frequency"
    } else if !plan.magnetostatic_bc.is_open() || !plan.enable_demag || !plan.operator.include_demag
        || !plan.demag_realization.is_some_and(|d| d.is_poisson())
        || plan.domain_mesh_mode != fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir
        || !plan.periodic_constraint_sets.is_empty()
    {
        "requires shared air and open, nonperiodic Poisson magnetostatics"
    } else if !plan.enable_exchange || plan.external_field.is_none()
        || plan.operator.kind != fullmag_ir::EigenOperatorIR::LinearizedLlg
        || plan.include_mechanics || plan.mechanical_plan.is_some()
        || plan.equilibrium_mechanics.is_some() || plan.mechanical_damping_policy.is_some()
        || plan.excitation.spatial_profile.is_some()
        || (plan.dg0_material.is_none() && (!plan.material.exchange_stiffness.is_finite()
            || plan.material.exchange_stiffness <= 0.))
    {
        "requires linearized LLG, exchange, uniform field and drive without mechanics"
    } else {
        return None;
    };
    Some(format!("solver_preconditioner={kind} {reason}. fallback=none"))
}

fn frequency_response_solver_method_rejection_reason(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> Option<String> {
    frequency_response_solver_method_rejection_reason_for_device(plan, None)
}

fn frequency_response_solver_method_rejection_reason_for_device(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    resolved_use_gpu: Option<bool>,
) -> Option<String> {
    if let Some(reason) = bernstein_two_level_rejection(plan, resolved_use_gpu) {
        return Some(reason);
    }
    let Some(method) = plan.solver_policy.as_ref().and_then(|policy| policy.method) else {
        return None;
    };
    if method == fullmag_ir::FrequencyResponseSolverMethodIR::Auto {
        return None;
    }

    let gpu_eligible = match plan.requested_device {
        fullmag_ir::ExecutionDevice::Gpu => true,
        fullmag_ir::ExecutionDevice::Cpu => false,
        fullmag_ir::ExecutionDevice::Auto => resolved_use_gpu != Some(false),
    };
    let uses_periodic_airbox_schur = plan.magnetostatic_bc
        == fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0
        || plan.magnetostatic_bc == fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox;

    match method {
        fullmag_ir::FrequencyResponseSolverMethodIR::LagrangeDirectFp32 => {
            (!plan.is_lagrange_consistent() || gpu_eligible).then(|| "Lagrange P2 requires the native CPU engine".into())
        }
        fullmag_ir::FrequencyResponseSolverMethodIR::Auto => None,
        fullmag_ir::FrequencyResponseSolverMethodIR::GpuOperatorHostKrylov if gpu_eligible => None,
        fullmag_ir::FrequencyResponseSolverMethodIR::GpuSparseDirect if gpu_eligible => None,
        fullmag_ir::FrequencyResponseSolverMethodIR::GpuSparseDirect => Some(
            "solver_method=gpu_sparse_direct requires requested device gpu".to_string(),
        ),
        fullmag_ir::FrequencyResponseSolverMethodIR::SchurReduced if uses_periodic_airbox_schur => {
            None
        }
        fullmag_ir::FrequencyResponseSolverMethodIR::GpuOperatorHostKrylov => Some(
            "solver_method=gpu_operator_host_krylov requires requested device gpu".to_string(),
        ),
        fullmag_ir::FrequencyResponseSolverMethodIR::SchurReduced => Some(
            "solver_method=schur_reduced currently requires magnetostatic_bc=periodic_airbox_k0 or floquet_airbox".to_string(),
        ),
        fullmag_ir::FrequencyResponseSolverMethodIR::DenseReference => Some(
            "solver_method=dense_reference has no runtime implementation of the linearized LLG operator; use solver_method=auto"
                .to_string(),
        ),
        fullmag_ir::FrequencyResponseSolverMethodIR::CpuSparseDirect
        | fullmag_ir::FrequencyResponseSolverMethodIR::FullCoupledFieldSplit
        | fullmag_ir::FrequencyResponseSolverMethodIR::ModalReduced
        | fullmag_ir::FrequencyResponseSolverMethodIR::GpuDeviceKrylov => Some(format!(
            "solver_method={} is part of the frequency solver tree contract but is not implemented in the current runtime",
            frequency_response_solver_method_name(method)
        )),
    }
}

#[cfg(test)]
pub(crate) fn execute_fem_frequency_response_validation(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    output_dir: &Path,
    interrupt_requested: Option<&AtomicBool>,
    on_step: Option<&mut dyn FnMut(StepUpdate) -> StepAction>,
) -> Result<ExecutedRun, RunError> {
    let stage_asset = crate::types::StageFemMeshAsset::build_from_fem_frequency_response_plan(plan);
    execute_fem_frequency_response_validation_with_context(
        plan,
        &crate::types::FemStageExecutionContext::from_mesh_identity(stage_asset.identity),
        output_dir,
        interrupt_requested,
        on_step,
    )
}

#[cfg(test)]
pub(crate) fn execute_fem_frequency_response_validation_with_context(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    stage_context: &crate::types::FemStageExecutionContext,
    output_dir: &Path,
    interrupt_requested: Option<&AtomicBool>,
    on_step: Option<&mut dyn FnMut(StepUpdate) -> StepAction>,
) -> Result<ExecutedRun, RunError> {
    execute_fem_frequency_response_validation_with_artifact_context(
        plan,
        &[],
        stage_context,
        None,
        None,
        output_dir,
        interrupt_requested,
        on_step,
    )
}

/// The accepted FMR publisher requires the magnetic matrix-free solver and its
/// Cartesian field layout. Coupled native sweeps publish a different bundle.
pub fn validate_accepted_frequency_response_physics(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> Result<(), RunError> {
    if lagrange::requested(plan) {
        if let Some(reason) = lagrange::rejection(plan) {
            return Err(RunError { message: format!("{reason}. fallback=none") });
        }
    }
    if let Some(message) = bernstein_two_level_rejection(plan, None) {
        return Err(RunError { message });
    }
    if plan.include_mechanics || plan.mechanical_plan.is_some() {
        return Err(RunError {
            message: "accepted_coupled_driven_artifacts_unsupported: the accepted FEM worker publishes magnetic FMR artifacts; execute the coupled frequency response with the native study runner".into(),
        });
    }
    plan.uniaxial_response_ms().map_err(|message| RunError { message: message.into() })?;
    Ok(())
}

pub(crate) fn validate_frequency_response_artifact_identity(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    identity: Option<&FrequencyDomainArtifactIdentity>,
) -> Result<(), RunError> {
    let Some(identity) = identity else {
        return Ok(());
    };
    identity.validate().map_err(|error| RunError {
        message: format!("invalid frequency-domain artifact identity: {error}"),
    })?;
    validate_accepted_frequency_response_physics(plan)?;
    if plan.is_lagrange_consistent() { return Ok(()); }
    #[cfg(test)]
    if lifecycle_test_oscillator::selected(plan) {
        return Ok(());
    }
    #[cfg(not(feature = "fem-native"))]
    return Err(RunError {
        message: "exact FMR artifact identity for production requires native FEM; dense fallback is disabled".into(),
    });
    #[cfg(feature = "fem-native")]
    Ok(())
}

pub(crate) fn validate_coupled_driven_outputs(outputs: &[fullmag_ir::OutputIR], elastic_only: bool, tensor_fields: bool) -> Result<(), RunError> {
    use fullmag_ir::ResponseObservableIR::*;
    for output in outputs {
        let fullmag_ir::OutputIR::FrequencyResponseOutput { observable } = output else { continue };
        let reason = match observable {
            MComplex if elastic_only => "m_complex requires magnetic degrees of freedom",
            StrainComplex if !tensor_fields => "strain_complex requires export of the assembled harmonic strain operator",
            StressComplex if !tensor_fields => "stress_complex requires the assembled harmonic elastic, viscous and magnetoelastic stress",
            SusceptibilityTensor if elastic_only => "susceptibility_tensor requires magnetic degrees of freedom",
            ModeHybridizationIndex => "mode_hybridization_index is defined for eigenmodes; a forced response has no modal participation index",
            _ => continue,
        };
        return Err(RunError { message: format!("Unsupported coupled frequency_response output: {reason}") });
    }
    Ok(())
}

pub(crate) fn coupled_response_peak(components: impl IntoIterator<Item = [f64; 2]>)
    -> Result<(f64, Option<f64>, Option<usize>), RunError>
{
    let mut result = (0.0, None, None);
    for (index, [re, im]) in components.into_iter().enumerate() {
        let amplitude = re.hypot(im);
        if !amplitude.is_finite() {
            return Err(RunError { message: "Nonfinite component in coupled frequency_response".into() });
        }
        if amplitude > result.0 {
            result = (amplitude, Some(im.atan2(re)), Some(index));
        }
    }
    Ok(result)
}

pub(crate) fn coupled_driven_manifest_observables(elastic_only: bool, susceptibility: bool) -> Vec<serde_json::Value> {
    let mut observables = vec![
        serde_json::json!({"identity": "response_amplitude", "kind": "response_amplitude", "unit": if elastic_only { "m" } else { "1" }}),
        serde_json::json!({"identity": "absorbed_power_density", "kind": "absorbed_power", "unit": "W/m^3"}),
    ];
    if susceptibility {
        observables.push(serde_json::json!({"identity": "susceptibility_tensor", "kind": "susceptibility", "unit": "1"}));
    }
    observables
}

pub(crate) fn requests_coupled_susceptibility(outputs: &[fullmag_ir::OutputIR]) -> bool {
    outputs.iter().any(|output| matches!(output, fullmag_ir::OutputIR::FrequencyResponseOutput {
        observable: fullmag_ir::ResponseObservableIR::SusceptibilityTensor,
    }))
}

// Native records contain [chi(response,drive,real/imag), 3 SI residuals, V_FM].
pub(crate) fn publish_coupled_susceptibility(point: &mut serde_json::Value, record: &[f64; 22]) -> Result<(), RunError> {
    if record.iter().any(|value| !value.is_finite()) || record[21] <= 0.0 {
        return Err(RunError { message: "Invalid native coupled susceptibility or magnetic volume".into() });
    }
    let tensor: [[[f64; 2]; 3]; 3] = std::array::from_fn(|axis| std::array::from_fn(|drive| {
        let i = 2 * (3 * axis + drive);
        [record[i], record[i + 1]]
    }));
    point["susceptibility_tensor"] = serde_json::json!(tensor);
    point["susceptibility_tensor_provenance"] = serde_json::json!({
        "kind": "cartesian_si_susceptibility", "basis": "global_xyz", "full_tensor": true,
        "response_units": "dimensionless", "response_quantity": "delta_M_over_h_drive",
        "dimensionless_si_susceptibility": true, "ms_factor_applied": true,
        "component_pair_count": 9, "unit": "1", "axes": ["response", "drive", "complex"],
        "component_order": ["x", "y", "z"], "complex_order": ["real", "imag"],
        "drive_amplitude_a_per_m": 1.0, "time_convention": "exp_plus_i_omega_t",
        "normalization": "mean_magnetization_over_magnetic_volume",
        "magnetic_volume_m3": record[21], "column_max_block_residual": &record[18..21],
    });
    Ok(())
}

pub(crate) fn requests_displacement_field(outputs: &[fullmag_ir::OutputIR], elastic_only: bool) -> bool {
    outputs.iter().any(|output| matches!(
        output,
        fullmag_ir::OutputIR::FrequencyResponseOutput {
            observable: fullmag_ir::ResponseObservableIR::UComplex,
        }
    )) || (outputs.is_empty() && elastic_only)
}

fn parse_equilibrium_artifact_vectors(
    json_val: &serde_json::Value,
    expected_nodes: usize,
    path_str: &str,
) -> Result<Vec<[f64; 3]>, RunError> {
    let arr = if let Some(a) = json_val.as_array() {
        a
    } else if let Some(obj) = json_val.as_object() {
        obj.get("values")
            .or_else(|| obj.get("equilibrium_magnetization"))
            .or_else(|| obj.get("magnetization"))
            .or_else(|| obj.get("m0"))
            .or_else(|| obj.get("m"))
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| RunError {
                message: format!(
                    "FEM frequency response equilibrium artifact '{path_str}' JSON object must contain 'values', 'equilibrium_magnetization', 'magnetization', 'm0', or 'm' array"
                ),
            })?
    } else {
        return Err(RunError {
            message: format!(
                "FEM frequency response equilibrium artifact '{path_str}' must be a JSON array or object"
            ),
        });
    };
    let mut flat = Vec::with_capacity(expected_nodes * 3);
    for item in arr {
        if let Some(v) = item.as_f64() {
            flat.push(v);
        } else if let Some(inner) = item.as_array() {
            for elem in inner {
                let Some(v) = elem.as_f64() else {
                    return Err(RunError {
                        message: format!(
                            "FEM frequency response equilibrium artifact '{path_str}' contains a non-numeric nested entry"
                        ),
                    });
                };
                flat.push(v);
            }
        } else {
            return Err(RunError {
                message: format!(
                    "FEM frequency response equilibrium artifact '{path_str}' contains an unsupported array element"
                ),
            });
        }
    }
    if flat.len() != expected_nodes * 3 {
        return Err(RunError {
            message: format!(
                "FEM frequency response equilibrium artifact '{path_str}' length mismatch: got {} values, expected {} (3 * {} mesh nodes)",
                flat.len(),
                expected_nodes * 3,
                expected_nodes
            ),
        });
    }
    if let Some((idx, v)) = flat.iter().enumerate().find(|(_, v)| !v.is_finite()) {
        return Err(RunError {
            message: format!(
                "FEM frequency response equilibrium artifact '{path_str}' contains non-finite value {v} at index {idx}"
            ),
        });
    }
    Ok(flat
        .chunks_exact(3)
        .map(|xyz| [xyz[0], xyz[1], xyz[2]])
        .collect())
}

fn materialize_frequency_response_equilibrium_plan<'a>(
    plan: &'a fullmag_ir::FemFrequencyResponsePlanIR,
) -> Result<std::borrow::Cow<'a, fullmag_ir::FemFrequencyResponsePlanIR>, RunError> {
    if plan.is_lagrange_consistent() {
        if !plan.supports_accepted_equilibrium()
            || plan.mapped_uniform_handoff_sha256.as_deref() != Some(&mapped_uniform_handoff_sha256(plan)?)
        {
            return Err(RunError {
                message: "Lagrange P2 RF requires a matching tangent Newton handoff (mesh, basis, state, Ms, A, bias and boundary conditions)".into(),
            });
        }
        return Ok(std::borrow::Cow::Borrowed(plan));
    }
    match &plan.equilibrium {
        fullmag_ir::EquilibriumSourceIR::Provided => Ok(std::borrow::Cow::Borrowed(plan)),
        fullmag_ir::EquilibriumSourceIR::RelaxedInitialState => Err(RunError {
            message: "FEM frequency response requested equilibrium='relax', but no converged relaxation stage handoff was materialized; refusing to linearize around unrelaxed initial_magnetization".to_string(),
        }),
        fullmag_ir::EquilibriumSourceIR::Artifact { path } => {
            if plan.mesh.quadratic_geometry.is_some() {
                return Err(RunError {
                    message: "Raw equilibrium artifacts do not bind quadratic geometry. Use a layout-verified study handoff.".into(),
                });
            }
            let expected_nodes = plan.mesh.nodes.len();
            let max_bytes = (expected_nodes as u64)
                .saturating_mul(128)
                .saturating_add(256 * 1024)
                .max(1024 * 1024);
            let raw_bytes = crate::mechanical_equilibrium::read_validated_artifact_file_bytes(
                path,
                max_bytes,
                || {
                    format!(
                        "FEM frequency response equilibrium artifact could not be loaded as a regular file within an authorized workspace/storage root: '{path}'"
                    )
                },
                "equilibrium artifact",
            )?;
            let json_val: serde_json::Value =
                serde_json::from_slice(&raw_bytes).map_err(|err| RunError {
                    message: format!(
                        "FEM frequency response failed to parse equilibrium artifact '{path}' as JSON: {err}"
                    ),
                })?;
            let vectors = parse_equilibrium_artifact_vectors(&json_val, expected_nodes, path)?;
            let mut cloned = plan.clone();
            cloned.equilibrium_magnetization = vectors;
            cloned.equilibrium = fullmag_ir::EquilibriumSourceIR::Provided;
            let mag_nodes = frequency_response_magnetic_node_indices(&cloned).ok_or_else(|| {
                RunError {
                    message: format!(
                        "FEM frequency response equilibrium artifact '{path}' has no active magnetic nodes"
                    ),
                }
            })?;
            let mut is_mag = vec![false; expected_nodes];
            for &idx in &mag_nodes {
                is_mag[idx] = true;
            }
            for (idx, m) in cloned.equilibrium_magnetization.iter().enumerate() {
                let norm = dot3(*m, *m).sqrt();
                if is_mag[idx] {
                    if !norm.is_finite() || (norm - 1.0).abs() > 1.0e-5 {
                        return Err(RunError {
                            message: format!(
                                "FEM frequency response equilibrium artifact '{path}' magnetic node {idx} is not unit-normalized (norm={norm:.12e})"
                            ),
                        });
                    }
                } else if plan.domain_mesh_mode
                    == fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir
                    && norm > 1.0e-12
                {
                    return Err(RunError {
                        message: format!(
                            "FEM frequency response equilibrium artifact '{path}' non-magnetic node {idx} has non-zero magnetization (norm={norm:.12e})"
                        ),
                    });
                }
            }
            Ok(std::borrow::Cow::Owned(cloned))
        }
    }
}

/// All DG0 assembly and execution use the same material expansion and
/// independently verified control order. This does not start a solve.
fn validate_dg0_response_input(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    resolved_use_gpu: Option<bool>,
) -> Result<(), RunError> {
    let invalid = |message: &str| RunError {
        message: format!("Mapped DG0 RF: {message}. fallback=none"),
    };
    let data = plan.dg0_material.as_ref().ok_or_else(|| invalid("missing cell material"))?;
    if plan.requested_device != fullmag_ir::ExecutionDevice::Cpu || resolved_use_gpu == Some(true)
        || plan.precision != fullmag_ir::ExecutionPrecision::Double
        || plan.equilibrium_mechanics.is_some() || plan.mechanical_damping_policy.is_some()
        || plan.operator.kind != fullmag_ir::EigenOperatorIR::LinearizedLlg
        || !plan.enable_exchange || !plan.enable_demag || !plan.operator.include_demag
        || plan.external_field.is_none_or(|b| b.iter().any(|v| !v.is_finite()))
        || plan.domain_mesh_mode != fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir
        || !plan.demag_realization.is_some_and(|d| d.is_poisson())
        || !plan.mesh.element_markers.contains(&0) || data.regions.len() < 2
        || !matches!(plan.equilibrium, fullmag_ir::EquilibriumSourceIR::Provided)
        || plan.equilibrium_provenance.is_some()
        || !matches!(plan.damping_policy, fullmag_ir::EigenDampingPolicyIR::Include)
        || !plan.material.damping.is_finite() || plan.material.damping <= 0.
        || !plan.gyromagnetic_ratio.is_finite() || plan.gyromagnetic_ratio <= 0.
        || !plan.hmax.is_finite() || plan.hmax <= 0.
    {
        return Err(invalid("requires CPU linearized LLG, a PG-BB handoff, positive damping, exchange, constant field, multiple materials and shared airbox Poisson"));
    }
    if let Some(reason) = production_cpu_frequency_response_rejection_reason(plan) {
        return Err(invalid(reason));
    }
    if let Some(reason) = frequency_response_solver_method_rejection_reason_for_device(plan, Some(false)) {
        return Err(invalid(&reason));
    }
    let h = plan.excitation.field_au_per_m;
    if plan.excitation.spatial_profile.is_some() || !plan.excitation.phase_rad.is_finite()
        || !dot3(h,h).is_finite() || dot3(h,h) <= 0.
        || plan.frequencies_hz.values_hz.is_empty()
        || plan.frequencies_hz.values_hz.iter().any(|&v| !v.is_finite() || v <= 0.)
    {
        return Err(invalid("requires a finite uniform drive and positive frequencies"));
    }
    let digest = mapped_dg0_handoff_sha256(plan)?;
    if data.handoff_sha256.as_ref() != Some(&digest) {
        return Err(invalid("missing or stale layout-verified PG-BB equilibrium, field or material"));
    }
    Ok(())
}

fn validate_mapped_response_scope(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    resolved_use_gpu: Option<bool>,
) -> Result<(), RunError> {
    if plan.dg0_material.is_some() {
        validate_dg0_response_input(plan, resolved_use_gpu)?;
        // Keep public execution closed until the complete native P1/P2
        // field, phase and absorption qualification has a recorded pass.
        // The native test and the provider independently validate inputs.
        return Err(RunError {
            message: "DG0 RF requires a qualified two-material equilibrium and driven-response validation. fallback=none".into(),
        });
    }
    if plan.mesh.quadratic_geometry.is_none() {
        return Ok(());
    }
    if plan.requested_device != fullmag_ir::ExecutionDevice::Cpu || resolved_use_gpu == Some(true)
        || plan.operator.kind != fullmag_ir::EigenOperatorIR::LinearizedLlg
        || !plan.enable_exchange || !plan.enable_demag || !plan.operator.include_demag
        || plan.external_field.is_none_or(|b| b.iter().any(|v| !v.is_finite()))
        || plan.domain_mesh_mode != fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir
        || !plan.demag_realization.is_some_and(|d| d.is_poisson())
        || !plan.mesh.element_markers.contains(&0)
    {
        return Err(RunError {
            message: "Mapped RF requires explicit CPU linearized LLG, exchange, uniform field and shared-domain Poisson. fallback=none".into(),
        });
    }
    if !matches!(plan.equilibrium, fullmag_ir::EquilibriumSourceIR::Provided)
        || plan.equilibrium_provenance.is_some()
        || plan.mapped_uniform_handoff_sha256.as_ref() != Some(&mapped_uniform_handoff_sha256(plan)?)
    {
        return Err(RunError {
            message: "Mapped RF requires an unchanged PG-BB equilibrium for this field, material and geometry. Run relaxation before RF. fallback=none".into(),
        });
    }
    let mut body = plan.mesh.element_markers.iter().copied().filter(|&m| m != 0);
    if body.next().is_none_or(|first| body.any(|marker| marker != first)) {
        return Err(RunError {
            message: "Mapped RF requires a single magnetic body and explicit air. fallback=none".into(),
        });
    }
    if let Some(reason) = production_cpu_frequency_response_rejection_reason(plan) {
        return Err(RunError { message: format!("{reason}. fallback=none") });
    }
    Ok(())
}

pub(crate) fn execute_fem_frequency_response_validation_with_artifact_context(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    outputs: &[fullmag_ir::OutputIR],
    stage_context: &crate::types::FemStageExecutionContext,
    artifact_identity: Option<&FrequencyDomainArtifactIdentity>,
    resolved_use_gpu: Option<bool>,
    output_dir: &Path,
    interrupt_requested: Option<&AtomicBool>,
    on_step: Option<&mut dyn FnMut(StepUpdate) -> StepAction>,
) -> Result<ExecutedRun, RunError> {
    let materialized_plan = materialize_frequency_response_equilibrium_plan(plan)?;
    let plan = materialized_plan.as_ref();
    validate_frequency_response_artifact_identity(plan, artifact_identity)?;
    if lagrange::requested(plan) {
        validate_accepted_frequency_response_physics(plan)?;
        if resolved_use_gpu == Some(true) {
            return Err(RunError { message: "Lagrange P2 is CPU only. fallback=none".into() });
        }
        #[cfg(feature = "fem-native")]
        return lagrange::execute(plan, stage_context, artifact_identity, output_dir, interrupt_requested, on_step);
        #[cfg(not(feature = "fem-native"))]
        return Err(RunError { message: "Missing native Lagrange P2 solver. fallback=none".into() });
    }
    if let Some(message) = bernstein_two_level_rejection(plan, resolved_use_gpu) {
        return Err(RunError { message });
    }
    if plan.mesh.quadratic_geometry.is_some() || plan.dg0_material.is_some() {
        validate_mapped_response_scope(plan, resolved_use_gpu)?;
    } else if plan.fe_order == 2 && !plan.include_mechanics && plan.mechanical_plan.is_none() {
        if resolved_use_gpu == Some(true) {
            return Err(RunError { message: "P2 RF cannot execute on the selected GPU".into() });
        }
        if let Some(reason) = production_cpu_frequency_response_rejection_reason(plan) {
            return Err(RunError { message: reason.into() });
        }
    }
    crate::validate_fem_frequency_response_mechanics_execution_support(plan)?;
    if plan.include_mechanics || plan.mechanical_plan.is_some() {
        crate::fem::magnon_polaron::validate_harmonic_element_topology(plan, outputs)?;
        validate_coupled_driven_outputs(outputs, plan.is_elastic_only(), true)?;
        let write_u_complex = requests_displacement_field(outputs, plan.is_elastic_only());
        let executed = crate::fem::magnon_polaron::execute_fem_coupled_magnon_polaron_frequency_response(
            plan,
            outputs,
            write_u_complex,
            requests_coupled_susceptibility(outputs),
            resolved_use_gpu,
            output_dir,
        )?;
        let _ = crate::eigen::write_fmr_analysis_artifacts_from_native_sweep_json(
            output_dir,
            plan.frequencies_hz.values_hz.len(),
            executed.result.status == crate::types::RunStatus::Cancelled,
        );
        return Ok(executed);
    }
    // Plans supplied directly by callers may not have passed the planner.
    plan.uniaxial_response_ms().map_err(|message| RunError { message: message.into() })?;
    let fem_mesh_generation_id = stage_context.generation_id();
    #[cfg(feature = "fem-native")]
    let mut on_step = on_step;

    if plan.frequencies_hz.values_hz.is_empty() {
        return Err(RunError {
            message: "FEM frequency response requires at least one frequency point".to_string(),
        });
    }
    if plan
        .frequencies_hz
        .values_hz
        .iter()
        .any(|frequency| !frequency.is_finite() || *frequency <= 0.0)
    {
        return Err(RunError {
            message: "FEM frequency response frequencies must be finite and positive".to_string(),
        });
    }
    #[cfg(test)]
    if lifecycle_test_oscillator::selected(plan) {
        return lifecycle_test_oscillator::execute(
            plan,
            artifact_identity,
            output_dir,
            interrupt_requested,
            on_step,
            fem_mesh_generation_id,
        );
    }
    if let Some(reason) =
        frequency_response_solver_method_rejection_reason_for_device(plan, resolved_use_gpu)
    {
        return Err(RunError {
            message: format!("FEM frequency response solver method is unavailable: {reason}"),
        });
    }
    #[cfg(feature = "fem-native")]
    return try_execute_fem_frequency_response_native_production_cpu(
        plan,
        artifact_identity,
        resolved_use_gpu,
        output_dir,
        interrupt_requested,
        &mut on_step,
        &fem_mesh_generation_id,
    );
    #[cfg(not(feature = "fem-native"))]
    {
        let _ = (output_dir, interrupt_requested, on_step, fem_mesh_generation_id);
        Err(native_frequency_response_required_error(plan))
    }
}

#[cfg(not(feature = "fem-native"))]
fn native_frequency_response_required_error(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> RunError {
    if plan.magnetostatic_bc == fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0 {
        return RunError {
            message: "FEM frequency response magnetostatic_bc=periodic_airbox_k0 requires the native FEM production frequency-domain solver with the demag tangent-with-potential provider; dense validation fallback is disabled because it would not solve the requested coupled delta_m/delta_phi operator.".to_string(),
        };
    }
    let physics_detail = production_cpu_frequency_response_rejection_reason(plan)
        .map(|reason| format!(" Requested physics: {reason}."))
        .unwrap_or_default();
    RunError {
        message: format!(
            "FEM frequency response production execution requires native FEM; dense validation fallback is disabled.{physics_detail}"
        ),
    }
}

#[cfg(any(feature = "fem-native", test))]
fn native_frequency_response_progress_update(
    fem_mesh_generation_id: Option<String>,
    progress: NativeFrequencyDomainProgress,
    frequency_range_hz: Option<(f64, f64)>,
    drive_norm: f64,
    demag_enabled: bool,
    periodic_airbox_demag: bool,
    floquet_airbox_demag: bool,
) -> StepUpdate {
    let mut progress_scalars = std::collections::HashMap::new();
    progress_scalars.insert(
        "frequency_index".to_string(),
        progress.frequency_index as f64,
    );
    progress_scalars.insert(
        "completed_frequency_count".to_string(),
        progress.completed_frequency_count as f64,
    );
    progress_scalars.insert(
        "total_frequency_count".to_string(),
        progress.total_frequency_count as f64,
    );
    progress_scalars.insert("iteration".to_string(), progress.iteration_count as f64);
    let max_iterations_for_frequency = native_frequency_response_max_iterations_for_progress();
    progress_scalars.insert(
        "max_iterations_for_frequency".to_string(),
        max_iterations_for_frequency as f64,
    );
    let current_frequency_solve_fraction = frequency_response_current_solve_fraction(
        progress.iteration_count,
        max_iterations_for_frequency,
        progress.converged,
    );
    progress_scalars.insert(
        "current_frequency_solve_fraction".to_string(),
        current_frequency_solve_fraction,
    );
    progress_scalars.insert("frequency_hz".to_string(), progress.frequency_hz);
    if let Some((min_hz, max_hz)) = frequency_range_hz {
        progress_scalars.insert("frequency_min_hz".to_string(), min_hz);
        progress_scalars.insert("frequency_max_hz".to_string(), max_hz);
    }
    progress_scalars.insert("residual_l2_norm".to_string(), progress.residual_l2_norm);
    progress_scalars.insert(
        "relative_residual_l2_norm".to_string(),
        progress.relative_residual_l2_norm,
    );
    progress_scalars.insert("converged".to_string(), progress.converged as u8 as f64);
    progress_scalars.insert(
        "percent".to_string(),
        native_frequency_response_progress_percent(
            progress.frequency_index,
            progress.completed_frequency_count,
            progress.total_frequency_count,
            current_frequency_solve_fraction,
        ),
    );
    progress_scalars.insert("phase_solving_frequency_point".to_string(), 1.0);
    insert_frequency_response_demag_progress_scalars(
        &mut progress_scalars,
        demag_enabled,
        periodic_airbox_demag,
        floquet_airbox_demag,
    );
    let mut per_object_scalars = std::collections::HashMap::new();
    per_object_scalars.insert(
        "fem_frequency_response_progress".to_string(),
        progress_scalars,
    );

    StepUpdate {
        coupled_checkpoint: None,
        stats: StepStats {
            step: progress.completed_frequency_count,
            time: 0.0,
            dt: 0.0,
            max_h_eff: drive_norm,
            per_object_scalars,
            ..StepStats::default()
        },
        grid: [0, 0, 0],
        fem_mesh_generation_id,
        magnetization: None,
        preview_field: None,
        cached_preview_fields: None,
        hysteresis_field_m_t: None,
        hysteresis_point_index: None,
        hysteresis_settle_step_index: None,
        hysteresis_settle_step_kind: None,
        hysteresis_settle_step_method: None,
        scalar_row_due: true,
        terminal_field_snapshot: false,
        finished: false,
        magnetization_carrier: None,
    }
}

#[cfg(any(feature = "fem-native", test))]
fn insert_frequency_response_demag_progress_scalars(
    progress_scalars: &mut std::collections::HashMap<String, f64>,
    demag_enabled: bool,
    periodic_airbox_demag: bool,
    floquet_airbox_demag: bool,
) {
    if demag_enabled {
        progress_scalars.insert("demag_enabled".to_string(), 1.0);
    }
    if periodic_airbox_demag {
        progress_scalars.insert("demag_periodic_airbox_k0".to_string(), 1.0);
    }
    if floquet_airbox_demag {
        progress_scalars.insert("demag_floquet_airbox".to_string(), 1.0);
    }
}

#[cfg(any(feature = "fem-native", test))]
fn frequency_response_range_hz(frequencies_hz: &[f64]) -> Option<(f64, f64)> {
    let mut iter = frequencies_hz
        .iter()
        .copied()
        .filter(|value| value.is_finite() && *value > 0.0);
    let first = iter.next()?;
    let (min_hz, max_hz) = iter.fold((first, first), |(min_hz, max_hz), value| {
        (min_hz.min(value), max_hz.max(value))
    });
    Some((min_hz, max_hz))
}

#[cfg(any(feature = "fem-native", test))]
fn first_frequency_response_hz(frequencies_hz: &[f64]) -> Option<f64> {
    frequencies_hz
        .iter()
        .copied()
        .find(|value| value.is_finite() && *value > 0.0)
}

#[cfg(feature = "fem-native")]
fn frequency_response_demag_mode(
    demag_enabled: bool,
    periodic_airbox_demag: bool,
    floquet_airbox_demag: bool,
) -> Option<&'static str> {
    if periodic_airbox_demag {
        Some("periodic_airbox_k0")
    } else if floquet_airbox_demag {
        Some("floquet_airbox")
    } else if demag_enabled {
        Some("enabled")
    } else {
        None
    }
}

#[cfg(any(feature = "fem-native", test))]
fn frequency_response_progress_percent(
    completed_frequency_count: u64,
    total_frequency_count: u64,
) -> f64 {
    if total_frequency_count == 0 {
        0.0
    } else {
        ((completed_frequency_count as f64 / total_frequency_count as f64) * 100.0)
            .clamp(0.0, 100.0)
    }
}

#[cfg(any(feature = "fem-native", test))]
fn native_frequency_response_progress_percent(
    frequency_index: u64,
    completed_frequency_count: u64,
    total_frequency_count: u64,
    current_frequency_solve_fraction: f64,
) -> f64 {
    if total_frequency_count == 0 {
        return 0.0;
    }
    let completed_before_current = completed_frequency_count.min(frequency_index);
    let effective_completed =
        completed_before_current as f64 + current_frequency_solve_fraction.clamp(0.0, 1.0);
    ((effective_completed / total_frequency_count as f64) * 100.0).clamp(0.0, 100.0)
}

#[cfg(any(feature = "fem-native", test))]
fn frequency_response_current_solve_fraction(
    iteration_count: u64,
    max_iterations_for_frequency: u64,
    converged: bool,
) -> f64 {
    if converged {
        return 1.0;
    }
    if max_iterations_for_frequency == 0 {
        return 0.0;
    }
    (iteration_count as f64 / max_iterations_for_frequency as f64).clamp(0.0, 1.0)
}

#[cfg(any(feature = "fem-native", test))]
fn native_frequency_response_max_iterations_for_progress() -> u64 {
    if let Some(max_iterations) = THREAD_FREQUENCY_RESPONSE_MAX_ITERATIONS.with(|slot| slot.get()) {
        return max_iterations;
    }
    env_positive_u64_alias(
        "FULLMAG_FEM_FREQUENCY_RESPONSE_MAX_ITERATIONS",
        "FULLMAG_FMR_RESPONSE_MAX_ITERATIONS",
        8192,
    )
}

#[cfg(any(feature = "fem-native", test))]
fn env_positive_u64_alias(primary: &str, alias: &str, fallback: u64) -> u64 {
    std::env::var(primary)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value > 0)
        .or_else(|| {
            std::env::var(alias)
                .ok()
                .and_then(|value| value.parse::<u64>().ok())
                .filter(|value| *value > 0)
        })
        .unwrap_or(fallback)
}

#[cfg(any(feature = "fem-native", test))]
#[allow(dead_code)]
fn env_positive_f64_alias(primary: &str, alias: &str, fallback: f64) -> f64 {
    std::env::var(primary)
        .ok()
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value > 0.0)
        .or_else(|| {
            std::env::var(alias)
                .ok()
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite() && *value > 0.0)
        })
        .unwrap_or(fallback)
}

/// Inner Poisson tolerance when the study does not author a demag policy.
/// Every Krylov step applies this solve, so its error bounds the residual the
/// outer solve can reach. Keep it well below the 1e-6 response default.
#[cfg(any(feature = "fem-native", test))]
const FREQUENCY_RESPONSE_DEFAULT_DEMAG_RTOL: f64 = 1.0e-10;

/// Inner Poisson iteration limit when the study does not author a demag policy.
/// A rejected warm start and its cold retry share this limit, so a fine
/// periodic mesh needs more than the 500 iterations of the general policy.
#[cfg(any(feature = "fem-native", test))]
const FREQUENCY_RESPONSE_DEFAULT_DEMAG_MAX_ITERATIONS: u32 = 2000;

#[cfg(any(feature = "fem-native", test))]
fn default_frequency_response_demag_solver_policy() -> fullmag_ir::FemLinearSolverPolicy {
    fullmag_ir::FemLinearSolverPolicy {
        rtol: FREQUENCY_RESPONSE_DEFAULT_DEMAG_RTOL,
        max_iterations: FREQUENCY_RESPONSE_DEFAULT_DEMAG_MAX_ITERATIONS,
        ..Default::default()
    }
}

#[cfg(any(feature = "fem-native", test))]
fn frequency_response_demag_solver_policy_with_overrides(
    policy: Option<fullmag_ir::FemLinearSolverPolicy>,
    rtol_override: Option<f64>,
    max_iterations_override: Option<u64>,
) -> Option<fullmag_ir::FemLinearSolverPolicy> {
    let mut policy = policy.unwrap_or_else(default_frequency_response_demag_solver_policy);
    if let Some(rtol) = rtol_override.filter(|value| value.is_finite() && *value > 0.0) {
        policy.rtol = rtol;
    }
    if let Some(max_iterations) = max_iterations_override.filter(|value| *value > 0) {
        policy.max_iterations = max_iterations.min(u64::from(u32::MAX)) as u32;
    }
    Some(policy)
}

#[cfg(any(feature = "fem-native", test))]
#[allow(dead_code)]
fn frequency_response_demag_solver_policy(
    policy: Option<fullmag_ir::FemLinearSolverPolicy>,
) -> Option<fullmag_ir::FemLinearSolverPolicy> {
    let base = policy.unwrap_or_else(default_frequency_response_demag_solver_policy);
    let rtol = env_positive_f64_alias(
        "FULLMAG_FEM_FREQUENCY_RESPONSE_DEMAG_RTOL",
        "FULLMAG_FMR_DEMAG_RTOL",
        base.rtol,
    );
    let max_iterations = env_positive_u64_alias(
        "FULLMAG_FEM_FREQUENCY_RESPONSE_DEMAG_MAX_ITERATIONS",
        "FULLMAG_FMR_DEMAG_MAX_ITERATIONS",
        u64::from(base.max_iterations),
    );
    frequency_response_demag_solver_policy_with_overrides(
        Some(base),
        Some(rtol),
        Some(max_iterations),
    )
}

#[cfg(any(feature = "fem-native", test))]
fn write_frequency_response_progress_artifact(
    output_dir: &Path,
    status: &str,
    state: &str,
    total_frequency_points: usize,
    completed_frequency_points: u64,
    written_frequency_point_artifacts: u64,
    current_frequency_hz: Option<f64>,
    frequency_range_hz: Option<(f64, f64)>,
    demag_mode: Option<&str>,
    latest_artifact_manifest_path: Option<&str>,
    metadata: FrequencyResponseProgressMetadata<'_>,
) -> std::io::Result<()> {
    let response_dir = output_dir.join("response");
    std::fs::create_dir_all(&response_dir)?;
    let partial_artifacts_available = written_frequency_point_artifacts > 0;
    let progress_json = serde_json::json!({
        "schema_version": "frequency_domain_sweep_progress.v1",
        "status": status,
        "state": state,
        "complete": false,
        "total_frequency_points": total_frequency_points,
        "completed_frequency_points": completed_frequency_points,
        "written_frequency_point_artifacts": written_frequency_point_artifacts,
        "current_frequency_hz": current_frequency_hz,
        "frequency_min_hz": frequency_range_hz.map(|range| range.0),
        "frequency_max_hz": frequency_range_hz.map(|range| range.1),
        "partial_artifacts_available": partial_artifacts_available,
        "latest_artifact_manifest_path": latest_artifact_manifest_path,
        "demag_mode": demag_mode,
        "solver_method": metadata.solver_method,
        "solver_preconditioner": metadata.solver_preconditioner,
    })
    .to_string();
    let progress_artifact = serde_json::json!({
        "schema_version": "frequency_domain_sweep_progress.v1",
        "status": status,
        "state": state,
        "complete": false,
        "total_frequency_points": total_frequency_points,
        "completed_frequency_points": completed_frequency_points,
        "written_frequency_point_artifacts": written_frequency_point_artifacts,
        "current_frequency_hz": current_frequency_hz,
        "frequency_min_hz": frequency_range_hz.map(|range| range.0),
        "frequency_max_hz": frequency_range_hz.map(|range| range.1),
        "partial_artifacts_available": partial_artifacts_available,
        "latest_artifact_manifest_path": latest_artifact_manifest_path,
        "missing_reason": null,
        "demag_mode": demag_mode,
        "solver_method": metadata.solver_method,
        "solver_preconditioner": metadata.solver_preconditioner,
        "progress_json": progress_json,
    });
    std::fs::write(
        response_dir.join("progress.v1.json"),
        serde_json::to_vec_pretty(&progress_artifact).expect("progress JSON should serialize"),
    )
}

#[cfg(any(feature = "fem-native", test))]
fn write_native_frequency_response_progress_artifact(
    output_dir: &Path,
    progress: NativeFrequencyDomainProgress,
    demag_mode: Option<&str>,
    frequency_range_hz: Option<(f64, f64)>,
    metadata: FrequencyResponseProgressMetadata<'_>,
) -> std::io::Result<()> {
    let response_dir = output_dir.join("response");
    std::fs::create_dir_all(&response_dir)?;
    let completed_frequency_points = progress.completed_frequency_count;
    let written_frequency_point_artifacts = 0;
    let partial_artifacts_available = written_frequency_point_artifacts > 0;
    let max_iterations_for_frequency = native_frequency_response_max_iterations_for_progress();
    let current_frequency_solve_fraction = frequency_response_current_solve_fraction(
        progress.iteration_count,
        max_iterations_for_frequency,
        progress.converged,
    );
    let progress_json_value = serde_json::json!({
        "schema_version": "frequency_domain_sweep_progress.v1",
        "status": "running",
        "state": "solving_frequency",
        "complete": false,
        "total_frequency_points": progress.total_frequency_count,
        "completed_frequency_points": completed_frequency_points,
        "written_frequency_point_artifacts": written_frequency_point_artifacts,
        "current_frequency_hz": progress.frequency_hz,
        "frequency_min_hz": frequency_range_hz.map(|range| range.0),
        "frequency_max_hz": frequency_range_hz.map(|range| range.1),
        "partial_artifacts_available": partial_artifacts_available,
        "latest_artifact_manifest_path": null,
        "native_frequency_index": progress.frequency_index,
        "native_iteration_count": progress.iteration_count,
        "native_max_iterations_for_frequency": max_iterations_for_frequency,
        "native_current_frequency_solve_fraction": current_frequency_solve_fraction,
        "native_residual_l2_norm": progress.residual_l2_norm,
        "native_relative_residual_l2_norm": progress.relative_residual_l2_norm,
        "native_converged": progress.converged,
        "demag_mode": demag_mode,
        "solver_method": metadata.solver_method,
        "solver_preconditioner": metadata.solver_preconditioner,
    });
    let progress_artifact = serde_json::json!({
        "schema_version": "frequency_domain_sweep_progress.v1",
        "status": "running",
        "state": "solving_frequency",
        "complete": false,
        "total_frequency_points": progress.total_frequency_count,
        "completed_frequency_points": completed_frequency_points,
        "written_frequency_point_artifacts": written_frequency_point_artifacts,
        "current_frequency_hz": progress.frequency_hz,
        "frequency_min_hz": frequency_range_hz.map(|range| range.0),
        "frequency_max_hz": frequency_range_hz.map(|range| range.1),
        "partial_artifacts_available": partial_artifacts_available,
        "latest_artifact_manifest_path": null,
        "missing_reason": null,
        "native_frequency_index": progress.frequency_index,
        "native_iteration_count": progress.iteration_count,
        "native_max_iterations_for_frequency": max_iterations_for_frequency,
        "native_current_frequency_solve_fraction": current_frequency_solve_fraction,
        "native_residual_l2_norm": progress.residual_l2_norm,
        "native_relative_residual_l2_norm": progress.relative_residual_l2_norm,
        "native_converged": progress.converged,
        "demag_mode": demag_mode,
        "solver_method": metadata.solver_method,
        "solver_preconditioner": metadata.solver_preconditioner,
        "progress_json": progress_json_value.to_string(),
    });
    std::fs::write(
        response_dir.join("progress.v1.json"),
        serde_json::to_vec_pretty(&progress_artifact)
            .expect("native progress JSON should serialize"),
    )
}

#[cfg(any(feature = "fem-native", test))]
fn frequency_response_artifact_manifest_progress_path(
    output_dir: &Path,
    manifest_path: &str,
) -> String {
    let manifest_path = Path::new(manifest_path);
    manifest_path
        .strip_prefix(output_dir)
        .unwrap_or(manifest_path)
        .to_string_lossy()
        .replace('\\', "/")
}

#[cfg(any(feature = "fem-native", test))]
fn preserve_native_frequency_response_progress_artifact(
    output_dir: &Path,
    progress: NativeFrequencyDomainProgress,
    demag_mode: Option<&str>,
    frequency_range_hz: Option<(f64, f64)>,
    final_status: NativeFrequencyDomainStatus,
    written_frequency_point_artifacts: u64,
    latest_artifact_manifest_path: Option<&str>,
    metadata: FrequencyResponseProgressMetadata<'_>,
) -> std::io::Result<()> {
    let progress_path = output_dir.join("response/progress.v1.json");
    if !progress_path.is_file() {
        write_native_frequency_response_progress_artifact(
            output_dir,
            progress,
            demag_mode,
            frequency_range_hz,
            metadata,
        )?;
    }
    let mut progress_artifact: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&progress_path)?)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    let Some(progress_object) = progress_artifact.as_object_mut() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "frequency-response progress artifact must be a JSON object",
        ));
    };
    let final_progress_status = native_frequency_domain_progress_status(final_status);
    let final_progress_state = native_frequency_domain_progress_state(final_status);
    let final_progress_complete = final_status == NativeFrequencyDomainStatus::Ok;
    let final_completed_frequency_points = if final_progress_complete {
        progress.total_frequency_count
    } else {
        progress.completed_frequency_count
    };
    let final_written_frequency_point_artifacts = if final_progress_complete {
        progress.total_frequency_count
    } else {
        written_frequency_point_artifacts
    };
    progress_object.insert(
        "status".to_string(),
        serde_json::json!(final_progress_status),
    );
    progress_object.insert("state".to_string(), serde_json::json!(final_progress_state));
    progress_object.insert(
        "complete".to_string(),
        serde_json::json!(final_progress_complete),
    );
    progress_object.insert(
        "total_frequency_points".to_string(),
        serde_json::json!(progress.total_frequency_count),
    );
    progress_object.insert(
        "completed_frequency_points".to_string(),
        serde_json::json!(final_completed_frequency_points),
    );
    progress_object.insert(
        "native_frequency_index".to_string(),
        serde_json::json!(progress.frequency_index),
    );
    progress_object.insert(
        "native_iteration_count".to_string(),
        serde_json::json!(progress.iteration_count),
    );
    let max_iterations_for_frequency = native_frequency_response_max_iterations_for_progress();
    let current_frequency_solve_fraction = frequency_response_current_solve_fraction(
        progress.iteration_count,
        max_iterations_for_frequency,
        progress.converged,
    );
    progress_object.insert(
        "native_max_iterations_for_frequency".to_string(),
        serde_json::json!(max_iterations_for_frequency),
    );
    progress_object.insert(
        "native_current_frequency_solve_fraction".to_string(),
        serde_json::json!(current_frequency_solve_fraction),
    );
    progress_object.insert(
        "native_residual_l2_norm".to_string(),
        serde_json::json!(progress.residual_l2_norm),
    );
    progress_object.insert(
        "native_relative_residual_l2_norm".to_string(),
        serde_json::json!(progress.relative_residual_l2_norm),
    );
    progress_object.insert(
        "native_converged".to_string(),
        serde_json::json!(progress.converged),
    );
    if let Some(demag_mode) = demag_mode {
        progress_object.insert("demag_mode".to_string(), serde_json::json!(demag_mode));
    }
    if let Some(solver_method) = metadata.solver_method {
        progress_object.insert(
            "solver_method".to_string(),
            serde_json::json!(solver_method),
        );
    }
    if let Some(solver_preconditioner) = metadata.solver_preconditioner {
        progress_object.insert(
            "solver_preconditioner".to_string(),
            serde_json::json!(solver_preconditioner),
        );
    }
    progress_object
        .entry("current_frequency_hz".to_string())
        .or_insert_with(|| serde_json::json!(progress.frequency_hz));
    if let Some((min_hz, max_hz)) = frequency_range_hz {
        progress_object.insert("frequency_min_hz".to_string(), serde_json::json!(min_hz));
        progress_object.insert("frequency_max_hz".to_string(), serde_json::json!(max_hz));
    }
    progress_object.insert(
        "written_frequency_point_artifacts".to_string(),
        serde_json::json!(final_written_frequency_point_artifacts),
    );
    let partial_artifacts_available =
        final_written_frequency_point_artifacts > 0 || latest_artifact_manifest_path.is_some();
    progress_object.insert(
        "partial_artifacts_available".to_string(),
        serde_json::json!(partial_artifacts_available),
    );
    let latest_artifact_manifest_progress_path = latest_artifact_manifest_path
        .map(|path| frequency_response_artifact_manifest_progress_path(output_dir, path));
    if let Some(path) = latest_artifact_manifest_path {
        progress_object.insert(
            "latest_artifact_manifest_path".to_string(),
            serde_json::json!(latest_artifact_manifest_progress_path
                .as_deref()
                .unwrap_or(path)),
        );
    }

    let mut progress_json_value = if let Some(raw_progress_json) = progress_object
        .get("progress_json")
        .and_then(|value| value.as_str())
    {
        serde_json::from_str(raw_progress_json).unwrap_or_else(|_| serde_json::json!({}))
    } else {
        serde_json::json!({})
    };
    let progress_json_object = progress_json_value.as_object_mut().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "frequency-response progress_json must be a JSON object string",
        )
    })?;
    progress_json_object.insert(
        "schema_version".to_string(),
        serde_json::json!("frequency_domain_sweep_progress.v1"),
    );
    progress_json_object.insert("state".to_string(), serde_json::json!(final_progress_state));
    progress_json_object.insert(
        "status".to_string(),
        serde_json::json!(final_progress_status),
    );
    progress_json_object.insert(
        "complete".to_string(),
        serde_json::json!(final_progress_complete),
    );
    progress_json_object.insert(
        "total_frequency_points".to_string(),
        progress_object
            .get("total_frequency_points")
            .cloned()
            .unwrap_or_else(|| serde_json::json!(progress.total_frequency_count)),
    );
    progress_json_object.insert(
        "completed_frequency_points".to_string(),
        progress_object
            .get("completed_frequency_points")
            .cloned()
            .unwrap_or_else(|| serde_json::json!(progress.completed_frequency_count)),
    );
    progress_json_object.insert(
        "written_frequency_point_artifacts".to_string(),
        progress_object
            .get("written_frequency_point_artifacts")
            .cloned()
            .unwrap_or_else(|| serde_json::json!(progress.completed_frequency_count)),
    );
    progress_json_object.insert(
        "current_frequency_hz".to_string(),
        progress_object
            .get("current_frequency_hz")
            .cloned()
            .unwrap_or_else(|| serde_json::json!(progress.frequency_hz)),
    );
    if let Some(frequency_min_hz) = progress_object.get("frequency_min_hz").cloned() {
        progress_json_object.insert("frequency_min_hz".to_string(), frequency_min_hz);
    }
    if let Some(frequency_max_hz) = progress_object.get("frequency_max_hz").cloned() {
        progress_json_object.insert("frequency_max_hz".to_string(), frequency_max_hz);
    }
    progress_json_object.insert(
        "partial_artifacts_available".to_string(),
        progress_object
            .get("partial_artifacts_available")
            .cloned()
            .unwrap_or_else(|| serde_json::json!(progress.completed_frequency_count > 0)),
    );
    progress_json_object.insert(
        "latest_artifact_manifest_path".to_string(),
        progress_object
            .get("latest_artifact_manifest_path")
            .cloned()
            .unwrap_or(serde_json::Value::Null),
    );
    progress_json_object.insert(
        "native_frequency_index".to_string(),
        serde_json::json!(progress.frequency_index),
    );
    progress_json_object.insert(
        "native_iteration_count".to_string(),
        serde_json::json!(progress.iteration_count),
    );
    progress_json_object.insert(
        "native_max_iterations_for_frequency".to_string(),
        serde_json::json!(max_iterations_for_frequency),
    );
    progress_json_object.insert(
        "native_current_frequency_solve_fraction".to_string(),
        serde_json::json!(current_frequency_solve_fraction),
    );
    progress_json_object.insert(
        "native_residual_l2_norm".to_string(),
        serde_json::json!(progress.residual_l2_norm),
    );
    progress_json_object.insert(
        "native_relative_residual_l2_norm".to_string(),
        serde_json::json!(progress.relative_residual_l2_norm),
    );
    progress_json_object.insert(
        "native_converged".to_string(),
        serde_json::json!(progress.converged),
    );
    if let Some(demag_mode) = demag_mode {
        progress_json_object.insert("demag_mode".to_string(), serde_json::json!(demag_mode));
    } else if let Some(existing_demag_mode) = progress_object.get("demag_mode").cloned() {
        progress_json_object.insert("demag_mode".to_string(), existing_demag_mode);
    }
    if let Some(solver_method) = metadata.solver_method {
        progress_json_object.insert(
            "solver_method".to_string(),
            serde_json::json!(solver_method),
        );
    } else if let Some(existing_solver_method) = progress_object.get("solver_method").cloned() {
        progress_json_object.insert("solver_method".to_string(), existing_solver_method);
    }
    if let Some(solver_preconditioner) = metadata.solver_preconditioner {
        progress_json_object.insert(
            "solver_preconditioner".to_string(),
            serde_json::json!(solver_preconditioner),
        );
    } else if let Some(existing_solver_preconditioner) =
        progress_object.get("solver_preconditioner").cloned()
    {
        progress_json_object.insert(
            "solver_preconditioner".to_string(),
            existing_solver_preconditioner,
        );
    }
    progress_object.insert(
        "progress_json".to_string(),
        serde_json::json!(progress_json_value.to_string()),
    );
    std::fs::write(
        progress_path,
        serde_json::to_vec_pretty(&progress_artifact)
            .expect("preserved native progress JSON should serialize"),
    )
}

#[cfg(any(feature = "fem-native", test))]
fn write_initial_frequency_response_progress_artifact(
    output_dir: &Path,
    frequencies_hz: &[f64],
    demag_mode: Option<&str>,
    metadata: FrequencyResponseProgressMetadata<'_>,
) -> std::io::Result<()> {
    write_frequency_response_progress_artifact(
        output_dir,
        "running",
        "running",
        frequencies_hz.len(),
        0,
        0,
        first_frequency_response_hz(frequencies_hz),
        frequency_response_range_hz(frequencies_hz),
        demag_mode,
        None,
        metadata,
    )
}

#[cfg(any(feature = "fem-native", test))]
fn interrupted_frequency_response_point_artifact_count(output_dir: &Path) -> u64 {
    let frequency_points_dir = output_dir.join("response/frequency_points");
    let Ok(entries) = std::fs::read_dir(frequency_points_dir) else {
        return 0;
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with("frequency_") && name.ends_with(".json"))
        })
        .count() as u64
}

#[cfg(any(feature = "fem-native", test))]
fn write_interrupted_frequency_response_progress_artifact(
    output_dir: &Path,
    frequencies_hz: &[f64],
    demag_mode: Option<&str>,
    metadata: FrequencyResponseProgressMetadata<'_>,
) -> std::io::Result<()> {
    let written_frequency_point_artifacts =
        interrupted_frequency_response_point_artifact_count(output_dir);
    write_frequency_response_progress_artifact(
        output_dir,
        "interrupted",
        "interrupted",
        frequencies_hz.len(),
        written_frequency_point_artifacts,
        written_frequency_point_artifacts,
        first_frequency_response_hz(frequencies_hz),
        frequency_response_range_hz(frequencies_hz),
        demag_mode,
        None,
        metadata,
    )
}

#[cfg(any(feature = "fem-native", test))]
fn preserve_interrupted_frequency_response_progress_artifact_if_needed(
    output_dir: &Path,
    frequencies_hz: &[f64],
    demag_mode: Option<&str>,
    status: NativeFrequencyDomainStatus,
    metadata: FrequencyResponseProgressMetadata<'_>,
) -> std::io::Result<()> {
    let has_legacy_manifest = output_dir.join("response/artifact_manifest.json").is_file();
    let has_frequency_domain_manifest = output_dir
        .join("frequency_domain/manifest.v1.json")
        .is_file();
    if status == NativeFrequencyDomainStatus::Interrupted
        && !has_legacy_manifest
        && !has_frequency_domain_manifest
    {
        write_interrupted_frequency_response_progress_artifact(
            output_dir,
            frequencies_hz,
            demag_mode,
            metadata,
        )?;
    }
    Ok(())
}

#[cfg(any(feature = "fem-native", test))]
fn patch_frequency_response_manifest_equilibrium_provenance(
    output_dir: &Path,
    status: NativeFrequencyDomainStatus,
    provenance: Option<&fullmag_ir::FemFrequencyDomainEquilibriumProvenanceIR>,
) -> std::io::Result<()> {
    // Failed solves can exit before a manifest is published. Preserve the
    // native diagnostic instead of replacing it with a secondary file error.
    if !matches!(status, NativeFrequencyDomainStatus::Ok | NativeFrequencyDomainStatus::Interrupted) {
        return Ok(());
    }
    let Some(provenance) = provenance else {
        return Ok(());
    };
    let manifest_path = output_dir.join("frequency_domain/manifest.v1.json");
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&manifest_path)?)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    let manifest_object = manifest.as_object_mut().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "frequency-domain manifest must be a JSON object",
        )
    })?;
    manifest_object.insert(
        "equilibrium_provenance".to_string(),
        serde_json::to_value(provenance)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?,
    );
    std::fs::write(
        manifest_path,
        serde_json::to_vec_pretty(&manifest)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?,
    )
}

// The preflight budget accounts for compact native point and sweep arrays.
// Patching metadata must not expand them by indenting each scalar.
#[cfg(any(feature = "fem-native", test))]
fn write_patched_frequency_json(path: &Path, value: &serde_json::Value) -> std::io::Result<()> {
    let dense = path.parent().is_some_and(|parent| parent.ends_with("response/frequency_points"))
        || path.ends_with("response/magnetic_response_sweep.v1.json")
        || path.ends_with("response/magnetic_response_sweep.v2.json");
    let bytes = if dense {
        serde_json::to_vec(value)
    } else {
        serde_json::to_vec_pretty(value)
    }
    .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    std::fs::write(path, bytes)
}

#[cfg(any(feature = "fem-native", test))]
fn patch_frequency_response_manifest_excitation_and_fmr_paths(
    output_dir: &Path,
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    excitation_kind: &str,
    fmr_written: bool,
) -> std::io::Result<()> {
    let manifest_path = output_dir.join("frequency_domain/manifest.v1.json");
    if !manifest_path.is_file() {
        return Ok(());
    }
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&manifest_path)?)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    let Some(manifest_object) = manifest.as_object_mut() else {
        return Ok(());
    };
    manifest_object.insert(
        "excitation".to_string(),
        serde_json::json!({
            "kind": excitation_kind,
            "field_au_per_m": plan.excitation.field_au_per_m,
            "phase_rad": plan.excitation.phase_rad,
            "has_spatial_profile": plan.excitation.spatial_profile.is_some(),
        }),
    );
    if fmr_written {
        if let Some(artifacts) = manifest_object
            .get_mut("artifacts")
            .and_then(serde_json::Value::as_object_mut)
        {
            if output_dir.join("fmr/peaks.v1.json").is_file() {
                artifacts.insert(
                    "fmr_peaks_v1_path".to_string(),
                    serde_json::Value::String("fmr/peaks.v1.json".to_string()),
                );
            }
            if output_dir.join("fmr/resonance_fits.v1.json").is_file() {
                artifacts.insert(
                    "fmr_resonance_fits_v1_path".to_string(),
                    serde_json::Value::String("fmr/resonance_fits.v1.json".to_string()),
                );
            }
        }
    }
    std::fs::write(
        manifest_path,
        serde_json::to_vec_pretty(&manifest)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?,
    )
}

#[cfg(any(feature = "fem-native", test))]
fn patch_frequency_response_periodic_airbox_flux_diagnostics(
    output_dir: &Path,
    diagnostics: PeriodicAirboxDynamicFluxDiagnostics,
) -> std::io::Result<()> {
    let mut paths = vec![
        output_dir.join("response/diagnostics/solver.v1.json"),
        output_dir.join("response/diagnostics.v1.json"),
        output_dir.join("response/magnetic_response_sweep.v1.json"),
        output_dir.join("response/magnetic_response_sweep.v2.json"),
        output_dir.join("frequency_domain/manifest.v1.json"),
        output_dir.join("mesh/periodic_pairs.v1.json"),
    ];
    let frequency_points_dir = output_dir.join("response/frequency_points");
    if let Ok(entries) = std::fs::read_dir(frequency_points_dir) {
        for entry in entries {
            let entry = entry?;
            if entry.file_type()?.is_file()
                && entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "json")
            {
                paths.push(entry.path());
            }
        }
    }

    for path in paths {
        if !path.is_file() {
            continue;
        }
        let mut value: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        if patch_delta_phi_flux_fields(&mut value, diagnostics) {
            write_patched_frequency_json(&path, &value)?;
        }
    }
    Ok(())
}

#[cfg(any(feature = "fem-native", test))]
#[derive(Debug, Clone, PartialEq)]
struct NativeFrequencyResponseSolverRuntimeProvenance {
    resolved_solver_method: String,
    extra_fields: serde_json::Map<String, serde_json::Value>,
}

#[cfg(any(feature = "fem-native", test))]
fn verify_bernstein_two_level_provenance(
    runtime: &mut NativeFrequencyResponseSolverRuntimeProvenance,
    native_diagnostics: &str,
    rows: usize,
    edges: usize,
    selection: fullmag_ir::FrequencyResponsePreconditionerIR,
    requested_budget: Option<u64>,
) -> Result<(), RunError> {
    use fullmag_ir::FrequencyResponsePreconditionerIR as Pc;
    let requested = frequency_response_preconditioner_name(selection);
    let resolved = match selection {
        Pc::BernsteinTwoLevel => "bernstein_p2_p1_gs_right",
        Pc::BernsteinPoisson => "bernstein_poisson_right",
        Pc::BernsteinPoissonRas => "bernstein_poisson_ras_right",
        Pc::BernsteinPoissonFp32 => "bernstein_poisson_fp32_right",
        _ => return Err(RunError { message: "Invalid Bernstein solver selection".into() }),
    };
    let coupled = selection != Pc::BernsteinTwoLevel;
    let invalid = || RunError {
        message: format!("Missing or inconsistent native proof of {requested} right GMRES. fallback=none"),
    };
    let vertices = rows.checked_sub(edges).ok_or_else(invalid)?;
    let d: serde_json::Value = serde_json::from_str(native_diagnostics).map_err(|_| invalid())?;
    if vertices < 4 || edges < 6
        || runtime.resolved_solver_method != "production_cpu_host_gmres"
        || d["requested_execution_lane"] != "production_cpu"
        || d["krylov_solver"] != "gmres"
        || d["requested_solver_preconditioner"] != requested
        || d["krylov_preconditioner_kind"] != resolved
        || d["preconditioning_side"] != "right"
        || d["krylov_preconditioner_applied"] != true
        || d["right_preconditioner_apply_count"].as_u64().unwrap_or(0) == 0
        || d["krylov_preconditioner_setup_status"] != "ok"
        || d["validation_fallback_used"] != false
        || d["bernstein_coarse_vertices"].as_u64() != Some(vertices as u64)
        || d["bernstein_active_edges"].as_u64() != Some(edges as u64)
    {
        return Err(invalid());
    }
    let ras_keys = [
        "bernstein_ras_parts",
        "bernstein_ras_max_dofs",
        "bernstein_ras_cached_parts",
        "bernstein_ras_refactor_count",
        "bernstein_ras_peak_estimate_bytes",
    ];
    if selection != Pc::BernsteinPoissonRas && ras_keys.iter().any(|&key| d.get(key).is_some()) {
        return Err(invalid());
    }
    let fp32_keys = [
        "bernstein_fp32_factor_count", "bernstein_fp32_apply_count", "bernstein_fp32_dofs",
        "bernstein_fp32_factor_bytes", "bernstein_fp32_peak_estimate_bytes",
    ];
    if selection != Pc::BernsteinPoissonFp32 && fp32_keys.iter().any(|&key| d.get(key).is_some()) {
        return Err(invalid());
    }
    if !coupled && (requested_budget.is_some() || d.get("bernstein_poisson_budget_bytes").is_some()) {
        return Err(invalid());
    }
    if coupled {
        let budget = requested_budget.unwrap_or(
            fullmag_ir::FrequencyResponseSolverPolicyIR::DEFAULT_PRECONDITIONER_WORKSPACE_BYTES,
        );
        if !(1..=(64u64 << 30)).contains(&budget)
            || d["bernstein_poisson_budget_bytes"].as_u64() != Some(budget)
        {
            return Err(invalid());
        }
        for key in ["bernstein_poisson_free_dofs", "bernstein_poisson_coarse_dofs",
                    "bernstein_poisson_workspace_bytes"] {
            if d[key].as_u64().unwrap_or(0) == 0 { return Err(invalid()); }
        }
        let free = d["bernstein_poisson_free_dofs"].as_u64().ok_or_else(invalid)?;
        if Some(free) < d["bernstein_poisson_coarse_dofs"].as_u64()
            || d["bernstein_poisson_workspace_bytes"].as_u64().unwrap_or(0) > budget
        {
            return Err(invalid());
        }
        if selection == Pc::BernsteinPoissonFp32 {
            let dimension = (rows as u64).checked_mul(2).and_then(|n| n.checked_add(free)).ok_or_else(invalid)?;
            let retained = d["bernstein_poisson_workspace_bytes"].as_u64().ok_or_else(invalid)?;
            let peak = d["bernstein_fp32_peak_estimate_bytes"].as_u64().ok_or_else(invalid)?;
            let factors = d["bernstein_fp32_factor_bytes"].as_u64().ok_or_else(invalid)?;
            if d["bernstein_fp32_factor_count"].as_u64() != Some(1)
                || d["bernstein_fp32_apply_count"].as_u64() != d["right_preconditioner_apply_count"].as_u64()
                || d["bernstein_fp32_dofs"].as_u64() != Some(dimension)
                || !(1..=retained).contains(&factors) || !(retained..=budget).contains(&peak)
            {
                return Err(invalid());
            }
            for key in fp32_keys {
                runtime.extra_fields.insert(key.to_owned(), d[key].clone());
            }
        }
        if selection == Pc::BernsteinPoissonRas {
            let parts = d["bernstein_ras_parts"].as_u64().ok_or_else(invalid)?;
            let max_dofs = d["bernstein_ras_max_dofs"].as_u64().ok_or_else(invalid)?;
            let cached = d["bernstein_ras_cached_parts"].as_u64().ok_or_else(invalid)?;
            let peak = d["bernstein_ras_peak_estimate_bytes"].as_u64().ok_or_else(invalid)?;
            let retained = d["bernstein_poisson_workspace_bytes"].as_u64().ok_or_else(invalid)?;
            // A successful GMRES application, including a probe, visits every core once.
            let applies = d["right_preconditioner_apply_count"].as_u64().ok_or_else(invalid)?;
            let expected = parts.checked_sub(cached)
                .and_then(|missing| missing.checked_mul(applies))
                .ok_or_else(invalid)?;
            let rows = rows as u64;
            if parts < rows.div_ceil(400) || parts > rows || max_dofs < 2 * rows.div_ceil(parts)
                || max_dofs > free.saturating_add(rows.saturating_mul(2))
                || !(retained..=budget).contains(&peak)
                || d["bernstein_ras_refactor_count"].as_u64() != Some(expected)
            {
                return Err(invalid());
            }
            for key in ras_keys {
                runtime.extra_fields.insert(key.to_owned(), d[key].clone());
            }
        }
        for key in ["bernstein_poisson_free_dofs", "bernstein_poisson_coarse_dofs",
                    "bernstein_poisson_workspace_bytes", "bernstein_poisson_budget_bytes"] {
            runtime.extra_fields.insert(key.to_owned(), d[key].clone());
        }
    }
    for key in ["requested_solver_preconditioner", "preconditioning_side",
                "bernstein_coarse_vertices", "bernstein_active_edges",
                "krylov_preconditioner_applied", "krylov_preconditioner_setup_status",
                "right_preconditioner_apply_count"] {
        runtime.extra_fields.insert(key.to_owned(), d[key].clone());
    }
    runtime.extra_fields.insert(
        "resolved_solver_preconditioner".into(), d["krylov_preconditioner_kind"].clone(),
    );
    Ok(())
}

#[cfg(any(feature = "fem-native", test))]
fn resolve_native_frequency_response_solver_provenance(
    native_diagnostics_json: &str,
    default_resolved_solver_method: &str,
) -> NativeFrequencyResponseSolverRuntimeProvenance {
    let mut resolved_solver_method = default_resolved_solver_method.to_string();
    let mut extra_fields = serde_json::Map::new();
    if let Ok(serde_json::Value::Object(map)) =
        serde_json::from_str::<serde_json::Value>(native_diagnostics_json)
    {
        if let Some(method) = map
            .get("resolved_solver_method")
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.trim().is_empty())
        {
            resolved_solver_method = method.to_string();
        }
        for key in [
            "solver_fallback_reason",
            "direct_solver_package",
            "matrix_type",
            "symbolic_analysis_count",
            "numeric_factorization_count",
            "estimated_peak_device_bytes",
            "device_budget_bytes",
            "max_magnetic_relative_residual_l2",
            "max_poisson_relative_residual_l2",
            "gpu_device_resident_solver",
        ] {
            if let Some(value) = map.get(key) {
                if key == "solver_fallback_reason"
                    && value.as_str() == Some("gpu_direct_policy_auto_selected_cudss")
                {
                    continue;
                }
                extra_fields.insert(key.to_string(), value.clone());
            }
        }
    }
    NativeFrequencyResponseSolverRuntimeProvenance {
        resolved_solver_method,
        extra_fields,
    }
}

#[cfg(any(feature = "fem-native", test))]
fn patch_frequency_response_solver_diagnostics(
    output_dir: &Path,
    demag_solver_policy: Option<&fullmag_ir::FemLinearSolverPolicy>,
    input_preflight: Option<&serde_json::Value>,
    requested_solver_method: Option<&str>,
    resolved_solver_method: Option<&str>,
) -> std::io::Result<()> {
    patch_frequency_response_solver_diagnostics_with_native_provenance(
        output_dir,
        demag_solver_policy,
        input_preflight,
        requested_solver_method,
        resolved_solver_method,
        None,
        None,
    )
}

// The C++ callback is generic. Give its real-vector count Poisson
// semantics only after the mapped backend has verified the realization.
#[cfg(any(feature = "fem-native", test))]
fn qualify_poisson_apply_count(
    document: &mut serde_json::Value,
    preflight: Option<&serde_json::Value>,
) -> bool {
    let realization = preflight
        .and_then(|v| v.pointer("/mapped_equilibrium/demag_realization"))
        .and_then(serde_json::Value::as_str);
    if !matches!(realization, Some("poisson_dirichlet" | "poisson_robin")) {
        return false;
    }
    let Some(metric) = document.get_mut("moment_residual").and_then(serde_json::Value::as_object_mut) else {
        return false;
    };
    if metric.get("schema_version").and_then(serde_json::Value::as_str)
        != Some("fullmag.fem.frequency_response_moment_residual.v1")
    {
        return false;
    }
    let Some(count) = metric.get("dynamic_demag_apply_count").and_then(serde_json::Value::as_u64) else {
        return false;
    };
    metric.insert("dynamic_poisson_apply_count".into(), serde_json::Value::from(count));
    true
}

// The open CPU row ABIs carry the projected drive and its phase but no
// excitation label. Resolve their generic point and v1 sweep labels from
// the payload that built the drive. The labelled v15 ABI is independent.
#[cfg(any(feature = "fem-native", test))]
fn label_open_cpu_drive(
    label: Option<&mut serde_json::Value>,
    native_default: &str,
    kind: &str,
) -> std::io::Result<bool> {
    let Some(serde_json::Value::String(label)) = label else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData, "missing open CPU excitation label",
        ));
    };
    if label.as_str() == kind {
        return Ok(false);
    }
    if label.as_str() != native_default {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData, "unexpected open CPU excitation label",
        ));
    }
    *label = kind.to_owned();
    Ok(true)
}

#[cfg(any(feature = "fem-native", test))]
fn patch_frequency_response_solver_diagnostics_with_native_provenance(
    output_dir: &Path,
    demag_solver_policy: Option<&fullmag_ir::FemLinearSolverPolicy>,
    input_preflight: Option<&serde_json::Value>,
    requested_solver_method: Option<&str>,
    resolved_solver_method: Option<&str>,
    native_provenance_fields: Option<&serde_json::Map<String, serde_json::Value>>,
    open_cpu_excitation: Option<&str>,
) -> std::io::Result<()> {
    let mut paths = vec![
        output_dir.join("response/diagnostics/solver.v1.json"),
        output_dir.join("response/diagnostics.v1.json"),
        output_dir.join("frequency_domain/manifest.v1.json"),
    ];
    let frequency_points_dir = output_dir.join("response/frequency_points");
    if let Ok(entries) = std::fs::read_dir(frequency_points_dir) {
        for entry in entries {
            let entry = entry?;
            if entry.file_type()?.is_file()
                && entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "json")
            {
                paths.push(entry.path());
            }
        }
    }

    for path in paths {
        if !path.is_file() {
            continue;
        }
        let mut value: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        let mut changed = patch_residual_consistency_fields(&mut value);
        changed |= qualify_poisson_apply_count(&mut value, input_preflight);
        if let Some(kind) = open_cpu_excitation.filter(|_| {
            path.parent().is_some_and(|parent| parent.ends_with("response/frequency_points"))
        }) {
            changed |= label_open_cpu_drive(
                value.pointer_mut("/excitation_provenance/kind"), "field", kind,
            )?;
        }
        if let Some(input_preflight) = input_preflight {
            if path.ends_with("response/diagnostics/solver.v1.json")
                || path.ends_with("response/diagnostics.v1.json")
            {
                if let Some(object) = value.as_object_mut() {
                    object.insert("input_preflight".to_string(), input_preflight.clone());
                    changed = true;
                }
            } else if path.ends_with("frequency_domain/manifest.v1.json") {
                if let Some(object) = value
                    .as_object_mut()
                    .and_then(|object| object.get_mut("diagnostics"))
                    .and_then(serde_json::Value::as_object_mut)
                {
                    object.insert("input_preflight".to_string(), input_preflight.clone());
                    changed = true;
                }
            } else if let Some(object) = value
                .as_object_mut()
                .and_then(|object| object.get_mut("demag_contribution"))
                .and_then(serde_json::Value::as_object_mut)
            {
                object.insert("input_preflight".to_string(), input_preflight.clone());
                changed = true;
            }
        }
        if requested_solver_method.is_some() || resolved_solver_method.is_some() {
            if path.ends_with("response/diagnostics/solver.v1.json")
                || path.ends_with("response/diagnostics.v1.json")
            {
                if let Some(object) = value.as_object_mut() {
                    changed |= insert_frequency_response_solver_method_fields(
                        object,
                        requested_solver_method,
                        resolved_solver_method,
                    );
                }
            } else if path.ends_with("frequency_domain/manifest.v1.json") {
                if let Some(object) = value
                    .as_object_mut()
                    .and_then(|object| object.get_mut("diagnostics"))
                    .and_then(serde_json::Value::as_object_mut)
                {
                    changed |= insert_frequency_response_solver_method_fields(
                        object,
                        requested_solver_method,
                        resolved_solver_method,
                    );
                }
            } else if let Some(object) = value.as_object_mut() {
                changed |= insert_frequency_response_solver_method_fields(
                    object,
                    requested_solver_method,
                    resolved_solver_method,
                );
            }
        }
        if let Some(fields) = native_provenance_fields.filter(|fields| !fields.is_empty()) {
            if path.ends_with("response/diagnostics/solver.v1.json")
                || path.ends_with("response/diagnostics.v1.json")
            {
                if let Some(object) = value.as_object_mut() {
                    for (key, val) in fields {
                        object.insert(key.clone(), val.clone());
                        changed = true;
                    }
                }
            } else if path.ends_with("frequency_domain/manifest.v1.json") {
                if let Some(object) = value
                    .as_object_mut()
                    .and_then(|object| object.get_mut("diagnostics"))
                    .and_then(serde_json::Value::as_object_mut)
                {
                    for (key, val) in fields {
                        object.insert(key.clone(), val.clone());
                        changed = true;
                    }
                }
            } else if let Some(object) = value.as_object_mut() {
                for key in [
                    "solver_fallback_reason",
                    "direct_solver_package",
                    "gpu_device_resident_solver",
                ] {
                    if let Some(val) = fields.get(key) {
                        object.insert(key.to_string(), val.clone());
                        changed = true;
                    }
                }
            }
        }
        if let Some(policy) = demag_solver_policy {
            if path.ends_with("response/diagnostics/solver.v1.json")
                || path.ends_with("response/diagnostics.v1.json")
            {
                if let Some(object) = value.as_object_mut() {
                    changed |= insert_demag_solver_policy_fields(object, policy);
                }
            } else if path.ends_with("frequency_domain/manifest.v1.json") {
                if let Some(object) = value
                    .as_object_mut()
                    .and_then(|object| object.get_mut("diagnostics"))
                    .and_then(serde_json::Value::as_object_mut)
                {
                    changed |= insert_demag_solver_policy_fields(object, policy);
                }
            }
            changed |= patch_demag_solver_policy_fields(&mut value, policy);
        }
        if changed {
            write_patched_frequency_json(&path, &value)?;
        }
    }
    patch_frequency_response_sweep_point_consistency(output_dir, open_cpu_excitation)?;
    Ok(())
}

#[cfg(feature = "fem-native")]
fn write_frequency_response_input_preflight_artifact(
    output_dir: &Path,
    input_preflight: &serde_json::Value,
) -> std::io::Result<()> {
    let diagnostics_dir = output_dir.join("response/diagnostics");
    std::fs::create_dir_all(&diagnostics_dir)?;
    std::fs::write(
        diagnostics_dir.join("input_preflight.v1.json"),
        serde_json::to_vec_pretty(input_preflight)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?,
    )
}

#[cfg(any(feature = "fem-native", test))]
fn patch_frequency_response_sweep_point_consistency(
    output_dir: &Path,
    open_cpu_excitation: Option<&str>,
) -> std::io::Result<()> {
    for sweep_path in [
        output_dir.join("response/magnetic_response_sweep.v1.json"),
        output_dir.join("response/magnetic_response_sweep.v2.json"),
    ] {
        if !sweep_path.is_file() {
            continue;
        }
        let mut sweep: serde_json::Value = serde_json::from_slice(&std::fs::read(&sweep_path)?)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        let mut changed = false;
        if let Some(kind) = open_cpu_excitation.filter(|_| {
            sweep_path.ends_with("magnetic_response_sweep.v1.json")
        }) {
            changed |= label_open_cpu_drive(sweep.get_mut("excitation_kind"), "uniform_field", kind)?;
        }
        let Some(points) = sweep
            .as_object_mut()
            .and_then(|object| object.get_mut("points"))
            .and_then(serde_json::Value::as_array_mut)
        else {
            continue;
        };
        for point in points {
            let Some(point_object) = point.as_object_mut() else {
                continue;
            };
            let Some(relative_path) = point_object
                .get("frequency_point_artifact_path")
                .and_then(serde_json::Value::as_str)
            else {
                continue;
            };
            let point_path = output_dir.join(relative_path);
            if !point_path.is_file() {
                continue;
            }
            let point_artifact: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&point_path)?)
                    .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
            let Some(point_artifact) = point_artifact.as_object() else {
                continue;
            };
            if let Some(kind) = open_cpu_excitation {
                let label = point_object.get_mut("excitation_provenance")
                    .and_then(|drive| drive.get_mut("kind"));
                changed |= label_open_cpu_drive(label, "field", kind)?;
                let phase = |point: &serde_json::Map<String, serde_json::Value>| {
                    point.get("excitation_provenance")?.get("phase_rad")?.as_f64()
                };
                if !phase(point_object).zip(phase(point_artifact)).is_some_and(|(a, b)| {
                    accepted_artifacts::same_reported_float(a, b)
                }) {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData, "inconsistent open CPU excitation provenance",
                    ));
                }
            }
            for key in [
                "angular_frequency_rad_per_s",
                "absorbed_power_density",
                "excitation_provenance",
                "sweep_reuse",
                "m_complex",
                "response_amplitude",
                "response_phase",
                "phase_rad",
                "component_response_amplitude",
                "component_response_phase",
                "susceptibility_tensor",
                "tangent_leakage",
                "residual_l2_norm",
                "relative_residual_l2_norm",
                "residual_source",
                "moment_residual",
            ] {
                let Some(point_value) = point_artifact.get(key) else {
                    continue;
                };
                if point_object.get(key) != Some(point_value) {
                    point_object.insert(key.to_string(), point_value.clone());
                    changed = true;
                }
            }
        }
        if changed {
            write_patched_frequency_json(&sweep_path, &sweep)?;
        }
    }
    Ok(())
}

#[cfg(any(feature = "fem-native", test))]
fn patch_residual_consistency_fields(value: &mut serde_json::Value) -> bool {
    const GAP_THRESHOLD: f64 = 0.10;
    match value {
        serde_json::Value::Object(object) => {
            let mut changed = false;
            if let (Some(tracked), Some(recomputed)) = (
                object
                    .get("last_tracked_relative_residual_l2_norm")
                    .and_then(serde_json::Value::as_f64),
                object
                    .get("last_recomputed_relative_residual_l2_norm")
                    .and_then(serde_json::Value::as_f64),
            ) {
                let scale = tracked.abs().max(recomputed.abs()).max(1.0e-300);
                let gap = (recomputed - tracked).abs() / scale;
                let ratio = if tracked.abs() > 1.0e-300 {
                    recomputed / tracked
                } else {
                    0.0
                };
                let status = if gap.is_finite() && gap <= GAP_THRESHOLD {
                    "ok"
                } else if gap.is_finite() {
                    "degraded"
                } else {
                    "not_available"
                };
                object.insert(
                    "residual_consistency_status".to_string(),
                    serde_json::Value::String(status.to_string()),
                );
                object.insert(
                    "residual_consistency_relative_gap".to_string(),
                    serde_json::json!(gap),
                );
                object.insert(
                    "residual_consistency_recomputed_to_tracked_ratio".to_string(),
                    serde_json::json!(ratio),
                );
                object.insert(
                    "residual_consistency_relative_gap_threshold".to_string(),
                    serde_json::json!(GAP_THRESHOLD),
                );
                changed = true;
            }
            for child in object.values_mut() {
                changed |= patch_residual_consistency_fields(child);
            }
            changed
        }
        serde_json::Value::Array(values) => values.iter_mut().fold(false, |changed, child| {
            patch_residual_consistency_fields(child) || changed
        }),
        _ => false,
    }
}

#[cfg(any(feature = "fem-native", test))]
fn insert_frequency_response_solver_method_fields(
    object: &mut serde_json::Map<String, serde_json::Value>,
    requested_solver_method: Option<&str>,
    resolved_solver_method: Option<&str>,
) -> bool {
    let mut changed = false;
    if let Some(method) = requested_solver_method {
        object.insert(
            "requested_solver_method".to_string(),
            serde_json::Value::String(method.to_string()),
        );
        changed = true;
    }
    if let Some(method) = resolved_solver_method {
        object.insert(
            "resolved_solver_method".to_string(),
            serde_json::Value::String(method.to_string()),
        );
        changed = true;
    }
    changed
}

#[cfg(any(feature = "fem-native", test))]
fn insert_demag_solver_policy_fields(
    object: &mut serde_json::Map<String, serde_json::Value>,
    policy: &fullmag_ir::FemLinearSolverPolicy,
) -> bool {
    object.insert(
        "frequency_response_demag_solver_policy_effective".to_string(),
        serde_json::json!({
            "relative_tolerance": policy.rtol,
            "max_iterations": policy.max_iterations,
        }),
    );
    object.insert(
        "demag_solver_relative_tolerance".to_string(),
        serde_json::json!(policy.rtol),
    );
    object.insert(
        "demag_solver_max_iterations".to_string(),
        serde_json::json!(policy.max_iterations),
    );
    true
}

#[cfg(any(feature = "fem-native", test))]
fn patch_demag_solver_policy_fields(
    value: &mut serde_json::Value,
    policy: &fullmag_ir::FemLinearSolverPolicy,
) -> bool {
    match value {
        serde_json::Value::Object(object) => {
            let mut changed = false;
            if object.contains_key("dynamic_demag_operator_source")
                || object.contains_key("demag_operator_mode")
                || object.contains_key("demag_contribution")
                || object.contains_key("dynamic_demag_matrix_form")
            {
                changed |= insert_demag_solver_policy_fields(object, policy);
            }
            for child in object.values_mut() {
                changed |= patch_demag_solver_policy_fields(child, policy);
            }
            changed
        }
        serde_json::Value::Array(values) => values.iter_mut().fold(false, |changed, child| {
            patch_demag_solver_policy_fields(child, policy) || changed
        }),
        _ => false,
    }
}

#[cfg(any(feature = "fem-native", test))]
fn patch_delta_phi_flux_fields(
    value: &mut serde_json::Value,
    diagnostics: PeriodicAirboxDynamicFluxDiagnostics,
) -> bool {
    match value {
        serde_json::Value::Object(object) => {
            let mut changed = false;
            if object.contains_key("delta_phi_flux_validation_status")
                || object.contains_key("delta_phi_flux_validation_reason")
            {
                object.insert(
                    "delta_phi_flux_validation_status".to_string(),
                    serde_json::Value::String("ok".to_string()),
                );
                object.insert(
                    "delta_phi_flux_validation_reason".to_string(),
                    serde_json::Value::String("evaluated_periodic_airbox_normal_flux".to_string()),
                );
                object.insert(
                    "delta_phi_flux_max_residual".to_string(),
                    serde_json::json!(diagnostics.max_residual_t),
                );
                changed = true;
            }
            for child in object.values_mut() {
                changed |= patch_delta_phi_flux_fields(child, diagnostics);
            }
            changed
        }
        serde_json::Value::Array(values) => values.iter_mut().fold(false, |changed, child| {
            patch_delta_phi_flux_fields(child, diagnostics) || changed
        }),
        _ => false,
    }
}

#[cfg(feature = "fem-native")]
fn try_execute_fem_frequency_response_native_production_cpu(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    artifact_identity: Option<&FrequencyDomainArtifactIdentity>,
    resolved_use_gpu: Option<bool>,
    output_dir: &Path,
    interrupt_requested: Option<&AtomicBool>,
    on_step: &mut Option<&mut dyn FnMut(StepUpdate) -> StepAction>,
    fem_mesh_generation_id: &Option<String>,
) -> Result<ExecutedRun, RunError> {
    if let Some(message) = bernstein_two_level_rejection(plan, resolved_use_gpu) {
        return Err(RunError { message });
    }
    if plan.dg0_material.is_some() {
        validate_dg0_response_input(plan, resolved_use_gpu)?;
    } else if plan.mesh.quadratic_geometry.is_some() {
        validate_mapped_response_scope(plan, resolved_use_gpu)?;
    }
    let forced_gpu = plan.requested_device == fullmag_ir::ExecutionDevice::Gpu;
    let requested_gpu = match plan.requested_device {
        fullmag_ir::ExecutionDevice::Gpu => true,
        fullmag_ir::ExecutionDevice::Cpu => false,
        fullmag_ir::ExecutionDevice::Auto => {
            resolved_use_gpu.unwrap_or(false)
                && production_gpu_frequency_response_rejection_reason(plan).is_none()
        }
    };
    #[cfg(not(feature = "fem-gpu"))]
    if requested_gpu {
        return Err(RunError {
            message: "FEM frequency response requested GPU execution but this build only provides the native CPU solver. fallback=none".into(),
        });
    }
    let effective_gpu_demag_mode_preflight = frequency_response_effective_gpu_demag_mode_from_sources(
        std::env::var("FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE")
            .ok()
            .as_deref(),
        std::env::var("FULLMAG_FEM_GPU_DEMAG_MODE").ok().as_deref(),
    );
    if forced_gpu
        && plan.enable_demag
        && effective_gpu_demag_mode_preflight
            .as_deref()
            .is_some_and(|mode| matches!(mode, "hybrid_cpu_poisson" | "hybrid" | "compat"))
    {
        return Err(RunError {
            message: "FEM frequency response requested explicit GPU execution, which forbids hybrid_cpu_poisson CPU demag fallback in strict mode".to_string(),
        });
    }
    if forced_gpu {
        if let Some(reason) = production_gpu_frequency_response_rejection_reason(plan) {
            return Err(RunError {
                message: format!(
                    "FEM frequency response requested production GPU execution, but the current native GPU frequency-domain slice is unavailable: {reason}. Dense validation and CPU fallback are disabled for forced GPU frequency response."
                ),
            });
        }
    } else if !requested_gpu {
        if let Some(reason) = production_cpu_frequency_response_rejection_reason(plan) {
            return Err(RunError {
                message: format!(
                    "FEM frequency response requested physics is not executable by the current production CPU frequency-domain solver: {reason}. Dense validation fallback is disabled for this case because it would not solve the requested operator."
                ),
            });
        }
    }
    let trace_enabled = frequency_response_trace_enabled();
    let payload_start = Instant::now();
    if trace_enabled {
        eprintln!(
            "[fullmag-runner] frequency-response payload: building requested_gpu={} nodes={} elements={} magnetic_bc={:?} magnetostatic_bc={:?}",
            requested_gpu,
            plan.mesh.nodes.len(),
            plan.mesh.cell_count(),
            frequency_response_effective_spin_wave_bc_kind(plan),
            plan.magnetostatic_bc
        );
    }
    let Some(payload) = (if requested_gpu {
        build_native_production_gpu_payload(plan)
    } else {
        build_native_production_cpu_payload(plan)
    }) else {
        let lane = if requested_gpu { "GPU" } else { "CPU" };
        if has_requested_dmi(plan) {
            return Err(RunError {
                message: format!(
                    "FEM frequency response DMI requires a valid first-order tetrahedral magnetic mesh, finite DMI constants, and positive Ms for production {lane} execution"
                ),
            });
        }
        if requests_bernstein_two_level(plan) {
            return Err(RunError {
                message: "Cannot assemble the selected Bernstein correction. Check the MFEM vertex and edge state, active edge endpoints, Q2 volumes and moments. fallback=none".into(),
            });
        }
        if plan.fe_order == 2 {
            return Err(RunError {
                message: "P2 RF assembly failed. Check the full MFEM vertex and edge equilibrium, magnetic incidence and positive Tet4 volumes.".into(),
            });
        }
        if !requested_gpu && open_p1::applies(plan) {
            return Err(RunError {
                message: "FEM CPU response could not assemble open P1 rows. Check magnetic Tet4 volumes, active-node mapping, scalar exchange, Ms and equilibrium vectors. Dense fallback is disabled.".into(),
            });
        }
        return Err(RunError {
            message: format!(
                "FEM frequency response native production {lane} payload could not be constructed for this plan (check mesh topology, material parameters, anisotropy support, and excitation); dense validation fallback is disabled"
            ),
        });
    };
    if trace_enabled {
        eprintln!(
            "[fullmag-runner] frequency-response payload: built in {:.3}s compact_nodes={} exchange_edges={} static_pairs={} airbox_phi_pairs={} floquet_pairs={} demag_provider={}",
            payload_start.elapsed().as_secs_f64(),
            payload.equilibrium_magnetization.len(),
            payload.exchange_edges.len(),
            payload.static_periodic_node_pairs.len(),
            payload.periodic_airbox_magnetostatic_periodic_node_pairs.len(),
            payload.floquet_periodic_pairs.len(),
            payload.requires_native_backend_demag_tangent_provider
        );
    }
    let execution_lane = if requested_gpu {
        NativeFrequencyDomainExecutionLane::ProductionGpu
    } else {
        NativeFrequencyDomainExecutionLane::ProductionCpu
    };
    let node_count = payload.equilibrium_magnetization.len() as u64;
    let tangent_dof_count = node_count * 2;
    let stop_requested = AtomicBool::new(false);
    let cancel_callback = || {
        interrupt_requested.is_some_and(|flag| flag.load(Ordering::Relaxed))
            || stop_requested.load(Ordering::Relaxed)
    };
    let live_progress_sink = RefCell::new(on_step.as_deref_mut());
    let last_native_progress: RefCell<Option<NativeFrequencyDomainProgress>> = RefCell::new(None);
    let demag_mode = frequency_response_demag_mode(
        plan.enable_demag,
        payload.requires_periodic_airbox_dynamic_demag,
        payload.requires_floquet_airbox_dynamic_demag,
    );
    let progress_metadata = FrequencyResponseProgressMetadata {
        solver_method: Some(requested_frequency_response_solver_method_name(
            plan.solver_policy.as_ref(),
        )),
        solver_preconditioner: Some(requested_frequency_response_preconditioner_name(
            plan.solver_policy.as_ref(),
        )),
    };
    let response_frequency_range_hz = frequency_response_range_hz(&plan.frequencies_hz.values_hz);
    let progress_callback = |progress: NativeFrequencyDomainProgress| {
        *last_native_progress.borrow_mut() = Some(progress);
        if let Err(err) = write_native_frequency_response_progress_artifact(
            output_dir,
            progress,
            demag_mode,
            response_frequency_range_hz,
            progress_metadata,
        ) {
            eprintln!(
                "[fullmag-runner] failed to write native FEM frequency-response progress artifact: {err}"
            );
        }
        if let Some(on_step) = live_progress_sink.borrow_mut().as_deref_mut() {
            let action = on_step(native_frequency_response_progress_update(
                fem_mesh_generation_id.clone(),
                progress,
                response_frequency_range_hz,
                payload.drive_norm,
                plan.enable_demag,
                payload.requires_periodic_airbox_dynamic_demag,
                payload.requires_floquet_airbox_dynamic_demag,
            ));
            if action != StepAction::Continue {
                stop_requested.store(true, Ordering::Relaxed);
            }
        }
    };
    let cancel_callback_ref: Option<&NativeFrequencyDomainCancelCallback<'_>> =
        Some(&cancel_callback);
    let progress_callback_ref: Option<&NativeFrequencyDomainProgressCallback<'_>> =
        Some(&progress_callback);
    let floquet_periodic_pairs = payload
        .floquet_periodic_pairs
        .iter()
        .map(|pair| NativeDrivenFrequencyResponseFloquetPeriodicPair {
            pair_id: Some(pair.pair_id.as_str()),
            node_a: pair.node_a,
            node_b: pair.node_b,
            translation_m: Some(pair.translation_m),
            phase_rad: Some(pair.phase_rad),
        })
        .collect::<Vec<_>>();
    let periodic_airbox_coupled_block_problem = periodic_airbox_coupled_block_problem(&payload);
    let mut demag_tangent_provider = if payload.requires_native_backend_demag_tangent_provider
        && periodic_airbox_coupled_block_problem.is_none()
    {
        Some(NativeBackendDemagTangentProvider::create(
            plan,
            &payload,
            requested_gpu,
        )?)
    } else {
        None
    };
    if plan.dg0_material.is_some() && (demag_tangent_provider.is_none()
        || payload.p1_cpu_rows.is_none() || payload.magnetic_moments_am2.is_none()
        || payload.field_norm_sq_a2_m.is_none() || payload.observable_node_volumes_m3.is_none())
    {
        return Err(RunError {
            message: "DG0 RF requires certified Poisson tangent, exchange rows and both magnetic measures. fallback=none".into(),
        });
    }
    // The provider uploaded m0 above. Capture the static demag field before
    // any Krylov application changes the potential or its scratch buffers.
    let static_h_eff_parallel_a_per_m = if payload.p1_cpu_rows.is_some() {
        let demag = if plan.enable_demag {
            let provider = demag_tangent_provider.as_ref().ok_or_else(|| RunError {
                message: "FEM CPU response requires the equilibrium demag provider".into(),
            })?;
            Some(provider.backend.copy_linearization_field(
                ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_DEMAG,
                provider.full_node_count,
            )?)
        } else {
            None
        };
        Some(payload.internal_longitudinal_field(demag.as_deref())?)
    } else {
        compute_total_static_h_eff_parallel_a_per_m(
            plan, &payload, demag_tangent_provider.as_mut(),
        )?
    };
    let gpu_direct_policy = if !requested_gpu {
        ffi::FULLMAG_FEM_FREQUENCY_DOMAIN_GPU_DIRECT_POLICY_DISABLED
    } else {
        match plan.solver_policy.as_ref().and_then(|policy| policy.method) {
            None | Some(fullmag_ir::FrequencyResponseSolverMethodIR::Auto) => {
                ffi::FULLMAG_FEM_FREQUENCY_DOMAIN_GPU_DIRECT_POLICY_AUTO
            }
            Some(fullmag_ir::FrequencyResponseSolverMethodIR::GpuSparseDirect) => {
                ffi::FULLMAG_FEM_FREQUENCY_DOMAIN_GPU_DIRECT_POLICY_REQUIRED
            }
            Some(_) => ffi::FULLMAG_FEM_FREQUENCY_DOMAIN_GPU_DIRECT_POLICY_DISABLED,
        }
    };
    let poisson_demag_realization = matches!(
        plan.demag_realization,
        Some(
            fullmag_ir::ResolvedFemDemagIR::PoissonDirichlet
                | fullmag_ir::ResolvedFemDemagIR::PoissonRobin
        )
    );
    let exported_demag_sparse_blocks = if requested_gpu
        && plan.enable_demag
        && !payload.requires_floquet_airbox_dynamic_demag
        && gpu_direct_policy != ffi::FULLMAG_FEM_FREQUENCY_DOMAIN_GPU_DIRECT_POLICY_DISABLED
    {
        if !poisson_demag_realization {
            if gpu_direct_policy == ffi::FULLMAG_FEM_FREQUENCY_DOMAIN_GPU_DIRECT_POLICY_REQUIRED {
                return Err(RunError {
                    message: "solver_method=gpu_sparse_direct requires a Poisson demag realization"
                        .to_string(),
                });
            }
            None
        } else if let Some(provider) = demag_tangent_provider.as_mut() {
            match provider.backend.export_demag_poisson_sparse_blocks_raw() {
                Ok(blocks) => {
                    let guard = DemagPoissonSparseBlocksGuard(blocks);
                    if guard.0.magnetic_node_count as usize != payload.magnetic_node_indices.len() {
                        if gpu_direct_policy
                            == ffi::FULLMAG_FEM_FREQUENCY_DOMAIN_GPU_DIRECT_POLICY_REQUIRED
                        {
                            return Err(RunError {
                                message: format!(
                                    "exported FEM demag Poisson sparse blocks magnetic_node_count ({}) does not match compact magnetic node count ({})",
                                    guard.0.magnetic_node_count,
                                    payload.magnetic_node_indices.len()
                                ),
                            });
                        }
                        None
                    } else {
                        Some(guard)
                    }
                }
                Err(err) => {
                    if gpu_direct_policy
                        == ffi::FULLMAG_FEM_FREQUENCY_DOMAIN_GPU_DIRECT_POLICY_REQUIRED
                    {
                        return Err(RunError {
                            message: format!(
                                "solver_method=gpu_sparse_direct failed to export FEM demag Poisson sparse blocks: {}",
                                err.message
                            ),
                        });
                    }
                    None
                }
            }
        } else {
            if gpu_direct_policy == ffi::FULLMAG_FEM_FREQUENCY_DOMAIN_GPU_DIRECT_POLICY_REQUIRED {
                return Err(RunError {
                    message: "solver_method=gpu_sparse_direct requires an active FEM demag backend to export Poisson sparse blocks".to_string(),
                });
            }
            None
        }
    } else {
        None
    };
    // Prepare the compact map before lending the provider to the native callbacks.
    // V5 only borrows its backend during synchronous matrix extraction.
    let coupled_backend = if requests_bernstein_poisson(plan) {
        let provider = demag_tangent_provider.as_mut().ok_or_else(|| RunError {
            message: "bernstein_poisson requires the mapped Poisson provider. fallback=none".into(),
        })?;
        if provider.mapped_equilibrium.is_none() ||
            provider.magnetic_node_indices != payload.magnetic_node_indices {
            return Err(RunError {
                message: "Unverified Poisson state or mismatched compact support. fallback=none".into(),
            });
        }
        Some((provider.backend.borrowed_rf_poisson_handle(),
              provider.magnetic_node_indices.iter().map(|&i| i as u64).collect::<Vec<_>>()))
    } else {
        None
    };
    let demag_tangent_provider_user_data = demag_tangent_provider
        .as_mut()
        .map_or(std::ptr::null_mut(), |provider| {
            provider as *mut NativeBackendDemagTangentProvider as *mut c_void
        });
    let demag_tangent_provider_callback = demag_tangent_provider
        .as_ref()
        .map(|_| apply_native_backend_demag_tangent as _);
    let demag_tangent_provider_with_potential_callback = demag_tangent_provider
        .as_ref()
        .map(|_| apply_native_backend_demag_tangent_with_potential as _);
    let effective_frequency_response_demag_solver_policy = (plan.enable_demag
        && plan.demag_realization.is_some())
    .then(|| frequency_response_demag_solver_policy(plan.demag_solver_policy.clone()))
    .flatten();
    let operator_diagnostics_json = plan.domain_mesh_workflow_mode.as_ref().map(|mode| {
        serde_json::json!({
            "schema_version": "frequency_domain_operator_diagnostics.v1",
            "domain_mesh_mode": mode,
        })
        .to_string()
    });
    let mut input_preflight =
        frequency_response_input_preflight_diagnostics(plan).ok_or_else(|| RunError {
            message: "failed to build FEM frequency-response input preflight diagnostics"
                .to_string(),
        })?;
    if let Some(map) = &payload.bernstein_transfer {
        if input_preflight["coefficient_map_sha256"].as_str() != Some(map.map_sha256.as_str())
            || input_preflight["magnetic_node_count"].as_u64() != Some(payload.magnetic_node_indices.len() as u64)
        {
            return Err(RunError {
                message: "P2 RF transfer disagrees with the verified MFEM map or active count. fallback=none".into(),
            });
        }
    }
    if plan.mesh.quadratic_geometry.is_some() {
        let verification = demag_tangent_provider.as_ref()
            .and_then(|provider| provider.mapped_equilibrium.as_ref())
            .ok_or_else(|| RunError {
                message: "Missing fresh mapped equilibrium measurement. fallback=none".into(),
            })?;
        input_preflight["mapped_equilibrium"] = verification.clone();
        write_mapped_magnetic_volumes(output_dir, plan, &payload, &input_preflight)?;
    }
    write_frequency_response_input_preflight_artifact(output_dir, &input_preflight).map_err(
        |err| RunError {
            message: format!(
                "failed to write FEM frequency-response input preflight diagnostics: {err}"
            ),
        },
    )?;
    let _thread_max_iterations_guard = ThreadMaxIterationsGuard::apply(
        plan.solver_policy
            .as_ref()
            .and_then(|policy| policy.max_iterations),
    );
    write_initial_frequency_response_progress_artifact(
        output_dir,
        &plan.frequencies_hz.values_hz,
        demag_mode,
        progress_metadata,
    )
    .map_err(|err| RunError {
        message: format!("failed to write initial FEM frequency-response progress artifact: {err}"),
    })?;
    let effective_gpu_demag_mode = frequency_response_effective_gpu_demag_mode_from_sources(
        std::env::var("FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE")
            .ok()
            .as_deref(),
        std::env::var("FULLMAG_FEM_GPU_DEMAG_MODE").ok().as_deref(),
    );
    let solver_abi_options = native_driven_response_solver_abi_options(
        plan.solver_policy.as_ref(),
        effective_gpu_demag_mode.as_deref(),
    );
    let native_result =
        solve_native_driven_frequency_response(NativeDrivenFrequencyResponseRequest {
            artifact_identity,
            node_count,
            tangent_dof_count,
            alpha: payload.alpha_uniform,
            gamma0: plan.gyromagnetic_ratio,
            execution_lane,
            frequencies_hz: &plan.frequencies_hz.values_hz,
            output_directory: output_dir,
            write_response_fields: true,
            write_partial_artifacts: true,
            operator_diagnostics_json: operator_diagnostics_json.as_deref(),
            interrupt_requested: None,
            cancel_requested: cancel_callback_ref,
            progress_callback: progress_callback_ref,
            requires_periodic_airbox_dynamic_demag: payload.requires_periodic_airbox_dynamic_demag,
            requires_floquet_airbox_dynamic_demag: payload.requires_floquet_airbox_dynamic_demag,
            magnetic_periodic_constraint_set_count: payload.magnetic_periodic_constraint_set_count,
            magnetostatic_periodic_constraint_set_count: payload
                .magnetostatic_periodic_constraint_set_count,
            periodic_airbox_delta_m_tangent_dof_count: payload
                .periodic_airbox_delta_m_tangent_dof_count,
            periodic_airbox_delta_phi_dof_count: payload.periodic_airbox_delta_phi_dof_count,
            periodic_airbox_magnetostatic_periodic_node_pairs: &payload
                .periodic_airbox_magnetostatic_periodic_node_pairs,
            periodic_airbox_coupled_block_problem,
            tiny_validation_problem: None,
            gpu_direct_policy,
            demag_sparse_blocks: exported_demag_sparse_blocks.as_ref().map(|guard| &guard.0),
            solver_relative_tolerance: solver_abi_options.solver_relative_tolerance,
            solver_absolute_tolerance: None,
            solver_max_iterations: solver_abi_options.solver_max_iterations,
            solver_restart_iterations: solver_abi_options.solver_restart_iterations,
            solver_progress_interval_iterations: None,
            preconditioner_variant: solver_abi_options.preconditioner_variant,
            preconditioner_workspace_bytes: solver_abi_options.preconditioner_workspace_bytes,
            gpu_demag_mode: solver_abi_options.gpu_demag_mode,
            mfem_operator_problem: Some(NativeDrivenFrequencyResponseMfemOperatorProblem {
                equilibrium_m: &payload.equilibrium_magnetization,
                h_ext_a_per_m: &payload.h_ext_a_per_m,
                uniaxial_anisotropy_axis: payload.uniaxial_anisotropy_axis.as_ref(),
                uniaxial_anisotropy_field_a_per_m: payload.uniaxial_anisotropy_field_a_per_m,
                alpha_per_node: payload.alpha_per_node.as_deref(),
                drive_real: &payload.drive_tangent_real,
                drive_imag: Some(&payload.drive_tangent_imag),
                exchange_edges: &payload.exchange_edges,
                p1_cpu_rows: payload.p1_cpu_rows.as_ref().zip(static_h_eff_parallel_a_per_m.as_deref())
                    .map(|(rows, field)| OpenCpuResponseRows {
                        bernstein_edges: payload.bernstein_transfer.as_ref().map(|m| m.edges.as_slice()),
                        poisson_backend: coupled_backend.as_ref().map(|(h, map)| (*h, map.as_slice())),
                        moments_am2: payload.magnetic_moments_am2.as_deref(),
                        scales: &rows.exchange_row_scale,
                        longitudinal: field,
                        field_norm_sq_a2_m: payload.field_norm_sq_a2_m,
                        excitation_phase_rad: plan.excitation.phase_rad,
                    }),
                dmi_elements: &payload.dmi_elements,
                dmi_lumped_mass: payload.dmi_lumped_mass.as_deref(),
                dmi_ms_field: payload.dmi_ms_field.as_deref(),
                dmi_uniform_ms: payload.dmi_uniform_ms,
                observable_ms_field: payload.observable_ms_field.as_deref(),
                observable_uniform_ms: payload.observable_uniform_ms,
                include_zeeman: true,
                static_periodic_node_pairs: &payload.static_periodic_node_pairs,
                floquet_k_vector_rad_per_m: payload.floquet_k_vector_rad_per_m,
                phase_convention: crate::native_fem::FrequencyDomainPhaseConvention::ExpIOmegaT,
                floquet_periodic_pairs: &floquet_periodic_pairs,
                #[cfg(feature = "fem-native")]
                apply_demag_tangent: demag_tangent_provider_callback,
                apply_demag_tangent_with_potential: demag_tangent_provider_with_potential_callback,
                demag_tangent_user_data: demag_tangent_provider_user_data,
                demag_tangent_matrix_row_major: None,
                exchange_inv_mu0_ms_volume: payload.exchange_inv_mu0_ms_volume.as_deref(),
                static_h_eff_parallel_a_per_m: static_h_eff_parallel_a_per_m.as_deref(),
                h_drive_tangent_real: Some(&payload.h_drive_tangent_real),
                h_drive_tangent_imag: Some(&payload.h_drive_tangent_imag),
                observable_node_volumes_m3: payload.observable_node_volumes_m3.as_deref(),
                applied_field_norm_sq_a2_m: payload.field_norm_sq_a2_m,
                excitation_kind: Some(payload.excitation_kind),
            }),
        });
    let native_result = native_result.map_err(|message| RunError {
        message: format!(
            "native FEM production {} frequency response is required for this plan but could not be invoked: {message}",
            if requested_gpu { "GPU" } else { "CPU" }
        ),
    })?;
    let default_resolved_solver_method = resolved_frequency_response_solver_method_name(
        requested_gpu,
        payload.requires_periodic_airbox_dynamic_demag
            || payload.requires_floquet_airbox_dynamic_demag,
    );
    let mut runtime_solver_provenance = resolve_native_frequency_response_solver_provenance(
        &native_result.diagnostics_json,
        default_resolved_solver_method,
    );
    if requests_bernstein_two_level(plan) && native_result.status == NativeFrequencyDomainStatus::Ok {
        let map = payload.bernstein_transfer.as_ref().ok_or_else(|| RunError {
            message: "Missing Bernstein two-level edge map. fallback=none".into(),
        })?;
        verify_bernstein_two_level_provenance(
            &mut runtime_solver_provenance,
            &native_result.diagnostics_json,
            payload.magnetic_node_indices.len(),
            map.edges.len(),
            plan.solver_policy.as_ref().and_then(|p| p.preconditioner)
                .ok_or_else(|| RunError { message: "Missing Bernstein preconditioner selection".into() })?,
            plan.solver_policy.as_ref().and_then(|policy| policy.preconditioner_workspace_bytes),
        )?;
    }
    patch_frequency_response_solver_diagnostics_with_native_provenance(
        output_dir,
        effective_frequency_response_demag_solver_policy.as_ref(),
        Some(&input_preflight),
        Some(requested_frequency_response_solver_method_name(
            plan.solver_policy.as_ref(),
        )),
        Some(runtime_solver_provenance.resolved_solver_method.as_str()),
        (!runtime_solver_provenance.extra_fields.is_empty())
            .then_some(&runtime_solver_provenance.extra_fields),
        payload.p1_cpu_rows.as_ref().map(|_| payload.excitation_kind),
    )
    .map_err(|err| RunError {
        message: format!(
            "native FEM frequency response finished, but the runner failed to patch solver diagnostics: {err}"
        ),
    })?;
    if let Some(diagnostics) = demag_tangent_provider
        .as_ref()
        .and_then(NativeBackendDemagTangentProvider::dynamic_flux_diagnostics)
    {
        patch_frequency_response_periodic_airbox_flux_diagnostics(output_dir, diagnostics)
            .map_err(|err| RunError {
                message: format!(
                    "native FEM frequency response finished, but the runner failed to patch periodic-airbox flux diagnostics: {err}"
                ),
            })?;
    }
    let final_native_progress = *last_native_progress.borrow();
    if let Some(progress) = final_native_progress {
        let final_written_frequency_point_artifacts =
            if native_result.written_frequency_point_artifacts > 0 {
                native_result.written_frequency_point_artifacts
            } else {
                interrupted_frequency_response_point_artifact_count(output_dir)
            };
        let final_artifact_manifest_path = if native_result.artifact_manifest_path.is_empty() {
            None
        } else {
            Some(native_result.artifact_manifest_path.as_str())
        };
        preserve_native_frequency_response_progress_artifact(
            output_dir,
            progress,
            demag_mode,
            response_frequency_range_hz,
            native_result.status,
            final_written_frequency_point_artifacts,
            final_artifact_manifest_path,
            progress_metadata,
        )
        .map_err(|err| RunError {
                message: format!(
                    "native FEM frequency response finished, but the runner failed to preserve native progress telemetry: {err}"
                ),
            })?;
    }
    preserve_interrupted_frequency_response_progress_artifact_if_needed(
        output_dir,
        &plan.frequencies_hz.values_hz,
        demag_mode,
        native_result.status,
        progress_metadata,
    )
    .map_err(|err| RunError {
        message: format!(
            "native FEM frequency response was interrupted, but the runner failed to preserve interrupted progress state: {err}"
        ),
    })?;
    patch_frequency_response_manifest_equilibrium_provenance(
        output_dir,
        native_result.status,
        plan.equilibrium_provenance.as_ref(),
    )
    .map_err(|err| RunError {
        message: format!(
            "native FEM frequency response finished, but the runner failed to preserve equilibrium provenance: {err}"
        ),
    })?;
    if matches!(
        native_result.status,
        NativeFrequencyDomainStatus::Ok | NativeFrequencyDomainStatus::Interrupted
    ) && native_result.completed_frequency_count > 0
    {
        let fmr_written = crate::eigen::write_fmr_analysis_artifacts_from_native_sweep_json(
            output_dir,
            plan.frequencies_hz.values_hz.len(),
            native_result.status == NativeFrequencyDomainStatus::Interrupted,
        )
        .unwrap_or(false);
        let _ = patch_frequency_response_manifest_excitation_and_fmr_paths(
            output_dir,
            plan,
            payload.excitation_kind,
            fmr_written,
        );
    }
    match native_result.status {
        NativeFrequencyDomainStatus::Ok | NativeFrequencyDomainStatus::Interrupted => {
            let cancelled = native_result.status == NativeFrequencyDomainStatus::Interrupted;
            let status = if cancelled {
                RunStatus::Cancelled
            } else {
                RunStatus::Completed
            };
            Ok(ExecutedRun {
                result: RunResult {
                    status,
                    steps: vec![StepStats {
                        step: native_result.completed_frequency_count,
                        time: 0.0,
                        dt: 0.0,
                        max_h_eff: payload.drive_norm,
                        ..StepStats::default()
                    }],
                    final_magnetization: plan.equilibrium_magnetization.clone(),
                    completion: Some(crate::relaxation::resolve_stage_completion(
                        status,
                        None,
                        crate::relaxation::RelaxationCompletionMetrics::default(),
                    )),
                },
                initial_magnetization: plan.equilibrium_magnetization.clone(),
                field_snapshots: Vec::new(),
                field_snapshot_count: 0,
                auxiliary_artifacts: Vec::new(),
                provenance: ExecutionProvenance {
                    execution_engine: if requested_gpu {
                        "native_fem.frequency_domain.production_gpu".to_string()
                    } else {
                        "native_fem.frequency_domain.production_cpu".to_string()
                    },
                    precision: "double".to_string(),
                    demag_operator_kind: None,
                    ..ExecutionProvenance::default()
                },
            })
        }
        NativeFrequencyDomainStatus::Unavailable => Err(RunError {
            message: native_frequency_response_failure_message(
                if requested_gpu {
                    "native FEM production GPU frequency response is unavailable for a supported production slice"
                } else if payload.requires_native_backend_demag_tangent_provider {
                    "native FEM production CPU periodic-airbox frequency response provider path is unavailable for this plan"
                } else {
                    "native FEM production CPU frequency response is unavailable for a supported production slice"
                },
                native_result.status,
                &native_result.error_message,
                &native_result.diagnostics_json,
                &native_result.result_json,
            ),
        }),
        NativeFrequencyDomainStatus::ValidationError
        | NativeFrequencyDomainStatus::OperatorError
        | NativeFrequencyDomainStatus::SolveError
        | NativeFrequencyDomainStatus::ArtifactError => Err(RunError {
            message: native_frequency_response_failure_message(
                if requested_gpu {
                    "native FEM production GPU frequency response failed"
                } else {
                    "native FEM production CPU frequency response failed"
                },
                native_result.status,
                &native_result.error_message,
                &native_result.diagnostics_json,
                &native_result.result_json,
            ),
        }),
    }
}

#[cfg(feature = "fem-native")]
fn native_frequency_response_failure_message(
    prefix: &str,
    status: NativeFrequencyDomainStatus,
    error_message: &str,
    diagnostics_json: &str,
    result_json: &str,
) -> String {
    let native_status = native_frequency_domain_status_label(status);
    let diagnostics_status = frequency_domain_json_status(diagnostics_json);
    let result_status = frequency_domain_json_status(result_json);
    let mut details = format!("{prefix}: native_status={native_status}");
    if let Some(status) = diagnostics_status.as_deref() {
        details.push_str(", diagnostics_status=");
        details.push_str(status);
    }
    if let Some(status) = result_status.as_deref() {
        details.push_str(", result_status=");
        details.push_str(status);
    }
    if let Some(total_iteration_count) =
        frequency_domain_json_u64(diagnostics_json, "total_iteration_count")
    {
        details.push_str(", total_iteration_count=");
        details.push_str(&total_iteration_count.to_string());
    }
    if let Some(max_iterations_for_frequency) =
        frequency_domain_json_u64(diagnostics_json, "max_iterations_for_frequency")
    {
        details.push_str(", max_iterations_for_frequency=");
        details.push_str(&max_iterations_for_frequency.to_string());
    }
    if let Some(relative_residual_l2_norm) =
        frequency_domain_json_f64(diagnostics_json, "relative_residual_l2_norm")
    {
        details.push_str(", relative_residual_l2_norm=");
        details.push_str(&relative_residual_l2_norm.to_string());
    }
    if !error_message.is_empty() {
        details.push_str(": ");
        details.push_str(error_message);
    }
    details
}

#[cfg(any(feature = "fem-native", test))]
fn native_frequency_domain_status_label(status: NativeFrequencyDomainStatus) -> &'static str {
    match status {
        NativeFrequencyDomainStatus::Ok => "ok",
        NativeFrequencyDomainStatus::Unavailable => "unavailable",
        NativeFrequencyDomainStatus::ValidationError => "validation_error",
        NativeFrequencyDomainStatus::OperatorError => "operator_error",
        NativeFrequencyDomainStatus::SolveError => "solve_error",
        NativeFrequencyDomainStatus::ArtifactError => "artifact_error",
        NativeFrequencyDomainStatus::Interrupted => "interrupted",
    }
}

#[cfg(any(feature = "fem-native", test))]
fn native_frequency_domain_progress_status(status: NativeFrequencyDomainStatus) -> &'static str {
    match status {
        NativeFrequencyDomainStatus::Ok => "ready",
        other => native_frequency_domain_status_label(other),
    }
}

#[cfg(any(feature = "fem-native", test))]
fn native_frequency_domain_progress_state(status: NativeFrequencyDomainStatus) -> &'static str {
    match status {
        NativeFrequencyDomainStatus::Ok => "completed",
        other => native_frequency_domain_status_label(other),
    }
}

#[cfg(feature = "fem-native")]
fn frequency_domain_json_status(json: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()
        .and_then(|value| {
            value
                .get("status")
                .and_then(|status| status.as_str())
                .map(str::to_string)
        })
}

#[cfg(feature = "fem-native")]
fn frequency_domain_json_u64(json: &str, key: &str) -> Option<u64> {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()
        .and_then(|value| value.get(key).and_then(|number| number.as_u64()))
}

#[cfg(feature = "fem-native")]
fn frequency_domain_json_f64(json: &str, key: &str) -> Option<f64> {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()
        .and_then(|value| value.get(key).and_then(|number| number.as_f64()))
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct OpenCpuResponseRows<'a> {
    pub bernstein_edges: Option<&'a [[u32; 2]]>,
    #[cfg(feature = "fem-native")]
    pub poisson_backend: Option<(*mut ffi::fullmag_fem_backend, &'a [u64])>,
    pub moments_am2: Option<&'a [f64]>,
    pub scales: &'a [f64],
    pub longitudinal: &'a [f64],
    pub field_norm_sq_a2_m: Option<f64>,
    pub excitation_phase_rad: f64,
}

#[cfg(feature = "fem-native")]
struct BernsteinTwoLevelMap {
    edges: Vec<[u32; 2]>,
    map_sha256: String,
}

#[cfg(feature = "fem-native")]
struct NativeProductionCpuPayload {
    bernstein_transfer: Option<BernsteinTwoLevelMap>,
    magnetic_moments_am2: Option<Vec<f64>>,
    p1_cpu_rows: Option<open_p1::Rows>,
    field_norm_sq_a2_m: Option<f64>,
    equilibrium_magnetization: Vec<[f64; 3]>,
    magnetic_node_indices: Vec<usize>,
    h_ext_a_per_m: [f64; 3],
    uniaxial_anisotropy_axis: Option<[f64; 3]>,
    uniaxial_anisotropy_field_a_per_m: f64,
    alpha_uniform: f64,
    alpha_per_node: Option<Vec<f64>>,
    drive_tangent_real: Vec<f64>,
    drive_tangent_imag: Vec<f64>,
    h_drive_tangent_real: Vec<f64>,
    h_drive_tangent_imag: Vec<f64>,
    exchange_edges: Vec<NativeDrivenFrequencyResponseExchangeEdge>,
    exchange_inv_mu0_ms_volume: Option<Vec<f64>>,
    static_h_eff_parallel_base_a_per_m: Option<Vec<f64>>,
    observable_node_volumes_m3: Option<Vec<f64>>,
    excitation_kind: &'static str,
    dmi_elements: Vec<NativeDrivenFrequencyResponseDmiElement>,
    dmi_lumped_mass: Option<Vec<f64>>,
    dmi_ms_field: Option<Vec<f64>>,
    dmi_uniform_ms: f64,
    observable_ms_field: Option<Vec<f64>>,
    observable_uniform_ms: f64,
    drive_norm: f64,
    static_periodic_node_pairs: Vec<NativeDrivenFrequencyResponsePeriodicNodePair>,
    floquet_k_vector_rad_per_m: Option<[f64; 3]>,
    floquet_periodic_pairs: Vec<FloquetPeriodicPairMetadata>,
    periodic_airbox_magnetostatic_periodic_node_pairs:
        Vec<NativeDrivenFrequencyResponsePeriodicNodePair>,
    requires_periodic_airbox_dynamic_demag: bool,
    requires_floquet_airbox_dynamic_demag: bool,
    requires_native_backend_demag_tangent_provider: bool,
    magnetic_periodic_constraint_set_count: u64,
    magnetostatic_periodic_constraint_set_count: u64,
    periodic_airbox_delta_m_tangent_dof_count: u64,
    periodic_airbox_delta_phi_dof_count: u64,
}

#[cfg(feature = "fem-native")]
fn periodic_airbox_coupled_block_problem(
    _payload: &NativeProductionCpuPayload,
) -> Option<NativeDrivenFrequencyResponsePeriodicAirboxCoupledBlockProblem<'_>> {
    None
}

#[cfg(any(feature = "fem-native", test))]
#[derive(Debug, Clone, PartialEq)]
struct FloquetPeriodicPairMetadata {
    pair_id: String,
    node_a: u64,
    node_b: u64,
    translation_m: [f64; 3],
    phase_rad: f64,
}

#[cfg(feature = "fem-native")]
struct DemagPoissonSparseBlocksGuard(ffi::fullmag_fem_demag_poisson_sparse_blocks);

#[cfg(feature = "fem-native")]
impl Drop for DemagPoissonSparseBlocksGuard {
    fn drop(&mut self) {
        unsafe {
            ffi::fullmag_fem_demag_poisson_sparse_blocks_destroy(&mut self.0);
        }
    }
}

/// Always use the equilibrium loaded into the RF operator. A previous stopping
/// reason cannot establish stationarity for a different field or material.
#[cfg(feature = "fem-native")]
fn verify_mapped_equilibrium(
    backend: &mut NativeFemBackend,
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    payload: &NativeProductionCpuPayload,
) -> Result<serde_json::Value, RunError> {
    let volumes = payload.observable_node_volumes_m3.as_deref().ok_or_else(|| RunError {
        message: "Mapped RF payload lacks magnetic control volumes".into(),
    })?;
    // A uniform material uses the scalar RF ABI. Derive W for this check
    // without advertising a DG0 data block to the driven solver.
    let uniform_moments;
    let moments = if plan.dg0_material.is_some() {
        payload.magnetic_moments_am2.as_deref().ok_or_else(|| RunError {
            message: "DG0 RF payload lacks magnetic control moments".into(),
        })?
    } else {
        uniform_moments = volumes.iter().map(|v| v * plan.material.saturation_magnetisation)
            .collect::<Vec<_>>();
        uniform_moments.as_slice()
    };
    let (measured, upper) = backend.verify_mapped_stationarity(
        &payload.magnetic_node_indices, volumes, moments,
    )?;
    let field = backend.copy_linearization_field(
        ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_EX,
        plan.equilibrium_magnetization.len(),
    )?;
    let discrepancy = payload.mapped_exchange_discrepancy(field)?;
    NativeFemBackend::require_mapped_stationarity(measured, upper + discrepancy)
        .map_err(|error| RunError {
            message: format!("{} Exchange row discrepancy={discrepancy:.8e} A/m", error.message),
        })?;
    Ok(serde_json::json!({
        "max_torque_apm": measured,
        "demag_realization": plan.demag_realization,
        "poisson_upper_apm": upper,
        "exchange_discrepancy_apm": discrepancy,
        "upper_apm": upper + discrepancy,
        "handoff_sha256": plan.dg0_material.as_ref().and_then(|d| d.handoff_sha256.as_ref())
            .or(plan.mapped_uniform_handoff_sha256.as_ref()),
    }))
}

#[cfg(feature = "fem-native")]
fn write_mapped_magnetic_volumes(
    output_dir: &Path,
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    payload: &NativeProductionCpuPayload,
    preflight: &serde_json::Value,
) -> Result<(), RunError> {
    // Limit this row-by-row diagnostic to small validation problems. All
    // sizes have already had every control compared with the Poisson space.
    if payload.magnetic_node_indices.len() > 4096 { return Ok(()); }
    let data = serde_json::json!({
        "schema_version": "fullmag.fem.frequency_response_magnetic_volumes.v1",
        "topology_fingerprint": plan.mesh.topology_fingerprint_v6(),
        "coefficient_map_sha256": preflight["coefficient_map_sha256"],
        "magnetization_order": plan.fe_order,
        "magnetic_node_indices": payload.magnetic_node_indices,
        "volumes_m3": payload.observable_node_volumes_m3,
    });
    let directory = output_dir.join("response/diagnostics");
    std::fs::create_dir_all(&directory)
        .and_then(|()| std::fs::write(directory.join("magnetic_volumes.v1.json"), data.to_string()))
        .map_err(|error| RunError {
            message: format!("Cannot write mapped RF control volumes: {error}"),
        })
}

#[cfg(feature = "fem-native")]
struct NativeBackendDemagTangentProvider {
    backend: NativeFemBackend,
    tangent_basis: Vec<([f64; 3], [f64; 3])>,
    magnetic_node_indices: Vec<usize>,
    full_node_count: usize,
    trace_enabled: bool,
    flux_monitor: Option<PeriodicAirboxDynamicFluxMonitor>,
    mapped_equilibrium: Option<serde_json::Value>,
}

/// Qualify one immutable DG0 equilibrium handoff without starting a frequency
/// sweep. The native RF bindings are feature-gated. Execution is CPU only.
#[cfg(feature = "fem-native")]
pub fn verify_mapped_dg0_equilibrium_handoff(
    target: &fullmag_ir::ExecutionPlanIR,
    source_layout: &serde_json::Value,
    values: &[[f64; 3]],
) -> Result<(), RunError> {
    let materialized = crate::materialize_study_magnetization_input(target, source_layout, values)?;
    let fullmag_ir::BackendPlanIR::FemFrequencyResponse(plan) = &materialized.backend_plan else {
        return Err(RunError { message: "DG0 handoff requires a FEM frequency response target".into() });
    };
    validate_dg0_response_input(plan, Some(false))?;
    let payload = build_native_production_cpu_payload(plan).ok_or_else(|| RunError {
        message: "Cannot assemble the mapped DG0 RF control measures. fallback=none".into(),
    })?;
    NativeBackendDemagTangentProvider::create(plan, &payload, false)?;
    Ok(())
}

#[cfg(feature = "fem-native")]
impl NativeBackendDemagTangentProvider {
    fn create(
        plan: &fullmag_ir::FemFrequencyResponsePlanIR,
        payload: &NativeProductionCpuPayload,
        resolved_gpu: bool,
    ) -> Result<Self, RunError> {
        let backend_plan = frequency_response_demag_backend_plan_for_lane(plan, resolved_gpu)?;
        let trace_enabled = frequency_response_trace_enabled();
        let create_start = Instant::now();
        if trace_enabled {
            eprintln!(
                "[fullmag-runner] frequency-response demag tangent provider: creating backend nodes={} elements={} demag={} exchange={} periodic_node_pairs={} source_exchange={} source_periodic_node_pairs={}",
                plan.mesh.nodes.len(),
                plan.mesh.cell_count(),
                plan.enable_demag,
                backend_plan.enable_exchange,
                backend_plan.mesh.periodic_node_pairs.len(),
                plan.enable_exchange,
                plan.mesh.periodic_node_pairs.len()
            );
        }
        let mut backend = if plan.dg0_material.is_some() {
            if payload.magnetic_moments_am2.is_none() {
                return Err(RunError { message: "Missing DG0 RF control moments".into() });
            }
            NativeFemBackend::create_for_dg0_response(
                &backend_plan, &payload.magnetic_node_indices,
                payload.observable_ms_field.as_deref().ok_or_else(|| RunError {
                    message: "Missing DG0 RF observable weights".into(),
                })?,
            )?
        } else {
            NativeFemBackend::create_with_initial_effective_field(&backend_plan, false)?
        };
        if trace_enabled {
            eprintln!(
                "[fullmag-runner] frequency-response demag tangent provider: backend created in {:.3}s",
                create_start.elapsed().as_secs_f64()
            );
        }
        let upload_start = Instant::now();
        backend.upload_magnetization(&plan.equilibrium_magnetization)?;
        let mapped_equilibrium = if plan.mesh.quadratic_geometry.is_some() {
            Some(verify_mapped_equilibrium(&mut backend, plan, payload)?)
        } else {
            None
        };
        if trace_enabled {
            eprintln!(
                "[fullmag-runner] frequency-response demag tangent provider: equilibrium uploaded in {:.3}s",
                upload_start.elapsed().as_secs_f64()
            );
        }
        let basis_start = Instant::now();
        let tangent_basis = payload
            .equilibrium_magnetization
            .iter()
            .map(|m| {
                tangent_basis(*m).ok_or_else(|| RunError {
                    message:
                        "FEM frequency response equilibrium magnetization must define tangent bases"
                            .to_string(),
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        if trace_enabled {
            eprintln!(
                "[fullmag-runner] frequency-response demag tangent provider: tangent basis built in {:.3}s",
                basis_start.elapsed().as_secs_f64()
            );
        }
        Ok(Self {
            backend,
            tangent_basis,
            magnetic_node_indices: payload.magnetic_node_indices.clone(),
            full_node_count: plan.equilibrium_magnetization.len(),
            trace_enabled,
            flux_monitor: PeriodicAirboxDynamicFluxMonitor::from_plan(plan),
            mapped_equilibrium,
        })
    }

    fn dynamic_flux_diagnostics(&self) -> Option<PeriodicAirboxDynamicFluxDiagnostics> {
        self.flux_monitor
            .as_ref()
            .and_then(PeriodicAirboxDynamicFluxMonitor::diagnostics)
    }
}

#[cfg(any(feature = "fem-native", test))]
#[derive(Debug, Clone, Copy)]
struct PeriodicAirboxDynamicFluxDiagnostics {
    max_residual_t: f64,
}

#[cfg(any(feature = "fem-native", test))]
#[derive(Debug, Clone)]
struct PeriodicAirboxDynamicFluxPair {
    node_a: usize,
    node_b: usize,
    normal: [f64; 3],
}

#[cfg(any(feature = "fem-native", test))]
#[derive(Debug, Clone)]
struct PeriodicAirboxDynamicFluxMonitor {
    pairs: Vec<PeriodicAirboxDynamicFluxPair>,
    magnetic_node: Vec<bool>,
    ms_a_per_m: Vec<f64>,
    max_residual_t: f64,
    sample_count: usize,
}

#[cfg(any(feature = "fem-native", test))]
impl PeriodicAirboxDynamicFluxMonitor {
    fn from_plan(plan: &fullmag_ir::FemFrequencyResponsePlanIR) -> Option<Self> {
        if plan.magnetostatic_bc != fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0 {
            return None;
        }
        let constraint_set = plan.periodic_constraint_sets.iter().find(|constraint| {
            constraint.unknown_family
                == fullmag_ir::PeriodicUnknownFamilyIR::MagnetostaticPotentialDynamic
                && constraint.domain_scope
                    == fullmag_ir::PeriodicDomainScopeIR::MagnetostaticDomainWithAir
        })?;
        let node_count = plan.mesh.nodes.len();
        if node_count == 0 || plan.equilibrium_magnetization.len() != node_count {
            return None;
        }
        let boundary_normals = plan
            .mesh
            .periodic_boundary_pairs
            .iter()
            .filter_map(|boundary_pair| {
                periodic_boundary_pair_unit_normal(boundary_pair)
                    .map(|normal| (boundary_pair.pair_id.as_str(), normal))
            })
            .collect::<BTreeMap<_, _>>();
        let mut pairs = Vec::new();
        for pair in &plan.mesh.periodic_node_pairs {
            if !constraint_set.pair_ids.is_empty()
                && !constraint_set.pair_ids.contains(&pair.pair_id)
            {
                continue;
            }
            let node_a = pair.node_a as usize;
            let node_b = pair.node_b as usize;
            if node_a >= node_count || node_b >= node_count || node_a == node_b {
                return None;
            }
            let normal = *boundary_normals.get(pair.pair_id.as_str())?;
            pairs.push(PeriodicAirboxDynamicFluxPair {
                node_a,
                node_b,
                normal,
            });
        }
        if pairs.is_empty() {
            return None;
        }
        let magnetic_node = plan
            .equilibrium_magnetization
            .iter()
            .map(|m| dot3(*m, *m).sqrt() > 1.0e-12)
            .collect::<Vec<_>>();
        let ms_a_per_m = (0..node_count)
            .map(|node_index| {
                plan.material
                    .ms_field
                    .as_ref()
                    .and_then(|values| values.get(node_index))
                    .copied()
                    .unwrap_or(plan.material.saturation_magnetisation)
            })
            .collect::<Vec<_>>();
        if ms_a_per_m
            .iter()
            .any(|value| !value.is_finite() || *value < 0.0)
        {
            return None;
        }
        Some(Self {
            pairs,
            magnetic_node,
            ms_a_per_m,
            max_residual_t: 0.0,
            sample_count: 0,
        })
    }

    fn record(&mut self, delta_m: &[[f64; 3]], delta_h: &[[f64; 3]]) -> Option<()> {
        if delta_m.len() != self.magnetic_node.len() || delta_h.len() != self.magnetic_node.len() {
            return None;
        }
        for pair in &self.pairs {
            let b_a =
                self.dynamic_b_vector(pair.node_a, delta_m[pair.node_a], delta_h[pair.node_a]);
            let b_b =
                self.dynamic_b_vector(pair.node_b, delta_m[pair.node_b], delta_h[pair.node_b]);
            let residual = dot3(
                [b_a[0] - b_b[0], b_a[1] - b_b[1], b_a[2] - b_b[2]],
                pair.normal,
            )
            .abs();
            if !residual.is_finite() {
                return None;
            }
            self.max_residual_t = self.max_residual_t.max(residual);
        }
        self.sample_count += 1;
        Some(())
    }

    fn diagnostics(&self) -> Option<PeriodicAirboxDynamicFluxDiagnostics> {
        (self.sample_count > 0).then_some(PeriodicAirboxDynamicFluxDiagnostics {
            max_residual_t: self.max_residual_t,
        })
    }

    fn dynamic_b_vector(
        &self,
        node_index: usize,
        delta_m: [f64; 3],
        delta_h: [f64; 3],
    ) -> [f64; 3] {
        let ms = if self.magnetic_node[node_index] {
            self.ms_a_per_m[node_index]
        } else {
            0.0
        };
        [
            crate::MU0 * (delta_h[0] + ms * delta_m[0]),
            crate::MU0 * (delta_h[1] + ms * delta_m[1]),
            crate::MU0 * (delta_h[2] + ms * delta_m[2]),
        ]
    }
}

#[cfg(any(feature = "fem-native", test))]
fn periodic_boundary_pair_unit_normal(
    boundary_pair: &fullmag_ir::MeshPeriodicBoundaryPairIR,
) -> Option<[f64; 3]> {
    if let Some(translation) = boundary_pair.translation {
        let norm = dot3(translation, translation).sqrt();
        if norm > f64::EPSILON {
            return Some([
                translation[0] / norm,
                translation[1] / norm,
                translation[2] / norm,
            ]);
        }
    }
    match boundary_pair.axis_hint.as_deref() {
        Some("x") => Some([1.0, 0.0, 0.0]),
        Some("y") => Some([0.0, 1.0, 0.0]),
        Some("z") => Some([0.0, 0.0, 1.0]),
        _ => None,
    }
}

#[cfg(any(feature = "fem-native", test))]
fn build_frequency_response_region_materials(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> Vec<fullmag_ir::FemRegionMaterialIR> {
    let mut out = Vec::new();
    let mut seen_markers = std::collections::BTreeSet::new();
    for part in &plan.mesh_parts {
        if part.role != fullmag_ir::FemMeshPartRole::MagneticObject {
            continue;
        }
        let object_id = part
            .object_id
            .clone()
            .unwrap_or_else(|| part.id.clone());
        match &part.element_selector {
            fullmag_ir::FemMeshPartSelector::ElementMarkerSet { markers } => {
                for &marker in markers {
                    if marker != 0 && seen_markers.insert(marker) {
                        out.push(fullmag_ir::FemRegionMaterialIR {
                            object_id: object_id.clone(),
                            material: plan.material.clone(),
                            element_marker: marker,
                        });
                    }
                }
            }
            fullmag_ir::FemMeshPartSelector::ElementRange { start, count } => {
                let s = *start as usize;
                let e = s.saturating_add(*count as usize);
                for cell_idx in s..e {
                    if let Some(&marker) = plan.mesh.element_markers.get(cell_idx) {
                        if marker != 0 && seen_markers.insert(marker) {
                            out.push(fullmag_ir::FemRegionMaterialIR {
                                object_id: object_id.clone(),
                                material: plan.material.clone(),
                                element_marker: marker,
                            });
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
fn frequency_response_demag_backend_plan(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> fullmag_ir::FemPlanIR {
    frequency_response_demag_backend_plan_for_lane(
        plan,
        plan.requested_device == fullmag_ir::ExecutionDevice::Gpu,
    ).expect("valid demag fixture")
}

#[cfg(any(feature = "fem-native", test))]
fn frequency_response_demag_backend_plan_for_lane(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    resolved_gpu: bool,
) -> Result<fullmag_ir::FemPlanIR, RunError> {
    if plan.mesh.quadratic_geometry.is_some()
        && (resolved_gpu || plan.requested_device != fullmag_ir::ExecutionDevice::Cpu)
    {
        return Err(RunError { message: "Mapped RF Poisson requires explicit CPU. fallback=none".into() });
    }
    let mfem_device_string =
        frequency_response_demag_provider_mfem_device_for_lane(plan, resolved_gpu).to_string();
    let mut mesh = plan.mesh.clone();
    if mesh.quadratic_geometry.is_some() {
        // Keep the entire potential domain. Only the magnetic source and
        // target masks change, exactly as for exchange and the RF norm.
        let markers = open_p2::magnetic_markers(plan).ok_or_else(|| RunError {
            message: "Invalid magnetic domain selection for mapped RF demagnetization".into(),
        })?;
        if let std::borrow::Cow::Owned(selected) = markers {
            mesh.element_markers = selected;
        }
    }
    let (ms_element_field, a_element_field, region_materials) = if let Some(data) = &plan.dg0_material {
        if let Some(reason) = open_p2::rejection(plan) {
            return Err(RunError { message: reason.into() });
        }
        // Validate again against the actual Poisson mesh. A different marker
        // mask would change the source without changing the RF matrix.
        let (ms, a) = data.cell_fields(&mesh, plan.material.damping)
            .map_err(|message| RunError { message })?;
        (Some(ms), Some(a), data.regions.clone())
    } else {
        (None, None, build_frequency_response_region_materials(plan))
    };
    Ok(fullmag_ir::FemPlanIR {
        gpu_bb_preconditioner: None,
        mesh_name: plan.mesh_name.clone(),
        mesh_source: plan.mesh_source.clone(),
        mesh,
        object_segments: plan.object_segments.clone(),
        mesh_parts: plan.mesh_parts.clone(),
        mesh_build_report: plan.mesh_build_report.clone(),
        domain_mesh_mode: plan.domain_mesh_mode,
        domain_frame: plan.domain_frame.clone(),
        fe_order: plan.fe_order,
        hmax: plan.hmax,
        initial_magnetization: plan.equilibrium_magnetization.clone(),
        frozen_spins: None,
        material: plan.material.clone(),
        anisotropy_axis_field: None,
        ms_element_field,
        a_element_field,
        region_materials,
        enable_exchange: plan.enable_exchange || !plan.mesh.periodic_node_pairs.is_empty(),
        enable_demag: plan.enable_demag,
        external_field: plan.external_field,
        antenna_zeeman_masks: Vec::new(),
        solved_antenna_drive_bases: Vec::new(),
        field_drives: Vec::new(),
        field_drive_geometry_masks: Vec::new(),
        mask_field_term_bases: Vec::new(),
        time_stage: Default::default(),
        current_modules: Vec::new(),
        charge_transport_plans: Vec::new(),
        spin_transport_plans: Vec::new(),
        gyromagnetic_ratio: plan.gyromagnetic_ratio,
        precision: plan.precision,
        exchange_bc: plan.exchange_bc,
        integrator: Some(fullmag_ir::IntegratorChoice::Heun),
        fixed_timestep: Some(1.0e-13),
        adaptive_timestep: None,
        field_refresh: None,
        relaxation: None,
        demag_realization: plan.demag_realization,
        air_box_config: plan.air_box_config.clone(),
        interfacial_dmi: None,
        rotated_interfacial_dmi: None,
        dmi_interface_normal: None,
        dmi_normal_field: None,
        bulk_dmi: None,
        dind_field: None,
        dbulk_field: None,
        temperature: None,
        current_density: None,
        stt_degree: None,
        stt_beta: None,
        stt_spin_polarization: None,
        stt_lambda: None,
        stt_epsilon_prime: None,
        stt_thickness: None,
        stt_fixed_layer_position: None,
        spin_torque_contract: None,
        has_oersted_cylinder: false,
        oersted_current: None,
        oersted_radius: None,
        oersted_center: None,
        oersted_axis: None,
        oersted_field_xyz: None,
        oersted_time_dep_kind: 0,
        oersted_time_dep_freq: 0.0,
        oersted_time_dep_phase: 0.0,
        oersted_time_dep_offset: 0.0,
        oersted_time_dep_t_on: 0.0,
        oersted_time_dep_t_off: 0.0,
        magnetoelastic: None,
        mechanics: None,
        demag_solver_policy: frequency_response_demag_solver_policy(
            plan.demag_solver_policy.clone(),
        ),
        thermal_seed_config: None,
        oersted_realization: None,
        gpu_device_index: if plan.fe_order == 2 || plan.mesh.quadratic_geometry.is_some() {
            None
        } else {
            crate::solver_runtime::selection::fallback_runtime_gpu_index("fem")
                .and_then(|index| i32::try_from(index).ok())
        },
        mfem_device_string: Some(mfem_device_string),
        use_consistent_mass: (plan.fe_order == 2 || plan.mesh.quadratic_geometry.is_some()).then_some(false),
        mtj_interfaces: None,
        voronoi_realizations: Vec::new(),
        exchange_normal_field: None,
        allow_zero_ms: false,
        llb: None,
    })
}

#[cfg(test)]
fn frequency_response_demag_backend_plan_with_overrides(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    gpu_demag_mode_override: Option<&str>,
    demag_rtol_override: Option<f64>,
    demag_max_iterations_override: Option<u64>,
) -> fullmag_ir::FemPlanIR {
    let mut backend_plan = frequency_response_demag_backend_plan(plan);
    backend_plan.mfem_device_string = Some(
        frequency_response_demag_provider_mfem_device_with_mode(plan, gpu_demag_mode_override)
            .to_string(),
    );
    backend_plan.demag_solver_policy = frequency_response_demag_solver_policy_with_overrides(
        plan.demag_solver_policy.clone(),
        demag_rtol_override,
        demag_max_iterations_override,
    );
    backend_plan
}

#[cfg(any(feature = "fem-native", test))]
fn frequency_response_effective_gpu_demag_mode_from_sources(
    response_mode: Option<&str>,
    global_mode: Option<&str>,
) -> Option<String> {
    response_mode
        .map(str::trim)
        .filter(|trimmed| !trimmed.is_empty())
        .or_else(|| {
            global_mode
                .map(str::trim)
                .filter(|trimmed| !trimmed.is_empty())
        })
        .map(|value| value.to_ascii_lowercase())
}

#[cfg(any(feature = "fem-native", test))]
fn frequency_response_demag_provider_mfem_device_with_mode_for_lane(
    resolved_gpu: bool,
    effective_mode: Option<&str>,
) -> &'static str {
    if effective_mode.is_some_and(|mode| {
        matches!(mode, "hybrid_cpu_poisson" | "hybrid" | "compat")
    }) {
        return "cpu";
    }
    if resolved_gpu {
        "cuda"
    } else {
        "cpu"
    }
}

#[cfg(any(feature = "fem-native", test))]
fn frequency_response_demag_provider_mfem_device_with_mode(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    effective_mode: Option<&str>,
) -> &'static str {
    frequency_response_demag_provider_mfem_device_with_mode_for_lane(
        plan.requested_device == fullmag_ir::ExecutionDevice::Gpu,
        effective_mode,
    )
}

#[cfg(any(feature = "fem-native", test))]
fn frequency_response_demag_provider_mfem_device_for_lane(
    _plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    resolved_gpu: bool,
) -> &'static str {
    let response_mode = std::env::var("FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE").ok();
    let global_mode = std::env::var("FULLMAG_FEM_GPU_DEMAG_MODE").ok();
    let effective = frequency_response_effective_gpu_demag_mode_from_sources(
        response_mode.as_deref(),
        global_mode.as_deref(),
    );
    frequency_response_demag_provider_mfem_device_with_mode_for_lane(
        resolved_gpu,
        effective.as_deref(),
    )
}

#[cfg(any(feature = "fem-native", test))]
fn frequency_response_demag_provider_mfem_device(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> &'static str {
    frequency_response_demag_provider_mfem_device_for_lane(
        plan,
        plan.requested_device == fullmag_ir::ExecutionDevice::Gpu,
    )
}

#[cfg(feature = "fem-native")]
unsafe fn write_native_callback_error(error_message: *mut c_char, message: &str) {
    if error_message.is_null() {
        return;
    }
    let bytes = message.as_bytes();
    let len = bytes.len().min(127);
    for (index, byte) in bytes.iter().take(len).enumerate() {
        unsafe {
            *error_message.add(index) = *byte as c_char;
        }
    }
    unsafe {
        *error_message.add(len) = 0;
    }
}

#[cfg(feature = "fem-native")]
unsafe extern "C" fn apply_native_backend_demag_tangent(
    user_data: *mut c_void,
    in_: *const f64,
    out: *mut f64,
    error_message: *mut c_char,
) -> ffi::fullmag_fem_frequency_domain_status {
    if user_data.is_null() || in_.is_null() || out.is_null() {
        unsafe {
            write_native_callback_error(
                error_message,
                "native demag tangent callback received null buffer",
            );
        }
        return ffi::fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OPERATOR_ERROR;
    }
    let provider = unsafe { &mut *user_data.cast::<NativeBackendDemagTangentProvider>() };
    let node_count = provider.tangent_basis.len();
    let tangent_dof_count = node_count * 2;
    if provider.magnetic_node_indices.len() != node_count {
        unsafe {
            write_native_callback_error(
                error_message,
                "native demag tangent callback has inconsistent magnetic node mapping",
            );
        }
        return ffi::fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OPERATOR_ERROR;
    }
    let tangent_in = unsafe { std::slice::from_raw_parts(in_, tangent_dof_count) };
    let tangent_out = unsafe { std::slice::from_raw_parts_mut(out, tangent_dof_count) };
    if tangent_in.iter().all(|value| *value == 0.0) {
        tangent_out.fill(0.0);
        return ffi::fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK;
    }
    let mut delta_m = vec![[0.0; 3]; provider.full_node_count];
    for (node_index, (e1, e2)) in provider.tangent_basis.iter().enumerate() {
        let c1 = tangent_in[node_index * 2];
        let c2 = tangent_in[node_index * 2 + 1];
        let full_node_index = provider.magnetic_node_indices[node_index];
        if full_node_index >= provider.full_node_count {
            unsafe {
                write_native_callback_error(
                    error_message,
                    "native demag tangent callback magnetic node index is out of range",
                );
            }
            return ffi::fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OPERATOR_ERROR;
        }
        delta_m[full_node_index] = [
            c1 * e1[0] + c2 * e2[0],
            c1 * e1[1] + c2 * e2[1],
            c1 * e1[2] + c2 * e2[2],
        ];
    }
    let apply_start = Instant::now();
    if provider.trace_enabled {
        eprintln!(
            "[fullmag-runner] frequency-response demag tangent provider: applying demag tangent nodes={}",
            node_count
        );
    }
    let delta_h = match provider.backend.apply_demag_tangent(&delta_m) {
        Ok(delta_h) => delta_h,
        Err(err) => {
            unsafe {
                write_native_callback_error(error_message, &err.message);
            }
            return ffi::fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OPERATOR_ERROR;
        }
    };
    if provider.trace_enabled {
        eprintln!(
            "[fullmag-runner] frequency-response demag tangent provider: demag tangent applied in {:.3}s",
            apply_start.elapsed().as_secs_f64()
        );
    }
    if delta_h.len() != provider.full_node_count {
        unsafe {
            write_native_callback_error(
                error_message,
                "native demag tangent callback returned inconsistent node count",
            );
        }
        return ffi::fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OPERATOR_ERROR;
    }
    if let Some(flux_monitor) = provider.flux_monitor.as_mut() {
        if flux_monitor.record(&delta_m, &delta_h).is_none() {
            unsafe {
                write_native_callback_error(
                    error_message,
                    "native demag tangent callback could not evaluate periodic-airbox flux diagnostics",
                );
            }
            return ffi::fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OPERATOR_ERROR;
        }
    }
    for (node_index, (e1, e2)) in provider.tangent_basis.iter().enumerate() {
        let full_node_index = provider.magnetic_node_indices[node_index];
        tangent_out[node_index * 2] = dot3(delta_h[full_node_index], *e1);
        tangent_out[node_index * 2 + 1] = dot3(delta_h[full_node_index], *e2);
    }
    ffi::fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK
}

#[cfg(feature = "fem-native")]
unsafe extern "C" fn apply_native_backend_demag_tangent_with_potential(
    user_data: *mut c_void,
    in_: *const f64,
    out: *mut f64,
    out_phi: *mut f64,
    out_phi_len: u64,
    error_message: *mut c_char,
) -> ffi::fullmag_fem_frequency_domain_status {
    if user_data.is_null() || in_.is_null() || out.is_null() || out_phi.is_null() {
        unsafe {
            write_native_callback_error(
                error_message,
                "native demag tangent-with-potential callback received null buffer",
            );
        }
        return ffi::fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OPERATOR_ERROR;
    }
    let provider = unsafe { &mut *user_data.cast::<NativeBackendDemagTangentProvider>() };
    let node_count = provider.tangent_basis.len();
    let tangent_dof_count = node_count * 2;
    if provider.magnetic_node_indices.len() != node_count {
        unsafe {
            write_native_callback_error(
                error_message,
                "native demag tangent-with-potential callback has inconsistent magnetic node mapping",
            );
        }
        return ffi::fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OPERATOR_ERROR;
    }
    let tangent_in = unsafe { std::slice::from_raw_parts(in_, tangent_dof_count) };
    let tangent_out = unsafe { std::slice::from_raw_parts_mut(out, tangent_dof_count) };
    let phi_out = unsafe { std::slice::from_raw_parts_mut(out_phi, out_phi_len as usize) };
    if tangent_in.iter().all(|value| *value == 0.0) {
        tangent_out.fill(0.0);
        phi_out.fill(0.0);
        return ffi::fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK;
    }
    let mut delta_m = vec![[0.0; 3]; provider.full_node_count];
    for (node_index, (e1, e2)) in provider.tangent_basis.iter().enumerate() {
        let c1 = tangent_in[node_index * 2];
        let c2 = tangent_in[node_index * 2 + 1];
        let full_node_index = provider.magnetic_node_indices[node_index];
        if full_node_index >= provider.full_node_count {
            unsafe {
                write_native_callback_error(
                    error_message,
                    "native demag tangent-with-potential callback magnetic node index is out of range",
                );
            }
            return ffi::fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OPERATOR_ERROR;
        }
        delta_m[full_node_index] = [
            c1 * e1[0] + c2 * e2[0],
            c1 * e1[1] + c2 * e2[1],
            c1 * e1[2] + c2 * e2[2],
        ];
    }
    let apply_start = Instant::now();
    if provider.trace_enabled {
        eprintln!(
            "[fullmag-runner] frequency-response demag tangent provider: applying demag tangent with potential nodes={}",
            node_count
        );
    }
    let (delta_h, delta_phi) = match provider
        .backend
        .apply_demag_tangent_with_potential(&delta_m)
    {
        Ok(values) => values,
        Err(err) => {
            unsafe {
                write_native_callback_error(error_message, &err.message);
            }
            return ffi::fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OPERATOR_ERROR;
        }
    };
    if provider.trace_enabled {
        eprintln!(
            "[fullmag-runner] frequency-response demag tangent provider: demag tangent with potential applied in {:.3}s",
            apply_start.elapsed().as_secs_f64()
        );
    }
    if delta_h.len() != provider.full_node_count || delta_phi.len() != phi_out.len() {
        unsafe {
            write_native_callback_error(
                error_message,
                "native demag tangent-with-potential callback returned inconsistent node count",
            );
        }
        return ffi::fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OPERATOR_ERROR;
    }
    if let Some(flux_monitor) = provider.flux_monitor.as_mut() {
        if flux_monitor.record(&delta_m, &delta_h).is_none() {
            unsafe {
                write_native_callback_error(
                    error_message,
                    "native demag tangent-with-potential callback could not evaluate periodic-airbox flux diagnostics",
                );
            }
            return ffi::fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OPERATOR_ERROR;
        }
    }
    for (node_index, (e1, e2)) in provider.tangent_basis.iter().enumerate() {
        let full_node_index = provider.magnetic_node_indices[node_index];
        tangent_out[node_index * 2] = dot3(delta_h[full_node_index], *e1);
        tangent_out[node_index * 2 + 1] = dot3(delta_h[full_node_index], *e2);
    }
    phi_out.copy_from_slice(&delta_phi);
    ffi::fullmag_fem_frequency_domain_status::FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK
}

#[cfg(feature = "fem-native")]
fn build_native_production_cpu_payload(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> Option<NativeProductionCpuPayload> {
    if production_cpu_frequency_response_rejection_reason(plan).is_some() {
        return None;
    }
    build_native_production_payload_for_rows(plan, open_p1::applies(plan))
}

#[cfg(feature = "fem-native")]
fn build_native_production_gpu_payload(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> Option<NativeProductionCpuPayload> {
    if production_gpu_frequency_response_rejection_reason(plan).is_some() {
        return None;
    }
    build_native_production_payload(plan)
}

#[cfg(feature = "fem-native")]
fn build_native_production_payload(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> Option<NativeProductionCpuPayload> {
    build_native_production_payload_for_rows(plan, false)
}

#[cfg(feature = "fem-native")]
fn build_native_production_payload_for_rows(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    open_cpu: bool,
) -> Option<NativeProductionCpuPayload> {
    if (plan.mesh.quadratic_geometry.is_some() || plan.dg0_material.is_some()) && !open_cpu {
        return None;
    }
    let trace_enabled = frequency_response_trace_enabled();
    let build_start = Instant::now();
    let h_ext_a_per_m = plan.external_field.unwrap_or([0.0, 0.0, 0.0]);
    if !h_ext_a_per_m.iter().all(|value| value.is_finite()) {
        return None;
    }
    if !plan.gyromagnetic_ratio.is_finite() || plan.gyromagnetic_ratio <= 0.0 {
        return None;
    }
    let (uniaxial_anisotropy_axis, uniaxial_anisotropy_field_a_per_m) =
        build_uniaxial_anisotropy_payload(plan)?;
    if trace_enabled {
        eprintln!(
            "[fullmag-runner] frequency-response payload: material terms built in {:.3}s",
            build_start.elapsed().as_secs_f64()
        );
    }
    let excitation = plan.excitation.field_au_per_m;
    if !plan.excitation.phase_rad.is_finite() {
        return None;
    }
    let drive_norm = excitation
        .iter()
        .map(|component| component * component)
        .sum::<f64>()
        .sqrt();
    if !drive_norm.is_finite() || drive_norm <= 0.0 {
        return None;
    }
    if plan.equilibrium_magnetization.is_empty() {
        return None;
    }
    let compact_start = Instant::now();
    let space = if requests_bernstein_two_level(plan) {
        if !open_cpu || bernstein_two_level_rejection(plan, Some(false)).is_some() {
            return None;
        }
        Some(open_p2::validated_space(plan)?)
    } else {
        None
    };
    let magnetic_node_indices = match &space {
        Some(p2) => open_p2::active_in_space(plan, p2)?,
        None => frequency_response_magnetic_node_indices(plan)?,
    };
    let node_index_map =
        compact_node_index_map(plan.equilibrium_magnetization.len(), &magnetic_node_indices)?;
    let bernstein_transfer = match space {
        Some(p2) => Some(BernsteinTwoLevelMap {
            edges: open_p2::compact_bernstein_edges(&p2, &magnetic_node_indices, &node_index_map)?,
            map_sha256: p2.map_sha256,
        }),
        None => None,
    };
    let equilibrium_magnetization = magnetic_node_indices
        .iter()
        .map(|node_index| plan.equilibrium_magnetization[*node_index])
        .collect::<Vec<_>>();
    let mut observable_ms_field = if plan.dg0_material.is_some() {
        None
    } else {
        build_frequency_response_observable_ms_field(plan, &magnetic_node_indices)?
    };
    let mut magnetic_moments_am2 = None;
    let (alpha_uniform, alpha_per_node) = build_damping_payload(plan, &magnetic_node_indices)?;
    if trace_enabled {
        eprintln!(
            "[fullmag-runner] frequency-response payload: compacted magnetic nodes in {:.3}s compact_nodes={} full_nodes={}",
            compact_start.elapsed().as_secs_f64(),
            equilibrium_magnetization.len(),
            plan.equilibrium_magnetization.len()
        );
    }
    let periodic_start = Instant::now();
    let static_periodic_node_pairs = build_static_periodic_node_pairs(plan, &node_index_map)?;
    let floquet_periodic_pairs = build_floquet_periodic_pairs(plan, &node_index_map)?;
    let periodic_airbox_magnetostatic_periodic_node_pairs =
        build_periodic_airbox_magnetostatic_periodic_node_pairs(plan)?;
    if trace_enabled {
        eprintln!(
            "[fullmag-runner] frequency-response payload: periodic metadata built in {:.3}s static_pairs={} floquet_pairs={} airbox_phi_pairs={}",
            periodic_start.elapsed().as_secs_f64(),
            static_periodic_node_pairs.len(),
            floquet_periodic_pairs.len(),
            periodic_airbox_magnetostatic_periodic_node_pairs.len()
        );
    }
    let periodic_classes = build_periodic_equivalence_classes(
        equilibrium_magnetization.len(),
        &static_periodic_node_pairs,
        &floquet_periodic_pairs,
    );
    let exchange_start = Instant::now();
    // Open CPU and ABI v15 use the same physical operator, but the open
    // assemblers return K_ij and twice the inverse lumped magnetic mass.
    // The C adapter converts these rows when constructing the v15 pencil.
    let (exchange_edges, p1_cpu_rows, nodal_volumes, exchange_inv_mu0_ms_volume) = if open_cpu {
        let (edges, rows, volumes) = if let Some(data) = &plan.dg0_material {
            let (ms, a) = data.cell_fields(&plan.mesh, plan.material.damping).ok()?;
            let dg = open_p2::native::assemble_dg0(
                plan, &magnetic_node_indices, &data.topology_fingerprint_v3, &a, &ms,
            ).ok()?;
            // The observable kernel integrates V_i Ms_i: only that reduction
            // may use W_i / V_i. Both Poisson loads use the original Ms_K.
            let effective = dg.moments_am2.iter().zip(&dg.volumes_m3)
                .map(|(&w, &v)| w / v).collect::<Vec<_>>();
            if effective.iter().any(|&v| !v.is_finite() || v <= 0.) {
                return None;
            }
            observable_ms_field = Some(effective);
            magnetic_moments_am2 = Some(dg.moments_am2);
            (dg.edges, dg.rows, dg.volumes_m3)
        } else {
            match plan.fe_order {
                1 => open_p1::assemble(plan, &node_index_map, &magnetic_node_indices)?,
                2 => open_p2::assemble(plan, &magnetic_node_indices)?,
                _ => return None,
            }
        };
        // Preserve the actual quadrature weights for RF normalization and observables.
        let volumes = (!plan.mesh.cells.is_empty()).then_some(volumes);
        let inv = plan.enable_exchange.then(|| {
            rows.exchange_row_scale.iter().map(|s| s * 0.5).collect::<Vec<_>>()
        });
        (edges, Some(rows), volumes, inv)
    } else {
        if plan.fe_order == 2 { return None; }
        let volumes =
            build_magnetic_nodal_volumes(plan, &node_index_map, equilibrium_magnetization.len())?;
        let (edges, inv) = if plan.enable_exchange {
            let edges = build_exchange_edges(plan, &node_index_map)?;
            let inv = build_exchange_inv_mu0_ms_volume(
                volumes.as_deref()?, &periodic_classes, observable_ms_field.as_deref(),
                plan.material.saturation_magnetisation,
            )?;
            (edges, Some(inv))
        } else {
            (Vec::new(), None)
        };
        (edges, None, volumes, inv)
    };
    if trace_enabled {
        eprintln!(
            "[fullmag-runner] frequency-response payload: exchange edges built in {:.3}s count={}",
            exchange_start.elapsed().as_secs_f64(),
            exchange_edges.len()
        );
    }
    let floquet_k_vector_rad_per_m = if frequency_response_effective_spin_wave_bc_kind(plan)
        == fullmag_ir::SpinWaveBoundaryKindIR::Floquet
    {
        match plan.k_sampling.as_ref()? {
            fullmag_ir::KSamplingIR::Single { k_vector } => Some(*k_vector),
            fullmag_ir::KSamplingIR::Path { .. } => return None,
        }
    } else {
        None
    };
    let dmi_payload = build_dmi_payload(
        plan,
        &node_index_map,
        &magnetic_node_indices,
        &periodic_classes,
    )?;
    let static_h_eff_parallel_base_a_per_m = if open_cpu {
        // The signed FE rows use internal_longitudinal_field after demag setup.
        None
    } else {
        compute_static_exchange_and_dmi_h_eff_parallel(
            &equilibrium_magnetization,
            &exchange_edges,
            exchange_inv_mu0_ms_volume.as_deref(),
            &dmi_payload.elements,
            dmi_payload.lumped_mass.as_deref(),
            dmi_payload.ms_field.as_deref(),
            dmi_payload.uniform_ms,
            &periodic_classes,
        )?
    };
    if trace_enabled {
        eprintln!(
            "[fullmag-runner] frequency-response payload: dmi payload built in {:.3}s elements={}",
            build_start.elapsed().as_secs_f64(),
            dmi_payload.elements.len()
        );
    }
    let floquet_node_phases = if frequency_response_effective_spin_wave_bc_kind(plan)
        == fullmag_ir::SpinWaveBoundaryKindIR::Floquet
    {
        Some(build_floquet_node_phases(
            equilibrium_magnetization.len(),
            &floquet_periodic_pairs,
        )?)
    } else {
        None
    };
    let gamma0 = plan.gyromagnetic_ratio;
    let rf_region_node_mask: Option<Vec<bool>> = match plan.excitation.spatial_profile.as_ref() {
        Some(fullmag_ir::SpatialRfProfileIR::GaussianSpot {
            region_id: Some(target_region),
            ..
        }) => {
            let trimmed = target_region.trim();
            if trimmed.is_empty() {
                None
            } else {
                let mut mask = vec![false; plan.mesh.nodes.len()];
                let mut matched_part = false;
                for seg in &plan.object_segments {
                    if seg.object_id == trimmed || seg.geometry_id.as_deref() == Some(trimmed) {
                        matched_part = true;
                        let start = seg.element_start as usize;
                        let end = start.saturating_add(seg.element_count as usize);
                        for cell_idx in start..end {
                            if let Some(conn) = plan.mesh.cells.item_nodes(cell_idx) {
                                for &nid in conn {
                                    if let Some(slot) = mask.get_mut(nid as usize) {
                                        *slot = true;
                                    }
                                }
                            }
                        }
                        let n_start = seg.node_start as usize;
                        let n_end = n_start.saturating_add(seg.node_count as usize);
                        for nid in n_start..n_end {
                            if let Some(slot) = mask.get_mut(nid) {
                                *slot = true;
                            }
                        }
                    }
                }
                for part in &plan.mesh_parts {
                    if part.id == trimmed
                        || part.label == trimmed
                        || part.object_id.as_deref() == Some(trimmed)
                        || part.geometry_id.as_deref() == Some(trimmed)
                    {
                        matched_part = true;
                        for &nid in &part.node_indices {
                            if let Some(slot) = mask.get_mut(nid as usize) {
                                *slot = true;
                            }
                        }
                        match &part.element_selector {
                            fullmag_ir::FemMeshPartSelector::ElementRange { start, count } => {
                                let s = *start as usize;
                                let e = s.saturating_add(*count as usize);
                                for cell_idx in s..e {
                                    if let Some(conn) = plan.mesh.cells.item_nodes(cell_idx) {
                                        for &nid in conn {
                                            if let Some(slot) = mask.get_mut(nid as usize) {
                                                *slot = true;
                                            }
                                        }
                                    }
                                }
                            }
                            fullmag_ir::FemMeshPartSelector::ElementMarkerSet { markers } => {
                                for (cell_idx, &marker) in plan.mesh.element_markers.iter().enumerate() {
                                    if markers.contains(&marker) {
                                        if let Some(conn) = plan.mesh.cells.item_nodes(cell_idx) {
                                            for &nid in conn {
                                                if let Some(slot) = mask.get_mut(nid as usize) {
                                                    *slot = true;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            fullmag_ir::FemMeshPartSelector::NodeRange { start, count } => {
                                let s = *start as usize;
                                let e = s.saturating_add(*count as usize);
                                for nid in s..e {
                                    if let Some(slot) = mask.get_mut(nid) {
                                        *slot = true;
                                    }
                                }
                            }
                            fullmag_ir::FemMeshPartSelector::BoundaryFaceRange { .. } => {}
                        }
                    }
                }
                if !matched_part {
                    return None;
                }
                Some(mask)
            }
        }
        _ => None,
    };
    let excitation_kind = match plan.excitation.spatial_profile.as_ref() {
        Some(fullmag_ir::SpatialRfProfileIR::GaussianSpot { .. }) => "spatial_rf_profile",
        _ => "uniform_field",
    };
    // Every lane normalizes the susceptibility by the full applied field.
    // A vertex-only macrospin test has no volume measure. Retain the
    // uncalibrated ABI for that case and for no other FEM mesh.
    let mut field_norm_sq_a2_m = nodal_volumes.is_some().then_some(0.0_f64);
    let mut drive_tangent_real = Vec::with_capacity(equilibrium_magnetization.len() * 2);
    let mut drive_tangent_imag = Vec::with_capacity(equilibrium_magnetization.len() * 2);
    let mut h_drive_tangent_real = Vec::with_capacity(equilibrium_magnetization.len() * 2);
    let mut h_drive_tangent_imag = Vec::with_capacity(equilibrium_magnetization.len() * 2);
    for (node_index, m) in equilibrium_magnetization.iter().enumerate() {
        let (e1, e2) = tangent_basis(*m)?;
        let full_node_index = magnetic_node_indices[node_index];
        let in_rf_region = rf_region_node_mask
            .as_ref()
            .map_or(true, |mask| mask.get(full_node_index).copied().unwrap_or(false));
        let (spatial_env, spatial_phase) = if !in_rf_region {
            (0.0, 0.0)
        } else {
            match plan.excitation.spatial_profile.as_ref() {
                Some(profile) => {
                    let pos = plan.mesh.nodes.get(full_node_index).copied().unwrap_or([0.0; 3]);
                    profile.evaluate_envelope_and_phase(pos)
                }
                None => (1.0, 0.0),
            }
        };
        if let Some(integral) = field_norm_sq_a2_m.as_mut() {
            // The normalization includes longitudinal as well as transverse RF.
            let w = nodal_volumes.as_ref()?[node_index];
            *integral += w * (drive_norm * spatial_env).powi(2);
        }
        let h1 = dot3(excitation, e1) * spatial_env;
        let h2 = dot3(excitation, e2) * spatial_env;
        // Audit C2: Canonical local-LLG gyromagnetic RHS b = -gamma0 * T^T (m0 x h_omega).
        // In right-handed tangent basis (e1, e2) with m0 x e1 = e2 and m0 x e2 = -e1:
        //   b_e1 = +gamma0 * h2,  b_e2 = -gamma0 * h1   [units: s^-1]
        // matching operator_terms.cpp (apply_tangent_rhs_operator) and driven_response_cudss.cpp.
        let rhs_e1 = gamma0 * h2;
        let rhs_e2 = -gamma0 * h1;
        let node_phase = plan.excitation.phase_rad
            + spatial_phase
            + floquet_node_phases
                .as_ref()
                .map(|phases| phases[node_index])
                .unwrap_or(0.0);
        let node_phase_cos = node_phase.cos();
        let node_phase_sin = node_phase.sin();
        drive_tangent_real.push(rhs_e1 * node_phase_cos);
        drive_tangent_real.push(rhs_e2 * node_phase_cos);
        drive_tangent_imag.push(rhs_e1 * node_phase_sin);
        drive_tangent_imag.push(rhs_e2 * node_phase_sin);
        h_drive_tangent_real.push(h1 * node_phase_cos);
        h_drive_tangent_real.push(h2 * node_phase_cos);
        h_drive_tangent_imag.push(h1 * node_phase_sin);
        h_drive_tangent_imag.push(h2 * node_phase_sin);
    }
    if trace_enabled {
        eprintln!(
            "[fullmag-runner] frequency-response payload: tangent drive built in {:.3}s dofs={}",
            build_start.elapsed().as_secs_f64(),
            drive_tangent_real.len()
        );
    }
    let periodic_airbox_delta_m_tangent_dof_count = drive_tangent_real.len() as u64;
    if p1_cpu_rows.is_none() {
        // A zero drive has no susceptibility. Keep the uncalibrated ABI, which
        // reports zero, instead of rejecting the plan on these lanes.
        field_norm_sq_a2_m = field_norm_sq_a2_m.filter(|d| *d != 0.0);
    }
    if field_norm_sq_a2_m.is_some_and(|d| !d.is_finite() || d <= 0.) {
        return None;
    }
    Some(NativeProductionCpuPayload {
        bernstein_transfer,
        magnetic_moments_am2,
        p1_cpu_rows,
        field_norm_sq_a2_m,
        equilibrium_magnetization,
        magnetic_node_indices,
        h_ext_a_per_m,
        uniaxial_anisotropy_axis,
        uniaxial_anisotropy_field_a_per_m,
        alpha_uniform,
        alpha_per_node,
        drive_tangent_real,
        drive_tangent_imag,
        h_drive_tangent_real,
        h_drive_tangent_imag,
        exchange_edges,
        exchange_inv_mu0_ms_volume,
        static_h_eff_parallel_base_a_per_m,
        observable_node_volumes_m3: nodal_volumes,
        excitation_kind,
        dmi_elements: dmi_payload.elements,
        dmi_lumped_mass: dmi_payload.lumped_mass,
        dmi_ms_field: dmi_payload.ms_field,
        dmi_uniform_ms: dmi_payload.uniform_ms,
        observable_ms_field,
        observable_uniform_ms: plan.material.saturation_magnetisation,
        drive_norm,
        static_periodic_node_pairs,
        floquet_k_vector_rad_per_m,
        floquet_periodic_pairs,
        periodic_airbox_magnetostatic_periodic_node_pairs,
        requires_periodic_airbox_dynamic_demag: plan.magnetostatic_bc
            == fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0,
        requires_floquet_airbox_dynamic_demag: plan.magnetostatic_bc
            == fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox,
        requires_native_backend_demag_tangent_provider: plan.enable_demag
            && plan.demag_realization.is_some()
            && !matches!(
                plan.magnetostatic_bc,
                fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox
            ),
        periodic_airbox_delta_m_tangent_dof_count,
        periodic_airbox_delta_phi_dof_count: if matches!(
            plan.magnetostatic_bc,
            fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0
                | fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox
        ) {
            plan.mesh.nodes.len() as u64
        } else {
            0
        },
        magnetic_periodic_constraint_set_count: plan
            .periodic_constraint_sets
            .iter()
            .filter(|constraint| {
                constraint.unknown_family
                    == fullmag_ir::PeriodicUnknownFamilyIR::MagnetizationDynamic
            })
            .count() as u64,
        magnetostatic_periodic_constraint_set_count: plan
            .periodic_constraint_sets
            .iter()
            .filter(|constraint| {
                constraint.unknown_family
                    == fullmag_ir::PeriodicUnknownFamilyIR::MagnetostaticPotentialDynamic
            })
            .count() as u64,
    })
}

#[cfg(feature = "fem-native")]
fn build_frequency_response_observable_ms_field(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    magnetic_node_indices: &[usize],
) -> Option<Option<Vec<f64>>> {
    if !plan.material.saturation_magnetisation.is_finite()
        || plan.material.saturation_magnetisation <= 0.0
    {
        return None;
    }
    let Some(values) = plan.material.ms_field.as_ref() else {
        return Some(None);
    };
    if values.len() != plan.equilibrium_magnetization.len()
        || values.iter().any(|value| !value.is_finite() || *value < 0.0)
    {
        return None;
    }
    let sliced: Vec<f64> = magnetic_node_indices
        .iter()
        .map(|node_index| values[*node_index])
        .collect();
    if sliced.iter().any(|value| !value.is_finite() || *value <= 0.0) {
        return None;
    }
    Some(Some(sliced))
}

#[cfg(feature = "fem-native")]
fn periodic_pair_map_sha256(
    tag: &str,
    pairs: &[(u64, u64)],
    source_node_count: u64,
    destination_node_count: u64,
) -> String {
    let mut sorted_pairs = pairs.to_vec();
    sorted_pairs.sort_unstable();
    let mut payload = String::from("periodic_mesh_certificate_pair_map.v1\n");
    payload.push_str("schema=periodic_mesh_certificate.v5\n");
    payload.push_str("tag=");
    payload.push_str(tag);
    payload.push('\n');
    payload.push_str(&format!("source_node_count={source_node_count}"));
    payload.push_str(&format!(
        "\ndestination_node_count={destination_node_count}"
    ));
    payload.push_str(&format!("\npair_count={}", sorted_pairs.len()));
    payload.push_str("\npairs=");
    for (source, destination) in sorted_pairs {
        payload.push('\n');
        payload.push_str(&format!("{source}->{destination}"));
    }
    payload.push('\n');

    let digest = Sha256::digest(payload.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    format!("sha256:{hex}")
}

#[cfg(feature = "fem-native")]
fn periodic_tangent_frame_transfer_blocks_sha256(
    pairs: &[(u64, u64)],
    equilibrium_magnetization: &[[f64; 3]],
) -> Option<(usize, String)> {
    if pairs.is_empty() {
        return None;
    }
    let mut blocks = Vec::<(u64, u64, [f64; 4])>::with_capacity(pairs.len());
    for (source, destination) in pairs {
        let source_m = *equilibrium_magnetization.get(*source as usize)?;
        let destination_m = *equilibrium_magnetization.get(*destination as usize)?;
        let (source_e1, source_e2) = tangent_basis(source_m)?;
        let (destination_e1, destination_e2) = tangent_basis(destination_m)?;
        blocks.push((
            *source,
            *destination,
            [
                dot3(destination_e1, source_e1),
                dot3(destination_e1, source_e2),
                dot3(destination_e2, source_e1),
                dot3(destination_e2, source_e2),
            ],
        ));
    }
    blocks.sort_by_key(|(source, destination, _)| (*source, *destination));
    let mut payload = String::from("periodic_mesh_certificate_tangent_frame_transfer_blocks.v1\n");
    payload.push_str("schema=periodic_mesh_certificate.v5\n");
    payload.push_str(&format!("block_count={}", blocks.len()));
    for (source, destination, block) in &blocks {
        payload.push_str(&format!("\n{source}->{destination}:"));
        for value in block {
            payload.push_str(&format!("{value:.17e},"));
        }
    }
    payload.push('\n');

    let digest = Sha256::digest(payload.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    Some((blocks.len(), format!("sha256:{hex}")))
}

#[cfg(feature = "fem-native")]
fn frequency_response_input_preflight_diagnostics(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> Option<serde_json::Value> {
    let p2 = if plan.fe_order == 2 {
        Some(open_p2::validated_space(plan)?)
    } else {
        None
    };
    let full_node_count = p2.as_ref().map_or(plan.mesh.nodes.len(), |s| s.active.len());
    let equilibrium_vector_count = plan.equilibrium_magnetization.len();
    let equilibrium_count_matches_mesh = full_node_count == equilibrium_vector_count;
    let equilibrium_vectors_are_finite = plan
        .equilibrium_magnetization
        .iter()
        .flatten()
        .all(|value| value.is_finite());
    let magnetic_node_indices = frequency_response_magnetic_node_indices(plan)?;
    let node_index_map = compact_node_index_map(equilibrium_vector_count, &magnetic_node_indices)?;
    let magnetic_node_count = magnetic_node_indices.len();
    let airbox_or_zero_m_node_count = equilibrium_vector_count.saturating_sub(magnetic_node_count);
    let actual_magnetic_node_set = magnetic_node_indices
        .iter()
        .copied()
        .collect::<BTreeSet<_>>();
    let expected_magnetic_node_set = if let Some(space) = &p2 {
        Some(space.active.iter().enumerate()
            .filter_map(|(i, &enabled)| enabled.then_some(i)).collect::<BTreeSet<_>>())
    } else {
        expected_frequency_response_magnetic_node_indices(plan)
    };
    let expected_magnetic_node_count = expected_magnetic_node_set.as_ref().map(BTreeSet::len);
    let expected_magnetic_nodes_missing_from_dynamic_slice_count =
        expected_magnetic_node_set.as_ref().map(|expected| {
            expected
                .iter()
                .filter(|node_index| !actual_magnetic_node_set.contains(node_index))
                .count()
        });
    let unexpected_dynamic_magnetic_node_count =
        expected_magnetic_node_set.as_ref().map(|expected| {
            actual_magnetic_node_set
                .iter()
                .filter(|node_index| !expected.contains(node_index))
                .count()
        });
    let mut max_m_norm_error = None::<f64>;
    let mut magnetic_slice_l2_norm_squared = 0.0;
    let mut full_equilibrium_l2_norm_squared = 0.0;
    let magnetic_equilibrium_magnetization = magnetic_node_indices
        .iter()
        .map(|node_index| plan.equilibrium_magnetization[*node_index])
        .collect::<Vec<_>>();
    for m in &plan.equilibrium_magnetization {
        full_equilibrium_l2_norm_squared += dot3(*m, *m);
    }
    for node_index in &magnetic_node_indices {
        let m = plan.equilibrium_magnetization[*node_index];
        let norm = dot3(m, m).sqrt();
        magnetic_slice_l2_norm_squared += dot3(m, m);
        if norm.is_finite() {
            let error = (norm - 1.0).abs();
            max_m_norm_error = Some(max_m_norm_error.map_or(error, |current| current.max(error)));
        }
    }
    let active_m_norms_are_unit_length = max_m_norm_error.is_some_and(|error| error <= 1.0e-8);

    let periodic_kind = matches!(
        frequency_response_effective_spin_wave_bc_kind(plan),
        fullmag_ir::SpinWaveBoundaryKindIR::Periodic | fullmag_ir::SpinWaveBoundaryKindIR::Floquet
    );
    let selected_periodic_pair_ids = selected_frequency_response_periodic_pair_ids(plan);
    let selected_periodic_pair_set = selected_periodic_pair_ids
        .iter()
        .copied()
        .collect::<BTreeSet<_>>();
    let boundary_pair_metadata = plan
        .mesh
        .periodic_boundary_pairs
        .iter()
        .filter_map(|pair| {
            Some((
                pair.pair_id.as_str(),
                (pair.translation?, pair.tolerance.unwrap_or(1.0e-9).max(0.0)),
            ))
        })
        .collect::<BTreeMap<_, _>>();

    let mut issues = Vec::<String>::new();
    let mut warnings = Vec::<String>::new();
    if !equilibrium_count_matches_mesh {
        issues.push("equilibrium_vector_count_does_not_match_mesh_node_count".to_string());
    }
    if !equilibrium_vectors_are_finite {
        issues.push("equilibrium_magnetization_contains_non_finite_values".to_string());
    }
    if !active_m_norms_are_unit_length {
        issues.push("active_magnetization_norms_are_not_unit_length".to_string());
    }
    if expected_magnetic_nodes_missing_from_dynamic_slice_count.is_some_and(|count| count > 0) {
        issues.push("expected_magnetic_nodes_missing_from_dynamic_slice".to_string());
    }

    let mut periodic_selected_node_pair_count = 0usize;
    let mut periodic_retained_magnetic_pair_count = 0usize;
    let mut periodic_dropped_pair_count_after_magnetic_compaction = 0usize;
    let mut periodic_dropped_expected_magnetic_pair_count_after_magnetic_compaction = 0usize;
    let mut periodic_dropped_nonmagnetic_pair_count_after_magnetic_compaction = 0usize;
    let mut max_periodic_translation_residual_m = None::<f64>;
    let mut periodic_translation_residuals_within_tolerance = true;
    let mut periodic_certificate_magnetic_pairs = Vec::<(u64, u64)>::new();
    if periodic_kind {
        if selected_periodic_pair_set.is_empty() {
            issues.push("periodic_boundary_condition_selected_no_pair_ids".to_string());
        }
        for pair in &plan.mesh.periodic_node_pairs {
            if !selected_periodic_pair_set.contains(pair.pair_id.as_str()) {
                continue;
            }
            periodic_selected_node_pair_count += 1;
            let node_a = pair.node_a as usize;
            let node_b = pair.node_b as usize;
            if node_a >= full_node_count || node_b >= full_node_count || node_a == node_b {
                periodic_translation_residuals_within_tolerance = false;
                issues.push("periodic_node_pair_has_invalid_indices".to_string());
                continue;
            }
            if let Some((translation, tolerance)) =
                boundary_pair_metadata.get(pair.pair_id.as_str()).copied()
            {
                let src = plan.mesh.nodes[node_a];
                let dst = plan.mesh.nodes[node_b];
                let residual = [
                    dst[0] - src[0] - translation[0],
                    dst[1] - src[1] - translation[1],
                    dst[2] - src[2] - translation[2],
                ];
                let residual_norm = (residual[0] * residual[0]
                    + residual[1] * residual[1]
                    + residual[2] * residual[2])
                    .sqrt();
                if residual_norm.is_finite() {
                    max_periodic_translation_residual_m = Some(
                        max_periodic_translation_residual_m
                            .map_or(residual_norm, |current| current.max(residual_norm)),
                    );
                }
                if !residual_norm.is_finite() || residual_norm > tolerance {
                    periodic_translation_residuals_within_tolerance = false;
                }
            } else {
                periodic_translation_residuals_within_tolerance = false;
            }
            let compact_a = node_index_map.get(node_a).copied().flatten();
            let compact_b = node_index_map.get(node_b).copied().flatten();
            if compact_a.is_some() && compact_b.is_some() {
                periodic_retained_magnetic_pair_count += 1;
                periodic_certificate_magnetic_pairs.push((
                    compact_a.expect("checked compact source") as u64,
                    compact_b.expect("checked compact destination") as u64,
                ));
            } else {
                periodic_dropped_pair_count_after_magnetic_compaction += 1;
                if let Some(expected_magnetic_node_set) = expected_magnetic_node_set.as_ref() {
                    if expected_magnetic_node_set.contains(&node_a)
                        || expected_magnetic_node_set.contains(&node_b)
                    {
                        periodic_dropped_expected_magnetic_pair_count_after_magnetic_compaction +=
                            1;
                    } else {
                        periodic_dropped_nonmagnetic_pair_count_after_magnetic_compaction += 1;
                    }
                }
            }
        }
        if periodic_selected_node_pair_count == 0 {
            issues.push("periodic_boundary_condition_matched_no_node_pairs".to_string());
        }
        if periodic_retained_magnetic_pair_count == 0 {
            issues.push("periodic_boundary_condition_retained_no_magnetic_node_pairs".to_string());
        }
        if !periodic_translation_residuals_within_tolerance {
            issues.push("periodic_node_pair_translation_residual_exceeds_tolerance".to_string());
        }
        if periodic_dropped_expected_magnetic_pair_count_after_magnetic_compaction > 0 {
            issues
                .push("periodic_expected_magnetic_node_pairs_dropped_after_compaction".to_string());
        } else if periodic_dropped_pair_count_after_magnetic_compaction > 0
            && expected_magnetic_node_set.is_none()
        {
            warnings.push(
                "periodic_node_pairs_dropped_after_magnetic_compaction; expected for airbox-only pairs, suspicious for magnetic nodes".to_string(),
            );
        }
    }

    let periodic_airbox_required = matches!(
        plan.magnetostatic_bc,
        fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0
            | fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox
    );
    let periodic_airbox_delta_phi_pairs = if periodic_airbox_required {
        let constraint_set = plan.periodic_constraint_sets.iter().find(|constraint| {
            constraint.unknown_family
                == fullmag_ir::PeriodicUnknownFamilyIR::MagnetostaticPotentialDynamic
                && constraint.domain_scope
                    == fullmag_ir::PeriodicDomainScopeIR::MagnetostaticDomainWithAir
        });
        match constraint_set {
            Some(constraint_set) => plan
                .mesh
                .periodic_node_pairs
                .iter()
                .filter(|pair| {
                    constraint_set.pair_ids.is_empty()
                        || constraint_set.pair_ids.contains(&pair.pair_id)
                })
                .map(|pair| (u64::from(pair.node_a), u64::from(pair.node_b)))
                .collect::<Vec<_>>(),
            None => {
                issues.push("periodic_airbox_delta_phi_constraint_set_missing".to_string());
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };
    let periodic_airbox_delta_phi_node_pair_count = periodic_airbox_delta_phi_pairs.len();
    if periodic_airbox_required && periodic_airbox_delta_phi_node_pair_count == 0 {
        issues.push("periodic_airbox_delta_phi_node_pairs_missing".to_string());
    }
    let magnetic_periodic_constraint_set_count = plan
        .periodic_constraint_sets
        .iter()
        .filter(|constraint| {
            constraint.unknown_family == fullmag_ir::PeriodicUnknownFamilyIR::MagnetizationDynamic
        })
        .count();
    let magnetostatic_periodic_constraint_set_count = plan
        .periodic_constraint_sets
        .iter()
        .filter(|constraint| {
            constraint.unknown_family
                == fullmag_ir::PeriodicUnknownFamilyIR::MagnetostaticPotentialDynamic
        })
        .count();
    let periodic_airbox_delta_m_tangent_dof_count = magnetic_node_count * 2;
    let periodic_airbox_delta_phi_dof_count = if periodic_airbox_required {
        full_node_count
    } else {
        0
    };
    let status = if !issues.is_empty() {
        "failed"
    } else if !warnings.is_empty() {
        "warning"
    } else {
        "ok"
    };
    let periodic_mesh_certificate = if periodic_kind || periodic_airbox_required {
        let magnetic_pair_map_sha256 =
            (!periodic_certificate_magnetic_pairs.is_empty()).then(|| {
                periodic_pair_map_sha256(
                    "magnetic",
                    &periodic_certificate_magnetic_pairs,
                    magnetic_node_count as u64,
                    magnetic_node_count as u64,
                )
            });
        let airbox_pair_map_sha256 = (!periodic_airbox_delta_phi_pairs.is_empty()).then(|| {
            periodic_pair_map_sha256(
                "airbox",
                &periodic_airbox_delta_phi_pairs,
                full_node_count as u64,
                full_node_count as u64,
            )
        });
        let tangent_frame_transfer_blocks = periodic_tangent_frame_transfer_blocks_sha256(
            &periodic_certificate_magnetic_pairs,
            &magnetic_equilibrium_magnetization,
        );
        Some(serde_json::json!({
            "schema_version": "periodic_mesh_certificate.v5",
            "artifact_role": "frequency_response_input_preflight_candidate",
            "magnetic_pair_count": periodic_certificate_magnetic_pairs.len(),
            "airbox_pair_count": periodic_airbox_delta_phi_pairs.len(),
            "magnetic_pair_map_sha256": magnetic_pair_map_sha256,
            "airbox_pair_map_sha256": airbox_pair_map_sha256,
            "pair_map_hash_canonicalization": "periodic_mesh_certificate_pair_map.v1",
            "tangent_frame_transfer_required": periodic_kind,
            "tangent_frame_transfer_artifact_status": "pending_native_certificate_consumption",
            "tangent_frame_transfer_block_count": tangent_frame_transfer_blocks
                .as_ref()
                .map(|(count, _)| *count),
            "tangent_frame_transfer_blocks_row_major_2x2_sha256":
                tangent_frame_transfer_blocks.map(|(_, hash)| hash),
        }))
    } else {
        None
    };

    let mut report = serde_json::json!({
        "schema_version": "frequency_response_input_preflight.v1",
        "magnetization_order": plan.fe_order,
        "magnetization_basis": if p2.is_some() && !plan.is_lagrange_consistent() { "bernstein" } else { "lagrange" },
        "geometry_node_count": plan.mesh.nodes.len(),
        "coefficient_map_sha256": p2.as_ref().map(|s| s.map_sha256.as_str()),
        "status": status,
        "domain_mesh_mode": format!("{:?}", plan.domain_mesh_mode),
        "magnetostatic_bc": format!("{:?}", plan.magnetostatic_bc),
        "spin_wave_bc_kind": format!("{:?}", frequency_response_effective_spin_wave_bc_kind(plan)),
        "full_node_count": full_node_count,
        "equilibrium_vector_count": equilibrium_vector_count,
        "magnetic_node_count": magnetic_node_count,
        "expected_magnetic_node_count": expected_magnetic_node_count,
        "expected_magnetic_nodes_missing_from_dynamic_slice_count": expected_magnetic_nodes_missing_from_dynamic_slice_count,
        "unexpected_dynamic_magnetic_node_count": unexpected_dynamic_magnetic_node_count,
        "airbox_or_zero_m_node_count": airbox_or_zero_m_node_count,
        "full_equilibrium_l2_norm": full_equilibrium_l2_norm_squared.sqrt(),
        "magnetic_slice_l2_norm": magnetic_slice_l2_norm_squared.sqrt(),
        "active_magnetization_norm_max_abs_error": max_m_norm_error,
        "periodic_selected_boundary_pair_ids": selected_periodic_pair_ids,
        "periodic_selected_node_pair_count": periodic_selected_node_pair_count,
        "periodic_retained_magnetic_pair_count": periodic_retained_magnetic_pair_count,
        "periodic_dropped_pair_count_after_magnetic_compaction": periodic_dropped_pair_count_after_magnetic_compaction,
        "periodic_dropped_expected_magnetic_pair_count_after_magnetic_compaction": periodic_dropped_expected_magnetic_pair_count_after_magnetic_compaction,
        "periodic_dropped_nonmagnetic_pair_count_after_magnetic_compaction": periodic_dropped_nonmagnetic_pair_count_after_magnetic_compaction,
        "periodic_max_translation_residual_m": max_periodic_translation_residual_m,
        "periodic_airbox_delta_phi_node_pair_count": periodic_airbox_delta_phi_node_pair_count,
        "periodic_airbox_delta_m_tangent_dof_count": periodic_airbox_delta_m_tangent_dof_count,
        "periodic_airbox_delta_phi_dof_count": periodic_airbox_delta_phi_dof_count,
        "magnetic_periodic_constraint_set_count": magnetic_periodic_constraint_set_count,
        "magnetostatic_periodic_constraint_set_count": magnetostatic_periodic_constraint_set_count,
        "periodic_mesh_certificate": periodic_mesh_certificate,
        "checks": {
            "equilibrium_count_matches_mesh": equilibrium_count_matches_mesh,
            "equilibrium_vectors_are_finite": equilibrium_vectors_are_finite,
            "active_magnetization_norms_are_unit_length": active_m_norms_are_unit_length,
            "magnetic_slice_not_empty": magnetic_node_count > 0,
            "expected_magnetic_nodes_preserved_in_dynamic_slice": expected_magnetic_nodes_missing_from_dynamic_slice_count.is_none_or(|count| count == 0),
            "periodic_translation_residuals_within_tolerance": periodic_translation_residuals_within_tolerance,
            "periodic_magnetic_pairs_retained": !periodic_kind || periodic_retained_magnetic_pair_count > 0,
            "periodic_airbox_delta_phi_pairs_present": !periodic_airbox_required || periodic_airbox_delta_phi_node_pair_count > 0,
            "periodic_airbox_delta_phi_dofs_cover_full_mesh": !periodic_airbox_required || periodic_airbox_delta_phi_dof_count == full_node_count,
        },
        "issues": issues,
        "warnings": warnings,
    });
    if plan.is_lagrange_consistent() {
        report["p2_formulation"] = serde_json::json!("lagrange_consistent");
    }
    Some(report)
}

#[cfg(feature = "fem-native")]
fn selected_frequency_response_periodic_pair_ids(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> Vec<&str> {
    let requested_pair_ids = plan.spin_wave_bc.boundary_pair_ids();
    if requested_pair_ids.is_empty() {
        plan.mesh
            .periodic_boundary_pairs
            .iter()
            .map(|pair| pair.pair_id.as_str())
            .collect()
    } else {
        requested_pair_ids
    }
}

#[cfg(feature = "fem-native")]
fn expected_frequency_response_magnetic_node_indices(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> Option<BTreeSet<usize>> {
    let mut nodes = BTreeSet::new();
    for part in &plan.mesh_parts {
        if part.role != fullmag_ir::FemMeshPartRole::MagneticObject {
            continue;
        }
        collect_mesh_part_node_indices(part, plan.mesh.nodes.len(), &mut nodes)?;
    }
    if !nodes.is_empty() {
        return Some(nodes);
    }

    for segment in &plan.object_segments {
        if segment.object_id == "__air__" {
            continue;
        }
        let start = segment.node_start as usize;
        let end = start.checked_add(segment.node_count as usize)?;
        if end > plan.mesh.nodes.len() {
            return None;
        }
        nodes.extend(start..end);
    }
    (!nodes.is_empty()).then_some(nodes)
}

#[cfg(feature = "fem-native")]
fn collect_mesh_part_node_indices(
    part: &fullmag_ir::FemMeshPartIR,
    full_node_count: usize,
    nodes: &mut BTreeSet<usize>,
) -> Option<()> {
    if !part.node_indices.is_empty() {
        for node_index in &part.node_indices {
            let node_index = *node_index as usize;
            if node_index >= full_node_count {
                return None;
            }
            nodes.insert(node_index);
        }
        return Some(());
    }
    if let fullmag_ir::FemMeshPartSelector::NodeRange { start, count } = part.node_selector {
        let start = start as usize;
        let end = start.checked_add(count as usize)?;
        if end > full_node_count {
            return None;
        }
        nodes.extend(start..end);
    }
    Some(())
}

fn production_cpu_frequency_response_rejection_reason(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> Option<&'static str> {
    if lagrange::requested(plan) {
        return lagrange::rejection(plan);
    }
    if plan.dg0_material.is_some() && plan.mesh.quadratic_geometry.is_none() {
        return Some("DG0 RF requires a mapped CPU mesh");
    }
    if plan.fe_order == 2 || plan.mesh.quadratic_geometry.is_some() {
        if let Some(reason) = open_p2::rejection(plan) {
            return Some(reason);
        }
    } else if plan.fe_order != 1 {
        return Some("CPU frequency response supports P1 or quadratic Bernstein P2 magnetization");
    }
    let has_nonzero_k = plan
        .k_sampling
        .as_ref()
        .is_some_and(|k_sampling| !k_sampling.is_single_gamma());
    if let Some(reason) = plan.uniaxial_response_ms().err() {
        return Some(reason);
    }
    if plan.magnetostatic_bc == fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0 {
        if plan.domain_mesh_mode != fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir {
            return Some(
                "magnetostatic_bc=periodic_airbox_k0 requires a shared-domain airbox mesh",
            );
        }
        if !plan.enable_demag || plan.demag_realization.is_none() {
            return Some(
                "magnetostatic_bc=periodic_airbox_k0 requires include_demag=true and a Demag energy term",
            );
        }
        if !plan.periodic_constraint_sets.iter().any(|constraint| {
            constraint.unknown_family == fullmag_ir::PeriodicUnknownFamilyIR::MagnetizationDynamic
                && constraint.domain_scope == fullmag_ir::PeriodicDomainScopeIR::MagneticDomain
        }) {
            return Some(
                "magnetostatic_bc=periodic_airbox_k0 requires a delta_m periodic constraint set",
            );
        }
        if !plan.periodic_constraint_sets.iter().any(|constraint| {
            constraint.unknown_family
                == fullmag_ir::PeriodicUnknownFamilyIR::MagnetostaticPotentialDynamic
                && constraint.domain_scope
                    == fullmag_ir::PeriodicDomainScopeIR::MagnetostaticDomainWithAir
        }) {
            return Some(
                "magnetostatic_bc=periodic_airbox_k0 requires a delta_phi periodic constraint set",
            );
        }
    } else {
        if plan.domain_mesh_mode != fullmag_ir::FemDomainMeshModeIR::MergedMagneticMesh
            && plan.domain_mesh_mode != fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir
        {
            return Some(
                "production CPU frequency response currently supports only magnetic-body meshes or compacted shared-domain magnetic slices",
            );
        }
        if plan.enable_demag != plan.demag_realization.is_some() {
            return Some(
                "dynamic demag requires include_demag=true and a resolved Demag energy term",
            );
        }
    }
    #[cfg(not(feature = "fem-native"))]
    if plan.interfacial_dmi.is_some() || plan.bulk_dmi.is_some() {
        return Some(
            "DMI frequency response requires the native FEM production CPU solver to be enabled",
        );
    }
    if has_nonzero_k && plan.spin_wave_bc.kind() != fullmag_ir::SpinWaveBoundaryKindIR::Floquet {
        return Some(
            "nonzero-k Floquet/Bloch response is not implemented for production CPU frequency response",
        );
    }
    if has_nonzero_k && has_requested_dmi(plan) {
        return Some(
            "DMI is not implemented for nonzero-k Floquet production CPU frequency response",
        );
    }
    match frequency_response_effective_spin_wave_bc_kind(plan) {
        fullmag_ir::SpinWaveBoundaryKindIR::Free => {}
        fullmag_ir::SpinWaveBoundaryKindIR::Periodic => {
            if let Some(reason) = static_periodic_frequency_response_rejection_reason(plan) {
                return Some(reason);
            }
        }
        fullmag_ir::SpinWaveBoundaryKindIR::Floquet => {
            if let Some(reason) = static_periodic_frequency_response_rejection_reason(plan) {
                return Some(reason);
            }
        }
        _ => {
            return Some(
                "the requested spin-wave boundary condition is not enforced by the production CPU frequency response operator",
            );
        }
    }
    None
}

pub(crate) fn production_gpu_frequency_response_rejection_reason(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> Option<&'static str> {
    if plan.mesh.quadratic_geometry.is_some() || plan.dg0_material.is_some() {
        return Some("Production GPU frequency response does not support quadratic geometry or DG0 RF");
    }
    if plan.fe_order != 1 {
        return Some(
            "production GPU frequency response currently supports only first-order P1 tetrahedral FEM meshes",
        );
    }
    if let Some(reason) = plan.uniaxial_response_ms().err() {
        return Some(reason);
    }
    let has_nonzero_k = plan
        .k_sampling
        .as_ref()
        .is_some_and(|k_sampling| !k_sampling.is_single_gamma());
    if has_nonzero_k && has_requested_dmi(plan) {
        return Some(
            "DMI is not implemented for nonzero-k Floquet production GPU frequency response",
        );
    }
    if plan.magnetostatic_bc == fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox {
        if plan.domain_mesh_mode != fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir {
            return Some("magnetostatic_bc=floquet_airbox requires a shared-domain airbox mesh");
        }
        if !plan.enable_demag || plan.demag_realization.is_none() {
            return Some(
                "magnetostatic_bc=floquet_airbox requires include_demag=true and a Demag energy term",
            );
        }
        if !has_nonzero_k {
            return Some("magnetostatic_bc=floquet_airbox requires nonzero k");
        }
        if frequency_response_effective_spin_wave_bc_kind(plan)
            != fullmag_ir::SpinWaveBoundaryKindIR::Floquet
        {
            return Some(
                "magnetostatic_bc=floquet_airbox requires spin_wave_bc=floquet for the dynamic magnetization",
            );
        }
        if !plan.periodic_constraint_sets.iter().any(|constraint| {
            constraint.unknown_family == fullmag_ir::PeriodicUnknownFamilyIR::MagnetizationDynamic
                && constraint.domain_scope == fullmag_ir::PeriodicDomainScopeIR::MagneticDomain
                && matches!(
                    constraint.phase_policy,
                    fullmag_ir::PeriodicPhasePolicyIR::BlochPhase { .. }
                )
        }) {
            return Some("magnetostatic_bc=floquet_airbox requires a delta_m Bloch constraint set");
        }
        if !plan.periodic_constraint_sets.iter().any(|constraint| {
            constraint.unknown_family
                == fullmag_ir::PeriodicUnknownFamilyIR::MagnetostaticPotentialDynamic
                && constraint.domain_scope
                    == fullmag_ir::PeriodicDomainScopeIR::MagnetostaticDomainWithAir
                && matches!(
                    constraint.phase_policy,
                    fullmag_ir::PeriodicPhasePolicyIR::BlochPhase { .. }
                )
        }) {
            return Some(
                "magnetostatic_bc=floquet_airbox requires a delta_phi Bloch constraint set",
            );
        }
        return None;
    }
    if plan.magnetostatic_bc == fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0 {
        if plan.domain_mesh_mode != fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir {
            return Some(
                "magnetostatic_bc=periodic_airbox_k0 requires a shared-domain airbox mesh",
            );
        }
        if !plan.enable_demag || plan.demag_realization.is_none() {
            return Some(
                "magnetostatic_bc=periodic_airbox_k0 requires include_demag=true and a Demag energy term",
            );
        }
        if !plan.periodic_constraint_sets.iter().any(|constraint| {
            constraint.unknown_family == fullmag_ir::PeriodicUnknownFamilyIR::MagnetizationDynamic
                && constraint.domain_scope == fullmag_ir::PeriodicDomainScopeIR::MagneticDomain
        }) {
            return Some(
                "magnetostatic_bc=periodic_airbox_k0 requires a delta_m periodic constraint set",
            );
        }
        if !plan.periodic_constraint_sets.iter().any(|constraint| {
            constraint.unknown_family
                == fullmag_ir::PeriodicUnknownFamilyIR::MagnetostaticPotentialDynamic
                && constraint.domain_scope
                    == fullmag_ir::PeriodicDomainScopeIR::MagnetostaticDomainWithAir
        }) {
            return Some(
                "magnetostatic_bc=periodic_airbox_k0 requires a delta_phi periodic constraint set",
            );
        }
    }
    let gpu_shared_domain_supported = matches!(
        plan.requested_device,
        fullmag_ir::ExecutionDevice::Gpu | fullmag_ir::ExecutionDevice::Auto
    ) && plan.domain_mesh_mode == fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
    if plan.domain_mesh_mode != fullmag_ir::FemDomainMeshModeIR::MergedMagneticMesh
        && !gpu_shared_domain_supported
    {
        return Some(
            "production GPU frequency response currently supports only magnetic-body meshes or compacted shared-domain magnetic slices",
        );
    }
    if plan.enable_demag != plan.demag_realization.is_some() {
        return Some("dynamic demag requires include_demag=true and a resolved Demag energy term");
    }
    if has_nonzero_k && has_requested_dmi(plan) {
        return Some(
            "DMI is not implemented for nonzero-k Floquet production GPU frequency response",
        );
    }
    if has_nonzero_k && plan.spin_wave_bc.kind() != fullmag_ir::SpinWaveBoundaryKindIR::Floquet {
        return Some(
            "nonzero-k Floquet/Bloch response is not implemented for production GPU frequency response",
        );
    }
    match frequency_response_effective_spin_wave_bc_kind(plan) {
        fullmag_ir::SpinWaveBoundaryKindIR::Free => {}
        fullmag_ir::SpinWaveBoundaryKindIR::Periodic => {
            if let Some(reason) = static_periodic_frequency_response_rejection_reason(plan) {
                return Some(reason);
            }
        }
        fullmag_ir::SpinWaveBoundaryKindIR::Floquet => {
            if let Some(reason) = static_periodic_frequency_response_rejection_reason(plan) {
                return Some(reason);
            }
        }
        _ => {
            return Some(
                "the requested spin-wave boundary condition is not enforced by the production GPU frequency response operator",
            );
        }
    }
    None
}

fn static_periodic_frequency_response_rejection_reason(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> Option<&'static str> {
    if plan.mesh.periodic_boundary_pairs.is_empty() {
        return Some(
            "static periodic frequency response requires mesh.periodic_boundary_pairs metadata with translations",
        );
    }
    if plan.mesh.periodic_node_pairs.is_empty() {
        return Some(
            "static periodic frequency response requires mesh.periodic_node_pairs metadata",
        );
    }
    let requested_pair_ids = plan.spin_wave_bc.boundary_pair_ids();
    let selected_boundary_pair_ids = if requested_pair_ids.is_empty() {
        plan.mesh
            .periodic_boundary_pairs
            .iter()
            .map(|pair| pair.pair_id.as_str())
            .collect::<Vec<_>>()
    } else {
        requested_pair_ids
    };
    if selected_boundary_pair_ids.is_empty() {
        return Some("static periodic frequency response did not select any boundary pairs");
    }

    let mut boundary_pair_metadata = BTreeMap::<&str, ([f64; 3], f64)>::new();
    for boundary_pair in &plan.mesh.periodic_boundary_pairs {
        let pair_id = boundary_pair.pair_id.as_str();
        if pair_id.is_empty() {
            return Some(
                "static periodic frequency response requires non-empty periodic boundary pair ids",
            );
        }
        let Some(translation) = boundary_pair.translation else {
            return Some(
                "static periodic frequency response requires periodic boundary pair translations",
            );
        };
        if !translation.iter().all(|value| value.is_finite()) {
            return Some(
                "static periodic frequency response requires finite periodic boundary pair translations",
            );
        }
        let tolerance = boundary_pair.tolerance.unwrap_or(1.0e-9).max(0.0);
        if let Some((reference_translation, reference_tolerance)) =
            boundary_pair_metadata.get_mut(pair_id)
        {
            let delta = [
                translation[0] - reference_translation[0],
                translation[1] - reference_translation[1],
                translation[2] - reference_translation[2],
            ];
            let delta_norm =
                (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt();
            let allowed = tolerance.max(*reference_tolerance);
            if !delta_norm.is_finite() || delta_norm > allowed {
                return Some(
                    "static periodic frequency response requires consistent periodic boundary pair translations per pair id",
                );
            }
            *reference_tolerance = reference_tolerance.max(tolerance);
        } else {
            boundary_pair_metadata.insert(pair_id, (translation, tolerance));
        }
    }
    for pair_id in &selected_boundary_pair_ids {
        if !boundary_pair_metadata.contains_key(pair_id) {
            return Some(
                "static periodic frequency response requested an unknown periodic boundary pair",
            );
        }
    }

    let selected_pair_ids = selected_boundary_pair_ids
        .iter()
        .copied()
        .collect::<BTreeSet<_>>();
    let mut source_nodes = BTreeSet::new();
    let mut destination_nodes = BTreeSet::new();
    let mut selected_node_pair_count = 0usize;
    for pair in &plan.mesh.periodic_node_pairs {
        if !selected_pair_ids.contains(pair.pair_id.as_str()) {
            continue;
        }
        selected_node_pair_count += 1;
        if pair.node_a as usize >= plan.mesh.nodes.len()
            || pair.node_b as usize >= plan.mesh.nodes.len()
            || pair.node_a == pair.node_b
        {
            return Some(
                "static periodic frequency response requires valid periodic node pair indices",
            );
        }
        let Some((translation, tolerance)) =
            boundary_pair_metadata.get(pair.pair_id.as_str()).copied()
        else {
            return Some(
                "static periodic frequency response requires periodic node pairs to reference known boundary pair ids",
            );
        };
        let src = plan.mesh.nodes[pair.node_a as usize];
        let dst = plan.mesh.nodes[pair.node_b as usize];
        let residual = [
            dst[0] - src[0] - translation[0],
            dst[1] - src[1] - translation[1],
            dst[2] - src[2] - translation[2],
        ];
        let residual_norm =
            (residual[0] * residual[0] + residual[1] * residual[1] + residual[2] * residual[2])
                .sqrt();
        if !residual_norm.is_finite() || residual_norm > tolerance {
            return Some(
                "static periodic frequency response requires node-pair translations within tolerance",
            );
        }
        if !source_nodes.insert((pair.pair_id.as_str(), pair.node_a)) {
            return Some(
                "static periodic frequency response rejects duplicate periodic source nodes",
            );
        }
        if !destination_nodes.insert((pair.pair_id.as_str(), pair.node_b)) {
            return Some(
                "static periodic frequency response rejects duplicate periodic destination nodes",
            );
        }
    }
    if selected_node_pair_count == 0 {
        return Some(
            "static periodic frequency response did not match any mesh.periodic_node_pairs pair_id",
        );
    }
    None
}

fn frequency_response_effective_spin_wave_bc_kind(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> fullmag_ir::SpinWaveBoundaryKindIR {
    if plan.spin_wave_bc.kind() == fullmag_ir::SpinWaveBoundaryKindIR::Floquet
        && plan
            .k_sampling
            .as_ref()
            .is_none_or(fullmag_ir::KSamplingIR::is_single_gamma)
    {
        fullmag_ir::SpinWaveBoundaryKindIR::Periodic
    } else {
        plan.spin_wave_bc.kind()
    }
}

fn frequency_response_magnetic_element_mask(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> Option<Vec<bool>> {
    let cell_count = plan.mesh.cell_count();
    if cell_count == 0 {
        return None;
    }
    let has_magnetic_mesh_parts = plan
        .mesh_parts
        .iter()
        .any(|part| part.role == fullmag_ir::FemMeshPartRole::MagneticObject);
    if has_magnetic_mesh_parts {
        let mut mask = vec![false; cell_count];
        for part in &plan.mesh_parts {
            if part.role != fullmag_ir::FemMeshPartRole::MagneticObject {
                continue;
            }
            match &part.element_selector {
                fullmag_ir::FemMeshPartSelector::ElementRange { start, count } => {
                    let s = *start as usize;
                    let e = s.saturating_add(*count as usize).min(cell_count);
                    for idx in s..e {
                        mask[idx] = true;
                    }
                }
                fullmag_ir::FemMeshPartSelector::ElementMarkerSet { markers } => {
                    for (idx, &marker) in plan.mesh.element_markers.iter().enumerate() {
                        if idx < cell_count && marker != 0 && markers.contains(&marker) {
                            mask[idx] = true;
                        }
                    }
                }
                _ => {}
            }
        }
        if mask.iter().any(|&b| b) {
            return Some(mask);
        }
    }
    let has_magnetic_segments = plan.object_segments.iter().any(|seg| {
        seg.element_count > 0 && seg.object_id != "__air__" && seg.object_id != "air"
    });
    if has_magnetic_segments {
        let mut mask = vec![false; cell_count];
        for seg in &plan.object_segments {
            if seg.element_count == 0 || seg.object_id == "__air__" || seg.object_id == "air" {
                continue;
            }
            let s = seg.element_start as usize;
            let e = s.saturating_add(seg.element_count as usize).min(cell_count);
            for idx in s..e {
                if !plan
                    .mesh
                    .element_markers
                    .get(idx)
                    .is_some_and(|&marker| marker == 0)
                {
                    mask[idx] = true;
                }
            }
        }
        if mask.iter().any(|&b| b) {
            return Some(mask);
        }
    }
    None
}

fn frequency_response_magnetic_node_indices(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> Option<Vec<usize>> {
    if plan.fe_order == 2 {
        return open_p2::active(plan);
    }
    if plan.fe_order != 1 || plan.mesh.nodes.len() != plan.equilibrium_magnetization.len() {
        return None;
    }
    let elem_node_support = frequency_response_magnetic_element_mask(plan).and_then(|elem_mask| {
        let mut node_mask = vec![false; plan.mesh.nodes.len()];
        let mut any = false;
        for (cell_idx, &is_mag) in elem_mask.iter().enumerate() {
            if !is_mag {
                continue;
            }
            if let Some(conn) = plan.mesh.cells.item_nodes(cell_idx) {
                for &nid in conn {
                    if let Some(slot) = node_mask.get_mut(nid as usize) {
                        *slot = true;
                        any = true;
                    }
                }
            }
        }
        any.then_some(node_mask)
    });
    let indices =
        if plan.domain_mesh_mode == fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir {
            plan.equilibrium_magnetization
                .iter()
                .enumerate()
                .filter_map(|(node_index, m)| {
                    let norm = dot3(*m, *m).sqrt();
                    let in_elem_support = elem_node_support
                        .as_ref()
                        .map_or(true, |mask| mask[node_index]);
                    (norm > 1.0e-12 && in_elem_support).then_some(node_index)
                })
                .collect::<Vec<_>>()
        } else if let Some(mask) = elem_node_support {
            plan.equilibrium_magnetization
                .iter()
                .enumerate()
                .filter_map(|(node_index, m)| {
                    let norm = dot3(*m, *m).sqrt();
                    (mask[node_index] && norm > 1.0e-12).then_some(node_index)
                })
                .collect::<Vec<_>>()
        } else {
            (0..plan.equilibrium_magnetization.len()).collect::<Vec<_>>()
        };
    if indices.is_empty() {
        return None;
    }
    Some(indices)
}

fn compact_node_index_map(
    full_node_count: usize,
    magnetic_node_indices: &[usize],
) -> Option<Vec<Option<u64>>> {
    let mut map = vec![None; full_node_count];
    for (compact_index, full_index) in magnetic_node_indices.iter().copied().enumerate() {
        if full_index >= full_node_count || map[full_index].is_some() {
            return None;
        }
        map[full_index] = Some(compact_index as u64);
    }
    Some(map)
}

#[cfg(feature = "fem-native")]
fn build_static_periodic_node_pairs(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    node_index_map: &[Option<u64>],
) -> Option<Vec<NativeDrivenFrequencyResponsePeriodicNodePair>> {
    if frequency_response_effective_spin_wave_bc_kind(plan)
        != fullmag_ir::SpinWaveBoundaryKindIR::Periodic
    {
        return Some(Vec::new());
    }
    let requested_pair_ids = plan.spin_wave_bc.boundary_pair_ids();
    let mut pairs = Vec::new();
    for pair in &plan.mesh.periodic_node_pairs {
        if !requested_pair_ids.is_empty() && !requested_pair_ids.contains(&pair.pair_id.as_str()) {
            continue;
        }
        let node_a = node_index_map.get(pair.node_a as usize).copied().flatten();
        let node_b = node_index_map.get(pair.node_b as usize).copied().flatten();
        let (Some(node_a), Some(node_b)) = (node_a, node_b) else {
            continue;
        };
        if node_a == node_b {
            return None;
        }
        pairs.push(NativeDrivenFrequencyResponsePeriodicNodePair { node_a, node_b });
    }
    if pairs.is_empty() {
        return None;
    }
    Some(pairs)
}

#[cfg(feature = "fem-native")]
fn build_periodic_airbox_magnetostatic_periodic_node_pairs(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> Option<Vec<NativeDrivenFrequencyResponsePeriodicNodePair>> {
    if !matches!(
        plan.magnetostatic_bc,
        fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0
            | fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox
    ) {
        return Some(Vec::new());
    }
    let constraint_set = plan.periodic_constraint_sets.iter().find(|constraint| {
        constraint.unknown_family
            == fullmag_ir::PeriodicUnknownFamilyIR::MagnetostaticPotentialDynamic
            && constraint.domain_scope
                == fullmag_ir::PeriodicDomainScopeIR::MagnetostaticDomainWithAir
    })?;
    let node_count = plan.mesh.nodes.len();
    let mut pairs = Vec::new();
    for pair in &plan.mesh.periodic_node_pairs {
        if !constraint_set.pair_ids.is_empty() && !constraint_set.pair_ids.contains(&pair.pair_id) {
            continue;
        }
        if pair.node_a as usize >= node_count
            || pair.node_b as usize >= node_count
            || pair.node_a == pair.node_b
        {
            return None;
        }
        pairs.push(NativeDrivenFrequencyResponsePeriodicNodePair {
            node_a: pair.node_a as u64,
            node_b: pair.node_b as u64,
        });
    }
    if pairs.is_empty() {
        return None;
    }
    Some(pairs)
}

#[cfg(any(feature = "fem-native", test))]
fn build_floquet_periodic_pairs(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    node_index_map: &[Option<u64>],
) -> Option<Vec<FloquetPeriodicPairMetadata>> {
    if frequency_response_effective_spin_wave_bc_kind(plan)
        != fullmag_ir::SpinWaveBoundaryKindIR::Floquet
    {
        return Some(Vec::new());
    }
    let k_vector = match plan.k_sampling.as_ref()? {
        fullmag_ir::KSamplingIR::Single { k_vector } => *k_vector,
        fullmag_ir::KSamplingIR::Path { .. } => return None,
    };
    if !k_vector.iter().all(|value| value.is_finite()) {
        return None;
    }

    let requested_pair_ids = plan.spin_wave_bc.boundary_pair_ids();
    let mut pairs = Vec::new();
    for pair in &plan.mesh.periodic_node_pairs {
        if !requested_pair_ids.is_empty() && !requested_pair_ids.contains(&pair.pair_id.as_str()) {
            continue;
        }
        let node_a = node_index_map.get(pair.node_a as usize).copied().flatten();
        let node_b = node_index_map.get(pair.node_b as usize).copied().flatten();
        let (Some(node_a), Some(node_b)) = (node_a, node_b) else {
            continue;
        };
        if node_a == node_b {
            return None;
        }
        let boundary_pair = plan
            .mesh
            .periodic_boundary_pairs
            .iter()
            .find(|boundary_pair| boundary_pair.pair_id == pair.pair_id)?;
        let translation_m = boundary_pair.translation?;
        if !translation_m.iter().all(|value| value.is_finite()) {
            return None;
        }
        let phase_rad = match plan.spin_wave_bc.phase_convention() {
            fullmag_ir::PhaseConventionIR::ExpMinusIKDotDeltaR => {
                -(k_vector[0] * translation_m[0]
                    + k_vector[1] * translation_m[1]
                    + k_vector[2] * translation_m[2])
            }
        };
        pairs.push(FloquetPeriodicPairMetadata {
            pair_id: pair.pair_id.clone(),
            node_a,
            node_b,
            translation_m,
            phase_rad,
        });
    }
    if pairs.is_empty() {
        return None;
    }
    Some(pairs)
}

#[cfg(feature = "fem-native")]
fn build_floquet_node_phases(
    node_count: usize,
    pairs: &[FloquetPeriodicPairMetadata],
) -> Option<Vec<f64>> {
    let mut phases = vec![None::<f64>; node_count];
    for seed in 0..node_count {
        if phases[seed].is_some() {
            continue;
        }
        phases[seed] = Some(0.0);
        let mut changed = true;
        while changed {
            changed = false;
            for pair in pairs {
                let node_a = pair.node_a as usize;
                let node_b = pair.node_b as usize;
                if node_a >= node_count || node_b >= node_count {
                    return None;
                }
                match (phases[node_a], phases[node_b]) {
                    (Some(phase_a), Some(phase_b)) => {
                        if wrapped_phase_residual(phase_b - phase_a - pair.phase_rad).abs() > 1.0e-9
                        {
                            return None;
                        }
                    }
                    (Some(phase_a), None) => {
                        phases[node_b] = Some(phase_a + pair.phase_rad);
                        changed = true;
                    }
                    (None, Some(phase_b)) => {
                        phases[node_a] = Some(phase_b - pair.phase_rad);
                        changed = true;
                    }
                    (None, None) => {}
                }
            }
        }
    }
    phases.into_iter().collect()
}

#[cfg(feature = "fem-native")]
fn wrapped_phase_residual(phase_rad: f64) -> f64 {
    let two_pi = 2.0 * std::f64::consts::PI;
    let mut value = (phase_rad + std::f64::consts::PI).rem_euclid(two_pi) - std::f64::consts::PI;
    if value <= -std::f64::consts::PI {
        value += two_pi;
    }
    value
}

#[cfg(feature = "fem-native")]
fn build_damping_payload(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    magnetic_node_indices: &[usize],
) -> Option<(f64, Option<Vec<f64>>)> {
    if plan.damping_policy == fullmag_ir::EigenDampingPolicyIR::Ignore {
        return Some((0.0, None));
    }
    let alpha = plan.material.damping;
    if !(alpha >= 0.0) || !alpha.is_finite() {
        return None;
    }
    let Some(alpha_field) = plan.material.alpha_field.as_ref() else {
        return Some((alpha, None));
    };
    if alpha_field.len() != plan.equilibrium_magnetization.len() {
        return None;
    }
    if alpha_field
        .iter()
        .any(|value| !value.is_finite() || *value < 0.0)
    {
        return None;
    }
    let sliced: Vec<f64> = magnetic_node_indices
        .iter()
        .map(|node_index| alpha_field[*node_index])
        .collect();
    if sliced.iter().any(|value| !value.is_finite() || *value < 0.0) {
        return None;
    }
    Some((0.0, Some(sliced)))
}

#[cfg(feature = "fem-native")]
fn build_uniaxial_anisotropy_payload(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> Option<(Option<[f64; 3]>, f64)> {
    let material = &plan.material;
    if material
        .uniaxial_anisotropy_k2
        .is_some_and(|value| value.abs() > 1.0e-30)
        || material
            .cubic_anisotropy_kc1
            .is_some_and(|value| value.abs() > 1.0e-30)
        || material
            .cubic_anisotropy_kc2
            .is_some_and(|value| value.abs() > 1.0e-30)
        || material
            .cubic_anisotropy_kc3
            .is_some_and(|value| value.abs() > 1.0e-30)
        || material.ku_field.is_some()
        || material.ku2_field.is_some()
        || material.kc1_field.is_some()
        || material.kc2_field.is_some()
        || material.kc3_field.is_some()
    {
        return None;
    }
    let ku1 = material.uniaxial_anisotropy.unwrap_or(0.0);
    if ku1.abs() <= 1.0e-30 {
        return Some((None, 0.0));
    }
    let ms = plan.uniaxial_response_ms().ok()?;
    let axis = normalize3(material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]))?;
    let field_a_per_m = 2.0 * ku1 / (4.0 * std::f64::consts::PI * 1.0e-7) / ms;
    if !field_a_per_m.is_finite() {
        return None;
    }
    Some((Some(axis), field_a_per_m))
}

#[cfg(feature = "fem-native")]
struct DmiPayload {
    elements: Vec<NativeDrivenFrequencyResponseDmiElement>,
    lumped_mass: Option<Vec<f64>>,
    ms_field: Option<Vec<f64>>,
    uniform_ms: f64,
}

#[cfg(feature = "fem-native")]
struct PeriodicEquivalenceClasses {
    representative: Vec<usize>,
    class_members: BTreeMap<usize, Vec<usize>>,
}

#[cfg(feature = "fem-native")]
fn build_periodic_equivalence_classes(
    node_count: usize,
    static_pairs: &[NativeDrivenFrequencyResponsePeriodicNodePair],
    floquet_pairs: &[FloquetPeriodicPairMetadata],
) -> PeriodicEquivalenceClasses {
    let mut parent: Vec<usize> = (0..node_count).collect();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            let grand = parent[parent[x]];
            parent[x] = grand;
            x = grand;
        }
        x
    }
    let mut union = |a: usize, b: usize| {
        if a >= node_count || b >= node_count {
            return;
        }
        let ra = find(&mut parent, a);
        let rb = find(&mut parent, b);
        if ra != rb {
            if ra < rb {
                parent[rb] = ra;
            } else {
                parent[ra] = rb;
            }
        }
    };
    for pair in static_pairs {
        union(pair.node_a as usize, pair.node_b as usize);
    }
    for pair in floquet_pairs {
        union(pair.node_a as usize, pair.node_b as usize);
    }
    let mut representative = vec![0usize; node_count];
    let mut class_members = BTreeMap::<usize, Vec<usize>>::new();
    for node in 0..node_count {
        let rep = find(&mut parent, node);
        representative[node] = rep;
        class_members.entry(rep).or_default().push(node);
    }
    PeriodicEquivalenceClasses {
        representative,
        class_members,
    }
}

#[cfg(feature = "fem-native")]
fn build_magnetic_nodal_volumes(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    node_index_map: &[Option<u64>],
    compact_node_count: usize,
) -> Option<Option<Vec<f64>>> {
    if plan.mesh.cells.is_empty() {
        return Some(None);
    }
    if !plan.mesh.element_markers.is_empty()
        && plan.mesh.element_markers.len() != plan.mesh.cell_count()
    {
        return None;
    }
    let magnetic_element_mask = frequency_response_magnetic_element_mask(plan);
    let tet_elements = plan.mesh.cells.require_tet4().ok()?;
    let mut volumes = vec![0.0_f64; compact_node_count];
    let mut magnetic_element_count = 0usize;
    for (element_index, element) in tet_elements.iter().enumerate() {
        if let Some(ref mask) = magnetic_element_mask {
            if !mask.get(element_index).copied().unwrap_or(false) {
                continue;
            }
        } else if plan
            .mesh
            .element_markers
            .get(element_index)
            .is_some_and(|marker| *marker == 0)
        {
            continue;
        }
        let mut compact_element = [0usize; 4];
        let mut has_airbox_node = false;
        for (local_index, node) in element.iter().enumerate() {
            let Some(compact_node) = node_index_map.get(*node as usize).copied().flatten() else {
                has_airbox_node = true;
                break;
            };
            let compact_idx = compact_node as usize;
            if compact_idx >= compact_node_count {
                return None;
            }
            compact_element[local_index] = compact_idx;
        }
        if has_airbox_node {
            continue;
        }
        let geometry = tetra_p1_geometry(&plan.mesh.nodes, *element)?;
        let quarter_volume = geometry.volume * 0.25;
        for compact_idx in compact_element {
            volumes[compact_idx] += quarter_volume;
        }
        magnetic_element_count += 1;
    }
    if magnetic_element_count == 0 {
        return Some(None);
    }
    if volumes
        .iter()
        .any(|volume| !volume.is_finite() || *volume <= 0.0)
    {
        return None;
    }
    Some(Some(volumes))
}

#[cfg(feature = "fem-native")]
fn build_exchange_inv_mu0_ms_volume(
    nodal_volumes: &[f64],
    periodic_classes: &PeriodicEquivalenceClasses,
    observable_ms_field: Option<&[f64]>,
    uniform_ms: f64,
) -> Option<Vec<f64>> {
    if !uniform_ms.is_finite() || uniform_ms <= 0.0 {
        return None;
    }
    let node_count = nodal_volumes.len();
    let mut inv_w = vec![0.0_f64; node_count];
    for members in periodic_classes.class_members.values() {
        let mut class_magnetic_moment = 0.0_f64;
        for &u in members {
            let ms = observable_ms_field
                .and_then(|values| values.get(u).copied())
                .unwrap_or(uniform_ms);
            let vol = nodal_volumes[u];
            if !ms.is_finite() || ms <= 0.0 || !vol.is_finite() || vol <= 0.0 {
                return None;
            }
            class_magnetic_moment += crate::MU0 * ms * vol;
        }
        if !class_magnetic_moment.is_finite() || class_magnetic_moment <= 0.0 {
            return None;
        }
        let value = (members.len() as f64) / class_magnetic_moment;
        if !value.is_finite() || value <= 0.0 {
            return None;
        }
        for &u in members {
            inv_w[u] = value;
        }
    }
    Some(inv_w)
}

#[cfg(feature = "fem-native")]
fn compute_static_exchange_and_dmi_h_eff_parallel(
    equilibrium_m: &[[f64; 3]],
    exchange_edges: &[NativeDrivenFrequencyResponseExchangeEdge],
    exchange_inv_mu0_ms_volume: Option<&[f64]>,
    dmi_elements: &[NativeDrivenFrequencyResponseDmiElement],
    dmi_lumped_mass: Option<&[f64]>,
    dmi_ms_field: Option<&[f64]>,
    dmi_uniform_ms: f64,
    periodic_classes: &PeriodicEquivalenceClasses,
) -> Option<Option<Vec<f64>>> {
    let node_count = equilibrium_m.len();
    let has_exchange = !exchange_edges.is_empty() && exchange_inv_mu0_ms_volume.is_some();
    let has_dmi = !dmi_elements.is_empty() && dmi_lumped_mass.is_some();
    if !has_exchange && !has_dmi {
        return Some(None);
    }
    let mut h_par = vec![0.0_f64; node_count];
    if let Some(inv_w) = exchange_inv_mu0_ms_volume.filter(|_| !exchange_edges.is_empty()) {
        let mut h_ex_raw = vec![[0.0_f64; 3]; node_count];
        for edge in exchange_edges {
            let i = edge.node_i as usize;
            let j = edge.node_j as usize;
            if i >= node_count || j >= node_count {
                return None;
            }
            let mi = equilibrium_m[i];
            let mj = equilibrium_m[j];
            let diff = [mi[0] - mj[0], mi[1] - mj[1], mi[2] - mj[2]];
            let si = -inv_w[i] * edge.stiffness;
            let sj = -inv_w[j] * edge.stiffness;
            for c in 0..3 {
                h_ex_raw[i][c] += si * diff[c];
                h_ex_raw[j][c] -= sj * diff[c];
            }
        }
        for members in periodic_classes.class_members.values() {
            let inv_size = 1.0 / (members.len() as f64);
            let mut h_avg = [0.0_f64; 3];
            for &u in members {
                for c in 0..3 {
                    h_avg[c] += h_ex_raw[u][c] * inv_size;
                }
            }
            for &u in members {
                let contrib = dot3(equilibrium_m[u], h_avg);
                if !contrib.is_finite() {
                    return None;
                }
                h_par[u] += contrib;
            }
        }
    }
    if let Some(lumped_mass) = dmi_lumped_mass.filter(|_| !dmi_elements.is_empty()) {
        let mut residual_xyz = vec![[0.0_f64; 3]; node_count];
        for elem in dmi_elements {
            let mut m_q = [0.0_f64; 3];
            let mut grad_m = [[0.0_f64; 3]; 3];
            for a in 0..4 {
                let idx = elem.node_indices[a] as usize;
                if idx >= node_count {
                    return None;
                }
                let m_node = equilibrium_m[idx];
                let sh = elem.shape[a];
                for comp in 0..3 {
                    m_q[comp] += sh * m_node[comp];
                    for dir in 0..3 {
                        grad_m[comp][dir] += elem.grad_shape[a * 3 + dir] * m_node[comp];
                    }
                }
            }
            match elem.kind {
                NativeDrivenFrequencyResponseDmiKind::Interfacial => {
                    let n_hat = elem.normal;
                    let div_m = grad_m[0][0] + grad_m[1][1] + grad_m[2][2];
                    let grad_m_dot_n = [
                        n_hat[0] * grad_m[0][0] + n_hat[1] * grad_m[1][0] + n_hat[2] * grad_m[2][0],
                        n_hat[0] * grad_m[0][1] + n_hat[1] * grad_m[1][1] + n_hat[2] * grad_m[2][1],
                        n_hat[0] * grad_m[0][2] + n_hat[1] * grad_m[1][2] + n_hat[2] * grad_m[2][2],
                    ];
                    let m_dot_n = dot3(m_q, n_hat);
                    for a in 0..4 {
                        let idx = elem.node_indices[a] as usize;
                        let sh = elem.shape[a];
                        for comp in 0..3 {
                            let dw_dm = elem.d * (n_hat[comp] * div_m - grad_m_dot_n[comp]);
                            let mut grad_action = 0.0;
                            for dir in 0..3 {
                                let delta = if comp == dir { 1.0 } else { 0.0 };
                                let dw_dg = elem.d * (m_dot_n * delta - n_hat[comp] * m_q[dir]);
                                grad_action += dw_dg * elem.grad_shape[a * 3 + dir];
                            }
                            residual_xyz[idx][comp] += elem.weight * (sh * dw_dm + grad_action);
                        }
                    }
                }
                NativeDrivenFrequencyResponseDmiKind::Bulk => {
                    let curl_m = [
                        grad_m[2][1] - grad_m[1][2],
                        grad_m[0][2] - grad_m[2][0],
                        grad_m[1][0] - grad_m[0][1],
                    ];
                    for a in 0..4 {
                        let idx = elem.node_indices[a] as usize;
                        let sh = elem.shape[a];
                        let gx = elem.grad_shape[a * 3];
                        let gy = elem.grad_shape[a * 3 + 1];
                        let gz = elem.grad_shape[a * 3 + 2];
                        residual_xyz[idx][0] +=
                            elem.d * elem.weight * (sh * curl_m[0] + m_q[1] * gz - m_q[2] * gy);
                        residual_xyz[idx][1] +=
                            elem.d * elem.weight * (sh * curl_m[1] - m_q[0] * gz + m_q[2] * gx);
                        residual_xyz[idx][2] +=
                            elem.d * elem.weight * (sh * curl_m[2] + m_q[0] * gy - m_q[1] * gx);
                    }
                }
            }
        }
        let mut h_dmi_raw = vec![[0.0_f64; 3]; node_count];
        for u in 0..node_count {
            let mass = lumped_mass[u];
            let ms = dmi_ms_field
                .and_then(|values| values.get(u).copied())
                .unwrap_or(dmi_uniform_ms);
            if !mass.is_finite() || mass <= 0.0 || !ms.is_finite() || ms <= 0.0 {
                return None;
            }
            let inv_proj = -1.0 / (crate::MU0 * ms * mass);
            for c in 0..3 {
                h_dmi_raw[u][c] = residual_xyz[u][c] * inv_proj;
            }
        }
        for members in periodic_classes.class_members.values() {
            let inv_size = 1.0 / (members.len() as f64);
            let mut h_avg = [0.0_f64; 3];
            for &u in members {
                for c in 0..3 {
                    h_avg[c] += h_dmi_raw[u][c] * inv_size;
                }
            }
            for &u in members {
                let contrib = dot3(equilibrium_m[u], h_avg);
                if !contrib.is_finite() {
                    return None;
                }
                h_par[u] += contrib;
            }
        }
    }
    Some(Some(h_par))
}

#[cfg(feature = "fem-native")]
fn compute_total_static_h_eff_parallel_a_per_m(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    payload: &NativeProductionCpuPayload,
    demag_provider: Option<&mut NativeBackendDemagTangentProvider>,
) -> Result<Option<Vec<f64>>, RunError> {
    let node_count = payload.equilibrium_magnetization.len();
    let mut h_par = payload.static_h_eff_parallel_base_a_per_m.clone();
    if let Some(provider) = demag_provider {
        let h_demag0_full = provider
            .backend
            .apply_demag_tangent(&plan.equilibrium_magnetization)?;
        if h_demag0_full.len() != plan.equilibrium_magnetization.len() {
            return Err(RunError {
                message: "native FEM static equilibrium demag evaluation returned inconsistent node count"
                    .to_string(),
            });
        }
        let periodic_classes = build_periodic_equivalence_classes(
            node_count,
            &payload.static_periodic_node_pairs,
            &payload.floquet_periodic_pairs,
        );
        let target = h_par.get_or_insert_with(|| vec![0.0_f64; node_count]);
        for members in periodic_classes.class_members.values() {
            let inv_size = 1.0 / (members.len() as f64);
            let mut avg_par = 0.0_f64;
            for &u in members {
                let full_idx = payload.magnetic_node_indices[u];
                let h_d0 = h_demag0_full[full_idx];
                let contrib = dot3(payload.equilibrium_magnetization[u], h_d0);
                if !contrib.is_finite() {
                    return Err(RunError {
                        message: "native FEM static equilibrium demag field contains non-finite values"
                            .to_string(),
                    });
                }
                avg_par += contrib * inv_size;
            }
            for &u in members {
                target[u] += avg_par;
            }
        }
    }
    Ok(h_par)
}

#[cfg(feature = "fem-native")]
fn build_dmi_payload(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    node_index_map: &[Option<u64>],
    magnetic_node_indices: &[usize],
    periodic_classes: &PeriodicEquivalenceClasses,
) -> Option<DmiPayload> {
    if plan.interfacial_dmi.is_some_and(|value| !value.is_finite())
        || plan.bulk_dmi.is_some_and(|value| !value.is_finite())
    {
        return None;
    }
    if !has_active_dmi(plan) {
        return Some(DmiPayload {
            elements: Vec::new(),
            lumped_mass: None,
            ms_field: None,
            uniform_ms: 0.0,
        });
    }
    if plan.mesh.nodes.len() != plan.equilibrium_magnetization.len()
        || plan.mesh.nodes.len() != node_index_map.len()
        || plan.mesh.cells.is_empty()
    {
        return None;
    }
    if !plan.material.saturation_magnetisation.is_finite()
        || plan.material.saturation_magnetisation <= 0.0
    {
        return None;
    }
    let ms_field = match plan.material.ms_field.as_ref() {
        Some(values) => {
            if values.len() != plan.equilibrium_magnetization.len()
                || values.iter().any(|value| !value.is_finite() || *value < 0.0)
            {
                return None;
            }
            let sliced: Vec<f64> = magnetic_node_indices
                .iter()
                .map(|node_index| values[*node_index])
                .collect();
            if sliced.iter().any(|value| !value.is_finite() || *value <= 0.0) {
                return None;
            }
            Some(sliced)
        }
        None => None,
    };
    if !plan.mesh.element_markers.is_empty()
        && plan.mesh.element_markers.len() != plan.mesh.cell_count()
    {
        return None;
    }

    let interfacial_dmi = finite_nonzero(plan.interfacial_dmi);
    let bulk_dmi = finite_nonzero(plan.bulk_dmi);
    let interfacial_normal = if interfacial_dmi.is_some() {
        normalize3(plan.dmi_interface_normal.unwrap_or([0.0, 0.0, 1.0]))?
    } else {
        [0.0, 0.0, 1.0]
    };
    let node_count = magnetic_node_indices.len();
    let mut lumped_mass = vec![0.0; node_count];
    let mut dmi_elements = Vec::new();

    let magnetic_element_mask = frequency_response_magnetic_element_mask(plan);
    let tet_elements = plan.mesh.cells.require_tet4().ok()?;
    for (element_index, element) in tet_elements.iter().enumerate() {
        if let Some(ref mask) = magnetic_element_mask {
            if !mask.get(element_index).copied().unwrap_or(false) {
                continue;
            }
        } else if plan
            .mesh
            .element_markers
            .get(element_index)
            .is_some_and(|marker| *marker == 0)
        {
            continue;
        }
        let mut compact_element = [0_u32; 4];
        let mut has_airbox_node = false;
        for (local_index, node) in element.iter().enumerate() {
            let Some(compact_node) = node_index_map.get(*node as usize).copied().flatten() else {
                has_airbox_node = true;
                break;
            };
            compact_element[local_index] = u32::try_from(compact_node).ok()?;
        }
        if has_airbox_node {
            continue;
        }
        let geometry = tetra_p1_geometry(&plan.mesh.nodes, *element)?;
        for compact_node in compact_element {
            let node_index = compact_node as usize;
            if node_index >= node_count {
                return None;
            }
            lumped_mass[node_index] += geometry.volume * 0.25;
        }
        if let Some(d) = interfacial_dmi {
            dmi_elements.push(NativeDrivenFrequencyResponseDmiElement {
                kind: NativeDrivenFrequencyResponseDmiKind::Interfacial,
                node_indices: compact_element,
                shape: [0.25, 0.25, 0.25, 0.25],
                grad_shape: geometry.grad_shape,
                weight: geometry.volume,
                d,
                normal: interfacial_normal,
            });
        }
        if let Some(d) = bulk_dmi {
            dmi_elements.push(NativeDrivenFrequencyResponseDmiElement {
                kind: NativeDrivenFrequencyResponseDmiKind::Bulk,
                node_indices: compact_element,
                shape: [0.25, 0.25, 0.25, 0.25],
                grad_shape: geometry.grad_shape,
                weight: geometry.volume,
                d,
                normal: [0.0, 0.0, 1.0],
            });
        }
    }
    if dmi_elements.is_empty()
        || lumped_mass
            .iter()
            .any(|mass| !mass.is_finite() || *mass <= 0.0)
    {
        return None;
    }
    let mut class_lumped_mass = vec![0.0_f64; node_count];
    for members in periodic_classes.class_members.values() {
        let total_class_mass: f64 = members.iter().map(|&u| lumped_mass[u]).sum();
        if !total_class_mass.is_finite() || total_class_mass <= 0.0 {
            return None;
        }
        let per_member_mass = total_class_mass / (members.len() as f64);
        for &u in members {
            class_lumped_mass[u] = per_member_mass;
        }
    }
    Some(DmiPayload {
        elements: dmi_elements,
        lumped_mass: Some(class_lumped_mass),
        ms_field,
        uniform_ms: plan.material.saturation_magnetisation,
    })
}

#[cfg(feature = "fem-native")]
fn has_active_dmi(plan: &fullmag_ir::FemFrequencyResponsePlanIR) -> bool {
    finite_nonzero(plan.interfacial_dmi).is_some() || finite_nonzero(plan.bulk_dmi).is_some()
}

fn has_requested_dmi(plan: &fullmag_ir::FemFrequencyResponsePlanIR) -> bool {
    plan.interfacial_dmi.is_some() || plan.bulk_dmi.is_some()
}

#[cfg(feature = "fem-native")]
fn finite_nonzero(value: Option<f64>) -> Option<f64> {
    value.filter(|value| value.is_finite() && value.abs() > 1.0e-30)
}

#[cfg(feature = "fem-native")]
struct TetraP1Geometry {
    volume: f64,
    grad_shape: [f64; 12],
}

#[cfg(feature = "fem-native")]
fn tetra_p1_geometry(nodes: &[[f64; 3]], element: [u32; 4]) -> Option<TetraP1Geometry> {
    let p0 = *nodes.get(element[0] as usize)?;
    let p1 = *nodes.get(element[1] as usize)?;
    let p2 = *nodes.get(element[2] as usize)?;
    let p3 = *nodes.get(element[3] as usize)?;
    let j = [
        [p1[0] - p0[0], p2[0] - p0[0], p3[0] - p0[0]],
        [p1[1] - p0[1], p2[1] - p0[1], p3[1] - p0[1]],
        [p1[2] - p0[2], p2[2] - p0[2], p3[2] - p0[2]],
    ];
    let det = det3(j);
    if !det.is_finite() || det.abs() <= 1.0e-30 {
        return None;
    }
    let inv = invert3(j, det)?;
    let grad1 = [inv[0][0], inv[0][1], inv[0][2]];
    let grad2 = [inv[1][0], inv[1][1], inv[1][2]];
    let grad3 = [inv[2][0], inv[2][1], inv[2][2]];
    let grad0 = [
        -grad1[0] - grad2[0] - grad3[0],
        -grad1[1] - grad2[1] - grad3[1],
        -grad1[2] - grad2[2] - grad3[2],
    ];
    Some(TetraP1Geometry {
        volume: det.abs() / 6.0,
        grad_shape: [
            grad0[0], grad0[1], grad0[2], grad1[0], grad1[1], grad1[2], grad2[0], grad2[1],
            grad2[2], grad3[0], grad3[1], grad3[2],
        ],
    })
}

#[cfg(feature = "fem-native")]
fn det3(m: [[f64; 3]; 3]) -> f64 {
    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
}

#[cfg(feature = "fem-native")]
fn invert3(m: [[f64; 3]; 3], det: f64) -> Option<[[f64; 3]; 3]> {
    if !det.is_finite() || det.abs() <= 1.0e-30 {
        return None;
    }
    let inv_det = 1.0 / det;
    Some([
        [
            (m[1][1] * m[2][2] - m[1][2] * m[2][1]) * inv_det,
            (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * inv_det,
            (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * inv_det,
        ],
        [
            (m[1][2] * m[2][0] - m[1][0] * m[2][2]) * inv_det,
            (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * inv_det,
            (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * inv_det,
        ],
        [
            (m[1][0] * m[2][1] - m[1][1] * m[2][0]) * inv_det,
            (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * inv_det,
            (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * inv_det,
        ],
    ])
}

#[cfg(feature = "fem-native")]
fn build_exchange_edges(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    node_index_map: &[Option<u64>],
) -> Option<Vec<NativeDrivenFrequencyResponseExchangeEdge>> {
    if !plan.material.exchange_stiffness.is_finite() || plan.material.exchange_stiffness <= 0.0 {
        return None;
    }
    if plan.mesh.nodes.len() != node_index_map.len() {
        return None;
    }
    if !plan.mesh.element_markers.is_empty()
        && plan.mesh.element_markers.len() != plan.mesh.cell_count()
    {
        return None;
    }
    let a_field = match plan.material.a_field.as_ref() {
        Some(values) => {
            if values.len() != plan.mesh.nodes.len()
                || values.iter().any(|value| !value.is_finite() || *value < 0.0)
            {
                return None;
            }
            Some(values.as_slice())
        }
        None => None,
    };
    let magnetic_element_mask = frequency_response_magnetic_element_mask(plan);
    let mut edge_stiffness = std::collections::BTreeMap::<(usize, usize), f64>::new();
    let elements = plan.mesh.cells.require_tet4().ok()?;
    for (element_index, element) in elements.iter().enumerate() {
        if let Some(ref mask) = magnetic_element_mask {
            if !mask.get(element_index).copied().unwrap_or(false) {
                continue;
            }
        } else if plan
            .mesh
            .element_markers
            .get(element_index)
            .is_some_and(|marker| *marker == 0)
        {
            continue;
        }
        let mut compact_element = [0usize; 4];
        let mut has_airbox_node = false;
        for (local_index, node) in element.iter().enumerate() {
            let Some(compact_node) = node_index_map.get(*node as usize).copied().flatten() else {
                has_airbox_node = true;
                break;
            };
            compact_element[local_index] = compact_node as usize;
        }
        if has_airbox_node {
            continue;
        }
        let geometry = tetra_p1_geometry(&plan.mesh.nodes, *element)?;
        let a_elem = match a_field {
            Some(values) => {
                0.25 * (values[element[0] as usize]
                    + values[element[1] as usize]
                    + values[element[2] as usize]
                    + values[element[3] as usize])
            }
            None => plan.material.exchange_stiffness,
        };
        if !a_elem.is_finite() || a_elem < 0.0 {
            return None;
        }
        let grads = [
            [
                geometry.grad_shape[0],
                geometry.grad_shape[1],
                geometry.grad_shape[2],
            ],
            [
                geometry.grad_shape[3],
                geometry.grad_shape[4],
                geometry.grad_shape[5],
            ],
            [
                geometry.grad_shape[6],
                geometry.grad_shape[7],
                geometry.grad_shape[8],
            ],
            [
                geometry.grad_shape[9],
                geometry.grad_shape[10],
                geometry.grad_shape[11],
            ],
        ];
        // Exact P1 tetrahedral exchange edge stiffness:
        //   s_ij = -2 * sum_{e ni i,j} A_e * V_e * (grad N_i^(e) . grad N_j^(e))
        // Acute tets yield s_ij > 0; obtuse tets can yield negative finite s_ij.
        // Periodic seam nodes are coupled by periodic equivalence-class projection,
        // never by synthetic duplicate edges across the seam.
        for left in 0..4 {
            for right in (left + 1)..4 {
                let i = compact_element[left];
                let j = compact_element[right];
                if i == j {
                    return None;
                }
                let contrib = -2.0 * a_elem * geometry.volume * dot3(grads[left], grads[right]);
                if !contrib.is_finite() {
                    return None;
                }
                let key = if i < j { (i, j) } else { (j, i) };
                *edge_stiffness.entry(key).or_insert(0.0) += contrib;
            }
        }
    }
    if edge_stiffness.is_empty() {
        return None;
    }
    Some(
        edge_stiffness
            .into_iter()
            .map(
                |((node_i, node_j), stiffness)| NativeDrivenFrequencyResponseExchangeEdge {
                    node_i: node_i as u64,
                    node_j: node_j as u64,
                    stiffness,
                },
            )
            .collect(),
    )
}

fn tangent_basis(m: [f64; 3]) -> Option<([f64; 3], [f64; 3])> {
    let norm = dot3(m, m).sqrt();
    if !norm.is_finite() || norm <= 0.0 || (norm - 1.0).abs() > 1.0e-8 {
        return None;
    }
    let m = [m[0] / norm, m[1] / norm, m[2] / norm];
    let reference = if m[2].abs() < 0.9 {
        [0.0, 0.0, 1.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let e1 = normalize3(cross3(reference, m))?;
    let e2 = normalize3(cross3(m, e1))?;
    Some((e1, e2))
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize3(v: [f64; 3]) -> Option<[f64; 3]> {
    let norm = dot3(v, v).sqrt();
    if !norm.is_finite() || norm <= 0.0 {
        None
    } else {
        Some([v[0] / norm, v[1] / norm, v[2] / norm])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source_block<'a>(source: &'a str, start_marker: &str, end_marker: &str) -> &'a str {
        let start = source.find(start_marker).expect(start_marker);
        let rest = &source[start..];
        let end = rest.find(end_marker).expect(end_marker);
        &rest[..end]
    }

    #[test]
    fn coupled_response_observables_and_dominant_phase() {
        use fullmag_ir::{OutputIR, ResponseObservableIR::*};
        let output = |observable| [OutputIR::FrequencyResponseOutput { observable }];
        for observable in [MComplex, UComplex, ResponsePhase, ResponseAmplitude, AbsorbedPowerDensity, SusceptibilityTensor] {
            validate_coupled_driven_outputs(&output(observable), false, false).unwrap();
        }
        for (observable, name) in [(StrainComplex, "strain_complex"), (StressComplex, "stress_complex"),
                                  (ModeHybridizationIndex, "mode_hybridization_index")] {
            assert!(validate_coupled_driven_outputs(&output(observable), false, false).unwrap_err().message.contains(name));
        }
        for observable in [StrainComplex, StressComplex] {
            validate_coupled_driven_outputs(&output(observable), false, true).unwrap();
        }
        assert!(validate_coupled_driven_outputs(&output(SusceptibilityTensor), true, false).is_err());
        let peak = coupled_response_peak([[0.0, -2.0], [-4.0, 3.0], [4.0, -3.0]]).unwrap();
        assert_eq!(peak.0, 5.0);
        assert_eq!(peak.1, Some(3.0_f64.atan2(-4.0)));
        assert_eq!(peak.2, Some(1));
        assert_eq!(coupled_response_peak([[0.0, 0.0]]).unwrap(), (0.0, None, None));
        assert!(coupled_response_peak([[f64::NAN, 1.0]]).is_err());
    }

    fn test_solver_progress_metadata() -> FrequencyResponseProgressMetadata<'static> {
        FrequencyResponseProgressMetadata {
            solver_method: Some("gpu_operator_host_krylov"),
            solver_preconditioner: Some("block_jacobi"),
        }
    }

    #[test]
    fn frequency_response_solver_policy_maps_to_explicit_abi_options_without_env_mutation() {
        let prev_env = std::env::var_os("FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_VARIANT");
        let policy = fullmag_ir::FrequencyResponseSolverPolicyIR {
            method: None,
            preconditioner: Some(fullmag_ir::FrequencyResponsePreconditionerIR::BlockJacobi),
            preconditioner_workspace_bytes: None,
            rtol: Some(2.5e-6),
            max_iterations: Some(4096),
            restart_iterations: Some(256),
        };
        let opts =
            super::native_driven_response_solver_abi_options(Some(&policy), Some("hybrid_cpu_poisson"));
        assert_eq!(opts.solver_relative_tolerance, Some(2.5e-6));
        assert_eq!(opts.solver_max_iterations, Some(4096));
        assert_eq!(opts.solver_restart_iterations, Some(256));
        assert_eq!(opts.preconditioner_variant, Some(super::ABI_PRECONDITIONER_BLOCK_JACOBI));
        assert_eq!(
            opts.gpu_demag_mode,
            Some(super::ABI_GPU_DEMAG_MODE_HYBRID_CPU_POISSON)
        );
        assert_eq!(
            std::env::var_os("FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_VARIANT"),
            prev_env,
            "explicit ABI option mapping must never mutate process environment variables"
        );
    }

    #[test]
    fn frequency_response_solver_abi_options_default_to_unspecified_when_policy_has_no_overrides() {
        let none_opts = super::native_driven_response_solver_abi_options(None, None);
        assert_eq!(none_opts, super::NativeDrivenResponseSolverAbiOptions::default());

        let method_only = fullmag_ir::FrequencyResponseSolverPolicyIR {
            method: Some(fullmag_ir::FrequencyResponseSolverMethodIR::GpuSparseDirect),
            preconditioner: None,
            preconditioner_workspace_bytes: None,
            rtol: None,
            max_iterations: None,
            restart_iterations: None,
        };
        let method_opts = super::native_driven_response_solver_abi_options(Some(&method_only), None);
        assert_eq!(method_opts, super::NativeDrivenResponseSolverAbiOptions::default());
    }

    #[test]
    fn frequency_response_max_iterations_thread_override_avoids_env_mutation() {
        let baseline = native_frequency_response_max_iterations_for_progress();
        {
            let _guard = ThreadMaxIterationsGuard::apply(Some(1234));
            assert_eq!(native_frequency_response_max_iterations_for_progress(), 1234);
        }
        assert_eq!(
            native_frequency_response_max_iterations_for_progress(),
            baseline
        );
    }

    #[test]
    fn frequency_response_demag_provider_prefers_response_gpu_demag_mode_without_env_mutation() {
        let mut gpu_plan = minimal_frequency_response_plan();
        gpu_plan.requested_device = fullmag_ir::ExecutionDevice::Gpu;

        let effective = frequency_response_effective_gpu_demag_mode_from_sources(
            Some(" hybrid_cpu_poisson "),
            Some("device_hypre_poisson"),
        );
        assert_eq!(effective.as_deref(), Some("hybrid_cpu_poisson"));
        assert_eq!(
            frequency_response_demag_provider_mfem_device_with_mode(&gpu_plan, effective.as_deref()),
            "cpu"
        );

        let fallback = frequency_response_effective_gpu_demag_mode_from_sources(
            Some("   "),
            Some("device_hypre_poisson"),
        );
        assert_eq!(fallback.as_deref(), Some("device_hypre_poisson"));
        assert_eq!(
            frequency_response_demag_provider_mfem_device_with_mode(&gpu_plan, fallback.as_deref()),
            "cuda"
        );
    }

    #[test]
    fn native_frequency_response_progress_update_reports_completed_frequency_count() {
        let progress = NativeFrequencyDomainProgress {
            frequency_index: 1,
            completed_frequency_count: 2,
            total_frequency_count: 4,
            iteration_count: 17,
            frequency_hz: 2.0e9,
            residual_l2_norm: 1.0e-8,
            relative_residual_l2_norm: 2.0e-9,
            converged: true,
        };

        let update = native_frequency_response_progress_update(
            Some("mesh-gen-test".to_string()),
            progress,
            Some((1.0e9, 4.0e9)),
            3.5,
            true,
            true,
            false,
        );
        assert_eq!(
            update.fem_mesh_generation_id.as_deref(),
            Some("mesh-gen-test")
        );

        assert_eq!(update.stats.step, 2);
        assert_eq!(update.stats.max_h_eff, 3.5);
        assert_eq!(update.grid, [0, 0, 0]);
        assert!(!update.finished);
        let live_progress = update
            .stats
            .per_object_scalars
            .get("fem_frequency_response_progress")
            .expect("frequency response progress should be published for live telemetry");
        assert_eq!(live_progress["frequency_index"], 1.0);
        assert_eq!(live_progress["completed_frequency_count"], 2.0);
        assert_eq!(live_progress["total_frequency_count"], 4.0);
        assert_eq!(live_progress["iteration"], 17.0);
        assert_eq!(
            live_progress["max_iterations_for_frequency"],
            native_frequency_response_max_iterations_for_progress() as f64
        );
        assert_eq!(live_progress["current_frequency_solve_fraction"], 1.0);
        assert_eq!(live_progress["frequency_hz"], 2.0e9);
        assert_eq!(live_progress["frequency_min_hz"], 1.0e9);
        assert_eq!(live_progress["frequency_max_hz"], 4.0e9);
        assert_eq!(live_progress["relative_residual_l2_norm"], 2.0e-9);
        assert_eq!(live_progress["percent"], 50.0);
        assert_eq!(live_progress["demag_enabled"], 1.0);
        assert_eq!(live_progress["demag_periodic_airbox_k0"], 1.0);
    }

    #[test]
    fn native_frequency_response_progress_percent_advances_inside_current_solve() {
        let max_iterations = native_frequency_response_max_iterations_for_progress();
        let iteration_count = max_iterations.saturating_div(2).max(1);
        let expected_fraction = (iteration_count as f64 / max_iterations as f64).clamp(0.0, 1.0);
        let progress = NativeFrequencyDomainProgress {
            frequency_index: 0,
            completed_frequency_count: 0,
            total_frequency_count: 4,
            iteration_count,
            frequency_hz: 2.0e9,
            residual_l2_norm: 1.0e-4,
            relative_residual_l2_norm: 5.0e-1,
            converged: false,
        };

        let update = native_frequency_response_progress_update(
            Some("mesh-gen-test".to_string()),
            progress,
            Some((2.0e9, 5.0e9)),
            1.0,
            true,
            true,
            false,
        );
        assert_eq!(
            update.fem_mesh_generation_id.as_deref(),
            Some("mesh-gen-test")
        );

        let live_progress = update
            .stats
            .per_object_scalars
            .get("fem_frequency_response_progress")
            .expect("frequency response progress should be published for live telemetry");
        assert_eq!(
            live_progress["max_iterations_for_frequency"],
            max_iterations as f64
        );
        assert_eq!(
            live_progress["current_frequency_solve_fraction"],
            expected_fraction
        );
        assert_eq!(live_progress["percent"], expected_fraction * 25.0);
    }

    #[test]
    fn initial_frequency_response_progress_artifact_is_written_before_first_point() {
        let unique_suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-frequency-response-initial-progress-{}-{}",
            std::process::id(),
            unique_suffix
        ));

        write_initial_frequency_response_progress_artifact(
            &output_dir,
            &[2.0e9, 3.5e9, 5.0e9],
            Some("periodic_airbox_k0"),
            FrequencyResponseProgressMetadata::default(),
        )
        .expect("initial frequency-response progress should be written");

        let progress_path = output_dir.join("response/progress.v1.json");
        let progress: serde_json::Value = serde_json::from_slice(
            &std::fs::read(&progress_path).expect("progress artifact should exist"),
        )
        .expect("progress artifact should parse");
        assert_eq!(
            progress["schema_version"],
            "frequency_domain_sweep_progress.v1"
        );
        assert_eq!(progress["status"], "running");
        assert_eq!(progress["state"], "running");
        assert_eq!(progress["complete"], false);
        assert_eq!(progress["total_frequency_points"], 3);
        assert_eq!(progress["completed_frequency_points"], 0);
        assert_eq!(progress["written_frequency_point_artifacts"], 0);
        assert_eq!(progress["partial_artifacts_available"], false);
        assert_eq!(
            progress["latest_artifact_manifest_path"],
            serde_json::Value::Null
        );
        assert_eq!(progress["current_frequency_hz"], 2.0e9);
        assert_eq!(progress["frequency_min_hz"], 2.0e9);
        assert_eq!(progress["frequency_max_hz"], 5.0e9);
        assert_eq!(progress["demag_mode"], "periodic_airbox_k0");
        let progress_json = progress["progress_json"]
            .as_str()
            .expect("progress_json should be a string");
        let progress_json_value: serde_json::Value =
            serde_json::from_str(progress_json).expect("progress_json should parse");
        assert_eq!(progress_json_value["status"], "running");
        assert_eq!(progress_json_value["complete"], false);
        assert!(progress_json.contains("\"state\":\"running\""));
        assert!(progress_json.contains("\"current_frequency_hz\":2000000000.0"));
        assert!(progress_json.contains("\"frequency_min_hz\":2000000000.0"));
        assert!(progress_json.contains("\"frequency_max_hz\":5000000000.0"));
        assert!(progress_json.contains("\"demag_mode\":\"periodic_airbox_k0\""));

        let _ = std::fs::remove_dir_all(output_dir);
    }

    #[test]
    fn native_frequency_response_progress_artifact_records_solver_iteration() {
        let unique_suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-frequency-response-native-progress-{}-{}",
            std::process::id(),
            unique_suffix
        ));

        write_native_frequency_response_progress_artifact(
            &output_dir,
            NativeFrequencyDomainProgress {
                frequency_index: 0,
                completed_frequency_count: 0,
                total_frequency_count: 3,
                iteration_count: 2807,
                frequency_hz: 2.75e9,
                residual_l2_norm: 4.5e-6,
                relative_residual_l2_norm: 9.9e-4,
                converged: false,
            },
            Some("periodic_airbox_k0"),
            Some((2.0e9, 5.0e9)),
            test_solver_progress_metadata(),
        )
        .expect("native frequency-response progress should be written");

        let progress_path = output_dir.join("response/progress.v1.json");
        let progress: serde_json::Value = serde_json::from_slice(
            &std::fs::read(&progress_path).expect("progress artifact should exist"),
        )
        .expect("progress artifact should parse");
        assert_eq!(progress["status"], "running");
        assert_eq!(progress["state"], "solving_frequency");
        assert_eq!(progress["total_frequency_points"], 3);
        assert_eq!(progress["completed_frequency_points"], 0);
        assert_eq!(progress["written_frequency_point_artifacts"], 0);
        assert_eq!(progress["current_frequency_hz"], 2.75e9);
        assert_eq!(progress["frequency_min_hz"], 2.0e9);
        assert_eq!(progress["frequency_max_hz"], 5.0e9);
        assert_eq!(progress["native_frequency_index"], 0);
        assert_eq!(progress["native_iteration_count"], 2807);
        assert_eq!(
            progress["native_max_iterations_for_frequency"],
            native_frequency_response_max_iterations_for_progress()
        );
        assert_eq!(progress["native_residual_l2_norm"], 4.5e-6);
        assert_eq!(progress["native_relative_residual_l2_norm"], 9.9e-4);
        assert_eq!(progress["native_converged"], false);
        assert_eq!(progress["demag_mode"], "periodic_airbox_k0");
        assert_eq!(progress["solver_method"], "gpu_operator_host_krylov");
        assert_eq!(progress["solver_preconditioner"], "block_jacobi");
        let progress_json = progress["progress_json"]
            .as_str()
            .expect("progress_json should be a string");
        let progress_json_value: serde_json::Value =
            serde_json::from_str(progress_json).expect("progress_json should parse");
        assert_eq!(progress_json_value["status"], "running");
        assert_eq!(progress_json_value["complete"], false);
        assert!(progress_json.contains("\"state\":\"solving_frequency\""));
        assert!(progress_json.contains("\"demag_mode\":\"periodic_airbox_k0\""));
        assert!(progress_json.contains("\"solver_method\":\"gpu_operator_host_krylov\""));
        assert!(progress_json.contains("\"solver_preconditioner\":\"block_jacobi\""));
        assert!(progress_json.contains("\"native_iteration_count\":2807"));
        assert!(progress_json.contains("\"native_max_iterations_for_frequency\""));
        assert!(progress_json.contains("\"native_current_frequency_solve_fraction\""));
        assert!(progress_json.contains("\"native_relative_residual_l2_norm\":0.00099"));

        let _ = std::fs::remove_dir_all(output_dir);
    }

    #[test]
    fn native_frequency_response_final_progress_artifact_preserves_solver_iteration() {
        let unique_suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-frequency-response-final-native-progress-{}-{}",
            std::process::id(),
            unique_suffix
        ));
        write_native_frequency_response_progress_artifact(
            &output_dir,
            NativeFrequencyDomainProgress {
                frequency_index: 0,
                completed_frequency_count: 0,
                total_frequency_count: 1,
                iteration_count: 8,
                frequency_hz: 2.75e9,
                residual_l2_norm: 1.25e-5,
                relative_residual_l2_norm: 0.967,
                converged: false,
            },
            Some("periodic_airbox_k0"),
            Some((2.0e9, 5.0e9)),
            test_solver_progress_metadata(),
        )
        .expect("live running progress should be written");
        let native_manifest_path = output_dir
            .join("frequency_domain/manifest.v1.json")
            .to_string_lossy()
            .into_owned();

        preserve_native_frequency_response_progress_artifact(
            &output_dir,
            NativeFrequencyDomainProgress {
                frequency_index: 0,
                completed_frequency_count: 0,
                total_frequency_count: 1,
                iteration_count: 8,
                frequency_hz: 2.75e9,
                residual_l2_norm: 1.25e-5,
                relative_residual_l2_norm: 0.967,
                converged: false,
            },
            None,
            Some((2.0e9, 5.0e9)),
            NativeFrequencyDomainStatus::SolveError,
            0,
            Some(native_manifest_path.as_str()),
            test_solver_progress_metadata(),
        )
        .expect("native frequency-response progress should be preserved");

        let progress: serde_json::Value = serde_json::from_slice(
            &std::fs::read(output_dir.join("response/progress.v1.json"))
                .expect("progress artifact should exist"),
        )
        .expect("progress artifact should parse");
        assert_eq!(progress["status"], "solve_error");
        assert_eq!(progress["state"], "solve_error");
        assert_eq!(progress["complete"], false);
        assert_eq!(
            progress["latest_artifact_manifest_path"],
            "frequency_domain/manifest.v1.json"
        );
        assert_eq!(progress["partial_artifacts_available"], true);
        assert_eq!(progress["demag_mode"], "periodic_airbox_k0");
        assert_eq!(progress["frequency_min_hz"], 2.0e9);
        assert_eq!(progress["frequency_max_hz"], 5.0e9);
        assert_eq!(progress["native_frequency_index"], 0);
        assert_eq!(progress["native_iteration_count"], 8);
        assert_eq!(progress["native_residual_l2_norm"], 1.25e-5);
        assert_eq!(progress["native_relative_residual_l2_norm"], 0.967);
        assert_eq!(progress["native_converged"], false);
        let progress_json = progress["progress_json"]
            .as_str()
            .expect("progress_json should be a string");
        assert!(progress_json.contains("\"status\":\"solve_error\""));
        assert!(progress_json.contains("\"state\":\"solve_error\""));
        assert!(progress_json.contains("\"complete\":false"));
        assert!(progress_json.contains("\"demag_mode\":\"periodic_airbox_k0\""));
        assert!(progress_json.contains("\"partial_artifacts_available\":true"));
        assert!(progress_json.contains("\"native_iteration_count\":8"));
        assert!(progress_json.contains("\"native_relative_residual_l2_norm\":0.967"));

        let _ = std::fs::remove_dir_all(output_dir);
    }

    #[test]
    fn native_frequency_response_final_progress_patches_manifest_and_written_count() {
        let unique_suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-frequency-response-final-native-progress-manifest-{}-{}",
            std::process::id(),
            unique_suffix
        ));

        write_native_frequency_response_progress_artifact(
            &output_dir,
            NativeFrequencyDomainProgress {
                frequency_index: 0,
                completed_frequency_count: 1,
                total_frequency_count: 2,
                iteration_count: 13,
                frequency_hz: 2.5e9,
                residual_l2_norm: 2.0e-6,
                relative_residual_l2_norm: 8.0e-4,
                converged: true,
            },
            None,
            Some((2.0e9, 3.0e9)),
            FrequencyResponseProgressMetadata::default(),
        )
        .expect("native live progress should be written");

        preserve_native_frequency_response_progress_artifact(
            &output_dir,
            NativeFrequencyDomainProgress {
                frequency_index: 0,
                completed_frequency_count: 1,
                total_frequency_count: 2,
                iteration_count: 13,
                frequency_hz: 2.5e9,
                residual_l2_norm: 2.0e-6,
                relative_residual_l2_norm: 8.0e-4,
                converged: true,
            },
            None,
            Some((2.0e9, 3.0e9)),
            NativeFrequencyDomainStatus::Ok,
            2,
            Some("frequency_domain/manifest.v1.json"),
            FrequencyResponseProgressMetadata::default(),
        )
        .expect("native final progress should patch manifest and point artifact count");

        let progress: serde_json::Value = serde_json::from_slice(
            &std::fs::read(output_dir.join("response/progress.v1.json"))
                .expect("progress artifact should exist"),
        )
        .expect("progress artifact should parse");
        assert_eq!(progress["status"], "ready");
        assert_eq!(progress["state"], "completed");
        assert_eq!(progress["complete"], true);
        assert_eq!(progress["completed_frequency_points"], 2);
        assert_eq!(progress["written_frequency_point_artifacts"], 2);
        assert_eq!(progress["partial_artifacts_available"], true);
        assert_eq!(
            progress["latest_artifact_manifest_path"],
            "frequency_domain/manifest.v1.json"
        );
        let progress_json = progress["progress_json"]
            .as_str()
            .expect("progress_json should be a string");
        assert!(progress_json.contains("\"status\":\"ready\""));
        assert!(progress_json.contains("\"state\":\"completed\""));
        assert!(progress_json.contains("\"complete\":true"));
        assert!(progress_json.contains("\"completed_frequency_points\":2"));
        assert!(progress_json.contains("\"written_frequency_point_artifacts\":2"));
        assert!(progress_json.contains("\"partial_artifacts_available\":true"));
        assert!(progress_json
            .contains("\"latest_artifact_manifest_path\":\"frequency_domain/manifest.v1.json\""));

        let _ = std::fs::remove_dir_all(output_dir);
    }

    fn m5_equilibrium_provenance_fixture() -> fullmag_ir::FemFrequencyDomainEquilibriumProvenanceIR
    {
        fullmag_ir::FemFrequencyDomainEquilibriumProvenanceIR {
            schema_version: "fem_frequency_domain_equilibrium_provenance.v1".to_string(),
            acceptance_gate: "M5_static_pbc_demag_equilibrium".to_string(),
            accepted: true,
            source_kind: "m5_static_pbc_demag_equilibrium".to_string(),
            source_artifact_root:
                ".fullmag/reports/fem-static-pbc-demag-equilibrium-runtime/artifacts".to_string(),
            equilibrium_field_path: "m_final.json".to_string(),
            seam_diagnostics_path: "diagnostics/fem_static_pbc_demag_seams.v1.json".to_string(),
            z_padding_report_path: "reports/z_padding_validation.v1.json".to_string(),
            supercell_report_path: "reports/supercell_validation.v1.json".to_string(),
            magnetostatic_bc: "periodic_airbox_k0".to_string(),
            pbc_axes: vec!["x".to_string(), "y".to_string()],
        }
    }

    #[test]
    fn frequency_response_manifest_does_not_mask_native_failures() {
        let dir = tempfile::tempdir().unwrap();
        let provenance = m5_equilibrium_provenance_fixture();
        for status in [
            NativeFrequencyDomainStatus::ValidationError,
            NativeFrequencyDomainStatus::OperatorError,
            NativeFrequencyDomainStatus::SolveError,
            NativeFrequencyDomainStatus::ArtifactError,
            NativeFrequencyDomainStatus::Unavailable,
        ] {
            patch_frequency_response_manifest_equilibrium_provenance(
                dir.path(), status, Some(&provenance),
            ).unwrap();
        }
        let missing = patch_frequency_response_manifest_equilibrium_provenance(
            dir.path(), NativeFrequencyDomainStatus::Ok, Some(&provenance),
        ).unwrap_err();
        assert_eq!(missing.kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn frequency_response_manifest_preserves_m5_equilibrium_provenance() {
        let unique_suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-frequency-response-m5-provenance-{}-{}",
            std::process::id(),
            unique_suffix
        ));
        let manifest_dir = output_dir.join("frequency_domain");
        std::fs::create_dir_all(&manifest_dir).expect("manifest dir should be created");
        std::fs::write(
            manifest_dir.join("manifest.v1.json"),
            br#"{"schema_version":"frequency_domain_manifest.v1","study_product":"driven_response"}"#,
        )
        .expect("manifest should be written");

        patch_frequency_response_manifest_equilibrium_provenance(
            &output_dir,
            NativeFrequencyDomainStatus::Ok,
            Some(&m5_equilibrium_provenance_fixture()),
        )
        .expect("M5 equilibrium provenance should patch manifest");

        let manifest: serde_json::Value = serde_json::from_slice(
            &std::fs::read(output_dir.join("frequency_domain/manifest.v1.json"))
                .expect("manifest should exist"),
        )
        .expect("manifest should parse");
        let provenance = &manifest["equilibrium_provenance"];
        assert_eq!(
            provenance["schema_version"],
            "fem_frequency_domain_equilibrium_provenance.v1"
        );
        assert_eq!(
            provenance["acceptance_gate"],
            "M5_static_pbc_demag_equilibrium"
        );
        assert_eq!(provenance["accepted"], true);
        assert_eq!(provenance["source_kind"], "m5_static_pbc_demag_equilibrium");
        assert_eq!(provenance["magnetostatic_bc"], "periodic_airbox_k0");
        assert_eq!(provenance["pbc_axes"][0], "x");
        assert_eq!(provenance["pbc_axes"][1], "y");

        let _ = std::fs::remove_dir_all(output_dir);
    }

    #[test]
    fn interrupted_frequency_response_progress_artifact_preserves_pre_first_point_cancel() {
        let unique_suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-frequency-response-interrupted-progress-{}-{}",
            std::process::id(),
            unique_suffix
        ));

        write_initial_frequency_response_progress_artifact(
            &output_dir,
            &[2.0e9, 3.0e9, 4.0e9, 5.0e9, 6.0e9],
            Some("periodic_airbox_k0"),
            FrequencyResponseProgressMetadata::default(),
        )
        .expect("initial frequency-response progress should be written");
        preserve_interrupted_frequency_response_progress_artifact_if_needed(
            &output_dir,
            &[2.0e9, 3.0e9, 4.0e9, 5.0e9, 6.0e9],
            Some("periodic_airbox_k0"),
            NativeFrequencyDomainStatus::Interrupted,
            FrequencyResponseProgressMetadata::default(),
        )
        .expect("interrupted frequency-response progress should be preserved");

        let progress_path = output_dir.join("response/progress.v1.json");
        let progress: serde_json::Value = serde_json::from_slice(
            &std::fs::read(&progress_path).expect("progress artifact should exist"),
        )
        .expect("progress artifact should parse");
        assert_eq!(
            progress["schema_version"],
            "frequency_domain_sweep_progress.v1"
        );
        assert_eq!(progress["status"], "interrupted");
        assert_eq!(progress["state"], "interrupted");
        assert_eq!(progress["complete"], false);
        assert_eq!(progress["total_frequency_points"], 5);
        assert_eq!(progress["completed_frequency_points"], 0);
        assert_eq!(progress["written_frequency_point_artifacts"], 0);
        assert_eq!(progress["partial_artifacts_available"], false);
        assert_eq!(
            progress["latest_artifact_manifest_path"],
            serde_json::Value::Null
        );
        assert_eq!(progress["current_frequency_hz"], 2.0e9);
        assert_eq!(progress["frequency_min_hz"], 2.0e9);
        assert_eq!(progress["frequency_max_hz"], 6.0e9);
        assert_eq!(progress["demag_mode"], "periodic_airbox_k0");
        let progress_json = progress["progress_json"]
            .as_str()
            .expect("progress_json should be a string");
        assert!(progress_json.contains("\"state\":\"interrupted\""));
        assert!(progress_json.contains("\"current_frequency_hz\":2000000000.0"));
        assert!(progress_json.contains("\"frequency_min_hz\":2000000000.0"));
        assert!(progress_json.contains("\"frequency_max_hz\":6000000000.0"));
        assert!(progress_json.contains("\"demag_mode\":\"periodic_airbox_k0\""));

        let _ = std::fs::remove_dir_all(output_dir);
    }

    #[test]
    fn interrupted_frequency_response_progress_artifact_keeps_native_manifest_progress() {
        let unique_suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-frequency-response-interrupted-manifest-progress-{}-{}",
            std::process::id(),
            unique_suffix
        ));
        let response_dir = output_dir.join("response");
        let manifest_dir = output_dir.join("frequency_domain");
        std::fs::create_dir_all(&response_dir).expect("response dir should be created");
        std::fs::create_dir_all(&manifest_dir).expect("manifest dir should be created");
        std::fs::write(
            manifest_dir.join("manifest.v1.json"),
            br#"{"schema_version":"frequency_domain_manifest.v1","status":"interrupted"}"#,
        )
        .expect("manifest should be written");
        std::fs::write(
            response_dir.join("progress.v1.json"),
            br#"{"schema_version":"frequency_domain_sweep_progress.v1","status":"interrupted","state":"cancel_requested","complete":false,"total_frequency_points":5,"completed_frequency_points":1,"written_frequency_point_artifacts":1,"current_frequency_hz":3000000000.0,"partial_artifacts_available":true,"latest_artifact_manifest_path":"frequency_domain/manifest.v1.json","progress_json":"{\"state\":\"cancel_requested\"}"}"#,
        )
        .expect("progress should be written");

        preserve_interrupted_frequency_response_progress_artifact_if_needed(
            &output_dir,
            &[1.0e9, 2.0e9, 3.0e9, 4.0e9, 5.0e9],
            None,
            NativeFrequencyDomainStatus::Interrupted,
            FrequencyResponseProgressMetadata::default(),
        )
        .expect("interrupted frequency-response progress should be preserved");

        let progress: serde_json::Value = serde_json::from_slice(
            &std::fs::read(response_dir.join("progress.v1.json"))
                .expect("progress artifact should exist"),
        )
        .expect("progress artifact should parse");
        assert_eq!(progress["state"], "cancel_requested");
        assert_eq!(progress["completed_frequency_points"], 1);
        assert_eq!(progress["written_frequency_point_artifacts"], 1);
        assert_eq!(progress["current_frequency_hz"], 3_000_000_000.0);
        assert_eq!(
            progress["latest_artifact_manifest_path"],
            "frequency_domain/manifest.v1.json"
        );

        let _ = std::fs::remove_dir_all(output_dir);
    }

    #[test]
    fn mapped_poisson_counter_requires_verified_operator_and_native_measurement() {
        let mut point = serde_json::json!({"moment_residual": {
            "schema_version": "fullmag.fem.frequency_response_moment_residual.v1",
            "dynamic_demag_apply_count": 16,
        }});
        let mut preflight = serde_json::json!({});
        assert!(!super::qualify_poisson_apply_count(&mut point, Some(&preflight)));
        preflight["mapped_equilibrium"] = serde_json::json!({"demag_realization": "fredkin_koehler"});
        assert!(!super::qualify_poisson_apply_count(&mut point, Some(&preflight)));
        assert!(point["moment_residual"].get("dynamic_poisson_apply_count").is_none());
        preflight["mapped_equilibrium"]["demag_realization"] = serde_json::json!("poisson_dirichlet");
        let mut legacy = serde_json::json!({"operator_apply_count": 19});
        assert!(!super::qualify_poisson_apply_count(&mut legacy, Some(&preflight)));
        assert!(super::qualify_poisson_apply_count(&mut point, Some(&preflight)));
        assert_eq!(point["moment_residual"]["dynamic_poisson_apply_count"], 16);
        assert!(legacy.get("moment_residual").is_none());
    }

    #[test]
    fn frequency_response_solver_diagnostics_patch_records_residual_consistency_and_demag_policy() {
        let unique_suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-frequency-response-solver-diagnostics-{}-{}",
            std::process::id(),
            unique_suffix
        ));
        let diagnostics_dir = output_dir.join("response/diagnostics");
        std::fs::create_dir_all(&diagnostics_dir).expect("diagnostics dir should be created");
        let point_dir = output_dir.join("response/frequency_points");
        std::fs::create_dir_all(&point_dir).expect("point dir should be created");
        std::fs::create_dir_all(output_dir.join("frequency_domain"))
            .expect("manifest dir should be created");
        std::fs::write(
            diagnostics_dir.join("solver.v1.json"),
            r#"{"status":"ready","last_tracked_relative_residual_l2_norm":0.83,"last_recomputed_relative_residual_l2_norm":1.09}"#,
        )
        .expect("diagnostics should be written");
        std::fs::write(
            output_dir.join("frequency_domain/manifest.v1.json"),
            r#"{"diagnostics":{"status":"ready","last_tracked_relative_residual_l2_norm":0.95,"last_recomputed_relative_residual_l2_norm":0.951}}"#,
        )
        .expect("manifest should be written");
        std::fs::write(
            point_dir.join("frequency_0000.json"),
            r#"{"schema_version":"frequency_response_point.v1","frequency_index":0,"m_complex":[[-1.0004040108895327e-10,2.7451188554889786e-10]],"response_amplitude":1.0,"relative_residual_l2_norm":1e-4,"demag_contribution":{"status":"solved"}}"#,
        )
        .expect("point artifact should be written");
        std::fs::write(
            output_dir.join("response/magnetic_response_sweep.v2.json"),
            r#"{"schema_version":"magnetic_response_sweep.v2","points":[{"frequency_index":0,"frequency_point_artifact_path":"response/frequency_points/frequency_0000.json","m_complex":[[-1.0004040108895327e-10,2.745118855488979e-10]],"response_amplitude":1.0,"relative_residual_l2_norm":1e-4}]}"#,
        )
        .expect("sweep should be written");
        let policy = fullmag_ir::FemLinearSolverPolicy {
            solver: "pcg".to_string(),
            preconditioner: "hypre_boomeramg".to_string(),
            rtol: 2.5e-5,
            atol: None,
            max_iterations: 700,
            print_level: 0,
            gpu_strategy: "auto".to_string(),
            newton_workspace_bytes: None,
        };

        let input_preflight = serde_json::json!({
            "schema_version": "frequency_response_input_preflight.v1",
            "status": "ok",
            "full_node_count": 3,
            "periodic_mesh_certificate": {
                "schema_version": "periodic_mesh_certificate.v5",
                "artifact_role": "frequency_response_input_preflight_candidate",
                "magnetic_pair_count": 1,
                "airbox_pair_count": 1,
                "magnetic_pair_map_sha256": "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                "airbox_pair_map_sha256": "sha256:abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789",
                "pair_map_hash_canonicalization": "periodic_mesh_certificate_pair_map.v1",
                "tangent_frame_transfer_required": true,
                "tangent_frame_transfer_artifact_status": "pending_native_certificate_consumption"
            },
        });

        patch_frequency_response_solver_diagnostics(
            &output_dir,
            Some(&policy),
            Some(&input_preflight),
            Some("gpu_operator_host_krylov"),
            Some("gpu_operator_host_krylov"),
        )
        .expect("solver diagnostics should be patched");

        let diagnostics: serde_json::Value = serde_json::from_slice(
            &std::fs::read(diagnostics_dir.join("solver.v1.json"))
                .expect("diagnostics should exist"),
        )
        .expect("diagnostics should parse");
        assert_eq!(diagnostics["residual_consistency_status"], "degraded");
        assert_eq!(
            diagnostics["residual_consistency_relative_gap_threshold"],
            0.10
        );
        assert_eq!(diagnostics["demag_solver_relative_tolerance"], 2.5e-5);
        assert_eq!(diagnostics["demag_solver_max_iterations"], 700);
        assert_eq!(
            diagnostics["frequency_response_demag_solver_policy_effective"]["relative_tolerance"],
            2.5e-5
        );
        assert_eq!(
            diagnostics["input_preflight"]["schema_version"],
            "frequency_response_input_preflight.v1"
        );
        assert_eq!(diagnostics["input_preflight"]["full_node_count"], 3);
        assert_eq!(
            diagnostics["requested_solver_method"],
            "gpu_operator_host_krylov"
        );
        assert_eq!(
            diagnostics["resolved_solver_method"],
            "gpu_operator_host_krylov"
        );

        let manifest: serde_json::Value = serde_json::from_slice(
            &std::fs::read(output_dir.join("frequency_domain/manifest.v1.json"))
                .expect("manifest should exist"),
        )
        .expect("manifest should parse");
        assert_eq!(manifest["diagnostics"]["residual_consistency_status"], "ok");
        assert_eq!(
            manifest["diagnostics"]["frequency_response_demag_solver_policy_effective"]
                ["max_iterations"],
            700
        );
        assert_eq!(
            manifest["diagnostics"]["input_preflight"]["schema_version"],
            "frequency_response_input_preflight.v1"
        );
        assert_eq!(
            manifest["diagnostics"]["requested_solver_method"],
            "gpu_operator_host_krylov"
        );
        let sweep: serde_json::Value = serde_json::from_slice(
            &std::fs::read(output_dir.join("response/magnetic_response_sweep.v2.json"))
                .expect("sweep should exist"),
        )
        .expect("sweep should parse");
        let point: serde_json::Value = serde_json::from_slice(
            &std::fs::read(point_dir.join("frequency_0000.json"))
                .expect("point artifact should exist"),
        )
        .expect("point should parse");
        assert_eq!(point["resolved_solver_method"], "gpu_operator_host_krylov");
        assert_eq!(
            point["demag_contribution"]["input_preflight"]["periodic_mesh_certificate"]
                ["magnetic_pair_map_sha256"],
            "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
        );
        assert_eq!(sweep["points"][0]["m_complex"], point["m_complex"]);

        let _ = std::fs::remove_dir_all(output_dir);
    }

    #[test]
    fn periodic_airbox_response_wires_native_backend_demag_tangent_provider_source_contract() {
        let source = include_str!("frequency_response.rs");
        assert!(
            source.contains("struct NativeBackendDemagTangentProvider"),
            "PeriodicAirboxK0 runner path must allocate a native backend demag tangent provider"
        );
        assert!(
            source.contains("unsafe extern \"C\" fn apply_native_backend_demag_tangent"),
            "PeriodicAirboxK0 runner path must expose a C ABI demag tangent callback"
        );
        let request_block = source_block(
            source,
            "mfem_operator_problem: Some(NativeDrivenFrequencyResponseMfemOperatorProblem",
            "demag_tangent_matrix_row_major:",
        );
        assert!(
            request_block.contains("demag_tangent_provider_callback"),
            "MFEM operator payload must pass the native backend demag tangent callback"
        );
        assert!(
            request_block.contains("demag_tangent_provider_with_potential_callback"),
            "MFEM operator payload must pass the native backend demag tangent-with-potential callback for provider phi diagnostics"
        );
        assert!(
            request_block.contains("demag_tangent_provider_user_data"),
            "MFEM operator payload must pass demag tangent provider user data"
        );
    }

    #[test]
    fn periodic_airbox_response_does_not_hardcode_absent_coupled_block_source_contract() {
        let source = include_str!("frequency_response.rs");
        let request_block = source_block(
            source,
            "let native_result =",
            "tiny_validation_problem: None",
        );
        assert!(
            source.contains(
                "let periodic_airbox_coupled_block_problem = periodic_airbox_coupled_block_problem(&payload);"
            ),
            "PeriodicAirboxK0 request must compute an explicit coupled-block provider decision"
        );
        assert!(
            request_block.contains("periodic_airbox_coupled_block_problem,"),
            "PeriodicAirboxK0 request must pass the explicit coupled-block provider decision instead of hard-coding None"
        );
    }

    #[test]
    fn periodic_airbox_coupled_block_disables_magnetic_only_demag_provider_source_contract() {
        let source = include_str!("frequency_response.rs");
        let provider_block = source_block(
            source,
            "let periodic_airbox_coupled_block_problem = periodic_airbox_coupled_block_problem(&payload);",
            "let operator_diagnostics_json",
        );
        assert!(
            provider_block.contains("payload.requires_native_backend_demag_tangent_provider")
                && provider_block.contains("&& periodic_airbox_coupled_block_problem.is_none()"),
            "When a real coupled-block provider is available, the runner must not also attach the magnetic-only demag tangent provider"
        );
        let request_block = source_block(
            source,
            "let native_result =",
            "tiny_validation_problem: None",
        );
        assert!(
            request_block.contains("periodic_airbox_coupled_block_problem,"),
            "The native request must consume the precomputed coupled-block provider decision"
        );
    }

    #[test]
    fn periodic_airbox_demag_provider_preserves_frequency_response_demag_solver_policy_source_contract(
    ) {
        let source = include_str!("frequency_response.rs");
        let backend_plan_block = source_block(
            source,
            "fn frequency_response_demag_backend_plan",
            "thermal_seed_config:",
        );
        assert!(
            backend_plan_block.contains("demag_solver_policy: frequency_response_demag_solver_policy("),
            "PeriodicAirboxK0 demag tangent provider must reuse the frequency-response FEM demag solver policy through the response override helper"
        );
    }

    #[test]
    fn native_frequency_response_progress_callback_is_registered_without_live_step_sink_source_contract(
    ) {
        let source = include_str!("frequency_response.rs");
        let progress_block = source_block(
            source,
            "let progress_callback = |progress: NativeFrequencyDomainProgress|",
            "let floquet_periodic_pairs = payload",
        );
        assert!(
            progress_block.contains(
                "write_native_frequency_response_progress_artifact(\n            output_dir,"
            ),
            "native progress callback must persist solver iteration and demag telemetry"
        );
        assert!(
            progress_block.contains("Some(&progress_callback)"),
            "native progress callback must be registered even without a live StepUpdate sink"
        );
        assert!(
            !progress_block.contains("if live_progress_sink.borrow().is_some()"),
            "native progress callback must not depend on the frontend live progress sink"
        );
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn periodic_airbox_demag_provider_backend_plan_keeps_exchange_for_periodic_metadata() {
        let plan = qualified_periodic_airbox_frequency_response_plan();
        let backend_plan = super::frequency_response_demag_backend_plan(&plan);

        assert!(
            backend_plan.enable_exchange,
            "native FEM backend validates periodic_node_pairs only when exchange is enabled"
        );
        assert!(!backend_plan.mesh.periodic_node_pairs.is_empty());
    }

    #[test]
    fn periodic_airbox_demag_provider_backend_plan_uses_requested_mfem_device() {
        let plan = qualified_periodic_airbox_frequency_response_plan();
        let backend_plan =
            super::frequency_response_demag_backend_plan_with_overrides(&plan, None, None, None);

        assert_eq!(backend_plan.mfem_device_string.as_deref(), Some("cpu"));
        assert_eq!(backend_plan.air_box_config, plan.air_box_config);

        let mut gpu_plan = qualified_periodic_airbox_frequency_response_plan();
        gpu_plan.requested_device = fullmag_ir::ExecutionDevice::Gpu;
        gpu_plan.air_box_config = Some(fullmag_ir::AirBoxConfigIR {
            factor: 4.0,
            grading: 1.5,
            boundary_marker: 99,
            bc_kind: Some("robin".to_string()),
            robin_beta_mode: Some("dipole".to_string()),
            robin_beta_factor: None,
            shape: Some("bbox".to_string()),
            factor_source: Some("study_universe".to_string()),
            boundary_marker_source: Some("mesh_marker_99".to_string()),
        });
        let gpu_backend_plan =
            super::frequency_response_demag_backend_plan_with_overrides(&gpu_plan, None, None, None);

        assert_eq!(gpu_backend_plan.mfem_device_string.as_deref(), Some("cuda"));
        assert_eq!(gpu_backend_plan.air_box_config, gpu_plan.air_box_config);
    }

    #[test]
    fn periodic_airbox_demag_provider_backend_plan_uses_cpu_for_hybrid_gpu_demag_mode() {
        let mut plan = qualified_periodic_airbox_frequency_response_plan();
        plan.requested_device = fullmag_ir::ExecutionDevice::Gpu;
        let effective_mode = super::frequency_response_effective_gpu_demag_mode_from_sources(
            Some(""),
            Some("hybrid_cpu_poisson"),
        );

        let backend_plan = super::frequency_response_demag_backend_plan_with_overrides(
            &plan,
            effective_mode.as_deref(),
            None,
            None,
        );

        assert_eq!(backend_plan.mfem_device_string.as_deref(), Some("cpu"));
    }

    #[test]
    fn periodic_airbox_demag_provider_backend_plan_uses_default_response_demag_policy() {
        let mut plan = qualified_periodic_airbox_frequency_response_plan();
        plan.demag_solver_policy = None;

        let backend_plan =
            super::frequency_response_demag_backend_plan_with_overrides(&plan, None, None, None);
        let policy = backend_plan
            .demag_solver_policy
            .expect("frequency response demag provider should carry default solver policy");

        assert_eq!(policy.solver, "CG");
        assert_eq!(policy.preconditioner, "AMG");
        assert_eq!(policy.rtol, 1.0e-10);
        assert_eq!(policy.max_iterations, 2000);

        // The diagnostics must name the tolerance and limit of this backend.
        let mut reported = serde_json::json!({"demag_operator_mode": "test"});
        assert!(super::patch_demag_solver_policy_fields(&mut reported, &policy));
        assert_eq!(reported["demag_solver_relative_tolerance"], 1.0e-10);
        assert_eq!(reported["demag_solver_max_iterations"], 2000);
        assert_eq!(
            reported["frequency_response_demag_solver_policy_effective"]["relative_tolerance"],
            1.0e-10
        );
    }

    #[test]
    fn periodic_airbox_demag_provider_backend_plan_applies_response_demag_overrides() {
        let mut plan = qualified_periodic_airbox_frequency_response_plan();
        plan.demag_solver_policy = Some(fullmag_ir::FemLinearSolverPolicy {
            solver: "CG".to_string(),
            preconditioner: "AMG".to_string(),
            rtol: 1.0e-4,
            atol: None,
            max_iterations: 1000,
            print_level: 0,
            gpu_strategy: "auto".to_string(),
            newton_workspace_bytes: None,
        });

        let backend_plan = super::frequency_response_demag_backend_plan_with_overrides(
            &plan,
            None,
            Some(2.5e-7),
            Some(1700),
        );
        let policy = backend_plan
            .demag_solver_policy
            .expect("frequency response demag provider should carry solver policy");

        assert_eq!(policy.solver, "CG");
        assert_eq!(policy.preconditioner, "AMG");
        assert_eq!(policy.rtol, 2.5e-7);
        assert_eq!(policy.max_iterations, 1700);
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn periodic_airbox_payload_filters_magnetic_pairs_from_shared_domain_pairs() {
        let mut plan = qualified_periodic_airbox_frequency_response_plan();
        plan.mesh.nodes.push([2.0, 0.0, 0.0]);
        plan.mesh.nodes.push([3.0, 0.0, 0.0]);
        plan.equilibrium_magnetization.push([0.0, 0.0, 0.0]);
        plan.equilibrium_magnetization.push([0.0, 0.0, 0.0]);
        plan.mesh
            .periodic_node_pairs
            .push(fullmag_ir::MeshPeriodicNodePairIR {
                pair_id: "x_faces".to_string(),
                node_a: 3,
                node_b: 4,
            });

        let payload = super::build_native_production_cpu_payload(&plan)
            .expect("shared-domain airbox pairs must not disable native production payload");

        assert_eq!(payload.static_periodic_node_pairs.len(), 2);
        assert_eq!(
            payload
                .periodic_airbox_magnetostatic_periodic_node_pairs
                .len(),
            3
        );
        assert!(payload
            .static_periodic_node_pairs
            .iter()
            .all(|pair| pair.node_a < 3 && pair.node_b < 3));
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn periodic_airbox_input_preflight_records_compaction_and_airbox_pair_quality() {
        let mut plan = qualified_periodic_airbox_frequency_response_plan();
        plan.mesh.nodes.push([2.0, 0.0, 0.0]);
        plan.mesh.nodes.push([3.0, 0.0, 0.0]);
        plan.equilibrium_magnetization.push([0.0, 0.0, 0.0]);
        plan.equilibrium_magnetization.push([0.0, 0.0, 0.0]);
        plan.mesh
            .periodic_node_pairs
            .push(fullmag_ir::MeshPeriodicNodePairIR {
                pair_id: "x_faces".to_string(),
                node_a: 3,
                node_b: 4,
            });
        plan.object_segments = vec![
            fullmag_ir::FemObjectSegmentIR {
                object_id: "magnetic".to_string(),
                geometry_id: None,
                node_start: 0,
                node_count: 3,
                element_start: 0,
                element_count: 0,
                boundary_face_start: 0,
                boundary_face_count: 0,
            },
            fullmag_ir::FemObjectSegmentIR {
                object_id: "__air__".to_string(),
                geometry_id: None,
                node_start: 3,
                node_count: 2,
                element_start: 0,
                element_count: 0,
                boundary_face_start: 0,
                boundary_face_count: 0,
            },
        ];

        let diagnostics = super::frequency_response_input_preflight_diagnostics(&plan)
            .expect("periodic-airbox input preflight should build");

        assert_eq!(
            diagnostics["schema_version"],
            "frequency_response_input_preflight.v1"
        );
        assert_eq!(diagnostics["status"], "ok");
        assert_eq!(diagnostics["full_node_count"], 5);
        assert_eq!(diagnostics["equilibrium_vector_count"], 5);
        assert_eq!(diagnostics["magnetic_node_count"], 3);
        assert_eq!(diagnostics["expected_magnetic_node_count"], 3);
        assert_eq!(
            diagnostics["expected_magnetic_nodes_missing_from_dynamic_slice_count"],
            0
        );
        assert_eq!(diagnostics["airbox_or_zero_m_node_count"], 2);
        assert_eq!(diagnostics["periodic_selected_node_pair_count"], 3);
        assert_eq!(diagnostics["periodic_retained_magnetic_pair_count"], 2);
        assert_eq!(
            diagnostics["periodic_dropped_pair_count_after_magnetic_compaction"],
            1
        );
        assert_eq!(
            diagnostics["periodic_dropped_expected_magnetic_pair_count_after_magnetic_compaction"],
            0
        );
        assert_eq!(
            diagnostics["periodic_dropped_nonmagnetic_pair_count_after_magnetic_compaction"],
            1
        );
        assert_eq!(diagnostics["periodic_airbox_delta_phi_node_pair_count"], 3);
        assert_eq!(diagnostics["periodic_airbox_delta_m_tangent_dof_count"], 6);
        assert_eq!(diagnostics["periodic_airbox_delta_phi_dof_count"], 5);
        assert_eq!(
            diagnostics["periodic_mesh_certificate"]["schema_version"],
            "periodic_mesh_certificate.v5"
        );
        assert_eq!(
            diagnostics["periodic_mesh_certificate"]["artifact_role"],
            "frequency_response_input_preflight_candidate"
        );
        assert_eq!(
            diagnostics["periodic_mesh_certificate"]["magnetic_pair_count"],
            2
        );
        assert_eq!(
            diagnostics["periodic_mesh_certificate"]["airbox_pair_count"],
            3
        );
        assert_eq!(
            diagnostics["periodic_mesh_certificate"]["magnetic_pair_map_sha256"]
                .as_str()
                .map(|value| value.starts_with("sha256:") && value.len() == 71),
            Some(true)
        );
        assert_eq!(
            diagnostics["periodic_mesh_certificate"]["airbox_pair_map_sha256"]
                .as_str()
                .map(|value| value.starts_with("sha256:") && value.len() == 71),
            Some(true)
        );
        assert_eq!(
            diagnostics["periodic_mesh_certificate"]["tangent_frame_transfer_required"],
            true
        );
        assert_eq!(
            diagnostics["periodic_mesh_certificate"]["tangent_frame_transfer_block_count"],
            2
        );
        assert_eq!(
            diagnostics["periodic_mesh_certificate"]
                ["tangent_frame_transfer_blocks_row_major_2x2_sha256"]
                .as_str()
                .map(|value| value.starts_with("sha256:") && value.len() == 71),
            Some(true)
        );
        assert_eq!(
            diagnostics["checks"]["equilibrium_count_matches_mesh"],
            true
        );
        assert_eq!(
            diagnostics["checks"]["periodic_airbox_delta_phi_pairs_present"],
            true
        );
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn periodic_airbox_input_preflight_flags_zeroed_expected_magnetic_node() {
        let mut plan = qualified_periodic_airbox_frequency_response_plan();
        plan.object_segments = vec![fullmag_ir::FemObjectSegmentIR {
            object_id: "magnetic".to_string(),
            geometry_id: None,
            node_start: 0,
            node_count: 3,
            element_start: 0,
            element_count: 0,
            boundary_face_start: 0,
            boundary_face_count: 0,
        }];
        plan.equilibrium_magnetization[1] = [0.0, 0.0, 0.0];

        let diagnostics = super::frequency_response_input_preflight_diagnostics(&plan)
            .expect("periodic-airbox input preflight should build");

        assert_eq!(diagnostics["status"], "failed");
        assert_eq!(diagnostics["expected_magnetic_node_count"], 3);
        assert_eq!(
            diagnostics["expected_magnetic_nodes_missing_from_dynamic_slice_count"],
            1
        );
        assert_eq!(
            diagnostics["checks"]["expected_magnetic_nodes_preserved_in_dynamic_slice"],
            false
        );
        assert!(diagnostics["issues"].as_array().is_some_and(|issues| issues
            .iter()
            .any(|issue| issue == "expected_magnetic_nodes_missing_from_dynamic_slice")));
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn periodic_airbox_payload_compacts_magnetic_dofs_when_airbox_nodes_have_zero_m() {
        let mut plan = qualified_periodic_airbox_frequency_response_plan();
        plan.enable_exchange = true;
        plan.mesh.nodes.push([0.0, 0.0, 1.0]);
        plan.mesh.nodes.push([2.0, 1.0, 0.0]);
        plan.mesh.set_tet4_cells(vec![[0, 1, 2, 3]]);
        plan.equilibrium_magnetization.push([1.0, 0.0, 0.0]);
        plan.equilibrium_magnetization.push([0.0, 0.0, 0.0]);
        plan.object_segments = vec![
            fullmag_ir::FemObjectSegmentIR {
                object_id: "magnetic".to_string(),
                geometry_id: None,
                node_start: 0,
                node_count: 4,
                element_start: 0,
                element_count: 1,
                boundary_face_start: 0,
                boundary_face_count: 0,
            },
            fullmag_ir::FemObjectSegmentIR {
                object_id: "__air__".to_string(),
                geometry_id: None,
                node_start: 4,
                node_count: 1,
                element_start: 1,
                element_count: 0,
                boundary_face_start: 0,
                boundary_face_count: 0,
            },
        ];

        let payload = super::build_native_production_cpu_payload(&plan)
            .expect("periodic-airbox response should ignore zero-m airbox nodes for delta_m");

        assert_eq!(payload.drive_tangent_real.len(), 8);
        assert_eq!(payload.drive_tangent_imag.len(), 8);
        assert_eq!(payload.periodic_airbox_delta_m_tangent_dof_count, 8);
        assert_eq!(payload.periodic_airbox_delta_phi_dof_count, 5);
    }

    #[test]
    fn dense_validation_frequency_response_emits_live_progress_updates() {
        let _oscillator = crate::frequency_response::lifecycle_test_oscillator::LifecycleTestOscillatorGuard::enable();
        let mut plan = minimal_frequency_response_plan();
        plan.solver_policy = Some(fullmag_ir::FrequencyResponseSolverPolicyIR {
            method: Some(fullmag_ir::FrequencyResponseSolverMethodIR::DenseReference),
            preconditioner: None,
            preconditioner_workspace_bytes: None,
            rtol: None,
            max_iterations: None,
            restart_iterations: None,
        });
        plan.frequencies_hz.values_hz = vec![1.0e9, 2.0e9];
        let unique_suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-dense-frequency-response-live-progress-{}-{}",
            std::process::id(),
            unique_suffix
        ));
        let mut seen_steps = Vec::new();

        let executed = execute_fem_frequency_response_validation(
            &plan,
            &output_dir,
            None,
            Some(&mut |update| {
                seen_steps.push(update.stats.step);
                StepAction::Continue
            }),
        )
        .expect("dense validation response should run");

        assert_eq!(executed.result.status, RunStatus::Completed);
        assert_eq!(seen_steps, vec![1, 2]);
        let _ = std::fs::remove_dir_all(output_dir);
    }

    #[test]
    fn dense_validation_frequency_response_live_stop_cancels_after_first_point() {
        let _oscillator = crate::frequency_response::lifecycle_test_oscillator::LifecycleTestOscillatorGuard::enable();
        let mut plan = minimal_frequency_response_plan();
        plan.solver_policy = Some(fullmag_ir::FrequencyResponseSolverPolicyIR {
            method: Some(fullmag_ir::FrequencyResponseSolverMethodIR::DenseReference),
            preconditioner: None,
            preconditioner_workspace_bytes: None,
            rtol: None,
            max_iterations: None,
            restart_iterations: None,
        });
        plan.frequencies_hz.values_hz = vec![1.0e9, 2.0e9, 3.0e9];
        let unique_suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-dense-frequency-response-live-stop-{}-{}",
            std::process::id(),
            unique_suffix
        ));
        let mut seen_steps = Vec::new();

        let executed = execute_fem_frequency_response_validation(
            &plan,
            &output_dir,
            None,
            Some(&mut |update| {
                seen_steps.push(update.stats.step);
                StepAction::Stop
            }),
        )
        .expect("dense validation response should cancel cleanly");

        assert_eq!(executed.result.status, RunStatus::Cancelled);
        assert_eq!(executed.result.steps[0].step, 1);
        assert_eq!(seen_steps, vec![1]);
        let manifest: serde_json::Value = serde_json::from_slice(
            &std::fs::read(output_dir.join("frequency_domain/manifest.v1.json"))
                .expect("frequency-domain manifest should be written"),
        )
        .expect("frequency-domain manifest should be valid JSON");
        let progress: serde_json::Value = serde_json::from_slice(
            &std::fs::read(output_dir.join("response/progress.v1.json"))
                .expect("response progress should be written"),
        )
        .expect("response progress should be valid JSON");
        let cancel_requested: serde_json::Value = serde_json::from_slice(
            &std::fs::read(output_dir.join("response/cancel_requested.v1.json"))
                .expect("cancel-requested progress should be written"),
        )
        .expect("cancel-requested progress should be valid JSON");

        assert_eq!(manifest["diagnostics"]["status"], "interrupted");
        assert_eq!(manifest["diagnostics"]["complete"], false);
        assert_eq!(
            manifest["diagnostics"]["completed_frequency_point_count"],
            1
        );
        assert_eq!(
            manifest["diagnostics"]["written_frequency_point_artifacts"],
            1
        );
        assert_eq!(progress["status"], "interrupted");
        assert_eq!(progress["complete"], false);
        assert_eq!(progress["completed_frequency_points"], 1);
        assert_eq!(progress["written_frequency_point_artifacts"], 1);
        assert_eq!(progress["partial_artifacts_available"], true);
        assert_eq!(cancel_requested["status"], "cancel_requested");
        assert_eq!(cancel_requested["complete"], false);
        assert_eq!(cancel_requested["completed_frequency_points"], 1);
        assert_eq!(cancel_requested["written_frequency_point_artifacts"], 1);
        assert_eq!(cancel_requested["partial_artifacts_available"], true);
        let _ = std::fs::remove_dir_all(output_dir);
    }

    #[test]
    fn exact_identity_fmr_preserves_ownership_for_complete_and_cancelled_sweeps() {
        let _oscillator = crate::frequency_response::lifecycle_test_oscillator::LifecycleTestOscillatorGuard::enable();
        for stop in [false, true] {
            let mut plan = minimal_frequency_response_plan();
            plan.solver_policy = Some(fullmag_ir::FrequencyResponseSolverPolicyIR {
                method: Some(fullmag_ir::FrequencyResponseSolverMethodIR::DenseReference),
                preconditioner: None,
                preconditioner_workspace_bytes: None,
                rtol: None,
                max_iterations: None,
                restart_iterations: None,
            });
            plan.frequencies_hz.values_hz = vec![1.0e9, 2.0e9];
            let identity = FrequencyDomainArtifactIdentity::try_new(
                "session:fixture",
                "run:fixture",
                "stage:fixture",
                "runtime:fixture",
            )
            .expect("exact fixture identity");
            let output_dir =
                std::env::temp_dir().join(format!("fullmag-exact-fmr-{}", uuid::Uuid::new_v4(),));
            let stage_asset =
                crate::types::StageFemMeshAsset::build_from_fem_frequency_response_plan(&plan);
            let mut callback = |_| {
                if stop {
                    StepAction::Stop
                } else {
                    StepAction::Continue
                }
            };
            let executed = execute_fem_frequency_response_validation_with_artifact_context(
                &plan,
                &[],
                &crate::types::FemStageExecutionContext::from_mesh_identity(stage_asset.identity),
                Some(&identity),
                None,
                &output_dir,
                None,
                Some(&mut callback),
            )
            .expect("exact FMR execution");
            assert_eq!(
                executed.result.status,
                if stop {
                    RunStatus::Cancelled
                } else {
                    RunStatus::Completed
                }
            );
            let manifest: serde_json::Value = serde_json::from_slice(
                &std::fs::read(output_dir.join("frequency_domain/manifest.v1.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(manifest["session_id"], identity.session_id);
            assert_eq!(manifest["run_id"], identity.run_id);
            assert_eq!(manifest["stage_id"], identity.stage_id);
            assert_eq!(manifest["runtime_id"], identity.runtime_id);
            assert!(
                !manifest.to_string().contains("/v2/sessions/current"),
                "exact artifact ownership must not persist a mutable session route"
            );
            assert_eq!(
                manifest["artifacts"]["response_sweep_v1_path"],
                "response/magnetic_response_sweep.v1.json"
            );
            assert_eq!(
                manifest["artifacts"]["frequency_point_paths"]
                    .as_array()
                    .unwrap()
                    .len(),
                if stop { 1 } else { 2 }
            );
            std::fs::remove_dir_all(output_dir).unwrap();
        }
    }

    #[cfg(not(feature = "fem-native"))]
    #[test]
    fn exact_identity_fmr_rejects_alias_and_unavailable_native_lane_before_output() {
        let mut plan = minimal_frequency_response_plan();
        let mut identity = FrequencyDomainArtifactIdentity::try_new(
            "session:fixture",
            "run:fixture",
            "stage:fixture",
            "runtime:fixture",
        )
        .unwrap();
        let output_dir =
            std::env::temp_dir().join(format!("fullmag-rejected-fmr-{}", uuid::Uuid::new_v4()));
        let stage_asset =
            crate::types::StageFemMeshAsset::build_from_fem_frequency_response_plan(&plan);
        let context =
            crate::types::FemStageExecutionContext::from_mesh_identity(stage_asset.identity);
        let error = execute_fem_frequency_response_validation_with_artifact_context(
            &plan,
            &[],
            &context,
            Some(&identity),
            None,
            &output_dir,
            None,
            None,
        )
        .err()
        .expect("native writer identity must fail closed");
        assert!(
            error
                .message
                .contains("requires native FEM")
        );
        assert!(!output_dir.exists());
        plan.solver_policy = Some(fullmag_ir::FrequencyResponseSolverPolicyIR {
            method: Some(fullmag_ir::FrequencyResponseSolverMethodIR::DenseReference),
            preconditioner: None,
            preconditioner_workspace_bytes: None,
            rtol: None,
            max_iterations: None,
            restart_iterations: None,
        });
        identity.run_id = "current".into();
        let error = execute_fem_frequency_response_validation_with_artifact_context(
            &plan,
            &[],
            &context,
            Some(&identity),
            None,
            &output_dir,
            None,
            None,
        )
        .err()
        .expect("mutable alias must fail closed");
        assert!(error.message.contains("exact identity"));
        assert!(!output_dir.exists());
    }

    pub(super) fn minimal_frequency_response_plan() -> fullmag_ir::FemFrequencyResponsePlanIR {
        fullmag_ir::FemFrequencyResponsePlanIR {
            dg0_material: None,
            mapped_uniform_handoff_sha256: None,
            mesh_build_report: None,
            mesh_name: "unit".to_string(),
            mesh_source: None,
            mesh: fullmag_ir::MeshIR {
                quadratic_geometry: None,
                mesh_name: "unit".to_string(),
                nodes: vec![[0.0, 0.0, 0.0]],
                cells: fullmag_ir::FemConnectivityIR::from_tet4(Vec::new()),
                element_markers: Vec::new(),
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(Vec::new()),
                boundary_markers: Vec::new(),
                periodic_boundary_pairs: Vec::new(),
                periodic_node_pairs: Vec::new(),
                per_domain_quality: std::collections::HashMap::new(),
            },
            object_segments: Vec::new(),
            mesh_parts: Vec::new(),
            domain_mesh_mode: fullmag_ir::FemDomainMeshModeIR::MergedMagneticMesh,
            domain_mesh_workflow_mode: None,
            domain_frame: None,
            fe_order: 1,
            hmax: 1.0,
            equilibrium_magnetization: vec![[1.0, 0.0, 0.0]],
            material: fullmag_ir::MaterialIR {
                name: "mat".to_string(),
                saturation_magnetisation: 8.0e5,
                exchange_stiffness: 1.3e-11,
                damping: 0.01,
                uniaxial_anisotropy: None,
                uniaxial_anisotropy_k2: None,
                anisotropy_axis: None,
                cubic_anisotropy_kc1: None,
                cubic_anisotropy_kc2: None,
                cubic_anisotropy_kc3: None,
                cubic_anisotropy_axis1: None,
                cubic_anisotropy_axis2: None,
                ms_field: None,
                a_field: None,
                alpha_field: None,
                ku_field: None,
                ku2_field: None,
                kc1_field: None,
                kc2_field: None,
                kc3_field: None,
                interfacial_dmi: None,
                bulk_dmi: None,
                dind_field: None,
                dbulk_field: None,
                exchange_stiffness_perp: None,
                a_perp_field: None,
                curie_temperature: None,
                curie_temperature_field: None,
            },
            operator: fullmag_ir::EigenOperatorConfigIR {
                kind: fullmag_ir::EigenOperatorIR::LinearizedLlg,
                include_demag: false,
            },
            equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
            k_sampling: Some(fullmag_ir::KSamplingIR::Single {
                k_vector: [0.0, 0.0, 0.0],
            }),
            normalization: fullmag_ir::FrequencyResponseNormalizationIR::UnitL2,
            damping_policy: fullmag_ir::EigenDampingPolicyIR::Include,
            spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
            magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
            excitation: fullmag_ir::FrequencyExcitationIR {
                field_au_per_m: [1.0, 0.0, 0.0],
                phase_rad: 0.0,
                spatial_profile: None,
            },
            frequencies_hz: fullmag_ir::FrequencySweepIR {
                values_hz: vec![1.0e9],
            },
            solver_policy: None,
            enable_exchange: true,
            enable_demag: false,
            interfacial_dmi: None,
            dmi_interface_normal: None,
            bulk_dmi: None,
            external_field: Some([1.0, 0.0, 0.0]),
            gyromagnetic_ratio: 2.211e5,
            precision: fullmag_ir::ExecutionPrecision::Double,
            requested_device: fullmag_ir::ExecutionDevice::Cpu,
            exchange_bc: fullmag_ir::ExchangeBoundaryCondition::Neumann,
            demag_realization: None,
            air_box_config: None,
            demag_solver_policy: None,
            periodic_constraint_sets: Vec::new(),
            equilibrium_provenance: None,
            include_mechanics: false,
            mechanical_plan: None,
            equilibrium_mechanics: None,
            mechanical_damping_policy: None,
        }
    }

    fn qualified_periodic_airbox_frequency_response_plan() -> fullmag_ir::FemFrequencyResponsePlanIR
    {
        let mut plan = minimal_frequency_response_plan();
        plan.mesh.nodes = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        plan.equilibrium_magnetization = vec![[1.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 0.0]];
        plan.mesh.periodic_boundary_pairs = vec![
            fullmag_ir::MeshPeriodicBoundaryPairIR {
                pair_id: "x_faces".to_string(),
                source_marker: None,
                destination_marker: None,
                marker_a: 1,
                marker_b: 2,
                translation: Some([1.0, 0.0, 0.0]),
                tolerance: Some(1.0e-12),
                axis_hint: Some("x".to_string()),
                orientation: None,
                pairing_policy: None,
            },
            fullmag_ir::MeshPeriodicBoundaryPairIR {
                pair_id: "y_faces".to_string(),
                source_marker: None,
                destination_marker: None,
                marker_a: 3,
                marker_b: 4,
                translation: Some([0.0, 1.0, 0.0]),
                tolerance: Some(1.0e-12),
                axis_hint: Some("y".to_string()),
                orientation: None,
                pairing_policy: None,
            },
        ];
        plan.mesh.periodic_node_pairs = vec![
            fullmag_ir::MeshPeriodicNodePairIR {
                pair_id: "x_faces".to_string(),
                node_a: 0,
                node_b: 1,
            },
            fullmag_ir::MeshPeriodicNodePairIR {
                pair_id: "y_faces".to_string(),
                node_a: 0,
                node_b: 2,
            },
        ];
        plan.spin_wave_bc =
            fullmag_ir::SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Periodic,
                boundary_pair_id: None,
                pair_ids: vec!["x_faces".to_string(), "y_faces".to_string()],
                phase_convention: fullmag_ir::PhaseConventionIR::default(),
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            });
        plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
        plan.enable_exchange = false;
        plan.enable_demag = true;
        plan.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin);
        plan.magnetostatic_bc = fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0;
        plan.periodic_constraint_sets = vec![
            fullmag_ir::PeriodicConstraintSetIR {
                unknown_family: fullmag_ir::PeriodicUnknownFamilyIR::MagnetizationDynamic,
                domain_scope: fullmag_ir::PeriodicDomainScopeIR::MagneticDomain,
                pair_ids: vec!["x_faces".to_string(), "y_faces".to_string()],
                phase_policy: fullmag_ir::PeriodicPhasePolicyIR::ZeroPhase,
                phase_loop_diagnostics: None,
            },
            fullmag_ir::PeriodicConstraintSetIR {
                unknown_family: fullmag_ir::PeriodicUnknownFamilyIR::MagnetostaticPotentialDynamic,
                domain_scope: fullmag_ir::PeriodicDomainScopeIR::MagnetostaticDomainWithAir,
                pair_ids: vec!["x_faces".to_string(), "y_faces".to_string()],
                phase_policy: fullmag_ir::PeriodicPhasePolicyIR::ZeroPhase,
                phase_loop_diagnostics: None,
            },
        ];
        plan
    }

    #[test]
    fn periodic_airbox_dynamic_flux_monitor_uses_full_demag_field() {
        let plan = qualified_periodic_airbox_frequency_response_plan();
        let mut monitor = super::PeriodicAirboxDynamicFluxMonitor::from_plan(&plan)
            .expect("periodic-airbox plan should provide flux metadata");
        let delta_m = vec![[0.0, 0.0, 0.0]; plan.mesh.nodes.len()];
        let mut delta_h = vec![[0.0, 0.0, 0.0]; plan.mesh.nodes.len()];
        delta_h[1] = [2.0, 0.0, 0.0];

        monitor
            .record(&delta_m, &delta_h)
            .expect("valid full fields should produce a flux diagnostic");

        let diagnostics = monitor
            .diagnostics()
            .expect("recorded monitor should have diagnostics");
        assert_eq!(diagnostics.max_residual_t, 2.0 * crate::MU0);
    }

    #[test]
    fn periodic_airbox_flux_diagnostic_patcher_updates_nested_artifacts() {
        let unique_suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-frequency-response-flux-patch-{}-{}",
            std::process::id(),
            unique_suffix
        ));
        let point_dir = output_dir.join("response/frequency_points");
        std::fs::create_dir_all(&point_dir).expect("point dir should be created");
        std::fs::write(
            point_dir.join("frequency_0000.json"),
            br#"{"demag_contribution":{"delta_phi_flux_validation_status":"not_evaluated","delta_phi_flux_validation_reason":"normal_flux_diagnostic_payload_unavailable"}}"#,
        )
        .expect("point artifact should be written");

        super::patch_frequency_response_periodic_airbox_flux_diagnostics(
            &output_dir,
            super::PeriodicAirboxDynamicFluxDiagnostics {
                max_residual_t: 3.0e-12,
            },
        )
        .expect("flux diagnostics should patch existing artifacts");

        let point: serde_json::Value = serde_json::from_slice(
            &std::fs::read(point_dir.join("frequency_0000.json"))
                .expect("point artifact should exist"),
        )
        .expect("point artifact should parse");
        let demag = &point["demag_contribution"];
        assert_eq!(demag["delta_phi_flux_validation_status"], "ok");
        assert_eq!(
            demag["delta_phi_flux_validation_reason"],
            "evaluated_periodic_airbox_normal_flux"
        );
        assert_eq!(demag["delta_phi_flux_max_residual"], 3.0e-12);

        let _ = std::fs::remove_dir_all(output_dir);
    }

    #[test]
    fn production_cpu_frequency_response_rejects_unimplemented_physics_without_dense_fallback() {
        let mut high_order = minimal_frequency_response_plan();
        high_order.fe_order = 2;
        assert!(
            super::production_cpu_frequency_response_rejection_reason(&high_order)
                .expect("P2 requires a nonempty mesh")
                .contains("valid Tet4 mesh")
        );
        high_order.mesh.nodes = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ];
        high_order.mesh.set_tet4_cells(vec![[0, 1, 2, 3]]);
        high_order.mesh.element_markers = vec![1];
        high_order.equilibrium_magnetization = vec![[1.0, 0.0, 0.0]; 4];
        assert!(
            super::production_cpu_frequency_response_rejection_reason(&high_order)
                .expect("P2 requires an edge-complete equilibrium")
                .contains("V+E for P2")
        );
        high_order.equilibrium_magnetization = vec![[1.0, 0.0, 0.0]; 10];
        let complete = super::production_cpu_frequency_response_rejection_reason(&high_order);
        #[cfg(feature = "fem-native")]
        assert!(complete.is_none(), "{complete:?}");
        #[cfg(not(feature = "fem-native"))]
        assert!(complete.expect("missing native feature").contains("native CPU driven operator"));

        let mut shared_domain = minimal_frequency_response_plan();
        shared_domain.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
        assert!(
            super::production_cpu_frequency_response_rejection_reason(&shared_domain).is_none(),
            "shared-domain no-demag response should compact to the magnetic-node CPU slice"
        );

        let mut demag = minimal_frequency_response_plan();
        demag.mesh.nodes = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ];
        demag.mesh.set_tet4_cells(vec![[0, 1, 2, 3]]);
        demag.equilibrium_magnetization = vec![[0.0, 0.0, 1.0]; 4];
        demag.enable_demag = true;
        demag.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin);
        assert!(
            super::production_cpu_frequency_response_rejection_reason(&demag).is_none(),
            "CPU frequency response should accept demag when a tangent provider can be built"
        );
        #[cfg(feature = "fem-gpu")]
        {
            let payload = super::build_native_production_cpu_payload(&demag)
                .expect("CPU demag response should build a native payload");
            assert!(
                payload.requires_native_backend_demag_tangent_provider,
                "CPU demag response must provide a backend demag tangent operator"
            );
            assert!(!payload.requires_periodic_airbox_dynamic_demag);
            assert_eq!(payload.periodic_airbox_delta_phi_dof_count, 0);
        }

        let mut nonzero_k = minimal_frequency_response_plan();
        nonzero_k.k_sampling = Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [1.0e6, 0.0, 0.0],
        });
        assert!(
            super::production_cpu_frequency_response_rejection_reason(&nonzero_k)
                .expect("nonzero-k should reject")
                .contains("nonzero-k")
        );

        let mut periodic = minimal_frequency_response_plan();
        periodic.spin_wave_bc =
            fullmag_ir::SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Periodic,
                boundary_pair_id: Some("x_faces".to_string()),
                pair_ids: Vec::new(),
                phase_convention: fullmag_ir::PhaseConventionIR::default(),
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            });
        assert!(
            super::production_cpu_frequency_response_rejection_reason(&periodic)
                .expect("periodic BC without mesh pairs should reject")
                .contains("periodic_boundary_pairs")
        );
        periodic.mesh.nodes.push([1.0, 0.0, 0.0]);
        periodic.equilibrium_magnetization.push([1.0, 0.0, 0.0]);
        periodic.mesh.periodic_node_pairs = vec![fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "x_faces".to_string(),
            node_a: 0,
            node_b: 1,
        }];
        assert!(
            super::production_cpu_frequency_response_rejection_reason(&periodic)
                .expect("periodic BC without boundary-pair metadata should reject")
                .contains("periodic_boundary_pairs")
        );
        periodic.mesh.periodic_boundary_pairs = vec![fullmag_ir::MeshPeriodicBoundaryPairIR {
            pair_id: "x_faces".to_string(),
            source_marker: None,
            destination_marker: None,
            marker_a: 1,
            marker_b: 2,
            translation: None,
            tolerance: Some(1.0e-12),
            axis_hint: Some("x".to_string()),
            orientation: None,
            pairing_policy: None,
        }];
        assert!(
            super::production_cpu_frequency_response_rejection_reason(&periodic)
                .expect("periodic BC without translation should reject")
                .contains("translations")
        );
        periodic.mesh.periodic_boundary_pairs[0].translation = Some([1.0, 0.0, 0.0]);
        assert!(super::production_cpu_frequency_response_rejection_reason(&periodic).is_none());

        let mut multi_pair = minimal_frequency_response_plan();
        multi_pair.mesh.nodes = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        multi_pair.equilibrium_magnetization =
            vec![[1.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 0.0]];
        multi_pair.mesh.periodic_boundary_pairs = vec![
            fullmag_ir::MeshPeriodicBoundaryPairIR {
                pair_id: "x_faces".to_string(),
                source_marker: None,
                destination_marker: None,
                marker_a: 1,
                marker_b: 2,
                translation: Some([1.0, 0.0, 0.0]),
                tolerance: Some(1.0e-12),
                axis_hint: Some("x".to_string()),
                orientation: None,
                pairing_policy: None,
            },
            fullmag_ir::MeshPeriodicBoundaryPairIR {
                pair_id: "y_faces".to_string(),
                source_marker: None,
                destination_marker: None,
                marker_a: 3,
                marker_b: 4,
                translation: Some([0.0, 1.0, 0.0]),
                tolerance: Some(1.0e-12),
                axis_hint: Some("y".to_string()),
                orientation: None,
                pairing_policy: None,
            },
        ];
        multi_pair.mesh.periodic_node_pairs = vec![
            fullmag_ir::MeshPeriodicNodePairIR {
                pair_id: "x_faces".to_string(),
                node_a: 0,
                node_b: 1,
            },
            fullmag_ir::MeshPeriodicNodePairIR {
                pair_id: "y_faces".to_string(),
                node_a: 0,
                node_b: 2,
            },
        ];
        multi_pair.spin_wave_bc =
            fullmag_ir::SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Periodic,
                boundary_pair_id: None,
                pair_ids: vec!["x_faces".to_string(), "y_faces".to_string()],
                phase_convention: fullmag_ir::PhaseConventionIR::default(),
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            });
        assert!(super::production_cpu_frequency_response_rejection_reason(&multi_pair).is_none());

        let mut split_surface_pair = multi_pair.clone();
        split_surface_pair.mesh.periodic_boundary_pairs.push(
            fullmag_ir::MeshPeriodicBoundaryPairIR {
                pair_id: "x_faces".to_string(),
                source_marker: None,
                destination_marker: None,
                marker_a: 5,
                marker_b: 6,
                translation: Some([1.0, 0.0, 0.0]),
                tolerance: Some(1.0e-12),
                axis_hint: Some("x".to_string()),
                orientation: None,
                pairing_policy: None,
            },
        );
        assert!(
            super::production_cpu_frequency_response_rejection_reason(&split_surface_pair)
                .is_none(),
            "split shared-domain periodic surfaces may publish multiple marker pairs for one logical pair id"
        );

        let mut inconsistent_split_surface_pair = split_surface_pair.clone();
        inconsistent_split_surface_pair.mesh.periodic_boundary_pairs[2].translation =
            Some([0.5, 0.0, 0.0]);
        assert!(super::production_cpu_frequency_response_rejection_reason(
            &inconsistent_split_surface_pair
        )
        .expect("inconsistent split-surface translation should reject")
        .contains("consistent periodic boundary pair translations"));

        let periodic_airbox = qualified_periodic_airbox_frequency_response_plan();
        assert!(
            super::production_cpu_frequency_response_rejection_reason(&periodic_airbox).is_none()
        );
        #[cfg(feature = "fem-gpu")]
        {
            let mut periodic_airbox_payload_plan = periodic_airbox.clone();
            periodic_airbox_payload_plan.enable_exchange = false;
            let payload = super::build_native_production_cpu_payload(&periodic_airbox_payload_plan)
                .expect("periodic-airbox response should build a native payload");
            assert_eq!(payload.static_periodic_node_pairs.len(), 2);
            assert_eq!(
                payload
                    .periodic_airbox_magnetostatic_periodic_node_pairs
                    .len(),
                2
            );
            assert!(
                payload.requires_native_backend_demag_tangent_provider,
                "periodic-airbox CPU response must create a native backend demag tangent provider"
            );
        }

        multi_pair.spin_wave_bc =
            fullmag_ir::SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Periodic,
                boundary_pair_id: None,
                pair_ids: vec!["x_faces".to_string(), "z_faces".to_string()],
                phase_convention: fullmag_ir::PhaseConventionIR::default(),
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            });
        assert!(
            super::production_cpu_frequency_response_rejection_reason(&multi_pair)
                .expect("unknown selected periodic pair id should reject")
                .contains("unknown periodic boundary pair")
        );

        let mut bad_translation = periodic.clone();
        bad_translation.mesh.periodic_boundary_pairs[0].translation = Some([0.5, 0.0, 0.0]);
        assert!(
            super::production_cpu_frequency_response_rejection_reason(&bad_translation)
                .expect("periodic BC with invalid translation residual should reject")
                .contains("within tolerance")
        );

        let mut floquet = periodic.clone();
        floquet.enable_exchange = false;
        floquet.spin_wave_bc =
            fullmag_ir::SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Floquet,
                boundary_pair_id: Some("x_faces".to_string()),
                pair_ids: Vec::new(),
                phase_convention: fullmag_ir::PhaseConventionIR::default(),
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            });
        assert!(
            super::production_cpu_frequency_response_rejection_reason(&floquet).is_none(),
            "gamma Floquet response should alias to static-periodic production CPU support"
        );
        #[cfg(feature = "fem-gpu")]
        {
            let payload = super::build_native_production_cpu_payload(&floquet)
                .expect("gamma Floquet response should build a native CPU payload");
            assert_eq!(payload.static_periodic_node_pairs.len(), 1);
            assert!(payload.floquet_k_vector_rad_per_m.is_none());
            assert!(payload.floquet_periodic_pairs.is_empty());
        }
        floquet.k_sampling = Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [1.0, 0.0, 0.0],
        });
        floquet.equilibrium_magnetization = vec![[0.0, 0.0, 1.0]; 2];
        floquet.excitation.field_au_per_m = [1.0, 0.0, 0.0];
        assert!(
            super::production_cpu_frequency_response_rejection_reason(&floquet).is_none(),
            "qualified nonzero-k Floquet no-demag response should reach the narrow production CPU projection slice"
        );
        #[cfg(feature = "fem-gpu")]
        {
            let payload = super::build_native_production_cpu_payload(&floquet)
                .expect("qualified nonzero-k Floquet CPU response should build a native payload");
            assert!(payload.static_periodic_node_pairs.is_empty());
            assert_eq!(payload.floquet_periodic_pairs.len(), 1);
            let g0 = floquet.gyromagnetic_ratio;
            assert!(payload.drive_tangent_real[0].abs() < 1.0e-12);
            assert!((payload.drive_tangent_real[1] + g0).abs() <= 1.0e-9 * g0);
            assert!(payload.drive_tangent_imag[0].abs() < 1.0e-12);
            assert!(payload.drive_tangent_imag[1].abs() < 1.0e-12);
            assert!(payload.drive_tangent_real[2].abs() < 1.0e-12);
            assert!((payload.drive_tangent_real[3] + g0 * 1.0_f64.cos()).abs() <= 1.0e-9 * g0);
            assert!(payload.drive_tangent_imag[2].abs() < 1.0e-12);
            assert!((payload.drive_tangent_imag[3] - g0 * 1.0_f64.sin()).abs() <= 1.0e-9 * g0);
        }

        let supported = minimal_frequency_response_plan();
        assert!(super::production_cpu_frequency_response_rejection_reason(&supported).is_none());

        let mut dmi = minimal_frequency_response_plan();
        dmi.bulk_dmi = Some(2.5e-3);
        #[cfg(feature = "fem-native")]
        assert!(super::production_cpu_frequency_response_rejection_reason(&dmi).is_none());
        #[cfg(not(feature = "fem-native"))]
        assert!(
            super::production_cpu_frequency_response_rejection_reason(&dmi)
                .expect("DMI should require native FEM production CPU")
                .contains("requires the native FEM production CPU solver")
        );
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn production_rf_uniaxial_field_uses_only_uniform_magnetic_ms() {
        let mut plan = minimal_frequency_response_plan();
        plan.enable_exchange = false;
        plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
        plan.mesh.nodes = vec![
            [0., 0., 0.], [1., 0., 0.], [1., 1., 1.], [0., 1., 0.], [0., 0., 1.],
        ];
        plan.mesh.set_tet4_cells(vec![[0, 1, 3, 4], [1, 3, 4, 2]]);
        plan.mesh.element_markers = vec![1, 0];
        plan.equilibrium_magnetization = vec![[0., 0., 1.]; 5];
        plan.equilibrium_magnetization[2] = [0.; 3];
        plan.material.anisotropy_axis = Some([0., 0., 1.]);
        plan.material.ms_field = Some(vec![4e5, 4e5, 1., 4e5, 4e5]);
        for (ku, air_ms) in [(2.5e4, 1.), (-2.5e4, 0.)] {
            plan.material.ms_field.as_mut().unwrap()[2] = air_ms;
            plan.material.uniaxial_anisotropy = Some(ku);
            let mut gpu_plan = plan.clone();
            gpu_plan.requested_device = fullmag_ir::ExecutionDevice::Gpu;
            let payload = super::build_native_production_cpu_payload(&plan).unwrap();
            let gpu = super::build_native_production_gpu_payload(&gpu_plan).unwrap();
            let expected = 2. * ku / (4e-7 * std::f64::consts::PI * 4e5);
            assert!((payload.uniaxial_anisotropy_field_a_per_m - expected).abs() < 1e-8);
            assert!((gpu.uniaxial_anisotropy_field_a_per_m - expected).abs() < 1e-8);
            let field = payload.internal_longitudinal_field(None).unwrap();
            assert_eq!(field.len(), 4);
            assert!(field.iter().all(|v| (v - expected).abs() < 1e-8));
        }
        plan.material.ms_field.as_mut().unwrap()[4] = 8e5;
        let output = tempfile::tempdir().unwrap();
        for exchange in [false, true] {
            plan.enable_exchange = exchange;
            let mut gpu_plan = plan.clone();
            gpu_plan.requested_device = fullmag_ir::ExecutionDevice::Gpu;
            assert!(super::build_native_production_cpu_payload(&plan).is_none());
            assert!(super::build_native_production_gpu_payload(&gpu_plan).is_none());
            let err = super::execute_fem_frequency_response_validation(&plan, output.path(), None, None)
                .expect_err("variable magnetic Ms with scalar Ku1 must fail before dispatch");
            assert!(err.message.contains("uniform magnetic Ms"), "{}", err.message);
            assert!(super::validate_accepted_frequency_response_physics(&plan).is_err());
        }
        assert!(std::fs::read_dir(output.path()).unwrap().next().is_none());
        plan.material.uniaxial_anisotropy = None;
        let payload = super::build_native_production_cpu_payload(&plan).unwrap();
        let rows = payload.p1_cpu_rows.unwrap();
        assert_eq!(rows.exchange_row_scale[0], 2. * rows.exchange_row_scale[3]);
        plan.enable_exchange = false;
        for invalid in [0., -1., f64::NAN, f64::INFINITY] {
            plan.material.ms_field.as_mut().unwrap()[4] = invalid;
            assert!(super::build_native_production_cpu_payload(&plan).is_none());
        }
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn production_rf_p1_rows_scale_exchange_and_project_the_static_internal_field() {
        let mut plan = minimal_frequency_response_plan();
        let h = 2.0e-9;
        plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
        // Air is deliberately interleaved. The two magnetic volumes differ by a factor of two.
        plan.mesh.nodes = vec![
            [0., 0., 0.], [h, 0., 0.], [h, h, h], [0., h, 0.],
            [0., 0., h], [0., 0., -2. * h],
        ];
        plan.mesh.set_tet4_cells(vec![[0, 1, 3, 4], [0, 3, 1, 5], [1, 3, 4, 2]]);
        plan.mesh.element_markers = vec![1, 1, 0];
        plan.equilibrium_magnetization = vec![[0., 0., 1.]; 6];
        plan.equilibrium_magnetization[2] = [0.; 3];
        plan.equilibrium_magnetization[4] = [1., 0., 0.];
        let a = plan.material.exchange_stiffness;
        let ms = plan.material.saturation_magnetisation;
        let mu0 = 4.0e-7 * std::f64::consts::PI;
        let check = |actual: f64, expected: f64| {
            assert!((actual - expected).abs() <= 2e-13 * expected.abs().max(1e-40),
                "got {actual:e}, expected {expected:e}");
        };
        let payload = super::build_native_production_cpu_payload(&plan).unwrap();
        assert_eq!(payload.magnetic_node_indices, [0, 1, 3, 4, 5]);
        let edge = |i, j| payload.exchange_edges.iter()
            .find(|e| (e.node_i, e.node_j) == (i, j)).unwrap().stiffness;
        check(edge(0, 3), -a * h / 6.);
        check(edge(0, 1), -a * h / 2.);
        check(edge(0, 4), -a * h / 12.);
        let rows = payload.p1_cpu_rows.as_ref().unwrap();
        let scale = 2. / (mu0 * ms * h.powi(3) / 24.);
        check(rows.exchange_row_scale[0], scale / 3.);
        check(rows.exchange_row_scale[3], scale);
        check(rows.exchange_row_scale[4], scale / 2.);
        let mut demag = vec![[3., 5., 7.]; 6];
        demag[2] = [f64::NAN; 3];
        let h0 = payload.internal_longitudinal_field(Some(&demag)).unwrap();
        check(h0[0], 7. - a * h * scale / 18.);
        check(h0[3], 3. - a * h * scale / 6.);
        check(h0[4], 7.);
        demag[4][0] = f64::NAN;
        assert!(payload.internal_longitudinal_field(Some(&demag)).is_err());

        plan.equilibrium_magnetization[4] = [0., 0., 1.];
        plan.material.uniaxial_anisotropy = Some(2.5e4);
        plan.material.anisotropy_axis = Some([0., 0., 1.]);
        let aligned = super::build_native_production_cpu_payload(&plan).unwrap();
        for field in aligned.internal_longitudinal_field(None).unwrap() {
            check(field, 5.0e4 / (mu0 * ms));
        }
        let mut gpu_plan = plan.clone();
        gpu_plan.requested_device = fullmag_ir::ExecutionDevice::Gpu;
        let gpu = super::build_native_production_gpu_payload(&gpu_plan).unwrap();
        assert!(gpu.p1_cpu_rows.is_none());
        plan.mesh.nodes[4] = plan.mesh.nodes[0];
        assert!(super::build_native_production_cpu_payload(&plan).is_none());
        let output = tempfile::tempdir().unwrap();
        let err = super::execute_fem_frequency_response_validation(&plan, output.path(), None, None)
            .expect_err("a degenerate magnetic tetrahedron must never trigger dense fallback");
        assert!(err.message.contains("open P1 rows"), "{}", err.message);
        assert!(std::fs::read_dir(output.path()).unwrap().next().is_none());
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn production_rf_payload_matches_macrospin_gyromagnetic_susceptibility() {
        // Audit C2: Verify that build_native_production_cpu_payload emits exact
        // local-LLG gyromagnetic RHS b = -gamma0 * T^T (m0 x h_omega) so that
        // solving (i*omega*(I - alpha*J) - L_local) * q = b yields the exact
        // macrospin susceptibility chi_xx(0) = +1/H0 and Im(chi_xx(w0)) = -1/(2*alpha*H0).
        let mut plan = minimal_frequency_response_plan();
        plan.enable_exchange = false;
        let h0 = 8.0e4_f64;
        let alpha = 0.01_f64;
        let hx = 10.0_f64;
        let gamma0 = plan.gyromagnetic_ratio;
        plan.equilibrium_magnetization = vec![[0.0, 0.0, 1.0]; plan.mesh.nodes.len()];
        plan.external_field = Some([0.0, 0.0, h0]);
        plan.material.damping = alpha;
        plan.excitation.field_au_per_m = [hx, 0.0, 0.0];
        plan.excitation.phase_rad = 0.0;
        plan.excitation.spatial_profile = None;
        let payload = super::build_native_production_cpu_payload(&plan)
            .expect("macrospin plan must produce native production payload");

        let (e1, e2) = super::tangent_basis([0.0, 0.0, 1.0]).unwrap();
        let b1 = num_complex::Complex64::new(payload.drive_tangent_real[0], payload.drive_tangent_imag[0]);
        let b2 = num_complex::Complex64::new(payload.drive_tangent_real[1], payload.drive_tangent_imag[1]);
        let omega0 = gamma0 * h0;
        let solve_at = |omega: f64| {
            let iw = num_complex::Complex64::new(0.0, omega);
            // (i*omega*(I - alpha*J) - L_local) with J=[[0,-1],[1,0]], L_local=[[0,-omega0],[omega0,0]]
            let a00 = iw;
            let a01 = num_complex::Complex64::new(omega0, alpha * omega);
            let a10 = -a01;
            let a11 = iw;
            let det = a00 * a11 - a01 * a10;
            let q1 = (a11 * b1 - a01 * b2) / det;
            let q2 = (-a10 * b1 + a00 * b2) / det;
            // Project back to laboratory x component: mx = q1 * e1_x + q2 * e2_x
            let mx = q1 * e1[0] + q2 * e2[0];
            mx / hx
        };
        let chi_dc = solve_at(0.0);
        assert!(
            (chi_dc.re - 1.0 / h0).abs() < 1e-12 / h0 && chi_dc.im.abs() < 1e-12 / h0,
            "DC susceptibility chi_xx(0) must equal +1/H0; got {chi_dc:?}"
        );
        let chi_res = solve_at(omega0);
        let expected_im = -1.0 / (2.0 * alpha * h0);
        assert!(
            chi_res.im < 0.0
                && ((chi_res.im - expected_im) / expected_im).abs() < 1e-3,
            "Resonant absorption Im(chi_xx(w0)) must match -1/(2*alpha*H0)={expected_im}; got {chi_res:?}"
        );

        // Verify region_id fail-closed behavior when referencing an unknown mesh part
        let mut bad_region_plan = plan.clone();
        bad_region_plan.excitation.spatial_profile = Some(fullmag_ir::SpatialRfProfileIR::GaussianSpot {
            center_m: [0.0, 0.0, 0.0],
            sigma_m: 10e-9,
            k_src_rad_per_m: [0.0, 0.0, 0.0],
            region_id: Some("nonexistent_region".to_string()),
        });
        assert!(
            super::build_native_production_cpu_payload(&bad_region_plan).is_none(),
            "unknown RF spatial_profile region_id must fail closed"
        );
    }

    #[test]
    fn floquet_periodic_pairs_carry_selected_pair_phase_metadata() {
        let mut plan = minimal_frequency_response_plan();
        plan.mesh.nodes = vec![[0.0, 0.0, 0.0], [1.0e-6, 0.0, 0.0], [0.0, 2.0e-6, 0.0]];
        plan.equilibrium_magnetization = vec![[1.0, 0.0, 0.0]; 3];
        plan.mesh.periodic_boundary_pairs = vec![
            fullmag_ir::MeshPeriodicBoundaryPairIR {
                pair_id: "x_faces".to_string(),
                source_marker: None,
                destination_marker: None,
                marker_a: 1,
                marker_b: 2,
                translation: Some([1.0e-6, 0.0, 0.0]),
                tolerance: Some(1.0e-12),
                axis_hint: Some("x".to_string()),
                orientation: None,
                pairing_policy: None,
            },
            fullmag_ir::MeshPeriodicBoundaryPairIR {
                pair_id: "y_faces".to_string(),
                source_marker: None,
                destination_marker: None,
                marker_a: 3,
                marker_b: 4,
                translation: Some([0.0, 2.0e-6, 0.0]),
                tolerance: Some(1.0e-12),
                axis_hint: Some("y".to_string()),
                orientation: None,
                pairing_policy: None,
            },
        ];
        plan.mesh.periodic_node_pairs = vec![
            fullmag_ir::MeshPeriodicNodePairIR {
                pair_id: "x_faces".to_string(),
                node_a: 0,
                node_b: 1,
            },
            fullmag_ir::MeshPeriodicNodePairIR {
                pair_id: "y_faces".to_string(),
                node_a: 0,
                node_b: 2,
            },
        ];
        plan.spin_wave_bc =
            fullmag_ir::SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Floquet,
                boundary_pair_id: None,
                pair_ids: vec!["x_faces".to_string(), "y_faces".to_string()],
                phase_convention: fullmag_ir::PhaseConventionIR::ExpMinusIKDotDeltaR,
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            });
        plan.k_sampling = Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [1.0e6, 2.0e6, 0.0],
        });

        let magnetic_node_indices = super::frequency_response_magnetic_node_indices(&plan)
            .expect("magnetic node indices should be buildable");
        let node_index_map = super::compact_node_index_map(
            plan.equilibrium_magnetization.len(),
            &magnetic_node_indices,
        )
        .expect("compact node map should be buildable");
        let pairs = super::build_floquet_periodic_pairs(&plan, &node_index_map)
            .expect("Floquet periodic-pair metadata should be buildable");

        assert_eq!(pairs.len(), 2);
        assert_eq!(pairs[0].pair_id, "x_faces");
        assert_eq!(pairs[0].node_a, 0);
        assert_eq!(pairs[0].node_b, 1);
        assert_eq!(pairs[0].translation_m, [1.0e-6, 0.0, 0.0]);
        assert_eq!(pairs[0].phase_rad, -1.0);
        assert_eq!(pairs[1].pair_id, "y_faces");
        assert_eq!(pairs[1].node_a, 0);
        assert_eq!(pairs[1].node_b, 2);
        assert_eq!(pairs[1].translation_m, [0.0, 2.0e-6, 0.0]);
        assert_eq!(pairs[1].phase_rad, -4.0);
    }

    #[test]
    fn production_gpu_frequency_response_is_narrower_than_cpu_and_never_falls_back() {
        let mut supported = minimal_frequency_response_plan();
        supported.requested_device = fullmag_ir::ExecutionDevice::Gpu;
        supported.mesh.nodes = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ];
        supported.mesh.set_tet4_cells(vec![[0, 1, 2, 3]]);
        supported.equilibrium_magnetization = vec![[0.0, 0.0, 1.0]; 4];
        assert!(super::production_gpu_frequency_response_rejection_reason(&supported).is_none());
        #[cfg(feature = "fem-gpu")]
        assert!(
            super::build_native_production_gpu_payload(&supported).is_some(),
            "supported GPU slice should build a native production payload"
        );

        let mut shared_domain_static_periodic = supported.clone();
        shared_domain_static_periodic.domain_mesh_mode =
            fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
        shared_domain_static_periodic.mesh.nodes = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -1.0],
            [1.0, 0.0, -1.0],
        ];
        shared_domain_static_periodic
            .mesh
            .set_tet4_cells(vec![[0, 1, 2, 3], [0, 1, 4, 5]]);
        shared_domain_static_periodic.mesh.element_markers = vec![1, 0];
        shared_domain_static_periodic.equilibrium_magnetization = vec![
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
        ];
        shared_domain_static_periodic.mesh.periodic_boundary_pairs =
            vec![fullmag_ir::MeshPeriodicBoundaryPairIR {
                pair_id: "x_faces".to_string(),
                source_marker: None,
                destination_marker: None,
                marker_a: 1,
                marker_b: 2,
                translation: Some([1.0, 0.0, 0.0]),
                tolerance: Some(1.0e-12),
                axis_hint: Some("x".to_string()),
                orientation: None,
                pairing_policy: None,
            }];
        shared_domain_static_periodic.mesh.periodic_node_pairs = vec![
            fullmag_ir::MeshPeriodicNodePairIR {
                pair_id: "x_faces".to_string(),
                node_a: 0,
                node_b: 1,
            },
            fullmag_ir::MeshPeriodicNodePairIR {
                pair_id: "x_faces".to_string(),
                node_a: 4,
                node_b: 5,
            },
        ];
        shared_domain_static_periodic.spin_wave_bc =
            fullmag_ir::SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Periodic,
                boundary_pair_id: Some("x_faces".to_string()),
                pair_ids: Vec::new(),
                phase_convention: fullmag_ir::PhaseConventionIR::default(),
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            });
        assert!(
            super::production_gpu_frequency_response_rejection_reason(
                &shared_domain_static_periodic
            )
            .is_none(),
            "explicit GPU shared-domain no-demag static-periodic response should reach the native magnetic slice"
        );
        let magnetic_node_indices =
            super::frequency_response_magnetic_node_indices(&shared_domain_static_periodic)
                .expect("shared-domain response should identify magnetic nodes");
        assert_eq!(magnetic_node_indices, vec![0, 1, 2, 3]);
        #[cfg(feature = "fem-gpu")]
        {
            let cpu_payload =
                super::build_native_production_cpu_payload(&shared_domain_static_periodic)
                    .expect("shared-domain no-demag CPU response should build a compact payload");
            assert_eq!(cpu_payload.equilibrium_magnetization.len(), 4);
            assert_eq!(cpu_payload.static_periodic_node_pairs.len(), 1);
            assert!(cpu_payload
                .periodic_airbox_magnetostatic_periodic_node_pairs
                .is_empty());
            assert!(!cpu_payload.requires_periodic_airbox_dynamic_demag);
            assert_eq!(cpu_payload.periodic_airbox_delta_phi_dof_count, 0);

            let payload =
                super::build_native_production_gpu_payload(&shared_domain_static_periodic)
                    .expect("shared-domain no-demag GPU response should build a compact payload");
            assert_eq!(payload.equilibrium_magnetization.len(), 4);
            assert_eq!(payload.static_periodic_node_pairs.len(), 1);
            assert!(payload
                .periodic_airbox_magnetostatic_periodic_node_pairs
                .is_empty());
            assert!(!payload.requires_periodic_airbox_dynamic_demag);
            assert_eq!(payload.periodic_airbox_delta_phi_dof_count, 0);
        }

        let mut demag = supported.clone();
        demag.enable_demag = true;
        demag.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin);
        assert!(
            super::production_gpu_frequency_response_rejection_reason(&demag).is_none(),
            "GPU frequency response should accept magnetic k=0 demag through the backend demag tangent provider"
        );
        #[cfg(feature = "fem-gpu")]
        {
            let payload = super::build_native_production_gpu_payload(&demag)
                .expect("GPU demag response should build a native payload");
            assert!(
                payload.requires_native_backend_demag_tangent_provider,
                "GPU demag response must provide a backend demag tangent operator"
            );
            assert!(!payload.requires_periodic_airbox_dynamic_demag);
            assert_eq!(payload.periodic_airbox_delta_phi_dof_count, 0);
        }

        let mut dmi = supported.clone();
        dmi.bulk_dmi = Some(2.5e-3);
        assert!(
            super::production_gpu_frequency_response_rejection_reason(&dmi).is_none(),
            "open / k=0 GPU frequency response should accept DMI via the device weak residual path"
        );
        let mut nonzero_k_dmi = dmi.clone();
        nonzero_k_dmi.k_sampling = Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [1.0e6, 0.0, 0.0],
        });
        nonzero_k_dmi.spin_wave_bc =
            fullmag_ir::SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Floquet,
                boundary_pair_id: Some("x_faces".to_string()),
                pair_ids: Vec::new(),
                phase_convention: fullmag_ir::PhaseConventionIR::default(),
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            });
        assert!(
            super::production_gpu_frequency_response_rejection_reason(&nonzero_k_dmi)
                .expect("nonzero-k Floquet DMI must remain rejected on GPU")
                .contains("DMI")
        );

        let mut periodic_airbox = qualified_periodic_airbox_frequency_response_plan();
        periodic_airbox.requested_device = fullmag_ir::ExecutionDevice::Gpu;
        assert!(
            super::production_gpu_frequency_response_rejection_reason(&periodic_airbox).is_none(),
            "forced GPU periodic-airbox dynamic demag should reach native for the GPU provider path"
        );
        #[cfg(feature = "fem-gpu")]
        {
            let payload = super::build_native_production_gpu_payload(&periodic_airbox)
                .expect("forced GPU periodic-airbox request should build a native payload for provider-backed solving");
            assert!(payload.requires_periodic_airbox_dynamic_demag);
            assert!(payload.requires_native_backend_demag_tangent_provider);
            assert!(payload.periodic_airbox_delta_phi_dof_count > 0);
            assert!(!payload
                .periodic_airbox_magnetostatic_periodic_node_pairs
                .is_empty());
        }

        let mut periodic_without_pairs = supported.clone();
        periodic_without_pairs.spin_wave_bc =
            fullmag_ir::SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Periodic,
                boundary_pair_id: Some("x_faces".to_string()),
                pair_ids: Vec::new(),
                phase_convention: fullmag_ir::PhaseConventionIR::default(),
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            });
        assert!(
            super::production_gpu_frequency_response_rejection_reason(&periodic_without_pairs)
                .expect("periodic GPU response without mesh pairs should reject")
                .contains("periodic_boundary_pairs")
        );

        let mut periodic = periodic_without_pairs.clone();
        periodic.mesh.periodic_boundary_pairs = vec![fullmag_ir::MeshPeriodicBoundaryPairIR {
            pair_id: "x_faces".to_string(),
            source_marker: None,
            destination_marker: None,
            marker_a: 1,
            marker_b: 2,
            translation: Some([1.0, 0.0, 0.0]),
            tolerance: Some(1.0e-12),
            axis_hint: Some("x".to_string()),
            orientation: None,
            pairing_policy: None,
        }];
        periodic.mesh.periodic_node_pairs = vec![fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "x_faces".to_string(),
            node_a: 0,
            node_b: 1,
        }];
        assert!(
            super::production_gpu_frequency_response_rejection_reason(&periodic).is_none(),
            "valid k=0 static-periodic no-demag response should be executable on GPU"
        );
        #[cfg(feature = "fem-gpu")]
        {
            let payload = super::build_native_production_gpu_payload(&periodic)
                .expect("valid static-periodic GPU response should build a native payload");
            assert_eq!(payload.static_periodic_node_pairs.len(), 1);
            assert!(payload.floquet_periodic_pairs.is_empty());
        }

        let mut floquet = periodic.clone();
        floquet.equilibrium_magnetization = vec![[0.0, 0.0, 1.0]; 4];
        floquet.excitation.field_au_per_m = [1.0, 0.0, 0.0];
        floquet.spin_wave_bc =
            fullmag_ir::SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Floquet,
                boundary_pair_id: Some("x_faces".to_string()),
                pair_ids: Vec::new(),
                phase_convention: fullmag_ir::PhaseConventionIR::default(),
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            });
        floquet.k_sampling = Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [std::f64::consts::FRAC_PI_2, 0.0, 0.0],
        });
        assert!(
            super::production_gpu_frequency_response_rejection_reason(&floquet).is_none(),
            "valid nonzero-k Floquet no-demag response should be executable on the narrow GPU projection slice"
        );
        #[cfg(feature = "fem-gpu")]
        {
            let payload = super::build_native_production_gpu_payload(&floquet)
                .expect("valid nonzero-k Floquet GPU response should build a native payload");
            assert!(payload.static_periodic_node_pairs.is_empty());
            assert_eq!(payload.floquet_periodic_pairs.len(), 1);
            let g0 = floquet.gyromagnetic_ratio;
            assert!(payload.drive_tangent_real[0].abs() < 1.0e-12);
            assert!((payload.drive_tangent_real[1] + g0).abs() <= 1.0e-9 * g0);
            assert!(payload.drive_tangent_imag[0].abs() < 1.0e-12);
            assert!(payload.drive_tangent_imag[1].abs() < 1.0e-12);
            assert!(payload.drive_tangent_real[2].abs() < 1.0e-12);
            assert!(payload.drive_tangent_real[3].abs() <= 1.0e-9 * g0);
            assert!(payload.drive_tangent_imag[2].abs() < 1.0e-12);
            assert!((payload.drive_tangent_imag[3] - g0).abs() <= 1.0e-9 * g0);
        }

        #[cfg(feature = "fem-gpu")]
        {
            let mut floquet_airbox = qualified_periodic_airbox_frequency_response_plan();
            floquet_airbox.requested_device = fullmag_ir::ExecutionDevice::Gpu;
            floquet_airbox.spin_wave_bc = fullmag_ir::SpinWaveBoundaryConditionIR::Config(
                fullmag_ir::SpinWaveBoundaryConfigIR {
                    kind: fullmag_ir::SpinWaveBoundaryKindIR::Floquet,
                    boundary_pair_id: Some("x_faces".to_string()),
                    pair_ids: Vec::new(),
                    phase_convention: fullmag_ir::PhaseConventionIR::ExpMinusIKDotDeltaR,
                    surface_anisotropy_ks: None,
                    surface_anisotropy_axis: None,
                },
            );
            floquet_airbox.k_sampling = Some(fullmag_ir::KSamplingIR::Single {
                k_vector: [std::f64::consts::FRAC_PI_2, 0.0, 0.0],
            });
            floquet_airbox.magnetostatic_bc =
                fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox;
            floquet_airbox.periodic_constraint_sets = vec![
                fullmag_ir::PeriodicConstraintSetIR {
                    unknown_family: fullmag_ir::PeriodicUnknownFamilyIR::MagnetizationDynamic,
                    domain_scope: fullmag_ir::PeriodicDomainScopeIR::MagneticDomain,
                    pair_ids: vec!["x_faces".to_string()],
                    phase_policy: fullmag_ir::PeriodicPhasePolicyIR::BlochPhase {
                        phase_convention: fullmag_ir::PhaseConventionIR::ExpMinusIKDotDeltaR,
                        k_vector_rad_per_m: [std::f64::consts::FRAC_PI_2, 0.0, 0.0],
                        real_imag_mixing: true,
                    },
                    phase_loop_diagnostics: None,
                },
                fullmag_ir::PeriodicConstraintSetIR {
                    unknown_family:
                        fullmag_ir::PeriodicUnknownFamilyIR::MagnetostaticPotentialDynamic,
                    domain_scope: fullmag_ir::PeriodicDomainScopeIR::MagnetostaticDomainWithAir,
                    pair_ids: vec!["x_faces".to_string()],
                    phase_policy: fullmag_ir::PeriodicPhasePolicyIR::BlochPhase {
                        phase_convention: fullmag_ir::PhaseConventionIR::ExpMinusIKDotDeltaR,
                        k_vector_rad_per_m: [std::f64::consts::FRAC_PI_2, 0.0, 0.0],
                        real_imag_mixing: true,
                    },
                    phase_loop_diagnostics: None,
                },
            ];

            let payload = super::build_native_production_payload(&floquet_airbox)
                .expect("Floquet-airbox request should build a native metadata payload");
            assert!(payload.requires_floquet_airbox_dynamic_demag);
            assert_eq!(payload.magnetostatic_periodic_constraint_set_count, 1);
            assert_eq!(payload.periodic_airbox_delta_phi_dof_count, 3);
            assert_eq!(
                payload
                    .periodic_airbox_magnetostatic_periodic_node_pairs
                    .len(),
                1
            );
        }

        #[cfg(feature = "fem-gpu")]
        {
            let mut floquet_boundary_exchange = floquet.clone();
            floquet_boundary_exchange.mesh.nodes = vec![
                [0.0, 0.0, 0.0],
                [0.25, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [1.0, 0.0, 0.0],
                [0.75, 0.0, 0.0],
                [1.0, 1.0, 0.0],
                [1.0, 0.0, 1.0],
            ];
            floquet_boundary_exchange
                .mesh
                .set_tet4_cells(vec![[0, 1, 2, 3], [4, 5, 6, 7]]);
            floquet_boundary_exchange.equilibrium_magnetization = vec![[0.0, 0.0, 1.0]; 8];
            floquet_boundary_exchange.mesh.periodic_node_pairs =
                vec![fullmag_ir::MeshPeriodicNodePairIR {
                    pair_id: "x_faces".to_string(),
                    node_a: 0,
                    node_b: 4,
                }];

            let payload = super::build_native_production_gpu_payload(&floquet_boundary_exchange)
                .expect(
                    "Floquet GPU response with boundary exchange should build a native payload",
                );

            assert_eq!(payload.floquet_periodic_pairs.len(), 1);
            assert!(
                !payload
                    .exchange_edges
                    .iter()
                    .any(|edge| edge.node_i == 0 && edge.node_j == 4),
                "Floquet GPU exchange must couple periodic partners via equivalence-class projection, not synthetic duplicate seam edges"
            );
            let inv_w = payload
                .exchange_inv_mu0_ms_volume
                .as_ref()
                .expect("P1 exchange payload must include periodic-class volume weights");
            assert!(
                (inv_w[0] - inv_w[4]).abs() < 1.0e-12 * inv_w[0].abs(),
                "periodic partners must share merged equivalence-class inverse volume weight"
            );
        }

        #[cfg(feature = "fem-gpu")]
        {
            let mut periodic_airbox_exchange = qualified_periodic_airbox_frequency_response_plan();
            periodic_airbox_exchange.enable_exchange = true;
            periodic_airbox_exchange.mesh.nodes = vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [0.0, 0.0, -1.0],
            ];
            periodic_airbox_exchange.equilibrium_magnetization = vec![[1.0, 0.0, 0.0]; 5];
            periodic_airbox_exchange
                .mesh
                .set_tet4_cells(vec![[0, 1, 2, 3], [0, 1, 2, 4], [1, 2, 3, 4]]);
            periodic_airbox_exchange.mesh.element_markers = vec![1, 1, 0];

            let payload = super::build_native_production_cpu_payload(&periodic_airbox_exchange)
                .expect("periodic-airbox response should build exchange payload");

            assert_eq!(
                payload.exchange_edges.len(),
                9,
                "exchange graph must ignore air-volume elements even when all element nodes are magnetic interface nodes"
            );
            assert!(
                !payload
                    .exchange_edges
                    .iter()
                    .any(|edge| edge.node_i == 3 && edge.node_j == 4),
                "air-only bridge edge (3, 4) from marker=0 element must be excluded from magnetic exchange"
            );
        }

        let mut nonzero_k = supported.clone();
        nonzero_k.k_sampling = Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [1.0e6, 0.0, 0.0],
        });
        assert!(
            super::production_gpu_frequency_response_rejection_reason(&nonzero_k)
                .expect("nonzero-k must reject on GPU")
                .contains("nonzero-k")
        );
    }

    #[cfg(not(feature = "fem-native"))]
    #[test]
    fn periodic_airbox_response_without_native_solver_does_not_use_dense_validation() {
        let plan = qualified_periodic_airbox_frequency_response_plan();
        let unique_suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-periodic-airbox-no-native-{}-{}",
            std::process::id(),
            unique_suffix
        ));

        let err = super::execute_fem_frequency_response_validation(&plan, &output_dir, None, None)
            .expect_err("periodic-airbox response must not use dense validation fallback");

        assert!(
            err.message.contains("periodic_airbox_k0"),
            "{}",
            err.message
        );
        assert!(err.message.contains("native"), "{}", err.message);
        assert!(!output_dir
            .join("response/magnetic_response_sweep.v1.json")
            .exists());
        let _ = std::fs::remove_dir_all(output_dir);
    }

    #[test]
    fn frequency_response_solver_method_policy_rejects_unimplemented_runtime_engines() {
        let mut plan = minimal_frequency_response_plan();
        plan.solver_policy = Some(fullmag_ir::FrequencyResponseSolverPolicyIR {
            method: Some(fullmag_ir::FrequencyResponseSolverMethodIR::CpuSparseDirect),
            preconditioner: None,
            preconditioner_workspace_bytes: None,
            rtol: None,
            max_iterations: None,
            restart_iterations: None,
        });

        let reason = super::frequency_response_solver_method_rejection_reason(&plan)
            .expect("cpu_sparse_direct is not implemented yet");
        assert!(reason.contains("solver_method=cpu_sparse_direct"));
        assert!(reason.contains("not implemented in the current runtime"));

        plan.solver_policy = Some(fullmag_ir::FrequencyResponseSolverPolicyIR {
            method: Some(fullmag_ir::FrequencyResponseSolverMethodIR::GpuOperatorHostKrylov),
            preconditioner: None,
            preconditioner_workspace_bytes: None,
            rtol: None,
            max_iterations: None,
            restart_iterations: None,
        });
        let reason = super::frequency_response_solver_method_rejection_reason(&plan)
            .expect("GPU operator host Krylov requires requested GPU execution");
        assert!(reason.contains("requires requested device gpu"));

        plan.solver_policy = Some(fullmag_ir::FrequencyResponseSolverPolicyIR {
            method: Some(fullmag_ir::FrequencyResponseSolverMethodIR::DenseReference),
            preconditioner: None,
            preconditioner_workspace_bytes: None,
            rtol: None,
            max_iterations: None,
            restart_iterations: None,
        });
        let reason = super::frequency_response_solver_method_rejection_reason(&plan)
            .expect("dense_reference has no physical operator behind it");
        assert!(reason.contains("solver_method=dense_reference"));
    }

    #[test]
    fn dense_reference_request_fails_closed_before_writing_artifacts() {
        let mut plan = minimal_frequency_response_plan();
        plan.solver_policy = Some(fullmag_ir::FrequencyResponseSolverPolicyIR {
            method: Some(fullmag_ir::FrequencyResponseSolverMethodIR::DenseReference),
            preconditioner: None,
            preconditioner_workspace_bytes: None,
            rtol: None,
            max_iterations: None,
            restart_iterations: None,
        });
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-dense-reference-{}",
            uuid::Uuid::new_v4()
        ));

        let err = super::execute_fem_frequency_response_validation(&plan, &output_dir, None, None)
            .expect_err("dense_reference must not publish an artificial response");

        assert!(err.message.contains("solver method is unavailable"), "{}", err.message);
        assert!(err.message.contains("dense_reference"), "{}", err.message);
        assert!(!output_dir.exists());
    }

    #[test]
    fn uniaxial_anisotropy_with_nonuniform_ms_is_rejected_on_both_lanes() {
        let mut plan = minimal_frequency_response_plan();
        plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
        plan.mesh.nodes = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        plan.equilibrium_magnetization = vec![[1.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0; 3]];
        plan.material.uniaxial_anisotropy = Some(1.0e4);
        // The last node is air: its Ms must not matter.
        plan.material.ms_field = Some(vec![8.0e5, 8.0e5, 0.0]);
        assert!(plan.uniaxial_response_ms().is_ok());

        plan.material.ms_field = Some(vec![8.0e5, 7.0e5, 0.0]);
        for reason in [
            super::production_cpu_frequency_response_rejection_reason(&plan),
            super::production_gpu_frequency_response_rejection_reason(&plan),
        ] {
            assert!(reason.is_some_and(|reason| reason.contains("uniform magnetic Ms")));
        }

        plan.material.uniaxial_anisotropy = None;
        assert!(plan.uniaxial_response_ms().is_ok());
    }

    #[test]
    fn frequency_response_solver_method_policy_accepts_schur_only_for_airbox_slice() {
        let mut plan = minimal_frequency_response_plan();
        plan.solver_policy = Some(fullmag_ir::FrequencyResponseSolverPolicyIR {
            method: Some(fullmag_ir::FrequencyResponseSolverMethodIR::SchurReduced),
            preconditioner: None,
            preconditioner_workspace_bytes: None,
            rtol: None,
            max_iterations: None,
            restart_iterations: None,
        });
        let reason = super::frequency_response_solver_method_rejection_reason(&plan)
            .expect("Schur reduced requires an airbox Schur-capable request");
        assert!(reason.contains("magnetostatic_bc=periodic_airbox_k0"));

        let mut airbox = qualified_periodic_airbox_frequency_response_plan();
        airbox.solver_policy = Some(fullmag_ir::FrequencyResponseSolverPolicyIR {
            method: Some(fullmag_ir::FrequencyResponseSolverMethodIR::SchurReduced),
            preconditioner: None,
            preconditioner_workspace_bytes: None,
            rtol: None,
            max_iterations: None,
            restart_iterations: None,
        });
        assert!(super::frequency_response_solver_method_rejection_reason(&airbox).is_none());
    }

    #[test]
    fn frequency_response_execution_rejects_unimplemented_solver_method_before_fallback() {
        let mut plan = minimal_frequency_response_plan();
        plan.solver_policy = Some(fullmag_ir::FrequencyResponseSolverPolicyIR {
            method: Some(fullmag_ir::FrequencyResponseSolverMethodIR::CpuSparseDirect),
            preconditioner: None,
            preconditioner_workspace_bytes: None,
            rtol: None,
            max_iterations: None,
            restart_iterations: None,
        });
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-unimplemented-frequency-solver-method-{}",
            std::process::id()
        ));

        let err = super::execute_fem_frequency_response_validation(&plan, &output_dir, None, None)
            .expect_err("unimplemented frequency solver method should fail before fallback");

        assert!(err.message.contains("solver method is unavailable"));
        assert!(err.message.contains("cpu_sparse_direct"));
        let _ = std::fs::remove_dir_all(output_dir);
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn native_frequency_response_failure_message_preserves_native_and_json_statuses() {
        let message = super::native_frequency_response_failure_message(
            "native FEM production CPU frequency response failed",
            super::NativeFrequencyDomainStatus::SolveError,
            "singular block system",
            r#"{"schema_version":"frequency_domain_response_diagnostics.v1","status":"solve_error","total_iteration_count":256,"max_iterations_for_frequency":256,"relative_residual_l2_norm":0.75}"#,
            r#"{"schema_version":"frequency_domain_response_summary.v1","status":"solve_error"}"#,
        );

        assert!(message.contains("native_status=solve_error"));
        assert!(message.contains("diagnostics_status=solve_error"));
        assert!(message.contains("result_status=solve_error"));
        assert!(message.contains("total_iteration_count=256"));
        assert!(message.contains("max_iterations_for_frequency=256"));
        assert!(message.contains("relative_residual_l2_norm=0.75"));
        assert!(message.contains("singular block system"));
        assert!(!message.contains("artifact_error"));
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn native_production_cpu_payload_accepts_absent_static_zeeman_field() {
        let mut plan = minimal_frequency_response_plan();
        plan.mesh.nodes = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ];
        plan.mesh.set_tet4_cells(vec![[0, 1, 2, 3]]);
        plan.mesh.element_markers = vec![1];
        plan.equilibrium_magnetization = vec![[0.0, 0.0, 1.0]; 4];
        plan.external_field = None;

        let payload = super::build_native_production_cpu_payload(&plan)
            .expect("zero-Zeeman production CPU payload should build");
        assert_eq!(payload.h_ext_a_per_m, [0.0, 0.0, 0.0]);
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn native_production_cpu_payload_builds_tetra_dmi_elements() {
        let mut plan = minimal_frequency_response_plan();
        plan.mesh.nodes = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ];
        plan.mesh.set_tet4_cells(vec![[0, 1, 2, 3]]);
        plan.mesh.element_markers = vec![1];
        plan.equilibrium_magnetization = vec![[0.0, 0.0, 1.0]; 4];
        plan.excitation.field_au_per_m = [1.0, 0.5, 0.0];
        plan.interfacial_dmi = Some(1.0e-3);
        plan.dmi_interface_normal = Some([0.0, 0.0, 2.0]);
        plan.bulk_dmi = Some(-2.0e-3);

        let payload =
            super::build_native_production_cpu_payload(&plan).expect("DMI payload should build");
        assert_eq!(payload.dmi_elements.len(), 2);
        assert_eq!(
            payload.dmi_elements[0].kind,
            super::NativeDrivenFrequencyResponseDmiKind::Interfacial
        );
        assert_eq!(
            payload.dmi_elements[1].kind,
            super::NativeDrivenFrequencyResponseDmiKind::Bulk
        );
        assert_eq!(payload.dmi_elements[0].node_indices, [0, 1, 2, 3]);
        assert_eq!(payload.dmi_elements[0].shape, [0.25; 4]);
        assert_eq!(
            payload.dmi_elements[0].grad_shape,
            [-1.0, -1.0, -1.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]
        );
        assert!((payload.dmi_elements[0].weight - 1.0 / 6.0).abs() < 1.0e-15);
        assert_eq!(payload.dmi_elements[0].normal, [0.0, 0.0, 1.0]);
        assert_eq!(
            payload.dmi_lumped_mass.as_deref(),
            Some([1.0 / 24.0; 4].as_slice())
        );
        assert!(payload.dmi_ms_field.is_none());
        assert_eq!(payload.dmi_uniform_ms, 8.0e5);
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn native_production_payload_compacts_shared_domain_dmi_elements() {
        let mut plan = minimal_frequency_response_plan();
        plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
        plan.mesh.nodes = vec![
            [0.0, 0.0, 0.0],
            [3.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [3.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ];
        plan.mesh.set_tet4_cells(vec![[0, 2, 3, 5], [1, 2, 4, 5]]);
        plan.mesh.element_markers = vec![1, 0];
        plan.equilibrium_magnetization = vec![
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
        ];
        plan.material.ms_field = Some(vec![8.0e5, 1.0, 8.1e5, 8.2e5, 1.0, 8.3e5]);
        plan.bulk_dmi = Some(2.0e-3);
        plan.requested_device = fullmag_ir::ExecutionDevice::Gpu;

        let payload = super::build_native_production_gpu_payload(&plan)
            .expect("shared-domain DMI payload should build on compact magnetic nodes");

        assert_eq!(payload.magnetic_node_indices, vec![0, 2, 3, 5]);
        assert_eq!(payload.dmi_elements.len(), 1);
        assert_eq!(payload.dmi_elements[0].node_indices, [0, 1, 2, 3]);
        assert_eq!(
            payload.dmi_ms_field.as_deref(),
            Some([8.0e5, 8.1e5, 8.2e5, 8.3e5].as_slice())
        );
        assert_eq!(
            payload.dmi_lumped_mass.as_deref(),
            Some([1.0 / 24.0; 4].as_slice())
        );
    }

    #[test]
    fn frequency_response_solver_method_policy_accepts_gpu_sparse_direct_only_on_gpu() {
        let mut cpu_plan = minimal_frequency_response_plan();
        cpu_plan.requested_device = fullmag_ir::ExecutionDevice::Cpu;
        cpu_plan.solver_policy = Some(fullmag_ir::FrequencyResponseSolverPolicyIR {
            method: Some(fullmag_ir::FrequencyResponseSolverMethodIR::GpuSparseDirect),
            preconditioner: None,
            preconditioner_workspace_bytes: None,
            rtol: None,
            max_iterations: None,
            restart_iterations: None,
        });
        let cpu_reason = super::frequency_response_solver_method_rejection_reason(&cpu_plan)
            .expect("gpu_sparse_direct must be rejected on CPU");
        assert!(
            cpu_reason.contains("requires requested device gpu"),
            "unexpected CPU rejection reason: {cpu_reason}"
        );

        let mut gpu_plan = cpu_plan.clone();
        gpu_plan.requested_device = fullmag_ir::ExecutionDevice::Gpu;
        assert!(
            super::frequency_response_solver_method_rejection_reason(&gpu_plan).is_none(),
            "gpu_sparse_direct must be accepted on GPU without nonzero-k Floquet"
        );

        let mut gpu_periodic_airbox = gpu_plan.clone();
        gpu_periodic_airbox.magnetostatic_bc =
            fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0;
        assert!(
            super::frequency_response_solver_method_rejection_reason(&gpu_periodic_airbox)
                .is_none(),
            "gpu_sparse_direct must be accepted on GPU periodic_airbox_k0"
        );

        let mut gpu_floquet_airbox = gpu_plan.clone();
        gpu_floquet_airbox.magnetostatic_bc =
            fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox;
        assert!(
            super::frequency_response_solver_method_rejection_reason(&gpu_floquet_airbox)
                .is_none(),
            "gpu_sparse_direct must be accepted on GPU floquet_airbox"
        );

        let mut gpu_nonzero_k_floquet = gpu_plan.clone();
        gpu_nonzero_k_floquet.spin_wave_bc = fullmag_ir::SpinWaveBoundaryConditionIR::Config(
            fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Floquet,
                boundary_pair_id: Some("x_faces".to_string()),
                pair_ids: Vec::new(),
                phase_convention: fullmag_ir::PhaseConventionIR::default(),
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            },
        );
        gpu_nonzero_k_floquet.k_sampling = Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [1.0e6, 0.0, 0.0],
        });
        assert!(
            super::frequency_response_solver_method_rejection_reason(&gpu_nonzero_k_floquet)
                .is_none(),
            "gpu_sparse_direct must be accepted on GPU nonzero-k Floquet spin_wave_bc"
        );
    }

    #[test]
    fn frequency_response_diagnostics_preserve_cudss_and_auto_fallback_provenance() {
        let unique_suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-cudss-diag-provenance-{}-{}",
            std::process::id(),
            unique_suffix
        ));
        let diagnostics_dir = output_dir.join("response/diagnostics");
        let point_dir = output_dir.join("response/frequency_points");
        let manifest_dir = output_dir.join("frequency_domain");
        std::fs::create_dir_all(&diagnostics_dir).expect("create diagnostics dir");
        std::fs::create_dir_all(&point_dir).expect("create point dir");
        std::fs::create_dir_all(&manifest_dir).expect("create manifest dir");

        let seed_artifacts = || {
            std::fs::write(
                diagnostics_dir.join("solver.v1.json"),
                r#"{"schema_version":"frequency_domain_response_diagnostics.v1","status":"ok"}"#,
            )
            .expect("write solver.v1.json");
            std::fs::write(
                output_dir.join("response/diagnostics.v1.json"),
                r#"{"schema_version":"frequency_domain_response_diagnostics.v1","status":"ok"}"#,
            )
            .expect("write diagnostics.v1.json");
            std::fs::write(
                manifest_dir.join("manifest.v1.json"),
                r#"{"schema_version":"frequency_domain_manifest.v1","diagnostics":{"status":"ok"}}"#,
            )
            .expect("write manifest.v1.json");
            std::fs::write(
                point_dir.join("frequency_0000.json"),
                r#"{"frequency_hz":2.0e9}"#,
            )
            .expect("write frequency_0000.json");
        };

        seed_artifacts();
        let cudss_native_json = r#"{
            "resolved_solver_method": "gpu_sparse_direct_cudss",
            "direct_solver_package": "nvidia_cudss",
            "matrix_type": "general_complex_f64",
            "symbolic_analysis_count": 1,
            "numeric_factorization_count": 4,
            "estimated_peak_device_bytes": 1048576,
            "device_budget_bytes": 1073741824,
            "max_magnetic_relative_residual_l2": 1.2e-14,
            "max_poisson_relative_residual_l2": 3.4e-15,
            "gpu_device_resident_solver": true
        }"#;
        let cudss_prov = super::resolve_native_frequency_response_solver_provenance(
            cudss_native_json,
            "gpu_operator_host_krylov",
        );
        assert_eq!(cudss_prov.resolved_solver_method, "gpu_sparse_direct_cudss");
        super::patch_frequency_response_solver_diagnostics_with_native_provenance(
            &output_dir,
            None,
            None,
            Some("auto"),
            Some(cudss_prov.resolved_solver_method.as_str()),
            Some(&cudss_prov.extra_fields),
            None,
        )
        .expect("patch cuDSS diagnostics");
        let solver_doc: serde_json::Value = serde_json::from_slice(
            &std::fs::read(diagnostics_dir.join("solver.v1.json")).expect("read solver.v1.json"),
        )
        .expect("parse solver.v1.json");
        assert_eq!(solver_doc["requested_solver_method"], "auto");
        assert_eq!(solver_doc["resolved_solver_method"], "gpu_sparse_direct_cudss");
        assert_eq!(solver_doc["direct_solver_package"], "nvidia_cudss");
        assert_eq!(solver_doc["symbolic_analysis_count"], 1);
        assert_eq!(solver_doc["numeric_factorization_count"], 4);
        assert_eq!(solver_doc["gpu_device_resident_solver"], true);
        let manifest_doc: serde_json::Value = serde_json::from_slice(
            &std::fs::read(manifest_dir.join("manifest.v1.json")).expect("read manifest"),
        )
        .expect("parse manifest");
        assert_eq!(
            manifest_doc["diagnostics"]["resolved_solver_method"],
            "gpu_sparse_direct_cudss"
        );
        assert_eq!(
            manifest_doc["diagnostics"]["direct_solver_package"],
            "nvidia_cudss"
        );
        let point_doc: serde_json::Value = serde_json::from_slice(
            &std::fs::read(point_dir.join("frequency_0000.json")).expect("read point"),
        )
        .expect("parse point");
        assert_eq!(point_doc["resolved_solver_method"], "gpu_sparse_direct_cudss");
        assert_eq!(point_doc["direct_solver_package"], "nvidia_cudss");
        assert_eq!(point_doc["gpu_device_resident_solver"], true);

        seed_artifacts();
        let fallback_native_json = r#"{
            "resolved_solver_method": "gpu_operator_host_krylov",
            "solver_fallback_reason": "vram_budget_exceeded"
        }"#;
        let fallback_prov = super::resolve_native_frequency_response_solver_provenance(
            fallback_native_json,
            "gpu_operator_host_krylov",
        );
        assert_eq!(
            fallback_prov.resolved_solver_method,
            "gpu_operator_host_krylov"
        );
        super::patch_frequency_response_solver_diagnostics_with_native_provenance(
            &output_dir,
            None,
            None,
            Some("auto"),
            Some(fallback_prov.resolved_solver_method.as_str()),
            Some(&fallback_prov.extra_fields),
            None,
        )
        .expect("patch fallback diagnostics");
        let solver_fb: serde_json::Value = serde_json::from_slice(
            &std::fs::read(diagnostics_dir.join("solver.v1.json")).expect("read solver.v1.json"),
        )
        .expect("parse solver.v1.json");
        assert_eq!(
            solver_fb["resolved_solver_method"],
            "gpu_operator_host_krylov"
        );
        assert_eq!(solver_fb["solver_fallback_reason"], "vram_budget_exceeded");
        let point_fb: serde_json::Value = serde_json::from_slice(
            &std::fs::read(point_dir.join("frequency_0000.json")).expect("read point"),
        )
        .expect("parse point");
        assert_eq!(point_fb["solver_fallback_reason"], "vram_budget_exceeded");

        let default_prov = super::resolve_native_frequency_response_solver_provenance(
            "{}",
            "schur_reduced",
        );
        assert_eq!(default_prov.resolved_solver_method, "schur_reduced");
        assert!(default_prov.extra_fields.is_empty());

        let _ = std::fs::remove_dir_all(output_dir);
    }
}

/// Evaluate the complex spatial RF field h_omega(r_i) in A/m on all mesh nodes
/// (Note 0831, eq-fem-localized-rf-source; Audit §6.1):
///   h_omega(r) = h_0 * g(r - r_s) * exp(i [k_src . (r - r_s) + phase_rad]).
pub fn evaluate_localized_rf_source_field(
    node_positions_m: &[[f64; 3]],
    excitation: &fullmag_ir::FrequencyExcitationIR,
) -> Vec<[Complex64; 3]> {
    node_positions_m
        .iter()
        .map(|&pos| {
            let (env, k_phase) = match excitation.spatial_profile.as_ref() {
                Some(profile) => profile.evaluate_envelope_and_phase(pos),
                None => (1.0, 0.0),
            };
            let phase = Complex64::from_polar(env, excitation.phase_rad + k_phase);
            [
                phase * excitation.field_au_per_m[0],
                phase * excitation.field_au_per_m[1],
                phase * excitation.field_au_per_m[2],
            ]
        })
        .collect()
}

/// Canonical weak-form LLG tangent RF right-hand side assembly (Note 0831, eq-fem-localized-rf-driven-response):
///   b_i = V_i * T_i^T [ -gamma_0 * (m_{0,i} x h_omega(r_i)) ]  (units: m^3 * rad/s in tangent coordinates).
/// Resolves Note 0831 R2 explicitly with exact sign, torque cross-product, and nodal FEM mass metric.
pub fn assemble_llg_tangent_rf_rhs(
    equilibrium_m0: &[[f64; 3]],
    h_omega_a_per_m: &[[Complex64; 3]],
    node_volumes_m3: &[f64],
    gamma0_m_per_a_s: f64,
) -> Result<Vec<Complex64>, RunError> {
    let n = equilibrium_m0.len();
    if h_omega_a_per_m.len() != n || node_volumes_m3.len() != n {
        return Err(RunError {
            message: "assemble_llg_tangent_rf_rhs requires matching equilibrium, field, and volume counts"
                .to_string(),
        });
    }
    let mut rhs = Vec::with_capacity(2 * n);
    for idx in 0..n {
        let m0 = equilibrium_m0[idx];
        let (e1, e2) = tangent_basis(m0).ok_or_else(|| RunError {
            message: format!("non-unit or invalid equilibrium m0 at node {idx}"),
        })?;
        let h = h_omega_a_per_m[idx];
        // torque = -gamma0 * (m0 x h_omega)
        let cross = [
            m0[1] * h[2] - m0[2] * h[1],
            m0[2] * h[0] - m0[0] * h[2],
            m0[0] * h[1] - m0[1] * h[0],
        ];
        let scale = -gamma0_m_per_a_s * node_volumes_m3[idx];
        let b1 = (cross[0] * e1[0] + cross[1] * e1[1] + cross[2] * e1[2]) * scale;
        let b2 = (cross[0] * e2[0] + cross[1] * e2[1] + cross[2] * e2[2]) * scale;
        rhs.push(b1);
        rhs.push(b2);
    }
    Ok(rhs)
}

/// Modal expansion driven response q_drive(omega) = sum_n v_n (u_n^\dagger b) / (i*omega - lambda_n)
/// assuming biorthonormal left/right eigenvectors u_n^\dagger B_alpha v_m = delta_{nm} (Audit §6.2).
pub fn evaluate_modal_expansion_driven_response(
    omega_rad_s: f64,
    eigenvalues: &[Complex64],
    right_modes: &[Vec<Complex64>],
    left_modes: &[Vec<Complex64>],
    b_rhs: &[Complex64],
) -> Result<Vec<Complex64>, RunError> {
    let n_modes = eigenvalues.len();
    if right_modes.len() != n_modes || left_modes.len() != n_modes {
        return Err(RunError {
            message: "modal expansion requires matching eigenvalue, left-mode, and right-mode counts"
                .to_string(),
        });
    }
    let dim = b_rhs.len();
    let mut q_drive = vec![Complex64::new(0.0, 0.0); dim];
    let i_omega = Complex64::new(0.0, omega_rad_s);
    for m in 0..n_modes {
        if right_modes[m].len() != dim || left_modes[m].len() != dim {
            return Err(RunError {
                message: format!("mode {m} dimension does not match RHS dimension {dim}"),
            });
        }
        let denom = i_omega - eigenvalues[m];
        if denom.norm() <= 1.0e-30 {
            continue;
        }
        let mut proj = Complex64::new(0.0, 0.0);
        for k in 0..dim {
            proj += left_modes[m][k].conj() * b_rhs[k];
        }
        let coeff = proj / denom;
        for k in 0..dim {
            q_drive[k] += right_modes[m][k] * coeff;
        }
    }
    Ok(q_drive)
}

/// Exact analytical circular-drive response of an isotropic macrospin saturated along +z
/// under static field B_0 > 0, Gilbert damping alpha > 0, and circular RF drive b_0 (T)
/// (Audit §9): psi(omega) = -i |gamma| b_0 / [(1 - i alpha) i omega - i |gamma| B_0].
pub fn isotropic_macrospin_circular_response(
    omega_rad_s: f64,
    gamma_rad_per_s_t: f64,
    b0_t: f64,
    alpha: f64,
    b_rf_t: f64,
) -> Complex64 {
    let i = Complex64::new(0.0, 1.0);
    let num = -i * gamma_rad_per_s_t.abs() * b_rf_t;
    let denom = Complex64::new(1.0, -alpha) * (i * omega_rad_s)
        - i * (gamma_rad_per_s_t.abs() * b0_t);
    num / denom
}

#[cfg(test)]
mod localized_rf_audit_tests {
    use super::*;

    #[test]
    fn localized_rf_matches_linear_time_response() {
        // Part A: Isotropic macrospin analytical oracle (Audit §9) vs direct damped LLG RK4 time integration
        // + h_0 vs h_0/2 linearity gate.
        let gamma_abs = 2.0 * std::f64::consts::PI * 28.0e9; // rad / (s * T)
        let b0_t = 0.10; // T -> f_0 = 2.8 GHz
        let alpha = 0.05;
        let omega = 2.0 * std::f64::consts::PI * 2.95e9; // slightly off resonance
        let b_rf_full = 1.0e-5; // 10 uT linear regime
        let b_rf_half = 0.5 * b_rf_full;

        let integrate_macrospin_steady_psi = |b_rf: f64| -> Complex64 {
            let dt = 2.0e-13_f64; // 0.2 ps
            let total_time = 25.0e-9_f64;
            let n_steps = (total_time / dt).round() as usize;
            let steady_start = (18.0e-9 / dt).round() as usize;
            let mut m = [0.0_f64, 0.0_f64, 1.0_f64];
            let llg_rhs = |state: [f64; 3], t: f64| -> [f64; 3] {
                let b = [b_rf * (omega * t).cos(), b_rf * (omega * t).sin(), b0_t];
                let mxb = [
                    state[1] * b[2] - state[2] * b[1],
                    state[2] * b[0] - state[0] * b[2],
                    state[0] * b[1] - state[1] * b[0],
                ];
                let mxmxb = [
                    state[1] * mxb[2] - state[2] * mxb[1],
                    state[2] * mxb[0] - state[0] * mxb[2],
                    state[0] * mxb[1] - state[1] * mxb[0],
                ];
                let pre = -gamma_abs / (1.0 + alpha * alpha);
                [
                    pre * (mxb[0] + alpha * mxmxb[0]),
                    pre * (mxb[1] + alpha * mxmxb[1]),
                    pre * (mxb[2] + alpha * mxmxb[2]),
                ]
            };
            let mut demod_sum = Complex64::new(0.0, 0.0);
            let mut demod_count = 0_usize;
            for step in 0..n_steps {
                let t = step as f64 * dt;
                if step >= steady_start {
                    let psi_t = Complex64::new(m[0], m[1]);
                    let carrier_conj = Complex64::from_polar(1.0, -omega * t);
                    demod_sum += psi_t * carrier_conj;
                    demod_count += 1;
                }
                let k1 = llg_rhs(m, t);
                let m2 = [
                    m[0] + 0.5 * dt * k1[0],
                    m[1] + 0.5 * dt * k1[1],
                    m[2] + 0.5 * dt * k1[2],
                ];
                let k2 = llg_rhs(m2, t + 0.5 * dt);
                let m3 = [
                    m[0] + 0.5 * dt * k2[0],
                    m[1] + 0.5 * dt * k2[1],
                    m[2] + 0.5 * dt * k2[2],
                ];
                let k3 = llg_rhs(m3, t + 0.5 * dt);
                let m4 = [m[0] + dt * k3[0], m[1] + dt * k3[1], m[2] + dt * k3[2]];
                let k4 = llg_rhs(m4, t + dt);
                for a in 0..3 {
                    m[a] += (dt / 6.0) * (k1[a] + 2.0 * k2[a] + 2.0 * k3[a] + k4[a]);
                }
                let norm = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt();
                for a in 0..3 {
                    m[a] /= norm;
                }
            }
            demod_sum / (demod_count as f64)
        };

        let psi_analytic_full =
            isotropic_macrospin_circular_response(omega, gamma_abs, b0_t, alpha, b_rf_full);
        let psi_time_full = integrate_macrospin_steady_psi(b_rf_full);
        let psi_time_half = integrate_macrospin_steady_psi(b_rf_half);
        let rel_err = (psi_time_full - psi_analytic_full).norm() / psi_analytic_full.norm();
        assert!(
            rel_err < 5.0e-3,
            "macrospin time response must match analytic oracle in amplitude and phase: rel_err={rel_err}"
        );
        // Linearity check: scaling b_rf by 1/2 scales steady-state complex response by 1/2
        let lin_err = (2.0 * psi_time_half - psi_time_full).norm() / psi_time_full.norm();
        assert!(
            lin_err < 1.0e-4,
            "macrospin h_0 vs h_0/2 linearity check failed: lin_err={lin_err}"
        );

        // Part B: a finite-volume Neumann strip. Compare the complex harmonic
        // response from the modal resolvent with a direct real-valued LLG time
        // integration in the same resolved DCT-II subspace.
        let lx = 400.0e-9_f64;
        let a_ex = 13.0e-12_f64;
        let ms = 800.0e3_f64;
        let b_bias = 0.1_f64;
        let n_cells = 64_usize;
        let n_modes = n_cells;
        let dx = lx / n_cells as f64;
        let width_m = 50.0e-9_f64;
        let thickness_m = 2.0e-9_f64;
        let area_m2 = width_m * thickness_m;
        let cell_volume_m3 = dx * area_m2;
        let positions: Vec<[f64; 3]> = (0..n_cells)
            .map(|i| [(i as f64 + 0.5) * dx, 0.0, 0.0])
            .collect();
        let volumes = vec![cell_volume_m3; n_cells];
        let m0 = vec![[0.0, 0.0, 1.0]; n_cells];
        let gamma0 = gamma_abs * fullmag_ir::MU_0_T_M_PER_A;
        let center_x = 0.37 * lx;
        let alpha_strip = 0.05;
        let excitation = fullmag_ir::FrequencyExcitationIR {
            field_au_per_m: fullmag_ir::field_tesla_to_a_per_m([1.0e-5, 0.0, 0.0]),
            phase_rad: 0.41,
            spatial_profile: Some(fullmag_ir::SpatialRfProfileIR::GaussianSpot {
                center_m: [center_x, 0.0, 0.0],
                sigma_m: 30.0e-9,
                k_src_rad_per_m: [4.0e6, 0.0, 0.0],
                region_id: None,
            }),
        };
        let h_omega = evaluate_localized_rf_source_field(&positions, &excitation);
        let b_rhs = assemble_llg_tangent_rf_rhs(&m0, &h_omega, &volumes, gamma0).unwrap();
        let probe = n_cells * 3 / 8;
        assert!(
            h_omega[probe][0].im.abs() > 0.0,
            "source phase must be retained"
        );
        assert!(
            b_rhs[2 * probe].norm() < 1.0e-28,
            "x RHS must vanish for an x-polarized field and m0=+z"
        );
        let expected_y_rhs = h_omega[probe][0] * (-gamma0 * volumes[probe]);
        assert!(
            (b_rhs[2 * probe + 1] - expected_y_rhs).norm() < 1.0e-12 * expected_y_rhs.norm(),
            "m0 x h sign must give b_y = -gamma0*V*h_x"
        );

        // Cell-centred cosine modes diagonalize the Neumann second difference:
        // -Delta_n = 4/dx^2 sin^2(n*pi/(2*N)). The mode metric uses the
        // physical cell volume, so the right vectors below are volume-normalized.
        let mut mode_shapes = Vec::with_capacity(n_cells);
        let mut omega_modes = Vec::with_capacity(n_cells);
        let mut drive_modes = Vec::with_capacity(n_cells);
        for n in 0..n_cells {
            let kn = n as f64 * std::f64::consts::PI / lx;
            let norm = if n == 0 {
                (1.0 / lx).sqrt()
            } else {
                (2.0 / lx).sqrt()
            };
            let shape: Vec<f64> = positions.iter().map(|p| norm * (kn * p[0]).cos()).collect();
            let discrete_k2 = 4.0 / (dx * dx)
                * (n as f64 * std::f64::consts::PI / (2.0 * n_cells as f64))
                    .sin()
                    .powi(2);
            let stiffness_t = b_bias + (2.0 * a_ex / ms) * discrete_k2;
            let omega_n = gamma_abs * stiffness_t;
            let mut modal_drive = [Complex64::new(0.0, 0.0); 2];
            for i in 0..n_cells {
                modal_drive[0] += shape[i] * dx * (b_rhs[2 * i] / volumes[i]);
                modal_drive[1] += shape[i] * dx * (b_rhs[2 * i + 1] / volumes[i]);
            }
            mode_shapes.push(shape);
            omega_modes.push(omega_n);
            drive_modes.push(modal_drive);
        }

        // Keep the independent spatial selection-rule check: a centred real
        // Gaussian with no carrier cannot excite odd Neumann modes, while
        // translating it off centre gives n=1 a finite overlap.
        let spot_mode_couplings = |spot_center_x: f64| -> Vec<f64> {
            let spot = fullmag_ir::FrequencyExcitationIR {
                field_au_per_m: fullmag_ir::field_tesla_to_a_per_m([1.0e-5, 0.0, 0.0]),
                phase_rad: 0.0,
                spatial_profile: Some(fullmag_ir::SpatialRfProfileIR::GaussianSpot {
                    center_m: [spot_center_x, 0.0, 0.0],
                    sigma_m: 30.0e-9,
                    k_src_rad_per_m: [0.0, 0.0, 0.0],
                    region_id: None,
                }),
            };
            let field = evaluate_localized_rf_source_field(&positions, &spot);
            let rhs = assemble_llg_tangent_rf_rhs(&m0, &field, &volumes, gamma0).unwrap();
            mode_shapes
                .iter()
                .take(4)
                .map(|shape| {
                    let mut overlap = Complex64::new(0.0, 0.0);
                    for i in 0..n_cells {
                        overlap += shape[i] * rhs[2 * i + 1];
                    }
                    overlap.norm()
                })
                .collect()
        };
        let centered = spot_mode_couplings(0.5 * lx);
        let offset = spot_mode_couplings(0.25 * lx);
        assert!(centered[0] > 0.0 && centered[2] > 0.0);
        assert!(centered[1] < 1.0e-12 * centered[0] && centered[3] < 1.0e-12 * centered[0]);
        assert!(offset[1] > 0.3 * offset[0]);

        let mut eigenvalues = Vec::with_capacity(2 * n_modes);
        let mut right_modes = Vec::with_capacity(2 * n_modes);
        let mut left_modes = Vec::with_capacity(2 * n_modes);
        for n in 0..n_modes {
            let omega_n = omega_modes[n];
            for branch_sign in [1.0_f64, -1.0_f64] {
                // For J=[[0,-1],[1,0]], the +i branch is (1,-i), not (1,+i).
                // B_alpha = V*(I-alpha*J), hence u^H B_alpha v = 1 when
                // u=v/conj(1-i*alpha*branch_sign).
                let right_scale = 1.0 / (2.0 * area_m2).sqrt();
                let mut right = vec![Complex64::new(0.0, 0.0); 2 * n_cells];
                for i in 0..n_cells {
                    let value = mode_shapes[n][i] * right_scale;
                    right[2 * i] = Complex64::new(value, 0.0);
                    right[2 * i + 1] = Complex64::new(0.0, -branch_sign * value);
                }
                let beta = Complex64::new(1.0, -alpha_strip * branch_sign);
                let left: Vec<Complex64> = right.iter().map(|value| *value / beta.conj()).collect();
                eigenvalues.push(Complex64::new(
                    -alpha_strip * omega_n / (1.0 + alpha_strip * alpha_strip),
                    branch_sign * omega_n / (1.0 + alpha_strip * alpha_strip),
                ));
                right_modes.push(right);
                left_modes.push(left);
            }
        }

        let omega_drive = omega_modes[1];
        let q_modal = evaluate_modal_expansion_driven_response(
            omega_drive,
            &eigenvalues,
            &right_modes,
            &left_modes,
            &b_rhs,
        )
        .unwrap();

        // Integrate B_alpha*qdot = L*q + b(t) directly in real tangent
        // coordinates, where L=omega_n*J and b=-gamma0*J*h. Sampling a
        // whole number of drive periods makes 2*<q(t)exp(-i*omega*t)> the
        // phase-sensitive complex phasor of the real time trace.
        let samples_per_cycle = 1024_usize;
        let warmup_cycles = 64_usize;
        let measure_cycles = 24_usize;
        let period = std::f64::consts::TAU / omega_drive;
        let dt = period / samples_per_cycle as f64;
        let warmup_steps = warmup_cycles * samples_per_cycle;
        let total_steps = (warmup_cycles + measure_cycles) * samples_per_cycle;
        let carriers: Vec<[Complex64; 3]> = (0..total_steps)
            .map(|step| {
                let t = step as f64 * dt;
                [
                    Complex64::from_polar(1.0, omega_drive * t),
                    Complex64::from_polar(1.0, omega_drive * (t + 0.5 * dt)),
                    Complex64::from_polar(1.0, omega_drive * (t + dt)),
                ]
            })
            .collect();
        let mut q_time_modes = vec![[Complex64::new(0.0, 0.0); 2]; n_modes];
        for n in 0..n_modes {
            let omega_n = omega_modes[n];
            let drive = drive_modes[n];
            let llg_rhs = |state: [f64; 2], carrier: Complex64| -> [f64; 2] {
                let force_x = (drive[0] * carrier).re;
                let force_y = (drive[1] * carrier).re;
                let lx = -omega_n * state[1] + force_x;
                let ly = omega_n * state[0] + force_y;
                [
                    (lx - alpha_strip * ly) / (1.0 + alpha_strip * alpha_strip),
                    (alpha_strip * lx + ly) / (1.0 + alpha_strip * alpha_strip),
                ]
            };
            let mut state = [0.0_f64, 0.0_f64];
            let mut demod = [Complex64::new(0.0, 0.0); 2];
            for step in 0..total_steps {
                let [carrier, carrier_half, carrier_next] = carriers[step];
                if step >= warmup_steps {
                    demod[0] += state[0] * carrier.conj();
                    demod[1] += state[1] * carrier.conj();
                }
                let k1 = llg_rhs(state, carrier);
                let q2 = [state[0] + 0.5 * dt * k1[0], state[1] + 0.5 * dt * k1[1]];
                let k2 = llg_rhs(q2, carrier_half);
                let q3 = [state[0] + 0.5 * dt * k2[0], state[1] + 0.5 * dt * k2[1]];
                let k3 = llg_rhs(q3, carrier_half);
                let q4 = [state[0] + dt * k3[0], state[1] + dt * k3[1]];
                let k4 = llg_rhs(q4, carrier_next);
                for axis in 0..2 {
                    state[axis] +=
                        (dt / 6.0) * (k1[axis] + 2.0 * k2[axis] + 2.0 * k3[axis] + k4[axis]);
                }
            }
            let scale = 2.0 / (measure_cycles * samples_per_cycle) as f64;
            q_time_modes[n] = [demod[0] * scale, demod[1] * scale];
        }

        let mut error_power = 0.0;
        let mut response_power = 0.0;
        for i in 0..n_cells {
            let mut q_time_x = Complex64::new(0.0, 0.0);
            let mut q_time_y = Complex64::new(0.0, 0.0);
            for n in 0..n_modes {
                q_time_x += mode_shapes[n][i] * q_time_modes[n][0];
                q_time_y += mode_shapes[n][i] * q_time_modes[n][1];
            }
            for (computed, integrated) in
                [(q_modal[2 * i], q_time_x), (q_modal[2 * i + 1], q_time_y)]
            {
                error_power += (computed - integrated).norm_sqr();
                response_power += integrated.norm_sqr();
            }
        }
        let rel_err = (error_power / response_power).sqrt();
        assert!(
            rel_err < 1.0e-2,
            "localized strip response must match linear-time LLG in complex amplitude and phase: rel_err={rel_err}"
        );
    }

    #[cfg(feature = "fem-native")]
    fn single_cube_tet4_frequency_response_plan(
        edge_length_m: f64,
        h_ext_z_a_per_m: f64,
        ku1_j_per_m3: Option<f64>,
        requested_device: fullmag_ir::ExecutionDevice,
        frequencies_hz: Vec<f64>,
    ) -> fullmag_ir::FemFrequencyResponsePlanIR {
        let l = edge_length_m;
        let nodes = vec![
            [0.0, 0.0, 0.0],
            [l, 0.0, 0.0],
            [l, l, 0.0],
            [0.0, l, 0.0],
            [0.0, 0.0, l],
            [l, 0.0, l],
            [l, l, l],
            [0.0, l, l],
        ];
        // Kuhn decomposition of the cube into 6 positive-volume P1 tetrahedra.
        let tets = vec![
            [0, 1, 2, 6],
            [0, 2, 3, 6],
            [0, 3, 7, 6],
            [0, 7, 4, 6],
            [0, 4, 5, 6],
            [0, 5, 1, 6],
        ];
        let mut plan = tests::minimal_frequency_response_plan();
        plan.mesh.nodes = nodes;
        plan.mesh.set_tet4_cells(tets);
        plan.mesh.element_markers = vec![1; 6];
        plan.equilibrium_magnetization = vec![[0.0, 0.0, 1.0]; 8];
        plan.material.saturation_magnetisation = 8.0e5;
        plan.material.exchange_stiffness = 1.3e-11;
        plan.material.damping = 0.05;
        plan.material.uniaxial_anisotropy = ku1_j_per_m3;
        plan.material.anisotropy_axis = ku1_j_per_m3.map(|_| [0.0, 0.0, 1.0]);
        plan.external_field = Some([0.0, 0.0, h_ext_z_a_per_m]);
        plan.excitation.field_au_per_m = [10.0, 0.0, 0.0];
        plan.excitation.phase_rad = 0.0;
        plan.enable_exchange = true;
        plan.enable_demag = false;
        plan.demag_realization = None;
        plan.damping_policy = fullmag_ir::EigenDampingPolicyIR::Include;
        plan.requested_device = requested_device;
        plan.frequencies_hz.values_hz = frequencies_hz;
        plan
    }

    #[cfg(feature = "fem-native")]
    #[test]
    fn native_production_cpu_kittel_susceptibility_power_and_anisotropy_match_analytical_llg() {
        check_native_kittel_against_analytical_llg(fullmag_ir::ExecutionDevice::Cpu);
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn native_production_gpu_kittel_susceptibility_power_and_anisotropy_match_analytical_llg() {
        check_native_kittel_against_analytical_llg(fullmag_ir::ExecutionDevice::Gpu);
    }

    #[cfg(feature = "fem-native")]
    fn check_native_kittel_against_analytical_llg(device: fullmag_ir::ExecutionDevice) {
        // The reference must use the gamma0 of the plan, not another rounding.
        let gamma0 = tests::minimal_frequency_response_plan().gyromagnetic_ratio;
        let ms = 8.0e5_f64;
        let alpha = 0.05_f64;
        let h0 = 8.0e4_f64;
        let h_rf = 10.0_f64;
        let f_res = gamma0 * h0 / std::f64::consts::TAU;
        let f_dc = 1.0e-3 * f_res;

        {
            let plan = single_cube_tet4_frequency_response_plan(
                10.0e-9,
                h0,
                None,
                device,
                vec![f_dc, f_res],
            );
            let output_dir = std::env::temp_dir().join(format!(
                "fullmag-runner-native-kittel-{:?}-{}",
                device,
                uuid::Uuid::new_v4()
            ));
            let executed =
                execute_fem_frequency_response_validation(&plan, &output_dir, None, None)
                    .expect("native FEM production frequency response must execute cleanly");
            assert_eq!(executed.result.status, RunStatus::Completed);

            let sweep: serde_json::Value = serde_json::from_slice(
                &std::fs::read(output_dir.join("response/magnetic_response_sweep.v1.json"))
                    .expect("v1 sweep artifact must exist"),
            )
            .expect("valid v1 sweep JSON");
            let points = sweep["points"].as_array().expect("points array");
            assert_eq!(points.len(), 2);

            // The plan sets no tolerance. The report must show the applied
            // solver default, and every residual must meet it.
            let solver: serde_json::Value = serde_json::from_slice(
                &std::fs::read(output_dir.join("response/diagnostics/solver.v1.json"))
                    .expect("solver diagnostics must exist"),
            )
            .expect("valid solver diagnostics JSON");
            assert_eq!(solver["solver_relative_tolerance"], 1.0e-6);
            for point in points {
                let residual = point["relative_residual_l2_norm"]
                    .as_f64()
                    .expect("point residual");
                assert!(residual <= 1.0e-6, "residual {residual} exceeds the default");
            }

            // DC point: Re(chi_xx(0)) = +Ms / H0 > 0
            let chi_dc_re = points[0]["susceptibility_tensor"][0][0]
                .as_f64()
                .expect("DC susceptibility real");
            let expected_dc = ms / h0;
            assert!(
                (chi_dc_re - expected_dc).abs() / expected_dc < 1.0e-3,
                "device={device:?}: DC Re(chi_xx)={chi_dc_re}, expected={expected_dc}"
            );

            // Resonance point: Im(chi_xx(w0)) = -Ms / (2 * alpha * H0) < 0 under exp(+i*omega*t),
            // and physical absorbed power density P_abs = 0.5 * mu0 * w0 * (-Im(chi)) * h_rf^2 > 0 [W/m^3].
            let chi_res_im = points[1]["susceptibility_tensor"][0][1]
                .as_f64()
                .expect("res susceptibility imag");
            let expected_res_im = -ms / (2.0 * alpha * h0);
            assert!(
                chi_res_im < 0.0
                    && (chi_res_im - expected_res_im).abs() / expected_res_im.abs() < 2.0e-2,
                "device={device:?}: res Im(chi_xx)={chi_res_im}, expected={expected_res_im}"
            );

            let p_abs = points[1]["absorbed_power_density"]
                .as_f64()
                .expect("physical absorbed power density");
            let omega_res = std::f64::consts::TAU * f_res;
            let expected_p_abs = 0.5 * crate::MU0 * omega_res * (-expected_res_im) * h_rf * h_rf;
            assert!(
                p_abs > 0.0 && (p_abs - expected_p_abs).abs() / expected_p_abs < 2.0e-2,
                "device={device:?}: P_abs={p_abs} W/m^3, expected={expected_p_abs} W/m^3"
            );
            assert_eq!(
                points[1]["absorbed_power_density_provenance"]["units"],
                "W/m^3"
            );
            assert_eq!(
                points[1]["absorbed_power_density_provenance"]["physical_power_density"],
                true
            );
            assert_eq!(
                points[1]["susceptibility_tensor_provenance"]["volume_weighted"],
                true
            );
            let _ = std::fs::remove_dir_all(output_dir);
        }

        // Compare Ku1 with the macrospin solution. Stiffness fields along x and
        // y are H0 + H_k for u || m0, and H0 - H_k and H0 for u || x. A power
        // ratio is not enough: it also passes when H_k is counted twice.
        for (ku1, axis) in [
            (5.0e4_f64, [0.0, 0.0, 1.0]),
            (-2.0e4, [0.0, 0.0, 1.0]),
            (-2.0e4, [1.0, 0.0, 0.0]),
        ] {
            let h_k = 2.0 * ku1 / (crate::MU0 * ms);
            let (h_x, h_y) = if axis[2] == 1.0 {
                (h0 + h_k, h0 + h_k)
            } else {
                (h0 - h_k, h0)
            };
            let f_ku = gamma0 * (h_x * h_y).sqrt() / std::f64::consts::TAU;
            let frequencies = [f_res, f_ku];
            {
                let mut plan_aniso = single_cube_tet4_frequency_response_plan(
                    10.0e-9,
                    h0,
                    Some(ku1),
                    device,
                    frequencies.to_vec(),
                );
                plan_aniso.material.anisotropy_axis = Some(axis);
                let output_dir = tempfile::tempdir().unwrap();
                let executed = execute_fem_frequency_response_validation(
                    &plan_aniso,
                    output_dir.path(),
                    None,
                    None,
                )
                .expect("native FEM anisotropy sweep must execute cleanly");
                assert_eq!(executed.result.status, RunStatus::Completed);
                let sweep: serde_json::Value = serde_json::from_slice(
                    &std::fs::read(
                        output_dir
                            .path()
                            .join("response/magnetic_response_sweep.v1.json"),
                    )
                    .unwrap(),
                )
                .unwrap();
                for (index, frequency) in frequencies.into_iter().enumerate() {
                    let context = format!("{device:?} Ku1={ku1} axis={axis:?} f={frequency}");
                    let omega = std::f64::consts::TAU * frequency;
                    let d_x = Complex64::new(gamma0 * h_x, alpha * omega);
                    let d_y = Complex64::new(gamma0 * h_y, alpha * omega);
                    let expected_chi = gamma0 * ms * d_y / (d_x * d_y - omega * omega);
                    let point = &sweep["points"][index];
                    let entry = &point["susceptibility_tensor"][0];
                    let chi =
                        Complex64::new(entry[0].as_f64().unwrap(), entry[1].as_f64().unwrap());
                    assert!(
                        (chi - expected_chi).norm() < 1.0e-3 * expected_chi.norm(),
                        "{context}: chi={chi:?}, expected {expected_chi:?}"
                    );
                    let expected_p = -0.5 * crate::MU0 * omega * expected_chi.im * h_rf * h_rf;
                    let p_abs = point["absorbed_power_density"].as_f64().unwrap();
                    assert!(
                        (p_abs / expected_p - 1.0).abs() < 1.0e-3,
                        "{context}: P_abs={p_abs}, expected {expected_p}"
                    );
                }
            }
        }
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn exact_p1_tet4_exchange_weights_scale_as_inverse_length_squared() {
        let plan_1x = single_cube_tet4_frequency_response_plan(
            10.0e-9,
            8.0e4,
            None,
            fullmag_ir::ExecutionDevice::Cpu,
            vec![1.0e9],
        );
        let plan_2x = single_cube_tet4_frequency_response_plan(
            20.0e-9,
            8.0e4,
            None,
            fullmag_ir::ExecutionDevice::Cpu,
            vec![1.0e9],
        );
        let p1 = super::build_native_production_cpu_payload(&plan_1x).expect("1x payload");
        let p2 = super::build_native_production_cpu_payload(&plan_2x).expect("2x payload");
        let w1 = p1.exchange_inv_mu0_ms_volume.as_ref().expect("1x inv_w");
        let w2 = p2.exchange_inv_mu0_ms_volume.as_ref().expect("2x inv_w");
        assert_eq!(p1.exchange_edges.len(), p2.exchange_edges.len());
        // Physical exchange operator coefficient w_i * s_ij scales as (1/V) * (V/L^2) = 1/L^2.
        for (e1, e2) in p1.exchange_edges.iter().zip(p2.exchange_edges.iter()) {
            assert_eq!(e1.node_i, e2.node_i);
            assert_eq!(e1.node_j, e2.node_j);
            let coeff1 = w1[e1.node_i as usize] * e1.stiffness;
            let coeff2 = w2[e2.node_i as usize] * e2.stiffness;
            if coeff1.abs() > 1.0e-12 {
                let ratio = coeff1 / coeff2;
                assert!(
                    (ratio - 4.0).abs() < 1.0e-10,
                    "P1 exchange operator must scale as 1/L^2 (ratio=4.0), got {ratio}"
                );
            }
        }
    }

    #[test]
    fn non_dense_reference_plan_fails_closed_without_toy_dense_fallback() {
        let mut plan = tests::minimal_frequency_response_plan();
        plan.enable_exchange = true; // cell-less mesh cannot build P1 exchange payload
        plan.solver_policy = None;
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-runner-fd5-fail-closed-{}",
            uuid::Uuid::new_v4()
        ));
        let err = execute_fem_frequency_response_validation(&plan, &output_dir, None, None)
            .expect_err("unsupported plan must fail closed instead of running dense fallback");
        assert!(
            err.message.contains("dense validation fallback is disabled"),
            "{}",
            err.message
        );
        let _ = std::fs::remove_dir_all(output_dir);
    }

    #[test]
    fn auto_device_shared_domain_airbox_is_gpu_eligible_and_demag_provider_tracks_resolved_gpu() {
        let mut plan = tests::minimal_frequency_response_plan();
        plan.requested_device = fullmag_ir::ExecutionDevice::Auto;
        plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
        plan.enable_demag = true;
        plan.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::PoissonDirichlet);
        assert!(
            super::production_gpu_frequency_response_rejection_reason(&plan).is_none(),
            "Auto device on SharedDomainMeshWithAir must be eligible for production GPU"
        );
        assert_eq!(
            super::frequency_response_demag_provider_mfem_device_with_mode_for_lane(true, None),
            "cuda"
        );
        assert_eq!(
            super::frequency_response_demag_provider_mfem_device_with_mode_for_lane(false, None),
            "cpu"
        );
    }

    #[test]
    fn unmaterialized_relaxed_equilibrium_fails_closed_while_artifact_loads_validated_m0() {
        let mut relax_plan = tests::minimal_frequency_response_plan();
        relax_plan.equilibrium = fullmag_ir::EquilibriumSourceIR::RelaxedInitialState;
        let err = super::materialize_frequency_response_equilibrium_plan(&relax_plan)
            .expect_err("standalone unmaterialized RelaxedInitialState must fail closed");
        assert!(err.message.contains("equilibrium='relax'"));

        let dir = tempfile::tempdir().unwrap();
        let artifact_file = dir.path().join("m0_eq.json");
        std::fs::write(&artifact_file, br#"{"values": [[0.0, 1.0, 0.0]]}"#).unwrap();
        let mut artifact_plan = tests::minimal_frequency_response_plan();
        artifact_plan.equilibrium = fullmag_ir::EquilibriumSourceIR::Artifact {
            path: artifact_file.to_string_lossy().into_owned(),
        };
        let loaded = super::materialize_frequency_response_equilibrium_plan(&artifact_plan)
            .expect("valid unit-norm equilibrium artifact must load");
        assert_eq!(loaded.equilibrium, fullmag_ir::EquilibriumSourceIR::Provided);
        assert_eq!(loaded.equilibrium_magnetization, vec![[0.0, 1.0, 0.0]]);

        let bad_file = dir.path().join("m0_nonunit.json");
        std::fs::write(&bad_file, br#"{"values": [[0.0, 0.2, 0.0]]}"#).unwrap();
        artifact_plan.equilibrium = fullmag_ir::EquilibriumSourceIR::Artifact {
            path: bad_file.to_string_lossy().into_owned(),
        };
        assert!(super::materialize_frequency_response_equilibrium_plan(&artifact_plan).is_err());
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn nonmagnetic_spacer_tets_and_zero_airbox_ms_do_not_contaminate_exchange_dmi_or_volumes() {
        // 5 nodes: nodes 0..4 form magnetic tet 0 (z >= 0) AND conductor spacer tet 1 (node 4 at z < 0)
        // sharing triangle (0, 1, 2), plus airbox node 5 with M0 = 0 and ms_field = 0.
        let mut plan = tests::minimal_frequency_response_plan();
        plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
        plan.mesh.nodes = vec![
            [0.0, 0.0, 0.0],
            [1.0e-9, 0.0, 0.0],
            [0.0, 1.0e-9, 0.0],
            [0.0, 0.0, 1.0e-9],
            [0.0, 0.0, -1.0e-9],
            [0.0, 0.0, 5.0e-9],
        ];
        // Tet 0: magnetic (0,1,2,3); Tet 1: non-magnetic conductor spacer (0,2,1,4) whose 4 vertices
        // suppose even all have M0 != 0 (e.g. two magnetic layers separated by a 1-tet-thick spacer!).
        plan.mesh.cells = fullmag_ir::FemConnectivityIR::from_tet4(vec![
            [0, 1, 2, 3],
            [0, 2, 1, 4],
        ]);
        plan.mesh.element_markers = vec![1, 2];
        plan.equilibrium_magnetization = vec![
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 0.0],
        ];
        plan.material.ms_field = Some(vec![8.0e5, 8.0e5, 8.0e5, 8.0e5, 8.0e5, 0.0]);
        plan.interfacial_dmi = Some(1.0e-3);
        let dummy_sel = fullmag_ir::FemMeshPartSelector::BoundaryFaceRange { start: 0, count: 0 };
        plan.mesh_parts = vec![
            fullmag_ir::FemMeshPartIR {
                id: "mag1".into(),
                label: "mag1".into(),
                role: fullmag_ir::FemMeshPartRole::MagneticObject,
                object_id: Some("mag1".into()),
                geometry_id: None,
                material_id: None,
                element_selector: fullmag_ir::FemMeshPartSelector::ElementMarkerSet {
                    markers: vec![1],
                },
                boundary_face_selector: dummy_sel.clone(),
                node_selector: dummy_sel.clone(),
                boundary_face_indices: Vec::new(),
                node_indices: Vec::new(),
                facet_global_ordinals: Vec::new(),
                bounds_min: None,
                bounds_max: None,
                parent_id: None,
            },
            fullmag_ir::FemMeshPartIR {
                id: "spacer".into(),
                label: "spacer".into(),
                role: fullmag_ir::FemMeshPartRole::Conductor,
                object_id: Some("spacer".into()),
                geometry_id: None,
                material_id: None,
                element_selector: fullmag_ir::FemMeshPartSelector::ElementMarkerSet {
                    markers: vec![2],
                },
                boundary_face_selector: dummy_sel.clone(),
                node_selector: dummy_sel,
                boundary_face_indices: Vec::new(),
                node_indices: Vec::new(),
                facet_global_ordinals: Vec::new(),
                bounds_min: None,
                bounds_max: None,
                parent_id: None,
            },
        ];
        let payload = super::build_native_production_cpu_payload(&plan)
            .expect("magnetic payload with zero-Ms airbox node and conductor spacer must build");
        // Only nodes 0, 1, 2, 3 belong to MagneticObject tet 0; node 4 (only in Conductor tet 1)
        // and node 5 (airbox) are excluded, and total volume equals single tet volume 1e-27 / 6.
        assert_eq!(payload.magnetic_node_indices, vec![0, 1, 2, 3]);
        assert_eq!(payload.dmi_elements.len(), 1);
        let total_vol: f64 = payload
            .observable_node_volumes_m3
            .as_ref()
            .unwrap()
            .iter()
            .sum();
        assert!((total_vol - (1.0e-27 / 6.0)).abs() < 1.0e-39);
    }

    #[test]
    fn native_sweep_fmr_extractor_writes_peaks_and_lorentzian_fits_for_uniform_field() {
        let dir = tempfile::tempdir().unwrap();
        let resp_dir = dir.path().join("response");
        std::fs::create_dir_all(&resp_dir).unwrap();
        let f0 = 10.0e9_f64;
        let gamma_half = 0.25e9_f64;
        let freqs = [9.5e9, 9.75e9, 10.0e9, 10.25e9, 10.5e9];
        let points: Vec<serde_json::Value> = freqs
            .iter()
            .enumerate()
            .map(|(i, &f)| {
                let amp = 1.0 / (1.0 + ((f - f0) / gamma_half).powi(2)).sqrt();
                serde_json::json!({
                    "point_id": format!("frequency-point-{i:04}"),
                    "frequency_hz": f,
                    "angular_frequency_rad_per_s": 2.0 * std::f64::consts::PI * f,
                    "max_response_amplitude": amp,
                    "absorbed_power_density": amp * amp,
                    "residual_l2_norm": 1.0e-12,
                    "relative_residual_l2_norm": 1.0e-11,
                })
            })
            .collect();
        std::fs::write(
            resp_dir.join("magnetic_response_sweep.v1.json"),
            serde_json::to_vec(&serde_json::json!({
                "schema_version": "magnetic_response_sweep.v1",
                "backend_engine_id": "native_fem_mfem",
                "solver_model": "linearized_llg_tangent",
                "damping_policy": "include",
                "lane_classification": "production_gpu",
                "excitation_kind": "uniform_field",
                "points": points,
            }))
            .unwrap(),
        )
        .unwrap();
        let written = crate::eigen::write_fmr_analysis_artifacts_from_native_sweep_json(
            dir.path(),
            freqs.len(),
            false,
        )
        .expect("native FMR extraction must succeed");
        assert!(written);
        let peaks: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.path().join("fmr/peaks.v1.json")).unwrap())
                .unwrap();
        assert_eq!(peaks["peaks"].as_array().unwrap().len(), 1);
        let fits: serde_json::Value = serde_json::from_slice(
            &std::fs::read(dir.path().join("fmr/resonance_fits.v1.json")).unwrap(),
        )
        .unwrap();
        let fit0 = &fits["fits"][0];
        assert_eq!(fit0["model"], "lorentzian_local_peak");
        assert!((fit0["peak_frequency_hz"].as_f64().unwrap() - f0).abs() < 1.0e6);
        assert!((fit0["linewidth_hz"].as_f64().unwrap() - 2.0 * gamma_half).abs() < 1.0e6);
    }
}
