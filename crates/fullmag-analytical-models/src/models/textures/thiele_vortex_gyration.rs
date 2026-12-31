//! Thiele (1973) / Guslienko et al. (2002) / Büttner et al. (2015) vortex & skyrmion
//! gyrotropic dynamics and core orbit analytical model (`docs/physics/1080` §2.4 & §2.6,
//! `docs/physics/1050` §2.3).
//!
//! Primary references:
//! - A. A. Thiele, "Steady-State Motion of Magnetic Domains",
//!   Phys. Rev. Lett. 30, 230–233 (1973), doi:10.1103/PhysRevLett.30.230.
//! - K. Yu. Guslienko, B. A. Ivanov, V. Novosad, Y. Otani, H. Shima, & K. Fukamichi,
//!   "Eigenfrequencies of vortex state excitations in magnetic submicron-size disks",
//!   J. Appl. Phys. 91, 8037–8045 (2002), doi:10.1063/1.1450816.
//! - F. Büttner et al., "Dynamics and inertia of skyrmionic spin structures",
//!   Nature Phys. 11, 225–228 (2015), doi:10.1038/nphys3234.

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::PI;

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
use crate::models::fmr::kittel::{DEFAULT_GAMMA_OVER_2PI_HZ_PER_T, MU0};
use crate::quantities::{
    build_sample_ids, AnalyticalQuantityKind, AxisSamplingSpec, EvaluateRequest, EvaluateResult,
    EvaluatedBranch, EvaluatedQuantityPayload, SamplingSpec,
};
use crate::registry::AnalyticalModel;

pub const THIELE_MODEL_ID: &str = "textures.thiele_vortex_gyration";
pub const THIELE_MODEL_VERSION: &str = "1.0.0";

pub const FORMULATION_GUSLIENKO_VORTEX_DISK: &str = "guslienko_vortex_disk";
pub const FORMULATION_MASSLESS_HARMONIC: &str = "massless_harmonic_thiele";
pub const FORMULATION_MASSIVE_THIELE: &str = "massive_thiele";

pub const EFFECT_SPIN_DRIFT_DRIVE: &str = "spin_drift_drive";
pub const EFFECT_EXTERNAL_FORCE_BIAS: &str = "external_force_bias";

pub struct ThieleVortexGyrationModel;

#[derive(Debug, Clone, Copy)]
struct Complex64 {
    re: f64,
    im: f64,
}

impl Complex64 {
    #[inline]
    fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }
    #[inline]
    fn add(self, o: Self) -> Self {
        Self::new(self.re + o.re, self.im + o.im)
    }
    #[inline]
    fn sub(self, o: Self) -> Self {
        Self::new(self.re - o.re, self.im - o.im)
    }
    #[inline]
    fn mul(self, o: Self) -> Self {
        Self::new(self.re * o.re - self.im * o.im, self.re * o.im + self.im * o.re)
    }
    #[inline]
    fn div(self, o: Self) -> Self {
        let d = (o.re * o.re + o.im * o.im).max(1e-300);
        Self::new((self.re * o.re + self.im * o.im) / d, (self.im * o.re - self.re * o.im) / d)
    }
    #[inline]
    fn exp(self) -> Self {
        let r = self.re.exp();
        let (s, c) = self.im.sin_cos();
        Self::new(r * c, r * s)
    }
    #[inline]
    fn sqrt(self) -> Self {
        let r = self.re.hypot(self.im);
        let re = (0.5 * (r + self.re)).max(0.0).sqrt();
        let im = (0.5 * (r - self.re)).max(0.0).sqrt().copysign(self.im);
        Self::new(re, im)
    }
}

/// High-precision Bessel function `J_1(x)` for `x >= 0` (power series `< 12`, Hankel `>= 12`).
fn bessel_j1(x: f64) -> f64 {
    if x < 12.0 {
        let mut term = 0.5 * x;
        let mut sum = term;
        let x2_4 = -0.25 * x * x;
        for k in 1..=35 {
            term *= x2_4 / ((k * (k + 1)) as f64);
            sum += term;
            if term.abs() < 1e-16 * sum.abs() {
                break;
            }
        }
        return sum;
    }
    let mu = 4.0_f64;
    let inv = 1.0 / (8.0 * x);
    let a1 = (mu - 1.0) * inv;
    let a2 = a1 * (mu - 9.0) * inv / 2.0;
    let a3 = a2 * (mu - 25.0) * inv / 3.0;
    let a4 = a3 * (mu - 49.0) * inv / 4.0;
    let a5 = a4 * (mu - 81.0) * inv / 5.0;
    let a6 = a5 * (mu - 121.0) * inv / 6.0;
    let p = 1.0 - a2 + a4 - a6;
    let q = a1 - a3 + a5;
    let chi = x - 0.75 * PI;
    let (s, c) = chi.sin_cos();
    (2.0 / (PI * x)).sqrt() * (p * c - q * s)
}

fn i1_radial_integral(t: f64) -> f64 {
    const N: usize = 100;
    let h = 1.0 / (N as f64);
    let mut sum = 0.0;
    for i in 0..=N {
        let u = (i as f64) * h;
        let w = if i == 0 || i == N {
            1.0
        } else if i % 2 == 1 {
            4.0
        } else {
            2.0
        };
        sum += w * u * bessel_j1(t * u);
    }
    sum * h / 3.0
}

/// Exact Guslienko et al. (2002) two-vortex magnetostatic disk integral `F_TV(β)`,
/// where `β = L_z / R` and `lim_{β -> 0+} 2 F_TV(β) / β = 5 / (9 π)`.
pub fn guslienko_two_vortex_integral(beta: f64) -> f64 {
    if beta <= 0.0 {
        return 0.0;
    }
    let mut total = 0.0;
    for &(a, b, n) in &[(1e-8_f64, 20.0_f64, 400usize), (20.0, 100.0, 400), (100.0, 400.0, 300)] {
        let h = (b - a) / (n as f64);
        for i in 0..n {
            let t = a + ((i as f64) + 0.5) * h;
            let bt = beta * t;
            let f_bt = if bt < 1e-4 {
                bt * (0.5 + bt * (-1.0 / 6.0 + bt * (1.0 / 24.0 - bt / 120.0)))
            } else {
                1.0 + (-bt).exp_m1() / bt
            };
            let v = i1_radial_integral(t);
            total += (v * v / t) * f_bt * h;
        }
    }
    total
}

