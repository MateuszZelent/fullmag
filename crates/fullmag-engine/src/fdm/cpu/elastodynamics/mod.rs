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
pub mod lebedev4;
pub mod piezo;
pub mod probes;
pub mod quasistatic;
pub mod prescribed;
pub mod staggered_grid;
pub mod v22_mechanics;
pub mod verlet_multirate;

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
    solve_boundary_ghost_closure_with_source, Bdf2SurfaceHistory, GhostClosureConfig,
};
use self::imex_z_hevi::{step_imex_z_hevi_v21, ImexZHistory, VerticalImexOperators};
use self::implicit_hht::{step_implicit_hht_v21, ImplicitHhtState};
use self::lebedev4::{Lebedev4Grid, Lebedev4State};
use self::quasistatic::{
    solve_quasistatic_equilibrium_with_pressure_src, QuasistaticSolveReport,
};
use self::staggered_grid::{
    eval_barnett_torque, eval_melcher_rotational_o2, eval_shape_rotation_o2,
    CellMagneticAnisotropy, EdgeFamily, ElasticStiffnessMode, MechanicalMagneticSource,
    MultilayerCellOverlap, MultilayerOverlapTable, StaggeredVirieuxGrid,
};
pub use self::v22_mechanics::{FdmV22Telemetry, V22MechanicalState};
use self::verlet_multirate::{
    compute_explicit_cfl_s, compute_hermite_eta_u, compute_imex_z_cfl_s, eval_cubic_hermite_m,
    eval_cubic_hermite_m_and_dm_dt, step_verlet_substep_v21, ForceEvalScratch,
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
    /// Optional 4-subgrid Lisitsa–Vishnevskiy Lebedev mechanical state (`FdmMechanicalLayoutIR::Lebedev4Grid`).
    pub lebedev: Option<Lebedev4State>,
    pub step_counter: u64,
    pub last_elastic_residual_norm: f64,
    /// Mixed `u-p` cell-centered pressure `p_c` [Pa] for near-incompressible (`nu_eff >= 0.499`) solves.
    pub cell_pressure: Vec<f64>,
    /// True once `cell_pressure` holds a certified mixed `u-p` pressure field.
    pub cell_pressure_valid: bool,
    /// Optional magnetization time derivative `dm/dt` [s^-1] on `mech_grid` for Barnett/EdH stress.
    pub dm_dt_mech: Vec<[f64; 3]>,
    /// Track B2 (v2.2) Schoenberg interface split/slip state, Green-Lagrange ghost state, and telemetry.
    pub v22: V22MechanicalState,
    /// Cell-centered electric potential `phi_e` [V] on `mech_grid` (empty when piezo inactive).
    pub phi_e: Vec<f64>,
    /// Cell-centered electric field `E = -grad(phi_e)` [V/m] on `mech_grid`.
    pub e_field: Vec<[f64; 3]>,
    /// Cell-centered electric displacement `D = e:eps + eps^S E` [C/m^2] on `mech_grid`.
    pub d_field: Vec<[f64; 3]>,
    /// Condensed floating electrode potentials `V_elec` [V].
    pub floating_voltages: Vec<f64>,
    /// Cached electrostatic energy `0.5 * int E . eps^S . E dV` [J].
    pub last_e_elec: f64,
    /// Cached total electric enthalpy `H_piezo` [J].
    pub last_h_piezo: f64,
    /// Cached relative Gauss-law residual `||K_{phi,phi} Phi - rhs||_2 / max(||rhs||_2, 1e-30)`.
    pub last_gauss_residual_norm: f64,
    /// Cached `max |phi_e|` [V].
    pub last_max_abs_phi_e_v: f64,
}

