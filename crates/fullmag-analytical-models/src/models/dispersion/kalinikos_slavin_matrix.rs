//! Kalinikos & Slavin (1986) multi-mode dipole-exchange hybridization matrix model.
//!
//! Solves the full `2N × 2N` coupled dipole-exchange symplectic eigenvalue problem
//! retaining all off-diagonal dipolar matrix elements `P_{nn'}` (same parity) and
//! `Q_{nn'}` (opposite parity), reproducing genuine DE–PSSW avoided crossings and
//! arbitrary Smit–Beljers magnetization tilt.
//!
//! Primary references:
//! - B. A. Kalinikos & A. N. Slavin, "Theory of dipole-exchange spin wave spectrum for
//!   ferromagnetic films with mixed exchange boundary conditions",
//!   J. Phys. C: Solid State Phys. 19, 7013–7033 (1986), Eqs. (16)–(30),
//!   doi:10.1088/0022-3719/19/35/014.
//! - J.-H. Moon et al., Phys. Rev. B 88, 184404 (2013), doi:10.1103/PhysRevB.88.184404.

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::{PI, SQRT_2};

use crate::compatibility::{
    ApplicabilityStatus, ImplementationValidationStatus, SimulationApplicabilityReport,
    SimulationContextMetadata,
};
use crate::manifest::{
    AnalyticalModelCategory, AnalyticalModelError, AnalyticalModelManifest, EquationDoc,
    ModelCapabilities, ModelDocumentation, ModelExtensionDescriptor, ModelFormulationDescriptor,
    ParameterDescriptor, PresetReferencePoint, PublicationCitation, PublicationPreset,
    ScientificModelProvenance,
};
use crate::models::dispersion::kalinikos_slavin::{
    default_k2d_axis, default_k_axis, dmi_shift_hz, solve_thin_film_equilibrium_fields,
    ThinFilmEquilibrium,
};
use crate::models::dispersion::symplectic::{solve_symplectic_hermitian, solve_symplectic_real};
use crate::models::fmr::kittel::{DEFAULT_GAMMA_OVER_2PI_HZ_PER_T, MU0};
use crate::quantities::{
    build_axis_sample_ids, build_sample_ids, AnalyticalQuantityKind, AxisSamplingSpec,
    EvaluateRequest, EvaluateResult, EvaluatedBranch, EvaluatedGrid2D, EvaluatedQuantityPayload,
    SamplingSpec,
};
use crate::registry::AnalyticalModel;

pub const KS_MATRIX_MODEL_ID: &str = "dispersion.kalinikos_slavin_matrix";
pub const KS_MATRIX_MODEL_VERSION: &str = "1.0.0";

pub const FORMULATION_MATRIX_UNPINNED: &str = "matrix_unpinned";
pub const FORMULATION_MATRIX_PINNED: &str = "matrix_pinned";

pub const EFFECT_PERPENDICULAR_PMA: &str = "perpendicular_pma";
pub const EFFECT_UNIAXIAL_IN_PLANE: &str = "uniaxial_in_plane_anisotropy";
pub const EFFECT_OBLIQUE_TILT: &str = "oblique_field_tilt";
pub const EFFECT_INTERFACIAL_DMI: &str = "interfacial_dmi";
pub const EFFECT_BULK_DMI: &str = "bulk_dmi";

pub struct KalinikosSlavinMatrixModel;

#[derive(Debug, Clone, Copy)]
struct KsMatrixParams {
    ms: f64,
    aex: f64,
    gamma_over_2pi: f64,
    b_ext: f64,
    thickness_m: f64,
    basis_modes: usize,
    propagation_angle_rad: f64,
    ku_in_plane: f64,
    ku_perp: f64,
    theta_h_rad: f64,
    phi_h_rad: f64,
    d_ind: f64,
    d_bulk: f64,
    pinned: bool,
}

impl KsMatrixParams {
    fn from_resolved(
        formulation_id: &str,
        params: &BTreeMap<String, f64>,
        effects: &BTreeSet<&str>,
        sampling_angle_rad: Option<f64>,
    ) -> Self {
        let use_in_plane = effects.contains(EFFECT_UNIAXIAL_IN_PLANE);
        let use_pma = effects.contains(EFFECT_PERPENDICULAR_PMA);
        let use_oblique = effects.contains(EFFECT_OBLIQUE_TILT);
        let use_idmi = effects.contains(EFFECT_INTERFACIAL_DMI);
        let use_bdmi = effects.contains(EFFECT_BULK_DMI);
        let basis_modes = (params["basis_modes"].round() as usize).clamp(2, 16);
        Self {
            ms: params["Ms"],
            aex: params["Aex"],
            gamma_over_2pi: params["gamma_over_2pi"],
            b_ext: params["B_ext"],
            thickness_m: params["thickness_m"],
            basis_modes,
            propagation_angle_rad: sampling_angle_rad
                .unwrap_or_else(|| params["propagation_angle_deg"].to_radians()),
            ku_in_plane: if use_in_plane {
                params["Ku_in_plane"]
            } else {
                0.0
            },
            ku_perp: if use_pma { params["Ku_perp"] } else { 0.0 },
            theta_h_rad: if use_oblique {
                params["field_polar_angle_deg"].to_radians()
            } else {
                0.5 * PI
            },
            phi_h_rad: if use_oblique {
                params["field_azimuth_deg"].to_radians()
            } else {
                0.0
            },
            d_ind: if use_idmi { params["D_ind"] } else { 0.0 },
            d_bulk: if use_bdmi { params["D_bulk"] } else { 0.0 },
            pinned: formulation_id == FORMULATION_MATRIX_PINNED,
        }
    }
}

