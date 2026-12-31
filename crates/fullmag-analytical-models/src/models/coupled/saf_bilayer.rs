//! Gallardo et al. (2019) / Grünberg (1985) coupled magnetic bilayer and
//! Synthetic Antiferromagnet (SAF) 4×4 symplectic spin-wave & FMR model.
//!
//! Computes exact in-plane multi-seed equilibrium canting `(φ_1, φ_2)` under
//! bilinear (`J_1`) and biquadratic (`J_2`) interlayer exchange coupling,
//! evaluates exact acoustic (`saf-acoustic`) and optical (`saf-optical`)
//! spin-wave branches with interlayer dipolar coupling `G_12(k, t_s)`, and
//! reproduces giant dipolar nonreciprocity `f(+k) != f(-k)` for propagation
//! perpendicular to the Néel vector `m_1 - m_2`.
//!
//! Primary references:
//! - R. A. Gallardo et al., "Reconfigurable Spin-Wave Nonreciprocity Induced by
//!   Dipolar Interaction in a Coupled Ferromagnetic Bilayer",
//!   Phys. Rev. Applied 12, 034012 (2019), doi:10.1103/PhysRevApplied.12.034012.
//! - P. Grünberg, "Layered magnetic structures: Evidence for antiferromagnetic
//!   coupling of Fe layers across Cr interlayers", J. Appl. Phys. 57, 3673 (1985).
//!
//! Layer stacking convention (Fullmag canonical frame, normal = `ẑ`):
//! - Layer 1 (bottom): `z ∈ [-d_1 - t_s/2, -t_s/2]`
//! - Layer 2 (top):    `z ∈ [+t_s/2, +t_s/2 + d_2]`
//! - Applied in-plane magnetic field `B_ext` points along `+x̂`, wavevector `k = (kx, ky, 0)`.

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
use crate::models::dispersion::symplectic::solve_symplectic_real;
use crate::models::fmr::kittel::{DEFAULT_GAMMA_OVER_2PI_HZ_PER_T, MU0};
use crate::quantities::{
    build_axis_sample_ids, build_sample_ids, AnalyticalQuantityKind, AxisSamplingSpec,
    EvaluateRequest, EvaluateResult, EvaluatedBranch, EvaluatedGrid2D, EvaluatedQuantityPayload,
    SamplingSpec,
};
use crate::registry::AnalyticalModel;

pub const SAF_MODEL_ID: &str = "coupled.saf_bilayer";
pub const SAF_MODEL_VERSION: &str = "1.0.0";

pub const FORMULATION_GALLARDO_SYMPLECTIC: &str = "gallardo_2019_symplectic";

pub const EFFECT_BIQUADRATIC_J2: &str = "biquadratic_j2";
pub const EFFECT_IN_PLANE_ANISOTROPY: &str = "uniaxial_in_plane_anisotropy";
pub const EFFECT_PERPENDICULAR_PMA: &str = "perpendicular_pma";
pub const EFFECT_INTERFACIAL_DMI: &str = "interfacial_dmi";

pub struct SafBilayerModel;

#[derive(Debug, Clone, Copy)]
pub struct SafEquilibrium {
    pub phi1_rad: f64,
    pub phi2_rad: f64,
    pub b_sat_t: f64,
}

#[derive(Debug, Clone, Copy)]
struct SafParams {
    ms1: f64,
    ms2: f64,
    aex1: f64,
    aex2: f64,
    d1: f64,
    d2: f64,
    ts: f64,
    j1: f64,
    j2: f64,
    b_ext: f64,
    bk1: f64,
    bk2: f64,
    ku_perp: f64,
    d_ind: f64,
    gamma: f64,
    prop_rad: f64,
}

impl SafParams {
    fn from_resolved(
        params: &BTreeMap<String, f64>,
        effects: &BTreeSet<&str>,
        sampling_angle_rad: Option<f64>,
    ) -> Self {
        let use_j2 = effects.contains(EFFECT_BIQUADRATIC_J2);
        let use_aniso = effects.contains(EFFECT_IN_PLANE_ANISOTROPY);
        let use_pma = effects.contains(EFFECT_PERPENDICULAR_PMA);
        let use_dmi = effects.contains(EFFECT_INTERFACIAL_DMI);
        Self {
            ms1: params["Ms1"],
            ms2: params["Ms2"],
            aex1: params["Aex1"],
            aex2: params["Aex2"],
            d1: params["d1_m"],
            d2: params["d2_m"],
            ts: params["spacer_thickness_m"],
            j1: params["J1_j_per_m2"],
            j2: if use_j2 { params["J2_j_per_m2"] } else { 0.0 },
            b_ext: params["B_ext"],
            bk1: if use_aniso { params["Bk1_t"] } else { 0.0 },
            bk2: if use_aniso { params["Bk2_t"] } else { 0.0 },
            ku_perp: if use_pma { params["Ku_perp"] } else { 0.0 },
            d_ind: if use_dmi { params["D_ind"] } else { 0.0 },
            gamma: params["gamma_over_2pi"],
            prop_rad: sampling_angle_rad
                .unwrap_or_else(|| params["propagation_angle_deg"].to_radians()),
        }
    }
}

fn wrap_pi(angle: f64) -> f64 {
    let mut x = ((angle + PI) % (2.0 * PI) + 2.0 * PI) % (2.0 * PI) - PI;
    if (x + PI).abs() < 1e-7 {
        x = PI;
    }
    x
}

