//! Reference Rust FDM CPU Elastodynamics Engine (`fdm_cpu_reference`).
//!
//! Implements the complete single-grid and multilayer FDM CPU magnetoelastic
//! runtime:
//! - Staggered Virieux 3D + localized interface `theta_c` (`staggered_grid`),
//! - Exact 3-equation anisotropic `PlaneStress2D` Schur condensation (`staggered_grid`),
//! - Variational Schur ghost elimination on 6 faces + 12 corners with L-stable `BDF2`
//!   viscoelastic free-surface closure and Variant A -> Variant B fallback (`boundary_closure`),
//! - Full bidirectional cubic/isotropic/hexagonal traceless v2 coupling + Melcher `O(omega^2)`
//!   rotational coupling satisfying Theorem 1.1 (`staggered_grid`, `boundary_closure`),
//! - Symplectic Velocity-Verlet + FSAL-preserving Hermite multirate (`verlet_multirate`),
//! - Viscous `IMEX-z HEVI` (`beta_z = 1/2`, adaptive `alpha_z`/`alpha_kv_z`, `PC2`, `imex_z_hevi`),
//! - 3D Implicit `HHT-alpha` (`implicit_hht`),
//! - Multi-component Quasistatic PCG with exact per-component RBM projection (`quasistatic`),
//! - Displacement-form `ADE-CFS-PML`, per-object `SpongeAbl`, `AcousticDriveIR`
//!   (IDT, Thomsen laser, harmonic), and FDT Langevin thermal bath (`absorbers_and_drives`),
//! - Multilayer magnetic-to-mechanical coupling via `VolumeWeightedTransfer`.

pub mod absorbers_and_drives;
pub mod boundary_closure;
pub mod imex_z_hevi;
pub mod implicit_hht;
pub mod probes;
pub mod quasistatic;
pub mod staggered_grid;
pub mod verlet_multirate;

use fullmag_fdm_demag::{TransferBoundaryPolicy, VolumeWeightedTransfer};
use fullmag_ir::{
    FdmElastodynamicsPlanIR, FdmMechanicalLayoutIR, FdmMechanicalModeIR, FdmMultilayerPlanIR,
    FdmPlanIR,
};

use crate::{EngineError, MU0};

use self::absorbers_and_drives::{
    AcousticDriveEvaluator, AdeCfsPmlEngine, AdeCfsPmlState, PerObjectAblDamping,
    ThermalMechanicalBath,
};
use self::boundary_closure::{
    solve_boundary_ghost_closure, Bdf2SurfaceHistory, GhostClosureConfig,
};
use self::imex_z_hevi::{step_imex_z_hevi, ImexZHistory, VerticalImexOperators};
use self::implicit_hht::{step_implicit_hht, ImplicitHhtState};
use self::quasistatic::{solve_quasistatic_equilibrium, QuasistaticSolveReport};
use self::staggered_grid::{
    eval_melcher_rotational_o2, CellMagneticAnisotropy, EdgeFamily, StaggeredVirieuxGrid,
};
use self::verlet_multirate::{
    compute_explicit_cfl_s, compute_hermite_eta_u, eval_cubic_hermite_m, step_verlet_substep,
    ForceEvalScratch,
};

/// Mutable staggered mechanical state (`u`, `v`, force cache, ghost history, IMEX/HHT/PML states).
/// Supports cheap `.clone()` snapshots for transactional adaptive-step rollback.
#[derive(Debug, Clone)]
pub struct StaggeredMechanicalState {
    pub ux: Vec<f64>,
    pub uy: Vec<f64>,
    pub uz: Vec<f64>,
    pub vx: Vec<f64>,
    pub vy: Vec<f64>,
    pub vz: Vec<f64>,
    pub fx_cache: Vec<f64>,
    pub fy_cache: Vec<f64>,
    pub fz_cache: Vec<f64>,
    pub forces_valid: bool,
    pub ghost_eps: Vec<f64>,
    pub bdf2_hist: Bdf2SurfaceHistory,
    pub imex_hist: ImexZHistory,
    pub hht_state: ImplicitHhtState,
    pub pml_state: AdeCfsPmlState,
    pub step_counter: u64,
    pub last_elastic_residual_norm: f64,
}

impl StaggeredMechanicalState {
    pub fn zeros(grid: &StaggeredVirieuxGrid, pml_enabled: bool) -> Self {
        Self {
            ux: vec![0.0; grid.n_fx],
            uy: vec![0.0; grid.n_fy],
            uz: vec![0.0; grid.n_fz],
            vx: vec![0.0; grid.n_fx],
            vy: vec![0.0; grid.n_fy],
            vz: vec![0.0; grid.n_fz],
            fx_cache: vec![0.0; grid.n_fx],
            fy_cache: vec![0.0; grid.n_fy],
            fz_cache: vec![0.0; grid.n_fz],
            forces_valid: false,
            ghost_eps: vec![0.0; grid.ghost_edges.len()],
            bdf2_hist: Bdf2SurfaceHistory::zeros(grid.ghost_edges.len()),
            imex_hist: ImexZHistory::zeros(grid.n_fx, grid.n_fy, grid.n_fz),
            hht_state: ImplicitHhtState::zeros(grid.n_fx, grid.n_fy, grid.n_fz),
            pml_state: AdeCfsPmlState::zeros(grid, pml_enabled),
            step_counter: 0,
            last_elastic_residual_norm: 0.0,
        }
    }

    /// Enforce prescribed Dirichlet face values on `u` (and zero velocity on Dirichlet faces).
    pub fn enforce_dirichlet(&mut self, grid: &StaggeredVirieuxGrid) {
        for (i, info) in grid.faces_x.iter().enumerate() {
            if info.active && info.is_dirichlet {
                self.ux[i] = info.dirichlet_value;
                self.vx[i] = 0.0;
            }
        }
        for (i, info) in grid.faces_y.iter().enumerate() {
            if info.active && info.is_dirichlet {
                self.uy[i] = info.dirichlet_value;
                self.vy[i] = 0.0;
            }
        }
        if grid.layout != FdmMechanicalLayoutIR::PlaneStress2D {
            for (i, info) in grid.faces_z.iter().enumerate() {
                if info.active && info.is_dirichlet {
                    self.uz[i] = info.dirichlet_value;
                    self.vz[i] = 0.0;
                }
            }
        } else {
            self.uz.fill(0.0);
            self.vz.fill(0.0);
        }
    }
}

