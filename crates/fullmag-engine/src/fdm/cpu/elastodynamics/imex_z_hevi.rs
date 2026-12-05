//! Horizontally Explicit, Vertically Implicit (`IMEX-z HEVI`, `beta_z = 1/2`)
//! elastodynamics integrator with adaptive `alpha_z >= 1`, `alpha_kv_z >= 2`,
//! scalar per-column Thomas (`LDL^T` + cyclic Sherman–Morrison for periodic `z`),
//! and 2-stage trapezoidal predictor–corrector `PC2` on `C_KV,rem` (`03` §3.3.A, `0710` §3.2).

use fullmag_ir::FdmMechanicalLayoutIR;

use crate::EngineError;

use super::absorbers_and_drives::{
    AcousticDriveEvaluator, AdeCfsPmlEngine, AdeCfsPmlState, PerObjectAblDamping,
    ThermalMechanicalBath,
};
use super::boundary_closure::{
    solve_boundary_ghost_closure_v21, solve_boundary_ghost_closure_with_source, Bdf2SurfaceHistory,
    GhostClosureConfig, ViscoelasticGhostStep,
};
use super::staggered_grid::{
    CellMagneticAnisotropy, EdgeClosureKind, EdgeFamily, ElasticStiffnessMode,
    MechanicalMagneticSource, StaggeredVirieuxGrid,
};
use super::verlet_multirate::{evaluate_total_forces_v21, ForceEvalScratch};

/// Persistent `u^{n-1}` history buffer for 2-step `IMEX-z HEVI` (`PC2`).
#[derive(Debug, Clone, Default)]
pub struct ImexZHistory {
    pub initialized: bool,
    pub last_dt: f64,
    pub ux_prev: Vec<f64>,
    pub uy_prev: Vec<f64>,
    pub uz_prev: Vec<f64>,
}

impl ImexZHistory {
    pub fn zeros(n_fx: usize, n_fy: usize, n_fz: usize) -> Self {
        Self {
            initialized: false,
            last_dt: 0.0,
            ux_prev: vec![0.0; n_fx],
            uy_prev: vec![0.0; n_fy],
            uz_prev: vec![0.0; n_fz],
        }
    }

    pub fn invalidate(&mut self) {
        self.initialized = false;
        self.last_dt = 0.0;
    }
}

/// Solve an SPD tridiagonal linear system `A x = b` of length `n` in `O(n)` via Thomas algorithm.
/// `diag[i]` = main diagonal `A_{i,i} > 0`, `off[i]` = sub/super-diagonal `A_{i,i+1} = A_{i+1,i}` (`len == n - 1`).
pub fn solve_tridiagonal_spd(diag: &[f64], off: &[f64], rhs: &[f64], out: &mut [f64]) {
    let n = diag.len();
    if n == 0 {
        return;
    }
    if n == 1 {
        out[0] = if diag[0].abs() > 1.0e-300 {
            rhs[0] / diag[0]
        } else {
            0.0
        };
        return;
    }
    // LDL^T factorization without pivoting (strictly SPD).
    let mut d_inv = vec![0.0_f64; n];
    let mut l_sub = vec![0.0_f64; n - 1];
    let mut y = vec![0.0_f64; n];

    let d0 = diag[0].max(1.0e-300);
    d_inv[0] = 1.0 / d0;
    y[0] = rhs[0];

    for i in 1..n {
        let li = off[i - 1] * d_inv[i - 1];
        l_sub[i - 1] = li;
        let di = (diag[i] - li * off[i - 1]).max(1.0e-300);
        d_inv[i] = 1.0 / di;
        y[i] = rhs[i] - li * y[i - 1];
    }

    out[n - 1] = y[n - 1] * d_inv[n - 1];
    for i in (0..(n - 1)).rev() {
        out[i] = y[i] * d_inv[i] - l_sub[i] * out[i + 1];
    }
}

/// Solve a cyclic (periodic) SPD tridiagonal system where `wrap` couples index `0` and `n - 1`
/// via exact Sherman–Morrison formula.
pub fn solve_cyclic_tridiagonal_spd(
    diag: &[f64],
    off: &[f64],
    wrap: f64,
    rhs: &[f64],
    out: &mut [f64],
) {
    let n = diag.len();
    if n <= 2 || wrap == 0.0 {
        let d = diag.to_vec();
        let mut o = off.to_vec();
        if n == 2 && wrap != 0.0 {
            o[0] += wrap;
        }
        solve_tridiagonal_spd(&d, &o, rhs, out);
        return;
    }
    // Perturb corner entries by gamma = -diag[0] (or positive shift |wrap| to preserve SPD!).
    // Write A = A_tilde + u v^T with u = [alpha, 0, ..., wrap/alpha]^T, v = [1, 0, ..., wrap/alpha * (1/alpha)?]
    // Even simpler for symmetric wrap (usually wrap < 0): choose s = |wrap| > 0:
    // A = A_tilde + s * u u^T with u = [1, 0, ..., sign(wrap)]? Check:
    // If wrap < 0: u = [1, 0, ..., -1] => s * u u^T has +s on (0,0), (n-1,n-1) and -s = wrap on (0, n-1), (n-1, 0).
    // Wait: subtracting s from diag[0] and diag[n-1] could hurt SPD only if mass=0; instead with u=[1,0,...,+1]
    // and A = A_tilde - s * u u^T? No, let's use positive-preserving:
    // A_tilde = A + |wrap| * (e_0 + sgn*e_{n-1})(e_0 + sgn*e_{n-1})^T -> strictly MORE SPD!
    // Wait: if wrap < 0, sgn = +1: (e_0 + e_{n-1})(e_0 + e_{n-1})^T has +|wrap| on (0, n-1) cancelling wrap!
    // So A = A_tilde - |wrap| * u u^T where A_tilde has diag[0]+|wrap|, diag[n-1]+|wrap|, wrap=0!
    let s = wrap.abs();
    let sgn = if wrap < 0.0 { 1.0 } else { -1.0 };
    let mut d_tilde = diag.to_vec();
    d_tilde[0] += s;
    d_tilde[n - 1] += s;

    let mut y = vec![0.0_f64; n];
    let mut z = vec![0.0_f64; n];
    let mut u = vec![0.0_f64; n];
    u[0] = 1.0;
    u[n - 1] = sgn;

    solve_tridiagonal_spd(&d_tilde, off, rhs, &mut y);
    solve_tridiagonal_spd(&d_tilde, off, &u, &mut z);

    // A = A_tilde - s * u u^T => x = y + (s * (u^T y) / (1 - s * (u^T z))) * z
    let uy = y[0] + sgn * y[n - 1];
    let uz = z[0] + sgn * z[n - 1];
    let denom = (1.0 - s * uz).max(1.0e-300);
    let fac = (s * uy) / denom;
    for i in 0..n {
        out[i] = y[i] + fac * z[i];
    }
}

/// Precomputed per-column vertical stiffness `K_z^imp` and viscosity `C_KV,z^imp` coefficients
/// for `u_x`, `u_y`, `u_z`.
#[derive(Debug, Clone)]
pub struct VerticalImexOperators {
    /// For each x-face column `(ix, iy)` of length `nz`:
    /// `kx_diag[col][iz]`, `kx_off[col][iz]` (connecting `iz` to `iz+1`), `kx_wrap[col]` (if periodic z).
    pub kx_cols: Vec<ColumnTridiag>,
    pub cx_cols: Vec<ColumnTridiag>,
    pub ky_cols: Vec<ColumnTridiag>,
    pub cy_cols: Vec<ColumnTridiag>,
    pub kz_cols: Vec<ColumnTridiag>,
    pub cz_cols: Vec<ColumnTridiag>,
}

#[derive(Debug, Clone)]
pub struct ColumnTridiag {
    pub diag: Vec<f64>,
    pub off: Vec<f64>,
    pub wrap: f64,
}

impl ColumnTridiag {
    fn zeros(n: usize) -> Self {
        Self {
            diag: vec![0.0; n],
            off: vec![0.0; n.saturating_sub(1)],
            wrap: 0.0,
        }
    }

