//! Staggered Virieux (3D + split-anisotropy localized `theta_c`), `PlaneStress2D`
//! (exact 3-equation anisotropic Schur condensation), and `Lebedev4Grid` spatial
//! discretizations for the reference Rust FDM CPU elastodynamics engine.
//!
//! All forces `f_tot = -dU_elim/du` and effective fields
//! `H_mel = -(1/(mu0*Ms*V_c)) dU_elim/dm` are exact algebraic derivatives of one
//! shared discrete variational potential `U_elim(m, u)` (Theorem 1.1).

use std::collections::HashMap;

use fullmag_ir::{
    FdmElastodynamicsPlanIR, FdmMechanicalLayoutIR, MagnetostrictionLawIR,
    MechanicalBoundaryConditionIR, MechanicalDampingIR, MechanicalLoadIR,
    ResolvedElasticMaterialPlanIR,
};

use crate::{EngineError, MU0};

use super::piezo::{PiezoMaterialData, PiezoSystem};

/// Voigt upper-triangle (21 entries) to full symmetric 6x6 matrix.
/// Order: `[11, 22, 33, 23, 13, 12]` (0-based `[0..6]`).
#[inline]
pub fn upper21_to_mat6(u: &[f64; 21]) -> [[f64; 6]; 6] {
    let mut m = [[0.0_f64; 6]; 6];
    let mut idx = 0usize;
    for i in 0..6 {
        for j in i..6 {
            let v = u[idx];
            m[i][j] = v;
            m[j][i] = v;
            idx += 1;
        }
    }
    m
}

/// 6x6 Voigt stress Bond transformation matrix `M_sigma(R)` such that
/// `sigma_V^lab = M_sigma(R) sigma_V^cryst` and `eps_V^cryst = M_sigma(R)^T eps_V^lab`.
pub fn bond_stress_matrix(r: &[[f64; 3]; 3]) -> [[f64; 6]; 6] {
    let r11 = r[0][0];
    let r12 = r[0][1];
    let r13 = r[0][2];
    let r21 = r[1][0];
    let r22 = r[1][1];
    let r23 = r[1][2];
    let r31 = r[2][0];
    let r32 = r[2][1];
    let r33 = r[2][2];
    [
        [r11 * r11, r12 * r12, r13 * r13, 2.0 * r12 * r13, 2.0 * r11 * r13, 2.0 * r11 * r12],
        [r21 * r21, r22 * r22, r23 * r23, 2.0 * r22 * r23, 2.0 * r21 * r23, 2.0 * r21 * r22],
        [r31 * r31, r32 * r32, r33 * r33, 2.0 * r32 * r33, 2.0 * r31 * r33, 2.0 * r31 * r32],
        [
            r21 * r31,
            r22 * r32,
            r23 * r33,
            r22 * r33 + r23 * r32,
            r21 * r33 + r23 * r31,
            r21 * r32 + r22 * r31,
        ],
        [
            r11 * r31,
            r12 * r32,
            r13 * r33,
            r12 * r33 + r13 * r32,
            r11 * r33 + r13 * r31,
            r11 * r32 + r12 * r31,
        ],
        [
            r11 * r21,
            r12 * r22,
            r13 * r23,
            r12 * r23 + r13 * r22,
            r11 * r23 + r13 * r21,
            r11 * r22 + r12 * r21,
        ],
    ]
}

/// Invert a symmetric positive-definite 3x3 matrix using exact Cramer's rule.
pub fn invert_3x3(a: &[[f64; 3]; 3]) -> Result<[[f64; 3]; 3], EngineError> {
    let c00 = a[1][1] * a[2][2] - a[1][2] * a[2][1];
    let c01 = -(a[1][0] * a[2][2] - a[1][2] * a[2][0]);
    let c02 = a[1][0] * a[2][1] - a[1][1] * a[2][0];
    let det = a[0][0] * c00 + a[0][1] * c01 + a[0][2] * c02;
    if !det.is_finite() || det.abs() <= 1.0e-300 {
        return Err(EngineError::new("singular 3x3 elastic stiffness subblock"));
    }
    let inv_det = 1.0 / det;
    let c10 = -(a[0][1] * a[2][2] - a[0][2] * a[2][1]);
    let c11 = a[0][0] * a[2][2] - a[0][2] * a[2][0];
    let c12 = -(a[0][0] * a[2][1] - a[0][1] * a[2][0]);
    let c20 = a[0][1] * a[1][2] - a[0][2] * a[1][1];
    let c21 = -(a[0][0] * a[1][2] - a[0][2] * a[1][0]);
    let c22 = a[0][0] * a[1][1] - a[0][1] * a[1][0];
    Ok([
        [c00 * inv_det, c10 * inv_det, c20 * inv_det],
        [c01 * inv_det, c11 * inv_det, c21 * inv_det],
        [c02 * inv_det, c12 * inv_det, c22 * inv_det],
    ])
}

/// Solve a general 3x3 linear system `A x = b` via partial pivoting.
pub fn solve_3x3(mut a: [[f64; 3]; 3], mut b: [f64; 3]) -> Result<[f64; 3], EngineError> {
    for k in 0..3 {
        let mut piv = k;
        let mut max_val = a[k][k].abs();
        for i in (k + 1)..3 {
            let v = a[i][k].abs();
            if v > max_val {
                max_val = v;
                piv = i;
            }
        }
        if !max_val.is_finite() || max_val <= 1.0e-300 {
            return Err(EngineError::new("singular 3x3 linear system"));
        }
        if piv != k {
            a.swap(k, piv);
            b.swap(k, piv);
        }
        for i in (k + 1)..3 {
            let f = a[i][k] / a[k][k];
            for j in k..3 {
                a[i][j] -= f * a[k][j];
            }
            b[i] -= f * b[k];
        }
    }
    let mut x = [0.0; 3];
    for i in (0..3).rev() {
        let mut s = b[i];
        for j in (i + 1)..3 {
            s -= a[i][j] * x[j];
        }
        x[i] = s / a[i][i];
    }
    Ok(x)
}

/// Exact Jacobi symmetric eigenvalue solver for small symmetric 6x6 matrices.
pub fn symmetric_eigenvalues_6x6(mut a: [[f64; 6]; 6]) -> [f64; 6] {
    for _ in 0..80 {
        let mut max_off = 0.0_f64;
        let mut p = 0usize;
        let mut q = 1usize;
        for i in 0..6 {
            for j in (i + 1)..6 {
                let v = a[i][j].abs();
                if v > max_off {
                    max_off = v;
                    p = i;
                    q = j;
                }
            }
        }
        if max_off <= 1.0e-15 * (a[p][p].abs() + a[q][q].abs() + 1.0e-30) {
            break;
        }
        let tau = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
        let t = if tau >= 0.0 {
            1.0 / (tau + (1.0 + tau * tau).sqrt())
        } else {
            -1.0 / (-tau + (1.0 + tau * tau).sqrt())
        };
        let c = 1.0 / (1.0 + t * t).sqrt();
        let s = t * c;
        let app = a[p][p];
        let aqq = a[q][q];
        let apq = a[p][q];
        a[p][p] = app - t * apq;
        a[q][q] = aqq + t * apq;
        a[p][q] = 0.0;
        a[q][p] = 0.0;
        for r in 0..6 {
            if r != p && r != q {
                let arp = a[r][p];
                let arq = a[r][q];
                a[r][p] = c * arp - s * arq;
                a[p][r] = a[r][p];
                a[r][q] = s * arp + c * arq;
                a[q][r] = a[r][q];
            }
        }
    }
    let mut eigs = [a[0][0], a[1][1], a[2][2], a[3][3], a[4][4], a[5][5]];
    eigs.sort_by(|x, y| x.total_cmp(y));
    eigs
}

/// Exact spectral norm in the orthonormal Kelvin-Mandel basis `||S_KM M S_KM||_2`.
pub fn kelvin_mandel_spectral_norm(mat: &[[f64; 6]; 6]) -> f64 {
    let s = [1.0, 1.0, 1.0, 2.0_f64.sqrt(), 2.0_f64.sqrt(), 2.0_f64.sqrt()];
    let mut km = [[0.0_f64; 6]; 6];
    for i in 0..6 {
        for j in 0..6 {
            km[i][j] = s[i] * mat[i][j] * s[j];
        }
    }
    let eigs = symmetric_eigenvalues_6x6(km);
    eigs.iter().map(|v| v.abs()).fold(0.0_f64, f64::max)
}

/// Invert a symmetric positive-definite 6x6 matrix via Gauss-Jordan elimination with partial pivoting.
pub fn invert_6x6(a_in: &[[f64; 6]; 6]) -> Result<[[f64; 6]; 6], EngineError> {
    let mut aug = [[0.0_f64; 12]; 6];
    for i in 0..6 {
        for j in 0..6 {
            aug[i][j] = a_in[i][j];
        }
        aug[i][6 + i] = 1.0;
    }
    for col in 0..6 {
        let mut piv = col;
        let mut best = aug[col][col].abs();
        for r in (col + 1)..6 {
            let v = aug[r][col].abs();
            if v > best {
                best = v;
                piv = r;
            }
        }
        if !best.is_finite() || best <= 1.0e-300 {
            return Err(EngineError::new("singular 6x6 elastic stiffness matrix"));
        }
        if piv != col {
            aug.swap(col, piv);
        }
        let inv_p = 1.0 / aug[col][col];
        for k in col..12 {
            aug[col][k] *= inv_p;
        }
        for r in 0..6 {
            if r == col {
                continue;
            }
            let f = aug[r][col];
            if f == 0.0 {
                continue;
            }
            for k in col..12 {
                aug[r][k] -= f * aug[col][k];
            }
        }
    }
    let mut inv = [[0.0_f64; 6]; 6];
    for i in 0..6 {
        for j in 0..6 {
            inv[i][j] = aug[i][6 + j];
        }
    }
    Ok(inv)
}

/// Exact Section 3.1 volumetric-deviatoric split for isotropic and arbitrary Born-SPD anisotropic media:
///   `C = C_red + lambda_split * m_tr m_tr^T`, `C_red > 0`, `lambda_split > 0`.
/// Also computes the Augmented-Lagrangian stiffness `C_AL = C_red + gamma_AL * m_tr m_tr^T`
/// with `gamma_AL = min(20 * mu_eff, lambda_split)` for condition-number-independent Uzawa solves.
/// Returns `(mu_eff, lambda_split, c_red, gamma_al, c_al)`.
pub fn compute_volumetric_deviatoric_split(
    c_lab: &[[f64; 6]; 6],
) -> Result<(f64, f64, [[f64; 6]; 6], f64, [[f64; 6]; 6]), EngineError> {
    let mu_eff = ((c_lab[0][0] + c_lab[1][1] + c_lab[2][2]
        - c_lab[0][1]
        - c_lab[0][2]
        - c_lab[1][2])
        / 15.0
        + (c_lab[3][3] + c_lab[4][4] + c_lab[5][5]) / 5.0)
        .max(1.0e-30);
    let c_inv = invert_6x6(c_lab)?;
    let mut m_cinv_m = 0.0_f64;
    for i in 0..3 {
        for j in 0..3 {
            m_cinv_m += c_inv[i][j];
        }
    }
    if !m_cinv_m.is_finite() || m_cinv_m <= 1.0e-300 {
        return Err(EngineError::new(
            "non-positive Reuss bulk compliance in volumetric-deviatoric split",
        ));
    }
    let kappa_reuss = 1.0 / m_cinv_m;
    let lam_try = kappa_reuss - (2.0 / 3.0) * mu_eff;
    let lambda_split = if lam_try > 0.0 {
        let mut c_try = *c_lab;
        for i in 0..3 {
            for j in 0..3 {
                c_try[i][j] -= lam_try;
            }
        }
        let min_eig = symmetric_eigenvalues_6x6(c_try)[0];
        if min_eig.is_finite() && min_eig >= 0.05 * mu_eff {
            lam_try
        } else {
            0.5 * kappa_reuss
        }
    } else {
        0.5 * kappa_reuss
    };

    let mut c_red = *c_lab;
    for i in 0..3 {
        for j in 0..3 {
            c_red[i][j] -= lambda_split;
        }
    }
    let gamma_al = (20.0 * mu_eff).min(lambda_split).max(0.0);
    let mut c_al = c_red;
    for i in 0..3 {
        for j in 0..3 {
            c_al[i][j] += gamma_al;
        }
    }
    Ok((mu_eff, lambda_split, c_red, gamma_al, c_al))
}

/// Controls which 3x3 normal stiffness block is applied during stress/stiffness evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ElasticStiffnessMode {
    /// Primal full stiffness `C_lab` (bit-exact default for all compressible runs).
    #[default]
    Full,
    /// Deviatoric/reduced stiffness `C_red = C_lab - lambda_split * m_tr m_tr^T`.
    Reduced,
    /// Augmented-Lagrangian stiffness `C_AL = C_red + gamma_AL * m_tr m_tr^T`.
    AugmentedLagrangian,
}

/// Exact 3-equation anisotropic `PlaneStress2D` Schur condensation (`sigma_zz = sigma_yz = sigma_xz = 0`).
/// Partitions engineering Voigt indices into in-plane `a = [0(xx), 1(yy), 5(xy)]`
/// and out-of-plane `b = [2(zz), 3(yz), 4(xz)]`.
#[derive(Debug, Clone)]
pub struct PlaneStressCondensation {
    pub c_tilde_aa: [[f64; 3]; 3],
    pub eta_tilde_aa: [[f64; 3]; 3],
    pub c_bb_inv: [[f64; 3]; 3],
    pub c_bb_inv_ba: [[f64; 3]; 3],
    pub c_ab_c_bb_inv: [[f64; 3]; 3],
}

impl PlaneStressCondensation {
    pub fn from_stiffness(c: &[[f64; 6]; 6]) -> Result<Self, EngineError> {
        Self::from_stiffness_and_viscosity(c, &[[0.0; 6]; 6])
    }

    pub fn from_stiffness_and_viscosity(
        c: &[[f64; 6]; 6],
        eta: &[[f64; 6]; 6],
    ) -> Result<Self, EngineError> {
        const A: [usize; 3] = [0, 1, 5];
        const B: [usize; 3] = [2, 3, 4];
        let mut c_aa = [[0.0; 3]; 3];
        let mut c_ab = [[0.0; 3]; 3];
        let mut c_ba = [[0.0; 3]; 3];
        let mut c_bb = [[0.0; 3]; 3];
        let mut eta_aa = [[0.0; 3]; 3];
        let mut eta_ab = [[0.0; 3]; 3];
        let mut eta_ba = [[0.0; 3]; 3];
        let mut eta_bb = [[0.0; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                c_aa[i][j] = c[A[i]][A[j]];
                c_ab[i][j] = c[A[i]][B[j]];
                c_ba[i][j] = c[B[i]][A[j]];
                c_bb[i][j] = c[B[i]][B[j]];
                eta_aa[i][j] = eta[A[i]][A[j]];
                eta_ab[i][j] = eta[A[i]][B[j]];
                eta_ba[i][j] = eta[B[i]][A[j]];
                eta_bb[i][j] = eta[B[i]][B[j]];
            }
        }
        let c_bb_inv = invert_3x3(&c_bb)?;
        let mut c_bb_inv_ba = [[0.0; 3]; 3];
        let mut c_ab_c_bb_inv = [[0.0; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                let mut s1 = 0.0;
                let mut s2 = 0.0;
                for k in 0..3 {
                    s1 += c_bb_inv[i][k] * c_ba[k][j];
                    s2 += c_ab[i][k] * c_bb_inv[k][j];
                }
                c_bb_inv_ba[i][j] = s1;
                c_ab_c_bb_inv[i][j] = s2;
            }
        }
        let mut c_tilde_aa = c_aa;
        for i in 0..3 {
            for j in 0..3 {
                let mut corr = 0.0;
                for k in 0..3 {
                    corr += c_ab[i][k] * c_bb_inv_ba[k][j];
                }
                c_tilde_aa[i][j] -= corr;
            }
        }
        // Variationally consistent PSD projected in-plane viscosity:
        //   eta_tilde_aa = [I, -L^T] eta [I; -L], where L = C_bb^{-1} C_ba (guaranteed PSD!).
        let mut eta_tilde_aa = eta_aa;
        let mut eta_bb_l = [[0.0; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                let mut s = 0.0;
                for k in 0..3 {
                    s += eta_bb[i][k] * c_bb_inv_ba[k][j];
                }
                eta_bb_l[i][j] = s;
            }
        }
        for i in 0..3 {
            for j in 0..3 {
                let mut corr = 0.0;
                for k in 0..3 {
                    corr += -eta_ab[i][k] * c_bb_inv_ba[k][j]
                        - c_bb_inv_ba[k][i] * eta_ba[k][j]
                        + c_bb_inv_ba[k][i] * eta_bb_l[k][j];
                }
                eta_tilde_aa[i][j] += corr;
            }
        }
        // Enforce exact symmetry on both condensed 3x3 tensors.
        for i in 0..3 {
            for j in (i + 1)..3 {
                let avg_c = 0.5 * (c_tilde_aa[i][j] + c_tilde_aa[j][i]);
                c_tilde_aa[i][j] = avg_c;
                c_tilde_aa[j][i] = avg_c;
                let avg_e = 0.5 * (eta_tilde_aa[i][j] + eta_tilde_aa[j][i]);
                eta_tilde_aa[i][j] = avg_e;
                eta_tilde_aa[j][i] = avg_e;
            }
        }
        Ok(Self {
            c_tilde_aa,
            eta_tilde_aa,
            c_bb_inv,
            c_bb_inv_ba,
            c_ab_c_bb_inv,
        })
    }

    /// Reconstruct out-of-plane engineering strains `e_b = [eps_zz, 2*eps_yz, 2*eps_xz]`
    /// from in-plane engineering strains `e_a = [eps_xx, eps_yy, 2*eps_xy]` and
    /// out-of-plane eigenstress `p_b = [p_zz, p_yz, p_xz]`.
    #[inline]
    pub fn reconstruct_eb(&self, e_a: [f64; 3], p_b: [f64; 3]) -> [f64; 3] {
        let mut e_b = [0.0; 3];
        for i in 0..3 {
            let mut s = 0.0;
            for j in 0..3 {
                s += self.c_bb_inv_ba[i][j] * e_a[j] + self.c_bb_inv[i][j] * p_b[j];
            }
            e_b[i] = -s;
        }
        e_b
    }

    /// Out-of-plane elastic self-energy density `0.5 * p_b^T C_bb^{-1} p_b` induced by
    /// eliminating `e_b* = -C_bb^{-1}(C_ba e_a + p_b)`.
    #[inline]
    pub fn pb_elastic_energy_density(&self, p_b: [f64; 3]) -> f64 {
        let mut q = 0.0;
        for i in 0..3 {
            let mut s = 0.0;
            for j in 0..3 {
                s += self.c_bb_inv[i][j] * p_b[j];
            }
            q += p_b[i] * s;
        }
        0.5 * q
    }

    /// Condensed in-plane stress `sigma_a = C_tilde_aa(theta) * e_a + (p_a - C_ab C_bb^-1 p_b)`.
    #[inline]
    pub fn condensed_inplane_stress(&self, e_a: [f64; 3], p_a: [f64; 3], p_b: [f64; 3]) -> [f64; 3] {
        self.condensed_inplane_stress_theta(e_a, p_a, p_b, 1.0)
    }

    /// Condensed in-plane stress with localized interface stabilizer `theta` on normal–shear entries `(0,2)/(1,2)`.
    #[inline]
    pub fn condensed_inplane_stress_theta(
        &self,
        e_a: [f64; 3],
        p_a: [f64; 3],
        p_b: [f64; 3],
        theta: f64,
    ) -> [f64; 3] {
        let mut out = [0.0; 3];
        for i in 0..3 {
            let mut s = p_a[i];
            for j in 0..3 {
                let w = if (i == 2) != (j == 2) { theta } else { 1.0 };
                s += w * self.c_tilde_aa[i][j] * e_a[j] - self.c_ab_c_bb_inv[i][j] * p_b[j];
            }
            out[i] = s;
        }
        out
    }

    /// Condensed in-plane Kelvin–Voigt viscous stress `eta_tilde_aa(theta) * edot_a`.
    #[inline]
    pub fn condensed_inplane_viscous_stress(&self, edot_a: [f64; 3], theta: f64) -> [f64; 3] {
        let mut out = [0.0; 3];
        for i in 0..3 {
            let mut s = 0.0;
            for j in 0..3 {
                let w = if (i == 2) != (j == 2) { theta } else { 1.0 };
                s += w * self.eta_tilde_aa[i][j] * edot_a[j];
            }
            out[i] = s;
        }
        out
    }
}

/// Prepared material parameters in lab and crystal frames for fast CPU evaluation.
#[derive(Debug, Clone)]
pub struct ElasticMaterialData {
    pub material_id: u16,
    pub object_id: String,
    pub geometry_name: String,
    pub is_ferromagnet: bool,
    pub density: f64,
    pub c_lab: [[f64; 6]; 6],
    pub delta_c_anis: [[f64; 6]; 6],
    pub has_anisotropic_coupling: bool,
    pub eta_lab: [[f64; 6]; 6],
    pub delta_eta_anis: [[f64; 6]; 6],
    pub has_viscosity: bool,
    pub has_anisotropic_viscosity: bool,
    pub rayleigh_mass_damping: f64,
    pub crystal_rot: [[f64; 3]; 3],
    pub bond_m_sigma: [[f64; 6]; 6],
    pub theta_c_plan: f64,
    pub alpha_z: f64,
    pub alpha_kv_z: f64,
    pub v_max: f64,
    pub nu_max: f64,
    pub magnetostriction: Option<MagnetostrictionLawIR>,
    pub iso_b_pa: f64,
    pub include_lattice_rotation: bool,
    pub include_shape_rotation: bool,
    pub shape_normal: [f64; 3],
    pub include_barnett_gyromagnetic: bool,
    pub barnett_gamma0: f64,
    pub barnett_alpha: f64,
    pub mu_eff: f64,
    pub lambda_split: f64,
    pub c_red_lab: [[f64; 6]; 6],
    pub gamma_al: f64,
    pub c_al_lab: [[f64; 6]; 6],
    pub thermal_bath_enabled: bool,
    pub plane_stress: Option<PlaneStressCondensation>,
    pub piezoelectric: Option<PiezoMaterialData>,
}

impl ElasticMaterialData {
    fn thermal_mass_damping(&self) -> f64 {
        if self.thermal_bath_enabled { self.rayleigh_mass_damping } else { 0.0 }
    }

