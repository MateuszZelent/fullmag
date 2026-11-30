//! CUDA multilayer MTJ transport, VCMA, dynamic Oersted, and ExternalCircuit DAE FFI wiring.
//!
//! Bridges resolved [`fullmag_ir::FdmMultilayerPlanIR`] transport/circuit descriptors to the
//! additive Slice M1.2 C ABI (`backends/fdm/include/mtj_abi_v1.h`, `fullmag-fdm-sys`).

use std::f64::consts::PI;

use fullmag_ir::TimeEnvelopeIR;

use crate::types::RunError;

#[cfg(feature = "cuda")]
use std::ffi::CStr;

#[cfg(feature = "cuda")]
use fullmag_fdm_sys as ffi;
#[cfg(feature = "cuda")]
use fullmag_ir::mtj::{
    MtjDcSourceKindIR, MtjOerstedLeadClosureIR, ResolvedFdmExternalCircuitIR,
    ResolvedFdmMtjTransportPlanIR,
};
#[cfg(feature = "cuda")]
use fullmag_ir::{
    ExternalCircuitTopologyIR, FdmMultilayerPlanIR, TunnelBreakdownPolicyIR, TunnelRefreshModeIR,
};

#[cfg(feature = "cuda")]
use crate::fdm::cpu::multilayer_mtj_driver::{
    build_mtj_field_line_basis, build_mtj_oersted_runtime, MtjElectricalFinalArtifactV1,
};
#[cfg(feature = "cuda")]
use crate::fdm::gpu::cuda::native::NativeFdmBackend;

const _: () = assert!(fullmag_expr::TIME_PROGRAM_VERSION == 1);
#[cfg(feature = "cuda")]
const _: () = assert!(fullmag_expr::TIME_PROGRAM_VERSION == ffi::FULLMAG_TIME_EXPRESSION_VERSION);

const OP_RETURN: f64 = 0.0;
const OP_PUSH: f64 = 1.0;
const OP_LOAD_T: f64 = 2.0;
const OP_ADD: f64 = 3.0;
const OP_SUB: f64 = 4.0;
const OP_MUL: f64 = 5.0;
const OP_DIV: f64 = 6.0;
const OP_SIN: f64 = 9.0;
const OP_ABS: f64 = 22.0;
const OP_MIN: f64 = 23.0;
const OP_MAX: f64 = 24.0;
const OP_HEAVISIDE: f64 = 25.0;

#[inline]
fn emit_push(code: &mut Vec<f64>, value: f64) {
    code.push(OP_PUSH);
    code.push(value);
}

#[inline]
fn emit_sinc_clamped_arg(code: &mut Vec<f64>, pi_bw: f64, center_s: f64, eps: f64) {
    emit_push(code, pi_bw);
    code.push(OP_LOAD_T);
    emit_push(code, center_s);
    code.push(OP_SUB);
    code.push(OP_MUL);
    code.push(OP_ABS);
    emit_push(code, eps);
    code.push(OP_MAX);
}

/// Compile a runtime [`TimeEnvelopeIR`] into `fullmag_time_expr.v1` bytecode so the CUDA
/// backend evaluates the exact same envelope as CPU [`crate::time_envelope::evaluate_time_envelope`].
pub(crate) fn compile_time_envelope_to_program(
    envelope: &TimeEnvelopeIR,
) -> Result<Vec<f64>, RunError> {
    let mut code = Vec::new();
    match envelope {
        TimeEnvelopeIR::Constant { value } => {
            if !value.is_finite() {
                return Err(RunError {
                    message: "MTJ constant time envelope value must be finite".to_string(),
                });
            }
            emit_push(&mut code, *value);
            code.push(OP_RETURN);
        }
        TimeEnvelopeIR::Sinusoidal {
            amplitude,
            frequency_hz,
            phase_rad,
            offset,
        } => {
            if ![*amplitude, *frequency_hz, *phase_rad, *offset]
                .into_iter()
                .all(f64::is_finite)
            {
                return Err(RunError {
                    message: "MTJ sinusoidal time envelope parameters must be finite".to_string(),
                });
            }
            emit_push(&mut code, *offset);
            emit_push(&mut code, *amplitude);
            emit_push(&mut code, 2.0 * PI * frequency_hz);
            code.push(OP_LOAD_T);
            code.push(OP_MUL);
            emit_push(&mut code, *phase_rad);
            code.push(OP_ADD);
            code.push(OP_SIN);
            code.push(OP_MUL);
            code.push(OP_ADD);
            code.push(OP_RETURN);
        }
        TimeEnvelopeIR::Pulse {
            amplitude,
            t_on_s,
            t_off_s,
        } => {
            if ![*amplitude, *t_on_s, *t_off_s]
                .into_iter()
                .all(f64::is_finite)
            {
                return Err(RunError {
                    message: "MTJ pulse time envelope parameters must be finite".to_string(),
                });
            }
            // Exact [t_on_s, t_off_s) indicator using OP_HEAVISIDE (where H(0) = 0.5):
            //   1_{t >= t_on} = min(1.0, 2.0 * H(t - t_on))
            //   1_{t < t_off} = 1.0 - min(1.0, 2.0 * H(t - t_off))
            emit_push(&mut code, *amplitude);
            emit_push(&mut code, 1.0);
            emit_push(&mut code, 2.0);
            code.push(OP_LOAD_T);
            emit_push(&mut code, *t_on_s);
            code.push(OP_SUB);
            code.push(OP_HEAVISIDE);
            code.push(OP_MUL);
            code.push(OP_MIN);
            code.push(OP_MUL);

            emit_push(&mut code, 1.0);
            emit_push(&mut code, 1.0);
            emit_push(&mut code, 2.0);
            code.push(OP_LOAD_T);
            emit_push(&mut code, *t_off_s);
            code.push(OP_SUB);
            code.push(OP_HEAVISIDE);
            code.push(OP_MUL);
            code.push(OP_MIN);
            code.push(OP_SUB);
            code.push(OP_MUL);
            code.push(OP_RETURN);
        }
        TimeEnvelopeIR::PiecewiseLinear { points } => {
            if points.is_empty() {
                emit_push(&mut code, 0.0);
                code.push(OP_RETURN);
            } else {
                if !points[0].time_s.is_finite() || !points[0].value.is_finite() {
                    return Err(RunError {
                        message: "MTJ piecewise-linear envelope contains non-finite knot"
                            .to_string(),
                    });
                }
                emit_push(&mut code, points[0].value);
                for window in points.windows(2) {
                    let p0 = &window[0];
                    let p1 = &window[1];
                    if ![p0.time_s, p0.value, p1.time_s, p1.value]
                        .into_iter()
                        .all(f64::is_finite)
                    {
                        return Err(RunError {
                            message: "MTJ piecewise-linear envelope contains non-finite knot"
                                .to_string(),
                        });
                    }
                    let dt = p1.time_s - p0.time_s;
                    if dt <= 0.0 {
                        return Err(RunError {
                            message: "MTJ piecewise-linear envelope knots must be strictly increasing"
                                .to_string(),
                        });
                    }
                    let slope = (p1.value - p0.value) / dt;
                    emit_push(&mut code, slope);
                    code.push(OP_LOAD_T);
                    emit_push(&mut code, p0.time_s);
                    code.push(OP_MAX);
                    emit_push(&mut code, p1.time_s);
                    code.push(OP_MIN);
                    emit_push(&mut code, p0.time_s);
                    code.push(OP_SUB);
                    code.push(OP_MUL);
                    code.push(OP_ADD);
                }
                code.push(OP_RETURN);
            }
        }
        TimeEnvelopeIR::Sinc {
            amplitude,
            center_s,
            bandwidth_hz,
            offset,
        } => {
            if ![*amplitude, *center_s, *bandwidth_hz, *offset]
                .into_iter()
                .all(f64::is_finite)
            {
                return Err(RunError {
                    message: "MTJ sinc time envelope parameters must be finite".to_string(),
                });
            }
            if *bandwidth_hz == 0.0 {
                emit_push(&mut code, offset + amplitude);
                code.push(OP_RETURN);
            } else {
                let pi_bw = PI * bandwidth_hz;
                let eps = 1.0e-12 * PI;
                emit_push(&mut code, *offset);
                emit_push(&mut code, *amplitude);
                emit_sinc_clamped_arg(&mut code, pi_bw, *center_s, eps);
                code.push(OP_SIN);
                emit_sinc_clamped_arg(&mut code, pi_bw, *center_s, eps);
                code.push(OP_DIV);
                code.push(OP_MUL);
                code.push(OP_ADD);
                code.push(OP_RETURN);
            }
        }
        TimeEnvelopeIR::Tabulated { artifact_ref, .. } => {
            return Err(RunError {
                message: format!(
                    "MTJ CUDA time envelope requires materialized artifact '{artifact_ref}'"
                ),
            });
        }
    }

    if code.len() > fullmag_expr::MAX_TIME_PROGRAM_WORDS {
        return Err(RunError {
            message: format!(
                "MTJ compiled time envelope exceeds max {} bytecode words",
                fullmag_expr::MAX_TIME_PROGRAM_WORDS
            ),
        });
    }
    if !fullmag_expr::eval_time_program(&code, 0.0).is_finite() {
        return Err(RunError {
            message: "MTJ compiled time envelope failed self-check at t = 0".to_string(),
        });
    }
    Ok(code)
}

