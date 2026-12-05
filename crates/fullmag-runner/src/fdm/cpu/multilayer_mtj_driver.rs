//! CPU stage-coupled multilayer MTJ transport, VCMA, InterfaceCppSTT, dynamic Oersted,
//! and ExternalCircuit DAE driver (`docs/physics/1020`, `1030`).

use fullmag_engine::circuit::{
    CircuitDaeRollbackSnapshot, CircuitDaeStageResult, ExternalCircuitDae, MtjCircuitConfig,
    MtjCircuitStageSnapshot, MtjCircuitStageState, MtjCircuitTopology, MtjDcSourceKind,
};
use fullmag_engine::multilayer_mtj::{MtjLayerView, MtjVcmaModulation};
use fullmag_engine::multilayer_mtj_oersted::{
    analytic_flat_strip_field_line_transfer_y, MtjOerstedLayerSpec, MtjOerstedLeadClosure,
    MultilayerMtjOerstedRuntime,
};
use fullmag_engine::multilayer_mtj_transport::{
    evaluate_interface_cpp_stt_gilbert_sources, MtjBreakdownInfo, MtjBreakdownPolicy,
    MtjChargeLayerConfig, MtjTransportSolveOutput, MtjTransportStackConfig,
    MtjTunnelBarrierConfig, MtjTunnelRefreshMode, MultilayerMtjTransportSolver,
    TransportRollbackSnapshot,
};
use fullmag_ir::mtj::{
    MtjDcSourceKindIR, MtjOerstedLeadClosureIR, ResolvedFdmExternalCircuitIR,
    ResolvedFdmMtjFieldLineBasisIR, ResolvedFdmMtjTransportPlanIR, ResolvedFdmMtjVcmaBindingIR,
};
use fullmag_ir::{
    ExternalCircuitTopologyIR, FdmMultilayerPlanIR, TimeEnvelopeIR, TunnelBreakdownPolicyIR,
    TunnelRefreshModeIR,
};
use serde::{Deserialize, Serialize};

use crate::time_envelope::evaluate_time_envelope;
use crate::types::RunError;

/// Canonical relative path for the final MTJ electrical/circuit telemetry JSON artifact.
pub(crate) const MTJ_ELECTRICAL_FINAL_ARTIFACT_PATH: &str = "mtj/electrical_final.v1.json";

/// Serializable final MTJ electrical snapshot emitted by both CPU and CUDA multilayer runners.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct MtjElectricalFinalArtifactV1 {
    pub schema_version: String,
    pub time_s: f64,
    pub v_mtj_v: f64,
    pub i_mtj_a: f64,
    pub i_field_line_a: f64,
    pub r_mtj_ohm: f64,
    pub g_mtj_s: f64,
    pub r_p_ref_ohm: f64,
    pub joule_power_w: f64,
    pub max_barrier_voltage_v: f64,
    pub v_breakdown_v: f64,
    pub breakdown_ratio: f64,
    pub breakdown_triggered: bool,
    pub v_c_pad_v: f64,
    pub v_c_bias_tee_v: f64,
    pub i_l_bias_tee_a: f64,
    pub i_l_field_line_a: f64,
    pub lockin_v_dc_acc: f64,
    pub lockin_in_phase_acc: f64,
    pub lockin_quad_acc: f64,
    pub lockin_weight_s: f64,
}

/// Owned VCMA per-binding face voltages aligned with `interfacial_anisotropies[ipma_index]`.
#[derive(Debug, Clone)]
pub(crate) struct OwnedVcmaBindingModulation {
    pub ipma_index: usize,
    pub vcma_xi_j_per_v_m: f64,
    pub barrier_thickness_m: f64,
    pub delta_phi_v: Vec<f64>,
}

impl OwnedVcmaBindingModulation {
    pub(crate) fn as_view(&self) -> MtjVcmaModulation<'_> {
        MtjVcmaModulation {
            ipma_index: self.ipma_index,
            vcma_xi_j_per_v_m: self.vcma_xi_j_per_v_m,
            barrier_thickness_m: self.barrier_thickness_m,
            delta_phi_v: &self.delta_phi_v,
        }
    }
}

/// Stage-level coupling fields/sources produced by one MTJ transport + circuit + Oersted evaluation.
#[derive(Debug, Clone)]
pub(crate) struct MtjStageCoupling {
    pub vcma_modulations: Vec<OwnedVcmaBindingModulation>,
    /// Unconverted Gilbert torque sources `T_G` [s^-1] per magnetic layer.
    pub stt_gilbert_sources: Vec<Vec<[f64; 3]>>,
    /// Non-variational dynamic Oersted field `H_oe,tot` [A/m] per magnetic layer (if enabled).
    pub oersted_fields: Option<Vec<Vec<[f64; 3]>>>,
}

/// Atomic pre-step rollback snapshot for `MultilayerMtjDriver`.
#[derive(Debug, Clone)]
pub(crate) struct MultilayerMtjDriverRollback {
    transport: TransportRollbackSnapshot,
    circuit: Option<CircuitDaeRollbackSnapshot>,
    last_transport_output: Option<MtjTransportSolveOutput>,
    last_oersted_fields: Option<Vec<Vec<[f64; 3]>>>,
    last_i_field_line_a: f64,
}

