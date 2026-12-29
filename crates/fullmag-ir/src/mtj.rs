use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MTJ_SCHEMA_VERSION: &str = "1.0.0";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BoxFaceSelectorIR {
    Top,
    Bottom,
    Left,
    Right,
    Front,
    Back,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AxialCapSelectorIR {
    Top,
    Bottom,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MultilayerAxisIR {
    X,
    Y,
    Z,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SurfaceSelectorIR {
    BoxFace {
        object_id: String,
        face: BoxFaceSelectorIR,
    },
    AxialCap {
        object_id: String,
        cap: AxialCapSelectorIR,
    },
    InterfaceMarker {
        marker_name: String,
        minus_object_id: String,
        plus_object_id: String,
        normal: [f64; 3],
    },
    MultilayerFacePair {
        lower_object_id: String,
        upper_object_id: String,
        axis: MultilayerAxisIR,
    },
}

impl SurfaceSelectorIR {
    pub fn validate(&self, path: &str, errors: &mut Vec<String>) {
        match self {
            Self::BoxFace { object_id, .. } | Self::AxialCap { object_id, .. } => {
                if object_id.trim().is_empty() {
                    errors.push(format!("{path}.object_id must not be empty"));
                }
            }
            Self::InterfaceMarker {
                marker_name,
                minus_object_id,
                plus_object_id,
                normal,
            } => {
                if marker_name.trim().is_empty() {
                    errors.push(format!("{path}.marker_name must not be empty"));
                }
                if minus_object_id.trim().is_empty() {
                    errors.push(format!("{path}.minus_object_id must not be empty"));
                }
                if plus_object_id.trim().is_empty() {
                    errors.push(format!("{path}.plus_object_id must not be empty"));
                }
                validate_unit_vector3(&format!("{path}.normal"), *normal, errors);
            }
            Self::MultilayerFacePair {
                lower_object_id,
                upper_object_id,
                ..
            } => {
                if lower_object_id.trim().is_empty() {
                    errors.push(format!("{path}.lower_object_id must not be empty"));
                }
                if upper_object_id.trim().is_empty() {
                    errors.push(format!("{path}.upper_object_id must not be empty"));
                }
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct InterlayerExchangeCouplingIR {
    pub id: String,
    pub schema_version: String,
    pub formula_version: String,
    pub surface_selector: SurfaceSelectorIR,
    #[serde(rename = "J1")]
    pub j1: f64,
    #[serde(rename = "J2", default)]
    pub j2: f64,
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExchangeBiasAfModelIR {
    StaticUnidirectional,
    MauriDomainWall,
    GranularThermalAf,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExchangeBiasInterfaceIR {
    pub id: String,
    pub schema_version: String,
    pub formula_version: String,
    pub surface_selector: SurfaceSelectorIR,
    #[serde(rename = "J_eb")]
    pub j_eb: f64,
    #[serde(rename = "K_rot", default)]
    pub k_rot: f64,
    pub direction: [f64; 3],
    pub af_model: ExchangeBiasAfModelIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub af_thickness_m: Option<f64>,
    #[serde(
        rename = "af_anisotropy_Jpm3",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub af_anisotropy_j_per_m3: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub af_grain_size_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub af_seed: Option<u64>,
    pub enabled: bool,
}

impl ExchangeBiasInterfaceIR {
    pub fn validate(&self, path: &str, errors: &mut Vec<String>) {
        if self.id.trim().is_empty() {
            errors.push(format!("{path}.id must not be empty"));
        }
        if self.schema_version != "mtj_exchange_bias.v1" {
            errors.push(format!(
                "{path}.schema_version must be 'mtj_exchange_bias.v1', got '{}'",
                self.schema_version
            ));
        }
        if !matches!(
            self.formula_version.as_str(),
            "exchange_bias_unidirectional.fullmag.v1" | "exchange_bias_rotatable_af.fullmag.v1"
        ) {
            errors.push(format!(
                "{path}.formula_version '{}' is invalid",
                self.formula_version
            ));
        }
        self.surface_selector
            .validate(&format!("{path}.surface_selector"), errors);
        if !self.j_eb.is_finite() || self.j_eb < 0.0 {
            errors.push(format!("{path}.J_eb must be finite and >= 0"));
        }
        if !self.k_rot.is_finite() || self.k_rot < 0.0 {
            errors.push(format!("{path}.K_rot must be finite and >= 0"));
        }
        validate_unit_vector3(&format!("{path}.direction"), self.direction, errors);
        if self
            .af_thickness_m
            .is_some_and(|v| !v.is_finite() || v <= 0.0)
        {
            errors.push(format!("{path}.af_thickness_m must be finite and > 0"));
        }
        if self
            .af_anisotropy_j_per_m3
            .is_some_and(|v| !v.is_finite() || v < 0.0)
        {
            errors.push(format!(
                "{path}.af_anisotropy_Jpm3 must be finite and >= 0"
            ));
        }
        if self
            .af_grain_size_m
            .is_some_and(|v| !v.is_finite() || v <= 0.0)
        {
            errors.push(format!("{path}.af_grain_size_m must be finite and > 0"));
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct InterfacialAnisotropyIR {
    pub id: String,
    pub schema_version: String,
    pub formula_version: String,
    pub surface_selector: SurfaceSelectorIR,
    #[serde(rename = "K_s")]
    pub k_s: f64,
    #[serde(default)]
    pub vcma_xi: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub barrier_thickness: Option<f64>,
    pub normal: [f64; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel_barrier_id: Option<String>,
    pub enabled: bool,
}

impl InterfacialAnisotropyIR {
    pub fn validate(&self, path: &str, errors: &mut Vec<String>) {
        self.validate_with_context(path, false, errors);
    }

    pub fn validate_with_context(
        &self,
        path: &str,
        allow_prescribed_voltage_without_barrier: bool,
        errors: &mut Vec<String>,
    ) {
        if self.id.trim().is_empty() {
            errors.push(format!("{path}.id must not be empty"));
        }
        if self.schema_version != "mtj_interfacial_anisotropy.v1" {
            errors.push(format!(
                "{path}.schema_version must be 'mtj_interfacial_anisotropy.v1', got '{}'",
                self.schema_version
            ));
        }
        if self.formula_version != "interfacial_pma_vcma.fullmag.v1" {
            errors.push(format!(
                "{path}.formula_version must be 'interfacial_pma_vcma.fullmag.v1', got '{}'",
                self.formula_version
            ));
        }
        self.surface_selector
            .validate(&format!("{path}.surface_selector"), errors);
        if !self.k_s.is_finite() {
            errors.push(format!("{path}.K_s must be finite"));
        }
        if !self.vcma_xi.is_finite() {
            errors.push(format!("{path}.vcma_xi must be finite"));
        }
        if self
            .barrier_thickness
            .is_some_and(|v| !v.is_finite() || v <= 0.0)
        {
            errors.push(format!("{path}.barrier_thickness must be finite and > 0"));
        }
        if self.vcma_xi != 0.0 && self.barrier_thickness.is_none() {
            errors.push(format!(
                "{path}.barrier_thickness is required when vcma_xi != 0"
            ));
        }
        if self.vcma_xi != 0.0
            && !allow_prescribed_voltage_without_barrier
            && self
                .tunnel_barrier_id
                .as_deref()
                .is_none_or(|id| id.trim().is_empty())
        {
            errors.push(format!(
                "{path}.tunnel_barrier_id is required when vcma_xi != 0"
            ));
        }
        validate_unit_vector3(&format!("{path}.normal"), self.normal, errors);
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TunnelBarrierFormulationIR {
    #[default]
    BrokenH1Robin,
    VolumetricEffectiveSigma,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TunnelRefreshModeIR {
    #[default]
    PerRkStage,
    UnitBiasLinearScaling,
    MagnetizationThreshold,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TunnelBreakdownPolicyIR {
    #[default]
    AbortStage,
    WarnAndRecord,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TunnelBarrierInterfaceIR {
    pub id: String,
    pub schema_version: String,
    pub formula_version: String,
    pub surface_selector: SurfaceSelectorIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ra_p: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmr_0: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub g_p: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub g_ap: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub v_half: Option<f64>,
    #[serde(default)]
    pub bdr_c1_p: f64,
    #[serde(default)]
    pub bdr_c2_p: f64,
    #[serde(default)]
    pub bdr_c1_ap: f64,
    #[serde(default)]
    pub bdr_c2_ap: f64,
    #[serde(default)]
    pub torkance_dl_a1: f64,
    #[serde(default)]
    pub torkance_dl_a2: f64,
    #[serde(default)]
    pub torkance_fl_b0: f64,
    #[serde(default)]
    pub torkance_fl_b1: f64,
    #[serde(default)]
    pub torkance_fl_b2: f64,
    pub v_breakdown: f64,
    #[serde(default)]
    pub breakdown_policy: TunnelBreakdownPolicyIR,
    #[serde(default)]
    pub refresh_mode: TunnelRefreshModeIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_epsilon_m: Option<f64>,
    #[serde(default)]
    pub barrier_formulation: TunnelBarrierFormulationIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub barrier_thickness_m: Option<f64>,
    #[serde(default = "default_true")]
    pub reaction_on_reference: bool,
    pub enabled: bool,
}

impl TunnelBarrierInterfaceIR {
    pub fn validate(&self, path: &str, errors: &mut Vec<String>) {
        if self.id.trim().is_empty() {
            errors.push(format!("{path}.id must not be empty"));
        }
        if self.schema_version != "mtj_tunnel_barrier.v1" {
            errors.push(format!(
                "{path}.schema_version must be 'mtj_tunnel_barrier.v1'"
            ));
        }
        if self.formula_version != "tunnel_barrier_bdr_torkance.fullmag.v1" {
            errors.push(format!(
                "{path}.formula_version must be 'tunnel_barrier_bdr_torkance.fullmag.v1'"
            ));
        }
        self.surface_selector
            .validate(&format!("{path}.surface_selector"), errors);
        let has_ra = self.ra_p.is_some() || self.tmr_0.is_some();
        let has_g = self.g_p.is_some() || self.g_ap.is_some();
        if has_ra && has_g {
            errors.push(format!(
                "mtj_tunnel_conductance_conflict: {path} supplies both (ra_p, tmr_0) and (g_p, g_ap)"
            ));
        } else if !has_ra && !has_g {
            errors.push(format!(
                "mtj_tunnel_conductance_conflict: {path} must supply either (ra_p, tmr_0) or (g_p, g_ap)"
            ));
        }
        if has_ra {
            if !self.ra_p.is_some_and(|v| v.is_finite() && v > 0.0) {
                errors.push(format!("{path}.ra_p must be finite and > 0"));
            }
            if !self.tmr_0.is_some_and(|v| v.is_finite() && v >= 0.0) {
                errors.push(format!("{path}.tmr_0 must be finite and >= 0"));
            }
        }
        if has_g {
            if !self.g_p.is_some_and(|v| v.is_finite() && v > 0.0) {
                errors.push(format!("{path}.g_p must be finite and > 0"));
            }
            if !self.g_ap.is_some_and(|v| v.is_finite() && v > 0.0) {
                errors.push(format!("{path}.g_ap must be finite and > 0"));
            }
            if let (Some(gp), Some(gap)) = (self.g_p, self.g_ap) {
                if gap > gp {
                    errors.push(format!("{path}.g_ap must be <= g_p"));
                }
            }
        }
        if self.v_half.is_some_and(|v| !v.is_finite() || v <= 0.0) {
            errors.push(format!("{path}.v_half must be finite and > 0"));
        }
        for (name, value) in [
            ("bdr_c1_p", self.bdr_c1_p),
            ("bdr_c2_p", self.bdr_c2_p),
            ("bdr_c1_ap", self.bdr_c1_ap),
            ("bdr_c2_ap", self.bdr_c2_ap),
            ("torkance_dl_a1", self.torkance_dl_a1),
            ("torkance_dl_a2", self.torkance_dl_a2),
            ("torkance_fl_b0", self.torkance_fl_b0),
            ("torkance_fl_b1", self.torkance_fl_b1),
            ("torkance_fl_b2", self.torkance_fl_b2),
        ] {
            if !value.is_finite() {
                errors.push(format!("{path}.{name} must be finite"));
            }
        }
        if !self.v_breakdown.is_finite() || self.v_breakdown <= 0.0 {
            errors.push(format!("{path}.v_breakdown must be finite and > 0"));
        }
        if self
            .refresh_epsilon_m
            .is_some_and(|v| !v.is_finite() || v <= 0.0)
        {
            errors.push(format!("{path}.refresh_epsilon_m must be finite and > 0"));
        }
        if self
            .barrier_thickness_m
            .is_some_and(|v| !v.is_finite() || v <= 0.0)
        {
            errors.push(format!("{path}.barrier_thickness_m must be finite and > 0"));
        }
        if self.barrier_formulation == TunnelBarrierFormulationIR::VolumetricEffectiveSigma
            && self.barrier_thickness_m.is_none()
        {
            errors.push(format!(
                "mtj_volumetric_sigma_missing_thickness: {path}.barrier_thickness_m is required for volumetric_effective_sigma"
            ));
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExternalCircuitTopologyIR {
    FourTerminal,
    TwoTerminalWithFieldLine,
    SeriesRectenna,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExternalCircuitIR {
    pub id: String,
    pub schema_version: String,
    pub topology: ExternalCircuitTopologyIR,
    pub tunnel_barrier_id: String,
    #[serde(default = "default_top_terminal")]
    pub top_terminal_id: String,
    #[serde(default = "default_bottom_terminal")]
    pub bottom_terminal_id: String,
    #[serde(default = "default_z0")]
    pub z0: f64,
    #[serde(default)]
    pub r_series: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r_shunt: Option<f64>,
    #[serde(default)]
    pub c_pad: f64,
    #[serde(default)]
    pub l_field_line: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bias_tee_c: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bias_tee_l: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r_load: Option<f64>,
    #[serde(default)]
    pub dc_bias_current: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dc_bias_voltage: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dc_envelope: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rf_power_dbm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rf_frequency_hz: Option<f64>,
    #[serde(default)]
    pub rf_phase_rad: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_line_drive: Option<Value>,
    pub enabled: bool,
}

impl ExternalCircuitIR {
    pub fn validate(&self, path: &str, errors: &mut Vec<String>) {
        if self.id.trim().is_empty() {
            errors.push(format!("{path}.id must not be empty"));
        }
        if self.schema_version != "mtj_external_circuit.v1" {
            errors.push(format!(
                "{path}.schema_version must be 'mtj_external_circuit.v1'"
            ));
        }
        if !self.z0.is_finite() || self.z0 <= 0.0 {
            errors.push(format!("{path}.z0 must be finite and > 0"));
        }
        if !self.r_series.is_finite() || self.r_series < 0.0 {
            errors.push(format!("{path}.r_series must be finite and >= 0"));
        }
        if self.r_shunt.is_some_and(|v| !v.is_finite() || v <= 0.0) {
            errors.push(format!("{path}.r_shunt must be finite and > 0"));
        }
        if !self.c_pad.is_finite() || self.c_pad < 0.0 {
            errors.push(format!("{path}.c_pad must be finite and >= 0"));
        }
        if !self.l_field_line.is_finite() || self.l_field_line < 0.0 {
            errors.push(format!("{path}.l_field_line must be finite and >= 0"));
        }
        if self.topology != ExternalCircuitTopologyIR::SeriesRectenna && self.l_field_line != 0.0 {
            errors.push(format!(
                "{path}.l_field_line must be 0 unless topology == series_rectenna"
            ));
        }
        if self.bias_tee_c.is_some() != self.bias_tee_l.is_some() {
            errors.push(format!(
                "{path} bias_tee_c and bias_tee_l must match nullability"
            ));
        }
        if self.bias_tee_c.is_some_and(|v| !v.is_finite() || v <= 0.0) {
            errors.push(format!("{path}.bias_tee_c must be finite and > 0"));
        }
        if self.bias_tee_l.is_some_and(|v| !v.is_finite() || v <= 0.0) {
            errors.push(format!("{path}.bias_tee_l must be finite and > 0"));
        }
        if self.r_load.is_some_and(|v| !v.is_finite() || v <= 0.0) {
            errors.push(format!("{path}.r_load must be finite and > 0"));
        }
        if !self.dc_bias_current.is_finite() {
            errors.push(format!("{path}.dc_bias_current must be finite"));
        }
        if let Some(v) = self.dc_bias_voltage {
            if !v.is_finite() {
                errors.push(format!("{path}.dc_bias_voltage must be finite"));
            }
            if self.dc_bias_current != 0.0 {
                errors.push(format!(
                    "{path}.dc_bias_current (nonzero) is mutually exclusive with dc_bias_voltage"
                ));
            }
        }
        if let Some(p) = self.rf_power_dbm {
            if !p.is_finite() {
                errors.push(format!("{path}.rf_power_dbm must be finite"));
            }
            if !self
                .rf_frequency_hz
                .is_some_and(|f| f.is_finite() && f > 0.0)
            {
                errors.push(format!(
                    "{path}.rf_frequency_hz must be finite and > 0 when rf_power_dbm is set"
                ));
            }
        }
        if !self.rf_phase_rad.is_finite() {
            errors.push(format!("{path}.rf_phase_rad must be finite"));
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VoronoiAxisDistributionIR {
    #[serde(rename = "uniform_3d", alias = "uniform3d")]
    Uniform3d,
    UniformInPlane,
    ConeAroundAxis,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VoronoiParameterFieldIR {
    pub kind: String,
    pub schema_version: String,
    pub object_id: String,
    pub grain_size: f64,
    pub seed: u64,
    pub ms_std: f64,
    pub ku1_mean: f64,
    pub ku1_std: f64,
    pub axis_distribution: VoronoiAxisDistributionIR,
    pub gb_exchange_scale: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cone_angle_rad: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cone_axis: Option<[f64; 3]>,
}

impl VoronoiParameterFieldIR {
    pub fn validate(&self, path: &str, errors: &mut Vec<String>) {
        if self.kind.trim() != "voronoi_granular" {
            errors.push(format!(
                "{path}.kind must be 'voronoi_granular', got '{}'",
                self.kind
            ));
        }
        if self.schema_version.trim() != "voronoi_granular_field.v1" {
            errors.push(format!(
                "{path}.schema_version must be 'voronoi_granular_field.v1', got '{}'",
                self.schema_version
            ));
        }
        if self.object_id.trim().is_empty() {
            errors.push(format!("{path}.object_id must not be empty"));
        }
        if !self.grain_size.is_finite() || self.grain_size <= 0.0 {
            errors.push(format!("{path}.grain_size must be finite and > 0"));
        }
        if !self.ms_std.is_finite() || !(0.0..=0.5).contains(&self.ms_std) {
            errors.push(format!("{path}.ms_std must be finite and in [0.0, 0.5]"));
        }
        if !self.ku1_mean.is_finite() {
            errors.push(format!("{path}.ku1_mean must be finite"));
        }
        if !self.ku1_std.is_finite() || self.ku1_std < 0.0 {
            errors.push(format!("{path}.ku1_std must be finite and >= 0.0"));
        }
        if !self.gb_exchange_scale.is_finite() || !(0.0..=1.0).contains(&self.gb_exchange_scale) {
            errors.push(format!(
                "{path}.gb_exchange_scale must be finite and in [0.0, 1.0]"
            ));
        }
        if let Some(angle) = self.cone_angle_rad {
            if !angle.is_finite() || angle <= 0.0 || angle > std::f64::consts::PI {
                errors.push(format!("{path}.cone_angle_rad must be finite and in (0, pi]"));
            }
        }
        if let Some(axis) = self.cone_axis {
            let norm_sq = axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2];
            if !axis.iter().all(|c| c.is_finite()) || !norm_sq.is_finite() || norm_sq <= 1e-24 {
                errors.push(format!("{path}.cone_axis must be finite with norm > 1e-12"));
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VoronoiRealizationProvenanceIR {
    pub object_id: String,
    pub seed: u64,
    pub grain_size: f64,
    pub grain_count: usize,
    pub gb_exchange_scale: f64,
    pub voronoi_realization_sha256: String,
}

/// Resolved interlayer exchange coupling carrier inside `FdmMultilayerPlanIR`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedFdmInterlayerCouplingIR {
    /// Empty for a scalar law. Otherwise pair-major, one FDM sample or six FEM samples.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub local_samples: Vec<crate::IecSampleIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spacer: Option<crate::ResolvedIecSpacerIR>,
    pub coupling_id: String,
    pub lower_layer_index: u32,
    pub upper_layer_index: u32,
    pub lower_cell_ids: Vec<u32>,
    pub upper_cell_ids: Vec<u32>,
    pub face_areas_m2: Vec<f64>,
    pub j1_j_per_m2: f64,
    pub j2_j_per_m2: f64,
}

/// Resolved static unidirectional + rotatable exchange bias interface inside `FdmMultilayerPlanIR`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedFdmExchangeBiasIR {
    pub id: String,
    pub target_layer_index: u32,
    pub target_cell_ids: Vec<u32>,
    pub face_areas_m2: Vec<f64>,
    pub j_eb_j_per_m2: f64,
    pub k_rot_j_per_m2: f64,
    pub direction_unit: [f64; 3],
}

/// Resolved zero-VCMA interfacial PMA interface inside `FdmMultilayerPlanIR`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedFdmInterfacialAnisotropyIR {
    pub id: String,
    pub target_layer_index: u32,
    pub target_cell_ids: Vec<u32>,
    pub face_areas_m2: Vec<f64>,
    pub k_s_j_per_m2: f64,
    pub normal_unit: [f64; 3],
}

/// Resolved FEM interlayer exchange coupling (`J1, J2`) on packed 1-to-1 `tri3` facet pairs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedFemInterlayerCouplingIR {
    /// Empty for a scalar law. Otherwise pair-major, one FDM sample or six FEM samples.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub local_samples: Vec<crate::IecSampleIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spacer: Option<crate::ResolvedIecSpacerIR>,
    pub coupling_id: String,
    pub marker_name: String,
    pub minus_object_id: String,
    pub plus_object_id: String,
    pub minus_body_marker: u32,
    pub plus_body_marker: u32,
    pub unit_normal: [f64; 3],
    pub minus_facet_nodes: Vec<[u32; 3]>,
    pub plus_facet_nodes: Vec<[u32; 3]>,
    pub facet_areas_m2: Vec<f64>,
    pub j1_j_per_m2: f64,
    pub j2_j_per_m2: f64,
    pub interface_topology_digest: String,
}

/// Resolved FEM static unidirectional + rotatable exchange bias (`J_eb, K_rot`) on packed `tri3` facets.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedFemExchangeBiasIR {
    pub id: String,
    pub marker_name: String,
    pub target_object_id: String,
    pub target_body_marker: u32,
    pub facet_nodes: Vec<[u32; 3]>,
    pub facet_areas_m2: Vec<f64>,
    pub j_eb_j_per_m2: f64,
    pub k_rot_j_per_m2: f64,
    pub direction_unit: [f64; 3],
    pub interface_topology_digest: String,
}

/// Resolved FEM interfacial PMA + VCMA (`K_s0, xi_vcma, t_barrier`) on packed `tri3` facets.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedFemInterfacialAnisotropyIR {
    pub id: String,
    pub marker_name: String,
    pub target_object_id: String,
    pub target_body_marker: u32,
    pub facet_nodes: Vec<[u32; 3]>,
    pub facet_areas_m2: Vec<f64>,
    pub k_s_j_per_m2: f64,
    #[serde(default)]
    pub vcma_xi_j_per_v_m: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub barrier_thickness_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prescribed_delta_phi_v: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel_barrier_id: Option<String>,
    pub normal_unit: [f64; 3],
    pub interface_topology_digest: String,
}

/// Resolved FEM MTJ broken-$H^1$ Robin tunnel barrier descriptor (`Formulation 2A`, Milestone 2.2).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedFemTunnelBarrierIR {
    pub id: String,
    pub marker_name: String,
    pub minus_object_id: String,
    pub plus_object_id: String,
    pub minus_body_marker: u32,
    pub plus_body_marker: u32,
    pub unit_normal: [f64; 3],
    pub minus_facet_nodes: Vec<[u32; 3]>,
    pub plus_facet_nodes: Vec<[u32; 3]>,
    pub facet_areas_m2: Vec<f64>,
    pub g_p_s_per_m2: f64,
    pub g_ap_s_per_m2: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub v_half_v: Option<f64>,
    #[serde(default)]
    pub bdr_c1_p_per_v: f64,
    #[serde(default)]
    pub bdr_c2_p_per_v2: f64,
    #[serde(default)]
    pub bdr_c1_ap_per_v: f64,
    #[serde(default)]
    pub bdr_c2_ap_per_v2: f64,
    #[serde(default)]
    pub torkance_dl_a1: f64,
    #[serde(default)]
    pub torkance_dl_a2: f64,
    #[serde(default)]
    pub torkance_fl_b0: f64,
    #[serde(default)]
    pub torkance_fl_b1: f64,
    #[serde(default)]
    pub torkance_fl_b2: f64,
    pub v_breakdown_v: f64,
    pub breakdown_policy: TunnelBreakdownPolicyIR,
    pub refresh_mode: TunnelRefreshModeIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_epsilon_m: Option<f64>,
    pub barrier_formulation: TunnelBarrierFormulationIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub barrier_spacer_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub barrier_thickness_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub barrier_element_indices: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub barrier_element_facet_indices: Vec<u32>,
    pub reaction_on_reference: bool,
    pub interface_topology_digest: String,
}

/// Resolved FEM MTJ steady broken-$H^1$ Robin tunnel-barrier charge transport descriptor.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedFemMtjTransportIR {
    pub operator_version: String,
    pub engine: String,
    pub tunnel_barriers: Vec<ResolvedFemTunnelBarrierIR>,
    pub conduction_object_ids: Vec<String>,
    pub element_conductivity_spm: Vec<f64>,
    pub minus_terminal_nodes: Vec<u32>,
    pub plus_terminal_nodes: Vec<u32>,
    pub linear_rel_tol: f64,
    pub linear_max_iters: u32,
    pub newton_rel_tol: f64,
    pub newton_max_iters: u32,
    #[serde(default)]
    pub minus_terminal_potential_v: f64,
    #[serde(default)]
    pub plus_terminal_potential_v: f64,
    #[serde(default)]
    pub enable_interface_stt: bool,
    #[serde(default)]
    pub bind_vcma_voltage_view: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_circuit: Option<ResolvedFdmExternalCircuitIR>,
    #[serde(default)]
    pub oersted: ResolvedFdmMtjOerstedIR,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub provenance_identifiers: Vec<String>,
}

/// Aggregated Milestone 2.1 resolved FEM MTJ interface bundle carried on `FemPlanIR` and `FemEigenPlanIR`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ResolvedFemMtjInterfacesIR {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interlayer_couplings: Vec<ResolvedFemInterlayerCouplingIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exchange_bias_interfaces: Vec<ResolvedFemExchangeBiasIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interfacial_anisotropies: Vec<ResolvedFemInterfacialAnisotropyIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ms_element_field: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a_element_field: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_consistent_mass: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel_transport: Option<ResolvedFemMtjTransportIR>,
}

impl ResolvedFemMtjInterfacesIR {
    pub fn is_empty(&self) -> bool {
        self.interlayer_couplings.is_empty()
            && self.exchange_bias_interfaces.is_empty()
            && self.interfacial_anisotropies.is_empty()
            && self.ms_element_field.is_none()
            && self.a_element_field.is_none()
            && self.tunnel_transport.is_none()
    }
}

/// Default metallic conductivity [S/m] assigned when an MTJ multilayer stack
/// enables tunnel transport without an explicit per-layer `CurrentTransport`
/// material conductivity override (typical CoFeB/CoFeSiB ~100 uOhm*cm).
pub const DEFAULT_MTJ_METAL_CONDUCTIVITY_SPM: f64 = 1.0e6;

/// Resolved vertical terminal lead closure policy for dynamic multilayer Oersted.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum MtjOerstedLeadClosureIR {
    None,
    #[default]
    SemiInfiniteZ,
}

/// Analytic flat-strip elevated field-line transfer model (docs/physics/1030 Eq. 147).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedFdmMtjAnalyticFieldLineStripIR {
    pub width_m: f64,
    pub height_m: f64,
    pub direction_unit: [f64; 3],
}

/// Unit-current elevated field-line magnetic transfer basis `h_FL(r)` [m^-1].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ResolvedFdmMtjFieldLineBasisIR {
    /// Projected from a `0950` `SolvedAntennaDrive` onto each magnetic layer at setup.
    SolvedAntennaDrive {
        drive_id: String,
        projection_ref: String,
        port_mode_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        projected_per_layer_m_inv: Option<Vec<Vec<[f64; 3]>>>,
    },
    /// Analytic flat-strip transfer factor `h_FL = (1/(pi*w))*atan(w/(2*h)) * direction_unit`.
    AnalyticStrip(ResolvedFdmMtjAnalyticFieldLineStripIR),
    /// Pre-sampled per-magnetic-layer unit-current basis `h_FL(r)` [m^-1].
    PrecomputedPerLayer {
        basis_per_layer_m_inv: Vec<Vec<[f64; 3]>>,
    },
}

/// Conducting layer inside the resolved variable-`dz` multilayer FVM charge stack.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedFdmMtjChargeLayerIR {
    pub layer_id: String,
    pub object_id: String,
    /// Index into `FdmMultilayerPlanIR.layers`, or `None` for non-magnetic metallic spacers/leads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub magnetic_layer_index: Option<u32>,
    pub native_grid: [u32; 3],
    pub native_cell_size: [f64; 3],
    pub native_origin: [f64; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_mask: Option<Vec<bool>>,
    pub sigma_scalar_spm: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sigma_cell_spm: Option<Vec<f64>>,
}

/// Resolved MgO tunnel barrier + `InterfaceCppSTT` descriptor inside `FdmMultilayerPlanIR`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedFdmTunnelBarrierIR {
    pub id: String,
    pub lower_charge_layer_index: u32,
    pub upper_charge_layer_index: u32,
    pub lower_mag_layer_index: u32,
    pub upper_mag_layer_index: u32,
    pub lower_cell_ids: Vec<u32>,
    pub upper_cell_ids: Vec<u32>,
    pub face_areas_m2: Vec<f64>,
    pub g_p_s_per_m2: f64,
    pub g_ap_s_per_m2: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub v_half_v: Option<f64>,
    #[serde(default)]
    pub bdr_c1_p_per_v: f64,
    #[serde(default)]
    pub bdr_c2_p_per_v2: f64,
    #[serde(default)]
    pub bdr_c1_ap_per_v: f64,
    #[serde(default)]
    pub bdr_c2_ap_per_v2: f64,
    #[serde(default)]
    pub torkance_dl_a1: f64,
    #[serde(default)]
    pub torkance_dl_a2: f64,
    #[serde(default)]
    pub torkance_fl_b0: f64,
    #[serde(default)]
    pub torkance_fl_b1: f64,
    #[serde(default)]
    pub torkance_fl_b2: f64,
    pub v_breakdown_v: f64,
    pub breakdown_policy: TunnelBreakdownPolicyIR,
    pub refresh_mode: TunnelRefreshModeIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_epsilon_m: Option<f64>,
    pub barrier_formulation: TunnelBarrierFormulationIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub barrier_thickness_m: Option<f64>,
    pub reaction_on_reference: bool,
    pub enable_stt: bool,
    pub stack_normal_unit: [f64; 3],
}

/// Live VCMA binding connecting an `interfacial_anisotropies[ipma_index]` entry
/// to per-face barrier voltage drops of `tunnel_barriers[tunnel_barrier_index]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedFdmMtjVcmaBindingIR {
    pub ipma_index: u32,
    pub tunnel_barrier_index: u32,
    pub vcma_xi_j_per_v_m: f64,
    pub barrier_thickness_m: f64,
    pub ipma_to_barrier_face_map: Vec<u32>,
}

/// Resolved dynamic pillar + elevated field-line Oersted configuration.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ResolvedFdmMtjOerstedIR {
    pub enabled: bool,
    #[serde(default)]
    pub lead_closure: MtjOerstedLeadClosureIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_line_basis: Option<ResolvedFdmMtjFieldLineBasisIR>,
}

/// Complete resolved variable-`dz` multilayer charge/tunnel/VCMA/STT/Oersted plan.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedFdmMtjTransportPlanIR {
    pub charge_layers: Vec<ResolvedFdmMtjChargeLayerIR>,
    pub tunnel_barriers: Vec<ResolvedFdmTunnelBarrierIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vcma_bindings: Vec<ResolvedFdmMtjVcmaBindingIR>,
    pub bottom_terminal_layer_index: u32,
    pub top_terminal_layer_index: u32,
    pub bottom_terminal_cells: Vec<u32>,
    pub top_terminal_cells: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interlayer_contact_resistance_ohm_m2: Vec<f64>,
    pub cg_rel_tol: f64,
    pub flux_balance_tol: f64,
    pub cg_max_iters: u32,
    pub newton_max_iters: u32,
    #[serde(default)]
    pub oersted: ResolvedFdmMtjOerstedIR,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub provenance_identifiers: Vec<String>,
}

/// DC source mode for resolved `ExternalCircuit` DAE execution.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum MtjDcSourceKindIR {
    #[default]
    None,
    Current,
    Voltage,
}

/// Resolved stage-coupled `ExternalCircuit` DAE descriptor inside `FdmMultilayerPlanIR`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedFdmExternalCircuitIR {
    pub id: String,
    pub topology: ExternalCircuitTopologyIR,
    pub tunnel_barrier_index: u32,
    pub tunnel_barrier_id: String,
    pub top_terminal_id: String,
    pub bottom_terminal_id: String,
    pub dc_source_kind: MtjDcSourceKindIR,
    pub dc_bias_si: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dc_envelope: Option<crate::TimeEnvelopeIR>,
    pub rf_enabled: bool,
    pub z0_ohm: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rf_power_dbm: Option<f64>,
    pub rf_v_th_peak_v: f64,
    pub rf_frequency_hz: f64,
    pub rf_phase_rad: f64,
    pub r_series_ohm: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r_shunt_ohm: Option<f64>,
    pub c_pad_f: f64,
    pub l_field_line_h: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bias_tee_c_f: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bias_tee_l_h: Option<f64>,
    pub ideal_bias_tee: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r_load_ohm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_line_ext_current_a: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_line_ext_envelope: Option<crate::TimeEnvelopeIR>,
    pub newton_tol_v: f64,
    pub newton_max_iters: u32,
}

/// Parsed view of `ExternalCircuitIR.field_line_drive` JSON metadata.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedFieldLineDriveIR {
    pub drive_id: Option<String>,
    pub analytic_strip: Option<ResolvedFdmMtjAnalyticFieldLineStripIR>,
    pub has_independent_waveform: bool,
    pub peak_current_a: Option<f64>,
    pub envelope: Option<crate::TimeEnvelopeIR>,
}

impl ExternalCircuitIR {
    /// Parse the optional `field_line_drive` payload into a deterministic typed descriptor.
    pub fn parse_field_line_drive(&self) -> Result<Option<ParsedFieldLineDriveIR>, String> {
        let Some(raw) = self.field_line_drive.as_ref() else {
            return Ok(None);
        };
        if raw.is_null() {
            return Ok(None);
        }
        if let Some(drive_id) = raw.as_str() {
            if drive_id.trim().is_empty() {
                return Err("field_line_drive string ID must not be empty".to_string());
            }
            return Ok(Some(ParsedFieldLineDriveIR {
                drive_id: Some(drive_id.to_string()),
                analytic_strip: None,
                has_independent_waveform: false,
                peak_current_a: None,
                envelope: None,
            }));
        }
        let Some(obj) = raw.as_object() else {
            return Err("field_line_drive must be a string drive ID or JSON object".to_string());
        };
        let kind = obj.get("kind").and_then(Value::as_str);
        let drive_id = obj
            .get("drive_id")
            .or_else(|| obj.get("solved_antenna_drive_id"))
            .or_else(|| obj.get("id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let analytic_strip = if kind == Some("analytic_strip") {
            let width_m = obj
                .get("width_m")
                .and_then(Value::as_f64)
                .ok_or_else(|| "field_line_drive.analytic_strip requires width_m".to_string())?;
            let height_m = obj
                .get("height_m")
                .and_then(Value::as_f64)
                .ok_or_else(|| "field_line_drive.analytic_strip requires height_m".to_string())?;
            if !width_m.is_finite() || width_m <= 0.0 || !height_m.is_finite() || height_m <= 0.0 {
                return Err(
                    "field_line_drive.analytic_strip width_m and height_m must be finite and > 0"
                        .to_string(),
                );
            }
            let dir_raw = obj
                .get("direction")
                .or_else(|| obj.get("direction_unit"))
                .and_then(Value::as_array)
                .map(|arr| {
                    if arr.len() != 3 {
                        return Err(
                            "field_line_drive.analytic_strip direction must have 3 elements"
                                .to_string(),
                        );
                    }
                    let mut v = [0.0; 3];
                    for i in 0..3 {
                        v[i] = arr[i].as_f64().ok_or_else(|| {
                            "field_line_drive.analytic_strip direction must be numeric".to_string()
                        })?;
                    }
                    Ok(v)
                })
                .transpose()?
                .unwrap_or([0.0, 1.0, 0.0]);
            let norm = (dir_raw[0] * dir_raw[0] + dir_raw[1] * dir_raw[1] + dir_raw[2] * dir_raw[2])
                .sqrt();
            if !norm.is_finite() || norm <= 1.0e-12 {
                return Err(
                    "field_line_drive.analytic_strip direction must be finite non-zero".to_string(),
                );
            }
            Some(ResolvedFdmMtjAnalyticFieldLineStripIR {
                width_m,
                height_m,
                direction_unit: [dir_raw[0] / norm, dir_raw[1] / norm, dir_raw[2] / norm],
            })
        } else {
            None
        };
        if drive_id.is_none() && analytic_strip.is_none() {
            return Err(
                "field_line_drive must specify drive_id/id or kind='analytic_strip'".to_string(),
            );
        }
        let peak_current_a = obj
            .get("peak_current_a")
            .or_else(|| obj.get("current_a"))
            .and_then(Value::as_f64);
        if peak_current_a.is_some_and(|v| !v.is_finite()) {
            return Err("field_line_drive current_a must be finite".to_string());
        }
        let raw_env = obj
            .get("time_envelope")
            .or_else(|| obj.get("envelope"))
            .or_else(|| obj.get("waveform"))
            .filter(|v| !v.is_null());
        let has_independent_waveform = raw_env.is_some() || peak_current_a.is_some();
        let envelope = raw_env
            .map(|v| parse_field_line_time_envelope(v))
            .transpose()?;
        Ok(Some(ParsedFieldLineDriveIR {
            drive_id,
            analytic_strip,
            has_independent_waveform,
            peak_current_a,
            envelope,
        }))
    }
}

/// Convert a [`crate::TimeDependenceIR`] waveform to an equivalent unit-peak [`crate::TimeEnvelopeIR`].
pub fn time_dependence_to_envelope(dep: crate::TimeDependenceIR) -> crate::TimeEnvelopeIR {
    match dep {
        crate::TimeDependenceIR::Constant => crate::TimeEnvelopeIR::Constant { value: 1.0 },
        crate::TimeDependenceIR::Sinusoidal {
            frequency_hz,
            phase_rad,
            offset,
        } => crate::TimeEnvelopeIR::Sinusoidal {
            amplitude: 1.0,
            frequency_hz,
            phase_rad,
            offset,
        },
        crate::TimeDependenceIR::Pulse { t_on, t_off } => crate::TimeEnvelopeIR::Pulse {
            amplitude: 1.0,
            t_on_s: t_on,
            t_off_s: t_off,
        },
        crate::TimeDependenceIR::PiecewiseLinear { points } => {
            crate::TimeEnvelopeIR::PiecewiseLinear {
                points: points
                    .into_iter()
                    .map(|p| crate::TimeEnvelopePointIR {
                        time_s: p[0],
                        value: p[1],
                    })
                    .collect(),
            }
        }
        crate::TimeDependenceIR::SincPulse {
            cutoff_hz,
            t0,
            amplitude,
        } => crate::TimeEnvelopeIR::Sinc {
            amplitude,
            center_s: t0,
            bandwidth_hz: cutoff_hz,
            offset: 0.0,
        },
    }
}

fn parse_field_line_time_envelope(value: &Value) -> Result<crate::TimeEnvelopeIR, String> {
    if let Ok(env) = serde_json::from_value::<crate::TimeEnvelopeIR>(value.clone()) {
        return Ok(env);
    }
    serde_json::from_value::<crate::TimeDependenceIR>(value.clone())
        .map(time_dependence_to_envelope)
        .map_err(|err| format!("invalid field_line_drive time_envelope: {err}"))
}

fn default_true() -> bool {
    true
}

fn default_top_terminal() -> String {
    "top".to_string()
}

fn default_bottom_terminal() -> String {
    "bottom".to_string()
}

fn default_z0() -> f64 {
    50.0
}

fn validate_unit_vector3(path: &str, vec: [f64; 3], errors: &mut Vec<String>) {
    if !vec.into_iter().all(f64::is_finite) {
        errors.push(format!("{path} must contain finite components"));
        return;
    }
    let norm = (vec[0] * vec[0] + vec[1] * vec[1] + vec[2] * vec[2]).sqrt();
    if !norm.is_finite() || norm <= 1.0e-12 {
        errors.push(format!("{path} must not be the zero vector"));
    }
}
