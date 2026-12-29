//! Coupled 2D/3D Piezoelectricity & IDT Electrodes on the Virieux Staggered Grid
//! (`fdm_cpu_reference`, Track B1 / Gate G12).
//!
//! Exact SI stress-charge constitutive law (IEEE Std 176-1987):
//!   `T_V = C^E_V * eps_V - e_V^T * E = C^E_V * eps_V + e_V^T * grad(phi_e)`
//!   `D   = e_V   * eps_V + eps^S * E = e_V   * eps_V - eps^S * grad(phi_e)`
//!   `div(D) = rho_free`
//!
//! Discretization guarantees:
//!   1. Cell-centered `phi_e` on active piezoelectric cells with 8-octant finite-volume
//!      permittivity quadrature and harmonic-weighted interface face gradients, guaranteeing
//!      strictly SPD `K_{phi,phi}` for arbitrary anisotropic SPD `eps^S` with zero checkerboard modes.
//!   2. Exact outer-face enforcement (`h_n / 2` half-cell distance) for Grounded, DirichletPotential,
//!      FloatingElectrode (condensed single equipotential DOF `V_elec` per `electrode_index`),
//!      and IdtVoltageDrive (alternating `+V/2, -V/2` or `+V, 0` fingers, natural `D_n = 0` gaps).
//!   3. Exact cell-local Schur elimination of OpenCircuit (`D_n = 0`) boundary face gradients,
//!      yielding machine-precision parallel-plate actuator / open-circuit sensor (`C^D_{33}`) /
//!      floating-electrode (`V_elec = Q_0 L / (eps^S A)`) solutions for any `N_z >= 1`.
//!   4. Exact discrete adjoint `K_{u,phi} = K_{phi,u}^T` to machine precision (`< 1e-15`).
//!   5. One-time SPD factorization of `K_{phi,phi}` (shortest-axes skyline Cholesky `L L^T`
//!      with iterative refinement, plus SSOR-PCG fallback for very large 3D grids).

use std::collections::{BTreeMap, VecDeque};
use std::f64::consts::PI;

use fullmag_ir::{
    ElectricBoundaryConditionIR, FdmElastodynamicsPlanIR, ResolvedPiezoelectricMaterialPlanIR,
    parse_mechanical_surface_spec,
};

use crate::EngineError;

use super::absorbers_and_drives::{
    CompiledTimeEnvelope, compile_time_envelope, eval_compiled_time_envelope,
};
use super::staggered_grid::StaggeredVirieuxGrid;

/// Lab-frame piezoelectric constitutive tensors for one elastic material slot.
#[derive(Debug, Clone)]
pub struct PiezoMaterialData {
    /// Lab-frame 3x6 piezoelectric stress tensor `e_{kI}` [C/m^2], Voigt `[11,22,33,23,13,12]`.
    pub e_voigt: [[f64; 6]; 3],
    /// Lab-frame symmetric strictly SPD clamped permittivity `eps^S` [F/m].
    pub eps_s: [[f64; 3]; 3],
    /// Prescribed volume free charge density `rho_free` [C/m^3].
    pub free_charge_density: f64,
}

impl PiezoMaterialData {
    pub fn from_plan(pz: &ResolvedPiezoelectricMaterialPlanIR) -> Result<Self, EngineError> {
        for row in &pz.e_voigt_lab_c_per_m2 {
            for &v in row {
                if !v.is_finite() {
                    return Err(EngineError::new(
                        "piezoelectric e_voigt_lab_c_per_m2 contains non-finite value",
                    ));
                }
            }
        }
        let u = pz.epsilon_s_lab_upper_f_per_m;
        if u.iter().any(|v| !v.is_finite()) {
            return Err(EngineError::new(
                "piezoelectric epsilon_s_lab_upper_f_per_m contains non-finite value",
            ));
        }
        if !pz.free_charge_density_c_per_m3.is_finite() {
            return Err(EngineError::new(
                "piezoelectric free_charge_density_c_per_m3 must be finite",
            ));
        }
        let eps_s = [
            [u[0], u[1], u[2]],
            [u[1], u[3], u[4]],
            [u[2], u[4], u[5]],
        ];
        // Sylvester's criterion for strict SPD 3x3 permittivity.
        let d1 = eps_s[0][0];
        let d2 = eps_s[0][0] * eps_s[1][1] - eps_s[0][1] * eps_s[0][1];
        let d3 = eps_s[0][0] * (eps_s[1][1] * eps_s[2][2] - eps_s[1][2] * eps_s[1][2])
            - eps_s[0][1] * (eps_s[0][1] * eps_s[2][2] - eps_s[1][2] * eps_s[0][2])
            + eps_s[0][2] * (eps_s[0][1] * eps_s[1][2] - eps_s[1][1] * eps_s[0][2]);
        if !(d1 > 0.0 && d2 > 0.0 && d3 > 0.0) {
            return Err(EngineError::new(format!(
                "piezoelectric clamped permittivity epsilon^S must be strictly SPD (minors: {d1:.3e}, {d2:.3e}, {d3:.3e})"
            )));
        }
        Ok(Self {
            e_voigt: pz.e_voigt_lab_c_per_m2,
            eps_s,
            free_charge_density: pz.free_charge_density_c_per_m3,
        })
    }
}

/// Kind of compiled electrostatic boundary condition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompiledElectricBcKind {
    OpenCircuit,
    Grounded,
    DirichletPotential,
    FloatingElectrode,
    IdtVoltageDrive,
}

/// Compiled quasi-electrostatic boundary condition with resolved envelope & IDT geometry.
#[derive(Debug, Clone)]
pub struct CompiledElectricBc {
    pub kind: CompiledElectricBcKind,
    pub face_mask: [bool; 6],
    pub all_exterior: bool,
    pub material_id: Option<u16>,
    pub electrode_index: Option<usize>,
    pub voltage_v: f64,
    pub total_charge_c: f64,
    pub center_m: [f64; 3],
    pub direction_unit: [f64; 3],
    pub pitch_m: f64,
    pub finger_pairs: u32,
    pub metallization_ratio: f64,
    pub aperture_m: f64,
    pub frequency_hz: f64,
    pub phase_rad: f64,
    pub bipolar: bool,
    pub envelope: Option<CompiledTimeEnvelope>,
}

impl CompiledElectricBc {
    pub fn eval_voltage(&self, t_s: f64) -> Result<f64, EngineError> {
        match self.kind {
            CompiledElectricBcKind::Grounded
            | CompiledElectricBcKind::OpenCircuit
            | CompiledElectricBcKind::FloatingElectrode => Ok(0.0),
            CompiledElectricBcKind::DirichletPotential => {
                let env = eval_compiled_time_envelope(self.envelope.as_ref(), t_s)?;
                Ok(self.voltage_v * env)
            }
            CompiledElectricBcKind::IdtVoltageDrive => {
                let env = eval_compiled_time_envelope(self.envelope.as_ref(), t_s)?;
                let carrier = (2.0 * PI * self.frequency_hz * t_s + self.phase_rad).cos();
                Ok(self.voltage_v * env * carrier)
            }
        }
    }