/// Build the unit-current elevated field-line basis `h_FL(r)` [m^-1] per magnetic layer.
///
/// Shared verbatim between the CPU reference driver and the CUDA FFI attachment path so
/// CPU and GPU consume bit-identical elevated field-line transfer fields.
pub(crate) fn build_mtj_field_line_basis(
    plan: &FdmMultilayerPlanIR,
    transport: &ResolvedFdmMtjTransportPlanIR,
) -> Result<Option<Vec<Vec<[f64; 3]>>>, RunError> {
    let Some(ref basis_ir) = transport.oersted.field_line_basis else {
        return Ok(None);
    };
    match basis_ir {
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
            // Right-hand rule for a strip carrying +I along u_hat above the stack (r - r' = -h z_hat):
            // u_hat x (-z_hat) = (-u_y, u_x, 0).
            let b_hat = [-u_hat[1], u_hat[0], 0.0];

            let max_z_center = plan
                .layers
                .iter()
                .map(|l| {
                    l.native_origin[2]
                        + (l.native_grid[2] as f64 - 0.5) * l.native_cell_size[2]
                })
                .fold(f64::NEG_INFINITY, f64::max);
            let z_strip = max_z_center + strip.height_m;

            let mut per_layer = Vec::with_capacity(plan.layers.len());
            for layer in &plan.layers {
                let [nx, ny, nz] = [
                    layer.native_grid[0] as usize,
                    layer.native_grid[1] as usize,
                    layer.native_grid[2] as usize,
                ];
                let mut field = vec![[0.0; 3]; nx * ny * nz];
                for iz in 0..nz {
                    let z_cell = layer.native_origin[2] + (iz as f64 + 0.5) * layer.native_cell_size[2];
                    let elevation = (z_strip - z_cell).max(1.0e-12);
                    let transfer =
                        analytic_flat_strip_field_line_transfer_y(strip.width_m, elevation)
                            .map_err(|e| RunError {
                                message: format!("MTJ analytic field-line transfer: {e}"),
                            })?;
                    let h_vec = [transfer * b_hat[0], transfer * b_hat[1], transfer * b_hat[2]];
                    for iy in 0..ny {
                        for ix in 0..nx {
                            let cell = ix + nx * (iy + ny * iz);
                            let active = layer
                                .native_active_mask
                                .as_deref()
                                .is_none_or(|mask| mask.get(cell).copied().unwrap_or(false));
                            if active {
                                field[cell] = h_vec;
                            }
                        }
                    }
                }
                per_layer.push(field);
            }
            Ok(Some(per_layer))
        }
        ResolvedFdmMtjFieldLineBasisIR::PrecomputedPerLayer {
            basis_per_layer_m_inv,
        } => {
            if basis_per_layer_m_inv.len() != plan.layers.len() {
                return Err(RunError {
                    message: format!(
                        "MTJ precomputed field-line basis layer count {} != plan layer count {}",
                        basis_per_layer_m_inv.len(),
                        plan.layers.len()
                    ),
                });
            }
            for (li, (basis, layer)) in basis_per_layer_m_inv
                .iter()
                .zip(plan.layers.iter())
                .enumerate()
            {
                let expected = layer
                    .native_grid
                    .iter()
                    .map(|&n| n as usize)
                    .product::<usize>();
                if basis.len() != expected {
                    return Err(RunError {
                        message: format!(
                            "MTJ precomputed field-line basis layer {li} cell count {} != {expected}",
                            basis.len()
                        ),
                    });
                }
            }
            Ok(Some(basis_per_layer_m_inv.clone()))
        }
        ResolvedFdmMtjFieldLineBasisIR::SolvedAntennaDrive {
            drive_id,
            projected_per_layer_m_inv,
            ..
        } => {
            let Some(basis_per_layer) = projected_per_layer_m_inv.as_ref() else {
                return Err(RunError {
                    message: format!(
                        "mtj_field_line_basis_missing: SolvedAntennaDrive '{drive_id}' must be projected onto multilayer FDM layers before execution"
                    ),
                });
            };
            if basis_per_layer.len() != plan.layers.len() {
                return Err(RunError {
                    message: format!(
                        "mtj_field_line_basis_mismatch: SolvedAntennaDrive '{drive_id}' layer count {} != plan layer count {}",
                        basis_per_layer.len(),
                        plan.layers.len()
                    ),
                });
            }
            for (li, (basis, layer)) in basis_per_layer.iter().zip(plan.layers.iter()).enumerate() {
                let expected = layer
                    .native_grid
                    .iter()
                    .map(|&n| n as usize)
                    .product::<usize>();
                if basis.len() != expected {
                    return Err(RunError {
                        message: format!(
                            "mtj_field_line_basis_mismatch: SolvedAntennaDrive '{drive_id}' layer {li} cell count {} != {expected}",
                            basis.len()
                        ),
                    });
                }
                if basis.iter().flatten().any(|v| !v.is_finite()) {
                    return Err(RunError {
                        message: format!(
                            "mtj_field_line_basis_mismatch: SolvedAntennaDrive '{drive_id}' layer {li} contains non-finite values"
                        ),
                    });
                }
            }
            Ok(Some(basis_per_layer.clone()))
        }
    }
}