    pub fn from_plan(row: &ResolvedElasticMaterialPlanIR, is_plane_stress: bool) -> Result<Self, EngineError> {
        let c_lab = upper21_to_mat6(&row.stiffness_voigt_lab_upper_pa);
        let mut delta_c_anis = [[0.0_f64; 6]; 6];
        let mut max_anis = 0.0_f64;
        let c_scale = c_lab[0][0].abs().max(c_lab[1][1].abs()).max(c_lab[2][2].abs()).max(1.0);
        for i in 0..6 {
            for j in 0..6 {
                let is_ortho = (i < 3 && j < 3) || (i >= 3 && i == j);
                if !is_ortho {
                    delta_c_anis[i][j] = c_lab[i][j];
                    max_anis = max_anis.max(c_lab[i][j].abs());
                }
            }
        }
        let has_anisotropic_coupling = max_anis > 1.0e-12 * c_scale;

        let (rayleigh_mass_damping, eta_lab) = match &row.damping {
            MechanicalDampingIR::None => (0.0, [[0.0; 6]; 6]),
            MechanicalDampingIR::MassProportional { eta_m_per_s } => (*eta_m_per_s, [[0.0; 6]; 6]),
            MechanicalDampingIR::KelvinVoigt { viscosity_voigt_pa_s } => {
                (0.0, upper21_to_mat6(viscosity_voigt_pa_s))
            }
            MechanicalDampingIR::Rayleigh { alpha_r_per_s, beta_r_s } => {
                let mut eta = [[0.0; 6]; 6];
                for i in 0..6 {
                    for j in 0..6 {
                        eta[i][j] = beta_r_s * c_lab[i][j];
                    }
                }
                (*alpha_r_per_s, eta)
            }
            MechanicalDampingIR::Combined {
                eta_m_per_s,
                viscosity_voigt_pa_s,
            } => (*eta_m_per_s, upper21_to_mat6(viscosity_voigt_pa_s)),
        };

        let mut delta_eta_anis = [[0.0_f64; 6]; 6];
        let mut max_eta = 0.0_f64;
        let mut max_eta_anis = 0.0_f64;
        for i in 0..6 {
            for j in 0..6 {
                max_eta = max_eta.max(eta_lab[i][j].abs());
                let is_ortho = (i < 3 && j < 3) || (i >= 3 && i == j);
                if !is_ortho {
                    delta_eta_anis[i][j] = eta_lab[i][j];
                    max_eta_anis = max_eta_anis.max(eta_lab[i][j].abs());
                }
            }
        }
        let has_viscosity = max_eta > 0.0;
        let has_anisotropic_viscosity = max_eta > 0.0 && max_eta_anis > 1.0e-14 * max_eta;

        // Voigt average shear modulus for isotropic magnetostriction B_iso = -3 * lambda_s * mu
        let mu_voigt = (c_lab[0][0] + c_lab[1][1] + c_lab[2][2]
            - c_lab[0][1]
            - c_lab[0][2]
            - c_lab[1][2])
            / 15.0
            + (c_lab[3][3] + c_lab[4][4] + c_lab[5][5]) / 5.0;
        let iso_b_pa = match &row.magnetostriction_law {
            Some(MagnetostrictionLawIR::Isotropic { lambda_s, .. }) => -3.0 * lambda_s * mu_voigt,
            _ => 0.0,
        };

        let bond_m_sigma = bond_stress_matrix(&row.crystal_rotation_so3);
        let plane_stress = if is_plane_stress {
            Some(PlaneStressCondensation::from_stiffness_and_viscosity(
                &c_lab, &eta_lab,
            )?)
        } else {
            None
        };
        let (mu_eff, lambda_split, c_red_lab, gamma_al, c_al_lab) =
            compute_volumetric_deviatoric_split(&c_lab)?;
        let sn = row.shape_normal;
        let sn_norm = (sn[0] * sn[0] + sn[1] * sn[1] + sn[2] * sn[2]).sqrt();
        let shape_normal = if sn_norm.is_finite() && sn_norm > 1.0e-12 {
            [sn[0] / sn_norm, sn[1] / sn_norm, sn[2] / sn_norm]
        } else {
            [0.0, 0.0, 1.0]
        };

        let piezoelectric = match &row.piezoelectric {
            Some(pz) => Some(PiezoMaterialData::from_plan(pz)?),
            None => None,
        };

        Ok(Self {
            material_id: row.material_id,
            object_id: row.object_id.clone(),
            geometry_name: row.geometry_name.clone(),
            is_ferromagnet: row.is_ferromagnet,
            density: row.density_kg_m3,
            c_lab,
            delta_c_anis,
            has_anisotropic_coupling,
            eta_lab,
            delta_eta_anis,
            has_viscosity,
            has_anisotropic_viscosity,
            rayleigh_mass_damping,
            crystal_rot: row.crystal_rotation_so3,
            bond_m_sigma,
            theta_c_plan: row.theta_c,
            alpha_z: row.alpha_z.max(1.0),
            alpha_kv_z: row.alpha_kv_z.max(2.0),
            v_max: row.v_max_m_s,
            nu_max: row.nu_max_m2_s,
            magnetostriction: row.magnetostriction_law.clone(),
            iso_b_pa,
            include_lattice_rotation: row.include_lattice_rotation,
            include_shape_rotation: row.include_shape_rotation,
            shape_normal,
            include_barnett_gyromagnetic: row.include_barnett_gyromagnetic,
            barnett_gamma0: 2.2127615e5,
            barnett_alpha: 0.0,
            mu_eff,
            lambda_split,
            c_red_lab,
            gamma_al,
            c_al_lab,
            thermal_bath_enabled: row.thermal_bath_enabled,
            plane_stress,
            piezoelectric,
        })
    }

    #[inline]
    pub fn normal_stiffness_matrix(&self, mode: ElasticStiffnessMode) -> &[[f64; 6]; 6] {
        match mode {
            ElasticStiffnessMode::Full => &self.c_lab,
            ElasticStiffnessMode::Reduced => &self.c_red_lab,
            ElasticStiffnessMode::AugmentedLagrangian => &self.c_al_lab,
        }
    }

    /// Evaluate symmetric magnetoelastic coupling density `e_mel^sym` [J/m^3],
    /// symmetric magnetoelastic stress in lab Voigt `sigma_V^mel` [Pa],
    /// and partial derivative `de_mel^sym / dm` [J/m^3] in lab frame.
    /// Uses the canonical traceless v2 convention (`0700` §2.3).
    #[inline]
    pub fn eval_symmetric_mel(
        &self,
        m_lab: [f64; 3],
        e_voigt_lab: [f64; 6],
    ) -> (f64, [f64; 6], [f64; 3]) {
        let Some(law) = &self.magnetostriction else {
            return (0.0, [0.0; 6], [0.0; 3]);
        };
        // Transform m and engineering strain to crystal frame: m_c = R^T m, e_c = M_sigma^T e_lab
        let r = &self.crystal_rot;
        let m_c = [
            r[0][0] * m_lab[0] + r[1][0] * m_lab[1] + r[2][0] * m_lab[2],
            r[0][1] * m_lab[0] + r[1][1] * m_lab[1] + r[2][1] * m_lab[2],
            r[0][2] * m_lab[0] + r[1][2] * m_lab[1] + r[2][2] * m_lab[2],
        ];
        let ms = &self.bond_m_sigma;
        let mut e_c = [0.0_f64; 6];
        for j in 0..6 {
            let mut sum = 0.0;
            for i in 0..6 {
                sum += ms[i][j] * e_voigt_lab[i];
            }
            e_c[j] = sum;
        }
        // Tensor shears in crystal frame: eps_23 = 0.5*e_c[3], eps_13 = 0.5*e_c[4], eps_12 = 0.5*e_c[5]
        let e11 = e_c[0];
        let e22 = e_c[1];
        let e33 = e_c[2];
        let eps23 = 0.5 * e_c[3];
        let eps13 = 0.5 * e_c[4];
        let eps12 = 0.5 * e_c[5];
        let [m1, m2, m3] = m_c;
        const THIRD: f64 = 1.0 / 3.0;

        let (sig_c, de_dm_c) = match law {
            MagnetostrictionLawIR::Cubic { b1, b2, .. } => {
                let sig = [
                    b1 * (m1 * m1 - THIRD),
                    b1 * (m2 * m2 - THIRD),
                    b1 * (m3 * m3 - THIRD),
                    b2 * m2 * m3,
                    b2 * m1 * m3,
                    b2 * m1 * m2,
                ];
                let dm = [
                    2.0 * b1 * e11 * m1 + 2.0 * b2 * (eps12 * m2 + eps13 * m3),
                    2.0 * b1 * e22 * m2 + 2.0 * b2 * (eps12 * m1 + eps23 * m3),
                    2.0 * b1 * e33 * m3 + 2.0 * b2 * (eps13 * m1 + eps23 * m2),
                ];
                (sig, dm)
            }
            MagnetostrictionLawIR::Isotropic { .. } => {
                let b = self.iso_b_pa;
                let sig = [
                    b * (m1 * m1 - THIRD),
                    b * (m2 * m2 - THIRD),
                    b * (m3 * m3 - THIRD),
                    b * m2 * m3,
                    b * m1 * m3,
                    b * m1 * m2,
                ];
                let dm = [
                    2.0 * b * (e11 * m1 + eps12 * m2 + eps13 * m3),
                    2.0 * b * (e22 * m2 + eps12 * m1 + eps23 * m3),
                    2.0 * b * (e33 * m3 + eps13 * m1 + eps23 * m2),
                ];
                (sig, dm)
            }
            MagnetostrictionLawIR::Hexagonal {
                b1_pa,
                b2_pa,
                b3_pa,
                b4_pa,
                ..
            } => {
                let sig = [
                    b1_pa * (m1 * m1 - THIRD) + b2_pa * (m3 * m3 - THIRD),
                    b1_pa * (m2 * m2 - THIRD) + b2_pa * (m3 * m3 - THIRD),
                    b3_pa * (m3 * m3 - THIRD),
                    b4_pa * m2 * m3,
                    b4_pa * m1 * m3,
                    b1_pa * m1 * m2,
                ];
                let dm = [
                    2.0 * b1_pa * (e11 * m1 + eps12 * m2) + 2.0 * b4_pa * eps13 * m3,
                    2.0 * b1_pa * (e22 * m2 + eps12 * m1) + 2.0 * b4_pa * eps23 * m3,
                    2.0 * b2_pa * (e11 + e22) * m3
                        + 2.0 * b3_pa * e33 * m3
                        + 2.0 * b4_pa * (eps13 * m1 + eps23 * m2),
                ];
                (sig, dm)
            }
        };

        // Energy density is exact inner product sig_c . e_c (linear in strain!).
        let energy_density = sig_c[0] * e_c[0]
            + sig_c[1] * e_c[1]
            + sig_c[2] * e_c[2]
            + sig_c[3] * e_c[3]
            + sig_c[4] * e_c[4]
            + sig_c[5] * e_c[5];

        // Transform stress and de/dm back to lab frame.
        let mut sig_lab = [0.0_f64; 6];
        for i in 0..6 {
            let mut sum = 0.0;
            for j in 0..6 {
                sum += ms[i][j] * sig_c[j];
            }
            sig_lab[i] = sum;
        }
        let de_dm_lab = [
            r[0][0] * de_dm_c[0] + r[0][1] * de_dm_c[1] + r[0][2] * de_dm_c[2],
            r[1][0] * de_dm_c[0] + r[1][1] * de_dm_c[1] + r[1][2] * de_dm_c[2],
            r[2][0] * de_dm_c[0] + r[2][1] * de_dm_c[1] + r[2][2] * de_dm_c[2],
        ];
        (energy_density, sig_lab, de_dm_lab)
    }

    /// Evaluate symmetric magnetoelastic stress `sigma_V^mel(m)` in lab Voigt order
    /// without computing strain contractions.
    #[inline]
    pub fn symmetric_mel_stress_lab(&self, m_lab: [f64; 3]) -> [f64; 6] {
        self.eval_symmetric_mel(m_lab, [0.0; 6]).1
    }
}

/// Per-cell magnetic anisotropy parameters needed for Melcher O(omega^2) rotational coupling.
#[derive(Debug, Clone, Copy, Default)]
pub struct CellMagneticAnisotropy {
    pub ms: f64,
    pub ku1: f64,
    pub anis_u: [f64; 3],
    pub kc1: f64,
    /// Orthonormal crystal axes `[a1, a2, a3]` as columns of `R_cub` (`r[row][col]`).
    pub cubic_rot: [[f64; 3]; 3],
}

/// Sparse overlap entry linking a mechanical cell to one active magnetic layer native cell.
#[derive(Debug, Clone, Copy)]
pub struct MultilayerCellOverlap {
    pub layer: usize,
    pub native_idx: usize,
    pub overlap_vol: f64,
}

/// Exact volume-weighted overlap table for multilayer magnetic-to-mechanical coupling.
/// Preserves exact discrete adjointness on partial-fill (`0 < f_c <= 1`) and overlapping
/// multi-layer cells without unit renormalization or anisotropy overwriting.
#[derive(Debug, Clone, Default)]
pub struct MultilayerOverlapTable {
    /// For each mechanical cell `c`: active `(layer, native_idx, overlap_vol)` pairs.
    pub cell_overlaps: Vec<Vec<MultilayerCellOverlap>>,
    /// Per-layer per-native-cell anisotropy & Ms parameters.
    pub layer_anis: Vec<Vec<CellMagneticAnisotropy>>,
    /// Native cell volume `V_nat_l = dx_l * dy_l * dz_l` for each layer `l`.
    pub layer_native_volumes: Vec<f64>,
}

/// Unified variational magnetic source for both single-grid and multilayer FDM CPU engines.
#[derive(Clone, Copy)]
pub enum MechanicalMagneticSource<'a> {
    None,
    SingleGrid {
        m_mech: &'a [[f64; 3]],
        ani_mech: &'a [CellMagneticAnisotropy],
    },
    Multilayer {
        table: &'a MultilayerOverlapTable,
        layer_ms: &'a [&'a [[f64; 3]]],
    },
}

impl<'a> MechanicalMagneticSource<'a> {
    #[inline]
    pub fn from_option(
        m_mech: Option<&'a [[f64; 3]]>,
        ani_mech: Option<&'a [CellMagneticAnisotropy]>,
    ) -> Self {
        match (m_mech, ani_mech) {
            (Some(m), Some(a)) => Self::SingleGrid { m_mech: m, ani_mech: a },
            _ => Self::None,
        }
    }

    #[inline]
    pub fn is_some(&self) -> bool {
        !matches!(self, Self::None)
    }

    /// Volume-averaged symmetric magnetoelastic stress in mechanical cell `c` [Pa].
    #[inline]
    pub fn cell_symmetric_mel_stress(&self, grid: &StaggeredVirieuxGrid, c: usize) -> [f64; 6] {
        let Some(mat) = grid.cell_material(c) else {
            return [0.0; 6];
        };
        if !mat.is_ferromagnet {
            return [0.0; 6];
        }
        match *self {
            Self::None => [0.0; 6],
            Self::SingleGrid { m_mech, ani_mech } => {
                if ani_mech[c].ms <= 0.0 {
                    [0.0; 6]
                } else {
                    mat.symmetric_mel_stress_lab(m_mech[c])
                }
            }
            Self::Multilayer { table, layer_ms } => {
                let mut out = [0.0_f64; 6];
                let inv_vc = 1.0 / grid.vc;
                for ov in &table.cell_overlaps[c] {
                    let ani = &table.layer_anis[ov.layer][ov.native_idx];
                    if ani.ms <= 0.0 {
                        continue;
                    }
                    let sm = mat.symmetric_mel_stress_lab(layer_ms[ov.layer][ov.native_idx]);
                    let w = ov.overlap_vol * inv_vc;
                    for a in 0..6 {
                        out[a] += w * sm[a];
                    }
                }
                out
            }
        }
    }

    /// Volume-averaged Melcher `O(omega^2)` rotational `(e_rot_density, sigma_rot [yz, xz, xy])` in cell `c`.
    #[inline]
    pub fn cell_melcher_rotational(
        &self,
        grid: &StaggeredVirieuxGrid,
        c: usize,
        omega: [f64; 3],
    ) -> (f64, [f64; 3]) {
        let Some(mat) = grid.cell_material(c) else {
            return (0.0, [0.0; 3]);
        };
        if !mat.is_ferromagnet || !mat.include_lattice_rotation || !grid.include_lattice_rotation {
            return (0.0, [0.0; 3]);
        }
        match *self {
            Self::None => (0.0, [0.0; 3]),
            Self::SingleGrid { m_mech, ani_mech } => {
                if ani_mech[c].ms <= 0.0 {
                    (0.0, [0.0; 3])
                } else {
                    let (er, sr, _) = eval_melcher_rotational_o2(m_mech[c], omega, &ani_mech[c]);
                    (er, sr)
                }
            }
            Self::Multilayer { table, layer_ms } => {
                let mut e_sum = 0.0_f64;
                let mut s_sum = [0.0_f64; 3];
                let inv_vc = 1.0 / grid.vc;
                for ov in &table.cell_overlaps[c] {
                    let ani = &table.layer_anis[ov.layer][ov.native_idx];
                    if ani.ms <= 0.0 || (ani.ku1 == 0.0 && ani.kc1 == 0.0) {
                        continue;
                    }
                    let (er, sr, _) =
                        eval_melcher_rotational_o2(layer_ms[ov.layer][ov.native_idx], omega, ani);
                    let w = ov.overlap_vol * inv_vc;
                    e_sum += w * er;
                    for r in 0..3 {
                        s_sum[r] += w * sr[r];
                    }
                }
                (e_sum, s_sum)
            }
        }
    }

    /// Volume-averaged 3x3 Melcher rotational stiffness `d(sigma_rot)/d(omega)` in cell `c`.
    #[inline]
    pub fn cell_melcher_stiffness_3x3(
        &self,
        grid: &StaggeredVirieuxGrid,
        c: usize,
    ) -> [[f64; 3]; 3] {
        let Some(mat) = grid.cell_material(c) else {
            return [[0.0; 3]; 3];
        };
        if !mat.is_ferromagnet || !mat.include_lattice_rotation || !grid.include_lattice_rotation {
            return [[0.0; 3]; 3];
        }
        match *self {
            Self::None => [[0.0; 3]; 3],
            Self::SingleGrid { m_mech, ani_mech } => {
                if ani_mech[c].ms <= 0.0 || (ani_mech[c].ku1 == 0.0 && ani_mech[c].kc1 == 0.0) {
                    [[0.0; 3]; 3]
                } else {
                    melcher_rotational_stiffness_3x3(m_mech[c], &ani_mech[c])
                }
            }
            Self::Multilayer { table, layer_ms } => {
                let mut k_sum = [[0.0_f64; 3]; 3];
                let inv_vc = 1.0 / grid.vc;
                for ov in &table.cell_overlaps[c] {
                    let ani = &table.layer_anis[ov.layer][ov.native_idx];
                    if ani.ms <= 0.0 || (ani.ku1 == 0.0 && ani.kc1 == 0.0) {
                        continue;
                    }
                    let km = melcher_rotational_stiffness_3x3(layer_ms[ov.layer][ov.native_idx], ani);
                    let w = ov.overlap_vol * inv_vc;
                    for r in 0..3 {
                        for col in 0..3 {
                            k_sum[r][col] += w * km[r][col];
                        }
                    }
                }
                k_sum
            }
        }
    }

    /// Volume-averaged Nanson shape-rotation `(e_shape, sig_sym [6], sig_rot [3])` in cell `c`.
    #[inline]
    pub fn cell_shape_rotation(
        &self,
        grid: &StaggeredVirieuxGrid,
        c: usize,
        e_voigt: [f64; 6],
        omega: [f64; 3],
    ) -> (f64, [f64; 6], [f64; 3]) {
        let Some(mat) = grid.cell_material(c) else {
            return (0.0, [0.0; 6], [0.0; 3]);
        };
        if !mat.is_ferromagnet || !mat.include_shape_rotation {
            return (0.0, [0.0; 6], [0.0; 3]);
        }
        match *self {
            Self::None => (0.0, [0.0; 6], [0.0; 3]),
            Self::SingleGrid { m_mech, ani_mech } => {
                if ani_mech[c].ms <= 0.0 {
                    (0.0, [0.0; 6], [0.0; 3])
                } else {
                    let (es, ss, sr, _) = eval_shape_rotation_o2(
                        m_mech[c],
                        e_voigt,
                        omega,
                        mat.shape_normal,
                        ani_mech[c].ms,
                    );
                    (es, ss, sr)
                }
            }
            Self::Multilayer { table, layer_ms } => {
                let mut e_sum = 0.0_f64;
                let mut ss_sum = [0.0_f64; 6];
                let mut sr_sum = [0.0_f64; 3];
                let inv_vc = 1.0 / grid.vc;
                for ov in &table.cell_overlaps[c] {
                    let ani = &table.layer_anis[ov.layer][ov.native_idx];
                    if ani.ms <= 0.0 {
                        continue;
                    }
                    let (es, ss, sr, _) = eval_shape_rotation_o2(
                        layer_ms[ov.layer][ov.native_idx],
                        e_voigt,
                        omega,
                        mat.shape_normal,
                        ani.ms,
                    );
                    let w = ov.overlap_vol * inv_vc;
                    e_sum += w * es;
                    for j in 0..6 {
                        ss_sum[j] += w * ss[j];
                    }
                    for j in 0..3 {
                        sr_sum[j] += w * sr[j];
                    }
                }
                (e_sum, ss_sum, sr_sum)
            }
        }
    }

    /// Volume-averaged strictly linear-in-u Nanson shape-rotation stress `(sig_sym_lin, sig_rot_lin)`
    /// from `K_ss^shape(m) * s` in cell `c` (for homogeneous stiffness matvecs `K_stat * p` and `K_gg * gamma`).
    #[inline]
    pub fn cell_shape_rotation_linear(
        &self,
        grid: &StaggeredVirieuxGrid,
        c: usize,
        e_voigt: [f64; 6],
        omega: [f64; 3],
    ) -> ([f64; 6], [f64; 3]) {
        let Some(mat) = grid.cell_material(c) else {
            return ([0.0; 6], [0.0; 3]);
        };
        if !mat.is_ferromagnet || !mat.include_shape_rotation {
            return ([0.0; 6], [0.0; 3]);
        }
        match *self {
            Self::None => ([0.0; 6], [0.0; 3]),
            Self::SingleGrid { m_mech, ani_mech } => {
                if ani_mech[c].ms <= 0.0 {
                    ([0.0; 6], [0.0; 3])
                } else {
                    eval_shape_rotation_linear_stress(
                        m_mech[c],
                        e_voigt,
                        omega,
                        mat.shape_normal,
                        ani_mech[c].ms,
                    )
                }
            }
            Self::Multilayer { table, layer_ms } => {
                let mut ss_sum = [0.0_f64; 6];
                let mut sr_sum = [0.0_f64; 3];
                let inv_vc = 1.0 / grid.vc;
                for ov in &table.cell_overlaps[c] {
                    let ani = &table.layer_anis[ov.layer][ov.native_idx];
                    if ani.ms <= 0.0 {
                        continue;
                    }
                    let (ss, sr) = eval_shape_rotation_linear_stress(
                        layer_ms[ov.layer][ov.native_idx],
                        e_voigt,
                        omega,
                        mat.shape_normal,
                        ani.ms,
                    );
                    let w = ov.overlap_vol * inv_vc;
                    for j in 0..6 {
                        ss_sum[j] += w * ss[j];
                    }
                    for j in 0..3 {
                        sr_sum[j] += w * sr[j];
                    }
                }
                (ss_sum, sr_sum)
            }
        }
    }

    /// Volume-averaged reciprocal antisymmetric Einstein-de Haas stress `[sigma_[yz], sigma_[xz], sigma_[xy]]` [Pa]
    /// in cell `c`, given local lattice angular velocity `omega_lat = 0.5 * curl(v)` [rad/s] and optional `dm_dt_mech`.
    #[inline]
    pub fn cell_barnett_edh_stress(
        &self,
        grid: &StaggeredVirieuxGrid,
        c: usize,
        dm_dt_mech: Option<&[[f64; 3]]>,
        omega_lat: [f64; 3],
    ) -> [f64; 3] {
        let Some(mat) = grid.cell_material(c) else {
            return [0.0; 3];
        };
        if !mat.is_ferromagnet || !mat.include_barnett_gyromagnetic || mat.barnett_alpha == 0.0 {
            return [0.0; 3];
        }
        match *self {
            Self::None => [0.0; 3],
            Self::SingleGrid { m_mech, ani_mech } => {
                if ani_mech[c].ms <= 0.0 {
                    [0.0; 3]
                } else {
                    let dm_dt = dm_dt_mech
                        .and_then(|arr| arr.get(c).copied())
                        .unwrap_or([0.0; 3]);
                    eval_barnett_edh_stress(
                        m_mech[c],
                        dm_dt,
                        omega_lat,
                        ani_mech[c].ms,
                        mat.barnett_alpha,
                        mat.barnett_gamma0,
                    )
                }
            }
            Self::Multilayer { table, layer_ms } => {
                let mut s_sum = [0.0_f64; 3];
                let inv_vc = 1.0 / grid.vc;
                let dm_dt = dm_dt_mech
                    .and_then(|arr| arr.get(c).copied())
                    .unwrap_or([0.0; 3]);
                for ov in &table.cell_overlaps[c] {
                    let ani = &table.layer_anis[ov.layer][ov.native_idx];
                    if ani.ms <= 0.0 {
                        continue;
                    }
                    let se = eval_barnett_edh_stress(
                        layer_ms[ov.layer][ov.native_idx],
                        dm_dt,
                        omega_lat,
                        ani.ms,
                        mat.barnett_alpha,
                        mat.barnett_gamma0,
                    );
                    let w = ov.overlap_vol * inv_vc;
                    for j in 0..3 {
                        s_sum[j] += w * se[j];
                    }
                }
                s_sum
            }
        }
    }

