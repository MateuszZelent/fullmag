//! Variable-`dz` multilayer FDM finite-volume charge transport with MgO Robin tunnel barriers
//! (BDR chord conductance + `v_half` roll-off), dielectric breakdown monitoring, refresh policies,
//! and interfacial `InterfaceCppSTT` with single Gilbert conversion (`docs/physics/1020`, `0960`).

use crate::circuit::{CircuitDaeStageResult, ExternalCircuitDae};
use crate::multilayer_mtj::MtjLayerView;
use crate::{EngineError, EngineErrorCode, Result, MU0};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Tunnel-barrier refresh policy across magnetic RK substages (`1020` §5.1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MtjTunnelRefreshMode {
    /// Re-evaluate charge transport on every RK substage.
    PerRkStage,
    /// Linear barrier only: solve unit bias `V = 1 V` and linearly scale `(Phi, J_c, DeltaPhi)`
    /// by stage `V_junc`.
    UnitBiasLinearScaling,
    /// Skip FVM re-assembly/solve while barrier magnetization drift stays below `epsilon_m`.
    MagnetizationThreshold { epsilon_m: f64 },
}

/// Dielectric breakdown policy when `max_f |DeltaPhi_f| >= v_breakdown_v`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MtjBreakdownPolicy {
    AbortStage,
    WarnAndRecord,
}

/// One conducting layer in the variable-`dz` multilayer charge-transport stack.
#[derive(Debug, Clone)]
pub struct MtjChargeLayerConfig {
    /// Index into the magnetic layer array, or `None` for non-magnetic metallic spacers/leads
    /// (e.g., `Ta`, `Ru`, `CuN`).
    pub magnetic_layer_index: Option<usize>,
    pub grid: [usize; 3],
    pub cell_size: [f64; 3],
    pub origin: [f64; 3],
    pub sigma_scalar_spm: f64,
    pub sigma_cell_spm: Option<Vec<f64>>,
    pub active_mask: Option<Vec<bool>>,
}

impl MtjChargeLayerConfig {
    #[inline]
    pub fn cell_count(&self) -> usize {
        self.grid[0] * self.grid[1] * self.grid[2]
    }

    #[inline]
    pub fn is_active(&self, cell: usize) -> bool {
        self.active_mask
            .as_deref()
            .is_none_or(|mask| mask.get(cell).copied().unwrap_or(false))
    }

    #[inline]
    pub fn sigma_at(&self, cell: usize) -> f64 {
        self.sigma_cell_spm
            .as_deref()
            .and_then(|field| field.get(cell).copied())
            .unwrap_or(self.sigma_scalar_spm)
    }
}

/// Resolved MgO tunnel-barrier interface configuration (`1020` §2.2-2.6).
#[derive(Debug, Clone)]
pub struct MtjTunnelBarrierConfig {
    pub id: String,
    pub lower_charge_layer_index: usize,
    pub upper_charge_layer_index: usize,
    pub lower_mag_layer_index: usize,
    pub upper_mag_layer_index: usize,
    pub lower_cell_ids: Vec<u32>,
    pub upper_cell_ids: Vec<u32>,
    pub face_areas_m2: Vec<f64>,
    /// Zero-bias parallel areal conductance `g_{P,0} = 1 / RA_P` [S/m^2].
    pub g_p_s_per_m2: f64,
    /// Zero-bias antiparallel areal conductance `g_{AP,0} = g_{P,0} / (1 + TMR_0)` [S/m^2].
    pub g_ap_s_per_m2: f64,
    /// Optional half-TMR roll-off voltage `V_{1/2}` [V].
    pub v_half_v: Option<f64>,
    /// Signed parallel BDR chord linear coefficient `c_{P,1}` [V^-1].
    pub bdr_c1_p_per_v: f64,
    /// Parallel BDR chord quadratic coefficient `c_{P,2}` [V^-2].
    pub bdr_c2_p_per_v2: f64,
    /// Signed antiparallel BDR chord linear coefficient `c_{AP,1}` [V^-1].
    pub bdr_c1_ap_per_v: f64,
    /// Antiparallel BDR chord quadratic coefficient `c_{AP,2}` [V^-2].
    pub bdr_c2_ap_per_v2: f64,
    /// Damping-like torkance linear coefficient `a_1` [J/(m^2 V)].
    pub torkance_dl_a1: f64,
    /// Damping-like torkance quadratic coefficient `a_2` [J/(m^2 V^2)].
    pub torkance_dl_a2: f64,
    /// Field-like equilibrium IEC offset `b_0 = -J_IEC^MgO` [J/m^2].
    pub torkance_fl_b0: f64,
    /// Field-like torkance linear coefficient `b_1` [J/(m^2 V)].
    pub torkance_fl_b1: f64,
    /// Field-like torkance quadratic coefficient `b_2` [J/(m^2 V^2)].
    pub torkance_fl_b2: f64,
    pub reaction_on_reference: bool,
    pub enable_stt: bool,
    pub v_breakdown_v: f64,
    pub breakdown_policy: MtjBreakdownPolicy,
    pub refresh_mode: MtjTunnelRefreshMode,
    pub stack_normal_unit: [f64; 3],
    pub barrier_thickness_m: Option<f64>,
}

impl MtjTunnelBarrierConfig {
    /// Returns whether conductance depends nonlinearly on local barrier drop `DeltaPhi_f`.
    #[inline]
    pub fn is_nonlinear(&self) -> bool {
        self.bdr_c1_p_per_v != 0.0
            || self.bdr_c2_p_per_v2 != 0.0
            || self.bdr_c1_ap_per_v != 0.0
            || self.bdr_c2_ap_per_v2 != 0.0
            || self.v_half_v.is_some()
    }

    /// Total active barrier face area [m^2].
    pub fn total_area_m2(&self) -> f64 {
        self.face_areas_m2.iter().copied().sum()
    }

    /// Zero-bias barrier-only parallel reference resistance `1 / (g_{P,0} * A_barrier)` [Ohm].
    pub fn r_p_barrier_ref_ohm(&self) -> f64 {
        let g_total = self.g_p_s_per_m2 * self.total_area_m2();
        if g_total > 0.0 {
            1.0 / g_total
        } else {
            f64::INFINITY
        }
    }

    /// Evaluate exact chord conductance `g(theta, V)` [S/m^2] and differential conductance
    /// `G_diff(theta, V) = g + V * dg/dV` [S/m^2] per `docs/physics/1020` Eq. (79)-(86).
    ///
    /// Fails closed if either `g <= 0` or `G_diff <= 0` (non-monotone breakdown region).
    pub fn conductance_and_diff(&self, cos_theta: f64, v: f64) -> Result<(f64, f64)> {
        if !cos_theta.is_finite() || !v.is_finite() {
            return Err(EngineError::with_code(
                EngineErrorCode::NaNValue,
                format!(
                    "mtj_barrier_nonfinite_input: barrier '{}' received non-finite cos_theta/V",
                    self.id
                ),
            ));
        }
        let c = cos_theta.clamp(-1.0, 1.0);
        let w_p = 0.5 * (1.0 + c);
        let w_ap = 0.5 * (1.0 - c);

        let gp = self.g_p_s_per_m2 * (1.0 + self.bdr_c1_p_per_v * v + self.bdr_c2_p_per_v2 * v * v);
        let dgp = self.g_p_s_per_m2 * (self.bdr_c1_p_per_v + 2.0 * self.bdr_c2_p_per_v2 * v);

        let gap =
            self.g_ap_s_per_m2 * (1.0 + self.bdr_c1_ap_per_v * v + self.bdr_c2_ap_per_v2 * v * v);
        let dgap = self.g_ap_s_per_m2 * (self.bdr_c1_ap_per_v + 2.0 * self.bdr_c2_ap_per_v2 * v);

        let (g, dg_dv) = if let Some(vh) = self.v_half_v {
            let inv_vh2 = 1.0 / (vh * vh);
            let denom = 1.0 + v * v * inv_vh2;
            let inv_d = 1.0 / denom;
            let diff = gp - gap;
            let ddiff = dgp - dgap;
            let g_val = gap + diff * inv_d * w_p;
            let dg_val = dgap + (ddiff * inv_d - diff * (2.0 * v * inv_vh2) * inv_d * inv_d) * w_p;
            (g_val, dg_val)
        } else {
            (gp * w_p + gap * w_ap, dgp * w_p + dgap * w_ap)
        };

        let g_diff = g + v * dg_dv;
        if !g.is_finite() || g <= 0.0 || !g_diff.is_finite() || g_diff <= 0.0 {
            return Err(EngineError::with_code(
                EngineErrorCode::SolverFailure,
                format!(
                    "mtj_barrier_nonmonotone_conductance: barrier '{}' produced g={g:.6e}, G_diff={g_diff:.6e} at V={v:.6e} V",
                    self.id
                ),
            ));
        }
        Ok((g, g_diff))
    }
}

/// Full conducting multilayer stack + tunnel barrier + solver configuration.
#[derive(Debug, Clone)]
pub struct MtjTransportStackConfig {
    pub charge_layers: Vec<MtjChargeLayerConfig>,
    /// Contact resistance [Ohm*m^2] between adjacent non-barrier layers `l` and `l + 1`.
    /// Empty defaults to zero contact resistance on all metallic interfaces.
    pub interlayer_contact_resistance_ohm_m2: Vec<f64>,
    pub barriers: Vec<MtjTunnelBarrierConfig>,
    pub bottom_terminal_layer_index: usize,
    pub bottom_terminal_cells: Vec<u32>,
    pub top_terminal_layer_index: usize,
    pub top_terminal_cells: Vec<u32>,
    pub cg_rel_tol: f64,
    pub flux_balance_tol: f64,
    pub cg_max_iters: usize,
    pub newton_max_iters: usize,
}

/// Dielectric breakdown telemetry matching `fullmag_fdm_mtj_breakdown_info_v1`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MtjBreakdownInfo {
    pub triggered: bool,
    pub barrier_index: usize,
    pub peak_face_index: usize,
    pub peak_lower_cell: u32,
    pub peak_upper_cell: u32,
    pub time_s: f64,
    pub peak_voltage_v: f64,
    pub v_breakdown_v: f64,
    pub breakdown_ratio: f64,
}

/// Complete output of one multilayer FVM tunnel-barrier charge solve.
#[derive(Debug, Clone)]
pub struct MtjTransportSolveOutput {
    pub phi_v: Vec<Vec<f64>>,
    pub j_c_a_per_m2: Vec<Vec<[f64; 3]>>,
    pub barrier_delta_phi_v: Vec<Vec<f64>>,
    pub barrier_g_local_s_per_m2: Vec<Vec<f64>>,
    pub barrier_j_n_a_per_m2: Vec<Vec<f64>>,
    pub v_junc_v: f64,
    pub i_mtj_a: f64,
    pub g_mtj_s: f64,
    pub g_tan_s: f64,
    pub joule_power_stack_w: f64,
    pub flux_balance_residual: f64,
    pub max_abs_div_j_a_per_m3: f64,
    pub breakdown: MtjBreakdownInfo,
    pub cg_iterations: usize,
    pub newton_iterations: usize,
    pub reused_cached_factor: bool,
}