    fn apply_into(&self, x: &[f64], y: &mut [f64]) {
        let n = self.diag.len();
        for i in 0..n {
            let mut sum = self.diag[i] * x[i];
            if i > 0 {
                sum += self.off[i - 1] * x[i - 1];
            }
            if i + 1 < n {
                sum += self.off[i] * x[i + 1];
            }
            y[i] = sum;
        }
        if n > 2 && self.wrap != 0.0 {
            y[0] += self.wrap * x[n - 1];
            y[n - 1] += self.wrap * x[0];
        } else if n == 2 && self.wrap != 0.0 {
            y[0] += self.wrap * x[1];
            y[1] += self.wrap * x[0];
        }
    }
}

impl VerticalImexOperators {
    /// Build exact symmetric positive semi-definite vertical implicit operators
    /// `K_z^imp` (with `alpha_z >= 1`) and `C_KV,z^imp` (with `alpha_kv_z >= 2`) for all columns.
    pub fn build(grid: &StaggeredVirieuxGrid) -> Self {
        let inv_dz2 = 1.0 / (grid.cell_m[2] * grid.cell_m[2]);
        let per_z = grid.periodic[2];
        let is_ps2d = grid.layout == FdmMechanicalLayoutIR::PlaneStress2D;

        let edge_alphas = |e: &super::staggered_grid::EdgeInfo| -> (f64, f64) {
            let mut az = 1.0_f64;
            let mut akv = 2.0_f64;
            for k in 0..e.n_mech as usize {
                if let Some(m) = grid.cell_material(e.cells[k]) {
                    az = az.max(m.alpha_z);
                    akv = akv.max(m.alpha_kv_z);
                }
            }
            (az, akv)
        };

        // 1. x-face columns: `fx_nx * ny` columns, each of length `nz`, coupled by `EdgeFamily::Xz` (fam = 1).
        let n_xcols = grid.fx_nx * grid.ny;
        let mut kx_cols = Vec::with_capacity(n_xcols);
        let mut cx_cols = Vec::with_capacity(n_xcols);
        for iy in 0..grid.ny {
            for ix in 0..grid.fx_nx {
                let mut kc = ColumnTridiag::zeros(grid.nz);
                let mut cc = ColumnTridiag::zeros(grid.nz);
                if !is_ps2d && grid.nz > 0 {
                    let (_, _, ez_len) = grid.edge_dims(EdgeFamily::Xz);
                    for iz_e in 0..ez_len {
                        let e_idx = grid.edge_idx(EdgeFamily::Xz, ix, iy, iz_e);
                        let e = &grid.edges[1][e_idx];
                        if e.kind == EdgeClosureKind::Air {
                            continue;
                        }
                        let (az, akv) = edge_alphas(e);
                        let w_k = e.volume * inv_dz2 * az * e.c_eff;
                        let w_c = e.volume * inv_dz2 * akv * e.eta_eff;
                        match e.kind {
                            EdgeClosureKind::Interior | EdgeClosureKind::DirichletP => {
                                if e.fp_minus != usize::MAX && e.fp_plus != usize::MAX {
                                    let z0 = if per_z && iz_e == 0 {
                                        grid.nz - 1
                                    } else {
                                        iz_e - 1
                                    };
                                    let z1 = if per_z && iz_e == 0 { 0 } else { iz_e };
                                    let f0_ok = grid.faces_x[e.fp_minus].active
                                        && !grid.faces_x[e.fp_minus].is_dirichlet;
                                    let f1_ok = grid.faces_x[e.fp_plus].active
                                        && !grid.faces_x[e.fp_plus].is_dirichlet;
                                    if f0_ok {
                                        kc.diag[z0] += w_k;
                                        cc.diag[z0] += w_c;
                                    }
                                    if f1_ok {
                                        kc.diag[z1] += w_k;
                                        cc.diag[z1] += w_c;
                                    }
                                    if f0_ok && f1_ok {
                                        if z1 == z0 + 1 {
                                            kc.off[z0] -= w_k;
                                            cc.off[z0] -= w_c;
                                        } else if per_z && z0 == grid.nz - 1 && z1 == 0 {
                                            kc.wrap -= w_k;
                                            cc.wrap -= w_c;
                                        }
                                    }
                                }
                            }
                            EdgeClosureKind::DirichletQ | EdgeClosureKind::CornerBothDirichlet => {
                                // gamma_1 = 2*(u_D - u_{p,in})/dz => stiffness 4 * V_e * c / dz^2
                                let fp_in = if e.fp_minus != usize::MAX {
                                    e.fp_minus
                                } else {
                                    e.fp_plus
                                };
                                if fp_in != usize::MAX
                                    && grid.faces_x[fp_in].active
                                    && !grid.faces_x[fp_in].is_dirichlet
                                {
                                    let z_in = fp_in / (grid.fx_nx * grid.ny);
                                    kc.diag[z_in] += 4.0 * w_k;
                                    cc.diag[z_in] += 4.0 * w_c;
                                }
                            }
                            EdgeClosureKind::GhostQ
                            | EdgeClosureKind::GhostP
                            | EdgeClosureKind::CornerBothFree => {
                                // If GhostP (free on x, interior on z), still couples z0 and z1!
                                if e.kind == EdgeClosureKind::GhostP
                                    && e.fp_minus != usize::MAX
                                    && e.fp_plus != usize::MAX
                                {
                                    let z0 = if per_z && iz_e == 0 {
                                        grid.nz - 1
                                    } else {
                                        iz_e - 1
                                    };
                                    let z1 = if per_z && iz_e == 0 { 0 } else { iz_e };
                                    let f0_ok = grid.faces_x[e.fp_minus].active
                                        && !grid.faces_x[e.fp_minus].is_dirichlet;
                                    let f1_ok = grid.faces_x[e.fp_plus].active
                                        && !grid.faces_x[e.fp_plus].is_dirichlet;
                                    if f0_ok {
                                        kc.diag[z0] += w_k;
                                        cc.diag[z0] += w_c;
                                    }
                                    if f1_ok {
                                        kc.diag[z1] += w_k;
                                        cc.diag[z1] += w_c;
                                    }
                                    if f0_ok && f1_ok {
                                        if z1 == z0 + 1 {
                                            kc.off[z0] -= w_k;
                                            cc.off[z0] -= w_c;
                                        } else if per_z && z0 == grid.nz - 1 && z1 == 0 {
                                            kc.wrap -= w_k;
                                            cc.wrap -= w_c;
                                        }
                                    }
                                }
                            }
                            EdgeClosureKind::Air => {}
                        }
                    }
                }
                kx_cols.push(kc);
                cx_cols.push(cc);
            }
        }

        // 2. y-face columns: `nx * fy_ny` columns, each of length `nz`, coupled by `EdgeFamily::Yz` (fam = 0).
        let n_ycols = grid.nx * grid.fy_ny;
        let mut ky_cols = Vec::with_capacity(n_ycols);
        let mut cy_cols = Vec::with_capacity(n_ycols);
        for iy in 0..grid.fy_ny {
            for ix in 0..grid.nx {
                let mut kc = ColumnTridiag::zeros(grid.nz);
                let mut cc = ColumnTridiag::zeros(grid.nz);
                if !is_ps2d && grid.nz > 0 {
                    let (_, _, ez_len) = grid.edge_dims(EdgeFamily::Yz);
                    for iz_e in 0..ez_len {
                        let e_idx = grid.edge_idx(EdgeFamily::Yz, ix, iy, iz_e);
                        let e = &grid.edges[0][e_idx];
                        if e.kind == EdgeClosureKind::Air {
                            continue;
                        }
                        let (az, akv) = edge_alphas(e);
                        let w_k = e.volume * inv_dz2 * az * e.c_eff;
                        let w_c = e.volume * inv_dz2 * akv * e.eta_eff;
                        match e.kind {
                            EdgeClosureKind::Interior
                            | EdgeClosureKind::DirichletP
                            | EdgeClosureKind::GhostP => {
                                if e.fp_minus != usize::MAX && e.fp_plus != usize::MAX {
                                    let z0 = if per_z && iz_e == 0 {
                                        grid.nz - 1
                                    } else {
                                        iz_e - 1
                                    };
                                    let z1 = if per_z && iz_e == 0 { 0 } else { iz_e };
                                    let f0_ok = grid.faces_y[e.fp_minus].active
                                        && !grid.faces_y[e.fp_minus].is_dirichlet;
                                    let f1_ok = grid.faces_y[e.fp_plus].active
                                        && !grid.faces_y[e.fp_plus].is_dirichlet;
                                    if f0_ok {
                                        kc.diag[z0] += w_k;
                                        cc.diag[z0] += w_c;
                                    }
                                    if f1_ok {
                                        kc.diag[z1] += w_k;
                                        cc.diag[z1] += w_c;
                                    }
                                    if f0_ok && f1_ok {
                                        if z1 == z0 + 1 {
                                            kc.off[z0] -= w_k;
                                            cc.off[z0] -= w_c;
                                        } else if per_z && z0 == grid.nz - 1 && z1 == 0 {
                                            kc.wrap -= w_k;
                                            cc.wrap -= w_c;
                                        }
                                    }
                                }
                            }
                            EdgeClosureKind::DirichletQ | EdgeClosureKind::CornerBothDirichlet => {
                                let fp_in = if e.fp_minus != usize::MAX {
                                    e.fp_minus
                                } else {
                                    e.fp_plus
                                };
                                if fp_in != usize::MAX
                                    && grid.faces_y[fp_in].active
                                    && !grid.faces_y[fp_in].is_dirichlet
                                {
                                    let z_in = fp_in / (grid.nx * grid.fy_ny);
                                    kc.diag[z_in] += 4.0 * w_k;
                                    cc.diag[z_in] += 4.0 * w_c;
                                }
                            }
                            EdgeClosureKind::GhostQ
                            | EdgeClosureKind::CornerBothFree
                            | EdgeClosureKind::Air => {}
                        }
                    }
                }
                ky_cols.push(kc);
                cy_cols.push(cc);
            }
        }

        // 3. z-face columns: `nx * ny` columns, each of length `fz_nz`, coupled by cell `C33` and `eta33`.
        let n_zcols = grid.nx * grid.ny;
        let mut kz_cols = Vec::with_capacity(n_zcols);
        let mut cz_cols = Vec::with_capacity(n_zcols);
        for iy in 0..grid.ny {
            for ix in 0..grid.nx {
                let mut kc = ColumnTridiag::zeros(grid.fz_nz);
                let mut cc = ColumnTridiag::zeros(grid.fz_nz);
                if !is_ps2d {
                    for iz in 0..grid.nz {
                        let c = grid.cell_idx(ix, iy, iz);
                        let Some(mat) = grid.cell_material(c) else {
                            continue;
                        };
                        let mut c33_eff = mat.c_lab[2][2];
                        if let Some(pz) = &mat.piezoelectric {
                            if pz.eps_s[2][2] > 0.0 {
                                c33_eff += (pz.e_voigt[2][2] * pz.e_voigt[2][2]) / pz.eps_s[2][2];
                            }
                        }
                        let w_k = grid.vc * inv_dz2 * mat.alpha_z * c33_eff;
                        let w_c = grid.vc * inv_dz2 * mat.alpha_kv_z * mat.eta_lab[2][2];
                        let z0 = iz;
                        let z1 = if per_z { (iz + 1) % grid.nz } else { iz + 1 };
                        let f0 = grid.fz_idx(ix, iy, z0);
                        let f1 = grid.fz_idx(ix, iy, z1);
                        let f0_ok = grid.faces_z[f0].active && !grid.faces_z[f0].is_dirichlet;
                        let f1_ok = grid.faces_z[f1].active && !grid.faces_z[f1].is_dirichlet;
                        if f0_ok {
                            kc.diag[z0] += w_k;
                            cc.diag[z0] += w_c;
                        }
                        if f1_ok {
                            kc.diag[z1] += w_k;
                            cc.diag[z1] += w_c;
                        }
                        if f0_ok && f1_ok {
                            if z1 == z0 + 1 {
                                kc.off[z0] -= w_k;
                                cc.off[z0] -= w_c;
                            } else if per_z && z0 == grid.nz - 1 && z1 == 0 {
                                kc.wrap -= w_k;
                                cc.wrap -= w_c;
                            }
                        }
                    }
                }
                kz_cols.push(kc);
                cz_cols.push(cc);
            }
        }

        Self {
            kx_cols,
            cx_cols,
            ky_cols,
            cy_cols,
            kz_cols,
            cz_cols,
        }
    }

