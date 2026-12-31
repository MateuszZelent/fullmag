//! Damon & Eshbach (1961) pure magnetostatic (`A_ex = 0`) spin-wave dispersion model.
//!
//! Solves the exact Walker magnetostatic boundary-value problem on both slab surfaces
//! (`z = ±d/2`) with zero exchange stiffness:
//! - In-plane magnetized slab (`in_plane_walker`): surface MSSW for `|sin φ| > sin φ_c = √(f_H / (f_H + f_M))`
//!   and volume BVMSW modes `n >= 0` for `cos φ != 0`.
//! - Out-of-plane saturated slab (`out_of_plane_fvmsw`): isotropic forward-volume FVMSW modes `n >= 0`.
//!
//! Primary references:
//! - R. W. Damon & J. R. Eshbach, "Magnetostatic modes of a ferromagnet slab",
//!   J. Phys. Chem. Solids 19, 308–320 (1961), doi:10.1016/0022-3697(61)90041-5.
//! - D. D. Stancil & A. Prabhakar, "Spin Waves: Theory and Applications" (Springer, 2009), Ch. 4–5.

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
use crate::models::dispersion::kalinikos_slavin::{default_k2d_axis, default_k_axis};
use crate::models::fmr::kittel::{DEFAULT_GAMMA_OVER_2PI_HZ_PER_T, MU0};
use crate::quantities::{
    build_axis_sample_ids, build_sample_ids, AnalyticalQuantityKind, AxisSamplingSpec,
    EvaluateRequest, EvaluateResult, EvaluatedBranch, EvaluatedGrid2D, EvaluatedQuantityPayload,
    SamplingSpec,
};
use crate::registry::AnalyticalModel;

pub const DE_MODEL_ID: &str = "dispersion.damon_eshbach";
pub const DE_MODEL_VERSION: &str = "1.0.0";

pub const FORMULATION_IN_PLANE_WALKER: &str = "in_plane_walker";
pub const FORMULATION_OUT_OF_PLANE_FVMSW: &str = "out_of_plane_fvmsw";

pub const EFFECT_UNIAXIAL_IN_PLANE: &str = "uniaxial_in_plane_anisotropy";
pub const EFFECT_PERPENDICULAR_PMA: &str = "perpendicular_pma";

pub struct DamonEshbachModel;

/// Evaluates the raw Walker boundary-value residual for in-plane magnetized slab (`A_ex = 0`).
/// Vanishes identically at any exact MSSW surface or BVMSW volume eigenfrequency.
pub fn damon_eshbach_in_plane_walker_residual(
    f_hz: f64,
    f_h: f64,
    f_m_eff: f64,
    f_0: f64,
    kd: f64,
    sin2_phi: f64,
    cos2_phi: f64,
) -> f64 {
    let denom = f_h * f_h - f_hz * f_hz;
    if denom.abs() < 1e-12 {
        return f64::NAN;
    }
    let mu = (f_0 * f_0 - f_hz * f_hz) / denom;
    let nu = (f_hz * f_m_eff) / denom;
    if mu.abs() < 1e-15 {
        return f64::NAN;
    }
    let a2 = sin2_phi + cos2_phi / mu;
    let coeff = 1.0 - nu * nu * sin2_phi + mu * mu * a2;
    if a2 >= 0.0 {
        let p = a2.sqrt();
        let pkd = p * kd;
        if pkd < 1e-6 {
            coeff * kd * (1.0 + pkd * pkd / 6.0) + 2.0 * mu * (1.0 + 0.5 * pkd * pkd)
        } else {
            coeff * pkd.tanh() + 2.0 * mu * p
        }
    } else {
        let q = (-a2).sqrt();
        let qkd = q * kd;
        coeff * qkd.sin() + 2.0 * mu * q * qkd.cos()
    }
}

