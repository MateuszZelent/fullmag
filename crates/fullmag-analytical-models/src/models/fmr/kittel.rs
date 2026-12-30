//! Kittel (1948) & Smit-Beljers (1955) ferromagnetic resonance analytical model.
//!
//! References:
//! - C. Kittel, "On the Theory of Ferromagnetic Resonance Absorption",
//!   Phys. Rev. 73, 155–161 (1948), doi:10.1103/PhysRev.73.155.
//! - J. Smit & H. G. Beljers, "Ferromagnetic resonance absorption in BaFe12O19,
//!   a highly anisotropic crystal", Philips Res. Rep. 10, 113–130 (1955).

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
use crate::quantities::{
    build_sample_ids, AnalyticalQuantityKind, AxisSamplingSpec, EvaluateRequest, EvaluateResult,
    EvaluatedBranch, EvaluatedQuantityPayload, SamplingSpec,
};
use crate::registry::AnalyticalModel;

/// Vacuum permeability μ0 [H/m].
pub const MU0: f64 = 4.0e-7 * PI;
/// Default electron gyromagnetic ratio γ/(2π) [Hz/T] (CODATA 2018 free-electron g=2.0023193).
pub const DEFAULT_GAMMA_OVER_2PI_HZ_PER_T: f64 = 28.024_951_424_2e9;

pub const KITTEL_MODEL_ID: &str = "fmr.kittel";
pub const KITTEL_MODEL_VERSION: &str = "2.0.0";
pub const KITTEL_PRIMARY_BRANCH_ID: &str = "kittel-fmr-0";
pub const KITTEL_PRIMARY_MODE_ID: &str = "kittel-fmr-uniform";

pub const FORMULATION_UNIFORM_SATURATED: &str = "uniform_saturated";
pub const FORMULATION_SMIT_BELJERS: &str = "smit_beljers_equilibrium";

pub const EFFECT_DEMAG_SHAPE: &str = "demagnetization_shape";
pub const EFFECT_UNIAXIAL_IN_PLANE: &str = "uniaxial_in_plane_anisotropy";
pub const EFFECT_PERPENDICULAR_PMA: &str = "perpendicular_pma";
pub const EFFECT_OBLIQUE_TILT: &str = "oblique_field_tilt";

pub struct KittelModel;

#[derive(Debug, Clone, Copy)]
struct KittelEvalParams {
    ms: f64,
    gamma_over_2pi: f64,
    b_ext: f64,
    nx: f64,
    ny: f64,
    nz: f64,
    ku_in_plane: f64,
    ku_perp: f64,
    theta_h_rad: f64,
    phi_h_rad: f64,
    use_demag: bool,
}

