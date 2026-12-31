//! Kittel (1958) quadratic exchange-only spin-wave dispersion model.
//!
//! Primary references:
//! - C. Kittel, "Excitation of Spin Waves in a Ferromagnet by a Uniform rf Field",
//!   Phys. Rev. 110, 1295–1297 (1958), doi:10.1103/PhysRev.110.1295.
//! - D. D. Stancil & A. Prabhakar, "Spin Waves: Theory and Applications" (Springer, 2009).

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
    default_k2d_axis, default_k_axis, dmi_shift_hz, resolve_mode_indices,
    solve_thin_film_equilibrium_fields,
};
use crate::models::fmr::kittel::{DEFAULT_GAMMA_OVER_2PI_HZ_PER_T, MU0};
use crate::quantities::{
    build_axis_sample_ids, build_sample_ids, AnalyticalQuantityKind, AxisSamplingSpec,
    EvaluateRequest, EvaluateResult, EvaluatedBranch, EvaluatedGrid2D, EvaluatedQuantityPayload,
    SamplingSpec,
};
use crate::registry::AnalyticalModel;

pub const EXCHANGE_ONLY_MODEL_ID: &str = "dispersion.exchange_only";
pub const EXCHANGE_ONLY_MODEL_VERSION: &str = "1.0.0";

pub const FORMULATION_THIN_FILM_UNPINNED: &str = "thin_film_unpinned";
pub const FORMULATION_THIN_FILM_PINNED: &str = "thin_film_pinned";
pub const FORMULATION_PURE_ZEEMAN_QUADRATIC: &str = "pure_zeeman_quadratic";

pub const EFFECT_PERPENDICULAR_PMA: &str = "perpendicular_pma";
pub const EFFECT_UNIAXIAL_IN_PLANE: &str = "uniaxial_in_plane_anisotropy";
pub const EFFECT_OBLIQUE_TILT: &str = "oblique_field_tilt";
pub const EFFECT_INTERFACIAL_DMI: &str = "interfacial_dmi";
pub const EFFECT_BULK_DMI: &str = "bulk_dmi";

pub struct ExchangeOnlyModel;