    /// Pure linear velocity-drag part `sigma^{EdH,drag}(m, omega_lat)` (`dm_dt = 0`) for implicit HHT damping operator.
    #[inline]
    pub fn cell_barnett_drag_stress(
        &self,
        grid: &StaggeredVirieuxGrid,
        c: usize,
        omega_lat: [f64; 3],
    ) -> [f64; 3] {
        self.cell_barnett_edh_stress(grid, c, None, omega_lat)
    }
}

impl CellMagneticAnisotropy {
    pub fn identity_axes() -> [[f64; 3]; 3] {
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
    }

    /// Build orthonormal rotation matrix from two cubic axes `(a1, a2)`.
    pub fn rotation_from_two_axes(a1: [f64; 3], a2: [f64; 3]) -> [[f64; 3]; 3] {
        let n1 = (a1[0] * a1[0] + a1[1] * a1[1] + a1[2] * a1[2]).sqrt();
        if n1 <= 1.0e-30 {
            return Self::identity_axes();
        }
        let u1 = [a1[0] / n1, a1[1] / n1, a1[2] / n1];
        let dot12 = u1[0] * a2[0] + u1[1] * a2[1] + u1[2] * a2[2];
        let v2 = [a2[0] - dot12 * u1[0], a2[1] - dot12 * u1[1], a2[2] - dot12 * u1[2]];
        let n2 = (v2[0] * v2[0] + v2[1] * v2[1] + v2[2] * v2[2]).sqrt();
        if n2 <= 1.0e-30 {
            return Self::identity_axes();
        }
        let u2 = [v2[0] / n2, v2[1] / n2, v2[2] / n2];
        let u3 = [
            u1[1] * u2[2] - u1[2] * u2[1],
            u1[2] * u2[0] - u1[0] * u2[2],
            u1[0] * u2[1] - u1[1] * u2[0],
        ];
        [
            [u1[0], u2[0], u3[0]],
            [u1[1], u2[1], u3[1]],
            [u1[2], u2[2], u3[2]],
        ]
    }
}

/// Evaluate exact Melcher-Bonsall O(omega^2) rotational coupling for a single FM cell:
/// returns `(e_rot, sigma_rot_vec [yz, xz, xy], de_rot_dm)`.
/// Here `omega_vec = [omega_yz, omega_xz, omega_xy]` with antisymmetric matrix
/// `W = [[0, w_xy, w_xz], [-w_xy, 0, w_yz], [-w_xz, -w_yz, 0]]`,
/// and `sigma_rot_vec = [sigma_[yz], sigma_[xz], sigma_[xy]]` with
/// `sigma_[ab] = 0.5 * d e_rot / d omega_ab` (`a < b`).
#[inline]
pub fn eval_melcher_rotational_o2(
    m: [f64; 3],
    omega_vec: [f64; 3],
    ani: &CellMagneticAnisotropy,
) -> (f64, [f64; 3], [f64; 3]) {
    let mut e_rot = 0.0_f64;
    let mut sig_rot = [0.0_f64; 3]; // [yz (1,2), xz (0,2), xy (0,1)]
    let mut de_dm = [0.0_f64; 3];

    let [wyz, wxz, wxy] = omega_vec;
    // W * v for any 3-vector v
    let mul_w = |v: [f64; 3]| -> [f64; 3] {
        [
            wxy * v[1] + wxz * v[2],
            -wxy * v[0] + wyz * v[2],
            -wxz * v[0] - wyz * v[1],
        ]
    };

    // 1. Uniaxial K_u1 O(omega^2) exact expansion (03:257, 276, 289-290; audit 06 §1.3)
    if ani.ku1 != 0.0 {
        let ku = ani.ku1;
        let nu = ani.anis_u;
        let d0 = m[0] * nu[0] + m[1] * nu[1] + m[2] * nu[2];
        let v1 = mul_w(nu);
        let v2 = mul_w(v1);
        let wm = mul_w(m);
        let s1 = m[0] * v1[0] + m[1] * v1[1] + m[2] * v1[2];
        let s2 = m[0] * v2[0] + m[1] * v2[1] + m[2] * v2[2];

        e_rot += -2.0 * ku * d0 * s1 - ku * (s1 * s1 + d0 * s2);

        for a in 0..3 {
            de_dm[a] += -2.0 * ku * (nu[a] * s1 + d0 * v1[a])
                - ku * (2.0 * s1 * v1[a] + nu[a] * s2 + d0 * v2[a]);
        }

        // Pairs (a, b) for [yz=(1,2), xz=(0,2), xy=(0,1)]
        const PAIRS: [(usize, usize); 3] = [(1, 2), (0, 2), (0, 1)];
        for (idx, &(a, b)) in PAIRS.iter().enumerate() {
            sig_rot[idx] += -ku * (d0 + s1) * (m[a] * nu[b] - m[b] * nu[a])
                - 0.5
                    * ku
                    * d0
                    * (m[a] * v1[b] - m[b] * v1[a] - wm[a] * nu[b] + wm[b] * nu[a]);
        }
    }

    // 2. Cubic K_c1 O(omega^2) exact expansion (0700:171-174, 187-188)
    if ani.kc1 != 0.0 {
        let kc = ani.kc1;
        let r = &ani.cubic_rot;
        // Transform m and W to cubic crystal frame: mc = R^T m, Wc = R^T W R
        let mc = [
            r[0][0] * m[0] + r[1][0] * m[1] + r[2][0] * m[2],
            r[0][1] * m[0] + r[1][1] * m[1] + r[2][1] * m[2],
            r[0][2] * m[0] + r[1][2] * m[1] + r[2][2] * m[2],
        ];
        let w_mat = [[0.0, wxy, wxz], [-wxy, 0.0, wyz], [-wxz, -wyz, 0.0]];
        let mut wr = [[0.0_f64; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                wr[i][j] = w_mat[i][0] * r[0][j] + w_mat[i][1] * r[1][j] + w_mat[i][2] * r[2][j];
            }
        }
        let mut wc = [[0.0_f64; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                wc[i][j] = r[0][i] * wr[0][j] + r[1][i] * wr[1][j] + r[2][i] * wr[2][j];
            }
        }
        // Antisymmetrize wc to remove tiny roundoff
        let wc_yz = 0.5 * (wc[1][2] - wc[2][1]);
        let wc_xz = 0.5 * (wc[0][2] - wc[2][0]);
        let wc_xy = 0.5 * (wc[0][1] - wc[1][0]);
        let mul_wc = |v: [f64; 3]| -> [f64; 3] {
            [
                wc_xy * v[1] + wc_xz * v[2],
                -wc_xy * v[0] + wc_yz * v[2],
                -wc_xz * v[0] - wc_yz * v[1],
            ]
        };

        let [m1, m2, m3] = mc;
        let g = [
            2.0 * kc * m1 * (m2 * m2 + m3 * m3),
            2.0 * kc * m2 * (m1 * m1 + m3 * m3),
            2.0 * kc * m3 * (m1 * m1 + m2 * m2),
        ];
        let h = [
            [2.0 * kc * (m2 * m2 + m3 * m3), 4.0 * kc * m1 * m2, 4.0 * kc * m1 * m3],
            [4.0 * kc * m1 * m2, 2.0 * kc * (m1 * m1 + m3 * m3), 4.0 * kc * m2 * m3],
            [4.0 * kc * m1 * m3, 4.0 * kc * m2 * m3, 2.0 * kc * (m1 * m1 + m2 * m2)],
        ];
        let a_vec = mul_wc(mc);
        let b_vec = mul_wc(a_vec);
        let ha = [
            h[0][0] * a_vec[0] + h[0][1] * a_vec[1] + h[0][2] * a_vec[2],
            h[1][0] * a_vec[0] + h[1][1] * a_vec[1] + h[1][2] * a_vec[2],
            h[2][0] * a_vec[0] + h[2][1] * a_vec[1] + h[2][2] * a_vec[2],
        ];
        let hb = [
            h[0][0] * b_vec[0] + h[0][1] * b_vec[1] + h[0][2] * b_vec[2],
            h[1][0] * b_vec[0] + h[1][1] * b_vec[1] + h[1][2] * b_vec[2],
            h[2][0] * b_vec[0] + h[2][1] * b_vec[1] + h[2][2] * b_vec[2],
        ];
        let wg = mul_wc(g);
        let w2g = mul_wc(wg);
        let wha = mul_wc(ha);

        e_rot += -(g[0] * a_vec[0] + g[1] * a_vec[1] + g[2] * a_vec[2])
            + 0.5 * (g[0] * b_vec[0] + g[1] * b_vec[1] + g[2] * b_vec[2])
            + 0.5 * (a_vec[0] * ha[0] + a_vec[1] * ha[1] + a_vec[2] * ha[2]);

        let mut de_dmc = [0.0_f64; 3];
        for k in 0..3 {
            let mut sum_a2_other = 0.0;
            let mut sum_ma_other = 0.0;
            for i in 0..3 {
                if i != k {
                    sum_a2_other += a_vec[i] * a_vec[i];
                    sum_ma_other += mc[i] * a_vec[i];
                }
            }
            let d_quad_h = 2.0 * kc * (mc[k] * sum_a2_other + 2.0 * a_vec[k] * sum_ma_other);
            de_dmc[k] = -ha[k] + wg[k] + 0.5 * hb[k] + 0.5 * w2g[k] - wha[k] + d_quad_h;
        }
        for i in 0..3 {
            de_dm[i] += r[i][0] * de_dmc[0] + r[i][1] * de_dmc[1] + r[i][2] * de_dmc[2];
        }

        // Crystal-frame antisymmetric stress sigma_c[ab] = 0.5 * de / dwc_ab
        let p = [
            -g[0] + ha[0] - 0.5 * wg[0],
            -g[1] + ha[1] - 0.5 * wg[1],
            -g[2] + ha[2] - 0.5 * wg[2],
        ];
        let mut sc_mat = [[0.0_f64; 3]; 3];
        for &(a, b) in &[(1usize, 2usize), (0, 2), (0, 1)] {
            let val = 0.5 * (p[a] * mc[b] - p[b] * mc[a] + 0.5 * (g[a] * a_vec[b] - g[b] * a_vec[a]));
            sc_mat[a][b] = val;
            sc_mat[b][a] = -val;
        }
        // Transform antisymmetric stress back to lab: S_lab = R S_c R^T
        let mut sr = [[0.0_f64; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                sr[i][j] = sc_mat[i][0] * r[j][0] + sc_mat[i][1] * r[j][1] + sc_mat[i][2] * r[j][2];
            }
        }
        let mut s_lab = [[0.0_f64; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                s_lab[i][j] = r[i][0] * sr[0][j] + r[i][1] * sr[1][j] + r[i][2] * sr[2][j];
            }
        }
        sig_rot[0] += 0.5 * (s_lab[1][2] - s_lab[2][1]);
        sig_rot[1] += 0.5 * (s_lab[0][2] - s_lab[2][0]);
        sig_rot[2] += 0.5 * (s_lab[0][1] - s_lab[1][0]);
    }

    (e_rot, sig_rot, de_dm)
}

/// Linearized 3x3 rotational stiffness matrix `d(sigma_[ab]) / d(omega_[de])` in `[yz, xz, xy]` order.
#[inline]
pub fn melcher_rotational_stiffness_3x3(m: [f64; 3], ani: &CellMagneticAnisotropy) -> [[f64; 3]; 3] {
    if ani.ku1 == 0.0 && ani.kc1 == 0.0 {
        return [[0.0; 3]; 3];
    }
    let (_, s0, _) = eval_melcher_rotational_o2(m, [0.0; 3], ani);
    let mut k = [[0.0_f64; 3]; 3];
    for col in 0..3 {
        let mut w = [0.0; 3];
        w[col] = 1.0;
        let (_, s1, _) = eval_melcher_rotational_o2(m, w, ani);
        for row in 0..3 {
            k[row][col] = s1[row] - s0[row];
        }
    }
    k
}

/// First-order Nanson surface-tilt vector `s = -P_perp(G^T n0)` (`s . n0 == 0`) from cell
/// engineering strain `e_voigt = [exx, eyy, ezz, 2*eyz, 2*exz, 2*exy]` and cell antisymmetric
/// rotation `omega = [omega_yz, omega_xz, omega_xy]`.
/// For `n0 = z_hat`: `s = [omega_xz - eps_xz, omega_yz - eps_yz, 0] = [-d_x u_z, -d_y u_z, 0]`,
/// vanishing identically for HBAR thickness-shear modes (`u = u_x(z) x_hat`).
#[inline]
pub fn eval_nanson_tilt(e_voigt: [f64; 6], omega: [f64; 3], n0: [f64; 3]) -> [f64; 3] {
    let [exx, eyy, ezz, gyz, gxz, gxy] = e_voigt;
    let [wyz, wxz, wxy] = omega;
    let eyz = 0.5 * gyz;
    let exz = 0.5 * gxz;
    let exy = 0.5 * gxy;
    let g00 = exx;
    let g01 = exy + wxy;
    let g02 = exz + wxz;
    let g10 = exy - wxy;
    let g11 = eyy;
    let g12 = eyz + wyz;
    let g20 = exz - wxz;
    let g21 = eyz - wyz;
    let g22 = ezz;
    let gtn = [
        g00 * n0[0] + g10 * n0[1] + g20 * n0[2],
        g01 * n0[0] + g11 * n0[1] + g21 * n0[2],
        g02 * n0[0] + g12 * n0[1] + g22 * n0[2],
    ];
    let proj = gtn[0] * n0[0] + gtn[1] * n0[1] + gtn[2] * n0[2];
    [
        -(gtn[0] - proj * n0[0]),
        -(gtn[1] - proj * n0[1]),
        -(gtn[2] - proj * n0[2]),
    ]
}

/// Exact symmetric + antisymmetric decomposition of asymmetric Nanson shape stress `sigma_{ij} = -n0_i p_j`:
/// returns `(sig_sym_voigt [xx,yy,zz,yz,xz,xy], sig_rot [sigma_[yz], sigma_[xz], sigma_[xy]])`.
#[inline]
pub fn decompose_shape_stress(n0: [f64; 3], p: [f64; 3]) -> ([f64; 6], [f64; 3]) {
    let sig_sym = [
        -n0[0] * p[0],
        -n0[1] * p[1],
        -n0[2] * p[2],
        -0.5 * (n0[1] * p[2] + n0[2] * p[1]),
        -0.5 * (n0[0] * p[2] + n0[2] * p[0]),
        -0.5 * (n0[0] * p[1] + n0[1] * p[0]),
    ];
    let sig_rot = [
        -0.5 * (n0[1] * p[2] - n0[2] * p[1]),
        -0.5 * (n0[0] * p[2] - n0[2] * p[0]),
        -0.5 * (n0[0] * p[1] - n0[1] * p[0]),
    ];
    (sig_sym, sig_rot)
}

/// Consistent O(||s||^2) Nanson shape-anisotropy perturbation energy, stress, and field derivative:
///   `e_shape = mu0 * Ms^2 * [ m_n (m.s) + 0.5 * ((m.s)^2 - m_n^2 ||s||^2) ]`
/// Returns `(e_shape [J/m^3], sig_sym_voigt [Pa], sig_rot [Pa], de_shape_dm [J/m^3])`.
#[inline]
pub fn eval_shape_rotation_o2(
    m: [f64; 3],
    e_voigt: [f64; 6],
    omega: [f64; 3],
    n0: [f64; 3],
    ms: f64,
) -> (f64, [f64; 6], [f64; 3], [f64; 3]) {
    if ms <= 0.0 {
        return (0.0, [0.0; 6], [0.0; 3], [0.0; 3]);
    }
    let s = eval_nanson_tilt(e_voigt, omega, n0);
    let c_shape = MU0 * ms * ms;
    let mn = m[0] * n0[0] + m[1] * n0[1] + m[2] * n0[2];
    let ms_dot = m[0] * s[0] + m[1] * s[1] + m[2] * s[2];
    let s2 = s[0] * s[0] + s[1] * s[1] + s[2] * s[2];
    let e_shape = c_shape * (mn * ms_dot + 0.5 * (ms_dot * ms_dot - mn * mn * s2));
    let fac_n = ms_dot - mn * s2;
    let fac_s = mn + ms_dot;
    let de_dm = [
        c_shape * (fac_n * n0[0] + fac_s * s[0]),
        c_shape * (fac_n * n0[1] + fac_s * s[1]),
        c_shape * (fac_n * n0[2] + fac_s * s[2]),
    ];
    let m_perp = [m[0] - mn * n0[0], m[1] - mn * n0[1], m[2] - mn * n0[2]];
    let p = [
        c_shape * (fac_s * m_perp[0] - mn * mn * s[0]),
        c_shape * (fac_s * m_perp[1] - mn * mn * s[1]),
        c_shape * (fac_s * m_perp[2] - mn * mn * s[2]),
    ];
    let (sig_sym, sig_rot) = decompose_shape_stress(n0, p);
    (e_shape, sig_sym, sig_rot, de_dm)
}

/// Strictly linear-in-u shape-rotation stress `(sig_sym_lin, sig_rot_lin)` from `K_ss^shape(m) * s`
/// (drops the constant eigenstress `m_n P_perp(m)`).
#[inline]
pub fn eval_shape_rotation_linear_stress(
    m: [f64; 3],
    e_voigt: [f64; 6],
    omega: [f64; 3],
    n0: [f64; 3],
    ms: f64,
) -> ([f64; 6], [f64; 3]) {
    if ms <= 0.0 {
        return ([0.0; 6], [0.0; 3]);
    }
    let s = eval_nanson_tilt(e_voigt, omega, n0);
    let c_shape = MU0 * ms * ms;
    let mn = m[0] * n0[0] + m[1] * n0[1] + m[2] * n0[2];
    let ms_dot = m[0] * s[0] + m[1] * s[1] + m[2] * s[2];
    let m_perp = [m[0] - mn * n0[0], m[1] - mn * n0[1], m[2] - mn * n0[2]];
    let p_lin = [
        c_shape * (ms_dot * m_perp[0] - mn * mn * s[0]),
        c_shape * (ms_dot * m_perp[1] - mn * mn * s[1]),
        c_shape * (ms_dot * m_perp[2] - mn * mn * s[2]),
    ];
    decompose_shape_stress(n0, p_lin)
}

/// Explicit LL-form inertial lab-frame direct Barnett torque [s^-1]:
///   `tau_Barnett(m, Omega) = (alpha * m x (m x Omega) - alpha^2 * (m x Omega)) / (1 + alpha^2)`.
#[inline]
pub fn eval_barnett_torque(m: [f64; 3], omega_lat: [f64; 3], alpha: f64) -> [f64; 3] {
    if alpha == 0.0 {
        return [0.0; 3];
    }
    let mxo = [
        m[1] * omega_lat[2] - m[2] * omega_lat[1],
        m[2] * omega_lat[0] - m[0] * omega_lat[2],
        m[0] * omega_lat[1] - m[1] * omega_lat[0],
    ];
    let mxmxo = [
        m[1] * mxo[2] - m[2] * mxo[1],
        m[2] * mxo[0] - m[0] * mxo[2],
        m[0] * mxo[1] - m[1] * mxo[0],
    ];
    let inv = 1.0 / (1.0 + alpha * alpha);
    let a2 = alpha * alpha;
    [
        inv * (alpha * mxmxo[0] - a2 * mxo[0]),
        inv * (alpha * mxmxo[1] - a2 * mxo[1]),
        inv * (alpha * mxmxo[2] - a2 * mxo[2]),
    ]
}

/// Reciprocal antisymmetric Einstein-de Haas dissipative stress `[sigma_[yz], sigma_[xz], sigma_[xy]]` [Pa]:
///   `q = (alpha * mu0 * Ms / (2 * gamma0)) * [ m x (dm_dt - Omega x m) ]`,
///   `sigma_EdH = [+q_x, -q_y, +q_z]`.
#[inline]
pub fn eval_barnett_edh_stress(
    m: [f64; 3],
    dm_dt: [f64; 3],
    omega_lat: [f64; 3],
    ms: f64,
    alpha: f64,
    gamma0: f64,
) -> [f64; 3] {
    if alpha == 0.0 || ms <= 0.0 || gamma0 <= 0.0 {
        return [0.0; 3];
    }
    let oxm = [
        omega_lat[1] * m[2] - omega_lat[2] * m[1],
        omega_lat[2] * m[0] - omega_lat[0] * m[2],
        omega_lat[0] * m[1] - omega_lat[1] * m[0],
    ];
    let w = [dm_dt[0] - oxm[0], dm_dt[1] - oxm[1], dm_dt[2] - oxm[2]];
    let mxw = [
        m[1] * w[2] - m[2] * w[1],
        m[2] * w[0] - m[0] * w[2],
        m[0] * w[1] - m[1] * w[0],
    ];
    let pre = 0.5 * alpha * MU0 * ms / gamma0;
    [pre * mxw[0], -pre * mxw[1], pre * mxw[2]]
}

/// Boundary condition kind on an outer face (or material-to-air face).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FaceBcKind {
    Interior,
    TractionFree,
    Clamped,
    PrescribedDisplacement([f64; 3]),
    PrescribedTraction([f64; 3]),
    RollerSymmetry,
    LysmerKuhlemeyer,
    Air,
}

/// Classification of each face DOF `u_alpha`.
#[derive(Debug, Clone, Copy)]
pub struct FaceDofInfo {
    pub active: bool,
    pub is_dirichlet: bool,
    pub dirichlet_value: f64,
    pub mass: f64,
    pub control_volume: f64,
    pub rayleigh_damping: f64,
    /// Bath-enabled share of the face's mass-proportional damping [1/s].
    pub thermal_mass_damping: f64,
    pub bc: FaceBcKind,
    /// Outward normal sign (`+1` if active cell is on `-` side, `-1` if on `+` side, `0` if interior).
    pub outward_sign: i8,
    /// Static normal traction `t_alpha^ext` [Pa] on boundary face (0 for interior/free).
    pub static_normal_traction: f64,
    /// Adjacent cells `(c_minus, c_plus)` (`usize::MAX` if air/out-of-bounds).
    pub c_minus: usize,
    pub c_plus: usize,
    /// Impedance coefficient `rho * v_L * A_f` [N s / m] if `LysmerKuhlemeyer`.
    pub impedance_normal: f64,
    /// Cell-based body force contribution `V_f * f_body_alpha` [N].
    pub static_body_force: f64,
}

/// Edge family `(p, q)` with `p < q`.
/// - `Yz` (Voigt 3 = C44): `p = 1 (y), q = 2 (z)`
/// - `Xz` (Voigt 4 = C55): `p = 0 (x), q = 2 (z)`
/// - `Xy` (Voigt 5 = C66): `p = 0 (x), q = 1 (y)`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeFamily {
    Yz = 0,
    Xz = 1,
    Xy = 2,
}

impl EdgeFamily {
    #[inline]
    pub const fn voigt_idx(self) -> usize {
        match self {
            Self::Yz => 3,
            Self::Xz => 4,
            Self::Xy => 5,
        }
    }

    #[inline]
    pub const fn axes(self) -> (usize, usize) {
        match self {
            Self::Yz => (1, 2),
            Self::Xz => (0, 2),
            Self::Xy => (0, 1),
        }
    }
}