/// Scalar mechanical energy summary computed from the shared discrete potential `U_elim`.
#[derive(Debug, Clone, Copy, Default)]
pub struct MechanicalEnergySummary {
    pub e_el: f64,
    pub e_mel: f64,
    pub e_kin_el: f64,
    pub elastic_residual_norm: f64,
}

/// Cell-centered mechanical observables reconstructed on `mech_grid` for snapshot export.
/// Note: `eps_tensor` uses canonical **tensor shear** order `[xx, yy, zz, yz, xz, xy]` (`0700` §2.2),
/// and `sigma_tensor` uses symmetric stress `[xx, yy, zz, yz, xz, xy]` [Pa].
#[derive(Debug, Clone)]
pub struct ReconstructedCellMechanics {
    pub mech_cells: [usize; 3],
    pub mech_cell_m: [f64; 3],
    pub mech_origin_m: [f64; 3],
    pub u: Vec<[f64; 3]>,
    pub u_dot: Vec<[f64; 3]>,
    pub eps_tensor: Vec<[f64; 6]>,
    pub sigma_tensor: Vec<[f64; 6]>,
    pub eden_el: Vec<f64>,
    pub eden_mel: Vec<f64>,
    pub eden_kin_el: Vec<f64>,
    pub omega_rot: Vec<[f64; 3]>,
    pub sigma_rot: Vec<[f64; 3]>,
    pub energies: MechanicalEnergySummary,
}

/// Magnetic-to-mechanical mapping for a single-grid `FdmPlanIR`.
#[derive(Debug, Clone)]
pub struct SingleGridMagneticMapping {
    pub mag_cells: [usize; 3],
    pub mag_subgrid_offset: [usize; 3],
    pub active_mask: Option<Vec<bool>>,
    pub ani_mech: Vec<CellMagneticAnisotropy>,
}

impl SingleGridMagneticMapping {
    pub fn from_fdm_plan(
        plan: &FdmPlanIR,
        mech_grid: &StaggeredVirieuxGrid,
        mag_subgrid_offset: [u32; 3],
    ) -> Self {
        let mag_nx = plan.grid.cells[0] as usize;
        let mag_ny = plan.grid.cells[1] as usize;
        let mag_nz = plan.grid.cells[2] as usize;
        let off = [
            mag_subgrid_offset[0] as usize,
            mag_subgrid_offset[1] as usize,
            mag_subgrid_offset[2] as usize,
        ];
        let mut ani_mech = vec![CellMagneticAnisotropy::default(); mech_grid.cell_count()];

        let cubic_rot = match (
            plan.material.cubic_anisotropy_axis1,
            plan.material.cubic_anisotropy_axis2,
        ) {
            (Some(a1), Some(a2)) => CellMagneticAnisotropy::rotation_from_two_axes(a1, a2),
            _ => CellMagneticAnisotropy::identity_axes(),
        };
        let default_u = plan.material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]);
        let default_ku1 = plan.material.uniaxial_anisotropy_ku1.unwrap_or(0.0);
        let default_kc1 = plan.material.cubic_anisotropy_kc1.unwrap_or(0.0);

        for iz in 0..mag_nz {
            for iy in 0..mag_ny {
                for ix in 0..mag_nx {
                    let mag_idx = iz * mag_ny * mag_nx + iy * mag_nx + ix;
                    if plan
                        .active_mask
                        .as_ref()
                        .is_some_and(|mask| !mask.get(mag_idx).copied().unwrap_or(false))
                    {
                        continue;
                    }
                    let mx = ix + off[0];
                    let my = iy + off[1];
                    let mz = iz + off[2];
                    if mx >= mech_grid.nx || my >= mech_grid.ny || mz >= mech_grid.nz {
                        continue;
                    }
                    let c = mech_grid.cell_idx(mx, my, mz);
                    let ms = plan
                        .material
                        .ms_field
                        .as_ref()
                        .and_then(|f| f.get(mag_idx).copied())
                        .unwrap_or(plan.material.saturation_magnetisation);
                    ani_mech[c] = CellMagneticAnisotropy {
                        ms,
                        ku1: default_ku1,
                        anis_u: default_u,
                        kc1: default_kc1,
                        cubic_rot,
                    };
                }
            }
        }

        Self {
            mag_cells: [mag_nx, mag_ny, mag_nz],
            mag_subgrid_offset: off,
            active_mask: plan.active_mask.clone(),
            ani_mech,
        }
    }

    /// Map SoA magnetization `(mx, my, mz)` from the magnetic subgrid onto `mech_grid`.
    pub fn map_soa_to_mech(
        &self,
        mech_grid: &StaggeredVirieuxGrid,
        mx: &[f64],
        my: &[f64],
        mz: &[f64],
        m_mech_out: &mut Vec<[f64; 3]>,
    ) {
        m_mech_out.resize(mech_grid.cell_count(), [0.0; 3]);
        m_mech_out.fill([0.0; 3]);
        let [mnx, mny, mnz] = self.mag_cells;
        let [ox, oy, oz] = self.mag_subgrid_offset;
        for iz in 0..mnz {
            for iy in 0..mny {
                for ix in 0..mnx {
                    let mag_idx = iz * mny * mnx + iy * mnx + ix;
                    if self
                        .active_mask
                        .as_ref()
                        .is_some_and(|mask| !mask.get(mag_idx).copied().unwrap_or(false))
                    {
                        continue;
                    }
                    let gx = ix + ox;
                    let gy = iy + oy;
                    let gz = iz + oz;
                    if gx < mech_grid.nx && gy < mech_grid.ny && gz < mech_grid.nz {
                        let c = mech_grid.cell_idx(gx, gy, gz);
                        m_mech_out[c] = [mx[mag_idx], my[mag_idx], mz[mag_idx]];
                    }
                }
            }
        }
    }

    /// Map AoS magnetization `m_mag: &[[f64; 3]]` from magnetic subgrid onto `mech_grid`.
    pub fn map_aos_to_mech(
        &self,
        mech_grid: &StaggeredVirieuxGrid,
        m_mag: &[[f64; 3]],
        m_mech_out: &mut Vec<[f64; 3]>,
    ) {
        m_mech_out.resize(mech_grid.cell_count(), [0.0; 3]);
        m_mech_out.fill([0.0; 3]);
        let [mnx, mny, mnz] = self.mag_cells;
        let [ox, oy, oz] = self.mag_subgrid_offset;
        for iz in 0..mnz {
            for iy in 0..mny {
                for ix in 0..mnx {
                    let mag_idx = iz * mny * mnx + iy * mnx + ix;
                    if self
                        .active_mask
                        .as_ref()
                        .is_some_and(|mask| !mask.get(mag_idx).copied().unwrap_or(false))
                    {
                        continue;
                    }
                    let gx = ix + ox;
                    let gy = iy + oy;
                    let gz = iz + oz;
                    if gx < mech_grid.nx && gy < mech_grid.ny && gz < mech_grid.nz {
                        let c = mech_grid.cell_idx(gx, gy, gz);
                        m_mech_out[c] = m_mag[mag_idx];
                    }
                }
            }
        }
    }
}