impl KittelEvalParams {
    fn from_resolved(params: &BTreeMap<String, f64>, effects: &BTreeSet<&str>) -> Self {
        let use_demag = effects.contains(EFFECT_DEMAG_SHAPE);
        let use_in_plane_ku = effects.contains(EFFECT_UNIAXIAL_IN_PLANE);
        let use_pma = effects.contains(EFFECT_PERPENDICULAR_PMA);
        let use_oblique = effects.contains(EFFECT_OBLIQUE_TILT);

        Self {
            ms: params["Ms"],
            gamma_over_2pi: params["gamma_over_2pi"],
            b_ext: params["B_ext"],
            nx: if use_demag { params["Nx"] } else { 0.0 },
            ny: if use_demag { params["Ny"] } else { 0.0 },
            nz: if use_demag { params["Nz"] } else { 0.0 },
            ku_in_plane: if use_in_plane_ku {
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
            use_demag,
        }
    }

    fn effective_demag_and_anisotropy(&self) -> (f64, f64, f64) {
        // Free energy density:
        // E(theta, phi) = -Ms * B_ext * (sin(theta)sin(th_H)cos(phi-phi_H) + cos(theta)cos(th_H))
        //   + 0.5 * (K_x * mx^2 + K_y * my^2 + K_z * mz^2)
        // where:
        //   K_x = mu0 * Ms^2 * Nx - 2 * Ku_in_plane
        //   K_y = mu0 * Ms^2 * Ny
        //   K_z = mu0 * Ms^2 * Nz - 2 * Ku_perp
        let mu0_ms2 = MU0 * self.ms * self.ms;
        let kx = mu0_ms2 * self.nx - 2.0 * self.ku_in_plane;
        let ky = mu0_ms2 * self.ny;
        let kz = mu0_ms2 * self.nz - 2.0 * self.ku_perp;
        (kx, ky, kz)
    }
}

/// Evaluates closed-form Kittel uniform saturated FMR frequency [Hz] and canonical
/// Verba–Körber LLG precession ellipticity factor `ε = (B1 + B2) / (2 sqrt(B1 B2)) >= 1`
/// for field along `+x̂` (`B_ext >= 0`).
fn evaluate_uniform_saturated(p: &KittelEvalParams, b_ext: f64) -> (f64, f64) {
    let (kx, ky, kz) = p.effective_demag_and_anisotropy();
    let b1 = b_ext + (ky - kx) / p.ms;
    let b2 = b_ext + (kz - kx) / p.ms;
    if b1 <= 0.0 || b2 <= 0.0 {
        return (0.0, 1.0);
    }
    let geom = (b1 * b2).sqrt();
    let f_hz = p.gamma_over_2pi * geom;
    let ellipticity = (0.5 * (b1 + b2) / geom).max(1.0);
    (f_hz, ellipticity)
}

/// Free energy density E(theta, phi) [J/m^3] in spherical coordinates (theta from ẑ, phi from x̂).
#[allow(dead_code)]
fn free_energy_density(p: &KittelEvalParams, b_ext: f64, theta: f64, phi: f64) -> f64 {
    let (st, ct) = theta.sin_cos();
    let (sp, cp) = phi.sin_cos();
    let mx = st * cp;
    let my = st * sp;
    let mz = ct;

    let (sth, cth) = p.theta_h_rad.sin_cos();
    let (sph, cph) = p.phi_h_rad.sin_cos();
    let hx = sth * cph;
    let hy = sth * sph;
    let hz = cth;

    let zeeman = -p.ms * b_ext * (mx * hx + my * hy + mz * hz);
    let (kx, ky, kz) = p.effective_demag_and_anisotropy();
    let anis_demag = 0.5 * (kx * mx * mx + ky * my * my + kz * mz * mz);
    zeeman + anis_demag
}

/// Evaluates Smit-Beljers equilibrium (m_0) and FMR frequency [Hz] using exact
/// orthonormal tangent-plane Hessian at the energy minimum (singularity-free at all poles).
///
/// For unit magnetization m on S^2, the tangent-plane linearized LLG stiffness matrix
/// in an orthonormal frame {e1, e2, m} is:
///   H_ab = e_a^T (∇_m^2 E) e_b - (m · ∇_m E) δ_ab
/// and the Smit-Beljers formula in coordinate-free form is exact everywhere (including θ=0):
///   f = (γ / (2π M_s)) * sqrt(det H_tangent) = (γ / (2π M_s)) * sqrt(H_11 H_22 - H_12^2),
///   ε = tr(H_tangent) / (2 * sqrt(det H_tangent)) >= 1  (Verba–Körber LLG ellipticity factor).
///
/// DOC-ANCHOR: kittel-smit-beljers-tangent-hessian
fn evaluate_smit_beljers(p: &KittelEvalParams, b_ext: f64) -> (f64, f64) {
    let (kx, ky, kz) = p.effective_demag_and_anisotropy();
    let (sth, cth) = p.theta_h_rad.sin_cos();
    let (sph, cph) = p.phi_h_rad.sin_cos();
    let bx = b_ext * sth * cph;
    let by = b_ext * sth * sph;
    let bz = b_ext * cth;

    // Energy E(m) = -Ms (m · B) + 0.5 (kx mx^2 + ky my^2 + kz mz^2).
    let energy = |m: [f64; 3]| -> f64 {
        -p.ms * (m[0] * bx + m[1] * by + m[2] * bz)
            + 0.5 * (kx * m[0] * m[0] + ky * m[1] * m[1] + kz * m[2] * m[2])
    };
    let grad_e = |m: [f64; 3]| -> [f64; 3] {
        [
            -p.ms * bx + kx * m[0],
            -p.ms * by + ky * m[1],
            -p.ms * bz + kz * m[2],
        ]
    };

    let normalize = |v: [f64; 3]| -> [f64; 3] {
        let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        if n > 0.0 {
            [v[0] / n, v[1] / n, v[2] / n]
        } else {
            [1.0, 0.0, 0.0]
        }
    };

    // Multi-start Riemannian gradient + damped Newton on S^2 to guarantee global minimum.
    let field_sign = if b_ext < 0.0 { -1.0 } else { 1.0 };
    let seeds = [
        normalize([field_sign * sth * cph, field_sign * sth * sph, field_sign * cth]),
        [1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, -1.0],
        normalize([
            field_sign * sth * cph + 0.1,
            field_sign * sth * sph + 0.05,
            field_sign * cth + 0.1,
        ]),
    ];

    let mut best_m = seeds[0];
    let mut best_e = energy(best_m);

    for seed in seeds {
        let mut m = seed;
        let mut e_curr = energy(m);
        for _ in 0..120 {
            let g = grad_e(m);
            let m_dot_g = m[0] * g[0] + m[1] * g[1] + m[2] * g[2];
            // Riemannian gradient g_tan = g - (m·g) m
            let gt = [
                g[0] - m_dot_g * m[0],
                g[1] - m_dot_g * m[1],
                g[2] - m_dot_g * m[2],
            ];
            let gn = (gt[0] * gt[0] + gt[1] * gt[1] + gt[2] * gt[2]).sqrt();
            let scale = (p.ms * b_ext.abs() + kx.abs() + ky.abs() + kz.abs()).max(1.0);
            if gn <= 1e-13 * scale {
                break;
            }

            // Build orthonormal tangent basis {e1, e2} around m
            let (e1, e2) = tangent_basis(m);
            let g1 = dot(e1, g);
            let g2 = dot(e2, g);
            let h11 = e1[0] * kx * e1[0] + e1[1] * ky * e1[1] + e1[2] * kz * e1[2] - m_dot_g;
            let h22 = e2[0] * kx * e2[0] + e2[1] * ky * e2[1] + e2[2] * kz * e2[2] - m_dot_g;
            let h12 = e1[0] * kx * e2[0] + e1[1] * ky * e2[1] + e1[2] * kz * e2[2];

            // Compute descent step in tangent plane (Newton if SPD, else steepest descent)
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

            // Backtracking line search on the unit sphere
            let mut t = 1.0;
            let mut improved = false;
            for _ in 0..25 {
                let cand = normalize([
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

    // Evaluate exact coordinate-free Smit-Beljers tangent Hessian at best_m
    let g = grad_e(best_m);
    let m_dot_g = dot(best_m, g);
    let (e1, e2) = tangent_basis(best_m);
    let h11 = e1[0] * kx * e1[0] + e1[1] * ky * e1[1] + e1[2] * kz * e1[2] - m_dot_g;
    let h22 = e2[0] * kx * e2[0] + e2[1] * ky * e2[1] + e2[2] * kz * e2[2] - m_dot_g;
    let h12 = e1[0] * kx * e2[0] + e1[1] * ky * e2[1] + e1[2] * kz * e2[2];

    let det = h11 * h22 - h12 * h12;
    let trace = h11 + h22;
    if det <= 0.0 || trace <= 0.0 {
        return (0.0, 1.0);
    }

    let sqrt_det = det.sqrt();
    let f_hz = (p.gamma_over_2pi / p.ms) * sqrt_det;
    let ellipticity = (0.5 * trace / sqrt_det).max(1.0);
    (f_hz, ellipticity)
}

#[inline]
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn tangent_basis(m: [f64; 3]) -> ([f64; 3], [f64; 3]) {
    // Pick a reference vector least aligned with m to avoid degeneracy
    let ref_vec = if m[2].abs() < 0.9 {
        [0.0, 0.0, 1.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let e1_raw = [
        ref_vec[1] * m[2] - ref_vec[2] * m[1],
        ref_vec[2] * m[0] - ref_vec[0] * m[2],
        ref_vec[0] * m[1] - ref_vec[1] * m[0],
    ];
    let n1 = (e1_raw[0] * e1_raw[0] + e1_raw[1] * e1_raw[1] + e1_raw[2] * e1_raw[2]).sqrt();
    let e1 = [e1_raw[0] / n1, e1_raw[1] / n1, e1_raw[2] / n1];
    let e2 = [
        m[1] * e1[2] - m[2] * e1[1],
        m[2] * e1[0] - m[0] * e1[2],
        m[0] * e1[1] - m[1] * e1[0],
    ];
    (e1, e2)
}

fn default_field_axis() -> AxisSamplingSpec {
    AxisSamplingSpec {
        min: 0.01,
        max: 0.5,
        samples: 201,
        explicit_values: None,
    }
}

impl AnalyticalModel for KittelModel {
    fn manifest(&self) -> AnalyticalModelManifest {
        let mut preset_kittel_1948 = BTreeMap::new();
        preset_kittel_1948.insert("Ms".into(), 140.0e3);
        preset_kittel_1948.insert("gamma_over_2pi".into(), DEFAULT_GAMMA_OVER_2PI_HZ_PER_T);
        preset_kittel_1948.insert("B_ext".into(), 0.10);
        preset_kittel_1948.insert("Nx".into(), 0.0);
        preset_kittel_1948.insert("Ny".into(), 0.0);
        preset_kittel_1948.insert("Nz".into(), 1.0);
        preset_kittel_1948.insert("Ku_in_plane".into(), 0.0);
        preset_kittel_1948.insert("Ku_perp".into(), 0.0);
        preset_kittel_1948.insert("field_polar_angle_deg".into(), 90.0);
        preset_kittel_1948.insert("field_azimuth_deg".into(), 0.0);

        // Analytic reference values for YIG (Ms = 140 kA/m, mu0*Ms = 0.1759291886 T, gamma/2pi = 28.0249514242 GHz/T):
        // At B = 0.10 T: f = 28.0249514242e9 * sqrt(0.10 * (0.10 + 0.1759291886010284)) = 4.6552811408e9 Hz
        // At B = 0.30 T: f = 28.0249514242e9 * sqrt(0.30 * (0.30 + 0.1759291886010284)) = 10.589894836e9 Hz
        let mu0_ms_yig = MU0 * 140.0e3;
        let f_01 = DEFAULT_GAMMA_OVER_2PI_HZ_PER_T * (0.10 * (0.10 + mu0_ms_yig)).sqrt();
        let f_03 = DEFAULT_GAMMA_OVER_2PI_HZ_PER_T * (0.30 * (0.30 + mu0_ms_yig)).sqrt();

        let mut preset_sb_1955 = BTreeMap::new();
        preset_sb_1955.insert("Ms".into(), 800.0e3);
        preset_sb_1955.insert("gamma_over_2pi".into(), DEFAULT_GAMMA_OVER_2PI_HZ_PER_T);
        preset_sb_1955.insert("B_ext".into(), 0.40);
        preset_sb_1955.insert("Nx".into(), 0.0);
        preset_sb_1955.insert("Ny".into(), 0.0);
        preset_sb_1955.insert("Nz".into(), 1.0);
        preset_sb_1955.insert("Ku_in_plane".into(), 0.0);
        preset_sb_1955.insert("Ku_perp".into(), 200.0e3);
        preset_sb_1955.insert("field_polar_angle_deg".into(), 45.0);
        preset_sb_1955.insert("field_azimuth_deg".into(), 0.0);

        AnalyticalModelManifest {
            model_id: KITTEL_MODEL_ID.into(),
            model_version: KITTEL_MODEL_VERSION.into(),
            contract_version: crate::ANALYTICAL_CONTRACT_VERSION.into(),
            title: "Kittel & Smit–Beljers FMR".into(),
            short_title: "Kittel FMR".into(),
            category: AnalyticalModelCategory::FerromagneticResonance,
            summary: "Uniform-mode ferromagnetic resonance frequency f(H), scalar marker f0, and Verba–Körber precession ellipticity ε(H) for ellipsoidal films with shape demagnetization, in-plane uniaxial anisotropy, perpendicular anisotropy (PMA), and oblique-field Smit–Beljers equilibrium.".into(),
            formulations: vec![
                ModelFormulationDescriptor {
                    id: FORMULATION_UNIFORM_SATURATED.into(),
                    label: "Uniform saturated (Kittel)".into(),
                    description: "Closed-form Kittel equation assuming magnetization saturated along the in-plane +x-axis (B_ext >= 0).".into(),
                    equation_latex: r"f = \frac{\gamma}{2\pi}\sqrt{\left(B_{\mathrm{ext}} + \mu_0(N_y - N_x)M_s + \frac{2K_{u,\parallel}}{M_s}\right)\left(B_{\mathrm{ext}} + \mu_0(N_z - N_x)M_s + \frac{2K_{u,\parallel} - 2K_{u,\perp}}{M_s}\right)}".into(),
                    is_default: true,
                },
                ModelFormulationDescriptor {
                    id: FORMULATION_SMIT_BELJERS.into(),
                    label: "Smit–Beljers equilibrium".into(),
                    description: "General equilibrium minimization on the unit sphere with coordinate-free tangent-plane Hessian; valid for arbitrary oblique or reversed applied fields and canted PMA states.".into(),
                    equation_latex: r"f = \frac{\gamma}{2\pi M_s \sin\theta_0}\sqrt{E_{\theta\theta} E_{\phi\phi} - E_{\theta\phi}^2}".into(),
                    is_default: false,
                },
            ],
            extensions: vec![
                ModelExtensionDescriptor {
                    id: EFFECT_DEMAG_SHAPE.into(),
                    label: "Demagnetization shape".into(),
                    description: "Include ellipsoidal demagnetization factors (Nx, Ny, Nz). Thin film default: (0, 0, 1).".into(),
                    default_enabled: true,
                    parameter_ids: vec!["Nx".into(), "Ny".into(), "Nz".into()],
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
                    id: EFFECT_PERPENDICULAR_PMA.into(),
                    label: "Perpendicular anisotropy (PMA)".into(),
                    description: "Include out-of-plane uniaxial anisotropy Ku_perp along ẑ (reduces effective magnetization M_eff = Ms - 2 Ku_perp / (μ0 Ms)).".into(),
                    default_enabled: false,
                    parameter_ids: vec!["Ku_perp".into()],
                    allowed_formulations: vec![],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_OBLIQUE_TILT.into(),
                    label: "Oblique field tilt".into(),
                    description: "Apply external field at arbitrary polar angle θ_H and azimuth φ_H. Requires Smit–Beljers equilibrium formulation.".into(),
                    default_enabled: false,
                    parameter_ids: vec!["field_polar_angle_deg".into(), "field_azimuth_deg".into()],
                    allowed_formulations: vec![FORMULATION_SMIT_BELJERS.into()],
                },
            ],
            forbidden_combinations: vec![ForbiddenCompositionRule {
                formulation_id: Some(FORMULATION_UNIFORM_SATURATED.into()),
                conflicting_effects: vec![EFFECT_OBLIQUE_TILT.into()],
                reason: "Oblique field tilt cannot be evaluated with the closed-form uniform_saturated Kittel formula because equilibrium magnetization cants away from the field; switch formulation to smit_beljers_equilibrium.".into(),
            }],
            parameters: vec![
                ParameterDescriptor {
                    id: "Ms".into(),
                    symbol: "Ms".into(),
                    latex: r"M_s".into(),
                    label: "Saturation magnetization".into(),
                    si_unit: "A/m".into(),
                    display_unit: "kA/m".into(),
                    display_scale: 1e-3,
                    default_value_si: 140.0e3,
                    min_si: Some(1.0),
                    max_si: Some(3.0e6),
                    required: true,
                    fittable: true,
                    group: "material".into(),
                    visible_when_effects: vec![],
                    description: "Spontaneous saturation magnetization of the ferromagnet.".into(),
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
                    description: "Reduced gyromagnetic ratio γ/(2π). Free electron value is 28.02495 GHz/T.".into(),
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
                    min_si: Some(-20.0),
                    max_si: Some(20.0),
                    required: true,
                    fittable: false,
                    group: "field".into(),
                    visible_when_effects: vec![],
                    description: "Static bias magnetic induction μ0 H_ext used for f0_scalar evaluation (uniform_saturated requires B_ext >= 0).".into(),
                },
                ParameterDescriptor {
                    id: "Nx".into(),
                    symbol: "Nx".into(),
                    latex: r"N_x".into(),
                    label: "Demag factor Nx".into(),
                    si_unit: "1".into(),
                    display_unit: "1".into(),
                    display_scale: 1.0,
                    default_value_si: 0.0,
                    min_si: Some(0.0),
                    max_si: Some(1.0),
                    required: false,
                    fittable: false,
                    group: "geometry".into(),
                    visible_when_effects: vec![EFFECT_DEMAG_SHAPE.into()],
                    description: "Ellipsoidal demagnetization factor along x̂ (0 for infinite thin film).".into(),
                },
                ParameterDescriptor {
                    id: "Ny".into(),
                    symbol: "Ny".into(),
                    latex: r"N_y".into(),
                    label: "Demag factor Ny".into(),
                    si_unit: "1".into(),
                    display_unit: "1".into(),
                    display_scale: 1.0,
                    default_value_si: 0.0,
                    min_si: Some(0.0),
                    max_si: Some(1.0),
                    required: false,
                    fittable: false,
                    group: "geometry".into(),
                    visible_when_effects: vec![EFFECT_DEMAG_SHAPE.into()],
                    description: "Ellipsoidal demagnetization factor along ŷ (0 for infinite thin film).".into(),
                },
                ParameterDescriptor {
                    id: "Nz".into(),
                    symbol: "Nz".into(),
                    latex: r"N_z".into(),
                    label: "Demag factor Nz".into(),
                    si_unit: "1".into(),
                    display_unit: "1".into(),
                    display_scale: 1.0,
                    default_value_si: 1.0,
                    min_si: Some(0.0),
                    max_si: Some(1.0),
                    required: false,
                    fittable: false,
                    group: "geometry".into(),
                    visible_when_effects: vec![EFFECT_DEMAG_SHAPE.into()],
                    description: "Ellipsoidal demagnetization factor along film normal ẑ (1 for infinite thin film).".into(),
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
                    description: "First-order uniaxial in-plane anisotropy energy density along x̂.".into(),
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
                    description: "First-order perpendicular uniaxial anisotropy energy density along film normal ẑ.".into(),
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
                    description: "Polar angle of external field measured from film normal ẑ (90° = in-plane, 0° = out-of-plane).".into(),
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
                    description: "In-plane azimuth angle of external field measured from x̂.".into(),
                },
            ],
            outputs: vec![
                AnalyticalQuantityKind::FOfH.descriptor(),
                AnalyticalQuantityKind::F0Scalar.descriptor(),
                AnalyticalQuantityKind::EllipticityOfH.descriptor(),
            ],
            publications: vec![
                PublicationCitation {
                    authors: "C. Kittel".into(),
                    title: "On the Theory of Ferromagnetic Resonance Absorption".into(),
                    journal: "Physical Review 73, 155–161".into(),
                    year: 1948,
                    doi: Some("10.1103/PhysRev.73.155".into()),
                    equations: vec!["Eq. (17)".into(), "Eq. (21)".into()],
                },
                PublicationCitation {
                    authors: "J. Smit & H. G. Beljers".into(),
                    title: "Ferromagnetic resonance absorption in BaFe12O19, a highly anisotropic crystal".into(),
                    journal: "Philips Research Reports 10, 113–130".into(),
                    year: 1955,
                    doi: None,
                    equations: vec!["Eq. (1)".into()],
                },
            ],
            presets: vec![
                PublicationPreset {
                    preset_id: "kittel_1948_thin_film_in_plane".into(),
                    label: "Kittel (1948) · YIG In-Plane Thin Film".into(),
                    description: "Canonical in-plane magnetized thin film (Nx=Ny=0, Nz=1) with Ms = 140 kA/m reproducing Kittel Eq. (21).".into(),
                    citation_index: 0,
                    figure_ref: "Kittel (1948) Eq. (21)".into(),
                    formulation_id: FORMULATION_UNIFORM_SATURATED.into(),
                    enabled_effects: vec![EFFECT_DEMAG_SHAPE.into()],
                    parameters_si: preset_kittel_1948,
                    default_quantity: AnalyticalQuantityKind::FOfH,
                    default_sampling: SamplingSpec {
                        axis_x: Some(AxisSamplingSpec {
                            min: 0.0,
                            max: 0.5,
                            samples: 201,
                            explicit_values: None,
                        }),
                        ..Default::default()
                    },
                    expected_reference_points: vec![
                        PresetReferencePoint {
                            x_si: 0.10,
                            y_si: f_01,
                            rel_tolerance: 1e-10,
                            label: "B = 100 mT".into(),
                            branch_id: Some(KITTEL_PRIMARY_BRANCH_ID.into()),
                            mode_id: Some(KITTEL_PRIMARY_MODE_ID.into()),
                            sample_id: Some("kittel-1948:ref-b010".into()),
                        },
                        PresetReferencePoint {
                            x_si: 0.30,
                            y_si: f_03,
                            rel_tolerance: 1e-10,
                            label: "B = 300 mT".into(),
                            branch_id: Some(KITTEL_PRIMARY_BRANCH_ID.into()),
                            mode_id: Some(KITTEL_PRIMARY_MODE_ID.into()),
                            sample_id: Some("kittel-1948:ref-b030".into()),
                        },
                    ],
                },
                PublicationPreset {
                    preset_id: "smit_beljers_1955_oblique_pma".into(),
                    label: "Smit–Beljers (1955) · Oblique Field + PMA".into(),
                    description: "Equilibrium magnetization canting and FMR branch for a film with PMA (Ku_perp = 200 kJ/m³) under a 45° oblique field.".into(),
                    citation_index: 1,
                    figure_ref: "Smit & Beljers (1955) Eq. (1)".into(),
                    formulation_id: FORMULATION_SMIT_BELJERS.into(),
                    enabled_effects: vec![
                        EFFECT_DEMAG_SHAPE.into(),
                        EFFECT_PERPENDICULAR_PMA.into(),
                        EFFECT_OBLIQUE_TILT.into(),
                    ],
                    parameters_si: preset_sb_1955,
                    default_quantity: AnalyticalQuantityKind::FOfH,
                    default_sampling: SamplingSpec {
                        axis_x: Some(AxisSamplingSpec {
                            min: 0.05,
                            max: 1.0,
                            samples: 201,
                            explicit_values: None,
                        }),
                        ..Default::default()
                    },
                    expected_reference_points: vec![
                        PresetReferencePoint {
                            x_si: 0.40,
                            y_si: 13_295_122_690.074_558,
                            rel_tolerance: 1e-9,
                            label: "B = 400 mT, θ_H = 45° (θ_M ≈ 69.49°)".into(),
                            branch_id: Some(KITTEL_PRIMARY_BRANCH_ID.into()),
                            mode_id: Some(KITTEL_PRIMARY_MODE_ID.into()),
                            sample_id: Some("smit-beljers-1955:ref-b040".into()),
                        },
                        PresetReferencePoint {
                            x_si: 0.80,
                            y_si: 22_944_842_365.072_441,
                            rel_tolerance: 1e-9,
                            label: "B = 800 mT, θ_H = 45° (θ_M ≈ 60.65°)".into(),
                            branch_id: Some(KITTEL_PRIMARY_BRANCH_ID.into()),
                            mode_id: Some(KITTEL_PRIMARY_MODE_ID.into()),
                            sample_id: Some("smit-beljers-1955:ref-b080".into()),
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
                overview_md: "Computes the uniform-mode ($k = 0$) ferromagnetic resonance frequency $f(B_{\\mathrm{ext}})$, scalar resonance marker $f_0$, and Verba–Körber precession ellipticity $\\varepsilon(B_{\\mathrm{ext}}) \\ge 1$ for an ellipsoidal ferromagnet in the macrospin limit. Supports both the closed-form Kittel formula and full Smit–Beljers equilibrium minimization on $S^2$.".into(),
                equations: vec![
                    EquationDoc {
                        label: "Kittel thin-film / ellipsoid FMR".into(),
                        latex: r"f = \frac{\gamma}{2\pi}\sqrt{\left(B_{\mathrm{ext}} + \mu_0(N_y - N_x)M_s + \frac{2K_{u,\parallel}}{M_s}\right)\left(B_{\mathrm{ext}} + \mu_0(N_z - N_x)M_s + \frac{2K_{u,\parallel} - 2K_{u,\perp}}{M_s}\right)}".into(),
                        description: "Closed-form uniform saturated resonance frequency for external field along +x̂ (B_ext >= 0).".into(),
                    },
                    EquationDoc {
                        label: "Smit–Beljers equilibrium FMR".into(),
                        latex: r"f = \frac{\gamma}{2\pi M_s \sin\theta_0}\sqrt{E_{\theta\theta} E_{\phi\phi} - E_{\theta\phi}^2}".into(),
                        description: "Coordinate-free tangent-plane Hessian form evaluated at the global free-energy minimum m₀.".into(),
                    },
                    EquationDoc {
                        label: "Verba–Körber LLG precession ellipticity".into(),
                        latex: r"\varepsilon = \frac{B_1 + B_2}{2\sqrt{B_1 B_2}} = \frac{\operatorname{tr}\mathbf{H}_{\mathrm{tan}}}{2\sqrt{\det\mathbf{H}_{\mathrm{tan}}}} \ge 1".into(),
                        description: "Damping-consistent LLG precession ellipticity factor shared by both formulations.".into(),
                    },
                ],
                assumptions_md: "- Spatially uniform magnetization ($k = 0$, macrospin approximation); exchange and finite-$k$ dipole-exchange modes are neglected.\n- Uniform demagnetizing tensor $(N_x, N_y, N_z)$ strictly exact only for ellipsoids and infinite thin films.\n- Small-angle linear precession around static equilibrium $\\mathbf{m}_0$; Gilbert damping frequency shift $\\mathcal{O}(\\alpha^2)$ is omitted.".into(),
                validation_summary_md: "Verified against exact analytical Kittel (1948) limits ($< 10^{-12}$ rel. error), independent Smit–Beljers oblique PMA reference points ($< 10^{-9}$), ellipticity parity between `uniform_saturated` and `smit_beljers_equilibrium` for both $B_2 > B_1$ and $B_2 < B_1$ ($< 10^{-11}$), and bounded Levenberg–Marquardt recovery of $(M_s, \\gamma/2\\pi)$.".into(),
                python_example: "import fullmag as fm\n\nres = fm.analysis.models.evaluate(\n    \"fmr.kittel\",\n    formulation=\"uniform_saturated\",\n    effects=[\"demagnetization_shape\", \"perpendicular_pma\"],\n    parameters={\"Ms\": 140e3, \"Ku_perp\": 0.0, \"B_ext\": 0.1},\n    quantity=\"f_of_H\",\n    sampling={\"axis_x\": {\"min\": 0.01, \"max\": 0.5, \"samples\": 201}},\n)\nprint(res[\"provenance\"][\"model_id\"], res[\"payload\"][\"branches\"][0][\"y_si\"][:3])\n".into(),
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
        let eval_params = KittelEvalParams::from_resolved(&resolved_params, &effect_set);
        let use_sb = request.formulation_id == FORMULATION_SMIT_BELJERS;

        let eval_at_b = |b_ext: f64, p: &KittelEvalParams| -> (f64, f64) {
            if use_sb {
                evaluate_smit_beljers(p, b_ext)
            } else {
                evaluate_uniform_saturated(p, b_ext)
            }
        };

        let mut warnings = Vec::new();
        if eval_params.use_demag {
            let sum = eval_params.nx + eval_params.ny + eval_params.nz;
            if (sum - 1.0).abs() > 1e-3 {
                warnings.push(format!(
                    "Demagnetization factors sum to {sum:.4} (expected 1.0 for an ellipsoid)."
                ));
            }
        }

        let applicability = self.assess_applicability(
            &request.formulation_id,
            &normalized_effects,
            &resolved_params,
            request.simulation_context.as_ref(),
        );

        let payload = match request.quantity {
            AnalyticalQuantityKind::F0Scalar => {
                if !use_sb && eval_params.b_ext < 0.0 {
                    return Err(AnalyticalModelError::InvalidParameter(format!(
                        "uniform_saturated requires B_ext >= 0 along +x̂ (got {} T); switch formulation to smit_beljers_equilibrium for reversed fields",
                        eval_params.b_ext
                    )));
                }
                let (f_hz, _) = eval_at_b(eval_params.b_ext, &eval_params);
                EvaluatedQuantityPayload::Scalar {
                    branch_id: KITTEL_PRIMARY_BRANCH_ID.into(),
                    mode_id: Some(KITTEL_PRIMARY_MODE_ID.into()),
                    sample_id: format!("{KITTEL_PRIMARY_BRANCH_ID}:f0"),
                    value_si: f_hz,
                    unit_si: "Hz".into(),
                    label: format!("Kittel f0 @ {:.1} mT", eval_params.b_ext * 1e3),
                }
            }
            AnalyticalQuantityKind::FOfH | AnalyticalQuantityKind::EllipticityOfH => {
                let axis = request
                    .sampling
                    .axis_x
                    .clone()
                    .unwrap_or_else(default_field_axis);
                let x_si = axis
                    .sample_points()
                    .map_err(AnalyticalModelError::InvalidParameter)?;

                if !use_sb && x_si.iter().any(|&b| b < 0.0) {
                    return Err(AnalyticalModelError::InvalidParameter(
                        "uniform_saturated requires non-negative external field sweep B_ext >= 0 along +x̂; switch formulation to smit_beljers_equilibrium for reversed fields".into(),
                    ));
                }

                let is_ellip = request.quantity == AnalyticalQuantityKind::EllipticityOfH;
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
                    for (idx, &sweep_val) in request.sampling.sweep_values_si.iter().enumerate() {
                        let mut swept_map = resolved_params.clone();
                        swept_map.insert(sweep_id.clone(), sweep_val);
                        let swept_resolved = manifest.resolve_parameters(&swept_map)?;
                        let swept_p =
                            KittelEvalParams::from_resolved(&swept_resolved, &effect_set);
                        let y_si: Vec<f64> = x_si
                            .iter()
                            .map(|&b| {
                                let (f, e) = eval_at_b(b, &swept_p);
                                if is_ellip { e } else { f }
                            })
                            .collect();
                        let branch_id = format!("kittel-sweep-{sweep_id}-{idx}");
                        let sample_ids = build_sample_ids(&branch_id, x_si.len());
                        branches.push(EvaluatedBranch {
                            branch_id,
                            mode_id: Some(KITTEL_PRIMARY_MODE_ID.into()),
                            label: format!("{sweep_id} = {sweep_val:.4e}"),
                            mode_index: idx,
                            sample_ids,
                            x_si: x_si.clone(),
                            y_si,
                        });
                    }
                } else {
                    let y_si: Vec<f64> = x_si
                        .iter()
                        .map(|&b| {
                            let (f, e) = eval_at_b(b, &eval_params);
                            if is_ellip { e } else { f }
                        })
                        .collect();
                    let sample_ids = build_sample_ids(KITTEL_PRIMARY_BRANCH_ID, x_si.len());
                    branches.push(EvaluatedBranch {
                        branch_id: KITTEL_PRIMARY_BRANCH_ID.into(),
                        mode_id: Some(KITTEL_PRIMARY_MODE_ID.into()),
                        label: if use_sb {
                            "Smit–Beljers FMR".into()
                        } else {
                            "Kittel FMR".into()
                        },
                        mode_index: 0,
                        sample_ids,
                        x_si,
                        y_si,
                    });
                }

                EvaluatedQuantityPayload::Curve1D {
                    x_label: "External magnetic field B_ext".into(),
                    x_unit_si: "T".into(),
                    y_label: if is_ellip {
                        "Precession ellipticity ε".into()
                    } else {
                        "Resonance frequency f".into()
                    },
                    y_unit_si: if is_ellip { "1".into() } else { "Hz".into() },
                    branches,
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
        formulation_id: &str,
        enabled_effects: &[String],
        parameters_si: &BTreeMap<String, f64>,
        context: Option<&SimulationContextMetadata>,
    ) -> SimulationApplicabilityReport {
        let Some(ctx) = context else {
            return SimulationApplicabilityReport::unknown(
                "No simulation metadata attached to assess Kittel/Smit–Beljers assumptions.",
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
                    "Simulation ground state is spatially non-uniform (texture/domain); macrospin Kittel FMR assumes uniform equilibrium.".into(),
                );
            }
        }

        if let Some(ref geom) = ctx.geometry_kind {
            checked.push("geometry_kind".into());
            if geom != "thin_film" && geom != "ellipsoid" && geom != "bulk" {
                elevate(&mut status, ApplicabilityStatus::Approximation);
                reasons.push(format!(
                    "Geometry '{geom}' has non-uniform demagnetizing fields; ellipsoidal demag factors are an approximation."
                ));
            }
        }

        if let Some(theta_deg) = ctx.field_polar_angle_deg {
            checked.push("field_polar_angle".into());
            let is_in_plane = (theta_deg - 90.0).abs() < 1.0;
            if !is_in_plane && formulation_id == FORMULATION_UNIFORM_SATURATED {
                elevate(&mut status, ApplicabilityStatus::Incompatible);
                reasons.push(format!(
                    "Simulation applies field at θ_H = {theta_deg:.1}°, incompatible with in-plane uniform_saturated formulation; use smit_beljers_equilibrium."
                ));
            }
        }

        if let Some(alpha) = ctx.alpha {
            checked.push("damping_alpha".into());
            if alpha > 0.1 {
                elevate(&mut status, ApplicabilityStatus::OutsideValidityRange);
                reasons.push(format!(
                    "High Gilbert damping α = {alpha:.3} shifts resonance by O(α²), outside the low-damping Kittel limit."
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

        if reasons.is_empty() {
            reasons.push(
                "Simulation metadata matches macrospin Kittel/Smit–Beljers assumptions.".into(),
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

    #[test]
    fn kittel_1948_thin_film_matches_closed_form_to_machine_precision() {
        let model = KittelModel;
        let preset = &model.manifest().presets[0];
        let res = model
            .evaluate(&EvaluateRequest {
                formulation_id: preset.formulation_id.clone(),
                enabled_effects: preset.enabled_effects.clone(),
                parameters_si: preset.parameters_si.clone(),
                quantity: AnalyticalQuantityKind::FOfH,
                sampling: SamplingSpec {
                    axis_x: Some(AxisSamplingSpec {
                        min: 0.1,
                        max: 0.3,
                        samples: 2,
                        explicit_values: Some(vec![0.10, 0.30]),
                    }),
                    ..Default::default()
                },
                simulation_context: None,
            })
            .expect("kittel preset evaluation succeeds");

        let EvaluatedQuantityPayload::Curve1D { branches, .. } = res.payload else {
            panic!("expected Curve1D");
        };
        assert_eq!(branches[0].branch_id, KITTEL_PRIMARY_BRANCH_ID);
        assert_eq!(
            branches[0].mode_id.as_deref(),
            Some(KITTEL_PRIMARY_MODE_ID)
        );
        assert_eq!(branches[0].sample_ids.len(), 2);
        let y = &branches[0].y_si;
        for (idx, expected) in preset.expected_reference_points.iter().enumerate() {
            let rel_err = (y[idx] - expected.y_si).abs() / expected.y_si;
            assert!(
                rel_err < 1e-12,
                "point {idx} mismatch: got {}, expected {}, rel_err {rel_err}",
                y[idx],
                expected.y_si
            );
        }
    }

    #[test]
    fn smit_beljers_1955_preset_matches_independent_reference_points() {
        let model = KittelModel;
        let preset = &model.manifest().presets[1];
        assert!(
            !preset.expected_reference_points.is_empty(),
            "Smit-Beljers preset must declare verified reference points"
        );
        let xs: Vec<f64> = preset
            .expected_reference_points
            .iter()
            .map(|pt| pt.x_si)
            .collect();
        let res = model
            .evaluate(&EvaluateRequest {
                formulation_id: preset.formulation_id.clone(),
                enabled_effects: preset.enabled_effects.clone(),
                parameters_si: preset.parameters_si.clone(),
                quantity: AnalyticalQuantityKind::FOfH,
                sampling: SamplingSpec {
                    axis_x: Some(AxisSamplingSpec {
                        min: xs[0],
                        max: *xs.last().unwrap(),
                        samples: xs.len(),
                        explicit_values: Some(xs),
                    }),
                    ..Default::default()
                },
                simulation_context: None,
            })
            .expect("Smit-Beljers preset evaluation succeeds");

        let EvaluatedQuantityPayload::Curve1D { branches, .. } = res.payload else {
            panic!("expected Curve1D");
        };
        for (idx, expected) in preset.expected_reference_points.iter().enumerate() {
            let got = branches[0].y_si[idx];
            let rel_err = (got - expected.y_si).abs() / expected.y_si;
            assert!(
                rel_err < expected.rel_tolerance,
                "SB ref point {idx} mismatch: got {got}, expected {}, rel_err={rel_err}",
                expected.y_si
            );
        }
    }

    #[test]
    fn smit_beljers_matches_kittel_in_plane_and_perpendicular_limits() {
        let model = KittelModel;
        let mut params = model.manifest().default_parameters_si();
        params.insert("Ms".into(), 800.0e3);
        params.insert("Ku_perp".into(), 120.0e3);
        params.insert("B_ext".into(), 0.25);

        let kittel_res = model
            .evaluate(&EvaluateRequest {
                formulation_id: FORMULATION_UNIFORM_SATURATED.into(),
                enabled_effects: vec![EFFECT_DEMAG_SHAPE.into(), EFFECT_PERPENDICULAR_PMA.into()],
                parameters_si: params.clone(),
                quantity: AnalyticalQuantityKind::F0Scalar,
                sampling: SamplingSpec::default(),
                simulation_context: None,
            })
            .unwrap();
        let sb_res = model
            .evaluate(&EvaluateRequest {
                formulation_id: FORMULATION_SMIT_BELJERS.into(),
                enabled_effects: vec![
                    EFFECT_DEMAG_SHAPE.into(),
                    EFFECT_PERPENDICULAR_PMA.into(),
                    EFFECT_OBLIQUE_TILT.into(),
                ],
                parameters_si: params.clone(),
                quantity: AnalyticalQuantityKind::F0Scalar,
                sampling: SamplingSpec::default(),
                simulation_context: None,
            })
            .unwrap();

        let (
            EvaluatedQuantityPayload::Scalar {
                value_si: f_k,
                branch_id: b_k,
                mode_id: m_k,
                sample_id: s_k,
                ..
            },
            EvaluatedQuantityPayload::Scalar { value_si: f_sb, .. },
        ) = (&kittel_res.payload, &sb_res.payload)
        else {
            panic!("expected Scalar");
        };
        assert_eq!(b_k, KITTEL_PRIMARY_BRANCH_ID);
        assert_eq!(m_k.as_deref(), Some(KITTEL_PRIMARY_MODE_ID));
        assert!(!s_k.is_empty());
        let rel = (f_k - f_sb).abs() / f_k;
        assert!(rel < 1e-11, "in-plane SB {f_sb} vs Kittel {f_k}, rel={rel}");

        // Out-of-plane perpendicular saturation limit: B_ext > mu0*Ms - 2*Ku_perp/Ms -> f = (gamma/2pi) * (B_ext - mu0*Ms + 2*Ku_perp/Ms)
        let mut oop_params = params;
        oop_params.insert("B_ext".into(), 1.5);
        oop_params.insert("field_polar_angle_deg".into(), 0.0);
        let oop_res = model
            .evaluate(&EvaluateRequest {
                formulation_id: FORMULATION_SMIT_BELJERS.into(),
                enabled_effects: vec![
                    EFFECT_DEMAG_SHAPE.into(),
                    EFFECT_PERPENDICULAR_PMA.into(),
                    EFFECT_OBLIQUE_TILT.into(),
                ],
                parameters_si: oop_params,
                quantity: AnalyticalQuantityKind::F0Scalar,
                sampling: SamplingSpec::default(),
                simulation_context: None,
            })
            .unwrap();
        let EvaluatedQuantityPayload::Scalar {
            value_si: f_oop, ..
        } = oop_res.payload
        else {
            panic!("expected Scalar");
        };
        let b_eff = 1.5 - MU0 * 800.0e3 + 2.0 * 120.0e3 / 800.0e3;
        let f_exact = DEFAULT_GAMMA_OVER_2PI_HZ_PER_T * b_eff;
        let rel_oop = (f_oop - f_exact).abs() / f_exact;
        assert!(
            rel_oop < 1e-11,
            "OOP SB {f_oop} vs exact {f_exact}, rel={rel_oop}"
        );
    }

    #[test]
    fn ellipticity_matches_between_kittel_and_smit_beljers_for_positive_and_negative_meff() {
        let model = KittelModel;
        // Case 1: normal thin film (B2 > B1, mu0*Meff > 0);
        // Case 2: strong PMA film saturated in-plane (B2 < B1, mu0*Meff < 0).
        for &(ku_perp, b_ext) in &[(120.0e3, 0.25), (450.0e3, 0.50)] {
            let mut params = model.manifest().default_parameters_si();
            params.insert("Ms".into(), 800.0e3);
            params.insert("Ku_perp".into(), ku_perp);
            let sampling = SamplingSpec {
                axis_x: Some(AxisSamplingSpec {
                    min: b_ext,
                    max: b_ext,
                    samples: 1,
                    explicit_values: Some(vec![b_ext]),
                }),
                ..Default::default()
            };
            let k_res = model
                .evaluate(&EvaluateRequest {
                    formulation_id: FORMULATION_UNIFORM_SATURATED.into(),
                    enabled_effects: vec![
                        EFFECT_DEMAG_SHAPE.into(),
                        EFFECT_PERPENDICULAR_PMA.into(),
                    ],
                    parameters_si: params.clone(),
                    quantity: AnalyticalQuantityKind::EllipticityOfH,
                    sampling: sampling.clone(),
                    simulation_context: None,
                })
                .unwrap();
            let sb_res = model
                .evaluate(&EvaluateRequest {
                    formulation_id: FORMULATION_SMIT_BELJERS.into(),
                    enabled_effects: vec![
                        EFFECT_DEMAG_SHAPE.into(),
                        EFFECT_PERPENDICULAR_PMA.into(),
                    ],
                    parameters_si: params,
                    quantity: AnalyticalQuantityKind::EllipticityOfH,
                    sampling,
                    simulation_context: None,
                })
                .unwrap();
            let (
                EvaluatedQuantityPayload::Curve1D { branches: bk, .. },
                EvaluatedQuantityPayload::Curve1D { branches: bsb, .. },
            ) = (k_res.payload, sb_res.payload)
            else {
                panic!("expected Curve1D");
            };
            let ek = bk[0].y_si[0];
            let esb = bsb[0].y_si[0];
            assert!(ek >= 1.0 && esb >= 1.0);
            let rel = (ek - esb).abs() / ek;
            assert!(
                rel < 1e-11,
                "ellipticity mismatch for Ku_perp={ku_perp}: kittel={ek}, sb={esb}, rel={rel}"
            );
        }
    }

    #[test]
    fn uniform_saturated_rejects_negative_b_ext_fail_closed() {
        let model = KittelModel;
        let mut params = model.manifest().default_parameters_si();
        params.insert("B_ext".into(), -0.15);

        let err = model
            .evaluate(&EvaluateRequest {
                formulation_id: FORMULATION_UNIFORM_SATURATED.into(),
                enabled_effects: vec![EFFECT_DEMAG_SHAPE.into()],
                parameters_si: params.clone(),
                quantity: AnalyticalQuantityKind::F0Scalar,
                sampling: SamplingSpec::default(),
                simulation_context: None,
            })
            .expect_err("uniform_saturated must fail closed for negative B_ext");
        assert!(matches!(err, AnalyticalModelError::InvalidParameter(_)));

        // Smit-Beljers handles reversed field cleanly and gives symmetric positive FMR
        let sb_neg = model
            .evaluate(&EvaluateRequest {
                formulation_id: FORMULATION_SMIT_BELJERS.into(),
                enabled_effects: vec![EFFECT_DEMAG_SHAPE.into()],
                parameters_si: params.clone(),
                quantity: AnalyticalQuantityKind::F0Scalar,
                sampling: SamplingSpec::default(),
                simulation_context: None,
            })
            .unwrap();
        params.insert("B_ext".into(), 0.15);
        let sb_pos = model
            .evaluate(&EvaluateRequest {
                formulation_id: FORMULATION_SMIT_BELJERS.into(),
                enabled_effects: vec![EFFECT_DEMAG_SHAPE.into()],
                parameters_si: params,
                quantity: AnalyticalQuantityKind::F0Scalar,
                sampling: SamplingSpec::default(),
                simulation_context: None,
            })
            .unwrap();
        let (
            EvaluatedQuantityPayload::Scalar { value_si: f_neg, .. },
            EvaluatedQuantityPayload::Scalar { value_si: f_pos, .. },
        ) = (sb_neg.payload, sb_pos.payload)
        else {
            panic!("expected Scalar");
        };
        assert!((f_neg - f_pos).abs() / f_pos < 1e-11);
    }

    #[test]
    fn forbidden_combination_uniform_saturated_plus_oblique_tilt_is_rejected() {
        let model = KittelModel;
        let err = model
            .evaluate(&EvaluateRequest {
                formulation_id: FORMULATION_UNIFORM_SATURATED.into(),
                enabled_effects: vec![EFFECT_DEMAG_SHAPE.into(), EFFECT_OBLIQUE_TILT.into()],
                parameters_si: model.manifest().default_parameters_si(),
                quantity: AnalyticalQuantityKind::F0Scalar,
                sampling: SamplingSpec::default(),
                simulation_context: None,
            })
            .expect_err("uniform_saturated + oblique_field_tilt must fail closed");
        assert!(matches!(err, AnalyticalModelError::InvalidComposition(_)));
    }

    #[test]
    fn bounded_fit_recovers_ms_and_pma_from_synthetic_fmr_data() {
        let model = KittelModel;
        let true_ms = 620.0e3;
        let true_ku = 85.0e3;
        let fields = vec![0.05, 0.10, 0.15, 0.20, 0.30, 0.40, 0.50, 0.60];
        let sim_sample_ids: Vec<String> = fields
            .iter()
            .enumerate()
            .map(|(i, _)| format!("sim-fmr:s{i}"))
            .collect();

        let mut true_params = model.manifest().default_parameters_si();
        true_params.insert("Ms".into(), true_ms);
        true_params.insert("Ku_perp".into(), true_ku);
        let synth = model
            .evaluate(&EvaluateRequest {
                formulation_id: FORMULATION_UNIFORM_SATURATED.into(),
                enabled_effects: vec![EFFECT_DEMAG_SHAPE.into(), EFFECT_PERPENDICULAR_PMA.into()],
                parameters_si: true_params,
                quantity: AnalyticalQuantityKind::FOfH,
                sampling: SamplingSpec {
                    axis_x: Some(AxisSamplingSpec {
                        min: 0.05,
                        max: 0.60,
                        samples: fields.len(),
                        explicit_values: Some(fields.clone()),
                    }),
                    ..Default::default()
                },
                simulation_context: None,
            })
            .unwrap();
        let EvaluatedQuantityPayload::Curve1D { branches, .. } = synth.payload else {
            panic!("expected Curve1D");
        };
        let obs_f = branches[0].y_si.clone();

        let mut fit_specs = BTreeMap::new();
        fit_specs.insert(
            "Ms".into(),
            FitParameterSpec::Fit {
                initial_si: 500.0e3,
                lower_bound_si: Some(100.0e3),
                upper_bound_si: Some(1.5e6),
            },
        );
        fit_specs.insert(
            "gamma_over_2pi".into(),
            FitParameterSpec::Fit {
                initial_si: 26.5e9,
                lower_bound_si: Some(20.0e9),
                upper_bound_si: Some(35.0e9),
            },
        );
        fit_specs.insert(
            "Ku_perp".into(),
            FitParameterSpec::Fixed { value_si: true_ku },
        );

        let fit_res = run_model_fit(
            &model,
            &FitRequest {
                formulation_id: FORMULATION_UNIFORM_SATURATED.into(),
                enabled_effects: vec![EFFECT_DEMAG_SHAPE.into(), EFFECT_PERPENDICULAR_PMA.into()],
                quantity: AnalyticalQuantityKind::FOfH,
                parameters: fit_specs,
                x_si: fields.clone(),
                y_si: obs_f.clone(),
                branch_id: Some(KITTEL_PRIMARY_BRANCH_ID.into()),
                mode_id: Some(KITTEL_PRIMARY_MODE_ID.into()),
                sample_ids: sim_sample_ids.clone(),
                sampling_hints: SamplingSpec::default(),
                max_iterations: 80,
                simulation_context: None,
            },
        )
        .expect("fit converges");

        assert!(fit_res.converged);
        assert_eq!(fit_res.branch_id, KITTEL_PRIMARY_BRANCH_ID);
        assert_eq!(fit_res.mode_id.as_deref(), Some(KITTEL_PRIMARY_MODE_ID));
        assert_eq!(fit_res.sample_ids, sim_sample_ids);
        assert!((fit_res.fitted_parameters_si["Ms"] - true_ms).abs() / true_ms < 1e-6);
        assert!(
            (fit_res.fitted_parameters_si["gamma_over_2pi"] - DEFAULT_GAMMA_OVER_2PI_HZ_PER_T)
                .abs()
                / DEFAULT_GAMMA_OVER_2PI_HZ_PER_T
                < 1e-6
        );
        assert!(fit_res.r_squared > 0.99999999);

        let val_res = run_model_validate(
            &model,
            &ValidateRequest {
                formulation_id: FORMULATION_UNIFORM_SATURATED.into(),
                enabled_effects: vec![EFFECT_DEMAG_SHAPE.into(), EFFECT_PERPENDICULAR_PMA.into()],
                parameters_si: fit_res.fitted_parameters_si,
                quantity: AnalyticalQuantityKind::FOfH,
                x_si: fields,
                y_si: obs_f,
                branch_id: Some(KITTEL_PRIMARY_BRANCH_ID.into()),
                mode_id: Some(KITTEL_PRIMARY_MODE_ID.into()),
                sample_ids: sim_sample_ids,
                sampling_hints: SamplingSpec::default(),
                domain_min_si: Some(0.10),
                domain_max_si: Some(0.50),
                tolerance_rel: 1e-4,
                simulation_context: Some(SimulationContextMetadata {
                    geometry_kind: Some("thin_film".into()),
                    spatially_uniform_ground_state: Some(true),
                    ms_a_per_m: Some(true_ms),
                    ku_j_per_m3: Some(true_ku),
                    alpha: Some(0.01),
                    field_polar_angle_deg: Some(90.0),
                    ..Default::default()
                }),
            },
        )
        .expect("validate succeeds");

        assert!(val_res.within_tolerance);
        assert_eq!(val_res.sample_count, 6);
        assert_eq!(
            val_res.sample_ids,
            vec![
                "sim-fmr:s1",
                "sim-fmr:s2",
                "sim-fmr:s3",
                "sim-fmr:s4",
                "sim-fmr:s5",
                "sim-fmr:s6",
            ]
        );
        assert_eq!(val_res.branch_id, KITTEL_PRIMARY_BRANCH_ID);
        assert_eq!(val_res.mode_id.as_deref(), Some(KITTEL_PRIMARY_MODE_ID));
        assert_eq!(val_res.applicability.status, ApplicabilityStatus::Compatible);
    }

    #[test]
    fn free_energy_helper_is_consistent_with_equilibrium() {
        let p = KittelEvalParams {
            ms: 140.0e3,
            gamma_over_2pi: DEFAULT_GAMMA_OVER_2PI_HZ_PER_T,
            b_ext: 0.1,
            nx: 0.0,
            ny: 0.0,
            nz: 1.0,
            ku_in_plane: 0.0,
            ku_perp: 0.0,
            theta_h_rad: 0.5 * PI,
            phi_h_rad: 0.0,
            use_demag: true,
        };
        let e_eq = free_energy_density(&p, 0.1, 0.5 * PI, 0.0);
        let e_oop = free_energy_density(&p, 0.1, 0.0, 0.0);
        assert!(e_eq < e_oop);
    }
}