/// Evaluates the exact in-plane Damon–Eshbach surface MSSW frequency [Hz] when `|sin φ| > sin φ_c`.
pub fn solve_in_plane_surface_mssw_hz(
    f_h: f64,
    f_m_eff: f64,
    kd: f64,
    sin_phi_abs: f64,
    cos2_phi: f64,
) -> Option<f64> {
    if f_m_eff <= 1e-6 || f_h <= 0.0 {
        return None;
    }
    let f0_sq = f_h * (f_h + f_m_eff);
    let f_0 = f0_sq.sqrt();
    let sin_phi_c = (f_h / (f_h + f_m_eff)).sqrt();
    if sin_phi_abs <= sin_phi_c + 1e-12 {
        return None;
    }
    if kd < 1e-12 {
        return Some(f_0);
    }
    if cos2_phi < 1e-14 {
        // Exact closed-form Damon–Eshbach (1961) Eq. (24) at φ = ±90°:
        // f^2 = f_0^2 + (1/4) f_M^2 (1 - exp(-2 k d))
        let f2 = f0_sq + 0.25 * f_m_eff * f_m_eff * (-(-2.0 * kd).exp_m1());
        return Some(f2.max(f0_sq).sqrt());
    }
    let sin2_phi = sin_phi_abs * sin_phi_abs;
    let f_max = 0.5 * (f_h / sin_phi_abs + (f_h + f_m_eff) * sin_phi_abs);
    if f_max <= f_0 * (1.0 + 1e-12) {
        return Some(f_0);
    }
    let mut lo = f_0 * (1.0 + 1e-12);
    let mut hi = f_max;
    let mut f_lo =
        damon_eshbach_in_plane_walker_residual(lo, f_h, f_m_eff, f_0, kd, sin2_phi, cos2_phi);
    let f_hi =
        damon_eshbach_in_plane_walker_residual(hi, f_h, f_m_eff, f_0, kd, sin2_phi, cos2_phi);
    if !f_lo.is_finite() || !f_hi.is_finite() || f_lo * f_hi > 0.0 {
        return Some(f_0);
    }
    for _ in 0..70 {
        let mid = 0.5 * (lo + hi);
        let f_mid =
            damon_eshbach_in_plane_walker_residual(mid, f_h, f_m_eff, f_0, kd, sin2_phi, cos2_phi);
        if !f_mid.is_finite() {
            break;
        }
        if (f_lo <= 0.0 && f_mid <= 0.0) || (f_lo >= 0.0 && f_mid >= 0.0) {
            lo = mid;
            f_lo = f_mid;
        } else {
            hi = mid;
        }
    }
    Some(0.5 * (lo + hi))
}