/// Topological closure class for an active edge `e` of family `(p, q)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeClosureKind {
    Air,
    /// Both `gamma_1 = d_q u_p` and `gamma_2 = d_p u_q` come from active faces.
    Interior,
    /// `gamma_2` known from active `u_q`; `gamma_1` is Dirichlet-reflected from `u_{p,in}`.
    DirichletQ,
    /// `gamma_1` known from active `u_p`; `gamma_2` is Dirichlet-reflected from `u_{q,in}`.
    DirichletP,
    /// Both `gamma_1` and `gamma_2` Dirichlet-reflected (clamped corner).
    CornerBothDirichlet,
    /// `gamma_2` known; `gamma_1` is a 1-DOF Schur ghost variable (flat free/traction/roller face along `q`).
    GhostQ,
    /// `gamma_1` known; `gamma_2` is a 1-DOF Schur ghost variable (flat free/traction/roller face along `p`).
    GhostP,
    /// Corner edge (`N_mech == 1`, both faces free/traction): `eps_pq` is a ghost variable,
    /// `omega_pq` copies opposite edge `opp_edge_idx`!
    CornerBothFree,
}

/// Precomputed topological & material metadata for a single staggered edge.
#[derive(Debug, Clone, Copy)]
pub struct EdgeInfo {
    pub family: EdgeFamily,
    pub kind: EdgeClosureKind,
    pub n_mech: u8,
    /// Active incident cells (first `n_mech` entries valid).
    pub cells: [usize; 4],
    pub volume: f64,
    pub c_eff: f64,
    pub eta_eff: f64,
    /// Face indices for `gamma_1 = (u_p_plus - u_p_minus) / dx_q` (`usize::MAX` if air).
    pub fp_minus: usize,
    pub fp_plus: usize,
    /// Face indices for `gamma_2 = (u_q_plus - u_q_minus) / dx_p` (`usize::MAX` if air).
    pub fq_minus: usize,
    pub fq_plus: usize,
    /// Outward normal sign along `q` (+1 on `q+`, -1 on `q-`, 0 otherwise).
    pub sign_q: i8,
    /// Outward normal sign along `p` (+1 on `p+`, -1 on `p-`, 0 otherwise).
    pub sign_p: i8,
    /// Prescribed Dirichlet tangential displacement `(u_{D,p}, u_{D,q})` when Dirichlet applies.
    pub u_dirichlet_p: f64,
    pub u_dirichlet_q: f64,
    /// Static external tangential tractions `[t_p^{(q)}, t_q^{(p)}]` [Pa].
    pub static_t_p_on_q: f64,
    pub static_t_q_on_p: f64,
    /// Impedance damping on free tangential boundary (`rho * v_T * A_e`).
    pub impedance_p: f64,
    pub impedance_q: f64,
    /// Index into dense ghost-DOF list (`usize::MAX` if not a ghost edge).
    pub ghost_idx: usize,
    /// For `CornerBothFree`: index of opposite edge in the same family whose `omega_pq` is copied.
    pub opp_edge_idx: usize,
    /// Number of corner cells whose `opp_edge_idx` points to THIS edge (adjoint weight `1 + delta_opp`!).
    pub opp_corner_cells: [usize; 4],
    pub opp_corner_count: u8,
}

/// Staggered Virieux (and optional `PlaneStress2D` / `Lebedev4Grid`) spatial grid and operators.
#[derive(Debug, Clone)]
pub struct StaggeredVirieuxGrid {
    pub layout: FdmMechanicalLayoutIR,
    pub nx: usize,
    pub ny: usize,
    pub nz: usize,
    pub periodic: [bool; 3],
    pub origin: [f64; 3],
    pub cell_m: [f64; 3],
    pub vc: f64,
    pub fx_nx: usize,
    pub fy_ny: usize,
    pub fz_nz: usize,
    pub material_id_mask: Vec<u16>,
    pub materials: Vec<ElasticMaterialData>,
    /// Per-cell localized anisotropic stabilizer `theta_c in (0, 1]` (exact `1.0` in homogeneous interiors!).
    pub theta_cell: Vec<f64>,
    pub has_any_anisotropy: bool,
    pub has_any_viscosity: bool,
    pub has_any_shear_impedance: bool,
    pub include_lattice_rotation: bool,
    pub has_any_shape_rotation: bool,
    pub has_any_barnett: bool,
    pub use_mixed_up_incompressible: bool,
    pub mu_ref: f64,
    pub h_ref: f64,
    pub faces_x: Vec<FaceDofInfo>,
    pub faces_y: Vec<FaceDofInfo>,
    pub faces_z: Vec<FaceDofInfo>,
    /// Edges for `[Yz, Xz, Xy]`.
    pub edges: [Vec<EdgeInfo>; 3],
    /// List of `(family_idx, edge_idx)` for all ghost edges (`GhostQ`, `GhostP`, `CornerBothFree`).
    pub ghost_edges: Vec<(usize, usize)>,
    /// Compact mapping from global face DOF index `0..total_face_dofs` (x, then y, then z).
    pub n_fx: usize,
    pub n_fy: usize,
    pub n_fz: usize,
    /// Connected components of active cells (`0..n_components`, `usize::MAX` for air).
    pub cell_component: Vec<usize>,
    pub n_components: usize,
    /// Global uniform prescribed strain/stress loads (if any).
    pub prescribed_stress_load: [f64; 6],
    pub has_static_load_potential: bool,
    pub has_static_cell_stress: bool,
    pub has_static_face_loads: bool,
    pub has_static_tangential_loads: bool,
    /// Track B2 (v2.2) Schoenberg linear-slip interface & Green-Lagrange kinematics metadata.
    pub v22: super::v22_mechanics::V22GridExtension,
    /// Optional coupled quasi-electrostatic piezoelectric system (Track B1 / Gate G12).
    pub piezo: Option<PiezoSystem>,
}

impl StaggeredVirieuxGrid {
    pub fn build(plan: &FdmElastodynamicsPlanIR, periodic_axes: [bool; 3]) -> Result<Self, EngineError> {
        let nx = plan.mech_grid.cells[0] as usize;
        let ny = plan.mech_grid.cells[1] as usize;
        let nz = plan.mech_grid.cells[2] as usize;
        if nx == 0 || ny == 0 || nz == 0 {
            return Err(EngineError::new("mechanical grid dimensions must be positive"));
        }
        let n_cells = nx * ny * nz;
        if plan.material_id_mask.len() != n_cells {
            return Err(EngineError::new(format!(
                "material_id_mask length {} != mech_grid cell count {}",
                plan.material_id_mask.len(),
                n_cells
            )));
        }

        let mut periodic = periodic_axes;
        for bc in &plan.boundary_conditions {
            if let MechanicalBoundaryConditionIR::Periodic { pair_id } = &bc.bc {
                let axis = fullmag_ir::parse_canonical_fdm_periodic_axis(pair_id)
                    .map_err(EngineError::new)?;
                periodic[axis] = true;
            }
        }

        plan.validate_plane_stress_viscosity().map_err(EngineError::new)?;
        let is_plane_stress = plan.layout == FdmMechanicalLayoutIR::PlaneStress2D;
        let mut materials = Vec::with_capacity(plan.materials_voigt_lab.len());
        for row in &plan.materials_voigt_lab {
            materials.push(ElasticMaterialData::from_plan(row, is_plane_stress)?);
        }

        // Localized per-cell theta_c: exact 1.0 everywhere EXCEPT sparse interface cells!
        let mut theta_cell = vec![1.0_f64; n_cells];
        if plan.layout != FdmMechanicalLayoutIR::Lebedev4Grid {
            for entry in &plan.interface_cell_thetas {
                let idx = entry.cell_index as usize;
                if idx < n_cells {
                    theta_cell[idx] = entry.theta.clamp(1.0e-6, 1.0);
                }
            }
        }

        let has_any_anisotropy = materials
            .iter()
            .any(|m| m.has_anisotropic_coupling || m.has_anisotropic_viscosity);
        let has_any_viscosity = materials.iter().any(|m| m.has_viscosity);
        let has_any_shape_rotation = materials
            .iter()
            .any(|m| m.is_ferromagnet && m.include_shape_rotation);
        let has_any_barnett = materials
            .iter()
            .any(|m| m.is_ferromagnet && m.include_barnett_gyromagnetic);
        let use_mixed_up_incompressible = plan.use_mixed_up_incompressible && !is_plane_stress;
        let cell_m = plan.mech_cell_m;
        let vc = cell_m[0] * cell_m[1] * cell_m[2];
        let h_ref = vc.cbrt().max(1.0e-30);
        let mut mu_sum = 0.0_f64;
        let mut active_cells = 0usize;
        for &mid in &plan.material_id_mask {
            if mid > 0 {
                let idx = (mid - 1) as usize;
                if idx < materials.len() {
                    mu_sum += materials[idx].mu_eff;
                    active_cells += 1;
                }
            }
        }
        let mu_ref = if active_cells > 0 {
            (mu_sum / active_cells as f64).max(1.0)
        } else {
            1.0
        };

        // Parse global mechanical loads (BodyForce & PrescribedStress).
        let mut body_force = [0.0_f64; 3];
        let mut prescribed_stress_load = [0.0_f64; 6];
        for load in &plan.loads {
            match load {
                MechanicalLoadIR::BodyForce { f } => {
                    for a in 0..3 {
                        body_force[a] += f[a];
                    }
                }
                MechanicalLoadIR::PrescribedStress { stress } => {
                    for a in 0..6 {
                        prescribed_stress_load[a] += stress[a];
                    }
                }
                MechanicalLoadIR::PrescribedStrain { .. } => {}
            }
        }

        // Compute per-material active-cell extremal bounds so owner-scoped cardinal BCs
        // match planner `build_fdm_exposed_faces` and FEM extremal plane semantics 1:1.
        let mut mat_cell_min = vec![[usize::MAX; 3]; materials.len()];
        let mut mat_cell_max = vec![[0usize; 3]; materials.len()];
        for iz in 0..nz {
            for iy in 0..ny {
                for ix in 0..nx {
                    let mid = plan.material_id_mask[(iz * ny + iy) * nx + ix];
                    if mid > 0 {
                        let m = (mid - 1) as usize;
                        if m < materials.len() {
                            mat_cell_min[m][0] = mat_cell_min[m][0].min(ix);
                            mat_cell_min[m][1] = mat_cell_min[m][1].min(iy);
                            mat_cell_min[m][2] = mat_cell_min[m][2].min(iz);
                            mat_cell_max[m][0] = mat_cell_max[m][0].max(ix);
                            mat_cell_max[m][1] = mat_cell_max[m][1].max(iy);
                            mat_cell_max[m][2] = mat_cell_max[m][2].max(iz);
                        }
                    }
                }
            }
        }

        // Build per-object & global face BC rules using the canonical `fullmag_ir::parse_mechanical_surface_spec`
        // parser (failing closed on unrecognized surfaces or unknown object owners).
        struct BcRule {
            owner_mat: Option<u16>,
            selector: fullmag_ir::MechanicalFaceSelector,
            kind: FaceBcKind,
        }
        let mut bc_rules: Vec<BcRule> = Vec::new();
        for resolved_bc in &plan.boundary_conditions {
            let (raw_surface, kind) = match &resolved_bc.bc {
                MechanicalBoundaryConditionIR::TractionFree { surface } => {
                    (surface.as_str(), FaceBcKind::TractionFree)
                }
                MechanicalBoundaryConditionIR::Clamped { surface } => {
                    (surface.as_str(), FaceBcKind::Clamped)
                }
                MechanicalBoundaryConditionIR::PrescribedDisplacement { surface, u } => {
                    (surface.as_str(), FaceBcKind::PrescribedDisplacement(*u))
                }
                MechanicalBoundaryConditionIR::PrescribedTraction { surface, t } => {
                    (surface.as_str(), FaceBcKind::PrescribedTraction(*t))
                }
                MechanicalBoundaryConditionIR::RollerSymmetry { surface } => {
                    (surface.as_str(), FaceBcKind::RollerSymmetry)
                }
                MechanicalBoundaryConditionIR::LysmerKuhlemeyer { surface } => {
                    (surface.as_str(), FaceBcKind::LysmerKuhlemeyer)
                }
                MechanicalBoundaryConditionIR::Periodic { .. }
                | MechanicalBoundaryConditionIR::AdeCfsPml { .. } => continue,
            };
            let surface_to_parse = if raw_surface.trim().is_empty() {
                resolved_bc.surface.as_str()
            } else {
                raw_surface
            };
            let (parsed_owner, selector) = fullmag_ir::parse_mechanical_surface_spec(surface_to_parse)
                .map_err(|err| {
                    EngineError::new(format!(
                        "invalid FDM mechanical BC surface '{surface_to_parse}': {err}"
                    ))
                })?;
            let owner_mat = if let Some(key) = resolved_bc.object_id.as_deref().or(parsed_owner) {
                let mat_id = materials
                    .iter()
                    .find(|m| m.object_id == key || m.geometry_name == key)
                    .map(|m| m.material_id)
                    .ok_or_else(|| {
                        EngineError::new(format!(
                            "FDM mechanical BC references unknown object_id '{key}'"
                        ))
                    })?;
                Some(mat_id)
            } else {
                None
            };
            bc_rules.push(BcRule {
                owner_mat,
                selector,
                kind,
            });
        }

        let rule_matches = |rule: &BcRule, cell_idx: usize, face_code: usize| -> bool {
            if rule.selector.all_exterior {
                return true;
            }
            let axis = face_code / 2;
            if !rule.selector.faces[face_code] || periodic[axis] {
                return false;
            }
            let cx = cell_idx % nx;
            let cy = (cell_idx / nx) % ny;
            let cz = cell_idx / (nx * ny);
            let coords = [cx, cy, cz];
            let dims = [nx, ny, nz];
            let is_max = (face_code % 2) == 1;
            if let Some(mid) = rule.owner_mat {
                let m = (mid - 1) as usize;
                let target = if is_max {
                    mat_cell_max[m][axis]
                } else {
                    mat_cell_min[m][axis]
                };
                coords[axis] == target
            } else {
                let target = if is_max { dims[axis] - 1 } else { 0 };
                coords[axis] == target
            }
        };

        let lookup_face_bc = |cell_idx: usize, mat_id: u16, face_code: usize| -> FaceBcKind {
            // Specific object match takes precedence over global match.
            let mut result = FaceBcKind::TractionFree;
            for rule in &bc_rules {
                if rule.owner_mat.is_none() && rule_matches(rule, cell_idx, face_code) {
                    result = rule.kind;
                }
            }
            for rule in &bc_rules {
                if rule.owner_mat == Some(mat_id) && rule_matches(rule, cell_idx, face_code) {
                    result = rule.kind;
                }
            }
            result
        };

        let fx_nx = if periodic[0] { nx } else { nx + 1 };
        let fy_ny = if periodic[1] { ny } else { ny + 1 };
        let fz_nz = if periodic[2] { nz } else { nz + 1 };
        let n_fx = fx_nx * ny * nz;
        let n_fy = nx * fy_ny * nz;
        let n_fz = nx * ny * fz_nz;

        let cell_at = |ix: isize, iy: isize, iz: isize| -> Option<usize> {
            let wrap = |idx: isize, n: usize, p: bool| -> Option<usize> {
                if p {
                    Some(idx.rem_euclid(n as isize) as usize)
                } else if idx >= 0 && (idx as usize) < n {
                    Some(idx as usize)
                } else {
                    None
                }
            };
            let x = wrap(ix, nx, periodic[0])?;
            let y = wrap(iy, ny, periodic[1])?;
            let z = wrap(iz, nz, periodic[2])?;
            let flat = (z * ny + y) * nx + x;
            if plan.material_id_mask[flat] > 0 {
                Some(flat)
            } else {
                None
            }
        };

        let build_faces = |axis: usize| -> Vec<FaceDofInfo> {
            let (dx_n, dy_n, dz_n) = match axis {
                0 => (fx_nx, ny, nz),
                1 => (nx, fy_ny, nz),
                2 => (nx, ny, fz_nz),
                _ => unreachable!(),
            };
            let area = vc / cell_m[axis];
            let mut faces = Vec::with_capacity(dx_n * dy_n * dz_n);
            for iz in 0..dz_n {
                for iy in 0..dy_n {
                    for ix in 0..dx_n {
                        let (cm, cp) = match axis {
                            0 => (
                                cell_at(ix as isize - 1, iy as isize, iz as isize),
                                cell_at(ix as isize, iy as isize, iz as isize),
                            ),
                            1 => (
                                cell_at(ix as isize, iy as isize - 1, iz as isize),
                                cell_at(ix as isize, iy as isize, iz as isize),
                            ),
                            2 => (
                                cell_at(ix as isize, iy as isize, iz as isize - 1),
                                cell_at(ix as isize, iy as isize, iz as isize),
                            ),
                            _ => unreachable!(),
                        };
                        let info = match (cm, cp) {
                            (None, None) => FaceDofInfo {
                                active: false,
                                is_dirichlet: false,
                                dirichlet_value: 0.0,
                                mass: 0.0,
                                control_volume: 0.0,
                                rayleigh_damping: 0.0,
                                thermal_mass_damping: 0.0,
                                bc: FaceBcKind::Air,
                                outward_sign: 0,
                                static_normal_traction: 0.0,
                                c_minus: usize::MAX,
                                c_plus: usize::MAX,
                                impedance_normal: 0.0,
                                static_body_force: 0.0,
                            },
                            (Some(c0), Some(c1)) => {
                                let m0 = &materials[(plan.material_id_mask[c0] - 1) as usize];
                                let m1 = &materials[(plan.material_id_mask[c1] - 1) as usize];
                                let rho_eff = 0.5 * (m0.density + m1.density);
                                let damp = if rho_eff > 0.0 {
                                    0.5 * (m0.density * m0.rayleigh_mass_damping
                                        + m1.density * m1.rayleigh_mass_damping)
                                        / rho_eff
                                } else {
                                    0.0
                                };
                                // In PlaneStress2D, uz is eliminated (clamped to 0).
                                let is_dir = is_plane_stress && axis == 2;
                                FaceDofInfo {
                                    active: !is_dir,
                                    is_dirichlet: is_dir,
                                    dirichlet_value: 0.0,
                                    mass: vc * rho_eff,
                                    control_volume: vc,
                                    rayleigh_damping: damp,
                                    thermal_mass_damping: 0.5
                                        * (m0.density * m0.thermal_mass_damping()
                                            + m1.density * m1.thermal_mass_damping())
                                        / rho_eff,
                                    bc: FaceBcKind::Interior,
                                    outward_sign: 0,
                                    static_normal_traction: 0.0,
                                    c_minus: c0,
                                    c_plus: c1,
                                    impedance_normal: 0.0,
                                    static_body_force: vc * body_force[axis],
                                }
                            }
                            (Some(c_in), None) | (None, Some(c_in)) => {
                                let outward_sign: i8 = if cm.is_some() { 1 } else { -1 };
                                let face_code = axis * 2 + usize::from(outward_sign > 0);
                                let mat_id = plan.material_id_mask[c_in];
                                let mat = &materials[(mat_id - 1) as usize];
                                let bc = if is_plane_stress && axis == 2 {
                                    FaceBcKind::Clamped
                                } else {
                                    lookup_face_bc(c_in, mat_id, face_code)
                                };
                                let (is_dir, dir_val, t_norm, imp_norm) = match bc {
                                    FaceBcKind::Clamped => (true, 0.0, 0.0, 0.0),
                                    FaceBcKind::PrescribedDisplacement(u) => (true, u[axis], 0.0, 0.0),
                                    FaceBcKind::RollerSymmetry => (true, 0.0, 0.0, 0.0),
                                    FaceBcKind::PrescribedTraction(t) => (false, 0.0, t[axis], 0.0),
                                    FaceBcKind::LysmerKuhlemeyer => {
                                        let v_l = (mat.c_lab[axis][axis] / mat.density).max(0.0).sqrt();
                                        (false, 0.0, 0.0, mat.density * v_l * area)
                                    }
                                    FaceBcKind::TractionFree | FaceBcKind::Interior | FaceBcKind::Air => {
                                        (false, 0.0, 0.0, 0.0)
                                    }
                                };
                                FaceDofInfo {
                                    active: !(is_plane_stress && axis == 2),
                                    is_dirichlet: is_dir,
                                    dirichlet_value: dir_val,
                                    mass: 0.5 * vc * mat.density,
                                    control_volume: 0.5 * vc,
                                    rayleigh_damping: mat.rayleigh_mass_damping,
                                    thermal_mass_damping: mat.thermal_mass_damping(),
                                    bc,
                                    outward_sign,
                                    static_normal_traction: t_norm,
                                    c_minus: cm.unwrap_or(usize::MAX),
                                    c_plus: cp.unwrap_or(usize::MAX),
                                    impedance_normal: imp_norm,
                                    static_body_force: 0.5 * vc * body_force[axis],
                                }
                            }
                        };
                        faces.push(info);
                    }
                }
            }
            faces
        };

        let mut faces_x = build_faces(0);
        let mut faces_y = build_faces(1);
        let mut faces_z = build_faces(2);

        let face_idx = |axis: usize, ix: isize, iy: isize, iz: isize| -> Option<usize> {
            let wrap_face = |idx: isize, n_cell: usize, n_face: usize, p: bool| -> Option<usize> {
                if p {
                    Some(idx.rem_euclid(n_cell as isize) as usize)
                } else if idx >= 0 && (idx as usize) < n_face {
                    Some(idx as usize)
                } else {
                    None
                }
            };
            let (fx, fy, fz, sx, sy) = match axis {
                0 => (
                    wrap_face(ix, nx, fx_nx, periodic[0])?,
                    wrap_face(iy, ny, ny, periodic[1])?,
                    wrap_face(iz, nz, nz, periodic[2])?,
                    fx_nx,
                    ny,
                ),
                1 => (
                    wrap_face(ix, nx, nx, periodic[0])?,
                    wrap_face(iy, ny, fy_ny, periodic[1])?,
                    wrap_face(iz, nz, nz, periodic[2])?,
                    nx,
                    fy_ny,
                ),
                2 => (
                    wrap_face(ix, nx, nx, periodic[0])?,
                    wrap_face(iy, ny, ny, periodic[1])?,
                    wrap_face(iz, nz, fz_nz, periodic[2])?,
                    nx,
                    ny,
                ),
                _ => unreachable!(),
            };
            let flat = (fz * sy + fy) * sx + fx;
            let active = match axis {
                0 => faces_x[flat].active,
                1 => faces_y[flat].active,
                2 => faces_z[flat].active,
                _ => false,
            };
            active.then_some(flat)
        };

        // Build all 3 edge families: Yz (0), Xz (1), Xy (2)
        let mut ghost_edges: Vec<(usize, usize)> = Vec::new();
        let build_edges = |fam: EdgeFamily, ghost_edges: &mut Vec<(usize, usize)>| -> Vec<EdgeInfo> {
            let (p, q) = fam.axes();
            let v_idx = fam.voigt_idx();
            let (ex_n, ey_n, ez_n) = match fam {
                EdgeFamily::Yz => (nx, fy_ny, fz_nz),
                EdgeFamily::Xz => (fx_nx, ny, fz_nz),
                EdgeFamily::Xy => (fx_nx, fy_ny, nz),
            };
            let mut list = Vec::with_capacity(ex_n * ey_n * ez_n);
            let edge_flat = |ix: usize, iy: usize, iz: usize| (iz * ey_n + iy) * ex_n + ix;

            for iz in 0..ez_n {
                for iy in 0..ey_n {
                    for ix in 0..ex_n {
                        // In PlaneStress2D, out-of-plane shear edges (Yz, Xz) are analytically condensed!
                        if is_plane_stress && fam != EdgeFamily::Xy {
                            list.push(EdgeInfo {
                                family: fam,
                                kind: EdgeClosureKind::Air,
                                n_mech: 0,
                                cells: [usize::MAX; 4],
                                volume: 0.0,
                                c_eff: 0.0,
                                eta_eff: 0.0,
                                fp_minus: usize::MAX,
                                fp_plus: usize::MAX,
                                fq_minus: usize::MAX,
                                fq_plus: usize::MAX,
                                sign_q: 0,
                                sign_p: 0,
                                u_dirichlet_p: 0.0,
                                u_dirichlet_q: 0.0,
                                static_t_p_on_q: 0.0,
                                static_t_q_on_p: 0.0,
                                impedance_p: 0.0,
                                impedance_q: 0.0,
                                ghost_idx: usize::MAX,
                                opp_edge_idx: usize::MAX,
                                opp_corner_cells: [usize::MAX; 4],
                                opp_corner_count: 0,
                            });
                            continue;
                        }

                        // Incident 4 cells around edge (ix, iy, iz)
                        let candidates: [Option<usize>; 4] = match fam {
                            EdgeFamily::Yz => [
                                cell_at(ix as isize, iy as isize - 1, iz as isize - 1),
                                cell_at(ix as isize, iy as isize, iz as isize - 1),
                                cell_at(ix as isize, iy as isize - 1, iz as isize),
                                cell_at(ix as isize, iy as isize, iz as isize),
                            ],
                            EdgeFamily::Xz => [
                                cell_at(ix as isize - 1, iy as isize, iz as isize - 1),
                                cell_at(ix as isize, iy as isize, iz as isize - 1),
                                cell_at(ix as isize - 1, iy as isize, iz as isize),
                                cell_at(ix as isize, iy as isize, iz as isize),
                            ],
                            EdgeFamily::Xy => [
                                cell_at(ix as isize - 1, iy as isize - 1, iz as isize),
                                cell_at(ix as isize, iy as isize - 1, iz as isize),
                                cell_at(ix as isize - 1, iy as isize, iz as isize),
                                cell_at(ix as isize, iy as isize, iz as isize),
                            ],
                        };
                        let mut cells = [usize::MAX; 4];
                        let mut n_mech = 0u8;
                        let mut inv_c_sum = 0.0_f64;
                        let mut inv_eta_sum = 0.0_f64;
                        let mut all_eta_pos = true;
                        for cand in candidates.into_iter().flatten() {
                            cells[n_mech as usize] = cand;
                            n_mech += 1;
                            let mat = &materials[(plan.material_id_mask[cand] - 1) as usize];
                            let c_sh = if is_plane_stress && fam == EdgeFamily::Xy {
                                mat.plane_stress
                                    .as_ref()
                                    .map_or(mat.c_lab[v_idx][v_idx], |ps| ps.c_tilde_aa[2][2])
                            } else {
                                mat.c_lab[v_idx][v_idx]
                            };
                            inv_c_sum += 1.0 / c_sh;
                            let eta_v = if is_plane_stress && fam == EdgeFamily::Xy {
                                mat.plane_stress
                                    .as_ref()
                                    .map_or(mat.eta_lab[v_idx][v_idx], |ps| ps.eta_tilde_aa[2][2])
                            } else {
                                mat.eta_lab[v_idx][v_idx]
                            };
                            if eta_v > 0.0 {
                                inv_eta_sum += 1.0 / eta_v;
                            } else {
                                all_eta_pos = false;
                            }
                        }
                        if n_mech == 0 {
                            list.push(EdgeInfo {
                                family: fam,
                                kind: EdgeClosureKind::Air,
                                n_mech: 0,
                                cells,
                                volume: 0.0,
                                c_eff: 0.0,
                                eta_eff: 0.0,
                                fp_minus: usize::MAX,
                                fp_plus: usize::MAX,
                                fq_minus: usize::MAX,
                                fq_plus: usize::MAX,
                                sign_q: 0,
                                sign_p: 0,
                                u_dirichlet_p: 0.0,
                                u_dirichlet_q: 0.0,
                                static_t_p_on_q: 0.0,
                                static_t_q_on_p: 0.0,
                                impedance_p: 0.0,
                                impedance_q: 0.0,
                                ghost_idx: usize::MAX,
                                opp_edge_idx: usize::MAX,
                                opp_corner_cells: [usize::MAX; 4],
                                opp_corner_count: 0,
                            });
                            continue;
                        }
                        let c_eff = (n_mech as f64) / inv_c_sum;
                        let eta_eff = if all_eta_pos && inv_eta_sum > 0.0 {
                            (n_mech as f64) / inv_eta_sum
                        } else {
                            0.0
                        };
                        let volume = (n_mech as f64 / 4.0) * vc;

                        // Adjacent face indices for gamma_1 = d_q u_p and gamma_2 = d_p u_q
                        let (fp_m, fp_p, fq_m, fq_p) = match fam {
                            EdgeFamily::Yz => (
                                face_idx(1, ix as isize, iy as isize, iz as isize - 1),
                                face_idx(1, ix as isize, iy as isize, iz as isize),
                                face_idx(2, ix as isize, iy as isize - 1, iz as isize),
                                face_idx(2, ix as isize, iy as isize, iz as isize),
                            ),
                            EdgeFamily::Xz => (
                                face_idx(0, ix as isize, iy as isize, iz as isize - 1),
                                face_idx(0, ix as isize, iy as isize, iz as isize),
                                face_idx(2, ix as isize - 1, iy as isize, iz as isize),
                                face_idx(2, ix as isize, iy as isize, iz as isize),
                            ),
                            EdgeFamily::Xy => (
                                face_idx(0, ix as isize, iy as isize - 1, iz as isize),
                                face_idx(0, ix as isize, iy as isize, iz as isize),
                                face_idx(1, ix as isize - 1, iy as isize, iz as isize),
                                face_idx(1, ix as isize, iy as isize, iz as isize),
                            ),
                        };

                        let has_g1 = fp_m.is_some() && fp_p.is_some();
                        let has_g2 = fq_m.is_some() && fq_p.is_some();
                        let sign_q: i8 = if has_g1 {
                            0
                        } else if fp_m.is_some() {
                            1
                        } else {
                            -1
                        };
                        let sign_p: i8 = if has_g2 {
                            0
                        } else if fq_m.is_some() {
                            1
                        } else {
                            -1
                        };

                        // Check BCs on any missing q-face (normal along q) or p-face (normal along p).
                        let mut q_is_dir = false;
                        let mut p_is_dir = false;
                        let mut u_dir_p = 0.0_f64;
                        let mut u_dir_q = 0.0_f64;
                        let mut t_p_on_q = 0.0_f64;
                        let mut t_q_on_p = 0.0_f64;
                        let mut imp_p = 0.0_f64;
                        let mut imp_q = 0.0_f64;

                        if !has_g1 {
                            let face_code_q = q * 2 + usize::from(sign_q > 0);
                            let mut n_bc = 0usize;
                            let mut any_dir = false;
                            let area_q = 2.0 * volume / cell_m[q];
                            for k in 0..(n_mech as usize) {
                                let c = cells[k];
                                let mid = plan.material_id_mask[c];
                                let mat = &materials[(mid - 1) as usize];
                                match lookup_face_bc(c, mid, face_code_q) {
                                    FaceBcKind::Clamped => {
                                        any_dir = true;
                                    }
                                    FaceBcKind::PrescribedDisplacement(u) => {
                                        any_dir = true;
                                        u_dir_p += u[p];
                                    }
                                    FaceBcKind::PrescribedTraction(t) => {
                                        t_p_on_q += t[p];
                                    }
                                    FaceBcKind::LysmerKuhlemeyer => {
                                        let v_t = (mat.c_lab[v_idx][v_idx] / mat.density).max(0.0).sqrt();
                                        imp_p += mat.density * v_t * area_q;
                                    }
                                    _ => {}
                                }
                                n_bc += 1;
                            }
                            if n_bc > 0 {
                                u_dir_p /= n_bc as f64;
                                t_p_on_q /= n_bc as f64;
                                imp_p /= n_bc as f64;
                            }
                            q_is_dir = any_dir;
                        }
                        if !has_g2 {
                            let face_code_p = p * 2 + usize::from(sign_p > 0);
                            let mut n_bc = 0usize;
                            let mut any_dir = false;
                            let area_p = 2.0 * volume / cell_m[p];
                            for k in 0..(n_mech as usize) {
                                let c = cells[k];
                                let mid = plan.material_id_mask[c];
                                let mat = &materials[(mid - 1) as usize];
                                match lookup_face_bc(c, mid, face_code_p) {
                                    FaceBcKind::Clamped => {
                                        any_dir = true;
                                    }
                                    FaceBcKind::PrescribedDisplacement(u) => {
                                        any_dir = true;
                                        u_dir_q += u[q];
                                    }
                                    FaceBcKind::PrescribedTraction(t) => {
                                        t_q_on_p += t[q];
                                    }
                                    FaceBcKind::LysmerKuhlemeyer => {
                                        let v_t = (mat.c_lab[v_idx][v_idx] / mat.density).max(0.0).sqrt();
                                        imp_q += mat.density * v_t * area_p;
                                    }
                                    _ => {}
                                }
                                n_bc += 1;
                            }
                            if n_bc > 0 {
                                u_dir_q /= n_bc as f64;
                                t_q_on_p /= n_bc as f64;
                                imp_q /= n_bc as f64;
                            }
                            p_is_dir = any_dir;
                        }

                        let kind = match (has_g1, has_g2) {
                            (true, true) => EdgeClosureKind::Interior,
                            (false, true) => {
                                if q_is_dir {
                                    EdgeClosureKind::DirichletQ
                                } else {
                                    EdgeClosureKind::GhostQ
                                }
                            }
                            (true, false) => {
                                if p_is_dir {
                                    EdgeClosureKind::DirichletP
                                } else {
                                    EdgeClosureKind::GhostP
                                }
                            }
                            (false, false) => match (q_is_dir, p_is_dir) {
                                (true, true) => EdgeClosureKind::CornerBothDirichlet,
                                (false, false) => EdgeClosureKind::CornerBothFree,
                                (true, false) => EdgeClosureKind::GhostP,
                                (false, true) => EdgeClosureKind::GhostQ,
                            },
                        };

                        let edge_idx = edge_flat(ix, iy, iz);
                        let mut ghost_idx = usize::MAX;
                        if matches!(
                            kind,
                            EdgeClosureKind::GhostQ | EdgeClosureKind::GhostP | EdgeClosureKind::CornerBothFree
                        ) {
                            ghost_idx = ghost_edges.len();
                            ghost_edges.push((fam as usize, edge_idx));
                        }

                        // For CornerBothFree: find opposite edge of unique cell c0 in the same (p, q) plane.
                        let mut opp_edge_idx = usize::MAX;
                        if kind == EdgeClosureKind::CornerBothFree && n_mech == 1 {
                            let c0 = cells[0];
                            let cx = c0 % nx;
                            let cy = (c0 / nx) % ny;
                            let cz = c0 / (nx * ny);
                            let (ox, oy, oz) = match fam {
                                EdgeFamily::Yz => {
                                    let oy = if iy == cy { (cy + 1) % fy_ny } else { cy };
                                    let oz = if iz == cz { (cz + 1) % fz_nz } else { cz };
                                    (cx, oy, oz)
                                }
                                EdgeFamily::Xz => {
                                    let ox = if ix == cx { (cx + 1) % fx_nx } else { cx };
                                    let oz = if iz == cz { (cz + 1) % fz_nz } else { cz };
                                    (ox, cy, oz)
                                }
                                EdgeFamily::Xy => {
                                    let ox = if ix == cx { (cx + 1) % fx_nx } else { cx };
                                    let oy = if iy == cy { (cy + 1) % fy_ny } else { cy };
                                    (ox, oy, cz)
                                }
                            };
                            opp_edge_idx = edge_flat(ox, oy, oz);
                        }

                        list.push(EdgeInfo {
                            family: fam,
                            kind,
                            n_mech,
                            cells,
                            volume,
                            c_eff,
                            eta_eff,
                            fp_minus: fp_m.unwrap_or(usize::MAX),
                            fp_plus: fp_p.unwrap_or(usize::MAX),
                            fq_minus: fq_m.unwrap_or(usize::MAX),
                            fq_plus: fq_p.unwrap_or(usize::MAX),
                            sign_q,
                            sign_p,
                            u_dirichlet_p: u_dir_p,
                            u_dirichlet_q: u_dir_q,
                            static_t_p_on_q: t_p_on_q,
                            static_t_q_on_p: t_q_on_p,
                            impedance_p: imp_p,
                            impedance_q: imp_q,
                            ghost_idx,
                            opp_edge_idx,
                            opp_corner_cells: [usize::MAX; 4],
                            opp_corner_count: 0,
                        });
                    }
                }
            }

            // Populate inverse adjoint links (`opp_corner_cells`) for Theorem 1.1 exact corner rotation transpose!
            let corner_links: Vec<(usize, usize)> = list
                .iter()
                .filter(|e| e.kind == EdgeClosureKind::CornerBothFree && e.opp_edge_idx != usize::MAX)
                .map(|e| (e.opp_edge_idx, e.cells[0]))
                .collect();
            for (target_edge, corner_cell) in corner_links {
                let target = &mut list[target_edge];
                if (target.opp_corner_count as usize) < 4 {
                    let slot = target.opp_corner_count as usize;
                    target.opp_corner_cells[slot] = corner_cell;
                    target.opp_corner_count += 1;
                }
            }
            list
        };

        let edges_yz = build_edges(EdgeFamily::Yz, &mut ghost_edges);
        let edges_xz = build_edges(EdgeFamily::Xz, &mut ghost_edges);
        let edges_xy = build_edges(EdgeFamily::Xy, &mut ghost_edges);

        // Wire Lysmer–Kuhlemeyer tangential shear impedances (`e.impedance_p` / `e.impedance_q`)
        // onto adjacent tangential faces for unconditionally stable Crank–Nicolson shear absorption!
        let mut has_any_shear_impedance = false;
        for (fam_i, list) in [&edges_yz, &edges_xz, &edges_xy].iter().enumerate() {
            let fam = match fam_i {
                0 => EdgeFamily::Yz,
                1 => EdgeFamily::Xz,
                _ => EdgeFamily::Xy,
            };
            let (p, q) = fam.axes();
            for e in list.iter() {
                if e.impedance_p > 0.0
                    && matches!(e.kind, EdgeClosureKind::GhostQ | EdgeClosureKind::CornerBothFree)
                {
                    has_any_shear_impedance = true;
                    let fp_in = if e.fp_minus != usize::MAX {
                        e.fp_minus
                    } else {
                        e.fp_plus
                    };
                    if fp_in != usize::MAX {
                        match p {
                            0 => faces_x[fp_in].impedance_normal += e.impedance_p,
                            1 => faces_y[fp_in].impedance_normal += e.impedance_p,
                            _ => faces_z[fp_in].impedance_normal += e.impedance_p,
                        }
                    }
                }
                if e.impedance_q > 0.0
                    && matches!(e.kind, EdgeClosureKind::GhostP | EdgeClosureKind::CornerBothFree)
                {
                    has_any_shear_impedance = true;
                    let fq_in = if e.fq_minus != usize::MAX {
                        e.fq_minus
                    } else {
                        e.fq_plus
                    };
                    if fq_in != usize::MAX {
                        match q {
                            0 => faces_x[fq_in].impedance_normal += e.impedance_q,
                            1 => faces_y[fq_in].impedance_normal += e.impedance_q,
                            _ => faces_z[fq_in].impedance_normal += e.impedance_q,
                        }
                    }
                }
            }
        }

        // Connected components via 6-neighbor BFS on active voxels.
        let mut cell_component = vec![usize::MAX; n_cells];
        let mut n_components = 0usize;
        let mut queue = std::collections::VecDeque::new();
        for start in 0..n_cells {
            if plan.material_id_mask[start] == 0 || cell_component[start] != usize::MAX {
                continue;
            }
            let comp = n_components;
            n_components += 1;
            cell_component[start] = comp;
            queue.push_back(start);
            while let Some(cur) = queue.pop_front() {
                let cx = (cur % nx) as isize;
                let cy = ((cur / nx) % ny) as isize;
                let cz = (cur / (nx * ny)) as isize;
                for &(dx, dy, dz) in &[
                    (-1isize, 0isize, 0isize),
                    (1, 0, 0),
                    (0, -1, 0),
                    (0, 1, 0),
                    (0, 0, -1),
                    (0, 0, 1),
                ] {
                    if let Some(nb) = cell_at(cx + dx, cy + dy, cz + dz) {
                        if cell_component[nb] == usize::MAX {
                            cell_component[nb] = comp;
                            queue.push_back(nb);
                        }
                    }
                }
            }
        }

        let mut grid = Self {
            layout: plan.layout,
            nx,
            ny,
            nz,
            periodic,
            origin: plan.mech_origin_m,
            cell_m,
            vc,
            fx_nx,
            fy_ny,
            fz_nz,
            material_id_mask: plan.material_id_mask.clone(),
            materials,
            theta_cell,
            has_any_anisotropy,
            has_any_viscosity,
            has_any_shear_impedance,
            include_lattice_rotation: plan.include_lattice_rotation,
            has_any_shape_rotation,
            has_any_barnett,
            use_mixed_up_incompressible,
            mu_ref,
            h_ref,
            faces_x,
            faces_y,
            faces_z,
            edges: [edges_yz, edges_xz, edges_xy],
            ghost_edges,
            n_fx,
            n_fy,
            n_fz,
            cell_component,
            n_components,
            prescribed_stress_load,
            has_static_load_potential: false,
            has_static_cell_stress: false,
            has_static_face_loads: false,
            has_static_tangential_loads: false,
            v22: super::v22_mechanics::V22GridExtension::default(),
            piezo: None,
        };
        super::v22_mechanics::build_v22_extension(plan, &mut grid)?;
        grid.has_static_cell_stress = grid.prescribed_stress_load.iter().any(|&v| v != 0.0);
        grid.has_static_face_loads = grid.faces_x.iter().chain(&grid.faces_y).chain(&grid.faces_z).any(|f| {
            f.static_body_force != 0.0 || f.static_normal_traction != 0.0
        });
        grid.has_static_tangential_loads = grid.edges.iter().flatten().any(|e| {
            e.static_t_p_on_q != 0.0 || e.static_t_q_on_p != 0.0
        });
        grid.has_static_load_potential = grid.has_static_cell_stress
            || grid.has_static_face_loads || grid.has_static_tangential_loads;
        grid.piezo = PiezoSystem::build(plan, &grid)?;
        Ok(grid)
    }