    /// Evaluate whether a boundary face at `pos` on normal axis `norm_axis` falls inside a
    /// metallized IDT finger strip; returns `Some(finger_weight)` (`±0.5` bipolar, `1.0`/`0.0` unipolar)
    /// when metallized, or `None` in un-metallized gaps / outside aperture.
    pub fn eval_idt_finger_weight(&self, pos: [f64; 3], norm_axis: usize) -> Option<f64> {
        if self.kind != CompiledElectricBcKind::IdtVoltageDrive {
            return None;
        }
        if self.pitch_m <= 0.0 || self.finger_pairs == 0 {
            return None;
        }
        let mut d = self.direction_unit;
        d[norm_axis] = 0.0;
        let d_norm = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        if d_norm <= 1.0e-30 {
            return None;
        }
        let dir = [d[0] / d_norm, d[1] / d_norm, d[2] / d_norm];
        let n_vec = match norm_axis {
            0 => [1.0, 0.0, 0.0],
            1 => [0.0, 1.0, 0.0],
            _ => [0.0, 0.0, 1.0],
        };
        let trans = [
            n_vec[1] * dir[2] - n_vec[2] * dir[1],
            n_vec[2] * dir[0] - n_vec[0] * dir[2],
            n_vec[0] * dir[1] - n_vec[1] * dir[0],
        ];
        let rel = [
            pos[0] - self.center_m[0],
            pos[1] - self.center_m[1],
            pos[2] - self.center_m[2],
        ];
        let s_long = rel[0] * dir[0] + rel[1] * dir[1] + rel[2] * dir[2];
        let s_trans = rel[0] * trans[0] + rel[1] * trans[1] + rel[2] * trans[2];
        if self.aperture_m > 0.0 && s_trans.abs() > 0.5 * self.aperture_m + 1.0e-12 * self.aperture_m
        {
            return None;
        }
        let n_fingers = (2 * self.finger_pairs) as i64;
        let half_pitch = 0.5 * self.pitch_m;
        let half_finger_w = 0.5 * self.metallization_ratio.clamp(1.0e-6, 1.0 - 1.0e-6) * half_pitch;
        let shifted = s_long / half_pitch + 0.5 * (n_fingers as f64 - 1.0);
        let k = shifted.round() as i64;
        if k < 0 || k >= n_fingers {
            return None;
        }
        let dist = (shifted - k as f64).abs() * half_pitch;
        if dist <= half_finger_w + 1.0e-12 * half_pitch {
            let even = (k % 2) == 0;
            if self.bipolar {
                Some(if even { 0.5 } else { -0.5 })
            } else {
                Some(if even { 1.0 } else { 0.0 })
            }
        } else {
            None
        }
    }
}

/// Classification of one of the 6 faces (`0=x-, 1=x+, 2=y-, 3=y+, 4=z-, 5=z+`) of a piezo cell.
#[derive(Debug, Clone, Copy)]
pub enum PiezoSlotKind {
    /// Interior piezo-piezo face with neighbor cell DOF `nb_dof` and harmonic side weight `w_side`.
    Interior { nb_dof: usize, w_side: f64 },
    /// Outer boundary face with prescribed potential `weight * V_bc(t)` (or `0.0` if `bc_idx == usize::MAX`).
    Dirichlet { bc_idx: usize, weight: f64 },
    /// Outer boundary face belonging to condensed floating electrode DOF `elec_dof`.
    Floating { elec_dof: usize },
    /// Natural insulating boundary `D . n = 0` (eliminated via exact cell-local Schur complement).
    OpenCircuit,
}

/// Precomputed 8-octant permittivity & cell-local OpenCircuit Schur tables for one piezo cell.
#[derive(Debug, Clone)]
pub struct PiezoCellData {
    pub cell_idx: usize,
    pub phi_dof: usize,
    pub mat_idx: usize,
    pub slots: [PiezoSlotKind; 6],
    /// Linear map from global DOF vector `Phi` to each K-slot face gradient `G_s`:
    /// `G_s = w0 * Phi[d0] + w1 * Phi[d1] + G_dir_s(t)` (with `d1 = usize::MAX` when unused).
    pub slot_d0: [usize; 6],
    pub slot_w0: [f64; 6],
    pub slot_d1: [usize; 6],
    pub slot_w1: [f64; 6],
    /// Factor multiplying boundary face potential `phi_f(t)` to form `G_dir_s(t)` (`2*s_f / h_a` for Dirichlet, else 0).
    pub slot_dir_scale: [f64; 6],
    pub k_count: usize,
    pub k_slots: [usize; 6],
    pub oc_count: usize,
    pub oc_slots: [usize; 6],
    /// Raw 6x6 8-octant permittivity matrix `E6`.
    pub e6: [[f64; 6]; 6],
    /// Condensed 6x6 permittivity matrix `E_tilde` (non-zero only on K-slots).
    pub e_tilde: [[f64; 6]; 6],
    /// Condensed 6x6 piezo coupling matrix `P_tilde` (non-zero only on K-slot rows).
    pub p_tilde: [[f64; 6]; 6],
    /// Cell-local OpenCircuit stiffening `Delta C^{oc}` [Pa] (symmetric PSD).
    pub c_oc: [[f64; 6]; 6],
    /// Exact reconstruction `G_{oc_slots[a]}^* = sum_I oc_from_eps[a][I]*eps[I] - sum_b oc_from_k[a][b]*G_{k_slots[b]}`.
    pub oc_from_k: [[f64; 6]; 6],
    pub oc_from_eps: [[f64; 6]; 6],
}

/// Invert a small symmetric positive-definite `m x m` (`1 <= m <= 6`) matrix via Gauss-Jordan pivoting.
fn invert_small_spd(a: &[[f64; 6]; 6], m: usize) -> Result<[[f64; 6]; 6], EngineError> {
    let mut aug = [[0.0_f64; 12]; 6];
    for i in 0..m {
        for j in 0..m {
            aug[i][j] = a[i][j];
        }
        aug[i][m + i] = 1.0;
    }
    for col in 0..m {
        let mut piv = col;
        let mut best = aug[col][col].abs();
        for r in (col + 1)..m {
            let v = aug[r][col].abs();
            if v > best {
                best = v;
                piv = r;
            }
        }
        if !best.is_finite() || best <= 1.0e-300 {
            return Err(EngineError::new(
                "singular cell-local piezoelectric open-circuit permittivity block",
            ));
        }
        if piv != col {
            aug.swap(col, piv);
        }
        let inv_p = 1.0 / aug[col][col];
        for k in col..(2 * m) {
            aug[col][k] *= inv_p;
        }
        for r in 0..m {
            if r == col {
                continue;
            }
            let f = aug[r][col];
            if f == 0.0 {
                continue;
            }
            for k in col..(2 * m) {
                aug[r][k] -= f * aug[col][k];
            }
        }
    }
    let mut inv = [[0.0_f64; 6]; 6];
    for i in 0..m {
        for j in 0..m {
            inv[i][j] = aug[i][m + j];
        }
    }
    Ok(inv)
}

/// Exact SPD skyline (profile) Cholesky `L L^T` factorization for fast O(N*b) per-step Gauss solves.
#[derive(Debug, Clone)]
struct SkylineCholesky {
    n: usize,
    /// `perm[orig] = permuted`, `inv_perm[permuted] = orig`.
    perm: Vec<usize>,
    inv_perm: Vec<usize>,
    col_start: Vec<usize>,
    row_offset: Vec<usize>,
    l_vals: Vec<f64>,
}

