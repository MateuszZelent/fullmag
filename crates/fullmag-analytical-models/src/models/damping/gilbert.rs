//! Gilbert (2004) / Verba et al. (2018) FMR frequency-swept linewidth model.
//!
//! Computes frequency-swept FWHM resonance linewidth `Δf(f)`:
//! - `linear_constant_ellipticity`: `Δf(f) = Δf_0 + 2 α E_ν f`
//! - `in_plane_kittel_ellipticity`: `Δf(f) = Δf_0 + 2 α √(f² + (f_{M,eff}/2)²)`
//!   incorporating exact field-dependent Kittel precession ellipticity
//!   `E_ν(f) = √(1 + (f_{M,eff}/(2f))²) >= 1`.
//!
//! Primary references:
//! - T. L. Gilbert, "A Phenomenological Theory of Damping in Ferromagnetic Materials",
//!   IEEE Trans. Magn. 40, 3443–3449 (2004), doi:10.1109/TMAG.2004.836740.
//! - R. Verba, V. Tiberkevich, & A. Slavin, "Damping of linear spin-wave modes in
//!   magnetic nanostructures: Local, nonlocal, and coordinate-dependent damping",
//!   Phys. Rev. B 98, 104408 (2018), doi:10.1103/PhysRevB.98.104408.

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

pub const GILBERT_MODEL_ID: &str = "damping.gilbert";
pub const GILBERT_MODEL_VERSION: &str = "1.0.0";

pub const FORMULATION_LINEAR_ELLIPTICITY: &str = "linear_constant_ellipticity";
pub const FORMULATION_IN_PLANE_KITTEL_ELLIPTICITY: &str = "in_plane_kittel_ellipticity";

pub const EFFECT_INHOMOGENEOUS_BROADENING: &str = "inhomogeneous_broadening";
pub const EFFECT_PERPENDICULAR_PMA: &str = "perpendicular_pma";

pub struct GilbertDampingModel;

fn default_freq_axis() -> AxisSamplingSpec {
    AxisSamplingSpec {
        min: 1.0e9,
        max: 30.0e9,
        samples: 291,
        explicit_values: None,
    }
}