#[cfg(feature = "cuda")]
fn prefix_v1(struct_size: usize, required_features: u64) -> ffi::fullmag_abi_prefix_v1 {
    ffi::fullmag_abi_prefix_v1 {
        abi_version: ffi::FULLMAG_MTJ_ABI_V1,
        struct_version: ffi::FULLMAG_MTJ_STRUCT_VERSION_V1,
        struct_size: struct_size as u32,
        reserved_flags: 0,
        required_features,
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

#[cfg(feature = "cuda")]
fn build_circuit_attach_desc(
    circ: &ResolvedFdmExternalCircuitIR,
    dc_prog: Option<&[f64]>,
    fl_prog: Option<&[f64]>,
    lockin_window_start_s: f64,
    lockin_window_end_s: Option<f64>,
    v_dc_baseline_v: f64,
    initial_state: Option<&ffi::fullmag_mtj_circuit_stage_state_v1>,
) -> ffi::fullmag_fdm_mtj_circuit_attach_desc_v1 {
    let topology = match circ.topology {
        ExternalCircuitTopologyIR::FourTerminal => ffi::FULLMAG_MTJ_CIRCUIT_FOUR_TERMINAL,
        ExternalCircuitTopologyIR::TwoTerminalWithFieldLine => {
            ffi::FULLMAG_MTJ_CIRCUIT_TWO_TERMINAL_WITH_FL
        }
        ExternalCircuitTopologyIR::SeriesRectenna => ffi::FULLMAG_MTJ_CIRCUIT_SERIES_RECTENNA,
    };
    let dc_source_kind = match circ.dc_source_kind {
        MtjDcSourceKindIR::None => ffi::FULLMAG_MTJ_DC_SOURCE_NONE,
        MtjDcSourceKindIR::Current => ffi::FULLMAG_MTJ_DC_SOURCE_CURRENT,
        MtjDcSourceKindIR::Voltage => ffi::FULLMAG_MTJ_DC_SOURCE_VOLTAGE,
    };
    let rf_v_th_peak_v = if circ.rf_enabled {
        circ.rf_power_dbm
            .map(|p_dbm| {
                let p_inc_w = 10.0_f64.powf((p_dbm - 30.0) / 10.0);
                (8.0 * circ.z0_ohm * p_inc_w).sqrt()
            })
            .unwrap_or(0.0)
    } else {
        0.0
    };
    let ideal_bias_tee = u32::from(circ.bias_tee_c_f.is_none() && circ.bias_tee_l_h.is_none());
    let (dc_ptr, dc_len) = match dc_prog {
        Some(prog) if !prog.is_empty() => (prog.as_ptr(), prog.len() as u64),
        _ => (std::ptr::null(), 0),
    };
    let (fl_ptr, fl_len) = match fl_prog {
        Some(prog) if !prog.is_empty() => (prog.as_ptr(), prog.len() as u64),
        _ => (std::ptr::null(), 0),
    };

    ffi::fullmag_fdm_mtj_circuit_attach_desc_v1 {
        base: ffi::fullmag_mtj_circuit_desc_v1 {
            prefix: prefix_v1(
                std::mem::size_of::<ffi::fullmag_mtj_circuit_desc_v1>(),
                ffi::FULLMAG_MTJ_FEAT_STRICT_RESIDENCY | ffi::FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE,
            ),
            topology,
            dc_source_kind,
            rf_enabled: u32::from(circ.rf_enabled),
            has_r_load: u32::from(circ.r_load_ohm.is_some()),
            z0_ohm: circ.z0_ohm,
            r_series_ohm: circ.r_series_ohm,
            r_shunt_ohm: circ.r_shunt_ohm.unwrap_or(0.0),
            c_pad_f: circ.c_pad_f,
            l_field_line_h: circ.l_field_line_h,
            bias_tee_c_f: circ.bias_tee_c_f.unwrap_or(0.0),
            bias_tee_l_h: circ.bias_tee_l_h.unwrap_or(0.0),
            r_load_ohm: circ.r_load_ohm.unwrap_or(0.0),
            dc_bias_si: circ.dc_bias_si,
            rf_v_th_peak_v,
            rf_frequency_hz: circ.rf_frequency_hz,
            rf_phase_rad: circ.rf_phase_rad,
        },
        tunnel_barrier_index: circ.tunnel_barrier_index,
        ideal_bias_tee,
        lockin_enabled: u32::from(circ.rf_enabled),
        newton_max_iters: circ.newton_max_iters,
        newton_tol_v: circ.newton_tol_v,
        lockin_window_start_s,
        lockin_window_end_s: lockin_window_end_s.unwrap_or(1.0e100),
        dc_envelope_program: dc_ptr,
        dc_envelope_program_len: dc_len,
        fl_ext_program: fl_ptr,
        fl_ext_program_len: fl_len,
        initial_state: initial_state.map_or(std::ptr::null(), |s| s as *const _),
        fl_ext_current_a: circ.field_line_ext_current_a.unwrap_or(0.0),
        v_dc_baseline_v,
    }
}

/// Attach resolved Slice M1.2 MTJ transport stack (charge FVM, tunnel barriers, VCMA bindings,
/// dynamic Oersted kernels, elevated field-line basis) and stage-coupled ExternalCircuit DAE
/// to a newly created multilayer CUDA backend handle.
///
/// Must be called strictly AFTER `fullmag_fdm_backend_set_multilayer_mtj_v1` (with `vcma_enabled`
/// populated on any VCMA-bound iPMA descriptor).
#[cfg(feature = "cuda")]
pub(crate) fn attach_multilayer_mtj_transport_and_circuit(
    handle: *mut ffi::fullmag_fdm_backend,
    plan: &FdmMultilayerPlanIR,
) -> Result<(), RunError> {
    let Some(ref transport) = plan.mtj_transport else {
        if plan.mtj_circuit.is_some() {
            return Err(RunError {
                message: "mtj_circuit_requires_tunnel_barrier: external circuit cannot attach without resolved MTJ transport stack".to_string(),
            });
        }
        return Ok(());
    };

    attach_transport_stack(handle, plan, transport)?;

    if let Some(ref circuit) = plan.mtj_circuit {
        let dc_prog = circuit
            .dc_envelope
            .as_ref()
            .map(compile_time_envelope_to_program)
            .transpose()?;
        let fl_prog = circuit
            .field_line_ext_envelope
            .as_ref()
            .map(compile_time_envelope_to_program)
            .transpose()?;
        let attach_desc = build_circuit_attach_desc(
            circuit,
            dc_prog.as_deref(),
            fl_prog.as_deref(),
            0.0,
            None,
            0.0,
            None,
        );
        let rc = unsafe {
            ffi::fullmag_fdm_backend_set_multilayer_mtj_circuit_v1(handle, &attach_desc)
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(handle_last_error(
                handle,
                "failed to attach multilayer MTJ external circuit DAE on CUDA FDM backend",
            ));
        }
    } else {
        // Attach a zero-bias open-circuit 4T descriptor so tunnel barriers without an explicit
        // ExternalCircuit execute identically to CPU (V_junc = 0, I_MTJ = 0, I_FL = 0).
        let zero_circuit = ResolvedFdmExternalCircuitIR {
            id: "mtj_zero_bias_open_circuit".to_string(),
            topology: ExternalCircuitTopologyIR::FourTerminal,
            tunnel_barrier_index: 0,
            tunnel_barrier_id: transport
                .tunnel_barriers
                .first()
                .map(|b| b.id.clone())
                .unwrap_or_default(),
            top_terminal_id: "top".to_string(),
            bottom_terminal_id: "bottom".to_string(),
            dc_source_kind: MtjDcSourceKindIR::None,
            dc_bias_si: 0.0,
            dc_envelope: None,
            rf_enabled: false,
            z0_ohm: 50.0,
            rf_power_dbm: None,
            rf_v_th_peak_v: 0.0,
            rf_frequency_hz: 0.0,
            rf_phase_rad: 0.0,
            r_series_ohm: 0.0,
            r_shunt_ohm: None,
            c_pad_f: 0.0,
            l_field_line_h: 0.0,
            bias_tee_c_f: None,
            bias_tee_l_h: None,
            ideal_bias_tee: true,
            r_load_ohm: None,
            field_line_ext_current_a: None,
            field_line_ext_envelope: None,
            newton_tol_v: 1.0e-12,
            newton_max_iters: 24,
        };
        let attach_desc = build_circuit_attach_desc(
            &zero_circuit,
            None,
            None,
            0.0,
            None,
            0.0,
            None,
        );
        let rc = unsafe {
            ffi::fullmag_fdm_backend_set_multilayer_mtj_circuit_v1(handle, &attach_desc)
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(handle_last_error(
                handle,
                "failed to attach default zero-bias MTJ circuit on CUDA FDM backend",
            ));
        }
    }

    Ok(())
}

#[cfg(feature = "cuda")]
fn attach_transport_stack(
    handle: *mut ffi::fullmag_fdm_backend,
    plan: &FdmMultilayerPlanIR,
    transport: &ResolvedFdmMtjTransportPlanIR,
) -> Result<(), RunError> {
    let active_masks_u8: Vec<Option<Vec<u8>>> = transport
        .charge_layers
        .iter()
        .map(|layer| {
            layer
                .active_mask
                .as_ref()
                .map(|mask| mask.iter().map(|&active| u8::from(active)).collect())
        })
        .collect();

    let mut charge_layer_descs = Vec::with_capacity(transport.charge_layers.len());
    for (layer, mask_u8) in transport.charge_layers.iter().zip(active_masks_u8.iter()) {
        let cell_count = u64::from(layer.native_grid[0])
            * u64::from(layer.native_grid[1])
            * u64::from(layer.native_grid[2]);
        let sigma_ptr = layer
            .sigma_cell_spm
            .as_ref()
            .filter(|v| !v.is_empty())
            .map_or(std::ptr::null(), Vec::as_ptr);
        let mask_ptr = mask_u8
            .as_ref()
            .filter(|v| !v.is_empty())
            .map_or(std::ptr::null(), Vec::as_ptr);
        charge_layer_descs.push(ffi::fullmag_fdm_mtj_charge_layer_desc_v1 {
            is_magnetic_layer: u32::from(layer.magnetic_layer_index.is_some()),
            magnetic_layer_index: layer.magnetic_layer_index.unwrap_or(u32::MAX),
            nx: layer.native_grid[0],
            ny: layer.native_grid[1],
            nz: layer.native_grid[2],
            reserved0: 0,
            dx_m: layer.native_cell_size[0],
            dy_m: layer.native_cell_size[1],
            dz_m: layer.native_cell_size[2],
            origin_z_m: layer.native_origin[2],
            sigma_scalar_spm: layer.sigma_scalar_spm,
            sigma_cell_spm: sigma_ptr,
            active_mask: mask_ptr,
            cell_count,
        });
    }

    let mut barrier_descs = Vec::with_capacity(transport.tunnel_barriers.len());
    let mut any_stt = false;
    for b in &transport.tunnel_barriers {
        if b.lower_cell_ids.len() != b.upper_cell_ids.len()
            || b.lower_cell_ids.len() != b.face_areas_m2.len()
        {
            return Err(RunError {
                message: format!(
                    "MTJ tunnel barrier '{}' face index/area array lengths do not match",
                    b.id
                ),
            });
        }
        let pair_count = u32::try_from(b.face_areas_m2.len()).map_err(|_| RunError {
            message: format!("MTJ tunnel barrier '{}' pair_count exceeds u32", b.id),
        })?;
        let refresh_mode = match b.refresh_mode {
            TunnelRefreshModeIR::PerRkStage => ffi::FULLMAG_MTJ_REFRESH_PER_RK_STAGE,
            TunnelRefreshModeIR::UnitBiasLinearScaling => ffi::FULLMAG_MTJ_REFRESH_UNIT_BIAS_LINEAR,
            TunnelRefreshModeIR::MagnetizationThreshold => ffi::FULLMAG_MTJ_REFRESH_MAG_THRESHOLD,
        };
        let breakdown_policy = match b.breakdown_policy {
            TunnelBreakdownPolicyIR::AbortStage => ffi::FULLMAG_MTJ_BREAKDOWN_ABORT_STAGE,
            TunnelBreakdownPolicyIR::WarnAndRecord => ffi::FULLMAG_MTJ_BREAKDOWN_WARN_AND_RECORD,
        };
        if b.enable_stt {
            any_stt = true;
        }
        let mut barrier_features =
            ffi::FULLMAG_MTJ_FEAT_STRICT_RESIDENCY | ffi::FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN;
        if b.enable_stt {
            barrier_features |= ffi::FULLMAG_MTJ_FEAT_DYNAMIC_RL_STT;
        }
        barrier_descs.push(ffi::fullmag_fdm_mtj_tunnel_barrier_desc_v1 {
            base: ffi::fullmag_mtj_tunnel_barrier_desc_v1 {
                prefix: prefix_v1(
                    std::mem::size_of::<ffi::fullmag_mtj_tunnel_barrier_desc_v1>(),
                    barrier_features,
                ),
                barrier_formulation: ffi::FULLMAG_MTJ_BARRIER_BROKEN_H1_ROBIN,
                refresh_mode,
                reaction_on_reference: u32::from(b.reaction_on_reference),
                breakdown_policy,
                g_p_s_per_m2: b.g_p_s_per_m2,
                g_ap_s_per_m2: b.g_ap_s_per_m2,
                v_half_v: b.v_half_v.unwrap_or(0.0),
                bdr_c1_p_per_v: b.bdr_c1_p_per_v,
                bdr_c2_p_per_v2: b.bdr_c2_p_per_v2,
                bdr_c1_ap_per_v: b.bdr_c1_ap_per_v,
                bdr_c2_ap_per_v2: b.bdr_c2_ap_per_v2,
                torkance_dl_a1: b.torkance_dl_a1,
                torkance_dl_a2: b.torkance_dl_a2,
                torkance_fl_b0: b.torkance_fl_b0,
                torkance_fl_b1: b.torkance_fl_b1,
                torkance_fl_b2: b.torkance_fl_b2,
                v_breakdown_v: b.v_breakdown_v,
                refresh_epsilon_m: b.refresh_epsilon_m.unwrap_or(1.0e-3),
                stack_normal_unit: b.stack_normal_unit,
            },
            lower_charge_layer_index: b.lower_charge_layer_index,
            upper_charge_layer_index: b.upper_charge_layer_index,
            lower_mag_layer_index: b.lower_mag_layer_index,
            upper_mag_layer_index: b.upper_mag_layer_index,
            pair_count,
            pointer_space: ffi::FULLMAG_MTJ_POINTER_SPACE_HOST_READ_ONLY,
            enable_stt: u32::from(b.enable_stt),
            reserved0: 0,
            lower_cell_ids: if b.lower_cell_ids.is_empty() {
                std::ptr::null()
            } else {
                b.lower_cell_ids.as_ptr()
            },
            upper_cell_ids: if b.upper_cell_ids.is_empty() {
                std::ptr::null()
            } else {
                b.upper_cell_ids.as_ptr()
            },
            face_area_m2: if b.face_areas_m2.is_empty() {
                std::ptr::null()
            } else {
                b.face_areas_m2.as_ptr()
            },
            barrier_thickness_m: b.barrier_thickness_m.unwrap_or(0.0),
        });
    }

    let mut vcma_descs = Vec::with_capacity(transport.vcma_bindings.len());
    for binding in &transport.vcma_bindings {
        let face_count =
            u32::try_from(binding.ipma_to_barrier_face_map.len()).map_err(|_| RunError {
                message: "MTJ VCMA binding face_count exceeds u32".to_string(),
            })?;
        vcma_descs.push(ffi::fullmag_fdm_mtj_vcma_binding_v1 {
            ipma_index: binding.ipma_index,
            tunnel_barrier_index: binding.tunnel_barrier_index,
            face_count,
            reserved0: 0,
            ipma_to_barrier_face_map: if binding.ipma_to_barrier_face_map.is_empty() {
                std::ptr::null()
            } else {
                binding.ipma_to_barrier_face_map.as_ptr()
            },
        });
    }

    // Build shared 2D-XY Biot-Savart plane-pair and semi-infinite vertical lead spectra once on host.
    let mut owned_oersted_buffers: Vec<(
        Vec<ffi::fullmag_mtj_complex64_v1>,
        Vec<ffi::fullmag_mtj_complex64_v1>,
        Option<Vec<ffi::fullmag_mtj_complex64_v1>>,
    )> = Vec::new();
    let mut oersted_kernel_descs: Vec<ffi::fullmag_fdm_mtj_oersted_kernel_pair_v1> = Vec::new();

    if transport.oersted.enabled {
        if let Some(oersted_rt) = build_mtj_oersted_runtime(plan, transport)? {
            let planes = oersted_rt.plane_kernel_spectra();
            let leads = oersted_rt.lead_closure_spectra();
            owned_oersted_buffers.reserve(planes.len() + 2 * leads.len());
            oersted_kernel_descs.reserve(planes.len() + 2 * leads.len());

            for p in planes {
                let gx: Vec<ffi::fullmag_mtj_complex64_v1> = p
                    .gx
                    .iter()
                    .map(|c| ffi::fullmag_mtj_complex64_v1 { re: c.re, im: c.im })
                    .collect();
                let gy: Vec<ffi::fullmag_mtj_complex64_v1> = p
                    .gy
                    .iter()
                    .map(|c| ffi::fullmag_mtj_complex64_v1 { re: c.re, im: c.im })
                    .collect();
                let gz: Vec<ffi::fullmag_mtj_complex64_v1> = p
                    .gz
                    .iter()
                    .map(|c| ffi::fullmag_mtj_complex64_v1 { re: c.re, im: c.im })
                    .collect();
                let kernel_len = gx.len() as u64;
                owned_oersted_buffers.push((gx, gy, Some(gz)));
                let (ref gx_buf, ref gy_buf, ref gz_buf) =
                    owned_oersted_buffers[owned_oersted_buffers.len() - 1];
                oersted_kernel_descs.push(ffi::fullmag_fdm_mtj_oersted_kernel_pair_v1 {
                    dst_mag_layer: p.dst_mag_layer as u32,
                    src_cond_layer: p.src_cond_layer as u32,
                    dst_iz: p.dst_iz as u32,
                    src_iz: p.src_iz as u32,
                    fft_nx: p.fft_xy[0] as u32,
                    fft_ny: p.fft_xy[1] as u32,
                    fft_nz: 1,
                    kernel_kind: ffi::FULLMAG_MTJ_OERSTED_KERNEL_VOLUME_3D,
                    gx: gx_buf.as_ptr(),
                    gy: gy_buf.as_ptr(),
                    gz: gz_buf.as_ref().map_or(std::ptr::null(), Vec::as_ptr),
                    kernel_len,
                });
            }

            let top_layer_idx = transport.top_terminal_layer_index as usize;
            let top_nz = transport
                .charge_layers
                .get(top_layer_idx)
                .map_or(1, |l| l.native_grid[2].max(1));
            for lead in leads {
                // Bottom semi-infinite vertical lead (src_iz = 0 on bottom terminal layer)
                {
                    let gx: Vec<ffi::fullmag_mtj_complex64_v1> = lead
                        .bot_gx
                        .iter()
                        .map(|c| ffi::fullmag_mtj_complex64_v1 { re: c.re, im: c.im })
                        .collect();
                    let gy: Vec<ffi::fullmag_mtj_complex64_v1> = lead
                        .bot_gy
                        .iter()
                        .map(|c| ffi::fullmag_mtj_complex64_v1 { re: c.re, im: c.im })
                        .collect();
                    let kernel_len = gx.len() as u64;
                    owned_oersted_buffers.push((gx, gy, None));
                    let (ref gx_buf, ref gy_buf, _) =
                        owned_oersted_buffers[owned_oersted_buffers.len() - 1];
                    oersted_kernel_descs.push(ffi::fullmag_fdm_mtj_oersted_kernel_pair_v1 {
                        dst_mag_layer: lead.dst_mag_layer as u32,
                        src_cond_layer: transport.bottom_terminal_layer_index,
                        dst_iz: lead.dst_iz as u32,
                        src_iz: 0,
                        fft_nx: lead.fft_xy[0] as u32,
                        fft_ny: lead.fft_xy[1] as u32,
                        fft_nz: 1,
                        kernel_kind: ffi::FULLMAG_MTJ_OERSTED_KERNEL_LEAD_BOTTOM_2D,
                        gx: gx_buf.as_ptr(),
                        gy: gy_buf.as_ptr(),
                        gz: std::ptr::null(),
                        kernel_len,
                    });
                }
                // Top semi-infinite vertical lead (src_iz = top_nz - 1 on top terminal layer)
                {
                    let gx: Vec<ffi::fullmag_mtj_complex64_v1> = lead
                        .top_gx
                        .iter()
                        .map(|c| ffi::fullmag_mtj_complex64_v1 { re: c.re, im: c.im })
                        .collect();
                    let gy: Vec<ffi::fullmag_mtj_complex64_v1> = lead
                        .top_gy
                        .iter()
                        .map(|c| ffi::fullmag_mtj_complex64_v1 { re: c.re, im: c.im })
                        .collect();
                    let kernel_len = gx.len() as u64;
                    owned_oersted_buffers.push((gx, gy, None));
                    let (ref gx_buf, ref gy_buf, _) =
                        owned_oersted_buffers[owned_oersted_buffers.len() - 1];
                    oersted_kernel_descs.push(ffi::fullmag_fdm_mtj_oersted_kernel_pair_v1 {
                        dst_mag_layer: lead.dst_mag_layer as u32,
                        src_cond_layer: transport.top_terminal_layer_index,
                        dst_iz: lead.dst_iz as u32,
                        src_iz: top_nz - 1,
                        fft_nx: lead.fft_xy[0] as u32,
                        fft_ny: lead.fft_xy[1] as u32,
                        fft_nz: 1,
                        kernel_kind: ffi::FULLMAG_MTJ_OERSTED_KERNEL_LEAD_TOP_2D,
                        gx: gx_buf.as_ptr(),
                        gy: gy_buf.as_ptr(),
                        gz: std::ptr::null(),
                        kernel_len,
                    });
                }
            }
        }
    }

    // Elevated field-line basis h_FL(r) [m^-1] per magnetic layer (interleaved AoS [hx, hy, hz]).
    let field_line_flat: Vec<Vec<f64>> = match build_mtj_field_line_basis(plan, transport)? {
        Some(per_layer) => per_layer
            .into_iter()
            .map(|layer| {
                let mut flat = Vec::with_capacity(layer.len() * 3);
                for v in layer {
                    flat.push(v[0]);
                    flat.push(v[1]);
                    flat.push(v[2]);
                }
                flat
            })
            .collect(),
        None => Vec::new(),
    };
    let field_line_ptrs: Vec<*const f64> = field_line_flat.iter().map(Vec::as_ptr).collect();

    let oersted_lead_closure = match transport.oersted.lead_closure {
        MtjOerstedLeadClosureIR::None => ffi::FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_NONE,
        MtjOerstedLeadClosureIR::SemiInfiniteZ => {
            ffi::FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_SEMI_INFINITE_Z
        }
    };

    let mut stack_features =
        ffi::FULLMAG_MTJ_FEAT_STRICT_RESIDENCY | ffi::FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN;
    if any_stt {
        stack_features |= ffi::FULLMAG_MTJ_FEAT_DYNAMIC_RL_STT;
    }
    if !vcma_descs.is_empty() {
        stack_features |= ffi::FULLMAG_MTJ_FEAT_IPMA_VCMA;
    }
    if transport.oersted.enabled || !field_line_ptrs.is_empty() {
        stack_features |= ffi::FULLMAG_MTJ_FEAT_MULTI_OERSTED_SUPER;
    }

    let bottom_terminal_cell_count =
        u32::try_from(transport.bottom_terminal_cells.len()).map_err(|_| RunError {
            message: "MTJ bottom_terminal_cells count exceeds u32".to_string(),
        })?;
    let top_terminal_cell_count =
        u32::try_from(transport.top_terminal_cells.len()).map_err(|_| RunError {
            message: "MTJ top_terminal_cells count exceeds u32".to_string(),
        })?;
    let oersted_kernel_count =
        u32::try_from(oersted_kernel_descs.len()).map_err(|_| RunError {
            message: "MTJ oersted_kernel_count exceeds u32".to_string(),
        })?;

    let stack_desc = ffi::fullmag_fdm_mtj_transport_stack_desc_v1 {
        prefix: prefix_v1(
            std::mem::size_of::<ffi::fullmag_fdm_mtj_transport_stack_desc_v1>(),
            stack_features,
        ),
        charge_layers: if charge_layer_descs.is_empty() {
            std::ptr::null()
        } else {
            charge_layer_descs.as_ptr()
        },
        charge_layer_count: charge_layer_descs.len() as u32,
        barrier_count: barrier_descs.len() as u32,
        barriers: if barrier_descs.is_empty() {
            std::ptr::null()
        } else {
            barrier_descs.as_ptr()
        },
        vcma_bindings: if vcma_descs.is_empty() {
            std::ptr::null()
        } else {
            vcma_descs.as_ptr()
        },
        vcma_binding_count: vcma_descs.len() as u32,
        bottom_terminal_layer_index: transport.bottom_terminal_layer_index,
        top_terminal_layer_index: transport.top_terminal_layer_index,
        bottom_terminal_cell_count,
        bottom_terminal_cells: if transport.bottom_terminal_cells.is_empty() {
            std::ptr::null()
        } else {
            transport.bottom_terminal_cells.as_ptr()
        },
        top_terminal_cells: if transport.top_terminal_cells.is_empty() {
            std::ptr::null()
        } else {
            transport.top_terminal_cells.as_ptr()
        },
        top_terminal_cell_count,
        cg_max_iters: transport.cg_max_iters,
        interlayer_contact_resistance_ohm_m2: if transport
            .interlayer_contact_resistance_ohm_m2
            .is_empty()
        {
            std::ptr::null()
        } else {
            transport.interlayer_contact_resistance_ohm_m2.as_ptr()
        },
        cg_rel_tol: transport.cg_rel_tol,
        flux_balance_tol: transport.flux_balance_tol,
        newton_max_iters: transport.newton_max_iters,
        oersted_enabled: u32::from(transport.oersted.enabled),
        oersted_lead_closure,
        oersted_kernel_count,
        oersted_kernels: if oersted_kernel_descs.is_empty() {
            std::ptr::null()
        } else {
            oersted_kernel_descs.as_ptr()
        },
        field_line_basis_xyz_per_mag_layer: if field_line_ptrs.is_empty() {
            std::ptr::null()
        } else {
            field_line_ptrs.as_ptr()
        },
        field_line_basis_layer_count: field_line_ptrs.len() as u32,
        reserved0: 0,
    };

    let rc =
        unsafe { ffi::fullmag_fdm_backend_set_multilayer_mtj_transport_v1(handle, &stack_desc) };
    if rc != ffi::FULLMAG_FDM_OK {
        return Err(handle_last_error(
            handle,
            "failed to attach multilayer MTJ transport stack on CUDA FDM backend",
        ));
    }

    // Keep owned host buffers alive strictly until the FFI upload completes.
    drop(owned_oersted_buffers);
    drop(field_line_flat);
    drop(active_masks_u8);
    Ok(())
}

#[cfg(feature = "cuda")]
impl NativeFdmBackend {
    /// Copy one magnetic layer's dynamic Oersted field `H_oe,tot` [A/m] from device to host.
    pub(crate) fn copy_layer_h_oersted(
        &self,
        layer_index: u32,
        cell_count: usize,
    ) -> Result<Vec<[f64; 3]>, RunError> {
        let len = cell_count.checked_mul(3).ok_or_else(|| RunError {
            message: "CUDA layer Oersted buffer length overflow".to_string(),
        })?;
        let mut flat = vec![0.0_f64; len];
        let rc = unsafe {
            ffi::fullmag_fdm_backend_copy_layer_h_oersted_f64(
                self.handle_ptr(),
                layer_index,
                flat.as_mut_ptr(),
                len as u64,
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_message("copy_layer_h_oersted_f64 failed"));
        }
        let mut out = Vec::with_capacity(cell_count);
        for chunk in flat.chunks_exact(3) {
            out.push([chunk[0], chunk[1], chunk[2]]);
        }
        Ok(out)
    }

    /// Query the latest accepted MTJ circuit stage state, electrical observables, and breakdown status.
    pub(crate) fn get_multilayer_mtj_electrical_v1(
        &self,
    ) -> Result<
        (
            ffi::fullmag_mtj_circuit_stage_state_v1,
            ffi::fullmag_mtj_electrical_observables_v1,
            ffi::fullmag_fdm_mtj_breakdown_info_v1,
        ),
        RunError,
    > {
        let mut state = ffi::fullmag_mtj_circuit_stage_state_v1 {
            prefix: prefix_v1(
                std::mem::size_of::<ffi::fullmag_mtj_circuit_stage_state_v1>(),
                ffi::FULLMAG_MTJ_FEAT_STRICT_RESIDENCY,
            ),
            time_s: 0.0,
            v_c_pad_v: 0.0,
            v_c_bias_tee_v: 0.0,
            i_l_bias_tee_a: 0.0,
            i_l_field_line_a: 0.0,
            v_mtj_v: 0.0,
            i_mtj_a: 0.0,
            i_field_line_a: 0.0,
            r_mtj_ohm: 0.0,
            g_mtj_s: 0.0,
            max_barrier_voltage_v: 0.0,
            lockin_v_dc_acc: 0.0,
            lockin_in_phase_acc: 0.0,
            lockin_quad_acc: 0.0,
            lockin_weight_s: 0.0,
        };
        let mut obs = ffi::fullmag_mtj_electrical_observables_v1 {
            prefix: prefix_v1(
                std::mem::size_of::<ffi::fullmag_mtj_electrical_observables_v1>(),
                ffi::FULLMAG_MTJ_FEAT_STRICT_RESIDENCY,
            ),
            time_s: 0.0,
            mtj_resistance_ohm: 0.0,
            mtj_conductance_s: 0.0,
            mtj_voltage_v: 0.0,
            mtj_current_a: 0.0,
            mtj_tmr_ratio: 0.0,
            mtj_joule_power_w: 0.0,
            mtj_breakdown_ratio: 0.0,
            spin_diode_rectified_voltage_v: 0.0,
            spin_diode_in_phase_v: 0.0,
            spin_diode_quadrature_v: 0.0,
            spin_diode_sensitivity_v_per_w: 0.0,
        };
        let mut breakdown = ffi::fullmag_fdm_mtj_breakdown_info_v1 {
            prefix: prefix_v1(
                std::mem::size_of::<ffi::fullmag_fdm_mtj_breakdown_info_v1>(),
                ffi::FULLMAG_MTJ_FEAT_STRICT_RESIDENCY,
            ),
            triggered: 0,
            barrier_index: 0,
            peak_face_index: 0,
            peak_lower_cell: 0,
            peak_upper_cell: 0,
            reserved0: 0,
            time_s: 0.0,
            peak_voltage_v: 0.0,
            v_breakdown_v: 0.0,
            breakdown_ratio: 0.0,
        };
        let rc = unsafe {
            ffi::fullmag_fdm_backend_get_multilayer_mtj_electrical_v1(
                self.handle_ptr(),
                &mut state,
                &mut obs,
                &mut breakdown,
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_message("get_multilayer_mtj_electrical_v1 failed"));
        }
        Ok((state, obs, breakdown))
    }

    /// Restore an exact MTJ circuit stage state on a persistent GPU backend (checkpoint/restart seam).
    #[allow(dead_code)]
    pub(crate) fn set_multilayer_mtj_circuit_state_v1(
        &mut self,
        state: &ffi::fullmag_mtj_circuit_stage_state_v1,
    ) -> Result<(), RunError> {
        let rc = unsafe {
            ffi::fullmag_fdm_backend_set_multilayer_mtj_circuit_state_v1(self.handle_ptr(), state)
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_message("set_multilayer_mtj_circuit_state_v1 failed"));
        }
        Ok(())
    }

    /// Reconfigure the attached MTJ circuit and optional external field on a persistent GPU backend
    /// without recreating cuFFT plans or transport allocations (M1.2C sweep seam).
    #[allow(dead_code)]
    pub(crate) fn reconfigure_multilayer_mtj_circuit_v1(
        &mut self,
        circ: &ResolvedFdmExternalCircuitIR,
        external_field_am: Option<[f64; 3]>,
        reset_lockin: bool,
        reset_reactive_state: bool,
        lockin_window_start_s: f64,
        lockin_window_end_s: Option<f64>,
        v_dc_baseline_v: f64,
    ) -> Result<(), RunError> {
        let dc_prog = circ
            .dc_envelope
            .as_ref()
            .map(compile_time_envelope_to_program)
            .transpose()?;
        let fl_prog = circ
            .field_line_ext_envelope
            .as_ref()
            .map(compile_time_envelope_to_program)
            .transpose()?;
        let attach_desc = build_circuit_attach_desc(
            circ,
            dc_prog.as_deref(),
            fl_prog.as_deref(),
            lockin_window_start_s,
            lockin_window_end_s,
            v_dc_baseline_v,
            None,
        );
        let h_ext_ptr = external_field_am
            .as_ref()
            .map_or(std::ptr::null(), |h| h.as_ptr());
        let rc = unsafe {
            ffi::fullmag_fdm_backend_reconfigure_multilayer_mtj_circuit_v1(
                self.handle_ptr(),
                &attach_desc,
                h_ext_ptr,
                i32::from(reset_lockin),
                i32::from(reset_reactive_state),
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_message("reconfigure_multilayer_mtj_circuit_v1 failed"));
        }
        Ok(())
    }

    /// Configure online GPU-resident MTJ electrical and vortex-core observables (M1.2C).
    /// Must be called once before step 0 on a multilayer v2 handle.
    pub(crate) fn configure_mtj_observables_v1(
        &mut self,
        plan: &FdmMultilayerPlanIR,
        target_layer_index: usize,
        vortex_enabled: bool,
        vortex_config: &fullmag_engine::mtj_observables::VortexTrackerConfig,
    ) -> Result<(), RunError> {
        let layer = plan.layers.get(target_layer_index).ok_or_else(|| RunError {
            message: format!(
                "configure_mtj_observables_v1 target_layer_index {target_layer_index} out of range (layers={})",
                plan.layers.len()
            ),
        })?;
        let cfg = ffi::fullmag_mtj_vortex_tracker_config_v1 {
            prefix: prefix_v1(
                std::mem::size_of::<ffi::fullmag_mtj_vortex_tracker_config_v1>(),
                ffi::FULLMAG_MTJ_FEAT_STRICT_RESIDENCY,
            ),
            target_layer_index: target_layer_index as u32,
            enabled: u32::from(vortex_enabled),
            min_abs_mz: vortex_config.min_abs_mz,
            weight_power: vortex_config.weight_power,
            chirality_r_in_m: vortex_config.chirality_r_in_m,
            local_energy_aperture_m: vortex_config.local_energy_aperture_m,
            origin_x_m: layer.native_origin[0],
            origin_y_m: layer.native_origin[1],
        };
        let rc = unsafe {
            ffi::fullmag_fdm_backend_configure_mtj_observables_v1(self.handle_ptr(), &cfg)
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_message("configure_mtj_observables_v1 failed"));
        }
        Ok(())
    }

    /// Snapshot device-resident MTJ electrical and/or vortex-core scalar observables (208 B max,
    /// zero full-field D2H transfers).
    pub(crate) fn snapshot_mtj_observables_v1(
        &self,
        include_electrical: bool,
        include_vortex: bool,
    ) -> Result<
        (
            Option<fullmag_quantities::step_data::MtjElectricalObservablesRow>,
            Option<fullmag_quantities::step_data::VortexCoreObservablesRow>,
        ),
        RunError,
    > {
        if !include_electrical && !include_vortex {
            return Ok((None, None));
        }
        let mut out_elec = ffi::fullmag_mtj_electrical_observables_v1 {
            prefix: prefix_v1(
                std::mem::size_of::<ffi::fullmag_mtj_electrical_observables_v1>(),
                ffi::FULLMAG_MTJ_FEAT_STRICT_RESIDENCY,
            ),
            time_s: 0.0,
            mtj_resistance_ohm: 0.0,
            mtj_conductance_s: 0.0,
            mtj_voltage_v: 0.0,
            mtj_current_a: 0.0,
            mtj_tmr_ratio: 0.0,
            mtj_joule_power_w: 0.0,
            mtj_breakdown_ratio: 0.0,
            spin_diode_rectified_voltage_v: 0.0,
            spin_diode_in_phase_v: 0.0,
            spin_diode_quadrature_v: 0.0,
            spin_diode_sensitivity_v_per_w: 0.0,
        };
        let mut out_vortex = ffi::fullmag_vortex_core_state_v1 {
            prefix: prefix_v1(
                std::mem::size_of::<ffi::fullmag_vortex_core_state_v1>(),
                ffi::FULLMAG_MTJ_FEAT_STRICT_RESIDENCY,
            ),
            time_s: 0.0,
            x_core_m: f64::NAN,
            y_core_m: f64::NAN,
            core_radius_m: f64::NAN,
            core_local_energy_j: f64::NAN,
            polarity: 0,
            chirality: 0,
        };
        let elec_ptr = if include_electrical {
            &mut out_elec as *mut _
        } else {
            std::ptr::null_mut()
        };
        let vortex_ptr = if include_vortex {
            &mut out_vortex as *mut _
        } else {
            std::ptr::null_mut()
        };
        let rc = unsafe {
            ffi::fullmag_fdm_backend_snapshot_mtj_observables_v1(
                self.handle_ptr(),
                elec_ptr,
                vortex_ptr,
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_message("snapshot_mtj_observables_v1 failed"));
        }
        let elec_row = include_electrical.then_some(
            fullmag_quantities::step_data::MtjElectricalObservablesRow {
                mtj_resistance_ohm: out_elec.mtj_resistance_ohm,
                mtj_conductance_s: out_elec.mtj_conductance_s,
                mtj_voltage_v: out_elec.mtj_voltage_v,
                mtj_current_a: out_elec.mtj_current_a,
                mtj_tmr_ratio: out_elec.mtj_tmr_ratio,
                mtj_joule_power_w: out_elec.mtj_joule_power_w,
                mtj_breakdown_ratio: out_elec.mtj_breakdown_ratio,
                spin_diode_rectified_voltage_v: out_elec.spin_diode_rectified_voltage_v,
                spin_diode_in_phase_v: out_elec.spin_diode_in_phase_v,
                spin_diode_quadrature_v: out_elec.spin_diode_quadrature_v,
                spin_diode_sensitivity_v_per_w: out_elec.spin_diode_sensitivity_v_per_w,
            },
        );
        let vortex_row = include_vortex.then_some(
            fullmag_quantities::step_data::VortexCoreObservablesRow {
                x_m: out_vortex.x_core_m,
                y_m: out_vortex.y_core_m,
                polarity: out_vortex.polarity,
                chirality: out_vortex.chirality,
                core_radius_m: out_vortex.core_radius_m,
                core_local_energy_j: out_vortex.core_local_energy_j,
                multi_core_detected: (out_vortex.prefix.reserved_flags
                    & ffi::FULLMAG_VORTEX_FLAG_MULTI_CORE_DETECTED)
                    != 0,
            },
        );
        Ok((elec_row, vortex_row))
    }

    /// Build the canonical `mtj/electrical_final.v1.json` artifact from the GPU electrical state.
    pub(crate) fn build_cuda_mtj_final_electrical_artifact(
        &self,
        plan: &FdmMultilayerPlanIR,
    ) -> Result<Option<MtjElectricalFinalArtifactV1>, RunError> {
        let Some(ref transport) = plan.mtj_transport else {
            return Ok(None);
        };
        let (state, obs, bd) = self.get_multilayer_mtj_electrical_v1()?;
        let v_breakdown_v = if bd.v_breakdown_v > 0.0 {
            bd.v_breakdown_v
        } else {
            transport
                .tunnel_barriers
                .iter()
                .map(|b| b.v_breakdown_v)
                .fold(f64::INFINITY, f64::min)
        };
        let r_p_ref_ohm = transport
            .tunnel_barriers
            .first()
            .map(|b| {
                let total_area: f64 = b.face_areas_m2.iter().copied().sum();
                let g_p_total = b.g_p_s_per_m2 * total_area;
                if g_p_total > 0.0 {
                    1.0 / g_p_total
                } else {
                    0.0
                }
            })
            .unwrap_or(0.0);
        let max_barrier_v = state.max_barrier_voltage_v.max(bd.peak_voltage_v);
        let breakdown_ratio = if obs.mtj_breakdown_ratio > 0.0 {
            obs.mtj_breakdown_ratio
        } else if v_breakdown_v.is_finite() && v_breakdown_v > 0.0 {
            max_barrier_v / v_breakdown_v
        } else {
            0.0
        };
        Ok(Some(MtjElectricalFinalArtifactV1 {
            schema_version: "mtj_electrical_final.v1".to_string(),
            time_s: state.time_s,
            v_mtj_v: state.v_mtj_v,
            i_mtj_a: state.i_mtj_a,
            i_field_line_a: state.i_field_line_a,
            r_mtj_ohm: state.r_mtj_ohm,
            g_mtj_s: state.g_mtj_s,
            r_p_ref_ohm,
            joule_power_w: obs.mtj_joule_power_w,
            max_barrier_voltage_v: max_barrier_v,
            v_breakdown_v: if v_breakdown_v.is_finite() {
                v_breakdown_v
            } else {
                0.0
            },
            breakdown_ratio,
            breakdown_triggered: bd.triggered != 0,
            v_c_pad_v: state.v_c_pad_v,
            v_c_bias_tee_v: state.v_c_bias_tee_v,
            i_l_bias_tee_a: state.i_l_bias_tee_a,
            i_l_field_line_a: state.i_l_field_line_a,
            lockin_v_dc_acc: state.lockin_v_dc_acc,
            lockin_in_phase_acc: state.lockin_in_phase_acc,
            lockin_quad_acc: state.lockin_quad_acc,
            lockin_weight_s: state.lockin_weight_s,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time_envelope::evaluate_time_envelope;
    use fullmag_ir::TimeEnvelopePointIR;

    #[test]
    fn compiled_time_envelope_bytecode_matches_cpu_evaluator_across_all_variants() {
        let envelopes = vec![
            TimeEnvelopeIR::Constant { value: 2.5 },
            TimeEnvelopeIR::Sinusoidal {
                amplitude: 0.75,
                frequency_hz: 1.5e9,
                phase_rad: 0.4,
                offset: -0.25,
            },
            TimeEnvelopeIR::Pulse {
                amplitude: 3.0,
                t_on_s: 1.0e-9,
                t_off_s: 2.5e-9,
            },
            TimeEnvelopeIR::PiecewiseLinear {
                points: vec![
                    TimeEnvelopePointIR {
                        time_s: 0.0,
                        value: 0.2,
                    },
                    TimeEnvelopePointIR {
                        time_s: 1.0e-9,
                        value: 1.4,
                    },
                    TimeEnvelopePointIR {
                        time_s: 2.0e-9,
                        value: 0.6,
                    },
                    TimeEnvelopePointIR {
                        time_s: 3.0e-9,
                        value: 2.0,
                    },
                ],
            },
            TimeEnvelopeIR::Sinc {
                amplitude: 1.8,
                center_s: 1.5e-9,
                bandwidth_hz: 2.0e9,
                offset: 0.3,
            },
        ];

        let sample_times = [
            -0.5e-9, 0.0, 0.5e-9, 1.0e-9, 1.5e-9, 2.0e-9, 2.5e-9, 3.0e-9, 4.0e-9,
        ];
        for env in &envelopes {
            let prog = compile_time_envelope_to_program(env)
                .expect("runtime envelope must compile to fullmag_time_expr.v1");
            for &t in &sample_times {
                let expected = evaluate_time_envelope(env, t).expect("cpu envelope");
                let actual = fullmag_expr::eval_time_program(&prog, t);
                assert!(
                    (actual - expected).abs() <= 1.0e-12 * (1.0 + expected.abs()),
                    "envelope {env:?} at t={t}: bytecode={actual} cpu={expected}"
                );
            }
        }
    }
}
