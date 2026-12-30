//! Arias & Mills (1999) / Lenz et al. (2006) Two-Magnon Scattering (TMS) FMR linewidth model.
//!
//! Computes frequency-swept FWHM linewidth combining intrinsic Gilbert damping,
//! inhomogeneous broadening, and two-magnon scattering:
//! `Δf(f) = Δf_0 + 2 α E_ν(f) f + Γ_TMS · arcsin(√((√(f_eff² + (f_M/2)²) - f_M/2) / (√(f_eff² + (f_M/2)²) + f_M/2)))`
//! for in-plane magnetized thin films (`in_plane_tms`), and enforces strict physical
//! suppression (`Γ_TMS ≡ 0`, fail-closed composition rejection) for out-of-plane
//! saturation (`out_of_plane_suppressed`).
//!
//! Primary references:
//! - R. Arias & D. L. Mills, "Extrinsic contributions to the ferromagnetic resonance
//!   response of ultrathin films", Phys. Rev. B 60, 7395–7409 (1999),
//!   doi:10.1103/PhysRevB.60.7395.
//! - K. Lenz, H. Wende, W. Kuch, K. Baberschke, K. Nagy, & A. Jánossy,
//!   "Two-magnon scattering and viscous Gilbert damping in ultrathin ferromagnets",
//!   Phys. Rev. B 73, 144424 (2006), doi:10.1103/PhysRevB.73.144424.

use std::collections::{BTreeMap, BTreeSet};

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

pub const TMS_MODEL_ID: &str = "damping.two_magnon_arias_mills";
pub const TMS_MODEL_VERSION: &str = "1.0.0";

pub const FORMULATION_IN_PLANE_TMS: &str = "in_plane_tms";
pub const FORMULATION_OOP_SUPPRESSED: &str = "out_of_plane_suppressed";

pub const EFFECT_TWO_MAGNON_SCATTERING: &str = "two_magnon_scattering";
pub const EFFECT_INHOMOGENEOUS_BROADENING: &str = "inhomogeneous_broadening";
pub const EFFECT_KITTEL_ELLIPTICITY: &str = "kittel_ellipticity";
pub const EFFECT_PERPENDICULAR_PMA: &str = "perpendicular_pma";

pub struct TwoMagnonAriasMillsModel;

/// Evaluates the dimensionless Arias–Mills (1999) / Lenz et al. (2006) TMS frequency kernel
/// `Φ_AM(f; f_M) ∈ [0, π/2)`.
pub fn arias_mills_tms_kernel(f_eff_hz: f64, f_m_eff_hz: f64) -> f64 {
    if f_eff_hz <= 0.0 || f_m_eff_hz <= 1e-6 {
        return 0.0;
    }
    let half_fm = 0.5 * f_m_eff_hz.abs();
    let rad = f_eff_hz.hypot(half_fm);
    let ratio = ((rad - half_fm) / (rad + half_fm).max(1e-30)).clamp(0.0, 1.0);
    ratio.sqrt().asin()
}

fn default_freq_axis() -> AxisSamplingSpec {
    AxisSamplingSpec {
        min: 1.0e9,
        max: 30.0e9,
        samples: 291,
        explicit_values: None,
    }
}

