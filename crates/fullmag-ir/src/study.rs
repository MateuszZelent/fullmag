#![allow(non_snake_case)]
#[allow(unused_imports)]
use crate::{
    BackendTarget, DiscretizationHintsIR, EigenSpectrumScopeIR, EquilibriumMechanicalStateIR,
    ExecutionPrecision, FrequencyExcitationIR, FrequencyResponseOutputIR, FrequencySweepIR,
    IntegratorChoice, KPointIR, MagnetostaticBoundaryConditionIR, MechanicsIR, ModeTrackingIR,
    RelaxationAlgorithmIR, RelaxationControlIR, RequestedFemDemagIR, ResolvedFemDemagIR,
    SampleSelectorIR, SpinWaveBoundaryConditionIR, TimeDependenceIR,
};
use serde::{de::Error as _, Deserialize, Deserializer, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RfDriveIR {
    pub current_a: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waveform: Option<TimeDependenceIR>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AntennaFieldSourceModelIR {
    Mqs2p5dAz,
    PrescribedZeemanMask,
}

fn default_antenna_field_source_model() -> AntennaFieldSourceModelIR {
    AntennaFieldSourceModelIR::Mqs2p5dAz
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AntennaFieldIR {
    #[serde(rename = "amplitude_B_T")]
    pub amplitude_b_t: f64,
    pub direction: [f64; 3],
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AntennaSpatialProfileIR {
    Uniform,
    Sinc {
        axis: [f64; 3],
        period_m: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width_m: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        center_m: Option<f64>,
        #[serde(default = "default_spatial_profile_window")]
        window: String,
    },
}

fn default_spatial_profile_window() -> String {
    "rectangular".to_string()
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FieldDriveKindIR {
    Regional,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "snake_case")]
pub enum FieldTargetIR {
    Global {},
    Object {
        object_id: String,
    },
    Region {
        object_id: String,
        region_id: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "snake_case")]
pub enum FieldEnvelopeIR {
    Uniform {},
    Sinc {
        axis: [f64; 3],
        period_m: f64,
        #[serde(default)]
        center_m: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width_m: Option<f64>,
        #[serde(default = "default_field_spatial_window")]
        window: String,
    },
}

fn default_field_spatial_window() -> String {
    "none".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "snake_case")]
pub enum FieldSpatialProfileIR {
    Uniform {},
    Sinc {
        axis: [f64; 3],
        period_m: f64,
        #[serde(default)]
        center_m: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width_m: Option<f64>,
        #[serde(default = "default_field_spatial_window")]
        window: String,
    },
    GeometryMask {
        object_id: String,
        envelope: FieldEnvelopeIR,
    },
    GaussianPlaneWave {
        center_x_m: f64,
        center_y_m: f64,
        carrier_origin_x_m: f64,
        sigma_x_m: f64,
        sigma_y_m: f64,
        wavelength_m: f64,
        carrier_phase_rad: f64,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FieldTimeOriginIR {
    StageLocal,
    Absolute,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "snake_case")]
pub enum DriveActivationIR {
    AllTimeEvolution {},
    StageIds { stage_ids: Vec<String> },
}

/// Study family carried with a resolved time-stage plan.
///
/// A resolved runner no longer has the complete [`StudyIR`] value available,
/// so the planner records this small semantic discriminator explicitly.  The
/// `Unknown` default is fail-closed for plans deserialized from older schemas.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum StudyKindIR {
    #[default]
    Unknown,
    FieldOnly,
    AntennaFieldSolve,
    TimeEvolution,
    Relaxation,
    Hysteresis,
    IvSweep,
    BiasCurrentSweep,
    RfFrequencySweep,
    Eigenmodes,
    FrequencyResponse,
    NonlinearDispersion,
    FloquetStability,
    DispersiveNep,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IvSweepModeIR {
    Voltage,
    Current,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum RfPowerSpecIR {
    Scalar(f64),
    List(Vec<f64>),
}

fn default_iv_sweep_schema_version() -> String {
    "mtj_iv_sweep_stage.v1".to_string()
}

fn default_bias_current_sweep_schema_version() -> String {
    "mtj_bias_current_sweep_stage.v1".to_string()
}

fn default_rf_frequency_sweep_schema_version() -> String {
    "mtj_rf_frequency_sweep_stage.v1".to_string()
}

fn default_iv_settle_policy() -> String {
    "damped_llg_steady_state".to_string()
}

fn default_breakdown_ratio() -> f64 {
    1.0
}

fn default_study_true() -> bool {
    true
}

fn default_transient_discard_s() -> f64 {
    5.0e-9
}

fn default_window_duration_s() -> f64 {
    10.0e-9
}

fn default_rf_power() -> RfPowerSpecIR {
    RfPowerSpecIR::Scalar(-20.0)
}

fn default_transient_cycles() -> usize {
    10
}

fn default_average_cycles() -> usize {
    10
}

impl StudyKindIR {
    pub const fn is_unknown(&self) -> bool {
        matches!(self, Self::Unknown)
    }
}

impl DriveActivationIR {
    /// Resolve activation at a concrete execution stage.
    ///
    /// `AllTimeEvolution` is intentionally limited to a TimeEvolution study;
    /// explicit `StageIds` remain valid for any study whose stage is named by
    /// the author and are subject to the study-specific waveform validation.
    pub fn is_active_for(
        &self,
        study_kind: StudyKindIR,
        active_stage_id: Option<&str>,
    ) -> bool {
        match self {
            Self::AllTimeEvolution {} => matches!(study_kind, StudyKindIR::TimeEvolution),
            Self::StageIds { stage_ids } => active_stage_id
                .is_some_and(|active| stage_ids.iter().any(|stage| stage == active)),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FieldDriveMigrationIR {
    pub migrated_from: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RegionalFieldDriveIR {
    pub id: String,
    pub name: String,
    pub kind: FieldDriveKindIR,
    #[serde(default = "default_field_drive_enabled")]
    pub enabled: bool,
    pub target: FieldTargetIR,
    #[serde(rename = "amplitude_B_T")]
    pub amplitude_b_t: f64,
    pub direction: [f64; 3],
    pub spatial_profile: FieldSpatialProfileIR,
    pub waveform: TimeDependenceIR,
    pub time_origin: FieldTimeOriginIR,
    pub activation: DriveActivationIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migration: Option<FieldDriveMigrationIR>,
}

fn default_field_drive_enabled() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AntennaIR {
    Microstrip {
        width: f64,
        thickness: f64,
        height_above_magnet: f64,
        preview_length: f64,
        #[serde(default)]
        center_x: f64,
        #[serde(default)]
        center_y: f64,
        #[serde(default = "default_current_distribution_uniform")]
        current_distribution: String,
    },
    Cpw {
        signal_width: f64,
        gap: f64,
        ground_width: f64,
        thickness: f64,
        height_above_magnet: f64,
        preview_length: f64,
        #[serde(default)]
        center_x: f64,
        #[serde(default)]
        center_y: f64,
        #[serde(default = "default_current_distribution_uniform")]
        current_distribution: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CurrentModuleIR {
    AntennaFieldSource {
        name: String,
        #[serde(default = "default_antenna_field_source_model")]
        model: AntennaFieldSourceModelIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        solver: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        antenna: Option<AntennaIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        drive: Option<RfDriveIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        air_box_factor: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        object: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field: Option<AntennaFieldIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        spatial_profile: Option<AntennaSpatialProfileIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        waveform: Option<TimeDependenceIR>,
    },
    CurrentTransport {
        name: String,
        model: CurrentTransportModelIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current_density: Option<[f64; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        solve_region: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conductivity_s_per_m: Option<f64>,
        #[serde(default)]
        coupling: crate::TransportCouplingIR,
        /// Dimensionless source multiplier evaluated at each accepted stage
        /// time.  The base prescribed density or charge boundary values stay
        /// in SI units; the runtime applies this multiplier to the source
        /// before solving transport and deriving Oersted fields.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        time_envelope: Option<crate::TimeEnvelopeIR>,
        /// Complete executable charge solve. Legacy records without this
        /// payload remain readable but fail closed for `ohmic_poisson`.
        #[serde(
            default,
            flatten,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_current_transport_definition"
        )]
        definition: Option<crate::ChargeTransportDefinitionIR>,
    },
}

fn deserialize_current_transport_definition<'de, D>(
    deserializer: D,
) -> Result<Option<crate::ChargeTransportDefinitionIR>, D::Error>
where
    D: Deserializer<'de>,
{
    let remaining = serde_json::Map::<String, serde_json::Value>::deserialize(deserializer)?;
    let has_current_source = ["conservative_current_source", "external_lead_preparation"]
        .iter()
        .any(|name| remaining.get(*name).is_some_and(|source| !source.is_null()));
    let parsed = serde_json::from_value::<crate::ChargeTransportDefinitionIR>(
        serde_json::Value::Object(remaining),
    );
    if has_current_source {
        // A malformed authored source must not disappear through flatten's
        // optional legacy-definition behavior.
        parsed.map(Some).map_err(D::Error::custom)
    } else {
        // Preserve readable legacy records without a complete charge payload.
        Ok(parsed.ok())
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CurrentTransportModelIR {
    PrescribedDensity,
    OhmicPoisson,
    MagnetoresistivePoisson,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SpinTorqueModuleIR {
    Slonczewski {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        schema_version: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<RegionRefIR>,
        #[serde(default = "default_legacy_slonczewski_formula_version")]
        formula_version: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current_density: Option<[f64; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current_source: Option<String>,
        degree: f64,
        spin_polarization: [f64; 3],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stack_normal: Option<[f64; 3]>,
        lambda_asymmetry: f64,
        #[serde(default)]
        epsilon_prime: f64,
        /// Free-layer thickness [m]. When None, engine defaults to cell_dz.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        free_layer_thickness_m: Option<f64>,
        /// Fixed-layer position: "top" or "bottom". Controls current sign.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fixed_layer_position: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        realization: Option<SlonczewskiRealizationIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        time_expression: Option<crate::TimeExpressionIR>,
    },
    ZhangLi {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        schema_version: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<RegionRefIR>,
        #[serde(default = "default_legacy_zhang_li_formula_version")]
        formula_version: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        operator_version: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current_density: Option<[f64; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current_source: Option<String>,
        degree: f64,
        #[serde(default)]
        beta: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lande_g: Option<f64>,
    },
    InterfaceCpp {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current_density: Option<[f64; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current_source: Option<String>,
        degree: f64,
        spin_polarization: [f64; 3],
        interface_normal: [f64; 3],
        lambda_asymmetry: f64,
        #[serde(default)]
        epsilon_prime: f64,
    },
    DriftDiffusion {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current_density: Option<[f64; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current_source: Option<String>,
        degree: f64,
        spin_polarization: [f64; 3],
        #[serde(default)]
        beta: f64,
        spin_diffusion_length_m: f64,
    },
    DriftDiffusionSpinTorque {
        schema_version: String,
        id: String,
        solve_id: String,
        target: RegionRefIR,
        formula_version: String,
    },
    #[serde(skip)]
    SpinOrbitTorque {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        charge_current_density_a_per_m2: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current_source: Option<String>,
        damping_like_efficiency: f64,
        #[serde(default)]
        field_like_efficiency: f64,
        spin_polarization: [f64; 3],
        ferromagnet_thickness_m: f64,
    },
    PrescribedSot {
        schema_version: String,
        id: String,
        #[serde(default)]
        target: Option<RegionRefIR>,
        #[serde(flatten)]
        formula: PrescribedSotFormulaIR,
    },
}

fn default_legacy_slonczewski_formula_version() -> String {
    "slonczewski.legacy_fullmag.v0".to_string()
}

fn default_legacy_zhang_li_formula_version() -> String {
    "zhang_li.legacy_fullmag.v0".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RegionRefIR {
    pub object_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SlonczewskiRealizationIR {
    ThinLayerHomogenized {
        realization_version: String,
    },
    InterfaceFlux {
        interface_id: String,
        realization_version: String,
    },
}

/// Versioned lower-bound tolerance for prescribed-SOT authored axes.
pub const PRESCRIBED_SOT_V1_EPSILON_AXIS: f64 = 1e-12;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TimeEnvelopePointIR {
    pub time_s: f64,
    pub value: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TimeEnvelopeInterpolationIR {
    Linear,
    Previous,
}

impl Default for TimeEnvelopeInterpolationIR {
    fn default() -> Self {
        Self::Linear
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TimeEnvelopeExtrapolationIR {
    Zero,
    Hold,
    Error,
}

impl Default for TimeEnvelopeExtrapolationIR {
    fn default() -> Self {
        Self::Error
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TimeEnvelopeIR {
    Constant {
        value: f64,
    },
    Sinusoidal {
        amplitude: f64,
        frequency_hz: f64,
        phase_rad: f64,
        offset: f64,
    },
    Pulse {
        amplitude: f64,
        t_on_s: f64,
        t_off_s: f64,
    },
    PiecewiseLinear {
        points: Vec<TimeEnvelopePointIR>,
    },
    Sinc {
        amplitude: f64,
        center_s: f64,
        bandwidth_hz: f64,
        offset: f64,
    },
    Tabulated {
        artifact_ref: String,
        #[serde(default)]
        interpolation: TimeEnvelopeInterpolationIR,
        #[serde(default)]
        extrapolation: TimeEnvelopeExtrapolationIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bandwidth_hz: Option<f64>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "formula_version", deny_unknown_fields)]
pub enum PrescribedSotFormulaIR {
    #[serde(rename = "prescribed_sot.fullmag.v1")]
    FullmagV1 {
        drive: PrescribedSotV1DriveIR,
        xi_dl: f64,
        xi_fl: f64,
        free_layer_thickness_m: f64,
    },
    #[serde(rename = "prescribed_sot.legacy_fullmag.v0")]
    LegacyFullmagV0 {
        drive: PrescribedSotLegacyDriveIR,
        raw_spin_polarization: [f64; 3],
        xi_dl: f64,
        xi_fl: f64,
        free_layer_thickness_m: f64,
        compatibility_origin: PrescribedSotCompatibilityOriginIR,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PrescribedSotV1DriveIR {
    SignedScalar {
        #[serde(rename = "current_density_Apm2")]
        current_density_apm2: f64,
        sigma_hat: [f64; 3],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        envelope: Option<TimeEnvelopeIR>,
    },
    VectorCurrentSource {
        current_source_id: String,
        drive_direction: [f64; 3],
        interface_normal: [f64; 3],
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PrescribedSotLegacyDriveIR {
    LegacyScalarMagnitude {
        #[serde(rename = "raw_charge_current_density_Apm2")]
        raw_charge_current_density_apm2: f64,
    },
    LegacyCurrentSourceNorm {
        current_source_id: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PrescribedSotCompatibilityOriginIR {
    pub source_ir_version: String,
    pub authored_kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExcitationAnalysisIR {
    pub source: String,
    pub method: String,
    pub propagation_axis: [f64; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub k_max_rad_per_m: Option<f64>,
    pub samples: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EnergyTermIR {
    Exchange,
    /// Brown thermal field configuration. The temperature is also retained on
    /// `ProblemIR` for the native plan; the optional fixed seed is scoped to
    /// the current stochastic runtime realization.
    ThermalNoise {
        temperature: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<u64>,
    },
    Demag {
        #[serde(default)]
        realization: RequestedFemDemagIR,
    },
    InterfacialDmi {
        #[serde(rename = "D")]
        d: f64,
        /// Uniform interface normal for interfacial DMI.
        ///
        /// Strict FEM planners may require this (or `interface_normal_field`)
        /// to be provided explicitly instead of relying on backend defaults.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        interface_normal: Option<[f64; 3]>,
        /// Spatially varying / curvilinear interface normal field descriptor
        /// (`surface_normal`, `vector_function`, `sampled`, or `constant` 3-vector).
        /// Mutually exclusive with `interface_normal`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        interface_normal_field: Option<crate::MaterialParameterFieldIR>,
    },
    RotatedInterfacialDmi {
        #[serde(rename = "D")]
        d: f64,
        /// Stable magnet identities; absent preserves historical global scope.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        object_ids: Option<Vec<String>>,
    },
    BulkDmi {
        #[serde(rename = "D")]
        d: f64,
    },
    Zeeman {
        #[serde(rename = "B")]
        b: [f64; 3],
    },
    /// Cell-wise static Zeeman induction map [T]. The planner validates that
    /// its cell count matches the resolved discretization.
    StaticFieldMap {
        id: String,
        #[serde(rename = "field_B_T")]
        field_b_t: Vec<[f64; 3]>,
    },
    /// Oersted field from a cylindrical conductor (STNO / MTJ pillar).
    ///
    /// The static spatial profile H_oe(x,y,z) is precomputed on the GPU
    /// for I = 1 A, then scaled by `current * time_dependence(t)` at each
    /// RHS evaluation.
    OerstedCylinder {
        /// Stable authored module identity. Historical IR may omit it, but
        /// every current authoring surface must publish it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        /// DC current amplitude [A].  Sign determines field chirality.
        current: f64,
        /// Cylinder radius [m].
        radius: f64,
        /// Centre of the cylinder cross-section [m]. Only the two in-plane
        /// components matter (the third is ignored and taken along `axis`).
        #[serde(default)]
        center: [f64; 3],
        /// Cylinder / current-flow axis (unit vector, default +z).
        #[serde(default = "default_axis_z")]
        axis: [f64; 3],
        /// Optional time-varying envelope for the current.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        time_dependence: Option<TimeDependenceIR>,
    },
    OerstedField {
        /// Stable authored module identity shared with PhysicsGraphIR.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        model: OerstedFieldModelIR,
        source: String,
        /// Optional explicit Oersted operator realization for FEM solved-current transport
        /// (`fem_vector_potential` = OE-F2 default, `direct_tetra_quadrature` = OE-F1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        realization: Option<OerstedRealization>,
    },
    /// Magnetoelastic coupling energy between a magnet and an elastic body.
    Magnetoelastic {
        /// Name of the MagnetIR.
        magnet: String,
        /// Name of the ElasticBodyIR.
        body: String,
        /// Name of the MagnetostrictionLawIR.
        law: String,
    },
    /// Stray magnetic field of an MFM probe tip (monopole + dipole) in vacuum,
    /// lowered into a spatial static external field H_ext(r) [A/m].
    DipolarTipField {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        position_m: [f64; 3],
        #[serde(default, rename = "moment_Am2", alias = "moment_am2")]
        moment_am2: [f64; 3],
        #[serde(default, rename = "monopole_Am", alias = "monopole_am")]
        monopole_am: f64,
    },
}

impl EnergyTermIR {
    pub fn is_static_field_map(&self) -> bool {
        matches!(self, Self::StaticFieldMap { .. })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OerstedFieldModelIR {
    FromCurrentSolution,
}

fn default_llb_gyromagnetic_ratio() -> f64 {
    2.211e5
}
fn default_llb_integrator() -> String {
    "heun".to_string()
}
fn default_llb_spin_s() -> f64 {
    1.5
}
fn default_llb_lambda_damp() -> f64 {
    0.02
}
fn default_llb_m_reg() -> f64 {
    1.0e-12
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DynamicsIR {
    Llg {
        gyromagnetic_ratio: f64,
        integrator: String,
        fixed_timestep: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        adaptive_timestep: Option<AdaptiveTimeStepIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field_refresh: Option<FieldRefreshPolicyIR>,
        /// Optional mechanical coupling mode.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mechanics: Option<MechanicsIR>,
    },
    Llb {
        #[serde(default = "default_llb_gyromagnetic_ratio")]
        gyromagnetic_ratio: f64,
        #[serde(default = "default_llb_integrator")]
        integrator: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fixed_timestep: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        adaptive_timestep: Option<AdaptiveTimeStepIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field_refresh: Option<FieldRefreshPolicyIR>,
        temperature_k: f64,
        #[serde(default = "default_llb_spin_s")]
        spin_s: f64,
        #[serde(default = "default_llb_lambda_damp")]
        lambda_damp: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mu_at: Option<f64>,
        #[serde(default)]
        stochastic: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thermal_seed: Option<u64>,
        #[serde(default = "default_llb_m_reg")]
        m_reg: f64,
    },
}

impl DynamicsIR {
    pub fn gyromagnetic_ratio(&self) -> f64 {
        match self {
            Self::Llg { gyromagnetic_ratio, .. } | Self::Llb { gyromagnetic_ratio, .. } => {
                *gyromagnetic_ratio
            }
        }
    }

    pub fn integrator(&self) -> &str {
        match self {
            Self::Llg { integrator, .. } | Self::Llb { integrator, .. } => integrator.as_str(),
        }
    }

    pub fn integrator_mut(&mut self) -> &mut String {
        match self {
            Self::Llg { integrator, .. } | Self::Llb { integrator, .. } => integrator,
        }
    }

    pub fn fixed_timestep(&self) -> Option<f64> {
        match self {
            Self::Llg { fixed_timestep, .. } | Self::Llb { fixed_timestep, .. } => *fixed_timestep,
        }
    }

    pub fn fixed_timestep_mut(&mut self) -> &mut Option<f64> {
        match self {
            Self::Llg { fixed_timestep, .. } | Self::Llb { fixed_timestep, .. } => fixed_timestep,
        }
    }

    pub fn adaptive_timestep(&self) -> Option<&AdaptiveTimeStepIR> {
        match self {
            Self::Llg { adaptive_timestep, .. } | Self::Llb { adaptive_timestep, .. } => {
                adaptive_timestep.as_ref()
            }
        }
    }

    pub fn adaptive_timestep_mut(&mut self) -> &mut Option<AdaptiveTimeStepIR> {
        match self {
            Self::Llg { adaptive_timestep, .. } | Self::Llb { adaptive_timestep, .. } => {
                adaptive_timestep
            }
        }
    }

    pub fn field_refresh(&self) -> Option<&FieldRefreshPolicyIR> {
        match self {
            Self::Llg { field_refresh, .. } | Self::Llb { field_refresh, .. } => {
                field_refresh.as_ref()
            }
        }
    }

    pub fn mechanics(&self) -> Option<&MechanicsIR> {
        match self {
            Self::Llg { mechanics, .. } => mechanics.as_ref(),
            Self::Llb { .. } => None,
        }
    }

    pub fn is_llb(&self) -> bool {
        matches!(self, Self::Llb { .. })
    }
}

/// Adaptive time-stepping configuration for embedded-error RK methods.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AdaptiveToleranceModeIR {
    Advanced,
    #[serde(alias = "maximum_error")]
    MaxError,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AdaptiveTimeStepIR {
    pub tolerance_mode: AdaptiveToleranceModeIR,
    pub atol: f64,
    pub rtol: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dt_initial: Option<f64>,
    pub dt_min: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dt_max: Option<f64>,
    pub safety: f64,
    pub growth_limit: f64,
    pub shrink_limit: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_spin_rotation: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub norm_tolerance: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FieldRefreshPolicyIR {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub demag_interval_s: Option<f64>,
}

impl FieldRefreshPolicyIR {
    /// Refusal shared by the planner and the native backend.
    pub const FEM_GPU_INTERVAL_ERROR: &'static str = "FEM GPU does not support demag_interval_s: the device computes the demagnetizing field at every Runge-Kutta stage, so the interval would have no effect. Remove demag_interval_s, or use demag_quality('exact') if the profile 'balanced' or 'fast' set it";
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct RelaxStopIR {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub torque_tolerance_apm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub energy_tolerance_j: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_steps: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_relaxation_time_s: Option<f64>,
}

#[derive(Deserialize)]
struct RelaxStopIRCompat {
    #[serde(default)]
    torque_tolerance_apm: Option<f64>,
    #[serde(default)]
    energy_tolerance_j: Option<f64>,
    #[serde(default)]
    max_steps: Option<u64>,
    #[serde(default)]
    max_relaxation_time_s: Option<f64>,
    #[serde(default)]
    max_pseudotime_s: Option<f64>,
    #[serde(default)]
    max_physical_time_s: Option<f64>,
}

impl<'de> Deserialize<'de> for RelaxStopIR {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let compat = RelaxStopIRCompat::deserialize(deserializer)?;
        if compat.max_relaxation_time_s.is_some()
            && (compat.max_pseudotime_s.is_some() || compat.max_physical_time_s.is_some())
        {
            return Err(D::Error::custom(
                "max_relaxation_time_s conflicts with legacy max_pseudotime_s/max_physical_time_s",
            ));
        }
        if compat.max_pseudotime_s.is_some()
            && compat.max_physical_time_s.is_some()
            && compat.max_pseudotime_s != compat.max_physical_time_s
        {
            return Err(D::Error::custom(
                "legacy max_pseudotime_s and max_physical_time_s conflict",
            ));
        }
        Ok(Self {
            torque_tolerance_apm: compat.torque_tolerance_apm,
            energy_tolerance_j: compat.energy_tolerance_j,
            max_steps: compat.max_steps,
            max_relaxation_time_s: compat
                .max_relaxation_time_s
                .or(compat.max_physical_time_s)
                .or(compat.max_pseudotime_s),
        })
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StageStopReason {
    Torque,
    Energy,
    MaxSteps,
    MaxPseudotime,
    MaxPhysicalTime,
    UserCancelled,
    BackendError,
    Gradient,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StageMetricKind {
    MaxTorqueApm,
    TotalEnergyPlateauRangeJ,
    RelaxationTimeS,
    Steps,
    NumericalStagnation,
}

impl StageMetricKind {
    pub const fn unit(self) -> &'static str {
        match self {
            Self::MaxTorqueApm => "A/m",
            Self::TotalEnergyPlateauRangeJ => "J",
            Self::RelaxationTimeS => "s",
            Self::Steps | Self::NumericalStagnation => "1",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StageCompletionIR {
    pub status: String,
    #[serde(default)]
    pub converged: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<StageStopReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metric: Option<StageMetricKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metric_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metric_value: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threshold: Option<f64>,
}

impl StageCompletionIR {
    /// A named Relax source must meet its own stopping criterion. Mapped
    /// RF also checks stationarity again with its own physical operator.
    pub fn qualifies_driven_equilibrium(&self) -> bool {
        self.status == "completed"
            && self.converged
            && matches!(
                (self.reason, self.metric),
                (Some(StageStopReason::Torque), Some(StageMetricKind::MaxTorqueApm))
                    | (Some(StageStopReason::Energy), Some(StageMetricKind::TotalEnergyPlateauRangeJ))
            )
            && matches!(
                (self.metric_value, self.threshold),
                (Some(value), Some(threshold))
                    if value.is_finite() && threshold.is_finite() && value >= 0.0 && value <= threshold
            )
    }

    pub fn metric_unit(&self) -> Option<&'static str> {
        self.metric.map(StageMetricKind::unit)
    }
}

// ── Capability matrix for backend/device/precision/integrator/demag mode ──

/// Describes what a specific FEM backend actually supports.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FemBackendCapability {
    pub backend: String,
    #[serde(default)]
    pub supported_precisions: Vec<ExecutionPrecision>,
    #[serde(default)]
    pub supported_integrators: Vec<IntegratorChoice>,
    #[serde(default)]
    pub supported_demag_realizations: Vec<ResolvedFemDemagIR>,
    #[serde(default)]
    pub supports_thermal: bool,
    #[serde(default)]
    pub supports_magnetoelastic: bool,
    #[serde(default)]
    pub supports_oersted: bool,
    #[serde(default)]
    pub supports_interfacial_dmi: bool,
    #[serde(default)]
    pub supports_bulk_dmi: bool,
    #[serde(default)]
    pub supports_cubic_anisotropy: bool,
    #[serde(default)]
    pub supports_uniaxial_anisotropy: bool,
    #[serde(default)]
    pub supports_periodic_bc: bool,
    #[serde(default)]
    pub supports_stt: bool,
    #[serde(default)]
    pub supports_sot: bool,
}

/// Authored FEM accuracy constraint carried through Scene and canonical Python.
/// The planner remains responsible for checking the resolved mesh and demag.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct FemDemagAccuracyContractIR {
    pub schema_version: String,
    pub profile: String,
    pub required_potential_order: u32,
    pub required_topology: String,
}

impl FemDemagAccuracyContractIR {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != "fullmag.fem.demag_accuracy.v1" {
            return Err("fem_demag_accuracy_contract.schema_version must be 'fullmag.fem.demag_accuracy.v1'".into());
        }
        if self.profile.trim().is_empty() {
            return Err("fem_demag_accuracy_contract.profile must be a non-empty string".into());
        }
        if self.required_potential_order != 2 {
            return Err("fem_demag_accuracy_contract.required_potential_order must be 2 for schema v1".into());
        }
        if self.required_topology != "all_tet" {
            return Err("fem_demag_accuracy_contract.required_topology must be 'all_tet' for schema v1".into());
        }
        Ok(())
    }
}

impl<'de> Deserialize<'de> for FemDemagAccuracyContractIR {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct AuthoredContract {
            schema_version: String,
            profile: String,
            required_potential_order: u32,
            required_topology: String,
        }
        let raw = AuthoredContract::deserialize(deserializer)?;
        let contract = Self {
            schema_version: raw.schema_version,
            profile: raw.profile,
            required_potential_order: raw.required_potential_order,
            required_topology: raw.required_topology,
        };
        contract.validate().map_err(serde::de::Error::custom)?;
        Ok(contract)
    }
}

#[cfg(test)]
mod fem_demag_accuracy_contract_tests {
    use super::FemDemagAccuracyContractIR;

    fn authored() -> serde_json::Value {
        serde_json::json!({
            "schema_version": "fullmag.fem.demag_accuracy.v1",
            "profile": " mumax3_sp4_v1 ",
            "required_potential_order": 2,
            "required_topology": "all_tet",
        })
    }

    #[test]
    fn authored_contract_roundtrips_without_changing_the_profile() {
        let raw = authored();
        let contract: FemDemagAccuracyContractIR = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(serde_json::to_value(contract).unwrap(), raw);
    }

    #[test]
    fn invalid_or_incomplete_authored_contracts_are_rejected() {
        for (key, value) in [
            ("schema_version", serde_json::json!("unknown")),
            ("profile", serde_json::json!("  ")),
            ("required_potential_order", serde_json::json!(1)),
            ("required_potential_order", serde_json::json!(true)),
            ("required_potential_order", serde_json::json!(2.0)),
            ("required_topology", serde_json::json!("mixed_p1")),
            ("extra", serde_json::json!(true)),
        ] {
            let mut raw = authored();
            raw[key] = value;
            assert!(serde_json::from_value::<FemDemagAccuracyContractIR>(raw).is_err(), "{key}");
        }
        for key in ["schema_version", "profile", "required_potential_order", "required_topology"] {
            let mut raw = authored();
            raw.as_object_mut().unwrap().remove(key);
            assert!(serde_json::from_value::<FemDemagAccuracyContractIR>(raw).is_err(), "{key}");
        }
    }
}

/// Policy for the linear solver used in FEM Poisson/demag/mechanics.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FemLinearSolverPolicy {
    #[serde(default = "default_linear_solver")]
    pub solver: String,
    #[serde(default = "default_preconditioner")]
    pub preconditioner: String,
    #[serde(default = "default_rtol")]
    pub rtol: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub atol: Option<f64>,
    #[serde(default = "default_max_iterations")]
    pub max_iterations: u32,
    #[serde(default)]
    pub print_level: u32,
    #[serde(default = "default_fem_gpu_strategy")]
    pub gpu_strategy: String,
    /// Combined potential and tangent Newton workspace for consistent P2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub newton_workspace_bytes: Option<u64>,
}

fn default_linear_solver() -> String {
    "CG".to_string()
}
fn default_preconditioner() -> String {
    "AMG".to_string()
}
fn default_rtol() -> f64 {
    1e-8
}
fn default_max_iterations() -> u32 {
    500
}
fn default_fem_gpu_strategy() -> String {
    "auto".to_string()
}

impl FemLinearSolverPolicy {
    pub fn resolve_newton_workspace_bytes(policy: Option<&Self>) -> Result<u64, &'static str> {
        let bytes = policy.and_then(|p| p.newton_workspace_bytes)
            .unwrap_or(FrequencyResponseSolverPolicyIR::DEFAULT_PRECONDITIONER_WORKSPACE_BYTES);
        if !(1..=(64_u64 << 30)).contains(&bytes) {
            return Err("fem.demag_solver_policy.newton_workspace_bytes must be in 1..=68719476736");
        }
        Ok(bytes)
    }
}

impl Default for FemLinearSolverPolicy {
    fn default() -> Self {
        Self {
            solver: default_linear_solver(),
            preconditioner: default_preconditioner(),
            rtol: default_rtol(),
            atol: None,
            max_iterations: default_max_iterations(),
            print_level: 0,
            gpu_strategy: default_fem_gpu_strategy(),
            newton_workspace_bytes: None,
        }
    }
}

/// Seed policy for stochastic fields (thermal noise).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SeedPolicy {
    /// Use system entropy — non-reproducible across runs.
    SystemEntropy,
    /// Use a fixed seed value — fully reproducible.
    Fixed,
}

impl Default for SeedPolicy {
    fn default() -> Self {
        Self::SystemEntropy
    }
}

/// Stochastic/thermal configuration.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ThermalSeedConfig {
    #[serde(default)]
    pub policy: SeedPolicy,
    /// Seed value; used only when policy = Fixed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
    /// Runtime-only continuation binding. The requested policy and seed remain unchanged.
    #[serde(skip)]
    pub runtime_stream: Option<ThermalStreamState>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThermalStreamState {
    pub resolved_seed: u64,
    pub next_interval: u64,
}

impl ThermalSeedConfig {
    fn matching_runtime_stream(&self) -> Option<ThermalStreamState> {
        self.runtime_stream.filter(|stream| match self.policy {
            SeedPolicy::Fixed => self.seed == Some(stream.resolved_seed),
            SeedPolicy::SystemEntropy => true,
        })
    }

    pub fn resolved_seed(&self) -> Option<u64> {
        self.matching_runtime_stream().map(|stream| stream.resolved_seed).or(match self.policy {
            SeedPolicy::Fixed => self.seed,
            SeedPolicy::SystemEntropy => None,
        })
    }

    pub fn has_invalid_fixed_seed(&self) -> bool {
        self.policy == SeedPolicy::Fixed && !self.seed.is_some_and(|seed| seed != 0)
    }

    pub fn interval_offset(&self) -> u64 {
        self.matching_runtime_stream().map_or(0, |stream| stream.next_interval)
    }
}

impl Default for ThermalSeedConfig {
    fn default() -> Self {
        Self {
            policy: SeedPolicy::SystemEntropy,
            seed: None,
            runtime_stream: None,
        }
    }
}

/// Oersted realization variant used by backend plans and provenance.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OerstedRealization {
    InfiniteCylinder,
    BiotSavartMidpoint,
    FemVectorPotential,
    DirectTetraQuadrature,
}

impl Default for OerstedRealization {
    fn default() -> Self {
        Self::InfiniteCylinder
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SamplingIR {
    pub outputs: Vec<OutputIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table_autosave: Option<TableAutosaveIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_autosave: Option<StageAutosaveIR>,
}

pub const AUTO_SINC_NYQUIST_GUARD_FACTOR: f64 = 1.3;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SamplingPeriodPolicyIR {
    AutoSincCutoff {
        #[serde(default = "default_auto_sinc_nyquist_guard_factor")]
        nyquist_guard_factor: f64,
    },
}

fn default_auto_sinc_nyquist_guard_factor() -> f64 {
    AUTO_SINC_NYQUIST_GUARD_FACTOR
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TableAutosaveIR {
    #[serde(default = "default_table_autosave_kind")]
    pub kind: String,
    #[serde(default = "default_table_id")]
    pub table_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_period_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_period_policy: Option<SamplingPeriodPolicyIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_sample_period_s: Option<f64>,
    /// Positive count of accepted solver states between table rows. Mutually
    /// exclusive with simulation-time cadence fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every_steps: Option<u64>,
    pub quantities: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expressions: Vec<String>,
}

impl TableAutosaveIR {
    pub fn explicit_sample_period_s(&self) -> Option<f64> {
        if self.sample_period_policy.is_none()
            && self.resolved_sample_period_s.is_none()
            && self.every_steps.is_none()
        {
            self.sample_period_s
        } else {
            None
        }
    }

    pub fn accepted_step_cadence(&self) -> Option<u64> {
        if self.sample_period_s.is_none()
            && self.sample_period_policy.is_none()
            && self.resolved_sample_period_s.is_none()
        {
            self.every_steps
        } else {
            None
        }
    }

    pub fn requests_auto_sinc_cutoff(&self) -> bool {
        matches!(
            self.sample_period_policy,
            Some(SamplingPeriodPolicyIR::AutoSincCutoff { .. })
        )
    }

    pub fn set_resolved_sample_period_s(&mut self, period_s: f64) {
        self.resolved_sample_period_s = Some(period_s);
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AutosaveLayoutIR {
    Continuous,
    Separate,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AutosaveFormatIR {
    Zarr,
    Hdf5,
    Txt,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FieldAutosaveIR {
    #[serde(default = "default_field_autosave_kind")]
    pub kind: String,
    pub quantity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every_seconds: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_period_policy: Option<SamplingPeriodPolicyIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every_steps: Option<u64>,
}

impl FieldAutosaveIR {
    pub fn accepted_step_cadence(&self) -> Option<u64> {
        if self.every_seconds.is_none() && self.sample_period_policy.is_none() {
            self.every_steps
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct StageAutosaveIR {
    #[serde(default = "default_stage_autosave_kind")]
    pub kind: String,
    pub target: String,
    pub layout: AutosaveLayoutIR,
    pub format: AutosaveFormatIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<TableAutosaveIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<FieldAutosaveIR>,
}

impl StageAutosaveIR {
    pub fn validate_for_study(&self, study: &StudyIR) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        if self.kind != "stage_autosave" {
            errors.push("sampling.stage_autosave.kind must be 'stage_autosave'".to_string());
        }
        if !is_safe_autosave_target(&self.target) {
            errors.push(
                "sampling.stage_autosave.target must start with an alphanumeric character and contain only letters, digits, '.', '_', or '-'"
                    .to_string(),
            );
        }
        if self.table.is_none() && self.fields.is_empty() {
            errors.push("sampling.stage_autosave requires a table or field policy".to_string());
        }
        if self.format == AutosaveFormatIR::Txt && !self.fields.is_empty() {
            errors
                .push("sampling.stage_autosave txt format supports scalar tables only".to_string());
        }
        let is_relaxation = matches!(study, StudyIR::Relaxation { .. });
        if let Some(table) = &self.table {
            validate_stage_table_autosave(table, is_relaxation, &mut errors);
        }
        let mut quantities = std::collections::BTreeSet::new();
        for field in &self.fields {
            if field.kind != "field_autosave" {
                errors.push(
                    "sampling.stage_autosave.fields.kind must be 'field_autosave'".to_string(),
                );
            }
            if field.quantity.trim().is_empty() {
                errors.push("sampling.stage_autosave field quantity must not be empty".to_string());
            } else if !quantities.insert(field.quantity.as_str()) {
                errors.push(format!(
                    "sampling.stage_autosave contains duplicate field quantity '{}'",
                    field.quantity
                ));
            }
            match (
                field.every_seconds,
                field.sample_period_policy.as_ref(),
                field.every_steps,
            ) {
                (Some(period), None, None) if period.is_finite() && period > 0.0 => {}
                (None, Some(_), None) => {}
                (None, None, Some(steps)) if steps > 0 => {}
                _ => errors.push(format!(
                    "sampling.stage_autosave field '{}' requires exactly one finite positive time cadence or accepted-step cadence",
                    field.quantity
                )),
            }
            if is_relaxation && field.accepted_step_cadence().is_none() {
                errors.push(format!(
                    "relaxation field autosave '{}' must use every_steps",
                    field.quantity
                ));
            }
            if !is_relaxation && field.accepted_step_cadence().is_some() {
                errors.push(format!(
                    "field autosave '{}' every_steps is only valid for relaxation studies",
                    field.quantity
                ));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

fn validate_stage_table_autosave(
    table: &TableAutosaveIR,
    is_relaxation: bool,
    errors: &mut Vec<String>,
) {
    if table.quantities.is_empty() {
        errors.push("sampling.stage_autosave.table.quantities must not be empty".to_string());
    }
    let mut quantities = std::collections::BTreeSet::new();
    for quantity in &table.quantities {
        if quantity.trim().is_empty() {
            errors.push(
                "sampling.stage_autosave.table.quantities must not contain empty ids".to_string(),
            );
        } else if !quantities.insert(quantity.as_str()) {
            errors.push(format!(
                "sampling.stage_autosave.table contains duplicate quantity '{}'",
                quantity
            ));
        }
    }
    for expression in &table.expressions {
        if expression.trim().is_empty() {
            errors.push(
                "sampling.stage_autosave.table.expressions must not contain empty expressions"
                    .to_string(),
            );
        }
    }
    if is_relaxation && table.accepted_step_cadence().is_none() {
        errors.push("relaxation stage autosave table must use every_steps".to_string());
    }
    if !is_relaxation && table.accepted_step_cadence().is_some() {
        errors.push(
            "stage autosave table every_steps is only valid for relaxation studies".to_string(),
        );
    }
}

fn is_safe_autosave_target(target: &str) -> bool {
    let mut chars = target.chars();
    matches!(chars.next(), Some(first) if first.is_ascii_alphanumeric())
        && chars.all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-')
        })
}

fn default_field_autosave_kind() -> String {
    "field_autosave".to_string()
}

fn default_stage_autosave_kind() -> String {
    "stage_autosave".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn driven_frc_round_trips_without_conservative_constraints() {
        let authored = serde_json::json!({
            "method": "hbm_s2",
            "regime": "driven_frc",
            "harmonics": 3,
            "output_phase_count": 24,
            "llg_residual_rtol": 1.0e-8,
            "driven_response": {
                "frequency_start_hz": 4.0e9,
                "frequency_stop_hz": 3.0e9,
                "excitation_field_a_per_m": [500.0, 0.0, 0.0],
                "excitation_quadrature_field_a_per_m": [0.0, 500.0, 0.0]
            }
        });
        let mut orbit: NonlinearOrbitParametersIR = serde_json::from_value(authored).unwrap();
        assert_eq!(orbit.validate(), Ok(()));
        let canonical = serde_json::to_value(&orbit).unwrap();
        assert!(canonical.get("seed_angle_rad").is_none());
        assert!(canonical.get("frequency_seed_rad_s").is_none());
        assert!(canonical.get("action_target_j_s").is_none());
        assert_eq!(serde_json::from_value::<NonlinearOrbitParametersIR>(canonical).unwrap(), orbit);
        orbit.action_target_j_s = Some(1.0e-25);
        assert!(orbit.validate().unwrap_err().iter().any(|e| e.contains("action target")));
        orbit.action_target_j_s = None;
        let drive = orbit.driven_response.as_mut().unwrap();
        drive.excitation_field_a_per_m = [0.0; 3];
        drive.excitation_quadrature_field_a_per_m = [0.0; 3];
        drive.continuation.min_arc_step = 0.1;
        drive.frequency_start_hz = 3_000_000_000.000_002;
        drive.frequency_stop_hz = 3_000_000_000.000_002_4;
        let errors = orbit.validate().unwrap_err();
        assert!(errors.iter().any(|e| e.contains("frequencies in rad/s")));
        assert!(errors.iter().any(|e| e.contains("nonzero RF field")));
        assert!(errors.iter().any(|e| e.contains("min_arc_step")));
    }

    #[test]
    fn auto_oscillator_round_trips_single_point_and_palc_branch() {
        let single = serde_json::json!({
            "method": "hbm_s2",
            "regime": "auto_oscillator",
            "seed_angle_rad": 0.25,
            "frequency_seed_rad_s": 1.2e9,
            "harmonics": 3,
            "output_phase_count": 16,
            "llg_residual_rtol": 1.0e-8,
            "auto_oscillator": {
                "current_density_a_per_m2": -2.0e11
            }
        });
        let orbit: NonlinearOrbitParametersIR =
            serde_json::from_value(single.clone()).expect("single auto-oscillator point");
        assert_eq!(orbit.validate(), Ok(()));
        assert_eq!(
            orbit.auto_oscillator.as_ref().unwrap().power_balance_rtol,
            1.0e-6
        );
        assert_eq!(
            serde_json::from_value::<NonlinearOrbitParametersIR>(
                serde_json::to_value(&orbit).unwrap()
            )
            .unwrap(),
            orbit
        );

        let branch = serde_json::json!({
            "method": "hbm_s2",
            "regime": "auto_oscillator",
            "seed_angle_rad": 0.25,
            "frequency_seed_rad_s": 1.2e9,
            "harmonics": 3,
            "output_phase_count": 16,
            "llg_residual_rtol": 1.0e-8,
            "auto_oscillator": {
                "current_density_a_per_m2": -2.0e11,
                "second_current_density_a_per_m2": -3.0e11,
                "second_seed_angle_rad": 0.4,
                "second_frequency_seed_rad_s": 1.3e9,
                "continuation": {"max_steps": 12}
            }
        });
        let orbit: NonlinearOrbitParametersIR =
            serde_json::from_value(branch.clone()).expect("two-anchor auto-oscillator branch");
        assert_eq!(orbit.validate(), Ok(()));
        let auto = orbit.auto_oscillator.as_ref().unwrap();
        assert_eq!(auto.second_current_density_a_per_m2, Some(-3.0e11));
        assert_eq!(auto.second_seed_angle_rad, Some(0.4));
        assert_eq!(auto.second_frequency_seed_rad_s, Some(1.3e9));
        assert_eq!(auto.continuation.as_ref().unwrap().max_steps, 12);
        assert_eq!(
            serde_json::from_value::<NonlinearOrbitParametersIR>(
                serde_json::to_value(&orbit).unwrap()
            )
            .unwrap(),
            orbit
        );

        let mut incomplete = branch.clone();
        incomplete["auto_oscillator"]
            .as_object_mut()
            .unwrap()
            .remove("second_seed_angle_rad");
        let errors = serde_json::from_value::<NonlinearOrbitParametersIR>(incomplete)
            .unwrap()
            .validate()
            .unwrap_err();
        assert!(errors.iter().any(|error| error.contains("requires all")));

        for (field, value) in [
            ("second_current_density_a_per_m2", serde_json::json!(2.0e11)),
            ("second_current_density_a_per_m2", serde_json::json!(-2.0e11)),
            ("power_balance_rtol", serde_json::json!(1.0)),
        ] {
            let mut invalid = branch.clone();
            invalid["auto_oscillator"][field] = value;
            assert!(serde_json::from_value::<NonlinearOrbitParametersIR>(invalid)
                .unwrap()
                .validate()
                .is_err());
        }

        let mut invalid = serde_json::from_value::<NonlinearOrbitParametersIR>(single).unwrap();
        invalid.action_target_j_s = Some(1.0e-25);
        assert!(invalid.validate().is_err());
        invalid.action_target_j_s = None;
        invalid.method = NonlinearOrbitMethodIR::TwBlochS2;
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn drive_activation_scopes_default_rf_and_explicit_relax_stage() {
        let default_rf = DriveActivationIR::AllTimeEvolution {};
        assert!(default_rf.is_active_for(StudyKindIR::TimeEvolution, Some("run")));
        assert!(!default_rf.is_active_for(StudyKindIR::Relaxation, Some("relax")));

        let explicit_relax = DriveActivationIR::StageIds {
            stage_ids: vec!["relax".into()],
        };
        assert!(explicit_relax.is_active_for(StudyKindIR::Relaxation, Some("relax")));
        assert!(!explicit_relax.is_active_for(StudyKindIR::Relaxation, Some("other")));
        assert!(!explicit_relax.is_active_for(StudyKindIR::Relaxation, None));
    }

    #[test]
    fn sampling_ir_deserializes_table_autosave_contract() {
        let sampling: SamplingIR = serde_json::from_value(serde_json::json!({
            "outputs": [],
            "table_autosave": {
                "kind": "table_autosave",
                "table_id": "default",
                "sample_period_s": 2e-12,
                "quantities": ["step", "t", "mx", "e_total"]
            }
        }))
        .expect("sampling table autosave should deserialize");

        let table = sampling
            .table_autosave
            .expect("sampling should preserve table autosave");
        assert_eq!(table.table_id, "default");
        assert_eq!(table.sample_period_s, Some(2e-12));
        assert!(table.sample_period_policy.is_none());
        assert!(table.resolved_sample_period_s.is_none());
        assert_eq!(table.quantities, ["step", "t", "mx", "e_total"]);
    }

    #[test]
    fn hysteresis_field_segment_preserves_piecewise_schedule_metadata() {
        let schedule: FieldScheduleIR = serde_json::from_value(serde_json::json!({
            "segments": [{
                "segmentId": "coarse_start",
                "start": 1000.0,
                "stop": 200.0,
                "step": 50.0,
                "label": "coarse_start",
                "endpoint_policy": "include_stop",
                "reason": "far_from_remanence"
            }]
        }))
        .expect("field schedule should deserialize");

        let segment = &schedule.segments[0];
        assert_eq!(segment.segment_id, "coarse_start");
        assert_eq!(segment.label, "coarse_start");
        assert_eq!(segment.endpoint_policy, "include_stop");
        assert_eq!(segment.reason, "far_from_remanence");
    }

    #[test]
    fn hysteresis_adaptive_refinement_deserializes_defaults_and_overrides() {
        let policy: AdaptiveRefinementIR = serde_json::from_value(serde_json::json!({
            "kind": "adaptive_refinement",
            "enabled": true,
            "max_passes": 2,
            "max_insertions_per_pass": 12,
            "dm_dh_threshold_per_mT": 0.015,
            "max_step_mT": 2.5,
            "min_step_mT": 0.25,
            "include_zero_crossings": true,
            "include_high_susceptibility": false,
            "include_in_metrics": true
        }))
        .expect("adaptive refinement policy should deserialize");

        assert_eq!(policy.kind, "adaptive_refinement");
        assert_eq!(policy.max_passes, 2);
        assert_eq!(policy.max_insertions_per_pass, 12);
        assert_eq!(policy.dm_dh_threshold_per_mT, 0.015);
        assert_eq!(policy.max_step_mT, 2.5);
        assert_eq!(policy.min_step_mT, 0.25);
        assert!(policy.include_zero_crossings);
        assert!(!policy.include_high_susceptibility);
        assert!(policy.include_in_metrics);

        let default_policy: AdaptiveRefinementIR = serde_json::from_value(serde_json::json!({}))
            .expect("adaptive refinement defaults should deserialize");
        assert!(!default_policy.include_in_metrics);
    }

    #[test]
    fn hysteresis_angular_family_deserializes_variants() {
        let family: HysteresisAngularFamilyIR = serde_json::from_value(serde_json::json!({
            "kind": "angular_family",
            "family_id": "oop_ip_family",
            "label": "OOP/IP",
            "variants": [{
                "variant_id": "oop",
                "label": "OOP",
                "orientation": {"kind": "preset", "preset_name": "oop_positive"},
                "measurement_axis": "field_axis"
            }, {
                "variant_id": "ip35",
                "orientation": {"kind": "sample", "theta": 90.0, "phi": 35.0}
            }]
        }))
        .expect("angular family should deserialize");

        assert_eq!(family.kind, "angular_family");
        assert_eq!(family.family_id, "oop_ip_family");
        assert_eq!(family.variants.len(), 2);
        assert_eq!(family.variants[0].variant_id, "oop");
        assert_eq!(
            family.variants[0].measurement_axis,
            Some(MeasurementAxisIR::field_axis())
        );
    }

    #[test]
    fn hysteresis_field_window_preserves_dense_window_priority() {
        let window: FieldWindowIR = serde_json::from_value(serde_json::json!({
            "center_mT": 0.0,
            "half_width_mT": 25.0,
            "step_mT": 1.0,
            "reason": "remanence",
            "priority": 10
        }))
        .expect("field window should deserialize");

        assert_eq!(window.reason, "remanence");
        assert_eq!(window.priority, Some(10));
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EigenOperatorIR {
    LinearizedLlg,
    /// Full 2×2 Herring–Kittel block operator in the tangent plane.
    /// Required for non-uniform equilibria (vortices, skyrmions, domain walls).
    /// Doubles the DOF from N to 2N.
    #[serde(rename = "full_2x2", alias = "full2x2")]
    Full2x2,
    /// Bloch dynamic matrix in a periodic FDM stripe or tetrahedral FEM cell.
    Bdmm(BlochBasisIR),
}

impl EigenOperatorIR {
    /// Both options linearize the two physical tangent components. Grid-only
    /// truncation parameters never select the complete nodal FEM basis.
    pub fn is_fem_full_tangent(self) -> bool {
        matches!(
            self,
            Self::Full2x2 | Self::Bdmm(BlochBasisIR { harmonics: None, thickness_modes: None })
        )
    }

    /// Preserve the existing FEM diagnostic keys independently of Rust Debug.
    pub fn fem_diagnostic_name(self) -> &'static str {
        match self {
            Self::LinearizedLlg => "linearizedllg",
            Self::Full2x2 => "full2x2",
            Self::Bdmm(_) => "bdmm",
        }
    }
}

/// Optional truncation of the Bloch dynamic-matrix trial space.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BlochBasisIR {
    /// Largest retained Fourier order in x. None retains every grid harmonic.
    #[serde(default)]
    pub harmonics: Option<u32>,
    /// Number of retained thickness profiles. None retains every z cell.
    #[serde(default)]
    pub thickness_modes: Option<u32>,
}

/// Check the signed in-plane Brillouin zone of an Nx by 1 grid. The small
/// relative tolerance admits a rounded representation of the zone edge.
pub fn bdmm_wavevector_in_first_bz(k: &[f64; 3], nx: u32, cell_size: [f64; 3]) -> bool {
    let lx = f64::from(nx) * cell_size[0];
    let dy = cell_size[1];
    let limit = std::f64::consts::PI * (1.0 + 8.0 * f64::EPSILON);
    nx > 0 && lx.is_finite() && lx > 0.0 && dy.is_finite() && dy > 0.0
        && k.iter().all(|v| v.is_finite()) && k[2] == 0.0
        && (k[0] * lx).abs() <= limit && (k[1] * dy).abs() <= limit
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EigenOperatorConfigIR {
    pub kind: EigenOperatorIR,
    #[serde(default)]
    pub include_demag: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EigenTargetIR {
    Lowest,
    Nearest {
        frequency_hz: f64,
    },
    FrequencyWindow {
        frequency_min_hz: f64,
        frequency_max_hz: f64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EquilibriumSourceIR {
    Provided,
    RelaxedInitialState,
    Artifact { path: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum KSamplingIR {
    Single {
        k_vector: [f64; 3],
    },
    Path {
        points: Vec<KPointIR>,
        samples_per_segment: Vec<u32>,
        #[serde(default)]
        closed: bool,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BiasFieldSweepEquilibriumPolicyIR {
    RelaxEach,
    Continuation,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BiasFieldSweepContinuationSeedIR {
    PreviousAcceptedEquilibrium,
    InitialState,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BiasFieldSweepIR {
    pub samples_a_per_m: Vec<[f64; 3]>,
    pub equilibrium_policy: BiasFieldSweepEquilibriumPolicyIR,
    pub ordering: String,
    pub continuation_seed: BiasFieldSweepContinuationSeedIR,
}

impl KSamplingIR {
    pub fn is_single_gamma(&self) -> bool {
        matches!(
            self,
            KSamplingIR::Single {
                k_vector: [0.0, 0.0, 0.0]
            }
        )
    }

    pub fn sample_count_hint(&self) -> usize {
        match self {
            KSamplingIR::Single { .. } => 1,
            KSamplingIR::Path {
                samples_per_segment,
                ..
            } => samples_per_segment
                .iter()
                .map(|value| *value as usize)
                .sum::<usize>()
                .saturating_add(usize::from(!samples_per_segment.is_empty())),
        }
    }

    pub fn validation_errors(&self, prefix: &str) -> Vec<String> {
        let mut errors = Vec::new();
        match self {
            KSamplingIR::Single { k_vector } => {
                if !k_vector.iter().all(|value| value.is_finite()) {
                    errors.push(format!("{prefix}.k_vector must contain finite values"));
                }
            }
            KSamplingIR::Path {
                points,
                samples_per_segment,
                closed,
            } => {
                let path_prefix = format!("{prefix}.path");
                if points.len() < 2 {
                    errors.push(format!(
                        "{path_prefix} requires at least two control points"
                    ));
                }
                for point in points {
                    if point
                        .label
                        .as_deref()
                        .is_some_and(|label| label.trim().is_empty())
                    {
                        errors.push(format!("{path_prefix} point label must not be empty"));
                    }
                    if !point.k_vector.iter().all(|value| value.is_finite()) {
                        errors.push(format!(
                            "{path_prefix} point k_vector must contain finite values"
                        ));
                    }
                }
                let expected_segments = if *closed {
                    points.len()
                } else {
                    points.len().saturating_sub(1)
                };
                if samples_per_segment.len() != expected_segments {
                    errors.push(format!(
                        "{path_prefix} expected {expected_segments} samples_per_segment entries, got {}",
                        samples_per_segment.len()
                    ));
                }
                if samples_per_segment.iter().any(|value| *value == 0) {
                    errors.push(format!(
                        "{path_prefix} samples_per_segment entries must be > 0"
                    ));
                }
            }
        }
        errors
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EigenNormalizationIR {
    UnitL2,
    UnitMaxAmplitude,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FrequencyResponseNormalizationIR {
    UnitL2,
    UnitMaxAmplitude,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FrequencyResponseSolverMethodIR {
    Auto,
    DenseReference,
    CpuSparseDirect,
    FullCoupledFieldSplit,
    SchurReduced,
    ModalReduced,
    GpuOperatorHostKrylov,
    GpuDeviceKrylov,
    GpuSparseDirect,
    /// Consistent Lagrange P2 mixed solve with FP64 residual refinement.
    LagrangeDirectFp32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FrequencyResponsePreconditionerIR {
    Auto,
    GraphDemagCoarse,
    BernsteinTwoLevel,
    BernsteinPoisson,
    DemagCoarse,
    BlockJacobi,
    None,
    /// Explicit restricted additive Schwarz correction on FEM CPU with oneMKL.
    BernsteinPoissonRas,
    /// Factor the scaled mixed system once in FP32, keeping the outer GMRES in FP64.
    BernsteinPoissonFp32,
}

impl FrequencyResponsePreconditionerIR {
    pub fn is_bernstein_poisson(self) -> bool {
        matches!(self, Self::BernsteinPoisson | Self::BernsteinPoissonRas | Self::BernsteinPoissonFp32)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FrequencyResponseSolverPolicyIR {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<FrequencyResponseSolverMethodIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preconditioner: Option<FrequencyResponsePreconditionerIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rtol: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_iterations: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restart_iterations: Option<u64>,
    /// Optional budget for the coupled preconditioner alone, separate from Krylov storage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preconditioner_workspace_bytes: Option<u64>,
}

impl FrequencyResponseSolverPolicyIR {
    pub const DEFAULT_PRECONDITIONER_WORKSPACE_BYTES: u64 = 5 << 30;
    pub const LAGRANGE_DEFAULT_RTOL: f64 = 1e-9;
    pub const LAGRANGE_DEFAULT_MAX_ITERATIONS: u64 = 10;

    pub fn validate_preconditioner_workspace(&self) -> Result<(), &'static str> {
        let lagrange = self.method == Some(FrequencyResponseSolverMethodIR::LagrangeDirectFp32);
        if lagrange {
            if self.preconditioner.is_some() || self.restart_iterations.is_some() {
                return Err("lagrange_direct_fp32 does not accept a preconditioner or restart_iterations");
            }
            if self.rtol.is_some_and(|tol| !tol.is_finite() || tol <= 0.0 || tol > 1e-5)
                || self.max_iterations.is_some_and(|n| !(1..=64).contains(&n))
            {
                return Err("lagrange_direct_fp32 requires 0 < rtol <= 1e-5 and 1..=64 refinement iterations");
            }
        }
        let Some(bytes) = self.preconditioner_workspace_bytes else {
            return Ok(());
        };
        if !(1..=(64_u64 << 30)).contains(&bytes) {
            return Err("frequency_response.solver_policy.preconditioner_workspace_bytes must be in 1..=68719476736");
        }
        if !lagrange && !self.preconditioner.is_some_and(FrequencyResponsePreconditionerIR::is_bernstein_poisson) {
            return Err("frequency_response.solver_policy.preconditioner_workspace_bytes requires a coupled Bernstein + Poisson preconditioner");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EigenDampingPolicyIR {
    Ignore,
    Include,
}

/// Physical solve selection, independent of the authored pipeline node identity.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AntennaFieldSolveSelectionIR {
    pub stage_id: String,
    pub port_mode_id: String,
}

/// Harmonic-balance method for a finite-amplitude LLG orbit.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NonlinearOrbitMethodIR {
    HbmS2,
    TwBlochS2,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NonlinearOrbitRegimeIR {
    ConservativeNnm,
    DrivenFrc,
    AutoOscillator,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct PalcContinuationPolicyIR {
    pub initial_arc_step: f64,
    pub min_arc_step: f64,
    pub max_arc_step: f64,
    pub max_steps: u32,
    pub newton_rtol: f64,
    pub max_newton_iterations: u32,
}

impl Default for PalcContinuationPolicyIR {
    fn default() -> Self {
        Self {
            initial_arc_step: 0.01,
            min_arc_step: 1.0e-5,
            max_arc_step: 0.05,
            max_steps: 160,
            newton_rtol: 1.0e-10,
            max_newton_iterations: 20,
        }
    }
}

fn default_power_balance_rtol() -> f64 {
    1.0e-6
}

/// Authored current and continuation seeds for an autonomous spin-torque orbit.
/// The first current uses NonlinearOrbitParametersIR's shared top-level angle
/// and angular-frequency seeds. Supplying the complete second-anchor bundle
/// enables PALC continuation; omitting it requests one solve point.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AutoOscillatorParametersIR {
    pub current_density_a_per_m2: f64,
    #[serde(default = "default_power_balance_rtol")]
    pub power_balance_rtol: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_current_density_a_per_m2: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_seed_angle_rad: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_frequency_seed_rad_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation: Option<PalcContinuationPolicyIR>,
}

impl AutoOscillatorParametersIR {
    fn validate(
        &self,
        seed_angle_rad: f64,
        frequency_seed_rad_s: f64,
        errors: &mut Vec<String>,
    ) {
        let finite_nonzero = |value: f64| value.is_finite() && value != 0.0;
        if !finite_nonzero(self.current_density_a_per_m2) {
            errors.push(
                "auto_oscillator.current_density_a_per_m2 must be finite and nonzero".into(),
            );
        }
        if !(self.power_balance_rtol.is_finite()
            && self.power_balance_rtol > 0.0
            && self.power_balance_rtol < 1.0)
        {
            errors.push(
                "auto_oscillator.power_balance_rtol must be finite and between zero and one"
                    .into(),
            );
        }

        match (
            self.second_current_density_a_per_m2,
            self.second_seed_angle_rad,
            self.second_frequency_seed_rad_s,
            self.continuation.as_ref(),
        ) {
            (None, None, None, None) => {}
            (Some(second_j), Some(second_angle), Some(second_omega), Some(policy)) => {
                if !finite_nonzero(second_j) {
                    errors.push(
                        "auto_oscillator.second_current_density_a_per_m2 must be finite and nonzero"
                            .into(),
                    );
                }
                if finite_nonzero(second_j)
                    && finite_nonzero(self.current_density_a_per_m2)
                    && second_j.signum() != self.current_density_a_per_m2.signum()
                {
                    errors.push(
                        "auto_oscillator continuation currents must have the same sign".into(),
                    );
                }
                if finite_nonzero(second_j) && second_j == self.current_density_a_per_m2 {
                    errors.push("auto_oscillator continuation currents must be distinct".into());
                }
                if !(second_angle.is_finite()
                    && second_angle > 0.0
                    && second_angle < std::f64::consts::PI)
                {
                    errors.push(
                        "auto_oscillator.second_seed_angle_rad must be between zero and pi".into(),
                    );
                }
                if !(second_omega.is_finite() && second_omega > 0.0) {
                    errors.push(
                        "auto_oscillator.second_frequency_seed_rad_s must be finite and positive"
                            .into(),
                    );
                }
                validate_auto_oscillator_palc(policy, errors);
            }
            _ => errors.push("auto_oscillator continuation requires all of second_current_density_a_per_m2, second_seed_angle_rad, second_frequency_seed_rad_s, and continuation, or none".into()),
        }

        if !(seed_angle_rad.is_finite()
            && seed_angle_rad > 0.0
            && seed_angle_rad < std::f64::consts::PI)
        {
            errors.push("nonlinear_dispersion.seed_angle_rad must be between zero and pi".into());
        }
        if !(frequency_seed_rad_s.is_finite() && frequency_seed_rad_s > 0.0) {
            errors.push(
                "nonlinear_dispersion.frequency_seed_rad_s must be finite and positive".into(),
            );
        }
    }
}

fn validate_auto_oscillator_palc(policy: &PalcContinuationPolicyIR, errors: &mut Vec<String>) {
    if !(policy.min_arc_step.is_finite()
        && policy.initial_arc_step.is_finite()
        && policy.max_arc_step.is_finite()
        && policy.min_arc_step > 0.0
        && policy.min_arc_step <= policy.initial_arc_step
        && policy.initial_arc_step <= policy.max_arc_step
        && policy.max_arc_step <= 2.0)
    {
        errors.push("auto_oscillator.continuation requires 0 < min_arc_step <= initial_arc_step <= max_arc_step <= 2".into());
    }
    if !(policy.newton_rtol.is_finite()
        && policy.newton_rtol > 0.0
        && policy.newton_rtol < 1.0)
        || !(1..=10_000).contains(&policy.max_steps)
        || !(1..=200).contains(&policy.max_newton_iterations)
    {
        errors.push("auto_oscillator.continuation requires max_steps in [1, 10000], max_newton_iterations in [1, 200] and newton_rtol in (0, 1)".into());
    }
}

/// A laboratory-frame uniform RF field and oriented frequency continuation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DrivenResponseParametersIR {
    pub frequency_start_hz: f64,
    pub frequency_stop_hz: f64,
    pub excitation_field_a_per_m: [f64; 3],
    #[serde(default)]
    pub excitation_quadrature_field_a_per_m: [f64; 3],
    #[serde(default)]
    pub excitation_phase_rad: f64,
    #[serde(default)]
    pub continuation: PalcContinuationPolicyIR,
}

impl DrivenResponseParametersIR {
    fn validate(&self, errors: &mut Vec<String>) {
        let angular_frequencies =
            [self.frequency_start_hz, self.frequency_stop_hz].map(|f| std::f64::consts::TAU * f);
        if angular_frequencies.iter().any(|&omega| !omega.is_finite() || omega <= 0.0)
            || angular_frequencies[0] == angular_frequencies[1]
        {
            errors.push("driven_response requires distinct finite positive start and stop frequencies in rad/s".into());
        }
        let components = self
            .excitation_field_a_per_m
            .iter()
            .chain(&self.excitation_quadrature_field_a_per_m);
        if components.clone().any(|h| !h.is_finite())
            || components.clone().all(|&h| h == 0.0)
            || !self.excitation_phase_rad.is_finite()
        {
            errors.push("driven_response requires finite RF quadratures, a nonzero RF field and a finite phase".into());
        }
        let policy = &self.continuation;
        if !(policy.min_arc_step > 0.0
            && policy.min_arc_step <= policy.initial_arc_step
            && policy.initial_arc_step <= policy.max_arc_step
            && policy.max_arc_step <= 2.0)
        {
            errors.push("driven_response.continuation requires 0 < min_arc_step <= initial_arc_step <= max_arc_step <= 2".into());
        }
        if !(policy.newton_rtol > 0.0 && policy.newton_rtol < 1.0)
            || !(1..=10_000).contains(&policy.max_steps)
            || !(1..=200).contains(&policy.max_newton_iterations)
        {
            errors.push("driven_response.continuation requires max_steps in [1, 10000], max_newton_iterations in [1, 200] and newton_rtol in (0, 1)".into());
        }
    }
}

fn conservative_seed_absent(value: &f64) -> bool {
    *value == 0.0
}

/// Requested cross section of a continuously translation-invariant waveguide.
/// Magnetization and wave vector are global Cartesian components.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NonlinearWaveguideRequestIR {
    pub frame: crate::WaveguideFrameIR,
    pub cross_section_mesh: crate::waveguide_mesh::WaveguideCrossSectionMeshIR,
    pub k_vector_rad_per_m: [f64; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub magnetostatic_bc: Option<crate::WaveguideMagnetostaticBoundaryConditionIR>,
    /// Dense cross-section node order, with zeros at nonmagnetic nodes.
    pub reference_m_xyz: Vec<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_target_j_s_per_m: Option<f64>,
}

/// Authored numerical controls and amplitude constraint shared by orbit backends.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NonlinearOrbitParametersIR {
    pub method: NonlinearOrbitMethodIR,
    pub regime: NonlinearOrbitRegimeIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waveguide: Option<Box<NonlinearWaveguideRequestIR>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driven_response: Option<Box<DrivenResponseParametersIR>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_oscillator: Option<Box<AutoOscillatorParametersIR>>,
    #[serde(default, skip_serializing_if = "conservative_seed_absent")]
    pub seed_angle_rad: f64,
    #[serde(default, skip_serializing_if = "conservative_seed_absent")]
    pub frequency_seed_rad_s: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_target_j_s: Option<f64>,
    pub harmonics: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase_samples: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_samples: Option<u32>,
    pub output_phase_count: u32,
    pub llg_residual_rtol: f64,
}

impl NonlinearOrbitParametersIR {
    /// Projection and independent validation sizes, including the native defaults.
    /// Keep widened arithmetic until validation has checked the v1 certificate range.
    pub fn resolved_phase_counts(&self) -> (u64, u64) {
        let projection = self
            .phase_samples
            .map(u64::from)
            .unwrap_or((8 * u64::from(self.harmonics) + 1).max(64));
        let validation = self
            .validation_samples
            .map(u64::from)
            .unwrap_or(2 * projection + 1);
        (projection, validation)
    }

    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        let positive_finite = |x: f64| x.is_finite() && x > 0.0;
        match (
            self.regime,
            self.driven_response.as_deref(),
            self.auto_oscillator.as_deref(),
        ) {
            (NonlinearOrbitRegimeIR::ConservativeNnm, None, None) => {
                if !(self.seed_angle_rad > 0.0 && self.seed_angle_rad < std::f64::consts::PI) {
                    errors.push("nonlinear_dispersion.seed_angle_rad must be between zero and pi".into());
                }
                if !positive_finite(self.frequency_seed_rad_s) {
                    errors.push("nonlinear_dispersion.frequency_seed_rad_s must be finite and positive".into());
                }
            }
            (NonlinearOrbitRegimeIR::DrivenFrc, Some(response), None) => {
                if self.method != NonlinearOrbitMethodIR::HbmS2
                    || self.waveguide.is_some()
                    || self.seed_angle_rad != 0.0
                    || self.frequency_seed_rad_s != 0.0
                    || self.action_target_j_s.is_some()
                {
                    errors.push("driven_frc requires hbm_s2 and forbids a waveguide, cone seed, eigenfrequency seed or action target".into());
                }
                response.validate(&mut errors);
            }
            (NonlinearOrbitRegimeIR::AutoOscillator, None, Some(auto_oscillator)) => {
                if self.method != NonlinearOrbitMethodIR::HbmS2
                    || self.waveguide.is_some()
                    || self.action_target_j_s.is_some()
                {
                    errors.push(
                        "auto_oscillator requires hbm_s2 and forbids waveguide and action_target_j_s"
                            .into(),
                    );
                }
                auto_oscillator.validate(
                    self.seed_angle_rad,
                    self.frequency_seed_rad_s,
                    &mut errors,
                );
            }
            _ => errors.push("driven_response and auto_oscillator must be present exactly for their matching nonlinear orbit regime".into()),
        }
        match (self.method, self.waveguide.as_deref()) {
            (NonlinearOrbitMethodIR::HbmS2, None) => {}
            (NonlinearOrbitMethodIR::TwBlochS2, Some(waveguide)) => {
                if self.action_target_j_s.is_some() {
                    errors.push("tw_bloch_s2 takes waveguide.action_target_j_s_per_m".into());
                }
                if waveguide.action_target_j_s_per_m.is_some_and(|x| !positive_finite(x)) {
                    errors.push("waveguide.action_target_j_s_per_m must be finite and positive".into());
                }
                if waveguide.reference_m_xyz.len() != waveguide.cross_section_mesh.nodes_uv_m.len()
                    || waveguide.reference_m_xyz.iter().flatten().any(|x| !x.is_finite())
                {
                    errors.push("waveguide.reference_m_xyz must contain a finite vector for every node".into());
                }
                if let Err(error) = crate::validate_waveguide_frame(waveguide.frame)
                    .and_then(|frame| frame.project_global_k(waveguide.k_vector_rad_per_m))
                {
                    errors.push(format!("invalid tw_bloch_s2 frame or axial wave vector: {error}"));
                }
            }
            (NonlinearOrbitMethodIR::HbmS2, Some(_)) => {
                errors.push("hbm_s2 uses a full three-dimensional FEM carrier".into());
            }
            (NonlinearOrbitMethodIR::TwBlochS2, None) => {
                errors.push("tw_bloch_s2 requires a waveguide cross section".into());
            }
        }
        if self.action_target_j_s.is_some_and(|x| !positive_finite(x)) {
            errors.push("nonlinear_dispersion.action_target_j_s must be finite and positive".into());
        }
        if !(self.llg_residual_rtol > 0.0 && self.llg_residual_rtol < 1.0) {
            errors.push("nonlinear_dispersion.llg_residual_rtol must be between zero and one".into());
        }
        let k = u64::from(self.harmonics);
        if k == 0 {
            errors.push("nonlinear_dispersion.harmonics must be at least one".into());
        }
        if u64::from(self.output_phase_count) < 2 * k + 1 {
            errors.push("nonlinear_dispersion.output_phase_count must be at least 2K+1".into());
        }
        let (phase_count, validation_count) = self.resolved_phase_counts();
        if phase_count < 4 * k + 1 {
            errors.push("nonlinear_dispersion.phase_samples must be at least 4K+1".into());
        }
        if validation_count < 2 * phase_count + 1 {
            errors.push("nonlinear_dispersion.validation_samples must be at least 2M+1 for M projection phases".into());
        }
        if validation_count > u64::from(u32::MAX) {
            errors.push("nonlinear_dispersion.validation_samples exceeds the native u32 range".into());
        }
        if errors.is_empty() { Ok(()) } else { Err(errors) }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StudyIR {
    FieldOnly {
        sampling: SamplingIR,
    },
    AntennaFieldSolve {
        sampling: SamplingIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selection: Option<AntennaFieldSolveSelectionIR>,
    },
    TimeEvolution {
        dynamics: DynamicsIR,
        sampling: SamplingIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mechanics: Option<MechanicsIR>,
    },
    NonlinearDispersion {
        dynamics: DynamicsIR,
        #[serde(flatten)]
        orbit: NonlinearOrbitParametersIR,
        sampling: SamplingIR,
    },
    FloquetStability {
        dynamics: DynamicsIR,
        #[serde(flatten)]
        stability: crate::FloquetStabilityParametersIR,
        sampling: SamplingIR,
    },
    DispersiveNep {
        dynamics: DynamicsIR,
        #[serde(flatten)]
        nep: crate::DispersiveNepParametersIR,
        sampling: SamplingIR,
    },
    Relaxation {
        algorithm: RelaxationAlgorithmIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dynamics: Option<DynamicsIR>,
        stop: RelaxStopIR,
        sampling: SamplingIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mechanics: Option<MechanicsIR>,
    },
    Eigenmodes {
        dynamics: DynamicsIR,
        operator: EigenOperatorConfigIR,
        count: u32,
        target: EigenTargetIR,
        equilibrium: EquilibriumSourceIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        k_sampling: Option<KSamplingIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bias_field_sweep: Option<BiasFieldSweepIR>,
        normalization: EigenNormalizationIR,
        damping_policy: EigenDampingPolicyIR,
        /// Spin-wave boundary condition applied to the eigenvalue operator.
        #[serde(default)]
        spin_wave_bc: SpinWaveBoundaryConditionIR,
        #[serde(default)]
        magnetostatic_bc: MagnetostaticBoundaryConditionIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode_tracking: Option<ModeTrackingIR>,
        #[serde(default, skip_serializing_if = "study_flag_is_false")]
        include_mechanics: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        equilibrium_mechanics: Option<EquilibriumMechanicalStateIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mechanical_damping_policy: Option<EigenDampingPolicyIR>,
        sampling: SamplingIR,
    },
    FrequencyResponse {
        dynamics: DynamicsIR,
        operator: EigenOperatorConfigIR,
        equilibrium: EquilibriumSourceIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        k_sampling: Option<KSamplingIR>,
        normalization: FrequencyResponseNormalizationIR,
        damping_policy: EigenDampingPolicyIR,
        #[serde(default)]
        spin_wave_bc: SpinWaveBoundaryConditionIR,
        #[serde(default)]
        magnetostatic_bc: MagnetostaticBoundaryConditionIR,
        excitation: FrequencyExcitationIR,
        frequencies_hz: FrequencySweepIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        solver_policy: Option<FrequencyResponseSolverPolicyIR>,
        #[serde(default, skip_serializing_if = "study_flag_is_false")]
        include_mechanics: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        equilibrium_mechanics: Option<EquilibriumMechanicalStateIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mechanical_damping_policy: Option<EigenDampingPolicyIR>,
        sampling: SamplingIR,
    },
    Hysteresis {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field_min_mT: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field_max_mT: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field_step_mT: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field_values_mT: Option<Vec<f64>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field_unit_provenance: Option<FieldUnitProvenanceIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<[f64; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        orientation: Option<FieldOrientationIR>,
        #[serde(default = "default_measurement_axis")]
        measurement_axis: MeasurementAxisIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        angular_family: Option<HysteresisAngularFamilyIR>,
        #[serde(default = "default_initial_protocol")]
        initial_protocol: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        initial_state_ref: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        saturation: Option<SaturationProbeIR>,
        #[serde(default = "default_branch_mode")]
        branch_mode: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        settle_pipeline: Option<SettlePipelineIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        storage: Option<HysteresisStorageIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field_schedule: Option<FieldScheduleIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        schedule_refinements: Option<Vec<FieldWindowIR>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        adaptive_refinement: Option<AdaptiveRefinementIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        auto_field_schedule: Option<AutoFieldScheduleIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        minor_loops: Option<Vec<MinorLoopIR>>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        record_electrical: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        per_layer_magnetization: bool,
        #[serde(default)]
        dc_bias_current: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        circuit_id: Option<String>,
        /// Constant mu0*H_bias in mT added to every point:
        /// H_i = H_bias + h_i u_H (docs/physics/0930-hysteresis-sweep-semantics.md).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bias_field_mT: Option<[f64; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dynamics: Option<DynamicsIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        supervisor: Option<crate::HysteresisSupervisorIR>,
        sampling: SamplingIR,
    },
    IvSweep {
        #[serde(default = "default_iv_sweep_schema_version")]
        schema_version: String,
        mode: IvSweepModeIR,
        schedule: Vec<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        circuit_id: Option<String>,
        #[serde(default = "default_iv_settle_policy")]
        settle_policy: String,
        #[serde(default = "default_breakdown_ratio")]
        stop_on_breakdown_ratio: f64,
        #[serde(default = "default_study_true")]
        record_per_layer_magnetization: bool,
        sampling: SamplingIR,
    },
    BiasCurrentSweep {
        #[serde(default = "default_bias_current_sweep_schema_version")]
        schema_version: String,
        currents_a: Vec<f64>,
        #[serde(default = "default_transient_discard_s")]
        transient_discard_s: f64,
        #[serde(default = "default_window_duration_s")]
        window_duration_s: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        circuit_id: Option<String>,
        #[serde(default = "default_study_true")]
        record_psd: bool,
        #[serde(default = "default_study_true")]
        record_vortex_core: bool,
        sampling: SamplingIR,
    },
    RfFrequencySweep {
        #[serde(default = "default_rf_frequency_sweep_schema_version")]
        schema_version: String,
        frequencies_hz: Vec<f64>,
        #[serde(default = "default_rf_power")]
        rf_power_dbm: RfPowerSpecIR,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        circuit_id: Option<String>,
        #[serde(rename = "field_vector_T", default, skip_serializing_if = "Option::is_none")]
        field_vector_t: Option<[f64; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        field_schedule_t: Option<Vec<[f64; 3]>>,
        #[serde(default)]
        dc_bias_current: f64,
        #[serde(default = "default_transient_cycles")]
        transient_cycles: usize,
        #[serde(default = "default_average_cycles")]
        average_cycles: usize,
        #[serde(default = "default_study_true")]
        lockin_demodulation: bool,
        #[serde(default)]
        record_spatial_fft_snapshots: bool,
        sampling: SamplingIR,
    },
}

static DEFAULT_DYNAMICS: std::sync::OnceLock<DynamicsIR> = std::sync::OnceLock::new();

fn get_default_dynamics() -> &'static DynamicsIR {
    DEFAULT_DYNAMICS.get_or_init(|| DynamicsIR::Llg {
        gyromagnetic_ratio: 2.211e5,
        integrator: "auto".to_string(),
        fixed_timestep: None,
        adaptive_timestep: None,
        field_refresh: None,
        mechanics: None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NonlinearFemGpuStage {
    ConservativeOrbit2A,
    DrivenOrbit2B,
    AutoOscillator2C,
    FloquetHill,
}

/// Classify the nonlinear FEM GPU stage shape shared by planning and runtime
/// admission. Resolved mesh, precision, and source-orbit checks remain at the
/// plan and execution boundaries.
pub fn nonlinear_fem_gpu_stage(study: &StudyIR) -> Option<NonlinearFemGpuStage> {
    match study {
        StudyIR::NonlinearDispersion { orbit, .. }
            if orbit.method == NonlinearOrbitMethodIR::HbmS2 && orbit.waveguide.is_none() =>
        {
            match (
                orbit.regime,
                orbit.driven_response.as_deref(),
                orbit.auto_oscillator.as_deref(),
            ) {
                (NonlinearOrbitRegimeIR::ConservativeNnm, None, None) => {
                    Some(NonlinearFemGpuStage::ConservativeOrbit2A)
                }
                (NonlinearOrbitRegimeIR::DrivenFrc, Some(_), None) => {
                    Some(NonlinearFemGpuStage::DrivenOrbit2B)
                }
                (NonlinearOrbitRegimeIR::AutoOscillator, None, Some(_)) => {
                    Some(NonlinearFemGpuStage::AutoOscillator2C)
                }
                _ => None,
            }
        }
        StudyIR::FloquetStability { stability, .. }
            if stability.orbit_method == Some(NonlinearOrbitMethodIR::HbmS2)
                || (stability.orbit_method.is_none()
                    && stability.modulation_q_grid.as_slice() == &[[0.0; 3]]) =>
        {
            Some(NonlinearFemGpuStage::FloquetHill)
        }
        _ => None,
    }
}

#[cfg(test)]
mod nonlinear_fem_gpu_stage_tests {
    use super::*;

    fn context() -> (DynamicsIR, SamplingIR) {
        let problem = crate::ProblemIR::bootstrap_example();
        match problem.study {
            StudyIR::TimeEvolution {
                dynamics, sampling, ..
            } => (dynamics, sampling),
            _ => unreachable!("bootstrap study must provide nonlinear-stage context"),
        }
    }

    fn orbit_study(method: &str, regime: &str, driven: bool) -> StudyIR {
        let (dynamics, sampling) = context();
        let mut orbit = serde_json::json!({
            "method": method,
            "regime": regime,
            "seed_angle_rad": 0.2,
            "frequency_seed_rad_s": 1.0e9,
            "harmonics": 1,
            "output_phase_count": 3,
            "llg_residual_rtol": 1.0e-8,
        });
        if regime == "auto_oscillator" {
            orbit["auto_oscillator"] = serde_json::json!({
                "current_density_a_per_m2": -1.0e10,
                "power_balance_rtol": 1.0e-8,
            });
        }
        if driven {
            orbit["driven_response"] = serde_json::json!({
                "frequency_start_hz": 1.0e9,
                "frequency_stop_hz": 1.1e9,
                "excitation_field_a_per_m": [1.0, 0.0, 0.0],
            });
        }
        let orbit = serde_json::from_value(orbit).unwrap();
        StudyIR::NonlinearDispersion {
            dynamics,
            orbit,
            sampling,
        }
    }

    fn floquet_study(method: Option<&str>, q: [f64; 3]) -> StudyIR {
        let (dynamics, sampling) = context();
        let mut stability = serde_json::json!({
            "orbit_stage_id": "orbit",
            "modulation_q_grid": [q],
        });
        if let Some(method) = method {
            stability["orbit_method"] = serde_json::json!(method);
        }
        let stability = serde_json::from_value(stability).unwrap();
        StudyIR::FloquetStability {
            dynamics,
            stability,
            sampling,
        }
    }

    #[test]
    fn nonlinear_gpu_rejects_conflicting_or_missing_orbit_payloads() {
        let mut mixed = orbit_study("hbm_s2", "auto_oscillator", true);
        for regime in [
            NonlinearOrbitRegimeIR::ConservativeNnm,
            NonlinearOrbitRegimeIR::DrivenFrc,
            NonlinearOrbitRegimeIR::AutoOscillator,
        ] {
            if let StudyIR::NonlinearDispersion { orbit, .. } = &mut mixed {
                orbit.regime = regime;
            }
            assert_eq!(nonlinear_fem_gpu_stage(&mixed), None);
        }
        let mut missing = orbit_study("hbm_s2", "auto_oscillator", false);
        if let StudyIR::NonlinearDispersion { orbit, .. } = &mut missing {
            orbit.auto_oscillator = None;
        }
        assert_eq!(nonlinear_fem_gpu_stage(&missing), None);
        assert_eq!(nonlinear_fem_gpu_stage(&orbit_study("hbm_s2", "driven_frc", false)), None);
    }

    #[test]
    fn nonlinear_gpu_stage_classifier_admits_2a_2b_2c_and_hbm_q_but_rejects_nep_and_tw() {
        assert_eq!(
            nonlinear_fem_gpu_stage(&orbit_study("hbm_s2", "conservative_nnm", false)),
            Some(NonlinearFemGpuStage::ConservativeOrbit2A)
        );
        assert_eq!(
            nonlinear_fem_gpu_stage(&orbit_study("hbm_s2", "driven_frc", true)),
            Some(NonlinearFemGpuStage::DrivenOrbit2B)
        );
        assert_eq!(
            nonlinear_fem_gpu_stage(&orbit_study("hbm_s2", "auto_oscillator", false)),
            Some(NonlinearFemGpuStage::AutoOscillator2C)
        );
        assert_eq!(
            nonlinear_fem_gpu_stage(&orbit_study("tw_bloch_s2", "conservative_nnm", false)),
            None
        );
        let (dynamics, sampling) = context();
        let nep = StudyIR::DispersiveNep {
            dynamics,
            sampling,
            nep: serde_json::from_value(serde_json::json!({
                "frequency_min_hz": 1.0e9,
                "frequency_max_hz": 2.0e9,
            }))
            .unwrap(),
        };
        assert_eq!(nonlinear_fem_gpu_stage(&nep), None);
        assert_eq!(
            nonlinear_fem_gpu_stage(&floquet_study(None, [0.0; 3])),
            Some(NonlinearFemGpuStage::FloquetHill)
        );
        assert_eq!(
            nonlinear_fem_gpu_stage(&floquet_study(None, [0.0, 0.0, 1.0])),
            None
        );
        assert_eq!(
            nonlinear_fem_gpu_stage(&floquet_study(Some("hbm_s2"), [0.0, 0.0, -1.0])),
            Some(NonlinearFemGpuStage::FloquetHill)
        );
        assert_eq!(
            nonlinear_fem_gpu_stage(&floquet_study(Some("tw_bloch_s2"), [0.0, 0.0, -1.0])),
            None
        );
    }
}

impl StudyIR {
    pub(crate) fn validate_antenna_selection(&self, stages: &[crate::AntennaFieldSolveStageIR]) -> Result<(), String> {
        let Self::AntennaFieldSolve { selection: Some(selection), .. } = self else { return Ok(()) };
        let mut matching = stages.iter().filter(|stage| stage.id == selection.stage_id);
        let stage = matching.next();
        if selection.stage_id.trim().is_empty()
            || selection.port_mode_id.trim().is_empty()
            || matching.next().is_some()
            || !stage.is_some_and(|stage| stage.port_mode_ids.contains(&selection.port_mode_id))
        {
            return Err("antenna_field_solve.selection must reference exactly one declared solve and an included non-empty port mode".into());
        }
        Ok(())
    }

    /// Return the stable semantic study family used by resolved execution
    /// plans and activation checks.
    pub const fn kind(&self) -> StudyKindIR {
        match self {
            Self::FieldOnly { .. } => StudyKindIR::FieldOnly,
            Self::AntennaFieldSolve { .. } => StudyKindIR::AntennaFieldSolve,
            Self::TimeEvolution { .. } => StudyKindIR::TimeEvolution,
            Self::Relaxation { .. } => StudyKindIR::Relaxation,
            Self::Eigenmodes { .. } => StudyKindIR::Eigenmodes,
            Self::NonlinearDispersion { .. } => StudyKindIR::NonlinearDispersion,
            Self::FloquetStability { .. } => StudyKindIR::FloquetStability,
            Self::DispersiveNep { .. } => StudyKindIR::DispersiveNep,
            Self::FrequencyResponse { .. } => StudyKindIR::FrequencyResponse,
            Self::Hysteresis { .. } => StudyKindIR::Hysteresis,
            Self::IvSweep { .. } => StudyKindIR::IvSweep,
            Self::BiasCurrentSweep { .. } => StudyKindIR::BiasCurrentSweep,
            Self::RfFrequencySweep { .. } => StudyKindIR::RfFrequencySweep,
        }
    }

    pub fn dynamics(&self) -> &DynamicsIR {
        self.optional_dynamics()
            .expect("this study does not define LLG dynamics")
    }

    /// Return true when this study executes a `projected_gradient_bb` energy
    /// minimization step (either directly as `Relaxation` or inside a
    /// `Hysteresis` settle pipeline).
    pub fn uses_projected_gradient_bb(&self) -> bool {
        match self {
            Self::Relaxation {
                algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
                ..
            } => true,
            Self::Hysteresis {
                settle_pipeline: Some(pipeline),
                ..
            } => {
                let step_is_pgbb = |step: &SettleStepIR| match step {
                    SettleStepIR::Minimize { method, .. }
                    | SettleStepIR::Relax { method, .. }
                    | SettleStepIR::DynamicsSettle { method, .. } => {
                        method == "projected_gradient_bb"
                    }
                };
                match pipeline {
                    SettlePipelineIR::Sequence { steps } => steps.iter().any(step_is_pgbb),
                    SettlePipelineIR::Tree { default, branches } => {
                        step_is_pgbb(default) || branches.iter().any(|b| step_is_pgbb(&b.run))
                    }
                }
            }
            _ => false,
        }
    }

    pub fn optional_dynamics(&self) -> Option<&DynamicsIR> {
        match self {
            StudyIR::AntennaFieldSolve { .. } => None,
            StudyIR::TimeEvolution { dynamics, .. }
            | StudyIR::NonlinearDispersion { dynamics, .. }
            | StudyIR::FloquetStability { dynamics, .. }
            | StudyIR::DispersiveNep { dynamics, .. }
            | StudyIR::Eigenmodes { dynamics, .. }
            | StudyIR::FrequencyResponse { dynamics, .. } => Some(dynamics),
            StudyIR::Relaxation { dynamics, .. } => dynamics.as_ref(),
            StudyIR::Hysteresis { dynamics, .. } => {
                Some(dynamics.as_ref().unwrap_or_else(|| get_default_dynamics()))
            }
            StudyIR::IvSweep { .. }
            | StudyIR::BiasCurrentSweep { .. }
            | StudyIR::RfFrequencySweep { .. } => Some(get_default_dynamics()),
            StudyIR::FieldOnly { .. } => None,
        }
    }

    pub fn sampling(&self) -> &SamplingIR {
        match self {
            StudyIR::FieldOnly { sampling }
            | StudyIR::AntennaFieldSolve { sampling, .. }
            | StudyIR::TimeEvolution { sampling, .. }
            | StudyIR::Relaxation { sampling, .. }
            | StudyIR::NonlinearDispersion { sampling, .. }
            | StudyIR::FloquetStability { sampling, .. }
            | StudyIR::DispersiveNep { sampling, .. }
            | StudyIR::Eigenmodes { sampling, .. }
            | StudyIR::FrequencyResponse { sampling, .. }
            | StudyIR::Hysteresis { sampling, .. }
            | StudyIR::IvSweep { sampling, .. }
            | StudyIR::BiasCurrentSweep { sampling, .. }
            | StudyIR::RfFrequencySweep { sampling, .. } => sampling,
        }
    }

    pub fn sampling_mut(&mut self) -> &mut SamplingIR {
        match self {
            StudyIR::FieldOnly { sampling }
            | StudyIR::AntennaFieldSolve { sampling, .. }
            | StudyIR::TimeEvolution { sampling, .. }
            | StudyIR::Relaxation { sampling, .. }
            | StudyIR::NonlinearDispersion { sampling, .. }
            | StudyIR::FloquetStability { sampling, .. }
            | StudyIR::DispersiveNep { sampling, .. }
            | StudyIR::Eigenmodes { sampling, .. }
            | StudyIR::FrequencyResponse { sampling, .. }
            | StudyIR::Hysteresis { sampling, .. }
            | StudyIR::IvSweep { sampling, .. }
            | StudyIR::BiasCurrentSweep { sampling, .. }
            | StudyIR::RfFrequencySweep { sampling, .. } => sampling,
        }
    }

    pub fn relaxation(&self) -> Option<RelaxationControlIR> {
        match self {
            StudyIR::FieldOnly { .. }
            | StudyIR::AntennaFieldSolve { .. }
            | StudyIR::TimeEvolution { .. }
            | StudyIR::NonlinearDispersion { .. }
            | StudyIR::FloquetStability { .. }
            | StudyIR::DispersiveNep { .. }
            | StudyIR::Eigenmodes { .. }
            | StudyIR::FrequencyResponse { .. }
            | StudyIR::Hysteresis { .. }
            | StudyIR::IvSweep { .. }
            | StudyIR::BiasCurrentSweep { .. }
            | StudyIR::RfFrequencySweep { .. } => None,
            StudyIR::Relaxation {
                algorithm, stop, ..
            } => Some(RelaxationControlIR {
                algorithm: *algorithm,
                stop: stop.clone(),
            }),
        }
    }

    pub fn mechanics(&self) -> Option<&MechanicsIR> {
        match self {
            StudyIR::TimeEvolution {
                dynamics,
                mechanics,
                ..
            } => mechanics.as_ref().or_else(|| dynamics.mechanics()),
            StudyIR::Relaxation {
                dynamics,
                mechanics,
                ..
            } => mechanics
                .as_ref()
                .or_else(|| dynamics.as_ref().and_then(DynamicsIR::mechanics)),
            StudyIR::NonlinearDispersion { dynamics, .. }
            | StudyIR::FloquetStability { dynamics, .. }
            | StudyIR::DispersiveNep { dynamics, .. }
            | StudyIR::Eigenmodes { dynamics, .. }
            | StudyIR::FrequencyResponse { dynamics, .. } => dynamics.mechanics(),
            StudyIR::FieldOnly { .. }
            | StudyIR::AntennaFieldSolve { .. }
            | StudyIR::Hysteresis { .. }
            | StudyIR::IvSweep { .. }
            | StudyIR::BiasCurrentSweep { .. }
            | StudyIR::RfFrequencySweep { .. } => None,
        }
    }

    pub fn disables_mechanics(&self) -> bool {
        matches!(self.mechanics(), Some(MechanicsIR::Disabled))
    }

    pub fn has_conflicting_mechanics(&self) -> bool {
        match self {
            StudyIR::TimeEvolution {
                dynamics,
                mechanics: Some(study_mechanics),
                ..
            } => dynamics
                .mechanics()
                .is_some_and(|llg_mechanics| llg_mechanics != study_mechanics),
            StudyIR::Relaxation {
                dynamics: Some(dynamics),
                mechanics: Some(study_mechanics),
                ..
            } => dynamics
                .mechanics()
                .is_some_and(|llg_mechanics| llg_mechanics != study_mechanics),
            _ => false,
        }
    }
}

pub(crate) fn study_flag_is_false(value: &bool) -> bool {
    !*value
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModalStorageProfileIR {
    Visualization,
    #[default]
    Scientific,
    Qualification,
}

impl ModalStorageProfileIR {
    pub fn is_default(&self) -> bool {
        matches!(self, Self::Scientific)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Visualization => "visualization",
            Self::Scientific => "scientific",
            Self::Qualification => "qualification",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OutputIR {
    Field {
        name: String,
        every_seconds: f64,
    },
    FieldAuto {
        name: String,
        sample_period_policy: SamplingPeriodPolicyIR,
    },
    FieldResolvedAuto {
        name: String,
        every_seconds: f64,
        requested_policy: SamplingPeriodPolicyIR,
    },
    Scalar {
        name: String,
        every_seconds: f64,
    },
    ScalarAuto {
        name: String,
        sample_period_policy: SamplingPeriodPolicyIR,
    },
    ScalarResolvedAuto {
        name: String,
        every_seconds: f64,
        requested_policy: SamplingPeriodPolicyIR,
    },
    Snapshot {
        field: String,
        component: String,
        every_seconds: f64,
        #[serde(skip_serializing_if = "Option::is_none")]
        layer: Option<String>,
    },
    EigenSpectrum {
        quantity: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<EigenSpectrumScopeIR>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fourier_projection: Option<crate::EigenFourierProjectionIR>,
    },
    EigenMode {
        field: String,
        #[serde(default, skip_serializing_if = "mode_selection_is_false")]
        all_modes: bool,
        #[serde(default)]
        indices: Vec<u32>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        branches: Vec<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sample_selector: Option<SampleSelectorIR>,
        #[serde(default, skip_serializing_if = "ModalStorageProfileIR::is_default")]
        profile: ModalStorageProfileIR,
        #[serde(default, skip_serializing_if = "study_flag_is_false")]
        legacy_export: bool,
    },
    DispersionCurve {
        name: String,
        #[serde(default = "default_include_branch_table")]
        include_branch_table: bool,
    },
    FrequencyResponseOutput {
        observable: FrequencyResponseOutputIR,
    },
    EigenDiagnostics {
        #[serde(default = "default_include_eigen_diagnostic_flag")]
        include_tracking: bool,
        #[serde(default = "default_include_eigen_diagnostic_flag")]
        include_residuals: bool,
        #[serde(default = "default_include_eigen_diagnostic_flag")]
        include_overlaps: bool,
        #[serde(default = "default_include_eigen_diagnostic_flag")]
        include_tangent_leakage: bool,
        #[serde(default = "default_include_eigen_diagnostic_flag")]
        include_orthogonality: bool,
    },
    /// Generic quantity save — canonical QuantityId-driven output.
    SaveQuantity {
        /// Canonical quantity ID (e.g. "M", "H_ex", "E_ex").
        quantity_id: String,
        /// Save cadence in simulated seconds.
        every_seconds: f64,
        /// Optional reduction: "average", "sum", "min", "max", "magnitude".
        #[serde(skip_serializing_if = "Option::is_none")]
        reduction: Option<String>,
        /// Optional component: "x", "y", "z", "magnitude", "3D".
        #[serde(skip_serializing_if = "Option::is_none")]
        component: Option<String>,
    },
    /// Planned magnetic-texture tracking and sectioning monitor.
    TextureMonitor(crate::TextureMonitorIR),
}

impl OutputIR {
    /// Returns the effective spectrum scope, defaulting legacy outputs to per-sample.
    pub fn effective_eigen_spectrum_scope(&self) -> Option<EigenSpectrumScopeIR> {
        match self {
            Self::EigenSpectrum { scope, .. } => Some(scope.unwrap_or_default()),
            _ => None,
        }
    }
}

fn default_include_branch_table() -> bool {
    true
}

fn default_include_eigen_diagnostic_flag() -> bool {
    true
}

fn mode_selection_is_false(value: &bool) -> bool {
    !*value
}

impl OutputIR {
    pub fn periodic_name(&self) -> Option<&str> {
        match self {
            Self::Field { name, .. }
            | Self::FieldAuto { name, .. }
            | Self::FieldResolvedAuto { name, .. }
            | Self::Scalar { name, .. }
            | Self::ScalarAuto { name, .. }
            | Self::ScalarResolvedAuto { name, .. } => Some(name),
            _ => None,
        }
    }

    pub fn requests_auto_sinc_cutoff(&self) -> bool {
        matches!(
            self,
            Self::FieldAuto {
                sample_period_policy: SamplingPeriodPolicyIR::AutoSincCutoff { .. },
                ..
            } | Self::ScalarAuto {
                sample_period_policy: SamplingPeriodPolicyIR::AutoSincCutoff { .. },
                ..
            }
        )
    }

    pub fn resolved_auto_period_s(&self) -> Option<f64> {
        match self {
            Self::FieldResolvedAuto { every_seconds, .. }
            | Self::ScalarResolvedAuto { every_seconds, .. } => Some(*every_seconds),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BackendPolicyIR {
    pub requested_backend: BackendTarget,
    pub execution_precision: ExecutionPrecision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fdm_precision_policy: Option<crate::FdmPrecisionPolicyIR>,
    pub discretization_hints: Option<DiscretizationHintsIR>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FieldOrientationIR {
    Preset { preset_name: String },
    Sample { theta: f64, phi: f64 },
    Global { vector: [f64; 3] },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FieldUnitProvenanceIR {
    pub authored_quantity: String,
    pub authored_unit: String,
    pub canonical_quantity: String,
    pub canonical_unit: String,
    pub display_unit: String,
    pub mu0_h_per_m: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum MeasurementAxisIR {
    Named(String),
    Custom { kind: String, vector: [f64; 3] },
}

impl MeasurementAxisIR {
    pub fn field_axis() -> Self {
        Self::Named("field_axis".to_string())
    }

    pub fn as_kind(&self) -> &str {
        match self {
            Self::Named(axis) => axis.as_str(),
            Self::Custom { kind, .. } => kind.as_str(),
        }
    }

    pub fn custom_vector(&self) -> Option<[f64; 3]> {
        match self {
            Self::Custom { vector, .. } => Some(*vector),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SaturationProbeIR {
    pub mode: String,
    pub max_field_mT: f64,
    pub susceptibility_threshold: f64,
    pub transverse_threshold: f64,
    #[serde(default = "default_saturation_on_failure")]
    pub on_failure: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HysteresisStorageIR {
    pub scalar_history: bool,
    pub magnetization: String,
    pub every_n: u32,
    pub key_events: bool,
    pub key_event_threshold_dm: f64,
}

fn default_adaptive_refinement_kind() -> String {
    "adaptive_refinement".to_string()
}

fn default_adaptive_refinement_enabled() -> bool {
    true
}

fn default_adaptive_refinement_max_passes() -> u32 {
    1
}

fn default_adaptive_refinement_max_insertions_per_pass() -> u32 {
    16
}

fn default_adaptive_refinement_dm_dh_threshold_per_m_t() -> f64 {
    0.02
}

fn default_adaptive_refinement_max_step_m_t() -> f64 {
    5.0
}

fn default_adaptive_refinement_min_step_m_t() -> f64 {
    0.1
}

fn default_adaptive_refinement_include_in_metrics() -> bool {
    false
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AdaptiveRefinementIR {
    #[serde(default = "default_adaptive_refinement_kind")]
    pub kind: String,
    #[serde(default = "default_adaptive_refinement_enabled")]
    pub enabled: bool,
    #[serde(default = "default_adaptive_refinement_max_passes")]
    pub max_passes: u32,
    #[serde(default = "default_adaptive_refinement_max_insertions_per_pass")]
    pub max_insertions_per_pass: u32,
    #[serde(default = "default_adaptive_refinement_dm_dh_threshold_per_m_t")]
    pub dm_dh_threshold_per_mT: f64,
    #[serde(default = "default_adaptive_refinement_max_step_m_t")]
    pub max_step_mT: f64,
    #[serde(default = "default_adaptive_refinement_min_step_m_t")]
    pub min_step_mT: f64,
    #[serde(default = "default_adaptive_refinement_enabled")]
    pub include_zero_crossings: bool,
    #[serde(default = "default_adaptive_refinement_enabled")]
    pub include_high_susceptibility: bool,
    #[serde(default = "default_adaptive_refinement_include_in_metrics")]
    pub include_in_metrics: bool,
}

fn default_auto_field_schedule_kind() -> String {
    "auto_field_schedule".to_string()
}

fn default_auto_field_mode() -> String {
    "physics_and_probe".to_string()
}

fn default_auto_field_true() -> bool {
    true
}

fn default_auto_field_margin_factor() -> f64 {
    1.25
}

fn default_auto_field_target_points_per_branch() -> u32 {
    21
}

fn default_auto_field_adaptive_min_step_ratio() -> f64 {
    0.1
}

fn default_auto_field_angular_policy() -> String {
    "per_variant".to_string()
}

/// Requested physics-based automatic hysteresis field bounds and step policy.
///
/// Preserves the explicit `"auto"` intent in `ProblemIR` separately from
/// planner/runtime resolved values recorded in provenance.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[allow(non_snake_case)]
pub struct AutoFieldScheduleIR {
    #[serde(default = "default_auto_field_schedule_kind")]
    pub kind: String,
    #[serde(default = "default_auto_field_mode")]
    pub mode: String,
    #[serde(default = "default_auto_field_true")]
    pub auto_min: bool,
    #[serde(default = "default_auto_field_true")]
    pub auto_max: bool,
    #[serde(default = "default_auto_field_true")]
    pub auto_step: bool,
    #[serde(default = "default_auto_field_margin_factor")]
    pub margin_factor: f64,
    #[serde(default = "default_auto_field_target_points_per_branch")]
    pub target_points_per_branch: u32,
    #[serde(default = "default_auto_field_true")]
    pub enable_adaptive_refinement: bool,
    #[serde(default = "default_auto_field_adaptive_min_step_ratio")]
    pub adaptive_min_step_ratio: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_probe_field_mT: Option<f64>,
    #[serde(default = "default_auto_field_angular_policy")]
    pub angular_policy: String,
}

impl Default for AutoFieldScheduleIR {
    fn default() -> Self {
        Self {
            kind: default_auto_field_schedule_kind(),
            mode: default_auto_field_mode(),
            auto_min: true,
            auto_max: true,
            auto_step: true,
            margin_factor: default_auto_field_margin_factor(),
            target_points_per_branch: default_auto_field_target_points_per_branch(),
            enable_adaptive_refinement: true,
            adaptive_min_step_ratio: default_auto_field_adaptive_min_step_ratio(),
            max_probe_field_mT: None,
            angular_policy: default_auto_field_angular_policy(),
        }
    }
}

fn default_hysteresis_angular_family_kind() -> String {
    "angular_family".to_string()
}

fn default_hysteresis_angular_family_id() -> String {
    "angular_family".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HysteresisAngularVariantIR {
    pub variant_id: String,
    pub orientation: FieldOrientationIR,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measurement_axis: Option<MeasurementAxisIR>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HysteresisAngularFamilyIR {
    #[serde(default = "default_hysteresis_angular_family_kind")]
    pub kind: String,
    #[serde(default = "default_hysteresis_angular_family_id")]
    pub family_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    pub variants: Vec<HysteresisAngularVariantIR>,
}

fn default_hysteresis_minor_loop_continuation_policy() -> String {
    "branch_only".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MinorLoopIR {
    pub reversal_mT: f64,
    pub return_mT: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub intermediate_fields_mT: Vec<f64>,
    #[serde(default = "default_hysteresis_minor_loop_continuation_policy")]
    pub continuation_policy: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FieldSegmentIR {
    #[serde(default, alias = "segmentId")]
    pub segment_id: String,
    pub start: f64,
    pub stop: f64,
    pub step: f64,
    #[serde(default)]
    pub label: String,
    #[serde(default = "default_field_segment_endpoint_policy")]
    pub endpoint_policy: String,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FieldScheduleIR {
    pub segments: Vec<FieldSegmentIR>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FieldWindowIR {
    pub center_mT: f64,
    pub half_width_mT: f64,
    pub step_mT: f64,
    #[serde(default)]
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<u32>,
}

/// Time step in seconds of a hysteresis settle step when the study sets no fixed or adaptive step.
pub const HYSTERESIS_SETTLE_STEP_DT_SECONDS: f64 = 1.0e-13;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SettleStepIR {
    Relax {
        method: String,
        alpha: f64,
        torque_tolerance: f64,
        max_steps: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        applies_to: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stop_criteria: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timestep_s: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_pseudotime_s: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_physical_time_s: Option<f64>,
        on_non_convergence: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_timestep_scale: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_max_attempts: Option<u32>,
    },
    Minimize {
        method: String,
        torque_tolerance: f64,
        energy_tolerance: f64,
        max_steps: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        applies_to: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stop_criteria: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timestep_s: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_pseudotime_s: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_physical_time_s: Option<f64>,
        on_non_convergence: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_timestep_scale: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_max_attempts: Option<u32>,
    },
    DynamicsSettle {
        method: String,
        damping: f64,
        max_steps: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        applies_to: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stop_criteria: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timestep_s: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_pseudotime_s: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_physical_time_s: Option<f64>,
        on_non_convergence: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_timestep_scale: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_max_attempts: Option<u32>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SettleBranchIR {
    pub when: String,
    pub run: SettleStepIR,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SettlePipelineIR {
    Sequence {
        steps: Vec<SettleStepIR>,
    },
    Tree {
        default: SettleStepIR,
        branches: Vec<SettleBranchIR>,
    },
}

fn default_axis_z() -> [f64; 3] {
    [0.0, 0.0, 1.0]
}

fn default_current_distribution_uniform() -> String {
    "uniform".to_string()
}

fn default_table_autosave_kind() -> String {
    "table_autosave".to_string()
}

fn default_table_id() -> String {
    "default".to_string()
}

pub(crate) fn default_measurement_axis() -> MeasurementAxisIR {
    MeasurementAxisIR::field_axis()
}

pub(crate) fn default_initial_protocol() -> String {
    "positive_saturation".to_string()
}

fn default_saturation_on_failure() -> String {
    "continue_with_warning".to_string()
}

pub(crate) fn default_branch_mode() -> String {
    "major_loop".to_string()
}

fn default_field_segment_endpoint_policy() -> String {
    "include_stop".to_string()
}

#[cfg(test)]
mod frequency_preconditioner_tests {
    use super::{FrequencyResponsePreconditionerIR, FrequencyResponseSolverPolicyIR};

    #[test]
    fn lagrange_refinement_rejects_krylov_options_and_excessive_tolerances() {
        let mut policy: FrequencyResponseSolverPolicyIR = serde_json::from_value(serde_json::json!({
            "method": "lagrange_direct_fp32", "rtol": 1e-9, "max_iterations": 10,
            "preconditioner_workspace_bytes": 5_u64 << 30,
        })).unwrap();
        assert!(policy.validate_preconditioner_workspace().is_ok());
        policy.preconditioner_workspace_bytes = None;
        for invalid in [
            serde_json::json!({"rtol": 2e-5}),
            serde_json::json!({"max_iterations": 65}),
            serde_json::json!({"preconditioner": "bernstein_poisson_fp32"}),
            serde_json::json!({"restart_iterations": 1}),
        ] {
            let mut input = serde_json::to_value(&policy).unwrap();
            input.as_object_mut().unwrap().extend(invalid.as_object().unwrap().clone());
            let invalid: FrequencyResponseSolverPolicyIR = serde_json::from_value(input).unwrap();
            assert!(invalid.validate_preconditioner_workspace().is_err());
        }
    }

    #[test]
    fn coupled_preconditioner_workspace_is_optional_and_bounded() {
        use FrequencyResponsePreconditionerIR as Pc;
        let absent: FrequencyResponseSolverPolicyIR = serde_json::from_str("{}").unwrap();
        assert_eq!(serde_json::to_value(&absent).unwrap(), serde_json::json!({}));
        assert_eq!(FrequencyResponseSolverPolicyIR::DEFAULT_PRECONDITIONER_WORKSPACE_BYTES, 5_368_709_120);
        for (choice, name) in [
            (Pc::BernsteinPoisson, "bernstein_poisson"),
            (Pc::BernsteinPoissonRas, "bernstein_poisson_ras"),
            (Pc::BernsteinPoissonFp32, "bernstein_poisson_fp32"),
        ] {
            for bytes in [1_u64, 5 << 30, 64 << 30] {
                let wire = serde_json::json!({"preconditioner": name, "preconditioner_workspace_bytes": bytes});
                let policy: FrequencyResponseSolverPolicyIR = serde_json::from_value(wire.clone()).unwrap();
                assert_eq!(policy.preconditioner, Some(choice));
                policy.validate_preconditioner_workspace().unwrap();
                assert_eq!(serde_json::to_value(policy).unwrap(), wire);
            }
            for bytes in [0_u64, (64 << 30) + 1] {
                let policy = FrequencyResponseSolverPolicyIR {
                    preconditioner: Some(choice),
                    preconditioner_workspace_bytes: Some(bytes),
                    ..absent.clone()
                };
                assert!(policy.validate_preconditioner_workspace().is_err());
            }
        }
        for choice in [None, Some(Pc::None), Some(Pc::Auto), Some(Pc::BernsteinTwoLevel), Some(Pc::BlockJacobi)] {
            let policy = FrequencyResponseSolverPolicyIR {
                preconditioner: choice,
                preconditioner_workspace_bytes: Some(1),
                ..absent.clone()
            };
            assert!(policy.validate_preconditioner_workspace().is_err());
        }
        for invalid in ["true", "-1", "1.5", r#""5""#] {
            let input = format!(r#"{{"preconditioner":"bernstein_poisson_fp32","preconditioner_workspace_bytes":{invalid}}}"#);
            assert!(serde_json::from_str::<FrequencyResponseSolverPolicyIR>(&input).is_err());
        }
    }

    #[test]
    fn frequency_response_two_level_preconditioner_is_explicit() {
        let choice = FrequencyResponsePreconditionerIR::BernsteinTwoLevel;
        let key = serde_json::json!("bernstein_two_level");
        assert_eq!(serde_json::to_value(choice).unwrap(), key);
        assert_eq!(
            serde_json::from_value::<FrequencyResponsePreconditionerIR>(key).unwrap(),
            choice
        );
        let mixed: FrequencyResponsePreconditionerIR = serde_json::from_str(r#""bernstein_poisson""#).unwrap();
        assert_eq!(mixed, FrequencyResponsePreconditionerIR::BernsteinPoisson);
        assert_ne!(mixed, choice);
        assert_eq!(serde_json::to_value(mixed).unwrap(), "bernstein_poisson");
        let ras: FrequencyResponseSolverPolicyIR = serde_json::from_value(serde_json::json!({
            "preconditioner": "bernstein_poisson_ras",
        })).unwrap();
        assert_eq!(ras.preconditioner, Some(FrequencyResponsePreconditionerIR::BernsteinPoissonRas));
        assert_eq!(serde_json::to_value(ras).unwrap(), serde_json::json!({
            "preconditioner": "bernstein_poisson_ras",
        }));
        let auto: FrequencyResponsePreconditionerIR = serde_json::from_str(r#""auto""#).unwrap();
        assert_eq!(auto, FrequencyResponsePreconditionerIR::Auto);
        let absent: FrequencyResponseSolverPolicyIR = serde_json::from_str("{}").unwrap();
        assert!(absent.preconditioner.is_none());
    }
}

#[cfg(test)]
mod fem_linear_solver_policy_tests {
    use super::FemLinearSolverPolicy;

    #[test]
    fn legacy_fem_linear_solver_policy_json_defaults_gpu_strategy_to_auto() {
        let legacy: FemLinearSolverPolicy = serde_json::from_value(serde_json::json!({
            "solver": "CG",
            "preconditioner": "AMG",
            "rtol": 1e-8,
            "max_iterations": 500,
            "print_level": 0
        }))
        .expect("legacy policy JSON without gpu_strategy must deserialize");
        assert_eq!(legacy.gpu_strategy, "auto");
        assert_eq!(legacy, FemLinearSolverPolicy::default());
        assert!(legacy.newton_workspace_bytes.is_none());
        assert!(serde_json::to_value(&legacy).unwrap().get("newton_workspace_bytes").is_none());
    }

    #[test]
    fn newton_workspace_is_bounded_and_preserves_the_legacy_default() {
        let resolve = FemLinearSolverPolicy::resolve_newton_workspace_bytes;
        assert_eq!(resolve(None).unwrap(), 5_u64 << 30);
        let mut policy = FemLinearSolverPolicy::default();
        assert_eq!(resolve(Some(&policy)).unwrap(), 5_u64 << 30);
        for bytes in [1, 32_u64 << 30, 64_u64 << 30] {
            policy.newton_workspace_bytes = Some(bytes);
            let wire = serde_json::to_value(&policy).unwrap();
            assert_eq!(wire["newton_workspace_bytes"], bytes);
            let decoded = serde_json::from_value(wire).unwrap();
            assert_eq!(resolve(Some(&decoded)).unwrap(), bytes);
        }
        for bytes in [0, (64_u64 << 30) + 1] {
            policy.newton_workspace_bytes = Some(bytes);
            assert!(resolve(Some(&policy)).is_err());
        }
    }

    #[test]
    fn fem_linear_solver_policy_roundtrips_explicit_gpu_strategies() {
        for strategy in ["auto", "cg_amg", "cudss", "cudss_fp32"] {
            let policy = FemLinearSolverPolicy {
                gpu_strategy: strategy.to_string(),
                ..Default::default()
            };
            let json = serde_json::to_value(&policy).expect("policy must serialize");
            assert_eq!(json["gpu_strategy"], strategy);
            let roundtrip: FemLinearSolverPolicy =
                serde_json::from_value(json).expect("policy must deserialize");
            assert_eq!(roundtrip, policy);
        }
    }
}

#[cfg(test)]
mod modal_storage_profile_tests {
    use super::{ModalStorageProfileIR, OutputIR};

    #[test]
    fn eigen_mode_output_defaults_missing_profile_to_scientific_and_roundtrips_all_profiles() {
        let legacy_json =
            r#"{"kind":"eigen_mode","field":"mode","all_modes":true,"indices":[],"branches":[]}"#;
        let parsed: OutputIR =
            serde_json::from_str(legacy_json).expect("legacy eigen_mode without profile must parse");
        assert!(matches!(
            parsed,
            OutputIR::EigenMode {
                profile: ModalStorageProfileIR::Scientific,
                legacy_export: false,
                ..
            }
        ));
        let serialized_default =
            serde_json::to_value(&parsed).expect("default eigen_mode must serialize");
        assert!(serialized_default.get("profile").is_none());
        assert!(serialized_default.get("legacy_export").is_none());

        for (profile, wire_name) in [
            (ModalStorageProfileIR::Visualization, "visualization"),
            (ModalStorageProfileIR::Scientific, "scientific"),
            (ModalStorageProfileIR::Qualification, "qualification"),
        ] {
            for legacy_export in [false, true] {
                let output = OutputIR::EigenMode {
                    field: "mode".to_string(),
                    all_modes: true,
                    indices: Vec::new(),
                    branches: Vec::new(),
                    sample_selector: None,
                    profile,
                    legacy_export,
                };
                let json = serde_json::to_value(&output).expect("eigen_mode must serialize");
                if profile == ModalStorageProfileIR::Scientific {
                    assert!(json.get("profile").is_none());
                } else {
                    assert_eq!(json["profile"], wire_name);
                }
                if legacy_export {
                    assert_eq!(json["legacy_export"], true);
                } else {
                    assert!(json.get("legacy_export").is_none());
                }
                let roundtrip: OutputIR =
                    serde_json::from_value(json).expect("eigen_mode must roundtrip");
                assert_eq!(roundtrip, output);

                let explicit_json = serde_json::json!({
                    "kind": "eigen_mode",
                    "field": "mode",
                    "all_modes": true,
                    "indices": [],
                    "branches": [],
                    "profile": wire_name,
                    "legacy_export": legacy_export,
                });
                let explicit_parsed: OutputIR =
                    serde_json::from_value(explicit_json).expect("explicit profile must parse");
                assert_eq!(explicit_parsed, output);
            }
        }
    }

    #[test]
    fn eigen_mode_output_rejects_invalid_profile_and_non_bool_legacy_export() {
        for bad_profile in [
            serde_json::json!("unknown"),
            serde_json::json!("Scientific"),
            serde_json::Value::Null,
            serde_json::json!(123),
        ] {
            let err = serde_json::from_value::<OutputIR>(serde_json::json!({
                "kind": "eigen_mode",
                "field": "mode",
                "all_modes": true,
                "profile": bad_profile,
            }))
            .expect_err("invalid profile must fail deserialization");
            assert!(!err.to_string().is_empty());
        }

        for bad_legacy in [
            serde_json::Value::Null,
            serde_json::json!(1),
            serde_json::json!("true"),
        ] {
            let err = serde_json::from_value::<OutputIR>(serde_json::json!({
                "kind": "eigen_mode",
                "field": "mode",
                "all_modes": true,
                "legacy_export": bad_legacy,
            }))
            .expect_err("non-bool legacy_export must fail deserialization");
            assert!(!err.to_string().is_empty());
        }
    }
}