    /// Signed external-load potential for the quasistatic solve at its current time.
    /// `cell_e_voigt` uses engineering shear (including Green-Lagrange engineering shear).
    pub fn static_load_potential_j(
        &self,
        state: &super::StaggeredMechanicalState,
        cell_e_voigt: &[[f64; 6]],
        mag_src: MechanicalMagneticSource<'_>,
        cell_drive_stress: Option<&[[f64; 6]]>,
        dynamic_ghost_tractions: Option<(&[f64], &[f64])>,
        dynamic_face_potential_j: f64,
        plane_stress_already_reconstructed: bool,
    ) -> f64 {
        if !self.has_static_load_potential
            && cell_drive_stress.is_none()
            && dynamic_ghost_tractions.is_none()
            && dynamic_face_potential_j == 0.0
        {
            return 0.0;
        }
        let mut potential = dynamic_face_potential_j;
        let p_load = self.prescribed_stress_load;
        if self.has_static_cell_stress || cell_drive_stress.is_some() {
            for (c, e) in cell_e_voigt.iter().enumerate().take(self.cell_count()) {
                let Some(mat) = self.cell_material(c) else {
                    continue;
                };
                let mut strain = *e;
                if self.layout == FdmMechanicalLayoutIR::PlaneStress2D
                    && !plane_stress_already_reconstructed
                {
                    if let Some(ps) = &mat.plane_stress {
                        let p_mel = mag_src.cell_symmetric_mel_stress(self, c);
                        let p_drv = cell_drive_stress.map_or([0.0; 6], |d| d[c]);
                        let eb = ps.reconstruct_eb(
                            [strain[0], strain[1], strain[5]],
                            [
                                p_mel[2] + p_drv[2] - p_load[2],
                                p_mel[3] + p_drv[3] - p_load[3],
                                p_mel[4] + p_drv[4] - p_load[4],
                            ],
                        );
                        strain[2] = eb[0];
                        strain[3] = eb[1];
                        strain[4] = eb[2];
                    }
                }
                let p_drive = cell_drive_stress.map_or([0.0; 6], |d| d[c]);
                for i in 0..6 {
                    potential -= self.vc * p_load[i] * strain[i];
                    potential += self.vc * p_drive[i] * strain[i];
                }
            }
        }
        let face_work = |axis: usize, idx: usize, force_n: f64, average_split: bool| {
            if idx == usize::MAX || force_n == 0.0 {
                return 0.0;
            }
            let (face, u) = match axis {
                0 => (&self.faces_x[idx], state.ux[idx]),
                1 => (&self.faces_y[idx], state.uy[idx]),
                _ => (&self.faces_z[idx], state.uz[idx]),
            };
            if !face.active || face.is_dirichlet
                || (axis == 2 && self.layout == FdmMechanicalLayoutIR::PlaneStress2D)
            {
                return 0.0;
            }
            if average_split {
                if let Some(&sp) = self.v22.face_to_split[axis].get(idx) {
                    if sp != usize::MAX {
                        return -0.5 * force_n * (u + state.v22.u_split_plus[sp]);
                    }
                }
            }
            -force_n * u
        };
        let area = [
            self.vc / self.cell_m[0],
            self.vc / self.cell_m[1],
            self.vc / self.cell_m[2],
        ];
        if self.has_static_face_loads {
            for (axis, faces) in [&self.faces_x, &self.faces_y, &self.faces_z]
                .into_iter()
                .enumerate()
            {
                for (i, f) in faces.iter().enumerate() {
                    if f.active
                        && !f.is_dirichlet
                        && !(axis == 2 && self.layout == FdmMechanicalLayoutIR::PlaneStress2D)
                    {
                        potential += face_work(
                            axis,
                            i,
                            f.static_body_force + area[axis] * f.static_normal_traction,
                            false,
                        );
                    }
                }
            }
            for (sp, sf) in self.v22.split_faces.iter().enumerate() {
                if sp < state.v22.u_split_plus.len() {
                    potential -= sf.body_force_half * state.v22.u_split_plus[sp];
                }
            }
        }
        if self.has_static_tangential_loads || dynamic_ghost_tractions.is_some() {
            for (ghost_idx, &(fam_i, ei)) in self.ghost_edges.iter().enumerate() {
                let e = &self.edges[fam_i][ei];
                let (p, q) = e.family.axes();
                let (dynamic_p, dynamic_q) =
                    dynamic_ghost_tractions.map_or((0.0, 0.0), |(tp, tq)| {
                        (
                            tp.get(ghost_idx).copied().unwrap_or(0.0),
                            tq.get(ghost_idx).copied().unwrap_or(0.0),
                        )
                    });
                let load_p = e.static_t_p_on_q + dynamic_p;
                let load_q = e.static_t_q_on_p + dynamic_q;
                let slip_idx = if self.v22.has_schoenberg {
                    self.v22.edge_to_slip[fam_i]
                        .get(ei)
                        .copied()
                        .unwrap_or(usize::MAX)
                } else {
                    usize::MAX
                };
                let slip = self.v22.slip_edges.get(slip_idx);
                let split_p = slip.is_some_and(|se| !se.normal_is_q);
                let split_q = slip.is_some_and(|se| se.normal_is_q);
                if matches!(
                    e.kind,
                    EdgeClosureKind::GhostQ | EdgeClosureKind::CornerBothFree
                ) && load_p != 0.0
                {
                    let idx = if e.fp_minus != usize::MAX {
                        e.fp_minus
                    } else {
                        e.fp_plus
                    };
                    let force = 2.0 * e.volume / self.cell_m[q] * load_p;
                    potential += face_work(p, idx, force, split_p);
                }
                if matches!(
                    e.kind,
                    EdgeClosureKind::GhostP | EdgeClosureKind::CornerBothFree
                ) && load_q != 0.0
                {
                    let idx = if e.fq_minus != usize::MAX {
                        e.fq_minus
                    } else {
                        e.fq_plus
                    };
                    let force = 2.0 * e.volume / self.cell_m[p] * load_q;
                    potential += face_work(q, idx, force, split_q);
                }
                let ghost_idx = e.ghost_idx;
                if self.v22.has_v22 {
                    let g = state.v22.gl_ghost_g.get(ghost_idx).copied().unwrap_or(0.0);
                    let load = match e.kind {
                        EdgeClosureKind::GhostQ => (e.sign_q as f64) * load_p,
                        EdgeClosureKind::GhostP => (e.sign_p as f64) * load_q,
                        EdgeClosureKind::CornerBothFree => {
                            (e.sign_q as f64) * load_p + (e.sign_p as f64) * load_q
                        }
                        _ => 0.0,
                    };
                    potential -= e.volume * load * g;
                } else {
                    let g = state.ghost_eps.get(ghost_idx).copied().unwrap_or(0.0);
                    let (target, known_gamma) = match e.kind {
                        EdgeClosureKind::GhostQ => {
                            let (_, gamma2) =
                                self.edge_known_gammas(e, &state.ux, &state.uy, &state.uz, false);
                            ((e.sign_q as f64) * load_p, gamma2)
                        }
                        EdgeClosureKind::GhostP => {
                            let (gamma1, _) =
                                self.edge_known_gammas(e, &state.ux, &state.uy, &state.uz, false);
                            ((e.sign_p as f64) * load_q, gamma1)
                        }
                        EdgeClosureKind::CornerBothFree => (
                            0.5 * ((e.sign_q as f64) * load_p + (e.sign_p as f64) * load_q),
                            0.0,
                        ),
                        _ => (0.0, 0.0),
                    };
                    potential -= 2.0 * e.volume * target * g;
                    potential += e.volume * target * known_gamma;
                }
            }
        }
        potential
    }

