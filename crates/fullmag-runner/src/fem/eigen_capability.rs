use super::eigen_constants::SHARED_DOMAIN_K0_RUNTIME_UNAVAILABLE_REASON;
use super::eigen_policy::{
    k_sampling_is_single_k0, native_cpu_modal_window_has_bloch_floquet_payload_path,
    native_cpu_modal_window_has_periodic_k0_runner_operator_path, native_modal_target_frequency_hz,
    open_airbox_k0_modal_requested, shared_domain_k0_modal_requested,
};
use super::eigen_reduction::{is_gamma_k_sampling, k_sampling_contains_nonzero};
use super::eigen_shared_domain::native_shared_domain_magnetic_assembly_available;
use super::eigen_shared_domain_geometry::{pa_e4b_airbox_size_m, periodic_domain_pair_stats};
use fullmag_ir::{EigenDampingPolicyIR, FemEigenPlanIR, SpinWaveBoundaryKindIR};
use std::collections::BTreeSet;

pub(super) fn modal_solver_policy_has_controls(plan: &FemEigenPlanIR) -> bool {
    plan.solver_policy.as_ref().is_some_and(|policy| {
        policy.residual_tolerance.is_some()
            || policy.max_outer_iterations.is_some()
            || policy.max_linear_iterations.is_some()
    })
}

/// Return whether the requested lane structurally selects a native PETSc/SLEPc
/// family that consumes modal solver controls. The GPU dense K0 Kittel route is
/// intentionally excluded because it does not use PETSc/SLEPc policy.
pub(super) fn modal_solver_policy_native_path_supported(
    plan: &FemEigenPlanIR,
    requested_gpu: bool,
) -> bool {
    if requested_gpu {
        native_gpu_shared_domain_modal_supported(plan)
            || native_gpu_modal_window_has_floquet_dynamic_demag_path(plan)
    } else {
        native_cpu_modal_window_enabled(plan)
    }
}

pub(super) fn native_gpu_shared_domain_modal_supported(plan: &FemEigenPlanIR) -> bool {
    let periodic_k0 = matches!(plan.spin_wave_bc.kind(), SpinWaveBoundaryKindIR::Periodic)
        && is_gamma_k_sampling(plan.k_sampling.as_ref());
    let open_k0 = open_airbox_k0_modal_requested(plan);
    let target_ok = match plan.target {
        fullmag_ir::EigenTargetIR::Nearest { frequency_hz } => {
            frequency_hz.is_finite() && frequency_hz > 0.0
        }
        fullmag_ir::EigenTargetIR::FrequencyWindow {
            frequency_min_hz,
            frequency_max_hz,
        } => {
            frequency_min_hz.is_finite()
                && frequency_max_hz.is_finite()
                && frequency_min_hz >= 0.0
                && frequency_max_hz > frequency_min_hz
        }
        fullmag_ir::EigenTargetIR::Lowest => false,
    };
    plan.precision == fullmag_ir::ExecutionPrecision::Double
        && plan.enable_demag
        && plan.operator.include_demag
        && matches!(plan.operator.kind, fullmag_ir::EigenOperatorIR::Full2x2)
        && (periodic_k0 || open_k0)
        && plan.air_box_config.is_some()
        && native_shared_domain_mesh_metadata_valid(plan)
        && native_shared_domain_magnetic_assembly_available(plan)
        && plan.count > 0
        && target_ok
}

pub(super) fn native_gpu_k0_kittel_modal_supported(plan: &FemEigenPlanIR) -> bool {
    plan.precision == fullmag_ir::ExecutionPrecision::Double
        && matches!(plan.operator.kind, fullmag_ir::EigenOperatorIR::Full2x2)
        && !plan.operator.include_demag
        && !plan.enable_demag
        && matches!(plan.damping_policy, EigenDampingPolicyIR::Ignore)
        && k_sampling_is_single_k0(plan.k_sampling.as_ref())
}