/// Evaluates the exact in-plane Damon–Eshbach volume BVMSW frequency [Hz] of order `n >= 0`.
pub fn solve_in_plane_volume_bvmsw_hz(
    f_h: f64,
    f_m_eff: f64,
    kd: f64,
    sin2_phi: f64,
    cos2_phi: f64,
    order_n: usize,
) -> Option<f64> {
    let f0_sq = (f_h * (f_h + f_m_eff)).max(0.0);
    let f_0 = f0_sq.sqrt();
    if cos2_phi <= 1e-14 {
        return None;
    }
    if kd < 1e-12 || f_m_eff <= 1e-6 {
        return Some(f_0);
    }
    let f_b = (f_h * (f_h + f_m_eff * sin2_phi)).max(0.0).sqrt();
    let span = f_0 - f_b;
    if span <= 1e-9 * f_0.max(1.0) {
        return Some(f_0);
    }
    let target_phase = (order_n as f64) * PI;
    let eval_phase = |w: f64| -> f64 {
        let denom = f_h * f_h - w * w;
        let mu = (f0_sq - w * w) / denom;
        let nu = (w * f_m_eff) / denom;
        let q = (-(sin2_phi + cos2_phi / mu)).max(0.0).sqrt();
        let theta = (-2.0 * mu * q).atan2(1.0 - nu * nu * sin2_phi - mu * mu * q * q);
        q * kd - theta - target_phase
    };
    let mut lo = f_b + span * 1e-12;
    let mut hi = f_0 - span * 1e-12;
    let p_lo = eval_phase(lo);
    let p_hi = eval_phase(hi);
    if p_lo.is_finite() && p_hi.is_finite() && p_lo <= 0.0 && p_hi >= 0.0 {
        for _ in 0..70 {
            let mid = 0.5 * (lo + hi);
            let p_mid = eval_phase(mid);
            if !p_mid.is_finite() {
                break;
            }
            if p_mid < 0.0 {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        Some(0.5 * (lo + hi))
    } else if p_lo > 0.0 {
        Some(f_b)
    } else {
        Some(f_0)
    }
}

/// Evaluates the exact saturated out-of-plane Walker FVMSW volume mode `n >= 0` [Hz].
pub fn solve_oop_fvmsw_hz(f_h_int: f64, f_m: f64, kd: f64, order_n: usize) -> f64 {
    if kd < 1e-10 || f_m <= 1e-6 {
        return f_h_int.max(0.0);
    }
    let f_top_sq = f_h_int * (f_h_int + f_m);
    let mut lo = 1e-12_f64;
    let mut hi = 0.5 * PI - 1e-12;
    for _ in 0..70 {
        let mid = 0.5 * (lo + hi);
        let u = mid + 0.5 * (order_n as f64) * PI;
        if mid.tan() < kd / (2.0 * u).max(1e-15) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let u = 0.5 * (lo + hi) + 0.5 * (order_n as f64) * PI;
    let neg_mu = (2.0 * u / kd).powi(2);
    let w2 = (f_top_sq + neg_mu * f_h_int * f_h_int) / (1.0 + neg_mu);
    w2.max(0.0).sqrt()
}

fn eval_de_primary_at_k(
    formulation_id: &str,
    f_h: f64,
    f_m_eff: f64,
    f_m: f64,
    thickness_m: f64,
    kx: f64,
    ky: f64,
    branch_slot: usize,
) -> f64 {
    let k_abs = (kx * kx + ky * ky).sqrt();
    let kd = k_abs * thickness_m;
    if formulation_id == FORMULATION_OUT_OF_PLANE_FVMSW {
        return solve_oop_fvmsw_hz(f_h, f_m, kd, branch_slot);
    }
    let f_0 = (f_h * (f_h + f_m_eff)).max(0.0).sqrt();
    if k_abs < 1e-12 {
        return f_0;
    }
    let sin_abs = ky.abs() / k_abs;
    let sin2 = sin_abs * sin_abs;
    let cos2 = (kx * kx) / (k_abs * k_abs);
    let surf = solve_in_plane_surface_mssw_hz(f_h, f_m_eff, kd, sin_abs, cos2);
    if branch_slot == 0 {
        surf.or_else(|| solve_in_plane_volume_bvmsw_hz(f_h, f_m_eff, kd, sin2, cos2, 0))
            .unwrap_or(f_0)
    } else {
        let vol_order = if surf.is_some() {
            branch_slot - 1
        } else {
            branch_slot
        };
        solve_in_plane_volume_bvmsw_hz(f_h, f_m_eff, kd, sin2, cos2, vol_order)
            .or(surf)
            .unwrap_or(f_0)
    }
}

impl AnalyticalModel for DamonEshbachModel {
    fn manifest(&self) -> AnalyticalModelManifest {
        let make_params = |ms: f64, b_ext: f64, d: f64, prop_deg: f64| -> BTreeMap<String, f64> {
            let mut m = BTreeMap::new();
            m.insert("Ms".into(), ms);
            m.insert("gamma_over_2pi".into(), DEFAULT_GAMMA_OVER_2PI_HZ_PER_T);
            m.insert("B_ext".into(), b_ext);
            m.insert("thickness_m".into(), d);
            m.insert("propagation_angle_deg".into(), prop_deg);
            m.insert("Ku_in_plane".into(), 0.0);
            m.insert("Ku_perp".into(), 0.0);
            m
        };

        let yig_mssw = make_params(140.0e3, 0.10, 1.0e-6, 90.0);
        let yig_bvmsw = make_params(140.0e3, 0.10, 1.0e-6, 0.0);
        let yig_oblique = make_params(140.0e3, 0.10, 1.0e-6, 60.0);
        let yig_fvmsw = make_params(140.0e3, 0.30, 1.0e-6, 0.0);

        AnalyticalModelManifest {
            model_id: DE_MODEL_ID.into(),
            model_version: DE_MODEL_VERSION.into(),
            contract_version: crate::ANALYTICAL_CONTRACT_VERSION.into(),
            title: "Damon–Eshbach (1961) Pure Magnetostatic".into(),
            short_title: "Damon–Eshbach".into(),
            category: AnalyticalModelCategory::SpinWaveDispersion,
            summary: "Exact pure magnetostatic (A_ex = 0) Walker boundary-value dispersion for thick ferromagnetic slabs: surface MSSW (|sin φ| > sin φ_c), backward-volume BVMSW, and out-of-plane forward-volume FVMSW.".into(),
            formulations: vec![
                ModelFormulationDescriptor {
                    id: FORMULATION_IN_PLANE_WALKER.into(),
                    label: "In-plane slab · MSSW & BVMSW".into(),
                    description: "Damon & Eshbach (1961) exact Walker boundary-value equations for an in-plane magnetized slab (θ_H = 90°), separating surface MSSW above φ_c and volume BVMSW modes.".into(),
                    equation_latex: r"f_{\mathrm{MSSW}}(\varphi=90^\circ) = \sqrt{f_0^2 + \tfrac{1}{4}f_M^2\left(1 - e^{-2kd}\right)}, \quad \sin\varphi_c = \sqrt{\frac{f_H}{f_H + f_M}}".into(),
                    is_default: true,
                },
                ModelFormulationDescriptor {
                    id: FORMULATION_OUT_OF_PLANE_FVMSW.into(),
                    label: "Out-of-plane saturated · FVMSW".into(),
                    description: "Exact Walker forward-volume magnetostatic modes for a perpendicularly saturated slab (B_ext > μ_0 M_eff).".into(),
                    equation_latex: r"\tan\!\left(\frac{kd\sqrt{-\mu}}{2} - \frac{n\pi}{2}\right) = \frac{1}{\sqrt{-\mu}}, \qquad \mu(f) = \frac{f_H(f_H + f_M) - f^2}{f_H^2 - f^2}".into(),
                    is_default: false,
                },
            ],
            extensions: vec![
                ModelExtensionDescriptor {
                    id: EFFECT_UNIAXIAL_IN_PLANE.into(),
                    label: "In-plane uniaxial anisotropy".into(),
                    description: "Adds effective easy-axis field 2 K_u∥ / M_s along x̂ (in-plane formulation only).".into(),
                    default_enabled: false,
                    parameter_ids: vec!["Ku_in_plane".into()],
                    allowed_formulations: vec![FORMULATION_IN_PLANE_WALKER.into()],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_PERPENDICULAR_PMA.into(),
                    label: "Perpendicular anisotropy (PMA)".into(),
                    description: "Modifies effective magnetization μ_0 M_eff = μ_0 M_s - 2 K_u⊥ / M_s.".into(),
                    default_enabled: false,
                    parameter_ids: vec!["Ku_perp".into()],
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
                    default_value_si: 140.0e3,
                    min_si: Some(1.0),
                    max_si: Some(5.0e6),
                    required: true,
                    fittable: true,
                    group: "material".into(),
                    visible_when_effects: vec![],
                    description: "Saturation magnetization M_s.".into(),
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
                    label: "Slab thickness".into(),
                    si_unit: "m".into(),
                    display_unit: "μm".into(),
                    display_scale: 1e6,
                    default_value_si: 1.0e-6,
                    min_si: Some(1.0e-9),
                    max_si: Some(1.0e-2),
                    required: true,
                    fittable: true,
                    group: "geometry".into(),
                    visible_when_effects: vec![],
                    description: "Magnetic slab thickness d.".into(),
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
                    description: "Wavevector azimuth φ_k from +x̂ (0° = BVMSW, 90° = MSSW).".into(),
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
                    description: "In-plane easy-axis anisotropy along x̂.".into(),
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
            ],
            outputs: vec![
                AnalyticalQuantityKind::FOfK.descriptor(),
                AnalyticalQuantityKind::FOfKxKy.descriptor(),
                AnalyticalQuantityKind::VgOfK.descriptor(),
            ],
            publications: vec![
                PublicationCitation {
                    authors: "R. W. Damon & J. R. Eshbach".into(),
                    title: "Magnetostatic modes of a ferromagnet slab".into(),
                    journal: "J. Phys. Chem. Solids 19, 308–320".into(),
                    year: 1961,
                    doi: Some("10.1016/0022-3697(61)90041-5".into()),
                    equations: vec!["Eq. (19)–(24)".into()],
                },
                PublicationCitation {
                    authors: "D. D. Stancil & A. Prabhakar".into(),
                    title: "Spin Waves: Theory and Applications".into(),
                    journal: "Springer, New York".into(),
                    year: 2009,
                    doi: Some("10.1007/978-0-387-77865-5".into()),
                    equations: vec!["Ch. 4–5".into()],
                },
            ],
            presets: vec![
                PublicationPreset {
                    preset_id: "de_1961_yig_1um_mssw".into(),
                    label: "Damon–Eshbach (1961) · YIG 1 μm Surface MSSW (φ = 90°)".into(),
                    description: "In-plane YIG 1 μm slab (Ms=140 kA/m, B_ext=100 mT, φ_k=90°): exact closed-form magnetostatic surface spin wave.".into(),
                    citation_index: 0,
                    figure_ref: "Damon & Eshbach (1961) Eq. (24)".into(),
                    formulation_id: FORMULATION_IN_PLANE_WALKER.into(),
                    enabled_effects: vec![],
                    parameters_si: yig_mssw,
                    default_quantity: AnalyticalQuantityKind::FOfK,
                    default_sampling: SamplingSpec {
                        axis_x: Some(AxisSamplingSpec {
                            min: 0.0,
                            max: 3.0e6,
                            samples: 301,
                            explicit_values: None,
                        }),
                        propagation_angle_rad: Some(0.5 * PI),
                        ..Default::default()
                    },
                    expected_reference_points: vec![
                        PresetReferencePoint {
                            x_si: 0.0,
                            y_si: 4.655_257_306_729e9,
                            rel_tolerance: 1e-9,
                            label: "k = 0 (Kittel FMR)".into(),
                            branch_id: Some("de-surface".into()),
                            mode_id: Some("de-mssw-surface".into()),
                            sample_id: Some("de-yig-mssw:k0".into()),
                        },
                        PresetReferencePoint {
                            x_si: 1.0e6,
                            y_si: 5.189_044_748e9,
                            rel_tolerance: 1e-7,
                            label: "k = 1 rad/μm".into(),
                            branch_id: Some("de-surface".into()),
                            mode_id: Some("de-mssw-surface".into()),
                            sample_id: Some("de-yig-mssw:k1".into()),
                        },
                        PresetReferencePoint {
                            x_si: 2.0e6,
                            y_si: 5.257_122_833e9,
                            rel_tolerance: 1e-7,
                            label: "k = 2 rad/μm".into(),
                            branch_id: Some("de-surface".into()),
                            mode_id: Some("de-mssw-surface".into()),
                            sample_id: Some("de-yig-mssw:k2".into()),
                        },
                    ],
                },
                PublicationPreset {
                    preset_id: "de_1961_yig_1um_bvmsw".into(),
                    label: "Damon–Eshbach (1961) · YIG 1 μm Backward Volume (BVMSW, φ = 0°)".into(),
                    description: "In-plane YIG 1 μm slab (Ms=140 kA/m, B_ext=100 mT, φ_k=0°): exact Walker backward-volume fundamental mode.".into(),
                    citation_index: 0,
                    figure_ref: "Damon & Eshbach (1961) Eq. (19) volume branch".into(),
                    formulation_id: FORMULATION_IN_PLANE_WALKER.into(),
                    enabled_effects: vec![],
                    parameters_si: yig_bvmsw,
                    default_quantity: AnalyticalQuantityKind::FOfK,
                    default_sampling: SamplingSpec {
                        axis_x: Some(AxisSamplingSpec {
                            min: 0.0,
                            max: 3.0e6,
                            samples: 301,
                            explicit_values: None,
                        }),
                        propagation_angle_rad: Some(0.0),
                        ..Default::default()
                    },
                    expected_reference_points: vec![
                        PresetReferencePoint {
                            x_si: 0.0,
                            y_si: 4.655_257_306_729e9,
                            rel_tolerance: 1e-9,
                            label: "k = 0".into(),
                            branch_id: Some("de-volume-n0".into()),
                            mode_id: Some("de-bvmsw-n0".into()),
                            sample_id: Some("de-yig-bv:k0".into()),
                        },
                        PresetReferencePoint {
                            x_si: 1.0e6,
                            y_si: 4.070_280_457e9,
                            rel_tolerance: 1e-7,
                            label: "k = 1 rad/μm".into(),
                            branch_id: Some("de-volume-n0".into()),
                            mode_id: Some("de-bvmsw-n0".into()),
                            sample_id: Some("de-yig-bv:k1".into()),
                        },
                        PresetReferencePoint {
                            x_si: 2.0e6,
                            y_si: 3.705_557_410e9,
                            rel_tolerance: 1e-7,
                            label: "k = 2 rad/μm".into(),
                            branch_id: Some("de-volume-n0".into()),
                            mode_id: Some("de-bvmsw-n0".into()),
                            sample_id: Some("de-yig-bv:k2".into()),
                        },
                    ],
                },
                PublicationPreset {
                    preset_id: "de_1961_yig_1um_oblique_60deg".into(),
                    label: "Damon–Eshbach (1961) · YIG 1 μm Oblique Surface MSSW (φ = 60°)".into(),
                    description: "In-plane YIG 1 μm slab at oblique angle φ_k = 60° > φ_c = 37.01°, verifying exact Walker boundary-value root.".into(),
                    citation_index: 0,
                    figure_ref: "Damon & Eshbach (1961) Fig. 5".into(),
                    formulation_id: FORMULATION_IN_PLANE_WALKER.into(),
                    enabled_effects: vec![],
                    parameters_si: yig_oblique,
                    default_quantity: AnalyticalQuantityKind::FOfK,
                    default_sampling: SamplingSpec {
                        axis_x: Some(AxisSamplingSpec {
                            min: 0.0,
                            max: 3.0e6,
                            samples: 301,
                            explicit_values: None,
                        }),
                        propagation_angle_rad: Some(60.0_f64.to_radians()),
                        ..Default::default()
                    },
                    expected_reference_points: vec![
                        PresetReferencePoint {
                            x_si: 1.0e6,
                            y_si: 4.945_141_335e9,
                            rel_tolerance: 1e-7,
                            label: "Oblique MSSW at k = 1 rad/μm".into(),
                            branch_id: Some("de-surface".into()),
                            mode_id: Some("de-mssw-surface".into()),
                            sample_id: Some("de-yig-obl60:k1".into()),
                        },
                        PresetReferencePoint {
                            x_si: 2.0e6,
                            y_si: 4.965_269_876e9,
                            rel_tolerance: 1e-7,
                            label: "Oblique MSSW at k = 2 rad/μm".into(),
                            branch_id: Some("de-surface".into()),
                            mode_id: Some("de-mssw-surface".into()),
                            sample_id: Some("de-yig-obl60:k2".into()),
                        },
                    ],
                },
                PublicationPreset {
                    preset_id: "de_1961_yig_1um_fvmsw".into(),
                    label: "Damon–Eshbach (1961) · YIG 1 μm Out-of-Plane FVMSW".into(),
                    description: "Perpendicularly saturated YIG 1 μm slab (Ms=140 kA/m, B_ext=300 mT): exact Walker forward-volume dispersion.".into(),
                    citation_index: 1,
                    figure_ref: "Stancil & Prabhakar (2009) Ch. 4 FVMSW".into(),
                    formulation_id: FORMULATION_OUT_OF_PLANE_FVMSW.into(),
                    enabled_effects: vec![],
                    parameters_si: yig_fvmsw,
                    default_quantity: AnalyticalQuantityKind::FOfK,
                    default_sampling: SamplingSpec {
                        axis_x: Some(AxisSamplingSpec {
                            min: 0.0,
                            max: 3.0e6,
                            samples: 301,
                            explicit_values: None,
                        }),
                        propagation_angle_rad: Some(0.0),
                        ..Default::default()
                    },
                    expected_reference_points: vec![
                        PresetReferencePoint {
                            x_si: 0.0,
                            y_si: 3.477_078_463e9,
                            rel_tolerance: 1e-8,
                            label: "k = 0".into(),
                            branch_id: Some("de-fvmsw-n0".into()),
                            mode_id: Some("de-fvmsw-n0".into()),
                            sample_id: Some("de-yig-fv:k0".into()),
                        },
                        PresetReferencePoint {
                            x_si: 1.0e6,
                            y_si: 4.292_195_666e9,
                            rel_tolerance: 1e-7,
                            label: "k = 1 rad/μm".into(),
                            branch_id: Some("de-fvmsw-n0".into()),
                            mode_id: Some("de-fvmsw-n0".into()),
                            sample_id: Some("de-yig-fv:k1".into()),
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
                overview_md: "Exact pure magnetostatic (A_ex = 0) Walker boundary-value dispersion for thick ferromagnetic slabs without exchange or DMI.".into(),
                equations: vec![
                    EquationDoc {
                        label: "Walker in-plane slab secular equation".into(),
                        latex: r"\left(1 - \nu^2\sin^2\varphi + \mu^2 p^2\right)\tanh(pkd) + 2\mu p = 0, \qquad p = \sqrt{\sin^2\varphi + \frac{\cos^2\varphi}{\mu}}".into(),
                        description: "Exact surface MSSW root on (f_0, f_max) for |sin φ| > sin φ_c.".into(),
                    },
                    EquationDoc {
                        label: "Walker FVMSW secular equation".into(),
                        latex: r"\tan\!\left(\frac{kd\sqrt{-\mu}}{2} - \frac{n\pi}{2}\right) = \frac{1}{\sqrt{-\mu}}".into(),
                        description: "Exact out-of-plane forward-volume magnetostatic modes for B_ext > μ_0 M_eff.".into(),
                    },
                ],
                assumptions_md: "Zero exchange stiffness (k ≪ 1/λ_ex), zero DMI, no surface pinning, saturated in-plane or out-of-plane slab.".into(),
                validation_summary_md: "Walker boundary residual < 10^-11 at all solved roots; φ = 90° matches exact closed-form MSSW; k → 0 matches Kittel FMR for all angles.".into(),
                python_example: "import fullmag as fm\nres = fm.analysis.models.evaluate('dispersion.damon_eshbach', parameters={'Ms': 140e3, 'B_ext': 0.1, 'thickness_m': 1e-6}, quantity='f_of_k')".into(),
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

        let ms = resolved_params["Ms"];
        let gamma = resolved_params["gamma_over_2pi"];
        let b_ext = resolved_params["B_ext"];
        let d = resolved_params["thickness_m"];
        let ku_ip = if effect_set.contains(EFFECT_UNIAXIAL_IN_PLANE) {
            resolved_params["Ku_in_plane"]
        } else {
            0.0
        };
        let ku_perp = if effect_set.contains(EFFECT_PERPENDICULAR_PMA) {
            resolved_params["Ku_perp"]
        } else {
            0.0
        };
        let mu0_meff = MU0 * ms - (2.0 * ku_perp) / ms;
        let b_k_ip = (2.0 * ku_ip) / ms;

        let (f_h, f_m_eff, f_m) = if request.formulation_id == FORMULATION_OUT_OF_PLANE_FVMSW {
            let b_int = b_ext - mu0_meff;
            if b_int <= 0.0 {
                return Err(AnalyticalModelError::InvalidParameter(format!(
                    "out_of_plane_fvmsw requires perpendicular saturation B_ext ({b_ext:.4} T) > μ_0 M_eff ({mu0_meff:.4} T)"
                )));
            }
            (gamma * b_int, gamma * MU0 * ms, gamma * MU0 * ms)
        } else {
            let b_h = b_ext + b_k_ip;
            if b_h <= 0.0 {
                return Err(AnalyticalModelError::InvalidParameter(
                    "in_plane_walker requires positive effective internal field B_ext + 2 Ku_in_plane / Ms > 0"
                        .into(),
                ));
            }
            if mu0_meff < 0.0 {
                return Err(AnalyticalModelError::InvalidParameter(
                    "in_plane_walker requires easy-plane μ_0 M_eff >= 0; use dispersion.kalinikos_slavin for PMA canted states"
                        .into(),
                ));
            }
            (gamma * b_h, gamma * mu0_meff, gamma * MU0 * ms)
        };

        let prop_rad = request
            .sampling
            .propagation_angle_rad
            .unwrap_or_else(|| resolved_params["propagation_angle_deg"].to_radians());

        let applicability = self.assess_applicability(
            &request.formulation_id,
            &normalized_effects,
            &resolved_params,
            request.simulation_context.as_ref(),
        );

        let mode_count = request.sampling.max_modes.unwrap_or(1).clamp(1, 8);
        let start_mode = request.sampling.mode_index.unwrap_or(0).min(8);
        let slots: Vec<usize> = (start_mode..start_mode + mode_count).collect();

        let payload = match request.quantity {
            AnalyticalQuantityKind::FOfK | AnalyticalQuantityKind::VgOfK => {
                let axis = request.sampling.axis_x.clone().unwrap_or_else(default_k_axis);
                let ks = axis
                    .sample_points()
                    .map_err(AnalyticalModelError::InvalidParameter)?;
                let (sin_p, cos_p) = prop_rad.sin_cos();
                let sin_abs = sin_p.abs();
                let sin_phi_c = if f_m_eff > 1e-6 {
                    (f_h / (f_h + f_m_eff)).sqrt()
                } else {
                    1.0
                };
                let has_surface = request.formulation_id == FORMULATION_IN_PLANE_WALKER
                    && sin_abs > sin_phi_c + 1e-12;
                let is_vg = request.quantity == AnalyticalQuantityKind::VgOfK;

                let mut branches = Vec::with_capacity(slots.len());
                for &slot in &slots {
                    let (base_branch_id, mode_id, label) =
                        if request.formulation_id == FORMULATION_OUT_OF_PLANE_FVMSW {
                            (
                                format!("de-fvmsw-n{slot}"),
                                format!("de-fvmsw-n{slot}"),
                                format!("Damon–Eshbach FVMSW n={slot}"),
                            )
                        } else if has_surface && slot == 0 {
                            (
                                "de-surface".to_string(),
                                "de-mssw-surface".to_string(),
                                "Damon–Eshbach surface MSSW".to_string(),
                            )
                        } else {
                            let vol_n = if has_surface { slot - 1 } else { slot };
                            (
                                format!("de-volume-n{vol_n}"),
                                format!("de-bvmsw-n{vol_n}"),
                                format!("Damon–Eshbach volume BVMSW n={vol_n}"),
                            )
                        };
                    let branch_id = if is_vg {
                        format!("{base_branch_id}-vg")
                    } else {
                        base_branch_id
                    };
                    let y_si: Vec<f64> = ks
                        .iter()
                        .map(|&k_signed| {
                            let eval_k = |kv: f64| {
                                eval_de_primary_at_k(
                                    &request.formulation_id,
                                    f_h,
                                    f_m_eff,
                                    f_m,
                                    d,
                                    kv * cos_p,
                                    kv * sin_p,
                                    slot,
                                )
                            };
                            if !is_vg {
                                eval_k(k_signed)
                            } else {
                                let h = (k_signed.abs() * 1e-4).max(1.0e2);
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
                        })
                        .collect();
                    branches.push(EvaluatedBranch {
                        sample_ids: build_sample_ids(&branch_id, ks.len()),
                        branch_id,
                        mode_id: Some(mode_id),
                        label,
                        mode_index: slot,
                        x_si: ks.clone(),
                        y_si,
                    });
                }
                EvaluatedQuantityPayload::Curve1D {
                    x_label: "Wavevector k".into(),
                    x_unit_si: "rad/m".into(),
                    y_label: if is_vg {
                        "Group velocity v_g".into()
                    } else {
                        "Frequency f".into()
                    },
                    y_unit_si: if is_vg { "m/s".into() } else { "Hz".into() },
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
                let mut grids = Vec::with_capacity(slots.len());
                for &slot in &slots {
                    let mut z_si = Vec::with_capacity(kx_vals.len() * ky_vals.len());
                    for &ky in &ky_vals {
                        for &kx in &kx_vals {
                            z_si.push(eval_de_primary_at_k(
                                &request.formulation_id,
                                f_h,
                                f_m_eff,
                                f_m,
                                d,
                                kx,
                                ky,
                                slot,
                            ));
                        }
                    }
                    let branch_id = if request.formulation_id == FORMULATION_OUT_OF_PLANE_FVMSW {
                        format!("de-fvmsw-n{slot}")
                    } else if slot == 0 {
                        "de-fundamental-surface-volume".to_string()
                    } else {
                        format!("de-volume-n{}", slot - 1)
                    };
                    grids.push(EvaluatedGrid2D {
                        x_sample_ids: build_axis_sample_ids(&branch_id, "kx", kx_vals.len()),
                        y_sample_ids: build_axis_sample_ids(&branch_id, "ky", ky_vals.len()),
                        mode_id: Some(branch_id.clone()),
                        branch_id,
                        label: format!("Damon–Eshbach 2D dispersion (slot {slot})"),
                        mode_index: slot,
                        x_si: kx_vals.clone(),
                        y_si: ky_vals.clone(),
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
        _formulation_id: &str,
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

        if let (Some(aex), Some(max_k)) = (ctx.aex_j_per_m, ctx.max_k_rad_per_m) {
            let ms = ctx.ms_a_per_m.or_else(|| parameters_si.get("Ms").copied()).unwrap_or(140e3);
            let lex = (2.0 * aex / (MU0 * ms * ms)).max(0.0).sqrt();
            let k_lex = max_k * lex;
            checked.push(format!("k_max * lambda_ex = {k_lex:.3}"));
            if k_lex > 0.25 {
                status = ApplicabilityStatus::OutsideValidityRange;
                reasons.push(format!(
                    "Exchange contribution is non-negligible (k_max·λ_ex = {k_lex:.2} > 0.25); use Kalinikos–Slavin instead of pure magnetostatic Damon–Eshbach."
                ));
            }
        }
        if ctx.dmi_ind_j_per_m2.map_or(false, |d| d.abs() > 1e-6)
            || ctx.dmi_bulk_j_per_m2.map_or(false, |d| d.abs() > 1e-6)
        {
            checked.push("dmi_nonzero=true".into());
            status = ApplicabilityStatus::Incompatible;
            reasons.push("Damon–Eshbach pure magnetostatic model omits DMI nonreciprocity.".into());
        }
        if status == ApplicabilityStatus::Compatible {
            reasons.push("Simulation lies in the long-wavelength magnetostatic regime.".into());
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
    fn damon_eshbach_presets_and_walker_residual_pass() {
        let model = DamonEshbachModel;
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
                max: 3.0e6,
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
                panic!("Curve1D");
            };
            let b = &branches[0];
            for (i, pt) in preset.expected_reference_points.iter().enumerate() {
                assert_eq!(Some(b.branch_id.as_str()), pt.branch_id.as_deref());
                let rel_err = (b.y_si[i] - pt.y_si).abs() / pt.y_si.max(1.0);
                assert!(
                    rel_err <= pt.rel_tolerance,
                    "preset '{}' pt '{}': got {} vs {} (rel={})",
                    preset.preset_id,
                    pt.label,
                    b.y_si[i],
                    pt.y_si,
                    rel_err
                );
            }
        }

        // Verify oblique Walker boundary residual < 1e-11
        let f_h = DEFAULT_GAMMA_OVER_2PI_HZ_PER_T * 0.10;
        let f_m = DEFAULT_GAMMA_OVER_2PI_HZ_PER_T * MU0 * 140.0e3;
        let f_0 = (f_h * (f_h + f_m)).sqrt();
        let phi = 60.0_f64.to_radians();
        let root = solve_in_plane_surface_mssw_hz(f_h, f_m, 1.0, phi.sin().abs(), phi.cos().powi(2))
            .expect("oblique MSSW root");
        let resid = damon_eshbach_in_plane_walker_residual(
            root,
            f_h,
            f_m,
            f_0,
            1.0,
            phi.sin().powi(2),
            phi.cos().powi(2),
        );
        assert!(resid.abs() < 1e-11, "Walker residual too large: {resid}");
    }

    #[test]
    fn damon_eshbach_rejects_in_plane_anisotropy_on_oop_and_unsaturated_oop() {
        let model = DamonEshbachModel;
        let err_comp = model.evaluate(&EvaluateRequest {
            formulation_id: FORMULATION_OUT_OF_PLANE_FVMSW.into(),
            enabled_effects: vec![EFFECT_UNIAXIAL_IN_PLANE.into()],
            parameters_si: BTreeMap::from([("B_ext".into(), 0.30)]),
            quantity: AnalyticalQuantityKind::FOfK,
            sampling: SamplingSpec::default(),
            simulation_context: None,
        });
        assert!(matches!(err_comp, Err(AnalyticalModelError::InvalidComposition(_))));

        let err_unsat = model.evaluate(&EvaluateRequest {
            formulation_id: FORMULATION_OUT_OF_PLANE_FVMSW.into(),
            enabled_effects: vec![],
            parameters_si: BTreeMap::from([("Ms".into(), 800.0e3), ("B_ext".into(), 0.50)]),
            quantity: AnalyticalQuantityKind::FOfK,
            sampling: SamplingSpec::default(),
            simulation_context: None,
        });
        assert!(matches!(err_unsat, Err(AnalyticalModelError::InvalidParameter(_))));
    }
}
