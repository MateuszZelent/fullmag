//! Native FEM Tier-2 3D coupled `(Phi, mu_s)` Valet-Fert + broken-H1 mortar adapter.
//!
//! Translates `ResolvedFemTier2SpinTransportIR` from `FemPlanIR` into C11 ABI
//! descriptors (`fullmag_fem_tier2_*_v1`) and enforces strict CPU vs GPU device
//! parity without silent fallback.

use crate::types::RunError;
use fullmag_fem_sys as ffi;
use fullmag_fem_sys::tier2_spin_transport::{
    fullmag_fem_tier2_configure_spin_transport_v1, fullmag_fem_tier2_copy_fields_v1,
    fullmag_fem_tier2_element_material_v1, fullmag_fem_tier2_evaluate_spin_transport_v1,
    fullmag_fem_tier2_interface_obs_v1, fullmag_fem_tier2_mixing_interface_desc_v1,
    fullmag_fem_tier2_query_spin_transport_state_v1, fullmag_fem_tier2_spin_config_v1,
    fullmag_fem_tier2_spin_state_v1, fullmag_fem_tier2_tunnel_coupling_desc_v1,
    FULLMAG_FEM_TIER2_FEAT_BROKEN_H1_MORTAR, FULLMAG_FEM_TIER2_FEAT_SML_RESERVOIR,
    FULLMAG_FEM_TIER2_FEAT_STRICT_GPU, FULLMAG_FEM_TIER2_FEAT_TUNNEL_BARRIER,
    FULLMAG_FEM_TIER2_LANE_CPU_DOUBLE, FULLMAG_FEM_TIER2_LANE_GPU_CUDSS_DOUBLE,
    FULLMAG_FEM_TIER2_TUNNEL_BROKEN_H1_2A, FULLMAG_FEM_TIER2_TUNNEL_SPIN_INSULATING,
    FULLMAG_FEM_TIER2_TUNNEL_SPIN_POLARIZED, FULLMAG_FEM_TIER2_TUNNEL_VOLUMETRIC_2B,
};
use fullmag_ir::{
    ExecutionDevice, FemPlanIR, ResolvedFemTier2SpinTransportIR, ResolvedFemTier2TunnelModeIR,
    ResolvedFemTier2TunnelSpinCouplingIR, TimeEnvelopeIR,
};
use std::ffi::CStr;
use std::ptr;

#[derive(Debug, Clone)]
pub struct FemTier2SpinStateSummary {
    pub enabled: bool,
    pub last_converged: bool,
    pub last_linear_iterations: u32,
    pub resolved_on_gpu: bool,
    pub solve_count: u64,
    pub relative_residual: f64,
    pub max_onsager_asymmetry: f64,
    pub total_charge_current_a: f64,
    pub max_torque_per_s: f64,
    pub torque_balance_rel_error: f64,
    pub resolved_solver: String,
}

#[derive(Debug, Clone)]
pub struct FemTier2InterfaceObsSummary {
    pub charge_current_a: f64,
    pub incoming_longitudinal_a: [f64; 3],
    pub backflow_longitudinal_a: [f64; 3],
    pub absorbed_transverse_a: [f64; 3],
    pub normal_to_reservoir_a: [f64; 3],
    pub ferromagnet_to_reservoir_a: [f64; 3],
    pub reservoir_to_lattice_a: [f64; 3],
    pub from_side_outgoing_a: [f64; 3],
    pub to_side_transmitted_a: [f64; 3],
    pub sml_surface_power_w: f64,
    pub flux_balance_abs_error_a: f64,
    pub onsager_matrix_asymmetry: f64,
}

#[derive(Debug, Clone)]
pub struct FemTier2FieldsSnapshot {
    pub potential_v: Vec<f64>,
    pub mu_s_xyz: Vec<f64>,
    pub torque_xyz: Vec<f64>,
}

#[derive(Debug, Clone)]
pub struct FemTier2SessionResult {
    pub state: FemTier2SpinStateSummary,
    pub interfaces: Vec<FemTier2InterfaceObsSummary>,
    pub fields: FemTier2FieldsSnapshot,
    pub final_magnetization: Vec<[f64; 3]>,
    pub compute_host_to_device_bytes: u64,
    pub compute_device_to_host_bytes: u64,
    pub step_count: usize,
    pub final_time_s: f64,
}