    #[inline]
    pub fn cell_count(&self) -> usize {
        self.nx * self.ny * self.nz
    }

    #[inline]
    pub fn total_face_dofs(&self) -> usize {
        self.n_fx + self.n_fy + self.n_fz
    }

    #[inline]
    pub fn cell_idx(&self, ix: usize, iy: usize, iz: usize) -> usize {
        (iz * self.ny + iy) * self.nx + ix
    }

    #[inline]
    pub fn fx_idx(&self, ix: usize, iy: usize, iz: usize) -> usize {
        (iz * self.ny + iy) * self.fx_nx + ix
    }

    #[inline]
    pub fn fy_idx(&self, ix: usize, iy: usize, iz: usize) -> usize {
        (iz * self.fy_ny + iy) * self.nx + ix
    }

    #[inline]
    pub fn fz_idx(&self, ix: usize, iy: usize, iz: usize) -> usize {
        (iz * self.ny + iy) * self.nx + ix
    }

    #[inline]
    pub fn edge_dims(&self, fam: EdgeFamily) -> (usize, usize, usize) {
        match fam {
            EdgeFamily::Yz => (self.nx, self.fy_ny, self.fz_nz),
            EdgeFamily::Xz => (self.fx_nx, self.ny, self.fz_nz),
            EdgeFamily::Xy => (self.fx_nx, self.fy_ny, self.nz),
        }
    }

    #[inline]
    pub fn edge_idx(&self, fam: EdgeFamily, ix: usize, iy: usize, iz: usize) -> usize {
        let (ex, ey, _) = self.edge_dims(fam);
        (iz * ey + iy) * ex + ix
    }

    /// 4 edge indices surrounding cell `(ix, iy, iz)` for family `fam`.
    #[inline]
    pub fn cell_four_edges(&self, fam: EdgeFamily, ix: usize, iy: usize, iz: usize) -> [usize; 4] {
        match fam {
            EdgeFamily::Yz => {
                let y1 = if self.periodic[1] { (iy + 1) % self.ny } else { iy + 1 };
                let z1 = if self.periodic[2] { (iz + 1) % self.nz } else { iz + 1 };
                [
                    self.edge_idx(fam, ix, iy, iz),
                    self.edge_idx(fam, ix, y1, iz),
                    self.edge_idx(fam, ix, iy, z1),
                    self.edge_idx(fam, ix, y1, z1),
                ]
            }
            EdgeFamily::Xz => {
                let x1 = if self.periodic[0] { (ix + 1) % self.nx } else { ix + 1 };
                let z1 = if self.periodic[2] { (iz + 1) % self.nz } else { iz + 1 };
                [
                    self.edge_idx(fam, ix, iy, iz),
                    self.edge_idx(fam, x1, iy, iz),
                    self.edge_idx(fam, ix, iy, z1),
                    self.edge_idx(fam, x1, iy, z1),
                ]
            }
            EdgeFamily::Xy => {
                let x1 = if self.periodic[0] { (ix + 1) % self.nx } else { ix + 1 };
                let y1 = if self.periodic[1] { (iy + 1) % self.ny } else { iy + 1 };
                [
                    self.edge_idx(fam, ix, iy, iz),
                    self.edge_idx(fam, x1, iy, iz),
                    self.edge_idx(fam, ix, y1, iz),
                    self.edge_idx(fam, x1, y1, iz),
                ]
            }
        }
    }

    /// Forward normal face indices `(f_minus, f_plus)` for cell `(ix, iy, iz)` along `axis`.
    #[inline]
    pub fn cell_normal_faces(&self, axis: usize, ix: usize, iy: usize, iz: usize) -> (usize, usize) {
        match axis {
            0 => {
                let x1 = if self.periodic[0] { (ix + 1) % self.nx } else { ix + 1 };
                (self.fx_idx(ix, iy, iz), self.fx_idx(x1, iy, iz))
            }
            1 => {
                let y1 = if self.periodic[1] { (iy + 1) % self.ny } else { iy + 1 };
                (self.fy_idx(ix, iy, iz), self.fy_idx(ix, y1, iz))
            }
            2 => {
                let z1 = if self.periodic[2] { (iz + 1) % self.nz } else { iz + 1 };
                (self.fz_idx(ix, iy, iz), self.fz_idx(ix, iy, z1))
            }
            _ => unreachable!(),
        }
    }

    #[inline]
    pub fn face_position(&self, axis: usize, flat: usize) -> [f64; 3] {
        let [ox, oy, oz] = self.origin;
        let [dx, dy, dz] = self.cell_m;
        match axis {
            0 => {
                let ix = flat % self.fx_nx;
                let iy = (flat / self.fx_nx) % self.ny;
                let iz = flat / (self.fx_nx * self.ny);
                [ox + ix as f64 * dx, oy + (iy as f64 + 0.5) * dy, oz + (iz as f64 + 0.5) * dz]
            }
            1 => {
                let ix = flat % self.nx;
                let iy = (flat / self.nx) % self.fy_ny;
                let iz = flat / (self.nx * self.fy_ny);
                [ox + (ix as f64 + 0.5) * dx, oy + iy as f64 * dy, oz + (iz as f64 + 0.5) * dz]
            }
            2 => {
                let ix = flat % self.nx;
                let iy = (flat / self.nx) % self.ny;
                let iz = flat / (self.nx * self.ny);
                [ox + (ix as f64 + 0.5) * dx, oy + (iy as f64 + 0.5) * dy, oz + iz as f64 * dz]
            }
            _ => unreachable!(),
        }
    }

    #[inline]
    pub fn cell_position(&self, c: usize) -> [f64; 3] {
        let ix = c % self.nx;
        let iy = (c / self.nx) % self.ny;
        let iz = c / (self.nx * self.ny);
        [
            self.origin[0] + (ix as f64 + 0.5) * self.cell_m[0],
            self.origin[1] + (iy as f64 + 0.5) * self.cell_m[1],
            self.origin[2] + (iz as f64 + 0.5) * self.cell_m[2],
        ]
    }

    #[inline]
    pub fn cell_material(&self, c: usize) -> Option<&ElasticMaterialData> {
        let mid = self.material_id_mask[c];
        if mid == 0 {
            None
        } else {
            Some(&self.materials[(mid - 1) as usize])
        }
    }

    /// Evaluate known directional derivatives `(gamma_1, gamma_2)` from face displacements `(ux, uy, uz)`
    /// for a given edge `e` (handling interior and Dirichlet reflection; ghost parts return `0.0`).
    #[inline]
    pub fn edge_known_gammas(
        &self,
        e: &EdgeInfo,
        ux: &[f64],
        uy: &[f64],
        uz: &[f64],
        homogeneous_dirichlet: bool,
    ) -> (f64, f64) {
        let (p, q) = e.family.axes();
        let u_comp = |axis: usize| -> &[f64] {
            match axis {
                0 => ux,
                1 => uy,
                2 => uz,
                _ => unreachable!(),
            }
        };
        let up = u_comp(p);
        let uq = u_comp(q);
        let inv_dq = 1.0 / self.cell_m[q];
        let inv_dp = 1.0 / self.cell_m[p];

        let ud_p = if homogeneous_dirichlet { 0.0 } else { e.u_dirichlet_p };
        let ud_q = if homogeneous_dirichlet { 0.0 } else { e.u_dirichlet_q };

        let g1 = match e.kind {
            EdgeClosureKind::Interior | EdgeClosureKind::DirichletP | EdgeClosureKind::GhostP => {
                if e.fp_minus != usize::MAX && e.fp_plus != usize::MAX {
                    (up[e.fp_plus] - up[e.fp_minus]) * inv_dq
                } else if e.fp_minus != usize::MAX {
                    2.0 * (ud_p - up[e.fp_minus]) * inv_dq
                } else if e.fp_plus != usize::MAX {
                    2.0 * (up[e.fp_plus] - ud_p) * inv_dq
                } else {
                    0.0
                }
            }
            EdgeClosureKind::DirichletQ | EdgeClosureKind::CornerBothDirichlet => {
                if e.fp_minus != usize::MAX {
                    2.0 * (ud_p - up[e.fp_minus]) * inv_dq
                } else if e.fp_plus != usize::MAX {
                    2.0 * (up[e.fp_plus] - ud_p) * inv_dq
                } else {
                    0.0
                }
            }
            EdgeClosureKind::GhostQ | EdgeClosureKind::CornerBothFree | EdgeClosureKind::Air => 0.0,
        };

        let g2 = match e.kind {
            EdgeClosureKind::Interior | EdgeClosureKind::DirichletQ | EdgeClosureKind::GhostQ => {
                if e.fq_minus != usize::MAX && e.fq_plus != usize::MAX {
                    (uq[e.fq_plus] - uq[e.fq_minus]) * inv_dp
                } else if e.fq_minus != usize::MAX {
                    2.0 * (ud_q - uq[e.fq_minus]) * inv_dp
                } else if e.fq_plus != usize::MAX {
                    2.0 * (uq[e.fq_plus] - ud_q) * inv_dp
                } else {
                    0.0
                }
            }
            EdgeClosureKind::DirichletP | EdgeClosureKind::CornerBothDirichlet => {
                if e.fq_minus != usize::MAX {
                    2.0 * (ud_q - uq[e.fq_minus]) * inv_dp
                } else if e.fq_plus != usize::MAX {
                    2.0 * (uq[e.fq_plus] - ud_q) * inv_dp
                } else {
                    0.0
                }
            }
            EdgeClosureKind::GhostP | EdgeClosureKind::CornerBothFree | EdgeClosureKind::Air => 0.0,
        };

        (g1, g2)
    }

    /// Compute edge symmetric shear `eps_pq` and antisymmetric rotation `omega_pq`
    /// given displacement `(ux, uy, uz)` and ghost values `ghost_eps[ghost_idx]`.
    /// Note: For `GhostQ`, `ghost_eps` stores `eps_pq` directly (linear bijection with `gamma_1 = 2*eps_pq - gamma_2`,
    /// so `omega_pq = eps_pq - gamma_2`); for `GhostP`, `ghost_eps` stores `eps_pq` (`omega_pq = gamma_1 - eps_pq`);
    /// for `CornerBothFree`, `ghost_eps` stores `eps_pq` and `omega_pq` copies `opp_edge_idx`!
    pub fn compute_edge_kinematics(
        &self,
        ux: &[f64],
        uy: &[f64],
        uz: &[f64],
        ghost_eps: &[f64],
        homogeneous_dirichlet: bool,
        out_eps: &mut [Vec<f64>; 3],
        out_omega: &mut [Vec<f64>; 3],
    ) {
        for fam_i in 0..3 {
            let edges = &self.edges[fam_i];
            out_eps[fam_i].resize(edges.len(), 0.0);
            out_omega[fam_i].resize(edges.len(), 0.0);
            for (ei, e) in edges.iter().enumerate() {
                if e.kind == EdgeClosureKind::Air {
                    out_eps[fam_i][ei] = 0.0;
                    out_omega[fam_i][ei] = 0.0;
                    continue;
                }
                let (g1, g2) = self.edge_known_gammas(e, ux, uy, uz, homogeneous_dirichlet);
                match e.kind {
                    EdgeClosureKind::Interior
                    | EdgeClosureKind::DirichletQ
                    | EdgeClosureKind::DirichletP
                    | EdgeClosureKind::CornerBothDirichlet => {
                        out_eps[fam_i][ei] = 0.5 * (g1 + g2);
                        out_omega[fam_i][ei] = 0.5 * (g1 - g2);
                    }
                    EdgeClosureKind::GhostQ => {
                        let eps = ghost_eps[e.ghost_idx];
                        out_eps[fam_i][ei] = eps;
                        out_omega[fam_i][ei] = eps - g2;
                    }
                    EdgeClosureKind::GhostP => {
                        let eps = ghost_eps[e.ghost_idx];
                        out_eps[fam_i][ei] = eps;
                        out_omega[fam_i][ei] = g1 - eps;
                    }
                    EdgeClosureKind::CornerBothFree => {
                        out_eps[fam_i][ei] = ghost_eps[e.ghost_idx];
                        out_omega[fam_i][ei] = 0.0; // Filled in second pass from opp_edge_idx
                    }
                    EdgeClosureKind::Air => {}
                }
            }
            // Second pass: copy opposite-edge rotation to 3D corner edges (03:499)
            for (ei, e) in edges.iter().enumerate() {
                if e.kind == EdgeClosureKind::CornerBothFree && e.opp_edge_idx != usize::MAX {
                    out_omega[fam_i][ei] = out_omega[fam_i][e.opp_edge_idx];
                }
            }
        }
    }

    /// Compute cell-center engineering strains `[eps_xx, eps_yy, eps_zz, 2*eps_yz, 2*eps_xz, 2*eps_xy]`
    /// and cell-center rotations `[omega_yz, omega_xz, omega_xy]`.
    pub fn compute_cell_strains_and_rotations(
        &self,
        ux: &[f64],
        uy: &[f64],
        uz: &[f64],
        edge_eps: &[Vec<f64>; 3],
        edge_omega: &[Vec<f64>; 3],
        out_cell_e_voigt: &mut [[f64; 6]],
        out_cell_omega: &mut [[f64; 3]],
    ) {
        let inv_dx = 1.0 / self.cell_m[0];
        let inv_dy = 1.0 / self.cell_m[1];
        let inv_dz = 1.0 / self.cell_m[2];
        let is_ps2d = self.layout == FdmMechanicalLayoutIR::PlaneStress2D;

        for iz in 0..self.nz {
            for iy in 0..self.ny {
                for ix in 0..self.nx {
                    let c = self.cell_idx(ix, iy, iz);
                    if self.material_id_mask[c] == 0 {
                        out_cell_e_voigt[c] = [0.0; 6];
                        out_cell_omega[c] = [0.0; 3];
                        continue;
                    }
                    let (fx0, fx1) = self.cell_normal_faces(0, ix, iy, iz);
                    let (fy0, fy1) = self.cell_normal_faces(1, ix, iy, iz);
                    let exx = (ux[fx1] - ux[fx0]) * inv_dx;
                    let eyy = (uy[fy1] - uy[fy0]) * inv_dy;
                    let ezz = if is_ps2d {
                        0.0
                    } else {
                        let (fz0, fz1) = self.cell_normal_faces(2, ix, iy, iz);
                        (uz[fz1] - uz[fz0]) * inv_dz
                    };

                    let e_xy = self.cell_four_edges(EdgeFamily::Xy, ix, iy, iz);
                    let avg_eps_xy = 0.25
                        * (edge_eps[2][e_xy[0]]
                            + edge_eps[2][e_xy[1]]
                            + edge_eps[2][e_xy[2]]
                            + edge_eps[2][e_xy[3]]);
                    let avg_omg_xy = 0.25
                        * (edge_omega[2][e_xy[0]]
                            + edge_omega[2][e_xy[1]]
                            + edge_omega[2][e_xy[2]]
                            + edge_omega[2][e_xy[3]]);

                    let (avg_eps_yz, avg_eps_xz, avg_omg_yz, avg_omg_xz) = if is_ps2d {
                        (0.0, 0.0, 0.0, 0.0)
                    } else {
                        let e_yz = self.cell_four_edges(EdgeFamily::Yz, ix, iy, iz);
                        let e_xz = self.cell_four_edges(EdgeFamily::Xz, ix, iy, iz);
                        (
                            0.25 * (edge_eps[0][e_yz[0]]
                                + edge_eps[0][e_yz[1]]
                                + edge_eps[0][e_yz[2]]
                                + edge_eps[0][e_yz[3]]),
                            0.25 * (edge_eps[1][e_xz[0]]
                                + edge_eps[1][e_xz[1]]
                                + edge_eps[1][e_xz[2]]
                                + edge_eps[1][e_xz[3]]),
                            0.25 * (edge_omega[0][e_yz[0]]
                                + edge_omega[0][e_yz[1]]
                                + edge_omega[0][e_yz[2]]
                                + edge_omega[0][e_yz[3]]),
                            0.25 * (edge_omega[1][e_xz[0]]
                                + edge_omega[1][e_xz[1]]
                                + edge_omega[1][e_xz[2]]
                                + edge_omega[1][e_xz[3]]),
                        )
                    };

                    out_cell_e_voigt[c] = [
                        exx,
                        eyy,
                        ezz,
                        2.0 * avg_eps_yz,
                        2.0 * avg_eps_xz,
                        2.0 * avg_eps_xy,
                    ];
                    out_cell_omega[c] = [avg_omg_yz, avg_omg_xz, avg_omg_xy];
                }
            }
        }
    }

    /// Compute cell-averaged local lattice angular velocity `Omega = 0.5 * curl(v)` [rad/s]
    /// on every active mechanical cell using the exact staggered edge-rotation stencil (including
    /// free-surface ghost edges and corner opposite-edge copies so rigid rotation is exact!).
    pub fn compute_cell_omega_lat(
        &self,
        vx: &[f64],
        vy: &[f64],
        vz: &[f64],
        ghost_edot: Option<&[f64]>,
        out_omega_lat: &mut Vec<[f64; 3]>,
    ) {
        let nc = self.cell_count();
        out_omega_lat.resize(nc, [0.0; 3]);
        let zero_g;
        let g_slice = match ghost_edot {
            Some(g) if g.len() == self.ghost_edges.len() => g,
            _ => {
                zero_g = vec![0.0_f64; self.ghost_edges.len()];
                &zero_g
            }
        };
        let mut e_eps = [Vec::new(), Vec::new(), Vec::new()];
        let mut e_omg = [Vec::new(), Vec::new(), Vec::new()];
        self.compute_edge_kinematics(vx, vy, vz, g_slice, true, &mut e_eps, &mut e_omg);
        let mut dummy_ev = vec![[0.0; 6]; nc];
        let mut cell_odot = vec![[0.0; 3]; nc];
        self.compute_cell_strains_and_rotations(
            vx,
            vy,
            vz,
            &e_eps,
            &e_omg,
            &mut dummy_ev,
            &mut cell_odot,
        );
        for c in 0..nc {
            let [wyz, wxz, wxy] = cell_odot[c];
            out_omega_lat[c] = [-wyz, wxz, -wxy];
        }
    }

    /// Compute discrete cell divergence `(div_h u)_c` on every active mechanical cell (`0` in air).
    pub fn compute_cell_divergence(&self, ux: &[f64], uy: &[f64], uz: &[f64], out_div: &mut Vec<f64>) {
        let nc = self.cell_count();
        out_div.resize(nc, 0.0);
        let inv_dx = 1.0 / self.cell_m[0];
        let inv_dy = 1.0 / self.cell_m[1];
        let inv_dz = 1.0 / self.cell_m[2];
        let is_ps2d = self.layout == FdmMechanicalLayoutIR::PlaneStress2D;
        for iz in 0..self.nz {
            for iy in 0..self.ny {
                for ix in 0..self.nx {
                    let c = self.cell_idx(ix, iy, iz);
                    if self.material_id_mask[c] == 0 {
                        out_div[c] = 0.0;
                        continue;
                    }
                    let (fx0, fx1) = self.cell_normal_faces(0, ix, iy, iz);
                    let (fy0, fy1) = self.cell_normal_faces(1, ix, iy, iz);
                    let mut d = (ux[fx1] - ux[fx0]) * inv_dx + (uy[fy1] - uy[fy0]) * inv_dy;
                    if !is_ps2d {
                        let (fz0, fz1) = self.cell_normal_faces(2, ix, iy, iz);
                        d += (uz[fz1] - uz[fz0]) * inv_dz;
                    }
                    out_div[c] = d;
                }
            }
        }
    }

    /// Evaluate exact discrete elastic potential energy `E_el(u, gamma)` for diagnostics
    /// and the 4-cell interface coercivity check.
    pub fn evaluate_elastic_energy(
        &self,
        cell_e_voigt: &[[f64; 6]],
        edge_eps: &[Vec<f64>; 3],
    ) -> f64 {
        self.evaluate_elastic_energy_with_sources(cell_e_voigt, edge_eps, None, None, None, false)
    }

    /// Evaluate exact discrete elastic strain energy `E_el = 0.5 * int e_v^T C e_v dV`,
    /// including the exact out-of-plane self-energy `0.5 * p_b^T C_bb^{-1} p_b` in `PlaneStress2D`
    /// so `E_el + E_mel` equals the exact condensed variational potential `U_cond` and
    /// `d(E_el + E_mel)/dm == -mu0 * Ms * V * H_mel` identically even when `p_b != 0`!
    pub fn evaluate_elastic_energy_with_sources(
        &self,
        cell_e_voigt: &[[f64; 6]],
        edge_eps: &[Vec<f64>; 3],
        m_mech: Option<&[[f64; 3]]>,
        ani_mech: Option<&[CellMagneticAnisotropy]>,
        cell_drive_stress: Option<&[[f64; 6]]>,
        include_static_loads: bool,
    ) -> f64 {
        self.evaluate_elastic_energy_with_mag_source(
            cell_e_voigt,
            edge_eps,
            MechanicalMagneticSource::from_option(m_mech, ani_mech),
            cell_drive_stress,
            include_static_loads,
        )
    }

    /// Unified elastic energy evaluation supporting both SingleGrid and Multilayer magnetic sources.
    pub fn evaluate_elastic_energy_with_mag_source(
        &self,
        cell_e_voigt: &[[f64; 6]],
        edge_eps: &[Vec<f64>; 3],
        mag_src: MechanicalMagneticSource<'_>,
        cell_drive_stress: Option<&[[f64; 6]]>,
        include_static_loads: bool,
    ) -> f64 {
        self.elastic_energy_and_density(cell_e_voigt, edge_eps, mag_src, cell_drive_stress, include_static_loads, None)
    }

    /// The optional density partitions each edge energy among its incident material cells.
    pub(super) fn elastic_energy_and_density(
        &self,
        cell_e_voigt: &[[f64; 6]],
        edge_eps: &[Vec<f64>; 3],
        mag_src: MechanicalMagneticSource<'_>,
        cell_drive_stress: Option<&[[f64; 6]]>,
        include_static_loads: bool,
        density: Option<&mut [f64]>,
    ) -> f64 {
        self.elastic_energy_and_density_with_pressure(
            cell_e_voigt,
            edge_eps,
            mag_src,
            cell_drive_stress,
            include_static_loads,
            None,
            density,
        )
    }