impl SkylineCholesky {
    fn factorize(
        n: usize,
        row_ptr: &[usize],
        col_idx: &[usize],
        vals: &[f64],
        perm: Vec<usize>,
        inv_perm: Vec<usize>,
        max_profile_entries: usize,
    ) -> Result<Option<Self>, EngineError> {
        if n == 0 {
            return Ok(Some(Self {
                n: 0,
                perm,
                inv_perm,
                col_start: Vec::new(),
                row_offset: Vec::new(),
                l_vals: Vec::new(),
            }));
        }
        let mut col_start = vec![0usize; n];
        for i in 0..n {
            col_start[i] = i;
        }
        for orig_r in 0..n {
            let pr = perm[orig_r];
            for k in row_ptr[orig_r]..row_ptr[orig_r + 1] {
                let pc = perm[col_idx[k]];
                if pc <= pr && pc < col_start[pr] {
                    col_start[pr] = pc;
                }
            }
        }
        let mut row_offset = vec![0usize; n + 1];
        let mut total = 0usize;
        for i in 0..n {
            row_offset[i] = total;
            let len = i - col_start[i] + 1;
            total = total.saturating_add(len);
            if total > max_profile_entries {
                return Ok(None);
            }
        }
        row_offset[n] = total;

        let mut l_vals = vec![0.0_f64; total];
        for orig_r in 0..n {
            let pr = perm[orig_r];
            let cs = col_start[pr];
            let base = row_offset[pr];
            for k in row_ptr[orig_r]..row_ptr[orig_r + 1] {
                let pc = perm[col_idx[k]];
                if pc <= pr {
                    l_vals[base + (pc - cs)] += vals[k];
                }
            }
        }

        // In-place Cholesky L L^T on skyline profile.
        for i in 0..n {
            let cs_i = col_start[i];
            let base_i = row_offset[i];
            for j in cs_i..i {
                let cs_j = col_start[j];
                let base_j = row_offset[j];
                let k_start = cs_i.max(cs_j);
                let mut sum = l_vals[base_i + (j - cs_i)];
                for k in k_start..j {
                    sum -= l_vals[base_i + (k - cs_i)] * l_vals[base_j + (k - cs_j)];
                }
                let l_jj = l_vals[base_j + (j - cs_j)];
                l_vals[base_i + (j - cs_i)] = sum / l_jj;
            }
            let mut diag = l_vals[base_i + (i - cs_i)];
            for k in cs_i..i {
                let v = l_vals[base_i + (k - cs_i)];
                diag -= v * v;
            }
            if !diag.is_finite() || diag <= 1.0e-300 {
                return Err(EngineError::new(format!(
                    "piezoelectric Gauss matrix K_phiphi is not SPD at permuted DOF {i} (pivot={diag:.3e})"
                )));
            }
            l_vals[base_i + (i - cs_i)] = diag.sqrt();
        }

        Ok(Some(Self {
            n,
            perm,
            inv_perm,
            col_start,
            row_offset,
            l_vals,
        }))
    }

    fn solve_into(&self, rhs_orig: &[f64], sol_orig: &mut [f64]) {
        let n = self.n;
        if n == 0 {
            return;
        }
        let mut work = vec![0.0_f64; n];
        for i in 0..n {
            work[i] = rhs_orig[self.inv_perm[i]];
        }
        // Forward substitution: L y = b
        for i in 0..n {
            let cs = self.col_start[i];
            let base = self.row_offset[i];
            let mut sum = work[i];
            for k in cs..i {
                sum -= self.l_vals[base + (k - cs)] * work[k];
            }
            work[i] = sum / self.l_vals[base + (i - cs)];
        }
        // Backward substitution: L^T x = y
        for i in (0..n).rev() {
            let cs = self.col_start[i];
            let base = self.row_offset[i];
            let xi = work[i] / self.l_vals[base + (i - cs)];
            work[i] = xi;
            for k in cs..i {
                work[k] -= self.l_vals[base + (k - cs)] * xi;
            }
        }
        for i in 0..n {
            sol_orig[self.inv_perm[i]] = work[i];
        }
    }
}

/// Pre-factorized SPD Gauss operator `K_{phi,phi}` with direct skyline Cholesky and SSOR-PCG fallback.
#[derive(Debug, Clone)]
pub struct PiezoGaussSolver {
    pub n_dof: usize,
    /// Full symmetric CSR of the gauge-pinned SPD matrix `K_{phi,phi}`.
    pub row_ptr: Vec<usize>,
    pub col_idx: Vec<usize>,
    pub vals: Vec<f64>,
    pub diag_inv: Vec<f64>,
    /// True for DOFs gauge-pinned to 0 (unpinned piezo component reference nodes or empty floating electrodes).
    pub is_gauge_pinned: Vec<bool>,
    factor: Option<SkylineCholesky>,
}

impl PiezoGaussSolver {
    fn matvec(&self, x: &[f64], y: &mut [f64]) {
        for r in 0..self.n_dof {
            let mut s = 0.0_f64;
            for k in self.row_ptr[r]..self.row_ptr[r + 1] {
                s += self.vals[k] * x[self.col_idx[k]];
            }
            y[r] = s;
        }
    }

    fn apply_ssor(&self, r: &[f64], z: &mut [f64]) {
        let omega = 1.2_f64;
        z.fill(0.0);
        // Forward Gauss-Seidel sweep
        for i in 0..self.n_dof {
            let mut s = r[i];
            for k in self.row_ptr[i]..self.row_ptr[i + 1] {
                let c = self.col_idx[k];
                if c < i {
                    s -= self.vals[k] * z[c];
                }
            }
            z[i] = omega * s * self.diag_inv[i];
        }
        // Diagonal scaling (2 - omega)/omega * D
        let scale = (2.0 - omega) / omega;
        for i in 0..self.n_dof {
            if self.diag_inv[i] > 0.0 {
                z[i] *= scale / self.diag_inv[i];
            }
        }
        // Backward Gauss-Seidel sweep
        for i in (0..self.n_dof).rev() {
            let mut s = z[i];
            for k in self.row_ptr[i]..self.row_ptr[i + 1] {
                let c = self.col_idx[k];
                if c > i {
                    s -= self.vals[k] * z[c];
                }
            }
            z[i] = omega * s * self.diag_inv[i];
        }
    }