impl AnalyticalModel for GilbertDampingModel {
    fn manifest(&self) -> AnalyticalModelManifest {
        let mut linear_params = BTreeMap::new();
        linear_params.insert("alpha".into(), 0.008);
        linear_params.insert("delta_f0_hz".into(), 50.0e6);
        linear_params.insert("ellipticity".into(), 1.0);
        linear_params.insert("Ms".into(), 800.0e3);
        linear_params.insert("Ku_perp".into(), 0.0);
        linear_params.insert("gamma_over_2pi".into(), DEFAULT_GAMMA_OVER_2PI_HZ_PER_T);

        let ellip_params = linear_params.clone();

        AnalyticalModelManifest {
            model_id: GILBERT_MODEL_ID.into(),
            model_version: GILBERT_MODEL_VERSION.into(),
            contract_version: crate::ANALYTICAL_CONTRACT_VERSION.into(),
            title: "Gilbert (2004) / Verba (2018) FMR Linewidth".into(),
            short_title: "Gilbert Linewidth".into(),
            category: AnalyticalModelCategory::DampingLinewidth,
            summary: "Frequency-swept FMR FWHM linewidth Δf(f) = Δf_0 + 2 α E_ν(f) f with optional inhomogeneous broadening and exact Verba–Körber in-plane Kittel ellipticity correction.".into(),
            formulations: vec![
                ModelFormulationDescriptor {
                    id: FORMULATION_LINEAR_ELLIPTICITY.into(),
                    label: "Linear Gilbert · Constant ellipticity E_ν".into(),
                    description: "Classic linear linewidth Δf(f) = Δf_0 + 2 α E_ν f (exact with E_ν = 1 for circular out-of-plane FMR).".into(),
                    equation_latex: r"\Delta f(f) = \Delta f_0 + 2\alpha E_\nu f".into(),
                    is_default: true,
                },
                ModelFormulationDescriptor {
                    id: FORMULATION_IN_PLANE_KITTEL_ELLIPTICITY.into(),
                    label: "In-plane thin film · Exact Kittel ellipticity E_ν(f)".into(),
                    description: "Analytically eliminates H via f² = f_H(f_H + f_{M,eff}), giving E_ν(f) = √(1 + (f_{M,eff}/(2f))²) and exact non-zero low-f Gilbert intercept α f_{M,eff}.".into(),
                    equation_latex: r"\Delta f(f) = \Delta f_0 + 2\alpha\sqrt{f^2 + \left(\frac{f_{M,\mathrm{eff}}}{2}\right)^2}, \qquad E_\nu(f) = \sqrt{1 + \left(\frac{f_{M,\mathrm{eff}}}{2f}\right)^2}".into(),
                    is_default: false,
                },
            ],
            extensions: vec![
                ModelExtensionDescriptor {
                    id: EFFECT_INHOMOGENEOUS_BROADENING.into(),
                    label: "Inhomogeneous broadening Δf_0".into(),
                    description: "Adds zero-frequency extrinsic linewidth offset Δf_0 >= 0.".into(),
                    default_enabled: true,
                    parameter_ids: vec!["delta_f0_hz".into()],
                    allowed_formulations: vec![],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_PERPENDICULAR_PMA.into(),
                    label: "Perpendicular anisotropy (PMA)".into(),
                    description: "Reduces μ_0 M_eff = μ_0 M_s - 2 K_u⊥ / M_s in Kittel ellipticity (in-plane Kittel ellipticity formulation only).".into(),
                    default_enabled: false,
                    parameter_ids: vec!["Ku_perp".into()],
                    allowed_formulations: vec![FORMULATION_IN_PLANE_KITTEL_ELLIPTICITY.into()],
                },
            ],
            forbidden_combinations: vec![],
            parameters: vec![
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
                    required: true,
                    fittable: true,
                    group: "material".into(),
                    visible_when_effects: vec![],
                    description: "Dimensionless intrinsic Gilbert damping constant α.".into(),
                },
                ParameterDescriptor {
                    id: "delta_f0_hz".into(),
                    symbol: "Δf_0".into(),
                    latex: r"\Delta f_0".into(),
                    label: "Inhomogeneous broadening".into(),
                    si_unit: "Hz".into(),
                    display_unit: "MHz".into(),
                    display_scale: 1e-6,
                    default_value_si: 50.0e6,
                    min_si: Some(0.0),
                    max_si: Some(50.0e9),
                    required: false,
                    fittable: true,
                    group: "damping".into(),
                    visible_when_effects: vec![EFFECT_INHOMOGENEOUS_BROADENING.into()],
                    description: "Extrinsic frequency-independent inhomogeneous FWHM linewidth Δf_0.".into(),
                },
                ParameterDescriptor {
                    id: "ellipticity".into(),
                    symbol: "E_ν".into(),
                    latex: r"E_\nu".into(),
                    label: "Precession ellipticity factor".into(),
                    si_unit: "1".into(),
                    display_unit: "1".into(),
                    display_scale: 1.0,
                    default_value_si: 1.0,
                    min_si: Some(1.0),
                    max_si: Some(100.0),
                    required: false,
                    fittable: false,
                    group: "damping".into(),
                    visible_when_effects: vec![],
                    description: "Constant Verba–Körber ellipticity factor E_ν >= 1 (used in linear formulation).".into(),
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
                    required: false,
                    fittable: false,
                    group: "material".into(),
                    visible_when_effects: vec![],
                    description: "Saturation magnetization M_s for in-plane Kittel ellipticity.".into(),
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
                    description: "Perpendicular anisotropy constant modifying M_eff.".into(),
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
                    authors: "T. L. Gilbert".into(),
                    title: "A Phenomenological Theory of Damping in Ferromagnetic Materials".into(),
                    journal: "IEEE Trans. Magn. 40, 3443–3449".into(),
                    year: 2004,
                    doi: Some("10.1109/TMAG.2004.836740".into()),
                    equations: vec!["Eq. (14)".into()],
                },
                PublicationCitation {
                    authors: "R. Verba, V. Tiberkevich, & A. Slavin".into(),
                    title: "Damping of linear spin-wave modes in magnetic nanostructures: Local, nonlocal, and coordinate-dependent damping".into(),
                    journal: "Phys. Rev. B 98, 104408".into(),
                    year: 2018,
                    doi: Some("10.1103/PhysRevB.98.104408".into()),
                    equations: vec!["Eq. (11)–(15)".into()],
                },
            ],
            presets: vec![
                PublicationPreset {
                    preset_id: "gilbert_2004_py_linear".into(),
                    label: "Gilbert (2004) · Permalloy Linear FMR Linewidth (E_ν = 1)".into(),
                    description: "Out-of-plane / circular precession Gilbert linewidth for Permalloy (α = 0.008, Δf_0 = 50 MHz).".into(),
                    citation_index: 0,
                    figure_ref: "Gilbert (2004) linear linewidth law".into(),
                    formulation_id: FORMULATION_LINEAR_ELLIPTICITY.into(),
                    enabled_effects: vec![EFFECT_INHOMOGENEOUS_BROADENING.into()],
                    parameters_si: linear_params,
                    default_quantity: AnalyticalQuantityKind::DeltaFOfF,
                    default_sampling: SamplingSpec {
                        axis_x: Some(default_freq_axis()),
                        ..Default::default()
                    },
                    expected_reference_points: vec![
                        PresetReferencePoint {
                            x_si: 5.0e9,
                            y_si: 130.0e6,
                            rel_tolerance: 1e-12,
                            label: "f = 5 GHz -> 130 MHz".into(),
                            branch_id: Some("gilbert-linear".into()),
                            mode_id: Some("fmr-fundamental".into()),
                            sample_id: Some("gilbert-lin:5GHz".into()),
                        },
                        PresetReferencePoint {
                            x_si: 20.0e9,
                            y_si: 370.0e6,
                            rel_tolerance: 1e-12,
                            label: "f = 20 GHz -> 370 MHz".into(),
                            branch_id: Some("gilbert-linear".into()),
                            mode_id: Some("fmr-fundamental".into()),
                            sample_id: Some("gilbert-lin:20GHz".into()),
                        },
                    ],
                },
                PublicationPreset {
                    preset_id: "verba_2018_py_in_plane_ellipticity".into(),
                    label: "Verba (2018) · Permalloy In-Plane Ellipticity-Corrected Linewidth".into(),
                    description: "In-plane Permalloy thin film (Ms = 800 kA/m, α = 0.008, Δf_0 = 50 MHz) with exact frequency-dependent Kittel ellipticity E_ν(f).".into(),
                    citation_index: 1,
                    figure_ref: "Verba et al. (2018) Eq. (15) ellipticity factor".into(),
                    formulation_id: FORMULATION_IN_PLANE_KITTEL_ELLIPTICITY.into(),
                    enabled_effects: vec![EFFECT_INHOMOGENEOUS_BROADENING.into()],
                    parameters_si: ellip_params,
                    default_quantity: AnalyticalQuantityKind::DeltaFOfF,
                    default_sampling: SamplingSpec {
                        axis_x: Some(default_freq_axis()),
                        ..Default::default()
                    },
                    expected_reference_points: vec![
                        PresetReferencePoint {
                            x_si: 5.0e9,
                            y_si: 289.166_609e6,
                            rel_tolerance: 1e-6,
                            label: "f = 5 GHz (strong ellipticity enhancement)".into(),
                            branch_id: Some("gilbert-kittel-ellipticity".into()),
                            mode_id: Some("fmr-fundamental".into()),
                            sample_id: Some("gilbert-ell:5GHz".into()),
                        },
                        PresetReferencePoint {
                            x_si: 20.0e9,
                            y_si: 441.408_568e6,
                            rel_tolerance: 1e-6,
                            label: "f = 20 GHz".into(),
                            branch_id: Some("gilbert-kittel-ellipticity".into()),
                            mode_id: Some("fmr-fundamental".into()),
                            sample_id: Some("gilbert-ell:20GHz".into()),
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
                overview_md: "Frequency-swept FMR FWHM linewidth Δf(f) from phenomenological Gilbert damping, including both circular-precession linear scaling and exact Verba–Körber ellipticity correction for in-plane thin films.".into(),
                equations: vec![EquationDoc {
                    label: "Ellipticity-corrected frequency-swept FWHM".into(),
                    latex: r"\Delta f(f) = \Delta f_0 + 2\alpha E_\nu(f)\,f".into(),
                    description: "Note factor 2 between FWHM Δf and half-width relaxation rate Γ/(2π) = α E_ν f.".into(),
                }],
                assumptions_md: "Small-angle linear FMR (α ≪ 1), homogeneous Gilbert damping, absence of two-magnon scattering (use damping.two_magnon_arias_mills when Δf(f) shows concave saturation).".into(),
                validation_summary_md: "Verified analytically against Gilbert (2004) and Verba (2018) ellipticity law; bounded LM Fit recovers (α, Δf_0) to < 10^-7 on noiseless synthetic sweeps.".into(),
                python_example: "import fullmag as fm\nres = fm.analysis.models.evaluate('damping.gilbert', parameters={'alpha': 0.008, 'delta_f0_hz': 50e6}, quantity='delta_f_of_f')".into(),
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
        let ellip_const = resolved_params["ellipticity"];
        let ms = resolved_params["Ms"];
        let ku_perp = if effect_set.contains(EFFECT_PERPENDICULAR_PMA) {
            resolved_params["Ku_perp"]
        } else {
            0.0
        };
        let gamma = resolved_params["gamma_over_2pi"];
        let f_m_eff = (gamma * (MU0 * ms - (2.0 * ku_perp) / ms)).max(0.0);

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
                "damping.gilbert requires non-negative frequencies f >= 0 Hz".into(),
            ));
        }

        let is_kittel = request.formulation_id == FORMULATION_IN_PLANE_KITTEL_ELLIPTICITY;
        let branch_id = if is_kittel {
            "gilbert-kittel-ellipticity"
        } else {
            "gilbert-linear"
        };
        let y_si: Vec<f64> = freqs
            .iter()
            .map(|&f| {
                if is_kittel {
                    df0 + 2.0 * alpha * f.hypot(0.5 * f_m_eff)
                } else {
                    df0 + 2.0 * alpha * ellip_const * f
                }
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
                    label: if is_kittel {
                        "Gilbert FWHM (in-plane Kittel ellipticity)".into()
                    } else {
                        "Gilbert FWHM (linear)".into()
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

        if let Some(alpha) = ctx.alpha {
            checked.push(format!("alpha={alpha}"));
            if alpha > 0.25 {
                status = ApplicabilityStatus::OutsideValidityRange;
                reasons.push(format!(
                    "Large damping α = {alpha:.3} > 0.25 violates small-damping FWHM approximation."
                ));
            }
        }
        if let Some(theta) = ctx.field_polar_angle_deg {
            checked.push(format!("field_polar_angle_deg={theta}"));
            if formulation_id == FORMULATION_IN_PLANE_KITTEL_ELLIPTICITY && (theta - 90.0).abs() > 15.0
            {
                status = ApplicabilityStatus::Approximation;
                reasons.push(
                    "In-plane Kittel ellipticity formula assumes θ_H ≈ 90°; oblique/OOP fields have lower ellipticity."
                        .into(),
                );
            }
        }
        if status == ApplicabilityStatus::Compatible {
            reasons.push("Small-damping Gilbert linewidth assumptions satisfied.".into());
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
    fn gilbert_presets_and_fit_recovery_pass() {
        let model = GilbertDampingModel;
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

        // Fit recovery of (alpha, delta_f0_hz)
        let freqs = vec![4.0e9, 8.0e9, 12.0e9, 16.0e9, 20.0e9, 24.0e9];
        let true_alpha = 0.0115;
        let true_df0 = 75.0e6;
        let obs_y: Vec<f64> = freqs
            .iter()
            .map(|&f| true_df0 + 2.0 * true_alpha * f)
            .collect();
        let mut params = BTreeMap::new();
        params.insert(
            "alpha".into(),
            FitParameterSpec::Fit {
                initial_si: 0.005,
                lower_bound_si: Some(0.0),
                upper_bound_si: Some(0.5),
            },
        );
        params.insert(
            "delta_f0_hz".into(),
            FitParameterSpec::Fit {
                initial_si: 10.0e6,
                lower_bound_si: Some(0.0),
                upper_bound_si: Some(1.0e9),
            },
        );
        let fit = run_model_fit(
            &model,
            &FitRequest {
                formulation_id: FORMULATION_LINEAR_ELLIPTICITY.into(),
                enabled_effects: vec![EFFECT_INHOMOGENEOUS_BROADENING.into()],
                quantity: AnalyticalQuantityKind::DeltaFOfF,
                parameters: params,
                x_si: freqs,
                y_si: obs_y,
                branch_id: None,
                mode_id: None,
                sample_ids: vec![],
                sampling_hints: SamplingSpec::default(),
                max_iterations: 80,
                simulation_context: None,
            },
        )
        .expect("Gilbert fit");
        assert!(fit.converged);
        assert!((fit.fitted_parameters_si["alpha"] - true_alpha).abs() < 1e-8);
        assert!((fit.fitted_parameters_si["delta_f0_hz"] - true_df0).abs() < 1.0);
    }
}