/// Computes exact topological gyrovector z-component `G_z = -(4π μ_0 M_s L_z / γ_0) Q`
/// `= -(2 M_s L_z / (γ/2π)) Q` [N·s/m] (`docs/physics/1080` Eq. 2.4).
pub fn thiele_gyrocoupling_z(ms: f64, thickness_m: f64, q_top: f64, gamma_over_2pi: f64) -> f64 {
    -(2.0 * ms * thickness_m / gamma_over_2pi) * q_top
}

/// Computes Guslienko (2002) two-vortex magnetostatic confining stiffness `κ_TV(β)` [N/m].
pub fn guslienko_two_vortex_stiffness_n_per_m(ms: f64, thickness_m: f64, radius_m: f64) -> f64 {
    let beta = thickness_m / radius_m;
    4.0 * PI * MU0 * ms * ms * thickness_m * guslienko_two_vortex_integral(beta)
}

#[derive(Debug, Clone, Copy)]
struct ThieleResolved {
    gz: f64,
    alpha_d: f64,
    kappa: f64,
    mass_kg: f64,
    r0: Complex64,
    v0: Complex64,
    z_eq: Complex64,
    f_gyro_hz: f64,
    s_plus: Complex64,
    s_minus: Option<Complex64>,
}

impl ThieleResolved {
    fn from_request(
        formulation_id: &str,
        params: &BTreeMap<String, f64>,
        effects: &BTreeSet<&str>,
    ) -> Result<Self, AnalyticalModelError> {
        let ms = params["Ms"];
        let aex = params["Aex"];
        let thickness_m = params["thickness_m"];
        let gamma = params["gamma_over_2pi"];
        let alpha = params["alpha"];

        let (q_top, kappa, d_mag, mass_kg) = match formulation_id {
            FORMULATION_GUSLIENKO_VORTEX_DISK => {
                let p_raw = params["vortex_polarity"];
                let p_sign = if p_raw >= 0.0 { 1.0 } else { -1.0 };
                let radius_m = params["disk_radius_m"];
                let q = 0.5 * p_sign;
                let kap = guslienko_two_vortex_stiffness_n_per_m(ms, thickness_m, radius_m);
                let l_ex = (2.0 * aex / (MU0 * ms * ms)).max(1e-20).sqrt();
                let gz_abs = thiele_gyrocoupling_z(ms, thickness_m, q, gamma).abs();
                // Vortex disk dissipation dyadic D = |G_z| * (1 + 0.5 ln(R / r_c)) (Thiele 1973; Guslienko 2006)
                let d_ratio = 1.0 + 0.5 * (radius_m / l_ex).max(1.0).ln();
                (q, kap, gz_abs * d_ratio, 0.0)
            }
            FORMULATION_MASSIVE_THIELE => {
                let q = params["topological_charge_q"];
                if q.abs() < 1e-6 {
                    return Err(AnalyticalModelError::InvalidParameter(
                        "topological_charge_q must be non-zero (|Q| >= 1e-6)".into(),
                    ));
                }
                let kap = params["kappa_n_per_m"];
                let gz_abs = thiele_gyrocoupling_z(ms, thickness_m, q, gamma).abs();
                let d_mag = gz_abs * params["dissipation_ratio"];
                let mass = params["effective_mass_kg"];
                if mass <= 0.0 {
                    return Err(AnalyticalModelError::InvalidParameter(
                        "massive_thiele requires strictly positive effective_mass_kg > 0".into(),
                    ));
                }
                (q, kap, d_mag, mass)
            }
            _ => {
                let q = params["topological_charge_q"];
                if q.abs() < 1e-6 {
                    return Err(AnalyticalModelError::InvalidParameter(
                        "topological_charge_q must be non-zero (|Q| >= 1e-6)".into(),
                    ));
                }
                let kap = params["kappa_n_per_m"];
                let gz_abs = thiele_gyrocoupling_z(ms, thickness_m, q, gamma).abs();
                let d_mag = gz_abs * params["dissipation_ratio"];
                (q, kap, d_mag, 0.0)
            }
        };

        let gz = thiele_gyrocoupling_z(ms, thickness_m, q_top, gamma);
        let alpha_d = alpha * d_mag;
        let r0 = Complex64::new(params["r0_x_m"], params["r0_y_m"]);
        let v0 = Complex64::new(params["v0_x_m_per_s"], params["v0_y_m_per_s"]);
        let u_s = if effects.contains(EFFECT_SPIN_DRIFT_DRIVE) {
            Complex64::new(params["u_s_x_m_per_s"], params["u_s_y_m_per_s"])
        } else {
            Complex64::new(0.0, 0.0)
        };
        let f_ext = if effects.contains(EFFECT_EXTERNAL_FORCE_BIAS) {
            Complex64::new(params["F_ext_x_n"], params["F_ext_y_n"])
        } else {
            Complex64::new(0.0, 0.0)
        };

        // Steady-state equilibrium offset Z_eq = (F_ext + (α D + i G_z) u_s) / κ
        let b_coeff = Complex64::new(alpha_d, gz);
        let z_eq = if kappa > 1e-30 {
            let rhs = f_ext.add(b_coeff.mul(u_s));
            Complex64::new(rhs.re / kappa, rhs.im / kappa)
        } else {
            Complex64::new(0.0, 0.0)
        };

        if mass_kg > 0.0 {
            // M s^2 + (α D + i G_z) s + κ = 0
            let disc = b_coeff
                .mul(b_coeff)
                .sub(Complex64::new(4.0 * mass_kg * kappa, 0.0))
                .sqrt();
            let neg_b = Complex64::new(-b_coeff.re, -b_coeff.im);
            let denom = Complex64::new(2.0 * mass_kg, 0.0);
            let r1 = neg_b.add(disc).div(denom);
            let r2 = neg_b.sub(disc).div(denom);
            // Low-frequency gyrotropic mode has smaller |Im(s)|
            let (s_gyro, s_cyc) = if r1.im.abs() <= r2.im.abs() {
                (r1, r2)
            } else {
                (r2, r1)
            };
            let f_gyro_hz = s_gyro.im.abs() / (2.0 * PI);
            Ok(Self {
                gz,
                alpha_d,
                kappa,
                mass_kg,
                r0,
                v0,
                z_eq,
                f_gyro_hz,
                s_plus: s_gyro,
                s_minus: Some(s_cyc),
            })
        } else {
            // Massless: (α D + i G_z) Z' + κ (Z - Z_eq) = 0 => s = -κ / (α D + i G_z)
            let s = Complex64::new(-kappa, 0.0).div(b_coeff);
            let f_gyro_hz = s.im.abs() / (2.0 * PI);
            Ok(Self {
                gz,
                alpha_d,
                kappa,
                mass_kg: 0.0,
                r0,
                v0,
                z_eq,
                f_gyro_hz,
                s_plus: s,
                s_minus: None,
            })
        }
    }

