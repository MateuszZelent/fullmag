use crate::native_fem::PackedNativeMesh;
use crate::types::RunError;
use fullmag_fem_sys as ffi;
use fullmag_ir::{
    FemPlanIR, MeshIR, ResolvedFemMtjTransportIR, ResolvedFemTunnelBarrierIR,
    TunnelBarrierFormulationIR, TunnelBreakdownPolicyIR, TunnelRefreshModeIR,
};
use std::ffi::CStr;

fn build_barrier_desc(
    tb: &ResolvedFemTunnelBarrierIR,
    features: u64,
) -> ffi::mtj_transport::fullmag_mtj_tunnel_barrier_desc_v1 {
    let barrier_formulation = match tb.barrier_formulation {
        TunnelBarrierFormulationIR::BrokenH1Robin => {
            ffi::mtj_transport::FULLMAG_MTJ_BARRIER_BROKEN_H1_ROBIN
        }
        TunnelBarrierFormulationIR::VolumetricEffectiveSigma => {
            ffi::mtj_transport::FULLMAG_MTJ_BARRIER_VOLUMETRIC_SIGMA
        }
    };
    let refresh_mode = match tb.refresh_mode {
        TunnelRefreshModeIR::PerRkStage => ffi::mtj_transport::FULLMAG_MTJ_REFRESH_PER_RK_STAGE,
        TunnelRefreshModeIR::UnitBiasLinearScaling => {
            ffi::mtj_transport::FULLMAG_MTJ_REFRESH_UNIT_BIAS_LINEAR
        }
        TunnelRefreshModeIR::MagnetizationThreshold => {
            ffi::mtj_transport::FULLMAG_MTJ_REFRESH_MAG_THRESHOLD
        }
    };
    let breakdown_policy = match tb.breakdown_policy {
        TunnelBreakdownPolicyIR::AbortStage => {
            ffi::mtj_transport::FULLMAG_MTJ_BREAKDOWN_ABORT_STAGE
        }
        TunnelBreakdownPolicyIR::WarnAndRecord => {
            ffi::mtj_transport::FULLMAG_MTJ_BREAKDOWN_WARN_AND_RECORD
        }
    };
    ffi::mtj_transport::fullmag_mtj_tunnel_barrier_desc_v1 {
        prefix: ffi::FullmagAbiPrefixV1::new(
            std::mem::size_of::<ffi::mtj_transport::fullmag_mtj_tunnel_barrier_desc_v1>(),
            features,
        ),
        barrier_formulation,
        refresh_mode,
        reaction_on_reference: u32::from(tb.reaction_on_reference),
        breakdown_policy,
        g_p_s_per_m2: tb.g_p_s_per_m2,
        g_ap_s_per_m2: tb.g_ap_s_per_m2,
        v_half_v: tb.v_half_v.unwrap_or(0.0),
        bdr_c1_p_per_v: tb.bdr_c1_p_per_v,
        bdr_c2_p_per_v2: tb.bdr_c2_p_per_v2,
        bdr_c1_ap_per_v: tb.bdr_c1_ap_per_v,
        bdr_c2_ap_per_v2: tb.bdr_c2_ap_per_v2,
        torkance_dl_a1: tb.torkance_dl_a1,
        torkance_dl_a2: tb.torkance_dl_a2,
        torkance_fl_b0: tb.torkance_fl_b0,
        torkance_fl_b1: tb.torkance_fl_b1,
        torkance_fl_b2: tb.torkance_fl_b2,
        v_breakdown_v: tb.v_breakdown_v,
        refresh_epsilon_m: tb.refresh_epsilon_m.unwrap_or(0.0),
        stack_normal_unit: tb.unit_normal,
    }
}

pub(super) fn plan_has_tunnel_transport(plan: &FemPlanIR) -> bool {
    plan.mtj_interfaces
        .as_ref()
        .is_some_and(|mtj| mtj.tunnel_transport.is_some())
}