    /// Oscillation-free mixed `u-p` elastic energy and density evaluation when `cell_pressure` is supplied:
    /// `e_el_cell = 0.5 * e^T C_red e + 0.5 * p_c^2 / lambda_split_c` (+ edge shear energy).
    /// Reduces bit-for-bit to primal `0.5 * e^T C e` when `cell_pressure` is `None`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn elastic_energy_and_density_with_pressure(
        &self,
        cell_e_voigt: &[[f64; 6]],
        edge_eps: &[Vec<f64>; 3],
        mag_src: MechanicalMagneticSource<'_>,
        cell_drive_stress: Option<&[[f64; 6]]>,
        include_static_loads: bool,
        cell_pressure: Option<&[f64]>,
        mut density: Option<&mut [f64]>,
    ) -> f64 {
        if let Some(out) = density.as_deref_mut() {
            out.fill(0.0);
        }
        let mut energy = 0.0;
        let plane_stress = self.layout == FdmMechanicalLayoutIR::PlaneStress2D;
        let p_load = if include_static_loads { self.prescribed_stress_load } else { [0.0; 6] };
        for (c, e) in cell_e_voigt.iter().enumerate().take(self.cell_count()) {
            let Some(mat) = self.cell_material(c) else { continue };
            let th = self.theta_cell[c];
            let local = if plane_stress {
                let Some(ps) = &mat.plane_stress else { continue };
                let ea = [e[0], e[1], e[5]];
                let q = ea[0] * (ps.c_tilde_aa[0][0] * ea[0] + ps.c_tilde_aa[0][1] * ea[1])
                    + ea[1] * (ps.c_tilde_aa[1][0] * ea[0] + ps.c_tilde_aa[1][1] * ea[1])
                    + 2.0 * th * ea[2] * (ps.c_tilde_aa[2][0] * ea[0] + ps.c_tilde_aa[2][1] * ea[1]);
                let p_mel = mag_src.cell_symmetric_mel_stress(self, c);
                let p_drv = cell_drive_stress.map_or([0.0; 6], |d| d[c]);
                let pb = [
                    p_mel[2] + p_drv[2] - p_load[2], p_mel[3] + p_drv[3] - p_load[3],
                    p_mel[4] + p_drv[4] - p_load[4],
                ];
                0.5 * q + ps.pb_elastic_energy_density(pb)
            } else if let Some(p_arr) = cell_pressure {
                let mut q = 0.0;
                for i in 0..3 {
                    for j in 0..3 {
                        q += e[i] * mat.c_red_lab[i][j] * e[j];
                    }
                }
                if mat.has_anisotropic_coupling {
                    for i in 0..6 {
                        for j in 0..6 {
                            q += th * e[i] * mat.delta_c_anis[i][j] * e[j];
                        }
                    }
                }
                let pc = p_arr[c];
                0.5 * q + 0.5 * (pc * pc) / mat.lambda_split
            } else {
                let mut q = 0.0;
                for i in 0..3 {
                    for j in 0..3 {
                        q += e[i] * mat.c_lab[i][j] * e[j];
                    }
                }
                if mat.has_anisotropic_coupling {
                    for i in 0..6 {
                        for j in 0..6 {
                            q += th * e[i] * mat.delta_c_anis[i][j] * e[j];
                        }
                    }
                }
                0.5 * q
            };
            energy += self.vc * local;
            if let Some(out) = density.as_deref_mut() {
                out[c] = local;
            }
        }
        for (family, edges) in self.edges.iter().enumerate() {
            if plane_stress && family != EdgeFamily::Xy as usize { continue; }
            for (ei, edge) in edges.iter().enumerate() {
                if edge.kind == EdgeClosureKind::Air { continue; }
                let gamma = 2.0 * edge_eps[family][ei];
                let shear_density = 0.5 * edge.c_eff * gamma * gamma;
                energy += edge.volume * shear_density;
                if let Some(out) = density.as_deref_mut() {
                    for &c in &edge.cells[..usize::from(edge.n_mech)] {
                        out[c] += 0.25 * shear_density;
                    }
                }
            }
        }
        energy
    }

    /// Accumulate exact variational nodal forces `-dU/du` from cell stresses and edge stresses!
    ///
    /// - `cell_sigma_norm[c] = [s_xx, s_yy, s_zz]` (total normal stress in cell `c`: elastic + visc + mel + drive)
    /// - `edge_sigma_sym[fam][e]` = total symmetric shear stress `sigma_(pq)` on edge `e`
    /// - `edge_sigma_rot[fam][e]` = total antisymmetric shear stress `sigma_[pq]` on edge `e`
    ///   (INCLUDING the `(1 + delta_opp)` corner adjoint weight on `opp_edge_idx`!)
    /// - `extra_face_traction_x/y/z` = dynamic surface tractions from drives (optional)
    /// - `extra_edge_t_p/q` = dynamic tangential tractions on ghost edges (optional)
    #[allow(clippy::too_many_arguments)]
    pub fn assemble_forces_from_stresses(
        &self,
        cell_sigma_norm: &[[f64; 3]],
        edge_sigma_sym: &[Vec<f64>; 3],
        edge_sigma_rot: &[Vec<f64>; 3],
        include_static_loads: bool,
        fx_out: &mut [f64],
        fy_out: &mut [f64],
        fz_out: &mut [f64],
    ) {
        fx_out.fill(0.0);
        fy_out.fill(0.0);
        fz_out.fill(0.0);
        let inv_dx = 1.0 / self.cell_m[0];
        let inv_dy = 1.0 / self.cell_m[1];
        let inv_dz = 1.0 / self.cell_m[2];
        let is_ps2d = self.layout == FdmMechanicalLayoutIR::PlaneStress2D;

        // 1. Cell normal stresses: E_cell = V_c * s_aa * (u_{a,+} - u_{a,-}) / dx_a
        //    => -dE/du_{a,+} = -V_c / dx_a * s_aa, -dE/du_{a,-} = +V_c / dx_a * s_aa.
        for iz in 0..self.nz {
            for iy in 0..self.ny {
                for ix in 0..self.nx {
                    let c = self.cell_idx(ix, iy, iz);
                    if self.material_id_mask[c] == 0 {
                        continue;
                    }
                    let [sxx, syy, szz] = cell_sigma_norm[c];
                    let (fx0, fx1) = self.cell_normal_faces(0, ix, iy, iz);
                    let ax = self.vc * inv_dx;
                    fx_out[fx0] += ax * sxx;
                    fx_out[fx1] -= ax * sxx;

                    let (fy0, fy1) = self.cell_normal_faces(1, ix, iy, iz);
                    let ay = self.vc * inv_dy;
                    fy_out[fy0] += ay * syy;
                    fy_out[fy1] -= ay * syy;

                    if !is_ps2d {
                        let (fz0, fz1) = self.cell_normal_faces(2, ix, iy, iz);
                        let az = self.vc * inv_dz;
                        fz_out[fz0] += az * szz;
                        fz_out[fz1] -= az * szz;
                    }
                }
            }
        }

        // 2. Edge shear + rotational stresses:
        //    dE = V_e * [sigma_(pq) * (d gamma_1 + d gamma_2) + sigma_[pq] * (d gamma_1 - d gamma_2)]
        //       = V_e * [sigma_pq * d gamma_1 + sigma_qp * d gamma_2]
        //    where sigma_pq = sigma_(pq) + sigma_[pq], sigma_qp = sigma_(pq) - sigma_[pq]!
        //    On GhostQ (gamma_1 eliminated):
        //      sigma_pq = s_n * t_p^ext, so dE/d gamma_2 = V_e * (s_n * t_p^ext - 2 * sigma_[pq])!
        //      And external work W_ext_e = A_e * t_p^ext * u_{p,in} adds +A_e * t_p^ext to f_{p,in}!
        //    On GhostP (gamma_2 eliminated):
        //      sigma_qp = s_n * t_q^ext, so dE/d gamma_1 = V_e * (s_n * t_q^ext + 2 * sigma_[pq])!
        //      And external work adds +A_e * t_q^ext to f_{q,in}!
        //    On CornerBothFree (both gamma_1, gamma_2 eliminated):
        //      external tangential work adds +A_{e,q} * t_p^{(q)} to f_{p,in} and +A_{e,p} * t_q^{(p)} to f_{q,in}!
        for fam_i in 0..3 {
            let fam = match fam_i {
                0 => EdgeFamily::Yz,
                1 => EdgeFamily::Xz,
                2 => EdgeFamily::Xy,
                _ => unreachable!(),
            };
            let (p, q) = fam.axes();
            let inv_dq = 1.0 / self.cell_m[q];
            let inv_dp = 1.0 / self.cell_m[p];

            for (ei, e) in self.edges[fam_i].iter().enumerate() {
                if e.kind == EdgeClosureKind::Air {
                    continue;
                }
                let s_sym = edge_sigma_sym[fam_i][ei];
                let s_rot = edge_sigma_rot[fam_i][ei];
                let s_pq = s_sym + s_rot;
                let s_qp = s_sym - s_rot;

                let add_face = |axis: usize, idx: usize, val: f64, fx: &mut [f64], fy: &mut [f64], fz: &mut [f64]| {
                    match axis {
                        0 => fx[idx] += val,
                        1 => fy[idx] += val,
                        2 => fz[idx] += val,
                        _ => unreachable!(),
                    }
                };

                match e.kind {
                    EdgeClosureKind::Interior => {
                        let w1 = e.volume * inv_dq * s_pq;
                        add_face(p, e.fp_minus, w1, fx_out, fy_out, fz_out);
                        add_face(p, e.fp_plus, -w1, fx_out, fy_out, fz_out);
                        let w2 = e.volume * inv_dp * s_qp;
                        add_face(q, e.fq_minus, w2, fx_out, fy_out, fz_out);
                        add_face(q, e.fq_plus, -w2, fx_out, fy_out, fz_out);
                    }
                    EdgeClosureKind::DirichletQ => {
                        // gamma_1 = 2*(u_D - u_{p,-})/dq or 2*(u_{p,+} - u_D)/dq
                        let w1 = 2.0 * e.volume * inv_dq * s_pq;
                        if e.fp_minus != usize::MAX {
                            add_face(p, e.fp_minus, w1, fx_out, fy_out, fz_out);
                        } else if e.fp_plus != usize::MAX {
                            add_face(p, e.fp_plus, -w1, fx_out, fy_out, fz_out);
                        }
                        if e.fq_minus != usize::MAX && e.fq_plus != usize::MAX {
                            let w2 = e.volume * inv_dp * s_qp;
                            add_face(q, e.fq_minus, w2, fx_out, fy_out, fz_out);
                            add_face(q, e.fq_plus, -w2, fx_out, fy_out, fz_out);
                        }
                    }
                    EdgeClosureKind::DirichletP => {
                        if e.fp_minus != usize::MAX && e.fp_plus != usize::MAX {
                            let w1 = e.volume * inv_dq * s_pq;
                            add_face(p, e.fp_minus, w1, fx_out, fy_out, fz_out);
                            add_face(p, e.fp_plus, -w1, fx_out, fy_out, fz_out);
                        }
                        let w2 = 2.0 * e.volume * inv_dp * s_qp;
                        if e.fq_minus != usize::MAX {
                            add_face(q, e.fq_minus, w2, fx_out, fy_out, fz_out);
                        } else if e.fq_plus != usize::MAX {
                            add_face(q, e.fq_plus, -w2, fx_out, fy_out, fz_out);
                        }
                    }
                    EdgeClosureKind::CornerBothDirichlet => {
                        let w1 = 2.0 * e.volume * inv_dq * s_pq;
                        if e.fp_minus != usize::MAX {
                            add_face(p, e.fp_minus, w1, fx_out, fy_out, fz_out);
                        } else if e.fp_plus != usize::MAX {
                            add_face(p, e.fp_plus, -w1, fx_out, fy_out, fz_out);
                        }
                        let w2 = 2.0 * e.volume * inv_dp * s_qp;
                        if e.fq_minus != usize::MAX {
                            add_face(q, e.fq_minus, w2, fx_out, fy_out, fz_out);
                        } else if e.fq_plus != usize::MAX {
                            add_face(q, e.fq_plus, -w2, fx_out, fy_out, fz_out);
                        }
                    }
                    EdgeClosureKind::GhostQ => {
                        // gamma_1 is eliminated -> force on u_q via gamma_2 uses s_qp = s_sym - s_rot!
                        // Note: since ghost closure enforces s_sym + s_rot = sign_q * t_p^ext,
                        // s_qp automatically equals sign_q * t_p^ext - 2 * s_rot (03:518)!
                        if e.fq_minus != usize::MAX && e.fq_plus != usize::MAX {
                            let w2 = e.volume * inv_dp * s_qp;
                            add_face(q, e.fq_minus, w2, fx_out, fy_out, fz_out);
                            add_face(q, e.fq_plus, -w2, fx_out, fy_out, fz_out);
                        } else if e.fq_minus != usize::MAX {
                            // Corner with Dirichlet on p and Free on q
                            let w2 = 2.0 * e.volume * inv_dp * s_qp;
                            add_face(q, e.fq_minus, w2, fx_out, fy_out, fz_out);
                        } else if e.fq_plus != usize::MAX {
                            let w2 = 2.0 * e.volume * inv_dp * s_qp;
                            add_face(q, e.fq_plus, -w2, fx_out, fy_out, fz_out);
                        }
                        if include_static_loads && e.static_t_p_on_q != 0.0 {
                            let area_q = 2.0 * e.volume * inv_dq;
                            let fp_in = if e.fp_minus != usize::MAX { e.fp_minus } else { e.fp_plus };
                            if fp_in != usize::MAX {
                                add_face(p, fp_in, area_q * e.static_t_p_on_q, fx_out, fy_out, fz_out);
                            }
                        }
                    }
                    EdgeClosureKind::GhostP => {
                        if e.fp_minus != usize::MAX && e.fp_plus != usize::MAX {
                            let w1 = e.volume * inv_dq * s_pq;
                            add_face(p, e.fp_minus, w1, fx_out, fy_out, fz_out);
                            add_face(p, e.fp_plus, -w1, fx_out, fy_out, fz_out);
                        } else if e.fp_minus != usize::MAX {
                            let w1 = 2.0 * e.volume * inv_dq * s_pq;
                            add_face(p, e.fp_minus, w1, fx_out, fy_out, fz_out);
                        } else if e.fp_plus != usize::MAX {
                            let w1 = 2.0 * e.volume * inv_dq * s_pq;
                            add_face(p, e.fp_plus, -w1, fx_out, fy_out, fz_out);
                        }
                        if include_static_loads && e.static_t_q_on_p != 0.0 {
                            let area_p = 2.0 * e.volume * inv_dp;
                            let fq_in = if e.fq_minus != usize::MAX { e.fq_minus } else { e.fq_plus };
                            if fq_in != usize::MAX {
                                add_face(q, fq_in, area_p * e.static_t_q_on_p, fx_out, fy_out, fz_out);
                            }
                        }
                    }
                    EdgeClosureKind::CornerBothFree => {
                        if include_static_loads {
                            if e.static_t_p_on_q != 0.0 {
                                let area_q = 2.0 * e.volume * inv_dq;
                                let fp_in = if e.fp_minus != usize::MAX { e.fp_minus } else { e.fp_plus };
                                if fp_in != usize::MAX {
                                    add_face(p, fp_in, area_q * e.static_t_p_on_q, fx_out, fy_out, fz_out);
                                }
                            }
                            if e.static_t_q_on_p != 0.0 {
                                let area_p = 2.0 * e.volume * inv_dp;
                                let fq_in = if e.fq_minus != usize::MAX { e.fq_minus } else { e.fq_plus };
                                if fq_in != usize::MAX {
                                    add_face(q, fq_in, area_p * e.static_t_q_on_p, fx_out, fy_out, fz_out);
                                }
                            }
                        }
                    }
                    EdgeClosureKind::Air => {}
                }
            }
        }

        // 3. Static normal boundary tractions & body forces on active non-Dirichlet faces.
        if include_static_loads {
            let ax = self.vc * inv_dx;
            for (i, f) in self.faces_x.iter().enumerate() {
                if f.active && !f.is_dirichlet {
                    fx_out[i] += f.static_body_force + ax * f.static_normal_traction;
                } else {
                    fx_out[i] = 0.0;
                }
            }
            let ay = self.vc * inv_dy;
            for (i, f) in self.faces_y.iter().enumerate() {
                if f.active && !f.is_dirichlet {
                    fy_out[i] += f.static_body_force + ay * f.static_normal_traction;
                } else {
                    fy_out[i] = 0.0;
                }
            }
            if !is_ps2d {
                let az = self.vc * inv_dz;
                for (i, f) in self.faces_z.iter().enumerate() {
                    if f.active && !f.is_dirichlet {
                        fz_out[i] += f.static_body_force + az * f.static_normal_traction;
                    } else {
                        fz_out[i] = 0.0;
                    }
                }
            } else {
                fz_out.fill(0.0);
            }
        } else {
            // Zero out Dirichlet / air DOFs for pure linear operator K * u
            for (i, f) in self.faces_x.iter().enumerate() {
                if !f.active || f.is_dirichlet {
                    fx_out[i] = 0.0;
                }
            }
            for (i, f) in self.faces_y.iter().enumerate() {
                if !f.active || f.is_dirichlet {
                    fy_out[i] = 0.0;
                }
            }
            for (i, f) in self.faces_z.iter().enumerate() {
                if !f.active || f.is_dirichlet || is_ps2d {
                    fz_out[i] = 0.0;
                }
            }
        }
    }

    /// Compute edge symmetric elastic + anisotropic + mel stresses and rotational stresses
    /// (with exact `(1 + delta_opp)` adjoint weight for corner edges!).
    #[allow(clippy::too_many_arguments)]
    pub fn compute_stresses_from_kinematics(
        &self,
        cell_e_voigt: &[[f64; 6]],
        cell_edot_voigt: Option<&[[f64; 6]]>,
        edge_eps: &[Vec<f64>; 3],
        edge_edot: Option<&[Vec<f64>; 3]>,
        cell_mel_sym: &[[f64; 6]],
        cell_mel_rot: &[[f64; 3]],
        cell_drive_stress: Option<&[[f64; 6]]>,
        include_static_loads: bool,
        out_cell_norm: &mut [[f64; 3]],
        out_edge_sym: &mut [Vec<f64>; 3],
        out_edge_rot: &mut [Vec<f64>; 3],
    ) {
        self.compute_stresses_from_kinematics_mode(
            cell_e_voigt,
            cell_edot_voigt,
            edge_eps,
            edge_edot,
            cell_mel_sym,
            cell_mel_rot,
            cell_drive_stress,
            include_static_loads,
            ElasticStiffnessMode::Full,
            None,
            out_cell_norm,
            out_edge_sym,
            out_edge_rot,
        );
    }

    /// Extended stress assembly supporting `ElasticStiffnessMode` (`Full`, `Reduced`, `AugmentedLagrangian`)
    /// and optional mixed `u-p` hydrostatic pressure `cell_pressure` (`sigma_el = C_mode eps - p I`).
    #[allow(clippy::too_many_arguments)]
    pub fn compute_stresses_from_kinematics_mode(
        &self,
        cell_e_voigt: &[[f64; 6]],
        cell_edot_voigt: Option<&[[f64; 6]]>,
        edge_eps: &[Vec<f64>; 3],
        edge_edot: Option<&[Vec<f64>; 3]>,
        cell_mel_sym: &[[f64; 6]],
        cell_mel_rot: &[[f64; 3]],
        cell_drive_stress: Option<&[[f64; 6]]>,
        include_static_loads: bool,
        stiffness_mode: ElasticStiffnessMode,
        cell_pressure: Option<&[f64]>,
        out_cell_norm: &mut [[f64; 3]],
        out_edge_sym: &mut [Vec<f64>; 3],
        out_edge_rot: &mut [Vec<f64>; 3],
    ) {
        let n_cells = self.cell_count();
        let is_ps2d = self.layout == FdmMechanicalLayoutIR::PlaneStress2D;
        let mut cell_anis_shear = vec![[0.0_f64; 3]; n_cells]; // [yz, xz, xy]

        for c in 0..n_cells {
            let Some(mat) = self.cell_material(c) else {
                out_cell_norm[c] = [0.0; 3];
                continue;
            };
            let e = cell_e_voigt[c];
            let p_mel = cell_mel_sym[c];
            let p_drv = cell_drive_stress.map_or([0.0; 6], |d| d[c]);
            let p_load = if include_static_loads {
                self.prescribed_stress_load
            } else {
                [0.0; 6]
            };

            if is_ps2d {
                if let Some(ps) = &mat.plane_stress {
                    let th = self.theta_cell[c];
                    let ea = [e[0], e[1], e[5]];
                    let pa = [
                        p_mel[0] + p_drv[0] - p_load[0],
                        p_mel[1] + p_drv[1] - p_load[1],
                        p_mel[5] + p_drv[5] - p_load[5],
                    ];
                    let pb = [
                        p_mel[2] + p_drv[2] - p_load[2],
                        p_mel[3] + p_drv[3] - p_load[3],
                        p_mel[4] + p_drv[4] - p_load[4],
                    ];
                    let mut sa = ps.condensed_inplane_stress_theta(ea, pa, pb, th);
                    let mut shear_anis = sa[2] - ps.c_tilde_aa[2][2] * ea[2];
                    if let Some(edot_all) = cell_edot_voigt {
                        if mat.has_viscosity {
                            let ed = edot_all[c];
                            let edot_a = [ed[0], ed[1], ed[5]];
                            let sv = ps.condensed_inplane_viscous_stress(edot_a, th);
                            sa[0] += sv[0];
                            sa[1] += sv[1];
                            shear_anis += sv[2] - ps.eta_tilde_aa[2][2] * edot_a[2];
                        }
                    }
                    out_cell_norm[c] = [sa[0], sa[1], 0.0];
                    // Subtract native edge diagonal C_tilde_66 & eta_tilde_66 so edge carries native shear
                    // (eliminating checkerboard modes!) while cell carries off-diagonal + mel + drive!
                    cell_anis_shear[c] = [0.0, 0.0, shear_anis];
                }
                continue;
            }

            let c_norm = mat.normal_stiffness_matrix(stiffness_mode);
            let p_hydro = cell_pressure.map_or(0.0, |p| p[c]);
            let mut sn = [0.0_f64; 3];
            for i in 0..3 {
                let mut s = p_mel[i] + p_drv[i] - p_load[i] - p_hydro;
                for j in 0..3 {
                    s += c_norm[i][j] * e[j];
                }
                if mat.has_anisotropic_coupling {
                    let th = self.theta_cell[c];
                    for j in 3..6 {
                        s += th * mat.delta_c_anis[i][j] * e[j];
                    }
                }
                if let Some(edot_all) = cell_edot_voigt {
                    if mat.has_viscosity {
                        let ed = edot_all[c];
                        for j in 0..3 {
                            s += mat.eta_lab[i][j] * ed[j];
                        }
                        if mat.has_anisotropic_viscosity {
                            let th = self.theta_cell[c];
                            for j in 3..6 {
                                s += th * mat.delta_eta_anis[i][j] * ed[j];
                            }
                        }
                    }
                }
                sn[i] = s;
            }
            out_cell_norm[c] = sn;

            // Cell anisotropic elastic + viscous + mel + drive shear stresses
            let mut sh = [
                p_mel[3] + p_drv[3] - p_load[3],
                p_mel[4] + p_drv[4] - p_load[4],
                p_mel[5] + p_drv[5] - p_load[5],
            ];
            if mat.has_anisotropic_coupling {
                let th = self.theta_cell[c];
                for a in 0..3 {
                    let row = a + 3;
                    let mut sum = 0.0;
                    for j in 0..6 {
                        sum += mat.delta_c_anis[row][j] * e[j];
                    }
                    sh[a] += th * sum;
                }
            }
            if let Some(edot_all) = cell_edot_voigt {
                if mat.has_anisotropic_viscosity {
                    let ed = edot_all[c];
                    let th = self.theta_cell[c];
                    for a in 0..3 {
                        let row = a + 3;
                        let mut sum = 0.0;
                        for j in 0..6 {
                            sum += mat.delta_eta_anis[row][j] * ed[j];
                        }
                        sh[a] += th * sum;
                    }
                }
            }
            cell_anis_shear[c] = sh;
        }

        // Edge stresses: native harmonic shear + adjoint cell-to-edge projection (exact 1/N_mech * V_e = V_c/4!)
        for fam_i in 0..3 {
            let edges = &self.edges[fam_i];
            out_edge_sym[fam_i].resize(edges.len(), 0.0);
            out_edge_rot[fam_i].resize(edges.len(), 0.0);
            for (ei, e) in edges.iter().enumerate() {
                if e.kind == EdgeClosureKind::Air {
                    out_edge_sym[fam_i][ei] = 0.0;
                    out_edge_rot[fam_i][ei] = 0.0;
                    continue;
                }
                let inv_n = 1.0 / (e.n_mech as f64);
                let mut sum_cell_sym = 0.0_f64;
                let mut sum_cell_rot = 0.0_f64;
                for k in 0..(e.n_mech as usize) {
                    let c = e.cells[k];
                    sum_cell_sym += cell_anis_shear[c][fam_i];
                    sum_cell_rot += cell_mel_rot[c][fam_i];
                }
                // Corner opposite-edge adjoint contribution: +(1/4)*V_c * sigma_[ab],c0 / V_e = inv_n * sigma_[ab],c0!
                for k in 0..(e.opp_corner_count as usize) {
                    let c_corner = e.opp_corner_cells[k];
                    sum_cell_rot += cell_mel_rot[c_corner][fam_i];
                }

                let mut s_sym = 2.0 * e.c_eff * edge_eps[fam_i][ei] + inv_n * sum_cell_sym;
                if let Some(edot_edges) = edge_edot {
                    if e.eta_eff > 0.0 {
                        s_sym += 2.0 * e.eta_eff * edot_edges[fam_i][ei];
                    }
                }
                out_edge_sym[fam_i][ei] = s_sym;
                // On CornerBothFree, rotation is copied from opp_edge, so corner edge carries NO independent omega_rot stress!
                out_edge_rot[fam_i][ei] = if e.kind == EdgeClosureKind::CornerBothFree {
                    0.0
                } else {
                    inv_n * sum_cell_rot
                };
            }
        }
    }

    /// Build exact diagonal of the stiffness matrix `K_elim` (for PCG Jacobi preconditioning).
    pub fn approximate_stiffness_diagonal(&self) -> (Vec<f64>, Vec<f64>, Vec<f64>) {
        self.approximate_stiffness_diagonal_mode(ElasticStiffnessMode::Full)
    }

    /// Build stiffness diagonal for the chosen `ElasticStiffnessMode` (`Full`, `Reduced`, `AugmentedLagrangian`).
    pub fn approximate_stiffness_diagonal_mode(
        &self,
        mode: ElasticStiffnessMode,
    ) -> (Vec<f64>, Vec<f64>, Vec<f64>) {
        let mut dx = vec![0.0_f64; self.n_fx];
        let mut dy = vec![0.0_f64; self.n_fy];
        let mut dz = vec![0.0_f64; self.n_fz];
        let inv_dx2 = 1.0 / (self.cell_m[0] * self.cell_m[0]);
        let inv_dy2 = 1.0 / (self.cell_m[1] * self.cell_m[1]);
        let inv_dz2 = 1.0 / (self.cell_m[2] * self.cell_m[2]);
        let is_ps2d = self.layout == FdmMechanicalLayoutIR::PlaneStress2D;

        for iz in 0..self.nz {
            for iy in 0..self.ny {
                for ix in 0..self.nx {
                    let c = self.cell_idx(ix, iy, iz);
                    let Some(mat) = self.cell_material(c) else {
                        continue;
                    };
                    let (mut c11, mut c22, mut c33) = if let Some(ps) = &mat.plane_stress {
                        (ps.c_tilde_aa[0][0], ps.c_tilde_aa[1][1], 0.0)
                    } else {
                        let cm = mat.normal_stiffness_matrix(mode);
                        (cm[0][0], cm[1][1], cm[2][2])
                    };
                    if let Some(pz) = &mat.piezoelectric {
                        if pz.eps_s[0][0] > 0.0 {
                            c11 += (pz.e_voigt[0][0] * pz.e_voigt[0][0]) / pz.eps_s[0][0];
                        }
                        if pz.eps_s[1][1] > 0.0 {
                            c22 += (pz.e_voigt[1][1] * pz.e_voigt[1][1]) / pz.eps_s[1][1];
                        }
                        if !is_ps2d && pz.eps_s[2][2] > 0.0 {
                            c33 += (pz.e_voigt[2][2] * pz.e_voigt[2][2]) / pz.eps_s[2][2];
                        }
                    }
                    let (fx0, fx1) = self.cell_normal_faces(0, ix, iy, iz);
                    dx[fx0] += self.vc * c11 * inv_dx2;
                    dx[fx1] += self.vc * c11 * inv_dx2;
                    let (fy0, fy1) = self.cell_normal_faces(1, ix, iy, iz);
                    dy[fy0] += self.vc * c22 * inv_dy2;
                    dy[fy1] += self.vc * c22 * inv_dy2;
                    if !is_ps2d {
                        let (fz0, fz1) = self.cell_normal_faces(2, ix, iy, iz);
                        dz[fz0] += self.vc * c33 * inv_dz2;
                        dz[fz1] += self.vc * c33 * inv_dz2;
                    }
                }
            }
        }
        for fam_i in 0..3 {
            let fam = match fam_i {
                0 => EdgeFamily::Yz,
                1 => EdgeFamily::Xz,
                2 => EdgeFamily::Xy,
                _ => unreachable!(),
            };
            let (p, q) = fam.axes();
            let inv_dq2 = 1.0 / (self.cell_m[q] * self.cell_m[q]);
            let inv_dp2 = 1.0 / (self.cell_m[p] * self.cell_m[p]);
            let add_diag = |axis: usize, idx: usize, v: f64, dx: &mut [f64], dy: &mut [f64], dz: &mut [f64]| {
                match axis {
                    0 => dx[idx] += v,
                    1 => dy[idx] += v,
                    2 => dz[idx] += v,
                    _ => unreachable!(),
                }
            };
            for e in &self.edges[fam_i] {
                if e.kind == EdgeClosureKind::Air {
                    continue;
                }
                let kp = e.volume * e.c_eff * inv_dq2;
                let kq = e.volume * e.c_eff * inv_dp2;
                match e.kind {
                    EdgeClosureKind::Interior => {
                        add_diag(p, e.fp_minus, kp, &mut dx, &mut dy, &mut dz);
                        add_diag(p, e.fp_plus, kp, &mut dx, &mut dy, &mut dz);
                        add_diag(q, e.fq_minus, kq, &mut dx, &mut dy, &mut dz);
                        add_diag(q, e.fq_plus, kq, &mut dx, &mut dy, &mut dz);
                    }
                    EdgeClosureKind::DirichletQ => {
                        let fp = if e.fp_minus != usize::MAX { e.fp_minus } else { e.fp_plus };
                        if fp != usize::MAX {
                            add_diag(p, fp, 4.0 * kp, &mut dx, &mut dy, &mut dz);
                        }
                        if e.fq_minus != usize::MAX && e.fq_plus != usize::MAX {
                            add_diag(q, e.fq_minus, kq, &mut dx, &mut dy, &mut dz);
                            add_diag(q, e.fq_plus, kq, &mut dx, &mut dy, &mut dz);
                        }
                    }
                    EdgeClosureKind::DirichletP => {
                        if e.fp_minus != usize::MAX && e.fp_plus != usize::MAX {
                            add_diag(p, e.fp_minus, kp, &mut dx, &mut dy, &mut dz);
                            add_diag(p, e.fp_plus, kp, &mut dx, &mut dy, &mut dz);
                        }
                        let fq = if e.fq_minus != usize::MAX { e.fq_minus } else { e.fq_plus };
                        if fq != usize::MAX {
                            add_diag(q, fq, 4.0 * kq, &mut dx, &mut dy, &mut dz);
                        }
                    }
                    EdgeClosureKind::CornerBothDirichlet => {
                        let fp = if e.fp_minus != usize::MAX { e.fp_minus } else { e.fp_plus };
                        if fp != usize::MAX {
                            add_diag(p, fp, 4.0 * kp, &mut dx, &mut dy, &mut dz);
                        }
                        let fq = if e.fq_minus != usize::MAX { e.fq_minus } else { e.fq_plus };
                        if fq != usize::MAX {
                            add_diag(q, fq, 4.0 * kq, &mut dx, &mut dy, &mut dz);
                        }
                    }
                    _ => {}
                }
            }
        }
        (dx, dy, dz)
    }

    /// Reconstruct cell-center displacements `[ux, uy, uz]` and velocities `[vx, vy, vz]`
    /// by averaging the 2 bounding faces per axis.
    pub fn reconstruct_cell_vectors(
        &self,
        fx: &[f64],
        fy: &[f64],
        fz: &[f64],
    ) -> Vec<[f64; 3]> {
        let mut out = vec![[0.0_f64; 3]; self.cell_count()];
        let is_ps2d = self.layout == FdmMechanicalLayoutIR::PlaneStress2D;
        for iz in 0..self.nz {
            for iy in 0..self.ny {
                for ix in 0..self.nx {
                    let c = self.cell_idx(ix, iy, iz);
                    if self.material_id_mask[c] == 0 {
                        continue;
                    }
                    let (x0, x1) = self.cell_normal_faces(0, ix, iy, iz);
                    let (y0, y1) = self.cell_normal_faces(1, ix, iy, iz);
                    let vx = 0.5 * (fx[x0] + fx[x1]);
                    let vy = 0.5 * (fy[y0] + fy[y1]);
                    let vz = if is_ps2d {
                        0.0
                    } else {
                        let (z0, z1) = self.cell_normal_faces(2, ix, iy, iz);
                        0.5 * (fz[z0] + fz[z1])
                    };
                    out[c] = [vx, vy, vz];
                }
            }
        }
        out
    }

    /// Compute total kinetic energy `0.5 * sum_f M_f v_f^2` [J].
    pub fn kinetic_energy(&self, vx: &[f64], vy: &[f64], vz: &[f64]) -> f64 {
        let mut ek = 0.0_f64;
        for (i, f) in self.faces_x.iter().enumerate() {
            if f.active && !f.is_dirichlet {
                ek += 0.5 * f.mass * vx[i] * vx[i];
            }
        }
        for (i, f) in self.faces_y.iter().enumerate() {
            if f.active && !f.is_dirichlet {
                ek += 0.5 * f.mass * vy[i] * vy[i];
            }
        }
        if self.layout != FdmMechanicalLayoutIR::PlaneStress2D {
            for (i, f) in self.faces_z.iter().enumerate() {
                if f.active && !f.is_dirichlet {
                    ek += 0.5 * f.mass * vz[i] * vz[i];
                }
            }
        }
        ek
    }

    /// Compute magnetic effective field `H_mel = -(1/(mu0*Ms)) * d(e_mel + e_rot)/dm` [A/m]
    /// on every mechanical cell (0 in NM/air cells).
    pub fn compute_h_mel_on_mech_grid(
        &self,
        m_mech: &[[f64; 3]],
        ani_mech: &[CellMagneticAnisotropy],
        cell_e_voigt: &[[f64; 6]],
        cell_omega: &[[f64; 3]],
        out_h_mel: &mut Vec<[f64; 3]>,
    ) -> f64 {
        self.compute_h_mel_on_mech_grid_with_drives(
            m_mech,
            ani_mech,
            cell_e_voigt,
            cell_omega,
            None,
            true,
            out_h_mel,
        )
    }

    /// Compute `H_mel` including `cell_drive_stress` and `prescribed_stress_load` inside
    /// `PlaneStress2D` out-of-plane strain reconstruction `e_b* = -C_bb^{-1}(C_ba e_a + p_b)`.
    #[allow(clippy::too_many_arguments)]
    pub fn compute_h_mel_on_mech_grid_with_drives(
        &self,
        m_mech: &[[f64; 3]],
        ani_mech: &[CellMagneticAnisotropy],
        cell_e_voigt: &[[f64; 6]],
        cell_omega: &[[f64; 3]],
        cell_drive_stress: Option<&[[f64; 6]]>,
        include_static_loads: bool,
        out_h_mel: &mut Vec<[f64; 3]>,
    ) -> f64 {
        out_h_mel.resize(self.cell_count(), [0.0; 3]);
        let mut total_e_mel = 0.0_f64;
        let is_ps2d = self.layout == FdmMechanicalLayoutIR::PlaneStress2D;
        let p_load = if include_static_loads {
            self.prescribed_stress_load
        } else {
            [0.0; 6]
        };
        for c in 0..self.cell_count() {
            let Some(mat) = self.cell_material(c) else {
                out_h_mel[c] = [0.0; 3];
                continue;
            };
            if !mat.is_ferromagnet || ani_mech[c].ms <= 0.0 {
                out_h_mel[c] = [0.0; 3];
                continue;
            }
            let m = m_mech[c];
            let mut e_v = cell_e_voigt[c];
            if is_ps2d {
                if let Some(ps) = &mat.plane_stress {
                    let p_mel = mat.symmetric_mel_stress_lab(m);
                    let p_drv = cell_drive_stress.map_or([0.0; 6], |d| d[c]);
                    let ea = [e_v[0], e_v[1], e_v[5]];
                    let pb = [
                        p_mel[2] + p_drv[2] - p_load[2],
                        p_mel[3] + p_drv[3] - p_load[3],
                        p_mel[4] + p_drv[4] - p_load[4],
                    ];
                    let eb = ps.reconstruct_eb(ea, pb);
                    e_v[2] = eb[0];
                    e_v[3] = eb[1];
                    e_v[4] = eb[2];
                }
            }
            let (e_sym, _, de_sym_dm) = mat.eval_symmetric_mel(m, e_v);
            let (e_rot, _, de_rot_dm) = if mat.include_lattice_rotation && self.include_lattice_rotation {
                eval_melcher_rotational_o2(m, cell_omega[c], &ani_mech[c])
            } else {
                (0.0, [0.0; 3], [0.0; 3])
            };
            let (e_shape, _, _, de_shape_dm) = if mat.include_shape_rotation {
                eval_shape_rotation_o2(m, e_v, cell_omega[c], mat.shape_normal, ani_mech[c].ms)
            } else {
                (0.0, [0.0; 6], [0.0; 3], [0.0; 3])
            };
            total_e_mel += self.vc * (e_sym + e_rot + e_shape);
            let inv = -1.0 / (MU0 * ani_mech[c].ms);
            out_h_mel[c] = [
                inv * (de_sym_dm[0] + de_rot_dm[0] + de_shape_dm[0]),
                inv * (de_sym_dm[1] + de_rot_dm[1] + de_shape_dm[1]),
                inv * (de_sym_dm[2] + de_rot_dm[2] + de_shape_dm[2]),
            ];
        }
        total_e_mel
    }

    /// Accumulate exact variational multilayer `H_mel` directly into every native magnetic layer
    /// and return `(total_e_mel, cell_eden_mel)` satisfying exact discrete adjointness `< 1e-15`
    /// for arbitrary partial-fill (`0 < f_c <= 1`) and overlapping heterogeneous layers!
    #[allow(clippy::too_many_arguments)]
    pub fn accumulate_h_mel_multilayer(
        &self,
        table: &MultilayerOverlapTable,
        layer_ms: &[&[[f64; 3]]],
        cell_e_voigt: &[[f64; 6]],
        cell_omega: &[[f64; 3]],
        cell_drive_stress: Option<&[[f64; 6]]>,
        include_static_loads: bool,
        layer_h_out: Option<&mut [&mut [[f64; 3]]]>,
        cell_eden_mel_out: Option<&mut [f64]>,
    ) -> f64 {
        self.accumulate_multilayer_mel_outputs(table, layer_ms, cell_e_voigt, cell_omega,
            cell_drive_stress, include_static_loads, layer_h_out, cell_eden_mel_out, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn accumulate_multilayer_mel_outputs(
        &self,
        table: &MultilayerOverlapTable,
        layer_ms: &[&[[f64; 3]]],
        cell_e_voigt: &[[f64; 6]],
        cell_omega: &[[f64; 3]],
        cell_drive_stress: Option<&[[f64; 6]]>,
        include_static_loads: bool,
        mut layer_h_out: Option<&mut [&mut [[f64; 3]]]>,
        mut cell_eden_mel_out: Option<&mut [f64]>,
        mut layer_eden_mel: Option<&mut [Vec<f64>]>,
    ) -> f64 {
        let mut total_e_mel = 0.0_f64;
        let is_ps2d = self.layout == FdmMechanicalLayoutIR::PlaneStress2D;
        let p_load = if include_static_loads {
            self.prescribed_stress_load
        } else {
            [0.0; 6]
        };
        let mag_src = MechanicalMagneticSource::Multilayer { table, layer_ms };
        let inv_vc = 1.0 / self.vc;

        for c in 0..self.cell_count() {
            if let Some(ref mut ed) = cell_eden_mel_out {
                ed[c] = 0.0;
            }
            let Some(mat) = self.cell_material(c) else {
                continue;
            };
            if !mat.is_ferromagnet || table.cell_overlaps[c].is_empty() {
                continue;
            }
            let mut e_v = cell_e_voigt[c];
            if is_ps2d {
                if let Some(ps) = &mat.plane_stress {
                    let p_mel = mag_src.cell_symmetric_mel_stress(self, c);
                    let p_drv = cell_drive_stress.map_or([0.0; 6], |d| d[c]);
                    let ea = [e_v[0], e_v[1], e_v[5]];
                    let pb = [
                        p_mel[2] + p_drv[2] - p_load[2],
                        p_mel[3] + p_drv[3] - p_load[3],
                        p_mel[4] + p_drv[4] - p_load[4],
                    ];
                    let eb = ps.reconstruct_eb(ea, pb);
                    e_v[2] = eb[0];
                    e_v[3] = eb[1];
                    e_v[4] = eb[2];
                }
            }
            let mut cell_e = 0.0_f64;
            for ov in &table.cell_overlaps[c] {
                let ani = &table.layer_anis[ov.layer][ov.native_idx];
                if ani.ms <= 0.0 {
                    continue;
                }
                let m = layer_ms[ov.layer][ov.native_idx];
                let (e_sym, _, de_sym_dm) = mat.eval_symmetric_mel(m, e_v);
                let (e_rot, _, de_rot_dm) =
                    if mat.include_lattice_rotation && self.include_lattice_rotation {
                        eval_melcher_rotational_o2(m, cell_omega[c], ani)
                    } else {
                        (0.0, [0.0; 3], [0.0; 3])
                    };
                let (e_shape, _, _, de_shape_dm) = if mat.include_shape_rotation {
                    eval_shape_rotation_o2(m, e_v, cell_omega[c], mat.shape_normal, ani.ms)
                } else {
                    (0.0, [0.0; 6], [0.0; 3], [0.0; 3])
                };
                let overlap_energy = ov.overlap_vol * (e_sym + e_rot + e_shape);
                cell_e += overlap_energy;
                if let Some(densities) = layer_eden_mel.as_deref_mut() {
                    densities[ov.layer][ov.native_idx] += overlap_energy / table.layer_native_volumes[ov.layer];
                }
                if let Some(ref mut h_layers) = layer_h_out {
                    let v_nat = table.layer_native_volumes[ov.layer];
                    let factor = -ov.overlap_vol / (MU0 * ani.ms * v_nat);
                    let dst = &mut h_layers[ov.layer][ov.native_idx];
                    dst[0] += factor * (de_sym_dm[0] + de_rot_dm[0] + de_shape_dm[0]);
                    dst[1] += factor * (de_sym_dm[1] + de_rot_dm[1] + de_shape_dm[1]);
                    dst[2] += factor * (de_sym_dm[2] + de_rot_dm[2] + de_shape_dm[2]);
                }
            }
            total_e_mel += cell_e;
            if let Some(ref mut ed) = cell_eden_mel_out {
                ed[c] = cell_e * inv_vc;
            }
        }
        total_e_mel
    }
}

/// Helper to build exact localized interface stabilizer `theta_c` directly from a grid & stiffness table
/// (matching `0710` §2.1 and audit `06 §1.1` + `07 §4 P1.3`).
pub fn compute_localized_interface_theta(
    c_cell: &[[f64; 6]; 6],
    c_shear_harm_min: [f64; 3],
) -> f64 {
    let eps_tol = 1.0e-12 * (c_cell[3][3] + c_cell[4][4] + c_cell[5][5]).max(1.0);
    // Homogeneous cells and 1-cell soft layers keep theta_c == 1.0 unconditionally!
    if c_shear_harm_min[0] >= c_cell[3][3] - eps_tol
        && c_shear_harm_min[1] >= c_cell[4][4] - eps_tol
        && c_shear_harm_min[2] >= c_cell[5][5] - eps_tol
    {
        return 1.0;
    }
    let mut c_diag_harm = [[0.0_f64; 6]; 6];
    let mut delta_anis = [[0.0_f64; 6]; 6];
    for i in 0..3 {
        for j in 0..3 {
            c_diag_harm[i][j] = c_cell[i][j];
        }
    }
    for a in 0..3 {
        c_diag_harm[3 + a][3 + a] = c_shear_harm_min[a];
    }
    for i in 0..6 {
        for j in 0..6 {
            let is_ortho = (i < 3 && j < 3) || (i >= 3 && i == j);
            if !is_ortho {
                delta_anis[i][j] = c_cell[i][j];
            }
        }
    }
    let lam_min_c = symmetric_eigenvalues_6x6(*c_cell)[0];
    let lam_min_d = symmetric_eigenvalues_6x6(c_diag_harm)[0];
    let mu_spd = lam_min_c.min(0.05 * lam_min_d).max(0.0);

    let is_feasible = |theta: f64| -> bool {
        let mut mat = c_diag_harm;
        for i in 0..6 {
            for j in 0..6 {
                mat[i][j] += theta * delta_anis[i][j];
            }
        }
        symmetric_eigenvalues_6x6(mat)[0] >= mu_spd - 1.0e-15 * lam_min_d.max(1.0)
    };
    if is_feasible(1.0) {
        return 1.0;
    }
    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    for _ in 0..64 {
        let mid = 0.5 * (lo + hi);
        if is_feasible(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

/// Map material object IDs to cell index lists (used by drives and per-object ABL).
pub fn object_cell_bounds(grid: &StaggeredVirieuxGrid) -> HashMap<String, ([f64; 3], [f64; 3])> {
    let mut bounds: HashMap<String, ([f64; 3], [f64; 3])> = HashMap::new();
    for iz in 0..grid.nz {
        for iy in 0..grid.ny {
            for ix in 0..grid.nx {
                let c = grid.cell_idx(ix, iy, iz);
                let Some(mat) = grid.cell_material(c) else {
                    continue;
                };
                let lo = [
                    grid.origin[0] + ix as f64 * grid.cell_m[0],
                    grid.origin[1] + iy as f64 * grid.cell_m[1],
                    grid.origin[2] + iz as f64 * grid.cell_m[2],
                ];
                let hi = [
                    lo[0] + grid.cell_m[0],
                    lo[1] + grid.cell_m[1],
                    lo[2] + grid.cell_m[2],
                ];
                for key in [&mat.object_id, &mat.geometry_name] {
                    let entry = bounds
                        .entry(key.clone())
                        .or_insert(([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]));
                    for a in 0..3 {
                        entry.0[a] = entry.0[a].min(lo[a]);
                        entry.1[a] = entry.1[a].max(hi[a]);
                    }
                }
            }
        }
    }
    bounds
}