    /// Solve `K_{phi,phi} * out = rhs` (zeroing gauge-pinned entries of `rhs`) and return
    /// the exact relative Gauss residual `||K * out - rhs||_2 / (||K * out||_2 + ||rhs||_2 + 1e-30)`.
    pub fn solve(&self, rhs_in: &[f64], out: &mut Vec<f64>) -> Result<f64, EngineError> {
        let n = self.n_dof;
        out.resize(n, 0.0);
        if n == 0 {
            return Ok(0.0);
        }
        let mut rhs = rhs_in.to_vec();
        for i in 0..n {
            if self.is_gauge_pinned[i] {
                rhs[i] = 0.0;
            }
        }
        let rhs_norm = rhs.iter().map(|v| v * v).sum::<f64>().sqrt();
        if !rhs_norm.is_finite() {
            return Err(EngineError::new("non-finite piezoelectric Gauss RHS"));
        }
        if rhs_norm == 0.0 {
            out.fill(0.0);
            return Ok(0.0);
        }

        if let Some(chol) = &self.factor {
            chol.solve_into(&rhs, out);
            // 1 step of iterative refinement for machine-precision (<1e-15) residual.
            let mut ax = vec![0.0_f64; n];
            self.matvec(out, &mut ax);
            let mut res = vec![0.0_f64; n];
            let mut res_norm2 = 0.0_f64;
            let mut ax_norm2 = 0.0_f64;
            for i in 0..n {
                res[i] = rhs[i] - ax[i];
                res_norm2 += res[i] * res[i];
                ax_norm2 += ax[i] * ax[i];
            }
            let rel0 = res_norm2.sqrt() / (ax_norm2.sqrt() + rhs_norm + 1.0e-30);
            if rel0 > 1.0e-14 {
                let mut dx = vec![0.0_f64; n];
                chol.solve_into(&res, &mut dx);
                for i in 0..n {
                    out[i] += dx[i];
                }
                self.matvec(out, &mut ax);
                res_norm2 = 0.0;
                ax_norm2 = 0.0;
                for i in 0..n {
                    let ri = rhs[i] - ax[i];
                    res_norm2 += ri * ri;
                    ax_norm2 += ax[i] * ax[i];
                }
            }
            let rel = res_norm2.sqrt() / (ax_norm2.sqrt() + rhs_norm + 1.0e-30);
            if !rel.is_finite() {
                return Err(EngineError::new("non-finite piezoelectric Cholesky solution"));
            }
            return Ok(rel);
        }

        // SSOR-PCG fallback for very large 3D grids exceeding skyline profile budget.
        out.fill(0.0);
        let mut r = rhs.clone();
        let mut z = vec![0.0_f64; n];
        self.apply_ssor(&r, &mut z);
        let mut p = z.clone();
        let mut ap = vec![0.0_f64; n];
        let mut rz: f64 = r.iter().zip(&z).map(|(a, b)| a * b).sum();
        let max_iters = (4 * n).max(500);
        let target = 1.0e-13;
        for _ in 0..max_iters {
            self.matvec(&p, &mut ap);
            let pap: f64 = p.iter().zip(&ap).map(|(a, b)| a * b).sum();
            if !pap.is_finite() || pap <= 1.0e-300 {
                break;
            }
            let alpha = rz / pap;
            let mut r2 = 0.0_f64;
            for i in 0..n {
                out[i] += alpha * p[i];
                r[i] -= alpha * ap[i];
                r2 += r[i] * r[i];
            }
            if r2.sqrt() <= target * rhs_norm {
                break;
            }
            self.apply_ssor(&r, &mut z);
            let rz_new: f64 = r.iter().zip(&z).map(|(a, b)| a * b).sum();
            if !rz_new.is_finite() || rz_new <= 0.0 {
                break;
            }
            let beta = rz_new / rz;
            rz = rz_new;
            for i in 0..n {
                p[i] = z[i] + beta * p[i];
            }
        }
        let mut ax = vec![0.0_f64; n];
        self.matvec(out, &mut ax);
        let mut res2 = 0.0_f64;
        let mut ax2 = 0.0_f64;
        for i in 0..n {
            let ri = rhs[i] - ax[i];
            res2 += ri * ri;
            ax2 += ax[i] * ax[i];
        }
        let rel = res2.sqrt() / (ax2.sqrt() + rhs_norm + 1.0e-30);
        if !rel.is_finite() || rel > 1.0e-9 {
            return Err(EngineError::new(format!(
                "piezoelectric Gauss SSOR-PCG failed to converge: rel_res={rel:.3e}"
            )));
        }
        Ok(rel)
    }
}

/// Scratch and output state of one quasi-electrostatic Gauss solve on `mech_grid`.
#[derive(Debug, Clone, Default)]
pub struct PiezoEvalState {
    pub phi_dofs: Vec<f64>,
    pub phi_e: Vec<f64>,
    pub e_field: Vec<[f64; 3]>,
    pub d_field: Vec<[f64; 3]>,
    /// Cell piezoelectric stress `-e^T * E = +e^T * grad(phi)` [Pa] in Voigt `[xx,yy,zz,yz,xz,xy]`.
    pub sigma_piezo: Vec<[f64; 6]>,
    pub floating_voltages: Vec<f64>,
    pub e_elec_j: f64,
    /// Coupling energy term `-int (E . e : eps) dV` [J] so `h_piezo = e_el + e_coup - e_elec`.
    pub e_coup_j: f64,
    /// Work of prescribed volume and electrode charges on free electric DOFs.
    pub charge_work_j: f64,
    pub gauss_residual_norm: f64,
    pub max_abs_phi_e_v: f64,
    pub valid: bool,
}

impl PiezoEvalState {
    pub fn ensure_sizes(&mut self, n_cells: usize, n_dof: usize, n_float: usize) {
        if self.phi_dofs.len() != n_dof {
            self.phi_dofs.resize(n_dof, 0.0);
        }
        if self.phi_e.len() != n_cells {
            self.phi_e.resize(n_cells, 0.0);
            self.e_field.resize(n_cells, [0.0; 3]);
            self.d_field.resize(n_cells, [0.0; 3]);
            self.sigma_piezo.resize(n_cells, [0.0; 6]);
        }
        if self.floating_voltages.len() != n_float {
            self.floating_voltages.resize(n_float, 0.0);
        }
    }
}

/// Complete compiled piezoelectric subsystem attached to `StaggeredVirieuxGrid`.
#[derive(Debug, Clone)]
pub struct PiezoSystem {
    pub n_cells: usize,
    pub n_pcell: usize,
    pub n_float: usize,
    pub n_dof: usize,
    pub cell_to_phi_dof: Vec<usize>,
    pub cells: Vec<PiezoCellData>,
    pub bcs: Vec<CompiledElectricBc>,
    pub floating_charges: Vec<f64>,
    pub solver: PiezoGaussSolver,
}