pub(super) fn configure_from_plan(
    handle: *mut ffi::fullmag_fem_backend,
    plan: &FemPlanIR,
) -> Result<(), RunError> {
    let Some(transport) = plan
        .mtj_interfaces
        .as_ref()
        .and_then(|mtj| mtj.tunnel_transport.as_ref())
    else {
        return Ok(());
    };
    if transport.tunnel_barriers.len() != 1 {
        return Err(RunError {
            message: format!(
                "FEM M2.2c coupled tunnel transport requires exactly 1 resolved barrier, got {}",
                transport.tunnel_barriers.len()
            ),
        });
    }
    let tb = &transport.tunnel_barriers[0];
    if tb.minus_facet_nodes.len() != tb.plus_facet_nodes.len() || tb.minus_facet_nodes.is_empty() {
        return Err(RunError {
            message: "FEM M2.2c tunnel barrier must carry non-empty paired minus/plus facet nodes"
                .to_string(),
        });
    }
    if transport.element_conductivity_spm.len() != plan.mesh.cell_count() {
        return Err(RunError {
            message: format!(
                "FEM M2.2c element_conductivity_spm length ({}) must match mesh cell count ({})",
                transport.element_conductivity_spm.len(),
                plan.mesh.cell_count()
            ),
        });
    }

    let mut features = ffi::FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN;
    if transport.enable_interface_stt {
        features |= ffi::FULLMAG_MTJ_FEAT_DYNAMIC_RL_STT;
    }
    if transport.bind_vcma_voltage_view {
        features |= ffi::FULLMAG_MTJ_FEAT_IPMA_VCMA;
    }

    let barrier_desc = build_barrier_desc(tb, features);
    let minus_facets_flat: Vec<u32> = tb.minus_facet_nodes.iter().flatten().copied().collect();
    let plus_facets_flat: Vec<u32> = tb.plus_facet_nodes.iter().flatten().copied().collect();

    let cfg = ffi::mtj_transport::fullmag_fem_mtj_tunnel_transport_config_v1 {
        prefix: ffi::FullmagAbiPrefixV1::new(
            std::mem::size_of::<ffi::mtj_transport::fullmag_fem_mtj_tunnel_transport_config_v1>(),
            features,
        ),
        element_sigma_spm: transport.element_conductivity_spm.as_ptr(),
        element_count: transport.element_conductivity_spm.len() as u64,
        minus_facet_nodes: minus_facets_flat.as_ptr(),
        plus_facet_nodes: plus_facets_flat.as_ptr(),
        facet_count: tb.minus_facet_nodes.len() as u64,
        barrier: &barrier_desc,
        minus_terminal_nodes: transport.minus_terminal_nodes.as_ptr(),
        minus_terminal_node_count: transport.minus_terminal_nodes.len() as u64,
        minus_terminal_potential_v: transport.minus_terminal_potential_v,
        plus_terminal_nodes: transport.plus_terminal_nodes.as_ptr(),
        plus_terminal_node_count: transport.plus_terminal_nodes.len() as u64,
        plus_terminal_potential_v: transport.plus_terminal_potential_v,
        linear_rel_tol: transport.linear_rel_tol,
        linear_max_iters: transport.linear_max_iters,
        newton_max_iters: transport.newton_max_iters,
        newton_rel_tol: transport.newton_rel_tol,
        enable_interface_stt: u32::from(transport.enable_interface_stt),
        bind_vcma_voltage_view: u32::from(transport.bind_vcma_voltage_view),
        refresh_effective_fields: 1,
        reserved0: 0,
    };

    let rc = unsafe { ffi::mtj_transport::fullmag_fem_mtj_configure_tunnel_transport_v1(handle, &cfg) };
    if rc != ffi::FULLMAG_FEM_OK {
        let msg = unsafe {
            let err = ffi::fullmag_fem_backend_last_error(handle);
            if !err.is_null() {
                CStr::from_ptr(err).to_string_lossy().to_string()
            } else {
                format!("fullmag_fem_mtj_configure_tunnel_transport_v1 failed with code {rc}")
            }
        };
        return Err(RunError { message: msg });
    }
    Ok(())
}