pub(super) fn bdmm_magnetic_only(plan: &FemEigenPlanIR) -> bool {
    matches!(plan.operator.kind, fullmag_ir::EigenOperatorIR::Bdmm(_))
        && plan.operator.kind.is_fem_full_tangent()
        && !plan.enable_demag && !plan.operator.include_demag
        && plan.magnetostatic_bc.is_open()
        && matches!(plan.target, fullmag_ir::EigenTargetIR::FrequencyWindow { .. })
        && plan.damping_policy == EigenDampingPolicyIR::Ignore
        && native_cpu_modal_window_has_bloch_floquet_payload_path(plan)
}

pub(super) fn native_cpu_modal_window_enabled(plan: &FemEigenPlanIR) -> bool {
    if shared_domain_k0_modal_requested(plan) {
        return native_shared_domain_cpu_modal_supported(plan);
    }
    if native_cpu_modal_window_has_periodic_k0_runner_operator_path(plan) {
        return true;
    }
    if native_cpu_modal_window_has_floquet_dynamic_demag_path(plan) {
        return true;
    }
    let base_window_supported =
        matches!(
            plan.target,
            fullmag_ir::EigenTargetIR::FrequencyWindow { .. }
        ) && plan.operator.kind.is_fem_full_tangent()
            && matches!(
                plan.damping_policy,
                fullmag_ir::EigenDampingPolicyIR::Ignore
            );
    base_window_supported
        && ((matches!(
            plan.spin_wave_bc.kind(),
            fullmag_ir::SpinWaveBoundaryKindIR::Free
        ) && is_gamma_k_sampling(plan.k_sampling.as_ref()))
            || native_cpu_modal_window_has_bloch_floquet_payload_path(plan))
}

/// The bounded CPU nonzero-k demag lane is selected only for a fully explicit
/// Poisson-airbox plan. The provider and certificate checks remain at the
/// native boundary; this predicate only selects that production entrypoint.
pub(crate) fn native_cpu_modal_window_has_floquet_dynamic_demag_path(
    plan: &FemEigenPlanIR,
) -> bool {
    if !plan.enable_demag
        || !plan.operator.include_demag
        || !plan.operator.kind.is_fem_full_tangent()
        || !native_cpu_modal_floquet_target_supported(&plan.target)
        || !matches!(plan.spin_wave_bc.kind(), SpinWaveBoundaryKindIR::Floquet)
        || plan.magnetostatic_bc
            != fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox
        || plan.domain_mesh_mode != fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir
        || plan.air_box_config.is_none()
        || !plan
            .demag_realization
            .is_some_and(|realization| realization.is_poisson())
        || !native_shared_domain_mesh_metadata_valid(plan)
        || !native_floquet_pair_sets_match(plan, true)
        || !fullmag_plan::eigen_policy_floquet_phase_is_nontrivial(plan)
    {
        return false;
    }
    true
}

/// Explicit-GPU Floquet admission for the cuDSS modal path (O-2, C-2, R-10):
/// admits both Single and KPath sampling, both Nearest and FrequencyWindow
/// targets (including f_min == 0), arbitrary mode counts, and all conservative
/// micromagnetic interactions + perturbative first-order damping.
pub(crate) fn native_gpu_modal_window_has_floquet_dynamic_demag_path(
    plan: &FemEigenPlanIR,
) -> bool {
    if !plan.enable_demag
        || !plan.operator.include_demag
        || !matches!(plan.operator.kind, fullmag_ir::EigenOperatorIR::Full2x2)
        || plan.precision != fullmag_ir::ExecutionPrecision::Double
        || !native_cpu_modal_floquet_target_supported(&plan.target)
        || !matches!(plan.spin_wave_bc.kind(), SpinWaveBoundaryKindIR::Floquet)
        || plan.magnetostatic_bc
            != fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox
        || plan.domain_mesh_mode != fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir
        || plan.fe_order != 1
        || plan.air_box_config.is_none()
        || !plan
            .demag_realization
            .is_some_and(|realization| realization.is_poisson())
        || !native_shared_domain_mesh_metadata_valid(plan)
        || !native_floquet_pair_sets_match(plan, true)
        || !native_gpu_floquet_material_is_valid(plan)
        || plan.count == 0
        || !fullmag_plan::eigen_policy_floquet_phase_is_nontrivial(plan)
    {
        return false;
    }
    true
}