pub(crate) fn plan_has_tier2_spin_transport(plan: &FemPlanIR) -> bool {
    plan.spin_transport_plans
        .iter()
        .any(|resolved| resolved.fem_tier2_broken_h1.is_some())
}

pub(crate) fn tier2_plan_entry(plan: &FemPlanIR) -> Result<Option<(ExecutionDevice, &ResolvedFemTier2SpinTransportIR)>, RunError> {
    let entries: Vec<_> = plan
        .spin_transport_plans
        .iter()
        .filter_map(|resolved| {
            resolved
                .fem_tier2_broken_h1
                .as_ref()
                .map(|tier2| (resolved.resolved_device, tier2))
        })
        .collect();
    if entries.len() > 1 {
        return Err(RunError {
            message: format!(
                "FEM Tier-2 spin transport supports at most one active module per plan, got {}",
                entries.len()
            ),
        });
    }
    Ok(entries.into_iter().next())
}

fn backend_last_error(handle: *mut ffi::fullmag_fem_backend, fallback: &str) -> RunError {
    let message = unsafe {
        let ptr = ffi::fullmag_fem_backend_last_error(handle);
        if ptr.is_null() {
            fallback.to_string()
        } else {
            CStr::from_ptr(ptr).to_string_lossy().into_owned()
        }
    };
    RunError { message }
}

fn optional_ptr<T>(slice: &[T]) -> *const T {
    if slice.is_empty() {
        ptr::null()
    } else {
        slice.as_ptr()
    }
}