/// Atomic pre-step rollback snapshot for `MultilayerMtjTransportSolver`.
#[derive(Debug, Clone)]
pub struct TransportRollbackSnapshot {
    last_phi_dof: Vec<f64>,
    last_psi_dof: Vec<f64>,
    last_barrier_delta_phi: Vec<Vec<f64>>,
    cached_unit_cos_thetas: Option<Vec<f64>>,
    cached_unit_phi_dof: Option<Vec<f64>>,
    cached_unit_g_mtj: Option<f64>,
    cached_unit_delta_phi: Option<Vec<Vec<f64>>>,
    cached_unit_g_local: Option<Vec<Vec<f64>>>,
    cached_v_ref: Option<f64>,
    refresh_ref_m_lower: Vec<Vec<[f64; 3]>>,
    refresh_ref_m_upper: Vec<Vec<[f64; 3]>>,
    has_refresh_ref: bool,
    last_breakdown: MtjBreakdownInfo,
}

#[derive(Debug, Clone, Copy)]
struct StaticEdge {
    u: usize,
    v: usize,
    axis: u8, // 0 = x, 1 = y, 2 = z
    t: f64,   // transmissibility [S]
}

#[derive(Debug, Clone, Copy)]
struct BarrierFaceBinding {
    barrier_index: usize,
    face_index: usize,
    dof_lower: usize,
    dof_upper: usize,
    lower_cell: u32,
    upper_cell: u32,
    area_m2: f64,
    r_metal_ohm_m2: f64,
}

#[derive(Debug, Clone, Copy)]
struct ColumnLink {
    static_t: f64,
    barrier_flat_index: Option<usize>,
}

#[derive(Debug, Clone)]
struct VerticalColumn {
    dofs: Vec<usize>,
    links: Vec<ColumnLink>, // len == dofs.len().saturating_sub(1)
    /// True when the column is vertically connected and touches at least one Dirichlet terminal,
    /// so its pure z-tridiagonal block (without lateral T_xy) is strictly SPD and exact on 1D stacks.
    anchored: bool,
}

#[derive(Debug, Clone, Copy)]
struct TerminalEntry {
    dof: usize,
    t_dir: f64,
}

/// CPU reference solver for variable-`dz` multilayer FVM charge transport with MgO Robin faces.
#[derive(Debug, Clone)]
pub struct MultilayerMtjTransportSolver {
    config: MtjTransportStackConfig,
    n_unknowns: usize,
    layer_cell_to_dof: Vec<Vec<Option<usize>>>,
    dof_layer: Vec<usize>,
    dof_cell: Vec<usize>,
    static_edges: Vec<StaticEdge>,
    /// Per-DOF static diagonal contribution (static internal edges + terminal Dirichlets).
    static_diag: Vec<f64>,
    /// Per-DOF terminal-only Dirichlet transmissibility `t_bot_dir + t_top_dir` (zero on interior cells).
    terminal_diag: Vec<f64>,
    /// Maximum terminal Dirichlet transmissibility [S] (used to scale PCG tolerance for barrier stiffness).
    max_terminal_t: f64,
    bottom_terminals: Vec<TerminalEntry>,
    top_terminals: Vec<TerminalEntry>,
    barrier_faces: Vec<BarrierFaceBinding>,
    barrier_face_offsets: Vec<usize>,
    columns: Vec<VerticalColumn>,
    r_p_stack_ref_ohm: f64,
    // Mutable warm-start & refresh-policy state (rolled back atomically on step rejection).
    last_phi_dof: Vec<f64>,
    last_psi_dof: Vec<f64>,
    last_barrier_delta_phi: Vec<Vec<f64>>,
    cached_unit_cos_thetas: Option<Vec<f64>>,
    cached_unit_phi_dof: Option<Vec<f64>>,
    cached_unit_g_mtj: Option<f64>,
    cached_unit_delta_phi: Option<Vec<Vec<f64>>>,
    cached_unit_g_local: Option<Vec<Vec<f64>>>,
    cached_v_ref: Option<f64>,
    refresh_ref_m_lower: Vec<Vec<[f64; 3]>>,
    refresh_ref_m_upper: Vec<Vec<[f64; 3]>>,
    has_refresh_ref: bool,
    last_breakdown: MtjBreakdownInfo,
}