    /// Apply `K_z^imp` (if `use_visc == false`) or `C_KV,z^imp` (if `use_visc == true`) to `(vx, vy, vz)`.
    pub fn apply(
        &self,
        grid: &StaggeredVirieuxGrid,
        use_visc: bool,
        vx: &[f64],
        vy: &[f64],
        vz: &[f64],
        ox: &mut [f64],
        oy: &mut [f64],
        oz: &mut [f64],
    ) {
        ox.fill(0.0);
        oy.fill(0.0);
        oz.fill(0.0);
        let mut x_buf = vec![0.0_f64; grid.nz.max(grid.fz_nz)];
        let mut y_buf = vec![0.0_f64; grid.nz.max(grid.fz_nz)];

        let x_cols = if use_visc { &self.cx_cols } else { &self.kx_cols };
        for iy in 0..grid.ny {
            for ix in 0..grid.fx_nx {
                let col = iy * grid.fx_nx + ix;
                for iz in 0..grid.nz {
                    x_buf[iz] = vx[grid.fx_idx(ix, iy, iz)];
                }
                x_cols[col].apply_into(&x_buf[..grid.nz], &mut y_buf[..grid.nz]);
                for iz in 0..grid.nz {
                    ox[grid.fx_idx(ix, iy, iz)] = y_buf[iz];
                }
            }
        }

        let y_cols = if use_visc { &self.cy_cols } else { &self.ky_cols };
        for iy in 0..grid.fy_ny {
            for ix in 0..grid.nx {
                let col = iy * grid.nx + ix;
                for iz in 0..grid.nz {
                    x_buf[iz] = vy[grid.fy_idx(ix, iy, iz)];
                }
                y_cols[col].apply_into(&x_buf[..grid.nz], &mut y_buf[..grid.nz]);
                for iz in 0..grid.nz {
                    oy[grid.fy_idx(ix, iy, iz)] = y_buf[iz];
                }
            }
        }

        if grid.layout != FdmMechanicalLayoutIR::PlaneStress2D {
            let z_cols = if use_visc { &self.cz_cols } else { &self.kz_cols };
            for iy in 0..grid.ny {
                for ix in 0..grid.nx {
                    let col = iy * grid.nx + ix;
                    for iz in 0..grid.fz_nz {
                        x_buf[iz] = vz[grid.fz_idx(ix, iy, iz)];
                    }
                    z_cols[col].apply_into(&x_buf[..grid.fz_nz], &mut y_buf[..grid.fz_nz]);
                    for iz in 0..grid.fz_nz {
                        oz[grid.fz_idx(ix, iy, iz)] = y_buf[iz];
                    }
                }
            }
        }
    }