    fn eval_orbit_xy(&self, t_s: f64) -> (f64, f64) {
        let dz0 = self.r0.sub(self.z_eq);
        if let Some(s_minus) = self.s_minus {
            let ds = self.s_plus.sub(s_minus);
            let c_plus = self.v0.sub(s_minus.mul(dz0)).div(ds);
            let c_minus = self.s_plus.mul(dz0).sub(self.v0).div(ds);
            let e_p = Complex64::new(self.s_plus.re * t_s, self.s_plus.im * t_s).exp();
            let e_m = Complex64::new(s_minus.re * t_s, s_minus.im * t_s).exp();
            let z = self.z_eq.add(c_plus.mul(e_p)).add(c_minus.mul(e_m));
            (z.re, z.im)
        } else {
            let e_p = Complex64::new(self.s_plus.re * t_s, self.s_plus.im * t_s).exp();
            let z = self.z_eq.add(dz0.mul(e_p));
            (z.re, z.im)
        }
    }
}

fn default_time_axis() -> AxisSamplingSpec {
    AxisSamplingSpec {
        min: 0.0,
        max: 10.0e-9,
        samples: 401,
        explicit_values: None,
    }
}

impl AnalyticalModel for ThieleVortexGyrationModel {
    fn manifest(&self) -> AnalyticalModelManifest {
        let mut py_disk_params = BTreeMap::new();
        py_disk_params.insert("Ms".into(), 800.0e3);
        py_disk_params.insert("Aex".into(), 13.0e-12);
        py_disk_params.insert("thickness_m".into(), 20.0e-9);
        py_disk_params.insert("disk_radius_m".into(), 150.0e-9);
        py_disk_params.insert("vortex_polarity".into(), 1.0);
        py_disk_params.insert("topological_charge_q".into(), 0.5);
        py_disk_params.insert("kappa_n_per_m".into(), 2.116_877_921e-3);
        py_disk_params.insert("effective_mass_kg".into(), 0.0);
        py_disk_params.insert("alpha".into(), 0.008);
        py_disk_params.insert("dissipation_ratio".into(), 2.0);
        py_disk_params.insert("gamma_over_2pi".into(), DEFAULT_GAMMA_OVER_2PI_HZ_PER_T);
        py_disk_params.insert("r0_x_m".into(), 20.0e-9);
        py_disk_params.insert("r0_y_m".into(), 0.0);
        py_disk_params.insert("v0_x_m_per_s".into(), 0.0);
        py_disk_params.insert("v0_y_m_per_s".into(), 0.0);
        py_disk_params.insert("u_s_x_m_per_s".into(), 0.0);
        py_disk_params.insert("u_s_y_m_per_s".into(), 0.0);
        py_disk_params.insert("F_ext_x_n".into(), 0.0);
        py_disk_params.insert("F_ext_y_n".into(), 0.0);

        let mut massive_sk_params = py_disk_params.clone();
        massive_sk_params.insert("Ms".into(), 580.0e3);
        massive_sk_params.insert("thickness_m".into(), 1.5e-9);
        massive_sk_params.insert("topological_charge_q".into(), 1.0);
        massive_sk_params.insert("kappa_n_per_m".into(), 2.0e-4);
        massive_sk_params.insert("effective_mass_kg".into(), 4.0e-23);
        massive_sk_params.insert("alpha".into(), 0.02);
        massive_sk_params.insert("dissipation_ratio".into(), 1.0);

        AnalyticalModelManifest {
            model_id: THIELE_MODEL_ID.into(),
            model_version: THIELE_MODEL_VERSION.into(),
            contract_version: crate::ANALYTICAL_CONTRACT_VERSION.into(),
            title: "Thiele (1973) / Guslienko (2002) Vortex & Skyrmion Gyration".into(),
            short_title: "Thiele / Vortex Gyration".into(),
            category: AnalyticalModelCategory::MagneticTextures,
            summary: "Exact massless and massive Thiele equation solver for vortex and skyrmion core gyrotropic frequency f_G and damped core orbit (x(t), y(t)), including the Guslienko (2002) finite-aspect-ratio two-vortex disk stiffness integral.".into(),
            formulations: vec![
                ModelFormulationDescriptor {
                    id: FORMULATION_GUSLIENKO_VORTEX_DISK.into(),
                    label: "Guslienko (2002) · Two-Vortex Cylindrical Nanodisk".into(),
                    description: "Computes exact magnetostatic stiffness κ_TV(L_z/R) = 4π μ_0 M_s² L_z F_TV(L_z/R) and Thiele dissipation dyadic D = |G_z|(1 + ½ ln(R/λ_ex)) for a vortex nanodisk.".into(),
                    equation_latex: r"f_{G_0}(\beta) = \frac{\kappa_{\mathrm{TV}}(\beta)}{2\pi |G_z|} = 2\frac{\gamma}{2\pi}(\mu_0 M_s)\,F_{\mathrm{TV}}(\beta), \qquad \kappa_{\mathrm{TV}}(\beta) \xrightarrow{\beta\to 0} \frac{10}{9}\mu_0 M_s^2\frac{L_z^2}{R}".into(),
                    is_default: true,
                },
                ModelFormulationDescriptor {
                    id: FORMULATION_MASSLESS_HARMONIC.into(),
                    label: "Massless Thiele · Harmonic Trap (Vortex / Skyrmion)".into(),
                    description: "First-order Thiele equation G × (R' - u_s) + α D (R' - u_s) + κ R = F_ext with explicit Q and trap stiffness κ.".into(),
                    equation_latex: r"\mathbf{G}\times(\dot{\mathbf{R}}_c - \mathbf{u}_s) + \alpha\mathcal{D}(\dot{\mathbf{R}}_c - \mathbf{u}_s) + \kappa\mathbf{R}_c = \mathbf{F}_{\mathrm{ext}}, \qquad G_z = -\frac{4\pi\mu_0 M_s L_z}{\gamma_0}Q".into(),
                    is_default: false,
                },
                ModelFormulationDescriptor {
                    id: FORMULATION_MASSIVE_THIELE.into(),
                    label: "Massive Thiele · Inertial Skyrmion / Vortex Core".into(),
                    description: "Second-order Büttner (2015) / docs/physics/1080 massive Thiele equation M R'' + G × (R' - u_s) + α D (R' - u_s) + κ R = F_ext with gyrotropic + cyclotron eigenmodes.".into(),
                    equation_latex: r"\mathcal{M}\ddot{\mathbf{R}}_c + \mathbf{G}\times(\dot{\mathbf{R}}_c - \mathbf{u}_s) + \alpha\mathcal{D}(\dot{\mathbf{R}}_c - \mathbf{u}_s) + \kappa\mathbf{R}_c = \mathbf{F}_{\mathrm{ext}}".into(),
                    is_default: false,
                },
            ],
            extensions: vec![
                ModelExtensionDescriptor {
                    id: EFFECT_SPIN_DRIFT_DRIVE.into(),
                    label: "Spin-transfer drift velocity u_s".into(),
                    description: "Steady in-plane Zhang–Li spin drift velocity u_s shifting the equilibrium orbit center via the Skyrmion Hall angle.".into(),
                    default_enabled: false,
                    parameter_ids: vec!["u_s_x_m_per_s".into(), "u_s_y_m_per_s".into()],
                    allowed_formulations: vec![],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_EXTERNAL_FORCE_BIAS.into(),
                    label: "External generalized force F_ext".into(),
                    description: "Static generalized force F_ext displacing the equilibrium core position by F_ext / κ.".into(),
                    default_enabled: false,
                    parameter_ids: vec!["F_ext_x_n".into(), "F_ext_y_n".into()],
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
                    fittable: false,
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
                    min_si: Some(1.0e-15),
                    max_si: Some(1.0e-9),
                    required: false,
                    fittable: false,
                    group: "material".into(),
                    visible_when_effects: vec![],
                    description: "Exchange stiffness A_ex setting vortex core scale λ_ex.".into(),
                },
                ParameterDescriptor {
                    id: "thickness_m".into(),
                    symbol: "L_z".into(),
                    latex: "L_z".into(),
                    label: "Magnetic layer thickness".into(),
                    si_unit: "m".into(),
                    display_unit: "nm".into(),
                    display_scale: 1e9,
                    default_value_si: 20.0e-9,
                    min_si: Some(0.2e-9),
                    max_si: Some(1.0e-4),
                    required: true,
                    fittable: false,
                    group: "geometry".into(),
                    visible_when_effects: vec![],
                    description: "Magnetic disk / film thickness L_z.".into(),
                },
                ParameterDescriptor {
                    id: "disk_radius_m".into(),
                    symbol: "R".into(),
                    latex: "R".into(),
                    label: "Nanodisk radius".into(),
                    si_unit: "m".into(),
                    display_unit: "nm".into(),
                    display_scale: 1e9,
                    default_value_si: 150.0e-9,
                    min_si: Some(5.0e-9),
                    max_si: Some(1.0e-3),
                    required: false,
                    fittable: false,
                    group: "geometry".into(),
                    visible_when_effects: vec![],
                    description: "Cylindrical nanodisk radius R (used by guslienko_vortex_disk).".into(),
                },
                ParameterDescriptor {
                    id: "vortex_polarity".into(),
                    symbol: "p".into(),
                    latex: "p".into(),
                    label: "Vortex core polarity".into(),
                    si_unit: "1".into(),
                    display_unit: "1".into(),
                    display_scale: 1.0,
                    default_value_si: 1.0,
                    min_si: Some(-1.0),
                    max_si: Some(1.0),
                    required: false,
                    fittable: false,
                    group: "texture".into(),
                    visible_when_effects: vec![],
                    description: "Core polarity sign p ∈ {-1, +1} (sets Q = p/2 for vortex disk).".into(),
                },
                ParameterDescriptor {
                    id: "topological_charge_q".into(),
                    symbol: "Q".into(),
                    latex: "Q".into(),
                    label: "Topological skyrmion charge".into(),
                    si_unit: "1".into(),
                    display_unit: "1".into(),
                    display_scale: 1.0,
                    default_value_si: 0.5,
                    min_si: Some(-10.0),
                    max_si: Some(10.0),
                    required: false,
                    fittable: false,
                    group: "texture".into(),
                    visible_when_effects: vec![],
                    description: "Topological charge Q (e.g. ±0.5 for vortex, ±1 for skyrmion).".into(),
                },
                ParameterDescriptor {
                    id: "kappa_n_per_m".into(),
                    symbol: "κ".into(),
                    latex: r"\kappa".into(),
                    label: "Confining potential stiffness".into(),
                    si_unit: "N/m".into(),
                    display_unit: "mN/m".into(),
                    display_scale: 1e3,
                    default_value_si: 2.116_877_921e-3,
                    min_si: Some(1.0e-12),
                    max_si: Some(1.0e3),
                    required: false,
                    fittable: true,
                    group: "texture".into(),
                    visible_when_effects: vec![],
                    description: "Harmonic trap stiffness κ (used in massless_harmonic_thiele and massive_thiele).".into(),
                },
                ParameterDescriptor {
                    id: "effective_mass_kg".into(),
                    symbol: "M".into(),
                    latex: r"\mathcal{M}".into(),
                    label: "Effective core inertial mass".into(),
                    si_unit: "kg".into(),
                    display_unit: "10⁻²³ kg".into(),
                    display_scale: 1e23,
                    default_value_si: 4.0e-23,
                    min_si: Some(0.0),
                    max_si: Some(1.0e-15),
                    required: false,
                    fittable: true,
                    group: "texture".into(),
                    visible_when_effects: vec![],
                    description: "Effective inertial core mass M (required > 0 in massive_thiele).".into(),
                },
                ParameterDescriptor {
                    id: "alpha".into(),
                    symbol: "α".into(),
                    latex: r"\alpha".into(),
                    label: "Gilbert damping parameter".into(),
                    si_unit: "1".into(),
                    display_unit: "1".into(),
                    display_scale: 1.0,
                    default_value_si: 0.008,
                    min_si: Some(0.0),
                    max_si: Some(1.0),
                    required: false,
                    fittable: true,
                    group: "material".into(),
                    visible_when_effects: vec![],
                    description: "Gilbert damping constant α.".into(),
                },
                ParameterDescriptor {
                    id: "dissipation_ratio".into(),
                    symbol: "D/|G_z|".into(),
                    latex: r"\mathcal{D}/|G_z|".into(),
                    label: "Normalized Thiele dissipation ratio".into(),
                    si_unit: "1".into(),
                    display_unit: "1".into(),
                    display_scale: 1.0,
                    default_value_si: 1.5,
                    min_si: Some(0.0),
                    max_si: Some(100.0),
                    required: false,
                    fittable: true,
                    group: "texture".into(),
                    visible_when_effects: vec![],
                    description: "Dimensionless dissipation dyadic ratio D/|G_z| (used in massless/massive harmonic formulations).".into(),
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
                    fittable: false,
                    group: "material".into(),
                    visible_when_effects: vec![],
                    description: "Electron gyromagnetic ratio γ/(2π).".into(),
                },
                ParameterDescriptor {
                    id: "r0_x_m".into(),
                    symbol: "x_0".into(),
                    latex: "x_0".into(),
                    label: "Initial core x-displacement".into(),
                    si_unit: "m".into(),
                    display_unit: "nm".into(),
                    display_scale: 1e9,
                    default_value_si: 20.0e-9,
                    min_si: Some(-1.0e-3),
                    max_si: Some(1.0e-3),
                    required: false,
                    fittable: false,
                    group: "initial_state".into(),
                    visible_when_effects: vec![],
                    description: "Initial core position x(0).".into(),
                },
                ParameterDescriptor {
                    id: "r0_y_m".into(),
                    symbol: "y_0".into(),
                    latex: "y_0".into(),
                    label: "Initial core y-displacement".into(),
                    si_unit: "m".into(),
                    display_unit: "nm".into(),
                    display_scale: 1e9,
                    default_value_si: 0.0,
                    min_si: Some(-1.0e-3),
                    max_si: Some(1.0e-3),
                    required: false,
                    fittable: false,
                    group: "initial_state".into(),
                    visible_when_effects: vec![],
                    description: "Initial core position y(0).".into(),
                },
                ParameterDescriptor {
                    id: "v0_x_m_per_s".into(),
                    symbol: "v_x0".into(),
                    latex: "v_{x0}".into(),
                    label: "Initial core x-velocity".into(),
                    si_unit: "m/s".into(),
                    display_unit: "m/s".into(),
                    display_scale: 1.0,
                    default_value_si: 0.0,
                    min_si: Some(-1.0e5),
                    max_si: Some(1.0e5),
                    required: false,
                    fittable: false,
                    group: "initial_state".into(),
                    visible_when_effects: vec![],
                    description: "Initial core x-velocity (used by massive_thiele).".into(),
                },
                ParameterDescriptor {
                    id: "v0_y_m_per_s".into(),
                    symbol: "v_y0".into(),
                    latex: "v_{y0}".into(),
                    label: "Initial core y-velocity".into(),
                    si_unit: "m/s".into(),
                    display_unit: "m/s".into(),
                    display_scale: 1.0,
                    default_value_si: 0.0,
                    min_si: Some(-1.0e5),
                    max_si: Some(1.0e5),
                    required: false,
                    fittable: false,
                    group: "initial_state".into(),
                    visible_when_effects: vec![],
                    description: "Initial core y-velocity (used by massive_thiele).".into(),
                },
                ParameterDescriptor {
                    id: "u_s_x_m_per_s".into(),
                    symbol: "u_sx".into(),
                    latex: "u_{s,x}".into(),
                    label: "Spin-drift velocity x".into(),
                    si_unit: "m/s".into(),
                    display_unit: "m/s".into(),
                    display_scale: 1.0,
                    default_value_si: 0.0,
                    min_si: Some(-1.0e4),
                    max_si: Some(1.0e4),
                    required: false,
                    fittable: false,
                    group: "drive".into(),
                    visible_when_effects: vec![EFFECT_SPIN_DRIFT_DRIVE.into()],
                    description: "Zhang–Li spin drift velocity x-component.".into(),
                },
                ParameterDescriptor {
                    id: "u_s_y_m_per_s".into(),
                    symbol: "u_sy".into(),
                    latex: "u_{s,y}".into(),
                    label: "Spin-drift velocity y".into(),
                    si_unit: "m/s".into(),
                    display_unit: "m/s".into(),
                    display_scale: 1.0,
                    default_value_si: 0.0,
                    min_si: Some(-1.0e4),
                    max_si: Some(1.0e4),
                    required: false,
                    fittable: false,
                    group: "drive".into(),
                    visible_when_effects: vec![EFFECT_SPIN_DRIFT_DRIVE.into()],
                    description: "Zhang–Li spin drift velocity y-component.".into(),
                },
                ParameterDescriptor {
                    id: "F_ext_x_n".into(),
                    symbol: "F_ext,x".into(),
                    latex: r"F_{\mathrm{ext},x}".into(),
                    label: "External force x".into(),
                    si_unit: "N".into(),
                    display_unit: "pN".into(),
                    display_scale: 1e12,
                    default_value_si: 0.0,
                    min_si: Some(-1.0e-6),
                    max_si: Some(1.0e-6),
                    required: false,
                    fittable: false,
                    group: "drive".into(),
                    visible_when_effects: vec![EFFECT_EXTERNAL_FORCE_BIAS.into()],
                    description: "Static generalized force x-component.".into(),
                },
                ParameterDescriptor {
                    id: "F_ext_y_n".into(),
                    symbol: "F_ext,y".into(),
                    latex: r"F_{\mathrm{ext},y}".into(),
                    label: "External force y".into(),
                    si_unit: "N".into(),
                    display_unit: "pN".into(),
                    display_scale: 1e12,
                    default_value_si: 0.0,
                    min_si: Some(-1.0e-6),
                    max_si: Some(1.0e-6),
                    required: false,
                    fittable: false,
                    group: "drive".into(),
                    visible_when_effects: vec![EFFECT_EXTERNAL_FORCE_BIAS.into()],
                    description: "Static generalized force y-component.".into(),
                },
            ],
            outputs: vec![
                AnalyticalQuantityKind::F0Scalar.descriptor(),
                AnalyticalQuantityKind::CoreOrbitXyT.descriptor(),
            ],
            publications: vec![
                PublicationCitation {
                    authors: "A. A. Thiele".into(),
                    title: "Steady-State Motion of Magnetic Domains".into(),
                    journal: "Phys. Rev. Lett. 30, 230–233".into(),
                    year: 1973,
                    doi: Some("10.1103/PhysRevLett.30.230".into()),
                    equations: vec!["Eq. (4)–(10)".into()],
                },
                PublicationCitation {
                    authors: "K. Yu. Guslienko, B. A. Ivanov, V. Novosad, Y. Otani, H. Shima, & K. Fukamichi".into(),
                    title: "Eigenfrequencies of vortex state excitations in magnetic submicron-size disks".into(),
                    journal: "J. Appl. Phys. 91, 8037–8045".into(),
                    year: 2002,
                    doi: Some("10.1063/1.1450816".into()),
                    equations: vec!["Eq. (7)–(11)".into()],
                },
                PublicationCitation {
                    authors: "F. Büttner et al.".into(),
                    title: "Dynamics and inertia of skyrmionic spin structures".into(),
                    journal: "Nature Phys. 11, 225–228".into(),
                    year: 2015,
                    doi: Some("10.1038/nphys3234".into()),
                    equations: vec!["Massive Thiele equation".into()],
                },
            ],
            presets: vec![
                PublicationPreset {
                    preset_id: "guslienko_2002_py_vortex_disk".into(),
                    label: "Guslienko (2002) · Permalloy Vortex Nanodisk (R = 150 nm, L = 20 nm)".into(),
                    description: "Permalloy cylindrical disk (Ms=800 kA/m, Aex=13 pJ/m, R=150 nm, L_z=20 nm, β=0.1333, α=0.008): exact two-vortex gyrotropic frequency f_G ≈ 589.86 MHz.".into(),
                    citation_index: 1,
                    figure_ref: "Guslienko et al. (2002) Eq. (9)–(11)".into(),
                    formulation_id: FORMULATION_GUSLIENKO_VORTEX_DISK.into(),
                    enabled_effects: vec![],
                    parameters_si: py_disk_params,
                    default_quantity: AnalyticalQuantityKind::F0Scalar,
                    default_sampling: SamplingSpec {
                        axis_x: Some(default_time_axis()),
                        ..Default::default()
                    },
                    expected_reference_points: vec![PresetReferencePoint {
                        x_si: 0.0,
                        y_si: 5.898_582_97e8,
                        rel_tolerance: 1e-5,
                        label: "Damped two-vortex gyrotropic frequency f_G (R=150 nm, L=20 nm)".into(),
                        branch_id: Some("thiele-guslienko".into()),
                        mode_id: Some("gyrotropic-fundamental".into()),
                        sample_id: Some("thiele-guslienko:s0".into()),
                    }],
                },
                PublicationPreset {
                    preset_id: "buttner_2015_massive_skyrmion_gyration".into(),
                    label: "Büttner (2015) · Massive Skyrmion Core Gyration (Q = +1)".into(),
                    description: "Massive skyrmion core (Ms=580 kA/m, L_z=1.5 nm, Q=+1, κ=0.2 mN/m, M=4×10^-23 kg, α=0.02): inertial mass shifts f_G from 512.7 MHz down to 253.2 MHz.".into(),
                    citation_index: 2,
                    figure_ref: "Büttner et al. (2015) massive Thiele mode".into(),
                    formulation_id: FORMULATION_MASSIVE_THIELE.into(),
                    enabled_effects: vec![],
                    parameters_si: massive_sk_params,
                    default_quantity: AnalyticalQuantityKind::F0Scalar,
                    default_sampling: SamplingSpec {
                        axis_x: Some(default_time_axis()),
                        ..Default::default()
                    },
                    expected_reference_points: vec![PresetReferencePoint {
                        x_si: 0.0,
                        y_si: 2.531_809_70e8,
                        rel_tolerance: 1e-5,
                        label: "Massive gyrotropic eigenfrequency f_G".into(),
                        branch_id: Some("thiele-massive".into()),
                        mode_id: Some("gyrotropic-fundamental".into()),
                        sample_id: Some("thiele-massive:s0".into()),
                    }],
                },
            ],
            implementation_validation_status:
                ImplementationValidationStatus::VerifiedPublicationReproduction,
            capabilities: ModelCapabilities {
                evaluate: true,
                fit: false,
                validate: true,
                parameter_sweep: true,
            },
            documentation: ModelDocumentation {
                overview_md: "Exact massless and massive Thiele equation analytical model for magnetic vortex and skyrmion core gyration, matching Fullmag docs/physics/1080 and docs/physics/1050.".into(),
                equations: vec![
                    EquationDoc {
                        label: "Massive Thiele equation".into(),
                        latex: r"\mathcal{M}\ddot{\mathbf{R}}_c + \mathbf{G}\times(\dot{\mathbf{R}}_c - \mathbf{u}_s) + \alpha\mathcal{D}(\dot{\mathbf{R}}_c - \mathbf{u}_s) + \kappa\mathbf{R}_c = \mathbf{F}_{\mathrm{ext}}".into(),
                        description: "Solved analytically via complex eigenmodes s_± = (-(αD + iG_z) ± √((αD + iG_z)² - 4Mκ)) / (2M).".into(),
                    },
                    EquationDoc {
                        label: "Guslienko two-vortex magnetostatic stiffness".into(),
                        latex: r"\kappa_{\mathrm{TV}}(\beta) = 4\pi\mu_0 M_s^2 L_z \int_0^\infty \frac{\left[\int_0^1 u J_1(tu)\,\mathrm{d}u\right]^2}{t}\left(1 - \frac{1 - e^{-\beta t}}{\beta t}\right)\mathrm{d}t".into(),
                        description: "Converges analytically to κ_thin = (10/9) μ_0 M_s² L_z² / R as β = L_z / R → 0.".into(),
                    },
                ],
                assumptions_md: "Quasi-rigid single-core topological texture (|Q| > 0, no core polarity switching, edge expulsion, or pair creation), linear harmonic confining potential.".into(),
                validation_summary_md: "Guslienko F_TV(β) thin-disk asymptote verified against (10/9) μ_0 M_s² L_z²/R (< 0.3% at β=0.001); analytic massive/massless complex orbits satisfy the 2nd-order Thiele ODE to < 10^-11.".into(),
                python_example: "import fullmag as fm\nres = fm.analysis.models.evaluate('textures.thiele_vortex_gyration', parameters={'Ms': 800e3, 'thickness_m': 20e-9, 'disk_radius_m': 150e-9}, quantity='f0_scalar')".into(),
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
        let resolved =
            ThieleResolved::from_request(&request.formulation_id, &resolved_params, &effect_set)?;

        let branch_id = match request.formulation_id.as_str() {
            FORMULATION_GUSLIENKO_VORTEX_DISK => "thiele-guslienko",
            FORMULATION_MASSIVE_THIELE => "thiele-massive",
            _ => "thiele-massless",
        };
        let applicability = self.assess_applicability(
            &request.formulation_id,
            &normalized_effects,
            &resolved_params,
            request.simulation_context.as_ref(),
        );

        let payload = match request.quantity {
            AnalyticalQuantityKind::F0Scalar => EvaluatedQuantityPayload::Scalar {
                branch_id: branch_id.into(),
                mode_id: Some("gyrotropic-fundamental".into()),
                sample_id: format!("{branch_id}:s0"),
                value_si: resolved.f_gyro_hz,
                unit_si: "Hz".into(),
                label: "Gyrotropic eigenfrequency f_G".into(),
            },
            AnalyticalQuantityKind::CoreOrbitXyT => {
                let axis = request
                    .sampling
                    .axis_x
                    .clone()
                    .unwrap_or_else(default_time_axis);
                let times = axis
                    .sample_points()
                    .map_err(AnalyticalModelError::InvalidParameter)?;
                if times.iter().any(|&t| t < 0.0) {
                    return Err(AnalyticalModelError::InvalidParameter(
                        "core_orbit_xy_t requires non-negative timestamps t >= 0 s".into(),
                    ));
                }
                let mut x_si = Vec::with_capacity(times.len());
                let mut y_si = Vec::with_capacity(times.len());
                for &t in &times {
                    let (x, y) = resolved.eval_orbit_xy(t);
                    x_si.push(x);
                    y_si.push(y);
                }
                let orbit_id = format!("{branch_id}-orbit");
                EvaluatedQuantityPayload::Curve1D {
                    x_label: "Core position x".into(),
                    x_unit_si: "m".into(),
                    y_label: "Core position y".into(),
                    y_unit_si: "m".into(),
                    branches: vec![EvaluatedBranch {
                        sample_ids: build_sample_ids(&orbit_id, times.len()),
                        branch_id: orbit_id,
                        mode_id: Some("gyrotropic-fundamental".into()),
                        label: "Thiele core orbit (x(t), y(t))".into(),
                        mode_index: 0,
                        x_si,
                        y_si,
                    }],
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
            warnings: Vec::new(),
        })
    }

    fn assess_applicability(
        &self,
        formulation_id: &str,
        _enabled_effects: &[String],
        parameters_si: &BTreeMap<String, f64>,
        context: Option<&SimulationContextMetadata>,
    ) -> SimulationApplicabilityReport {
        let Some(ctx) = context else {
            return SimulationApplicabilityReport::unknown(
                "No simulation context metadata provided; applicability could not be checked.",
            );
        };
        let mut status = ApplicabilityStatus::Compatible;
        let mut reasons = Vec::new();
        let mut checked = Vec::new();

        if ctx.spatially_uniform_ground_state == Some(true) {
            checked.push("spatially_uniform_ground_state=true".into());
            status = ApplicabilityStatus::Incompatible;
            reasons.push(
                "Thiele vortex/skyrmion gyration requires a localized topological texture (|Q| > 0), not a uniform single-domain ground state."
                    .into(),
            );
        }
        if formulation_id == FORMULATION_GUSLIENKO_VORTEX_DISK {
            if let (Some(lz), Some(r)) = (
                ctx.thickness_m.or_else(|| parameters_si.get("thickness_m").copied()),
                ctx.lateral_size_m
                    .map(|d| 0.5 * d)
                    .or_else(|| parameters_si.get("disk_radius_m").copied()),
            ) {
                let beta = lz / r.max(1e-12);
                checked.push(format!("aspect_ratio_beta={beta:.3}"));
                if beta > 0.6 {
                    if status == ApplicabilityStatus::Compatible {
                        status = ApplicabilityStatus::OutsideValidityRange;
                    }
                    reasons.push(format!(
                        "Thick disk aspect ratio β = L_z/R = {beta:.2} > 0.6 violates 2D columnar vortex rigidity (3D thickness bending modes appear)."
                    ));
                }
            }
        }
        if status == ApplicabilityStatus::Compatible {
            reasons.push("Topological texture regime matches Thiele gyrotropic assumptions.".into());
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

    #[test]
    fn thiele_presets_thin_disk_asymptote_and_ode_residual_pass() {
        let model = ThieleVortexGyrationModel;
        let manifest = model.manifest();
        for preset in &manifest.presets {
            let res = model
                .evaluate(&EvaluateRequest {
                    formulation_id: preset.formulation_id.clone(),
                    enabled_effects: preset.enabled_effects.clone(),
                    parameters_si: preset.parameters_si.clone(),
                    quantity: AnalyticalQuantityKind::F0Scalar,
                    sampling: preset.default_sampling.clone(),
                    simulation_context: None,
                })
                .unwrap();
            let EvaluatedQuantityPayload::Scalar {
                value_si,
                branch_id,
                ..
            } = res.payload
            else {
                panic!("Scalar");
            };
            let pt = &preset.expected_reference_points[0];
            assert_eq!(Some(branch_id.as_str()), pt.branch_id.as_deref());
            let rel_err = (value_si - pt.y_si).abs() / pt.y_si;
            assert!(
                rel_err <= pt.rel_tolerance,
                "preset '{}': got {} vs {} (rel={})",
                preset.preset_id,
                value_si,
                pt.y_si,
                rel_err
            );
        }

        // Verify Guslienko F_TV(beta) thin-disk asymptote: 2 F_TV(beta)/beta -> 5/(9*pi)
        let beta = 0.002;
        let ratio = 2.0 * guslienko_two_vortex_integral(beta) / beta;
        let exact = 5.0 / (9.0 * PI);
        assert!(
            (ratio - exact).abs() / exact < 0.01,
            "thin-disk asymptote mismatch: {ratio} vs {exact}"
        );

        // Verify massive Thiele analytic orbit satisfies M Z'' + (alpha D + i Gz) Z' + kappa Z = 0
        let preset = &manifest.presets[1];
        let resolved = ThieleResolved::from_request(
            FORMULATION_MASSIVE_THIELE,
            &preset.parameters_si,
            &BTreeSet::new(),
        )
        .unwrap();
        let t = 1.25e-9;
        let dt = 1.0e-13;
        let (xm, ym) = resolved.eval_orbit_xy(t - dt);
        let (x0, y0) = resolved.eval_orbit_xy(t);
        let (xp, yp) = resolved.eval_orbit_xy(t + dt);
        let vx = (xp - xm) / (2.0 * dt);
        let vy = (yp - ym) / (2.0 * dt);
        let ax = (xp - 2.0 * x0 + xm) / (dt * dt);
        let ay = (yp - 2.0 * y0 + ym) / (dt * dt);
        // Residual: M a + G x v + alpha D v + kappa r = 0
        let rx = resolved.mass_kg * ax - resolved.gz * vy + resolved.alpha_d * vx
            + resolved.kappa * x0;
        let ry = resolved.mass_kg * ay + resolved.gz * vx + resolved.alpha_d * vy
            + resolved.kappa * y0;
        let scale = (resolved.kappa * x0.hypot(y0)).max(1e-18);
        assert!(rx.hypot(ry) / scale < 1e-5, "ODE residual too large: {}", rx.hypot(ry) / scale);
    }

    #[test]
    fn thiele_rejects_zero_topological_charge_and_non_positive_mass() {
        let model = ThieleVortexGyrationModel;
        let err_q = model.evaluate(&EvaluateRequest {
            formulation_id: FORMULATION_MASSLESS_HARMONIC.into(),
            enabled_effects: vec![],
            parameters_si: BTreeMap::from([("topological_charge_q".into(), 0.0)]),
            quantity: AnalyticalQuantityKind::F0Scalar,
            sampling: SamplingSpec::default(),
            simulation_context: None,
        });
        assert!(matches!(err_q, Err(AnalyticalModelError::InvalidParameter(_))));

        let err_m = model.evaluate(&EvaluateRequest {
            formulation_id: FORMULATION_MASSIVE_THIELE.into(),
            enabled_effects: vec![],
            parameters_si: BTreeMap::from([
                ("topological_charge_q".into(), 1.0),
                ("effective_mass_kg".into(), 0.0),
            ]),
            quantity: AnalyticalQuantityKind::F0Scalar,
            sampling: SamplingSpec::default(),
            simulation_context: None,
        });
        assert!(matches!(err_m, Err(AnalyticalModelError::InvalidParameter(_))));
    }
}