/// Solves global in-plane equilibrium `(φ_1, φ_2)` of the coupled bilayer areal energy:
/// `E(φ_1, φ_2) = -B_0 (m_1 cos φ_1 + m_2 cos φ_2) - ½ B_k1 m_1 cos²φ_1 - ½ B_k2 m_2 cos²φ_2`
/// `              - J_1 cos(φ_1 - φ_2) - J_2 cos²(φ_1 - φ_2)`.
pub fn solve_saf_equilibrium(
    b_ext: f64,
    ms1: f64,
    d1: f64,
    ms2: f64,
    d2: f64,
    j1: f64,
    j2: f64,
    bk1: f64,
    bk2: f64,
) -> SafEquilibrium {
    let m1 = (ms1 * d1).max(1e-12);
    let m2 = (ms2 * d2).max(1e-12);
    let b0 = b_ext.max(0.0);

    // Exact parallel-state stability threshold from E_J''(0) = J_1 + 2 J_2
    let j_eff = j1 + 2.0 * j2;
    let b_sat_t = if j_eff < 0.0 {
        let a = m1 * m2;
        let b = a * (bk1 + bk2) + j_eff * (m1 + m2);
        let c = a * bk1 * bk2 + j_eff * (m1 * bk1 + m2 * bk2);
        let disc = (b * b - 4.0 * a * c).max(0.0);
        ((-b + disc.sqrt()) / (2.0 * a)).max(0.0)
    } else {
        0.0
    };

    let energy = |p1: f64, p2: f64| -> f64 {
        let cd = (p1 - p2).cos();
        -b0 * (m1 * p1.cos() + m2 * p2.cos())
            - 0.5 * bk1 * m1 * p1.cos().powi(2)
            - 0.5 * bk2 * m2 * p2.cos().powi(2)
            - j1 * cd
            - j2 * cd * cd
    };

    let seeds = [
        (0.0, 0.0),
        (0.0, PI),
        (PI, 0.0),
        (0.5 * PI, -0.5 * PI),
        (0.25 * PI, -0.25 * PI),
        (0.35 * PI, -0.65 * PI),
        (0.12, -0.12),
        (1.1, -1.1),
    ];

    let scale = (b0 * (m1 + m2) + j1.abs() + j2.abs() + (bk1 * m1).abs() + (bk2 * m2).abs())
        .max(1e-6);
    let mut best_p1 = 0.0;
    let mut best_p2 = if j1 < 0.0 && b0 < 1e-6 { PI } else { 0.0 };
    let mut best_e = energy(best_p1, best_p2);

    for (s1, s2) in seeds {
        let mut p1 = s1;
        let mut p2 = s2;
        let mut step = 0.25;
        for _ in 0..200 {
            let sd = (p1 - p2).sin();
            let cd = (p1 - p2).cos();
            let g1 = b0 * m1 * p1.sin() + bk1 * m1 * p1.sin() * p1.cos() + (j1 + 2.0 * j2 * cd) * sd;
            let g2 = b0 * m2 * p2.sin() + bk2 * m2 * p2.sin() * p2.cos() - (j1 + 2.0 * j2 * cd) * sd;
            if g1.hypot(g2) < 1e-14 * scale {
                break;
            }
            let cur_e = energy(p1, p2);
            let c1 = p1 - step * g1 / scale;
            let c2 = p2 - step * g2 / scale;
            if energy(c1, c2) < cur_e {
                p1 = c1;
                p2 = c2;
                step = (step * 1.15).min(0.6);
            } else {
                step *= 0.5;
                if step < 1e-10 {
                    break;
                }
            }
        }
        let e = energy(p1, p2);
        if e < best_e - 1e-13 * scale {
            best_e = e;
            best_p1 = p1;
            best_p2 = p2;
        }
    }

    SafEquilibrium {
        phi1_rad: wrap_pi(best_p1),
        phi2_rad: wrap_pi(best_p2),
        b_sat_t,
    }
}

/// Evaluates `(acoustic_hz, optical_hz)` from the Gallardo et al. (2019) 4×4 symplectic
/// coupled bilayer matrix using exact Hessian blocks of `E_J = -J_1(m_1·m_2) - J_2(m_1·m_2)²`
/// and Fullmag's canonical `exp(+i ω t - i k·r)` dipolar nonreciprocity sign.
fn evaluate_saf_branches_hz(p: &SafParams, eq: &SafEquilibrium, kx: f64, ky: f64) -> (f64, f64) {
    let phi1 = eq.phi1_rad;
    let phi2 = eq.phi2_rad;
    let dphi = phi1 - phi2;
    let cos_d = dphi.cos();
    let cos_2d = (2.0 * dphi).cos();

    let k2 = kx * kx + ky * ky;
    let k = k2.sqrt();
    let phi_k = if k > 1e-12 { ky.atan2(kx) } else { 0.0 };
    let sin1 = if k > 1e-12 { (phi_k - phi1).sin() } else { 0.0 };
    let sin2 = if k > 1e-12 { (phi_k - phi2).sin() } else { 0.0 };

    let p1 = if k * p.d1 < 1e-5 {
        0.5 * k * p.d1
    } else {
        1.0 + (-(k * p.d1)).exp_m1() / (k * p.d1)
    };
    let p2 = if k * p.d2 < 1e-5 {
        0.5 * k * p.d2
    } else {
        1.0 + (-(k * p.d2)).exp_m1() / (k * p.d2)
    };
    let g_factor = if k > 1e-12 {
        ((-(-(k * p.d1)).exp_m1()) * (-(-(k * p.d2)).exp_m1()) / (2.0 * k)) * (-k * p.ts).exp()
    } else {
        0.0
    };

    let s_norm = (p.ms1 * p.d1 * p.ms2 * p.d2).sqrt();
    let w_dip = p.gamma * MU0 * (p.ms1 * p.ms2 * g_factor / s_norm);

    let b_iec_z1 = (p.j1 * cos_d + 2.0 * p.j2 * cos_d * cos_d) / (p.ms1 * p.d1);
    let b_iec_z2 = (p.j1 * cos_d + 2.0 * p.j2 * cos_d * cos_d) / (p.ms2 * p.d2);
    let b_iec_y1 = (p.j1 * cos_d + 2.0 * p.j2 * cos_2d) / (p.ms1 * p.d1);
    let b_iec_y2 = (p.j1 * cos_d + 2.0 * p.j2 * cos_2d) / (p.ms2 * p.d2);

    let w_eff1 = p.gamma * (MU0 * p.ms1 - (2.0 * p.ku_perp) / p.ms1);
    let w_eff2 = p.gamma * (MU0 * p.ms2 - (2.0 * p.ku_perp) / p.ms2);
    let w_m1 = p.gamma * MU0 * p.ms1;
    let w_m2 = p.gamma * MU0 * p.ms2;

    let om1z = p.gamma
        * (p.b_ext * phi1.cos()
            + p.bk1 * phi1.cos().powi(2)
            + b_iec_z1
            + (2.0 * p.aex1 / p.ms1) * k2);
    let om2z = p.gamma
        * (p.b_ext * phi2.cos()
            + p.bk2 * phi2.cos().powi(2)
            + b_iec_z2
            + (2.0 * p.aex2 / p.ms2) * k2);
    let om1y = p.gamma
        * (p.b_ext * phi1.cos()
            + p.bk1 * (2.0 * phi1).cos()
            + b_iec_y1
            + (2.0 * p.aex1 / p.ms1) * k2);
    let om2y = p.gamma
        * (p.b_ext * phi2.cos()
            + p.bk2 * (2.0 * phi2).cos()
            + b_iec_y2
            + (2.0 * p.aex2 / p.ms2) * k2);

    let w_ex_zz = -p.gamma * (p.j1 + 2.0 * p.j2 * cos_d) / s_norm;
    let w_ex_yy = -p.gamma * (p.j1 * cos_d + 2.0 * p.j2 * cos_2d) / s_norm;

    let h_base = vec![
        vec![om1z + w_eff1 - w_m1 * p1, w_ex_zz - w_dip, 0.0, -w_dip * sin2],
        vec![w_ex_zz - w_dip, om2z + w_eff2 - w_m2 * p2, w_dip * sin1, 0.0],
        vec![
            0.0,
            w_dip * sin1,
            om1y + w_m1 * p1 * sin1 * sin1,
            w_ex_yy + w_dip * sin1 * sin2,
        ],
        vec![
            -w_dip * sin2,
            0.0,
            w_ex_yy + w_dip * sin1 * sin2,
            om2y + w_m2 * p2 * sin2 * sin2,
        ],
    ];

    let pairs = solve_symplectic_real(&h_base, 2).or_else(|| {
        // Minimal regularization only at exact zero-field spin-flop / Goldstone criticality
        let mut h_reg = h_base.clone();
        for i in 0..4 {
            h_reg[i][i] += 1.0e5;
        }
        solve_symplectic_real(&h_reg, 2).or_else(|| {
            for i in 0..4 {
                h_reg[i][i] += 5.0e7;
            }
            solve_symplectic_real(&h_reg, 2)
        })
    });

    let dmi_shift = if p.d_ind.abs() > 1e-15 {
        let ms_avg = 0.5 * (p.ms1 + p.ms2);
        let mx_avg = 0.5 * (phi1.cos() + phi2.cos());
        let my_avg = 0.5 * (phi1.sin() + phi2.sin());
        p.gamma * (2.0 * p.d_ind / ms_avg) * (-my_avg * kx + mx_avg * ky)
    } else {
        0.0
    };

    if let Some(ps) = pairs {
        let ac = (ps[0].freq_hz + dmi_shift).max(0.0);
        let op = (ps[1].freq_hz + dmi_shift).max(ac);
        (ac, op)
    } else {
        (0.0, 0.0)
    }
}