/// Build the CPU/CUDA-shared `MultilayerMtjOerstedRuntime` from a resolved multilayer plan.
pub(crate) fn build_mtj_oersted_runtime(
    plan: &FdmMultilayerPlanIR,
    transport: &ResolvedFdmMtjTransportPlanIR,
) -> Result<Option<MultilayerMtjOerstedRuntime>, RunError> {
    if !transport.oersted.enabled {
        return Ok(None);
    }
    let mag_specs: Vec<MtjOerstedLayerSpec> = plan
        .layers
        .iter()
        .map(|l| MtjOerstedLayerSpec {
            grid: [
                l.native_grid[0] as usize,
                l.native_grid[1] as usize,
                l.native_grid[2] as usize,
            ],
            cell_size: l.native_cell_size,
            origin: l.native_origin,
            active_mask: l.native_active_mask.clone(),
        })
        .collect();
    let cond_specs: Vec<MtjOerstedLayerSpec> = transport
        .charge_layers
        .iter()
        .map(|l| MtjOerstedLayerSpec {
            grid: [
                l.native_grid[0] as usize,
                l.native_grid[1] as usize,
                l.native_grid[2] as usize,
            ],
            cell_size: l.native_cell_size,
            origin: l.native_origin,
            active_mask: l.active_mask.clone(),
        })
        .collect();
    let lead_closure = match transport.oersted.lead_closure {
        MtjOerstedLeadClosureIR::None => MtjOerstedLeadClosure::None,
        MtjOerstedLeadClosureIR::SemiInfiniteZ => MtjOerstedLeadClosure::SemiInfiniteVerticalLeads,
    };
    let field_line_basis = build_mtj_field_line_basis(plan, transport)?;
    let runtime =
        MultilayerMtjOerstedRuntime::new(mag_specs, cond_specs, lead_closure, field_line_basis)
            .map_err(|e| RunError {
                message: format!("MTJ multilayer Oersted setup failed: {e}"),
            })?;
    Ok(Some(runtime))
}

fn build_circuit_config(circ: &ResolvedFdmExternalCircuitIR) -> MtjCircuitConfig {
    let topology = match circ.topology {
        ExternalCircuitTopologyIR::FourTerminal => MtjCircuitTopology::FourTerminal,
        ExternalCircuitTopologyIR::TwoTerminalWithFieldLine => {
            MtjCircuitTopology::TwoTerminalWithFieldLine
        }
        ExternalCircuitTopologyIR::SeriesRectenna => MtjCircuitTopology::SeriesRectenna,
    };
    let dc_source_kind = match circ.dc_source_kind {
        MtjDcSourceKindIR::None => MtjDcSourceKind::None,
        MtjDcSourceKindIR::Current => MtjDcSourceKind::Current,
        MtjDcSourceKindIR::Voltage => MtjDcSourceKind::Voltage,
    };
    MtjCircuitConfig {
        id: circ.id.clone(),
        topology,
        dc_source_kind,
        dc_bias_si: circ.dc_bias_si,
        rf_enabled: circ.rf_enabled,
        z0_ohm: circ.z0_ohm,
        r_series_ohm: circ.r_series_ohm,
        r_shunt_ohm: circ.r_shunt_ohm,
        c_pad_f: circ.c_pad_f,
        l_field_line_h: circ.l_field_line_h,
        bias_tee_c_f: circ.bias_tee_c_f,
        bias_tee_l_h: circ.bias_tee_l_h,
        r_load_ohm: circ.r_load_ohm,
        rf_power_dbm: circ.rf_power_dbm,
        rf_frequency_hz: circ.rf_frequency_hz,
        rf_phase_rad: circ.rf_phase_rad,
        newton_tol_v: circ.newton_tol_v,
        newton_max_iters: circ.newton_max_iters as usize,
        lockin_enabled: circ.rf_enabled,
        lockin_window_start_s: 0.0,
        lockin_window_end_s: None,
        v_dc_baseline_v: 0.0,
    }
}

/// CPU reference stage-coupled MTJ transport, VCMA, STT, Oersted, and ExternalCircuit driver.
pub(crate) struct MultilayerMtjDriver {
    transport: MultilayerMtjTransportSolver,
    circuit: Option<ExternalCircuitDae>,
    oersted: Option<MultilayerMtjOerstedRuntime>,
    /// Standalone elevated field-line basis `h_FL(r)` [m^-1] per magnetic layer when pillar
    /// self-Oersted (`transport.oersted.enabled`) is disabled, matching CUDA's `need_oersted`.
    field_line_basis_only: Option<Vec<Vec<[f64; 3]>>>,
    vcma_bindings: Vec<ResolvedFdmMtjVcmaBindingIR>,
    gyromagnetic_ratio: f64,
    dc_envelope: Option<TimeEnvelopeIR>,
    field_line_ext_current_a: f64,
    field_line_ext_envelope: Option<TimeEnvelopeIR>,
    last_transport_output: Option<MtjTransportSolveOutput>,
    last_oersted_fields: Option<Vec<Vec<[f64; 3]>>>,
    last_i_field_line_a: f64,
}

