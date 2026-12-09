use crate::UnsupportedAuthoringRecord;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

fn default_true() -> bool {
    true
}

fn default_eb_schema_version() -> String {
    "mtj_exchange_bias.v1".to_string()
}

fn default_eb_formula_version() -> String {
    "exchange_bias_unidirectional.fullmag.v1".to_string()
}

fn default_ipma_schema_version() -> String {
    "mtj_interfacial_anisotropy.v1".to_string()
}

fn default_ipma_formula_version() -> String {
    "interfacial_pma_vcma.fullmag.v1".to_string()
}

fn default_tb_schema_version() -> String {
    "mtj_tunnel_barrier.v1".to_string()
}

fn default_tb_formula_version() -> String {
    "tunnel_barrier_bdr_torkance.fullmag.v1".to_string()
}

fn default_circ_schema_version() -> String {
    "mtj_external_circuit.v1".to_string()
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

fn default_v_breakdown() -> f64 {
    1.5
}

fn default_voronoi_kind() -> String {
    "voronoi_granular".to_string()
}

fn default_voronoi_schema_version() -> String {
    "voronoi_granular_field.v1".to_string()
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SceneBoxFaceSelector {
    Top,
    Bottom,
    Left,
    Right,
    Front,
    Back,
}

impl From<SceneBoxFaceSelector> for fullmag_ir::BoxFaceSelectorIR {
    fn from(value: SceneBoxFaceSelector) -> Self {
        match value {
            SceneBoxFaceSelector::Top => Self::Top,
            SceneBoxFaceSelector::Bottom => Self::Bottom,
            SceneBoxFaceSelector::Left => Self::Left,
            SceneBoxFaceSelector::Right => Self::Right,
            SceneBoxFaceSelector::Front => Self::Front,
            SceneBoxFaceSelector::Back => Self::Back,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SceneAxialCapSelector {
    Top,
    Bottom,
}

impl From<SceneAxialCapSelector> for fullmag_ir::AxialCapSelectorIR {
    fn from(value: SceneAxialCapSelector) -> Self {
        match value {
            SceneAxialCapSelector::Top => Self::Top,
            SceneAxialCapSelector::Bottom => Self::Bottom,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SceneMultilayerAxis {
    X,
    Y,
    Z,
}

impl From<SceneMultilayerAxis> for fullmag_ir::MultilayerAxisIR {
    fn from(value: SceneMultilayerAxis) -> Self {
        match value {
            SceneMultilayerAxis::X => Self::X,
            SceneMultilayerAxis::Y => Self::Y,
            SceneMultilayerAxis::Z => Self::Z,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SceneSurfaceSelector {
    BoxFace {
        object_id: String,
        face: SceneBoxFaceSelector,
    },
    AxialCap {
        object_id: String,
        cap: SceneAxialCapSelector,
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
        axis: SceneMultilayerAxis,
    },
}

impl SceneSurfaceSelector {
    pub fn to_ir(&self) -> fullmag_ir::SurfaceSelectorIR {
        match self {
            Self::BoxFace { object_id, face } => fullmag_ir::SurfaceSelectorIR::BoxFace {
                object_id: object_id.clone(),
                face: (*face).into(),
            },
            Self::AxialCap { object_id, cap } => fullmag_ir::SurfaceSelectorIR::AxialCap {
                object_id: object_id.clone(),
                cap: (*cap).into(),
            },
            Self::InterfaceMarker {
                marker_name,
                minus_object_id,
                plus_object_id,
                normal,
            } => fullmag_ir::SurfaceSelectorIR::InterfaceMarker {
                marker_name: marker_name.clone(),
                minus_object_id: minus_object_id.clone(),
                plus_object_id: plus_object_id.clone(),
                normal: *normal,
            },
            Self::MultilayerFacePair {
                lower_object_id,
                upper_object_id,
                axis,
            } => fullmag_ir::SurfaceSelectorIR::MultilayerFacePair {
                lower_object_id: lower_object_id.clone(),
                upper_object_id: upper_object_id.clone(),
                axis: (*axis).into(),
            },
        }
    }

    pub fn referenced_object_ids(&self) -> Vec<&str> {
        match self {
            Self::BoxFace { object_id, .. } | Self::AxialCap { object_id, .. } => {
                vec![object_id.as_str()]
            }
            Self::InterfaceMarker {
                minus_object_id,
                plus_object_id,
                ..
            } => {
                if minus_object_id == plus_object_id {
                    vec![minus_object_id.as_str()]
                } else {
                    vec![minus_object_id.as_str(), plus_object_id.as_str()]
                }
            }
            Self::MultilayerFacePair {
                lower_object_id,
                upper_object_id,
                ..
            } => {
                if lower_object_id == upper_object_id {
                    vec![lower_object_id.as_str()]
                } else {
                    vec![lower_object_id.as_str(), upper_object_id.as_str()]
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SceneExchangeBiasAfModel {
    #[default]
    StaticUnidirectional,
    MauriDomainWall,
    GranularThermalAf,
}

impl From<SceneExchangeBiasAfModel> for fullmag_ir::ExchangeBiasAfModelIR {
    fn from(value: SceneExchangeBiasAfModel) -> Self {
        match value {
            SceneExchangeBiasAfModel::StaticUnidirectional => Self::StaticUnidirectional,
            SceneExchangeBiasAfModel::MauriDomainWall => Self::MauriDomainWall,
            SceneExchangeBiasAfModel::GranularThermalAf => Self::GranularThermalAf,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct KnownSceneExchangeBiasInterface {
    pub id: String,
    #[serde(default = "default_eb_schema_version")]
    pub schema_version: String,
    #[serde(default = "default_eb_formula_version")]
    pub formula_version: String,
    pub surface_selector: SceneSurfaceSelector,
    #[serde(rename = "J_eb")]
    pub j_eb: f64,
    #[serde(rename = "K_rot", default)]
    pub k_rot: f64,
    pub direction: [f64; 3],
    #[serde(default)]
    pub af_model: SceneExchangeBiasAfModel,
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
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl KnownSceneExchangeBiasInterface {
    pub fn to_ir(&self) -> fullmag_ir::ExchangeBiasInterfaceIR {
        fullmag_ir::ExchangeBiasInterfaceIR {
            id: self.id.clone(),
            schema_version: self.schema_version.clone(),
            formula_version: self.formula_version.clone(),
            surface_selector: self.surface_selector.to_ir(),
            j_eb: self.j_eb,
            k_rot: self.k_rot,
            direction: self.direction,
            af_model: self.af_model.into(),
            af_thickness_m: self.af_thickness_m,
            af_anisotropy_j_per_m3: self.af_anisotropy_j_per_m3,
            af_grain_size_m: self.af_grain_size_m,
            af_seed: self.af_seed,
            enabled: self.enabled,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, ToSchema)]
#[serde(untagged)]
pub enum SceneExchangeBiasInterface {
    Known(KnownSceneExchangeBiasInterface),
    Unsupported(UnsupportedAuthoringRecord),
}

impl SceneExchangeBiasInterface {
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Known(entry) => Some(entry.id.as_str()),
            Self::Unsupported(record) => record.payload.get("id").and_then(Value::as_str),
        }
    }

    pub fn known(&self) -> Option<&KnownSceneExchangeBiasInterface> {
        match self {
            Self::Known(entry) => Some(entry),
            Self::Unsupported(_) => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct KnownSceneInterfacialAnisotropy {
    pub id: String,
    #[serde(default = "default_ipma_schema_version")]
    pub schema_version: String,
    #[serde(default = "default_ipma_formula_version")]
    pub formula_version: String,
    pub surface_selector: SceneSurfaceSelector,
    #[serde(rename = "K_s")]
    pub k_s: f64,
    #[serde(default)]
    pub vcma_xi: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub barrier_thickness: Option<f64>,
    pub normal: [f64; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel_barrier_id: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl KnownSceneInterfacialAnisotropy {
    pub fn to_ir(&self) -> fullmag_ir::InterfacialAnisotropyIR {
        fullmag_ir::InterfacialAnisotropyIR {
            id: self.id.clone(),
            schema_version: self.schema_version.clone(),
            formula_version: self.formula_version.clone(),
            surface_selector: self.surface_selector.to_ir(),
            k_s: self.k_s,
            vcma_xi: self.vcma_xi,
            barrier_thickness: self.barrier_thickness,
            normal: self.normal,
            tunnel_barrier_id: self.tunnel_barrier_id.clone(),
            enabled: self.enabled,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, ToSchema)]
#[serde(untagged)]
pub enum SceneInterfacialAnisotropy {
    Known(KnownSceneInterfacialAnisotropy),
    Unsupported(UnsupportedAuthoringRecord),
}

impl SceneInterfacialAnisotropy {
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Known(entry) => Some(entry.id.as_str()),
            Self::Unsupported(record) => record.payload.get("id").and_then(Value::as_str),
        }
    }

    pub fn known(&self) -> Option<&KnownSceneInterfacialAnisotropy> {
        match self {
            Self::Known(entry) => Some(entry),
            Self::Unsupported(_) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SceneTunnelBarrierFormulation {
    #[default]
    BrokenH1Robin,
    VolumetricEffectiveSigma,
}

impl From<SceneTunnelBarrierFormulation> for fullmag_ir::TunnelBarrierFormulationIR {
    fn from(value: SceneTunnelBarrierFormulation) -> Self {
        match value {
            SceneTunnelBarrierFormulation::BrokenH1Robin => Self::BrokenH1Robin,
            SceneTunnelBarrierFormulation::VolumetricEffectiveSigma => {
                Self::VolumetricEffectiveSigma
            }
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SceneTunnelRefreshMode {
    #[default]
    PerRkStage,
    UnitBiasLinearScaling,
    MagnetizationThreshold,
}

impl From<SceneTunnelRefreshMode> for fullmag_ir::TunnelRefreshModeIR {
    fn from(value: SceneTunnelRefreshMode) -> Self {
        match value {
            SceneTunnelRefreshMode::PerRkStage => Self::PerRkStage,
            SceneTunnelRefreshMode::UnitBiasLinearScaling => Self::UnitBiasLinearScaling,
            SceneTunnelRefreshMode::MagnetizationThreshold => Self::MagnetizationThreshold,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SceneTunnelBreakdownPolicy {
    #[default]
    AbortStage,
    WarnAndRecord,
}

impl From<SceneTunnelBreakdownPolicy> for fullmag_ir::TunnelBreakdownPolicyIR {
    fn from(value: SceneTunnelBreakdownPolicy) -> Self {
        match value {
            SceneTunnelBreakdownPolicy::AbortStage => Self::AbortStage,
            SceneTunnelBreakdownPolicy::WarnAndRecord => Self::WarnAndRecord,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct KnownSceneTunnelBarrier {
    pub id: String,
    #[serde(default = "default_tb_schema_version")]
    pub schema_version: String,
    #[serde(default = "default_tb_formula_version")]
    pub formula_version: String,
    pub surface_selector: SceneSurfaceSelector,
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
    #[serde(default = "default_v_breakdown")]
    pub v_breakdown: f64,
    #[serde(default)]
    pub breakdown_policy: SceneTunnelBreakdownPolicy,
    #[serde(default)]
    pub refresh_mode: SceneTunnelRefreshMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_epsilon_m: Option<f64>,
    #[serde(default)]
    pub barrier_formulation: SceneTunnelBarrierFormulation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub barrier_thickness_m: Option<f64>,
    #[serde(default = "default_true")]
    pub reaction_on_reference: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl KnownSceneTunnelBarrier {
    pub fn to_ir(&self) -> fullmag_ir::TunnelBarrierInterfaceIR {
        fullmag_ir::TunnelBarrierInterfaceIR {
            id: self.id.clone(),
            schema_version: self.schema_version.clone(),
            formula_version: self.formula_version.clone(),
            surface_selector: self.surface_selector.to_ir(),
            ra_p: self.ra_p,
            tmr_0: self.tmr_0,
            g_p: self.g_p,
            g_ap: self.g_ap,
            v_half: self.v_half,
            bdr_c1_p: self.bdr_c1_p,
            bdr_c2_p: self.bdr_c2_p,
            bdr_c1_ap: self.bdr_c1_ap,
            bdr_c2_ap: self.bdr_c2_ap,
            torkance_dl_a1: self.torkance_dl_a1,
            torkance_dl_a2: self.torkance_dl_a2,
            torkance_fl_b0: self.torkance_fl_b0,
            torkance_fl_b1: self.torkance_fl_b1,
            torkance_fl_b2: self.torkance_fl_b2,
            v_breakdown: self.v_breakdown,
            breakdown_policy: self.breakdown_policy.into(),
            refresh_mode: self.refresh_mode.into(),
            refresh_epsilon_m: self.refresh_epsilon_m,
            barrier_formulation: self.barrier_formulation.into(),
            barrier_thickness_m: self.barrier_thickness_m,
            reaction_on_reference: self.reaction_on_reference,
            enabled: self.enabled,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, ToSchema)]
#[serde(untagged)]
pub enum SceneTunnelBarrier {
    Known(KnownSceneTunnelBarrier),
    Unsupported(UnsupportedAuthoringRecord),
}

impl SceneTunnelBarrier {
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Known(entry) => Some(entry.id.as_str()),
            Self::Unsupported(record) => record.payload.get("id").and_then(Value::as_str),
        }
    }

    pub fn known(&self) -> Option<&KnownSceneTunnelBarrier> {
        match self {
            Self::Known(entry) => Some(entry),
            Self::Unsupported(_) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SceneExternalCircuitTopology {
    #[default]
    FourTerminal,
    TwoTerminalWithFieldLine,
    SeriesRectenna,
}

impl From<SceneExternalCircuitTopology> for fullmag_ir::ExternalCircuitTopologyIR {
    fn from(value: SceneExternalCircuitTopology) -> Self {
        match value {
            SceneExternalCircuitTopology::FourTerminal => Self::FourTerminal,
            SceneExternalCircuitTopology::TwoTerminalWithFieldLine => {
                Self::TwoTerminalWithFieldLine
            }
            SceneExternalCircuitTopology::SeriesRectenna => Self::SeriesRectenna,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct KnownSceneExternalCircuit {
    pub id: String,
    #[serde(default = "default_circ_schema_version")]
    pub schema_version: String,
    pub topology: SceneExternalCircuitTopology,
    #[serde(default)]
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
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl KnownSceneExternalCircuit {
    pub fn to_ir(&self) -> fullmag_ir::ExternalCircuitIR {
        fullmag_ir::ExternalCircuitIR {
            id: self.id.clone(),
            schema_version: self.schema_version.clone(),
            topology: self.topology.into(),
            tunnel_barrier_id: self.tunnel_barrier_id.clone(),
            top_terminal_id: self.top_terminal_id.clone(),
            bottom_terminal_id: self.bottom_terminal_id.clone(),
            z0: self.z0,
            r_series: self.r_series,
            r_shunt: self.r_shunt,
            c_pad: self.c_pad,
            l_field_line: self.l_field_line,
            bias_tee_c: self.bias_tee_c,
            bias_tee_l: self.bias_tee_l,
            r_load: self.r_load,
            dc_bias_current: self.dc_bias_current,
            dc_bias_voltage: self.dc_bias_voltage,
            dc_envelope: self.dc_envelope.clone(),
            rf_power_dbm: self.rf_power_dbm,
            rf_frequency_hz: self.rf_frequency_hz,
            rf_phase_rad: self.rf_phase_rad,
            field_line_drive: self.field_line_drive.clone(),
            enabled: self.enabled,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, ToSchema)]
#[serde(untagged)]
pub enum SceneExternalCircuit {
    Known(KnownSceneExternalCircuit),
    Unsupported(UnsupportedAuthoringRecord),
}

impl SceneExternalCircuit {
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Known(entry) => Some(entry.id.as_str()),
            Self::Unsupported(record) => record.payload.get("id").and_then(Value::as_str),
        }
    }

    pub fn known(&self) -> Option<&KnownSceneExternalCircuit> {
        match self {
            Self::Known(entry) => Some(entry),
            Self::Unsupported(_) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SceneVoronoiAxisDistribution {
    Uniform3d,
    UniformInPlane,
    ConeAroundAxis,
}

impl From<SceneVoronoiAxisDistribution> for fullmag_ir::VoronoiAxisDistributionIR {
    fn from(value: SceneVoronoiAxisDistribution) -> Self {
        match value {
            SceneVoronoiAxisDistribution::Uniform3d => Self::Uniform3d,
            SceneVoronoiAxisDistribution::UniformInPlane => Self::UniformInPlane,
            SceneVoronoiAxisDistribution::ConeAroundAxis => Self::ConeAroundAxis,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, ToSchema)]
pub struct SceneVoronoiParameterField {
    #[serde(default = "default_voronoi_kind")]
    pub kind: String,
    #[serde(default = "default_voronoi_schema_version")]
    pub schema_version: String,
    pub object_id: String,
    pub grain_size: f64,
    pub seed: u64,
    pub ms_std: f64,
    pub ku1_mean: f64,
    pub ku1_std: f64,
    pub axis_distribution: SceneVoronoiAxisDistribution,
    pub gb_exchange_scale: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cone_angle_rad: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cone_axis: Option<[f64; 3]>,
}

impl SceneVoronoiParameterField {
    pub fn to_ir(&self) -> fullmag_ir::VoronoiParameterFieldIR {
        fullmag_ir::VoronoiParameterFieldIR {
            kind: self.kind.clone(),
            schema_version: self.schema_version.clone(),
            object_id: self.object_id.clone(),
            grain_size: self.grain_size,
            seed: self.seed,
            ms_std: self.ms_std,
            ku1_mean: self.ku1_mean,
            ku1_std: self.ku1_std,
            axis_distribution: self.axis_distribution.into(),
            gb_exchange_scale: self.gb_exchange_scale,
            cone_angle_rad: self.cone_angle_rad,
            cone_axis: self.cone_axis,
        }
    }
}