impl MultilayerMtjTransportSolver {
    /// Construct and validate the variable-`dz` multilayer FVM transport solver.
    pub fn new(config: MtjTransportStackConfig) -> Result<Self> {
        if config.charge_layers.is_empty() {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "MTJ transport stack requires at least one conducting layer",
            ));
        }
        if config.barriers.is_empty() {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "MTJ transport stack requires at least one tunnel barrier",
            ));
        }
        if config.bottom_terminal_layer_index >= config.charge_layers.len()
            || config.top_terminal_layer_index >= config.charge_layers.len()
        {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "MTJ transport terminal layer index out of bounds",
            ));
        }
        if config.bottom_terminal_cells.is_empty() || config.top_terminal_cells.is_empty() {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "MTJ transport requires non-empty bottom and top terminal cell sets",
            ));
        }
        if !config.cg_rel_tol.is_finite()
            || config.cg_rel_tol <= 0.0
            || !config.flux_balance_tol.is_finite()
            || config.flux_balance_tol <= 0.0
            || config.cg_max_iters == 0
            || config.newton_max_iters == 0
        {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "MTJ transport solver tolerances and iteration limits must be finite and positive",
            ));
        }

        let base_dx = config.charge_layers[0].cell_size[0];
        let base_dy = config.charge_layers[0].cell_size[1];
        if !base_dx.is_finite() || base_dx <= 0.0 || !base_dy.is_finite() || base_dy <= 0.0 {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "MTJ transport layer cell sizes must be finite and positive",
            ));
        }
        let x_ref = config.charge_layers[0].origin[0];
        let y_ref = config.charge_layers[0].origin[1];

        for (li, layer) in config.charge_layers.iter().enumerate() {
            if layer.grid.contains(&0) {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    format!("MTJ charge layer {li} has zero grid dimension"),
                ));
            }
            if layer.cell_size.iter().any(|&v| !v.is_finite() || v <= 0.0)
                || layer.origin.iter().any(|&v| !v.is_finite())
            {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    format!("MTJ charge layer {li} has invalid cell size or origin"),
                ));
            }
            if (layer.cell_size[0] - base_dx).abs() > 1.0e-12 * base_dx
                || (layer.cell_size[1] - base_dy).abs() > 1.0e-12 * base_dy
            {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    format!(
                        "MTJ charge layer {li} in-plane spacing ({:.3e}, {:.3e}) must match base ({:.3e}, {:.3e})",
                        layer.cell_size[0], layer.cell_size[1], base_dx, base_dy
                    ),
                ));
            }
            let n_cells = layer.cell_count();
            if let Some(ref mask) = layer.active_mask {
                if mask.len() != n_cells {
                    return Err(EngineError::with_code(
                        EngineErrorCode::InvalidInput,
                        format!("MTJ charge layer {li} active_mask length mismatch"),
                    ));
                }
            }
            if let Some(ref sigma_field) = layer.sigma_cell_spm {
                if sigma_field.len() != n_cells {
                    return Err(EngineError::with_code(
                        EngineErrorCode::InvalidInput,
                        format!("MTJ charge layer {li} sigma_cell_spm length mismatch"),
                    ));
                }
            }
            for c in 0..n_cells {
                if layer.is_active(c) {
                    let s = layer.sigma_at(c);
                    if !s.is_finite() || s <= 0.0 {
                        return Err(EngineError::with_code(
                            EngineErrorCode::InvalidInput,
                            format!(
                                "MTJ charge layer {li} active cell {c} has non-positive conductivity {s}"
                            ),
                        ));
                    }
                }
            }
        }

        // Validate tunnel barriers.
        for (bi, b) in config.barriers.iter().enumerate() {
            if b.lower_charge_layer_index >= config.charge_layers.len()
                || b.upper_charge_layer_index >= config.charge_layers.len()
                || b.lower_charge_layer_index == b.upper_charge_layer_index
            {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    format!("MTJ tunnel barrier {bi} ('{}') has invalid layer indices", b.id),
                ));
            }
            if b.lower_cell_ids.is_empty()
                || b.lower_cell_ids.len() != b.upper_cell_ids.len()
                || b.lower_cell_ids.len() != b.face_areas_m2.len()
            {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    format!(
                        "MTJ tunnel barrier {bi} ('{}') has empty or mismatched face-pair arrays",
                        b.id
                    ),
                ));
            }
            if !b.g_p_s_per_m2.is_finite()
                || b.g_p_s_per_m2 <= 0.0
                || !b.g_ap_s_per_m2.is_finite()
                || b.g_ap_s_per_m2 <= 0.0
                || b.g_ap_s_per_m2 > b.g_p_s_per_m2 * (1.0 + 1.0e-12)
                || !b.v_breakdown_v.is_finite()
                || b.v_breakdown_v <= 0.0
            {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    format!("MTJ tunnel barrier {bi} ('{}') has invalid conductance or V_bd", b.id),
                ));
            }
            if let Some(vh) = b.v_half_v {
                if !vh.is_finite() || vh <= 0.0 {
                    return Err(EngineError::with_code(
                        EngineErrorCode::InvalidInput,
                        format!("MTJ tunnel barrier {bi} ('{}') v_half must be > 0", b.id),
                    ));
                }
            }
            if matches!(b.refresh_mode, MtjTunnelRefreshMode::UnitBiasLinearScaling)
                && b.is_nonlinear()
            {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    format!(
                        "mtj_unit_bias_scaling_nonlinear_forbidden: barrier '{}' cannot use unit_bias_linear_scaling with nonlinear BDR/v_half",
                        b.id
                    ),
                ));
            }
            if let MtjTunnelRefreshMode::MagnetizationThreshold { epsilon_m } = b.refresh_mode {
                if !epsilon_m.is_finite() || epsilon_m <= 0.0 {
                    return Err(EngineError::with_code(
                        EngineErrorCode::InvalidInput,
                        format!(
                            "mtj_refresh_epsilon_missing: barrier '{}' requires epsilon_m > 0",
                            b.id
                        ),
                    ));
                }
            }
        }

        // Assign compact active-cell DOF indices.
        let mut layer_cell_to_dof = Vec::with_capacity(config.charge_layers.len());
        let mut dof_layer = Vec::new();
        let mut dof_cell = Vec::new();
        let mut dof_z_center = Vec::new();
        let mut column_buckets: BTreeMap<(i64, i64), Vec<usize>> = BTreeMap::new();

        for (li, layer) in config.charge_layers.iter().enumerate() {
            let [nx, ny, nz] = layer.grid;
            let [dx, dy, dz] = layer.cell_size;
            let mut map = vec![None; layer.cell_count()];
            for iz in 0..nz {
                let zc = layer.origin[2] + (iz as f64 + 0.5) * dz;
                for iy in 0..ny {
                    let yc = layer.origin[1] + (iy as f64 + 0.5) * dy;
                    let ky = ((yc - y_ref) / base_dy - 0.5).round() as i64;
                    for ix in 0..nx {
                        let cell = ix + nx * (iy + ny * iz);
                        if !layer.is_active(cell) {
                            continue;
                        }
                        let xc = layer.origin[0] + (ix as f64 + 0.5) * dx;
                        let kx = ((xc - x_ref) / base_dx - 0.5).round() as i64;
                        let dof = dof_layer.len();
                        map[cell] = Some(dof);
                        dof_layer.push(li);
                        dof_cell.push(cell);
                        dof_z_center.push(zc);
                        column_buckets.entry((kx, ky)).or_default().push(dof);
                    }
                }
            }
            layer_cell_to_dof.push(map);
        }
        let n_unknowns = dof_layer.len();
        if n_unknowns == 0 {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "MTJ transport stack contains zero active conducting cells",
            ));
        }

        // Build barrier face bindings & lookup set.
        let mut barrier_pair_set: HashSet<(usize, usize)> = HashSet::new();
        let mut barrier_faces = Vec::new();
        let mut barrier_face_offsets = Vec::with_capacity(config.barriers.len() + 1);
        barrier_face_offsets.push(0);

        for (bi, b) in config.barriers.iter().enumerate() {
            let lower_layer = &config.charge_layers[b.lower_charge_layer_index];
            let upper_layer = &config.charge_layers[b.upper_charge_layer_index];
            let dz_l = lower_layer.cell_size[2];
            let dz_u = upper_layer.cell_size[2];
            for (fi, ((&cl_u32, &cu_u32), &area)) in b
                .lower_cell_ids
                .iter()
                .zip(b.upper_cell_ids.iter())
                .zip(b.face_areas_m2.iter())
                .enumerate()
            {
                let cl = cl_u32 as usize;
                let cu = cu_u32 as usize;
                if cl >= lower_layer.cell_count() || cu >= upper_layer.cell_count() {
                    return Err(EngineError::with_code(
                        EngineErrorCode::InvalidInput,
                        format!(
                            "MTJ tunnel barrier '{}' face {fi} cell index out of range",
                            b.id
                        ),
                    ));
                }
                if !area.is_finite() || area <= 0.0 {
                    return Err(EngineError::with_code(
                        EngineErrorCode::InvalidInput,
                        format!(
                            "MTJ tunnel barrier '{}' face {fi} area must be finite and > 0",
                            b.id
                        ),
                    ));
                }
                let Some(dof_l) = layer_cell_to_dof[b.lower_charge_layer_index][cl] else {
                    continue;
                };
                let Some(dof_u) = layer_cell_to_dof[b.upper_charge_layer_index][cu] else {
                    continue;
                };
                let sigma_l = lower_layer.sigma_at(cl);
                let sigma_u = upper_layer.sigma_at(cu);
                let r_metal = 0.5 * dz_l / sigma_l + 0.5 * dz_u / sigma_u;
                barrier_pair_set.insert((dof_l, dof_u));
                barrier_pair_set.insert((dof_u, dof_l));
                barrier_faces.push(BarrierFaceBinding {
                    barrier_index: bi,
                    face_index: fi,
                    dof_lower: dof_l,
                    dof_upper: dof_u,
                    lower_cell: cl_u32,
                    upper_cell: cu_u32,
                    area_m2: area,
                    r_metal_ohm_m2: r_metal,
                });
            }
            if barrier_faces.len() == *barrier_face_offsets.last().unwrap_or(&0) {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    format!(
                        "MTJ tunnel barrier '{}' resolved zero active face pairs",
                        b.id
                    ),
                ));
            }
            barrier_face_offsets.push(barrier_faces.len());
        }

        // Build static internal FVM edges (intra-layer x/y/z + inter-layer metallic contacts).
        let mut static_edges = Vec::new();
        for (li, layer) in config.charge_layers.iter().enumerate() {
            let [nx, ny, nz] = layer.grid;
            let [dx, dy, dz] = layer.cell_size;
            let area_x = dy * dz;
            let area_y = dx * dz;
            let area_z = dx * dy;
            for iz in 0..nz {
                for iy in 0..ny {
                    for ix in 0..nx {
                        let c = ix + nx * (iy + ny * iz);
                        let Some(u) = layer_cell_to_dof[li][c] else {
                            continue;
                        };
                        let sa = layer.sigma_at(c);
                        if ix + 1 < nx {
                            let cn = (ix + 1) + nx * (iy + ny * iz);
                            if let Some(v) = layer_cell_to_dof[li][cn] {
                                let sb = layer.sigma_at(cn);
                                let t = area_x / (0.5 * dx / sa + 0.5 * dx / sb);
                                static_edges.push(StaticEdge { u, v, axis: 0, t });
                            }
                        }
                        if iy + 1 < ny {
                            let cn = ix + nx * ((iy + 1) + ny * iz);
                            if let Some(v) = layer_cell_to_dof[li][cn] {
                                let sb = layer.sigma_at(cn);
                                let t = area_y / (0.5 * dy / sa + 0.5 * dy / sb);
                                static_edges.push(StaticEdge { u, v, axis: 1, t });
                            }
                        }
                        if iz + 1 < nz {
                            let cn = ix + nx * (iy + ny * (iz + 1));
                            if let Some(v) = layer_cell_to_dof[li][cn] {
                                let sb = layer.sigma_at(cn);
                                let t = area_z / (0.5 * dz / sa + 0.5 * dz / sb);
                                static_edges.push(StaticEdge { u, v, axis: 2, t });
                            }
                        }
                    }
                }
            }
        }

        // Inter-layer metallic contact faces between adjacent conducting layers (skipping barrier pairs).
        for li in 0..config.charge_layers.len().saturating_sub(1) {
            let lower = &config.charge_layers[li];
            let upper = &config.charge_layers[li + 1];
            let r_contact = config
                .interlayer_contact_resistance_ohm_m2
                .get(li)
                .copied()
                .unwrap_or(0.0);
            if !r_contact.is_finite() || r_contact < 0.0 {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    format!("MTJ interlayer contact resistance at {li} must be finite and >= 0"),
                ));
            }
            let iz_l = lower.grid[2] - 1;
            let mut lower_top_by_key: HashMap<(i64, i64), (usize, usize)> = HashMap::new();
            for iy in 0..lower.grid[1] {
                let yc = lower.origin[1] + (iy as f64 + 0.5) * lower.cell_size[1];
                let ky = ((yc - y_ref) / base_dy - 0.5).round() as i64;
                for ix in 0..lower.grid[0] {
                    let cell = ix + lower.grid[0] * (iy + lower.grid[1] * iz_l);
                    if let Some(dof) = layer_cell_to_dof[li][cell] {
                        let xc = lower.origin[0] + (ix as f64 + 0.5) * lower.cell_size[0];
                        let kx = ((xc - x_ref) / base_dx - 0.5).round() as i64;
                        lower_top_by_key.insert((kx, ky), (cell, dof));
                    }
                }
            }
            let area_z = base_dx * base_dy;
            for iy in 0..upper.grid[1] {
                let yc = upper.origin[1] + (iy as f64 + 0.5) * upper.cell_size[1];
                let ky = ((yc - y_ref) / base_dy - 0.5).round() as i64;
                for ix in 0..upper.grid[0] {
                    let cell_u = ix + upper.grid[0] * iy; // iz == 0
                    let Some(dof_u) = layer_cell_to_dof[li + 1][cell_u] else {
                        continue;
                    };
                    let xc = upper.origin[0] + (ix as f64 + 0.5) * upper.cell_size[0];
                    let kx = ((xc - x_ref) / base_dx - 0.5).round() as i64;
                    if let Some(&(cell_l, dof_l)) = lower_top_by_key.get(&(kx, ky)) {
                        if barrier_pair_set.contains(&(dof_l, dof_u)) {
                            continue;
                        }
                        let sa = lower.sigma_at(cell_l);
                        let sb = upper.sigma_at(cell_u);
                        let t = area_z
                            / (0.5 * lower.cell_size[2] / sa
                                + 0.5 * upper.cell_size[2] / sb
                                + r_contact);
                        static_edges.push(StaticEdge {
                            u: dof_l,
                            v: dof_u,
                            axis: 2,
                            t,
                        });
                    }
                }
            }
        }

        // Terminal Dirichlet entries (half-cell transmissibility to contact plane).
        let build_terminals = |layer_idx: usize, cells: &[u32]| -> Result<Vec<TerminalEntry>> {
            let layer = &config.charge_layers[layer_idx];
            let area = layer.cell_size[0] * layer.cell_size[1];
            let dz = layer.cell_size[2];
            let mut entries = Vec::with_capacity(cells.len());
            for &cell_u32 in cells {
                let cell = cell_u32 as usize;
                if cell >= layer.cell_count() {
                    return Err(EngineError::with_code(
                        EngineErrorCode::InvalidInput,
                        format!("MTJ terminal cell {cell} out of bounds for layer {layer_idx}"),
                    ));
                }
                if let Some(dof) = layer_cell_to_dof[layer_idx][cell] {
                    let sigma = layer.sigma_at(cell);
                    let t_dir = 2.0 * sigma * area / dz;
                    entries.push(TerminalEntry { dof, t_dir });
                }
            }
            if entries.is_empty() {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    format!("MTJ terminal on layer {layer_idx} resolved zero active cells"),
                ));
            }
            Ok(entries)
        };
        let bottom_terminals = build_terminals(
            config.bottom_terminal_layer_index,
            &config.bottom_terminal_cells,
        )?;
        let top_terminals =
            build_terminals(config.top_terminal_layer_index, &config.top_terminal_cells)?;

        // Assemble static diagonal and vertical-column lookup.
        let mut static_diag = vec![0.0; n_unknowns];
        let mut terminal_diag = vec![0.0; n_unknowns];
        let mut max_terminal_t = 0.0_f64;
        let mut static_z_lookup: HashMap<(usize, usize), f64> = HashMap::new();
        for edge in &static_edges {
            static_diag[edge.u] += edge.t;
            static_diag[edge.v] += edge.t;
            if edge.axis == 2 {
                static_z_lookup.insert((edge.u, edge.v), edge.t);
                static_z_lookup.insert((edge.v, edge.u), edge.t);
            }
        }
        for term in &bottom_terminals {
            static_diag[term.dof] += term.t_dir;
            terminal_diag[term.dof] += term.t_dir;
            max_terminal_t = max_terminal_t.max(term.t_dir);
        }
        for term in &top_terminals {
            static_diag[term.dof] += term.t_dir;
            terminal_diag[term.dof] += term.t_dir;
            max_terminal_t = max_terminal_t.max(term.t_dir);
        }

        let mut barrier_flat_lookup: HashMap<(usize, usize), usize> = HashMap::new();
        for (flat_idx, bf) in barrier_faces.iter().enumerate() {
            barrier_flat_lookup.insert((bf.dof_lower, bf.dof_upper), flat_idx);
            barrier_flat_lookup.insert((bf.dof_upper, bf.dof_lower), flat_idx);
        }

        // Build vertical z-columns for the exact SPD z-line Thomas preconditioner.
        let mut columns = Vec::with_capacity(column_buckets.len());
        for (_, mut dofs) in column_buckets {
            dofs.sort_by(|&a, &b| {
                dof_z_center[a]
                    .partial_cmp(&dof_z_center[b])
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            let mut links = Vec::with_capacity(dofs.len().saturating_sub(1));
            let mut all_linked = true;
            for w in dofs.windows(2) {
                let u = w[0];
                let v = w[1];
                let static_t = static_z_lookup.get(&(u, v)).copied().unwrap_or(0.0);
                let barrier_flat_index = barrier_flat_lookup.get(&(u, v)).copied();
                if static_t <= 0.0 && barrier_flat_index.is_none() {
                    all_linked = false;
                }
                links.push(ColumnLink {
                    static_t,
                    barrier_flat_index,
                });
            }
            let anchored = all_linked && dofs.iter().any(|&u| terminal_diag[u] > 0.0);
            columns.push(VerticalColumn {
                dofs,
                links,
                anchored,
            });
        }

        let last_barrier_delta_phi = config
            .barriers
            .iter()
            .map(|b| vec![0.0; b.lower_cell_ids.len()])
            .collect::<Vec<_>>();
        let refresh_ref_m_lower = config
            .barriers
            .iter()
            .map(|b| vec![[0.0; 3]; b.lower_cell_ids.len()])
            .collect::<Vec<_>>();
        let refresh_ref_m_upper = refresh_ref_m_lower.clone();

        let mut solver = Self {
            config,
            n_unknowns,
            layer_cell_to_dof,
            dof_layer,
            dof_cell,
            static_edges,
            static_diag,
            terminal_diag,
            max_terminal_t,
            bottom_terminals,
            top_terminals,
            barrier_faces,
            barrier_face_offsets,
            columns,
            r_p_stack_ref_ohm: f64::INFINITY,
            last_phi_dof: vec![0.0; n_unknowns],
            last_psi_dof: vec![0.0; n_unknowns],
            last_barrier_delta_phi,
            cached_unit_cos_thetas: None,
            cached_unit_phi_dof: None,
            cached_unit_g_mtj: None,
            cached_unit_delta_phi: None,
            cached_unit_g_local: None,
            cached_v_ref: None,
            refresh_ref_m_lower,
            refresh_ref_m_upper,
            has_refresh_ref: false,
            last_breakdown: MtjBreakdownInfo::default(),
        };

        // Precompute exact zero-bias full-stack parallel reference resistance R_{P,ref}.
        let barrier_g_p = solver
            .barrier_faces
            .iter()
            .map(|bf| solver.config.barriers[bf.barrier_index].g_p_s_per_m2)
            .collect::<Vec<_>>();
        let barrier_t_p = solver.barrier_transmissibilities(&barrier_g_p);
        let rhs_unit = solver.build_dirichlet_rhs(1.0);
        let mut phi_p = vec![0.0; solver.n_unknowns];
        let _iters = solver.solve_linear_pcg(&barrier_t_p, &rhs_unit, &mut phi_p)?;
        let i_p = solver.bottom_terminal_current(&phi_p, 1.0);
        if i_p > 0.0 && i_p.is_finite() {
            solver.r_p_stack_ref_ohm = 1.0 / i_p;
        }
        Ok(solver)
    }

    pub fn config(&self) -> &MtjTransportStackConfig {
        &self.config
    }

    /// Map `(charge_layer_index, cell_index)` to the compact FVM unknown index, if active.
    pub fn dof_for_cell(&self, charge_layer_index: usize, cell: usize) -> Option<usize> {
        self.layer_cell_to_dof
            .get(charge_layer_index)
            .and_then(|layer| layer.get(cell).copied().flatten())
    }

    /// Zero-bias full-stack parallel resistance `R_{P,ref}` [Ohm] including metallic layers.
    pub fn r_p_stack_ref_ohm(&self) -> f64 {
        self.r_p_stack_ref_ohm
    }

    /// Peak breakdown record from the latest converged evaluation.
    pub fn last_breakdown(&self) -> MtjBreakdownInfo {
        self.last_breakdown
    }

    /// Per-barrier, per-authored-face local barrier voltage drops `DeltaPhi_f` [V]
    /// from the latest converged evaluation (aligned 1-to-1 with `MtjVcmaModulation.delta_phi_v`).
    pub fn last_barrier_delta_phi_v(&self) -> &[Vec<f64>] {
        &self.last_barrier_delta_phi
    }

    /// Capture an atomic rollback snapshot prior to a trial integrator step.
    pub fn capture_snapshot(&self) -> TransportRollbackSnapshot {
        TransportRollbackSnapshot {
            last_phi_dof: self.last_phi_dof.clone(),
            last_psi_dof: self.last_psi_dof.clone(),
            last_barrier_delta_phi: self.last_barrier_delta_phi.clone(),
            cached_unit_cos_thetas: self.cached_unit_cos_thetas.clone(),
            cached_unit_phi_dof: self.cached_unit_phi_dof.clone(),
            cached_unit_g_mtj: self.cached_unit_g_mtj,
            cached_unit_delta_phi: self.cached_unit_delta_phi.clone(),
            cached_unit_g_local: self.cached_unit_g_local.clone(),
            cached_v_ref: self.cached_v_ref,
            refresh_ref_m_lower: self.refresh_ref_m_lower.clone(),
            refresh_ref_m_upper: self.refresh_ref_m_upper.clone(),
            has_refresh_ref: self.has_refresh_ref,
            last_breakdown: self.last_breakdown,
        }
    }

    /// Restore an atomic rollback snapshot after a rejected step or breakdown abort.
    pub fn restore_snapshot(&mut self, snap: TransportRollbackSnapshot) {
        self.last_phi_dof = snap.last_phi_dof;
        self.last_psi_dof = snap.last_psi_dof;
        self.last_barrier_delta_phi = snap.last_barrier_delta_phi;
        self.cached_unit_cos_thetas = snap.cached_unit_cos_thetas;
        self.cached_unit_phi_dof = snap.cached_unit_phi_dof;
        self.cached_unit_g_mtj = snap.cached_unit_g_mtj;
        self.cached_unit_delta_phi = snap.cached_unit_delta_phi;
        self.cached_unit_g_local = snap.cached_unit_g_local;
        self.cached_v_ref = snap.cached_v_ref;
        self.refresh_ref_m_lower = snap.refresh_ref_m_lower;
        self.refresh_ref_m_upper = snap.refresh_ref_m_upper;
        self.has_refresh_ref = snap.has_refresh_ref;
        self.last_breakdown = snap.last_breakdown;
    }

    /// Record the accepted magnetization as the reference state for `MagnetizationThreshold` refresh.
    pub fn commit_accepted_magnetization(&mut self, mag_layers: &[MtjLayerView<'_>]) {
        for (bi, b) in self.config.barriers.iter().enumerate() {
            let start = self.barrier_face_offsets[bi];
            let end = self.barrier_face_offsets[bi + 1];
            for bf in &self.barrier_faces[start..end] {
                if let Some(m_l) = mag_layers
                    .get(b.lower_mag_layer_index)
                    .and_then(|l| l.magnetization.get(bf.lower_cell as usize))
                {
                    self.refresh_ref_m_lower[bi][bf.face_index] = *m_l;
                }
                if let Some(m_u) = mag_layers
                    .get(b.upper_mag_layer_index)
                    .and_then(|l| l.magnetization.get(bf.upper_cell as usize))
                {
                    self.refresh_ref_m_upper[bi][bf.face_index] = *m_u;
                }
            }
        }
        self.has_refresh_ref = true;
    }

    /// Solve the 3D FVM charge + MgO Robin system at prescribed junction terminal voltage `v_junc_v`,
    /// enforcing `breakdown_policy == AbortStage` on the converged solution.
    pub fn solve_at_voltage(
        &mut self,
        mag_layers: &[MtjLayerView<'_>],
        v_junc_v: f64,
        time_s: f64,
    ) -> Result<MtjTransportSolveOutput> {
        let output = self.solve_at_voltage_raw(mag_layers, v_junc_v, time_s)?;
        self.enforce_breakdown_policy(&output.breakdown)?;
        Ok(output)
    }

    /// Solve the 3D FVM system at `v_junc_v` without aborting on breakdown (used inside outer
    /// circuit Newton iterations; caller MUST call `enforce_breakdown_policy` once converged).
    pub fn solve_at_voltage_raw(
        &mut self,
        mag_layers: &[MtjLayerView<'_>],
        v_junc_v: f64,
        time_s: f64,
    ) -> Result<MtjTransportSolveOutput> {
        if !v_junc_v.is_finite() || !time_s.is_finite() {
            return Err(EngineError::with_code(
                EngineErrorCode::NaNValue,
                "MTJ transport solve requires finite v_junc_v and time_s",
            ));
        }

        let cos_thetas = self.compute_barrier_cosines(mag_layers)?;
        let any_nonlinear = self.config.barriers.iter().any(|b| b.is_nonlinear());
        let all_threshold_ok = self.can_reuse_threshold_cache(mag_layers, v_junc_v, any_nonlinear);

        // Fast path 1: linear barrier (either UnitBiasLinearScaling or zero BDR/v_half).
        if !any_nonlinear {
            let mut cg_iters = 0usize;
            let same_cosines = self
                .cached_unit_cos_thetas
                .as_ref()
                .is_some_and(|prev| prev == &cos_thetas);
            let reused;
            if (same_cosines || all_threshold_ok) && self.cached_unit_phi_dof.is_some() {
                reused = true;
            } else {
                reused = false;
                let mut g_zero = Vec::with_capacity(self.barrier_faces.len());
                for (flat_idx, bf) in self.barrier_faces.iter().enumerate() {
                    let (g0, _) = self.config.barriers[bf.barrier_index]
                        .conductance_and_diff(cos_thetas[flat_idx], 0.0)?;
                    g_zero.push(g0);
                }
                let t_zero = self.barrier_transmissibilities(&g_zero);
                let rhs_unit = self.build_dirichlet_rhs(1.0);
                let mut phi_unit = self
                    .cached_unit_phi_dof
                    .clone()
                    .unwrap_or_else(|| vec![0.0; self.n_unknowns]);
                cg_iters = self.solve_linear_pcg(&t_zero, &rhs_unit, &mut phi_unit)?;
                let g_mtj = self.bottom_terminal_current(&phi_unit, 1.0);
                let mut unit_dphi = self.empty_barrier_vec();
                let mut unit_g = self.empty_barrier_vec();
                for (flat_idx, bf) in self.barrier_faces.iter().enumerate() {
                    let g0 = g_zero[flat_idx];
                    let dv_ab = phi_unit[bf.dof_lower] - phi_unit[bf.dof_upper];
                    let dphi_f = dv_ab / (1.0 + g0 * bf.r_metal_ohm_m2);
                    unit_dphi[bf.barrier_index][bf.face_index] = dphi_f;
                    unit_g[bf.barrier_index][bf.face_index] = g0;
                }
                self.cached_unit_cos_thetas = Some(cos_thetas);
                self.cached_unit_phi_dof = Some(phi_unit);
                self.cached_unit_g_mtj = Some(g_mtj);
                self.cached_unit_delta_phi = Some(unit_dphi);
                self.cached_unit_g_local = Some(unit_g);
                self.cached_v_ref = Some(v_junc_v);
            }

            let phi_unit = self.cached_unit_phi_dof.as_ref().expect("unit phi cached");
            let g_mtj = self.cached_unit_g_mtj.expect("unit g_mtj cached");
            let unit_dphi = self
                .cached_unit_delta_phi
                .as_ref()
                .expect("unit dphi cached");
            let unit_g = self.cached_unit_g_local.as_ref().expect("unit g cached");

            let phi_dof = phi_unit
                .iter()
                .map(|&v| v * v_junc_v)
                .collect::<Vec<f64>>();
            let mut barrier_delta_phi = self.empty_barrier_vec();
            let mut barrier_g_local = self.empty_barrier_vec();
            let mut barrier_j_n = self.empty_barrier_vec();
            let mut flat_g = Vec::with_capacity(self.barrier_faces.len());
            for bf in &self.barrier_faces {
                let dphi = unit_dphi[bf.barrier_index][bf.face_index] * v_junc_v;
                let g0 = unit_g[bf.barrier_index][bf.face_index];
                barrier_delta_phi[bf.barrier_index][bf.face_index] = dphi;
                barrier_g_local[bf.barrier_index][bf.face_index] = g0;
                barrier_j_n[bf.barrier_index][bf.face_index] = g0 * dphi;
                flat_g.push(g0);
            }
            self.last_phi_dof.copy_from_slice(&phi_dof);
            self.last_barrier_delta_phi = barrier_delta_phi.clone();
            let flat_t = self.barrier_transmissibilities(&flat_g);
            return self.finalize_output(
                &phi_dof,
                &flat_t,
                barrier_delta_phi,
                barrier_g_local,
                barrier_j_n,
                v_junc_v,
                g_mtj,
                g_mtj,
                time_s,
                cg_iters,
                0,
                reused,
            );
        }

        // Nonlinear barrier path: handle V == 0 cleanly via unit-bias zero-voltage linearization.
        if v_junc_v.abs() <= 1.0e-30 {
            let mut g_zero = Vec::with_capacity(self.barrier_faces.len());
            for (flat_idx, bf) in self.barrier_faces.iter().enumerate() {
                let (g0, _) = self.config.barriers[bf.barrier_index]
                    .conductance_and_diff(cos_thetas[flat_idx], 0.0)?;
                g_zero.push(g0);
            }
            let t_zero = self.barrier_transmissibilities(&g_zero);
            let rhs_unit = self.build_dirichlet_rhs(1.0);
            let mut psi = self.last_psi_dof.clone();
            let cg_iters = self.solve_linear_pcg(&t_zero, &rhs_unit, &mut psi)?;
            self.last_psi_dof.copy_from_slice(&psi);
            let g_zero_total = self.bottom_terminal_current(&psi, 1.0);

            let phi_dof = vec![0.0; self.n_unknowns];
            let barrier_delta_phi = self.empty_barrier_vec();
            let mut barrier_g_local = self.empty_barrier_vec();
            let barrier_j_n = self.empty_barrier_vec();
            for (flat_idx, bf) in self.barrier_faces.iter().enumerate() {
                barrier_g_local[bf.barrier_index][bf.face_index] = g_zero[flat_idx];
            }
            self.last_phi_dof.fill(0.0);
            self.last_barrier_delta_phi = barrier_delta_phi.clone();
            return self.finalize_output(
                &phi_dof,
                &t_zero,
                barrier_delta_phi,
                barrier_g_local,
                barrier_j_n,
                0.0,
                g_zero_total,
                g_zero_total,
                time_s,
                cg_iters,
                0,
                false,
            );
        }

        // Full 3D damped Newton-Raphson on R(Phi) = A_lin * Phi + F_MgO(Phi) - b(V_junc) = 0.
        let rhs = self.build_dirichlet_rhs(v_junc_v);
        let rhs_norm = l2_norm(&rhs).max(1.0e-18);
        let mut phi = self.last_phi_dof.clone();
        // Scale warm-start to current terminal voltage or initialize with linear zero-bias solve.
        if l2_norm(&phi) <= 1.0e-30 {
            let mut g_zero = Vec::with_capacity(self.barrier_faces.len());
            for (flat_idx, bf) in self.barrier_faces.iter().enumerate() {
                let (g0, _) = self.config.barriers[bf.barrier_index]
                    .conductance_and_diff(cos_thetas[flat_idx], 0.0)?;
                g_zero.push(g0);
            }
            let t_zero = self.barrier_transmissibilities(&g_zero);
            let _ = self.solve_linear_pcg(&t_zero, &rhs, &mut phi)?;
        } else if let Some(v_prev) = self.cached_v_ref {
            if v_prev.abs() > 1.0e-12 && (v_junc_v - v_prev).abs() > 1.0e-15 * v_prev.abs() {
                let scale = v_junc_v / v_prev;
                for val in &mut phi {
                    *val *= scale;
                }
            }
        }

        let mut total_cg_iters = 0usize;
        let mut newton_iters = 0usize;
        let mut converged = false;
        let mut face_dphi = vec![0.0; self.barrier_faces.len()];
        let mut face_g = vec![0.0; self.barrier_faces.len()];
        let mut face_g_diff = vec![0.0; self.barrier_faces.len()];
        let mut face_t_tan = vec![0.0; self.barrier_faces.len()];
        let mut residual = vec![0.0; self.n_unknowns];

        for iter in 0..self.config.newton_max_iters {
            self.eval_nonlinear_residual_and_tangent(
                &phi,
                v_junc_v,
                &cos_thetas,
                &mut face_dphi,
                &mut face_g,
                &mut face_g_diff,
                &mut face_t_tan,
                &mut residual,
            )?;
            let min_pos_t = face_t_tan
                .iter()
                .copied()
                .filter(|&t| t > 0.0)
                .fold(f64::INFINITY, f64::min);
            let stiffness_ratio = if min_pos_t.is_finite() && min_pos_t > 0.0 {
                (self.max_terminal_t / min_pos_t).clamp(1.0, 1.0e8)
            } else {
                1.0
            };
            let eff_rel_tol = self
                .config
                .cg_rel_tol
                .min((0.01 * self.config.flux_balance_tol / stiffness_ratio).max(1.0e-15));
            let newton_target = eff_rel_tol * rhs_norm;
            let res_norm = l2_norm(&residual);
            let flux_err = self.cross_plane_flux_error(&phi, &face_g, &face_dphi, v_junc_v);
            if res_norm <= newton_target && flux_err <= 0.1 * self.config.flux_balance_tol {
                converged = true;
                break;
            }
            newton_iters = iter + 1;

            let mut dphi = vec![0.0; self.n_unknowns];
            total_cg_iters += self.solve_linear_pcg(&face_t_tan, &residual, &mut dphi)?;
            let max_step = dphi.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);

            // Backtracking line search preserving monotone G_diff > 0 and decreasing residual.
            let mut lambda = 1.0_f64;
            let mut accepted = false;
            let mut candidate = vec![0.0; self.n_unknowns];
            let mut cand_res = vec![0.0; self.n_unknowns];
            let mut cand_dphi = vec![0.0; self.barrier_faces.len()];
            let mut cand_g = vec![0.0; self.barrier_faces.len()];
            let mut cand_gd = vec![0.0; self.barrier_faces.len()];
            let mut cand_tt = vec![0.0; self.barrier_faces.len()];
            for _ in 0..10 {
                for i in 0..self.n_unknowns {
                    candidate[i] = phi[i] + lambda * dphi[i];
                }
                if self
                    .eval_nonlinear_residual_and_tangent(
                        &candidate,
                        v_junc_v,
                        &cos_thetas,
                        &mut cand_dphi,
                        &mut cand_g,
                        &mut cand_gd,
                        &mut cand_tt,
                        &mut cand_res,
                    )
                    .is_ok()
                {
                    let cand_norm = l2_norm(&cand_res);
                    let cand_flux_err =
                        self.cross_plane_flux_error(&candidate, &cand_g, &cand_dphi, v_junc_v);
                    if cand_norm < res_norm * (1.0 - 1.0e-4 * lambda)
                        || (cand_norm <= newton_target
                            && cand_flux_err <= 0.1 * self.config.flux_balance_tol)
                        || (cand_norm <= 1.0e-14 * rhs_norm
                            && cand_flux_err <= self.config.flux_balance_tol)
                    {
                        phi.copy_from_slice(&candidate);
                        face_dphi.copy_from_slice(&cand_dphi);
                        face_g.copy_from_slice(&cand_g);
                        face_g_diff.copy_from_slice(&cand_gd);
                        face_t_tan.copy_from_slice(&cand_tt);
                        accepted = true;
                        break;
                    }
                }
                lambda *= 0.5;
            }
            if !accepted {
                return Err(EngineError::with_code(
                    EngineErrorCode::NonConvergence,
                    format!(
                        "mtj_barrier_newton_line_search_failed at iter={newton_iters}, V_junc={v_junc_v:.6e} V"
                    ),
                ));
            }
            if max_step * lambda <= 1.0e-14 * (1.0 + v_junc_v.abs()) {
                self.eval_nonlinear_residual_and_tangent(
                    &phi,
                    v_junc_v,
                    &cos_thetas,
                    &mut face_dphi,
                    &mut face_g,
                    &mut face_g_diff,
                    &mut face_t_tan,
                    &mut residual,
                )?;
                let post_flux_err =
                    self.cross_plane_flux_error(&phi, &face_g, &face_dphi, v_junc_v);
                if l2_norm(&residual) <= self.config.cg_rel_tol * rhs_norm
                    && post_flux_err <= self.config.flux_balance_tol
                {
                    converged = true;
                    break;
                }
            }
        }

        if !converged {
            return Err(EngineError::with_code(
                EngineErrorCode::NonConvergence,
                format!(
                    "mtj_barrier_newton_max_iters_exceeded after {} iters at V_junc={v_junc_v:.6e} V",
                    self.config.newton_max_iters
                ),
            ));
        }

        // Compute exact tangent conductance G_tan = dI_MTJ / dV_junc via linearized sensitivity solve.
        let rhs_unit = self.build_dirichlet_rhs(1.0);
        let mut psi = self.last_psi_dof.clone();
        total_cg_iters += self.solve_linear_pcg(&face_t_tan, &rhs_unit, &mut psi)?;
        self.last_psi_dof.copy_from_slice(&psi);
        let g_tan = self.bottom_terminal_current(&psi, 1.0);

        let i_mtj = self.bottom_terminal_current(&phi, v_junc_v);
        let g_mtj = i_mtj / v_junc_v;

        let mut barrier_delta_phi = self.empty_barrier_vec();
        let mut barrier_g_local = self.empty_barrier_vec();
        let mut barrier_j_n = self.empty_barrier_vec();
        for (flat_idx, bf) in self.barrier_faces.iter().enumerate() {
            barrier_delta_phi[bf.barrier_index][bf.face_index] = face_dphi[flat_idx];
            barrier_g_local[bf.barrier_index][bf.face_index] = face_g[flat_idx];
            barrier_j_n[bf.barrier_index][bf.face_index] = face_g[flat_idx] * face_dphi[flat_idx];
        }
        let flat_t_chord = self.barrier_transmissibilities(&face_g);
        self.last_phi_dof.copy_from_slice(&phi);
        self.last_barrier_delta_phi = barrier_delta_phi.clone();
        self.cached_v_ref = Some(v_junc_v);

        self.finalize_output(
            &phi,
            &flat_t_chord,
            barrier_delta_phi,
            barrier_g_local,
            barrier_j_n,
            v_junc_v,
            g_mtj,
            g_tan,
            time_s,
            total_cg_iters,
            newton_iters,
            false,
        )
    }

    /// Stage-coupled solve combining the 3D multilayer FVM tunnel barrier with `ExternalCircuitDae`
    /// without mutating accepted circuit state (used inside every RK substage).
    pub fn solve_coupled_with_circuit(
        &mut self,
        mag_layers: &[MtjLayerView<'_>],
        circuit: &ExternalCircuitDae,
        t_stage_s: f64,
        dt_stage_s: f64,
        dc_multiplier: f64,
        i_fl_ext_a: f64,
    ) -> Result<(MtjTransportSolveOutput, CircuitDaeStageResult)> {
        let mut last_out: Option<MtjTransportSolveOutput> = None;
        let circuit_res = circuit.solve_stage(
            t_stage_s,
            dt_stage_s,
            dc_multiplier,
            i_fl_ext_a,
            |v_junc| {
                let out = self.solve_at_voltage_raw(mag_layers, v_junc, t_stage_s)?;
                let ret = (out.i_mtj_a, out.g_tan_s, out.breakdown.peak_voltage_v);
                last_out = Some(out);
                Ok(ret)
            },
        )?;
        let out = match last_out {
            Some(o) if (o.v_junc_v - circuit_res.v_junc_v).abs() <= 1.0e-13 => o,
            _ => self.solve_at_voltage_raw(mag_layers, circuit_res.v_junc_v, t_stage_s)?,
        };
        self.enforce_breakdown_policy(&out.breakdown)?;
        Ok((out, circuit_res))
    }

    /// Commit an accepted outer magnetic step on both the transport solver (`refresh_ref_m`) and
    /// `ExternalCircuitDae` (reactive states, ideal bias-tee cycle update, lock-in accumulators).
    /// Rolls back both states atomically if breakdown or numerical failure occurs.
    pub fn commit_coupled_step(
        &mut self,
        mag_layers: &[MtjLayerView<'_>],
        circuit: &mut ExternalCircuitDae,
        t_next_s: f64,
        dt_step_s: f64,
        dc_multiplier: f64,
        i_fl_ext_a: f64,
    ) -> Result<(MtjTransportSolveOutput, CircuitDaeStageResult)> {
        let t_snap = self.capture_snapshot();
        let c_snap = circuit.capture_snapshot();
        let mut last_out: Option<MtjTransportSolveOutput> = None;

        let res = (|| -> Result<(MtjTransportSolveOutput, CircuitDaeStageResult)> {
            let circuit_res = circuit.commit_accepted_step(
                t_next_s,
                dt_step_s,
                dc_multiplier,
                i_fl_ext_a,
                |v_junc| {
                    let out = self.solve_at_voltage_raw(mag_layers, v_junc, t_next_s)?;
                    let ret = (out.i_mtj_a, out.g_tan_s, out.breakdown.peak_voltage_v);
                    last_out = Some(out);
                    Ok(ret)
                },
            )?;
            let out = match last_out {
                Some(o) if (o.v_junc_v - circuit_res.v_junc_v).abs() <= 1.0e-13 => o,
                _ => self.solve_at_voltage_raw(mag_layers, circuit_res.v_junc_v, t_next_s)?,
            };
            self.enforce_breakdown_policy(&out.breakdown)?;
            self.commit_accepted_magnetization(mag_layers);
            Ok((out, circuit_res))
        })();

        if res.is_err() {
            self.restore_snapshot(t_snap);
            circuit.restore_snapshot(c_snap);
        }
        res
    }

    /// Enforce configured `MtjBreakdownPolicy` on a converged breakdown record.
    pub fn enforce_breakdown_policy(&mut self, info: &MtjBreakdownInfo) -> Result<()> {
        self.last_breakdown = *info;
        if info.triggered {
            let policy = self.config.barriers[info.barrier_index].breakdown_policy;
            if policy == MtjBreakdownPolicy::AbortStage {
                return Err(EngineError::with_code(
                    EngineErrorCode::CoupledSolverFailure,
                    format!(
                        "mtj_barrier_breakdown_exceeded: barrier '{}' peak |DeltaPhi|={:.6} V >= V_bd={:.6} V (ratio={:.4}) at face={} (cells {}/{}) t={:.6e} s",
                        self.config.barriers[info.barrier_index].id,
                        info.peak_voltage_v,
                        info.v_breakdown_v,
                        info.breakdown_ratio,
                        info.peak_face_index,
                        info.peak_lower_cell,
                        info.peak_upper_cell,
                        info.time_s
                    ),
                ));
            }
        }
        Ok(())
    }

    fn empty_barrier_vec(&self) -> Vec<Vec<f64>> {
        self.config
            .barriers
            .iter()
            .map(|b| vec![0.0; b.lower_cell_ids.len()])
            .collect()
    }

    fn can_reuse_threshold_cache(
        &self,
        mag_layers: &[MtjLayerView<'_>],
        v_junc_v: f64,
        any_nonlinear: bool,
    ) -> bool {
        if !self.has_refresh_ref {
            return false;
        }
        if any_nonlinear
            && self
                .cached_v_ref
                .is_none_or(|v_ref| (v_junc_v - v_ref).abs() > 1.0e-9)
        {
            return false;
        }
        for (bi, b) in self.config.barriers.iter().enumerate() {
            match b.refresh_mode {
                MtjTunnelRefreshMode::PerRkStage => return false,
                MtjTunnelRefreshMode::UnitBiasLinearScaling => {
                    let start = self.barrier_face_offsets[bi];
                    let end = self.barrier_face_offsets[bi + 1];
                    let ml = &mag_layers[b.lower_mag_layer_index].magnetization;
                    let mu = &mag_layers[b.upper_mag_layer_index].magnetization;
                    for bf in &self.barrier_faces[start..end] {
                        if max_diff3(
                            ml[bf.lower_cell as usize],
                            self.refresh_ref_m_lower[bi][bf.face_index],
                        ) > 0.0
                            || max_diff3(
                                mu[bf.upper_cell as usize],
                                self.refresh_ref_m_upper[bi][bf.face_index],
                            ) > 0.0
                        {
                            return false;
                        }
                    }
                }
                MtjTunnelRefreshMode::MagnetizationThreshold { epsilon_m } => {
                    let start = self.barrier_face_offsets[bi];
                    let end = self.barrier_face_offsets[bi + 1];
                    let ml = &mag_layers[b.lower_mag_layer_index].magnetization;
                    let mu = &mag_layers[b.upper_mag_layer_index].magnetization;
                    for bf in &self.barrier_faces[start..end] {
                        if max_diff3(
                            ml[bf.lower_cell as usize],
                            self.refresh_ref_m_lower[bi][bf.face_index],
                        ) >= epsilon_m
                            || max_diff3(
                                mu[bf.upper_cell as usize],
                                self.refresh_ref_m_upper[bi][bf.face_index],
                            ) >= epsilon_m
                        {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }

    fn compute_barrier_cosines(&self, mag_layers: &[MtjLayerView<'_>]) -> Result<Vec<f64>> {
        let mut out = Vec::with_capacity(self.barrier_faces.len());
        for bf in &self.barrier_faces {
            let b = &self.config.barriers[bf.barrier_index];
            let ml = mag_layers
                .get(b.lower_mag_layer_index)
                .and_then(|l| l.magnetization.get(bf.lower_cell as usize))
                .ok_or_else(|| {
                    EngineError::with_code(
                        EngineErrorCode::InvalidInput,
                        format!(
                            "MTJ tunnel barrier '{}' lower magnetic layer/cell out of bounds",
                            b.id
                        ),
                    )
                })?;
            let mu = mag_layers
                .get(b.upper_mag_layer_index)
                .and_then(|l| l.magnetization.get(bf.upper_cell as usize))
                .ok_or_else(|| {
                    EngineError::with_code(
                        EngineErrorCode::InvalidInput,
                        format!(
                            "MTJ tunnel barrier '{}' upper magnetic layer/cell out of bounds",
                            b.id
                        ),
                    )
                })?;
            out.push(dot3(*ml, *mu).clamp(-1.0, 1.0));
        }
        Ok(out)
    }

    fn barrier_transmissibilities(&self, g_values: &[f64]) -> Vec<f64> {
        self.barrier_faces
            .iter()
            .zip(g_values.iter())
            .map(|(bf, &g)| bf.area_m2 / (bf.r_metal_ohm_m2 + 1.0 / g))
            .collect()
    }

    fn build_dirichlet_rhs(&self, v_junc_v: f64) -> Vec<f64> {
        let mut rhs = vec![0.0; self.n_unknowns];
        for term in &self.bottom_terminals {
            rhs[term.dof] += term.t_dir * v_junc_v;
        }
        rhs
    }

    fn bottom_terminal_current(&self, phi: &[f64], v_junc_v: f64) -> f64 {
        self.bottom_terminals
            .iter()
            .map(|term| term.t_dir * (v_junc_v - phi[term.dof]))
            .sum()
    }

    fn top_terminal_current(&self, phi: &[f64]) -> f64 {
        self.top_terminals
            .iter()
            .map(|term| term.t_dir * phi[term.dof])
            .sum()
    }

    /// Solve exact scalar interface-drop equation `v + R_metal * g(theta, v) * v = dv_ab`
    /// for one MgO Robin face.
    fn solve_face_barrier_drop(
        barrier: &MtjTunnelBarrierConfig,
        cos_theta: f64,
        dv_ab: f64,
        r_metal: f64,
    ) -> Result<(f64, f64, f64)> {
        if r_metal <= 0.0 {
            let (g, gd) = barrier.conductance_and_diff(cos_theta, dv_ab)?;
            return Ok((dv_ab, g, gd));
        }
        let (g0, _) = barrier.conductance_and_diff(cos_theta, 0.0)?;
        let mut v = dv_ab / (1.0 + r_metal * g0);
        if !barrier.is_nonlinear() {
            return Ok((v, g0, g0));
        }
        for _ in 0..16 {
            let (g, gd) = barrier.conductance_and_diff(cos_theta, v)?;
            let f = v + r_metal * g * v - dv_ab;
            if f.abs() <= 1.0e-15 * (1.0 + dv_ab.abs()) {
                return Ok((v, g, gd));
            }
            let df = 1.0 + r_metal * gd;
            v -= f / df;
        }
        let (g, gd) = barrier.conductance_and_diff(cos_theta, v)?;
        Ok((v, g, gd))
    }

    fn cross_plane_flux_error(
        &self,
        phi: &[f64],
        face_g: &[f64],
        face_dphi: &[f64],
        v_junc_v: f64,
    ) -> f64 {
        let i_bot = self.bottom_terminal_current(phi, v_junc_v);
        let i_top = self.top_terminal_current(phi);
        let mut worst = 0.0_f64;
        for bi in 0..self.config.barriers.len() {
            let start = self.barrier_face_offsets[bi];
            let end = self.barrier_face_offsets[bi + 1];
            let mut i_bar = 0.0_f64;
            for flat_idx in start..end {
                let bf = &self.barrier_faces[flat_idx];
                i_bar += bf.area_m2 * face_g[flat_idx] * face_dphi[flat_idx];
            }
            let denom = i_bot.abs().max(i_top.abs()).max(i_bar.abs()).max(1.0e-30);
            worst = worst
                .max((i_bot - i_bar).abs() / denom)
                .max((i_top - i_bar).abs() / denom)
                .max((i_bot - i_top).abs() / denom);
        }
        worst
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_nonlinear_residual_and_tangent(
        &self,
        phi: &[f64],
        v_junc_v: f64,
        cos_thetas: &[f64],
        out_dphi: &mut [f64],
        out_g: &mut [f64],
        out_g_diff: &mut [f64],
        out_t_tan: &mut [f64],
        out_residual: &mut [f64],
    ) -> Result<()> {
        // Flux-difference residual: out_residual = b(V_junc) - (A_lin * phi + F_MgO(phi))
        // avoids diag*phi - offdiag*phi_nb and t_dir*V_junc - t_dir*phi cancellation.
        out_residual.fill(0.0);
        for edge in &self.static_edges {
            let flux = edge.t * (phi[edge.u] - phi[edge.v]);
            out_residual[edge.u] -= flux;
            out_residual[edge.v] += flux;
        }
        for term in &self.bottom_terminals {
            out_residual[term.dof] += term.t_dir * (v_junc_v - phi[term.dof]);
        }
        for term in &self.top_terminals {
            out_residual[term.dof] -= term.t_dir * phi[term.dof];
        }

        for (flat_idx, bf) in self.barrier_faces.iter().enumerate() {
            let barrier = &self.config.barriers[bf.barrier_index];
            let dv_ab = phi[bf.dof_lower] - phi[bf.dof_upper];
            let (dphi_f, g_f, g_diff_f) = Self::solve_face_barrier_drop(
                barrier,
                cos_thetas[flat_idx],
                dv_ab,
                bf.r_metal_ohm_m2,
            )?;
            let i_f = bf.area_m2 * g_f * dphi_f;
            let t_tan_f = bf.area_m2 / (bf.r_metal_ohm_m2 + 1.0 / g_diff_f);
            out_dphi[flat_idx] = dphi_f;
            out_g[flat_idx] = g_f;
            out_g_diff[flat_idx] = g_diff_f;
            out_t_tan[flat_idx] = t_tan_f;
            out_residual[bf.dof_lower] -= i_f;
            out_residual[bf.dof_upper] += i_f;
        }
        Ok(())
    }

    fn matvec(&self, barrier_t: &[f64], x: &[f64], y: &mut [f64]) {
        // Flux-difference assembly guarantees exact bit-zero lateral leakage on uniform planes
        // and eliminates diag*x - offdiag*x_nb cancellation across high-contrast metal/MgO cells.
        y.fill(0.0);
        for edge in &self.static_edges {
            let flux = edge.t * (x[edge.u] - x[edge.v]);
            y[edge.u] += flux;
            y[edge.v] -= flux;
        }
        for term in &self.bottom_terminals {
            y[term.dof] += term.t_dir * x[term.dof];
        }
        for term in &self.top_terminals {
            y[term.dof] += term.t_dir * x[term.dof];
        }
        for (flat_idx, bf) in self.barrier_faces.iter().enumerate() {
            let t = barrier_t[flat_idx];
            let flux = t * (x[bf.dof_lower] - x[bf.dof_upper]);
            y[bf.dof_lower] += flux;
            y[bf.dof_upper] -= flux;
        }
    }

    /// Apply exact SPD `z`-line Thomas tridiagonal preconditioner `z = M^{-1} r`.
    /// Uses cancellation-free Schur-complement series conductance `s_k` so high-contrast
    /// metal/sub-nm-Ta/MgO columns keep full FP64 accuracy without pivot subtraction loss.
    fn apply_z_line_preconditioner(
        &self,
        total_diag: &[f64],
        barrier_t: &[f64],
        r: &[f64],
        z: &mut [f64],
    ) {
        let mut w_buf = Vec::new();
        let mut y_buf = Vec::new();
        for col in &self.columns {
            let m = col.dofs.len();
            if m == 0 {
                continue;
            }
            if m == 1 {
                let u = col.dofs[0];
                let d = if col.anchored {
                    self.terminal_diag[u]
                } else {
                    total_diag[u]
                };
                z[u] = r[u] / d;
                continue;
            }
            w_buf.resize(m, 0.0);
            y_buf.resize(m, 0.0);

            let link_t = |k: usize| -> f64 {
                let lk = col.links[k];
                lk.static_t
                    + lk.barrier_flat_index
                        .map_or(0.0, |idx| barrier_t[idx])
            };

            let u0 = col.dofs[0];
            let t0 = link_t(0);
            let mut s_prev = if col.anchored {
                self.terminal_diag[u0]
            } else {
                (total_diag[u0] - t0).max(0.0)
            };
            let d0 = s_prev + t0;
            w_buf[0] = -t0 / d0;
            y_buf[0] = r[u0] / d0;

            let mut prev_t = t0;
            for k in 1..m {
                let uk = col.dofs[k];
                let tk = if k + 1 < m { link_t(k) } else { 0.0 };
                let excess_k = if col.anchored {
                    self.terminal_diag[uk]
                } else {
                    (total_diag[uk] - prev_t - tk).max(0.0)
                };
                let series_below = if s_prev + prev_t > 0.0 {
                    (prev_t * s_prev) / (s_prev + prev_t)
                } else {
                    0.0
                };
                let s_k = excess_k + series_below;
                let d_eff = s_k + tk;
                if k + 1 < m {
                    w_buf[k] = -tk / d_eff;
                }
                y_buf[k] = (r[uk] + prev_t * y_buf[k - 1]) / d_eff;
                s_prev = s_k;
                prev_t = tk;
            }

            z[col.dofs[m - 1]] = y_buf[m - 1];
            for k in (0..m - 1).rev() {
                z[col.dofs[k]] = y_buf[k] - w_buf[k] * z[col.dofs[k + 1]];
            }
        }
    }

    /// Preconditioned Conjugate Gradient with exact `z`-line Thomas preconditioning.
    fn solve_linear_pcg(
        &self,
        barrier_t: &[f64],
        rhs: &[f64],
        x: &mut [f64],
    ) -> Result<usize> {
        let n = self.n_unknowns;
        let rhs_norm = l2_norm(rhs);
        if rhs_norm == 0.0 {
            x.fill(0.0);
            return Ok(0);
        }

        let mut total_diag = self.static_diag.clone();
        let mut min_pos_barrier_t = f64::INFINITY;
        for (flat_idx, bf) in self.barrier_faces.iter().enumerate() {
            let t = barrier_t[flat_idx];
            total_diag[bf.dof_lower] += t;
            total_diag[bf.dof_upper] += t;
            if t > 0.0 {
                min_pos_barrier_t = min_pos_barrier_t.min(t);
            }
        }
        // Account for metallic-electrode vs tunnel-barrier transmissibility contrast so that
        // ||r||_2 <= eff_target guarantees cross-plane tunnel_interface_flux_balance_l2.v1.
        let stiffness_ratio = if min_pos_barrier_t.is_finite() && min_pos_barrier_t > 0.0 {
            (self.max_terminal_t / min_pos_barrier_t).clamp(1.0, 1.0e8)
        } else {
            1.0
        };
        let eff_rel_tol = self
            .config
            .cg_rel_tol
            .min((0.01 * self.config.flux_balance_tol / stiffness_ratio).max(1.0e-15));
        let base_target = self.config.cg_rel_tol * rhs_norm;
        let target = eff_rel_tol * rhs_norm;

        let mut ap = vec![0.0; n];
        let mut r = vec![0.0; n];
        self.matvec(barrier_t, x, &mut ap);
        for i in 0..n {
            r[i] = rhs[i] - ap[i];
        }
        let mut prev_r_norm = l2_norm(&r);
        if prev_r_norm <= target {
            return Ok(0);
        }

        let mut z = vec![0.0; n];
        self.apply_z_line_preconditioner(&total_diag, barrier_t, &r, &mut z);
        let mut p = z.clone();
        let mut rz = dot_slice(&r, &z);

        for iter in 1..=self.config.cg_max_iters {
            self.matvec(barrier_t, &p, &mut ap);
            let pap = dot_slice(&p, &ap);
            if !pap.is_finite() || pap <= 0.0 {
                if prev_r_norm <= base_target {
                    return Ok(iter - 1);
                }
                return Err(EngineError::with_code(
                    EngineErrorCode::SolverFailure,
                    format!("MTJ FVM PCG encountered non-SPD curvature p^T A p = {pap:.6e}"),
                ));
            }
            let alpha = rz / pap;
            for i in 0..n {
                x[i] += alpha * p[i];
                r[i] -= alpha * ap[i];
            }
            let r_norm = l2_norm(&r);
            if !r_norm.is_finite() {
                return Err(EngineError::with_code(
                    EngineErrorCode::NaNValue,
                    "MTJ FVM PCG produced non-finite residual",
                ));
            }
            if r_norm <= target || (r_norm <= base_target && r_norm >= prev_r_norm * 0.95) {
                return Ok(iter);
            }
            prev_r_norm = r_norm;
            self.apply_z_line_preconditioner(&total_diag, barrier_t, &r, &mut z);
            let rz_new = dot_slice(&r, &z);
            if !rz_new.is_finite() || rz_new <= 0.0 {
                if r_norm <= base_target {
                    return Ok(iter);
                }
                return Ok(iter);
            }
            let beta = rz_new / rz;
            for i in 0..n {
                p[i] = z[i] + beta * p[i];
            }
            rz = rz_new;
        }

        if l2_norm(&r) <= base_target {
            return Ok(self.config.cg_max_iters);
        }

        Err(EngineError::with_code(
            EngineErrorCode::NonConvergence,
            format!(
                "MTJ FVM PCG failed to reach rel_tol={:.3e} in {} iterations (final rel_res={:.3e})",
                self.config.cg_rel_tol,
                self.config.cg_max_iters,
                l2_norm(&r) / rhs_norm
            ),
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn finalize_output(
        &self,
        phi_dof: &[f64],
        barrier_t_chord: &[f64],
        barrier_delta_phi_v: Vec<Vec<f64>>,
        barrier_g_local_s_per_m2: Vec<Vec<f64>>,
        barrier_j_n_a_per_m2: Vec<Vec<f64>>,
        v_junc_v: f64,
        g_mtj_s: f64,
        g_tan_s: f64,
        time_s: f64,
        cg_iterations: usize,
        newton_iterations: usize,
        reused_cached_factor: bool,
    ) -> Result<MtjTransportSolveOutput> {
        let mut phi_v = self
            .config
            .charge_layers
            .iter()
            .map(|l| vec![0.0; l.cell_count()])
            .collect::<Vec<_>>();
        for u in 0..self.n_unknowns {
            phi_v[self.dof_layer[u]][self.dof_cell[u]] = phi_dof[u];
        }

        // Reconstruct conservative cell-centered J_c [A/m^2], discrete divergence, and Joule power.
        let mut flux_sum_pos = vec![[0.0_f64; 3]; self.n_unknowns]; // outward on +axis face [A]
        let mut flux_sum_neg = vec![[0.0_f64; 3]; self.n_unknowns]; // inward on -axis face [A]
        let mut joule_power = 0.0_f64;

        for edge in &self.static_edges {
            let dv = phi_dof[edge.u] - phi_dof[edge.v];
            let current = edge.t * dv; // flows from u -> v along +axis
            let ax = edge.axis as usize;
            flux_sum_pos[edge.u][ax] += current;
            flux_sum_neg[edge.v][ax] += current;
            joule_power += current * dv;
        }
        for (flat_idx, bf) in self.barrier_faces.iter().enumerate() {
            let dv = phi_dof[bf.dof_lower] - phi_dof[bf.dof_upper];
            let current = barrier_t_chord[flat_idx] * dv;
            flux_sum_pos[bf.dof_lower][2] += current;
            flux_sum_neg[bf.dof_upper][2] += current;
            joule_power += current * dv;
        }
        for term in &self.bottom_terminals {
            let dv = v_junc_v - phi_dof[term.dof];
            let current = term.t_dir * dv; // enters bottom face along +z
            flux_sum_neg[term.dof][2] += current;
            joule_power += current * dv;
        }
        for term in &self.top_terminals {
            let dv = phi_dof[term.dof];
            let current = term.t_dir * dv; // exits top face along +z
            flux_sum_pos[term.dof][2] += current;
            joule_power += current * dv;
        }

        let mut j_c_a_per_m2 = self
            .config
            .charge_layers
            .iter()
            .map(|l| vec![[0.0; 3]; l.cell_count()])
            .collect::<Vec<_>>();
        let mut max_abs_div_j = 0.0_f64;
        for u in 0..self.n_unknowns {
            let li = self.dof_layer[u];
            let cell = self.dof_cell[u];
            let [dx, dy, dz] = self.config.charge_layers[li].cell_size;
            let area = [dy * dz, dx * dz, dx * dy];
            let vol = dx * dy * dz;
            let jx = 0.5 * (flux_sum_neg[u][0] + flux_sum_pos[u][0]) / area[0];
            let jy = 0.5 * (flux_sum_neg[u][1] + flux_sum_pos[u][1]) / area[1];
            let jz = 0.5 * (flux_sum_neg[u][2] + flux_sum_pos[u][2]) / area[2];
            j_c_a_per_m2[li][cell] = [jx, jy, jz];

            let net_outflow = (flux_sum_pos[u][0] - flux_sum_neg[u][0])
                + (flux_sum_pos[u][1] - flux_sum_neg[u][1])
                + (flux_sum_pos[u][2] - flux_sum_neg[u][2]);
            max_abs_div_j = max_abs_div_j.max((net_outflow / vol).abs());
        }

        // Cross-plane flux balance residual (`tunnel_interface_flux_balance_l2.v1`).
        let i_bot = self.bottom_terminal_current(phi_dof, v_junc_v);
        let i_top = self.top_terminal_current(phi_dof);
        let mut flux_balance_residual = 0.0_f64;
        let mut i_barrier0 = i_bot;
        for bi in 0..self.config.barriers.len() {
            let start = self.barrier_face_offsets[bi];
            let end = self.barrier_face_offsets[bi + 1];
            let i_b: f64 = self.barrier_faces[start..end]
                .iter()
                .map(|bf| bf.area_m2 * barrier_j_n_a_per_m2[bi][bf.face_index])
                .sum();
            if bi == 0 {
                i_barrier0 = i_b;
            }
            let scale = i_b.abs().max(i_bot.abs()).max(i_top.abs());
            if scale > 1.0e-15 {
                let err = (i_bot - i_b).abs().max((i_top - i_b).abs()) / scale;
                flux_balance_residual = flux_balance_residual.max(err);
            }
        }
        if flux_balance_residual > self.config.flux_balance_tol {
            return Err(EngineError::with_code(
                EngineErrorCode::SolverFailure,
                format!(
                    "tunnel_interface_flux_balance_l2.v1 failed: residual={flux_balance_residual:.3e} > tol={:.3e}",
                    self.config.flux_balance_tol
                ),
            ));
        }

        // Dielectric breakdown peak detection across all barrier faces.
        let mut breakdown = MtjBreakdownInfo {
            time_s,
            v_breakdown_v: self.config.barriers[0].v_breakdown_v,
            ..MtjBreakdownInfo::default()
        };
        for (bi, b) in self.config.barriers.iter().enumerate() {
            let start = self.barrier_face_offsets[bi];
            let end = self.barrier_face_offsets[bi + 1];
            for bf in &self.barrier_faces[start..end] {
                let abs_v = barrier_delta_phi_v[bi][bf.face_index].abs();
                let ratio = abs_v / b.v_breakdown_v;
                if ratio > breakdown.breakdown_ratio {
                    breakdown = MtjBreakdownInfo {
                        triggered: ratio >= 1.0,
                        barrier_index: bi,
                        peak_face_index: bf.face_index,
                        peak_lower_cell: bf.lower_cell,
                        peak_upper_cell: bf.upper_cell,
                        time_s,
                        peak_voltage_v: abs_v,
                        v_breakdown_v: b.v_breakdown_v,
                        breakdown_ratio: ratio,
                    };
                }
            }
        }

        Ok(MtjTransportSolveOutput {
            phi_v,
            j_c_a_per_m2,
            barrier_delta_phi_v,
            barrier_g_local_s_per_m2,
            barrier_j_n_a_per_m2,
            v_junc_v,
            i_mtj_a: i_barrier0,
            g_mtj_s,
            g_tan_s,
            joule_power_stack_w: joule_power,
            flux_balance_residual,
            max_abs_div_j_a_per_m3: max_abs_div_j,
            breakdown,
            cg_iterations,
            newton_iterations,
            reused_cached_factor,
        })
    }
}

/// Evaluate interfacial DL/FL STT Gilbert sources `T_G` [s^-1] across magnetic layers
/// (`docs/physics/1020` Eq. 112-128).
///
/// `gyromagnetic_ratio_gamma0` is Fullmag's `gamma_0 = mu_0 * gamma_e` [m/(A*s)]
/// (default `2.211e5`), so `gamma_e = gyromagnetic_ratio_gamma0 / MU0`.
///
/// The returned vectors are **unconverted** Gilbert sources `T_G` [s^-1]. Callers MUST sum all
/// direct Gilbert sources per cell and apply [`apply_single_gilbert_conversion`] exactly once.
pub fn evaluate_interface_cpp_stt_gilbert_sources(
    barriers: &[MtjTunnelBarrierConfig],
    mag_layers: &[MtjLayerView<'_>],
    barrier_delta_phi_v: &[Vec<f64>],
    gyromagnetic_ratio_gamma0: f64,
) -> Vec<Vec<[f64; 3]>> {
    let mut t_g: Vec<Vec<[f64; 3]>> = mag_layers
        .iter()
        .map(|layer| vec![[0.0; 3]; layer.magnetization.len()])
        .collect();
    let gamma_e = gyromagnetic_ratio_gamma0 / MU0;

    for (bi, b) in barriers.iter().enumerate() {
        if !b.enable_stt {
            continue;
        }
        let Some(delta_phis) = barrier_delta_phi_v.get(bi) else {
            continue;
        };
        let rl_idx = b.lower_mag_layer_index;
        let fl_idx = b.upper_mag_layer_index;
        if rl_idx >= mag_layers.len() || fl_idx >= mag_layers.len() || rl_idx == fl_idx {
            continue;
        }
        let rl_view = &mag_layers[rl_idx];
        let fl_view = &mag_layers[fl_idx];

        for (fi, ((&cl_u32, &cu_u32), &area)) in b
            .lower_cell_ids
            .iter()
            .zip(b.upper_cell_ids.iter())
            .zip(b.face_areas_m2.iter())
            .enumerate()
        {
            let cl = cl_u32 as usize;
            let cu = cu_u32 as usize;
            let rl_active = cl < rl_view.magnetization.len()
                && rl_view
                    .active_mask
                    .is_none_or(|m| m.get(cl).copied().unwrap_or(false));
            let fl_active = cu < fl_view.magnetization.len()
                && fl_view
                    .active_mask
                    .is_none_or(|m| m.get(cu).copied().unwrap_or(false));
            if !rl_active || !fl_active {
                continue;
            }
            let Some(&v) = delta_phis.get(fi) else {
                break;
            };

            let tau_dl = b.torkance_dl_a1 * v + b.torkance_dl_a2 * v * v;
            let tau_fl = b.torkance_fl_b0 + b.torkance_fl_b1 * v + b.torkance_fl_b2 * v * v;
            if tau_dl == 0.0 && tau_fl == 0.0 {
                continue;
            }

            let m_rl = rl_view.magnetization[cl];
            let m_fl = fl_view.magnetization[cu];

            let ms_fl = fl_view
                .ms_field
                .and_then(|f| f.get(cu).copied())
                .unwrap_or(fl_view.ms_scalar);
            if ms_fl > 0.0 {
                let m_fl_x_m_rl = cross3(m_fl, m_rl);
                let m_fl_x_m_fl_x_m_rl = cross3(m_fl, m_fl_x_m_rl);
                let pref_fl = (gamma_e / ms_fl) * (area / fl_view.cell_volume_m3);
                for c in 0..3 {
                    t_g[fl_idx][cu][c] +=
                        pref_fl * (tau_dl * m_fl_x_m_fl_x_m_rl[c] + tau_fl * m_fl_x_m_rl[c]);
                }
            }

            if b.reaction_on_reference {
                let ms_rl = rl_view
                    .ms_field
                    .and_then(|f| f.get(cl).copied())
                    .unwrap_or(rl_view.ms_scalar);
                if ms_rl > 0.0 {
                    let m_rl_x_m_fl = cross3(m_rl, m_fl);
                    let m_rl_x_m_rl_x_m_fl = cross3(m_rl, m_rl_x_m_fl);
                    let pref_rl = (gamma_e / ms_rl) * (area / rl_view.cell_volume_m3);
                    // `+tau_fl` guarantees tau_FL^FL + tau_FL^RL == 0 since m_rl x m_fl == -(m_fl x m_rl).
                    for c in 0..3 {
                        t_g[rl_idx][cl][c] +=
                            pref_rl * (-tau_dl * m_rl_x_m_rl_x_m_fl[c] + tau_fl * m_rl_x_m_fl[c]);
                    }
                }
            }
        }
    }

    t_g
}

/// Apply the canonical single Gilbert conversion `(T_G + alpha * (m x T_G)) / (1 + alpha^2)`
/// to an unconverted Gilbert torque source `t_g` [s^-1] (`docs/physics/0960`, `1020` Eq. 130).
#[inline]
pub fn apply_single_gilbert_conversion(m: [f64; 3], t_g: [f64; 3], alpha: f64) -> [f64; 3] {
    let inv = 1.0 / (1.0 + alpha * alpha);
    let m_x_t = cross3(m, t_g);
    [
        (t_g[0] + alpha * m_x_t[0]) * inv,
        (t_g[1] + alpha * m_x_t[1]) * inv,
        (t_g[2] + alpha * m_x_t[2]) * inv,
    ]
}

#[inline]
fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn max_diff3(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] - b[0])
        .abs()
        .max((a[1] - b[1]).abs())
        .max((a[2] - b[2]).abs())
}

#[inline]
fn dot_slice(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b.iter()).map(|(&x, &y)| x * y).sum()
}

#[inline]
fn l2_norm(v: &[f64]) -> f64 {
    dot_slice(v, v).sqrt()
}