impl StaggeredMechanicalState {
    pub fn zeros(grid: &StaggeredVirieuxGrid, pml_enabled: bool) -> Self {
        let nc = grid.cell_count();
        let (phi_e, e_field, d_field, floating_voltages) = if let Some(pz) = &grid.piezo {
            (
                vec![0.0; nc],
                vec![[0.0; 3]; nc],
                vec![[0.0; 3]; nc],
                vec![0.0; pz.n_float],
            )
        } else {
            (Vec::new(), Vec::new(), Vec::new(), Vec::new())
        };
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
            lebedev: None,
            step_counter: 0,
            last_elastic_residual_norm: 0.0,
            cell_pressure: vec![0.0; nc],
            cell_pressure_valid: false,
            dm_dt_mech: Vec::new(),
            v22: V22MechanicalState::zeros(&grid.v22, grid.ghost_edges.len()),
            phi_e,
            e_field,
            d_field,
            floating_voltages,
            last_e_elec: 0.0,
            last_h_piezo: 0.0,
            last_gauss_residual_norm: 0.0,
            last_max_abs_phi_e_v: 0.0,
        }
    }

    /// Synchronize solved piezoelectric fields and scalars from `ForceEvalScratch` into state.
    pub fn sync_piezo_from_scratch(&mut self, scratch: &ForceEvalScratch) {
        if !scratch.piezo_state.valid {
            return;
        }
        let ps = &scratch.piezo_state;
        self.phi_e.resize(ps.phi_e.len(), 0.0);
        self.phi_e.copy_from_slice(&ps.phi_e);
        self.e_field.resize(ps.e_field.len(), [0.0; 3]);
        self.e_field.copy_from_slice(&ps.e_field);
        self.d_field.resize(ps.d_field.len(), [0.0; 3]);
        self.d_field.copy_from_slice(&ps.d_field);
        self.floating_voltages.resize(ps.floating_voltages.len(), 0.0);
        self.floating_voltages.copy_from_slice(&ps.floating_voltages);
        self.last_e_elec = ps.e_elec_j;
        self.last_gauss_residual_norm = ps.gauss_residual_norm;
        self.last_max_abs_phi_e_v = ps.max_abs_phi_e_v;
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
    pub e_elec: f64,
    pub h_piezo: f64,
    pub gauss_residual_norm: f64,
    pub max_abs_phi_e_v: f64,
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
    /// Cell-centered lattice angular velocity `Omega = 0.5 * curl(v)` [rad/s].
    pub omega_lat_dot: Vec<[f64; 3]>,
    /// Cell-centered reciprocal Einstein–de Haas antisymmetric stress `[yz, xz, xy]` [Pa].
    pub sigma_edh: Vec<[f64; 3]>,
    /// Cell-centered pressure `p_c` [Pa] (mixed `u-p` pressure DOF when incompressible, else `-tr(sigma)/3`).
    pub pressure: Vec<f64>,
    /// v2.2 Green-Lagrange strain in engineering Voigt `[E11, E22, E33, 2E23, 2E13, 2E12]`.
    pub gl_strain_voigt: Vec<[f64; 6]>,
    /// v2.2 Second Piola-Kirchhoff stress in Voigt `[S11, S22, S33, S23, S13, S12]` [Pa].
    pub pk2_stress_voigt: Vec<[f64; 6]>,
    /// v2.2 First Piola-Kirchhoff stress in row-major 3x3 `[P11,P12,P13,P21,P22,P23,P31,P32,P33]` [Pa].
    pub pk1_stress_9: Vec<[f64; 9]>,
    /// Cell-centered quasi-electrostatic potential `phi_e` [V] (Track B1 / Gate G12).
    pub phi_e: Vec<f64>,
    /// Cell-centered electric field `E = -grad(phi_e)` [V/m].
    pub e_field: Vec<[f64; 3]>,
    /// Cell-centered electric displacement `D = e:eps + eps^S E` [C/m^2].
    pub d_field: Vec<[f64; 3]>,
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

/// Exact volume-weighted variational multilayer magnetic-to-mechanical mapping.
/// Stores exact per-cell sparse `(layer, native_idx, overlap_vol)` overlaps and per-layer
/// anisotropy/Ms tables so partial-fill (`0 < f_c <= 1`) and overlapping heterogeneous layers
/// preserve machine-precision discrete adjointness (`< 1e-12`) without unit renormalization
/// or anisotropy overwriting, on both open and periodic axes!
#[derive(Debug, Clone)]
pub struct MultilayerMagneticMapping {
    pub table: MultilayerOverlapTable,
    pub layer_active_masks: Vec<Option<Vec<bool>>>,
    pub layer_cells: Vec<[usize; 3]>,
}

impl MultilayerMagneticMapping {
    pub fn from_overlap_table(table: MultilayerOverlapTable, layer_cells: Vec<[usize; 3]>) -> Self {
        let n_layers = layer_cells.len();
        Self {
            table,
            layer_active_masks: vec![None; n_layers],
            layer_cells,
        }
    }

    pub fn from_multilayer_plan(
        plan: &FdmMultilayerPlanIR,
        mech_grid: &StaggeredVirieuxGrid,
    ) -> Result<Self, EngineError> {
        let nc = mech_grid.cell_count();
        let mech_cells = [mech_grid.nx, mech_grid.ny, mech_grid.nz];
        let periodic = mech_grid.periodic;

        let mut cell_overlaps: Vec<Vec<MultilayerCellOverlap>> = vec![Vec::new(); nc];
        let mut layer_anis: Vec<Vec<CellMagneticAnisotropy>> = Vec::with_capacity(plan.layers.len());
        let mut layer_native_volumes: Vec<f64> = Vec::with_capacity(plan.layers.len());
        let mut layer_active_masks: Vec<Option<Vec<bool>>> = Vec::with_capacity(plan.layers.len());
        let mut layer_cells: Vec<[usize; 3]> = Vec::with_capacity(plan.layers.len());

        let interval_overlap = |a_lo: f64, a_hi: f64, b_lo: f64, b_hi: f64| -> f64 {
            (a_hi.min(b_hi) - a_lo.max(b_lo)).max(0.0)
        };

        for (layer_idx, layer) in plan.layers.iter().enumerate() {
            let l_cells = [
                layer.native_grid[0] as usize,
                layer.native_grid[1] as usize,
                layer.native_grid[2] as usize,
            ];
            if l_cells.contains(&0) {
                return Err(EngineError::new("multilayer native grid must be non-empty"));
            }
            let l_count = l_cells[0] * l_cells[1] * l_cells[2];
            let v_nat =
                layer.native_cell_size[0] * layer.native_cell_size[1] * layer.native_cell_size[2];
            if !v_nat.is_finite() || v_nat <= 0.0 {
                return Err(EngineError::new("multilayer native cell volume must be positive"));
            }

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

            let mut anis = Vec::with_capacity(l_count);
            for i in 0..l_count {
                let active = layer
                    .native_active_mask
                    .as_ref()
                    .is_none_or(|mask| mask.get(i).copied().unwrap_or(false));
                let ms = if active {
                    layer
                        .material
                        .ms_field
                        .as_ref()
                        .and_then(|f| f.get(i).copied())
                        .unwrap_or(layer.material.saturation_magnetisation)
                } else {
                    0.0
                };
                anis.push(CellMagneticAnisotropy {
                    ms,
                    ku1: default_ku1,
                    anis_u: default_u,
                    kc1: default_kc1,
                    cubic_rot,
                });
            }

            // Tabulate exact 1-D overlaps per axis (with periodic wrapping if axis is periodic).
            let axis_overlaps = |axis: usize| -> Vec<Vec<(usize, f64)>> {
                let domain_len = mech_cells[axis] as f64 * mech_grid.cell_m[axis];
                let shifts: &[f64] = if periodic[axis] {
                    &[-domain_len, 0.0, domain_len]
                } else {
                    &[0.0]
                };
                (0..mech_cells[axis])
                    .map(|s| {
                        let s_lo = mech_grid.origin[axis] + s as f64 * mech_grid.cell_m[axis];
                        let s_hi = s_lo + mech_grid.cell_m[axis];
                        (0..l_cells[axis])
                            .filter_map(|n| {
                                let n_lo = layer.native_origin[axis]
                                    + n as f64 * layer.native_cell_size[axis];
                                let n_hi = n_lo + layer.native_cell_size[axis];
                                let mut ov = 0.0_f64;
                                for &sh in shifts {
                                    ov += interval_overlap(s_lo, s_hi, n_lo + sh, n_hi + sh);
                                }
                                (ov > 1.0e-30 * mech_grid.cell_m[axis]).then_some((n, ov))
                            })
                            .collect()
                    })
                    .collect()
            };
            let [x_ov, y_ov, z_ov] = [axis_overlaps(0), axis_overlaps(1), axis_overlaps(2)];

            for sz in 0..mech_cells[2] {
                for sy in 0..mech_cells[1] {
                    for sx in 0..mech_cells[0] {
                        let c = mech_grid.cell_idx(sx, sy, sz);
                        if mech_grid.material_id_mask[c] == 0 {
                            continue;
                        }
                        for &(nz, oz) in &z_ov[sz] {
                            for &(ny, oy) in &y_ov[sy] {
                                for &(nx, ox) in &x_ov[sx] {
                                    let ov_vol = ox * oy * oz;
                                    if ov_vol <= 0.0 {
                                        continue;
                                    }
                                    let native_idx =
                                        nz * l_cells[1] * l_cells[0] + ny * l_cells[0] + nx;
                                    if anis[native_idx].ms <= 0.0 {
                                        continue;
                                    }
                                    cell_overlaps[c].push(MultilayerCellOverlap {
                                        layer: layer_idx,
                                        native_idx,
                                        overlap_vol: ov_vol,
                                    });
                                }
                            }
                        }
                    }
                }
            }

            layer_anis.push(anis);
            layer_native_volumes.push(v_nat);
            layer_active_masks.push(layer.native_active_mask.clone());
            layer_cells.push(l_cells);
        }

        Ok(Self {
            table: MultilayerOverlapTable {
                cell_overlaps,
                layer_anis,
                layer_native_volumes,
            },
            layer_active_masks,
            layer_cells,
        })
    }
}

/// Complete Reference Rust FDM CPU Elastodynamics Engine (`fdm_cpu_reference`).
#[derive(Debug, Clone)]
pub struct FdmCpuElastodynamicsEngine {
    pub mode: FdmMechanicalModeIR,
    pub layout: FdmMechanicalLayoutIR,
    pub grid: StaggeredVirieuxGrid,
    /// Active 4-subgrid Lisitsa–Vishnevskiy grid when `layout == FdmMechanicalLayoutIR::Lebedev4Grid`.
    pub lebedev: Option<Lebedev4Grid>,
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
        // Both native binders also construct this reference topology. The
        // nonlinear/slip force operators omit the Gauss solve on all lanes.
        if plan.mode == FdmMechanicalModeIR::Quasistatic
            && plan.has_piezoelectricity
            && (plan.kinematics == fullmag_ir::ElasticKinematicsIR::GreenLagrange
                || !plan.mechanical_interfaces.is_empty())
        {
            return Err(EngineError::new(
                "fdm_quasistatic_piezo_v22_unsupported: FDM quasistatic piezoelectricity requires small strain without slip interfaces",
            ));
        }
        let grid = StaggeredVirieuxGrid::build(plan, periodic_axes)?;
        let vert_ops = VerticalImexOperators::build(&grid);
        let abl = PerObjectAblDamping::build(plan, &grid)?;
        let pml = AdeCfsPmlEngine::build(plan, &grid)?;
        let drives = AcousticDriveEvaluator::build(plan, &grid)?;
        let thermal = ThermalMechanicalBath::build(plan, &grid);
        if !matches!(plan.mode, FdmMechanicalModeIR::PrescribedStrain | FdmMechanicalModeIR::Quasistatic)
            && plan.layout != FdmMechanicalLayoutIR::Lebedev4Grid {
            thermal.check_staggered_stress_covariance(&grid)?;
        }
        let lebedev = if plan.layout == FdmMechanicalLayoutIR::Lebedev4Grid {
            if matches!(
                plan.mode,
                FdmMechanicalModeIR::ImexZHevi | FdmMechanicalModeIR::ImplicitHht
            ) {
                return Err(EngineError::new(format!(
                    "Lebedev4Grid currently supports VerletSubcycled, Quasistatic, and PrescribedStrain modes (got {:?})",
                    plan.mode
                )));
            }
            if pml.enabled {
                return Err(EngineError::new(
                    "Lebedev4Grid does not yet support AdeCfsPml absorbing boundaries",
                ));
            }
            if abl.has_any {
                return Err(EngineError::new(
                    "Lebedev4Grid does not yet support SpongeAbl absorbing layers",
                ));
            }
            if thermal.enabled {
                return Err(EngineError::new(
                    "Lebedev4Grid does not yet support thermal mechanical Langevin bath",
                ));
            }
            if drives.has_face_forces || drives.has_ghost_tractions {
                return Err(EngineError::new(
                    "Lebedev4Grid does not yet support surface-traction acoustic drives",
                ));
            }
            if grid.piezo.is_some() {
                return Err(EngineError::new(
                    "Lebedev4Grid does not yet support coupled piezoelectricity",
                ));
            }
            Some(Lebedev4Grid::build(plan, &grid)?)
        } else {
            None
        };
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
            compute_imex_z_cfl_s(&grid, plan.cfl_safety)
        };

        Ok(Self {
            mode: plan.mode,
            layout: plan.layout,
            grid,
            lebedev,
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
        if let Some(leb) = &self.lebedev {
            let mut ls = Lebedev4State::zeros(leb);
            ls.enforce_dirichlet(leb);
            st.lebedev = Some(ls);
        }
        st
    }

    /// Configure uniform magnetic `(gamma0 [m/(A*s)], alpha_llg)` across all ferromagnetic materials
    /// for v2.1 Barnett / Einstein–de Haas coupling.
    pub fn set_barnett_magnetic_params(&mut self, gamma0_m_a_s: f64, alpha_llg: f64) {
        if !gamma0_m_a_s.is_finite() || gamma0_m_a_s <= 0.0 || !alpha_llg.is_finite() || alpha_llg < 0.0 {
            return;
        }
        for mat in &mut self.grid.materials {
            if mat.is_ferromagnet {
                mat.barnett_gamma0 = gamma0_m_a_s;
                mat.barnett_alpha = alpha_llg;
            }
        }
    }

    /// Configure per-material magnetic `(gamma0, alpha_llg)` slices (indexed by `0..materials.len()`)
    /// for v2.1 Barnett / Einstein–de Haas coupling.
    pub fn set_barnett_material_params(&mut self, mat_gamma0: &[f64], mat_alpha: &[f64]) {
        for (idx, mat) in self.grid.materials.iter_mut().enumerate() {
            if let Some(&g) = mat_gamma0.get(idx) {
                if g.is_finite() && g > 0.0 {
                    mat.barnett_gamma0 = g;
                }
            }
            if let Some(&a) = mat_alpha.get(idx) {
                if a.is_finite() && a >= 0.0 {
                    mat.barnett_alpha = a;
                }
            }
        }
    }

    /// True if any ferromagnetic material has v2.1 Barnett / Einstein–de Haas coupling enabled.
    #[inline]
    pub fn has_any_barnett(&self) -> bool {
        self.grid.has_any_barnett
    }

    /// True if any ferromagnetic material has v2.1 Nanson surface-tilt shape-rotation coupling enabled.
    #[inline]
    pub fn has_any_shape_rotation(&self) -> bool {
        self.grid.has_any_shape_rotation
    }

    /// True if coupled piezoelectricity (Track B1 / Gate G12) is active on this mechanical grid.
    #[inline]
    pub fn has_piezoelectricity(&self) -> bool {
        self.grid.piezo.is_some()
    }

    /// Total electric potential DOFs (active piezoelectric cells + floating electrode DOFs).
    #[inline]
    pub fn piezo_potential_dofs(&self) -> u64 {
        self.grid.piezo.as_ref().map_or(0, |p| p.n_dof as u64)
    }

    /// Number of condensed floating electrode DOFs.
    #[inline]
    pub fn piezo_floating_electrode_dofs(&self) -> u64 {
        self.grid.piezo.as_ref().map_or(0, |p| p.n_float as u64)
    }

    /// Store (or clear) the current `dm/dt` [s^-1] field on `mech_grid` inside `state` for EdH stress.
    pub fn set_dm_dt_mech(state: &mut StaggeredMechanicalState, dm_dt_mech: Option<&[[f64; 3]]>) {
        if let Some(arr) = dm_dt_mech {
            state.dm_dt_mech.resize(arr.len(), [0.0; 3]);
            state.dm_dt_mech.copy_from_slice(arr);
        } else {
            state.dm_dt_mech.clear();
        }
    }

    /// Compute cell-centered local lattice angular velocity `Omega = 0.5 * curl(v)` [rad/s] on `mech_grid`.
    pub fn compute_cell_omega_lat(&self, state: &StaggeredMechanicalState) -> Vec<[f64; 3]> {
        let mut out = Vec::new();
        self.grid
            .compute_cell_omega_lat(&state.vx, &state.vy, &state.vz, None, &mut out);
        out
    }

    /// Add inertial lab-frame explicit LL-form direct Barnett torque `tau_Barnett(m, Omega)` [s^-1]
    /// onto magnetic-grid RHS `rhs_mag` (zero in Quasistatic/PrescribedStrain or when `alpha == 0`).
    pub fn add_barnett_direct_torque_mag(
        &self,
        state: &StaggeredMechanicalState,
        mapping: &SingleGridMagneticMapping,
        m_mag: &[[f64; 3]],
        alpha_at: impl Fn(usize) -> f64,
        rhs_mag: &mut [[f64; 3]],
    ) {
        if !self.grid.has_any_barnett
            || matches!(
                self.mode,
                FdmMechanicalModeIR::Quasistatic | FdmMechanicalModeIR::PrescribedStrain
            )
        {
            return;
        }
        let omega_mech = self.compute_cell_omega_lat(state);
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
                    if gx >= self.grid.nx || gy >= self.grid.ny || gz >= self.grid.nz {
                        continue;
                    }
                    let c = self.grid.cell_idx(gx, gy, gz);
                    let Some(mat) = self.grid.cell_material(c) else {
                        continue;
                    };
                    if !mat.is_ferromagnet || !mat.include_barnett_gyromagnetic {
                        continue;
                    }
                    let alpha = alpha_at(mag_idx);
                    if alpha > 0.0 {
                        let tau = eval_barnett_torque(m_mag[mag_idx], omega_mech[c], alpha);
                        rhs_mag[mag_idx][0] += tau[0];
                        rhs_mag[mag_idx][1] += tau[1];
                        rhs_mag[mag_idx][2] += tau[2];
                    }
                }
            }
        }
    }

    /// Add inertial lab-frame direct Barnett torque onto native multilayer RHS slices.
    pub fn add_barnett_direct_torque_multilayer(
        &self,
        state: &StaggeredMechanicalState,
        mapping: &MultilayerMagneticMapping,
        layer_ms: &[&[[f64; 3]]],
        layer_alphas: &[f64],
        layer_rhs: &mut [&mut [[f64; 3]]],
    ) {
        if !self.grid.has_any_barnett
            || matches!(
                self.mode,
                FdmMechanicalModeIR::Quasistatic | FdmMechanicalModeIR::PrescribedStrain
            )
        {
            return;
        }
        let omega_mech = self.compute_cell_omega_lat(state);
        let n_layers = layer_ms.len();
        let mut omega_acc: Vec<Vec<[f64; 3]>> = (0..n_layers)
            .map(|l| vec![[0.0; 3]; layer_ms[l].len()])
            .collect();
        let mut w_acc: Vec<Vec<f64>> = (0..n_layers)
            .map(|l| vec![0.0; layer_ms[l].len()])
            .collect();
        for c in 0..self.grid.cell_count() {
            let Some(mat) = self.grid.cell_material(c) else {
                continue;
            };
            if !mat.is_ferromagnet || !mat.include_barnett_gyromagnetic {
                continue;
            }
            let om = omega_mech[c];
            for ov in &mapping.table.cell_overlaps[c] {
                let w = ov.overlap_vol;
                w_acc[ov.layer][ov.native_idx] += w;
                omega_acc[ov.layer][ov.native_idx][0] += w * om[0];
                omega_acc[ov.layer][ov.native_idx][1] += w * om[1];
                omega_acc[ov.layer][ov.native_idx][2] += w * om[2];
            }
        }
        for l in 0..n_layers {
            let alpha = layer_alphas.get(l).copied().unwrap_or(0.0);
            if alpha <= 0.0 {
                continue;
            }
            for i in 0..layer_ms[l].len() {
                let w = w_acc[l][i];
                if w <= 0.0 {
                    continue;
                }
                let om = [
                    omega_acc[l][i][0] / w,
                    omega_acc[l][i][1] / w,
                    omega_acc[l][i][2] / w,
                ];
                let tau = eval_barnett_torque(layer_ms[l][i], om, alpha);
                layer_rhs[l][i][0] += tau[0];
                layer_rhs[l][i][1] += tau[1];
                layer_rhs[l][i][2] += tau[2];
            }
        }
    }

    /// Evaluate the explicit LL-form inertial lab-frame direct Barnett torque [s^-1]:
    /// `tau_Barnett(m, Omega) = (alpha * m x (m x Omega) - alpha^2 * (m x Omega)) / (1 + alpha^2)`.
    #[inline]
    pub fn eval_barnett_torque(m: [f64; 3], omega_lat: [f64; 3], alpha: f64) -> [f64; 3] {
        eval_barnett_torque(m, omega_lat, alpha)
    }

    /// Return Track B2 (v2.2) Schoenberg & Green-Lagrange mechanics telemetry.
    pub fn v22_telemetry(&self, state: &StaggeredMechanicalState) -> FdmV22Telemetry {
        v22_mechanics::get_v22_telemetry(&self.grid, state)
    }

    /// Solve quasistatic mechanical equilibrium `K_FDM u^* = f_mel(m) + f_ext(t)` at time `t_s`.
    pub fn solve_quasistatic(
        &mut self,
        state: &mut StaggeredMechanicalState,
        m_mech: Option<&[[f64; 3]]>,
        ani_mech: Option<&[CellMagneticAnisotropy]>,
        t_s: f64,
    ) -> Result<QuasistaticSolveReport, EngineError> {
        if self.grid.v22.has_v22 {
            return v22_mechanics::solve_v22_quasistatic(
                &self.grid,
                state,
                MechanicalMagneticSource::from_option(m_mech, ani_mech),
                &self.drives,
                t_s,
                self.picard_tolerance,
                &mut self.scratch,
            );
        }
        if let Some(leb) = &self.lebedev {
            let nc = self.grid.cell_count();
            let ng = self.grid.ghost_edges.len();
            self.drives.eval_stresses_and_tractions(
                t_s,
                nc,
                ng,
                &mut self.scratch.cell_drive_stress,
                &mut self.scratch.ghost_tractions,
            )?;
            let drv = (!self.scratch.cell_drive_stress.is_empty())
                .then_some(self.scratch.cell_drive_stress.as_slice());
            let ls = state.lebedev.get_or_insert_with(|| Lebedev4State::zeros(leb));
            let rel = leb.solve_quasistatic(
                ls,
                m_mech,
                ani_mech,
                drv,
                self.picard_tolerance,
                self.grid.total_face_dofs() * 8 + 512,
            )?;
            state.forces_valid = false;
            state.last_elastic_residual_norm = rel;
            return Ok(QuasistaticSolveReport {
                iterations: 0,
                rel_residual: rel,
                abs_residual: rel,
                rhs_norm: 1.0,
                rbm_nullspace_dim: 0,
                pin_dofs: Vec::new(),
            });
        }
        let report = solve_quasistatic_equilibrium_with_pressure_src(
            &self.grid,
            &mut state.ux,
            &mut state.uy,
            &mut state.uz,
            &mut state.vx,
            &mut state.vy,
            &mut state.vz,
            &mut state.cell_pressure,
            &mut state.cell_pressure_valid,
            &mut state.ghost_eps,
            &mut state.bdf2_hist,
            &mut state.pml_state,
            &mut self.scratch,
            MechanicalMagneticSource::from_option(m_mech, ani_mech),
            &self.drives,
            &self.pml,
            &self.thermal,
            t_s,
            self.picard_tolerance,
            self.grid.total_face_dofs() * 4 + 256,
        )?;
        state.forces_valid = false;
        state.last_elastic_residual_norm = report.rel_residual;
        state.sync_piezo_from_scratch(&self.scratch);
        Ok(report)
    }

    /// Solve quasistatic mechanical equilibrium for exact variational multilayer coupling.
    pub fn solve_quasistatic_multilayer(
        &mut self,
        state: &mut StaggeredMechanicalState,
        mapping: &MultilayerMagneticMapping,
        layer_ms: &[&[[f64; 3]]],
        t_s: f64,
    ) -> Result<QuasistaticSolveReport, EngineError> {
        if self.lebedev.is_some() {
            return Err(EngineError::new(
                "Lebedev4Grid is not supported on multilayer grids yet",
            ));
        }
        if self.grid.v22.has_v22 {
            return v22_mechanics::solve_v22_quasistatic(
                &self.grid,
                state,
                MechanicalMagneticSource::Multilayer {
                    table: &mapping.table,
                    layer_ms,
                },
                &self.drives,
                t_s,
                self.picard_tolerance,
                &mut self.scratch,
            );
        }
        let report = solve_quasistatic_equilibrium_with_pressure_src(
            &self.grid,
            &mut state.ux,
            &mut state.uy,
            &mut state.uz,
            &mut state.vx,
            &mut state.vy,
            &mut state.vz,
            &mut state.cell_pressure,
            &mut state.cell_pressure_valid,
            &mut state.ghost_eps,
            &mut state.bdf2_hist,
            &mut state.pml_state,
            &mut self.scratch,
            MechanicalMagneticSource::Multilayer {
                table: &mapping.table,
                layer_ms,
            },
            &self.drives,
            &self.pml,
            &self.thermal,
            t_s,
            self.picard_tolerance,
            self.grid.total_face_dofs() * 4 + 256,
        )?;
        state.forces_valid = false;
        state.last_elastic_residual_norm = report.rel_residual;
        state.sync_piezo_from_scratch(&self.scratch);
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

            if let Some(leb) = &self.lebedev {
                let nc = self.grid.cell_count();
                let ng = self.grid.ghost_edges.len();
                let mut drv0 = Vec::new();
                let mut drv1 = Vec::new();
                self.drives.eval_stresses_and_tractions(
                    t_sub,
                    nc,
                    ng,
                    &mut drv0,
                    &mut self.scratch.ghost_tractions,
                )?;
                self.drives.eval_stresses_and_tractions(
                    t_sub + dt_sub,
                    nc,
                    ng,
                    &mut drv1,
                    &mut self.scratch.ghost_tractions,
                )?;
                let ls = state.lebedev.get_or_insert_with(|| Lebedev4State::zeros(leb));
                leb.step_verlet_substep(
                    ls,
                    m0_opt,
                    m1_opt,
                    ani_mech,
                    (!drv0.is_empty()).then_some(drv0.as_slice()),
                    (!drv1.is_empty()).then_some(drv1.as_slice()),
                    dt_sub,
                );
                state.step_counter = state.step_counter.saturating_add(1);
                continue;
            }

            let src0 = MechanicalMagneticSource::from_option(m0_opt, ani_mech);
            let src1 = MechanicalMagneticSource::from_option(m1_opt, ani_mech);

            let nc = self.grid.cell_count();
            let mut dm_fd0: Vec<[f64; 3]> = Vec::new();
            let mut dm_fd1: Vec<[f64; 3]> = Vec::new();
            let (dm0_opt, dm1_opt): (Option<&[[f64; 3]]>, Option<&[[f64; 3]]>) =
                if self.grid.has_any_barnett {
                    if state.dm_dt_mech.len() == nc {
                        (
                            Some(state.dm_dt_mech.as_slice()),
                            Some(state.dm_dt_mech.as_slice()),
                        )
                    } else if has_m0 && has_m1 && dt_sub > 0.0 && m_buf0.len() == nc {
                        dm_fd0.resize(nc, [0.0; 3]);
                        dm_fd1.resize(nc, [0.0; 3]);
                        let inv_dt = 1.0 / dt_sub;
                        for c in 0..nc {
                            let d = [
                                (m_buf1[c][0] - m_buf0[c][0]) * inv_dt,
                                (m_buf1[c][1] - m_buf0[c][1]) * inv_dt,
                                (m_buf1[c][2] - m_buf0[c][2]) * inv_dt,
                            ];
                            let d0 = m_buf0[c][0] * d[0] + m_buf0[c][1] * d[1] + m_buf0[c][2] * d[2];
                            let d1 = m_buf1[c][0] * d[0] + m_buf1[c][1] * d[1] + m_buf1[c][2] * d[2];
                            dm_fd0[c] = [
                                d[0] - d0 * m_buf0[c][0],
                                d[1] - d0 * m_buf0[c][1],
                                d[2] - d0 * m_buf0[c][2],
                            ];
                            dm_fd1[c] = [
                                d[0] - d1 * m_buf1[c][0],
                                d[1] - d1 * m_buf1[c][1],
                                d[2] - d1 * m_buf1[c][2],
                            ];
                        }
                        (Some(dm_fd0.as_slice()), Some(dm_fd1.as_slice()))
                    } else {
                        (None, None)
                    }
                } else {
                    (None, None)
                };

            match self.mode {
                FdmMechanicalModeIR::VerletSubcycled => {
                    if self.grid.v22.has_v22 {
                        v22_mechanics::step_v22_verlet_substep(
                            &self.grid,
                            state,
                            src0,
                            src1,
                            &self.abl,
                            &self.pml,
                            &self.drives,
                            &self.thermal,
                            t_sub,
                            dt_sub,
                            step_id,
                            &mut self.scratch,
                        )?;
                    } else {
                        step_verlet_substep_v21(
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
                            src0,
                            src1,
                            dm0_opt,
                            dm1_opt,
                            &self.abl,
                            &self.pml,
                            &self.drives,
                            &self.thermal,
                            t_sub,
                            dt_sub,
                            step_id,
                        )?;
                    }
                }
                FdmMechanicalModeIR::ImexZHevi => {
                    if self.grid.v22.has_v22 {
                        v22_mechanics::step_v22_implicit_hht(
                            &self.grid,
                            self.hht_alpha,
                            state,
                            src0,
                            src1,
                            &self.abl,
                            &self.drives,
                            t_sub,
                            dt_sub,
                            &mut self.scratch,
                        )?;
                    } else {
                        step_imex_z_hevi_v21(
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
                            src0,
                            src1,
                            dm0_opt,
                            dm1_opt,
                            &self.abl,
                            &self.pml,
                            &self.drives,
                            &self.thermal,
                            t_sub,
                            dt_sub,
                            step_id,
                        )?;
                    }
                    state.forces_valid = false;
                }
                FdmMechanicalModeIR::ImplicitHht => {
                    if self.grid.v22.has_v22 {
                        v22_mechanics::step_v22_implicit_hht(
                            &self.grid,
                            self.hht_alpha,
                            state,
                            src0,
                            src1,
                            &self.abl,
                            &self.drives,
                            t_sub,
                            dt_sub,
                            &mut self.scratch,
                        )?;
                    } else {
                        step_implicit_hht_v21(
                            &self.grid,
                            self.hht_alpha,
                            &mut state.ux,
                            &mut state.uy,
                            &mut state.uz,
                            &mut state.vx,
                            &mut state.vy,
                            &mut state.vz,
                            &mut state.hht_state,
                            &mut state.cell_pressure,
                            &mut state.cell_pressure_valid,
                            &mut state.ghost_eps,
                            &mut state.bdf2_hist,
                            &mut state.pml_state,
                            &mut self.scratch,
                            src0,
                            src1,
                            dm0_opt,
                            dm1_opt,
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
                    }
                    state.forces_valid = false;
                }
                FdmMechanicalModeIR::Quasistatic | FdmMechanicalModeIR::PrescribedStrain => {}
            }
            state.step_counter = state.step_counter.saturating_add(1);
        }

        state.sync_piezo_from_scratch(&self.scratch);
        Ok(())
    }

    /// Advance the mechanical subsystem across `[t_start, t_start + dt_stage]` driven by exact
    /// variational multilayer magnetization interpolation between `layer_ms_start` and `layer_ms_end`.
    #[allow(clippy::too_many_arguments)]
    pub fn advance_stage_subcycled_multilayer(
        &mut self,
        state: &mut StaggeredMechanicalState,
        mapping: &MultilayerMagneticMapping,
        t_start: f64,
        dt_stage: f64,
        layer_ms_start: &[&[[f64; 3]]],
        layer_ms_end: &[&[[f64; 3]]],
    ) -> Result<(), EngineError> {
        if self.lebedev.is_some() {
            return Err(EngineError::new(
                "Lebedev4Grid is not supported on multilayer grids yet",
            ));
        }
        if self.mode == FdmMechanicalModeIR::PrescribedStrain {
            return Ok(());
        }
        if self.mode == FdmMechanicalModeIR::Quasistatic {
            self.solve_quasistatic_multilayer(state, mapping, layer_ms_end, t_start + dt_stage)?;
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

        let n_layers = layer_ms_start.len();
        let mut buf0: Vec<Vec<[f64; 3]>> = (0..n_layers)
            .map(|l| vec![[0.0; 3]; layer_ms_start[l].len()])
            .collect();
        let mut buf1: Vec<Vec<[f64; 3]>> = (0..n_layers)
            .map(|l| vec![[0.0; 3]; layer_ms_start[l].len()])
            .collect();

        let interp_layers = |theta: f64, out: &mut [Vec<[f64; 3]>]| {
            for l in 0..n_layers {
                let m0 = layer_ms_start[l];
                let m1 = layer_ms_end[l];
                for i in 0..m0.len() {
                    let x = (1.0 - theta) * m0[i][0] + theta * m1[i][0];
                    let y = (1.0 - theta) * m0[i][1] + theta * m1[i][1];
                    let z = (1.0 - theta) * m0[i][2] + theta * m1[i][2];
                    let n = (x * x + y * y + z * z).sqrt();
                    out[l][i] = if n > 1.0e-30 {
                        [x / n, y / n, z / n]
                    } else {
                        m0[i]
                    };
                }
            }
        };

        for k in 0..n_sub {
            let th0 = k as f64 / n_sub as f64;
            let th1 = (k + 1) as f64 / n_sub as f64;
            interp_layers(th0, &mut buf0);
            interp_layers(th1, &mut buf1);
            let refs0: Vec<&[[f64; 3]]> = buf0.iter().map(|v| v.as_slice()).collect();
            let refs1: Vec<&[[f64; 3]]> = buf1.iter().map(|v| v.as_slice()).collect();
            let src0 = MechanicalMagneticSource::Multilayer {
                table: &mapping.table,
                layer_ms: &refs0,
            };
            let src1 = MechanicalMagneticSource::Multilayer {
                table: &mapping.table,
                layer_ms: &refs1,
            };
            let t_sub = t_start + (k as f64) * dt_sub;
            let step_id = state.step_counter;
            let dm_opt = (self.grid.has_any_barnett
                && state.dm_dt_mech.len() == self.grid.cell_count())
                .then_some(state.dm_dt_mech.as_slice());

            match self.mode {
                FdmMechanicalModeIR::VerletSubcycled => {
                    if self.grid.v22.has_v22 {
                        v22_mechanics::step_v22_verlet_substep(
                            &self.grid,
                            state,
                            src0,
                            src1,
                            &self.abl,
                            &self.pml,
                            &self.drives,
                            &self.thermal,
                            t_sub,
                            dt_sub,
                            step_id,
                            &mut self.scratch,
                        )?;
                    } else {
                        step_verlet_substep_v21(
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
                            src0,
                            src1,
                            dm_opt,
                            dm_opt,
                            &self.abl,
                            &self.pml,
                            &self.drives,
                            &self.thermal,
                            t_sub,
                            dt_sub,
                            step_id,
                        )?;
                    }
                }
                FdmMechanicalModeIR::ImexZHevi => {
                    if self.grid.v22.has_v22 {
                        v22_mechanics::step_v22_implicit_hht(
                            &self.grid,
                            self.hht_alpha,
                            state,
                            src0,
                            src1,
                            &self.abl,
                            &self.drives,
                            t_sub,
                            dt_sub,
                            &mut self.scratch,
                        )?;
                    } else {
                        step_imex_z_hevi_v21(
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
                            src0,
                            src1,
                            dm_opt,
                            dm_opt,
                            &self.abl,
                            &self.pml,
                            &self.drives,
                            &self.thermal,
                            t_sub,
                            dt_sub,
                            step_id,
                        )?;
                    }
                    state.forces_valid = false;
                }
                FdmMechanicalModeIR::ImplicitHht => {
                    if self.grid.v22.has_v22 {
                        v22_mechanics::step_v22_implicit_hht(
                            &self.grid,
                            self.hht_alpha,
                            state,
                            src0,
                            src1,
                            &self.abl,
                            &self.drives,
                            t_sub,
                            dt_sub,
                            &mut self.scratch,
                        )?;
                    } else {
                        step_implicit_hht_v21(
                            &self.grid,
                            self.hht_alpha,
                            &mut state.ux,
                            &mut state.uy,
                            &mut state.uz,
                            &mut state.vx,
                            &mut state.vy,
                            &mut state.vz,
                            &mut state.hht_state,
                            &mut state.cell_pressure,
                            &mut state.cell_pressure_valid,
                            &mut state.ghost_eps,
                            &mut state.bdf2_hist,
                            &mut state.pml_state,
                            &mut self.scratch,
                            src0,
                            src1,
                            dm_opt,
                            dm_opt,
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
                    }
                    state.forces_valid = false;
                }
                FdmMechanicalModeIR::Quasistatic | FdmMechanicalModeIR::PrescribedStrain => {}
            }
            state.step_counter = state.step_counter.saturating_add(1);
        }
        state.sync_piezo_from_scratch(&self.scratch);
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
        self.advance_hermite_corrector_on_stages(
            state_pre,
            state_pred,
            state_corr,
            t_start,
            h_n,
            &[0.0, 1.0],
            m_n,
            h_dm_n,
            m_end,
            h_dm_end,
            ani_mech,
            atol_u,
            rtol_u,
        )
    }

    /// Stage-aligned Cubic Hermite Corrector pass: executes the EXACT same stage sub-interval
    /// and substep partition (`stage_nodes`) as the predictor pass so `eta_u` measures purely
    /// the Hermite vs Euler magnetization-coupling error without spurious Verlet step-count mismatch!
    #[allow(clippy::too_many_arguments)]
    pub fn advance_hermite_corrector_on_stages(
        &mut self,
        state_pre: &StaggeredMechanicalState,
        state_pred: &StaggeredMechanicalState,
        state_corr: &mut StaggeredMechanicalState,
        t_start: f64,
        h_n: f64,
        stage_nodes: &[f64],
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
        let mut m_buf0 = vec![[0.0; 3]; m_n.len()];
        let mut m_buf1 = vec![[0.0; 3]; m_n.len()];
        let mut dm_buf0 = if self.grid.has_any_barnett {
            vec![[0.0; 3]; m_n.len()]
        } else {
            Vec::new()
        };
        let mut dm_buf1 = if self.grid.has_any_barnett {
            vec![[0.0; 3]; m_n.len()]
        } else {
            Vec::new()
        };

        for w in stage_nodes.windows(2) {
            let c0 = w[0];
            let c1 = w[1];
            let stage_dt = (c1 - c0) * h_n;
            if stage_dt <= 0.0 {
                continue;
            }
            let n_sub = if dt_cap.is_finite() && dt_cap > 0.0 {
                (stage_dt / dt_cap).ceil().max(1.0) as usize
            } else {
                1usize
            };
            let dt_sub = stage_dt / (n_sub as f64);

            for k in 0..n_sub {
                let th0 = c0 + (c1 - c0) * (k as f64 / n_sub as f64);
                let th1 = c0 + (c1 - c0) * ((k + 1) as f64 / n_sub as f64);
                if self.grid.has_any_barnett {
                    eval_cubic_hermite_m_and_dm_dt(
                        m_n,
                        h_dm_n,
                        m_end,
                        h_dm_end,
                        th0,
                        h_n,
                        &mut m_buf0,
                        &mut dm_buf0,
                    );
                    eval_cubic_hermite_m_and_dm_dt(
                        m_n,
                        h_dm_n,
                        m_end,
                        h_dm_end,
                        th1,
                        h_n,
                        &mut m_buf1,
                        &mut dm_buf1,
                    );
                } else {
                    eval_cubic_hermite_m(m_n, h_dm_n, m_end, h_dm_end, th0, &mut m_buf0);
                    eval_cubic_hermite_m(m_n, h_dm_n, m_end, h_dm_end, th1, &mut m_buf1);
                }
                let t_sub = t_start + th0 * h_n;
                let step_id = state_corr.step_counter;

                if let Some(leb) = &self.lebedev {
                    let nc = self.grid.cell_count();
                    let ng = self.grid.ghost_edges.len();
                    let mut drv0 = Vec::new();
                    let mut drv1 = Vec::new();
                    self.drives.eval_stresses_and_tractions(
                        t_sub,
                        nc,
                        ng,
                        &mut drv0,
                        &mut self.scratch.ghost_tractions,
                    )?;
                    self.drives.eval_stresses_and_tractions(
                        t_sub + dt_sub,
                        nc,
                        ng,
                        &mut drv1,
                        &mut self.scratch.ghost_tractions,
                    )?;
                    let ls = state_corr
                        .lebedev
                        .get_or_insert_with(|| Lebedev4State::zeros(leb));
                    leb.step_verlet_substep(
                        ls,
                        Some(&m_buf0),
                        Some(&m_buf1),
                        ani_mech,
                        (!drv0.is_empty()).then_some(drv0.as_slice()),
                        (!drv1.is_empty()).then_some(drv1.as_slice()),
                        dt_sub,
                    );
                    state_corr.step_counter = state_corr.step_counter.saturating_add(1);
                    continue;
                }

                let src0 = MechanicalMagneticSource::from_option(Some(&m_buf0), ani_mech);
                let src1 = MechanicalMagneticSource::from_option(Some(&m_buf1), ani_mech);
                let dm0_opt = self.grid.has_any_barnett.then_some(dm_buf0.as_slice());
                let dm1_opt = self.grid.has_any_barnett.then_some(dm_buf1.as_slice());

                match self.mode {
                    FdmMechanicalModeIR::VerletSubcycled => {
                        if self.grid.v22.has_v22 {
                            v22_mechanics::step_v22_verlet_substep(
                                &self.grid,
                                state_corr,
                                src0,
                                src1,
                                &self.abl,
                                &self.pml,
                                &self.drives,
                                &self.thermal,
                                t_sub,
                                dt_sub,
                                step_id,
                                &mut self.scratch,
                            )?;
                        } else {
                            step_verlet_substep_v21(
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
                                src0,
                                src1,
                                dm0_opt,
                                dm1_opt,
                                &self.abl,
                                &self.pml,
                                &self.drives,
                                &self.thermal,
                                t_sub,
                                dt_sub,
                                step_id,
                            )?;
                        }
                    }
                    FdmMechanicalModeIR::ImexZHevi => {
                        if self.grid.v22.has_v22 {
                            v22_mechanics::step_v22_implicit_hht(
                                &self.grid,
                                self.hht_alpha,
                                state_corr,
                                src0,
                                src1,
                                &self.abl,
                                &self.drives,
                                t_sub,
                                dt_sub,
                                &mut self.scratch,
                            )?;
                        } else {
                            step_imex_z_hevi_v21(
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
                                src0,
                                src1,
                                dm0_opt,
                                dm1_opt,
                                &self.abl,
                                &self.pml,
                                &self.drives,
                                &self.thermal,
                                t_sub,
                                dt_sub,
                                step_id,
                            )?;
                        }
                        state_corr.forces_valid = false;
                    }
                    FdmMechanicalModeIR::ImplicitHht => {
                        if self.grid.v22.has_v22 {
                            v22_mechanics::step_v22_implicit_hht(
                                &self.grid,
                                self.hht_alpha,
                                state_corr,
                                src0,
                                src1,
                                &self.abl,
                                &self.drives,
                                t_sub,
                                dt_sub,
                                &mut self.scratch,
                            )?;
                        } else {
                            step_implicit_hht_v21(
                                &self.grid,
                                self.hht_alpha,
                                &mut state_corr.ux,
                                &mut state_corr.uy,
                                &mut state_corr.uz,
                                &mut state_corr.vx,
                                &mut state_corr.vy,
                                &mut state_corr.vz,
                                &mut state_corr.hht_state,
                                &mut state_corr.cell_pressure,
                                &mut state_corr.cell_pressure_valid,
                                &mut state_corr.ghost_eps,
                                &mut state_corr.bdf2_hist,
                                &mut state_corr.pml_state,
                                &mut self.scratch,
                                src0,
                                src1,
                                dm0_opt,
                                dm1_opt,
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
                        }
                        state_corr.forces_valid = false;
                    }
                    FdmMechanicalModeIR::Quasistatic | FdmMechanicalModeIR::PrescribedStrain => {}
                }
                state_corr.step_counter = state_corr.step_counter.saturating_add(1);
            }
        }

        let eta_u = if let (Some(l_pre), Some(l_pred), Some(l_corr)) = (
            state_pre.lebedev.as_ref(),
            state_pred.lebedev.as_ref(),
            state_corr.lebedev.as_ref(),
        ) {
            Lebedev4Grid::compute_hermite_eta_u(&l_pre.u, &l_pred.u, &l_corr.u, atol_u, rtol_u)
        } else {
            compute_hermite_eta_u(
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
            )
        };
        state_corr.sync_piezo_from_scratch(&self.scratch);
        Ok(eta_u)
    }

    /// Multilayer Cubic Hermite Corrector pass returning dimensionless `eta_u`.
    #[allow(clippy::too_many_arguments)]
    pub fn advance_hermite_corrector_multilayer(
        &mut self,
        state_pre: &StaggeredMechanicalState,
        state_pred: &StaggeredMechanicalState,
        state_corr: &mut StaggeredMechanicalState,
        mapping: &MultilayerMagneticMapping,
        t_start: f64,
        h_n: f64,
        layer_m_n: &[&[[f64; 3]]],
        layer_h_dm_n: &[&[[f64; 3]]],
        layer_m_end: &[&[[f64; 3]]],
        layer_h_dm_end: &[&[[f64; 3]]],
        atol_u: f64,
        rtol_u: f64,
    ) -> Result<f64, EngineError> {
        self.advance_hermite_corrector_multilayer_on_stages(
            state_pre,
            state_pred,
            state_corr,
            mapping,
            t_start,
            h_n,
            &[0.0, 1.0],
            layer_m_n,
            layer_h_dm_n,
            layer_m_end,
            layer_h_dm_end,
            atol_u,
            rtol_u,
        )
    }

    /// Stage-aligned Multilayer Cubic Hermite Corrector pass returning dimensionless `eta_u`.
    #[allow(clippy::too_many_arguments)]
    pub fn advance_hermite_corrector_multilayer_on_stages(
        &mut self,
        state_pre: &StaggeredMechanicalState,
        state_pred: &StaggeredMechanicalState,
        state_corr: &mut StaggeredMechanicalState,
        mapping: &MultilayerMagneticMapping,
        t_start: f64,
        h_n: f64,
        stage_nodes: &[f64],
        layer_m_n: &[&[[f64; 3]]],
        layer_h_dm_n: &[&[[f64; 3]]],
        layer_m_end: &[&[[f64; 3]]],
        layer_h_dm_end: &[&[[f64; 3]]],
        atol_u: f64,
        rtol_u: f64,
    ) -> Result<f64, EngineError> {
        *state_corr = state_pre.clone();
        if self.mode == FdmMechanicalModeIR::Quasistatic {
            self.solve_quasistatic_multilayer(state_corr, mapping, layer_m_end, t_start + h_n)?;
            return Ok(0.0);
        }
        if h_n <= 0.0 || self.mode == FdmMechanicalModeIR::PrescribedStrain {
            return Ok(0.0);
        }

        let dt_cap = self.effective_substep_dt();
        let n_layers = layer_m_n.len();
        let nc = self.grid.cell_count();
        let mut buf0: Vec<Vec<[f64; 3]>> = (0..n_layers)
            .map(|l| vec![[0.0; 3]; layer_m_n[l].len()])
            .collect();
        let mut buf1: Vec<Vec<[f64; 3]>> = (0..n_layers)
            .map(|l| vec![[0.0; 3]; layer_m_n[l].len()])
            .collect();
        let mut dm_layer0: Vec<Vec<[f64; 3]>> = if self.grid.has_any_barnett {
            (0..n_layers)
                .map(|l| vec![[0.0; 3]; layer_m_n[l].len()])
                .collect()
        } else {
            Vec::new()
        };
        let mut dm_layer1: Vec<Vec<[f64; 3]>> = if self.grid.has_any_barnett {
            (0..n_layers)
                .map(|l| vec![[0.0; 3]; layer_m_n[l].len()])
                .collect()
        } else {
            Vec::new()
        };
        let mut dm_mech0 = if self.grid.has_any_barnett {
            vec![[0.0; 3]; nc]
        } else {
            Vec::new()
        };
        let mut dm_mech1 = if self.grid.has_any_barnett {
            vec![[0.0; 3]; nc]
        } else {
            Vec::new()
        };

        for w in stage_nodes.windows(2) {
            let c0 = w[0];
            let c1 = w[1];
            let stage_dt = (c1 - c0) * h_n;
            if stage_dt <= 0.0 {
                continue;
            }
            let n_sub = if dt_cap.is_finite() && dt_cap > 0.0 {
                (stage_dt / dt_cap).ceil().max(1.0) as usize
            } else {
                1usize
            };
            let dt_sub = stage_dt / (n_sub as f64);

            for k in 0..n_sub {
                let th0 = c0 + (c1 - c0) * (k as f64 / n_sub as f64);
                let th1 = c0 + (c1 - c0) * ((k + 1) as f64 / n_sub as f64);
                if self.grid.has_any_barnett {
                    for l in 0..n_layers {
                        eval_cubic_hermite_m_and_dm_dt(
                            layer_m_n[l],
                            layer_h_dm_n[l],
                            layer_m_end[l],
                            layer_h_dm_end[l],
                            th0,
                            h_n,
                            &mut buf0[l],
                            &mut dm_layer0[l],
                        );
                        eval_cubic_hermite_m_and_dm_dt(
                            layer_m_n[l],
                            layer_h_dm_n[l],
                            layer_m_end[l],
                            layer_h_dm_end[l],
                            th1,
                            h_n,
                            &mut buf1[l],
                            &mut dm_layer1[l],
                        );
                    }
                    for c in 0..nc {
                        let mut w_sum = 0.0_f64;
                        let mut a0 = [0.0_f64; 3];
                        let mut a1 = [0.0_f64; 3];
                        for ov in &mapping.table.cell_overlaps[c] {
                            let v0 = dm_layer0[ov.layer][ov.native_idx];
                            let v1 = dm_layer1[ov.layer][ov.native_idx];
                            w_sum += ov.overlap_vol;
                            for j in 0..3 {
                                a0[j] += ov.overlap_vol * v0[j];
                                a1[j] += ov.overlap_vol * v1[j];
                            }
                        }
                        if w_sum > 0.0 {
                            dm_mech0[c] = [a0[0] / w_sum, a0[1] / w_sum, a0[2] / w_sum];
                            dm_mech1[c] = [a1[0] / w_sum, a1[1] / w_sum, a1[2] / w_sum];
                        } else {
                            dm_mech0[c] = [0.0; 3];
                            dm_mech1[c] = [0.0; 3];
                        }
                    }
                } else {
                    for l in 0..n_layers {
                        eval_cubic_hermite_m(
                            layer_m_n[l],
                            layer_h_dm_n[l],
                            layer_m_end[l],
                            layer_h_dm_end[l],
                            th0,
                            &mut buf0[l],
                        );
                        eval_cubic_hermite_m(
                            layer_m_n[l],
                            layer_h_dm_n[l],
                            layer_m_end[l],
                            layer_h_dm_end[l],
                            th1,
                            &mut buf1[l],
                        );
                    }
                }
                let refs0: Vec<&[[f64; 3]]> = buf0.iter().map(|v| v.as_slice()).collect();
                let refs1: Vec<&[[f64; 3]]> = buf1.iter().map(|v| v.as_slice()).collect();
                let src0 = MechanicalMagneticSource::Multilayer {
                    table: &mapping.table,
                    layer_ms: &refs0,
                };
                let src1 = MechanicalMagneticSource::Multilayer {
                    table: &mapping.table,
                    layer_ms: &refs1,
                };
                let dm0_opt = self.grid.has_any_barnett.then_some(dm_mech0.as_slice());
                let dm1_opt = self.grid.has_any_barnett.then_some(dm_mech1.as_slice());
                let t_sub = t_start + th0 * h_n;
                let step_id = state_corr.step_counter;

                match self.mode {
                    FdmMechanicalModeIR::VerletSubcycled => {
                        if self.grid.v22.has_v22 {
                            v22_mechanics::step_v22_verlet_substep(
                                &self.grid,
                                state_corr,
                                src0,
                                src1,
                                &self.abl,
                                &self.pml,
                                &self.drives,
                                &self.thermal,
                                t_sub,
                                dt_sub,
                                step_id,
                                &mut self.scratch,
                            )?;
                        } else {
                            step_verlet_substep_v21(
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
                                src0,
                                src1,
                                dm0_opt,
                                dm1_opt,
                                &self.abl,
                                &self.pml,
                                &self.drives,
                                &self.thermal,
                                t_sub,
                                dt_sub,
                                step_id,
                            )?;
                        }
                    }
                    FdmMechanicalModeIR::ImexZHevi => {
                        if self.grid.v22.has_v22 {
                            v22_mechanics::step_v22_implicit_hht(
                                &self.grid,
                                self.hht_alpha,
                                state_corr,
                                src0,
                                src1,
                                &self.abl,
                                &self.drives,
                                t_sub,
                                dt_sub,
                                &mut self.scratch,
                            )?;
                        } else {
                            step_imex_z_hevi_v21(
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
                                src0,
                                src1,
                                dm0_opt,
                                dm1_opt,
                                &self.abl,
                                &self.pml,
                                &self.drives,
                                &self.thermal,
                                t_sub,
                                dt_sub,
                                step_id,
                            )?;
                        }
                        state_corr.forces_valid = false;
                    }
                    FdmMechanicalModeIR::ImplicitHht => {
                        if self.grid.v22.has_v22 {
                            v22_mechanics::step_v22_implicit_hht(
                                &self.grid,
                                self.hht_alpha,
                                state_corr,
                                src0,
                                src1,
                                &self.abl,
                                &self.drives,
                                t_sub,
                                dt_sub,
                                &mut self.scratch,
                            )?;
                        } else {
                            step_implicit_hht_v21(
                                &self.grid,
                                self.hht_alpha,
                                &mut state_corr.ux,
                                &mut state_corr.uy,
                                &mut state_corr.uz,
                                &mut state_corr.vx,
                                &mut state_corr.vy,
                                &mut state_corr.vz,
                                &mut state_corr.hht_state,
                                &mut state_corr.cell_pressure,
                                &mut state_corr.cell_pressure_valid,
                                &mut state_corr.ghost_eps,
                                &mut state_corr.bdf2_hist,
                                &mut state_corr.pml_state,
                                &mut self.scratch,
                                src0,
                                src1,
                                dm0_opt,
                                dm1_opt,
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
                        }
                        state_corr.forces_valid = false;
                    }
                    FdmMechanicalModeIR::Quasistatic | FdmMechanicalModeIR::PrescribedStrain => {}
                }
                state_corr.step_counter = state_corr.step_counter.saturating_add(1);
            }
        }

        state_corr.sync_piezo_from_scratch(&self.scratch);
        Ok(compute_hermite_eta_u(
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
        ))
    }

    /// Solve coupled quasi-electrostatic piezoelectric Gauss equation on current kinematics and
    /// converge free-surface ghost closure when piezo shear stress is non-zero.
    /// Populates `self.scratch.piezo_state` and `self.scratch.cell_drv_piezo`, syncs `state`,
    /// and returns `(e_elec_j, e_coup_j, gauss_residual_norm, max_abs_phi_e_v)`.
    fn eval_piezo_coupled_on_current_kinematics(
        &mut self,
        state: &mut StaggeredMechanicalState,
        mag_src: MechanicalMagneticSource<'_>,
        ghost_mode: ElasticStiffnessMode,
        t_s: f64,
    ) -> Result<(f64, f64, f64, f64), EngineError> {
        let Some(piezo) = &self.grid.piezo else {
            return Ok((0.0, 0.0, 0.0, 0.0));
        };
        let nc = self.grid.cell_count();
        let ng = self.grid.ghost_edges.len();
        piezo.solve_for_strain(
            &self.grid,
            &self.scratch.cell_e_voigt,
            t_s,
            false,
            &mut self.scratch.piezo_state,
        )?;
        let merge_drv_piezo = |drv: &[[f64; 6]], sig_p: &[[f64; 6]], out: &mut [[f64; 6]]| {
            let has_drv = !drv.is_empty();
            for c in 0..nc {
                for a in 0..6 {
                    out[c][a] = (if has_drv { drv[c][a] } else { 0.0 }) + sig_p[c][a];
                }
            }
        };
        merge_drv_piezo(
            &self.scratch.cell_drive_stress,
            &self.scratch.piezo_state.sigma_piezo,
            &mut self.scratch.cell_drv_piezo,
        );

        let can_reclose_ghost = !self.grid.has_any_viscosity || state.bdf2_hist.step_count == 0;
        let mut has_piezo_shear = false;
        if can_reclose_ghost && ng > 0 {
            for cd in &piezo.cells {
                let sp = self.scratch.piezo_state.sigma_piezo[cd.cell_idx];
                if sp[3] != 0.0 || sp[4] != 0.0 || sp[5] != 0.0 {
                    has_piezo_shear = true;
                    break;
                }
            }
        }
        if can_reclose_ghost && ng > 0 && has_piezo_shear {
            let dyn_tr_opt = self
                .drives
                .has_ghost_tractions
                .then_some(&self.scratch.ghost_tractions);
            let mut prev_ghost = vec![0.0_f64; ng];
            for _iter in 0..64 {
                prev_ghost.copy_from_slice(&state.ghost_eps);
                let _ = solve_boundary_ghost_closure_with_source(
                    &self.grid,
                    &state.ux,
                    &state.uy,
                    &state.uz,
                    mag_src,
                    Some(self.scratch.cell_drv_piezo.as_slice()),
                    dyn_tr_opt,
                    None,
                    true,
                    false,
                    GhostClosureConfig {
                        stiffness_mode: ghost_mode,
                        ..GhostClosureConfig::default()
                    },
                    &mut state.ghost_eps,
                )?;
                let mut max_dg = 0.0_f64;
                let mut max_g = 0.0_f64;
                for g in 0..ng {
                    max_dg = max_dg.max((state.ghost_eps[g] - prev_ghost[g]).abs());
                    max_g = max_g.max(state.ghost_eps[g].abs());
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
                piezo.solve_for_strain(
                    &self.grid,
                    &self.scratch.cell_e_voigt,
                    t_s,
                    false,
                    &mut self.scratch.piezo_state,
                )?;
                merge_drv_piezo(
                    &self.scratch.cell_drive_stress,
                    &self.scratch.piezo_state.sigma_piezo,
                    &mut self.scratch.cell_drv_piezo,
                );
                if max_dg <= 1.0e-14 * (max_g + 1.0e-15) {
                    break;
                }
            }
        }
        state.sync_piezo_from_scratch(&self.scratch);
        Ok((
            self.scratch.piezo_state.e_elec_j,
            self.scratch.piezo_state.e_coup_j,
            self.scratch.piezo_state.gauss_residual_norm,
            self.scratch.piezo_state.max_abs_phi_e_v,
        ))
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
        self.scratch.static_load_potential_j = 0.0;
        if self.grid.v22.has_v22 {
            return v22_mechanics::eval_v22_h_mel_and_energies(
                &self.grid,
                state,
                MechanicalMagneticSource::SingleGrid { m_mech, ani_mech },
                &self.drives,
                t_s,
                &mut self.scratch,
                Some(h_mel_mech_out),
                None,
                self.mode == FdmMechanicalModeIR::Quasistatic,
            );
        }
        self.scratch.ensure_sizes(&self.grid);
        let nc = self.grid.cell_count();
        let ng = self.grid.ghost_edges.len();

        self.drives.eval_stresses_and_tractions(
            t_s,
            nc,
            ng,
            &mut self.scratch.cell_drive_stress,
            &mut self.scratch.ghost_tractions,
        )?;
        let cell_drv_opt = (!self.scratch.cell_drive_stress.is_empty())
            .then_some(self.scratch.cell_drive_stress.as_slice());

        if let Some(leb) = &self.lebedev {
            let ls = state.lebedev.get_or_insert_with(|| Lebedev4State::zeros(leb));
            let (e_el, e_mel, potential) = leb.evaluate_with_load_potential(
                &ls.u,
                Some(&ls.v),
                Some(m_mech),
                Some(ani_mech),
                cell_drv_opt,
                true,
                None,
                Some(h_mel_mech_out),
                self.mode == FdmMechanicalModeIR::Quasistatic,
            );
            self.scratch.static_load_potential_j = potential;
            let e_kin_el = leb.kinetic_energy(&ls.v);
            return Ok(MechanicalEnergySummary {
                e_el,
                e_mel,
                e_kin_el,
                elastic_residual_norm: state.last_elastic_residual_norm,
                e_elec: 0.0,
                h_piezo: 0.0,
                gauss_residual_norm: 0.0,
                max_abs_phi_e_v: 0.0,
            });
        }

        let dyn_tr_opt = self
            .drives
            .has_ghost_tractions
            .then_some(&self.scratch.ghost_tractions);

        let use_p = self.grid.use_mixed_up_incompressible
            && self.layout != FdmMechanicalLayoutIR::PlaneStress2D
            && state.cell_pressure_valid
            && state.cell_pressure.len() == nc;
        let ghost_mode = if use_p {
            ElasticStiffnessMode::Reduced
        } else {
            ElasticStiffnessMode::Full
        };

        // Ensure ghost_eps is consistent with current (u, m) without mutating BDF2 history.
        if !self.grid.has_any_viscosity || state.bdf2_hist.step_count == 0 {
            let _ = solve_boundary_ghost_closure_with_source(
                &self.grid,
                &state.ux,
                &state.uy,
                &state.uz,
                MechanicalMagneticSource::SingleGrid { m_mech, ani_mech },
                cell_drv_opt,
                dyn_tr_opt,
                None,
                true,
                false,
                GhostClosureConfig {
                    stiffness_mode: ghost_mode,
                    ..GhostClosureConfig::default()
                },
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

        let (e_elec, e_coup, gauss_residual_norm, max_abs_phi_e_v) = self
            .eval_piezo_coupled_on_current_kinematics(
                state,
                MechanicalMagneticSource::SingleGrid { m_mech, ani_mech },
                ghost_mode,
                t_s,
            )?;
        let cell_drv_opt = (!self.scratch.cell_drive_stress.is_empty())
            .then_some(self.scratch.cell_drive_stress.as_slice());

        let e_el = if use_p {
            self.grid.elastic_energy_and_density_with_pressure(
                &self.scratch.cell_e_voigt,
                &self.scratch.edge_eps,
                MechanicalMagneticSource::SingleGrid { m_mech, ani_mech },
                cell_drv_opt,
                true,
                Some(&state.cell_pressure),
                None,
            )
        } else {
            self.grid.evaluate_elastic_energy_with_sources(
                &self.scratch.cell_e_voigt,
                &self.scratch.edge_eps,
                Some(m_mech),
                Some(ani_mech),
                cell_drv_opt,
                true,
            )
        };
        let e_mel = self.grid.compute_h_mel_on_mech_grid_with_drives(
            m_mech,
            ani_mech,
            &self.scratch.cell_e_voigt,
            &self.scratch.cell_omega,
            cell_drv_opt,
            true,
            h_mel_mech_out,
        );
        let e_kin_el = self.grid.kinetic_energy(&state.vx, &state.vy, &state.vz);
        let h_piezo = if self.grid.piezo.is_some() {
            e_el + e_coup - e_elec
        } else {
            0.0
        };
        state.last_h_piezo = h_piezo;

        if self.mode == FdmMechanicalModeIR::Quasistatic {
            let dynamic_ghost = self.drives.has_ghost_tractions.then_some((
                self.scratch.ghost_tractions.t_p_on_q.as_slice(),
                self.scratch.ghost_tractions.t_q_on_p.as_slice(),
            ));
            let face_potential = self
                .drives
                .face_load_potential_j(&self.grid, t_s, &state.ux, &state.uy, &state.uz)?;
            self.scratch.static_load_potential_j = self.grid.static_load_potential_j(
                state,
                &self.scratch.cell_e_voigt,
                MechanicalMagneticSource::SingleGrid { m_mech, ani_mech },
                cell_drv_opt,
                dynamic_ghost,
                face_potential,
                false,
            );
            if self.grid.piezo.is_some() {
                self.scratch.static_load_potential_j += self.scratch.piezo_state.charge_work_j;
            }
        }

        Ok(MechanicalEnergySummary {
            e_el,
            e_mel,
            e_kin_el,
            elastic_residual_norm: state.last_elastic_residual_norm,
            e_elec,
            h_piezo,
            gauss_residual_norm,
            max_abs_phi_e_v,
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

    /// Add exact variational multilayer `H_mel` directly into every native magnetic layer
    /// (preserving `< 1e-12` discrete adjointness on partial-fill `0 < f_c <= 1` and overlapping layers!)
    /// and return `(e_el, e_mel, e_kin_el)`.
    pub fn add_h_mel_and_energies_multilayer(
        &mut self,
        state: &mut StaggeredMechanicalState,
        mapping: &MultilayerMagneticMapping,
        layer_ms: &[&[[f64; 3]]],
        t_s: f64,
        layer_h_out: &mut [&mut [[f64; 3]]],
    ) -> Result<MechanicalEnergySummary, EngineError> {
        if self.lebedev.is_some() {
            return Err(EngineError::new(
                "Lebedev4Grid is not supported on multilayer grids yet",
            ));
        }
        self.scratch.static_load_potential_j = 0.0;
        if self.grid.v22.has_v22 {
            return v22_mechanics::eval_v22_h_mel_and_energies(
                &self.grid,
                state,
                MechanicalMagneticSource::Multilayer {
                    table: &mapping.table,
                    layer_ms,
                },
                &self.drives,
                t_s,
                &mut self.scratch,
                None,
                Some(layer_h_out),
                false,
            );
        }
        self.scratch.ensure_sizes(&self.grid);
        let nc = self.grid.cell_count();
        let ng = self.grid.ghost_edges.len();

        self.drives.eval_stresses_and_tractions(
            t_s,
            nc,
            ng,
            &mut self.scratch.cell_drive_stress,
            &mut self.scratch.ghost_tractions,
        )?;
        let cell_drv_opt = (!self.scratch.cell_drive_stress.is_empty())
            .then_some(self.scratch.cell_drive_stress.as_slice());
        let dyn_tr_opt = self
            .drives
            .has_ghost_tractions
            .then_some(&self.scratch.ghost_tractions);

        let use_p = self.grid.use_mixed_up_incompressible
            && self.layout != FdmMechanicalLayoutIR::PlaneStress2D
            && state.cell_pressure_valid
            && state.cell_pressure.len() == nc;
        let ghost_mode = if use_p {
            ElasticStiffnessMode::Reduced
        } else {
            ElasticStiffnessMode::Full
        };
        let mag_src = MechanicalMagneticSource::Multilayer {
            table: &mapping.table,
            layer_ms,
        };
        if !self.grid.has_any_viscosity || state.bdf2_hist.step_count == 0 {
            let _ = solve_boundary_ghost_closure_with_source(
                &self.grid,
                &state.ux,
                &state.uy,
                &state.uz,
                mag_src,
                cell_drv_opt,
                dyn_tr_opt,
                None,
                true,
                false,
                GhostClosureConfig {
                    stiffness_mode: ghost_mode,
                    ..GhostClosureConfig::default()
                },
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

        let (e_elec, e_coup, gauss_residual_norm, max_abs_phi_e_v) =
            self.eval_piezo_coupled_on_current_kinematics(state, mag_src, ghost_mode, t_s)?;
        let cell_drv_opt = (!self.scratch.cell_drive_stress.is_empty())
            .then_some(self.scratch.cell_drive_stress.as_slice());

        let e_el = if use_p {
            self.grid.elastic_energy_and_density_with_pressure(
                &self.scratch.cell_e_voigt,
                &self.scratch.edge_eps,
                mag_src,
                cell_drv_opt,
                true,
                Some(&state.cell_pressure),
                None,
            )
        } else {
            self.grid.evaluate_elastic_energy_with_mag_source(
                &self.scratch.cell_e_voigt,
                &self.scratch.edge_eps,
                mag_src,
                cell_drv_opt,
                true,
            )
        };
        let e_mel = self.grid.accumulate_h_mel_multilayer(
            &mapping.table,
            layer_ms,
            &self.scratch.cell_e_voigt,
            &self.scratch.cell_omega,
            cell_drv_opt,
            true,
            Some(layer_h_out),
            None,
        );
        let e_kin_el = self.grid.kinetic_energy(&state.vx, &state.vy, &state.vz);
        let h_piezo = if self.grid.piezo.is_some() {
            e_el + e_coup - e_elec
        } else {
            0.0
        };
        state.last_h_piezo = h_piezo;

        Ok(MechanicalEnergySummary {
            e_el,
            e_mel,
            e_kin_el,
            elastic_residual_norm: state.last_elastic_residual_norm,
            e_elec,
            h_piezo,
            gauss_residual_norm,
            max_abs_phi_e_v,
        })
    }

    /// Reconstruct all cell-centered mechanical observables on `mech_grid` for snapshot export.
    pub fn reconstruct_cell_observables(
        &mut self,
        state: &mut StaggeredMechanicalState,
        m_mech: Option<&[[f64; 3]]>,
        ani_mech: Option<&[CellMagneticAnisotropy]>,
        t_s: f64,
    ) -> Result<ReconstructedCellMechanics, EngineError> {
        if let Some(leb) = &self.lebedev {
            let nc = self.grid.cell_count();
            let ng = self.grid.ghost_edges.len();
            self.drives.eval_stresses_and_tractions(
                t_s,
                nc,
                ng,
                &mut self.scratch.cell_drive_stress,
                &mut self.scratch.ghost_tractions,
            )?;
            let cell_drv_opt = (!self.scratch.cell_drive_stress.is_empty())
                .then_some(self.scratch.cell_drive_stress.as_slice());
            let ls = state.lebedev.get_or_insert_with(|| Lebedev4State::zeros(leb));
            let (e_el, e_mel) = leb.evaluate_forces_and_energies(
                &ls.u,
                Some(&ls.v),
                m_mech,
                ani_mech,
                cell_drv_opt,
                true,
                None,
                None,
            );
            let e_kin_el = leb.kinetic_energy(&ls.v);
            let (u, u_dot, eps_tensor, sigma_tensor, eden_el, eden_mel, eden_kin_el, omega_rot, sigma_rot) =
                leb.reconstruct_cell_fields(ls, m_mech, ani_mech, cell_drv_opt);
            let gl_strain_voigt: Vec<[f64; 6]> = eps_tensor
                .iter()
                .map(|e| [e[0], e[1], e[2], 2.0 * e[3], 2.0 * e[4], 2.0 * e[5]])
                .collect();
            let pk2_stress_voigt = sigma_tensor.clone();
            let pk1_stress_9: Vec<[f64; 9]> = sigma_tensor
                .iter()
                .map(|s| [s[0], s[5], s[4], s[5], s[1], s[3], s[4], s[3], s[2]])
                .collect();
            return Ok(ReconstructedCellMechanics {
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
                omega_lat_dot: vec![[0.0; 3]; nc],
                sigma_edh: vec![[0.0; 3]; nc],
                pressure: vec![0.0; nc],
                gl_strain_voigt,
                pk2_stress_voigt,
                pk1_stress_9,
                phi_e: vec![0.0; nc],
                e_field: vec![[0.0; 3]; nc],
                d_field: vec![[0.0; 3]; nc],
                energies: MechanicalEnergySummary {
                    e_el,
                    e_mel,
                    e_kin_el,
                    elastic_residual_norm: state.last_elastic_residual_norm,
                    e_elec: 0.0,
                    h_piezo: 0.0,
                    gauss_residual_norm: 0.0,
                    max_abs_phi_e_v: 0.0,
                },
            });
        }
        self.reconstruct_cell_observables_src(
            state,
            MechanicalMagneticSource::from_option(m_mech, ani_mech),
            t_s,
            None,
        )
    }

    /// Reconstruct all cell-centered mechanical observables on `mech_grid` for multilayer coupling.
    pub fn reconstruct_cell_observables_multilayer(
        &mut self,
        state: &mut StaggeredMechanicalState,
        mapping: &MultilayerMagneticMapping,
        layer_ms: &[&[[f64; 3]]],
        t_s: f64,
    ) -> Result<ReconstructedCellMechanics, EngineError> {
        self.reconstruct_multilayer_observables_with_densities(state, mapping, layer_ms, t_s, None)
    }

    /// Optionally resolve the MEL density of each native magnetic sample in the
    /// same overlap quadrature as the mechanical-grid density and total energy.
    pub fn reconstruct_multilayer_observables_with_densities(
        &mut self,
        state: &mut StaggeredMechanicalState,
        mapping: &MultilayerMagneticMapping,
        layer_ms: &[&[[f64; 3]]],
        t_s: f64,
        mut native_density: Option<&mut [Vec<f64>]>,
    ) -> Result<ReconstructedCellMechanics, EngineError> {
        if let Some(densities) = native_density.as_deref_mut() {
            if densities.len() != layer_ms.len() || densities.iter().zip(layer_ms)
                .any(|(density, m)| density.len() != m.len()) {
                return Err(EngineError::new("MEL sample density must match each native magnetic layer"));
            }
            for density in densities { density.fill(0.0); }
        }
        self.reconstruct_cell_observables_src(state,
            MechanicalMagneticSource::Multilayer { table: &mapping.table, layer_ms },
            t_s, native_density)
    }

    fn reconstruct_cell_observables_src(
        &mut self,
        state: &mut StaggeredMechanicalState,
        mag_src: MechanicalMagneticSource<'_>,
        t_s: f64,
        native_density: Option<&mut [Vec<f64>]>,
    ) -> Result<ReconstructedCellMechanics, EngineError> {
        if self.grid.v22.has_v22 {
            let (rec, _, _, _) = v22_mechanics::reconstruct_v22_cell_observables(
                &self.grid,
                state,
                mag_src,
                &self.drives,
                t_s,
                &mut self.scratch,
                native_density,
            )?;
            return Ok(rec);
        }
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
        )?;
        let cell_drv_opt = (!self.scratch.cell_drive_stress.is_empty())
            .then_some(self.scratch.cell_drive_stress.as_slice());
        let dyn_tr_opt = self
            .drives
            .has_ghost_tractions
            .then_some(&self.scratch.ghost_tractions);
        let use_p = self.grid.use_mixed_up_incompressible
            && !is_ps2d
            && state.cell_pressure_valid
            && state.cell_pressure.len() == nc;
        let ghost_mode = if use_p {
            ElasticStiffnessMode::Reduced
        } else {
            ElasticStiffnessMode::Full
        };

        if !self.grid.has_any_viscosity || state.bdf2_hist.step_count == 0 {
            let _ = solve_boundary_ghost_closure_with_source(
                &self.grid,
                &state.ux,
                &state.uy,
                &state.uz,
                mag_src,
                cell_drv_opt,
                dyn_tr_opt,
                None,
                true,
                false,
                GhostClosureConfig {
                    stiffness_mode: ghost_mode,
                    ..GhostClosureConfig::default()
                },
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

        let (e_elec, e_coup, gauss_residual_norm, max_abs_phi_e_v) =
            self.eval_piezo_coupled_on_current_kinematics(state, mag_src, ghost_mode, t_s)?;
        let cell_drv_opt = (!self.scratch.cell_drive_stress.is_empty())
            .then_some(self.scratch.cell_drive_stress.as_slice());
        let cell_drv_total_opt = if self.grid.piezo.is_some() {
            Some(self.scratch.cell_drv_piezo.as_slice())
        } else {
            cell_drv_opt
        };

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

        match mag_src {
            MechanicalMagneticSource::None => {}
            MechanicalMagneticSource::SingleGrid { m_mech, ani_mech } => {
                for c in 0..nc {
                    let Some(mat) = self.grid.cell_material(c) else {
                        continue;
                    };
                    if !mat.is_ferromagnet || ani_mech[c].ms <= 0.0 {
                        continue;
                    }
                    let mut e_v = self.scratch.cell_e_voigt[c];
                    let sig_sym = mat.symmetric_mel_stress_lab(m_mech[c]);
                    self.scratch.cell_mel_sym[c] = sig_sym;
                    if is_ps2d {
                        if let Some(ps) = &mat.plane_stress {
                            let ea = [e_v[0], e_v[1], e_v[5]];
                            let p_drv = cell_drv_opt.map_or([0.0; 6], |d| d[c]);
                            let pb = [
                                sig_sym[2] + p_drv[2] - self.grid.prescribed_stress_load[2],
                                sig_sym[3] + p_drv[3] - self.grid.prescribed_stress_load[3],
                                sig_sym[4] + p_drv[4] - self.grid.prescribed_stress_load[4],
                            ];
                            let eb = ps.reconstruct_eb(ea, pb);
                            e_v[2] = eb[0];
                            e_v[3] = eb[1];
                            e_v[4] = eb[2];
                        }
                    }
                    let (e_sym, _, _) = mat.eval_symmetric_mel(m_mech[c], e_v);
                    let mut e_rot = 0.0;
                    if mat.include_lattice_rotation && self.grid.include_lattice_rotation {
                        let (er, s_rot, _) = eval_melcher_rotational_o2(
                            m_mech[c],
                            self.scratch.cell_omega[c],
                            &ani_mech[c],
                        );
                        e_rot = er;
                        self.scratch.cell_mel_rot[c] = s_rot;
                    }
                    let mut e_shape = 0.0;
                    if mat.include_shape_rotation && self.grid.has_any_shape_rotation {
                        let (es, ss, sr, _) = eval_shape_rotation_o2(
                            m_mech[c],
                            e_v,
                            self.scratch.cell_omega[c],
                            mat.shape_normal,
                            ani_mech[c].ms,
                        );
                        e_shape = es;
                        for j in 0..6 {
                            self.scratch.cell_mel_sym[c][j] += ss[j];
                        }
                        for j in 0..3 {
                            self.scratch.cell_mel_rot[c][j] += sr[j];
                        }
                    }
                    eden_mel[c] = e_sym + e_rot + e_shape;
                    e_mel_total += self.grid.vc * (e_sym + e_rot + e_shape);
                }
            }
            MechanicalMagneticSource::Multilayer { table, layer_ms } => {
                for c in 0..nc {
                    self.scratch.cell_mel_sym[c] = mag_src.cell_symmetric_mel_stress(&self.grid, c);
                    let (_, sr) = mag_src.cell_melcher_rotational(
                        &self.grid,
                        c,
                        self.scratch.cell_omega[c],
                    );
                    self.scratch.cell_mel_rot[c] = sr;
                    if self.grid.has_any_shape_rotation {
                        let (_, ss, srs) = mag_src.cell_shape_rotation(
                            &self.grid,
                            c,
                            self.scratch.cell_e_voigt[c],
                            self.scratch.cell_omega[c],
                        );
                        for j in 0..6 {
                            self.scratch.cell_mel_sym[c][j] += ss[j];
                        }
                        for j in 0..3 {
                            self.scratch.cell_mel_rot[c][j] += srs[j];
                        }
                    }
                }
                e_mel_total = self.grid.accumulate_multilayer_mel_outputs(
                    table,
                    layer_ms,
                    &self.scratch.cell_e_voigt,
                    &self.scratch.cell_omega,
                    cell_drv_opt,
                    true,
                    None,
                    Some(&mut eden_mel),
                    native_density,
                );
            }
        }

        // Compute total stresses (elastic + mel + drive; plus viscous if velocity non-zero).
        let (cell_edot_opt, edge_edot_opt) = if self.grid.has_any_viscosity {
            let mut ghost_rate = vec![0.0; ng];
            let hist = &state.bdf2_hist;
            if hist.step_count > 0 && hist.last_dt > 0.0 {
                for (i, rate) in ghost_rate.iter_mut().enumerate() {
                    *rate = (hist.eps_n[i] - hist.eps_nm1[i]) / hist.last_dt;
                }
            }
            self.grid.compute_edge_kinematics(
                &state.vx,
                &state.vy,
                &state.vz,
                &ghost_rate,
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

        let p_opt = use_p.then_some(state.cell_pressure.as_slice());
        self.grid.compute_stresses_from_kinematics_mode(
            &self.scratch.cell_e_voigt,
            cell_edot_opt,
            &self.scratch.edge_eps,
            edge_edot_opt,
            &self.scratch.cell_mel_sym,
            &self.scratch.cell_mel_rot,
            cell_drv_total_opt,
            true,
            ghost_mode,
            p_opt,
            &mut self.scratch.cell_sigma_norm,
            &mut self.scratch.edge_sigma_sym,
            &mut self.scratch.edge_sigma_rot,
        );

        let mut omega_lat_dot = Vec::new();
        self.grid
            .compute_cell_omega_lat(&state.vx, &state.vy, &state.vz, None, &mut omega_lat_dot);
        let mut sigma_edh = vec![[0.0_f64; 3]; nc];
        if self.grid.has_any_barnett
            && self.mode != FdmMechanicalModeIR::Quasistatic
            && mag_src.is_some()
        {
            let dm_dt_opt = (!state.dm_dt_mech.is_empty()).then_some(state.dm_dt_mech.as_slice());
            for c in 0..nc {
                sigma_edh[c] =
                    mag_src.cell_barnett_edh_stress(&self.grid, c, dm_dt_opt, omega_lat_dot[c]);
            }
        }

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
                            let p_drv = cell_drv_total_opt.map_or([0.0; 6], |d| d[c]);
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

                    for (axis, (faces, velocities)) in [
                        (&self.grid.faces_x, &state.vx), (&self.grid.faces_y, &state.vy),
                        (&self.grid.faces_z, &state.vz),
                    ].iter().enumerate().take(if is_ps2d { 2 } else { 3 }) {
                        let (lo, hi) = self.grid.cell_normal_faces(axis, ix, iy, iz);
                        for face in [lo, hi] {
                            if faces[face].active && !faces[face].is_dirichlet {
                                eden_kin_el[c] += 0.25 * mat.density * velocities[face].powi(2);
                            }
                        }
                    }
                }
            }
        }

        let e_el = self.grid.elastic_energy_and_density_with_pressure(
            &self.scratch.cell_e_voigt,
            &self.scratch.edge_eps,
            mag_src,
            cell_drv_opt,
            true,
            p_opt,
            Some(&mut eden_el),
        );
        let e_kin_el = self.grid.kinetic_energy(&state.vx, &state.vy, &state.vz);
        let pressure = if use_p {
            state.cell_pressure.clone()
        } else {
            let mut p_out = vec![0.0_f64; nc];
            for c in 0..nc {
                if self.grid.material_id_mask[c] != 0 {
                    let sn = self.scratch.cell_sigma_norm[c];
                    p_out[c] = -(sn[0] + sn[1] + sn[2]) / 3.0;
                }
            }
            p_out
        };

        let gl_strain_voigt: Vec<[f64; 6]> = eps_tensor
            .iter()
            .map(|e| [e[0], e[1], e[2], 2.0 * e[3], 2.0 * e[4], 2.0 * e[5]])
            .collect();
        let pk2_stress_voigt = sigma_tensor.clone();
        let pk1_stress_9: Vec<[f64; 9]> = sigma_tensor
            .iter()
            .map(|s| [s[0], s[5], s[4], s[5], s[1], s[3], s[4], s[3], s[2]])
            .collect();
        let h_piezo = if self.grid.piezo.is_some() {
            e_el + e_coup - e_elec
        } else {
            0.0
        };
        state.last_h_piezo = h_piezo;
        let (phi_e, e_field, d_field) = if self.grid.piezo.is_some() {
            (
                self.scratch.piezo_state.phi_e.clone(),
                self.scratch.piezo_state.e_field.clone(),
                self.scratch.piezo_state.d_field.clone(),
            )
        } else {
            (vec![0.0; nc], vec![[0.0; 3]; nc], vec![[0.0; 3]; nc])
        };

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
            omega_lat_dot,
            sigma_edh,
            pressure,
            gl_strain_voigt,
            pk2_stress_voigt,
            pk1_stress_9,
            phi_e,
            e_field,
            d_field,
            energies: MechanicalEnergySummary {
                e_el,
                e_mel: e_mel_total,
                e_kin_el,
                elastic_residual_norm: state.last_elastic_residual_norm,
                e_elec,
                h_piezo,
                gauss_residual_norm,
                max_abs_phi_e_v,
            },
        })
    }

    /// Expose `MU0` helper for downstream callers/probes.
    pub const fn mu0() -> f64 {
        MU0
    }
}

// ============================================================================
// Production Stage-Synchronized Adaptive DP45 & RK23 + Cubic Hermite Multirate
// (`03` §3.2, `0710` §3.1): shared by single-grid runner, multilayer runner, and probes!
// ============================================================================

/// Configuration for coupled adaptive `DP45` (`RK45`) / `RK23` + Cubic Hermite multirate stepping.
#[derive(Debug, Clone, Copy)]
pub struct CoupledMultirateStepConfig {
    pub atol_m: f64,
    pub rtol_m: f64,
    pub atol_u: f64,
    pub rtol_u: f64,
    /// When `true` (production default), projects the accepted final magnetization onto `S^2`.
    /// Intermediate RK stages are NEVER projected so exact 5th/3rd order convergence is preserved.
    pub renormalize_final_m: bool,
    /// When `true`, skips mechanical evolution (used for frozen-strain order-5 verification).
    pub freeze_mechanics: bool,
    /// When `true`, always commits the step regardless of `eta_total` (fixed-step mode / convergence sweep).
    pub force_accept: bool,
}

impl Default for CoupledMultirateStepConfig {
    fn default() -> Self {
        Self {
            atol_m: 1.0e-5,
            rtol_m: 1.0e-5,
            atol_u: 1.0e-18,
            rtol_u: 1.0e-5,
            renormalize_final_m: true,
            freeze_mechanics: false,
            force_accept: false,
        }
    }
}

/// Result of one coupled `DP45` or `RK23` + Cubic Hermite multirate trial step.
#[derive(Debug, Clone, Copy)]
pub struct CoupledMultirateStepOutcome {
    pub accepted: bool,
    pub eta_m: f64,
    pub eta_u: f64,
    pub eta_total: f64,
    pub fsal_reused: bool,
    pub rhs_evals: usize,
    pub max_spin_rotation_rad: f64,
}

/// Target mechanical driver for `step_dp45_hermite_coupled` / `step_rk23_hermite_coupled`.
pub enum CoupledMechanicsTarget<'a> {
    /// Single-grid magnetization mapped directly onto `mech_grid` (via `SingleGridMagneticMapping` or identity).
    SingleGrid {
        ani_mech: &'a [CellMagneticAnisotropy],
        mapping: Option<&'a SingleGridMagneticMapping>,
    },
    /// Flattened multilayer magnetization (`layer_offsets[l]..layer_offsets[l+1]` per layer).
    Multilayer {
        mapping: &'a MultilayerMagneticMapping,
        layer_offsets: &'a [usize],
    },
}

fn map_flat_m_to_single_mech(
    grid: &StaggeredVirieuxGrid,
    mapping: Option<&SingleGridMagneticMapping>,
    m: &[[f64; 3]],
    out: &mut Vec<[f64; 3]>,
) {
    if let Some(map) = mapping {
        map.map_aos_to_mech(grid, m, out);
    } else {
        out.resize(m.len(), [0.0; 3]);
        out.copy_from_slice(m);
    }
}

fn split_flat_layers<'a>(flat: &'a [[f64; 3]], offsets: &[usize]) -> Vec<&'a [[f64; 3]]> {
    (0..offsets.len().saturating_sub(1))
        .map(|l| &flat[offsets[l]..offsets[l + 1]])
        .collect()
}

fn map_flat_dm_dt_to_mech(
    grid: &StaggeredVirieuxGrid,
    target: &CoupledMechanicsTarget<'_>,
    flat_k: &[[f64; 3]],
    out: &mut Vec<[f64; 3]>,
) {
    match target {
        CoupledMechanicsTarget::SingleGrid { mapping, .. } => {
            map_flat_m_to_single_mech(grid, *mapping, flat_k, out);
        }
        CoupledMechanicsTarget::Multilayer {
            mapping,
            layer_offsets,
        } => {
            let layers = split_flat_layers(flat_k, layer_offsets);
            let nc = grid.cell_count();
            out.resize(nc, [0.0; 3]);
            out.fill([0.0; 3]);
            for c in 0..nc {
                let mut w_sum = 0.0_f64;
                let mut acc = [0.0_f64; 3];
                for ov in &mapping.table.cell_overlaps[c] {
                    let v = layers[ov.layer][ov.native_idx];
                    w_sum += ov.overlap_vol;
                    acc[0] += ov.overlap_vol * v[0];
                    acc[1] += ov.overlap_vol * v[1];
                    acc[2] += ov.overlap_vol * v[2];
                }
                if w_sum > 0.0 {
                    out[c] = [acc[0] / w_sum, acc[1] / w_sum, acc[2] / w_sum];
                }
            }
        }
    }
}

fn lin_comb_m(base: &[[f64; 3]], h: f64, terms: &[(&[[f64; 3]], f64)], out: &mut Vec<[f64; 3]>) {
    out.resize(base.len(), [0.0; 3]);
    out.copy_from_slice(base);
    for &(k, w) in terms {
        if w == 0.0 {
            continue;
        }
        let s = h * w;
        for (dst, kv) in out.iter_mut().zip(k.iter()) {
            dst[0] += s * kv[0];
            dst[1] += s * kv[1];
            dst[2] += s * kv[2];
        }
    }
}

fn normalize_active_m(m: &mut [[f64; 3]], active_mask: Option<&[bool]>) {
    for (i, v) in m.iter_mut().enumerate() {
        if active_mask.is_some_and(|mask| !mask.get(i).copied().unwrap_or(false)) {
            *v = [0.0; 3];
            continue;
        }
        let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        if n > 1.0e-30 {
            v[0] /= n;
            v[1] /= n;
            v[2] /= n;
        }
    }
}

fn max_spin_rotation_rad(
    m_old: &[[f64; 3]],
    m_new: &[[f64; 3]],
    active_mask: Option<&[bool]>,
) -> f64 {
    let mut max_ang = 0.0_f64;
    for (i, (a, b)) in m_old.iter().zip(m_new.iter()).enumerate() {
        if active_mask.is_some_and(|mask| !mask.get(i).copied().unwrap_or(false)) {
            continue;
        }
        let na = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
        let nb = (b[0] * b[0] + b[1] * b[1] + b[2] * b[2]).sqrt();
        if na <= 1.0e-30 || nb <= 1.0e-30 {
            continue;
        }
        let dot = ((a[0] * b[0] + a[1] * b[1] + a[2] * b[2]) / (na * nb)).clamp(-1.0, 1.0);
        max_ang = max_ang.max(dot.acos());
    }
    max_ang
}

/// Execute ONE production stage-synchronized adaptive **Dormand–Prince 5(4) (`DP45`) + Cubic Hermite**
/// coupled magnetoelastic step (`03` §3.2, `0710` §3.1):
/// - Reuses FSAL `k1` from the previous accepted (or rejected) step whenever available;
/// - Advances mechanical predictor state across stages `c_2..c_6` using the linear trajectory `m_n + theta * h * k1`;
/// - Executes the mandatory Cubic Hermite corrector BEFORE FSAL stage `k_7`, measuring `eta_u`;
/// - Computes embedded 4th-order magnetic error `eta_m` and controls `eta_total = max(eta_m, eta_u)`;
/// - Performs transactional `StaggeredMechanicalState` rollback on rejected steps and exact FSAL carry-over on accepted steps!
#[allow(clippy::too_many_arguments)]
pub fn step_dp45_hermite_coupled<FRhs>(
    engine: &mut FdmCpuElastodynamicsEngine,
    mech_state: &mut StaggeredMechanicalState,
    m: &mut [[f64; 3]],
    active_mask: Option<&[bool]>,
    fsal_k1: &mut Option<Vec<[f64; 3]>>,
    target: &CoupledMechanicsTarget<'_>,
    t_s: f64,
    h: f64,
    cfg: CoupledMultirateStepConfig,
    mut eval_llg_rhs: FRhs,
) -> Result<CoupledMultirateStepOutcome, EngineError>
where
    FRhs: FnMut(
        &mut FdmCpuElastodynamicsEngine,
        &mut StaggeredMechanicalState,
        &[[f64; 3]],
        f64,
        &mut [[f64; 3]],
    ) -> Result<(), EngineError>,
{
    const C: [f64; 7] = [0.0, 1.0 / 5.0, 3.0 / 10.0, 4.0 / 5.0, 8.0 / 9.0, 1.0, 1.0];
    const A21: f64 = 1.0 / 5.0;
    const A3: [f64; 2] = [3.0 / 40.0, 9.0 / 40.0];
    const A4: [f64; 3] = [44.0 / 45.0, -56.0 / 15.0, 32.0 / 9.0];
    const A5: [f64; 4] = [
        19372.0 / 6561.0,
        -25360.0 / 2187.0,
        64448.0 / 6561.0,
        -212.0 / 729.0,
    ];
    const A6: [f64; 5] = [
        9017.0 / 3168.0,
        -355.0 / 33.0,
        46732.0 / 5247.0,
        49.0 / 176.0,
        -5103.0 / 18656.0,
    ];
    const B: [f64; 6] = [
        35.0 / 384.0,
        0.0,
        500.0 / 1113.0,
        125.0 / 192.0,
        -2187.0 / 6784.0,
        11.0 / 84.0,
    ];
    // Embedded error weights E = B - B_hat (Dormand–Prince 5(4)):
    const E: [f64; 7] = [
        71.0 / 57600.0,
        0.0,
        -71.0 / 16695.0,
        71.0 / 1920.0,
        -17253.0 / 339200.0,
        22.0 / 525.0,
        -1.0 / 40.0,
    ];

    let n = m.len();
    let mut rhs_evals = 0usize;
    let (k1, fsal_reused) = if let Some(cached) = fsal_k1.take().filter(|v| v.len() == n) {
        (cached, true)
    } else {
        let mut k = vec![[0.0; 3]; n];
        eval_llg_rhs(engine, mech_state, m, t_s, &mut k)?;
        rhs_evals += 1;
        (k, false)
    };

    let mech_pre = mech_state.clone();
    let mut mech_pred = mech_pre.clone();
    let mut m_stage = vec![[0.0; 3]; n];
    let mut m_a = vec![[0.0; 3]; n];
    let mut m_b = vec![[0.0; 3]; n];
    let mut m_mech_a = Vec::new();
    let mut m_mech_b = Vec::new();

    let advance_pred = |eng: &mut FdmCpuElastodynamicsEngine,
                        st: &mut StaggeredMechanicalState,
                        th0: f64,
                        th1: f64,
                        ma: &mut Vec<[f64; 3]>,
                        mb: &mut Vec<[f64; 3]>,
                        mma: &mut Vec<[f64; 3]>,
                        mmb: &mut Vec<[f64; 3]>|
     -> Result<(), EngineError> {
        if cfg.freeze_mechanics || eng.mode == FdmMechanicalModeIR::PrescribedStrain {
            return Ok(());
        }
        if eng.grid.has_any_barnett {
            map_flat_dm_dt_to_mech(&eng.grid, target, &k1, &mut st.dm_dt_mech);
        }
        lin_comb_m(m, h, &[(&k1, th0)], ma);
        lin_comb_m(m, h, &[(&k1, th1)], mb);
        match target {
            CoupledMechanicsTarget::SingleGrid { ani_mech, mapping } => {
                map_flat_m_to_single_mech(&eng.grid, *mapping, ma, mma);
                map_flat_m_to_single_mech(&eng.grid, *mapping, mb, mmb);
                eng.advance_stage_subcycled(
                    st,
                    t_s + th0 * h,
                    (th1 - th0) * h,
                    Some(mma),
                    Some(mmb),
                    Some(*ani_mech),
                )
            }
            CoupledMechanicsTarget::Multilayer {
                mapping,
                layer_offsets,
            } => {
                let la = split_flat_layers(ma, layer_offsets);
                let lb = split_flat_layers(mb, layer_offsets);
                eng.advance_stage_subcycled_multilayer(
                    st,
                    mapping,
                    t_s + th0 * h,
                    (th1 - th0) * h,
                    &la,
                    &lb,
                )
            }
        }
    };

    let is_quasistatic = engine.mode == FdmMechanicalModeIR::Quasistatic;
    let solve_qs_stage = |eng: &mut FdmCpuElastodynamicsEngine,
                          st: &mut StaggeredMechanicalState,
                          m_flat: &[[f64; 3]],
                          t_eval: f64,
                          mma: &mut Vec<[f64; 3]>|
     -> Result<(), EngineError> {
        if cfg.freeze_mechanics {
            return Ok(());
        }
        match target {
            CoupledMechanicsTarget::SingleGrid { ani_mech, mapping } => {
                map_flat_m_to_single_mech(&eng.grid, *mapping, m_flat, mma);
                eng.solve_quasistatic(st, Some(mma), Some(*ani_mech), t_eval)?;
                Ok(())
            }
            CoupledMechanicsTarget::Multilayer {
                mapping,
                layer_offsets,
            } => {
                let layers = split_flat_layers(m_flat, layer_offsets);
                eng.solve_quasistatic_multilayer(st, mapping, &layers, t_eval)?;
                Ok(())
            }
        }
    };

    // Stage 2 at c2
    lin_comb_m(m, h, &[(&k1, A21)], &mut m_stage);
    if is_quasistatic {
        solve_qs_stage(engine, &mut mech_pred, &m_stage, t_s + C[1] * h, &mut m_mech_a)?;
    } else {
        advance_pred(engine, &mut mech_pred, C[0], C[1], &mut m_a, &mut m_b, &mut m_mech_a, &mut m_mech_b)?;
    }
    let mut k2 = vec![[0.0; 3]; n];
    eval_llg_rhs(engine, &mut mech_pred, &m_stage, t_s + C[1] * h, &mut k2)?;
    rhs_evals += 1;

    // Stage 3 at c3
    lin_comb_m(m, h, &[(&k1, A3[0]), (&k2, A3[1])], &mut m_stage);
    if is_quasistatic {
        solve_qs_stage(engine, &mut mech_pred, &m_stage, t_s + C[2] * h, &mut m_mech_a)?;
    } else {
        advance_pred(engine, &mut mech_pred, C[1], C[2], &mut m_a, &mut m_b, &mut m_mech_a, &mut m_mech_b)?;
    }
    let mut k3 = vec![[0.0; 3]; n];
    eval_llg_rhs(engine, &mut mech_pred, &m_stage, t_s + C[2] * h, &mut k3)?;
    rhs_evals += 1;

    // Stage 4 at c4
    lin_comb_m(m, h, &[(&k1, A4[0]), (&k2, A4[1]), (&k3, A4[2])], &mut m_stage);
    if is_quasistatic {
        solve_qs_stage(engine, &mut mech_pred, &m_stage, t_s + C[3] * h, &mut m_mech_a)?;
    } else {
        advance_pred(engine, &mut mech_pred, C[2], C[3], &mut m_a, &mut m_b, &mut m_mech_a, &mut m_mech_b)?;
    }
    let mut k4 = vec![[0.0; 3]; n];
    eval_llg_rhs(engine, &mut mech_pred, &m_stage, t_s + C[3] * h, &mut k4)?;
    rhs_evals += 1;

    // Stage 5 at c5
    lin_comb_m(
        m,
        h,
        &[(&k1, A5[0]), (&k2, A5[1]), (&k3, A5[2]), (&k4, A5[3])],
        &mut m_stage,
    );
    if is_quasistatic {
        solve_qs_stage(engine, &mut mech_pred, &m_stage, t_s + C[4] * h, &mut m_mech_a)?;
    } else {
        advance_pred(engine, &mut mech_pred, C[3], C[4], &mut m_a, &mut m_b, &mut m_mech_a, &mut m_mech_b)?;
    }
    let mut k5 = vec![[0.0; 3]; n];
    eval_llg_rhs(engine, &mut mech_pred, &m_stage, t_s + C[4] * h, &mut k5)?;
    rhs_evals += 1;

    // Stage 6 at c6 = 1
    let mut m6 = vec![[0.0; 3]; n];
    lin_comb_m(
        m,
        h,
        &[
            (&k1, A6[0]),
            (&k2, A6[1]),
            (&k3, A6[2]),
            (&k4, A6[3]),
            (&k5, A6[4]),
        ],
        &mut m6,
    );
    if is_quasistatic {
        solve_qs_stage(engine, &mut mech_pred, &m6, t_s + C[5] * h, &mut m_mech_a)?;
    } else {
        advance_pred(engine, &mut mech_pred, C[4], C[5], &mut m_a, &mut m_b, &mut m_mech_a, &mut m_mech_b)?;
    }
    let mut k6 = vec![[0.0; 3]; n];
    eval_llg_rhs(engine, &mut mech_pred, &m6, t_s + C[5] * h, &mut k6)?;
    rhs_evals += 1;

    // 5th-order candidate m_next
    let mut m_next = vec![[0.0; 3]; n];
    lin_comb_m(
        m,
        h,
        &[
            (&k1, B[0]),
            (&k2, B[1]),
            (&k3, B[2]),
            (&k4, B[3]),
            (&k5, B[4]),
            (&k6, B[5]),
        ],
        &mut m_next,
    );
    if cfg.renormalize_final_m {
        normalize_active_m(&mut m_next, active_mask);
    }

    // Mandatory Cubic Hermite Corrector (elastodynamics) OR exact equilibrium at m_next (Quasistatic)
    // BEFORE FSAL Stage K_7 (`03:679-685`)!
    let mut mech_corr = mech_pre.clone();
    let eta_u = if cfg.freeze_mechanics || engine.mode == FdmMechanicalModeIR::PrescribedStrain {
        0.0
    } else if is_quasistatic {
        mech_corr = mech_pred.clone();
        solve_qs_stage(engine, &mut mech_corr, &m_next, t_s + h, &mut m_mech_a)?;
        0.0
    } else {
        let h_dm0: Vec<[f64; 3]> = k1.iter().map(|v| [h * v[0], h * v[1], h * v[2]]).collect();
        let h_dm1: Vec<[f64; 3]> = k6.iter().map(|v| [h * v[0], h * v[1], h * v[2]]).collect();
        match target {
            CoupledMechanicsTarget::SingleGrid { ani_mech, mapping } => {
                let mut m0_m = Vec::new();
                let mut d0_m = Vec::new();
                let mut m6_m = Vec::new();
                let mut d1_m = Vec::new();
                map_flat_m_to_single_mech(&engine.grid, *mapping, m, &mut m0_m);
                map_flat_m_to_single_mech(&engine.grid, *mapping, &h_dm0, &mut d0_m);
                map_flat_m_to_single_mech(&engine.grid, *mapping, &m6, &mut m6_m);
                map_flat_m_to_single_mech(&engine.grid, *mapping, &h_dm1, &mut d1_m);
                engine.advance_hermite_corrector_on_stages(
                    &mech_pre,
                    &mech_pred,
                    &mut mech_corr,
                    t_s,
                    h,
                    &C[..6],
                    &m0_m,
                    &d0_m,
                    &m6_m,
                    &d1_m,
                    Some(*ani_mech),
                    cfg.atol_u,
                    cfg.rtol_u,
                )?
            }
            CoupledMechanicsTarget::Multilayer {
                mapping,
                layer_offsets,
            } => {
                let lm0 = split_flat_layers(m, layer_offsets);
                let ld0 = split_flat_layers(&h_dm0, layer_offsets);
                let lm6 = split_flat_layers(&m6, layer_offsets);
                let ld1 = split_flat_layers(&h_dm1, layer_offsets);
                engine.advance_hermite_corrector_multilayer_on_stages(
                    &mech_pre,
                    &mech_pred,
                    &mut mech_corr,
                    mapping,
                    t_s,
                    h,
                    &C[..6],
                    &lm0,
                    &ld0,
                    &lm6,
                    &ld1,
                    cfg.atol_u,
                    cfg.rtol_u,
                )?
            }
        }
    };

    // FSAL Stage K_7 evaluated at (m_next, mech_corr, t_s + h)
    let mut k7 = vec![[0.0; 3]; n];
    eval_llg_rhs(engine, &mut mech_corr, &m_next, t_s + h, &mut k7)?;
    rhs_evals += 1;

    // Embedded 4th-order magnetic error norm eta_m
    let mut eta_m = 0.0_f64;
    for i in 0..n {
        if active_mask.is_some_and(|mask| !mask.get(i).copied().unwrap_or(false)) {
            continue;
        }
        for a in 0..3 {
            let err = h
                * (E[0] * k1[i][a]
                    + E[2] * k3[i][a]
                    + E[3] * k4[i][a]
                    + E[4] * k5[i][a]
                    + E[5] * k6[i][a]
                    + E[6] * k7[i][a]);
            let scale = cfg.atol_m + cfg.rtol_m * m[i][a].abs().max(m_next[i][a].abs());
            eta_m = eta_m.max(err.abs() / scale.max(1.0e-30));
        }
    }

    let eta_total = eta_m.max(eta_u);
    let max_rot = max_spin_rotation_rad(m, &m_next, active_mask);
    let accepted = cfg.force_accept || (eta_total.is_finite() && eta_total <= 1.0);

    if accepted {
        if engine.grid.has_any_barnett {
            map_flat_dm_dt_to_mech(&engine.grid, target, &k7, &mut mech_corr.dm_dt_mech);
        }
        m.copy_from_slice(&m_next);
        *mech_state = mech_corr;
        *fsal_k1 = Some(k7);
    } else {
        // Transactional rollback: mechanical state returns strictly to mech_pre; keep k1 for retry!
        *mech_state = mech_pre;
        *fsal_k1 = Some(k1);
    }

    Ok(CoupledMultirateStepOutcome {
        accepted,
        eta_m,
        eta_u,
        eta_total,
        fsal_reused,
        rhs_evals,
        max_spin_rotation_rad: max_rot,
    })
}

/// Execute ONE production stage-synchronized adaptive **Bogacki–Shampine 3(2) (`RK23`) + Cubic Hermite**
/// coupled magnetoelastic step with exact FSAL stage-4 reuse and transactional rollback.
#[allow(clippy::too_many_arguments)]
pub fn step_rk23_hermite_coupled<FRhs>(
    engine: &mut FdmCpuElastodynamicsEngine,
    mech_state: &mut StaggeredMechanicalState,
    m: &mut [[f64; 3]],
    active_mask: Option<&[bool]>,
    fsal_k1: &mut Option<Vec<[f64; 3]>>,
    target: &CoupledMechanicsTarget<'_>,
    t_s: f64,
    h: f64,
    cfg: CoupledMultirateStepConfig,
    mut eval_llg_rhs: FRhs,
) -> Result<CoupledMultirateStepOutcome, EngineError>
where
    FRhs: FnMut(
        &mut FdmCpuElastodynamicsEngine,
        &mut StaggeredMechanicalState,
        &[[f64; 3]],
        f64,
        &mut [[f64; 3]],
    ) -> Result<(), EngineError>,
{
    const C: [f64; 4] = [0.0, 0.5, 0.75, 1.0];
    const B: [f64; 3] = [2.0 / 9.0, 1.0 / 3.0, 4.0 / 9.0];
    // Embedded error weights E = B - B_hat (Bogacki–Shampine 3(2)):
    const E: [f64; 4] = [-5.0 / 72.0, 1.0 / 12.0, 1.0 / 9.0, -1.0 / 8.0];

    let n = m.len();
    let mut rhs_evals = 0usize;
    let (k1, fsal_reused) = if let Some(cached) = fsal_k1.take().filter(|v| v.len() == n) {
        (cached, true)
    } else {
        let mut k = vec![[0.0; 3]; n];
        eval_llg_rhs(engine, mech_state, m, t_s, &mut k)?;
        rhs_evals += 1;
        (k, false)
    };

    let mech_pre = mech_state.clone();
    let mut mech_pred = mech_pre.clone();
    let mut m_stage = vec![[0.0; 3]; n];
    let mut m_a = vec![[0.0; 3]; n];
    let mut m_b = vec![[0.0; 3]; n];
    let mut m_mech_a = Vec::new();
    let mut m_mech_b = Vec::new();

    let advance_pred = |eng: &mut FdmCpuElastodynamicsEngine,
                        st: &mut StaggeredMechanicalState,
                        th0: f64,
                        th1: f64,
                        ma: &mut Vec<[f64; 3]>,
                        mb: &mut Vec<[f64; 3]>,
                        mma: &mut Vec<[f64; 3]>,
                        mmb: &mut Vec<[f64; 3]>|
     -> Result<(), EngineError> {
        if cfg.freeze_mechanics || eng.mode == FdmMechanicalModeIR::PrescribedStrain {
            return Ok(());
        }
        if eng.grid.has_any_barnett {
            map_flat_dm_dt_to_mech(&eng.grid, target, &k1, &mut st.dm_dt_mech);
        }
        lin_comb_m(m, h, &[(&k1, th0)], ma);
        lin_comb_m(m, h, &[(&k1, th1)], mb);
        match target {
            CoupledMechanicsTarget::SingleGrid { ani_mech, mapping } => {
                map_flat_m_to_single_mech(&eng.grid, *mapping, ma, mma);
                map_flat_m_to_single_mech(&eng.grid, *mapping, mb, mmb);
                eng.advance_stage_subcycled(
                    st,
                    t_s + th0 * h,
                    (th1 - th0) * h,
                    Some(mma),
                    Some(mmb),
                    Some(*ani_mech),
                )
            }
            CoupledMechanicsTarget::Multilayer {
                mapping,
                layer_offsets,
            } => {
                let la = split_flat_layers(ma, layer_offsets);
                let lb = split_flat_layers(mb, layer_offsets);
                eng.advance_stage_subcycled_multilayer(
                    st,
                    mapping,
                    t_s + th0 * h,
                    (th1 - th0) * h,
                    &la,
                    &lb,
                )
            }
        }
    };

    let is_quasistatic = engine.mode == FdmMechanicalModeIR::Quasistatic;
    let solve_qs_stage = |eng: &mut FdmCpuElastodynamicsEngine,
                          st: &mut StaggeredMechanicalState,
                          m_flat: &[[f64; 3]],
                          t_eval: f64,
                          mma: &mut Vec<[f64; 3]>|
     -> Result<(), EngineError> {
        if cfg.freeze_mechanics {
            return Ok(());
        }
        match target {
            CoupledMechanicsTarget::SingleGrid { ani_mech, mapping } => {
                map_flat_m_to_single_mech(&eng.grid, *mapping, m_flat, mma);
                eng.solve_quasistatic(st, Some(mma), Some(*ani_mech), t_eval)?;
                Ok(())
            }
            CoupledMechanicsTarget::Multilayer {
                mapping,
                layer_offsets,
            } => {
                let layers = split_flat_layers(m_flat, layer_offsets);
                eng.solve_quasistatic_multilayer(st, mapping, &layers, t_eval)?;
                Ok(())
            }
        }
    };

    // Stage 2 at c2 = 1/2
    lin_comb_m(m, h, &[(&k1, 0.5)], &mut m_stage);
    if is_quasistatic {
        solve_qs_stage(engine, &mut mech_pred, &m_stage, t_s + C[1] * h, &mut m_mech_a)?;
    } else {
        advance_pred(engine, &mut mech_pred, C[0], C[1], &mut m_a, &mut m_b, &mut m_mech_a, &mut m_mech_b)?;
    }
    let mut k2 = vec![[0.0; 3]; n];
    eval_llg_rhs(engine, &mut mech_pred, &m_stage, t_s + C[1] * h, &mut k2)?;
    rhs_evals += 1;

    // Stage 3 at c3 = 3/4
    lin_comb_m(m, h, &[(&k2, 0.75)], &mut m_stage);
    if is_quasistatic {
        solve_qs_stage(engine, &mut mech_pred, &m_stage, t_s + C[2] * h, &mut m_mech_a)?;
    } else {
        advance_pred(engine, &mut mech_pred, C[1], C[2], &mut m_a, &mut m_b, &mut m_mech_a, &mut m_mech_b)?;
    }
    let mut k3 = vec![[0.0; 3]; n];
    eval_llg_rhs(engine, &mut mech_pred, &m_stage, t_s + C[2] * h, &mut k3)?;
    rhs_evals += 1;

    // Assemble 3rd-order candidate m_next
    let mut m_next = vec![[0.0; 3]; n];
    lin_comb_m(m, h, &[(&k1, B[0]), (&k2, B[1]), (&k3, B[2])], &mut m_next);
    if cfg.renormalize_final_m {
        normalize_active_m(&mut m_next, active_mask);
    }

    // Cubic Hermite corrector (elastodynamics) OR exact equilibrium at m_next (Quasistatic) before FSAL k4
    let mut mech_corr = mech_pre.clone();
    let eta_u = if cfg.freeze_mechanics || engine.mode == FdmMechanicalModeIR::PrescribedStrain {
        0.0
    } else if is_quasistatic {
        mech_corr = mech_pred.clone();
        solve_qs_stage(engine, &mut mech_corr, &m_next, t_s + h, &mut m_mech_a)?;
        0.0
    } else {
        advance_pred(engine, &mut mech_pred, C[2], C[3], &mut m_a, &mut m_b, &mut m_mech_a, &mut m_mech_b)?;
        let mut k_end_pred = vec![[0.0; 3]; n];
        eval_llg_rhs(engine, &mut mech_pred, &m_next, t_s + h, &mut k_end_pred)?;
        rhs_evals += 1;
        let h_dm0: Vec<[f64; 3]> = k1.iter().map(|v| [h * v[0], h * v[1], h * v[2]]).collect();
        let h_dm1: Vec<[f64; 3]> = k_end_pred
            .iter()
            .map(|v| [h * v[0], h * v[1], h * v[2]])
            .collect();
        match target {
            CoupledMechanicsTarget::SingleGrid { ani_mech, mapping } => {
                let mut m0_m = Vec::new();
                let mut d0_m = Vec::new();
                let mut m1_m = Vec::new();
                let mut d1_m = Vec::new();
                map_flat_m_to_single_mech(&engine.grid, *mapping, m, &mut m0_m);
                map_flat_m_to_single_mech(&engine.grid, *mapping, &h_dm0, &mut d0_m);
                map_flat_m_to_single_mech(&engine.grid, *mapping, &m_next, &mut m1_m);
                map_flat_m_to_single_mech(&engine.grid, *mapping, &h_dm1, &mut d1_m);
                engine.advance_hermite_corrector_on_stages(
                    &mech_pre,
                    &mech_pred,
                    &mut mech_corr,
                    t_s,
                    h,
                    &C,
                    &m0_m,
                    &d0_m,
                    &m1_m,
                    &d1_m,
                    Some(*ani_mech),
                    cfg.atol_u,
                    cfg.rtol_u,
                )?
            }
            CoupledMechanicsTarget::Multilayer {
                mapping,
                layer_offsets,
            } => {
                let lm0 = split_flat_layers(m, layer_offsets);
                let ld0 = split_flat_layers(&h_dm0, layer_offsets);
                let lm1 = split_flat_layers(&m_next, layer_offsets);
                let ld1 = split_flat_layers(&h_dm1, layer_offsets);
                engine.advance_hermite_corrector_multilayer_on_stages(
                    &mech_pre,
                    &mech_pred,
                    &mut mech_corr,
                    mapping,
                    t_s,
                    h,
                    &C,
                    &lm0,
                    &ld0,
                    &lm1,
                    &ld1,
                    cfg.atol_u,
                    cfg.rtol_u,
                )?
            }
        }
    };

    // Exact FSAL stage K_4 at (m_next, mech_corr, t_s + h)
    let mut k4 = vec![[0.0; 3]; n];
    eval_llg_rhs(engine, &mut mech_corr, &m_next, t_s + h, &mut k4)?;
    rhs_evals += 1;

    let mut eta_m = 0.0_f64;
    for i in 0..n {
        if active_mask.is_some_and(|mask| !mask.get(i).copied().unwrap_or(false)) {
            continue;
        }
        for a in 0..3 {
            let err = h * (E[0] * k1[i][a] + E[1] * k2[i][a] + E[2] * k3[i][a] + E[3] * k4[i][a]);
            let scale = cfg.atol_m + cfg.rtol_m * m[i][a].abs().max(m_next[i][a].abs());
            eta_m = eta_m.max(err.abs() / scale.max(1.0e-30));
        }
    }

    let eta_total = eta_m.max(eta_u);
    let max_rot = max_spin_rotation_rad(m, &m_next, active_mask);
    let accepted = cfg.force_accept || (eta_total.is_finite() && eta_total <= 1.0);

    if accepted {
        if engine.grid.has_any_barnett {
            map_flat_dm_dt_to_mech(&engine.grid, target, &k4, &mut mech_corr.dm_dt_mech);
        }
        m.copy_from_slice(&m_next);
        *mech_state = mech_corr;
        *fsal_k1 = Some(k4);
    } else {
        *mech_state = mech_pre;
        *fsal_k1 = Some(k1);
    }

    Ok(CoupledMultirateStepOutcome {
        accepted,
        eta_m,
        eta_u,
        eta_total,
        fsal_reused,
        rhs_evals,
        max_spin_rotation_rad: max_rot,
    })
}