/// Computes exact Kalinikos–Slavin (1986) Eqs. (27–28) symmetric `P_{nm}` and
/// skew-symmetric `Q_{nm}` dipolar coupling matrices for `N` basis states.
///
/// Matches the exact 2D integral definitions over `z, z' ∈ [-d/2, +d/2]`:
/// - `P_{nm} = ∬ Φ_n(z) Φ_m(z') (k/2) exp(-k|z - z'|) dz dz'`
/// - `Q_{nm} = ∬ Φ_n(z) Φ_m(z') (k/2) sgn(z - z') exp(-k|z - z'|) dz dz'`
pub fn kalinikos_slavin_pq_matrices(
    k_abs: f64,
    thickness_m: f64,
    n_modes: usize,
    pinned: bool,
) -> (Vec<f64>, Vec<Vec<f64>>, Vec<Vec<f64>>) {
    let kd = k_abs * thickness_m;
    let k2 = k_abs * k_abs;
    let kappa: Vec<f64> = (0..n_modes)
        .map(|n| ((if pinned { n + 1 } else { n }) as f64) * PI / thickness_m)
        .collect();
    let mut p = vec![vec![0.0_f64; n_modes]; n_modes];
    let mut q = vec![vec![0.0_f64; n_modes]; n_modes];

    if pinned {
        for n in 0..n_modes {
            let mode_num = n + 1;
            let kn = kappa[n];
            let kn2 = kn * kn;
            let sign_p = if mode_num % 2 == 0 { 1.0 } else { -1.0 };
            for m in 0..n_modes {
                let km = kappa[m];
                let km2 = km * km;
                let denom = (thickness_m * (k2 + kn2) * (k2 + km2)).max(1e-30);
                if (n + m) % 2 == 0 {
                    let diag = if n == m {
                        k2 / (k2 + kn2).max(1e-30)
                    } else {
                        0.0
                    };
                    let surf = if kd < 1e-9 {
                        0.0
                    } else {
                        (2.0 * k_abs * kn * km / denom) * (1.0 - sign_p * (-kd).exp())
                    };
                    p[n][m] = if n == m {
                        (diag + surf).clamp(0.0, 1.0)
                    } else {
                        surf
                    };
                } else if kd >= 1e-9 {
                    let pref = 2.0 * k_abs * kn * km / denom;
                    // Exact integral sign matches Q_{nm} = ∬ Φ_n(z) Φ_m(z') (k/2) sgn(z-z') e^{-k|z-z'|}.
                    q[n][m] =
                        -pref * ((2.0 * k2 + kn2 + km2) / (kn2 - km2) + sign_p * (-kd).exp());
                }
            }
        }
    } else {
        for n in 0..n_modes {
            let cn = if n == 0 { 1.0 } else { SQRT_2 };
            let kn = kappa[n];
            let kn2 = kn * kn;
            let sign_n = if n % 2 == 0 { 1.0 } else { -1.0 };
            for m in 0..n_modes {
                let cm = if m == 0 { 1.0 } else { SQRT_2 };
                let km = kappa[m];
                let km2 = km * km;
                if n == m {
                    if n == 0 {
                        p[n][m] = if kd < 1e-4 {
                            kd * (0.5 + kd * (-1.0 / 6.0 + kd * (1.0 / 24.0 - kd / 120.0)))
                        } else {
                            1.0 + (-kd).exp_m1() / kd
                        };
                    } else if kd >= 1e-9 {
                        let frac = k2 / (k2 + kn2).max(1e-30);
                        let surf = (2.0 * frac / kd) * (1.0 - sign_n * (-kd).exp());
                        p[n][m] = (frac * (1.0 - surf)).clamp(0.0, 1.0);
                    }
                } else if (n + m) % 2 == 0 {
                    if kd >= 1e-9 {
                        let fn_k = k2 / (k2 + kn2).max(1e-30);
                        let fm_k = k2 / (k2 + km2).max(1e-30);
                        p[n][m] = -fn_k * fm_k * (cn * cm / kd) * (1.0 - sign_n * (-kd).exp());
                    }
                } else if kd >= 1e-9 {
                    let denom_t1 = thickness_m * (k2 + kn2) * (kn2 - km2);
                    let t1 = if denom_t1.abs() > 1e-30 {
                        (2.0 * k_abs * kn2) / denom_t1
                    } else {
                        0.0
                    };
                    let t2 = (k_abs * k2 * (1.0 + sign_n * (-kd).exp()))
                        / (thickness_m * (k2 + kn2) * (k2 + km2)).max(1e-30);
                    q[n][m] = -cn * cm * (t1 - t2);
                }
            }
        }
    }

    (kappa, p, q)
}

/// Evaluates all `N` hybridized spin-wave eigenfrequencies [Hz] (sorted ascending)
/// at in-plane wavevector `(kx, ky)` [rad/m].
pub fn evaluate_ks_matrix_branches_hz(
    ms: f64,
    aex: f64,
    gamma_over_2pi: f64,
    thickness_m: f64,
    n_modes: usize,
    pinned: bool,
    d_ind: f64,
    d_bulk: f64,
    eq: &ThinFilmEquilibrium,
    kx: f64,
    ky: f64,
) -> Vec<f64> {
    let k2 = kx * kx + ky * ky;
    let k_abs = k2.sqrt();
    let f_m = gamma_over_2pi * MU0 * ms;
    let alpha_ex = (2.0 * aex) / (MU0 * ms * ms);
    let (kappa, p_mat, q_mat) = kalinikos_slavin_pq_matrices(k_abs, thickness_m, n_modes, pinned);
    let dmi = dmi_shift_hz(gamma_over_2pi, ms, eq.m0, d_ind, d_bulk, kx, ky);

    if k_abs < 1e-12 {
        let mut out: Vec<f64> = (0..n_modes)
            .map(|n| {
                let ex = f_m * alpha_ex * kappa[n] * kappa[n];
                let f11 = gamma_over_2pi * eq.b11_t + ex;
                let f22 = gamma_over_2pi * eq.b22_t + ex;
                let f12 = gamma_over_2pi * eq.b12_t;
                let det = f11 * f22 - f12 * f12;
                let f_sym = if det > 0.0 && (f11 + f22) > 0.0 {
                    det.sqrt()
                } else {
                    0.0
                };
                (f_sym + dmi).max(0.0)
            })
            .collect();
        out.sort_by(|a, b| a.total_cmp(b));
        return out;
    }

    let khx = kx / k_abs;
    let khy = ky / k_abs;
    let e1_k = eq.e1[0] * khx + eq.e1[1] * khy;
    let e2_k = eq.e2[0] * khx + eq.e2[1] * khy;
    let e1_z = eq.e1[2];
    let e2_z = eq.e2[2];

    let dim = 2 * n_modes;
    // Fast real symplectic path when e1_z*e1_k, e2_z*e2_k, and real C block vanish (pure in-plane equilibrium)
    let is_pure_real_symplectic = eq.b12_t.abs() < 1e-12
        && (e1_k * e2_k - e1_z * e2_z).abs() < 1e-12
        && (e1_z * e1_k).abs() < 1e-12
        && (e2_z * e2_k).abs() < 1e-12;

    let pairs = if is_pure_real_symplectic {
        let a_coeff = e1_k * e1_k - e1_z * e1_z;
        let b_coeff = e2_k * e2_k - e2_z * e2_z;
        let q_coeff = -(e1_z * e2_k + e1_k * e2_z);
        let mut h_real = vec![vec![0.0_f64; dim]; dim];
        for n in 0..n_modes {
            let ex = f_m * alpha_ex * (k2 + kappa[n] * kappa[n]);
            for m in 0..n_modes {
                let dg = if n == m { 1.0 } else { 0.0 };
                let pnm = p_mat[n][m];
                let qnm = q_mat[n][m];
                h_real[n][m] = dg * (gamma_over_2pi * eq.b11_t + ex) + f_m * pnm * a_coeff;
                h_real[n_modes + n][n_modes + m] =
                    dg * (gamma_over_2pi * eq.b22_t + ex) + f_m * pnm * b_coeff;
                // Under (u1, i*u2), H_{1,2}^{real} = +Im(H_{1,2}^{Herm}) = f_m * q_coeff * Q_{nm}.
                // Since Q^T = -Q, H_{2,1}^{real} = (H_{1,2}^{real})^T = -f_m * q_coeff * Q_{nm}.
                let c_val = f_m * q_coeff * qnm;
                h_real[n][n_modes + m] = c_val;
                h_real[n_modes + m][n] = c_val;
            }
        }
        solve_symplectic_real(&h_real, n_modes)
    } else {
        let a_p = e1_k * e1_k - e1_z * e1_z;
        let b_p = e2_k * e2_k - e2_z * e2_z;
        let c_p = e1_k * e2_k - e1_z * e2_z;
        let a_q = -2.0 * e1_z * e1_k;
        let b_q = -2.0 * e2_z * e2_k;
        let c_q = -(e1_z * e2_k + e1_k * e2_z);

        let mut hr = vec![vec![0.0_f64; dim]; dim];
        let mut hi = vec![vec![0.0_f64; dim]; dim];
        for n in 0..n_modes {
            let ex = f_m * alpha_ex * (k2 + kappa[n] * kappa[n]);
            for m in 0..n_modes {
                let dg = if n == m { 1.0 } else { 0.0 };
                let pnm = p_mat[n][m];
                let qnm = q_mat[n][m];
                hr[n][m] = dg * (gamma_over_2pi * eq.b11_t + ex) + f_m * pnm * a_p;
                hi[n][m] = f_m * qnm * a_q;
                hr[n_modes + n][n_modes + m] =
                    dg * (gamma_over_2pi * eq.b22_t + ex) + f_m * pnm * b_p;
                hi[n_modes + n][n_modes + m] = f_m * qnm * b_q;
                let cr = dg * (gamma_over_2pi * eq.b12_t) + f_m * pnm * c_p;
                let ci = f_m * qnm * c_q;
                hr[n][n_modes + m] = cr;
                hi[n][n_modes + m] = ci;
                // Strictly Hermitian: H[N+m, n] = conj(H[n, N+m])
                hr[n_modes + m][n] = cr;
                hi[n_modes + m][n] = -ci;
            }
        }
        solve_symplectic_hermitian(&hr, &hi, n_modes)
    };

    if let Some(eigenpairs) = pairs {
        let mut freqs: Vec<f64> = eigenpairs
            .into_iter()
            .map(|p| (p.freq_hz + dmi).max(0.0))
            .collect();
        freqs.sort_by(|a, b| a.total_cmp(b));
        return freqs;
    }

    // Diagonal fallback only at soft-mode / non-positive-definite points
    let mut fallback: Vec<f64> = (0..n_modes)
        .map(|n| {
            let ex = f_m * alpha_ex * (k2 + kappa[n] * kappa[n]);
            let pnn = p_mat[n][n];
            let f11 = gamma_over_2pi * eq.b11_t + ex + f_m * pnn * (e1_k * e1_k - e1_z * e1_z);
            let f22 = gamma_over_2pi * eq.b22_t + ex + f_m * pnn * (e2_k * e2_k - e2_z * e2_z);
            let f12 = gamma_over_2pi * eq.b12_t + f_m * pnn * (e1_k * e2_k - e1_z * e2_z);
            let det = f11 * f22 - f12 * f12;
            let f_sym = if det > 0.0 && (f11 + f22) > 0.0 {
                det.sqrt()
            } else {
                0.0
            };
            (f_sym + dmi).max(0.0)
        })
        .collect();
    fallback.sort_by(|a, b| a.total_cmp(b));
    fallback
}

