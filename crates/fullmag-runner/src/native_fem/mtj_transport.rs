use crate::native_fem::{non_magnetic_solid_markers_and_objects, PackedNativeMesh};
use crate::types::RunError;
use fullmag_fem_sys as ffi;
use fullmag_ir::mtj::{
    MtjDcSourceKindIR, MtjOerstedLeadClosureIR, ResolvedFdmExternalCircuitIR,
    ResolvedFdmMtjFieldLineBasisIR,
};
use fullmag_ir::{
    ExternalCircuitTopologyIR, FemPlanIR, MeshIR, ResolvedFemMtjTransportIR,
    ResolvedFemTunnelBarrierIR, TunnelBarrierFormulationIR, TunnelBreakdownPolicyIR,
    TunnelRefreshModeIR,
};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::CStr;

#[derive(Debug, Clone, Copy)]
pub(super) struct MtjTransportRuntimeInfo {
    pub v_breakdown_v: f64,
    #[allow(dead_code)]
    pub circuit_enabled: bool,
}

fn handle_last_error(handle: *mut ffi::fullmag_fem_backend, fallback: String) -> RunError {
    let message = unsafe {
        let err = ffi::fullmag_fem_backend_last_error(handle);
        if !err.is_null() {
            CStr::from_ptr(err).to_string_lossy().to_string()
        } else {
            fallback
        }
    };
    RunError { message }
}

fn zeroed_abi_prefix(size: usize, required_features: u64) -> ffi::FullmagAbiPrefixV1 {
    ffi::FullmagAbiPrefixV1::new(size, required_features)
}

fn zeroed_circuit_desc(required_features: u64) -> ffi::mtj_transport::fullmag_mtj_circuit_desc_v1 {
    ffi::mtj_transport::fullmag_mtj_circuit_desc_v1 {
        prefix: zeroed_abi_prefix(
            std::mem::size_of::<ffi::mtj_transport::fullmag_mtj_circuit_desc_v1>(),
            required_features,
        ),
        topology: 0,
        dc_source_kind: 0,
        rf_enabled: 0,
        has_r_load: 0,
        z0_ohm: 0.0,
        r_series_ohm: 0.0,
        r_shunt_ohm: 0.0,
        c_pad_f: 0.0,
        l_field_line_h: 0.0,
        bias_tee_c_f: 0.0,
        bias_tee_l_h: 0.0,
        r_load_ohm: 0.0,
        dc_bias_si: 0.0,
        rf_v_th_peak_v: 0.0,
        rf_frequency_hz: 0.0,
        rf_phase_rad: 0.0,
    }
}