impl AnalyticalModel for TwoMagnonAriasMillsModel {
    fn manifest(&self) -> AnalyticalModelManifest {
        let mut tms_params = BTreeMap::new();
        tms_params.insert("alpha".into(), 0.006);
        tms_params.insert("delta_f0_hz".into(), 40.0e6);
        tms_params.insert("gamma_tms_hz".into(), 350.0e6);
        tms_params.insert("f_onset_hz".into(), 0.0);
        tms_params.insert("Ms".into(), 800.0e3);
        tms_params.insert("Ku_perp".into(), 0.0);
        tms_params.insert("gamma_over_2pi".into(), DEFAULT_GAMMA_OVER_2PI_HZ_PER_T);

        let oop_params = tms_params.clone();

        AnalyticalModelManifest {
            model_id: TMS_MODEL_ID.into(),
            model_version: TMS_MODEL_VERSION.into(),
            contract_version: crate::ANALYTICAL_CONTRACT_VERSION.into(),
            title: "Arias–Mills (1999) / Lenz (2006) Two-Magnon Scattering".into(),
            short_title: "Two-Magnon (Arias–Mills)".into(),
            category: AnalyticalModelCategory::DampingLinewidth,
            summary: "Extrinsic two-magnon scattering (TMS) + intrinsic Gilbert FMR linewidth Δf(f) with nonlinear arcsin saturation in in-plane thin films and strict physical suppression for out-of-plane saturation.".into(),
            formulations: vec![
                ModelFormulationDescriptor {
                    id: FORMULATION_IN_PLANE_TMS.into(),
                    label: "In-plane thin film · Gilbert + Arias–Mills TMS".into(),
                    description: "In-plane magnetized film where degenerate k > 0 backward-volume spin-wave states open the two-magnon relaxation channel.".into(),
                    equation_latex: r"\Delta f(f) = \Delta f_0 + 2\alpha E_\nu f + \Gamma_{\mathrm{TMS}}\arcsin\!\sqrt{\frac{\sqrt{f_{\mathrm{eff}}^2 + (f_M/2)^2} - f_M/2}{\sqrt{f_{\mathrm{eff}}^2 + (f_M/2)^2} + f_M/2}}".into(),
                    is_default: true,
                },
                ModelFormulationDescriptor {
                    id: FORMULATION_OOP_SUPPRESSED.into(),
                    label: "Out-of-plane saturated · TMS strictly suppressed".into(),
                    description: "Out-of-plane magnetized film (θ_M < 45°): FMR sits at the spin-wave band minimum, strictly suppressing two-magnon scattering (Γ_TMS ≡ 0).".into(),
                    equation_latex: r"\Delta f_{\mathrm{OOP}}(f) = \Delta f_0 + 2\alpha f, \qquad \Gamma_{\mathrm{TMS}} \equiv 0".into(),
                    is_default: false,
                },
            ],
            extensions: vec![
                ModelExtensionDescriptor {
                    id: EFFECT_TWO_MAGNON_SCATTERING.into(),
                    label: "Two-magnon scattering kernel Γ_TMS".into(),
                    description: "Arias–Mills / Lenz nonlinear arcsin scattering kernel (allowed only on in_plane_tms).".into(),
                    default_enabled: true,
                    parameter_ids: vec!["gamma_tms_hz".into(), "f_onset_hz".into()],
                    allowed_formulations: vec![FORMULATION_IN_PLANE_TMS.into()],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_INHOMOGENEOUS_BROADENING.into(),
                    label: "Inhomogeneous broadening Δf_0".into(),
                    description: "Adds zero-frequency extrinsic linewidth offset Δf_0 >= 0.".into(),
                    default_enabled: true,
                    parameter_ids: vec!["delta_f0_hz".into()],
                    allowed_formulations: vec![],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_KITTEL_ELLIPTICITY.into(),
                    label: "In-plane Kittel ellipticity E_ν(f)".into(),
                    description: "Applies exact Verba–Körber ellipticity E_ν(f) = √(1 + (f_M/(2f))²) to the Gilbert term (in_plane_tms only).".into(),
                    default_enabled: false,
                    parameter_ids: vec![],
                    allowed_formulations: vec![FORMULATION_IN_PLANE_TMS.into()],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_PERPENDICULAR_PMA.into(),
                    label: "Perpendicular anisotropy (PMA)".into(),
                    description: "Modifies effective magnetization μ_0 M_eff = μ_0 M_s - 2 K_u⊥ / M_s entering f_M.".into(),
                    default_enabled: false,
                    parameter_ids: vec!["Ku_perp".into()],
                    allowed_formulations: vec![FORMULATION_IN_PLANE_TMS.into()],
                },
            ],
            forbidden_combinations: vec![],
            parameters: vec![
                ParameterDescriptor {
                    id: "alpha".into(),
                    symbol: "α".into(),
                    latex: r"\alpha".into(),
                    label: "Intrinsic Gilbert damping".into(),
                    si_unit: "1".into(),
                    display_unit: "1".into(),
                    display_scale: 1.0,
                    default_value_si: 0.006,
                    min_si: Some(0.0),
                    max_si: Some(1.0),
                    required: true,
                    fittable: true,
                    group: "material".into(),
                    visible_when_effects: vec![],
                    description: "Intrinsic Gilbert damping parameter α.".into(),
                },
                ParameterDescriptor {
                    id: "delta_f0_hz".into(),
                    symbol: "Δf_0".into(),
                    latex: r"\Delta f_0".into(),
                    label: "Inhomogeneous broadening".into(),
                    si_unit: "Hz".into(),
                    display_unit: "MHz".into(),
                    display_scale: 1e-6,
                    default_value_si: 40.0e6,
                    min_si: Some(0.0),
                    max_si: Some(50.0e9),
                    required: false,
                    fittable: true,
                    group: "damping".into(),
                    visible_when_effects: vec![EFFECT_INHOMOGENEOUS_BROADENING.into()],
                    description: "Zero-frequency inhomogeneous FWHM offset Δf_0.".into(),
                },
                ParameterDescriptor {
                    id: "gamma_tms_hz".into(),
                    symbol: "Γ_TMS".into(),
                    latex: r"\Gamma_{\mathrm{TMS}}".into(),
                    label: "Two-magnon scattering amplitude".into(),
                    si_unit: "Hz".into(),
                    display_unit: "MHz".into(),
                    display_scale: 1e-6,
                    default_value_si: 350.0e6,
                    min_si: Some(0.0),
                    max_si: Some(50.0e9),
                    required: false,
                    fittable: true,
                    group: "damping".into(),
                    visible_when_effects: vec![EFFECT_TWO_MAGNON_SCATTERING.into()],
                    description: "Arias–Mills two-magnon scattering strength Γ_TMS >= 0.".into(),
                },
                ParameterDescriptor {
                    id: "f_onset_hz".into(),
                    symbol: "f_onset".into(),
                    latex: r"f_{\mathrm{onset}}".into(),
                    label: "TMS onset frequency".into(),
                    si_unit: "Hz".into(),
                    display_unit: "GHz".into(),
                    display_scale: 1e-9,
                    default_value_si: 0.0,
                    min_si: Some(0.0),
                    max_si: Some(50.0e9),
                    required: false,
                    fittable: false,
                    group: "damping".into(),
                    visible_when_effects: vec![EFFECT_TWO_MAGNON_SCATTERING.into()],
                    description: "Optional threshold frequency f_onset below which TMS kernel vanishes.".into(),
                },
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
                    description: "Saturation magnetization M_s setting f_M = (γ/2π) μ_0 M_eff.".into(),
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
                    fittable: false,
                    group: "anisotropy".into(),
                    visible_when_effects: vec![EFFECT_PERPENDICULAR_PMA.into()],
                    description: "Perpendicular anisotropy modifying M_eff.".into(),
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
            ],
            outputs: vec![AnalyticalQuantityKind::DeltaFOfF.descriptor()],
            publications: vec![
                PublicationCitation {
                    authors: "R. Arias & D. L. Mills".into(),
                    title: "Extrinsic contributions to the ferromagnetic resonance response of ultrathin films".into(),
                    journal: "Phys. Rev. B 60, 7395–7409".into(),
                    year: 1999,
                    doi: Some("10.1103/PhysRevB.60.7395".into()),
                    equations: vec!["Eq. (4.12)–(4.18)".into()],
                },
                PublicationCitation {
                    authors: "K. Lenz, H. Wende, W. Kuch, K. Baberschke, K. Nagy, & A. Jánossy".into(),
                    title: "Two-magnon scattering and viscous Gilbert damping in ultrathin ferromagnets".into(),
                    journal: "Phys. Rev. B 73, 144424".into(),
                    year: 2006,
                    doi: Some("10.1103/PhysRevB.73.144424".into()),
                    equations: vec!["Eq. (5)".into()],
                },
            ],
            presets: vec![
                PublicationPreset {
                    preset_id: "lenz_2006_in_plane_tms".into(),
                    label: "Lenz (2006) · In-Plane Ultrathin Film Two-Magnon Scattering".into(),
                    description: "In-plane film (Ms=800 kA/m, α=0.006, Δf_0=40 MHz, Γ_TMS=350 MHz) showing characteristic concave TMS roll-over versus frequency.".into(),
                    citation_index: 1,
                    figure_ref: "Lenz et al. (2006) Eq. (5) & Fig. 3".into(),
                    formulation_id: FORMULATION_IN_PLANE_TMS.into(),
                    enabled_effects: vec![
                        EFFECT_TWO_MAGNON_SCATTERING.into(),
                        EFFECT_INHOMOGENEOUS_BROADENING.into(),
                    ],
                    parameters_si: tms_params,
                    default_quantity: AnalyticalQuantityKind::DeltaFOfF,
                    default_sampling: SamplingSpec {
                        axis_x: Some(default_freq_axis()),
                        ..Default::default()
                    },
                    expected_reference_points: vec![
                        PresetReferencePoint {
                            x_si: 5.0e9,
                            y_si: 160.574_468e6,
                            rel_tolerance: 1e-6,
                            label: "f = 5 GHz (TMS onset ramp)".into(),
                            branch_id: Some("tms-in-plane".into()),
                            mode_id: Some("fmr-fundamental".into()),
                            sample_id: Some("tms-ip:5GHz".into()),
                        },
                        PresetReferencePoint {
                            x_si: 10.0e9,
                            y_si: 273.582_121e6,
                            rel_tolerance: 1e-6,
                            label: "f = 10 GHz".into(),
                            branch_id: Some("tms-in-plane".into()),
                            mode_id: Some("fmr-fundamental".into()),
                            sample_id: Some("tms-ip:10GHz".into()),
                        },
                        PresetReferencePoint {
                            x_si: 20.0e9,
                            y_si: 470.909_578e6,
                            rel_tolerance: 1e-6,
                            label: "f = 20 GHz (TMS roll-over)".into(),
                            branch_id: Some("tms-in-plane".into()),
                            mode_id: Some("fmr-fundamental".into()),
                            sample_id: Some("tms-ip:20GHz".into()),
                        },
                    ],
                },
                PublicationPreset {
                    preset_id: "arias_mills_1999_oop_suppressed".into(),
                    label: "Arias–Mills (1999) · Out-of-Plane Saturated Control (TMS Suppressed)".into(),
                    description: "Out-of-plane saturated thin film where two-magnon scattering strictly vanishes, recovering pure Gilbert Δf = Δf_0 + 2 α f.".into(),
                    citation_index: 0,
                    figure_ref: "Arias & Mills (1999) OOP suppression theorem".into(),
                    formulation_id: FORMULATION_OOP_SUPPRESSED.into(),
                    enabled_effects: vec![EFFECT_INHOMOGENEOUS_BROADENING.into()],
                    parameters_si: oop_params,
                    default_quantity: AnalyticalQuantityKind::DeltaFOfF,
                    default_sampling: SamplingSpec {
                        axis_x: Some(default_freq_axis()),
                        ..Default::default()
                    },
                    expected_reference_points: vec![
                        PresetReferencePoint {
                            x_si: 5.0e9,
                            y_si: 100.0e6,
                            rel_tolerance: 1e-12,
                            label: "f = 5 GHz -> 100 MHz (pure Gilbert)".into(),
                            branch_id: Some("tms-oop-suppressed".into()),
                            mode_id: Some("fmr-fundamental".into()),
                            sample_id: Some("tms-oop:5GHz".into()),
                        },
                        PresetReferencePoint {
                            x_si: 20.0e9,
                            y_si: 280.0e6,
                            rel_tolerance: 1e-12,
                            label: "f = 20 GHz -> 280 MHz (pure Gilbert)".into(),
                            branch_id: Some("tms-oop-suppressed".into()),
                            mode_id: Some("fmr-fundamental".into()),
                            sample_id: Some("tms-oop:20GHz".into()),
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
                overview_md: "Arias–Mills (1999) / Lenz (2006) two-magnon scattering model for in-plane FMR linewidth saturation, cleanly separating intrinsic Gilbert damping α from extrinsic defect-mediated scattering Γ_TMS.".into(),
                equations: vec![EquationDoc {
                    label: "Arias–Mills two-magnon linewidth".into(),
                    latex: r"\Delta f(f) = \Delta f_0 + 2\alpha E_\nu f + \Gamma_{\mathrm{TMS}}\,\Phi_{\mathrm{AM}}(f - f_{\mathrm{onset}}; f_{M,\mathrm{eff}})".into(),
                    description: "Φ_AM saturates monotonically toward π/2 at f ≫ f_M, creating characteristic concave curvature.".into(),
                }],
                assumptions_md: "Ultrathin in-plane magnetized film with surface/grain roughness defects providing momentum transfer k != 0; strictly forbidden for out-of-plane magnetization θ_M < 45°.".into(),
                validation_summary_md: "Verified against Lenz (2006) kernel and OOP suppression rule; bounded LM Fit separates (α, Δf_0, Γ_TMS) on synthetic concave linewidth sweeps.".into(),
                python_example: "import fullmag as fm\nres = fm.analysis.models.evaluate('damping.two_magnon_arias_mills', parameters={'alpha': 0.006, 'delta_f0_hz': 40e6, 'gamma_tms_hz': 350e6, 'Ms': 800e3}, quantity='delta_f_of_f')".into(),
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

        let alpha = resolved_params["alpha"];
        let df0 = if effect_set.contains(EFFECT_INHOMOGENEOUS_BROADENING) {
            resolved_params["delta_f0_hz"]
        } else {
            0.0
        };
        let use_tms = request.formulation_id == FORMULATION_IN_PLANE_TMS
            && effect_set.contains(EFFECT_TWO_MAGNON_SCATTERING);
        let gamma_tms = if use_tms {
            resolved_params["gamma_tms_hz"]
        } else {
            0.0
        };
        let f_onset = resolved_params["f_onset_hz"];
        let use_ellip = effect_set.contains(EFFECT_KITTEL_ELLIPTICITY);
        let ms = resolved_params["Ms"];
        let ku_perp = if effect_set.contains(EFFECT_PERPENDICULAR_PMA) {
            resolved_params["Ku_perp"]
        } else {
            0.0
        };
        let gamma = resolved_params["gamma_over_2pi"];
        let f_m_eff = (gamma * (MU0 * ms - (2.0 * ku_perp) / ms)).abs();

        let axis = request
            .sampling
            .axis_x
            .clone()
            .unwrap_or_else(default_freq_axis);
        let freqs = axis
            .sample_points()
            .map_err(AnalyticalModelError::InvalidParameter)?;
        if freqs.iter().any(|&f| f < 0.0) {
            return Err(AnalyticalModelError::InvalidParameter(
                "damping.two_magnon_arias_mills requires non-negative frequencies f >= 0 Hz".into(),
            ));
        }

        let branch_id = if request.formulation_id == FORMULATION_OOP_SUPPRESSED {
            "tms-oop-suppressed"
        } else {
            "tms-in-plane"
        };

        let y_si: Vec<f64> = freqs
            .iter()
            .map(|&f| {
                let gilbert = if use_ellip {
                    2.0 * alpha * f.hypot(0.5 * f_m_eff)
                } else {
                    2.0 * alpha * f
                };
                let tms = if use_tms {
                    gamma_tms * arias_mills_tms_kernel((f - f_onset).max(0.0), f_m_eff)
                } else {
                    0.0
                };
                df0 + gilbert + tms
            })
            .collect();

        let applicability = self.assess_applicability(
            &request.formulation_id,
            &normalized_effects,
            &resolved_params,
            request.simulation_context.as_ref(),
        );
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
            payload: EvaluatedQuantityPayload::Curve1D {
                x_label: "Frequency f".into(),
                x_unit_si: "Hz".into(),
                y_label: "FWHM linewidth Δf".into(),
                y_unit_si: "Hz".into(),
                branches: vec![EvaluatedBranch {
                    sample_ids: build_sample_ids(branch_id, freqs.len()),
                    branch_id: branch_id.into(),
                    mode_id: Some("fmr-fundamental".into()),
                    label: if request.formulation_id == FORMULATION_OOP_SUPPRESSED {
                        "Out-of-plane FMR FWHM (TMS suppressed)".into()
                    } else {
                        "Gilbert + Arias–Mills TMS FWHM".into()
                    },
                    mode_index: 0,
                    x_si: freqs,
                    y_si,
                }],
            },
            provenance,
            warnings: Vec::new(),
        })
    }

    fn assess_applicability(
        &self,
        formulation_id: &str,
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

        if let Some(theta) = ctx.field_polar_angle_deg {
            checked.push(format!("field_polar_angle_deg={theta}"));
            if formulation_id == FORMULATION_IN_PLANE_TMS && theta < 45.0 {
                status = ApplicabilityStatus::Incompatible;
                reasons.push(format!(
                    "Two-magnon scattering vanishes for out-of-plane magnetization (θ_H = {theta:.1}° < 45° from normal); switch to out_of_plane_suppressed or damping.gilbert."
                ));
            }
        }
        if status == ApplicabilityStatus::Compatible {
            reasons.push("Magnetization geometry matches Arias–Mills TMS applicability.".into());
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
    use crate::fitting::{run_model_fit, FitParameterSpec, FitRequest};

    #[test]
    fn tms_presets_oop_suppression_and_fit_separation_pass() {
        let model = TwoMagnonAriasMillsModel;
        let manifest = model.manifest();
        for preset in &manifest.presets {
            let xs: Vec<f64> = preset
                .expected_reference_points
                .iter()
                .map(|p| p.x_si)
                .collect();
            let res = model
                .evaluate(&EvaluateRequest {
                    formulation_id: preset.formulation_id.clone(),
                    enabled_effects: preset.enabled_effects.clone(),
                    parameters_si: preset.parameters_si.clone(),
                    quantity: AnalyticalQuantityKind::DeltaFOfF,
                    sampling: SamplingSpec {
                        axis_x: Some(AxisSamplingSpec {
                            min: 1.0e9,
                            max: 30.0e9,
                            samples: xs.len(),
                            explicit_values: Some(xs.clone()),
                        }),
                        ..Default::default()
                    },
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

        // Enabling two_magnon_scattering on OOP formulation must fail closed
        let err = model.evaluate(&EvaluateRequest {
            formulation_id: FORMULATION_OOP_SUPPRESSED.into(),
            enabled_effects: vec![EFFECT_TWO_MAGNON_SCATTERING.into()],
            parameters_si: BTreeMap::new(),
            quantity: AnalyticalQuantityKind::DeltaFOfF,
            sampling: SamplingSpec::default(),
            simulation_context: None,
        });
        assert!(matches!(err, Err(AnalyticalModelError::InvalidComposition(_))));

        // Joint fit recovers (alpha, delta_f0_hz, gamma_tms_hz)
        let freqs: Vec<f64> = (1..=12).map(|i| (i as f64) * 2.5e9).collect();
        let f_m = DEFAULT_GAMMA_OVER_2PI_HZ_PER_T * MU0 * 800.0e3;
        let obs_y: Vec<f64> = freqs
            .iter()
            .map(|&f| 45.0e6 + 2.0 * 0.007 * f + 280.0e6 * arias_mills_tms_kernel(f, f_m))
            .collect();
        let mut params = BTreeMap::new();
        params.insert(
            "alpha".into(),
            FitParameterSpec::Fit {
                initial_si: 0.01,
                lower_bound_si: Some(0.0),
                upper_bound_si: Some(0.5),
            },
        );
        params.insert(
            "delta_f0_hz".into(),
            FitParameterSpec::Fit {
                initial_si: 20.0e6,
                lower_bound_si: Some(0.0),
                upper_bound_si: Some(1.0e9),
            },
        );
        params.insert(
            "gamma_tms_hz".into(),
            FitParameterSpec::Fit {
                initial_si: 100.0e6,
                lower_bound_si: Some(0.0),
                upper_bound_si: Some(5.0e9),
            },
        );
        params.insert("Ms".into(), FitParameterSpec::Fixed { value_si: 800.0e3 });
        let fit = run_model_fit(
            &model,
            &FitRequest {
                formulation_id: FORMULATION_IN_PLANE_TMS.into(),
                enabled_effects: vec![
                    EFFECT_TWO_MAGNON_SCATTERING.into(),
                    EFFECT_INHOMOGENEOUS_BROADENING.into(),
                ],
                quantity: AnalyticalQuantityKind::DeltaFOfF,
                parameters: params,
                x_si: freqs,
                y_si: obs_y,
                branch_id: None,
                mode_id: None,
                sample_ids: vec![],
                sampling_hints: SamplingSpec::default(),
                max_iterations: 120,
                simulation_context: None,
            },
        )
        .expect("TMS fit");
        assert!(fit.converged);
        assert!((fit.fitted_parameters_si["alpha"] - 0.007).abs() < 1e-6);
        assert!((fit.fitted_parameters_si["delta_f0_hz"] - 45.0e6).abs() < 5e3);
        assert!((fit.fitted_parameters_si["gamma_tms_hz"] - 280.0e6).abs() < 5e3);
    }
}