fn ks_matrix_branch_id(pinned: bool, mode_idx: usize) -> String {
    let tag = if pinned { "pinned" } else { "unpinned" };
    format!("ks-mat-{tag}-m{mode_idx}")
}

fn ks_matrix_mode_id(pinned: bool, mode_idx: usize) -> String {
    let tag = if pinned { "pinned" } else { "unpinned" };
    format!("ks-hybrid-{tag}-m{mode_idx}")
}

fn resolve_matrix_output_modes(
    sampling: &SamplingSpec,
    basis_modes: usize,
) -> Result<Vec<usize>, AnalyticalModelError> {
    if let Some(max_modes) = sampling.max_modes {
        if max_modes == 0 || max_modes > basis_modes {
            return Err(AnalyticalModelError::InvalidParameter(format!(
                "sampling.max_modes ({max_modes}) must be in 1..={basis_modes} (basis_modes)"
            )));
        }
        let start = sampling.mode_index.unwrap_or(0);
        if start + max_modes > basis_modes {
            return Err(AnalyticalModelError::InvalidParameter(format!(
                "requested mode range {start}..{} exceeds basis_modes ({basis_modes})",
                start + max_modes
            )));
        }
        return Ok((start..start + max_modes).collect());
    }
    if let Some(idx) = sampling.mode_index {
        if idx >= basis_modes {
            return Err(AnalyticalModelError::InvalidParameter(format!(
                "sampling.mode_index ({idx}) must be < basis_modes ({basis_modes})"
            )));
        }
        return Ok(vec![idx]);
    }
    // By default expose lowest 2 hybridized branches so DE-PSSW avoided crossings are directly visible.
    Ok((0..basis_modes.min(2)).collect())
}