pub(crate) fn configure_from_plan(
    handle: *mut ffi::fullmag_fem_backend,
    plan: &FemPlanIR,
    is_gpu_device: bool,
) -> Result<bool, RunError> {
    let Some((resolved_device, tier2)) = tier2_plan_entry(plan)? else {
        return Ok(false);
    };

    if resolved_device == ExecutionDevice::Gpu && !is_gpu_device {
        return Err(RunError {
            message: "FEM Tier-2 spin transport resolved GPU, but native FEM backend is running on CPU; refusing silent fallback".to_string(),
        });
    }
    if resolved_device == ExecutionDevice::Cpu && is_gpu_device {
        return Err(RunError {
            message: "FEM Tier-2 spin transport resolved CPU, but native FEM backend is running on GPU; refusing device mismatch".to_string(),
        });
    }

    let charge_scale = match tier2.time_envelope.as_ref() {
        None => 1.0,
        Some(TimeEnvelopeIR::Constant { value }) => *value,
        Some(_) => {
            return Err(RunError {
                message: "FEM Tier-2 spin transport time-dependent charge envelope is not supported in static Dirichlet config".to_string(),
            });
        }
    };
    let charge_dirichlet_values_v: Vec<f64> = tier2
        .charge_dirichlet_values_v
        .iter()
        .map(|v| *v * charge_scale)
        .collect();

    let elem_materials: Vec<fullmag_fem_tier2_element_material_v1> = tier2
        .element_materials
        .iter()
        .map(|m| fullmag_fem_tier2_element_material_v1 {
            sigma_spm: m.sigma_spm,
            sigma_parallel_spm: m.sigma_parallel_spm,
            sigma_perpendicular_spm: m.sigma_perpendicular_spm,
            sigma_ahe_spm: m.sigma_ahe_spm,
            sigma_s_spm: m.sigma_s_spm,
            polarization_p: m.polarization_p,
            theta_sh: m.theta_sh,
            inv_2_lambda_sf_sq: m.inv_2_lambda_sf_sq,
            inv_2_lambda_j_sq: m.inv_2_lambda_j_sq,
            inv_2_lambda_phi_sq: m.inv_2_lambda_phi_sq,
            ms_apm: m.ms_apm,
            is_magnetic: u32::from(m.is_magnetic),
            is_torque_target: u32::from(m.is_torque_target),
        })
        .collect();

    let mut owned_minus_facets: Vec<Vec<u32>> =
        Vec::with_capacity(tier2.mixing_interfaces.len());
    let mut owned_plus_facets: Vec<Vec<u32>> =
        Vec::with_capacity(tier2.mixing_interfaces.len());
    for iface in &tier2.mixing_interfaces {
        if iface.minus_facet_nodes.len() != iface.plus_facet_nodes.len() {
            return Err(RunError {
                message: format!(
                    "FEM Tier-2 mixing interface '{}' minus/plus facet counts differ",
                    iface.id
                ),
            });
        }
        owned_minus_facets.push(iface.minus_facet_nodes.iter().flatten().copied().collect());
        owned_plus_facets.push(iface.plus_facet_nodes.iter().flatten().copied().collect());
    }

    let mut has_sml_reservoir = false;
    let mut mixing_descs: Vec<fullmag_fem_tier2_mixing_interface_desc_v1> =
        Vec::with_capacity(tier2.mixing_interfaces.len());
    for (idx, iface) in tier2.mixing_interfaces.iter().enumerate() {
        let mut iface_features = FULLMAG_FEM_TIER2_FEAT_BROKEN_H1_MORTAR;
        let (has_sml, sml_g_n, sml_g_f, sml_g_lattice) =
            if let Some(sml) = iface.spin_memory_loss.as_ref() {
                iface_features |= FULLMAG_FEM_TIER2_FEAT_SML_RESERVOIR;
                has_sml_reservoir = true;
                (1u32, sml.g_n_spm2, sml.g_f_spm2, sml.g_lattice_spm2)
            } else {
                (0u32, 0.0, 0.0, 0.0)
            };
        mixing_descs.push(fullmag_fem_tier2_mixing_interface_desc_v1 {
            prefix: ffi::FullmagAbiPrefixV1::new(
                std::mem::size_of::<fullmag_fem_tier2_mixing_interface_desc_v1>(),
                iface_features,
            ),
            facet_count: iface.minus_facet_nodes.len() as u32,
            has_sml_reservoir: has_sml,
            is_torque_target_f: u32::from(iface.is_torque_target_f),
            reserved1: 0,
            minus_facet_nodes: optional_ptr(&owned_minus_facets[idx]),
            plus_facet_nodes: optional_ptr(&owned_plus_facets[idx]),
            normal_n_to_f: iface.normal_n_to_f,
            g_up_spm2: iface.g_up_spm2,
            g_down_spm2: iface.g_down_spm2,
            g_r_spm2: iface.g_r_spm2,
            g_i_spm2: iface.g_i_spm2,
            sml_g_n_spm2: sml_g_n,
            sml_g_f_spm2: sml_g_f,
            sml_g_lattice_spm2: sml_g_lattice,
        });
    }

    let mut owned_tunnel_minus: Vec<u32> = Vec::new();
    let mut owned_tunnel_plus: Vec<u32> = Vec::new();
    let tunnel_desc: Option<fullmag_fem_tier2_tunnel_coupling_desc_v1> =
        if let Some(tc) = tier2.tunnel_coupling.as_ref() {
            if tc.minus_facet_nodes.len() != tc.plus_facet_nodes.len() {
                return Err(RunError {
                    message: format!(
                        "FEM Tier-2 tunnel barrier '{}' minus/plus facet counts differ",
                        tc.barrier_id
                    ),
                });
            }
            owned_tunnel_minus = tc.minus_facet_nodes.iter().flatten().copied().collect();
            owned_tunnel_plus = tc.plus_facet_nodes.iter().flatten().copied().collect();
            Some(fullmag_fem_tier2_tunnel_coupling_desc_v1 {
                prefix: ffi::FullmagAbiPrefixV1::new(
                    std::mem::size_of::<fullmag_fem_tier2_tunnel_coupling_desc_v1>(),
                    FULLMAG_FEM_TIER2_FEAT_TUNNEL_BARRIER,
                ),
                mode: match tc.mode {
                    ResolvedFemTier2TunnelModeIR::BrokenH1_2a => {
                        FULLMAG_FEM_TIER2_TUNNEL_BROKEN_H1_2A
                    }
                    ResolvedFemTier2TunnelModeIR::Volumetric2b => {
                        FULLMAG_FEM_TIER2_TUNNEL_VOLUMETRIC_2B
                    }
                },
                facet_count: tc.minus_facet_nodes.len() as u32,
                barrier_element_count: tc.barrier_element_indices.len() as u32,
                spin_coupling_mode: match tc.spin_coupling_mode {
                    ResolvedFemTier2TunnelSpinCouplingIR::Insulating => {
                        FULLMAG_FEM_TIER2_TUNNEL_SPIN_INSULATING
                    }
                    ResolvedFemTier2TunnelSpinCouplingIR::Polarized => {
                        FULLMAG_FEM_TIER2_TUNNEL_SPIN_POLARIZED
                    }
                },
                minus_facet_nodes: optional_ptr(&owned_tunnel_minus),
                plus_facet_nodes: optional_ptr(&owned_tunnel_plus),
                barrier_element_indices: optional_ptr(&tc.barrier_element_indices),
                barrier_element_to_facet: optional_ptr(&tc.barrier_element_to_facet),
                g_p_spm2: tc.g_p_spm2,
                g_ap_spm2: tc.g_ap_spm2,
                barrier_thickness_m: tc.barrier_thickness_m,
                polarization_t: tc.polarization_t,
            })
        } else {
            None
        };

    let spin_dirichlet_values_flat: Vec<f64> =
        tier2.spin_dirichlet_values_v.iter().flatten().copied().collect();

    let mut cfg_features = FULLMAG_FEM_TIER2_FEAT_BROKEN_H1_MORTAR;
    if has_sml_reservoir {
        cfg_features |= FULLMAG_FEM_TIER2_FEAT_SML_RESERVOIR;
    }
    if tunnel_desc.is_some() {
        cfg_features |= FULLMAG_FEM_TIER2_FEAT_TUNNEL_BARRIER;
    }
    if is_gpu_device {
        cfg_features |= FULLMAG_FEM_TIER2_FEAT_STRICT_GPU;
    }

    let cfg = fullmag_fem_tier2_spin_config_v1 {
        prefix: ffi::FullmagAbiPrefixV1::new(
            std::mem::size_of::<fullmag_fem_tier2_spin_config_v1>(),
            cfg_features,
        ),
        execution_lane: if is_gpu_device {
            FULLMAG_FEM_TIER2_LANE_GPU_CUDSS_DOUBLE
        } else {
            FULLMAG_FEM_TIER2_LANE_CPU_DOUBLE
        },
        element_count: elem_materials.len() as u32,
        mixing_interface_count: mixing_descs.len() as u32,
        charge_dirichlet_node_count: tier2.charge_dirichlet_nodes.len() as u32,
        spin_dirichlet_node_count: tier2.spin_dirichlet_nodes.len() as u32,
        apply_torque_in_rk: u32::from(tier2.apply_torque_in_rk),
        element_materials: optional_ptr(&elem_materials),
        mixing_interfaces: optional_ptr(&mixing_descs),
        tunnel_coupling: tunnel_desc.as_ref().map_or(ptr::null(), |d| d as *const _),
        charge_dirichlet_nodes: optional_ptr(&tier2.charge_dirichlet_nodes),
        charge_dirichlet_values_v: optional_ptr(&charge_dirichlet_values_v),
        spin_dirichlet_nodes: optional_ptr(&tier2.spin_dirichlet_nodes),
        spin_dirichlet_values_v: optional_ptr(&spin_dirichlet_values_flat),
        gamma_e_rad_per_s_t: tier2.gamma_e_rad_per_s_t,
        linear_rel_tol: tier2.linear_rel_tol,
        linear_max_iters: tier2.linear_max_iters,
        reserved_pad: 0,
    };

    let rc = unsafe { fullmag_fem_tier2_configure_spin_transport_v1(handle, &cfg) };
    if rc != ffi::FULLMAG_FEM_OK {
        return Err(backend_last_error(
            handle,
            &format!("fullmag_fem_tier2_configure_spin_transport_v1 failed with code {rc}"),
        ));
    }
    Ok(true)
}

