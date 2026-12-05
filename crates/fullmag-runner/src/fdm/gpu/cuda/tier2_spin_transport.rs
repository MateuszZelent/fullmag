//! CUDA multilayer Tier-2 3D coupled `(\Phi, \boldsymbol{\mu}_s)` Valet-Fert FFI wiring.
//!
//! Bridges [`fullmag_ir::FdmMultilayerPlanIR::tier2_spin_transport`] to the
//! additive C11 ABI (`backends/fdm/include/mtj_tier2_abi_v1.h`, `fullmag-fdm-sys`).

#[cfg(feature = "cuda")]
use std::ffi::CStr;

#[cfg(feature = "cuda")]
use fullmag_fdm_sys as ffi;
#[cfg(feature = "cuda")]
use fullmag_fdm_sys::tier2_spin_transport as t2ffi;
#[cfg(feature = "cuda")]
use fullmag_ir::{
    ExecutionDevice, FdmMultilayerPlanIR, ResolvedFemTier2TunnelSpinCouplingIR,
};

#[cfg(feature = "cuda")]
use crate::fdm::cpu::multilayer_tier2_driver::{
    MultilayerTier2FinalArtifactV1, Tier2InterfaceObsArtifactV1,
};
#[cfg(feature = "cuda")]
use crate::fdm::gpu::cuda::native::NativeFdmBackend;
#[cfg(feature = "cuda")]
use crate::time_envelope::compile_time_envelope_to_program;
#[cfg(feature = "cuda")]
use crate::types::RunError;

#[cfg(feature = "cuda")]
fn prefix_tier2_v1(struct_size: usize) -> ffi::fullmag_abi_prefix_v1 {
    ffi::fullmag_abi_prefix_v1 {
        abi_version: t2ffi::FULLMAG_FDM_MTJ_TIER2_ABI_V1,
        struct_version: ffi::FULLMAG_MTJ_STRUCT_VERSION_V1,
        struct_size: struct_size as u32,
        reserved_flags: 0,
        required_features: t2ffi::FULLMAG_FDM_TIER2_FEAT_VALET_FERT,
        reserved0: 0,
    }
}

#[cfg(feature = "cuda")]
fn handle_last_error(handle: *mut ffi::fullmag_fdm_backend, fallback: &str) -> RunError {
    let message = unsafe {
        let err = ffi::fullmag_fdm_backend_last_error(handle);
        if err.is_null() {
            fallback.to_string()
        } else {
            CStr::from_ptr(err).to_string_lossy().to_string()
        }
    };
    RunError { message }
}