impl AnalyticalModel for KalinikosSlavinMatrixModel {
    fn manifest(&self) -> AnalyticalModelManifest {
        let make_params = |ms: f64,
                           aex: f64,
                           b_ext: f64,
                           d: f64,
                           n_basis: f64,
                           prop_deg: f64,
                           theta_h_deg: f64|
         -> BTreeMap<String, f64> {
            let mut m = BTreeMap::new();
            m.insert("Ms".into(), ms);
            m.insert("Aex".into(), aex);
            m.insert("gamma_over_2pi".into(), DEFAULT_GAMMA_OVER_2PI_HZ_PER_T);
            m.insert("B_ext".into(), b_ext);
            m.insert("thickness_m".into(), d);
            m.insert("basis_modes".into(), n_basis);
            m.insert("propagation_angle_deg".into(), prop_deg);
            m.insert("Ku_in_plane".into(), 0.0);
            m.insert("Ku_perp".into(), 0.0);
            m.insert("field_polar_angle_deg".into(), theta_h_deg);
            m.insert("field_azimuth_deg".into(), 0.0);
            m.insert("D_ind".into(), 0.0);
            m.insert("D_bulk".into(), 0.0);
            m
        };

        let preset_py_crossing = make_params(800.0e3, 13.0e-12, 0.10, 100.0e-9, 6.0, 90.0, 90.0);
        let preset_py_pinned = make_params(800.0e3, 13.0e-12, 0.10, 80.0e-9, 6.0, 90.0, 90.0);
        let preset_yig_oblique = make_params(140.0e3, 3.7e-12, 0.20, 200.0e-9, 4.0, 90.0, 45.0);

        let b_unp_0 = ks_matrix_branch_id(false, 0);
        let m_unp_0 = ks_matrix_mode_id(false, 0);
        let b_unp_1 = ks_matrix_branch_id(false, 1);
        let m_unp_1 = ks_matrix_mode_id(false, 1);
        let b_pin_0 = ks_matrix_branch_id(true, 0);
        let m_pin_0 = ks_matrix_mode_id(true, 0);

        AnalyticalModelManifest {
            model_id: KS_MATRIX_MODEL_ID.into(),
            model_version: KS_MATRIX_MODEL_VERSION.into(),
            contract_version: crate::ANALYTICAL_CONTRACT_VERSION.into(),
            title: "Kalinikos–Slavin (1986) Multi-Mode Hybridization Matrix".into(),
            short_title: "KS Matrix (N-mode)".into(),
            category: AnalyticalModelCategory::SpinWaveDispersion,
            summary: "Full 2N×2N symplectic dipole-exchange dispersion solver retaining all off-diagonal P_nn' and Q_nn' dipolar couplings, reproducing genuine DE–PSSW avoided crossings and oblique-field hybridization.".into(),
            formulations: vec![
                ModelFormulationDescriptor {
                    id: FORMULATION_MATRIX_UNPINNED.into(),
                    label: "Matrix · Totally unpinned spins".into(),
                    description: "Kalinikos–Slavin (1986) Eqs. (16)–(28) in the cosine PSSW basis (κ_n = nπ/d, n = 0..N-1) with exact P_{nn'} and Q_{nn'} hybridization.".into(),
                    equation_latex: r"\omega\,\mathbf{u} = \boldsymbol{\Sigma}\,\mathbf{H}_{2N}\!\left(P_{nn'}, Q_{nn'}\right)\mathbf{u}, \qquad \kappa_n = \frac{n\pi}{d}".into(),
                    is_default: true,
                },
                ModelFormulationDescriptor {
                    id: FORMULATION_MATRIX_PINNED.into(),
                    label: "Matrix · Totally pinned spins".into(),
                    description: "Kalinikos–Slavin (1986) Eqs. (16)–(27) in the totally pinned sine PSSW basis (κ_n = (n+1)π/d, n = 0..N-1).".into(),
                    equation_latex: r"\omega\,\mathbf{u} = \boldsymbol{\Sigma}\,\mathbf{H}_{2N}^{\mathrm{pinned}}\!\left(P_{nn'}, Q_{nn'}\right)\mathbf{u}, \qquad \kappa_n = \frac{(n+1)\pi}{d}".into(),
                    is_default: false,
                },
            ],
            extensions: vec![
                ModelExtensionDescriptor {
                    id: EFFECT_PERPENDICULAR_PMA.into(),
                    label: "Perpendicular anisotropy (PMA)".into(),
                    description: "Uniaxial out-of-plane anisotropy K_u⊥ along film normal ẑ.".into(),
                    default_enabled: false,
                    parameter_ids: vec!["Ku_perp".into()],
                    allowed_formulations: vec![],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_UNIAXIAL_IN_PLANE.into(),
                    label: "In-plane uniaxial anisotropy".into(),
                    description: "In-plane easy-axis anisotropy K_u∥ along x̂.".into(),
                    default_enabled: false,
                    parameter_ids: vec!["Ku_in_plane".into()],
                    allowed_formulations: vec![],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_OBLIQUE_TILT.into(),
                    label: "Oblique field & Smit–Beljers tilt".into(),
                    description: "Full 2N×2N Hermitian symplectic hybridization at arbitrary equilibrium tilt θ_M.".into(),
                    default_enabled: false,
                    parameter_ids: vec!["field_polar_angle_deg".into(), "field_azimuth_deg".into()],
                    allowed_formulations: vec![],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_INTERFACIAL_DMI.into(),
                    label: "Interfacial (Néel) DMI".into(),
                    description: "Nonreciprocal frequency shift Δf_iDMI = +(γ/2π)(2 D_ind / M_s)(ẑ × m_0)·k.".into(),
                    default_enabled: false,
                    parameter_ids: vec!["D_ind".into()],
                    allowed_formulations: vec![],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_BULK_DMI.into(),
                    label: "Bulk (Bloch) DMI".into(),
                    description: "Nonreciprocal frequency shift Δf_bDMI = +(γ/2π)(2 D_bulk / M_s)(m_0·k).".into(),
                    default_enabled: false,
                    parameter_ids: vec!["D_bulk".into()],
                    allowed_formulations: vec![],
                },
            ],
            forbidden_combinations: vec![],
            parameters: vec![
                ParameterDescriptor {
                    id: "Ms".into(),
                    symbol: "M_s".into(),
                    latex: "M_s".into(),
                    label: "Saturation magnetization".into(),
                    si_unit: "A/m".into(),
                    display_unit: "kA/m".into(),
                    display_scale: 1e-3,
                    default_value_si: 800.0e3,
                    min_si: Some(1.0),
                    max_si: Some(5.0e6),
                    required: true,
                    fittable: true,
                    group: "material".into(),
                    visible_when_effects: vec![],
                    description: "Saturation magnetization M_s.".into(),
                },
                ParameterDescriptor {
                    id: "Aex".into(),
                    symbol: "A_ex".into(),
                    latex: r"A_{\mathrm{ex}}".into(),
                    label: "Exchange stiffness".into(),
                    si_unit: "J/m".into(),
                    display_unit: "pJ/m".into(),
                    display_scale: 1e12,
                    default_value_si: 13.0e-12,
                    min_si: Some(0.0),
                    max_si: Some(1.0e-9),
                    required: true,
                    fittable: true,
                    group: "material".into(),
                    visible_when_effects: vec![],
                    description: "Isotropic exchange stiffness A_ex.".into(),
                },
                ParameterDescriptor {
                    id: "gamma_over_2pi".into(),
                    symbol: "γ/2π".into(),
                    latex: r"\gamma/(2\pi)".into(),
                    label: "Reduced gyromagnetic ratio".into(),
                    si_unit: "Hz/T".into(),
                    display_unit: "GHz/T".into(),
                    display_scale: 1e-9,
                    default_value_si: DEFAULT_GAMMA_OVER_2PI_HZ_PER_T,
                    min_si: Some(1.0e9),
                    max_si: Some(100.0e9),
                    required: false,
                    fittable: true,
                    group: "material".into(),
                    visible_when_effects: vec![],
                    description: "Electron gyromagnetic ratio γ/(2π).".into(),
                },
                ParameterDescriptor {
                    id: "B_ext".into(),
                    symbol: "B_ext".into(),
                    latex: r"B_{\mathrm{ext}}".into(),
                    label: "External magnetic flux density".into(),
                    si_unit: "T".into(),
                    display_unit: "mT".into(),
                    display_scale: 1e3,
                    default_value_si: 0.10,
                    min_si: Some(0.0),
                    max_si: Some(50.0),
                    required: true,
                    fittable: false,
                    group: "field".into(),
                    visible_when_effects: vec![],
                    description: "Static applied magnetic flux density B_ext.".into(),
                },
                ParameterDescriptor {
                    id: "thickness_m".into(),
                    symbol: "d".into(),
                    latex: "d".into(),
                    label: "Film thickness".into(),
                    si_unit: "m".into(),
                    display_unit: "nm".into(),
                    display_scale: 1e9,
                    default_value_si: 100.0e-9,
                    min_si: Some(0.5e-9),
                    max_si: Some(1.0e-3),
                    required: true,
                    fittable: true,
                    group: "geometry".into(),
                    visible_when_effects: vec![],
                    description: "Magnetic film thickness d.".into(),
                },
                ParameterDescriptor {
                    id: "basis_modes".into(),
                    symbol: "N".into(),
                    latex: "N".into(),
                    label: "Coupled PSSW basis size".into(),
                    si_unit: "1".into(),
                    display_unit: "modes".into(),
                    display_scale: 1.0,
                    default_value_si: 6.0,
                    min_si: Some(2.0),
                    max_si: Some(16.0),
                    required: false,
                    fittable: false,
                    group: "numerics".into(),
                    visible_when_effects: vec![],
                    description: "Number of coupled thickness modes N in the 2N×2N symplectic matrix.".into(),
                },
                ParameterDescriptor {
                    id: "propagation_angle_deg".into(),
                    symbol: "φ_k".into(),
                    latex: r"\varphi_k".into(),
                    label: "In-plane propagation angle".into(),
                    si_unit: "deg".into(),
                    display_unit: "deg".into(),
                    display_scale: 1.0,
                    default_value_si: 90.0,
                    min_si: Some(-180.0),
                    max_si: Some(180.0),
                    required: false,
                    fittable: false,
                    group: "geometry".into(),
                    visible_when_effects: vec![],
                    description: "In-plane wavevector azimuth φ_k from +x̂ (0° = BV, 90° = DE).".into(),
                },
                ParameterDescriptor {
                    id: "Ku_in_plane".into(),
                    symbol: "K_u∥".into(),
                    latex: r"K_{u,\parallel}".into(),
                    label: "In-plane uniaxial anisotropy".into(),
                    si_unit: "J/m^3".into(),
                    display_unit: "kJ/m³".into(),
                    display_scale: 1e-3,
                    default_value_si: 0.0,
                    min_si: Some(-1.0e7),
                    max_si: Some(1.0e7),
                    required: false,
                    fittable: true,
                    group: "anisotropy".into(),
                    visible_when_effects: vec![EFFECT_UNIAXIAL_IN_PLANE.into()],
                    description: "Uniaxial in-plane anisotropy along x̂.".into(),
                },
                ParameterDescriptor {
                    id: "Ku_perp".into(),
                    symbol: "K_u⊥".into(),
                    latex: r"K_{u,\perp}".into(),
                    label: "Perpendicular uniaxial anisotropy".into(),
                    si_unit: "J/m^3".into(),
                    display_unit: "kJ/m³".into(),
                    display_scale: 1e-3,
                    default_value_si: 0.0,
                    min_si: Some(-1.0e7),
                    max_si: Some(1.0e7),
                    required: false,
                    fittable: true,
                    group: "anisotropy".into(),
                    visible_when_effects: vec![EFFECT_PERPENDICULAR_PMA.into()],
                    description: "Perpendicular uniaxial anisotropy constant along ẑ.".into(),
                },
                ParameterDescriptor {
                    id: "field_polar_angle_deg".into(),
                    symbol: "θ_H".into(),
                    latex: r"\theta_H".into(),
                    label: "Field polar angle from film normal".into(),
                    si_unit: "deg".into(),
                    display_unit: "deg".into(),
                    display_scale: 1.0,
                    default_value_si: 90.0,
                    min_si: Some(0.0),
                    max_si: Some(180.0),
                    required: false,
                    fittable: false,
                    group: "field".into(),
                    visible_when_effects: vec![EFFECT_OBLIQUE_TILT.into()],
                    description: "Polar angle of B_ext from film normal ẑ (90° = in-plane, 0° = OOP).".into(),
                },
                ParameterDescriptor {
                    id: "field_azimuth_deg".into(),
                    symbol: "φ_H".into(),
                    latex: r"\varphi_H".into(),
                    label: "Field in-plane azimuth".into(),
                    si_unit: "deg".into(),
                    display_unit: "deg".into(),
                    display_scale: 1.0,
                    default_value_si: 0.0,
                    min_si: Some(-180.0),
                    max_si: Some(180.0),
                    required: false,
                    fittable: false,
                    group: "field".into(),
                    visible_when_effects: vec![EFFECT_OBLIQUE_TILT.into()],
                    description: "In-plane azimuth of B_ext from +x̂.".into(),
                },
                ParameterDescriptor {
                    id: "D_ind".into(),
                    symbol: "D_ind".into(),
                    latex: r"D_{\mathrm{ind}}".into(),
                    label: "Interfacial DMI constant".into(),
                    si_unit: "J/m^2".into(),
                    display_unit: "mJ/m²".into(),
                    display_scale: 1e3,
                    default_value_si: 0.0,
                    min_si: Some(-0.02),
                    max_si: Some(0.02),
                    required: false,
                    fittable: true,
                    group: "dmi".into(),
                    visible_when_effects: vec![EFFECT_INTERFACIAL_DMI.into()],
                    description: "Interfacial (Néel) DMI constant.".into(),
                },
                ParameterDescriptor {
                    id: "D_bulk".into(),
                    symbol: "D_bulk".into(),
                    latex: r"D_{\mathrm{bulk}}".into(),
                    label: "Bulk DMI constant".into(),
                    si_unit: "J/m^2".into(),
                    display_unit: "mJ/m²".into(),
                    display_scale: 1e3,
                    default_value_si: 0.0,
                    min_si: Some(-0.02),
                    max_si: Some(0.02),
                    required: false,
                    fittable: true,
                    group: "dmi".into(),
                    visible_when_effects: vec![EFFECT_BULK_DMI.into()],
                    description: "Bulk (Bloch) DMI constant.".into(),
                },
            ],
            outputs: vec![
                AnalyticalQuantityKind::FOfK.descriptor(),
                AnalyticalQuantityKind::FOfKxKy.descriptor(),
                AnalyticalQuantityKind::VgOfK.descriptor(),
            ],
            publications: vec![
                PublicationCitation {
                    authors: "B. A. Kalinikos & A. N. Slavin".into(),
                    title: "Theory of dipole-exchange spin wave spectrum for ferromagnetic films with mixed exchange boundary conditions".into(),
                    journal: "J. Phys. C: Solid State Phys. 19, 7013–7033".into(),
                    year: 1986,
                    doi: Some("10.1088/0022-3719/19/35/014".into()),
                    equations: vec!["Eq. (16)–(30)".into()],
                },
                PublicationCitation {
                    authors: "J.-H. Moon, S.-M. Seo, K.-J. Lee, K.-W. Kim, J. Ryu, H.-W. Lee, R. D. McMichael, & M. D. Stiles".into(),
                    title: "Spin-wave propagation in the presence of interfacial Dzyaloshinskii–Moriya interaction".into(),
                    journal: "Phys. Rev. B 88, 184404".into(),
                    year: 2013,
                    doi: Some("10.1103/PhysRevB.88.184404".into()),
                    equations: vec!["Eq. (10)".into()],
                },
            ],
            presets: vec![
                PublicationPreset {
                    preset_id: "ks_matrix_py_100nm_de_crossing".into(),
                    label: "Kalinikos–Slavin (1986) · Permalloy 100 nm DE–PSSW Avoided Crossing".into(),
                    description: "Thick Permalloy 100 nm film (Ms=800 kA/m, Aex=13 pJ/m, B_ext=100 mT, unpinned N=6, DE φ_k=90°) exhibiting dipole-exchange hybridization and avoided crossing between DE and PSSW n=1 near k ≈ 1 rad/μm.".into(),
                    citation_index: 0,
                    figure_ref: "Kalinikos & Slavin (1986) Eqs. (16)–(28)".into(),
                    formulation_id: FORMULATION_MATRIX_UNPINNED.into(),
                    enabled_effects: vec![],
                    parameters_si: preset_py_crossing,
                    default_quantity: AnalyticalQuantityKind::FOfK,
                    default_sampling: SamplingSpec {
                        axis_x: Some(AxisSamplingSpec {
                            min: 0.0,
                            max: 10.0e6,
                            samples: 201,
                            explicit_values: None,
                        }),
                        propagation_angle_rad: Some(0.5 * PI),
                        max_modes: Some(2),
                        ..Default::default()
                    },
                    expected_reference_points: vec![
                        PresetReferencePoint {
                            x_si: 0.0,
                            y_si: 9.317_230_703_729e9,
                            rel_tolerance: 1e-8,
                            label: "m=0 at k = 0 (Kittel FMR)".into(),
                            branch_id: Some(b_unp_0.clone()),
                            mode_id: Some(m_unp_0.clone()),
                            sample_id: Some("ks-mat-py100:m0-k0".into()),
                        },
                        PresetReferencePoint {
                            x_si: 1.0e6,
                            y_si: 1.085_996_4e10,
                            rel_tolerance: 1e-5,
                            label: "m=0 lower hybridized branch at k = 1 rad/μm".into(),
                            branch_id: Some(b_unp_0.clone()),
                            mode_id: Some(m_unp_0.clone()),
                            sample_id: Some("ks-mat-py100:m0-k1".into()),
                        },
                        PresetReferencePoint {
                            x_si: 1.0e6,
                            y_si: 1.108_626_9e10,
                            rel_tolerance: 1e-5,
                            label: "m=1 upper hybridized branch at k = 1 rad/μm (0.226 GHz gap)".into(),
                            branch_id: Some(b_unp_1.clone()),
                            mode_id: Some(m_unp_1.clone()),
                            sample_id: Some("ks-mat-py100:m1-k1".into()),
                        },
                        PresetReferencePoint {
                            x_si: 5.0e6,
                            y_si: 1.461_553_6e10,
                            rel_tolerance: 1e-5,
                            label: "m=1 DE-like upper branch at k = 5 rad/μm".into(),
                            branch_id: Some(b_unp_1.clone()),
                            mode_id: Some(m_unp_1.clone()),
                            sample_id: Some("ks-mat-py100:m1-k5".into()),
                        },
                    ],
                },
                PublicationPreset {
                    preset_id: "ks_matrix_py_80nm_pinned_de".into(),
                    label: "Kalinikos–Slavin (1986) · Permalloy 80 nm Totally Pinned DE".into(),
                    description: "Permalloy 80 nm film with totally pinned surface spins (N=6 sine basis, φ_k=90°).".into(),
                    citation_index: 0,
                    figure_ref: "Kalinikos & Slavin (1986) Eq. (27)".into(),
                    formulation_id: FORMULATION_MATRIX_PINNED.into(),
                    enabled_effects: vec![],
                    parameters_si: preset_py_pinned,
                    default_quantity: AnalyticalQuantityKind::FOfK,
                    default_sampling: SamplingSpec {
                        axis_x: Some(AxisSamplingSpec {
                            min: 0.0,
                            max: 15.0e6,
                            samples: 151,
                            explicit_values: None,
                        }),
                        propagation_angle_rad: Some(0.5 * PI),
                        max_modes: Some(2),
                        ..Default::default()
                    },
                    expected_reference_points: vec![
                        PresetReferencePoint {
                            x_si: 0.0,
                            y_si: 1.167_170_8e10,
                            rel_tolerance: 1e-5,
                            label: "m=0 pinned fundamental at k = 0".into(),
                            branch_id: Some(b_pin_0.clone()),
                            mode_id: Some(m_pin_0.clone()),
                            sample_id: Some("ks-mat-pin80:m0-k0".into()),
                        },
                        PresetReferencePoint {
                            x_si: 5.0e6,
                            y_si: 1.502_540_5e10,
                            rel_tolerance: 1e-5,
                            label: "m=0 pinned DE at k = 5 rad/μm".into(),
                            branch_id: Some(b_pin_0.clone()),
                            mode_id: Some(m_pin_0.clone()),
                            sample_id: Some("ks-mat-pin80:m0-k5".into()),
                        },
                    ],
                },
                PublicationPreset {
                    preset_id: "ks_matrix_yig_200nm_oblique".into(),
                    label: "Kalinikos–Slavin (1986) · YIG 200 nm Oblique-Field Hybridization".into(),
                    description: "YIG 200 nm film under oblique field θ_H = 45° solved via the full 2N×2N Hermitian symplectic dynamic matrix (N=4).".into(),
                    citation_index: 0,
                    figure_ref: "Kalinikos & Slavin (1986) Hermitian oblique matrix".into(),
                    formulation_id: FORMULATION_MATRIX_UNPINNED.into(),
                    enabled_effects: vec![EFFECT_OBLIQUE_TILT.into()],
                    parameters_si: preset_yig_oblique,
                    default_quantity: AnalyticalQuantityKind::FOfK,
                    default_sampling: SamplingSpec {
                        axis_x: Some(AxisSamplingSpec {
                            min: 0.0,
                            max: 10.0e6,
                            samples: 101,
                            explicit_values: None,
                        }),
                        propagation_angle_rad: Some(0.5 * PI),
                        max_modes: Some(2),
                        ..Default::default()
                    },
                    expected_reference_points: vec![
                        PresetReferencePoint {
                            x_si: 0.0,
                            y_si: 6.071_759e9,
                            rel_tolerance: 1e-5,
                            label: "m=0 oblique equilibrium FMR at k = 0".into(),
                            branch_id: Some(b_unp_0.clone()),
                            mode_id: Some(m_unp_0.clone()),
                            sample_id: Some("ks-mat-yig-obl:m0-k0".into()),
                        },
                        PresetReferencePoint {
                            x_si: 5.0e6,
                            y_si: 6.457_517e9,
                            rel_tolerance: 1e-5,
                            label: "m=0 oblique hybridized mode at k = 5 rad/μm".into(),
                            branch_id: Some(b_unp_0),
                            mode_id: Some(m_unp_0),
                            sample_id: Some("ks-mat-yig-obl:m0-k5".into()),
                        },
                    ],
                },
            ],
            implementation_validation_status:
                ImplementationValidationStatus::VerifiedPublicationReproduction,
            capabilities: ModelCapabilities {
                evaluate: true,
                fit: true,
                validate: true,
                parameter_sweep: true,
            },
            documentation: ModelDocumentation {
                overview_md: "Solves the exact 2N×2N Kalinikos–Slavin dipole-exchange symplectic eigenvalue problem with full off-diagonal P_{nn'} and Q_{nn'} hybridization matrices, capturing DE–PSSW avoided crossings that the diagonal approximation misses in thick films (d >= 40 nm).".into(),
                equations: vec![
                    EquationDoc {
                        label: "Symplectic 2N×2N eigenvalue problem".into(),
                        latex: r"\omega\,\mathbf{u} = \boldsymbol{\Sigma}\,\mathbf{H}_{2N}(\mathbf{k})\,\mathbf{u}, \qquad \boldsymbol{\Sigma} = \begin{pmatrix} 0 & +\mathrm{i}\mathbf{I}_N \\ -\mathrm{i}\mathbf{I}_N & 0 \end{pmatrix}".into(),
                        description: "Solved via Hermitian Cholesky H = L L^H and diagonalization of W = L^H Σ L.".into(),
                    },
                    EquationDoc {
                        label: "Coordinate-free dynamic dipolar matrix".into(),
                        latex: r"\Delta H^{\mathrm{dip}}_{(a,n),(b,m)} = f_M P_{nm}\!\left[(\mathbf{e}_a\!\cdot\!\hat{\mathbf{k}})(\mathbf{e}_b\!\cdot\!\hat{\mathbf{k}}) - (\mathbf{e}_a\!\cdot\!\hat{\mathbf{z}})(\mathbf{e}_b\!\cdot\!\hat{\mathbf{z}})\right] - \mathrm{i} f_M Q_{nm}\!\left[(\mathbf{e}_a\!\cdot\!\hat{\mathbf{z}})(\mathbf{e}_b\!\cdot\!\hat{\mathbf{k}}) + (\mathbf{e}_a\!\cdot\!\hat{\mathbf{k}})(\mathbf{e}_b\!\cdot\!\hat{\mathbf{z}})\right]".into(),
                        description: "Valid for arbitrary equilibrium tilt θ_M and in-plane wavevector (kx, ky).".into(),
                    },
                ],
                assumptions_md: "Uniform thin film with infinite lateral extent, homogeneous material parameters across thickness, symmetric unpinned or totally pinned exchange BCs, and spatially uniform static equilibrium m_0.".into(),
                validation_summary_md: "P_{nm} and Q_{nm} verified against direct 2D thickness quadrature (< 2×10^-5); N=1 limit matches dispersion.kalinikos_slavin identically; k → 0 matches Kittel/Smit–Beljers FMR; Permalloy 100 nm DE reproduces genuine DE–PSSW avoided crossing gap (0.226 GHz at k = 1 rad/μm).".into(),
                python_example: "import fullmag as fm\nres = fm.analysis.models.evaluate('dispersion.kalinikos_slavin_matrix', parameters={'Ms': 800e3, 'Aex': 13e-12, 'B_ext': 0.1, 'thickness_m': 100e-9, 'basis_modes': 6}, quantity='f_of_k')".into(),
            },
        }
    }