    /// Solve `T_z * sol = rhs` for all 3 components independently via scalar Thomas per column,
    /// where `T_z = M_rho + 0.5*dt*(M_rho*gamma + C_KV,z^imp) + 0.5*dt^2*K_z^imp`.
    #[allow(clippy::too_many_arguments)]
    pub fn solve_tz(
        &self,
        grid: &StaggeredVirieuxGrid,
        abl: &PerObjectAblDamping,
        dt: f64,
        rhs_x: &[f64],
        rhs_y: &[f64],
        rhs_z: &[f64],
        sol_x: &mut [f64],
        sol_y: &mut [f64],
        sol_z: &mut [f64],
    ) {
        let half_dt = 0.5 * dt;
        let half_dt2 = 0.5 * dt * dt;
        let per_z = grid.periodic[2];
        let max_n = grid.nz.max(grid.fz_nz);
        let mut diag = vec![0.0_f64; max_n];
        let mut off = vec![0.0_f64; max_n];
        let mut rhs_c = vec![0.0_f64; max_n];
        let mut sol_c = vec![0.0_f64; max_n];

        // x-columns
        for iy in 0..grid.ny {
            for ix in 0..grid.fx_nx {
                let col = iy * grid.fx_nx + ix;
                let kc = &self.kx_cols[col];
                let cc = &self.cx_cols[col];
                let n = grid.nz;
                for iz in 0..n {
                    let f = grid.fx_idx(ix, iy, iz);
                    let info = &grid.faces_x[f];
                    if !info.active || info.is_dirichlet {
                        diag[iz] = 1.0;
                        rhs_c[iz] = 0.0;
                    } else {
                        let gamma = info.rayleigh_damping
                            + abl.face_x[f]
                            + info.impedance_normal / info.mass;
                        diag[iz] = info.mass * (1.0 + half_dt * gamma)
                            + half_dt * cc.diag[iz]
                            + half_dt2 * kc.diag[iz];
                        rhs_c[iz] = rhs_x[f];
                    }
                }
                for iz in 0..n.saturating_sub(1) {
                    off[iz] = half_dt * cc.off[iz] + half_dt2 * kc.off[iz];
                }
                let wrap = half_dt * cc.wrap + half_dt2 * kc.wrap;
                if per_z && wrap != 0.0 {
                    solve_cyclic_tridiagonal_spd(
                        &diag[..n],
                        &off[..n.saturating_sub(1)],
                        wrap,
                        &rhs_c[..n],
                        &mut sol_c[..n],
                    );
                } else {
                    solve_tridiagonal_spd(
                        &diag[..n],
                        &off[..n.saturating_sub(1)],
                        &rhs_c[..n],
                        &mut sol_c[..n],
                    );
                }
                for iz in 0..n {
                    sol_x[grid.fx_idx(ix, iy, iz)] = sol_c[iz];
                }
            }
        }

        // y-columns
        for iy in 0..grid.fy_ny {
            for ix in 0..grid.nx {
                let col = iy * grid.nx + ix;
                let kc = &self.ky_cols[col];
                let cc = &self.cy_cols[col];
                let n = grid.nz;
                for iz in 0..n {
                    let f = grid.fy_idx(ix, iy, iz);
                    let info = &grid.faces_y[f];
                    if !info.active || info.is_dirichlet {
                        diag[iz] = 1.0;
                        rhs_c[iz] = 0.0;
                    } else {
                        let gamma = info.rayleigh_damping
                            + abl.face_y[f]
                            + info.impedance_normal / info.mass;
                        diag[iz] = info.mass * (1.0 + half_dt * gamma)
                            + half_dt * cc.diag[iz]
                            + half_dt2 * kc.diag[iz];
                        rhs_c[iz] = rhs_y[f];
                    }
                }
                for iz in 0..n.saturating_sub(1) {
                    off[iz] = half_dt * cc.off[iz] + half_dt2 * kc.off[iz];
                }
                let wrap = half_dt * cc.wrap + half_dt2 * kc.wrap;
                if per_z && wrap != 0.0 {
                    solve_cyclic_tridiagonal_spd(
                        &diag[..n],
                        &off[..n.saturating_sub(1)],
                        wrap,
                        &rhs_c[..n],
                        &mut sol_c[..n],
                    );
                } else {
                    solve_tridiagonal_spd(
                        &diag[..n],
                        &off[..n.saturating_sub(1)],
                        &rhs_c[..n],
                        &mut sol_c[..n],
                    );
                }
                for iz in 0..n {
                    sol_y[grid.fy_idx(ix, iy, iz)] = sol_c[iz];
                }
            }
        }

        // z-columns
        if grid.layout == FdmMechanicalLayoutIR::PlaneStress2D {
            sol_z.fill(0.0);
        } else {
            for iy in 0..grid.ny {
                for ix in 0..grid.nx {
                    let col = iy * grid.nx + ix;
                    let kc = &self.kz_cols[col];
                    let cc = &self.cz_cols[col];
                    let n = grid.fz_nz;
                    for iz in 0..n {
                        let f = grid.fz_idx(ix, iy, iz);
                        let info = &grid.faces_z[f];
                        if !info.active || info.is_dirichlet {
                            diag[iz] = 1.0;
                            rhs_c[iz] = 0.0;
                        } else {
                            let gamma = info.rayleigh_damping
                                + abl.face_z[f]
                                + info.impedance_normal / info.mass;
                            diag[iz] = info.mass * (1.0 + half_dt * gamma)
                                + half_dt * cc.diag[iz]
                                + half_dt2 * kc.diag[iz];
                            rhs_c[iz] = rhs_z[f];
                        }
                    }
                    for iz in 0..n.saturating_sub(1) {
                        off[iz] = half_dt * cc.off[iz] + half_dt2 * kc.off[iz];
                    }
                    let wrap = half_dt * cc.wrap + half_dt2 * kc.wrap;
                    if per_z && wrap != 0.0 {
                        solve_cyclic_tridiagonal_spd(
                            &diag[..n],
                            &off[..n.saturating_sub(1)],
                            wrap,
                            &rhs_c[..n],
                            &mut sol_c[..n],
                        );
                    } else {
                        solve_tridiagonal_spd(
                            &diag[..n],
                            &off[..n.saturating_sub(1)],
                            &rhs_c[..n],
                            &mut sol_c[..n],
                        );
                    }
                    for iz in 0..n {
                        sol_z[grid.fz_idx(ix, iy, iz)] = sol_c[iz];
                    }
                }
            }
        }
    }
}

/// Evaluate pure linear Kelvin–Voigt damping force `-C_KV * v` (zero elastic stiffness, zero loads)
/// using exact homogeneous viscoelastic free-surface Schur ghost closure (`viscous_only = true`).
fn eval_pure_viscous_force(
    grid: &StaggeredVirieuxGrid,
    vx: &[f64],
    vy: &[f64],
    vz: &[f64],
    scratch: &mut ForceEvalScratch,
    out_fx: &mut [f64],
    out_fy: &mut [f64],
    out_fz: &mut [f64],
) -> Result<(), EngineError> {
    if !grid.has_any_viscosity {
        out_fx.fill(0.0);
        out_fy.fill(0.0);
        out_fz.fill(0.0);
        return Ok(());
    }
    scratch.ensure_sizes(grid);
    let mut ghost_edot = vec![0.0_f64; grid.ghost_edges.len()];
    if !ghost_edot.is_empty() {
        let _ = solve_boundary_ghost_closure_with_source(
            grid,
            vx,
            vy,
            vz,
            MechanicalMagneticSource::None,
            None,
            None,
            None,
            false,
            true,
            GhostClosureConfig {
                viscous_only: true,
                ..GhostClosureConfig::default()
            },
            &mut ghost_edot,
        )?;
    }
    grid.compute_edge_kinematics(
        vx,
        vy,
        vz,
        &ghost_edot,
        true,
        &mut scratch.edge_edot,
        &mut scratch.edge_odot,
    );
    grid.compute_cell_strains_and_rotations(
        vx,
        vy,
        vz,
        &scratch.edge_edot,
        &scratch.edge_odot,
        &mut scratch.cell_edot_voigt,
        &mut scratch.cell_odot,
    );
    // Zero elastic strains and mel stresses -> compute_stresses_from_kinematics gives pure viscous stress!
    scratch.cell_e_voigt.fill([0.0; 6]);
    for fam in 0..3 {
        scratch.edge_eps[fam].fill(0.0);
    }
    scratch.cell_mel_sym.fill([0.0; 6]);
    scratch.cell_mel_rot.fill([0.0; 3]);
    grid.compute_stresses_from_kinematics(
        &scratch.cell_e_voigt,
        Some(&scratch.cell_edot_voigt),
        &scratch.edge_eps,
        Some(&scratch.edge_edot),
        &scratch.cell_mel_sym,
        &scratch.cell_mel_rot,
        None,
        false,
        &mut scratch.cell_sigma_norm,
        &mut scratch.edge_sigma_sym,
        &mut scratch.edge_sigma_rot,
    );
    grid.assemble_forces_from_stresses(
        &scratch.cell_sigma_norm,
        &scratch.edge_sigma_sym,
        &scratch.edge_sigma_rot,
        false,
        out_fx,
        out_fy,
        out_fz,
    );
    Ok(())
}

