//! Herring & Kittel (1951) bulk 3D dipole-exchange spin-wave dispersion model.
//!
//! Primary references:
//! - C. Herring & C. Kittel, "On the Theory of Spin Waves in Ferromagnetic Media",
//!   Phys. Rev. 81, 869–880 (1951), doi:10.1103/PhysRev.81.869.
//! - A. G. Gurevich & G. A. Melkov, "Magnetization Oscillations and Waves" (CRC Press, 1996).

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
use crate::models::dispersion::kalinikos_slavin::{
    default_k2d_axis, default_k_axis, dmi_shift_hz, solve_thin_film_equilibrium_fields,
};
use crate::models::fmr::kittel::{DEFAULT_GAMMA_OVER_2PI_HZ_PER_T, MU0};
use crate::quantities::{
    build_axis_sample_ids, build_sample_ids, AnalyticalQuantityKind, AxisSamplingSpec,
    EvaluateRequest, EvaluateResult, EvaluatedBranch, EvaluatedGrid2D, EvaluatedQuantityPayload,
    SamplingSpec,
};
use crate::registry::AnalyticalModel;

pub const HK_MODEL_ID: &str = "dispersion.herring_kittel";
pub const HK_MODEL_VERSION: &str = "1.0.0";

pub const FORMULATION_BULK_3D: &str = "bulk_3d_unconfined";
pub const FORMULATION_THICK_FILM_LIMIT: &str = "thick_film_bulk_limit";

pub const EFFECT_UNIAXIAL_IN_PLANE: &str = "uniaxial_in_plane_anisotropy";
pub const EFFECT_OBLIQUE_TILT: &str = "oblique_field_tilt";
pub const EFFECT_INTERFACIAL_DMI: &str = "interfacial_dmi";
pub const EFFECT_BULK_DMI: &str = "bulk_dmi";

pub struct HerringKittelModel;

#[derive(Debug, Clone, Copy)]
struct HkState {
    ms: f64,
    aex: f64,
    gamma: f64,
    b_int: f64,
    m0: [f64; 3],
    d_ind: f64,
    d_bulk: f64,
}

impl HkState {
    fn eval_freq_hz(&self, kx: f64, ky: f64) -> f64 {
        let k2 = kx * kx + ky * ky;
        let f_m = self.gamma * MU0 * self.ms;
        let om = self.gamma * self.b_int.max(0.0) + self.gamma * (2.0 * self.aex / self.ms) * k2;
        let sin2_theta_k = if k2 > 1e-18 {
            let k_dot_m = kx * self.m0[0] + ky * self.m0[1];
            (1.0 - (k_dot_m * k_dot_m) / k2).clamp(0.0, 1.0)
        } else {
            // Preserve angular manifold limit as |k| -> 0 along propagation axis
            1.0
        };
        let f_bare = (om * (om + f_m * sin2_theta_k)).max(0.0).sqrt();
        let dmi = dmi_shift_hz(self.gamma, self.ms, self.m0, self.d_ind, self.d_bulk, kx, ky);
        (f_bare + dmi).max(0.0)
    }

    fn eval_freq_along_angle_hz(&self, k_signed: f64, cos_p: f64, sin_p: f64) -> f64 {
        let k2 = k_signed * k_signed;
        let f_m = self.gamma * MU0 * self.ms;
        let om = self.gamma * self.b_int.max(0.0) + self.gamma * (2.0 * self.aex / self.ms) * k2;
        let kh_dot_m = cos_p * self.m0[0] + sin_p * self.m0[1];
        let sin2_theta_k = (1.0 - kh_dot_m * kh_dot_m).clamp(0.0, 1.0);
        let f_bare = (om * (om + f_m * sin2_theta_k)).max(0.0).sqrt();
        let dmi = dmi_shift_hz(
            self.gamma,
            self.ms,
            self.m0,
            self.d_ind,
            self.d_bulk,
            k_signed * cos_p,
            k_signed * sin_p,
        );
        (f_bare + dmi).max(0.0)
    }
}