/// Conservative multilayer magnetic-to-mechanical mapping built on `VolumeWeightedTransfer`.
#[derive(Debug, Clone)]
pub struct MultilayerMagneticMapping {
    pub layer_transfers: Vec<VolumeWeightedTransfer>,
    pub layer_active_masks: Vec<Option<Vec<bool>>>,
    pub ani_mech: Vec<CellMagneticAnisotropy>,
}

impl MultilayerMagneticMapping {
    pub fn from_multilayer_plan(
        plan: &FdmMultilayerPlanIR,
        mech_grid: &StaggeredVirieuxGrid,
    ) -> Result<Self, EngineError> {
        let mut layer_transfers = Vec::with_capacity(plan.layers.len());
        let mut layer_active_masks = Vec::with_capacity(plan.layers.len());
        let nc = mech_grid.cell_count();
        let mut ani_mech = vec![CellMagneticAnisotropy::default(); nc];
        let mut weight_sum = vec![0.0_f64; nc];

        let policy = TransferBoundaryPolicy {
            periodic_axes: [false, false, false],
        };
        let mech_cells = [mech_grid.nx, mech_grid.ny, mech_grid.nz];

        for layer in &plan.layers {
            let l_cells = [
                layer.native_grid[0] as usize,
                layer.native_grid[1] as usize,
                layer.native_grid[2] as usize,
            ];
            let transfer = VolumeWeightedTransfer::new(
                l_cells,
                layer.native_cell_size,
                layer.native_origin,
                mech_cells,
                mech_grid.cell_m,
                mech_grid.origin,
                policy,
            )
            .map_err(|e| EngineError::new(format!("multilayer mechanics transfer error: {e}")))?;

            let l_count = l_cells[0] * l_cells[1] * l_cells[2];
            let default_u = layer.material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]);
            let default_ku1 = layer.material.uniaxial_anisotropy_ku1.unwrap_or(0.0);
            let default_kc1 = layer.material.cubic_anisotropy_kc1.unwrap_or(0.0);
            let cubic_rot = match (
                layer.material.cubic_anisotropy_axis1,
                layer.material.cubic_anisotropy_axis2,
            ) {
                (Some(a1), Some(a2)) => CellMagneticAnisotropy::rotation_from_two_axes(a1, a2),
                _ => CellMagneticAnisotropy::identity_axes(),
            };

            // Push scalar properties [Ms, Ku1, Kc1] and [1, 0, 0] volume fraction onto mech_grid.
            let mut scalar_buf = vec![[0.0_f64; 3]; l_count];
            let mut ones_buf = vec![[1.0_f64, 0.0, 0.0]; l_count];
            for i in 0..l_count {
                let ms = layer
                    .material
                    .ms_field
                    .as_ref()
                    .and_then(|f| f.get(i).copied())
                    .unwrap_or(layer.material.saturation_magnetisation);
                scalar_buf[i] = [ms, default_ku1, default_kc1];
                ones_buf[i] = [1.0, 0.0, 0.0];
            }
            let pushed_scalars = transfer
                .push_m(&scalar_buf, layer.native_active_mask.as_deref())
                .map_err(|e| EngineError::new(format!("multilayer scalar transfer error: {e}")))?;
            let pushed_ones = transfer
                .push_m(&ones_buf, layer.native_active_mask.as_deref())
                .map_err(|e| EngineError::new(format!("multilayer weight transfer error: {e}")))?;

            for c in 0..nc {
                let w = pushed_ones[c][0];
                if w > 1.0e-12 {
                    ani_mech[c].ms += pushed_scalars[c][0];
                    ani_mech[c].ku1 += pushed_scalars[c][1];
                    ani_mech[c].kc1 += pushed_scalars[c][2];
                    ani_mech[c].anis_u = default_u;
                    ani_mech[c].cubic_rot = cubic_rot;
                    weight_sum[c] += w;
                }
            }

            layer_transfers.push(transfer);
            layer_active_masks.push(layer.native_active_mask.clone());
        }

        // Normalize anisotropy parameters on partially/fully covered cells.
        for c in 0..nc {
            if weight_sum[c] > 1.0e-12 {
                ani_mech[c].ms /= weight_sum[c];
                ani_mech[c].ku1 /= weight_sum[c];
                ani_mech[c].kc1 /= weight_sum[c];
            }
        }

        Ok(Self {
            layer_transfers,
            layer_active_masks,
            ani_mech,
        })
    }

    /// Push all layer magnetization fields onto `mech_grid` via `VolumeWeightedTransfer::push_m`.
    pub fn push_layers_m_to_mech(
        &self,
        layer_ms: &[&[[f64; 3]]],
        m_mech_out: &mut Vec<[f64; 3]>,
    ) -> Result<(), EngineError> {
        let nc = self.ani_mech.len();
        m_mech_out.resize(nc, [0.0; 3]);
        m_mech_out.fill([0.0; 3]);
        let mut scratch = vec![[0.0; 3]; nc];
        for (idx, transfer) in self.layer_transfers.iter().enumerate() {
            transfer
                .push_m_into(
                    layer_ms[idx],
                    self.layer_active_masks[idx].as_deref(),
                    &mut scratch,
                )
                .map_err(|e| EngineError::new(format!("multilayer push_m error: {e}")))?;
            for c in 0..nc {
                for a in 0..3 {
                    m_mech_out[c][a] += scratch[c][a];
                }
            }
        }
        // Renormalize to unit direction where covered.
        for m in m_mech_out.iter_mut() {
            let n = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt();
            if n > 1.0e-12 {
                m[0] /= n;
                m[1] /= n;
                m[2] /= n;
            }
        }
        Ok(())
    }

    /// Pull `H_mel` from `mech_grid` back to every magnetic layer via `VolumeWeightedTransfer::pull_h_adjoint`.
    pub fn pull_h_mel_to_layers(
        &self,
        h_mel_mech: &[[f64; 3]],
        layer_h_out: &mut [&mut [[f64; 3]]],
    ) -> Result<(), EngineError> {
        for (idx, transfer) in self.layer_transfers.iter().enumerate() {
            let pulled = transfer
                .pull_h_adjoint(h_mel_mech, self.layer_active_masks[idx].as_deref())
                .map_err(|e| EngineError::new(format!("multilayer pull_h_adjoint error: {e}")))?;
            for (dst, src) in layer_h_out[idx].iter_mut().zip(&pulled) {
                dst[0] += src[0];
                dst[1] += src[1];
                dst[2] += src[2];
            }
        }
        Ok(())
    }
}