impl MultilayerMtjDriver {
    /// Construct the driver if `plan.mtj_transport` is enabled, or return `Ok(None)`.
    pub(crate) fn from_plan(plan: &FdmMultilayerPlanIR) -> Result<Option<Self>, RunError> {
        let Some(ref transport_ir) = plan.mtj_transport else {
            return Ok(None);
        };

        let charge_layers: Vec<MtjChargeLayerConfig> = transport_ir
            .charge_layers
            .iter()
            .map(|l| MtjChargeLayerConfig {
                magnetic_layer_index: l.magnetic_layer_index.map(|i| i as usize),
                grid: [
                    l.native_grid[0] as usize,
                    l.native_grid[1] as usize,
                    l.native_grid[2] as usize,
                ],
                cell_size: l.native_cell_size,
                origin: l.native_origin,
                sigma_scalar_spm: l.sigma_scalar_spm,
                sigma_cell_spm: l.sigma_cell_spm.clone(),
                active_mask: l.active_mask.clone(),
            })
            .collect();

        let barriers: Vec<MtjTunnelBarrierConfig> = transport_ir
            .tunnel_barriers
            .iter()
            .map(|b| {
                let breakdown_policy = match b.breakdown_policy {
                    TunnelBreakdownPolicyIR::AbortStage => MtjBreakdownPolicy::AbortStage,
                    TunnelBreakdownPolicyIR::WarnAndRecord => MtjBreakdownPolicy::WarnAndRecord,
                };
                let refresh_mode = match b.refresh_mode {
                    TunnelRefreshModeIR::PerRkStage => MtjTunnelRefreshMode::PerRkStage,
                    TunnelRefreshModeIR::UnitBiasLinearScaling => {
                        MtjTunnelRefreshMode::UnitBiasLinearScaling
                    }
                    TunnelRefreshModeIR::MagnetizationThreshold => {
                        MtjTunnelRefreshMode::MagnetizationThreshold {
                            epsilon_m: b.refresh_epsilon_m.unwrap_or(1.0e-3),
                        }
                    }
                };
                MtjTunnelBarrierConfig {
                    id: b.id.clone(),
                    lower_charge_layer_index: b.lower_charge_layer_index as usize,
                    upper_charge_layer_index: b.upper_charge_layer_index as usize,
                    lower_mag_layer_index: b.lower_mag_layer_index as usize,
                    upper_mag_layer_index: b.upper_mag_layer_index as usize,
                    lower_cell_ids: b.lower_cell_ids.clone(),
                    upper_cell_ids: b.upper_cell_ids.clone(),
                    face_areas_m2: b.face_areas_m2.clone(),
                    g_p_s_per_m2: b.g_p_s_per_m2,
                    g_ap_s_per_m2: b.g_ap_s_per_m2,
                    v_half_v: b.v_half_v,
                    bdr_c1_p_per_v: b.bdr_c1_p_per_v,
                    bdr_c2_p_per_v2: b.bdr_c2_p_per_v2,
                    bdr_c1_ap_per_v: b.bdr_c1_ap_per_v,
                    bdr_c2_ap_per_v2: b.bdr_c2_ap_per_v2,
                    torkance_dl_a1: b.torkance_dl_a1,
                    torkance_dl_a2: b.torkance_dl_a2,
                    torkance_fl_b0: b.torkance_fl_b0,
                    torkance_fl_b1: b.torkance_fl_b1,
                    torkance_fl_b2: b.torkance_fl_b2,
                    reaction_on_reference: b.reaction_on_reference,
                    enable_stt: b.enable_stt,
                    v_breakdown_v: b.v_breakdown_v,
                    breakdown_policy,
                    refresh_mode,
                    stack_normal_unit: b.stack_normal_unit,
                    barrier_thickness_m: b.barrier_thickness_m,
                }
            })
            .collect();

        let stack_cfg = MtjTransportStackConfig {
            charge_layers,
            interlayer_contact_resistance_ohm_m2: transport_ir
                .interlayer_contact_resistance_ohm_m2
                .clone(),
            barriers,
            bottom_terminal_layer_index: transport_ir.bottom_terminal_layer_index as usize,
            bottom_terminal_cells: transport_ir.bottom_terminal_cells.clone(),
            top_terminal_layer_index: transport_ir.top_terminal_layer_index as usize,
            top_terminal_cells: transport_ir.top_terminal_cells.clone(),
            cg_rel_tol: transport_ir.cg_rel_tol,
            flux_balance_tol: transport_ir.flux_balance_tol,
            cg_max_iters: transport_ir.cg_max_iters as usize,
            newton_max_iters: transport_ir.newton_max_iters as usize,
        };
        let transport = MultilayerMtjTransportSolver::new(stack_cfg).map_err(|e| RunError {
            message: format!("MTJ transport solver initialization failed: {e}"),
        })?;

        let (circuit, dc_envelope, field_line_ext_current_a, field_line_ext_envelope) =
            if let Some(ref circ_ir) = plan.mtj_circuit {
                let cfg = build_circuit_config(circ_ir);
                let dae = ExternalCircuitDae::new(cfg).map_err(|e| RunError {
                    message: format!("MTJ external circuit DAE initialization failed: {e}"),
                })?;
                (
                    Some(dae),
                    circ_ir.dc_envelope.clone(),
                    circ_ir.field_line_ext_current_a.unwrap_or(0.0),
                    circ_ir.field_line_ext_envelope.clone(),
                )
            } else {
                (None, None, 0.0, None)
            };

        let oersted = build_mtj_oersted_runtime(plan, transport_ir)?;
        let field_line_basis_only = if oersted.is_none() {
            build_mtj_field_line_basis(plan, transport_ir)?
        } else {
            None
        };

        Ok(Some(Self {
            transport,
            circuit,
            oersted,
            field_line_basis_only,
            vcma_bindings: transport_ir.vcma_bindings.clone(),
            gyromagnetic_ratio: plan.gyromagnetic_ratio,
            dc_envelope,
            field_line_ext_current_a,
            field_line_ext_envelope,
            last_transport_output: None,
            last_oersted_fields: None,
            last_i_field_line_a: 0.0,
        }))
    }