fn native_gpu_floquet_material_is_valid(plan: &FemEigenPlanIR) -> bool {
    let material = &plan.material;
    material.damping.is_finite()
        && material.damping >= 0.0
        && material
            .alpha_field
            .as_ref()
            .is_none_or(|values| !values.is_empty() && values.iter().all(|v| v.is_finite() && *v >= 0.0))
        && [
            material.uniaxial_anisotropy,
            material.uniaxial_anisotropy_k2,
            material.cubic_anisotropy_kc1,
            material.cubic_anisotropy_kc2,
            material.cubic_anisotropy_kc3,
            plan.interfacial_dmi,
            plan.bulk_dmi,
            plan.spin_wave_bc.surface_anisotropy_ks(),
        ]
        .into_iter()
        .flatten()
        .all(|value| value.is_finite())
        && [
            &material.a_field,
            &material.ku_field,
            &material.ku2_field,
            &material.kc1_field,
            &material.kc2_field,
            &material.kc3_field,
            &material.dind_field,
            &material.dbulk_field,
        ]
        .into_iter()
        .flatten()
        .all(|values| values.iter().all(|value| value.is_finite()))
}

fn native_floquet_pair_sets_match(plan: &FemEigenPlanIR, allow_implicit_all: bool) -> bool {
    let requested = plan.spin_wave_bc.boundary_pair_ids();
    let requested_set = requested.iter().copied().collect::<BTreeSet<_>>();
    let node_set = plan.mesh.periodic_node_pairs.iter()
        .map(|pair| pair.pair_id.as_str()).collect::<BTreeSet<_>>();
    let boundary_set = plan.mesh.periodic_boundary_pairs.iter()
        .map(|pair| pair.pair_id.as_str()).collect::<BTreeSet<_>>();
    !node_set.is_empty()
        && node_set == boundary_set
        && requested_set.len() == requested.len()
        && ((allow_implicit_all && requested_set.is_empty()) || requested_set == node_set)
}

/// The native Floquet Schur operator supports two spectral selection modes:
/// a bounded frequency window and a diagnostic nearest-frequency request.
/// `Nearest` deliberately remains selected-only; it does not imply a complete
/// window or a complete spectrum certificate.
fn native_cpu_modal_floquet_target_supported(target: &fullmag_ir::EigenTargetIR) -> bool {
    match target {
        fullmag_ir::EigenTargetIR::FrequencyWindow {
            frequency_min_hz,
            frequency_max_hz,
        } => {
            frequency_min_hz.is_finite()
                && frequency_max_hz.is_finite()
                && *frequency_min_hz >= 0.0
                && *frequency_max_hz > *frequency_min_hz
        }
        fullmag_ir::EigenTargetIR::Nearest { frequency_hz } => {
            frequency_hz.is_finite() && *frequency_hz > 0.0
        }
        fullmag_ir::EigenTargetIR::Lowest => false,
    }
}

pub(super) fn native_shared_domain_cpu_modal_supported(plan: &FemEigenPlanIR) -> bool {
    if !shared_domain_k0_modal_requested(plan)
        || plan.count == 0
        || !native_shared_domain_mesh_metadata_valid(plan)
        || !native_shared_domain_magnetic_assembly_available(plan)
    {
        return false;
    }
    if !native_modal_target_frequency_hz(&plan.target).is_finite()
        || native_modal_target_frequency_hz(&plan.target) < 0.0
    {
        return false;
    }
    true
}