/// Complete Reference Rust FDM CPU Elastodynamics Engine (`fdm_cpu_reference`).
#[derive(Debug, Clone)]
pub struct FdmCpuElastodynamicsEngine {
    pub mode: FdmMechanicalModeIR,
    pub layout: FdmMechanicalLayoutIR,
    pub grid: StaggeredVirieuxGrid,
    pub vert_ops: VerticalImexOperators,
    pub abl: PerObjectAblDamping,
    pub pml: AdeCfsPmlEngine,
    pub drives: AcousticDriveEvaluator,
    pub thermal: ThermalMechanicalBath,
    pub hht_alpha: f64,
    pub cfl_safety: f64,
    pub dt_explicit_cfl_s: f64,
    pub dt_imex_z_cfl_s: f64,
    pub mechanical_dt: Option<f64>,
    pub picard_tolerance: f64,
    pub max_picard_iterations: usize,
    pub mag_subgrid_offset: [u32; 3],
    pub scratch: ForceEvalScratch,
}

impl FdmCpuElastodynamicsEngine {
    pub fn new(
        plan: &FdmElastodynamicsPlanIR,
        periodic_axes: [bool; 3],
    ) -> Result<Self, EngineError> {
        let grid = StaggeredVirieuxGrid::build(plan, periodic_axes)?;
        let vert_ops = VerticalImexOperators::build(&grid);
        let abl = PerObjectAblDamping::build(plan, &grid);
        let pml = AdeCfsPmlEngine::build(plan, &grid);
        let drives = AcousticDriveEvaluator::build(plan, &grid)?;
        let thermal = ThermalMechanicalBath::build(plan, &grid);
        let dt_cfl_computed = compute_explicit_cfl_s(&grid, plan.cfl_safety);
        let dt_explicit_cfl_s = if plan.dt_explicit_cfl_s > 0.0 && plan.dt_explicit_cfl_s.is_finite()
        {
            plan.dt_explicit_cfl_s.min(dt_cfl_computed * 1.05)
        } else {
            dt_cfl_computed
        };
        let dt_imex_z_cfl_s = if plan.dt_imex_z_cfl_s > 0.0 && plan.dt_imex_z_cfl_s.is_finite() {
            plan.dt_imex_z_cfl_s
        } else {
            dt_explicit_cfl_s
        };

        Ok(Self {
            mode: plan.mode,
            layout: plan.layout,
            grid,
            vert_ops,
            abl,
            pml,
            drives,
            thermal,
            hht_alpha: plan.hht_alpha.clamp(-1.0 / 3.0, 0.0),
            cfl_safety: plan.cfl_safety,
            dt_explicit_cfl_s,
            dt_imex_z_cfl_s,
            mechanical_dt: plan.mechanical_dt,
            picard_tolerance: plan.picard_tolerance.unwrap_or(1.0e-12),
            max_picard_iterations: plan.max_picard_iterations.unwrap_or(50) as usize,
            mag_subgrid_offset: plan.mag_subgrid_offset,
            scratch: ForceEvalScratch::default(),
        })
    }

    pub fn initial_state(&self) -> StaggeredMechanicalState {
        let mut st = StaggeredMechanicalState::zeros(&self.grid, self.pml.enabled);
        st.enforce_dirichlet(&self.grid);
        st
    }

    /// Solve quasistatic mechanical equilibrium `K_FDM u^* = f_mel(m) + f_ext(t)` at time `t_s`.
    pub fn solve_quasistatic(
        &mut self,
        state: &mut StaggeredMechanicalState,
        m_mech: Option<&[[f64; 3]]>,
        ani_mech: Option<&[CellMagneticAnisotropy]>,
        t_s: f64,
    ) -> Result<QuasistaticSolveReport, EngineError> {
        let report = solve_quasistatic_equilibrium(
            &self.grid,
            &mut state.ux,
            &mut state.uy,
            &mut state.uz,
            &mut state.vx,
            &mut state.vy,
            &mut state.vz,
            &mut state.ghost_eps,
            &mut state.bdf2_hist,
            &mut state.pml_state,
            &mut self.scratch,
            m_mech,
            ani_mech,
            &self.drives,
            &self.pml,
            &self.thermal,
            t_s,
            self.picard_tolerance,
            self.grid.total_face_dofs() * 4 + 256,
        )?;
        state.forces_valid = false;
        state.last_elastic_residual_norm = report.rel_residual;
        Ok(report)
    }

    /// Effective mechanical substep limit for the active dynamic scheme.
    pub fn effective_substep_dt(&self) -> f64 {
        let limit = match self.mode {
            FdmMechanicalModeIR::VerletSubcycled => self.dt_explicit_cfl_s,
            FdmMechanicalModeIR::ImexZHevi => self.dt_imex_z_cfl_s,
            FdmMechanicalModeIR::ImplicitHht => self.mechanical_dt.unwrap_or(f64::INFINITY),
            FdmMechanicalModeIR::Quasistatic | FdmMechanicalModeIR::PrescribedStrain => {
                f64::INFINITY
            }
        };
        match self.mechanical_dt {
            Some(req) if req > 0.0 && req.is_finite() => {
                if self.mode == FdmMechanicalModeIR::ImplicitHht {
                    req
                } else {
                    req.min(limit)
                }
            }
            _ => limit,
        }
    }