fn convert_state_and_obs(
    state: &fullmag_fem_tier2_spin_state_v1,
    obs: &[fullmag_fem_tier2_interface_obs_v1],
) -> (FemTier2SpinStateSummary, Vec<FemTier2InterfaceObsSummary>) {
    let solver_name = unsafe {
        let nul_pos = state
            .resolved_solver
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(state.resolved_solver.len());
        if nul_pos == 0 {
            String::new()
        } else {
            CStr::from_ptr(state.resolved_solver.as_ptr())
                .to_string_lossy()
                .into_owned()
        }
    };
    let state_summary = FemTier2SpinStateSummary {
        enabled: state.enabled != 0,
        last_converged: state.last_converged != 0,
        last_linear_iterations: state.last_linear_iterations,
        resolved_on_gpu: state.resolved_on_gpu != 0,
        solve_count: state.solve_count,
        relative_residual: state.relative_residual,
        max_onsager_asymmetry: state.max_onsager_asymmetry,
        total_charge_current_a: state.total_charge_current_a,
        max_torque_per_s: state.max_torque_per_s,
        torque_balance_rel_error: state.torque_balance_rel_error,
        resolved_solver: solver_name,
    };
    let iface_summaries = obs
        .iter()
        .map(|row| FemTier2InterfaceObsSummary {
            charge_current_a: row.charge_current_a,
            incoming_longitudinal_a: row.incoming_longitudinal_a,
            backflow_longitudinal_a: row.backflow_longitudinal_a,
            absorbed_transverse_a: row.absorbed_transverse_a,
            normal_to_reservoir_a: row.normal_to_reservoir_a,
            ferromagnet_to_reservoir_a: row.ferromagnet_to_reservoir_a,
            reservoir_to_lattice_a: row.reservoir_to_lattice_a,
            from_side_outgoing_a: row.from_side_outgoing_a,
            to_side_transmitted_a: row.to_side_transmitted_a,
            sml_surface_power_w: row.sml_surface_power_w,
            flux_balance_abs_error_a: row.flux_balance_abs_error_a,
            onsager_matrix_asymmetry: row.onsager_matrix_asymmetry,
        })
        .collect();
    (state_summary, iface_summaries)
}