impl PiezoSystem {
    pub fn build(
        plan: &FdmElastodynamicsPlanIR,
        grid: &StaggeredVirieuxGrid,
    ) -> Result<Option<Self>, EngineError> {
        let has_any_piezo_mat = grid.materials.iter().any(|m| m.piezoelectric.is_some());
        if !plan.has_piezoelectricity && !has_any_piezo_mat {
            return Ok(None);
        }
        if !has_any_piezo_mat {
            return Err(EngineError::new(
                "piezo_plan_has_no_active_material: has_piezoelectricity=true but no material carries piezoelectric tensors",
            ));
        }

        let nc = grid.cell_count();
        let mut cell_to_phi_dof = vec![usize::MAX; nc];
        let mut piezo_cell_indices = Vec::new();
        for c in 0..nc {
            if let Some(mat) = grid.cell_material(c) {
                if mat.piezoelectric.is_some() {
                    cell_to_phi_dof[c] = piezo_cell_indices.len();
                    piezo_cell_indices.push(c);
                }
            }
        }
        let n_pcell = piezo_cell_indices.len();
        if n_pcell == 0 {
            return Err(EngineError::new(
                "piezo_no_active_cells: piezoelectric material has zero active cells on mech_grid",
            ));
        }

        // Compile electric boundary conditions.
        let n_float = plan.floating_electrode_count as usize;
        let mut floating_charges = vec![0.0_f64; n_float];
        let mut bcs = Vec::with_capacity(plan.electric_bcs.len());

        for rbc in &plan.electric_bcs {
            let raw_surface = if !rbc.surface.trim().is_empty() {
                rbc.surface.as_str()
            } else {
                match &rbc.bc {
                    ElectricBoundaryConditionIR::DirichletPotential { surface, .. }
                    | ElectricBoundaryConditionIR::Grounded { surface }
                    | ElectricBoundaryConditionIR::OpenCircuit { surface }
                    | ElectricBoundaryConditionIR::FloatingElectrode { surface, .. }
                    | ElectricBoundaryConditionIR::IdtVoltageDrive { surface, .. } => {
                        surface.as_str()
                    }
                }
            };
            let (_, selector) = parse_mechanical_surface_spec(raw_surface).map_err(|err| {
                EngineError::new(format!("invalid electric BC surface '{raw_surface}': {err}"))
            })?;
            let mat_id = rbc.material_id;
            let compiled = match &rbc.bc {
                ElectricBoundaryConditionIR::OpenCircuit { .. } => CompiledElectricBc {
                    kind: CompiledElectricBcKind::OpenCircuit,
                    face_mask: selector.faces,
                    all_exterior: selector.all_exterior,
                    material_id: mat_id,
                    electrode_index: None,
                    voltage_v: 0.0,
                    total_charge_c: 0.0,
                    center_m: [0.0; 3],
                    direction_unit: [1.0, 0.0, 0.0],
                    pitch_m: 0.0,
                    finger_pairs: 0,
                    metallization_ratio: 0.5,
                    aperture_m: 0.0,
                    frequency_hz: 0.0,
                    phase_rad: 0.0,
                    bipolar: true,
                    envelope: None,
                },
                ElectricBoundaryConditionIR::Grounded { .. } => CompiledElectricBc {
                    kind: CompiledElectricBcKind::Grounded,
                    face_mask: selector.faces,
                    all_exterior: selector.all_exterior,
                    material_id: mat_id,
                    electrode_index: None,
                    voltage_v: 0.0,
                    total_charge_c: 0.0,
                    center_m: [0.0; 3],
                    direction_unit: [1.0, 0.0, 0.0],
                    pitch_m: 0.0,
                    finger_pairs: 0,
                    metallization_ratio: 0.5,
                    aperture_m: 0.0,
                    frequency_hz: 0.0,
                    phase_rad: 0.0,
                    bipolar: true,
                    envelope: None,
                },
                ElectricBoundaryConditionIR::DirichletPotential {
                    voltage_v,
                    envelope,
                    ..
                } => {
                    let compiled_env = match envelope {
                        Some(env) => Some(compile_time_envelope(env)?),
                        None => None,
                    };
                    CompiledElectricBc {
                        kind: CompiledElectricBcKind::DirichletPotential,
                        face_mask: selector.faces,
                        all_exterior: selector.all_exterior,
                        material_id: mat_id,
                        electrode_index: None,
                        voltage_v: *voltage_v,
                        total_charge_c: 0.0,
                        center_m: [0.0; 3],
                        direction_unit: [1.0, 0.0, 0.0],
                        pitch_m: 0.0,
                        finger_pairs: 0,
                        metallization_ratio: 0.5,
                        aperture_m: 0.0,
                        frequency_hz: 0.0,
                        phase_rad: 0.0,
                        bipolar: true,
                        envelope: compiled_env,
                    }
                }
                ElectricBoundaryConditionIR::FloatingElectrode { total_charge_c, .. } => {
                    let e_idx = rbc.electrode_index.ok_or_else(|| {
                        EngineError::new("FloatingElectrode missing resolved electrode_index")
                    })? as usize;
                    if e_idx >= n_float {
                        return Err(EngineError::new(format!(
                            "FloatingElectrode electrode_index={e_idx} >= floating_electrode_count={n_float}"
                        )));
                    }
                    floating_charges[e_idx] += *total_charge_c;
                    CompiledElectricBc {
                        kind: CompiledElectricBcKind::FloatingElectrode,
                        face_mask: selector.faces,
                        all_exterior: selector.all_exterior,
                        material_id: mat_id,
                        electrode_index: Some(e_idx),
                        voltage_v: 0.0,
                        total_charge_c: *total_charge_c,
                        center_m: [0.0; 3],
                        direction_unit: [1.0, 0.0, 0.0],
                        pitch_m: 0.0,
                        finger_pairs: 0,
                        metallization_ratio: 0.5,
                        aperture_m: 0.0,
                        frequency_hz: 0.0,
                        phase_rad: 0.0,
                        bipolar: true,
                        envelope: None,
                    }
                }
                ElectricBoundaryConditionIR::IdtVoltageDrive {
                    center_m,
                    direction,
                    pitch_m,
                    finger_pairs,
                    metallization_ratio,
                    aperture_m,
                    voltage_amplitude_v,
                    frequency_hz,
                    phase_rad,
                    bipolar,
                    envelope,
                    ..
                } => {
                    let compiled_env = match envelope {
                        Some(env) => Some(compile_time_envelope(env)?),
                        None => None,
                    };
                    let dn = (direction[0] * direction[0]
                        + direction[1] * direction[1]
                        + direction[2] * direction[2])
                        .sqrt();
                    let dir_unit = if dn > 1.0e-30 {
                        [direction[0] / dn, direction[1] / dn, direction[2] / dn]
                    } else {
                        [1.0, 0.0, 0.0]
                    };
                    CompiledElectricBc {
                        kind: CompiledElectricBcKind::IdtVoltageDrive,
                        face_mask: selector.faces,
                        all_exterior: selector.all_exterior,
                        material_id: mat_id,
                        electrode_index: None,
                        voltage_v: *voltage_amplitude_v,
                        total_charge_c: 0.0,
                        center_m: *center_m,
                        direction_unit: dir_unit,
                        pitch_m: *pitch_m,
                        finger_pairs: *finger_pairs,
                        metallization_ratio: *metallization_ratio,
                        aperture_m: *aperture_m,
                        frequency_hz: *frequency_hz,
                        phase_rad: *phase_rad,
                        bipolar: *bipolar,
                        envelope: compiled_env,
                    }
                }
            };
            bcs.push(compiled);
        }

        let n_dof = n_pcell + n_float;
        let mut floating_face_counts = vec![0usize; n_float];
        let mut cells = Vec::with_capacity(n_pcell);

        // Classify all 6 face slots of every active piezo cell and precompute exact 8-octant Schur tables.
        for (phi_dof, &c) in piezo_cell_indices.iter().enumerate() {
            let ix = c % grid.nx;
            let iy = (c / grid.nx) % grid.ny;
            let iz = c / (grid.nx * grid.ny);
            let mid = grid.material_id_mask[c];
            let mat_idx = (mid - 1) as usize;
            let pz = grid.materials[mat_idx].piezoelectric.as_ref().unwrap();
            let eps_self = pz.eps_s;
            let cell_pos = grid.cell_position(c);

            let mut slots = [PiezoSlotKind::OpenCircuit; 6];
            let mut slot_d0 = [usize::MAX; 6];
            let mut slot_w0 = [0.0_f64; 6];
            let mut slot_d1 = [usize::MAX; 6];
            let mut slot_w1 = [0.0_f64; 6];
            let mut slot_dir_scale = [0.0_f64; 6];

            for slot in 0..6 {
                let axis = slot / 2;
                let is_plus = (slot % 2) == 1;
                let outward_sign: f64 = if is_plus { 1.0 } else { -1.0 };
                let h_a = grid.cell_m[axis];
                let inv_h = 1.0 / h_a;

                // Determine neighbor cell across this face.
                let nb_cell_opt: Option<usize> = match axis {
                    0 => {
                        if !is_plus {
                            if ix > 0 {
                                Some(grid.cell_idx(ix - 1, iy, iz))
                            } else if grid.periodic[0] {
                                Some(grid.cell_idx(grid.nx - 1, iy, iz))
                            } else {
                                None
                            }
                        } else if ix + 1 < grid.nx {
                            Some(grid.cell_idx(ix + 1, iy, iz))
                        } else if grid.periodic[0] {
                            Some(grid.cell_idx(0, iy, iz))
                        } else {
                            None
                        }
                    }
                    1 => {
                        if !is_plus {
                            if iy > 0 {
                                Some(grid.cell_idx(ix, iy - 1, iz))
                            } else if grid.periodic[1] {
                                Some(grid.cell_idx(ix, grid.ny - 1, iz))
                            } else {
                                None
                            }
                        } else if iy + 1 < grid.ny {
                            Some(grid.cell_idx(ix, iy + 1, iz))
                        } else if grid.periodic[1] {
                            Some(grid.cell_idx(ix, 0, iz))
                        } else {
                            None
                        }
                    }
                    _ => {
                        if !is_plus {
                            if iz > 0 {
                                Some(grid.cell_idx(ix, iy, iz - 1))
                            } else if grid.periodic[2] {
                                Some(grid.cell_idx(ix, iy, grid.nz - 1))
                            } else {
                                None
                            }
                        } else if iz + 1 < grid.nz {
                            Some(grid.cell_idx(ix, iy, iz + 1))
                        } else if grid.periodic[2] {
                            Some(grid.cell_idx(ix, iy, 0))
                        } else {
                            None
                        }
                    }
                };

                if let Some(nb_c) = nb_cell_opt {
                    let nb_dof = cell_to_phi_dof[nb_c];
                    if nb_dof != usize::MAX {
                        // Interior piezo-piezo face with exact harmonic normal-flux weight.
                        let nb_mid = grid.material_id_mask[nb_c];
                        let nb_pz = grid.materials[(nb_mid - 1) as usize]
                            .piezoelectric
                            .as_ref()
                            .unwrap();
                        let e_self = eps_self[axis][axis];
                        let e_nb = nb_pz.eps_s[axis][axis];
                        let w_side = (2.0 * e_nb) / (e_self + e_nb);
                        slots[slot] = PiezoSlotKind::Interior { nb_dof, w_side };
                        // G_s approximates +d(phi)/d(x_axis):
                        //   plus face:  +(w_side / h) * (phi_nb - phi_self)
                        //   minus face: +(w_side / h) * (phi_self - phi_nb)
                        slot_d0[slot] = phi_dof;
                        slot_w0[slot] = -outward_sign * w_side * inv_h;
                        slot_d1[slot] = nb_dof;
                        slot_w1[slot] = outward_sign * w_side * inv_h;
                        continue;
                    }
                }

                // Piezo boundary face (domain exterior or piezo-to-non-piezo interface).
                let mut fpos = cell_pos;
                fpos[axis] += 0.5 * outward_sign * h_a;
                let mut kind = PiezoSlotKind::OpenCircuit;

                for (bc_idx, bc) in bcs.iter().enumerate() {
                    if !bc.all_exterior && !bc.face_mask[slot] {
                        continue;
                    }
                    if let Some(target_mid) = bc.material_id {
                        if target_mid != mid {
                            continue;
                        }
                    }
                    match bc.kind {
                        CompiledElectricBcKind::OpenCircuit => {
                            kind = PiezoSlotKind::OpenCircuit;
                        }
                        CompiledElectricBcKind::Grounded => {
                            kind = PiezoSlotKind::Dirichlet {
                                bc_idx: usize::MAX,
                                weight: 0.0,
                            };
                        }
                        CompiledElectricBcKind::DirichletPotential => {
                            kind = PiezoSlotKind::Dirichlet {
                                bc_idx,
                                weight: 1.0,
                            };
                        }
                        CompiledElectricBcKind::FloatingElectrode => {
                            if let Some(e_idx) = bc.electrode_index {
                                kind = PiezoSlotKind::Floating {
                                    elec_dof: n_pcell + e_idx,
                                };
                            }
                        }
                        CompiledElectricBcKind::IdtVoltageDrive => {
                            if let Some(w_finger) = bc.eval_idt_finger_weight(fpos, axis) {
                                kind = PiezoSlotKind::Dirichlet {
                                    bc_idx,
                                    weight: w_finger,
                                };
                            }
                        }
                    }
                }

                slots[slot] = kind;
                match kind {
                    PiezoSlotKind::Dirichlet { .. } => {
                        // G_s = (2 * outward_sign / h) * (phi_f - phi_self)
                        slot_d0[slot] = phi_dof;
                        slot_w0[slot] = -2.0 * outward_sign * inv_h;
                        slot_dir_scale[slot] = 2.0 * outward_sign * inv_h;
                    }
                    PiezoSlotKind::Floating { elec_dof } => {
                        floating_face_counts[elec_dof - n_pcell] += 1;
                        // G_s = (2 * outward_sign / h) * (V_elec - phi_self)
                        slot_d0[slot] = phi_dof;
                        slot_w0[slot] = -2.0 * outward_sign * inv_h;
                        slot_d1[slot] = elec_dof;
                        slot_w1[slot] = 2.0 * outward_sign * inv_h;
                    }
                    PiezoSlotKind::OpenCircuit | PiezoSlotKind::Interior { .. } => {}
                }
            }

            // Build raw 6x6 8-octant permittivity matrix E6 and coupling matrix P6.
            let mut e6 = [[0.0_f64; 6]; 6];
            for s1 in 0..6 {
                let a1 = s1 / 2;
                for s2 in 0..6 {
                    let a2 = s2 / 2;
                    e6[s1][s2] = if s1 == s2 {
                        0.5 * eps_self[a1][a1]
                    } else if a1 == a2 {
                        0.0
                    } else {
                        0.25 * eps_self[a1][a2]
                    };
                }
            }
            let mut p6 = [[0.0_f64; 6]; 6];
            for s in 0..6 {
                let a = s / 2;
                for i in 0..6 {
                    p6[s][i] = 0.5 * pz.e_voigt[a][i];
                }
            }

            let mut k_slots = [0usize; 6];
            let mut k_count = 0usize;
            let mut oc_slots = [0usize; 6];
            let mut oc_count = 0usize;
            for s in 0..6 {
                if matches!(slots[s], PiezoSlotKind::OpenCircuit) {
                    oc_slots[oc_count] = s;
                    oc_count += 1;
                } else {
                    k_slots[k_count] = s;
                    k_count += 1;
                }
            }

            let mut e_tilde = [[0.0_f64; 6]; 6];
            let mut p_tilde = [[0.0_f64; 6]; 6];
            let mut c_oc = [[0.0_f64; 6]; 6];
            let mut oc_from_k = [[0.0_f64; 6]; 6];
            let mut oc_from_eps = [[0.0_f64; 6]; 6];

            if oc_count == 0 {
                e_tilde = e6;
                p_tilde = p6;
            } else {
                let mut e_oo = [[0.0_f64; 6]; 6];
                for a in 0..oc_count {
                    for b in 0..oc_count {
                        e_oo[a][b] = e6[oc_slots[a]][oc_slots[b]];
                    }
                }
                let e_oo_inv = invert_small_spd(&e_oo, oc_count)?;
                for a in 0..oc_count {
                    for b in 0..k_count {
                        let sk = k_slots[b];
                        let mut sum = 0.0;
                        for r in 0..oc_count {
                            sum += e_oo_inv[a][r] * e6[oc_slots[r]][sk];
                        }
                        oc_from_k[a][b] = sum;
                    }
                    for i in 0..6 {
                        let mut sum = 0.0;
                        for r in 0..oc_count {
                            sum += e_oo_inv[a][r] * p6[oc_slots[r]][i];
                        }
                        oc_from_eps[a][i] = sum;
                    }
                }
                for a in 0..k_count {
                    let sa = k_slots[a];
                    for b in 0..k_count {
                        let sb = k_slots[b];
                        let mut corr = 0.0;
                        for r in 0..oc_count {
                            corr += e6[sa][oc_slots[r]] * oc_from_k[r][b];
                        }
                        e_tilde[sa][sb] = e6[sa][sb] - corr;
                    }
                    for i in 0..6 {
                        let mut corr = 0.0;
                        for r in 0..oc_count {
                            corr += e6[sa][oc_slots[r]] * oc_from_eps[r][i];
                        }
                        p_tilde[sa][i] = p6[sa][i] - corr;
                    }
                }
                // Symmetrize E_tilde and assemble symmetric PSD C_oc.
                for a in 0..k_count {
                    let sa = k_slots[a];
                    for b in (a + 1)..k_count {
                        let sb = k_slots[b];
                        let avg = 0.5 * (e_tilde[sa][sb] + e_tilde[sb][sa]);
                        e_tilde[sa][sb] = avg;
                        e_tilde[sb][sa] = avg;
                    }
                }
                for i in 0..6 {
                    for j in 0..6 {
                        let mut sum = 0.0;
                        for r in 0..oc_count {
                            sum += p6[oc_slots[r]][i] * oc_from_eps[r][j];
                        }
                        c_oc[i][j] = sum;
                    }
                }
            }

            cells.push(PiezoCellData {
                cell_idx: c,
                phi_dof,
                mat_idx,
                slots,
                slot_d0,
                slot_w0,
                slot_d1,
                slot_w1,
                slot_dir_scale,
                k_count,
                k_slots,
                oc_count,
                oc_slots,
                e6,
                e_tilde,
                p_tilde,
                c_oc,
                oc_from_k,
                oc_from_eps,
            });
        }

        // Assemble sparse symmetric K_{phi,phi} and discover connected components for gauge pinning.
        let mut rows: Vec<BTreeMap<usize, f64>> = vec![BTreeMap::new(); n_dof];
        let mut dof_has_dirichlet = vec![false; n_dof];
        let vc = grid.vc;

        for cd in &cells {
            for a in 0..cd.k_count {
                let sa = cd.k_slots[a];
                if matches!(cd.slots[sa], PiezoSlotKind::Dirichlet { .. }) {
                    dof_has_dirichlet[cd.phi_dof] = true;
                }
                let da = [(cd.slot_d0[sa], cd.slot_w0[sa]), (cd.slot_d1[sa], cd.slot_w1[sa])];
                for b in 0..cd.k_count {
                    let sb = cd.k_slots[b];
                    let coeff = vc * cd.e_tilde[sa][sb];
                    if coeff == 0.0 {
                        continue;
                    }
                    let db = [(cd.slot_d0[sb], cd.slot_w0[sb]), (cd.slot_d1[sb], cd.slot_w1[sb])];
                    for &(ra, wa) in &da {
                        if ra == usize::MAX || wa == 0.0 {
                            continue;
                        }
                        for &(cb, wb) in &db {
                            if cb == usize::MAX || wb == 0.0 {
                                continue;
                            }
                            *rows[ra].entry(cb).or_insert(0.0) += coeff * wa * wb;
                        }
                    }
                }
            }
        }

        // Connected component discovery on the electrostatic graph (cells + floating electrodes).
        let mut comp_id = vec![usize::MAX; n_dof];
        let mut is_gauge_pinned = vec![false; n_dof];
        for e in 0..n_float {
            if floating_face_counts[e] == 0 {
                if floating_charges[e].abs() > 1.0e-24 {
                    return Err(EngineError::new(format!(
                        "FloatingElectrode index {e} matched zero piezo boundary faces but carries non-zero charge {:.3e} C",
                        floating_charges[e]
                    )));
                }
                is_gauge_pinned[n_pcell + e] = true;
                comp_id[n_pcell + e] = usize::MAX - 1;
            }
        }
        let mut next_comp = 0usize;
        for start in 0..n_dof {
            if comp_id[start] != usize::MAX {
                continue;
            }
            let mut q = VecDeque::new();
            q.push_back(start);
            comp_id[start] = next_comp;
            let mut pinned = dof_has_dirichlet[start];
            let mut min_dof = start;
            while let Some(u) = q.pop_front() {
                if dof_has_dirichlet[u] {
                    pinned = true;
                }
                min_dof = min_dof.min(u);
                for &v in rows[u].keys() {
                    if comp_id[v] == usize::MAX {
                        comp_id[v] = next_comp;
                        q.push_back(v);
                    }
                }
            }
            if !pinned {
                is_gauge_pinned[min_dof] = true;
            }
            next_comp += 1;
        }

        // Apply gauge pinning to rows/cols (symmetric identity row/col on pinned gauge DOFs).
        for i in 0..n_dof {
            if is_gauge_pinned[i] {
                rows[i].clear();
                rows[i].insert(i, 1.0);
            } else {
                rows[i].retain(|&c, _| !is_gauge_pinned[c]);
                rows[i].entry(i).or_insert(0.0);
            }
        }

        // Build final CSR arrays.
        let mut row_ptr = Vec::with_capacity(n_dof + 1);
        let mut col_idx = Vec::new();
        let mut vals = Vec::new();
        let mut diag_inv = vec![0.0_f64; n_dof];
        for r in 0..n_dof {
            row_ptr.push(col_idx.len());
            for (&c, &v) in &rows[r] {
                if c == r || v != 0.0 {
                    col_idx.push(c);
                    vals.push(v);
                    if c == r && v > 1.0e-300 {
                        diag_inv[r] = 1.0 / v;
                    }
                }
            }
        }
        row_ptr.push(col_idx.len());

        // Shortest-axes permutation for minimal skyline bandwidth (floating electrodes placed last!).
        let mut axes = [(grid.nx, 0usize), (grid.ny, 1usize), (grid.nz, 2usize)];
        axes.sort_by_key(|&(dim, _)| dim);
        let ax0 = axes[0].1;
        let ax1 = axes[1].1;
        let ax2 = axes[2].1;
        let mut cell_order: Vec<(usize, usize, usize, usize)> = Vec::with_capacity(n_pcell);
        for (dof, &c) in piezo_cell_indices.iter().enumerate() {
            let coords = [c % grid.nx, (c / grid.nx) % grid.ny, c / (grid.nx * grid.ny)];
            cell_order.push((coords[ax2], coords[ax1], coords[ax0], dof));
        }
        cell_order.sort_unstable();
        let mut perm = vec![0usize; n_dof];
        let mut inv_perm = vec![0usize; n_dof];
        for (p_idx, &(_, _, _, orig_dof)) in cell_order.iter().enumerate() {
            perm[orig_dof] = p_idx;
            inv_perm[p_idx] = orig_dof;
        }
        for e in 0..n_float {
            let orig = n_pcell + e;
            perm[orig] = orig;
            inv_perm[orig] = orig;
        }

        const MAX_SKYLINE_ENTRIES: usize = 4_000_000;
        let factor = if n_dof <= 16_384 {
            SkylineCholesky::factorize(
                n_dof,
                &row_ptr,
                &col_idx,
                &vals,
                perm,
                inv_perm,
                MAX_SKYLINE_ENTRIES,
            )?
        } else {
            None
        };

        let solver = PiezoGaussSolver {
            n_dof,
            row_ptr,
            col_idx,
            vals,
            diag_inv,
            is_gauge_pinned,
            factor,
        };

        Ok(Some(Self {
            n_cells: nc,
            n_pcell,
            n_float,
            n_dof,
            cell_to_phi_dof,
            cells,
            bcs,
            floating_charges,
            solver,
        }))
    }