    /// Advance the mechanical subsystem across `[t_start, t_start + dt_stage]` with linear
    /// magnetization interpolation between `m_start` and `m_end` (or quasistatic re-solve).
    #[allow(clippy::too_many_arguments)]
    pub fn advance_stage_subcycled(
        &mut self,
        state: &mut StaggeredMechanicalState,
        t_start: f64,
        dt_stage: f64,
        m_start: Option<&[[f64; 3]]>,
        m_end: Option<&[[f64; 3]]>,
        ani_mech: Option<&[CellMagneticAnisotropy]>,
    ) -> Result<(), EngineError> {
        if self.mode == FdmMechanicalModeIR::PrescribedStrain {
            return Ok(());
        }
        if self.mode == FdmMechanicalModeIR::Quasistatic {
            let m_eval = m_end.or(m_start);
            self.solve_quasistatic(state, m_eval, ani_mech, t_start + dt_stage)?;
            return Ok(());
        }
        if dt_stage <= 0.0 {
            return Ok(());
        }

        let dt_cap = self.effective_substep_dt();
        let n_sub = if dt_cap.is_finite() && dt_cap > 0.0 {
            (dt_stage / dt_cap).ceil().max(1.0) as usize
        } else {
            1usize
        };
        let dt_sub = dt_stage / (n_sub as f64);

        let mut m_buf0 = Vec::new();
        let mut m_buf1 = Vec::new();
        let interp_m = |theta: f64, out: &mut Vec<[f64; 3]>| -> bool {
            match (m_start, m_end) {
                (Some(m0), Some(m1)) => {
                    out.resize(m0.len(), [0.0; 3]);
                    for i in 0..m0.len() {
                        let x = (1.0 - theta) * m0[i][0] + theta * m1[i][0];
                        let y = (1.0 - theta) * m0[i][1] + theta * m1[i][1];
                        let z = (1.0 - theta) * m0[i][2] + theta * m1[i][2];
                        let n = (x * x + y * y + z * z).sqrt();
                        out[i] = if n > 1.0e-30 {
                            [x / n, y / n, z / n]
                        } else {
                            m0[i]
                        };
                    }
                    true
                }
                (Some(m0), None) | (None, Some(m0)) => {
                    out.resize(m0.len(), [0.0; 3]);
                    out.copy_from_slice(m0);
                    true
                }
                (None, None) => false,
            }
        };

        for k in 0..n_sub {
            let th0 = k as f64 / n_sub as f64;
            let th1 = (k + 1) as f64 / n_sub as f64;
            let has_m0 = interp_m(th0, &mut m_buf0);
            let has_m1 = interp_m(th1, &mut m_buf1);
            let m0_opt = has_m0.then_some(m_buf0.as_slice());
            let m1_opt = has_m1.then_some(m_buf1.as_slice());
            let t_sub = t_start + (k as f64) * dt_sub;
            let step_id = state.step_counter;

            match self.mode {
                FdmMechanicalModeIR::VerletSubcycled => {
                    step_verlet_substep(
                        &self.grid,
                        &mut state.ux,
                        &mut state.uy,
                        &mut state.uz,
                        &mut state.vx,
                        &mut state.vy,
                        &mut state.vz,
                        &mut state.fx_cache,
                        &mut state.fy_cache,
                        &mut state.fz_cache,
                        &mut state.forces_valid,
                        &mut state.ghost_eps,
                        &mut state.bdf2_hist,
                        &mut state.pml_state,
                        &mut self.scratch,
                        m0_opt,
                        m1_opt,
                        ani_mech,
                        &self.abl,
                        &self.pml,
                        &self.drives,
                        &self.thermal,
                        t_sub,
                        dt_sub,
                        step_id,
                    )?;
                }
                FdmMechanicalModeIR::ImexZHevi => {
                    step_imex_z_hevi(
                        &self.grid,
                        &self.vert_ops,
                        &mut state.ux,
                        &mut state.uy,
                        &mut state.uz,
                        &mut state.vx,
                        &mut state.vy,
                        &mut state.vz,
                        &mut state.imex_hist,
                        &mut state.ghost_eps,
                        &mut state.bdf2_hist,
                        &mut state.pml_state,
                        &mut self.scratch,
                        m0_opt,
                        ani_mech,
                        &self.abl,
                        &self.pml,
                        &self.drives,
                        &self.thermal,
                        t_sub,
                        dt_sub,
                        step_id,
                    )?;
                    state.forces_valid = false;
                }
                FdmMechanicalModeIR::ImplicitHht => {
                    step_implicit_hht(
                        &self.grid,
                        self.hht_alpha,
                        &mut state.ux,
                        &mut state.uy,
                        &mut state.uz,
                        &mut state.vx,
                        &mut state.vy,
                        &mut state.vz,
                        &mut state.hht_state,
                        &mut state.ghost_eps,
                        &mut state.bdf2_hist,
                        &mut state.pml_state,
                        &mut self.scratch,
                        m0_opt,
                        m1_opt,
                        ani_mech,
                        &self.abl,
                        &self.pml,
                        &self.drives,
                        &self.thermal,
                        t_sub,
                        dt_sub,
                        step_id,
                        1.0e-11,
                        self.grid.total_face_dofs() * 2 + 128,
                    )?;
                    state.forces_valid = false;
                }
                FdmMechanicalModeIR::Quasistatic | FdmMechanicalModeIR::PrescribedStrain => {}
            }
            state.step_counter = state.step_counter.saturating_add(1);
        }

        Ok(())
    }

