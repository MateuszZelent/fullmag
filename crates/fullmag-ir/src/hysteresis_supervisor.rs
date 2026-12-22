#![allow(non_snake_case)]

use serde::{Deserialize, Serialize};

pub const HYSTERESIS_SUPERVISOR_REGIME_ZERO_K: &str = "deterministic_zero_k";
pub const HYSTERESIS_SUPERVISOR_REGIME_ISOTHERMAL: &str = "finite_temperature_isothermal";
pub const HYSTERESIS_SUPERVISOR_REGIME_NON_CONSERVATIVE: &str = "non_conservative_spin_torque";

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum HysteresisSupervisorModeIR {
    #[default]
    Off,
    Conservative,
    Auto,
    PbcRealistic,
    Custom,
}

impl HysteresisSupervisorModeIR {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Conservative => "conservative",
            Self::Auto => "auto",
            Self::PbcRealistic => "pbc_realistic",
            Self::Custom => "custom",
        }
    }
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ToolPolicyIR {
    #[default]
    Off,
    Advise,
    Auto,
}

impl ToolPolicyIR {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Advise => "advise",
            Self::Auto => "auto",
        }
    }
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ModelRealismPolicyIR {
    #[default]
    Off,
    Advise,
    PreflightAuto,
    RestartAuto,
}