pub(crate) fn evaluate_and_query(
    handle: *mut ffi::fullmag_fem_backend,
    eval_time_s: f64,
    interface_count: usize,
) -> Result<(FemTier2SpinStateSummary, Vec<FemTier2InterfaceObsSummary>), RunError> {
    let mut state = fullmag_fem_tier2_spin_state_v1::default();
    let mut obs = vec![fullmag_fem_tier2_interface_obs_v1::default(); interface_count];
    let obs_ptr = if obs.is_empty() {
        ptr::null_mut()
    } else {
        obs.as_mut_ptr()
    };
    let rc = unsafe {
        fullmag_fem_tier2_evaluate_spin_transport_v1(
            handle,
            eval_time_s,
            &mut state,
            obs_ptr,
            interface_count as u32,
        )
    };
    if rc != ffi::FULLMAG_FEM_OK {
        return Err(backend_last_error(
            handle,
            &format!("fullmag_fem_tier2_evaluate_spin_transport_v1 failed with code {rc}"),
        ));
    }
    Ok(convert_state_and_obs(&state, &obs))
}

pub(crate) fn query_state_and_interfaces(
    handle: *mut ffi::fullmag_fem_backend,
    interface_count: usize,
) -> Result<(FemTier2SpinStateSummary, Vec<FemTier2InterfaceObsSummary>), RunError> {
    let mut state = fullmag_fem_tier2_spin_state_v1::default();
    let mut obs = vec![fullmag_fem_tier2_interface_obs_v1::default(); interface_count];
    let obs_ptr = if obs.is_empty() {
        ptr::null_mut()
    } else {
        obs.as_mut_ptr()
    };
    let rc = unsafe {
        fullmag_fem_tier2_query_spin_transport_state_v1(
            handle,
            &mut state,
            obs_ptr,
            interface_count as u32,
        )
    };
    if rc != ffi::FULLMAG_FEM_OK {
        return Err(backend_last_error(
            handle,
            &format!("fullmag_fem_tier2_query_spin_transport_state_v1 failed with code {rc}"),
        ));
    }
    Ok(convert_state_and_obs(&state, &obs))
}

pub(crate) fn copy_fields(
    handle: *mut ffi::fullmag_fem_backend,
    node_count: usize,
) -> Result<FemTier2FieldsSnapshot, RunError> {
    let mut potential_v = vec![0.0; node_count];
    let mut mu_s_xyz = vec![0.0; 3 * node_count];
    let mut torque_xyz = vec![0.0; 3 * node_count];
    let rc = unsafe {
        fullmag_fem_tier2_copy_fields_v1(
            handle,
            potential_v.as_mut_ptr(),
            potential_v.len() as u64,
            mu_s_xyz.as_mut_ptr(),
            mu_s_xyz.len() as u64,
            torque_xyz.as_mut_ptr(),
            torque_xyz.len() as u64,
        )
    };
    if rc != ffi::FULLMAG_FEM_OK {
        return Err(backend_last_error(
            handle,
            &format!("fullmag_fem_tier2_copy_fields_v1 failed with code {rc}"),
        ));
    }
    Ok(FemTier2FieldsSnapshot {
        potential_v,
        mu_s_xyz,
        torque_xyz,
    })
}