    /// Execute the mandatory Cubic Hermite Corrector pass (`03:679-685`) from `state_pre`
    /// across `[t_start, t_start + h_n]` driven by `(m_n, h_n * dm_n, m_6, h_n * dm_6)`.
    /// Updates `state_corr` and returns the dimensionless Hermite corrector error norm `eta_u`
    /// against `state_pred`!
    #[allow(clippy::too_many_arguments)]
    pub fn advance_hermite_corrector(
        &mut self,
        state_pre: &StaggeredMechanicalState,
        state_pred: &StaggeredMechanicalState,
        state_corr: &mut StaggeredMechanicalState,
        t_start: f64,
        h_n: f64,
        m_n: &[[f64; 3]],
        h_dm_n: &[[f64; 3]],
        m_end: &[[f64; 3]],
        h_dm_end: &[[f64; 3]],
        ani_mech: Option<&[CellMagneticAnisotropy]>,
        atol_u: f64,
        rtol_u: f64,
    ) -> Result<f64, EngineError> {
        *state_corr = state_pre.clone();
        if self.mode == FdmMechanicalModeIR::Quasistatic {
            self.solve_quasistatic(state_corr, Some(m_end), ani_mech, t_start + h_n)?;
            return Ok(0.0);
        }
        if h_n <= 0.0 {
            return Ok(0.0);
        }

        let dt_cap = self.effective_substep_dt();
        let n_sub = if dt_cap.is_finite() && dt_cap > 0.0 {
            (h_n / dt_cap).ceil().max(1.0) as usize
        } else {
            1usize
        };
        let dt_sub = h_n / (n_sub as f64);
        let mut m_buf0 = vec![[0.0; 3]; m_n.len()];
        let mut m_buf1 = vec![[0.0; 3]; m_n.len()];

        for k in 0..n_sub {
            let th0 = k as f64 / n_sub as f64;
            let th1 = (k + 1) as f64 / n_sub as f64;
            eval_cubic_hermite_m(m_n, h_dm_n, m_end, h_dm_end, th0, &mut m_buf0);
            eval_cubic_hermite_m(m_n, h_dm_n, m_end, h_dm_end, th1, &mut m_buf1);
            let t_sub = t_start + (k as f64) * dt_sub;
            let step_id = state_corr.step_counter;

            match self.mode {
                FdmMechanicalModeIR::VerletSubcycled => {
                    step_verlet_substep(
                        &self.grid,
                        &mut state_corr.ux,
                        &mut state_corr.uy,
                        &mut state_corr.uz,
                        &mut state_corr.vx,
                        &mut state_corr.vy,
                        &mut state_corr.vz,
                        &mut state_corr.fx_cache,
                        &mut state_corr.fy_cache,
                        &mut state_corr.fz_cache,
                        &mut state_corr.forces_valid,
                        &mut state_corr.ghost_eps,
                        &mut state_corr.bdf2_hist,
                        &mut state_corr.pml_state,
                        &mut self.scratch,
                        Some(&m_buf0),
                        Some(&m_buf1),
                        ani_mech,
                        &self.abl,
                        &self.pml,
                        &self.drives,
                        &self.thermal,
                        t_sub,
                        dt_sub,
                        step_id,
                    )?;
                }
                FdmMechanicalModeIR::ImexZHevi => {
                    step_imex_z_hevi(
                        &self.grid,
                        &self.vert_ops,
                        &mut state_corr.ux,
                        &mut state_corr.uy,
                        &mut state_corr.uz,
                        &mut state_corr.vx,
                        &mut state_corr.vy,
                        &mut state_corr.vz,
                        &mut state_corr.imex_hist,
                        &mut state_corr.ghost_eps,
                        &mut state_corr.bdf2_hist,
                        &mut state_corr.pml_state,
                        &mut self.scratch,
                        Some(&m_buf0),
                        ani_mech,
                        &self.abl,
                        &self.pml,
                        &self.drives,
                        &self.thermal,
                        t_sub,
                        dt_sub,
                        step_id,
                    )?;
                    state_corr.forces_valid = false;
                }
                FdmMechanicalModeIR::ImplicitHht => {
                    step_implicit_hht(
                        &self.grid,
                        self.hht_alpha,
                        &mut state_corr.ux,
                        &mut state_corr.uy,
                        &mut state_corr.uz,
                        &mut state_corr.vx,
                        &mut state_corr.vy,
                        &mut state_corr.vz,
                        &mut state_corr.hht_state,
                        &mut state_corr.ghost_eps,
                        &mut state_corr.bdf2_hist,
                        &mut state_corr.pml_state,
                        &mut self.scratch,
                        Some(&m_buf0),
                        Some(&m_buf1),
                        ani_mech,
                        &self.abl,
                        &self.pml,
                        &self.drives,
                        &self.thermal,
                        t_sub,
                        dt_sub,
                        step_id,
                        1.0e-11,
                        self.grid.total_face_dofs() * 2 + 128,
                    )?;
                    state_corr.forces_valid = false;
                }
                FdmMechanicalModeIR::Quasistatic | FdmMechanicalModeIR::PrescribedStrain => {}
            }
            state_corr.step_counter = state_corr.step_counter.saturating_add(1);
        }

        let eta_u = compute_hermite_eta_u(
            &state_pre.ux,
            &state_pre.uy,
            &state_pre.uz,
            &state_pred.ux,
            &state_pred.uy,
            &state_pred.uz,
            &state_corr.ux,
            &state_corr.uy,
            &state_corr.uz,
            atol_u,
            rtol_u,
        );
        Ok(eta_u)
    }

    /// Evaluate exact magnetoelastic effective field `H_mel` on `mech_grid` and compute
    /// `(e_el, e_mel, e_kin_el)` from the shared discrete variational potential `U_elim`.
    pub fn eval_h_mel_and_energies_on_mech_grid(
        &mut self,
        state: &mut StaggeredMechanicalState,
        m_mech: &[[f64; 3]],
        ani_mech: &[CellMagneticAnisotropy],
        t_s: f64,
        h_mel_mech_out: &mut Vec<[f64; 3]>,
    ) -> Result<MechanicalEnergySummary, EngineError> {
        self.scratch.ensure_sizes(&self.grid);
        let nc = self.grid.cell_count();
        let ng = self.grid.ghost_edges.len();

        self.drives.eval_stresses_and_tractions(
            t_s,
            nc,
            ng,
            &mut self.scratch.cell_drive_stress,
            &mut self.scratch.ghost_tractions,
        );
        let cell_drv_opt = (!self.scratch.cell_drive_stress.is_empty())
            .then_some(self.scratch.cell_drive_stress.as_slice());
        let dyn_tr_opt = self
            .drives
            .has_ghost_tractions
            .then_some(&self.scratch.ghost_tractions);

        // Ensure ghost_eps is consistent with current (u, m) without mutating BDF2 history.
        if !self.grid.has_any_viscosity || state.bdf2_hist.step_count == 0 {
            let _ = solve_boundary_ghost_closure(
                &self.grid,
                &state.ux,
                &state.uy,
                &state.uz,
                Some(m_mech),
                Some(ani_mech),
                cell_drv_opt,
                dyn_tr_opt,
                None,
                true,
                false,
                GhostClosureConfig::default(),
                &mut state.ghost_eps,
            )?;
        }

        self.grid.compute_edge_kinematics(
            &state.ux,
            &state.uy,
            &state.uz,
            &state.ghost_eps,
            false,
            &mut self.scratch.edge_eps,
            &mut self.scratch.edge_omega,
        );
        self.grid.compute_cell_strains_and_rotations(
            &state.ux,
            &state.uy,
            &state.uz,
            &self.scratch.edge_eps,
            &self.scratch.edge_omega,
            &mut self.scratch.cell_e_voigt,
            &mut self.scratch.cell_omega,
        );

        let e_el = self
            .grid
            .evaluate_elastic_energy(&self.scratch.cell_e_voigt, &self.scratch.edge_eps);
        let e_mel = self.grid.compute_h_mel_on_mech_grid(
            m_mech,
            ani_mech,
            &self.scratch.cell_e_voigt,
            &self.scratch.cell_omega,
            h_mel_mech_out,
        );
        let e_kin_el = self.grid.kinetic_energy(&state.vx, &state.vy, &state.vz);

        Ok(MechanicalEnergySummary {
            e_el,
            e_mel,
            e_kin_el,
            elastic_residual_norm: state.last_elastic_residual_norm,
        })
    }