/// Helper to refresh boundary `ghost_eps` with active drives and real velocities at `t_end`
/// and commit the viscoelastic BDF2 surface history cleanly.
#[allow(clippy::too_many_arguments)]
fn refresh_and_commit_imex_ghost_history(
    grid: &StaggeredVirieuxGrid,
    ux: &[f64],
    uy: &[f64],
    uz: &[f64],
    vx: &[f64],
    vy: &[f64],
    vz: &[f64],
    mag_src: MechanicalMagneticSource<'_>,
    dm_dt_end: Option<&[[f64; 3]]>,
    drives: &AcousticDriveEvaluator,
    t_end: f64,
    dt: f64,
    ghost_eps: &mut Vec<f64>,
    bdf2_hist: &mut Bdf2SurfaceHistory,
    scratch: &mut ForceEvalScratch,
) -> Result<(), EngineError> {
    scratch.ensure_sizes(grid);
    let nc = grid.cell_count();
    let ng = grid.ghost_edges.len();
    drives.eval_stresses_and_tractions(
        t_end,
        nc,
        ng,
        &mut scratch.cell_drive_stress,
        &mut scratch.ghost_tractions,
    )?;
    let cell_drv_opt = (!scratch.cell_drive_stress.is_empty())
        .then_some(scratch.cell_drive_stress.as_slice());
    let dyn_tr_opt = drives.has_ghost_tractions.then_some(&scratch.ghost_tractions);
    let barnett_active = grid.has_any_barnett && mag_src.is_some();
    if barnett_active {
        grid.compute_cell_omega_lat(vx, vy, vz, None, &mut scratch.cell_omega_lat);
        for c in 0..nc {
            scratch.cell_edh_rot[c] =
                mag_src.cell_barnett_edh_stress(grid, c, dm_dt_end, scratch.cell_omega_lat[c]);
        }
    }
    let edh_opt = barnett_active.then_some(scratch.cell_edh_rot.as_slice());
    let visc_dt = if grid.has_any_viscosity && dt > 0.0 {
        dt
    } else {
        0.0
    };
    let visc_step = (visc_dt > 0.0 || grid.has_any_shear_impedance).then_some(ViscoelasticGhostStep {
        dt: visc_dt,
        history: bdf2_hist,
        vx,
        vy,
        vz,
    });
    let _ = solve_boundary_ghost_closure_v21(
        grid,
        ux,
        uy,
        uz,
        mag_src,
        edh_opt,
        cell_drv_opt,
        dyn_tr_opt,
        visc_step.as_ref(),
        true,
        false,
        GhostClosureConfig::default(),
        ghost_eps,
    )?;
    if grid.has_any_viscosity && dt > 0.0 {
        bdf2_hist.commit(ghost_eps, dt);
    }
    Ok(())
}

/// Advance one `IMEX-z HEVI (beta_z = 1/2, PC2)` step of size `dt` (`03:747-756`).
#[allow(clippy::too_many_arguments)]
pub fn step_imex_z_hevi(
    grid: &StaggeredVirieuxGrid,
    vert_ops: &VerticalImexOperators,
    ux: &mut [f64],
    uy: &mut [f64],
    uz: &mut [f64],
    vx: &mut [f64],
    vy: &mut [f64],
    vz: &mut [f64],
    hist: &mut ImexZHistory,
    ghost_eps: &mut Vec<f64>,
    bdf2_hist: &mut Bdf2SurfaceHistory,
    pml_state: &mut AdeCfsPmlState,
    scratch: &mut ForceEvalScratch,
    m_now: Option<&[[f64; 3]]>,
    ani_mech: Option<&[CellMagneticAnisotropy]>,
    abl: &PerObjectAblDamping,
    pml: &AdeCfsPmlEngine,
    drives: &AcousticDriveEvaluator,
    thermal: &ThermalMechanicalBath,
    t_now: f64,
    dt: f64,
    step_id: u64,
) -> Result<(), EngineError> {
    step_imex_z_hevi_src(
        grid,
        vert_ops,
        ux,
        uy,
        uz,
        vx,
        vy,
        vz,
        hist,
        ghost_eps,
        bdf2_hist,
        pml_state,
        scratch,
        MechanicalMagneticSource::from_option(m_now, ani_mech),
        MechanicalMagneticSource::from_option(m_now, ani_mech),
        abl,
        pml,
        drives,
        thermal,
        t_now,
        dt,
        step_id,
    )
}

/// Unified `IMEX-z HEVI (beta_z = 1/2, PC2)` step supporting SingleGrid and Multilayer magnetic sources,
/// exact viscoelastic free-surface closure, and discrete FDT Langevin mass-damping kicks.
#[allow(clippy::too_many_arguments)]
pub fn step_imex_z_hevi_src(
    grid: &StaggeredVirieuxGrid,
    vert_ops: &VerticalImexOperators,
    ux: &mut [f64],
    uy: &mut [f64],
    uz: &mut [f64],
    vx: &mut [f64],
    vy: &mut [f64],
    vz: &mut [f64],
    hist: &mut ImexZHistory,
    ghost_eps: &mut Vec<f64>,
    bdf2_hist: &mut Bdf2SurfaceHistory,
    pml_state: &mut AdeCfsPmlState,
    scratch: &mut ForceEvalScratch,
    mag_src_start: MechanicalMagneticSource<'_>,
    mag_src_end: MechanicalMagneticSource<'_>,
    abl: &PerObjectAblDamping,
    pml: &AdeCfsPmlEngine,
    drives: &AcousticDriveEvaluator,
    thermal: &ThermalMechanicalBath,
    t_now: f64,
    dt: f64,
    step_id: u64,
) -> Result<(), EngineError> {
    step_imex_z_hevi_v21(
        grid,
        vert_ops,
        ux,
        uy,
        uz,
        vx,
        vy,
        vz,
        hist,
        ghost_eps,
        bdf2_hist,
        pml_state,
        scratch,
        mag_src_start,
        mag_src_end,
        None,
        None,
        abl,
        pml,
        drives,
        thermal,
        t_now,
        dt,
        step_id,
    )
}