    /// Solve the quasi-electrostatic Gauss equation `K_{phi,phi} Phi = K_{phi,u} eps + q_ext - r_Dir(t)`
    /// and populate `phi_e`, `e_field`, `d_field`, `sigma_piezo = -e^T E`, `e_elec_j`, `e_coup_j`,
    /// `gauss_residual_norm`, and `max_abs_phi_e_v`.
    ///
    /// When `homogeneous == true`, all Dirichlet voltages, IDT drives, free volume charges, and
    /// floating electrode charges are zeroed so the resulting map `eps -> sigma_piezo(eps)` is
    /// strictly linear and symmetric positive semidefinite!
    pub fn solve_for_strain(
        &self,
        grid: &StaggeredVirieuxGrid,
        cell_e_voigt: &[[f64; 6]],
        t_s: f64,
        homogeneous: bool,
        out: &mut PiezoEvalState,
    ) -> Result<(), EngineError> {
        out.ensure_sizes(self.n_cells, self.n_dof, self.n_float);
        out.phi_e.fill(0.0);
        out.e_field.fill([0.0; 3]);
        out.d_field.fill([0.0; 3]);
        out.sigma_piezo.fill([0.0; 6]);
        out.floating_voltages.fill(0.0);

        let mut bc_voltages = vec![0.0_f64; self.bcs.len()];
        if !homogeneous {
            for (idx, bc) in self.bcs.iter().enumerate() {
                bc_voltages[idx] = bc.eval_voltage(t_s)?;
            }
        }

        let vc = grid.vc;
        let mut rhs = vec![0.0_f64; self.n_dof];
        if !homogeneous {
            for e in 0..self.n_float {
                rhs[self.n_pcell + e] += self.floating_charges[e];
            }
        }

        for cd in &self.cells {
            let eps = cell_e_voigt[cd.cell_idx];
            if !homogeneous {
                let pz = grid.materials[cd.mat_idx].piezoelectric.as_ref().unwrap();
                if pz.free_charge_density != 0.0 {
                    rhs[cd.phi_dof] += vc * pz.free_charge_density;
                }
            }
            let mut g_dir = [0.0_f64; 6];
            if !homogeneous {
                for a in 0..cd.k_count {
                    let s = cd.k_slots[a];
                    if let PiezoSlotKind::Dirichlet { bc_idx, weight } = cd.slots[s] {
                        if bc_idx != usize::MAX && weight != 0.0 {
                            g_dir[s] = cd.slot_dir_scale[s] * weight * bc_voltages[bc_idx];
                        }
                    }
                }
            }
            for a in 0..cd.k_count {
                let sa = cd.k_slots[a];
                let mut flux = 0.0_f64;
                for i in 0..6 {
                    flux += cd.p_tilde[sa][i] * eps[i];
                }
                if !homogeneous {
                    for b in 0..cd.k_count {
                        let sb = cd.k_slots[b];
                        if g_dir[sb] != 0.0 {
                            flux -= cd.e_tilde[sa][sb] * g_dir[sb];
                        }
                    }
                }
                let contrib = vc * flux;
                if contrib != 0.0 {
                    let d0 = cd.slot_d0[sa];
                    if d0 != usize::MAX {
                        rhs[d0] += cd.slot_w0[sa] * contrib;
                    }
                    let d1 = cd.slot_d1[sa];
                    if d1 != usize::MAX {
                        rhs[d1] += cd.slot_w1[sa] * contrib;
                    }
                }
            }
        }

        let gauss_res = self.solver.solve(&rhs, &mut out.phi_dofs)?;

        let mut e_elec_j = 0.0_f64;
        let mut e_coup_j = 0.0_f64;
        let mut max_abs_phi = 0.0_f64;
        for &v in &out.phi_dofs {
            max_abs_phi = max_abs_phi.max(v.abs());
        }
        out.charge_work_j = 0.0;
        for e in 0..self.n_float {
            out.floating_voltages[e] = out.phi_dofs[self.n_pcell + e];
            if !homogeneous {
                out.charge_work_j += self.floating_charges[e] * out.floating_voltages[e];
            }
        }

        for cd in &self.cells {
            let c = cd.cell_idx;
            let eps = cell_e_voigt[c];
            let pz = grid.materials[cd.mat_idx].piezoelectric.as_ref().unwrap();
            let phi_c = out.phi_dofs[cd.phi_dof];
            out.phi_e[c] = phi_c;
            if !homogeneous && pz.free_charge_density != 0.0 {
                out.charge_work_j += vc * pz.free_charge_density * phi_c;
            }

            let mut g6 = [0.0_f64; 6];
            let mut g_k = [0.0_f64; 6];
            for a in 0..cd.k_count {
                let s = cd.k_slots[a];
                let mut gs = 0.0_f64;
                if cd.slot_d0[s] != usize::MAX {
                    gs += cd.slot_w0[s] * out.phi_dofs[cd.slot_d0[s]];
                }
                if cd.slot_d1[s] != usize::MAX {
                    gs += cd.slot_w1[s] * out.phi_dofs[cd.slot_d1[s]];
                }
                if !homogeneous {
                    if let PiezoSlotKind::Dirichlet { bc_idx, weight } = cd.slots[s] {
                        if bc_idx != usize::MAX && weight != 0.0 {
                            gs += cd.slot_dir_scale[s] * weight * bc_voltages[bc_idx];
                        }
                    }
                }
                g6[s] = gs;
                g_k[a] = gs;
            }
            for a in 0..cd.oc_count {
                let so = cd.oc_slots[a];
                let mut go = 0.0_f64;
                for i in 0..6 {
                    go += cd.oc_from_eps[a][i] * eps[i];
                }
                for b in 0..cd.k_count {
                    go -= cd.oc_from_k[a][b] * g_k[b];
                }
                g6[so] = go;
            }

            let g_avg = [
                0.5 * (g6[0] + g6[1]),
                0.5 * (g6[2] + g6[3]),
                0.5 * (g6[4] + g6[5]),
            ];
            let e_vec = [-g_avg[0], -g_avg[1], -g_avg[2]];
            out.e_field[c] = e_vec;

            // Polarization p = e * eps_voigt, electric displacement D = p + eps^S * E.
            let mut p_vec = [0.0_f64; 3];
            for k in 0..3 {
                let mut s = 0.0;
                for i in 0..6 {
                    s += pz.e_voigt[k][i] * eps[i];
                }
                p_vec[k] = s;
            }
            let mut d_vec = [0.0_f64; 3];
            for k in 0..3 {
                d_vec[k] = p_vec[k]
                    + pz.eps_s[k][0] * e_vec[0]
                    + pz.eps_s[k][1] * e_vec[1]
                    + pz.eps_s[k][2] * e_vec[2];
            }
            out.d_field[c] = d_vec;

            // Piezoelectric stress sigma_piezo = -e^T * E = +e^T * g_avg [Pa].
            let mut sig = [0.0_f64; 6];
            for i in 0..6 {
                sig[i] = pz.e_voigt[0][i] * g_avg[0]
                    + pz.e_voigt[1][i] * g_avg[1]
                    + pz.e_voigt[2][i] * g_avg[2];
            }
            out.sigma_piezo[c] = sig;

            // Exact 8-octant electrostatic energy: 0.5 * V_c * g6^T E6 g6.
            let mut quad = 0.0_f64;
            for s1 in 0..6 {
                let g1 = g6[s1];
                if g1 == 0.0 {
                    continue;
                }
                let mut row_dot = 0.0;
                for s2 in 0..6 {
                    row_dot += cd.e6[s1][s2] * g6[s2];
                }
                quad += g1 * row_dot;
            }
            e_elec_j += 0.5 * vc * quad;
            e_coup_j += vc * (g_avg[0] * p_vec[0] + g_avg[1] * p_vec[1] + g_avg[2] * p_vec[2]);
        }

        out.e_elec_j = e_elec_j;
        out.e_coup_j = e_coup_j;
        out.gauss_residual_norm = gauss_res;
        out.max_abs_phi_e_v = max_abs_phi;
        out.valid = true;
        Ok(())
    }
}