fn build_circuit_desc(
    circ: &ResolvedFdmExternalCircuitIR,
    required_features: u64,
) -> ffi::mtj_transport::fullmag_mtj_circuit_desc_v1 {
    let topology = match circ.topology {
        ExternalCircuitTopologyIR::FourTerminal => ffi::mtj_transport::FULLMAG_MTJ_CIRCUIT_FOUR_TERMINAL,
        ExternalCircuitTopologyIR::TwoTerminalWithFieldLine => {
            ffi::mtj_transport::FULLMAG_MTJ_CIRCUIT_TWO_TERMINAL_WITH_FL
        }
        ExternalCircuitTopologyIR::SeriesRectenna => {
            ffi::mtj_transport::FULLMAG_MTJ_CIRCUIT_SERIES_RECTENNA
        }
    };
    let dc_source_kind = match circ.dc_source_kind {
        MtjDcSourceKindIR::None => ffi::mtj_transport::FULLMAG_MTJ_DC_SOURCE_NONE,
        MtjDcSourceKindIR::Current => ffi::mtj_transport::FULLMAG_MTJ_DC_SOURCE_CURRENT,
        MtjDcSourceKindIR::Voltage => ffi::mtj_transport::FULLMAG_MTJ_DC_SOURCE_VOLTAGE,
    };
    let rf_v_th_peak_v = if circ.rf_enabled {
        if circ.rf_v_th_peak_v > 0.0 {
            circ.rf_v_th_peak_v
        } else {
            circ.rf_power_dbm
                .map(|p_dbm| {
                    let p_inc_w = 10.0_f64.powf((p_dbm - 30.0) / 10.0);
                    (8.0 * circ.z0_ohm * p_inc_w).sqrt()
                })
                .unwrap_or(0.0)
        }
    } else {
        0.0
    };
    ffi::mtj_transport::fullmag_mtj_circuit_desc_v1 {
        prefix: zeroed_abi_prefix(
            std::mem::size_of::<ffi::mtj_transport::fullmag_mtj_circuit_desc_v1>(),
            required_features,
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
    }
}

pub(crate) fn build_fem_field_line_basis(
    plan: &FemPlanIR,
    basis: &ResolvedFdmMtjFieldLineBasisIR,
) -> Result<Vec<f64>, RunError> {
    match basis {
        ResolvedFdmMtjFieldLineBasisIR::AnalyticStrip(strip) => {
            let ux = strip.direction_unit[0];
            let uy = strip.direction_unit[1];
            let u_norm = (ux * ux + uy * uy).sqrt();
            if !u_norm.is_finite() || u_norm <= 1.0e-12 {
                return Err(RunError {
                    message: "MTJ analytic_strip field-line direction must have non-zero in-plane projection"
                        .to_string(),
                });
            }
            let u_hat = [ux / u_norm, uy / u_norm];
            // Right-hand rule for +I along u_hat above the stack (r - r' = -h z_hat): u_hat x (-z_hat).
            let b_hat = [-u_hat[1], u_hat[0], 0.0];

            let (nm_markers_vec, _) = non_magnetic_solid_markers_and_objects(plan);
            let nm_markers: BTreeSet<u32> = nm_markers_vec.into_iter().collect();

            let mut marker_z_bounds: BTreeMap<u32, (f64, f64)> = BTreeMap::new();
            let cell_count = plan.mesh.cell_count();
            for elem_idx in 0..cell_count {
                let marker = plan.mesh.element_markers.get(elem_idx).copied().unwrap_or(1);
                if marker == 0 || nm_markers.contains(&marker) {
                    continue;
                }
                let is_mag = plan
                    .ms_element_field
                    .as_ref()
                    .map_or(plan.material.saturation_magnetisation > 0.0, |ms| {
                        ms.get(elem_idx).copied().unwrap_or(0.0) > 0.0
                    });
                if !is_mag {
                    continue;
                }
                let start = plan.mesh.cells.offsets.get(elem_idx).copied().unwrap_or(0) as usize;
                let end = plan
                    .mesh
                    .cells
                    .offsets
                    .get(elem_idx + 1)
                    .copied()
                    .unwrap_or(start as u32) as usize;
                let nodes = &plan.mesh.cells.nodes[start..end.min(plan.mesh.cells.nodes.len())];
                for &nid in nodes {
                    if let Some(p) = plan.mesh.nodes.get(nid as usize) {
                        marker_z_bounds
                            .entry(marker)
                            .and_modify(|(z_min, z_max)| {
                                *z_min = z_min.min(p[2]);
                                *z_max = z_max.max(p[2]);
                            })
                            .or_insert((p[2], p[2]));
                    }
                }
            }

            let z_ref = marker_z_bounds
                .values()
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(z_min, z_max)| 0.5 * (z_min + z_max))
                .unwrap_or_else(|| {
                    plan.mesh
                        .nodes
                        .iter()
                        .map(|p| p[2])
                        .fold(f64::NEG_INFINITY, f64::max)
                });
            let z_strip = z_ref + strip.height_m;

            let mut flat = Vec::with_capacity(plan.mesh.nodes.len() * 3);
            for p in &plan.mesh.nodes {
                let elevation = (z_strip - p[2]).max(1.0e-12);
                let transfer =
                    fullmag_engine::multilayer_mtj_oersted::analytic_flat_strip_field_line_transfer_y(
                        strip.width_m,
                        elevation,
                    )
                    .map_err(|e| RunError {
                        message: format!("FEM MTJ analytic field-line transfer: {e}"),
                    })?;
                flat.push(transfer * b_hat[0]);
                flat.push(transfer * b_hat[1]);
                flat.push(transfer * b_hat[2]);
            }
            Ok(flat)
        }
        ResolvedFdmMtjFieldLineBasisIR::SolvedAntennaDrive {
            drive_id,
            projection_ref,
            port_mode_id,
            ..
        } => {
            let basis_entry = plan
                .solved_antenna_drive_bases
                .iter()
                .find(|entry| entry.drive.id == *drive_id)
                .ok_or_else(|| RunError {
                    message: format!(
                        "mtj_field_line_basis_missing: SolvedAntennaDrive '{drive_id}' was not materialized onto FEM plan.solved_antenna_drive_bases"
                    ),
                })?;
            if basis_entry.drive.projection_ref != *projection_ref
                || basis_entry.drive.port_mode_id != *port_mode_id
            {
                return Err(RunError {
                    message: format!(
                        "mtj_field_line_basis_mismatch: SolvedAntennaDrive '{drive_id}' projection/port ({}, {}) differs from MTJ plan ({projection_ref}, {port_mode_id})",
                        basis_entry.drive.projection_ref, basis_entry.drive.port_mode_id
                    ),
                });
            }
            if basis_entry.field_xyz_apm_per_a.len() != plan.mesh.nodes.len() {
                return Err(RunError {
                    message: format!(
                        "mtj_field_line_basis_mismatch: SolvedAntennaDrive '{drive_id}' node count {} != mesh node count {}",
                        basis_entry.field_xyz_apm_per_a.len(),
                        plan.mesh.nodes.len()
                    ),
                });
            }
            let mut flat = Vec::with_capacity(plan.mesh.nodes.len() * 3);
            for (idx, h) in basis_entry.field_xyz_apm_per_a.iter().enumerate() {
                if !h.iter().all(|v| v.is_finite()) {
                    return Err(RunError {
                        message: format!(
                            "mtj_field_line_basis_mismatch: SolvedAntennaDrive '{drive_id}' has non-finite H_FL basis component at node {idx}"
                        ),
                    });
                }
                flat.push(h[0]);
                flat.push(h[1]);
                flat.push(h[2]);
            }
            Ok(flat)
        }
        ResolvedFdmMtjFieldLineBasisIR::PrecomputedPerLayer { .. } => Err(RunError {
            message: "mtj_field_line_basis_unsupported_fem: PrecomputedPerLayer field-line basis is not supported on FEM M2.2d-1"
                .to_string(),
        }),
    }
}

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

fn build_volumetric_barrier_desc(
    tb: &ResolvedFemTunnelBarrierIR,
    features: u64,
) -> Result<ffi::mtj_transport::fullmag_fem_mtj_volumetric_barrier_desc_v1, RunError> {
    let thickness_m = tb
        .barrier_thickness_m
        .filter(|t| t.is_finite() && *t > 0.0)
        .ok_or_else(|| RunError {
            message: "VolumetricEffectiveSigma (2B) requires positive finite barrier_thickness_m"
                .to_string(),
        })?;
    if tb.barrier_element_indices.is_empty()
        || tb.barrier_element_indices.len() != tb.barrier_element_facet_indices.len()
    {
        return Err(RunError {
            message: "VolumetricEffectiveSigma (2B) requires matching non-empty barrier element and facet indices"
                .to_string(),
        });
    }
    Ok(
        ffi::mtj_transport::fullmag_fem_mtj_volumetric_barrier_desc_v1 {
            prefix: zeroed_abi_prefix(
                std::mem::size_of::<ffi::mtj_transport::fullmag_fem_mtj_volumetric_barrier_desc_v1>(
                ),
                features,
            ),
            barrier_thickness_m: thickness_m,
            barrier_element_count: tb.barrier_element_indices.len() as u64,
            barrier_element_indices: tb.barrier_element_indices.as_ptr(),
            barrier_element_facet_indices: tb.barrier_element_facet_indices.as_ptr(),
        },
    )
}