pub fn run_fem_tier2_spin_transport_session(
    plan: &FemPlanIR,
    dt_s: Option<f64>,
    steps: usize,
) -> Result<FemTier2SessionResult, RunError> {
    let (resolved_device, tier2) = tier2_plan_entry(plan)?.ok_or_else(|| RunError {
        message: "FemPlanIR does not contain an active FEM Tier-2 broken-H1 spin transport plan"
            .to_string(),
    })?;
    let iface_count = tier2.mixing_interfaces.len();
    let requests_gpu = resolved_device == ExecutionDevice::Gpu
        || super::native_fem_plan_requests_gpu_mfem_device(plan);
    let mut plan_owned;
    let effective_plan = if requests_gpu && plan.mfem_device_string.is_none() {
        plan_owned = plan.clone();
        plan_owned.mfem_device_string = Some("cuda".to_string());
        &plan_owned
    } else {
        plan
    };

    let mut backend = if requests_gpu {
        let mut b =
            super::NativeFemBackend::create_with_initial_effective_field(effective_plan, true)?;
        b.set_gpu_execution_request(true)?;
        b.validate_strict_gpu_rk_plan()?;
        b
    } else {
        super::NativeFemBackend::create_cpu_with_initial_effective_field(effective_plan, true)?
    };
    backend.begin_stage(0.0)?;

    let mut final_time_s = 0.0;
    let (state, interfaces, compute_host_to_device_bytes, compute_device_to_host_bytes) =
        if steps == 0 {
            let (state, interfaces) = evaluate_and_query(backend.handle, 0.0, iface_count)?;
            (state, interfaces, 0u64, 0u64)
        } else {
            let dt = dt_s.ok_or_else(|| RunError {
                message: "dt_s is required when steps > 0".to_string(),
            })?;
            let audit_before = backend.transfer_audit()?;
            for _ in 0..steps {
                let stats = backend.step(dt)?;
                final_time_s = stats.time;
            }
            let audit_after = backend.transfer_audit()?;
            let h2d = audit_after
                .hot_loop_compute_h2d_bytes
                .saturating_sub(audit_before.hot_loop_compute_h2d_bytes);
            let d2h = audit_after
                .hot_loop_compute_d2h_bytes
                .saturating_sub(audit_before.hot_loop_compute_d2h_bytes);
            let (state, interfaces) = query_state_and_interfaces(backend.handle, iface_count)?;
            (state, interfaces, h2d, d2h)
        };

    let node_count = plan.mesh.nodes.len();
    let fields = copy_fields(backend.handle, node_count)?;
    let final_magnetization = backend.copy_m(node_count)?;

    Ok(FemTier2SessionResult {
        state,
        interfaces,
        fields,
        final_magnetization,
        compute_host_to_device_bytes,
        compute_device_to_host_bytes,
        step_count: steps,
        final_time_s,
    })
}

pub fn attempt_fem_tier2_pgbb_relax_step(plan: &FemPlanIR) -> Result<(), RunError> {
    let resolved_device = tier2_plan_entry(plan)?
        .map(|(d, _)| d)
        .unwrap_or(ExecutionDevice::Cpu);
    let requests_gpu = resolved_device == ExecutionDevice::Gpu
        || super::native_fem_plan_requests_gpu_mfem_device(plan);
    let mut plan_owned;
    let effective_plan = if requests_gpu && plan.mfem_device_string.is_none() {
        plan_owned = plan.clone();
        plan_owned.mfem_device_string = Some("cuda".to_string());
        &plan_owned
    } else {
        plan
    };
    let mut backend = if requests_gpu {
        let mut b =
            super::NativeFemBackend::create_with_initial_effective_field(effective_plan, true)?;
        b.set_gpu_execution_request(true)?;
        b
    } else {
        super::NativeFemBackend::create_cpu_with_initial_effective_field(effective_plan, true)?
    };
    backend.begin_stage(0.0)?;
    backend
        .relax_step(
            fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
            plan.mesh.nodes.len(),
        )
        .map(|_| ())
}