    fn evaluate(&self, request: &EvaluateRequest) -> Result<EvaluateResult, AnalyticalModelError> {
        let manifest = self.manifest();
        if !manifest.supports_quantity(request.quantity) {
            return Err(AnalyticalModelError::UnsupportedQuantity(format!(
                "model '{}' does not produce quantity '{}'",
                manifest.model_id,
                request.quantity.as_str()
            )));
        }

        let normalized_effects =
            manifest.validate_composition(&request.formulation_id, &request.enabled_effects)?;
        let resolved_params = manifest.resolve_parameters(&request.parameters_si)?;
        let effect_set: BTreeSet<&str> = normalized_effects.iter().map(String::as_str).collect();
        let p = KsMatrixParams::from_resolved(
            &request.formulation_id,
            &resolved_params,
            &effect_set,
            request.sampling.propagation_angle_rad,
        );
        let eq = solve_thin_film_equilibrium_fields(
            p.ms,
            p.b_ext,
            p.theta_h_rad,
            p.phi_h_rad,
            p.ku_in_plane,
            p.ku_perp,
        );
        let applicability = self.assess_applicability(
            &request.formulation_id,
            &normalized_effects,
            &resolved_params,
            request.simulation_context.as_ref(),
        );
        let mut warnings = Vec::new();
        let det_eq = eq.b11_t * eq.b22_t - eq.b12_t * eq.b12_t;
        if det_eq <= 0.0 || eq.b11_t + eq.b22_t <= 0.0 {
            warnings.push(
                "Static thin-film equilibrium is marginal/soft at this field; low-k frequencies may soften to zero."
                    .into(),
            );
        }

        let output_modes = resolve_matrix_output_modes(&request.sampling, p.basis_modes)?;
        let payload = match request.quantity {
            AnalyticalQuantityKind::FOfK => {
                let axis = request.sampling.axis_x.clone().unwrap_or_else(default_k_axis);
                let ks = axis
                    .sample_points()
                    .map_err(AnalyticalModelError::InvalidParameter)?;
                let (sin_p, cos_p) = p.propagation_angle_rad.sin_cos();
                let mut cols: Vec<Vec<f64>> =
                    vec![Vec::with_capacity(ks.len()); output_modes.len()];
                for &k_signed in &ks {
                    let all = evaluate_ks_matrix_branches_hz(
                        p.ms,
                        p.aex,
                        p.gamma_over_2pi,
                        p.thickness_m,
                        p.basis_modes,
                        p.pinned,
                        p.d_ind,
                        p.d_bulk,
                        &eq,
                        k_signed * cos_p,
                        k_signed * sin_p,
                    );
                    for (slot, &m_idx) in output_modes.iter().enumerate() {
                        cols[slot].push(all[m_idx]);
                    }
                }
                let branches = output_modes
                    .iter()
                    .zip(cols)
                    .map(|(&m_idx, y_si)| {
                        let branch_id = ks_matrix_branch_id(p.pinned, m_idx);
                        EvaluatedBranch {
                            sample_ids: build_sample_ids(&branch_id, ks.len()),
                            branch_id,
                            mode_id: Some(ks_matrix_mode_id(p.pinned, m_idx)),
                            label: format!("KS Matrix branch m={m_idx} (N={})", p.basis_modes),
                            mode_index: m_idx,
                            x_si: ks.clone(),
                            y_si,
                        }
                    })
                    .collect();
                EvaluatedQuantityPayload::Curve1D {
                    x_label: "Wavevector k".into(),
                    x_unit_si: "rad/m".into(),
                    y_label: "Frequency f".into(),
                    y_unit_si: "Hz".into(),
                    branches,
                }
            }
            AnalyticalQuantityKind::VgOfK => {
                let axis = request.sampling.axis_x.clone().unwrap_or_else(default_k_axis);
                let ks = axis
                    .sample_points()
                    .map_err(AnalyticalModelError::InvalidParameter)?;
                let (sin_p, cos_p) = p.propagation_angle_rad.sin_cos();
                let mut cols: Vec<Vec<f64>> =
                    vec![Vec::with_capacity(ks.len()); output_modes.len()];
                let eval_at = |ks_val: f64| {
                    evaluate_ks_matrix_branches_hz(
                        p.ms,
                        p.aex,
                        p.gamma_over_2pi,
                        p.thickness_m,
                        p.basis_modes,
                        p.pinned,
                        p.d_ind,
                        p.d_bulk,
                        &eq,
                        ks_val * cos_p,
                        ks_val * sin_p,
                    )
                };
                for &k_signed in &ks {
                    let h = (k_signed.abs() * 1e-4).max(1.0e2);
                    let (a_vals, b_vals, denom) = if k_signed.abs() < 2.0 * h {
                        if k_signed >= 0.0 {
                            (eval_at(k_signed + h), eval_at(k_signed), h)
                        } else {
                            (eval_at(k_signed), eval_at(k_signed - h), h)
                        }
                    } else {
                        (eval_at(k_signed + h), eval_at(k_signed - h), 2.0 * h)
                    };
                    for (slot, &m_idx) in output_modes.iter().enumerate() {
                        cols[slot].push(2.0 * PI * (a_vals[m_idx] - b_vals[m_idx]) / denom);
                    }
                }
                let branches = output_modes
                    .iter()
                    .zip(cols)
                    .map(|(&m_idx, y_si)| {
                        let branch_id = format!("{}-vg", ks_matrix_branch_id(p.pinned, m_idx));
                        EvaluatedBranch {
                            sample_ids: build_sample_ids(&branch_id, ks.len()),
                            branch_id,
                            mode_id: Some(ks_matrix_mode_id(p.pinned, m_idx)),
                            label: format!("KS Matrix v_g branch m={m_idx}"),
                            mode_index: m_idx,
                            x_si: ks.clone(),
                            y_si,
                        }
                    })
                    .collect();
                EvaluatedQuantityPayload::Curve1D {
                    x_label: "Wavevector k".into(),
                    x_unit_si: "rad/m".into(),
                    y_label: "Group velocity v_g".into(),
                    y_unit_si: "m/s".into(),
                    branches,
                }
            }
            AnalyticalQuantityKind::FOfKxKy => {
                let ax = request
                    .sampling
                    .axis_x
                    .clone()
                    .unwrap_or_else(default_k2d_axis);
                let ay = request
                    .sampling
                    .axis_y
                    .clone()
                    .unwrap_or_else(default_k2d_axis);
                let kx_vals = ax
                    .sample_points()
                    .map_err(AnalyticalModelError::InvalidParameter)?;
                let ky_vals = ay
                    .sample_points()
                    .map_err(AnalyticalModelError::InvalidParameter)?;
                let total_cells = kx_vals.len() * ky_vals.len();
                let mut z_grids: Vec<Vec<f64>> =
                    vec![Vec::with_capacity(total_cells); output_modes.len()];
                for &ky in &ky_vals {
                    for &kx in &kx_vals {
                        let all = evaluate_ks_matrix_branches_hz(
                            p.ms,
                            p.aex,
                            p.gamma_over_2pi,
                            p.thickness_m,
                            p.basis_modes,
                            p.pinned,
                            p.d_ind,
                            p.d_bulk,
                            &eq,
                            kx,
                            ky,
                        );
                        for (slot, &m_idx) in output_modes.iter().enumerate() {
                            z_grids[slot].push(all[m_idx]);
                        }
                    }
                }
                let grids = output_modes
                    .iter()
                    .zip(z_grids)
                    .map(|(&m_idx, z_si)| {
                        let branch_id = ks_matrix_branch_id(p.pinned, m_idx);
                        EvaluatedGrid2D {
                            x_sample_ids: build_axis_sample_ids(&branch_id, "kx", kx_vals.len()),
                            y_sample_ids: build_axis_sample_ids(&branch_id, "ky", ky_vals.len()),
                            branch_id,
                            mode_id: Some(ks_matrix_mode_id(p.pinned, m_idx)),
                            label: format!("KS Matrix surface m={m_idx} (N={})", p.basis_modes),
                            mode_index: m_idx,
                            x_si: kx_vals.clone(),
                            y_si: ky_vals.clone(),
                            z_si,
                        }
                    })
                    .collect();
                EvaluatedQuantityPayload::Surface2D {
                    x_label: "Wavevector kx".into(),
                    x_unit_si: "rad/m".into(),
                    y_label: "Wavevector ky".into(),
                    y_unit_si: "rad/m".into(),
                    z_label: "Frequency f".into(),
                    z_unit_si: "Hz".into(),
                    grids,
                }
            }
            _ => unreachable!("guarded by supports_quantity"),
        };

        let provenance = ScientificModelProvenance::build(
            &manifest,
            &request.formulation_id,
            &normalized_effects,
            &resolved_params,
            &request.sampling,
            applicability.status,
            applicability.reasons,
        );
        Ok(EvaluateResult {
            quantity: request.quantity,
            payload,
            provenance,
            warnings,
        })
    }