/// v2.1 `IMEX-z HEVI` step supporting Barnett / Einstein–de Haas `dm_dt` coupling and Nanson shape rotation.
#[allow(clippy::too_many_arguments)]
pub fn step_imex_z_hevi_v21(
    grid: &StaggeredVirieuxGrid,
    vert_ops: &VerticalImexOperators,
    ux: &mut [f64],
    uy: &mut [f64],
    uz: &mut [f64],
    vx: &mut [f64],
    vy: &mut [f64],
    vz: &mut [f64],
    hist: &mut ImexZHistory,
    ghost_eps: &mut Vec<f64>,
    bdf2_hist: &mut Bdf2SurfaceHistory,
    pml_state: &mut AdeCfsPmlState,
    scratch: &mut ForceEvalScratch,
    mag_src_start: MechanicalMagneticSource<'_>,
    mag_src_end: MechanicalMagneticSource<'_>,
    dm_dt_start: Option<&[[f64; 3]]>,
    dm_dt_end: Option<&[[f64; 3]]>,
    abl: &PerObjectAblDamping,
    pml: &AdeCfsPmlEngine,
    drives: &AcousticDriveEvaluator,
    thermal: &ThermalMechanicalBath,
    t_now: f64,
    dt: f64,
    step_id: u64,
) -> Result<(), EngineError> {
    if dt <= 0.0 {
        return Ok(());
    }
    let nfx = grid.n_fx;
    let nfy = grid.n_fy;
    let nfz = grid.n_fz;
    let off_y = nfx as u64;
    let off_z = (nfx + nfy) as u64;

    // 1. Evaluate elastic + magnetoelastic + drive force `f^n - K_FDM * u^n` WITHOUT
    //    mutating `bdf2_hist` with zero velocities (`use_viscous_bdf2 = false`)!
    let mut f_el_x = vec![0.0_f64; nfx];
    let mut f_el_y = vec![0.0_f64; nfy];
    let mut f_el_z = vec![0.0_f64; nfz];
    evaluate_total_forces_v21(
        grid,
        ux,
        uy,
        uz,
        vx,
        vy,
        vz,
        mag_src_start,
        dm_dt_start,
        grid.has_any_barnett,
        ElasticStiffnessMode::Full,
        None,
        drives,
        pml,
        thermal,
        t_now,
        dt,
        step_id,
        true,
        false,
        ghost_eps,
        bdf2_hist,
        pml_state,
        scratch,
        &mut f_el_x,
        &mut f_el_y,
        &mut f_el_z,
    )?;

    let can_use_2step = hist.initialized
        && hist.last_dt > 0.0
        && (dt - hist.last_dt).abs() <= 1.0e-12 * dt.max(hist.last_dt);

    if !can_use_2step {
        // Unconditionally vertically stable 2nd-order startup step using the EXACT same T_z:
        let mut rhs_x = vec![0.0_f64; nfx];
        let mut rhs_y = vec![0.0_f64; nfy];
        let mut rhs_z = vec![0.0_f64; nfz];
        let half_dt2 = 0.5 * dt * dt;

        // Compute -C_KV,rem * v^0 = (-C_KV * v^0) + C_KV,z^imp * v^0 if viscosity present.
        let mut neg_crem_x = vec![0.0_f64; nfx];
        let mut neg_crem_y = vec![0.0_f64; nfy];
        let mut neg_crem_z = vec![0.0_f64; nfz];
        if grid.has_any_viscosity {
            eval_pure_viscous_force(
                grid,
                vx,
                vy,
                vz,
                scratch,
                &mut neg_crem_x,
                &mut neg_crem_y,
                &mut neg_crem_z,
            )?;
            let mut czv_x = vec![0.0_f64; nfx];
            let mut czv_y = vec![0.0_f64; nfy];
            let mut czv_z = vec![0.0_f64; nfz];
            vert_ops.apply(grid, true, vx, vy, vz, &mut czv_x, &mut czv_y, &mut czv_z);
            for i in 0..nfx {
                neg_crem_x[i] += czv_x[i];
            }
            for i in 0..nfy {
                neg_crem_y[i] += czv_y[i];
            }
            for i in 0..nfz {
                neg_crem_z[i] += czv_z[i];
            }
        }

        for (i, info) in grid.faces_x.iter().enumerate() {
            if info.active && !info.is_dirichlet {
                let th_v = thermal.half_kick_velocity_impulse(
                    info.thermal_mass_damping,
                    info.mass,
                    dt,
                    step_id,
                    1,
                    i as u64,
                );
                rhs_x[i] = dt * info.mass * (vx[i] + th_v) + half_dt2 * (f_el_x[i] + neg_crem_x[i]);
            }
        }
        for (i, info) in grid.faces_y.iter().enumerate() {
            if info.active && !info.is_dirichlet {
                let th_v = thermal.half_kick_velocity_impulse(
                    info.thermal_mass_damping,
                    info.mass,
                    dt,
                    step_id,
                    1,
                    off_y + i as u64,
                );
                rhs_y[i] = dt * info.mass * (vy[i] + th_v) + half_dt2 * (f_el_y[i] + neg_crem_y[i]);
            }
        }
        for (i, info) in grid.faces_z.iter().enumerate() {
            if info.active && !info.is_dirichlet {
                let th_v = thermal.half_kick_velocity_impulse(
                    info.thermal_mass_damping,
                    info.mass,
                    dt,
                    step_id,
                    1,
                    off_z + i as u64,
                );
                rhs_z[i] = dt * info.mass * (vz[i] + th_v) + half_dt2 * (f_el_z[i] + neg_crem_z[i]);
            }
        }

        let mut du_x = vec![0.0_f64; nfx];
        let mut du_y = vec![0.0_f64; nfy];
        let mut du_z = vec![0.0_f64; nfz];
        vert_ops.solve_tz(
            grid, abl, dt, &rhs_x, &rhs_y, &rhs_z, &mut du_x, &mut du_y, &mut du_z,
        );

        hist.ux_prev.copy_from_slice(ux);
        hist.uy_prev.copy_from_slice(uy);
        hist.uz_prev.copy_from_slice(uz);
        hist.initialized = true;
        hist.last_dt = dt;

        let inv_dt = 1.0 / dt;
        for (i, info) in grid.faces_x.iter().enumerate() {
            if info.active && !info.is_dirichlet {
                let th2 = thermal.half_kick_velocity_impulse(
                    info.thermal_mass_damping,
                    info.mass,
                    dt,
                    step_id,
                    2,
                    i as u64,
                );
                ux[i] += du_x[i];
                vx[i] = du_x[i] * inv_dt + th2;
            } else if info.active && info.is_dirichlet {
                ux[i] = info.dirichlet_value;
                vx[i] = 0.0;
            }
        }
        for (i, info) in grid.faces_y.iter().enumerate() {
            if info.active && !info.is_dirichlet {
                let th2 = thermal.half_kick_velocity_impulse(
                    info.thermal_mass_damping,
                    info.mass,
                    dt,
                    step_id,
                    2,
                    off_y + i as u64,
                );
                uy[i] += du_y[i];
                vy[i] = du_y[i] * inv_dt + th2;
            } else if info.active && info.is_dirichlet {
                uy[i] = info.dirichlet_value;
                vy[i] = 0.0;
            }
        }
        for (i, info) in grid.faces_z.iter().enumerate() {
            if info.active && !info.is_dirichlet {
                let th2 = thermal.half_kick_velocity_impulse(
                    info.thermal_mass_damping,
                    info.mass,
                    dt,
                    step_id,
                    2,
                    off_z + i as u64,
                );
                uz[i] += du_z[i];
                vz[i] = du_z[i] * inv_dt + th2;
            } else if info.active && info.is_dirichlet {
                uz[i] = info.dirichlet_value;
                vz[i] = 0.0;
            }
        }
        refresh_and_commit_imex_ghost_history(
            grid,
            ux,
            uy,
            uz,
            vx,
            vy,
            vz,
            mag_src_end,
            dm_dt_end,
            drives,
            t_now + dt,
            dt,
            ghost_eps,
            bdf2_hist,
            scratch,
        )?;
        return Ok(());
    }

    // 2. General 2-step IMEX-z HEVI (PC2) (`03:747-756`):
    //    b_base = (2 M_rho + dt^2 K_z^imp)(u^n - u^{n-1}) + dt^2 (f^n - K_FDM u^n) + dt * M_rho * (dv_th1 + dv_th2)
    let mut diff_x = vec![0.0_f64; nfx];
    let mut diff_y = vec![0.0_f64; nfy];
    let mut diff_z = vec![0.0_f64; nfz];
    for i in 0..nfx {
        diff_x[i] = ux[i] - hist.ux_prev[i];
    }
    for i in 0..nfy {
        diff_y[i] = uy[i] - hist.uy_prev[i];
    }
    for i in 0..nfz {
        diff_z[i] = uz[i] - hist.uz_prev[i];
    }

    let mut kz_diff_x = vec![0.0_f64; nfx];
    let mut kz_diff_y = vec![0.0_f64; nfy];
    let mut kz_diff_z = vec![0.0_f64; nfz];
    vert_ops.apply(
        grid,
        false,
        &diff_x,
        &diff_y,
        &diff_z,
        &mut kz_diff_x,
        &mut kz_diff_y,
        &mut kz_diff_z,
    );

    let dt2 = dt * dt;
    let mut b_base_x = vec![0.0_f64; nfx];
    let mut b_base_y = vec![0.0_f64; nfy];
    let mut b_base_z = vec![0.0_f64; nfz];
    for (i, info) in grid.faces_x.iter().enumerate() {
        if info.active && !info.is_dirichlet {
            let th_dv = thermal.half_kick_velocity_impulse(
                info.thermal_mass_damping,
                info.mass,
                dt,
                step_id,
                1,
                i as u64,
            ) + thermal.half_kick_velocity_impulse(
                info.thermal_mass_damping,
                info.mass,
                dt,
                step_id,
                2,
                i as u64,
            );
            b_base_x[i] = 2.0 * info.mass * diff_x[i]
                + dt2 * kz_diff_x[i]
                + dt2 * f_el_x[i]
                + dt * info.mass * th_dv;
        }
    }
    for (i, info) in grid.faces_y.iter().enumerate() {
        if info.active && !info.is_dirichlet {
            let th_dv = thermal.half_kick_velocity_impulse(
                info.thermal_mass_damping,
                info.mass,
                dt,
                step_id,
                1,
                off_y + i as u64,
            ) + thermal.half_kick_velocity_impulse(
                info.thermal_mass_damping,
                info.mass,
                dt,
                step_id,
                2,
                off_y + i as u64,
            );
            b_base_y[i] = 2.0 * info.mass * diff_y[i]
                + dt2 * kz_diff_y[i]
                + dt2 * f_el_y[i]
                + dt * info.mass * th_dv;
        }
    }
    for (i, info) in grid.faces_z.iter().enumerate() {
        if info.active && !info.is_dirichlet {
            let th_dv = thermal.half_kick_velocity_impulse(
                info.thermal_mass_damping,
                info.mass,
                dt,
                step_id,
                1,
                off_z + i as u64,
            ) + thermal.half_kick_velocity_impulse(
                info.thermal_mass_damping,
                info.mass,
                dt,
                step_id,
                2,
                off_z + i as u64,
            );
            b_base_z[i] = 2.0 * info.mass * diff_z[i]
                + dt2 * kz_diff_z[i]
                + dt2 * f_el_z[i]
                + dt * info.mass * th_dv;
        }
    }

    let mut du_np1_x = vec![0.0_f64; nfx];
    let mut du_np1_y = vec![0.0_f64; nfy];
    let mut du_np1_z = vec![0.0_f64; nfz];

    if !grid.has_any_viscosity {
        // Single Thomas solve when C_KV == 0!
        vert_ops.solve_tz(
            grid,
            abl,
            dt,
            &b_base_x,
            &b_base_y,
            &b_base_z,
            &mut du_np1_x,
            &mut du_np1_y,
            &mut du_np1_z,
        );
    } else {
        // Stage 1 (Predictor): T_z * du_pred = b_base - dt * C_KV,rem * (u^n - u^{n-1})
        let mut neg_crem_x = vec![0.0_f64; nfx];
        let mut neg_crem_y = vec![0.0_f64; nfy];
        let mut neg_crem_z = vec![0.0_f64; nfz];
        eval_pure_viscous_force(
            grid,
            &diff_x,
            &diff_y,
            &diff_z,
            scratch,
            &mut neg_crem_x,
            &mut neg_crem_y,
            &mut neg_crem_z,
        )?;
        let mut cz_x = vec![0.0_f64; nfx];
        let mut cz_y = vec![0.0_f64; nfy];
        let mut cz_z = vec![0.0_f64; nfz];
        vert_ops.apply(
            grid, true, &diff_x, &diff_y, &diff_z, &mut cz_x, &mut cz_y, &mut cz_z,
        );
        let mut rhs_pred_x = vec![0.0_f64; nfx];
        let mut rhs_pred_y = vec![0.0_f64; nfy];
        let mut rhs_pred_z = vec![0.0_f64; nfz];
        for i in 0..nfx {
            rhs_pred_x[i] = b_base_x[i] + dt * (neg_crem_x[i] + cz_x[i]);
        }
        for i in 0..nfy {
            rhs_pred_y[i] = b_base_y[i] + dt * (neg_crem_y[i] + cz_y[i]);
        }
        for i in 0..nfz {
            rhs_pred_z[i] = b_base_z[i] + dt * (neg_crem_z[i] + cz_z[i]);
        }
        let mut du_pred_x = vec![0.0_f64; nfx];
        let mut du_pred_y = vec![0.0_f64; nfy];
        let mut du_pred_z = vec![0.0_f64; nfz];
        vert_ops.solve_tz(
            grid,
            abl,
            dt,
            &rhs_pred_x,
            &rhs_pred_y,
            &rhs_pred_z,
            &mut du_pred_x,
            &mut du_pred_y,
            &mut du_pred_z,
        );

        // Stage 2 (Corrector PC2): T_z * du_np1 = b_base - 0.5 * dt * C_KV,rem * du_pred
        eval_pure_viscous_force(
            grid,
            &du_pred_x,
            &du_pred_y,
            &du_pred_z,
            scratch,
            &mut neg_crem_x,
            &mut neg_crem_y,
            &mut neg_crem_z,
        )?;
        vert_ops.apply(
            grid,
            true,
            &du_pred_x,
            &du_pred_y,
            &du_pred_z,
            &mut cz_x,
            &mut cz_y,
            &mut cz_z,
        );
        let half_dt = 0.5 * dt;
        for i in 0..nfx {
            rhs_pred_x[i] = b_base_x[i] + half_dt * (neg_crem_x[i] + cz_x[i]);
        }
        for i in 0..nfy {
            rhs_pred_y[i] = b_base_y[i] + half_dt * (neg_crem_y[i] + cz_y[i]);
        }
        for i in 0..nfz {
            rhs_pred_z[i] = b_base_z[i] + half_dt * (neg_crem_z[i] + cz_z[i]);
        }
        vert_ops.solve_tz(
            grid,
            abl,
            dt,
            &rhs_pred_x,
            &rhs_pred_y,
            &rhs_pred_z,
            &mut du_np1_x,
            &mut du_np1_y,
            &mut du_np1_z,
        );
    }

    // Commit u^{n+1} = u^{n-1} + du^{n+1} and update velocity v^{n+1/2} = (u^{n+1} - u^n) / dt.
    let inv_dt = 1.0 / dt;
    for (i, info) in grid.faces_x.iter().enumerate() {
        let u_old = ux[i];
        if info.active && !info.is_dirichlet {
            let u_next = hist.ux_prev[i] + du_np1_x[i];
            ux[i] = u_next;
            vx[i] = (u_next - u_old) * inv_dt;
        } else if info.active && info.is_dirichlet {
            ux[i] = info.dirichlet_value;
            vx[i] = 0.0;
        }
        hist.ux_prev[i] = u_old;
    }
    for (i, info) in grid.faces_y.iter().enumerate() {
        let u_old = uy[i];
        if info.active && !info.is_dirichlet {
            let u_next = hist.uy_prev[i] + du_np1_y[i];
            uy[i] = u_next;
            vy[i] = (u_next - u_old) * inv_dt;
        } else if info.active && info.is_dirichlet {
            uy[i] = info.dirichlet_value;
            vy[i] = 0.0;
        }
        hist.uy_prev[i] = u_old;
    }
    for (i, info) in grid.faces_z.iter().enumerate() {
        let u_old = uz[i];
        if info.active && !info.is_dirichlet {
            let u_next = hist.uz_prev[i] + du_np1_z[i];
            uz[i] = u_next;
            vz[i] = (u_next - u_old) * inv_dt;
        } else if info.active && info.is_dirichlet {
            uz[i] = info.dirichlet_value;
            vz[i] = 0.0;
        }
        hist.uz_prev[i] = u_old;
    }
    hist.last_dt = dt;
    refresh_and_commit_imex_ghost_history(
        grid,
        ux,
        uy,
        uz,
        vx,
        vy,
        vz,
        mag_src_end,
        dm_dt_end,
        drives,
        t_now + dt,
        dt,
        ghost_eps,
        bdf2_hist,
        scratch,
    )?;

    Ok(())
}

