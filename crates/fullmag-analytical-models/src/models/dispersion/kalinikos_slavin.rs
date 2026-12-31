//! Kalinikos & Slavin (1986) diagonal dipole-exchange spin-wave dispersion model
//! with arbitrary Smit–Beljers equilibrium tilt, Rado–Weertman surface pinning
//! (unpinned / pinned / symmetric partial), and interfacial + bulk DMI nonreciprocity.
//!
//! Primary references:
//! - B. A. Kalinikos & A. N. Slavin, "Theory of dipole-exchange spin wave spectrum for
//!   ferromagnetic films with mixed exchange boundary conditions",
//!   J. Phys. C: Solid State Phys. 19, 7013–7033 (1986), doi:10.1088/0022-3719/19/35/014.
//! - J.-H. Moon et al., "Spin-wave propagation in the presence of interfacial
//!   Dzyaloshinskii–Moriya interaction", Phys. Rev. B 88, 184404 (2013),
//!   doi:10.1103/PhysRevB.88.184404.
//! - D. Cortés-Ortuño & P. Landeros, "Influence of the Dzyaloshinskii–Moriya interaction
//!   on the spin-wave spectra of thin films", J. Phys.: Condens. Matter 25, 156001 (2013).
//!
//! Coordinate convention (identical to `fmr.kittel` and Fullmag `docs/physics/0404`, `0405`, `0700`):
//! - Film normal is `ẑ`, film occupies `z ∈ [-d/2, +d/2]`.
//! - In-plane wavevector is `k = (kx, ky, 0)` [rad/m].
//! - External bias field `B_ext` is specified by polar angle `θ_H` from `ẑ` (`90°` = in-plane `+x̂`,
//!   `0°` = out-of-plane `+ẑ`) and in-plane azimuth `φ_H` from `+x̂`.
//! - Under Fullmag's canonical plane wave `exp(+i ω t - i k·r)`:
//!   - BVMSW: `k ∥ M_0` (`φ = 0°` along `kx` when `M_0 ∥ +x̂`), negative low-k group velocity.
//!   - MSSW / Damon–Eshbach: `k ⊥ M_0` in-plane (`φ = 90°` along `ky` when `M_0 ∥ +x̂`).
//!   - FVMSW: `M_0 ∥ ẑ` (`θ_H = 0°`, saturated out-of-plane), isotropic in `(kx, ky)`.

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::PI;

use crate::compatibility::{
    ApplicabilityStatus, ImplementationValidationStatus, SimulationApplicabilityReport,
    SimulationContextMetadata,
};
use crate::manifest::{
    AnalyticalModelCategory, AnalyticalModelError, AnalyticalModelManifest, EquationDoc,
    ForbiddenCompositionRule, ModelCapabilities, ModelDocumentation, ModelExtensionDescriptor,
    ModelFormulationDescriptor, ParameterDescriptor, PresetReferencePoint, PublicationCitation,
    PublicationPreset, ScientificModelProvenance,
};
use crate::models::fmr::kittel::{DEFAULT_GAMMA_OVER_2PI_HZ_PER_T, MU0};
use crate::quantities::{
    build_axis_sample_ids, build_sample_ids, AnalyticalQuantityKind, AxisSamplingSpec,
    EvaluateRequest, EvaluateResult, EvaluatedBranch, EvaluatedGrid2D, EvaluatedQuantityPayload,
    SamplingSpec,
};
use crate::registry::AnalyticalModel;

pub const KS_MODEL_ID: &str = "dispersion.kalinikos_slavin";
pub const KS_MODEL_VERSION: &str = "2.0.0";

pub const FORMULATION_DIAGONAL_UNPINNED: &str = "diagonal_unpinned";
pub const FORMULATION_DIAGONAL_PINNED: &str = "diagonal_pinned";
pub const FORMULATION_DIAGONAL_PARTIAL_PINNING: &str = "diagonal_partial_pinning";

pub const EFFECT_DIPOLE_EXCHANGE: &str = "dipole_exchange";
pub const EFFECT_PERPENDICULAR_PMA: &str = "perpendicular_pma";
pub const EFFECT_UNIAXIAL_IN_PLANE: &str = "uniaxial_in_plane_anisotropy";
pub const EFFECT_OBLIQUE_TILT: &str = "oblique_field_tilt";
pub const EFFECT_INTERFACIAL_DMI: &str = "interfacial_dmi";
pub const EFFECT_BULK_DMI: &str = "bulk_dmi";
pub const EFFECT_SURFACE_PINNING_KS: &str = "surface_pinning_ks";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfacePinningBoundary {
    Unpinned,
    Pinned,
    PartialRadoWeertman,
}

impl SurfacePinningBoundary {
    fn tag(self) -> &'static str {
        match self {
            Self::Unpinned => "unpinned",
            Self::Pinned => "pinned",
            Self::PartialRadoWeertman => "partial",
        }
    }

    fn from_formulation(formulation_id: &str) -> Self {
        match formulation_id {
            FORMULATION_DIAGONAL_PINNED => Self::Pinned,
            FORMULATION_DIAGONAL_PARTIAL_PINNING => Self::PartialRadoWeertman,
            _ => Self::Unpinned,
        }
    }
}

pub struct KalinikosSlavinModel;

#[derive(Debug, Clone, Copy)]
struct KsEvalParams {
    ms: f64,
    aex: f64,
    gamma_over_2pi: f64,
    b_ext: f64,
    thickness_m: f64,
    propagation_angle_rad: f64,
    ku_in_plane: f64,
    ku_perp: f64,
    theta_h_rad: f64,
    phi_h_rad: f64,
    d_ind: f64,
    d_bulk: f64,
    ks_surf: f64,
    pinning: SurfacePinningBoundary,
    use_dipole_exchange: bool,
}