    fn assess_applicability(
        &self,
        _formulation_id: &str,
        enabled_effects: &[String],
        _parameters_si: &BTreeMap<String, f64>,
        context: Option<&SimulationContextMetadata>,
    ) -> SimulationApplicabilityReport {
        let Some(ctx) = context else {
            return SimulationApplicabilityReport::unknown(
                "No simulation context metadata provided; applicability could not be checked.",
            );
        };
        let effects: BTreeSet<&str> = enabled_effects.iter().map(String::as_str).collect();
        let mut status = ApplicabilityStatus::Compatible;
        let mut reasons = Vec::new();
        let mut checked = Vec::new();

        if let Some(ref geom) = ctx.geometry_kind {
            checked.push(format!("geometry_kind={geom}"));
            if matches!(geom.as_str(), "nanodisk" | "arbitrary_3d" | "multilayer") {
                status = ApplicabilityStatus::Incompatible;
                reasons.push(format!(
                    "Kalinikos–Slavin matrix assumes a single laterally unbounded thin film, not '{geom}'."
                ));
            }
        }
        if ctx.spatially_uniform_ground_state == Some(false) {
            checked.push("spatially_uniform_ground_state=false".into());
            status = ApplicabilityStatus::Incompatible;
            reasons.push(
                "Non-uniform magnetic ground state violates single-domain linearized spin-wave assumption."
                    .into(),
            );
        }
        if let Some(d_ind) = ctx.dmi_ind_j_per_m2 {
            checked.push(format!("dmi_ind={d_ind}"));
            if d_ind.abs() > 1e-6 && !effects.contains(EFFECT_INTERFACIAL_DMI) {
                if status == ApplicabilityStatus::Compatible {
                    status = ApplicabilityStatus::Approximation;
                }
                reasons.push("Simulation has interfacial DMI but effect is disabled in model.".into());
            }
        }
        if status == ApplicabilityStatus::Compatible {
            reasons.push(
                "Thin-film geometry and active interactions match Kalinikos–Slavin matrix assumptions."
                    .into(),
            );
        }
        SimulationApplicabilityReport {
            status,
            reasons,
            checked_assumptions: checked,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::dispersion::kalinikos_slavin::{
        KalinikosSlavinModel, EFFECT_DIPOLE_EXCHANGE, FORMULATION_DIAGONAL_UNPINNED,
    };

    #[test]
    fn ks_matrix_reproduces_avoided_crossing_and_all_presets() {
        let model = KalinikosSlavinMatrixModel;
        let manifest = model.manifest();
        for preset in &manifest.presets {
            let xs: Vec<f64> = preset
                .expected_reference_points
                .iter()
                .map(|p| p.x_si)
                .collect();
            let mut sampling = preset.default_sampling.clone();
            sampling.axis_x = Some(AxisSamplingSpec {
                min: 0.0,
                max: 10.0e6,
                samples: xs.len(),
                explicit_values: Some(xs.clone()),
            });
            let res = model
                .evaluate(&EvaluateRequest {
                    formulation_id: preset.formulation_id.clone(),
                    enabled_effects: preset.enabled_effects.clone(),
                    parameters_si: preset.parameters_si.clone(),
                    quantity: AnalyticalQuantityKind::FOfK,
                    sampling,
                    simulation_context: None,
                })
                .expect("preset evaluate");
            let EvaluatedQuantityPayload::Curve1D { branches, .. } = res.payload else {
                panic!("expected Curve1D");
            };
            for (idx, pt) in preset.expected_reference_points.iter().enumerate() {
                let target_branch = branches
                    .iter()
                    .find(|b| Some(b.branch_id.as_str()) == pt.branch_id.as_deref())
                    .expect("reference branch must exist");
                assert_eq!(target_branch.mode_id, pt.mode_id);
                assert_eq!(target_branch.sample_ids.len(), xs.len());
                let rel_err = (target_branch.y_si[idx] - pt.y_si).abs() / pt.y_si.max(1.0);
                assert!(
                    rel_err <= pt.rel_tolerance,
                    "preset '{}' pt '{}': got {} vs {} (rel_err={})",
                    preset.preset_id,
                    pt.label,
                    target_branch.y_si[idx],
                    pt.y_si,
                    rel_err
                );
            }
        }
    }

    #[test]
    fn ks_matrix_k0_matches_diagonal_and_opens_de_pssw_gap() {
        let mat = KalinikosSlavinMatrixModel;
        let diag = KalinikosSlavinModel;
        let mut params = BTreeMap::new();
        params.insert("Ms".into(), 800.0e3);
        params.insert("Aex".into(), 13.0e-12);
        params.insert("B_ext".into(), 0.10);
        params.insert("thickness_m".into(), 100.0e-9);
        params.insert("basis_modes".into(), 6.0);

        let res_mat = mat
            .evaluate(&EvaluateRequest {
                formulation_id: FORMULATION_MATRIX_UNPINNED.into(),
                enabled_effects: vec![],
                parameters_si: params.clone(),
                quantity: AnalyticalQuantityKind::FOfK,
                sampling: SamplingSpec {
                    axis_x: Some(AxisSamplingSpec {
                        min: 0.0,
                        max: 1.0e6,
                        samples: 2,
                        explicit_values: Some(vec![0.0, 1.0e6]),
                    }),
                    propagation_angle_rad: Some(0.5 * PI),
                    max_modes: Some(2),
                    ..Default::default()
                },
                simulation_context: None,
            })
            .unwrap();
        let EvaluatedQuantityPayload::Curve1D { branches, .. } = res_mat.payload else {
            panic!("Curve1D");
        };
        // Avoided crossing gap at k = 1 rad/um must stay strictly positive (~0.226 GHz)
        let gap_hz = branches[1].y_si[1] - branches[0].y_si[1];
        assert!(gap_hz > 0.15e9 && gap_hz < 0.35e9, "unexpected gap {gap_hz}");

        // Compare k=0 with diagonal model
        params.remove("basis_modes");
        let res_diag = diag
            .evaluate(&EvaluateRequest {
                formulation_id: FORMULATION_DIAGONAL_UNPINNED.into(),
                enabled_effects: vec![EFFECT_DIPOLE_EXCHANGE.into()],
                parameters_si: params,
                quantity: AnalyticalQuantityKind::FOfK,
                sampling: SamplingSpec {
                    axis_x: Some(AxisSamplingSpec {
                        min: 0.0,
                        max: 0.0,
                        samples: 1,
                        explicit_values: Some(vec![0.0]),
                    }),
                    propagation_angle_rad: Some(0.5 * PI),
                    max_modes: Some(2),
                    ..Default::default()
                },
                simulation_context: None,
            })
            .unwrap();
        let EvaluatedQuantityPayload::Curve1D {
            branches: diag_branches,
            ..
        } = res_diag.payload
        else {
            panic!("Curve1D");
        };
        assert!((branches[0].y_si[0] - diag_branches[0].y_si[0]).abs() < 1.0);
        assert!((branches[1].y_si[0] - diag_branches[1].y_si[0]).abs() < 1.0);
    }

    #[test]
    fn pq_matrices_satisfy_symmetry_and_skew_symmetry() {
        for pinned in [false, true] {
            let (_kappa, p, q) = kalinikos_slavin_pq_matrices(12.0e6, 100.0e-9, 5, pinned);
            for i in 0..5 {
                for j in 0..5 {
                    assert!((p[i][j] - p[j][i]).abs() < 1e-12, "P must be symmetric");
                    assert!(
                        (q[i][j] + q[j][i]).abs() < 1e-12,
                        "Q must be skew-symmetric: ({i},{j}) {} vs {}",
                        q[i][j],
                        q[j][i]
                    );
                }
            }
        }
    }
}