#[allow(dead_code)]
pub(super) fn query_state(
    handle: *mut ffi::fullmag_fem_backend,
) -> Result<ffi::mtj_transport::fullmag_fem_mtj_tunnel_transport_state_v1, RunError> {
    let mut state = ffi::mtj_transport::fullmag_fem_mtj_tunnel_transport_state_v1 {
        prefix: ffi::FullmagAbiPrefixV1::new(
            std::mem::size_of::<ffi::mtj_transport::fullmag_fem_mtj_tunnel_transport_state_v1>(),
            ffi::FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN,
        ),
        enabled: 0,
        interface_stt_enabled: 0,
        vcma_bound: 0,
        breakdown_triggered: 0,
        last_converged: 0,
        last_newton_iterations: 0,
        last_linear_iterations: 0,
        reserved0: 0,
        solve_count: 0,
        cache_hit_count: 0,
        breakdown_warning_count: 0,
        voltage_view_revision: 0,
        current_a: 0.0,
        terminal_current_a: 0.0,
        mean_delta_phi_v: 0.0,
        max_abs_delta_phi_v: 0.0,
        resistance_ohm: 0.0,
        breakdown_ratio: 0.0,
        flux_balance_rel_error: 0.0,
        max_stt_torque_per_s: 0.0,
        resolved_solver: [0; 64],
    };
    let rc = unsafe {
        ffi::mtj_transport::fullmag_fem_mtj_query_tunnel_transport_state_v1(handle, &mut state)
    };
    if rc != ffi::FULLMAG_FEM_OK {
        let msg = unsafe {
            let err = ffi::fullmag_fem_backend_last_error(handle);
            if !err.is_null() {
                CStr::from_ptr(err).to_string_lossy().to_string()
            } else {
                format!("fullmag_fem_mtj_query_tunnel_transport_state_v1 failed with code {rc}")
            }
        };
        return Err(RunError { message: msg });
    }
    Ok(state)
}

#[derive(Debug, Clone, PartialEq)]
pub struct FemTunnelOracleResult {
    pub potential_v: Vec<f64>,
    pub current_a: f64,
    pub mean_delta_phi_v: f64,
    pub max_abs_delta_phi_v: f64,
    pub resistance_ohm: f64,
    pub terminal_current_a: f64,
    pub flux_balance_rel_error: f64,
    pub newton_iterations: u32,
    pub converged: bool,
    pub resolved_solver: String,
}