/// Attach Tier-2 multilayer Valet-Fert transport (`cuDSS` GPU realization) onto an
/// initialized `v2` multilayer CUDA backend handle prior to the first LLG step.
#[cfg(feature = "cuda")]
pub(crate) fn attach_multilayer_tier2_spin_transport(
    handle: *mut ffi::fullmag_fdm_backend,
    plan: &FdmMultilayerPlanIR,
) -> Result<(), RunError> {
    let Some(ref st_plan) = plan.tier2_spin_transport else {
        return Ok(());
    };
    if plan.mtj_transport.is_some() || plan.mtj_circuit.is_some() {
        return Err(RunError {
            message: "mtj_tier2_conflict: cannot combine Tier-2 spin transport with M1.2 mtj_transport or mtj_circuit".to_string(),
        });
    }
    if st_plan.resolved_device != ExecutionDevice::Gpu
        || st_plan.requested_execution.device == ExecutionDevice::Cpu
    {
        return Err(RunError {
            message: "mtj_strict_gpu_residency_violation: multilayer FDM Tier-2 on CUDA requires GPU-resolved spin transport descriptor".to_string(),
        });
    }
    let Some(ref tier2_ir) = st_plan.fdm_multilayer_tier2 else {
        return Err(RunError {
            message: "mtj_tier2_unsupported_lane: ResolvedSpinTransportPlanIR lacks fdm_multilayer_tier2 descriptor".to_string(),
        });
    };

    let caps = unsafe { ffi::fullmag_fdm_capability_bits_v1() };
    if (caps & ffi::FULLMAG_FDM_CAPABILITY_TIER2_SPIN_TRANSPORT_V1) == 0 {
        return Err(RunError {
            message: "mtj_tier2_gpu_unavailable: native FDM library lacks FULLMAG_FDM_CAPABILITY_TIER2_SPIN_TRANSPORT_V1".to_string(),
        });
    }

    let envelope_prog: Option<Vec<f64>> = tier2_ir
        .time_envelope
        .as_ref()
        .map(compile_time_envelope_to_program)
        .transpose()?;

    // Keep owned storage alive across the synchronous FFI attach call.
    struct LayerBacking {
        mask: Vec<u8>,
        materials: Vec<t2ffi::fullmag_fdm_tier2_cell_material_v1>,
    }
    let mut layer_backings = Vec::with_capacity(tier2_ir.layers.len());
    for l in &tier2_ir.layers {
        let mask: Vec<u8> = l.active_mask.iter().map(|&b| u8::from(b)).collect();
        let materials: Vec<t2ffi::fullmag_fdm_tier2_cell_material_v1> = l
            .cell_materials
            .iter()
            .map(|m| t2ffi::fullmag_fdm_tier2_cell_material_v1 {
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
        layer_backings.push(LayerBacking { mask, materials });
    }

    let layer_descs: Vec<t2ffi::fullmag_fdm_tier2_layer_desc_v1> = tier2_ir
        .layers
        .iter()
        .zip(layer_backings.iter())
        .map(|(l, back)| t2ffi::fullmag_fdm_tier2_layer_desc_v1 {
            nx: l.grid_cells[0] as u32,
            ny: l.grid_cells[1] as u32,
            nz: l.grid_cells[2] as u32,
            magnetic_layer_index: l.magnetic_layer_index.unwrap_or(u32::MAX),
            dx_m: l.cell_size_m[0],
            dy_m: l.cell_size_m[1],
            dz_m: l.cell_size_m[2],
            origin_z_m: l.origin_m[2],
            cell_count: (l.grid_cells[0] * l.grid_cells[1] * l.grid_cells[2]) as u64,
            active_mask: back.mask.as_ptr(),
            cell_materials: back.materials.as_ptr(),
        })
        .collect();

    let transparent_descs: Vec<t2ffi::fullmag_fdm_tier2_transparent_iface_desc_v1> = tier2_ir
        .transparent_interfaces
        .iter()
        .map(|ts| t2ffi::fullmag_fdm_tier2_transparent_iface_desc_v1 {
            minus_layer_index: ts.minus_layer_index,
            plus_layer_index: ts.plus_layer_index,
            axis: u32::from(ts.axis),
            pair_count: ts.minus_cell_ids.len() as u32,
            minus_cell_ids: ts.minus_cell_ids.as_ptr(),
            plus_cell_ids: ts.plus_cell_ids.as_ptr(),
            face_areas_m2: ts.face_areas_m2.as_ptr(),
        })
        .collect();

    let mixing_descs: Vec<t2ffi::fullmag_fdm_tier2_mixing_iface_desc_v1> = tier2_ir
        .mixing_interfaces
        .iter()
        .map(|ms| {
            let (has_sml, g_n, g_f, g_lat) = match ms.spin_memory_loss.as_ref() {
                Some(sml) => (1_u32, sml.g_n_spm2, sml.g_f_spm2, sml.g_lattice_spm2),
                None => (0_u32, 0.0, 0.0, 0.0),
            };
            t2ffi::fullmag_fdm_tier2_mixing_iface_desc_v1 {
                normal_layer_index: ms.normal_layer_index,
                ferromagnet_layer_index: ms.ferromagnet_layer_index,
                pair_count: ms.normal_cell_ids.len() as u32,
                has_sml_reservoir: has_sml,
                is_torque_target_f: u32::from(ms.is_torque_target_f),
                reserved0: 0,
                normal_n_to_f: ms.normal_n_to_f,
                g_up_spm2: ms.g_up_spm2,
                g_down_spm2: ms.g_down_spm2,
                g_r_spm2: ms.g_r_spm2,
                g_i_spm2: ms.g_i_spm2,
                sml_g_n_spm2: g_n,
                sml_g_f_spm2: g_f,
                sml_g_lattice_spm2: g_lat,
                normal_cell_ids: ms.normal_cell_ids.as_ptr(),
                ferromagnet_cell_ids: ms.ferromagnet_cell_ids.as_ptr(),
                face_areas_m2: ms.face_areas_m2.as_ptr(),
            }
        })
        .collect();

    let tunnel_descs: Vec<t2ffi::fullmag_fdm_tier2_tunnel_iface_desc_v1> = tier2_ir
        .tunnel_interfaces
        .iter()
        .map(|tb| t2ffi::fullmag_fdm_tier2_tunnel_iface_desc_v1 {
            minus_layer_index: tb.minus_layer_index,
            plus_layer_index: tb.plus_layer_index,
            pair_count: tb.minus_cell_ids.len() as u32,
            spin_coupling_mode: match tb.spin_coupling_mode {
                ResolvedFemTier2TunnelSpinCouplingIR::Insulating => {
                    t2ffi::FULLMAG_FDM_TIER2_TUNNEL_SPIN_INSULATING
                }
                ResolvedFemTier2TunnelSpinCouplingIR::Polarized => {
                    t2ffi::FULLMAG_FDM_TIER2_TUNNEL_SPIN_POLARIZED
                }
            },
            g_p_spm2: tb.g_p_spm2,
            g_ap_spm2: tb.g_ap_spm2,
            polarization_t: tb.polarization_t,
            minus_cell_ids: tb.minus_cell_ids.as_ptr(),
            plus_cell_ids: tb.plus_cell_ids.as_ptr(),
            face_areas_m2: tb.face_areas_m2.as_ptr(),
        })
        .collect();

    let charge_bcs: Vec<t2ffi::fullmag_fdm_tier2_charge_dirichlet_face_v1> = tier2_ir
        .charge_dirichlet_faces
        .iter()
        .map(|f| t2ffi::fullmag_fdm_tier2_charge_dirichlet_face_v1 {
            layer_index: f.layer_index,
            cell_id: f.cell_id,
            axis: u32::from(f.axis),
            positive_face: u32::from(f.positive_face),
            face_area_m2: f.face_area_m2,
            half_thickness_m: f.half_thickness_m,
            potential_v: f.potential_v,
        })
        .collect();

    let spin_bcs: Vec<t2ffi::fullmag_fdm_tier2_spin_dirichlet_face_v1> = tier2_ir
        .spin_dirichlet_faces
        .iter()
        .map(|f| t2ffi::fullmag_fdm_tier2_spin_dirichlet_face_v1 {
            layer_index: f.layer_index,
            cell_id: f.cell_id,
            axis: u32::from(f.axis),
            positive_face: u32::from(f.positive_face),
            face_area_m2: f.face_area_m2,
            half_thickness_m: f.half_thickness_m,
            spin_potential_v: f.spin_potential_v,
        })
        .collect();

    let (env_ptr, env_len) = match envelope_prog.as_deref() {
        Some(prog) if !prog.is_empty() => (prog.as_ptr(), prog.len() as u64),
        _ => (std::ptr::null(), 0),
    };

    let desc = t2ffi::fullmag_fdm_tier2_transport_desc_v1 {
        prefix: prefix_tier2_v1(std::mem::size_of::<t2ffi::fullmag_fdm_tier2_transport_desc_v1>()),
        layer_count: layer_descs.len() as u32,
        transparent_iface_count: transparent_descs.len() as u32,
        mixing_iface_count: mixing_descs.len() as u32,
        tunnel_iface_count: tunnel_descs.len() as u32,
        charge_dirichlet_count: charge_bcs.len() as u32,
        spin_dirichlet_count: spin_bcs.len() as u32,
        apply_torque_in_rk: u32::from(tier2_ir.apply_torque_in_rk),
        linear_max_iters: tier2_ir.linear_max_iters,
        gamma_e_rad_per_s_t: tier2_ir.gamma_e_rad_per_s_t,
        linear_rel_tol: tier2_ir.linear_rel_tol,
        layers: if layer_descs.is_empty() {
            std::ptr::null()
        } else {
            layer_descs.as_ptr()
        },
        transparent_ifaces: if transparent_descs.is_empty() {
            std::ptr::null()
        } else {
            transparent_descs.as_ptr()
        },
        mixing_ifaces: if mixing_descs.is_empty() {
            std::ptr::null()
        } else {
            mixing_descs.as_ptr()
        },
        tunnel_ifaces: if tunnel_descs.is_empty() {
            std::ptr::null()
        } else {
            tunnel_descs.as_ptr()
        },
        charge_dirichlet_faces: if charge_bcs.is_empty() {
            std::ptr::null()
        } else {
            charge_bcs.as_ptr()
        },
        spin_dirichlet_faces: if spin_bcs.is_empty() {
            std::ptr::null()
        } else {
            spin_bcs.as_ptr()
        },
        envelope_program: env_ptr,
        envelope_program_len: env_len,
        reserved0: 0,
    };

    let rc = unsafe { t2ffi::fullmag_fdm_backend_set_multilayer_tier2_transport_v1(handle, &desc) };
    if rc != ffi::FULLMAG_FDM_OK {
        return Err(handle_last_error(
            handle,
            "set_multilayer_tier2_transport_v1 failed",
        ));
    }
    Ok(())
}

#[cfg(feature = "cuda")]
impl NativeFdmBackend {
    /// Evaluate Tier-2 transport on the current GPU magnetization at `evaluation_time_s`
    /// and collect telemetry + per-mixing-interface observables.
    pub(crate) fn evaluate_multilayer_tier2_observables_v1(
        &self,
        evaluation_time_s: f64,
        iface_count: usize,
    ) -> Result<
        (
            t2ffi::fullmag_fdm_tier2_telemetry_v1,
            Vec<t2ffi::fullmag_fdm_tier2_interface_obs_v1>,
        ),
        RunError,
    > {
        let mut ifaces = vec![t2ffi::fullmag_fdm_tier2_interface_obs_v1::default(); iface_count];
        let mut tel = t2ffi::fullmag_fdm_tier2_telemetry_v1 {
            prefix: prefix_tier2_v1(std::mem::size_of::<t2ffi::fullmag_fdm_tier2_telemetry_v1>()),
            ..Default::default()
        };
        let iface_ptr = if ifaces.is_empty() {
            std::ptr::null_mut()
        } else {
            ifaces.as_mut_ptr()
        };
        let rc = unsafe {
            t2ffi::fullmag_fdm_backend_evaluate_multilayer_tier2_transport_v1(
                self.handle_ptr(),
                evaluation_time_s,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0,
                iface_ptr,
                ifaces.len() as u64,
                &mut tel,
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_message("evaluate_multilayer_tier2_transport_v1 failed"));
        }
        Ok((tel, ifaces))
    }

    /// Build the canonical `mtj/tier2_spin_transport_final.v1.json` artifact from GPU state
    /// at the accepted final `time_s`.
    pub(crate) fn build_cuda_tier2_final_artifact(
        &self,
        plan: &FdmMultilayerPlanIR,
        time_s: f64,
    ) -> Result<Option<MultilayerTier2FinalArtifactV1>, RunError> {
        let Some(ref st_plan) = plan.tier2_spin_transport else {
            return Ok(None);
        };
        let Some(ref tier2_ir) = st_plan.fdm_multilayer_tier2 else {
            return Ok(None);
        };
        let (tel, ifaces) = self
            .evaluate_multilayer_tier2_observables_v1(time_s, tier2_ir.mixing_interfaces.len())?;
        Ok(Some(MultilayerTier2FinalArtifactV1 {
            schema_version: "mtj_tier2_spin_transport_final.v1".to_string(),
            time_s,
            solve_count: tel.solve_count,
            warm_step_h2d_bytes: tel.warm_step_h2d_bytes,
            warm_step_d2h_bytes: tel.warm_step_d2h_bytes,
            linear_iterations: tel.linear_iterations,
            relative_residual: tel.relative_residual,
            max_onsager_asymmetry: tel.max_onsager_asymmetry,
            max_sml_flux_balance_err_a: tel.max_sml_flux_balance_err_a,
            total_sml_power_w: tel.total_sml_power_w,
            total_charge_current_a: tel.total_charge_current_a,
            max_torque_per_s: tel.max_torque_per_s,
            torque_balance_rel_error: tel.torque_balance_rel_error,
            interfaces: ifaces
                .iter()
                .map(|obs| Tier2InterfaceObsArtifactV1 {
                    charge_current_a: obs.charge_current_a,
                    incoming_longitudinal_a: obs.incoming_longitudinal_a,
                    backflow_longitudinal_a: obs.backflow_longitudinal_a,
                    absorbed_transverse_a: obs.absorbed_transverse_a,
                    normal_to_reservoir_a: obs.normal_to_reservoir_a,
                    ferromagnet_to_reservoir_a: obs.ferromagnet_to_reservoir_a,
                    reservoir_to_lattice_a: obs.reservoir_to_lattice_a,
                    from_side_outgoing_a: obs.from_side_outgoing_a,
                    to_side_transmitted_a: obs.to_side_transmitted_a,
                    sml_surface_power_w: obs.sml_surface_power_w,
                    onsager_matrix_asymmetry: obs.onsager_matrix_asymmetry,
                    flux_balance_abs_error_a: obs.flux_balance_abs_error_a,
                })
                .collect(),
        }))
    }
}