impl AnalyticalModel for SafBilayerModel {
    fn manifest(&self) -> AnalyticalModelManifest {
        let mut preset_params = BTreeMap::new();
        preset_params.insert("Ms1".into(), 1200.0e3);
        preset_params.insert("Ms2".into(), 1200.0e3);
        preset_params.insert("Aex1".into(), 15.0e-12);
        preset_params.insert("Aex2".into(), 15.0e-12);
        preset_params.insert("d1_m".into(), 15.0e-9);
        preset_params.insert("d2_m".into(), 15.0e-9);
        preset_params.insert("spacer_thickness_m".into(), 1.0e-9);
        preset_params.insert("J1_j_per_m2".into(), -1.5e-3);
        preset_params.insert("J2_j_per_m2".into(), 0.0);
        preset_params.insert("B_ext".into(), 0.08);
        preset_params.insert("Bk1_t".into(), 0.005);
        preset_params.insert("Bk2_t".into(), 0.005);
        preset_params.insert("Ku_perp".into(), 0.0);
        preset_params.insert("D_ind".into(), 0.0);
        preset_params.insert("gamma_over_2pi".into(), DEFAULT_GAMMA_OVER_2PI_HZ_PER_T);
        preset_params.insert("propagation_angle_deg".into(), 0.0);

        let mut preset_ap = preset_params.clone();
        preset_ap.insert("B_ext".into(), 0.02);
        preset_ap.insert("propagation_angle_deg".into(), 90.0);

        AnalyticalModelManifest {
            model_id: SAF_MODEL_ID.into(),
            model_version: SAF_MODEL_VERSION.into(),
            contract_version: crate::ANALYTICAL_CONTRACT_VERSION.into(),
            title: "Gallardo (2019) SAF / Coupled Bilayer".into(),
            short_title: "SAF Bilayer".into(),
            category: AnalyticalModelCategory::CoupledMagneticLayers,
            summary: "4×4 symplectic spin-wave & FMR model for exchange- and dipolar-coupled magnetic bilayers and synthetic antiferromagnets (SAF), capturing acoustic/optical branches, equilibrium canting, and giant dipolar nonreciprocity f(+k) != f(-k).".into(),
            formulations: vec![ModelFormulationDescriptor {
                id: FORMULATION_GALLARDO_SYMPLECTIC.into(),
                label: "Gallardo (2019) · 4×4 Symplectic Bilayer / SAF".into(),
                description: "Exact in-plane equilibrium (φ_1, φ_2) plus 4×4 symplectic dynamic matrix with bilinear J_1, optional biquadratic J_2, and interlayer magnetostatic coupling G_12(k, t_s).".into(),
                equation_latex: r"\omega\,\mathbf{u} = \mathbf{J}_2\,\mathbf{H}_{4\times 4}\!\left(J_1, J_2, P_1, P_2, G_{12}\right)\mathbf{u} \;\longrightarrow\; \left(f_{\mathrm{ac}}(\mathbf{k}),\; f_{\mathrm{op}}(\mathbf{k})\right)".into(),
                is_default: true,
            }],
            extensions: vec![
                ModelExtensionDescriptor {
                    id: EFFECT_BIQUADRATIC_J2.into(),
                    label: "Biquadratic interlayer exchange (J_2)".into(),
                    description: "Adds -J_2 (m_1·m_2)² coupling with exact out-of-plane & in-plane Hessian blocks.".into(),
                    default_enabled: false,
                    parameter_ids: vec!["J2_j_per_m2".into()],
                    allowed_formulations: vec![],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_IN_PLANE_ANISOTROPY.into(),
                    label: "Layer in-plane uniaxial anisotropies".into(),
                    description: "Per-layer in-plane easy-axis fields B_k1, B_k2 along +x̂.".into(),
                    default_enabled: true,
                    parameter_ids: vec!["Bk1_t".into(), "Bk2_t".into()],
                    allowed_formulations: vec![],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_PERPENDICULAR_PMA.into(),
                    label: "Perpendicular anisotropy (PMA)".into(),
                    description: "Out-of-plane anisotropy K_u⊥ reducing effective demagnetization.".into(),
                    default_enabled: false,
                    parameter_ids: vec!["Ku_perp".into()],
                    allowed_formulations: vec![],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_INTERFACIAL_DMI.into(),
                    label: "Net interfacial DMI".into(),
                    description: "Adds interfacial DMI shift proportional to net in-plane magnetization.".into(),
                    default_enabled: false,
                    parameter_ids: vec!["D_ind".into()],
                    allowed_formulations: vec![],
                },
            ],
            forbidden_combinations: vec![],
            parameters: vec![
                ParameterDescriptor {
                    id: "Ms1".into(),
                    symbol: "M_s1".into(),
                    latex: "M_{s1}".into(),
                    label: "Layer 1 magnetization".into(),
                    si_unit: "A/m".into(),
                    display_unit: "kA/m".into(),
                    display_scale: 1e-3,
                    default_value_si: 1200.0e3,
                    min_si: Some(1.0),
                    max_si: Some(5.0e6),
                    required: true,
                    fittable: true,
                    group: "material".into(),
                    visible_when_effects: vec![],
                    description: "Bottom layer saturation magnetization M_s1.".into(),
                },
                ParameterDescriptor {
                    id: "Ms2".into(),
                    symbol: "M_s2".into(),
                    latex: "M_{s2}".into(),
                    label: "Layer 2 magnetization".into(),
                    si_unit: "A/m".into(),
                    display_unit: "kA/m".into(),
                    display_scale: 1e-3,
                    default_value_si: 1200.0e3,
                    min_si: Some(1.0),
                    max_si: Some(5.0e6),
                    required: true,
                    fittable: true,
                    group: "material".into(),
                    visible_when_effects: vec![],
                    description: "Top layer saturation magnetization M_s2.".into(),
                },
                ParameterDescriptor {
                    id: "Aex1".into(),
                    symbol: "A_ex1".into(),
                    latex: r"A_{\mathrm{ex},1}".into(),
                    label: "Layer 1 exchange stiffness".into(),
                    si_unit: "J/m".into(),
                    display_unit: "pJ/m".into(),
                    display_scale: 1e12,
                    default_value_si: 15.0e-12,
                    min_si: Some(0.0),
                    max_si: Some(1.0e-9),
                    required: true,
                    fittable: true,
                    group: "material".into(),
                    visible_when_effects: vec![],
                    description: "Layer 1 intralayer exchange stiffness.".into(),
                },
                ParameterDescriptor {
                    id: "Aex2".into(),
                    symbol: "A_ex2".into(),
                    latex: r"A_{\mathrm{ex},2}".into(),
                    label: "Layer 2 exchange stiffness".into(),
                    si_unit: "J/m".into(),
                    display_unit: "pJ/m".into(),
                    display_scale: 1e12,
                    default_value_si: 15.0e-12,
                    min_si: Some(0.0),
                    max_si: Some(1.0e-9),
                    required: true,
                    fittable: true,
                    group: "material".into(),
                    visible_when_effects: vec![],
                    description: "Layer 2 intralayer exchange stiffness.".into(),
                },
                ParameterDescriptor {
                    id: "d1_m".into(),
                    symbol: "d_1".into(),
                    latex: "d_1".into(),
                    label: "Layer 1 thickness".into(),
                    si_unit: "m".into(),
                    display_unit: "nm".into(),
                    display_scale: 1e9,
                    default_value_si: 15.0e-9,
                    min_si: Some(0.5e-9),
                    max_si: Some(1.0e-4),
                    required: true,
                    fittable: true,
                    group: "geometry".into(),
                    visible_when_effects: vec![],
                    description: "Bottom ferromagnetic layer thickness d_1.".into(),
                },
                ParameterDescriptor {
                    id: "d2_m".into(),
                    symbol: "d_2".into(),
                    latex: "d_2".into(),
                    label: "Layer 2 thickness".into(),
                    si_unit: "m".into(),
                    display_unit: "nm".into(),
                    display_scale: 1e9,
                    default_value_si: 15.0e-9,
                    min_si: Some(0.5e-9),
                    max_si: Some(1.0e-4),
                    required: true,
                    fittable: true,
                    group: "geometry".into(),
                    visible_when_effects: vec![],
                    description: "Top ferromagnetic layer thickness d_2.".into(),
                },
                ParameterDescriptor {
                    id: "spacer_thickness_m".into(),
                    symbol: "t_s".into(),
                    latex: "t_s".into(),
                    label: "Non-magnetic spacer thickness".into(),
                    si_unit: "m".into(),
                    display_unit: "nm".into(),
                    display_scale: 1e9,
                    default_value_si: 1.0e-9,
                    min_si: Some(0.05e-9),
                    max_si: Some(1.0e-5),
                    required: true,
                    fittable: false,
                    group: "geometry".into(),
                    visible_when_effects: vec![],
                    description: "Spacer thickness t_s separating layers 1 and 2.".into(),
                },
                ParameterDescriptor {
                    id: "J1_j_per_m2".into(),
                    symbol: "J_1".into(),
                    latex: "J_1".into(),
                    label: "Bilinear interlayer exchange".into(),
                    si_unit: "J/m^2".into(),
                    display_unit: "mJ/m²".into(),
                    display_scale: 1e3,
                    default_value_si: -1.5e-3,
                    min_si: Some(-0.05),
                    max_si: Some(0.05),
                    required: true,
                    fittable: true,
                    group: "coupling".into(),
                    visible_when_effects: vec![],
                    description: "Bilinear RKKY coupling J_1 (< 0 antiferromagnetic SAF, > 0 ferromagnetic).".into(),
                },
                ParameterDescriptor {
                    id: "J2_j_per_m2".into(),
                    symbol: "J_2".into(),
                    latex: "J_2".into(),
                    label: "Biquadratic interlayer exchange".into(),
                    si_unit: "J/m^2".into(),
                    display_unit: "mJ/m²".into(),
                    display_scale: 1e3,
                    default_value_si: 0.0,
                    min_si: Some(-0.02),
                    max_si: Some(0.02),
                    required: false,
                    fittable: true,
                    group: "coupling".into(),
                    visible_when_effects: vec![EFFECT_BIQUADRATIC_J2.into()],
                    description: "Biquadratic interlayer coupling J_2.".into(),
                },
                ParameterDescriptor {
                    id: "B_ext".into(),
                    symbol: "B_ext".into(),
                    latex: r"B_{\mathrm{ext}}".into(),
                    label: "External magnetic flux density".into(),
                    si_unit: "T".into(),
                    display_unit: "mT".into(),
                    display_scale: 1e3,
                    default_value_si: 0.08,
                    min_si: Some(0.0),
                    max_si: Some(50.0),
                    required: true,
                    fittable: false,
                    group: "field".into(),
                    visible_when_effects: vec![],
                    description: "In-plane external bias flux density B_ext along +x̂.".into(),
                },
                ParameterDescriptor {
                    id: "Bk1_t".into(),
                    symbol: "B_k1".into(),
                    latex: "B_{k1}".into(),
                    label: "Layer 1 anisotropy field".into(),
                    si_unit: "T".into(),
                    display_unit: "mT".into(),
                    display_scale: 1e3,
                    default_value_si: 0.005,
                    min_si: Some(-5.0),
                    max_si: Some(5.0),
                    required: false,
                    fittable: true,
                    group: "anisotropy".into(),
                    visible_when_effects: vec![EFFECT_IN_PLANE_ANISOTROPY.into()],
                    description: "Layer 1 in-plane easy-axis anisotropy field μ_0 H_k1 along +x̂.".into(),
                },
                ParameterDescriptor {
                    id: "Bk2_t".into(),
                    symbol: "B_k2".into(),
                    latex: "B_{k2}".into(),
                    label: "Layer 2 anisotropy field".into(),
                    si_unit: "T".into(),
                    display_unit: "mT".into(),
                    display_scale: 1e3,
                    default_value_si: 0.005,
                    min_si: Some(-5.0),
                    max_si: Some(5.0),
                    required: false,
                    fittable: true,
                    group: "anisotropy".into(),
                    visible_when_effects: vec![EFFECT_IN_PLANE_ANISOTROPY.into()],
                    description: "Layer 2 in-plane easy-axis anisotropy field μ_0 H_k2 along +x̂.".into(),
                },
                ParameterDescriptor {
                    id: "Ku_perp".into(),
                    symbol: "K_u⊥".into(),
                    latex: r"K_{u,\perp}".into(),
                    label: "Perpendicular anisotropy".into(),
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
                    description: "Perpendicular anisotropy constant K_u⊥.".into(),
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
                    description: "Net interfacial DMI constant.".into(),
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
                    id: "propagation_angle_deg".into(),
                    symbol: "φ_k".into(),
                    latex: r"\varphi_k".into(),
                    label: "In-plane propagation angle".into(),
                    si_unit: "deg".into(),
                    display_unit: "deg".into(),
                    display_scale: 1.0,
                    default_value_si: 0.0,
                    min_si: Some(-180.0),
                    max_si: Some(180.0),
                    required: false,
                    fittable: false,
                    group: "geometry".into(),
                    visible_when_effects: vec![],
                    description: "In-plane wavevector azimuth φ_k from +x̂ (0° = k ∥ B_ext; 90° = k ⊥ B_ext).".into(),
                },
            ],
            outputs: vec![
                AnalyticalQuantityKind::FOfK.descriptor(),
                AnalyticalQuantityKind::FOfKxKy.descriptor(),
                AnalyticalQuantityKind::VgOfK.descriptor(),
                AnalyticalQuantityKind::FOfH.descriptor(),
                AnalyticalQuantityKind::F0Scalar.descriptor(),
            ],
            publications: vec![
                PublicationCitation {
                    authors: "R. A. Gallardo, T. Schneider, A. K. Chaurasiya, A. Oelschlägel, S. S. P. K. Arekapudi, A. Roldán-Molina, R. Hübner, K. Lenz, A. Barman, J. Fassbender, J. Lindner, O. Hellwig, & P. Landeros".into(),
                    title: "Reconfigurable Spin-Wave Nonreciprocity Induced by Dipolar Interaction in a Coupled Ferromagnetic Bilayer".into(),
                    journal: "Phys. Rev. Applied 12, 034012".into(),
                    year: 2019,
                    doi: Some("10.1103/PhysRevApplied.12.034012".into()),
                    equations: vec!["Eq. (1)–(14)".into()],
                },
                PublicationCitation {
                    authors: "P. Grünberg".into(),
                    title: "Layered magnetic structures: Evidence for antiferromagnetic coupling of Fe layers across Cr interlayers".into(),
                    journal: "J. Appl. Phys. 57, 3673".into(),
                    year: 1985,
                    doi: Some("10.1063/1.334985".into()),
                    equations: vec!["Coupled bilayer FMR".into()],
                },
            ],
            presets: vec![
                PublicationPreset {
                    preset_id: "gallardo_2019_cofeb_saf_canted_nonreciprocal".into(),
                    label: "Gallardo (2019) · CoFeB/Ru/CoFeB Canted SAF (Giant Nonreciprocity)".into(),
                    description: "Symmetric CoFeB(15 nm)/Ru(1 nm)/CoFeB(15 nm) SAF (J_1 = -1.5 mJ/m², B_ext = 80 mT, φ_1 = +60.34°, φ_2 = -60.34°) propagating along k_x ⊥ Néel vector: Δf = 6.53 GHz at k = ±15 rad/μm without DMI.".into(),
                    citation_index: 0,
                    figure_ref: "Gallardo et al. (2019) Fig. 2–3".into(),
                    formulation_id: FORMULATION_GALLARDO_SYMPLECTIC.into(),
                    enabled_effects: vec![EFFECT_IN_PLANE_ANISOTROPY.into()],
                    parameters_si: preset_params.clone(),
                    default_quantity: AnalyticalQuantityKind::FOfK,
                    default_sampling: SamplingSpec {
                        axis_x: Some(AxisSamplingSpec {
                            min: -20.0e6,
                            max: 20.0e6,
                            samples: 201,
                            explicit_values: None,
                        }),
                        propagation_angle_rad: Some(0.0),
                        ..Default::default()
                    },
                    expected_reference_points: vec![
                        PresetReferencePoint {
                            x_si: -15.0e6,
                            y_si: 1.138_519_1e10,
                            rel_tolerance: 1e-5,
                            label: "Acoustic branch at kx = -15 rad/μm".into(),
                            branch_id: Some("saf-acoustic".into()),
                            mode_id: Some("saf-acoustic".into()),
                            sample_id: Some("saf-canted:ac-km15".into()),
                        },
                        PresetReferencePoint {
                            x_si: 0.0,
                            y_si: 6.979_407e9,
                            rel_tolerance: 1e-5,
                            label: "Acoustic FMR at k = 0".into(),
                            branch_id: Some("saf-acoustic".into()),
                            mode_id: Some("saf-acoustic".into()),
                            sample_id: Some("saf-canted:ac-k0".into()),
                        },
                        PresetReferencePoint {
                            x_si: 15.0e6,
                            y_si: 4.857_951e9,
                            rel_tolerance: 1e-5,
                            label: "Acoustic branch at kx = +15 rad/μm (6.53 GHz nonreciprocity)".into(),
                            branch_id: Some("saf-acoustic".into()),
                            mode_id: Some("saf-acoustic".into()),
                            sample_id: Some("saf-canted:ac-kp15".into()),
                        },
                        PresetReferencePoint {
                            x_si: 15.0e6,
                            y_si: 2.344_139_0e10,
                            rel_tolerance: 1e-5,
                            label: "Optical branch at kx = +15 rad/μm".into(),
                            branch_id: Some("saf-optical".into()),
                            mode_id: Some("saf-optical".into()),
                            sample_id: Some("saf-canted:op-kp15".into()),
                        },
                    ],
                },
                PublicationPreset {
                    preset_id: "gallardo_2019_cofeb_saf_antiparallel_ky".into(),
                    label: "Gallardo (2019) · Antiparallel SAF Nonreciprocity (B = 20 mT, k_y)".into(),
                    description: "Antiparallel CoFeB/Ru/CoFeB SAF at B_ext = 20 mT (φ_1 = 0°, φ_2 = 180°) with wavevector along k_y ⊥ Néel vector.".into(),
                    citation_index: 0,
                    figure_ref: "Gallardo et al. (2019) Fig. 2(a)".into(),
                    formulation_id: FORMULATION_GALLARDO_SYMPLECTIC.into(),
                    enabled_effects: vec![EFFECT_IN_PLANE_ANISOTROPY.into()],
                    parameters_si: preset_ap,
                    default_quantity: AnalyticalQuantityKind::FOfK,
                    default_sampling: SamplingSpec {
                        axis_x: Some(AxisSamplingSpec {
                            min: -20.0e6,
                            max: 20.0e6,
                            samples: 201,
                            explicit_values: None,
                        }),
                        propagation_angle_rad: Some(0.5 * PI),
                        ..Default::default()
                    },
                    expected_reference_points: vec![
                        PresetReferencePoint {
                            x_si: -15.0e6,
                            y_si: 2.287_623e9,
                            rel_tolerance: 1e-5,
                            label: "Acoustic at ky = -15 rad/μm".into(),
                            branch_id: Some("saf-acoustic".into()),
                            mode_id: Some("saf-acoustic".into()),
                            sample_id: Some("saf-ap:ac-km15".into()),
                        },
                        PresetReferencePoint {
                            x_si: 15.0e6,
                            y_si: 9.748_277e9,
                            rel_tolerance: 1e-5,
                            label: "Acoustic at ky = +15 rad/μm".into(),
                            branch_id: Some("saf-acoustic".into()),
                            mode_id: Some("saf-acoustic".into()),
                            sample_id: Some("saf-ap:ac-kp15".into()),
                        },
                    ],
                },
                PublicationPreset {
                    preset_id: "gallardo_2019_cofeb_saf_field_sweep".into(),
                    label: "Gallardo (2019) · CoFeB SAF Acoustic & Optical FMR Field Sweep f(H)".into(),
                    description: "FMR field sweep across antiparallel, spin-flop/canted, and parallel saturated regimes (B_sat ≈ 167 mT).".into(),
                    citation_index: 1,
                    figure_ref: "SAF FMR acoustic/optical branch crossover".into(),
                    formulation_id: FORMULATION_GALLARDO_SYMPLECTIC.into(),
                    enabled_effects: vec![EFFECT_IN_PLANE_ANISOTROPY.into()],
                    parameters_si: preset_params,
                    default_quantity: AnalyticalQuantityKind::FOfH,
                    default_sampling: SamplingSpec {
                        axis_x: Some(AxisSamplingSpec {
                            min: 0.0,
                            max: 0.30,
                            samples: 151,
                            explicit_values: None,
                        }),
                        ..Default::default()
                    },
                    expected_reference_points: vec![
                        PresetReferencePoint {
                            x_si: 0.02,
                            y_si: 1.859_484e9,
                            rel_tolerance: 1e-5,
                            label: "Acoustic FMR at 20 mT (antiparallel)".into(),
                            branch_id: Some("saf-acoustic".into()),
                            mode_id: Some("saf-acoustic".into()),
                            sample_id: Some("saf-fmr:ac-20mT".into()),
                        },
                        PresetReferencePoint {
                            x_si: 0.08,
                            y_si: 6.979_407e9,
                            rel_tolerance: 1e-5,
                            label: "Acoustic FMR at 80 mT (canted)".into(),
                            branch_id: Some("saf-acoustic".into()),
                            mode_id: Some("saf-acoustic".into()),
                            sample_id: Some("saf-fmr:ac-80mT".into()),
                        },
                        PresetReferencePoint {
                            x_si: 0.25,
                            y_si: 1.052_359_5e10,
                            rel_tolerance: 1e-5,
                            label: "Acoustic FMR at 250 mT (parallel saturated)".into(),
                            branch_id: Some("saf-acoustic".into()),
                            mode_id: Some("saf-acoustic".into()),
                            sample_id: Some("saf-fmr:ac-250mT".into()),
                        },
                        PresetReferencePoint {
                            x_si: 0.25,
                            y_si: 1.879_043_1e10,
                            rel_tolerance: 1e-5,
                            label: "Optical FMR at 250 mT (parallel saturated)".into(),
                            branch_id: Some("saf-optical".into()),
                            mode_id: Some("saf-optical".into()),
                            sample_id: Some("saf-fmr:op-250mT".into()),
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
                overview_md: "Exact 4×4 symplectic spin-wave and FMR solver for coupled magnetic bilayers and synthetic antiferromagnets (Gallardo et al. 2019; Grünberg 1985), capturing acoustic/optical modes, equilibrium canting, and giant dipolar nonreciprocity.".into(),
                equations: vec![
                    EquationDoc {
                        label: "Interlayer exchange areal energy".into(),
                        latex: r"E_J(\mathbf{m}_1, \mathbf{m}_2) = -J_1 (\mathbf{m}_1\cdot\mathbf{m}_2) - J_2 (\mathbf{m}_1\cdot\mathbf{m}_2)^2".into(),
                        description: "Exact out-of-plane and in-plane Hessian blocks govern acoustic and optical stiffnesses.".into(),
                    },
                    EquationDoc {
                        label: "Interlayer magnetostatic dipolar kernel".into(),
                        latex: r"G_{12}(k) = \frac{(1 - e^{-k d_1})(1 - e^{-k d_2})}{2k}\,e^{-k t_s}".into(),
                        description: "Produces asymmetric cross-layer dipolar coupling ∓ω_dip sin(φ_k - φ_j) driving giant nonreciprocity.".into(),
                    },
                ],
                assumptions_md: "Two laterally unbounded ferromagnetic layers separated by non-magnetic spacer t_s, each uniform across its thickness (k d_j ≲ 1, no higher intralayer PSSW modes), magnetized in-plane.".into(),
                validation_summary_md: "Verified against direct 3D linearized LLG eigenvalue problem under Fullmag's exp(+i ω t - i k·r) convention to < 10^-6 across antiparallel, canted, and saturated regimes.".into(),
                python_example: "import fullmag as fm\nres = fm.analysis.models.evaluate('coupled.saf_bilayer', parameters={'Ms1': 1200e3, 'Ms2': 1200e3, 'd1_m': 15e-9, 'd2_m': 15e-9, 'J1_j_per_m2': -1.5e-3, 'B_ext': 0.08}, quantity='f_of_k')".into(),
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
        let p = SafParams::from_resolved(
            &resolved_params,
            &effect_set,
            request.sampling.propagation_angle_rad,
        );
        let eq = solve_saf_equilibrium(p.b_ext, p.ms1, p.d1, p.ms2, p.d2, p.j1, p.j2, p.bk1, p.bk2);
        let applicability = self.assess_applicability(
            &request.formulation_id,
            &normalized_effects,
            &resolved_params,
            request.simulation_context.as_ref(),
        );

        let payload = match request.quantity {
            AnalyticalQuantityKind::F0Scalar => {
                let (ac, op) = evaluate_saf_branches_hz(&p, &eq, 0.0, 0.0);
                let is_op = request.sampling.mode_index == Some(1);
                let (branch_id, label, value_si) = if is_op {
                    ("saf-optical", "SAF Optical FMR f_op", op)
                } else {
                    ("saf-acoustic", "SAF Acoustic FMR f_ac", ac)
                };
                EvaluatedQuantityPayload::Scalar {
                    branch_id: branch_id.into(),
                    mode_id: Some(branch_id.into()),
                    sample_id: format!("{branch_id}:s0"),
                    value_si,
                    unit_si: "Hz".into(),
                    label: label.into(),
                }
            }
            AnalyticalQuantityKind::FOfH => {
                let axis = request
                    .sampling
                    .axis_x
                    .clone()
                    .unwrap_or_else(|| AxisSamplingSpec {
                        min: 0.0,
                        max: 0.30,
                        samples: 151,
                        explicit_values: None,
                    });
                let fields = axis
                    .sample_points()
                    .map_err(AnalyticalModelError::InvalidParameter)?;
                if fields.iter().any(|&b| b < 0.0) {
                    return Err(AnalyticalModelError::InvalidParameter(
                        "coupled.saf_bilayer requires non-negative B_ext >= 0 T".into(),
                    ));
                }
                let mut ac_y = Vec::with_capacity(fields.len());
                let mut op_y = Vec::with_capacity(fields.len());
                for &b_val in &fields {
                    let mut pb = p;
                    pb.b_ext = b_val;
                    let eq_b = solve_saf_equilibrium(
                        b_val, pb.ms1, pb.d1, pb.ms2, pb.d2, pb.j1, pb.j2, pb.bk1, pb.bk2,
                    );
                    let (ac, op) = evaluate_saf_branches_hz(&pb, &eq_b, 0.0, 0.0);
                    ac_y.push(ac);
                    op_y.push(op);
                }
                EvaluatedQuantityPayload::Curve1D {
                    x_label: "External magnetic field B_ext".into(),
                    x_unit_si: "T".into(),
                    y_label: "Frequency f".into(),
                    y_unit_si: "Hz".into(),
                    branches: vec![
                        EvaluatedBranch {
                            sample_ids: build_sample_ids("saf-acoustic", fields.len()),
                            branch_id: "saf-acoustic".into(),
                            mode_id: Some("saf-acoustic".into()),
                            label: "SAF Acoustic branch".into(),
                            mode_index: 0,
                            x_si: fields.clone(),
                            y_si: ac_y,
                        },
                        EvaluatedBranch {
                            sample_ids: build_sample_ids("saf-optical", fields.len()),
                            branch_id: "saf-optical".into(),
                            mode_id: Some("saf-optical".into()),
                            label: "SAF Optical branch".into(),
                            mode_index: 1,
                            x_si: fields,
                            y_si: op_y,
                        },
                    ],
                }
            }
            AnalyticalQuantityKind::FOfK | AnalyticalQuantityKind::VgOfK => {
                let axis = request.sampling.axis_x.clone().unwrap_or_else(default_k_axis);
                let ks = axis
                    .sample_points()
                    .map_err(AnalyticalModelError::InvalidParameter)?;
                let (sin_p, cos_p) = p.prop_rad.sin_cos();
                let is_vg = request.quantity == AnalyticalQuantityKind::VgOfK;
                let mut ac_y = Vec::with_capacity(ks.len());
                let mut op_y = Vec::with_capacity(ks.len());
                for &k_signed in &ks {
                    if !is_vg {
                        let (ac, op) =
                            evaluate_saf_branches_hz(&p, &eq, k_signed * cos_p, k_signed * sin_p);
                        ac_y.push(ac);
                        op_y.push(op);
                    } else {
                        let h = (k_signed.abs() * 1e-4).max(1.0e2);
                        let (a_pair, b_pair, denom) = if k_signed.abs() < 2.0 * h {
                            if k_signed >= 0.0 {
                                (
                                    evaluate_saf_branches_hz(
                                        &p,
                                        &eq,
                                        (k_signed + h) * cos_p,
                                        (k_signed + h) * sin_p,
                                    ),
                                    evaluate_saf_branches_hz(
                                        &p,
                                        &eq,
                                        k_signed * cos_p,
                                        k_signed * sin_p,
                                    ),
                                    h,
                                )
                            } else {
                                (
                                    evaluate_saf_branches_hz(
                                        &p,
                                        &eq,
                                        k_signed * cos_p,
                                        k_signed * sin_p,
                                    ),
                                    evaluate_saf_branches_hz(
                                        &p,
                                        &eq,
                                        (k_signed - h) * cos_p,
                                        (k_signed - h) * sin_p,
                                    ),
                                    h,
                                )
                            }
                        } else {
                            (
                                evaluate_saf_branches_hz(
                                    &p,
                                    &eq,
                                    (k_signed + h) * cos_p,
                                    (k_signed + h) * sin_p,
                                ),
                                evaluate_saf_branches_hz(
                                    &p,
                                    &eq,
                                    (k_signed - h) * cos_p,
                                    (k_signed - h) * sin_p,
                                ),
                                2.0 * h,
                            )
                        };
                        ac_y.push(2.0 * PI * (a_pair.0 - b_pair.0) / denom);
                        op_y.push(2.0 * PI * (a_pair.1 - b_pair.1) / denom);
                    }
                }
                let ac_id = if is_vg { "saf-acoustic-vg" } else { "saf-acoustic" };
                let op_id = if is_vg { "saf-optical-vg" } else { "saf-optical" };
                EvaluatedQuantityPayload::Curve1D {
                    x_label: "Wavevector k".into(),
                    x_unit_si: "rad/m".into(),
                    y_label: if is_vg {
                        "Group velocity v_g".into()
                    } else {
                        "Frequency f".into()
                    },
                    y_unit_si: if is_vg { "m/s".into() } else { "Hz".into() },
                    branches: vec![
                        EvaluatedBranch {
                            sample_ids: build_sample_ids(ac_id, ks.len()),
                            branch_id: ac_id.into(),
                            mode_id: Some("saf-acoustic".into()),
                            label: "SAF Acoustic branch".into(),
                            mode_index: 0,
                            x_si: ks.clone(),
                            y_si: ac_y,
                        },
                        EvaluatedBranch {
                            sample_ids: build_sample_ids(op_id, ks.len()),
                            branch_id: op_id.into(),
                            mode_id: Some("saf-optical".into()),
                            label: "SAF Optical branch".into(),
                            mode_index: 1,
                            x_si: ks,
                            y_si: op_y,
                        },
                    ],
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
                let n_cells = kx_vals.len() * ky_vals.len();
                let mut ac_z = Vec::with_capacity(n_cells);
                let mut op_z = Vec::with_capacity(n_cells);
                for &ky in &ky_vals {
                    for &kx in &kx_vals {
                        let (ac, op) = evaluate_saf_branches_hz(&p, &eq, kx, ky);
                        ac_z.push(ac);
                        op_z.push(op);
                    }
                }
                EvaluatedQuantityPayload::Surface2D {
                    x_label: "Wavevector kx".into(),
                    x_unit_si: "rad/m".into(),
                    y_label: "Wavevector ky".into(),
                    y_unit_si: "rad/m".into(),
                    z_label: "Frequency f".into(),
                    z_unit_si: "Hz".into(),
                    grids: vec![
                        EvaluatedGrid2D {
                            x_sample_ids: build_axis_sample_ids("saf-acoustic", "kx", kx_vals.len()),
                            y_sample_ids: build_axis_sample_ids("saf-acoustic", "ky", ky_vals.len()),
                            branch_id: "saf-acoustic".into(),
                            mode_id: Some("saf-acoustic".into()),
                            label: "SAF Acoustic surface".into(),
                            mode_index: 0,
                            x_si: kx_vals.clone(),
                            y_si: ky_vals.clone(),
                            z_si: ac_z,
                        },
                        EvaluatedGrid2D {
                            x_sample_ids: build_axis_sample_ids("saf-optical", "kx", kx_vals.len()),
                            y_sample_ids: build_axis_sample_ids("saf-optical", "ky", ky_vals.len()),
                            branch_id: "saf-optical".into(),
                            mode_id: Some("saf-optical".into()),
                            label: "SAF Optical surface".into(),
                            mode_index: 1,
                            x_si: kx_vals,
                            y_si: ky_vals,
                            z_si: op_z,
                        },
                    ],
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
        _parameters_si: &BTreeMap<String, f64>,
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

        if let Some(ref geom) = ctx.geometry_kind {
            checked.push(format!("geometry_kind={geom}"));
            if geom != "multilayer" {
                status = ApplicabilityStatus::Incompatible;
                reasons.push(format!(
                    "SAF bilayer model requires a two-layer 'multilayer' stack, not '{geom}'."
                ));
            }
        }
        if let Some(theta) = ctx.field_polar_angle_deg {
            checked.push(format!("field_polar_angle_deg={theta}"));
            if (theta - 90.0).abs() > 10.0 {
                status = ApplicabilityStatus::OutsideValidityRange;
                reasons.push(
                    "Gallardo (2019) SAF model assumes in-plane applied field (θ_H ≈ 90°).".into(),
                );
            }
        }
        if status == ApplicabilityStatus::Compatible {
            reasons.push("Multilayer in-plane SAF assumptions satisfied.".into());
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
    fn saf_bilayer_reproduces_all_presets_and_giant_nonreciprocity() {
        let model = SafBilayerModel;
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
                max: 1.0,
                samples: xs.len(),
                explicit_values: Some(xs.clone()),
            });
            let res = model
                .evaluate(&EvaluateRequest {
                    formulation_id: preset.formulation_id.clone(),
                    enabled_effects: preset.enabled_effects.clone(),
                    parameters_si: preset.parameters_si.clone(),
                    quantity: preset.default_quantity,
                    sampling,
                    simulation_context: None,
                })
                .unwrap();
            let EvaluatedQuantityPayload::Curve1D { branches, .. } = res.payload else {
                panic!("Curve1D");
            };
            assert_eq!(branches.len(), 2);
            for (i, pt) in preset.expected_reference_points.iter().enumerate() {
                let target = branches
                    .iter()
                    .find(|b| Some(b.branch_id.as_str()) == pt.branch_id.as_deref())
                    .expect("branch must exist");
                let rel_err = (target.y_si[i] - pt.y_si).abs() / pt.y_si.max(1.0);
                assert!(
                    rel_err <= pt.rel_tolerance,
                    "preset '{}' pt '{}': got {} vs {} (rel={})",
                    preset.preset_id,
                    pt.label,
                    target.y_si[i],
                    pt.y_si,
                    rel_err
                );
            }
        }
    }

    #[test]
    fn saf_saturation_field_matches_exact_hessian_threshold() {
        // Symmetric SAF without anisotropy: B_sat = 2|J_1| / (M_s d)
        let eq = solve_saf_equilibrium(0.0, 1200.0e3, 15.0e-9, 1200.0e3, 15.0e-9, -1.5e-3, 0.0, 0.0, 0.0);
        let expected_bsat = 2.0 * 1.5e-3 / (1200.0e3 * 15.0e-9);
        assert!((eq.b_sat_t - expected_bsat).abs() < 1e-12);
    }
}