pub fn solve_fem_mtj_tunnel_transport_cpu(
    mesh: &MeshIR,
    transport: &ResolvedFemMtjTransportIR,
    node_m: &[[f64; 3]],
    v_minus: f64,
    v_plus: f64,
) -> Result<FemTunnelOracleResult, RunError> {
    if transport.tunnel_barriers.len() != 1 {
        return Err(RunError {
            message: format!(
                "FEM M2.2a steady charge oracle requires exactly 1 resolved tunnel barrier, got {}",
                transport.tunnel_barriers.len()
            ),
        });
    }
    if node_m.len() != mesh.nodes.len() {
        return Err(RunError {
            message: format!(
                "FEM M2.2a node_m length ({}) must match mesh node count ({})",
                node_m.len(),
                mesh.nodes.len()
            ),
        });
    }
    if transport.element_conductivity_spm.len() != mesh.cell_count() {
        return Err(RunError {
            message: format!(
                "FEM M2.2a element_conductivity_spm length ({}) must match mesh cell count ({})",
                transport.element_conductivity_spm.len(),
                mesh.cell_count()
            ),
        });
    }

    let tb = &transport.tunnel_barriers[0];
    if tb.minus_facet_nodes.len() != tb.plus_facet_nodes.len() || tb.minus_facet_nodes.is_empty() {
        return Err(RunError {
            message: "FEM M2.2a tunnel barrier must carry non-empty paired minus/plus facet nodes"
                .to_string(),
        });
    }

    let mut packed = PackedNativeMesh::new(mesh);
    packed.normalize_v3_one_owner_material_interfaces(mesh);
    let mesh_desc = packed.descriptor(mesh);

    let flat_m_xyz: Vec<f64> = node_m.iter().flatten().copied().collect();
    let minus_facets_flat: Vec<u32> = tb.minus_facet_nodes.iter().flatten().copied().collect();
    let plus_facets_flat: Vec<u32> = tb.plus_facet_nodes.iter().flatten().copied().collect();

    let barrier_desc = build_barrier_desc(tb, ffi::FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN);

    let problem_desc = ffi::mtj_transport::fullmag_fem_tunnel_robin_problem_v1 {
        prefix: ffi::FullmagAbiPrefixV1::new(
            std::mem::size_of::<ffi::mtj_transport::fullmag_fem_tunnel_robin_problem_v1>(),
            ffi::FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN,
        ),
        mesh: &mesh_desc,
        element_sigma_spm: transport.element_conductivity_spm.as_ptr(),
        element_count: transport.element_conductivity_spm.len() as u64,
        node_m_xyz: flat_m_xyz.as_ptr(),
        node_count: mesh.nodes.len() as u64,
        minus_facet_nodes: minus_facets_flat.as_ptr(),
        plus_facet_nodes: plus_facets_flat.as_ptr(),
        facet_count: tb.minus_facet_nodes.len() as u64,
        barrier: &barrier_desc,
        minus_terminal_nodes: transport.minus_terminal_nodes.as_ptr(),
        minus_terminal_node_count: transport.minus_terminal_nodes.len() as u64,
        minus_terminal_potential_v: v_minus,
        plus_terminal_nodes: transport.plus_terminal_nodes.as_ptr(),
        plus_terminal_node_count: transport.plus_terminal_nodes.len() as u64,
        plus_terminal_potential_v: v_plus,
        linear_rel_tol: transport.linear_rel_tol,
        linear_max_iters: transport.linear_max_iters,
        newton_max_iters: transport.newton_max_iters,
        newton_rel_tol: transport.newton_rel_tol,
    };

    let mut potential_v = vec![0.0_f64; mesh.nodes.len()];
    let mut result_desc = ffi::mtj_transport::fullmag_fem_tunnel_robin_result_v1 {
        prefix: ffi::FullmagAbiPrefixV1::new(
            std::mem::size_of::<ffi::mtj_transport::fullmag_fem_tunnel_robin_result_v1>(),
            ffi::FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN,
        ),
        potential_out: potential_v.as_mut_ptr(),
        current_a: 0.0,
        mean_delta_phi_v: 0.0,
        max_abs_delta_phi_v: 0.0,
        resistance_ohm: 0.0,
        terminal_current_a: 0.0,
        flux_balance_rel_error: 0.0,
        final_residual_norm: 0.0,
        newton_iterations: 0,
        linear_iterations_total: 0,
        converged: 0,
        reserved0: 0,
        resolved_solver: [0; 64],
    };

    let mut err_buf = vec![0 as std::os::raw::c_char; 512];
    let rc = unsafe {
        ffi::mtj_transport::fullmag_fem_mtj_tunnel_robin_solve_cpu_v1(
            &problem_desc,
            &mut result_desc,
            err_buf.as_mut_ptr(),
            err_buf.len(),
        )
    };
    if rc != ffi::FULLMAG_FEM_OK {
        let detail = unsafe { CStr::from_ptr(err_buf.as_ptr()) }
            .to_string_lossy()
            .trim()
            .to_string();
        return Err(RunError {
            message: if detail.is_empty() {
                format!("fullmag_fem_mtj_tunnel_robin_solve_cpu_v1 failed with code {rc}")
            } else {
                detail
            },
        });
    }

    let resolved_solver = unsafe { CStr::from_ptr(result_desc.resolved_solver.as_ptr()) }
        .to_string_lossy()
        .trim_end_matches('\0')
        .to_string();

    Ok(FemTunnelOracleResult {
        potential_v,
        current_a: result_desc.current_a,
        mean_delta_phi_v: result_desc.mean_delta_phi_v,
        max_abs_delta_phi_v: result_desc.max_abs_delta_phi_v,
        resistance_ohm: result_desc.resistance_ohm,
        terminal_current_a: result_desc.terminal_current_a,
        flux_balance_rel_error: result_desc.flux_balance_rel_error,
        newton_iterations: result_desc.newton_iterations,
        converged: result_desc.converged != 0,
        resolved_solver,
    })
}