impl KsEvalParams {
    fn from_resolved(
        formulation_id: &str,
        params: &BTreeMap<String, f64>,
        effects: &BTreeSet<&str>,
        sampling_angle_rad: Option<f64>,
    ) -> Self {
        let pinning = SurfacePinningBoundary::from_formulation(formulation_id);
        let use_dipole_exchange = effects.contains(EFFECT_DIPOLE_EXCHANGE);
        let use_in_plane = effects.contains(EFFECT_UNIAXIAL_IN_PLANE);
        let use_pma = effects.contains(EFFECT_PERPENDICULAR_PMA);
        let use_oblique = effects.contains(EFFECT_OBLIQUE_TILT);
        let use_idmi = effects.contains(EFFECT_INTERFACIAL_DMI);
        let use_bdmi = effects.contains(EFFECT_BULK_DMI);
        let use_ks = effects.contains(EFFECT_SURFACE_PINNING_KS);

        Self {
            ms: params["Ms"],
            aex: if use_dipole_exchange {
                params["Aex"]
            } else {
                0.0
            },
            gamma_over_2pi: params["gamma_over_2pi"],
            b_ext: params["B_ext"],
            thickness_m: params["thickness_m"],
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
            ks_surf: if use_ks { params["Ks_surf"] } else { 0.0 },
            pinning,
            use_dipole_exchange,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ThinFilmEquilibrium {
    pub(crate) m0: [f64; 3],
    pub(crate) e1: [f64; 3],
    pub(crate) e2: [f64; 3],
    pub(crate) b11_t: f64,
    pub(crate) b22_t: f64,
    pub(crate) b12_t: f64,
}

#[inline]
fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn normalize3(v: [f64; 3]) -> [f64; 3] {
    let n = dot3(v, v).sqrt();
    if n > 0.0 {
        [v[0] / n, v[1] / n, v[2] / n]
    } else {
        [1.0, 0.0, 0.0]
    }
}

fn orthonormal_tangent_basis(m: [f64; 3]) -> ([f64; 3], [f64; 3]) {
    let r_xy = (m[0] * m[0] + m[1] * m[1]).sqrt();
    if r_xy > 1e-10 {
        let cos_phi = m[0] / r_xy;
        let sin_phi = m[1] / r_xy;
        let cos_th = m[2];
        let sin_th = r_xy;
        // Right-handed frame (e_theta, e_phi, m0)
        let e1 = [cos_th * cos_phi, cos_th * sin_phi, -sin_th];
        let e2 = [-sin_phi, cos_phi, 0.0];
        (e1, e2)
    } else if m[2] >= 0.0 {
        ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0])
    } else {
        ([-1.0, 0.0, 0.0], [0.0, 1.0, 0.0])
    }
}

/// Solves global macrospin equilibrium on S^2 for an infinite thin film (`Nx=0, Ny=0, Nz=1`)
/// with uniaxial anisotropies `Ku_in_plane` (along `x̂`) and `Ku_perp` (along `ẑ`).
pub(crate) fn solve_thin_film_equilibrium_fields(
    ms: f64,
    b_ext: f64,
    theta_h_rad: f64,
    phi_h_rad: f64,
    ku_in_plane: f64,
    ku_perp: f64,
) -> ThinFilmEquilibrium {
    let kx = -2.0 * ku_in_plane;
    let ky = 0.0;
    let kz = MU0 * ms * ms - 2.0 * ku_perp;

    let (sth, cth) = theta_h_rad.sin_cos();
    let (sph, cph) = phi_h_rad.sin_cos();
    let bx = b_ext * sth * cph;
    let by = b_ext * sth * sph;
    let bz = b_ext * cth;

    let energy = |m: [f64; 3]| -> f64 {
        -ms * (m[0] * bx + m[1] * by + m[2] * bz)
            + 0.5 * (kx * m[0] * m[0] + ky * m[1] * m[1] + kz * m[2] * m[2])
    };
    let grad_e = |m: [f64; 3]| -> [f64; 3] {
        [
            -ms * bx + kx * m[0],
            -ms * by + ky * m[1],
            -ms * bz + kz * m[2],
        ]
    };

    let seeds = [
        normalize3([sth * cph, sth * sph, cth]),
        [1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, -1.0],
        normalize3([sth * cph + 0.1, sth * sph + 0.05, cth + 0.1]),
    ];

    let mut best_m = seeds[0];
    let mut best_e = energy(best_m);

    for seed in seeds {
        let mut m = seed;
        let mut e_curr = energy(m);
        for _ in 0..120 {
            let g = grad_e(m);
            let m_dot_g = dot3(m, g);
            let gt = [
                g[0] - m_dot_g * m[0],
                g[1] - m_dot_g * m[1],
                g[2] - m_dot_g * m[2],
            ];
            let gn = dot3(gt, gt).sqrt();
            let scale = (ms * b_ext.abs() + kx.abs() + kz.abs()).max(1.0);
            if gn <= 1e-13 * scale {
                break;
            }
            let (e1, e2) = orthonormal_tangent_basis(m);
            let g1 = dot3(e1, g);
            let g2 = dot3(e2, g);
            let h11 = e1[0] * kx * e1[0] + e1[1] * ky * e1[1] + e1[2] * kz * e1[2] - m_dot_g;
            let h22 = e2[0] * kx * e2[0] + e2[1] * ky * e2[1] + e2[2] * kz * e2[2] - m_dot_g;
            let h12 = e1[0] * kx * e2[0] + e1[1] * ky * e2[1] + e1[2] * kz * e2[2];
            let det = h11 * h22 - h12 * h12;
            let (d1, d2) = if h11 > 0.0 && det > 1e-12 * scale * scale {
                let s1 = -(h22 * g1 - h12 * g2) / det;
                let s2 = -(-h12 * g1 + h11 * g2) / det;
                let step_norm = (s1 * s1 + s2 * s2).sqrt();
                if step_norm > 0.5 {
                    (s1 * 0.5 / step_norm, s2 * 0.5 / step_norm)
                } else {
                    (s1, s2)
                }
            } else {
                let alpha = 0.25 / scale;
                (-alpha * g1, -alpha * g2)
            };

            let mut t = 1.0;
            let mut improved = false;
            for _ in 0..25 {
                let cand = normalize3([
                    m[0] + t * (d1 * e1[0] + d2 * e2[0]),
                    m[1] + t * (d1 * e1[1] + d2 * e2[1]),
                    m[2] + t * (d1 * e1[2] + d2 * e2[2]),
                ]);
                let e_cand = energy(cand);
                if e_cand < e_curr {
                    m = cand;
                    e_curr = e_cand;
                    improved = true;
                    break;
                }
                t *= 0.5;
            }
            if !improved {
                break;
            }
        }
        if e_curr < best_e {
            best_e = e_curr;
            best_m = m;
        }
    }

    let g = grad_e(best_m);
    let m_dot_g = dot3(best_m, g);
    let (e1, e2) = orthonormal_tangent_basis(best_m);
    let h11 = e1[0] * kx * e1[0] + e1[1] * ky * e1[1] + e1[2] * kz * e1[2] - m_dot_g;
    let h22 = e2[0] * kx * e2[0] + e2[1] * ky * e2[1] + e2[2] * kz * e2[2] - m_dot_g;
    let h12 = e1[0] * kx * e2[0] + e1[1] * ky * e2[1] + e1[2] * kz * e2[2];

    ThinFilmEquilibrium {
        m0: best_m,
        e1,
        e2,
        b11_t: h11 / ms,
        b22_t: h22 / ms,
        b12_t: h12 / ms,
    }
}

fn solve_thin_film_equilibrium(p: &KsEvalParams) -> ThinFilmEquilibrium {
    solve_thin_film_equilibrium_fields(
        p.ms,
        p.b_ext,
        p.theta_h_rad,
        p.phi_h_rad,
        p.ku_in_plane,
        p.ku_perp,
    )
}

fn stable_phi1(z: f64) -> f64 {
    if z.abs() < 1e-4 {
        1.0 + z * (-0.5 + z * (1.0 / 6.0 + z * (-1.0 / 24.0 + z / 120.0)))
    } else {
        -(-z).exp_m1() / z
    }
}

fn stable_j_tri(cd: f64) -> f64 {
    if cd.abs() < 1e-4 {
        0.5 + cd * (-1.0 / 6.0 + cd * (1.0 / 24.0 - cd / 120.0))
    } else {
        (1.0 - stable_phi1(cd)) / cd
    }
}

/// Evaluates the perpendicular standing spin-wave signed squared wavenumber `kappa_sq` [rad²/m²]
/// (`+kappa^2` for bulk trigonometric modes, `-kappa^2` for surface-localized hyperbolic modes
/// when `Ks_surf < 0`) and exact Kalinikos–Slavin (1986) diagonal dipolar matrix element
/// `P_nn(k * d) ∈ [0, 1]` for unpinned, totally pinned, or symmetric partial Rado–Weertman BCs.
pub fn kalinikos_slavin_p_nn(
    k_abs: f64,
    thickness_m: f64,
    mode_index: usize,
    pinning: SurfacePinningBoundary,
    ks_surf_j_per_m2: f64,
    aex_j_per_m: f64,
) -> (f64, f64) {
    let kd = k_abs * thickness_m;
    let k2 = k_abs * k_abs;

    match pinning {
        SurfacePinningBoundary::Unpinned => {
            let kappa = (mode_index as f64) * PI / thickness_m;
            let kappa_sq = kappa * kappa;
            let p_nn = if mode_index == 0 {
                if kd < 1e-4 {
                    kd * (0.5
                        + kd * (-1.0 / 6.0
                            + kd * (1.0 / 24.0 + kd * (-1.0 / 120.0 + kd / 720.0))))
                } else {
                    1.0 + (-kd).exp_m1() / kd
                }
            } else {
                let kn2 = (k2 + kappa_sq).max(1e-30);
                let frac = k2 / kn2;
                let sign = if mode_index % 2 == 0 { 1.0 } else { -1.0 };
                let surf = if kd < 1e-9 {
                    0.0
                } else {
                    (2.0 * frac / kd) * (1.0 - sign * (-kd).exp())
                };
                (frac * (1.0 - surf)).clamp(0.0, 1.0)
            };
            (kappa_sq, p_nn)
        }
        SurfacePinningBoundary::Pinned => {
            let m = mode_index + 1;
            let kappa = (m as f64) * PI / thickness_m;
            let kappa_sq = kappa * kappa;
            let kn2 = (k2 + kappa_sq).max(1e-30);
            let sign = if m % 2 == 0 { 1.0 } else { -1.0 };
            let term1 = k2 / kn2;
            let term2 = if kd < 1e-9 {
                0.0
            } else {
                (2.0 * k_abs * kappa_sq / (thickness_m * kn2 * kn2)) * (1.0 - sign * (-kd).exp())
            };
            (kappa_sq, (term1 + term2).clamp(0.0, 1.0))
        }
        SurfacePinningBoundary::PartialRadoWeertman => {
            if ks_surf_j_per_m2.abs() < 1e-12 || aex_j_per_m <= 1e-18 {
                return kalinikos_slavin_p_nn(
                    k_abs,
                    thickness_m,
                    mode_index,
                    SurfacePinningBoundary::Unpinned,
                    0.0,
                    aex_j_per_m,
                );
            }
            let d_pin = ks_surf_j_per_m2 / aex_j_per_m;
            let xi = 0.5 * d_pin * thickness_m;
            let is_even = mode_index % 2 == 0;
            let is_hyperbolic = (mode_index == 0 && xi < 0.0) || (mode_index == 1 && xi < -1.0);

            if is_hyperbolic {
                // Even (n=0, xi<0): v * tanh(v) = -xi; Odd (n=1, xi<-1): v * coth(v) = -xi
                let mut lo = 1e-9_f64;
                let mut hi = (xi.abs() + 5.0).max(20.0);
                for _ in 0..64 {
                    let mid = 0.5 * (lo + hi);
                    let th = mid.tanh();
                    let val = if is_even {
                        mid * th + xi
                    } else {
                        mid / th.max(1e-15) + xi
                    };
                    if val < 0.0 {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                let v = 0.5 * (lo + hi);
                let kappa = 2.0 * v / thickness_m;
                let s = if is_even { 1.0 } else { -1.0 };
                let e2v = (-2.0 * v).exp();
                let e4v = e2v * e2v;
                let norm2 = (0.25 * ((1.0 - e4v) / kappa + 2.0 * s * thickness_m * e2v)).max(1e-30);
                let p_nn = if kd < 1e-7 {
                    let int_f = if is_even { (1.0 - e2v) / kappa } else { 0.0 };
                    (0.5 * k_abs * (int_f * int_f) / norm2).clamp(0.0, 1.0)
                } else {
                    let i_same = if (k_abs - kappa).abs() * thickness_m > 1e-4 {
                        (k_abs
                            * thickness_m
                            * (stable_phi1(2.0 * kappa * thickness_m)
                                - stable_phi1((kappa + k_abs) * thickness_m)))
                            / (k_abs - kappa)
                    } else {
                        let z = 2.0 * kappa * thickness_m;
                        let ez = (-z).exp();
                        let j1 = (thickness_m * thickness_m * (1.0 - (1.0 + z) * ez))
                            / (z * z).max(1e-30);
                        let j2 = (thickness_m
                            * thickness_m
                            * thickness_m
                            * (2.0 - (2.0 + 2.0 * z + z * z) * ez))
                            / (z * z * z).max(1e-30);
                        k_abs * (j1 - 0.5 * (k_abs - kappa) * j2)
                    };
                    let i_opp = 0.5
                        * k_abs
                        * thickness_m
                        * thickness_m
                        * (-kappa * thickness_m).exp()
                        * (stable_j_tri((k_abs + kappa) * thickness_m)
                            + stable_j_tri((k_abs - kappa) * thickness_m));
                    ((0.25 * (2.0 * i_same + 2.0 * s * i_opp)) / norm2).clamp(0.0, 1.0)
                };
                return (-kappa * kappa, p_nn);
            }

            // Trigonometric partial Rado–Weertman pinning branch
            let shift = if xi >= 0.0 {
                mode_index as f64
            } else {
                (mode_index as f64) - 1.0
            };
            let mut lo = shift * 0.5 * PI + 1e-9;
            let mut hi = (shift + 1.0) * 0.5 * PI - 1e-9;
            for _ in 0..56 {
                let mid = 0.5 * (lo + hi);
                let val = if is_even {
                    mid * mid.tan() - xi
                } else {
                    -mid / mid.tan() - xi
                };
                if val < 0.0 {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            let u = 0.5 * (lo + hi);
            let kappa = 2.0 * u / thickness_m;
            let kappa_sq = kappa * kappa;
            let sinc_2u = if (2.0 * u).abs() < 1e-7 {
                1.0
            } else {
                (2.0 * u).sin() / (2.0 * u)
            };
            let norm_den = (1.0 + if is_even { sinc_2u } else { -sinc_2u }).max(1e-12);
            let kn2 = (k2 + kappa_sq).max(1e-30);
            let frac = k2 / kn2;
            let p_nn = if kd < 1e-7 {
                let mean_sq = if is_even {
                    (2.0 * thickness_m * u.sin() * u.sin()) / (u * u * norm_den).max(1e-12)
                } else {
                    0.0
                };
                (0.5 * k_abs * mean_sq).clamp(0.0, 1.0)
            } else {
                let (sin_u, cos_u) = u.sin_cos();
                let exp_m = (-kd).exp();
                let c_proj = if is_even {
                    k_abs * cos_u - kappa * sin_u
                } else {
                    k_abs * sin_u + kappa * cos_u
                };
                let b_proj = if is_even {
                    k_abs * cos_u + kappa * sin_u - c_proj * exp_m
                } else {
                    k_abs * sin_u - kappa * cos_u + c_proj * exp_m
                };
                let corr =
                    (2.0 * k_abs * c_proj * b_proj) / (thickness_m * norm_den * kn2 * kn2);
                (frac - corr).clamp(0.0, 1.0)
            };
            (kappa_sq, p_nn)
        }
    }
}

/// Evaluates the exact Kalinikos–Slavin (1986) Eq. (45) diagonal dipole-exchange frequency [Hz]
/// for in-plane wavevector `(kx, ky)` [rad/m] and PSSW subband `mode_index`.
fn evaluate_ks_diagonal_hz(
    p: &KsEvalParams,
    eq: &ThinFilmEquilibrium,
    kx: f64,
    ky: f64,
    mode_index: usize,
) -> f64 {
    let k2 = kx * kx + ky * ky;
    let k_abs = k2.sqrt();
    let f_m = p.gamma_over_2pi * MU0 * p.ms;
    let alpha_ex = (2.0 * p.aex) / (MU0 * p.ms * p.ms);

    let (kappa_sq, p_nn) = if p.use_dipole_exchange {
        kalinikos_slavin_p_nn(
            k_abs,
            p.thickness_m,
            mode_index,
            p.pinning,
            p.ks_surf,
            p.aex,
        )
    } else {
        (0.0, 0.0)
    };

    let ex_hz = f_m * alpha_ex * (k2 + kappa_sq);

    // Coordinate-free dynamic dipolar delta relative to uniform thin-film N_z = 1:
    //   Delta F_ab = f_M * P_nn * [(e_a . k_hat)(e_b . k_hat) - (e_a . z_hat)(e_b . z_hat)]
    let (df11, df22, df12) = if k_abs > 1e-12 && p_nn > 0.0 {
        let khx = kx / k_abs;
        let khy = ky / k_abs;
        let e1_k = eq.e1[0] * khx + eq.e1[1] * khy;
        let e2_k = eq.e2[0] * khx + eq.e2[1] * khy;
        let e1_z = eq.e1[2];
        let e2_z = eq.e2[2];
        (
            f_m * p_nn * (e1_k * e1_k - e1_z * e1_z),
            f_m * p_nn * (e2_k * e2_k - e2_z * e2_z),
            f_m * p_nn * (e1_k * e2_k - e1_z * e2_z),
        )
    } else {
        (0.0, 0.0, 0.0)
    };

    let f11 = p.gamma_over_2pi * eq.b11_t + ex_hz + df11;
    let f22 = p.gamma_over_2pi * eq.b22_t + ex_hz + df22;
    let f12 = p.gamma_over_2pi * eq.b12_t + df12;

    let det = f11 * f22 - f12 * f12;
    let f_sym = if det > 0.0 && (f11 + f22) > 0.0 {
        det.sqrt()
    } else {
        0.0
    };

    // Exact DMI nonreciprocal shifts under Fullmag exp(+i*omega*t - i*k.r) convention:
    // - Interfacial DMI (docs/physics/0404): df_iDMI = +(gamma/2pi)*(2 D_ind / Ms) * (z_hat x m0) . k
    // - Bulk DMI (docs/physics/0405):        df_bDMI = +(gamma/2pi)*(2 D_bulk / Ms) * (m0 . k)
    let df_idmi = if p.d_ind != 0.0 {
        p.gamma_over_2pi * (2.0 * p.d_ind / p.ms) * (-eq.m0[1] * kx + eq.m0[0] * ky)
    } else {
        0.0
    };
    let df_bdmi = if p.d_bulk != 0.0 {
        p.gamma_over_2pi * (2.0 * p.d_bulk / p.ms) * (eq.m0[0] * kx + eq.m0[1] * ky)
    } else {
        0.0
    };

    (f_sym + df_idmi + df_bdmi).max(0.0)
}

/// Evaluates directional group velocity `v_g(k) = 2π ∂f/∂k` [m/s] along `(cos φ, sin φ)`
/// using one-sided derivatives at `|k| -> 0` so the `|k|` dipolar cusp does not cancel.
fn evaluate_ks_group_velocity_m_per_s(
    p: &KsEvalParams,
    eq: &ThinFilmEquilibrium,
    k_signed: f64,
    cos_phi: f64,
    sin_phi: f64,
    mode_index: usize,
) -> f64 {
    let h = (k_signed.abs() * 1e-4).max(1.0e2);
    let eval_k = |ks: f64| evaluate_ks_diagonal_hz(p, eq, ks * cos_phi, ks * sin_phi, mode_index);
    let df_dk = if k_signed.abs() < 2.0 * h {
        if k_signed >= 0.0 {
            (eval_k(k_signed + h) - eval_k(k_signed)) / h
        } else {
            (eval_k(k_signed) - eval_k(k_signed - h)) / h
        }
    } else {
        (eval_k(k_signed + h) - eval_k(k_signed - h)) / (2.0 * h)
    };
    2.0 * PI * df_dk
}

/// Exact DMI nonreciprocal frequency shift [Hz] under Fullmag `exp(+i ω t - i k·r)`:
/// - Interfacial DMI (`0404`): `+(γ/2π) (2 D_ind / M_s) (ẑ × m_0)·k`
/// - Bulk DMI (`0405`):        `+(γ/2π) (2 D_bulk / M_s) (m_0·k)`
pub(crate) fn dmi_shift_hz(
    gamma_over_2pi: f64,
    ms: f64,
    m0: [f64; 3],
    d_ind: f64,
    d_bulk: f64,
    kx: f64,
    ky: f64,
) -> f64 {
    let df_idmi = if d_ind != 0.0 {
        gamma_over_2pi * (2.0 * d_ind / ms) * (-m0[1] * kx + m0[0] * ky)
    } else {
        0.0
    };
    let df_bdmi = if d_bulk != 0.0 {
        gamma_over_2pi * (2.0 * d_bulk / ms) * (m0[0] * kx + m0[1] * ky)
    } else {
        0.0
    };
    df_idmi + df_bdmi
}

pub(crate) fn default_k_axis() -> AxisSamplingSpec {
    AxisSamplingSpec {
        min: -20.0e6,
        max: 20.0e6,
        samples: 401,
        explicit_values: None,
    }
}

pub(crate) fn default_k2d_axis() -> AxisSamplingSpec {
    AxisSamplingSpec {
        min: -20.0e6,
        max: 20.0e6,
        samples: 81,
        explicit_values: None,
    }
}

pub(crate) fn resolve_mode_indices(sampling: &SamplingSpec) -> Result<Vec<usize>, AnalyticalModelError> {
    if let Some(max_modes) = sampling.max_modes {
        if max_modes == 0 || max_modes > 16 {
            return Err(AnalyticalModelError::InvalidParameter(
                "sampling.max_modes must be in 1..=16".into(),
            ));
        }
        let start = sampling.mode_index.unwrap_or(0);
        if start >= 64 {
            return Err(AnalyticalModelError::InvalidParameter(
                "sampling.mode_index must be < 64".into(),
            ));
        }
        return Ok((start..start + max_modes).collect());
    }
    let idx = sampling.mode_index.unwrap_or(0);
    if idx >= 64 {
        return Err(AnalyticalModelError::InvalidParameter(
            "sampling.mode_index must be < 64".into(),
        ));
    }
    Ok(vec![idx])
}

fn ks_branch_id(pinning: SurfacePinningBoundary, mode_index: usize) -> String {
    format!("ks-diag-{}-n{mode_index}", pinning.tag())
}

fn ks_mode_id(pinning: SurfacePinningBoundary, mode_index: usize) -> String {
    format!("ks-pssw-{}-n{mode_index}", pinning.tag())
}

impl AnalyticalModel for KalinikosSlavinModel {
    fn manifest(&self) -> AnalyticalModelManifest {
        let make_base_params = |ms: f64,
                                aex: f64,
                                b_ext: f64,
                                thickness_m: f64,
                                prop_deg: f64,
                                ku_perp: f64,
                                theta_h_deg: f64,
                                d_ind: f64|
         -> BTreeMap<String, f64> {
            let mut map = BTreeMap::new();
            map.insert("Ms".into(), ms);
            map.insert("Aex".into(), aex);
            map.insert("gamma_over_2pi".into(), DEFAULT_GAMMA_OVER_2PI_HZ_PER_T);
            map.insert("B_ext".into(), b_ext);
            map.insert("thickness_m".into(), thickness_m);
            map.insert("propagation_angle_deg".into(), prop_deg);
            map.insert("Ku_in_plane".into(), 0.0);
            map.insert("Ku_perp".into(), ku_perp);
            map.insert("field_polar_angle_deg".into(), theta_h_deg);
            map.insert("field_azimuth_deg".into(), 0.0);
            map.insert("D_ind".into(), d_ind);
            map.insert("D_bulk".into(), 0.0);
            map.insert("Ks_surf".into(), 0.0);
            map
        };

        let preset_py_de = make_base_params(800.0e3, 13.0e-12, 0.10, 50.0e-9, 90.0, 0.0, 90.0, 0.0);
        let preset_py_bv = make_base_params(800.0e3, 13.0e-12, 0.10, 50.0e-9, 0.0, 0.0, 90.0, 0.0);
        let preset_yig_fv =
            make_base_params(140.0e3, 3.7e-12, 0.30, 100.0e-9, 0.0, 0.0, 0.0, 0.0);
        let preset_moon_idmi =
            make_base_params(1200.0e3, 15.0e-12, 0.20, 20.0e-9, 90.0, 350.0e3, 90.0, 1.2e-3);

        let b_unp_0 = ks_branch_id(SurfacePinningBoundary::Unpinned, 0);
        let m_unp_0 = ks_mode_id(SurfacePinningBoundary::Unpinned, 0);

        AnalyticalModelManifest {
            model_id: KS_MODEL_ID.into(),
            model_version: KS_MODEL_VERSION.into(),
            contract_version: crate::ANALYTICAL_CONTRACT_VERSION.into(),
            title: "Kalinikos–Slavin (1986) Diagonal Dipole–Exchange".into(),
            short_title: "Kalinikos–Slavin".into(),
            category: AnalyticalModelCategory::SpinWaveDispersion,
            summary: "Diagonal dipole-exchange spin-wave dispersion f(k), 2D iso-frequency surface f(kx, ky), and group velocity vg(k) for thin ferromagnetic films across BVMSW, MSSW/Damon–Eshbach, FVMSW, arbitrary oblique fields, surface spin pinning, and interfacial/bulk DMI.".into(),
            formulations: vec![
                ModelFormulationDescriptor {
                    id: FORMULATION_DIAGONAL_UNPINNED.into(),
                    label: "Diagonal · Totally unpinned spins".into(),
                    description: "Kalinikos–Slavin (1986) Eqs. (28) & (45) with free surface boundary conditions (∂m/∂z = 0, κ_n = nπ/d, n >= 0).".into(),
                    equation_latex: r"f_n(\mathbf{k}) = \sqrt{F_{11} F_{22} - F_{12}^2} + \Delta f_{\mathrm{DMI}}(\mathbf{k}), \quad P_{00}(kd) = 1 - \frac{1 - e^{-kd}}{kd}".into(),
                    is_default: true,
                },
                ModelFormulationDescriptor {
                    id: FORMULATION_DIAGONAL_PINNED.into(),
                    label: "Diagonal · Totally pinned spins".into(),
                    description: "Kalinikos–Slavin (1986) Eqs. (27) & (45) with totally pinned surface spins (m = 0 at z = ±d/2, κ_n = (n+1)π/d).".into(),
                    equation_latex: r"P_{nn}^{\mathrm{pinned}}(kd) = \frac{k^2}{k^2+\kappa_n^2} + \frac{2k\kappa_n^2}{d(k^2+\kappa_n^2)^2}\left(1 - (-1)^{n+1}e^{-kd}\right)".into(),
                    is_default: false,
                },
                ModelFormulationDescriptor {
                    id: FORMULATION_DIAGONAL_PARTIAL_PINNING.into(),
                    label: "Diagonal · Partial Rado–Weertman pinning".into(),
                    description: "Symmetric partial surface spin pinning (±∂Φ/∂z + (K_s/A_ex)Φ = 0), supporting both trigonometric (K_s >= 0) and surface-localized hyperbolic (K_s < 0) modes.".into(),
                    equation_latex: r"u\tan u = \frac{K_s d}{2 A_{\mathrm{ex}}} \text{ (even)}, \qquad -u\cot u = \frac{K_s d}{2 A_{\mathrm{ex}}} \text{ (odd)}".into(),
                    is_default: false,
                },
            ],
            extensions: vec![
                ModelExtensionDescriptor {
                    id: EFFECT_DIPOLE_EXCHANGE.into(),
                    label: "Dipole–exchange dispersion".into(),
                    description: "Include finite-thickness dipolar matrix element P_nn(kd) and isotropic exchange stiffness A_ex.".into(),
                    default_enabled: true,
                    parameter_ids: vec!["Aex".into(), "thickness_m".into()],
                    allowed_formulations: vec![],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_PERPENDICULAR_PMA.into(),
                    label: "Perpendicular anisotropy (PMA)".into(),
                    description: "Include out-of-plane uniaxial anisotropy Ku_perp along ẑ.".into(),
                    default_enabled: false,
                    parameter_ids: vec!["Ku_perp".into()],
                    allowed_formulations: vec![],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_UNIAXIAL_IN_PLANE.into(),
                    label: "Uniaxial in-plane anisotropy".into(),
                    description: "Include in-plane easy-axis anisotropy Ku_in_plane along x̂.".into(),
                    default_enabled: false,
                    parameter_ids: vec!["Ku_in_plane".into()],
                    allowed_formulations: vec![],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_OBLIQUE_TILT.into(),
                    label: "Oblique / out-of-plane field tilt".into(),
                    description: "Apply static external field at polar angle θ_H from ẑ (0° = OOP FVMSW, 90° = in-plane DE/BV) and azimuth φ_H via Smit–Beljers equilibrium.".into(),
                    default_enabled: false,
                    parameter_ids: vec!["field_polar_angle_deg".into(), "field_azimuth_deg".into()],
                    allowed_formulations: vec![],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_INTERFACIAL_DMI.into(),
                    label: "Interfacial (Néel) DMI".into(),
                    description: "Include linear nonreciprocal shift Δf_iDMI = +(γ/2π)(2 D_ind / M_s) (ẑ × m₀)·k (Moon et al. 2013, Fullmag 0404).".into(),
                    default_enabled: false,
                    parameter_ids: vec!["D_ind".into()],
                    allowed_formulations: vec![],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_BULK_DMI.into(),
                    label: "Bulk (Bloch) DMI".into(),
                    description: "Include linear nonreciprocal shift Δf_bDMI = +(γ/2π)(2 D_bulk / M_s) (m₀·k) (Fullmag 0405).".into(),
                    default_enabled: false,
                    parameter_ids: vec!["D_bulk".into()],
                    allowed_formulations: vec![],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_SURFACE_PINNING_KS.into(),
                    label: "Surface anisotropy pinning Ks".into(),
                    description: "Surface anisotropy energy density K_s [J/m²] entering Rado–Weertman pinning d_pin = K_s / A_ex. Requires diagonal_partial_pinning formulation.".into(),
                    default_enabled: false,
                    parameter_ids: vec!["Ks_surf".into()],
                    allowed_formulations: vec![FORMULATION_DIAGONAL_PARTIAL_PINNING.into()],
                },
            ],
            forbidden_combinations: vec![
                ForbiddenCompositionRule {
                    formulation_id: Some(FORMULATION_DIAGONAL_UNPINNED.into()),
                    conflicting_effects: vec![EFFECT_SURFACE_PINNING_KS.into()],
                    reason: "Surface pinning parameter Ks_surf cannot be combined with diagonal_unpinned (Ks = 0 fixed); switch formulation to diagonal_partial_pinning.".into(),
                },
                ForbiddenCompositionRule {
                    formulation_id: Some(FORMULATION_DIAGONAL_PINNED.into()),
                    conflicting_effects: vec![EFFECT_SURFACE_PINNING_KS.into()],
                    reason: "Surface pinning parameter Ks_surf cannot be combined with diagonal_pinned (Ks -> ∞ fixed); switch formulation to diagonal_partial_pinning.".into(),
                },
            ],
            parameters: vec![
                ParameterDescriptor {
                    id: "Ms".into(),
                    symbol: "Ms".into(),
                    latex: r"M_s".into(),
                    label: "Saturation magnetization".into(),
                    si_unit: "A/m".into(),
                    display_unit: "kA/m".into(),
                    display_scale: 1e-3,
                    default_value_si: 800.0e3,
                    min_si: Some(1.0),
                    max_si: Some(3.0e6),
                    required: true,
                    fittable: true,
                    group: "material".into(),
                    visible_when_effects: vec![],
                    description: "Spontaneous saturation magnetization of the ferromagnetic film.".into(),
                },
                ParameterDescriptor {
                    id: "Aex".into(),
                    symbol: "Aex".into(),
                    latex: r"A_{\mathrm{ex}}".into(),
                    label: "Exchange stiffness".into(),
                    si_unit: "J/m".into(),
                    display_unit: "pJ/m".into(),
                    display_scale: 1e12,
                    default_value_si: 13.0e-12,
                    min_si: Some(0.0),
                    max_si: Some(200.0e-12),
                    required: true,
                    fittable: true,
                    group: "material".into(),
                    visible_when_effects: vec![EFFECT_DIPOLE_EXCHANGE.into()],
                    description: "Isotropic exchange stiffness constant A_ex.".into(),
                },
                ParameterDescriptor {
                    id: "gamma_over_2pi".into(),
                    symbol: "γ/2π".into(),
                    latex: r"\gamma/(2\pi)".into(),
                    label: "Gyromagnetic ratio γ/2π".into(),
                    si_unit: "Hz/T".into(),
                    display_unit: "GHz/T".into(),
                    display_scale: 1e-9,
                    default_value_si: DEFAULT_GAMMA_OVER_2PI_HZ_PER_T,
                    min_si: Some(1.0e9),
                    max_si: Some(100.0e9),
                    required: true,
                    fittable: true,
                    group: "material".into(),
                    visible_when_effects: vec![],
                    description: "Reduced gyromagnetic ratio γ/(2π).".into(),
                },
                ParameterDescriptor {
                    id: "B_ext".into(),
                    symbol: "B_ext".into(),
                    latex: r"B_{\mathrm{ext}}".into(),
                    label: "Static external field".into(),
                    si_unit: "T".into(),
                    display_unit: "mT".into(),
                    display_scale: 1e3,
                    default_value_si: 0.10,
                    min_si: Some(0.0),
                    max_si: Some(20.0),
                    required: true,
                    fittable: false,
                    group: "field".into(),
                    visible_when_effects: vec![],
                    description: "Magnitude of static bias magnetic induction μ0 H_ext.".into(),
                },
                ParameterDescriptor {
                    id: "thickness_m".into(),
                    symbol: "d".into(),
                    latex: r"d".into(),
                    label: "Film thickness d".into(),
                    si_unit: "m".into(),
                    display_unit: "nm".into(),
                    display_scale: 1e9,
                    default_value_si: 50.0e-9,
                    min_si: Some(0.2e-9),
                    max_si: Some(1.0e-3),
                    required: true,
                    fittable: true,
                    group: "geometry".into(),
                    visible_when_effects: vec![EFFECT_DIPOLE_EXCHANGE.into()],
                    description: "Ferromagnetic film thickness along ẑ.".into(),
                },
                ParameterDescriptor {
                    id: "propagation_angle_deg".into(),
                    symbol: "φ_k".into(),
                    latex: r"\varphi_k".into(),
                    label: "Wavevector angle φ_k".into(),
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
                    description: "In-plane propagation angle of k from +x̂ for 1D f(k) / vg(k) (0° = BVMSW, 90° = DE/MSSW when B_ext ∥ x̂). Overridden by sampling.propagation_angle_rad when provided.".into(),
                },
                ParameterDescriptor {
                    id: "Ku_in_plane".into(),
                    symbol: "Ku_∥".into(),
                    latex: r"K_{u,\parallel}".into(),
                    label: "In-plane uniaxial anisotropy".into(),
                    si_unit: "J/m^3".into(),
                    display_unit: "kJ/m³".into(),
                    display_scale: 1e-3,
                    default_value_si: 0.0,
                    min_si: Some(-5.0e6),
                    max_si: Some(5.0e6),
                    required: false,
                    fittable: true,
                    group: "anisotropy".into(),
                    visible_when_effects: vec![EFFECT_UNIAXIAL_IN_PLANE.into()],
                    description: "First-order uniaxial in-plane anisotropy along x̂.".into(),
                },
                ParameterDescriptor {
                    id: "Ku_perp".into(),
                    symbol: "Ku_⊥".into(),
                    latex: r"K_{u,\perp}".into(),
                    label: "Perpendicular anisotropy (PMA)".into(),
                    si_unit: "J/m^3".into(),
                    display_unit: "kJ/m³".into(),
                    display_scale: 1e-3,
                    default_value_si: 0.0,
                    min_si: Some(-5.0e6),
                    max_si: Some(5.0e6),
                    required: false,
                    fittable: true,
                    group: "anisotropy".into(),
                    visible_when_effects: vec![EFFECT_PERPENDICULAR_PMA.into()],
                    description: "First-order perpendicular uniaxial anisotropy along ẑ.".into(),
                },
                ParameterDescriptor {
                    id: "field_polar_angle_deg".into(),
                    symbol: "θ_H".into(),
                    latex: r"\theta_H".into(),
                    label: "Field polar angle θ_H".into(),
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
                    description: "External field polar angle from film normal ẑ (90° = in-plane DE/BV, 0° = OOP FVMSW).".into(),
                },
                ParameterDescriptor {
                    id: "field_azimuth_deg".into(),
                    symbol: "φ_H".into(),
                    latex: r"\phi_H".into(),
                    label: "Field azimuth angle φ_H".into(),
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
                    description: "In-plane external field azimuth from x̂.".into(),
                },
                ParameterDescriptor {
                    id: "D_ind".into(),
                    symbol: "D_ind".into(),
                    latex: r"D_{\mathrm{ind}}".into(),
                    label: "Interfacial (Néel) DMI".into(),
                    si_unit: "J/m^2".into(),
                    display_unit: "mJ/m²".into(),
                    display_scale: 1e3,
                    default_value_si: 0.0,
                    min_si: Some(-20.0e-3),
                    max_si: Some(20.0e-3),
                    required: false,
                    fittable: true,
                    group: "dmi".into(),
                    visible_when_effects: vec![EFFECT_INTERFACIAL_DMI.into()],
                    description: "Interfacial Dzyaloshinskii–Moriya interaction constant (Fullmag 0404 convention).".into(),
                },
                ParameterDescriptor {
                    id: "D_bulk".into(),
                    symbol: "D_bulk".into(),
                    latex: r"D_{\mathrm{bulk}}".into(),
                    label: "Bulk (Bloch) DMI".into(),
                    si_unit: "J/m^2".into(),
                    display_unit: "mJ/m²".into(),
                    display_scale: 1e3,
                    default_value_si: 0.0,
                    min_si: Some(-20.0e-3),
                    max_si: Some(20.0e-3),
                    required: false,
                    fittable: true,
                    group: "dmi".into(),
                    visible_when_effects: vec![EFFECT_BULK_DMI.into()],
                    description: "Isotropic bulk Dzyaloshinskii–Moriya interaction constant (Fullmag 0405 convention).".into(),
                },
                ParameterDescriptor {
                    id: "Ks_surf".into(),
                    symbol: "K_s".into(),
                    latex: r"K_s".into(),
                    label: "Surface anisotropy K_s".into(),
                    si_unit: "J/m^2".into(),
                    display_unit: "mJ/m²".into(),
                    display_scale: 1e3,
                    default_value_si: 0.0,
                    min_si: Some(-10.0e-3),
                    max_si: Some(10.0e-3),
                    required: false,
                    fittable: true,
                    group: "anisotropy".into(),
                    visible_when_effects: vec![EFFECT_SURFACE_PINNING_KS.into()],
                    description: "Symmetric surface pinning anisotropy energy density (d_pin = K_s / A_ex).".into(),
                },
            ],
            // Exposes wavevector-domain dispersion quantities (f_of_k, f_of_kx_ky, v_g_of_k)
            // plus the exact k=0 uniform/PSSW scalar frequency marker (f0_scalar) for FFT overlays.
            outputs: vec![
                AnalyticalQuantityKind::FOfK.descriptor(),
                AnalyticalQuantityKind::FOfKxKy.descriptor(),
                AnalyticalQuantityKind::VgOfK.descriptor(),
                AnalyticalQuantityKind::F0Scalar.descriptor(),
            ],
            publications: vec![
                PublicationCitation {
                    authors: "B. A. Kalinikos & A. N. Slavin".into(),
                    title: "Theory of dipole-exchange spin wave spectrum for ferromagnetic films with mixed exchange boundary conditions".into(),
                    journal: "Journal of Physics C: Solid State Physics 19, 7013–7033".into(),
                    year: 1986,
                    doi: Some("10.1088/0022-3719/19/35/014".into()),
                    equations: vec!["Eq. (27)".into(), "Eq. (28)".into(), "Eq. (45)".into(), "Eq. (48)".into()],
                },
                PublicationCitation {
                    authors: "J.-H. Moon, S.-M. Seo, K.-J. Lee, K.-W. Kim, J. Ryu, H.-W. Lee, R. D. McMichael & M. D. Stiles".into(),
                    title: "Spin-wave propagation in the presence of interfacial Dzyaloshinskii–Moriya interaction".into(),
                    journal: "Physical Review B 88, 184404".into(),
                    year: 2013,
                    doi: Some("10.1103/PhysRevB.88.184404".into()),
                    equations: vec!["Eq. (17)".into()],
                },
            ],
            presets: vec![
                PublicationPreset {
                    preset_id: "ks_1986_py_50nm_de".into(),
                    label: "Kalinikos–Slavin (1986) · Permalloy 50 nm Damon–Eshbach (MSSW)".into(),
                    description: "In-plane Permalloy 50 nm film (Ms=800 kA/m, Aex=13 pJ/m, B_ext=100 mT, unpinned n=0) with k ⊥ M₀ (φ_k = 90°).".into(),
                    citation_index: 0,
                    figure_ref: "Kalinikos & Slavin (1986) Eq. (45) DE branch".into(),
                    formulation_id: FORMULATION_DIAGONAL_UNPINNED.into(),
                    enabled_effects: vec![EFFECT_DIPOLE_EXCHANGE.into()],
                    parameters_si: preset_py_de,
                    default_quantity: AnalyticalQuantityKind::FOfK,
                    default_sampling: SamplingSpec {
                        axis_x: Some(AxisSamplingSpec {
                            min: -20.0e6,
                            max: 20.0e6,
                            samples: 401,
                            explicit_values: None,
                        }),
                        propagation_angle_rad: Some(0.5 * PI),
                        mode_index: Some(0),
                        ..Default::default()
                    },
                    expected_reference_points: vec![
                        PresetReferencePoint {
                            x_si: 0.0,
                            y_si: 9.317_230_703_729e9,
                            rel_tolerance: 1e-10,
                            label: "k = 0 rad/μm (Kittel limit)".into(),
                            branch_id: Some(b_unp_0.clone()),
                            mode_id: Some(m_unp_0.clone()),
                            sample_id: Some("ks-py-de:ref-k0".into()),
                        },
                        PresetReferencePoint {
                            x_si: 5.0e6,
                            y_si: 1.298_035_227_393e10,
                            rel_tolerance: 1e-10,
                            label: "k = 5 rad/μm".into(),
                            branch_id: Some(b_unp_0.clone()),
                            mode_id: Some(m_unp_0.clone()),
                            sample_id: Some("ks-py-de:ref-k5".into()),
                        },
                        PresetReferencePoint {
                            x_si: 10.0e6,
                            y_si: 1.493_259_779_087e10,
                            rel_tolerance: 1e-10,
                            label: "k = 10 rad/μm".into(),
                            branch_id: Some(b_unp_0.clone()),
                            mode_id: Some(m_unp_0.clone()),
                            sample_id: Some("ks-py-de:ref-k10".into()),
                        },
                        PresetReferencePoint {
                            x_si: 20.0e6,
                            y_si: 1.684_738_223_643e10,
                            rel_tolerance: 1e-10,
                            label: "k = 20 rad/μm".into(),
                            branch_id: Some(b_unp_0.clone()),
                            mode_id: Some(m_unp_0.clone()),
                            sample_id: Some("ks-py-de:ref-k20".into()),
                        },
                    ],
                },
                PublicationPreset {
                    preset_id: "ks_1986_py_50nm_bv".into(),
                    label: "Kalinikos–Slavin (1986) · Permalloy 50 nm Backward Volume (BVMSW)".into(),
                    description: "In-plane Permalloy 50 nm film (Ms=800 kA/m, Aex=13 pJ/m, B_ext=100 mT, unpinned n=0) with k ∥ M₀ (φ_k = 0°) exhibiting negative low-k group velocity.".into(),
                    citation_index: 0,
                    figure_ref: "Kalinikos & Slavin (1986) Eq. (45) BV branch".into(),
                    formulation_id: FORMULATION_DIAGONAL_UNPINNED.into(),
                    enabled_effects: vec![EFFECT_DIPOLE_EXCHANGE.into()],
                    parameters_si: preset_py_bv,
                    default_quantity: AnalyticalQuantityKind::FOfK,
                    default_sampling: SamplingSpec {
                        axis_x: Some(AxisSamplingSpec {
                            min: -20.0e6,
                            max: 20.0e6,
                            samples: 401,
                            explicit_values: None,
                        }),
                        propagation_angle_rad: Some(0.0),
                        mode_index: Some(0),
                        ..Default::default()
                    },
                    expected_reference_points: vec![
                        PresetReferencePoint {
                            x_si: 0.0,
                            y_si: 9.317_230_703_729e9,
                            rel_tolerance: 1e-10,
                            label: "k = 0 rad/μm".into(),
                            branch_id: Some(b_unp_0.clone()),
                            mode_id: Some(m_unp_0.clone()),
                            sample_id: Some("ks-py-bv:ref-k0".into()),
                        },
                        PresetReferencePoint {
                            x_si: 5.0e6,
                            y_si: 8.854_969_249_712e9,
                            rel_tolerance: 1e-10,
                            label: "k = 5 rad/μm (negative dispersion)".into(),
                            branch_id: Some(b_unp_0.clone()),
                            mode_id: Some(m_unp_0.clone()),
                            sample_id: Some("ks-py-bv:ref-k5".into()),
                        },
                        PresetReferencePoint {
                            x_si: 20.0e6,
                            y_si: 8.150_294_283_439e9,
                            rel_tolerance: 1e-10,
                            label: "k = 20 rad/μm".into(),
                            branch_id: Some(b_unp_0.clone()),
                            mode_id: Some(m_unp_0.clone()),
                            sample_id: Some("ks-py-bv:ref-k20".into()),
                        },
                    ],
                },
                PublicationPreset {
                    preset_id: "ks_1986_yig_100nm_fvmsw".into(),
                    label: "Kalinikos–Slavin (1986) · YIG 100 nm Out-of-Plane FVMSW".into(),
                    description: "Perpendicularly saturated YIG 100 nm film (Ms=140 kA/m, Aex=3.7 pJ/m, B_ext=300 mT, θ_H=0°) exhibiting isotropic forward-volume dispersion.".into(),
                    citation_index: 0,
                    figure_ref: "Kalinikos & Slavin (1986) Eq. (48) FVMSW".into(),
                    formulation_id: FORMULATION_DIAGONAL_UNPINNED.into(),
                    enabled_effects: vec![
                        EFFECT_DIPOLE_EXCHANGE.into(),
                        EFFECT_OBLIQUE_TILT.into(),
                    ],
                    parameters_si: preset_yig_fv,
                    default_quantity: AnalyticalQuantityKind::FOfK,
                    default_sampling: SamplingSpec {
                        axis_x: Some(AxisSamplingSpec {
                            min: 0.0,
                            max: 25.0e6,
                            samples: 251,
                            explicit_values: None,
                        }),
                        propagation_angle_rad: Some(0.0),
                        mode_index: Some(0),
                        ..Default::default()
                    },
                    expected_reference_points: vec![
                        PresetReferencePoint {
                            x_si: 0.0,
                            y_si: 3.477_078_462_617e9,
                            rel_tolerance: 1e-10,
                            label: "k = 0 rad/μm".into(),
                            branch_id: Some(b_unp_0.clone()),
                            mode_id: Some(m_unp_0.clone()),
                            sample_id: Some("ks-yig-fv:ref-k0".into()),
                        },
                        PresetReferencePoint {
                            x_si: 5.0e6,
                            y_si: 4.005_056_739_067e9,
                            rel_tolerance: 1e-10,
                            label: "k = 5 rad/μm".into(),
                            branch_id: Some(b_unp_0.clone()),
                            mode_id: Some(m_unp_0.clone()),
                            sample_id: Some("ks-yig-fv:ref-k5".into()),
                        },
                        PresetReferencePoint {
                            x_si: 20.0e6,
                            y_si: 5.286_949_837_276e9,
                            rel_tolerance: 1e-10,
                            label: "k = 20 rad/μm".into(),
                            branch_id: Some(b_unp_0.clone()),
                            mode_id: Some(m_unp_0.clone()),
                            sample_id: Some("ks-yig-fv:ref-k20".into()),
                        },
                    ],
                },
                PublicationPreset {
                    preset_id: "moon_2013_pt_cofeb_idmi".into(),
                    label: "Moon et al. (2013) · Pt/CoFeB 20 nm Interfacial DMI".into(),
                    description: "Nonreciprocal Damon–Eshbach spin waves in Pt/CoFeB (Ms=1200 kA/m, Aex=15 pJ/m, d=20 nm, Ku_perp=350 kJ/m³, D_ind=1.2 mJ/m²).".into(),
                    citation_index: 1,
                    figure_ref: "Moon et al. (2013) Eq. (17)".into(),
                    formulation_id: FORMULATION_DIAGONAL_UNPINNED.into(),
                    enabled_effects: vec![
                        EFFECT_DIPOLE_EXCHANGE.into(),
                        EFFECT_PERPENDICULAR_PMA.into(),
                        EFFECT_INTERFACIAL_DMI.into(),
                    ],
                    parameters_si: preset_moon_idmi,
                    default_quantity: AnalyticalQuantityKind::FOfK,
                    default_sampling: SamplingSpec {
                        axis_x: Some(AxisSamplingSpec {
                            min: -20.0e6,
                            max: 20.0e6,
                            samples: 401,
                            explicit_values: None,
                        }),
                        propagation_angle_rad: Some(0.5 * PI),
                        mode_index: Some(0),
                        ..Default::default()
                    },
                    expected_reference_points: vec![
                        PresetReferencePoint {
                            x_si: -10.0e6,
                            y_si: 1.575_381_632_123e10,
                            rel_tolerance: 1e-10,
                            label: "k = -10 rad/μm".into(),
                            branch_id: Some(b_unp_0.clone()),
                            mode_id: Some(m_unp_0.clone()),
                            sample_id: Some("moon-2013:ref-km10".into()),
                        },
                        PresetReferencePoint {
                            x_si: 0.0,
                            y_si: 1.329_122_220_532e10,
                            rel_tolerance: 1e-10,
                            label: "k = 0 rad/μm".into(),
                            branch_id: Some(b_unp_0.clone()),
                            mode_id: Some(m_unp_0.clone()),
                            sample_id: Some("moon-2013:ref-k0".into()),
                        },
                        PresetReferencePoint {
                            x_si: 10.0e6,
                            y_si: 1.687_481_437_819e10,
                            rel_tolerance: 1e-10,
                            label: "k = +10 rad/μm".into(),
                            branch_id: Some(b_unp_0),
                            mode_id: Some(m_unp_0),
                            sample_id: Some("moon-2013:ref-kp10".into()),
                        },
                    ],
                },
            ],
            implementation_validation_status: ImplementationValidationStatus::VerifiedPublicationReproduction,
            capabilities: ModelCapabilities {
                evaluate: true,
                fit: true,
                validate: true,
                parameter_sweep: true,
            },
            documentation: ModelDocumentation {
                overview_md: "Computes diagonal dipole–exchange spin-wave dispersion $f_n(k)$, 2D iso-frequency dispersion surface $f_n(k_x, k_y)$, and directional group velocity $v_g(k) = 2\\pi\\,\\partial f_n/\\partial k$ for laterally infinite thin ferromagnetic films across BVMSW, MSSW/DE, FVMSW, oblique fields, Rado–Weertman surface pinning, and interfacial/bulk DMI.".into(),
                equations: vec![
                    EquationDoc {
                        label: "Kalinikos–Slavin diagonal dipole–exchange dispersion".into(),
                        latex: r"f_n(\mathbf{k}) = \sqrt{F_{11} F_{22} - F_{12}^2} + \Delta f_{\mathrm{iDMI}}(\mathbf{k}) + \Delta f_{\mathrm{bDMI}}(\mathbf{k})".into(),
                        description: "Diagonal tangent-frame dispersion with coordinate-free Smit–Beljers equilibrium, exchange stiffness, dynamic dipolar matrix element P_nn(kd), and linear DMI shifts.".into(),
                    },
                    EquationDoc {
                        label: "Unpinned diagonal dipolar matrix element P_nn(kd)".into(),
                        latex: r"P_{nn}^{\mathrm{unpinned}}(kd) = \frac{k^2}{k^2+\kappa_n^2} - \frac{2}{1+\delta_{n0}}\frac{k^4}{(k^2+\kappa_n^2)^2\,kd}\left(1 - (-1)^n e^{-kd}\right)".into(),
                        description: "Exact Kalinikos–Slavin (1986) Eq. (28) for free surface boundary conditions (κ_n = nπ/d).".into(),
                    },
                    EquationDoc {
                        label: "Interfacial and bulk DMI nonreciprocal shift".into(),
                        latex: r"\Delta f_{\mathrm{DMI}}(\mathbf{k}) = \frac{\gamma}{2\pi}\frac{2 D_{\mathrm{ind}}}{M_s}(\hat{\mathbf{z}}\times\mathbf{m}_0)\cdot\mathbf{k} + \frac{\gamma}{2\pi}\frac{2 D_{\mathrm{bulk}}}{M_s}(\mathbf{m}_0\cdot\mathbf{k})".into(),
                        description: "Linear wavevector asymmetry matching Fullmag 0404/0405 under exp(+iωt - ik·r).".into(),
                    },
                ],
                assumptions_md: "- Laterally infinite thin film in open space with uniform static magnetization $\\mathbf{m}_0$ and spatially uniform $(M_s, A_{\\mathrm{ex}}, K_u, D)$.\n- Diagonal approximation neglects off-diagonal dipole-exchange hybridization ($P_{nn'}, Q_{nn'}$ for $n \\ne n'$); accurate for thin films ($d \\lesssim 80\\,\\mathrm{nm}$) or well-separated PSSW subbands.\n- Linear small-amplitude spin waves; damping shift $\\mathcal{O}(\\alpha^2)$ omitted.\n- Bulk DMI boundary twist on top/bottom film surfaces ($2A\\partial_\\nu\\mathbf{m} + D_b(\\mathbf{m}\\times\\boldsymbol{\\nu})=0$) is neglected in the diagonal thin-film basis.".into(),
                validation_summary_md: "Verified against direct 2D quadrature of $P_{nn}(kd)$ ($< 2\\times 10^{-6}$), exact $k \\to 0$ parity with `fmr.kittel` ($< 10^{-11}$), Kalinikos–Slavin (1986) DE/BV/FVMSW reference points ($< 10^{-10}$), Moon et al. (2013) DMI asymmetry $f(+k)-f(-k)$ ($< 10^{-12}$), and bounded fitting of $(M_s, A_{\\mathrm{ex}}, D_{\\mathrm{ind}})$.".into(),
                python_example: "import math\nimport fullmag as fm\n\npreset = fm.analysis.models.load_preset(\"dispersion.kalinikos_slavin\", \"ks_1986_py_50nm_de\")\nres = fm.analysis.models.evaluate(\n    \"dispersion.kalinikos_slavin\",\n    formulation=preset[\"formulation_id\"],\n    effects=preset[\"enabled_effects\"],\n    parameters=preset[\"parameters_si\"],\n    quantity=\"f_of_k\",\n    sampling={\"axis_x\": {\"min\": -20e6, \"max\": 20e6, \"samples\": 201}, \"propagation_angle_rad\": math.pi / 2, \"max_modes\": 2},\n)\nprint(res[\"provenance\"][\"model_id\"], len(res[\"payload\"][\"branches\"]))\n".into(),
            },
        }
    }

    fn evaluate(&self, request: &EvaluateRequest) -> Result<EvaluateResult, AnalyticalModelError> {
        let manifest = self.manifest();
        if !manifest.supports_quantity(request.quantity) {
            return Err(AnalyticalModelError::UnsupportedQuantity(format!(
                "model '{}' does not output quantity '{}'",
                manifest.model_id,
                request.quantity.as_str()
            )));
        }

        let normalized_effects =
            manifest.validate_composition(&request.formulation_id, &request.enabled_effects)?;
        let resolved_params = manifest.resolve_parameters(&request.parameters_si)?;
        let effect_set: BTreeSet<&str> = normalized_effects.iter().map(|s| s.as_str()).collect();
        let eval_params = KsEvalParams::from_resolved(
            &request.formulation_id,
            &resolved_params,
            &effect_set,
            request.sampling.propagation_angle_rad,
        );
        let eq = solve_thin_film_equilibrium(&eval_params);
        let mode_indices = resolve_mode_indices(&request.sampling)?;

        let mut warnings = Vec::new();
        if eval_params.thickness_m > 80.0e-9 && eval_params.use_dipole_exchange {
            warnings.push(
                "Film thickness exceeds 80 nm: diagonal Kalinikos–Slavin neglects off-diagonal DE–PSSW hybridization (P_nn', Q_nn').".into(),
            );
        }

        let applicability = self.assess_applicability(
            &request.formulation_id,
            &normalized_effects,
            &resolved_params,
            request.simulation_context.as_ref(),
        );

        let payload = match request.quantity {
            AnalyticalQuantityKind::F0Scalar => {
                let n = mode_indices[0];
                let f0_hz = evaluate_ks_diagonal_hz(&eval_params, &eq, 0.0, 0.0, n);
                let branch_id = ks_branch_id(eval_params.pinning, n);
                let mode_id = ks_mode_id(eval_params.pinning, n);
                EvaluatedQuantityPayload::Scalar {
                    branch_id: branch_id.clone(),
                    mode_id: Some(mode_id),
                    sample_id: format!("{branch_id}:k0"),
                    value_si: f0_hz,
                    unit_si: "Hz".into(),
                    label: format!(
                        "KS f0 (k=0, n={n}, {}) @ {:.1} mT",
                        eval_params.pinning.tag(),
                        eval_params.b_ext * 1e3
                    ),
                }
            }
            AnalyticalQuantityKind::FOfK | AnalyticalQuantityKind::VgOfK => {
                let axis = request
                    .sampling
                    .axis_x
                    .clone()
                    .unwrap_or_else(default_k_axis);
                let x_si = axis
                    .sample_points()
                    .map_err(AnalyticalModelError::InvalidParameter)?;
                let (sin_phi, cos_phi) = eval_params.propagation_angle_rad.sin_cos();
                let is_vg = request.quantity == AnalyticalQuantityKind::VgOfK;
                let mut branches = Vec::new();

                if let (Some(ref sweep_id), true) = (
                    &request.sampling.sweep_param_id,
                    !request.sampling.sweep_values_si.is_empty(),
                ) {
                    if !manifest.parameters.iter().any(|p| p.id == *sweep_id) {
                        return Err(AnalyticalModelError::InvalidParameter(format!(
                            "unknown sweep parameter '{sweep_id}'"
                        )));
                    }
                    let primary_n = mode_indices[0];
                    for (idx, &sweep_val) in request.sampling.sweep_values_si.iter().enumerate() {
                        let mut swept_map = resolved_params.clone();
                        swept_map.insert(sweep_id.clone(), sweep_val);
                        let swept_resolved = manifest.resolve_parameters(&swept_map)?;
                        let swept_p = KsEvalParams::from_resolved(
                            &request.formulation_id,
                            &swept_resolved,
                            &effect_set,
                            request.sampling.propagation_angle_rad,
                        );
                        let swept_eq = solve_thin_film_equilibrium(&swept_p);
                        let (s_sin, s_cos) = swept_p.propagation_angle_rad.sin_cos();
                        let y_si: Vec<f64> = x_si
                            .iter()
                            .map(|&k| {
                                if is_vg {
                                    evaluate_ks_group_velocity_m_per_s(
                                        &swept_p, &swept_eq, k, s_cos, s_sin, primary_n,
                                    )
                                } else {
                                    evaluate_ks_diagonal_hz(
                                        &swept_p,
                                        &swept_eq,
                                        k * s_cos,
                                        k * s_sin,
                                        primary_n,
                                    )
                                }
                            })
                            .collect();
                        let branch_id = format!(
                            "ks-diag-{}-sweep-{sweep_id}-{idx}",
                            eval_params.pinning.tag()
                        );
                        let sample_ids = build_sample_ids(&branch_id, x_si.len());
                        branches.push(EvaluatedBranch {
                            branch_id,
                            mode_id: Some(ks_mode_id(eval_params.pinning, primary_n)),
                            label: format!("n={primary_n}, {sweep_id}={sweep_val:.4e}"),
                            mode_index: primary_n,
                            sample_ids,
                            x_si: x_si.clone(),
                            y_si,
                        });
                    }
                } else {
                    for &n in &mode_indices {
                        let y_si: Vec<f64> = x_si
                            .iter()
                            .map(|&k| {
                                if is_vg {
                                    evaluate_ks_group_velocity_m_per_s(
                                        &eval_params,
                                        &eq,
                                        k,
                                        cos_phi,
                                        sin_phi,
                                        n,
                                    )
                                } else {
                                    evaluate_ks_diagonal_hz(
                                        &eval_params,
                                        &eq,
                                        k * cos_phi,
                                        k * sin_phi,
                                        n,
                                    )
                                }
                            })
                            .collect();
                        let branch_id = ks_branch_id(eval_params.pinning, n);
                        let mode_id = ks_mode_id(eval_params.pinning, n);
                        let sample_ids = build_sample_ids(&branch_id, x_si.len());
                        branches.push(EvaluatedBranch {
                            branch_id,
                            mode_id: Some(mode_id),
                            label: if n == 0 {
                                format!(
                                    "KS n=0 ({}, φ={:.0}°)",
                                    eval_params.pinning.tag(),
                                    eval_params.propagation_angle_rad.to_degrees()
                                )
                            } else {
                                format!("KS PSSW n={n} ({})", eval_params.pinning.tag())
                            },
                            mode_index: n,
                            sample_ids,
                            x_si: x_si.clone(),
                            y_si,
                        });
                    }
                }

                EvaluatedQuantityPayload::Curve1D {
                    x_label: "Wavevector k".into(),
                    x_unit_si: "rad/m".into(),
                    y_label: if is_vg {
                        "Group velocity vg".into()
                    } else {
                        "Frequency f".into()
                    },
                    y_unit_si: if is_vg { "m/s".into() } else { "Hz".into() },
                    branches,
                }
            }
            AnalyticalQuantityKind::FOfKxKy => {
                let axis_x = request
                    .sampling
                    .axis_x
                    .clone()
                    .unwrap_or_else(default_k2d_axis);
                let axis_y = request
                    .sampling
                    .axis_y
                    .clone()
                    .unwrap_or_else(default_k2d_axis);
                let x_si = axis_x
                    .sample_points()
                    .map_err(AnalyticalModelError::InvalidParameter)?;
                let y_si = axis_y
                    .sample_points()
                    .map_err(AnalyticalModelError::InvalidParameter)?;
                let total_pts = x_si.len().saturating_mul(y_si.len());
                if total_pts > 262_144 {
                    return Err(AnalyticalModelError::InvalidParameter(format!(
                        "2D dispersion grid size {}x{} ({total_pts}) exceeds 262144 point limit",
                        x_si.len(),
                        y_si.len()
                    )));
                }

                let mut grids = Vec::with_capacity(mode_indices.len());
                for &n in &mode_indices {
                    let mut z_si = Vec::with_capacity(total_pts);
                    for &ky in &y_si {
                        for &kx in &x_si {
                            z_si.push(evaluate_ks_diagonal_hz(&eval_params, &eq, kx, ky, n));
                        }
                    }
                    let branch_id = ks_branch_id(eval_params.pinning, n);
                    let mode_id = ks_mode_id(eval_params.pinning, n);
                    let x_sample_ids = build_axis_sample_ids(&branch_id, "kx", x_si.len());
                    let y_sample_ids = build_axis_sample_ids(&branch_id, "ky", y_si.len());
                    grids.push(EvaluatedGrid2D {
                        branch_id,
                        mode_id: Some(mode_id),
                        label: format!("KS 2D n={n} ({})", eval_params.pinning.tag()),
                        mode_index: n,
                        x_sample_ids,
                        y_sample_ids,
                        x_si: x_si.clone(),
                        y_si: y_si.clone(),
                        z_si,
                    });
                }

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
            _ => {
                return Err(AnalyticalModelError::UnsupportedQuantity(format!(
                    "unsupported quantity '{}' for model '{}'",
                    request.quantity.as_str(),
                    manifest.model_id
                )))
            }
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
        parameters_si: &BTreeMap<String, f64>,
        context: Option<&SimulationContextMetadata>,
    ) -> SimulationApplicabilityReport {
        let Some(ctx) = context else {
            return SimulationApplicabilityReport::unknown(
                "No simulation metadata attached to assess Kalinikos–Slavin thin-film assumptions.",
            );
        };

        let mut status = ApplicabilityStatus::Compatible;
        let mut reasons = Vec::new();
        let mut checked = Vec::new();

        let elevate = |current: &mut ApplicabilityStatus, next: ApplicabilityStatus| {
            let rank = |s: ApplicabilityStatus| match s {
                ApplicabilityStatus::Compatible => 0,
                ApplicabilityStatus::Approximation => 1,
                ApplicabilityStatus::OutsideValidityRange => 2,
                ApplicabilityStatus::Incompatible => 3,
                ApplicabilityStatus::Unknown => 0,
            };
            if rank(next) > rank(*current) {
                *current = next;
            }
        };

        if let Some(uniform) = ctx.spatially_uniform_ground_state {
            checked.push("uniform_ground_state".into());
            if !uniform {
                elevate(&mut status, ApplicabilityStatus::Incompatible);
                reasons.push(
                    "Simulation ground state is spatially non-uniform (texture/domain); Kalinikos–Slavin assumes a uniform magnetized thin film.".into(),
                );
            }
        }

        if let Some(ref geom) = ctx.geometry_kind {
            checked.push("geometry_kind".into());
            if geom != "thin_film" && geom != "slab" {
                elevate(&mut status, ApplicabilityStatus::Approximation);
                reasons.push(format!(
                    "Geometry '{geom}' differs from a laterally infinite thin film; lateral confinement or edge demag is not modeled."
                ));
            }
        }

        if let (Some(d_m), Some(lat_m)) = (ctx.thickness_m, ctx.lateral_size_m) {
            if ctx.periodic_in_plane == Some(false) && lat_m < 10.0 * d_m {
                checked.push("lateral_aspect_ratio".into());
                elevate(&mut status, ApplicabilityStatus::Approximation);
                reasons.push(format!(
                    "Non-periodic lateral extent ({:.1} nm) is < 10× film thickness ({:.1} nm); finite-width quantization applies.",
                    lat_m * 1e9,
                    d_m * 1e9
                ));
            }
        }

        if let Some(d_m) = ctx.thickness_m {
            checked.push("diagonal_hybridization_regime".into());
            let kd_max = ctx.max_k_rad_per_m.map(|k| k * d_m).unwrap_or(0.0);
            if d_m > 80.0e-9 && kd_max > 1.0 {
                elevate(&mut status, ApplicabilityStatus::Approximation);
                reasons.push(format!(
                    "Thick film (d = {:.1} nm, k_max·d = {:.2}) enters DE–PSSW mode hybridization regime; diagonal Kalinikos–Slavin neglects off-diagonal P_nn'/Q_nn' avoided crossings.",
                    d_m * 1e9,
                    kd_max
                ));
            }
        }

        if let Some(theta_deg) = ctx.field_polar_angle_deg {
            checked.push("field_polar_angle".into());
            let is_in_plane = (theta_deg - 90.0).abs() < 1.0;
            if !is_in_plane && !enabled_effects.iter().any(|e| e == EFFECT_OBLIQUE_TILT) {
                elevate(&mut status, ApplicabilityStatus::Incompatible);
                reasons.push(format!(
                    "Simulation field polar angle θ_H = {theta_deg:.1}° is non-in-plane, but oblique_field_tilt is disabled in the model."
                ));
            }
        }

        if let Some(d_ind) = ctx.dmi_ind_j_per_m2 {
            if d_ind.abs() > 1e-9 && !enabled_effects.iter().any(|e| e == EFFECT_INTERFACIAL_DMI) {
                checked.push("interfacial_dmi_enabled".into());
                elevate(&mut status, ApplicabilityStatus::Approximation);
                reasons.push(
                    "Simulation includes interfacial DMI (D_ind), but interfacial_dmi is disabled in the analytical model.".into(),
                );
            }
        }

        if let Some(d_bulk) = ctx.dmi_bulk_j_per_m2 {
            if d_bulk.abs() > 1e-9 && !enabled_effects.iter().any(|e| e == EFFECT_BULK_DMI) {
                checked.push("bulk_dmi_enabled".into());
                elevate(&mut status, ApplicabilityStatus::Approximation);
                reasons.push(
                    "Simulation includes bulk DMI (D_bulk), but bulk_dmi is disabled in the analytical model.".into(),
                );
            }
        }

        if let Some(ku) = ctx.ku_j_per_m3 {
            if ku.abs() > 1e-3
                && !enabled_effects.iter().any(|e| {
                    e == EFFECT_PERPENDICULAR_PMA || e == EFFECT_UNIAXIAL_IN_PLANE
                })
            {
                checked.push("anisotropy_enabled".into());
                elevate(&mut status, ApplicabilityStatus::Approximation);
                reasons.push(
                    "Simulation includes uniaxial anisotropy Ku, but anisotropy effects are disabled in the analytical model.".into(),
                );
            }
        }

        if let Some(alpha) = ctx.alpha {
            checked.push("damping_alpha".into());
            if alpha > 0.1 {
                elevate(&mut status, ApplicabilityStatus::OutsideValidityRange);
                reasons.push(format!(
                    "High Gilbert damping α = {alpha:.3} shifts spin-wave frequency by O(α²), outside the undamped Kalinikos–Slavin limit."
                ));
            }
        }

        if let Some(sim_ms) = ctx.ms_a_per_m {
            if let Some(&model_ms) = parameters_si.get("Ms") {
                checked.push("Ms_match".into());
                let rel = (sim_ms - model_ms).abs() / sim_ms.abs().max(1.0);
                if rel > 0.02 {
                    elevate(&mut status, ApplicabilityStatus::Approximation);
                    reasons.push(format!(
                        "Model Ms ({:.1} kA/m) differs from simulation Ms ({:.1} kA/m) by {:.1}%.",
                        model_ms * 1e-3,
                        sim_ms * 1e-3,
                        rel * 100.0
                    ));
                }
            }
        }

        if let Some(sim_aex) = ctx.aex_j_per_m {
            if let Some(&model_aex) = parameters_si.get("Aex") {
                checked.push("Aex_match".into());
                let rel = (sim_aex - model_aex).abs() / sim_aex.abs().max(1e-18);
                if rel > 0.02 {
                    elevate(&mut status, ApplicabilityStatus::Approximation);
                    reasons.push(format!(
                        "Model Aex ({:.2} pJ/m) differs from simulation Aex ({:.2} pJ/m) by {:.1}%.",
                        model_aex * 1e12,
                        sim_aex * 1e12,
                        rel * 100.0
                    ));
                }
            }
        }

        if reasons.is_empty() {
            reasons.push(
                "Simulation metadata matches thin-film diagonal Kalinikos–Slavin assumptions.".into(),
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
    use crate::fitting::{
        run_model_fit, run_model_validate, FitParameterSpec, FitRequest, ValidateRequest,
    };
    use crate::models::fmr::kittel::{
        KittelModel, EFFECT_DEMAG_SHAPE, FORMULATION_UNIFORM_SATURATED,
    };

    #[test]
    fn all_ks_publication_presets_match_expected_reference_points() {
        let model = KalinikosSlavinModel;
        let manifest = model.manifest();
        assert_eq!(manifest.presets.len(), 4);

        for preset in &manifest.presets {
            assert!(
                !preset.expected_reference_points.is_empty(),
                "preset {} must declare reference points",
                preset.preset_id
            );
            let ks: Vec<f64> = preset
                .expected_reference_points
                .iter()
                .map(|pt| pt.x_si)
                .collect();
            let mut sampling = preset.default_sampling.clone();
            sampling.axis_x = Some(AxisSamplingSpec {
                min: ks.iter().copied().fold(f64::INFINITY, f64::min),
                max: ks.iter().copied().fold(f64::NEG_INFINITY, f64::max),
                samples: ks.len(),
                explicit_values: Some(ks),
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
                .expect("KS preset evaluation succeeds");

            let EvaluatedQuantityPayload::Curve1D { branches, .. } = res.payload else {
                panic!("expected Curve1D");
            };
            let branch = &branches[0];
            assert_eq!(branch.sample_ids.len(), branch.x_si.len());
            assert!(branch.mode_id.is_some());
            for (idx, expected) in preset.expected_reference_points.iter().enumerate() {
                let got = branch.y_si[idx];
                let rel_err = (got - expected.y_si).abs() / expected.y_si;
                assert!(
                    rel_err < expected.rel_tolerance,
                    "preset {} point {idx} ({}) mismatch: got {got:.12e}, expected {:.12e}, rel={rel_err:.3e}",
                    preset.preset_id,
                    expected.label,
                    expected.y_si
                );
            }
        }
    }

    #[test]
    fn p_nn_matches_direct_2d_quadrature_for_unpinned_and_pinned() {
        let d = 50.0e-9;
        let k = 20.0e6;
        let n_pts = 400usize;
        let h = d / (n_pts as f64);
        let zs: Vec<f64> = (0..n_pts).map(|i| ((i as f64) + 0.5) * h).collect();

        let quad = |phi: &dyn Fn(f64) -> f64| -> f64 {
            let raw: Vec<f64> = zs.iter().map(|&z| phi(z)).collect();
            let norm = (raw.iter().map(|v| v * v).sum::<f64>() * h).sqrt();
            let vals: Vec<f64> = raw.iter().map(|v| v / norm).collect();
            let mut sum = 0.0;
            for i in 0..n_pts {
                for j in 0..n_pts {
                    sum += vals[i] * vals[j] * (-k * (zs[i] - zs[j]).abs()).exp();
                }
            }
            0.5 * k * sum * h * h
        };

        for n in 0..=2 {
            let (_, p_ana) =
                kalinikos_slavin_p_nn(k, d, n, SurfacePinningBoundary::Unpinned, 0.0, 13e-12);
            let p_num = quad(&|z| ((n as f64) * PI * z / d).cos());
            assert!(
                (p_ana - p_num).abs() < 5e-6,
                "unpinned n={n}: ana={p_ana}, quad={p_num}"
            );
        }
        for n in 0..=1 {
            let (_, p_ana) =
                kalinikos_slavin_p_nn(k, d, n, SurfacePinningBoundary::Pinned, 0.0, 13e-12);
            let p_num = quad(&|z| (((n + 1) as f64) * PI * z / d).sin());
            assert!(
                (p_ana - p_num).abs() < 5e-6,
                "pinned n={n}: ana={p_ana}, quad={p_num}"
            );
        }

        // Partial Rado–Weertman converges continuously to unpinned (Ks -> 0) and pinned (Ks -> large)
        let ks_small = 1e-9;
        let aex = 13e-12;
        let (kap_0, p_0) = kalinikos_slavin_p_nn(
            k,
            d,
            0,
            SurfacePinningBoundary::PartialRadoWeertman,
            ks_small,
            aex,
        );
        let (kap_unp, p_unp) =
            kalinikos_slavin_p_nn(k, d, 0, SurfacePinningBoundary::Unpinned, 0.0, aex);
        // Exact small-pinning perturbation: u * tan(u) = xi = Ks*d/(2*Aex) => kappa^2 = 4*u^2/d^2 ≈ 2*Ks/(Aex*d)
        let expected_kap_0 = (2.0 * ks_small) / (aex * d);
        assert!(
            (kap_0 - expected_kap_0).abs() / expected_kap_0 < 1e-4,
            "small-Ks perturbation mismatch: got {kap_0}, expected {expected_kap_0}"
        );
        let kappa_1_sq = (PI / d).powi(2);
        assert!((kap_0 - kap_unp).abs() / kappa_1_sq < 1e-5);
        assert!((p_0 - p_unp).abs() < 1e-5);

        let ks_hi = 10.0; // strong pinning: xi = Ks*d/(2*Aex) ≈ 1.923e4 => 1 - kap_hi/kap_pin ≈ 2/xi ≈ 1.04e-4
        let (kap_hi, p_hi) = kalinikos_slavin_p_nn(
            k,
            d,
            0,
            SurfacePinningBoundary::PartialRadoWeertman,
            ks_hi,
            aex,
        );
        let (kap_pin, p_pin) =
            kalinikos_slavin_p_nn(k, d, 0, SurfacePinningBoundary::Pinned, 0.0, aex);
        let xi_hi = 0.5 * (ks_hi / aex) * d;
        let expected_kap_hi = kap_pin * (1.0 - 2.0 / xi_hi);
        assert!(
            (kap_hi - expected_kap_hi).abs() / kap_pin < 1e-6,
            "large-Ks asymptotic mismatch: got {kap_hi}, expected {expected_kap_hi}"
        );
        assert!((kap_hi - kap_pin).abs() / kap_pin < 2e-4);
        assert!((p_hi - p_pin).abs() < 2e-4);
    }

    #[test]
    fn k_zero_limit_matches_kittel_fmr_to_machine_precision() {
        let ks = KalinikosSlavinModel;
        let kittel = KittelModel;

        let mut kittel_params = kittel.manifest().default_parameters_si();
        kittel_params.insert("Ms".into(), 800.0e3);
        kittel_params.insert("B_ext".into(), 0.15);
        kittel_params.insert("Ku_perp".into(), 100.0e3);
        let kittel_res = kittel
            .evaluate(&EvaluateRequest {
                formulation_id: FORMULATION_UNIFORM_SATURATED.into(),
                enabled_effects: vec![
                    EFFECT_DEMAG_SHAPE.into(),
                    crate::models::fmr::kittel::EFFECT_PERPENDICULAR_PMA.into(),
                ],
                parameters_si: kittel_params,
                quantity: AnalyticalQuantityKind::F0Scalar,
                sampling: SamplingSpec::default(),
                simulation_context: None,
            })
            .unwrap();
        let EvaluatedQuantityPayload::Scalar {
            value_si: f_kittel, ..
        } = kittel_res.payload
        else {
            panic!("expected Scalar");
        };

        let mut ks_params = ks.manifest().default_parameters_si();
        ks_params.insert("Ms".into(), 800.0e3);
        ks_params.insert("B_ext".into(), 0.15);
        ks_params.insert("Ku_perp".into(), 100.0e3);
        let ks_res = ks
            .evaluate(&EvaluateRequest {
                formulation_id: FORMULATION_DIAGONAL_UNPINNED.into(),
                enabled_effects: vec![
                    EFFECT_DIPOLE_EXCHANGE.into(),
                    EFFECT_PERPENDICULAR_PMA.into(),
                ],
                parameters_si: ks_params,
                quantity: AnalyticalQuantityKind::FOfK,
                sampling: SamplingSpec {
                    axis_x: Some(AxisSamplingSpec {
                        min: 0.0,
                        max: 0.0,
                        samples: 1,
                        explicit_values: Some(vec![0.0]),
                    }),
                    mode_index: Some(0),
                    ..Default::default()
                },
                simulation_context: None,
            })
            .unwrap();
        let EvaluatedQuantityPayload::Curve1D { branches, .. } = ks_res.payload else {
            panic!("expected Curve1D");
        };
        let f_ks_0 = branches[0].y_si[0];
        let rel = (f_ks_0 - f_kittel).abs() / f_kittel;
        assert!(
            rel < 1e-11,
            "KS(k=0)={f_ks_0} vs Kittel={f_kittel}, rel={rel}"
        );
    }

    #[test]
    fn surface_2d_fvmsw_is_isotropic_and_inplane_shows_de_bv_anisotropy() {
        let model = KalinikosSlavinModel;
        let yig_fv = &model.manifest().presets[2];
        let res_fv = model
            .evaluate(&EvaluateRequest {
                formulation_id: yig_fv.formulation_id.clone(),
                enabled_effects: yig_fv.enabled_effects.clone(),
                parameters_si: yig_fv.parameters_si.clone(),
                quantity: AnalyticalQuantityKind::FOfKxKy,
                sampling: SamplingSpec {
                    axis_x: Some(AxisSamplingSpec {
                        min: -10.0e6,
                        max: 10.0e6,
                        samples: 5,
                        explicit_values: Some(vec![-10e6, -5e6, 0.0, 5e6, 10e6]),
                    }),
                    axis_y: Some(AxisSamplingSpec {
                        min: -10.0e6,
                        max: 10.0e6,
                        samples: 5,
                        explicit_values: Some(vec![-10e6, -5e6, 0.0, 5e6, 10e6]),
                    }),
                    max_modes: Some(2),
                    ..Default::default()
                },
                simulation_context: None,
            })
            .unwrap();
        let EvaluatedQuantityPayload::Surface2D { grids, .. } = res_fv.payload else {
            panic!("expected Surface2D");
        };
        assert_eq!(grids.len(), 2);
        assert_eq!(grids[0].branch_id, "ks-diag-unpinned-n0");
        assert_eq!(grids[1].branch_id, "ks-diag-unpinned-n1");
        assert_eq!(grids[0].x_sample_ids.len(), 5);
        assert_eq!(grids[0].y_sample_ids.len(), 5);
        // Check (kx=10e6, ky=0) == (kx=0, ky=10e6) for isotropic OOP FVMSW
        let f_kx = grids[0].z_si[2 * 5 + 4];
        let f_ky = grids[0].z_si[4 * 5 + 2];
        assert!((f_kx - f_ky).abs() / f_kx < 1e-12);

        // In-plane DE vs BV must be strongly anisotropic (f_DE > f_0 > f_BV at k=10 rad/um)
        let py_de = &model.manifest().presets[0];
        let res_ip = model
            .evaluate(&EvaluateRequest {
                formulation_id: py_de.formulation_id.clone(),
                enabled_effects: py_de.enabled_effects.clone(),
                parameters_si: py_de.parameters_si.clone(),
                quantity: AnalyticalQuantityKind::FOfKxKy,
                sampling: SamplingSpec {
                    axis_x: Some(AxisSamplingSpec {
                        min: 0.0,
                        max: 10.0e6,
                        samples: 2,
                        explicit_values: Some(vec![0.0, 10e6]),
                    }),
                    axis_y: Some(AxisSamplingSpec {
                        min: 0.0,
                        max: 10.0e6,
                        samples: 2,
                        explicit_values: Some(vec![0.0, 10e6]),
                    }),
                    ..Default::default()
                },
                simulation_context: None,
            })
            .unwrap();
        let EvaluatedQuantityPayload::Surface2D { grids: g_ip, .. } = res_ip.payload else {
            panic!("expected Surface2D");
        };
        let f0 = g_ip[0].z_si[0];
        let f_bv = g_ip[0].z_si[1]; // (kx=10e6, ky=0)
        let f_de = g_ip[0].z_si[2]; // (kx=0, ky=10e6)
        assert!(f_de > f0 && f0 > f_bv);
    }

    #[test]
    fn group_velocity_is_positive_for_de_and_negative_for_low_k_bv() {
        let model = KalinikosSlavinModel;
        let de_preset = &model.manifest().presets[0];
        let bv_preset = &model.manifest().presets[1];

        let eval_vg = |preset: &PublicationPreset, k: f64| -> f64 {
            let mut sampling = preset.default_sampling.clone();
            sampling.axis_x = Some(AxisSamplingSpec {
                min: k,
                max: k,
                samples: 1,
                explicit_values: Some(vec![k]),
            });
            let res = model
                .evaluate(&EvaluateRequest {
                    formulation_id: preset.formulation_id.clone(),
                    enabled_effects: preset.enabled_effects.clone(),
                    parameters_si: preset.parameters_si.clone(),
                    quantity: AnalyticalQuantityKind::VgOfK,
                    sampling,
                    simulation_context: None,
                })
                .unwrap();
            let EvaluatedQuantityPayload::Curve1D { branches, .. } = res.payload else {
                panic!("expected Curve1D");
            };
            branches[0].y_si[0]
        };

        // At k = 0+, DE has strongly positive v_g and BV has negative v_g (no cusp cancellation!)
        assert!(eval_vg(de_preset, 0.0) > 1000.0);
        assert!(eval_vg(bv_preset, 0.0) < -100.0);
        assert!(eval_vg(de_preset, 5.0e6) > 0.0);
        assert!(eval_vg(bv_preset, 5.0e6) < 0.0);
    }

    #[test]
    fn forbidden_surface_pinning_composition_and_unsupported_f0_are_rejected() {
        let model = KalinikosSlavinModel;
        let err_comp = model
            .evaluate(&EvaluateRequest {
                formulation_id: FORMULATION_DIAGONAL_UNPINNED.into(),
                enabled_effects: vec![
                    EFFECT_DIPOLE_EXCHANGE.into(),
                    EFFECT_SURFACE_PINNING_KS.into(),
                ],
                parameters_si: model.manifest().default_parameters_si(),
                quantity: AnalyticalQuantityKind::FOfK,
                sampling: SamplingSpec::default(),
                simulation_context: None,
            })
            .expect_err("Ks_surf on diagonal_unpinned must fail closed");
        assert!(matches!(
            err_comp,
            AnalyticalModelError::InvalidComposition(_)
        ));

        let f0_res = model
            .evaluate(&EvaluateRequest {
                formulation_id: FORMULATION_DIAGONAL_UNPINNED.into(),
                enabled_effects: vec![EFFECT_DIPOLE_EXCHANGE.into()],
                parameters_si: model.manifest().default_parameters_si(),
                quantity: AnalyticalQuantityKind::F0Scalar,
                sampling: SamplingSpec::default(),
                simulation_context: None,
            })
            .expect("KS v2.0.0 emits exact k=0 f0_scalar frequency marker");
        assert!(matches!(
            f0_res.payload,
            EvaluatedQuantityPayload::Scalar { value_si, .. } if value_si > 0.0
        ));

        let err_qty = model
            .evaluate(&EvaluateRequest {
                formulation_id: FORMULATION_DIAGONAL_UNPINNED.into(),
                enabled_effects: vec![EFFECT_DIPOLE_EXCHANGE.into()],
                parameters_si: model.manifest().default_parameters_si(),
                quantity: AnalyticalQuantityKind::DeltaFOfF,
                sampling: SamplingSpec::default(),
                simulation_context: None,
            })
            .expect_err("KS must reject unsupported linewidth quantity delta_f_of_f");
        assert!(matches!(
            err_qty,
            AnalyticalModelError::UnsupportedQuantity(_)
        ));
    }

    #[test]
    fn bounded_fit_recovers_aex_and_dind_on_selected_branch_with_sample_ids() {
        let model = KalinikosSlavinModel;
        let true_aex = 15.0e-12;
        let true_dind = 1.2e-3;
        let ks = vec![-20e6, -15e6, -10e6, -5e6, 0.0, 5e6, 10e6, 15e6, 20e6];
        let sim_ids: Vec<String> = (0..ks.len()).map(|i| format!("sim-disp:k{i}")).collect();

        let mut params = model.manifest().presets[3].parameters_si.clone();
        params.insert("Aex".into(), true_aex);
        params.insert("D_ind".into(), true_dind);

        let synth = model
            .evaluate(&EvaluateRequest {
                formulation_id: FORMULATION_DIAGONAL_UNPINNED.into(),
                enabled_effects: vec![
                    EFFECT_DIPOLE_EXCHANGE.into(),
                    EFFECT_PERPENDICULAR_PMA.into(),
                    EFFECT_INTERFACIAL_DMI.into(),
                ],
                parameters_si: params.clone(),
                quantity: AnalyticalQuantityKind::FOfK,
                sampling: SamplingSpec {
                    axis_x: Some(AxisSamplingSpec {
                        min: -20e6,
                        max: 20e6,
                        samples: ks.len(),
                        explicit_values: Some(ks.clone()),
                    }),
                    propagation_angle_rad: Some(0.5 * PI),
                    max_modes: Some(2),
                    ..Default::default()
                },
                simulation_context: None,
            })
            .unwrap();
        let EvaluatedQuantityPayload::Curve1D { branches, .. } = synth.payload else {
            panic!("expected Curve1D");
        };
        // Fit explicitly against branch n=1 (PSSW) using branch_id selector!
        let target_branch = &branches[1];
        assert_eq!(target_branch.branch_id, "ks-diag-unpinned-n1");

        let mut fit_specs = BTreeMap::new();
        for (k, &v) in &params {
            fit_specs.insert(k.clone(), FitParameterSpec::Fixed { value_si: v });
        }
        fit_specs.insert(
            "Aex".into(),
            FitParameterSpec::Fit {
                initial_si: 10.0e-12,
                lower_bound_si: Some(1.0e-12),
                upper_bound_si: Some(50.0e-12),
            },
        );
        fit_specs.insert(
            "D_ind".into(),
            FitParameterSpec::Fit {
                initial_si: 0.4e-3,
                lower_bound_si: Some(-5.0e-3),
                upper_bound_si: Some(5.0e-3),
            },
        );

        let fit_res = run_model_fit(
            &model,
            &FitRequest {
                formulation_id: FORMULATION_DIAGONAL_UNPINNED.into(),
                enabled_effects: vec![
                    EFFECT_DIPOLE_EXCHANGE.into(),
                    EFFECT_PERPENDICULAR_PMA.into(),
                    EFFECT_INTERFACIAL_DMI.into(),
                ],
                quantity: AnalyticalQuantityKind::FOfK,
                parameters: fit_specs,
                x_si: ks.clone(),
                y_si: target_branch.y_si.clone(),
                branch_id: Some("ks-diag-unpinned-n1".into()),
                mode_id: Some("ks-pssw-unpinned-n1".into()),
                sample_ids: sim_ids.clone(),
                sampling_hints: SamplingSpec {
                    propagation_angle_rad: Some(0.5 * PI),
                    max_modes: Some(2),
                    ..Default::default()
                },
                max_iterations: 80,
                simulation_context: None,
            },
        )
        .expect("fit converges on n=1 branch");

        assert!(fit_res.converged);
        assert_eq!(fit_res.branch_id, "ks-diag-unpinned-n1");
        assert_eq!(fit_res.mode_id.as_deref(), Some("ks-pssw-unpinned-n1"));
        assert_eq!(fit_res.sample_ids, sim_ids);
        assert!((fit_res.fitted_parameters_si["Aex"] - true_aex).abs() / true_aex < 1e-6);
        assert!((fit_res.fitted_parameters_si["D_ind"] - true_dind).abs() / true_dind < 1e-6);

        let val_res = run_model_validate(
            &model,
            &ValidateRequest {
                formulation_id: FORMULATION_DIAGONAL_UNPINNED.into(),
                enabled_effects: vec![
                    EFFECT_DIPOLE_EXCHANGE.into(),
                    EFFECT_PERPENDICULAR_PMA.into(),
                    EFFECT_INTERFACIAL_DMI.into(),
                ],
                parameters_si: fit_res.fitted_parameters_si,
                quantity: AnalyticalQuantityKind::FOfK,
                x_si: ks,
                y_si: target_branch.y_si.clone(),
                branch_id: Some("ks-diag-unpinned-n1".into()),
                mode_id: Some("ks-pssw-unpinned-n1".into()),
                sample_ids: sim_ids,
                sampling_hints: SamplingSpec {
                    propagation_angle_rad: Some(0.5 * PI),
                    max_modes: Some(2),
                    ..Default::default()
                },
                domain_min_si: Some(-10e6),
                domain_max_si: Some(10e6),
                tolerance_rel: 1e-5,
                simulation_context: Some(SimulationContextMetadata {
                    geometry_kind: Some("thin_film".into()),
                    thickness_m: Some(20.0e-9),
                    ms_a_per_m: Some(1200.0e3),
                    aex_j_per_m: Some(15.0e-12),
                    dmi_ind_j_per_m2: Some(1.2e-3),
                    ku_j_per_m3: Some(350.0e3),
                    alpha: Some(0.005),
                    field_polar_angle_deg: Some(90.0),
                    spatially_uniform_ground_state: Some(true),
                    ..Default::default()
                }),
            },
        )
        .expect("validate succeeds");

        assert!(val_res.within_tolerance);
        assert_eq!(val_res.sample_count, 5);
        assert_eq!(val_res.applicability.status, ApplicabilityStatus::Compatible);
    }

    #[test]
    fn applicability_flags_thick_film_hybridization_and_omitted_dmi() {
        let model = KalinikosSlavinModel;
        let params = model.manifest().default_parameters_si();
        let thick_report = model.assess_applicability(
            FORMULATION_DIAGONAL_UNPINNED,
            &[EFFECT_DIPOLE_EXCHANGE.into()],
            &params,
            Some(&SimulationContextMetadata {
                geometry_kind: Some("thin_film".into()),
                thickness_m: Some(120.0e-9),
                max_k_rad_per_m: Some(15.0e6),
                dmi_ind_j_per_m2: Some(1.0e-3),
                spatially_uniform_ground_state: Some(true),
                ..Default::default()
            }),
        );
        assert_eq!(thick_report.status, ApplicabilityStatus::Approximation);
        assert!(thick_report
            .reasons
            .iter()
            .any(|r| r.contains("hybridization")));
        assert!(thick_report
            .reasons
            .iter()
            .any(|r| r.contains("interfacial DMI")));
    }
}