pub(super) fn plan_has_tunnel_transport(plan: &FemPlanIR) -> bool {
    plan.mtj_interfaces
        .as_ref()
        .is_some_and(|mtj| mtj.tunnel_transport.is_some())
}

pub(super) fn configure_from_plan(
    handle: *mut ffi::fullmag_fem_backend,
    plan: &FemPlanIR,
) -> Result<Option<MtjTransportRuntimeInfo>, RunError> {
    let Some(transport) = plan
        .mtj_interfaces
        .as_ref()
        .and_then(|mtj| mtj.tunnel_transport.as_ref())
    else {
        return Ok(None);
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
    let is_volumetric_2b = tb.barrier_formulation == TunnelBarrierFormulationIR::VolumetricEffectiveSigma;
    if is_volumetric_2b {
        features |= ffi::FULLMAG_MTJ_FEAT_VOLUMETRIC_BARRIER_2B;
    }

    let has_circuit_or_oersted = transport.external_circuit.is_some() || transport.oersted.enabled;
    let barrier_desc = build_barrier_desc(tb, features);
    let minus_facets_flat: Vec<u32> = tb.minus_facet_nodes.iter().flatten().copied().collect();
    let plus_facets_flat: Vec<u32> = tb.plus_facet_nodes.iter().flatten().copied().collect();

    let cfg = ffi::mtj_transport::fullmag_fem_mtj_tunnel_transport_config_v1 {
        prefix: zeroed_abi_prefix(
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
        refresh_effective_fields: u32::from(!has_circuit_or_oersted),
        reserved0: 0,
    };

    let rc = if is_volumetric_2b {
        let vol_desc = build_volumetric_barrier_desc(tb, features)?;
        unsafe { ffi::mtj_transport::fullmag_fem_mtj_configure_tunnel_transport_v2(handle, &cfg, &vol_desc) }
    } else {
        unsafe { ffi::mtj_transport::fullmag_fem_mtj_configure_tunnel_transport_v1(handle, &cfg) }
    };
    if rc != ffi::FULLMAG_FEM_OK {
        return Err(handle_last_error(
            handle,
            format!("fullmag_fem_mtj_configure_tunnel_transport failed with code {rc}"),
        ));
    }

    if has_circuit_or_oersted {
        let dc_prog = transport
            .external_circuit
            .as_ref()
            .and_then(|c| c.dc_envelope.as_ref())
            .map(crate::time_envelope::compile_time_envelope_to_program)
            .transpose()?;
        let fl_prog = transport
            .external_circuit
            .as_ref()
            .and_then(|c| c.field_line_ext_envelope.as_ref())
            .map(crate::time_envelope::compile_time_envelope_to_program)
            .transpose()?;
        let field_line_basis = if transport.oersted.enabled {
            transport
                .oersted
                .field_line_basis
                .as_ref()
                .map(|basis| build_fem_field_line_basis(plan, basis))
                .transpose()?
        } else {
            None
        };

        let mut cfg_features = 0u64;
        if transport.external_circuit.is_some() {
            cfg_features |= ffi::FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE;
        }
        if transport.oersted.enabled {
            cfg_features |= ffi::FULLMAG_MTJ_FEAT_MULTI_OERSTED_SUPER;
        }

        let (base, ideal_bias_tee, lockin_enabled, newton_max_iters, newton_tol_v, fl_ext_current_a) =
            if let Some(ref circ) = transport.external_circuit {
                (
                    build_circuit_desc(circ, ffi::FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE),
                    u32::from(circ.bias_tee_c_f.is_none() && circ.bias_tee_l_h.is_none()),
                    u32::from(circ.rf_enabled),
                    circ.newton_max_iters,
                    circ.newton_tol_v,
                    circ.field_line_ext_current_a.unwrap_or(0.0),
                )
            } else {
                (zeroed_circuit_desc(0), 1, 0, 24, 1.0e-12, 0.0)
            };

        let oersted_lead_closure = match transport.oersted.lead_closure {
            MtjOerstedLeadClosureIR::None => {
                ffi::mtj_transport::FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_NONE
            }
            MtjOerstedLeadClosureIR::SemiInfiniteZ => {
                ffi::mtj_transport::FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_SEMI_INFINITE_Z
            }
        };

        let (dc_ptr, dc_len) = match dc_prog.as_deref() {
            Some(prog) if !prog.is_empty() => (prog.as_ptr(), prog.len() as u64),
            _ => (std::ptr::null(), 0),
        };
        let (fl_ptr, fl_len) = match fl_prog.as_deref() {
            Some(prog) if !prog.is_empty() => (prog.as_ptr(), prog.len() as u64),
            _ => (std::ptr::null(), 0),
        };
        let (basis_ptr, basis_len) = match field_line_basis.as_deref() {
            Some(vec) if !vec.is_empty() => (vec.as_ptr(), vec.len() as u64),
            _ => (std::ptr::null(), 0),
        };

        let circuit_cfg = ffi::mtj_transport::fullmag_fem_mtj_circuit_config_v1 {
            prefix: zeroed_abi_prefix(
                std::mem::size_of::<ffi::mtj_transport::fullmag_fem_mtj_circuit_config_v1>(),
                cfg_features,
            ),
            base,
            ideal_bias_tee,
            lockin_enabled,
            newton_max_iters,
            oersted_enabled: u32::from(transport.oersted.enabled),
            oersted_lead_closure,
            refresh_effective_fields: 1,
            newton_tol_v,
            lockin_window_start_s: 0.0,
            lockin_window_end_s: 1.0e100,
            fl_ext_current_a,
            v_dc_baseline_v: 0.0,
            dc_envelope_program: dc_ptr,
            dc_envelope_program_len: dc_len,
            fl_ext_program: fl_ptr,
            fl_ext_program_len: fl_len,
            field_line_h_basis_xyz: basis_ptr,
            field_line_h_basis_len: basis_len,
        };

        let crc = unsafe {
            ffi::mtj_transport::fullmag_fem_mtj_configure_circuit_v1(handle, &circuit_cfg)
        };
        if crc != ffi::FULLMAG_FEM_OK {
            return Err(handle_last_error(
                handle,
                format!("fullmag_fem_mtj_configure_circuit_v1 failed with code {crc}"),
            ));
        }
    }

    Ok(Some(MtjTransportRuntimeInfo {
        v_breakdown_v: tb.v_breakdown_v,
        circuit_enabled: transport.external_circuit.is_some(),
    }))
}

pub(super) fn query_state(
    handle: *mut ffi::fullmag_fem_backend,
) -> Result<ffi::mtj_transport::fullmag_fem_mtj_tunnel_transport_state_v1, RunError> {
    let mut state = ffi::mtj_transport::fullmag_fem_mtj_tunnel_transport_state_v1 {
        prefix: zeroed_abi_prefix(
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
        return Err(handle_last_error(
            handle,
            format!("fullmag_fem_mtj_query_tunnel_transport_state_v1 failed with code {rc}"),
        ));
    }
    Ok(state)
}

fn zeroed_stage_state() -> ffi::mtj_transport::fullmag_mtj_circuit_stage_state_v1 {
    ffi::mtj_transport::fullmag_mtj_circuit_stage_state_v1 {
        prefix: zeroed_abi_prefix(
            std::mem::size_of::<ffi::mtj_transport::fullmag_mtj_circuit_stage_state_v1>(),
            0,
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
    }
}

fn zeroed_electrical_observables() -> ffi::mtj_transport::fullmag_mtj_electrical_observables_v1 {
    ffi::mtj_transport::fullmag_mtj_electrical_observables_v1 {
        prefix: zeroed_abi_prefix(
            std::mem::size_of::<ffi::mtj_transport::fullmag_mtj_electrical_observables_v1>(),
            0,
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
    }
}

pub(super) fn query_electrical_observables_row(
    handle: *mut ffi::fullmag_fem_backend,
) -> Result<fullmag_quantities::step_data::MtjElectricalObservablesRow, RunError> {
    let mut obs = zeroed_electrical_observables();
    let rc = unsafe {
        ffi::mtj_transport::fullmag_fem_mtj_query_electrical_observables_v1(
            handle,
            std::ptr::null_mut(),
            &mut obs,
            std::ptr::null_mut(),
        )
    };
    if rc != ffi::FULLMAG_FEM_OK {
        return Err(handle_last_error(
            handle,
            format!("fullmag_fem_mtj_query_electrical_observables_v1 failed with code {rc}"),
        ));
    }
    Ok(fullmag_quantities::step_data::MtjElectricalObservablesRow {
        mtj_resistance_ohm: obs.mtj_resistance_ohm,
        mtj_conductance_s: obs.mtj_conductance_s,
        mtj_voltage_v: obs.mtj_voltage_v,
        mtj_current_a: obs.mtj_current_a,
        mtj_tmr_ratio: obs.mtj_tmr_ratio,
        mtj_joule_power_w: obs.mtj_joule_power_w,
        mtj_breakdown_ratio: obs.mtj_breakdown_ratio,
        spin_diode_rectified_voltage_v: obs.spin_diode_rectified_voltage_v,
        spin_diode_in_phase_v: obs.spin_diode_in_phase_v,
        spin_diode_quadrature_v: obs.spin_diode_quadrature_v,
        spin_diode_sensitivity_v_per_w: obs.spin_diode_sensitivity_v_per_w,
    })
}

pub(super) fn build_final_electrical_artifact(
    handle: *mut ffi::fullmag_fem_backend,
    info: MtjTransportRuntimeInfo,
) -> Result<crate::fdm::cpu::multilayer_mtj_driver::MtjElectricalFinalArtifactV1, RunError> {
    let mut stage_state = zeroed_stage_state();
    let mut obs = zeroed_electrical_observables();
    let mut r_p_ref_ohm = 0.0_f64;
    let rc = unsafe {
        ffi::mtj_transport::fullmag_fem_mtj_query_electrical_observables_v1(
            handle,
            &mut stage_state,
            &mut obs,
            &mut r_p_ref_ohm,
        )
    };
    if rc != ffi::FULLMAG_FEM_OK {
        return Err(handle_last_error(
            handle,
            format!("fullmag_fem_mtj_query_electrical_observables_v1 failed with code {rc}"),
        ));
    }
    let tt_state = query_state(handle)?;
    Ok(
        crate::fdm::cpu::multilayer_mtj_driver::MtjElectricalFinalArtifactV1 {
            schema_version: "mtj_electrical_final.v1".to_string(),
            time_s: stage_state.time_s,
            v_mtj_v: stage_state.v_mtj_v,
            i_mtj_a: stage_state.i_mtj_a,
            i_field_line_a: stage_state.i_field_line_a,
            r_mtj_ohm: stage_state.r_mtj_ohm,
            g_mtj_s: stage_state.g_mtj_s,
            r_p_ref_ohm,
            joule_power_w: obs.mtj_joule_power_w,
            max_barrier_voltage_v: stage_state.max_barrier_voltage_v,
            v_breakdown_v: info.v_breakdown_v,
            breakdown_ratio: obs.mtj_breakdown_ratio,
            breakdown_triggered: tt_state.breakdown_triggered != 0,
            v_c_pad_v: stage_state.v_c_pad_v,
            v_c_bias_tee_v: stage_state.v_c_bias_tee_v,
            i_l_bias_tee_a: stage_state.i_l_bias_tee_a,
            i_l_field_line_a: stage_state.i_l_field_line_a,
            lockin_v_dc_acc: stage_state.lockin_v_dc_acc,
            lockin_in_phase_acc: stage_state.lockin_in_phase_acc,
            lockin_quad_acc: stage_state.lockin_quad_acc,
            lockin_weight_s: stage_state.lockin_weight_s,
        },
    )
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

    let is_volumetric_2b = tb.barrier_formulation == TunnelBarrierFormulationIR::VolumetricEffectiveSigma;
    let oracle_features = ffi::FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN
        | if is_volumetric_2b {
            ffi::FULLMAG_MTJ_FEAT_VOLUMETRIC_BARRIER_2B
        } else {
            0
        };
    let barrier_desc = build_barrier_desc(tb, oracle_features);

    let problem_desc = ffi::mtj_transport::fullmag_fem_tunnel_robin_problem_v1 {
        prefix: ffi::FullmagAbiPrefixV1::new(
            std::mem::size_of::<ffi::mtj_transport::fullmag_fem_tunnel_robin_problem_v1>(),
            oracle_features,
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
            oracle_features,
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
    let rc = if is_volumetric_2b {
        let vol_desc = build_volumetric_barrier_desc(tb, oracle_features)?;
        unsafe {
            ffi::mtj_transport::fullmag_fem_mtj_tunnel_robin_solve_cpu_v2(
                &problem_desc,
                &vol_desc,
                &mut result_desc,
                err_buf.as_mut_ptr(),
                err_buf.len(),
            )
        }
    } else {
        unsafe {
            ffi::mtj_transport::fullmag_fem_mtj_tunnel_robin_solve_cpu_v1(
                &problem_desc,
                &mut result_desc,
                err_buf.as_mut_ptr(),
                err_buf.len(),
            )
        }
    };
    if rc != ffi::FULLMAG_FEM_OK {
        let detail = unsafe { CStr::from_ptr(err_buf.as_ptr()) }
            .to_string_lossy()
            .trim()
            .to_string();
        return Err(RunError {
            message: if detail.is_empty() {
                format!("fullmag_fem_mtj_tunnel_robin_solve_cpu failed with code {rc}")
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

#[allow(clippy::too_many_arguments)]
pub(super) fn reconfigure_circuit_for_sweep(
    handle: *mut ffi::fullmag_fem_backend,
    circ: &ResolvedFdmExternalCircuitIR,
    oersted_enabled: bool,
    oersted_lead_closure: MtjOerstedLeadClosureIR,
    field_line_h_basis_xyz: Option<&[f64]>,
    lockin_window_start_s: f64,
    lockin_window_end_s: Option<f64>,
    v_dc_baseline_v: f64,
) -> Result<(), RunError> {
    let mut cfg_features = ffi::FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE;
    if oersted_enabled {
        cfg_features |= ffi::FULLMAG_MTJ_FEAT_MULTI_OERSTED_SUPER;
    }
    let closure = match oersted_lead_closure {
        MtjOerstedLeadClosureIR::None => ffi::mtj_transport::FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_NONE,
        MtjOerstedLeadClosureIR::SemiInfiniteZ => {
            ffi::mtj_transport::FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_SEMI_INFINITE_Z
        }
    };
    let (basis_ptr, basis_len) = match field_line_h_basis_xyz {
        Some(vec) if oersted_enabled && !vec.is_empty() => (vec.as_ptr(), vec.len() as u64),
        _ => (std::ptr::null(), 0),
    };
    let circuit_cfg = ffi::mtj_transport::fullmag_fem_mtj_circuit_config_v1 {
        prefix: zeroed_abi_prefix(
            std::mem::size_of::<ffi::mtj_transport::fullmag_fem_mtj_circuit_config_v1>(),
            cfg_features,
        ),
        base: build_circuit_desc(circ, ffi::FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE),
        ideal_bias_tee: u32::from(circ.bias_tee_c_f.is_none() && circ.bias_tee_l_h.is_none()),
        lockin_enabled: u32::from(circ.rf_enabled),
        newton_max_iters: circ.newton_max_iters,
        oersted_enabled: u32::from(oersted_enabled),
        oersted_lead_closure: closure,
        refresh_effective_fields: 1,
        newton_tol_v: circ.newton_tol_v,
        lockin_window_start_s,
        lockin_window_end_s: lockin_window_end_s.unwrap_or(1.0e100),
        fl_ext_current_a: circ.field_line_ext_current_a.unwrap_or(0.0),
        v_dc_baseline_v,
        dc_envelope_program: std::ptr::null(),
        dc_envelope_program_len: 0,
        fl_ext_program: std::ptr::null(),
        fl_ext_program_len: 0,
        field_line_h_basis_xyz: basis_ptr,
        field_line_h_basis_len: basis_len,
    };
    let rc =
        unsafe { ffi::mtj_transport::fullmag_fem_mtj_configure_circuit_v1(handle, &circuit_cfg) };
    if rc != ffi::FULLMAG_FEM_OK {
        return Err(handle_last_error(
            handle,
            format!("fullmag_fem_mtj_configure_circuit_v1 (sweep) failed with code {rc}"),
        ));
    }
    Ok(())
}

pub(super) fn query_electrical_summary_detail(
    handle: *mut ffi::fullmag_fem_backend,
) -> Result<(f64, f64, f64), RunError> {
    let mut stage_state = zeroed_stage_state();
    let mut obs = zeroed_electrical_observables();
    let mut r_p_ref_ohm = 0.0_f64;
    let rc = unsafe {
        ffi::mtj_transport::fullmag_fem_mtj_query_electrical_observables_v1(
            handle,
            &mut stage_state,
            &mut obs,
            &mut r_p_ref_ohm,
        )
    };
    if rc != ffi::FULLMAG_FEM_OK {
        return Err(handle_last_error(
            handle,
            format!("fullmag_fem_mtj_query_electrical_observables_v1 failed with code {rc}"),
        ));
    }
    Ok((
        stage_state.max_barrier_voltage_v,
        stage_state.lockin_weight_s,
        r_p_ref_ohm,
    ))
}

/// Resolve magnetic body node volume weights `(node_index, volume_m3)` per `object_id`
/// and choose the default free-layer / top magnetic object ID.
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) fn compute_fem_body_node_weights(
    plan: &FemPlanIR,
    preferred_top_object_id: Option<&str>,
) -> (BTreeMap<String, Vec<(usize, f64)>>, String) {
    let mut marker_to_object: BTreeMap<u32, String> = BTreeMap::new();
    if let Some(cert) = plan
        .mesh_build_report
        .as_ref()
        .and_then(|r| r.mixed_layer_topology_certificate_v3.as_ref())
    {
        for reg in &cert.magnetic_regions {
            marker_to_object.insert(reg.body_marker, reg.object_id.clone());
        }
    }
    if marker_to_object.is_empty() {
        for seg in &plan.object_segments {
            if seg.object_id != "__air__" {
                if let Some(&m) = plan.mesh.element_markers.get(seg.element_start as usize) {
                    if m != 0 {
                        marker_to_object
                            .entry(m)
                            .or_insert_with(|| seg.object_id.clone());
                    }
                }
            }
        }
    }
    if marker_to_object.is_empty() {
        for rm in &plan.region_materials {
            if rm.element_marker != 0 && rm.material.saturation_magnetisation > 0.0 {
                marker_to_object
                    .entry(rm.element_marker)
                    .or_insert_with(|| rm.object_id.clone());
            }
        }
    }
    let fallback_standalone_object = if marker_to_object.is_empty() {
        Some(preferred_top_object_id.unwrap_or("free").to_string())
    } else {
        None
    };
    let (nm_markers_vec, _) = non_magnetic_solid_markers_and_objects(plan);
    let nm_markers: BTreeSet<u32> = nm_markers_vec.into_iter().collect();

    let mut per_body: BTreeMap<String, BTreeMap<usize, f64>> = BTreeMap::new();
    for (elem_idx, cell_type) in plan.mesh.cells.types.iter().copied().enumerate() {
        let marker = plan.mesh.element_markers.get(elem_idx).copied().unwrap_or(1);
        if marker == 0 || nm_markers.contains(&marker) {
            continue;
        }
        let is_mag = plan
            .ms_element_field
            .as_ref()
            .and_then(|f| f.get(elem_idx).copied())
            .map_or(true, |ms| ms > 0.0);
        if !is_mag {
            continue;
        }
        let obj_id = if let Some(id) = marker_to_object.get(&marker) {
            id.as_str()
        } else if let Some(ref fallback_id) = fallback_standalone_object {
            fallback_id.as_str()
        } else {
            continue;
        };
        let Some(nodes) = plan.mesh.cells.item_nodes(elem_idx) else {
            continue;
        };
        if nodes.is_empty() {
            continue;
        }
        if cell_type == fullmag_ir::FemCellTypeIR::Prism6 && nodes.len() == 6 {
            if let Ok(vols) =
                super::mtj_interfaces::prism6_nodal_lumped_volumes(&plan.mesh.nodes, nodes)
            {
                let entry = per_body.entry(obj_id.to_string()).or_default();
                for (idx, &nid) in nodes.iter().enumerate() {
                    *entry.entry(nid as usize).or_insert(0.0) += vols[idx].max(0.0);
                }
                continue;
            }
        }
        let pts: Vec<[f64; 3]> = nodes
            .iter()
            .filter_map(|&nid| plan.mesh.nodes.get(nid as usize).copied())
            .collect();
        let vol = if pts.len() == nodes.len() {
            fullmag_ir::cell_volume(cell_type, &pts)
                .ok()
                .filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(1.0)
        } else {
            1.0
        };
        let w_node = vol / (nodes.len() as f64);
        let entry = per_body.entry(obj_id.to_string()).or_default();
        for &nid in nodes {
            *entry.entry(nid as usize).or_insert(0.0) += w_node;
        }
    }

    let mut body_node_weights = BTreeMap::new();
    let mut best_z_id = String::new();
    let mut best_z = f64::NEG_INFINITY;
    for (obj_id, w_map) in per_body {
        let mut z_sum = 0.0_f64;
        let mut w_sum = 0.0_f64;
        let mut vec_pairs = Vec::with_capacity(w_map.len());
        for (nid, w) in w_map {
            let wt = if w > 0.0 { w } else { 1.0 };
            if let Some(p) = plan.mesh.nodes.get(nid) {
                z_sum += wt * p[2];
                w_sum += wt;
            }
            vec_pairs.push((nid, wt));
        }
        let mean_z = if w_sum > 0.0 { z_sum / w_sum } else { 0.0 };
        if mean_z > best_z {
            best_z = mean_z;
            best_z_id = obj_id.clone();
        }
        body_node_weights.insert(obj_id, vec_pairs);
    }

    let default_id = preferred_top_object_id
        .filter(|id| body_node_weights.contains_key(*id))
        .map(str::to_string)
        .unwrap_or(best_z_id);
    (body_node_weights, default_id)
}

/// Precomputed nodal volume weights and configuration for FEM online vortex core tracking.
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
#[derive(Debug, Clone)]
pub(crate) struct NativeFemVortexTrackerContext {
    pub fl_nodes: Vec<usize>,
    pub fl_weights: Vec<f64>,
    pub config: fullmag_engine::mtj_observables::VortexTrackerConfig,
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
impl NativeFemVortexTrackerContext {
    pub(crate) fn from_plan(
        plan: &FemPlanIR,
        params: Option<&crate::fdm::multilayer::ResolvedVortexTrackerParams>,
    ) -> Option<Self> {
        let preferred_obj = params
            .and_then(|p| p.target_object_id.as_deref())
            .or_else(|| {
                plan.mtj_interfaces
                    .as_ref()
                    .and_then(|m| m.tunnel_transport.as_ref())
                    .and_then(|t| t.tunnel_barriers.first())
                    .map(|b| b.plus_object_id.as_str())
            });
        let (body_node_weights, default_body) = compute_fem_body_node_weights(plan, preferred_obj);
        let (fl_nodes, fl_weights): (Vec<usize>, Vec<f64>) = body_node_weights
            .get(&default_body)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .unzip();
        if fl_nodes.is_empty() {
            return None;
        }
        Some(Self {
            fl_nodes,
            fl_weights,
            config: params.map(|p| p.config).unwrap_or_default(),
        })
    }
}

/// Polarity-agnostic FEM free-layer vortex core tracker and moving-aperture
/// `VortexCoreLocalEnergy` evaluator matching `docs/physics/1040 §2.3` Eqs. (100)–(119).
pub(crate) fn compute_fem_vortex_core(
    mesh: &MeshIR,
    fl_nodes: &[usize],
    fl_weights: &[f64],
    m_xyz: &[[f64; 3]],
    e_total_density_j_per_m3: Option<&[f64]>,
    config: &fullmag_engine::mtj_observables::VortexTrackerConfig,
) -> Option<fullmag_quantities::step_data::VortexCoreObservablesRow> {
    if fl_nodes.is_empty()
        || fl_nodes.len() != fl_weights.len()
        || !config.min_abs_mz.is_finite()
        || config.min_abs_mz < 0.0
        || !config.weight_power.is_finite()
        || config.weight_power <= 0.0
        || !config.chirality_r_in_m.is_finite()
        || config.chirality_r_in_m < 0.0
        || !config.local_energy_aperture_m.is_finite()
        || config.local_energy_aperture_m <= 0.0
    {
        return None;
    }
    for &nid in fl_nodes {
        if nid >= mesh.nodes.len() || nid >= m_xyz.len() {
            return None;
        }
    }
    if let Some(eden) = e_total_density_j_per_m3 {
        if eden.len() < m_xyz.len() {
            return None;
        }
    }

    let expelled = || fullmag_quantities::step_data::VortexCoreObservablesRow {
        x_m: f64::NAN,
        y_m: f64::NAN,
        polarity: 0,
        chirality: 0,
        core_radius_m: f64::NAN,
        core_local_energy_j: f64::NAN,
        multi_core_detected: false,
    };

    let q = config.weight_power;
    let mut peak_abs_mz = -1.0_f64;
    let mut peak_mz = 0.0_f64;
    let mut sum_w_pos = 0.0_f64;
    let mut sum_wx_pos = 0.0_f64;
    let mut sum_wy_pos = 0.0_f64;
    let mut sum_w_neg = 0.0_f64;
    let mut sum_wx_neg = 0.0_f64;
    let mut sum_wy_neg = 0.0_f64;

    for (&nid, &vol) in fl_nodes.iter().zip(fl_weights.iter()) {
        let p = mesh.nodes[nid];
        let m = m_xyz[nid];
        let mz = m[2];
        if !mz.is_finite() || !vol.is_finite() || vol <= 0.0 {
            continue;
        }
        let abs_mz = mz.abs();
        if abs_mz > peak_abs_mz {
            peak_abs_mz = abs_mz;
            peak_mz = mz;
        }
        if mz > 0.0 {
            let w = vol * mz.powf(q);
            sum_w_pos += w;
            sum_wx_pos += w * p[0];
            sum_wy_pos += w * p[1];
        } else if mz < 0.0 {
            let w = vol * (-mz).powf(q);
            sum_w_neg += w;
            sum_wx_neg += w * p[0];
            sum_wy_neg += w * p[1];
        }
    }

    if !peak_abs_mz.is_finite() || peak_abs_mz < config.min_abs_mz || peak_abs_mz < 1.0e-30 {
        return Some(expelled());
    }

    let polarity = if peak_mz > 0.0 { 1 } else { -1 };
    let (total_w, sum_wx, sum_wy) = if polarity > 0 {
        (sum_w_pos, sum_wx_pos, sum_wy_pos)
    } else {
        (sum_w_neg, sum_wx_neg, sum_wy_neg)
    };
    if !total_w.is_finite() || total_w < 1.0e-30 {
        return Some(expelled());
    }
    let x_c = sum_wx / total_w;
    let y_c = sum_wy / total_w;

    let r_in_sq = config.chirality_r_in_m * config.chirality_r_in_m;
    let r_ap_sq = config.local_energy_aperture_m * config.local_energy_aperture_m;
    let pol_f = f64::from(polarity);

    let mut sum_w_r2 = 0.0_f64;
    let mut circ_num = 0.0_f64;
    let mut circ_den = 0.0_f64;
    let mut has_energy = false;
    let mut core_local_energy_j = 0.0_f64;

    for (&nid, &vol) in fl_nodes.iter().zip(fl_weights.iter()) {
        if !vol.is_finite() || vol <= 0.0 {
            continue;
        }
        let p = mesh.nodes[nid];
        let m = m_xyz[nid];
        let dx = p[0] - x_c;
        let dy = p[1] - y_c;
        let r_sq = dx * dx + dy * dy;

        let pmz = pol_f * m[2];
        if pmz > 0.0 && pmz.is_finite() {
            sum_w_r2 += vol * pmz.powf(q) * r_sq;
        }

        if r_sq >= r_in_sq {
            let r = r_sq.sqrt();
            let m_perp = m[0].hypot(m[1]);
            circ_num += vol * (dx * m[1] - dy * m[0]);
            circ_den += vol * r * m_perp;
        }

        if r_sq <= r_ap_sq {
            if let Some(eden) = e_total_density_j_per_m3 {
                let ed = eden[nid];
                if ed.is_finite() {
                    core_local_energy_j += ed * vol;
                    has_energy = true;
                }
            }
        }
    }

    let core_radius_m = (sum_w_r2 / total_w).max(0.0).sqrt();
    let chirality = if circ_den > 1.0e-30 {
        if circ_num >= 0.0 {
            1
        } else {
            -1
        }
    } else {
        0
    };
    let core_local_energy_j = if e_total_density_j_per_m3.is_some() && !has_energy {
        0.0
    } else {
        core_local_energy_j
    };

    let r_sep = (3.0 * core_radius_m).max(2.0 * config.chirality_r_in_m);
    let r_sep_sq = r_sep * r_sep;
    let mut multi_core_detected = false;
    for (&nid, &vol) in fl_nodes.iter().zip(fl_weights.iter()) {
        if !vol.is_finite() || vol <= 0.0 {
            continue;
        }
        let p = mesh.nodes[nid];
        let m = m_xyz[nid];
        let dx = p[0] - x_c;
        let dy = p[1] - y_c;
        if dx * dx + dy * dy > r_sep_sq && m[2].abs() >= config.min_abs_mz {
            multi_core_detected = true;
            break;
        }
    }

    Some(fullmag_quantities::step_data::VortexCoreObservablesRow {
        x_m: x_c,
        y_m: y_c,
        polarity,
        chirality,
        core_radius_m,
        core_local_energy_j,
        multi_core_detected,
    })
}

#[cfg(test)]
mod fem_vortex_tests {
    use super::*;
    use fullmag_engine::mtj_observables::VortexTrackerConfig;

    fn sample_vortex_mesh_and_state(
        center: [f64; 2],
        polarity: f64,
        chirality: f64,
        core_radius_m: f64,
        e_den_peak: f64,
    ) -> (MeshIR, Vec<usize>, Vec<f64>, Vec<[f64; 3]>, Vec<f64>) {
        let mut nodes = Vec::new();
        let mut fl_nodes = Vec::new();
        let mut fl_weights = Vec::new();
        let mut m_xyz = Vec::new();
        let mut e_den = Vec::new();

        // 25x25 non-uniformly weighted planar grid in [-48 nm, +48 nm]^2 (step 4 nm)
        let n = 25usize;
        for iy in 0..n {
            let y = -48.0e-9 + 4.0e-9 * (iy as f64);
            for ix in 0..n {
                let x = -48.0e-9 + 4.0e-9 * (ix as f64);
                let nid = nodes.len();
                nodes.push([x, y, 5.0e-9]);
                fl_nodes.push(nid);
                // Non-uniform nodal weights to verify volume weighting
                let is_boundary = ix == 0 || ix + 1 == n || iy == 0 || iy + 1 == n;
                fl_weights.push(if is_boundary { 0.5e-24 } else { 1.0e-24 });

                let dx = x - center[0];
                let dy = y - center[1];
                let r = dx.hypot(dy);
                let mz = polarity * (-((r / core_radius_m).powi(2))).exp();
                let m_perp = (1.0 - mz * mz).max(0.0).sqrt();
                let (mx, my) = if r > 1.0e-18 {
                    (-chirality * dy / r * m_perp, chirality * dx / r * m_perp)
                } else {
                    (0.0, 0.0)
                };
                m_xyz.push([mx, my, mz]);
                e_den.push(e_den_peak * (-((r / 12.0e-9).powi(2))).exp());
            }
        }
        let mesh = MeshIR {
            nodes,
            ..Default::default()
        };
        (mesh, fl_nodes, fl_weights, m_xyz, e_den)
    }

    #[test]
    fn fem_vortex_core_tracks_both_polarities_chiralities_and_moving_aperture_energy() {
        let cfg = VortexTrackerConfig::default();
        for &(pol, chi) in &[(1.0, 1.0), (-1.0, -1.0)] {
            let (mesh, fl_nodes, fl_weights, m_xyz, e_den) =
                sample_vortex_mesh_and_state([8.0e-9, -8.0e-9], pol, chi, 11.0e-9, 2.5e5);
            let row = compute_fem_vortex_core(
                &mesh,
                &fl_nodes,
                &fl_weights,
                &m_xyz,
                Some(&e_den),
                &cfg,
            )
            .expect("vortex row");
            assert_eq!(row.polarity, pol as i32);
            assert_eq!(row.chirality, chi as i32);
            assert!((row.x_m - 8.0e-9).abs() < 1.0e-9, "x_m={}", row.x_m);
            assert!((row.y_m + 8.0e-9).abs() < 1.0e-9, "y_m={}", row.y_m);
            assert!(
                row.core_radius_m.is_finite()
                    && row.core_radius_m > 4.5e-9
                    && row.core_radius_m < 7.5e-9,
                "core_radius_m={}",
                row.core_radius_m
            );
            assert!(row.core_local_energy_j.is_finite() && row.core_local_energy_j > 0.0);
            assert!(!row.multi_core_detected);
        }
    }

    #[test]
    fn fem_vortex_core_reports_expelled_nan_and_multi_core() {
        let cfg = VortexTrackerConfig::default();
        let (mesh, fl_nodes, fl_weights, mut m_xyz, e_den) =
            sample_vortex_mesh_and_state([0.0, 0.0], 1.0, 1.0, 10.0e-9, 1.0e5);
        for m in &mut m_xyz {
            *m = [1.0, 0.0, 0.05];
        }
        let expelled = compute_fem_vortex_core(
            &mesh,
            &fl_nodes,
            &fl_weights,
            &m_xyz,
            Some(&e_den),
            &cfg,
        )
        .expect("expelled row");
        assert_eq!(expelled.polarity, 0);
        assert_eq!(expelled.chirality, 0);
        assert!(expelled.x_m.is_nan() && expelled.y_m.is_nan());
        assert!(expelled.core_radius_m.is_nan() && expelled.core_local_energy_j.is_nan());
        assert!(!expelled.multi_core_detected);

        let (mesh2, fl_nodes2, fl_weights2, mut m_xyz2, e_den2) =
            sample_vortex_mesh_and_state([-30.0e-9, 0.0], 1.0, 1.0, 7.0e-9, 1.0e5);
        // Inject a secondary out-of-plane peak far from (-30 nm, 0)
        let far_nid = fl_nodes2[fl_nodes2.len() - 1];
        m_xyz2[far_nid] = [0.0, 0.0, -0.95];
        let multi = compute_fem_vortex_core(
            &mesh2,
            &fl_nodes2,
            &fl_weights2,
            &m_xyz2,
            Some(&e_den2),
            &cfg,
        )
        .expect("multi-core row");
        assert!(multi.multi_core_detected);
    }
}