impl ModelRealismPolicyIR {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Advise => "advise",
            Self::PreflightAuto => "preflight_auto",
            Self::RestartAuto => "restart_auto",
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_tool_auto() -> ToolPolicyIR {
    ToolPolicyIR::Auto
}

fn default_max_dm() -> f64 {
    0.06
}

fn default_max_angle_deg() -> f64 {
    15.0
}

fn default_max_structural_energy_jump_rel() -> f64 {
    0.10
}

fn default_flat_dm() -> f64 {
    0.004
}

fn default_flat_chi_per_mT() -> f64 {
    0.001
}

fn default_flat_streak() -> u32 {
    3
}

fn default_grow_factor() -> f64 {
    1.6
}

fn default_shrink_factor() -> f64 {
    0.5
}

fn default_rollback_depth() -> u32 {
    2
}

fn default_preserve_exact_fields_mT() -> Vec<f64> {
    vec![0.0]
}

fn default_probe_angle_rad() -> f64 {
    0.02
}

fn default_min_energy_drop_rel() -> f64 {
    1.0e-6
}

fn default_min_energy_drop_abs_j() -> f64 {
    1.0e-22
}

fn default_probe_every_n_locked() -> u32 {
    2
}

fn default_probe_seed() -> u64 {
    1337
}

fn default_thermal_kick_temperature_K() -> f64 {
    150.0
}

fn default_thermal_kick_duration_s() -> f64 {
    50.0e-12
}

fn default_thermal_kick_timestep_s() -> f64 {
    1.0e-13
}

fn default_thermal_kick_seed() -> u64 {
    271_828
}

fn default_isothermal_dwell_time_s() -> f64 {
    500.0e-12
}

fn default_isothermal_average_window_s() -> f64 {
    100.0e-12
}

fn default_isothermal_timestep_s() -> f64 {
    1.0e-13
}

fn default_isothermal_seed() -> u64 {
    42
}

fn default_grains_grain_size_m() -> f64 {
    25.0e-9
}

fn default_grains_seed() -> u64 {
    1337
}

fn default_grains_ms_std_rel() -> f64 {
    0.03
}

fn default_grains_ku1_std_rel() -> f64 {
    0.05
}

fn default_grains_axis_distribution() -> String {
    "cone".to_string()
}

fn default_grains_cone_angle_rad() -> f64 {
    0.05
}

fn default_grains_gb_exchange_scale() -> f64 {
    1.0
}

fn default_nucleation_spot_position_frac() -> [f64; 3] {
    [0.25, 0.25, 0.5]
}

fn default_nucleation_spot_radius_m() -> f64 {
    20.0e-9
}

fn default_nucleation_spot_parameter() -> String {
    "auto".to_string()
}

fn default_nucleation_spot_scale() -> f64 {
    0.85
}

fn default_max_rollbacks_per_branch() -> u32 {
    40
}

fn default_max_probes_per_branch() -> u32 {
    16
}

fn default_max_points_per_branch() -> u32 {
    500
}

fn default_max_restarts() -> u32 {
    1
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AdaptiveFieldStepIR {
    #[serde(default = "default_true")]
    pub enable_shrink: bool,
    #[serde(default = "default_true")]
    pub enable_grow: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_step_mT: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_step_mT: Option<f64>,
    #[serde(default = "default_max_dm")]
    pub max_dm: f64,
    #[serde(default = "default_max_angle_deg")]
    pub max_angle_deg: f64,
    #[serde(default = "default_max_structural_energy_jump_rel")]
    pub max_structural_energy_jump_rel: f64,
    #[serde(default = "default_flat_dm")]
    pub flat_dm: f64,
    #[serde(default = "default_flat_chi_per_mT")]
    pub flat_chi_per_mT: f64,
    #[serde(default = "default_flat_streak")]
    pub flat_streak: u32,
    #[serde(default = "default_grow_factor")]
    pub grow_factor: f64,
    #[serde(default = "default_shrink_factor")]
    pub shrink_factor: f64,
    #[serde(default = "default_rollback_depth")]
    pub rollback_depth: u32,
    #[serde(default = "default_preserve_exact_fields_mT")]
    pub preserve_exact_fields_mT: Vec<f64>,
}

impl Default for AdaptiveFieldStepIR {
    fn default() -> Self {
        Self {
            enable_shrink: true,
            enable_grow: true,
            min_step_mT: None,
            max_step_mT: None,
            max_dm: default_max_dm(),
            max_angle_deg: default_max_angle_deg(),
            max_structural_energy_jump_rel: default_max_structural_energy_jump_rel(),
            flat_dm: default_flat_dm(),
            flat_chi_per_mT: default_flat_chi_per_mT(),
            flat_streak: default_flat_streak(),
            grow_factor: default_grow_factor(),
            shrink_factor: default_shrink_factor(),
            rollback_depth: default_rollback_depth(),
            preserve_exact_fields_mT: default_preserve_exact_fields_mT(),
        }
    }
}

impl AdaptiveFieldStepIR {
    pub fn disabled() -> Self {
        Self {
            enable_shrink: false,
            enable_grow: false,
            ..Self::default()
        }
    }

    pub fn validate(&self, path: &str, errors: &mut Vec<String>) {
        if let Some(min_step) = self.min_step_mT {
            if !min_step.is_finite() || min_step <= 0.0 {
                errors.push(format!("{path}.min_step_mT must be finite and positive"));
            }
        }
        if let Some(max_step) = self.max_step_mT {
            if !max_step.is_finite() || max_step <= 0.0 {
                errors.push(format!("{path}.max_step_mT must be finite and positive"));
            }
        }
        if let (Some(min_step), Some(max_step)) = (self.min_step_mT, self.max_step_mT) {
            if min_step.is_finite() && max_step.is_finite() && min_step > max_step {
                errors.push(format!("{path}.min_step_mT must not exceed max_step_mT"));
            }
        }
        if !self.max_dm.is_finite() || self.max_dm <= 0.0 || self.max_dm > 2.0 {
            errors.push(format!("{path}.max_dm must be finite and in (0.0, 2.0]"));
        }
        if !self.max_angle_deg.is_finite()
            || self.max_angle_deg <= 0.0
            || self.max_angle_deg > 180.0
        {
            errors.push(format!(
                "{path}.max_angle_deg must be finite and in (0.0, 180.0]"
            ));
        }
        if !self.max_structural_energy_jump_rel.is_finite()
            || self.max_structural_energy_jump_rel <= 0.0
        {
            errors.push(format!(
                "{path}.max_structural_energy_jump_rel must be finite and positive"
            ));
        }
        if !self.flat_dm.is_finite() || self.flat_dm <= 0.0 || self.flat_dm > 2.0 {
            errors.push(format!("{path}.flat_dm must be finite and in (0.0, 2.0]"));
        }
        if !self.flat_chi_per_mT.is_finite() || self.flat_chi_per_mT <= 0.0 {
            errors.push(format!("{path}.flat_chi_per_mT must be finite and positive"));
        }
        if self.flat_streak == 0 {
            errors.push(format!("{path}.flat_streak must be >= 1"));
        }
        if !self.grow_factor.is_finite() || self.grow_factor <= 1.0 {
            errors.push(format!("{path}.grow_factor must be finite and > 1.0"));
        }
        if !self.shrink_factor.is_finite()
            || self.shrink_factor <= 0.0
            || self.shrink_factor >= 1.0
        {
            errors.push(format!(
                "{path}.shrink_factor must be finite and in (0.0, 1.0)"
            ));
        }
        if !(1..=4).contains(&self.rollback_depth) {
            errors.push(format!("{path}.rollback_depth must be in 1..=4"));
        }
        for (idx, field) in self.preserve_exact_fields_mT.iter().enumerate() {
            if !field.is_finite() {
                errors.push(format!(
                    "{path}.preserve_exact_fields_mT[{idx}] must be finite"
                ));
            }
        }
    }
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SaddleProbeIR {
    #[serde(default = "default_tool_auto")]
    pub policy: ToolPolicyIR,
    #[serde(default = "default_probe_angle_rad")]
    pub angle_rad: f64,
    #[serde(default = "default_true")]
    pub include_low_k_modes: bool,
    #[serde(default = "default_min_energy_drop_rel")]
    pub min_energy_drop_rel: f64,
    #[serde(default = "default_min_energy_drop_abs_j")]
    pub min_energy_drop_abs_j: f64,
    #[serde(default = "default_probe_every_n_locked")]
    pub probe_every_n_locked: u32,
    #[serde(default = "default_probe_seed")]
    pub seed: u64,
}

impl Default for SaddleProbeIR {
    fn default() -> Self {
        Self {
            policy: default_tool_auto(),
            angle_rad: default_probe_angle_rad(),
            include_low_k_modes: true,
            min_energy_drop_rel: default_min_energy_drop_rel(),
            min_energy_drop_abs_j: default_min_energy_drop_abs_j(),
            probe_every_n_locked: default_probe_every_n_locked(),
            seed: default_probe_seed(),
        }
    }
}

impl SaddleProbeIR {
    pub fn with_policy(policy: ToolPolicyIR) -> Self {
        Self {
            policy,
            ..Self::default()
        }
    }

    pub fn validate(&self, path: &str, errors: &mut Vec<String>) {
        if !self.angle_rad.is_finite()
            || self.angle_rad <= 0.0
            || self.angle_rad > std::f64::consts::FRAC_PI_2
        {
            errors.push(format!("{path}.angle_rad must be finite and in (0, pi/2]"));
        }
        if !self.min_energy_drop_rel.is_finite() || self.min_energy_drop_rel <= 0.0 {
            errors.push(format!(
                "{path}.min_energy_drop_rel must be finite and > 0.0"
            ));
        }
        if !self.min_energy_drop_abs_j.is_finite() || self.min_energy_drop_abs_j < 0.0 {
            errors.push(format!(
                "{path}.min_energy_drop_abs_j must be finite and >= 0.0"
            ));
        }
        if self.probe_every_n_locked == 0 {
            errors.push(format!("{path}.probe_every_n_locked must be >= 1"));
        }
    }
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ThermalKickPolicyIR {
    #[serde(default = "default_tool_auto")]
    pub policy: ToolPolicyIR,
    #[serde(default = "default_thermal_kick_temperature_K")]
    pub temperature_K: f64,
    #[serde(default = "default_thermal_kick_duration_s")]
    pub duration_s: f64,
    #[serde(default = "default_thermal_kick_timestep_s")]
    pub timestep_s: f64,
    #[serde(default = "default_true")]
    pub quench_to_zero_K: bool,
    #[serde(default = "default_thermal_kick_seed")]
    pub seed: u64,
}

impl Default for ThermalKickPolicyIR {
    fn default() -> Self {
        Self {
            policy: default_tool_auto(),
            temperature_K: default_thermal_kick_temperature_K(),
            duration_s: default_thermal_kick_duration_s(),
            timestep_s: default_thermal_kick_timestep_s(),
            quench_to_zero_K: true,
            seed: default_thermal_kick_seed(),
        }
    }
}

impl ThermalKickPolicyIR {
    pub fn with_policy(policy: ToolPolicyIR) -> Self {
        Self {
            policy,
            ..Self::default()
        }
    }

    pub fn validate(&self, path: &str, errors: &mut Vec<String>) {
        if !self.temperature_K.is_finite() || self.temperature_K <= 0.0 {
            errors.push(format!("{path}.temperature_K must be finite and > 0.0"));
        }
        if !self.duration_s.is_finite() || self.duration_s <= 0.0 {
            errors.push(format!("{path}.duration_s must be finite and > 0.0"));
        }
        if !self.timestep_s.is_finite() || self.timestep_s <= 0.0 {
            errors.push(format!("{path}.timestep_s must be finite and > 0.0"));
        }
        if self.duration_s.is_finite()
            && self.timestep_s.is_finite()
            && self.timestep_s > self.duration_s
        {
            errors.push(format!("{path}.timestep_s must not exceed duration_s"));
        }
        if self.policy != ToolPolicyIR::Off && !self.quench_to_zero_K {
            errors.push(format!(
                "{path}.quench_to_zero_K must be true for Mode 1 variational T=0 sweeps"
            ));
        }
    }
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct IsothermalPolicyIR {
    pub temperature_K: f64,
    #[serde(default = "default_isothermal_dwell_time_s")]
    pub dwell_time_s: f64,
    #[serde(default = "default_isothermal_average_window_s")]
    pub average_window_s: f64,
    #[serde(default = "default_isothermal_timestep_s")]
    pub timestep_s: f64,
    #[serde(default = "default_isothermal_seed")]
    pub seed: u64,
}

impl Default for IsothermalPolicyIR {
    fn default() -> Self {
        Self {
            temperature_K: 300.0,
            dwell_time_s: default_isothermal_dwell_time_s(),
            average_window_s: default_isothermal_average_window_s(),
            timestep_s: default_isothermal_timestep_s(),
            seed: default_isothermal_seed(),
        }
    }
}

impl IsothermalPolicyIR {
    pub fn validate(&self, path: &str, errors: &mut Vec<String>) {
        if !self.temperature_K.is_finite() || self.temperature_K <= 0.0 {
            errors.push(format!("{path}.temperature_K must be finite and > 0.0"));
        }
        if !self.dwell_time_s.is_finite() || self.dwell_time_s <= 0.0 {
            errors.push(format!("{path}.dwell_time_s must be finite and > 0.0"));
        }
        if !self.average_window_s.is_finite() || self.average_window_s <= 0.0 {
            errors.push(format!("{path}.average_window_s must be finite and > 0.0"));
        }
        if self.dwell_time_s.is_finite()
            && self.average_window_s.is_finite()
            && self.average_window_s > self.dwell_time_s
        {
            errors.push(format!(
                "{path}.average_window_s must not exceed dwell_time_s"
            ));
        }
        if !self.timestep_s.is_finite() || self.timestep_s <= 0.0 {
            errors.push(format!("{path}.timestep_s must be finite and > 0.0"));
        }
        if self.timestep_s.is_finite()
            && self.average_window_s.is_finite()
            && self.timestep_s > self.average_window_s
        {
            errors.push(format!(
                "{path}.timestep_s must not exceed average_window_s"
            ));
        }
    }
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GrainsPresetIR {
    #[serde(default = "default_grains_grain_size_m")]
    pub grain_size_m: f64,
    #[serde(default = "default_grains_seed")]
    pub seed: u64,
    #[serde(default = "default_grains_ms_std_rel")]
    pub ms_std_rel: f64,
    #[serde(default = "default_grains_ku1_std_rel")]
    pub ku1_std_rel: f64,
    #[serde(default = "default_grains_axis_distribution")]
    pub axis_distribution: String,
    #[serde(default = "default_grains_cone_angle_rad")]
    pub cone_angle_rad: f64,
    #[serde(default = "default_grains_gb_exchange_scale")]
    pub gb_exchange_scale: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_ids: Option<Vec<String>>,
}

impl Default for GrainsPresetIR {
    fn default() -> Self {
        Self {
            grain_size_m: default_grains_grain_size_m(),
            seed: default_grains_seed(),
            ms_std_rel: default_grains_ms_std_rel(),
            ku1_std_rel: default_grains_ku1_std_rel(),
            axis_distribution: default_grains_axis_distribution(),
            cone_angle_rad: default_grains_cone_angle_rad(),
            gb_exchange_scale: default_grains_gb_exchange_scale(),
            object_ids: None,
        }
    }
}

impl GrainsPresetIR {
    pub fn validate(&self, path: &str, errors: &mut Vec<String>) {
        if !self.grain_size_m.is_finite() || self.grain_size_m <= 0.0 {
            errors.push(format!("{path}.grain_size_m must be finite and > 0.0"));
        }
        if !self.ms_std_rel.is_finite() || !(0.0..=0.5).contains(&self.ms_std_rel) {
            errors.push(format!("{path}.ms_std_rel must be finite and in [0.0, 0.5]"));
        }
        if !self.ku1_std_rel.is_finite() || !(0.0..=0.5).contains(&self.ku1_std_rel) {
            errors.push(format!(
                "{path}.ku1_std_rel must be finite and in [0.0, 0.5]"
            ));
        }
        if !matches!(
            self.axis_distribution.as_str(),
            "cone" | "cone_around_axis" | "uniform_3d" | "in_plane" | "uniform_in_plane"
        ) {
            errors.push(format!(
                "{path}.axis_distribution must be 'cone', 'cone_around_axis', 'uniform_3d', 'in_plane', or 'uniform_in_plane'; got '{}'",
                self.axis_distribution
            ));
        }
        if !self.cone_angle_rad.is_finite()
            || self.cone_angle_rad < 0.0
            || self.cone_angle_rad > std::f64::consts::FRAC_PI_2
        {
            errors.push(format!(
                "{path}.cone_angle_rad must be finite and in [0, pi/2]"
            ));
        }
        if !self.gb_exchange_scale.is_finite() || !(0.0..=1.0).contains(&self.gb_exchange_scale) {
            errors.push(format!(
                "{path}.gb_exchange_scale must be finite and in [0.0, 1.0]"
            ));
        }
        if let Some(ids) = &self.object_ids {
            if ids.is_empty() {
                errors.push(format!("{path}.object_ids must not be empty when provided"));
            }
            for (idx, id) in ids.iter().enumerate() {
                if id.trim().is_empty() {
                    errors.push(format!("{path}.object_ids[{idx}] must not be empty"));
                }
            }
        }
    }
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NucleationSpotIR {
    #[serde(default = "default_nucleation_spot_position_frac")]
    pub position_frac: [f64; 3],
    #[serde(default = "default_nucleation_spot_radius_m")]
    pub radius_m: f64,
    #[serde(default = "default_nucleation_spot_parameter")]
    pub parameter: String,
    #[serde(default = "default_nucleation_spot_scale")]
    pub scale: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_id: Option<String>,
}

impl Default for NucleationSpotIR {
    fn default() -> Self {
        Self {
            position_frac: default_nucleation_spot_position_frac(),
            radius_m: default_nucleation_spot_radius_m(),
            parameter: default_nucleation_spot_parameter(),
            scale: default_nucleation_spot_scale(),
            object_id: None,
        }
    }
}

impl NucleationSpotIR {
    pub fn validate(&self, path: &str, errors: &mut Vec<String>) {
        for (axis, frac) in self.position_frac.iter().enumerate() {
            if !frac.is_finite() || !(0.0..=1.0).contains(frac) {
                errors.push(format!(
                    "{path}.position_frac[{axis}] must be finite and in [0.0, 1.0]"
                ));
            }
        }
        if !self.radius_m.is_finite() || self.radius_m <= 0.0 {
            errors.push(format!("{path}.radius_m must be finite and > 0.0"));
        }
        if !matches!(self.parameter.as_str(), "auto" | "ku1" | "ms") {
            errors.push(format!(
                "{path}.parameter must be 'auto', 'ku1', or 'ms'; got '{}'",
                self.parameter
            ));
        }
        if !self.scale.is_finite() || self.scale <= 0.0 || self.scale > 1.0 {
            errors.push(format!("{path}.scale must be finite and in (0.0, 1.0]"));
        }
        if let Some(id) = &self.object_id {
            if id.trim().is_empty() {
                errors.push(format!("{path}.object_id must not be empty when provided"));
            }
        }
    }
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SupervisorBudgetIR {
    #[serde(default = "default_max_rollbacks_per_branch")]
    pub max_rollbacks_per_branch: u32,
    #[serde(default = "default_max_probes_per_branch")]
    pub max_probes_per_branch: u32,
    #[serde(default = "default_max_points_per_branch")]
    pub max_points_per_branch: u32,
    #[serde(default = "default_max_restarts")]
    pub max_restarts: u32,
}

impl Default for SupervisorBudgetIR {
    fn default() -> Self {
        Self {
            max_rollbacks_per_branch: default_max_rollbacks_per_branch(),
            max_probes_per_branch: default_max_probes_per_branch(),
            max_points_per_branch: default_max_points_per_branch(),
            max_restarts: default_max_restarts(),
        }
    }
}

impl SupervisorBudgetIR {
    pub fn validate(&self, path: &str, errors: &mut Vec<String>) {
        if self.max_points_per_branch < 2 {
            errors.push(format!("{path}.max_points_per_branch must be >= 2"));
        }
        if self.max_restarts > 1 {
            errors.push(format!("{path}.max_restarts must be in 0..=1"));
        }
    }
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct HysteresisSupervisorIR {
    #[serde(default)]
    pub mode: HysteresisSupervisorModeIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adaptive_step: Option<AdaptiveFieldStepIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solver_escalation: Option<ToolPolicyIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub perturbation_probe: Option<SaddleProbeIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thermal_kick: Option<ThermalKickPolicyIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isothermal: Option<IsothermalPolicyIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grains_policy: Option<ModelRealismPolicyIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grains_preset: Option<GrainsPresetIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nucleation_spot_policy: Option<ModelRealismPolicyIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nucleation_spot: Option<NucleationSpotIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<SupervisorBudgetIR>,
}

impl HysteresisSupervisorIR {
    pub fn off() -> Self {
        Self {
            mode: HysteresisSupervisorModeIR::Off,
            ..Self::default()
        }
    }

    pub fn conservative() -> Self {
        Self {
            mode: HysteresisSupervisorModeIR::Conservative,
            ..Self::default()
        }
    }

    pub fn auto() -> Self {
        Self {
            mode: HysteresisSupervisorModeIR::Auto,
            ..Self::default()
        }
    }

    pub fn pbc_realistic() -> Self {
        Self {
            mode: HysteresisSupervisorModeIR::PbcRealistic,
            ..Self::default()
        }
    }

    pub fn custom() -> Self {
        Self {
            mode: HysteresisSupervisorModeIR::Custom,
            ..Self::default()
        }
    }

    pub fn validate(&self, path: &str, errors: &mut Vec<String>) {
        if let Some(step) = &self.adaptive_step {
            step.validate(&format!("{path}.adaptive_step"), errors);
        }
        if let Some(probe) = &self.perturbation_probe {
            probe.validate(&format!("{path}.perturbation_probe"), errors);
        }
        if let Some(kick) = &self.thermal_kick {
            kick.validate(&format!("{path}.thermal_kick"), errors);
        }
        if let Some(iso) = &self.isothermal {
            iso.validate(&format!("{path}.isothermal"), errors);
        }
        if let Some(grains) = &self.grains_preset {
            grains.validate(&format!("{path}.grains_preset"), errors);
        }
        if let Some(spot) = &self.nucleation_spot {
            spot.validate(&format!("{path}.nucleation_spot"), errors);
        }
        if let Some(budget) = &self.budget {
            budget.validate(&format!("{path}.budget"), errors);
        }
    }
}

/// Planner-resolved, frozen hysteresis supervisor contract embedded in
/// `ExecutionPlanIR.provenance.hysteresis_supervisor`.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlannedHysteresisSupervisorIR {
    pub requested_mode: HysteresisSupervisorModeIR,
    pub resolved_mode: HysteresisSupervisorModeIR,
    pub active: bool,
    pub adaptive_step: AdaptiveFieldStepIR,
    pub solver_escalation: ToolPolicyIR,
    pub perturbation_probe: SaddleProbeIR,
    pub thermal_kick: ThermalKickPolicyIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isothermal: Option<IsothermalPolicyIR>,
    pub grains_policy: ModelRealismPolicyIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grains_preset: Option<GrainsPresetIR>,
    pub nucleation_spot_policy: ModelRealismPolicyIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nucleation_spot: Option<NucleationSpotIR>,
    pub budget: SupervisorBudgetIR,
    pub thermal_kick_qualified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thermal_kick_unavailable_reason: Option<String>,
    /// Whether the lane can compute the smallest energy-Hessian eigenvalue, the
    /// only basis for a `minimum_certified` outcome and for Stage B thermal kicks.
    #[serde(default)]
    pub stability_test_qualified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stability_test_unavailable_reason: Option<String>,
    pub energy_lyapunov_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub energy_lyapunov_disabled_reason: Option<String>,
    pub suppress_auto_posthoc_refinement: bool,
    pub regime: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preflight_realism_applied: Vec<String>,
    pub preflight_symmetry_risk: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preflight_advisories: Vec<String>,
    pub ring_buffer_slot_count: u32,
    pub needs_thermal_prealloc: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supervisor_mode_and_policy_enums_use_snake_case_serde() {
        for (mode, wire) in [
            (HysteresisSupervisorModeIR::Off, "\"off\""),
            (HysteresisSupervisorModeIR::Conservative, "\"conservative\""),
            (HysteresisSupervisorModeIR::Auto, "\"auto\""),
            (HysteresisSupervisorModeIR::PbcRealistic, "\"pbc_realistic\""),
            (HysteresisSupervisorModeIR::Custom, "\"custom\""),
        ] {
            assert_eq!(serde_json::to_string(&mode).unwrap(), wire);
            assert_eq!(
                serde_json::from_str::<HysteresisSupervisorModeIR>(wire).unwrap(),
                mode
            );
        }

        for (policy, wire) in [
            (ToolPolicyIR::Off, "\"off\""),
            (ToolPolicyIR::Advise, "\"advise\""),
            (ToolPolicyIR::Auto, "\"auto\""),
        ] {
            assert_eq!(serde_json::to_string(&policy).unwrap(), wire);
            assert_eq!(serde_json::from_str::<ToolPolicyIR>(wire).unwrap(), policy);
        }

        for (policy, wire) in [
            (ModelRealismPolicyIR::Off, "\"off\""),
            (ModelRealismPolicyIR::Advise, "\"advise\""),
            (ModelRealismPolicyIR::PreflightAuto, "\"preflight_auto\""),
            (ModelRealismPolicyIR::RestartAuto, "\"restart_auto\""),
        ] {
            assert_eq!(serde_json::to_string(&policy).unwrap(), wire);
            assert_eq!(
                serde_json::from_str::<ModelRealismPolicyIR>(wire).unwrap(),
                policy
            );
        }
    }

    #[test]
    fn supervisor_minimal_preset_roundtrips_cleanly_without_default_bloat() {
        let sup = HysteresisSupervisorIR::auto();
        let encoded = serde_json::to_value(&sup).unwrap();
        assert_eq!(encoded, serde_json::json!({ "mode": "auto" }));
        let decoded: HysteresisSupervisorIR = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, sup);
    }

    #[test]
    fn supervisor_substruct_defaults_match_spec() {
        let step: AdaptiveFieldStepIR = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(step.enable_shrink);
        assert!(step.enable_grow);
        assert_eq!(step.min_step_mT, None);
        assert_eq!(step.max_step_mT, None);
        assert_eq!(step.max_dm, 0.06);
        assert_eq!(step.max_angle_deg, 15.0);
        assert_eq!(step.max_structural_energy_jump_rel, 0.10);
        assert_eq!(step.flat_dm, 0.004);
        assert_eq!(step.flat_chi_per_mT, 0.001);
        assert_eq!(step.flat_streak, 3);
        assert_eq!(step.grow_factor, 1.6);
        assert_eq!(step.shrink_factor, 0.5);
        assert_eq!(step.rollback_depth, 2);
        assert_eq!(step.preserve_exact_fields_mT, vec![0.0]);

        let probe: SaddleProbeIR = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(probe.policy, ToolPolicyIR::Auto);
        assert_eq!(probe.angle_rad, 0.02);
        assert!(probe.include_low_k_modes);
        assert_eq!(probe.min_energy_drop_rel, 1e-6);
        assert_eq!(probe.min_energy_drop_abs_j, 1e-22);
        assert_eq!(probe.probe_every_n_locked, 2);
        assert_eq!(probe.seed, 1337);

        let kick: ThermalKickPolicyIR = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(kick.policy, ToolPolicyIR::Auto);
        assert_eq!(kick.temperature_K, 150.0);
        assert_eq!(kick.duration_s, 50e-12);
        assert_eq!(kick.timestep_s, 1e-13);
        assert!(kick.quench_to_zero_K);
        assert_eq!(kick.seed, 271828);

        let iso: IsothermalPolicyIR =
            serde_json::from_value(serde_json::json!({ "temperature_K": 300.0 })).unwrap();
        assert_eq!(iso.temperature_K, 300.0);
        assert_eq!(iso.dwell_time_s, 500e-12);
        assert_eq!(iso.average_window_s, 100e-12);
        assert_eq!(iso.timestep_s, 1e-13);
        assert_eq!(iso.seed, 42);

        let grains: GrainsPresetIR = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(grains.grain_size_m, 25e-9);
        assert_eq!(grains.seed, 1337);
        assert_eq!(grains.ms_std_rel, 0.03);
        assert_eq!(grains.ku1_std_rel, 0.05);
        assert_eq!(grains.axis_distribution, "cone");
        assert_eq!(grains.cone_angle_rad, 0.05);
        assert_eq!(grains.gb_exchange_scale, 1.0);
        assert_eq!(grains.object_ids, None);

        let spot: NucleationSpotIR = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(spot.position_frac, [0.25, 0.25, 0.5]);
        assert_eq!(spot.radius_m, 20e-9);
        assert_eq!(spot.parameter, "auto");
        assert_eq!(spot.scale, 0.85);
        assert_eq!(spot.object_id, None);

        let budget: SupervisorBudgetIR = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(budget.max_rollbacks_per_branch, 40);
        assert_eq!(budget.max_probes_per_branch, 16);
        assert_eq!(budget.max_points_per_branch, 500);
        assert_eq!(budget.max_restarts, 1);
    }

    #[test]
    fn supervisor_validation_rejects_out_of_range_parameters() {
        let mut bad = HysteresisSupervisorIR::custom();
        bad.adaptive_step = Some(AdaptiveFieldStepIR {
            rollback_depth: 5,
            min_step_mT: Some(5.0),
            max_step_mT: Some(1.0),
            grow_factor: 1.0,
            shrink_factor: 1.2,
            ..Default::default()
        });
        bad.isothermal = Some(IsothermalPolicyIR {
            temperature_K: -10.0,
            dwell_time_s: 100e-12,
            average_window_s: 200e-12,
            timestep_s: 1e-13,
            seed: 42,
        });
        let mut errors = Vec::new();
        bad.validate("study.hysteresis.supervisor", &mut errors);
        assert!(errors.iter().any(|e| e.contains("rollback_depth")));
        assert!(errors.iter().any(|e| e.contains("min_step_mT")));
        assert!(errors.iter().any(|e| e.contains("grow_factor")));
        assert!(errors.iter().any(|e| e.contains("shrink_factor")));
        assert!(errors.iter().any(|e| e.contains("temperature_K")));
        assert!(errors.iter().any(|e| e.contains("average_window_s")));
    }

    #[test]
    fn supervisor_rejects_unknown_wire_fields() {
        let err = serde_json::from_value::<HysteresisSupervisorIR>(serde_json::json!({
            "mode": "auto",
            "bogus_flag": true,
        }))
        .expect_err("unknown fields must fail closed");
        assert!(err.to_string().contains("bogus_flag"));
    }
}