impl AnalyticalModel for HerringKittelModel {
    fn manifest(&self) -> AnalyticalModelManifest {
        let make_params = |ms: f64, aex: f64, b_ext: f64, prop_deg: f64| -> BTreeMap<String, f64> {
            let mut m = BTreeMap::new();
            m.insert("Ms".into(), ms);
            m.insert("Aex".into(), aex);
            m.insert("gamma_over_2pi".into(), DEFAULT_GAMMA_OVER_2PI_HZ_PER_T);
            m.insert("B_ext".into(), b_ext);
            m.insert("propagation_angle_deg".into(), prop_deg);
            m.insert("Ku_in_plane".into(), 0.0);
            m.insert("field_polar_angle_deg".into(), 90.0);
            m.insert("field_azimuth_deg".into(), 0.0);
            m.insert("D_ind".into(), 0.0);
            m.insert("D_bulk".into(), 0.0);
            m
        };

        let yig_perp = make_params(140.0e3, 3.7e-12, 0.10, 90.0);
        let py_par = make_params(800.0e3, 13.0e-12, 0.10, 0.0);

        AnalyticalModelManifest {
            model_id: HK_MODEL_ID.into(),
            model_version: HK_MODEL_VERSION.into(),
            contract_version: crate::ANALYTICAL_CONTRACT_VERSION.into(),
            title: "Herring–Kittel (1951) Bulk 3D Dipole–Exchange".into(),
            short_title: "Herring–Kittel".into(),
            category: AnalyticalModelCategory::SpinWaveDispersion,
            summary: "Unconfined 3D bulk dipole-exchange spin-wave manifold f(k) = √(Ω(k)[Ω(k) + f_M sin²θ_k]) + Δf_DMI, applicable to bulk ferromagnets and thick films (k d ≫ 1).".into(),
            formulations: vec![
                ModelFormulationDescriptor {
                    id: FORMULATION_BULK_3D.into(),
                    label: "Unconfined 3D bulk ferromagnet".into(),
                    description: "Infinite bulk medium with m_0 ∥ B_ext and internal field B_int = B_ext + 2 K_u∥ / M_s (no thin-film demagnetizing boundary).".into(),
                    equation_latex: r"f(\mathbf{k}) = \sqrt{\Omega(k)\left[\Omega(k) + f_M\sin^2\theta_k\right]} + \Delta f_{\mathrm{bDMI}}, \quad \Omega(k) = \frac{\gamma}{2\pi}\!\left(B_{\mathrm{int}} + \frac{2 A_{\mathrm{ex}}}{M_s} k^2\right)".into(),
                    is_default: true,
                },
                ModelFormulationDescriptor {
                    id: FORMULATION_THICK_FILM_LIMIT.into(),
                    label: "Thick-film bulk limit (k d ≫ 1)".into(),
                    description: "Uses thin-film Smit–Beljers equilibrium tilt m_0 and internal field h_φ with bulk dipolar manifold sin²θ_k = 1 - (k̂·m_0)².".into(),
                    equation_latex: r"f(\mathbf{k}) = \sqrt{\Omega(k)\left[\Omega(k) + f_M\left(1 - (\hat{\mathbf{k}}\cdot\mathbf{m}_0)^2\right)\right]} + \Delta f_{\mathrm{DMI}}".into(),
                    is_default: false,
                },
            ],
            extensions: vec![
                ModelExtensionDescriptor {
                    id: EFFECT_UNIAXIAL_IN_PLANE.into(),
                    label: "Uniaxial anisotropy".into(),
                    description: "Adds easy-axis field 2 K_u∥ / M_s along x̂.".into(),
                    default_enabled: false,
                    parameter_ids: vec!["Ku_in_plane".into()],
                    allowed_formulations: vec![],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_OBLIQUE_TILT.into(),
                    label: "Oblique field orientation".into(),
                    description: "Sets applied field orientation (θ_H, φ_H).".into(),
                    default_enabled: false,
                    parameter_ids: vec!["field_polar_angle_deg".into(), "field_azimuth_deg".into()],
                    allowed_formulations: vec![],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_INTERFACIAL_DMI.into(),
                    label: "Interfacial (Néel) DMI".into(),
                    description: "Interfacial DMI shift (allowed only on thick_film_bulk_limit, not unconfined bulk).".into(),
                    default_enabled: false,
                    parameter_ids: vec!["D_ind".into()],
                    allowed_formulations: vec![FORMULATION_THICK_FILM_LIMIT.into()],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_BULK_DMI.into(),
                    label: "Bulk (Bloch) DMI".into(),
                    description: "Nonreciprocal bulk DMI shift Δf_bDMI = +(γ/2π)(2 D_bulk / M_s)(m_0·k).".into(),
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
                    id: "Aex".into(),
                    symbol: "A_ex".into(),
                    latex: r"A_{\mathrm{ex}}".into(),
                    label: "Exchange stiffness".into(),
                    si_unit: "J/m".into(),
                    display_unit: "pJ/m".into(),
                    display_scale: 1e12,
                    default_value_si: 3.7e-12,
                    min_si: Some(0.0),
                    max_si: Some(1.0e-9),
                    required: true,
                    fittable: true,
                    group: "material".into(),
                    visible_when_effects: vec![],
                    description: "Exchange stiffness A_ex.".into(),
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
                    description: "Wavevector azimuth φ_k from +x̂ (0° = θ_k=0°, 90° = θ_k=90°).".into(),
                },
                ParameterDescriptor {
                    id: "Ku_in_plane".into(),
                    symbol: "K_u∥".into(),
                    latex: r"K_{u,\parallel}".into(),
                    label: "Uniaxial anisotropy".into(),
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
                    description: "Easy-axis anisotropy constant along x̂.".into(),
                },
                ParameterDescriptor {
                    id: "field_polar_angle_deg".into(),
                    symbol: "θ_H".into(),
                    latex: r"\theta_H".into(),
                    label: "Field polar angle from ẑ".into(),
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
                    description: "Polar angle θ_H from ẑ.".into(),
                },
                ParameterDescriptor {
                    id: "field_azimuth_deg".into(),
                    symbol: "φ_H".into(),
                    latex: r"\varphi_H".into(),
                    label: "Field azimuth".into(),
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
                    description: "Azimuthal angle φ_H from +x̂.".into(),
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
                    description: "Interfacial DMI constant.".into(),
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
            publications: vec![PublicationCitation {
                authors: "C. Herring & C. Kittel".into(),
                title: "On the Theory of Spin Waves in Ferromagnetic Media".into(),
                journal: "Phys. Rev. 81, 869–880".into(),
                year: 1951,
                doi: Some("10.1103/PhysRev.81.869".into()),
                equations: vec!["Eq. (42)".into()],
            }],
            presets: vec![
                PublicationPreset {
                    preset_id: "hk_1951_yig_bulk_perp".into(),
                    label: "Herring–Kittel (1951) · Bulk YIG (θ_k = 90° top of manifold)".into(),
                    description: "Unconfined bulk YIG (Ms=140 kA/m, Aex=3.7 pJ/m, B_ext=100 mT) propagating perpendicular to M_0.".into(),
                    citation_index: 0,
                    figure_ref: "Herring & Kittel (1951) Eq. (42)".into(),
                    formulation_id: FORMULATION_BULK_3D.into(),
                    enabled_effects: vec![],
                    parameters_si: yig_perp,
                    default_quantity: AnalyticalQuantityKind::FOfK,
                    default_sampling: SamplingSpec {
                        axis_x: Some(AxisSamplingSpec {
                            min: 0.0,
                            max: 40.0e6,
                            samples: 201,
                            explicit_values: None,
                        }),
                        propagation_angle_rad: Some(0.5 * PI),
                        ..Default::default()
                    },
                    expected_reference_points: vec![
                        PresetReferencePoint {
                            x_si: 0.0,
                            y_si: 4.655_257_306_729e9,
                            rel_tolerance: 1e-10,
                            label: "k = 0+ top of bulk band".into(),
                            branch_id: Some("hk-bulk".into()),
                            mode_id: Some("hk-bulk-manifold".into()),
                            sample_id: Some("hk-yig-perp:k0".into()),
                        },
                        PresetReferencePoint {
                            x_si: 10.0e6,
                            y_si: 4.822_239_304_815e9,
                            rel_tolerance: 1e-10,
                            label: "k = 10 rad/μm".into(),
                            branch_id: Some("hk-bulk".into()),
                            mode_id: Some("hk-bulk-manifold".into()),
                            sample_id: Some("hk-yig-perp:k10".into()),
                        },
                        PresetReferencePoint {
                            x_si: 30.0e6,
                            y_si: 6.123_272_204_486e9,
                            rel_tolerance: 1e-10,
                            label: "k = 30 rad/μm".into(),
                            branch_id: Some("hk-bulk".into()),
                            mode_id: Some("hk-bulk-manifold".into()),
                            sample_id: Some("hk-yig-perp:k30".into()),
                        },
                    ],
                },
                PublicationPreset {
                    preset_id: "hk_1951_py_bulk_parallel".into(),
                    label: "Herring–Kittel (1951) · Bulk Permalloy (θ_k = 0° bottom of manifold)".into(),
                    description: "Unconfined bulk Permalloy propagating parallel to M_0 (sin²θ_k = 0, purely parabolic Ω(k)).".into(),
                    citation_index: 0,
                    figure_ref: "Herring & Kittel (1951) Eq. (42) θ_k = 0".into(),
                    formulation_id: FORMULATION_BULK_3D.into(),
                    enabled_effects: vec![],
                    parameters_si: py_par,
                    default_quantity: AnalyticalQuantityKind::FOfK,
                    default_sampling: SamplingSpec {
                        axis_x: Some(AxisSamplingSpec {
                            min: 0.0,
                            max: 100.0e6,
                            samples: 201,
                            explicit_values: None,
                        }),
                        propagation_angle_rad: Some(0.0),
                        ..Default::default()
                    },
                    expected_reference_points: vec![
                        PresetReferencePoint {
                            x_si: 0.0,
                            y_si: 2.802_495_142_42e9,
                            rel_tolerance: 1e-10,
                            label: "k = 0+ bottom of bulk band (γ B_ext / 2π)".into(),
                            branch_id: Some("hk-bulk".into()),
                            mode_id: Some("hk-bulk-manifold".into()),
                            sample_id: Some("hk-py-par:k0".into()),
                        },
                        PresetReferencePoint {
                            x_si: 100.0e6,
                            y_si: 1.191_060_435_528e10,
                            rel_tolerance: 1e-10,
                            label: "k = 100 rad/μm".into(),
                            branch_id: Some("hk-bulk".into()),
                            mode_id: Some("hk-bulk-manifold".into()),
                            sample_id: Some("hk-py-par:k100".into()),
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
                overview_md: "Herring–Kittel (1951) unconfined 3D bulk dipole-exchange dispersion manifold without finite-thickness boundary quantization.".into(),
                equations: vec![EquationDoc {
                    label: "Herring–Kittel bulk dispersion".into(),
                    latex: r"f(\mathbf{k}) = \sqrt{\Omega(k)\left[\Omega(k) + f_M\sin^2\theta_k\right]} + \Delta f_{\mathrm{DMI}}(\mathbf{k})".into(),
                    description: "Bounds the 3D dipolar spin-wave manifold between θ_k = 0 (bottom) and θ_k = 90° (top).".into(),
                }],
                assumptions_md: "Unconfined bulk ferromagnet or thick film in the k d ≫ 1 limit; neglects thin-film surface dipolar localization and PSSW quantization.".into(),
                validation_summary_md: "Verified to machine precision against closed-form θ_k = 0 and θ_k = 90° limits; explicitly flags thin films (k d < 3) as outside validity range.".into(),
                python_example: "import fullmag as fm\nres = fm.analysis.models.evaluate('dispersion.herring_kittel', parameters={'Ms': 140e3, 'Aex': 3.7e-12, 'B_ext': 0.1}, quantity='f_of_k')".into(),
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
        let aex = resolved_params["Aex"];
        let gamma = resolved_params["gamma_over_2pi"];
        let b_ext = resolved_params["B_ext"];
        let ku_ip = if effect_set.contains(EFFECT_UNIAXIAL_IN_PLANE) {
            resolved_params["Ku_in_plane"]
        } else {
            0.0
        };
        let theta_h = if effect_set.contains(EFFECT_OBLIQUE_TILT) {
            resolved_params["field_polar_angle_deg"].to_radians()
        } else {
            0.5 * PI
        };
        let phi_h = if effect_set.contains(EFFECT_OBLIQUE_TILT) {
            resolved_params["field_azimuth_deg"].to_radians()
        } else {
            0.0
        };
        let d_ind = if effect_set.contains(EFFECT_INTERFACIAL_DMI) {
            resolved_params["D_ind"]
        } else {
            0.0
        };
        let d_bulk = if effect_set.contains(EFFECT_BULK_DMI) {
            resolved_params["D_bulk"]
        } else {
            0.0
        };

        let (m0, b_int) = if request.formulation_id == FORMULATION_THICK_FILM_LIMIT {
            let eq = solve_thin_film_equilibrium_fields(ms, b_ext, theta_h, phi_h, ku_ip, 0.0);
            (eq.m0, eq.b22_t.max(0.0))
        } else {
            let (sth, cth) = theta_h.sin_cos();
            let (sph, cph) = phi_h.sin_cos();
            ([sth * cph, sth * sph, cth], (b_ext + 2.0 * ku_ip / ms).max(0.0))
        };

        let state = HkState {
            ms,
            aex,
            gamma,
            b_int,
            m0,
            d_ind,
            d_bulk,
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

        let base_branch = if request.formulation_id == FORMULATION_THICK_FILM_LIMIT {
            "hk-thick-film"
        } else {
            "hk-bulk"
        };

        let payload = match request.quantity {
            AnalyticalQuantityKind::FOfK | AnalyticalQuantityKind::VgOfK => {
                let axis = request.sampling.axis_x.clone().unwrap_or_else(default_k_axis);
                let ks = axis
                    .sample_points()
                    .map_err(AnalyticalModelError::InvalidParameter)?;
                let (sin_p, cos_p) = prop_rad.sin_cos();
                let is_vg = request.quantity == AnalyticalQuantityKind::VgOfK;
                let y_si: Vec<f64> = ks
                    .iter()
                    .map(|&k_signed| {
                        if !is_vg {
                            state.eval_freq_along_angle_hz(k_signed, cos_p, sin_p)
                        } else {
                            let h = (k_signed.abs() * 1e-4).max(1.0e2);
                            let f_p = state.eval_freq_along_angle_hz(k_signed + h, cos_p, sin_p);
                            let f_m = state.eval_freq_along_angle_hz(k_signed - h, cos_p, sin_p);
                            2.0 * PI * (f_p - f_m) / (2.0 * h)
                        }
                    })
                    .collect();
                let branch_id = if is_vg {
                    format!("{base_branch}-vg")
                } else {
                    base_branch.to_string()
                };
                EvaluatedQuantityPayload::Curve1D {
                    x_label: "Wavevector k".into(),
                    x_unit_si: "rad/m".into(),
                    y_label: if is_vg {
                        "Group velocity v_g".into()
                    } else {
                        "Frequency f".into()
                    },
                    y_unit_si: if is_vg { "m/s".into() } else { "Hz".into() },
                    branches: vec![EvaluatedBranch {
                        sample_ids: build_sample_ids(&branch_id, ks.len()),
                        branch_id,
                        mode_id: Some("hk-bulk-manifold".into()),
                        label: "Herring–Kittel bulk spin-wave branch".into(),
                        mode_index: 0,
                        x_si: ks,
                        y_si,
                    }],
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
                let mut z_si = Vec::with_capacity(kx_vals.len() * ky_vals.len());
                for &ky in &ky_vals {
                    for &kx in &kx_vals {
                        z_si.push(state.eval_freq_hz(kx, ky));
                    }
                }
                EvaluatedQuantityPayload::Surface2D {
                    x_label: "Wavevector kx".into(),
                    x_unit_si: "rad/m".into(),
                    y_label: "Wavevector ky".into(),
                    y_unit_si: "rad/m".into(),
                    z_label: "Frequency f".into(),
                    z_unit_si: "Hz".into(),
                    grids: vec![EvaluatedGrid2D {
                        x_sample_ids: build_axis_sample_ids(base_branch, "kx", kx_vals.len()),
                        y_sample_ids: build_axis_sample_ids(base_branch, "ky", ky_vals.len()),
                        branch_id: base_branch.to_string(),
                        mode_id: Some("hk-bulk-manifold".into()),
                        label: "Herring–Kittel 2D manifold".into(),
                        mode_index: 0,
                        x_si: kx_vals,
                        y_si: ky_vals,
                        z_si,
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

        if let Some(d) = ctx.thickness_m {
            let max_k = ctx.max_k_rad_per_m.unwrap_or(10.0e6);
            let kd = max_k * d;
            checked.push(format!("k_max * d = {kd:.3}"));
            if kd < 3.0 {
                status = ApplicabilityStatus::OutsideValidityRange;
                reasons.push(format!(
                    "Thin-film confinement (k_max·d = {kd:.2} < 3) lies outside the Herring–Kittel bulk regime (k d ≫ 1); use Kalinikos–Slavin."
                ));
            }
        }
        if status == ApplicabilityStatus::Compatible {
            reasons.push("Bulk/thick-film criterion k d >= 3 satisfied.".into());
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
    fn herring_kittel_presets_and_thin_film_applicability() {
        let model = HerringKittelModel;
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
                max: 100.0e6,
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
                .unwrap();
            let EvaluatedQuantityPayload::Curve1D { branches, .. } = res.payload else {
                panic!("Curve1D");
            };
            for (i, pt) in preset.expected_reference_points.iter().enumerate() {
                let rel_err = (branches[0].y_si[i] - pt.y_si).abs() / pt.y_si.max(1.0);
                assert!(rel_err <= pt.rel_tolerance);
            }
        }

        // Thin film must be marked OutsideValidityRange
        let app = model.assess_applicability(
            FORMULATION_BULK_3D,
            &[],
            &BTreeMap::new(),
            Some(&SimulationContextMetadata {
                geometry_kind: Some("thin_film".into()),
                thickness_m: Some(20.0e-9),
                max_k_rad_per_m: Some(20.0e6),
                ..Default::default()
            }),
        );
        assert_eq!(app.status, ApplicabilityStatus::OutsideValidityRange);

        // Interfacial DMI must be rejected on unconfined bulk formulation
        let err = model.evaluate(&EvaluateRequest {
            formulation_id: FORMULATION_BULK_3D.into(),
            enabled_effects: vec![EFFECT_INTERFACIAL_DMI.into()],
            parameters_si: BTreeMap::new(),
            quantity: AnalyticalQuantityKind::FOfK,
            sampling: SamplingSpec::default(),
            simulation_context: None,
        });
        assert!(matches!(err, Err(AnalyticalModelError::InvalidComposition(_))));
    }
}