    pub(crate) fn oersted_enabled(&self) -> bool {
        self.oersted.is_some() || self.field_line_basis_only.is_some()
    }

    fn compute_oersted_fields(
        &self,
        j_c_a_per_m2: &[Vec<[f64; 3]>],
        i_fl_resolved: f64,
        context_label: &str,
    ) -> Result<Option<Vec<Vec<[f64; 3]>>>, RunError> {
        if let Some(ref oersted) = self.oersted {
            let fields = oersted
                .compute_oersted_fields(j_c_a_per_m2, i_fl_resolved)
                .map_err(|e| RunError {
                    message: format!("MTJ {context_label} Oersted evaluation failed: {e}"),
                })?;
            Ok(Some(fields))
        } else if let Some(ref basis_per_layer) = self.field_line_basis_only {
            let fields = basis_per_layer
                .iter()
                .map(|layer| {
                    layer
                        .iter()
                        .map(|h| [h[0] * i_fl_resolved, h[1] * i_fl_resolved, h[2] * i_fl_resolved])
                        .collect::<Vec<[f64; 3]>>()
                })
                .collect::<Vec<_>>();
            Ok(Some(fields))
        } else {
            Ok(None)
        }
    }

    fn eval_drives(&self, t_s: f64) -> Result<(f64, f64), RunError> {
        let dc_mult = match self.dc_envelope.as_ref() {
            Some(env) => evaluate_time_envelope(env, t_s).map_err(|msg| RunError {
                message: format!("MTJ circuit dc_envelope evaluation failed: {msg}"),
            })?,
            None => 1.0,
        };
        let fl_mult = match self.field_line_ext_envelope.as_ref() {
            Some(env) => evaluate_time_envelope(env, t_s).map_err(|msg| RunError {
                message: format!("MTJ field-line envelope evaluation failed: {msg}"),
            })?,
            None => 1.0,
        };
        Ok((dc_mult, self.field_line_ext_current_a * fl_mult))
    }

    fn map_vcma_modulations(
        &self,
        out: &MtjTransportSolveOutput,
    ) -> Vec<OwnedVcmaBindingModulation> {
        self.vcma_bindings
            .iter()
            .map(|binding| {
                let tb_idx = binding.tunnel_barrier_index as usize;
                let barrier_dphi = &out.barrier_delta_phi_v[tb_idx];
                let delta_phi_v = binding
                    .ipma_to_barrier_face_map
                    .iter()
                    .map(|&bf_idx| barrier_dphi.get(bf_idx as usize).copied().unwrap_or(0.0))
                    .collect();
                OwnedVcmaBindingModulation {
                    ipma_index: binding.ipma_index as usize,
                    vcma_xi_j_per_v_m: binding.vcma_xi_j_per_v_m,
                    barrier_thickness_m: binding.barrier_thickness_m,
                    delta_phi_v,
                }
            })
            .collect()
    }