// ============================================================================
// Exact 3x3 Fourier-Mode Viscous IMEX-z HEVI (PC2) Stability & Convergence Kernel
// (Directly matches audit 06 §1.2 `viscous_hevi()` and `03:719-756`!)
// ============================================================================

/// Compute generalized max eigenvalue `lambda_max((diag(A))^-1 A)` for 3x3 SPD matrix `A`.
pub fn max_diag_precond_eig_3x3(a: &[[f64; 3]; 3]) -> f64 {
    // Symmetric normalized matrix B_{ij} = A_{ij} / sqrt(A_{ii} A_{jj})
    let mut b = [[0.0_f64; 3]; 3];
    for i in 0..3 {
        let di = a[i][i].max(1.0e-300).sqrt();
        for j in 0..3 {
            let dj = a[j][j].max(1.0e-300).sqrt();
            b[i][j] = a[i][j] / (di * dj);
        }
    }
    // 3x3 symmetric Jacobi eigenvalues
    for _ in 0..24 {
        for p in 0..3 {
            for q in (p + 1)..3 {
                let apq = b[p][q];
                if apq.abs() <= 1.0e-15 {
                    continue;
                }
                let tau = (b[q][q] - b[p][p]) / (2.0 * apq);
                let t = if tau >= 0.0 {
                    1.0 / (tau + (1.0 + tau * tau).sqrt())
                } else {
                    -1.0 / (-tau + (1.0 + tau * tau).sqrt())
                };
                let c = 1.0 / (1.0 + t * t).sqrt();
                let s = t * c;
                let app = b[p][p] - t * apq;
                let aqq = b[q][q] + t * apq;
                b[p][p] = app;
                b[q][q] = aqq;
                b[p][q] = 0.0;
                b[q][p] = 0.0;
                for r in 0..3 {
                    if r != p && r != q {
                        let brp = b[r][p];
                        let brq = b[r][q];
                        b[r][p] = c * brp - s * brq;
                        b[p][r] = b[r][p];
                        b[r][q] = s * brp + c * brq;
                        b[q][r] = b[r][q];
                    }
                }
            }
        }
    }
    b[0][0].max(b[1][1]).max(b[2][2])
}

