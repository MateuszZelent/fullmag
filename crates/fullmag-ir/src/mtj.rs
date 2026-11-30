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
}

/// Resolved interlayer exchange coupling carrier inside `FdmMultilayerPlanIR`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedFdmInterlayerCouplingIR {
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