    /// Solve the consistent initial electrical + transport + Oersted state at `t0_s`.
    pub(crate) fn initialize_consistent_state(
        &mut self,
        mag_layers: &[MtjLayerView<'_>],
        t0_s: f64,
    ) -> Result<(), RunError> {
        let (dc_mult, i_fl_ext) = self.eval_drives(t0_s)?;
        let (out, i_fl_resolved) = if let Some(ref mut circuit) = self.circuit {
            let mut last_out: Option<MtjTransportSolveOutput> = None;
            let stage_res = circuit
                .initialize_consistent_state(t0_s, dc_mult, i_fl_ext, |v_junc| {
                    let solve = self.transport.solve_at_voltage_raw(mag_layers, v_junc, t0_s)?;
                    let ret = (
                        solve.i_mtj_a,
                        solve.g_tan_s,
                        solve.breakdown.peak_voltage_v,
                    );
                    last_out = Some(solve);
                    Ok(ret)
                })
                .map_err(|e| RunError {
                    message: format!("MTJ circuit consistent initialization failed: {e}"),
                })?;
            let out = match last_out {
                Some(o) if (o.v_junc_v - stage_res.v_junc_v).abs() <= 1.0e-13 => o,
                _ => self
                    .transport
                    .solve_at_voltage_raw(mag_layers, stage_res.v_junc_v, t0_s)
                    .map_err(|e| RunError {
                        message: format!("MTJ transport consistent initialization failed: {e}"),
                    })?,
            };
            self.transport
                .enforce_breakdown_policy(&out.breakdown)
                .map_err(|e| RunError {
                    message: format!("{e}"),
                })?;
            (out, stage_res.i_field_line_a)
        } else {
            let out = self
                .transport
                .solve_at_voltage(mag_layers, 0.0, t0_s)
                .map_err(|e| RunError {
                    message: format!("{e}"),
                })?;
            (out, 0.0)
        };

        self.transport.commit_accepted_magnetization(mag_layers);
        let oersted_fields =
            self.compute_oersted_fields(&out.j_c_a_per_m2, i_fl_resolved, "initialization")?;
        self.last_transport_output = Some(out);
        self.last_oersted_fields = oersted_fields;
        self.last_i_field_line_a = i_fl_resolved;
        Ok(())
    }

    /// Capture an atomic pre-step snapshot before a trial RK step.
    pub(crate) fn begin_step_snapshot(&self) -> MultilayerMtjDriverRollback {
        MultilayerMtjDriverRollback {
            transport: self.transport.capture_snapshot(),
            circuit: self.circuit.as_ref().map(ExternalCircuitDae::capture_snapshot),
            last_transport_output: self.last_transport_output.clone(),
            last_oersted_fields: self.last_oersted_fields.clone(),
            last_i_field_line_a: self.last_i_field_line_a,
        }
    }

    /// Restore an atomic pre-step snapshot after breakdown abort or step failure.
    pub(crate) fn rollback_step(&mut self, snap: MultilayerMtjDriverRollback) {
        self.transport.restore_snapshot(snap.transport);
        if let (Some(circuit), Some(c_snap)) = (self.circuit.as_mut(), snap.circuit) {
            circuit.restore_snapshot(c_snap);
        }
        self.last_transport_output = snap.last_transport_output;
        self.last_oersted_fields = snap.last_oersted_fields;
        self.last_i_field_line_a = snap.last_i_field_line_a;
    }

    /// Evaluate one RK substage `(t_stage_s, dt_stage_s)` without mutating accepted circuit state.
    pub(crate) fn evaluate_stage(
        &mut self,
        mag_layers: &[MtjLayerView<'_>],
        t_stage_s: f64,
        dt_stage_s: f64,
    ) -> Result<MtjStageCoupling, RunError> {
        let (dc_mult, i_fl_ext) = self.eval_drives(t_stage_s)?;
        let (out, i_fl_resolved) = if let Some(ref circuit) = self.circuit {
            let (out, stage_res): (MtjTransportSolveOutput, CircuitDaeStageResult) = self
                .transport
                .solve_coupled_with_circuit(
                    mag_layers,
                    circuit,
                    t_stage_s,
                    dt_stage_s,
                    dc_mult,
                    i_fl_ext,
                )
                .map_err(|e| RunError {
                    message: format!("{e}"),
                })?;
            (out, stage_res.i_field_line_a)
        } else {
            let out = self
                .transport
                .solve_at_voltage(mag_layers, 0.0, t_stage_s)
                .map_err(|e| RunError {
                    message: format!("{e}"),
                })?;
            (out, 0.0)
        };

        let vcma_modulations = self.map_vcma_modulations(&out);
        let stt_gilbert_sources = evaluate_interface_cpp_stt_gilbert_sources(
            &self.transport.config().barriers,
            mag_layers,
            &out.barrier_delta_phi_v,
            self.gyromagnetic_ratio,
        );
        let oersted_fields =
            self.compute_oersted_fields(&out.j_c_a_per_m2, i_fl_resolved, "stage")?;

        Ok(MtjStageCoupling {
            vcma_modulations,
            stt_gilbert_sources,
            oersted_fields,
        })
    }

    /// Commit an accepted outer magnetic step `t_n -> t_next_s = t_n + dt_step_s`.
    pub(crate) fn commit_accepted_step(
        &mut self,
        mag_layers: &[MtjLayerView<'_>],
        t_next_s: f64,
        dt_step_s: f64,
    ) -> Result<(), RunError> {
        let (dc_mult, i_fl_ext) = self.eval_drives(t_next_s)?;
        let (out, i_fl_resolved) = if let Some(ref mut circuit) = self.circuit {
            let (out, stage_res) = self
                .transport
                .commit_coupled_step(
                    mag_layers,
                    circuit,
                    t_next_s,
                    dt_step_s,
                    dc_mult,
                    i_fl_ext,
                )
                .map_err(|e| RunError {
                    message: format!("{e}"),
                })?;
            (out, stage_res.i_field_line_a)
        } else {
            let out = self
                .transport
                .solve_at_voltage(mag_layers, 0.0, t_next_s)
                .map_err(|e| RunError {
                    message: format!("{e}"),
                })?;
            self.transport.commit_accepted_magnetization(mag_layers);
            (out, 0.0)
        };

        let oersted_fields =
            self.compute_oersted_fields(&out.j_c_a_per_m2, i_fl_resolved, "accepted")?;

        self.last_transport_output = Some(out);
        self.last_oersted_fields = oersted_fields;
        self.last_i_field_line_a = i_fl_resolved;
        Ok(())
    }

    /// Build cached stage coupling (VCMA, STT, Oersted) from the latest committed transport solve
    /// for `observe_multilayer` without re-solving the FVM system.
    pub(crate) fn latest_observation_coupling(
        &self,
        mag_layers: &[MtjLayerView<'_>],
    ) -> Option<MtjStageCoupling> {
        let out = self.last_transport_output.as_ref()?;
        let vcma_modulations = self.map_vcma_modulations(out);
        let stt_gilbert_sources = evaluate_interface_cpp_stt_gilbert_sources(
            &self.transport.config().barriers,
            mag_layers,
            &out.barrier_delta_phi_v,
            self.gyromagnetic_ratio,
        );
        Some(MtjStageCoupling {
            vcma_modulations,
            stt_gilbert_sources,
            oersted_fields: self.last_oersted_fields.clone(),
        })
    }

    /// Read-only M1.2C snapshot seam consumed by `mtj_observables.rs`.
    #[allow(dead_code)]
    pub(crate) fn electrical_snapshot(&self) -> Option<MtjCircuitStageSnapshot> {
        let out = self.last_transport_output.as_ref()?;
        let r_p_ref = self.r_p_ref_ohm();
        let v_bd = self.transport.config().barriers[0].v_breakdown_v;
        if let Some(ref circuit) = self.circuit {
            Some(circuit.stage_snapshot(r_p_ref, out.joule_power_stack_w, v_bd))
        } else {
            let r_mtj = if out.g_mtj_s > 0.0 && out.g_mtj_s.is_finite() {
                1.0 / out.g_mtj_s
            } else {
                f64::INFINITY
            };
            Some(MtjCircuitStageSnapshot {
                time_s: out.breakdown.time_s,
                v_mtj_v: out.v_junc_v,
                i_mtj_a: out.i_mtj_a,
                r_mtj_ohm: r_mtj,
                g_mtj_s: out.g_mtj_s,
                r_p_ref_ohm: r_p_ref,
                r_series_ohm: 0.0,
                joule_power_w: out.joule_power_stack_w,
                max_barrier_voltage_v: out.breakdown.peak_voltage_v,
                v_breakdown_v: v_bd,
                lockin_v_dc_acc: 0.0,
                lockin_in_phase_acc: 0.0,
                lockin_quad_acc: 0.0,
                lockin_weight_s: 0.0,
                rf_power_w: 0.0,
                v_dc_baseline_v: 0.0,
            })
        }
    }

    /// Build the serializable final electrical artifact for cross-backend parity verification.
    pub(crate) fn final_electrical_artifact(&self) -> Option<MtjElectricalFinalArtifactV1> {
        let snap = self.electrical_snapshot()?;
        let bd: MtjBreakdownInfo = self.transport.last_breakdown();
        let state: MtjCircuitStageState = self
            .circuit
            .as_ref()
            .map(|c| *c.accepted_state())
            .unwrap_or_default();
        Some(MtjElectricalFinalArtifactV1 {
            schema_version: "mtj_electrical_final.v1".to_string(),
            time_s: snap.time_s,
            v_mtj_v: snap.v_mtj_v,
            i_mtj_a: snap.i_mtj_a,
            i_field_line_a: self.last_i_field_line_a,
            r_mtj_ohm: snap.r_mtj_ohm,
            g_mtj_s: snap.g_mtj_s,
            r_p_ref_ohm: snap.r_p_ref_ohm,
            joule_power_w: snap.joule_power_w,
            max_barrier_voltage_v: snap.max_barrier_voltage_v,
            v_breakdown_v: snap.v_breakdown_v,
            breakdown_ratio: if snap.v_breakdown_v > 0.0 {
                snap.max_barrier_voltage_v / snap.v_breakdown_v
            } else {
                0.0
            },
            breakdown_triggered: bd.triggered,
            v_c_pad_v: state.v_c_pad_v,
            v_c_bias_tee_v: state.v_c_bias_tee_v,
            i_l_bias_tee_a: state.i_l_bias_tee_a,
            i_l_field_line_a: state.i_l_field_line_a,
            lockin_v_dc_acc: snap.lockin_v_dc_acc,
            lockin_in_phase_acc: snap.lockin_in_phase_acc,
            lockin_quad_acc: snap.lockin_quad_acc,
            lockin_weight_s: snap.lockin_weight_s,
        })
    }

    /// Evaluate canonical M1.2C electrical & spin-diode observables from the latest accepted state.
    pub(crate) fn evaluate_electrical_observables(
        &self,
    ) -> Option<fullmag_quantities::step_data::MtjElectricalObservablesRow> {
        let snap = self.electrical_snapshot()?;
        let obs = fullmag_engine::mtj_observables::evaluate_mtj_electrical_observables(&snap);
        Some(crate::fdm::multilayer::mtj_electrical_row_from_engine(&obs))
    }

    /// Evaluate a zero-bias linear-conductance probe at the current magnetization (used by
    /// `Hysteresis(record_electrical=true, dc_bias_current=0.0)` so `R(H)` / `G(H)` / `TMR(H)`
    /// are exact without injecting nonzero current or modifying magnetization).
    pub(crate) fn evaluate_zero_bias_probe(
        &mut self,
        mag_layers: &[MtjLayerView<'_>],
        time_s: f64,
    ) -> Result<fullmag_quantities::step_data::MtjElectricalObservablesRow, RunError> {
        let out = self
            .transport
            .solve_at_voltage(mag_layers, 0.0, time_s)
            .map_err(|e| RunError {
                message: format!("MTJ zero-bias probe failed: {e}"),
            })?;
        let r_p_ref = self.r_p_ref_ohm();
        let v_bd = self.transport.config().barriers[0].v_breakdown_v;
        let r_series_ohm = self
            .circuit
            .as_ref()
            .map_or(0.0, |c| match c.config().topology {
                MtjCircuitTopology::FourTerminal => 0.0,
                MtjCircuitTopology::TwoTerminalWithFieldLine
                | MtjCircuitTopology::SeriesRectenna => c.config().r_series_ohm,
            });
        let r_intr = if out.g_mtj_s > 0.0 && out.g_mtj_s.is_finite() {
            1.0 / out.g_mtj_s
        } else {
            f64::INFINITY
        };
        let r_mtj = r_intr + r_series_ohm;
        let g_mtj = if r_mtj > 0.0 && r_mtj.is_finite() {
            1.0 / r_mtj
        } else {
            0.0
        };
        let snap = MtjCircuitStageSnapshot {
            time_s,
            v_mtj_v: 0.0,
            i_mtj_a: 0.0,
            r_mtj_ohm: r_mtj,
            g_mtj_s: g_mtj,
            r_p_ref_ohm: r_p_ref,
            r_series_ohm,
            joule_power_w: 0.0,
            max_barrier_voltage_v: 0.0,
            v_breakdown_v: v_bd,
            lockin_v_dc_acc: 0.0,
            lockin_in_phase_acc: 0.0,
            lockin_quad_acc: 0.0,
            lockin_weight_s: 0.0,
            rf_power_w: 0.0,
            v_dc_baseline_v: 0.0,
        };
        let obs = fullmag_engine::mtj_observables::evaluate_mtj_electrical_observables(&snap);
        Ok(crate::fdm::multilayer::mtj_electrical_row_from_engine(&obs))
    }

    pub(crate) fn last_breakdown(&self) -> MtjBreakdownInfo {
        self.transport.last_breakdown()
    }

    pub(crate) fn r_p_ref_ohm(&self) -> f64 {
        let r_series_ohm = self
            .circuit
            .as_ref()
            .map_or(0.0, |c| match c.config().topology {
                MtjCircuitTopology::FourTerminal => 0.0,
                MtjCircuitTopology::TwoTerminalWithFieldLine
                | MtjCircuitTopology::SeriesRectenna => c.config().r_series_ohm,
            });
        self.transport.r_p_stack_ref_ohm() + r_series_ohm
    }

    pub(crate) fn circuit_stage_state(&self) -> Option<MtjCircuitStageState> {
        self.circuit.as_ref().map(|c| *c.accepted_state())
    }

    /// Reconfigure circuit parameters and lock-in window on a persistent session (M1.2C sweeps).
    #[allow(dead_code)]
    pub(crate) fn reconfigure_circuit(
        &mut self,
        circ_ir: &ResolvedFdmExternalCircuitIR,
        reset_lockin: bool,
        reset_reactive_state: bool,
    ) -> Result<(), RunError> {
        self.reconfigure_circuit_with_window(
            circ_ir,
            reset_lockin,
            reset_reactive_state,
            0.0,
            None,
            0.0,
        )
    }

    /// Reconfigure circuit parameters and explicit event-clipped lock-in window on a persistent
    /// CPU session.
    pub(crate) fn reconfigure_circuit_with_window(
        &mut self,
        circ_ir: &ResolvedFdmExternalCircuitIR,
        reset_lockin: bool,
        reset_reactive_state: bool,
        lockin_window_start_s: f64,
        lockin_window_end_s: Option<f64>,
        v_dc_baseline_v: f64,
    ) -> Result<(), RunError> {
        let mut cfg = build_circuit_config(circ_ir);
        cfg.lockin_window_start_s = lockin_window_start_s;
        cfg.lockin_window_end_s = lockin_window_end_s;
        cfg.v_dc_baseline_v = v_dc_baseline_v;
        self.dc_envelope = circ_ir.dc_envelope.clone();
        self.field_line_ext_current_a = circ_ir.field_line_ext_current_a.unwrap_or(0.0);
        self.field_line_ext_envelope = circ_ir.field_line_ext_envelope.clone();
        if let Some(ref mut circuit) = self.circuit {
            circuit
                .reconfigure(cfg, reset_lockin, reset_reactive_state)
                .map_err(|e| RunError {
                    message: format!("MTJ circuit reconfigure failed: {e}"),
                })?;
        } else {
            self.circuit = Some(ExternalCircuitDae::new(cfg).map_err(|e| RunError {
                message: format!("MTJ circuit reconfigure failed: {e}"),
            })?);
        }
        Ok(())
    }
}