    /// Add `H_mel` directly into single-grid SoA effective field `(hx, hy, hz)` and return energies.
    #[allow(clippy::too_many_arguments)]
    pub fn add_h_mel_and_energies_soa(
        &mut self,
        state: &mut StaggeredMechanicalState,
        mapping: &SingleGridMagneticMapping,
        mx: &[f64],
        my: &[f64],
        mz: &[f64],
        t_s: f64,
        hx: &mut [f64],
        hy: &mut [f64],
        hz: &mut [f64],
    ) -> Result<MechanicalEnergySummary, EngineError> {
        let mut m_mech = Vec::new();
        mapping.map_soa_to_mech(&self.grid, mx, my, mz, &mut m_mech);
        let mut h_mel_mech = Vec::new();
        let summary = self.eval_h_mel_and_energies_on_mech_grid(
            state,
            &m_mech,
            &mapping.ani_mech,
            t_s,
            &mut h_mel_mech,
        )?;
        let [mnx, mny, mnz] = mapping.mag_cells;
        let [ox, oy, oz] = mapping.mag_subgrid_offset;
        for iz in 0..mnz {
            for iy in 0..mny {
                for ix in 0..mnx {
                    let mag_idx = iz * mny * mnx + iy * mnx + ix;
                    if mapping
                        .active_mask
                        .as_ref()
                        .is_some_and(|mask| !mask.get(mag_idx).copied().unwrap_or(false))
                    {
                        continue;
                    }
                    let gx = ix + ox;
                    let gy = iy + oy;
                    let gz = iz + oz;
                    if gx < self.grid.nx && gy < self.grid.ny && gz < self.grid.nz {
                        let c = self.grid.cell_idx(gx, gy, gz);
                        hx[mag_idx] += h_mel_mech[c][0];
                        hy[mag_idx] += h_mel_mech[c][1];
                        hz[mag_idx] += h_mel_mech[c][2];
                    }
                }
            }
        }
        Ok(summary)
    }

    /// Add `H_mel` into multilayer AoS fields via `VolumeWeightedTransfer::pull_h_adjoint` and return energies.
    pub fn add_h_mel_and_energies_multilayer(
        &mut self,
        state: &mut StaggeredMechanicalState,
        mapping: &MultilayerMagneticMapping,
        layer_ms: &[&[[f64; 3]]],
        t_s: f64,
        layer_h_out: &mut [&mut [[f64; 3]]],
    ) -> Result<MechanicalEnergySummary, EngineError> {
        let mut m_mech = Vec::new();
        mapping.push_layers_m_to_mech(layer_ms, &mut m_mech)?;
        let mut h_mel_mech = Vec::new();
        let summary = self.eval_h_mel_and_energies_on_mech_grid(
            state,
            &m_mech,
            &mapping.ani_mech,
            t_s,
            &mut h_mel_mech,
        )?;
        mapping.pull_h_mel_to_layers(&h_mel_mech, layer_h_out)?;
        Ok(summary)
    }

