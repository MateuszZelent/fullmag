//! FDM interaction capability rejection rules.

use fullmag_ir::{FdmPlanIR, OerstedRealization, OutputIR, StudyKindIR};

use crate::solver_runtime::engine::FdmEngine;

/// The reference RHS can combine an analytic cylinder with a prescribed
/// uniform strain. Moving-lattice and HPC drivers have separate field paths.
fn supports_prescribed_strain_cylinder(engine: FdmEngine, plan: &FdmPlanIR) -> bool {
    engine == FdmEngine::CpuReference
        && plan.mel_uniform_strain.is_some()
        && plan.elastodynamics.is_none()
        && plan.time_stage.study_kind == StudyKindIR::TimeEvolution
        && plan.relaxation.is_none()
        && plan.fixed_timestep.is_some_and(|dt| dt.is_finite() && dt > 0.0)
        && plan.adaptive_timestep.is_none()
        && plan.grid_certificate.as_ref().is_some_and(|grid| {
            grid.object_ids.len() == 1 && grid.origin_m == plan.origin_m
                && grid.counts == plan.grid.cells && grid.cell_m == plan.cell_size
        })
        && plan.oersted_realization == Some(OerstedRealization::InfiniteCylinder)
        && plan.oersted_field_xyz.is_none()
        && plan.oersted_current.is_some_and(f64::is_finite)
        && plan.oersted_radius.is_some_and(|r| r.is_finite() && r > 0.0)
        && plan.oersted_center.is_some_and(|c| c.into_iter().all(f64::is_finite))
        && plan.oersted_axis.is_some_and(|a| {
            let norm2 = a.iter().map(|x| x * x).sum::<f64>();
            norm2.is_finite() && norm2 >= 1e-60
        })
        && match plan.oersted_time_dep_kind {
            0 => true,
            1 => plan.oersted_time_dep_freq.is_finite()
                && plan.oersted_time_dep_phase.is_finite()
                && plan.oersted_time_dep_offset.is_finite(),
            2 => plan.oersted_time_dep_t_on.is_finite()
                && plan.oersted_time_dep_t_off.is_finite()
                && plan.oersted_time_dep_t_on < plan.oersted_time_dep_t_off,
            _ => false,
        }
}

pub(crate) fn unsupported_cpu_fdm_terms(
    engine: FdmEngine,
    plan: &FdmPlanIR,
    outputs: &[OutputIR],
) -> Vec<&'static str> {
    let mut unsupported = Vec::new();
    if plan.has_oersted_cylinder && !supports_prescribed_strain_cylinder(engine, plan) {
        unsupported.push("oersted");
    }
    if !plan.fdm_gpu_charge_transports.is_empty() {
        unsupported.push("gpu_charge_transport");
    }
    if plan.boundary_geometry.is_some() || plan.boundary_correction.is_some() {
        unsupported.push("boundary_correction");
    }
    // Fields available in CPU FDM snapshots: m, H_ex, H_demag, H_ext, H_ani, H_dmi, H_eff,
    // plus mechanical fields when plan.elastodynamics is configured.
    // H_ant is not exposed as a separate observable by the reference engine.
    let has_elasto = plan.elastodynamics.is_some();
    if outputs.iter().any(|output| match output {
        OutputIR::Field { name, .. }
        | OutputIR::FieldResolvedAuto { name, .. }
        | OutputIR::Scalar { name, .. }
        | OutputIR::ScalarResolvedAuto { name, .. } => {
            !has_elasto
                && matches!(
                    name.as_str(),
                    "H_mel"
                        | "u"
                        | "u_dot"
                        | "eps"
                        | "sigma"
                        | "E_mel"
                        | "E_el"
                        | "E_kin_el"
                        | "eden_el"
                        | "eden_mel"
                        | "eden_kin_el"
                        | "omega_rot"
                        | "sigma_rot"
                        | "pressure"
                        | "omega_lat_dot"
                        | "sigma_edh"
                        | "phi_e"
                        | "e_field"
                        | "d_field"
                )
        }
        OutputIR::Snapshot { field, .. } => {
            field.as_str() == "H_ant"
                || (!has_elasto
                    && matches!(
                        field.as_str(),
                        "H_mel"
                            | "u"
                            | "u_dot"
                            | "eps"
                            | "sigma"
                            | "eden_el"
                            | "eden_mel"
                            | "eden_kin_el"
                            | "omega_rot"
                            | "sigma_rot"
                            | "pressure"
                            | "omega_lat_dot"
                            | "sigma_edh"
                            | "phi_e"
                            | "e_field"
                            | "d_field"
                    ))
        }
        _ => false,
    }) {
        unsupported.push("unsupported_outputs");
    }
    unsupported.sort_unstable();
    unsupported.dedup();
    unsupported
}

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_ir::{
        BackendTarget, ChargePotentialGaugeIR, ChargeSolverPolicyIR, ExecutionDevice,
        ExecutionMode, ExecutionPrecision, LinearTransportSolverPolicyIR,
        RequestedTransportExecutionIR, ResolvedFdmGpuChargeTransportIR,
    };

    #[test]
    fn public_gpu_charge_plan_is_an_unsupported_cpu_fdm_term() {
        let mut plan = FdmPlanIR::default();
        plan.fdm_gpu_charge_transports = vec![ResolvedFdmGpuChargeTransportIR {
            descriptor_schema: "fdm_gpu_charge_transport.v1".into(),
            descriptor_revision: 1,
            source_revision: 1,
            implementation_version: "fdm_gpu_charge_transport_v1".into(),
            validation_state: "semantic_only".into(),
            descriptor_sha256: "test".into(),
            module_id: "charge".into(),
            requested_execution: RequestedTransportExecutionIR {
                discretization: BackendTarget::Fdm,
                device: ExecutionDevice::Gpu,
                precision: ExecutionPrecision::Double,
                execution_mode: ExecutionMode::Strict,
            },
            resolved_discretization: BackendTarget::Fdm,
            resolved_device: ExecutionDevice::Gpu,
            resolved_precision: ExecutionPrecision::Double,
            resolved_execution_mode: ExecutionMode::Strict,
            capabilities: vec![],
            charge_active_cells: vec![],
            charge_conductivity_spm: vec![],
            charge_boundaries: vec![],
            charge_gauge: ChargePotentialGaugeIR::DirichletReference,
            charge_solver: ChargeSolverPolicyIR {
                engine: "cg".into(),
                linear: LinearTransportSolverPolicyIR {
                    relative_tolerance: 1.0e-10,
                    absolute_tolerance: 0.0,
                    max_iterations: 1000,
                },
                physical_residual_version: "charge_balance_integrated_l2.v1".into(),
                operator_version: "fv_charge_harmonic_v1".into(),
            },
            region_ids: vec![],
        }];

        assert_eq!(
            unsupported_cpu_fdm_terms(FdmEngine::CpuReference, &plan, &[]),
            vec!["gpu_charge_transport"]
        );
    }
}