fn native_shared_domain_mesh_metadata_valid(plan: &FemEigenPlanIR) -> bool {
    if super::eigen_policy::open_airbox_k0_modal_requested(plan) {
        return pa_e4b_airbox_size_m(plan).is_ok();
    }
    if plan.mesh.periodic_node_pairs.is_empty() || plan.mesh.periodic_boundary_pairs.is_empty() {
        return false;
    }
    let Ok(pair_stats) = periodic_domain_pair_stats(&plan.mesh) else {
        return false;
    };
    pair_stats.magnetic_pair_count > 0
        && pair_stats.airbox_pair_count > 0
        && pa_e4b_airbox_size_m(plan).is_ok()
}

pub(crate) fn native_cpu_modal_window_rejection_reason(
    plan: &FemEigenPlanIR,
) -> Option<&'static str> {
    if native_cpu_modal_window_enabled(plan) {
        return None;
    }
    if shared_domain_k0_modal_requested(plan) {
        return Some("production_cpu_modal_periodic_airbox_k0_payload_missing");
    }
    if plan.operator.kind.is_fem_full_tangent()
        && matches!(
            plan.damping_policy,
            fullmag_ir::EigenDampingPolicyIR::Ignore
        )
        && matches!(
            plan.spin_wave_bc.kind(),
            fullmag_ir::SpinWaveBoundaryKindIR::Floquet
        )
        && k_sampling_contains_nonzero(plan.k_sampling.as_ref())
    {
        if !native_cpu_modal_floquet_target_supported(&plan.target) {
            return Some("production_cpu_modal_unsupported_floquet_target");
        }
        if plan.operator.include_demag {
            return Some("production_cpu_modal_dynamic_demag_k_operator_missing");
        }
        return Some("production_cpu_modal_nonzero_k_floquet_operator_missing");
    }
    None
}

pub(crate) fn native_cpu_modal_window_rejection_scope(reason: &str) -> &'static str {
    if reason == "production_cpu_modal_dynamic_demag_k_operator_missing" {
        return "selected_spectrum_nonzero_k_floquet_modal_dynamic_demag";
    }
    "selected_spectrum_nonzero_k_floquet_modal"
}

pub(crate) fn insert_native_cpu_modal_window_rejection_contract(
    object: &mut serde_json::Map<String, serde_json::Value>,
    reason: &str,
) {
    let required_operator_contract =
        if reason == "production_cpu_modal_dynamic_demag_k_operator_missing" {
            "bloch_floquet_tangent_operator_with_dynamic_demag_k"
        } else {
            "bloch_floquet_tangent_operator_with_periodic_pairs"
        };
    object.insert(
        "required_operator_contract".to_string(),
        serde_json::json!(required_operator_contract),
    );
    object.insert(
        "required_operator_payload_kind".to_string(),
        serde_json::json!("bloch_floquet_tangent_operator"),
    );
    if reason == "production_cpu_modal_dynamic_demag_k_operator_missing" {
        object.insert(
            "required_demag_payload_kind".to_string(),
            serde_json::json!("dynamic_demag_k_operator"),
        );
        object.insert(
            "dynamic_demag_operator_source".to_string(),
            serde_json::json!("missing_numeric_fem_demag_k"),
        );
    }
    if reason == "production_cpu_modal_periodic_airbox_k0_payload_missing" {
        object.insert(
            "runtime_capability_status".to_string(),
            serde_json::json!("unsupported"),
        );
        object.insert(
            "runtime_capability_reason".to_string(),
            serde_json::json!(SHARED_DOMAIN_K0_RUNTIME_UNAVAILABLE_REASON),
        );
        object.insert(
            "native_shared_domain_magnetic_assembly_available".to_string(),
            serde_json::json!(false),
        );
        object.insert(
            "certificate_binding_v6_producer_available".to_string(),
            serde_json::json!(false),
        );
    }
    object.insert(
        "modal_periodic_pair_contract_available".to_string(),
        serde_json::json!(false),
    );
}