    /// Reconstruct all cell-centered mechanical observables on `mech_grid` for snapshot export.
    pub fn reconstruct_cell_observables(
        &mut self,
        state: &mut StaggeredMechanicalState,
        m_mech: Option<&[[f64; 3]]>,
        ani_mech: Option<&[CellMagneticAnisotropy]>,
        t_s: f64,
    ) -> Result<ReconstructedCellMechanics, EngineError> {
        self.scratch.ensure_sizes(&self.grid);
        let nc = self.grid.cell_count();
        let ng = self.grid.ghost_edges.len();
        let is_ps2d = self.layout == FdmMechanicalLayoutIR::PlaneStress2D;

        self.drives.eval_stresses_and_tractions(
            t_s,
            nc,
            ng,
            &mut self.scratch.cell_drive_stress,
            &mut self.scratch.ghost_tractions,
        );
        let cell_drv_opt = (!self.scratch.cell_drive_stress.is_empty())
            .then_some(self.scratch.cell_drive_stress.as_slice());
        let dyn_tr_opt = self
            .drives
            .has_ghost_tractions
            .then_some(&self.scratch.ghost_tractions);

        if !self.grid.has_any_viscosity || state.bdf2_hist.step_count == 0 {
            let _ = solve_boundary_ghost_closure(
                &self.grid,
                &state.ux,
                &state.uy,
                &state.uz,
                m_mech,
                ani_mech,
                cell_drv_opt,
                dyn_tr_opt,
                None,
                true,
                false,
                GhostClosureConfig::default(),
                &mut state.ghost_eps,
            )?;
        }

        self.grid.compute_edge_kinematics(
            &state.ux,
            &state.uy,
            &state.uz,
            &state.ghost_eps,
            false,
            &mut self.scratch.edge_eps,
            &mut self.scratch.edge_omega,
        );
        self.grid.compute_cell_strains_and_rotations(
            &state.ux,
            &state.uy,
            &state.uz,
            &self.scratch.edge_eps,
            &self.scratch.edge_omega,
            &mut self.scratch.cell_e_voigt,
            &mut self.scratch.cell_omega,
        );

        let u = self
            .grid
            .reconstruct_cell_vectors(&state.ux, &state.uy, &state.uz);
        let u_dot = self
            .grid
            .reconstruct_cell_vectors(&state.vx, &state.vy, &state.vz);

        // Compute cell-center mel symmetric + rotational stresses & densities.
        self.scratch.cell_mel_sym.fill([0.0; 6]);
        self.scratch.cell_mel_rot.fill([0.0; 3]);
        let mut eden_mel = vec![0.0_f64; nc];
        let mut e_mel_total = 0.0_f64;

        if let (Some(m_arr), Some(ani_arr)) = (m_mech, ani_mech) {
            for c in 0..nc {
                let Some(mat) = self.grid.cell_material(c) else {
                    continue;
                };
                if !mat.is_ferromagnet || ani_arr[c].ms <= 0.0 {
                    continue;
                }
                let e_v = self.scratch.cell_e_voigt[c];
                let (e_sym, sig_sym, _) = mat.eval_symmetric_mel(m_arr[c], e_v);
                self.scratch.cell_mel_sym[c] = sig_sym;
                let mut e_rot = 0.0;
                if mat.include_lattice_rotation && self.grid.include_lattice_rotation {
                    let (er, s_rot, _) =
                        eval_melcher_rotational_o2(m_arr[c], self.scratch.cell_omega[c], &ani_arr[c]);
                    e_rot = er;
                    self.scratch.cell_mel_rot[c] = s_rot;
                }
                eden_mel[c] = e_sym + e_rot;
                e_mel_total += self.grid.vc * (e_sym + e_rot);
            }
        }

        // Compute total stresses (elastic + mel + drive; plus viscous if velocity non-zero).
        let (cell_edot_opt, edge_edot_opt) = if self.grid.has_any_viscosity {
            let zero_g = vec![0.0; ng];
            self.grid.compute_edge_kinematics(
                &state.vx,
                &state.vy,
                &state.vz,
                &zero_g,
                true,
                &mut self.scratch.edge_edot,
                &mut self.scratch.edge_odot,
            );
            self.grid.compute_cell_strains_and_rotations(
                &state.vx,
                &state.vy,
                &state.vz,
                &self.scratch.edge_edot,
                &self.scratch.edge_odot,
                &mut self.scratch.cell_edot_voigt,
                &mut self.scratch.cell_odot,
            );
            (
                Some(self.scratch.cell_edot_voigt.as_slice()),
                Some(&self.scratch.edge_edot),
            )
        } else {
            (None, None)
        };

        self.grid.compute_stresses_from_kinematics(
            &self.scratch.cell_e_voigt,
            cell_edot_opt,
            &self.scratch.edge_eps,
            edge_edot_opt,
            &self.scratch.cell_mel_sym,
            &self.scratch.cell_mel_rot,
            cell_drv_opt,
            true,
            &mut self.scratch.cell_sigma_norm,
            &mut self.scratch.edge_sigma_sym,
            &mut self.scratch.edge_sigma_rot,
        );

        let mut eps_tensor = vec![[0.0_f64; 6]; nc];
        let mut sigma_tensor = vec![[0.0_f64; 6]; nc];
        let mut eden_el = vec![0.0_f64; nc];
        let mut eden_kin_el = vec![0.0_f64; nc];
        let omega_rot = self.scratch.cell_omega.clone();
        let sigma_rot = self.scratch.cell_mel_rot.clone();

        for iz in 0..self.grid.nz {
            for iy in 0..self.grid.ny {
                for ix in 0..self.grid.nx {
                    let c = self.grid.cell_idx(ix, iy, iz);
                    let Some(mat) = self.grid.cell_material(c) else {
                        continue;
                    };
                    let mut e_v = self.scratch.cell_e_voigt[c];
                    if is_ps2d {
                        if let Some(ps) = &mat.plane_stress {
                            let ea = [e_v[0], e_v[1], e_v[5]];
                            let p_mel = self.scratch.cell_mel_sym[c];
                            let p_drv = cell_drv_opt.map_or([0.0; 6], |d| d[c]);
                            let pb = [
                                p_mel[2] + p_drv[2] - self.grid.prescribed_stress_load[2],
                                p_mel[3] + p_drv[3] - self.grid.prescribed_stress_load[3],
                                p_mel[4] + p_drv[4] - self.grid.prescribed_stress_load[4],
                            ];
                            let eb = ps.reconstruct_eb(ea, pb);
                            e_v[2] = eb[0];
                            e_v[3] = eb[1];
                            e_v[4] = eb[2];
                        }
                    }
                    // Tensor shear order: [xx, yy, zz, yz, xz, xy] with eps_ij = 0.5 * gamma_ij!
                    eps_tensor[c] = [
                        e_v[0],
                        e_v[1],
                        e_v[2],
                        0.5 * e_v[3],
                        0.5 * e_v[4],
                        0.5 * e_v[5],
                    ];

                    let sn = self.scratch.cell_sigma_norm[c];
                    let avg_edge = |fam: EdgeFamily| -> f64 {
                        let e4 = self.grid.cell_four_edges(fam, ix, iy, iz);
                        0.25 * (self.scratch.edge_sigma_sym[fam as usize][e4[0]]
                            + self.scratch.edge_sigma_sym[fam as usize][e4[1]]
                            + self.scratch.edge_sigma_sym[fam as usize][e4[2]]
                            + self.scratch.edge_sigma_sym[fam as usize][e4[3]])
                    };
                    let (syz, sxz, sxy) = if is_ps2d {
                        (0.0, 0.0, avg_edge(EdgeFamily::Xy))
                    } else {
                        (
                            avg_edge(EdgeFamily::Yz),
                            avg_edge(EdgeFamily::Xz),
                            avg_edge(EdgeFamily::Xy),
                        )
                    };
                    sigma_tensor[c] = [sn[0], sn[1], sn[2], syz, sxz, sxy];

                    // Local elastic strain energy density 0.5 * e_v^T C e_v
                    let mut ed = 0.0;
                    for i in 0..6 {
                        let mut s = 0.0;
                        for j in 0..6 {
                            s += mat.c_lab[i][j] * e_v[j];
                        }
                        ed += e_v[i] * s;
                    }
                    eden_el[c] = 0.5 * ed;
                    let v = u_dot[c];
                    eden_kin_el[c] = 0.5 * mat.density * (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]);
                }
            }
        }

        let e_el = self
            .grid
            .evaluate_elastic_energy(&self.scratch.cell_e_voigt, &self.scratch.edge_eps);
        let e_kin_el = self.grid.kinetic_energy(&state.vx, &state.vy, &state.vz);

        Ok(ReconstructedCellMechanics {
            mech_cells: [self.grid.nx, self.grid.ny, self.grid.nz],
            mech_cell_m: self.grid.cell_m,
            mech_origin_m: self.grid.origin,
            u,
            u_dot,
            eps_tensor,
            sigma_tensor,
            eden_el,
            eden_mel,
            eden_kin_el,
            omega_rot,
            sigma_rot,
            energies: MechanicalEnergySummary {
                e_el,
                e_mel: e_mel_total,
                e_kin_el,
                elastic_residual_norm: state.last_elastic_residual_norm,
            },
        })
    }

    /// Expose `MU0` helper for downstream callers/probes.
    pub const fn mu0() -> f64 {
        MU0
    }
}