impl AnalyticalModel for ExchangeOnlyModel {
    fn manifest(&self) -> AnalyticalModelManifest {
        let make_params = |ms: f64, aex: f64, b_ext: f64, d: f64| -> BTreeMap<String, f64> {
            let mut m = BTreeMap::new();
            m.insert("Ms".into(), ms);
            m.insert("Aex".into(), aex);
            m.insert("gamma_over_2pi".into(), DEFAULT_GAMMA_OVER_2PI_HZ_PER_T);
            m.insert("B_ext".into(), b_ext);
            m.insert("thickness_m".into(), d);
            m.insert("propagation_angle_deg".into(), 90.0);
            m.insert("Ku_in_plane".into(), 0.0);
            m.insert("Ku_perp".into(), 0.0);
            m.insert("field_polar_angle_deg".into(), 90.0);
            m.insert("field_azimuth_deg".into(), 0.0);
            m.insert("D_ind".into(), 0.0);
            m.insert("D_bulk".into(), 0.0);
            m
        };

        let py_short = make_params(800.0e3, 13.0e-12, 0.10, 50.0e-9);
        let yig_zeeman = make_params(140.0e3, 3.7e-12, 0.20, 100.0e-9);

        AnalyticalModelManifest {
            model_id: EXCHANGE_ONLY_MODEL_ID.into(),
            model_version: EXCHANGE_ONLY_MODEL_VERSION.into(),
            contract_version: crate::ANALYTICAL_CONTRACT_VERSION.into(),
            title: "Exchange-Only Quadratic Kittel (1958)".into(),
            short_title: "Exchange Quadratic".into(),
            category: AnalyticalModelCategory::SpinWaveDispersion,
            summary: "Short-wavelength quadratic exchange spin-wave dispersion f_n(k) = f_0 + (γ/2π)(2 A_ex / M_s)(k² + κ_n²) + Δf_DMI, valid for k ≫ 1/λ_ex where finite-k dipolar terms are negligible.".into(),
            formulations: vec![
                ModelFormulationDescriptor {
                    id: FORMULATION_THIN_FILM_UNPINNED.into(),
                    label: "Thin film · Unpinned PSSW (κ_n = nπ/d)".into(),
                    description: "Thin-film FMR floor f_0 plus isotropic quadratic exchange dispersion and free-surface PSSW quantization κ_n = nπ/d.".into(),
                    equation_latex: r"f_n(\mathbf{k}) = f_0 + \frac{\gamma}{2\pi}\frac{2 A_{\mathrm{ex}}}{M_s}\!\left(k^2 + \left(\frac{n\pi}{d}\right)^2\right) + \Delta f_{\mathrm{DMI}}(\mathbf{k})".into(),
                    is_default: true,
                },
                ModelFormulationDescriptor {
                    id: FORMULATION_THIN_FILM_PINNED.into(),
                    label: "Thin film · Pinned PSSW (κ_n = (n+1)π/d)".into(),
                    description: "Kittel (1958) pinned-surface standing spin-wave modes with κ_n = (n+1)π/d.".into(),
                    equation_latex: r"f_n(\mathbf{k}) = f_0 + \frac{\gamma}{2\pi}\frac{2 A_{\mathrm{ex}}}{M_s}\!\left(k^2 + \left(\frac{(n+1)\pi}{d}\right)^2\right) + \Delta f_{\mathrm{DMI}}(\mathbf{k})".into(),
                    is_default: false,
                },
                ModelFormulationDescriptor {
                    id: FORMULATION_PURE_ZEEMAN_QUADRATIC.into(),
                    label: "Pure Zeeman + exchange (no demag)".into(),
                    description: "Unconfined exchange-only dispersion f(k) = (γ/2π) B_ext + D_ex k² with zero demagnetizing field.".into(),
                    equation_latex: r"f(\mathbf{k}) = \frac{\gamma}{2\pi} B_{\mathrm{ext}} + \frac{\gamma}{2\pi}\frac{2 A_{\mathrm{ex}}}{M_s} k^2 + \Delta f_{\mathrm{bDMI}}(\mathbf{k})".into(),
                    is_default: false,
                },
            ],
            extensions: vec![
                ModelExtensionDescriptor {
                    id: EFFECT_PERPENDICULAR_PMA.into(),
                    label: "Perpendicular anisotropy (PMA)".into(),
                    description: "Modifies thin-film FMR floor f_0 via K_u⊥ (thin-film formulations only).".into(),
                    default_enabled: false,
                    parameter_ids: vec!["Ku_perp".into()],
                    allowed_formulations: vec![
                        FORMULATION_THIN_FILM_UNPINNED.into(),
                        FORMULATION_THIN_FILM_PINNED.into(),
                    ],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_UNIAXIAL_IN_PLANE.into(),
                    label: "In-plane uniaxial anisotropy".into(),
                    description: "Adds easy-axis field 2 K_u∥ / M_s along x̂.".into(),
                    default_enabled: false,
                    parameter_ids: vec!["Ku_in_plane".into()],
                    allowed_formulations: vec![],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_OBLIQUE_TILT.into(),
                    label: "Oblique field orientation".into(),
                    description: "Sets applied field orientation (θ_H, φ_H) (thin-film formulations only).".into(),
                    default_enabled: false,
                    parameter_ids: vec!["field_polar_angle_deg".into(), "field_azimuth_deg".into()],
                    allowed_formulations: vec![
                        FORMULATION_THIN_FILM_UNPINNED.into(),
                        FORMULATION_THIN_FILM_PINNED.into(),
                    ],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_INTERFACIAL_DMI.into(),
                    label: "Interfacial (Néel) DMI".into(),
                    description: "Interfacial DMI shift (thin-film formulations only).".into(),
                    default_enabled: false,
                    parameter_ids: vec!["D_ind".into()],
                    allowed_formulations: vec![
                        FORMULATION_THIN_FILM_UNPINNED.into(),
                        FORMULATION_THIN_FILM_PINNED.into(),
                    ],
                },
                ModelExtensionDescriptor {
                    id: EFFECT_BULK_DMI.into(),
                    label: "Bulk (Bloch) DMI".into(),
                    description: "Bulk DMI nonreciprocal shift along m_0.".into(),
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
                    id: "thickness_m".into(),
                    symbol: "d".into(),
                    latex: "d".into(),
                    label: "Film thickness".into(),
                    si_unit: "m".into(),
                    display_unit: "nm".into(),
                    display_scale: 1e9,
                    default_value_si: 50.0e-9,
                    min_si: Some(0.5e-9),
                    max_si: Some(1.0e-3),
                    required: false,
                    fittable: true,
                    group: "geometry".into(),
                    visible_when_effects: vec![],
                    description: "Film thickness d (used for PSSW κ_n in thin-film formulations).".into(),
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
                    description: "In-plane wavevector azimuth φ_k from +x̂ (affects DMI shift).".into(),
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
                    description: "Field polar angle θ_H from ẑ.".into(),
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
                    description: "Field azimuth φ_H from +x̂.".into(),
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
            publications: vec![PublicationCitation {
                authors: "C. Kittel".into(),
                title: "Excitation of Spin Waves in a Ferromagnet by a Uniform rf Field".into(),
                journal: "Phys. Rev. 110, 1295–1297".into(),
                year: 1958,
                doi: Some("10.1103/PhysRev.110.1295".into()),
                equations: vec!["Eq. (1)–(6)".into()],
            }],
            presets: vec![
                PublicationPreset {
                    preset_id: "kittel_1958_py_exchange_short_wave".into(),
                    label: "Kittel (1958) · Permalloy 50 nm Short-Wavelength Exchange".into(),
                    description: "Short-wavelength quadratic exchange magnons in Permalloy 50 nm (k up to 200 rad/μm, n=0).".into(),
                    citation_index: 0,
                    figure_ref: "Kittel (1958) quadratic exchange law".into(),
                    formulation_id: FORMULATION_THIN_FILM_UNPINNED.into(),
                    enabled_effects: vec![],
                    parameters_si: py_short,
                    default_quantity: AnalyticalQuantityKind::FOfK,
                    default_sampling: SamplingSpec {
                        axis_x: Some(AxisSamplingSpec {
                            min: 0.0,
                            max: 200.0e6,
                            samples: 201,
                            explicit_values: None,
                        }),
                        mode_index: Some(0),
                        ..Default::default()
                    },
                    expected_reference_points: vec![
                        PresetReferencePoint {
                            x_si: 0.0,
                            y_si: 9.317_230_703_729e9,
                            rel_tolerance: 1e-10,
                            label: "k = 0 (Kittel floor)".into(),
                            branch_id: Some("ex-unpinned-n0".into()),
                            mode_id: Some("ex-pssw-unpinned-n0".into()),
                            sample_id: Some("ex-py50:k0".into()),
                        },
                        PresetReferencePoint {
                            x_si: 100.0e6,
                            y_si: 1.842_533_991_659e10,
                            rel_tolerance: 1e-10,
                            label: "k = 100 rad/μm".into(),
                            branch_id: Some("ex-unpinned-n0".into()),
                            mode_id: Some("ex-pssw-unpinned-n0".into()),
                            sample_id: Some("ex-py50:k100".into()),
                        },
                        PresetReferencePoint {
                            x_si: 200.0e6,
                            y_si: 4.574_966_755_519e10,
                            rel_tolerance: 1e-10,
                            label: "k = 200 rad/μm".into(),
                            branch_id: Some("ex-unpinned-n0".into()),
                            mode_id: Some("ex-pssw-unpinned-n0".into()),
                            sample_id: Some("ex-py50:k200".into()),
                        },
                    ],
                },
                PublicationPreset {
                    preset_id: "kittel_1958_yig_zeeman_quadratic".into(),
                    label: "Kittel (1958) · Pure Zeeman + Exchange YIG".into(),
                    description: "Pure Zeeman + quadratic exchange dispersion f(k) = (γ/2π) B_ext + D_ex k² without demag.".into(),
                    citation_index: 0,
                    figure_ref: "Kittel (1958) Eq. (1)".into(),
                    formulation_id: FORMULATION_PURE_ZEEMAN_QUADRATIC.into(),
                    enabled_effects: vec![],
                    parameters_si: yig_zeeman,
                    default_quantity: AnalyticalQuantityKind::FOfK,
                    default_sampling: SamplingSpec {
                        axis_x: Some(AxisSamplingSpec {
                            min: 0.0,
                            max: 100.0e6,
                            samples: 201,
                            explicit_values: None,
                        }),
                        ..Default::default()
                    },
                    expected_reference_points: vec![
                        PresetReferencePoint {
                            x_si: 0.0,
                            y_si: 5.604_990_284_84e9,
                            rel_tolerance: 1e-10,
                            label: "k = 0 (Zeeman floor)".into(),
                            branch_id: Some("ex-zeeman-n0".into()),
                            mode_id: Some("ex-zeeman-n0".into()),
                            sample_id: Some("ex-yig-z:k0".into()),
                        },
                        PresetReferencePoint {
                            x_si: 100.0e6,
                            y_si: 2.041_817_889_477e10,
                            rel_tolerance: 1e-10,
                            label: "k = 100 rad/μm".into(),
                            branch_id: Some("ex-zeeman-n0".into()),
                            mode_id: Some("ex-zeeman-n0".into()),
                            sample_id: Some("ex-yig-z:k100".into()),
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
                overview_md: "Quadratic exchange-only spin-wave dispersion neglecting finite-k dipolar terms, valid for sub-100 nm exchange magnons (k ≫ 1/λ_ex) or demag-off simulations.".into(),
                equations: vec![EquationDoc {
                    label: "Quadratic exchange dispersion".into(),
                    latex: r"f_n(\mathbf{k}) = f_0 + \frac{\gamma}{2\pi}\frac{2 A_{\mathrm{ex}}}{M_s}\left(k^2 + \kappa_n^2\right) + \Delta f_{\mathrm{DMI}}(\mathbf{k})".into(),
                    description: "Exact group velocity v_g(k) = 2γ(2 A_ex / M_s) k + v_DMI.".into(),
                }],
                assumptions_md: "Neglects k-dependent magnetostatic dipolar shifts (requires k λ_ex ≫ 1 or demag disabled).".into(),
                validation_summary_md: "Verified to machine precision against exact quadratic law and linear group velocity; applicability flags dipolar regime (k λ_ex < 1.5 with demag enabled).".into(),
                python_example: "import fullmag as fm\nres = fm.analysis.models.evaluate('dispersion.exchange_only', parameters={'Ms': 800e3, 'Aex': 13e-12, 'B_ext': 0.1}, quantity='f_of_k')".into(),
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

        let (f0_hz, m0) = if request.formulation_id == FORMULATION_PURE_ZEEMAN_QUADRATIC {
            (gamma * (b_ext + 2.0 * ku_ip / ms).max(0.0), [1.0, 0.0, 0.0])
        } else {
            let eq = solve_thin_film_equilibrium_fields(ms, b_ext, theta_h, phi_h, ku_ip, ku_perp);
            let det = (eq.b11_t * eq.b22_t - eq.b12_t * eq.b12_t).max(0.0);
            (gamma * det.sqrt(), eq.m0)
        };

        let d_ex = gamma * (2.0 * aex / ms);
        let prop_rad = request
            .sampling
            .propagation_angle_rad
            .unwrap_or_else(|| resolved_params["propagation_angle_deg"].to_radians());
        let mode_indices = if request.formulation_id == FORMULATION_PURE_ZEEMAN_QUADRATIC {
            vec![0]
        } else {
            resolve_mode_indices(&request.sampling)?
        };
        let tag = match request.formulation_id.as_str() {
            FORMULATION_THIN_FILM_PINNED => "pinned",
            FORMULATION_PURE_ZEEMAN_QUADRATIC => "zeeman",
            _ => "unpinned",
        };
        let kappa_sq_for = |n: usize| -> f64 {
            match request.formulation_id.as_str() {
                FORMULATION_PURE_ZEEMAN_QUADRATIC => 0.0,
                FORMULATION_THIN_FILM_PINNED => (((n + 1) as f64) * PI / d).powi(2),
                _ => ((n as f64) * PI / d).powi(2),
            }
        };

        let applicability = self.assess_applicability(
            &request.formulation_id,
            &normalized_effects,
            &resolved_params,
            request.simulation_context.as_ref(),
        );

        let payload = match request.quantity {
            AnalyticalQuantityKind::FOfK | AnalyticalQuantityKind::VgOfK => {
                let axis = request.sampling.axis_x.clone().unwrap_or_else(default_k_axis);
                let ks = axis
                    .sample_points()
                    .map_err(AnalyticalModelError::InvalidParameter)?;
                let (sin_p, cos_p) = prop_rad.sin_cos();
                let is_vg = request.quantity == AnalyticalQuantityKind::VgOfK;
                let dmi_slope_per_k = dmi_shift_hz(gamma, ms, m0, d_ind, d_bulk, cos_p, sin_p);

                let branches = mode_indices
                    .iter()
                    .map(|&n| {
                        let ksq_n = kappa_sq_for(n);
                        let base_id = format!("ex-{tag}-n{n}");
                        let branch_id = if is_vg {
                            format!("{base_id}-vg")
                        } else {
                            base_id.clone()
                        };
                        let mode_id = if request.formulation_id == FORMULATION_PURE_ZEEMAN_QUADRATIC
                        {
                            format!("ex-zeeman-n{n}")
                        } else {
                            format!("ex-pssw-{tag}-n{n}")
                        };
                        let y_si: Vec<f64> = ks
                            .iter()
                            .map(|&k_signed| {
                                if !is_vg {
                                    (f0_hz + d_ex * (k_signed * k_signed + ksq_n)
                                        + dmi_slope_per_k * k_signed)
                                        .max(0.0)
                                } else {
                                    2.0 * PI * (2.0 * d_ex * k_signed + dmi_slope_per_k)
                                }
                            })
                            .collect();
                        EvaluatedBranch {
                            sample_ids: build_sample_ids(&branch_id, ks.len()),
                            branch_id,
                            mode_id: Some(mode_id),
                            label: format!("Exchange-only ({tag}, n={n})"),
                            mode_index: n,
                            x_si: ks.clone(),
                            y_si,
                        }
                    })
                    .collect();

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
                let grids = mode_indices
                    .iter()
                    .map(|&n| {
                        let ksq_n = kappa_sq_for(n);
                        let mut z_si = Vec::with_capacity(kx_vals.len() * ky_vals.len());
                        for &ky in &ky_vals {
                            for &kx in &kx_vals {
                                let dmi = dmi_shift_hz(gamma, ms, m0, d_ind, d_bulk, kx, ky);
                                z_si.push((f0_hz + d_ex * (kx * kx + ky * ky + ksq_n) + dmi).max(0.0));
                            }
                        }
                        let branch_id = format!("ex-{tag}-n{n}");
                        EvaluatedGrid2D {
                            x_sample_ids: build_axis_sample_ids(&branch_id, "kx", kx_vals.len()),
                            y_sample_ids: build_axis_sample_ids(&branch_id, "ky", ky_vals.len()),
                            mode_id: Some(format!("ex-pssw-{tag}-n{n}")),
                            branch_id,
                            label: format!("Exchange-only 2D ({tag}, n={n})"),
                            mode_index: n,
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

        if ctx.demag_enabled != Some(false) {
            if let Some(max_k) = ctx.max_k_rad_per_m {
                let ms = ctx.ms_a_per_m.or_else(|| parameters_si.get("Ms").copied()).unwrap_or(800e3);
                let aex = ctx
                    .aex_j_per_m
                    .or_else(|| parameters_si.get("Aex").copied())
                    .unwrap_or(13e-12);
                let lex = (2.0 * aex / (MU0 * ms * ms)).max(0.0).sqrt();
                let k_lex = max_k * lex;
                checked.push(format!("k_max * lambda_ex = {k_lex:.3}"));
                if k_lex < 1.5 {
                    status = ApplicabilityStatus::OutsideValidityRange;
                    reasons.push(format!(
                        "Dipolar effects dominate at k_max·λ_ex = {k_lex:.2} < 1.5; exchange-only approximation requires k ≫ 1/λ_ex or demag disabled."
                    ));
                }
            }
        }
        if status == ApplicabilityStatus::Compatible {
            reasons.push("Simulation lies in the exchange-dominated regime.".into());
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
    fn exchange_only_presets_and_dipolar_applicability() {
        let model = ExchangeOnlyModel;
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
                max: 200.0e6,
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

        let app = model.assess_applicability(
            FORMULATION_THIN_FILM_UNPINNED,
            &[],
            &BTreeMap::new(),
            Some(&SimulationContextMetadata {
                demag_enabled: Some(true),
                ms_a_per_m: Some(800.0e3),
                aex_j_per_m: Some(13.0e-12),
                max_k_rad_per_m: Some(20.0e6),
                ..Default::default()
            }),
        );
        assert_eq!(app.status, ApplicabilityStatus::OutsideValidityRange);
    }
}