/// Compute exact spectral radius `max |xi|` of the 6x6 companion amplification matrix
/// of the 2-step `PC2` viscous IMEX-z HEVI scheme on a 3x3 Fourier mode `(K, D, K_imp, D_imp)`.
pub fn pc2_companion_spectral_radius_3x3(
    k_tot: &[[f64; 3]; 3],
    d_tot: &[[f64; 3]; 3],
    k_imp_diag: [f64; 3],
    d_imp_diag: [f64; 3],
    dt: f64,
) -> f64 {
    // T_z = diag(1 + 0.5*dt*d_imp[i] + 0.5*dt^2*k_imp[i])
    let mut tz_inv = [0.0_f64; 3];
    for i in 0..3 {
        tz_inv[i] = 1.0 / (1.0 + 0.5 * dt * d_imp_diag[i] + 0.5 * dt * dt * k_imp_diag[i]);
    }
    // D_rem = D_tot - diag(D_imp)
    let mut d_rem = *d_tot;
    for i in 0..3 {
        d_rem[i][i] -= d_imp_diag[i];
    }
    // State vector: [u^n (3), u^{n-1} (3)] -> [u^{n+1} (3), u^n (3)]
    // Let's assemble the exact 6x6 amplification matrix G by applying ONE PC2 step to each unit basis vector e_j!
    let mut g = [[0.0_f64; 6]; 6];
    for col in 0..6 {
        let mut un = [0.0_f64; 3];
        let mut unm1 = [0.0_f64; 3];
        if col < 3 {
            un[col] = 1.0;
        } else {
            unm1[col - 3] = 1.0;
        }
        let diff = [un[0] - unm1[0], un[1] - unm1[1], un[2] - unm1[2]];
        // b_base = (2 I + dt^2 K_imp) * diff - dt^2 * K_tot * un
        let mut b_base = [0.0_f64; 3];
        for i in 0..3 {
            let mut ku = 0.0;
            for j in 0..3 {
                ku += k_tot[i][j] * un[j];
            }
            b_base[i] = (2.0 + dt * dt * k_imp_diag[i]) * diff[i] - dt * dt * ku;
        }
        // Stage 1: du_pred = T_z^-1 * (b_base - dt * D_rem * diff)
        let mut du_pred = [0.0_f64; 3];
        for i in 0..3 {
            let mut dr = 0.0;
            for j in 0..3 {
                dr += d_rem[i][j] * diff[j];
            }
            du_pred[i] = tz_inv[i] * (b_base[i] - dt * dr);
        }
        // Stage 2: du_np1 = T_z^-1 * (b_base - 0.5 * dt * D_rem * du_pred)
        let mut unp1 = [0.0_f64; 3];
        for i in 0..3 {
            let mut dr = 0.0;
            for j in 0..3 {
                dr += d_rem[i][j] * du_pred[j];
            }
            unp1[i] = unm1[i] + tz_inv[i] * (b_base[i] - 0.5 * dt * dr);
        }
        for i in 0..3 {
            g[i][col] = unp1[i];
            g[i + 3][col] = un[i];
        }
    }

    // Exact eigenvalues of 6x6 real non-symmetric matrix G via Francis double-shift QR / Hessenberg!
    spectral_radius_6x6(&g)
}

/// Compute exact spectral radius `max |lambda_i|` of a 6x6 real matrix via Hessenberg QR iteration.
fn spectral_radius_6x6(a_in: &[[f64; 6]; 6]) -> f64 {
    let mut h = *a_in;
    // 1. Reduce to upper Hessenberg via Householder reflections.
    for k in 0..4 {
        let mut norm2 = 0.0;
        for i in (k + 1)..6 {
            norm2 += h[i][k] * h[i][k];
        }
        let norm = norm2.sqrt();
        if norm <= 1.0e-30 {
            continue;
        }
        let alpha = if h[k + 1][k] >= 0.0 { -norm } else { norm };
        let mut v = [0.0_f64; 6];
        v[k + 1] = h[k + 1][k] - alpha;
        for i in (k + 2)..6 {
            v[i] = h[i][k];
        }
        let v2: f64 = v[(k + 1)..6].iter().map(|x| x * x).sum();
        if v2 <= 1.0e-30 {
            continue;
        }
        let beta = 2.0 / v2;
        // Left multiply: H = (I - beta v v^T) H
        for j in k..6 {
            let mut dot = 0.0;
            for i in (k + 1)..6 {
                dot += v[i] * h[i][j];
            }
            for i in (k + 1)..6 {
                h[i][j] -= beta * v[i] * dot;
            }
        }
        // Right multiply: H = H (I - beta v v^T)
        for i in 0..6 {
            let mut dot = 0.0;
            for j in (k + 1)..6 {
                dot += h[i][j] * v[j];
            }
            for j in (k + 1)..6 {
                h[i][j] -= beta * dot * v[j];
            }
        }
    }

    // 2. Shifted QR iteration (Francis double-shift on active trailing 2x2) to real Schur form.
    let mut m = 6usize;
    let mut iter = 0usize;
    let mut max_rad = 0.0_f64;
    while m > 0 && iter < 600 {
        iter += 1;
        // Check deflation of subdiagonal
        let mut l = m - 1;
        while l > 0 {
            let s = h[l - 1][l - 1].abs() + h[l][l].abs();
            if h[l][l - 1].abs() <= 1.0e-14 * s.max(1.0e-30) {
                h[l][l - 1] = 0.0;
                break;
            }
            l -= 1;
        }
        if l == m - 1 {
            max_rad = max_rad.max(h[m - 1][m - 1].abs());
            m -= 1;
            continue;
        }
        if l == m - 2 {
            // 2x2 block eigenvalue magnitudes
            let a11 = h[m - 2][m - 2];
            let a12 = h[m - 2][m - 1];
            let a21 = h[m - 1][m - 2];
            let a22 = h[m - 1][m - 1];
            let tr = a11 + a22;
            let det = a11 * a22 - a12 * a21;
            let disc = tr * tr - 4.0 * det;
            if disc >= 0.0 {
                let r1 = (0.5 * (tr + disc.sqrt())).abs();
                let r2 = (0.5 * (tr - disc.sqrt())).abs();
                max_rad = max_rad.max(r1).max(r2);
            } else {
                max_rad = max_rad.max(det.max(0.0).sqrt());
            }
            m -= 2;
            continue;
        }
        // Francis double shift from trailing 2x2
        let s = h[m - 2][m - 2] + h[m - 1][m - 1];
        let t = h[m - 2][m - 2] * h[m - 1][m - 1] - h[m - 2][m - 1] * h[m - 1][m - 2];
        // First column of (H^2 - s H + t I) starting at l
        let x0 = h[l][l] * h[l][l] + h[l][l + 1] * h[l + 1][l] - s * h[l][l] + t;
        let x1 = h[l + 1][l] * (h[l][l] + h[l + 1][l + 1] - s);
        let x2 = h[l + 2][l + 1] * h[l + 1][l];
        let mut x = [x0, x1, x2];
        for k in l..(m - 1) {
            let nr = (m - k).min(3);
            if k > l {
                x[0] = h[k][k - 1];
                x[1] = if k + 1 < m { h[k + 1][k - 1] } else { 0.0 };
                x[2] = if k + 2 < m { h[k + 2][k - 1] } else { 0.0 };
            }
            let norm: f64 = x[..nr].iter().map(|v| v * v).sum::<f64>().sqrt();
            if norm <= 1.0e-30 {
                continue;
            }
            let alpha = if x[0] >= 0.0 { -norm } else { norm };
            let mut v = [0.0_f64; 3];
            v[0] = x[0] - alpha;
            for r in 1..nr {
                v[r] = x[r];
            }
            let v2: f64 = v[..nr].iter().map(|u| u * u).sum();
            if v2 <= 1.0e-30 {
                continue;
            }
            let beta = 2.0 / v2;
            let col_start = k.saturating_sub(1);
            for j in col_start..6 {
                let mut dot = 0.0;
                for r in 0..nr {
                    dot += v[r] * h[k + r][j];
                }
                for r in 0..nr {
                    h[k + r][j] -= beta * v[r] * dot;
                }
            }
            let row_end = (k + nr + 1).min(m);
            for i in 0..row_end {
                let mut dot = 0.0;
                for r in 0..nr {
                    dot += h[i][k + r] * v[r];
                }
                for r in 0..nr {
                    h[i][k + r] -= beta * dot * v[r];
                }
            }
        }
    }
    // Catch any remaining diagonal blocks if iteration cap hit
    for i in 0..m {
        max_rad = max_rad.max(h[i][i].abs());
    }
    max_rad
}
